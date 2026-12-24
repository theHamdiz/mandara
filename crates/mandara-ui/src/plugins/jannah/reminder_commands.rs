//! `jannah reminders …`: how many reminders go out a day and when. Every
//! one answers with the times of the day and the next one due, so a change
//! shows what it did.

use chrono::{DateTime, Local, SecondsFormat, Utc};
use gpui::App;
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec};
use mandara_services::jannah::reminders::{self, Plan};
use serde_json::{Value, json};
use toml::Value as Toml;

use super::{ID, ensure_timer, model, reminder_times, settings};
use crate::state::config;

const SECS_PER_MIN: i64 = 60;

/// The commands, for [`super::register_commands`].
pub(super) fn all() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("jannah reminders", tk("The day's reminders and when the next one is due"), |_, cx| Ok(status(cx))).example("jannah reminders"),
        CommandSpec::new("jannah reminders count", tk("Send this many reminders a day, spread evenly between two times"), |a, cx| {
            let n = a.int(0)?;
            if !(1..=reminders::MAX_COUNT).contains(&n) {
                return Err(tf("Choose between 1 and {max} reminders a day", &[("max", &reminders::MAX_COUNT)]));
            }
            let mut keys = vec![("reminders", reminders::SPREAD.into()), ("reminder_count", Toml::Integer(n))];
            for (at, key) in [(1, "reminder_start"), (2, "reminder_end")] {
                if let Some(text) = a.get(at) {
                    keys.push((key, reminders::format_time(minute(text)?).into()));
                }
            }
            Ok(set(keys, cx))
        })
        .arg(ArgSpec::required("count", ArgKind::Integer, tk("how many a day")))
        .arg(ArgSpec::optional("start", ArgKind::String, tk("the first one, like 08:00")))
        .arg(ArgSpec::optional("end", ArgKind::String, tk("the last one, like 22:00 (before the start: after midnight)")))
        .example("jannah reminders count 5")
        .example("jannah reminders count 12 06:00 23:00"),
        CommandSpec::new("jannah reminders add", tk("Add reminders at exact times; the ones you have stay"), |a, cx| {
            let add = minutes(&a.rest(0))?;
            let times = plan(cx).edited(&add, &[]);
            Ok(set_times(times, cx))
        })
        .arg(ArgSpec::required("times", ArgKind::String, tk("one or more times, like 08:00 13:30")))
        .example("jannah reminders add 13:30")
        .example("jannah reminders add 06:00 21:15"),
        CommandSpec::new("jannah reminders remove", tk("Remove the reminders at these times; the others stay"), |a, cx| {
            let remove = minutes(&a.rest(0))?;
            let plan = plan(cx);
            if let Some(m) = remove.iter().find(|m| !plan.slots().contains(m)) {
                return Err(tf("There is no reminder at {time}", &[("time", &reminders::format_time(*m))]));
            }
            Ok(set_times(plan.edited(&[], &remove), cx))
        })
        .arg(ArgSpec::required("times", ArgKind::String, tk("one or more times, like 08:00 13:30")))
        .example("jannah reminders remove 13:30"),
        CommandSpec::new("jannah reminders morning", tk("One reminder each morning"), |_, cx| Ok(set(vec![("reminders", reminders::MORNING.into())], cx))).example("jannah reminders morning"),
        CommandSpec::new("jannah reminders off", tk("Send no reminders"), |_, cx| Ok(set(vec![("reminders", reminders::OFF.into())], cx))).example("jannah reminders off"),
    ]
}

fn plan(cx: &App) -> Plan {
    settings(cx).reminders.clone()
}

fn minute(text: &str) -> Result<u16, String> {
    reminders::parse_time(text).ok_or_else(|| tf("\"{time}\" isn't a time like 08:00 or 21:30", &[("time", &text)]))
}

/// Times separated by spaces or commas (at least one).
fn minutes(text: &str) -> Result<Vec<u16>, String> {
    let list = text.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()).map(minute).collect::<Result<Vec<_>, _>>()?;
    if list.is_empty() { Err(t("Give at least one time, like 08:00").to_string()) } else { Ok(list) }
}

/// Exact times from now on; none left is off.
fn set_times(times: Vec<String>, cx: &mut App) -> Value {
    let mode = if times.is_empty() { reminders::OFF } else { reminders::TIMES };
    set(vec![("reminders", mode.into()), ("reminder_times", Toml::Array(times.into_iter().map(Toml::String).collect()))], cx)
}

/// Writes Jannah's settings `keys` and answers with what they mean.
fn set(keys: Vec<(&'static str, Toml)>, cx: &mut App) -> Value {
    crate::state::update_config(cx, |c| {
        let table = c.plugins.settings.entry(ID.to_string()).or_default();
        for (key, value) in keys {
            table.insert(key.to_string(), value);
        }
    });
    let shared = model(cx);
    ensure_timer(&shared, cx);
    status(cx)
}

fn local(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).to_rfc3339_opts(SecondsFormat::Secs, false)
}

fn status(cx: &mut App) -> Value {
    let plan = plan(cx);
    let shared = model(cx);
    let sent = shared.borrow().state.sent();
    let now = Local::now();
    let next = if plan.due(&sent, &now) { Some(now.with_timezone(&Utc)) } else { plan.next(&sent, &now) };
    let window = match &plan {
        Plan::Spread { start, end, .. } => Some((reminders::format_time(*start), reminders::format_time(*end))),
        _ => None,
    };
    let (start, end) = window.unzip();
    let not_times: Vec<String> = match plan {
        Plan::Times { .. } | Plan::Off => reminder_times(&config(cx).read(cx).get().plugins).into_iter().filter(|t| reminders::parse_time(t).is_none()).collect(),
        _ => Vec::new(),
    };
    json!({
        "reminders": plan.mode(),
        "count": plan.slots().len(),
        "start": start,
        "end": end,
        "times": plan.slots().iter().map(|m| reminders::format_time(*m)).collect::<Vec<_>>(),
        "not_times": not_times,
        "next": next.map(local),
        "next_in_minutes": next.map(|n| ((n - now.with_timezone(&Utc)).num_seconds() + SECS_PER_MIN - 1) / SECS_PER_MIN),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_listed_with_spaces_or_commas() {
        assert_eq!(minutes("08:00 13:30"), Ok(vec![480, 810]));
        assert_eq!(minutes("8:00,13:30, 21:00"), Ok(vec![480, 810, 1260]));
        assert!(minutes("08:00 later").is_err_and(|e| e.contains("later")));
        assert!(minutes(" , ").is_err());
    }
}
