//! The connected button group: a choice of a few, as buttons that touch.

use std::rc::Rc;

use gpui::{App, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString, Stateful, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

use super::{HOVER, LABEL_LARGE, Roles, Tone, set};
use crate::bidi::Bidi as _;
use crate::components::chips::{Place, connected_corners};
use crate::components::surfaces::Surface as _;
use crate::icons::icon;

/// A group's height where buttons stand beside it.
pub const GROUP_H: f32 = 36.0;
const GAP: f32 = 2.0;
const PAD_X: f32 = 12.0;
const ICON: f32 = 18.0;
const ICON_GAP: f32 = 6.0;

/// One option of a [`choices`] group.
pub struct Choice {
    pub label: SharedString,
    pub icon: Option<&'static str>,
    pub chosen: bool,
    pub on_click: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// What an option is drawn on, and its words.
fn tone(chosen: bool, p: &MandaraPalette) -> Tone {
    if chosen { Tone::primary(p) } else { Tone { fg: Roles::of(p).variant_on_highest, ..Tone::surface_highest(p) } }
}

/// An option's button at `index` of `count`, `h` tall: the chosen one is
/// round and filled with the accent.
pub fn option(id: impl Into<ElementId>, index: usize, count: usize, h: f32, chosen: bool, p: &MandaraPalette) -> Stateful<Div> {
    let tone = tone(chosen, p);
    let hover = tone.bg.mix(tone.fg, HOVER);
    set(div().id(id), LABEL_LARGE)
        .h(px(h))
        .px(px(PAD_X))
        .with_corners(connected_corners(Place::in_reading_order(index, count, crate::bidi::rtl()), chosen, h))
        .row()
        .items_center()
        .justify_center()
        .gap(px(ICON_GAP))
        .whitespace_nowrap()
        .bg(tone.bg.hsla())
        .text_color(tone.fg.hsla())
        .when(!chosen, |el| el.hover(move |s| s.bg(hover.hsla())))
}

/// The options of `choices` as one group; `stretch`ed, they share the width
/// their words leave.
pub fn choices<C>(id: &'static str, choices: C, stretch: bool, p: &MandaraPalette) -> Div
where
    C: IntoIterator<Item = Choice, IntoIter: ExactSizeIterator>,
{
    let choices = choices.into_iter();
    let count = choices.len();
    div().h(px(GROUP_H)).flex_none().row().items_center().gap(px(GAP)).children(choices.enumerate().map(|(i, c)| {
        let fg = tone(c.chosen, p).fg;
        let el = option((id, i), i, count, GROUP_H, c.chosen, p)
            .when(stretch, |el| el.flex_auto().min_w(px(0.0)))
            .cursor_pointer()
            .when_some(c.icon, |el, name| el.child(icon(name, ICON, fg)))
            .child(div().min_w(px(0.0)).truncate().child(crate::bidi::paragraph(c.label)));
        crate::plugins::panel_fx::controls::action(el, p, c.on_click)
    }))
}

/// The gap between the options of a group.
pub const fn group_gap() -> f32 {
    GAP
}
