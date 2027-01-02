//! The app dock (built-in `dock` plugin, opt-in), modelled on the macOS
//! Dock: pinned, running and recent apps, minimized windows, stacks and
//! the Trash on a chromatic-glass strip at the bottom, left or right edge
//! of each chosen display, as its own `mandara-dock` layer surface.
//!
//! * Icons magnify under the pointer (a Gaussian falloff driven through a
//!   spring per icon), running apps carry dots, and badges show unread
//!   notifications, progress or the window count.
//! * Click focuses the app (cycling its windows, or minimizing when it is
//!   already focused with one window) or launches it — the icon bounces,
//!   pulses or ripples until a window maps; urgent apps bounce, pulse or
//!   wiggle for attention. Indicators, minimizing, icons coming, going and
//!   reordering, and showing / hiding animate too (`[dock.motion]`, every
//!   style drawn from per-slot springs or elapsed time, off with reduced
//!   motion and exactly at rest afterwards). Middle-click
//!   opens a new instance; right-click opens the macOS-style menu
//!   ([`menu`]): windows, actions, Options ▸ Keep in Dock / Open at Login /
//!   Show in Files, Show All Windows, Hide, Quit.
//! * Drag icons to reorder, drag a running app into the pinned apps to keep
//!   it, drag an icon away from the dock to remove it (poof). Drop files on
//!   an app to open them with it, on the Trash to trash them; installable
//!   apps dropped on the dock go to the app installer ([`install`]).
//! * Auto-hide: never, always (reveal at the edge) or smart (only while a
//!   window overlaps the dock or one is fullscreen on its output). Hidden,
//!   the input region shrinks to a thin strip along the screen edge so
//!   clicks fall through (the Caelestia input-masking law). While one of
//!   its popovers is open (a stack, the Applications grid, a menu, the app
//!   picker) the dock stays out under it ([`model::Reveal`]).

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

pub mod applications;
pub mod atlas;
pub mod install;
pub mod menu;
pub mod model;
pub mod picker;
pub mod previews;
pub mod sheet;
pub mod stacks;
mod tonal;
mod smart_watch;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, DispatchPhase, DragMoveEvent, Entity, ExternalPaths, FontWeight, Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div, point, prelude::FluentBuilder as _, px, size,
};
use mandara_config::dock::{AttentionFeedback, HoverMotion, IndicatorMotion, ItemMotion, LaunchFeedback, MinimizeFeedback, SeparatorStyle, TooltipStyle};
use mandara_config::BarPosition;
use mandara_config::workflow::{DockAlignment, DockAutoHide, DockConfig, DockIndicator, DockPosition};
use mandara_core::{BlurRegistry, FrameClock, SpringConfig, SpringValue, SurfaceRole, ToGpui};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginInstance, PluginManifest, PluginRegistry};
use mandara_theme::{Color, MandaraPalette};
use serde_json::json;

use crate::glass::ReadOn as _;
use crate::apps::App as DesktopApp;
use crate::fonts::{fonts, tabular_nums};
use crate::icons::icon;
use crate::kit::text;
use crate::plugins::panel_fx::{EXPIRY_MARGIN, glow, readable, redraw_in, rim};
use crate::state::{config, shell, update_config};
use crate::windows::Windows;

pub use model::{Item, Kind, drop_index, magnification, reorder};

pub const ID: &str = "dock";

/// Fallback scale spring when `spring_feel` is not yet applied (tests).
const SCALE_SPRING: SpringConfig = SpringConfig::new(440.0, 30.0, 1.0);
/// `[dock.motion]` springs: an icon popping in (ζ ≈ 0.63), a critically
/// damped glide (Fade, and neighbours making room), indicator marks
/// (critically damped, so a fourth dot never flickers in) and the slide of
/// a reordered icon.
const ARRIVE_SPRING: SpringConfig = SpringConfig::new(420.0, 26.0, 1.0);
const GLIDE_SPRING: SpringConfig = SpringConfig::new(300.0, 34.64, 1.0);
const MARKS_SPRING: SpringConfig = SpringConfig::new(400.0, 40.0, 1.0);
/// Visible resolutions of those springs: settle when `|x−target| < 0.01`
/// and `|v| < 0.002` (`REST_VELOCITY_FACTOR` = 10 → epsilon 0.0002 for v,
/// but 0.01 for position is the UX floor — use 0.01 and accept |v|<0.1).
const PRESENCE_EPSILON: f32 = 0.01;
const MARKS_EPSILON: f32 = 0.01;
const SHIFT_EPSILON: f32 = 0.25;
const SCALE_EPSILON: f32 = 0.01;
/// Most simultaneous dock slots (pins + running + recent + stacks + chrome).
const MAX_DOCK_ITEMS: usize = 48;
/// `dt` ceiling for dock springs (FrameClock already caps at 1/40).
const DOCK_MAX_DT: f32 = 1.0 / 30.0;
/// A dock's own first slots (and any within this long of it opening) show
/// at once; icons arriving later grow in.
const SETTLE: Duration = Duration::from_millis(1500);
/// Icons shrinking out after they left: most at once, and the longest one
/// lingers (the spring normally lands well before).
const MAX_LEAVING: usize = 8;
const LEAVE_MAX: Duration = Duration::from_millis(900);
/// Longest wait for the next attention burst (a guard on the clock).
const ATTENTION_WAKE_MAX_S: f32 = 10.0;
/// The dock has moved over once it is this close, px.
const STEP_REST_PX: f32 = 0.5;
const HIDE_STIFFNESS: f32 = 380.0;
const HIDE_DAMPING: f32 = 28.0;
/// Pointer travel (logical px) before a press on an icon drags it.
const DRAG_THRESHOLD: f32 = 6.0;
/// An icon dragged this far past the dock's inner edge is removed on release.
const REMOVE_LIFT_PX: f32 = 40.0;
/// Room above magnified icons for the name tooltip and bounces, logical px.
const TOOLTIP_SPACE: f32 = 34.0;
const TOOLTIP_H: f32 = 24.0;
/// Tooltip width estimate (average glyph advance + padding), minimum width
/// and gap to the icon.
const TOOLTIP_CHAR_PX: f32 = 7.2;
const TOOLTIP_PAD_PX: f32 = 24.0;
const TOOLTIP_MIN_W: f32 = 48.0;
const TOOLTIP_MAX_W: f32 = 420.0;
const TOOLTIP_GAP: f32 = 6.0;
/// Thickness of the strip along the screen edge that reveals a hidden dock.
const REVEAL_STRIP_PX: f32 = 3.0;
/// Running indicator: dot size, bar size, offset from the dock's outer edge.
/// 3.5 px stays crisp at 1× / 1.25× / 1.5× after physical-pixel snapping.
const DOT_PX: f32 = 3.5;
const DOT_GAP_PX: f32 = 3.0;
const BAR_W_PX: f32 = 10.0;
const BAR_W_FOCUSED_PX: f32 = 18.0;
const INDICATOR_INSET_FRAC: f32 = 0.32;
/// Most indicator dots per app.
const MAX_DOTS: usize = 3;
/// The Glow indicator: a short line of light (width, focused width,
/// thickness). No soft shadow halo — freestanding icons stay clean.
const GLOW_W_PX: f32 = 12.0;
const GLOW_W_FOCUSED_PX: f32 = 20.0;
const GLOW_H_PX: f32 = 3.0;
/// Idle / focused mark opacity so dots stay readable on light and dark
/// wallpapers without a blurred halo.
const INDICATOR_FOCUSED_ALPHA: f32 = 0.92;
const INDICATOR_RUNNING_ALPHA: f32 = 0.92;
/// The Highlight hover's plate: its margin round the icon (a share of the
/// dock's padding, within bounds, logical px) and its alpha `(dark, light)`.
const HIGHLIGHT_PAD_FRAC: f32 = 0.5;
const HIGHLIGHT_PAD_PX: (f32, f32) = (2.0, 6.0);
const HIGHLIGHT_ALPHA: (f32, f32) = (0.12, 0.09);
/// The hover spring (lift and highlight): quick, barely overshooting.
const HOVER_SPRING: SpringConfig = SpringConfig::new(440.0, 30.0, 1.0);
const HOVER_EPSILON: f32 = 0.01;
/// Badges: size, overlap with the icon's corner, padding, text.
const BADGE_PX: f32 = 18.0;
const BADGE_INSET_FRAC: f32 = 0.72;
const BADGE_PAD_PX: f32 = 5.0;
const BADGE_TEXT_PX: f32 = 10.0;
/// Progress bar on an icon: height, inset from the icon's sides and bottom.
const PROGRESS_H: f32 = 5.0;
const PROGRESS_INSET_FRAC: f32 = 0.14;
const PROGRESS_TRACK_ALPHA: f32 = 0.35;
/// Install placeholder: ring stroke, icon dim.
const RING_STROKE: f32 = 3.5;
const INSTALL_ICON_FRAC: f32 = 0.6;
const INSTALL_DIM: f32 = 0.55;
/// Failed install shake: amplitude (px), frequency (Hz) and duration.
const SHAKE_PX: f32 = 6.0;
const SHAKE_HZ: f32 = 9.0;
const SHAKE_S: f32 = 0.55;
/// Smallest icon size honoured, logical px.
const MIN_ICON_PX: f32 = 16.0;
/// The hide spring may overshoot this far; hidden docks slide this much
/// past their own thickness.
const HIDE_OVERSHOOT: f32 = 1.2;
const HIDE_EXTRA_PX: f32 = 2.0;
/// Alphas: separator, idle indicator.
const SEPARATOR_ALPHA: f32 = 0.18;
const INDICATOR_ALPHA: f32 = 0.55;
/// Drop highlight on an icon and the "Drop to install" glow `(alpha, blur)`.
const DROP_ALPHA: f32 = 0.22;
const INSTALL_GLOW: (f32, f32) = (0.55, 18.0);
/// Separator: length as a fraction of the icon, thickness.
const SEPARATOR_FRAC: f32 = 0.6;
const SEPARATOR_PX: f32 = 1.0;
/// Glyph size inside launcher / Applications / trash tiles (freestanding,
/// so the glyph fills most of the slot).
const GLYPH_FRAC: f32 = 0.86;
/// The media chip along a bottom dock, in icon slots (art, two text lines,
/// the play button).
const MEDIA_CHIP_SLOTS: f32 = 4.6;
/// Media chip: inner gap, title / artist text sizes, play button share of
/// the chip's height and its glyph share.
const MEDIA_GAP_PX: f32 = 8.0;
fn media_title_px() -> f32 {
    text::body_s()
}
fn media_artist_px() -> f32 {
    text::label()
}
const MEDIA_PLAY_FRAC: f32 = 0.62;
const MEDIA_PLAY_GLYPH: f32 = 0.5;
pub(crate) const TILE_RADIUS_FRAC: f32 = 0.3;
/// Stack tiles: the newest file's size over the folder, folder alpha.
pub(crate) const STACK_TOP_FRAC: f32 = 0.62;
pub(crate) const STACK_FOLDER_ALPHA: f32 = 0.55;
/// Minimized-window tile: corner glyph size.
const MINIMIZED_GLYPH_FRAC: f32 = 0.34;
/// Dragged icon opacity, and while it is about to be removed.
const DRAG_ALPHA: f32 = 0.9;
const REMOVE_ALPHA: f32 = 0.5;
/// The "poof" of a removed icon: duration, puffs, spread and size.
const POOF_S: f32 = 0.42;
const POOF_PUFFS: usize = 6;
const POOF_SPREAD_PX: f32 = 26.0;
const POOF_PUFF_PX: f32 = 16.0;
/// A smart-hiding dock re-checks window geometry this often (windows move
/// without events).
const SMART_POLL: Duration = Duration::from_millis(400);
/// Only these hub sources affect the dock's slots, badges or visibility.
const HUB_SOURCES: crate::hub::Domains = crate::hub::Domains::MEDIA
    .union(crate::hub::Domains::NOTIFICATIONS)
    .union(crate::hub::Domains::CLIENTS)
    .union(crate::hub::Domains::NAVIGATION)
    .union(crate::hub::Domains::FOCUS);
/// A launch bounce stops after this long without a window.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(12);
/// A just-opened dock (switched on, moved) is out this long whatever the
/// hiding mode, so turning it on always shows it.
const SHOW_ON_OPEN: Duration = Duration::from_secs(3);
/// How long `dock show` keeps a hidden dock out.
const SHOW_FOR: Duration = Duration::from_secs(3);
/// Apps remembered as recently closed.
const CLOSED_CAP: usize = 24;
/// Launcher usage rows read for recent apps.
const USAGE_ROWS: usize = 24;

// ── Shared state ─────────────────────────────────────────────────────────

/// State every dock shares (one per shell, not per display).
#[derive(Default)]
struct Shared {
    /// Unpinned while running: keep the icon until it quits.
    linger: Vec<String>,
    /// The order you dragged unpinned running apps into, by item key.
    /// Session-only; an app leaves it when it quits.
    running_order: Vec<String>,
    /// Apps that quit this session, oldest first.
    closed: Vec<String>,
    /// Running desktop ids / app ids last time (to notice quits).
    running: Vec<String>,
    /// Recent apps, newest first (closed apps, then launcher usage).
    recent: Vec<String>,
    /// Launch bounces by item key.
    launching: HashMap<String, Instant>,
    /// Install landings (a single hop) by item key.
    landing: HashMap<String, Instant>,
    /// Install jobs already pinned, and when failures were first seen.
    pinned_jobs: Vec<u64>,
    failed_since: HashMap<u64, Instant>,
    installs: Vec<model::InstallSlot>,
    /// Bumped whenever any of the above changes.
    generation: u64,
}
impl Global for Shared {}

fn shared(cx: &mut App) -> &mut Shared {
    cx.default_global::<Shared>()
}

/// Open dock popovers by output ("" = any): the dock there stays out
/// while one is open.
#[derive(Default)]
struct Popovers(Vec<(String, AnyWindowHandle)>);
impl Global for Popovers {}

/// A popover opened over `monitor`'s dock.
pub(crate) fn popover_opened(monitor: &str, handle: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<Popovers>().0.push((monitor.to_string(), handle));
    notify_docks(cx);
}

/// A popover started closing (or went away): its dock may hide again.
pub(crate) fn popover_closed(handle: AnyWindowHandle, cx: &mut App) {
    let p = cx.default_global::<Popovers>();
    let before = p.0.len();
    p.0.retain(|(_, h)| h.window_id() != handle.window_id());
    if p.0.len() != before {
        notify_docks(cx);
    }
}

/// Whether a popover pins `monitor`'s dock out (popovers that vanished
/// without closing, e.g. with their output, don't count).
fn pinned_on(monitor: &str, cx: &mut App) -> bool {
    if cx.try_global::<Popovers>().is_none_or(|p| p.0.is_empty()) {
        return false;
    }
    let live = cx.windows();
    let p = cx.global_mut::<Popovers>();
    p.0.retain(|(_, h)| live.iter().any(|w| w.window_id() == h.window_id()));
    p.0.iter().any(|(m, _)| m == monitor || m.is_empty())
}

fn notify_docks(cx: &mut App) {
    each_dock(cx, |_, cx| cx.notify());
}

/// Gap between a popover and its dock icon, logical px.
const POPOVER_GAP: f32 = 12.0;

pub(crate) fn sheet_gap() -> f32 {
    POPOVER_GAP
}

/// Icon ids the docks show (a closing popover keeps their images cached).
pub(crate) fn dock_icon_ids(cx: &mut App) -> Vec<String> {
    let ids = std::cell::RefCell::new(Vec::new());
    each_dock(cx, |v, _| ids.borrow_mut().extend(v.list.iter().map(|i| i.icon_id.clone())));
    ids.into_inner()
}

/// Desktop ids installed from the dock this session.
pub(crate) fn landed_ids(cx: &App) -> Vec<String> {
    cx.try_global::<Shared>().map(|s| s.landing.keys().cloned().collect()).unwrap_or_default()
}

/// The monitor and output rectangle of dock item `key` (the first dock
/// showing it), for opening its popover from the command line.
fn item_anchor(key: &str, cx: &mut App) -> Option<(String, (f32, f32, f32, f32))> {
    let found = std::cell::RefCell::new(None);
    each_dock(cx, |v, cx| {
        if found.borrow().is_none()
            && let Some(r) = v.rect(key)
        {
            *found.borrow_mut() = Some((v.monitor.clone(), v.to_output(r, cx)));
        }
    });
    found.into_inner()
}

/// Keeps `key`'s icon while it runs although it was just unpinned.
pub(crate) fn linger(key: &str, cx: &mut App) {
    let s = shared(cx);
    if !s.linger.iter().any(|l| l == key) {
        s.linger.push(key.to_string());
        s.generation += 1;
    }
    refresh_all(cx);
}

/// Every dock rebuilds its slots on the next frame.
pub(crate) fn refresh_all(cx: &mut App) {
    each_dock(cx, |v, cx| {
        v.dirty = true;
        cx.notify();
    });
}

/// Launches `item` (or one of its desktop actions) and starts its bounce.
pub(crate) fn launch_item(item: &Item, action: Option<&crate::apps::DesktopAction>, cx: &mut App) {
    let snapshot = config(cx).read(cx).snapshot();
    let Some(app) = &item.desktop else {
        tracing::warn!("dock: no desktop entry for {}", item.key);
        return;
    };
    if let Err(err) = crate::apps::launch_with(app, action, &snapshot.launch_options()) {
        tracing::warn!("dock: {err}");
        return;
    }
    crate::launcher_ext::record_use(&format!("app:{}", app.id), &snapshot);
    let playing = crate::hub::hub(cx).read(cx).media.as_ref().is_some_and(|m| m.status == mandara_services::PlaybackStatus::Playing);
    if snapshot.dock.launch_feedback() != LaunchFeedback::None && bounce_allowed(snapshot.dock.bounce_only_music, playing) && item.windows.is_empty() {
        shared(cx).launching.insert(item.key.clone(), Instant::now());
        refresh_all(cx);
    }
}

/// Opens `files` with `item`'s app.
fn open_files_with(item: &Item, files: &[PathBuf], cx: &mut App) {
    let Some(app) = &item.desktop else { return };
    let action = crate::apps::DesktopAction { id: String::new(), name: app.name.clone(), exec: model::exec_with_files(&app.exec, files) };
    let options = config(cx).read(cx).get().launch_options();
    if let Err(err) = crate::apps::launch_with(app, Some(&action), &options) {
        tracing::warn!("dock: {err}");
    }
}

/// Opens the Trash in the file manager ([`crate::opener`]).
pub(crate) fn open_trash(cx: &mut App) {
    crate::opener::open_trash(cx);
}

/// Follows windows for recent apps, lingering icons and launch bounces
/// (once per shell, and only while the dock is on — see [`init`]).
fn track_windows(cx: &mut App) {
    let windows = crate::windows::init(cx);
    // Shared catalog: first paint stays empty, then a background scan fills
    // it. Never call `apps::discover()` on the UI thread here.
    let catalog = crate::apps::changes::init(cx);
    let apps = Rc::new(std::cell::RefCell::new(catalog.read(cx).apps.clone()));
    let update = Rc::new({
        let apps = apps.clone();
        move |cx: &mut App| {
            let list = crate::windows::init(cx).read(cx).list().to_vec();
            let catalog = apps.borrow();
            let now: Vec<String> = {
                let mut ids: Vec<String> = list
                    .iter()
                    .filter(|w| !crate::windows::is_shell(&w.app_id))
                    .map(|w| crate::windows::desktop_entry_for(&w.app_id, &catalog).map(|a| a.id.clone()).unwrap_or_else(|| w.app_id.clone()))
                    .collect();
                ids.sort();
                ids.dedup();
                ids
            };
            crate::launcher_ext::warm_usage(cx);
            let usage = crate::launcher_ext::usage_list(&config(cx).read(cx).snapshot(), USAGE_ROWS);
            let s = shared(cx);
            let before = std::mem::replace(&mut s.running, now.clone());
            // Remap the previous snapshot with the *current* catalog so a
            // raw app_id that only now resolves to a desktop id is not
            // treated as a quit when the background scan finishes.
            let before = model::align_running_ids(&before, &catalog);
            model::note_closed(&mut s.closed, &before, &now, CLOSED_CAP);
            // A quit recorded before the catalog arrived kept the raw app id;
            // resolve it now so recents use the same desktop identity.
            s.closed = model::remap_ids(&s.closed, &catalog);
            drop(catalog);
            s.recent = model::recent_ids(&s.closed, &usage);
            let running = |k: &str| list.iter().any(|w| crate::windows::same_app(k, &w.app_id)) || now.iter().any(|n| n.eq_ignore_ascii_case(k));
            s.linger.retain(|k| running(k));
            s.running_order.retain(|k| running(k));
            s.launching.retain(|k, t| !running(k) && t.elapsed() < LAUNCH_TIMEOUT);
            s.generation += 1;
            refresh_all(cx);
        }
    });
    update(cx);
    let on_windows = update.clone();
    let mut seen = windows.read(cx).arrangement();
    cx.observe(&windows, move |windows, cx| {
        let now = windows.read(cx).arrangement();
        if now != std::mem::replace(&mut seen, now) {
            on_windows(cx);
        }
    })
    .detach();
    let on_catalog = update.clone();
    cx.observe(&catalog, move |catalog, cx| {
        *apps.borrow_mut() = catalog.read(cx).apps.clone();
        on_catalog(cx);
    })
    .detach();
    cx.observe_global::<crate::launcher_ext::UsageRevision>(move |cx| update(cx)).detach();
}

/// Whether the dock should start its window/app tracker now.
fn should_start_tracking(enabled: bool, already: bool) -> bool {
    enabled && !already
}

/// Follows the installer's queue: placeholders, pins on success.
pub(crate) fn follow_installs(cx: &mut App) {
    let Some(bridge) = install::bridge(cx) else { return };
    let sync: install::Callback = Rc::new(|cx: &mut App| {
        let jobs = install::jobs(cx);
        let s = shared(cx);
        let done = install::finished(&jobs, &s.pinned_jobs);
        for (id, _) in &done {
            s.pinned_jobs.push(*id);
        }
        let now = Instant::now();
        for j in &jobs {
            if matches!(j.state, install::JobState::Failed(_)) {
                s.failed_since.entry(j.id).or_insert(now);
            }
        }
        let failed_since = s.failed_since.clone();
        s.installs = install::slots(&jobs).into_iter().filter(|j| j.failed.is_none() || failed_since.get(&j.id).is_none_or(|t| t.elapsed() < install::FAILED_FOR)).collect();
        for (_, desktop) in &done {
            s.landing.insert(desktop.clone(), now);
        }
        s.generation += 1;
        if !done.is_empty() {
            update_config(cx, move |c| {
                for (_, d) in &done {
                    c.dock.pin(d);
                }
            });
        }
        refresh_all(cx);
    });
    (bridge.observe)(cx, sync.clone());
    sync(cx);
}

// ── Geometry ─────────────────────────────────────────────────────────────

/// Cross-axis size of the surface: margin, dock, magnified overflow and
/// tooltip / bounce room.
fn surface_thickness(cfg: &DockConfig) -> f32 {
    let dock = cfg.icon_size + cfg.padding * 2.0;
    let grow = if cfg.magnification { cfg.icon_size * (cfg.magnify - 1.0).max(0.0) } else { 0.0 };
    let bounce = cfg.icon_size * model::HOP_FRAC;
    // The hover lift (at most `ranges::HOVER_LIFT`, well inside the tooltip
    // room) never resizes the surface: changing it reopens nothing.
    (cfg.margin + dock + grow.max(bounce) + TOOLTIP_SPACE).ceil()
}

/// How far a hovered icon rises (0 unless the Lift hover is on).
fn hover_lift(cfg: &DockConfig) -> f32 {
    if cfg.motion.hover == HoverMotion::Lift { cfg.hover_lift } else { 0.0 }
}

/// `r` on the device pixel grid of a surface at `scale`: origin and size
/// rounded separately, so a square icon stays square and every edge lands
/// crisp (whole logical pixels at scale 1).
fn snap(r: (f32, f32, f32, f32), scale: f32) -> (f32, f32, f32, f32) {
    let s = scale.max(f32::EPSILON);
    let g = |v: f32| (v * s).round() / s;
    // Never snap a visible hairline away.
    let len = |v: f32| if v > 0.0 { g(v).max(1.0 / s) } else { 0.0 };
    (g(r.0), g(r.1), len(r.2), len(r.3))
}

/// `origin` of a `size`-px box moved inside the surface, `room` px clear
/// of the surface's inner edge (the dragged icon and its poof live in the
/// dock's own surface).
fn clamp_into(pos: DockPosition, surface: (f32, f32), origin: (f32, f32), size: f32, room: f32) -> (f32, f32) {
    let (mut x, mut y) = origin;
    match pos {
        DockPosition::Bottom => y = y.clamp(room, (surface.1 - size).max(room)),
        DockPosition::Left => x = x.clamp(0.0, (surface.0 - size - room).max(0.0)),
        DockPosition::Right => x = x.clamp(room, (surface.0 - size).max(room)),
    }
    (x.clamp(0.0, (surface.0 - size).max(0.0)), y.clamp(0.0, (surface.1 - size).max(0.0)))
}

fn axis_centre(pos: DockPosition, r: (f32, f32, f32, f32)) -> f32 {
    match pos {
        DockPosition::Bottom => r.0 + r.2 / 2.0,
        _ => r.1 + r.3 / 2.0,
    }
}

// ── View ─────────────────────────────────────────────────────────────────

struct Drag {
    key: SharedString,
    start: (f32, f32),
    at: (f32, f32),
    active: bool,
    /// Far enough from the dock to be removed on release.
    remove: bool,
    /// Apps and stacks move; other slots only take the click.
    movable: bool,
    /// Where the dragged icon would rest along the dock (its drawn rect
    /// follows the pointer), set each frame.
    home: Option<f32>,
}

/// A removed icon's poof: when, where (surface coords).
struct Poof(Instant, (f32, f32));

/// One slot's animation state, kept by key while the slot shows or leaves
/// (pruned with the slots).
struct SlotMotion {
    /// Magnification under the pointer.
    scale: SpringValue<f32>,
    /// 0 (gone) → 1 (here): arriving and leaving (`[dock.motion] items`).
    presence: SpringValue<f32>,
    /// Running-indicator marks drawn (`[dock.motion] indicator`).
    marks: SpringValue<f32>,
    /// Offset along the dock after a reorder, px, springing back to 0.
    shift: SpringValue<f32>,
    /// 0 → 1 while the pointer rests on it (`[dock.motion] hover`).
    hover: SpringValue<f32>,
    /// Minimized windows last frame, and when the latest one minimized.
    minimized: u8,
    minimized_at: Option<Instant>,
}

impl SlotMotion {
    fn new(presence: f32, marks: f32, minimized: u8) -> Self {
        Self {
            scale: SpringValue::new(1.0, SCALE_SPRING).with_rest_epsilon(SCALE_EPSILON),
            presence: SpringValue::new(presence, ARRIVE_SPRING).with_rest_epsilon(PRESENCE_EPSILON),
            marks: SpringValue::new(marks, MARKS_SPRING).with_rest_epsilon(MARKS_EPSILON),
            shift: SpringValue::new(0.0, SCALE_SPRING).with_rest_epsilon(SHIFT_EPSILON),
            hover: SpringValue::new(0.0, HOVER_SPRING).with_rest_epsilon(HOVER_EPSILON),
            minimized,
            minimized_at: None,
        }
    }

    fn apply_feel(&mut self, feel: mandara_config::dock::DockSpringFeel) {
        let (mk, mc) = feel.magnify();
        let (gk, gc) = feel.gap();
        let magnify = SpringConfig::new(mk, mc, 1.0);
        let gap = SpringConfig::new(gk, gc, 1.0);
        if self.scale.config() != magnify {
            self.scale.set_config(magnify);
        }
        if self.hover.config() != magnify {
            self.hover.set_config(magnify);
        }
        if self.shift.config() != gap {
            self.shift.set_config(gap);
        }
        let instant = feel.instant();
        self.scale.set_instant(instant);
        self.hover.set_instant(instant);
    }
}

/// Spring configs from `dock.spring_feel` for hide / arrive.
fn feel_hide(feel: mandara_config::dock::DockSpringFeel, speed: f32) -> SpringConfig {
    let (k, c) = feel.hide();
    SpringConfig::new(k * speed * speed, c * speed, 1.0)
}

fn feel_scale(feel: mandara_config::dock::DockSpringFeel) -> SpringConfig {
    let (k, c) = feel.magnify();
    SpringConfig::new(k, c, 1.0)
}

fn feel_gap(feel: mandara_config::dock::DockSpringFeel) -> SpringConfig {
    let (k, c) = feel.gap();
    SpringConfig::new(k, c, 1.0)
}

/// One slot's animation this frame (retained scratch: no per-frame
/// allocation once the dock has drawn).
#[derive(Copy, Clone, Default)]
struct Frame {
    /// Magnification.
    scale: f32,
    /// Share of its slot, size share and opacity while arriving / leaving.
    slot: f32,
    size: f32,
    alpha: f32,
    /// Indicator marks drawn.
    marks: f32,
    /// Reorder offset, px.
    shift: f32,
    /// Hover lift / highlight, 0–1.
    hover: f32,
    nudge: model::Nudge,
    /// A launch Ripple's ring: size (icon sizes) and opacity.
    ring: Option<(f32, f32)>,
    leaving: bool,
}

pub struct DockView {
    monitor: String,
    /// The output's position in the global layout (smart hide).
    origin: (f32, f32),
    windows: Entity<Windows>,
    apps: Rc<[DesktopApp]>,
    /// The sanitized config and the slots built from it (rebuilt when
    /// windows, config, notifications or the shared state change — not on
    /// animation frames).
    cfg: DockConfig,
    list: Rc<Vec<Item>>,
    badges: HashMap<String, model::Badge>,
    urgent: Vec<String>,
    dirty: bool,
    generation: u64,
    /// Per-slot springs and feedback clocks (keyed, capped at [`MAX_DOCK_ITEMS`]).
    /// Remapped only when slots appear or leave — never reallocates on a tick.
    slots: Vec<(SharedString, SlotMotion)>,
    /// Element ids (`dock-<key>`) and the keys themselves, aligned with
    /// [`Self::list`] and rebuilt with it.
    element_ids: Vec<SharedString>,
    slot_keys: Vec<SharedString>,
    /// Slots that left and shrink out (bounded by [`MAX_LEAVING`]), with
    /// when they left; they stay in `list` until they are gone.
    leaving: Vec<(SharedString, Instant)>,
    /// The slots changed order: the next frame slides them from where they were.
    reflow: bool,
    /// When this dock opened ([`SETTLE`]).
    born: Instant,
    /// Retained per-frame scratch: slot animation and resting centres.
    frames: Vec<Frame>,
    centres: Vec<f32>,
    /// Wakes the dock when an attention burst follows a rest (no frames
    /// are drawn during the rest).
    attention_wake: Option<gpui::Task<()>>,
    hide: SpringValue<f32>,
    /// How far off the edge its seat is, and what is left of the way there
    /// after a bar took its place or gave it back (px, toward the screen).
    stands: f32,
    seat: Seat,
    /// It was switched off, or goes to another edge: its surface closes as
    /// soon as it is out of sight.
    bows_out: bool,
    step_over: SpringValue<f32>,
    margin: i32,
    clock: FrameClock,
    /// The glass, for the compositor to blur behind (`dock.blur`).
    blur: BlurRegistry,
    /// Pointer position along the dock axis (surface coords), when inside.
    pointer: Option<f32>,
    hovered: Option<SharedString>,
    /// When the pointer came onto the icons (`dock.tooltip_delay_ms`
    /// counts from here; moving between icons keeps the label up), and the
    /// one wake-up that shows a delayed label.
    hover_since: Option<Instant>,
    tip_task: Option<gpui::Task<()>>,
    /// Out regardless of hiding until this instant (`dock show`, just opened).
    shown_until: Option<Instant>,
    /// Pointer reveal, delays and popover pinning.
    reveal: model::Reveal,
    reveal_task: Option<gpui::Task<()>>,
    hide_task: Option<gpui::Task<()>>,
    /// Window-geometry checks exist only while smart hiding needs them.
    smart_task: Option<gpui::Task<()>>,
    /// The dock's rect (surface-local) and the smart-hide answer at the last
    /// render: the poll re-renders only when the answer changes.
    dock_rect: Option<(f32, f32, f32, f32)>,
    obstructed_seen: bool,
    drag: Option<Drag>,
    poof: Option<Poof>,
    /// A dragged file is an installable app (the "Drop to install" glow).
    install_hover: bool,
    /// Item rectangles last frame (surface coords) by key, and the buffer the
    /// next frame fills.
    rects: Vec<(SharedString, (f32, f32, f32, f32))>,
    spare_rects: Vec<(SharedString, (f32, f32, f32, f32))>,
    region: Vec<(i32, i32, i32, i32)>,
    /// Launcher customizations seen (a change rescans the apps).
    cfg_launcher_overrides: usize,
    /// The glass rectangle last frame (surface coords), and the surface.
    glass: (f32, f32, f32, f32),
    surface: (f32, f32),
    /// The media chip's album art, decoded at the dock's icon size.
    media_cover: Rc<std::cell::RefCell<crate::plugins::media::CoverSlot>>,
    /// Its room between the bar's pills, as last drawn.
    inline_span: Option<crate::bar::gaps::InlineSpan>,
    /// Whether this dock fell back above the bar because the inline gap was too narrow.
    inline_fallback: bool,
    /// Last natural width published to `bar::gaps::DockNaturalWidths` (avoids
    /// deferring a closure on every frame when unchanged).
    last_natural_width: Option<f32>,
    /// App key whose preview was dismissed by clicking its dock icon. Stays set
    /// until the pointer moves to a different item or leaves the dock so the
    /// preview does not immediately reopen under the cursor.
    preview_dismissed: Option<String>,
}

impl DockView {
    fn new(monitor: String, origin: (f32, f32), reveal: bool, cx: &mut Context<Self>) -> Self {
        let catalog = crate::apps::changes::init(cx);
        cx.observe(&catalog, |this: &mut Self, catalog, cx| {
            this.apps = catalog.read(cx).apps.clone();
            this.dirty = true;
            cx.notify();
        }).detach();
        let windows = crate::windows::init(cx);
        let mark = |this: &mut Self, cx: &mut Context<Self>| {
            this.dirty = true;
            cx.notify();
        };
        crate::windows::observe_arrangement(&windows, cx, mark).detach();
        cx.observe(&config(cx), |this: &mut Self, store, cx| {
            let (overrides, unknown) = {
                let next = store.read(cx).get();
                let unknown = next.dock.pinned.iter().any(|p| p != mandara_config::dock::LAUNCHER_PIN && !this.apps.iter().any(|a| a.id.eq_ignore_ascii_case(p)));
                (next.launcher.overrides.len(), unknown)
            };
            // Refresh from the shared catalog when it can matter: launcher
            // customizations, or a pin of an app not seen yet (just installed).
            // Never scan `.desktop` files on the UI thread.
            if unknown || overrides != this.cfg_launcher_overrides {
                let catalog = crate::apps::changes::init(cx);
                this.apps = catalog.read(cx).apps.clone();
                this.cfg_launcher_overrides = overrides;
                if unknown {
                    crate::apps::changes::rescan(cx);
                }
            }
            this.dirty = true;
            cx.notify();
        })
        .detach();
        let hub = crate::hub::hub(cx);
        let mut revision = hub.read(cx).revision(HUB_SOURCES);
        cx.observe(&hub, move |this, hub, cx| {
            let next = hub.read(cx).revision(HUB_SOURCES);
            if revision != next {
                revision = next;
                mark(this, cx);
            }
        }).detach();
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify()).detach();
        // The launcher floats above the dock: keep the dock out meanwhile.
        let state = shell(cx);
        let mut launcher = state.read(cx).launcher_open;
        cx.observe(&state, move |_, state, cx| {
            let open = state.read(cx).launcher_open;
            if open != std::mem::replace(&mut launcher, open) {
                cx.notify();
            }
        })
        .detach();
        // Background atlas bakes finish while the dock may be idle (`clock.idle`);
        // a subscriber wakes us so freestanding squircles appear without another event.
        let atlas_rx = atlas::subscribe();
        cx.spawn(async move |this, cx| {
            while atlas_rx.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let cfg = config(cx).read(cx).get();
        let overrides = cfg.launcher.overrides.len();
        let dock = cfg.dock_sanitized();
        let initial_fallback = is_inline_fallback(&monitor, cx);
        Self {
            monitor,
            origin,
            windows,
            apps: catalog.read(cx).apps.clone(),
            cfg: dock,
            list: Rc::new(Vec::new()),
            badges: HashMap::new(),
            urgent: Vec::new(),
            dirty: true,
            generation: 0,
            slots: Vec::with_capacity(MAX_DOCK_ITEMS),
            element_ids: Vec::with_capacity(MAX_DOCK_ITEMS),
            slot_keys: Vec::with_capacity(MAX_DOCK_ITEMS),
            leaving: Vec::with_capacity(MAX_LEAVING),
            reflow: false,
            born: Instant::now(),
            frames: Vec::with_capacity(MAX_DOCK_ITEMS),
            centres: Vec::with_capacity(MAX_DOCK_ITEMS),
            attention_wake: None,
            hide: SpringValue::new(1.0, SpringConfig::new(HIDE_STIFFNESS, HIDE_DAMPING, 1.0)),
            stands: 0.0,
            seat: Seat::default(),
            bows_out: false,
            // (In step with the bar that comes or goes, which takes this long;
            // the dock's own springs are quicker.)
            step_over: SpringValue::new(0.0, SpringConfig::default()).with_rest_epsilon(STEP_REST_PX),
            margin: 0,
            clock: FrameClock::new(),
            blur: BlurRegistry::new(),
            pointer: None,
            hovered: None,
            hover_since: None,
            tip_task: None,
            shown_until: reveal.then(|| Instant::now() + SHOW_ON_OPEN),
            reveal: model::Reveal::default(),
            reveal_task: None,
            hide_task: None,
            smart_task: None,
            dock_rect: None,
            obstructed_seen: false,
            drag: None,
            poof: None,
            install_hover: false,
            rects: Vec::with_capacity(MAX_DOCK_ITEMS),
            spare_rects: Vec::with_capacity(MAX_DOCK_ITEMS),
            region: Vec::with_capacity(1),
            cfg_launcher_overrides: overrides,
            glass: (0.0, 0.0, 0.0, 0.0),
            surface: (0.0, 0.0),
            media_cover: Rc::default(),
            inline_span: None,
            inline_fallback: initial_fallback,
            last_natural_width: None,
            preview_dismissed: None,
        }
    }

    /// Smart hiding follows geometry that some compositors do not send as events.
    fn sync_smart_watch(&mut self, cx: &mut Context<Self>) {
        match smart_watch::plan(self.cfg.auto_hide, self.smart_task.is_some()) {
            smart_watch::Action::Keep => {}
            smart_watch::Action::Stop => self.smart_task = None,
            smart_watch::Action::Start => {
                self.smart_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(SMART_POLL).await;
                        // Re-render only when the answer changed: a full render of the dock 2.5×/s
                        // for nothing is the cost this poll must not have.
                        let alive = this.update(cx, |this, cx| {
                            if let Some(rect) = this.dock_rect
                                && this.obstructed(rect, cx) != this.obstructed_seen
                            {
                                cx.notify();
                            }
                        });
                        if alive.is_err() { break; }
                    }
                }));
            }
        }
    }

    /// Rebuilds the slots, badges and urgency when something changed.
    fn refresh(&mut self, cx: &mut App) {
        let generation = cx.try_global::<Shared>().map(|s| s.generation).unwrap_or(0);
        if !self.dirty && generation == self.generation {
            return;
        }
        self.dirty = false;
        self.generation = generation;
        self.cfg = config(cx).read(cx).get().dock_sanitized();
        let s = cx.default_global::<Shared>();
        let (linger, running_order, recent, installs) = (s.linger.clone(), s.running_order.clone(), s.recent.clone(), s.installs.clone());
        let windows = self.windows.read(cx).list();
        let media = crate::cards::MediaPresence::of(cx).active;
        let list = model::items(&model::Inputs { cfg: &self.cfg, windows, apps: &self.apps, monitor: &self.monitor, linger: &linger, running_order: &running_order, recent: &recent, installing: &installs, media });
        let hub = crate::hub::hub(cx).read(cx);
        self.badges.clear();
        if self.cfg.notification_badges || self.cfg.progress_badges || self.cfg.attention_feedback() != AttentionFeedback::None {
            for it in list.iter().filter(|i| i.is_app()) {
                let desktop = it.desktop.as_ref().map(|d| d.id.as_str()).unwrap_or("");
                let ids: Vec<&str> = it.windows.iter().map(|w| w.app_id.as_str()).chain(std::iter::once(it.key.as_str())).collect();
                let b = model::badge(&hub.notifications.items, desktop, &it.name, &ids);
                if b != model::Badge::default() {
                    self.badges.insert(it.key.clone(), b);
                }
            }
        }
        self.urgent = model::urgent_apps(&hub.clients, &hub.navigation);
        // Slots that just left linger to shrink out; slots that came back
        // stop leaving; a new order slides into place.
        let animate = self.cfg.motion.items != ItemMotion::None && !mandara_core::spring::motion_profile().reduce && self.born.elapsed() > SETTLE;
        // Drop leave-animations for keys that came back into the list.
        self.leaving.retain(|(k, _)| !list.iter().any(|n| n.key == k.as_ref()));
        self.reflow |= animate && model::reordered(&self.list, &list);
        let list = if animate || !self.leaving.is_empty() {
            let (leaving, now) = (&mut self.leaving, Instant::now());
            model::with_leaving(&self.list, list, |o| {
                if leaving.iter().any(|(k, _)| k.as_ref() == o.key) {
                    return true;
                }
                let keep = animate && leaving.len() < MAX_LEAVING;
                if keep {
                    leaving.push((SharedString::from(o.key.clone()), now));
                }
                keep
            })
        } else {
            list
        };
        self.list = Rc::new(list);
        self.sync_element_ids();
    }

    /// Drops slots that finished shrinking out (or lingered too long).
    fn prune_leaving(&mut self, now: Instant) {
        let gone = |slots: &[(SharedString, SlotMotion)], k: &str, t0: &Instant| {
            now.duration_since(*t0) >= LEAVE_MAX
                || slots.iter().find(|(sk, _)| sk.as_ref() == k).is_none_or(|(_, s)| !s.presence.is_animating() && s.presence.value() <= PRESENCE_EPSILON)
        };
        if !self.leaving.iter().any(|(k, t0)| gone(&self.slots, k, t0)) {
            return;
        }
        let leaving = self.leaving.clone();
        Rc::make_mut(&mut self.list).retain(|i| !leaving.iter().any(|(k, t0)| k.as_ref() == i.key && gone(&self.slots, k, t0)));
        self.leaving.retain(|(k, t0)| !gone(&self.slots, k, t0));
        self.sync_element_ids();
    }

    /// Something overlaps the dock (smart hide): a fullscreen window on this
    /// output, or a window whose geometry intersects the dock.
    fn obstructed(&self, dock: (f32, f32, f32, f32), cx: &App) -> bool {
        let list = self.windows.read(cx).list();
        if list.iter().any(|w| w.fullscreen && !w.minimized && !crate::windows::is_shell(&w.app_id) && (w.outputs.is_empty() || w.outputs.contains(&self.monitor))) {
            return true;
        }
        let hub = crate::hub::hub(cx).read(cx);
        let global = (dock.0 + self.origin.0, dock.1 + self.origin.1, dock.2, dock.3);
        hub.clients.iter().filter(|c| c.monitor == self.monitor || self.monitor.is_empty()).filter(|c| crate::switcher::client_visible(c, hub)).any(|c| model::obstructs(&c.app_id, c.geometry, global))
    }

    fn set_inside(&mut self, inside: bool, cx: &mut Context<Self>) {
        if !self.reveal.pointer(inside) {
            return;
        }
        if !inside {
            self.pointer = None;
            self.hovered = None;
            self.hover_since = None;
            self.tip_task = None;
            self.preview_dismissed = None;
            previews::schedule_close_on(&self.monitor, cx);
        }
        self.sync_timers(cx);
        cx.notify();
    }

    /// Runs the show / hide delays [`model::Reveal`] has pending.
    fn sync_timers(&mut self, cx: &mut Context<Self>) {
        let (show_ms, hide_ms) = (self.cfg.show_delay_ms, self.cfg.hide_delay_ms);
        if !self.reveal.show_pending {
            self.reveal_task = None;
        } else if self.reveal_task.is_none() {
            self.reveal_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(show_ms)).await;
                let _ = this.update(cx, |this, cx| {
                    this.reveal.show_elapsed();
                    this.reveal_task = None;
                    cx.notify();
                });
            }));
        }
        if !self.reveal.hide_pending {
            self.hide_task = None;
        } else if self.hide_task.is_none() {
            self.hide_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(hide_ms)).await;
                let _ = this.update(cx, |this, cx| {
                    this.reveal.hide_elapsed();
                    this.hide_task = None;
                    cx.notify();
                });
            }));
        }
    }

    /// Follows this dock's popovers (pinned out while one is open) and the
    /// surface's own pointer enter / leave: GPUI only re-tests hover on
    /// motion inside a surface, so a pointer that left for a popover (or
    /// anywhere) would otherwise stay "inside" forever and the reveal strip
    /// would never schedule a reveal again.
    fn sync_reveal(&mut self, window: &Window, cx: &mut Context<Self>) {
        let pinned = pinned_on(&self.monitor, cx);
        if pinned != self.reveal.pinned {
            if pinned {
                self.reveal.pin();
            } else {
                self.reveal.unpin();
                // A full hide delay from now, not from an older leave.
                self.hide_task = None;
                // Keep hover / zoom intact when the pointer is still on the dock
                // (e.g. moved from a previewed icon to an adjacent closed app).
                if !window.is_window_hovered() {
                    self.pointer = None;
                    self.hovered = None;
                } else {
                    self.reveal.pointer(true);
                    self.hide_task = None;
                }
            }
            self.sync_timers(cx);
        }
        if self.reveal.inside && !window.is_window_hovered() && self.drag.is_none() {
            self.set_inside(false, cx);
        }
    }

    /// The live slot `key` (never one that is shrinking out).
    fn item(&self, key: &str) -> Option<Item> {
        if self.leaving.iter().any(|(k, _)| k.as_ref() == key) {
            return None;
        }
        self.list.iter().find(|i| i.key == key).cloned()
    }

    /// Output coordinates of a surface rect (menus and popovers cover the
    /// whole output).
    fn to_output(&self, r: (f32, f32, f32, f32), cx: &App) -> (f32, f32, f32, f32) {
        let (ow, oh) = output_size(&self.monitor, cx);
        let thick = surface_thickness(&self.cfg);
        match self.cfg.position {
            DockPosition::Bottom => (r.0, oh - thick - self.off_edge(cx) - self.step_over.value() + r.1, r.2, r.3),
            DockPosition::Left => r,
            DockPosition::Right => (ow - thick + r.0, r.1, r.2, r.3),
        }
    }

    /// How far a bar at the bottom edge keeps the surface off it.
    fn off_edge(&self, cx: &App) -> f32 {
        let cfg = config(cx).read(cx).get();
        if inline_active_for(cfg, &self.monitor, cx) {
            return 0.0;
        }
        // (A strip that waits for a new height to settle still has the old.)
        if let Some(reserved) = cx.try_global::<Strips>().and_then(|strips| strips.0.get(&self.monitor)) {
            return *reserved;
        }
        let live = crate::bar::gaps::Live::on(cfg, &self.monitor, cx);
        crate::shell::ExclusionView::zone_for(BarPosition::Bottom, cfg, &self.monitor, &live) - crate::shell::ExclusionView::dock_zone(BarPosition::Bottom, cfg, &live)
    }

    /// [`Self::off_edge`], for a dock at that edge.
    fn stands_off(&self, cx: &App) -> f32 {
        if self.cfg.position == DockPosition::Bottom { self.off_edge(cx) } else { 0.0 }
    }

    /// Slides out the way it hides, gives its room back, and closes.
    fn bow_out(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.bows_out = true;
        // Where it stands, whatever comes to its edge meanwhile.
        let seat = match self.cfg.position {
            DockPosition::Bottom => Seat::left_at(self.stands),
            // (Without a room of its own it would move behind theirs.)
            DockPosition::Left | DockPosition::Right if self.shares_side(cx) => self.seat,
            DockPosition::Left | DockPosition::Right => Seat::default(),
        };
        self.sit(seat, window);
        cx.notify();
    }

    /// Whether anything else reserves room on the side it is on.
    fn shares_side(&self, cx: &App) -> bool {
        let cfg = config(cx).read(cx).get();
        let right = self.cfg.position == DockPosition::Right;
        let live = crate::bar::gaps::Live::on(cfg, &self.monitor, cx);
        let edge = if right { BarPosition::Right } else { BarPosition::Left };
        crate::shell::ExclusionView::zone_for(edge, cfg, &self.monitor, &live) > 0.0 || crate::shell::sidebar_may_reserve(cfg) && cfg.sidebar_on_right() == right
    }

    /// Moves the surface to `seat`, its margin and zone together.
    fn sit(&mut self, seat: Seat, window: &Window) {
        let zone = (seat.zone != self.seat.zone).then_some(seat.zone);
        self.seat = seat;
        let margin = self.margin_now();
        give_margin(&mut self.margin, margin, window);
        if let Some(zone) = zone {
            window.set_exclusive_zone(px(zone as f32));
        }
    }

    /// The surface's margin, with what is left of its way to its seat.
    fn margin_now(&self) -> i32 {
        self.seat.margin + self.step_over.value().round() as i32
    }

    /// Takes its seat on the surface it has: when a bar came to its edge, or
    /// left it, the dock moves over from where it stood.
    fn take_seat(&mut self, seat: Seat, window: &Window, cx: &mut Context<Self>) {
        let stands = self.stands_off(cx);
        if seat == self.seat && stands == self.stands {
            return;
        }
        let moved = std::mem::replace(&mut self.stands, stands) - stands;
        if self.hide.value() >= 1.0 {
            self.step_over.snap_to(0.0);
        } else {
            self.step_over.shift(moved);
            self.step_over.set_target(0.0);
        }
        self.sit(seat, window);
        cx.notify();
    }

    fn rect(&self, key: &str) -> Option<(f32, f32, f32, f32)> {
        self.rects.iter().find(|(k, _)| k == key).map(|(_, r)| *r)
    }

    /// Left click: launcher / trash / stack / focus-cycle-minimize / launch.
    fn activate(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(item) = self.item(key) else { return };
        match item.kind {
            Kind::Launcher => {
                let s = shell(cx);
                let open = !s.read(cx).launcher_open;
                crate::state::on_bar(&self.monitor, cx, |cx| s.update(cx, |s, cx| s.set_launcher(open, cx)));
            }
            Kind::Applications => {
                if let Some(r) = self.rect(key) {
                    let anchor = self.to_output(r, cx);
                    applications::toggle(&self.monitor, anchor, cx);
                }
            }
            Kind::Trash => open_trash(cx),
            Kind::Media => crate::plugins::media::send(cx, mandara_services::MediaCommand::PlayPause),
            Kind::Stack(i) => {
                if let Some(r) = self.rect(key) {
                    let anchor = self.to_output(r, cx);
                    stacks::toggle_popover(i, &self.monitor, anchor, cx);
                }
            }
            Kind::Minimized(id) => {
                self.windows.read(cx).send(mandara_services::toplevels::ToplevelCommand::SetMinimized(id, false));
                crate::windows::activate(id, cx);
            }
            Kind::Separator => {}
            Kind::Installing(id) => {
                // A failed install's placeholder goes away on click.
                shared(cx).installs.retain(|j| j.id != id || j.failed.is_none());
                shared(cx).generation += 1;
                cx.notify();
            }
            Kind::App => {
                previews::close(cx);
                self.preview_dismissed = Some(key.to_string());
                match item.windows.as_slice() {
                [] => launch_item(&item, None, cx),
                list => match self.cfg.click_behavior {
                    mandara_config::dock::DockClickBehavior::MinimizeRestore => {
                        if item.focused() {
                            let open: Vec<_> = list.iter().filter(|w| !w.minimized).collect();
                            if !open.is_empty() {
                                if self.windows.read(cx).can_minimize() {
                                    for w in open {
                                        self.windows.read(cx).send(mandara_services::toplevels::ToplevelCommand::SetMinimized(w.id, true));
                                    }
                                }
                            } else {
                                for w in list {
                                    self.windows.read(cx).send(mandara_services::toplevels::ToplevelCommand::SetMinimized(w.id, false));
                                }
                                crate::windows::activate(list[0].id, cx);
                            }
                        } else {
                            let target = &list[0];
                            if target.minimized {
                                self.windows.read(cx).send(mandara_services::toplevels::ToplevelCommand::SetMinimized(target.id, false));
                            }
                            crate::windows::activate(target.id, cx);
                        }
                    }
                    mandara_config::dock::DockClickBehavior::FocusCycle => match list {
                        [only] if only.activated && !only.minimized && self.windows.read(cx).can_minimize() => {
                            self.windows.read(cx).send(mandara_services::toplevels::ToplevelCommand::SetMinimized(only.id, true));
                        }
                        list => {
                            if let Some(target) = model::focus_cycle_target(list, true) {
                                if target.minimized {
                                    self.windows.read(cx).send(mandara_services::toplevels::ToplevelCommand::SetMinimized(target.id, false));
                                }
                                crate::windows::activate(target.id, cx);
                            }
                        }
                    },
                },
            }
            }
        }
    }

    fn open_menu_for(&mut self, key: Option<&str>, force: bool, at: (f32, f32), cx: &mut Context<Self>) {
        let (item, space, rect) = match key.and_then(|k| self.item(k).map(|i| (i, self.rect(k)))) {
            Some((item, Some(rect))) if item.kind != Kind::Separator && !matches!(item.kind, Kind::Installing(_)) => (item, false, rect),
            _ => {
                // Anchored on the glass's inner edge, not the click.
                let at = match self.cfg.position {
                    DockPosition::Bottom => (at.0, self.glass.1),
                    DockPosition::Left => (self.glass.0 + self.glass.2, at.1),
                    DockPosition::Right => (self.glass.0, at.1),
                };
                let placeholder = Item { key: "@space".into(), icon_id: String::new(), name: t("Dock").into(), desktop: None, windows: Vec::new(), pinned: false, recent: false, kind: Kind::Separator };
                (placeholder, true, (at.0, at.1, 1.0, 1.0))
            }
        };
        let anchor = self.to_output(rect, cx);
        menu::open(item, space, force, self.monitor.clone(), anchor, cx);
    }

    fn on_down(&mut self, e: &MouseDownEvent, key: &str, cx: &mut Context<Self>) {
        let at = (f32::from(e.position.x), f32::from(e.position.y));
        match e.button {
            MouseButton::Left => {
                // A click is a press and a release on the same slot.
                let movable = self.item(key).is_some_and(|i| i.movable());
                // The slot is still at rest, so its drawn rect is its home
                // until a drag frame measures it, even when the button is
                // released before the next render.
                let home = self.rect(key).map(|r| axis_centre(self.cfg.position, r));
                self.drag = Some(Drag { key: SharedString::from(key), start: at, at, active: false, remove: false, movable, home });
            }
            MouseButton::Middle => {
                if let Some(item) = self.item(key).filter(|i| i.is_app()) {
                    match model::middle_click_closes(self.cfg.middle_click, &item.windows) {
                        Some(id) => crate::windows::close(id, cx),
                        None => launch_item(&item, None, cx),
                    }
                }
            }
            MouseButton::Right => self.open_menu_for(Some(key), e.modifiers.alt, at, cx),
            _ => {}
        }
    }

    fn on_move(&mut self, at: (f32, f32), surface: (f32, f32), cx: &mut Context<Self>) {
        let pos = self.cfg.position;
        let along = model::along(pos, at);
        let moved = self.pointer.replace(along) != Some(along);
        let mut shows = self.drag.is_some() || self.install_hover || (moved && self.cfg.magnification);
        // Back on the icon it left the dock from: GPUI still counts that one
        // as hovered and tells nobody (see its `on_hover`).
        if self.drag.is_none()
            && self.hovered.is_none()
            && let Some(key) = model::icon_at(&self.rects, at)
            && self.item(key).is_some_and(|i| i.kind != Kind::Separator)
        {
            self.hovered = Some(SharedString::from(key));
            self.hover_since.get_or_insert_with(Instant::now);
            shows = true;
        }
        let band = self.cfg.margin + self.cfg.icon_size + self.cfg.padding * 2.0;
        if let Some(d) = self.drag.as_mut() {
            d.at = at;
            if d.movable && !d.active && ((at.0 - d.start.0).powi(2) + (at.1 - d.start.1).powi(2)).sqrt() > DRAG_THRESHOLD {
                d.active = true;
            }
            let removable = self.list.iter().any(|i| i.key == d.key && (i.pinned || matches!(i.kind, Kind::Stack(_))));
            d.remove = d.active && removable && model::edge_distance(pos, surface, at) > band + REMOVE_LIFT_PX;
        }
        // Without magnification nothing follows the pointer over an icon. A
        // preview about to close stays when the pointer is back on its icon.
        if shows || previews::has_close_task(cx) {
            cx.notify();
        }
    }

    fn on_up(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(d) if d.active => self.drop_drag(d, cx),
            Some(d) if key == Some(d.key.as_str()) => self.activate(&d.key, cx),
            Some(_) => {}
            // A release without a press here (the press began elsewhere).
            None => {}
        }
        cx.notify();
    }

    /// A dragged icon is released: removed (dragged away), reordered, or
    /// pinned (a running app dropped among the pinned ones).
    fn drop_drag(&mut self, d: Drag, cx: &mut Context<Self>) {
        let Some(item) = self.item(&d.key) else { return };
        if d.remove {
            let vp = self.surface;
            let (x, y) = clamp_into(self.cfg.position, vp, d.at, 0.0, POOF_SPREAD_PX + POOF_PUFF_PX);
            self.poof = (!mandara_core::spring::motion_profile().reduce).then(|| Poof(Instant::now(), (x, y)));
            match item.kind {
                Kind::Stack(i) => update_config(cx, move |c| {
                    if i < c.dock.stacks.len() {
                        c.dock.stacks.remove(i);
                    }
                }),
                _ => {
                    let id = item.pin_key();
                    if item.running() {
                        linger(&item.key, cx);
                    }
                    update_config(cx, move |c| {
                        c.dock.unpin(&id);
                    });
                }
            }
            return;
        }
        let pos = self.cfg.position;
        let along = model::along(pos, d.at);
        match item.kind {
            Kind::Stack(from) => {
                let centres: Vec<f32> = (0..self.cfg.stacks.len()).filter(|i| *i != from).filter_map(|i| self.rect(&format!("@stack-{i}")).map(|r| axis_centre(pos, r))).collect();
                let to = model::pin_drop_index(&centres, along);
                update_config(cx, move |c| {
                    if from < c.dock.stacks.len() {
                        let s = c.dock.stacks.remove(from);
                        c.dock.stacks.insert(to.min(c.dock.stacks.len()), s);
                    }
                });
            }
            _ => {
                let pinned: Vec<(String, f32)> = self.list.iter().filter(|i| i.pinned && i.key != d.key).filter_map(|i| self.rect(&i.key).map(|r| (i.key.clone(), axis_centre(pos, r)))).collect();
                let centres: Vec<f32> = pinned.iter().map(|(_, c)| *c).collect();
                // An unpinned app dropped outside the pinned group moves
                // among the running apps instead of pinning.
                let others: Vec<(&str, f32)> = self.list.iter().filter(|i| !i.pinned && !i.recent && i.kind == Kind::App && i.running() && i.key != d.key).filter_map(|i| self.rect(&i.key).map(|r| (i.key.as_str(), axis_centre(pos, r)))).collect();
                // The first running slot after the pins, the dragged app's own
                // included: its resting slot, since its drawn rect follows the pointer.
                let running = self.list.iter().filter(|i| !i.pinned && !i.recent && i.kind == Kind::App && i.running());
                let first_running = model::first_running_slot(running.map(|i| (i.key == d.key, self.rect(&i.key).map(|r| axis_centre(pos, r)))), d.home);
                if !item.pinned && !model::drops_into_pins(&centres, first_running, along, self.cfg.icon_size) {
                    if !item.running() {
                        return;
                    }
                    let centres: Vec<f32> = others.iter().map(|(_, c)| *c).collect();
                    let keys: Vec<&str> = others.iter().map(|(k, _)| *k).collect();
                    let visible = model::running_order(&keys, &item.key, model::pin_drop_index(&centres, along));
                    let s = shared(cx);
                    // Other docks' apps (isolated displays) keep their places.
                    let order = model::merge_running_order(&s.running_order, visible);
                    if s.running_order != order {
                        s.running_order = order;
                        s.generation += 1;
                    }
                    // `refresh_all` skips this dock while it is being updated.
                    self.dirty = true;
                    cx.notify();
                    refresh_all(cx);
                    return;
                }
                let to = model::pin_drop_index(&centres, along);
                let id = item.pin_key();
                let anchor = pinned.get(to).map(|(k, _)| k.clone());
                update_config(cx, move |c| {
                    // Insert before the pin that sat at `to` (indices shift
                    // once the dragged pin leaves its old place).
                    c.dock.unpin(&id);
                    let at = anchor.and_then(|k| c.dock.pin_index(&k)).unwrap_or(c.dock.pinned.len());
                    c.dock.pin_at(&id, at);
                });
            }
        }
    }

    fn on_drop_files(&mut self, key: Option<&str>, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.paths().to_vec();
        self.install_hover = false;
        let installable: Vec<PathBuf> = files.iter().filter(|p| install::accepts(p, cx)).cloned().collect();
        let item = key.and_then(|k| self.item(k));
        match item.as_ref().map(|i| &i.kind) {
            Some(Kind::Trash) => {
                if let Err(err) = stacks::move_to_trash(&files) {
                    tracing::warn!("dock: {err}");
                }
            }
            Some(Kind::App) => open_files_with(item.as_ref().expect("item"), &files, cx),
            _ => {
                if !install::install(installable, cx) {
                    tracing::info!("dock: nothing to install in the dropped files");
                }
            }
        }
        cx.notify();
    }
}

impl Render for DockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::plugins::diagnostics::frame(cx.entity_id().as_u64());
        // (One that bows out stays what it was.)
        if !self.bows_out {
            self.refresh(cx);
        }
        self.prune_leaving(Instant::now());
        self.sync_smart_watch(cx);
        self.sync_reveal(window, cx);
        let palette = mandara_core::frame_palette(window, cx);
        let f = fonts(cx);
        let _motion = mandara_core::spring::MotionScope::new(mandara_config::motion::surface_speed(config(cx).read(cx).get().motion.surfaces.dock));
        let cfg = &self.cfg;
        let reduce = mandara_core::spring::motion_profile().reduce;
        let vp = window.viewport_size();
        let surface = (f32::from(vp.width), f32::from(vp.height));
        let horizontal = cfg.position == DockPosition::Bottom;
        let extent = if horizontal { surface.0 } else { surface.1 };
        // Everything drawn lands on the device pixel grid.
        let scale = window.scale_factor();
        let list = self.list.clone();
        let inline_span = (horizontal && cfg.share_bar_edge && !self.bows_out)
            .then(|| {
                let shell_cfg = config(cx).read(cx).get();
                shell_cfg
                    .dock_can_share_bar_edge(Some(&self.monitor))
                    .then(|| crate::bar::gaps::inline_span(&self.monitor, cx))
                    .flatten()
                    .filter(|s| s.center_empty)
            })
            .flatten()
            // (One that bows out keeps the room it had.)
            .or(self.inline_span.filter(|_| self.bows_out));
        self.inline_span = inline_span;
        let inline_budget = inline_span.map(|s| s.budget(mandara_config::dock::defaults::DOCK_INLINE_GAP_PX));
        let (base, effective_magnify, inline_active, inline_center) = if let Some(span) = inline_span {
            let mut icon_units = 0.0f32;
            let mut fixed_px = cfg.padding * 2.0 - cfg.spacing;
            for it in list.iter() {
                match it.kind {
                    Kind::Separator => fixed_px += cfg.spacing * 2.0 + SEPARATOR_PX,
                    Kind::Media => {
                        icon_units += MEDIA_CHIP_SLOTS;
                        fixed_px += cfg.spacing;
                    }
                    _ => {
                        icon_units += 1.0;
                        fixed_px += cfg.spacing;
                    }
                }
            }
            let natural = cfg.icon_size.max(MIN_ICON_PX);
            let natural_len = (natural * icon_units + fixed_px).max(natural + cfg.padding * 2.0);
            if self.last_natural_width.is_none_or(|old| (old - natural_len).abs() > 0.5) {
                self.last_natural_width = Some(natural_len);
                let monitor_pub = self.monitor.clone();
                cx.defer(move |cx| {
                    if crate::bar::gaps::publish_dock_natural_width(&monitor_pub, Some(natural_len), cx)
                        && let Some(view) = crate::floating::shell_view(&monitor_pub, cx)
                    {
                        view.update(cx, |_, cx| cx.notify());
                    }
                });
            }
            let max_len = inline_budget.unwrap_or_default();
            let fit = model::fit_inline(
                natural,
                mandara_config::dock::ranges::ICON_SIZE.min.max(MIN_ICON_PX),
                cfg.padding,
                icon_units,
                fixed_px,
                max_len,
                if cfg.magnification { cfg.magnify } else { 1.0 },
                cfg.magnify_spread,
                self.inline_fallback,
            );
            if fit.fallback != self.inline_fallback {
                self.inline_fallback = fit.fallback;
                let monitor = self.monitor.clone();
                let fallback = fit.fallback;
                cx.defer(move |cx| {
                    set_inline_fallback(&monitor, fallback, cx);
                    reconcile(cx);
                });
            }
            (fit.icon_size.max(MIN_ICON_PX), fit.max_magnify, !fit.fallback, (!fit.fallback).then_some(span.center_x()))
        } else {
            if self.last_natural_width.take().is_some() {
                let monitor_pub = self.monitor.clone();
                cx.defer(move |cx| {
                    if crate::bar::gaps::publish_dock_natural_width(&monitor_pub, None, cx)
                        && let Some(view) = crate::floating::shell_view(&monitor_pub, cx)
                    {
                        view.update(cx, |_, cx| cx.notify());
                    }
                });
            }
            if self.inline_fallback {
                self.inline_fallback = false;
                let monitor = self.monitor.clone();
                cx.defer(move |cx| {
                    set_inline_fallback(&monitor, false, cx);
                    reconcile(cx);
                });
            }
            (cfg.icon_size.max(MIN_ICON_PX), if cfg.magnification { cfg.magnify } else { 1.0 }, false, None)
        };
        // App icons decode once at the largest size magnification reaches
        // (crate::icon_raster): a size that springs never waits on a decode.
        // The size set, not the one that fits between the bar's pills: that
        // follows the pills' lengths.
        let decode_px = cfg.icon_size.max(MIN_ICON_PX) * if cfg.magnification { cfg.magnify.max(1.0) } else { 1.0 };
        let thickness = base + cfg.padding * 2.0;
        if !cx.has_active_drag() {
            self.install_hover = false;
        }

        // Per-slot springs and feedback (`[dock.motion]`). Feedback drawn
        // from elapsed time plays at the dock's speed (`motion.speed` ×
        // `motion.surfaces.dock`); zero speed or reduced motion stills it.
        let now = Instant::now();
        let dt = self.clock.tick(now).min(DOCK_MAX_DT);
        let mut moving = false;
        let motion = cfg.motion;
        let feel = cfg.spring_feel;
        let pace = mandara_core::spring::time_scale() * mandara_core::spring::surface_speed();
        // A dock that is fully hidden applies changes at once and draws no
        // feedback: nothing animates out of sight.
        let hidden = !self.hide.is_animating() && self.hide.value() >= 1.0;
        // Spring feel Off snaps springs; launch / attention / minimize feedback still run.
        let still = reduce || pace <= 0.0 || hidden;
        let seeded = now.duration_since(self.born) > SETTLE;
        let (launch_style, attention_style) = (cfg.launch_feedback(), cfg.attention_feedback());
        let playing = crate::hub::hub(cx).read(cx).media.as_ref().is_some_and(|m| m.status == mandara_services::PlaybackStatus::Playing);
        let allow_bounce = bounce_allowed(cfg.bounce_only_music, playing);
        let attention_t = now.duration_since(self.clock_epoch()).as_secs_f32() * pace;
        let gap_spring = feel_gap(feel);
        let scale_spring = feel_scale(feel);
        let (presence_spring, shift_spring) = if motion.items == ItemMotion::Spring { (ARRIVE_SPRING, gap_spring) } else { (GLIDE_SPRING, GLIDE_SPRING) };
        let instant_items = reduce || hidden || feel.instant() || motion.items == ItemMotion::None;
        let instant_marks = reduce || hidden || feel.instant() || motion.indicator == IndicatorMotion::None;
        let mut frames = std::mem::take(&mut self.frames);
        frames.clear();
        // Time-driven feedback needs frames; attention rests don't (the
        // shortest rest left wakes the dock instead).
        let mut feedback = false;
        let mut attention_rest: Option<f32> = None;
        let shared_state = cx.try_global::<Shared>();
        for it in list.iter() {
            let leaving = self.leaving.iter().any(|(k, _)| k.as_ref() == it.key);
            let marks_target = match cfg.indicator {
                _ if !it.running() => 0.0,
                DockIndicator::None => 0.0,
                DockIndicator::Dots => it.windows.len().min(MAX_DOTS) as f32,
                DockIndicator::Dot | DockIndicator::Bar | DockIndicator::Glow => 1.0,
            };
            let minimized = it.windows.iter().filter(|w| w.minimized).count().min(u8::MAX.into()) as u8;
            // The dock's first slots show at once; later arrivals (and
            // their indicators) grow in.
            let presence = if seeded && !instant_items { 0.0 } else { 1.0 };
            let marks = if seeded && !instant_marks { 0.0 } else { marks_target };
            let si = ensure_slot(&mut self.slots, &it.key, presence, marks, minimized);
            {
                let slot = &mut self.slots[si].1;
                slot.apply_feel(feel);
                if slot.presence.config() != presence_spring {
                    slot.presence.set_config(presence_spring);
                }
                if slot.shift.config() != shift_spring {
                    slot.shift.set_config(shift_spring);
                }
                if slot.scale.config() != scale_spring {
                    slot.scale.set_config(scale_spring);
                }
                slot.presence.set_instant(instant_items);
                if leaving {
                    // Lands on nothing instead of swinging back out.
                    slot.presence.set_exit_target(0.0);
                } else {
                    slot.presence.set_target(1.0);
                }
                moving |= slot.presence.step(dt);
                slot.marks.set_instant(instant_marks);
                slot.marks.set_target(marks_target);
                moving |= slot.marks.step(dt);
                slot.shift.set_instant(instant_items);
                moving |= slot.shift.step(dt);
                if minimized > slot.minimized && motion.minimize != MinimizeFeedback::None && !still && !leaving {
                    slot.minimized_at = Some(now);
                }
                slot.minimized = minimized;
            }

            let mut nudge = model::Nudge::REST;
            let mut ring = None;
            if !still && it.is_app() && !leaving {
                let desktop = it.desktop.as_ref().map_or(it.key.as_str(), |d| d.id.as_str());
                // Ends with the launch timeout even when no window event
                // prunes the launch (an app that never maps a window).
                let launch = shared_state
                    .and_then(|s| s.launching.get(&it.key))
                    .filter(|t0| launch_style != LaunchFeedback::None && allow_bounce && it.windows.is_empty() && now.duration_since(**t0) < LAUNCH_TIMEOUT);
                let landed = shared_state.and_then(|s| s.landing.get(desktop)).map(|t0| now.duration_since(*t0).as_secs_f32() * pace).filter(|t| *t < model::LAUNCH_HOP_S);
                if let Some(t0) = launch {
                    let t = now.duration_since(*t0).as_secs_f32() * pace;
                    nudge = model::launch_nudge(launch_style, t);
                    ring = model::launch_ring(launch_style, t);
                    feedback = true;
                } else if let Some(t) = landed {
                    // An install landing: one hop.
                    nudge = model::Nudge { lift: model::launch_hop(t), ..model::Nudge::REST };
                    feedback = true;
                } else if attention_style != AttentionFeedback::None
                    && allow_bounce
                    && !it.focused()
                    && (self.urgent.iter().any(|u| it.windows.iter().any(|w| &w.app_id == u)) || self.badges.get(&it.key).is_some_and(|b| b.critical))
                {
                    match model::attention_rest_left(attention_t) {
                        Some(left) => attention_rest = Some(attention_rest.map_or(left, |l: f32| l.min(left))),
                        None => {
                            nudge = model::attention_nudge(attention_style, attention_t);
                            feedback = true;
                        }
                    }
                }
            }
            let slot = &mut self.slots[si].1;
            if let Some(t0) = slot.minimized_at {
                let t = now.duration_since(t0).as_secs_f32() * pace;
                if still || t >= model::MINIMIZE_S {
                    slot.minimized_at = None;
                } else {
                    if nudge.at_rest() {
                        nudge = model::minimize_nudge(motion.minimize, t);
                    }
                    feedback = true;
                }
            }
            let (share, size, alpha) = model::presence(motion.items, slot.presence.value());
            frames.push(Frame { scale: 1.0, slot: share, size, alpha, marks: slot.marks.value().max(0.0), shift: slot.shift.value(), hover: 0.0, nudge, ring, leaving });
        }

        // Magnification targets and slot lengths.
        // The media chip is wider along a bottom dock (art, title, play).
        let media_len = if horizontal { base * MEDIA_CHIP_SLOTS } else { base };
        let slot = |kind: &Kind| match kind {
            Kind::Separator => cfg.spacing * 2.0 + SEPARATOR_PX,
            Kind::Media => media_len + cfg.spacing,
            _ => base + cfg.spacing,
        };
        let rest_len: f32 = (list.iter().zip(&frames).map(|(i, f)| slot(&i.kind) * f.slot).sum::<f32>() - cfg.spacing + cfg.padding * 2.0).max(thickness);
        let rest_start = if inline_active {
            inline_center.map_or((extent - rest_len) / 2.0, |cx| cx - rest_len / 2.0)
        } else {
            match cfg.alignment {
                DockAlignment::Start => cfg.margin.max(cfg.padding),
                DockAlignment::Center => (extent - rest_len) / 2.0,
                DockAlignment::End => extent - rest_len - cfg.margin.max(cfg.padding),
            }
        };
        // Pointer distance is measured against resting centres (so icons
        // don't chase the pointer as they grow).
        let mut cursor = rest_start + cfg.padding;
        let mut centres = std::mem::take(&mut self.centres);
        centres.clear();
        for (it, f) in list.iter().zip(&frames) {
            let s = slot(&it.kind) * f.slot;
            centres.push(cursor + (s - cfg.spacing * f.slot) / 2.0);
            cursor += s;
        }
        let dragging = self.drag.as_ref().filter(|d| d.active).map(|d| d.key.clone());
        let hovered_key = self.hovered.clone();
        let pointer = self.pointer;
        let magnify_on = cfg.magnification && effective_magnify > 1.0;
        let (magnify, magnify_spread) = (effective_magnify, cfg.magnify_spread);
        for ((it, c), f) in list.iter().zip(&centres).zip(frames.iter_mut()) {
            let target = match (pointer, magnify_on, &it.kind) {
                (Some(p), true, k) if !matches!(k, Kind::Separator | Kind::Media) && dragging.is_none() => magnification((p - c) / base, magnify, magnify_spread),
                _ => 1.0,
            };
            if let Some(si) = slot_index(&self.slots, &it.key) {
                let s = &mut self.slots[si].1;
                let spring = &mut s.scale;
                spring.set_instant(reduce || feel.instant());
                spring.set_target(target);
                moving |= spring.step(dt);
                f.scale = if it.kind == Kind::Separator {
                    1.0
                } else if inline_active {
                    spring.value().clamp(1.0, effective_magnify.max(1.0))
                } else {
                    spring.value().max(1.0)
                };
                // The hover lift / highlight follows the icon under the
                // pointer (never a dragged or leaving one).
                let hovered = motion.hover != HoverMotion::None && dragging.is_none() && !f.leaving && !matches!(it.kind, Kind::Separator | Kind::Media) && hovered_key.as_deref() == Some(it.key.as_str());
                s.hover.set_instant(reduce || hidden || feel.instant());
                s.hover.set_target(if hovered { 1.0 } else { 0.0 });
                moving |= s.hover.step(dt);
                f.hover = s.hover.value().clamp(0.0, 1.0);
            }
        }
        self.centres = centres;
        if self.slots.len() > list.len() {
            self.slots.retain(|(k, _)| list.iter().any(|i| i.key == k.as_ref()));
        }
        let drawn = |frames: &[Frame], swell: bool| {
            (list
                .iter()
                .zip(frames)
                .map(|(i, f)| f.slot * if matches!(i.kind, Kind::Separator | Kind::Media) { slot(&i.kind) } else { base * if swell { f.scale } else { 1.0 } + cfg.spacing })
                .sum::<f32>()
                - cfg.spacing
                + cfg.padding * 2.0)
                .max(thickness)
        };
        let mut len = drawn(&frames, true);
        // Between the bar's pills the icons swell only as far as the room
        // goes, whatever their springs are still doing: an icon arriving a
        // little over its size, or swollen from before the room got less.
        if let Some(budget) = inline_budget.filter(|b| inline_active && len > *b) {
            for f in &mut frames {
                f.slot = f.slot.min(1.0);
            }
            let share = model::swell_share(drawn(&frames, false), drawn(&frames, true), budget);
            for f in &mut frames {
                f.scale = 1.0 + (f.scale - 1.0) * share;
            }
            len = drawn(&frames, true);
        }
        // Grow symmetrically around the resting centre (start-aligned docks grow away from the start).
        let start = if inline_active {
            inline_center.map_or((extent - len) / 2.0, |cx| cx - len / 2.0)
        } else {
            match cfg.alignment {
                DockAlignment::Start => rest_start,
                DockAlignment::Center => (extent - len) / 2.0,
                DockAlignment::End => rest_start + rest_len - len,
            }
        };

        // Visibility.
        let dock_rect = model::place(cfg.position, surface, cfg.margin, rest_start, 0.0, rest_len, thickness);
        let held_out = self.shown_until.is_some_and(|t| now < t);
        let forced = held_out || dragging.is_some() || self.install_hover || stays_out_for_launcher(cfg, shell(cx).read(cx).launcher_open);
        let obstructed = cfg.auto_hide == DockAutoHide::Smart && self.obstructed(dock_rect, cx);
        self.dock_rect = Some(dock_rect);
        self.obstructed_seen = obstructed;
        let visible = self.reveal.visible(cfg.auto_hide, forced, obstructed);
        let speed = cfg.hide_speed;
        let hide_spring = feel_hide(feel, speed);
        if self.hide.config() != hide_spring {
            self.hide.set_config(hide_spring);
        }
        self.hide.set_instant(reduce || feel.instant());
        self.hide.set_target(if visible && !self.bows_out { 0.0 } else { 1.0 });
        moving |= self.hide.step(dt);
        if self.bows_out && self.hide.value() >= 1.0 {
            window.remove_window();
            cx.defer(release_stacks);
        }
        // To its new place from where it stood.
        self.step_over.set_instant(reduce || feel.instant());
        moving |= self.step_over.step(dt);
        let margin = self.margin_now();
        give_margin(&mut self.margin, margin, window);
        if let Some(until) = self.shown_until.filter(|_| held_out) {
            // Drawn again when that time is over, not on every frame until then.
            redraw_in(until.saturating_duration_since(now) + EXPIRY_MARGIN, window, cx);
        }
        // Showing / hiding: a slide, a fade or a scale out of the screen
        // edge (`[dock.motion] reveal`), all exactly in place at rest.
        let reveal = model::reveal_frame(motion.reveal, self.hide.value().clamp(0.0, HIDE_OVERSHOOT));
        let slide = reveal.slide * (thickness + cfg.margin + HIDE_EXTRA_PX);
        let shown = reveal.alpha;
        let (zk, zoom_at) = (reveal.scale, model::zoom_origin(cfg.position, dock_rect));
        let z = |r| model::zoom(r, zoom_at, zk);
        let bg = snap(z(model::place(cfg.position, surface, cfg.margin, start, -slide, len, thickness)), scale);
        self.glass = bg;
        self.surface = surface;
        // Nothing animates on a hidden dock.
        let mut bouncing = feedback && shown > 0.0;

        // Layout.

        let accent = readable(palette.primary, &palette);
        let mut children: Vec<gpui::AnyElement> = Vec::with_capacity(list.len() * 2 + 4);
        let behind = if crate::style::glass_bars() {
            let origin = self.to_output((0.0, 0.0, 0.0, 0.0), cx);
            crate::glass::behind_bar(&self.monitor, (origin.0, origin.1), &palette, scale, cx)
        } else {
            None
        };
        let mut rects = std::mem::take(&mut self.spare_rects);
        rects.clear();
        let mut along = start + cfg.padding;
        let mut max_cross = thickness;
        // Freestanding icons: no per-icon plate (shape kept for minimized tiles).
        let shape = crate::icon_shape::current(cx);
        let trash_full = cfg.trash && stacks::trash_full(cx);
        let media_cover = self.media_cover.clone();
        let material_look = crate::m3::on();
        // A new order slides every icon over from where it was drawn.
        let reflow = std::mem::take(&mut self.reflow) && !instant_items;
        for (idx, (it, f)) in list.iter().zip(frames.iter_mut()).enumerate() {
            if it.kind == Kind::Separator {
                // A hairline, or only its gap (`dock.separator_style`).
                if cfg.separator_style == SeparatorStyle::Line {
                    let l = base * SEPARATOR_FRAC * f.size;
                    let gap = (slot(&it.kind) * f.slot - SEPARATOR_PX) / 2.0;
                    let (x, y, w, h) = snap(z(model::place(cfg.position, surface, cfg.margin, along + gap + f.shift, (thickness - l) / 2.0 - slide, SEPARATOR_PX, l)), scale);
                    children.push(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).rounded_full().bg(palette.on_surface.with_alpha(SEPARATOR_ALPHA * f.alpha * shown).hsla()).into_any_element());
                }
                along += slot(&it.kind) * f.slot;
                continue;
            }
            // Resting (magnified) size, arriving / leaving size, drawn size.
            let size_px = base * f.scale;
            let sized = size_px * f.size;
            let drawn = sized * (1.0 + f.nudge.grow);
            // Bounces and the Lift hover raise it.
            let lift = f.nudge.lift * base * model::HOP_FRAC + f.hover * hover_lift(cfg);
            let slot_px = if it.kind == Kind::Media { media_len } else { size_px };
            let mut centre = along + slot_px * f.slot / 2.0;
            if reflow
                && !f.leaving
                && let Some(old) = self.rects.iter().find(|(k, _)| *k == it.key).map(|(_, r)| axis_centre(cfg.position, *r))
                && let Some(si) = slot_index(&self.slots, &it.key)
            {
                let s = &mut self.slots[si].1;
                s.shift.snap_to(old - centre);
                s.shift.set_target(0.0);
                f.shift = old - centre;
                moving = true;
            }
            centre += f.shift;
            let failed = match it.kind {
                Kind::Installing(id) => cx.try_global::<Shared>().and_then(|s| s.installs.iter().find(|j| j.id == id).cloned()),
                _ => None,
            };
            let shake = failed.as_ref().filter(|j| j.failed.is_some()).and_then(|j| cx.try_global::<Shared>().and_then(|s| s.failed_since.get(&j.id).copied())).map(|t0| t0.elapsed().as_secs_f32()).filter(|t| *t < SHAKE_S && !reduce);
            if shake.is_some() {
                bouncing = true;
            }
            let wobble = shake.map(|t| (t * SHAKE_HZ * std::f32::consts::TAU).sin() * SHAKE_PX * (1.0 - t / SHAKE_S)).unwrap_or(0.0) + f.nudge.shift * base;
            let along_px = if it.kind == Kind::Media { media_len * f.size } else { drawn };
            // Growth is centred; shrinking (arriving, a Dip) sinks into the dock.
            let cross = cfg.padding - slide + lift - (drawn - sized).max(0.0) / 2.0;
            let mut rect = model::place(cfg.position, surface, cfg.margin, centre - along_px / 2.0 + wobble, cross, along_px, drawn);
            let mut removing = false;
            if dragging.as_deref() == Some(it.key.as_str())
                && let Some(d) = &mut self.drag
            {
                d.home = Some(axis_centre(cfg.position, snap(z(rect), scale)));
                removing = d.remove;
                if d.remove {
                    // Follows the pointer, kept inside the surface (with room
                    // for its "Remove from Dock" label).
                    let (x, y) = clamp_into(cfg.position, surface, (d.at.0 - size_px / 2.0, d.at.1 - size_px / 2.0), size_px, TOOLTIP_H + TOOLTIP_GAP);
                    rect = (x, y, size_px, size_px);
                } else {
                    let a = model::along(cfg.position, d.at) - size_px / 2.0;
                    rect = model::place(cfg.position, surface, cfg.margin, a, cfg.padding - slide, size_px, size_px);
                }
            }
            let rect = snap(z(rect), scale);
            let key = self.slot_keys.get(idx).cloned().unwrap_or_else(|| SharedString::from(it.key.as_str()));
            if !f.leaving {
                rects.push((key.clone(), rect));
            }
            max_cross = max_cross.max(cfg.padding + drawn.max(sized) + lift);
            let running = it.running();
            let mut opacity = if it.is_app() && !running { cfg.inactive_opacity } else { 1.0 } * f.alpha;
            if dragging.as_deref() == Some(it.key.as_str()) {
                opacity *= if removing { REMOVE_ALPHA } else { DRAG_ALPHA };
            }
            // A launch Ripple: a ring spreading from under the icon.
            if let Some((reach, ring_alpha)) = f.ring.filter(|_| shown > 0.0) {
                let ring = rect.2.min(rect.3) * reach;
                let (cx0, cy0) = (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0);
                children.push(div().absolute().left(px(cx0 - ring / 2.0)).top(px(cy0 - ring / 2.0)).size(px(ring)).rounded_full().border_2().border_color(accent.with_alpha(ring_alpha * shown).hsla()).into_any_element());
            }
            // The Highlight hover: a soft plate behind the icon, its corners
            // concentric with the glass round it.
            if motion.hover == HoverMotion::Highlight && f.hover > HOVER_EPSILON && shown > 0.0 {
                let pad = (cfg.padding * HIGHLIGHT_PAD_FRAC).clamp(HIGHLIGHT_PAD_PX.0, HIGHLIGHT_PAD_PX.1);
                let (x, y, w, h) = snap((rect.0 - pad, rect.1 - pad, rect.2 + pad * 2.0, rect.3 + pad * 2.0), scale);
                let r = crate::style::concentric(crate::style::radius(cfg.radius.min(thickness / 2.0)), cfg.padding - pad);
                let alpha = if palette.is_dark { HIGHLIGHT_ALPHA.0 } else { HIGHLIGHT_ALPHA.1 };
                children.push(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).rounded(px(r)).bg(palette.on_surface.with_alpha(alpha * f.hover * shown).hsla()).into_any_element());
            }
            // Its tile fills the snapped rectangle exactly (centred to the pixel).
            let tile_px = rect.2.min(rect.3);
            // Material: a running app's icon sits on a tonal seat.
            if material_look && it.is_app() && f.marks > 0.0 && shown > 0.0 && !removing {
                let pad = tonal::seat_pad(cfg.padding, cfg.spacing);
                let at = snap((rect.0 - pad, rect.1 - pad, rect.2 + pad * 2.0, rect.3 + pad * 2.0), scale);
                children.push(tonal::seat(at, crate::style::radius(tile_px * TILE_RADIUS_FRAC), pad, it.focused(), f.marks.min(1.0) * f.alpha * shown, &palette).into_any_element());
            }
            let tile: gpui::AnyElement = match &it.kind {
                // The launcher button wears the bar's launcher icon (Studio → Launcher).
                Kind::Launcher if material_look => tonal::launcher(&config(cx).read(cx).get().appearance.launcher_icon, tile_px, &palette),
                Kind::Applications if material_look => tonal::applications(tile_px, &palette),
                Kind::Trash if material_look => tonal::trash(trash_full, tile_px, &palette),
                Kind::Launcher => launcher_tile(&config(cx).read(cx).get().appearance.launcher_icon, tile_px, &palette, accent),
                Kind::Applications => applications::folder_tile(tile_px, &palette),
                Kind::Trash => trash_tile(trash_full, tile_px, &palette),
                Kind::Stack(i) => match cfg.stacks.get(*i) {
                    Some(st) => stacks::stack_tile(st, tile_px, &palette, cx),
                    None => glyph_tile("folder", tile_px, &palette, accent),
                },
                Kind::Minimized(_) => minimized_tile(&it.icon_id, shape, tile_px, decode_px, &palette, cfg.auto_squircle),
                Kind::Installing(_) => install_tile(failed.as_ref(), tile_px, &palette, accent),
                Kind::Media => media_chip(&media_cover, rect.2.max(rect.3), rect.2.min(rect.3), &palette, window, cx),
                _ => shaped_app_icon(&it.icon_id, shape, tile_px, decode_px, &palette, cfg.auto_squircle),
            };
            let tile_radius = crate::style::radius(tile_px * TILE_RADIUS_FRAC);
            let el_id = self.element_ids.get(idx).cloned().unwrap_or_else(|| SharedString::from(format!("dock-{}", it.key)));
            let el = div()
                .id(el_id)
                .absolute()
                .left(px(rect.0))
                .top(px(rect.1))
                .w(px(rect.2))
                .h(px(rect.3))
                .rounded(px(tile_radius))
                .opacity(opacity * shown.max(0.0))
                .child(tile);
            if f.leaving {
                // Shrinking out: drawn, never clicked.
                children.push(el.into_any_element());
            } else {
                let (key_down, key_up, key_hover, key_drop) = (key.clone(), key.clone(), key.clone(), key.clone());
                let (key_middle, key_right) = (key.clone(), key);
                let drop_target = matches!(it.kind, Kind::App | Kind::Trash | Kind::Applications);
                let drop_tint = accent.with_alpha(DROP_ALPHA).hsla();
                // The Applications folder glows for installable apps ("Drop to install").
                let install_glow = (it.kind == Kind::Applications).then(|| glow(accent.with_alpha(INSTALL_GLOW.0), INSTALL_GLOW.1, 0.0, 0.0));
                children.push(
                    el.cursor_pointer()
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                            if *hovered && !window.is_window_hovered() {
                                return;
                            }
                            if *hovered {
                                this.hovered = Some(key_hover.clone());
                                this.hover_since.get_or_insert_with(Instant::now);
                            } else if this.hovered.as_deref() == Some(key_hover.as_str()) {
                                this.hovered = None;
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.on_down(e, &key_down, cx)))
                        .on_mouse_down(MouseButton::Middle, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.on_down(e, &key_middle, cx)))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.on_down(e, &key_right, cx);
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.on_up(Some(&key_up), cx)))
                        .when(drop_target, |el| {
                            el.drag_over::<ExternalPaths>(move |style, paths, _, cx| match &install_glow {
                                Some(g) if paths.paths().iter().any(|p| install::accepts(p, cx)) => style.bg(drop_tint).shadow(vec![g.clone()]),
                                _ => style.bg(drop_tint),
                            })
                            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                                cx.stop_propagation();
                                this.on_drop_files(Some(&key_drop), paths, cx);
                            }))
                        })
                        .into_any_element(),
                );
            }
            // Running indicator between the icon and the outer edge: marks
            // grow in, fade or appear as the app's windows come and go.
            if cfg.indicator != DockIndicator::None && !removing && f.marks > 0.0 {
                let focused = it.focused();
                let tint = if focused { accent } else { palette.on_surface.with_alpha(INDICATOR_ALPHA) };
                let inset = cfg.padding * INDICATOR_INSET_FRAC;
                let style = motion.indicator;
                // (along, length, depth, opacity) per mark, without allocating.
                let mut marks = [(0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32); MAX_DOTS];
                let mut n = 0;
                if material_look && focused {
                    let (w, h) = tonal::ACTIVE_MARK;
                    let grown = f.marks.min(1.0);
                    marks[0] = (centre - w * grown / 2.0, w * grown, h * grown, grown);
                    n = 1;
                } else if cfg.indicator == DockIndicator::Dots {
                    let count = f.marks.min(MAX_DOTS as f32);
                    let span = count.max(1.0);
                    let total = span * DOT_PX + (span - 1.0) * DOT_GAP_PX;
                    for k in 0..MAX_DOTS {
                        if let Some((grown, alpha)) = model::indicator_mark(style, count, k) {
                            let l = DOT_PX * grown;
                            marks[n] = (centre - total / 2.0 + k as f32 * (DOT_PX + DOT_GAP_PX) + (DOT_PX - l) / 2.0, l, l, alpha);
                            n += 1;
                        }
                    }
                } else if let Some((grown, alpha)) = model::indicator_mark(style, f.marks.min(1.0), 0) {
                    let (w, depth) = match cfg.indicator {
                        DockIndicator::Bar if focused => (BAR_W_FOCUSED_PX, DOT_PX),
                        DockIndicator::Bar => (BAR_W_PX, DOT_PX),
                        DockIndicator::Glow if focused => (GLOW_W_FOCUSED_PX, GLOW_H_PX),
                        DockIndicator::Glow => (GLOW_W_PX, GLOW_H_PX),
                        _ => (DOT_PX, DOT_PX),
                    };
                    marks[0] = (centre - w * grown / 2.0, w * grown, depth * grown, alpha);
                    n = 1;
                }
                // Crisp marks only: no soft shadow halo over freestanding icons.
                let mark_alpha = if focused { INDICATOR_FOCUSED_ALPHA } else { INDICATOR_RUNNING_ALPHA };
                for &(m, l, depth, alpha) in &marks[..n] {
                    let (x, y, w, h) = snap(z(model::place(cfg.position, surface, cfg.margin, m, inset - depth / 2.0 - slide, l, depth)), scale);
                    children.push(
                        div()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(w))
                            .h(px(h))
                            .rounded_full()
                            .bg(tint.hsla())
                            .opacity(shown * alpha * mark_alpha)
                            .into_any_element(),
                    );
                }
            }
            // Badges: unread notifications, else the window count; progress.
            let badge = self.badges.get(&it.key).filter(|_| !f.leaving);
            let unread = badge.map(|b| b.unread).filter(|n| cfg.notification_badges && *n > 0);
            let label = match unread {
                Some(n) => Some((model::badge_text(n), palette.urgent_coral)),
                None if cfg.badges && it.windows.len() >= 2 => Some((it.windows.len().to_string(), accent)),
                None => None,
            };
            if let Some((label, fill)) = label.filter(|_| !removing) {
                let (x, y) = (rect.0 + rect.2 - BADGE_PX * BADGE_INSET_FRAC, rect.1 - BADGE_PX * (1.0 - BADGE_INSET_FRAC));
                children.push(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .min_w(px(BADGE_PX))
                        .h(px(BADGE_PX))
                        .px(px(BADGE_PAD_PX))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(fill.hsla())
                        .text_color(fill.best_on(Color::hex("#ffffff"), Color::hex("#101010")).hsla())
                        .text_size(px(BADGE_TEXT_PX))
                        .font_weight(FontWeight::BOLD)
                        .font_features(tabular_nums())
                        .opacity(shown)
                        .child(label)
                        .into_any_element(),
                );
            }
            if let Some(p) = badge.and_then(|b| b.progress).filter(|_| cfg.progress_badges && !removing) {
                let inset = rect.2 * PROGRESS_INSET_FRAC;
                let w = rect.2 - inset * 2.0;
                let (x, y) = (rect.0 + inset, rect.1 + rect.3 - inset - PROGRESS_H);
                children.push(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(PROGRESS_H))
                        .rounded_full()
                        .bg(palette.on_surface.with_alpha(PROGRESS_TRACK_ALPHA).hsla())
                        .opacity(shown)
                        .child(div().h_full().w(px(w * f32::from(p) / 100.0)).rounded_full().bg(accent.hsla()))
                        .into_any_element(),
                );
            }
            along += f.slot * if it.kind == Kind::Media { slot(&it.kind) } else { base * f.scale + cfg.spacing };
        }
        self.frames = frames;
        // An attention burst after a rest: one wake-up instead of frames.
        match attention_rest.filter(|_| shown > 0.0) {
            Some(left) if self.attention_wake.is_none() => {
                let wait = Duration::from_secs_f32((left / pace).clamp(0.0, ATTENTION_WAKE_MAX_S));
                self.attention_wake = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.attention_wake = None;
                        cx.notify();
                    });
                }));
            }
            Some(_) => {}
            None => self.attention_wake = None,
        }
        // The poof of a removed icon.
        if let Some(Poof(t0, (px0, py0))) = &self.poof {
            let t = t0.elapsed().as_secs_f32() / POOF_S;
            if t >= 1.0 {
                self.poof = None;
            } else {
                bouncing = true;
                let ease = 1.0 - (1.0 - t).powi(3);
                for k in 0..POOF_PUFFS {
                    let ang = k as f32 / POOF_PUFFS as f32 * std::f32::consts::TAU;
                    let r = POOF_SPREAD_PX * ease;
                    let s = POOF_PUFF_PX * (1.0 - t * 0.6);
                    children.push(
                        div()
                            .absolute()
                            .left(px(px0 + ang.cos() * r - s / 2.0))
                            .top(px(py0 + ang.sin() * r - s / 2.0))
                            .size(px(s))
                            .rounded_full()
                            .bg(palette.on_surface.with_alpha((1.0 - t) * INDICATOR_ALPHA).hsla())
                            .into_any_element(),
                    );
                }
            }
        }
        if moving || bouncing {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }
        // Tooltip over the hovered icon (or why an install failed, or that
        // a dragged icon is about to go).
        let removing = self.drag.as_ref().filter(|d| d.active && d.remove).map(|d| d.key.clone());
        // `dock.tooltip_delay_ms`: the label waits for the pointer to rest
        // (one wake-up, no frames meanwhile); once up, it follows the
        // pointer from icon to icon at once. An open popover (a stack, a
        // menu) sits where the label would, so it waits until that closes.
        let delay = Duration::from_millis(cfg.tooltip_delay_ms);
        let rested = self.hover_since.map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
        let tip_ready = delay.is_zero() || rested >= delay;
        if tip_ready || self.hovered.is_none() {
            self.tip_task = None;
        } else if self.tip_task.is_none() {
            let wait = delay - rested;
            self.tip_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.tip_task = None;
                    cx.notify();
                });
            }));
        }
        let cfg = &self.cfg;
        if self.hovered.as_deref() != self.preview_dismissed.as_deref() {
            self.preview_dismissed = None;
        }
        // Anchor for hover window previews: extends to the icon's maximum
        // magnified crest so zooming never covers or bounces the thumbnails.
        let preview_anchor = |r: (f32, f32, f32, f32), cx: &App| -> (f32, f32, f32, f32) {
            let (ow, oh) = output_size(&self.monitor, cx);
            let max_grow = if cfg.magnification {
                cfg.icon_size * (cfg.magnify.max(1.0) - 1.0)
            } else {
                0.0
            };
            let rest_band = cfg.margin + cfg.padding * 2.0 + cfg.icon_size + max_grow;
            match cfg.position {
                DockPosition::Bottom => (r.0, oh - self.off_edge(cx) - self.step_over.value() - rest_band, r.2, rest_band),
                DockPosition::Left => (0.0, r.1, rest_band, r.3),
                DockPosition::Right => (ow - rest_band, r.1, rest_band, r.3),
            }
        };
        let preview_open = previews::is_open_on(&self.monitor, cx);
        let preview_item = self
            .hovered
            .as_deref()
            .filter(|h| {
                cfg.window_previews
                    && removing.is_none()
                    && dragging.is_none()
                    && (!self.reveal.pinned || preview_open)
                    && shown > 0.5
                    && tip_ready
                    && self.preview_dismissed.as_deref() != Some(*h)
            })
            .and_then(|h| {
                let item = list.iter().find(|i| i.key == h)?;
                if !item.is_app() || item.windows.is_empty() {
                    return None;
                }
                let (_, r) = rects.iter().find(|(k, _)| k == h)?;
                Some((item, *r))
            });
        if let Some((item, r)) = preview_item {
            if previews::matches_target(
                &self.monitor,
                &item.key,
                item.windows.iter().map(|w| w.id),
                cx,
            ) {
                if previews::has_close_task(cx) {
                    cx.defer(previews::cancel_close);
                }
            } else {
                let key = item.key.clone();
                let window_ids: Vec<u64> = item.windows.iter().map(|w| w.id).collect();
                let anchor = preview_anchor(r, cx);
                let monitor = self.monitor.clone();
                cx.defer(move |cx| {
                    previews::show(
                        previews::Target {
                            key,
                            window_ids,
                            anchor,
                            monitor,
                        },
                        cx,
                    );
                });
            }
        } else if preview_open && removing.is_none() && !previews::has_close_task(cx) {
            let monitor = self.monitor.clone();
            cx.defer(move |cx| previews::schedule_close_on(&monitor, cx));
        }

        let showing_preview_for = |h: &str| {
            cfg.window_previews
                && list
                    .iter()
                    .find(|i| i.key == h)
                    .is_some_and(|i| i.is_app() && !i.windows.is_empty())
        };
        let tip_key = removing.clone().or_else(|| {
            self.hovered
                .clone()
                .filter(|h| {
                    dragging.is_none()
                        && !self.reveal.pinned
                        && shown > 0.5
                        && cfg.tooltips
                        && tip_ready
                        && !showing_preview_for(h)
                })
        });
        if let Some(h) = tip_key
            && let Some((_, r)) = rects.iter().find(|(k, _)| *k == h)
            && let Some(item) = list.iter().find(|i| i.key == h)
        {
            let label: SharedString = if removing.is_some() {
                t("Remove from Dock").into()
            } else {
                match &item.kind {
                    Kind::Launcher => t("Launcher").into(),
                    Kind::Applications => t("Applications").into(),
                    Kind::Trash => t("Trash").into(),
                    Kind::Media => media_label(cx),
                    Kind::Stack(i) => cfg.stacks.get(*i).map(stacks::stack_name).unwrap_or_default().into(),
                    Kind::Installing(id) => match cx.try_global::<Shared>().and_then(|s| s.installs.iter().find(|j| j.id == *id).cloned()) {
                        Some(j) => match j.failed {
                            Some(e) => tf("Couldn't install {app}: {error}", &[("app", &j.name), ("error", &e)]).into(),
                            None => tf("Installing {app}… {pct}%", &[("app", &j.name), ("pct", &((j.progress * 100.0).round() as u32))]).into(),
                        },
                        None => item.name.clone().into(),
                    },
                    _ => item.name.clone().into(),
                }
            };
            let est_w = (label.chars().count() as f32 * TOOLTIP_CHAR_PX + TOOLTIP_PAD_PX).clamp(TOOLTIP_MIN_W, TOOLTIP_MAX_W);
            let (x, y) = match cfg.position {
                DockPosition::Bottom => (r.0 + r.2 / 2.0 - est_w / 2.0, r.1 - TOOLTIP_H - TOOLTIP_GAP),
                DockPosition::Left => (r.0 + r.2 + TOOLTIP_GAP, r.1 + r.3 / 2.0 - TOOLTIP_H / 2.0),
                DockPosition::Right => (r.0 - est_w - TOOLTIP_GAP, r.1 + r.3 / 2.0 - TOOLTIP_H / 2.0),
            };
            let (x, y, w, h) = snap((x.clamp(2.0, (surface.0 - est_w - 2.0).max(2.0)), y.max(2.0), est_w, TOOLTIP_H), scale);
            let tip = div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).flex().items_center().justify_center().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).truncate();
            let tip = match cfg.tooltip_style {
                _ if material_look => tonal::tooltip(tip, &palette),
                TooltipStyle::Pill => tip.rounded_full().bg(crate::shell::frame_color(&palette).hsla()).shadow(rim(&palette)),
                // The dock's own glass and texture, on a pill.
                TooltipStyle::Material => crate::components::materials::dress(tip, &crate::components::materials::Material { border: None, ..crate::components::materials::Material::dock(cfg) }, behind.clone(), h, h / 2.0, &palette, scale, Some(window.window_handle()), cx),
            };
            children.push(tip.child(label).into_any_element());
        }
        // "Drop to install": a label over the Applications folder (or the
        // dock's middle) while an installable app is dragged over the dock.
        if self.install_hover {
            let label = t("Drop to install");
            let est_w = (label.chars().count() as f32 * TOOLTIP_CHAR_PX + TOOLTIP_PAD_PX).clamp(TOOLTIP_MIN_W, TOOLTIP_MAX_W);
            let r = rects.iter().find(|(k, _)| k == "@applications").map(|(_, r)| *r).unwrap_or(bg);
            let (x, y) = match cfg.position {
                DockPosition::Bottom => (r.0 + r.2 / 2.0 - est_w / 2.0, r.1 - TOOLTIP_H - TOOLTIP_GAP),
                DockPosition::Left => (r.0 + r.2 + TOOLTIP_GAP, r.1 + r.3 / 2.0 - TOOLTIP_H / 2.0),
                DockPosition::Right => (r.0 - est_w - TOOLTIP_GAP, r.1 + r.3 / 2.0 - TOOLTIP_H / 2.0),
            };
            children.push(
                div()
                    .absolute()
                    .left(px(x.clamp(2.0, (surface.0 - est_w - 2.0).max(2.0))))
                    .top(px(y.max(2.0)))
                    .w(px(est_w))
                    .h(px(TOOLTIP_H))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(accent.hsla())
                    .text_color(accent.best_on(Color::hex("#ffffff"), Color::hex("#101010")).hsla())
                    .text_size(px(text::body_s()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
                    .into_any_element(),
            );
        }
        self.spare_rects = std::mem::replace(&mut self.rects, rects);

        // Input region: the dock (with magnified icons and the tooltip) when
        // shown, the whole surface while dragging, a thin strip flush with
        // the screen edge when hidden.
        let region = if self.drag.as_ref().is_some_and(|d| d.active) {
            (0.0, 0.0, surface.0, surface.1)
        } else if shown > 0.05 {
            // Tooltip / label headroom only while something is hovered or a tip is up,
            // so transparent magnification room never blocks clicks when idle.
            let tip_room = if self.hovered.is_some() { TOOLTIP_SPACE } else { 0.0 };
            model::shown_region(cfg.position, surface, cfg.margin, (start, len), max_cross.max(thickness) + tip_room, cfg.auto_hide != DockAutoHide::Never)
        } else {
            model::reveal_strip(cfg.position, surface, rest_start, rest_len, REVEAL_STRIP_PX)
        };
        let irect = (region.0.floor() as i32, region.1.floor() as i32, region.2.ceil() as i32, region.3.ceil() as i32);
        if self.region.first() != Some(&irect) {
            let bounds = [Bounds { origin: point(px(irect.0 as f32), px(irect.1 as f32)), size: size(px(irect.2.max(1) as f32), px(irect.3.max(1) as f32)) }];
            window.set_input_region(Some(&bounds));
            self.region = vec![irect];
        }

        // The glass: classic or liquid, with its texture (`dock.material`,
        // `dock.texture`), in the components' shared material.
        let material = crate::components::materials::Material::dock(cfg);
        let glass_r = crate::style::radius(cfg.radius.min(thickness / 2.0));
        let glass_h = if horizontal { bg.3 } else { bg.2 };
        self.blur.begin();
        self.blur
            .layer(cfg.blur && cfg.see_through() && shown >= crate::shell::BLUR_FROM_ALPHA)
            .rounded(
                Bounds { origin: point(px(bg.0), px(bg.1)), size: size(px(bg.2), px(bg.3)) },
                gpui::Corners::all(px(glass_r)),
            );
        let background = div().id("dock-glass").absolute().left(px(bg.0)).top(px(bg.1)).w(px(bg.2)).h(px(bg.3));
        let background = crate::components::materials::dress(background, &material, behind.clone(), glass_h, glass_r, &palette, scale, Some(window.window_handle()), cx);
        let background = if self.install_hover {
            let mut shadow = crate::components::materials::shadows(&material, glass_h, &palette);
            shadow.push(glow(accent.with_alpha(INSTALL_GLOW.0), INSTALL_GLOW.1, 0.0, 0.0));
            background.shadow(shadow)
        } else {
            background
        };
        let background = background
            .opacity(shown)
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                this.open_menu_for(None, false, (f32::from(e.position.x), f32::from(e.position.y)), cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.on_drop_files(None, paths, cx)));
        // Drags keep tracking outside the icons' hitboxes (and past the
        // surface while the button is held): window-level listeners.
        let me = cx.entity().downgrade();
        let tracker = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (mv, up) = (me.clone(), me.clone());
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let vp = window.viewport_size();
                    let surface = (f32::from(vp.width), f32::from(vp.height));
                    let _ = mv.update(cx, |this, cx| {
                        if this.drag.is_some() {
                            this.on_move((f32::from(e.position.x), f32::from(e.position.y)), surface, cx);
                        }
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = up.update(cx, |this, cx| {
                        if this.drag.as_ref().is_some_and(|d| d.active) {
                            this.on_up(None, cx);
                        } else if this.drag.is_some() {
                            // Released off the pressed icon: no click.
                            this.drag = None;
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full();
        div()
            .id("dock-root")
            .size_full()
            .relative()
            .font_family(f.ui.clone())
            .text_color(palette.on_surface.hsla())
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                if *hovered && !window.is_window_hovered() {
                    return;
                }
                this.set_inside(*hovered, cx);
            }))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
                this.set_inside(true, cx);
                if this.drag.is_none() {
                    let vp = window.viewport_size();
                    this.on_move((f32::from(e.position.x), f32::from(e.position.y)), (f32::from(vp.width), f32::from(vp.height)), cx);
                }
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(|this, e: &DragMoveEvent<ExternalPaths>, _, cx| {
                let installable = e.drag(cx).paths().iter().any(|p| install::accepts(p, cx));
                if installable != this.install_hover {
                    this.install_hover = installable;
                    cx.notify();
                }
            }))
            .child(tracker)
            .child(background)
            .children(children)
            // Stash: a shake over the dock opens a shelf (where the dock
            // surface sits on its output).
            .when(mandara_core::shake::current_tuning().is_some(), |el| {
                let out = output_size(&self.monitor, cx);
                let origin = match self.cfg.position {
                    DockPosition::Bottom => (0.0, out.1 - surface.1),
                    DockPosition::Left => (0.0, 0.0),
                    DockPosition::Right => (out.0 - surface.0, 0.0),
                };
                el.children(crate::plugins::stash::shake_hook(&self.monitor, origin))
            })
            .child(self.blur.commit())
            .read_on(behind.as_ref())
    }
}

impl DockView {
    /// A fixed origin for the attention bounce phase.
    fn clock_epoch(&self) -> Instant {
        *EPOCH.get_or_init(Instant::now)
    }

    /// Rebuilds cached `dock-<key>` element ids when the slot list changes.
    fn sync_element_ids(&mut self) {
        let matched = self.element_ids.len() == self.list.len()
            && self.element_ids.iter().zip(self.list.iter()).all(|(id, it)| id.as_ref().strip_prefix("dock-") == Some(it.key.as_str()));
        if matched {
            return;
        }
        self.element_ids.clear();
        self.element_ids.reserve(self.list.len());
        self.slot_keys.clear();
        self.slot_keys.extend(self.list.iter().map(|it| SharedString::from(it.key.as_str())));
        for it in self.list.iter() {
            self.element_ids.push(SharedString::from(format!("dock-{}", it.key)));
        }
    }
}

static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn slot_index(slots: &[(SharedString, SlotMotion)], key: &str) -> Option<usize> {
    slots.iter().position(|(k, _)| k.as_ref() == key)
}

/// Ensures a motion slot for `key` and returns its index (borrows only `slots`).
fn ensure_slot(slots: &mut Vec<(SharedString, SlotMotion)>, key: &str, presence: f32, marks: f32, minimized: u8) -> usize {
    if let Some(i) = slot_index(slots, key) {
        return i;
    }
    // Never evict: thrashing at the cap would recreate presence springs every
    // frame and keep RAF awake. List retain already bounds live slots.
    slots.push((SharedString::from(key.to_owned()), SlotMotion::new(presence, marks, minimized)));
    slots.len() - 1
}

/// The launcher button: freestanding configured icon (`spec`, Studio →
/// Launcher → Button icon), no plate.
pub fn launcher_tile(spec: &str, size_px: f32, _palette: &MandaraPalette, tint: Color) -> gpui::AnyElement {
    div().size(px(size_px)).flex().items_center().justify_center().child(crate::icons::any_icon(spec, size_px * GLYPH_FRAC, tint)).into_any_element()
}

/// A freestanding bundled glyph (Applications, fallbacks).
fn glyph_tile(name: &'static str, size_px: f32, _palette: &MandaraPalette, tint: Color) -> gpui::AnyElement {
    div().size(px(size_px)).flex().items_center().justify_center().child(icon(name, size_px * GLYPH_FRAC, tint)).into_any_element()
}

/// The first of `names` the icon theme has, else bundled `glyph` on a
/// soft tile (themes differ: `folder-download` vs `folder-downloads`…).
pub fn themed(names: &[&str], glyph: &'static str, size_px: f32, palette: &MandaraPalette, tint: Color) -> gpui::AnyElement {
    themed_at(names, glyph, size_px, size_px, palette, tint)
}

/// [`themed`] decoded for `decode_px` (an animated icon's final size).
pub fn themed_at(names: &[&str], glyph: &'static str, size_px: f32, decode_px: f32, palette: &MandaraPalette, tint: Color) -> gpui::AnyElement {
    match names.iter().find(|n| crate::icon_theme::resolve(n, None, false).is_some()) {
        Some(n) => div().size(px(size_px)).flex().items_center().justify_center().child(crate::icons::any_icon_at(n, size_px, decode_px, tint)).into_any_element(),
        None => glyph_tile(glyph, size_px, palette, tint),
    }
}

/// The Trash: the theme's empty / full trash icon (outlined on a light
/// dock), else the glyph.
fn trash_tile(full: bool, size_px: f32, palette: &MandaraPalette) -> gpui::AnyElement {
    let names: &'static [&'static str] = if full { &["user-trash-full", "trash-full"] } else { &["user-trash", "trash-empty"] };
    let tint = if full { palette.on_surface } else { palette.on_surface_variant };
    // Many sets draw a white can: outlined, it stays visible on a light dock.
    if !palette.is_dark
        && let Some(found) = names.iter().find_map(|n| crate::icon_theme::resolve(n, None, false)).filter(|r| !r.symbolic && crate::icon_raster::handles(&r.path))
        && let Some(edged) = atlas::peek_or_queue(&found.path.into(), atlas::ATLAS_EDGE, atlas::Shape::Edged)
    {
        use gpui::{ObjectFit, StyledImage, img};
        // The outlined copy is a cache file: without it, the theme's own icon.
        let plain = {
            let palette = palette.clone();
            move || themed(names, "trash", size_px, &palette, tint)
        };
        return div().size(px(size_px)).flex_none().child(img(crate::icon_raster::source(&edged, size_px)).size_full().object_fit(ObjectFit::Contain).with_fallback(plain)).into_any_element();
    }
    themed(names, "trash", size_px, palette, tint)
}

/// A freestanding app icon: full tile, no plate / wash container behind it.
/// When `auto_squircle` is on, irregular theme icons are normalised through
/// the disk atlas ([`atlas`]) so the squircle *is* the icon.
fn shaped_app_icon(app_id: &str, _shape: mandara_config::AppIconShape, size_px: f32, decode_px: f32, palette: &MandaraPalette, auto_squircle: bool) -> gpui::AnyElement {
    use gpui::{ObjectFit, StyledImage, img};
    // Atlas only when auto-squircle is on; otherwise keep size-aware theme icons.
    if auto_squircle
        && let Some(path) = crate::plugins::workspaces::cached_raster_icon_path(app_id)
    {
        let edge = atlas::ATLAS_EDGE.min(crate::icon_raster::edge_for(decode_px.max(size_px), 2.0).max(64));
        if let Some(cached) = atlas::peek_or_queue(&path, edge, atlas::Shape::Squircle) {
            return div()
                .size(px(size_px))
                .flex_none()
                .child(img(crate::icon_raster::source(&cached, decode_px.max(size_px))).size_full().object_fit(ObjectFit::Contain))
                .into_any_element();
        }
    }
    crate::plugins::workspaces::app_icon_at(app_id, size_px, decode_px, palette.on_surface, false, palette)
}

/// A minimized window: its app's icon with a corner mark.
fn minimized_tile(app_id: &str, shape: mandara_config::AppIconShape, size_px: f32, decode_px: f32, palette: &MandaraPalette, auto_squircle: bool) -> gpui::AnyElement {
    let g = size_px * MINIMIZED_GLYPH_FRAC;
    div()
        .size(px(size_px))
        .relative()
        .child(shaped_app_icon(app_id, shape, size_px, decode_px, palette, auto_squircle))
        .child(div().absolute().right(px(0.0)).bottom(px(0.0)).size(px(g)).rounded_full().bg(crate::shell::frame_color(palette).hsla()).flex().items_center().justify_center().child(icon("minus", g * 0.5, palette.on_surface_variant)))
        .into_any_element()
}

/// An install in progress: the app's icon, dimmed, in a filling ring (or
/// an alert mark when it failed).
fn install_tile(job: Option<&model::InstallSlot>, size_px: f32, palette: &MandaraPalette, accent: Color) -> gpui::AnyElement {
    let inner = size_px * INSTALL_ICON_FRAC;
    let glyph: gpui::AnyElement = match job.map(|j| j.icon.as_str()).filter(|i| !i.is_empty()) {
        Some(spec) => crate::icons::any_icon(spec, inner, palette.on_surface),
        None => icon("download", inner * GLYPH_FRAC * 1.4, palette.on_surface_variant).into_any_element(),
    };
    let failed = job.is_some_and(|j| j.failed.is_some());
    let progress = job.map(|j| j.progress).unwrap_or(0.0);
    div()
        .size(px(size_px))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(div().opacity(INSTALL_DIM).child(glyph))
        .child(div().absolute().inset_0().child(crate::icons::ring(if failed { 1.0 } else { progress }, size_px, RING_STROKE, if failed { palette.urgent_coral } else { accent }, palette.on_surface.with_alpha(PROGRESS_TRACK_ALPHA))))
        .when(failed, |el| el.child(div().absolute().child(icon("alert", inner * GLYPH_FRAC, palette.urgent_coral))))
        .into_any_element()
}

/// The now-playing chip: album art, title / artist and a play / pause
/// button (a square of art over a play glyph in a side dock). Clicking the
/// chip toggles playback.
fn media_chip(cover: &Rc<std::cell::RefCell<crate::plugins::media::CoverSlot>>, w: f32, h: f32, palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> gpui::AnyElement {
    use crate::plugins::media::{ArtTheme, CoverSlot, art};
    let (m, playing, title, artist, art_path) = {
        let hub = crate::hub::hub(cx);
        let nothing = mandara_services::MediaState::default();
        let state = hub.read(cx).media.as_ref().unwrap_or(&nothing);
        let playing = state.status == mandara_services::PlaybackStatus::Playing;
        (ArtTheme::of(state, palette), playing, SharedString::from(&state.title), SharedString::from(&state.artist), state.art_path.clone())
    };
    let image = CoverSlot::get(cover, art_path.as_deref(), h, window, cx);
    let radius = crate::style::radius(h * TILE_RADIUS_FRAC);
    let glyph = if playing { "pause" } else { "play" };
    if w <= h + 1.0 {
        return div()
            .relative()
            .size(px(h))
            .child(art(image, h, radius, &m))
            .child(div().absolute().inset_0().flex().items_center().justify_center().child(icon(glyph, h * MEDIA_PLAY_GLYPH, palette.on_surface)))
            .into_any_element();
    }
    let play = h * MEDIA_PLAY_FRAC;
    div()
        .w(px(w))
        .h(px(h))
        .flex()
        .items_center()
        .gap(px(MEDIA_GAP_PX))
        .child(art(image, h, radius, &m))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(div().text_size(px(media_title_px())).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(title))
                .child(div().text_size(px(media_artist_px())).text_color(m.a.hsla()).truncate().child(artist)),
        )
        .child(
            div()
                .size(px(play))
                .flex_none()
                .rounded_full()
                .bg(mandara_core::oklab_gradient(crate::plugins::panel_fx::ANGLE_DIAGONAL_DEG, m.a, m.b))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(glyph, play * MEDIA_PLAY_GLYPH, palette.on_primary)),
        )
        .into_any_element()
}

/// The media chip's tooltip: what's playing.
fn media_label(cx: &App) -> SharedString {
    match crate::hub::hub(cx).read(cx).media.as_ref() {
        Some(m) if !m.artist.is_empty() => format!("{} — {}", m.title, m.artist).into(),
        Some(m) => m.title.clone().into(),
        None => SharedString::default(),
    }
}

// ── Surfaces ─────────────────────────────────────────────────────────────

pub(crate) fn layer_options(role: SurfaceRole, layer: Layer, anchor: Anchor, size_px: (f32, f32), exclusive: Option<f32>, keyboard: KeyboardInteractivity, display: Option<gpui::DisplayId>) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(size_px.0), px(size_px.1)) })),
        focus: false,
        show: true,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: role.namespace().to_string(),
            layer,
            anchor,
            exclusive_zone: exclusive.map(px),
            exclusive_edge: None,
            margin: Some((px(0.0), px(0.0), px(0.0), px(0.0))),
            keyboard_interactivity: keyboard,
        }),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(mandara_core::SHELL_APP_ID.to_string()),
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// `(index, geometry)` of every output.
fn outputs(cx: &App) -> Vec<mandara_core::OutputGeometry> {
    crate::outputs::geometries(cx)
}

pub(crate) fn output_size(monitor: &str, cx: &App) -> (f32, f32) {
    crate::outputs::with_geometries(cx, |all| all.iter().find(|o| o.name == monitor).or(all.first()).map(|o| (o.width as f32, o.height as f32)))
        .unwrap_or_else(|| crate::overlays::primary_output_size(cx))
}

/// How many of its own pixels one logical pixel of `monitor` covers.
pub(crate) fn output_scale(monitor: &str, cx: &App) -> f32 {
    crate::outputs::with_geometries(cx, |all| all.iter().find(|o| o.name == monitor).and_then(mandara_core::OutputGeometry::scale)).unwrap_or(1.0)
}

pub(crate) fn display_for(monitor: &str, cx: &App) -> Option<gpui::DisplayId> {
    crate::outputs::display_for(monitor, cx)
}

/// Gives a dock's surface the bottom margin `to`, if it `has` another.
fn give_margin(has: &mut i32, to: i32, window: &Window) {
    if std::mem::replace(has, to) != to {
        window.set_layer_margin((px(0.0), px(0.0), px(to as f32), px(0.0)));
    }
}

/// How a dock surface stands at its edge: its exclusive zone, and its margin
/// to the bottom edge, the only one it can have in common with a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seat {
    zone: i32,
    margin: i32,
}

impl Seat {
    /// The seat of a dock in `room`. Which of two surfaces reserving the same
    /// edge gets the outer place is up to the compositor, often the one
    /// opened last: where a bar is on the dock's edge, the bar's strip keeps
    /// the dock's room too, and the dock steps back into it.
    fn of(d: &DockConfig, room: DockRoom, between_pills: bool) -> Self {
        let band = d.reserved().map_or(0, |zone| zone as i32);
        if between_pills {
            Self { zone: crate::desktop_menu::IGNORE_ZONES as i32, margin: 0 }
        } else if room == DockRoom::Own {
            Self { zone: band, margin: 0 }
        } else {
            Self { zone: 0, margin: -band }
        }
    }

    /// The seat of a dock that no longer takes part, `stands` above the
    /// screen's edge: where it is, whatever the others reserve.
    fn left_at(stands: f32) -> Self {
        Self { zone: crate::desktop_menu::IGNORE_ZONES as i32, margin: stands.round() as i32 }
    }
}

/// What a dock surface was opened with (a change reopens it, all but one of
/// its seat).
#[derive(Clone, Debug, PartialEq)]
struct SurfaceKey {
    position: DockPosition,
    overlay: bool,
    seat: Seat,
    thickness: i32,
    /// Output display handle and logical surface span `(w, h)` so a
    /// re-added `wl_output` or mode/scale change reopens the surface.
    display: Option<gpui::DisplayId>,
    size: (i32, i32),
}

fn surface_layout(d: &DockConfig, output: &mandara_core::OutputGeometry, thickness: f32) -> (Anchor, (f32, f32)) {
    match d.position {
        DockPosition::Bottom => (Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT, (output.width as f32, thickness)),
        DockPosition::Left => (Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM, (thickness, output.height as f32)),
        DockPosition::Right => (Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM, (thickness, output.height as f32)),
    }
}

fn surface_key(
    d: &DockConfig,
    seat: Seat,
    thickness: f32,
    output: &mandara_core::OutputGeometry,
    display: Option<gpui::DisplayId>,
) -> (Anchor, (f32, f32), SurfaceKey) {
    let (anchor, sz) = surface_layout(d, output, thickness);
    let key = SurfaceKey {
        position: d.position,
        overlay: d.overlay,
        seat,
        thickness: thickness as i32,
        display,
        size: (sz.0.round() as i32, sz.1.round() as i32),
    };
    (anchor, sz, key)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ExistingSurfaceAction {
    /// (On another seat, perhaps.)
    Keep { origin: (f32, f32) },
    Close,
}

fn classify_existing_surface(
    alive: bool,
    current_key: &SurfaceKey,
    target: Option<(&mandara_core::OutputGeometry, Option<gpui::DisplayId>)>,
    d: &DockConfig,
    seat: Seat,
    thickness: f32,
) -> Option<ExistingSurfaceAction> {
    if !alive {
        return None;
    }
    let Some((output, display)) = target.filter(|(o, _)| o.has_size()) else {
        return Some(ExistingSurfaceAction::Close);
    };
    let (_, _, want_key) = surface_key(d, seat, thickness, output, display);
    if want_key == (SurfaceKey { seat, ..current_key.clone() }) {
        Some(ExistingSurfaceAction::Keep { origin: (output.x as f32, output.y as f32) })
    } else {
        Some(ExistingSurfaceAction::Close)
    }
}

/// Where a dock that shares the bar's edge stands: those who keep its room
/// follow this.
#[derive(Default)]
struct InlineFallbacks {
    /// Outputs where it found too little room, and stands above the bar.
    fell_back: std::collections::BTreeSet<String>,
    /// Outputs whose bar has nothing between its pills any more.
    clear: std::collections::BTreeSet<String>,
}
impl Global for InlineFallbacks {}

/// Who keeps windows clear of the dock on one output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockRoom {
    /// The dock itself; also where there is none.
    #[default]
    Own,
    /// The strip of the bar whose pills it sits between.
    BetweenPills,
    /// The strip of the bar on its edge: the dock comes after the bar.
    AfterBar,
}

/// Who keeps the dock's room on `monitor`.
pub(crate) fn room_on(cfg: &mandara_config::ShellConfig, monitor: &str, cx: &App) -> DockRoom {
    if !cfg.dock_enabled() || !crate::outputs::with_geometries(cx, |all| all.iter().position(|o| o.name == monitor)).is_some_and(|index| cfg.dock_on_output(monitor, index)) {
        return DockRoom::Own;
    }
    room_for(cfg, monitor, inline_active_for(cfg, monitor, cx))
}

/// [`room_on`] an output the dock shows on; `between_pills`: it sits there,
/// not just may ([`inline_active_for`]). Until then it stands above the bar,
/// with its room.
fn room_for(cfg: &mandara_config::ShellConfig, monitor: &str, between_pills: bool) -> DockRoom {
    if between_pills {
        return DockRoom::BetweenPills;
    }
    let reserves = cfg.dock.reserve_space && cfg.dock.auto_hide == DockAutoHide::Never;
    // A hidden bar counts: hiding it then only moves the dock.
    let bar = || cfg.bars_on_output(monitor).any(|(_, bar)| bar.position == BarPosition::Bottom);
    if reserves && cfg.dock_position() == DockPosition::Bottom && bar() { DockRoom::AfterBar } else { DockRoom::Own }
}

/// Calls `f` when a dock moves above the bar, back between its pills, or to
/// another output because one came or went.
pub(crate) fn observe_inline_fallback<V: 'static>(cx: &mut Context<V>, f: impl Fn(&mut V, &mut Context<V>) + Clone + 'static) -> gpui::Subscription {
    let moved = f.clone();
    gpui::Subscription::join(
        cx.observe_global::<InlineFallbacks>(move |view, cx| moved(view, cx)),
        cx.observe_global::<crate::overlays::Outputs>(move |view, cx| f(view, cx)),
    )
}

/// [`observe_inline_fallback`] for the whole app.
pub(crate) fn on_inline_fallback(cx: &mut App, f: impl FnMut(&mut App) + 'static) -> gpui::Subscription {
    cx.observe_global::<InlineFallbacks>(f)
}

pub(crate) fn is_inline_fallback(monitor: &str, cx: &App) -> bool {
    cx.try_global::<InlineFallbacks>().is_some_and(|f| f.fell_back.contains(monitor))
}

fn set_inline_fallback(monitor: &str, fallback: bool, cx: &mut App) {
    if is_inline_fallback(monitor, cx) == fallback {
        return;
    }
    let set = &mut cx.default_global::<InlineFallbacks>().fell_back;
    if fallback {
        set.insert(monitor.to_string());
    } else {
        set.remove(monitor);
    }
}

fn inline_active_for(cfg: &mandara_config::ShellConfig, monitor: &str, cx: &App) -> bool {
    cfg.dock_can_share_bar_edge(Some(monitor))
        && crate::bar::gaps::inline_span(monitor, cx).is_some_and(|s| s.center_empty)
        && !is_inline_fallback(monitor, cx)
}

/// Called by the bar when an output's pill gap changes so the dock re-fits or
/// reopens between the pills without waiting for another event.
pub fn notify_inline_span(monitor: &str, cx: &mut App) {
    // The strip, cards and panels hear of it once the dock may move in, or
    // has to move out, not of every step of a pill.
    let clear = crate::bar::gaps::inline_span(monitor, cx).is_some_and(|s| s.center_empty);
    let moves = clear != cx.try_global::<InlineFallbacks>().is_some_and(|f| f.clear.contains(monitor));
    if moves {
        let set = &mut cx.default_global::<InlineFallbacks>().clear;
        if clear {
            set.insert(monitor.to_string());
        } else {
            set.remove(monitor);
        }
    }
    if let Some(docks) = cx.try_global::<Docks>() {
        let handles: smallvec::SmallVec<[_; 2]> = docks.0.iter().filter(|(n, ..)| n == monitor).map(|(_, _, h)| *h).collect();
        for h in handles {
            let _ = h.update(cx, |_, _, cx| cx.notify());
        }
    }
    if moves {
        reconcile(cx);
    }
}

#[derive(Default)]
struct Docks(Vec<(String, SurfaceKey, WindowHandle<DockView>)>);
impl Global for Docks {}

fn alive<V: 'static>(h: &WindowHandle<V>, cx: &App) -> bool {
    cx.windows().iter().any(|w: &AnyWindowHandle| w.window_id() == h.window_id())
}

/// Whether the dock stays shown because the launcher is open above it
/// (the launcher's bottom drawer floats over a bottom dock; see
/// `launcher_place::for_config`).
pub fn stays_out_for_launcher(cfg: &DockConfig, launcher_open: bool) -> bool {
    launcher_open && cfg.position == DockPosition::Bottom
}

/// Lets go of the stacks' folders once the last dock is gone, one sliding out
/// included: it draws them until then.
fn release_stacks(cx: &mut App) {
    if !cx.windows().iter().any(|w| w.downcast::<DockView>().is_some()) {
        stacks::release(cx);
    }
}

/// How far the strip of the bars at each output's bottom edge keeps a dock
/// off it, as it told the compositor.
#[derive(Default)]
struct Strips(HashMap<String, f32>);
impl Global for Strips {}

/// The strip at the bottom of `monitor` now reserves `room` besides the
/// dock's own: the dock there stands that far off the edge from now on.
pub(crate) fn stand_off(monitor: &str, room: f32, cx: &mut App) {
    cx.default_global::<Strips>().0.insert(monitor.to_owned(), room);
    let dock = cx.try_global::<Docks>().and_then(|docks| docks.0.iter().find(|(name, ..)| name == monitor).map(|(_, _, h)| *h));
    if let Some(dock) = dock {
        cx.defer(move |cx| {
            let _ = dock.update(cx, |v, window, cx| v.take_seat(v.seat, window, cx));
        });
    }
}

/// The strips of `monitor` are gone: what comes to its bottom edge next says
/// anew how far it keeps a dock off it.
pub(crate) fn strips_gone(monitor: &str, cx: &mut App) {
    if cx.has_global::<Strips>() {
        cx.global_mut::<Strips>().0.remove(monitor);
    }
}

/// Opens / closes / reopens dock surfaces to match the config and active
/// outputs. A dock that opens is shown for a moment whatever its hiding
/// mode, so switching it on (Studio, Plugins, `mandara msg dock on`) always
/// visibly works.
fn reconcile(cx: &mut App) {
    let cfg = config(cx).read(cx).snapshot();
    let enabled = cx.global::<PluginRegistry>().is_enabled(ID, &cfg.plugins);
    if !enabled && cx.try_global::<Docks>().is_none_or(|d| d.0.is_empty()) {
        if !cx.has_global::<Docks>() {
            cx.set_global(Docks::default());
        }
        return;
    }
    let d = cfg.dock_sanitized();
    let thickness = surface_thickness(&d);
    let all: Vec<_> = outputs(cx).into_iter().filter(|o| o.has_size()).collect();
    let names: Vec<String> = all.iter().map(|o| o.name.clone()).collect();
    let mut docks = std::mem::take(&mut cx.default_global::<Docks>().0);
    docks.retain_mut(|(name, k, h)| {
        let target = all.iter().find(|o| o.name == *name).map(|o| (o, crate::outputs::display_for(&o.name, cx)));
        let seat = Seat::of(&d, room_on(&cfg, name, cx), inline_active_for(&cfg, name, cx));
        match classify_existing_surface(alive(h, cx), k, target, &d, seat, thickness) {
            Some(ExistingSurfaceAction::Keep { origin }) => {
                k.seat = seat;
                let _ = h.update(cx, |v, window, cx| {
                    if v.origin != origin {
                        v.origin = origin;
                        cx.notify();
                    }
                    v.take_seat(seat, window, cx);
                });
                true
            }
            Some(ExistingSurfaceAction::Close) => {
                previews::close_on(name, cx);
                // (To another edge: out here while it comes in there.)
                let moves = k.position != d.position && names.contains(name);
                let _ = h.update(cx, |v, window, cx| if moves { v.bow_out(window, cx) } else { window.remove_window() });
                false
            }
            None => false,
        }
    });
    let open: Vec<String> = docks.iter().map(|(n, ..)| n.clone()).collect();
    let (to_open, to_close) = model::plan_surfaces(&cfg, enabled, &names, &open);
    docks.retain(|(name, _, h)| {
        let close = to_close.contains(name);
        if close {
            previews::close_on(name, cx);
            let there = names.contains(name);
            let _ = h.update(cx, |v, window, cx| if there { v.bow_out(window, cx) } else { window.remove_window() });
        }
        !close
    });
    for name in to_open {
        let Some(o) = all.iter().find(|o| o.name == name) else { continue };
        let display = crate::outputs::display_for(&o.name, cx);
        let seat = Seat::of(&d, room_on(&cfg, &o.name, cx), inline_active_for(&cfg, &o.name, cx));
        let (anchor, sz, key) = surface_key(&d, seat, thickness, o, display);
        let layer = if d.overlay { Layer::Overlay } else { Layer::Top };
        // Sharing the bottom bar's row ignores its exclusion strip (-1); otherwise
        // a zone of 0 keeps clear of other surfaces' zones (a bottom bar).
        let mut options = layer_options(SurfaceRole::Dock, layer, anchor, sz, Some(seat.zone as f32), KeyboardInteractivity::None, display);
        if let WindowKind::LayerShell(shell) = &mut options.kind {
            shell.margin = Some((px(0.0), px(0.0), px(seat.margin as f32), px(0.0)));
        }
        let n = o.name.clone();
        let origin = (o.x as f32, o.y as f32);
        let seated = move |n, cx: &mut Context<DockView>| {
            let mut view = DockView::new(n, origin, true, cx);
            view.stands = view.stands_off(cx);
            (view.seat, view.margin) = (seat, seat.margin);
            view
        };
        match cx.open_window(options, move |_, cx| cx.new(|cx| seated(n, cx))) {
            Ok(h) => {
                tracing::info!("dock: shown on {}", o.name);
                docks.push((o.name.clone(), key, h));
            }
            Err(err) => tracing::error!("dock surface: {err:#}"),
        }
    }
    if docks.is_empty() {
        cx.defer(release_stacks);
    }
    // The bars make no more room for a dock that is gone.
    let gone = crate::bar::gaps::drop_dock_widths(|monitor| docks.iter().any(|(name, ..)| name == monitor), cx);
    cx.set_global(Docks(docks));
    for monitor in gone {
        if let Some(view) = crate::floating::shell_view(&monitor, cx) {
            view.update(cx, |_, cx| cx.notify());
        }
    }
}

/// Starts the dock (when enabled) and follows the config and outputs.
pub fn init(cx: &mut App) {
    // Clean up pins written by older builds (once).
    if config(cx).read(cx).get().dock.clone().normalize_pins() {
        update_config(cx, |c| {
            c.dock.normalize_pins();
        });
    }
    install::wire_installer(cx);
    // Window / app tracking scans every `.desktop` file (and resolves its
    // icon). The dock is opt-in: a default install must not pay that on the
    // UI thread before the bar paints. Start tracking the first time the
    // dock is on, then keep it for the life of the shell.
    let tracking = Rc::new(Cell::new(false));
    let ensure_tracking = {
        let tracking = tracking.clone();
        Rc::new(move |cx: &mut App| {
            if should_start_tracking(true, tracking.get()) {
                tracking.set(true);
                track_windows(cx);
            }
        })
    };
    let enabled = cx.global::<PluginRegistry>().is_enabled(ID, &config(cx).read(cx).get().plugins);
    if enabled {
        ensure_tracking(cx);
    }
    reconcile(cx);
    let mut last = config(cx).read(cx).snapshot();
    cx.observe(&config(cx), move |store, cx| {
        let next = store.read(cx).snapshot();
        if next.dock != last.dock || next.plugins != last.plugins || next.displays != last.displays || next.bars != last.bars || next.side_bars != last.side_bars {
            if cx.global::<PluginRegistry>().is_enabled(ID, &next.plugins) {
                ensure_tracking(cx);
            }
            last = next;
            reconcile(cx);
        }
    })
    .detach();
    cx.observe_global::<crate::overlays::Outputs>(reconcile).detach();
}

fn each_dock(cx: &mut App, f: impl Fn(&mut DockView, &mut Context<DockView>)) -> usize {
    let docks: Vec<WindowHandle<DockView>> = cx.try_global::<Docks>().map(|d| d.0.iter().map(|(_, _, h)| *h).collect()).unwrap_or_default();
    let mut n = 0;
    for h in docks {
        if h.update(cx, |v, _, cx| f(v, cx)).is_ok() {
            n += 1;
        }
    }
    n
}

/// Resolves an app named on the command line to a desktop id: a pinned
/// app's id or name, an installed app's exact id or name, then (only with
/// `fuzzy`, for pinning) the best name match. Unpinning never guesses.
fn resolve_app(name: &str, pinned: &[String], fuzzy: bool) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(t("Name an app (desktop id or name)").to_string());
    }
    // The launcher button: `@launcher`, or `launcher` unless an app goes
    // by that name.
    let launcher = mandara_config::dock::LAUNCHER_PIN;
    if name.eq_ignore_ascii_case(launcher) {
        return Ok(launcher.to_string());
    }
    let apps = crate::apps::discover();
    if name.eq_ignore_ascii_case(&launcher[1..]) && !apps.iter().any(|x| x.id.eq_ignore_ascii_case(name) || x.name.eq_ignore_ascii_case(name)) {
        return Ok(launcher.to_string());
    }
    let id = mandara_config::dock::pin_id(name);
    let by_name = |n: &str| apps.iter().find(|x| x.name.eq_ignore_ascii_case(n)).map(|x| x.id.clone());
    // An exact saved pin first: a legacy match must not shadow it.
    if let Some(p) = pinned.iter().find(|p| p.eq_ignore_ascii_case(&id)).or_else(|| pinned.iter().find(|p| mandara_config::dock::pin_matches(p, &id) || by_name(name).is_some_and(|i| i.eq_ignore_ascii_case(p)))) {
        return Ok(p.clone());
    }
    // A file name whose id has only two segments keeps `.desktop` in
    // `pin_id`; the installed catalog says which form is real.
    let file_stem = name.trim().strip_suffix(".desktop");
    if let Some(x) = apps.iter().find(|x| x.id.eq_ignore_ascii_case(&id)).or_else(|| apps.iter().find(|x| file_stem.is_some_and(|s| x.id.eq_ignore_ascii_case(s)))) {
        return Ok(x.id.clone());
    }
    if let Some(i) = by_name(name) {
        return Ok(i);
    }
    if fuzzy && let Some(&i) = picker::rank_apps(&apps, name).first() {
        return Ok(apps[i].id.clone());
    }
    Ok(id)
}

fn status_json(cx: &mut App) -> serde_json::Value {
    let snapshot = config(cx).read(cx).snapshot();
    let cfg = snapshot.dock_sanitized();
    let windows = crate::windows::init(cx);
    let apps = crate::apps::discover();
    let s = cx.default_global::<Shared>();
    let (linger, running_order, recent, installs) = (s.linger.clone(), s.running_order.clone(), s.recent.clone(), s.installs.clone());
    let media = crate::cards::MediaPresence::of(cx).active;
    let list = model::items(&model::Inputs { cfg: &cfg, windows: windows.read(cx).list(), apps: &apps, monitor: "", linger: &linger, running_order: &running_order, recent: &recent, installing: &installs, media });
    let enabled = cx.global::<PluginRegistry>().is_enabled(ID, &snapshot.plugins);
    json!({
        "enabled": enabled,
        "surfaces": cx.try_global::<Docks>().map(|d| d.0.iter().filter(|(_, _, h)| alive(h, cx)).map(|(n, ..)| n.clone()).collect::<Vec<_>>()).unwrap_or_default(),
        "auto_hide": cfg.auto_hide,
        "icon_size": cfg.icon_size,
        "magnification": cfg.magnification,
        "magnify": cfg.magnify,
        "spring_feel": cfg.spring_feel,
        "click_behavior": cfg.click_behavior,
        "middle_click": cfg.middle_click,
        "auto_squircle": cfg.auto_squircle,
        "pinned": cfg.pinned,
        "items": list.iter().filter(|i| i.is_app()).map(|i| json!({ "app": i.key, "name": i.name, "pinned": i.pinned, "recent": i.recent, "windows": i.windows.iter().map(|w| w.id).collect::<Vec<_>>() })).collect::<Vec<_>>(),
        "stacks": cfg.stacks.iter().map(|st| json!({ "path": st.path, "view": st.view, "sort": st.sort })).collect::<Vec<_>>(),
        "trash": cfg.trash,
    })
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Dock"), tk("A macOS-style dock: pinned, running and recent apps, stacks and the Trash, with magnification and auto-hide"), None).opt_in(), |_, _, _| PluginInstance::empty());
    r.command(
        ID,
        CommandSpec::new("dock", tk("Turn the dock on or off, or reveal a hidden one for a few seconds"), |a, cx| {
            let action = a.str(0)?;
            match action {
                "on" | "off" => {
                    let on = action == "on";
                    let how = if on { crate::plugins::lifecycle::Action::Enable } else { crate::plugins::lifecycle::Action::Disable };
                    crate::plugins::lifecycle::apply(ID, how, cx)?;
                    Ok(json!({ "enabled": on }))
                }
                _ => {
                    let until = Instant::now() + SHOW_FOR;
                    let n = each_dock(cx, move |v, cx| {
                        v.shown_until = Some(until);
                        cx.notify();
                    });
                    Ok(json!({ "revealed": n }))
                }
            }
        })
        .arg(ArgSpec::required("action", ArgKind::Enum, tk("on, off or show")).choices(&["on", "off", "show"]))
        // Turns the dock plugin itself on.
        .works_when_off(),
    );
    for (path, summary, how) in [("dock pin", tk("Keep an app in the dock (desktop id or name)"), 0u8), ("dock unpin", tk("Remove an app from the dock"), 1), ("dock toggle-pin", tk("Keep in Dock on / off for an app"), 2)] {
        r.command(
            ID,
            CommandSpec::new(path, summary, move |a, cx| {
                let pinned = config(cx).read(cx).get().dock.pinned.clone();
                let id = resolve_app(&a.rest(0), &pinned, how == 0)?;
                let out = id.clone();
                let mut pinned = false;
                update_config(cx, |c| {
                    pinned = match how {
                        0 => {
                            c.dock.pin(&id);
                            true
                        }
                        1 => {
                            c.dock.unpin(&id);
                            false
                        }
                        _ => c.dock.toggle_pin(&id),
                    };
                });
                if !pinned && id != mandara_config::dock::LAUNCHER_PIN {
                    linger(&id, cx);
                }
                Ok(json!({ "app": out, "pinned": pinned, "dock": config(cx).read(cx).get().dock.pinned }))
            })
            .arg(ArgSpec::required("app", ArgKind::String, tk("desktop id or app name")))
            .example("dock pin firefox")
            // Pins are config: set them up before turning the dock on.
            .works_when_off(),
        );
    }
    r.command(
        ID,
        CommandSpec::new("dock move", tk("Move a pinned app to a position (0 = first)"), |a, cx| {
            let pinned = config(cx).read(cx).get().dock.pinned.clone();
            let id = resolve_app(a.str(0)?, &pinned, false)?;
            let to = a.int(1)?.max(0) as usize;
            let mut moved = false;
            update_config(cx, |c| moved = c.dock.is_pinned(&id) && c.dock.pin_at(&id, to));
            Ok(json!({ "app": id, "moved": moved, "dock": config(cx).read(cx).get().dock.pinned }))
        })
        .arg(ArgSpec::required("app", ArgKind::String, tk("desktop id or app name")))
        .arg(ArgSpec::required("index", ArgKind::Integer, tk("new position, 0 = first")))
        .example("dock move launcher 2")
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new("dock add", tk("Open the app picker over the dock to add apps by searching"), |_, cx| {
            let monitor = cx.try_global::<Docks>().and_then(|d| d.0.first().map(|(n, ..)| n.clone())).unwrap_or_default();
            picker::open(&monitor, cx);
            Ok(json!({ "open": true }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new("dock stack", tk("Stacks on the dock's right side: list, add or remove a folder"), |a, cx| {
            let action = a.str(0)?;
            let folder = a.rest(1);
            let mut changed = false;
            match action {
                "add" => {
                    if folder.trim().is_empty() {
                        return Err(t("Name a folder, e.g. ~/Documents").to_string());
                    }
                    update_config(cx, |c| changed = c.dock.add_stack(&folder));
                }
                "remove" => update_config(cx, |c| changed = c.dock.remove_stack(&folder)),
                "close" => return Ok(json!({ "closed": stacks::close_popover(cx) })),
                "open" => {
                    let cfg = config(cx).read(cx).get().dock.clone();
                    let i = stacks::find_stack(&cfg.stacks, &folder).ok_or_else(|| tf("No stack named “{name}” (see `mandara msg dock stack list`)", &[("name", &folder)]))?;
                    let Some((monitor, anchor)) = item_anchor(&format!("@stack-{i}"), cx) else {
                        return Err(t("The dock isn't showing").to_string());
                    };
                    if !stacks::popover_open(i, cx) {
                        stacks::open_popover(i, &monitor, anchor, cx);
                    }
                    return Ok(json!({ "open": cfg.stacks[i].path, "index": i, "monitor": monitor }));
                }
                _ => {}
            }
            let cfg = config(cx).read(cx).get().dock.clone();
            Ok(json!({ "changed": changed, "stacks": cfg.stacks.iter().map(|s| json!({ "path": s.path, "view": s.view, "sort": s.sort, "display": s.display })).collect::<Vec<_>>() }))
        })
        .arg(ArgSpec::required("action", ArgKind::Enum, tk("list, add, remove, open or close")).choices(&["list", "add", "remove", "open", "close"]))
        .arg(ArgSpec::optional("folder", ArgKind::String, tk("folder path, name or index")))
        .example("dock stack add ~/Documents")
        .example("dock stack open Downloads")
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new("dock applications", tk("The Applications folder: open or close its grid of apps"), |a, cx| {
            let action = a.get(0).unwrap_or("open");
            if action == "close" {
                return Ok(json!({ "closed": applications::close(cx) }));
            }
            if !config(cx).read(cx).get().dock.applications.enabled {
                return Err(t("The Applications folder is off (Studio → Dock → Applications folder)").to_string());
            }
            let Some((monitor, anchor)) = item_anchor("@applications", cx) else {
                return Err(t("The dock isn't showing").to_string());
            };
            if action == "toggle" {
                applications::toggle(&monitor, anchor, cx);
            } else if !applications::is_open(cx) {
                applications::open(&monitor, anchor, cx);
            }
            Ok(json!({ "open": applications::is_open(cx), "monitor": monitor }))
        })
        .arg(ArgSpec::optional("action", ArgKind::Enum, tk("open, close or toggle")).choices(&["open", "close", "toggle"]))
        .example("dock applications open"),
    );
    r.command(
        ID,
        CommandSpec::new_output("dock trash", tk("The Trash: count its items, or empty it (asks for --yes)"), |a, cx| {
            let action = a.get(0).unwrap_or("status");
            if action == "empty" {
                if a.get(1) != Some("--yes") {
                    return Err(tf("Emptying the Trash deletes {n} items for good; run `mandara msg dock trash empty --yes` to confirm", &[("n", &stacks::trash_count(cx))]));
                }
                let emptied = stacks::empty_trash(cx);
                let (tx, rx) = async_channel::bounded(1);
                cx.spawn(async move |_| {
                    if let Ok(result) = emptied.recv().await {
                        let _ = tx.try_send(result.map(|n| json!({ "emptied": n }).to_string()));
                    }
                })
                .detach();
                return Ok(rx.into());
            }
            Ok(json!({ "items": stacks::trash_count(cx), "path": stacks::trash_dir() }).into())
        })
        .arg(ArgSpec::optional("action", ArgKind::Enum, tk("status or empty")).choices(&["status", "empty"]))
        .arg(ArgSpec::optional("confirm", ArgKind::String, tk("--yes to really empty it")))
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new("dock status", tk("Dock items: pinned, running and recent apps with their windows, stacks"), |_, cx| Ok(status_json(cx)))
            // Diagnoses a dock that doesn't show.
            .works_when_off(),
    );
}

/// A playback restriction uses the existing media snapshot; no audio polling.
fn bounce_allowed(only_music: bool, playing: bool) -> bool { !only_music || playing }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_updates_follow_slots_and_badges_without_following_unrelated_services() {
        use crate::hub::{Domains, Hub};
        let mut hub = Hub::default();
        let before = hub.revision(HUB_SOURCES);
        hub.mark_changed(Domains::NETWORK.union(Domains::BLUETOOTH).union(Domains::AUDIO)
            .union(Domains::CLIPBOARD).union(Domains::WEATHER).union(Domains::KEYBOARD).union(Domains::PRIVACY));
        assert_eq!(hub.revision(HUB_SOURCES), before);
        for source in [Domains::MEDIA, Domains::NOTIFICATIONS, Domains::CLIENTS, Domains::NAVIGATION, Domains::FOCUS] {
            let before = hub.revision(HUB_SOURCES);
            hub.mark_changed(source);
            assert_ne!(hub.revision(HUB_SOURCES), before);
        }
    }

    #[test]
    fn dock_tracking_waits_until_the_dock_is_on() {
        // Kept at the bottom of this file: a mid-file `#[cfg(test)]` would
        // truncate Studio's settings-audit source scan and hide real readers.
        assert!(!should_start_tracking(false, false));
        assert!(should_start_tracking(true, false));
        assert!(!should_start_tracking(true, true));
        assert!(!should_start_tracking(false, true));
    }

    #[test]
    fn music_only_bounces_stop_when_playback_stops_without_changing_the_default() {
        assert!(bounce_allowed(false, false));
        assert!(bounce_allowed(false, true));
        assert!(bounce_allowed(true, true));
        assert!(!bounce_allowed(true, false));
        assert!(!mandara_config::dock::DockConfig::default().bounce_only_music);
    }

    #[test]
    fn a_bottom_dock_stays_out_under_the_launcher() {
        let bottom = DockConfig::default();
        assert_eq!(bottom.position, DockPosition::Bottom);
        assert!(stays_out_for_launcher(&bottom, true));
        assert!(!stays_out_for_launcher(&bottom, false));
        let side = DockConfig { position: DockPosition::Left, ..DockConfig::default() };
        assert!(!stays_out_for_launcher(&side, true), "a side dock isn't under the drawer");
    }

    #[test]
    fn config_and_registry_agree_on_the_dock() {
        // `ShellConfig::dock_enabled` (used where no registry exists, e.g.
        // Studio) must match the plugin registry's opt-in rule.
        let mut registry = PluginRegistry::default();
        register(&mut registry);
        let mut cfg = mandara_config::ShellConfig::default();
        for (enabled, disabled) in [(false, false), (true, false), (true, true), (false, true)] {
            cfg.plugins.enabled.retain(|p| p != ID);
            cfg.plugins.disabled.retain(|p| p != ID);
            if enabled {
                cfg.plugins.enabled.push(ID.into());
            }
            if disabled {
                cfg.plugins.disabled.push(ID.into());
            }
            assert_eq!(registry.is_enabled(ID, &cfg.plugins), cfg.dock_enabled(), "enabled={enabled} disabled={disabled}");
        }
        assert_eq!(ID, mandara_config::workflow::DOCK_PLUGIN_ID);
    }

    #[test]
    fn dock_commands_that_must_work_while_off() {
        let mut registry = PluginRegistry::default();
        register(&mut registry);
        for path in ["dock", "dock status", "dock pin", "dock unpin", "dock toggle-pin", "dock stack", "dock move"] {
            let spec = registry.commands.all().iter().find(|s| s.path == path).unwrap_or_else(|| panic!("{path}"));
            assert!(spec.works_when_off, "{path}");
        }
    }

    #[test]
    fn dragged_icons_and_poofs_stay_inside_the_surface() {
        let s = (2560.0, 126.0);
        assert_eq!(clamp_into(DockPosition::Bottom, s, (100.0, -80.0), 48.0, 30.0), (100.0, 30.0), "dragged above the surface: pinned under its label");
        assert_eq!(clamp_into(DockPosition::Bottom, s, (3000.0, 50.0), 48.0, 30.0), (2512.0, 50.0));
        assert_eq!(clamp_into(DockPosition::Left, (126.0, 1440.0), (400.0, 10.0), 48.0, 30.0), (48.0, 10.0));
        assert_eq!(clamp_into(DockPosition::Right, (126.0, 1440.0), (-50.0, 10.0), 48.0, 30.0), (30.0, 10.0));
    }

    #[test]
    fn the_surface_has_room_for_magnified_and_bouncing_icons() {
        let d = DockConfig::default();
        let band = d.icon_size + d.padding * 2.0 + d.margin;
        assert!(surface_thickness(&d) >= band + d.icon_size * (d.magnify - 1.0) + TOOLTIP_SPACE - 1.0);
        let still = DockConfig { magnification: false, ..d.clone() };
        assert!(surface_thickness(&still) >= band + d.icon_size * model::HOP_FRAC, "bounces fit without magnification");
        // Dragging an icon away crosses the remove line inside the surface.
        assert!(surface_thickness(&d) > band + REMOVE_LIFT_PX);
        // A pulse on a fully magnified icon (grown about its centre) and an
        // arriving icon's pop stay inside too.
        let top = d.margin + d.padding + d.icon_size * d.magnify * (1.0 + model::PULSE_AMP.max(model::ARRIVE_OVERSHOOT));
        assert!(surface_thickness(&d) >= top, "{top}");
    }

    /// Steps `spring` at 60 Hz for `secs`, checking every value.
    fn run(spring: &mut SpringValue<f32>, secs: f32, mut check: impl FnMut(f32)) {
        let profile = mandara_core::spring::MotionProfile::default();
        for _ in 0..(secs * 60.0) as usize {
            spring.step_in(1.0 / 60.0, &profile);
            check(spring.value());
        }
    }

    #[test]
    fn arriving_and_leaving_icons_settle_inside_their_bounds() {
        // Arriving: pops past its size a little, then rests at exactly 1.
        let mut s = SlotMotion::new(0.0, 0.0, 0);
        s.presence.set_target(1.0);
        run(&mut s.presence, 1.5, |v| assert!((0.0..=1.0 + model::ARRIVE_OVERSHOOT).contains(&v), "{v}"));
        assert!(!s.presence.is_animating() && s.presence.value() == 1.0);
        // Leaving: lands on nothing and never swings back out (no negative size).
        s.presence.set_exit_target(0.0);
        run(&mut s.presence, LEAVE_MAX.as_secs_f32(), |v| assert!(v >= 0.0, "{v}"));
        assert!(s.presence.value() <= PRESENCE_EPSILON, "gone well before the linger bound");
        // The gliding (Fade) spring never overshoots.
        s.presence.set_config(GLIDE_SPRING);
        s.presence.set_target(1.0);
        run(&mut s.presence, 1.5, |v| assert!(v <= 1.0 + 1e-4, "{v}"));
        // Indicator marks never overshoot their count: no stray extra dot.
        s.marks.set_target(MAX_DOTS as f32);
        run(&mut s.marks, 1.5, |v| assert!(v <= MAX_DOTS as f32 + 1e-3, "{v}"));
        assert_eq!(s.marks.value(), MAX_DOTS as f32);
        // A reordered icon slides back to its slot.
        s.shift.snap_to(-120.0);
        s.shift.set_target(0.0);
        run(&mut s.shift, 1.5, |v| assert!(v.abs() <= 130.0, "{v}"));
        assert_eq!(s.shift.value(), 0.0);
    }

    #[test]
    fn crisp_magnify_spring_settles_within_a_few_frames() {
        let (k, c) = mandara_config::dock::DockSpringFeel::Crisp.magnify();
        let mut s = SpringValue::new(1.0, SpringConfig::new(k, c, 1.0)).with_rest_epsilon(SCALE_EPSILON);
        s.set_target(1.55);
        let profile = mandara_core::spring::MotionProfile::default();
        // 144 Hz steps: Crisp must settle inside ~130 ms (Apple-grade snappiness).
        const DT: f32 = 1.0 / 144.0;
        let mut frames = 0usize;
        while s.step_in(DT, &profile) {
            frames += 1;
            assert!((frames as f32) * DT <= 0.13, "crisp magnify settle {frames} frames ≈ {} ms", (frames as f32) * DT * 1000.0);
        }
        assert!((s.value() - 1.55).abs() <= SCALE_EPSILON);
        assert!(!s.step_in(DT, &profile), "idle: no further animation");
        let mut off = SlotMotion::new(1.0, 0.0, 0);
        off.apply_feel(mandara_config::dock::DockSpringFeel::Off);
        off.scale.set_target(1.4);
        assert_eq!(off.scale.value(), 1.4);
        assert!(!off.scale.step(DT));
    }

    #[test]
    fn reduced_motion_applies_every_dock_change_at_once() {
        let mut s = SlotMotion::new(0.0, 0.0, 0);
        for spring in [&mut s.presence, &mut s.marks, &mut s.shift] {
            spring.set_instant(true);
            spring.set_target(2.0);
            assert_eq!(spring.value(), 2.0);
            assert!(!spring.step(1.0 / 60.0), "no frames needed");
        }
        // Speed zero (`motion.surfaces.dock = 0`) does the same to springs.
        let mut moving = SlotMotion::new(0.0, 0.0, 0);
        moving.presence.set_target(1.0);
        let _scope = mandara_core::spring::MotionScope::new(0.0);
        assert!(!moving.presence.step(1.0 / 60.0) && moving.presence.value() == 1.0);
        assert_eq!(mandara_core::spring::surface_speed(), 0.0, "and stills time-driven feedback");
    }

    #[test]
    fn slot_state_stays_small() {
        // Retained per icon while it shows: five springs (the fifth is the
        // hover, measured at 360 bytes in all) and a clock.
        assert!(std::mem::size_of::<SlotMotion>() <= 368, "{}", std::mem::size_of::<SlotMotion>());
        assert!(std::mem::size_of::<Frame>() <= 64, "{}", std::mem::size_of::<Frame>());
    }

    /// The hover, the material and the grain never change the surface's
    /// size (a resized layer surface is reopened, and jitters).
    #[test]
    fn looks_never_resize_the_surface() {
        let base = DockConfig::default();
        let styled = DockConfig {
            material: mandara_config::dock::DockMaterial::Liquid,
            grain: mandara_config::grain::Grain::with_style(mandara_config::grain::GrainStyle::Film),
            motion: mandara_config::dock::DockMotion { hover: HoverMotion::Lift, ..base.motion },
            hover_lift: mandara_config::dock::ranges::HOVER_LIFT.max,
            indicator: DockIndicator::Glow,
            ..base.clone()
        };
        assert_eq!(surface_thickness(&base), surface_thickness(&styled));
        // The highest lift stays inside the room kept above the icons.
        const { assert!(mandara_config::dock::ranges::HOVER_LIFT.max < TOOLTIP_SPACE) };
        assert_eq!(hover_lift(&styled), mandara_config::dock::ranges::HOVER_LIFT.max);
        assert_eq!(hover_lift(&base), 0.0, "no lift without the Lift hover");
    }

    /// Rectangles land on the device pixel grid with their size kept square
    /// and a hairline never vanishing.
    #[test]
    fn snapping_keeps_squares_and_hairlines() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (x, y, w, h) = snap((10.37, 4.81, 48.4, 48.4), scale);
            for v in [x, y, w, h] {
                assert!(((v * scale) - (v * scale).round()).abs() < 1e-4, "{v} @{scale}");
            }
            assert_eq!(w, h, "a square stays square @{scale}");
            let (_, _, line, _) = snap((0.0, 0.0, 0.2, 10.0), scale);
            assert!(line >= 1.0 / scale - 1e-6, "a hairline stays visible @{scale}");
        }
        assert_eq!(snap((0.0, 0.0, 0.0, 5.0), 1.5).2, 0.0, "nothing stays nothing");
    }

    #[test]
    fn hover_springs_rest_when_nothing_moves() {
        let mut slot = SlotMotion::new(1.0, 0.0, 0);
        assert!(!slot.hover.step(1.0 / 60.0), "idle: no frames");
        slot.hover.set_target(1.0);
        let mut frames = 0;
        while slot.hover.step(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 120, "settles");
        }
        assert!((slot.hover.value() - 1.0).abs() <= HOVER_EPSILON);
    }

    /// Whichever of the two opens last, the dock stands after the bar: one
    /// strip reserves both, and the dock steps back by its own part of it.
    #[test]
    fn a_dock_on_the_bars_edge_stands_after_the_bar() {
        use mandara_config::{BarLayout, ShellConfig};
        let mut cfg = ShellConfig::default();
        cfg.dock.position = DockPosition::Bottom;
        cfg.dock.reserve_space = true;
        cfg.dock.auto_hide = DockAutoHide::Never;
        cfg.bar_mut().position = BarPosition::Top;
        assert_eq!(room_for(&cfg, "DP-1", false), DockRoom::Own, "another edge");
        cfg.bar_mut().position = BarPosition::Bottom;
        assert_eq!(room_for(&cfg, "DP-1", false), DockRoom::AfterBar);

        let band = cfg.dock_sanitized().reserved().unwrap();
        let seat = |room, between| Seat::of(&cfg.dock_sanitized(), room, between);
        assert_eq!(seat(DockRoom::Own, false), Seat { zone: band as i32, margin: 0 });
        let after = seat(DockRoom::AfterBar, false);
        assert_eq!(after, Seat { zone: 0, margin: -(band as i32) });
        // Switched off, it slides out from where it stood: a surface no strip
        // holds off the edge needs the whole distance as its margin.
        assert_eq!(Seat::left_at(40.4), Seat { zone: crate::desktop_menu::IGNORE_ZONES as i32, margin: 40 });

        let zone = |cfg: &ShellConfig, dock| {
            let mut live = crate::bar::gaps::Live::default();
            live.dock = dock;
            crate::shell::ExclusionView::zone_for(BarPosition::Bottom, cfg, "DP-1", &live)
        };
        let bar = zone(&cfg, DockRoom::Own);
        assert!(bar > 0.0);
        assert_eq!(zone(&cfg, DockRoom::AfterBar), bar + band);
        assert_eq!(zone(&cfg, DockRoom::BetweenPills), bar.max(band));

        // A dock moved here because a bar took its own edge.
        cfg.dock.position = DockPosition::Left;
        assert_eq!(room_for(&cfg, "DP-1", false), DockRoom::Own);
        let mut side = cfg.bar().clone();
        side.position = BarPosition::Left;
        cfg.bars.add(side, None);
        assert_eq!(room_for(&cfg, "DP-1", false), DockRoom::AfterBar);
        cfg.dock.position = DockPosition::Bottom;

        // Between the pills once it sits there. While the last pill leaves, or
        // with too little room, it stands above the bar with its own room.
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        cfg.bar_mut().center.clear();
        cfg.dock.share_bar_edge = true;
        assert_eq!(room_for(&cfg, "DP-1", true), DockRoom::BetweenPills);
        assert_eq!(room_for(&cfg, "DP-1", false), DockRoom::AfterBar);

        // Windows go under it: it reserves nothing anywhere.
        cfg.dock.reserve_space = false;
        assert_eq!(room_for(&cfg, "DP-1", false), DockRoom::Own);
    }

    #[test]
    fn surface_key_and_reconcile_handle_hotplug_dpms_and_origin_shifts() {
        let d = DockConfig::default();
        let thickness = surface_thickness(&d);
        let own = Seat::of(&d, DockRoom::Own, false);
        let hdmi1 = mandara_core::OutputGeometry { name: "HDMI-A-1".into(), x: 0, y: 0, width: 1920, height: 1080, mode: None };
        let hdmi2 = mandara_core::OutputGeometry { name: "HDMI-A-2".into(), x: 1920, y: 0, width: 2048, height: 1152, mode: None };

        let (_, _, key_hdmi1) = surface_key(&d, own, thickness, &hdmi1, Some(gpui::DisplayId::new(1)));
        let (_, _, key_hdmi2) = surface_key(&d, own, thickness, &hdmi2, Some(gpui::DisplayId::new(2)));
        assert_ne!(key_hdmi1, key_hdmi2);

        // Kept output whose global origin shifted keeps the surface and returns the new origin.
        let shifted_hdmi2 = mandara_core::OutputGeometry { x: 0, ..hdmi2.clone() };
        assert_eq!(
            classify_existing_surface(true, &key_hdmi2, Some((&shifted_hdmi2, Some(gpui::DisplayId::new(2)))), &d, own, thickness),
            Some(ExistingSurfaceAction::Keep { origin: (0.0, 0.0) }),
        );

        // Between the pills or above them, it is the same surface.
        assert_eq!(
            classify_existing_surface(true, &key_hdmi1, Some((&hdmi1, Some(gpui::DisplayId::new(1)))), &d, Seat::of(&d, DockRoom::BetweenPills, true), thickness),
            Some(ExistingSurfaceAction::Keep { origin: (0.0, 0.0) }),
        );

        // Recreated wl_output (new DisplayId) with identical geometry forces a reopen even before Closed lands.
        assert_eq!(
            classify_existing_surface(true, &key_hdmi1, Some((&hdmi1, Some(gpui::DisplayId::new(9)))), &d, own, thickness),
            Some(ExistingSurfaceAction::Close),
        );

        // Logical size / fractional scale change on the bottom edge forces a reopen; height-only does not.
        let taller_hdmi1 = mandara_core::OutputGeometry { height: 1200, ..hdmi1.clone() };
        assert_eq!(
            classify_existing_surface(true, &key_hdmi1, Some((&taller_hdmi1, Some(gpui::DisplayId::new(1)))), &d, own, thickness),
            Some(ExistingSurfaceAction::Keep { origin: (0.0, 0.0) }),
        );
        let wider_hdmi1 = mandara_core::OutputGeometry { width: 2560, ..hdmi1.clone() };
        assert_eq!(
            classify_existing_surface(true, &key_hdmi1, Some((&wider_hdmi1, Some(gpui::DisplayId::new(1)))), &d, own, thickness),
            Some(ExistingSurfaceAction::Close),
        );

        // Disconnected or zero-sized output closes cleanly; already-closed window is dropped without remove_window.
        let zero_hdmi1 = mandara_core::OutputGeometry { width: 0, height: 0, ..hdmi1 };
        assert_eq!(classify_existing_surface(true, &key_hdmi1, None, &d, own, thickness), Some(ExistingSurfaceAction::Close));
        assert_eq!(classify_existing_surface(true, &key_hdmi1, Some((&zero_hdmi1, Some(gpui::DisplayId::new(1)))), &d, own, thickness), Some(ExistingSurfaceAction::Close));
        assert_eq!(classify_existing_surface(false, &key_hdmi1, Some((&wider_hdmi1, Some(gpui::DisplayId::new(1)))), &d, own, thickness), None);

        // Multi-output delayed arrival + DPMS cycle planning.
        let cfg = mandara_config::ShellConfig::default();
        let (open1, close1) = model::plan_surfaces(&cfg, true, &["HDMI-A-1".into()], &[]);
        assert_eq!(open1, vec!["HDMI-A-1"]);
        assert!(close1.is_empty());

        let (open2, close2) = model::plan_surfaces(&cfg, true, &["HDMI-A-1".into(), "HDMI-A-2".into()], &["HDMI-A-1".into()]);
        assert_eq!(open2, vec!["HDMI-A-2"]);
        assert!(close2.is_empty());

        // After HDMI-A-1 disappears (closed via Closed or classify_existing_surface) and comes back, it is planned to open again.
        let (open_back, close_back) = model::plan_surfaces(&cfg, true, &["HDMI-A-1".into(), "HDMI-A-2".into()], &["HDMI-A-2".into()]);
        assert_eq!(open_back, vec!["HDMI-A-1"]);
        assert!(close_back.is_empty());
    }
}
