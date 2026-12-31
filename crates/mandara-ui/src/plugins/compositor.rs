//! Compositor: a first-party plugin, on by default. Its live sync of the
//! generated drop-in (layer rules, window/tag rules, keybinds, palette
//! border colors), the Config doctor, Studio → Compositor and the
//! `compositor sync|check|fix|snooze|install-include` commands.
//!
//! Switched off or removed, Mandara writes no drop-in, sends River
//! nothing and checks no compositor config. The shell still talks to the
//! running compositor (workspaces, windows, outputs, overview, raw
//! dispatch, reload, shortcut state): those commands work while it is off.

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

mod status;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AsyncApp};
use mandara_config::compositor::{BorderColors, Target, include_installed, install_include};
use mandara_config::doctor::{self, CheckEnv, Report, fix as dfix, state as dstate};
use mandara_i18n::{t, tn};
use mandara_config::PluginsConfig;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginInstance, PluginManifest, PluginRegistry};
use serde_json::{Value, json};

use super::json;
use crate::hub::hub;
use crate::state::config;

pub const ID: &str = "compositor";

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't (the sync runs before and outside it). It ships switched on, so
/// only switching it off or removing it turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// Border colors derived from the active palette's target.
pub fn border_colors(cx: &App) -> BorderColors {
    let p = mandara_core::theme_entity(cx).read(cx).target().clone();
    BorderColors {
        active: p.primary.to_hex(),
        active_end: p.accent_gradient_end.to_hex(),
        inactive: p.surface_container_high.to_hex(),
        urgent: p.urgent_coral.to_hex(),
    }
}

type SyncInputs = (
    std::sync::Arc<dyn mandara_compositor::CompositorBackend>,
    std::sync::Arc<mandara_config::ShellConfig>,
    Option<BorderColors>,
);

fn sync_inputs(cx: &App) -> Result<SyncInputs, String> {
    let backend = hub(cx)
        .read(cx)
        .compositor
        .clone()
        .ok_or("no supported compositor is running")?;
    let cfg = config(cx).read(cx).snapshot();
    let borders = cfg
        .integrations
        .compositor_borders
        .then(|| border_colors(cx));
    Ok((backend, cfg, borders))
}

/// Writes the generated file for the running compositor (checked by the
/// Config doctor, rolled back if the compositor rejects it) and reloads it
/// when the user's config includes it. Blocking: always run off the UI
/// thread.
fn sync_with(
    backend: &dyn mandara_compositor::CompositorBackend,
    cfg: &mandara_config::ShellConfig,
    borders: Option<BorderColors>,
    preserve_outputs: bool,
    output_revision: mandara_services::outputs::Revision,
    epoch: Option<u64>,
) -> Result<Value, String> {
    let _file_lock = mandara_config::compositor_theme::lock().map_err(|error| error.to_string())?;
    // A background sync that waited for the lock while the plugin was
    // switched off (or stopped managing the drop-in) writes nothing.
    if epoch.is_some_and(|epoch| !sync_still_wanted(epoch)) {
        return Ok(Value::Null);
    }
    if include_installed(backend.target()) {
        mandara_services::outputs::reload_preserving(
            &cfg.compositor.outputs,
            preserve_outputs,
            output_revision,
            || sync_with_inner(backend, cfg, borders, preserve_outputs),
        )
    } else {
        sync_with_inner(backend, cfg, borders, preserve_outputs)
    }
}

fn sync_with_inner(
    backend: &dyn mandara_compositor::CompositorBackend,
    cfg: &mandara_config::ShellConfig,
    borders: Option<BorderColors>,
    preserve_outputs: bool,
) -> Result<Value, String> {
    let target = backend.target();
    let compositor = cfg.effective_compositor();
    // The config as the compositor reads it now (the stored report unless
    // a file or the compositor changed), so the write below can be judged.
    let (before, _) = dstate::check_cached(target);
    let written = RefCell::new(None);
    let write = || -> anyhow::Result<()> {
        *written.borrow_mut() = Some(backend.sync_managed_config(&compositor, borders.clone())?);
        Ok(())
    };
    let env = CheckEnv {
        version: doctor::installed_version(target),
        ..CheckEnv::default()
    };
    let guarded = dfix::guarded_write(&before, &env, &write).map_err(|e| format!("{e:#}"))?;
    for option in &guarded.left_out {
        tracing::info!(
            "config doctor: {} {} rejects `{option}`; left out of the drop-in",
            target.name(),
            guarded.after.version.as_deref().unwrap_or("?")
        );
    }
    if guarded.rolled_back {
        tracing::warn!(
            "config doctor: {} rejected the new drop-in, so the previous one was kept",
            target.name()
        );
    }
    dstate::record(guarded.after);
    let (path, emitted) = written.into_inner().ok_or("the drop-in was not written")?;
    let included = include_installed(target);
    // The cursor is the opt-in cursor themes plugin's: switched off,
    // Mandara touches no cursor setting at all.
    let cursors = cfg.cursors_enabled();
    // X11 and older toolkit apps read `~/.icons/default` (only a file
    // Mandara wrote is updated, and it goes when the theme is unset).
    if cursors
        && let Err(err) =
            mandara_config::input::sync_default_cursor(cfg.compositor.input.cursor.theme.as_deref())
    {
        tracing::warn!("default cursor: {err}");
    }
    if included {
        let reload = if preserve_outputs {
            backend.reload_config_only()
        } else {
            backend.reload_config()
        };
        reload.map_err(|e| format!("reload: {e:#}"))?;
        // Hyprland's `env = XCURSOR_*` lines only reach apps started later;
        // the cursor on screen changes through `setcursor`.
        let cursor = &cfg.compositor.input.cursor;
        if cursors && let Err(err) = backend.apply_cursor(cursor.theme.as_deref(), cursor.size) {
            tracing::warn!("live cursor: {err:#}");
        }
    }
    Ok(json!({
        "compositor": backend.kind(),
        "file": path,
        "included": included,
        "hint": (!included).then(|| format!("run `mandara msg compositor install-include` to add `{}` to {}", target.include_line(), target.user_config().display())),
        "skipped_binds": emitted.skipped,
    }))
}

/// Live re-syncs started / the newest one applied (ordering guard).
static SYNC_STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SYNC_APPLIED: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
/// Moved on whenever the plugin is switched off or stops managing the
/// drop-in: a background sync started before then writes nothing once it
/// has waited its turn.
static SYNC_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn sync_epoch() -> u64 {
    SYNC_EPOCH.load(std::sync::atomic::Ordering::SeqCst)
}

fn sync_still_wanted(epoch: u64) -> bool {
    sync_epoch() == epoch
}

/// Whether the plugin is on, as the watcher last saw it: the startup
/// Config doctor, which runs off the UI thread, checks it before it starts.
static PLUGIN_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Called when the plugin is switched off or stops managing the drop-in.
fn cancel_background_syncs() {
    SYNC_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Initial sync plus re-sync whenever the palette target or compositor
/// config changes.
pub fn init(cx: &mut App) {
    // The watcher below is installed even when management is off, so
    // turning "Manage the compositor" on later syncs without a restart.
    let (manage, plugin_on) = {
        let cfg = config(cx).read(cx).get();
        (cfg.compositor.manage, on(&cfg.plugins))
    };
    let inputs = sync_inputs(cx);
    let output_revision = mandara_services::outputs::current_revision();
    let generation = SYNC_STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let epoch = sync_epoch();
    PLUGIN_ON.store(plugin_on, std::sync::atomic::Ordering::SeqCst);
    // Off the UI thread: the sync checks the config with the compositor's
    // own checker, then the Config doctor announces new problems once.
    cx.spawn(async move |cx| {
        let task = mandara_services::runtime::unblock(move || {
            // Switched off, Mandara leaves the compositor's files alone and
            // checks nothing.
            if !plugin_on {
                return None;
            }
            let (backend, cfg, borders) = inputs.ok()?;
            let mut applied = SYNC_APPLIED.lock().unwrap_or_else(|e| e.into_inner());
            if generation < *applied {
                return None;
            }
            // Switched off (or unmanaged) while it waited: no write, though
            // the check below still runs if the plugin is on again.
            if sync_still_wanted(epoch) {
                *applied = generation;
                if sync_enabled(manage, backend.kind()) {
                    initial_sync(backend.as_ref(), &cfg, borders, output_revision, epoch);
                }
            }
            // Switched off while the sync waited its turn: no check either.
            if !PLUGIN_ON.load(std::sync::atomic::Ordering::SeqCst) {
                return None;
            }
            Some(dstate::check_cached(backend.target()).0)
        });
        if let Some(report) = task.await {
            announce(report, cx).await;
        }
    })
    .detach();
    watch(cx);
}

/// Records whether the plugin is on and says whether it just went from
/// off to on.
fn switched_on(was_on: &std::cell::Cell<bool>, now: bool) -> bool {
    !was_on.replace(now) && now
}

/// The Config doctor check for a plugin switched back on: the cached
/// check only, off the UI thread, with no drop-in write.
fn check_after_switch_on(cx: &mut App) {
    let Ok(backend) = backend(cx) else { return };
    cx.spawn(async move |cx| {
        let task = mandara_services::runtime::unblock(move || {
            // Switched off again before the check ran: check nothing.
            if !PLUGIN_ON.load(std::sync::atomic::Ordering::SeqCst) {
                return None;
            }
            Some(dstate::check_cached(backend.target()).0)
        });
        if let Some(report) = task.await {
            announce(report, cx).await;
        }
    })
    .detach();
}

fn initial_sync(
    backend: &dyn mandara_compositor::CompositorBackend,
    cfg: &mandara_config::ShellConfig,
    borders: Option<BorderColors>,
    output_revision: mandara_services::outputs::Revision,
    epoch: u64,
) {
    match sync_with(backend, cfg, borders, false, output_revision, Some(epoch)) {
        Ok(report) => {
            if let Some(hint) = report.get("hint").and_then(Value::as_str) {
                tracing::warn!("compositor drop-in written but not included yet: {hint}");
            }
            for skipped in report
                .get("skipped_binds")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                tracing::info!("keybind {skipped}");
            }
        }
        Err(err) => tracing::warn!("compositor sync: {err}"),
    }
}

/// One gentle notification about problems not announced before (and not
/// snoozed): the first problem in plain words, and a button that opens the
/// Config doctor in Studio.
async fn announce(report: Report, cx: &mut AsyncApp) {
    // The check ran in the background: the plugin may have been switched
    // off meanwhile.
    let wanted = |cx: &mut App| {
        let cfg = config(cx).read(cx).get();
        cfg.compositor.doctor_notify && on(&cfg.plugins)
    };
    if !cx.update(wanted) {
        return;
    }
    let fresh = cx.background_executor().spawn(async move {
        // Switched off meanwhile: leave the problems unannounced, so they
        // are announced once it is back on.
        if !PLUGIN_ON.load(std::sync::atomic::Ordering::SeqCst) {
            return (report, Vec::new());
        }
        let fresh = dstate::take_unannounced(&report);
        (report, fresh)
    });
    let (report, fresh) = fresh.await;
    let Some(first) = fresh.first() else { return };
    // Switched off (or notices turned off) while the problems were read:
    // put them back so they are announced later.
    if !cx.update(wanted) {
        cx.background_executor().spawn(async move { dstate::unannounce(&report, &fresh) }).await;
        // Switched back on while they were put back: a check that ran in
        // between found them still announced, so check again now.
        cx.update(|cx| {
            if wanted(cx) {
                check_after_switch_on(cx);
            }
        });
        return;
    }
    let compositor = report.target.name();
    let summary = tn(
        "{compositor} reports a problem in your config",
        "{compositor} reports {count} problems in your config",
        fresh.len(),
        &[("compositor", &compositor), ("count", &fresh.len())],
    );
    let place = first.place().map(|p| format!("{p}: ")).unwrap_or_default();
    let body = format!(
        "{place}{}",
        doctor::explain(first, report.target, report.version.as_deref())
    );
    let clicked = mandara_services::desktop_notify::post_with_action(
        t("Mandara Shell"),
        "monitor",
        &summary,
        &body,
        t("Open Config doctor"),
    );
    if clicked.recv().await == Ok(true) {
        cx.update(|cx| crate::state::open_studio_at(Some("compositor".into()), cx));
    }
}

/// Whether the native shortcuts editor may write Mandara's own binds into
/// the drop-in: only while the plugin is on and manages the drop-in.
fn shortcuts_manage(cfg: &mandara_config::ShellConfig) -> bool {
    cfg.effective_compositor().manage && on(&cfg.plugins)
}

/// The Keyboard shortcuts plugin as this shell sees it. A native Save or
/// Undo from Studio checks it after its waits, so a switch-off Studio has
/// not read yet (or an off and back on) still stops it before it writes.
fn shortcuts_editing(plugins: &mandara_config::PluginsConfig) -> mandara_services::shortcuts::Editing {
    use crate::plugins::shortcuts;
    mandara_services::shortcuts::Editing { on: shortcuts::on(plugins), switch_offs: plugins.switch_offs(shortcuts::ID) }
}

/// What a command's `compositor` argument takes: every compositor's id.
const COMPOSITOR_NAMES: [&str; Target::ALL.len()] = {
    let mut names = [""; Target::ALL.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = Target::ALL[i].id();
        i += 1;
    }
    names
};

/// The compositor a command names (`mango`, `niri`…), else the running one.
fn target_arg(name: Option<&str>, cx: &App) -> Result<Target, String> {
    match name {
        Some(name) => Target::parse(name).ok_or_else(|| {
            format!(
                "unknown compositor {name:?} ({})",
                COMPOSITOR_NAMES.join(", ")
            )
        }),
        None => Ok(backend(cx)?.target()),
    }
}

/// Runs `work` on a thread of its own and answers with its JSON.
fn pending(work: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Output {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work().map(|v| v.to_string()));
    });
    Output::Pending(rx)
}

/// What the drop-in is made of, compared to skip needless re-syncs.
/// Keyboard-layout labels are bar-only, so editing one never rewrites the
/// drop-in or reloads the compositor.
fn sync_key(cfg: &mandara_config::ShellConfig) -> String {
    let mut compositor = cfg.effective_compositor().into_owned();
    compositor.input.keyboard.labels.clear();
    // The Config doctor's notification switch isn't part of the drop-in.
    compositor.doctor_notify = true;
    // Switching the plugin back on writes the drop-in again.
    format!("{}{}", on(&cfg.plugins), serde_json::to_string(&compositor).unwrap_or_default())
}

/// A compositor edit is written to the drop-in once edits have rested
/// this long.
const SYNC_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

/// Writes the drop-in for the current config in the background.
fn start_sync(cx: &mut App, preserve_outputs: bool) {
    // Switched off while the sync waited: Mandara writes nothing.
    if !on(&config(cx).read(cx).get().plugins) {
        return;
    }
    let output_revision = mandara_services::outputs::current_revision();
    match sync_inputs(cx) {
        Ok((backend, cfg, borders)) => {
            let generation = SYNC_STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let epoch = sync_epoch();
            cx.spawn(async move |_| {
                mandara_services::runtime::unblock(move || {
                    // Background syncs may finish out of order: an older one
                    // never overwrites a newer drop-in.
                    let mut applied = SYNC_APPLIED.lock().unwrap_or_else(|e| e.into_inner());
                    if generation < *applied || !sync_still_wanted(epoch) {
                        return;
                    }
                    *applied = generation;
                    if let Err(err) = sync_with(
                        backend.as_ref(),
                        &cfg,
                        borders,
                        preserve_outputs,
                        output_revision,
                        Some(epoch),
                    ) {
                        tracing::warn!("compositor sync: {err}");
                    }
                })
                .await;
            })
            .detach();
        }
        Err(err) => tracing::warn!("compositor sync: {err}"),
    }
}

fn watch(cx: &mut App) {
    let pending: Rc<RefCell<Option<gpui::Task<()>>>> = Rc::default();
    let last: Rc<RefCell<(Option<BorderColors>, String)>> = Rc::default();
    let snapshot = |cx: &App| {
        let cfg = config(cx).read(cx).snapshot();
        (
            cfg.integrations
                .compositor_borders
                .then(|| border_colors(cx)),
            sync_key(&cfg),
        )
    };
    *last.borrow_mut() = snapshot(cx);
    // Cheap change key — the config generation (its snapshot's address)
    // and the palette target's border roles — checked before the costly
    // serialize-and-compare: the theme entity notifies on every frame of a
    // palette tween.
    let key = |cx: &App| {
        let generation = config(cx).read(cx).snapshot();
        let p = mandara_core::theme_entity(cx).read(cx).target();
        (
            generation,
            [
                p.primary,
                p.accent_gradient_end,
                p.surface_container_high,
                p.urgent_coral,
            ],
        )
    };
    let initial = key(cx);
    let last_key = RefCell::new((std::sync::Arc::downgrade(&initial.0), initial.1));
    let previous_outputs = RefCell::new(config(cx).read(cx).get().compositor.outputs.clone());
    let outputs_changed = Rc::new(std::cell::Cell::new(false));
    let was_on = std::cell::Cell::new(on(&config(cx).read(cx).get().plugins));
    let on_change = move |cx: &mut App| {
        let now_key = key(cx);
        if last_key
            .borrow()
            .0
            .upgrade()
            .is_some_and(|previous| std::sync::Arc::ptr_eq(&previous, &now_key.0))
            && last_key.borrow().1 == now_key.1
        {
            return;
        }
        *last_key.borrow_mut() = (std::sync::Arc::downgrade(&now_key.0), now_key.1);
        let (manage, plugin_on) = {
            let cfg = config(cx).read(cx).get();
            (cfg.compositor.manage, on(&cfg.plugins))
        };
        PLUGIN_ON.store(plugin_on, std::sync::atomic::Ordering::SeqCst);
        // Switched back on: problems left unannounced while it was off are
        // announced now, whether or not Mandara manages the drop-in.
        if switched_on(&was_on, plugin_on) {
            check_after_switch_on(cx);
        }
        if !plugin_on || !backend(cx).is_ok_and(|b| sync_enabled(manage, b.kind())) {
            // A sync still waiting for edits to rest is dropped with it, a
            // background one still waiting its turn writes nothing, and the
            // settings it carried count as unapplied, so switching back on
            // writes them.
            pending.borrow_mut().take();
            cancel_background_syncs();
            *last.borrow_mut() = Default::default();
            return;
        }
        let now = snapshot(cx);
        if *last.borrow() != now {
            *last.borrow_mut() = now;
            let outputs = config(cx).read(cx).get().compositor.outputs.clone();
            outputs_changed.set(outputs_changed.get() || *previous_outputs.borrow() != outputs);
            *previous_outputs.borrow_mut() = outputs;
            // Committed once the edits rest: a dragged Studio slider (gaps,
            // borders) rewrites and reloads the drop-in once, not per step.
            // A newer edit drops the waiting one.
            let outputs_changed = outputs_changed.clone();
            *pending.borrow_mut() = Some(cx.spawn(async move |cx| {
                cx.background_executor().timer(SYNC_SETTLE).await;
                cx.update(|cx| start_sync(cx, !outputs_changed.replace(false)));
            }));
        }
    };
    let on_change = Rc::new(on_change);
    let (a, b) = (on_change.clone(), on_change);
    cx.observe(&mandara_core::theme_entity(cx), move |_, cx| a(cx))
        .detach();
    cx.observe(&config(cx), move |_, cx| b(cx)).detach();
}

fn backend(cx: &App) -> Result<std::sync::Arc<dyn mandara_compositor::CompositorBackend>, String> {
    hub(cx)
        .read(cx)
        .compositor
        .clone()
        .ok_or_else(|| "no supported compositor is running".to_string())
}

fn sync_enabled(manage: bool, kind: mandara_compositor::CompositorKind) -> bool {
    // KWin writes only Mandara's own startup entry, never compositor
    // settings; Mandara writes nothing at all for the ones listed below it.
    match kind {
        mandara_compositor::CompositorKind::KWin => true,
        mandara_compositor::CompositorKind::Aqueous
        | mandara_compositor::CompositorKind::Labwc
        | mandara_compositor::CompositorKind::Cosmic
        | mandara_compositor::CompositorKind::DriftWM
        | mandara_compositor::CompositorKind::Jay
        | mandara_compositor::CompositorKind::Pinnacle
        | mandara_compositor::CompositorKind::Zoolander
        | mandara_compositor::CompositorKind::Dwl => false,
        _ => manage,
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(
            ID,
            mandara_i18n::tk("Compositor"),
            mandara_i18n::tk("Window rules, layouts and looks for your compositor, written to Mandara's own drop-in, and a doctor for its config"),
            None,
        ),
        |_, _, _| PluginInstance::empty(),
    );
    r.command(
        ID,
        CommandSpec::new(
            "compositor shortcuts state",
            mandara_i18n::tk("Current Mandara shortcut preferences for the native editor"),
            |_, cx| {
                let target = backend(cx)?.target();
                let config = config(cx).read(cx).snapshot();
                let effective = config.effective_compositor();
                serde_json::to_value(mandara_services::shortcuts::Preferences {
                    target,
                    manage: shortcuts_manage(&config),
                    keybinds: effective.keybinds.clone(),
                    editing: Some(shortcuts_editing(&config.plugins)),
                })
                .map_err(|error| error.to_string())
            },
        )
        .example("compositor shortcuts state")
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "compositor status",
            mandara_i18n::tk("Detected compositor and drop-in state"),
            |_, cx| {
                let backend = backend(cx)?;
                let kind = backend.kind();
                let cfg = config(cx).read(cx).get();
                let managed = on(&cfg.plugins) && sync_enabled(cfg.compositor.manage, kind) && !kind.target().self_configured();
                Ok(status::pending(kind, managed, backend.missing_access()))
            },
        )
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "compositor sync",
            mandara_i18n::tk("Regenerate the drop-in (rules, binds, border colors) and reload"),
            |_, cx| {
                let (backend, cfg, borders) = sync_inputs(cx)?;
                let output_revision = mandara_services::outputs::current_revision();
                Ok(pending(move || {
                    sync_with(backend.as_ref(), &cfg, borders, true, output_revision, None)
                }))
            },
        ),
    );
    r.command(
        ID,
        CommandSpec::new_output("compositor check", mandara_i18n::tk("Config doctor: check the compositor's config with its own checker; problems with file, line, explanation and fixes"), |a, cx| {
            let target = target_arg(a.get(0), cx)?;
            Ok(pending(move || Ok(dstate::record(doctor::check(target)).to_json())))
        })
        .arg(ArgSpec::optional("compositor", ArgKind::Enum, mandara_i18n::tk("defaults to the running one")).choices(&COMPOSITOR_NAMES))
        .example("compositor check"),
    );
    r.command(
        ID,
        CommandSpec::new_output("compositor fix", mandara_i18n::tk("Config doctor: fix a problem from the last check (backed up, re-checked, rolled back if worse)"), |a, cx| {
            let id = a.str(0)?.to_string();
            let fix = dfix::Fix::parse(a.str(1)?).ok_or("the fix is comment, remove or regenerate")?;
            let (backend, cfg, borders) = sync_inputs(cx)?;
            let target = target_arg(a.get(2), cx)?;
            Ok(pending(move || {
                let report = dstate::last_report(target).filter(|r| r.find(&id).is_some()).ok_or_else(|| format!("no problem {id} in the last check; run `mandara msg compositor check` first"))?;
                let regenerate = || backend.sync_managed_config(&cfg.effective_compositor(), borders.clone()).map(|_| ());
                let env = CheckEnv { version: report.version.clone(), ..CheckEnv::default() };
                let outcome = dfix::apply(&report, &id, fix, &env, &regenerate).map_err(|e| format!("{e:#}"))?;
                let after = dstate::record(outcome.after.clone());
                if fix == dfix::Fix::Regenerate && include_installed(target) {
                    backend.reload_config().map_err(|e| format!("reload: {e:#}"))?;
                }
                Ok(json!({ "fix": fix, "id": id, "resolved": outcome.resolved, "rolled_back": outcome.rolled_back, "backup": outcome.backup, "report": after.to_json() }))
            }))
        })
        .arg(ArgSpec::required("id", ArgKind::String, mandara_i18n::tk("the problem's id from `compositor check`")))
        .arg(ArgSpec::required("fix", ArgKind::Enum, mandara_i18n::tk("comment or remove (your files), regenerate (Mandara's drop-in)")).choices(&["comment", "remove", "regenerate"]))
        .arg(ArgSpec::optional("compositor", ArgKind::Enum, mandara_i18n::tk("defaults to the running one")).choices(&COMPOSITOR_NAMES))
        .example("compositor fix 1a2b3c4d comment"),
    );
    r.command(
        ID,
        CommandSpec::new("compositor snooze", mandara_i18n::tk("Config doctor: no reminders about the current problems until the config or the compositor changes"), |a, cx| {
            let target = target_arg(a.get(0), cx)?;
            let report = dstate::last_report(target).ok_or("nothing checked yet; run `mandara msg compositor check` first")?;
            dstate::snooze(&report);
            Ok(json!({ "snoozed": report.diagnostics.len() }))
        })
        .arg(ArgSpec::optional("compositor", ArgKind::Enum, mandara_i18n::tk("defaults to the running one")).choices(&COMPOSITOR_NAMES)),
    );
    r.command(
        ID,
        CommandSpec::new_output("compositor install-include", mandara_i18n::tk("Append the single include line to your compositor config (backup kept)"), |a, cx| {
            let target = target_arg(a.get(0), cx)?;
            let inputs = sync_inputs(cx);
            let output_revision = mandara_services::outputs::current_revision();
            Ok(pending(move || {
                let added = install_include(target).map_err(|e| format!("{e:#}"))?;
                let report = match (added, inputs) {
                    (true, Ok((backend, cfg, borders))) => sync_with(backend.as_ref(), &cfg, borders, false, output_revision, None).unwrap_or(Value::Null),
                    _ => Value::Null,
                };
                Ok(json!({ "file": target.user_config(), "added": added, "line": target.include_line(), "sync": report }))
            }))
        })
        .arg(ArgSpec::optional("compositor", ArgKind::Enum, mandara_i18n::tk("defaults to the running one")).choices(&COMPOSITOR_NAMES))
        .example("compositor install-include"),
    );
    r.command(
        ID,
        CommandSpec::new(
            "compositor reload",
            mandara_i18n::tk("Ask the compositor to reload its config"),
            |_, cx| {
                backend(cx)?.reload_config().map_err(|e| format!("{e:#}"))?;
                Ok(json!("reloaded"))
            },
        )
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output("compositor clients", mandara_i18n::tk("All windows"), |_, cx| {
            let backend = backend(cx)?;
            // The compositor may be slow to answer: never on the UI thread.
            Ok(pending(move || backend.get_all_clients().map(json).map_err(|e| format!("{e:#}"))))
        })
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output("compositor monitors", mandara_i18n::tk("Outputs as the compositor sees them"), |_, cx| {
            let backend = backend(cx)?;
            Ok(pending(move || backend.get_monitors().map(json).map_err(|e| format!("{e:#}"))))
        })
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new("compositor dispatch", mandara_i18n::tk("Raw compositor dispatch (MangoWM function, Hyprland dispatcher, Niri or Umbriel action, Sway, scroll or River command)"), |a, cx| {
            let cmd = a.str(0)?.to_string();
            let rest: Vec<String> = a.0.iter().skip(1).cloned().collect();
            let args: Vec<&str> = rest.iter().map(String::as_str).collect();
            backend(cx)?.dispatch_raw(&cmd, &args).map_err(|e| format!("{e:#}"))?;
            Ok(json!({ "dispatched": cmd, "args": rest }))
        })
        .arg(ArgSpec::required("command", ArgKind::String, mandara_i18n::tk("function / dispatcher / action name, then its arguments")))
        .example("compositor dispatch togglefloating")
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new(
            "compositor overview toggle",
            mandara_i18n::tk("Toggle the compositor overview (on MangoWM respects compositor.mango_overview.style, or an explicit mode)"),
            |a, cx| {
                let backend = backend(cx)?;
                let configured = config(cx).read(cx).snapshot().compositor.mango_overview.style;
                let style = match a.0.first().map(String::as_str) {
                    None | Some("") => configured,
                    Some(raw) => mandara_config::compositor::MangoOverviewStyle::parse(raw)
                        .ok_or_else(|| format!("unknown overview mode {raw:?} (classic, all, occupied, scroll_all, scroll_occupied)"))?,
                };
                // Explicit mode only changes MangoWM; other backends keep their own overview.
                let mango_style = if backend.kind() == mandara_compositor::CompositorKind::MangoWM { style } else { configured };
                let Some((cmd, args)) = crate::corners::overview_dispatch(backend.kind(), mango_style) else {
                    return Err(format!("overview is unavailable through the {:?} backend", backend.kind()));
                };
                mandara_core::shake::reset_all();
                backend.dispatch_raw(cmd, args).map_err(|e| format!("{e:#}"))?;
                Ok(json!({ "dispatched": cmd, "args": args, "style": format!("{style:?}") }))
            },
        )
        .arg(ArgSpec::optional(
            "mode",
            ArgKind::Enum,
            mandara_i18n::tk("MangoWM only: classic, all, occupied, scroll_all, scroll_occupied (default: the Studio setting)"),
        ).choices(&["classic", "all", "occupied", "scroll_all", "scroll_occupied"]))
        .example("compositor overview toggle")
        .example("compositor overview toggle scroll_occupied")
        .works_when_off(),
    );
}

#[cfg(test)]
mod tests {
    use super::{ID, on, shortcuts_manage, sync_enabled, sync_key};
    use mandara_config::ShellConfig;

    #[test]
    fn on_until_switched_off_or_removed() {
        let mut cfg = ShellConfig::default();
        assert!(on(&cfg.plugins), "the compositor plugin ships switched on");
        cfg.plugins.disabled.push(ID.into());
        assert!(!on(&cfg.plugins));
        cfg.plugins.disabled.clear();
        cfg.plugins.removed.push(ID.into());
        assert!(!on(&cfg.plugins));
    }

    #[test]
    fn the_shortcuts_editor_writes_no_mandara_binds_while_the_plugin_is_off() {
        let mut cfg = ShellConfig::default();
        assert!(shortcuts_manage(&cfg));
        cfg.plugins.disabled.push(ID.into());
        assert!(!shortcuts_manage(&cfg));
        let mut manual = ShellConfig::default();
        manual.compositor.manage = false;
        assert!(!shortcuts_manage(&manual));
    }

    /// The shell tells Studio's native save worker whether Keyboard
    /// shortcuts is on and how often it went off, independent of this
    /// (Compositor) plugin's own switch.
    #[test]
    fn the_shortcuts_state_reports_the_keyboard_shortcuts_plugin() {
        use crate::plugins::shortcuts;
        let mut cfg = ShellConfig::default();
        assert_eq!(super::shortcuts_editing(&cfg.plugins), mandara_services::shortcuts::Editing { on: true, switch_offs: 0 });
        cfg.plugins.disabled.push(ID.into());
        assert!(super::shortcuts_editing(&cfg.plugins).on, "the Compositor plugin is a different switch");
        let dir = tempfile::tempdir().unwrap();
        let mut store = mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        store.update(|c| mandara_plugins::lifecycle::set_enabled(c, shortcuts::ID, shortcuts::ID, false, None).unwrap());
        let off = super::shortcuts_editing(&store.get().plugins);
        assert!(!off.on && off.switch_offs > 0);
        store.update(|c| mandara_plugins::lifecycle::set_enabled(c, shortcuts::ID, shortcuts::ID, true, None).unwrap());
        assert_eq!(super::shortcuts_editing(&store.get().plugins), mandara_services::shortcuts::Editing { on: true, switch_offs: off.switch_offs }, "off and on again still counts");
    }

    #[test]
    fn switching_the_plugin_back_on_rewrites_the_drop_in() {
        let base = ShellConfig::default();
        let mut off = base.clone();
        off.plugins.disabled.push(ID.into());
        assert_ne!(sync_key(&base), sync_key(&off));
    }

    #[test]
    fn only_switching_the_plugin_on_checks_the_config_again() {
        let was_on = std::cell::Cell::new(true);
        assert!(!super::switched_on(&was_on, true), "staying on checks nothing new");
        assert!(!super::switched_on(&was_on, false), "switching off checks nothing");
        assert!(!super::switched_on(&was_on, false), "staying off checks nothing");
        assert!(super::switched_on(&was_on, true), "switching back on checks once");
        assert!(!super::switched_on(&was_on, true), "and only once");
    }

    #[test]
    fn switching_off_stops_background_syncs_that_already_started() {
        use super::{cancel_background_syncs, sync_epoch, sync_still_wanted};
        let epoch = sync_epoch();
        assert!(sync_still_wanted(epoch));
        cancel_background_syncs();
        assert!(!sync_still_wanted(epoch), "a sync queued before the switch writes nothing");
        assert!(sync_still_wanted(sync_epoch()), "one started afterwards runs");
    }

    /// Off, the plugin's own work (drop-in, Config doctor) stops, but the
    /// shell keeps talking to the compositor: hot corners, keyboard
    /// shortcuts, the window picker and `mandara setup` use these.
    #[test]
    fn only_the_shells_own_compositor_commands_work_while_off() {
        let mut r = mandara_plugins::PluginRegistry::default();
        super::register(&mut r);
        let manifest = &r.get(ID).expect("a compositor manifest").manifest;
        assert!(manifest.enabled_by_default, "on by default");
        let mut off: Vec<&str> = r.commands.all().iter().filter(|c| c.owner == ID && c.works_when_off).map(|c| c.path).collect();
        let mut gated: Vec<&str> = r.commands.all().iter().filter(|c| c.owner == ID && !c.works_when_off).map(|c| c.path).collect();
        off.sort_unstable();
        gated.sort_unstable();
        assert_eq!(
            off,
            [
                "compositor clients",
                "compositor dispatch",
                "compositor monitors",
                "compositor overview toggle",
                "compositor reload",
                "compositor shortcuts state",
                "compositor status",
            ]
        );
        assert_eq!(
            gated,
            [
                "compositor check",
                "compositor fix",
                "compositor install-include",
                "compositor snooze",
                "compositor sync",
            ]
        );
    }

    #[test]
    fn native_startup_sync_is_independent_of_drop_in_management() {
        use mandara_compositor::CompositorKind;
        assert!(sync_enabled(false, CompositorKind::KWin));
        for kind in [
            CompositorKind::Aqueous,
            CompositorKind::Labwc,
            CompositorKind::Cosmic,
            CompositorKind::DriftWM,
            CompositorKind::Jay,
            CompositorKind::Pinnacle,
            CompositorKind::Zoolander,
            CompositorKind::Dwl,
        ] {
            assert!(
                !sync_enabled(true, kind),
                "no drop-in for {kind:?}, whatever the switch says"
            );
        }
        for kind in [
            CompositorKind::MangoWM,
            CompositorKind::Niri,
            CompositorKind::Hyprland,
            CompositorKind::Umbriel,
            CompositorKind::Sway,
            CompositorKind::Scroll,
            CompositorKind::River,
        ] {
            assert!(!sync_enabled(false, kind));
            assert!(sync_enabled(true, kind));
        }
    }

    #[test]
    fn bar_labels_never_trigger_a_resync_but_input_does() {
        let base = ShellConfig::default();
        let mut labelled = base.clone();
        labelled
            .compositor
            .input
            .keyboard
            .labels
            .insert("ara".into(), "ع".into());
        assert_eq!(
            sync_key(&base),
            sync_key(&labelled),
            "a bar label is not compositor output"
        );
        let mut repeat = base.clone();
        repeat.compositor.input.keyboard.repeat_rate = Some(40);
        assert_ne!(sync_key(&base), sync_key(&repeat));
        let mut managed = base.clone();
        managed.compositor.manage = !base.compositor.manage;
        assert_ne!(
            sync_key(&base),
            sync_key(&managed),
            "turning management on re-syncs"
        );
    }

    /// Issue #324: every MangoWM overview setting Studio changes rewrites
    /// the drop-in and reloads MangoWM (the watcher re-syncs on a new key).
    #[test]
    fn overview_settings_rewrite_and_reload_the_drop_in() {
        let base = ShellConfig::default();
        let edits: [fn(&mut mandara_config::compositor::MangoOverview); 6] = [
            |o| o.gap_inner = Some(20),
            |o| o.gap_outer = Some(60),
            |o| o.gap = Some(20),
            |o| o.scroll_direction = Some(mandara_config::compositor::MangoOverviewScrollDirection::Horizontal),
            |o| o.focused_dim_opacity = Some(0.3),
            |o| o.unfocused_dim_opacity = Some(0.6),
        ];
        for edit in edits {
            let mut next = base.clone();
            edit(&mut next.compositor.mango_overview);
            assert_ne!(sync_key(&base), sync_key(&next), "{:?}", next.compositor.mango_overview);
        }
    }
}
