//! `mandara msg display …`: list outputs, change one property with an
//! automatic revert unless kept, saved profiles (applied on hotplug when
//! enabled), persistence to the compositor drop-ins, and external-monitor
//! brightness over DDC/CI.
//!
//! Displays is a first-party plugin, on by default. It owns the
//! arrangement, profiles and monitor brightness of Studio → Displays and
//! the `display …` commands. Switched off or removed, the hotplug watcher
//! ends, so no profile applies itself (a profile being applied is
//! cancelled), and Studio stops asking monitors about their brightness.
//! The screens stay exactly as they are: the saved arrangement is still
//! restored at start and written to the compositor, the brightness keys
//! still reach external monitors, and a change being tested still reverts
//! by itself, on or off: no profile applies over it, and it ends at once
//! when its monitor goes away, with a display left on. The brightness keys'
//! settings and software dimming stay on the page too. Recovery never
//! waits for the plugin: `display list`, `confirm`, `revert` and
//! `unpersist` always run. Which displays show the bar and other parts,
//! and the night light, aren't the plugin's.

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

use gpui::{App, Global};
use mandara_config::outputs::{DisplayProfile, OutputConfig, Transform, VrrMode};
use mandara_config::compositor::Target;
use mandara_config::{PluginsConfig, ShellConfig};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginInstance, PluginManifest, PluginRegistry};
use mandara_services::{ddc, outputs};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::state::{config, update_config};

/// The plugin's id; it owns the commands below.
pub const ID: &str = "displays";
/// Properties `display set` changes.
const PROPERTIES: &[&str] = &["mode", "scale", "transform", "position", "vrr", "enabled"];
/// Hertz per millihertz.
const MHZ_PER_HZ: f64 = 1000.0;

/// Parses `WIDTHxHEIGHT[@HZ]`.
fn parse_mode(s: &str) -> Option<(u32, u32, Option<u32>)> {
    let (size, hz) = match s.split_once('@') {
        Some((size, hz)) => (size, Some(hz.trim_end_matches("Hz").trim_end_matches("hz").parse::<f64>().ok()
                    .filter(|rate| {
                        rate.is_finite() && *rate > 0.0 && *rate <= i32::MAX as f64 / MHZ_PER_HZ
                    })?)),
        None => (s, None),
    };
    let (w, h) = size.split_once('x')?;
    let width = w.trim().parse::<u32>().ok()
        .filter(|value| *value > 0 && *value <= i32::MAX as u32)?;
    let height = h.trim().parse::<u32>().ok()
        .filter(|value| *value > 0 && *value <= i32::MAX as u32)?;
    Some((width, height, hz.map(|hz| (hz * MHZ_PER_HZ).round() as u32)))
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "on" | "true" | "1" | "yes" => Some(true),
        "off" | "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Applies one property to `base` (the head's present state).
pub fn set_property(base: &mut OutputConfig, property: &str, value: &str) -> Result<(), String> {
    let bad = || {
        tf("Invalid value {value} for {property}", &[("value", &value), ("property", &property)])
    };
    match property {
        "mode" => {
            let (w, h, r) = parse_mode(value).ok_or_else(bad)?;
            (base.width, base.height, base.refresh_mhz) = (Some(w), Some(h), r);
        }
        "scale" => {
            base.scale = Some(value.parse::<f32>().ok().filter(|s| {
                        s.is_finite()
                            && (mandara_config::outputs::MIN_SCALE
                                ..=mandara_config::outputs::MAX_SCALE)
                                .contains(s)
                    }).ok_or_else(bad)?)
        }
        "transform" => base.transform = Some(Transform::parse(value).ok_or_else(bad)?),
        "position" => {
            let (x, y) = value.split_once([',', 'x']).ok_or_else(bad)?;
            (base.x, base.y) = (Some(x.trim().parse().map_err(|_| bad())?), Some(y.trim().parse().map_err(|_| bad())?));
        }
        "vrr" => {
            base.vrr = Some(match value {
                "fullscreen" => VrrMode::Fullscreen,
                v => {
                    if parse_bool(v).ok_or_else(bad)? {
                        VrrMode::On
                    } else {
                        VrrMode::Off
                    }
                }
            })
        }
        "enabled" => base.enabled = parse_bool(value).ok_or_else(bad)?,
        _ => return Err(bad()),
    }
    Ok(())
}

/// Queues one hardware operation and returns its JSON reply asynchronously.
fn pending(f: impl FnOnce() -> Result<serde_json::Value, String> + Send + 'static) -> Output {
    let (tx, rx) = async_channel::bounded(1);
    mandara_services::runtime::spawn("display-command", async move {
        let _ = tx.send(outputs::jobs::run(f).await.map(|v| v.to_string()))
            .await;
    });
    Output::Pending(rx)
}

fn head_json(h: &outputs::Head) -> serde_json::Value {
    let (lw, lh) = h.logical_size();
    json!({
        "name": h.name,
        "description": h.description,
        "make": h.make,
        "model": h.model,
        "serial": h.serial,
        "enabled": h.enabled,
        "mode": h.current().map(|m| format!("{}x{}@{:.3}", m.width, m.height, m.refresh_mhz as f64 / MHZ_PER_HZ)),
        "modes": h.modes.iter().filter(|m| m.width > 0).map(|m| format!("{}x{}@{:.3}", m.width, m.height, m.refresh_mhz as f64 / MHZ_PER_HZ)).collect::<Vec<_>>(),
        "position": [h.x, h.y],
        "logical_size": [lw.round(), lh.round()],
        "scale": h.scale,
        "transform": h.transform.name(),
        "adaptive_sync": h.adaptive_sync,
        "physical_mm": [h.physical_mm.0, h.physical_mm.1],
    })
}

/// Saves the current arrangement as a profile named `name` (replacing one
/// with that name).
pub fn save_profile(name: &str, heads: &[outputs::Head], cx: &mut App) {
    let outputs = mandara_config::outputs::with_saved_vrr(heads.iter().map(outputs::Head::to_config).collect(), &config(cx).read(cx).get().compositor.outputs);
    let profile = DisplayProfile::new(name.to_string(), outputs);
    update_config(cx, move |c| {
        c.displays.used_profile(profile.id.clone());
        c.displays.profiles.retain(|p| p.name != profile.name);
        c.displays.profiles.push(profile);
    });
    ensure_hotplug(cx);
}

/// Writes the current arrangement to the compositor drop-in (survives
/// restarts; the compositor sync regenerates the file).
pub fn persist(arrangement: Vec<OutputConfig>, cx: &mut App) -> Option<async_channel::Receiver<Result<(), String>>> {
    update_config(cx, |c| {
        mandara_config::outputs::remember(&mut c.compositor.outputs, arrangement);
    });
    queue_output_preferences(cx, true)
}

/// Keep the tested arrangement and save the live state, including changes
/// made through profiles. Never persist an unapplied Studio draft.
pub fn keep(cx: &mut App) -> gpui::Task<Result<bool, String>> {
    cx.spawn(async move |cx| {
        let Some(kept) = outputs::jobs::run(outputs::confirm_and_snapshot).await? else {
            return Ok(false);
        };
        let saved = cx.update(|cx| {
            // It is on the screens now, also when saving it fails.
            let arrangement = kept.arrangement();
            if let Some(id) = kept.profile {
                update_config(cx, |c| c.displays.used_profile(id));
            }
            persist(arrangement, cx)
        });
        if let Some(saved) = saved {
            saved.recv().await.map_err(|error| error.to_string())??;
        }
        Ok(true)
    })
}

// ── Brightness keys on external monitors ────────────────────────────────────

/// Last brightness (`0..=1`) set or read over DDC/CI.
#[derive(Default)]
struct DdcLevel(Option<f32>);
impl Global for DdcLevel {}

/// The last level a monitor took (or was read at): what a rejected write
/// falls back to.
#[derive(Default)]
struct DdcConfirmed(Option<f32>);
impl Global for DdcConfirmed {}

/// Counts `sync_external` writes (`latest`), so a write that ends knows
/// whether a newer one has been asked for since, even one for the same
/// level, and how many have not ended yet (`open`).
#[derive(Default)]
struct DdcRequest {
    latest: u64,
    open: u32,
    /// Counts [`prime_ddc_level`]: of two reads under way, only the one
    /// asked for last says what the level is.
    reads: u64,
    /// A read was asked for while a write was under way: it follows once
    /// they have all ended.
    unread: bool,
}
impl Global for DdcRequest {}

/// Whether DDC access has actually succeeded, as opposed to a level merely
/// queued by `sync_external`. Software dimming must not treat a queued request
/// as hardware it can reach.
#[derive(Default)]
struct DdcCapable(bool);
impl Global for DdcCapable {}

/// Percent per whole.
const PERCENT: f32 = 100.0;

/// The lowest level brightness keys may reach (`displays.brightness.min_percent`).
pub fn min_level(cx: &App) -> f32 {
    config(cx).read(cx).get().displays.brightness.floor_percent() as f32 / PERCENT
}

/// The last known external-monitor brightness (desktops without a backlight).
pub fn ddc_level(cx: &App) -> Option<f32> {
    cx.try_global::<DdcLevel>().and_then(|l| l.0)
}

/// Whether external monitors are usable over DDC/CI. A queued brightness
/// request does not count until the write succeeds.
pub fn ddc_capable(cx: &App) -> bool {
    cx.try_global::<DdcCapable>().is_some_and(|c| c.0)
}

/// Sets every DDC/CI monitor to `level` when the brightness keys should
/// drive them (`sync_all`, or a machine without a backlight). `None` when
/// they shouldn't.
pub fn sync_external(level: f32, has_backlight: bool, cx: &mut App) -> Option<Output> {
    let b = config(cx).read(cx).get().displays.brightness.clone();
    if !b.ddc || (has_backlight && !b.sync_all) {
        if !b.ddc {
            cx.default_global::<DdcCapable>().0 = false;
        }
        return None;
    }
    let request = begin_ddc_write(level, cx);
    let asked = crate::soft_brightness::asked();
    // Keep any earlier confirmed capability while the write is in flight: a
    // brief `false` here would treat a known DDC monitor as software-only and
    // flash the overlay for the duration of the job.
    let percent = (level * PERCENT) as f64;
    let (tx, rx) = async_channel::bounded(1);
    let tried = Arc::new(AtomicBool::new(false));
    let ran = tried.clone();
    cx.spawn(async move |cx| {
        let result = outputs::jobs::run(move || {
            ran.store(true, Ordering::Release);
            if ddc::access() != ddc::Access::Ready {
                return Err(t("No access to /dev/i2c-* (Studio → Displays explains how)").into());
            }
            let mut set = serde_json::Map::new();
            let mut last_err: Option<String> = None;
            for m in ddc::monitors() {
                match ddc::set_monitor(&m, percent, b.floor_percent()) {
                    Ok(value) => {
                        set.insert(m.connector.clone(), json!(value));
                    }
                    Err(err) => last_err = Some(err),
                }
            }
            // `/dev/i2c-*` being open does not mean a monitor answered: only a
            // successful write confirms external hardware brightness. One
            // success still counts even when another monitor fails.
            let capable = !set.is_empty();
            if !capable {
                return Err(last_err.unwrap_or_else(|| t("No DDC/CI monitors answered").into()));
            }
            Ok((json!({ "brightness": set }), capable, last_err))
        })
        .await;
        cx.update(|cx| {
            let latest = end_ddc_write(request, level, result.is_ok(), cx);
            // (A laptop's own screen took it, whatever the monitors said.)
            if !has_backlight {
                crate::soft_brightness::write_ended(asked, level, result.is_ok(), latest);
            }
            // A write the busy display queue turned away never reached the
            // monitors: it says nothing about whether they answer.
            if tried.load(Ordering::Acquire) {
                cx.default_global::<DdcCapable>().0 = result.as_ref().is_ok_and(|(_, capable, _)| *capable);
            }
            if read_is_due(cx) {
                prime_ddc_level(cx);
            }
            if let Ok((value, ..)) = &result {
                tell_monitors(value, cx);
            }
            // soft_brightness::alpha reads DdcCapable; force a redraw so an
            // overlay that was software-only clears once hardware confirms.
            cx.refresh_windows();
        });
        let reply = match result {
            Ok((value, _, Some(err))) => {
                tracing::warn!("DDC brightness: {err}");
                Ok(value.to_string())
            }
            Ok((value, _, None)) => Ok(value.to_string()),
            Err(err) => Err(err),
        };
        let _ = tx.send(reply).await;
    })
    .detach();
    Some(Output::Pending(rx))
}

/// The sliders on single monitors follow a write to all of them.
fn tell_monitors(reply: &serde_json::Value, cx: &mut App) {
    if let Some(set) = reply["brightness"].as_object() {
        crate::display_brightness::all_set(set, cx);
    }
}

/// Starts a write of `level` to every DDC monitor: the brightness keys
/// continue from it. Returns its request number for [`end_ddc_write`].
fn begin_ddc_write(level: f32, cx: &mut App) -> u64 {
    cx.default_global::<DdcLevel>().0 = Some(level);
    let requests = cx.default_global::<DdcRequest>();
    requests.latest += 1;
    requests.open += 1;
    requests.latest
}

/// Settles the readout once the write `request` of `level` has ended.
/// Returns whether it was the last one asked for.
fn end_ddc_write(request: u64, level: f32, ok: bool, cx: &mut App) -> bool {
    if ok {
        cx.default_global::<DdcConfirmed>().0 = Some(level);
    }
    let confirmed = cx.default_global::<DdcConfirmed>().0;
    let requests = cx.default_global::<DdcRequest>();
    requests.open = requests.open.saturating_sub(1);
    let end = WriteEnd { latest: requests.latest == request, settled: requests.open == 0, ok };
    let known = &mut cx.default_global::<DdcLevel>().0;
    *known = level_after_write(*known, level, confirmed, end);
    end.latest
}

/// How a DDC write ended.
#[derive(Clone, Copy)]
struct WriteEnd {
    /// No newer write was asked for since.
    latest: bool,
    /// No other write is still waiting for its answer.
    settled: bool,
    /// The monitors took it.
    ok: bool,
}

/// The known DDC level once a write of `requested` ends. When the monitors
/// (or a full display queue) rejected the latest write, the readout goes
/// back to the last level a monitor took, so it never shows a value no
/// monitor took; a rejected older write leaves the newer request standing,
/// even one for the same level. Once nothing else is waiting, the readout
/// is what the monitors last took, even when newer writes were rejected
/// first (the queue turns those away at once, before older writes end).
fn level_after_write(known: Option<f32>, requested: f32, confirmed: Option<f32>, end: WriteEnd) -> Option<f32> {
    match end {
        WriteEnd { ok: true, settled: true, .. } => Some(requested),
        // The last write to end failed: the readout is what the monitors
        // last took, whichever write that was.
        WriteEnd { ok: false, settled: true, .. } | WriteEnd { ok: false, latest: true, .. } => confirmed,
        _ => known,
    }
}

/// Reads the external monitors' brightness once in the background so the
/// first brightness key starts from the real level where they are what it
/// changes: on a desktop, or with the laptop's own screen off.
pub fn prime_ddc_level(cx: &mut App) {
    // (While a write is on its way the monitors still tell their old level.)
    let Some(asked) = begin_ddc_read(cx) else { return };
    let cfg = config(cx).read(cx).snapshot();
    if !cfg.displays.brightness.ddc || mandara_services::backlight::primary().is_some() {
        return;
    }
    cx.spawn(async move |cx| {
        let level = mandara_services::runtime::unblock(|| { (ddc::access() == ddc::Access::Ready).then(ddc::monitors).and_then(|m| m.first().map(|m| m.percent() as f32 / PERCENT)) })
            .await;
        cx.update(|cx| end_ddc_read(asked, level, cx));
    })
    .detach();
}

/// Somebody changed a monitor in Plasma (its keys or settings): reads it, and
/// returns the level to show. `None` if there is none to show: a level of our
/// own is newer, the keys changed the laptop's own screen (its backlight tells
/// that), or Mandara leaves the monitors alone.
pub async fn changed_in_plasma(change: mandara_services::plasma_brightness::Change, cx: &mut gpui::AsyncApp) -> Option<f32> {
    let shared = mandara_services::backlight::primary().is_none();
    let (asked, own) = cx.update(|cx| {
        let wanted = config(cx).read(cx).get().displays.brightness.ddc;
        wanted.then(|| (shared.then(|| begin_ddc_read(cx)).flatten(), crate::display_brightness::moment(cx)))
    })?;
    let (connector, level) = mandara_services::runtime::unblock(move || ddc::changed_in_plasma(&change)).await?;
    cx.update(|cx| {
        if let Some(connector) = connector {
            crate::display_brightness::changed_elsewhere(&connector, level, own, cx);
        }
        let asked = asked.filter(|asked| read_counts(*asked, cx))?;
        end_ddc_read(asked, Some(level), cx);
        Some(level)
    })
}

/// What a read of the monitors' level must still find to count: the writes
/// and the reads asked for so far. `None` while a write hasn't ended, which
/// tells the level itself.
fn begin_ddc_read(cx: &mut App) -> Option<(u64, u64)> {
    let requests = cx.default_global::<DdcRequest>();
    requests.reads += 1;
    requests.unread = requests.open > 0;
    (!requests.unread).then_some((requests.latest, requests.reads))
}

/// Whether to read the monitors now that a write has ended: their level was
/// asked for meanwhile (another one may have been connected).
fn read_is_due(cx: &mut App) -> bool {
    let requests = cx.default_global::<DdcRequest>();
    requests.open == 0 && std::mem::take(&mut requests.unread)
}

/// No read under way counts any more.
fn drop_ddc_reads(cx: &mut App) {
    let requests = cx.default_global::<DdcRequest>();
    requests.reads += 1;
    requests.unread = false;
}

/// Whether nothing newer than the read `asked` was set or asked for.
fn read_counts(asked: (u64, u64), cx: &mut App) -> bool {
    let now = cx.default_global::<DdcRequest>();
    (now.latest, now.reads) == asked
}

/// The monitors answered the read `asked` with `level`. A level set, or
/// another read begun, since is newer. Whether the screens are drawn again.
fn end_ddc_read(asked: (u64, u64), level: Option<f32>, cx: &mut App) -> bool {
    if !read_counts(asked, cx) {
        return false;
    }
    let before = std::mem::replace(&mut cx.default_global::<DdcLevel>().0, level);
    cx.default_global::<DdcConfirmed>().0 = level;
    // (The software dimming goes by it, whatever the level.)
    let capable = std::mem::replace(&mut cx.default_global::<DdcCapable>().0, level.is_some());
    let followed = level.is_some_and(|level| crate::soft_brightness::follow_screen(level, cx));
    let changed = before != level || capable != level.is_some() || followed;
    if changed {
        cx.refresh_windows();
    }
    changed
}

// ── Profile auto-apply on hotplug ───────────────────────────────────────────

#[derive(Default)]
struct Hotplug(Option<outputs::Watch>);
impl Global for Hotplug {}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// Whether saved profiles apply by themselves when monitors come and go.
fn auto_profiles(cfg: &ShellConfig) -> bool {
    on(&cfg.plugins) && cfg.displays.auto_profiles
}

/// Whether the saved arrangement is Mandara's to put back when a monitor
/// returns: nobody else does it on the compositor `target`.
fn returns_saved(cfg: &ShellConfig, target: Option<Target>) -> bool {
    on(&cfg.plugins) && !cfg.compositor.outputs.is_empty() && target.is_some_and(|target| !mandara_config::outputs::returns_displays(target))
}

/// Whether anything needs the hotplug watcher.
fn wants_hotplug(cfg: &ShellConfig, target: Option<Target>) -> bool {
    auto_profiles(cfg) && !cfg.displays.profiles.is_empty() || returns_saved(cfg, target)
}

/// What to apply by itself for the monitors `connected`: the profile saved
/// for them, or else the saved arrangement.
fn profile_to_apply(cfg: &ShellConfig, target: Option<Target>, connected: &std::collections::BTreeSet<String>) -> Option<DisplayProfile> {
    let profile = auto_profiles(cfg).then(|| cfg.displays.matching_profile(connected)).flatten().cloned();
    profile.or_else(|| returns_saved(cfg, target).then(|| DisplayProfile::saved_arrangement(cfg.compositor.outputs.clone())))
}

/// The compositor of this session.
fn target(cx: &App) -> Option<Target> {
    crate::hub::hub(cx).read(cx).compositor.as_ref().map(|backend| backend.target())
}

/// Ends the hotplug watcher; a profile it was applying is cancelled.
pub(crate) fn stop(cx: &mut App) {
    drop(cx.default_global::<Hotplug>().0.take());
}

/// Starts (or stops) the hotplug watcher to match the plugin,
/// `displays.auto_profiles`, whether any profile exists and whether the
/// compositor leaves the saved arrangement to Mandara.
pub fn ensure_hotplug(cx: &mut App) {
    ensure_hotplug_with(outputs::watch, cx);
}

/// What a hotplug watcher calls with the monitors, now and on each change.
type OnHeads = Box<dyn FnMut(Vec<outputs::Head>) + Send>;

/// [`ensure_hotplug`], starting the watcher with `watch`.
fn ensure_hotplug_with(watch: impl FnOnce(OnHeads) -> Result<outputs::Watch, String>, cx: &mut App) {
    let want = wants_hotplug(config(cx).read(cx).get(), target(cx));
    let running = cx.try_global::<Hotplug>().is_some_and(|h| h.0.as_ref().is_some_and(outputs::Watch::is_alive));
    if want == running {
        return;
    }
    if !want {
        stop(cx);
        return;
    }
    let (tx, rx) = async_channel::bounded::<Vec<outputs::Head>>(1);
    let watch = match watch(Box::new(move |heads| {
        let _ = tx.force_send(heads);
    })) {
        Ok(watch) => watch,
        Err(error) => {
            tracing::warn!("display hotplug watcher: {error}");
            return;
        }
    };
    let stop = watch.stopped();
    cx.default_global::<Hotplug>().0 = Some(watch);
    cx.spawn(async move |cx| {
        let store = cx.clone();
        let matching = |connected: &std::collections::BTreeSet<String>| cx.update(|cx| profile_to_apply(config(cx).read(cx).get(), target(cx), connected));
        let applied = |profile: DisplayProfile, applied: outputs::Applied| {
            if profile.is_saved_arrangement() {
                return;
            }
            store.update(|cx| {
                let mut saved = profile.outputs;
                mandara_config::outputs::remember(&mut saved, applied.heads.iter().map(outputs::Head::to_config));
                update_config(cx, |config| mandara_config::outputs::remember(&mut config.compositor.outputs, saved));
            });
        };
        outputs::follow_profiles(rx, stop, matching, applied).await;
    })
    .detach();
}

/// Starts the hotplug watcher when needed and follows config changes.
pub fn init(cx: &mut App) {
    ensure_hotplug(cx);
    persist_output_preferences(cx);
    prime_ddc_level(cx);
    let cfg = config(cx).read(cx).snapshot();
    let output_revision = outputs::current_revision();
    cx.spawn(async move |_| {
        let wanted = mandara_services::runtime::unblock(move || {
            // A test that the shell before this one was running.
            outputs::resume();
            // The hotplug watcher handles an enabled profile, including its first snapshot.
            (!cfg.compositor.outputs.is_empty() && outputs::supported())
                .then(|| (cfg.compositor.outputs.clone(), auto_profiles(&cfg).then(|| cfg.displays.clone())))
        })
        .await;
        if let Some((saved, profiles)) = wanted
            && let Err(err) = outputs::restore(saved, profiles, output_revision).await
        {
            tracing::warn!("displays: restoring the saved arrangement: {err}");
        }
    })
    .detach();
    let store = config(cx);
    // Turning "Control external monitors" on live reads the monitors'
    // level again, so the next brightness key starts from it (it was only
    // read at startup, leaving desktops with "no backlight" until a restart).
    let mut ddc_on = store.read(cx).get().displays.brightness.ddc;
    cx.observe(&store, move |store, cx| {
        ensure_hotplug(cx);
        persist_output_preferences(cx);
        let now = store.read(cx).get().displays.brightness.ddc;
        if now && !ddc_on {
            prime_ddc_level(cx);
        } else if !now && ddc_on {
            drop_ddc_reads(cx);
        }
        ddc_on = now;
    })
    .detach();
}

/// One active writer and one newest snapshot; no resident blocking thread.
struct OutputPreferences(mandara_services::compositor_config::persistence::Writer);
impl Global for OutputPreferences {}

fn persist_output_preferences(cx: &mut App) {
    queue_output_preferences(cx, false);
}

fn queue_output_preferences(cx: &mut App, wait: bool) -> Option<async_channel::Receiver<Result<(), String>>> {
    use mandara_config::compositor_theme;
    let backend = crate::hub::hub(cx).read(cx).compositor.clone()?;
    let target = backend.target();
    if !compositor_theme::supported(target) { return None; }
    if cx.try_global::<OutputPreferences>().is_none() {
        cx.set_global(OutputPreferences(mandara_services::compositor_config::persistence::Writer::new(target)));
    }
    cx.global::<OutputPreferences>().0.submit(&config(cx).read(cx).get().compositor.outputs, wait)
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Displays"), tk("Arrange your screens, save them as profiles and set monitor brightness"), None), |_, _, _| PluginInstance::empty());
    r.command(
        ID,
        CommandSpec::new_output("display list", tk("Connected displays with modes, position, scale and rotation (wlr-output-management)"), |_, _| {
            Ok(pending(|| {
            let heads = outputs::heads()?;
            Ok(json!({ "outputs": heads.iter().map(head_json).collect::<Vec<_>>(), "heads":heads, "revert": outputs::test_state(), "revert_pending_secs": outputs::revert_remaining().map(|d| d.as_secs()) }))
        }))
        })
        .works_when_off(),
    );
    r.command(ID,CommandSpec::new_output("display test",tk("Test a display arrangement from JSON, keeping unrelated changes made since the draft"),|arguments,cx| {
        let request: outputs::TestRequest = serde_json::from_str(&arguments.rest(0)).map_err(|error|error.to_string())?;
        let seconds = config(cx).read(cx).get().displays.revert_secs();
        Ok(pending(move || {
            let seconds = match (request.before,request.profile) {
                (Some(before),_) => outputs::apply_edits_with_revert(&before,&request.outputs,seconds)?,
                (None,Some(profile)) => outputs::apply_profile_with_revert(&request.outputs,profile,seconds)?,
                (None,None) => outputs::apply_with_revert(&request.outputs,seconds)?,
            };
            Ok(json!({"reverts_in_secs":seconds}))
        }))
    }).arg(ArgSpec::required("json",ArgKind::String,tk("display draft as JSON"))));
    r.command(
        ID,
        CommandSpec::new_output("display set", tk("Change one display property; it reverts after the countdown unless `display confirm` keeps it"), |a, cx| {
            let (name, property, value) = (a.str(0)?.to_string(), a.str(1)?.to_string(), a.str(2)?.to_string());
            let secs = config(cx).read(cx).get().displays.revert_secs();
            Ok(pending(move || {
                let heads = outputs::heads()?;
                let head = heads.iter().find(|h| h.name == name).ok_or_else(|| tf("No display named {name}", &[("name", &name)]))?;
                let mut change = head.to_config();
                set_property(&mut change, &property, &value)?;
                let secs = outputs::apply_edits_with_revert(&[head.to_config()], &[change], secs)?;
                Ok(json!({ "applied": true, "output": name, "property": property, "value": value, "reverts_in_secs": secs, "keep": "mandara msg display confirm" }))
            }))
        })
        .arg(ArgSpec::required("output", ArgKind::String, tk("connector, e.g. DP-1")))
        .arg(ArgSpec::required("property", ArgKind::Enum, tk("what to change")).choices(PROPERTIES))
        .arg(ArgSpec::required("value", ArgKind::String, tk("e.g. 2560x1440@144, 1.5, 90, 1920,0, on")))
        .example("display set DP-1 mode 2560x1440@144"),
    );
    r.command(ID, CommandSpec::new_output("display confirm", tk("Keep the display change being tested"), |_, cx| {
                let task = keep(cx);
                let (tx, rx) = async_channel::bounded(1);
                cx.spawn(async move |_| {
                    let result = task.await.map(|kept| json!({ "kept": kept }).to_string());
                    let _ = tx.send(result).await;
                })
                .detach();
                Ok(Output::Pending(rx)) })
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output("display revert", tk("Undo the display change being tested right away"), |_, _| {
                Ok(pending(|| {
                    outputs::revert_now().map(|r| json!({ "reverted": r }))
                }))
            },
        )
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output("display dismiss", tk("Leave the displays as they are and forget a change that couldn't be undone"), |_, _| {
            Ok(pending(|| Ok(json!({ "dismissed": outputs::dismiss()? }))))
        })
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output("display persist", tk("Write the current display arrangement to the compositor drop-in so it survives restarts"), |_, cx| {
            let (tx,rx) = async_channel::bounded(1);
            cx.spawn(async move |cx| {
                let result = async {
                    let heads = outputs::jobs::run(outputs::heads_to_save).await?;
                    if let Some(saved) = cx.update(|cx| persist(heads.iter().map(outputs::Head::to_config).collect(), cx)) {
                        saved.recv().await.map_err(|error| error.to_string())??;
                    }
                    // What is saved is what someone wants from now on.
                    outputs::jobs::run(outputs::dismiss).await?;
                    Ok(json!({ "persisted": heads.iter().map(|head| &head.name).collect::<Vec<_>>() }).to_string())
                }.await;
                let _ = tx.send(result).await;
            }).detach();
            Ok(Output::Pending(rx))
        }),
    );
    r.command(
        ID,
        CommandSpec::new("display unpersist", tk("Stop writing display settings to the compositor drop-in (your own config decides again)"), |_, cx| {
            update_config(cx, |c| c.compositor.outputs.clear());
            Ok(json!({ "persisted": [] }))
        })
        .works_when_off(),
    );
    r.command(
        ID,
        CommandSpec::new_output("display profile list", tk("Saved display profiles and which one matches the connected monitors"), |_, cx| {
            let cfg = config(cx).read(cx).snapshot();
            Ok(pending(move || {
                let connected = outputs::identities(&outputs::heads()?);
            let list: Vec<_> = cfg.displays.profiles.iter().map(|p| json!({ "name": p.name, "monitors": p.identities(), "matches": p.matches(&connected) })).collect();
            Ok(json!({ "profiles": list, "auto_apply": cfg.displays.auto_profiles }))
        }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output("display profile save", tk("Save the current arrangement as a profile (applied automatically when the same monitors connect)"), |a, cx| {
            let name = a.rest(0);
            if name.trim().is_empty() {
                return Err(t("Give the profile a name").into());
            }
            let name = name.trim().to_string();
            let (tx,rx) = async_channel::bounded(1);
            cx.spawn(async move |cx| {
                let result = outputs::jobs::run(outputs::heads_to_save).await.map(|heads| {
                    cx.update(|cx| save_profile(&name, &heads, cx));
                    json!({ "saved": name, "monitors": outputs::identities(&heads) }).to_string()
                });
                let _ = tx.send(result).await;
            }).detach();
            Ok(Output::Pending(rx))
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("profile name")))
        .example("display profile save Desk"),
    );
    r.command(
        ID,
        CommandSpec::new_output("display profile apply", tk("Apply a saved display profile"), |a, cx| {
            let name = a.rest(0);
            let profile = config(cx).read(cx).get().displays.profiles.iter().find(|p| p.name == name.trim()).cloned().ok_or_else(|| tf("No profile named {name}", &[("name", &name)]))?;
                let (sender, receiver) = async_channel::bounded(1);
                cx.spawn(async move |cx| {
                    let preferences = profile.outputs.clone();
                    let result =
                        outputs::jobs::run(move || outputs::apply_and_snapshot(&profile.outputs))
                            .await
                            .map(|applied| {
                                if outputs::current_revision() == applied.revision {
                                    cx.update(|cx| {
                                        let mut saved = preferences;
                                        mandara_config::outputs::remember(
                                            &mut saved,
                                            applied.heads.iter().map(outputs::Head::to_config),
                                        );
                                        update_config(cx, |config| {
                                            config.displays.used_profile(profile.id.clone());
                                            mandara_config::outputs::remember(
                                                &mut config.compositor.outputs,
                                                saved,
                                            )
                                        });
                                    });
                                }
                                json!({ "applied": profile.name }).to_string()
                            });
                    let _ = sender.send(result).await;
                })
                .detach();
                Ok(Output::Pending(receiver))
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("profile name"))),
    );
    r.command(
        ID,
        CommandSpec::new("display profile delete", tk("Delete a saved display profile"), |a, cx| {
            let name = a.rest(0).trim().to_string();
            let existed = config(cx).read(cx).get().displays.profiles.iter().any(|p| p.name == name);
            update_config(cx, |c| c.displays.profiles.retain(|p| p.name != name));
            Ok(json!({ "deleted": existed }))
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("profile name"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("display brightness status", tk("External monitors answering DDC/CI and their brightness (JSON text)"), |_, _| {
            Ok(pending(|| {
                let access = ddc::access();
                let monitors = if access == ddc::Access::Ready { ddc::monitors() } else { Vec::new() };
                Ok(json!({ "access": access, "monitors": monitors.iter().map(|m| json!({ "output": m.connector, "percent": m.percent(), "bus": m.bus })).collect::<Vec<_>>() }))
            }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output("display brightness", tk("Set an external monitor's brightness over DDC/CI (or `all`)"), |a, cx| {
            let target = a.str(0)?.to_string();
            let percent = a.number(1)?;
            let cfg = config(cx).read(cx).snapshot();
            if !cfg.displays.brightness.ddc {
                return Err(t("External monitor brightness is off (Studio → Displays)").into());
            }
            let min = cfg.displays.brightness.floor_percent();
            // `all` moves the level the brightness keys continue from, as a
            // write the readout follows like the keys' own.
            let all = (target == "all" && percent.is_finite()).then(|| {
                let level = (ddc::floored_percent(percent, min) as f32) / PERCENT;
                (begin_ddc_write(level, cx), level)
            });
            let tried = Arc::new(AtomicBool::new(false));
            let ran = tried.clone();
            let write = move || {
                ran.store(true, Ordering::Release);
                if let ddc::Access::NoPermission { group } = ddc::access() {
                    return Err(tf("No access to /dev/i2c-*: add yourself to the {group} group and log in again", &[("group", &group.unwrap_or_else(|| "i2c".into()))]));
                }
                // Like the brightness keys: every monitor is tried, and one
                // that answers counts even when another fails.
                let mut set = serde_json::Map::new();
                let mut last_err = None;
                let mut note = |name: String, result: Result<u32, String>| match result {
                    Ok(taken) => {
                        set.insert(name, json!(taken));
                    }
                    Err(err) => last_err = Some(err),
                };
                if target == "all" {
                    for m in ddc::monitors() {
                        let result = ddc::set_monitor(&m, percent, min);
                        note(m.connector, result);
                    }
                } else {
                    let result = ddc::set_percent(&target, percent, min);
                    note(target, result);
                }
                if set.is_empty() {
                    return Err(last_err.unwrap_or_else(|| t("No DDC/CI monitors answered").into()));
                }
                if let Some(err) = last_err {
                    tracing::warn!("DDC brightness: {err}");
                }
                Ok(json!({ "brightness": set }))
            };
            let Some((request, level)) = all else { return Ok(pending(write)) };
            let (tx, rx) = async_channel::bounded(1);
            cx.spawn(async move |cx| {
                let result = outputs::jobs::run(write).await;
                // Ok only once a monitor answered, even if another failed.
                let took = result.is_ok();
                cx.update(|cx| {
                    end_ddc_write(request, level, took, cx);
                    // As in sync_external: a write the busy queue turned
                    // away leaves what the monitors are known to do.
                    if tried.load(Ordering::Acquire) {
                        cx.default_global::<DdcCapable>().0 = took;
                    }
                    if read_is_due(cx) {
                        prime_ddc_level(cx);
                    }
                    if let Ok(value) = &result {
                        tell_monitors(value, cx);
                    }
                    // Nothing observes DdcLevel: repaint so the bar shows the
                    // settled level, not a rejected one.
                    cx.refresh_windows();
                });
                let _ = tx.send(result.map(|v| v.to_string())).await;
            })
            .detach();
            Ok(Output::Pending(rx))
        })
        .arg(ArgSpec::required("output", ArgKind::String, tk("connector or all")))
        .arg(ArgSpec::required("percent", ArgKind::Number, "1-100"))
        .example("display brightness all 60"),
    );
}

#[cfg(test)]
mod tests {
    /// Two reads of the monitors under way after a change of displays: the
    /// one asked for last is right, whichever answers first.
    #[gpui::test]
    fn only_the_newest_read_of_the_monitors_counts(cx: &mut gpui::TestAppContext) {
        use super::{begin_ddc_read, begin_ddc_write, ddc_level, drop_ddc_reads, end_ddc_read, end_ddc_write};
        cx.update(|cx| {
            let (old, new) = (begin_ddc_read(cx).unwrap(), begin_ddc_read(cx).unwrap());
            end_ddc_read(new, Some(0.8), cx);
            end_ddc_read(old, Some(0.2), cx);
            assert_eq!(ddc_level(cx), Some(0.8));
            let before = begin_ddc_read(cx).unwrap();
            let write = begin_ddc_write(0.5, cx);
            end_ddc_read(before, Some(0.8), cx);
            assert_eq!(ddc_level(cx), Some(0.5), "set meanwhile");
            assert!(begin_ddc_read(cx).is_none(), "the monitors haven't taken it yet");
            end_ddc_write(write, 0.5, true, cx);
            let off = begin_ddc_read(cx).unwrap();
            drop_ddc_reads(cx);
            end_ddc_read(off, Some(0.9), cx);
            assert_eq!(ddc_level(cx), Some(0.5), "switched off meanwhile");
            // Plasma's own keys, and a level of ours that came and went while
            // the monitor was asked for theirs.
            let keys = begin_ddc_read(cx).unwrap();
            assert!(super::read_counts(keys, cx));
            let write = begin_ddc_write(0.3, cx);
            end_ddc_write(write, 0.3, true, cx);
            assert!(!super::read_counts(keys, cx), "nothing to show");
            end_ddc_read(keys, Some(0.9), cx);
            assert_eq!(ddc_level(cx), Some(0.3));
        });
    }

    /// The monitors turned a level down and are read at the one they had:
    /// they can be set after all, so what was dimmed for them is drawn again.
    #[gpui::test]
    fn monitors_that_answer_again_are_drawn_again(cx: &mut gpui::TestAppContext) {
        use super::{DdcCapable, begin_ddc_read, end_ddc_read};
        cx.update(|cx| {
            let read = |level, cx: &mut gpui::App| {
                let asked = begin_ddc_read(cx).unwrap();
                end_ddc_read(asked, level, cx)
            };
            assert!(read(Some(0.6), cx));
            assert!(!read(Some(0.6), cx), "nothing new");
            cx.set_global(DdcCapable(false));
            assert!(read(Some(0.6), cx), "the same level, but set by the monitors now");
            assert!(!read(Some(0.6), cx));
        });
    }

    /// Another monitor came while brightness steps were still on their way:
    /// its level is read once the last of them has ended.
    #[gpui::test]
    fn a_read_asked_for_during_writes_follows_them(cx: &mut gpui::TestAppContext) {
        use super::{begin_ddc_read, begin_ddc_write, drop_ddc_reads, end_ddc_write, read_is_due};
        cx.update(|cx| {
            let (first, second) = (begin_ddc_write(0.5, cx), begin_ddc_write(0.6, cx));
            assert!(begin_ddc_read(cx).is_none());
            end_ddc_write(first, 0.5, true, cx);
            assert!(!read_is_due(cx), "one is still on its way");
            end_ddc_write(second, 0.6, false, cx);
            assert!(read_is_due(cx));
            assert!(!read_is_due(cx), "once is enough");
            let write = begin_ddc_write(0.7, cx);
            assert!(begin_ddc_read(cx).is_none());
            drop_ddc_reads(cx);
            end_ddc_write(write, 0.7, true, cx);
            assert!(!read_is_due(cx), "switched off meanwhile");
        });
    }

    #[test]
    fn a_rejected_ddc_write_puts_the_level_back() {
        use super::{WriteEnd, level_after_write};
        let end = |latest, settled, ok| WriteEnd { latest, settled, ok };
        // The monitor last took 0.95.
        assert_eq!(level_after_write(Some(1.0), 1.0, Some(0.95), end(true, true, true)), Some(1.0), "taken");
        assert_eq!(level_after_write(Some(1.0), 1.0, Some(0.95), end(true, true, false)), Some(0.95), "a full queue rejected it");
        assert_eq!(level_after_write(Some(0.9), 1.0, Some(0.95), end(false, false, false)), Some(0.9), "a newer request stands");
        // 0.6, 0.8 and 0.6 again from 0.5: the first one failing leaves the
        // third standing although it asked for the same level.
        assert_eq!(level_after_write(Some(0.6), 0.6, Some(0.5), end(false, false, false)), Some(0.6));
        // 0.5 then 0.6 both rejected: back to what a monitor took, not 0.5.
        assert_eq!(level_after_write(Some(0.6), 0.6, Some(0.95), end(true, false, false)), Some(0.95));
        assert_eq!(level_after_write(Some(0.5), 0.5, None, end(true, true, false)), None, "nothing was confirmed yet");
        // From 0.5, 0.6 is taken by the queue and 0.8 turned away at once:
        // the readout goes back to 0.5, then 0.6 lands and is what shows.
        let rolled_back = level_after_write(Some(0.8), 0.8, Some(0.5), end(true, false, false));
        assert_eq!(rolled_back, Some(0.5));
        assert_eq!(level_after_write(rolled_back, 0.6, Some(0.6), end(false, true, true)), Some(0.6));
        // From 0.5: 0.6 and 0.7 queued, 0.9 turned away. 0.6 lands while
        // 0.7 waits, then 0.7 fails: the readout ends at 0.6.
        let rolled_back = level_after_write(Some(0.9), 0.9, Some(0.5), end(true, false, false));
        let landed = level_after_write(rolled_back, 0.6, Some(0.6), end(false, false, true));
        assert_eq!(level_after_write(landed, 0.7, Some(0.6), end(false, true, false)), Some(0.6));
        // An older write landing while a newer one still waits keeps the newer target.
        assert_eq!(level_after_write(Some(0.8), 0.6, Some(0.6), end(false, false, true)), Some(0.8));
    }

    use super::*;

    #[test]
    fn it_is_on_until_switched_off_or_removed() {
        let mut plugins = PluginsConfig::default();
        assert!(on(&plugins));
        plugins.disabled.push(ID.into());
        assert!(!on(&plugins));
        plugins.disabled.clear();
        plugins.removed.push(ID.into());
        assert!(!on(&plugins));
    }

    /// Off, nothing new changes a display, but a change being tested can be
    /// kept or undone and a saved arrangement dropped.
    #[test]
    fn only_recovery_commands_work_while_off() {
        let mut r = PluginRegistry::default();
        crate::plugins::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let paths = |off: bool| {
            let mut list: Vec<&str> = r.commands.all().iter().filter(|c| c.path.split(' ').next() == Some("display") && c.works_when_off == off).map(|c| c.path).collect();
            list.sort_unstable();
            list
        };
        assert!(r.commands.all().iter().filter(|c| c.path.starts_with("display ")).all(|c| c.owner == ID));
        assert_eq!(paths(true), ["display confirm", "display dismiss", "display list", "display revert", "display unpersist"]);
        assert_eq!(
            paths(false),
            ["display brightness", "display brightness status", "display persist", "display profile apply", "display profile delete", "display profile list", "display profile save", "display set", "display test"]
        );
    }

    #[test]
    fn switching_it_off_stops_automatic_profiles_and_keeps_the_arrangement() {
        let mut cfg = ShellConfig::default();
        cfg.displays.auto_profiles = true;
        assert!(!wants_hotplug(&cfg, None), "no profile, nothing to watch for");
        let desk = OutputConfig { name: "DP-1".into(), scale: Some(1.5), ..Default::default() };
        cfg.displays.profiles.push(DisplayProfile::new("Desk".into(), vec![desk.clone()]));
        cfg.compositor.outputs.push(desk);
        assert!(wants_hotplug(&cfg, None));
        let (displays, outputs) = (cfg.displays.clone(), cfg.compositor.outputs.clone());
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Displays", false, None).unwrap();
        assert!(!auto_profiles(&cfg) && !wants_hotplug(&cfg, None));
        assert!(cfg.displays == displays && cfg.compositor.outputs == outputs, "profiles and the arrangement stay saved");
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Displays", true, None).unwrap();
        assert!(wants_hotplug(&cfg, None), "on again, profiles apply again");
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Displays").unwrap();
        assert!(!wants_hotplug(&cfg, None));
        assert!(cfg.displays == displays && cfg.compositor.outputs == outputs);
    }

    /// (That a profile waits for a change being tested is `outputs`' own.)
    #[test]
    fn profiles_apply_by_themselves_only_while_wanted() {
        let mut cfg = ShellConfig::default();
        let output = OutputConfig { name: "DP-1".into(), ..Default::default() };
        cfg.displays.profiles.push(DisplayProfile::new("desk".into(), vec![output]));
        cfg.displays.auto_profiles = true;
        let connected = cfg.displays.profiles[0].outputs.iter().map(|o| o.name.clone()).collect();
        let name = |cfg: &ShellConfig| profile_to_apply(cfg, None, &connected).map(|p| p.name);
        assert_eq!(name(&cfg).as_deref(), Some("desk"));
        cfg.displays.auto_profiles = false;
        assert_eq!(name(&cfg), None);
        cfg.displays.auto_profiles = true;
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Displays", false, None).unwrap();
        assert_eq!(name(&cfg), None, "switched off");
    }

    #[test]
    fn the_saved_arrangement_returns_where_the_compositor_keeps_none() {
        let mut cfg = ShellConfig::default();
        let output = |name: &str| OutputConfig { name: name.into(), ..Default::default() };
        let connected: std::collections::BTreeSet<String> = ["DP-1".to_string()].into();
        let applies = |cfg: &ShellConfig, target| profile_to_apply(cfg, Some(target), &connected).map(|p| (p.is_saved_arrangement(), p.outputs));
        assert!(!wants_hotplug(&cfg, Some(Target::Labwc)), "nothing saved, nothing to watch");
        cfg.compositor.outputs = vec![output("DP-1"), output("DP-2")];
        assert!(wants_hotplug(&cfg, Some(Target::Labwc)));
        assert_eq!(applies(&cfg, Target::Labwc), Some((true, cfg.compositor.outputs.clone())));
        for kept in [Target::Niri, Target::Cosmic] {
            assert!(!wants_hotplug(&cfg, Some(kept)) && applies(&cfg, kept).is_none(), "{kept:?} does it itself");
        }
        cfg.displays.profiles.push(DisplayProfile::new("desk".into(), vec![output("DP-1")]));
        assert_eq!(applies(&cfg, Target::Labwc), Some((false, vec![output("DP-1")])), "a profile for these monitors comes first");
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Displays", false, None).unwrap();
        assert!(!wants_hotplug(&cfg, Some(Target::Labwc)) && applies(&cfg, Target::Labwc).is_none(), "switched off");
    }

    /// Letting go really ends the watcher: its connection to the display
    /// server closes. Starting again opens another, only while on.
    #[test]
    fn stopping_ends_the_hotplug_watcher_and_resuming_starts_another() {
        use std::io::Read as _;
        use std::os::unix::net::UnixStream;
        /// Longer than ending takes, shorter than the watcher's own limit
        /// for a display server that never answers.
        const ENDS_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);
        /// Starts the watcher on a display server that never answers.
        fn start(cx: &mut App) -> Option<UnixStream> {
            let (server, client) = UnixStream::pair().unwrap();
            let mut used = false;
            ensure_hotplug_with(
                |on_heads| {
                    used = true;
                    outputs::watch_on(Some(client), on_heads)
                },
                cx,
            );
            used.then_some(server)
        }
        fn running(cx: &App) -> bool {
            cx.try_global::<Hotplug>().is_some_and(|h| h.0.as_ref().is_some_and(outputs::Watch::is_alive))
        }
        fn closed(mut server: UnixStream) -> bool {
            server.set_read_timeout(Some(ENDS_WITHIN)).unwrap();
            server.read_to_end(&mut Vec::new()).is_ok()
        }
        crate::test_app::run(&[|cx| {
            assert!(start(cx).is_none() && !running(cx), "no profile: nothing to watch for");
            config(cx).update(cx, |store, _| {
                store.update(|c| {
                    c.displays.auto_profiles = true;
                    c.displays.profiles.push(DisplayProfile::new("desk".into(), vec![OutputConfig { name: "DP-1".into(), ..Default::default() }]));
                })
            });
            let first = start(cx).expect("a watcher");
            assert!(running(cx));
            assert!(start(cx).is_none(), "one at a time");
            stop(cx);
            assert!(!running(cx) && closed(first), "its thread and connection end");
            let second = start(cx).expect("another watcher");
            assert!(running(cx));
            crate::test_app::switch(ID, false, cx);
            assert!(start(cx).is_none() && !running(cx) && closed(second), "off: starting again lets go instead");
        }]);
    }

    #[test]
    fn parses_property_values() {
        let mut o = OutputConfig::default();
        set_property(&mut o, "mode", "2560x1440@143.912").unwrap();
        assert_eq!((o.width, o.height, o.refresh_mhz), (Some(2560), Some(1440), Some(143_912)));
        set_property(&mut o, "mode", "1920x1080").unwrap();
        assert_eq!(o.refresh_mhz, None);
        set_property(&mut o, "position", "1920,-200").unwrap();
        assert_eq!((o.x, o.y), (Some(1920), Some(-200)));
        set_property(&mut o, "transform", "flipped-90").unwrap();
        assert_eq!(o.transform, Some(Transform::Flipped90));
        set_property(&mut o, "vrr", "fullscreen").unwrap();
        assert_eq!(o.vrr, Some(VrrMode::Fullscreen));
        set_property(&mut o, "enabled", "off").unwrap();
        assert!(!o.enabled);
        for (p, v) in [("scale", "-1"), ("scale", "inf"),
            ("scale", "NaN"),
            ("mode", "0x1080"),
            ("mode", "1920x1080@NaN"),
            ("mode", "big"), ("position", "1"), ("vrr", "maybe"), ("nope", "1")] {
            assert!(set_property(&mut o, p, v).is_err(), "{p}={v}");
        }
        assert!(PROPERTIES.iter().all(|p| *p != "nope"));
    }
}
