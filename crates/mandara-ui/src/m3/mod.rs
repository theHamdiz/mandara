//! Material 3 as Mandara's surfaces draw it: the colour roles, the type
//! scale, and the components of the *Material 3* design language
//! (`style.language`), at the sizes of its specification
//! (<https://m3.material.io>).
//!
//! A surface asks [`on`] and lays itself out from these pieces instead of its
//! own; every other design language never gets here. Colours come from the
//! theme's palette, motion from [`crate::components::motion`], presses from
//! [`crate::components::ripple`].
//!
//! Parts of the components are adapted from gpui-m3
//! (<https://github.com/chrx3/gpui-m3>), MIT License, Copyright (c) 2026
//! chrx3; the licence text is in `assets/licenses/gpui-m3.txt`.

mod controls;
pub mod dialog;
mod group;
mod list;
mod menu;
pub mod plugin;
mod sheet;
mod tabs;

use std::cell::RefCell;

use gpui::{Div, FontWeight, ParentElement as _, SharedString, Styled, div, px};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

use crate::bidi::Bidi as _;
use crate::components::tonal::Tonal;

pub use controls::{BUTTON_H, Button, ButtonKind, SMALL_H, SWITCH_H, SWITCH_W, button, chip, filter_chip, icon_button, switch};
pub use group::{Choice, GROUP_H, choices, group_gap, option};
pub use list::{Item, LIST_GAP, item_height, segment_corners};
pub use menu::{menu_fill, menu_hover, menu_text};
pub use tabs::{BAR, tabs, tabs_h};
pub use sheet::{PANEL_W, SHEET_PAD_Y, Sheet, card, hero, subheader, top_bar};
#[cfg(test)]
pub(crate) use sheet::TOP_BAR_H;

/// Whether surfaces are laid out in Material 3.
pub fn on() -> bool {
    crate::style::material()
}

/// `own`, or `material` in Material 3.
pub fn or(own: f32, material: f32) -> f32 {
    if on() { material } else { own }
}

/// Corner radii, px ([`corner`] scales them by the corner setting).
pub const CORNER_XS: f32 = 4.0;
pub const CORNER_S: f32 = 8.0;
pub const CORNER_M: f32 = 12.0;
pub const CORNER_L: f32 = 16.0;
pub const CORNER_L_PLUS: f32 = 20.0;
pub const CORNER_XL: f32 = 28.0;

/// `r` at the global corner scale.
pub fn corner(r: f32) -> gpui::Pixels {
    px(crate::style::radius(r))
}

/// State layers: what share of its content a surface takes under the
/// pointer and while pressed.
pub const HOVER: f32 = 0.08;
pub const PRESSED: f32 = 0.10;
/// Content and container of something disabled.
pub const DISABLED_CONTENT: f32 = 0.38;
pub const DISABLED_CONTAINER: f32 = 0.10;

/// Tone distance of Material's outline variant from its surface, in OKLCH
/// lightness (tones 30 over 6, 80 under 98).
const OUTLINE_VARIANT_STEP: (f32, f32) = (0.20, -0.155);
/// The inverse surface's tone (90 on dark themes, 20 on light ones).
const INVERSE_L: (f32, f32) = (0.91, 0.31);
const INVERSE_TEXT_L: (f32, f32) = (0.31, 0.96);
/// Chroma the inverse roles keep: barely tinted.
const INVERSE_CHROMA: f32 = 0.012;

/// The colour roles the palette itself has no name for.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Roles {
    pub tonal: Tonal,
    pub error_container: Color,
    pub on_error_container: Color,
    pub outline_variant: Color,
    pub inverse_surface: Color,
    pub inverse_on_surface: Color,
    pub inverse_primary: Color,
    /// The accent as words and small icons: as it is where it reads, a few
    /// steps off where it is too close to the surfaces.
    pub accent_text: Color,
    /// Quiet words on [`Tone::surface_highest`].
    pub variant_on_highest: Color,
}

/// What small words need on their surface (WCAG AA).
const TEXT_CONTRAST: f32 = 4.5;
/// What [`Roles`] are made from.
type RoleKey = [Color; 9];

thread_local! {
    /// The roles of the palette drawn last.
    static ROLES: RefCell<Option<(RoleKey, bool, Roles)>> = const { RefCell::new(None) };
}

impl Roles {
    /// The roles of `p`, worked out again only for another palette.
    pub fn of(p: &MandaraPalette) -> Roles {
        let key = [p.primary, p.secondary, p.tertiary, p.surface_base, p.surface_container, p.surface_container_high, p.urgent_coral, p.on_surface, p.on_surface_variant];
        ROLES.with_borrow_mut(|kept| match kept {
            Some((k, dark, roles)) if *k == key && *dark == p.is_dark => *roles,
            _ => {
                let roles = Self::new(p);
                *kept = Some((key, p.is_dark, roles));
                roles
            }
        })
    }

    fn new(p: &MandaraPalette) -> Roles {
        let pick = |(dark, light): (f32, f32)| if p.is_dark { dark } else { light };
        let error = crate::components::tonal::container(p.urgent_coral, p.is_dark);
        let base = p.surface_base;
        let tonal = Tonal::of(p);
        let highest = tonal.surface_highest;
        let neutral = |l: f32| Color::oklch(l, INVERSE_CHROMA.min(base.chroma()), base.hue()).gamut_mapped();
        Roles {
            tonal,
            error_container: error.0,
            on_error_container: error.1,
            outline_variant: base.with_alpha(1.0).lighten(pick(OUTLINE_VARIANT_STEP)),
            inverse_surface: neutral(pick(INVERSE_L)),
            inverse_on_surface: neutral(pick(INVERSE_TEXT_L)),
            inverse_primary: crate::components::tonal::container(p.primary, !p.is_dark).1,
            accent_text: p.stepped(p.primary, &[p.surface_container, p.surface_container_high], TEXT_CONTRAST),
            variant_on_highest: p.stepped(p.on_surface_variant, &[highest], TEXT_CONTRAST),
        }
    }
}

/// A container and what is drawn on it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Tone {
    pub bg: Color,
    pub fg: Color,
}

impl Tone {
    pub fn primary(p: &MandaraPalette) -> Tone {
        Tone { bg: p.primary, fg: p.on_primary }
    }

    pub fn primary_container(p: &MandaraPalette) -> Tone {
        let t = Roles::of(p).tonal;
        Tone { bg: t.primary_container, fg: t.on_primary_container }
    }

    pub fn secondary_container(p: &MandaraPalette) -> Tone {
        let t = Roles::of(p).tonal;
        Tone { bg: t.secondary_container, fg: t.on_secondary_container }
    }

    pub fn tertiary_container(p: &MandaraPalette) -> Tone {
        let t = Roles::of(p).tonal;
        Tone { bg: t.tertiary_container, fg: t.on_tertiary_container }
    }

    pub fn error_container(p: &MandaraPalette) -> Tone {
        let r = Roles::of(p);
        Tone { bg: r.error_container, fg: r.on_error_container }
    }

    /// A card on the panel, or a segment of a list.
    pub fn surface(p: &MandaraPalette) -> Tone {
        Tone { bg: p.surface_container_high, fg: p.on_surface }
    }

    /// A step above [`Self::surface`]: fields, idle tiles.
    pub fn surface_highest(p: &MandaraPalette) -> Tone {
        Tone { bg: Roles::of(p).tonal.surface_highest, fg: p.on_surface }
    }

    /// The container under the pointer.
    pub fn hovered(self) -> Color {
        self.bg.mix(self.fg, HOVER)
    }
}

/// How much of its ink a tile on a desktop widget's container takes.
const TILE: f32 = 0.12;

/// The containers desktop widgets stand on, by
/// [`mandara_config::desktop_widgets::Container`]. What is coloured on one
/// has the container's own ink; on the quiet one the accent stays.
pub fn desktop_grounds(p: &MandaraPalette) -> Vec<crate::backdrop::widgets::Ground> {
    let surface = Tone { bg: p.surface_container.with_alpha(1.0), fg: p.on_surface };
    [surface, Tone::primary_container(p), Tone::secondary_container(p), Tone::tertiary_container(p)]
        .into_iter()
        .enumerate()
        .map(|(i, tone)| crate::backdrop::widgets::Ground { plate: tone.bg, ink: tone.fg, accent: Some(if i == 0 { p.primary } else { tone.fg }), tile: tone.bg.mix(tone.fg, TILE) })
        .collect()
}

/// A step of the type scale: size, line height and weight.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Type {
    pub px: f32,
    pub line: f32,
    pub weight: FontWeight,
}

const fn role(px: f32, line: f32, weight: FontWeight) -> Type {
    Type { px, line, weight }
}

pub const DISPLAY_LARGE: Type = role(57.0, 64.0, FontWeight::NORMAL);
pub const DISPLAY_MEDIUM: Type = role(45.0, 52.0, FontWeight::NORMAL);
pub const DISPLAY_SMALL: Type = role(36.0, 44.0, FontWeight::NORMAL);
/// Headlines and titles are the emphasized styles: the surfaces they head
/// are small, so one weight up is what sets them apart.
pub const HEADLINE_LARGE: Type = role(30.0, 38.0, FontWeight::MEDIUM);
pub const HEADLINE_MEDIUM: Type = role(26.0, 32.0, FontWeight::MEDIUM);
pub const HEADLINE_SMALL: Type = role(22.0, 28.0, FontWeight::MEDIUM);
pub const TITLE_LARGE: Type = role(20.0, 26.0, FontWeight::MEDIUM);
pub const TITLE_MEDIUM: Type = role(15.0, 22.0, FontWeight::MEDIUM);
pub const TITLE_SMALL: Type = role(13.0, 18.0, FontWeight::MEDIUM);
pub const BODY_LARGE: Type = role(15.0, 22.0, FontWeight::NORMAL);
pub const BODY_MEDIUM: Type = role(13.0, 18.0, FontWeight::NORMAL);
pub const BODY_SMALL: Type = role(12.0, 16.0, FontWeight::NORMAL);
pub const LABEL_LARGE: Type = role(13.0, 18.0, FontWeight::MEDIUM);
pub const LABEL_MEDIUM: Type = role(12.0, 16.0, FontWeight::MEDIUM);
pub const LABEL_SMALL: Type = role(11.0, 16.0, FontWeight::MEDIUM);

/// From here up a step is a large title, which your display settings size
/// and weigh.
const DISPLAY_FROM_PX: f32 = 24.0;

/// Sets `el` in `t`.
pub fn set<E: Styled>(el: E, t: Type) -> E {
    if t.px >= DISPLAY_FROM_PX {
        let k = crate::style::display_px(t.px) / t.px;
        return el.text_size(px(t.px * k)).line_height(px(t.line * k)).font_weight(crate::style::display_weight(t.weight));
    }
    el.text_size(px(t.px)).line_height(px(t.line)).font_weight(t.weight)
}

impl Type {
    /// The step at `scale`, for what is drawn at a size of its own.
    pub fn at(self, scale: f32) -> Type {
        Type { px: self.px * scale, line: self.line * scale, weight: self.weight }
    }
}

/// One line of text in `t`, ending in an ellipsis where the room does.
pub fn line(text: impl Into<SharedString>, t: Type, ink: Color) -> Div {
    set(div(), t).min_w(px(0.0)).text_color(ink.hsla()).text_start().truncate().child(crate::bidi::paragraph(text))
}

/// Figures that never jitter, in `t`.
pub fn figure(text: impl Into<SharedString>, t: Type, ink: Color) -> Div {
    set(div(), t).flex_none().text_color(ink.hsla()).font_features(crate::fonts::tabular_nums()).whitespace_nowrap().child(text.into())
}

/// `icon` on a shape of its own, `side` wide.
pub fn badge(shape: crate::components::shapes::Shape, side: f32, tone: Tone, icon: &'static str) -> Div {
    use crate::components::badges;
    badges::plate(shape, side, tone.bg, crate::icons::icon(icon, (side * badges::GLYPH_SHARE).round(), tone.fg))
}

/// Shorthand that stays in capitals in a [`label`].
const SHORTHAND: [&str; 13] = ["CPU", "DNS", "GPU", "IP", "JPEG", "NSFW", "OKLCH", "RAM", "UEFI", "USB", "VPN", "VRAM", "WCAG"];
/// German words of labels that are no nouns.
const GERMAN_SMALL: [&str; 7] = ["der", "des", "deine", "heute", "lange", "sich", "ändert"];

/// A heading written in capitals, in sentence case.
fn sentence(text: &str, lang: mandara_i18n::Lang) -> String {
    use mandara_i18n::Lang;
    let mut out = String::with_capacity(text.len() + 4);
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if SHORTHAND.contains(&word) {
            out.push_str(word);
            continue;
        }
        let small = match lang {
            Lang::Tr => word.replace('İ', "i").replace('I', "ı").to_lowercase(),
            _ => word.to_lowercase(),
        };
        // German nouns keep their capital, also after a hyphen.
        let german = lang == Lang::De && !GERMAN_SMALL.contains(&small.as_str());
        let mut raise = i == 0 || german;
        for c in small.chars() {
            match (raise, lang) {
                (true, Lang::Tr) if c == 'i' => out.push('İ'),
                (true, _) => out.extend(c.to_uppercase()),
                _ => out.push(c),
            }
            raise = german && c == '-';
        }
    }
    out
}

/// A heading as the language sets it: Material's are in sentence case, never
/// in capitals. Kept per heading, so drawing one converts nothing.
pub fn label(text: &'static str) -> SharedString {
    if !on() || text.chars().any(char::is_lowercase) || !text.chars().any(char::is_uppercase) {
        return SharedString::new_static(text);
    }
    thread_local!(static KEPT: RefCell<std::collections::HashMap<(&'static str, mandara_i18n::Lang), SharedString>> = RefCell::default());
    let lang = mandara_i18n::language();
    KEPT.with_borrow_mut(|kept| kept.entry((text, lang)).or_insert_with(|| sentence(text, lang).into()).clone())
}

/// [`label`] of a translated heading with `{name}` in it: `value` as it is,
/// or `own` in the capitals the other languages use.
pub fn label_with(key: &'static str, name: &str, value: &str, own: impl FnOnce(&str) -> String) -> SharedString {
    if !on() {
        return mandara_i18n::tf(key, &[(name, &own(value))]).into();
    }
    // The heading's own words only: a private character stands in for it.
    const HOLE: &str = "\u{E000}";
    sentence(&mandara_i18n::tf(key, &[(name, &HOLE)]), mandara_i18n::language()).replace(HOLE, value).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_follow_every_colour_they_are_made_from() {
        let p = mandara_theme::engine::default_palette(true);
        let before = Roles::of(&p);
        let other = MandaraPalette { on_surface_variant: p.primary.with_lightness(0.9), ..p.clone() };
        assert_ne!(Roles::of(&other).variant_on_highest, before.variant_on_highest);
        assert_ne!(Roles::of(&MandaraPalette { surface_base: p.primary, ..p.clone() }).outline_variant, before.outline_variant);
        assert_eq!(Roles::of(&p), before);
    }

    #[test]
    fn headings_in_capitals_become_sentences() {
        use mandara_i18n::Lang;
        for (text, lang, want) in [
            ("LAST 7 DAYS", Lang::En, "Last 7 days"),
            ("TONAL RAMP · OKLCH", Lang::En, "Tonal ramp · OKLCH"),
            ("LETZTE 7 TAGE", Lang::De, "Letzte 7 Tage"),
            ("TOP-APPS HEUTE", Lang::De, "Top-Apps heute"),
            ("AYAH DES TAGES", Lang::De, "Ayah des Tages"),
            ("İNDİRİLENLER IŞIK", Lang::Tr, "İndirilenler ışık"),
            ("СЛЕДУЮЩИЙ НАМАЗ", Lang::Ru, "Следующий намаз"),
        ] {
            assert_eq!(sentence(text, lang), want);
        }
    }

    #[test]
    fn every_role_is_readable_in_every_theme() {
        for def in mandara_theme::catalog::all() {
            for dark in [true, false] {
                let p = def.palette(dark).in_material();
                let r = Roles::of(&p);
                assert_eq!(r, Roles::new(&p), "kept for this palette only");
                for (tone, what) in [
                    (Tone::primary_container(&p), "primary"),
                    (Tone::secondary_container(&p), "secondary"),
                    (Tone::tertiary_container(&p), "tertiary"),
                    (Tone::error_container(&p), "error"),
                    (Tone::surface(&p), "card"),
                    (Tone { bg: r.inverse_surface, fg: r.inverse_on_surface }, "inverse"),
                    (Tone { bg: r.inverse_surface, fg: r.inverse_primary }, "inverse primary"),
                    (Tone { bg: p.surface_container, fg: r.accent_text }, "accent words"),
                    (Tone { bg: p.surface_container_high, fg: r.accent_text }, "accent words on a card"),
                    (Tone { fg: r.variant_on_highest, ..Tone::surface_highest(&p) }, "quiet words on an idle button"),
                ] {
                    let ratio = tone.fg.contrast_ratio(tone.bg);
                    assert!(ratio >= 4.4, "{} (dark {dark}): {what} {ratio:.2}", p.name);
                }
            }
        }
    }

    #[test]
    fn lines_are_taller_than_their_letters() {
        let steps = [DISPLAY_LARGE, DISPLAY_MEDIUM, DISPLAY_SMALL, HEADLINE_LARGE, HEADLINE_MEDIUM, HEADLINE_SMALL, TITLE_LARGE, TITLE_MEDIUM, TITLE_SMALL, BODY_LARGE, BODY_MEDIUM, BODY_SMALL, LABEL_LARGE, LABEL_MEDIUM, LABEL_SMALL];
        assert!(steps.iter().all(|t| t.line > t.px && t.line % 2.0 == 0.0), "on the 2 px grid");
    }
}
