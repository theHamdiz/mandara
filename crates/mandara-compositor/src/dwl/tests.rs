//! `tests/fixtures/dwl/status.txt` is what a real dwl 0.9 wrote to
//! `dwl -s`, headless with two outputs: two windows opened, one moved to tag
//! 2, monocle picked, tag 3 viewed, tag 1 added to it, the other output
//! focused and switched to tag 4, focus back, and fullscreen.

use super::ipc::{Ask, Report, Request, manager, output, plan};
use super::status::Status;
use super::*;

const RECORDED: &str = include_str!("../../tests/fixtures/dwl/status.txt");

fn tags(nav: &NavigationModel) -> (Vec<(u32, bool, bool)>, &str) {
    let NavigationModel::BitmaskTags { tags, active_layout, .. } = nav else { panic!("{nav:?}") };
    (tags.iter().map(|t| (t.id, t.active, t.occupied)).collect(), active_layout)
}

#[test]
fn the_recorded_status_reads_back_as_it_happened() {
    let mut status = Status::default();
    let mut seen = Vec::new();
    for line in RECORDED.lines() {
        if let Some(output) = status.line(line) {
            let view = status.view(|_| true);
            let o = view.outputs[output].clone();
            seen.push((output.to_string(), o));
        }
    }
    let two: Vec<&Output> = seen.iter().filter(|(name, _)| name == "HEADLESS-2").map(|(_, o)| o).collect();
    assert!(two.iter().any(|o| o.title == "first window" && o.app_id == "one" && o.window_tags() == [1]));
    assert!(two.iter().any(|o| o.title == "second: a=b 100%" && o.app_id == "two"), "a title keeps its spaces and signs");
    assert!(two.iter().any(|o| o.symbol == "[1]") && two.iter().any(|o| o.symbol == "[M]"), "monocle counts its windows in its symbol");
    assert!(two.iter().any(|o| o.fullscreen));
    // Tags 1 and 3 viewed together.
    let both = two.iter().find(|o| o.shown() == 0b101 && o.has_window()).unwrap();
    assert_eq!(both.tags.iter().map(|t| t.occupied).collect::<Vec<_>>(), [true, true, false]);
    // The other output was selected for a while, on tag 4.
    assert!(seen.iter().any(|(name, o)| name == "HEADLESS-1" && o.selected && o.shown() == 0b1000));

    let end = status.view(|_| true);
    assert_eq!(end.selected().unwrap().0, "HEADLESS-2");
    assert_eq!(end.focused_windows().count(), 0, "both windows closed");
    let nav = end.navigation("HEADLESS-2");
    let (tags, layout) = tags(&nav);
    assert_eq!(tags, [(1, true, false), (2, false, false), (3, true, false), (4, false, false)], "as many tags as were seen in use, on any output");
    assert_eq!(layout, "[M]");
    assert!(!end.control);
}

#[test]
fn a_block_survives_being_passed_on() {
    let mut first = Status::default();
    let mut second = Status::default();
    for line in RECORDED.lines() {
        if let Some(output) = first.line(line) {
            let block = first.block(output).unwrap();
            block.lines().for_each(|line| {
                second.line(line);
            });
            assert_eq!(first.view(|_| true).outputs[output], second.view(|_| true).outputs[output]);
        }
    }
    assert_eq!(first.outputs().collect::<Vec<_>>(), ["HEADLESS-1", "HEADLESS-2"]);
}

#[test]
fn only_a_complete_block_counts() {
    let mut s = Status::default();
    let whole = ["A title x", "A appid y", "A fullscreen 0", "A floating 1", "A selmon 1", "A tags 1 1 1 0", "A layout []="];
    assert!(whole[..6].iter().all(|l| s.line(l).is_none()));
    assert_eq!(s.line(whole[6]), Some("A"));
    assert!(whole.iter().all(|l| s.line(l).is_none()), "the same again changes nothing");
    // The pipe was full: the masks are cut short, and the next line is lost.
    assert!(s.line("A tags 3 1").is_none());
    assert!(s.line("A layout ><>").is_none(), "no masks since the last layout");
    assert_eq!(s.view(|_| true).outputs["A"].symbol, "[]=");
    // Nonsense and other programs' lines.
    for line in ["", " ", "A", "A tags 1 1 1 x", "A tags 1 1 1 0 0", "A tags 4294967295 1 1 0", "A selmon 2", "hello world", " title x"] {
        assert!(s.line(line).is_none(), "{line:?}");
    }
    assert!(s.line("A tags 3 2 2 0").is_none());
    assert_eq!(s.line("A layout []="), Some("A"));
    assert_eq!(s.view(|_| true).outputs["A"].shown(), 0b10);
    assert!(s.view(|name| name != "A").outputs.is_empty(), "only outputs that exist");
}

/// A window title with line breaks can imitate status lines, but dwl's own
/// come after it, and invented outputs never reach the bar or pile up.
#[test]
fn a_title_cannot_forge_a_state() {
    let mut s = Status::default();
    let text = "A title x\nA tags 0 256 0 0\nA layout fake\nA appid evil\nA fullscreen 0\nA floating 0\nA selmon 1\nA tags 1 1 1 0\nA layout []=";
    text.lines().for_each(|l| {
        s.line(l);
    });
    let a = &s.view(|_| true).outputs["A"];
    assert_eq!((a.shown(), a.symbol.as_str()), (1, "[]="));
    for i in 0..1000 {
        s.line(&format!("fake{i} tags 1 1 1 0"));
        s.line(&format!("fake{i} layout x"));
    }
    assert!(s.outputs().count() <= 32);
    let long = format!("A title {}", "é".repeat(10_000));
    s.line(&long);
    s.line("A tags 1 1 1 0");
    s.line("A layout []=");
    assert!(s.view(|_| true).outputs["A"].title.len() <= 4096);
}

/// The object's events as dwl 0.9 with the `ipc` patch sends them.
fn report() -> Report {
    let mut r = Report::default();
    r.watch(7);
    r.manager_event(manager::Event::Tags { amount: 5 });
    for name in ["[]=", "><>", "[M]"] {
        r.manager_event(manager::Event::Layout { name: name.into() });
    }
    r.output_event(7, output::Event::Active { active: 1 });
    for tag in 0..5 {
        let (state, clients, focused) = match tag {
            0 => (1, 2, 1),
            3 => (2, 1, 0),
            _ => (0, 0, 0),
        };
        r.output_event(7, output::Event::Tag { tag, state, clients, focused });
    }
    r.output_event(7, output::Event::Layout { layout: 2 });
    r.output_event(7, output::Event::Title { title: "~".into() });
    r.output_event(7, output::Event::Appid { appid: "foot".into() });
    r.output_event(7, output::Event::LayoutSymbol { layout: "[2]".into() });
    r.output_event(7, output::Event::FocusedGeometry { x: 1, y: 2, width: 3, height: 4 });
    r
}

#[test]
fn the_object_counts_on_its_frame() {
    let mut r = report();
    let name = |id| (id == 7).then_some("DP-1");
    assert!(r.view(name).outputs.is_empty(), "nothing before the frame");
    assert!(r.output_event(7, output::Event::Frame));
    assert!(!r.output_event(7, output::Event::Frame), "nothing changed since");
    let view = r.view(name);
    assert!(view.control);
    assert_eq!(view.layouts, ["[]=", "><>", "[M]"]);
    let NavigationModel::BitmaskTags { tags, active_layout, .. } = view.navigation("DP-1") else { panic!() };
    assert_eq!(active_layout, "[2]");
    assert_eq!(tags.iter().map(|t| (t.id, t.active, t.urgent, t.client_count)).collect::<Vec<_>>(), [(1, true, false, 2), (2, false, false, 0), (3, false, false, 0), (4, false, true, 1), (5, false, false, 0)]);
    let (monitor, window) = view.focused_windows().next().unwrap();
    assert_eq!((monitor, window.window_tags(), window.geometry), ("DP-1", vec![1], Some((1, 2, 3, 4))));
    // A tag past any dwl's is ignored rather than grown to.
    r.output_event(7, output::Event::Tag { tag: u32::MAX, state: 1, clients: 1, focused: 1 });
    r.output_event(7, output::Event::Frame);
    assert_eq!(r.view(name).outputs["DP-1"].tags.len(), 5);
    r.gone(7);
    assert!(r.view(name).outputs.is_empty());
    // What dwl sent before it knew: the output stays gone.
    r.output_event(7, output::Event::Title { title: "late".into() });
    assert!(!r.output_event(7, output::Event::Frame));
    assert!(r.view(|_| Some("DP-1")).outputs.is_empty());
    // Plugged in again, it starts from nothing.
    r.watch(7);
    assert!(r.output_event(7, output::Event::Frame));
    assert_eq!(r.view(name).outputs["DP-1"], Output::default());
}

#[test]
fn begun_blocks_are_passed_on_too() {
    let mut first = Status::default();
    for line in ["A title x", "A appid y", "A tags 1 1 1 0", "A layout []=", "A title z", "B title w", "B tags 4 4 0 0"] {
        first.line(line);
    }
    let mut second = Status::default();
    first.lines().lines().for_each(|line| {
        second.line(line);
    });
    assert_eq!(first.view(|_| true), second.view(|_| true));
    for s in [&mut first, &mut second] {
        assert_eq!(s.line("B layout ><>"), Some("B"));
        assert!(s.line("A layout ><>").is_none(), "its masks are still to come");
        s.line("A tags 1 1 1 0");
        s.line("A layout ><>");
    }
    assert_eq!(first.view(|_| true), second.view(|_| true));
    assert_eq!(first.view(|_| true).outputs["A"].title, "z");
}

#[test]
fn asks_become_the_requests_dwl_takes() {
    let mut r = report();
    r.output_event(7, output::Event::Frame);
    let view = r.view(|_| Some("DP-1"));
    let o = &view.outputs["DP-1"];
    let ask = |ask| plan(ask, o, &view).unwrap();
    assert_eq!(ask(Ask::View(3)), Some(Request::SetTags { mask: 0b100, other_set: true }));
    assert_eq!(ask(Ask::ToggleView(3)), Some(Request::SetTags { mask: 0b101, other_set: false }));
    assert_eq!(ask(Ask::ToggleView(1)), None, "the last tag shown stays");
    assert_eq!(ask(Ask::Move(2)), Some(Request::SetClientTags { keep: 0, flip: 0b10 }));
    assert_eq!(ask(Ask::ToggleTag(2)), Some(Request::SetClientTags { keep: u32::MAX, flip: 0b10 }));
    assert_eq!(ask(Ask::NextLayout), Some(Request::SetLayout(0)), "after the last comes the first");
}

/// dwl would take these, or drop them without a word.
#[test]
fn what_dwl_cannot_do_is_refused() {
    let mut r = report();
    r.output_event(7, output::Event::Frame);
    let mut view = r.view(|_| Some("DP-1"));
    let o = view.outputs["DP-1"].clone();
    // It has five tags; its request for a window doesn't check that.
    for tag in [0, 6, 31, 32, 33, u32::MAX] {
        for ask in [Ask::View(tag), Ask::ToggleView(tag), Ask::Move(tag), Ask::ToggleTag(tag)] {
            assert!(plan(ask, &o, &view).is_err(), "{ask:?}");
        }
    }
    assert!(plan(Ask::Move(5), &o, &view).is_ok());
    view.layouts.truncate(1);
    assert_eq!(plan(Ask::NextLayout, &o, &view).unwrap_err().to_string(), ONE_LAYOUT);
    let empty = Output { tags: vec![Tag { active: true, ..Tag::default() }], ..Output::default() };
    for ask in [Ask::Move(2), Ask::ToggleTag(2)] {
        assert_eq!(plan(ask, &empty, &view).unwrap_err().to_string(), NO_WINDOW);
    }
    assert!(plan(Ask::View(2), &empty, &view).is_ok());
    assert_eq!(view.output("DP-1").unwrap().0, "DP-1");
    assert_eq!(view.output("").unwrap().0, "DP-1", "the selected one");
    assert!(view.output("DP-2").is_err());
}

/// A display that takes the connection and never says a word.
#[test]
fn a_silent_display_offers_nothing_in_time() {
    let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    let conn = wayland_client::Connection::from_socket(ours).unwrap();
    let began = std::time::Instant::now();
    assert!(!super::ipc::offered_on(&conn));
    assert!(began.elapsed() < crate::REQUEST_TIMEOUT * 2);
}
