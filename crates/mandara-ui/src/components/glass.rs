//! Liquid glass on the shell's controls (`style.glass`): what each of them
//! takes from [`mandara_glass`] while its group is switched on. Off, none of
//! this adds an element to anything.

use gpui::{Corners, ElementId, Hsla, ParentElement, Pixels, px};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

pub use mandara_glass::{Chosen, Over, Sheet, Thumb, Under, selection, sheet, thumb, underline};

/// Key of a choice's moving mark, beside its options' own ids.
const MARK: usize = usize::MAX;
/// The mark at rest over its track: how much of the accent is in it.
const MARK_ALPHA: (f32, f32) = (0.3, 0.2);

/// How solid a button's own fill is on glass.
const FILL_ALPHA: f32 = 0.84;

/// Lights the rim of a control that keeps its own fill.
pub trait Lit: ParentElement + Sized {
    /// Call it before the control's label is added: the glass lies under it.
    fn lit(self, corners: impl Into<Corners<Pixels>>) -> Self {
        if crate::style::glass_controls() { self.child(rim(corners)) } else { self }
    }
}

impl<E: ParentElement> Lit for E {}

/// Lights a button styled by its caller, in the corners it has: only one
/// with a fill of its own. What shows a label alone has no edge to light. On
/// glass a solid fill lets some of it through.
pub fn lit_as_styled<E: ParentElement + gpui::Styled>(mut el: E, h: f32) -> E {
    if !crate::style::glass_controls() || el.style().background.is_none() {
        return el;
    }
    if (crate::style::glass_panels() || crate::style::glass_bars())
        && let Some(gpui::Fill::Color(fill)) = el.style().background
        && let Some(solid) = fill.as_solid()
        && solid.a > FILL_ALPHA
    {
        el.style().background = Some(gpui::Fill::Color(solid.opacity(FILL_ALPHA / solid.a).into()));
    }
    let corners = &el.style().corner_radii;
    let corner = |r: Option<gpui::AbsoluteLength>| match r {
        Some(gpui::AbsoluteLength::Pixels(r)) => r.min(px(h / 2.0)),
        Some(gpui::AbsoluteLength::Rems(_)) => px(h / 2.0),
        None => px(0.0),
    };
    let corners = Corners { top_left: corner(corners.top_left), top_right: corner(corners.top_right), bottom_right: corner(corners.bottom_right), bottom_left: corner(corners.bottom_left) };
    el.child(rim(corners))
}

/// The lit rim alone: no colour of its own.
pub fn rim(corners: impl Into<Corners<Pixels>>) -> Sheet {
    sheet().corners(corners).tint(gpui::transparent_black())
}

/// The id of the mark of the choice `id`.
pub fn mark_id(id: &'static str) -> ElementId {
    (id, MARK).into()
}

/// A mark that lies on glass is a veil of light with a little of the accent
/// in it: (dark, light) alpha and share of accent. (The accent alone dulls light glass to gray.)
const VEIL_ALPHA: (f32, f32) = (0.16, 0.46);
const VEIL_ACCENT: (f32, f32) = (0.3, 0.06);

/// The colour of a mark at rest.
pub fn mark_fill(palette: &MandaraPalette) -> Hsla {
    if crate::glass::lies_on_glass(palette) {
        let pick = |(dark, light): (f32, f32)| if palette.is_dark { dark } else { light };
        let light = if palette.is_dark { palette.on_surface } else { Color::hex("#ffffff") };
        return light.mix(palette.primary, pick(VEIL_ACCENT)).with_alpha(pick(VEIL_ALPHA)).hsla();
    }
    palette.primary.with_alpha(if palette.is_dark { MARK_ALPHA.0 } else { MARK_ALPHA.1 }).hsla()
}

/// The mark of the choice `id`, whose chosen option holds a [`Chosen`], if
/// controls are glass. `radius`: its corners (round ends without).
pub fn mark(id: impl FnOnce() -> ElementId, radius: Option<f32>, fill: impl FnOnce() -> Hsla) -> Option<(Under, Over)> {
    if !crate::style::glass_controls() {
        return None;
    }
    let (under, over) = selection(id(), fill());
    Some(match radius {
        Some(r) => (under.radius(px(r)), over.radius(px(r))),
        None => (under, over),
    })
}

/// A light knob in both themes: the lighter of the surface and its ink.
pub fn knob_ink(palette: &MandaraPalette) -> Color {
    if palette.surface_base.lightness() < palette.on_surface.lightness() { palette.on_surface } else { palette.surface_base }
}
