//! The dock in Material 3: a floating toolbar whose apps sit on tonal seats.
//! A running app's seat is a step above the toolbar, the focused one's the
//! secondary container; the launcher, Applications and the Trash are tonal
//! buttons in their own shapes.

// AI agents: follow the rules for plugin code in docs/performance.md.

use gpui::{AnyElement, Div, IntoElement as _, Styled as _, div, px};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

use crate::components::badges;
use crate::components::shapes::Shape;
use crate::icons::any_icon;
use crate::m3::{self, Tone};

/// The toolbar's corner.
pub(super) const CORNER: f32 = m3::CORNER_XL;
/// A button's glyph, as a share of its shape.
const GLYPH: f32 = 0.56;
/// The mark under the focused app: its length and height.
pub(super) const ACTIVE_MARK: (f32, f32) = (16.0, 4.0);
/// How far a seat reaches round its icon: as far as its neighbours and the
/// toolbar's edge leave room.
const SEAT_PAD: (f32, f32) = (2.0, 5.0);
/// Between two seats, and a seat and the toolbar's edge.
const SEAT_GAP: f32 = 2.0;

/// How far seats reach round their icons in a dock with this `padding` and
/// `spacing`.
pub(super) fn seat_pad(padding: f32, spacing: f32) -> f32 {
    ((spacing - SEAT_GAP) / 2.0).min(padding - SEAT_GAP).clamp(SEAT_PAD.0, SEAT_PAD.1)
}

/// The seat of a running app, `side` its icon's corner radius.
pub(super) fn seat(rect: (f32, f32, f32, f32), icon_radius: f32, pad: f32, focused: bool, alpha: f32, p: &MandaraPalette) -> Div {
    let tone = if focused { Tone::secondary_container(p) } else { Tone::surface_highest(p) };
    div()
        .absolute()
        .left(px(rect.0))
        .top(px(rect.1))
        .w(px(rect.2))
        .h(px(rect.3))
        .rounded(px(icon_radius + pad))
        .bg(tone.bg.with_alpha(tone.bg.alpha() * alpha).hsla())
}

fn button(shape: Shape, side: f32, tone: Tone, glyph: &str) -> AnyElement {
    badges::plate(shape, side, tone.bg, any_icon(glyph, (side * GLYPH).round(), tone.fg)).into_any_element()
}

/// The launcher button.
pub(super) fn launcher(glyph: &str, side: f32, p: &MandaraPalette) -> AnyElement {
    button(Shape::Cookie, side, Tone::primary_container(p), glyph)
}

/// The Applications button.
pub(super) fn applications(side: f32, p: &MandaraPalette) -> AnyElement {
    button(Shape::Squircle, side, Tone::secondary_container(p), "grid")
}

/// The Trash: in the tertiary container while it holds something.
pub(super) fn trash(full: bool, side: f32, p: &MandaraPalette) -> AnyElement {
    button(Shape::Circle, side, if full { Tone::tertiary_container(p) } else { Tone { fg: p.on_surface_variant, ..Tone::surface_highest(p) } }, "trash")
}

/// A plain tooltip.
pub(super) fn tooltip(el: Div, p: &MandaraPalette) -> Div {
    let roles = m3::Roles::of(p);
    m3::set(el, m3::BODY_SMALL).rounded(m3::corner(m3::CORNER_S)).bg(roles.inverse_surface.hsla()).text_color(roles.inverse_on_surface.hsla())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seats_never_touch_each_other_or_the_edge() {
        for (padding, spacing) in [(4.0, 2.0), (8.0, 8.0), (10.0, 12.0), (20.0, 30.0)] {
            let pad = seat_pad(padding, spacing);
            assert!((SEAT_PAD.0..=SEAT_PAD.1).contains(&pad));
            if pad > SEAT_PAD.0 {
                assert!(pad * 2.0 + SEAT_GAP <= spacing && pad + SEAT_GAP <= padding);
            }
        }
    }
}
