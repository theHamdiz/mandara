//! Depth layer 2 of the wallpaper canvas: the typographic desktop clock
//! (Alexandria, tabular numerals), a Gregorian + Hijri date
//! pill, a compact weather summary and a subtle audio ring around the clock
//! that breathes with the music — all tucked between the wallpaper and its
//! foreground subject mask ([`crate::depth`]).
//!
//! Layout and ink decisions are plain functions shared by the
//! GPUI layer (`MANDARA_WALLPAPER_RENDERER=gpui`), the software renderer
//! ([`crate::backdrop`], the default) and [`render_preview`], which composes
//! all three layers offscreen with the software renderer's painters
//! (`mandara msg wallpaper render-preview <png>`).

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use chrono::{Local, NaiveDateTime, TimeDelta, Timelike};
use gpui::{
    AnyElement, App, BoxShadow, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    canvas, div, point, prelude::FluentBuilder as _, px,
};
use image::RgbImage;
use mandara_config::desktop_widgets::Insets;
use mandara_config::{ClockStyle, ShellConfig, WallpaperConfig};
use mandara_core::ToGpui;
use mandara_services::spectrum::BANDS;
use mandara_theme::Color;
use smallvec::SmallVec;

use crate::fonts::{Fonts, tabular_nums};
use crate::icons::icon;
use crate::backdrop::widgets::lingo::Lingo;
use crate::widgets::clock::arabic_numerals;

// ── Layout ───────────────────────────────────────────────────────────────

/// Where everything sits, in logical pixels of the output.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ClockLayout {
    pub center: (f32, f32),
    /// Digit font size.
    pub size: f32,
    pub line_h: f32,
    pub lines: usize,
    pub block_h: f32,
    pub ring_r: f32,
    /// Top edge of the date pill.
    pub pill_top: f32,
    /// Scale for the pill (1.0 on a 1080 px tall output).
    pub k: f32,
}

/// [`layout_in`] with nothing reserved: the clock stays on the output.
pub fn layout(w: f32, h: f32, cfg: &WallpaperConfig) -> ClockLayout {
    layout_in(w, h, cfg, Insets::default())
}

/// Where the clock goes on a `w × h` output, moved (never resized) so its
/// digits and date pill stay fully on the output and clear of `safe` (the
/// bar's exclusive zone): an offset or scale that would push it past an
/// edge pins it to that edge instead.
pub fn layout_in(w: f32, h: f32, cfg: &WallpaperConfig, safe: Insets) -> ClockLayout {
    let mut l = placed(w, h, cfg);
    let (x0, y0, x1, y1) = clock_box(&l, cfg);
    let dx = shift_into(x0, x1, safe.left, w - safe.right);
    let dy = shift_into(y0, y1, safe.top, h - safe.bottom);
    l.center = (l.center.0 + dx, l.center.1 + dy);
    l.pill_top += dy;
    l
}

/// The digits' box, and the date pill's with it: what [`layout_in`] keeps
/// clear of the edges.
pub fn clock_box(l: &ClockLayout, cfg: &WallpaperConfig) -> (f32, f32, f32, f32) {
    let (x0, y0, x1, y1) = digit_box(l, cfg.clock_style);
    if !cfg.show_date {
        return (x0, y0, x1, y1);
    }
    let (px0, _, px1, py1) = pill_box(l);
    (x0.min(px0), y0, x1.max(px1), y1.max(py1))
}

/// How far the span `a..b` must move to lie inside `lo..hi` (centred on it
/// when it is longer).
fn shift_into(a: f32, b: f32, lo: f32, hi: f32) -> f32 {
    if b - a > hi - lo {
        lo + (hi - lo - (b - a)) / 2.0 - a
    } else if a < lo {
        lo - a
    } else if b > hi {
        hi - b
    } else {
        0.0
    }
}

/// The clock where its config puts it (may reach past the edges).
fn placed(w: f32, h: f32, cfg: &WallpaperConfig) -> ClockLayout {
    let base = h * cfg.clock_scale.clamp(0.3, 3.0);
    let (size, line_h, lines) = match cfg.clock_style {
        ClockStyle::Stacked => (0.19 * base, 0.19 * base * 0.84, 2),
        ClockStyle::Classic => (0.14 * base, 0.14 * base * 1.05, 1),
        ClockStyle::Arabic => (0.15 * base, 0.15 * base * 1.3, 1),
    };
    let block_h = line_h * lines as f32;
    let center = (
        cfg.clock_x.clamp(0.0, 1.0) * w,
        cfg.clock_y.clamp(0.0, 1.0) * h,
    );
    let k = (base / 1080.0).clamp(0.55, 2.2);
    let ring_r = if lines == 2 {
        block_h * 0.62
    } else {
        size * 1.35
    };
    ClockLayout {
        center,
        size,
        line_h,
        lines,
        block_h,
        ring_r,
        pill_top: center.1 + block_h / 2.0 + 18.0 * k,
        k,
    }
}

/// The digits' box `(x0, y0, x1, y1)` in logical pixels (approximate
/// widths: tabular digits are ~0.6 em).
pub fn digit_box(l: &ClockLayout, style: ClockStyle) -> (f32, f32, f32, f32) {
    let half_w = l.size
        * match style {
            ClockStyle::Stacked => 0.62,
            ClockStyle::Classic => 1.4,
            ClockStyle::Arabic => 1.25,
        };
    (
        l.center.0 - half_w,
        l.center.1 - l.block_h / 2.0,
        l.center.0 + half_w,
        l.center.1 + l.block_h / 2.0,
    )
}

/// The clock's lines for `now`.
pub fn clock_lines(now: &NaiveDateTime, style: ClockStyle, h24: bool, eastern: bool) -> Vec<String> {
    let hour = if h24 {
        format!("{:02}", now.hour())
    } else {
        let h = now.hour() % 12;
        let h = if h == 0 { 12 } else { h };
        // Stacked digits balance better as two.
        if style == ClockStyle::Stacked {
            format!("{h:02}")
        } else {
            h.to_string()
        }
    };
    let minute = format!("{:02}", now.minute());
    let lines = match style {
        ClockStyle::Stacked => vec![hour, minute],
        ClockStyle::Classic | ClockStyle::Arabic => vec![format!("{hour}:{minute}")],
    };
    if eastern { lines.iter().map(|line| arabic_numerals(line)).collect() } else { lines }
}

/// The depth clock's language, digits and calendar.
pub(crate) fn depth_lingo(clock: &mandara_config::desktop_widgets::ClockWidget, cfg: &ShellConfig) -> Lingo {
    Lingo::of_clock_following(clock, &cfg.datetime, cfg.general.locale.is_rtl())
}

/// What the depth clock's digits and date come from besides the time: a
/// date line is good for as long as this is the same.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct DepthText {
    clock: Option<Lingo>,
    interface: mandara_i18n::Lang,
    /// Day and month names may have a language of their own.
    names: chrono::Locale,
    hijri_offset: i64,
}

impl DepthText {
    pub(crate) fn of(cfg: &ShellConfig) -> Self {
        Self {
            clock: cfg.desktop.widgets.depth_clock().map(|(_, clock)| depth_lingo(clock, cfg)),
            interface: mandara_i18n::language(),
            names: crate::widgets::clock::locale(),
            hijri_offset: hijri_offset(cfg),
        }
    }

    pub(crate) fn eastern(&self) -> bool {
        self.clock.is_some_and(|clock| clock.eastern)
    }
}

/// Whether the depth clock writes Eastern Arabic digits.
pub fn depth_eastern(cfg: &ShellConfig) -> bool {
    DepthText::of(cfg).eastern()
}

// ── Ink ──────────────────────────────────────────────────────────────────

/// Clock colours chosen against what is behind the clock.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Ink {
    pub fg: Color,
    /// Soft glow behind the block, opposite of `fg`, for legibility.
    pub halo: Color,
    pub accent: Color,
    pub light: bool,
}

/// Mean colour of the wallpaper around the clock (`thumb` is a small copy;
/// `center` and `half` are fractions of the frame).
pub fn region_tone(thumb: &RgbImage, center: (f32, f32), half: (f32, f32)) -> Color {
    let (w, h) = (thumb.width() as f32, thumb.height() as f32);
    let x0 = ((center.0 - half.0) * w).clamp(0.0, w - 1.0) as u32;
    let x1 = ((center.0 + half.0) * w).clamp(1.0, w) as u32;
    let y0 = ((center.1 - half.1) * h).clamp(0.0, h - 1.0) as u32;
    let y1 = ((center.1 + half.1) * h).clamp(1.0, h) as u32;
    let (mut sum, mut n) = ([0.0f64; 3], 0.0f64);
    for y in y0..y1.max(y0 + 1) {
        for x in x0..x1.max(x0 + 1) {
            let p = thumb
                .get_pixel(x.min(thumb.width() - 1), y.min(thumb.height() - 1))
                .0;
            sum = [
                sum[0] + p[0] as f64,
                sum[1] + p[1] as f64,
                sum[2] + p[2] as f64,
            ];
            n += 1.0;
        }
    }
    let avg = |c: f64| (c / n.max(1.0)).round() as u8;
    Color::from_rgba8(avg(sum[0]), avg(sum[1]), avg(sum[2]), 255)
}

/// Light ink over dark backdrops and vice versa, tinted toward the backdrop
/// hue; the accent (audio ring) comes from the theme's primary.
pub fn ink_for(tone: Option<Color>, primary: Color) -> Ink {
    let tone = tone.unwrap_or(Color::oklch(0.3, 0.02, 250.0));
    let hue = tone.hue();
    let tint = (tone.chroma() * 0.35).min(0.025);
    let light = tone.lightness() < 0.66;
    if light {
        Ink {
            fg: Color::oklch(0.97, tint, hue).with_alpha(0.95),
            halo: Color::oklch(0.12, tint, hue).with_alpha(0.16),
            accent: tinted_ink(primary, light),
            light,
        }
    } else {
        Ink {
            fg: Color::oklch(0.2, tint.max(0.015), hue).with_alpha(0.92),
            halo: Color::oklch(0.98, tint, hue).with_alpha(0.22),
            accent: tinted_ink(primary, light),
            light,
        }
    }
}

/// `color` as coloured ink: light over a dark backdrop (`light`), dark over
/// a light one.
pub fn tinted_ink(color: Color, light: bool) -> Color {
    let (from, to) = if light { LIGHT_INK_L } else { DARK_INK_L };
    color.with_lightness(color.lightness().clamp(from, to))
}

/// Lightness of coloured ink over dark and over light backdrops.
const LIGHT_INK_L: (f32, f32) = (0.78, 0.88);
const DARK_INK_L: (f32, f32) = (0.38, 0.5);

// ── Date & weather ───────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct DateLine {
    /// The Gregorian date (empty when the clock's calendar leaves it out).
    pub gregorian: String,
    /// The Hijri `(day, month, year)` (empty when left out): in Arabic
    /// when `hijri_arabic`, else in the clock's language; its digits are
    /// [`Lingo::hijri_digits`].
    pub hijri_ar: (String, String, String),
    pub hijri_arabic: bool,
    /// The clock's language reads from the right: so do the pill's parts.
    pub rtl: bool,
    /// e.g. `5 Jumada al-Ula 1448` (for the preview renderer).
    pub hijri_latin: String,
    /// `(icon, temperature, condition)`.
    pub weather: Option<(&'static str, String, String)>,
}

impl DateLine {
    /// Neither a date nor the weather: no line is drawn.
    pub fn is_empty(&self) -> bool {
        self.gregorian.is_empty() && self.hijri_ar.1.is_empty() && self.weather.is_none()
    }
}

/// Today's Hijri date `(year, month, day)`: the Islamic day begins at
/// Maghrib (prayer times and the Hijri correction from the Prayer
/// plugin's settings).
pub fn hijri_today(cfg: &ShellConfig, cx: &App) -> (i64, usize, i64) {
    let now = Local::now().naive_local();
    let maghrib = crate::plugins::prayer::today(cx).get(mandara_services::prayer::Prayer::Maghrib);
    crate::plugins::prayer::hijri(
        now.date() + TimeDelta::days(hijri_offset(cfg) + (now.time() >= maghrib) as i64),
    )
}

/// The days the Hijri date was set apart from the computed one.
pub fn hijri_offset(cfg: &ShellConfig) -> i64 {
    cfg.plugins.setting(crate::plugins::prayer::ID, "hijri_offset", 0)
}

/// The temperature of a preview without the weather, °C.
const EXAMPLE_TEMP_C: f32 = 21.0;

/// Today's date line. The Islamic day begins at Maghrib (prayer times from
/// the Prayer plugin's settings, including its Hijri correction).
pub fn date_line(cfg: &ShellConfig, show_weather: bool, cx: &App) -> DateLine {
    let now = Local::now().naive_local();
    let hijri = hijri_today(cfg, cx);
    let (y, m, d) = hijri;
    let (latin, _) = crate::plugins::prayer::HIJRI_MONTHS
        [m.clamp(1, crate::plugins::prayer::HIJRI_MONTHS.len()) - 1];
    // The depth clock's own digits, calendar and language.
    let clock = cfg
        .desktop
        .widgets
        .depth_clock()
        .map(|(_, c)| c.clone())
        .unwrap_or_else(|| {
            mandara_config::desktop_widgets::ClockWidget::with_face(
                mandara_config::desktop_widgets::ClockFace::from_depth_style(
                    cfg.wallpaper.clock_style,
                ),
            )
        });
    let l = depth_lingo(&clock, cfg);
    let weather = show_weather
        .then(|| match crate::hub::try_hub(cx) {
            Some(hub) => hub.read(cx).weather.weather.as_ref().map(|w| (w.condition, w.is_day, w.temp)),
            // Studio on its own doesn't ask for the weather: an example.
            None => Some((mandara_services::weather::Condition::PartlyCloudy, true, EXAMPLE_TEMP_C)),
        })
        .flatten()
        .map(|(condition, day, temp)| {
            (
                crate::plugins::weather::condition_icon(condition, day),
                l.digits(cfg.units().format_degrees(temp)),
                l.word(condition.key()),
            )
        });
    let calendar = l.calendar;
    DateLine {
        gregorian: if calendar.gregorian() {
            l.date(&now.date(), mandara_i18n::tk("%A, %-d %B"))
        } else {
            String::new()
        },
        hijri_ar: if calendar.hijri() {
            (l.hijri_digits(d), l.hijri_month(m), l.hijri_digits(y))
        } else {
            Default::default()
        },
        hijri_arabic: l.hijri_in_arabic || l.arabic(),
        rtl: l.rtl,
        hijri_latin: format!("{d} {} {y}", mandara_i18n::tr(latin)),
        weather,
    }
}

// ── Live layer (GPUI) ────────────────────────────────────────────────────

/// Everything one frame of the clock layer needs.
pub struct ClockFrame {
    pub layout: ClockLayout,
    pub lines: Vec<String>,
    pub style: ClockStyle,
    pub ink: Ink,
    pub date: Option<DateLine>,
    /// Live spectrum (while music plays and the desktop is visible).
    pub bands: Option<[f32; BANDS]>,
    /// Ring visibility `0..=1` (fades in / out with the music).
    pub ring: f32,
    pub fonts: Fonts,
    pub width: f32,
}

/// Radius of the audio ring at angle fraction `t` (`0..1`, clockwise from
/// the top), mirrored left / right so bass sits at the top.
pub fn ring_radius(r: f32, bands: &[f32], t: f32, amp: f32) -> f32 {
    if bands.is_empty() {
        return r;
    }
    let u = if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
    let f = u * (bands.len() - 1) as f32;
    let (i, frac) = (f.floor() as usize, f.fract());
    let v = bands[i] * (1.0 - frac) + bands[(i + 1).min(bands.len() - 1)] * frac;
    r + amp * v.clamp(0.0, 1.0).powf(1.3)
}

/// Points of a full turn of the ring.
const RING_STEPS: usize = 144;
/// How far the middle of the ring's line ends from the date pill, logical px.
pub const RING_CLEAR: f32 = 1.0;

/// The points of the ring between two turns ([`ring_arcs`]), both included.
/// Those between are the same in every arc, to the last bit.
pub fn ring_turns((from, to): (f32, f32)) -> impl DoubleEndedIterator<Item = f32> {
    let steps = RING_STEPS as f32;
    let between = (from * steps).floor() as i32 + 1..(to * steps).ceil() as i32;
    std::iter::once(from).chain(between.map(move |i| i.rem_euclid(RING_STEPS as i32) as f32 / steps)).chain(std::iter::once(to))
}

/// The arcs of the ring that show, as turns clockwise from the top: where
/// `away`, the distance of the ring at a turn from what covers it (negative
/// under it), is above 0. Their ends lie between two points of the ring, so
/// they glide with the music. An arc over the top starts below 0; the whole
/// ring is `(0, 1)`.
pub fn ring_arcs(away: impl Fn(f32) -> f32) -> SmallVec<[(f32, f32); 3]> {
    let mut arcs = SmallVec::<[(f32, f32); 3]>::new();
    let mut before = away(0.0);
    let mut start = (before > 0.0).then_some(0.0);
    for i in 1..=RING_STEPS {
        let now = away(i as f32 / RING_STEPS as f32);
        let edge = (i as f32 - now.abs() / (now.abs() + before.abs())) / RING_STEPS as f32;
        match start {
            None if now > 0.0 => start = Some(edge),
            Some(from) if now <= 0.0 => {
                arcs.push((from, edge));
                start = None;
            }
            _ => {}
        }
        before = now;
    }
    if let Some(from) = start {
        match arcs.first_mut() {
            Some(first) if first.0 == 0.0 => first.0 = from - 1.0,
            _ => arcs.push((from, 1.0)),
        }
    }
    arcs
}

/// Distance of a point from the date pill `(left, top, width, height)`,
/// negative inside it.
pub fn off_pill((x, y): (f32, f32), (left, top, w, h): (f32, f32, f32, f32)) -> f32 {
    let r = h / 2.0;
    let dx = ((x - left - w / 2.0).abs() - (w / 2.0 - r)).max(0.0);
    let dy = y - top - r;
    (dx * dx + dy * dy).sqrt() - r
}

fn pill_dot(ink: &Ink) -> impl IntoElement {
    div()
        .size(px(3.0))
        .rounded_full()
        .bg(ink.fg.with_alpha(0.45).hsla())
}

fn date_pill(d: &DateLine, ink: &Ink, fonts: &Fonts, k: f32) -> AnyElement {
    let surface = if ink.light {
        Color::oklch(0.1, 0.0, 0.0).with_alpha(0.2)
    } else {
        Color::oklch(1.0, 0.0, 0.0).with_alpha(0.38)
    };
    div()
        .h(px(34.0 * k))
        .px(px(16.0 * k))
        .rounded_full()
        .bg(surface.hsla())
        .border_1()
        .border_color(ink.fg.with_alpha(0.14).hsla())
        .flex()
        .when(d.rtl, |el| el.flex_row_reverse())
        .items_center()
        .gap(px(10.0 * k))
        .text_size(px(14.0 * k))
        .text_color(ink.fg.hsla())
        .font_family(fonts.ui.clone())
        .font_weight(FontWeight::MEDIUM)
        .font_features(tabular_nums())
        .whitespace_nowrap()
        .when(!d.gregorian.is_empty(), |el| el.child(d.gregorian.clone()))
        .when(!d.gregorian.is_empty() && !d.hijri_ar.1.is_empty(), |el| {
            el.child(pill_dot(ink))
        })
        // Arabic among left-to-right parts reads from the right by hand.
        .when(!d.hijri_ar.1.is_empty(), |el| {
            let (day, month, year) = d.hijri_ar.clone();
            let parts = if d.hijri_arabic && !d.rtl {
                [year, month, day]
            } else {
                [day, month, year]
            };
            el.child(
                div()
                    .flex()
                    .when(d.rtl, |el| el.flex_row_reverse())
                    .items_center()
                    .gap(px(5.0 * k))
                    .when(d.hijri_arabic, |el| el.font_family(fonts.arabic.clone()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(parts),
            )
        })
        .when_some(d.weather.clone(), |el, (icon_name, temp, label)| {
            el.child(pill_dot(ink)).child(
                div()
                    .flex()
                    .when(d.rtl, |el| el.flex_row_reverse())
                    .items_center()
                    .gap(px(6.0 * k))
                    .child(icon(icon_name, 15.0 * k, ink.fg))
                    .child(temp)
                    .child(div().opacity(0.75).child(label)),
            )
        })
        .into_any_element()
}

/// The date pill's box `(x0, y0, x1, y1)` in logical pixels (its width
/// estimated: the live pill sizes to its text).
pub fn pill_box(l: &ClockLayout) -> (f32, f32, f32, f32) {
    let half = 230.0 * l.k;
    (
        l.center.0 - half,
        l.pill_top,
        l.center.0 + half,
        l.pill_top + 34.0 * l.k,
    )
}

/// The clock layer (digits, halo, ring) filling its full-output parent,
/// and the date pill as a separate full-output layer so the caller can lift
/// it above the subject when the subject would hide it.
pub fn element(f: ClockFrame) -> (AnyElement, Option<AnyElement>) {
    let ClockFrame {
        layout: l,
        lines,
        style,
        ink,
        date,
        bands,
        ring,
        fonts,
        width,
    } = f;
    let (cx0, cy0) = l.center;
    let family: SharedString = if style == ClockStyle::Arabic {
        fonts.arabic.clone()
    } else {
        fonts.display.clone()
    };
    let weight = match style {
        ClockStyle::Stacked => FontWeight::BOLD,
        ClockStyle::Classic => FontWeight::LIGHT,
        ClockStyle::Arabic => FontWeight::SEMIBOLD,
    };
    let box_w = width * 0.9;
    let accent = ink.accent;
    let date = date.filter(|d| !d.is_empty());
    // Where the date pill was laid out: the ring leaves it out.
    let pill_at = Rc::new(Cell::new(None));
    let under = pill_at.clone();
    let ring_el = (ring > 0.01).then(|| {
        let bands = bands.map(|b| b.to_vec()).unwrap_or_default();
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let (ox, oy) = (f32::from(b.origin.x) + cx0, f32::from(b.origin.y) + cy0);
                let circle = |r_of: &dyn Fn(f32) -> f32, width: f32| {
                    let at = |t: f32| {
                        let a = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                        let r = r_of(t.rem_euclid(1.0));
                        (ox + r * a.cos(), oy + r * a.sin())
                    };
                    let mut pb = gpui::PathBuilder::stroke(px(width));
                    for arc in ring_arcs(|t| under.get().map_or(1.0, |pill| off_pill(at(t), pill) - RING_CLEAR)) {
                        for (i, t) in ring_turns(arc).enumerate() {
                            let (x, y) = at(t);
                            let p = point(px(x), px(y));
                            if i == 0 { pb.move_to(p) } else { pb.line_to(p) }
                        }
                    }
                    pb.build().ok()
                };
                if let Some(path) = circle(&|_| l.ring_r, 1.0) {
                    window.paint_path(path, accent.with_alpha(0.16 * ring).hsla());
                }
                let amp = l.ring_r * 0.09;
                if let Some(path) = circle(&|t| ring_radius(l.ring_r, &bands, t, amp), 2.0) {
                    window.paint_path(path, accent.with_alpha(0.5 * ring).hsla());
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    });
    let clock = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .when_some(ring_el, |el, r| el.child(r))
        // Legibility halo (shadow only; the box itself is transparent).
        .child(
            div()
                .absolute()
                .left(px(cx0 - l.size * 1.2))
                .top(px(cy0 - l.block_h * 0.42))
                .w(px(l.size * 2.4))
                .h(px(l.block_h * 0.84))
                .rounded(px(crate::style::radius(l.size)))
                .shadow(vec![BoxShadow {
                    color: ink.halo.hsla(),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(l.size * 0.9),
                    spread_radius: px(0.0),
                    inset: false,
                }]),
        )
        .child(
            div()
                .absolute()
                .left(px(cx0 - box_w / 2.0))
                .top(px(cy0 - l.block_h / 2.0))
                .w(px(box_w))
                .h(px(l.block_h))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .font_family(family)
                .font_weight(weight)
                .font_features(tabular_nums())
                .text_size(px(l.size))
                .line_height(px(l.line_h))
                .text_color(ink.fg.hsla())
                .whitespace_nowrap()
                .children(lines.into_iter().map(|s| div().child(s))),
        )
        .into_any_element();
    let pill = date.map(|d| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(cx0 - box_w / 2.0))
                    .top(px(l.pill_top))
                    .w(px(box_w))
                    .flex()
                    .justify_center()
                    .child(div().relative().child(date_pill(&d, &ink, &fonts, l.k)).child(
                        canvas(
                            move |b, _, _| pill_at.set(Some((f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)))),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )),
            )
            .into_any_element()
    });
    (clock, pill)
}

// ── Offscreen preview ────────────────────────────────────────────────────

/// Inputs for [`render_preview`] (gathered on the UI thread).
pub struct PreviewInput {
    pub wallpaper: PathBuf,
    pub out: PathBuf,
    /// Physical pixels, and the output scale they stand for.
    pub size: (u32, u32),
    pub scale: f32,
    pub cfg: WallpaperConfig,
    pub lines: Vec<String>,
    pub date: Option<DateLine>,
    /// The clock's digits take turns in two colours ([`crate::backdrop::two_tone`]).
    pub two_tone: bool,
    pub fonts: Fonts,
    pub primary: Color,
    /// Desktop widgets drawn with the clock.
    pub widgets: crate::backdrop::widgets::WidgetScene,
}

/// Subject coverage of the date pill above which it is lifted over layer 3.
/// Any real overlap: the digits may tuck behind the subject, but the date
/// is text to read, and even a thin antler or spire hides whole words.
pub const PILL_LIFT: f32 = 0.02;

/// Composes the three depth layers offscreen into a PNG at `input.out`
/// with the live software renderer's painters ([`crate::backdrop`]), so
/// the preview is what the desktop shows. Returns a JSON summary.
pub fn render_preview(input: PreviewInput) -> Result<serde_json::Value, String> {
    crate::backdrop::render_preview(&input)
}

/// Parses `WIDTHxHEIGHT`.
pub fn parse_size(s: &str) -> Option<(u32, u32)> {
    let s = s.split_once('@').map_or(s, |(size, _)| size);
    let (a, b) = s.split_once(['x', 'X'])?;
    let (w, h) = (a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?);
    ((64..=8192).contains(&w) && (64..=8192).contains(&h)).then_some((w, h))
}

/// The scale in `WIDTHxHEIGHT@SCALE` (1 when absent or invalid).
pub fn parse_scale(s: &str) -> f32 {
    s.split_once('@')
        .and_then(|(_, k)| k.trim().parse::<f32>().ok())
        .filter(|k| (0.5..=4.0).contains(k))
        .unwrap_or(1.0)
}

/// `~`-expanded output path for the preview.
pub fn preview_path(raw: &str) -> PathBuf {
    let p = mandara_config::paths::expand_tilde(raw);
    if p.extension().is_none() {
        p.with_extension("png")
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn clock_lines_follow_style_and_hour_cycle() {
        let t = NaiveDate::from_ymd_opt(2026, 10, 27)
            .unwrap()
            .and_hms_opt(21, 5, 0)
            .unwrap();
        assert_eq!(clock_lines(&t, ClockStyle::Stacked, true, false), ["21", "05"]);
        assert_eq!(clock_lines(&t, ClockStyle::Classic, false, false), ["9:05"]);
        assert_eq!(clock_lines(&t, ClockStyle::Arabic, true, true), ["٢١:٠٥"]);
        assert_eq!(clock_lines(&t, ClockStyle::Arabic, true, false), ["21:05"]);
        let midnight = t.date().and_hms_opt(0, 30, 0).unwrap();
        assert_eq!(
            clock_lines(&midnight, ClockStyle::Classic, false, false),
            ["12:30"]
        );
    }

    #[test]
    fn a_date_line_is_made_anew_for_other_digits_dates_and_languages() {
        use mandara_config::desktop_widgets::{Calendar, ClockFace, ClockWidget, DesktopWidget, Numerals, WidgetKind};
        use mandara_i18n::{Lang, with_language};
        let mut cfg = ShellConfig::default();
        cfg.desktop.widgets.items = vec![DesktopWidget { kind: WidgetKind::Clock(ClockWidget::with_face(ClockFace::Stacked)), ..Default::default() }];
        let before = with_language(Some(Lang::En), || DepthText::of(&cfg));
        let own = |cfg: &mut ShellConfig, set: fn(&mut mandara_config::desktop_widgets::TextOptions)| set(cfg.desktop.widgets.items[0].kind.locale_mut().unwrap());
        let changes: [&dyn Fn(&mut ShellConfig); 7] = [
            &|cfg| cfg.datetime.desktop_numerals = Numerals::EasternArabic,
            &|cfg| cfg.datetime.desktop_calendar = Calendar::Hijri,
            &|cfg| own(cfg, |text| text.numerals = Numerals::EasternArabic),
            &|cfg| own(cfg, |text| text.calendar = Calendar::Both),
            &|cfg| own(cfg, |text| text.hijri_in_arabic = Some(true)),
            &|cfg| own(cfg, |text| text.language = "de".into()),
            &|cfg| drop(cfg.plugins.settings.entry(crate::plugins::prayer::ID.into()).or_default().insert("hijri_offset".into(), 1.into())),
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut cfg = cfg.clone();
            change(&mut cfg);
            assert_ne!(with_language(Some(Lang::En), || DepthText::of(&cfg)), before, "{i}");
        }
        assert_ne!(with_language(Some(Lang::De), || DepthText::of(&cfg)), before);
        cfg.general.clock_24h ^= true;
        assert_eq!(with_language(Some(Lang::En), || DepthText::of(&cfg)), before, "what the date isn't made of");
    }

    #[test]
    fn a_depth_clock_reads_the_same_with_and_without_a_copy_of_its_text() {
        use mandara_config::desktop_widgets::{Calendar, ClockFace, ClockWidget, Numerals, TextOptions};
        use mandara_i18n::{Lang, with_language};
        let mut cfg = ShellConfig::default();
        for (interface, language, face) in [(Lang::En, "", ClockFace::Arabic), (Lang::Ar, "", ClockFace::Stacked), (Lang::Fa, "en", ClockFace::Classic), (Lang::En, "ur", ClockFace::Arabic)] {
            for numerals in Numerals::ALL {
                for calendar in Calendar::ALL {
                    (cfg.datetime.desktop_numerals, cfg.datetime.desktop_calendar) = (numerals, calendar);
                    let mut clock = ClockWidget::with_face(face);
                    clock.locale = TextOptions { language: language.into(), ..Default::default() };
                    let copied = ClockWidget { locale: clock.locale.following(&cfg.datetime), ..clock.clone() };
                    with_language(Some(interface), || {
                        assert_eq!(depth_lingo(&clock, &cfg), Lingo::of_clock(&copied, cfg.general.locale.is_rtl()), "{interface:?} {language} {numerals:?} {calendar:?}");
                    });
                }
            }
        }
    }

    #[test]
    fn layout_scales_and_anchors() {
        let cfg = WallpaperConfig::default();
        let l = layout(1920.0, 1080.0, &cfg);
        assert_eq!(l.center, (960.0, 1080.0 * cfg.clock_y));
        assert!(l.pill_top > l.center.1 + l.block_h / 2.0);
        let big = layout(
            1920.0,
            1080.0,
            &WallpaperConfig {
                clock_scale: 2.0,
                ..cfg.clone()
            },
        );
        assert!((big.size / l.size - 2.0).abs() < 1e-4);
        let classic = layout(
            1920.0,
            1080.0,
            &WallpaperConfig {
                clock_style: ClockStyle::Classic,
                ..cfg
            },
        );
        assert_eq!(classic.lines, 1);
    }

    #[test]
    fn the_clock_stays_on_screen_and_clear_of_the_bar() {
        // An Eastern Arabic depth clock pinned near the top edge (as an
        // earlier look placed it): its digits must not reach under the bar.
        let cfg = WallpaperConfig {
            clock_style: ClockStyle::Arabic,
            clock_y: 0.07,
            show_date: true,
            ..WallpaperConfig::default()
        };
        for (w, h, zone) in [
            (1920.0, 1080.0, 40.0),
            (3840.0, 2160.0, 40.0),
            (1280.0, 720.0, 32.0),
        ] {
            let safe = Insets {
                top: zone,
                ..Insets::default()
            };
            let l = layout_in(w, h, &cfg, safe);
            let (x0, y0, x1, y1) = digit_box(&l, cfg.clock_style);
            let (_, _, _, pill_bottom) = pill_box(&l);
            assert!(
                y0 >= zone - 1e-3,
                "{w}x{h}: digits start at {y0}, under the bar"
            );
            assert!(
                x0 >= 0.0 && x1 <= w && y1 <= h && pill_bottom <= h,
                "{w}x{h}"
            );
            assert!(
                (l.pill_top - (l.center.1 + l.block_h / 2.0 + 18.0 * l.k)).abs() < 1e-3,
                "the pill moves with the digits"
            );
        }
        // A clock already inside is left where it is.
        let centred = WallpaperConfig {
            clock_style: ClockStyle::Arabic,
            ..WallpaperConfig::default()
        };
        assert_eq!(
            layout_in(
                1920.0,
                1080.0,
                &centred,
                Insets {
                    top: 40.0,
                    ..Insets::default()
                }
            ),
            layout(1920.0, 1080.0, &centred)
        );
        // The bottom edge holds it in too (date pill included).
        let low = WallpaperConfig {
            clock_y: 1.0,
            show_date: true,
            ..WallpaperConfig::default()
        };
        let l = layout(1920.0, 1080.0, &low);
        assert!((pill_box(&l).3 - 1080.0).abs() < 1e-3, "{:?}", pill_box(&l));
    }

    #[test]
    fn ink_contrasts_with_the_backdrop() {
        let primary = Color::oklch(0.6, 0.15, 200.0);
        let dark = ink_for(Some(Color::oklch(0.25, 0.05, 250.0)), primary);
        assert!(dark.light && dark.fg.lightness() > 0.9);
        let bright = ink_for(Some(Color::oklch(0.9, 0.03, 80.0)), primary);
        assert!(!bright.light && bright.fg.lightness() < 0.3);
        let thumb = RgbImage::from_fn(16, 16, |x, _| {
            if x < 8 {
                image::Rgb([0, 0, 0])
            } else {
                image::Rgb([255, 255, 255])
            }
        });
        assert!(region_tone(&thumb, (0.25, 0.5), (0.2, 0.4)).lightness() < 0.1);
        assert!(region_tone(&thumb, (0.75, 0.5), (0.2, 0.4)).lightness() > 0.9);
    }

    #[test]
    fn ring_breathes_with_bands() {
        assert_eq!(ring_radius(100.0, &[], 0.3, 10.0), 100.0);
        let bands = [1.0, 0.0];
        assert!(
            (ring_radius(100.0, &bands, 0.0, 10.0) - 110.0).abs() < 1e-3,
            "bass at the top"
        );
        assert!((ring_radius(100.0, &bands, 0.5, 10.0) - 100.0).abs() < 1e-3);
        assert!(
            (ring_radius(100.0, &bands, 0.25, 10.0) - ring_radius(100.0, &bands, 0.75, 10.0)).abs()
                < 1e-3,
            "mirrored"
        );
    }

    #[test]
    fn the_ring_opens_where_it_is_covered() {
        assert_eq!(ring_arcs(|_| 1.0).as_slice(), [(0.0, 1.0)]);
        assert!(ring_arcs(|_| -1.0).is_empty());
        let points: Vec<f32> = ring_turns((0.0, 1.0)).collect();
        assert_eq!((points.len(), points[36], points[144]), (145, 0.25, 1.0));
        // Covered at the bottom: one arc over the top.
        let arcs = ring_arcs(|t| (t - 0.5).abs() - 0.1);
        assert_eq!(arcs.len(), 1);
        assert!((arcs[0].0 + 0.4).abs() < 1e-4 && (arcs[0].1 - 0.4).abs() < 1e-4, "{arcs:?}");
        // It also shows below a flat line it crosses twice.
        assert_eq!(ring_arcs(|t| ((t - 0.5).abs() - 0.1).abs() - 0.05).len(), 2);
    }

    /// The ends move with the music by what the ring moves, never by a step.
    #[test]
    fn the_ends_of_the_ring_glide() {
        let (pill, r) = ((-110.0, 95.0, 220.0, 34.0), 120.0);
        let ends = |loud: f32| {
            let arcs = ring_arcs(|t| {
                let (a, r) = (t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2, ring_radius(r, &[loud; 4], t, r * 0.09));
                off_pill((r * a.cos(), r * a.sin()), pill)
            });
            assert!(!arcs.is_empty());
            arcs[0]
        };
        let mut before = ends(0.0);
        for i in 1..=400 {
            let now = ends(i as f32 / 400.0);
            let moved = (now.0 - before.0).abs().max((now.1 - before.1).abs()) * std::f32::consts::TAU * r;
            assert!(moved < 0.5, "{moved} px at {i}");
            before = now;
        }
    }

    #[test]
    fn parses_sizes_and_paths() {
        assert_eq!(parse_size("2560x1440"), Some((2560, 1440)));
        assert_eq!(parse_size("10x10"), None);
        assert_eq!(parse_size("3840x2160@1.5"), Some((3840, 2160)));
        assert_eq!(parse_scale("3840x2160@1.5"), 1.5);
        assert_eq!(parse_scale("2560x1440"), 1.0);
        assert!(preview_path("/tmp/x").ends_with("x.png"));
    }
}
