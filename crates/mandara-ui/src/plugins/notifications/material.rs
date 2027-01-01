//! A notification in Material: who sent it and when on the first line, the
//! title and its text under that, and buttons of the same height everywhere.
//! A critical one is drawn in the error container.

// AI agents: follow the rules for plugin code in docs/performance.md.

use gpui::{AnyElement, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_i18n::t;
use mandara_services::notifications::{INLINE_REPLY, Notification, NotificationCommand, Urgency};
use mandara_theme::MandaraPalette;

use super::{BODY_LINES_COMPACT, CardStyle, EST_CHARS_PER_LINE, MAX_ACTIONS, PERCENT, activation, ago, begin_reply, body_line_px, body_text, card_radius_px, columns, goes_on, lines, notification_icon, send, shell_action};
use crate::bidi::Bidi as _;
use crate::m3::{self, Button, ButtonKind, Tone};

const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const ICON: f32 = 36.0;
/// Between the lines of text, and over the progress and the buttons.
const LINE_GAP: f32 = 2.0;
const BLOCK_GAP: f32 = 8.0;
const PROGRESS_H: f32 = 4.0;
const DISMISS: f32 = 28.0;
/// The unread dot, and how much quieter than the title the other words are
/// on a coloured card.
const DOT: f32 = 6.0;
const QUIET: f32 = 0.8;

fn has_actions(n: &Notification) -> bool {
    n.can_reply() || n.actions.iter().any(|(k, _)| k != "default")
}

pub(super) fn card(n: &Notification, p: &MandaraPalette, style: &CardStyle) -> AnyElement {
    let id = n.id;
    let s = style.scale;
    let z = |v: f32| px(v * s);
    let critical = n.urgency == Urgency::Critical;
    let tone = if critical { Tone::error_container(p) } else { Tone::surface(p) };
    let quiet = if critical { tone.fg.with_alpha(QUIET) } else { p.on_surface_variant };
    let can_open = style.click_action && activation::available(n);
    let target = activation::Source::from(n);

    let el = div().id(("notification", id)).relative().text_start().bg(tone.bg.hsla());
    // The cards of one app are the segments of its list.
    let el = match style.place.filter(|_| crate::style::list_design() != crate::components::ListDesign::Classic) {
        Some((i, count)) => crate::components::surfaces::Surface::with_corners(el, m3::segment_corners(i, count)),
        None => el.rounded(px(crate::style::radius(card_radius_px()) * s)),
    };
    let sender = style.show_app_name.then(|| if n.app_name.is_empty() { t("System").into() } else { SharedString::from(n.app_name.clone()) });
    let small = m3::LABEL_MEDIUM.at(s);
    let meta = div()
        .row()
        .items_center()
        .gap(z(6.0))
        .pad_end(z(DISMISS))
        .when(!n.read, |el| el.child(div().size(z(DOT)).flex_none().rounded_full().bg(if critical { tone.fg } else { p.primary }.hsla())))
        .when_some(sender, |el, name| el.child(m3::line(name, small, quiet)).child(m3::figure("·", small, quiet)))
        .child(m3::figure(ago(n.timestamp), small, quiet))
        .when(n.repeats > 0, |el| el.child(m3::figure(format!("×{}", n.repeats + 1), small, quiet)));
    let text = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(z(LINE_GAP))
        .child(meta)
        .child(m3::line(n.summary.clone(), m3::TITLE_SMALL.at(s), tone.fg))
        .when(!n.body.is_empty() && !style.hide_body, |el| {
            el.child(
                m3::set(div(), m3::BODY_MEDIUM.at(s))
                    .line_height(z(body_line_px(&n.body)))
                    .text_color(quiet.hsla())
                    .when_some(lines(n, style), |el, most| el.clamp_text(most))
                    .child(body_text(n, if critical { tone.fg } else { p.primary }, style.markup)),
            )
        })
        .when(!n.note.is_empty() && !style.hide_body, |el| el.child(m3::set(div(), m3::BODY_SMALL.at(s)).text_color(quiet.hsla()).child(crate::bidi::paragraph(n.note.clone()))))
        .when_some(n.progress, |el, pct| {
            let ink = if critical { tone.fg } else { p.primary };
            let track = if critical { tone.bg.mix(tone.fg, m3::DISABLED_CONTAINER) } else { Tone::secondary_container(p).bg };
            el.child(div().pt(z(BLOCK_GAP)).w_full().child(crate::components::progress::bar(f32::from(pct) / PERCENT, PROGRESS_H * s, ink, ink, track, crate::style::progress_design())))
        })
        .when((style.show_actions || goes_on(n)) && has_actions(n), |el| el.child(actions(n, p, s, critical)));
    el.when(can_open, |el| {
        let under = tone.hovered();
        el.cursor_pointer().hover(move |st| st.bg(under.hsla()))
    })
    .on_click(move |_, _, cx| {
        if can_open {
            activation::open(target.clone(), cx);
        }
    })
    .p(z(PAD))
    .row()
    .items_start()
    .gap(z(GAP))
    .child(notification_icon(n, ICON * s, p))
    .child(text)
    .child(div().absolute().top(z(PAD - (DISMISS - m3::LABEL_MEDIUM.line) / 2.0)).inset_end(z(PAD / 2.0)).child(super::icon_button(("dismiss", id), "close", DISMISS * s, quiet, None, move |_, cx| {
        cx.stop_propagation();
        send(cx, NotificationCommand::Dismiss(id));
    })))
    .into_any_element()
}

fn actions(n: &Notification, p: &MandaraPalette, s: f32, critical: bool) -> AnyElement {
    let id = n.id;
    let kind = if critical { ButtonKind::Danger } else { ButtonKind::Tonal };
    let mut row = div().pt(px(BLOCK_GAP * s)).row().flex_wrap().gap(px(BLOCK_GAP * s));
    for (i, (key, label)) in n.actions.iter().filter(|(k, _)| k != "default" && k != INLINE_REPLY).take(MAX_ACTIONS).enumerate() {
        let key = key.clone();
        let button_id = ElementId::NamedChild(std::sync::Arc::new(ElementId::from(("act", id))), SharedString::from(i.to_string()));
        row = row.child(m3::button(button_id, Button::new(kind, None, label.clone()).small_at(s), p, move |_, cx| {
            cx.stop_propagation();
            shell_action(id, &key, cx);
            let token = cx.activation_token();
            send(cx, NotificationCommand::Invoke { id, action: key.clone(), token });
        }));
    }
    if n.can_reply() {
        // Replies are typed in the notification center.
        row = row.child(m3::button(("reply", id), Button::new(ButtonKind::Outlined, None, t("Reply")).small_at(s), p, move |_, cx| {
            cx.stop_propagation();
            begin_reply(id, cx);
        }));
    }
    row.into_any_element()
}

/// Rough height of a [`card`] in a list (for sizing the panel).
pub(super) fn card_height(n: &Notification) -> f32 {
    let mut h = PAD * 2.0 + m3::LABEL_MEDIUM.line + LINE_GAP + m3::TITLE_SMALL.line;
    if !n.body.is_empty() {
        let most = if n.whole { f32::INFINITY } else { BODY_LINES_COMPACT as f32 };
        h += LINE_GAP + body_line_px(&n.body) * (columns(&n.body) as f32 / EST_CHARS_PER_LINE).ceil().clamp(1.0, most);
    }
    if !n.note.is_empty() {
        h += LINE_GAP + m3::BODY_SMALL.line;
    }
    if n.progress.is_some() {
        h += LINE_GAP + BLOCK_GAP + PROGRESS_H;
    }
    if has_actions(n) {
        h += LINE_GAP + BLOCK_GAP + m3::SMALL_H;
    }
    // (Never lower than its icon.)
    h.max(PAD * 2.0 + ICON)
}
