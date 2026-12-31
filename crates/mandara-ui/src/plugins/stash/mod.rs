//! **Stash**: floating drag-and-drop shelves (opt-in plugin).
//!
//! A shelf is a small chromatic-glass card on its own layer surface
//! (`mandara-stash`, Overlay layer, sized to the card) that you summon
//! anywhere, move by its handle to any output, resize, and drop anything
//! onto: files and folders (kept by reference), pictures, text and HTML,
//! links and any other data (kept in the stash's own folder). Every item
//! drags back out into any app with the right MIME types, copies, opens
//! and reveals. Shelves never close by themselves and come back after a
//! restart (see [`model`] for what is stored where).
//!
//! Summoning (Wayland only shows a client the pointer over its own
//! surfaces, and Mandara never reads input devices):
//! * shaking the pointer, or a drag, over any Mandara surface: the desktop
//!   (`mandara_core::shm_canvas` feeds the shake detector), the bar,
//!   panels, rails and sidebar (the shell surface, [`edges::shake_hook`])
//!   and shelves themselves;
//! * edge catchers: hairline strips along the edges you enable that take a
//!   drag arriving there ([`edges`]); never on an edge another feature uses
//!   (`mandara_config::stash`);
//! * the bar item, the tray, a keybind and `mandara msg stash …`.
//!
//! Cost: nothing exists while the plugin is off. While on and idle there
//! are no timers and no polling: the shake detector runs on pointer events
//! the surfaces already receive. Tile pictures decode off the UI thread at
//! the tile's physical size into a bounded cache ([`thumbs`]) that a
//! minimized or closed shelf releases, followed by the shared glibc trim.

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

mod bus;
mod edges;
mod drop_zone;
mod ingest;
pub(crate) mod model;
mod quicklook;
mod reach;
mod shelf;
mod store;
mod thumbs;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gpui::{AnyElement, App, AppContext as _, Context, Entity, ExternalData, ExternalPaths, Global, InteractiveElement, IntoElement, ParentElement, Point, Pixels, StatefulInteractiveElement, Styled, WindowHandle, div, prelude::FluentBuilder as _, px};
use mandara_config::stash::{self as cfg_stash, MinimizeTo, ScreenEdge, ShelfView, StashSettings};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;
use serde_json::json;

pub use edges::{catchers, shake_hook};
use model::{AddArg, Item, ItemKind, Shelf, StashState, Target};

pub const ID: &str = cfg_stash::STASH_PLUGIN_ID;

/// Where a shelf came from (its entrance and whether it may retract).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Bar, tray, keybind or command.
    Asked,
    /// A shake of the pointer.
    Shake,
    /// A drag reached an edge catcher: the shelf retracts if the drag
    /// leaves without dropping into it.
    Edge(ScreenEdge),
}

/// What a shelf shows that is not stored: selection, animations, the open
/// menu or dialog, a pending drop.
#[derive(Default)]
pub struct ShelfUi {
    pub selected: Vec<u64>,
    /// Items landing: when, and the window-local point they fly in from.
    pub landing: HashMap<u64, (Instant, Option<Point<Pixels>>)>,
    /// Items leaving with a poof: tile centres, when.
    pub poof: Option<(Instant, Vec<(f32, f32)>)>,
    pub opened: Option<Instant>,
    pub origin: Option<Origin>,
    /// Drops still being read.
    pub busy: u32,
    /// The close dialog is up.
    pub confirm_close: bool,
    /// A tile's menu: item and window-local position.
    pub menu: Option<(u64, Point<Pixels>)>,
    /// The header's menu.
    pub shelf_menu: bool,
    /// A drag is over the shelf.
    pub drag_over: bool,
    /// Last error to show (a drop that could not be kept).
    pub note: Option<String>,
    /// Retract pending for an edge-born shelf whose drag left.
    pub retract: Option<gpui::Task<()>>,
    /// The scale its window last drew at (to release rasterized icons).
    pub scale: f32,
}

/// Monotonically increasing session id assigned on each [`start`], distinguishing
/// rapid stop/start cycles from stale background loads, saves, restores, and cache scans.
static NEXT_SESSION_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_session_id() -> u64 {
    NEXT_SESSION_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Stash's runtime: the stored state, each shelf's window and view state,
/// tile pictures and the save in flight.
#[derive(Default)]
pub struct Stash {
    pub(crate) state: StashState,
    loaded: bool,
    running: bool,
    /// Active lifecycle session (`0` when stopped).
    session_id: u64,
    pub(crate) ui: HashMap<u64, ShelfUi>,
    windows: HashMap<u64, WindowHandle<shelf::ShelfWindow>>,
    pub(crate) thumbs: thumbs::Thumbs,
    /// File-type icons resolved off the UI thread, by item.
    pub(crate) icons: HashMap<u64, Option<PathBuf>>,
    saving: bool,
    dirty: bool,
    /// `(session_id, save_seq)` of the `save_soon` job currently in flight.
    active_save: Option<(u64, u64)>,
    /// Monotonic token per `enforce_cache` scan within the current session.
    last_scan_seq: u64,
    /// The open shelves alone are over the cache limit (bytes held).
    pub(crate) over_limit: Option<u64>,
    /// An outbound drag of these items is under way (shelf, items).
    pub(crate) drag_out: Option<(u64, Vec<u64>)>,
    quicklook: Option<quicklook::Handle>,
    /// Edges whose catcher is on but inactive (another feature uses the
    /// edge), already reported.
    blocked: [bool; 4],
    /// Closed shelf ids whose blobs are currently being staged into the open shelf.
    restoring_closed: Vec<u64>,
    /// Source cleanups deferred until `store::save` durably persists the merge.
    pending_cleanups: Vec<(PathBuf, Vec<PathBuf>, bool)>,
    /// Source cleanups owned by the `save_soon` background write currently in flight.
    in_flight_cleanups: Vec<(PathBuf, Vec<PathBuf>, bool)>,
    /// Background save task spawned by `stop()`, awaited before `start()` loads.
    pending_stop: Option<gpui::Task<()>>,
    /// The shelves' files on the session bus, while loaded.
    shared: Option<bus::Shared>,
}

struct GlobalStash(Entity<Stash>);
impl Global for GlobalStash {}

/// The Stash entity (created empty on first use; it holds data only while
/// the plugin runs).
pub fn entity(cx: &mut App) -> Entity<Stash> {
    if let Some(g) = cx.try_global::<GlobalStash>() {
        return g.0.clone();
    }
    let e = cx.new(|_| Stash::default());
    cx.set_global(GlobalStash(e.clone()));
    cx.observe_global::<crate::overlays::Outputs>(|cx| {
        if running(cx) {
            reconcile(cx);
        }
    })
    .detach();
    e
}

fn entity_ref(cx: &App) -> Option<Entity<Stash>> {
    cx.try_global::<GlobalStash>().map(|g| g.0.clone())
}

/// Whether Stash runs (on, and started).
pub fn running(cx: &App) -> bool {
    entity_ref(cx).is_some_and(|e| e.read(cx).running)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The resolved settings of the live config.
pub fn settings(cx: &App) -> StashSettings {
    StashSettings::from_config(crate::state::config(cx).read(cx).get())
}

fn reduce_motion() -> bool {
    mandara_core::spring::motion_profile().reduce
}

// ── Lifecycle ────────────────────────────────────────────────────────────

fn can_apply_loaded_state(s: &Stash, session_id: u64) -> bool {
    s.running && s.session_id == session_id
}

/// Starts Stash (plugin switched on): loads the saved shelves off the UI
/// thread and opens their windows; sets the shake level.
pub fn start(cx: &mut App) {
    let e = entity(cx);
    if e.read(cx).running {
        apply_settings(cx);
        return;
    }
    let session_id = next_session_id();
    let prev_stop = e.update(cx, |s, _| {
        s.running = true;
        s.session_id = session_id;
        s.loaded = false;
        s.pending_stop.take()
    });
    apply_settings(cx);
    cx.spawn(async move |cx| {
        if let Some(prev_stop) = prev_stop {
            prev_stop.await;
        }
        let state = cx.background_executor().spawn(async move { store::load() }).await;
        cx.update(|cx| {
            let e = entity(cx);
            if !can_apply_loaded_state(e.read(cx), session_id) {
                return;
            }
            e.update(cx, |s, cx| {
                s.state = state;
                s.loaded = true;
                cx.notify();
            });
            resolve_icons(None, cx);
            reconcile(cx);
            enforce_cache(cx);
            apply_settings(cx);
            bus::serve(cx);
        });
    })
    .detach();
}

/// Stops Stash (plugin switched off): saves, closes every window and
/// releases everything it held; the shelves stay on disk for next time.
pub fn stop(cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    if !e.read(cx).running {
        return;
    }
    mandara_core::shake::set_level(mandara_core::shake::ShakeSensitivity::Off);
    let (windows, state, cleanups, save_seq, prev_stop) = e.update(cx, |s, _| {
        let state = s.loaded.then(|| s.state.clone());
        let mut cleanups = std::mem::take(&mut s.pending_cleanups);
        cleanups.extend(std::mem::take(&mut s.in_flight_cleanups));
        let prev_stop = s.pending_stop.take();
        let windows: Vec<_> = s.windows.drain().map(|(_, w)| w).collect();
        let seq = state.as_ref().map(|_| store::next_save_seq()).unwrap_or(0);
        (windows, state, cleanups, seq, prev_stop)
    });
    cx.defer(move |cx| {
        for w in windows {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
    });
    quicklook::close(cx);
    edges::reset();
    let mut images = Vec::new();
    e.update(cx, |s, cx| {
        s.thumbs.release_all(|i| images.push(i));
        *s = Stash::default();
        cx.notify();
    });
    for image in images {
        cx.drop_image(image, None);
    }
    if let Some(state) = state {
        let stop_task = cx.background_executor().spawn(async move {
            if let Some(prev) = prev_stop {
                prev.await;
            }
            match serde_json::to_string(&state) {
                Ok(json) => {
                    if let Err(e) = store::save_sequenced_with_cleanups(save_seq, &json, &cleanups) {
                        tracing::warn!("stash: saving: {e:#}");
                    }
                }
                Err(e) => tracing::warn!("stash: serializing: {e:#}"),
            }
            mandara_services::memory::request_trim();
        });
        e.update(cx, |s, _| s.pending_stop = Some(stop_task));
    } else if prev_stop.is_some() {
        e.update(cx, |s, _| s.pending_stop = prev_stop);
    } else {
        mandara_services::memory::request_trim();
    }
}

/// Follows the config: the shake level, and a catcher that an edge
/// feature now blocks is reported once (never switched off behind your back).
pub fn apply_settings(cx: &mut App) {
    use mandara_core::shake::ShakeSensitivity;
    let s = settings(cx);
    let on = running(cx);
    let level = if on { ShakeSensitivity::from_u8(s.shake) } else { ShakeSensitivity::Off };
    mandara_core::shake::set_level(level);
    // Reported once the shell is up (the load that follows start-up runs
    // this again).
    if !on || cx.try_global::<crate::hub::GlobalHub>().is_none() {
        return;
    }
    let states = cfg_stash::catcher_states(crate::state::config(cx).read(cx).get(), edge_context(cx));
    let Some(e) = entity_ref(cx) else { return };
    let fresh: Vec<(ScreenEdge, &'static str)> = e.update(cx, |st, _| {
        let mut fresh = Vec::new();
        for edge in ScreenEdge::ALL {
            let blocked = match &states[edge.index()] {
                cfg_stash::CatcherState::Blocked { by } => Some(by.first().map_or("", |u| u.reason)),
                _ => None,
            };
            if let Some(reason) = blocked
                && !st.blocked[edge.index()]
            {
                fresh.push((edge, reason));
            }
            st.blocked[edge.index()] = blocked.is_some();
        }
        fresh
    });
    for (edge, reason) in fresh {
        tracing::warn!("stash: the {} edge catcher is inactive: {reason}", edge.id());
        crate::plugins::notifications::send(
            cx,
            mandara_services::NotificationCommand::Post {
                app: t("Stash").into(),
                icon: "stash".into(),
                summary: tf("{edge}: the edge catcher is paused", &[("edge", &mandara_i18n::tr(edge.label()))]),
                body: tf("{reason}. Choose which one keeps the edge in Studio → Plugins → Stash.", &[("reason", &mandara_i18n::tr(reason))]),
            },
        );
    }
}

// ── Changes ──────────────────────────────────────────────────────────────

/// Runs `f` on the stash, then saves, brings the windows in line and tells
/// who shares the shelves.
fn change<R>(cx: &mut App, f: impl FnOnce(&mut Stash, &mut Context<Stash>) -> R) -> Option<R> {
    let e = entity_ref(cx)?;
    if !e.read(cx).running || !e.read(cx).loaded {
        return None;
    }
    let r = e.update(cx, |s, cx| {
        let r = f(s, cx);
        s.dirty = true;
        cx.notify();
        r
    });
    reconcile(cx);
    bus::tell(cx);
    save_soon(cx);
    Some(r)
}

/// Delay before retrying a failed background stash state save.
const SAVE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// Applies a completed `save_soon` result only if `s` is still in the same
/// running session and save token; returns `(should_continue_saving, need_retry, did_trim)`.
fn finish_save_completion(
    s: &mut Stash,
    session_id: u64,
    seq: u64,
    res: Result<(), (anyhow::Error, Vec<(PathBuf, Vec<PathBuf>, bool)>)>,
) -> (bool, bool, bool) {
    if !s.running || s.session_id != session_id || s.active_save != Some((session_id, seq)) {
        return (false, false, false);
    }
    s.saving = false;
    s.active_save = None;
    let had_cleanups = !s.in_flight_cleanups.is_empty();
    s.in_flight_cleanups.clear();
    if let Err((err, cleanups)) = res {
        tracing::warn!("stash: saving: {err:#}");
        s.pending_cleanups.splice(0..0, cleanups);
        // What can't be written as text can't be a moment later either: it
        // is tried again with the next change.
        let retry = !err.is::<serde_json::Error>();
        s.dirty |= retry;
        (true, retry, false)
    } else {
        let trimmed = s.state.trim_closed_preserving(&protected_shelf_ids(s));
        let did_trim = !trimmed.is_empty();
        for id in trimmed {
            s.pending_cleanups.push((store::shelf_dir(id), Vec::new(), true));
            s.dirty = true;
        }
        (true, false, did_trim || had_cleanups)
    }
}

/// Writes the state off the UI thread; changes during a write are written
/// right after it (one write in flight).
fn save_soon(cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let payload = e.update(cx, |s, _| {
        if !s.running || s.saving || !s.dirty {
            return None;
        }
        s.saving = true;
        s.dirty = false;
        let cleanups = std::mem::take(&mut s.pending_cleanups);
        s.in_flight_cleanups = cleanups.clone();
        let session_id = s.session_id;
        let seq = store::next_save_seq();
        s.active_save = Some((session_id, seq));
        Some((session_id, seq, s.state.clone(), cleanups))
    });
    let Some((session_id, seq, state, cleanups)) = payload else { return };
    let task = cx.background_executor().spawn(async move {
        let json = match serde_json::to_string(&state) {
            Ok(json) => json,
            Err(err) => return Err((anyhow::Error::from(err), cleanups)),
        };
        if let Err(err) = store::save_sequenced_with_cleanups(seq, &json, &cleanups) {
            return Err((err, cleanups));
        }
        Ok(())
    });
    cx.spawn(async move |cx| {
        let res = task.await;
        let (retry, live_items) = cx.update(|cx| {
            let Some(e) = entity_ref(cx) else { return (false, None) };
            let (running, need_retry, purge_thumbs) = e.update(cx, |s, cx| {
                let (running, need_retry, purge_thumbs) = finish_save_completion(s, session_id, seq, res);
                if purge_thumbs && !need_retry {
                    cx.notify();
                }
                (running, need_retry, purge_thumbs)
            });
            let live_items = (purge_thumbs && !need_retry).then(|| {
                e.read(cx)
                    .state
                    .shelves
                    .iter()
                    .chain(e.read(cx).state.closed.iter().map(|c| &c.shelf))
                    .flat_map(|sh| sh.items.iter().map(|i| i.id))
                    .collect::<std::collections::HashSet<u64>>()
            });
            if running && !need_retry {
                save_soon(cx);
            }
            (need_retry, live_items)
        });
        if let Some(live) = live_items {
            cx.background_executor()
                .spawn(async move { store::purge_stale_thumbs(&live, store::THUMBS_CACHE_MAX_BYTES) })
                .detach();
        }
        if retry {
            cx.background_executor().timer(SAVE_RETRY_DELAY).await;
            cx.update(save_soon);
        }
    })
    .detach();
}

/// Ensures `shelf` is the sole un-minimized shelf before `reconcile` inspects
/// open shelves, returning whether `shelf` was previously minimized.
fn set_only_shown_shelf(state: &mut StashState, shelf: u64) -> bool {
    let was_minimized = state.shelf(shelf).is_some_and(|sh| sh.minimized);
    for sh in &mut state.shelves {
        sh.minimized = sh.id != shelf;
    }
    was_minimized
}

fn can_open_on_outputs(outputs_known: Option<&[mandara_core::OutputGeometry]>) -> bool {
    outputs_known.is_none_or(|outs| outs.iter().any(|o| o.has_size()))
}

#[derive(Clone, Debug, PartialEq)]
enum ShelfOutputPlan {
    Keep,
    RefreshOutput { output: Option<String>, out: (f32, f32), rect: (f32, f32, f32, f32) },
    Reopen { rect: (f32, f32, f32, f32) },
}

fn plan_retained_shelf_output(
    win_output: Option<&str>,
    win_display: Option<gpui::DisplayId>,
    win_out: (f32, f32),
    shelf_rect: (f32, f32, f32, f32),
    resolved_output: Option<String>,
    resolved_display: Option<gpui::DisplayId>,
    resolved_out: (f32, f32),
) -> ShelfOutputPlan {
    let rect = shelf::clamp_rect((shelf_rect.0, shelf_rect.1), (shelf_rect.2, shelf_rect.3), resolved_out);
    if resolved_output.as_deref() != win_output || resolved_display != win_display {
        return ShelfOutputPlan::Reopen { rect };
    }
    if (resolved_out.0 - win_out.0).abs() > 0.5 || (resolved_out.1 - win_out.1).abs() > 0.5 {
        return ShelfOutputPlan::RefreshOutput { output: resolved_output, out: resolved_out, rect };
    }
    ShelfOutputPlan::Keep
}

/// Opens a window for the single active shown shelf and closes any extras.
fn reconcile(cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let live_window_ids: Vec<gpui::WindowId> = cx.windows().iter().map(|w| w.window_id()).collect();
    let all_outputs = outputs(cx);
    let allow_open = can_open_on_outputs(cx.try_global::<crate::overlays::Outputs>().map(|o| o.0.as_slice()));
    let focused = crate::outputs::focused_monitor(cx);
    let primary_out = crate::overlays::primary_output_size(cx);

    let retained_snap: Option<(u64, WindowHandle<shelf::ShelfWindow>, Option<String>, Option<gpui::DisplayId>, (f32, f32))> = {
        let s = e.read(cx);
        s.state
            .shelves
            .iter()
            .rev()
            .find(|sh| !sh.minimized)
            .and_then(|sh| {
                let handle = s.windows.get(&sh.id).copied()?;
                let win = handle.read(cx).ok()?;
                Some((sh.id, handle, win.output_name().map(str::to_string), win.display_id(), win.output_size()))
            })
    };

    let retained_plan = retained_snap.and_then(|(id, handle, win_output, win_display, win_out)| {
        let sh_info = e.read(cx).state.shelf(id).map(|sh| (sh.output.clone(), (sh.x, sh.y, sh.w, sh.h)))?;
        let resolved_output = sh_info
            .0
            .filter(|o| all_outputs.iter().any(|g| g.name == *o))
            .or_else(|| focused.clone())
            .or_else(|| all_outputs.first().map(|g| g.name.clone()));
        let resolved_out = resolved_output
            .as_deref()
            .map_or(primary_out, |o| output_size(o, cx));
        let resolved_display = resolved_output.as_deref().and_then(|o| crate::outputs::display_for(o, cx));
        Some((
            id,
            handle,
            plan_retained_shelf_output(
                win_output.as_deref(),
                win_display,
                win_out,
                sh_info.1,
                resolved_output,
                resolved_display,
                resolved_out,
            ),
        ))
    });

    let mut dropped_thumbs = Vec::new();
    let mut dirty_save = false;
    let (open, close, refresh): (
        Option<u64>,
        Vec<WindowHandle<shelf::ShelfWindow>>,
        Option<(WindowHandle<shelf::ShelfWindow>, Option<String>, (f32, f32), (f32, f32, f32, f32))>,
    ) = e.update(cx, |s, _| {
        s.windows.retain(|_, w| live_window_ids.contains(&w.window_id()));
        let primary_open = s.state.shelves.iter().rev().find(|sh| !sh.minimized).map(|sh| sh.id);
        for sh in &mut s.state.shelves {
            if Some(sh.id) != primary_open {
                sh.minimized = true;
                s.thumbs.release_shelf(sh.id, |i| dropped_thumbs.push(i));
            }
        }
        let alive: Vec<u64> = s.windows.keys().copied().collect();
        let mut close = Vec::new();
        for id in alive {
            if Some(id) != primary_open {
                close.extend(s.windows.remove(&id));
            }
        }
        let mut refresh = None;
        if let Some((id, handle, plan)) = retained_plan
            && Some(id) == primary_open
            && s.windows.contains_key(&id)
        {
            match plan {
                ShelfOutputPlan::Keep => {}
                ShelfOutputPlan::Reopen { rect } => {
                    if let Some(sh) = s.state.shelf_mut(id)
                        && (sh.x, sh.y, sh.w, sh.h) != rect
                    {
                        (sh.x, sh.y, sh.w, sh.h) = rect;
                        s.dirty = true;
                        dirty_save = true;
                    }
                    close.extend(s.windows.remove(&id));
                }
                ShelfOutputPlan::RefreshOutput { output, out, rect } => {
                    if let Some(sh) = s.state.shelf_mut(id)
                        && (sh.x, sh.y, sh.w, sh.h) != rect
                    {
                        (sh.x, sh.y, sh.w, sh.h) = rect;
                        s.dirty = true;
                        dirty_save = true;
                    }
                    refresh = Some((handle, output, out, rect));
                }
            }
        }
        let open = primary_open.filter(|id| allow_open && !s.windows.contains_key(id));
        (open, close, refresh)
    });
    for image in dropped_thumbs {
        cx.drop_image(image, None);
    }
    if let Some((handle, output, out, rect)) = refresh {
        let _ = handle.update(cx, |win, window, cx| win.refresh_output(output, out, rect, window, cx));
    }
    // Deferred: a shelf's own button (minimize, close) closes its window.
    if !close.is_empty() {
        cx.defer(move |cx| {
            for w in close {
                let _ = w.update(cx, |_, window, _| window.remove_window());
            }
        });
    }
    if let Some(id) = open
        && let Some(handle) = shelf::open(id, cx)
    {
        e.update(cx, |s, _| {
            s.windows.insert(id, handle);
        });
    }
    if dirty_save {
        save_soon(cx);
    }
}

/// Reopens a shelf's window (moved to another output).
fn reopen(id: u64, cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let old = e.update(cx, |s, _| s.windows.remove(&id));
    if let Some(w) = old {
        cx.defer(move |cx| {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        });
    }
    reconcile(cx);
}

/// Opens the single shelf centred on `at` (output-local) of `output` (the
/// focused one when `None`), or in the middle. When a shelf already exists,
/// it is un-minimized and moved there instead of spawning a second window.
pub fn new_shelf(output: Option<String>, at: Option<(f32, f32)>, origin: Origin, cx: &mut App) -> Option<u64> {
    let s = settings(cx);
    let output = output.or_else(|| crate::outputs::focused_monitor(cx)).or_else(|| outputs(cx).first().map(|o| o.name.clone()));
    let (ow, oh) = output.as_deref().map_or((1920.0, 1080.0), |o| output_size(o, cx));
    let (w, h) = (s.default_width.min(ow - 16.0).max(cfg_stash::SHELF_MIN_W), s.default_height.min(oh - 16.0).max(cfg_stash::SHELF_MIN_H));
    let (x, y) = match (origin, at) {
        (Origin::Edge(edge), Some((ax, ay))) => cfg_stash::shelf_at_edge(edge, if edge.is_horizontal() { ax } else { ay }, ow, oh, w, h, EDGE_INSET),
        (_, Some((ax, ay))) => cfg_stash::snap_shelf(ax - w / 2.0, ay - h / 2.0, w, h, ow, oh, 0.0, EDGE_INSET),
        (_, None) => ((ow - w) / 2.0, (oh - h) / 2.0),
    };
    let view = s.default_view;
    let out_for_move = output.clone();
    let result = change(cx, move |st, _| {
        if let Some(existing_id) = st.state.latest() {
            let moved_output = st.state.shelf(existing_id).is_some_and(|sh| out_for_move != sh.output);
            let was_minimized = set_only_shown_shelf(&mut st.state, existing_id);
            if let Some(sh) = st.state.shelf_mut(existing_id) {
                sh.output = out_for_move;
                (sh.x, sh.y, sh.w, sh.h) = (x, y, w, h);
            }
            let ui = st.ui.entry(existing_id).or_default();
            ui.opened = Some(Instant::now());
            ui.origin = Some(origin);
            ui.menu = None;
            ui.shelf_menu = false;
            ui.retract = None;
            let handle = (!moved_output).then(|| st.windows.get(&existing_id).cloned()).flatten();
            return (existing_id, moved_output, was_minimized, handle);
        }
        let id = st.state.take_id();
        st.state.shelves.push(Shelf::new(id, now_secs(), output, (x, y), (w, h), view));
        st.ui.insert(id, ShelfUi { opened: Some(Instant::now()), origin: Some(origin), ..ShelfUi::default() });
        (id, false, false, None)
    })?;
    let (id, moved_output, was_minimized, handle) = result;
    if moved_output {
        reopen(id, cx);
    } else if let Some(handle) = handle {
        let _ = handle.update(cx, |win, window, cx| win.relocate((x, y, w, h), window, cx));
    }
    if was_minimized {
        resolve_icons(None, cx);
    }
    Some(id)
}

/// Opens a shelf at the end of the focused output, halfway down: one that
/// something else than your hand asked for, out of the way.
fn new_shelf_aside(origin: Origin, cx: &mut App) -> Option<u64> {
    let output = crate::outputs::focused_monitor(cx).or_else(|| outputs(cx).first().map(|o| o.name.clone()))?;
    let (w, h) = output_size(&output, cx);
    new_shelf(Some(output), Some((w, h / 2.0)), origin, cx)
}

/// Space kept between a shelf and the screen edge it springs from or snaps to.
pub const EDGE_INSET: f32 = 8.0;

/// A shake on `output` at `at` (desktop, bar, panels…): a new shelf there.
pub fn shake_at(output: &str, at: (f32, f32), cx: &mut App) {
    // One shake, one shelf: the shelf it opens lands under the pointer, and
    // that surface's own detector must not count the same gesture again.
    const ONE_SHAKE: std::time::Duration = std::time::Duration::from_millis(1200);
    thread_local! {
        static LAST: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    }
    let now = Instant::now();
    if !running(cx) || LAST.get().is_some_and(|t| now.duration_since(t) < ONE_SHAKE) {
        return;
    }
    LAST.set(Some(now));
    tracing::info!("stash: shake on {output} at {:.0},{:.0}", at.0, at.1);
    new_shelf(Some(output.to_string()), Some(at), Origin::Shake, cx);
}

/// Adds items to `shelf`, flying in from `from` (window-local): their ids,
/// none where the shelf is gone.
fn add_items(shelf: u64, kinds: Vec<ItemKind>, from: Option<Point<Pixels>>, cx: &mut App) -> Vec<u64> {
    if kinds.is_empty() {
        return Vec::new();
    }
    let ids = change(cx, move |s, _| {
        let now = Instant::now();
        let added = now_secs();
        let mut ids = Vec::with_capacity(kinds.len());
        let mut fresh = Vec::with_capacity(kinds.len());
        for kind in kinds {
            let id = s.state.take_id();
            fresh.push(Item { id, added, moved: 0, kind });
            ids.push(id);
        }
        let Some(sh) = s.state.shelf_mut(shelf) else { return Vec::new() };
        sh.items.extend(fresh);
        let ui = s.ui.entry(shelf).or_default();
        for id in &ids {
            ui.landing.insert(*id, (now, from));
        }
        ui.retract = None;
        ui.origin = ui.origin.filter(|o| !matches!(o, Origin::Edge(_)));
        ids
    })
    .unwrap_or_default();
    resolve_icons(Some(ids.clone()), cx);
    enforce_cache(cx);
    ids
}

/// Keeps only icon resolutions whose item still belongs to an un-minimized shelf,
/// its file where it was when they were asked for ([`Item::moved`]).
fn retain_shown_icons(icons: &mut HashMap<u64, Option<PathBuf>>, state: &StashState, found: Vec<((u64, u32), Option<PathBuf>)>) -> bool {
    let shown: std::collections::HashSet<(u64, u32)> = state
        .shelves
        .iter()
        .filter(|sh| !sh.minimized)
        .flat_map(|sh| sh.items.iter().map(|i| (i.id, i.moved)))
        .collect();
    let mut changed = false;
    for (item, path) in found {
        if shown.contains(&item) {
            icons.insert(item.0, path);
            changed = true;
        }
    }
    changed
}

/// Resolves the file-type icons of `items` (all when `None`) off the UI
/// thread.
fn resolve_icons(items: Option<Vec<u64>>, cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let wanted: Vec<((u64, u32), Vec<String>)> = {
        let s = e.read(cx);
        s.state
            .shelves
            .iter()
            .filter(|sh| !sh.minimized)
            .flat_map(|sh| sh.items.iter())
            .filter(|i| items.as_ref().is_none_or(|ids| ids.contains(&i.id)) && !s.icons.contains_key(&i.id))
            .filter_map(|i| match &i.kind {
                ItemKind::File { dir, mime, .. } => Some(((i.id, i.moved), icon_names(*dir, mime))),
                ItemKind::Data { mime, .. } => Some(((i.id, i.moved), icon_names(false, mime))),
                _ => None,
            })
            .collect()
    };
    if wanted.is_empty() {
        return;
    }
    let task = cx.background_executor().spawn(async move { wanted.into_iter().map(|(item, names)| (item, names.iter().find_map(|n| crate::icon_theme::resolve(n, None, false)).map(|r| r.path))).collect::<Vec<_>>() });
    cx.spawn(async move |cx| {
        let found = task.await;
        cx.update(|cx| {
            if let Some(e) = entity_ref(cx) {
                e.update(cx, |s, cx| {
                    if s.running && retain_shown_icons(&mut s.icons, &s.state, found) {
                        cx.notify();
                    }
                });
            }
        });
    })
    .detach();
}

/// Icon theme names for a MIME type, most specific first.
fn icon_names(dir: bool, mime: &str) -> Vec<String> {
    if dir {
        return vec!["folder".into(), "inode-directory".into()];
    }
    let major = mime.split('/').next().unwrap_or("application");
    let mut names = vec![mime.replace('/', "-")];
    if let Some(generic) = match major {
        "image" | "video" | "audio" | "text" | "font" | "model" => Some(format!("{major}-x-generic")),
        _ => None,
    } {
        names.push(generic);
    }
    names.push("application-x-generic".into());
    names.push("text-x-generic".into());
    names
}

/// Files dropped on `shelf` at `at` (window-local).
pub fn drop_paths(shelf: u64, paths: &ExternalPaths, at: Option<Point<Pixels>>, cx: &mut App) {
    let paths = paths.paths().to_vec();
    if paths.is_empty() || !running(cx) {
        return;
    }
    let copy = settings(cx).copy_images;
    let dir = store::shelf_dir(shelf);
    busy(shelf, 1, cx);
    let task = cx.background_executor().spawn(async move { ingest::from_paths(&dir, &paths, copy) });
    cx.spawn(async move |cx| {
        let kinds = task.await;
        cx.update(|cx| {
            busy(shelf, -1, cx);
            add_items(shelf, kinds, at, cx);
        });
    })
    .detach();
}

/// Data (not files) dropped on `shelf`: received now, read off the UI
/// thread; the drag's transfer stays open until the read is done.
pub fn drop_data(shelf: u64, data: &ExternalData, at: Option<Point<Pixels>>, cx: &mut App) {
    if !running(cx) {
        return;
    }
    let Some(plan) = model::plan_drop(data.mime_types()) else {
        note(shelf, t("Nothing in that drop can be kept").to_string(), cx);
        return;
    };
    let streams: Vec<(String, Box<dyn std::io::Read + Send>)> = ingest::plan_types(&plan).into_iter().filter_map(|m| data.receive(&m).map(|r| (m, r))).collect();
    if streams.is_empty() {
        note(shelf, t("The drag ended before its data arrived").to_string(), cx);
        return;
    }
    let keep_open = data.clone();
    let copy = settings(cx).copy_images;
    let dir = store::shelf_dir(shelf);
    busy(shelf, 1, cx);
    tracing::info!("stash: data drop {:?} ({} types offered)", plan, data.mime_types().len());
    let task = cx.background_executor().spawn(async move { ingest::from_streams(&dir, &plan, streams, copy) });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            // Finishes the transfer (on the UI thread, where it belongs).
            drop(keep_open);
            busy(shelf, -1, cx);
            match result {
                Ok(kinds) => drop(add_items(shelf, kinds, at, cx)),
                Err(e) => note(shelf, tf("Couldn't keep that drop: {error}", &[("error", &e)]), cx),
            }
        });
    })
    .detach();
}

fn busy(shelf: u64, delta: i32, cx: &mut App) {
    if let Some(e) = entity_ref(cx) {
        e.update(cx, |s, cx| {
            let ui = s.ui.entry(shelf).or_default();
            ui.busy = ui.busy.saturating_add_signed(delta);
            cx.notify();
        });
    }
}

fn note(shelf: u64, text: String, cx: &mut App) {
    tracing::info!("stash: shelf {shelf}: {text}");
    if let Some(e) = entity_ref(cx) {
        e.update(cx, |s, cx| {
            s.ui.entry(shelf).or_default().note = Some(text);
            cx.notify();
        });
    }
}

/// Removes items (their stash files and cached thumbnails too).
pub fn remove_items(shelf: u64, ids: &[u64], cx: &mut App) {
    let ids: std::collections::HashSet<u64> = ids.iter().copied().collect();
    let mut images = Vec::new();
    let blobs = change(cx, |s, _| {
        let Some(sh) = s.state.shelf_mut(shelf) else { return Vec::new() };
        let mut blobs = Vec::new();
        sh.items.retain(|i| {
            let gone = ids.contains(&i.id);
            if gone {
                blobs.extend(i.kind.blobs().map(str::to_string));
            }
            !gone
        });
        s.thumbs.release_items(&ids, |i| images.push(i));
        s.icons.retain(|id, _| !ids.contains(id));
        if let Some(ui) = s.ui.get_mut(&shelf) {
            ui.selected.retain(|i| !ids.contains(i));
            ui.menu = None;
        }
        blobs
    })
    .unwrap_or_default();
    for image in images {
        cx.drop_image(image, None);
    }
    if !blobs.is_empty() || !ids.is_empty() {
        let dir = store::shelf_dir(shelf);
        cx.background_executor()
            .spawn(async move {
                blobs.iter().for_each(|b| store::remove_blob(&dir, b));
                store::remove_items_thumbs(&ids);
                mandara_services::memory::request_trim();
            })
            .detach();
    } else {
        mandara_services::memory::request_trim();
    }
}

/// Empties a shelf with a poof (it stays open).
pub fn clear(shelf: u64, centres: Vec<(f32, f32)>, cx: &mut App) {
    let ids: Vec<u64> = entity_ref(cx).and_then(|e| e.read(cx).state.shelf(shelf).map(|s| s.items.iter().map(|i| i.id).collect())).unwrap_or_default();
    if ids.is_empty() {
        return;
    }
    remove_items(shelf, &ids, cx);
    if !reduce_motion() {
        change(cx, |s, _| {
            s.ui.entry(shelf).or_default().poof = Some((Instant::now(), centres));
        });
    }
}

/// Closes a shelf: restorable with its items (`stash restore`) until the
/// cache limit evicts it, or forgotten at once with `empty`.
pub fn close(shelf: u64, empty: bool, cx: &mut App) {
    release_icons(shelf, cx);
    let mut images = Vec::new();
    let (gone, gone_items, live_items): (Vec<u64>, std::collections::HashSet<u64>, Option<std::collections::HashSet<u64>>) = change(cx, |s, _| {
        s.thumbs.release_shelf(shelf, |i| images.push(i));
        s.ui.remove(&shelf);
        let gone_ids = if empty { s.state.shelf(shelf).map(|sh| sh.items.iter().map(|i| i.id).collect()).unwrap_or_default() } else { std::collections::HashSet::new() };
        let protected = protected_shelf_ids(s);
        let gone = s.state.close_preserving(shelf, empty, now_secs(), &protected).map(|(_, gone)| gone).unwrap_or_default();
        s.icons.retain(|id, _| s.state.shelves.iter().any(|sh| sh.items.iter().any(|i| i.id == *id)));
        s.icons.shrink_to_fit();
        let live_items = (!gone.is_empty()).then(|| s.state.shelves.iter().chain(s.state.closed.iter().map(|c| &c.shelf)).flat_map(|sh| sh.items.iter().map(|i| i.id)).collect());
        (gone, gone_ids, live_items)
    })
    .unwrap_or_default();
    for image in images {
        cx.drop_image(image, None);
    }
    if !gone.is_empty() || !gone_items.is_empty() {
        cx.background_executor()
            .spawn(async move {
                gone.iter().for_each(|id| store::remove_shelf_dir(*id));
                store::remove_items_thumbs(&gone_items);
                if let Some(live) = live_items {
                    store::purge_stale_thumbs(&live, store::THUMBS_CACHE_MAX_BYTES);
                }
                mandara_services::memory::request_trim();
            })
            .detach();
    } else {
        mandara_services::memory::request_trim();
    }
}

/// The rasterized file-type icons and SVG pictures a shelf drew go (GPUI's
/// shared icon cache keeps them otherwise).
fn release_icons(shelf: u64, cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let (paths, scale): (Vec<PathBuf>, f32) = {
        let s = e.read(cx);
        let Some(sh) = s.state.shelf(shelf) else { return };
        let scale = s.ui.get(&shelf).map_or(1.0, |u| u.scale).max(1.0);
        let paths = sh
            .items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::File { mime, path, .. } if mime == "image/svg+xml" => Some(path.clone()),
                ItemKind::Image { blob, mime, .. } if mime == "image/svg+xml" => Some(store::blob_path(shelf, blob)),
                _ => s.icons.get(&i.id).cloned().flatten(),
            })
            .collect();
        (paths, scale)
    };
    for path in &paths {
        for size in shelf::ICON_SIZES {
            crate::icon_raster::forget_cached(path, size, scale, cx);
        }
    }
}

/// Minimizes a shelf (to the bar item and / or the tray) and releases its
/// pictures.
pub fn minimize(shelf: u64, cx: &mut App) {
    release_icons(shelf, cx);
    let mut images = Vec::new();
    let _freed = change(cx, |s, _| {
        if let Some(sh) = s.state.shelf_mut(shelf) {
            sh.minimized = true;
        }
        if let Some(ui) = s.ui.get_mut(&shelf) {
            ui.menu = None;
            ui.shelf_menu = false;
            ui.selected.clear();
            ui.selected.shrink_to_fit();
            ui.landing.clear();
            ui.landing.shrink_to_fit();
        }
        if s.state.shelves.iter().all(|sh| sh.minimized) {
            s.icons.clear();
            s.icons.shrink_to_fit();
        }
        s.thumbs.release_shelf(shelf, |i| images.push(i))
    })
    .unwrap_or(false);
    for image in images {
        cx.drop_image(image, None);
    }
    mandara_services::memory::request_trim();
}

/// Shows a minimized shelf again.
pub fn restore_shelf(shelf: u64, cx: &mut App) {
    let was_minimized = change(cx, |s, _| {
        let was_minimized = set_only_shown_shelf(&mut s.state, shelf);
        s.ui.entry(shelf).or_default().opened = Some(Instant::now());
        was_minimized
    })
    .unwrap_or(false);
    if was_minimized {
        resolve_icons(None, cx);
    }
}

pub fn set_view(shelf: u64, view: ShelfView, cx: &mut App) {
    change(cx, |s, _| {
        if let Some(sh) = s.state.shelf_mut(shelf) {
            sh.view = view;
        }
    });
}

/// Where a shelf now sits (after a move or resize).
pub fn set_geometry(shelf: u64, output: Option<String>, (x, y): (f32, f32), (w, h): (f32, f32), cx: &mut App) {
    let moved_output = change(cx, |s, _| {
        let Some(sh) = s.state.shelf_mut(shelf) else { return false };
        let moved = output.is_some() && output != sh.output;
        if moved {
            sh.output = output;
        }
        (sh.x, sh.y, sh.w, sh.h) = (x, y, w, h);
        moved
    })
    .unwrap_or(false);
    if moved_output {
        reopen(shelf, cx);
    }
}

/// The newest shelf to drop into, made when there is none.
pub fn target_shelf(cx: &mut App) -> Option<u64> {
    let latest = entity_ref(cx).and_then(|e| e.read(cx).state.latest());
    match latest {
        Some(id) => {
            if entity_ref(cx).and_then(|e| e.read(cx).state.shelf(id).map(|s| s.minimized)).unwrap_or(false) {
                restore_shelf(id, cx);
            }
            Some(id)
        }
        None => new_shelf(None, None, Origin::Asked, cx),
    }
}

/// Copies items to the clipboard (off the UI thread).
pub fn copy(shelf: u64, ids: &[u64], cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let offers = {
        let s = e.read(cx);
        let Some(sh) = s.state.shelf(shelf) else { return };
        let items: Vec<&Item> = sh.items.iter().filter(|i| ids.contains(&i.id)).collect();
        model::drag_offers(&items, |b| store::blob_path(shelf, b))
    };
    let files: Vec<String> = offers.iter().find(|(m, _)| m == model::URI_LIST).and_then(|(_, c)| if let model::OfferContent::Text(t) = c { Some(t.lines().map(str::to_string).collect()) } else { None }).unwrap_or_default();
    cx.background_executor()
        .spawn(async move {
            let mut sources: Vec<(Vec<u8>, Option<String>)> = Vec::new();
            for (mime, content) in offers {
                let bytes = match content {
                    model::OfferContent::Text(t) => t.into_bytes(),
                    model::OfferContent::File(p) => match std::fs::read(&p) {
                        Ok(b) => b,
                        Err(e) => {
                            tracing::warn!("stash: copying {}: {e}", p.display());
                            continue;
                        }
                    },
                };
                sources.push((bytes, Some(mime)));
            }
            if !files.is_empty() && files.iter().all(|f| f.starts_with("file://")) {
                sources.push((format!("copy\n{}", files.join("\n")).into_bytes(), Some("x-special/gnome-copied-files".into())));
            }
            if let Err(e) = mandara_services::clipboard::serve_all(sources) {
                tracing::warn!("stash: copy: {e}");
            }
        })
        .detach();
}

/// Opens an item with its app (a link in the browser).
pub fn open_item(item: &Item, shelf: u64, cx: &mut App) {
    match &item.kind {
        ItemKind::File { path, .. } => crate::opener::open_path(path, cx),
        ItemKind::Image { blob, .. } | ItemKind::Text { blob, .. } | ItemKind::Data { blob, .. } => crate::opener::open_path(&store::blob_path(shelf, blob), cx),
        ItemKind::Url { url, .. } => {
            let url = url.clone();
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = mandara_services::session::open_uri(&url) {
                        tracing::warn!("stash: opening {url}: {e}");
                    }
                })
                .detach();
        }
    }
}

/// Shows an item in its folder: selected there, where the file manager can.
pub fn reveal(item: &Item, shelf: u64, cx: &mut App) {
    let path = match &item.kind {
        ItemKind::File { path, .. } => path.clone(),
        ItemKind::Image { blob, .. } | ItemKind::Text { blob, .. } | ItemKind::Data { blob, .. } => store::blob_path(shelf, blob),
        ItemKind::Url { .. } => return,
    };
    crate::opener::show_in_folder(&path, cx);
}

/// Fetches the picture a link points at (HTTPS, size-capped) and turns the
/// link into a picture item.
pub fn fetch_picture(shelf: u64, item: u64, cx: &mut App) {
    let Some(url) = entity_ref(cx).and_then(|e| e.read(cx).state.shelf(shelf).and_then(|s| s.item(item)).and_then(|i| if let ItemKind::Url { url, .. } = &i.kind { Some(url.clone()) } else { None })) else { return };
    let dir = store::shelf_dir(shelf);
    busy(shelf, 1, cx);
    let task = cx.background_executor().spawn(async move { ingest::fetch_picture(&dir, &url) });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            busy(shelf, -1, cx);
            match result {
                Ok(kind) => {
                    change(cx, |s, _| {
                        if let Some(i) = s.state.shelf_mut(shelf).and_then(|sh| sh.items.iter_mut().find(|i| i.id == item)) {
                            i.kind = kind;
                        }
                    });
                }
                Err(e) => note(shelf, tf("Couldn't fetch the picture: {error}", &[("error", &e)]), cx),
            }
        });
    })
    .detach();
}

/// Fetches a link's site icon (HTTPS, on your click).
pub fn fetch_icon(shelf: u64, item: u64, cx: &mut App) {
    let Some(url) = entity_ref(cx).and_then(|e| e.read(cx).state.shelf(shelf).and_then(|s| s.item(item)).and_then(|i| if let ItemKind::Url { url, .. } = &i.kind { Some(url.clone()) } else { None })) else { return };
    let dir = store::shelf_dir(shelf);
    busy(shelf, 1, cx);
    let task = cx.background_executor().spawn(async move { ingest::fetch_icon(&dir, &url) });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            busy(shelf, -1, cx);
            match result {
                Ok(blob) => {
                    change(cx, |s, _| {
                        if let Some(ItemKind::Url { icon, .. }) = s.state.shelf_mut(shelf).and_then(|sh| sh.items.iter_mut().find(|i| i.id == item)).map(|i| &mut i.kind) {
                            *icon = Some(blob);
                        }
                    });
                }
                Err(e) => note(shelf, tf("Couldn't load the site's icon: {error}", &[("error", &e)]), cx),
            }
        });
    })
    .detach();
}

/// Decodes queued tile pictures, one at a time off the UI thread; each lands
/// as it is ready. Results for pictures released meanwhile are dropped.
pub(crate) fn kick_thumbs(cx: &mut App) {
    const RESULTS_QUEUED: usize = 1;
    let Some(e) = entity_ref(cx) else { return };
    let Some(first) = e.update(cx, |s, _| s.thumbs.queue.start()) else { return };
    let weak = e.downgrade();
    cx.spawn(async move |cx| {
        let mut batch = Some(first);
        while let Some(pending) = batch {
            let generation = pending.generation();
            let (tx, rx) = async_channel::bounded(RESULTS_QUEUED);
            let task = cx.background_executor().spawn(async move {
                pending.run(|job: thumbs::Job| (job.key, thumbs::decode(&job.path, job.key)), tx).await;
            });
            while let Ok((key, image)) = rx.recv().await {
                let Some(e) = weak.upgrade() else { break };
                cx.update(|cx| {
                    let mut dropped = Vec::new();
                    e.update(cx, |s, cx| {
                        if s.thumbs.queue.current(generation) {
                            s.thumbs.land(key, image, |i| dropped.push(i));
                            cx.notify();
                        } else if let Some(i) = image {
                            dropped.push(i);
                        }
                    });
                    for i in dropped {
                        cx.drop_image(i, None);
                    }
                });
            }
            drop(rx);
            task.await;
            mandara_services::memory::request_trim();
            let Some(e) = weak.upgrade() else { break };
            batch = cx.update(|cx| e.update(cx, |s, _| s.thumbs.queue.finish()));
        }
    })
    .detach();
}

/// Shelf ids currently protected from eviction or deletion (closed shelves
/// mid-restore plus any source directory awaiting a durable `save_soon` cleanup).
fn protected_shelf_ids(s: &Stash) -> Vec<u64> {
    let mut ids = s.restoring_closed.clone();
    for (from_dir, _, _) in s.pending_cleanups.iter().chain(&s.in_flight_cleanups) {
        if let Some(id) = store::shelf_id_from_dir(from_dir)
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

fn is_current_cache_scan(s: &Stash, session_id: u64, scan_seq: u64) -> bool {
    s.running && s.loaded && s.session_id == session_id && s.last_scan_seq == scan_seq
}

/// Applies `over_limit` only when `session_id` and `scan_seq` match the active
/// loaded session's latest scan, returning whether `over_limit` changed.
fn apply_cache_scan_over_limit(s: &mut Stash, session_id: u64, scan_seq: u64, over: Option<u64>) -> bool {
    if !is_current_cache_scan(s, session_id, scan_seq) || s.over_limit == over {
        return false;
    }
    s.over_limit = over;
    true
}

/// Applies the cache limit off the UI thread in two phases: first scan sizes
/// and candidate evictions without deleting anything, then re-check current
/// protected/open state on the UI thread before removing confirmed folders
/// and stale thumbnails.
fn enforce_cache(cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let limit = settings(cx).max_cache_bytes();
    let started: Option<(u64, u64, Vec<u64>, Vec<(u64, u64)>, Vec<u64>)> = e.update(cx, |s, _| {
        if !s.running || !s.loaded || s.session_id == 0 {
            return None;
        }
        s.last_scan_seq = s.last_scan_seq.wrapping_add(1);
        Some((
            s.session_id,
            s.last_scan_seq,
            s.state.shelves.iter().map(|sh| sh.id).collect(),
            s.state.closed.iter().map(|c| (c.shelf.id, c.closed)).collect(),
            protected_shelf_ids(s),
        ))
    });
    let Some((session_id, scan_seq, open, closed, protected)) = started else { return };
    let scan_task = cx.background_executor().spawn(async move {
        store::plan_eviction_scan(&open, &closed, &protected, limit)
    });
    cx.spawn(async move |cx| {
        let (plan, open_bytes, orphan_ids) = scan_task.await;
        let deletions = cx.update(|cx| {
            let e = entity_ref(cx)?;
            let (confirmed_evict, confirmed_orphans) = {
                let s = e.read(cx);
                if !is_current_cache_scan(s, session_id, scan_seq) {
                    return None;
                }
                let protected_now = protected_shelf_ids(s);
                let open_now: std::collections::HashSet<u64> = s.state.shelves.iter().map(|sh| sh.id).collect();
                let closed_now: std::collections::HashSet<u64> = s.state.closed.iter().map(|c| c.shelf.id).collect();
                let confirmed_evict: Vec<u64> = plan
                    .evict
                    .into_iter()
                    .filter(|id| !protected_now.contains(id) && !open_now.contains(id))
                    .collect();
                let confirmed_orphans: Vec<u64> = orphan_ids
                    .into_iter()
                    .filter(|id| !protected_now.contains(id) && !open_now.contains(id) && !closed_now.contains(id))
                    .collect();
                (confirmed_evict, confirmed_orphans)
            };
            if !confirmed_evict.is_empty() {
                tracing::info!("stash: cache limit: evicted closed shelves {confirmed_evict:?}");
                change(cx, |s, _| s.state.closed.retain(|c| !confirmed_evict.contains(&c.shelf.id)));
                mandara_services::memory::request_trim();
            }
            let live_items: std::collections::HashSet<u64> = e.update(cx, |s, cx| {
                let over = plan.over_with_open.then_some(open_bytes);
                if apply_cache_scan_over_limit(s, session_id, scan_seq, over) {
                    cx.notify();
                }
                s.state
                    .shelves
                    .iter()
                    .chain(s.state.closed.iter().map(|c| &c.shelf))
                    .flat_map(|sh| sh.items.iter().map(|i| i.id))
                    .collect()
            });
            let mut dirs = confirmed_evict;
            dirs.extend(confirmed_orphans);
            Some((dirs, live_items))
        });
        if let Some((dirs, live_items)) = deletions {
            cx.background_executor()
                .spawn(async move {
                    for id in dirs {
                        store::remove_shelf_dir(id);
                    }
                    store::purge_stale_thumbs(&live_items, store::THUMBS_CACHE_MAX_BYTES);
                    mandara_services::memory::request_trim();
                })
                .await;
        }
    })
    .detach();
}

// ── Outputs ──────────────────────────────────────────────────────────────

fn outputs(cx: &App) -> Vec<mandara_core::OutputGeometry> {
    cx.try_global::<crate::overlays::Outputs>().map(|o| o.0.clone()).unwrap_or_default()
}

fn output_size(name: &str, cx: &App) -> (f32, f32) {
    outputs(cx).iter().find(|o| o.name == name).filter(|o| o.has_size()).map(|o| (o.width as f32, o.height as f32)).unwrap_or_else(|| crate::overlays::primary_output_size(cx))
}

// ── Bar item, tray, commands ─────────────────────────────────────────────

/// The item count on a minimized shelf's tray icon: size and inset.
const TRAY_COUNT_PX: f32 = 8.0;
const TRAY_COUNT_INSET: f32 = 1.0;
/// Bar chip size.
const BAR_ICON_PX: f32 = 15.0;
const BAR_GAP_PX: f32 = 5.0;

fn counts(cx: &App) -> (usize, usize, usize) {
    entity_ref(cx).map_or((0, 0, 0), |e| {
        let s = &e.read(cx).state;
        (s.shelves.len(), s.shelves.iter().filter(|x| x.minimized).count(), s.item_count())
    })
}

/// The bar item's click: brings minimized shelves back, else minimizes the
/// shown ones, or makes the first shelf.
fn bar_click(cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let (minimized, shown): (Vec<u64>, Vec<u64>) = {
        let s = &e.read(cx).state;
        (s.shelves.iter().filter(|x| x.minimized).map(|x| x.id).collect(), s.shelves.iter().filter(|x| !x.minimized).map(|x| x.id).collect())
    };
    if !minimized.is_empty() {
        minimized.into_iter().for_each(|id| restore_shelf(id, cx));
    } else if !shown.is_empty() {
        shown.into_iter().for_each(|id| minimize(id, cx));
    } else {
        new_shelf(None, None, Origin::Asked, cx);
    }
}

fn bar_view(palette: &MandaraPalette, cx: &mut App) -> AnyElement {
    let (shelves, minimized, items) = counts(cx);
    let to_bar = cfg_stash::minimize_to(crate::state::config(cx).read(cx).get()).bar();
    let label = if shelves == 0 { None } else { Some(items) };
    div()
        .id("stash-bar")
        .flex()
        .items_center()
        .gap(px(BAR_GAP_PX))
        .child(crate::icons::icon("stash", crate::style::bar_icon(BAR_ICON_PX), if minimized > 0 && to_bar { palette.primary } else { palette.on_surface }))
        .when_some(label, |el, n| el.child(div().font_features(crate::fonts::tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(n.to_string())))
        .drag_over::<ExternalPaths>(move |s, _, _, _| s.opacity(0.7))
        .drag_over::<ExternalData>(move |s, _, _, _| s.opacity(0.7))
        .on_drop(|paths: &ExternalPaths, _, cx| {
            if let Some(id) = target_shelf(cx) {
                drop_paths(id, paths, None, cx);
            }
        })
        .on_drop(|data: &ExternalData, _, cx| {
            if let Some(id) = target_shelf(cx) {
                drop_data(id, data, None, cx);
            }
        })
        .into_any_element()
}

/// Minimized shelves for the tray (when they go there).
pub fn tray_cells(palette: &MandaraPalette, cell: f32, icon_px: f32, cx: &mut App) -> Vec<AnyElement> {
    if !running(cx) || !cfg_stash::minimize_to(crate::state::config(cx).read(cx).get()).tray() {
        return Vec::new();
    }
    let Some(e) = entity_ref(cx) else { return Vec::new() };
    let shelves: Vec<(u64, usize)> = e.read(cx).state.shelves.iter().filter(|s| s.minimized).map(|s| (s.id, s.items.len())).collect();
    let hover = palette.on_surface.with_alpha(crate::kit::alpha::HOVER);
    shelves
        .into_iter()
        .map(|(id, n)| {
            div()
                .id(("stash-tray", id as usize))
                .size(px(cell))
                .flex_none()
                .rounded(px(crate::style::radius(6.0)))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover.hsla()))
                .child(crate::icons::icon("stash", icon_px, palette.primary))
                .child(div().absolute().top(px(TRAY_COUNT_INSET)).right(px(TRAY_COUNT_INSET)).text_size(px(TRAY_COUNT_PX)).text_color(palette.on_surface_variant.hsla()).child(n.to_string()))
                .on_click(move |_, _, cx| restore_shelf(id, cx))
                .into_any_element()
        })
        .collect()
}

/// Shelves as `stash list` reports them.
fn list_json(s: &StashState) -> serde_json::Value {
    json!({
        "shelves": s.shelves.iter().map(|sh| json!({
            "id": sh.id,
            "output": sh.output,
            "x": sh.x, "y": sh.y, "width": sh.w, "height": sh.h,
            "view": sh.view.id(),
            "minimized": sh.minimized,
            "items": sh.items.iter().map(|i| json!({"id": i.id, "kind": i.kind.id(), "title": i.title()})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "closed": s.closed.iter().map(|c| json!({"id": c.shelf.id, "items": c.shelf.items.len(), "closed": c.closed})).collect::<Vec<_>>(),
    })
}

fn status_json(cx: &mut App) -> serde_json::Value {
    let cfg = crate::state::config(cx).read(cx).get();
    let ctx = edge_context(cx);
    let states = cfg_stash::catcher_states(cfg, ctx);
    let s = settings(cx);
    let (shelves, minimized, items) = counts(cx);
    let (thumb_bytes, thumbs) = entity_ref(cx).map_or((0, 0), |e| (e.read(cx).thumbs.bytes(), e.read(cx).thumbs.len()));
    json!({
        "running": running(cx),
        "shelves": shelves,
        "minimized": minimized,
        "items": items,
        "shake": cfg_stash::SHAKE_LEVELS[usize::from(s.shake).min(3)],
        "catchers": ScreenEdge::ALL.iter().map(|e| json!({"edge": e.id(), "catcher": states[e.index()]})).collect::<Vec<_>>(),
        "corners": cfg_stash::corner_users(cfg, ctx).iter().map(|c| c.corner.id()).collect::<Vec<_>>(),
        "thumbnails": thumbs,
        "thumbnail_bytes": thumb_bytes,
        "over_limit_bytes": entity_ref(cx).and_then(|e| e.read(cx).over_limit),
        "cache_limit_mib": s.max_cache_mib,
    })
}

/// The compositor, for the edge rules.
pub fn edge_context(cx: &App) -> cfg_stash::EdgeContext {
    // Before the hub exists (start-up), the environment says which one.
    let kind = match cx.try_global::<crate::hub::GlobalHub>() {
        Some(hub) => hub.0.read(cx).compositor.as_ref().map(|c| c.kind()),
        None => mandara_compositor::detected(),
    };
    cfg_stash::EdgeContext { niri: kind == Some(mandara_compositor::CompositorKind::Niri), kwin: kind == Some(mandara_compositor::CompositorKind::KWin) }
}

fn require_running(cx: &App) -> Result<(), String> {
    if running(cx) && entity_ref(cx).is_some_and(|e| e.read(cx).loaded) { Ok(()) } else { Err(t("Stash is still loading its shelves; try again in a moment").to_string()) }
}

fn targets(arg: Option<&str>, cx: &App) -> Result<Vec<u64>, String> {
    let target = model::parse_target(arg)?;
    let ids = entity_ref(cx).map(|e| model::resolve_target(&e.read(cx).state, target)).unwrap_or_default();
    if ids.is_empty() {
        return Err(match target {
            Target::One(id) => tf("No shelf {id}; see `mandara msg stash list`", &[("id", &id)]),
            _ => t("No shelves").to_string(),
        });
    }
    Ok(ids)
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Stash"), tk("Floating shelves you drag anything onto and back out of"), Some(Zone::Right)).opt_in(), |window, cx, _panel_cx| {
        let e = entity(cx);
        let bar = super::model_view(None, |palette, _, cx| bar_view(palette, cx), window, cx);
        // Stash speaks for every shelf change (a picture ready, a selection,
        // a drag passing over); the bar shows the counts alone.
        let mut shown = counts(cx);
        super::follow_with(
            &bar,
            &e,
            move |_, cx| {
                let now = counts(cx);
                std::mem::replace(&mut shown, now) != now
            },
            cx,
        );
        PluginInstance {
            bar: Some(bar),
            panel: None,
            sidebar: None,
            on_click: Some(Rc::new(|_, cx| bar_click(cx))),
            on_secondary_click: Some(Rc::new(|_, cx| bar_click(cx))),
        }
    });
    let cmd = |path: &'static str, about: &'static str, f: fn(&mandara_plugins::Args, &mut App) -> Result<serde_json::Value, String>| CommandSpec::new(path, about, f);
    r.command(ID, cmd("stash", tk("Stash's state: shelves, items, shake and edge catchers"), |_, cx| Ok(status_json(cx))).example("stash"));
    r.command(
        ID,
        cmd("stash new", tk("Open a new shelf (in the middle of the focused output, or at x y)"), |a, cx| {
            require_running(cx)?;
            let at = match (a.get(0), a.get(1)) {
                (Some(x), Some(y)) => Some((x.parse::<f32>().map_err(|e| e.to_string())?, y.parse::<f32>().map_err(|e| e.to_string())?)),
                _ => None,
            };
            let output = a.get(2).map(str::to_string);
            let id = new_shelf(output, at, Origin::Asked, cx).ok_or_else(|| t("Stash is off").to_string())?;
            Ok(json!({"shelf": id}))
        })
        .arg(ArgSpec::optional("x", ArgKind::Number, tk("centre, logical px from the output's left")))
        .arg(ArgSpec::optional("y", ArgKind::Number, tk("centre, logical px from the output's top")))
        .arg(ArgSpec::optional("output", ArgKind::String, tk("output name (default: the focused one)")))
        .example("stash new")
        .example("stash new 400 300 DP-1"),
    );
    r.command(ID, cmd("stash list", tk("Shelves and their items (and closed shelves you can restore)"), |_, cx| Ok(entity_ref(cx).map(|e| list_json(&e.read(cx).state)).unwrap_or_default())).example("stash list"));
    for (path, about, act) in [
        ("stash show", tk("Show minimized shelves (id, last or all)"), 0u8),
        ("stash hide", tk("Minimize shelves (id, last or all)"), 1),
    ] {
        let spec = CommandSpec::new(path, about, move |a, cx| {
            require_running(cx)?;
            let ids = targets(a.get(0), cx)?;
            for id in &ids {
                if act == 0 { restore_shelf(*id, cx) } else { minimize(*id, cx) }
            }
            Ok(json!({"shelves": ids}))
        })
        .arg(ArgSpec::optional("shelf", ArgKind::String, tk("a shelf id, last (default) or all")));
        r.command(ID, spec.example(if act == 0 { "stash show all" } else { "stash hide 3" }));
    }
    r.command(
        ID,
        cmd("stash close", tk("Close shelves; their items can be restored until the cache limit evicts them (--empty: delete them now)"), |a, cx| {
            require_running(cx)?;
            let empty = a.0.iter().any(|w| w == "--empty");
            let ids = targets(a.0.iter().find(|w| *w != "--empty").map(String::as_str), cx)?;
            for id in &ids {
                close(*id, empty, cx);
            }
            Ok(json!({"closed": ids, "emptied": empty}))
        })
        .arg(ArgSpec::optional("shelf", ArgKind::String, tk("a shelf id, last (default) or all")))
        .arg(ArgSpec::optional("mode", ArgKind::String, tk("--empty to delete the items instead of keeping them restorable")))
        .example("stash close 2")
        .example("stash close all --empty"),
    );
    r.command(
        ID,
        cmd("stash clear", tk("Remove every item from shelves (they stay open)"), |a, cx| {
            require_running(cx)?;
            let ids = targets(a.get(0), cx)?;
            for id in &ids {
                clear(*id, Vec::new(), cx);
            }
            Ok(json!({"cleared": ids}))
        })
        .arg(ArgSpec::optional("shelf", ArgKind::String, tk("a shelf id, last (default) or all")))
        .example("stash clear 1"),
    );
    r.command(
        ID,
        cmd("stash restore", tk("Reopen a closed shelf with its items (the last one closed by default)"), |a, cx| {
            require_running(cx)?;
            let id = match a.get(0) {
                Some(s) => Some(s.trim_start_matches('#').parse::<u64>().map_err(|e| e.to_string())?),
                None => None,
            };
            let existing = entity_ref(cx).and_then(|e| e.read(cx).state.latest());
            let (back, was_minimized, merge) = change(cx, |s, _| {
                if let Some(primary) = existing {
                    let Some((closed_id, items)) = pick_closed_for_restore(&s.state, &s.restoring_closed, id) else {
                        return (None, false, None);
                    };
                    s.restoring_closed.push(closed_id);
                    let was_minimized = set_only_shown_shelf(&mut s.state, primary);
                    s.ui.entry(primary).or_default().opened = Some(Instant::now());
                    return (Some(primary), was_minimized, Some((closed_id, primary, items)));
                }
                let Some((closed_id, _)) = pick_closed_for_restore(&s.state, &s.restoring_closed, id) else {
                    return (None, false, None);
                };
                let back = s.state.restore(Some(closed_id));
                if let Some(b) = back {
                    set_only_shown_shelf(&mut s.state, b);
                    s.ui.insert(b, ShelfUi { opened: Some(Instant::now()), ..ShelfUi::default() });
                }
                (back, false, None)
            })
            .unwrap_or((None, false, None));
            let back = back.ok_or_else(|| t("No closed shelf to restore").to_string())?;
            if let Some((closed_id, primary, items)) = merge {
                if was_minimized {
                    resolve_icons(None, cx);
                }
                let session_id = entity_ref(cx).map_or(0, |e| e.read(cx).session_id);
                let from_dir = store::shelf_dir(closed_id);
                let to_dir = store::shelf_dir(primary);
                let from_dir_for_bg = from_dir.clone();
                let task = cx.background_executor().spawn(async move { store::stage_item_blobs(&from_dir_for_bg, &to_dir, &items) });
                cx.spawn(async move |cx| {
                    let reloc = task.await;
                    cx.update(|cx| {
                        let running_and_loaded = entity_ref(cx).is_some_and(|e| {
                            let s = e.read(cx);
                            s.running && s.loaded && s.session_id == session_id
                        });
                        if !running_and_loaded {
                            let destinations = reloc.staged_destinations;
                            if !destinations.is_empty() {
                                cx.background_executor()
                                    .spawn(async move { store::rollback_staged_destinations(&destinations) })
                                    .detach();
                            }
                            return;
                        }
                        let outcome = change(cx, |s, _| {
                            s.restoring_closed.retain(|cid| *cid != closed_id);
                            let out = apply_staged_restore(&mut s.state, closed_id, primary, &from_dir, reloc);
                            if let RestoreOutcome::Merged { cleanup: Some(cleanup), .. } = &out {
                                s.pending_cleanups.push(cleanup.clone());
                            }
                            for id in s.state.trim_closed_preserving(&protected_shelf_ids(s)) {
                                s.pending_cleanups.push((store::shelf_dir(id), Vec::new(), true));
                            }
                            out
                        })
                        .unwrap_or(RestoreOutcome::Cancelled { staged_destinations: Vec::new() });
                        match outcome {
                            RestoreOutcome::Merged { added_ids, .. } => {
                                if !added_ids.is_empty() {
                                    resolve_icons(Some(added_ids), cx);
                                }
                                enforce_cache(cx);
                            }
                            RestoreOutcome::Cancelled { staged_destinations } if !staged_destinations.is_empty() => {
                                cx.background_executor()
                                    .spawn(async move { store::rollback_staged_destinations(&staged_destinations) })
                                    .detach();
                            }
                            _ => {}
                        }
                    });
                })
                .detach();
            } else {
                resolve_icons(None, cx);
            }
            Ok(json!({"shelf": back}))
        })
        .arg(ArgSpec::optional("shelf", ArgKind::String, tk("a closed shelf's id (see `stash list`)")))
        .example("stash restore"),
    );
    r.command(
        ID,
        cmd("stash add", tk("Add files, a link or text (text:…) to a shelf"), |a, cx| {
            require_running(cx)?;
            let (target, rest): (Option<&str>, &[String]) = match a.0.first().map(String::as_str) {
                Some(first) if model::parse_target(Some(first)).is_ok() && a.0.len() > 1 => (Some(first), &a.0[1..]),
                _ => (None, &a.0[..]),
            };
            if rest.is_empty() {
                return Err(t("Nothing to add").to_string());
            }
            let shelf = match target {
                Some(t) => targets(Some(t), cx)?[0],
                None => target_shelf(cx).ok_or_else(|| t("Stash is off").to_string())?,
            };
            let dir = store::shelf_dir(shelf);
            let copy = settings(cx).copy_images;
            let args: Vec<AddArg> = rest.iter().map(|w| model::parse_add(w)).collect();
            let n = args.len();
            let task = cx.background_executor().spawn(async move {
                let mut kinds = Vec::new();
                let mut paths = Vec::new();
                for arg in args {
                    match arg {
                        AddArg::Path(p) => paths.push(p),
                        AddArg::Link(url) => kinds.push(ItemKind::Url { url, title: None, icon: None }),
                        AddArg::Text(text) => match ingest::text_item(&dir, &text, None) {
                            Ok(k) => kinds.push(k),
                            Err(e) => tracing::warn!("stash add: {e}"),
                        },
                    }
                }
                kinds.extend(ingest::from_paths(&dir, &paths, copy));
                kinds
            });
            cx.spawn(async move |cx| {
                let kinds = task.await;
                cx.update(|cx| add_items(shelf, kinds, None, cx));
            })
            .detach();
            Ok(json!({"shelf": shelf, "adding": n}))
        })
        .arg(ArgSpec::optional("shelf", ArgKind::String, tk("a shelf id (default: the newest shelf)")))
        .arg(ArgSpec::optional("items", ArgKind::String, tk("paths, file:// or https:// links, or text:…")))
        .example("stash add ~/Downloads/report.pdf")
        .example("stash add 2 https://example.org text:remember this"),
    );
}

#[derive(Debug, PartialEq, Eq)]
enum RestoreOutcome {
    Merged {
        added_ids: Vec<u64>,
        cleanup: Option<(PathBuf, Vec<PathBuf>, bool)>,
    },
    Cancelled {
        staged_destinations: Vec<PathBuf>,
    },
}

fn pick_closed_for_restore(state: &StashState, restoring_closed: &[u64], id: Option<u64>) -> Option<(u64, Vec<Item>)> {
    let closed = match id {
        Some(cid) => (!restoring_closed.contains(&cid)).then(|| state.closed.iter().find(|c| c.shelf.id == cid)).flatten()?,
        None => state.closed.iter().rev().find(|c| !restoring_closed.contains(&c.shelf.id))?,
    };
    Some((closed.shelf.id, closed.shelf.items.clone()))
}

fn apply_staged_restore(state: &mut StashState, closed_id: u64, primary: u64, from_dir: &std::path::Path, mut reloc: store::StagedRelocation) -> RestoreOutcome {
    let closed_ix = state.closed.iter().position(|c| c.shelf.id == closed_id);
    let primary_ix = state.shelves.iter().position(|sh| sh.id == primary);
    let (Some(closed_ix), Some(primary_ix)) = (closed_ix, primary_ix) else {
        return RestoreOutcome::Cancelled { staged_destinations: reloc.staged_destinations };
    };
    // Files may have moved while the rest was copied: they are as the closed
    // shelf has them now.
    let mut files: HashMap<u64, Item> = std::mem::take(&mut state.closed[closed_ix].shelf.items).into_iter().filter(|i| matches!(i.kind, ItemKind::File { .. })).map(|i| (i.id, i)).collect();
    for item in &mut reloc.moved_items {
        if let Some(now) = files.remove(&item.id) {
            *item = now;
        }
    }
    let added_ids: Vec<u64> = reloc.moved_items.iter().map(|i| i.id).collect();
    state.shelves[primary_ix].items.extend(reloc.moved_items);
    let all_moved = reloc.unmoved_items.is_empty();
    if all_moved {
        state.closed.remove(closed_ix);
    } else {
        state.closed[closed_ix].shelf.items = reloc.unmoved_items;
    }
    let cleanup = (all_moved || !reloc.staged_sources.is_empty()).then(|| (from_dir.to_path_buf(), reloc.staged_sources, all_moved));
    RestoreOutcome::Merged { added_ids, cleanup }
}

/// What the bar shows for a minimized shelf count (for tests).
pub fn minimize_targets(to: MinimizeTo) -> (bool, bool) {
    (to.bar(), to.tray())
}

#[cfg(test)]
mod tests;
