//! A plugin's text field and what it asks of it (features `ui.text-area` and
//! `ui.validation`): several lines, a length, an error with its message, a
//! helper line. Never dots for text: a plugin's field can't pass for a
//! password prompt.
//!
//! Like the pointer's gestures, an input asks through its `options`, which
//! plugins built for an older Mandara leave empty.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::rc::Rc;

use gpui::{AnyElement, App, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_plugins::wasm::{EventValue, Node, Tone};
use mandara_theme::MandaraPalette;

use super::{DISABLED_ALPHA, Frame, PLACEHOLDER_ALPHA, field_state, styled};
use crate::bidi::Bidi as _;
use crate::components::inputs;
use crate::icons::icon;
use crate::kit::{text, tokens};
use crate::text_field::LINE_PX;

/// Most rows a field shows at once; longer text scrolls inside it.
const MAX_ROWS: u8 = 24;
/// The line under the field: its space from it, the error's icon and the
/// gap beside that, and its inset (the text's own).
const UNDER_GAP_PX: f32 = 4.0;
const ICON_PX: f32 = 13.0;
const ICON_GAP_PX: f32 = 4.0;

/// What an input asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked<'a> {
    /// Rows shown at least, and at most before the text scrolls.
    rows: Option<(u8, u8)>,
    /// Enter submits a multi-line field, and Shift+Enter starts a line.
    enter_submits: bool,
    /// Characters it should have at most: longer text is an error.
    limit: Option<usize>,
    /// Characters it can have at most: typing stops there.
    max: Option<usize>,
    counter: Option<bool>,
    /// The text is refused, and why (may be empty).
    error: Option<&'a str>,
    helper: Option<&'a str>,
}

impl<'a> Asked<'a> {
    pub(super) fn of(n: &'a Node) -> Self {
        let mut asked = Self { error: (n.style.tone == Tone::Error).then_some(""), ..Self::default() };
        let (mut least, mut most) = (None, None);
        for o in &n.options {
            let label = o.label.trim();
            let rows = || label.parse::<u32>().ok().map(|n| n.clamp(1, MAX_ROWS.into()) as u8);
            let count = || label.parse::<usize>().ok().filter(|n| *n > 0);
            match o.value.as_str() {
                "lines" => least = rows(),
                "max-lines" => most = rows(),
                "enter" => asked.enter_submits = label == "submit",
                "limit" => asked.limit = count(),
                "max-length" => asked.max = count(),
                "counter" => asked.counter = Some(label != "off"),
                "error" => asked.error = Some(label),
                "helper" => asked.helper = (!label.is_empty()).then_some(label),
                _ => {}
            }
        }
        if least.is_some() || most.is_some() {
            let least = least.unwrap_or(1);
            asked.rows = Some((least, most.unwrap_or(least).max(least)));
        }
        asked
    }

    fn over(&self, chars: usize) -> bool {
        self.limit.is_some_and(|limit| chars > limit)
    }

    /// `12 / 300`, when the field counts.
    fn count(&self, chars: usize) -> Option<String> {
        let of = self.limit.or(self.max);
        if !self.counter.unwrap_or(self.limit.is_some()) {
            return None;
        }
        Some(of.map_or_else(|| chars.to_string(), |of| format!("{chars} / {of}")))
    }
}

/// Draws input `n`.
pub(super) fn draw(n: &Node, id: ElementId, p: &MandaraPalette, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let asked = Asked::of(n);
    let wide = |el: gpui::Stateful<gpui::Div>| el.when(n.style.width <= 0.0, |el| el.w_full());
    if n.disabled {
        // Drawn, not editable: no caret, typing or paste.
        let hint = n.text.is_empty();
        let shown: SharedString = if hint { n.hint.clone().into() } else { n.text.clone().into() };
        let body = div()
            .px(px(tokens::MD))
            .py(px(tokens::SM))
            .rounded(px(tokens::SM))
            .bg(p.on_surface.with_alpha(PLACEHOLDER_ALPHA).hsla())
            .text_size(px(text::body()))
            .text_color(if hint { p.on_surface_variant.hsla() } else { p.on_surface.hsla() })
            .when_some(asked.rows, |el, (least, most)| el.min_h(px(f32::from(least) * LINE_PX)).max_h(px(f32::from(most) * LINE_PX + 2.0 * tokens::SM)).overflow_hidden())
            .child(shown);
        let under = under(&asked, n.text.chars().count(), p);
        return wide(styled(div().id(id), &n.style)).opacity(DISABLED_ALPHA).child(body).children(under).into_any_element();
    }
    let field = field_state(n, frame, window, cx);
    let chars = field.update(cx, |f, _| {
        f.set_placeholder(&n.hint);
        f.set_rows(asked.rows, asked.enter_submits.then(|| Rc::new(|_: &mut Window, _: &mut App| {}) as crate::text_field::OnSubmit));
        f.set_max_chars(asked.max);
        let chars = if asked.limit.is_some() || asked.counter.is_some() { f.value.chars().count() } else { 0 };
        f.set_invalid(asked.error.is_some() || asked.over(chars));
        chars
    });
    let (sink, frame, template, submit) = (frame.sink.clone(), frame.clone(), n.clone(), field.clone());
    let (several, enter_submits) = (asked.rows.is_some(), asked.enter_submits);
    wide(styled(div().id(id), &n.style))
        // The field itself already sent `text`.
        .capture_key_down(move |e: &KeyDownEvent, window, cx| {
            let k = &e.keystroke;
            if k.key == "enter" && submits(several, enter_submits, k.modifiers.control, k.modifiers.shift) {
                let value = submit.read(cx).value.clone();
                sink(frame.event(&template, EventValue::Submit(value)), window, cx);
            }
        })
        .child(field)
        .children(under(&asked, chars, p))
        .into_any_element()
}

/// Whether Enter submits: always in one line, in several with Ctrl, or by
/// itself when the plugin asked for that (Shift+Enter then starts a line).
fn submits(several: bool, enter_submits: bool, ctrl: bool, shift: bool) -> bool {
    !several || ctrl || enter_submits && !shift
}

/// The line under a field: why it is refused, or its helper, and the count.
fn under(asked: &Asked, chars: usize, p: &MandaraPalette) -> Option<AnyElement> {
    let error = asked.error.filter(|e| !e.is_empty());
    let (message, count) = (error.or(asked.helper), asked.count(chars));
    if message.is_none() && count.is_none() {
        return None;
    }
    let (red, soft) = (inputs::invalid_ink(p), p.on_surface_variant);
    let size = text::label();
    Some(
        div()
            .row()
            .items_start()
            .gap(px(tokens::SM))
            .pt(px(UNDER_GAP_PX))
            .px(px(crate::text_field::pad_x_px()))
            .text_size(px(size))
            .text_color(if error.is_some() { red.hsla() } else { soft.hsla() })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .row()
                    .items_start()
                    .gap(px(ICON_GAP_PX))
                    .when(error.is_some(), |el| el.child(div().flex_none().h(px(size * LEADING)).flex().items_center().child(icon("alert", ICON_PX, red))))
                    .children(message.map(|m| div().flex_1().min_w(px(0.0)).line_height(px(size * LEADING)).child(crate::bidi::paragraph(m.to_string())))),
            )
            .children(count.map(|c| {
                div()
                    .flex_none()
                    .line_height(px(size * LEADING))
                    .font_features(crate::fonts::tabular_nums())
                    .text_color(if asked.over(chars) { red.hsla() } else { soft.hsla() })
                    .child(crate::bidi::ltr_isolate(&c))
            }))
            .into_any_element(),
    )
}

/// That line's height, as a multiple of its text size.
const LEADING: f32 = 1.35;

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_plugins::wasm::{Align, Kind, OptionItem, Style};

    fn input(options: &[(&str, &str)]) -> Node {
        Node {
            id: "field".into(), kind: Kind::Input, text: String::new(), hint: String::new(), action: "field".into(), value: 0.0, min: 0.0, max: 0.0, step: 0.0, index: 0, children: Vec::new(),
            style: Style { width: 0.0, height: 0.0, min_width: 0.0, min_height: 0.0, padding: 0.0, gap: 0.0, radius: 0.0, size: 0.0, grow: false, bold: false, align: Align::Auto, tone: Tone::Normal },
            options: options.iter().map(|(v, l)| OptionItem { value: (*v).into(), label: (*l).into() }).collect(),
            image: 0, marks: Vec::new(), disabled: false,
        }
    }

    #[test]
    fn an_input_without_options_is_the_plain_field_it_always_was() {
        let n = input(&[]);
        assert_eq!(Asked::of(&n), Asked::default());
        assert_eq!(Asked::default().count(7), None);
    }

    #[test]
    fn rows_and_lengths_are_bounded_and_nonsense_is_ignored() {
        let rows = |o: &[(&str, &str)]| Asked::of(&input(o)).rows;
        assert_eq!(rows(&[("lines", "4")]), Some((4, 4)));
        assert_eq!(rows(&[("lines", "3"), ("max-lines", "9")]), Some((3, 9)));
        assert_eq!(rows(&[("max-lines", "2"), ("lines", "6")]), Some((6, 6)));
        assert_eq!(rows(&[("lines", "4000000")]), Some((MAX_ROWS, MAX_ROWS)));
        assert_eq!(rows(&[("lines", "-1")]), None);
        assert_eq!(Asked::of(&input(&[("limit", "0"), ("max-length", "many"), ("hover", "x")])), Asked::default());
    }

    #[test]
    fn a_limit_counts_and_turns_over_into_an_error() {
        let n = input(&[("limit", "300"), ("error", "Too long for a code")]);
        let asked = Asked::of(&n);
        assert_eq!((asked.count(12).as_deref(), asked.over(300), asked.over(301)), (Some("12 / 300"), false, true));
        assert_eq!(asked.error, Some("Too long for a code"));
        assert_eq!(Asked::of(&input(&[("limit", "5"), ("counter", "off")])).count(3), None);
        assert_eq!(Asked::of(&input(&[("counter", "on")])).count(3).as_deref(), Some("3"));
        let mut toned = input(&[]);
        toned.style.tone = Tone::Error;
        assert_eq!(Asked::of(&toned).error, Some(""), "the error tone alone marks it");
    }

    #[test]
    fn enter_submits_one_line_and_starts_another_in_several() {
        assert!(submits(false, false, false, false));
        assert!(!submits(true, false, false, false) && submits(true, false, true, false), "Ctrl+Enter");
        assert!(submits(true, true, false, false) && !submits(true, true, false, true), "Shift+Enter");
    }
}
