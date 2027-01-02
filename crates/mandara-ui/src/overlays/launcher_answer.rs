//! The card an answer gets at the head of the launcher's results: a sum, a
//! conversion, a color, or the system's own card (`fetch`).
//!
//! It is the first result and as tall as its content asks; every launcher
//! look shows it above its rows, in the materials of the design language.

use gpui::{AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk};
use mandara_theme::{Color, MandaraPalette};

use super::{Effect, Item, LauncherView, Press};
use crate::answers::{self, Answer, Kind};
use crate::bidi::Bidi as _;
use crate::components::badges;
use crate::components::glass::{self, Lit as _};
use crate::components::shapes::Shape;
use crate::desktop_info::Facts;
use crate::icons::icon;
use crate::kit::{text, tokens};
use crate::m3::{self, Tone};
use crate::plugins::panel_fx::{self, readable, wash};

const RADIUS: f32 = 16.0;
const PAD: f32 = 14.0;
/// Room under the card, before the first row.
const BELOW: f32 = 8.0;
const BADGE: f32 = 52.0;
const ASKED_H: f32 = 18.0;
const VALUE_PX: f32 = 27.0;
const VALUE_H: f32 = 36.0;
const CHIP_H: f32 = 28.0;
const CHIPS_GAP: f32 = 10.0;
/// The system's card: its logo, a line of facts, and a meter with its label.
const LOGO: f32 = 60.0;
const FACT_H: f32 = 44.0;
const FACT_ROWS: f32 = 4.0;
const METERS_H: f32 = 30.0;
const METER_H: f32 = 6.0;
const DOT: f32 = 14.0;
const COLUMN_GAP: f32 = 20.0;
/// The ring of a chosen card.
const RING_ALPHA: f32 = 0.55;
/// The quieter writing on a filled card.
const SOFT_ALPHA: f32 = 0.78;

/// The first result when it is an answer, and how tall its card is.
pub(super) fn lead_h(results: &[Item]) -> Option<f32> {
    let card = match results.first()? {
        Item::Answer(a) => PAD * 2.0 + ASKED_H + VALUE_H + if a.also.is_empty() { 0.0 } else { CHIPS_GAP + CHIP_H },
        Item::System(_) => PAD * 2.0 + LOGO + tokens::MD + FACT_H * FACT_ROWS + tokens::SM + METERS_H,
        _ => return None,
    };
    Some(card + BELOW)
}

/// The facts of the system's card in reading order: what each is called
/// (`tk` text) and its value. A fact nobody could tell is left out.
pub(super) fn facts(f: &Facts) -> Vec<(&'static str, String)> {
    let i = &f.info;
    let packages = f.packages.iter().map(|(by, n)| format!("{n} ({by})")).collect::<Vec<_>>().join(", ");
    [
        (tk("Kernel"), i.kernel.clone()),
        (tk("Uptime"), crate::widgets::system::format_uptime(i.uptime_s)),
        (tk("Packages"), packages),
        (tk("Shell"), i.shell.clone()),
        (tk("Compositor"), i.desktop.clone()),
        (tk("Display"), i.screen_full.clone()),
        (tk("Processor"), i.cpu.clone()),
        (tk("Graphics"), i.gpu.clone()),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect()
}

/// The card as text, for Enter.
pub(super) fn written(f: &Facts) -> String {
    let mut out = format!("{}@{}\nOS: {}\nMandara: {}\n", f.info.user, f.info.host, f.info.os, env!("CARGO_PKG_VERSION"));
    for (name, value) in facts(f) {
        out.push_str(&format!("{name}: {value}\n"));
    }
    for (name, pair) in [("Memory", f.info.memory), ("Disk", f.disk)] {
        if pair.1 > 0 {
            out.push_str(&format!("{name}: {}\n", share(pair)));
        }
    }
    out
}

fn share((used, total): (u64, u64)) -> String {
    use crate::widgets::system::format_bytes;
    format!("{} / {}", format_bytes(used), format_bytes(total))
}

/// The colors of a card: its plate, its badge, its text and its quieter text.
struct Ink {
    plate: Color,
    badge: Tone,
    text: Color,
    soft: Color,
    accent: Color,
}

fn ink(chosen: bool, p: &MandaraPalette) -> Ink {
    if m3::on() {
        // Filled like the chosen row of a list.
        if chosen {
            let plate = Tone::secondary_container(p);
            return Ink { plate: plate.bg, badge: Tone::primary(p), text: plate.fg, soft: plate.fg.with_alpha(SOFT_ALPHA), accent: p.primary };
        }
        return Ink { plate: Tone::surface_highest(p).bg, badge: Tone::primary_container(p), text: p.on_surface, soft: p.on_surface_variant, accent: p.primary };
    }
    let accent = readable(p.primary, p);
    Ink { plate: wash(panel_fx::WASH_SOFT, p), badge: Tone { bg: accent.with_alpha(panel_fx::alpha(panel_fx::TINT_FILL, p)), fg: accent }, text: p.on_surface, soft: p.on_surface_variant, accent }
}

/// The plate of a card, ringed while it is the chosen result.
fn plate(h: f32, chosen: bool, ink: &Ink) -> Div {
    let r = if m3::on() { m3::corner(m3::CORNER_L) } else { px(crate::style::radius(RADIUS)) };
    div()
        .relative()
        .h(px(h - BELOW))
        .w_full()
        .rounded(r)
        .overflow_hidden()
        .bg(ink.plate.hsla())
        .lit(r)
        .p(px(PAD))
        .border_1()
        .border_color(if chosen && !m3::on() { ink.accent.with_alpha(RING_ALPHA).hsla() } else { gpui::transparent_black() })
}

/// A value as it is set in a right-to-left sentence: figures and codes run
/// left to right, a day or a time the way its words do.
fn said(kind: Kind, value: &str) -> String {
    match kind {
        Kind::Time | Kind::Date => value.to_string(),
        _ => crate::bidi::ltr_isolate(value),
    }
}

/// A value's text in the largest step that lets it stand on one line of
/// `room` px (figures are about six tenths of their size wide); none when it
/// needs two.
fn value_px(value: &str, room: f32) -> Option<f32> {
    const ADVANCE: f32 = 0.6;
    let fits = room / (value.chars().count().max(1) as f32 * ADVANCE);
    (fits >= text::body()).then(|| crate::style::display_px(VALUE_PX).min(fits))
}

impl LauncherView {
    /// The card of the first result, `h` tall with the room under it.
    pub(super) fn answer_card(&mut self, item: &Item, h: f32, width: f32, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.selected == 0;
        let ink = ink(chosen, p);
        let body = match item {
            Item::Answer(a) => self.reply(a, width, &ink, p, cx),
            Item::System(facts) => self.system(facts.as_deref(), &ink, p),
            _ => return div().into_any_element(),
        };
        let ignore_mouse = self.look.ignore_mouse;
        div()
            .id("launcher-answer")
            .h(px(h))
            .w_full()
            .cursor_pointer()
            .child(plate(h, chosen, &ink).child(body))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over && !ignore_mouse && !this.wheel_hold && !this.app_menu_hold && this.selected != 0 {
                    this.selected = 0;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.activate(0, Press::Plain, cx)))
            .into_any_element()
    }

    fn reply(&self, a: &Answer, width: f32, ink: &Ink, p: &MandaraPalette, cx: &mut Context<Self>) -> Div {
        let glyph = (BADGE * badges::GLYPH_SHARE).round();
        let (shape, name) = match a.kind {
            Kind::Math | Kind::Number => (Shape::Cookie, "calculator"),
            Kind::Units => (Shape::Clover, "ruler"),
            Kind::Currency => (Shape::Clover, "coins"),
            Kind::Time => (Shape::Cookie, "clock"),
            Kind::Date => (Shape::Clover, "calendar"),
            Kind::Color => (Shape::Cookie, "palette"),
        };
        let shape = if m3::on() { shape } else { Shape::Squircle };
        let badge = match a.swatch {
            Some(color) => badges::plate(shape, BADGE, color, div()),
            None => badges::plate(shape, BADGE, ink.badge.bg, icon(name, glyph, ink.badge.fg)),
        };
        let shown = answers::grouped(&a.value);
        let asked = match &a.note {
            Some(note) => format!("{} · {note}", crate::bidi::ltr_isolate(&a.asked)),
            None => crate::bidi::ltr_isolate(&a.asked),
        };
        let room = (width - PAD * 2.0 - BADGE - tokens::MD - COPY_ROOM).max(VALUE_PX);
        // A long one takes two lines, and the room of the hint beside it.
        let one_line = value_px(&shown, room);
        let head = div()
            .row()
            .items_center()
            .gap(px(tokens::MD))
            .child(badge)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(div().h(px(ASKED_H)).truncate().text_size(px(text::body_s())).text_color(ink.soft.hsla()).child(super::result_line(asked)))
                    .child(
                        div()
                            .h(px(VALUE_H))
                            .row()
                            .items_center()
                            .text_size(px(one_line.unwrap_or(text::body())))
                            .font_weight(crate::style::display_weight(FontWeight::SEMIBOLD))
                            .font_features(crate::fonts::tabular_nums())
                            .line_height(px(if one_line.is_some() { VALUE_H } else { VALUE_H / 2.0 }))
                            .when(one_line.is_some(), |el| el.whitespace_nowrap())
                            .text_color(ink.text.hsla())
                            .child(div().min_w(px(0.0)).flex_1().child(said(a.kind, &shown))),
                    ),
            )
            .when(a.ready && one_line.is_some(), |el| el.child(copies(ink, p)));
        let chips = a.also.iter().enumerate().map(|(i, other)| {
            let copied = other.clone();
            let chip = div().id(("launcher-answer-also", i)).h(px(CHIP_H)).px(px(tokens::MD)).row().items_center().min_w(px(0.0)).cursor_pointer().text_size(px(text::body_s())).text_color(ink.text.hsla());
            let chip = match m3::on() {
                true => chip.rounded(m3::corner(m3::CORNER_S)).bg(Tone::surface(p).bg.hsla()).hover(|s| s.bg(Tone::secondary_container(p).bg.hsla())),
                false => chip.rounded_full().bg(wash(panel_fx::WASH_SOFT, p).hsla()).hover(|s| s.bg(wash(panel_fx::WASH_STRONG, p).hsla())),
            };
            glass::lit_as_styled(chip, CHIP_H)
                .child(div().truncate().child(said(a.kind, &answers::grouped(other))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.launch("", Effect::Copy(copied.clone()), false, cx);
                }))
        });
        div().flex().flex_col().gap(px(CHIPS_GAP)).child(head).when(!a.also.is_empty(), |el| el.child(div().row().gap(px(tokens::SM)).overflow_hidden().children(chips.collect::<Vec<_>>())))
    }

    /// The system's card; its outline while the facts are on their way.
    fn system(&mut self, found: Option<&Facts>, ink: &Ink, p: &MandaraPalette) -> Div {
        let Some(f) = found else {
            return div().size_full().flex().items_center().justify_center().text_color(ink.soft.hsla()).child(t("Loading…"));
        };
        let logo = match &f.logo {
            Some(path) => self.colour_icon(path, (LOGO * LOGO_SHARE).round()),
            None => icon("monitor", (LOGO * badges::GLYPH_SHARE).round(), ink.badge.fg).into_any_element(),
        };
        let seat = if m3::on() { Shape::Cookie } else { Shape::Squircle };
        let dots = [p.primary, p.secondary, p.tertiary, p.success_emerald, p.warning_amber, p.urgent_coral];
        let head = div()
            .h(px(LOGO))
            .row()
            .items_center()
            .gap(px(tokens::MD))
            .child(badges::plate(seat, LOGO, ink.badge.bg, logo))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_size(px(crate::style::display_px(TITLE_PX))).font_weight(crate::style::display_weight(FontWeight::SEMIBOLD)).text_color(ink.text.hsla()).child(super::result_line(f.info.os.clone())))
                    .child(div().truncate().text_size(px(text::body_s())).text_color(ink.soft.hsla()).child(super::result_line(crate::bidi::ltr_isolate(&format!("{}@{}", f.info.user, f.info.host))))),
            )
            .child(div().row().gap(px(tokens::XS)).children(dots.map(|c| div().size(px(DOT)).rounded_full().bg(c.hsla()))))
            .child(copies(ink, p));
        let all = facts(f);
        let column = |from: usize| {
            div().flex_1().min_w(px(0.0)).flex().flex_col().children(all.iter().skip(from).step_by(2).map(|(name, value)| {
                div()
                    .h(px(FACT_H))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(text::label())).text_color(ink.soft.hsla()).truncate().child(super::result_line(t(name).to_string())))
                    .child(div().text_size(px(text::body())).text_color(ink.text.hsla()).truncate().child(super::result_line(crate::bidi::ltr_isolate(value))))
            }))
        };
        let meter = |name: &'static str, pair: (u64, u64)| {
            div().flex_1().min_w(px(0.0)).when(pair.1 > 0, |el| {
                el.flex()
                    .flex_col()
                    .gap(px(tokens::XS + 2.0))
                    .child(
                        div()
                            .row()
                            .justify_between()
                            .text_size(px(text::label()))
                            .text_color(ink.soft.hsla())
                            .child(t(name))
                            .child(div().font_features(crate::fonts::tabular_nums()).text_color(ink.text.hsla()).child(crate::bidi::ltr_isolate(&share(pair)))),
                    )
                    .child(panel_fx::meter(pair.0 as f32 / pair.1 as f32, METER_H, p.accent_gradient_start, p.accent_gradient_end, p))
            })
        };
        div()
            .flex()
            .flex_col()
            .child(head)
            .child(div().pt(px(tokens::MD)).h(px(FACT_H * FACT_ROWS + tokens::MD)).row().gap(px(COLUMN_GAP)).child(column(0)).child(column(1)))
            .child(div().pt(px(tokens::SM)).row().gap(px(COLUMN_GAP)).child(meter(tk("Memory"), f.info.memory)).child(meter(tk("Disk"), f.disk)))
    }
}

/// Room for what Enter does, at the end of a card.
const COPY_ROOM: f32 = 120.0;
const TITLE_PX: f32 = 20.0;
/// The logo's share of its seat.
const LOGO_SHARE: f32 = 0.66;

/// What Enter does to the card.
fn copies(ink: &Ink, p: &MandaraPalette) -> Div {
    div().flex_none().text_size(px(text::label())).text_color(ink.soft.hsla()).child(super::launcher_looks::hint(&["Enter"], tk("Copy"), p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_leads_with_a_card() {
        let answer = |q: &str| Item::Answer(answers::answer(q, false).unwrap());
        let (sum, units) = (lead_h(&[answer("1+1")]).unwrap(), lead_h(&[answer("10 km")]).unwrap());
        assert!(units > sum, "a conversion has other units under it");
        assert!(lead_h(&[Item::System(None)]).unwrap() > units);
        assert_eq!(lead_h(&[]), None);
    }

    #[test]
    fn the_facts_nobody_knows_are_left_out() {
        let mut f = Facts::default();
        f.info.user = "demo".into();
        f.info.kernel = "6.12".into();
        f.info.uptime_s = 7200;
        f.packages = vec![("pacman", 1184), ("flatpak", 3)];
        f.disk = (1_000_000_000, 2_000_000_000);
        assert_eq!(facts(&f).len(), 3);
        let text = written(&f);
        assert!(text.contains("1184 (pacman), 3 (flatpak)") && text.contains("Disk:") && !text.contains("Memory:"), "{text}");
    }

    #[test]
    fn a_long_value_is_set_smaller() {
        assert!(value_px("14", 400.0) > value_px("oklch(0.642 0.204 260.1) and more", 300.0));
    }
}
