//! Progress designs (`style.progress_design`): the shell's meters
//! ([`crate::plugins::panel_fx::meter`]: disks, temperatures, batteries,
//! processes, reading progress) and Studio's progress bars.
//!
//! - **Classic**: drawn by each bar's own code (a rounded track, the fill
//!   over it).
//! - **Material**: Material 3's linear indicator: the fill, a gap as wide
//!   as the bar is thick, the track, and a stop dot at its end.
//! - **Wavy**: Material 3 Expressive's wavy indicator: the fill drawn as a
//!   wave (flat near empty and full), then the gap and the track. The wave
//!   swings inside the bar's own height (a thinner stroke leaves it room),
//!   so a wavy bar takes exactly a classic bar's space; it never moves on
//!   its own.
//! - **Segmented**: ten rounded steps.
//! - **Dots**: a row of round dots as wide as the bar is thick, spread
//!   over its width, lighting up one after another (sixteen around a
//!   ring).
//! - **Rail**: the fill at full thickness over a hairline rail (a hairline
//!   ring under the fill's arc).
//!
//! [`pieces`] and [`wave`] are the pure geometry, in px from the bar's
//! reading start and top (mirrored right to left when painted), fixed-size
//! iterators that allocate nothing.

use gpui::{Bounds, Div, ParentElement as _, Pixels, Styled, canvas, div, point, px};
use mandara_core::{ToGpui as _, oklab_gradient};
use mandara_theme::Color;

use super::ProgressDesign;
use crate::slider::{Piece, PieceKind};

pub use crate::icons::ring_as;

/// Steps of the segmented design.
pub const SEGMENTS: usize = 10;
/// The Material gap is as wide as the bar is thick, within these bounds.
const GAP_PX: (f32, f32) = (2.0, 6.0);
/// The stop dot hides once the fill comes this close to the end.
const STOP_HIDE: f32 = 0.97;
/// Gap between segments as a share of the bar's thickness, and its least.
const SEGMENT_GAP_SHARE: f32 = 0.6;
const SEGMENT_GAP_MIN_PX: f32 = 2.0;
/// The least gap between dots as a share of their diameter and in px, and
/// the most dots a bar draws (a fixed bound whatever its width).
const DOT_GAP_SHARE: f32 = 0.7;
const DOT_GAP_MIN_PX: f32 = 2.0;
pub const DOTS_MAX: usize = 64;
/// The rail's thickness as a share of the bar's, and its least, px.
const RAIL_SHARE: f32 = 0.34;
const RAIL_MIN_PX: f32 = 1.5;
/// A hairline rail is this many times as opaque as a full track (at most
/// fully opaque), so it still reads at a third of the thickness.
const RAIL_INK: f32 = 2.6;
/// The wave's stroke as a share of the bar's thickness (Material's 4 dp
/// stroke in its 10 dp container), its wavelength as a share of the bar's
/// thickness (Material's 40 dp in 10), and the spacing of the dots that
/// draw it.
const WAVE_STROKE_SHARE: f32 = 0.4;
/// The thickest the wave gets (Material's 4 dp stroke): thick meters keep a
/// fine wave.
const WAVE_STROKE_MAX_PX: f32 = 4.0;
const WAVE_LENGTH_SHARE: f32 = 4.0;
/// The shortest wavelength (Material's indeterminate 20 dp): thin meters keep a
/// gentle wave.
const WAVE_LENGTH_MIN_PX: f32 = 20.0;
const WAVE_STEP_PX: f32 = 1.0;
/// The wave flattens below and above these values (Material's amplitude
/// function), easing over this much of the bar.
const WAVE_FLAT: (f32, f32) = (0.1, 0.95);
const WAVE_EASE: f32 = 0.05;
/// Gradient angle along the reading direction.
const ANGLE_START_TO_END_DEG: f32 = 90.0;
const HALF_TURN_DEG: f32 = 180.0;

/// How tall a bar of thickness `h` is drawn in `design`: `h` in every
/// design, so changing designs never moves what sits around a meter.
pub fn height(_design: ProgressDesign, h: f32) -> f32 {
    h
}

/// The wave's stroke (and the wavy track's thickness) for a bar `h` thick.
pub fn wave_stroke(h: f32) -> f32 {
    (h * WAVE_STROKE_SHARE).min(WAVE_STROKE_MAX_PX)
}

fn gap(h: f32) -> f32 {
    h.clamp(GAP_PX.0, GAP_PX.1)
}

/// The rail's colour from a full track's `track` colour: deeper, since it
/// is only a hairline.
pub fn rail_ink(track: Color) -> Color {
    track.with_alpha((track.alpha() * RAIL_INK).min(1.0))
}

/// The rail's thickness under a bar `h` thick (never thicker than the bar).
pub fn rail(h: f32) -> f32 {
    (h * RAIL_SHARE).max(RAIL_MIN_PX).min(h.max(0.0))
}

/// How many dots a bar `w` wide and `h` thick draws, and the distance
/// between their centres: as many as fit with at least the dot gap between
/// them, spread over the whole width (at most [`DOTS_MAX`]).
pub fn dot_layout(w: f32, h: f32) -> (usize, f32) {
    if h <= 0.0 || w <= 0.0 || !w.is_finite() || !h.is_finite() {
        return (0, 0.0);
    }
    // Narrower than one dot: a single dot as wide as the bar.
    if w < h {
        return (1, 0.0);
    }
    let gap = (h * DOT_GAP_SHARE).max(DOT_GAP_MIN_PX);
    let n = (((w + gap) / (h + gap)).floor() as usize).clamp(1, DOTS_MAX);
    (n, if n > 1 { (w - h) / (n - 1) as f32 } else { 0.0 })
}

/// How many of `n` steps are lit at `v`: any value above zero lights the
/// first, only a full bar lights the last, and the ones between share the
/// rest of the range evenly (a lone step lights at any value above zero).
fn lit(n: usize, v: f32) -> usize {
    if n == 0 || v.is_nan() || v <= 0.0 {
        0
    } else if v >= 1.0 {
        n
    } else {
        (1 + (v * (n - 1) as f32).floor() as usize).min(n)
    }
}

/// The rounded pieces of a bar `w` wide whose stroke is `h` thick, at
/// `v` (`0..=1`) in `design`, inside a box `height(design, h)` tall. The
/// wavy design's fill is the [`wave`]; its pieces are the track and dot.
pub fn pieces(design: ProgressDesign, w: f32, h: f32, v: f32) -> impl Iterator<Item = Piece> {
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let w = w.max(0.0);
    let box_h = height(design, h);
    // The wavy bar's track is as thick as its wave.
    let h = if design == ProgressDesign::Wavy { wave_stroke(h) } else { h };
    let (y, r) = ((box_h - h) / 2.0, h / 2.0);
    let fill_end = (v * w).max(if v > 0.0 { h.min(w) } else { 0.0 });
    let g = gap(h);
    let segments = if design == ProgressDesign::Segmented { SEGMENTS } else { 0 };
    let seg_gap = (h * SEGMENT_GAP_SHARE).max(SEGMENT_GAP_MIN_PX);
    let seg_w = ((w - seg_gap * (SEGMENTS as f32 - 1.0)) / SEGMENTS as f32).max(0.0);
    let at = v * w;
    // Dots: lit ones in the fill's gradient (spread across the lit run),
    // the rest in the track's colour.
    let (dots, step) = if design == ProgressDesign::Dots { dot_layout(w, h) } else { (0, 0.0) };
    let on = lit(dots, v);
    // A bar narrower than it is thick draws one dot as wide as the bar.
    let (dot, dot_y) = (h.min(w), y + (h - h.min(w)) / 2.0);
    let dots = (0..dots).map(move |i| {
        let kind = if i < on { PieceKind::Fill { t0: i as f32 / on as f32, t1: (i + 1) as f32 / on as f32 } } else { PieceKind::Rest };
        Piece { kind, x: i as f32 * step, y: dot_y, w: dot, h: dot, start_r: dot / 2.0, end_r: dot / 2.0 }
    });
    // Rail: a hairline from under the fill's round end to the end, the fill
    // over it at full thickness.
    let rail_h = rail(h);
    let rail_start = if v > 0.0 { (fill_end - r).max(0.0) } else { 0.0 };
    let rail_w = w - rail_start;
    let rails = (design == ProgressDesign::Rail && rail_w > 0.0).then_some(Piece { kind: PieceKind::Rest, x: rail_start, y: y + (h - rail_h) / 2.0, w: rail_w, h: rail_h, start_r: (rail_h / 2.0).min(rail_w / 2.0), end_r: (rail_h / 2.0).min(rail_w / 2.0) });
    // Material and Wavy: fill (not for Wavy), track past the gap, stop dot.
    let linear = matches!(design, ProgressDesign::Material | ProgressDesign::Wavy);
    let track_start = if v > 0.0 { fill_end + g } else { 0.0 };
    let (track_w, fill_w) = (w - track_start, fill_end.min(w));
    let track = (linear && track_start < w - r).then_some(Piece { kind: PieceKind::Rest, x: track_start, y, w: track_w, h, start_r: r.min(track_w / 2.0), end_r: r.min(track_w / 2.0) });
    let fill = (matches!(design, ProgressDesign::Material | ProgressDesign::Rail) && v > 0.0).then_some(Piece { kind: PieceKind::Fill { t0: 0.0, t1: 1.0 }, x: 0.0, y, w: fill_w, h, start_r: r.min(fill_w / 2.0), end_r: r.min(fill_w / 2.0) });
    let stop = (linear && v < STOP_HIDE && track.is_some_and(|t| t.w >= 2.0 * h)).then_some(Piece { kind: PieceKind::Knob, x: w - h, y, w: h, h, start_r: r, end_r: r });
    let steps = (0..segments).flat_map(move |i| {
        let x = i as f32 * (seg_w + seg_gap);
        let end = x + seg_w;
        let filled = at.clamp(x, end);
        let sr = r.min(seg_w / 2.0);
        let rest = (filled < end).then_some(Piece { kind: PieceKind::Rest, x, y, w: seg_w, h, start_r: sr, end_r: sr });
        let fill = (filled > x).then(|| {
            let fw = filled - x;
            Piece { kind: PieceKind::Fill { t0: x / at.max(f32::EPSILON), t1: filled / at.max(f32::EPSILON) }, x, y, w: fw, h, start_r: sr.min(fw / 2.0), end_r: sr.min(fw / 2.0) }
        });
        rest.into_iter().chain(fill)
    });
    rails.into_iter().chain(track).chain(fill).chain(stop).chain(steps).chain(dots)
}

/// The wavy design's fill: centres of the SDF dots that draw it, and their
/// diameter, for a bar `w` wide with a stroke `h` thick at `v`. The wave
/// swings inside the bar's box and flattens near empty and full.
pub fn wave(w: f32, h: f32, v: f32) -> (impl Iterator<Item = (f32, f32)>, f32) {
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let stroke = wave_stroke(h);
    let box_h = h;
    let amp_max = ((box_h - stroke) / 2.0).max(0.0);
    let ease = |x: f32| x.clamp(0.0, 1.0);
    let amp = amp_max * ease((v - WAVE_FLAT.0) / WAVE_EASE).min(ease((WAVE_FLAT.1 - v) / WAVE_EASE));
    let (x0, x1) = (stroke / 2.0, (v * w).max(if v > 0.0 { stroke } else { 0.0 }).min(w) - stroke / 2.0);
    let n = if v > 0.0 && x1 >= x0 { ((x1 - x0) / WAVE_STEP_PX) as usize + 1 } else { 0 };
    let k = std::f32::consts::TAU / (box_h * WAVE_LENGTH_SHARE).max(WAVE_LENGTH_MIN_PX);
    let cy = box_h / 2.0;
    ((0..n).map(move |i| {
        let x = (x0 + i as f32 * WAVE_STEP_PX).min(x1);
        (x, cy + amp * (k * x).sin())
    }), stroke)
}

/// A bar `h` thick in a non-classic `design` at `value`, its fill running
/// `from → to` over the `track` colour, as wide as its parent.
pub fn bar(value: f32, h: f32, from: Color, to: Color, track: Color, design: ProgressDesign) -> Div {
    let rtl = crate::bidi::rtl();
    let angle = if rtl { ANGLE_START_TO_END_DEG + HALF_TURN_DEG } else { ANGLE_START_TO_END_DEG };
    let track = if design == ProgressDesign::Rail { rail_ink(track) } else { track };
    div().w_full().h(px(height(design, h))).child(
        canvas(|_, _, _| {}, move |bounds: Bounds<Pixels>, _, window, _| {
            let w = f32::from(bounds.size.width);
            for piece in pieces(design, w, h, value) {
                let (b, corners) = (piece.bounds(bounds.origin, w, rtl), piece.corners(rtl));
                let background: gpui::Background = match piece.kind {
                    PieceKind::Rest => track.hsla().into(),
                    PieceKind::Knob | PieceKind::Grip => to.hsla().into(),
                    PieceKind::Fill { t0, t1 } if from != to => oklab_gradient(angle, from.mix(to, t0), from.mix(to, t1)),
                    PieceKind::Fill { .. } => from.hsla().into(),
                };
                window.paint_quad(gpui::fill(b, background).corner_radii(corners));
            }
            if design == ProgressDesign::Wavy {
                let (dots, d) = wave(w, h, value);
                let r = d / 2.0;
                let span = (value.clamp(0.0, 1.0) * w).max(1.0);
                for (x, y) in dots {
                    let color = from.mix(to, (x / span).clamp(0.0, 1.0));
                    let x = if rtl { w - x } else { x };
                    let dot = Bounds::new(point(bounds.origin.x + px(x - r), bounds.origin.y + px(y - r)), gpui::size(px(d), px(d)));
                    window.paint_subpixel_quad(gpui::fill(dot, color.hsla()).corner_radii(px(r)));
                }
            }
        })
        .size_full(),
    )
}

// ── Rings ────────────────────────────────────────────────────────────────

/// What a ring arc draws.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArcKind {
    /// The track past the value.
    Track,
    /// The fill up to the value.
    Fill,
    /// The fill drawn as a wave (the Wavy design).
    Wave,
    /// A hairline track all the way round (the Rail design).
    Hairline,
}

/// One arc of a progress ring: where it starts and how far it sweeps,
/// radians clockwise from 3 o'clock (the fill starts at 12 o'clock).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Arc {
    pub kind: ArcKind,
    pub from: f32,
    pub sweep: f32,
}

/// Steps of the segmented ring.
pub const RING_SEGMENTS: usize = 12;
/// The space between the round ends of the fill and the track, as a share of
/// the stroke (Material's track-active space), and the gap between segments,
/// radians.
const RING_GAP: f32 = 1.0;
const RING_SEGMENT_GAP_RAD: f32 = 0.14;
/// Dots around a ring (the Dots design).
pub const RING_DOTS: usize = 16;
/// The wavy ring, as shares of its stroke: the length of a wave and how far
/// it swings either way (Material's 15 and 1.6 for a stroke of 4).
const RING_WAVE_LENGTH: f32 = 3.75;
const RING_WAVE_SWING: f32 = 0.4;
/// A ring with a smaller mid radius than this, as on the bar, stays plain:
/// a wave there is a squiggle.
const RING_WAVE_FROM_PX: f32 = 12.0;
/// The fewest and the most waves around a full turn.
const RING_WAVES: (f32, f32) = (6.0, 12.0);

/// One mark of a progress ring, in painting order.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RingMark {
    /// An arc, drawn as its [`ArcKind`] says.
    Arc(Arc),
    /// One of the Dots design's dots: its angle (radians clockwise from
    /// 3 o'clock) and whether it is lit.
    Dot { angle: f32, lit: bool },
}

/// Everything a ring in `design` at `v` (`0..=1`) paints, in order: the
/// arcs of the arc designs, the dots of the Dots design. Every ring
/// painter draws exactly these ([`crate::icons::paint_ring`]), so no
/// caller can leave a design blank or draw one design's marks as another's.
/// `stroke` is the line's share of the ring's radius. At most
/// [`RING_SEGMENTS`] + 1 arcs or [`RING_DOTS`] dots, nothing allocated.
pub fn ring_marks(design: ProgressDesign, v: f32, stroke: f32) -> impl Iterator<Item = RingMark> {
    let dots = (design == ProgressDesign::Dots).then(|| ring_dots(v)).into_iter().flatten();
    ring_arcs(design, v, stroke).map(RingMark::Arc).chain(dots.map(|(angle, lit)| RingMark::Dot { angle, lit }))
}

/// The arcs of a ring at `v` (`0..=1`) in `design`: at most
/// [`RING_SEGMENTS`] + 1 of them, nothing allocated. The Dots design draws
/// no arcs, only its [`ring_dots`]. Painters take [`ring_marks`].
fn ring_arcs(design: ProgressDesign, v: f32, stroke: f32) -> impl Iterator<Item = Arc> {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let start = -FRAC_PI_2;
    let filled = TAU * v;
    let gapped = round_ends(design);
    // The round ends reach half a stroke past the arc on either side.
    let gap = stroke * (1.0 + RING_GAP);
    let fill_kind = if design == ProgressDesign::Wavy { ArcKind::Wave } else { ArcKind::Fill };
    // Classic: the whole track, the fill over it.
    let classic = (design == ProgressDesign::Classic).then_some(Arc { kind: ArcKind::Track, from: 0.0, sweep: TAU });
    let fill = (!matches!(design, ProgressDesign::Segmented | ProgressDesign::Dots) && v > 0.005).then_some(Arc { kind: fill_kind, from: start, sweep: filled });
    // Rail: a hairline all the way round, the fill over it.
    let hairline = (design == ProgressDesign::Rail).then_some(Arc { kind: ArcKind::Hairline, from: 0.0, sweep: TAU });
    // Material and Wavy: the track from past the fill to short of its start.
    let track = gapped.then(|| {
        let (from, sweep) = if v > 0.005 { (start + filled + gap, TAU - filled - 2.0 * gap) } else { (start, TAU) };
        Arc { kind: ArcKind::Track, from, sweep }
    }).filter(|a| a.sweep > 0.0);
    let segments = if design == ProgressDesign::Segmented { RING_SEGMENTS } else { 0 };
    let each = TAU / RING_SEGMENTS as f32;
    let steps = (0..segments).flat_map(move |i| {
        let from = start + i as f32 * each + RING_SEGMENT_GAP_RAD / 2.0;
        let sweep = each - RING_SEGMENT_GAP_RAD;
        let lit = (filled - i as f32 * each - RING_SEGMENT_GAP_RAD / 2.0).clamp(0.0, sweep);
        let track = (lit < sweep).then_some(Arc { kind: ArcKind::Track, from: from + lit, sweep: sweep - lit });
        let fill = (lit > 0.0).then_some(Arc { kind: ArcKind::Fill, from, sweep: lit });
        track.into_iter().chain(fill)
    });
    classic.into_iter().chain(hairline).chain(track).chain(fill).chain(steps)
}

/// The Dots ring's [`RING_DOTS`] dots at `v`: each one's angle (radians
/// clockwise from 3 o'clock, the first at 12 o'clock) and whether it is
/// lit. Painters take [`ring_marks`].
fn ring_dots(v: f32) -> impl Iterator<Item = (f32, bool)> {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let on = lit(RING_DOTS, v);
    (0..RING_DOTS).map(move |i| (-FRAC_PI_2 + TAU * i as f32 / RING_DOTS as f32, i < on))
}

/// Whether the arcs of a ring in `design` end round, a gap apart.
pub fn round_ends(design: ProgressDesign) -> bool {
    matches!(design, ProgressDesign::Material | ProgressDesign::Wavy)
}

/// How far a ring of mid radius `r` swings either side of its middle.
pub fn ring_swing(design: ProgressDesign, r: f32, stroke: f32) -> f32 {
    if design == ProgressDesign::Wavy && r >= RING_WAVE_FROM_PX { stroke * RING_WAVE_SWING } else { 0.0 }
}

/// Whole waves around a wavy ring of mid radius `r`, so it closes smoothly.
pub fn ring_waves(r: f32, stroke: f32) -> f32 {
    (std::f32::consts::TAU * r / (stroke * RING_WAVE_LENGTH).max(f32::EPSILON)).round().clamp(RING_WAVES.0, RING_WAVES.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_arcs_stay_in_one_turn_and_fill_to_the_value() {
        use std::f32::consts::TAU;
        for design in ProgressDesign::ALL {
            for i in 0..=20 {
                let v = i as f32 / 20.0;
                let arcs: Vec<Arc> = ring_arcs(design, v, 0.1).collect();
                assert!(arcs.len() <= RING_SEGMENTS + 1, "{design:?}");
                let fill: f32 = arcs.iter().filter(|a| !matches!(a.kind, ArcKind::Track | ArcKind::Hairline)).map(|a| a.sweep).sum();
                for a in &arcs {
                    assert!(a.sweep > 0.0 && a.sweep <= TAU + 1e-4, "{design:?} {v}: {a:?}");
                }
                match design {
                    ProgressDesign::Segmented => assert!(fill <= TAU * v + 1e-3),
                    ProgressDesign::Dots => assert!(arcs.is_empty(), "dots draw no arcs"),
                    _ if v > 0.005 => assert!((fill - TAU * v).abs() < 1e-3, "{design:?} {v}: fill {fill}"),
                    _ => assert_eq!(fill, 0.0),
                }
                if !matches!(design, ProgressDesign::Classic | ProgressDesign::Rail) {
                    // Nothing overlaps: the arcs fit in one turn (the
                    // classic and rail fills lie over their whole track).
                    let total: f32 = arcs.iter().map(|a| a.sweep).sum();
                    assert!(total <= TAU + 1e-3, "{design:?} {v}: {total}");
                }
            }
        }
        // Dots: sixteen, the first at 12 o'clock, lit in order.
        for i in 0..=20 {
            let v = i as f32 / 20.0;
            let dots: Vec<(f32, bool)> = ring_dots(v).collect();
            assert_eq!(dots.len(), RING_DOTS);
            assert!((dots[0].0 + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
            let on = dots.iter().filter(|d| d.1).count();
            assert_eq!(on, lit(RING_DOTS, v));
            assert!(dots.iter().take(on).all(|d| d.1), "lit from the start");
        }
        assert_eq!(ring_dots(0.0).filter(|d| d.1).count(), 0);
        assert_eq!(ring_dots(0.01).filter(|d| d.1).count(), 1, "anything lights the first dot");
        assert_eq!(ring_dots(1.0).filter(|d| d.1).count(), RING_DOTS);
    }

    /// From the smallest ring on the bar to a panel's: round ends never
    /// touch, and the wave has neither corners nor a seam.
    #[test]
    fn rings_keep_their_gap_and_their_waves_at_any_size() {
        use std::f32::consts::TAU;
        for (r, stroke) in [(7.0, 2.0), (8.0, 2.5), (22.0, 4.0), (52.0, 3.0), (80.0, 10.0)] {
            for design in [ProgressDesign::Material, ProgressDesign::Wavy] {
                let arcs: Vec<Arc> = ring_arcs(design, 0.4, stroke / r).collect();
                let (track, fill) = (arcs[0], arcs[1]);
                assert_eq!(track.kind, ArcKind::Track);
                let between = (track.from - fill.from - fill.sweep) * r - stroke;
                assert!((between - stroke * RING_GAP).abs() < 1e-3, "{design:?} {r}: {between}");
            }
            let waves = ring_waves(r, stroke);
            assert_eq!(waves.fract(), 0.0);
            assert!((RING_WAVES.0..=RING_WAVES.1).contains(&waves));
            // A wave is always longer than the line is thick.
            assert!(TAU * r / waves > stroke * 2.0, "{r}: {waves}");
        }
        assert_eq!(ring_swing(ProgressDesign::Material, 20.0, 4.0), 0.0);
        assert_eq!(ring_swing(ProgressDesign::Wavy, 20.0, 4.0), 1.6);
        assert_eq!(ring_swing(ProgressDesign::Wavy, 6.0, 2.0), 0.0);
    }

    /// Only a full value lights the last step; any value above zero lights
    /// the first.
    #[test]
    fn steps_light_the_first_above_zero_and_the_last_only_when_full() {
        assert_eq!(lit(10, 0.0), 0);
        assert_eq!(lit(10, -0.5), 0);
        assert_eq!(lit(10, f32::NAN), 0);
        assert_eq!(lit(10, 1e-6), 1, "anything lights the first");
        assert_eq!(lit(10, 0.91), 9, "91% leaves the last dark");
        assert_eq!(lit(10, 0.999), 9, "99.9% leaves the last dark");
        assert_eq!(lit(10, 1.0), 10, "full lights them all");
        assert_eq!(lit(RING_DOTS, 0.999), RING_DOTS - 1);
        assert_eq!(lit(RING_DOTS, 1.0), RING_DOTS);
        assert_eq!(lit(1, 0.01), 1, "a lone step lights above zero");
        assert_eq!(lit(0, 1.0), 0);
        // Never fewer lit as the value grows, one step at a time.
        for n in [2, 10, RING_DOTS, DOTS_MAX] {
            let mut last = 0;
            for i in 0..=1000 {
                let on = lit(n, i as f32 / 1000.0);
                assert!(on >= last && on - last <= 1 && on <= n, "{n} at {i}");
                last = on;
            }
            assert_eq!(last, n);
        }
    }

    /// A bar narrower than it is thick still draws: one dot as wide as the
    /// bar, centred in it.
    #[test]
    fn a_bar_narrower_than_a_dot_draws_one_small_dot() {
        for (w, h) in [(2.0, 6.0), (3.5, 8.0), (5.9, 6.0)] {
            assert_eq!(dot_layout(w, h), (1, 0.0));
            for v in [0.0, 0.5, 1.0] {
                let dots: Vec<Piece> = pieces(ProgressDesign::Dots, w, h, v).collect();
                assert_eq!(dots.len(), 1, "{w} {h} {v}");
                let d = dots[0];
                assert!((d.w - w).abs() < 1e-4 && d.h == d.w && d.x >= 0.0 && d.end() <= w + 1e-4, "{d:?}");
                assert!(d.y >= 0.0 && d.y + d.h <= h + 1e-4 && (d.y + d.h / 2.0 - h / 2.0).abs() < 1e-4, "centred: {d:?}");
                assert_eq!(matches!(d.kind, PieceKind::Fill { .. }), v > 0.0, "{v}");
            }
        }
    }

    /// Every design paints something at every value, and only its own
    /// marks: Dots its dots (never blank), Rail a hairline under the fill
    /// (never a full accent ring).
    #[test]
    fn every_ring_design_paints_its_own_marks() {
        use std::f32::consts::TAU;
        for design in ProgressDesign::ALL {
            for v in [0.0, 1e-4, 0.25, 0.5, 0.91, 0.999, 1.0] {
                let marks: Vec<RingMark> = ring_marks(design, v, 0.1).collect();
                assert!(!marks.is_empty(), "{design:?} at {v}: a blank ring");
                let arcs = || marks.iter().filter_map(|m| if let RingMark::Arc(a) = m { Some(*a) } else { None });
                let dots: Vec<bool> = marks.iter().filter_map(|m| if let RingMark::Dot { lit, .. } = m { Some(*lit) } else { None }).collect();
                let fill: f32 = arcs().filter(|a| matches!(a.kind, ArcKind::Fill | ArcKind::Wave)).map(|a| a.sweep).sum();
                if v == 0.0 {
                    assert_eq!(fill, 0.0, "{design:?}: nothing filled at zero");
                }
                match design {
                    ProgressDesign::Dots => {
                        assert_eq!(arcs().count(), 0, "dots draw no arcs");
                        assert_eq!(dots.len(), RING_DOTS);
                        assert_eq!(dots.iter().filter(|l| **l).count(), lit(RING_DOTS, v), "{v}");
                    }
                    ProgressDesign::Rail => {
                        assert!(dots.is_empty());
                        let hair: Vec<Arc> = arcs().filter(|a| a.kind == ArcKind::Hairline).collect();
                        assert_eq!(hair.len(), 1, "one hairline under the fill");
                        assert_eq!(marks[0], RingMark::Arc(hair[0]), "the hairline first, under the fill");
                        assert_eq!(arcs().filter(|a| a.kind == ArcKind::Track).count(), 0, "no full-thickness track");
                        if v > 0.005 {
                            assert!((fill - TAU * v).abs() < 1e-3, "the fill shows the value, {v}: {fill}");
                        }
                    }
                    _ => assert!(dots.is_empty(), "{design:?}: no dots"),
                }
            }
        }
    }

    const WIDTHS: [f32; 4] = [40.0, 96.0, 180.0, 360.0];
    const THICK: [f32; 3] = [4.0, 6.0, 8.0];
    const DESIGNS: [ProgressDesign; 5] = [ProgressDesign::Material, ProgressDesign::Wavy, ProgressDesign::Segmented, ProgressDesign::Dots, ProgressDesign::Rail];

    fn values() -> impl Iterator<Item = f32> {
        (0..=20).map(|i| i as f32 / 20.0)
    }

    #[test]
    fn every_piece_and_wave_dot_stays_inside_the_bar() {
        for design in DESIGNS {
            for w in WIDTHS {
                for h in THICK {
                    let box_h = height(design, h);
                    for v in values() {
                        for p in pieces(design, w, h, v) {
                            assert!(p.x >= -1e-3 && p.end() <= w + 1e-3 && p.w >= 0.0, "{design:?} {w} {h} {v}: {p:?}");
                            assert!(p.y >= 0.0 && p.y + p.h <= box_h + 1e-3);
                            assert!(p.start_r <= p.h / 2.0 + 1e-4 && p.end_r <= p.h / 2.0 + 1e-4 && p.start_r <= p.w / 2.0 + 1e-3);
                            // Mirrored right to left, it covers the same span.
                            let (l, r) = (p.bounds(point(px(0.0), px(0.0)), w, false), p.bounds(point(px(0.0), px(0.0)), w, true));
                            assert!((f32::from(l.origin.x) - (w - f32::from(r.origin.x) - p.w)).abs() < 1e-3);
                        }
                        let (dots, d) = wave(w, h, v);
                        for (x, y) in dots {
                            assert!(x - d / 2.0 >= -1e-3 && x + d / 2.0 <= w + 1e-3, "{w} {h} {v}: x {x}");
                            assert!(y - d / 2.0 >= -1e-3 && y + d / 2.0 <= h + 1e-3, "{w} {h} {v}: y {y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_fill_tracks_the_value_and_material_keeps_its_gap_and_stop() {
        let (w, h) = (200.0, 4.0);
        let fill = |design, v| pieces(design, w, h, v).filter(|p| matches!(p.kind, PieceKind::Fill { .. })).map(|p| p.w).sum::<f32>();
        assert_eq!(fill(ProgressDesign::Material, 0.0), 0.0);
        assert!((fill(ProgressDesign::Material, 0.5) - 100.0).abs() < 1e-3);
        assert!((fill(ProgressDesign::Segmented, 1.0) - (w - 9.0 * (h * SEGMENT_GAP_SHARE).max(SEGMENT_GAP_MIN_PX))).abs() < 1e-2, "every step full");
        let half: Vec<Piece> = pieces(ProgressDesign::Material, w, h, 0.5).collect();
        let track = half.iter().find(|p| p.kind == PieceKind::Rest).unwrap();
        assert!((track.x - (100.0 + gap(h))).abs() < 1e-3, "a gap after the fill");
        assert!(half.iter().any(|p| p.kind == PieceKind::Knob), "a stop dot");
        assert!(!pieces(ProgressDesign::Material, w, h, 1.0).any(|p| p.kind == PieceKind::Knob), "no dot when full");
        // Flat near empty and full, swinging in between.
        let swing = |v| { let (d, _) = wave(w, h, v); d.map(|(_, y)| (y - h / 2.0).abs()).fold(0.0, f32::max) };
        assert!(swing(0.05) < 1e-3 && swing(0.99) < 1e-3 && swing(0.5) > 1.0);
        for design in ProgressDesign::ALL {
            assert_eq!(height(design, h), h, "{design:?}: a classic bar's height");
        }
    }

    /// Dots are round, never overlap, span the bar and light up in order;
    /// the rail is a hairline under a full-thickness fill.
    #[test]
    fn dots_light_in_order_and_the_rail_is_a_hairline() {
        for w in WIDTHS {
            for h in THICK {
                let (n, step) = dot_layout(w, h);
                assert!((1..=DOTS_MAX).contains(&n), "{w} {h}: {n}");
                if n > 1 {
                    assert!(step >= h + DOT_GAP_MIN_PX - 1e-3, "{w} {h}: dots keep a gap");
                    assert!(((n - 1) as f32 * step + h - w).abs() < 1e-3, "{w} {h}: they span the bar");
                }
                for v in values() {
                    let dots: Vec<Piece> = pieces(ProgressDesign::Dots, w, h, v).collect();
                    assert_eq!(dots.len(), n);
                    assert!(dots.iter().all(|d| d.w == h && d.start_r == h / 2.0), "round");
                    let on = dots.iter().filter(|d| matches!(d.kind, PieceKind::Fill { .. })).count();
                    assert_eq!(on, lit(n, v), "{w} {h} {v}");
                    assert!(dots.iter().take(on).all(|d| matches!(d.kind, PieceKind::Fill { .. })), "lit from the start");
                    let rail: Vec<Piece> = pieces(ProgressDesign::Rail, w, h, v).collect();
                    let track = rail.iter().find(|p| p.kind == PieceKind::Rest).unwrap();
                    assert!(track.h < h || h <= RAIL_MIN_PX, "a hairline");
                    assert!((track.y + track.h / 2.0 - h / 2.0).abs() < 1e-4, "centred");
                    assert!((track.x + track.w - w).abs() < 1e-3, "to the end");
                    if v > 0.0 {
                        let fill = rail.iter().find(|p| matches!(p.kind, PieceKind::Fill { .. })).unwrap();
                        assert_eq!(fill.h, h, "the fill at full thickness");
                    }
                }
            }
        }
        assert!(dot_layout(100_000.0, 4.0).0 == DOTS_MAX, "bounded");
        assert_eq!(dot_layout(0.0, 6.0).0, 0, "no bar, no dot");
        assert_eq!(dot_layout(8.0, 0.0).0, 0, "no thickness, no dot");
        // The hairline is deeper than a full track, never past opaque.
        let track = Color::oklch(0.5, 0.0, 0.0).with_alpha(0.08);
        assert!(rail_ink(track).alpha() > track.alpha() && rail_ink(track.with_alpha(0.9)).alpha() <= 1.0);
    }
}
