//! The weather in Material 3: the moment in a container of its own, its
//! facts as tiles, then the hours and the days. No moving sky.

// AI agents: follow the rules for plugin code in docs/performance.md.

use super::*;
use crate::components::shapes::Shape;
use crate::components::surfaces::Surface as _;
use crate::m3::{self, Tone};

const SETTINGS_PX: f32 = 40.0;
/// The condition's badge, in the panel and in the sidebar's card.
const BADGE_PX: f32 = 96.0;
const SMALL_BADGE_PX: f32 = 72.0;
const FACT_H_PX: f32 = 64.0;
const FACT_BADGE_PX: f32 = 40.0;
const FACT_PAD_PX: f32 = 12.0;
const FACT_GAP_PX: f32 = 8.0;
const HOURS_PAD_PX: f32 = 8.0;
const HOUR_PAD_PX: f32 = 8.0;
const HOUR_GLYPH_PX: f32 = 24.0;
const DAY_ROW_H_PX: f32 = 48.0;
const DAY_PAD_PX: f32 = 16.0;
const DAY_GAP_PX: f32 = 12.0;
const DAY_NAME_PX: f32 = 56.0;
const DAY_GLYPH_PX: f32 = 24.0;
const DAY_CHANCE_PX: f32 = 32.0;
const DAY_TEMP_PX: f32 = 32.0;
const RANGE_H_PX: f32 = 8.0;

/// The shape a condition's badge has.
fn shape(condition: Condition, day: bool) -> Shape {
    match condition {
        Condition::Clear if day => Shape::Sunny,
        Condition::Clear => Shape::Circle,
        Condition::PartlyCloudy | Condition::Cloudy | Condition::Fog => Shape::Cookie,
        Condition::Drizzle | Condition::Rain => Shape::Clover,
        Condition::Snow => Shape::Flower,
        Condition::Thunder => Shape::Burst,
    }
}

/// The panel: what it is, then one reveal per block.
pub(super) fn panel(sheet: &m3::Sheet, panel: &PanelCx, w: &Weather, l: &Labels, p: &MandaraPalette) -> AnyElement {
    let settings = m3::icon_button("weather-panel-settings", "sliders", SETTINGS_PX, None, p, |_, cx| open_weather_settings(cx)).into_any_element();
    let days = div().flex().flex_col().gap(px(m3::LIST_GAP)).children(day_rows(&w.days, &l.days, p));
    sheet.draw(
        m3::PANEL_W,
        [
            reveal(panel, REVEAL_HERO, m3::top_bar(l.place.clone(), None, [settings], p)),
            reveal(panel, REVEAL_HERO, now(w, l, BADGE_PX, m3::DISPLAY_LARGE, p)),
            reveal(panel, REVEAL_STATS, facts(w, l, p)),
            reveal(panel, REVEAL_HOURLY, hours(&w.hours, &l.hours, PANEL_HOURS, p)),
            reveal(panel, REVEAL_DAILY, days),
        ],
        p,
    )
}

/// The panel while there is no forecast to show.
pub(super) fn waiting(sheet: &m3::Sheet, state: &WeatherState, p: &MandaraPalette) -> AnyElement {
    sheet.draw(m3::PANEL_W, [m3::top_bar(mandara_i18n::t("Weather"), None, [], p).into_any_element(), placeholder(state, p, PANEL_HERO_H_PX)], p)
}

/// The sidebar's card: the moment, and the next hours.
pub(super) fn sidebar(w: &Weather, l: &Labels, p: &MandaraPalette) -> AnyElement {
    div()
        .id("m3-weather-card")
        .flex()
        .flex_col()
        .gap(px(FACT_GAP_PX))
        .child(now(w, l, SMALL_BADGE_PX, m3::DISPLAY_MEDIUM, p).id("m3-weather-now").cursor_pointer().on_click(|_, _, cx| open_weather_settings(cx)))
        .child(hours(&w.hours, &l.hours, SIDEBAR_HOURS, p))
        .into_any_element()
}

/// The temperature, what the sky does, and the day's range.
fn now(w: &Weather, l: &Labels, badge: f32, figure: m3::Type, p: &MandaraPalette) -> Div {
    let tone = Tone::primary_container(p);
    let side = badge < BADGE_PX;
    m3::hero(tone)
        .row()
        .items_center()
        .justify_between()
        .gap(px(FACT_PAD_PX))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .cross_start()
                .when(side, |el| el.child(m3::line(l.place.clone(), m3::LABEL_LARGE, tone.fg)))
                .child(m3::figure(l.temp.clone(), figure, tone.fg))
                .child(m3::line(w.condition.label(), m3::TITLE_MEDIUM, tone.fg))
                .when_some(l.hi_lo.clone(), |el, range| el.child(m3::line(range, m3::BODY_MEDIUM, tone.fg).font_features(tabular_nums()))),
        )
        .child(m3::badge(shape(w.condition, w.is_day), badge, Tone::primary(p), condition_icon(w.condition, w.is_day)))
}

/// Four facts, two and two.
fn facts(w: &Weather, l: &Labels, p: &MandaraPalette) -> Div {
    use mandara_i18n::t;
    let row = || div().row().gap(px(FACT_GAP_PX));
    let sun = if w.is_day { t("Sunset") } else { t("Sunrise") };
    div()
        .flex()
        .flex_col()
        .gap(px(FACT_GAP_PX))
        .child(row().child(fact("thermometer", t("Feels"), &l.feels, p)).child(fact("droplet", t("Humidity"), &l.humidity, p)))
        .child(row().child(fact("wind", t("Wind"), &l.wind, p)).child(fact("sunset", sun, &l.sun_time, p)))
}

fn fact(glyph: &'static str, label: &'static str, value: &SharedString, p: &MandaraPalette) -> Div {
    let tone = Tone::surface(p);
    div()
        .flex_1()
        .min_w(px(0.0))
        .h(px(FACT_H_PX))
        .px(px(FACT_PAD_PX))
        .row()
        .items_center()
        .gap(px(FACT_PAD_PX))
        .rounded(m3::corner(m3::CORNER_L_PLUS))
        .bg(tone.bg.hsla())
        .child(m3::badge(Shape::Circle, FACT_BADGE_PX, Tone::secondary_container(p), glyph))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(m3::line(value.clone(), m3::TITLE_MEDIUM, tone.fg).font_features(tabular_nums()))
                .child(m3::line(label, m3::LABEL_MEDIUM, p.on_surface_variant)),
        )
}

/// The next `count` hours, this one in a pill of its own.
fn hours(hours: &[Hour], labels: &[HourLabels], count: usize, p: &MandaraPalette) -> Div {
    let wet = labels.iter().take(count).any(|l| l.precip.is_some());
    let chosen = Tone::secondary_container(p);
    let columns = hours.iter().zip(labels).take(count).enumerate().map(|(i, (h, l))| {
        let now = i == 0;
        let (ink, quiet) = if now { (chosen.fg, chosen.fg) } else { (p.on_surface, p.on_surface_variant) };
        let glyph = if now { chosen.fg } else { icon_color(h.condition, h.is_day, p) };
        div()
            .flex_1()
            .min_w(px(0.0))
            .py(px(HOUR_PAD_PX))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(HOUR_GAP_PX))
            .when(now, |el| el.rounded(m3::corner(m3::CORNER_XL)).bg(chosen.bg.hsla()))
            .child(m3::figure(l.time.clone(), m3::LABEL_MEDIUM, quiet))
            .child(icon(condition_icon(h.condition, h.is_day), HOUR_GLYPH_PX, glyph))
            .child(m3::figure(l.temp.clone(), m3::LABEL_LARGE, ink))
            .when(wet, |el| el.child(div().h(px(m3::LABEL_SMALL.line)).children(l.precip.clone().map(|chance| m3::figure(chance, m3::LABEL_SMALL, if now { ink } else { p.primary })))))
    });
    m3::card(p).p(px(HOURS_PAD_PX)).row().children(columns)
}

/// The days as a list, each with its range on the week's scale.
fn day_rows<'a>(days: &'a [Day], labels: &'a [DayLabels], p: &'a MandaraPalette) -> impl Iterator<Item = Div> + 'a {
    let (low, high) = week(days);
    let span = (high - low).max(1.0);
    let count = days.len().min(labels.len());
    let (tone, track) = (Tone::surface(p), Tone::secondary_container(p).bg);
    days.iter().zip(labels).enumerate().map(move |(i, (d, l))| {
        let (from, to) = ((d.min - low) / span, (d.max - low) / span);
        div()
            .h(px(DAY_ROW_H_PX))
            .px(px(DAY_PAD_PX))
            .row()
            .items_center()
            .gap(px(DAY_GAP_PX))
            .with_corners(m3::segment_corners(i, count))
            .bg(tone.bg.hsla())
            .child(m3::line(l.weekday.clone(), if i == 0 { m3::TITLE_SMALL } else { m3::BODY_MEDIUM }, tone.fg).w(px(DAY_NAME_PX)).flex_none())
            .child(icon(condition_icon(d.condition, true), DAY_GLYPH_PX, icon_color(d.condition, true, p)))
            .child(div().w(px(DAY_CHANCE_PX)).flex_none().children(l.precip.clone().map(|chance| m3::figure(chance, m3::LABEL_MEDIUM, p.primary))))
            .child(m3::figure(l.min.clone(), m3::BODY_MEDIUM, p.on_surface_variant).w(px(DAY_TEMP_PX)).text_end())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(RANGE_H_PX))
                    .rounded_full()
                    .bg(track.hsla())
                    .child(div().absolute().inset_start(relative(from)).w(relative(to - from)).min_w(px(RANGE_H_PX)).h_full().rounded_full().bg(p.primary.hsla())),
            )
            .child(m3::figure(l.max.clone(), m3::LABEL_LARGE, tone.fg).w(px(DAY_TEMP_PX)))
    })
}
