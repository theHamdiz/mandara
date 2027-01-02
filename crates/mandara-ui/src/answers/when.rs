//! Questions about time: the hour in a city, a time there as it is here, a
//! date so many days away, and how long until one.

use chrono::{DateTime, Datelike as _, Days, Local, Months, NaiveDate, NaiveTime, TimeDelta, TimeZone as _, Timelike as _, Utc};
use mandara_i18n::{Lang, t};
use mandara_services::world_clock::{self, Place};

use super::{Answer, Kind};
use crate::plugins::clock::days::relative_label;
use crate::widgets::clock::{long_date, short_date};

/// What `q` asks about time, seen at `now`.
pub(super) fn answer(q: &str, now: DateTime<Local>, h24: bool) -> Option<Answer> {
    let low = world_clock::fold(q);
    let low = low.trim().trim_end_matches('?').trim_end();
    city(low, now, h24).or_else(|| there(low, now, h24)).or_else(|| between(low, now.date_naive())).or_else(|| away(low, now, h24)).or_else(|| dated(low, now.date_naive()))
}

/// The first of `starts` that `q` opens with, taken off it.
fn after<'a>(q: &'a str, starts: &[&str]) -> Option<&'a str> {
    starts.iter().find_map(|s| q.strip_prefix(s)).map(str::trim).filter(|rest| !rest.is_empty())
}

// ── Cities ──────────────────────────────────────────────────────────────

/// Ways to ask for the time somewhere, as [`world_clock::fold`] leaves them.
const TIME_IN: [&str; 17] = [
    "what time is it in ", "what s the time in ", "current time in ", "time in ", "time at ", "now in ", "clock in ", "الساعه الان في ", "كم الساعه في ", "الوقت في ", "الساعه في ", "hora en ", "hora em ", "heure a ",
    "uhrzeit in ", "ora a ", "время в ",
];
/// The fewest letters a city is found by before its name is complete.
const CITY_MIN: usize = 3;

fn place_in(name: &str) -> Option<Place> {
    let name = name.trim();
    world_clock::resolve(name).or_else(|| {
        let first = (name.chars().count() >= CITY_MIN).then(|| world_clock::search(name).into_iter().next()).flatten()?;
        world_clock::fold(&first.name).starts_with(name).then(|| world_clock::resolve(&first.key)).flatten()
    })
}

/// A place by its whole name.
fn place(name: &str) -> Option<Place> {
    world_clock::resolve(name.trim())
}

fn called(place: &Place) -> String {
    match place.arabic {
        Some(arabic) if mandara_i18n::language() == Lang::Ar => arabic.to_string(),
        _ => place.name.clone(),
    }
}

fn city(q: &str, now: DateTime<Local>, h24: bool) -> Option<Answer> {
    let found = after(q, &TIME_IN).and_then(place_in).or_else(|| after(q, &["time "]).and_then(place)).or_else(|| q.strip_suffix(" time").and_then(place))?;
    let at = now.with_timezone(&Utc);
    let there = found.time(at);
    let mut out = Answer::new(Kind::Time, called(&found), clock(there.time(), h24));
    let ahead = found.utc_offset(at) - now.offset().local_minus_utc();
    out.note = Some(short_date(&there));
    out.also = vec![difference(ahead), format!("UTC{}", signed(found.utc_offset(at))), long_date(&there)];
    Some(out)
}

/// `+9`, `−3:30`.
fn signed(seconds: i32) -> String {
    let (sign, hours, minutes) = world_clock::split_offset(seconds);
    let sign = if sign < 0 { '\u{2212}' } else { '+' };
    if minutes == 0 { format!("{sign}{hours}") } else { format!("{sign}{hours}:{minutes:02}") }
}

fn difference(seconds: i32) -> String {
    if seconds == 0 { t("Same time").to_string() } else { mandara_i18n::tf("{hours} h", &[("hours", &signed(seconds))]) }
}

fn clock(time: NaiveTime, h24: bool) -> String {
    let c = world_clock::format_time(time.hour(), time.minute(), h24);
    match c.meridiem {
        Some(half) => format!("{}\u{a0}{}", c.time, t(half)),
        None => c.time,
    }
}

/// `3pm tokyo`, `15:00 in london to dubai`: a time there, here or elsewhere.
fn there(q: &str, now: DateTime<Local>, h24: bool) -> Option<Answer> {
    let (clock_part, rest) = q.char_indices().rev().filter(|(_, c)| *c == ' ').map(|(i, _)| (&q[..i], q[i..].trim())).find_map(|(a, b)| Some((time_of_day(a)?, b)))?;
    let rest = after(rest, &["in ", "at ", "في "]).unwrap_or(rest);
    let (from, to) = match super::split(rest).find_map(|(a, b)| Some((place(a)?, place(b)?))) {
        Some((from, to)) => (from, Some(to)),
        None => (place(rest)?, None),
    };
    let day = from.time(now.with_timezone(&Utc)).date_naive();
    let at = from.tz.from_local_datetime(&day.and_time(clock_part)).earliest()?;
    let (time, date) = match &to {
        Some(to) => (at.with_timezone(&to.tz).time(), at.with_timezone(&to.tz).date_naive()),
        None => (at.with_timezone(&now.timezone()).time(), at.with_timezone(&now.timezone()).date_naive()),
    };
    let asked = format!("{} {}", clock(clock_part, h24), called(&from));
    let asked = match &to {
        Some(to) => format!("{asked} → {}", called(to)),
        None => asked,
    };
    let mut out = Answer::new(Kind::Time, asked, clock(time, h24));
    out.note = Some(short_date(&date));
    Some(out)
}

/// `3pm`, `3:30 pm`, `15:00`, `noon`.
fn time_of_day(text: &str) -> Option<NaiveTime> {
    let text = text.trim();
    match text {
        "noon" | "midday" => return NaiveTime::from_hms_opt(12, 0, 0),
        "midnight" => return NaiveTime::from_hms_opt(0, 0, 0),
        _ => {}
    }
    let (digits, half) = match ["am", "pm"].into_iter().find_map(|h| Some((text.strip_suffix(h)?.trim_end(), h))) {
        Some((digits, half)) => (digits, Some(half)),
        None => (text, None),
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        Some(_) => return None,
        None => (half.and_then(|_| digits.parse::<u32>().ok())?, 0),
    };
    let hour = match half {
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some("pm") => hour % 12 + 12,
        Some(_) => hour % 12,
        None => hour,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

// ── Dates ───────────────────────────────────────────────────────────────

const MONTHS: [[&str; 3]; 12] = [
    ["january", "jan", "يناير"],
    ["february", "feb", "فبراير"],
    ["march", "mar", "مارس"],
    ["april", "apr", "ابريل"],
    ["may", "may", "مايو"],
    ["june", "jun", "يونيو"],
    ["july", "jul", "يوليو"],
    ["august", "aug", "اغسطس"],
    ["september", "sep", "سبتمبر"],
    ["october", "oct", "اكتوبر"],
    ["november", "nov", "نوفمبر"],
    ["december", "dec", "ديسمبر"],
];
const WEEKDAYS: [[&str; 3]; 7] = [
    ["monday", "mon", "الاثنين"],
    ["tuesday", "tue", "الثلاثاء"],
    ["wednesday", "wed", "الاربعاء"],
    ["thursday", "thu", "الخميس"],
    ["friday", "fri", "الجمعه"],
    ["saturday", "sat", "السبت"],
    ["sunday", "sun", "الاحد"],
];
const DAYS_A_WEEK: u64 = 7;

/// Which way a date without a year lies.
#[derive(Copy, Clone, PartialEq)]
enum Side {
    Ahead,
    Behind,
}

/// A date in words or figures; one without a year is the nearest on `side`.
fn date(text: &str, today: NaiveDate, side: Side) -> Option<NaiveDate> {
    let text = text.trim();
    let text = text.strip_prefix("the ").unwrap_or(text);
    match text {
        "today" | "now" | "اليوم" => return Some(today),
        "tomorrow" | "غدا" => return today.succ_opt(),
        "yesterday" | "امس" => return today.pred_opt(),
        _ => {}
    }
    if let Ok(iso) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return (text.len() >= ISO_LEN - 2).then_some(iso);
    }
    // What is said of a day of the week comes before what is asked.
    let (name, side) = match (text.strip_prefix("next "), text.strip_prefix("last ")) {
        (Some(name), _) => (name, Side::Ahead),
        (_, Some(name)) => (name, Side::Behind),
        _ => (text, side),
    };
    if let Some(day) = WEEKDAYS.iter().position(|names| names.contains(&name)) {
        let ahead = (day as u64 + DAYS_A_WEEK - u64::from(today.weekday().num_days_from_monday())) % DAYS_A_WEEK;
        return match side {
            Side::Ahead => today.checked_add_days(Days::new(if ahead == 0 { DAYS_A_WEEK } else { ahead })),
            Side::Behind => today.checked_sub_days(Days::new(DAYS_A_WEEK - ahead)),
        };
    }
    let (mut day, mut month, mut year) = (None, None, None);
    for word in text.split([' ', ',']).filter(|w| !w.is_empty() && *w != "of") {
        if let Some(m) = MONTHS.iter().position(|names| names.contains(&word)) {
            month.replace(m as u32 + 1).is_none().then_some(())?;
        } else {
            let digits = ["st", "nd", "rd", "th"].into_iter().find_map(|end| word.strip_suffix(end)).unwrap_or(word);
            let n: u32 = digits.parse().ok()?;
            let slot = if digits.len() == YEAR_DIGITS { &mut year } else { &mut day };
            slot.replace(n).is_none().then_some(())?;
        }
    }
    let (day, month) = (day?, month?);
    if let Some(year) = year {
        return NaiveDate::from_ymd_opt(year as i32, month, day);
    }
    // The 29th of February waits for its year.
    (0..=LEAP_WAIT)
        .map(|n| if side == Side::Ahead { today.year() + n } else { today.year() - n })
        .filter_map(|year| NaiveDate::from_ymd_opt(year, month, day))
        .find(|d| if side == Side::Ahead { *d >= today } else { *d <= today })
}

const ISO_LEN: usize = 10;
const YEAR_DIGITS: usize = 4;
/// The most years between two leap days.
const LEAP_WAIT: i32 = 8;

const UNTIL: [&str; 10] = ["how many days until ", "how many days to ", "how long until ", "days until ", "days till ", "days to ", "days before ", "until ", "كم يوم حتي ", "ايام حتي "];
const SINCE: [&str; 6] = ["how many days since ", "how long since ", "days since ", "since ", "ايام منذ ", "منذ "];

fn days_written(n: i64) -> String {
    mandara_i18n::tn("1 day", "{count} days", n.unsigned_abs() as usize, &[("count", &n.abs())])
}

fn between(q: &str, today: NaiveDate) -> Option<Answer> {
    let (from, to) = if let Some(text) = after(q, &UNTIL) {
        (today, date(text, today, Side::Ahead)?)
    } else if let Some(text) = after(q, &SINCE) {
        (date(text, today, Side::Behind)?, today)
    } else {
        let (a, b) = after(q, &["days between ", "days from "]).and_then(|rest| rest.split_once(" and ").or_else(|| rest.split_once(" to ")))?;
        (date(a, today, Side::Ahead)?, date(b, today, Side::Ahead)?)
    };
    let days = (to - from).num_days();
    // "Until" a day that has passed, or "since" one still to come.
    if days < 0 && (from == today) != (to == today) && (after(q, &UNTIL).is_some() || after(q, &SINCE).is_some()) {
        return None;
    }
    let (weeks, rest) = (days.abs() / DAYS_A_WEEK as i64, days.abs() % DAYS_A_WEEK as i64);
    let named = |d: NaiveDate| long_date(&d);
    let asked = if from == today { named(to) } else if to == today { named(from) } else { format!("{} → {}", named(from), named(to)) };
    let mut out = Answer::new(Kind::Date, asked, days_written(days));
    if weeks > 0 {
        let weeks = mandara_i18n::tn("1 week", "{count} weeks", weeks as usize, &[("count", &weeks)]);
        out.also.push(if rest == 0 { weeks } else { format!("{weeks} + {}", days_written(rest)) });
    }
    Some(out)
}

/// A length of time as a calendar counts it.
#[derive(Copy, Clone)]
enum Span {
    Minutes(i64),
    Days(u64),
    Months(u32),
}

/// `3 weeks`.
fn span(text: &str) -> Option<Span> {
    let text = text.trim();
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let n: u32 = match &text[..digits] {
        "" => 1,
        n => n.parse().ok()?,
    };
    let unit = text[digits..].trim();
    let unit = if digits == 0 { unit.strip_prefix("a ").or_else(|| unit.strip_prefix("an "))? } else { unit };
    Some(match unit {
        "min" | "mins" | "minute" | "minutes" | "دقيقه" | "دقائق" => Span::Minutes(i64::from(n)),
        "h" | "hour" | "hours" | "hrs" | "ساعه" | "ساعات" => Span::Minutes(i64::from(n) * MINUTES_AN_HOUR),
        "d" | "day" | "days" | "يوم" | "يوما" | "ايام" => Span::Days(u64::from(n)),
        "w" | "week" | "weeks" | "اسبوع" | "اسابيع" => Span::Days(u64::from(n) * DAYS_A_WEEK),
        "month" | "months" | "شهر" | "اشهر" | "شهور" => Span::Months(n),
        "y" | "year" | "years" | "سنه" | "سنوات" => Span::Months(n.checked_mul(MONTHS_A_YEAR)?),
        _ => return None,
    })
}

const MINUTES_AN_HOUR: i64 = 60;
const MONTHS_A_YEAR: u32 = 12;

/// `in 3 weeks`, `10 days ago`, `25 dec + 2 weeks`, `in 90 minutes`.
fn away(q: &str, now: DateTime<Local>, h24: bool) -> Option<Answer> {
    let today = now.date_naive();
    let (length, from, side) = if let Some(text) = after(q, &["in ", "after ", "بعد "]) {
        (span(text)?, today, Side::Ahead)
    } else if let Some(text) = q.strip_suffix(" from now").or_else(|| q.strip_suffix(" from today")) {
        (span(text)?, today, Side::Ahead)
    } else if let Some(text) = q.strip_suffix(" ago").or_else(|| after(q, &["قبل "])) {
        (span(text)?, today, Side::Behind)
    } else {
        let parts = |between: &str, side| q.split_once(between).and_then(|(a, b)| Some((span(b)?, date(a, today, Side::Ahead)?, side)));
        let named = |between: &str, side| q.split_once(between).and_then(|(a, b)| Some((span(a)?, date(b, today, Side::Ahead)?, side)));
        parts(" + ", Side::Ahead)
            .or_else(|| parts(" plus ", Side::Ahead))
            .or_else(|| parts(" - ", Side::Behind))
            .or_else(|| parts(" minus ", Side::Behind))
            .or_else(|| named(" after ", Side::Ahead))
            .or_else(|| named(" from ", Side::Ahead))
            .or_else(|| named(" before ", Side::Behind))?
    };
    let day = match (length, side) {
        (Span::Minutes(n), _) => {
            let at = now.checked_add_signed(TimeDelta::try_minutes(if side == Side::Ahead { n } else { -n })?)?;
            let mut out = Answer::new(Kind::Time, q, clock(at.time(), h24));
            out.note = Some(short_date(&at));
            return (from == today).then_some(out);
        }
        (Span::Days(n), Side::Ahead) => from.checked_add_days(Days::new(n)),
        (Span::Days(n), Side::Behind) => from.checked_sub_days(Days::new(n)),
        (Span::Months(n), Side::Ahead) => from.checked_add_months(Months::new(n)),
        (Span::Months(n), Side::Behind) => from.checked_sub_months(Months::new(n)),
    }?;
    Some(written(q, day, today))
}

/// A date by itself, in figures: which day it is and how far.
fn dated(q: &str, today: NaiveDate) -> Option<Answer> {
    let figures = q.bytes().any(|b| b.is_ascii_digit());
    figures.then(|| date(q, today, Side::Ahead)).flatten().map(|day| written(q, day, today))
}

fn written(q: &str, day: NaiveDate, today: NaiveDate) -> Answer {
    let mut out = Answer::new(Kind::Date, q, long_date(&day));
    out.note = Some(relative_label(today, day));
    out.also = vec![day.to_string(), mandara_i18n::tf("Week {week}", &[("week", &day.iso_week().week())])];
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_weekday_lies_where_it_is_said_to() {
        let saturday = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let day = |text, side| date(text, saturday, side).unwrap().to_string();
        for side in [Side::Ahead, Side::Behind] {
            assert_eq!(day("last friday", side), "2027-01-01");
            assert_eq!(day("next friday", side), "2027-01-08");
        }
        assert_eq!((day("friday", Side::Ahead), day("friday", Side::Behind)), ("2027-01-08".into(), "2027-01-01".into()));
    }

    /// Saturday 2 January 2027, 14:30 here.
    fn now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2027, 1, 2, 14, 30, 0).unwrap()
    }

    fn ask(q: &str) -> Option<Answer> {
        answer(q, now(), true)
    }

    fn value(q: &str) -> String {
        ask(q).unwrap_or_else(|| panic!("{q} has no answer")).value
    }

    #[test]
    fn the_time_in_a_city_by_any_way_of_asking() {
        let tokyo = now().with_timezone(&"Asia/Tokyo".parse::<world_clock::Tz>().unwrap()).format("%H:%M").to_string();
        for q in ["time in tokyo", "what time is it in tokyo?", "tokyo time", "time tokyo", "time in toky", "الوقت في طوكيو"] {
            assert_eq!(value(q), tokyo, "{q}");
        }
        for q in ["time", "time machine", "summer time", "screen time", "time in zzz", "lunch time", "tokyo"] {
            assert_eq!(ask(q), None, "{q}");
        }
    }

    #[test]
    fn a_time_there_as_it_is_elsewhere() {
        assert_eq!(value("3pm london to tokyo"), "00:00");
        assert_eq!(value("15:00 in london to dubai"), "19:00");
        assert_eq!(value("noon utc to cairo"), "14:00");
        assert_eq!(answer("3pm london to tokyo", now(), false).unwrap().value, "12:00\u{a0}AM");
        assert!(ask("3pm").is_none() && ask("25:00 london").is_none() && ask("3 london").is_none());
    }

    #[test]
    fn days_are_counted_to_and_from_a_date() {
        assert_eq!(value("days until 25 dec"), "357 days");
        assert_eq!(value("days until january 1"), "364 days", "this year's has passed");
        assert_eq!(value("how many days until 2027-01-03"), "1 day");
        assert_eq!(value("days since 2026-12-25"), "8 days");
        assert_eq!(value("days since dec 25"), "8 days");
        assert!(ask("days until 25 dec 2025").is_none() && ask("days since 2027-12-25").is_none(), "that would read the wrong way round");
        assert_eq!(value("days between 1 mar 2027 and 1 apr 2027"), "31 days");
        assert_eq!(ask("days until 25 dec").unwrap().also, ["51 weeks"]);
        assert!(ask("days until friday").unwrap().value == "6 days" && ask("until dawn").is_none() && ask("days gone").is_none());
    }

    #[test]
    fn dates_a_while_away() {
        assert_eq!(ask("in 3 weeks").unwrap().also[0], "2027-01-23");
        assert_eq!(ask("10 days ago").unwrap().also[0], "2026-12-23");
        assert_eq!(ask("today + 45 days").unwrap().also[0], "2027-02-16");
        assert_eq!(ask("31 jan 2027 + 1 month").unwrap().also[0], "2027-02-28");
        assert_eq!(ask("2 weeks before 25 dec").unwrap().also[0], "2027-12-11");
        assert_eq!(ask("بعد ٣ أيام".replace('٣', "3").as_str()).unwrap().also[0], "2027-01-05");
        assert_eq!(value("in 90 minutes"), "16:00");
        assert!(ask("in 2 moons").is_none() && ask("in design").is_none() && ask("3 - 2").is_none());
    }

    #[test]
    fn a_written_date_says_which_day_it_is() {
        let a = ask("2027-12-25").unwrap();
        assert!(a.value.contains("Saturday") && a.note.as_deref() == Some("In 357 days"), "{a:?}");
        assert_eq!(ask("29 feb").unwrap().also[0], "2028-02-29");
        assert!(ask("may").is_none() && ask("today").is_none() && ask("31 feb").is_none() && ask("2027").is_none() && ask("42").is_none());
    }
}
