//! The filled on-screen display (`osd.design = "filled"`): the card itself
//! is the level. A tonal fill grows across it from the reading start (up
//! from the foot of an upright one) under the icon's badge and a large
//! number. Its edge is a wave where the progress design is one
//! (`style.progress_design`); the wave stands still and flattens where the
//! card is nearly empty or full.
//!
//! Everything on the card is in the surface's own ink, which reads on both
//! the card and its tonal fill.

use gpui::{Bounds, ContentMask, Div, FontWeight, IntoElement, ParentElement as _, Pixels, SharedString, Styled, canvas, div, point, prelude::FluentBuilder as _, px, size};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

use super::{BOOST_THRESHOLD, Body, Look, OsdEvent, OsdKind, PERCENT, pill_fill};
use crate::bidi::Bidi as _;
use crate::components::{ProgressDesign, badges, shapes::Shape};
use crate::fonts::tabular_nums;
use crate::icons::icon;
use crate::kit::text;
use crate::plugins::panel_fx::{elevation, surface_edge};
use crate::style::ClipRounded as _;

/// The card, lying and upright.
pub(super) const CARD: (f32, f32) = (300.0, 64.0);
pub(super) const UPRIGHT: (f32, f32) = (72.0, 220.0);
const RADIUS_PX: f32 = 24.0;
/// The badge, its room to the card's side, and the words after it.
const BADGE_PX: f32 = 44.0;
const PAD_PX: f32 = 10.0;
const PAD_END_PX: f32 = 20.0;
const GAP_PX: f32 = 12.0;
const LINE_GAP_PX: f32 = 1.0;
/// The number, a word in its place, and the number on an upright card.
const NUMBER_PX: f32 = 26.0;
const WORD_PX: f32 = 16.0;
const UPRIGHT_NUMBER_PX: f32 = 24.0;
const UPRIGHT_TOP_PX: f32 = 16.0;
/// A silent level's fill: this much of the quiet ink in the card (dark /
/// light; light themes have less room before their text pales).
const MUTED_MIX: (f32, f32) = (0.16, 0.1);
/// The wave along the edge: how far it swings, about how long one wave is,
/// the step it is drawn in, and the levels it is flat below and above.
const WAVE_PX: f32 = 3.0;
const WAVE_LENGTH_PX: f32 = 32.0;
const WAVE_STEP_PX: f32 = 1.0;
/// How round each step is: enough to smooth the steps, too little to fill
/// the wave's hollows.
const WAVE_ROUND_PX: f32 = 1.25;
const WAVE_FLAT: (f32, f32) = (0.04, 0.96);
const WAVE_EASE: f32 = 0.06;

/// The card's fill, and its badge's plate and glyph.
struct Inks {
    fill: Color,
    plate: Color,
    glyph: Color,
}

fn inks(event: &OsdEvent, level: f32, card: Color, palette: &MandaraPalette) -> Inks {
    let low_battery = event.kind == OsdKind::Battery && event.muted;
    if event.muted && !low_battery {
        return Inks { fill: card.mix(palette.on_surface_variant, if palette.is_dark { MUTED_MIX.0 } else { MUTED_MIX.1 }), plate: palette.on_surface_variant, glyph: palette.surface_container };
    }
    if level > BOOST_THRESHOLD || low_battery {
        let (fill, ink) = badges::container(palette.warning_amber, palette.is_dark);
        return Inks { fill, plate: ink, glyph: fill };
    }
    Inks { fill: badges::container(palette.primary, palette.is_dark).0, plate: palette.primary, glyph: palette.on_primary }
}

/// How full the card is for `event`: its level, or all of it while a switch
/// is on.
pub(super) fn level(event: &OsdEvent) -> f32 {
    match event.body() {
        Body::Level => event.level.unwrap_or(0.0),
        Body::Toggle => f32::from(u8::from(!event.muted)),
        Body::Label => 0.0,
    }
}

/// How far the fill's edge is pushed out `at` px along a side `across` px
/// long, at level `v`.
fn swing(at: f32, across: f32, v: f32, s: f32) -> f32 {
    let calm = ((v - WAVE_FLAT.0) / WAVE_EASE).min((WAVE_FLAT.1 - v) / WAVE_EASE).clamp(0.0, 1.0);
    // Whole waves only, so both ends of the edge look the same.
    let waves = (across / (WAVE_LENGTH_PX * s)).round().max(1.0);
    (at / across.max(1.0) * waves * std::f32::consts::TAU).cos() * WAVE_PX * s * calm
}

/// The fill, painted into the (clipped) card.
fn fill(v: f32, color: Color, upright: bool, s: f32) -> impl IntoElement {
    let wavy = crate::style::progress_design() == ProgressDesign::Wavy;
    let rtl = crate::bidi::rtl();
    let v = v.clamp(0.0, 1.0);
    canvas(
        |_, _, _| (),
        move |b: Bounds<Pixels>, (), window, _| {
            if v <= 0.0 {
                return;
            }
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let (along, across) = if upright { (h, w) } else { (w, h) };
            // `from..to` of the way along, `at..at + thick` across it.
            let strip = |from: f32, to: f32, at: f32, thick: f32| {
                let (x, y, w, h) = match (upright, rtl) {
                    (true, _) => (at, h - to, thick, to - from),
                    (false, true) => (w - to, at, to - from, thick),
                    (false, false) => (from, at, to - from, thick),
                };
                Bounds::new(point(b.origin.x + px(x), b.origin.y + px(y)), size(px(w), px(h)))
            };
            let end = v * along;
            if !wavy || v >= WAVE_FLAT.1 {
                window.paint_quad(gpui::fill(strip(0.0, end, 0.0, across), color.hsla()));
                return;
            }
            // Flat up to the wave's inmost reach, then one rounded strip a
            // step: together they draw a smooth edge.
            let (reach, round) = (WAVE_PX * s, WAVE_ROUND_PX);
            let base = (end - reach - round).max(0.0);
            window.paint_quad(gpui::fill(strip(0.0, base + round, 0.0, across), color.hsla()));
            let steps = (across / WAVE_STEP_PX).ceil() as usize;
            // The outer steps stop at the card's sides.
            window.with_content_mask(Some(ContentMask { bounds: b, ..ContentMask::default() }), |window| {
                for i in 0..=steps {
                    let at = (i as f32 * WAVE_STEP_PX).min(across);
                    let to = end + swing(at, across, v, s);
                    if to > base {
                        window.paint_quad(gpui::fill(strip(base, to, at - round, round * 2.0), color.hsla()).corner_radii(px(round)));
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn badge(event: &OsdEvent, inks: &Inks, s: f32) -> Div {
    let (name, side) = (event.icon(), BADGE_PX * s);
    let shape = badges::shape(crate::style::badge_shape(), name).unwrap_or(Shape::Circle);
    badges::plate(shape, side, inks.plate, icon(name, side * badges::GLYPH_SHARE, inks.glyph))
}

/// The number, or a word such as "Muted" in its place.
fn readout(value: String, number_px: f32, s: f32) -> Div {
    let word = !value.chars().any(|c| c.is_ascii_digit());
    let size = if word { WORD_PX } else { crate::style::display_px(number_px) };
    div().flex_none().text_size(px(size * s)).font_weight(crate::style::display_weight(FontWeight::BOLD)).font_features(tabular_nums()).child(SharedString::from(value))
}

pub(super) fn card(event: &OsdEvent, value: f32, presence: f32, palette: &MandaraPalette, look: Look, upright: bool) -> Div {
    let s = look.scale;
    let sz = |v: f32| px(v * s);
    let (top, _) = pill_fill(palette, look.opacity);
    let inks = inks(event, value, palette.surface_container, palette);
    let (w, h) = if upright { UPRIGHT } else { CARD };
    let radius = crate::style::radius(RADIUS_PX).min(w.min(h) / 2.0) * s;
    let el = div()
        .relative()
        .w(sz(w))
        .h(sz(h))
        .rounded(px(radius))
        .bg(top.hsla())
        .border(px(crate::plugins::panel_fx::edge_px()))
        .border_color(surface_edge(palette, look.rim).hsla())
        .shadow(elevation(palette, presence.clamp(0.0, 1.0)))
        .clip_rounded()
        .text_start()
        .child(fill(value, inks.fill, upright, s));
    let body = if upright {
        div()
            .size_full()
            .pt(sz(UPRIGHT_TOP_PX))
            .pb(sz((w - BADGE_PX) / 2.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(div().when(look.show_value, |el| el.child(readout(((value * PERCENT).round() as i32).to_string(), UPRIGHT_NUMBER_PX, s))))
            .child(badge(event, &inks, s))
    } else {
        let (small, large) = match event.body() {
            Body::Level => (None, event.title()),
            Body::Toggle => ((!event.label.is_empty()).then(|| event.label.clone()), event.title()),
            Body::Label => event.lines(),
        };
        // A toggle's detail stands under its title, a label's title over it.
        let detail = small.map(|line| div().text_size(sz(text::LABEL)).text_color(palette.on_surface_variant.hsla()).truncate().child(line));
        let main = div().text_size(sz(text::TITLE)).font_weight(FontWeight::SEMIBOLD).truncate().child(large);
        let lines = div().flex_1().min_w(px(0.0)).flex().flex_col().gap(sz(LINE_GAP_PX));
        let lines = if event.body() == Body::Toggle { lines.child(main).children(detail) } else { lines.children(detail).child(main) };
        let value = event.value();
        div()
            .size_full()
            .pad_start(sz(PAD_PX))
            .pad_end(sz(PAD_END_PX))
            .row()
            .items_center()
            .gap(sz(GAP_PX))
            .child(badge(event, &inks, s))
            .child(lines)
            .when(!value.is_empty() && (look.show_value || event.body() == Body::Toggle), |el| el.child(readout(value, NUMBER_PX, s)))
    };
    el.child(div().relative().size_full().child(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osd::OsdPayload;

    /// The card fills with a level, all the way for a switch that is on, and
    /// stays plain for a text.
    #[test]
    fn what_fills_the_card() {
        assert_eq!(level(&OsdEvent::brightness(0.4)), 0.4);
        assert_eq!(level(&OsdEvent::caps(true)), 1.0);
        assert_eq!(level(&OsdEvent::caps(false)), 0.0);
        assert_eq!(level(&OsdEvent::layout("English")), 0.0);
    }

    /// The edge swings within its reach, in whole waves, and is flat where
    /// the card is nearly empty or full.
    #[test]
    fn the_edge_is_a_calm_wave() {
        for across in [CARD.1, UPRIGHT.0] {
            let at = |y: f32, v: f32| swing(y, across, v, 1.0);
            assert!((at(0.0, 0.5) - at(across, 0.5)).abs() < 1e-3);
            assert!((0..=across as usize).all(|y| at(y as f32, 0.5).abs() <= WAVE_PX));
            assert!((0..=across as usize).any(|y| at(y as f32, 0.5) < -WAVE_PX * 0.9));
            assert!((0..=across as usize).all(|y| at(y as f32, 0.02) == 0.0 && at(y as f32, 0.98) == 0.0));
        }
    }

    /// Words, number and badge read on the card and on every fill of it.
    #[test]
    fn everything_on_the_card_is_readable() {
        for def in mandara_theme::catalog::all() {
            for dark in [true, false] {
                let p = def.palette(dark);
                for event in [OsdEvent::brightness(0.5), OsdEvent::new(OsdKind::Volume, OsdPayload { level: Some(1.3), ..Default::default() }), OsdEvent::new(OsdKind::Volume, OsdPayload { level: Some(0.5), off: true, ..Default::default() })] {
                    let inks = inks(&event, event.level.unwrap_or_default(), p.surface_container, &p);
                    for ground in [inks.fill, p.surface_container] {
                        let ratio = p.on_surface.contrast_ratio(ground);
                        assert!(ratio >= 4.5, "{} dark {dark}: {ratio:.2} on {ground:?}", p.name);
                    }
                    let ratio = inks.glyph.contrast_ratio(inks.plate);
                    assert!(ratio >= 3.0, "{} dark {dark}: glyph {ratio:.2}", p.name);
                }
            }
        }
    }
}
