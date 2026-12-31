// AI agents: follow the rules for plugin code in docs/performance.md.

use super::*;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, d).unwrap()
}

fn at(d: u32, h: u32, m: u32) -> NaiveDateTime {
    day(d).and_time(time(h, m))
}

fn time(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

#[test]
fn a_new_event_starts_at_the_next_full_hour() {
    let f = Fields::new(day(5), time(9, 12));
    assert_eq!((f.start, f.end(), f.all_day, f.repeat), (at(5, 10, 0), at(5, 11, 0), false, Repeat::Never));
    // Late in the evening it stays on the chosen day and ends after midnight.
    let f = Fields::new(day(5), time(23, 40));
    assert_eq!((f.start, f.end()), (at(5, 23, 0), at(6, 0, 0)));
}

#[test]
fn the_end_follows_the_start_and_never_comes_first() {
    let mut f = Fields::new(day(5), time(9, 0));
    f.set_end(at(5, 11, 30));
    f.set_time(Row::Start, time(14, 0));
    assert_eq!(f.end(), at(5, 15, 30), "moving the start keeps the length");
    f.set_day(Row::Start, day(8));
    assert_eq!((f.start, f.end()), (at(8, 14, 0), at(8, 15, 30)));
    // An earlier time is the next day's; back again is the same day.
    f.set_time(Row::End, time(13, 0));
    assert_eq!((f.end(), f.day(Row::End)), (at(9, 13, 0), day(9)));
    f.set_time(Row::End, time(16, 0));
    assert_eq!(f.end(), at(8, 16, 0));
    f.set_day(Row::End, day(3));
    assert_eq!(f.end(), at(8, 16, 0), "a day before the start is the start's");
    for h in 0..24 {
        f.set_time(Row::End, time(h, 0));
        assert_eq!(f.draft("x").problem(), None);
    }
}

#[test]
fn whole_days_keep_their_length_and_the_times_for_later() {
    let mut f = Fields::new(day(5), time(9, 0));
    f.all_day = true;
    f.set_day(Row::End, day(7));
    f.set_day(Row::Start, day(10));
    let draft = f.draft(" Trip ");
    assert_eq!((draft.title.as_str(), draft.all_day, draft.start.date(), draft.end.date()), ("Trip", true, day(10), day(12)));
    assert_eq!(draft.problem(), None);
    f.set_day(Row::End, day(1));
    assert_eq!(f.day(Row::End), day(10));
    f.all_day = false;
    assert_eq!((f.start, f.end()), (at(10, 10, 0), at(10, 11, 0)));
}

#[test]
fn an_event_opens_as_it_is() {
    let timed = Draft { title: "Call".into(), all_day: false, start: at(5, 23, 0), end: at(7, 1, 15), repeat: Repeat::Weekly };
    assert_eq!(Fields::of(&timed, time(9, 0)).draft("Call"), timed);
    let days = Draft { title: "Trip".into(), all_day: true, start: at(5, 0, 0), end: at(7, 0, 0), repeat: Repeat::Never };
    let mut f = Fields::of(&days, time(9, 0));
    assert_eq!((f.day(Row::Start), f.day(Row::End)), (day(5), day(7)));
    f.all_day = false;
    assert_eq!((f.start, f.end()), (at(5, 10, 0), at(7, 11, 0)), "sensible times when it gets some");
}

#[test]
fn only_what_the_person_changed_is_saved() {
    let opened = Draft { title: "Call".into(), all_day: false, start: at(5, 9, 0), end: at(5, 10, 0), repeat: Repeat::Weekly };
    let theirs = Draft { title: "Call Salma".into(), start: at(6, 9, 0), end: at(6, 10, 0), ..opened.clone() };
    let out = merged(&opened, Draft { repeat: Repeat::Daily, ..opened.clone() }, theirs.clone());
    assert_eq!(out, Draft { repeat: Repeat::Daily, ..theirs.clone() });
    let out = merged(&opened, Draft { end: at(5, 12, 0), ..opened.clone() }, theirs);
    assert_eq!((out.title.as_str(), out.start, out.end), ("Call Salma", at(5, 9, 0), at(5, 12, 0)));
}

#[test]
fn whole_days_never_take_the_forms_times_for_a_change() {
    let day = |d| Draft { title: "Trip".into(), all_day: true, start: at(d, 0, 0), end: at(d, 0, 0), repeat: Repeat::Never };
    // The form keeps times beside its days, for when it is given some.
    let typed = Draft { title: "Long trip".into(), start: at(5, 9, 0), end: at(5, 10, 0), ..day(5) };
    let out = merged(&day(5), typed.clone(), day(6));
    assert_eq!((out.title.as_str(), out.start.date(), out.end.date()), ("Long trip", super::tests::day(6), super::tests::day(6)), "moved elsewhere meanwhile");
    let out = merged(&day(5), Draft { end: at(7, 10, 0), ..typed }, day(6));
    assert_eq!((out.start.date(), out.end.date()), (super::tests::day(5), super::tests::day(7)), "a day the person changed");
}

#[test]
fn steps_go_round_the_clock_and_land_on_fives() {
    assert_eq!(stepped(time(23, 30), Part::Hour, 1, false), time(0, 30));
    assert_eq!(stepped(time(9, 32), Part::Minute, 1, false), time(9, 35));
    assert_eq!(stepped(time(9, 32), Part::Minute, -1, false), time(9, 30));
    assert_eq!(stepped(time(9, 30), Part::Minute, -1, false), time(9, 25));
    assert_eq!(stepped(time(9, 55), Part::Minute, 1, false), time(10, 0));
    assert_eq!(stepped(time(9, 55), Part::Minute, 1, true), time(9, 56));
    assert_eq!(stepped(time(9, 30), Part::Half, 1, false), time(21, 30));
}

#[test]
fn times_can_be_typed() {
    let type_in = |start: NaiveTime, part: Part, digits: &[u32], clock_24h: bool| {
        digits.iter().fold((start, part, None), |(t, part, before), d| typed(t, part, before, *d, clock_24h))
    };
    let (hour, minute) = (Part::Hour, Part::Minute);
    assert_eq!(type_in(time(9, 30), hour, &[1], true), (time(1, 30), hour, Some(1)), "a second digit may follow");
    assert_eq!(type_in(time(9, 30), hour, &[1, 7], true), (time(17, 30), minute, None));
    assert_eq!(type_in(time(9, 30), hour, &[8], true), (time(8, 30), minute, None), "80 is no hour");
    assert_eq!(type_in(time(9, 30), hour, &[8, 4, 5], true), (time(8, 45), minute, None), "on to the minutes");
    assert_eq!(type_in(time(9, 30), hour, &[2, 5, 0], true), (time(2, 50), minute, None), "25 is no hour either");
    assert_eq!(type_in(time(9, 30), minute, &[0, 5], true), (time(9, 5), minute, None));
    assert_eq!(type_in(time(9, 30), minute, &[4, 5], true), (time(9, 45), minute, None));
    // Twelve hours keep the half of the day.
    assert_eq!(type_in(time(21, 30), hour, &[1, 2], false), (time(12, 30), minute, None));
    assert_eq!(type_in(time(9, 30), hour, &[1, 2], false), (time(0, 30), minute, None));
    assert_eq!(type_in(time(21, 0), hour, &[1, 3, 0], false), (time(13, 30), minute, None), "1:30 PM");
    assert_eq!(type_in(time(21, 30), hour, &[7], false), (time(19, 30), minute, None));
    assert_eq!([digit('7'), digit('٧'), digit('۷'), digit('x')], [Some(7), Some(7), Some(7), None]);
}

#[test]
fn arrows_follow_the_parts_on_screen() {
    assert_eq!(Part::Hour.step(1, true, false), Part::Minute);
    assert_eq!(Part::Minute.step(1, true, false), Part::Minute, "no AM or PM on a 24-hour clock");
    assert_eq!(Part::Minute.step(1, false, false), Part::Half);
    assert_eq!(Part::Hour.step(-1, false, true), Part::Half, "AM and PM are left of an Arabic time");
    assert_eq!(Part::Minute.step(1, false, true), Part::Minute);
}

#[test]
fn a_right_to_left_note_gets_a_row_for_every_line_it_wraps_to() {
    let rows = |widths: &[f32]| rows_of(widths.iter().copied(), 5.0, 100.0);
    assert_eq!((rows(&[]), rows(&[40.0]), rows(&[40.0, 55.0])), (0, 1, 1));
    // The space between two words counts too.
    assert_eq!(rows(&[40.0, 56.0]), 2);
    // A word wider than the column has a row of its own.
    assert_eq!(rows(&[30.0, 140.0, 30.0, 30.0]), 3);
}

#[test]
fn an_evening_that_ends_after_midnight_is_one_whole_day() {
    let mut f = Fields::new(day(5), time(22, 30));
    assert_eq!(f.end(), at(6, 0, 0));
    f.set_all_day(true);
    assert_eq!((f.day(Row::Start), f.day(Row::End), f.draft("x").end.date()), (day(5), day(5), day(5)));
    f.set_all_day(false);
    assert_eq!((f.start, f.end()), (at(5, 23, 0), at(6, 0, 0)), "its times are still there");
    f.set_end(at(7, 9, 0));
    f.set_all_day(true);
    assert_eq!(f.day(Row::End), day(7), "a longer one keeps its days");
}

/// The form as the panel shows it, under the panel's keys.
struct Panel(FocusHandle);

impl gpui::Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        follow_focus(window, cx);
        let config = crate::state::config(cx).read(cx).snapshot();
        let opts = Opts::of(&config, cx);
        let palette = mandara_theme::engine::default_palette(true);
        let form = card(&Frame { opts, pattern: "%H:%M", today: day(5), width: 340.0, radius: 12.0, numbers: None }, &palette, window, cx);
        div()
            .size_full()
            .track_focus(&self.0)
            .capture_key_down(|e, window, cx| {
                if capture(e, window, cx) {
                    cx.stop_propagation();
                }
            })
            .children(form.map(|(form, _)| form))
    }
}

/// Presses and releases each key, with a frame after it.
fn press(keys: &[&'static str], panel: &Entity<Panel>, cx: &mut gpui::VisualTestContext) {
    for key in keys {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        cx.simulate_event(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false });
        frame(panel, cx);
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        frame(panel, cx);
    }
}

fn frame(panel: &Entity<Panel>, cx: &mut gpui::VisualTestContext) {
    panel.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
}

/// Waits for the thread that writes the file.
fn saved(panel: &Entity<Panel>, cx: &mut gpui::VisualTestContext) {
    for _ in 0..500 {
        if !with(|f| f.saving).unwrap_or(false) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    frame(panel, cx);
}

#[gpui::test]
fn the_form_works_from_the_keyboard_alone(cx: &mut gpui::TestAppContext) {
    let (_dir, path) = crate::calendar::tests::calendar(cx);
    let (panel, cx) = cx.add_window_view(|_, cx| Panel(cx.focus_handle()));
    let events = || own::load(&path).unwrap().map_or_else(Vec::new, |text| own::parse(&text).0);

    cx.update(|_, cx| open_new(day(5), cx));
    frame(&panel, cx);
    press(&["enter"], &panel, cx);
    assert_eq!(with(|f| f.problem.clone()).unwrap().unwrap().as_ref(), "Give the event a title");
    assert!(!path.exists(), "nothing is written for an event without a title");
    cx.simulate_input("Dentist");
    frame(&panel, cx);
    assert!(with(|f| f.problem.is_none()).unwrap(), "typing a title answers it");

    // Tab: the switch. One press turns it, the next turns it back.
    press(&["tab", "space"], &panel, cx);
    assert!(with(|f| f.fields.all_day).unwrap());
    press(&["space"], &panel, cx);
    assert!(!with(|f| f.fields.all_day).unwrap());
    // Round the form and back to the title.
    let title = with(|f| f.title.clone()).unwrap();
    press(&["shift-tab"], &panel, cx);
    assert!(cx.update(|window, cx| title.read(cx).focus_handle().is_focused(window)));
    press(&["enter"], &panel, cx);
    saved(&panel, cx);
    assert!(!is_open(), "a saved form closes");
    assert_eq!(events().iter().map(|e| e.summary.as_str()).collect::<Vec<_>>(), ["Dentist"]);

    // Delete asks once: a single press never deletes.
    let uid = events()[0].uid.clone();
    cx.update(|_, cx| open_own(&uid, cx));
    frame(&panel, cx);
    cx.update(|window, cx| with(|f| f.handles.delete.clone()).unwrap().focus(window, cx));
    frame(&panel, cx);
    press(&["enter"], &panel, cx);
    assert!(with(|f| f.asking && !f.saving).unwrap());
    assert_eq!(events().len(), 1);
    press(&["enter"], &panel, cx);
    saved(&panel, cx);
    assert!(!is_open() && events().is_empty());
}

#[gpui::test]
fn what_is_changed_while_saving_stays_for_the_next_save(cx: &mut gpui::TestAppContext) {
    let (_dir, path) = crate::calendar::tests::calendar(cx);
    let (panel, cx) = cx.add_window_view(|_, cx| Panel(cx.focus_handle()));
    let events = || own::load(&path).unwrap().map_or_else(Vec::new, |text| own::parse(&text).0);
    cx.update(|_, cx| open_new(day(5), cx));
    frame(&panel, cx);
    cx.simulate_input("Dentist");
    frame(&panel, cx);
    cx.update(|_, cx| {
        save(cx);
        update(cx, |f| f.fields.repeat = Repeat::Weekly);
    });
    saved(&panel, cx);
    assert_eq!(events().iter().map(|e| e.summary.as_str()).collect::<Vec<_>>(), ["Dentist"]);
    assert!(with(|f| f.editing.is_some() && f.fields.repeat == Repeat::Weekly).unwrap(), "the form stays, on the event it saved");
    cx.update(|_, cx| save(cx));
    saved(&panel, cx);
    assert!(!is_open());
    let events = events();
    assert!(events.len() == 1 && Draft::of(&events[0]).repeat == Repeat::Weekly, "changed, not added again");
}

#[gpui::test]
fn a_failed_save_is_shown_and_keeps_what_was_typed(cx: &mut gpui::TestAppContext) {
    let (_dir, path) = crate::calendar::tests::calendar(cx);
    let (panel, cx) = cx.add_window_view(|_, cx| Panel(cx.focus_handle()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "not a calendar\n").unwrap();
    cx.update(|_, cx| open_new(day(5), cx));
    frame(&panel, cx);
    cx.simulate_input("Dentist");
    press(&["enter"], &panel, cx);
    saved(&panel, cx);
    let (problem, title) = with(|f| (f.problem.clone(), f.title.clone())).expect("the form stays");
    assert!(problem.unwrap().contains("left alone"));
    assert_eq!(cx.update(|_, cx| title.read(cx).value.clone()), "Dentist");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a calendar\n");
    press(&["escape"], &panel, cx);
    assert!(!is_open(), "Esc leaves the form");
}

#[test]
fn small_touchpad_moves_add_up_to_one_step() {
    let mut wheel = 0.0;
    assert_eq!([0.4, 0.4, 0.4].map(|t| turned(&mut wheel, t)), [0, 0, 1]);
    assert_eq!(turned(&mut wheel, -0.5), 0, "turning back forgets what was left");
    assert_eq!(turned(&mut wheel, -0.5), -1);
    assert_eq!(turned(&mut wheel, 1.0), 1, "one notch of a wheel is one step");
}
