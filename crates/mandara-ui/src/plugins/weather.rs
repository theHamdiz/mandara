//! Weather plugin: an animated sky for the current conditions ([`scene`]),
//! an hourly strip and a 5-day forecast. Data from Open-Meteo.
//!
//! Settings (`[plugins.settings.weather]`): `latitude`, `longitude`,
//! `location_name`, `animate` (bool). Location falls back to the
//! prayer-times location, then El-Mandara. Temperatures and wind follow the
//! global `[general] units` (the old per-plugin `fahrenheit = true` still
//! reads as Imperial, see [`ShellConfig::units`]).
//!
//! Each frame of the sky re-renders the view that shows it, so every label is
//! formatted once per weather update (or units / language / config change).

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

mod art;
mod material;
mod scene;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, Entity, FontWeight, Global, InteractiveElement as _, IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _, Styled, canvas, div, linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px, relative, size,
};
use scene::{Sky, scene};
use mandara_config::desktop::WindUnit;
use mandara_config::{ShellConfig, Units};
use mandara_core::ToGpui;
use mandara_i18n::{Lang, tk};
use mandara_plugins::{CommandSpec, PanelCx, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::weather::{Day, Hour, Weather};
use mandara_services::{Condition, WeatherCommand, WeatherQuery, WeatherState};
use mandara_theme::{Color, MandaraPalette};
use serde_json::json;

use super::domain_view;
use crate::bidi::Bidi as _;
use crate::style::DisplayText as _;
use crate::hub::Domains;
use super::panel_fx::{ANGLE_RIGHT_DEG, CARD_RADIUS_PX, HALF_TURN_DEG, SMALL_ICON_PX};
use crate::fonts::{fonts, tabular_nums};
use crate::hub::hub;
use crate::icons::icon;
use crate::kit::{card, icon_button, reveal, text, tokens};
use crate::state::config;

pub const ID: &str = "weather";

// ── Layout ───────────────────────────────────────────────────────────────

const PANEL_W_PX: f32 = 420.0;
/// Before the first measurement.
const PANEL_H_PX: f32 = 600.0;
/// Size changes smaller than this don't resize the panel.
const SIZE_EPSILON_PX: f32 = 0.5;
/// Panel hero height and its temperature size; the sidebar card's.
const PANEL_HERO_H_PX: f32 = 188.0;
const PANEL_HERO_TEMP_PX: f32 = 58.0;
const SIDEBAR_HERO_H_PX: f32 = 150.0;
const SIDEBAR_HERO_TEMP_PX: f32 = 46.0;
/// Sidebar placeholder height.
const SIDEBAR_PLACEHOLDER_H_PX: f32 = 120.0;
/// Hours in the panel strip and in the sidebar strip.
const PANEL_HOURS: usize = 8;
const SIDEBAR_HOURS: usize = 6;
/// Card paddings: hourly strip in the panel / sidebar, daily rows.
const HOURLY_PAD_Y_PX: f32 = 7.0;
const SIDEBAR_HOURLY_PAD_Y_PX: f32 = 5.0;
const DAILY_PAD_Y_PX: f32 = 6.0;
/// Hero height at which the scene art is drawn 1:1.
const ART_BASE_H_PX: f32 = 180.0;
/// Hero text inset (left, top / bottom) and its opacity levels.
const HERO_INSET_X_PX: f32 = 18.0;
const HERO_INSET_Y_PX: f32 = 14.0;
const HERO_PLACE_OPACITY: f32 = 0.9;
const HERO_RANGE_OPACITY: f32 = 0.85;
/// Temperature line height relative to its size.
const HERO_TEMP_LINE: f32 = 1.05;
/// Stat tiles: padding, radius, gaps.
const STAT_PAD_X_PX: f32 = 10.0;
const STAT_PAD_Y_PX: f32 = 8.0;
const STAT_RADIUS_PX: f32 = 12.0;
const STAT_LINE_GAP_PX: f32 = 2.0;
const STAT_ICON_GAP_PX: f32 = 5.0;
const STATS_GAP_PX: f32 = 6.0;
/// Hourly strip: column width, gap, icon size and precipitation line.
const HOUR_W_PX: f32 = 40.0;
const HOUR_GAP_PX: f32 = 4.0;
const HOUR_ICON_PX: f32 = 18.0;
/// The current hour's column: padding, radius and wash.
const HOUR_PAD_Y_PX: f32 = 5.0;
const HOUR_RADIUS_PX: f32 = 12.0;
const HOUR_NOW_ALPHA: f32 = 0.14;
const PRECIP_LINE_H_PX: f32 = 12.0;
const PRECIP_TEXT_PX: f32 = 10.0;
/// Precipitation chances below this percentage aren't shown.
const PRECIP_SHOWN_PCT: u8 = 20;
/// Daily rows: height, gaps, columns, the range track and its minimum fill.
const DAY_H_PX: f32 = 32.0;
const DAY_ROW_GAP_PX: f32 = 2.0;
const DAY_COL_GAP_PX: f32 = 10.0;
const DAY_NAME_W_PX: f32 = 48.0;
const DAY_ICON_PX: f32 = 17.0;
const DAY_PRECIP_W_PX: f32 = 34.0;
const DAY_PRECIP_TEXT_PX: f32 = 10.5;
const DAY_TEMP_W_PX: f32 = 30.0;
const RANGE_TRACK_H_PX: f32 = 5.0;
const RANGE_MIN_FILL_PX: f32 = 6.0;
/// The mark at today's current temperature, and the gap around it.
const RANGE_NOW_PX: f32 = 9.0;
const RANGE_NOW_GAP_PX: f32 = 2.0;
/// Range track ink (same on dark and light themes).
const RANGE_TRACK_ALPHA: f32 = 0.08;
/// Week-scale gradient ends and how far they lean toward the theme accent.
const RANGE_COOL: &str = "#5fb6ff";
const RANGE_WARM: &str = "#ffb35c";
const RANGE_COOL_TINT: f32 = 0.2;
const RANGE_WARM_TINT: f32 = 0.15;
/// Placeholder: gap, icon size / alpha and text inset.
const PLACEHOLDER_GAP_PX: f32 = 8.0;
const PLACEHOLDER_ICON_PX: f32 = 26.0;
const PLACEHOLDER_ICON_ALPHA: f32 = 0.7;
const PLACEHOLDER_PAD_X_PX: f32 = 16.0;
/// Bar chip: icon and gap.
const CHIP_ICON_PX: f32 = 15.0;
const CHIP_GAP_PX: f32 = 5.0;

/// Panel reveal order.
const REVEAL_HERO: usize = 0;
const REVEAL_STATS: usize = 1;
const REVEAL_HOURLY: usize = 2;
const REVEAL_DAILY: usize = 3;

// ── Settings ─────────────────────────────────────────────────────────────

/// A plugin's own coordinates: only when it has them and "Use one location
/// everywhere" is off. Everything else follows the shared location (Studio
/// → Date, time & location).
pub fn own_location(cfg: &ShellConfig, plugin: &str) -> Option<(f64, f64)> {
    if cfg.location.shared {
        return None;
    }
    let own = cfg.plugins.settings.get(plugin)?;
    (own.contains_key("latitude") && own.contains_key("longitude")).then(|| (cfg.plugins.setting(plugin, "latitude", cfg.location.latitude), cfg.plugins.setting(plugin, "longitude", cfg.location.longitude)))
}

pub fn query(cfg: &ShellConfig) -> WeatherQuery {
    // The weather's own place, else the prayer times', else the shared one.
    let (latitude, longitude) = own_location(cfg, ID).or_else(|| own_location(cfg, super::prayer::ID)).unwrap_or((cfg.location.latitude, cfg.location.longitude));
    WeatherQuery { latitude, longitude, refresh_minutes: cfg.weather.refresh_minutes }
}

pub fn location_name(cfg: &ShellConfig) -> String {
    if own_location(cfg, ID).is_none() {
        return cfg.location.name.clone();
    }
    // An empty name (a cleared Studio field) falls back like a missing one.
    Some(cfg.plugins.setting(ID, "location_name", String::new())).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| mandara_config::desktop::defaults::PLACE.to_string())
}

#[derive(Default)]
struct LastQuery(Option<WeatherQuery>);
impl Global for LastQuery {}

pub fn last_query(cx: &App) -> Option<WeatherQuery> {
    cx.try_global::<LastQuery>().and_then(|q| q.0)
}

pub fn remember_query(q: WeatherQuery, cx: &mut App) {
    cx.set_global(LastQuery(Some(q)));
}

/// Forgets the query (the service was stopped).
pub fn forget_query(cx: &mut App) {
    cx.set_global(LastQuery(None));
}

// ── Pieces ───────────────────────────────────────────────────────────────

pub fn condition_icon(condition: Condition, day: bool) -> &'static str {
    match condition {
        Condition::Clear if day => "sun",
        Condition::Clear => "moon",
        Condition::PartlyCloudy if day => "cloud-sun",
        Condition::PartlyCloudy => "cloud-moon",
        Condition::Cloudy => "cloud",
        Condition::Fog => "fog",
        Condition::Drizzle | Condition::Rain => "rain",
        Condition::Snow => "snow",
        Condition::Thunder => "bolt",
    }
}

fn icon_color(condition: Condition, day: bool, palette: &MandaraPalette) -> Color {
    match condition {
        Condition::Clear | Condition::PartlyCloudy if day => palette.warning_amber,
        Condition::Thunder => palette.warning_amber,
        Condition::Drizzle | Condition::Rain => palette.primary,
        _ => palette.on_surface_variant,
    }
}

/// A Celsius reading as a compact `23°` in the user's units.
fn deg(units: Units, celsius: f32) -> SharedString {
    units.format_degrees(celsius).into()
}

/// A day's highest and lowest temperature.
pub(crate) fn high_low(units: Units, high: f32, low: f32) -> SharedString {
    let text = mandara_i18n::tf("H {high}  L {low}", &[("high", &deg(units, high)), ("low", &deg(units, low))]);
    crate::bidi::keep_signs(&text).into_owned().into()
}

/// A km/h wind speed in the user's units: how it is written, and the number
/// in it, rounded as temperatures are.
pub(crate) fn wind_parts(units: Units, kmh: f32, unit: WindUnit) -> (&'static str, String) {
    let (speed, _) = unit.convert(kmh).unwrap_or_else(|| units.speed(kmh));
    let written = match (unit, units) {
        (WindUnit::MetersPerSecond, _) => tk("{speed} m/s"),
        (WindUnit::Knots, _) => tk("{speed} kn"),
        (WindUnit::Auto, Units::Metric) => tk("{speed} km/h"),
        (WindUnit::Auto, Units::Imperial) => tk("{speed} mph"),
    };
    (written, (speed.round() as i32).to_string())
}

fn wind(units: Units, kmh: f32, unit: WindUnit) -> String {
    let (written, speed) = wind_parts(units, kmh, unit);
    mandara_i18n::tf(written, &[("speed", &speed)])
}

fn weekday(date: &str, index: usize) -> String {
    if index == 0 {
        return mandara_i18n::t("Today").into();
    }
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map(|d| crate::widgets::clock::localized(&d, "%a")).unwrap_or_else(|_| date.to_string())
}

fn precip_text(pct: u8) -> Option<SharedString> {
    (pct >= PRECIP_SHOWN_PCT).then(|| format!("{pct}%").into())
}

struct HourLabels {
    time: SharedString,
    temp: SharedString,
    precip: Option<SharedString>,
}

struct DayLabels {
    weekday: SharedString,
    precip: Option<SharedString>,
    min: SharedString,
    max: SharedString,
}

/// Everything the weather views print, formatted once per weather update,
/// units / language / config change — the scene re-renders its view at
/// 30 fps, which must not re-format (or re-parse dates) every frame.
struct Labels {
    key: (i64, Lang),
    /// The config the labels were formatted for. Weak: it holds the
    /// allocation (so its address is never reused) but not the settings,
    /// which a hidden view kept alive after every reload.
    config: std::sync::Weak<ShellConfig>,
    animate: bool,
    place: SharedString,
    temp: SharedString,
    hi_lo: Option<SharedString>,
    feels: SharedString,
    humidity: SharedString,
    wind: SharedString,
    sun_time: SharedString,
    hours: Vec<HourLabels>,
    days: Vec<DayLabels>,
}

type SharedLabels = Rc<RefCell<Option<Labels>>>;

/// The labels for `w` under `cfg`, rebuilt only when either changed.
fn labels<'a>(cache: &'a mut Option<Labels>, w: &Weather, cfg: &Arc<ShellConfig>) -> &'a Labels {
    let key = (w.fetched_at, mandara_i18n::language());
    if cache.as_ref().is_none_or(|l| l.key != key || !std::ptr::eq(l.config.as_ptr(), Arc::as_ptr(cfg))) {
        *cache = Some(build_labels(key, w, cfg));
    }
    cache.get_or_insert_with(|| build_labels(key, w, cfg))
}

/// Format one bounded forecast for the current units, language and weather snapshot.
fn build_labels(key: (i64, Lang), w: &Weather, cfg: &Arc<ShellConfig>) -> Labels {
    let units = cfg.units();
    let hours = w
        .hours
        .iter()
        .take(PANEL_HOURS.max(SIDEBAR_HOURS))
        .enumerate()
        .map(|(i, h)| HourLabels {
            time: if i == 0 { mandara_i18n::t("Now").into() } else { format!("{:02}", h.hour).into() },
            temp: deg(units, h.temp),
            precip: precip_text(h.precip),
        })
        .collect();
    let days = w
        .days
        .iter()
        .enumerate()
        .map(|(i, d)| DayLabels { weekday: weekday(&d.date, i).into(), precip: precip_text(d.precip), min: deg(units, d.min), max: deg(units, d.max) })
        .collect();
    Labels {
        key,
        config: Arc::downgrade(cfg),
        animate: !cfg.motion.reduced(mandara_core::spring::system_reduced_motion()) && cfg.plugins.setting(ID, "animate", true),
        place: location_name(cfg).into(),
        temp: deg(units, w.temp),
        hi_lo: w.days.first().map(|d| high_low(units, d.max, d.min)),
        feels: deg(units, w.feels_like),
        humidity: format!("{}%", w.humidity).into(),
        wind: wind(units, w.wind, cfg.weather.wind_unit).into(),
        sun_time: if w.is_day { w.sunset.clone() } else { w.sunrise.clone() }.into(),
        hours,
        days,
    }
}

/// The hero: animated sky with temperature, condition and place.
/// The settings button in the hero's corner (issue #14).
const SETTINGS_BUTTON_PX: f32 = 28.0;
/// Its backdrop over the weather art.
const SETTINGS_BUTTON_BG: f32 = 0.22;

/// Opens Studio on every weather setting (place, units, refresh, bar).
fn open_weather_settings(cx: &mut App) {
    crate::state::open_studio_at(Some(format!("search/{}", mandara_i18n::t("Weather"))), cx);
}

fn hero(id: &'static str, sky: Entity<Sky>, w: &Weather, l: &Labels, palette: &MandaraPalette, height: f32, big: f32, display: SharedString) -> AnyElement {
    div()
        .relative()
        .w_full()
        .h(px(height))
        .rounded(px(crate::style::radius(CARD_RADIUS_PX)))
        .overflow_hidden()
        .child(scene(sky, w.condition, w.is_day, palette, l.animate, height / ART_BASE_H_PX))
        .child(
            div()
                .absolute()
                .inset_start(px(HERO_INSET_X_PX))
                .top(px(HERO_INSET_Y_PX))
                .bottom(px(HERO_INSET_Y_PX))
                .flex()
                .flex_col()
                .cross_start()
                .justify_between()
                .text_color(gpui::white())
                .child(div().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).opacity(HERO_PLACE_OPACITY).child(l.place.clone()))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .cross_start()
                        .child(
                            div()
                                .font_family(display)
                                .display_text(big, FontWeight::MEDIUM)
                                .line_height(px(big * HERO_TEMP_LINE + crate::style::display_room(big)))
                                .font_features(tabular_nums())
                                .child(l.temp.clone()),
                        )
                        .child(div().text_size(px(text::body())).font_weight(FontWeight::MEDIUM).child(w.condition.label()))
                        .when_some(l.hi_lo.clone(), |el, range| {
                            el.child(div().text_size(px(text::body_s())).opacity(HERO_RANGE_OPACITY).font_features(tabular_nums()).child(range))
                        }),
                ),
        )
        .child(
            div()
                .absolute()
                .top(px(HERO_INSET_Y_PX))
                .inset_end(px(HERO_INSET_Y_PX))
                .child(icon_button(id, "sliders", SETTINGS_BUTTON_PX, Color::from_rgba8(255, 255, 255, 255), Some(Color::from_rgba8(0, 0, 0, 255).with_alpha(SETTINGS_BUTTON_BG)), |_, cx| open_weather_settings(cx))),
        )
        .into_any_element()
}

fn stat(icon_name: &'static str, label: &'static str, value: SharedString, palette: &MandaraPalette) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(0.0))
        .px(px(STAT_PAD_X_PX))
        .py(px(STAT_PAD_Y_PX))
        .rounded(px(crate::style::radius(STAT_RADIUS_PX)))
        .bg(palette.surface_container_high.hsla())
        .flex()
        .flex_col()
        .gap(px(STAT_LINE_GAP_PX))
        .child(
            div()
                .row()
                .items_center()
                .gap(px(STAT_ICON_GAP_PX))
                .child(icon(icon_name, SMALL_ICON_PX, palette.on_surface_variant))
                .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(label)),
        )
        .child(div().font_weight(FontWeight::MEDIUM).font_features(tabular_nums()).child(value))
}

fn stats(w: &Weather, l: &Labels, palette: &MandaraPalette) -> impl IntoElement {
    div()
        .row()
        .gap(px(STATS_GAP_PX))
        .child(stat("thermometer", mandara_i18n::t("Feels"), l.feels.clone(), palette))
        .child(stat("droplet", mandara_i18n::t("Humidity"), l.humidity.clone(), palette))
        .child(stat("wind", mandara_i18n::t("Wind"), l.wind.clone(), palette))
        .child(stat("sunset", if w.is_day { mandara_i18n::t("Sunset") } else { mandara_i18n::t("Sunrise") }, l.sun_time.clone(), palette))
}

fn hourly(hours: &[Hour], labels: &[HourLabels], count: usize, palette: &MandaraPalette) -> impl IntoElement {
    // Reserve the precipitation line only when some hour needs it.
    let wet = labels.iter().take(count).any(|l| l.precip.is_some());
    div().row().justify_between().children(hours.iter().zip(labels).take(count).enumerate().map(move |(i, (h, l))| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(HOUR_GAP_PX))
            .w(px(HOUR_W_PX))
            .py(px(HOUR_PAD_Y_PX))
            .when(i == 0, |el| el.rounded(px(crate::style::radius(HOUR_RADIUS_PX))).bg(palette.primary.with_alpha(HOUR_NOW_ALPHA).hsla()))
            .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).font_features(tabular_nums()).child(l.time.clone()))
            .child(icon(condition_icon(h.condition, h.is_day), HOUR_ICON_PX, icon_color(h.condition, h.is_day, palette)))
            .child(div().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).font_features(tabular_nums()).child(l.temp.clone()))
            .when(wet, |el| el.child(div().h(px(PRECIP_LINE_H_PX)).text_size(px(PRECIP_TEXT_PX)).text_color(palette.primary.hsla()).children(l.precip.clone())))
    }))
}

/// The coldest and warmest readings of `days`.
fn week(days: &[Day]) -> (f32, f32) {
    days.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), d| (low.min(d.min), high.max(d.max)))
}

/// 5-day rows with a temperature-range bar on a shared week scale, the
/// fill blended cool → warm in OKLCH.
fn daily(days: &[Day], labels: &[DayLabels], now: f32, palette: &MandaraPalette) -> impl IntoElement {
    let (lo, hi) = week(days);
    let span = (hi - lo).max(1.0);
    let cool = Color::hex(RANGE_COOL).mix(palette.primary, RANGE_COOL_TINT);
    let warm = Color::hex(RANGE_WARM).mix(palette.primary, RANGE_WARM_TINT);
    let track = palette.on_surface.with_alpha(RANGE_TRACK_ALPHA);
    let warming = if crate::bidi::rtl() { ANGLE_RIGHT_DEG + HALF_TURN_DEG } else { ANGLE_RIGHT_DEG };
    div().flex().flex_col().gap(px(DAY_ROW_GAP_PX)).children(days.iter().zip(labels).enumerate().map(move |(i, (d, l))| {
        let (a, b) = ((d.min - lo) / span, (d.max - lo) / span);
        div()
            .h(px(DAY_H_PX))
            .row()
            .items_center()
            .gap(px(DAY_COL_GAP_PX))
            .child(div().w(px(DAY_NAME_W_PX)).font_weight(if i == 0 { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(l.weekday.clone()))
            .child(icon(condition_icon(d.condition, true), DAY_ICON_PX, icon_color(d.condition, true, palette)))
            .child(div().w(px(DAY_PRECIP_W_PX)).text_size(px(DAY_PRECIP_TEXT_PX)).text_color(palette.primary.hsla()).children(l.precip.clone()))
            .child(div().w(px(DAY_TEMP_W_PX)).text_end().text_color(palette.on_surface_variant.hsla()).font_features(tabular_nums()).child(l.min.clone()))
            .child(
                div().relative().flex_1().min_w(px(0.0)).h(px(RANGE_TRACK_H_PX)).rounded_full().bg(track.hsla()).child(
                    div()
                        .absolute()
                        .inset_start(relative(a))
                        .w(relative(b - a))
                        .min_w(px(RANGE_MIN_FILL_PX))
                        .h_full()
                        .rounded_full()
                        .bg(linear_gradient(warming, linear_color_stop(cool.mix(warm, a).hsla(), 0.0), linear_color_stop(cool.mix(warm, b).hsla(), 1.0))),
                )
                // Where today is right now.
                .when(i == 0, |el| {
                    let at = ((now - lo) / span).clamp(0.0, 1.0);
                    let side = RANGE_NOW_PX + RANGE_NOW_GAP_PX * 2.0;
                    // Around a point, so it is the same from both sides.
                    el.child(
                        div().absolute().top_0().inset_start(relative(at)).size_0().child(
                            div()
                                .absolute()
                                .top(px((RANGE_TRACK_H_PX - side) / 2.0))
                                .left(px(-side / 2.0))
                                .size(px(side))
                                .rounded_full()
                                .border(px(RANGE_NOW_GAP_PX))
                                .border_color(palette.surface_container_high.hsla())
                                .bg(palette.on_surface.hsla()),
                        ),
                    )
                }),
            )
            .child(div().w(px(DAY_TEMP_W_PX)).font_weight(FontWeight::MEDIUM).font_features(tabular_nums()).child(l.max.clone()))
    }))
}

fn placeholder(state: &WeatherState, palette: &MandaraPalette, height: f32) -> AnyElement {
    let msg: SharedString = if state.loading {
        mandara_i18n::t("Fetching the weather…").into()
    } else {
        state.error.as_deref().map_or_else(|| mandara_i18n::t("Weather unavailable").into(), |e| mandara_i18n::tr(e).into())
    };
    div()
        .h(px(height))
        .rounded(px(crate::style::radius(CARD_RADIUS_PX)))
        .bg(palette.surface_container_high.hsla())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(PLACEHOLDER_GAP_PX))
        .child(icon("cloud", PLACEHOLDER_ICON_PX, palette.on_surface_variant.with_alpha(PLACEHOLDER_ICON_ALPHA)))
        .child(div().px(px(PLACEHOLDER_PAD_X_PX)).text_center().text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()).child(msg))
        .into_any_element()
}

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(ID, mandara_i18n::tk("Weather"), mandara_i18n::tk("Animated current conditions, hourly and 5-day forecast"), Some(Zone::Right)),
        |window, cx, panel_cx| {
            let cache: SharedLabels = Rc::default();
            let bar_cache = cache.clone();
            let bar = domain_view(Domains::WEATHER,
                None,
                move |palette, _, cx| {
                    let cx: &App = cx;
                    let Some(w) = hub(cx).read(cx).weather.weather.as_ref() else {
                        return div().row().items_center().child(icon("cloud", crate::style::bar_icon(CHIP_ICON_PX), palette.on_surface_variant)).into_any_element();
                    };
                    let cfg = config(cx).read(cx).snapshot();
                    let mut cache = bar_cache.borrow_mut();
                    let l = labels(&mut cache, w, &cfg);
                    div()
                        .row()
                        .items_center()
                        .gap(px(CHIP_GAP_PX))
                        .child(icon(condition_icon(w.condition, w.is_day), crate::style::bar_icon(CHIP_ICON_PX), icon_color(w.condition, w.is_day, palette)))
                        .child(div().font_features(tabular_nums()).child(l.temp.clone()))
                        .when_some(l.hi_lo.clone().filter(|_| cfg.weather.show_high_low_in_bar), |el, hl| {
                            el.child(div().font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(hl))
                        })
                        .when(cfg.weather.show_location_in_bar, |el| el.child(div().text_color(palette.on_surface_variant.hsla()).child(l.place.clone())))
                        .into_any_element()
                },
                window,
                cx,
            );
            let pcx: PanelCx = panel_cx.clone();
            let panel_cache = cache.clone();
            // The panel is as tall as what it shows (measured each frame).
            let panel_size = Rc::new(Cell::new(size(px(PANEL_W_PX), px(PANEL_H_PX))));
            let measured = panel_size.clone();
            let sheet = crate::m3::Sheet::new(panel_size.clone());
            let panel = domain_view(Domains::WEATHER,
                None,
                move |palette, window, cx| {
                    if crate::m3::on() {
                        let cx: &App = cx;
                        let state = &hub(cx).read(cx).weather;
                        let Some(w) = &state.weather else { return material::waiting(&sheet, state, palette) };
                        let mut cache = panel_cache.borrow_mut();
                        let l = labels(&mut cache, w, &config(cx).read(cx).snapshot());
                        return material::panel(&sheet, &pcx, w, l, palette);
                    }
                    let sky = Sky::of("weather-panel-sky", window, cx);
                    let cx: &App = cx;
                    let state = &hub(cx).read(cx).weather;
                    let fit = measured.clone();
                    let probe = canvas(
                        move |b, _, _| {
                            let h = f32::from(b.size.height) + tokens::LG * 2.0;
                            if (f32::from(fit.get().height) - h).abs() > SIZE_EPSILON_PX {
                                fit.set(size(px(PANEL_W_PX), px(h)));
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full();
                    let mut col = div().relative().flex().flex_col().gap(px(tokens::MD)).child(probe);
                    match &state.weather {
                        Some(w) => {
                            let cfg = config(cx).read(cx).snapshot();
                            let mut cache = panel_cache.borrow_mut();
                            let l = labels(&mut cache, w, &cfg);
                            let display = fonts(cx).display.clone();
                            col = col
                                .child(reveal(&pcx, REVEAL_HERO, hero("weather-panel-settings", sky, w, l, palette, PANEL_HERO_H_PX, PANEL_HERO_TEMP_PX, display)))
                                .child(reveal(&pcx, REVEAL_STATS, stats(w, l, palette)))
                                .child(reveal(&pcx, REVEAL_HOURLY, card(palette).py(px(HOURLY_PAD_Y_PX)).child(hourly(&w.hours, &l.hours, PANEL_HOURS, palette))))
                                .child(reveal(&pcx, REVEAL_DAILY, card(palette).py(px(DAILY_PAD_Y_PX)).child(daily(&w.days, &l.days, w.temp, palette))));
                        }
                        None => col = col.child(placeholder(state, palette, PANEL_HERO_H_PX)),
                    }
                    div().size_full().p(px(tokens::LG)).child(col).into_any_element()
                },
                window,
                cx,
            );
            let side_cache = cache;
            let sidebar = domain_view(Domains::WEATHER,
                None,
                move |palette, window, cx| {
                    if crate::m3::on() {
                        let cx: &App = cx;
                        let state = &hub(cx).read(cx).weather;
                        let Some(w) = &state.weather else { return placeholder(state, palette, SIDEBAR_PLACEHOLDER_H_PX) };
                        let mut cache = side_cache.borrow_mut();
                        return material::sidebar(w, labels(&mut cache, w, &config(cx).read(cx).snapshot()), palette);
                    }
                    let sky = Sky::of("weather-sidebar-sky", window, cx);
                    let cx: &App = cx;
                    let state = &hub(cx).read(cx).weather;
                    match &state.weather {
                        Some(w) => {
                            let cfg = config(cx).read(cx).snapshot();
                            let mut cache = side_cache.borrow_mut();
                            let l = labels(&mut cache, w, &cfg);
                            let display = fonts(cx).display.clone();
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(tokens::SM))
                                .child(hero("weather-sidebar-settings", sky, w, l, palette, SIDEBAR_HERO_H_PX, SIDEBAR_HERO_TEMP_PX, display))
                                .child(card(palette).py(px(SIDEBAR_HOURLY_PAD_Y_PX)).child(hourly(&w.hours, &l.hours, SIDEBAR_HOURS, palette)))
                                .into_any_element()
                        }
                        None => placeholder(state, palette, SIDEBAR_PLACEHOLDER_H_PX),
                    }
                },
                window,
                cx,
            );
            PluginInstance {
                bar: Some(bar),
                panel: Some(PanelSpec { view: panel, size: panel_size }),
                sidebar: Some(sidebar),
                ..PluginInstance::empty()
            }
        },
    );
    // The forecast is the hub's weather service (shared with the bar, lock screen and desktop); the card keeps only its view.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    r.command(
        ID,
        CommandSpec::new("weather", mandara_i18n::tk("Current conditions and forecast as JSON"), |_, cx| {
            let hub = hub(cx).read(cx);
            if hub.weather_service.is_none() {
                return Err("the weather plugin isn't placed in the bar or sidebar".into());
            }
            // Values stay metric (°C, km/h); `units` is the display preference.
            let cfg = config(cx).read(cx).get();
            Ok(json!({ "location": location_name(cfg), "units": cfg.units(), "temperature_unit": "celsius", "wind_unit": "km/h", "state": hub.weather }))
        })
        .example("weather"),
    );
    r.command(
        ID,
        CommandSpec::new_output("weather refresh", mandara_i18n::tk("Fetch fresh weather now"), |_, cx| {
            let service = hub(cx).read(cx).weather_service.clone().ok_or("the weather plugin isn't placed in the bar or sidebar")?;
            Ok(mandara_plugins::Output::Pending(service.request(WeatherCommand::Refresh)))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Arabic read these cards from the wrong side: the hours ran left to
    /// right, Bluetooth came before Wi-Fi, and a volume stood before its
    /// device. A plain `flex()` is a column
    /// here; rows go through [`Bidi::row`].
    #[test]
    fn the_cards_rows_follow_the_reading_direction() {
        for (file, source) in [
            ("weather.rs", include_str!("weather.rs")),
            ("quick_settings.rs", include_str!("quick_settings.rs")),
            ("audio.rs", include_str!("audio.rs")),
        ] {
            let code: String = source.split("mod tests").next().unwrap_or_default().split_whitespace().collect();
            let plain = code.match_indices(".flex()").filter(|(at, found)| !code[at + found.len()..].starts_with(".flex_col()")).count();
            assert_eq!(plain, 0, "{file} has a row that Arabic can't turn");
        }
    }

    /// The config's weather checks (`ShellConfig::shows_weather`, which a
    /// plugin's settings write is held to) name this plugin.
    #[test]
    fn the_configs_weather_plugin_is_this_one() {
        assert_eq!(ID, mandara_config::WEATHER_PLUGIN);
    }

    #[test]
    fn labels_follow_the_config_without_keeping_it_alive() {
        let w = Weather {
            temp: 20.0,
            feels_like: 19.0,
            humidity: 40,
            wind: 10.0,
            condition: Condition::default(),
            is_day: true,
            sunrise: "06:00".into(),
            sunset: "18:00".into(),
            hours: Vec::new(),
            days: Vec::new(),
            fetched_at: 1,
            timezone: String::new(),
        };
        let mut cache = None;
        let first = Arc::new(ShellConfig::default());
        let place = labels(&mut cache, &w, &first).place.clone();
        assert_eq!(Arc::strong_count(&first), 1, "the cache holds no strong reference");
        drop(first);
        let mut renamed = ShellConfig::default();
        renamed.location.name = "Alexandria".into();
        let second = Arc::new(renamed);
        let rebuilt = labels(&mut cache, &w, &second).place.clone();
        assert_ne!(place, rebuilt, "a reloaded config rebuilds the labels");
        assert_eq!(rebuilt.as_ref(), "Alexandria");
    }

    #[test]
    fn the_shared_location_is_the_default_and_a_plugins_own_place_overrides_it() {
        let mut cfg = ShellConfig::default();
        cfg.location.latitude = 52.52;
        cfg.location.longitude = 13.40;
        cfg.location.name = "Berlin".into();
        // No place of its own: the weather follows the shared location,
        // even with "Use one location everywhere" off.
        assert!(!cfg.location.shared);
        assert_eq!((query(&cfg).latitude, query(&cfg).longitude), (52.52, 13.40));
        assert_eq!(location_name(&cfg), "Berlin");
        // Its own place wins…
        let own = toml::toml! { latitude = 31.2
        longitude = 29.92
        location_name = "Alexandria" };
        cfg.plugins.settings.insert(ID.into(), own);
        assert_eq!((query(&cfg).latitude, query(&cfg).longitude), (31.2, 29.92));
        assert_eq!(location_name(&cfg), "Alexandria");
        // …unless one location is forced everywhere.
        cfg.location.shared = true;
        assert_eq!((query(&cfg).latitude, query(&cfg).longitude), (52.52, 13.40));
        assert_eq!(location_name(&cfg), "Berlin");
        // Half a place (only a latitude) isn't a place.
        cfg.location.shared = false;
        cfg.plugins.settings.insert(ID.into(), toml::toml! { latitude = 1.0 });
        assert_eq!(own_location(&cfg, ID), None);
    }

    #[test]
    fn precipitation_shows_from_threshold() {
        assert!(precip_text(PRECIP_SHOWN_PCT - 1).is_none());
        assert_eq!(precip_text(PRECIP_SHOWN_PCT).as_deref(), Some("20%"));
    }

    #[test]
    fn wind_speeds_speak_the_interface_language() {
        let wind = |lang, unit| mandara_i18n::with_language(Some(lang), || wind(Units::Metric, 36.0, unit));
        let (en, ar) = (mandara_i18n::Lang::En, mandara_i18n::Lang::Ar);
        assert_eq!([wind(en, WindUnit::MetersPerSecond), wind(en, WindUnit::Knots)], ["10 m/s", "19 kn"]);
        assert_eq!([wind(ar, WindUnit::MetersPerSecond), wind(ar, WindUnit::Knots)], ["\u{200f}10 م/ث", "\u{200f}19 عقدة"]);
    }
}
