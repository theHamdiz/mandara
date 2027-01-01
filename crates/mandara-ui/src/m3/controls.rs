//! Buttons, icon buttons and the switch.

use gpui::{App, Div, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

use super::{HOVER, LABEL_LARGE, Roles, Tone, set};
use crate::bidi::Bidi as _;
use crate::components::buttons::{self, Ink};
use crate::components::motion::{self, Feel};
use crate::icons::icon;

/// The small button, the usual one, at the density Material gives to what a
/// pointer uses.
pub const BUTTON_H: f32 = 36.0;
/// Side of a button's icon and the gap beside it.
const ICON_PX: f32 = 18.0;
const GAP_PX: f32 = 6.0;
/// An icon button's glyph, as a share of its side (22 in 36).
const GLYPH_SHARE: f32 = 0.6;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Filled,
    Tonal,
    Outlined,
    Text,
    /// Ends or removes something.
    Danger,
}

impl ButtonKind {
    fn ink(self, p: &MandaraPalette) -> (Ink, Color) {
        let filled = |t: Tone| (Ink { bg: Some(t.bg), hover: t.hovered(), outline: None }, t.fg);
        match self {
            ButtonKind::Filled => filled(Tone::primary(p)),
            ButtonKind::Tonal => filled(Tone::secondary_container(p)),
            ButtonKind::Danger => filled(Tone::error_container(p)),
            ButtonKind::Outlined => (Ink { bg: None, hover: p.on_surface_variant.with_alpha(HOVER), outline: Some(Roles::of(p).outline_variant) }, p.on_surface_variant),
            ButtonKind::Text => {
                let ink = Roles::of(p).accent_text;
                (Ink { bg: None, hover: ink.with_alpha(HOVER), outline: None }, ink)
            }
        }
    }
}

/// What a [`button`] says.
pub struct Button {
    pub kind: ButtonKind,
    pub icon: Option<&'static str>,
    pub label: SharedString,
    /// Its height: [`BUTTON_H`], or [`SMALL_H`] where room is short.
    pub h: f32,
    /// What its words, icon and room are drawn at.
    pub scale: f32,
}

/// The height of a [`Button::small`].
pub const SMALL_H: f32 = 30.0;

impl Button {
    pub fn new(kind: ButtonKind, icon: Option<&'static str>, label: impl Into<SharedString>) -> Self {
        Self { kind, icon, label: label.into(), h: BUTTON_H, scale: 1.0 }
    }

    pub fn small(self) -> Self {
        Self { h: SMALL_H, ..self }
    }

    /// A small one, drawn at `scale`.
    pub fn small_at(self, scale: f32) -> Self {
        Self { h: SMALL_H * scale, scale, ..self }
    }
}

/// A button, shaped in the button design (Material's own unless you picked
/// another).
pub fn button(id: impl Into<ElementId>, b: Button, p: &MandaraPalette, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    let (ink, fg) = b.kind.ink(p);
    let id: ElementId = id.into();
    let s = b.scale;
    let pad = if b.h < BUTTON_H * s { 12.0 } else { 16.0 } * s;
    let el = div().id(id.clone()).flex_none().h(px(b.h)).px(px(pad));
    let el = shaped(el, id.clone(), b.h, false, ink, p);
    set(crate::components::ripple::feedback(el, id, buttons::clip_radius(crate::style::button_design(), b.h, false), fg), LABEL_LARGE.at(s))
        .row()
        .items_center()
        .justify_center()
        .gap(px(GAP_PX * s))
        .cursor_pointer()
        .text_color(fg.hsla())
        .when_some(b.icon, |el, name| el.child(icon(name, ICON_PX * s, fg)))
        .child(div().whitespace_nowrap().child(b.label))
        .on_click(move |_, window, cx| on_click(window, cx))
}

fn shaped(el: Stateful<Div>, id: ElementId, h: f32, round: bool, ink: Ink, p: &MandaraPalette) -> Stateful<Div> {
    buttons::designed(el, id, h, round, ink, Some(p), |el| {
        el.rounded_full()
            .when_some(ink.bg, |el, bg| el.bg(bg.hsla()))
            .when_some(ink.outline, |el, c| el.border_1().border_color(c.hsla()))
            .hover(move |s| s.bg(ink.hover.hsla()))
    })
}

/// An icon button `side` wide; `tone` fills it.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, side: f32, tone: Option<Tone>, p: &MandaraPalette, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    let id: ElementId = id.into();
    let fg = tone.map_or(p.on_surface_variant, |t| t.fg);
    let ink = Ink { bg: tone.map(|t| t.bg), hover: tone.map_or(fg.with_alpha(HOVER), Tone::hovered), outline: None };
    let el = shaped(div().id(id.clone()).flex_none().size(px(side)), id.clone(), side, true, ink, p);
    crate::components::ripple::feedback(el, id, buttons::clip_radius(crate::style::button_design(), side, true), fg)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(icon(name, (side * GLYPH_SHARE).round(), fg))
        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
}

const CHIP_H: f32 = 30.0;
const CHIP_ICON_PX: f32 = 16.0;
const CHIP_GAP_PX: f32 = 6.0;
/// A chip's padding before its icon and after its words.
const CHIP_PAD_PX: (f32, f32) = (8.0, 12.0);

/// An assist chip: an icon and a fact.
pub fn chip(name: &'static str, value: impl Into<SharedString>, tint: Color, p: &MandaraPalette) -> Div {
    set(div(), LABEL_LARGE)
        .h(px(CHIP_H))
        .pad_start(px(CHIP_PAD_PX.0))
        .pad_end(px(CHIP_PAD_PX.1))
        .flex_none()
        .rounded(super::corner(super::CORNER_S))
        .border_1()
        .border_color(Roles::of(p).outline_variant.hsla())
        .row()
        .items_center()
        .gap(px(CHIP_GAP_PX))
        .font_features(crate::fonts::tabular_nums())
        .text_color(p.on_surface_variant.hsla())
        .child(icon(name, CHIP_ICON_PX, tint))
        .child(value.into())
}

/// A filter chip's shape and colours on `el`, which holds its words.
pub fn filter_chip(el: Stateful<Div>, chosen: bool, p: &MandaraPalette) -> Stateful<Div> {
    let tone = Tone::secondary_container(p);
    let (bg, fg, hover) = if chosen { (Some(tone.bg), tone.fg, tone.hovered()) } else { (None, p.on_surface_variant, p.on_surface_variant.with_alpha(HOVER)) };
    set(el, LABEL_LARGE)
        .h(px(CHIP_H))
        .rounded(super::corner(super::CORNER_S))
        // An outline that is there either way keeps the chip's size.
        .border_1()
        .border_color(bg.unwrap_or(Roles::of(p).outline_variant).hsla())
        .when_some(bg, |el, bg| el.bg(bg.hsla()))
        .text_color(fg.hsla())
        .hover(move |s| s.bg(hover.hsla()))
}

/// The switch: a track with an outline while off, and a thumb that grows as
/// it turns on.
pub const SWITCH_W: f32 = 44.0;
pub const SWITCH_H: f32 = 26.0;
const SWITCH_OUTLINE: f32 = 2.0;
const SWITCH_THUMB: (f32, f32) = (14.0, 20.0);
const SWITCH_ICON: f32 = 14.0;

/// The thumb at `t` of the way to on: its side and its start edge.
fn thumb(t: f32) -> (f32, f32) {
    let s = t.clamp(0.0, 1.0);
    let side = SWITCH_THUMB.0 + (SWITCH_THUMB.1 - SWITCH_THUMB.0) * s;
    let (off, on) = (SWITCH_H / 2.0, SWITCH_W - SWITCH_H / 2.0);
    let centre = off + (on - off) * t;
    (side, (centre - side / 2.0).clamp(SWITCH_OUTLINE, SWITCH_W - side - SWITCH_OUTLINE))
}

/// A switch. The control around it answers the press.
pub fn switch(on: bool, p: &MandaraPalette) -> Div {
    let highest = Roles::of(p).tonal.surface_highest;
    let (primary, on_primary, outline) = (p.primary, p.on_primary, p.outline);
    let drawn = motion::spring(div().relative().w(px(SWITCH_W)).h(px(SWITCH_H)).rounded_full(), "m3-switch", if on { 1.0 } else { 0.0 }, Feel::DefaultSpatial, move |el, t| {
        let s = t.clamp(0.0, 1.0);
        let (side, start) = thumb(t);
        el.bg(highest.mix(primary, s).hsla())
            .when(s < 1.0, |el| el.child(div().absolute().top_0().left_0().size_full().rounded_full().border(px(SWITCH_OUTLINE)).border_color(outline.mix(primary, s).hsla())))
            .child(
                div()
                    .absolute()
                    .top(px((SWITCH_H - side) / 2.0))
                    .inset_start(px(start))
                    .size(px(side))
                    .rounded_full()
                    .bg(outline.mix(on_primary, s).hsla())
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(s > 0.5, |el| el.child(icon("check", SWITCH_ICON, primary.with_alpha(s * 2.0 - 1.0)))),
            )
    });
    div().flex_none().child(drawn.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_grows_and_stays_in_its_track() {
        assert_eq!(thumb(0.0), (14.0, 6.0));
        assert_eq!(thumb(1.0), (20.0, 21.0));
        for i in -2..=12 {
            let (side, start) = thumb(i as f32 / 10.0);
            assert!(start >= SWITCH_OUTLINE && start + side <= SWITCH_W - SWITCH_OUTLINE, "{i}");
        }
    }
}
