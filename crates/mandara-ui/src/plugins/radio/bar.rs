//! The bar item: the radio glyph while off; the station's art, a live dot
//! and a now-playing marquee while a station is chosen. The marquee moves
//! only while the station plays, the text is wider than its room and the
//! bar is drawn (a hidden bar schedules no frames); reduced motion keeps
//! it still. Its text is measured once per title, font and size.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Bounds, IntoElement, ParentElement, Pixels, SharedString, Styled, Window, canvas, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_services::radio::{Player, Status};
use mandara_theme::{Color, MandaraPalette};

use super::{BarStyle, existing, settings};
use crate::bidi::Bidi as _;
use crate::icons::icon;
use crate::plugins::panel_fx::{readable, redraw_in};

const ICON_PX: f32 = 15.0;
const ART_PX: f32 = 18.0;
const ART_RADIUS_PX: f32 = 5.0;
const GAP_PX: f32 = 6.0;
const DOT_PX: f32 = 6.0;
/// The live dot breathes between these alphas over this period.
const DOT_ALPHA: (f32, f32) = (0.45, 1.0);
const DOT_PERIOD_S: f32 = 1.6;
/// Marquee frame cadence and the blank between two passes of the text.
const MARQUEE_FRAME: Duration = Duration::from_millis(33);
const MARQUEE_GAP_PX: f32 = 36.0;
/// Hold the start of the title this long before it scrolls.
const MARQUEE_HOLD_S: f32 = 1.5;
/// Drawn this long after the hold ends, so that the scroll has started.
const HOLD_MARGIN: Duration = Duration::from_millis(5);
/// Dot cadence while connecting, buffering or reconnecting.
const DOT_FRAME: Duration = Duration::from_millis(80);

/// The station and the title as last drawn, kept as shared text: a scrolling
/// marquee is drawn many times for each of them.
#[derive(Default)]
struct Names {
    id: SharedString,
    name: SharedString,
    title: Option<SharedString>,
}

impl Names {
    /// Takes over what changed; whatever stays the same is not copied again.
    fn keep(&mut self, id: &str, name: &str, title: Option<&str>) {
        for (kept, now) in [(&mut self.id, id), (&mut self.name, name)] {
            if kept.as_ref() != now {
                *kept = now.to_string().into();
            }
        }
        if self.title.as_deref() != title {
            self.title = title.map(|title| title.to_string().into());
        }
    }
}

#[derive(Default)]
struct Marquee {
    names: Names,
    /// `(text, font, size bits)` measured, and its width.
    key: Option<(SharedString, SharedString, u32)>,
    width: f32,
    /// When this title started (the scroll's clock).
    since: Option<Instant>,
    /// When the dot started breathing: its own clock, because the title's
    /// runs only where the marquee measures (the Full style).
    waiting_since: Option<Instant>,
}

impl Marquee {
    /// When the dot started breathing (`None` and reset when it doesn't).
    fn breathes_since(&mut self, breathing: bool, now: Instant) -> Option<Instant> {
        if !breathing {
            self.waiting_since = None;
            return None;
        }
        Some(*self.waiting_since.get_or_insert(now))
    }
}

/// The dot's alpha `age` seconds after it started breathing.
fn breath(age: f32) -> f32 {
    let t = age / DOT_PERIOD_S * std::f32::consts::TAU;
    DOT_ALPHA.0 + (DOT_ALPHA.1 - DOT_ALPHA.0) * (0.5 + 0.5 * t.cos())
}

thread_local! {
    static MARQUEE: RefCell<Marquee> = RefCell::new(Marquee::default());
}

/// The live dot's colour: coral while playing live, amber while it waits.
fn dot_color(status: Status, buffering: bool, palette: &MandaraPalette) -> Color {
    match status {
        Status::Playing if !buffering => readable(palette.urgent_coral, palette),
        Status::Paused | Status::Stopped => palette.on_surface_variant,
        _ => readable(palette.warning_amber, palette),
    }
}

/// The width of `text` in the bar's font (measured on change only).
fn measure(text: &SharedString, font: &SharedString, size: f32, window: &mut Window) -> f32 {
    MARQUEE.with(|m| {
        let mut m = m.borrow_mut();
        let fresh = m.key.as_ref().is_none_or(|(t, f, s)| t != text || f != font || *s != size.to_bits());
        if fresh {
            let run = gpui::TextRun { len: text.len(), font: gpui::font(font.clone()), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
            m.width = f32::from(window.text_system().layout_line(text, px(size), &[run], None).width);
            m.key = Some((text.clone(), font.clone(), size.to_bits()));
            m.since = Some(Instant::now());
        }
        m.width
    })
}

/// Seconds since the current title appeared.
fn title_age() -> f32 {
    MARQUEE.with(|m| m.borrow().since.map_or(0.0, |s| s.elapsed().as_secs_f32()))
}

/// When a marquee `past_hold` seconds past its hold (negative during it) next
/// looks different.
fn next_step(past_hold: f32) -> Duration {
    if past_hold < 0.0 { Duration::from_secs_f32(-past_hold) + HOLD_MARGIN } else { MARQUEE_FRAME }
}

/// Frees the measured title (the plugin went off, or the station stopped).
pub(super) fn clear() {
    MARQUEE.with(|m| *m.borrow_mut() = Marquee::default());
}

/// The live dot. While the stream waits it breathes on its own, until the
/// player no longer is as drawn: the item is then drawn again.
fn dot(player: Player, status: Status, buffering: bool, since: Option<Instant>, palette: &MandaraPalette) -> AnyElement {
    let color = dot_color(status, buffering, palette);
    let Some(since) = since else {
        return div().size(px(DOT_PX)).flex_none().rounded_full().bg(color.with_alpha(DOT_ALPHA.1).hsla()).into_any_element();
    };
    let paint = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
        window.paint_quad(gpui::fill(bounds, color.with_alpha(breath(since.elapsed().as_secs_f32())).hsla()).corner_radii(px(DOT_PX / 2.0)));
        player.status() == status && player.buffering() == buffering
    };
    canvas(|_, _, _| {}, move |bounds, _, window, cx| window.paint_live(bounds, DOT_FRAME, Rc::new(paint), cx)).size(px(DOT_PX)).flex_none().into_any_element()
}

pub(super) fn render(palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let glyph = || icon("radio", crate::style::bar_icon(ICON_PX), palette.on_surface).into_any_element();
    super::views().track(window);
    let Some(shared) = existing(cx) else { return glyph() };
    let s = settings(cx);
    let player = shared.borrow().player.clone();
    let buffering = player.buffering();
    let (status, chosen) = player.with(|snap| {
        if let Some(tune) = &snap.tune {
            MARQUEE.with(|m| m.borrow_mut().names.keep(&tune.id, &tune.name, snap.title.as_deref()));
        }
        (snap.status, snap.tune.is_some())
    });
    if !chosen || status == Status::Stopped {
        clear();
        return glyph();
    }
    let (id, name, title) = MARQUEE.with(|m| {
        let names = &m.borrow().names;
        (names.id.clone(), names.name.clone(), names.title.clone())
    });
    if s.bar_style == BarStyle::Icon {
        return div().row().items_center().gap(px(GAP_PX)).child(glyph()).when(status.active(), |el| el.child(div().size(px(DOT_PX)).rounded_full().bg(dot_color(status, buffering, palette).hsla()))).into_any_element();
    }
    let category = super::station_category(&id, cx);
    let reduced = crate::state::config(cx).read(cx).get().motion.reduced(mandara_core::spring::system_reduced_motion());
    let live = status == Status::Playing && !buffering;
    // The dot breathes only while it waits (connecting, buffering,
    // reconnecting): playing costs no frames unless the marquee scrolls.
    let breathing = status.active() && !live && !reduced;
    let since = MARQUEE.with(|m| m.borrow_mut().breathes_since(breathing, Instant::now()));
    let art = super::art::tile(&id, &name, category, s.art, crate::style::bar_icon(ART_PX), crate::style::radius(ART_RADIUS_PX), palette);
    let mut row = div().row().items_center().gap(px(GAP_PX)).child(art).child(dot(player, status, buffering, since, palette));
    if s.bar_style == BarStyle::Full {
        let text = title.unwrap_or(name);
        let cfg = crate::state::config(cx).read(cx).snapshot();
        let size = crate::shell::bar_text_px(&cfg);
        let font = crate::fonts::fonts(cx).bar;
        let width = measure(&text, &font, size, window);
        let room = s.bar_width;
        let scroll = width > room && live && s.marquee_px_s > 0.0 && !reduced;
        let label = if scroll {
            let travel = width + MARQUEE_GAP_PX;
            let past_hold = title_age() - MARQUEE_HOLD_S;
            let offset = (past_hold.max(0.0) * s.marquee_px_s) % travel;
            redraw_in(next_step(past_hold), window, cx);
            // Two copies, so the text wraps around without a jump; the
            // marquee runs toward the reading direction's start.
            let sign = if crate::bidi::rtl() { 1.0 } else { -1.0 };
            div()
                .w(px(room))
                .h(px(size * TEXT_LINE))
                .relative()
                .overflow_hidden()
                .child(div().absolute().top_0().left(px(sign * offset)).whitespace_nowrap().text_color(palette.on_surface_variant.hsla()).child(text.clone()))
                .child(div().absolute().top_0().left(px(sign * (offset - travel))).whitespace_nowrap().text_color(palette.on_surface_variant.hsla()).child(text))
                .into_any_element()
        } else {
            div().max_w(px(room)).truncate().whitespace_nowrap().text_color(palette.on_surface_variant.hsla()).child(text).into_any_element()
        };
        row = row.child(label);
    }
    row.into_any_element()
}

/// Line height of the marquee strip as a share of the text size.
const TEXT_LINE: f32 = 1.4;

#[cfg(test)]
mod tests {
    use super::*;

    /// The dot's clock runs in every style (Compact never measures a
    /// title, so the title's clock stays at zero there) and restarts each
    /// time the stream starts waiting again.
    #[test]
    fn the_dot_breathes_on_its_own_clock() {
        let mut m = Marquee::default();
        let start = Instant::now();
        let later = start + Duration::from_millis(400);
        assert_eq!(m.breathes_since(true, start), Some(start));
        assert_eq!(m.breathes_since(true, later), Some(start));
        assert!(m.since.is_none(), "independent of the title's clock");
        assert_eq!(m.breathes_since(false, later), None);
        assert_eq!(m.breathes_since(true, later), Some(later), "a new wait starts from the bright end");
        assert_eq!(breath(0.0), DOT_ALPHA.1);
        assert!((breath(DOT_PERIOD_S / 2.0) - DOT_ALPHA.0).abs() < 1e-3);
    }

    /// Held still, the marquee is drawn once when the hold ends.
    #[test]
    fn a_held_marquee_waits_for_its_start() {
        assert_eq!(next_step(-MARQUEE_HOLD_S), Duration::from_secs_f32(MARQUEE_HOLD_S) + HOLD_MARGIN);
        assert_eq!(next_step(0.0), MARQUEE_FRAME);
        assert_eq!(next_step(9.0), MARQUEE_FRAME);
    }

    #[test]
    fn names_follow_the_station_and_its_title() {
        let mut n = Names::default();
        n.keep("a", "Station A", Some("One"));
        assert_eq!((n.id.as_ref(), n.name.as_ref(), n.title.as_deref()), ("a", "Station A", Some("One")));
        n.keep("b", "Station B", None);
        assert_eq!((n.id.as_ref(), n.name.as_ref(), n.title.as_deref()), ("b", "Station B", None));
    }
}
