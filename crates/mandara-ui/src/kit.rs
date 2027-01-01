//! Shared building blocks for plugin bar items, panels and sidebar cards.
//! Soft radii everywhere, no hard outlines: depth comes from tonal surfaces
//! and 8 % state layers (hover) rather than borders.

use crate::bidi::Bidi as _;

use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder as _, px,
};
use mandara_core::ToGpui;
use mandara_plugins::PanelCx;
use mandara_theme::{Color, MandaraPalette};

use crate::icons::icon;

/// Spacing / radius scale (shared by every surface).
pub mod tokens {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 28.0;
}

/// State-layer and tint alphas (Material-style overlays on a surface).
pub mod alpha {
    /// Hover state layer on a neutral surface.
    pub const HOVER: f32 = 0.07;
    /// Hover state layer mixed into a filled control.
    pub const HOVER_FILLED: f32 = 0.08;
    /// Pressed / emphasized state layer (icon-button hover tint).
    pub const PRESSED: f32 = 0.1;
    /// Minimum alpha of an icon button's hover fill.
    pub const ICON_BUTTON_HOVER_MIN: f32 = 0.12;
    /// Selected row / pinned control tint.
    pub const SELECTED: f32 = 0.14;
    /// Secondary text on a filled tile.
    pub const SECONDARY_TEXT: f32 = 0.72;
    /// Drop shadow under a floating knob (the snip toolbar's handles).
    pub const KNOB_SHADOW: f32 = 0.35;
}

/// Control metrics, in px.
pub mod metrics {
    // The old names, until every panel uses the ones below.
    pub const TILE_H: f32 = 56.0;
    pub const TILE_BADGE: f32 = 34.0;
    pub const ICON_BUTTON_GLYPH: f32 = 0.48;
    pub const ROW_H: f32 = 46.0;

    /// Quick-toggle tile height.
    pub fn tile_h() -> f32 {
        if crate::m3::on() { 64.0 } else { 56.0 }
    }
    /// Side of the plate behind a tile's icon, where it has one.
    pub fn tile_badge() -> f32 {
        if crate::m3::on() { 40.0 } else { 34.0 }
    }
    /// Quick-toggle tile icon size.
    pub const TILE_ICON: f32 = 18.0;
    /// Icon glyph size as a fraction of its round button.
    pub fn icon_button_glyph() -> f32 {
        if crate::m3::on() { 0.56 } else { 0.48 }
    }
    /// List row height.
    pub fn row_h() -> f32 {
        if crate::m3::on() { 56.0 } else { 46.0 }
    }
    /// Extra radius / gap step on top of the spacing scale.
    pub const NUDGE: f32 = 2.0;
}

/// Seconds per minute / hour (duration formatting).
const SECS_PER_MIN: u64 = 60;
const SECS_PER_HOUR: u64 = 3600;

/// Text sizes: Mandara's own, or the steps of Material's type scale.
pub mod text {
    // The old names, until every panel uses the ones below.
    pub const CAPTION: f32 = 10.5;
    pub const LABEL: f32 = 11.0;
    pub const BODY_S: f32 = 12.0;
    pub const BODY: f32 = 13.0;
    pub const TITLE: f32 = 15.0;
    pub const HEADLINE: f32 = 26.0;

    use crate::m3::{BODY_MEDIUM, BODY_SMALL, HEADLINE_MEDIUM, LABEL_MEDIUM, LABEL_SMALL, TITLE_MEDIUM, Type};

    fn step(own: f32, material: Type) -> f32 {
        if crate::m3::on() { material.px } else { own }
    }

    /// A quick-toggle tile's detail line (an SSID, a device): a touch
    /// smaller than a label, so more of it fits before it ellipsizes.
    pub fn caption() -> f32 {
        step(10.5, LABEL_SMALL)
    }
    pub fn label() -> f32 {
        step(11.0, LABEL_MEDIUM)
    }
    pub fn body_s() -> f32 {
        step(12.0, BODY_SMALL)
    }
    pub fn body() -> f32 {
        step(13.0, BODY_MEDIUM)
    }
    pub fn title() -> f32 {
        step(15.0, TITLE_MEDIUM)
    }
    pub fn headline() -> f32 {
        step(26.0, HEADLINE_MEDIUM)
    }
}

/// A tonal card (no border).
pub fn card(palette: &MandaraPalette) -> Div {
    // Children are clipped to the rounded corners.
    // Shaped and lifted in the card designs of Themes → Components.
    use crate::components::surfaces::{CardSurface as _, Fill};
    div().clipped_card_surface(crate::style::card_radius(), Fill(palette.surface_container, None), Vec::new(), palette).p(px(crate::style::card_padding()))
}

/// Section title inside a panel or card.
pub fn title(text: impl Into<gpui::SharedString>, palette: &MandaraPalette) -> impl IntoElement {
    if crate::m3::on() {
        return crate::m3::line(text, crate::m3::TITLE_SMALL, palette.on_surface_variant);
    }
    div().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).text_color(palette.on_surface_variant.hsla()).child(text.into())
}

/// Applies a staggered entrance to the `index`-th block of a panel.
pub fn reveal(panel: &PanelCx, index: usize, el: impl IntoElement) -> AnyElement {
    reveal_box(panel, index).child(el).into_any_element()
}

/// The positioned box of a panel block's staggered entrance ([`reveal`]),
/// for callers that style the box themselves.
pub fn reveal_box(panel: &PanelCx, index: usize) -> Div {
    let (dx, dy, opacity) = block_reveal(panel, index, &mandara_core::choreo::choreography(), crate::bidi::rtl());
    div().relative().when(dx != 0.0, |el| el.left(px(dx))).top(px(dy)).opacity(opacity)
}

/// Travel of a panel block entering from a choreography's direction, in px.
const BLOCK_ENTRANCE_PX: f32 = 14.0;

/// `(dx, dy, opacity)` of a panel block: the panel's own staggered reveal
/// ([`PanelCx::reveal`]), cascading further apart with the choreography's
/// stagger and entering from its direction. Neutral: exactly the classic
/// reveal. Settled (progress 1): always in place and opaque.
pub fn block_reveal(panel: &PanelCx, index: usize, choreo: &mandara_core::choreo::Choreography, rtl: bool) -> (f32, f32, f32) {
    let classic = panel.reveal(index);
    if choreo.stagger <= 0.0 && choreo.entrance == mandara_core::choreo::Entrance::Anchor {
        return (0.0, classic.offset, classic.opacity);
    }
    // The same start window as the classic reveal, then the cascade.
    let start = (0.3 + index as f32 * 0.05).min(0.7);
    let t = ((panel.progress() - start) / (1.0 - start)).clamp(0.0, 1.0);
    let t = choreo.cascade(t, index);
    let eased = t * t * (3.0 - 2.0 * t);
    if choreo.entrance == mandara_core::choreo::Entrance::Anchor {
        return (0.0, (1.0 - eased) * 10.0, eased);
    }
    let (dx, dy) = choreo.entrance_offset(eased, (0.0, 1.0), rtl, BLOCK_ENTRANCE_PX);
    (dx, dy, eased)
}

/// A rounded quick-toggle tile (icon + label + optional detail).
pub fn toggle_tile(
    id: &'static str,
    icon_name: &'static str,
    label: impl Into<gpui::SharedString>,
    detail: Option<String>,
    active: bool,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    tile_shape(tile(id, icon_name, label, detail, active, palette, on_click), id, active)
}

/// Corner radius of a tile, `on` of the way from off to on (a little past
/// either while it springs): a pill, squaring off as it goes on.
pub fn tile_radius(on: f32, scale: f32) -> f32 {
    let pill = metrics::tile_h() / 2.0;
    let square = (tokens::LG * scale.max(0.0)).min(pill);
    (pill + (square - pill) * on).clamp(0.0, pill)
}

/// Shapes a [`tile`] in the tile design picked under Themes → Components
/// (`style.tile_design`), once everything else is on it. *Morph* springs
/// its corners only when `active` changes, and what is inside (a press's
/// wave) is clipped to them as they move.
pub fn tile_shape(tile: gpui::Stateful<Div>, id: &'static str, active: bool) -> AnyElement {
    tile_shape_as(crate::style::tile_design(), tile, id, active)
}

/// [`tile_shape`] in `design`.
pub fn tile_shape_as(design: crate::components::TileDesign, tile: gpui::Stateful<Div>, id: &'static str, active: bool) -> AnyElement {
    use crate::components::motion::{Feel, spring};
    if design == crate::components::TileDesign::Classic {
        return tile.into_any_element();
    }
    let scale = crate::style::radius_scale();
    let tile = crate::style::ClipRounded::clip_rounded(tile);
    spring(tile, ElementId::NamedChild(std::sync::Arc::new(id.into()), "morph".into()), if active { 1.0 } else { 0.0 }, Feel::DefaultSpatial, move |el, on| el.rounded(px(tile_radius(on, scale)))).into_any_element()
}

/// The tile itself, for a surface that decorates it before it is shaped
/// ([`tile_shape`]).
pub fn tile(
    id: &'static str,
    icon_name: &'static str,
    label: impl Into<gpui::SharedString>,
    detail: Option<String>,
    active: bool,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    tile_as(crate::style::badge_shape(), id, icon_name, label, detail, active, palette, on_click)
}

/// [`tile`] with its icon on a `badge`.
pub fn tile_as(
    badge: crate::components::BadgeShape,
    id: &'static str,
    icon_name: &'static str,
    label: impl Into<gpui::SharedString>,
    detail: Option<String>,
    active: bool,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    use crate::components::badges;
    let (bg, fg) = if active {
        (palette.primary, palette.on_primary)
    } else {
        (palette.surface_container_high, palette.on_surface)
    };
    let radius = crate::style::radius(tokens::LG);
    // A lit tile's plate is a shade of its own ink; another one is tonal.
    let key = id.strip_prefix(QUICK_SETTING).unwrap_or(id);
    let badge = badges::shape(badge, key).map(|shape| {
        let ink = if active {
            badges::Ink { plate: bg.mix(fg, TILE_PLATE_MIX), glyph: fg }
        } else {
            badges::ink(badge, key, palette.secondary, palette)
        };
        badges::plate(shape, metrics::tile_badge(), ink.plate, icon(icon_name, metrics::tile_badge() * badges::GLYPH_SHARE, ink.glyph))
    });
    let el = div()
        .id(id)
        .flex_1()
        .min_w(px(0.0))
        .h(px(metrics::tile_h()))
        // Less room past the text than before the icon: the detail line
        // (a network or device name) keeps as much width as it can.
        .pad_start(px(if badge.is_some() { tokens::MD - metrics::NUDGE } else { tokens::MD }))
        .pad_end(px(tokens::SM))
        .rounded(px(radius))
        .bg(bg.hsla())
        .hover(move |s| s.bg(bg.mix(fg, alpha::HOVER_FILLED).hsla()))
        .cursor_pointer()
        // Icon then label in reading order (mirrored right to left).
        .row()
        .items_center()
        .gap(px(tokens::SM + metrics::NUDGE));
    // A tile that morphs clips the wave further, to its own moving corners.
    crate::components::ripple::feedback(el, id, radius, fg)
        .map(|el| match badge {
            Some(badge) => el.child(badge),
            None => el.child(icon(icon_name, metrics::TILE_ICON, fg)),
        })
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .min_w(px(0.0))
                .child(div().text_size(px(crate::m3::or(text::body_s(), crate::m3::TITLE_SMALL.px))).font_weight(FontWeight::MEDIUM).text_color(fg.hsla()).truncate().child(label.into()))
                .when_some(detail, |el, d| {
                    el.child(div().text_size(px(text::caption())).text_color(fg.with_alpha(alpha::SECONDARY_TEXT).hsla()).truncate().child(d))
                }),
        )
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// What the ids of quick settings tiles begin with; the rest says which.
const QUICK_SETTING: &str = "qs-";
/// How far a lit tile's icon plate goes from its fill toward its ink.
const TILE_PLATE_MIX: f32 = 0.16;

/// A soft round icon button, shaped in the button design picked under
/// Themes → Components (`style.button_design`).
pub fn icon_button(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    size: f32,
    fg: Color,
    bg: Option<Color>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_bg = bg
        .unwrap_or(fg.with_alpha(0.0))
        .mix(fg, alpha::PRESSED)
        .with_alpha(bg.map(|b| b.alpha()).unwrap_or(alpha::ICON_BUTTON_HOVER_MIN).max(alpha::ICON_BUTTON_HOVER_MIN));
    let id: ElementId = id.into();
    let design = crate::style::button_design();
    let el = div().id(id.clone()).size(px(size)).flex_none();
    let el = if design == crate::components::ButtonDesign::Classic {
        el.rounded_full().when_some(bg, |el, bg| crate::components::glass::Lit::lit(el.bg(bg.hsla()), px(size / 2.0))).hover(move |s| s.bg(hover_bg.hsla()))
    } else {
        crate::components::buttons::dress(el, id.clone(), size, true, crate::components::buttons::Ink { bg, hover: hover_bg, outline: None }, design, None)
    };
    crate::components::ripple::feedback(el, id, crate::components::buttons::clip_radius(design, size, true), fg)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(icon(icon_name, size * metrics::icon_button_glyph(), fg))
        // A right press on a button stays there: a row's or overlay's own
        // right-click action (restore, dismiss) must not fire through it.
        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// A horizontal slider ([`crate::slider`], the standard size). A press
/// jumps to the value under the pointer and drags until release, even
/// outside the track; while held it draws your value, not the owner's
/// echoes ([`crate::slider_model`]). `on_change` writes a value (`0..=1`)
/// and returns the write's completion (`None` for a local value set at
/// once, or nothing). In right-to-left languages it fills from the right.
pub fn slider<R: crate::slider_model::IntoWrite>(
    id: impl Into<ElementId>,
    value: f32,
    palette: &MandaraPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static,
) -> impl IntoElement {
    crate::slider::slider(id.into(), value, crate::slider::Size::Standard, crate::slider::Look::default(), palette, on_change)
}

/// [`slider`] with a value bubble above the handle while it is held,
/// showing `label` of the value (`0..=1`).
pub fn slider_with_label<R: crate::slider_model::IntoWrite>(
    id: impl Into<ElementId>,
    value: f32,
    palette: &MandaraPalette,
    label: impl Fn(f32) -> gpui::SharedString + 'static,
    on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static,
) -> impl IntoElement {
    let look = crate::slider::Look { label: Some(std::rc::Rc::new(label)), ..Default::default() };
    crate::slider::slider(id.into(), value, crate::slider::Size::Standard, look, palette, on_change)
}

/// A list row with leading icon, title/subtitle and trailing content. The
/// list passes it through [`crate::components::lists::item`].
pub fn list_row(
    id: impl Into<ElementId>,
    leading: impl IntoElement,
    title: impl Into<gpui::SharedString>,
    subtitle: Option<String>,
    trailing: Option<AnyElement>,
    highlighted: bool,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let bg = if highlighted { palette.primary.with_alpha(alpha::SELECTED) } else { palette.on_surface.with_alpha(0.0) };
    let hover = palette.on_surface.with_alpha(alpha::HOVER);
    let id: ElementId = id.into();
    let radius = crate::components::lists::radius(crate::style::radius(tokens::MD + metrics::NUDGE));
    crate::components::ripple::feedback(div().id(id.clone()), id, radius, palette.on_surface)
        .h(px(metrics::row_h()))
        .px(px(tokens::MD))
        .rounded(px(radius))
        .bg(bg.hsla())
        .hover(move |s| if highlighted { s } else { s.bg(hover.hsla()) })
        .cursor_pointer()
        .row()
        .items_center()
        .gap(px(tokens::MD))
        .child(leading)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .map(|el| {
                    if crate::m3::on() {
                        return el
                            .child(crate::m3::line(title, crate::m3::BODY_LARGE, palette.on_surface))
                            .when_some(subtitle, |el, s| el.child(crate::m3::line(s, crate::m3::BODY_MEDIUM, palette.on_surface_variant)));
                    }
                    el.child(div().text_size(px(text::body())).truncate().child(title.into())).when_some(subtitle, |el, s| {
                        el.child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).truncate().child(s))
                    })
                }),
        )
        .when_some(trailing, |el, t| el.child(t))
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// Formats seconds as `m:ss` / `h:mm:ss`.
pub fn format_duration(secs: u64) -> String {
    let (h, m, s) = (secs / SECS_PER_HOUR, (secs / SECS_PER_MIN) % SECS_PER_MIN, secs % SECS_PER_MIN);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Truncates to `max` chars with an ellipsis.
pub fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>().trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::motion::Preset;
    use mandara_core::choreo::Choreography;

    fn choreo_of(preset: Preset) -> Choreography {
        let mut m = mandara_config::MotionConfig::default();
        preset.apply(&mut m);
        crate::style::choreography(&m)
    }

    #[test]
    fn panel_blocks_keep_the_classic_reveal_without_a_choreography() {
        let panel = PanelCx::new();
        for p in [0.0, 0.35, 0.6, 0.9, 1.0] {
            panel.set_progress(p);
            for i in 0..10 {
                let r = panel.reveal(i);
                assert_eq!(block_reveal(&panel, i, &Choreography::NEUTRAL, false), (0.0, r.offset, r.opacity));
                // A spring-only choreography (stretch) changes no block.
                assert_eq!(block_reveal(&panel, i, &choreo_of(Preset::Magnetic), false), (0.0, r.offset, r.opacity));
            }
        }
    }

    #[test]
    fn every_preset_settles_blocks_panels_and_shapes_at_rest() {
        for preset in Preset::ALL {
            let c = choreo_of(preset);
            let panel = PanelCx::new();
            panel.set_progress(1.0);
            for i in 0..12 {
                assert_eq!(block_reveal(&panel, i, &c, true), (0.0, 0.0, 1.0), "{preset:?} block {i}");
            }
            for (vertical, right, bottom) in [(false, false, false), (false, false, true), (true, false, false), (true, true, false)] {
                assert_eq!(crate::shell::panel_content_offset(&c, 1.0, vertical, right, bottom, false), (0.0, 0.0), "{preset:?}");
                let rect = (100.0, 30.0, 360.0, 420.0);
                assert_eq!(crate::shell::pour(&c, rect, [0.0; 4], vertical, right, bottom), rect, "{preset:?} rests unstretched");
                // Pouring, the shape only grows, along its own axis.
                let (x, y, w, h) = crate::shell::pour(&c, rect, [0.0, 0.0, 2000.0, 2000.0], vertical, right, bottom);
                assert!(w >= rect.2 && h >= rect.3 && (vertical || w == rect.2) && (!vertical || h == rect.3));
                assert!(x <= rect.0 && y <= rect.1);
            }
        }
    }

    #[test]
    fn choreographed_blocks_cascade_from_their_entrance() {
        let panel = PanelCx::new();
        panel.set_progress(0.6);
        let tide = choreo_of(Preset::Tide);
        let (_, dy0, a0) = block_reveal(&panel, 0, &tide, false);
        let (_, dy4, a4) = block_reveal(&panel, 4, &tide, false);
        assert!(dy0 >= 0.0 && dy4 > dy0 && a4 < a0, "rising, later blocks further behind");
        let sweep = choreo_of(Preset::Lighthouse);
        assert!(block_reveal(&panel, 2, &sweep, false).0 < 0.0 && block_reveal(&panel, 2, &sweep, true).0 > 0.0, "sweeps from the reading side");
        // Intensity scales the choreography; zero turns it off.
        let mut m = mandara_config::MotionConfig::default();
        Preset::Tide.apply(&mut m);
        m.intensity = 0.0;
        let off = crate::style::choreography(&m);
        assert_eq!((off.stagger, off.stretch, off.parallax), (0.0, 0.0, 0.0));
    }

    #[test]
    fn durations_and_ellipsis() {
        assert_eq!(format_duration(65), "1:05");
        assert_eq!(format_duration(3725), "1:02:05");
        assert_eq!(ellipsize("Harbor-Main-5GHz", 8), "Harbor-…");
        assert_eq!(ellipsize("short", 8), "short");
    }
}
