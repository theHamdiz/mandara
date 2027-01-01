//! A circle spreading from a point and fading: the ring of a launching dock
//! icon ([`ring`]) and, with `style.press_feedback = "ripple"`, the wave a
//! press sends through a button, tile or row ([`feedback`]).
//!
//! A press is kept once for the whole process (there is one pointer). The
//! layer that draws it asks for frames only while the wave runs, and with
//! reduced motion there is none.

use std::cell::Cell;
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
        canvas(|_, _, _| {}, move |b, _, window, _| wave(window, b, of, color)).size_full(),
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

fn wave(window: &mut gpui::Window, b: Bounds<Pixels>, of: u64, color: Color) {
    let Some(p) = PRESS.get().filter(|p| p.of == of && p.window == window.window_handle().window_id() && b.contains(&p.at)) else { return };
    let speed = mandara_core::spring::time_scale();
    let x = p.when.elapsed().as_secs_f32() * if speed.is_finite() && speed > 0.0 { speed } else { 1.0 } / PRESS_S;
    if x >= 1.0 {
        PRESS.set(None);
        return;
    }
    let (spread, strength) = ring(x);
    let r = START_PX + (reach(b, p.at) - START_PX).max(0.0) * spread;
    let circle = Bounds::new(point(p.at.x - px(r), p.at.y - px(r)), size(px(r * 2.0), px(r * 2.0)));
    window.paint_quad(gpui::fill(circle, color.with_alpha(PRESS_ALPHA * strength).hsla()).corner_radii(px(r)));
    window.request_animation_frame();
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
}
