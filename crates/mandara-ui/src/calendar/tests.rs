use super::*;
use chrono::{NaiveDate, TimeDelta};
use gpui::TestAppContext;
use mandara_services::calendar::own::{Change, Repeat};

/// The calendar store over a config of its own, the person's file in a
/// temporary folder.
pub(crate) fn calendar(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data/my-events.ics");
    let config = mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap();
    // The file is written on a thread of its own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::state::init_state(config, cx);
        init_at(path.clone(), cx);
    });
    cx.run_until_parked();
    (dir, path)
}

fn draft(title: &str, day: u32) -> Draft {
    let start = NaiveDate::from_ymd_opt(2027, 1, day).unwrap().and_hms_opt(9, 30, 0).unwrap();
    Draft { title: title.into(), all_day: false, start, end: start + TimeDelta::hours(1), repeat: Repeat::Never }
}

fn titles(cx: &mut TestAppContext) -> Vec<String> {
    let at = |day| calendar::day_start(NaiveDate::from_ymd_opt(2027, 1, day).unwrap());
    cx.update(|cx| store(cx).unwrap().read(cx).between(at(1), at(31)).into_iter().map(|o| o.summary).collect())
}

async fn change(change: Change, cx: &mut TestAppContext) -> Result<Entry, Problem> {
    let task = cx.update(|cx| change_own(move |path| own::apply(&path, &change), cx));
    task.await
}

#[gpui::test]
async fn nothing_is_there_until_an_event_is_added(cx: &mut TestAppContext) {
    let (_dir, path) = calendar(cx);
    let (has, there, before) = cx.update(|cx| {
        let s = store(cx).unwrap();
        let s = s.read(cx);
        (s.has_sources(), s.own_there, s.generation)
    });
    assert!(!has && !there && !path.parent().unwrap().exists());
    let entry = change(Change::Add(draft("Dentist", 5)), cx).await.unwrap();
    assert_eq!(titles(cx), ["Dentist"], "it shows without a reload");
    cx.update(|cx| {
        let s = store(cx).unwrap();
        let s = s.read(cx);
        assert!(s.has_sources() && s.own_there && s.generation > before);
        assert_eq!(s.own_draft(&entry.id), Some(entry.draft.clone()));
        assert_eq!(s.own_draft("someone-elses"), None);
    });
    change(Change::Remove { id: entry.id }, cx).await.unwrap();
    assert!(titles(cx).is_empty());
    assert!(!cx.update(|cx| store(cx).unwrap().read(cx).has_sources()), "the calendar looks as before");
}

#[gpui::test]
async fn a_change_leaves_the_other_calendars_alone(cx: &mut TestAppContext) {
    let (dir, _path) = calendar(cx);
    let theirs = dir.path().join("work.ics");
    std::fs::write(&theirs, "BEGIN:VEVENT\nUID:w\nSUMMARY:Work\nDTSTART;VALUE=DATE:20270106\nEND:VEVENT\n").unwrap();
    cx.update(|cx| {
        update_config(cx, move |c| c.calendar.sources.push(CalendarSource { name: "Work".into(), location: theirs.display().to_string(), color: "#336699".into(), enabled: true }));
    });
    cx.run_until_parked();
    assert_eq!(titles(cx), ["Work"]);
    change(Change::Add(draft("Dentist", 5)), cx).await.unwrap();
    assert_eq!(titles(cx), ["Dentist", "Work"]);
    cx.update(|cx| {
        let cfg = config(cx).read(cx).snapshot();
        let colors = SourceColors::of(&cfg.calendar);
        assert_eq!(colors.get(0), Color::from_hex("#336699").ok());
        assert_eq!(colors.get(OWN), Color::from_hex(mandara_config::desktop::defaults::MY_EVENTS_COLOR).ok());
        assert_eq!(colors.get(7), None);
    });
    // Loading everything again keeps both, each once.
    cx.update(|cx| {
        let cfg = config(cx).read(cx).snapshot();
        store(cx).unwrap().update(cx, |s, cx| s.reload(&cfg.calendar, cx));
    });
    cx.run_until_parked();
    assert_eq!(titles(cx), ["Dentist", "Work"]);
}

#[gpui::test]
async fn a_change_during_a_reload_is_not_lost(cx: &mut TestAppContext) {
    let (_dir, path) = calendar(cx);
    change(Change::Add(draft("One", 5)), cx).await.unwrap();
    // The reload reads the file, then a change lands before it is applied.
    let read = read_own(&path);
    let two = own::apply(&path, &Change::Add(draft("Two", 6))).unwrap();
    let three = own::apply(&path, &Change::Add(draft("Three", 7))).unwrap();
    assert!(read.revision < two.revision && two.revision < three.revision);
    cx.update(|cx| {
        store(cx).unwrap().update(cx, |s, cx| {
            s.own_changed(three, cx);
            s.own_changed(two, cx);
        });
    });
    assert_eq!(titles(cx), ["One", "Two", "Three"], "the later change stays, whichever lands last");
}

#[gpui::test]
async fn a_reload_counts_as_done_only_once_it_landed(cx: &mut TestAppContext) {
    let (_dir, _path) = calendar(cx);
    let asked = cx.update(|cx| {
        let cfg = config(cx).read(cx).snapshot();
        store(cx).unwrap().update(cx, |s, cx| {
            s.reload(&cfg.calendar, cx);
            // Asked again before the first one landed: only this one will.
            s.reload(&cfg.calendar, cx);
            s.reload_seq
        })
    });
    let own = cx.update(|cx| change_own(|path| own::apply(&path, &Change::Add(draft("Dentist", 5))), cx));
    let early = cx.update(|cx| store(cx).unwrap().read(cx).reloaded);
    assert!(early < asked);
    own.await.unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(store(cx).unwrap().read(cx).reloaded, asked));
    assert_eq!(titles(cx), ["Dentist"]);
}

#[gpui::test]
async fn events_switched_off_stay_out_of_sight(cx: &mut TestAppContext) {
    let (_dir, path) = calendar(cx);
    cx.update(|cx| update_config(cx, |c| c.calendar.enabled = false));
    cx.run_until_parked();
    change(Change::Add(draft("Dentist", 5)), cx).await.unwrap();
    assert!(path.exists() && titles(cx).is_empty());
    cx.update(|cx| update_config(cx, |c| c.calendar.enabled = true));
    cx.run_until_parked();
    assert_eq!(titles(cx), ["Dentist"]);
}

#[gpui::test]
async fn a_file_that_cant_be_read_is_reported(cx: &mut TestAppContext) {
    let (_dir, path) = calendar(cx);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "BEGIN:VCALENDAR\nBEGIN:VEVENT\n").unwrap();
    cx.update(|cx| {
        let cfg = config(cx).read(cx).snapshot();
        store(cx).unwrap().update(cx, |s, cx| s.reload(&cfg.calendar, cx));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let s = store(cx).unwrap();
        assert!(matches!(&s.read(cx).errors[..], [(OWN, why)] if why.contains("left alone")), "{:?}", s.read(cx).errors);
    });
    assert!(matches!(change(Change::Add(draft("Dentist", 5)), cx).await, Err(Problem::Unreadable(_))));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "BEGIN:VCALENDAR\nBEGIN:VEVENT\n");
}
