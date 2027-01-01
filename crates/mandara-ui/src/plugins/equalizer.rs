//! Equalizer plugin (`equalizer`, opt-in, #376): a ten-band equalizer with
//! presets for everything you hear, run by PipeWire itself, with nothing
//! else to install.
//!
//! * **Off costs nothing.** While the plugin is off there is no entity, no
//!   thread, no process and no subscription: [`sync`] runs from the plugin
//!   lifecycle's existing config hook and returns at once.
//! * **On**, the [`Eq`] entity owns the equalizer's thread
//!   ([`mandara_services::equalizer::Equalizer`]) while the equalizer is
//!   switched on, and its status for the panel and commands.
//! * **Bar**: the equalizer icon; click for the panel, right click turns
//!   the equalizer on or off.
//! * **Panel** ([`panel`]): on / off, presets, an own preset for the output
//!   you hear, the response curve, ten bands and the preamp.
//! * **Commands**: `equalizer on|off|toggle|status`, `equalizer preset
//!   <name>`, `presets`, `band`, `preamp`, `device`, `save`, `rename`,
//!   `delete`, `import` and `export`.
//! * Studio → Audio & media → Equalizer has the same and manages presets.
//!
//! Settings: `[plugins.settings.equalizer]`
//! ([`mandara_config::equalizer::EqualizerSettings`]).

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

mod panel;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Subscription, Task, div, px, size};
use mandara_config::equalizer::{self as eq, BAND_COUNT, BANDS_HZ, EqualizerSettings, GAIN_RANGE_DB, PREAMP_RANGE_DB};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::equalizer::{Equalizer, Problem, Status};
use serde_json::{Value, json};

use super::domain_view_observing;
use super::panel_fx::readable;
use super::settings_cache::{ConfigSettings, SettingsCache};
use crate::hub::Domains;
use crate::icons::icon;
use crate::state::{config, update_config};

pub const ID: &str = eq::EQUALIZER_ID;
/// The bar icon.
const BAR_ICON_PX: f32 = 15.0;
/// How long the shell waits at exit for the default output to be given back.
const QUIT_WAIT: Duration = Duration::from_millis(2500);

/// The plugin's live state (shell process): exists only while the plugin
/// is on.
pub struct Eq {
    /// The equalizer's thread, while the equalizer is switched on.
    worker: Option<Equalizer>,
    pub status: Status,
    /// The settings last handed to the thread.
    sent: Option<EqualizerSettings>,
    _updates: Option<Task<()>>,
    _quit: Option<Subscription>,
}

#[derive(Clone)]
struct GlobalEq(Entity<Eq>);
impl Global for GlobalEq {}

/// The entity, created on first use (only while the plugin is on).
fn entity(cx: &mut App) -> Entity<Eq> {
    if let Some(g) = cx.try_global::<GlobalEq>() {
        return g.0.clone();
    }
    let e = cx.new(|_| Eq { worker: None, status: Status::default(), sent: None, _updates: None, _quit: None });
    cx.set_global(GlobalEq(e.clone()));
    e
}

/// The entity if it exists.
pub fn existing(cx: &App) -> Option<Entity<Eq>> {
    cx.try_global::<GlobalEq>().map(|g| g.0.clone())
}

/// Whether the plugin is on.
pub fn enabled(cx: &App) -> bool {
    super::lifecycle::is_on(ID, cx)
}

/// The settings, resolved once per config change (parsing the TOML table
/// is not for every frame or slider move).
struct Resolved(Rc<EqualizerSettings>);

impl ConfigSettings for Resolved {
    type Scope = ();

    fn resolve(config: &mandara_config::ShellConfig, _: mandara_i18n::Lang, (): ()) -> Self {
        Self(Rc::new(EqualizerSettings::from_plugins(&config.plugins)))
    }
}

thread_local! {
    static SETTINGS: RefCell<SettingsCache<Resolved>> = const { RefCell::new(SettingsCache::new()) };
}

fn settings_of(config: &Arc<mandara_config::ShellConfig>) -> Rc<EqualizerSettings> {
    SETTINGS.with(|c| c.borrow_mut().get(config, mandara_i18n::language(), ()).0.clone())
}

/// The settings (shared; parsed only when the config changed).
pub fn settings(cx: &App) -> Rc<EqualizerSettings> {
    settings_of(&config(cx).read(cx).snapshot())
}

/// Edits the settings (one config write).
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut EqualizerSettings)) {
    // From the cache: one parse per config change, not one per edit.
    let mut s = (*settings(cx)).clone();
    f(&mut s);
    update_config(cx, |c| s.sanitized().store(&mut c.plugins));
}

/// The output the equalizer plays to now, if it is running.
pub fn current_device(cx: &App) -> Option<String> {
    existing(cx).and_then(|e| e.read(cx).status.target.clone())
}

/// Follows the plugin switch and the settings. Called by the plugin
/// lifecycle on every config change: off, it only checks the switch.
pub fn sync(cx: &mut App) {
    if !enabled(cx) {
        if let Some(e) = existing(cx) {
            e.update(cx, |e, cx| e.shut(None, cx));
            cx.remove_global::<GlobalEq>();
            SETTINGS.with(|c| c.borrow_mut().clear());
        }
        return;
    }
    let s = settings(cx);
    entity(cx).update(cx, |e, cx| e.apply(s, cx));
}

/// At startup: cleans up after a crash of the shell while the equalizer
/// ran (gives the default output back), unless the equalizer starts now
/// and does it itself. Only a file check when there is nothing to clean.
pub fn startup(cx: &mut App) {
    if !(enabled(cx) && settings(cx).on) {
        mandara_services::equalizer::clean_after_crash();
    }
}

/// Back from sleep: devices may have come and gone; a given-up equalizer
/// gets another try.
pub fn after_resume(cx: &mut App) {
    if let Some(e) = existing(cx)
        && let Some(w) = &e.read(cx).worker
    {
        w.refresh();
    }
}

/// Turns the equalizer on or off. On needs PipeWire's `pipewire` program.
pub fn set_on(on: bool, cx: &mut App) -> Result<(), String> {
    if on && mandara_services::equalizer::find_program().is_none() {
        return Err(missing_message());
    }
    update_settings(cx, |s| s.on = on);
    Ok(())
}

fn missing_message() -> String {
    t("The equalizer needs PipeWire's `pipewire` program, which isn't installed. Install PipeWire (on Arch also pipewire-audio) and try again").to_string()
}

fn notify(cx: &mut App, summary: String, body: String) {
    super::notifications::send(cx, mandara_services::NotificationCommand::Post { app: t("Equalizer").into(), icon: "equalizer".into(), summary, body });
}

impl Eq {
    fn apply(&mut self, s: Rc<EqualizerSettings>, cx: &mut Context<Self>) {
        if !s.on {
            self.shut(None, cx);
            return;
        }
        if let Some(w) = &self.worker {
            if self.sent.as_ref() != Some(&*s) {
                w.set((*s).clone());
                self.sent = Some((*s).clone());
            }
            return;
        }
        let Some(program) = mandara_services::equalizer::find_program() else {
            // Stays off, with a word why (the switch can't be on without it).
            notify(cx, t("Equalizer is off").to_string(), missing_message());
            cx.defer(|cx| update_settings(cx, |s| s.on = false));
            return;
        };
        let (tx, rx) = async_channel::unbounded::<Status>();
        match Equalizer::start(program, (*s).clone(), move |status| {
            let _ = tx.try_send(status);
        }) {
            Ok(w) => {
                self.worker = Some(w);
                self.sent = Some((*s).clone());
                self._updates = Some(cx.spawn(async move |this, cx| {
                    while let Ok(status) = rx.recv().await {
                        if this.update(cx, |e, cx| e.on_status(status, cx)).is_err() {
                            break;
                        }
                    }
                }));
                self._quit = Some(cx.on_app_quit(|e, _| {
                    // The default output goes back before the shell is gone.
                    if let Some(w) = e.worker.take() {
                        w.stop(Some(QUIT_WAIT));
                    }
                    async {}
                }));
            }
            Err(err) => {
                tracing::warn!("equalizer: {err}");
                notify(cx, t("The equalizer couldn't start").to_string(), err.to_string());
                cx.defer(|cx| update_settings(cx, |s| s.on = false));
            }
        }
    }

    /// Stops the equalizer (waiting up to `wait` for it to finish).
    fn shut(&mut self, wait: Option<Duration>, cx: &mut Context<Self>) {
        if let Some(w) = self.worker.take() {
            w.stop(wait);
        }
        self.sent = None;
        self._updates = None;
        self._quit = None;
        if self.status != Status::default() {
            self.status = Status::default();
            cx.notify();
        }
    }

    fn on_status(&mut self, status: Status, cx: &mut Context<Self>) {
        if self.status == status {
            return;
        }
        if let Some(text) = notice(self.status.problem.as_ref(), status.problem.as_ref()) {
            let body = status.problem.as_ref().and_then(Problem::detail).unwrap_or_default().to_string();
            notify(cx, text, body);
        }
        self.status = status;
        cx.notify();
    }
}

/// The notification for a change of problem: the first death and giving
/// up; not the retries in between, nor waiting for an output or a server.
fn notice(before: Option<&Problem>, after: Option<&Problem>) -> Option<String> {
    match (before, after?) {
        (Some(Problem::Retrying(_)), Problem::Retrying(_)) | (Some(Problem::GaveUp(_)), Problem::GaveUp(_)) => None,
        (_, p @ (Problem::Retrying(_) | Problem::GaveUp(_))) => Some(p.message()),
        _ => None,
    }
}

// ── Commands ─────────────────────────────────────────────────────────────

/// `equalizer on|off|toggle|status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    Toggle,
    Status,
}

pub fn parse_switch(word: &str) -> Result<Switch, String> {
    match word {
        "on" => Ok(Switch::On),
        "off" => Ok(Switch::Off),
        "toggle" => Ok(Switch::Toggle),
        "status" => Ok(Switch::Status),
        other => Err(tf("Unknown equalizer action {action}; use on, off, toggle or status", &[("action", &other)])),
    }
}

/// `equalizer preamp auto|<dB>`: `None` for automatic.
pub fn parse_preamp(word: &str) -> Result<Option<f32>, String> {
    if word.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    let v: f32 = word.trim_end_matches("dB").trim_end_matches("db").parse().map_err(|_| tf("Expected auto or a number of dB, got {value}", &[("value", &word)]))?;
    let (lo, hi) = PREAMP_RANGE_DB;
    if !v.is_finite() || v < lo || v > hi {
        return Err(tf("The preamp is {low} to {high} dB", &[("low", &lo), ("high", &hi)]));
    }
    Ok(Some(v))
}

/// `equalizer rename <name> --to <new name>`: both names (each may have
/// spaces).
pub fn parse_rename(tail: &str) -> Result<(String, String), String> {
    let (from, to) = tail.split_once("--to").ok_or_else(|| t("Usage: equalizer rename <name> --to <new name>").to_string())?;
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() || to.is_empty() {
        return Err(t("Usage: equalizer rename <name> --to <new name>").to_string());
    }
    Ok((from.to_string(), to.to_string()))
}

/// `equalizer export <name> [--to <file>]`: the name and the file asked
/// for, if any.
pub fn parse_export(tail: &str) -> (String, Option<PathBuf>) {
    match tail.split_once("--to") {
        Some((name, path)) => (name.trim().to_string(), Some(mandara_config::paths::expand_tilde(path.trim())).filter(|p| !p.as_os_str().is_empty())),
        None => (tail.trim().to_string(), None),
    }
}

/// Reads a preset file, refusing anything but a small regular file.
pub fn read_preset_file(path: &std::path::Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| tf("Can't read {file}: {error}", &[("file", &path.display()), ("error", &e)]))?;
    if !meta.is_file() {
        return Err(tf("{file} isn't a file", &[("file", &path.display())]));
    }
    if meta.len() > eq::file::MAX_BYTES as u64 {
        return Err(eq::file::FileError::TooBig.message());
    }
    std::fs::read_to_string(path).map_err(|e| tf("Can't read {file}: {error}", &[("file", &path.display()), ("error", &e)]))
}

/// Where an export goes without `--to`: the Downloads folder (else home).
pub fn export_dir() -> PathBuf {
    dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."))
}

/// Writes preset `name` to `to` (a folder or a file), never overwriting.
pub fn export_preset(s: &EqualizerSettings, name: &str, to: Option<PathBuf>) -> Result<PathBuf, String> {
    let preset = s.find(name).ok_or_else(|| tf("No equalizer preset named \"{name}\"; see `mandara msg equalizer presets`", &[("name", &name)]))?;
    let display = preset.display();
    let text = eq::file::write(&display, &s.curve_of(preset));
    let path = match to {
        Some(p) if p.is_dir() => p.join(eq::file::file_name(&display)),
        Some(p) => p,
        None => export_dir().join(eq::file::file_name(&display)),
    };
    use std::io::Write as _;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| tf("Can't write {file}: {error}", &[("file", &path.display()), ("error", &e)]))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

fn round1(v: f32) -> f64 {
    (f64::from(v) * 10.0).round() / 10.0
}

/// `equalizer status`.
pub fn status_json(s: &EqualizerSettings, status: &Status) -> Value {
    let device = status.target.as_deref();
    let preset = s.preset_for(device);
    let (curve, preamp) = s.effective(device);
    json!({
        "on": s.on,
        "running": status.running,
        "preset": preset.key(),
        "preset_name": preset.display(),
        "own_preset": device.is_some_and(|d| s.devices.contains_key(d)),
        "device": device,
        "device_name": status.target_name,
        "auto_preamp": s.auto_preamp,
        "preamp_db": round1(preamp),
        "gains_db": curve.gains.iter().map(|g| round1(*g)).collect::<Vec<_>>(),
        "bands_hz": BANDS_HZ,
        "problem": status.problem.as_ref().map(Problem::message),
    })
}

/// `equalizer presets`.
pub fn presets_json(s: &EqualizerSettings, device: Option<&str>) -> Value {
    let current = s.preset_for(device).key().to_string();
    Value::Array(
        s.all()
            .map(|p| {
                let c = s.curve_of(p);
                json!({
                    "name": p.key(),
                    "label": p.display(),
                    "builtin": p.is_builtin(),
                    "selected": p.key() == current,
                    "gains_db": c.gains.iter().map(|g| round1(*g)).collect::<Vec<_>>(),
                    "preamp_db": round1(c.preamp),
                })
            })
            .collect(),
    )
}

fn status_now(cx: &App) -> Value {
    let status = existing(cx).map(|e| e.read(cx).status.clone()).unwrap_or_default();
    status_json(&settings(cx), &status)
}

/// Edits the settings with `f`, which may refuse; answers the status.
fn edit(cx: &mut App, f: impl FnOnce(&mut EqualizerSettings, Option<&str>) -> Result<(), String>) -> Result<Value, String> {
    let device = current_device(cx);
    let mut s = (*settings(cx)).clone();
    f(&mut s, device.as_deref())?;
    update_config(cx, |c| s.store(&mut c.plugins));
    Ok(status_now(cx))
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Equalizer"), tk("Ten bands and presets for everything you hear, per output, run by PipeWire itself"), Some(Zone::Right)).opt_in(), |window, cx, panel_cx| {
        let e = entity(cx);
        let bar_e = e.clone();
        let bar = domain_view_observing(
            Domains::NONE,
            None,
            move |cx| Some(cx.observe(&bar_e, |_, _, cx| cx.notify())),
            |palette, _, cx| {
                let s = settings(cx);
                let tint = if s.on { readable(palette.primary, palette) } else { palette.on_surface };
                div().id("equalizer-bar").flex().items_center().child(icon("equalizer", crate::style::bar_icon(BAR_ICON_PX), tint)).into_any_element()
            },
            window,
            cx,
        );
        let size_cell = Rc::new(Cell::new(size(px(panel::PANEL_W), px(panel::min_h()))));
        let panel_e = e.clone();
        let panel = domain_view_observing(Domains::NONE, None, move |cx| Some(cx.observe(&panel_e, |_, _, cx| cx.notify())), panel::view(panel_cx.clone(), size_cell.clone()), window, cx);
        PluginInstance {
            bar: Some(bar),
            panel: Some(PanelSpec { view: panel, size: size_cell }),
            sidebar: None,
            on_click: None,
            on_secondary_click: Some(Rc::new(|_, cx| {
                let on = !settings(cx).on;
                if let Err(e) = set_on(on, cx) {
                    notify(cx, t("Equalizer is off").to_string(), e);
                }
            })),
        }
    });
    r.command(
        ID,
        CommandSpec::new("equalizer", tk("Turn the equalizer on or off, flip it, or show its state (JSON)"), |a, cx| {
            match parse_switch(a.str(0)?)? {
                Switch::On => set_on(true, cx)?,
                Switch::Off => set_on(false, cx)?,
                Switch::Toggle => set_on(!settings(cx).on, cx)?,
                Switch::Status => {}
            }
            Ok(status_now(cx))
        })
        .arg(ArgSpec::required("action", ArgKind::Enum, tk("on / off / toggle / status")).choices(&["on", "off", "toggle", "status"]))
        .example("equalizer on")
        .example("equalizer status"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer preset", tk("Choose a preset (for the output you hear when it has its own)"), |a, cx| {
            let name = a.rest(0);
            edit(cx, |s, device| s.select(&name, device).map(|_| ()))
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("a preset from `equalizer presets`")))
        .example("equalizer preset bass-boost")
        .example("equalizer preset Night"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer presets", tk("Every preset: built-in ones, Custom and yours, with their gains"), |_, cx| {
            let device = current_device(cx);
            Ok(presets_json(&settings(cx), device.as_deref()))
        }),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer band", tk("Set one band's gain in dB (bands 1–10, 31 Hz to 16 kHz)"), |a, cx| {
            let band = a.number(0)? as usize;
            let gain = a.number(1)? as f32;
            edit(cx, |s, device| s.set_band(device, band.saturating_sub(1), gain))
        })
        .arg(ArgSpec::required("band", ArgKind::Integer, "1-10").range(1.0, BAND_COUNT as f64))
        .arg(ArgSpec::required("db", ArgKind::Number, "-12 to 12").range(f64::from(GAIN_RANGE_DB.0), f64::from(GAIN_RANGE_DB.1)))
        .example("equalizer band 1 4.5"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer preamp", tk("Automatic preamp (no clipping), or a fixed preamp in dB for the preset"), |a, cx| {
            let v = parse_preamp(a.str(0)?)?;
            edit(cx, |s, device| {
                match v {
                    None => s.auto_preamp = true,
                    Some(db) => {
                        s.auto_preamp = false;
                        s.edit(device, |c| c.preamp = db);
                    }
                }
                Ok(())
            })
        })
        .arg(ArgSpec::required("value", ArgKind::String, tk("auto, or dB from -24 to 6")))
        .example("equalizer preamp auto")
        .example("equalizer preamp -6"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer device", tk("Give the output you hear its own preset (own), or let it use the main one (shared)"), |a, cx| {
            let own = a.str(0)? == "own";
            edit(cx, |s, device| {
                let device = device.ok_or_else(|| t("The equalizer isn't playing to an output yet; turn it on first").to_string())?;
                let current = s.preset_for(Some(device)).key().to_string();
                s.set_device(device, own.then_some(current.as_str()))
            })
        })
        .arg(ArgSpec::required("mode", ArgKind::Enum, tk("own / shared")).choices(&["own", "shared"])),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer save", tk("Save the curve you hear as a new preset of yours"), |a, cx| {
            let name = a.rest(0);
            edit(cx, |s, device| s.save_heard(&name, device).map(|_| ()))
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("the new preset's name")))
        .example("equalizer save Desk speakers"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer rename", tk("Rename one of your presets"), |a, cx| {
            let (from, to) = parse_rename(&a.rest(0))?;
            edit(cx, |s, _| s.rename(&from, &to).map(|_| ()).map_err(|e| if e == eq::NameError::Empty && !from.trim().is_empty() { tf("No preset of yours named \"{name}\"", &[("name", &from)]) } else { e.message() }))
        })
        .arg(ArgSpec::required("names", ArgKind::String, tk("<name> --to <new name>")))
        .example("equalizer rename Desk speakers --to Studio monitors"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer delete", tk("Delete one of your presets"), |a, cx| {
            let name = a.rest(0);
            edit(cx, |s, _| if s.delete(&name) { Ok(()) } else { Err(tf("No preset of yours named \"{name}\"", &[("name", &name)])) })
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("one of your presets"))),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer import", tk("Add a preset from a preset file"), |a, cx| {
            let path = mandara_config::paths::expand_tilde(&a.rest(0));
            let text = read_preset_file(&path)?;
            let mut name = String::new();
            edit(cx, |s, _| s.import(&text).map(|n| name = n))?;
            Ok(json!({ "imported": name }))
        })
        .arg(ArgSpec::required("file", ArgKind::String, tk("a .toml preset file")))
        .example("equalizer import ~/Downloads/warm-speakers.equalizer.toml"),
    );
    r.command(
        ID,
        CommandSpec::new("equalizer export", tk("Write a preset to a preset file (to Downloads unless --to names a folder or file)"), |a, cx| {
            let (name, to) = parse_export(&a.rest(0));
            let path = export_preset(&settings(cx), &name, to)?;
            Ok(json!({ "file": path }))
        })
        .arg(ArgSpec::required("name", ArgKind::String, tk("<name> [--to <folder or file>]")))
        .example("equalizer export Night")
        .example("equalizer export Desk speakers --to ~/presets"),
    );
}

/// The panel's switch handler and the header's.
fn toggle(cx: &mut App) {
    let on = !settings(cx).on;
    if let Err(e) = set_on(on, cx) {
        notify(cx, t("Equalizer is off").to_string(), e);
    }
}

/// The preset chip row's handler.
fn choose(name: &str, cx: &mut App) {
    let device = current_device(cx);
    let name = name.to_string();
    update_settings(cx, |s| {
        let _ = s.select(&name, device.as_deref());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_are_parsed_once_per_config_change() {
        let mut cfg = mandara_config::ShellConfig::default();
        let before = Arc::new(cfg.clone());
        let first = settings_of(&before);
        assert!(Rc::ptr_eq(&first, &settings_of(&before)), "frames and slider moves reuse the parsed settings");
        EqualizerSettings { on: true, ..EqualizerSettings::default() }.store(&mut cfg.plugins);
        let after = settings_of(&Arc::new(cfg));
        assert!(!Rc::ptr_eq(&first, &after) && after.on, "a config change is read again");
        SETTINGS.with(|c| c.borrow_mut().clear());
        assert!(!Rc::ptr_eq(&first, &settings_of(&before)), "off clears the cache");
    }

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        register(&mut r);
        r
    }

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn commands_resolve_and_validate() {
        let r = registry();
        let path = |line: &str| r.commands.resolve(&words(line)).map(|res| res.spec.path);
        for (line, want) in [
            ("equalizer on", "equalizer"),
            ("equalizer off", "equalizer"),
            ("equalizer toggle", "equalizer"),
            ("equalizer status", "equalizer"),
            ("equalizer preset bass-boost", "equalizer preset"),
            ("equalizer preset Desk speakers", "equalizer preset"),
            ("equalizer presets", "equalizer presets"),
            ("equalizer band 3 -2.5", "equalizer band"),
            ("equalizer preamp auto", "equalizer preamp"),
            ("equalizer device own", "equalizer device"),
            ("equalizer save My preset", "equalizer save"),
            ("equalizer rename A --to B", "equalizer rename"),
            ("equalizer delete A", "equalizer delete"),
            ("equalizer import ~/a.toml", "equalizer import"),
            ("equalizer export Night --to ~/x", "equalizer export"),
        ] {
            assert_eq!(path(line), Ok(want), "{line}");
        }
        for bad in ["equalizer", "equalizer loud", "equalizer band 0 1", "equalizer band 11 1", "equalizer band 1 13", "equalizer device mine", "equalizer preset"] {
            assert!(path(bad).is_err(), "{bad} must be refused");
        }
        assert_eq!(r.commands.resolve(&words("equalizer preset Desk speakers")).unwrap().args.rest(0), "Desk speakers");
    }

    #[test]
    fn arguments_parse() {
        assert_eq!(parse_switch("toggle"), Ok(Switch::Toggle));
        assert!(parse_switch("maybe").is_err());
        assert_eq!(parse_preamp("auto"), Ok(None));
        assert_eq!(parse_preamp("AUTO"), Ok(None));
        assert_eq!(parse_preamp("-6"), Ok(Some(-6.0)));
        assert_eq!(parse_preamp("-4.5dB"), Ok(Some(-4.5)));
        assert!(parse_preamp("-30").is_err() && parse_preamp("7").is_err() && parse_preamp("loud").is_err() && parse_preamp("NaN").is_err());
        assert_eq!(parse_rename("Desk speakers --to Studio monitors"), Ok(("Desk speakers".into(), "Studio monitors".into())));
        assert!(parse_rename("Desk speakers").is_err() && parse_rename("--to X").is_err() && parse_rename("X --to ").is_err());
        assert_eq!(parse_export("Night"), ("Night".into(), None));
        let (name, to) = parse_export("Desk speakers --to /tmp/presets");
        assert_eq!((name.as_str(), to), ("Desk speakers", Some(PathBuf::from("/tmp/presets"))));
    }

    #[test]
    fn notices_come_once_per_trouble() {
        let retry = Problem::Retrying("exit 1".into());
        let gave_up = Problem::GaveUp("exit 1".into());
        assert!(notice(None, Some(&retry)).is_some(), "the first death");
        assert!(notice(Some(&retry), Some(&retry)).is_none(), "not each retry");
        assert!(notice(Some(&retry), Some(&gave_up)).is_some(), "giving up");
        assert!(notice(Some(&gave_up), Some(&gave_up)).is_none());
        assert!(notice(None, Some(&Problem::NoOutput)).is_none() && notice(None, None).is_none());
    }

    #[test]
    fn status_and_presets_report_the_device_choice() {
        let mut s = EqualizerSettings { on: true, ..Default::default() };
        s.set_device("hdmi", Some("night")).unwrap();
        let status = Status { running: true, target: Some("hdmi".into()), target_name: Some("TV".into()), problem: None };
        let v = status_json(&s, &status);
        assert_eq!((v["preset"].as_str(), v["own_preset"].as_bool(), v["device_name"].as_str()), (Some("night"), Some(true), Some("TV")));
        assert_eq!(v["gains_db"].as_array().map(Vec::len), Some(BAND_COUNT));
        assert!((v["preamp_db"].as_f64().unwrap() + 1.7).abs() < 0.01, "{}", v["preamp_db"]);
        let list = presets_json(&s, Some("hdmi"));
        let selected: Vec<&str> = list.as_array().unwrap().iter().filter(|p| p["selected"] == true).filter_map(|p| p["name"].as_str()).collect();
        assert_eq!(selected, ["night"]);
        assert_eq!(presets_json(&s, None).as_array().unwrap().iter().find(|p| p["selected"] == true).unwrap()["name"], "flat");
    }

    #[test]
    fn exports_never_overwrite_and_imports_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let s = EqualizerSettings::default();
        let path = export_preset(&s, "bass-boost", Some(dir.path().to_path_buf())).unwrap();
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("bass-boost.equalizer.toml"));
        assert!(export_preset(&s, "bass-boost", Some(dir.path().to_path_buf())).is_err(), "an existing file is kept");
        assert!(export_preset(&s, "nope", Some(dir.path().to_path_buf())).is_err());
        let mut mine = EqualizerSettings::default();
        assert_eq!(mine.import(&read_preset_file(&path).unwrap()), Ok("Bass boost (imported)".into()));
        let big = dir.path().join("big.toml");
        std::fs::write(&big, vec![b'#'; eq::file::MAX_BYTES + 1]).unwrap();
        assert!(read_preset_file(&big).is_err());
        assert!(read_preset_file(dir.path()).is_err(), "a folder");
    }
}
