//! The clock panel's event form: adds an event of your own on the selected
//! day, or changes or deletes one that is there. It takes the agenda's
//! place, so the month above stays the date picker: a day pressed there goes
//! to the start, or to the end once that is the row in use.
//!
//! An end before the start can't be entered. Moving the start takes the end
//! along, and an end time earlier than the start's means the next day.
//!
//! The form exists only while it is open; its labels are formatted when it
//! changes, and saving happens off the UI thread ([`crate::calendar`]).

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::rc::Rc;

use chrono::{Datelike as _, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike as _};
use gpui::{
    AnyElement, App, AppContext as _, Div, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, ScrollDelta, ScrollEvent,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use mandara_core::ToGpui as _;
use mandara_i18n::t;
use mandara_services::calendar::own::{self, Change, Draft, MAX_TITLE_BYTES, Problem, Repeat};
use mandara_theme::{Color, MandaraPalette};

use super::panel::{card_pad_px, Opts};
use crate::components::glass::Lit as _;
use crate::components::notice::{Level, height as notice_height, notice};
use crate::bidi::Bidi as _;
use crate::fonts::tabular_nums;
use crate::icons::icon;
use crate::kit::{text, tokens};
use crate::plugins::extras::{control_h, Segment, segmented};
use crate::plugins::panel_fx::{pill_h_px, TINT_FILL, TINT_HOVER, WASH_SOFT, WASH_STRONG, alpha, controls, glass_card, pill_button, readable, switch, wash};
use crate::text_field::TextField;
use crate::widgets::clock as fmt;

/// Heights: the heading, the title field, a row, the line over the choices
/// of how often, a line of the note and the most lines it gets.
const HEAD_PX: f32 = 28.0;
const FIELD_PX: f32 = 32.0;
const ROW_PX: f32 = 38.0;
const CAPTION_PX: f32 = 24.0;
const NOTE_LINE_PX: f32 = 16.0;
const NOTE_LINES: usize = 4;
/// Lines of what keeps an event from being saved.
const PROBLEM_LINES: usize = 2;
/// A date or time to press: height, side padding and corner radius.
const CHIP_H_PX: f32 = 26.0;
const CHIP_PAD_PX: f32 = 9.0;
const CHIP_RADIUS_PX: f32 = 8.0;
/// Hours, minutes and AM / PM: least width, corner radius.
const PART_W_PX: f32 = 20.0;
const PART_RADIUS_PX: f32 = 5.0;
/// The up and down arrows beside a time.
const STEP_W_PX: f32 = 18.0;
const STEP_ICON_PX: f32 = 10.0;
/// A control that can't be used now.
const OFF_ALPHA: f32 = 0.45;
/// Wheel travel that counts as one step, in lines and pixels.
const WHEEL_LINE: f32 = 1.0;
const WHEEL_PX: f32 = 20.0;

/// Minutes one step moves; with Shift, one at a time.
const MINUTE_STEP: i64 = 5;
const HOURS: u32 = 24;
const HALF_DAY: u32 = 12;
const MINUTES: u32 = 60;

// ── What the form holds ──────────────────────────────────────────────────

/// The day and times being entered.
#[derive(Clone, Debug, PartialEq)]
struct Fields {
    all_day: bool,
    start: NaiveDateTime,
    /// The last day as picked. A time earlier than the start's is on the day
    /// after it ([`Fields::end`]).
    end_day: NaiveDate,
    end_time: NaiveTime,
    repeat: Repeat,
}

/// The next full hour, kept on the same day.
fn next_hour(now: NaiveTime) -> NaiveTime {
    NaiveTime::from_hms_opt((now.hour() + 1).min(HOURS - 1), 0, 0).unwrap_or(NaiveTime::MIN)
}

impl Fields {
    fn new(day: NaiveDate, now: NaiveTime) -> Self {
        let start = day.and_time(next_hour(now));
        let mut f = Self { all_day: false, start, end_day: day, end_time: start.time(), repeat: Repeat::Never };
        f.set_end(start + TimeDelta::hours(1));
        f
    }

    /// The fields of an event that is there; one without times gets the
    /// usual ones, for when it is given some.
    fn of(draft: &Draft, now: NaiveTime) -> Self {
        let mut f = Self::new(draft.start.date(), now);
        f.repeat = draft.repeat;
        f.all_day = draft.all_day;
        if draft.all_day {
            f.end_day = draft.end.date();
        } else {
            f.start = draft.start;
            f.set_end(draft.end);
        }
        f
    }

    fn set_end(&mut self, end: NaiveDateTime) {
        (self.end_day, self.end_time) = (end.date(), end.time());
    }

    fn last_day(&self) -> NaiveDate {
        self.end_day.max(self.start.date())
    }

    /// The end, never before the start.
    fn end(&self) -> NaiveDateTime {
        let end = self.last_day().and_time(self.end_time);
        if end < self.start { end.checked_add_days(Days::new(1)).unwrap_or(self.start) } else { end }
    }

    /// Moves the start and takes the end along.
    fn set_start(&mut self, start: NaiveDateTime) {
        if self.all_day {
            let length = self.last_day() - self.start.date();
            self.start = start;
            self.end_day = start.date().checked_add_signed(length).unwrap_or(start.date());
        } else {
            let length = self.end() - self.start;
            self.start = start;
            self.set_end(start.checked_add_signed(length).unwrap_or(start));
        }
    }

    /// Whole days, or times again: the ones it had.
    fn set_all_day(&mut self, on: bool) {
        if on && !self.all_day {
            self.end_day = own::last_whole_day(self.start, self.end());
        }
        self.all_day = on;
    }

    fn day(&self, row: Row) -> NaiveDate {
        match row {
            Row::Start => self.start.date(),
            Row::End if self.all_day => self.last_day(),
            Row::End => self.end().date(),
        }
    }

    fn set_day(&mut self, row: Row, day: NaiveDate) {
        match row {
            Row::Start => self.set_start(day.and_time(self.start.time())),
            Row::End => self.end_day = day.max(self.start.date()),
        }
    }

    fn time(&self, row: Row) -> NaiveTime {
        match row {
            Row::Start => self.start.time(),
            Row::End => self.end_time,
        }
    }

    fn set_time(&mut self, row: Row, time: NaiveTime) {
        match row {
            Row::Start => self.set_start(self.start.date().and_time(time)),
            Row::End => self.end_time = time,
        }
    }

    fn draft(&self, title: &str) -> Draft {
        let end = if self.all_day { self.last_day().and_time(self.end_time) } else { self.end() };
        Draft { title: title.trim().to_string(), all_day: self.all_day, start: self.start, end, repeat: self.repeat }
    }
}

/// The two rows with a day and a time.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Row {
    Start,
    End,
}

/// The parts of a time.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum Part {
    #[default]
    Hour,
    Minute,
    Half,
}

impl Part {
    /// The part `by` places to the right, among those a clock shows. AM and
    /// PM come after the time in reading order, so left of it in Arabic.
    fn step(self, by: i32, clock_24h: bool, rtl: bool) -> Self {
        let all: &[Part] = match (clock_24h, rtl) {
            (true, _) => &[Part::Hour, Part::Minute],
            (false, false) => &[Part::Hour, Part::Minute, Part::Half],
            (false, true) => &[Part::Half, Part::Hour, Part::Minute],
        };
        let at = all.iter().position(|p| *p == self).unwrap_or(0) as i32;
        all[(at + by).clamp(0, all.len() as i32 - 1) as usize]
    }
}

/// `time` with `part` moved by `by` steps, round the clock.
fn stepped(time: NaiveTime, part: Part, by: i64, single: bool) -> NaiveTime {
    let step = match part {
        Part::Hour => TimeDelta::hours(by),
        Part::Half => TimeDelta::hours(by * i64::from(HALF_DAY)),
        Part::Minute if single => TimeDelta::minutes(by),
        Part::Minute => {
            // On to the next five minutes, not five from an odd one.
            let minute = i64::from(time.minute());
            let to = if by > 0 { minute.div_euclid(MINUTE_STEP) + by } else { (minute + MINUTE_STEP - 1).div_euclid(MINUTE_STEP) + by } * MINUTE_STEP;
            TimeDelta::minutes(to - minute)
        }
    };
    time.overflowing_add_signed(step).0
}

/// The digit a key types: Western, Arabic or Persian.
fn digit(c: char) -> Option<u32> {
    let from = |zero: char| u32::from(c).checked_sub(u32::from(zero)).filter(|d| *d < 10);
    c.to_digit(10).or_else(|| from('٠')).or_else(|| from('۰'))
}

/// Types digit `d` into `part` of `time`, after `before` typed there just
/// now. Gives the time, the part the next digit is for, and what it would
/// follow there (`None`: it starts anew). A digit no hour can end with is
/// the first of the minutes: 1, 3, 0 is 1:30 on a 12-hour clock.
fn typed(time: NaiveTime, part: Part, before: Option<u32>, d: u32, clock_24h: bool) -> (NaiveTime, Part, Option<u32>) {
    let most = match part {
        Part::Hour if clock_24h => HOURS - 1,
        Part::Hour => HALF_DAY,
        Part::Minute => MINUTES - 1,
        Part::Half => return (time, part, None),
    };
    if part == Part::Hour && before.is_some_and(|b| b * 10 + d > most) {
        return typed(time, Part::Minute, None, d, clock_24h);
    }
    let value = before.map(|b| b * 10 + d).filter(|v| *v <= most).unwrap_or(d);
    let more = before.is_none_or(|b| b * 10 + d > most) && value * 10 <= most;
    let set = match part {
        Part::Hour if clock_24h => time.with_hour(value),
        Part::Hour => time.with_hour(value % HALF_DAY + if time.hour() >= HALF_DAY { HALF_DAY } else { 0 }),
        _ => time.with_minute(value),
    };
    (set.unwrap_or(time), if more { part } else { Part::Minute }, more.then_some(value))
}

/// The person's changes to `opened` on top of the event as it is now, which
/// another program may have changed too.
fn merged(opened: &Draft, wanted: Draft, now: Draft) -> Draft {
    let mut out = now;
    if wanted.title != opened.title {
        out.title = wanted.title;
    }
    // Whole days have no times: the form's are for when it is given some.
    let moved = if wanted.all_day && opened.all_day {
        (wanted.start.date(), wanted.end.date()) != (opened.start.date(), opened.end.date())
    } else {
        (wanted.all_day, wanted.start, wanted.end) != (opened.all_day, opened.start, opened.end)
    };
    if moved {
        (out.all_day, out.start, out.end) = (wanted.all_day, wanted.start, wanted.end);
    }
    if wanted.repeat != opened.repeat {
        out.repeat = wanted.repeat;
    }
    out
}

/// The controls the keyboard walks, besides the choices of how often.
struct Handles {
    form: FocusHandle,
    all_day: FocusHandle,
    days: [FocusHandle; 2],
    times: [FocusHandle; 2],
    delete: FocusHandle,
    cancel: FocusHandle,
}

type Press = Rc<dyn Fn(&mut Window, &mut App)>;

struct Form {
    /// Tells this form from a later one, for a save that ends late.
    serial: u64,
    /// The event being changed, as it was when the form opened.
    editing: Option<(String, Draft)>,
    title: Entity<TextField>,
    fields: Fields,
    /// The row the month above sets the day of.
    row: Row,
    part: Part,
    digits: Option<u32>,
    /// Wheel travel over a time not yet turned into a step.
    wheel: f32,
    saving: bool,
    /// What the running save writes, to tell what was changed since.
    sent: Option<Draft>,
    problem: Option<SharedString>,
    /// Delete was pressed once.
    asking: bool,
    /// The title takes the keyboard at the next frame.
    focus_title: bool,
    handles: Handles,
    /// What a press on each choice of how often does, made once.
    repeats: [Press; Repeat::ALL.len()],
    labels: Labels,
}

thread_local! {
    static FORM: RefCell<Option<Form>> = const { RefCell::new(None) };
    static SERIAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn with<R>(f: impl FnOnce(&mut Form) -> R) -> Option<R> {
    FORM.with(|form| form.borrow_mut().as_mut().map(f))
}

/// Changes the form and draws it again.
fn update(cx: &mut App, f: impl FnOnce(&mut Form)) {
    with(|form| {
        f(form);
        form.asking = false;
    });
    super::panel::refresh(cx);
}

/// Whether the form is open.
pub(super) fn is_open() -> bool {
    FORM.with(|form| form.borrow().is_some())
}

fn open(editing: Option<(String, Draft)>, fields: Fields, cx: &mut App) {
    let title = editing.as_ref().map(|(_, d)| d.title.clone()).unwrap_or_default();
    let title = cx.new(|cx| TextField::new(title, t("Title"), false, Rc::new(|_, _, _| {}), cx).max_bytes(MAX_TITLE_BYTES).parent_commits().tab_stop());
    // Typing a title turns Save on and answers "Give the event a title".
    let mut last = title.read(cx).value.clone();
    cx.observe(&title, move |title, cx| {
        let value = &title.read(cx).value;
        if *value != last {
            last.clone_from(value);
            with(|form| form.problem = None);
            super::panel::refresh(cx);
        }
    })
    .detach();
    let stop = |cx: &mut App| cx.focus_handle().tab_index(0).tab_stop(true);
    let handles = Handles { form: cx.focus_handle(), all_day: stop(cx), days: [stop(cx), stop(cx)], times: [stop(cx), stop(cx)], delete: stop(cx), cancel: stop(cx) };
    let serial = SERIAL.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let form = Form {
        serial,
        editing,
        title,
        fields,
        row: Row::Start,
        part: Part::Hour,
        digits: None,
        wheel: 0.0,
        saving: false,
        sent: None,
        problem: None,
        asking: false,
        focus_title: true,
        handles,
        repeats: Repeat::ALL.map(|r| -> Press { Rc::new(move |_, cx| update(cx, |f| f.fields.repeat = r)) }),
        labels: Labels::default(),
    };
    FORM.with(|slot| slot.replace(Some(form)));
    super::panel::refresh(cx);
}

/// Opens the form for a new event on `day`.
pub(super) fn open_new(day: NaiveDate, cx: &mut App) {
    open(None, Fields::new(day, Local::now().time()), cx);
}

/// Opens the form on the person's own event `uid`.
pub(super) fn open_own(uid: &str, cx: &mut App) {
    let Some(draft) = crate::calendar::store(cx).and_then(|s| s.read(cx).own_draft(uid)) else { return };
    let fields = Fields::of(&draft, Local::now().time());
    let day = fields.start.date();
    open(Some((uid.to_string(), draft)), fields, cx);
    super::panel::go_to(day, cx);
}

/// Leaves the form; the panel stays.
pub(super) fn close(cx: &mut App) {
    if FORM.with(|form| form.take()).is_some() {
        super::panel::take_keyboard();
        super::panel::refresh(cx);
    }
}

/// The panel opened again: a form left behind goes, unless it holds
/// something that couldn't be saved. Gives the day it is on.
pub(super) fn reopened() -> Option<NaiveDate> {
    FORM.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|f| !f.saving && f.problem.is_none()) {
            *slot = None;
        }
        slot.as_mut().map(|f| {
            f.focus_title = true;
            f.fields.day(f.row)
        })
    })
}

/// A day was picked in the month. Gives the day the row in use has now.
pub(super) fn pick(day: NaiveDate) -> Option<NaiveDate> {
    with(|form| {
        form.fields.set_day(form.row, day);
        form.asking = false;
        form.fields.day(form.row)
    })
}

/// Before a frame: the title takes the keyboard when the form opened, and
/// the row the keyboard is in is the one the month sets. Gives its day when
/// that changed.
pub(super) fn follow_focus(window: &mut Window, cx: &mut App) -> Option<NaiveDate> {
    if let Some(title) = with(|form| std::mem::take(&mut form.focus_title).then(|| form.title.clone())).flatten() {
        title.read(cx).focus_handle().clone().focus(window, cx);
    }
    with(|form| {
        let on = |h: &[FocusHandle; 2]| h.iter().position(|h| h.is_focused(window));
        let row = match on(&form.handles.days).or_else(|| on(&form.handles.times))? {
            0 => Row::Start,
            _ => Row::End,
        };
        (std::mem::replace(&mut form.row, row) != row).then(|| {
            (form.part, form.digits) = (Part::Hour, None);
            form.fields.day(row)
        })
    })
    .flatten()
}

/// Whether the arrows belong to a control of the form now, not the month.
pub(super) fn keeps_arrows(window: &Window, cx: &App) -> bool {
    with(|form| form.handles.form.contains_focused(window, cx) && !form.handles.days.iter().any(|h| h.is_focused(window))).unwrap_or(false)
}

/// Keys the form takes before anything in the panel: Esc leaves it, Enter
/// saves, Tab walks its fields.
pub(super) fn capture(e: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    if !is_open() {
        return false;
    }
    let m = e.keystroke.modifiers;
    if m.control || m.alt || m.platform {
        return false;
    }
    match e.keystroke.key.as_str() {
        "escape" => close(cx),
        "tab" => walk(!m.shift, window, cx),
        "enter" => {
            // Enter on Cancel or Delete is that button's.
            if with(|form| form.handles.cancel.is_focused(window) || form.handles.delete.is_focused(window)).unwrap_or(false) {
                return false;
            }
            if !e.is_held {
                save(cx);
            }
        }
        _ => return false,
    }
    true
}

/// To the next control, round the form.
fn walk(on: bool, window: &mut Window, cx: &mut App) {
    let Some((form, title)) = with(|form| (form.handles.form.clone(), form.title.clone())) else { return };
    let step = |window: &mut Window, cx: &mut App| if on { window.focus_next(cx) } else { window.focus_prev(cx) };
    let inside = form.contains_focused(window, cx);
    if inside {
        step(window, cx);
    }
    if inside && form.contains_focused(window, cx) && !form.is_focused(window) {
        return;
    }
    let first = title.read(cx).focus_handle().clone();
    first.focus(window, cx);
    if !on && inside {
        // Backwards from the title: the last control, found from the end.
        let mut last = first.clone();
        loop {
            window.focus_next(cx);
            let Some(now) = window.focused(cx).filter(|now| *now != first && form.contains_focused(window, cx)) else { break };
            last = now;
        }
        last.focus(window, cx);
    }
}

/// Saves what the form holds, or says why it can't.
fn save(cx: &mut App) {
    let Some(ready) = with(|form| {
        if form.saving {
            return None;
        }
        form.asking = false;
        let wanted = form.fields.draft(&form.title.read(cx).value);
        if let Some(problem) = wanted.problem() {
            form.focus_title = matches!(problem, Problem::NoTitle | Problem::LongTitle);
            form.problem = Some(problem.to_string().into());
            return None;
        }
        (form.saving, form.problem) = (true, None);
        form.sent = Some(wanted.clone());
        Some((form.serial, form.editing.clone(), wanted))
    }) else {
        return;
    };
    super::panel::refresh(cx);
    let Some((serial, editing, wanted)) = ready else { return };
    let day = wanted.start.date();
    let change = move |path: std::path::PathBuf| match editing {
        None => own::apply(&path, &Change::Add(wanted)),
        Some((id, opened)) => own::edit(&path, &id, |now| Ok(merged(&opened, wanted, now))),
    };
    finish(serial, crate::calendar::change_own(change, cx), Some(day), cx);
}

/// Deletes the event, at the second press.
fn delete(cx: &mut App) {
    let ready = with(|form| {
        let (id, _) = form.editing.as_ref().filter(|_| !form.saving)?;
        if !std::mem::replace(&mut form.asking, true) {
            return None;
        }
        (form.saving, form.problem) = (true, None);
        form.sent = None;
        Some((form.serial, id.clone()))
    })
    .flatten();
    super::panel::refresh(cx);
    if let Some((serial, id)) = ready {
        let task = crate::calendar::change_own(move |path| own::apply(&path, &Change::Remove { id }), cx);
        finish(serial, task, None, cx);
    }
}

/// Closes the form once its change is made, showing `day`; a failure is
/// shown and keeps what was typed. What was changed while it was saved keeps
/// the form open too, on the event as it was saved.
fn finish(serial: u64, task: gpui::Task<Result<own::Entry, Problem>>, day: Option<NaiveDate>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            // Left meanwhile: the change is made, or its failure is told
            // where one looks next.
            if with(|form| form.serial) != Some(serial) {
                if let Err(problem) = result {
                    crate::plugins::notifications::send(
                        cx,
                        mandara_services::NotificationCommand::Post { app: t("Calendar").into(), icon: "calendar".into(), summary: t("The event wasn't saved").into(), body: problem.to_string() },
                    );
                }
                return;
            }
            match result {
                Ok(entry) => {
                    let more = with(|form| {
                        let more = form.sent.take().is_some_and(|sent| sent != form.fields.draft(&form.title.read(cx).value));
                        if more {
                            (form.saving, form.editing) = (false, Some((entry.id, entry.draft)));
                        }
                        more
                    });
                    if more == Some(true) {
                        return super::panel::refresh(cx);
                    }
                    close(cx);
                    if let Some(day) = day {
                        super::panel::go_to(day, cx);
                    }
                }
                Err(problem) => update(cx, |form| (form.saving, form.problem) = (false, Some(problem.to_string().into()))),
            }
        });
    })
    .detach();
}

// ── Labels ───────────────────────────────────────────────────────────────

/// What the rows say, formatted when the form or the way dates look
/// changes.
#[derive(Default)]
struct Labels {
    key: Option<(Fields, Opts, String, i32)>,
    days: [SharedString; 2],
    /// Hours, minutes and AM / PM (empty on a 24-hour clock).
    times: [[SharedString; 3]; 2],
    /// The note's text and how many lines it takes.
    note: Option<(SharedString, f32, usize)>,
}

/// The rows words of these `widths` fill, `space` apart, in a column of
/// `room`.
fn rows_of(widths: impl Iterator<Item = f32>, space: f32, room: f32) -> usize {
    let (mut rows, mut at) = (0, f32::INFINITY);
    for w in widths {
        if at + space + w > room {
            (rows, at) = (rows + 1, w);
        } else {
            at += space + w;
        }
    }
    rows
}

impl Labels {
    fn update(&mut self, f: &Fields, o: Opts, pattern: &str, year: i32) {
        if self.key.as_ref().is_some_and(|k| k.0 == *f && k.1 == o && k.2 == pattern && k.3 == year) {
            return;
        }
        let clock_24h = !pattern.contains("%p");
        let hour = if clock_24h { "%H" } else { pattern.split(':').next().unwrap_or("%-I") };
        self.days = [Row::Start, Row::End].map(|row| {
            let day = f.day(row);
            o.num(&fmt::localized(&day, if day.year() == year { t("%a %-d %b") } else { t("%-d %b %Y") }))
        });
        self.times = [Row::Start, Row::End].map(|row| {
            let at = f.time(row);
            let half = if clock_24h { String::new() } else { half_day(at) };
            [o.num(&at.format(hour).to_string()), o.num(&at.format("%M").to_string()), half.into()]
        });
        self.key = Some((f.clone(), o, pattern.to_string(), year));
    }

    /// The lines `note` takes in `width`.
    fn note_lines(&mut self, note: &SharedString, width: f32, window: &Window) -> usize {
        if let Some((kept, at, lines)) = &self.note
            && (kept, *at) == (note, width)
        {
            return *lines;
        }
        let style = window.text_style();
        let system = window.text_system();
        let lines = if crate::bidi::has_rtl(note) {
            // As the paragraph wraps it: whole words, each measured alone.
            let measure = |s: &str| f32::from(system.shape_line(SharedString::from(s.to_string()), px(text::label()), &[style.to_run(s.len())], None).width);
            rows_of(crate::bidi::breaks::words(note).map(measure), measure(" "), width)
        } else {
            system
                .shape_text(note.clone(), px(text::label()), &[style.to_run(note.len())], Some(px(width)), None)
                .map_or(1, |lines| lines.iter().map(|l| l.wrap_boundaries().len() + 1).sum())
        };
        let lines = lines.clamp(1, NOTE_LINES);
        self.note = Some((note.clone(), width, lines));
        lines
    }
}

/// AM or PM as the date language says it, where it does.
fn half_day(at: NaiveTime) -> String {
    let named = NaiveDate::default().and_time(at).and_utc();
    let named = fmt::format_with(&named, "%p", "%p");
    if !named.trim().is_empty() {
        return named;
    }
    if at.hour() < HALF_DAY { "AM" } else { "PM" }.into()
}

// ── View ─────────────────────────────────────────────────────────────────

/// What the panel tells the form for a frame.
pub(super) struct Frame<'a> {
    pub opts: Opts,
    /// The 12- or 24-hour pattern times show in.
    pub pattern: &'a str,
    pub today: NaiveDate,
    /// The card's width.
    pub width: f32,
    pub radius: f32,
    pub numbers: Option<SharedString>,
}

/// The form's card and its height, while it is open.
pub(super) fn card(frame: &Frame<'_>, palette: &MandaraPalette, window: &Window, cx: &App) -> Option<(AnyElement, f32)> {
    with(|form| form.card(frame, palette, window, cx))
}

impl Form {
    /// The line under the choices: what went wrong, or that a change is to
    /// every repeat.
    fn note(&self) -> Option<SharedString> {
        let series = self.editing.as_ref().is_some_and(|(_, d)| d.repeat != Repeat::Never);
        self.problem.clone().or_else(|| series.then(|| t("Saving or deleting applies to every repeat").into()))
    }

    fn card(&mut self, frame: &Frame<'_>, palette: &MandaraPalette, window: &Window, cx: &App) -> (AnyElement, f32) {
        self.labels.update(&self.fields, frame.opts, frame.pattern, frame.today.year());
        let note = self.note();
        let note_h = match &note {
            None => 0.0,
            Some(_) if self.problem.is_some() => tokens::SM + notice_height(PROBLEM_LINES),
            Some(n) => tokens::SM + NOTE_LINE_PX * self.labels.note_lines(n, frame.width - card_pad_px() * 2.0, window) as f32,
        };
        let height = card_pad_px() * 2.0 + HEAD_PX + tokens::XS + FIELD_PX + tokens::XS + ROW_PX * 3.0 + CAPTION_PX + control_h() + note_h + tokens::MD + pill_h_px();
        let accent = readable(palette.primary, palette);
        let heading = if self.editing.is_some() { t("Edit event") } else { t("New event") };
        let row = || div().h(px(ROW_PX)).row().items_center().gap(px(tokens::SM)).text_size(px(text::body_s()));
        let label = |s: &'static str| div().flex_1().min_w(px(0.0)).truncate().child(s);
        let line = wash(WASH_SOFT, palette);
        let on = self.fields.all_day;
        let focus = accent;
        let toggle = div()
            .id("event-all-day")
            .rounded_full()
            .border_1()
            .border_color(accent.with_alpha(0.0).hsla())
            .cursor_pointer()
            .child(switch(on, palette));
        let toggle = controls::action(toggle, palette, Rc::new(|_, cx| update(cx, |f| f.fields.set_all_day(!f.fields.all_day))))
            .track_focus(&self.handles.all_day)
            .focus_visible(move |s| s.border_color(focus.hsla()));
        let repeats = Repeat::ALL.iter().zip(&self.repeats).map(|(&r, press)| Segment { label: repeat_label(r).into(), icon: None, active: self.fields.repeat == r, on_click: press.clone() });
        let card = glass_card(palette)
            .id("event-form")
            .track_focus(&self.handles.form)
            .h(px(height))
            .flex_none()
            .rounded(px(frame.radius))
            .p(px(card_pad_px()))
            .flex()
            .flex_col()
            .child(div().h(px(HEAD_PX)).row().items_center().text_size(px(text::body())).font_weight(FontWeight::SEMIBOLD).child(heading))
            .child(div().mt(px(tokens::XS)).h(px(FIELD_PX)).flex().flex_col().text_size(px(text::body())).child(self.title.clone()))
            .child(row().mt(px(tokens::XS)).child(label(t("All day"))).child(toggle))
            .child(self.when_row(Row::Start, row().border_t_1().border_color(line.hsla()).child(label(t("Starts"))), frame, palette, window))
            .child(self.when_row(Row::End, row().border_t_1().border_color(line.hsla()).child(label(t("Ends"))), frame, palette, window))
            .child(div().h(px(CAPTION_PX)).border_t_1().border_color(line.hsla()).row().items_center().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(t("Repeats")))
            .child(segmented("event-repeat", repeats, palette))
            .when_some(note, |el, note| {
                if self.problem.is_some() {
                    return el.child(div().mt(px(tokens::SM)).child(notice(Level::Error, note).fixed(PROBLEM_LINES).draw(palette)));
                }
                el.child(
                    div()
                        .mt(px(tokens::SM))
                        .h(px(note_h - tokens::SM))
                        .overflow_hidden()
                        .clamp_text(NOTE_LINES)
                        .text_size(px(text::label()))
                        .line_height(px(NOTE_LINE_PX))
                        .when(crate::bidi::rtl(), |el| el.text_right())
                        .text_color(palette.on_surface_variant.hsla())
                        .child(crate::bidi::paragraph(note)),
                )
            })
            .child(self.buttons(accent, palette, cx));
        (card.into_any_element(), height)
    }

    /// Delete at the start of the line, Cancel and Save at its end.
    fn buttons(&self, accent: Color, palette: &MandaraPalette, cx: &App) -> Div {
        let urgent = readable(palette.urgent_coral, palette);
        let muted = palette.on_surface_variant;
        let ready = !self.saving && !self.title.read(cx).value.trim().is_empty();
        // A focused button's click already answers Enter and Space, once.
        let keys = |el: Stateful<Div>, ink: Color| el.focusable().tab_index(0).border_1().border_color(ink.with_alpha(0.0).hsla()).focus_visible(move |s| s.border_color(ink.hsla()));
        let delete_label = if self.asking { t("Delete?") } else { t("Delete") };
        let save_button = keys(pill_button("event-save", None, if self.saving { t("Saving…") } else { t("Save") }, accent, palette, |_, cx| save(cx)), accent);
        div()
            .mt(px(tokens::MD))
            .h(px(pill_h_px()))
            .row()
            .items_center()
            .gap(px(tokens::SM))
            .when(self.editing.is_some(), |el| {
                el.child(keys(pill_button("event-delete", Some("trash"), delete_label, urgent, palette, |_, cx| delete(cx)), urgent).track_focus(&self.handles.delete))
            })
            .child(div().flex_1())
            .child(keys(pill_button("event-cancel", None, t("Cancel"), muted, palette, |_, cx| close(cx)), muted).track_focus(&self.handles.cancel))
            .child(save_button.when(!ready, |el| el.opacity(OFF_ALPHA)))
    }

    /// The day and time of one row.
    fn when_row(&self, row: Row, el: Div, frame: &Frame<'_>, palette: &MandaraPalette, window: &Window) -> Div {
        let i = row as usize;
        let accent = readable(palette.primary, palette);
        let active = self.row == row;
        let ink = if active { accent } else { palette.on_surface };
        let (fill, hover) = if active { (accent.with_alpha(alpha(TINT_FILL, palette)), accent.with_alpha(alpha(TINT_HOVER, palette))) } else { (wash(WASH_SOFT, palette), wash(WASH_STRONG, palette)) };
        let day = div()
            .id(("event-day", i))
            .h(px(CHIP_H_PX))
            .px(px(CHIP_PAD_PX))
            .flex_none()
            .rounded(px(crate::style::radius(CHIP_RADIUS_PX)))
            .border_1()
            .border_color(accent.with_alpha(0.0).hsla())
            .bg(fill.hsla())
            .hover(move |s| s.bg(hover.hsla()))
            .lit_button(CHIP_H_PX)
            .row()
            .items_center()
            .cursor_pointer()
            .font_features(tabular_nums())
            .when_some(frame.numbers.clone(), |el, f| el.font_family(f))
            .text_color(ink.hsla())
            .whitespace_nowrap()
            .track_focus(&self.handles.days[i])
            .focus_visible(move |s| s.border_color(accent.hsla()))
            .on_click(move |_, _, cx| use_row(row, cx))
            .child(self.labels.days[i].clone());
        el.child(day).when(!self.fields.all_day, |el| el.child(self.time(row, frame, palette, window)))
    }

    /// Hours, minutes and AM / PM, each its own target, and two arrows.
    fn time(&self, row: Row, frame: &Frame<'_>, palette: &MandaraPalette, window: &Window) -> Stateful<Div> {
        let i = row as usize;
        let accent = readable(palette.primary, palette);
        let handle = self.handles.times[i].clone();
        let focused = handle.is_focused(window);
        let clock_24h = self.labels.times[i][2].is_empty();
        let hover = wash(WASH_STRONG, palette);
        let part = |part: Part, id: &'static str, label: SharedString| {
            let handle = handle.clone();
            let on = focused && self.part == part;
            div()
                .id((id, i))
                .min_w(px(PART_W_PX))
                .h_full()
                .px(px(crate::kit::metrics::NUDGE))
                .rounded(px(crate::style::radius(PART_RADIUS_PX)))
                .ltr_row()
                .items_center()
                // Hours and minutes stay by the colon, one digit or two.
                .map(|el| match part {
                    Part::Hour => el.justify_end(),
                    Part::Minute => el.justify_start(),
                    Part::Half => el.justify_center(),
                })
                .cursor_pointer()
                .when(on, |el| el.bg(accent.with_alpha(alpha(TINT_HOVER, palette)).hsla()).text_color(accent.hsla()))
                .when(!on, |el| el.hover(move |s| s.bg(hover.hsla())))
                .on_click(move |_, window, cx| {
                    use_part(row, part, &handle, window, cx);
                })
                .on_scroll(move |e, _, cx| scrolled(row, part, e, cx))
                .child(label)
        };
        let arrow = |id: &'static str, glyph: &'static str, by: i64| {
            let handle = handle.clone();
            div()
                .id((id, i))
                .w(px(STEP_W_PX))
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::style::radius(PART_RADIUS_PX)))
                .cursor_pointer()
                .hover(move |s| s.bg(hover.hsla()))
                .lit_button(CHIP_H_PX)
                .child(icon(glyph, STEP_ICON_PX, palette.on_surface_variant))
                .on_click(move |_, window, cx| {
                    let on = if handle.is_focused(window) { with(|f| f.part).unwrap_or_default() } else { Part::Hour };
                    use_part(row, on, &handle, window, cx);
                    update(cx, |f| f.step_time(row, on, by, false));
                })
        };
        let [hour, minute, half] = self.labels.times[i].clone();
        div()
            .id(("event-time", i))
            .h(px(CHIP_H_PX))
            .p(px(crate::kit::metrics::NUDGE))
            .flex_none()
            .rounded(px(crate::style::radius(CHIP_RADIUS_PX)))
            .bg(wash(WASH_SOFT, palette).hsla())
            .row()
            .items_center()
            .font_features(tabular_nums())
            .when_some(frame.numbers.clone(), |el, f| el.font_family(f))
            .track_focus(&handle)
            .on_key_down(move |e, _, cx| {
                if time_key(row, clock_24h, e, cx) {
                    cx.stop_propagation();
                }
            })
            // The hour stays left of the minutes in every language.
            .child(div().ltr_row().h_full().items_center().child(part(Part::Hour, "event-hour", hour)).child(":").child(part(Part::Minute, "event-minute", minute)))
            .when(!clock_24h, |el| el.child(part(Part::Half, "event-half", half)))
            .child(div().h_full().flex().flex_col().child(arrow("event-later", "chevron-up", 1)).child(arrow("event-earlier", "chevron-down", -1)))
    }

    fn step_time(&mut self, row: Row, part: Part, by: i64, single: bool) {
        self.digits = None;
        self.fields.set_time(row, stepped(self.fields.time(row), part, by, single));
    }
}

fn repeat_label(r: Repeat) -> &'static str {
    match r {
        Repeat::Never => t("Never"),
        Repeat::Daily => t("Daily"),
        Repeat::Weekly => t("Weekly"),
        Repeat::Monthly => t("Monthly"),
        Repeat::Yearly => t("Yearly"),
    }
}

/// The month sets `row`'s day from now on, and shows it.
fn use_row(row: Row, cx: &mut App) {
    if let Some(day) = with(|form| {
        form.row = row;
        form.fields.day(row)
    }) {
        super::panel::go_to(day, cx);
    }
}

fn use_part(row: Row, part: Part, handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    handle.focus(window, cx);
    use_row(row, cx);
    update(cx, |form| (form.part, form.digits) = (part, None));
}

/// Adds `travel` to what `wheel` has turned and takes the whole steps out of
/// it; turning back starts anew.
fn turned(wheel: &mut f32, travel: f32) -> i64 {
    if *wheel * travel < 0.0 {
        *wheel = 0.0;
    }
    *wheel += travel;
    let steps = wheel.trunc();
    *wheel -= steps;
    steps as i64
}

/// The wheel over a part of a time: up is later.
fn scrolled(row: Row, part: Part, e: &ScrollEvent, cx: &mut App) {
    let travel = match e.delta {
        ScrollDelta::Lines(l) => l.y / WHEEL_LINE,
        ScrollDelta::Pixels(p) => f32::from(p.y) / WHEEL_PX,
    };
    cx.stop_propagation();
    // A touchpad sends many small moves: they add up to a step.
    let steps = with(|form| turned(&mut form.wheel, travel)).unwrap_or(0);
    if steps != 0 {
        update(cx, |form| form.step_time(row, part, steps, false));
    }
}

/// A key in a time: arrows, digits, and A or P.
fn time_key(row: Row, clock_24h: bool, e: &KeyDownEvent, cx: &mut App) -> bool {
    let k = &e.keystroke;
    if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
        return false;
    }
    let Some(part) = with(|form| form.part) else { return false };
    let step = |by: i64| move |form: &mut Form| form.step_time(row, part, by, k.modifiers.shift);
    let side = |by: i32| move |form: &mut Form| (form.part, form.digits) = (part.step(by, clock_24h, crate::bidi::rtl()), None);
    match k.key.as_str() {
        "up" => update(cx, step(1)),
        "down" => update(cx, step(-1)),
        "left" => update(cx, side(-1)),
        "right" => update(cx, side(1)),
        key => {
            let Some(c) = k.key_char.as_deref().unwrap_or(key).chars().next() else { return false };
            if let Some(d) = digit(c) {
                update(cx, |form| {
                    let time;
                    (time, form.part, form.digits) = typed(form.fields.time(row), part, form.digits, d, clock_24h);
                    form.fields.set_time(row, time);
                });
            } else if !clock_24h && matches!(c, 'a' | 'A' | 'p' | 'P') {
                update(cx, |form| {
                    let time = form.fields.time(row);
                    if (time.hour() >= HALF_DAY) != matches!(c, 'p' | 'P') {
                        form.step_time(row, Part::Half, 1, false);
                    }
                });
            } else {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests;
