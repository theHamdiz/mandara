//! Third-party plugins: every plugin found in the plugin directories
//! (`~/.local/share/mandara/plugins-dev`, `…/plugins`, `$XDG_DATA_DIRS/
//! mandara/plugins`) is registered like a built-in. Its WebAssembly
//! component is loaded on first use; one instance backs its bar item, panel
//! and sidebar card. Views come back as a node tree rendered with Mandara's
//! own styling, so third-party plugins look native.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;

use gpui::BorrowAppContext as _;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, App, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder as _, px, size};
use mandara_config::desktop_cards as dc;
use mandara_core::ToGpui;
use mandara_plugins::wasm::{self, Discovered, Palette, Source, Tone, WasmPlugin};
use mandara_plugins::{PanelSpec, PluginInstance, PluginManifest, PluginOrigin, PluginRegistry};
use mandara_theme::{Color, MandaraPalette};

use super::plugin_view::{self as plugin_view, Frame};
use super::model_view;
use super::panel_fx::{ViewSet, redraw_in};
use crate::components::notice::{Level, notice};
use crate::bidi::Bidi as _;
use crate::icons::icon;
use crate::kit::{text, tokens};
use crate::state::config;
use mandara_plugins::extension::Access;
use mandara_plugins::wasm::{Activation, EventValue, PluginEvent, RenderContext, SurfaceKind};

mod brokers;
pub(crate) use brokers::camera_picture;
mod reload;
pub(crate) mod launcher_updates;
pub use reload::Reload as ReloadState;
pub(crate) use brokers::{live, state_changed};
pub use brokers::relay::{ShellRelay, command as relay_live_wallpaper};
pub use brokers::settings::{RelayError as SettingsRelayError, SettingsRelay, command as relay_settings};

pub(crate) type Shared = Rc<RefCell<Option<WasmPlugin>>>;

/// Recommended default and shortest refresh while reduce motion is on.
const MIN_REFRESH_MS: u64 = 250;
/// Shortest refresh at full motion (~one animation frame, like the progress pill).
const REFRESH_MIN_MOTION_MS: u64 = 33;

/// Shortest `refresh-ms` the host enforces for one motion setting.
fn plugin_refresh_floor(reduced_motion: bool) -> u64 {
    if reduced_motion { MIN_REFRESH_MS } else { REFRESH_MIN_MOTION_MS }
}

/// Clamps a plugin's `refresh-ms` (`0` = event-driven only).
fn clamp_plugin_refresh_ms(refresh_ms: u32, reduced_motion: bool) -> Option<u64> {
    if refresh_ms == 0 {
        return None;
    }
    Some(u64::from(refresh_ms).max(plugin_refresh_floor(reduced_motion)))
}

/// Clamps a plugin's `refresh-ms` for the next redraw while its surface is
/// visible. Evaluated each frame so reduce motion applies live.
fn plugin_refresh_interval(refresh_ms: u32, cx: &App) -> Option<Duration> {
    let reduced = cx.reduce_motion() || config(cx).read(cx).get().motion.reduced(mandara_core::spring::system_reduced_motion());
    clamp_plugin_refresh_ms(refresh_ms, reduced).map(Duration::from_millis)
}

/// Padding inside third-party panels (their size is plugin.toml's `[panel]`).
const PANEL_PAD_PX: f32 = tokens::LG;
/// The panel's "whose is this" line is quieter than muted text.
const ATTRIBUTION_ALPHA: f32 = 0.75;

thread_local! {
    /// One loaded instance per plugin id (bar, panel and card share it).
    static LOADED: RefCell<HashMap<String, Shared>> = RefCell::new(HashMap::new());
    /// Why a plugin failed to load (`{err:#}`), for `plugins list` and
    /// Studio → Plugins → Local.
    static LOAD_ERRORS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// Every drawn surface of each plugin (bar, panel, card, desktop
    /// widgets, Studio tabs): a click or a broker reply re-renders them all.
    static VIEWS: RefCell<HashMap<String, ViewSet>> = RefCell::new(HashMap::new());
}

thread_local! {
    /// Each plugin's own catalogs, for the names Mandara shows outside its
    /// views (Studio tab titles, launcher provider names); a language loads
    /// once, on first use.
    static CATALOGS: RefCell<HashMap<String, wasm::PluginCatalogs>> = RefCell::new(HashMap::new());
}

/// `text` translated with plugin `d`'s catalog.
fn translated(d: &Discovered, text: &str) -> String {
    CATALOGS.with(|c| c.borrow_mut().entry(d.id.clone()).or_insert_with(|| wasm::PluginCatalogs::new(&d.dir)).translate(text))
}

/// The views of plugin `id` (made on first use; dropped views fall out).
pub(crate) fn views_of(id: &str) -> ViewSet {
    VIEWS.with(|v| v.borrow_mut().entry(id.to_string()).or_default().clone())
}

/// What plugin `d` may do now: its declared permissions, and of those the
/// ones the person granted (`[plugins.grants.<id>]`).
fn access_for(d: &Discovered, cx: &App) -> Access {
    Access::from_grant(&d.permissions, config(cx).read(cx).get().plugins.grants.get(&d.id))
}

thread_local! {
    /// Follows the config so a grant revoked in Studio applies to every
    /// loaded plugin at once, drawn or not.
    static GRANT_WATCH: RefCell<Option<gpui::Subscription>> = const { RefCell::new(None) };
}

/// Starts following grants (once; it costs nothing until the config changes).
pub(crate) fn watch_grants(cx: &mut App) {
    if GRANT_WATCH.with(|w| w.borrow().is_some()) {
        return;
    }
    let subscription = cx.observe(&config(cx), |_, cx| apply_grants(cx));
    GRANT_WATCH.with(|w| *w.borrow_mut() = Some(subscription));
}

/// Applies the config's grants to every loaded plugin: what lost its grant
/// is closed now (subscriptions, timers, queued requests, image handles).
fn apply_grants(cx: &mut App) {
    let loaded: Vec<(String, Shared)> = LOADED.with(|l| l.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    let mut changed_plugins = Vec::new();
    for (id, shared) in loaded {
        let Some(d) = discovered(&id) else { continue };
        let enabled = cx.global::<PluginRegistry>().is_enabled(&id, &config(cx).read(cx).get().plugins);
        let access = if enabled { access_for(&d, cx) } else { Access::default() };
        let changed = shared.borrow_mut().as_mut().is_some_and(|p| p.set_access(access));
        if changed {
            after_call(&id, &shared, cx);
            views_of(&id).notify(cx);
            changed_plugins.push(id);
        }
    }
    launcher_updates::notify(&changed_plugins, cx);
}

/// Apply permission and enablement edits before coalesced observers can miss a revoke/regrant.
pub(crate) fn config_changed(before: &mandara_config::ShellConfig, after: &mandara_config::ShellConfig, cx: &mut App) {
    if before.plugins.grants != after.plugins.grants || before.plugins.enabled != after.plugins.enabled || before.plugins.disabled != after.plugins.disabled {
        apply_grants(cx);
    }
    // Desktop widgets only re-render when something notifies them; bar/panel
    // surfaces often hide this by redrawing for other reasons. Push settings
    // and wake every registered view as soon as `[plugins.settings]` changes.
    if before.plugins.settings != after.plugins.settings {
        apply_settings(cx);
    }
    live::config_changed(before, after, cx);
}

/// Re-read each loaded plugin's settings from the config and redraw its views
/// (bar, panel, sidebar, desktop widgets, Studio tabs).
fn apply_settings(cx: &mut App) {
    let loaded: Vec<(String, Shared)> = LOADED.with(|l| l.borrow().iter().map(|(id, shared)| (id.clone(), shared.clone())).collect());
    if loaded.is_empty() {
        return;
    }
    let snapshot = config(cx).read(cx).snapshot();
    let mut changed_plugins = Vec::new();
    for (id, shared) in loaded {
        let Some(d) = discovered(&id) else { continue };
        let current = settings_for(&d, cx);
        let instance = Rc::as_ptr(&shared) as usize;
        FOLLOWED.with(|f| f.borrow_mut().insert(id.clone(), (std::sync::Arc::downgrade(&snapshot), instance)));
        let mut pushed = false;
        if let Some(p) = shared.borrow_mut().as_mut()
            && p.settings() != &current
        {
            p.set_settings(current);
            pushed = true;
        }
        if pushed {
            after_call(&id, &shared, cx);
        }
        // Always notify: a desktop widget may need `desktop-widget()` again
        // even when the resolved map matched (plugin re-reads `host::setting`).
        views_of(&id).notify(cx);
        changed_plugins.push(id);
    }
    launcher_updates::notify(&changed_plugins, cx);
}

/// The loaded instance of plugin `id`, if it is loaded.
pub(crate) fn loaded(id: &str) -> Option<Shared> {
    LOADED.with(|l| l.borrow().get(id).cloned())
}

/// The registered plugin `id` (shared: renders and launcher queries look
/// it up, and its manifest is not copied for that).
pub(crate) fn discovered(id: &str) -> Option<Rc<Discovered>> {
    DISCOVERED.with(|m| m.borrow().get(id).cloned())
}

/// After a call into the plugin outside rendering: runs the commands it
/// queued, hands its broker requests to the brokers and stops the
/// subscriptions it cancelled.
pub(crate) fn after_call(id: &str, plugin: &Shared, cx: &mut App) {
    let (commands, requests, cancelled, storage) = match plugin.borrow_mut().as_mut() {
        Some(p) => {
            p.flush_replies(&brokers::reply_context());
            (p.take_commands(), p.take_requests(), p.take_cancelled(), p.take_storage_flush())
        }
        None => return,
    };
    if let Some((path, json)) = storage {
        write_storage_later(path, json, cx);
    }
    watch_grants(cx);
    run_commands(id, commands, cx);
    brokers::stop(id, &cancelled, cx);
    if !requests.is_empty() {
        brokers::dispatch(id, requests, cx);
    }
}

/// Which storage snapshot of each file is the newest, and the newest ones
/// whose writes failed: those are kept and tried again with the next write
/// or when a plugin unloads (no timer runs while idle).
#[derive(Default)]
struct StorageWrites {
    newest: HashMap<std::path::PathBuf, u64>,
    unsaved: HashMap<std::path::PathBuf, (u64, std::sync::Arc<str>)>,
}

impl StorageWrites {
    /// A new snapshot of `path`: it supersedes every earlier one.
    fn begin(&mut self, path: &std::path::Path) -> u64 {
        let g = self.newest.entry(path.to_path_buf()).or_insert(0);
        *g += 1;
        *g
    }

    fn is_current(&self, path: &std::path::Path, generation: u64) -> bool {
        self.newest.get(path) == Some(&generation)
    }

    /// Every try failed: keep the snapshot if it is still the newest.
    fn failed(&mut self, path: std::path::PathBuf, generation: u64, json: std::sync::Arc<str>) {
        if self.is_current(&path, generation) {
            self.unsaved.insert(path, (generation, json));
        }
    }

    fn written(&mut self, path: &std::path::Path, generation: u64) {
        if self.unsaved.get(path).is_some_and(|(g, _)| *g <= generation) {
            self.unsaved.remove(path);
        }
    }

    /// The failed snapshots still worth writing (a newer one supersedes).
    fn take_retries(&mut self) -> Vec<(std::path::PathBuf, std::sync::Arc<str>)> {
        let unsaved = std::mem::take(&mut self.unsaved);
        unsaved.into_iter().filter(|(path, (g, _))| self.is_current(path, *g)).map(|(path, (_, json))| (path, json)).collect()
    }
}

static STORAGE_WRITES: std::sync::Mutex<Option<StorageWrites>> = std::sync::Mutex::new(None);

fn storage_writes<R>(f: impl FnOnce(&mut StorageWrites) -> R) -> R {
    f(STORAGE_WRITES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default))
}

/// Writes a plugin's storage file on the background executor. Writes of
/// the same file never land out of order: each carries a generation and
/// only the newest one is written. Snapshots whose writes failed before are
/// tried again first.
fn write_storage_later(path: std::path::PathBuf, json: std::sync::Arc<str>, cx: &mut App) {
    let generation = storage_writes(|w| w.begin(&path));
    retry_unsaved_storage(cx);
    spawn_storage_write(path, generation, json, cx);
}

/// Tries the failed storage writes again (a plugin unloading, or another
/// write starting: the disk may have room again).
fn retry_unsaved_storage(cx: &mut App) {
    retry_unsaved_with(|path, generation, json| spawn_storage_write(path, generation, json, cx));
}

/// Hands each failed snapshot still worth writing to `start`, as a new
/// generation.
fn retry_unsaved_with(mut start: impl FnMut(std::path::PathBuf, u64, std::sync::Arc<str>)) {
    for (path, json) in storage_writes(StorageWrites::take_retries) {
        let generation = storage_writes(|w| w.begin(&path));
        start(path, generation, json);
    }
}

fn spawn_storage_write(path: std::path::PathBuf, generation: u64, json: std::sync::Arc<str>, cx: &mut App) {
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(run_storage_write(path, generation, json, move || executor.timer(STORAGE_RETRY))).detach();
}

/// One snapshot's write: up to [`STORAGE_WRITE_ATTEMPTS`] tries with `wait`
/// between them, skipped once a newer snapshot supersedes it, and kept for
/// a later retry when every try fails.
async fn run_storage_write<W: std::future::Future<Output = ()>>(path: std::path::PathBuf, generation: u64, json: std::sync::Arc<str>, mut wait: impl FnMut() -> W) {
    // Serializes the disk writes; only background tasks take it, so the UI
    // thread never waits on a slow disk.
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    for attempt in 0..STORAGE_WRITE_ATTEMPTS {
        let written = {
            let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
            // A newer snapshot supersedes this one.
            if !storage_writes(|w| w.is_current(&path, generation)) {
                return;
            }
            wasm::write_storage(&path, &json)
        };
        match written {
            Ok(()) => return storage_writes(|w| w.written(&path, generation)),
            Err(err) if attempt + 1 == STORAGE_WRITE_ATTEMPTS => {
                tracing::warn!(target: "mandara::plugin", "writing {}: {err} (kept to try again)", path.display());
                return storage_writes(|w| w.failed(path, generation, json));
            }
            // A transient failure (a full or busy disk): try again.
            Err(_) => wait().await,
        }
    }
}

/// How often a plugin's storage write is tried, and the wait between tries.
const STORAGE_WRITE_ATTEMPTS: u32 = 3;
const STORAGE_RETRY: Duration = Duration::from_millis(500);

/// [`after_call`] from a render: deferred, since rendering must not
/// change the app.
fn after_render(id: &str, plugin: &Shared, cx: &mut App) {
    let pending = plugin.borrow().as_ref().is_some_and(|p| p.has_pending());
    if pending {
        let (id, plugin) = (id.to_string(), plugin.clone());
        cx.defer(move |cx| after_call(&id, &plugin, cx));
    }
}

/// Sends `event` to plugin `id`, runs what it queued and re-renders it.
pub(crate) fn send_event(id: &str, plugin: &Shared, event: &PluginEvent, activation: Activation, cx: &mut App) {
    if let Some(p) = plugin.borrow_mut().as_mut() {
        p.on_event(event, activation);
    }
    after_call(id, plugin, cx);
    views_of(id).notify(cx);
}

/// The event sink for an extension view of plugin `id`: its events come
/// from the view's own input handlers (clicks, keys, typing), the
/// person's gesture. It holds the id alone: a sink is made on every
/// render, and copying the plugin's whole manifest into each one cost a
/// dozen allocations per frame.
pub(crate) fn sink_for(id: Rc<str>) -> plugin_view::Sink {
    sink(id, Activation::User)
}

fn sink(id: Rc<str>, activation: Activation) -> plugin_view::Sink {
    Rc::new(move |event, _window, cx| {
        let plugin = match loaded(&id) {
            Some(plugin) => plugin,
            None => match discovered(&id) {
                Some(d) => instance(&d, cx),
                None => return,
            },
        };
        send_event(&id, &plugin, &event, activation, cx);
    })
}

thread_local! {
    /// Set while an input handler runs what the person chose (a launcher
    /// result they clicked or pressed Enter on): plugin commands and
    /// launcher choices it reaches are their gesture. Nothing else sets
    /// it: `mandara msg` (shortcuts, hooks, scripts), timers and agents run
    /// the same commands as automatic.
    static GESTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` as the person's own input (see [`GESTURE`]). Only input
/// handlers call this.
pub fn as_gesture<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            GESTURE.set(self.0);
        }
    }
    let _restore = Restore(GESTURE.replace(true));
    f()
}

/// Where a plugin command or launcher choice runs from now.
fn activation() -> Activation {
    if GESTURE.get() { Activation::User } else { Activation::Automatic }
}

/// Resolves plugin `id`'s image handles: only ones its live instance
/// issued and whose origin is still granted.
pub(crate) fn images_for(id: Rc<str>) -> plugin_view::Images {
    Rc::new(move |handle, _cx| {
        let plugin = loaded(&id)?;
        let guard = plugin.borrow();
        // A project handle names a folder, not a picture.
        guard.as_ref()?.image(handle).filter(|e| e.origin.is_picture()).cloned()
    })
}

/// What `host::setting` answers for `d`: the defaults its manifest declares
/// (`[[settings]]`), overlaid with `[plugins.settings.<id>]`.
fn settings_for(d: &Discovered, cx: &App) -> serde_json::Map<String, serde_json::Value> {
    let mut settings: serde_json::Map<String, serde_json::Value> = d.settings.iter().map(|s| (s.key.clone(), s.default_json())).collect();
    if let Some(table) = config(cx).read(cx).get().plugins.settings.get(&d.id).and_then(|t| serde_json::to_value(t).ok()).and_then(|v| v.as_object().cloned()) {
        settings.extend(table);
    }
    settings
}

/// The shared instance for `d`, loading it on first use.
fn instance(d: &Discovered, cx: &App) -> Shared {
    if let Some(s) = LOADED.with(|l| l.borrow().get(&d.id).cloned()) {
        return s;
    }
    let settings = settings_for(d, cx);
    let access = access_for(d, cx);
    let loaded = mandara_plugins::guard(&format!("plugin `{}` load", d.id), || WasmPlugin::load(&d.id, &d.dir, &d.entry, settings, access))
        .unwrap_or_else(|| Err(anyhow::anyhow!("loader crashed")));
    let shared: Shared = Rc::new(RefCell::new(match loaded {
        Ok(p) => {
            tracing::info!("loaded plugin `{}` from {}", d.id, d.entry.display());
            Some(p)
        }
        Err(err) => {
            tracing::error!("plugin `{}` failed to load: {err:#}", d.id);
            LOAD_ERRORS.with(|e| e.borrow_mut().insert(d.id.clone(), format!("{err:#}")));
            None
        }
    }));
    LOADED.with(|l| l.borrow_mut().insert(d.id.clone(), shared.clone()));
    shared
}

/// A third-party plugin's runtime state in this process.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", content = "error", rename_all = "kebab-case")]
pub enum LoadState {
    /// Loaded and answering calls.
    Running,
    /// Its component couldn't be loaded or `init` refused.
    Failed(String),
    /// Trapped or ran past its time budget; off until reloaded.
    Disabled(String),
}

/// `None` until the plugin is first shown (loading is lazy).
pub fn load_state(id: &str) -> Option<LoadState> {
    LOADED.with(|l| {
        l.borrow().get(id).map(|s| match &*s.borrow() {
            None => LoadState::Failed(LOAD_ERRORS.with(|e| e.borrow().get(id).cloned()).unwrap_or_else(|| "loader crashed".into())),
            Some(p) => p.disabled.clone().map(LoadState::Disabled).unwrap_or(LoadState::Running),
        })
    })
}

/// Why a plugin isn't running, if it isn't.
pub fn status(id: &str) -> Option<String> {
    load_state(id).map(|s| match s {
        LoadState::Running => "running".into(),
        LoadState::Failed(e) => format!("failed to load: {e}"),
        LoadState::Disabled(r) => format!("disabled after an error: {r}"),
    })
}

/// Whether third-party plugin `id` shows anywhere but the sidebar: a bar
/// item, its panel (open or floating) or a desktop widget.
fn shown_outside_sidebar(id: &str, cx: &App) -> bool {
    let cfg = config(cx).read(cx).get();
    let in_bar = cfg.plugin_places(id).iter().any(|slot| slot.lane != mandara_config::LayoutLane::Sidebar);
    let on_desktop = cfg.desktop.widgets.items.iter().filter(|w| w.enabled).filter_map(dc::as_card).any(|c| dc::parse_plugin_card(&c.card).is_some_and(|(plugin, _)| plugin == id));
    let panel = crate::state::shell(cx).read(cx).panel.as_deref() == Some(id) || crate::floating::is_floating(id, cx);
    in_bar || on_desktop || panel
}

/// The sidebar closed: a plugin only its card showed is unloaded (its
/// WebAssembly memory goes back), and loads again when the card next shows.
fn release_card(id: &str, cx: &mut App) {
    if brokers::waits(id) || shown_outside_sidebar(id, cx) || !LOADED.with(|l| l.borrow().contains_key(id)) {
        return;
    }
    // A click handler may still hold the instance for a moment; the last
    // handle frees it. Its subscriptions end with it.
    LOADED.with(|l| l.borrow_mut().remove(id));
    brokers::forget(id, cx);
    retry_unsaved_storage(cx);
    mandara_services::memory::request_trim();
}

/// Forgets a plugin's instance and load error (removed or reloaded).
fn forget(id: &str, cx: &mut App) {
    LOADED.with(|l| l.borrow_mut().remove(id));
    CATALOGS.with(|c| c.borrow_mut().remove(id));
    plugins_changed();
    LOAD_ERRORS.with(|e| e.borrow_mut().remove(id));
    brokers::forget(id, cx);
    // A removed or rebuilt plugin's live wallpapers end with it.
    live::stop_plugin(id, cx);
    retry_unsaved_storage(cx);
}

/// The palette record plugins receive, from the live theme. Cached for the
/// last palette seen, so a render doesn't re-encode ten hex strings.
pub fn palette_for(p: &MandaraPalette) -> Palette {
    thread_local! {
        static LAST: RefCell<Option<(MandaraPalette, Palette)>> = const { RefCell::new(None) };
    }
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if let Some((key, value)) = last.as_ref()
            && key == p
        {
            return value.clone();
        }
        let value = encode_palette(p);
        *last = Some((p.clone(), value.clone()));
        value
    })
}

fn encode_palette(p: &MandaraPalette) -> Palette {
    Palette {
        dark: p.is_dark,
        primary: p.primary.to_hex(),
        on_primary: p.on_primary.to_hex(),
        surface: p.surface_base.to_hex(),
        on_surface: p.on_surface.to_hex(),
        on_surface_variant: p.on_surface_variant.to_hex(),
        container: p.surface_container.to_hex(),
        error: p.urgent_coral.to_hex(),
        success: p.success_emerald.to_hex(),
        warning: p.warning_amber.to_hex(),
    }
}

/// The theme color of a view tone.
pub fn tone_color(t: Tone, p: &MandaraPalette) -> Color {
    plugin_view::tone_color(t, p)
}

/// Runs commands a plugin queued (through the documented registry), only
/// those on the plugin allowlist ([`mandara_plugins::wasm::PLUGIN_COMMANDS`]):
/// anything else would act outside the WebAssembly sandbox.
fn run_commands(plugin: &str, lines: Vec<String>, cx: &mut App) {
    if lines.is_empty() {
        return;
    }
    // Like the shell commands: nothing covers the question or takes its keys.
    if crate::plugin_question::is_open(cx) {
        tracing::warn!(target: "mandara::plugin", "plugin `{plugin}`: {}", brokers::QUESTION_OPEN);
        return;
    }
    // Extension plugins also need the capability a command stands for: the
    // v0.1 `commands` permission must not get around a revoked grant.
    let access = discovered(plugin).map(|d| access_for(&d, cx));
    for line in lines {
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        let registry = cx.global::<PluginRegistry>().commands.clone();
        match registry.resolve(&words) {
            Ok(r) if mandara_plugins::extension::command_capability(r.spec.path).is_some_and(|c| !access.as_ref().is_some_and(|a| a.allows(&c))) => {
                tracing::warn!(target: "mandara::plugin", "plugin command `{}` refused: it needs the matching capability granted", r.spec.path);
                continue;
            }
            Ok(r) if mandara_plugins::wasm::plugin_may_run_with(r.spec.path, &r.args.0) => {}
            Ok(r) => {
                tracing::warn!(target: "mandara::plugin", "plugin command `{}` refused: plugins may only run interface commands", r.spec.path);
                continue;
            }
            Err(err) => {
                tracing::warn!(target: "mandara::plugin", "plugin command `{line}` failed: {err}");
                continue;
            }
        }
        if let Err(err) = registry.execute(&words, cx) {
            tracing::warn!(target: "mandara::plugin", "plugin command `{line}` failed: {err}");
        }
    }
}

#[derive(Copy, Clone)]
enum Surface {
    Bar,
    Panel,
    Sidebar,
}

impl Surface {
    fn kind(self) -> SurfaceKind {
        match self {
            Self::Bar => SurfaceKind::Bar,
            Self::Panel => SurfaceKind::Panel,
            Self::Sidebar => SurfaceKind::Sidebar,
        }
    }
}

/// What a surface shows when the plugin has no view: why, if it stopped.
fn stopped(plugin: &Shared, palette: &MandaraPalette) -> AnyElement {
    match &*plugin.borrow() {
        Some(p) if p.disabled.is_some() => div().text_size(px(text::label())).text_color(palette.urgent_coral.hsla()).child(mandara_i18n::t("plugin stopped")).into_any_element(),
        None => div().text_size(px(text::label())).text_color(palette.urgent_coral.hsla()).child(mandara_i18n::t("plugin failed")).into_any_element(),
        _ => div().into_any_element(),
    }
}

thread_local! {
    /// The config snapshot each plugin's settings and grants were last read
    /// from, with the instance. Weak: it keeps the snapshot's allocation (so
    /// a new snapshot can never reuse its address) but not the settings,
    /// which a plugin no longer drawn kept alive after every reload.
    static FOLLOWED: RefCell<HashMap<String, (std::sync::Weak<mandara_config::ShellConfig>, usize)>> = RefCell::new(HashMap::new());
}

/// Keeps a loaded plugin's settings and grants in step with the config:
/// re-read only when the config snapshot changes (its address), so a
/// render costs a pointer compare. A Studio edit or a revoked grant
/// reaches the plugin on its next render.
fn follow_config(declared: &Discovered, plugin: &Shared, cx: &mut App) {
    let snapshot = config(cx).read(cx).snapshot();
    // Keyed by instance too: a reloaded plugin reads the config afresh.
    let instance = Rc::as_ptr(plugin) as usize;
    if follows(&declared.id, &snapshot, instance) {
        return;
    }
    FOLLOWED.with(|f| f.borrow_mut().insert(declared.id.clone(), (std::sync::Arc::downgrade(&snapshot), instance)));
    let current = settings_for(declared, cx);
    let access = access_for(declared, cx);
    if let Some(p) = plugin.borrow_mut().as_mut() {
        if p.settings() != &current {
            p.set_settings(current);
        }
        p.set_access(access);
    }
}

/// Whether plugin `id`'s `instance` last read `snapshot` (a map hit and a
/// pointer compare: no allocation on a render that changes nothing).
fn follows(id: &str, snapshot: &std::sync::Arc<mandara_config::ShellConfig>, instance: usize) -> bool {
    FOLLOWED.with(|f| f.borrow().get(id).is_some_and(|(seen, seen_instance)| std::ptr::eq(seen.as_ptr(), std::sync::Arc::as_ptr(snapshot)) && *seen_instance == instance))
}

/// A notice drawn where a plugin's view was refused (too large, …).
fn refused(reason: &str, palette: &MandaraPalette) -> AnyElement {
    tracing::warn!(target: "mandara::plugin", "plugin view refused: {reason}");
    div().text_size(px(text::label())).text_color(palette.urgent_coral.hsla()).child(mandara_i18n::t("plugin view too large")).into_any_element()
}

/// Asks for the next redraw of the view being drawn after the plugin's
/// `refresh-ms` (clamped; `0` stays event-driven). Every renderer of a
/// plugin's view calls it, so a view refreshes wherever it is visible and
/// stops when it is no longer drawn.
fn follow_refresh(plugin: &Shared, surface: SurfaceKind, window: &mut gpui::Window, cx: &mut App) {
    let refresh = plugin.borrow_mut().as_mut().map(|p| p.refresh_ms()).unwrap_or(0);
    if let Some(every) = plugin_refresh_interval(refresh, cx) {
        redraw_in(refresh_on(surface, every), window, cx);
    }
}

/// How often a view on `surface` redraws for a plugin asking for `every`.
/// A shell surface is its own small window and redraws alone. Studio draws
/// a plugin's page or tab inside its one window, and GPUI redraws every
/// view above a changed one, so each tick there rebuilds the whole Studio
/// window (sidebar, header, the page around it): Studio refreshes a plugin
/// at most every [`MIN_REFRESH_MS`], as reduce motion does everywhere.
fn refresh_on(surface: SurfaceKind, every: Duration) -> Duration {
    if surface == SurfaceKind::Studio { every.max(Duration::from_millis(MIN_REFRESH_MS)) } else { every }
}

/// The frame an extension view of `d` draws in.
fn frame_for(d: &Discovered, context: RenderContext, key: SharedString, cx: &App) -> Frame {
    let id: Rc<str> = Rc::from(d.id.as_str());
    let allows = |capability| loaded(&d.id).is_some_and(|p| p.borrow().as_ref().is_some_and(|p| p.access().allows(&capability)));
    let previews = allows(mandara_plugins::extension::Capability::WindowsPreview);
    // Where the person looks when they start it, and closes it again.
    let camera = matches!(context.surface, SurfaceKind::Panel | SurfaceKind::Sidebar) && allows(mandara_plugins::extension::Capability::Camera);
    Frame { key, context, sink: sink_for(id.clone()), passive: sink(id.clone(), Activation::Automatic), previews, camera, plugin: id.clone(), images: images_for(id), emoji: cx.try_global::<crate::fonts::Fonts>().and_then(|f| f.emoji.clone()) }
}

/// Plugin `d`'s view for `context`, drawn; `None` when it has none there.
pub(crate) fn draw_extension(d: &Discovered, plugin: &Shared, context: RenderContext, key: SharedString, palette: &MandaraPalette, window: &mut gpui::Window, cx: &mut App) -> Option<AnyElement> {
    let theme = palette_for(palette);
    let result = {
        let mut guard = plugin.borrow_mut();
        guard.as_mut()?.render(&theme, &context)
    };
    after_render(&d.id, plugin, cx);
    match result {
        Ok(Some(view)) => Some(plugin_view::render(view, palette, &frame_for(d, context, key, cx), window, cx)),
        Ok(None) => None,
        Err(reason) => Some(refused(&reason, palette)),
    }
}

/// What a plugin is told of where it draws: on a bar which way that runs,
/// and the space there (0: sized by content).
fn placed(which: Surface, window: &gpui::Window, cx: &App) -> (&'static str, f32, f32) {
    match which {
        Surface::Bar if crate::bar::vertical(cx) => (plugin_view::VERTICAL, crate::bar::across(), 0.0),
        Surface::Bar => (plugin_view::HORIZONTAL, 0.0, crate::bar::across()),
        Surface::Panel | Surface::Sidebar => {
            let bounds = window.viewport_size();
            ("", f32::from(bounds.width), f32::from(bounds.height))
        }
    }
}

/// The key of a newly placed view of plugin `id`, its own: an item can sit
/// on several bars at once, and a slider or a field there holds its state
/// (where its track is, what is being typed) under this key.
fn placed_key(id: &str, which: Surface) -> SharedString {
    thread_local! {
        static PLACED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let nth = PLACED.replace(PLACED.get().wrapping_add(1));
    format!("plg-{id}-{}-{nth}", which.kind() as u8).into()
}

/// A plugin's panel: as big as its manifest says. Material's pieces are
/// taller than the ones a plugin was laid out with, so there the panel grows
/// to what it holds, and scrolls where the screen ends first.
struct PanelRoom {
    size: Rc<std::cell::Cell<gpui::Size<gpui::Pixels>>>,
    declared: gpui::Size<gpui::Pixels>,
    scroll: gpui::ScrollHandle,
}

/// What a plugin's panel adds to its view: the room around it and the line
/// that says whose it is.
const PANEL_CHROME_H_PX: f32 = PANEL_PAD_PX * 2.0 + tokens::SM + ATTRIBUTION_H_PX;
const ATTRIBUTION_H_PX: f32 = 16.0;
/// A height within this of the last one is the same.
const SAME_H_PX: f32 = 0.5;

impl PanelRoom {
    fn new(declared: gpui::Size<gpui::Pixels>) -> Self {
        Self { size: Rc::new(std::cell::Cell::new(declared)), declared, scroll: gpui::ScrollHandle::new() }
    }

    fn around(&self, el: AnyElement) -> AnyElement {
        use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
        if !crate::m3::on() {
            if self.size.get() != self.declared {
                self.size.set(self.declared);
            }
            // What doesn't fit (a field that grew, a long error) scrolls
            // rather than running over the line under it.
            return div().id("plugin-panel").flex_1().min_h(px(0.0)).overflow_y_scroll().track_scroll(&self.scroll).child(el).into_any_element();
        }
        let (size, declared) = (self.size.clone(), self.declared);
        let measure = gpui::canvas(
            move |b, _, _| {
                let h = b.size.height + px(PANEL_CHROME_H_PX);
                if (size.get().height - h).abs() > px(SAME_H_PX) {
                    size.set(gpui::size(declared.width, h));
                }
            },
            |_, (), _, _| {},
        );
        // Never lower than the manifest's own room, which a view may fill.
        let room = declared.height - px(PANEL_CHROME_H_PX);
        let body = div().relative().flex_none().min_h(room).flex().flex_col().child(measure.absolute().top_0().left_0().size_full()).child(el);
        div().id("plugin-panel").flex_1().min_h(px(0.0)).flex().flex_col().overflow_y_scroll().track_scroll(&self.scroll).child(body).into_any_element()
    }
}

fn surface_view(d: &Discovered, which: Surface, room: Option<PanelRoom>, views: ViewSet, window: &mut gpui::Window, cx: &mut App) -> gpui::AnyView {
    let id = d.id.clone();
    let declared = d.clone();
    let plugin_views = views_of(&d.id);
    let key = placed_key(&id, which);
    // A plugin's view is asked for again after its own events, replies and
    // setting changes (`views_of`) and at its `refresh-ms`: news of other
    // services never runs the plugin.
    model_view(
        None,
        move |palette, window, cx| {
            views.track(window);
            plugin_views.track(window);
            // Looked up per render (a map hit): after a hot reload an open
            // bar item, panel or card draws the fresh instance at once
            // instead of the one it was created with.
            let plugin = instance(&declared, cx);
            follow_refresh(&plugin, which.kind(), window, cx);
            follow_config(&declared, &plugin, cx);
            let (place, width, height) = placed(which, window, cx);
            let context = RenderContext { surface: which.kind(), outlet: String::new(), instance: place.to_string(), width, height, numerals: String::new(), calendar: String::new(), language: String::new() };
            if let Some(el) = draw_extension(&declared, &plugin, context, key.clone(), palette, window, cx) {
                return match which {
                    // A quiet line says whose panel it is, so a plugin's view
                    // can't pass for one of Mandara's own (a sign-in prompt).
                    Surface::Panel => {
                        let name = cx.global::<PluginRegistry>().get(&id).map(|f| f.manifest.display_name()).unwrap_or_else(|| declared.name.clone());
                        let by = div()
                            .row()
                            .items_center()
                            .when(crate::m3::on(), |el| el.h(px(ATTRIBUTION_H_PX)).flex_none())
                            .gap(px(tokens::XS))
                            .text_size(px(text::caption()))
                            .text_color(palette.on_surface_variant.with_alpha(ATTRIBUTION_ALPHA).hsla())
                            .child(icon("plug", text::caption(), palette.on_surface_variant.with_alpha(ATTRIBUTION_ALPHA)))
                            .child(name);
                        let body = match &room {
                            Some(room) => room.around(el),
                            None => el,
                        };
                        div().size_full().p(px(PANEL_PAD_PX)).flex().flex_col().gap(px(tokens::SM)).child(body).child(by).into_any_element()
                    }
                    _ => el,
                };
            }
            stopped(&plugin, palette)
        },
        window,
        cx,
    )
}

thread_local! {
    /// Fingerprint (files' sizes + mtimes) of each registered plugin, to
    /// spot updates on disk.
    static PRINTS: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

/// Hash of the manifest, component and catalogs' sizes and mtimes.
fn fingerprint(d: &Discovered) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut add = |p: &std::path::Path| {
        if let Ok(m) = std::fs::metadata(p) {
            p.hash(&mut h);
            m.len().hash(&mut h);
            m.modified().ok().hash(&mut h);
        }
    };
    add(&d.dir.join("plugin.toml"));
    add(&d.entry);
    if let Ok(entries) = std::fs::read_dir(d.dir.join("locales")) {
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files {
            add(&f);
        }
    }
    h.finish()
}

fn register_one(r: &mut PluginRegistry, d: Discovered) {
    let manifest = PluginManifest {
        id: d.id.clone(),
        name: d.name.clone(),
        description: d.description.clone(),
        author: d.author.clone(),
        version: d.version.clone(),
        origin: PluginOrigin::ThirdParty { path: d.dir.clone() },
        enabled_by_default: d.source == Source::Development,
        zone: d.zone,
        translations: d.translations.clone(),
        permissions: d.permissions.clone(),
        homepage: d.homepage.clone(),
        repository: d.repository.clone(),
        support: d.support.clone(),
        settings: d.settings.clone(),
    };
    DISCOVERED.with(|m| m.borrow_mut().insert(d.id.clone(), Rc::new(d.clone())));
    plugins_changed();
    let widgets = d.widgets.clone();
    let plugin_id = d.id.clone();
    r.register(manifest, move |window, cx, panel_cx| {
        // One plugin instance backs all three surfaces: a click in any of
        // them re-renders the others.
        let views = ViewSet::default();
        if panel_cx.is_card() {
            // A sidebar card: one surface (each costs a call into the plugin).
            return PluginInstance { sidebar: Some(surface_view(&d, Surface::Sidebar, None, views, window, cx)), ..PluginInstance::empty() };
        }
        let room = PanelRoom::new(size(px(d.panel.width), px(d.panel.height)));
        PluginInstance {
            bar: Some(surface_view(&d, Surface::Bar, None, views.clone(), window, cx)),
            panel: Some(PanelSpec {
                size: room.size.clone(),
                view: surface_view(&d, Surface::Panel, Some(room), views.clone(), window, cx),
            }),
            sidebar: Some(surface_view(&d, Surface::Sidebar, None, views, window, cx)),
            ..PluginInstance::empty()
        }
    });
    // The card renders a fresh tree each frame and keeps nothing; the
    // plugin's loaded instance goes too when nothing else shows it.
    let release_id = plugin_id.clone();
    r.sidebar_card(&plugin_id, mandara_plugins::CardRelease::shared(move |cx| release_card(&release_id, cx)));
    // Its desktop widgets: cards the card host draws with the plugin's
    // `desktop-widget` view.
    for w in widgets {
        let card = dc::plugin_card(&plugin_id, &w.id);
        let opts = dc::PluginCardOptions { width: w.width, height: w.height, ..dc::PluginCardOptions::default() };
        let name = w.name;
        let description = w.description;
        let make = move || {
            let mut widget = dc::new_card(&card, mandara_config::desktop_widgets::Anchor::Center);
            if let mandara_config::desktop_widgets::WidgetKind::Card(c) = &mut widget.kind {
                dc::set_options(c, &opts);
            }
            vec![widget]
        };
        r.desktop_widget(mandara_plugins::DesktopWidgetType::new(&plugin_id, &w.id, &name, &description, &w.icon, make).in_menu());
    }
}

thread_local! {
    /// Every registered third-party plugin, by id (the card host finds a
    /// plugin's desktop widget here).
    static DISCOVERED: RefCell<HashMap<String, Rc<Discovered>>> = RefCell::new(HashMap::new());
}

/// Inner padding of a plugin's desktop widget card.
const DESKTOP_CARD_PAD_PX: f32 = tokens::LG;

/// The view of plugin card `card` (`plugin:<id>/<widget>`) placed as
/// widget `instance`: the plugin's `desktop-widget` view in a glass card of
/// `size` (logical px), re-asked after clicks, setting changes and every
/// `refresh-ms`.
pub(crate) fn desktop_card_view(card: &str, placed: crate::cards::CardOf, size: (f32, f32), window: &mut gpui::Window, cx: &mut App) -> Option<gpui::AnyView> {
    let (plugin_id, widget) = dc::parse_plugin_card(card)?;
    let d = DISCOVERED.with(|m| m.borrow().get(plugin_id).cloned())?;
    let widget = widget.to_string();
    let views = ViewSet::default();
    let plugin_views = views_of(&d.id);
    let key: SharedString = format!("plg-{}-desk-{}", d.id, placed.id()).into();
    let card = card.to_string();
    let chosen: RefCell<Option<CardText>> = RefCell::new(None);
    Some(model_view(
        None,
        move |palette, window, cx| {
            views.track(window);
            plugin_views.track(window);
            let plugin = instance(&d, cx);
            follow_refresh(&plugin, SurfaceKind::Desktop, window, cx);
            follow_config(&d, &plugin, cx);
            // The person's choices for the widget's digits, dates and language.
            let cfg = config(cx).read(cx).snapshot();
            let mut chosen = chosen.borrow_mut();
            let text = CardText::current(&mut chosen, &cfg, mandara_i18n::language(), || placed.placed(&cfg, &card, cx));
            let context = RenderContext { surface: SurfaceKind::Desktop, outlet: widget.clone(), instance: placed.id().to_string(), width: size.0, height: size.1, numerals: text.numerals.clone(), calendar: text.calendar.clone(), language: text.language.clone() };
            let body = draw_extension(&d, &plugin, context, key.clone(), palette, window, cx).unwrap_or_else(|| stopped(&plugin, palette));
            div()
                .size_full()
                .p(px(crate::cards::SHADOW_PAD_PX))
                .text_color(palette.on_surface.hsla())
                .child(crate::cards::now_playing::glass(palette, crate::style::card_radius(), 1.0).size_full().p(px(DESKTOP_CARD_PAD_PX)).flex().flex_col().child(body))
                .into_any_element()
        },
        window,
        cx,
    ))
}

/// A desktop widget's digits, calendar and language as its plugin is told
/// them, read again only when the config snapshot or the interface language
/// changes: a widget may redraw many times a second.
struct CardText {
    /// Weak: it keeps the snapshot's address from being used again, not
    /// the settings.
    config: std::sync::Weak<mandara_config::ShellConfig>,
    interface: mandara_i18n::Lang,
    numerals: String,
    calendar: String,
    language: String,
}

impl CardText {
    /// The choices for the widget `placed` finds, from `kept` when they still
    /// hold.
    fn current<'a, 'w>(kept: &'a mut Option<Self>, cfg: &std::sync::Arc<mandara_config::ShellConfig>, interface: mandara_i18n::Lang, placed: impl FnOnce() -> Option<&'w mandara_config::desktop_widgets::DesktopWidget>) -> &'a Self {
        if !kept.as_ref().is_some_and(|k| k.interface == interface && std::ptr::eq(k.config.as_ptr(), std::sync::Arc::as_ptr(cfg))) {
            *kept = None;
        }
        kept.get_or_insert_with(|| {
            let opts: dc::PluginCardOptions = placed().and_then(dc::as_card).map(dc::options).unwrap_or_default();
            let text = opts.text().following(&cfg.datetime);
            let calendar = text.calendar.or_of(text.lang(interface), false);
            Self { config: std::sync::Arc::downgrade(cfg), interface, numerals: serde_plain(&text.numerals), calendar: serde_plain(&calendar), language: text.language }
        })
    }
}

/// A choice's name as in the config (`eastern-arabic`).
fn serde_plain(v: &impl serde::Serialize) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}


// ── Studio tabs ──────────────────────────────────────────────────────────

/// The Studio tabs switched-on third-party plugins add to `page` (one of
/// [`mandara_plugins::extension::STUDIO_TAB_PAGES`]): `(plugin id, plugin
/// name, tab)`, ordered by plugin then declaration.
pub fn studio_tabs(page: &str, cx: &App) -> Vec<(String, String, mandara_plugins::extension::ManifestStudioTab)> {
    let cfg = config(cx).read(cx).get();
    let registry = cx.global::<PluginRegistry>();
    let mut out: Vec<_> = DISCOVERED.with(|m| {
        m.borrow()
            .values()
            .filter(|d| registry.is_enabled(&d.id, &cfg.plugins))
            .flat_map(|d| {
                d.studio_tabs.iter().filter(|t| t.page == page).map(|t| {
                    let mut tab = t.clone();
                    tab.title = translated(d, &t.title);
                    (d.id.clone(), registry.get(&d.id).map(|f| f.manifest.display_name()).unwrap_or_else(|| d.name.clone()), tab)
                })
            })
            .collect()
    });
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// One whole Studio page a switched-on plugin adds (`[[studio-pages]]`).
#[derive(Clone, Debug, PartialEq)]
pub struct StudioPage {
    /// The plugin's id and its name as shown (hidden characters removed).
    pub plugin: gpui::SharedString,
    pub plugin_name: gpui::SharedString,
    /// The page's id, icon and title (translated when the translation is a
    /// safe title, else as declared).
    pub id: gpui::SharedString,
    pub icon: &'static str,
    pub title: gpui::SharedString,
}

/// What the cached page list was made from: the plugins' generation, the
/// language and which plugins with pages were switched on.
struct PagesKey {
    generation: u64,
    language: mandara_i18n::Lang,
    enabled: Vec<String>,
}

thread_local! {
    /// Bumped whenever a plugin is registered, reloaded or removed.
    static PLUGINS_GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The pages Studio's sidebar lists, made once per change.
    static STUDIO_PAGES: RefCell<Option<(PagesKey, Rc<[StudioPage]>)>> = const { RefCell::new(None) };
}

fn plugins_changed() {
    PLUGINS_GENERATION.with(|g| g.set(g.get().wrapping_add(1)));
}

/// `page`'s title to show: its translation when that is a safe title,
/// else the declared one; `None` when either takes a name of Studio's own
/// pages (in English or the interface language), which hides the page.
fn page_title(d: &Discovered, page: &mandara_plugins::extension::ManifestStudioPage) -> Option<String> {
    let title = shown_page_title(&page.title, translated(d, &page.title), |r| mandara_i18n::tr(r).to_string());
    if title.is_none() {
        tracing::warn!(target: "mandara::plugin", "plugin `{}`: Studio page `{}` is hidden: its title is the name of one of Studio's own pages", d.id, page.id);
    }
    title
}

/// [`page_title`] for a page declared as `declared`, translated by its
/// plugin to `translated`, with Studio's names in the interface language
/// from `interface`.
fn shown_page_title(declared: &str, translated: String, interface: impl Fn(&str) -> String) -> Option<String> {
    use mandara_plugins::extension::{check_page_title, reserved_page_title};
    if reserved_page_title(declared, &interface) || reserved_page_title(&translated, &interface) {
        return None;
    }
    Some(if check_page_title(&translated).is_ok() { translated } else { declared.to_string() })
}

/// Whether the plugins with Studio pages switched on now (`current`: each
/// one's id and whether it is on) are the cached list's `enabled`, without
/// allocating (this runs on every render of Studio's sidebar).
fn same_enabled<'a>(enabled: &[String], current: impl Iterator<Item = (&'a str, bool)>) -> bool {
    let mut on = 0;
    current.into_iter().all(|(id, is_on)| {
        on += usize::from(is_on);
        is_on == enabled.iter().any(|e| e == id)
    }) && on == enabled.len()
}

/// The whole Studio pages switched-on third-party plugins add
/// (`[[studio-pages]]`), ordered by plugin then declaration. A page goes
/// away with its plugin. Made once and shared until a plugin is
/// registered, reloaded, removed, switched on or off, or the language
/// changes (a render only compares).
pub fn studio_pages(cx: &App) -> Rc<[StudioPage]> {
    let cfg = config(cx).read(cx).get();
    let registry = cx.global::<PluginRegistry>();
    let generation = PLUGINS_GENERATION.with(std::cell::Cell::get);
    let language = mandara_i18n::language();
    let cached = STUDIO_PAGES.with(|c| {
        let c = c.borrow();
        let (key, pages) = c.as_ref()?;
        let same = key.generation == generation
            && key.language == language
            && DISCOVERED.with(|m| same_enabled(&key.enabled, m.borrow().values().filter(|d| !d.studio_pages.is_empty()).map(|d| (d.id.as_str(), registry.is_enabled(&d.id, &cfg.plugins)))));
        same.then(|| pages.clone())
    });
    if let Some(pages) = cached {
        return pages;
    }
    let mut enabled: Vec<String> = Vec::new();
    let mut pages: Vec<StudioPage> = DISCOVERED.with(|m| {
        let m = m.borrow();
        let mut on: Vec<&Discovered> = m.values().filter(|d| !d.studio_pages.is_empty() && registry.is_enabled(&d.id, &cfg.plugins)).map(|d| &**d).collect();
        on.sort_by(|a, b| a.id.cmp(&b.id));
        let mut out = Vec::new();
        for d in on {
            enabled.push(d.id.clone());
            let name: String = registry.get(&d.id).map(|f| f.manifest.display_name()).unwrap_or_else(|| d.name.clone()).chars().filter(|c| !mandara_plugins::extension::hidden_char(*c)).collect();
            let name = gpui::SharedString::from(name);
            let plugin = gpui::SharedString::from(d.id.clone());
            for page in &d.studio_pages {
                let Some(title) = page_title(d, page) else { continue };
                let icon = crate::icons::ICON_NAMES.iter().copied().find(|i| *i == page.icon).unwrap_or("plug");
                out.push(StudioPage { plugin: plugin.clone(), plugin_name: name.clone(), id: page.id.clone().into(), icon, title: title.into() });
            }
        }
        out
    });
    pages.shrink_to_fit();
    let pages: Rc<[StudioPage]> = pages.into();
    STUDIO_PAGES.with(|c| *c.borrow_mut() = Some((PagesKey { generation, language, enabled }, pages.clone())));
    pages
}

/// Plugin `id`'s Studio pages as shown (on or off): `(id, icon, title)`.
pub(crate) fn studio_pages_of(id: &str) -> Vec<(String, &'static str, String)> {
    DISCOVERED.with(|m| {
        m.borrow().get(id).map_or_else(Vec::new, |d| {
            d.studio_pages.iter().filter_map(|page| Some((page.id.clone(), crate::icons::ICON_NAMES.iter().copied().find(|i| *i == page.icon).unwrap_or("plug"), page_title(d, page)?))).collect()
        })
    })
}

/// Draws plugin `plugin`'s Studio tab `tab` (`width` logical px wide):
/// its extension view for that outlet, or a short note when it has none.
pub fn studio_tab_view(plugin: &str, tab: &str, width: f32, palette: &MandaraPalette, window: &mut gpui::Window, cx: &mut App) -> AnyElement {
    let Some(d) = discovered(plugin) else { return note(mandara_i18n::t("This plugin isn't installed any more"), palette) };
    views_of(plugin).track(window);
    watch_grants(cx);
    let shared = instance(&d, cx);
    // Studio's pages and tabs refresh on their own too, at most every
    // 250 ms ([`refresh_on`]).
    follow_refresh(&shared, SurfaceKind::Studio, window, cx);
    follow_config(&d, &shared, cx);
    let context = RenderContext { surface: SurfaceKind::Studio, outlet: tab.to_string(), instance: String::new(), width, height: 0.0, numerals: String::new(), calendar: String::new(), language: String::new() };
    if let Some(el) = draw_extension(&d, &shared, context, format!("plg-{plugin}-studio-{tab}").into(), palette, window, cx) {
        return el;
    }
    match &*shared.borrow() {
        Some(p) if p.disabled.is_some() => notice(Level::Error, mandara_i18n::t("plugin stopped")).draw(palette).into_any_element(),
        None => notice(Level::Error, mandara_i18n::t("plugin failed")).draw(palette).into_any_element(),
        _ => note(mandara_i18n::t("This plugin has nothing to show here"), palette),
    }
}

fn note(text: impl Into<gpui::SharedString>, palette: &MandaraPalette) -> AnyElement {
    div().text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()).child(text.into()).into_any_element()
}

// ── Launcher providers ───────────────────────────────────────────────────

/// Most plugin providers a plain launcher search asks.
const MAX_GLOBAL_PROVIDERS: usize = 2;
/// Longest word a `plugins run` command passes on.
const MAX_COMMAND_WORD: usize = 256;

/// `plugins run <plugin> <command> [args…]`: runs a command plugin.toml's
/// `[[commands]]` declares: the person's gesture only when an input
/// handler runs it ([`as_gesture`]), never from `mandara msg`, a hook or a
/// timer.
pub fn run_command(plugin: &str, words: &[String], cx: &mut App) -> Result<(), String> {
    let d = discovered(plugin).ok_or_else(|| format!("no plugin `{plugin}`"))?;
    let name = words.first().ok_or("a command name is needed")?;
    if !d.commands.iter().any(|c| c.name == *name) {
        return Err(format!("`{plugin}` has no command `{name}`"));
    }
    if words.len() > 1 + mandara_plugins::extension::MAX_COMMAND_ARGS || words.iter().any(|w| w.len() > MAX_COMMAND_WORD) {
        return Err("too many or too long words".into());
    }
    if !cx.global::<PluginRegistry>().is_enabled(plugin, &config(cx).read(cx).get().plugins) {
        return Err(format!("`{plugin}` is switched off"));
    }
    let shared = instance(&d, cx);
    if shared.borrow().is_none() {
        return Err(format!("`{plugin}` isn't running"));
    }
    let event = PluginEvent { context: RenderContext { surface: SurfaceKind::Launcher, outlet: String::new(), instance: String::new(), width: 0.0, height: 0.0, numerals: String::new(), calendar: String::new(), language: String::new() }, node: String::new(), action: name.clone(), value: EventValue::Command(words.to_vec()) };
    send_event(plugin, &shared, &event, activation(), cx);
    Ok(())
}

/// The commands every switched-on plugin offers: (plugin, command).
pub fn plugin_commands(cx: &App) -> Vec<(String, mandara_plugins::extension::ManifestCommand)> {
    let cfg = config(cx).read(cx).get();
    let registry = cx.global::<PluginRegistry>();
    DISCOVERED.with(|m| m.borrow().values().filter(|d| registry.is_enabled(&d.id, &cfg.plugins)).flat_map(|d| d.commands.iter().map(|c| (d.id.clone(), c.clone()))).collect())
}

/// A launcher provider a third-party plugin declares (`[[launcher]]`).
#[derive(Clone, Debug, PartialEq)]
pub struct PluginProvider {
    pub plugin: String,
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub global: bool,
    pub icon: &'static str,
}

/// The launcher providers of switched-on extension plugins.
pub fn launcher_providers(cx: &App) -> Vec<PluginProvider> {
    let cfg = config(cx).read(cx).get();
    let registry = cx.global::<PluginRegistry>();
    DISCOVERED.with(|m| {
        m.borrow()
            .values()
            .filter(|d| !d.launcher.is_empty() && registry.is_enabled(&d.id, &cfg.plugins))
            .flat_map(|d| {
                d.launcher.iter().map(|l| PluginProvider {
                    plugin: d.id.clone(),
                    id: l.id.clone(),
                    name: translated(d, &l.name),
                    prefix: l.prefix.clone(),
                    global: l.global,
                    icon: crate::icons::ICON_NAMES.iter().find(|x| **x == l.icon).copied().unwrap_or("plug"),
                })
            })
            .collect()
    })
}

/// Plugin launcher results for `query`: `(routed, hits)`. When the query
/// starts with a provider's prefix (the longest wins) only that provider
/// answers and `routed` is true; otherwise providers marked `global` add a
/// few hits to the plain search. Each query runs in the plugin's sandbox
/// under the launcher's time budget.
pub fn launcher_hits(query: &str, builtin_routed: bool, cx: &App) -> (bool, Vec<crate::launcher_ext::Hit>) {
    let q = query.trim_start();
    let providers = launcher_providers(cx);
    if providers.is_empty() || q.is_empty() {
        return (false, Vec::new());
    }
    let routed = providers.iter().filter(|p| !p.prefix.is_empty() && q.starts_with(p.prefix.as_str())).max_by_key(|p| p.prefix.len());
    if let Some(p) = routed {
        return (true, query_provider(p, &q[p.prefix.len()..], crate::launcher_ext::PROVIDER_LIMIT, cx));
    }
    // A query for one of Mandara's own providers (`files:`, …) isn't a
    // plain search: global plugin providers never see it.
    if builtin_routed {
        return (false, Vec::new());
    }
    // Plain searches go only to providers the person allowed to see them
    // (`launcher.global`), and to a few at most: each keystroke waits.
    let may_see = |p: &&PluginProvider| discovered(&p.plugin).is_some_and(|d| access_for(&d, cx).allows(&mandara_plugins::extension::Capability::LauncherGlobal));
    let hits = providers.iter().filter(|p| p.global).filter(may_see).take(MAX_GLOBAL_PROVIDERS).flat_map(|p| query_provider(p, q, crate::launcher_ext::global_limit(), cx)).collect();
    (false, hits)
}

fn query_provider(p: &PluginProvider, query: &str, limit: usize, cx: &App) -> Vec<crate::launcher_ext::Hit> {
    use crate::launcher_ext::{Hit, HitAction, Lead};
    let Some(d) = discovered(&p.plugin) else { return Vec::new() };
    let plugin = instance(&d, cx);
    let hits = plugin.borrow_mut().as_mut().map(|pl| pl.launcher_query(&p.id, query.trim(), limit)).unwrap_or_default();
    QUERIED.with(|q| {
        let mut q = q.borrow_mut();
        if !q.contains(&p.plugin) {
            q.push(p.plugin.clone());
        }
    });
    let images = images_for(Rc::from(p.plugin.as_str()));
    // Every result says which plugin it comes from, so none can pass for an
    // app or a Mandara action.
    let from = cx.global::<PluginRegistry>().get(&p.plugin).map(|f| f.manifest.display_name()).unwrap_or_else(|| d.name.clone());
    hits.into_iter()
        .map(|h| {
            let lead = match (h.image != 0).then(|| images(h.image, cx)).flatten() {
                // (The launcher's pictures come from the cache on disk.)
                Some(entry) if entry.origin.is_cached() => Lead::Picture(entry.path),
                _ => Lead::Icon(crate::icons::ICON_NAMES.iter().find(|x| **x == h.icon).copied().unwrap_or(p.icon)),
            };
            Hit {
                provider: "plugin",
                key: format!("{}/{}/{}", p.plugin, p.id, h.id),
                label: h.title,
                detail: if h.detail.is_empty() { from.clone() } else { format!("{from} · {}", h.detail) },
                lead,
                badge: mandara_i18n::tk("Plugin"),
                keywords: h.keywords,
                action: HitAction::Command(vec!["plugins".into(), "launch".into(), p.plugin.clone(), p.id.clone(), h.id]),
            }
        })
        .collect()
}

thread_local! {
    /// Plugins asked for launcher results since the last settle.
    static QUERIED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// After a launcher search: hands the broker requests the asked plugins
/// queued (a query may ask for data) to the brokers. Commands queued from
/// a query are dropped: typing in the launcher never runs a command.
pub fn settle_launcher(cx: &mut App) -> Vec<String> {
    let plugins = QUERIED.with(|q| std::mem::take(&mut *q.borrow_mut()));
    for plugin in &plugins {
        let Some(shared) = loaded(plugin) else { continue };
        let dropped = shared.borrow_mut().as_mut().map(|p| p.take_commands()).unwrap_or_default();
        if !dropped.is_empty() {
            tracing::warn!(target: "mandara::plugin", "plugin `{plugin}` queued commands from a launcher query; they were dropped");
        }
        after_call(plugin, &shared, cx);
        // A query that stopped the plugin: its views say so now.
        if shared.borrow().as_ref().is_some_and(|p| p.disabled.is_some()) {
            views_of(plugin).notify(cx);
        }
    }
    plugins
}

/// `plugins launch <plugin> <provider> <hit>`: a launcher result was
/// chosen (the person's gesture only when the launcher's input handler
/// runs it, [`as_gesture`]).
pub fn launch(plugin: &str, provider: &str, hit: &str, cx: &mut App) -> Result<(), String> {
    let d = discovered(plugin).filter(|d| d.launcher.iter().any(|l| l.id == provider)).ok_or_else(|| format!("no launcher provider {plugin}/{provider}"))?;
    if !cx.global::<PluginRegistry>().is_enabled(plugin, &config(cx).read(cx).get().plugins) {
        return Err(format!("`{plugin}` is switched off"));
    }
    let shared = instance(&d, cx);
    let event = PluginEvent { context: RenderContext { surface: SurfaceKind::Launcher, outlet: provider.to_string(), instance: String::new(), width: 0.0, height: 0.0, numerals: String::new(), calendar: String::new(), language: String::new() }, node: String::new(), action: String::new(), value: EventValue::Launch(hit.to_string()) };
    send_event(plugin, &shared, &event, activation(), cx);
    Ok(())
}

fn is_builtin(r: &PluginRegistry, id: &str) -> bool {
    r.get(id).is_some_and(|f| f.manifest.origin == PluginOrigin::Builtin)
}

thread_local! {
    /// Plugin folders already reported for having a built-in plugin's id.
    static DISPLACED: RefCell<std::collections::HashSet<std::path::PathBuf>> = RefCell::new(std::collections::HashSet::new());
}

/// Whether plugin `d` is skipped because a built-in plugin has its id
/// (built-ins can't be replaced, even while switched off: their commands,
/// pages and switches go by that id). Says so in the log once per folder
/// and run, with the fix; Studio → Plugins → Local → Validate shows it too.
fn displaced(r: &PluginRegistry, d: &Discovered) -> bool {
    if !is_builtin(r, &d.id) {
        return false;
    }
    if first_report(&d.dir) {
        tracing::warn!("plugin `{}` at {} has the id of a built-in plugin, so it isn't loaded, even while the built-in is off: give it another `id` in its plugin.toml", d.id, d.dir.display());
    }
    true
}

/// `true` the first time `dir` is reported this run.
fn first_report(dir: &std::path::Path) -> bool {
    DISPLACED.with(|seen| seen.borrow_mut().insert(dir.to_path_buf()))
}

/// Registers every discovered plugin. Development plugins start enabled;
/// installed and system ones are opt-in (Studio → Plugins).
pub fn register(r: &mut PluginRegistry) {
    mandara_services::plugin_pictures::sweep();
    for (d, print) in scan() {
        if displaced(r, &d) {
            continue;
        }
        PRINTS.with(|p| p.borrow_mut().insert(d.id.clone(), print));
        register_one(r, d);
    }
}

/// Hot reload: re-scans the plugin folders and adds new plugins, reloads
/// changed ones (fresh WebAssembly instance, new manifest and catalogs) and
/// removes deleted ones without blocking a frame. Concurrent requests coalesce.
pub fn sync(cx: &mut App) {
    reload::request(cx);
}

/// Discovers plugins and fingerprints their files (blocking file I/O: run
/// it off the UI thread where possible).
fn scan() -> Vec<(Discovered, u64)> {
    wasm::discover().into_iter().map(|mut d| {
        let print = fingerprint(&d);
        let mut catalog = wasm::PluginCatalogs::new(&d.dir);
        for widget in &mut d.widgets {
            widget.name = catalog.translate(&widget.name);
            widget.description = catalog.translate(&widget.description);
        }
        (d, print)
    }).collect()
}

/// Applies a [`scan`]: registers, reloads and removes plugins.
fn apply_scan(found: Vec<(Discovered, u64)>, cx: &mut App) -> Vec<String> {
    let mut changes = Vec::new();
    cx.update_global::<PluginRegistry, _>(|r, cx| {
        let registered: Vec<String> = r.manifests().filter(|m| matches!(m.origin, PluginOrigin::ThirdParty { .. })).map(|m| m.id.clone()).collect();
        for id in registered.iter().filter(|id| !found.iter().any(|(d, _)| &d.id == *id)) {
            r.unregister(id);
            forget(id, cx);
            PRINTS.with(|p| p.borrow_mut().remove(id));
            changes.push(format!("removed {id}"));
        }
        for (d, print) in found {
            if displaced(r, &d) {
                continue;
            }
            let known = PRINTS.with(|p| p.borrow().get(&d.id).copied());
            if known == Some(print) {
                continue;
            }
            forget(&d.id, cx);
            PRINTS.with(|p| p.borrow_mut().insert(d.id.clone(), print));
            changes.push(format!("{} {}", if known.is_some() { "reloaded" } else { "added" }, d.id));
            register_one(r, d);
        }
    });
    if !changes.is_empty() {
        tracing::info!("plugins hot-reloaded: {}", changes.join(", "));
        // An open launcher lists plugins' pages and commands: build its
        // index again (a page added by the reload shows at once).
        launcher_updates::declarations(cx);
        cx.refresh_windows();
    }
    changes
}

/// Quiet time after the last change in a plugin folder before reloading
/// (lets copies and builds finish writing).
pub const RELOAD_DEBOUNCE: Duration = Duration::from_millis(500);

/// Watches the plugin folders and hot-reloads on changes (debounced).
pub fn watch(cx: &mut App) {
    use notify::Watcher as _;
    // A change signal: one pending wake-up is enough (bursts coalesce).
    let (tx, rx) = async_channel::bounded::<()>(1);
    let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if res.is_ok_and(|e| !matches!(e.kind, notify::EventKind::Access(_))) {
            let _ = tx.try_send(());
        }
    }) {
        Ok(w) => w,
        Err(err) => {
            tracing::warn!("plugin hot reload unavailable: {err}");
            return;
        }
    };
    for (dir, source) in wasm::plugin_dirs() {
        if source != Source::System {
            let _ = std::fs::create_dir_all(&dir);
        }
        if dir.is_dir()
            && let Err(err) = watcher.watch(&dir, notify::RecursiveMode::Recursive) {
                tracing::warn!("watching {}: {err}", dir.display());
            }
    }
    cx.spawn(async move |cx| {
        // Keep the watcher alive for the life of the shell.
        let _watcher = watcher;
        while rx.recv().await.is_ok() {
            // Let copies / builds finish writing, then coalesce the burst.
            cx.background_executor().timer(RELOAD_DEBOUNCE).await;
            while rx.try_recv().is_ok() {}
            cx.update(|cx| {
                sync(cx);
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    /// The same item on two bars: a drag on one never moves by the track of
    /// the other.
    #[test]
    fn every_placed_view_has_a_key_of_its_own() {
        use super::{Surface, placed_key};
        assert_ne!(placed_key("lamp", Surface::Bar), placed_key("lamp", Surface::Bar));
    }

    /// Only an input handler makes a plugin command or launcher choice the
    /// person's gesture: anything else runs them as automatic, and the
    /// scope ends with its handler, even one that fails.
    #[test]
    fn only_input_handlers_make_a_gesture() {
        use mandara_plugins::wasm::Activation;
        assert_eq!(super::activation(), Activation::Automatic);
        super::as_gesture(|| {
            assert_eq!(super::activation(), Activation::User);
            super::as_gesture(|| ());
            assert_eq!(super::activation(), Activation::User, "a nested scope keeps it");
        });
        assert_eq!(super::activation(), Activation::Automatic);
        let _ = std::panic::catch_unwind(|| super::as_gesture(|| panic!("a handler that fails")));
        assert_eq!(super::activation(), Activation::Automatic, "it ends with its handler");
    }

    /// The launcher's own Enter / click is the one place that runs plugin
    /// commands as a gesture: `mandara msg plugins run` (shortcuts, hooks,
    /// scripts), `launcher run` and the agent never do.
    #[test]
    fn only_the_launchers_input_runs_a_gesture() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut callers = Vec::new();
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code = &text[..text.find("\n#[cfg(test)]\nmod ").unwrap_or(text.len())];
                    if code.matches("as_gesture(").count() > usize::from(path.ends_with("plugins/external.rs")) {
                        callers.push(path.strip_prefix(&src).unwrap().display().to_string());
                    }
                }
            }
        }
        assert_eq!(callers, ["overlays.rs"]);
        let overlays = include_str!("../overlays.rs");
        let overlays = &overlays[..overlays.find("\n#[cfg(test)]\nmod ").unwrap_or(overlays.len())];
        assert_eq!(overlays.matches("execute(effect, force_launch, true, cx)").count(), 1, "the launcher's Enter / click");
        assert!(!overlays.contains("execute(effect, false, true"), "`launcher run` over IPC is no gesture");
        assert!(!include_str!("../overlays/launcher_agent.rs").contains(", true, cx)"), "nor is the agent");
    }

    /// Every renderer of a plugin's view (bar, panel, sidebar, desktop
    /// card, Studio page and tab) asks for its `refresh-ms` redraw before
    /// it draws, so a Studio page refreshes like the shell's surfaces.
    #[test]
    fn every_plugin_view_renderer_follows_refresh_ms() {
        let src = include_str!("external.rs");
        let call = ["draw_extension", "(&"].concat();
        let mut renderers = Vec::new();
        for (at, _) in src.match_indices(&call) {
            let start = ["\nfn ", "\npub fn ", "\npub(crate) fn "].iter().filter_map(|f| src[..at].rfind(f)).max().unwrap();
            let name = src[start..].split('(').next().unwrap().trim().to_string();
            assert!(src[start..at].contains("follow_refresh("), "{name} draws a plugin view without following its refresh-ms");
            renderers.push(name);
        }
        assert!(renderers.iter().any(|n| n.ends_with("studio_tab_view")) && renderers.len() >= 3, "{renderers:?}");
    }

    /// A widget's digits, calendar and language are read once per config
    /// snapshot and interface language, and follow both.
    #[test]
    fn a_desktop_widgets_choices_follow_the_config_and_the_language() {
        use super::CardText;
        use mandara_config::desktop_cards as dc;
        use mandara_i18n::Lang;
        use std::sync::Arc;
        let mut cfg = mandara_config::ShellConfig::default();
        let mut widget = dc::new_card(&dc::plugin_card("moon", "phase"), mandara_config::desktop_widgets::Anchor::Center);
        widget.id = "moon-1".into();
        let set = |widget: &mut mandara_config::desktop_widgets::DesktopWidget, language: &str| {
            if let mandara_config::desktop_widgets::WidgetKind::Card(card) = &mut widget.kind {
                dc::set_options(card, &dc::PluginCardOptions { language: language.into(), ..Default::default() });
            }
        };
        set(&mut widget, "ar");
        cfg.desktop.widgets.items.push(widget);
        let first = Arc::new(cfg);
        let mut kept = None;
        assert_eq!(CardText::current(&mut kept, &first, Lang::En, || first.desktop.widgets.get("moon-1")).language, "ar");
        // A mark that a second read would lose.
        kept.as_mut().unwrap().numerals = "kept".into();
        assert_eq!(CardText::current(&mut kept, &first, Lang::En, || first.desktop.widgets.get("moon-1")).numerals, "kept");
        assert_ne!(CardText::current(&mut kept, &first, Lang::Es, || first.desktop.widgets.get("moon-1")).numerals, "kept", "another interface language");
        let mut next = (*first).clone();
        set(next.desktop.widgets.get_mut("moon-1").unwrap(), "es");
        assert_eq!(CardText::current(&mut kept, &Arc::new(next.clone()), Lang::Es, || next.desktop.widgets.get("moon-1")).language, "es", "another config");
    }

    /// A plugin page never shows under a name of Studio's, in English or
    /// translated, and a bad translation falls back to the declared title.
    #[test]
    fn plugin_page_titles_never_take_studio_names() {
        let spanish = |r: &str| if r == "Bars" { "Barras".to_string() } else { r.to_string() };
        assert_eq!(super::shown_page_title("Sky", "Cielo".into(), spanish).as_deref(), Some("Cielo"));
        assert_eq!(super::shown_page_title("Sky", "barras".into(), spanish), None, "its translation takes a translated Studio name");
        assert_eq!(super::shown_page_title("Barras", "Barras".into(), spanish), None);
        assert_eq!(super::shown_page_title("Sky", "Themes".into(), spanish), None);
        assert_eq!(super::shown_page_title("Sky", "Ci\u{202e}elo".into(), spanish).as_deref(), Some("Sky"), "a hidden character in a translation falls back");
    }

    /// The cached Studio page list is reused only while the same plugins
    /// with pages are switched on.
    #[test]
    fn the_studio_page_cache_follows_switching_plugins() {
        let enabled = vec!["moon".to_string()];
        assert!(super::same_enabled(&enabled, [("moon", true), ("sun", false)].into_iter()));
        assert!(!super::same_enabled(&enabled, [("moon", true), ("sun", true)].into_iter()));
        assert!(!super::same_enabled(&enabled, [("moon", false)].into_iter()));
        assert!(!super::same_enabled(&enabled, std::iter::empty()), "a removed plugin's pages go");
        assert!(super::same_enabled(&[], [("sun", false)].into_iter()));
    }

    use mandara_plugins::wasm::{PLUGIN_COMMANDS, plugin_may_run};

    #[test]
    fn plugin_refresh_respects_motion_floor() {
        assert_eq!(super::clamp_plugin_refresh_ms(0, false), None);
        assert_eq!(super::clamp_plugin_refresh_ms(100, true), Some(super::MIN_REFRESH_MS));
        assert_eq!(super::clamp_plugin_refresh_ms(100, false), Some(100));
        assert_eq!(super::clamp_plugin_refresh_ms(10, false), Some(super::REFRESH_MIN_MOTION_MS));
        assert_eq!(super::plugin_refresh_floor(true), super::MIN_REFRESH_MS);
        assert_eq!(super::plugin_refresh_floor(false), super::REFRESH_MIN_MOTION_MS);
    }

    /// A followed config is remembered weakly: the plugin re-reads a new
    /// snapshot, and an old one is freed although the plugin isn't drawn.
    #[test]
    fn followed_configs_are_not_kept_alive() {
        let first = std::sync::Arc::new(mandara_config::ShellConfig::default());
        super::FOLLOWED.with(|f| f.borrow_mut().insert("demo".into(), (std::sync::Arc::downgrade(&first), 7)));
        assert!(super::follows("demo", &first, 7));
        assert!(!super::follows("demo", &first, 8), "a reloaded instance reads the config afresh");
        assert_eq!(std::sync::Arc::strong_count(&first), 1, "no strong reference held");
        let second = std::sync::Arc::new(mandara_config::ShellConfig::default());
        assert!(!super::follows("demo", &second, 7), "a new snapshot is read");
        drop(first);
        assert!(!super::follows("demo", &second, 7));
        super::FOLLOWED.with(|f| f.borrow_mut().remove("demo"));
    }

    /// A plugin's page or tab in Studio redraws the whole Studio window on
    /// every tick, so Studio refreshes it at most every 250 ms; the shell's
    /// own small surfaces keep the plugin's rate.
    #[test]
    fn studio_refreshes_plugin_views_at_a_bounded_rate() {
        use std::time::Duration;
        let fast = Duration::from_millis(super::REFRESH_MIN_MOTION_MS);
        assert_eq!(super::refresh_on(super::SurfaceKind::Studio, fast), Duration::from_millis(super::MIN_REFRESH_MS));
        assert_eq!(super::refresh_on(super::SurfaceKind::Studio, Duration::from_secs(2)), Duration::from_secs(2));
        for shell in [super::SurfaceKind::Bar, super::SurfaceKind::Panel, super::SurfaceKind::Sidebar, super::SurfaceKind::Desktop] {
            assert_eq!(super::refresh_on(shell, fast), fast);
        }        // Plugin authors read the same limit in the guide and the contract.
        let limit = format!("every {} ms", super::MIN_REFRESH_MS);
        for (doc, text) in [("PLUGINS.md", include_str!("../../../../PLUGINS.md")), ("plugin.wit", mandara_plugins::authoring::WIT)] {
            assert!(text.contains(&limit), "{doc} must say Studio refreshes plugin views at most {limit}");
        }
    }

    /// `[plugins.settings]` edits are what wake desktop widgets: grants and
    /// enablement alone already had a path; settings must too (#234).
    #[test]
    fn plugin_settings_edits_differ_from_grant_edits() {
        let mut before = mandara_config::ShellConfig::default();
        let mut after = before.clone();
        assert_eq!(before.plugins.settings, after.plugins.settings);
        after.plugins.settings.entry("demo".into()).or_default().insert("key".into(), toml::Value::Integer(1));
        assert_ne!(before.plugins.settings, after.plugins.settings);
        // Grant-only change must not look like a settings change.
        before.plugins.settings = after.plugins.settings.clone();
        after.plugins.grants.insert("demo".into(), Default::default());
        assert_eq!(before.plugins.settings, after.plugins.settings);
        assert_ne!(before.plugins.grants, after.plugins.grants);
    }

    /// A plugin a built-in id displaces is reported once per folder, not on
    /// every hot reload.
    #[test]
    fn a_displaced_plugin_is_reported_once_per_folder() {
        let dir = std::path::Path::new("/nonexistent/plugins/motion");
        assert!(super::first_report(dir));
        assert!(!super::first_report(dir), "a hot reload stays quiet");
        assert!(super::first_report(std::path::Path::new("/nonexistent/plugins/motion-copy")), "another folder is its own report");
    }

    /// A snapshot whose every write failed is kept and offered again, until
    /// a newer snapshot of the same file supersedes it.
    #[test]
    fn failed_storage_snapshots_are_kept_until_written_or_superseded() {
        use std::path::Path;
        let mut w = super::StorageWrites::default();
        let (a, b) = (Path::new("/s/a.json"), Path::new("/s/b.json"));
        let ga = w.begin(a);
        w.failed(a.into(), ga, "A1".into());
        assert_eq!(w.take_retries(), [(a.to_path_buf(), std::sync::Arc::<str>::from("A1"))], "kept after the tries ran out");
        // Retried as a new generation that fails again, then succeeds.
        let ga = w.begin(a);
        w.failed(a.into(), ga, "A1".into());
        let retries = w.take_retries();
        let ga = w.begin(a);
        assert_eq!(retries.len(), 1);
        w.written(a, ga);
        assert!(w.take_retries().is_empty(), "written: nothing left");
        // A newer snapshot of the file supersedes a failed one.
        let gb = w.begin(b);
        w.failed(b.into(), gb, "B1".into());
        w.begin(b);
        assert!(w.take_retries().is_empty(), "the newer snapshot wins");
    }

    /// Runs a future whose waits are all ready (the test's `wait`).
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
        }
    }

    /// The host's own write task and retry scheduling against a real write
    /// error: every try fails and the snapshot is kept; once the disk
    /// recovers, the retry path writes it and nothing is left to retry.
    #[test]
    fn the_host_write_task_keeps_and_retries_a_failed_snapshot() {
        let dir = std::env::temp_dir().join(format!("mandara-host-task-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocked");
        std::fs::write(&blocker, "not a folder").unwrap();
        let path = blocker.join("p.json");
        let json: std::sync::Arc<str> = "{\"a\":\"1\"}".into();
        let generation = super::storage_writes(|w| w.begin(&path));
        let tries = std::cell::Cell::new(0);
        block_on(super::run_storage_write(path.clone(), generation, json.clone(), || {
            tries.set(tries.get() + 1);
            async {}
        }));
        assert_eq!(tries.get(), super::STORAGE_WRITE_ATTEMPTS - 1, "waited between every try");
        assert!(!path.exists());
        std::fs::remove_file(&blocker).unwrap();
        let mut started = Vec::new();
        super::retry_unsaved_with(|p, g, j| {
            started.push(p.clone());
            block_on(super::run_storage_write(p, g, j, || async {}));
        });
        assert!(started.contains(&path), "the kept snapshot was retried");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), &*json);
        super::retry_unsaved_with(|p, _, _| assert_ne!(p, path, "written: not retried again"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The host's retry path against a real write error: every try fails,
    /// the snapshot is kept, and after the disk recovers the retry writes it.
    #[test]
    fn a_failed_storage_write_is_retried_after_the_disk_recovers() {
        let dir = std::env::temp_dir().join(format!("mandara-host-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocked");
        std::fs::write(&blocker, "not a folder").unwrap();
        let path = blocker.join("p.json");
        let json: std::sync::Arc<str> = "{\"a\":\"1\"}".into();
        let mut w = super::StorageWrites::default();
        let generation = w.begin(&path);
        for _ in 0..super::STORAGE_WRITE_ATTEMPTS {
            assert!(mandara_plugins::wasm::write_storage(&path, &json).is_err());
        }
        w.failed(path.clone(), generation, json.clone());
        std::fs::remove_file(&blocker).unwrap();
        for (p, j) in w.take_retries() {
            let generation = w.begin(&p);
            mandara_plugins::wasm::write_storage(&p, &j).unwrap();
            w.written(&p, generation);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), &*json);
        assert!(w.take_retries().is_empty(), "nothing left to retry");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Issue #10: plugins may only queue interface commands. Every allowed
    /// path is a real built-in command (a typo would silently block it),
    /// and nothing that starts programs or changes settings, startup apps,
    /// compositor config, plugins or the system is among them.
    #[test]
    fn plugins_may_only_run_interface_commands() {
        let mut registry = mandara_plugins::PluginRegistry::default();
        super::super::register_builtin(&mut registry);
        let paths: Vec<&str> = registry.commands.all().iter().map(|c| c.path).collect();
        for allowed in PLUGIN_COMMANDS {
            assert!(paths.contains(allowed), "`{allowed}` isn't a command");
        }
        for risky in ["launcher run", "apps launch", "config set", "hooks add", "plugins install", "updates apply", "session logout", "power off", "screenshot", "record", "compositor dispatch", "keep-awake", "profile apply"] {
            if paths.contains(&risky) {
                assert!(!plugin_may_run(risky), "plugins must not run `{risky}`");
            }
        }
        assert!(plugin_may_run("media play-pause") && !plugin_may_run("config set"));
    }

    /// No command a plugin may queue changes a setting except through its
    /// own granted capability. Finds, in the shell's own sources, every
    /// allowed command whose handler (or a function it calls in the same
    /// file, a few levels deep) writes the config, and requires each to be
    /// gated: by a capability (`theme mode` needs `theme.control`) or by
    /// refusing the writing action outright (`switcher bind`). A new
    /// writer fails this test until it is gated and listed here.
    #[test]
    fn allowed_commands_change_settings_only_through_their_capability() {
        use mandara_plugins::extension::{Capability, command_capability};
        use mandara_plugins::wasm::{PLUGIN_DENIED_ACTIONS, plugin_may_run_with};
        let sources = rust_sources(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")));
        let mut writers: Vec<&str> = Vec::new();
        let mut found: Vec<&str> = Vec::new();
        for (_, text) in &sources {
            for (at, _) in text.match_indices("CommandSpec::new") {
                // `CommandSpec::new(` or `new_output(`, then the path literal.
                let rest = &text[at + "CommandSpec::new".len()..];
                let rest = rest.strip_prefix("_output").unwrap_or(rest);
                let Some(rest) = rest.strip_prefix('(').map(|r| r.trim_start()).and_then(|r| r.strip_prefix('"')) else { continue };
                let Some(end) = rest.find('"') else { continue };
                let Some(path) = PLUGIN_COMMANDS.iter().copied().find(|p| *p == &rest[..end]) else { continue };
                let body = &rest[end..];
                let body = &body[..registration_end(body)];
                found.push(path);
                if writes_config(text, body, 0) && !writers.contains(&path) {
                    writers.push(path);
                }
            }
        }
        // Commands registered through a helper (`mutation_command("todo
        // add", …)`) or in a loop over `(path, …)` tuples: from the path
        // literal to the end of that registration (the next top-level
        // `r.command(` or the end of the function), a superset of the handler.
        for path in PLUGIN_COMMANDS.iter().copied().filter(|p| !found.contains(p)).collect::<Vec<_>>() {
            for (_, text) in &sources {
                for (at, _) in text.match_indices(&format!("\"{path}\"")) {
                    let rest = &text[at..];
                    let end = [rest.find("\n    r.command("), rest.find("\n}\n")].into_iter().flatten().min().unwrap_or(rest.len());
                    let body = &rest[..end];
                    // The path is a helper's argument (`mutation_command("…"`)
                    // or opens a `(path, …)` tuple a loop below registers.
                    let before = text[..at].trim_end();
                    let helper = before.ends_with("_command(");
                    let tuple = before.ends_with('(') && body.contains("r.command(") && (body.contains("CommandSpec::new") || body.contains("_command("));
                    if helper || tuple {
                        found.push(path);
                        if writes_config(text, body, 0) && !writers.contains(&path) {
                            writers.push(path);
                        }
                    }
                }
            }
        }
        for path in PLUGIN_COMMANDS {
            assert!(found.contains(path), "`{path}`'s handler wasn't found in the sources");
        }
        writers.sort_unstable();
        assert_eq!(writers, ["switcher", "theme mode"], "allowed commands that write settings: gate each one (a capability in command_capability, or an entry in PLUGIN_DENIED_ACTIONS) and list it here");
        assert_eq!(command_capability("theme mode"), Some(Capability::ThemeControl), "`theme mode` changes a setting only with theme.control granted");
        assert!(PLUGIN_DENIED_ACTIONS.contains(&("switcher", "bind")));
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!plugin_may_run_with("switcher", &args(&["bind"])) && !plugin_may_run_with("switcher", &args(&["BIND"])), "`switcher bind` writes a compositor shortcut");
        assert!(plugin_may_run_with("switcher", &args(&["next"])));
        assert!(plugin_may_run_with("theme mode", &args(&["dark"])), "allowed, and still gated by theme.control in run_commands");
    }

    /// Every `.rs` file under `root`, with its text up to its tests.
    fn rust_sources(root: &std::path::Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    // Tests (this one included) register nothing.
                    let mut text = std::fs::read_to_string(&path).unwrap();
                    text.truncate(text.find("\n#[cfg(test)]\nmod ").unwrap_or(text.len()));
                    out.push((path.display().to_string(), text));
                }
            }
        }
        out
    }

    /// Where a handler that starts `body` ends: the next registration, the
    /// next top-level `r.command(` or the end of the function.
    fn registration_end(body: &str) -> usize {
        [body.find("CommandSpec::new"), body.find("\n    r.command("), body.find("\n}\n")].into_iter().flatten().min().unwrap_or(body.len())
    }

    /// How deep [`writes_config`] follows calls into the same file.
    const CALL_DEPTH: usize = 3;
    /// What writing the config looks like in the shell's sources.
    const CONFIG_WRITES: &[&str] = &["update_config(", "set_pointer(", "write_atomic(", "flush_config("];

    /// Whether `body` writes the config itself or through a function of
    /// `file` it calls (followed [`CALL_DEPTH`] levels).
    fn writes_config(file: &str, body: &str, depth: usize) -> bool {
        if CONFIG_WRITES.iter().any(|w| body.contains(w)) {
            return true;
        }
        if depth >= CALL_DEPTH {
            return false;
        }
        let bytes = body.as_bytes();
        let mut called: Vec<&str> = Vec::new();
        let mut start = None;
        for (i, b) in bytes.iter().enumerate() {
            let ident = b.is_ascii_alphanumeric() || *b == b'_';
            match (ident, start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    if *b == b'(' && !called.contains(&&body[s..i]) {
                        called.push(&body[s..i]);
                    }
                    start = None;
                }
                _ => {}
            }
        }
        called.into_iter().any(|name| {
            let def = format!("fn {name}(");
            file.match_indices(&def).any(|(at, _)| {
                let rest = &file[at + def.len()..];
                let end = rest.find("\nfn ").into_iter().chain(rest.find("\npub fn ")).chain(rest.find("\n    fn ")).chain(rest.find("\n    pub fn ")).chain(rest.find("\npub(crate) fn ")).min().unwrap_or(rest.len());
                writes_config(file, &rest[..end], depth + 1)
            })
        })
    }
}
