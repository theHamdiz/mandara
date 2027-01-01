//! Small shared pieces for the utility plugins (world clock, net speed,
//! authenticator, color picker, soundscapes): segmented controls, search
//! boxes, transient toasts, monogram avatars and a time-limited flash
//! state, all in the panel_fx visual vocabulary.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Entity, FontWeight, SharedString, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use mandara_core::ToGpui;
use mandara_theme::{Color, MandaraPalette};

use super::panel_fx::{ANGLE_DIAGONAL_DEG, EXPIRY_MARGIN, SMALL_ICON_PX, WASH_SOFT, glow, readable, redraw_in, wash};
use crate::icons::icon;
use crate::kit::{icon_button, text};
use crate::text_field::TextField;
use crate::bidi::Bidi as _;

/// Height of [`segmented`] and [`search_box`].
pub fn control_h() -> f32 {
    crate::m3::or(34.0, 40.0)
}

/// Height of [`section_tabs`] with `count` sections.
pub fn tabs_h(count: usize) -> f32 {
    if crate::m3::on() { crate::m3::tabs_h(count) } else { control_h() }
}

/// A [`choice_row`]: its height, its hover and Material's check.
const CHOICE_H_PX: f32 = 34.0;
const CHOICE_HOVER: f32 = 0.06;
const MATERIAL_CHECK_PX: f32 = 20.0;

/// Makes a panel `w` x `h` from the next frame on: a design language changes
/// what its parts measure while it is open.
pub fn fit(cell: &std::cell::Cell<gpui::Size<gpui::Pixels>>, w: f32, h: f32) {
    let want = gpui::size(px(w), px(h));
    if cell.get() != want {
        cell.set(want);
    }
}

/// The gap between [`choice_row`]s.
pub fn choice_gap() -> f32 {
    crate::m3::or(1.0, crate::m3::LIST_GAP)
}

/// One of a list to choose from: its name, and a check on the chosen one.
/// It is the `at`th of `count`.
pub fn choice_row(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, chosen: bool, (at, count): (usize, usize), palette: &MandaraPalette, on_click: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    if crate::m3::on() {
        let item = crate::m3::Item::new(id, label).selected(chosen);
        let item = if chosen { item.trailing(icon("check", MATERIAL_CHECK_PX, crate::m3::Tone::secondary_container(palette).fg)) } else { item };
        return item.at(at, count, palette, on_click).focusable().tab_index(0);
    }
    let accent = readable(palette.primary, palette);
    let hover = palette.on_surface.with_alpha(CHOICE_HOVER);
    let row = div()
        .id(id)
        .h(px(CHOICE_H_PX))
        .flex_none()
        .px(px(crate::kit::tokens::MD))
        .rounded(px(crate::style::radius(crate::kit::tokens::SM)))
        .row()
        .items_center()
        .gap(px(crate::kit::tokens::SM))
        .cursor_pointer()
        .text_size(px(text::body()))
        .hover(move |s| s.bg(hover.hsla()))
        .when(chosen, |el| el.font_weight(FontWeight::SEMIBOLD).text_color(accent.hsla()))
        .child(div().flex_1().min_w(px(0.0)).truncate().child(label.into()))
        .when(chosen, |el| el.child(icon("check", text::body(), accent)));
    super::panel_fx::controls::action(row, palette, std::rc::Rc::new(on_click))
}
/// The quick toast stays this share of `panels.toast_ms` (2.6 s at the
/// default 4 s).
const QUICK_TOAST_SHARE: f64 = 0.65;
const TOAST_H: f32 = 36.0;
/// Corner radius of segmented controls and search boxes.
const CONTROL_RADIUS_PX: f32 = 12.0;

// Segmented control.
const SEG_PAD_PX: f32 = 3.0;
const SEG_GAP_PX: f32 = 2.0;
const SEG_PAD_X_PX: f32 = 10.0;
const SEG_RADIUS_PX: f32 = 9.0;
const SEG_ICON_GAP_PX: f32 = 5.0;
/// Segment labels: half a step above the label size.
fn seg_text_px() -> f32 {
    text::label() + 0.5
}
/// Track wash and active-segment fill: `(dark, light)` alphas.
const SEG_TRACK: (f32, f32) = (0.05, 0.045);
const SEG_ACTIVE: (f32, f32) = (0.18, 0.13);

// Search box.
const SEARCH_PAD_START_PX: f32 = 12.0;
const SEARCH_PAD_END_PX: f32 = 2.0;
const SEARCH_ICON_PX: f32 = 14.0;
const SEARCH_CLEAR_PX: f32 = 26.0;

// Toast.
const TOAST_PAD_L_PX: f32 = 6.0;
const TOAST_PAD_R_PX: f32 = 14.0;
const TOAST_GAP_PX: f32 = 8.0;
const TOAST_BADGE_PX: f32 = 24.0;
const TOAST_BADGE_ALPHA: f32 = 0.16;
/// Drop shadow: `(dark, light)` alpha, blur and y offset.
const TOAST_SHADOW: (f32, f32) = (0.45, 0.14);
const TOAST_SHADOW_BLUR_PX: f32 = 14.0;
const TOAST_SHADOW_DY_PX: f32 = 4.0;

// Monograms and name colours.
/// Hash seed / multiplier of the per-name hue.
const NAME_HASH_SEED: u32 = 7;
const NAME_HASH_MUL: u32 = 31;
const DEGREES: u32 = 360;
/// OKLCH lightness / chroma of name colours.
const NAME_L: f32 = 0.7;
const NAME_C: f32 = 0.13;
/// Monogram radius and text size as fractions of its side; fill alphas.
const MONOGRAM_RADIUS_FRAC: f32 = 0.32;
const MONOGRAM_TEXT_FRAC: f32 = 0.38;
const MONOGRAM_FILL: (f32, f32) = (0.26, 0.14);

// Caption.
const CAPTION_PX: f32 = 10.5;
const CAPTION_ALPHA: f32 = 0.85;

/// One segment: label, icon, whether it's active, and what a click does.
pub struct Segment {
    pub label: SharedString,
    pub icon: Option<&'static str>,
    pub active: bool,
    pub on_click: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// A pill-shaped segmented control (equal-width segments), in the chip
/// design picked under Themes → Components (`style.chip_design`).
pub fn segmented<S>(id: &'static str, segments: S, palette: &MandaraPalette) -> AnyElement
where
    S: IntoIterator<Item = Segment, IntoIter: ExactSizeIterator>,
{
    segmented_as(crate::style::chip_design(), id, segments, palette)
}

/// The sections of a panel: Material's tabs, or a [`segmented`] control in
/// every other design language. Filters and options stay [`segmented`].
pub fn section_tabs<S>(id: &'static str, sections: S, palette: &MandaraPalette) -> AnyElement
where
    S: IntoIterator<Item = Segment, IntoIter: ExactSizeIterator>,
{
    if crate::m3::on() {
        let tabs = sections.into_iter().map(|s| crate::m3::Choice { label: s.label, icon: s.icon, chosen: s.active, on_click: s.on_click });
        return crate::m3::tabs(id, tabs, palette).into_any_element();
    }
    segmented(id, sections, palette)
}

/// [`segmented`] in `design`.
pub fn segmented_as<S>(design: crate::components::ChipDesign, id: &'static str, segments: S, palette: &MandaraPalette) -> AnyElement
where
    S: IntoIterator<Item = Segment, IntoIter: ExactSizeIterator>,
{
    let segments = segments.into_iter();
    if crate::m3::on() && design == crate::components::ChipDesign::Connected {
        let choices = segments.map(|s| crate::m3::Choice { label: s.label, icon: s.icon, chosen: s.active, on_click: s.on_click });
        return crate::m3::choices(id, choices, true, palette).into_any_element();
    }
    use crate::components::{ChipDesign, chips, glass, surfaces::Surface as _};
    let rtl = crate::bidi::rtl();
    if design != ChipDesign::Classic {
        let accent = readable(palette.primary, palette);
        let hover = wash(WASH_SOFT, palette);
        let n = segments.len();
        let material = design == ChipDesign::Material;
        let tabs = design == ChipDesign::Tabs;
        let edge = chips::outline(palette);
        let group_r = crate::style::radius(CONTROL_RADIUS_PX).max(control_h() / 2.0);
        // As glass the chosen option's fill is a drop that flows to the next.
        let (under, over) = if tabs { None } else { glass::mark(|| glass::mark_id(id), None, || glass::mark_fill(palette)) }.unzip();
        let glassy = under.is_some();
        return div()
            .when(glassy, |el| el.relative())
            .children(under)
            .h(px(control_h()))
            .flex_none()
            .row()
            .items_center()
            // Material: one outlined group; Connected: buttons a hair apart;
            // Tabs: labels over a hairline.
            .when(material, |el| crate::style::ClipRounded::clip_rounded(el.rounded(px(group_r)).border_1().border_color(edge.hsla())))
            .when(tabs, |el| el.border_b_1().border_color(chips::tab_line(palette).hsla()))
            .when(!material, |el| el.gap(px(SEG_GAP_PX)))
            .children(segments.enumerate().map(move |(i, s)| {
                let on_click = s.on_click.clone();
                let place = chips::Place::in_reading_order(i, n, rtl);
                let corners = if material {
                    chips::group_corners(place, group_r, control_h())
                } else if tabs {
                    let r = px(crate::style::radius(SEG_RADIUS_PX));
                    gpui::Corners { top_left: r, top_right: r, bottom_left: px(0.0), bottom_right: px(0.0) }
                } else {
                    chips::connected_corners(place, s.active, control_h())
                };
                let (fg, bg) = match (design, s.active) {
                    (ChipDesign::Material, true) => (accent, Some(chips::chosen(palette))),
                    (ChipDesign::Material | ChipDesign::Tabs, false) => (palette.on_surface_variant, None),
                    (ChipDesign::Tabs, true) => (accent, None),
                    (_, true) if glassy => (accent, None),
                    (_, true) => (palette.on_primary, Some(palette.primary)),
                    (_, false) => (palette.on_surface_variant, Some(wash(SEG_TRACK, palette))),
                };
                // Material marks the chosen option with a check when it has no icon.
                let glyph = s.icon.or((material && s.active).then_some("check"));
                let element = div()
                    .id((id, i))
                    .flex_1()
                    .h_full()
                    .px(px(SEG_PAD_X_PX))
                    .with_corners(corners)
                    .row()
                    .items_center()
                    .justify_center()
                    .gap(px(SEG_ICON_GAP_PX))
                    .cursor_pointer()
                    .text_size(px(seg_text_px()))
                    .font_weight(if s.active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .text_color(fg.hsla())
                    .when_some(bg.filter(|_| !(glassy && s.active)), |el, bg| el.bg(bg.hsla()))
                    .when(glassy && s.active, |el| el.relative().child(glass::Chosen(i)))
                    .when(material && i + 1 < n, |el| if rtl { el.border_l_1().border_color(edge.hsla()) } else { el.border_r_1().border_color(edge.hsla()) })
                    .when(tabs && s.active, |el| el.relative().child(chips::tab_bar(accent)))
                    .when(!s.active, |el| el.hover(move |st| st.bg(hover.hsla())))
                    .when_some(glyph, |el, name| el.child(icon(name, SMALL_ICON_PX, fg)))
                    .child(s.label);
                super::panel_fx::controls::action(element, palette, on_click)
            }))
            .children(over)
            .into_any_element();
    }
    let accent = readable(palette.primary, palette);
    let hover = wash(WASH_SOFT, palette);
    let (under, over) = glass::mark(|| glass::mark_id(id), Some(crate::style::radius(SEG_RADIUS_PX)), || glass::mark_fill(palette)).unzip();
    let glassy = under.is_some();
    div()
        .when(glassy, |el| el.relative())
        .children(under)
        .h(px(control_h()))
        .flex_none()
        .p(px(SEG_PAD_PX))
        .rounded(px(crate::style::radius(CONTROL_RADIUS_PX)))
        .bg(wash(SEG_TRACK, palette).hsla())
        .row()
        .items_center()
        .gap(px(SEG_GAP_PX))
        .children(segments.enumerate().map(move |(i, s)| {
            let on_click = s.on_click.clone();
            let element = div()
                .id((id, i))
                .flex_1()
                .h_full()
                .px(px(SEG_PAD_X_PX))
                .rounded(px(crate::style::radius(SEG_RADIUS_PX)))
                .row()
                .items_center()
                .justify_center()
                .gap(px(SEG_ICON_GAP_PX))
                .cursor_pointer()
                .text_size(px(seg_text_px()))
                .font_weight(if s.active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .when(s.active, |el| el.text_color(accent.hsla()))
                .when(s.active && !glassy, |el| el.bg(accent.with_alpha(super::panel_fx::alpha(SEG_ACTIVE, palette)).hsla()))
                .when(s.active && glassy, |el| el.relative().child(glass::Chosen(i)))
                .when(!s.active, |el| el.text_color(palette.on_surface_variant.hsla()).hover(move |st| st.bg(hover.hsla())))
                .when_some(s.icon, |el, name| el.child(icon(name, SMALL_ICON_PX, if s.active { accent } else { palette.on_surface_variant })))
                .child(s.label);
            super::panel_fx::controls::action(element, palette, on_click)
        }))
        .children(over)
        .into_any_element()
}

/// A search field with a leading glass icon and a clear button, framed in
/// the input design picked under Themes → Components.
pub fn search_box(id: &'static str, field: &Entity<TextField>, query: &str, palette: &MandaraPalette, cx: &mut App) -> AnyElement {
    let f = field.clone();
    let focused = crate::components::inputs::embed(field, cx);
    crate::components::inputs::search_frame(div(), CONTROL_RADIUS_PX, focused, palette)
        .flex_1()
        .min_w(px(0.0))
        .h(px(control_h()))
        .pad_start(px(SEARCH_PAD_START_PX))
        .pad_end(px(SEARCH_PAD_END_PX))
        .row()
        .items_center()
        .gap(px(crate::components::inputs::SEARCH_GAP_PX))
        .child(icon("search", SEARCH_ICON_PX, palette.on_surface_variant))
        .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
        .when(!query.is_empty(), |el| {
            el.child(icon_button(id, "close", SEARCH_CLEAR_PX, palette.on_surface_variant, None, move |_, cx| {
                // The field is drawn inside its owner, which redraws with it.
                f.update(cx, |f, cx| {
                    f.set("");
                    cx.notify();
                });
            }))
        })
        .into_any_element()
}

/// A transient message (`ok` tints it green, otherwise coral).
#[derive(Clone, Default)]
pub struct Flash(Rc<RefCell<Option<(bool, SharedString, Instant)>>>);

impl Flash {
    /// Remove feedback when its owner hides or starts another action.
    pub fn clear(&self) { self.0.borrow_mut().take(); }

    pub fn show(&self, ok: bool, msg: impl Into<SharedString>) {
        *self.0.borrow_mut() = Some((ok, msg.into(), Instant::now()));
    }

    /// The live message (a cheap shared clone), scheduling the redraw that
    /// hides it.
    pub fn current(&self, window: &mut Window, cx: &mut App) -> Option<(bool, SharedString)> {
        let mut slot = self.0.borrow_mut();
        slot.as_ref()?;
        let toast = crate::state::config(cx).read(cx).snapshot().panels.toast().mul_f64(QUICK_TOAST_SHARE);
        if slot.as_ref().is_some_and(|(_, _, at)| at.elapsed() >= toast) {
            *slot = None;
        }
        let (ok, msg, at) = slot.clone()?;
        redraw_in(toast.saturating_sub(at.elapsed()) + EXPIRY_MARGIN, window, cx);
        Some((ok, msg))
    }
}

/// A floating pill toast anchored to the bottom of a panel.
pub fn toast(ok: bool, msg: impl Into<SharedString>, pad: f32, palette: &MandaraPalette) -> AnyElement {
    let tint = readable(if ok { palette.success_emerald } else { palette.urgent_coral }, palette);
    div()
        .absolute()
        .left(px(pad))
        .right(px(pad))
        .bottom(px(pad))
        .flex()
        .justify_center()
        .child(
            div()
                .max_w_full()
                .h(px(TOAST_H))
                .pad_start(px(TOAST_PAD_L_PX))
                .pad_end(px(TOAST_PAD_R_PX))
                .rounded_full()
                .bg(palette.surface_container_high.hsla())
                .shadow(vec![glow(
                    Color::oklch(0.0, 0.0, 0.0).with_alpha(super::panel_fx::alpha(TOAST_SHADOW, palette)),
                    TOAST_SHADOW_BLUR_PX,
                    0.0,
                    TOAST_SHADOW_DY_PX,
                )])
                .row()
                .items_center()
                .gap(px(TOAST_GAP_PX))
                .child(
                    div()
                        .size(px(TOAST_BADGE_PX))
                        .flex_none()
                        .rounded_full()
                        .bg(tint.with_alpha(TOAST_BADGE_ALPHA).hsla())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(if ok { "check" } else { "close" }, SMALL_ICON_PX, tint)),
                )
                .child(div().min_w(px(0.0)).truncate().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).child(msg.into())),
        )
        .into_any_element()
}

/// A stable, pleasant per-name colour (monograms, avatars).
pub fn name_color(name: &str, palette: &MandaraPalette) -> Color {
    // Hashes the UTF-8 of the lowercased name without allocating it.
    let mut buf = [0u8; 4];
    let mut h = NAME_HASH_SEED;
    for c in name.chars().flat_map(char::to_lowercase) {
        for b in c.encode_utf8(&mut buf).bytes() {
            h = h.wrapping_mul(NAME_HASH_MUL).wrapping_add(u32::from(b));
        }
    }
    let hue = h % DEGREES;
    readable(Color::oklch(NAME_L, NAME_C, hue as f32), palette)
}

/// A rounded-square monogram (initials on a tinted gradient).
pub fn monogram(initials: &str, tint: Color, side: f32) -> AnyElement {
    div()
        .size(px(side))
        .flex_none()
        .rounded(px(crate::style::radius(side * MONOGRAM_RADIUS_FRAC)))
        .bg(mandara_core::oklab_gradient(ANGLE_DIAGONAL_DEG, tint.with_alpha(MONOGRAM_FILL.0), super::panel_fx::partner(tint).with_alpha(MONOGRAM_FILL.1)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(side * MONOGRAM_TEXT_FRAC))
        .font_weight(FontWeight::BOLD)
        .text_color(tint.hsla())
        .child(initials.to_string())
        .into_any_element()
}

/// A tiny caption under a value (`10.5 px`, muted).
pub fn caption(s: impl Into<gpui::SharedString>, palette: &MandaraPalette) -> gpui::Div {
    div().text_size(px(CAPTION_PX)).text_color(palette.on_surface_variant.with_alpha(CAPTION_ALPHA).hsla()).child(crate::bidi::paragraph(s))
}

/// Linear step of a value toward a target at `rate` per second — a cheap
/// critically damped follower for numbers that animate between samples.
pub fn approach(current: f32, target: f32, dt: f32, rate: f32) -> f32 {
    current + (target - current) * (1.0 - (-rate * dt).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approach_converges_without_overshoot() {
        let mut v = 0.0;
        for _ in 0..240 {
            v = approach(v, 1.0, 1.0 / 144.0, 8.0);
            assert!(v <= 1.0);
        }
        assert!((v - 1.0).abs() < 1e-3);
    }

    #[test]
    fn name_colors_are_stable() {
        let p = mandara_theme::engine::default_palette(true);
        assert_eq!(name_color("GitHub", &p), name_color("github", &p));
        assert_ne!(name_color("GitHub", &p), name_color("Proton", &p));
    }
}
