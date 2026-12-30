use super::*;
use crate::calendar::{OWN, Occurrence, occurrences};
use chrono::{DateTime, Local};
use std::os::unix::fs::PermissionsExt as _;

const NOW: &str = "20261230T120000Z";

fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()
}

fn timed(title: &str, start: NaiveDateTime, minutes: i64, repeat: Repeat) -> Draft {
    Draft { title: title.into(), all_day: false, start, end: start + chrono::Duration::minutes(minutes), repeat }
}

fn days(title: &str, first: NaiveDateTime, last: NaiveDateTime, repeat: Repeat) -> Draft {
    Draft { title: title.into(), all_day: true, start: first, end: last, repeat }
}

fn make(text: &str, change: Change) -> String {
    let (after, id) = changed(text, &change, "new-id-1", NOW).unwrap();
    let after = after.expect("a change");
    assert!(holds(text, &after, &change, &id), "{after}");
    after
}

fn add(text: &str, draft: Draft) -> String {
    make(text, Change::Add(draft))
}

fn shown(text: &str, from: DateTime<Local>, to: DateTime<Local>) -> Vec<Occurrence> {
    let events: Vec<(usize, Event)> = parse_ics(text).into_iter().map(|e| (OWN, e)).collect();
    occurrences(&events, from, to)
}

fn local(y: i32, m: u32, d: u32) -> DateTime<Local> {
    crate::calendar::day_start(NaiveDate::from_ymd_opt(y, m, d).unwrap())
}

/// Runs the test `name` again in time zone `zone`; `true` in that run.
fn in_zone(zone: &str, name: &str) -> bool {
    if std::env::var("TZ").as_deref() == Ok(zone) {
        return true;
    }
    let name = format!("calendar::own::tests::{name}");
    let run = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", &name]).env("TZ", zone).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && out.contains("1 passed"), "{out}");
    false
}

#[test]
fn a_new_event_comes_back_as_it_was_typed() {
    for draft in [
        timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never),
        timed("Night train; Cairo, \\o/", at(2027, 1, 5, 23, 30), 90, Repeat::Weekly),
        days("عطلة في المندرة", at(2027, 1, 5, 0, 0), at(2027, 1, 7, 0, 0), Repeat::Yearly),
        timed("No length", at(2027, 1, 5, 9, 30), 0, Repeat::Monthly),
    ] {
        let text = add("", draft.clone());
        assert_eq!(entries(&text), [Entry { id: "new-id-1".into(), draft }], "{text}");
        assert!(text.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:") && text.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
        assert!(!text.contains("TZID"), "clock times, no zone");
    }
    let text = add("", timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Weekly));
    for line in ["UID:new-id-1", "DTSTAMP:20261230T120000Z", "DTSTART:20270105T093000", "DTEND:20270105T101500", "RRULE:FREQ=WEEKLY", "SUMMARY:Dentist"] {
        assert!(text.contains(&format!("\r\n{line}\r\n")), "{line} in {text}");
    }
    let text = add("", days("Trip", at(2027, 1, 5, 14, 0), at(2027, 1, 7, 9, 0), Repeat::Never));
    assert!(text.contains("DTSTART;VALUE=DATE:20270105\r\nDTEND;VALUE=DATE:20270108\r\n"), "the end of whole days is the day after: {text}");
}

#[test]
fn long_lines_are_folded_between_characters() {
    let title = "اجتماع مع فريق المندرة, ".repeat(12) + "☕ end";
    let text = add("", timed(&title, at(2027, 1, 5, 9, 30), 45, Repeat::Never));
    assert!(text.split("\r\n").all(|l| l.len() <= FOLD_OCTETS), "{text}");
    assert!(text.split("\r\n").filter(|l| l.starts_with(' ')).count() > 3);
    assert_eq!(entries(&text)[0].draft.title, title);
    let mut exact = String::new();
    push_line(&mut exact, &"x".repeat(FOLD_OCTETS), "\n");
    assert_eq!(exact.lines().count(), 1, "75 octets fit on one line");
    push_line(&mut exact, &"x".repeat(FOLD_OCTETS + 1), "\n");
    assert_eq!(exact.lines().count(), 3);
}

#[test]
fn a_title_is_one_clean_line() {
    let text = add("", timed("  Two\nlines\t\u{7} here  ", at(2027, 1, 5, 9, 30), 45, Repeat::Never));
    assert!(text.contains("\r\nSUMMARY:Two lines here\r\n"), "{text}");
}

/// As another program might leave the file: zones, alarms, unknown
/// properties, a to-do, folds with tabs, bare line feeds and a blank line.
const THEIRS: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Other//EN\nX-WR-CALNAME:Mine\nBEGIN:VTIMEZONE\nTZID:Europe/London\nBEGIN:STANDARD\nDTSTART:19701025T020000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0000\nEND:STANDARD\nEND:VTIMEZONE\nBEGIN:VEVENT\nUID:call@other\nSUMMARY;LANGUAGE=en:Call\nDTSTART;TZID=Europe/London:20270104T150000\nDURATION:PT1H\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20270201T000000Z\nEXDATE;TZID=Europe/London:20270111T150000\nX-COLOR:tea\n\tl\nLOCATION:Room 4\nDTSTAMP:20260101T000000Z\nBEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:Soon\nTRIGGER:-PT15M\nEND:VALARM\nEND:VEVENT\nBEGIN:VEVENT\nUID:call@other\nRECURRENCE-ID;TZID=Europe/London:20270106T150000\nSUMMARY:Call\nDTSTART;TZID=Europe/London:20270106T170000\nDURATION:PT1H\nEND:VEVENT\n\nBEGIN:VTODO\nUID:todo@other\nSUMMARY:Milk\nEND:VTODO\nBEGIN:VEVENT\nUID:trip@other\nSUMMARY:Trip\nDTSTART;VALUE=DATE:20270201\nEND:VEVENT\nEND:VCALENDAR\n";

fn theirs() -> Draft {
    entries(THEIRS).into_iter().find(|e| e.id == "call@other").unwrap().draft
}

#[test]
fn a_new_title_changes_nothing_else() {
    let draft = Draft { title: "Weekly call".into(), ..theirs() };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft });
    let expected = THEIRS
        .replacen("SUMMARY;LANGUAGE=en:Call\n", "", 1)
        .replacen("DTSTAMP:20260101T000000Z\n", &format!("SUMMARY:Weekly call\nDTSTAMP:{NOW}\nLAST-MODIFIED:{NOW}\n"), 1)
        .replacen("SUMMARY:Call\n", "SUMMARY:Weekly call\n", 1)
        .replacen("20270106T170000\nDURATION:PT1H\n", &format!("20270106T170000\nDURATION:PT1H\nDTSTAMP:{NOW}\nLAST-MODIFIED:{NOW}\n"), 1);
    assert_eq!(after, expected);
}

#[test]
fn an_edit_that_changes_nothing_writes_nothing() {
    let same = Change::Edit { id: "call@other".into(), draft: theirs() };
    assert_eq!(changed(THEIRS, &same, "x", NOW).unwrap().0, None);
}

#[test]
fn a_moved_series_keeps_what_it_can() {
    if !in_zone("Europe/London", "a_moved_series_keeps_what_it_can") {
        return;
    }
    let old = theirs();
    assert_eq!((old.start, old.end, old.repeat), (at(2027, 1, 4, 15, 0), at(2027, 1, 4, 16, 0), Repeat::Weekly));
    // Two hours later on the same day: the exceptions follow the time.
    let later = Draft { start: at(2027, 1, 4, 17, 0), end: at(2027, 1, 4, 18, 30), ..old.clone() };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft: later });
    for line in ["DTSTART:20270104T170000", "DTEND:20270104T183000", "EXDATE:20270111T170000", "RECURRENCE-ID:20270106T170000", "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20270201T000000", "X-COLOR:tea\n\tl", "TRIGGER:-PT15M", "LOCATION:Room 4"] {
        assert!(after.contains(&format!("\n{line}\n")), "{line} in {after}");
    }
    assert_eq!(after.matches("DURATION").count(), 1, "only the moved repeat still has one");
    let on: Vec<String> = shown(&after, local(2027, 1, 1), local(2027, 1, 19)).iter().map(|o| o.start.format("%d %H:%M").to_string()).collect();
    assert_eq!(on, ["04 17:00", "06 17:00", "13 17:00", "18 17:00"], "the 11th is still left out");
    // From Monday to Tuesday: the rule's Monday goes along, Wednesday stays.
    let tuesday = Draft { start: at(2027, 1, 5, 15, 0), end: at(2027, 1, 5, 16, 0), ..old.clone() };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft: tuesday });
    assert!(after.contains("RRULE:FREQ=WEEKLY;BYDAY=TU,WE;"), "{after}");
    // Past the end of the series: the end moves too, or it would vanish.
    let spring = Draft { start: at(2027, 3, 1, 15, 0), end: at(2027, 3, 1, 16, 0), ..old.clone() };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft: spring });
    assert!(!shown(&after, local(2027, 3, 1), local(2027, 3, 2)).is_empty(), "{after}");
    // Whole days: dates everywhere.
    let whole = Draft { all_day: true, ..old };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft: whole });
    for line in ["DTSTART;VALUE=DATE:20270104", "DTEND;VALUE=DATE:20270105", "EXDATE;VALUE=DATE:20270111", "RECURRENCE-ID;VALUE=DATE:20270106", "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20270201"] {
        assert!(after.contains(&format!("\n{line}\n")), "{line} in {after}");
    }
}

#[test]
fn rules_follow_their_event_or_let_go_of_the_day() {
    let on = |d: NaiveDateTime| timed("x", d, 60, Repeat::Monthly);
    let (from, to) = (on(at(2027, 1, 5, 9, 0)), on(at(2027, 2, 9, 9, 0)));
    for (rule, moved) in [
        ("FREQ=MONTHLY;BYMONTHDAY=5,20", "FREQ=MONTHLY;BYMONTHDAY=9,20"),
        ("FREQ=MONTHLY;BYMONTHDAY=9,20;COUNT=4", "FREQ=MONTHLY;BYMONTHDAY=9,20;COUNT=4"),
        ("FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=5", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=9"),
        ("FREQ=MONTHLY;INTERVAL=2;BYDAY=1TU", "FREQ=MONTHLY;INTERVAL=2"),
        ("FREQ=WEEKLY;WKST=SU;BYDAY=TU", "FREQ=WEEKLY;WKST=SU;BYDAY=TU"),
    ] {
        assert_eq!(moved_rule(rule, &from, &to), moved);
    }
}

#[test]
fn a_series_can_stop_repeating_or_repeat_otherwise() {
    let once = Draft { repeat: Repeat::Never, ..theirs() };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft: once });
    assert!(!after.contains("RRULE") && !after.contains("EXDATE") && !after.contains("RECURRENCE-ID"), "{after}");
    assert_eq!(parse_ics(&after).iter().filter(|e| e.uid == "call@other").count(), 1);
    let daily = Draft { repeat: Repeat::Daily, ..theirs() };
    let after = make(THEIRS, Change::Edit { id: "call@other".into(), draft: daily });
    assert!(after.contains("\nRRULE:FREQ=DAILY\n") && after.matches("RRULE").count() == 1, "{after}");
}

#[test]
fn removing_takes_the_whole_series_and_only_that() {
    let after = make(THEIRS, Change::Remove { id: "call@other".into() });
    assert!(!after.contains("call@other") && after.contains("UID:trip@other") && after.contains("UID:todo@other") && after.contains("TZID:Europe/London"));
    assert_eq!(changed(&after, &Change::Remove { id: "call@other".into() }, "x", NOW).unwrap_err(), Problem::Unknown("call@other".into()));
    // Adding keeps the file's own line breaks.
    assert!(!add(THEIRS, timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never)).contains('\r'));
}

#[test]
fn an_event_is_found_by_the_start_of_its_id() {
    let cal = Calendar::read(THEIRS).unwrap();
    assert_eq!(cal.find("trip@other").unwrap(), "trip@other");
    assert_eq!(cal.find("call").unwrap(), "call@other", "a series and its moved repeat are one event");
    assert_eq!(cal.find("tri").unwrap_err(), Problem::Unknown("tri".into()), "too little to be meant");
    assert_eq!(cal.find("").unwrap_err(), Problem::Unknown(String::new()));
    let two = THEIRS.replace("trip@other", "call@mine");
    assert_eq!(Calendar::read(&two).unwrap().find("call").unwrap_err(), Problem::Ambiguous("call".into()));
}

#[test]
fn what_makes_no_event_is_refused() {
    let ok = timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never);
    let refused = |d: Draft| changed("", &Change::Add(d), "x", NOW).unwrap_err();
    assert_eq!(refused(Draft { title: " \t ".into(), ..ok.clone() }), Problem::NoTitle);
    assert_eq!(refused(Draft { title: "x".repeat(MAX_TITLE_BYTES + 1), ..ok.clone() }), Problem::LongTitle);
    assert_eq!(refused(Draft { end: at(2027, 1, 5, 9, 29), ..ok.clone() }), Problem::EndsFirst);
    assert_eq!(refused(Draft { all_day: true, end: at(2027, 1, 4, 23, 0), ..ok.clone() }), Problem::EndsFirst);
    assert_eq!(refused(Draft { start: at(-4, 1, 1, 0, 0), ..ok.clone() }), Problem::NoSuchDay);
    // On one day the times of whole days don't matter.
    assert_eq!(Draft { all_day: true, end: at(2027, 1, 5, 0, 0), ..ok }.problem(), None);
}

#[test]
fn a_broken_file_is_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let add = Change::Add(timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never));
    let cut = &THEIRS[..THEIRS.len() - 20];
    for bytes in [b"my shopping list".as_slice(), cut.as_bytes(), &[0xff, 0xfe, 0x00], b"BEGIN:VEVENT\nUID:a\nEND:VEVENT\n", b"BEGIN:VCALENDAR\nEND:VEVENT\nEND:VCALENDAR\n"] {
        std::fs::write(&path, bytes).unwrap();
        for change in [add.clone(), Change::Remove { id: "trip@other".into() }] {
            assert!(matches!(apply(&path, &change), Err(Problem::Unreadable(_))), "{:?}", String::from_utf8_lossy(bytes));
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    // The line that is wrong is named.
    std::fs::write(&path, "BEGIN:VCALENDAR\r\nVERSION:2.0\r\noh no\r\nEND:VCALENDAR\r\n").unwrap();
    assert!(apply(&path, &add).unwrap_err().to_string().contains("line 3"));
    // A link to nowhere may be a drive that isn't there now.
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(dir.path().join("gone/my.ics"), &path).unwrap();
    assert!(matches!(apply(&path, &add), Err(Problem::Unreadable(_))));
    assert!(path.symlink_metadata().unwrap().is_symlink() && !dir.path().join("gone").exists());
}

#[test]
fn the_file_is_made_with_the_first_event_and_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mandara").join(FILE_NAME);
    assert_eq!(load(&path), Ok(None));
    assert_eq!(apply(&path, &Change::Remove { id: "whatever".into() }).unwrap_err(), Problem::Unknown("whatever".into()));
    assert!(!path.parent().unwrap().exists(), "looking leaves nothing behind");
    let done = apply(&path, &Change::Add(timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never))).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!((done.entry.id.len(), done.events.len()), (36, 1));
    let first = done.revision;
    let id = done.entry.id;
    // The person's own choice of permissions stays.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let moved = timed("Dentist", at(2027, 1, 6, 9, 30), 45, Repeat::Never);
    let done = apply(&path, &Change::Edit { id: id[..8].into(), draft: moved.clone() }).unwrap();
    assert_eq!(done.entry, Entry { id: id.clone(), draft: moved });
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
    let done = apply(&path, &Change::Remove { id }).unwrap();
    assert_eq!((done.entry.draft.title.as_str(), done.events.len()), ("Dentist", 0));
    assert!(done.revision > first);
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "no temporary files");
}

#[test]
fn a_file_that_would_grow_too_large_to_read_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let text = add("", timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never));
    let room = super::super::MAX_ICS_BYTES as usize - text.len();
    // Lines nobody shows: an unknown property, as long as the room allows.
    let filler = format!("X-FILLER:{}\r\n", "x".repeat(room - "X-FILLER:\r\n".len()));
    let full = text.replacen("CALSCALE:GREGORIAN\r\n", &format!("CALSCALE:GREGORIAN\r\n{filler}"), 1);
    std::fs::write(&path, &full).unwrap();
    assert_eq!(full.len() as u64, super::super::MAX_ICS_BYTES);
    assert!(matches!(apply(&path, &Change::Add(timed("One more", at(2027, 1, 6, 9, 30), 45, Repeat::Never))), Err(Problem::Io(_))));
    assert!(load(&path).unwrap().as_deref() == Some(full.as_str()));
}

#[test]
fn an_event_that_does_not_show_is_refused_before_the_file_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let cancelled = add("", timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never)).replace("SUMMARY:", "STATUS:CANCELLED\r\nSUMMARY:");
    std::fs::write(&path, &cancelled).unwrap();
    assert_eq!(apply(&path, &Change::Remove { id: "new-id-1".into() }).unwrap_err(), Problem::Unknown("new-id-1".into()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), cancelled);
}

#[test]
fn what_was_read_and_changed_counts_in_the_order_the_file_saw() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (nothing, before) = load_counted(&path);
    assert_eq!(nothing, Ok(None));
    let done = apply(&path, &Change::Add(timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never))).unwrap();
    // Another program's change, after ours and before we read again.
    std::fs::write(&path, "").unwrap();
    let (theirs, after) = load_counted(&path);
    assert_eq!(theirs, Ok(Some(String::new())));
    assert!(before < done.revision && done.revision < after);
}

#[test]
fn quick_changes_never_lose_each_other() {
    const EACH: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    std::thread::scope(|s| {
        for n in 0..4 {
            let path = &path;
            s.spawn(move || {
                for i in 0..EACH {
                    apply(path, &Change::Add(timed(&format!("{n}-{i}"), at(2027, 1, 5, 9, 30), 45, Repeat::Never))).unwrap();
                }
            });
        }
    });
    let all = entries(&load(&path).unwrap().unwrap());
    let ids: std::collections::HashSet<_> = all.iter().map(|e| &e.id).collect();
    assert_eq!((all.len(), ids.len()), (4 * EACH, 4 * EACH));
}

#[test]
fn a_failed_write_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("mandara");
    let path = folder.join(FILE_NAME);
    apply(&path, &Change::Add(timed("One", at(2027, 1, 5, 9, 30), 45, Repeat::Never))).unwrap();
    let before = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = apply(&path, &Change::Add(timed("Two", at(2027, 1, 5, 9, 30), 45, Repeat::Never)));
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Root may write anywhere.
    if let Err(problem) = result {
        assert!(matches!(problem, Problem::Io(_)), "{problem:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
fn an_edit_starts_from_what_the_file_says_now() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mandara").join(FILE_NAME);
    let later = |mut d: Draft| {
        d.repeat = Repeat::Weekly;
        Ok(d)
    };
    assert_eq!(edit(&path, "call@other", later).unwrap_err(), Problem::Unknown("call@other".into()));
    assert!(!path.parent().unwrap().exists());
    let id = apply(&path, &Change::Add(timed("Dentist", at(2027, 1, 5, 9, 30), 45, Repeat::Never))).unwrap().entry.id;
    // Another program renames it meanwhile.
    std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace("SUMMARY:Dentist", "SUMMARY:Dr Salma")).unwrap();
    let done = edit(&path, &id[..6], later).unwrap();
    assert_eq!((done.entry.draft.title.as_str(), done.entry.draft.repeat), ("Dr Salma", Repeat::Weekly));
    assert_eq!(find(&path, &id).unwrap(), done.entry);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(edit(&path, &id, |_| Err(Problem::Asked("no".into()))).unwrap_err(), Problem::Asked("no".into()));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// Berlin skips 02:00 to 03:00 on 28 March 2027 and has it twice on
/// 31 October.
#[test]
fn clock_times_stay_when_the_clocks_change() {
    if !in_zone("Europe/Berlin", "clock_times_stay_when_the_clocks_change") {
        return;
    }
    let text = add("", timed("Medicine", at(2027, 3, 26, 9, 30), 60, Repeat::Daily));
    let text = add(&text, timed("Backup", at(2027, 3, 26, 2, 30), 60, Repeat::Daily)).replacen("UID:new-id-1", "UID:first", 1);
    let clock = |title: &str, from, to| -> Vec<String> { shown(&text, from, to).iter().filter(|o| o.summary == title).map(|o| format!("{}-{}", o.start.format("%d %H:%M"), o.end.format("%H:%M"))).collect() };
    let (from, to) = (local(2027, 3, 27), local(2027, 3, 30));
    assert_eq!(clock("Medicine", from, to), ["27 09:30-10:30", "28 09:30-10:30", "29 09:30-10:30"]);
    // An hour that doesn't exist moves on, and the days after are there.
    assert_eq!(clock("Backup", from, to), ["27 02:30-03:30", "28 03:30-04:30", "29 02:30-03:30"]);
    let (from, to) = (local(2027, 10, 30), local(2027, 11, 2));
    assert_eq!(clock("Medicine", from, to), ["30 09:30-10:30", "31 09:30-10:30", "01 09:30-10:30"]);
    assert_eq!(clock("Backup", from, to).len(), 3, "once on the day with two");
}

/// Cairo's clocks jump at midnight: 30 April 2027 starts at 01:00.
#[test]
fn a_day_without_a_midnight_is_still_a_day() {
    if !in_zone("Africa/Cairo", "a_day_without_a_midnight_is_still_a_day") {
        return;
    }
    let day = NaiveDate::from_ymd_opt(2027, 4, 30).unwrap();
    assert_eq!(local(2027, 4, 30).with_timezone(&Utc).naive_utc(), at(2027, 4, 29, 22, 0), "01:00 there");
    let text = add("", days("Trip", at(2027, 4, 29, 0, 0), at(2027, 4, 30, 0, 0), Repeat::Never));
    let on = |d| shown(&text, local(2027, 4, d), if d == 30 { local(2027, 5, 1) } else { local(2027, 4, d + 1) }).len();
    assert_eq!([on(28), on(29), on(30)], [0, 1, 1]);
    assert!(shown(&text, local(2027, 5, 1), local(2027, 5, 2)).is_empty());
    assert_eq!(entries(&text)[0].draft.end.date(), day);
}

#[test]
fn the_31st_and_29_february_skip_what_has_none() {
    let text = add("", timed("Rent", at(2027, 1, 31, 9, 0), 60, Repeat::Monthly));
    let months: Vec<u32> = shown(&text, local(2027, 1, 1), local(2028, 1, 1)).iter().map(|o| o.start.month()).collect();
    assert_eq!(months, [1, 3, 5, 7, 8, 10, 12]);
    let text = add("", days("Leap day", at(2028, 2, 29, 0, 0), at(2028, 2, 29, 0, 0), Repeat::Yearly));
    let years: Vec<i32> = shown(&text, local(2028, 1, 1), local(2037, 1, 1)).iter().map(|o| o.start.year()).collect();
    assert_eq!(years, [2028, 2032, 2036]);
}

#[test]
fn json_says_whose_event_it_is() {
    let text = add("", days("Trip", at(2027, 1, 5, 0, 0), at(2027, 1, 7, 0, 0), Repeat::Never));
    let json = shown(&text, local(2027, 1, 5), local(2027, 1, 6))[0].to_json();
    assert_eq!((&json["source"], &json["own"], &json["uid"]), (&serde_json::Value::Null, &json!(true), &json!("new-id-1")));
    let entry = entries(&text)[0].to_json();
    assert_eq!(entry, json!({ "id": "new-id-1", "title": "Trip", "all_day": true, "start": "2027-01-05", "end": "2027-01-07", "repeat": "never" }));
}
