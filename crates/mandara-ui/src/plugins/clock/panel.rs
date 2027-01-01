//! The clock panel: a hero with the time and today's date, a month
//! calendar you can page through, and the agenda of the selected day.
//!
//! - **Calendar:** a fixed six-week grid (so the panel keeps one height),
//!   today filled with the accent, the selected day ringed, weekends and
//!   the neighbouring months' days set apart, event dots in each
//!   calendar's colour, optional ISO week numbers, Hijri day numbers and
//!   Eastern Arabic numerals. Months slide in on a spring.
//! - **Navigation:** the arrows and **Today**, the scroll wheel over the
//!   month, a click on any day (one of a neighbouring month turns the page),
//!   the keyboard (arrows by day and week, Page Up / Down by month, with
//!   Shift by year, Home or T for today) and `calendar goto`.
//! - **Agenda:** today shows what's coming up; any other day lists its own
//!   events, with the one in progress marked. The plus over the month (or N)
//!   adds an event of your own, and pressing one of yours changes it: the
//!   form ([`super::event_form`]) takes the agenda's place meanwhile.
//!
//! Labels are cached against what they show (the minute, the month on
//! screen, the calendars' generation), so a frame only lays out cached
//! strings. The slide is the only animation and requests frames only while
//! it moves; the panel ticks once a second while it is open and not at all
//! when it is closed.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeDelta, Weekday};
use gpui::{
    AnyElement, App, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement, Pixels, ScrollDelta,
    ScrollEvent, SharedString, Size, StatefulInteractiveElement as _, Styled, TouchPhase, Window, div, prelude::FluentBuilder as _, px, size,
};
use mandara_config::ShellConfig;
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui, oklab_gradient};
use mandara_i18n::{t, tf};
use mandara_plugins::PanelCx;
use mandara_services::calendar::{Occurrence, day_start};
use mandara_theme::{Color, MandaraPalette};
use smallvec::SmallVec;

use super::days::{self, GRID_DAYS, GRID_WEEKS, WEEK_DAYS, YEAR_MONTHS};
use super::event_form;
use super::{AGENDA_ROWS_RANGE, DEFAULT_AGENDA_ROWS, until_next_tick, week_start_days};
use crate::bidi::Bidi as _;
use crate::style::DisplayText as _;
use crate::fonts::{fonts, tabular_nums};
use crate::icons::icon;
use crate::kit::{reveal_box, text, tokens};
use crate::plugins::panel_fx::{
    ANGLE_DIAGONAL_DEG, ANGLE_RIGHT_DEG, HALF_TURN_DEG, PanelShape, SMALL_ICON_PX, TINT_FILL, TINT_HOVER, ViewSet, WASH_FAINT, WASH_SOFT,
    alpha, controls, glass_card, glow, partner, pill_button, readable, redraw_in, rim, wash,
};
use crate::style::ClipRounded as _;
use crate::widgets::clock as fmt;

// ── Layout ───────────────────────────────────────────────────────────────

/// Panel width, padding and the gap between its blocks.
pub(super) fn panel_w_px() -> f32 {
    crate::m3::or(372.0, crate::m3::PANEL_W)
}
const PAD_PX: f32 = tokens::LG;
const GAP_PX: f32 = tokens::MD;
/// Inner padding of the month and agenda cards.
pub(super) fn card_pad_px() -> f32 {
    crate::m3::or(14.0, 12.0)
}

/// Hero: height, inner padding, gradient angle and its two tones (dark /
/// light theme: lightness, share of the accent's chroma, chroma cap for the
/// primary and the tertiary colour).
fn hero_h_px() -> f32 {
    crate::m3::or(112.0, 136.0)
}
const HERO_PAD_PX: f32 = 18.0;
const HERO_ANGLE_DEG: f32 = 125.0;
const HERO_DARK: [(f32, f32, f32); 2] = [(0.30, 0.55, 0.075), (0.22, 0.5, 0.06)];
const HERO_LIGHT: [(f32, f32, f32); 2] = [(0.93, 0.35, 0.045), (0.96, 0.3, 0.035)];
/// The big clock, its line height, and where the seconds sit on its
/// baseline.
const BIG_TIME_PX: f32 = 40.0;
const BIG_TIME_LINE_PX: f32 = 44.0;
const SECONDS_BASELINE_PX: f32 = 7.0;
/// Seconds and secondary text alpha.
const MUTED_ALPHA: f32 = 0.7;
/// Gap between the hero's chips.
const CHIP_GAP_PX: f32 = 6.0;
/// Hero chips: height, side padding and gap to their glyph.
const HERO_CHIP_H_PX: f32 = 22.0;
const HERO_CHIP_PAD_PX: f32 = 8.0;
const HERO_CHIP_ICON_GAP_PX: f32 = 5.0;

/// The page-a-day tile: size, corner radius, the coloured month band, the
/// day number and the tile's drop shadow (alpha, blur, y offset).
const TILE_W_PX: f32 = 64.0;
const TILE_H_PX: f32 = 72.0;
const TILE_RADIUS_PX: f32 = 15.0;
const TILE_BAND_PX: f32 = 22.0;
const TILE_MONTH_PX: f32 = 10.5;
const TILE_DAY_PX: f32 = 30.0;
const TILE_SHADOW: (f32, f32, f32) = (0.32, 10.0, 3.0);

/// Month card: the title row, the Hijri month line under it, the
/// navigation buttons, the weekday header and the gap above it.
fn title_row_px() -> f32 {
    crate::m3::or(34.0, 48.0)
}
fn hijri_line_px() -> f32 {
    crate::m3::or(16.0, 20.0)
}
fn nav_btn_px() -> f32 {
    crate::m3::or(28.0, 40.0)
}
fn nav_icon_px() -> f32 {
    crate::m3::or(14.0, 24.0)
}
fn nav_gap_px() -> f32 {
    crate::m3::or(4.0, 0.0)
}
fn weekday_row_px() -> f32 {
    crate::m3::or(26.0, 32.0)
}
const HEAD_GAP_PX: f32 = 2.0;
/// Day discs: width, height (taller with a Hijri number under the day),
/// the gap between weeks and the Hijri number's size.
fn disc_w_px() -> f32 {
    crate::m3::or(36.0, 40.0)
}
fn disc_h_px() -> f32 {
    crate::m3::or(34.0, 40.0)
}
fn disc_h_hijri_px() -> f32 {
    crate::m3::or(42.0, 44.0)
}
fn disc_radius_hijri_px() -> f32 {
    crate::m3::or(13.0, 16.0)
}
fn week_gap_px() -> f32 {
    crate::m3::or(3.0, 2.0)
}
const HIJRI_DAY_PX: f32 = 9.0;
/// Days of the neighbouring months, Hijri numbers and week numbers are
/// drawn this faint.
const OTHER_MONTH_ALPHA: f32 = 0.34;
const HIJRI_ALPHA: f32 = 0.62;
const WEEK_NUMBER_ALPHA: f32 = 0.6;
/// The selected day's ring width and fill.
const RING_PX: f32 = 1.5;
/// Glow under today's disc: alpha, blur, y offset.
const TODAY_GLOW: (f32, f32, f32) = (0.38, 10.0, 2.0);
/// Event dots: size, gap, distance from the disc's bottom, and how many
/// calendars one day shows at most.
const DOT_PX: f32 = 4.0;
const DOT_GAP_PX: f32 = 2.0;
const DOT_BOTTOM_PX: f32 = 3.5;
const MAX_DOTS: usize = 3;
/// ISO week column width.
const WEEK_COL_PX: f32 = 28.0;
/// The month card without Hijri numbers.
fn month_h_px() -> f32 {
    card_pad_px() * 2.0 + title_row_px() + HEAD_GAP_PX + weekday_row_px() + GRID_WEEKS as f32 * disc_h_px() + (GRID_WEEKS - 1) as f32 * week_gap_px()
}
/// The panel without an agenda: its size before the first frame.
pub(super) fn panel_min_h_px() -> f32 {
    PAD_PX * 2.0 + hero_h_px() + GAP_PX + month_h_px()
}

/// What the bar and the screen's edge keep of its height. A panel that
/// doesn't fit the rest leaves the hero out while the form is open.
const SCREEN_MARGIN_PX: f32 = 96.0;

/// Agenda: head row, event row, the gap between rows, the empty line, the
/// time column, the calendar stripe and the "now" fill.
fn agenda_head_px() -> f32 {
    crate::m3::or(28.0, 32.0)
}
fn agenda_row_px() -> f32 {
    crate::m3::or(44.0, 60.0)
}
const AGENDA_ROW_GAP_PX: f32 = 2.0;
fn agenda_empty_px() -> f32 {
    crate::m3::or(34.0, 40.0)
}
const AGENDA_TIME_W_PX: f32 = 84.0;
const AGENDA_ROW_PAD_PX: f32 = 8.0;
fn stripe_w_px() -> f32 {
    crate::m3::or(3.0, 4.0)
}
const STRIPE_H_PX: f32 = 28.0;
const NOW_FILL: (f32, f32) = (0.13, 0.10);
fn badge_h_px() -> f32 {
    crate::m3::or(18.0, 24.0)
}
const BADGE_PAD_PX: f32 = 7.0;
fn badge_text_px() -> f32 {
    crate::m3::or(10.5, 12.0)
}

// ── Motion & input ───────────────────────────────────────────────────────

/// The month slide: a soft, barely-underdamped spring, the distance a month
/// travels, how much it fades on the way and when it rests.
const SLIDE: SpringConfig = SpringConfig::new(240.0, 28.0, 1.0);
const SLIDE_PX: f32 = 30.0;
const SLIDE_FADE: f32 = 0.9;
const SLIDE_REST: f32 = 0.002;
/// Scroll: pixels per wheel line, the travel that turns a page, and the
/// pause between pages for touchpads (which send a stream of small steps).
const SCROLL_PX_PER_LINE: f32 = 20.0;
const WHEEL_STEP_LINES: f32 = 1.0;
const TOUCHPAD_COOLDOWN: Duration = Duration::from_millis(220);
/// A panel that hasn't drawn for this long was closed: the next frame is a
/// new opening (it ticks every second while open).
const REOPEN_AFTER: Duration = Duration::from_secs(2);
/// A closing panel that shrinks below this morph progress is closed: the
/// next time it grows is a new opening.
const CLOSED_BELOW: f32 = 0.15;

/// Tells a new opening of the panel from the frames of one that is open.
#[derive(Default)]
struct OpenWatch {
    last_frame: Option<Instant>,
    progress: f32,
    /// This opening was already handled.
    seen: bool,
}

impl OpenWatch {
    /// Whether this frame (at `now`, morph `progress`) starts a new opening.
    fn frame(&mut self, now: Instant, progress: f32) -> bool {
        let previous = std::mem::replace(&mut self.progress, progress);
        let gap = self.last_frame.replace(now).is_none_or(|t| now.duration_since(t) > REOPEN_AFTER);
        if gap || (progress < previous && progress < CLOSED_BELOW) {
            self.seen = false;
        }
        if self.seen || progress < previous {
            return false;
        }
        self.seen = true;
        true
    }
}

// ── Navigation state ─────────────────────────────────────────────────────

/// What the calendar shows, shared by every display's panel and by the
/// `calendar goto` command.
pub(crate) struct Nav {
    /// First day of the month on screen.
    view: NaiveDate,
    /// The day whose agenda is shown.
    selected: NaiveDate,
    /// Set by `calendar goto` while the panel is closed: the next opening
    /// keeps that day instead of returning to today.
    hold: bool,
    /// Month slide in months (`±1` easing to `0`).
    slide: SpringValue<f32>,
    clock: FrameClock,
    /// Wheel travel not yet turned into a page, and when the last page
    /// turned.
    wheel: f32,
    wheel_at: Option<Instant>,
    /// The panel takes the keyboard at the next frame (the form it had went).
    take_keyboard: bool,
    views: ViewSet,
}

thread_local! {
    static NAV: Rc<RefCell<Nav>> = {
        let today = Local::now().date_naive();
        Rc::new(RefCell::new(Nav {
            view: days::month_start(today),
            selected: today,
            hold: false,
            slide: SpringValue::new(0.0, SLIDE).with_rest_epsilon(SLIDE_REST),
            clock: FrameClock::new(),
            wheel: 0.0,
            wheel_at: None,
            take_keyboard: false,
            views: ViewSet::default(),
        }))
    };
}

fn nav() -> Rc<RefCell<Nav>> {
    NAV.with(Rc::clone)
}

/// The selected day (`calendar goto` resolves relative targets from it).
pub(crate) fn selected() -> NaiveDate {
    nav().borrow().selected
}

/// Draws the open panels again.
pub(super) fn refresh(cx: &mut App) {
    let views = nav().borrow().views.clone();
    views.notify(cx);
}

/// Gives the keyboard back to the month.
pub(super) fn take_keyboard() {
    nav().borrow_mut().take_keyboard = true;
}

impl Nav {
    /// Turns to `date`'s month, sliding in from the side it lies on.
    fn show_month(&mut self, date: NaiveDate) {
        let month = days::month_start(date);
        if month != self.view {
            let dir = days::months_between(self.view, month).signum() as f32;
            self.view = month;
            self.slide.snap_to(dir);
            self.slide.set_target(0.0);
            self.clock.idle();
        }
    }

    fn select(&mut self, date: NaiveDate) {
        self.selected = date;
        self.show_month(date);
    }
}

/// Shows `date`: selects it and turns to its month.
pub(crate) fn go_to(date: NaiveDate, cx: &mut App) {
    nav().borrow_mut().select(date);
    refresh(cx);
}

/// [`go_to`] for a day the person picked: it goes to the event form too,
/// when that is open.
pub(crate) fn pick(date: NaiveDate, cx: &mut App) {
    go_to(event_form::pick(date).unwrap_or(date), cx);
}

/// [`go_to`] for a closed panel: the next opening shows `date`.
pub(crate) fn hold(date: NaiveDate, cx: &mut App) {
    go_to(date, cx);
    nav().borrow_mut().hold = true;
}

/// Turns `months` pages from the selected day. While the event form is open
/// this only looks: the event keeps its day until one is picked.
fn turn(months: i32, cx: &mut App) {
    if event_form::is_open() {
        let n = nav();
        let mut s = n.borrow_mut();
        let month = days::add_months(s.view, months);
        s.show_month(month);
        drop(s);
        return refresh(cx);
    }
    go_to(days::add_months(selected(), months), cx);
}

/// Moves the selection by `n` days.
fn step_days(n: i64, cx: &mut App) {
    if let Some(to) = selected().checked_add_signed(TimeDelta::days(n)) {
        pick(to, cx);
    }
}

/// A new opening: back to today, unless `calendar goto` asked for a day.
fn opened() {
    let form = event_form::reopened();
    let n = nav();
    let mut s = n.borrow_mut();
    if std::mem::take(&mut s.hold) {
        return;
    }
    if let Some(day) = form {
        return s.select(day);
    }
    let today = Local::now().date_naive();
    s.selected = today;
    s.view = days::month_start(today);
    s.slide.snap_to(0.0);
    s.clock.idle();
}

/// Scroll over the month: up for the previous month, down for the next.
fn wheel(e: &ScrollEvent, cx: &mut App) {
    let (lines, touchpad) = match e.delta {
        ScrollDelta::Lines(l) => (l.y, false),
        ScrollDelta::Pixels(p) => (f32::from(p.y) / SCROLL_PX_PER_LINE, true),
    };
    let months = {
        let n = nav();
        let mut s = n.borrow_mut();
        if e.touch_phase == TouchPhase::Started {
            s.wheel = 0.0;
        }
        s.wheel += lines;
        if s.wheel.abs() < WHEEL_STEP_LINES {
            return;
        }
        if touchpad && s.wheel_at.is_some_and(|at| at.elapsed() < TOUCHPAD_COOLDOWN) {
            s.wheel = s.wheel.clamp(-WHEEL_STEP_LINES, WHEEL_STEP_LINES);
            return;
        }
        let months = if s.wheel > 0.0 { -1 } else { 1 };
        s.wheel = 0.0;
        s.wheel_at = Some(Instant::now());
        months
    };
    turn(months, cx);
}

/// A keyboard move on the calendar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Days(i64),
    Months(i32),
    Today,
    /// Add an event on the selected day.
    Add,
}

/// What `key` does: arrows move by day and week (left and right follow the
/// reading direction), Page Up / Down by month (a year with Shift), Home
/// or T back to today, N a new event.
fn key_step(key: &str, shift: bool, rtl: bool) -> Option<Step> {
    let forward = if rtl { -1 } else { 1 };
    let pages = if shift { YEAR_MONTHS } else { 1 };
    Some(match key {
        "left" => Step::Days(-forward),
        "right" => Step::Days(forward),
        "up" => Step::Days(-(WEEK_DAYS as i64)),
        "down" => Step::Days(WEEK_DAYS as i64),
        "pageup" => Step::Months(-pages),
        "pagedown" => Step::Months(pages),
        "home" | "t" => Step::Today,
        "n" => Step::Add,
        _ => return None,
    })
}

/// Keyboard navigation; `true` when the key was used.
fn key(e: &KeyDownEvent, window: &Window, cx: &mut App) -> bool {
    let m = e.keystroke.modifiers;
    if m.control || m.alt || m.platform || event_form::keeps_arrows(window, cx) {
        return false;
    }
    let Some(step) = key_step(e.keystroke.key.as_str(), e.keystroke.modifiers.shift, crate::bidi::rtl()) else { return false };
    match step {
        Step::Days(n) => step_days(n, cx),
        Step::Months(n) => pick(days::add_months(selected(), n), cx),
        Step::Today => pick(Local::now().date_naive(), cx),
        Step::Add if event_form::is_open() || !events_on(cx) => return false,
        Step::Add => event_form::open_new(selected(), cx),
    }
    true
}

/// Whether the calendar shows events, so one can be added.
fn events_on(cx: &App) -> bool {
    crate::state::config(cx).read(cx).get().calendar.enabled
}

// ── Cached labels ────────────────────────────────────────────────────────

/// Display options read once per frame.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Opts {
    week_start: u32,
    eastern: bool,
    hijri: bool,
    hijri_offset: i64,
    weekend: [bool; WEEK_DAYS],
    arabic_ui: bool,
    lang: mandara_i18n::Lang,
    locale: chrono::Locale,
}

impl Opts {
    pub(super) fn of(cfg: &ShellConfig, cx: &App) -> Self {
        let week_start = week_start_days(cx);
        let arabic_ui = cfg.general.locale.is_arabic();
        Self {
            week_start,
            eastern: cfg.datetime.eastern_numerals,
            hijri: cfg.datetime.hijri_dates,
            hijri_offset: cfg.plugins.setting(crate::plugins::prayer::ID, "hijri_offset", 0_i64),
            weekend: cfg.datetime.weekend.days_from_monday(cfg.general.week_start == mandara_config::WeekStart::Saturday, arabic_ui),
            arabic_ui,
            lang: mandara_i18n::language(),
            locale: fmt::locale(),
        }
    }

    pub(super) fn num(&self, s: &str) -> SharedString {
        days::digits(s, self.eastern).into()
    }

    /// A Hijri date as `day month year`.
    fn hijri_text(&self, (y, m, d): (i64, usize, i64)) -> String {
        format!("{} {} {}", days::digits(&d.to_string(), self.eastern), days::hijri_month_name(m, self.arabic_ui), days::digits(&y.to_string(), self.eastern))
    }
}

/// The hero's labels (re-formatted once a minute, the seconds once a
/// second).
#[derive(Default)]
struct HeroText {
    key: Option<(i64, Opts, &'static str)>,
    hh_mm: SharedString,
    weekday: SharedString,
    arabic_weekday: bool,
    tile_month: SharedString,
    tile_day: SharedString,
    week: SharedString,
    second_chip: SharedString,
    second_icon: &'static str,
    second_arabic: bool,
    seconds_key: Option<(i64, bool)>,
    seconds: SharedString,
}

impl HeroText {
    fn update(&mut self, now: &DateTime<Local>, o: Opts, big_clock: &'static str) {
        let key = (fmt::local_stamp(now, false), o, big_clock);
        if self.key != Some(key) {
            self.key = Some(key);
            self.hh_mm = o.num(&fmt::format_with(now, big_clock, "%H:%M"));
            // Arabic names are built in, unless a date language is chosen.
            self.arabic_weekday = o.arabic_ui && fmt::locale_is_default();
            self.weekday = if self.arabic_weekday { fmt::weekday_ar(now).into() } else { fmt::localized(now, "%A").into() };
            self.tile_month = fmt::localized(now, "%b").trim_end_matches('.').to_uppercase().into();
            self.tile_day = o.num(&now.day().to_string());
            self.week = o.num(&tf("Week {week}", &[("week", &now.iso_week().week())]));
            let today = now.date_naive();
            if o.hijri {
                self.second_chip = o.hijri_text(days::hijri_of(today, o.hijri_offset)).into();
                self.second_icon = "crescent";
                self.second_arabic = o.arabic_ui;
            } else {
                self.second_chip = o.num(&tf("Day {n}", &[("n", &now.ordinal())]));
                self.second_icon = "sun";
                self.second_arabic = false;
            }
        }
        let skey = (now.timestamp(), o.eastern);
        if self.seconds_key != Some(skey) {
            self.seconds_key = Some(skey);
            self.seconds = o.num(&fmt::seconds(now));
        }
    }
}

/// One day on the grid.
struct GridCell {
    date: NaiveDate,
    label: SharedString,
    hijri: SharedString,
    in_month: bool,
    weekend: bool,
}

/// The month on screen (rebuilt when it, the week start or a display
/// option changes).
#[derive(Default)]
struct Grid {
    key: Option<(NaiveDate, Opts)>,
    title: SharedString,
    hijri_title: Option<SharedString>,
    /// Weekday headers with their weekend flag, in grid order.
    weekdays: Vec<(SharedString, bool)>,
    cells: Vec<GridCell>,
    /// ISO week of each grid row.
    weeks: Vec<SharedString>,
}

impl Grid {
    fn update(&mut self, view: NaiveDate, o: Opts) {
        if self.key == Some((view, o)) {
            return;
        }
        self.key = Some((view, o));
        self.title = o.num(&fmt::localized(&view, t("%B %Y")));
        let dates = days::grid_days(view, o.week_start);
        // Weekday headers from the date language's abbreviations; English
        // keeps its single-letter style.
        let english = o.lang == mandara_i18n::Lang::En && fmt::locale_is_default();
        self.weekdays = dates[..WEEK_DAYS]
            .iter()
            .map(|d| {
                let abbr = fmt::localized(d, "%a");
                let label: SharedString = if english { abbr.chars().take(1).collect::<String>().into() } else { abbr.into() };
                (label, o.weekend[d.weekday().num_days_from_monday() as usize])
            })
            .collect();
        self.cells = dates
            .iter()
            .map(|d| GridCell {
                date: *d,
                label: o.num(&d.day().to_string()),
                hijri: if o.hijri { o.num(&days::hijri_of(*d, o.hijri_offset).2.to_string()) } else { SharedString::default() },
                in_month: d.month() == view.month(),
                weekend: o.weekend[d.weekday().num_days_from_monday() as usize],
            })
            .collect();
        self.weeks = dates
            .chunks(WEEK_DAYS)
            .map(|row| {
                let monday = row.iter().find(|d| d.weekday() == Weekday::Mon).unwrap_or(&row[0]);
                o.num(&monday.iso_week().week().to_string())
            })
            .collect();
        self.hijri_title = o.hijri.then(|| {
            let in_month: Vec<NaiveDate> = dates.iter().copied().filter(|d| d.month() == view.month()).collect();
            let (first, last) = (in_month.first().copied().unwrap_or(view), in_month.last().copied().unwrap_or(view));
            let (a, b) = (days::hijri_of(first, o.hijri_offset), days::hijri_of(last, o.hijri_offset));
            let name = |m: usize| days::hijri_month_name(m, o.arabic_ui);
            let year = |y: i64| days::digits(&y.to_string(), o.eastern);
            if a.0 != b.0 {
                format!("{} {} – {} {}", name(a.1), year(a.0), name(b.1), year(b.0))
            } else if a.1 != b.1 {
                format!("{} – {} {}", name(a.1), name(b.1), year(b.0))
            } else {
                format!("{} {}", name(a.1), year(a.0))
            }
            .into()
        });
    }
}

/// Event dots per grid cell, in each calendar's colour.
#[derive(Default)]
struct Dots {
    key: Option<(u64, NaiveDate, bool, String, Vec<String>)>,
    cells: Vec<SmallVec<[Option<Color>; MAX_DOTS]>>,
}

impl Dots {
    fn update(&mut self, first: NaiveDate, cfg: &ShellConfig, cx: &App) {
        let generation = crate::calendar::store(cx).map_or(0, |s| s.read(cx).generation);
        let c = &cfg.calendar;
        let colors = || c.sources.iter().filter(|s| s.enabled).map(|s| &s.color);
        if self.key.as_ref().is_some_and(|(g, f, on, own, theirs)| (*g, *f, *on, own) == (generation, first, c.enabled, &c.my_events_color) && theirs.iter().eq(colors())) {
            return;
        }
        self.key = Some((generation, first, c.enabled, c.my_events_color.clone(), colors().cloned().collect()));
        self.cells = vec![SmallVec::new(); GRID_DAYS];
        let Some(store) = crate::calendar::store(cx).filter(|_| cfg.calendar.enabled) else { return };
        let end = first + TimeDelta::days(GRID_DAYS as i64);
        let colors = crate::calendar::SourceColors::of(&cfg.calendar);
        for o in store.read(cx).between(day_start(first), day_start(end)) {
            let color = colors.get(o.source);
            // Every day the event touches (multi-day events too).
            let last = (o.end - TimeDelta::seconds(1)).date_naive().max(o.start.date_naive());
            let mut d = o.start.date_naive().max(first);
            while d <= last && d < end {
                let i = days::days_from(first, d) as usize;
                let dots = &mut self.cells[i];
                if dots.len() < MAX_DOTS && !dots.contains(&color) {
                    dots.push(color);
                }
                let Some(next) = d.succ_opt() else { break };
                d = next;
            }
        }
    }
}

/// One event in the agenda.
struct AgendaRow {
    time: SharedString,
    sub: SharedString,
    title: SharedString,
    detail: SharedString,
    color: Option<Color>,
    now: bool,
    /// The event's id when it is one of the person's own.
    own: Option<SharedString>,
}

/// The agenda card's content.
#[derive(Default)]
struct Agenda {
    key: Option<(u64, i64, NaiveDate, Opts, (bool, bool, u32, i64), (bool, bool))>,
    /// The colour one's own events were listed in.
    own_color: String,
    show: bool,
    title: SharedString,
    badge: Option<SharedString>,
    rows: Vec<AgendaRow>,
    empty: SharedString,
}

impl Agenda {
    fn update(&mut self, now: &DateTime<Local>, selected: NaiveDate, o: Opts, cfg: &ShellConfig, cx: &App) {
        let store = crate::calendar::store(cx);
        let generation = store.as_ref().map_or(0, |s| s.read(cx).generation);
        let limit = cfg.plugins.setting(crate::plugins::clock::ID, "agenda_rows", DEFAULT_AGENDA_ROWS).clamp(AGENDA_ROWS_RANGE.0, AGENDA_ROWS_RANGE.1);
        let opts = (cfg.calendar.enabled, cfg.calendar.hide_past, cfg.calendar.agenda_days, limit);
        let key = (generation, fmt::local_stamp(now, false), selected, o, opts, (cfg.general.clock_24h, cfg.datetime.leading_zero_12h));
        if self.key == Some(key) && self.own_color == cfg.calendar.my_events_color {
            return;
        }
        self.key = Some(key);
        self.own_color.clone_from(&cfg.calendar.my_events_color);
        let today = now.date_naive();
        let is_today = selected == today;
        let has_sources = cfg.calendar.enabled && store.as_ref().is_some_and(|s| s.read(cx).has_sources());
        // Today is "what's next"; any other day is that day.
        let (from, to) = if is_today { (today, today + TimeDelta::days(i64::from(cfg.calendar.agenda_days.max(1)))) } else { (selected, selected + TimeDelta::days(1)) };
        let events: Vec<Occurrence> = match store {
            Some(store) if has_sources => {
                store.read(cx).between(day_start(from), day_start(to)).into_iter().filter(|e| !(is_today && cfg.calendar.hide_past && e.end <= *now)).take(usize::try_from(limit).unwrap_or(0)).collect()
            }
            _ => Vec::new(),
        };
        let colors = crate::calendar::SourceColors::of(&cfg.calendar);
        let pattern = cfg.datetime.automatic_time(cfg.general.clock_24h, false);
        let time = |at: &DateTime<Local>| o.num(&fmt::format_with(at, &pattern, "%H:%M"));
        self.rows = events
            .iter()
            .map(|e| {
                let day = e.start.date_naive().max(from);
                // Rows of a later day say which; the selected day's say until when.
                let sub: SharedString = if day != selected {
                    if days::days_from(today, day) == 1 { t("Tomorrow").into() } else { o.num(&fmt::localized(&day, t("%a %-d %b"))) }
                } else if e.all_day {
                    SharedString::default()
                } else {
                    time(&e.end)
                };
                AgendaRow {
                    time: if e.all_day { t("All day").into() } else { time(&e.start) },
                    sub,
                    title: e.summary.clone().into(),
                    detail: e.location.clone().into(),
                    color: colors.get(e.source),
                    now: !e.all_day && e.start <= *now && *now < e.end,
                    own: (e.source == mandara_services::calendar::OWN && !e.uid.is_empty()).then(|| e.uid.clone().into()),
                }
            })
            .collect();
        self.show = has_sources || !is_today;
        if is_today {
            self.title = t("Upcoming").into();
            self.badge = None;
        } else {
            self.title = o.num(&fmt::localized(&selected, t("%A, %-d %B")));
            self.badge = Some(o.num(&days::relative_label(today, selected)));
        }
        self.empty = if !has_sources {
            t("No calendars yet: add one in Studio → Date, time & location").into()
        } else if is_today {
            t("Nothing coming up").into()
        } else {
            t("Nothing scheduled").into()
        };
    }

    /// The card's height.
    fn height(&self) -> f32 {
        let n = self.rows.len();
        let body = if n == 0 { agenda_empty_px() } else { n as f32 * agenda_row_px() + (n - 1) as f32 * AGENDA_ROW_GAP_PX };
        card_pad_px() * 2.0 + agenda_head_px() + body
    }
}

/// Everything one panel caches between frames.
#[derive(Default)]
struct Cache {
    hero: HeroText,
    grid: Grid,
    dots: Dots,
    agenda: Agenda,
}

// ── View ─────────────────────────────────────────────────────────────────

/// Hero backdrop tone from a theme colour: `(lightness, chroma share, cap)`.
fn tone(c: Color, (l, share, cap): (f32, f32, f32)) -> Color {
    c.with_lightness(l).with_chroma((c.chroma() * share).min(cap))
}

/// The family numbers are drawn in: Eastern Arabic digits take the Arabic
/// face (Latin faces lack them or fall back to a mismatched one).
fn num_font(o: &Opts, cx: &App) -> Option<SharedString> {
    o.eastern.then(|| fonts(cx).arabic.clone())
}

/// The month card's height for these options.
fn month_height(o: &Opts) -> f32 {
    let title = title_row_px() + if o.hijri { hijri_line_px() } else { 0.0 };
    let disc = if o.hijri { disc_h_hijri_px() } else { disc_h_px() };
    card_pad_px() * 2.0 + title + HEAD_GAP_PX + weekday_row_px() + GRID_WEEKS as f32 * disc + (GRID_WEEKS - 1) as f32 * week_gap_px()
}

/// A small chip on the hero glass: glyph and a tabular label.
fn hero_chip(icon_name: &'static str, label: SharedString, accent: Color, arabic: Option<SharedString>, palette: &MandaraPalette) -> AnyElement {
    div()
        .h(px(HERO_CHIP_H_PX))
        .px(px(HERO_CHIP_PAD_PX))
        .flex_none()
        .rounded_full()
        .bg(wash(WASH_SOFT, palette).hsla())
        .row()
        .items_center()
        .gap(px(HERO_CHIP_ICON_GAP_PX))
        .text_size(px(text::label()))
        .font_features(tabular_nums())
        .text_color(palette.on_surface_variant.hsla())
        .whitespace_nowrap()
        .when_some(arabic, |el, f| el.font_family(f))
        .child(icon(icon_name, SMALL_ICON_PX, accent))
        .child(label)
        .into_any_element()
}

/// The hero in Material 3: the time in the display type, in a container of
/// its own, with today on a shape beside it.
fn material_hero(h: &HeroText, palette: &MandaraPalette, nf: Option<SharedString>, cx: &App) -> AnyElement {
    use crate::components::{badges, shapes::Shape};
    use crate::m3::{self, Tone};
    const DAY_PX: f32 = 96.0;
    let f = fonts(cx);
    let display = nf.clone().unwrap_or_else(|| f.display.clone());
    let (tone, day) = (Tone::primary_container(palette), Tone::primary(palette));
    let small = |text: SharedString, arabic: bool| {
        m3::line(text, m3::BODY_MEDIUM, tone.fg).flex_none().when_some(if arabic { Some(f.arabic.clone()) } else { nf.clone() }, |el, f| el.font_family(f))
    };
    let today = div()
        .flex()
        .flex_col()
        .items_center()
        .child(m3::figure(h.tile_day.clone(), m3::HEADLINE_LARGE, day.fg).font_family(display.clone()))
        .child(m3::set(div(), m3::LABEL_MEDIUM).text_color(day.fg.hsla()).child(h.tile_month.clone()));
    m3::hero(tone)
        .h(px(hero_h_px()))
        .py(px(0.0))
        .row()
        .items_center()
        .gap(px(tokens::LG))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(m3::line(h.weekday.clone(), m3::TITLE_MEDIUM, tone.fg).when(h.arabic_weekday, |el| el.font_family(f.arabic.clone())))
                .child(
                    div().ltr_row().items_end().when(crate::bidi::rtl(), |el| el.justify_end()).gap(px(tokens::XS)).child(m3::figure(h.hh_mm.clone(), m3::DISPLAY_MEDIUM, tone.fg).font_family(display)).child(
                        m3::figure(h.seconds.clone(), m3::TITLE_MEDIUM, tone.fg).pb(px(SECONDS_BASELINE_PX)).when_some(nf.clone(), |el, f| el.font_family(f)),
                    ),
                )
                .child(div().min_w(px(0.0)).row().gap(px(tokens::SM)).child(small(h.week.clone(), false)).child(small("·".into(), false)).child(small(h.second_chip.clone(), h.second_arabic).flex_initial().min_w(px(0.0)))),
        )
        .child(badges::plate(Shape::Cookie, DAY_PX, day.bg, today))
        .into_any_element()
}

fn hero(h: &HeroText, palette: &MandaraPalette, radius: f32, nf: Option<SharedString>, cx: &App) -> AnyElement {
    if crate::m3::on() {
        return material_hero(h, palette, nf, cx);
    }
    let f = fonts(cx);
    let display = nf.clone().unwrap_or_else(|| f.display.clone());
    let accent = readable(palette.primary, palette);
    let tones = if palette.is_dark { HERO_DARK } else { HERO_LIGHT };
    let muted = palette.on_surface_variant.with_alpha(MUTED_ALPHA).hsla();
    let shadow = palette.specular_rim_shadow.with_alpha(TILE_SHADOW.0);
    let tile_bg = if palette.is_dark { palette.surface_container_high } else { palette.surface_base };
    let band = oklab_gradient(if crate::bidi::rtl() { ANGLE_RIGHT_DEG + HALF_TURN_DEG } else { ANGLE_RIGHT_DEG }, palette.primary, partner(palette.primary).with_lightness(palette.primary.lightness()));
    let tile = div()
        .w(px(TILE_W_PX))
        .h(px(TILE_H_PX))
        .flex_none()
        .rounded(px(crate::style::radius(TILE_RADIUS_PX)))
        .clip_rounded()
        .bg(tile_bg.hsla())
        .shadow({
            let mut s = rim(palette);
            s.push(glow(shadow, TILE_SHADOW.1, 0.0, TILE_SHADOW.2));
            s
        })
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(TILE_BAND_PX))
                .w_full()
                .bg(band)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(TILE_MONTH_PX))
                .font_weight(FontWeight::BOLD)
                .text_color(palette.on_primary.hsla())
                .child(h.tile_month.clone()),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .font_family(display.clone())
                .font_features(tabular_nums())
                .text_size(px(TILE_DAY_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.on_surface.hsla())
                .child(h.tile_day.clone()),
        );
    let clock = div()
        .ltr_row()
        .items_end()
        .gap(px(tokens::XS))
        .font_features(tabular_nums())
        .child(div().font_family(display).display_text(BIG_TIME_PX, FontWeight::LIGHT).line_height(px(BIG_TIME_LINE_PX + crate::style::display_room(BIG_TIME_PX))).child(h.hh_mm.clone()))
        .child(div().pb(px(SECONDS_BASELINE_PX)).when_some(nf.clone(), |el, f| el.font_family(f)).text_size(px(text::title())).text_color(muted).child(h.seconds.clone()));
    div()
        .relative()
        .h(px(hero_h_px()))
        .rounded(px(radius))
        .clip_rounded()
        .bg(oklab_gradient(HERO_ANGLE_DEG, tone(palette.primary, tones[0]), tone(palette.tertiary, tones[1])))
        .shadow(rim(palette))
        .px(px(HERO_PAD_PX))
        .row()
        .items_center()
        .gap(px(tokens::LG))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .cross_start()
                .child(
                    div()
                        .when(h.arabic_weekday, |el| el.font_family(f.arabic.clone()))
                        .text_size(px(text::title()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent.hsla())
                        .child(h.weekday.clone()),
                )
                .child(clock)
                .child(
                    div()
                        .row()
                        .gap(px(CHIP_GAP_PX))
                        .child(hero_chip("calendar", h.week.clone(), accent, nf.clone(), palette))
                        .child(hero_chip(h.second_icon, h.second_chip.clone(), accent, h.second_arabic.then(|| f.arabic.clone()).or(nf), palette)),
                ),
        )
        .child(tile)
        .into_any_element()
}

/// A round navigation button.
fn nav_button(id: &'static str, glyph: &'static str, palette: &MandaraPalette, on_click: impl Fn(&mut App) + 'static) -> AnyElement {
    use crate::components::buttons::{Ink, designed};
    if crate::m3::on() {
        return crate::m3::icon_button(id, crate::bidi::dir_icon(glyph), nav_btn_px(), None, palette, move |_, cx| on_click(cx)).into_any_element();
    }
    let (fill, hover) = (wash(WASH_FAINT, palette), wash(WASH_SOFT, palette));
    let el = div().id(id).size(px(nav_btn_px())).flex_none();
    designed(el, id, nav_btn_px(), true, Ink { bg: Some(fill), hover, outline: None }, Some(palette), |el| el.rounded_full().bg(fill.hsla()).hover(move |s| s.bg(hover.hsla())))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(icon(crate::bidi::dir_icon(glyph), nav_icon_px(), palette.on_surface))
        .on_click(move |_, _, cx| on_click(cx))
        .into_any_element()
}

/// What the grid needs to draw a frame.
struct GridFrame<'a> {
    grid: &'a Grid,
    dots: &'a Dots,
    today: NaiveDate,
    selected: NaiveDate,
    view: NaiveDate,
    slide: f32,
    week_numbers: bool,
    /// Offers a new event on the selected day.
    add: bool,
    opts: Opts,
}

fn month_card(g: GridFrame<'_>, palette: &MandaraPalette, radius: f32, cx: &App) -> AnyElement {
    let f = fonts(cx);
    let accent = readable(palette.primary, palette);
    let weekend_ink = readable(palette.tertiary, palette);
    let rtl = crate::bidi::rtl();
    let shift = px(g.slide * SLIDE_PX * if rtl { -1.0 } else { 1.0 });
    let fade = (1.0 - g.slide.abs() * SLIDE_FADE).clamp(0.0, 1.0);
    let o = g.opts;
    let disc_h = if o.hijri { disc_h_hijri_px() } else { disc_h_px() };
    let away = g.selected != g.today || g.view != days::month_start(g.today);
    let nf = num_font(&o, cx);

    let title = div()
        .h(px(title_row_px()))
        .row()
        .items_center()
        .gap(px(nav_gap_px()))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .relative()
                .left(shift)
                .opacity(fade)
                .when_some(nf.clone(), |el, f| el.font_family(f))
                .text_size(px(text::title()))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .truncate()
                .child(g.grid.title.clone()),
        )
        .when(away, |el| el.child(pill_button("cal-today", Some("undo"), t("Today"), accent, palette, |_, cx| pick(Local::now().date_naive(), cx))))
        .when(g.add, |el| el.child(nav_button("cal-add", "plus", palette, |cx| event_form::open_new(selected(), cx))))
        .child(nav_button("cal-prev", "chevron-left", palette, |cx| turn(-1, cx)))
        .child(nav_button("cal-next", "chevron-right", palette, |cx| turn(1, cx)));
    // The Hijri months the page spans, across the card's full width.
    let hijri_line = g.grid.hijri_title.clone().map(|h| {
        div()
            .h(px(hijri_line_px()))
            .relative()
            .left(shift)
            .opacity(fade)
            .row()
            .items_center()
            .when(o.arabic_ui || o.eastern, |el| el.font_family(f.arabic.clone()))
            .text_size(px(text::label()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(accent.with_alpha(MUTED_ALPHA).hsla())
            .whitespace_nowrap()
            .truncate()
            .child(h)
    });

    let header = div()
        .h(px(weekday_row_px()))
        .mt(px(HEAD_GAP_PX))
        .row()
        .items_center()
        .when(g.week_numbers, |el| el.child(div().w(px(WEEK_COL_PX)).flex_none()))
        .children(g.grid.weekdays.iter().map(|(label, weekend)| {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .justify_center()
                .text_size(px(text::label()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if *weekend { weekend_ink.with_alpha(MUTED_ALPHA) } else { palette.on_surface_variant.with_alpha(MUTED_ALPHA) }.hsla())
                .whitespace_nowrap()
                .child(label.clone())
        }));

    let material = crate::m3::on();
    let today_fill = if material { palette.primary.hsla().into() } else { oklab_gradient(ANGLE_DIAGONAL_DEG, palette.primary, partner(palette.primary).with_lightness(palette.primary.lightness())) };
    let selected_fill = accent.with_alpha(alpha(TINT_FILL, palette));
    let hover_fill = wash(WASH_SOFT, palette);
    let day_px = crate::m3::or(text::body_s(), crate::m3::BODY_MEDIUM.px);
    let selected_hover = accent.with_alpha(alpha(TINT_HOVER, palette));
    let cells = g.grid.cells.iter().enumerate().map(|(i, c)| {
        let dots: &[Option<Color>] = g.dots.cells.get(i).map_or(&[], |d| d.as_slice());
        let (is_today, is_sel) = (c.date == g.today, c.date == g.selected);
        let ink = if is_today {
            palette.on_primary
        } else if c.weekend {
            weekend_ink
        } else {
            palette.on_surface
        };
        let ink = if c.in_month || is_today { ink } else { ink.with_alpha(OTHER_MONTH_ALPHA) };
        let dot_ink = if is_today { Some(palette.on_primary) } else { None };
        let date = c.date;
        let disc = div()
            .id(("cal-day", i))
            .relative()
            .w(px(disc_w_px()))
            .h(px(disc_h))
            .when(o.hijri, |el| el.rounded(px(crate::style::radius(disc_radius_hijri_px()))))
            .when(!o.hijri, |el| el.rounded_full())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .font_features(tabular_nums())
            .when_some(nf.clone(), |el, f| el.font_family(f))
            .text_color(ink.hsla())
            .when(is_today, |el| {
                let el = el.bg(today_fill).font_weight(FontWeight::SEMIBOLD);
                if material { el } else { el.shadow(vec![glow(palette.primary.with_alpha(TODAY_GLOW.0), TODAY_GLOW.1, 0.0, TODAY_GLOW.2)]) }
            })
            .when(is_sel && !is_today, |el| el.bg(selected_fill.hsla()).border(px(RING_PX)).border_color(accent.hsla()).font_weight(FontWeight::SEMIBOLD).hover(move |s| s.bg(selected_hover.hsla())))
            .when(!is_sel && !is_today, |el| el.hover(move |s| s.bg(hover_fill.hsla())))
            .child(div().text_size(px(day_px)).line_height(px(day_px + tokens::XS)).child(c.label.clone()))
            .when(o.hijri, |el| el.child(div().text_size(px(HIJRI_DAY_PX)).line_height(px(HIJRI_DAY_PX + metrics_nudge())).text_color(ink.with_alpha(ink.alpha() * HIJRI_ALPHA).hsla()).child(c.hijri.clone())))
            .when(!dots.is_empty(), |el| {
                el.child(div().absolute().bottom(px(DOT_BOTTOM_PX)).left_0().right_0().flex().justify_center().gap(px(DOT_GAP_PX)).children(dots.iter().map(|d| {
                    let col = dot_ink.unwrap_or_else(|| d.map_or(accent, |d| readable(d, palette)));
                    div().size(px(DOT_PX)).rounded_full().bg(col.with_alpha(col.alpha() * if c.in_month || is_today { 1.0 } else { OTHER_MONTH_ALPHA }).hsla())
                })))
            })
            .on_click(move |_, _, cx| pick(date, cx));
        div().flex_1().min_w(px(0.0)).flex().justify_center().child(disc)
    });
    let mut cells = cells.collect::<Vec<_>>().into_iter();
    let rows = (0..GRID_WEEKS).map(|_| div().row().h(px(disc_h)).children(cells.by_ref().take(WEEK_DAYS)));
    let weeks = g.week_numbers.then(|| {
        div()
            .w(px(WEEK_COL_PX))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(week_gap_px()))
            .rounded(px(crate::style::radius(tokens::MD)))
            .bg(wash(WASH_FAINT, palette).hsla())
            .when_some(nf.clone(), |el, f| el.font_family(f))
            .children(g.grid.weeks.iter().map(|w| {
                div()
                    .h(px(disc_h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(text::label()))
                    .font_features(tabular_nums())
                    .text_color(palette.on_surface_variant.with_alpha(WEEK_NUMBER_ALPHA).hsla())
                    .child(w.clone())
            }))
    });
    let body = div()
        .row()
        .child(div().when_some(weeks, |el, w| el.child(w)))
        .child(div().flex_1().min_w(px(0.0)).relative().left(shift).opacity(fade).flex().flex_col().gap(px(week_gap_px())).children(rows));

    glass_card(palette)
        .id("cal-month")
        .rounded(px(radius))
        .p(px(card_pad_px()))
        .flex()
        .flex_col()
        .on_scroll(|e, _, cx| wheel(e, cx))
        .child(title)
        .when_some(hijri_line, |el, h| el.child(h))
        .child(header)
        .child(body)
        .into_any_element()
}

/// The small extra line height under day numbers.
const fn metrics_nudge() -> f32 {
    crate::kit::metrics::NUDGE
}

fn agenda_card(a: &Agenda, palette: &MandaraPalette, radius: f32, nf: Option<SharedString>) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let muted = palette.on_surface_variant.hsla();
    let head = div()
        .h(px(agenda_head_px()))
        .row()
        .items_center()
        .gap(px(tokens::SM))
        .when_some(nf.clone(), |el, f| el.font_family(f))
        .child(div().flex_1().min_w(px(0.0)).text_size(px(text::body())).font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().truncate().child(a.title.clone()))
        .when_some(a.badge.clone(), |el, b| el.child(badge(b, accent, palette)));
    let body = if a.rows.is_empty() {
        div()
            .h(px(agenda_empty_px()))
            .row()
            .items_center()
            .gap(px(tokens::SM))
            .text_size(px(text::body_s()))
            .text_color(muted)
            .child(icon("calendar", SMALL_ICON_PX, palette.on_surface_variant))
            .child(div().min_w(px(0.0)).truncate().child(a.empty.clone()))
    } else {
        div().flex().flex_col().gap(px(AGENDA_ROW_GAP_PX)).children(crate::components::lists::items(palette, AGENDA_ROW_GAP_PX, a.rows.iter().enumerate().map(|(i, r)| agenda_row(i, r, accent, palette, nf.clone()))))
    };
    glass_card(palette).rounded(px(radius)).p(px(card_pad_px())).flex().flex_col().child(head).child(body).into_any_element()
}

fn badge(label: SharedString, tint: Color, palette: &MandaraPalette) -> AnyElement {
    div()
        .h(px(badge_h_px()))
        .px(px(BADGE_PAD_PX))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .bg(tint.with_alpha(alpha(TINT_FILL, palette)).hsla())
        .text_size(px(badge_text_px()))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular_nums())
        .text_color(tint.hsla())
        .whitespace_nowrap()
        .child(label)
        .into_any_element()
}

fn agenda_row(i: usize, r: &AgendaRow, accent: Color, palette: &MandaraPalette, nf: Option<SharedString>) -> AnyElement {
    let stripe = r.color.map_or(accent, |c| readable(c, palette));
    let muted = palette.on_surface_variant.hsla();
    let row = div()
        .id(("agenda-row", i))
        .h(px(agenda_row_px()))
        .px(px(AGENDA_ROW_PAD_PX))
        .rounded(px(crate::components::lists::radius(crate::style::radius(tokens::MD))))
        .when(r.now, |el| el.bg(stripe.with_alpha(alpha(NOW_FILL, palette)).hsla()))
        .row()
        .items_center()
        .gap(px(tokens::SM + crate::kit::metrics::NUDGE))
        .child(
            div()
                .w(px(AGENDA_TIME_W_PX))
                .flex_none()
                .flex()
                .flex_col()
                .cross_start()
                .font_features(tabular_nums())
                .when_some(nf, |el, f| el.font_family(f))
                .child(div().text_size(px(text::body_s())).font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().truncate().child(r.time.clone()))
                .when(!r.sub.is_empty(), |el| el.child(div().text_size(px(text::label())).text_color(muted).whitespace_nowrap().truncate().child(r.sub.clone()))),
        )
        .child(div().w(px(stripe_w_px())).h(px(STRIPE_H_PX)).flex_none().rounded_full().bg(stripe.hsla()))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(div().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).whitespace_nowrap().truncate().child(r.title.clone()))
                .when(!r.detail.is_empty(), |el| el.child(div().text_size(px(text::label())).text_color(muted).whitespace_nowrap().truncate().child(r.detail.clone()))),
        )
        .when(r.now, |el| el.child(badge(t("Now").into(), stripe, palette)));
    // One's own events open; the others are read-only.
    let Some(uid) = r.own.clone() else { return row.into_any_element() };
    let hover = wash(WASH_SOFT, palette);
    controls::action(row.cursor_pointer().hover(move |s| s.bg(hover.hsla())), palette, Rc::new(move |_, cx| event_form::open_own(&uid, cx))).into_any_element()
}

/// The height a panel gets on a screen `screen` px high, at most `most` of it
/// (`panels.max_height`).
fn room(screen: f32, most: f32) -> f32 {
    (screen - SCREEN_MARGIN_PX).min((screen - SCREEN_MARGIN_PX / 2.0) * most)
}

/// Whether the hero shows, and the panel's height, with `below` px under the
/// month and `room` px on the screen. Only the open form pushes it out.
fn panel_height(month: f32, below: f32, form: bool, room: f32) -> (bool, f32) {
    let bare = PAD_PX * 2.0 + month + below;
    let whole = bare + hero_h_px() + GAP_PX;
    if form && whole > room { (false, bare) } else { (true, whole) }
}

/// Builds the panel's render function. `size` receives the height the
/// content needs (the host morphs to it).
pub(super) fn view(p: PanelCx, size_cell: Rc<Cell<Size<Pixels>>>, focus: FocusHandle) -> impl Fn(&MandaraPalette, &mut Window, &mut App) -> AnyElement + 'static {
    let cache = RefCell::new(Cache::default());
    let watch = RefCell::new(OpenWatch::default());
    move |palette, window, cx| {
        let now = Local::now();
        redraw_in(until_next_tick(&now, true), window, cx);
        let frame = Instant::now();
        // A new opening: back to today, and take the keyboard.
        if watch.borrow_mut().frame(frame, p.progress()) {
            opened();
            focus.focus(window, cx);
        }
        let n = nav();
        if std::mem::take(&mut n.borrow_mut().take_keyboard) {
            focus.focus(window, cx);
        }
        if let Some(day) = event_form::follow_focus(window, cx) {
            n.borrow_mut().select(day);
        }
        let (view, selected, slide) = {
            let mut s = n.borrow_mut();
            s.views.track(window);
            if s.slide.is_animating() {
                let dt = s.clock.tick(frame);
                s.slide.step(dt);
                if s.slide.is_animating() {
                    window.request_animation_frame();
                } else {
                    s.clock.idle();
                }
            }
            (s.view, s.selected, s.slide.value())
        };

        let cfg = crate::state::config(cx).read(cx).snapshot();
        let o = Opts::of(&cfg, cx);
        let big_clock = cfg.datetime.big_clock_pattern(cfg.general.clock_24h);
        let mut c = cache.borrow_mut();
        let c = &mut *c;
        c.hero.update(&now, o, big_clock);
        c.grid.update(view, o);
        c.dots.update(days::grid_start(view, o.week_start), &cfg, cx);
        c.agenda.update(&now, selected, o, &cfg, cx);

        let week_numbers = cfg.datetime.week_numbers;
        let radius = PanelShape::of(cx).inner(PAD_PX);
        let today = now.date_naive();
        let width = panel_w_px() + if week_numbers { WEEK_COL_PX } else { 0.0 };
        let pattern = if event_form::is_open() { cfg.datetime.automatic_minutes(cfg.general.clock_24h) } else { "" };
        let form = event_form::card(&event_form::Frame { opts: o, pattern, today, width: width - PAD_PX * 2.0, radius, numbers: num_font(&o, cx) }, palette, window, cx);
        let below = match &form {
            Some((_, h)) => GAP_PX + h,
            None if c.agenda.show => GAP_PX + c.agenda.height(),
            None => 0.0,
        };
        let month_h = month_height(&o);
        let room = room(f32::from(window.viewport_size().height), cfg.panels.max_height());
        let (show_hero, want_h) = panel_height(month_h, below, form.is_some(), room);
        let want = size(px(width), px(want_h));
        if size_cell.get() != want {
            size_cell.set(want);
        }
        let frame = GridFrame { grid: &c.grid, dots: &c.dots, today, selected, view, slide, week_numbers, add: form.is_none() && cfg.calendar.enabled, opts: o };
        // Blocks keep their height while a low screen scrolls them.
        let scrolls = want_h > room;
        let block = |i| reveal_box(&p, i).when(scrolls, |el| el.flex_none());
        div()
            .id("clock-panel")
            .size_full()
            .p(px(PAD_PX))
            .flex()
            .flex_col()
            .gap(px(GAP_PX))
            .track_focus(&focus)
            .capture_key_down(|e: &KeyDownEvent, window, cx| {
                if event_form::capture(e, window, cx) {
                    cx.stop_propagation();
                }
            })
            .on_key_down(|e: &KeyDownEvent, window, cx| {
                if key(e, window, cx) {
                    cx.stop_propagation();
                }
            })
            // A screen too low for the form or the agenda scrolls them.
            .when(scrolls, |el| el.overflow_y_scroll())
            .when(show_hero, |el| el.child(block(0).child(hero(&c.hero, palette, radius, num_font(&o, cx), cx))))
            .child(block(1).child(month_card(frame, palette, radius, cx)))
            .map(|el| match form {
                Some((form, _)) => el.child(block(2).child(form)),
                None => el.when(c.agenda.show, |el| el.child(block(2).child(agenda_card(&c.agenda, palette, radius, num_font(&o, cx))))),
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights_add_up() {
        let mut a = Agenda::default();
        assert_eq!(a.height(), card_pad_px() * 2.0 + agenda_head_px() + agenda_empty_px(), "an empty day keeps one line");
        a.rows = (0..3).map(|_| AgendaRow { time: "".into(), sub: "".into(), title: "".into(), detail: "".into(), color: None, now: false, own: None }).collect();
        assert_eq!(a.height(), card_pad_px() * 2.0 + agenda_head_px() + agenda_row_px() * 3.0 + AGENDA_ROW_GAP_PX * 2.0);
    }

    #[test]
    fn only_a_form_that_does_not_fit_pushes_the_hero_out() {
        let bare = PAD_PX * 2.0 + 300.0 + 200.0;
        let whole = bare + hero_h_px() + GAP_PX;
        assert_eq!(panel_height(300.0, 200.0, true, whole), (true, whole));
        assert!(room(800.0, 0.92) < 700.0 && room(2160.0, 0.5) < 1080.0, "never more than the shell gives it");
        assert_eq!(panel_height(300.0, 200.0, true, whole - 1.0), (false, bare));
        assert_eq!(panel_height(300.0, 200.0, false, whole - 1.0), (true, whole), "the month alone stays as it was");
    }

    #[test]
    fn an_opening_is_seen_once() {
        let mut w = OpenWatch::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(w.frame(at(0), 0.0), "the first frame opens");
        assert!(!w.frame(at(10), 0.1) && !w.frame(at(20), 0.6) && !w.frame(at(30), 1.0), "the rest of the morph does not");
        assert!(!w.frame(at(1030), 1.0), "nor does the once-a-second tick");
        // Closing, then opening again straight away.
        assert!(!w.frame(at(1040), 0.5) && !w.frame(at(1050), 0.05));
        assert!(w.frame(at(1100), 0.1), "growing again is a new opening");
        assert!(!w.frame(at(1110), 0.3));
        // Closed for a while: the next frame opens even at full size.
        assert!(w.frame(at(9000), 1.0));
    }

    #[test]
    fn keys_follow_the_reading_direction() {
        assert_eq!(key_step("right", false, false), Some(Step::Days(1)));
        assert_eq!(key_step("right", false, true), Some(Step::Days(-1)), "right goes back in a right-to-left calendar");
        assert_eq!(key_step("down", false, false), Some(Step::Days(7)));
        assert_eq!(key_step("pageup", false, false), Some(Step::Months(-1)));
        assert_eq!(key_step("pagedown", true, false), Some(Step::Months(YEAR_MONTHS)));
        assert_eq!(key_step("home", false, false), Some(Step::Today));
        assert_eq!(key_step("n", false, false), Some(Step::Add));
        assert_eq!(key_step("escape", false, false), None, "Esc still closes the panel");
    }

    fn opts(eastern: bool, hijri: bool) -> Opts {
        Opts {
            week_start: 0,
            eastern,
            hijri,
            hijri_offset: 0,
            weekend: mandara_config::desktop::Weekend::Auto.days_from_monday(false, false),
            arabic_ui: false,
            lang: mandara_i18n::Lang::En,
            locale: chrono::Locale::en_US,
        }
    }

    #[test]
    fn grid_labels_weeks_and_weekends() {
        let mut g = Grid::default();
        let nov = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        g.update(nov, opts(false, false));
        assert_eq!(g.cells.len(), GRID_DAYS);
        assert_eq!(g.title.as_ref(), "November 2026");
        assert_eq!(g.weekdays.iter().map(|(l, _)| l.as_ref()).collect::<String>(), "MTWTFSS");
        assert_eq!(g.weekdays.iter().filter(|(_, w)| *w).count(), 2);
        // Mon 26 Oct opens the page; Sun 1 Nov closes its first week.
        assert_eq!((g.cells[0].label.as_ref(), g.cells[0].in_month), ("26", false));
        assert!(g.cells[6].in_month && g.cells[6].weekend);
        assert_eq!(g.weeks.first().map(|w| w.as_ref()), Some("44"));
        assert!(g.hijri_title.is_none() && g.cells[6].hijri.is_empty());
        g.update(nov, opts(true, true));
        assert_eq!(g.cells[6].label.as_ref(), "١", "Eastern Arabic numerals");
        assert_eq!(g.title.as_ref(), "November ٢٠٢٦");
        assert!(!g.cells[6].hijri.is_empty());
        assert!(g.hijri_title.as_ref().is_some_and(|t| t.contains("Jumada")), "{:?}", g.hijri_title);
    }

    #[test]
    fn navigation_turns_months_and_holds_for_goto() {
        let n = nav();
        let start = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        {
            let mut s = n.borrow_mut();
            s.selected = start;
            s.view = days::month_start(start);
        }
        // `go_to` without an App: mirror its state change.
        let next = days::add_months(start, 1);
        {
            let mut s = n.borrow_mut();
            let dir = days::months_between(s.view, days::month_start(next)).signum() as f32;
            s.selected = next;
            s.view = days::month_start(next);
            s.slide.snap_to(dir);
            s.slide.set_target(0.0);
            assert!(s.slide.is_animating(), "a new month slides in");
            s.hold = true;
        }
        opened();
        assert_eq!(selected(), next, "an opening after goto keeps the day");
        opened();
        assert_eq!(selected(), Local::now().date_naive(), "the next opening is back to today");
    }
}
