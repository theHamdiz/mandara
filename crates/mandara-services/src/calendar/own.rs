//! The person's own events: one plain iCalendar file in Mandara's data
//! folder, `my-events.ics`, made when the first event is added.
//!
//! The file belongs to the person, who may edit it with another program too.
//! A change therefore reads it again, touches only the lines of the event it
//! is about and leaves every other byte as it was: properties Mandara doesn't
//! know, alarms, time zones and other calendars' events included. A file that
//! can't be read or isn't a calendar is reported and never written.
//!
//! Times are written without a zone (RFC 5545's floating form), so an event
//! at 09:30 stays at 09:30 when the clocks change and wherever you are.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{Datelike, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Utc, Weekday};
use mandara_config::store::{published_stamp, write_atomic_checked};
use mandara_i18n::{t, tf};
use mandara_theme::templates::{FileStamp, WriteLock};
use serde_json::json;

use super::{Event, Freq, When, parse_ics, parse_weekday, parse_when, split_line, unescape};

/// The file, in Mandara's data folder.
const FILE_NAME: &str = "my-events.ics";
/// Longest title kept, bytes.
pub const MAX_TITLE_BYTES: usize = 4096;
/// Longest content line before it is folded, octets (RFC 5545, 3.1).
const FOLD_OCTETS: usize = 75;
/// Fewest characters that name an event by the start of its id.
const MIN_ID_CHARS: usize = 4;
/// The years a date may have, so it is always written with four digits.
const YEARS: std::ops::RangeInclusive<i32> = 1..=9999;
const DATE: &str = "%Y%m%d";
const DATE_TIME: &str = "%Y%m%dT%H%M%S";
const UTC_STAMP: &str = "%Y%m%dT%H%M%SZ";
/// A new calendar around its first event.
const PRODID: &str = "PRODID:-//Mandara//My events//EN";

/// Where the person's events are kept.
pub fn path() -> PathBuf {
    mandara_config::paths::data_dir().join(FILE_NAME)
}

/// How often an event comes back.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Repeat {
    #[default]
    Never,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Repeat {
    pub const ALL: [Repeat; 5] = [Repeat::Never, Repeat::Daily, Repeat::Weekly, Repeat::Monthly, Repeat::Yearly];

    /// The word commands use.
    pub fn word(self) -> &'static str {
        match self {
            Repeat::Never => "never",
            Repeat::Daily => "daily",
            Repeat::Weekly => "weekly",
            Repeat::Monthly => "monthly",
            Repeat::Yearly => "yearly",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.word().eq_ignore_ascii_case(word))
    }

    fn of(event: &Event) -> Self {
        match event.rrule.as_ref().map(|r| r.freq) {
            None => Repeat::Never,
            Some(Freq::Daily) => Repeat::Daily,
            Some(Freq::Weekly) => Repeat::Weekly,
            Some(Freq::Monthly) => Repeat::Monthly,
            Some(Freq::Yearly) => Repeat::Yearly,
        }
    }

    fn rule(self) -> Option<&'static str> {
        Some(match self {
            Repeat::Never => return None,
            Repeat::Daily => "FREQ=DAILY",
            Repeat::Weekly => "FREQ=WEEKLY",
            Repeat::Monthly => "FREQ=MONTHLY",
            Repeat::Yearly => "FREQ=YEARLY",
        })
    }
}

/// What a person says about an event. An all-day one covers the days of
/// `start` to `end`, both included, and its times mean nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub all_day: bool,
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub repeat: Repeat,
}

/// When a draft happens, without what an all-day one doesn't use.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Span {
    Days(NaiveDate, NaiveDate),
    Times(NaiveDateTime, NaiveDateTime),
}

/// The last day of an event from `start` to `end` once it lasts all day: an
/// evening that ends after midnight is one day, not two.
pub fn last_whole_day(start: NaiveDateTime, end: NaiveDateTime) -> NaiveDate {
    if end - start < TimeDelta::days(1) { start.date() } else { end.date() }
}

impl Draft {
    /// The draft of an event that is there already, in local time.
    pub fn of(event: &Event) -> Self {
        let (all_day, start, end) = match (event.start, event.end) {
            (When::Date(first), last) => {
                let next = match last {
                    When::Date(d) => d,
                    When::Instant(_) => last.local().date_naive(),
                };
                let last = next.pred_opt().unwrap_or(first).max(first);
                (true, first.and_time(NaiveTime::MIN), last.and_time(NaiveTime::MIN))
            }
            (start, end) => {
                let start = start.local().naive_local();
                (false, start, end.local().naive_local().max(start))
            }
        };
        Self { title: event.summary.clone(), all_day, start, end, repeat: Repeat::of(event) }
    }

    fn span(&self) -> Span {
        if self.all_day { Span::Days(self.start.date(), self.end.date()) } else { Span::Times(self.start, self.end) }
    }

    /// Whether the end comes before the start.
    pub fn ends_first(&self) -> bool {
        match self.span() {
            Span::Days(first, last) => last < first,
            Span::Times(start, end) => end < start,
        }
    }

    /// Why this can't be saved, if it can't.
    pub fn problem(&self) -> Option<Problem> {
        if clean_title(&self.title).is_empty() {
            Some(Problem::NoTitle)
        } else if self.title.len() > MAX_TITLE_BYTES {
            Some(Problem::LongTitle)
        } else if self.ends_first() {
            Some(Problem::EndsFirst)
        } else if ![self.start, self.end].iter().all(|at| YEARS.contains(&at.year())) {
            Some(Problem::NoSuchDay)
        } else {
            None
        }
    }
}

/// One event of the file with the id commands use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub draft: Draft,
}

impl Entry {
    /// JSON for `mandara msg calendar event …`: local clock times, and for
    /// an all-day event its first and last day.
    pub fn to_json(&self) -> serde_json::Value {
        let d = &self.draft;
        let at = |at: NaiveDateTime| at.format(if d.all_day { "%Y-%m-%d" } else { "%Y-%m-%dT%H:%M" }).to_string();
        json!({ "id": self.id, "title": d.title, "all_day": d.all_day, "start": at(d.start), "end": at(d.end), "repeat": d.repeat.word() })
    }
}

/// A change to the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Add(Draft),
    /// The whole series of a repeating event.
    Edit { id: String, draft: Draft },
    Remove { id: String },
}

/// Why a change wasn't made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NoTitle,
    LongTitle,
    EndsFirst,
    NoSuchDay,
    /// No event has this id.
    Unknown(String),
    /// More than one event's id starts like this.
    Ambiguous(String),
    /// The file is there but can't be read as a calendar.
    Unreadable(String),
    /// Reading or writing failed.
    Io(String),
    /// What was asked for makes no event, in words.
    Asked(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::NoTitle => f.write_str(t("Give the event a title")),
            Problem::LongTitle => f.write_str(t("The title is too long")),
            Problem::EndsFirst => f.write_str(t("The end is before the start")),
            Problem::NoSuchDay => f.write_str(t("Use a year from 1 to 9999")),
            Problem::Unknown(id) => f.write_str(&tf("No event “{id}”", &[("id", id)])),
            Problem::Ambiguous(id) => f.write_str(&tf("Several events start with “{id}”: use more of the id", &[("id", id)])),
            Problem::Unreadable(why) => f.write_str(&tf("Your events file can't be read, so it was left alone: {error}", &[("error", why)])),
            Problem::Io(why) | Problem::Asked(why) => f.write_str(why),
        }
    }
}

// ── The file as text ─────────────────────────────────────────────────────

/// One content line: the bytes it takes in the file (its line break and folds
/// included) and what it says once unfolded.
struct Row {
    bytes: Range<usize>,
    name: String,
    text: String,
}

/// One `VEVENT`: its rows, `BEGIN` and `END` included.
struct Block {
    rows: Range<usize>,
    uid: String,
    /// It replaces one repeat of a series.
    exception: bool,
}

/// A calendar file taken apart, ready to change one event in it.
struct Calendar<'a> {
    text: &'a str,
    rows: Vec<Row>,
    events: Vec<Block>,
    /// Where a new event goes: before the last `END:VCALENDAR`.
    close: usize,
    newline: &'static str,
}

fn rows(text: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut at = 0;
    for raw in text.split_inclusive('\n') {
        let bytes = at..at + raw.len();
        at = bytes.end;
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let (Some(rest), Some(last)) = (line.strip_prefix([' ', '\t']), rows.last_mut()) {
            last.text.push_str(rest);
            last.bytes.end = bytes.end;
        } else if !line.trim().is_empty() {
            rows.push(Row { bytes, name: String::new(), text: line.trim_start_matches('\u{feff}').to_string() });
        }
    }
    rows
}

impl<'a> Calendar<'a> {
    /// Takes `text` apart, or says where it stops being a calendar.
    fn read(text: &'a str) -> Result<Self, Problem> {
        let mut rows = rows(text);
        let bad = |at: usize| {
            let line = text[..at].matches('\n').count() + 1;
            Problem::Unreadable(tf("line {line} doesn't belong in a calendar", &[("line", &line)]))
        };
        let mut open: Vec<(String, usize)> = Vec::new();
        let mut events: Vec<Block> = Vec::new();
        let mut close = None;
        let (mut uid, mut exception) = (String::new(), false);
        for (i, row) in rows.iter_mut().enumerate() {
            let at = row.bytes.start;
            let line = split_line(&row.text).ok_or_else(|| bad(at))?;
            let value = line.value.trim();
            match line.name.as_str() {
                "BEGIN" => {
                    let kind = value.to_ascii_uppercase();
                    if open.is_empty() && kind != "VCALENDAR" {
                        return Err(bad(at));
                    }
                    if is_event(&open, &kind) {
                        (uid, exception) = (String::new(), false);
                    }
                    open.push((kind, i));
                }
                "END" => {
                    let (begun, from) = open.pop().filter(|(begun, _)| begun.eq_ignore_ascii_case(value)).ok_or_else(|| bad(at))?;
                    if is_event(&open, &begun) {
                        events.push(Block { rows: from..i + 1, uid: std::mem::take(&mut uid), exception });
                    } else if open.is_empty() {
                        close = Some(at);
                    }
                }
                _ if open.is_empty() => return Err(bad(at)),
                "UID" if in_event(&open) => uid = value.to_string(),
                "RECURRENCE-ID" if in_event(&open) => exception = true,
                _ => {}
            }
            row.name = line.name;
        }
        // Cut short: the last line is where it goes wrong.
        let close = close.filter(|_| open.is_empty()).ok_or_else(|| bad(rows.last().map_or(0, |r| r.bytes.start)))?;
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        Ok(Self { text, rows, events, close, newline })
    }

    /// The full id `id` names: all of it, or the start of only one.
    fn find(&self, id: &str) -> Result<String, Problem> {
        let id = id.trim();
        let mut ids = self.events.iter().map(|e| e.uid.as_str()).filter(|uid| !uid.is_empty());
        if ids.clone().any(|uid| uid == id) {
            return Ok(id.to_string());
        }
        if id.chars().count() < MIN_ID_CHARS {
            return Err(Problem::Unknown(id.to_string()));
        }
        let found = ids.find(|uid| uid.starts_with(id)).ok_or_else(|| Problem::Unknown(id.to_string()))?;
        if ids.any(|uid| uid.starts_with(id) && uid != found) {
            return Err(Problem::Ambiguous(id.to_string()));
        }
        Ok(found.to_string())
    }

    /// The bytes of an event, with every row of it.
    fn bytes(&self, block: &Block) -> Range<usize> {
        self.rows[block.rows.start].bytes.start..self.rows[block.rows.end - 1].bytes.end
    }

    fn raw(&self, row: &Row) -> &'a str {
        &self.text[row.bytes.clone()]
    }

    /// The file with each event of `with` replaced by its text.
    fn replaced(&self, with: &[(Range<usize>, String)]) -> String {
        let mut out = String::with_capacity(self.text.len() + with.iter().map(|(_, s)| s.len()).sum::<usize>());
        let mut at = 0;
        for (bytes, new) in with {
            out.push_str(&self.text[at..bytes.start]);
            out.push_str(new);
            at = bytes.end;
        }
        out.push_str(&self.text[at..]);
        out
    }
}

/// Nothing in it yet: as good as no file.
fn is_empty(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').trim().is_empty()
}

fn is_event(open: &[(String, usize)], kind: &str) -> bool {
    kind == "VEVENT" && matches!(open, [(outer, _)] if outer == "VCALENDAR")
}

fn in_event(open: &[(String, usize)]) -> bool {
    open.split_last().is_some_and(|((kind, _), outer)| is_event(outer, kind))
}

/// Escapes a TEXT value; control characters have no place in one.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | ';' | ',' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Appends a content line, folded so no line is longer than 75 octets and no
/// character is cut in two.
fn push_line(out: &mut String, line: &str, newline: &str) {
    let mut room = FOLD_OCTETS;
    for c in line.chars() {
        if c.len_utf8() > room {
            out.push_str(newline);
            out.push(' ');
            room = FOLD_OCTETS - 1;
        }
        out.push(c);
        room -= c.len_utf8();
    }
    out.push_str(newline);
}

fn start_line(name: &str, all_day: bool, at: NaiveDateTime) -> String {
    if all_day { format!("{name};VALUE=DATE:{}", at.format(DATE)) } else { format!("{name}:{}", at.format(DATE_TIME)) }
}

/// The `DTSTART` and `DTEND` of a draft (the end of days is the day after).
fn span_lines(d: &Draft) -> [String; 2] {
    let end = if d.all_day { d.end.checked_add_days(Days::new(1)).unwrap_or(d.end) } else { d.end };
    [start_line("DTSTART", d.all_day, d.start), start_line("DTEND", d.all_day, end)]
}

/// The title as it is kept: one line, no space around it.
fn clean_title(title: &str) -> String {
    title.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

fn new_event(id: &str, d: &Draft, now: &str, newline: &str) -> String {
    let mut out = String::new();
    let [start, end] = span_lines(d);
    let mut line = |s: &str| push_line(&mut out, s, newline);
    line("BEGIN:VEVENT");
    line(&format!("UID:{id}"));
    line(&format!("DTSTAMP:{now}"));
    line(&format!("CREATED:{now}"));
    line(&start);
    line(&end);
    if let Some(rule) = d.repeat.rule() {
        line(&format!("RRULE:{rule}"));
    }
    line(&format!("SUMMARY:{}", escape(&clean_title(&d.title))));
    line("END:VEVENT");
    out
}

// ── Changing an event ────────────────────────────────────────────────────

fn day_code(d: Weekday) -> &'static str {
    match d {
        Weekday::Mon => "MO",
        Weekday::Tue => "TU",
        Weekday::Wed => "WE",
        Weekday::Thu => "TH",
        Weekday::Fri => "FR",
        Weekday::Sat => "SA",
        Weekday::Sun => "SU",
    }
}

/// A kept rule after its event moved from `old` to `new`: the day it names
/// moves along (a rule this can't follow loses its day list and repeats from
/// the new start), and an end of the series never falls before the start.
fn moved_rule(rule: &str, old: &Draft, new: &Draft) -> String {
    let (from, to) = (old.start.date(), new.start.date());
    let by_day = |part: &str| part.len() > 2 && part[..2].eq_ignore_ascii_case("BY");
    let follow = |name: &str, list: &str| -> Option<String> {
        let (was, is) = match name {
            "BYDAY" if list.split(',').all(|d| parse_weekday(d).is_some()) => (day_code(from.weekday()).to_string(), day_code(to.weekday()).to_string()),
            "BYMONTHDAY" => (from.day().to_string(), to.day().to_string()),
            "BYMONTH" => (from.month().to_string(), to.month().to_string()),
            _ => return None,
        };
        if list.split(',').any(|d| d == is) {
            return Some(list.to_string());
        }
        list.split(',').any(|d| d == was).then(|| list.split(',').map(|d| if d == was { is.as_str() } else { d }).collect::<Vec<_>>().join(","))
    };
    let mut parts: Vec<String> = Vec::new();
    let mut lost = false;
    for part in rule.split(';').filter(|p| !p.is_empty()) {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        let name = name.to_ascii_uppercase();
        if name == "UNTIL" {
            let Some(until) = parse_when(value, None, None).map(|w| w.local().naive_local()) else { continue };
            let until = if until < new.start { until + (new.start - old.start) } else { until };
            // An end that is a whole day covers all of that day.
            let until = match (new.all_day, value.trim().len() == from.format(DATE).to_string().len()) {
                (true, _) => until.format(DATE).to_string(),
                (false, true) => until.date().and_hms_opt(23, 59, 59).unwrap_or(until).format(DATE_TIME).to_string(),
                (false, false) => until.format(DATE_TIME).to_string(),
            };
            parts.push(format!("UNTIL={until}"));
        } else if by_day(part) && from != to {
            match follow(&name, &value.to_ascii_uppercase()) {
                Some(list) => parts.push(format!("{name}={list}")),
                None => lost = true,
            }
        } else {
            parts.push(part.to_string());
        }
    }
    if lost {
        parts.retain(|p| !by_day(p));
    }
    parts.join(";")
}

/// An `EXDATE` or `RECURRENCE-ID` after its series changed its time: it stays
/// on its day and takes the series' new time.
fn moved_exception(text: &str, new: &Draft) -> Option<String> {
    let line = split_line(text)?;
    let (ty, tz) = (line.param("VALUE"), line.param("TZID"));
    let days: Vec<NaiveDate> = line.value.split(',').filter_map(|v| parse_when(v, ty, tz)).map(|w| w.local().date_naive()).collect();
    let list = days.iter().map(|d| if new.all_day { d.format(DATE).to_string() } else { d.and_time(new.start.time()).format(DATE_TIME).to_string() }).collect::<Vec<_>>().join(",");
    if days.is_empty() {
        return None;
    }
    let range = line.param("RANGE").map(|r| format!(";RANGE={r}")).unwrap_or_default();
    let kind = if new.all_day { ";VALUE=DATE" } else { "" };
    Some(format!("{}{range}{kind}:{list}", line.name))
}

/// Rewrites one event of the series from `old` to `new`, keeping every row
/// the change isn't about exactly as it was.
fn edited(cal: &Calendar<'_>, block: &Block, old: &Draft, new: &Draft, now: &str) -> String {
    let moved = old.span() != new.span();
    let title = clean_title(&new.title);
    let summary = format!("SUMMARY:{}", escape(&title));
    // What is still to be written when the event had no such row.
    let mut missing: Vec<String> = Vec::new();
    if !block.exception {
        if moved {
            missing.extend(span_lines(new));
        }
        if old.repeat != new.repeat && let Some(rule) = new.repeat.rule() {
            missing.push(format!("RRULE:{rule}"));
        }
        if clean_title(&old.title) != title {
            missing.push(summary.clone());
        }
    }
    missing.push(format!("DTSTAMP:{now}"));
    missing.push(format!("LAST-MODIFIED:{now}"));
    let mut out = String::new();
    let mut depth = 0usize;
    for (i, row) in cal.rows[block.rows.clone()].iter().enumerate() {
        let last = i + 1 == block.rows.len();
        // Properties come before the alarms inside an event.
        if (last || (depth == 1 && row.name == "BEGIN")) && !missing.is_empty() {
            for line in missing.drain(..) {
                push_line(&mut out, &line, cal.newline);
            }
        }
        match row.name.as_str() {
            "BEGIN" => depth += 1,
            "END" => depth = depth.saturating_sub(1),
            _ => {}
        }
        let own = depth == 1 && !matches!(row.name.as_str(), "BEGIN" | "END");
        let value = || split_line(&row.text).map_or("", |l| l.value);
        // `Some(line)` replaces the row, an empty one drops it.
        let change: Option<String> = match row.name.as_str() {
            _ if !own => None,
            "DTSTAMP" | "LAST-MODIFIED" => Some(String::new()),
            "SUMMARY" if block.exception => (unescape(value()) == old.title && clean_title(&old.title) != title).then(|| summary.clone()),
            "RECURRENCE-ID" if moved => moved_exception(&row.text, new),
            _ if block.exception => None,
            "SUMMARY" => (clean_title(&old.title) != title).then(String::new),
            "DTSTART" | "DTEND" | "DURATION" => moved.then(String::new),
            "RRULE" if old.repeat != new.repeat => Some(String::new()),
            "RRULE" if moved => Some(format!("RRULE:{}", moved_rule(value(), old, new))),
            "EXDATE" | "RDATE" if new.repeat == Repeat::Never && old.repeat != Repeat::Never => Some(String::new()),
            "EXDATE" if moved => moved_exception(&row.text, new),
            _ => None,
        };
        match change {
            None => out.push_str(cal.raw(row)),
            Some(line) if line.is_empty() => {}
            Some(line) => push_line(&mut out, &line, cal.newline),
        }
    }
    out
}

/// The file `text` after `change`, and the id of the event it was about.
/// `None`: nothing would be different.
fn changed(text: &str, change: &Change, fresh_id: &str, now: &str) -> Result<(Option<String>, String), Problem> {
    if let Change::Add(draft) | Change::Edit { draft, .. } = change
        && let Some(problem) = draft.problem()
    {
        return Err(problem);
    }
    let missing = is_empty(text);
    match change {
        Change::Add(draft) if missing => {
            let newline = "\r\n";
            let event = new_event(fresh_id, draft, now, newline);
            let head = ["BEGIN:VCALENDAR", "VERSION:2.0", PRODID, "CALSCALE:GREGORIAN"].map(|l| format!("{l}{newline}")).concat();
            Ok((Some(format!("{head}{event}END:VCALENDAR{newline}")), fresh_id.to_string()))
        }
        Change::Edit { id, .. } | Change::Remove { id } if missing => Err(Problem::Unknown(id.clone())),
        Change::Add(draft) => {
            let cal = Calendar::read(text)?;
            let event = new_event(fresh_id, draft, now, cal.newline);
            Ok((Some(cal.replaced(&[(cal.close..cal.close, event)])), fresh_id.to_string()))
        }
        Change::Remove { id } => {
            let cal = Calendar::read(text)?;
            let id = cal.find(id)?;
            let cuts: Vec<_> = cal.events.iter().filter(|e| e.uid == id).map(|e| (cal.bytes(e), String::new())).collect();
            Ok((Some(cal.replaced(&cuts)), id))
        }
        Change::Edit { id, draft } => {
            let cal = Calendar::read(text)?;
            let id = cal.find(id)?;
            let old = parse_ics(text).iter().find(|e| e.uid == id && e.recurrence_id.is_none()).map(Draft::of).ok_or_else(|| Problem::Unknown(id.clone()))?;
            if old.span() == draft.span() && old.repeat == draft.repeat && clean_title(&old.title) == clean_title(&draft.title) {
                return Ok((None, id));
            }
            // A series that no longer repeats has no repeats to replace.
            let single = draft.repeat == Repeat::Never && old.repeat != Repeat::Never;
            let new: Vec<_> =
                cal.events.iter().filter(|e| e.uid == id).map(|e| (cal.bytes(e), if single && e.exception { String::new() } else { edited(&cal, e, &old, draft, now) })).collect();
            Ok((Some(cal.replaced(&new)), id))
        }
    }
}

/// Whether what is about to be written says what was asked. The one guard
/// against ever replacing a good file with one that lost something.
fn holds(before: &str, after: &str, change: &Change, id: &str) -> bool {
    let kept = |text: &str| parse_ics(text).into_iter().filter(|e| e.uid != id).collect::<Vec<_>>();
    let now = entries(after);
    let there = now.iter().find(|e| e.id == id).map(|e| &e.draft);
    let right = match change {
        Change::Remove { .. } => there.is_none(),
        Change::Add(d) | Change::Edit { draft: d, .. } => there.is_some_and(|e| e.title == clean_title(&d.title) && e.all_day == d.all_day && e.repeat == d.repeat),
    };
    right && Calendar::read(after).is_ok() && kept(before) == kept(after)
}

/// The events of the file, soonest start first, without the ones that
/// replace a single repeat.
pub fn entries(text: &str) -> Vec<Entry> {
    let mut list: Vec<Entry> =
        parse_ics(text).iter().filter(|e| e.recurrence_id.is_none() && !e.uid.is_empty()).map(|e| Entry { id: e.uid.clone(), draft: Draft::of(e) }).collect();
    list.sort_by(|a, b| a.draft.start.cmp(&b.draft.start).then_with(|| a.draft.title.cmp(&b.draft.title)));
    list
}

/// Parses the file's events for the calendar, and says what is wrong with it
/// if a change would be refused.
pub fn parse(text: &str) -> (Vec<Event>, Option<Problem>) {
    (parse_ics(text), if is_empty(text) { None } else { Calendar::read(text).err() })
}

// ── Reading and writing ──────────────────────────────────────────────────

/// Reads the file; `None` when there is none.
pub fn load(path: &Path) -> Result<Option<String>, Problem> {
    let failed = |e: &dyn std::fmt::Display| Problem::Unreadable(format!("{}: {e}", path.display()));
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > super::MAX_ICS_BYTES => return Err(failed(&t("It is too large"))),
        // A dangling link is a file that can't be read, not a missing one.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.symlink_metadata().is_err() => return Ok(None),
        Err(e) => return Err(failed(&e)),
        Ok(_) => {}
    }
    std::fs::read_to_string(path).map(Some).map_err(|e| failed(&e))
}

/// A new event's id: a random UUID.
fn new_id() -> Result<String, Problem> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| Problem::Io(tf("No randomness available: {error}", &[("error", &e)])))?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok([&b[..4], &b[4..6], &b[6..8], &b[8..10], &b[10..]].map(hex).join("-"))
}

/// What a change came to: the event it was about (as it is now, or as it was
/// before it was removed) and all of the file's events after it.
#[derive(Clone, Debug)]
pub struct Done {
    pub entry: Entry,
    pub events: Vec<Event>,
    /// Where this stands among what was read and changed here
    /// ([`load_counted`]). No two are the same.
    pub revision: u64,
}

/// Counts the reads and changes this process made of the file. Held while
/// one is made, so a higher number always saw the file later.
static REVISION: Mutex<u64> = Mutex::new(0);

fn turn() -> MutexGuard<'static, u64> {
    REVISION.lock().unwrap_or_else(PoisonError::into_inner)
}

fn count(turn: &mut u64) -> u64 {
    *turn += 1;
    *turn
}

/// What [`load`] gives, and where it stands among the changes made here
/// ([`Done::revision`]).
pub fn load_counted(path: &Path) -> (Result<Option<String>, Problem>, u64) {
    let mut turn = turn();
    (load(path), count(&mut turn))
}

/// The event `id` names in the file at `path`: all of its id, or the start
/// of only one.
pub fn find(path: &Path, id: &str) -> Result<Entry, Problem> {
    entry(&load(path)?.unwrap_or_default(), id)
}

fn entry(text: &str, id: &str) -> Result<Entry, Problem> {
    let id = if is_empty(text) { Err(Problem::Unknown(id.trim().to_string())) } else { Calendar::read(text)?.find(id) }?;
    entries(text).into_iter().find(|e| e.id == id).ok_or(Problem::Unknown(id))
}

/// Changes the event `id` names to what `edit` makes of it as it is in the
/// file at that moment, so nothing another program wrote is undone.
/// Blocking, like [`apply`].
pub fn edit(path: &Path, id: &str, edit: impl FnOnce(Draft) -> Result<Draft, Problem>) -> Result<Done, Problem> {
    find(path, id)?;
    write(path, |text| {
        let Entry { id, draft } = entry(text, id)?;
        Ok(Change::Edit { id, draft: edit(draft)? })
    })
}

/// Makes `change` in the file at `path`, waiting for other writers first.
/// Blocking: never on the UI thread.
pub fn apply(path: &Path, change: &Change) -> Result<Done, Problem> {
    // Refused before anything is touched: no folder for a file that isn't
    // there, and none in the place a dangling link points to.
    let there = load(path)?.is_some();
    match change {
        Change::Add(draft) => draft.problem().map_or(Ok(()), Err)?,
        Change::Edit { id, .. } | Change::Remove { id } if !there => return Err(Problem::Unknown(id.clone())),
        _ => {}
    }
    write(path, |_| Ok(change.clone()))
}

/// Reads the file under its lock, asks `change` what to do and does it.
fn write(path: &Path, change: impl FnOnce(&str) -> Result<Change, Problem>) -> Result<Done, Problem> {
    let io = |e: &dyn std::fmt::Display| Problem::Io(format!("{}: {e}", path.display()));
    let lock = WriteLock::new(path).map_err(|e| io(&e))?;
    let stamp = FileStamp::at(lock.target()).map_err(|e| io(&e))?;
    let mut turn = turn();
    let before = load(path)?.unwrap_or_default();
    let change = &change(&before)?;
    let (after, id) = changed(&before, change, &new_id()?, &Utc::now().format(UTC_STAMP).to_string())?;
    let now = after.as_deref().unwrap_or(&before);
    // What to tell is known before the file is touched.
    let shown = if matches!(change, Change::Remove { .. }) { &before } else { now };
    let entry = entries(shown).into_iter().find(|e| e.id == id);
    // A repeat whose series is gone has no entry of its own.
    let entry = entry.or_else(|| parse_ics(shown).iter().find(|e| e.uid == id).map(|e| Entry { id: id.clone(), draft: Draft::of(e) })).ok_or_else(|| Problem::Unknown(id.clone()))?;
    if let Some(after) = &after {
        // It could never be read again.
        if after.len() as u64 > super::MAX_ICS_BYTES {
            return Err(io(&t("It is too large")));
        }
        if !holds(&before, after, change, &id) {
            return Err(Problem::Unreadable(t("it holds something Mandara can't change safely").into()));
        }
        if let Err(error) = write_atomic_checked(&lock, stamp, after.as_bytes()) {
            // The new file is in place: saving again would add it twice.
            if published_stamp(&error).is_none() {
                return Err(Problem::Io(format!("{error:#}")));
            }
            tracing::warn!("own events: {error:#}");
        }
    }
    let revision = count(&mut turn);
    drop(turn);
    Ok(Done { entry, events: parse_ics(now), revision })
}


#[cfg(test)]
mod tests;
