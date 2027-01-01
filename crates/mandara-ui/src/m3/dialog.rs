//! Dialogs: what a prompt's card, its two buttons and its field wear in
//! Material 3. Each takes the element as every other design language draws it
//! and hands it back untouched there.

use gpui::{InteractiveElement, Styled};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

use super::{CORNER_XL, HOVER, Roles, Tone, corner, on};

/// A dialog's card: the raised container, without a rim.
pub fn dialog<E: Styled>(el: E, p: &MandaraPalette) -> E {
    if !on() {
        return el;
    }
    el.rounded(corner(CORNER_XL)).bg(p.surface_container_high.hsla()).border_0().shadow(crate::plugins::panel_fx::elevation(p, 1.0))
}

/// The dialog's first answer: a filled button.
pub fn confirm<E: Styled>(el: E, p: &MandaraPalette) -> E {
    if !on() {
        return el;
    }
    el.rounded_full().bg(p.primary.hsla()).shadow(Vec::new())
}

/// The dialog's way out: a text button, or `own`.
pub fn dismiss<E: Styled + InteractiveElement>(el: E, p: &MandaraPalette, own: impl FnOnce(E) -> E) -> E {
    if !on() {
        return own(el);
    }
    let ink = Roles::of(p).accent_text;
    let hover = ink.with_alpha(HOVER).hsla();
    el.rounded_full().text_color(ink.hsla()).font_weight(super::LABEL_LARGE.weight).hover(move |s| s.bg(hover))
}

/// What is typed into: a filled field.
pub fn field<E: Styled>(el: E, p: &MandaraPalette) -> E {
    if !on() {
        return el;
    }
    el.rounded_full().bg(Tone::surface_highest(p).bg.hsla()).shadow(Vec::new())
}

/// The icon a dialog opens with, on its container.
pub fn emblem<E: Styled>(el: E, p: &MandaraPalette) -> E {
    if !on() {
        return el;
    }
    el.bg(Tone::secondary_container(p).bg.hsla()).border_0()
}

/// One of several things to pick from in a dialog.
pub fn pick<E: Styled>(el: E, selected: bool, p: &MandaraPalette) -> E {
    if !on() {
        return el;
    }
    if selected {
        let tone = Tone::secondary_container(p);
        return el.bg(tone.bg.hsla()).text_color(tone.fg.hsla()).border_color(tone.bg.hsla());
    }
    el.bg(gpui::transparent_black()).border_color(Roles::of(p).outline_variant.hsla())
}
