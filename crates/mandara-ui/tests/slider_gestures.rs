//! Real presses, moves and touches on the shared sliders, in a headless
//! window: a track position seeks on a real release and on nothing else,
//! volume sliders keep writing all along, and a frame with a slider in it
//! allocates no more than it did before the media scrubber joined them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, DispatchPhase, ElementId, Entity, HitboxBehavior, InteractiveElement as _, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, PlatformInput, Render, Styled as _, TouchDragEvent, TouchPhase, Window, WindowOptions, canvas, div, point, px,
};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::slider::{Look, Progress, Size, progress, slider};
use mandara_ui::slider_model::{self, Track};

#[path = "support/allocations.rs"]
mod allocations;
use allocations::allocations;

const WIDTH: f32 = 200.0;
const SEEK: &str = "gesture-seek";
const VOLUME: &str = "gesture-volume";

/// What the window shows.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum Shows {
    Nothing,
    Seek,
    Volume,
    /// The media scrubber as it was before it shared the sliders' model.
    OldScrubber,
    /// The gestures alone, on an empty box: today's and the old ones.
    BoundSeek,
    BoundVolume,
    OldVolume,
}

struct Fixture {
    /// How often it was built.
    renders: usize,
    shows: Shows,
    /// The playing track, and whether its player can seek.
    track: u64,
    seekable: bool,
    /// The position the track's slider draws.
    drawn: Option<f32>,
    palette: Rc<MandaraPalette>,
    written: Rc<RefCell<Vec<(u64, f32)>>>,
    old: Rc<OldScrub>,
}

/// The media scrubber's retained gesture state before it shared this model.
#[derive(Default)]
struct OldScrub {
    drag: Cell<Option<f32>>,
    bounds: Cell<Bounds<Pixels>>,
}

/// The media scrubber before: its track, fill and knob, its bounds on a
/// canvas and four listeners on the element.
fn old_scrubber(state: &Rc<OldScrub>) -> impl IntoElement {
    let pick = |state: &OldScrub, x: Pixels| f32::from(x) - f32::from(state.bounds.get().origin.x);
    let (bounds, down, moved, up, out) = (state.clone(), state.clone(), state.clone(), state.clone(), state.clone());
    let (from, to) = (Color::hex("#2f86d6"), Color::hex("#8fcaf0"));
    let glow = |ink: Color, blur: f32| gpui::BoxShadow { color: ink.hsla(), offset: point(px(0.0), px(1.0)), blur_radius: px(blur), spread_radius: px(0.0), inset: false };
    div()
        .id(SEEK)
        .relative()
        .h(px(20.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .child(div().w_full().h(px(6.0)).rounded_full().bg(from.hsla()).child(div().h_full().w(gpui::relative(0.1)).min_w(px(6.0)).rounded_full().bg(mandara_core::oklab_gradient(90.0, from, to))))
        .child(div().absolute().left(gpui::relative(0.1)).ml(px(-7.0)).size(px(14.0)).rounded_full().bg(to.hsla()).shadow(vec![glow(to, 10.0), glow(from, 4.0)]))
        .child(canvas(move |b, _, _| bounds.bounds.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, _| down.drag.set(Some(pick(&down, e.position.x))))
        .on_mouse_move(move |e: &MouseMoveEvent, _, _| {
            if moved.drag.get().is_some() {
                moved.drag.set(Some(pick(&moved, e.position.x)));
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, _| up.drag.set(None))
        .on_mouse_up_out(MouseButton::Left, move |_, _, _| out.drag.set(None))
}

/// The thick slider's listeners before: a fresh writer, bounds and view cell
/// every frame, a press on the element and three window-wide listeners.
fn old_volume(written: &Rc<RefCell<Vec<(u64, f32)>>>) -> impl IntoElement {
    let written = written.clone();
    let key = ElementId::from(VOLUME);
    let writer: Rc<dyn Fn(f32)> = Rc::new(move |v| written.borrow_mut().push((0, v)));
    let (bounds, view): (Rc<Cell<Bounds<Pixels>>>, Rc<Cell<Option<gpui::EntityId>>>) = (Rc::default(), Rc::default());
    let (paint_key, paint_writer, paint_bounds, paint_view) = (key.clone(), writer.clone(), bounds.clone(), view.clone());
    div()
        .id(VOLUME)
        .relative()
        .w_full()
        .h(px(40.0))
        .child(
            canvas(
                move |b, window, _| {
                    paint_bounds.set(b);
                    window.insert_hitbox(b, HitboxBehavior::Normal)
                },
                move |_, hitbox, window, _| {
                    paint_view.set(Some(window.current_view()));
                    let (k, w, v) = (paint_key.clone(), paint_writer.clone(), paint_view.clone());
                    window.on_mouse_event(move |_: &TouchDragEvent, phase, window, _| {
                        if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) && v.get().is_none() && slider_model::dragging(&k) {
                            w(0.0);
                        }
                    });
                    let (k, w) = (paint_key.clone(), paint_writer.clone());
                    window.on_mouse_event(move |_: &MouseMoveEvent, _, _, _| if slider_model::dragging(&k) { w(0.0) });
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| if slider_model::dragging(&paint_key) { paint_writer(0.0) });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .on_mouse_down(MouseButton::Left, move |_, _, _| if slider_model::dragging(&key) && view.get().is_some() { writer(f32::from(bounds.get().size.width)) })
}

/// An empty box for a slider's gestures.
fn empty(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div().id(id).relative().w_full().h(px(40.0))
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let (track, written) = (self.track, self.written.clone());
        let look = Progress { seekable: self.seekable, value: Some(0.1), known: true, compact: false, colors: (Color::hex("#2f86d6"), Color::hex("#8fcaf0")), visualizer: false, sound: None, sound_style: None, track };
        self.drawn = look.held(&SEEK.into()).value;
        let shown = match self.shows {
            Shows::Nothing => None,
            Shows::Seek => Some(progress(SEEK.into(), look, &self.palette, move |v, _, _| written.borrow_mut().push((track, v))).into_any_element()),
            Shows::Volume => Some(slider(VOLUME.into(), 0.1, Size::Large, Look::default(), &self.palette, move |v, _, _| written.borrow_mut().push((track, v))).into_any_element()),
            Shows::OldScrubber => Some(old_scrubber(&self.old).into_any_element()),
            Shows::BoundSeek => Some(slider_model::bind_seek(empty(SEEK), SEEK.into(), Track::EDGE_TO_EDGE, track, move |v, _, _| written.borrow_mut().push((track, v))).into_any_element()),
            Shows::BoundVolume => Some(slider_model::bind(empty(VOLUME), VOLUME.into(), Track::EDGE_TO_EDGE, move |v, _, _| written.borrow_mut().push((track, v))).into_any_element()),
            Shows::OldVolume => Some(old_volume(&self.written).into_any_element()),
        };
        div().size_full().child(div().w(px(WIDTH)).children(shown))
    }
}

struct Desk {
    window: AnyWindowHandle,
    view: Entity<Fixture>,
    written: Rc<RefCell<Vec<(u64, f32)>>>,
}

impl Desk {
    fn new(cx: &mut App) -> Self {
        let written = Rc::<RefCell<Vec<(u64, f32)>>>::default();
        let view = cx.new(|_| Fixture { renders: 0, shows: Shows::Nothing, track: 1, seekable: true, drawn: None, palette: Rc::new(mandara_theme::engine::default_palette(true)), written: written.clone(), old: Rc::default() });
        let root = view.clone();
        let window = cx.open_window(WindowOptions::default(), move |_, _| root).unwrap().into();
        Self { window, view, written }
    }

    /// Draws one frame, as the compositor would ask for it.
    fn draw(&self, cx: &mut App) {
        self.window
            .update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
    }

    fn show(&self, shows: Shows, cx: &mut App) {
        self.view.update(cx, |v, _| v.shows = shows);
        self.draw(cx);
    }

    fn play(&self, track: u64, cx: &mut App) {
        self.view.update(cx, |v, _| v.track = track);
        self.draw(cx);
    }

    fn input(&self, event: PlatformInput, cx: &mut App) {
        self.window
            .update(cx, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
    }

    fn press(&self, x: f32, cx: &mut App) {
        self.input(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: point(px(x), px(8.0)), modifiers: Modifiers::default(), click_count: 1, first_mouse: false }), cx);
        self.draw(cx);
    }

    fn drag(&self, x: f32, held: bool, cx: &mut App) {
        self.input(PlatformInput::MouseMove(MouseMoveEvent { position: point(px(x), px(8.0)), pressed_button: held.then_some(MouseButton::Left), modifiers: Modifiers::default() }), cx);
        self.draw(cx);
    }

    fn release(&self, x: f32, cx: &mut App) {
        self.input(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: point(px(x), px(8.0)), modifiers: Modifiers::default(), click_count: 1 }), cx);
        self.draw(cx);
    }

    fn touch(&self, phase: TouchPhase, x: f32, cx: &mut App) {
        // Where a touch lands decides what it is over.
        if matches!(phase, TouchPhase::Started) {
            self.drag(x, false, cx);
        }
        self.input(PlatformInput::TouchDrag(TouchDragEvent { phase, start_position: point(px(50.0), px(8.0)), position: point(px(x), px(8.0)) }), cx);
        self.draw(cx);
    }

    /// What was written since the last look, and a clean slate.
    fn take(&self) -> Vec<(u64, f32)> {
        for key in [SEEK, VOLUME] {
            slider_model::cancel(&key.into());
        }
        self.written.take()
    }
}

/// Collects what went wrong, so one run names every broken rule.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn check(&mut self, what: &str, ok: bool, seen: impl std::fmt::Debug) {
        if !ok {
            self.0.push(format!("{what}: {seen:?}"));
        }
    }
}

/// Runs `work` in a headless app and lets it end.
fn headless(work: impl FnOnce(&mut App) + 'static) {
    gpui_platform::headless().run(move |cx| {
        work(cx);
        // The loop starts after this returns, and only a running one stops.
        cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
    });
}

fn seek_rules(desk: &Desk, cx: &mut App, r: &mut Report) {
    let held = || slider_model::held(&SEEK.into());
    desk.show(Shows::Seek, cx);
    desk.press(50.0, cx);
    desk.drag(100.0, true, cx);
    r.check("dragging previews", held() == Some(0.5) && desk.written.borrow().is_empty(), (held(), desk.written.borrow().clone()));
    let drawn = desk.view.read(cx).drawn;
    r.check("the slider follows the pointer, not its owner's value", drawn == Some(0.5), drawn);
    desk.view.update(cx, |v, _| v.seekable = false);
    desk.draw(cx);
    let drawn = desk.view.read(cx).drawn;
    r.check("a track that can't seek shows its own position", drawn == Some(0.1), drawn);
    desk.view.update(cx, |v, _| v.seekable = true);
    desk.draw(cx);
    desk.press(50.0, cx);
    desk.drag(100.0, true, cx);
    desk.release(150.0, cx);
    let seeks = desk.take();
    r.check("a release seeks once", seeks == [(1, 0.5)], seeks);

    desk.press(50.0, cx);
    desk.drag(100.0, true, cx);
    desk.drag(120.0, false, cx);
    r.check("a lost release drops the preview", held().is_none(), held());
    let seeks = desk.take();
    r.check("a lost release seeks nowhere", seeks.is_empty(), seeks);

    desk.press(50.0, cx);
    desk.show(Shows::Nothing, cx);
    desk.show(Shows::Seek, cx);
    r.check("a slider that went away forgets its drag", held().is_none(), held());
    desk.drag(120.0, true, cx);
    desk.release(120.0, cx);
    let seeks = desk.take();
    r.check("closed while dragging: no seek", seeks.is_empty(), seeks);

    desk.press(50.0, cx);
    desk.play(2, cx);
    r.check("a new track drops the preview", held().is_none(), held());
    desk.drag(120.0, true, cx);
    desk.release(120.0, cx);
    let seeks = desk.take();
    r.check("a new track is never sought", seeks.is_empty(), seeks);

    desk.press(50.0, cx);
    desk.release(50.0, cx);
    r.check("the preview holds while the player follows", held() == Some(0.25), held());
    desk.play(3, cx);
    r.check("but not into the next track", held().is_none(), held());
    let seeks = desk.take();
    r.check("sought in its own track", seeks == [(2, 0.25)], seeks);

    desk.touch(TouchPhase::Started, 50.0, cx);
    desk.touch(TouchPhase::Moved, 100.0, cx);
    r.check("a finger previews too", held() == Some(0.5), held());
    desk.touch(TouchPhase::Cancelled, 100.0, cx);
    r.check("a cancelled touch drops the preview", held().is_none(), held());
    let seeks = desk.take();
    r.check("a cancelled touch seeks nowhere", seeks.is_empty(), seeks);
    desk.touch(TouchPhase::Started, 50.0, cx);
    desk.touch(TouchPhase::Ended, 50.0, cx);
    let seeks = desk.take();
    r.check("a lifted finger seeks", seeks == [(3, 0.25)], seeks);
}

fn live_rules(desk: &Desk, cx: &mut App, r: &mut Report) {
    desk.show(Shows::Volume, cx);
    desk.press(100.0, cx);
    desk.drag(150.0, true, cx);
    desk.drag(20.0, false, cx);
    let dragging = slider_model::dragging(&VOLUME.into());
    let writes = desk.take();
    r.check("volume writes as you drag and stops where the button was let go", writes.len() == 2 && !dragging, (writes, dragging));
    desk.touch(TouchPhase::Started, 100.0, cx);
    desk.touch(TouchPhase::Cancelled, 100.0, cx);
    let (dragging, writes) = (slider_model::dragging(&VOLUME.into()), desk.take());
    r.check("a cancelled touch leaves the volume where it was put", writes.len() == 1 && !dragging, (writes, dragging));
}

#[test]
fn a_track_seeks_only_on_a_real_release_and_volume_writes_all_along() {
    let report = Rc::new(RefCell::new(Report::default()));
    let seen = report.clone();
    headless(move |cx| {
        let desk = Desk::new(cx);
        seek_rules(&desk, cx, &mut seen.borrow_mut());
        live_rules(&desk, cx, &mut seen.borrow_mut());
    });
    let report = report.borrow();
    assert!(report.0.is_empty(), "\n{}", report.0.join("\n"));
}

/// The slider's view and another one, each kept from frame to frame while
/// nothing of its own changes, as the sidebar keeps its cards.
struct Kept {
    slider: Entity<Fixture>,
    beside: Entity<Beside>,
}

/// A card that is redrawn over and over.
struct Beside;

impl Render for Beside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

impl Render for Kept {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = || gpui::StyleRefinement::default().w_full().h(px(60.0));
        div().size_full().flex().flex_col().child(gpui::AnyView::from(self.slider.clone()).cached(row())).child(gpui::AnyView::from(self.beside.clone()).cached(row()))
    }
}

/// Views that didn't change are taken over from the last frame without
/// being built or painted, so a slider in one isn't painted either. Its
/// drag goes on all the same: across the other view and back to a release.
#[test]
fn a_drag_goes_on_while_its_view_is_kept_from_the_last_frame() {
    let report = Rc::new(RefCell::new(Report::default()));
    let seen = report.clone();
    headless(move |cx| {
        let r = &mut *seen.borrow_mut();
        for (shows, key) in [(Shows::Seek, SEEK), (Shows::Volume, VOLUME)] {
            let desk = Desk::new(cx);
            desk.view.update(cx, |v, _| v.shows = shows);
            let beside = cx.new(|_| Beside);
            let (slider, other) = (desk.view.clone(), beside.clone());
            let window: AnyWindowHandle = cx.open_window(WindowOptions::default(), move |_, cx| cx.new(|_| Kept { slider, beside: other })).unwrap().into();
            let draw = |cx: &mut App| window.update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            let send = |event: PlatformInput, cx: &mut App| {
                window.update(cx, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
                draw(cx);
            };
            let to = |x: f32, y: f32| PlatformInput::MouseMove(MouseMoveEvent { position: point(px(x), px(y)), pressed_button: Some(MouseButton::Left), modifiers: Modifiers::default() });
            // The other view alone changes, for a few frames.
            let elsewhere = |cx: &mut App| {
                let before = desk.view.read(cx).renders;
                for _ in 0..5 {
                    beside.update(cx, |_, cx| cx.notify());
                    draw(cx);
                }
                desk.view.read(cx).renders == before
            };
            draw(cx);
            send(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: point(px(50.0), px(8.0)), modifiers: Modifiers::default(), click_count: 1, first_mouse: false }), cx);
            r.check("the slider's view was kept", elsewhere(cx), key);
            r.check("still dragging", slider_model::dragging(&key.into()), key);
            send(to(100.0, 90.0), cx);
            r.check("kept again, under the pointer elsewhere", elsewhere(cx), key);
            send(to(150.0, 90.0), cx);
            let held = slider_model::held(&key.into());
            r.check("it follows the pointer", held.is_some_and(|v| v > 0.6), (key, held));
            elsewhere(cx);
            send(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: point(px(150.0), px(90.0)), modifiers: Modifiers::default(), click_count: 1 }), cx);
            r.check("and is let go of", !slider_model::dragging(&key.into()), key);
            let written = desk.take();
            r.check("with the last value", written.last().is_some_and(|(_, v)| *v > 0.6) && (key == VOLUME || written.len() == 1), (key, written));
        }
    });
    let report = report.borrow();
    assert!(report.0.is_empty(), "\n{}", report.0.join("\n"));
}

/// Allocations of a warm frame showing `shows`, less those of the same
/// window with nothing in it.
fn frame_cost(desk: &Desk, shows: Shows, cx: &mut App) -> usize {
    const FRAMES: usize = 32;
    let mut measure = |shows| {
        desk.show(shows, cx);
        for _ in 0..4 {
            desk.draw(cx);
        }
        allocations(|| {
            for _ in 0..FRAMES {
                desk.draw(cx);
            }
        })
        .0
    };
    (measure(shows).saturating_sub(measure(Shows::Nothing))) / FRAMES
}

/// Everything a slider keeps between frames is reused: a warm frame binds
/// its gestures with fewer allocations than before, and a whole scrubber is
/// no dearer than the one it replaced.
#[test]
fn a_painted_slider_reuses_what_it_keeps() {
    let costs = Rc::new(Cell::new([0; 6]));
    let seen = costs.clone();
    headless(move |cx| {
        let desk = Desk::new(cx);
        seen.set([Shows::Seek, Shows::OldScrubber, Shows::Volume, Shows::BoundSeek, Shows::BoundVolume, Shows::OldVolume].map(|shows| frame_cost(&desk, shows, cx)));
    });
    let [scrubber, old_scrubber, volume, bound_seek, bound_volume, old_volume] = costs.get();
    eprintln!("allocations per frame: whole scrubber {scrubber} (before {old_scrubber}), whole volume slider {volume}; gestures on an empty box: seek {bound_seek}, volume {bound_volume} (before {old_volume})");
    assert!(old_scrubber > 8 && old_volume > 8, "the counter sees the old listeners");
    assert!(scrubber <= old_scrubber, "the scrubber: {scrubber} allocations a frame, {old_scrubber} before");
    assert!(bound_volume < old_volume, "a volume slider's gestures: {bound_volume} allocations a frame, {old_volume} before");
}
