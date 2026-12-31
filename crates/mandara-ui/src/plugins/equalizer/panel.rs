//! The equalizer's panel: one calm surface in the sound panel's language.
//!
//! Header with the on / off switch; the presets as chips, with an own
//! preset for the output you hear; the response curve over the ten
//! upright bands with their dB above and Hz below; the preamp.
//!
//! The curve is recomputed only when the gains change (cached in a fixed
//! array, no allocation per frame) and drawn as quads only while the panel
//! is on screen. The frequency axis (curve and bands) reads low to high
//! from left to right in every language, like a chart's axis; text rows
//! follow the reading direction. Numbers use tabular figures.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{AnyElement, App, Bounds, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div, point, prelude::FluentBuilder as _, px, size};
use mandara_config::equalizer::{BAND_COUNT, EqualizerSettings, GAIN_RANGE_DB, Gains, PREAMP_RANGE_DB, response};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf};
use mandara_plugins::PanelCx;
use mandara_services::equalizer::Status;
use mandara_theme::{Color, MandaraPalette};

use super::super::panel_fx::{HEADER_H, PanelShape, TINT_FILL, WASH_SOFT, WASH_TRACK, alpha, glass_card, header, partner, readable, switch, wash};
use super::{choose, existing, settings, toggle, update_settings};
use crate::bidi::Bidi as _;
use crate::fonts::tabular_nums;
use crate::icons::icon;
use crate::kit::{reveal, text};
use crate::slider_model::{self, Track};

pub const PANEL_W: f32 = 380.0;
const PAD: f32 = 14.0;
const GAP: f32 = 10.0;
const HEADER_GAP: f32 = 12.0;
const CARD_PAD: f32 = 12.0;
const ROW_GAP: f32 = 8.0;
/// The cards' inner width.
const INNER_W: f32 = PANEL_W - PAD * 2.0 - CARD_PAD * 2.0;

const NOTICE_H: f32 = 34.0;
const CHIP_H: f32 = 26.0;
const CHIP_GAP: f32 = 6.0;
const CHIP_PAD_X: f32 = 10.0;
/// Rough advance of a chip label's character, for the panel's height.
const CHIP_CHAR_W: f32 = 6.6;
const CHIP_TEXT_PX: f32 = 11.5;
const DEVICE_ROW_H: f32 = 28.0;

const CURVE_H: f32 = 64.0;
/// Points on the drawn curve.
const CURVE_POINTS: usize = 96;
/// The curve's dB span, either way from 0.
const CURVE_DB: f32 = 15.0;
const CURVE_DOT_PX: f32 = 2.6;
const CURVE_FILL_ALPHA: f32 = 0.16;
const HAIRLINE_PX: f32 = 1.0;

const VALUE_H: f32 = 14.0;
const FADER_H: f32 = 116.0;
const FADER_W: f32 = 26.0;
const FADER_TRACK_W: f32 = 4.0;
const FADER_KNOB_PX: f32 = 14.0;
const HZ_H: f32 = 14.0;
const LABEL_GAP: f32 = 4.0;
const BANDS_H: f32 = VALUE_H + LABEL_GAP + FADER_H + LABEL_GAP + HZ_H;

const PREAMP_ROW_H: f32 = 30.0;
const PREAMP_SLIDER_H: f32 = 24.0;
/// The card behind the bands is dimmed while the equalizer is off.
const OFF_OPACITY: f32 = 0.6;

/// The panel's height with nothing but the header (before the first frame).
pub const MIN_H: f32 = PAD * 2.0 + HEADER_H;

/// Band labels, Hz.
const HZ_LABELS: [&str; BAND_COUNT] = ["31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

/// The drawn curve, recomputed only when its gains change.
struct CurveCache {
    gains: Option<Gains>,
    points: [f32; CURVE_POINTS],
}

impl CurveCache {
    fn points(&mut self, gains: &Gains) -> [f32; CURVE_POINTS] {
        if self.gains.as_ref() != Some(gains) {
            response::fill(gains, 0.0, &mut self.points);
            self.gains = Some(*gains);
        }
        self.points
    }
}

fn band_key(i: usize) -> ElementId {
    ElementId::named_usize("eq-band", i)
}

const PREAMP_KEY: &str = "eq-preamp";

fn frac_of(v: f32, (lo, hi): (f32, f32)) -> f32 {
    ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
}

fn value_of(frac: f32, (lo, hi): (f32, f32)) -> f32 {
    lo + frac.clamp(0.0, 1.0) * (hi - lo)
}

/// A gain as shown: `+3`, `−2.5`, `0` (a true minus sign, kept left to
/// right inside right-to-left text).
pub fn db_text(v: f32) -> String {
    let v = (v * 10.0).round() / 10.0;
    let body = if v.fract() == 0.0 { format!("{}", v.abs()) } else { format!("{:.1}", v.abs()) };
    let signed = match v {
        v if v > 0.0 => format!("+{body}"),
        v if v < 0.0 => format!("\u{2212}{body}"),
        _ => body,
    };
    crate::bidi::ltr_isolate(&signed)
}

/// How many rows the preset chips wrap into.
fn chip_rows(labels: impl Iterator<Item = usize>) -> usize {
    let (mut rows, mut x) = (1, 0.0_f32);
    for chars in labels {
        let w = CHIP_PAD_X * 2.0 + chars as f32 * CHIP_CHAR_W;
        if x > 0.0 && x + CHIP_GAP + w > INNER_W {
            rows += 1;
            x = w;
        } else {
            x += if x > 0.0 { CHIP_GAP } else { 0.0 } + w;
        }
    }
    rows
}

/// The gains drawn now: yours while you drag a band, else the settings'.
fn shown_gains(gains: &Gains) -> Gains {
    std::array::from_fn(|i| value_of(slider_model::shown(&band_key(i), frac_of(gains[i], GAIN_RANGE_DB)), GAIN_RANGE_DB))
}

pub fn view(p: PanelCx, size_cell: Rc<Cell<gpui::Size<gpui::Pixels>>>) -> impl Fn(&MandaraPalette, &mut gpui::Window, &mut App) -> AnyElement {
    let cache = RefCell::new(CurveCache { gains: None, points: [0.0; CURVE_POINTS] });
    move |palette, _window, cx| {
        let s = settings(cx);
        let status = existing(cx).map(|e| e.read(cx).status.clone()).unwrap_or_default();
        let device = status.target.as_deref();
        let preset = s.preset_for(device);
        let (curve, preamp) = s.effective(device);
        let gains = shown_gains(&curve.gains);
        let accent = readable(palette.primary, palette);
        let r = PanelShape::of(cx).inner(PAD);

        // Height: header, notice, presets card, bands card.
        let rows = chip_rows(s.all().map(|p| p.display().chars().count()));
        let presets_h = CARD_PAD * 2.0 + rows as f32 * CHIP_H + (rows - 1) as f32 * CHIP_GAP + if device.is_some() { ROW_GAP + DEVICE_ROW_H } else { 0.0 };
        let manual = !s.auto_preamp;
        let bands_h = CARD_PAD * 2.0 + CURVE_H + ROW_GAP + BANDS_H + ROW_GAP + PREAMP_ROW_H + if manual { PREAMP_SLIDER_H } else { 0.0 };
        let notice = status.problem.as_ref().map(|p| p.message());
        let h = PAD * 2.0 + HEADER_H + HEADER_GAP + notice.as_ref().map_or(0.0, |_| NOTICE_H + GAP) + presets_h + GAP + bands_h;
        size_cell.set(size(px(PANEL_W), px(h)));
        if p.progress() <= 0.0 {
            return div().into_any_element();
        }

        let subtitle: SharedString = match (s.on, &status) {
            (false, _) => t("Off").into(),
            (true, Status { target_name: Some(name), running: true, .. }) => tf("Playing to {device}", &[("device", name)]).into(),
            (true, _) => t("Starting…").into(),
        };
        let trailing = div().id("eq-switch").cursor_pointer().child(switch(s.on, palette)).on_click(|_, _, cx| toggle(cx)).into_any_element();
        let points = cache.borrow_mut().points(&gains);

        div()
            .size_full()
            .p(px(PAD))
            .flex()
            .flex_col()
            .child(reveal(&p, 0, header("equalizer", accent, t("Equalizer"), subtitle, palette, Some(trailing))))
            .child(div().h(px(HEADER_GAP)))
            .when_some(notice, |el, message| el.child(reveal(&p, 1, notice_row(message, palette))).child(div().h(px(GAP))))
            .child(reveal(&p, 2, presets_card(&s, &status, preset.key(), palette, r)))
            .child(div().h(px(GAP)))
            .child(reveal(&p, 3, bands_card(&s, &gains, preamp, points, palette, r)))
            .into_any_element()
    }
}

fn notice_row(message: String, palette: &MandaraPalette) -> impl IntoElement {
    let coral = readable(palette.urgent_coral, palette);
    div()
        .min_h(px(NOTICE_H))
        .row()
        .items_center()
        .gap(px(ROW_GAP))
        .child(icon("alert", text::BODY, coral))
        .child(div().flex_1().min_w(px(0.0)).text_size(px(text::BODY_S)).text_color(palette.on_surface_variant.hsla()).child(message))
}

fn presets_card(s: &EqualizerSettings, status: &Status, selected: &str, palette: &MandaraPalette, r: f32) -> impl IntoElement {
    let accent = readable(palette.primary, palette);
    let chips = s.all().enumerate().map(|(i, p)| {
        let on = p.key() == selected;
        let key = p.key().to_string();
        div()
            .id(("eq-preset", i))
            .h(px(CHIP_H))
            .px(px(CHIP_PAD_X))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(px(CHIP_TEXT_PX))
            .when(on, |el| el.bg(palette.primary.with_alpha(alpha(TINT_FILL, palette)).hsla()).text_color(accent.hsla()).font_weight(FontWeight::SEMIBOLD))
            .when(!on, |el| el.bg(wash(WASH_SOFT, palette).hsla()).text_color(palette.on_surface.hsla()))
            .child(p.display())
            .on_click(move |_, _, cx| choose(&key, cx))
    });
    let own_row = status.target.as_ref().map(|device| {
        let own = s.devices.contains_key(device);
        let name = status.target_name.clone().unwrap_or_else(|| device.clone());
        let device = device.clone();
        div()
            .h(px(DEVICE_ROW_H))
            .mt(px(ROW_GAP))
            .row()
            .items_center()
            .gap(px(ROW_GAP))
            .child(div().flex_1().min_w(px(0.0)).truncate().text_size(px(text::BODY_S)).text_color(palette.on_surface_variant.hsla()).child(tf("Own preset for {device}", &[("device", &name)])))
            .child(div().id("eq-own").cursor_pointer().child(switch(own, palette)).on_click(move |_, _, cx| {
                let device = device.clone();
                update_settings(cx, move |s| {
                    let current = s.preset_for(Some(&device)).key().to_string();
                    let _ = s.set_device(&device, (!own).then_some(current.as_str()));
                });
            }))
    });
    glass_card(palette)
        .rounded(px(r))
        .p(px(CARD_PAD))
        .flex()
        .flex_col()
        .child(div().row().flex_wrap().gap(px(CHIP_GAP)).children(chips))
        .when_some(own_row, |el, row| el.child(row))
}

fn bands_card(s: &EqualizerSettings, gains: &Gains, preamp: f32, points: [f32; CURVE_POINTS], palette: &MandaraPalette, r: f32) -> impl IntoElement {
    let from = readable(palette.primary, palette);
    let to = readable(partner(palette.primary), palette);
    glass_card(palette)
        .rounded(px(r))
        .p(px(CARD_PAD))
        .flex()
        .flex_col()
        .when(!s.on, |el| el.opacity(OFF_OPACITY))
        .child(curve(points, from, to, palette))
        .child(div().h(px(ROW_GAP)))
        .child(div().ltr_row().h(px(BANDS_H)).children((0..BAND_COUNT).map(|i| band(i, gains[i], from, to, palette))))
        .child(div().h(px(ROW_GAP)))
        .child(preamp_row(s, preamp, palette))
}

/// The response curve: a hairline at 0 dB, a soft area and a dotted line.
fn curve(points: [f32; CURVE_POINTS], from: Color, to: Color, palette: &MandaraPalette) -> impl IntoElement {
    let zero = wash(WASH_TRACK, palette);
    canvas(
        |_, _, _| {},
        move |b: Bounds<gpui::Pixels>, _, window, _| {
            let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let mid = y0 + h / 2.0;
            let y_of = |db: f32| mid - (db.clamp(-CURVE_DB, CURVE_DB) / CURVE_DB) * (h / 2.0 - CURVE_DOT_PX);
            window.paint_quad(gpui::fill(Bounds::new(point(px(x0), px(mid - HAIRLINE_PX / 2.0)), size(px(w), px(HAIRLINE_PX))), zero.hsla()));
            let step = w / (CURVE_POINTS - 1) as f32;
            for (n, db) in points.iter().enumerate() {
                let x = x0 + n as f32 * step;
                let y = y_of(*db);
                let ink = from.mix(to, n as f32 / (CURVE_POINTS - 1) as f32);
                let (top, bottom) = if y < mid { (y, mid) } else { (mid, y) };
                window.paint_quad(gpui::fill(Bounds::new(point(px(x - step / 2.0), px(top)), size(px(step), px(bottom - top))), ink.with_alpha(CURVE_FILL_ALPHA).hsla()));
                let d = CURVE_DOT_PX;
                window.paint_quad(gpui::fill(Bounds::new(point(px(x - d / 2.0), px(y - d / 2.0)), size(px(d), px(d))), ink.hsla()).corner_radii(px(d / 2.0)));
            }
        },
    )
    .w_full()
    .h(px(CURVE_H))
}

/// One upright band: its dB, the fader, its frequency.
fn band(i: usize, gain: f32, from: Color, to: Color, palette: &MandaraPalette) -> impl IntoElement {
    let key = band_key(i);
    let v = frac_of(gain, GAIN_RANGE_DB);
    let inset = FADER_KNOB_PX / 2.0;
    let travel = FADER_H - FADER_KNOB_PX;
    let y = |frac: f32| inset + (1.0 - frac) * travel;
    let (y_val, y_zero) = (y(v), y(frac_of(0.0, GAIN_RANGE_DB)));
    let (top, bottom) = if y_val < y_zero { (y_val, y_zero) } else { (y_zero, y_val) };
    let track_x = (FADER_W - FADER_TRACK_W) / 2.0;
    let ink = from.mix(to, i as f32 / (BAND_COUNT - 1) as f32);
    let held = slider_model::dragging(&key);
    let fader = div()
        .id(key.clone())
        .relative()
        .w(px(FADER_W))
        .h(px(FADER_H))
        .cursor_pointer()
        .child(div().absolute().left(px(track_x)).top(px(inset)).w(px(FADER_TRACK_W)).h(px(travel)).rounded_full().bg(wash(WASH_TRACK, palette).hsla()))
        .child(div().absolute().left(px(track_x)).top(px(top)).w(px(FADER_TRACK_W)).h(px(bottom - top)).rounded_full().bg(ink.hsla()))
        .child(
            div()
                .absolute()
                .left(px((FADER_W - FADER_KNOB_PX) / 2.0))
                .top(px(y_val - FADER_KNOB_PX / 2.0))
                .size(px(FADER_KNOB_PX))
                .rounded_full()
                .bg(if held { ink.hsla() } else { palette.surface_container_high.hsla() })
                .border_2()
                .border_color(ink.hsla()),
        );
    let fader = slider_model::bind_vertical(fader, key, Track { start_inset: inset, end_inset: inset }, move |frac, window, cx| {
        let device = super::current_device(cx);
        update_settings(cx, |s| {
            let _ = s.set_band(device.as_deref(), i, value_of(frac, GAIN_RANGE_DB));
        });
        slider_model::next_frame(window)
    });
    let label = |content: SharedString, color: Color| div().h(px(VALUE_H)).text_size(px(text::CAPTION)).font_features(tabular_nums()).text_color(color.hsla()).child(content);
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(LABEL_GAP))
        .child(label(db_text(gain).into(), if held { palette.on_surface } else { palette.on_surface_variant }))
        .child(fader)
        .child(label(SharedString::new_static(HZ_LABELS[i]), palette.on_surface_variant))
}

fn preamp_row(s: &EqualizerSettings, preamp: f32, palette: &MandaraPalette) -> impl IntoElement {
    let auto = s.auto_preamp;
    let shown = if auto { preamp } else { value_of(slider_model::shown(&PREAMP_KEY.into(), frac_of(preamp, PREAMP_RANGE_DB)), PREAMP_RANGE_DB) };
    let detail = if auto { t("Automatic: keeps boosts from clipping") } else { t("Fixed for this preset") };
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(PREAMP_ROW_H))
                .row()
                .items_center()
                .gap(px(ROW_GAP))
                .child(div().flex_1().min_w(px(0.0)).flex().flex_col().child(div().text_size(px(text::BODY_S)).font_weight(FontWeight::MEDIUM).child(t("Preamp"))).child(div().text_size(px(text::CAPTION)).text_color(palette.on_surface_variant.hsla()).truncate().child(detail)))
                .child(div().font_features(tabular_nums()).text_size(px(text::BODY_S)).text_color(palette.on_surface_variant.hsla()).child(tf("{value} dB", &[("value", &db_text(shown))])))
                .child(div().id("eq-auto").cursor_pointer().child(switch(auto, palette)).on_click(|_, _, cx| update_settings(cx, |s| s.auto_preamp = !s.auto_preamp))),
        )
        .when(!auto, |el| {
            el.child(div().h(px(PREAMP_SLIDER_H)).flex().items_center().child(crate::kit::slider(PREAMP_KEY, frac_of(preamp, PREAMP_RANGE_DB), palette, move |frac, window, cx| {
                let device = super::current_device(cx);
                update_settings(cx, |s| s.edit(device.as_deref(), |c| c.preamp = value_of(frac, PREAMP_RANGE_DB)));
                slider_model::next_frame(window)
            })))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_read_as_signed_tabular_text() {
        assert_eq!(db_text(3.0), "+3");
        assert_eq!(db_text(-2.5), "\u{2212}2.5");
        assert_eq!(db_text(0.04), "0");
        assert_eq!(db_text(-0.0), "0");
        assert_eq!(db_text(11.96), "+12");
    }

    #[test]
    fn fader_values_map_both_ways() {
        assert_eq!(frac_of(0.0, GAIN_RANGE_DB), 0.5);
        assert_eq!(frac_of(99.0, GAIN_RANGE_DB), 1.0);
        assert_eq!(value_of(0.25, GAIN_RANGE_DB), -6.0);
        assert_eq!(value_of(frac_of(-18.0, PREAMP_RANGE_DB), PREAMP_RANGE_DB), -18.0);
    }

    #[test]
    fn chips_wrap_into_rows() {
        assert_eq!(chip_rows(std::iter::empty()), 1);
        assert_eq!(chip_rows([4, 4, 4].into_iter()), 1);
        // Each chip about 86 px: three fit in a row, the fourth wraps.
        assert_eq!(chip_rows([10; 4].into_iter()), 2);
        assert_eq!(chip_rows([200].into_iter()), 1, "one long chip still one row");
    }

    #[test]
    fn the_curve_is_cached_until_the_gains_change() {
        let mut c = CurveCache { gains: None, points: [0.0; CURVE_POINTS] };
        let flat = [0.0; BAND_COUNT];
        assert!(c.points(&flat).iter().all(|p| p.abs() < 1e-4));
        let mut boost = flat;
        boost[0] = 6.0;
        let a = c.points(&boost);
        assert!(a[0] > 4.0 && a[CURVE_POINTS - 1].abs() < 0.5, "bass up, treble flat");
        // Same gains: the cached points, unchanged.
        c.points[1] = 99.0;
        assert_eq!(c.points(&boost)[1], 99.0);
    }
}
