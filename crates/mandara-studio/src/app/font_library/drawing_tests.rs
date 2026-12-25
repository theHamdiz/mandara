//! What each part of the library costs to draw, counted in a real window:
//! renders, and requests to the heap on the window's thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, ScrollDelta, ScrollEvent, Styled as _, TestAppContext, VisualTestContext, Window, div, point, px, size};
use mandara_services::font_library::catalog::{Axis, Builder, Category, Detail, Entry, FontFile, SourceMeta};
use mandara_services::font_library::{Env, Event, Installed, Left, Outcome, Work};

use super::view::{CONTROL_PX, ROW_H_PX};
use super::{FontLibrary, Kept, installs, tests};
use crate::tokens::SPACE_16_PX;

thread_local! {
    static DRAWN: RefCell<BTreeMap<&'static str, usize>> = const { RefCell::new(BTreeMap::new()) };
    static REQUESTS: Cell<usize> = const { Cell::new(0) };
}

/// Notes that `part` was rendered.
pub(super) fn drew(part: &'static str) {
    DRAWN.with(|drawn| *drawn.borrow_mut().entry(part).or_default() += 1);
}

/// Counts the requests of each thread.
struct Counting;

fn requested() {
    let _ = REQUESTS.try_with(|requests| requests.set(requests.get() + 1));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        requested();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        requested();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        requested();
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What `steps` frames drew, and their requests to the heap, on average.
fn measured(cx: &mut VisualTestContext, steps: usize, mut step: impl FnMut(&mut VisualTestContext, usize)) -> (BTreeMap<&'static str, usize>, usize) {
    DRAWN.with(|drawn| drawn.borrow_mut().clear());
    let before = REQUESTS.get();
    for at in 0..steps {
        step(cx, at);
    }
    let requests = (REQUESTS.get() - before) / steps;
    (DRAWN.with(|drawn| drawn.borrow().clone()), requests)
}

/// The library as a page of a window shows it.
struct Root(Entity<FontLibrary>);

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        self.0.update(cx, |library, cx| library.set_width(width, cx));
        div().size_full().flex().child(self.0.clone())
    }
}

/// `count` families as rich as Google's larger ones, whose files `host`
/// serves.
fn catalogue(dir: &std::path::Path, host: &str, count: usize) -> Env {
    let env = tests::one_family(dir, host, 4);
    let mut builder = Builder::default();
    for (script, name) in [(*b"Latn", "Latin"), (*b"Arab", "Arabic"), (*b"Cyrl", "Cyrillic"), (*b"Grek", "Greek")] {
        builder.describe_script(script, name, "Whereas recognition");
    }
    for at in 0..count {
        let family = format!("Family {at:04}");
        let files = (0..18).map(|n| FontFile { path: format!("ofl/{at}/{n}.ttf"), size: 1 << 20, sha256: "0".repeat(64), weight: 100 * (n / 2 + 1), italic: n % 2 == 1, axes: vec![Axis { tag: "wdth".into(), min: 75.0, max: 125.0 }] }).collect();
        let detail = Detail { family, designer: "One Designer, Another Designer".into(), license: "OFL-1.1".into(), copyright: "Copyright The Project Authors".into(), homepage: "https://fonts.example/".into(), files, ..Detail::default() };
        builder.push(&Entry { detail, categories: vec![Category::Sans], scripts: vec![*b"Latn", *b"Arab", *b"Cyrl", *b"Grek"] }).unwrap();
    }
    let meta = SourceMeta { id: "google/fonts".into(), name: "Google Fonts".into(), curated: true, repo: "google/fonts".into(), rev: "0".repeat(40), fetched_at: u64::MAX, ..SourceMeta::default() };
    std::fs::write(dir.join("google-fonts.cat"), builder.finish(&meta).unwrap()).unwrap();
    env
}

fn wait(cx: &mut VisualTestContext, what: &str, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let started = Instant::now();
    while !ready(cx) {
        assert!(started.elapsed() < Duration::from_secs(20), "still waiting: {what}");
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
}

/// Runs `test` with a library of 400 families in a window `width` wide.
pub(super) fn in_window(host: &str, width: f32, test: impl FnOnce(&Entity<FontLibrary>, &mut VisualTestContext)) {
    let _turn = tests::previews_turn();
    let dir = tempfile::tempdir().unwrap();
    let env = catalogue(dir.path(), host, 400);
    let mut app = TestAppContext::single();
    app.executor().allow_parking();
    app.update(|cx| mandara_ui::init_state(mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap(), cx));
    let (root, cx) = app.add_window_view(|_, cx| Root(cx.new(|cx| FontLibrary::new(env, Kept::default(), cx))));
    cx.simulate_resize(size(px(width), px(800.0)));
    let library = root.read_with(cx, |root, _| root.0.clone());
    wait(cx, "the lists", |cx| library.read_with(cx, |l, _| !l.loading));
    test(&library, cx);
    cx.update(|_, cx| super::stop(cx));
    // The window stays until all tests are done.
    library.update(cx, |l, _| l.previews = None);
}

fn wheel(cx: &mut VisualTestContext) {
    cx.simulate_event(ScrollEvent { position: point(px(200.0), px(400.0)), delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))), ..Default::default() });
}

const FRAMES: usize = 20;
const WIDE: f32 = 1200.0;
const NARROW: f32 = 700.0;
/// Nothing answers there.
const NOWHERE: &str = "127.0.0.1:9";

/// Each of `parts` once a frame, and nothing else.
fn each_frame(parts: &[&'static str]) -> BTreeMap<&'static str, usize> {
    parts.iter().map(|part| (*part, FRAMES)).collect()
}

/// Opens the family listed at `at` and waits for its details.
fn open(at: usize, library: &Entity<FontLibrary>, cx: &mut VisualTestContext) {
    library.update(cx, |l, cx| l.open(l.shown[at], cx));
    wait(cx, "the details", |cx| library.read_with(cx, |l, _| l.detail.is_some()));
}

/// Installs the family listed at `at` from a slow server and leaves telling
/// the page about it to the test.
fn begin_install(at: usize, library: &Entity<FontLibrary>, cx: &mut VisualTestContext) {
    library.update(cx, |l, cx| l.start(&[l.shown[at]], &Work::Install, cx));
    wait(cx, "the download", |cx| cx.update(|_, cx| installs::summary(cx).bytes_done > 0));
    cx.update(|_, cx| installs::forget_page(cx));
    cx.run_until_parked();
}

/// Has fonts fail, one after `at` for each of `count`.
fn fail(at: usize, count: usize, library: &Entity<FontLibrary>, cx: &mut VisualTestContext) {
    library.update(cx, |l, cx| {
        let some = l.shown[at..at + count].to_vec();
        l.start(&some, &Work::Install, cx);
    });
    wait(cx, "the failures", |cx| cx.update(|_, cx| installs::summary(cx).failed == count));
}

/// Studio opened again before it ended: fonts that go on are shown at work,
/// in the list and beside it.
#[test]
fn fonts_that_go_on_are_at_work_on_the_page() {
    let host = tests::slow_server(vec![0; 1 << 16]);
    in_window(&host, WIDE, |library, cx| {
        open(2, library, cx);
        let (env, family, job) = library.read_with(cx, |l, _| {
            let family = l.shown[2];
            (l.env.clone(), family, Left { key: l.key(family).unwrap(), work: Work::Install, bytes: 1 << 16 })
        });
        cx.update(|_, cx| installs::go_on(&env, vec![job], cx));
        library.read_with(cx, |l, _| assert!(l.busy.contains(family)));
        wait(cx, "the download", |cx| cx.update(|_, cx| installs::summary(cx).bytes_done > 0));
        library.read_with(cx, |l, _| assert!(l.busy.contains(family)));
    });
}

/// The list moves alone: the toolbar, the pane, the count and the bar are
/// kept, whatever they show.
#[test]
fn scrolling_draws_only_the_list() {
    in_window(NOWHERE, WIDE, |library, cx| {
        open(2, library, cx);
        wheel(cx);
        wheel(cx);
        let (drawn, requests) = measured(cx, FRAMES, |cx, _| wheel(cx));
        println!("scrolling, a family open: {requests} requests a frame");
        assert_eq!(drawn, each_frame(&["list", "page"]));
        assert!(requests < 1950, "{requests}");
    });
    in_window(NOWHERE, WIDE, |library, cx| {
        fail(300, 5, library, cx);
        library.update(cx, |l, cx| (100..150).for_each(|at| l.select(at, false, cx)));
        wheel(cx);
        wheel(cx);
        let (drawn, requests) = measured(cx, FRAMES, |cx, _| wheel(cx));
        println!("scrolling, fonts picked and failed: {requests} requests a frame");
        assert_eq!(drawn, each_frame(&["list", "page"]));
        assert!(requests < 1950, "{requests}");
    });
}

/// Bytes arriving draw the bar, the end of the row they are for and the
/// pane when it is about that family, whose words aren't written again.
#[test]
fn progress_draws_the_bar_and_the_row_concerned() {
    let host = tests::slow_server(vec![0; 18 << 20]);
    let step = |library: &Entity<FontLibrary>, cx: &mut VisualTestContext| library.update(cx, |l, cx| l.on_install(&Event::Progress, cx));
    for (row, parts, most) in [(300, &["bar", "page"][..], 420), (1, &["bar", "page", "step"], 560), (2, &["bar", "page", "pane", "step"], 1100)] {
        in_window(&host, WIDE, |library, cx| {
            open(2, library, cx);
            begin_install(row, library, cx);
            step(library, cx);
            step(library, cx);
            let (drawn, requests) = measured(cx, FRAMES, |cx, _| step(library, cx));
            println!("progress of {row}: {requests} requests a step");
            assert_eq!(drawn, each_frame(parts));
            assert!(requests < most, "{requests}");
        });
    }
}

/// The end of a row being installed lies over the list, where its row is
/// after scrolling too, and its button stops that font and opens nothing.
#[test]
fn the_button_of_a_row_being_installed_moves_with_it() {
    let host = tests::slow_server(vec![0; 18 << 20]);
    in_window(&host, WIDE, |library, cx| {
        library.update(cx, |l, cx| l.start(&[l.shown[1], l.shown[2]], &Work::Install, cx));
        wait(cx, "both downloads", |cx| cx.update(|_, cx| installs::summary(cx).running == 2));
        cx.simulate_event(ScrollEvent { position: point(px(200.0), px(400.0)), delta: ScrollDelta::Pixels(point(px(0.0), px(-100.0))), ..Default::default() });
        cx.run_until_parked();
        let (list, top) = library.read_with(cx, |l, _| {
            let handle = l.scroll.0.borrow().base_handle.clone();
            (handle.bounds(), handle.offset().y)
        });
        assert_eq!(top, px(-100.0));
        let middle = list.origin.y + top + px(ROW_H_PX * 2.5);
        cx.simulate_click(point(list.right() - px(SPACE_16_PX + CONTROL_PX / 2.0), middle), Default::default());
        wait(cx, "one to stop", |cx| cx.update(|_, cx| installs::summary(cx).running == 1));
        library.update(cx, |l, cx| {
            let state = |at: usize| installs::state(&l.key(l.shown[at]).unwrap(), cx);
            assert!(state(1).is_some() && state(2).is_none());
            assert!(l.pane == super::Pane::None);
        });
    });
}

/// A part kept as it was drawn still changes when it should, at the height
/// it then needs.
#[test]
fn kept_parts_follow_what_they_show() {
    in_window(NOWHERE, WIDE, |library, cx| {
        let bar = |cx: &mut VisualTestContext| library.read_with(cx, |l, cx| l.views.bar.read(cx).height().unwrap());
        let list = |cx: &mut VisualTestContext| library.read_with(cx, |l, _| l.scroll.0.borrow().base_handle.bounds().size.height);
        assert_eq!(bar(cx), px(0.0));
        let whole = list(cx);
        library.update(cx, |l, cx| l.select(0, false, cx));
        cx.run_until_parked();
        let one = bar(cx);
        assert!(one > px(40.0));
        assert_eq!(list(cx), whole - one, "the bar takes its room from the list at once");
        fail(300, 5, library, cx);
        library.update(cx, |l, cx| l.select(0, false, cx));
        cx.run_until_parked();
        let two = bar(cx);
        assert!(two > one);
        // A narrow window has lines that wrap.
        cx.simulate_resize(size(px(360.0), px(800.0)));
        cx.run_until_parked();
        let narrow = bar(cx);
        assert!(narrow > two, "{narrow:?} {two:?}");
        cx.simulate_resize(size(px(WIDE), px(800.0)));
        cx.run_until_parked();
        assert_eq!(bar(cx), two);
        // The settings can change in the terminal.
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
        cx.update(|_, cx| mandara_ui::state::update_config(cx, |c| c.font_library.online = true));
        cx.run_until_parked();
        assert!(DRAWN.with(|drawn| ["list", "count", "notices"].iter().all(|part| drawn.borrow().contains_key(part))));
    });
}

/// The keys go where the list was, and back.
#[test]
fn the_keys_stay_with_the_page() {
    in_window(NOWHERE, NARROW, |library, cx| {
        let open = |cx: &mut VisualTestContext| library.read_with(cx, |l, _| (l.pane != super::Pane::None, l.cursor));
        library.update_in(cx, |l, window, cx| l.focus.focus(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        assert_eq!(open(cx), (true, 2));
        cx.simulate_keystrokes("escape");
        assert_eq!(open(cx), (false, 2), "the pane is in the list's place");
        cx.simulate_keystrokes("down");
        assert_eq!(open(cx), (false, 3), "and the list has the keys again");
    });
    in_window(NOWHERE, WIDE, |library, cx| {
        library.update_in(cx, |l, window, cx| l.focus.focus(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        library.update(cx, |l, cx| l.ask(|asked| asked.text = "nothing has this name".into(), cx));
        cx.run_until_parked();
        library.read_with(cx, |l, _| assert!(l.shown.is_empty() && l.pane != super::Pane::None));
        cx.simulate_keystrokes("escape");
        library.read_with(cx, |l, _| assert!(l.pane == super::Pane::None));
        library.update(cx, |l, cx| l.ask(|asked| asked.text.clear(), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        library.read_with(cx, |l, _| assert_eq!(l.cursor, 1));
    });
}

/// Previews are asked for once the list rests, not all along the way.
#[test]
fn a_moving_list_asks_for_no_previews() {
    in_window(NOWHERE, WIDE, |library, cx| {
        library.update(cx, |l, cx| {
            l.set_online(true, cx);
            // The ones asked for as it appears.
            l._settle = gpui::Task::ready(());
        });
        let asked = |cx: &mut VisualTestContext| library.read_with(cx, |l, _| l.previews.is_some());
        for _ in 0..20 {
            cx.simulate_event(ScrollEvent { position: point(px(200.0), px(400.0)), delta: ScrollDelta::Pixels(point(px(0.0), px(-300.0))), ..Default::default() });
            cx.executor().advance_clock(super::PREVIEW_SETTLE * 2 / 3);
            cx.run_until_parked();
            assert!(!asked(cx));
        }
        cx.executor().advance_clock(super::PREVIEW_SETTLE);
        cx.run_until_parked();
        assert!(asked(cx));
    });
}

/// Installed from its pane, a picked family isn't counted as one still to
/// download, neither meanwhile nor after.
#[test]
fn a_font_being_installed_is_not_to_download() {
    let host = tests::slow_server(vec![0; 18 << 20]);
    in_window(&host, WIDE, |library, cx| {
        let size = library.update(cx, |l, cx| {
            l.select(0, false, cx);
            l.select(1, false, cx);
            assert_eq!(l.picked.new, 2);
            l.start_one(l.shown[0], &Work::Install, cx);
            l.picked.bytes
        });
        let rest = super::Picked { installed: 0, new: 1, bytes: size };
        library.read_with(cx, |l, _| assert_eq!((l.selected.len(), l.picked), (2, rest)));
        assert_eq!(size, 18 << 20);
        cx.update(|_, cx| installs::forget_page(cx));
        library.update(cx, |l, cx| {
            let key = l.key(l.shown[0]).unwrap();
            let receipt = Installed { family: key.family.clone(), source: key.source.clone(), ..Installed::default() };
            l.on_install(&Event::Finished(Arc::new(key), Box::new(Outcome::Installed(receipt))), cx);
            assert_eq!(l.picked, super::Picked { installed: 1, ..rest });
            // One that failed is there to install again.
            let key = l.key(l.shown[1]).unwrap();
            l.start_one(l.shown[1], &Work::Install, cx);
            assert_eq!(l.picked.new, 0);
            l.on_install(&Event::Finished(Arc::new(key), Box::new(Outcome::Failed("no".into()))), cx);
            assert_eq!(l.picked.new, 1);
        });
    });
}

/// Another family is read from its beginning; the same one stays where it
/// was, also when the lists are read again.
#[test]
fn a_family_opens_at_its_top() {
    in_window(NOWHERE, WIDE, |library, cx| {
        cx.simulate_resize(size(px(WIDE), px(400.0)));
        let scroll = super::view::pane_scroll().0;
        open(0, library, cx);
        let down = point(px(0.0), px(-30.0));
        scroll.set_offset(down);
        open(0, library, cx);
        assert_eq!(scroll.offset(), down);
        library.update(cx, |l, cx| l.reload(cx));
        wait(cx, "the lists again", |cx| library.read_with(cx, |l, _| !l.loading));
        assert_eq!(scroll.offset(), down);
        wait(cx, "the details again", |cx| library.read_with(cx, |l, _| l.detail.is_some()));
        assert_eq!(scroll.offset(), down);
        // At once: its details may be there before the next frame is.
        library.update(cx, |l, cx| {
            l.open(l.shown[1], cx);
            assert_eq!(scroll.offset(), point(px(0.0), px(0.0)));
        });
    });
}

/// Closing one note leaves the other ones, and what failed.
#[test]
fn a_note_closes_alone() {
    in_window(NOWHERE, WIDE, |library, cx| {
        fail(0, 3, library, cx);
        cx.update(|_, cx| {
            installs::say(true, "one", cx);
            installs::say(false, "two", cx);
            let first = installs::notes(cx)[0].id;
            installs::dismiss_note(first, cx);
            assert_eq!(installs::notes(cx).iter().map(|note| note.text.as_ref()).collect::<Vec<_>>(), ["two"]);
            assert_eq!(installs::summary(cx).failed, 3);
            installs::dismiss(cx);
            assert_eq!((installs::summary(cx).failed, installs::notes(cx).len()), (0, 1));
        });
    });
}
