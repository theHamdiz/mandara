//! Times of day in Studio: the hour and minute stepper of a daily time (an
//! hour or a minute a click, on and faster while an arrow is held), and a list
//! of them ([`crate::registry::Control::Times`]), one row each with the
//! stepper and a remove button, and "Add time" under them.
//!
//! What is written is always in the order of the day and without repeats.
//! While you step a time past its neighbour its row stays under the pointer
//! ([`shown`]); the rows fall into order once the pointer leaves the list.
//! Entries that name no time (a config edited by hand) are listed too, with
//! their own remove button: they are ignored, never dropped unasked.

use mandara_ui::components::glass::Lit as _;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk};
use mandara_services::jannah::reminders::{MINUTES_PER_DAY, another_time, format_time, format_times, read_times};
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::bidi::Bidi as _;
use serde_json::Value;

use super::apps_page::icon_button;
use super::compositor_page::button;
use super::{StudioView, grouped, keyboard};
use crate::registry::Setting;
use crate::tokens::*;

const MINUTES_PER_HOUR: i32 = 60;
/// With Shift, the minute buttons and the Left / Right keys step this far.
const SHIFT_MINUTES: i32 = 15;
/// An arrow held this long goes on by itself, one step each [`HOLD_EVERY`].
const HOLD_AFTER: Duration = Duration::from_millis(400);
const HOLD_EVERY: Duration = Duration::from_millis(110);
/// Held minutes go one by one this many times, then from five to five.
const HOLD_SINGLE: u32 = 8;
const HOLD_MINUTES: i32 = 5;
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

/// How a time is stepped.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct Step {
    /// Minutes forwards or back.
    pub by: i32,
    /// How it goes on past a time another row has: hours keep their minute.
    past: i32,
}

impl Step {
    fn hours(n: i32) -> Self {
        Self { by: n * MINUTES_PER_HOUR, past: n.signum() * MINUTES_PER_HOUR }
    }

    fn minutes(n: i32) -> Self {
        Self { by: n, past: n.signum() }
    }

    fn is_hours(self) -> bool {
        self.past.abs() == MINUTES_PER_HOUR
    }
}

/// One step of the minutes, or a longer one with Shift.
fn minute_step(shift: bool) -> i32 {
    if shift { SHIFT_MINUTES } else { 1 }
}

/// What a key does to a focused time: Up and Down the hour, Left and Right
/// the minutes (clock times read left to right in every language).
fn key_step(key: &str, shift: bool) -> Option<Step> {
    match key {
        "up" => Some(Step::hours(1)),
        "down" => Some(Step::hours(-1)),
        "right" => Some(Step::minutes(minute_step(shift))),
        "left" => Some(Step::minutes(-minute_step(shift))),
        _ => None,
    }
}

/// How far an arrow pressed at `minutes` has gone in all after its `n`th step
/// (from 0), `so_far` before it: whole hours, or minutes that stop at the
/// fives once they are quick.
fn held(minutes: u16, so_far: i32, n: u32, one: Step) -> i32 {
    let by = one.by;
    if one.is_hours() || n < HOLD_SINGLE {
        return so_far + by;
    }
    let at = i32::from(minutes) + so_far;
    let next = if by > 0 { (at.div_euclid(HOLD_MINUTES) + 1) * HOLD_MINUTES } else { (at - 1).div_euclid(HOLD_MINUTES) * HOLD_MINUTES };
    next - i32::from(minutes)
}

/// An arrow being pressed. It lives with the drawn arrow, so one that leaves
/// the screen stops.
#[derive(Default)]
struct Press {
    going: Option<Task<()>>,
    /// It went on by itself: letting go is no click.
    went: bool,
}

/// One arrow of a [`stepper`], going one step `by`.
#[derive(IntoElement)]
struct Arrow {
    id: ElementId,
    glyph: &'static str,
    minutes: u16,
    by: Step,
    ink: Color,
    hover: Color,
    step: Rc<dyn Fn(Step, &mut App)>,
}

impl RenderOnce for Arrow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Arrow { id, glyph, minutes, by, ink, hover, step } = self;
        let press = window.use_keyed_state((id.clone(), "press"), cx, |_, _| Press::default());
        let (down, up, out) = (press.clone(), press.clone(), press.clone());
        let on = step.clone();
        div()
            .id(id)
            .size(px(DIM_26_PX))
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(ink.hsla())
            .hover(move |s| s.bg(hover.hsla()))
            .lit_button(DIM_26_PX)
            .child(glyph)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let step = on.clone();
                down.update(cx, |press, cx| {
                    press.went = false;
                    press.going = Some(cx.spawn(async move |press, cx| {
                        cx.background_executor().timer(HOLD_AFTER).await;
                        // Counted from where the press began: its rows are
                        // those `step` knows.
                        let mut gone = 0;
                        for n in 0.. {
                            gone = held(minutes, gone, n, by);
                            if press.update(cx, |press, _| press.went = true).is_err() {
                                return;
                            }
                            cx.update(|cx| step(Step { by: gone, ..by }, cx));
                            cx.background_executor().timer(HOLD_EVERY).await;
                        }
                    }));
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| up.update(cx, |press, _| press.going = None))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| out.update(cx, |press, _| *press = Press::default()))
            .on_click(move |e: &ClickEvent, _, cx| {
                if press.update(cx, |press, _| std::mem::take(&mut press.went)) {
                    return;
                }
                step(if by.is_hours() { by } else { Step { by: by.by * minute_step(e.modifiers().shift), ..by } }, cx);
            })
    }
}

/// `‹ 08 › : ‹ 30 ›`: a click steps the hour or the minute, holding goes on,
/// and so do the arrow keys. `id` is the time's own, `label` names it for assistive
/// technology.
pub(super) fn stepper(id: SharedString, label: SharedString, minutes: u16, p: &MandaraPalette, step: Rc<dyn Fn(Step, &mut App)>) -> AnyElement {
    let arrow = |n: usize, glyph: &'static str, by: Step| Arrow {
        id: (id.clone(), n).into(),
        glyph,
        minutes,
        by,
        ink: p.on_surface_variant,
        hover: p.on_surface.with_alpha(ALPHA_8),
        step: step.clone(),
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
            let keys = &e.keystroke.modifiers;
            if let Some(by) = key_step(&e.keystroke.key, keys.shift).filter(|_| !(keys.control || keys.alt || keys.platform || keys.function)) {
                cx.stop_propagation();
                by_key(by, cx);
            }
        })
        // Clock times read HH:MM left to right in every language.
        .ltr_row()
        .items_center()
        .gap(px(SPACE_4_PX))
        .child(arrow(0, "‹", Step::hours(-1)))
        .child(unit(h))
        .child(arrow(1, "›", Step::hours(1)))
        .child(div().px(px(COLON_PAD_PX)).font_weight(FontWeight::SEMIBOLD).child(":"))
        .child(arrow(2, "‹", Step::minutes(-1)))
        .child(unit(m))
        .child(arrow(3, "›", Step::minutes(1)))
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

/// Steps row `at`, on past times that are taken already: a minute further, or
/// an hour for the hours.
fn stepped(rows: &[u16], at: usize, step: Step) -> Vec<u16> {
    let mut rows = rows.to_vec();
    let Some(from) = rows.get(at).copied() else { return rows };
    let mut to = moved(from, step.by);
    for _ in 0..MINUTES_PER_DAY {
        if to != from && !rows.contains(&to) {
            rows[at] = to;
            break;
        }
        to = moved(to, step.past);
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
                    Rc::new(move |step, cx: &mut App| edit(stepped(&rows, at, step), cx))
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
        let (hours, minutes) = (Step::hours, Step::minutes);
        assert_eq!(stepped(&[480], 0, hours(1)), [540]);
        assert_eq!(stepped(&[0], 0, minutes(-15)), [1425]);
        assert_eq!(stepped(&[480], 0, minutes(1)), [481], "every minute can be reached");
        // A time that is taken: on to the next free minute, never a repeat.
        assert_eq!(stepped(&[539, 540], 0, minutes(1)), [541, 540]);
        assert_eq!(stepped(&[480, 540, 539], 1, minutes(-1)), [480, 538, 539]);
        assert_eq!(stepped(&[480, 540], 0, minutes(60)), [541, 540], "held minutes that come to an hour");
        // The hour goes on to the next free one and keeps its minute.
        assert_eq!(stepped(&[480, 540], 0, hours(1)), [600, 540]);
        assert_eq!(stepped(&[30, 1410, 1350], 0, hours(-1)), [1290, 1410, 1350]);
        let hourly: Vec<u16> = (0..24).map(|h| h * 60 + 5).collect();
        assert_eq!(stepped(&hourly, 2, hours(1)), hourly, "no hour left at this minute");
        assert_eq!(stepped(&[], 0, minutes(15)), [0u16; 0]);
        // A full day has nowhere to go.
        let full: Vec<u16> = (0..MINUTES_PER_DAY).collect();
        assert_eq!(stepped(&full, 3, minutes(15)), full);
    }

    #[test]
    fn rows_stay_put_while_stepped_and_the_file_stays_in_order() {
        let rows = stepped(&[480, 540], 0, Step::hours(2));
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
        assert_eq!((key_step("up", false), key_step("left", false)), (Some(Step::hours(1)), Some(Step::minutes(-1))));
        assert_eq!((key_step("up", true), key_step("right", true)), (Some(Step::hours(1)), Some(Step::minutes(15))));
        assert_eq!(key_step("tab", false), None);
    }

    #[test]
    fn a_held_arrow_goes_minute_by_minute_then_by_fives() {
        let run = |from: u16, by: Step, steps: u32| {
            let mut gone = 0;
            (0..steps).map(|n| { gone = held(from, gone, n, by); time_after(from, gone) }).collect::<Vec<_>>()
        };
        assert_eq!(run(482, Step::minutes(1), 11)[6..], ["08:09", "08:10", "08:15", "08:20", "08:25"]);
        assert_eq!(run(481, Step::minutes(-1), 11)[6..], ["07:54", "07:53", "07:50", "07:45", "07:40"]);
        // Round midnight, and the hours one by one all the way.
        assert_eq!(run(1435, Step::minutes(1), 10)[7..], ["00:03", "00:05", "00:10"]);
        assert_eq!(run(485, Step::hours(1), 12)[11], "20:05");
    }
}
