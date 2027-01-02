//! Studio → Themes: what everything is made of (`style.language`), at the
//! top of the page. Each language is a card with a small bar and panel drawn
//! in it over your wallpaper, in your theme; the one in use has its own
//! settings under it.

use std::path::PathBuf;

use gpui::{AnyElement, ClickEvent, Context, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, StyledImage as _, div, img, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_config::desktop::DesignLanguage;
use mandara_core::ToGpui;
use mandara_i18n::{t, tk, tr};
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::bidi::Bidi as _;
use mandara_ui::glass::{self, Behind, Stage};
use mandara_ui::state::update_config;

use super::fold::FoldHead;
use super::themes_page::section_head;
use super::{StudioView, component_designs, grid};
use crate::registry::{self, desktop_settings::GLASS};
use crate::tokens::*;

/// The setting this is the picker of.
pub(super) const PATH: &str = "/style/language";

/// A card: from this width on they stand beside each other.
const CARDS: CardGrid = CardGrid { min_w: 250.0, max_w: 560.0, gap: SPACE_12_PX };
/// The scene of a card, and what stands in it.
const SCENE_H_PX: f32 = 168.0;
const SCENE_PAD_PX: f32 = SPACE_12_PX;
const BAR_H_PX: f32 = DIM_22_PX;
const PANEL_MAX_W_PX: f32 = 260.0;
const LINE_H_PX: f32 = 6.0;
const TRACK_H_PX: f32 = DIM_14_PX;
const SWITCH: (f32, f32) = (DIM_34_PX, DIM_20_PX);
const KNOB_PX: f32 = DIM_14_PX;
const BUTTON_H_PX: f32 = DIM_22_PX;
/// Gradients: across a switch, and over a scene without a wallpaper.
const HORIZONTAL_DEG: f32 = 90.0;
const DIAGONAL_DEG: f32 = 135.0;
/// How far the scene's slider is filled.
const LEVEL: f32 = 0.58;

/// A language's name and line, in the order of [`DesignLanguage::ALL`].
const LANGUAGES: [(&str, &str); DesignLanguage::ALL.len()] = [
    ("Mandara", tk("Solid, softly lit surfaces with a fine edge. Your theme, designs and looks, as they are")),
    (tk("Liquid glass"), tk("Clear glass over your wallpaper. Its rim bends and lights what is behind it, and controls flow like drops")),
    (tk("Material 3"), tk("Tonal surfaces without edges, large round shapes, and controls that change shape when you press them")),
];

/// What `language` is called.
pub(super) fn name(language: DesignLanguage) -> &'static str {
    DesignLanguage::ALL.into_iter().zip(LANGUAGES).find(|(l, _)| *l == language).map_or("", |(_, (name, _))| name)
}

impl StudioView {
    /// The languages, and the settings of the one in use.
    pub(super) fn design_languages(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let display = mandara_ui::fonts::fonts(cx).display.clone();
        let wallpaper = self.wallpaper_thumb_now(cfg, cx);
        let behind = glass::anywhere(p, cx);
        let fit = grid::fit(self.page.column_w, CARDS).at_most(DesignLanguage::ALL.len());
        let cards = DesignLanguage::ALL.into_iter().zip(LANGUAGES).enumerate().map(|(i, (language, (name, line)))| {
            let on = cfg.style.language == language;
            let scene = match language {
                DesignLanguage::LiquidGlass => glass_scene(behind.as_ref(), wallpaper.as_ref(), p),
                DesignLanguage::Material => material_scene(wallpaper.as_ref(), p),
                DesignLanguage::Mandara => mandara_scene(wallpaper.as_ref(), p),
            };
            div()
                .id(("design-language", i))
                .rounded(px(RADIUS_18_PX))
                .p(px(SPACE_10_PX))
                .row()
                .flex_col()
                .gap(px(SPACE_10_PX))
                .cursor_pointer()
                .bg(if on { p.primary.with_alpha(ALPHA_12).hsla() } else { p.surface_container.hsla() })
                .border_2()
                .border_color(if on { p.primary.hsla() } else { gpui::transparent_black() })
                .hover(|s| s.bg(p.primary.with_alpha(ALPHA_8).hsla()))
                .role(gpui::Role::RadioButton)
                .aria_selected(on)
                .aria_label(tr(name))
                .map(|el| super::keyboard::key_target(el, p))
                .child(scene)
                .children(component_designs::caption(tr(name), tr(line), on, p))
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| update_config(cx, move |c| c.style.language = language)))
                .into_any_element()
        });
        let cards = fit.render(cards.collect::<Vec<_>>());
        let group = match cfg.style.language {
            DesignLanguage::LiquidGlass => Some(GLASS),
            DesignLanguage::Mandara | DesignLanguage::Material => None,
        };
        let settings = group.map(|group| {
            let head = FoldHead { title: tr(group).into(), preview: t("What is made of it, and how clear it is").to_string(), badge: None, trailing: None, segments: true, closed: true };
            self.fold(group, head, p, cx, |this, cx| {
                let rows: Vec<_> = registry::settings().iter().filter(|s| s.group == group).collect();
                this.setting_rows(&rows, this.page.column_w - 2.0 * SPACE_18_PX, Some(1), cfg, p, cx).into_any_element()
            })
        });
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_14_PX))
            .child(section_head(t("Design language"), t("What everything Mandara draws is made of. Switching back leaves your other choices as they were"), Vec::new(), display, p))
            .child(cards)
            .children(settings)
            .into_any_element()
    }
}

/// The room a scene stands in, over `wallpaper` or a wash of the theme.
fn room(wallpaper: Option<&PathBuf>, p: &MandaraPalette) -> Div {
    div()
        .relative()
        .h(px(SCENE_H_PX))
        .rounded(px(RADIUS_14_PX))
        .overflow_hidden()
        .bg(mandara_core::oklab_gradient(DIAGONAL_DEG, p.surface_dim, p.surface_dim.mix(p.primary, ALPHA_35)))
        .when_some(wallpaper, |el, wallpaper| el.child(img(wallpaper.clone()).absolute().inset_0().size_full().rounded(px(RADIUS_14_PX)).object_fit(gpui::ObjectFit::Cover)))
}

/// A bar above a panel, filling a [`room`].
fn arranged(bar: Div, panel: Div) -> Div {
    div().absolute().inset_0().p(px(SCENE_PAD_PX)).flex().flex_col().gap(px(SPACE_10_PX)).child(bar).child(div().flex_1().flex().justify_center().child(panel.h_full().w_full().max_w(px(PANEL_MAX_W_PX))))
}

/// What is on the bar: the workspaces, and the status dots.
fn bar_items(p: &MandaraPalette) -> [Div; 2] {
    let dot = |c: Color, w: f32| div().w(px(w)).h(px(SPACE_8_PX)).rounded_full().bg(c.hsla());
    let quiet = p.on_surface.with_alpha(ALPHA_45);
    let group = || div().row().items_center().gap(px(SPACE_5_PX));
    [group().child(dot(p.primary, DIM_20_PX)).child(dot(quiet, SPACE_8_PX)).child(dot(quiet, SPACE_8_PX)), group().child(dot(quiet, DIM_14_PX)).child(dot(quiet, SPACE_8_PX)).child(dot(p.tertiary, SPACE_8_PX))]
}

fn bar(p: &MandaraPalette) -> Div {
    div().relative().flex_none().h(px(BAR_H_PX)).px(px(SPACE_10_PX)).row().items_center().justify_between().children(bar_items(p))
}

/// Two lines of text, drawn as strokes.
fn lines(p: &MandaraPalette) -> Div {
    let line = |w: f32, alpha: f32| div().w(px(w)).h(px(LINE_H_PX)).rounded_full().bg(p.on_surface.with_alpha(alpha).hsla());
    div().row().flex_col().cross_start().gap(px(SPACE_5_PX)).child(line(DIM_64_PX, ALPHA_80)).child(line(DIM_48_PX, ALPHA_40))
}

/// The panel's own layout: a switch beside its name, a slider, two buttons.
fn panel(p: &MandaraPalette, switch: Div, slider: Div, buttons: [Div; 2]) -> Div {
    div()
        .relative()
        .p(px(SPACE_12_PX))
        .flex()
        .flex_col()
        .justify_between()
        .child(div().row().items_center().justify_between().child(lines(p)).child(switch.flex_none()))
        .child(slider)
        .child(div().row().gap(px(SPACE_8_PX)).children(buttons.map(|button| button.flex_1().h(px(BUTTON_H_PX)))))
}

fn mandara_scene(wallpaper: Option<&PathBuf>, p: &MandaraPalette) -> Div {
    // Lit as it is when Mandara's own language is in use.
    let lit = mandara_ui::style::material().then(|| {
        let mut lit = p.clone();
        lit.rederive_accents();
        lit
    });
    let p = lit.as_ref().unwrap_or(p);
    let body = mandara_ui::shell::frame_color(p).hsla();
    let edge = mandara_ui::plugins::panel_fx::surface_edge(p, 1.0).hsla();
    let accent = mandara_core::oklab_gradient(HORIZONTAL_DEG, p.accent_gradient_start, p.accent_gradient_end);
    let switch = div().w(px(SWITCH.0)).h(px(SWITCH.1)).p(px(SPACE_3_PX)).rounded_full().bg(accent).row().justify_end().child(div().size(px(KNOB_PX)).rounded_full().bg(p.on_primary.hsla()));
    let slider = div()
        .h(px(TRACK_H_PX))
        .row()
        .items_center()
        .gap(px(SPACE_3_PX))
        .child(div().w(gpui::relative(LEVEL)).h_full().rounded_full().bg(accent))
        .child(div().w(px(SPACE_3_PX)).h(px(DIM_20_PX)).flex_none().rounded_full().bg(p.primary.hsla()))
        .child(div().flex_1().h_full().rounded_full().bg(p.surface_container_high.hsla()));
    let button = |fill: Color| div().rounded_full().bg(fill.hsla());
    room(wallpaper, p).child(arranged(
        bar(p).rounded_full().bg(body).border_1().border_color(edge),
        panel(p, switch, slider, [button(p.primary), button(p.surface_container_high)]).rounded(px(RADIUS_16_PX)).bg(body).border_1().border_color(edge),
    ))
}

/// Material's tones and shapes: a toolbar, a sheet with extra large corners,
/// and a selected button that is no longer round.
fn material_scene(wallpaper: Option<&PathBuf>, p: &MandaraPalette) -> Div {
    use mandara_ui::components::tonal::Tonal;
    let p = &p.in_material();
    let roles = Tonal::of(p);
    let body = p.surface_base.hsla();
    let switch = div().w(px(SWITCH.0)).h(px(SWITCH.1)).p(px(SPACE_3_PX)).rounded_full().bg(p.primary.hsla()).row().justify_end().child(div().size(px(KNOB_PX)).rounded_full().bg(p.on_primary.hsla()));
    let slider = div()
        .h(px(TRACK_H_PX))
        .row()
        .items_center()
        .gap(px(SPACE_4_PX))
        .child(div().w(gpui::relative(LEVEL)).h_full().rounded_full().bg(p.primary.hsla()))
        .child(div().w(px(SPACE_3_PX)).h(px(DIM_24_PX)).flex_none().rounded_full().bg(p.primary.hsla()))
        .child(div().flex_1().h_full().rounded_full().bg(roles.secondary_container.hsla()));
    let buttons = [div().rounded_full().bg(p.primary.hsla()), div().rounded(px(SPACE_6_PX)).bg(roles.secondary_container.hsla())];
    room(wallpaper, p).child(arranged(bar(p).rounded_full().bg(body), panel(p, switch, slider, buttons).rounded(px(RADIUS_22_PX)).bg(body)))
}

/// Made of the glass itself, once there is a wallpaper to see through it.
fn glass_scene(behind: Option<&Behind>, wallpaper: Option<&PathBuf>, p: &MandaraPalette) -> Div {
    let Some(behind) = behind else {
        // (Nothing of a pane to show: its veil and lit rim.)
        let p = &glass::on_glass(p.clone());
        let clear = |el: Div| el.bg(p.surface_container_high.hsla()).border_1().border_color(p.on_surface.with_alpha(ALPHA_45).hsla());
        return room(wallpaper, p).child(arranged(clear(bar(p).rounded_full()), clear(glass_panel(p).rounded(px(RADIUS_20_PX)))));
    };
    let stage = Stage::default();
    let behind = behind.clone().staged(&stage);
    let p = &glass::on_glass(p.clone());
    div().relative().h(px(SCENE_H_PX)).rounded(px(RADIUS_14_PX)).overflow_hidden().child(behind.picture(RADIUS_14_PX)).child(arranged(
        div().relative().flex_none().h(px(BAR_H_PX)).child(behind.pane(px(BAR_H_PX / 2.0))).child(bar(p)),
        div().relative().child(behind.pane(px(RADIUS_20_PX))).child(glass_panel(p).size_full()),
    ))
}

/// What lies on glass: clear tracks, and knobs as bright as drops.
fn glass_panel(p: &MandaraPalette) -> Div {
    let knob = |w: f32, h: f32| div().w(px(w)).h(px(h)).flex_none().rounded_full().bg(gpui::white()).shadow_sm();
    let switch = div().w(px(SWITCH.0)).h(px(SWITCH.1)).p(px(SPACE_3_PX)).rounded_full().bg(p.primary.hsla()).row().justify_end().child(knob(KNOB_PX + SPACE_4_PX, KNOB_PX));
    let slider = div()
        .relative()
        .h(px(TRACK_H_PX))
        .row()
        .items_center()
        .child(div().w(gpui::relative(LEVEL)).h(px(LINE_H_PX)).rounded_full().bg(p.primary.hsla()))
        .child(knob(DIM_24_PX, TRACK_H_PX))
        .child(div().flex_1().h(px(LINE_H_PX)).rounded_full().bg(p.surface_container_high.hsla()));
    let button = |fill: Color| div().rounded_full().bg(fill.hsla()).border_1().border_color(p.on_surface.with_alpha(ALPHA_25).hsla());
    panel(p, switch, slider, [button(p.primary), button(p.surface_container_high)])
}
