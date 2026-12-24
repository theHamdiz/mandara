//! Times of day in Studio: the hour and minute stepper of a daily time, and
//! a list of them ([`crate::registry::Control::Times`]), one row each with
//! the stepper and a remove button, and "Add time" under them.
//!
//! What is written is always in the order of the day and without repeats.
//! While you step a time past its neighbour its row stays under the pointer
//! ([`shown`]); the rows fall into order once the pointer leaves the list.
//! Entries that name no time (a config edited by hand) are listed too, with
//! their own remove button: they are ignored, never dropped unasked.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk};
use mandara_services::jannah::reminders::{MINUTES_PER_DAY, another_time, format_time, format_times, read_times};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use serde_json::Value;

use super::apps_page::icon_button;
use super::compositor_page::button;
use super::{StudioView, grouped, keyboard};
use crate::registry::Setting;
use crate::tokens::*;

const MINUTES_PER_HOUR: i32 = 60;
/// The minute buttons and the Left / Right keys step this far.
const STEP_MINUTES: i32 = 15;
/// A time's row, and the width that keeps its remove button near it.
const ROW_H_PX: f32 = 44.0;
const LIST_W_PX: f32 = 320.0;
/// The room on each side of the colon between hours and minutes.
const COLON_PAD_PX: f32 = 2.0;
/// Beyond this many times the list scrolls in place and draws only the rows
/// in sight.
const ROWS_IN_SIGHT: usize = 12;

/// `minutes` moved by `by` minutes, round midnight.
fn moved(minutes: u16, by: i32) -> u16 {
    (i32::from(minutes) + by).rem_euclid(i32::from(MINUTES_PER_DAY)) as u16
}

/// [`moved`] as a setting's `HH:MM`.
pub(super) fn time_after(minutes: u16, by: i32) -> String {
    format_time(moved(minutes, by))
}

/// What a key does to a focused time: Up and Down the hour, Left and Right
/// the minutes (clock times read left to right in every language).
fn key_step(key: &str) -> Option<i32> {
    match key {
        "up" => Some(MINUTES_PER_HOUR),
        "down" => Some(-MINUTES_PER_HOUR),
        "right" => Some(STEP_MINUTES),
        "left" => Some(-STEP_MINUTES),
        _ => None,
    }
}

/// `‹ 08 › : ‹ 30 ›`: a click steps the hour or the minutes, and so do the
/// arrow keys. `id` is the time's own, `label` names it for assistive
/// technology.
pub(super) fn stepper(id: SharedString, label: SharedString, minutes: u16, p: &MandaraPalette, step: Rc<dyn Fn(i32, &mut App)>) -> AnyElement {
    let arrow = |n: usize, glyph: &'static str, by: i32| {
        let step = step.clone();
        let hover = p.on_surface.with_alpha(ALPHA_8);
        div()
            .id((id.clone(), n))
            .size(px(DIM_26_PX))
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(p.on_surface_variant.hsla())
            .hover(move |s| s.bg(hover.hsla()))
            .child(glyph)
            .on_click(move |_: &ClickEvent, _, cx| step(by, cx))
    };
    let unit = |n: i32| {
        div()
            .min_w(px(DIM_40_PX))
            .h(px(DIM_32_PX))
            .rounded(px(RADIUS_10_PX))
            .bg(p.surface_container_high.hsla())
            .row()
            .items_center()
            .justify_center()
            .font_weight(FontWeight::SEMIBOLD)
            .font_features(mandara_ui::fonts::tabular_nums())
            .child(format!("{n:02}"))
    };
    let (h, m) = (i32::from(minutes) / MINUTES_PER_HOUR, i32::from(minutes) % MINUTES_PER_HOUR);
    let by_key = step.clone();
    keyboard::key_row(div().id(id.clone()), p)
        .rounded(px(RADIUS_10_PX))
        .role(gpui::Role::SpinButton)
        .aria_label(SharedString::from(format!("{label} {h:02}:{m:02}")))
        .on_key_down(move |e, _, cx| {
            if let Some(by) = key_step(&e.keystroke.key).filter(|_| !e.keystroke.modifiers.modified()) {
                cx.stop_propagation();
                by_key(by, cx);
            }
        })
        // Clock times read HH:MM left to right in every language.
        .ltr_row()
        .items_center()
        .gap(px(SPACE_4_PX))
        .child(arrow(0, "‹", -MINUTES_PER_HOUR))
        .child(unit(h))
        .child(arrow(1, "›", MINUTES_PER_HOUR))
        .child(div().px(px(COLON_PAD_PX)).font_weight(FontWeight::SEMIBOLD).child(":"))
        .child(arrow(2, "‹", -STEP_MINUTES))
        .child(unit(m))
        .child(arrow(3, "›", STEP_MINUTES))
        .into_any_element()
}

/// The list as written: a list of texts, or all of it in one.
fn entries(value: &Value) -> Vec<String> {
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    match value {
        Value::Null => Vec::new(),
        Value::Array(list) => list.iter().map(text).collect(),
        one => vec![text(one)],
    }
}

/// The rows' order: `held`, as they stood before the last step, while it is
/// the same times as `stored`.
fn shown(stored: &[u16], held: Option<&[u16]>) -> Vec<u16> {
    let same = |held: &&[u16]| {
        let mut sorted = held.to_vec();
        sorted.sort_unstable();
        sorted == stored
    };
    held.filter(same).unwrap_or(stored).to_vec()
}

/// Steps row `at` by `by` minutes, on past times that are taken already.
fn stepped(rows: &[u16], at: usize, by: i32) -> Vec<u16> {
    let mut rows = rows.to_vec();
    let Some(from) = rows.get(at).copied() else { return rows };
    let mut to = moved(from, by);
    for _ in 0..i32::from(MINUTES_PER_DAY) / STEP_MINUTES {
        if to != from && !rows.contains(&to) {
            rows[at] = to;
            break;
        }
        to = moved(to, STEP_MINUTES * by.signum());
    }
    rows
}

/// What is written for `rows` and the entries that couldn't be read.
fn written(rows: &[u16], unread: &[String]) -> Value {
    let mut sorted = rows.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    format_times(&sorted).into_iter().chain(unread.iter().cloned()).map(Value::from).collect()
}

impl StudioView {
    /// Writes a list of times and keeps its rows where they stand.
    fn write_times(&mut self, setting: &Setting, rows: Vec<u16>, unread: &[String], cx: &mut Context<Self>) {
        let value = written(&rows, unread);
        self.times_held = Some((setting.path, rows));
        self.apply(setting, value, cx);
    }

    /// A list of times of day: a row for each, then "Add time".
    pub(super) fn times_control(&mut self, setting: &Setting, room: f32, value: &Value, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let entries = entries(value);
        let (stored, unread) = read_times(&entries);
        let unread: Rc<[String]> = unread.into_iter().map(str::to_string).collect();
        let held = self.times_held.as_ref().filter(|(path, _)| *path == setting.path).map(|(_, rows)| rows.as_slice());
        let rows: Rc<[u16]> = shown(&stored, held).into();
        let next = another_time(&stored);
        let view = cx.entity().downgrade();
        let setting = Rc::new(setting.clone());
        let edit = {
            let (view, setting, unread) = (view.clone(), setting.clone(), unread.clone());
            Rc::new(move |rows: Vec<u16>, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.write_times(&setting, rows, &unread, cx));
            })
        };
        let line = grouped::hairline(p);
        let row = {
            let (rows, edit, palette, path) = (rows.clone(), edit.clone(), p.clone(), setting.path);
            let label: SharedString = t(setting.label).into();
            move |at: usize| {
                let p = &palette;
                let step = {
                    let (rows, edit) = (rows.clone(), edit.clone());
                    Rc::new(move |by, cx: &mut App| edit(stepped(&rows, at, by), cx))
                };
                let remove = {
                    let (rows, edit) = (rows.clone(), edit.clone());
                    move |_: &ClickEvent, _: &mut gpui::Window, cx: &mut App| {
                        let mut left = rows.to_vec();
                        left.remove(at);
                        edit(left, cx);
                    }
                };
                div()
                    .w_full()
                    .h(px(ROW_H_PX))
                    .row()
                    .items_center()
                    .justify_between()
                    .when(at > 0, |el| el.border_t(px(BORDER_1_PX)).border_color(line))
                    .child(stepper(format!("{path}-{at}").into(), label.clone(), rows[at], p, step))
                    .child(
                        keyboard::key_target(icon_button(format!("{path}-remove-{at}").into(), "close", t("Remove"), false, p), p)
                            .aria_label(SharedString::from(format!("{} {}", t("Remove"), format_time(rows[at]))))
                            .on_click(remove),
                    )
            }
        };
        let list: AnyElement = if rows.len() > ROWS_IN_SIGHT {
            uniform_list(SharedString::from(format!("{}-list", setting.path)), rows.len(), move |range, _, _| range.map(&row).collect::<Vec<_>>())
                .w_full()
                .h(px(ROW_H_PX * ROWS_IN_SIGHT as f32))
                .into_any_element()
        } else {
            div().w_full().flex().flex_col().children((0..rows.len()).map(row)).into_any_element()
        };
        let quiet = |text: SharedString| div().text_size(px(TEXT_12_PX)).line_height(px(LEADING_17_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(text));
        let unreadable = unread.iter().enumerate().map(|(n, entry)| {
            let (view, setting, rows, unread) = (view.clone(), setting.clone(), rows.clone(), unread.clone());
            div()
                .w_full()
                .min_h(px(ROW_H_PX))
                .row()
                .items_center()
                .justify_between()
                .gap(px(SPACE_12_PX))
                .child(
                    quiet(tf("\"{time}\" isn't a time like 08:00 or 21:30", &[("time", entry)]).into())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_color(mandara_ui::plugins::panel_fx::readable(p.urgent_coral, p).hsla()),
                )
                .child(
                    keyboard::key_target(icon_button(format!("{}-unread-{n}", setting.path).into(), "close", t("Remove"), false, p), p)
                        .aria_label(SharedString::from(format!("{} {entry}", t("Remove"))))
                        .on_click(move |_: &ClickEvent, _, cx| {
                            let mut left = unread.to_vec();
                            left.remove(n);
                            let _ = view.update(cx, |this, cx| this.write_times(&setting, rows.to_vec(), &left, cx));
                        }),
                )
        });
        let id = SharedString::from(setting.path);
        div()
            .id(id.clone())
            .w_full()
            .max_w(px(room.min(LIST_W_PX)))
            .flex()
            .flex_col()
            .cross_start()
            .gap(px(SPACE_8_PX))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !*inside && this.times_held.take().is_some() {
                    cx.notify();
                }
            }))
            .when(rows.is_empty(), |el| el.child(quiet(t(tk("No reminder comes until you add a time.")).into())))
            .when(!rows.is_empty(), |el| el.child(list))
            .children(unreadable)
            .when_some(next, |el, time| {
                let rows = rows.clone();
                el.child(keyboard::key_target(button(format!("{id}-add"), "plus", t("Add time"), false, p), p).on_click(move |_: &ClickEvent, _, cx| {
                    // In its place in the day, where the next look finds it.
                    let mut all: Vec<u16> = rows.iter().copied().chain([time]).collect();
                    all.sort_unstable();
                    edit(all, cx);
                }))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_goes_round_midnight_and_past_taken_times() {
        assert_eq!(stepped(&[480], 0, 60), [540]);
        assert_eq!(stepped(&[0], 0, -15), [1425]);
        // 09:00 is taken: on to the next free quarter, never a repeat.
        assert_eq!(stepped(&[480, 540], 0, 60), [555, 540]);
        assert_eq!(stepped(&[480, 540, 525], 1, -15), [480, 510, 525]);
        // An odd minute keeps its own grid.
        assert_eq!(stepped(&[487], 0, 15), [502]);
        assert_eq!(stepped(&[], 0, 15), [0u16; 0]);
        // A full day has nowhere to go.
        let full: Vec<u16> = (0..96).map(|n| n * 15).collect();
        assert_eq!(stepped(&full, 3, 15), full);
    }

    #[test]
    fn rows_stay_put_while_stepped_and_the_file_stays_in_order() {
        let rows = stepped(&[480, 540], 0, 120);
        assert_eq!(rows, [600, 540]);
        assert_eq!(written(&rows, &[]), serde_json::json!(["09:00", "10:00"]));
        assert_eq!(shown(&[540, 600], Some(&rows)), [600, 540], "the stepped row stays under the pointer");
        assert_eq!(shown(&[540, 600], None), [540, 600]);
        assert_eq!(shown(&[540, 660], Some(&rows)), [540, 660], "changed elsewhere: as stored");
    }

    #[test]
    fn what_cannot_be_read_is_kept_until_removed() {
        let list = entries(&serde_json::json!("٠٨:٠٠، 25:99; 21：30"));
        let (slots, unread) = read_times(&list);
        assert_eq!((slots.as_slice(), unread.as_slice()), (&[480, 1290][..], &["25:99"][..]));
        assert_eq!(written(&slots, &["25:99".into()]), serde_json::json!(["08:00", "21:30", "25:99"]));
        assert_eq!(entries(&serde_json::json!(["08:00", 9])), ["08:00", "9"]);
        assert!(entries(&Value::Null).is_empty());
    }

    #[test]
    fn the_arrow_keys_step_a_time() {
        assert_eq!((key_step("up"), key_step("left")), (Some(60), Some(-15)));
        assert_eq!(key_step("tab"), None);
    }
}
