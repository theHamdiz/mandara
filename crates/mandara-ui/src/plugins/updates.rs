//! Updates: checks every detected package manager (pacman via
//! `checkupdates`, AUR helpers, APT, DNF, Zypper, Flatpak) read-only on a
//! configurable interval while the chip is in the bar, and on demand. The
//! chip carries a count badge; the panel lists packages grouped by source
//! with old → new versions (the changed part lit with the accent), per-source
//! errors and hints and the latest Arch news headline (fetched only while the
//! panel is open).
//!
//! "Update" runs the system update itself ([`system`]): the distribution's
//! own package manager through Mandara's password dialog (polkit and the
//! root-owned admin helper), with live phases, progress and log, then on
//! Arch the AUR helper as you (its `sudo` asks through the same dialog),
//! then Flatpak as you. On NixOS the panel manages generations instead.
//! Image-based systems stay in the panel. An AUR failure that needs a
//! person can still open a terminal; Update all never does.
//! Commands: `updates list|check|sources|run|apply|job|cancel|news` and
//! `updates nixos …`.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

mod system;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, ElementId, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder as _, px, size,
};
use mandara_core::{ToGpui, oklab_gradient};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{
    ArgKind, ArgSpec, CommandSpec, Output, PanelCx, PanelSpec, PluginInstance, PluginManifest,
    PluginRegistry,
};
use mandara_services::sysupdate::aur::AurHelper;
use mandara_services::sysupdate::job::Request;
use mandara_services::sysupdate::nixos::{self as nix, NixAction};
use mandara_services::sysupdate::{self, System};
use mandara_services::updates::{
    self, CargoTarget, CheckOptions, CheckResult, NewsItem, Package, SourceKind, SourceReport,
};
use mandara_theme::{Color, MandaraPalette};
use serde_json::json;

use super::model_view;
use super::panel_fx::{
    ANGLE_DIAGONAL_DEG, ANGLE_RIGHT_DEG, EXPIRY_MARGIN, header_h, pill_h_px, rows_list,
    PanelShape, SMALL_ICON_PX, TINT_FILL, TINT_HOVER, ViewSet, alpha, empty_state, glass_card,
    glow, header, partner, readable, redraw_in,
};
use crate::bidi::Bidi as _;
use crate::fonts::tabular_nums;
use crate::icons::icon;
use crate::kit::{icon_button, reveal, text, tokens};
use crate::text_field::TextField;

pub const ID: &str = "updates";

/// Default check interval (`plugins.settings.updates.interval_hours`).
pub const DEFAULT_INTERVAL_HOURS: i64 = 3;
const MIN_INTERVAL_HOURS: i64 = 1;
const MAX_INTERVAL_HOURS: i64 = 24;
const SECS_PER_MIN: i64 = 60;
const SECS_PER_HOUR: i64 = 60 * SECS_PER_MIN;
const SECS_PER_DAY: i64 = 24 * SECS_PER_HOUR;
/// First check after the chip appears (keeps shell start-up light).
const DEFAULT_FIRST_CHECK_DELAY_S: u64 = 20;
/// Longest first-check delay accepted (`first_check_delay_s`).
const MAX_FIRST_CHECK_DELAY_S: u64 = 600;
/// News headlines shown by default (`news_count`) and at most.
const DEFAULT_NEWS_COUNT: usize = 1;
const MAX_NEWS_COUNT: usize = 5;
/// How often the scheduler looks whether a check is due.
const SCHEDULER_TICK: Duration = Duration::from_secs(60);
/// The news feed is refetched at most this often.
const NEWS_TTL: Duration = Duration::from_secs(3600);
/// One turn of the "checking" spinner.
const SPIN: Duration = Duration::from_millis(900);
/// Search appears once there are more packages than this.
const SEARCH_MIN: usize = 12;
/// Most source tiles in one row: four leave every tile wide enough for
/// its name and number; five would crowd them.
const TILE_MAX_COLS: usize = 4;
/// Package rows rendered at most (per group).
const ROWS_PER_GROUP: usize = 150;
/// Log lines `updates job` returns.
const JOB_LOG_LINES: usize = 20;
/// `run_in` values: Mandara runs the update (default), or a terminal.
const RUN_IN_MANDARA: &str = "mandara";
const RUN_IN_TERMINAL: &str = "terminal";
/// `aur_helper`: pick the installed one (paru first).
pub const AUR_HELPER_AUTO: &str = "auto";
/// Cached last result (survives shell restarts so it isn't re-announced).
const CACHE_FILE: &str = "updates.json";

const PANEL_W: f32 = 560.0;
const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const TILE_H: f32 = 66.0;
const TILE_GAP: f32 = 8.0;
const NEWS_H: f32 = 58.0;
const CONTROLS_H: f32 = 36.0;
const GROUP_H: f32 = 52.0;
const ROW_H: f32 = 36.0;
const ROW_GAP: f32 = 2.0;
/// Rows visible before the list scrolls (the cut half row hints at more).
const VISIBLE_ROWS: f32 = 9.5;
/// Visible list height before it scrolls (the cut row hints at more).
const LIST_MAX_H: f32 = VISIBLE_ROWS * (ROW_H + ROW_GAP);
const EMPTY_H: f32 = 196.0;
fn button_h() -> f32 {
    pill_h_px()
}
const OLD_VERSION_MAX_W: f32 = 150.0;
/// Height changes smaller than this don't resize the panel.
const SIZE_EPSILON_PX: f32 = 0.5;

// Visual tokens of this panel (px unless noted; alpha pairs are
// `(dark, light)`).
/// Small tinted label badge (repo names, counts).
const BADGE_H_PX: f32 = 16.0;
const BADGE_PAD_X_PX: f32 = 6.0;
const BADGE_TEXT_PX: f32 = 10.0;
const BADGE_TINT: (f32, f32) = (0.14, 0.1);
/// Label size of buttons: half a step above the label size.
fn button_text_px() -> f32 {
    text::label() + 0.5
}
const BUTTON_PAD_X_PX: f32 = 12.0;
const CHECK_PAD_X_PX: f32 = 11.0;
const BUTTON_GAP_PX: f32 = 6.0;
const CHECK_GAP_PX: f32 = 5.0;
/// Glow under the gradient Update button: alpha, blur, y offset.
const BUTTON_GLOW: (f32, f32, f32) = (0.3, 8.0, 1.0);
const BUTTON_HOVER_OPACITY: f32 = 0.92;
/// Update buttons dim while a system update runs.
const BUSY_OPACITY: f32 = 0.5;
/// The check button dims while a check runs.
const CHECKING_OPACITY: f32 = 0.85;
/// Old version text alpha and the arrow glyph between versions.
const OLD_VERSION_ALPHA: f32 = 0.85;
const ARROW_ICON_PX: f32 = 11.0;
/// Package rows: inset past the guide line, right padding, guide inset
/// from the row height and its alpha.
const ROW_PAD_START_PX: f32 = 16.0;
const ROW_PAD_END_PX: f32 = 10.0;
const ROW_INNER_GAP_PX: f32 = 10.0;
const GUIDE_INSET_PX: f32 = 12.0;
const GUIDE_ALPHA: f32 = 0.09;
const ROW_HOVER: (f32, f32) = (0.05, 0.04);
const GROUP_SELECTED: (f32, f32) = (0.08, 0.06);
const GROUP_PAD_X_PX: f32 = 8.0;
/// Source avatar of a group row: side, radius, glyph, gradient alphas.
const GROUP_AVATAR_PX: f32 = 34.0;
const GROUP_AVATAR_RADIUS_PX: f32 = 11.0;
const GROUP_AVATAR_ICON_PX: f32 = 17.0;
const AVATAR_FILL: (f32, f32) = (0.2, 0.1);
const LINE_GAP_PX: f32 = 1.0;
const INLINE_GAP_PX: f32 = 6.0;
/// Chevron box and glyph.
const CHEVRON_BOX_PX: f32 = 16.0;
/// Source tiles: padding, glyph, big number size / line height, caption.
const TILE_PAD_X_PX: f32 = 12.0;
const TILE_PAD_Y_PX: f32 = 9.0;
const TILE_ICON_PX: f32 = 13.0;
const TILE_VALUE_PX: f32 = 20.0;
const TILE_VALUE_LINE_PX: f32 = 22.0;
const TILE_VALUE_GAP_PX: f32 = 7.0;
const TILE_CAPTION_PAD_PX: f32 = 2.0;
const TILE_CAPTION_PX: f32 = 10.5;
/// News card: padding, hover wash, bell tile (side, radius, alpha, glyph),
/// external-link glyph.
const NEWS_PAD_X_PX: f32 = 12.0;
const NEWS_GAP_PX: f32 = 10.0;
const NEWS_HOVER_ALPHA: f32 = 0.03;
const NEWS_ICON_BOX_PX: f32 = 32.0;
const NEWS_ICON_RADIUS_PX: f32 = 10.0;
const NEWS_ICON_FILL_ALPHA: f32 = 0.14;
const NEWS_ICON_PX: f32 = 15.0;
const NEWS_LINK_ICON_PX: f32 = 13.0;
/// Search field: left / right padding, radius, glyph, clear button.
const SEARCH_PAD_START_PX: f32 = 12.0;
const SEARCH_PAD_END_PX: f32 = 2.0;
const SEARCH_RADIUS_PX: f32 = 12.0;
const SEARCH_ICON_PX: f32 = 14.0;
const CLEAR_BUTTON_PX: f32 = 26.0;
/// Toast: height, padding, shadow (alpha pair, blur, y), icon disc.
const TOAST_H_PX: f32 = 36.0;
const TOAST_PAD_START_PX: f32 = 6.0;
const TOAST_PAD_END_PX: f32 = 14.0;
const TOAST_SHADOW: (f32, f32) = (0.45, 0.14);
const TOAST_SHADOW_BLUR_PX: f32 = 14.0;
const TOAST_SHADOW_DY_PX: f32 = 4.0;
const TOAST_GAP_PX: f32 = 8.0;
const TOAST_ICON_DISC_PX: f32 = 24.0;
const TOAST_ICON_FILL_ALPHA: f32 = 0.16;
/// The toast stays this many paddings narrower than the panel.
const TOAST_SIDE_PADS: f32 = 4.0;
/// Rows sit this far inside the card radius, never rounder than the min.
const ROW_RADIUS_INSET_PX: f32 = 2.0;
const MIN_ROW_RADIUS_PX: f32 = 10.0;
/// Chip: glyph, dim alphas while a check runs (its count:
/// `crate::bar::badge`).
const CHIP_ICON_PX: f32 = 15.0;
const CHIP_CHECKING_ICON_ALPHA: f32 = 0.5;
const CHIP_CHECKING_BADGE_ALPHA: f32 = 0.55;

// ── Shared model ─────────────────────────────────────────────────────────

#[derive(Default)]
struct Model {
    /// The full last result, shared so renders borrow it instead of
    /// cloning every package. Held only while a panel is open; reloaded
    /// from the cache file on the next open.
    result: Option<Rc<CheckResult>>,
    /// Pending updates of the last check (what the bar chip shows).
    count: usize,
    /// When the last check ran (drives the scheduler while `result` is
    /// freed).
    checked_at: Option<i64>,
    /// A cache reload for a reopened panel is in flight.
    reloading: bool,
    /// Panels of this plugin currently open (any monitor).
    open_panels: usize,
    /// The AUR helper that updates the AUR (the preferred one when it is
    /// installed), resolved off the UI thread with each check (looking it
    /// up walks `$PATH`).
    helper: Option<AurHelper>,
    checking: bool,
    /// CLI callers waiting for the running check.
    waiters: Vec<async_channel::Sender<Result<String, String>>>,
    /// Total that was last announced (notifications only fire on growth).
    announced: usize,
    news: Option<Result<Vec<NewsItem>, String>>,
    news_at: Option<Instant>,
    news_loading: bool,
    /// Expanded groups; `None` until the user touches one (then the first
    /// non-empty source is open).
    expanded: Option<HashSet<SourceKind>>,
    status: Option<(bool, String, Instant)>,
    /// The chip and panel views; async results notify only these.
    views: ViewSet,
    /// The panel views alone: job progress, the filter and opened groups
    /// change nothing on the chip.
    panels: ViewSet,
    /// How this system updates (detected off the UI thread).
    system: Option<System>,
    /// The job card's log is open, and its visible lines (copied only when
    /// the job's revision changes).
    log_open: bool,
    log_cache: (u64, Vec<SharedString>),
    /// System restart warning kept while a Cargo follow-up replaces the
    /// finished system card.
    held_restart: Option<String>,
    /// NixOS generations view.
    nix: system::NixState,
}

impl Model {
    /// Records `r` as the latest result; the package lists are only kept
    /// while a panel shows them.
    fn set_result(&mut self, r: CheckResult) {
        self.count = r.total();
        self.checked_at = Some(r.checked_at);
        self.result = (self.open_panels > 0).then(|| Rc::new(r));
    }

    /// Takes the reloaded cache for a reopened panel. A check that finished
    /// meanwhile is newer. A cache that can't be read any more counts as "not
    /// checked", or the open panel would ask for it again on every frame.
    fn reloaded(&mut self, cached: Option<CheckResult>) {
        self.reloading = false;
        if self.result.is_some() || self.open_panels == 0 {
            return;
        }
        match cached {
            Some(r) => self.result = Some(Rc::new(r)),
            None => self.checked_at = None,
        }
    }

    /// Drops panel-only data once no panel is open (the chip keeps its
    /// count; only the headlines the news cards can show are kept).
    fn free_panel_data(&mut self) {
        self.result = None;
        self.status = None;
        self.nix.free();
        self.log_cache = (u64::MAX, Vec::new());
        if let Some(Ok(items)) = &mut self.news {
            items.truncate(MAX_NEWS_COUNT);
            items.shrink_to_fit();
        }
    }
}

/// Reloads the cached result for a reopened panel (off the UI thread).
fn reload_result(m: &Shared, cx: &mut App) {
    {
        let mut mb = m.borrow_mut();
        if mb.reloading || mb.result.is_some() {
            return;
        }
        mb.reloading = true;
    }
    let task = cx.background_executor().spawn(async { load_cache() });
    let weak = Rc::downgrade(m);
    cx.spawn(async move |cx| {
        let cached = task.await;
        let Some(m) = weak.upgrade() else { return };
        m.borrow_mut().reloaded(cached);
        cx.update(|cx| notify_panels(&m, cx));
    })
    .detach();
}

/// Re-renders the views of `m` (never every window).
fn notify(m: &Shared, cx: &mut App) {
    let views = m.borrow().views.clone();
    views.notify(cx);
}

/// Re-renders the panels of `m` for a change the chip doesn't show.
fn notify_panels(m: &Shared, cx: &mut App) {
    let panels = m.borrow().panels.clone();
    panels.notify(cx);
}

type Shared = Rc<RefCell<Model>>;

thread_local! {
    /// One checker shared by every bar instance; dropped (stopping the
    /// scheduler) when the last chip / panel goes away.
    static SHARED: RefCell<Weak<RefCell<Model>>> = const { RefCell::new(Weak::new()) };
}

fn alive() -> Option<Shared> {
    SHARED.with(|s| s.borrow().upgrade())
}

fn cache_path() -> std::path::PathBuf {
    mandara_config::paths::cache_dir().join(CACHE_FILE)
}

fn load_cache() -> Option<CheckResult> {
    serde_json::from_slice(&std::fs::read(cache_path()).ok()?).ok()
}

fn save_cache(r: &CheckResult) {
    let path = cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec(r) {
        let _ = std::fs::write(path, bytes);
    }
}

struct Settings {
    interval_secs: i64,
    opts: CheckOptions,
    notify: bool,
    /// Wait after login before the first check (`first_check_delay_s`).
    first_check_delay: Duration,
    terminal: String,
    /// Run updates in Mandara (with progress) rather than a terminal.
    in_mandara: bool,
    /// The AUR helper chosen in Studio (`aur_helper`; `None`: automatic).
    aur_helper: Option<AurHelper>,
}

/// News headlines shown (`news_count`).
fn news_count(s: &mandara_config::PluginsConfig) -> usize {
    (s.setting(ID, "news_count", DEFAULT_NEWS_COUNT as f64).round().max(1.0) as usize).min(MAX_NEWS_COUNT)
}

/// NixOS generations a clean-up keeps by default (`nixos_keep`).
fn nixos_keep(s: &mandara_config::PluginsConfig) -> u32 {
    (s.setting(ID, "nixos_keep", f64::from(system::DEFAULT_KEEP)).round().max(1.0) as u32).min(*nix::KEEP_RANGE.end())
}

fn settings(cx: &App) -> Settings {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let s = &cfg.plugins;
    Settings {
        interval_secs: s
            .setting(ID, "interval_hours", DEFAULT_INTERVAL_HOURS)
            .clamp(MIN_INTERVAL_HOURS, MAX_INTERVAL_HOURS)
            * SECS_PER_HOUR,
        opts: CheckOptions {
            aur: s.setting(ID, "aur", true),
            flatpak: s.setting(ID, "flatpak", true),
            cargo: s.setting(ID, "cargo", true),
        },
        notify: s.setting(ID, "notify", true),
        first_check_delay: Duration::from_secs(
            (s.setting(
                ID,
                "first_check_delay_s",
                DEFAULT_FIRST_CHECK_DELAY_S as f64,
            )
            .round()
            .max(0.0) as u64)
                .min(MAX_FIRST_CHECK_DELAY_S),
        ),
        // The plugin's own terminal, else Studio → Applications' choice.
        terminal: Some(s.setting(ID, "terminal", String::new()))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| cfg.apps.terminal_command().unwrap_or_default()),
        in_mandara: s.setting(ID, "run_in", String::from(RUN_IN_MANDARA)) != RUN_IN_TERMINAL,
        aur_helper: AurHelper::from_id(&s.setting(ID, "aur_helper", String::from(AUR_HELPER_AUTO))),
    }
}

fn now_secs() -> i64 {
    chrono::Local::now().timestamp()
}

/// The shared model, created (with its scheduler) on first use.
fn shared(cx: &mut App) -> Shared {
    if let Some(m) = alive() {
        return m;
    }
    let m: Shared = Rc::new(RefCell::new(Model::default()));
    SHARED.with(|s| *s.borrow_mut() = Rc::downgrade(&m));
    // The cached result (file read + JSON parse) and the AUR helper lookup
    // stay off the UI thread.
    let preferred = settings(cx).aur_helper;
    let load = cx.background_executor().spawn(async move {
        (
            load_cache(),
            updates::aur_helper_preferring(preferred),
            sysupdate::current_system(),
        )
    });
    let weak = Rc::downgrade(&m);
    cx.spawn(async move |cx| {
        let (cached, helper, system) = load.await;
        if let Some(m) = weak.upgrade() {
            {
                let mut mb = m.borrow_mut();
                mb.helper = helper;
                mb.system = Some(system);
                if mb.checked_at.is_none()
                    && let Some(r) = cached
                {
                    mb.announced = r.total();
                    mb.set_result(r);
                }
            }
            cx.update(|cx| notify(&m, cx));
        }
        let delay = cx.update(|cx| settings(cx).first_check_delay);
        cx.background_executor().timer(delay).await;
        loop {
            let Some(m) = weak.upgrade() else { break };
            cx.update(|cx| {
                let interval = settings(cx).interval_secs;
                let due = {
                    let mb = m.borrow();
                    !mb.checking && mb.checked_at.is_none_or(|at| now_secs() - at >= interval)
                };
                if due {
                    start_check(&m, None, cx);
                }
            });
            drop(m);
            cx.background_executor().timer(SCHEDULER_TICK).await;
        }
    })
    .detach();
    m
}

fn result_json(r: &CheckResult) -> String {
    serde_json::to_string_pretty(r).unwrap_or_default()
}

/// Starts a check unless one is running; `reply` receives the result.
fn start_check(
    m: &Shared,
    reply: Option<async_channel::Sender<Result<String, String>>>,
    cx: &mut App,
) {
    {
        let mut mb = m.borrow_mut();
        mb.waiters.extend(reply);
        if mb.checking {
            return;
        }
        mb.checking = true;
        mb.nix.free();
    }
    let Settings {
        opts,
        aur_helper: preferred,
        ..
    } = settings(cx);
    // Check, cache write and helper lookup all run off the UI thread.
    let task = cx.background_executor().spawn(async move {
        let result = updates::check(opts);
        save_cache(&result);
        (result, updates::aur_helper_preferring(preferred))
    });
    let weak = Rc::downgrade(m);
    cx.spawn(async move |cx| {
        let (result, helper) = task.await;
        cx.update(|cx| {
            if let Some(m) = weak.upgrade() {
                m.borrow_mut().helper = helper;
                absorb(&m, result, cx);
                notify(&m, cx);
            }
        });
    })
    .detach();
    notify(m, cx);
}

fn absorb(m: &Shared, result: CheckResult, cx: &mut App) {
    let total = result.total();
    let grew = {
        let mut mb = m.borrow_mut();
        mb.checking = false;
        let grew = total > mb.announced;
        mb.announced = total;
        let waiters = std::mem::take(&mut mb.waiters);
        if !waiters.is_empty() {
            let json = result_json(&result);
            for w in waiters {
                let _ = w.try_send(Ok(json.clone()));
            }
        }
        grew
    };
    let body = (grew && settings(cx).notify).then(|| {
        result
            .sources
            .iter()
            .filter(|s| !s.packages.is_empty())
            .map(|s| format!("{} {}", s.kind.label(), s.packages.len()))
            .collect::<Vec<_>>()
            .join(" · ")
    });
    m.borrow_mut().set_result(result);
    if let Some(body) = body {
        crate::plugins::notifications::send(
            cx,
            mandara_services::NotificationCommand::Post {
                app: t("Updates").into(),
                icon: "package".into(),
                summary: tf("{count} updates available", &[("count", &total)]),
                body,
            },
        );
    }
}

/// Opens a terminal for an AUR failure that needs a person. Update all
/// never uses this.
fn run_in_terminal(m: Option<&Shared>, command: &str, cx: &mut App) -> Result<String, String> {
    let result = updates::open_terminal(&settings(cx).terminal, command);
    if let Some(m) = m {
        let msg = match &result {
            Ok(term) => tf(
                "Opened {terminal}: {command}",
                &[("terminal", term), ("command", &command)],
            ),
            Err(e) => e.clone(),
        };
        m.borrow_mut().status = Some((result.is_ok(), msg, Instant::now()));
    }
    result
}

fn fetch_news(m: &Shared, cx: &mut App) {
    {
        let mut mb = m.borrow_mut();
        if mb.news_loading || mb.news_at.is_some_and(|t| t.elapsed() < NEWS_TTL) {
            return;
        }
        mb.news_loading = true;
    }
    let task = cx
        .background_executor()
        .spawn(async move { updates::fetch_news() });
    let weak = Rc::downgrade(m);
    cx.spawn(async move |cx| {
        let news = task.await;
        if let Some(m) = weak.upgrade() {
            {
                let mut mb = m.borrow_mut();
                mb.news = Some(news);
                mb.news_at = Some(Instant::now());
                mb.news_loading = false;
            }
            cx.update(|cx| notify_panels(&m, cx));
        }
    })
    .detach();
}

/// "Checked just now / 5 min ago / 3 h ago / 27 Oct".
pub fn checked_label(ts: i64) -> String {
    let secs = (now_secs() - ts).max(0);
    match secs {
        ..SECS_PER_MIN => t("Checked just now").to_string(),
        SECS_PER_MIN..SECS_PER_HOUR => tf("Checked {n} min ago", &[("n", &(secs / SECS_PER_MIN))]),
        SECS_PER_HOUR..SECS_PER_DAY => tf("Checked {n} h ago", &[("n", &(secs / SECS_PER_HOUR))]),
        _ => {
            use chrono::TimeZone as _;
            let date = chrono::Local
                .timestamp_opt(ts, 0)
                .single()
                .map(|d| crate::widgets::clock::localized(&d, "%d %b"))
                .unwrap_or_default();
            tf("Checked {date}", &[("date", &date)])
        }
    }
}

fn source_icon(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Aur => "globe",
        SourceKind::Flatpak => "box",
        SourceKind::Cargo => "package",
        _ => "package",
    }
}

/// Packages of `report` matching `q` (name or repo, case-insensitive).
/// An empty query lowercases nothing.
fn matching<'a>(report: &'a SourceReport, q: &str) -> Vec<&'a Package> {
    if q.is_empty() {
        return report.packages.iter().collect();
    }
    let q = q.to_lowercase();
    report
        .packages
        .iter()
        .filter(|p| {
            p.name.to_lowercase().contains(&q)
                || p.repo
                    .as_deref()
                    .is_some_and(|r| r.to_lowercase().contains(&q))
        })
        .collect()
}

// ── Pieces ───────────────────────────────────────────────────────────────

fn badge(label: impl Into<SharedString>, tint: Color, palette: &MandaraPalette) -> AnyElement {
    div()
        .flex_none()
        .h(px(BADGE_H_PX))
        .px(px(BADGE_PAD_X_PX))
        .rounded_full()
        .row()
        .items_center()
        .bg(tint.with_alpha(alpha(BADGE_TINT, palette)).hsla())
        .font_features(tabular_nums())
        .text_size(px(BADGE_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint.hsla())
        .child(label.into())
        .into_any_element()
}

/// What an Update button does.
#[derive(Clone, Debug, PartialEq)]
enum UpdateAction {
    /// Mandara runs it, with progress and its own password dialog.
    Job(Request),
    /// The system job, then cargo-installed crates in the same panel.
    JobThenCargo {
        request: Request,
        packages: Vec<CargoTarget>,
    },
    /// Nothing Mandara can run here; the panel explains why. Never a terminal.
    Blocked(String),
}

/// Whether Mandara's own update job updates `kind` on `system`: Flatpak
/// always, a package manager only when it is the system's own (so `dnf` on
/// a Debian system goes to the terminal), the AUR on Arch when an AUR
/// helper (`aur`) is installed.
fn job_covers(kind: SourceKind, system: Option<System>, aur: Option<AurHelper>) -> bool {
    use mandara_services::sysupdate::plan::BackendId as B;
    match (kind, system) {
        (SourceKind::Flatpak, _) => true,
        (SourceKind::Aur, Some(System::Managed(B::Pacman))) => aur.is_some(),
        (_, Some(System::Managed(backend))) => matches!(
            (kind, backend),
            (SourceKind::Pacman, B::Pacman)
                | (SourceKind::Apt, B::Apt)
                | (SourceKind::Dnf, B::Dnf)
                | (SourceKind::Zypper, B::ZypperDup | B::ZypperUpdate)
                | (SourceKind::Xbps, B::Xbps)
                | (SourceKind::Apk, B::Apk)
                | (SourceKind::Pkg, B::Pkg)
        ),
        _ => false,
    }
}

/// The action of one source's Update button: just that source.
fn source_action(
    kind: SourceKind,
    command: &str,
    system: Option<System>,
    _in_mandara: bool,
    aur: Option<AurHelper>,
) -> UpdateAction {
    match (kind, aur) {
        (SourceKind::Flatpak, _) => UpdateAction::Job(Request::Flatpak),
        (SourceKind::Aur, Some(helper)) if job_covers(kind, system, aur) => {
            UpdateAction::Job(Request::Aur {
                helper,
                flatpak: false,
            })
        }
        (SourceKind::Cargo, _) => UpdateAction::Blocked(
            t("Cargo updates run in Mandara from Update or Update all").into(),
        ),
        _ if job_covers(kind, system, aur) => UpdateAction::Job(Request::System { flatpak: false }),
        _ => UpdateAction::Blocked(blocked_reason(kind, system, aur, command)),
    }
}

fn blocked_reason(
    kind: SourceKind,
    system: Option<System>,
    aur: Option<AurHelper>,
    command: &str,
) -> String {
    if kind == SourceKind::Aur && aur.is_none() {
        return t("No AUR helper is installed (paru, yay, pikaur, Aura, trizen or Shelly)").into();
    }
    if let Some(explanation) = system.and_then(System::explanation) {
        return explanation;
    }
    tf(
        "Mandara can't run this update here ({command})",
        &[("command", &command)],
    )
}

/// The action of "Update all": one job in Mandara when it covers every
/// pending source (on Arch: pacman, then the AUR helper, then Flatpak).
/// Cargo alone runs as its own rootless job; mixed with a package manager
/// the system job runs first, then Cargo. A source Mandara cannot update
/// here stays blocked in the panel.
fn all_action(
    kinds: &[SourceKind],
    cargo_packages: &[CargoTarget],
    aur: Option<AurHelper>,
    system: Option<System>,
    in_mandara: bool,
) -> UpdateAction {
    let _ = in_mandara;
    // Cargo-only: its own rootless job updates exactly the outdated crates.
    if kinds == [SourceKind::Cargo] {
        return UpdateAction::Job(Request::Cargo {
            packages: cargo_packages.to_vec(),
        });
    }
    let cargo = kinds.contains(&SourceKind::Cargo);
    let rest: Vec<SourceKind> = kinds
        .iter()
        .copied()
        .filter(|k| *k != SourceKind::Cargo)
        .collect();
    let flatpak = rest.contains(&SourceKind::Flatpak);
    let covered = rest.iter().all(|&k| job_covers(k, system, aur));
    let aur_pending = aur.filter(|_| rest.contains(&SourceKind::Aur));
    // Only AUR packages (and Flatpak) pending: the repositories are
    // current, so the AUR step needs no root step (and no second password).
    let system_pending = rest
        .iter()
        .any(|k| !matches!(k, SourceKind::Aur | SourceKind::Flatpak));
    let request = system.filter(|_| covered).and_then(|s| match aur_pending {
        Some(helper) if system_pending => Some(Request::SystemAur { flatpak, helper }),
        Some(helper) => Some(Request::Aur { helper, flatpak }),
        // Repositories are current: Flatpak alone needs no system upgrade
        // and no password.
        None if !system_pending && flatpak => Some(Request::Flatpak),
        None => system::system_request(s, flatpak),
    });
    match request {
        Some(r) if cargo => UpdateAction::JobThenCargo {
            request: r,
            packages: cargo_packages.to_vec(),
        },
        Some(r) => UpdateAction::Job(r),
        None if rest.is_empty() && cargo => UpdateAction::Job(Request::Cargo {
            packages: cargo_packages.to_vec(),
        }),
        None if rest.iter().all(|k| matches!(k, SourceKind::Flatpak)) && flatpak && !cargo => {
            UpdateAction::Job(Request::Flatpak)
        }
        None if rest
            .iter()
            .all(|k| matches!(k, SourceKind::Flatpak | SourceKind::Cargo))
            && flatpak
            && cargo =>
        {
            UpdateAction::JobThenCargo {
                request: Request::Flatpak,
                packages: cargo_packages.to_vec(),
            }
        }
        None => UpdateAction::Blocked(
            system
                .and_then(System::explanation)
                .unwrap_or_else(|| t("Mandara can't update every pending source here").into()),
        ),
    }
}

/// Starts `action`; records a toast on `m` when it can't start.
fn run_action(m: &Shared, action: &UpdateAction, cx: &mut App) {
    match action {
        UpdateAction::Job(r) => {
            if let Err(e) = system::start(r.clone(), cx) {
                m.borrow_mut().status = Some((false, e, Instant::now()));
            } else {
                system::clear_follow_up_cargo();
            }
        }
        UpdateAction::JobThenCargo { request, packages } => {
            if let Err(e) = system::start(request.clone(), cx) {
                m.borrow_mut().status = Some((false, e, Instant::now()));
            } else {
                system::set_follow_up_cargo(packages.clone());
            }
        }
        UpdateAction::Blocked(reason) => {
            m.borrow_mut().status = Some((false, reason.clone(), Instant::now()));
        }
    }
    notify_panels(m, cx);
}

/// The accent gradient "Update" button (runs the update, or opens the
/// terminal).
fn update_button(
    id: ElementId,
    label: &'static str,
    action: UpdateAction,
    m: &Shared,
    palette: &MandaraPalette,
) -> AnyElement {
    use crate::components::buttons::{Ink, designed};
    let from = palette.primary;
    let to = partner(palette.primary).with_lightness(palette.primary.lightness());
    let ink = palette.on_primary;
    let m = m.clone();
    let runs = matches!(
        action,
        UpdateAction::Job(_) | UpdateAction::JobThenCargo { .. }
    );
    let busy = runs && system::running();
    let glyph = if runs { "download" } else { "info" };
    // Designed shapes are filled with the gradient's start; the classic
    // pill keeps the gradient and its glow.
    let hover = from.mix(ink, crate::kit::alpha::HOVER_FILLED);
    let el = div()
        .id(id.clone())
        .h(px(button_h()))
        .px(px(BUTTON_PAD_X_PX))
        .flex_none();
    designed(
        el,
        id,
        button_h(),
        false,
        Ink {
            bg: Some(from),
            hover,
            outline: None,
        },
        Some(palette),
        |el| {
            el.rounded_full()
                .bg(oklab_gradient(ANGLE_RIGHT_DEG, from, to))
                .shadow(vec![glow(
                    readable(from, palette).with_alpha(BUTTON_GLOW.0),
                    BUTTON_GLOW.1,
                    0.0,
                    BUTTON_GLOW.2,
                )])
                .hover(|s| s.opacity(BUTTON_HOVER_OPACITY))
        },
    )
    .row()
    .items_center()
    .gap(px(BUTTON_GAP_PX))
    .cursor_pointer()
    .text_size(px(button_text_px()))
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(ink.hsla())
    .child(icon(glyph, SMALL_ICON_PX, ink))
    .child(label)
    .when(busy, |el| el.opacity(BUSY_OPACITY))
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        if !busy {
            run_action(&m, &action, cx);
        }
    })
    .into_any_element()
}

/// `old → new`, the changed tail of `new` lit with the accent.
fn version_cell(p: &Package, palette: &MandaraPalette) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let dim = palette.on_surface_variant;
    // Old → new reads left to right in every language, like the numbers.
    let cell = div()
        .flex_none()
        .ltr_row()
        .items_center()
        .gap(px(INLINE_GAP_PX))
        .font_features(tabular_nums())
        .text_size(px(text::body_s()));
    if p.old.is_empty() && p.new.is_empty() {
        return cell
            .text_color(dim.hsla())
            .child(t("update available"))
            .into_any_element();
    }
    let (same, changed) = updates::version_split(&p.old, &p.new);
    cell.when(!p.old.is_empty(), |el| {
        el.child(
            div()
                .max_w(px(OLD_VERSION_MAX_W))
                .truncate()
                .text_color(dim.with_alpha(OLD_VERSION_ALPHA).hsla())
                .child(p.old.clone()),
        )
        .child(icon("arrow", ARROW_ICON_PX, dim))
    })
    .child(
        div()
            .ltr_row()
            .whitespace_nowrap()
            .child(
                div()
                    .text_color(palette.on_surface.hsla())
                    .child(same.to_string()),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent.hsla())
                    .child(changed.to_string()),
            ),
    )
    .into_any_element()
}

/// One package; `index` is its position in the list (a cheap element id
/// instead of formatting the name into one on every frame).
fn package_row(index: usize, p: &Package, radius: f32, palette: &MandaraPalette) -> AnyElement {
    let hover = palette.on_surface.with_alpha(alpha(ROW_HOVER, palette));
    div()
        .id(ElementId::named_usize("upd-pkg", index))
        .h(px(ROW_H))
        .flex_none()
        .pad_start(px(ROW_PAD_START_PX))
        .pad_end(px(ROW_PAD_END_PX))
        .rounded(px(radius))
        .row()
        .items_center()
        .gap(px(ROW_INNER_GAP_PX))
        .hover(move |s| s.bg(hover.hsla()))
        // A guide line ties the rows to their group.
        .child(
            div()
                .w(px(2.0))
                .h(px(ROW_H - GUIDE_INSET_PX))
                .flex_none()
                .rounded_full()
                .bg(palette.on_surface.with_alpha(GUIDE_ALPHA).hsla()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .row()
                .items_center()
                .gap(px(INLINE_GAP_PX))
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(text::body_s()))
                        .font_weight(FontWeight::MEDIUM)
                        .child(p.name.clone()),
                )
                .when_some(p.repo.clone(), |el, r| {
                    el.child(badge(r, readable(palette.tertiary, palette), palette))
                }),
        )
        .child(version_cell(p, palette))
        .into_any_element()
}


fn group_row(
    report: &SourceReport,
    shown: usize,
    expanded: bool,
    action: UpdateAction,
    m: &Shared,
    radius: f32,
    palette: &MandaraPalette,
) -> AnyElement {
    let kind = report.kind;
    let n = report.packages.len();
    let accent = readable(palette.primary, palette);
    let (tint, detail): (Color, String) = if let Some(e) = &report.error {
        (readable(palette.urgent_coral, palette), e.clone())
    } else if let Some(h) = &report.hint {
        (readable(palette.warning_amber, palette), h.clone())
    } else if n == 0 {
        (
            readable(palette.success_emerald, palette),
            t("Up to date").to_string(),
        )
    } else {
        (palette.on_surface_variant, report.command.clone())
    };
    let hover = palette.on_surface.with_alpha(alpha(ROW_HOVER, palette));
    let sel = accent.with_alpha(alpha(GROUP_SELECTED, palette));
    let m2 = m.clone();
    let lead_tint = if report.error.is_some() {
        palette.urgent_coral
    } else {
        palette.primary
    };
    div()
        .id(ElementId::Name(SharedString::new_static(kind.id())))
        .h(px(GROUP_H))
        .flex_none()
        .px(px(GROUP_PAD_X_PX))
        .rounded(px(radius))
        .row()
        .items_center()
        .gap(px(ROW_INNER_GAP_PX))
        .when(n > 0, |el| el.cursor_pointer())
        .when(expanded && n > 0, |el| el.bg(sel.hsla()))
        .when(!expanded && n > 0, |el| {
            el.hover(move |s| s.bg(hover.hsla()))
        })
        .child(
            div()
                .size(px(GROUP_AVATAR_PX))
                .flex_none()
                .rounded(px(crate::style::radius(GROUP_AVATAR_RADIUS_PX)))
                .bg(oklab_gradient(
                    ANGLE_DIAGONAL_DEG,
                    readable(lead_tint, palette).with_alpha(AVATAR_FILL.0),
                    readable(partner(lead_tint), palette).with_alpha(AVATAR_FILL.1),
                ))
                .row()
                .items_center()
                .justify_center()
                .child(icon(
                    source_icon(kind),
                    GROUP_AVATAR_ICON_PX,
                    readable(lead_tint, palette),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(LINE_GAP_PX))
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(INLINE_GAP_PX))
                        .child(
                            div()
                                .text_size(px(text::body()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(kind.label()),
                        )
                        .when(n > 0, |el| {
                            let label = if shown < n {
                                format!("{shown}/{n}")
                            } else {
                                n.to_string()
                            };
                            el.child(badge(label, accent, palette))
                                .child(crate::bidi::disclosure(expanded, CHEVRON_BOX_PX, SMALL_ICON_PX, palette.on_surface_variant))
                        }),
                )
                .child(
                    div()
                        .text_size(px(text::label()))
                        .text_color(tint.hsla())
                        .truncate()
                        .child(detail),
                ),
        )
        .when(n > 0, |el| {
            el.child(update_button(
                "upd-run".into(),
                t("Update"),
                action,
                m,
                palette,
            ))
        })
        .on_click(move |_, _, cx| {
            if n == 0 {
                return;
            }
            {
                let mut mb = m2.borrow_mut();
                let first = first_open(mb.result.as_deref());
                let set = mb
                    .expanded
                    .get_or_insert_with(|| first.into_iter().collect());
                if !set.remove(&kind) {
                    set.insert(kind);
                }
            }
            notify_panels(&m2, cx);
        })
        .into_any_element()
}

/// The group open by default: the first source with packages.
fn first_open(result: Option<&CheckResult>) -> Option<SourceKind> {
    result?
        .sources
        .iter()
        .find(|s| !s.packages.is_empty())
        .map(|s| s.kind)
}

/// Balanced tile rows: one row for at most [`TILE_MAX_COLS`] sources,
/// then evenly filled rows, so no lone tile is stretched across a row.
fn tile_counts(n: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut left = n;
    let mut rows = n.div_ceil(TILE_MAX_COLS);
    while left > 0 {
        let count = left.div_ceil(rows);
        out.push(count);
        left -= count;
        rows -= 1;
    }
    out
}

/// Width of one tile in a row of `cols` equal cells, gaps included.
fn tile_width(cols: usize) -> f32 {
    (PANEL_W - PAD * 2.0 - TILE_GAP * (cols - 1) as f32) / cols as f32
}

fn tile(report: &SourceReport, radius: f32, palette: &MandaraPalette, width: f32) -> AnyElement {
    let n = report.packages.len();
    let (tint, detail) = if report.error.is_some() {
        (
            readable(palette.urgent_coral, palette),
            t("Check failed").to_string(),
        )
    } else if report.hint.is_some() {
        (
            readable(palette.warning_amber, palette),
            t("Needs pacman-contrib").to_string(),
        )
    } else if n == 0 {
        (
            readable(palette.success_emerald, palette),
            t("Up to date").to_string(),
        )
    } else {
        // The big number already says how many; the caption says what.
        (readable(palette.primary, palette), t("pending").to_string())
    };
    glass_card(palette)
        .rounded(px(radius))
        .flex_none()
        .w(px(width))
        .min_w(px(0.0))
        .h(px(TILE_H))
        .px(px(TILE_PAD_X_PX))
        .py(px(TILE_PAD_Y_PX))
        .flex()
        .flex_col()
        .justify_between()
        .child(
            div()
                .row()
                .items_center()
                .gap(px(INLINE_GAP_PX))
                .child(icon(source_icon(report.kind), TILE_ICON_PX, tint))
                .child(
                    div()
                        .text_size(px(text::label()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.on_surface_variant.hsla())
                        .child(report.kind.label()),
                ),
        )
        .child(
            div()
                .row()
                .items_end()
                .gap(px(TILE_VALUE_GAP_PX))
                .child(
                    div()
                        .font_features(tabular_nums())
                        .text_size(px(TILE_VALUE_PX))
                        .line_height(px(TILE_VALUE_LINE_PX))
                        .font_weight(FontWeight::MEDIUM)
                        .child(if report.error.is_some() || report.hint.is_some() {
                            "–".to_string()
                        } else {
                            n.to_string()
                        }),
                )
                .child(
                    div()
                        .pb(px(TILE_CAPTION_PAD_PX))
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(TILE_CAPTION_PX))
                        .text_color(tint.hsla())
                        .child(detail),
                ),
        )
        .into_any_element()
}

/// News cards shown for up to `count` headlines (one card while loading,
/// on errors or with no news).
fn news_shown(m: &Shared, count: usize) -> usize {
    match &m.borrow().news {
        Some(Ok(items)) => items.len().clamp(1, count.max(1)),
        _ => 1,
    }
}

/// The `i`-th news card.
fn news_card(m: &Shared, i: usize, radius: f32, palette: &MandaraPalette) -> AnyElement {
    let (item, loading, error) = {
        let mb = m.borrow();
        match &mb.news {
            Some(Ok(items)) => (items.get(i).cloned(), mb.news_loading, None),
            Some(Err(e)) => (None, mb.news_loading, Some(e.clone())),
            None => (None, true, None),
        }
    };
    let accent = readable(palette.tertiary, palette);
    let (title, sub) = match (&item, &error) {
        (Some(n), _) => {
            let when = n.published.map(|ts| {
                use chrono::TimeZone as _;
                chrono::Local
                    .timestamp_opt(ts, 0)
                    .single()
                    .map(|d| crate::widgets::clock::localized(&d, "%d %b %Y"))
                    .unwrap_or_default()
            });
            (
                n.title.clone(),
                when.map(|w| tf("Arch Linux news · {date}", &[("date", &w)]))
                    .unwrap_or_else(|| t("Arch Linux news").to_string()),
            )
        }
        (None, Some(e)) => (t("News unavailable").to_string(), e.clone()),
        (None, None) if loading => (
            t("Loading Arch news…").to_string(),
            "archlinux.org".to_string(),
        ),
        (None, None) => (t("No news").to_string(), "archlinux.org".to_string()),
    };
    let link = item.map(|n| n.link).filter(|l| !l.is_empty());
    let hover = palette.on_surface.with_alpha(NEWS_HOVER_ALPHA);
    glass_card(palette)
        .id(("upd-news", i))
        .rounded(px(radius))
        .h(px(NEWS_H))
        .px(px(NEWS_PAD_X_PX))
        .row()
        .items_center()
        .gap(px(NEWS_GAP_PX))
        .when(link.is_some(), |el| {
            el.cursor_pointer().hover(move |s| s.bg(hover.hsla()))
        })
        .child(
            div()
                .size(px(NEWS_ICON_BOX_PX))
                .flex_none()
                .rounded(px(crate::style::radius(NEWS_ICON_RADIUS_PX)))
                .bg(accent.with_alpha(NEWS_ICON_FILL_ALPHA).hsla())
                .row()
                .items_center()
                .justify_center()
                .child(icon("bell", NEWS_ICON_PX, accent)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(LINE_GAP_PX))
                .child(
                    div()
                        .text_size(px(text::body_s()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(text::label()))
                        .text_color(palette.on_surface_variant.hsla())
                        .truncate()
                        .child(sub),
                ),
        )
        .when(link.is_some(), |el| {
            el.child(icon(
                "external",
                NEWS_LINK_ICON_PX,
                palette.on_surface_variant,
            ))
        })
        .on_click(move |_, _, _| {
            if let Some(link) = link.clone() {
                std::thread::spawn(move || {
                    if let Err(e) = mandara_services::session::open_uri(&link) {
                        tracing::warn!("updates: {e}");
                    }
                });
            }
        })
        .into_any_element()
}

fn check_button(m: &Shared, checking: bool, palette: &MandaraPalette) -> AnyElement {
    use crate::components::buttons::{Ink, designed};
    let accent = readable(palette.primary, palette);
    let hover = accent.with_alpha(alpha(TINT_HOVER, palette));
    let spinner = gpui::svg()
        .path(crate::icons::path("refresh"))
        .size(px(SMALL_ICON_PX))
        .flex_none()
        .text_color(accent.hsla())
        .with_timed_transformation(gpui::TimedTransformation::rotation(SPIN, gpui::Transformation::default()));
    let m = m.clone();
    let fill = accent.with_alpha(alpha(TINT_FILL, palette));
    // While checking it is inert: no hover.
    let ink_of = Ink {
        bg: Some(fill),
        hover: if checking { fill } else { hover },
        outline: None,
    };
    let el = div()
        .id("upd-check")
        .h(px(button_h()))
        .px(px(CHECK_PAD_X_PX))
        .flex_none();
    designed(
        el,
        "upd-check",
        button_h(),
        false,
        ink_of,
        Some(palette),
        |el| {
            el.rounded_full()
                .bg(fill.hsla())
                .when(!checking, |el| el.hover(move |s| s.bg(hover.hsla())))
        },
    )
    .row()
    .items_center()
    .gap(px(CHECK_GAP_PX))
    .text_size(px(button_text_px()))
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(accent.hsla())
    .when(checking, |el| {
        el.opacity(CHECKING_OPACITY)
            .child(spinner)
            .child(t("Checking…"))
    })
    .when(!checking, |el| {
        // start_check notifies the plugin's views itself.
        el.cursor_pointer()
            .child(icon("refresh", SMALL_ICON_PX, accent))
            .child(t("Check now"))
            .on_click(move |_, _, cx| start_check(&m, None, cx))
    })
    .into_any_element()
}

fn search_box(
    m: &Shared,
    field: &Entity<TextField>,
    query: &str,
    palette: &MandaraPalette,
    cx: &mut App,
) -> AnyElement {
    let (m, f) = (m.clone(), field.clone());
    let focused = crate::components::inputs::embed(field, cx);
    crate::components::inputs::search_frame(div(), SEARCH_RADIUS_PX, focused, palette)
        .flex_1()
        .min_w(px(0.0))
        .h(px(CONTROLS_H))
        .pad_start(px(SEARCH_PAD_START_PX))
        .pad_end(px(SEARCH_PAD_END_PX))
        .row()
        .items_center()
        .gap(px(crate::components::inputs::SEARCH_GAP_PX))
        .child(icon("search", SEARCH_ICON_PX, palette.on_surface_variant))
        .child(div().flex_1().min_w(px(0.0)).child(field.clone()))
        .when(!query.is_empty(), |el| {
            el.child(icon_button(
                "upd-clear",
                "close",
                CLEAR_BUTTON_PX,
                palette.on_surface_variant,
                None,
                move |_, cx| {
                    f.update(cx, |f, cx| {
                        f.set("");
                        cx.notify();
                    });
                    notify_panels(&m, cx);
                },
            ))
        })
        .into_any_element()
}

fn toast(ok: bool, msg: String, palette: &MandaraPalette) -> AnyElement {
    let tint = readable(
        if ok {
            palette.success_emerald
        } else {
            palette.urgent_coral
        },
        palette,
    );
    div()
        .absolute()
        .left(px(PAD))
        .right(px(PAD))
        .bottom(px(PAD))
        .row()
        .justify_center()
        .child(
            div()
                .max_w(px(PANEL_W - PAD * TOAST_SIDE_PADS))
                .h(px(TOAST_H_PX))
                .pad_start(px(TOAST_PAD_START_PX))
                .pad_end(px(TOAST_PAD_END_PX))
                .rounded_full()
                .bg(palette.surface_container_high.hsla())
                .shadow(vec![glow(
                    Color::oklch(0.0, 0.0, 0.0).with_alpha(alpha(TOAST_SHADOW, palette)),
                    TOAST_SHADOW_BLUR_PX,
                    0.0,
                    TOAST_SHADOW_DY_PX,
                )])
                .row()
                .items_center()
                .gap(px(TOAST_GAP_PX))
                .child(
                    div()
                        .size(px(TOAST_ICON_DISC_PX))
                        .flex_none()
                        .rounded_full()
                        .bg(tint.with_alpha(TOAST_ICON_FILL_ALPHA).hsla())
                        .row()
                        .items_center()
                        .justify_center()
                        .child(icon(
                            if ok { "terminal" } else { "close" },
                            SMALL_ICON_PX,
                            tint,
                        )),
                )
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(text::body_s()))
                        .font_weight(FontWeight::MEDIUM)
                        .child(msg),
                ),
        )
        .into_any_element()
}

// ── Panel ────────────────────────────────────────────────────────────────

struct View {
    p: PanelCx,
    m: Shared,
    field: Entity<TextField>,
    size_cell: Rc<Cell<gpui::Size<gpui::Pixels>>>,
    /// The close watch of this panel runs.
    watching: Rc<Cell<bool>>,
}

impl View {
    /// Frees the package lists when the last panel closes.
    fn watch_close(&self, cx: &mut App) {
        if self.watching.get() {
            return;
        }
        self.m.borrow_mut().open_panels += 1;
        let m = self.m.clone();
        super::panel_fx::visibility::on_close(&self.p, &self.watching, cx, move |_| {
            let mut mb = m.borrow_mut();
            mb.open_panels = mb.open_panels.saturating_sub(1);
            if mb.open_panels == 0 {
                mb.free_panel_data();
            }
        });
    }

    /// The reopened panel while its result reloads: the header and a
    /// placeholder at the last height (no reflow when it lands).
    fn reloading(&self, checked_at: i64, checking: bool, palette: &MandaraPalette) -> AnyElement {
        let accent = readable(palette.primary, palette);
        let body_h =
            (f32::from(self.size_cell.get().height) - PAD * 2.0 - header_h() - GAP).max(EMPTY_H);
        let head = header(
            "package",
            accent,
            t("Updates"),
            checked_label(checked_at),
            palette,
            Some(check_button(&self.m, checking, palette)),
        );
        div()
            .relative()
            .size_full()
            .p(px(PAD))
            .flex()
            .flex_col()
            .child(reveal(&self.p, 0, head))
            .child(div().h(px(GAP)))
            .child(reveal(
                &self.p,
                1,
                empty_state(
                    "package",
                    checked_label(checked_at),
                    SharedString::default(),
                    body_h,
                    palette,
                ),
            ))
            .into_any_element()
    }

    fn render(&self, palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
        let m = &self.m;
        {
            let mb = m.borrow();
            mb.views.track(window);
            mb.panels.track(window);
        }
        let (news, news_count, nixos_keep) = {
            let cfg = crate::state::config(cx).read(cx).get();
            let s = &cfg.plugins;
            (s.setting(ID, "arch_news", true), news_count(s), nixos_keep(s))
        };
        let visible = self.p.progress() > 0.0;
        if visible {
            self.watch_close(cx);
        }
        let (freed_at, checking) = {
            let mb = m.borrow();
            (mb.checked_at.filter(|_| mb.result.is_none()), mb.checking)
        };
        if let Some(at) = freed_at {
            if visible {
                reload_result(m, cx);
            }
            return self.reloading(at, checking, palette);
        }
        let shape = PanelShape::of(cx);
        let card_r = shape.inner(PAD);
        let row_r = crate::components::lists::radius((card_r - ROW_RADIUS_INSET_PX).max(MIN_ROW_RADIUS_PX));
        let query = self.field.read(cx).value.clone();
        let q = query.trim();

        // Toast lifetime.
        let status = {
            let mut mb = m.borrow_mut();
            let toast_for = crate::state::config(cx).read(cx).snapshot().panels.toast();
            if mb
                .status
                .as_ref()
                .is_some_and(|(_, _, at)| at.elapsed() >= toast_for)
            {
                mb.status = None;
            }
            mb.status.clone()
        };
        if let Some((_, _, at)) = &status {
            redraw_in(
                crate::state::config(cx)
                    .read(cx)
                    .snapshot()
                    .panels
                    .toast()
                    .saturating_sub(at.elapsed())
                    + EXPIRY_MARGIN,
                window,
                cx,
            );
        }

        let (result, checking, expanded, helper, system) = {
            let mb = m.borrow();
            (
                mb.result.clone(),
                mb.checking,
                mb.expanded.clone(),
                mb.helper,
                mb.system,
            )
        };
        let reports: &[SourceReport] = result.as_ref().map_or(&[], |r| &r.sources);
        let total: usize = reports.iter().map(|r| r.packages.len()).sum();
        let has_pacman = reports.iter().any(|r| r.kind == SourceKind::Pacman);
        let nixos = system == Some(System::NixOs);
        let show_news = news && has_pacman && !nixos;

        // ── The system update job, and NixOS generations ─────────────────
        let job = system::job_card(m, card_r, palette, cx);
        let nix_view = nixos.then(|| {
            if visible {
                system::load_nix(m, cx);
            }
            m.borrow_mut().nix.keep.get_or_insert(nixos_keep);
            system::nix_view(m, card_r, row_r, palette)
        });
        if visible && show_news {
            fetch_news(m, cx);
        }

        // ── Header ───────────────────────────────────────────────────────
        let accent = readable(palette.primary, palette);
        let subtitle = match (&result, checking) {
            (_, true) => t("Checking for updates…").to_string(),
            (Some(r), false) if total > 0 => format!(
                "{} · {}",
                if total == 1 {
                    t("1 update").to_string()
                } else {
                    tf("{count} updates", &[("count", &total)])
                },
                checked_label(r.checked_at)
            ),
            (Some(r), false) => checked_label(r.checked_at),
            (None, false) => t("Not checked yet").to_string(),
        };
        let head = header(
            "package",
            accent,
            t("Updates").to_string(),
            subtitle,
            palette,
            Some(check_button(m, checking, palette)),
        );

        // ── Source tiles ─────────────────────────────────────────────────
        let counts = tile_counts(reports.len());
        let cols = counts.iter().copied().max().unwrap_or(1);
        let width = tile_width(cols);
        let mut pending_reports = reports.iter();
        let tile_rows: Vec<AnyElement> = counts
            .iter()
            .map(|&count| {
                div()
                    .row()
                    .justify_center()
                    .gap(px(TILE_GAP))
                    .children(
                        pending_reports
                            .by_ref()
                            .take(count)
                            .map(|r| tile(r, card_r, palette, width)),
                    )
                    .into_any_element()
            })
            .collect();
        let tiles_h = if tile_rows.is_empty() {
            0.0
        } else {
            tile_rows.len() as f32 * TILE_H + (tile_rows.len() - 1) as f32 * TILE_GAP
        };

        // ── Groups ───────────────────────────────────────────────────────
        let searching = !q.is_empty();
        let open = expanded.unwrap_or_else(|| first_open(result.as_deref()).into_iter().collect());
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut list_h = 0.0;
        let mut matches = 0usize;
        let mut package_index = 0usize;
        for r in reports {
            let hits = matching(r, q);
            matches += hits.len();
            if searching && hits.is_empty() {
                continue;
            }
            let is_open = !r.packages.is_empty() && (searching || open.contains(&r.kind));
            // Cargo updates run as their own rootless job (the outdated
            // crates), like Flatpak; every other source goes through
            // `source_action`.
            let action = match r.kind {
                SourceKind::Cargo => UpdateAction::Job(Request::Cargo {
                    packages: r.packages.iter().map(CargoTarget::from_package).collect(),
                }),
                _ => source_action(r.kind, &r.command, system, true, helper),
            };
            rows.push(group_row(r, hits.len(), is_open, action, m, row_r, palette));
            list_h += GROUP_H + ROW_GAP;
            if is_open {
                for p in hits.iter().take(ROWS_PER_GROUP) {
                    rows.push(package_row(package_index, p, row_r, palette));
                    package_index += 1;
                    list_h += ROW_H + ROW_GAP;
                }
            }
        }
        let errors = reports
            .iter()
            .any(|r| r.error.is_some() || r.hint.is_some());
        let empty_kind: Option<(&'static str, String, String)> = if result.is_none() {
            Some(if checking {
                (
                    "refresh",
                    t("Checking for updates…").to_string(),
                    t("Asking each package manager").to_string(),
                )
            } else {
                (
                    "package",
                    t("Not checked yet").to_string(),
                    t("Press Check now to look for updates").to_string(),
                )
            })
        } else if reports.is_empty() {
            Some((
                "package",
                t("No package manager found").to_string(),
                t("Supports pacman, AUR helpers, APT, DNF, Zypper, XBPS, apk, Cargo and Flatpak")
                    .to_string(),
            ))
        } else if searching && matches == 0 {
            Some((
                "search",
                tf(
                    "No package matches \u{201c}{query}\u{201d}",
                    &[("query", &q)],
                ),
                t("Try another name or repository").to_string(),
            ))
        } else if total == 0 && !errors {
            Some((
                "check",
                t("Everything is up to date").to_string(),
                result
                    .as_ref()
                    .map(|r| checked_label(r.checked_at))
                    .unwrap_or_default(),
            ))
        } else {
            None
        };
        // Up-to-date sources stay listed under the empty state only when
        // something needs attention (errors / hints).
        let list_h = match &empty_kind {
            Some(_) => EMPTY_H,
            None => list_h.min(LIST_MAX_H),
        };
        // On NixOS the generations view replaces the package list; only
        // pending Flatpak updates are listed below it.
        let show_list = !nixos || total > 0;

        // ── Controls: search + update all ────────────────────────────────
        let show_controls = total > 0;
        let kinds: Vec<SourceKind> = reports
            .iter()
            .filter(|r| !r.packages.is_empty())
            .map(|r| r.kind)
            .collect();
        let cargo_packages: Vec<CargoTarget> = reports
            .iter()
            .find(|r| r.kind == SourceKind::Cargo)
            .map(|r| r.packages.iter().map(CargoTarget::from_package).collect())
            .unwrap_or_default();
        let all = all_action(&kinds, &cargo_packages, helper, system, true);
        let controls = div()
            .h(px(CONTROLS_H))
            .row()
            .items_center()
            .gap(px(tokens::SM))
            .when(total > SEARCH_MIN, |el| {
                el.child(search_box(m, &self.field, &query, palette, cx))
            })
            .when(total <= SEARCH_MIN, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(text::body_s()))
                        .text_color(palette.on_surface_variant.hsla())
                        .child(tf(
                            "{count} packages from {sources} sources",
                            &[("count", &total), ("sources", &kinds.len())],
                        )),
                )
            })
            .child(update_button(
                "upd-run-all".into(),
                t("Update all"),
                all,
                m,
                palette,
            ));

        // ── Size ─────────────────────────────────────────────────────────
        let mut height = PAD * 2.0 + header_h();
        let tiles_h = if nixos { 0.0 } else { tiles_h };
        if let Some((_, h)) = &job {
            height += GAP + h;
        }
        if let Some((_, h)) = &nix_view {
            height += GAP + h;
        }
        if tiles_h > 0.0 {
            height += GAP + tiles_h;
        }
        let news_n = if show_news {
            news_shown(m, news_count)
        } else {
            0
        };
        if news_n > 0 {
            height += GAP + news_n as f32 * NEWS_H + (news_n - 1) as f32 * TILE_GAP;
        }
        if show_controls {
            height += GAP + CONTROLS_H;
        }
        if show_list {
            height += GAP + list_h;
        }
        if (f32::from(self.size_cell.get().height) - height).abs() > SIZE_EPSILON_PX {
            self.size_cell.set(size(px(PANEL_W), px(height)));
        }

        let list: AnyElement = match empty_kind {
            Some((icon_name, title, hint)) => {
                empty_state(icon_name, title, hint, EMPTY_H, palette).into_any_element()
            }
            None => rows_list("upd-list", list_h, ROW_GAP, rows, palette),
        };

        let p = &self.p;
        let mut index = 0;
        let mut next = || {
            index += 1;
            index
        };
        div()
            .relative()
            .size_full()
            .p(px(PAD))
            .flex()
            .flex_col()
            .child(reveal(p, 0, head))
            .when_some(job, |el, (card, _)| {
                el.child(div().h(px(GAP))).child(reveal(p, next(), card))
            })
            .when_some(nix_view, |el, (parts, _)| {
                el.child(div().h(px(GAP))).child(reveal(
                    p,
                    next(),
                    div().flex().flex_col().gap(px(GAP)).children(parts),
                ))
            })
            .when(tiles_h > 0.0, |el| {
                el.child(div().h(px(GAP))).child(reveal(
                    p,
                    next(),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(TILE_GAP))
                        .children(tile_rows),
                ))
            })
            .when(news_n > 0, |el| {
                el.child(div().h(px(GAP))).child(reveal(
                    p,
                    next(),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(TILE_GAP))
                        .children((0..news_n).map(|i| news_card(m, i, card_r, palette))),
                ))
            })
            .when(show_controls, |el| {
                el.child(div().h(px(GAP)))
                    .child(reveal(p, next(), controls))
            })
            .when(show_list, |el| {
                el.child(div().h(px(GAP))).child(reveal(p, next(), list))
            })
            .when_some(status, |el, (ok, msg, _)| el.child(toast(ok, msg, palette)))
            .into_any_element()
    }
}

fn chip(m: &Shared, palette: &MandaraPalette, window: &Window, cx: &App) -> AnyElement {
    let (count, checking) = {
        let mb = m.borrow();
        mb.views.track(window);
        (mb.count, mb.checking)
    };
    let fg = if checking {
        palette.on_surface.with_alpha(CHIP_CHECKING_ICON_ALPHA)
    } else if count > 0 {
        palette.primary
    } else {
        palette.on_surface
    };
    let size = crate::style::bar_icon(CHIP_ICON_PX);
    // While checking, the old count stays, faded (over the bar's own colour,
    // so the badge stays one solid tone on the item's shape).
    let fill = if checking {
        palette
            .primary
            .with_alpha(CHIP_CHECKING_BADGE_ALPHA)
            .over(crate::shell::frame_color(palette))
    } else {
        palette.primary
    };
    crate::bar::badge::counted(
        icon("package", size, fg),
        size,
        count,
        crate::bar::badge::Badge {
            fill,
            ink: palette.on_primary,
            glow: None,
        },
        ID,
        palette,
        cx,
    )
}

// ── Commands ─────────────────────────────────────────────────────────────

/// A blocking job on a thread, answered as a pending JSON text result.
fn pending(job: impl FnOnce() -> Result<String, String> + Send + 'static) -> Output {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.try_send(job());
    });
    Output::Pending(rx)
}

fn check_now(cx: &mut App) -> Output {
    match alive() {
        Some(m) => {
            let (tx, rx) = async_channel::bounded(1);
            start_check(&m, Some(tx), cx);
            Output::Pending(rx)
        }
        None => {
            let opts = settings(cx).opts;
            pending(move || {
                let r = updates::check(opts);
                save_cache(&r);
                Ok(result_json(&r))
            })
        }
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Updates"), tk("Pending package updates from pacman, the AUR, APT, DNF, Zypper, XBPS, apk, Cargo and Flatpak, installed with live progress; NixOS generations"), None).opt_in(), |window, cx, panel_cx| {
        let m = shared(cx);
        // Typing re-renders this plugin's panels only.
        let views = m.borrow().panels.clone();
        let field = cx.new(|cx| TextField::new(String::new(), t("Filter packages…"), true, Rc::new(move |_, _, cx| views.notify(cx)), cx));
        let bar_m = m.clone();
        let bar = model_view(None, move |palette, window, cx| chip(&bar_m, palette, window, cx), window, cx);
        let size_cell = Rc::new(Cell::new(size(px(PANEL_W), px(EMPTY_H + header_h() + PAD * 2.0 + GAP))));
        let secondary_m = m.clone();
        let view = View { p: panel_cx.clone(), m, field, size_cell: size_cell.clone(), watching: Rc::default() };
        let panel = model_view(None, move |palette, window, cx| view.render(palette, window, cx), window, cx);
        PluginInstance {
            bar: Some(bar),
            panel: Some(PanelSpec { view: panel, size: size_cell }),
            // Right-click the chip: check now.
            on_secondary_click: Some(Rc::new(move |_, cx| start_check(&secondary_m, None, cx))),
            ..PluginInstance::empty()
        }
    });
    r.command(
        ID,
        CommandSpec::new_output(
            "updates list",
            tk("Pending updates by source (the last check; runs one if there is none)"),
            |_, cx| {
                if let Some(r) = alive().and_then(|m| m.borrow().result.clone()) {
                    return Ok(Output::Value(super::json(&*r)));
                }
                if let Some(r) = load_cache() {
                    return Ok(Output::Value(super::json(r)));
                }
                Ok(check_now(cx))
            },
        ),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "updates check",
            tk("Check every package source now (read-only)"),
            |_, cx| Ok(check_now(cx)),
        ),
    );
    r.command(
        ID,
        CommandSpec::new("updates sources", tk("Detected package sources, their checkers and update commands"), |_, cx| {
            let s = settings(cx);
            // `recorded`: the sandbox's recorded-output fake runs updates (never in a release).
            // `aur_helper`: the one AUR updates run with (the preferred one when installed).
            Ok(json!({ "sources": updates::detect(s.opts), "terminal": updates::resolve_terminal(&s.terminal), "system": sysupdate::current_system(), "recorded": sysupdate::fake_active(), "run_in_mandara": s.in_mandara, "aur_helper": updates::aur_helper_preferring(s.aur_helper), "aur_helpers": updates::installed_aur_helpers() }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "updates run",
            tk("Update in Mandara (all sources with updates, or one); never opens a terminal"),
            |a, cx| {
                let what = a.get(0).unwrap_or("all");
                if what == "all" {
                    start_run_all(cx)
                } else {
                    start_run_source(what, cx)
                }
            },
        )
        .arg(
            ArgSpec::optional("source", ArgKind::String, tk("one source only")).choices(&[
                "pacman", "aur", "apt", "dnf", "zypper", "xbps", "apk", "flatpak", "cargo",
            ]),
        )
        .example("updates run flatpak"),
    );
    r.command(
        ID,
        CommandSpec::new_output("updates apply", tk("Update the system in Mandara, with progress and Mandara's password dialog (system, AUR, Flatpak; Cargo is a separate job)"), |a, cx| {
            let what = a.get(0).unwrap_or("all").to_string();
            if what == "cargo" {
                // The lookup reads files and waits on crates.io: keep it off
                // the foreground context, but hold the single job slot from
                // here so nothing else starts while it runs.
                system::reserve()?;
                if let Some(m) = alive() {
                    notify(&m, cx);
                }
                let (tx, rx) = async_channel::bounded(1);
                cx.spawn(async move |cx| {
                    let reply = match cx.background_executor().spawn(async { updates::cargo_outdated() }).await {
                        Ok(packages) => {
                            let packages: Vec<CargoTarget> = packages.iter().map(CargoTarget::from_package).collect();
                            cx.update(|cx| {
                                let request = Request::Cargo { packages };
                                system::start_reserved(request.clone(), cx)?;
                                if let Some(m) = alive() {
                                    notify(&m, cx);
                                }
                                Ok(json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }).to_string())
                            })
                        }
                        Err(e) => Err(e),
                    };
                    let failed = reply.is_err();
                    system::cancel_reservation();
                    if failed {
                        cx.update(|cx| {
                            if let Some(m) = alive() {
                                notify(&m, cx);
                            }
                        });
                    }
                    let _ = tx.send_blocking(reply);
                }).detach();
                return Ok(Output::Pending(rx));
            }
            start_apply(&what, cx)
        })
        .arg(ArgSpec::optional("what", ArgKind::String, tk("all (default: system sources), system, aur, flatpak or cargo")).choices(&["all", "system", "aur", "flatpak", "cargo"]))
        .example("updates apply"),
    );
    r.command(
        ID,
        CommandSpec::new("updates job", tk("The running or last system update: phase, progress, recent log lines and summary"), |_, _| {
            let Some(job) = system::active() else { return Ok(json!({ "job": null })) };
            Ok(job.with(|s| {
                json!({
                    "request": s.request,
                    "backend": s.backend,
                    "phase": s.phase(),
                    "step": s.step,
                    "steps": s.steps,
                    "counts": s.tracker.counts(),
                    "progress": s.overall(),
                    "current": s.tracker.current,
                    "cancellable": s.cancellable(),
                    "elapsed_secs": s.started.elapsed().as_secs(),
                    "log": s.log.iter().skip(s.log.len().saturating_sub(JOB_LOG_LINES)).collect::<Vec<_>>(),
                    "finished": s.finished,
                })
            }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new("updates cancel", tk("Stop the running system update (only while it is refreshing, downloading or building)"), |_, _| {
            let job = system::active().ok_or_else(|| t("No system update is running").to_string())?;
            if job.cancel() { Ok(json!({ "cancelling": true })) } else { Err(t("It can't be stopped now: packages are being installed").into()) }
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output("updates nixos generations", tk("NixOS system generations (and home-manager's), newest first"), |_, _| {
            Ok(pending(|| {
                let paths = sysupdate::nix_paths();
                let value = json!({ "setup": nix::setup(&paths), "system": nix::generations(&paths), "home_manager": nix::home_generations(&sysupdate::home_profile_dirs()) });
                Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
            }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "updates nixos diff",
            tk("What changed between two NixOS generations (packages and closure size)"),
            |a, _| {
                let num = |i: usize| {
                    a.get(i)
                        .and_then(|n| n.parse::<u32>().ok())
                        .ok_or_else(|| t("Expected a number").to_string())
                };
                let (from, to) = (num(0)?, num(1)?);
                Ok(pending(move || {
                    let paths = sysupdate::nix_paths();
                    nix::closure_diff(&paths.generation_link(from), &paths.generation_link(to))
                        .map(|d| serde_json::to_string_pretty(&d).unwrap_or_default())
                }))
            },
        )
        .arg(ArgSpec::required(
            "from",
            ArgKind::Integer,
            tk("older generation"),
        ))
        .arg(ArgSpec::required(
            "to",
            ArgKind::Integer,
            tk("newer generation"),
        ))
        .example("updates nixos diff 41 44"),
    );
    r.command(
        ID,
        CommandSpec::new("updates nixos run", tk("A NixOS action through Mandara's password dialog: update|rebuild <switch|boot|test|build>, rollback, switch-to <n>, clean keep <n>, clean older-than <days>"), |a, cx| {
            if sysupdate::current_system() != System::NixOs {
                return Err(t("This isn't NixOS").into());
            }
            let words: Vec<&str> = (0..).map_while(|i| a.get(i)).collect();
            let action = NixAction::parse(&words)?;
            system::start(Request::Nix { action }, cx)?;
            if let Some(m) = alive() {
                notify(&m, cx);
            }
            Ok(json!({ "started": action }))
        })
        .arg(ArgSpec::required("action", ArgKind::String, tk("update, rebuild, rollback, switch-to or clean")))
        .arg(ArgSpec::optional("value", ArgKind::String, tk("mode, generation, keep or older-than")))
        .arg(ArgSpec::optional("count", ArgKind::String, tk("the count for clean")))
        .example("updates nixos run update switch"),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "updates news",
            tk("Latest Arch Linux news headlines"),
            |_, _| {
                Ok(pending(|| {
                    updates::fetch_news()
                        .map(|items| serde_json::to_string_pretty(&items).unwrap_or_default())
                }))
            },
        ),
    );
}

/// `updates run` with no source: the same choice as the panel's Update all.
/// A last check that shows only Cargo starts the rootless Cargo job.
fn start_run_all(cx: &mut App) -> Result<Output, String> {
    let cached = alive()
        .and_then(|m| m.borrow().result.clone())
        .or_else(|| load_cache().map(std::rc::Rc::new));
    let Some(result) = cached else {
        return start_run_all_uncached(cx);
    };
    let s = settings(cx);
    let kinds: Vec<SourceKind> = result
        .sources
        .iter()
        .filter(|r| !r.packages.is_empty())
        .map(|r| r.kind)
        .filter(|k| s.opts.cargo || *k != SourceKind::Cargo)
        .collect();
    if kinds.is_empty() {
        return Err(t("Everything is up to date").into());
    }
    let cargo_packages: Vec<CargoTarget> = if s.opts.cargo {
        result
            .sources
            .iter()
            .find(|r| r.kind == SourceKind::Cargo)
            .map(|r| r.packages.iter().map(CargoTarget::from_package).collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let helper = updates::aur_helper_preferring(s.aur_helper).filter(|_| s.opts.aur);
    let system = sysupdate::current_system();
    match all_action(&kinds, &cargo_packages, helper, Some(system), true) {
        UpdateAction::Job(request @ Request::Cargo { .. }) => {
            system::start(request.clone(), cx)?;
            system::clear_follow_up_cargo();
            if let Some(m) = alive() {
                notify(&m, cx);
            }
            Ok(Output::Value(
                json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }),
            ))
        }
        UpdateAction::Job(request) => {
            system::start(request.clone(), cx)?;
            system::clear_follow_up_cargo();
            if let Some(m) = alive() {
                notify(&m, cx);
            }
            Ok(Output::Value(
                json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }),
            ))
        }
        UpdateAction::JobThenCargo { request, packages } => {
            system::start(request.clone(), cx)?;
            queue_cargo_follow_up(packages);
            if let Some(m) = alive() {
                notify(&m, cx);
            }
            Ok(Output::Value(
                json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }),
            ))
        }
        UpdateAction::Blocked(reason) => Err(reason),
    }
}

/// `updates run <source>`: only that source, and only when this machine has it.
fn start_run_source(what: &str, cx: &mut App) -> Result<Output, String> {
    let kind = SourceKind::from_id(what)
        .ok_or_else(|| tf("Unknown source `{source}`", &[("source", &what)]))?;
    if kind == SourceKind::Cargo {
        return start_apply("cargo", cx);
    }
    let s = settings(cx);
    if !updates::detect(s.opts).iter().any(|d| d.kind == kind) {
        return Err(tf(
            "{source} is not available here",
            &[("source", &kind.label())],
        ));
    }
    let helper = updates::aur_helper_preferring(s.aur_helper).filter(|_| s.opts.aur);
    match source_action(
        kind,
        "",
        Some(sysupdate::current_system()),
        true,
        helper,
    ) {
        UpdateAction::Job(request) => {
            system::start(request.clone(), cx)?;
            system::clear_follow_up_cargo();
            if let Some(m) = alive() {
                notify(&m, cx);
            }
            Ok(Output::Value(
                json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }),
            ))
        }
        UpdateAction::Blocked(reason) => Err(reason),
        UpdateAction::JobThenCargo { .. } => {
            Err(t("Mandara can't update every pending source here").into())
        }
    }
}

/// No cached check. A managed system still updates every system source;
/// an image or NixOS host still updates Flatpak and Cargo.
fn start_run_all_uncached(cx: &mut App) -> Result<Output, String> {
    let s = settings(cx);
    let flatpak = s.opts.flatpak && updates::find_program("flatpak").is_some();
    let aur = updates::aur_helper_preferring(s.aur_helper).filter(|_| s.opts.aur);
    let system = sysupdate::current_system();
    if apply_request("all", system, flatpak, aur).is_ok() {
        return start_apply_with_cargo("all", cx);
    }
    if flatpak && s.opts.cargo {
        system::reserve()?;
        if let Some(m) = alive() {
            notify(&m, cx);
        }
        let (tx, rx) = async_channel::bounded(1);
        cx.spawn(async move |cx| {
            let packages = match cx
                .background_executor()
                .spawn(async { cargo_follow_up() })
                .await
            {
                Ok(found) => found,
                Err(e) => {
                    system::cancel_reservation();
                    let _ = tx.send_blocking(Err(e));
                    return;
                }
            };
            let reply = cx.update(|cx| {
                system::start_reserved(Request::Flatpak, cx)?;
                queue_cargo_follow_up(packages);
                if let Some(m) = alive() {
                    notify(&m, cx);
                }
                Ok(json!({ "started": Request::Flatpak, "log": mandara_services::sysupdate::job::log_path() }).to_string())
            });
            if reply.is_err() {
                system::clear_follow_up_cargo();
            }
            system::cancel_reservation();
            let _ = tx.send_blocking(reply);
        })
        .detach();
        return Ok(Output::Pending(rx));
    }
    if flatpak {
        return start_apply("flatpak", cx);
    }
    if s.opts.cargo {
        return start_apply("cargo", cx);
    }
    Err(system
        .explanation()
        .unwrap_or_else(|| t("Mandara can't update every pending source here").into()))
}

/// Starts an in-UI update. `updates apply all` is system sources only.
fn start_apply(what: &str, cx: &mut App) -> Result<Output, String> {
    start_apply_inner(what, false, cx)
}

/// `updates run` with no cached check still updates Cargo after the system job.
fn start_apply_with_cargo(what: &str, cx: &mut App) -> Result<Output, String> {
    start_apply_inner(what, true, cx)
}

fn start_apply_inner(what: &str, follow_cargo: bool, cx: &mut App) -> Result<Output, String> {
    if what == "cargo" {
        system::reserve()?;
        if let Some(m) = alive() {
            notify(&m, cx);
        }
        let (tx, rx) = async_channel::bounded(1);
        cx.spawn(async move |cx| {
            let reply = match cx.background_executor().spawn(async { updates::cargo_outdated() }).await {
                Ok(packages) => {
                    let packages: Vec<CargoTarget> = packages.iter().map(CargoTarget::from_package).collect();
                    cx.update(|cx| {
                        let request = Request::Cargo { packages };
                        system::start_reserved(request.clone(), cx)?;
                        if let Some(m) = alive() {
                            notify(&m, cx);
                        }
                        Ok(json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }).to_string())
                    })
                }
                Err(e) => Err(e),
            };
            let failed = reply.is_err();
            system::cancel_reservation();
            if failed {
                cx.update(|cx| {
                    if let Some(m) = alive() {
                        notify(&m, cx);
                    }
                });
            }
            let _ = tx.send_blocking(reply);
        })
        .detach();
        return Ok(Output::Pending(rx));
    }
    let s = settings(cx);
    let flatpak = s.opts.flatpak && updates::find_program("flatpak").is_some();
    let aur = updates::aur_helper_preferring(s.aur_helper).filter(|_| s.opts.aur);
    let request = apply_request(what, sysupdate::current_system(), flatpak, aur)?;
    if follow_cargo && what == "all" && s.opts.cargo {
        if let Some(packages) = cached_cargo_packages() {
            system::start(request.clone(), cx)?;
            queue_cargo_follow_up(packages);
            if let Some(m) = alive() {
                notify(&m, cx);
            }
            return Ok(Output::Value(
                json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }),
            ));
        }
        // No check yet: look the crates up before the system job, so an
        // Update all with an empty cache still updates Cargo afterwards.
        system::reserve()?;
        if let Some(m) = alive() {
            notify(&m, cx);
        }
        let (tx, rx) = async_channel::bounded(1);
        cx.spawn(async move |cx| {
            let packages = match cx
                .background_executor()
                .spawn(async { cargo_follow_up() })
                .await
            {
                Ok(found) => found,
                Err(e) => {
                    tracing::warn!("updates: cargo lookup: {e}");
                    system::cancel_reservation();
                    let _ = tx.send_blocking(Err(e));
                    return;
                }
            };
            let reply = cx.update(|cx| {
                system::start_reserved(request.clone(), cx)?;
                queue_cargo_follow_up(packages);
                if let Some(m) = alive() {
                    notify(&m, cx);
                }
                Ok(json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }).to_string())
            });
            let failed = reply.is_err();
            system::cancel_reservation();
            if failed {
                system::clear_follow_up_cargo();
                cx.update(|cx| {
                    if let Some(m) = alive() {
                        notify(&m, cx);
                    }
                });
            }
            let _ = tx.send_blocking(reply);
        })
        .detach();
        return Ok(Output::Pending(rx));
    }
    system::start(request.clone(), cx)?;
    system::clear_follow_up_cargo();
    if let Some(m) = alive() {
        notify(&m, cx);
    }
    Ok(Output::Value(
        json!({ "started": request, "log": mandara_services::sysupdate::job::log_path() }),
    ))
}

/// Cargo crates from the last check, when that check included Cargo.
fn cached_cargo_packages() -> Option<Vec<CargoTarget>> {
    alive()
        .and_then(|m| m.borrow().result.clone())
        .or_else(|| load_cache().map(Rc::new))
        .and_then(|r| {
            r.sources
                .iter()
                .find(|src| src.kind == SourceKind::Cargo)
                .map(|src| src.packages.iter().map(CargoTarget::from_package).collect())
        })
}

/// Outdated Cargo crates for Update all. No install list means no Cargo
/// work, so a missing `~/.cargo/.crates2.json` does not stop the system
/// or Flatpak job. A list that exists but cannot be checked is still an error.
fn cargo_follow_up() -> Result<Vec<CargoTarget>, String> {
    updates::cargo_outdated_for_all()
        .map(|found| found.iter().map(CargoTarget::from_package).collect())
}

fn queue_cargo_follow_up(packages: Vec<CargoTarget>) {
    if packages.is_empty() {
        system::clear_follow_up_cargo();
    } else {
        system::set_follow_up_cargo(packages);
    }
}

/// What `updates apply <what>` starts on `system` (`aur`: the AUR helper,
/// on Arch). Systems Mandara doesn't update are explained here, before the
/// helper is prepared or a password is asked for.
fn apply_request(
    what: &str,
    system: System,
    flatpak: bool,
    aur: Option<AurHelper>,
) -> Result<Request, String> {
    use mandara_services::sysupdate::plan::BackendId;
    let arch = system == System::Managed(BackendId::Pacman);
    match (what, system) {
        ("flatpak", _) => Ok(Request::Flatpak),
        ("aur", _) => match aur.filter(|_| arch) {
            Some(helper) => Ok(Request::Aur {
                helper,
                flatpak: false,
            }),
            None if arch => Err(t(
                "No AUR helper is installed (paru, yay, pikaur, Aura, trizen or Shelly)",
            )
            .into()),
            None => Err(t("AUR packages are for Arch Linux").into()),
        },
        ("system" | "all", System::NixOs) => Err(t("On NixOS, use `updates nixos update`").into()),
        ("all", System::Managed(_)) if arch && aur.is_some() => Ok(Request::SystemAur {
            flatpak,
            helper: aur.unwrap_or(AurHelper::Paru),
        }),
        (_, System::Managed(_)) => Ok(Request::System {
            flatpak: flatpak && what != "system",
        }),
        (_, other) => Err(other.explanation().unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_counts_fill_rows_evenly() {
        assert_eq!(tile_counts(0), Vec::<usize>::new());
        assert_eq!(tile_counts(1), vec![1]);
        assert_eq!(tile_counts(3), vec![3]);
        assert_eq!(tile_counts(4), vec![4]);
        assert_eq!(tile_counts(5), vec![3, 2]);
        assert_eq!(tile_counts(6), vec![3, 3]);
        assert_eq!(tile_counts(7), vec![4, 3]);
        assert_eq!(tile_counts(8), vec![4, 4]);
        for n in 1..=20 {
            let rows = tile_counts(n);
            assert_eq!(rows.iter().sum::<usize>(), n);
            assert!(rows.iter().all(|&c| c > 0 && c <= TILE_MAX_COLS));
            assert!(rows.iter().max().unwrap() - rows.iter().min().unwrap() <= 1);
        }
    }

    #[test]
    fn tile_widths_share_the_panel_evenly() {
        assert_eq!(tile_width(1), PANEL_W - PAD * 2.0);
        assert_eq!(tile_width(2), (PANEL_W - PAD * 2.0 - TILE_GAP) / 2.0);
        assert_eq!(tile_width(4), (PANEL_W - PAD * 2.0 - 3.0 * TILE_GAP) / 4.0);
    }

    #[test]
    fn update_all_runs_in_mandara_only_when_the_job_covers_every_source() {
        use SourceKind::*;
        use mandara_services::sysupdate::ImageTool;
        let pacman = Some(System::Managed(
            mandara_services::sysupdate::plan::BackendId::Pacman,
        ));
        let paru = Some(AurHelper::Paru);
        assert_eq!(
            all_action(&[Pacman, Flatpak], &[], paru, pacman, true),
            UpdateAction::Job(Request::System { flatpak: true })
        );
        // pacman as root, then the AUR helper as you, then Flatpak: one job.
        assert_eq!(
            all_action(&[Pacman, Aur, Flatpak], &[], paru, pacman, true),
            UpdateAction::Job(Request::SystemAur {
                flatpak: true,
                helper: AurHelper::Paru
            })
        );
        assert_eq!(
            all_action(&[Pacman, Aur], &[], Some(AurHelper::Shelly), pacman, true),
            UpdateAction::Job(Request::SystemAur {
                flatpak: false,
                helper: AurHelper::Shelly
            })
        );
        // Only the AUR pending: no root step, one password.
        assert_eq!(
            all_action(&[Aur], &[], paru, pacman, true),
            UpdateAction::Job(Request::Aur {
                helper: AurHelper::Paru,
                flatpak: false
            })
        );
        assert_eq!(
            all_action(&[Aur, Flatpak], &[], Some(AurHelper::Yay), pacman, true),
            UpdateAction::Job(Request::Aur {
                helper: AurHelper::Yay,
                flatpak: true
            })
        );
        // Without an installed helper, Update all stays in the panel.
        let both = [Pacman, Aur];
        assert!(matches!(
            all_action(&both, &[], None, pacman, true),
            UpdateAction::Blocked(_)
        ));
        // An image-based system's own update isn't a Flatpak-only job, and
        // still never opens a terminal.
        let ostree = Some(System::ImageBased(ImageTool::RpmOstree));
        let pending = [Dnf, Flatpak];
        assert!(matches!(
            all_action(&pending, &[], None, ostree, true),
            UpdateAction::Blocked(_)
        ));
        assert_eq!(
            all_action(&[Flatpak], &[], None, ostree, true),
            UpdateAction::Job(Request::Flatpak)
        );
        // Only Flatpak pending on a managed system: no full upgrade.
        assert_eq!(
            all_action(&[Flatpak], &[], None, pacman, true),
            UpdateAction::Job(Request::Flatpak)
        );
        // Update all never opens a terminal, even if the old setting asked.
        assert_eq!(
            all_action(&[Pacman], &[], None, pacman, false),
            UpdateAction::Job(Request::System { flatpak: false })
        );
        assert_eq!(
            all_action(&both, &[], paru, pacman, false),
            UpdateAction::Job(Request::SystemAur {
                flatpak: false,
                helper: AurHelper::Paru
            })
        );
    }

    #[test]
    fn cargo_runs_as_its_own_job() {
        use SourceKind::*;
        let pacman = Some(System::Managed(
            mandara_services::sysupdate::plan::BackendId::Pacman,
        ));
        let packages = [
            CargoTarget {
                name: "bacon".into(),
                options: Default::default(),
            },
            CargoTarget {
                name: "cargo-edit".into(),
                options: Default::default(),
            },
        ];
        // Cargo alone: its own rootless job updates exactly those crates.
        assert_eq!(
            all_action(&[Cargo], &packages, None, pacman, true),
            UpdateAction::Job(Request::Cargo {
                packages: packages.to_vec()
            })
        );
        // Update all never opens a terminal for Cargo either.
        assert_eq!(
            all_action(&[Cargo], &packages, None, pacman, false),
            UpdateAction::Job(Request::Cargo {
                packages: packages.to_vec()
            })
        );
        // Mixed with a package manager: the system job, then Cargo, in the panel.
        let mixed = [Pacman, Cargo];
        assert_eq!(
            all_action(&mixed, &packages, None, pacman, true),
            UpdateAction::JobThenCargo {
                request: Request::System { flatpak: false },
                packages: packages.to_vec(),
            }
        );
        assert!(!job_covers(
            Cargo,
            Some(System::ImageBased(
                mandara_services::sysupdate::ImageTool::RpmOstree
            )),
            None
        ));
        // `updates apply all` stays on system sources. `updates run` with a
        // Cargo-only check uses the same rootless job as the panel.
        assert!(matches!(
            apply_request("all", System::Managed(mandara_services::sysupdate::plan::BackendId::Pacman), false, None),
            Ok(Request::System { .. } | Request::SystemAur { .. })
        ));
    }

    #[test]
    fn the_aur_button_updates_only_the_aur() {
        let pacman = Some(System::Managed(
            mandara_services::sysupdate::plan::BackendId::Pacman,
        ));
        assert_eq!(
            source_action(
                SourceKind::Aur,
                "paru -Sua",
                pacman,
                true,
                Some(AurHelper::Paru)
            ),
            UpdateAction::Job(Request::Aur {
                helper: AurHelper::Paru,
                flatpak: false
            })
        );
        assert_eq!(
            source_action(
                SourceKind::Pacman,
                "paru",
                pacman,
                true,
                Some(AurHelper::Paru)
            ),
            UpdateAction::Job(Request::System { flatpak: false }),
            "pacman's button runs no AUR step"
        );
        assert_eq!(
            source_action(
                SourceKind::Aur,
                "paru -Sua",
                pacman,
                false,
                Some(AurHelper::Shelly)
            ),
            UpdateAction::Job(Request::Aur {
                helper: AurHelper::Shelly,
                flatpak: false
            }),
            "the AUR button stays in Mandara"
        );
        assert!(matches!(
            source_action(SourceKind::Aur, "paru -Sua", pacman, true, None),
            UpdateAction::Blocked(_)
        ));
        assert!(job_covers(SourceKind::Aur, pacman, Some(AurHelper::Yay)));
        assert!(!job_covers(SourceKind::Aur, pacman, None));
        assert!(
            !job_covers(
                SourceKind::Aur,
                Some(System::Managed(
                    mandara_services::sysupdate::plan::BackendId::Apt
                )),
                Some(AurHelper::Paru)
            ),
            "the AUR only on Arch"
        );
    }

    #[test]
    fn only_the_systems_own_package_manager_runs_in_mandara() {
        use mandara_services::sysupdate::plan::BackendId;
        let debian = Some(System::Managed(BackendId::Apt));
        assert_eq!(
            source_action(SourceKind::Apt, "sudo apt upgrade", debian, true, None),
            UpdateAction::Job(Request::System { flatpak: false })
        );
        assert_eq!(
            source_action(SourceKind::Dnf, "sudo dnf upgrade", debian, true, None),
            UpdateAction::Blocked(blocked_reason(
                SourceKind::Dnf,
                debian,
                None,
                "sudo dnf upgrade"
            )),
            "dnf on Debian isn't the system's manager"
        );
        assert_eq!(
            source_action(SourceKind::Flatpak, "flatpak update", debian, true, None),
            UpdateAction::Job(Request::Flatpak)
        );
        let pending = [SourceKind::Apt, SourceKind::Dnf];
        assert_eq!(
            all_action(&pending, &[], None, debian, true),
            UpdateAction::Blocked(
                debian
                    .and_then(System::explanation)
                    .unwrap_or_else(|| t("Mandara can't update every pending source here").into())
            )
        );
        let suse = Some(System::Managed(BackendId::ZypperDup));
        assert_eq!(
            source_action(SourceKind::Zypper, "sudo zypper dup", suse, true, None),
            UpdateAction::Job(Request::System { flatpak: false })
        );
    }

    #[test]
    fn apply_asks_for_no_password_on_systems_mandara_doesnt_update() {
        use mandara_services::sysupdate::ImageTool;
        let pacman = System::Managed(mandara_services::sysupdate::plan::BackendId::Pacman);
        assert_eq!(
            apply_request("system", pacman, true, None),
            Ok(Request::System { flatpak: false })
        );
        assert_eq!(
            apply_request("all", pacman, true, None),
            Ok(Request::System { flatpak: true })
        );
        assert_eq!(
            apply_request("all", pacman, false, None),
            Ok(Request::System { flatpak: false })
        );
        assert_eq!(
            apply_request("all", pacman, true, Some(AurHelper::Yay)),
            Ok(Request::SystemAur {
                flatpak: true,
                helper: AurHelper::Yay
            })
        );
        assert_eq!(
            apply_request("system", pacman, true, Some(AurHelper::Yay)),
            Ok(Request::System { flatpak: false }),
            "system means the repositories only"
        );
        assert_eq!(
            apply_request("aur", pacman, true, Some(AurHelper::Paru)),
            Ok(Request::Aur {
                helper: AurHelper::Paru,
                flatpak: false
            })
        );
        assert!(
            apply_request("aur", pacman, true, None).is_err(),
            "no helper installed"
        );
        for other in [
            System::ImageBased(ImageTool::RpmOstree),
            System::Unsupported,
        ] {
            for what in ["system", "all"] {
                assert_eq!(
                    apply_request(what, other, true, None),
                    Err(other.explanation().unwrap()),
                    "{what} on {other:?}"
                );
            }
            assert_eq!(
                apply_request("flatpak", other, true, None),
                Ok(Request::Flatpak),
                "Flatpak needs no root"
            );
            assert!(
                apply_request("aur", other, true, Some(AurHelper::Paru)).is_err(),
                "the AUR is Arch's"
            );
        }
        assert!(apply_request("system", System::NixOs, true, None).is_err());
    }

    fn report(kind: SourceKind, names: &[&str]) -> SourceReport {
        SourceReport {
            kind,
            packages: names
                .iter()
                .map(|n| Package {
                    name: (*n).into(),
                    old: "1.0".into(),
                    new: "1.1".into(),
                    repo: Some("extra".into()),
                    cargo: None,
                })
                .collect(),
            error: None,
            hint: None,
            command: String::new(),
        }
    }

    #[test]
    fn filters_by_name_and_repo() {
        let r = report(SourceKind::Pacman, &["linux", "Linux-firmware", "mesa"]);
        assert_eq!(matching(&r, "LINUX").len(), 2);
        assert_eq!(matching(&r, "").len(), 3);
        assert_eq!(matching(&r, "extra").len(), 3);
        assert!(matching(&r, "zzz").is_empty());
    }

    #[test]
    fn first_group_with_packages_opens() {
        let result = CheckResult {
            sources: vec![
                report(SourceKind::Pacman, &[]),
                report(SourceKind::Flatpak, &["org.gnome.Platform"]),
            ],
            checked_at: 0,
        };
        assert_eq!(first_open(Some(&result)), Some(SourceKind::Flatpak));
        assert_eq!(first_open(None), None);
    }

    #[test]
    fn checked_label_buckets() {
        let now = now_secs();
        assert_eq!(checked_label(now), t("Checked just now"));
        assert!(checked_label(now - 5 * 60).contains('5'));
        assert!(checked_label(now - 2 * SECS_PER_HOUR).contains('2'));
    }

    #[test]
    fn an_unreadable_cache_is_not_asked_for_on_every_frame() {
        let cached = || CheckResult { sources: vec![report(SourceKind::Aur, &["paru"])], checked_at: 42 };
        let mut m = Model { checked_at: Some(42), open_panels: 1, reloading: true, ..Model::default() };
        m.reloaded(None);
        assert_eq!((m.reloading, m.checked_at), (false, None), "shown as not checked yet");
        m.checked_at = Some(42);
        m.reloaded(Some(cached()));
        assert_eq!(m.result.as_ref().map(|r| r.total()), Some(1));
        // The panel closed meanwhile: nothing is kept.
        let mut closed = Model { checked_at: Some(42), ..Model::default() };
        closed.reloaded(Some(cached()));
        assert!(closed.result.is_none());
        assert_eq!(closed.checked_at, Some(42));
    }

    #[test]
    fn cache_round_trips() {
        let r = CheckResult {
            sources: vec![report(SourceKind::Aur, &["paru"])],
            checked_at: 42,
        };
        let bytes = serde_json::to_vec(&r).unwrap();
        let back: CheckResult = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.total(), 1);
    }
}
