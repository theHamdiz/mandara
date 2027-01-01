//! A circle spreading from a point and fading: the ring of a launching dock
//! icon ([`ring`]) and, with `style.press_feedback = "ripple"`, the wave a
//! press sends through a button, tile or row ([`feedback`]).
//!
//! A press is kept once for the whole process (there is one pointer). Its
//! wave moves on its own ([`gpui::Window::paint_live`]): what it runs in is
//! drawn when it starts and once it is over, not for each step. With reduced
//! motion there is none.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Bounds, Div, InteractiveElement as _, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Stateful, Styled as _, WindowId, canvas, div, point, px, size};
use mandara_config::components::PressFeedback;
use mandara_core::ToGpui as _;
use mandara_theme::Color;

use super::surfaces::Surface as _;
use crate::style::ClipRounded as _;

/// How long a press's wave runs at normal animation speed, seconds.
pub const PRESS_S: f32 = 0.45;
/// Its strength as it starts.
const PRESS_ALPHA: f32 = 0.16;
/// The wave starts this wide, px.
const START_PX: f32 = 8.0;

/// One press reaches nested controls within this time.
const HEARD_FOR: Duration = Duration::from_millis(5);

/// A wave `x` of the way through its life (0 to 1): how far it has spread
/// (fast, then slowing; 0 to 1) and what is left of its strength. It fades
/// in over the first tenth so a new one never pops.
pub fn ring(x: f32) -> (f32, f32) {
    let x = x.clamp(0.0, 1.0);
    (1.0 - (1.0 - x).powi(3), (1.0 - x) * (x * 10.0).min(1.0))
}

/// The last press: its window, where in it, and when.
#[derive(Copy, Clone)]
struct Press {
    window: WindowId,
    at: Point<Pixels>,
    when: Instant,
    /// The element that answers it.
    of: u64,
}

thread_local! {
    static PRESS: Cell<Option<Press>> = const { Cell::new(None) };
}

fn hash(id: &gpui::ElementId) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// How far a wave from `at` has to reach to fill `b`.
fn reach(b: Bounds<Pixels>, at: Point<Pixels>) -> f32 {
    let far = |v: Pixels, from: Pixels, len: Pixels| f32::from(v - from).abs().max(f32::from(from + len - v).abs());
    far(at.x, b.origin.x, b.size.width).hypot(far(at.y, b.origin.y, b.size.height))
}

/// Lets `el` (id `id`, corners rounded by `radius`) answer a press in the
/// current feedback. Classic is `el` itself. Call it before the element's
/// own content is added: the wave runs under it.
pub fn feedback(el: Stateful<Div>, id: impl Into<gpui::ElementId>, radius: f32, color: Color) -> Stateful<Div> {
    feedback_as(crate::style::press_feedback(), el, id, radius, color)
}

/// [`feedback`] in `design`.
pub fn feedback_as(design: PressFeedback, el: Stateful<Div>, id: impl Into<gpui::ElementId>, radius: f32, color: Color) -> Stateful<Div> {
    if design == PressFeedback::Classic {
        return el;
    }
    let of = hash(&id.into());
    let layer = div().absolute().top_0().left_0().size_full().with_corners(gpui::Corners::all(px(radius.max(0.0)))).clip_rounded().child(
        canvas(|_, _, _| {}, move |b, _, window, cx| {
            if running(window, b, of).is_some() {
                window.paint_live(b, Duration::ZERO, Rc::new(move |b, window, _| wave(window, b, of, color)), cx);
            }
        })
        .size_full(),
    );
    el.relative()
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, _| {
            let (window_id, now) = (window.window_handle().window_id(), Instant::now());
            // The innermost control hears the press first and keeps it.
            let heard = PRESS.get().is_some_and(|p| p.window == window_id && p.at == e.position && now.duration_since(p.when) < HEARD_FOR);
            if !heard && !mandara_core::spring::motion_profile().reduce {
                PRESS.set(Some(Press { window: window_id, at: e.position, when: now, of }));
                window.refresh();
            }
        })
        .child(layer)
}

/// Where the press that `of`, lying in `b`, answers is, and how far its wave
/// is through its life (0 to 1).
fn running(window: &gpui::Window, b: Bounds<Pixels>, of: u64) -> Option<(Point<Pixels>, f32)> {
    let p = PRESS.get().filter(|p| p.of == of && p.window == window.window_handle().window_id() && b.contains(&p.at))?;
    let speed = mandara_core::spring::time_scale();
    let x = p.when.elapsed().as_secs_f32() * if speed.is_finite() && speed > 0.0 { speed } else { 1.0 } / PRESS_S;
    (x < 1.0).then_some((p.at, x))
}

/// Paints the wave as it is now. `false` once it is over.
fn wave(window: &mut gpui::Window, b: Bounds<Pixels>, of: u64, color: Color) -> bool {
    let Some((at, x)) = running(window, b, of) else { return false };
    let (spread, strength) = ring(x);
    let r = START_PX + (reach(b, at) - START_PX).max(0.0) * spread;
    let circle = Bounds::new(point(at.x - px(r), at.y - px(r)), size(px(r * 2.0), px(r * 2.0)));
    // Never quite clear: a quad that is can't come back in a live layer.
    let ink = color.with_alpha((PRESS_ALPHA * strength).max(f32::EPSILON));
    window.paint_quad(gpui::fill(circle, ink.hsla()).corner_radii(px(r)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_spreads_to_the_far_corner_and_fades_out() {
        assert_eq!(ring(0.0), (0.0, 0.0));
        assert_eq!(ring(1.0), (1.0, 0.0));
        let mut last = 0.0;
        for i in 1..=20 {
            let (spread, strength) = ring(i as f32 / 20.0);
            assert!(spread >= last && (0.0..=1.0).contains(&strength));
            last = spread;
        }
        assert_eq!(ring(7.0), ring(1.0), "over stays over");
        let b = Bounds::new(point(px(10.0), px(20.0)), size(px(30.0), px(40.0)));
        assert_eq!(reach(b, point(px(10.0), px(20.0))), 50.0);
        assert_eq!(reach(b, point(px(25.0), px(40.0))), 25.0, "from the middle, half of it");
    }

    /// The wave moves without drawing the view it runs in, which is drawn
    /// again once it is over and then left alone.
    #[gpui::test]
    fn a_wave_runs_without_drawing_its_view(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, IntoElement, Modifiers, Render, VisualTestContext, Window};
        thread_local! {
            static DRAWS: Cell<usize> = const { Cell::new(0) };
        }
        struct Button;
        impl Render for Button {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                DRAWS.set(DRAWS.get() + 1);
                feedback_as(PressFeedback::Ripple, div().id("press").size(px(80.0)), "press", 12.0, Color::oklch(1.0, 0.0, 0.0))
            }
        }
        let window = cx.add_window(|_, _| Button);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        cx.simulate_mouse_down(point(px(20.0), px(20.0)), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert!(PRESS.get().is_some());
        DRAWS.set(0);
        let frame = |cx: &mut VisualTestContext| {
            let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
            asked
        };
        for _ in 0..3 {
            assert!(frame(cx) > 0, "it goes on");
        }
        assert_eq!(DRAWS.get(), 0, "only the wave was painted");
        // Long after the press.
        PRESS.set(PRESS.get().map(|p| Press { when: p.when.checked_sub(Duration::from_secs(60)).unwrap_or(p.when), ..p }));
        frame(cx);
        assert_eq!(DRAWS.get(), 1, "once without it");
        assert_eq!(frame(cx), 0, "and nothing keeps running");
    }
}
