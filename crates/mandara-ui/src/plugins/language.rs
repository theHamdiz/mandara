//! Language switcher: the interface language as a compact chip in the bar;
//! the panel shows the current language in its own script and every
//! supported language to switch to instantly, plus the keyboard layout.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, size};
use mandara_config::Locale;
use mandara_core::ToGpui;
use mandara_i18n::{Lang, t, tf};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_theme::MandaraPalette;
use serde_json::json;

use super::{domain_view, model_view};
use crate::components::glass::Lit as _;
use crate::bidi::Bidi as _;
use crate::hub::Domains;
use crate::progress_fill as fill;
use super::panel_fx::ANGLE_DIAGONAL_DEG;
use crate::fonts::fonts;
use crate::hub::hub;
use crate::icons::icon;
use crate::kit::{reveal_box, text, tokens};
use crate::state::{config, update_config};

pub const ID: &str = "language";

// Language options.
const OPTION_H_PX: f32 = 52.0;
const OPTION_PAD_X_PX: f32 = 12.0;
const OPTION_RADIUS: (f32, f32) = (14.0, crate::m3::CORNER_L);
const OPTION_GAP_PX: f32 = 10.0;
const OPTION_BADGE_PX: f32 = 30.0;
const OPTION_BADGE_RADIUS_PX: f32 = 10.0;
/// Selected / idle / hover fills and the selected outline.
const SELECTED_ALPHA: f32 = 0.14;
const IDLE_ALPHA: f32 = 0.04;
const HOVER_ALPHA: f32 = 0.10;
const OUTLINE_ALPHA: f32 = 0.55;
const CHECK_PX: f32 = 15.0;
/// Bar chip.
const BAR_GAP_PX: f32 = 5.0;
const BAR_ICON_PX: f32 = 15.0;
const BADGE_TEXT_PX: f32 = 10.5;
// Hero card.
fn hero_radius_px() -> f32 {
    crate::m3::or(18.0, 28.0)
}
const HERO_PAD_PX: f32 = 16.0;
const HERO_GAP_PX: f32 = 14.0;
const HERO_FILL: (f32, f32) = (0.22, 0.14);
const HERO_BADGE_PX: f32 = 54.0;
const HERO_BADGE_RADIUS_PX: f32 = 16.0;
const HERO_BADGE_TEXT_PX: f32 = 20.0;
const HERO_SAMPLE_PX: f32 = 22.0;
const HERO_TEXT_GAP_PX: f32 = 2.0;
const RTL_PILL_PAD_X_PX: f32 = 8.0;
const RTL_PILL_H_PX: f32 = 22.0;
const RTL_PILL_ALPHA: f32 = 0.08;
/// Language grid columns.
const GRID_COLS: u16 = 2;
// Keyboard row.
const KB_RADIUS_PX: f32 = 14.0;
const KB_PAD_X_PX: f32 = 12.0;
const KB_H_PX: f32 = 48.0;
const KB_GAP_PX: f32 = 10.0;
const KB_ICON_PX: f32 = 16.0;
const KB_BUTTON_H_PX: f32 = 30.0;
const HEADER_ICON_PX: f32 = 17.0;
// Panel height: padding, header row, hero, one option row stride (option +
// gap), the formula's trim of the extra row, and the keyboard row stride.
const PANEL_W_PX: f32 = 400.0;
/// The room a panel leaves free above and below it.
const SCREEN_MARGIN_PX: f32 = 96.0;
const INITIAL_H_PX: f32 = 560.0;
/// Which of the panel's blocks the languages are: after its head and hero.
const LANGUAGES_BLOCK: usize = 2;
fn header_row_px() -> f32 {
    crate::m3::or(24.0, 46.0)
}
const HERO_H_PX: f32 = 86.0;
const OPTION_STRIDE_PX: f32 = 60.0;
const GRID_TRIM_PX: f32 = 44.0;
const KB_STRIDE_PX: f32 = 60.0;

/// A short badge for the bar: the code, or the script's own glyphs where
/// that reads better.
fn badge(lang: Lang) -> &'static str {
    match lang {
        Lang::Ar => "ع",
        Lang::Zh => "中",
        Lang::Ja => "日",
        Lang::Hi => "हि",
        Lang::Ru => "RU",
        Lang::En => "EN",
        Lang::Es => "ES",
        Lang::Fr => "FR",
        Lang::De => "DE",
        Lang::Tr => "TR",
        Lang::Id => "ID",
        Lang::Fa => "FA",
        Lang::Ko => "KO",
        Lang::Ur => "UR",
        Lang::Bn => "BN",
        Lang::Pt => "PT",
        Lang::Mr => "म",
        Lang::Vi => "VI",
        Lang::Te => "తె",
        Lang::Sw => "SW",
        Lang::It => "IT",
    }
}

fn set(locale: Locale, cx: &mut gpui::App) {
    update_config(cx, |c| c.general.locale = locale);
}

#[allow(clippy::too_many_arguments)]
fn option(id: impl Into<gpui::ElementId>, lang: Lang, label_native: String, label_sub: String, selected: bool, locale: Locale, palette: &MandaraPalette, arabic_font: gpui::SharedString, status: (fill::Visual, Option<String>)) -> AnyElement {
    let rtl = lang.is_rtl();
    // The option's own background follows its language pack's download:
    // filling, red with the reason (a click retries), green with a check.
    let (visual, line) = status;
    let failed = visual.tone == fill::Tone::Error;
    let label_sub = line.unwrap_or(label_sub);
    let corner = fill::check_badge(&visual, palette).or_else(|| selected.then(|| icon("check", CHECK_PX, palette.primary).into_any_element()));
    let material = crate::m3::on();
    let tone = if selected { crate::m3::Tone::secondary_container(palette) } else { crate::m3::Tone::surface(palette) };
    let (idle, hover) = if material {
        (tone.bg, tone.hovered())
    } else {
        (if selected { palette.primary.with_alpha(SELECTED_ALPHA) } else { palette.on_surface.with_alpha(IDLE_ALPHA) }, palette.primary.with_alpha(HOVER_ALPHA))
    };
    let quiet = if material && selected { tone.fg } else { palette.on_surface_variant };
    crate::style::ClipRounded::clip_rounded(div().id(id))
        .relative()
        .children(fill::layer(&visual, crate::bidi::rtl(), palette))
        .h(px(OPTION_H_PX))
        .px(px(OPTION_PAD_X_PX))
        .rounded(px(crate::style::radius(crate::m3::or(OPTION_RADIUS.0, OPTION_RADIUS.1))))
        .row()
        .items_center()
        .gap(px(OPTION_GAP_PX))
        .cursor_pointer()
        .bg(fill::base(&visual, idle, palette.surface_container_high).hsla())
        .when(material, |el| el.text_color(tone.fg.hsla()))
        .when(selected && !material, |el| el.border_1().border_color(palette.primary.with_alpha(OUTLINE_ALPHA).hsla()))
        .hover(move |s| s.bg(hover.hsla()))
        .child(
            div()
                .size(px(OPTION_BADGE_PX))
                .flex_none()
                .rounded(px(crate::style::radius(OPTION_BADGE_RADIUS_PX)))
                .flex()
                .items_center()
                .justify_center()
                .bg(if selected { palette.primary } else if material { crate::m3::Tone::surface_highest(palette).bg } else { palette.surface_container_high }.hsla())
                .text_color(if selected { palette.on_primary.hsla() } else { palette.on_surface_variant.hsla() })
                .text_size(px(text::body_s()))
                .font_weight(FontWeight::BOLD)
                .when(rtl, |el| el.font_family(arabic_font.clone()))
                .child(badge(lang)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(div().text_size(px(text::body())).font_weight(FontWeight::MEDIUM).truncate().when(rtl, |el| el.font_family(arabic_font.clone())).child(label_native))
                .child(div().text_size(px(text::label())).font_features(crate::fonts::tabular_nums()).text_color(if failed { palette.urgent_coral.hsla() } else { quiet.hsla() }).truncate().child(label_sub)),
        )
        .children(corner)
        .on_click(move |_, _, cx| {
            if failed {
                mandara_services::self_update::langpacks::retry(lang);
            }
            set(locale, cx)
        })
        .into_any_element()
}

/// Register the language switcher with lazy views and shared pack-download feedback.
pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(ID, mandara_i18n::tk("Language"), mandara_i18n::tk("Switch the interface language instantly"), Some(Zone::Right)),
        |window, cx, panel_cx| {
            let bar = model_view(
                None,
                |palette, _, cx| {
                    let lang = config(cx).read(cx).get().general.locale.lang();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(BAR_GAP_PX))
                        .child(icon("globe", crate::style::bar_icon(BAR_ICON_PX), palette.on_surface))
                        .child(
                            div()
                                .text_size(px(BADGE_TEXT_PX))
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.on_surface_variant.hsla())
                                .when(lang.is_rtl(), |el| el.font_family(fonts(cx).arabic.clone()))
                                .child(badge(lang)),
                        )
                        .into_any_element()
                },
                window,
                cx,
            );
            let p = panel_cx.clone();
            let size_cell = Rc::new(Cell::new(size(px(PANEL_W_PX), px(INITIAL_H_PX))));
            let sc = size_cell.clone();
            let fills: Rc<RefCell<fill::LanguageFills>> = Rc::default();
            let panel = domain_view(Domains::KEYBOARD,
                None,
                move |palette, window, cx| {
                    let locale = config(cx).read(cx).get().general.locale;
                    let current = locale.lang();
                    let system = Lang::from_env();
                    let arabic = fonts(cx).arabic.clone();
                    let layout: gpui::SharedString = hub(cx).read(cx).keyboard_layout.clone().into();
                    let rtl = current.is_rtl();

                    // Hero: the current language, in itself.
                    let hero = div()
                        .rounded(px(crate::style::radius(hero_radius_px())))
                        .p(px(HERO_PAD_PX))
                        .row()
                        .items_center()
                        .gap(px(HERO_GAP_PX))
                        .map(|el| {
                            if crate::m3::on() {
                                let tone = crate::m3::Tone::primary_container(palette);
                                return el.bg(tone.bg.hsla()).text_color(tone.fg.hsla());
                            }
                            el.bg(mandara_core::oklab_gradient(ANGLE_DIAGONAL_DEG, palette.primary.with_alpha(HERO_FILL.0), palette.tertiary.with_alpha(HERO_FILL.1)))
                        })
                        .child(
                            div()
                                .size(px(HERO_BADGE_PX))
                                .flex_none()
                                .rounded(px(crate::style::radius(HERO_BADGE_RADIUS_PX)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(palette.primary.hsla())
                                .text_color(palette.on_primary.hsla())
                                .text_size(px(HERO_BADGE_TEXT_PX))
                                .font_weight(FontWeight::BOLD)
                                .when(rtl, |el| el.font_family(arabic.clone()))
                                .child(badge(current)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(HERO_TEXT_GAP_PX))
                                .child(div().text_size(px(HERO_SAMPLE_PX)).font_weight(FontWeight::SEMIBOLD).when(rtl, |el| el.font_family(arabic.clone())).child(current.sample()))
                                .child(
                                    div()
                                        .text_size(px(text::body_s()))
                                        .text_color(palette.on_surface_variant.hsla())
                                        .child(if locale == Locale::Auto { tf("{language} · follows your desktop", &[("language", &current.native_name())]) } else { format!("{} · {}", current.native_name(), mandara_i18n::tr(current.english_name())) }),
                                ),
                        )
                        .when(rtl, |el| el.child(div().px(px(RTL_PILL_PAD_X_PX)).h(px(RTL_PILL_H_PX)).rounded_full().row().items_center().bg(palette.on_surface.with_alpha(RTL_PILL_ALPHA).hsla()).text_size(px(BADGE_TEXT_PX)).font_weight(FontWeight::BOLD).child(t("RTL"))));

                    // Every language, two columns; System first. Each option
                    // shows its pack's download.
                    let reduce = config(cx).read(cx).get().motion.reduced(mandara_core::spring::system_reduced_motion());
                    let mut wake: Option<Duration> = None;
                    let status = fills.borrow_mut().frame(reduce, window, |after| wake = Some(wake.map_or(after, |w| w.min(after))));
                    if let Some(after) = wake {
                        super::panel_fx::redraw_in(after, window, cx);
                    }
                    let status_of = |lang: Lang| status.get(&lang).cloned().unwrap_or((fill::IDLE, None));
                    let mut options = vec![option(
                        "lang-opt-auto",
                        system,
                        t("System").into(),
                        system.native_name().into(),
                        locale == Locale::Auto,
                        Locale::Auto,
                        palette,
                        arabic.clone(),
                        if locale == Locale::Auto { status_of(system) } else { (fill::IDLE, None) },
                    )];
                    for (i, lang) in Lang::ALL.into_iter().enumerate() {
                        let l = Locale::from_lang(lang);
                        options.push(option(("lang-opt", i), lang, lang.native_name().into(), mandara_i18n::tr(lang.english_name()), locale == l, l, palette, arabic.clone(), status_of(lang)));
                    }
                    let grid = div().id("lang-options").flex_1().min_h_0().overflow_y_scroll().child(div().grid().grid_cols(GRID_COLS).gap(px(tokens::SM)).children(crate::bidi::grid_cells(options, usize::from(GRID_COLS), || div().into_any_element())));

                    // Keyboard layout (when the compositor reports it).
                    let keyboard = (!layout.is_empty()).then(|| {
                        div()
                            .rounded(px(crate::style::radius(KB_RADIUS_PX)))
                            .px(px(KB_PAD_X_PX))
                            .h(px(KB_H_PX))
                            .row()
                            .items_center()
                            .gap(px(KB_GAP_PX))
                            .flex_none()
                            .bg(if crate::m3::on() { crate::m3::Tone::surface(palette).bg } else { palette.on_surface.with_alpha(IDLE_ALPHA) }.hsla())
                            .child(icon("keyboard", KB_ICON_PX, palette.on_surface_variant))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(t("Keyboard layout")))
                                    .child(div().text_size(px(text::body())).font_weight(FontWeight::MEDIUM).truncate().child(layout.clone())),
                            )
                            .child(
                                div()
                                    .id("lang-next-layout")
                                    .h(px(KB_BUTTON_H_PX))
                                    .px(px(KB_PAD_X_PX))
                                    .rounded_full()
                                    .row()
                                    .items_center()
                                    .cursor_pointer()
                                    .bg(palette.surface_container_high.hsla())
                                    .text_size(px(text::body_s()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .hover(|s| s.bg(palette.primary.with_alpha(SELECTED_ALPHA).hsla()))
                                    .lit_button(KB_BUTTON_H_PX)
                                    .child(t("Switch"))
                                    .on_click(|_, _, cx| {
                                        if let Some(b) = hub(cx).read(cx).compositor.clone() {
                                            let _ = b.switch_keyboard_layout();
                                        }
                                    }),
                            )
                    });

                    let header = if crate::m3::on() { crate::m3::top_bar(t("Language"), Some(t("Applies instantly").into()), None, palette) } else { div()
                        .row()
                        .items_center()
                        .gap(px(tokens::SM))
                        .child(icon("globe", HEADER_ICON_PX, palette.primary))
                        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t("Language")))
                        .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(t("Applies instantly"))) };
                    let rows = 1 + (Lang::ALL.len() + 1).div_ceil(2);
                    let h = tokens::LG * 2.0 + header_row_px() + tokens::MD + HERO_H_PX + tokens::MD + rows as f32 * OPTION_STRIDE_PX - GRID_TRIM_PX
                        + if layout.is_empty() { 0.0 } else { KB_STRIDE_PX };
                    // A low screen scrolls the languages.
                    let h = h.min(f32::from(window.viewport_size().height) - SCREEN_MARGIN_PX);
                    sc.set(size(px(PANEL_W_PX), px(h)));
                    let blocks: Vec<AnyElement> = [Some(header.into_any_element()), Some(hero.into_any_element()), Some(grid.into_any_element()), keyboard.map(|k| k.into_any_element())].into_iter().flatten().collect();
                    div()
                        .size_full()
                        .p(px(tokens::LG))
                        .flex()
                        .flex_col()
                        .gap(px(tokens::MD))
                        .children(blocks.into_iter().enumerate().map(|(i, b)| {
                            // The languages give way and scroll.
                            let block = reveal_box(&p, i);
                            if i == LANGUAGES_BLOCK { block.flex_1().min_h_0().flex().flex_col() } else { block.flex_none() }.child(b)
                        }))
                        .into_any_element()
                },
                window,
                cx,
            );
            PluginInstance { bar: Some(bar), panel: Some(PanelSpec { view: panel, size: size_cell }), ..PluginInstance::empty() }
        },
    );
    r.command(
        ID,
        CommandSpec::new("language set", mandara_i18n::tk("Set the interface language (auto or an ISO code: en, ar, es, fr, de, tr, ru, hi, zh, ja)"), |a, cx| {
            let code = a.get(0).ok_or("expected a language code")?;
            let locale = if code == "auto" { Locale::Auto } else { Locale::from_lang(Lang::from_code(code).ok_or_else(|| format!("unsupported language {code:?}"))?) };
            set(locale, cx);
            Ok(json!({ "language": locale.lang().code(), "auto": locale == Locale::Auto }))
        })
        .arg(ArgSpec::required("code", ArgKind::String, mandara_i18n::tk("auto or a language code")))
        .example("language set ar"),
    );
    r.command(
        ID,
        CommandSpec::new("language list", mandara_i18n::tk("Supported interface languages"), |_, cx| {
            let current = config(cx).read(cx).get().general.locale.lang();
            Ok(json!(Lang::ALL.iter().map(|l| json!({ "code": l.code(), "name": l.native_name(), "english": l.english_name(), "rtl": l.is_rtl(), "current": *l == current })).collect::<Vec<_>>()))
        }),
    );
}
