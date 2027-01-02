//! The one slider every surface draws: Studio's setting rows and the
//! shell's thin sliders ([`crate::kit::slider`]), and the thick volume,
//! brightness and mixer sliders in panels and the sidebar
//! ([`crate::plugins::panel_fx::big_slider`]). Pointer capture, the dragged
//! value and the coalesced writes live in [`crate::slider_model`]; this
//! module only draws.
//!
//! The look follows Material 3's slider in the house style (rounded SDF
//! quads, palette tokens, light and dark, mirrored in right-to-left
//! languages):
//!
//! - an **active track** with rounded ends up to the value, a short gap, an
//!   upright **handle**, another gap, then the **inactive track** in a tonal
//!   surface colour ending in a small **stop dot**;
//! - while pressed the handle springs narrower (with a little overshoot)
//!   and, on sliders that show a value, a **value bubble** rises above it;
//! - the thick size carries an icon inside the start of the track and a
//!   gradient fill.
//!
//! Themes → Components → **Slider design** (`style.slider_design`) picks how
//! the thick sliders draw; thin sliders always keep the classic look:
//!
//! - **Classic** (the default): the layout above;
//! - **Continuous**: one continuous track, the fill running over it, with a
//!   short grip inside the fill's end instead of the gaps, handle and stop
//!   dot;
//! - **Pill**: one continuous track with a round knob on the fill's end that
//!   stretches into a pill while pressed;
//! - **Wavy**: the classic layout with a gentle wave along the fill, which
//!   flows while the slider is held (never on idle frames, and not at all
//!   with reduced motion);
//! - **Segmented**: ten rounded steps that fill one after another.
//!
//! Themes → Components → **Slider handle** (`style.slider_handle`) set to
//! *None* draws no handle, gaps or stop dot: the fill's rounded end alone
//! marks the value (issue #20). The Pill and Segmented designs mark the
//! value their own way and ignore it.
//!
//! Themes → Components → **Sliders as visualizers**
//! (`style.slider_visualizer`) draws the track of marked sliders from the
//! sound that is playing ([`crate::slider_visualizer`]): `Look::sound`
//! carries it, and without one every slider is plain. Each design keeps its
//! own mark of the value: the handle between its gaps, Continuous' short
//! grip, the Pill's knob, the Wavy design's wave under the bars and the
//! Segmented design's steps.
//!
//! [`progress`] draws the track position slider of the media panel and its
//! sidebar card: a thin track with a round knob in the artwork's colours,
//! left to right in every language, that seeks once when you let go.
//!
//! The canvas-drawn parts (the pill, the steps, the wave) come from the pure
//! geometry below ([`pill_pieces`], [`segment_pieces`], [`wave_dots`]):
//! fixed arrays and iterators, nothing allocated per frame, and the wave is
//! a run of SDF dots rather than a tessellated path.
//!
//! The knob and fill draw the pointer's value on the very next frame from
//! the drag state, whatever the owner does with the value.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{App, Bounds, Corners, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement, Pixels, SharedString, Stateful, Styled, Window, canvas, div, point, prelude::FluentBuilder as _, px};
pub use mandara_config::desktop::SliderDesign;
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui, oklab_gradient};
use mandara_theme::{Color, MandaraPalette};

use crate::bidi::Bidi as _;
use crate::slider_model::{IntoWrite, Track};
use crate::slider_visualizer::{Bit, Field, SliderVisualizerStyle, Sound};

/// Formats a slider's value (`0..=1`) for its value bubble.
pub type Label = Rc<dyn Fn(f32) -> SharedString>;

/// Which slider to draw.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Size {
    /// The thin slider of settings rows.
    Standard,
    /// The thick pill with an icon inside its start (volume, brightness).
    Large,
}

/// A size's metrics, in logical px.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Dims {
    /// The whole slider's height (its hit area).
    pub h: f32,
    pub track_h: f32,
    pub handle_h: f32,
    pub handle_w: f32,
    /// Between the handle and each track.
    pub gap: f32,
    /// Where the handle's centre sits at values 0 and 1, from each end.
    pub start_inset: f32,
    pub end_inset: f32,
    pub stop_dot: f32,
}

impl Size {
    pub const fn dims(self) -> Dims {
        match self {
            Size::Standard => Dims { h: 24.0, track_h: 10.0, handle_h: 22.0, handle_w: 4.0, gap: 4.0, start_inset: 2.0, end_inset: 2.0, stop_dot: 4.0 },
            // The handle's centre never comes closer to the start than one
            // track height: the fill always holds the icon.
            Size::Large => Dims { h: 40.0, track_h: 40.0, handle_h: 40.0, handle_w: 4.0, gap: 4.0, start_inset: 42.0, end_inset: 4.0, stop_dot: 6.0 },
        }
    }

    /// [`Self::dims`] as drawn: Material's slider is a thicker track with a
    /// tall handle. The handle stands over the slider's box, so rows that
    /// hold one keep their height.
    pub fn drawn(self) -> Dims {
        self.drawn_in(crate::m3::on(), crate::style::glass_controls())
    }

    fn drawn_in(self, material: bool, glass: bool) -> Dims {
        let mut d = self.dims();
        if self == Size::Standard {
            if material {
                (d.track_h, d.handle_h, d.gap) = (12.0, 26.0, 5.0);
            }
            if glass {
                // Its knob is wide, and stays inside the slider.
                let half = glass_size(self).0 / 2.0;
                (d.start_inset, d.end_inset) = (half, half);
            }
        }
        if self == Size::Large && material {
            // The handle stands over a slimmer track.
            d.track_h = 32.0;
        }
        d
    }

    /// Where values sit along the slider: the handle's centre runs from
    /// `start_inset` to `end_inset` from the ends, so a press puts it under
    /// the pointer.
    pub fn track(self) -> Track {
        self.drawn().track()
    }
}

impl Dims {
    fn track(&self) -> Track {
        Track { start_inset: self.start_inset, end_inset: self.end_inset }
    }
}

/// The pressed handle is this much narrower (Material's pressed handle).
const PRESS_NARROW: f32 = 0.5;
/// Springs a little past the pressed width before it settles.
const PRESS_SPRING: SpringConfig = SpringConfig::new(700.0, 22.0, 1.0);
/// Below this the press has faded out.
const PRESS_VISIBLE: f32 = 0.01;
/// The stop dot hides once the handle comes this close to the end.
const STOP_DOT_HIDE: f32 = 0.97;
/// The Continuous design's grip: its height as a share of the track, how
/// far it sits back from the fill's end (its centre, from the handle's
/// centre), and its ink's alpha over the fill.
const GRIP_H: f32 = 0.5;
const GRIP_BACK_PX: f32 = 8.0;
const GRIP_ALPHA: f32 = 0.85;
/// The Pill design's knob: its resting size (a circle), how much it grows
/// while pressed (into an upright pill), its ring, the room it keeps from
/// the slider's end and from the icon, and its glow `(alpha, blur)`.
const KNOB_PX: f32 = 24.0;
const KNOB_GROW_PX: (f32, f32) = (2.0, 10.0);
const KNOB_RING_PX: f32 = 2.0;
const KNOB_END_PAD_PX: f32 = 4.0;
/// From the edges of Material's slimmer track, so that it still grows.
const KNOB_PAD_M3_PX: f32 = 1.0;
const KNOB_ICON_GAP_PX: f32 = 2.0;
const KNOB_GLOW: (f32, f32) = (0.35, 6.0);
/// The Segmented design: how many steps share the travel, the gap between
/// steps and the radius of their inner corners.
pub const SEGMENTS: usize = 10;
const SEGMENT_GAP_PX: f32 = 3.0;
const SEGMENT_INNER_RADIUS_PX: f32 = 6.0;
/// The Wavy design's wave: amplitude, wavelength, line width, dot spacing,
/// its room from the icon and from the fill's end, the run it fades in
/// and out over, how much it swells while held, and how fast it flows
/// then (radians per second at the normal animation speed).
const WAVE_AMPLITUDE_PX: f32 = 3.5;
pub(crate) const WAVE_LENGTH_PX: f32 = 26.0;
const WAVE_STROKE_PX: f32 = 2.5;
const WAVE_STEP_PX: f32 = 1.0;
const WAVE_ICON_GAP_PX: f32 = 6.0;
const WAVE_END_GAP_PX: f32 = 8.0;
const WAVE_TAPER_PX: f32 = WAVE_LENGTH_PX / 2.0;
const WAVE_SWELL: f32 = 0.25;
const WAVE_FLOW_RAD_S: f32 = std::f32::consts::TAU * 1.5;
/// How far the wave's ink leans toward the fill (a softer line than the
/// icon's).
const WAVE_SOFTEN: f32 = 0.3;
/// A thick slider drawn from the sound: a quiet piece's height, the gap
/// past the icon's cap, and the extra clearance beside a handle,
/// grip or knob.
const SOUND_QUIET_PX: f32 = 6.0;
const SOUND_CAP_GAP_PX: f32 = 4.0;
const SOUND_GRIP_GAP_PX: f32 = 2.0;
/// Keeps an edge that sits between two device pixels from going either way.
const EDGE_BIAS: f32 = 1e-2;
/// The part past the value, over the plain track's wash `(dark, light)`.
const SOUND_REST: (f32, f32) = (0.24, 0.2);
/// The track position slider `(compact, full)`: track, knob, the slot's
/// height past the knob, and the slot drawn from the sound.
const PROGRESS_TRACK_PX: (f32, f32) = (4.0, 6.0);
const PROGRESS_KNOB_PX: (f32, f32) = (12.0, 15.0);
const PROGRESS_HEADROOM_PX: f32 = 4.0;
const PROGRESS_SOUND_PX: (f32, f32) = (22.0, 30.0);
const PROGRESS_WASH: (f32, f32) = (0.12, 0.1);
/// Its knob: OKLCH lightness / chroma on dark (tinted by the accent's hue)
/// and light themes, its glow and its shadow.
const PROGRESS_KNOB_DARK: (f32, f32) = (0.97, 0.01);
const PROGRESS_KNOB_LIGHT_L: f32 = 0.99;
const PROGRESS_GLOW: (f32, f32) = (0.5, 8.0);
const PROGRESS_SHADOW: (f32, f32, f32) = (0.2, 3.0, 1.0);
/// The value bubble: gap above the slider, how far it rises as it appears,
/// the slot it is centred in, its height, padding and text size.
const BUBBLE_GAP_PX: f32 = 6.0;
const BUBBLE_RISE_PX: f32 = 4.0;
const BUBBLE_SLOT_PX: f32 = 96.0;
const BUBBLE_H_PX: f32 = 22.0;
const BUBBLE_PAD_X_PX: f32 = 8.0;
const BUBBLE_TEXT_PX: f32 = 11.0;
/// The thick slider's icon: inset from the start, and size.
const ICON_INSET_PX: f32 = 12.0;
const ICON_PX: f32 = 17.0;
/// Centred in the round end of Material's slimmer track.
const ICON_INSET_M3_PX: f32 = 9.5;
/// Muted fill alphas `(start, end)`.
const MUTED_FILL: (f32, f32) = (0.45, 0.3);
/// Gradient angles: along the reading direction.
const ANGLE_START_TO_END_DEG: f32 = 90.0;
const HALF_TURN_DEG: f32 = 180.0;

/// How a slider looks beyond its size.
#[derive(Clone, Default)]
pub struct Look {
    /// Inside the thick slider's start.
    pub icon: Option<&'static str>,
    /// Drawn muted (a muted output).
    pub muted: bool,
    /// The value bubble's text while held; no bubble without one.
    pub label: Option<Label>,
    /// The thick slider's design; `None` follows `style.slider_design`
    /// (Studio's previews draw each design whatever is set).
    pub design: Option<SliderDesign>,
    /// Draw the thick slider's track from this sound; `None` is plain.
    pub sound: Option<Sound>,
    /// How to draw it; `None` follows `style.slider_visualizer_style`.
    pub sound_style: Option<SliderVisualizerStyle>,
}

thread_local! {
    /// Press springs (and the Wavy design's wave phase) of sliders being
    /// pressed or settling back, by key.
    static PRESS: RefCell<HashMap<ElementId, Pressing>> = RefCell::new(HashMap::new());
}

/// A slider being pressed or settling back.
struct Pressing {
    spring: SpringValue<f32>,
    clock: FrameClock,
    /// The wave's phase, radians in `0..TAU`.
    phase: f32,
}

/// A slider's press for this frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Press {
    /// `0` resting, `1` pressed, a little past it while the spring
    /// overshoots.
    pub amount: f32,
    /// The Wavy design's wave phase, radians (`0` at rest).
    pub phase: f32,
    /// Still changing: the caller asks for another frame.
    pub moving: bool,
}

impl Press {
    const REST: Press = Press { amount: 0.0, phase: 0.0, moving: false };
}

/// The press of slider `key`, stepped for this frame. With `flow` (the
/// Wavy design) its wave runs while `held` and, once let go, on to the end
/// of its wavelength, where it looks exactly like the resting wave, so
/// nothing jumps when the entry is dropped. Reduced motion keeps the wave
/// still. Nothing is kept for a slider at rest, and a held slider's entry
/// is reused frame to frame (no allocation).
pub fn press_state(key: &ElementId, held: bool, flow: bool, now: Instant) -> Press {
    press_state_in(key, held, flow, now, &mandara_core::spring::motion_profile())
}

/// [`press_state`] under an explicit motion profile.
fn press_state_in(key: &ElementId, held: bool, flow: bool, now: Instant, profile: &mandara_core::spring::MotionProfile) -> Press {
    use std::f32::consts::TAU;
    PRESS.with(|m| {
        let mut m = m.borrow_mut();
        if !held && !m.contains_key(key) {
            return Press::REST;
        }
        let entry = m.entry(key.clone()).or_insert_with(|| Pressing { spring: SpringValue::new(0.0, PRESS_SPRING), clock: FrameClock::new(), phase: 0.0 });
        entry.spring.set_target(if held { 1.0 } else { 0.0 });
        let dt = entry.clock.tick(now);
        let springing = entry.spring.step_in(dt, profile);
        let still = !flow || profile.reduce;
        let flowing = if still || (!held && entry.phase == 0.0) {
            entry.phase = 0.0;
            false
        } else {
            let next = entry.phase + dt * WAVE_FLOW_RAD_S * mandara_core::spring::time_scale();
            // Let go: the wave finishes its wavelength, the resting wave again.
            entry.phase = match (next >= TAU, held) {
                (true, true) => next - TAU,
                (true, false) => 0.0,
                (false, _) => next,
            };
            held || entry.phase != 0.0
        };
        let (amount, phase) = (entry.spring.value(), entry.phase);
        if !held && !springing && !flowing {
            m.remove(key);
            return Press::REST;
        }
        Press { amount, phase, moving: springing || flowing }
    })
}

/// The handle's width for a press amount.
pub fn handle_width(d: &Dims, press: f32) -> f32 {
    d.handle_w * (1.0 - PRESS_NARROW * press.max(0.0))
}

// ── Geometry of the canvas-drawn designs ─────────────────────────────────

/// One rounded rectangle of a thick slider's design, in logical px from the
/// slider's reading start (`x`) and its top (`y`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Piece {
    pub kind: PieceKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Corner radii on the reading-start and reading-end side.
    pub start_r: f32,
    pub end_r: f32,
}

/// What a [`Piece`] is.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PieceKind {
    /// Track past the value.
    Rest,
    /// Fill, its gradient running from `t0` to `t1` of the whole fill's
    /// colours (`0` at the slider's start, `1` at the fill's end).
    Fill { t0: f32, t1: f32 },
    /// The Pill design's knob.
    Knob,
    /// The Continuous design's grip.
    Grip,
}

impl Piece {
    /// Where the piece ends along the slider.
    pub fn end(&self) -> f32 {
        self.x + self.w
    }

    /// The piece's bounds in a slider at `origin`, `width` wide, mirrored in
    /// right-to-left languages.
    pub fn bounds(&self, origin: gpui::Point<Pixels>, width: f32, rtl: bool) -> Bounds<Pixels> {
        let x = if rtl { width - self.end() } else { self.x };
        Bounds::new(point(origin.x + px(x), origin.y + px(self.y)), gpui::size(px(self.w), px(self.h)))
    }

    /// The piece's corner radii, mirrored in right-to-left languages.
    pub fn corners(&self, rtl: bool) -> Corners<Pixels> {
        let (left, right) = if rtl { (self.end_r, self.start_r) } else { (self.start_r, self.end_r) };
        Corners { top_left: px(left), bottom_left: px(left), top_right: px(right), bottom_right: px(right) }
    }
}

/// Where value `v` sits along a thick slider `width` wide: the handle's
/// centre, as the drag model maps the pointer (`Size::track`).
fn value_x(v: f32, width: f32) -> f32 {
    let d = Size::Large.drawn();
    d.start_inset + v * (width - d.start_inset - d.end_inset).max(0.0)
}

/// Where a gap-free fill ends: at the value, reaching the slider's end at
/// value 1 (the Continuous design's fill).
fn open_fill_end(v: f32, width: f32) -> f32 {
    (value_x(v, width) + Size::Large.drawn().end_inset * v).min(width)
}

/// A glass knob, width and height: a thick slider's, and a thin one's.
const GLASS_KNOB_PX: ((f32, f32), (f32, f32)) = ((40.0, 28.0), (26.0, 18.0));
/// The thick slider's icon ends here, from the reading start.
const ICON_END_PX: f32 = ICON_INSET_PX + ICON_PX;

/// The Pill design at value `v` and press `press` on a slider `width`
/// wide: the track, the fill over it, and the knob on the fill's end
/// (kept clear of the icon and inside the slider's end, so it stops short
/// of the pointer only at the very ends).
pub fn pill_pieces(width: f32, v: f32, press: f32) -> [Piece; 3] {
    let d = Size::Large.drawn();
    let (y, h, r) = ((d.h - d.track_h) / 2.0, d.track_h, d.track_h / 2.0);
    let rest = Piece { kind: PieceKind::Rest, x: 0.0, y, w: width, h, start_r: r, end_r: r };
    let fill = Piece { kind: PieceKind::Fill { t0: 0.0, t1: 1.0 }, x: 0.0, y, w: open_fill_end(v, width), h, start_r: r, end_r: r };
    let p = press.max(0.0);
    let (kw, kh) = pill_knob(p, d.track_h, crate::m3::or(KNOB_END_PAD_PX, KNOB_PAD_M3_PX));
    let lo = ICON_END_PX + KNOB_ICON_GAP_PX + kw / 2.0;
    let hi = (width - KNOB_END_PAD_PX - kw / 2.0).max(lo);
    let centre = value_x(v, width).clamp(lo, hi);
    let kr = kw.min(kh) / 2.0;
    let knob = Piece { kind: PieceKind::Knob, x: centre - kw / 2.0, y: (d.h - kh) / 2.0, w: kw, h: kh, start_r: kr, end_r: kr };
    [rest, fill, knob]
}

/// The Pill's knob, width and height, at press `p` on a track `track_h` high,
/// `pad` from its edges at least.
fn pill_knob(p: f32, track_h: f32, pad: f32) -> (f32, f32) {
    (KNOB_PX + KNOB_GROW_PX.0 * p, (KNOB_PX + KNOB_GROW_PX.1 * p).min(track_h - 2.0 * pad))
}

/// A glass knob's width and height.
fn glass_size(size: Size) -> (f32, f32) {
    match size {
        Size::Large => (GLASS_KNOB_PX.0.0, GLASS_KNOB_PX.0.1),
        Size::Standard => (GLASS_KNOB_PX.1.0, GLASS_KNOB_PX.1.1),
    }
}

/// Where a glass knob's centre is at value `v` on a slider `width` wide, from
/// the reading start: on the fill's end, clear of the icon and inside the
/// slider.
fn glass_x(width: f32, v: f32, size: Size) -> f32 {
    let half = glass_size(size).0 / 2.0;
    if size == Size::Large {
        let lo = ICON_END_PX + KNOB_ICON_GAP_PX + half;
        return value_x(v, width).clamp(lo, (width - KNOB_END_PAD_PX - half).max(lo));
    }
    // (One too short for its knob holds it in the middle.)
    let half = half.min(width / 2.0);
    half + v * (width - half * 2.0)
}

/// Paints a glass knob centred on `x`, `y` of a slider at `origin`, `press`
/// of the way to held.
#[expect(clippy::too_many_arguments, reason = "one knob, three sliders")]
fn glass_knob(window: &mut Window, origin: gpui::Point<Pixels>, x: f32, y: f32, (w, h): (f32, f32), ink: Color, press: f32, upright: bool) {
    let at = Bounds::new(point(origin.x + px(x - w / 2.0), origin.y + px(y - h / 2.0)), gpui::size(px(w), px(h)));
    crate::components::glass::thumb(ink.hsla(), press).upright(upright).paint_at(at, window);
}

/// The Segmented design at value `v` on a slider `width` wide: [`SEGMENTS`]
/// steps share the handle's travel (the first also holds the icon, the last
/// runs to the end), each a track piece unless it is full, then the fill
/// over it up to the value. Outer ends are fully rounded, inner corners
/// softly.
pub fn segment_pieces(width: f32, v: f32) -> impl Iterator<Item = Piece> {
    let d = Size::Large.drawn();
    let (y, h, outer) = ((d.h - d.track_h) / 2.0, d.track_h, d.track_h / 2.0);
    let travel = (width - d.start_inset - d.end_inset).max(0.0);
    let at = open_fill_end(v, width);
    let boundary = move |k: usize| d.start_inset + travel * k as f32 / SEGMENTS as f32;
    (0..SEGMENTS).flat_map(move |i| {
        let last = i + 1 == SEGMENTS;
        let start = if i == 0 { 0.0 } else { boundary(i) + SEGMENT_GAP_PX / 2.0 };
        let end = if last { width } else { boundary(i + 1) - SEGMENT_GAP_PX / 2.0 };
        let w = (end - start).max(0.0);
        let start_r = (if i == 0 { outer } else { SEGMENT_INNER_RADIUS_PX }).min(w / 2.0);
        let end_r = (if last { outer } else { SEGMENT_INNER_RADIUS_PX }).min(w / 2.0);
        let filled = at.min(end);
        let rest = (filled < end).then_some(Piece { kind: PieceKind::Rest, x: start, y, w, h, start_r, end_r });
        let fill = (filled > start && at > 0.0).then(|| {
            let fw = filled - start;
            let fill_end_r = if filled < end { SEGMENT_INNER_RADIUS_PX } else { end_r };
            Piece { kind: PieceKind::Fill { t0: start / at, t1: filled / at }, x: start, y, w: fw, h, start_r: start_r.min(fw / 2.0), end_r: fill_end_r.min(fw / 2.0) }
        });
        rest.into_iter().chain(fill)
    })
}

/// The Wavy design's wave on a slider `width` wide: the centres of the SDF
/// dots that draw it (from the reading start and the top), along the fill
/// from past the icon to short of the fill's end (which sits before the
/// handle's gap with a `handle`), fading in and out at its ends. `press`
/// swells it a little; `phase` moves it along. Nothing is drawn until the
/// fill holds a whole wavelength.
pub fn wave_dots(width: f32, v: f32, handle: bool, press: f32, phase: f32) -> impl Iterator<Item = (f32, f32)> {
    let d = Size::Large.drawn();
    let fill_end = if handle { value_x(v, width) - (d.handle_w / 2.0 + d.gap) } else { open_fill_end(v, width) };
    let (x0, x1) = (ICON_END_PX + WAVE_ICON_GAP_PX, fill_end - WAVE_END_GAP_PX);
    let n = if x1 - x0 >= WAVE_LENGTH_PX { ((x1 - x0) / WAVE_STEP_PX) as usize + 1 } else { 0 };
    let amp = WAVE_AMPLITUDE_PX * (1.0 + WAVE_SWELL * press.clamp(0.0, 1.0));
    let (cy, k) = (d.h / 2.0, std::f32::consts::TAU / WAVE_LENGTH_PX);
    (0..n).map(move |i| {
        let x = (x0 + i as f32 * WAVE_STEP_PX).min(x1);
        let t = ((x - x0).min(x1 - x) / WAVE_TAPER_PX).clamp(0.0, 1.0);
        let taper = t * t * (3.0 - 2.0 * t);
        // It flows toward the slider's end.
        (x, cy + amp * taper * (k * (x - x0) - phase).sin())
    })
}

/// Where a thick slider in `design` draws the sound at value `v`, turned
/// `presence` of the way into the visualizer: from past its icon to its
/// end, clear of its handle, with `phase` the Wavy design's.
pub fn sound_field(width: f32, v: f32, design: SliderDesign, handle: bool, phase: f32, presence: f32) -> Field {
    let d = Size::Large.drawn();
    let gapped = handle && matches!(design, SliderDesign::Classic | SliderDesign::Wavy);
    let grip = handle && design == SliderDesign::Continuous;
    let ride = (design == SliderDesign::Wavy).then_some((WAVE_AMPLITUDE_PX, phase));
    let clear = if gapped {
        d.handle_w / 2.0 + d.gap + SOUND_GRIP_GAP_PX * presence
    } else if grip {
        (d.handle_w / 2.0 + SOUND_GRIP_GAP_PX) * presence
    } else if design == SliderDesign::Pill {
        (KNOB_PX / 2.0 + SOUND_GRIP_GAP_PX) * presence
    } else {
        0.0
    };
    // The grip and the knob move from inside the fill's end onto it.
    let open = open_fill_end(v, width);
    let marked = |at: f32| open + (at - open) * presence;
    let fill_end = match design {
        SliderDesign::Pill => {
            let [_, _, knob] = pill_pieces(width, v, 0.0);
            marked(knob.x + knob.w / 2.0)
        }
        _ if gapped => value_x(v, width),
        _ if grip => marked(value_x(v, width)),
        _ => open,
    };
    Field {
        width,
        start: d.start_inset,
        centre: d.h / 2.0,
        track_h: d.track_h,
        heights: (SOUND_QUIET_PX, d.track_h - 2.0 * ride.map_or(0.0, |(amp, _)| amp)),
        fill_end,
        clear,
        steps: if design == SliderDesign::Segmented { SEGMENTS } else { 0 },
        column: 1.0,
        ride,
    }
}

/// What marks the value over the sound: the Pill's knob or the Continuous
/// design's grip. They sit inside the fill's end until the sound has made
/// room for them, so they are painted after it. (A gapped handle always has
/// its own room.)
pub fn sound_marker(width: f32, v: f32, design: SliderDesign, handle: bool, press: f32, presence: f32) -> Option<Piece> {
    match design {
        SliderDesign::Pill => {
            let [_, _, knob] = pill_pieces(width, v, press);
            Some(knob)
        }
        SliderDesign::Continuous if handle => {
            let d = Size::Large.drawn();
            let (w, h) = (handle_width(&d, press), d.track_h * GRIP_H);
            let r = w.min(h) / 2.0;
            Some(Piece { kind: PieceKind::Grip, x: value_x(v, width) - w / 2.0 - GRIP_BACK_PX * (1.0 - presence), y: (d.h - h) / 2.0, w, h, start_r: r, end_r: r })
        }
        _ => None,
    }
}

/// The solid cap that carries a thick slider's icon before the sound.
pub fn sound_cap(field: &Field, presence: f32) -> Piece {
    let w = (field.start - SOUND_CAP_GAP_PX * presence).min(field.fill_end - field.clear).max(0.0);
    let r = field.track_h / 2.0;
    Piece { kind: PieceKind::Fill { t0: 0.0, t1: (w / field.fill_end.max(1.0)).min(1.0) }, x: 0.0, y: field.centre - r, w, h: field.track_h, start_r: r.min(w / 2.0), end_r: (r * presence).min(w / 2.0) }
}

/// `x` on the nearest device pixel. The two sides of a shared edge land on
/// the same one, though rounding may tell them apart.
fn device_px(x: f32, scale: f32) -> f32 {
    (x * scale + EDGE_BIAS).round() / scale
}

/// The corners of a wave's column, as a share of its width: a quad's straight
/// edges are drawn hard, only its corners are blended, so they have to reach
/// its middle.
const SOFT_END: f32 = 0.51;

/// Stops the fill's colours are worked out for; between two of them they
/// are blended, so no step shows.
const INK_STOPS: usize = 128;

/// The colours of a [`Field`], worked out once for all its frames: mixing
/// them is most of what a piece costs.
struct SoundInks {
    fill: (Color, Color),
    rest: Color,
    rest_ink: gpui::Hsla,
    /// Kept where they are used often.
    along: Option<[gpui::Rgba; INK_STOPS]>,
}

impl SoundInks {
    /// `fill` up to the field's end (its gradient's two colours), `rest`
    /// past it. `often` when there are many pieces or frames to paint.
    fn new(fill: (Color, Color), rest: Color, often: bool) -> Self {
        let along = often.then(|| std::array::from_fn(|i| fill.0.mix(fill.1, i as f32 / (INK_STOPS - 1) as f32).rgba()));
        Self { fill, rest, rest_ink: rest.hsla(), along }
    }

    fn of(&self, bit: &Bit) -> gpui::Hsla {
        if bit.filled <= 0.0 {
            self.rest_ink
        } else if bit.filled < 1.0 {
            self.rest.mix(self.fill.0.mix(self.fill.1, bit.at), bit.filled).hsla()
        } else {
            let Some(along) = &self.along else { return self.fill.0.mix(self.fill.1, bit.at).hsla() };
            let at = bit.at * (INK_STOPS - 1) as f32;
            let i = (at as usize).min(INK_STOPS - 2);
            let (a, b, t) = (along[i], along[i + 1], at - i as f32);
            let blend = |a: f32, b: f32| a + (b - a) * t;
            gpui::Rgba { r: blend(a.r, b.r), g: blend(a.g, b.g), b: blend(a.b, b.b), a: blend(a.a, b.a) }.into()
        }
    }
}

/// Paints `field` from `sound`, and keeps it moving while the sound does
/// without drawing anything around it.
fn paint_sound(window: &mut Window, cx: &mut App, field: Field, style: SliderVisualizerStyle, sound: Sound, bounds: Bounds<Pixels>, rtl: bool, fill: (Color, Color), rest: Color) {
    let inks = SoundInks::new(fill, rest, sound.live.is_some() || style == SliderVisualizerStyle::Wave);
    let field = Field { column: 1.0 / window.scale_factor(), ..field };
    let Some(live) = sound.live else {
        return paint_pieces(window, field, style, sound, bounds, rtl, &inks);
    };
    // The first frame is the one being drawn.
    let drawn = std::cell::Cell::new(Some(sound));
    window.paint_live(
        bounds,
        live.every,
        Rc::new(move |bounds, window, cx| {
            let first = drawn.take();
            let Some(sound) = first.or_else(|| live.now(window, cx)) else { return false };
            paint_pieces(window, field, style, sound, bounds, rtl, &inks);
            first.is_none() || live.moves(window)
        }),
        cx,
    );
}

fn paint_pieces(window: &mut Window, field: Field, style: SliderVisualizerStyle, sound: Sound, bounds: Bounds<Pixels>, rtl: bool, inks: &SoundInks) {
    let scale = window.scale_factor();
    for bit in field.pieces(style, sound) {
        let ink = inks.of(&bit);
        let left = f32::from(bounds.origin.x) + bit.left(field.width, rtl);
        let (top, h) = (bounds.origin.y + px(bit.y), px(bit.h));
        if style == SliderVisualizerStyle::Wave {
            // Columns meet on whole device pixels, without a seam or an
            // overlap; their heights stay unsnapped and their ends are
            // soft, so the curve is smooth.
            let (x0, x1) = (device_px(left, scale), device_px(left + bit.w, scale));
            if x1 <= x0 {
                continue;
            }
            window.paint_subpixel_quad(gpui::fill(Bounds::new(point(px(x0), top), gpui::size(px(x1 - x0), h)), ink).corner_radii(px((x1 - x0) * SOFT_END)));
        } else {
            window.paint_quad(gpui::fill(Bounds::new(point(px(left), top), gpui::size(px(bit.w), h)), ink).corner_radii(px(bit.r)));
        }
    }
}

/// The colours a canvas-drawn design paints with.
#[derive(Copy, Clone)]
struct Inks {
    from: Color,
    to: Color,
    rest: Color,
    knob: Color,
    ring: Color,
    /// The Continuous design's grip.
    grip: Color,
    angle: f32,
}

/// Paints one piece of a thick slider (the rest of the track, a stretch of
/// fill, or the knob) inside `bounds`, mirrored in right-to-left languages.
fn paint_piece(window: &mut Window, piece: &Piece, bounds: Bounds<Pixels>, rtl: bool, inks: Inks) {
    let width = f32::from(bounds.size.width);
    let (b, corners) = (piece.bounds(bounds.origin, width, rtl), piece.corners(rtl));
    match piece.kind {
        PieceKind::Rest => window.paint_quad(gpui::fill(b, inks.rest.hsla()).corner_radii(corners)),
        PieceKind::Fill { t0, t1 } => {
            let background = if inks.from == inks.to {
                inks.from.hsla().into()
            } else if t0 == 0.0 && t1 == 1.0 {
                oklab_gradient(inks.angle, inks.from, inks.to)
            } else {
                oklab_gradient(inks.angle, inks.from.mix(inks.to, t0), inks.from.mix(inks.to, t1))
            };
            window.paint_quad(gpui::fill(b, background).corner_radii(corners));
        }
        PieceKind::Grip => window.paint_quad(gpui::fill(b, inks.grip.hsla()).corner_radii(corners)),
        PieceKind::Knob => {
            let glow = crate::plugins::panel_fx::glow(inks.ring.with_alpha(KNOB_GLOW.0), KNOB_GLOW.1, 0.0, 1.0);
            window.paint_drop_shadows(b, corners, &[glow]);
            window.paint_quad(gpui::quad(b, corners, inks.knob.hsla(), px(KNOB_RING_PX), inks.ring.hsla(), gpui::BorderStyle::Solid));
        }
    }
}

/// Draws a slider of `size` for `value` (`0..=1`) and binds its drag model
/// ([`crate::slider_model::bind`]). `on_change` writes a value and returns
/// the write's completion.
pub fn slider<R: IntoWrite>(id: ElementId, value: f32, size: Size, look: Look, palette: &MandaraPalette, on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> Stateful<Div> {
    let d = size.drawn();
    let v = crate::slider_model::shown(&id, value).clamp(0.0, 1.0);
    let rtl = crate::bidi::rtl();
    let large = size == Size::Large;
    // Thin sliders always keep the classic look.
    let design = if large { look.design.unwrap_or_else(crate::style::slider_design) } else { SliderDesign::Classic };
    let glass = crate::style::glass_controls() && design != SliderDesign::Segmented;
    // A glass knob rides on one unbroken track.
    let handle = crate::style::slider_handle() && design.uses_handle() && !glass;
    let Press { amount: press, phase, moving } = press_state(&id, crate::slider_model::dragging(&id), design == SliderDesign::Wavy, Instant::now());

    let (from, to) = match (large, look.muted) {
        (_, true) => (palette.on_surface_variant.with_alpha(MUTED_FILL.0), palette.on_surface_variant.with_alpha(MUTED_FILL.1)),
        // Material fills it in one colour.
        (true, false) if crate::m3::on() => (palette.primary, palette.primary),
        (true, false) => (palette.primary, crate::plugins::panel_fx::partner(palette.primary).with_lightness(palette.primary.lightness())),
        (false, false) => (palette.primary, palette.primary),
    };
    let inactive = if crate::m3::on() { crate::m3::Roles::of(palette).tonal.secondary_container } else if large { crate::plugins::panel_fx::wash(crate::plugins::panel_fx::WASH_TRACK, palette) } else { palette.surface_container_high };
    let on_fill = if look.muted { palette.on_surface } else { palette.on_primary };
    let angle = if rtl { ANGLE_START_TO_END_DEG + HALF_TURN_DEG } else { ANGLE_START_TO_END_DEG };
    let fill = |el: Div| if from == to { el.bg(from.hsla()) } else { el.bg(oklab_gradient(angle, from, to)) };
    // Margins on the reading-start / -end side.
    let margin_start = move |el: Div, m: f32| if rtl { el.mr(px(m)) } else { el.ml(px(m)) };
    let margin_end = move |el: Div, m: f32| if rtl { el.ml(px(m)) } else { el.mr(px(m)) };
    // Classic and Wavy set the handle between two gaps and end the track in
    // a stop dot; Continuous runs one track with a grip inside the fill.
    let gapped = handle && matches!(design, SliderDesign::Classic | SliderDesign::Wavy);
    let sound = look.sound.filter(|sound| large && sound.presence > 0.0);
    let presence = sound.map_or(0.0, |sound| sound.presence);
    // Pill and Segmented paint their whole track on a canvas, and so does
    // any design drawn from the sound.
    let painted = sound.is_some() || matches!(design, SliderDesign::Pill | SliderDesign::Segmented);
    // Clearance from the handle's centre to each track: none without gaps.
    let side = if gapped { d.handle_w / 2.0 + d.gap } else { 0.0 };
    let track_y = (d.h - d.track_h) / 2.0;
    let track = || div().absolute().top(px(track_y)).h(px(d.track_h)).min_w(px(0.0)).rounded_full();

    // Positions are laid out in the handle's travel: value 0 at its start,
    // 1 at its end (`Size::track`).
    let travel = || div().absolute().top_0().bottom_0().inset_start(px(d.start_inset)).inset_end(px(d.end_inset));
    // The inactive track: from past the handle to the end (under the whole
    // slider without gaps, the fill drawn over it).
    let rest = if painted {
        None
    } else if gapped {
        (v < 1.0).then(|| margin_start(track().inset_start(gpui::relative(v)).inset_end(px(-d.end_inset)), side).bg(inactive.hsla()))
    } else {
        Some(track().inset_start(px(-d.start_inset)).inset_end(px(-d.end_inset)).bg(inactive.hsla()))
    };
    // The active track: from the start to short of the handle, or without
    // gaps on to the slider's end at value 1.
    let active_end = if gapped { side } else { -d.end_inset * v };
    let active = (!painted).then(|| margin_end(fill(track().inset_start(px(-d.start_inset)).inset_end(gpui::relative(1.0 - v))), active_end));
    // A grip inside the fill's end, in the fill's own ink; on the value
    // itself, in the fill's colour, between the sound's bars.
    let grip = on_fill.with_alpha(GRIP_ALPHA).mix(to, presence);
    // Over a sound the grip is painted with it ([`sound_marker`]).
    let knob = (handle && !(sound.is_some() && design == SliderDesign::Continuous)).then(|| {
        let w = handle_width(&d, press);
        if design == SliderDesign::Continuous {
            let grip_h = d.track_h * GRIP_H;
            margin_start(div().absolute().top(px((d.h - grip_h) / 2.0)).h(px(grip_h)).w(px(w)).inset_start(gpui::relative(v)), -w / 2.0 - GRIP_BACK_PX).rounded_full().bg(grip.hsla())
        } else {
            margin_start(div().absolute().top(px((d.h - d.handle_h) / 2.0)).h(px(d.handle_h)).w(px(w)).inset_start(gpui::relative(v)), -w / 2.0).rounded_full().bg(to.hsla())
        }
    });
    // The stop dot at the inactive track's end.
    let stop = (gapped && v < STOP_DOT_HIDE).then(|| {
        div().absolute().top(px((d.h - d.stop_dot) / 2.0)).inset_end(px((d.track_h - d.stop_dot) / 2.0)).size(px(d.stop_dot)).rounded_full().bg(to.with_alpha(to.alpha() * (1.0 - presence)).hsla())
    });
    // The canvas-drawn parts: the pill and the steps under the icon, the
    // wave on the fill.
    let inks = Inks {
        from,
        to,
        rest: if design == SliderDesign::Segmented { inactive.mix(crate::plugins::panel_fx::wash(crate::plugins::panel_fx::WASH_STRONG, palette), press.clamp(0.0, 1.0)) } else { inactive },
        // A light bead in both themes (the lighter of the surface and its ink).
        knob: if palette.surface_base.lightness() < palette.on_surface.lightness() { palette.on_surface } else { palette.surface_base },
        ring: if look.muted { palette.on_surface_variant } else { palette.primary },
        grip,
        angle,
    };
    // The wave: the fill's ink softened toward the fill, opaque (its dots
    // overlap, so a translucent ink would bead).
    let wave_ink = if look.muted { on_fill } else { on_fill.mix(from, WAVE_SOFTEN) };
    let drawn = if let Some(sound) = sound {
        Some(
            canvas(|_, _, _| {}, {
                let style = look.sound_style.unwrap_or_else(crate::style::slider_visualizer_style);
                let rest = inactive.mix(crate::plugins::panel_fx::wash(SOUND_REST, palette), presence);
                move |bounds, _, window, cx| {
                    let width = f32::from(bounds.size.width);
                    let field = sound_field(width, v, design, handle, phase, presence);
                    paint_piece(window, &sound_cap(&field, presence), bounds, rtl, inks);
                    paint_sound(window, cx, field, style, sound, bounds, rtl, (from, to), rest);
                    // (Glass brings its own knob.)
                    if let Some(marker) = sound_marker(width, v, design, handle, press, presence).filter(|_| !glass) {
                        paint_piece(window, &marker, bounds, rtl, inks);
                    }
                }
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    } else {
        match design {
        SliderDesign::Pill => Some(
            canvas(|_, _, _| {}, move |bounds, _, window, _| {
                for piece in pill_pieces(f32::from(bounds.size.width), v, press).into_iter().take(if glass { 2 } else { 3 }) {
                    paint_piece(window, &piece, bounds, rtl, inks);
                }
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        ),
        SliderDesign::Segmented => Some(
            canvas(|_, _, _| {}, move |bounds, _, window, _| {
                for piece in segment_pieces(f32::from(bounds.size.width), v) {
                    paint_piece(window, &piece, bounds, rtl, inks);
                }
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        ),
        SliderDesign::Wavy => Some(
            canvas(|_, _, _| {}, move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let r = WAVE_STROKE_PX / 2.0;
                for (x, y) in wave_dots(width, v, handle, press, phase) {
                    let x = if rtl { width - x } else { x };
                    let dot = Bounds::new(point(bounds.origin.x + px(x - r), bounds.origin.y + px(y - r)), gpui::size(px(WAVE_STROKE_PX), px(WAVE_STROKE_PX)));
                    // Unsnapped, so the curve stays smooth.
                    window.paint_subpixel_quad(gpui::fill(dot, wave_ink.hsla()).corner_radii(px(r)));
                }
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        ),
        SliderDesign::Classic | SliderDesign::Continuous => None,
        }
    };
    let icon = look.icon.map(|name| {
        // The fill holds the icon at every value, zero too.
        div().absolute().top_0().inset_start(px(crate::m3::or(ICON_INSET_PX, ICON_INSET_M3_PX))).h_full().flex().items_center().child(crate::icons::icon(name, ICON_PX, on_fill))
    });
    let bead = glass.then(|| {
        canvas(|_, _, _| {}, move |bounds, _, window, _| {
            let x = glass_x(f32::from(bounds.size.width), v, size);
            glass_knob(window, bounds.origin, if rtl { f32::from(bounds.size.width) - x } else { x }, d.h / 2.0, glass_size(size), inks.knob, press, false);
        })
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    });
    let bubble = look.label.filter(|_| press > PRESS_VISIBLE).map(|label| {
        let shown = press.clamp(0.0, 1.0);
        // A slot centred on the handle, standing on the slider's top edge.
        let slot = margin_start(div().absolute().bottom(px(d.h + BUBBLE_GAP_PX - BUBBLE_RISE_PX * (1.0 - shown))).w(px(BUBBLE_SLOT_PX)).inset_start(gpui::relative(v)), -BUBBLE_SLOT_PX / 2.0);
        travel().child(slot.flex().justify_center().opacity(shown).child(
            div()
                .h(px(BUBBLE_H_PX))
                .px(px(BUBBLE_PAD_X_PX))
                .rounded_full()
                .flex()
                .items_center()
                .bg(palette.on_surface.hsla())
                .text_color(palette.surface_base.hsla())
                .text_size(px(BUBBLE_TEXT_PX))
                .font_weight(FontWeight::MEDIUM)
                .font_features(crate::fonts::tabular_nums())
                .whitespace_nowrap()
                .child(label(v)),
        ))
    });

    let el = div()
        .id(id.clone())
        .relative()
        .h(px(d.h))
        .when(large, |el| el.w_full())
        .cursor_pointer()
        .child(travel().children(rest).children(active).children(knob))
        .children(stop)
        .children(drawn)
        .children(icon)
        .children(bead)
        .children(bubble)
        // Keeps frames coming while the press springs (and the wave flows).
        .child(canvas(|_, _, _| {}, move |_, _, window, _| {
            if moving {
                window.request_animation_frame();
            }
        }));
    crate::slider_model::bind(el, id, size.track(), on_change)
}

/// The thin slider standing upright, `length` tall: value 0 at the bottom,
/// 1 at the top, for a bar on a side edge.
pub fn upright<R: IntoWrite>(id: ElementId, value: f32, length: f32, palette: &MandaraPalette, on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> Stateful<Div> {
    let d = Size::Standard.drawn();
    let v = crate::slider_model::shown(&id, value).clamp(0.0, 1.0);
    let Press { amount: press, moving, .. } = press_state(&id, crate::slider_model::dragging(&id), false, Instant::now());
    let glass = crate::style::glass_controls();
    let handle = crate::style::slider_handle() && !glass;
    // Clearance from the handle's centre to each track: none without one.
    let side = if handle { d.handle_w / 2.0 + d.gap } else { 0.0 };
    let track = || div().absolute().left(px((d.h - d.track_h) / 2.0)).w(px(d.track_h)).min_h(px(0.0)).rounded_full();
    // The handle's travel: value 0 at its bottom, 1 at its top.
    let rest = (v < 1.0).then(|| track().top(px(-d.end_inset)).bottom(gpui::relative(v)).mb(px(side)).bg(palette.surface_container_high.hsla()));
    let active_end = if handle { side } else { -d.end_inset * v };
    let active = track().bottom(px(-d.start_inset)).top(gpui::relative(1.0 - v)).mt(px(active_end)).bg(palette.primary.hsla());
    let knob = handle.then(|| {
        let thick = handle_width(&d, press);
        div().absolute().left(px((d.h - d.handle_h) / 2.0)).w(px(d.handle_h)).h(px(thick)).bottom(gpui::relative(v)).mb(px(-thick / 2.0)).rounded_full().bg(palette.primary.hsla())
    });
    let stop = (handle && v < STOP_DOT_HIDE).then(|| div().absolute().left(px((d.h - d.stop_dot) / 2.0)).top(px((d.track_h - d.stop_dot) / 2.0)).size(px(d.stop_dot)).rounded_full().bg(palette.primary.hsla()));
    let el = div()
        .id(id.clone())
        .relative()
        .flex_none()
        .w(px(d.h))
        .h(px(length))
        .cursor_pointer()
        .child(div().absolute().left_0().right_0().top(px(d.end_inset)).bottom(px(d.start_inset)).children(rest).child(active).children(knob))
        .children(stop)
        .children(glass.then(|| {
            let ink = crate::components::glass::knob_ink(palette);
            canvas(|_, _, _| {}, move |bounds, _, window, _| {
                let (length, (w, h)) = (f32::from(bounds.size.height), glass_size(Size::Standard));
                glass_knob(window, bounds.origin, d.h / 2.0, length - glass_x(length, v, Size::Standard), (h, w), ink, press, true);
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        }))
        .child(canvas(|_, _, _| {}, move |_, _, window, _| {
            if moving {
                window.request_animation_frame();
            }
        }));
    crate::slider_model::bind_vertical(el, id, Size::Standard.track(), on_change)
}

/// How a track position slider looks ([`progress`]).
#[derive(Copy, Clone)]
pub struct Progress {
    /// The position, `0..=1`; `None` for a live stream, which has none (only
    /// a slider that is a visualizer shows one).
    pub value: Option<f32>,
    /// The track's length is known: a knob marks the position.
    pub known: bool,
    /// The player can seek: the slider can be dragged.
    pub seekable: bool,
    /// The sidebar card's smaller size.
    pub compact: bool,
    /// The fill's gradient.
    pub colors: (Color, Color),
    /// The slider is a visualizer ([`crate::slider_visualizer::marked`]): it
    /// takes the taller slot, also at rest, so nothing moves when it plays.
    pub visualizer: bool,
    /// Draw the track from this sound; `None` is plain.
    pub sound: Option<Sound>,
    /// How to draw it; `None` follows `style.slider_visualizer_style`.
    pub sound_style: Option<SliderVisualizerStyle>,
    /// Which track of which player this is ([`crate::slider_model::held_in`]):
    /// a drag or its preview never carries over into another.
    pub track: u64,
}

impl Progress {
    /// This look with your value while you hold the slider `id`: every
    /// owner's preview follows the pointer, whatever value it passes in.
    /// Another track, or one that can't seek, has nothing of yours to show.
    pub fn held(self, id: &ElementId) -> Self {
        let held = crate::slider_model::held_in(id, self.track).filter(|_| self.seekable);
        Self { value: held.or(self.value), ..self }
    }
}

fn sized((compact, full): (f32, f32), small: bool) -> f32 {
    if small { compact } else { full }
}

/// The height of a track position slider's slot.
pub const fn progress_h(compact: bool, visualizer: bool) -> f32 {
    match (visualizer, compact) {
        (true, true) => PROGRESS_SOUND_PX.0,
        (true, false) => PROGRESS_SOUND_PX.1,
        (false, true) => PROGRESS_KNOB_PX.0 + PROGRESS_HEADROOM_PX,
        (false, false) => PROGRESS_KNOB_PX.1 + PROGRESS_HEADROOM_PX,
    }
}

/// Where a track position slider `width` wide draws the sound (its fill is
/// never shorter than its track is thick), clear of the `knob` that marks
/// a known position.
pub fn progress_field(width: f32, value: Option<f32>, compact: bool, knob: bool, presence: f32) -> Field {
    let (h, track_h) = (progress_h(compact, true), sized(PROGRESS_TRACK_PX, compact));
    Field { width, start: 0.0, centre: h / 2.0, track_h, heights: (track_h, h), fill_end: value.map_or(width, |v| (v * width).max(track_h)), clear: if knob && value.is_some() { (sized(PROGRESS_KNOB_PX, compact) / 2.0 + SOUND_GRIP_GAP_PX) * presence } else { 0.0 }, steps: 0, column: 1.0, ride: None }
}

/// The slider that shows where the playing track is. Drag it and it
/// previews under the pointer; `on_seek` gets the position (`0..=1`) once,
/// when you let go. A track that can't seek is only drawn. It runs left to
/// right in every language, like the player buttons under it.
pub fn progress<R: IntoWrite>(id: ElementId, look: Progress, palette: &MandaraPalette, on_seek: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> Stateful<Div> {
    let look = look.held(&id);
    let (h, track_h, knob) = (progress_h(look.compact, look.visualizer), sized(PROGRESS_TRACK_PX, look.compact), sized(PROGRESS_KNOB_PX, look.compact));
    let wash = |amount| crate::plugins::panel_fx::wash(amount, palette);
    let (from, to) = look.colors;
    let track = wash(PROGRESS_WASH);
    let drawn = match look.sound.filter(|sound| sound.presence > 0.0) {
        Some(sound) => {
            let (style, value, compact, known) = (look.sound_style.unwrap_or_else(crate::style::slider_visualizer_style), look.value, look.compact, look.known);
            let rest = track.mix(wash(SOUND_REST), sound.presence);
            // A live stream has no position: all of it takes the colours.
            let fill = if value.is_some() { (from, to) } else { (track.mix(from, sound.presence), track.mix(to, sound.presence)) };
            canvas(|_, _, _| {}, move |bounds, _, window, cx| {
                paint_sound(window, cx, progress_field(f32::from(bounds.size.width), value, compact, known, sound.presence), style, sound, bounds, false, fill, rest);
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element()
        }
        None => div()
            .absolute()
            .top(px((h - track_h) / 2.0))
            .left_0()
            .w_full()
            .h(px(track_h))
            .rounded_full()
            .bg(track.hsla())
            .children(look.value.map(|v| div().h_full().w(gpui::relative(v)).min_w(px(track_h)).rounded_full().bg(oklab_gradient(ANGLE_START_TO_END_DEG, from, to))))
            .into_any_element(),
    };
    let bead = look.value.filter(|_| look.known).map(|v| {
        let ink = if palette.is_dark { Color::oklch(PROGRESS_KNOB_DARK.0, PROGRESS_KNOB_DARK.1, from.hue()) } else { Color::oklch(PROGRESS_KNOB_LIGHT_L, 0.0, 0.0) };
        let glow = crate::plugins::panel_fx::glow;
        let shadows = [
            glow(to.with_alpha(PROGRESS_GLOW.0), PROGRESS_GLOW.1, 0.0, 0.0),
            glow(Color::oklch(0.0, 0.0, 0.0).with_alpha(PROGRESS_SHADOW.0), PROGRESS_SHADOW.1, 0.0, PROGRESS_SHADOW.2),
        ];
        // Glass lifts while it is held, and the track shows through it.
        let lift = crate::style::glass_controls().then(|| press_state(&id, crate::slider_model::dragging(&id), false, Instant::now()));
        canvas(|_, _, _| {}, move |bounds, _, window, _| {
            if let Some(press) = lift {
                if press.moving {
                    window.request_animation_frame();
                }
                crate::components::glass::thumb(ink.hsla(), press.amount).paint_at(bounds, window);
                return;
            }
            let corners = gpui::Corners::all(px(knob / 2.0));
            window.paint_drop_shadows(bounds, corners, &shadows);
            window.paint_quad(gpui::fill(bounds, ink.hsla()).corner_radii(corners));
        })
        .absolute()
        .top(px((h - knob) / 2.0))
        .left(gpui::relative(v))
        .ml(px(-knob / 2.0))
        .size(px(knob))
    });
    let el = div().id(id.clone()).relative().w_full().h(px(h)).child(drawn).children(bead);
    if look.seekable {
        crate::slider_model::bind_seek(el.cursor_pointer(), id, Track::EDGE_TO_EDGE, look.track, on_seek)
    } else {
        crate::slider_model::cancel(&id);
        el
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colours kept for a field are the ones its pieces would mix, to
    /// within one shade of a screen, no further along than the next stop.
    /// (Where a colour leaves the screen's range the mix itself jumps.)
    #[test]
    fn kept_colours_show_no_step() {
        const STOP: f32 = 1.0 / (INK_STOPS - 1) as f32;
        const SHADE: f32 = 1.0 / 255.0;
        for (from, to) in [(Color::oklch(0.8, 0.13, 200.0), Color::oklch(0.8, 0.15, 225.0)), (Color::oklch(0.5, 0.2, 350.0), Color::oklch(0.7, 0.05, 20.0))] {
            let inks = SoundInks::new((from, to), Color::oklch(0.3, 0.0, 0.0), true);
            for i in 0..=1000 {
                let bit = Bit { x: 0.0, y: 0.0, w: 1.0, h: 1.0, r: 0.0, filled: 1.0, at: i as f32 / 1000.0 };
                let kept = gpui::Rgba::from(inks.of(&bit));
                let near = [bit.at - STOP, bit.at, bit.at + STOP].map(|at| from.mix(to, at).rgba());
                for (name, channel) in [("red", (|c| c.r) as fn(gpui::Rgba) -> f32), ("green", |c| c.g), ("blue", |c| c.b)] {
                    let (lo, hi) = near.map(channel).into_iter().fold((1.0f32, 0.0f32), |(lo, hi), c| (lo.min(c), hi.max(c)));
                    let c = channel(kept);
                    assert!((lo - SHADE..=hi + SHADE).contains(&c), "{name} {c} at {}, not {lo} to {hi}", bit.at);
                }
            }
        }
    }

    /// Thick slider widths the shell draws (mixer rows up to the sidebar).
    const WIDTHS: [f32; 4] = [120.0, 180.0, 260.0, 420.0];
    /// Values from empty to full.
    fn values() -> impl Iterator<Item = f32> {
        (0..=40).map(|i| i as f32 / 40.0)
    }
    /// Presses from resting past a springy overshoot.
    const PRESSES: [f32; 4] = [0.0, 0.5, 1.0, 1.2];
    /// The default motion, whatever other tests set globally.
    const MOTION: mandara_core::spring::MotionProfile = mandara_core::spring::MotionProfile { feel: mandara_core::SpringConfig::new(mandara_core::spring::DEFAULT_STIFFNESS, mandara_core::spring::DEFAULT_DAMPING, mandara_core::spring::DEFAULT_MASS), reduce: false };

    #[test]
    fn the_handle_sits_inside_the_slider_with_room_for_its_gaps() {
        for size in [Size::Standard, Size::Large] {
            let d = size.dims();
            assert!(d.handle_h <= d.h && d.track_h <= d.h, "{size:?}: everything inside the hit area");
            assert!(d.start_inset >= d.handle_w / 2.0 && d.end_inset >= d.handle_w / 2.0, "{size:?}: the handle never leaves the slider");
            assert!(d.stop_dot < d.track_h, "{size:?}: the stop dot fits the track");
            // At value 0 the handle's centre is under the pointer at the start inset.
            let t = d.track();
            assert_eq!(t.position_of(0.0, 0.0, 300.0, false), d.start_inset);
            assert_eq!(t.position_of(1.0, 0.0, 300.0, false), 300.0 - d.end_inset);
        }
        // The thick slider's fill always holds its icon.
        let large = Size::Large.dims();
        assert!(large.start_inset - large.handle_w / 2.0 - large.gap >= ICON_INSET_PX + ICON_PX);
    }

    /// A press puts the thin slider's glass knob under the pointer, at the
    /// ends too.
    #[test]
    fn a_glass_knob_is_where_the_pointer_is() {
        for material in [false, true] {
            let track = Size::Standard.drawn_in(material, true).track();
            for v in [0.0, 0.1, 0.5, 1.0] {
                assert!((track.position_of(v, 0.0, 200.0, false) - glass_x(200.0, v, Size::Standard)).abs() < 0.01, "{v}");
            }
        }
        assert_eq!(glass_x(10.0, 1.0, Size::Standard), 5.0, "one too short for its knob");
    }

    /// The classic thick slider is v0.22.0's: the same metrics, the handle
    /// between two gaps, a stop dot until the very end.
    #[test]
    fn the_classic_design_keeps_the_v0_22_metrics() {
        assert_eq!(SliderDesign::default(), SliderDesign::Classic);
        assert_eq!(Size::Large.dims(), Dims { h: 40.0, track_h: 40.0, handle_h: 40.0, handle_w: 4.0, gap: 4.0, start_inset: 42.0, end_inset: 4.0, stop_dot: 6.0 });
        assert_eq!(Size::Standard.dims(), Dims { h: 24.0, track_h: 10.0, handle_h: 22.0, handle_w: 4.0, gap: 4.0, start_inset: 2.0, end_inset: 2.0, stop_dot: 4.0 });
        assert_eq!((PRESS_NARROW, STOP_DOT_HIDE), (0.5, 0.97));
        assert!(SliderDesign::Classic.uses_handle() && SliderDesign::Wavy.uses_handle() && SliderDesign::Continuous.uses_handle());
        assert!(!SliderDesign::Pill.uses_handle() && !SliderDesign::Segmented.uses_handle());
    }

    /// The Continuous design is one track: its grip sits inside the fill's
    /// end, clear of the icon even at zero, and never past the slider's end.
    #[test]
    fn the_continuous_grip_stays_inside_the_fill_and_clear_of_the_icon() {
        let d = Size::Large.dims();
        // At value 0 the fill ends at the handle's centre (`start_inset`).
        let (grip_start, grip_end) = (d.start_inset - GRIP_BACK_PX - d.handle_w / 2.0, d.start_inset - GRIP_BACK_PX + d.handle_w / 2.0);
        assert!(grip_start > ICON_INSET_PX + ICON_PX, "clear of the icon");
        assert!(grip_end < d.start_inset, "inside the fill");
        // At value 1 the handle's centre is `end_inset` from the end and the
        // fill reaches the end, past the grip.
        assert!(d.handle_w / 2.0 - GRIP_BACK_PX < d.end_inset, "inside the fill's end");
        const { assert!(GRIP_H > 0.0 && GRIP_H < 1.0, "shorter than the track") };
    }

    /// While the sound fades in or out it still reaches under the grip and
    /// the knob, so both are painted after it; a gapped handle always
    /// stands clear.
    #[test]
    fn what_marks_the_value_stays_over_the_sound() {
        let sound = |presence| Sound { levels: [1.0; mandara_services::spectrum::BANDS], presence, live: None };
        let over = |bit: &Bit, x0: f32, x1: f32| bit.x + 0.01 < x1 && bit.x + bit.w > x0 + 0.01;
        for design in SliderDesign::ALL {
            let mut covered = 0;
            for (width, v) in WIDTHS.into_iter().flat_map(|w| values().map(move |v| (w, v))) {
                for presence in (1..=20).map(|i| i as f32 / 20.0) {
                    let field = sound_field(width, v, design, true, 0.0, presence);
                    let marker = sound_marker(width, v, design, true, 0.0, presence);
                    let (x0, x1) = match (&marker, design) {
                        (Some(m), _) => (m.x, m.end()),
                        (None, SliderDesign::Classic | SliderDesign::Wavy) => (value_x(v, width) - 2.0, value_x(v, width) + 2.0),
                        (None, SliderDesign::Segmented) => continue,
                        (None, _) => panic!("{design:?}: nothing marks {v} at {presence}"),
                    };
                    let hit = [SliderVisualizerStyle::Bars, SliderVisualizerStyle::Wave].into_iter().any(|style| field.pieces(style, sound(presence)).any(|bit| over(&bit, x0, x1)));
                    assert!(marker.is_some() || !hit, "{design:?}: the sound covers the handle at {v}, {presence}");
                    covered += usize::from(hit);
                }
            }
            assert_eq!(covered > 0, matches!(design, SliderDesign::Pill | SliderDesign::Continuous), "{design:?}");
        }
    }

    #[test]
    fn the_pill_knob_stays_on_the_track_clear_of_the_icon_and_grows_when_pressed() {
        let d = Size::Large.dims();
        for width in WIDTHS {
            for v in values() {
                for press in PRESSES {
                    let [rest, fill, knob] = pill_pieces(width, v, press);
                    assert_eq!((rest.x, rest.w), (0.0, width), "the track spans the slider");
                    assert!(fill.x == 0.0 && fill.end() <= width + 1e-3, "{width} {v}: the fill stays inside");
                    assert!(knob.x >= ICON_END_PX + KNOB_ICON_GAP_PX - 1e-3, "{width} {v} {press}: clear of the icon ({})", knob.x);
                    assert!(knob.end() <= width - KNOB_END_PAD_PX + 1e-3, "{width} {v} {press}: inside the slider's end");
                    assert!(knob.y >= 0.0 && knob.y + knob.h <= d.h, "inside the hit area");
                    assert!(knob.start_r * 2.0 <= knob.w.min(knob.h) + 1e-3, "fully rounded, never past its own size");
                    // Between the ends it sits under the pointer, on the
                    // fill's end (the fill reaches its centre).
                    let centre = value_x(v, width);
                    if centre - knob.w / 2.0 > ICON_END_PX + KNOB_ICON_GAP_PX && centre + knob.w / 2.0 < width - KNOB_END_PAD_PX {
                        assert!((knob.x + knob.w / 2.0 - centre).abs() < 1e-3, "{width} {v}: under the pointer");
                        assert!(fill.end() + 1e-3 >= centre, "{width} {v}: on the fill's end");
                    }
                }
            }
        }
        let ([.., resting], [.., held]) = (pill_pieces(260.0, 0.5, 0.0), pill_pieces(260.0, 0.5, 1.0));
        assert_eq!((resting.w, resting.h), (KNOB_PX, KNOB_PX), "a circle at rest");
        assert!(held.w > resting.w && held.h > held.w, "an upright pill while pressed");
        let track = Size::Large.drawn_in(true, false).track_h;
        let (rest, held) = (pill_knob(0.0, track, KNOB_PAD_M3_PX), pill_knob(1.0, track, KNOB_PAD_M3_PX));
        assert_eq!(rest, (KNOB_PX, KNOB_PX));
        assert!(held.0 > rest.0 && held.1 > held.0 && held.1 < track, "in Material too: {held:?}");
    }

    #[test]
    fn segments_fill_in_order_and_never_overlap() {
        for width in WIDTHS {
            let mut last_filled = 0.0;
            for v in values() {
                // Each step's extent: its track, or its fill when full.
                let mut steps: Vec<(f32, f32)> = Vec::new();
                let (mut filled, mut cells) = (0.0, 0);
                for piece in segment_pieces(width, v) {
                    assert!(piece.x >= -1e-3 && piece.end() <= width + 1e-3, "{width} {v}: inside the slider");
                    assert!(piece.start_r <= piece.w / 2.0 + 1e-3 && piece.end_r <= piece.w / 2.0 + 1e-3 && piece.start_r <= piece.h / 2.0, "radii fit the piece");
                    match piece.kind {
                        PieceKind::Rest => cells += 1,
                        PieceKind::Fill { t0, t1 } => {
                            assert!(t0 >= 0.0 && t1 <= 1.0 + 1e-4 && t0 < t1, "a slice of the fill's gradient");
                            assert!(piece.x >= filled - 1e-3, "{width} {v}: fills run in order");
                            filled = piece.end();
                        }
                        PieceKind::Knob | PieceKind::Grip => panic!("no knob on the steps"),
                    }
                    match steps.last_mut() {
                        Some((start, end)) if (piece.x - *start).abs() < 1e-3 => *end = end.max(piece.end()),
                        _ => steps.push((piece.x, piece.end())),
                    }
                }
                assert_eq!(steps.len(), SEGMENTS, "{width} {v}: every step drawn once");
                assert!(steps.windows(2).all(|w| w[1].0 - w[0].1 >= SEGMENT_GAP_PX - 1e-3), "{width} {v}: a gap between steps, never an overlap");
                assert!(filled >= last_filled - 1e-3, "{width}: more value, more fill");
                assert!(filled >= ICON_END_PX, "{width} {v}: the fill holds the icon");
                last_filled = filled;
                if v == 1.0 {
                    assert_eq!(cells, 0, "full: no track left");
                    assert!((filled - width).abs() < 1e-3, "full: the last step fills to the end");
                }
            }
            assert_eq!(segment_pieces(width, 0.0).filter(|p| p.kind == PieceKind::Rest).count(), SEGMENTS, "{width}: every step shows at zero");
        }
    }

    #[test]
    fn the_wave_rides_the_fill_clear_of_the_icon_and_the_handle() {
        let d = Size::Large.dims();
        for width in WIDTHS {
            for v in values() {
                for handle in [true, false] {
                    for press in PRESSES {
                        let fill_end = if handle { value_x(v, width) - d.handle_w / 2.0 - d.gap } else { open_fill_end(v, width) };
                        for (x, y) in wave_dots(width, v, handle, press, 1.0) {
                            assert!(x - WAVE_STROKE_PX / 2.0 >= ICON_END_PX, "{width} {v}: clear of the icon");
                            assert!(x + WAVE_STROKE_PX / 2.0 <= fill_end, "{width} {v} {handle}: on the fill, short of the handle");
                            assert!(y - WAVE_STROKE_PX / 2.0 >= 0.0 && y + WAVE_STROKE_PX / 2.0 <= d.h, "inside the track");
                        }
                    }
                }
            }
        }
        // Too little fill for a wavelength: no wave.
        assert_eq!(wave_dots(260.0, 0.0, true, 0.0, 0.0).count(), 0);
        // A whole wavelength on is the resting wave again, so letting go
        // ends on exactly the picture it started from.
        let rest: Vec<_> = wave_dots(260.0, 0.8, true, 0.0, 0.0).collect();
        let around: Vec<_> = wave_dots(260.0, 0.8, true, 0.0, std::f32::consts::TAU).collect();
        assert!(rest.iter().zip(&around).all(|(a, b)| (a.1 - b.1).abs() < 1e-3));
        assert!(rest.iter().any(|(_, y)| (y - d.h / 2.0).abs() > WAVE_AMPLITUDE_PX * 0.9), "it really waves");
    }

    #[test]
    fn pieces_mirror_in_right_to_left_languages() {
        let origin = point(px(10.0), px(5.0));
        for piece in pill_pieces(260.0, 0.3, 1.0).into_iter().chain(segment_pieces(260.0, 0.45)) {
            let (ltr, rtl) = (piece.bounds(origin, 260.0, false), piece.bounds(origin, 260.0, true));
            assert_eq!(ltr.size, rtl.size);
            assert!((f32::from(ltr.origin.x - origin.x) + f32::from(rtl.origin.x - origin.x) + piece.w - 260.0).abs() < 1e-3, "mirrored about the slider's middle");
            let (l, r) = (piece.corners(false), piece.corners(true));
            assert_eq!((l.top_left, l.top_right), (r.top_right, r.top_left), "the start's corners move to the right");
        }
    }

    #[test]
    fn pressing_springs_the_handle_narrower_and_back() {
        let key: ElementId = "press-test".into();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + std::time::Duration::from_millis(ms);
        assert_eq!(press_state_in(&key, false, false, t0, &MOTION), Press::REST, "untouched: nothing kept");
        let mut peak: f32 = 0.0;
        let mut ms = 0;
        loop {
            let p = press_state_in(&key, true, false, at(ms), &MOTION);
            assert_eq!(p.phase, 0.0, "no wave without flow");
            peak = peak.max(p.amount);
            if !p.moving {
                assert!((p.amount - 1.0).abs() < 1e-3, "settles pressed");
                break;
            }
            ms += 7;
            assert!(ms < 2000, "settles");
        }
        assert!(peak > 1.0, "a springy press overshoots a little ({peak})");
        let d = Size::Standard.dims();
        assert_eq!(handle_width(&d, 1.0), d.handle_w * (1.0 - PRESS_NARROW));
        assert_eq!(handle_width(&d, 0.0), d.handle_w);
        loop {
            let p = press_state_in(&key, false, false, at(ms), &MOTION);
            if !p.moving {
                assert_eq!(p.amount, 0.0);
                break;
            }
            ms += 7;
            assert!(ms < 4000, "springs back");
        }
        assert!(PRESS.with(|m| !m.borrow().contains_key(&key)), "a released slider's spring is dropped");
    }

    #[test]
    fn the_wave_flows_only_while_held_and_comes_to_rest_where_it_began() {
        let key: ElementId = "wave-test".into();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + std::time::Duration::from_millis(ms);
        let mut ms = 0;
        let mut phases = Vec::new();
        for _ in 0..120 {
            let p = press_state_in(&key, true, true, at(ms), &MOTION);
            assert!(p.moving, "held: frames keep coming while it flows");
            assert!((0.0..std::f32::consts::TAU).contains(&p.phase));
            phases.push(p.phase);
            ms += 7;
        }
        assert!(phases.windows(2).any(|w| w[1] != w[0]), "it flows");
        loop {
            let p = press_state_in(&key, false, true, at(ms), &MOTION);
            if !p.moving {
                assert_eq!(p, Press::REST, "at rest the wave is back where it started");
                break;
            }
            ms += 7;
            assert!(ms < 6000, "it settles after a wavelength at most");
        }
        assert!(PRESS.with(|m| !m.borrow().contains_key(&key)), "nothing kept once still");
        assert_eq!(press_state_in(&key, false, true, at(ms + 7), &MOTION), Press::REST, "no idle frames");
    }

    #[test]
    fn reduced_motion_keeps_the_wave_still() {
        let reduced = mandara_core::spring::MotionProfile { reduce: true, ..Default::default() };
        let key: ElementId = "wave-reduced".into();
        let t0 = Instant::now();
        let held = press_state_in(&key, true, true, t0, &reduced);
        let later = press_state_in(&key, true, true, t0 + std::time::Duration::from_millis(200), &reduced);
        let released = press_state_in(&key, false, true, t0 + std::time::Duration::from_millis(207), &reduced);
        assert_eq!((held.phase, later.phase), (0.0, 0.0), "no flow");
        assert!(!later.moving, "no frames asked for while held still");
        assert_eq!(released, Press::REST, "let go: at rest at once");
    }
}
