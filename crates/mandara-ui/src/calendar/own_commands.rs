//! `mandara msg calendar event …`: the person's own events from a terminal
//! or a script. Times are local clock times; every reply is JSON.

use chrono::{Local, NaiveDate, NaiveTime, TimeDelta};
use gpui::{App, Task};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginRegistry};
use mandara_services::calendar::own::{self, Change, Draft, Entry, Problem, Repeat};
use serde_json::json;

use super::{REPLY_QUEUE, change_own, store};

/// How long an event with only a start lasts.
const DEFAULT_MINUTES: i64 = 60;
/// Longest event `--minutes` and `--days` take: a year.
const MAX_DAYS: i64 = 366;
const MAX_MINUTES: i64 = MAX_DAYS * 24 * 60;
/// What `--time` takes for an event without one.
const ALL_DAY: &str = "all-day";

/// What the options of a command say.
#[derive(Debug, Default, PartialEq)]
struct Options {
    title: Option<String>,
    date: Option<NaiveDate>,
    /// `Some(None)`: all day.
    time: Option<Option<NaiveTime>>,
    minutes: Option<i64>,
    days: Option<i64>,
    repeat: Option<Repeat>,
}

fn parse_date(word: &str, today: NaiveDate) -> Result<NaiveDate, String> {
    let day = match word.to_ascii_lowercase().as_str() {
        "today" => Some(today),
        "tomorrow" => today.succ_opt(),
        word => match word.strip_prefix('+') {
            Some(days) => days.parse().ok().and_then(TimeDelta::try_days).and_then(|d| today.checked_add_signed(d)),
            None => NaiveDate::parse_from_str(word, "%Y-%m-%d").ok(),
        },
    };
    day.ok_or_else(|| tf("“{value}” is no date: use YYYY-MM-DD, today, tomorrow or +N days, and put a title of several words in quotes", &[("value", &word)]))
}

fn parse_time(word: &str) -> Result<Option<NaiveTime>, String> {
    if word.eq_ignore_ascii_case(ALL_DAY) {
        return Ok(None);
    }
    NaiveTime::parse_from_str(word, "%H:%M").map(Some).map_err(|_| tf("“{value}” is no time: use HH:MM (24 hours) or all-day", &[("value", &word)]))
}

fn parse_count(flag: &str, word: &str, range: std::ops::RangeInclusive<i64>) -> Result<i64, String> {
    word.parse().ok().filter(|n| range.contains(n)).ok_or_else(|| {
        tf("{option} takes a whole number from {minimum} to {maximum}", &[("option", &flag), ("minimum", range.start()), ("maximum", range.end())])
    })
}

/// Splits `--name value` and `--name=value` from the other words.
fn options(words: &[String], today: NaiveDate) -> Result<(Vec<&str>, Options), String> {
    let mut plain = Vec::new();
    let mut o = Options::default();
    let mut it = words.iter().map(String::as_str);
    while let Some(word) = it.next() {
        if !word.starts_with("--") {
            plain.push(word);
            continue;
        }
        let (flag, value) = word.split_once('=').map_or((word, None), |(flag, value)| (flag, Some(value)));
        if !["--title", "--date", "--time", "--minutes", "--days", "--repeat"].contains(&flag) {
            return Err(tf("Unknown option {option}", &[("option", &flag)]));
        }
        let value = value.or_else(|| it.next()).ok_or_else(|| tf("{option} needs a value", &[("option", &flag)]))?;
        match flag {
            "--title" => o.title = Some(value.into()),
            "--date" => o.date = Some(parse_date(value, today)?),
            "--time" => o.time = Some(parse_time(value)?),
            "--minutes" => o.minutes = Some(parse_count(flag, value, 0..=MAX_MINUTES)?),
            "--days" => o.days = Some(parse_count(flag, value, 1..=MAX_DAYS)?),
            _ => {
                let choices = || Repeat::ALL.map(Repeat::word).join(", ");
                o.repeat = Some(Repeat::parse(value).ok_or_else(|| tf("{option} must be one of: {choices}", &[("option", &flag), ("choices", &choices())]))?);
            }
        }
    }
    Ok((plain, o))
}

/// The event `calendar event add` was asked for.
fn added(words: &[String], today: NaiveDate) -> Result<Draft, String> {
    let (plain, mut o) = options(words, today)?;
    let mut plain = plain.into_iter();
    if o.title.is_none() {
        o.title = plain.next().map(Into::into);
    }
    if o.date.is_none() {
        o.date = plain.next().map(|word| parse_date(word, today)).transpose()?;
    }
    if o.time.is_none() {
        o.time = plain.next().map(parse_time).transpose()?;
    }
    if let Some(extra) = plain.next() {
        return Err(tf("“{value}” is one word too many: put a title of several words in quotes", &[("value", &extra)]));
    }
    let day = o.date.map_or_else(|| parse_date("", today), Ok)?.and_time(NaiveTime::MIN);
    let blank = Draft { title: String::new(), all_day: true, start: day, end: day, repeat: Repeat::Never };
    let draft = edited(blank, &o)?;
    draft.problem().map_or(Ok(draft), |p| Err(p.to_string()))
}

/// `draft` with what `o` says changed: a new day or time keeps the length.
fn edited(mut draft: Draft, o: &Options) -> Result<Draft, String> {
    let far = || Problem::NoSuchDay.to_string();
    let mut length = draft.end - draft.start;
    if let Some(title) = &o.title {
        draft.title.clone_from(title);
    }
    if let Some(day) = o.date {
        draft.start = day.and_time(draft.start.time());
    }
    match o.time {
        Some(None) => {
            if !draft.all_day {
                length = own::last_whole_day(draft.start, draft.start + length) - draft.start.date();
            }
            (draft.all_day, draft.start) = (true, draft.start.date().and_time(NaiveTime::MIN));
        }
        Some(Some(time)) => {
            if draft.all_day {
                length = TimeDelta::minutes(DEFAULT_MINUTES);
            }
            (draft.all_day, draft.start) = (false, draft.start.date().and_time(time));
        }
        None => {}
    }
    // Each goes with one kind of event, so both never do.
    match (o.minutes, o.days) {
        (Some(_), _) if draft.all_day => return Err(t("--minutes needs a start time").into()),
        (_, Some(_)) if !draft.all_day => return Err(t("--days is for an event without a time").into()),
        (Some(minutes), _) => length = TimeDelta::minutes(minutes),
        (_, Some(days)) => length = TimeDelta::days(days - 1),
        _ => {}
    }
    draft.end = draft.start.checked_add_signed(length).ok_or_else(far)?;
    if let Some(repeat) = o.repeat {
        draft.repeat = repeat;
    }
    Ok(draft)
}

/// The reply once `task` is done.
fn reply(task: Task<Result<serde_json::Value, String>>, cx: &mut App) -> Output {
    let (tx, rx) = async_channel::bounded(REPLY_QUEUE);
    cx.spawn(async move |_| {
        let _ = tx.send(task.await.map(|v| v.to_string())).await;
    })
    .detach();
    Output::Pending(rx)
}

fn changed(task: Task<Result<Entry, Problem>>, word: &'static str, cx: &mut App) -> Output {
    let task = cx.spawn(async move |_| task.await.map(|entry| json!({ word: entry.to_json() })).map_err(|p| p.to_string()));
    reply(task, cx)
}

pub(super) fn register(owner: &str, r: &mut PluginRegistry) {
    r.command(
        owner,
        CommandSpec::new_output("calendar event add", tk("Add an event of your own; without a time it lasts all day"), |a, cx| {
            let draft = added(&a.0, Local::now().date_naive())?;
            let task = change_own(move |path| own::apply(&path, &Change::Add(draft)), cx);
            Ok(changed(task, "added", cx))
        })
        .arg(ArgSpec::required("title", ArgKind::String, tk("What it is called, in quotes when it has several words")))
        .arg(ArgSpec::required("date", ArgKind::String, tk("YYYY-MM-DD, today, tomorrow or +N days")))
        .arg(ArgSpec::optional("options", ArgKind::String, tk("HH:MM to start then; --minutes N (60 without it) or, without a time, --days N; --repeat never, daily, weekly, monthly or yearly")))
        .example("calendar event add \"Dentist\" 2027-01-05 09:30 --minutes 45")
        .example("calendar event add \"Market day\" +2 --repeat weekly"),
    );
    r.command(
        owner,
        CommandSpec::new_output("calendar event list", tk("Your own events with their ids, as JSON"), |_, cx| {
            let path = store(cx).ok_or("the calendar isn't running")?.read(cx).own_path.clone();
            let task = cx.spawn(async move |_| {
                let text = mandara_services::runtime::unblock(move || own::load(&path)).await.map_err(|p| p.to_string())?;
                let text = text.unwrap_or_default();
                match own::parse(&text) {
                    (_, Some(problem)) => Err(problem.to_string()),
                    _ => Ok(json!(own::entries(&text).iter().map(Entry::to_json).collect::<Vec<_>>())),
                }
            });
            Ok(reply(task, cx))
        })
        .example("calendar event list"),
    );
    r.command(
        owner,
        CommandSpec::new_output("calendar event edit", tk("Change an event of your own (a repeating one: the whole series)"), |a, cx| {
            let id = a.str(0)?.to_string();
            let (plain, o) = options(&a.0[1..], Local::now().date_naive())?;
            if let Some(extra) = plain.first() {
                return Err(tf("“{value}” is one word too many: put a title of several words in quotes", &[("value", extra)]));
            }
            if o == Options::default() {
                return Err(t("Say what to change: --title, --date, --time, --minutes, --days or --repeat").into());
            }
            let task = change_own(move |path| own::edit(&path, &id, |draft| edited(draft, &o).map_err(Problem::Asked)), cx);
            Ok(changed(task, "changed", cx))
        })
        .arg(ArgSpec::required("id", ArgKind::String, tk("The id from calendar event list, or how it starts")))
        .arg(ArgSpec::required("options", ArgKind::String, tk("--title, --date, --time HH:MM or all-day, --minutes, --days, --repeat; the rest stays as it is")))
        .example("calendar event edit 4f1c --time 10:00")
        .example("calendar event edit 4f1c --title \"Dentist, Dr Salma\" --repeat yearly"),
    );
    r.command(
        owner,
        CommandSpec::new_output("calendar event remove", tk("Delete an event of your own (a repeating one: the whole series)"), |a, cx| {
            let id = a.str(0)?.to_string();
            let task = change_own(move |path| own::apply(&path, &Change::Remove { id }), cx);
            Ok(changed(task, "removed", cx))
        })
        .arg(ArgSpec::required("id", ArgKind::String, tk("The id from calendar event list, or how it starts")))
        .example("calendar event remove 4f1c"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|w| w.to_string()).collect()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 30).unwrap()
    }

    fn json(line: &[&str]) -> String {
        added(&words(line), today()).map_or_else(|e| e, |draft| Entry { id: String::new(), draft }.to_json().to_string())
    }

    #[test]
    fn additions_read_naturally() {
        assert_eq!(json(&["Dentist", "2027-01-05", "09:30"]), r#"{"id":"","title":"Dentist","all_day":false,"start":"2027-01-05T09:30","end":"2027-01-05T10:30","repeat":"never"}"#);
        assert_eq!(json(&["Dentist", "tomorrow", "23:30", "--minutes", "45", "--repeat=weekly"]), r#"{"id":"","title":"Dentist","all_day":false,"start":"2026-12-31T23:30","end":"2027-01-01T00:15","repeat":"weekly"}"#);
        assert_eq!(json(&["--days", "3", "Trip to Siwa", "+2"]), r#"{"id":"","title":"Trip to Siwa","all_day":true,"start":"2027-01-01","end":"2027-01-03","repeat":"never"}"#);
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for (line, says) in [
            (&["Dentist", "at", "noon"][..], "“at” is no date"),
            (&["Dentist", "2027-02-29"], "is no date"),
            (&["Dentist", "+99999999999999"], "is no date"),
            (&["Dentist", "today", "25:00"], "is no time"),
            (&["Dentist", "today", "09:30", "please"], "one word too many"),
            (&["Dentist", "today", "--minutes", "45"], "needs a start time"),
            (&["Dentist", "today", "09:30", "--days", "2"], "without a time"),
            (&["Dentist", "today", "09:30", "--minutes", "-5"], "whole number"),
            (&["Dentist", "today", "09:30", "--minutes"], "needs a value"),
            (&["Dentist", "today", "--repeat", "hourly"], "never, daily, weekly, monthly, yearly"),
            (&["Dentist", "today", "--colour", "red"], "Unknown option --colour"),
            (&[" ", "today"], "title"),
            (&["Dentist"], "is no date"),
            (&["Dentist", "+9999999"], "year"),
        ] {
            let said = json(line);
            assert!(said.contains(says), "{line:?}: {said}");
        }
    }

    #[test]
    fn edits_keep_what_they_dont_name() {
        let call = added(&words(&["Call", "2027-01-05", "09:30", "--minutes", "45", "--repeat", "weekly"]), today()).unwrap();
        let edit = |line: &[&str]| {
            let (_, o) = options(&words(line), today()).unwrap();
            edited(call.clone(), &o).map(|draft| Entry { id: String::new(), draft }.to_json())
        };
        let moved = edit(&["--date", "2027-01-06", "--time", "10:00"]).unwrap();
        assert_eq!((&moved["start"], &moved["end"], &moved["repeat"]), (&json!("2027-01-06T10:00"), &json!("2027-01-06T10:45"), &json!("weekly")));
        let whole = edit(&["--time", "all-day", "--days", "2"]).unwrap();
        assert_eq!((&whole["start"], &whole["end"], &whole["title"]), (&json!("2027-01-05"), &json!("2027-01-06"), &json!("Call")));
        // An evening that ends after midnight is one whole day.
        let late = added(&words(&["Party", "2027-01-05", "22:00", "--minutes", "180"]), today()).unwrap();
        let (_, all_day) = options(&words(&["--time", "all-day"]), today()).unwrap();
        let whole = edited(late, &all_day).unwrap();
        assert_eq!((whole.all_day, whole.start.date(), whole.end.date()), (true, whole.start.date(), whole.start.date()));
        assert!(edit(&["--time", "all-day", "--minutes", "5"]).is_err());
        assert!(edit(&["--minutes", "5", "--days", "5"]).is_err());
    }
}
