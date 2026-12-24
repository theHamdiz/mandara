//! Event hooks in the shell: keeps [`mandara_services::hooks`] configured,
//! turns shell changes (wallpaper, palette, appearance, Wi-Fi, Bluetooth,
//! startup, app theme files) into hook events, and offers the `hooks …`
//! commands. Lock / power / idle events are emitted where they happen
//! (`lock`, [`super::battery`], [`super::idle`]).
//!
//! Event hooks are the Automations plugin, on by default. It owns the event
//! hooks in Studio → Power & Idle and the `hooks …` commands. Switched off
//! or removed, no rule and no template command runs, sleep is no longer
//! held for "before sleep" rules, the shell stops watching the palette, the
//! Wi-Fi and Bluetooth switches for events, and the list of recent runs is
//! dropped; a program already running ends within its time limit, and the
//! remaining steps of a `skill:` hook don't start. The rules stay saved and run again once it is back on (`started` only runs when
//! the shell starts). The commands of idle behaviours and of the session
//! menu, and the launcher's skills, aren't hooks: they keep working.
//!
//! Also mirrors `general.offline` into [`mandara_services::offline`],
//! which has nothing to do with the plugin and never waits for it.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{App, Global, Subscription};
use mandara_config::power::HookEvent;
use mandara_config::{PluginsConfig, ShellConfig};
use mandara_i18n::tk;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginInstance, PluginManifest, PluginRegistry};
use mandara_services::hooks;
use serde_json::json;

use crate::state::config;

/// The Automations plugin's id; it owns the hook commands.
pub const ID: &str = "automations";

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// The palette, Wi-Fi and Bluetooth watchers, held only while hooks can run.
#[derive(Default)]
struct Watching(Option<[Subscription; 2]>);
impl Global for Watching {}

/// What the last observed config said, to detect edges.
#[derive(Clone, PartialEq)]
struct Seen {
    /// The Automations plugin is on.
    on: bool,
    hooks: mandara_config::power::HooksConfig,
    skills: Vec<mandara_config::Skill>,
    offline: bool,
    wallpaper: Option<PathBuf>,
    mode: mandara_config::ThemeMode,
}

impl Seen {
    fn of(cfg: &ShellConfig) -> Self {
        Self { on: on(&cfg.plugins), hooks: cfg.hooks.clone(), skills: cfg.launcher.skills.clone(), offline: cfg.general.offline, wallpaper: cfg.wallpaper.path.clone(), mode: cfg.theme.mode }
    }
}

fn path_text(p: &Option<PathBuf>) -> String {
    p.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Installs the hooks and starts the change watchers.
pub fn init(cx: &mut App) {
    let store = config(cx);
    let first = Seen::of(store.read(cx).get());
    follow(cx);
    mandara_services::offline::set(first.offline);
    hooks::emit(HookEvent::Started, &[("version", env!("CARGO_PKG_VERSION").to_string())]);

    let mut seen = first;
    cx.observe(&store, move |store, cx| {
        let next = Seen::of(store.read(cx).get());
        if next == seen {
            return;
        }
        if next.on != seen.on || next.hooks != seen.hooks || next.skills != seen.skills {
            follow(cx);
        }
        if next.offline != seen.offline {
            mandara_services::offline::set(next.offline);
        }
        if next.wallpaper != seen.wallpaper && next.wallpaper.is_some() {
            hooks::emit(HookEvent::WallpaperChanged, &[("wallpaper", path_text(&next.wallpaper)), ("previous_wallpaper", path_text(&seen.wallpaper))]);
        }
        if next.mode != seen.mode {
            let mode = if next.mode.is_dark() { "dark" } else { "light" };
            hooks::emit(HookEvent::ThemeModeChanged, &[("theme_mode", mode.to_string())]);
        }
        seen = next;
    })
    .detach();
}

/// Hands the services the rules and watches for the events they need, or
/// lets go of both while the plugin is off.
fn follow(cx: &mut App) {
    let store = config(cx);
    let (on, listening) = {
        let c = store.read(cx).get();
        let on = on(&c.plugins);
        hooks::configure(on.then_some(&c.hooks), &c.launcher.skills);
        (on, on && c.hooks.enabled)
    };
    tracing::debug!("automations: on {on}, listening {listening}");
    if listening != cx.default_global::<Watching>().0.is_some() {
        let watching = listening.then(|| [watch_palette(cx), watch_radios(cx)]);
        cx.default_global::<Watching>().0 = watching;
    }
}

/// Lets go of the rules, the recent runs and the watchers.
pub(crate) fn stop(cx: &mut App) {
    hooks::configure(None, &config(cx).read(cx).get().launcher.skills);
    cx.default_global::<Watching>().0 = None;
}

/// Starts again after [`stop`] when the plugin is on (a restart from
/// Studio).
pub(crate) fn resume(cx: &mut App) {
    follow(cx);
}

/// The palette (any source: preset, wallpaper colors, adjustments), from
/// what it is now.
fn watch_palette(cx: &mut App) -> Subscription {
    let theme = mandara_core::theme_entity(cx);
    let key = |cx: &App| {
        let p = mandara_core::theme_entity(cx).read(cx).target().clone();
        (p.name.clone(), p.primary.to_hex(), p.surface_base.to_hex(), p.is_dark)
    };
    let mut last = key(cx);
    cx.observe(&theme, move |_, cx| {
        let next = key(cx);
        if next != last {
            let (name, primary, surface, dark) = next.clone();
            hooks::emit(
                HookEvent::ColorsChanged,
                &[("theme", name.to_string()), ("primary", primary), ("surface", surface), ("theme_mode", if dark { "dark" } else { "light" }.to_string())],
            );
            last = next;
        }
    })
}

/// The Wi-Fi and Bluetooth switches: available and on, each.
#[derive(Clone, Copy, Default, PartialEq)]
struct Radios {
    wifi: (bool, bool),
    bluetooth: (bool, bool),
}

impl Radios {
    fn now(h: &crate::hub::Hub) -> Self {
        Self { wifi: (h.network.available, h.network.wifi_enabled), bluetooth: (h.bluetooth.available, h.bluetooth.powered) }
    }

    /// The switches flipped since `self` (a radio appearing isn't a flip).
    fn flipped(self, next: Self) -> impl Iterator<Item = HookEvent> {
        let flip = |was: (bool, bool), is: (bool, bool), on, off| (was.0 && is.0 && was.1 != is.1).then_some(if is.1 { on } else { off });
        [flip(self.wifi, next.wifi, HookEvent::WifiOn, HookEvent::WifiOff), flip(self.bluetooth, next.bluetooth, HookEvent::BluetoothOn, HookEvent::BluetoothOff)].into_iter().flatten()
    }
}

fn watch_radios(cx: &mut App) -> Subscription {
    let hub = crate::hub::hub(cx);
    let mut radios = Radios::now(hub.read(cx));
    cx.observe(&hub, move |hub, cx| {
        let next = Radios::now(hub.read(cx));
        for event in radios.flipped(next) {
            hooks::emit(event, &[]);
        }
        radios = next;
    })
}

/// Template keys `[hooks.template_post]` may use, matched against the
/// written file paths.
pub const TEMPLATE_KEYS: &[&str] = &["ghostty", "gtk", "qt", "kvantum", "zed", "fuzzel", "btop", "kitty", "foot", "alacritty", "wezterm", "helix", "nvim", "firefox", "vesktop", "kde"];

/// Template keys among `files` (by path).
fn rendered_keys(files: &[PathBuf]) -> Vec<&'static str> {
    TEMPLATE_KEYS.iter().copied().filter(|key| files.iter().any(|f| f.to_string_lossy().to_lowercase().contains(key))).collect()
}

/// Theme files for other apps were written: `templates-rendered` hooks and
/// each written template's `[hooks.template_post]` command.
pub fn templates_rendered(files: &[PathBuf], cx: &App) {
    let cfg = config(cx).read(cx).snapshot();
    if files.is_empty() || !on(&cfg.plugins) {
        return;
    }
    let list = files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join(":");
    let keys = rendered_keys(files);
    hooks::emit(HookEvent::TemplatesRendered, &[("files", list), ("templates", keys.join(","))]);
    if !cfg.hooks.enabled {
        return;
    }
    let timeout = Duration::from_secs(u64::from(cfg.hooks.timeout_s.max(1)));
    for (key, command) in &cfg.hooks.template_post {
        let matched = keys.iter().any(|k| key.to_lowercase().starts_with(k) || k.starts_with(key.to_lowercase().as_str()));
        if matched && !command.trim().is_empty() {
            let dir = mandara_config::paths::themes_cache_dir().to_string_lossy().into_owned();
            hooks::run_template_command("template-post", command, &[("template", key.clone()), ("theme_dir", dir)], timeout);
        }
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Automations"), tk("Run your own commands when things happen: lock, sleep, wallpaper, Wi-Fi, battery and more"), None), |_, _, _| PluginInstance::empty());
    r.command(
        ID,
        CommandSpec::new("hooks list", tk("Event hooks: every event with its rules (JSON)"), |_, cx| {
            let cfg = config(cx).read(cx).snapshot();
            let events: Vec<_> = HookEvent::ALL
                .iter()
                .map(|e| {
                    let rules: Vec<_> = cfg.hooks.rules.iter().filter(|r| r.event == *e).map(|r| json!({ "command": r.command, "enabled": r.enabled, "timeout_s": cfg.hooks.timeout_of(r) })).collect();
                    json!({ "event": e.id(), "waits": e.blocks(), "rules": rules })
                })
                .collect();
            Ok(json!({ "enabled": cfg.hooks.enabled, "timeout_s": cfg.hooks.timeout_s, "events": events, "template_post": cfg.hooks.template_post, "log": hooks::log_path() }))
        })
        .example("hooks list"),
    );
    r.command(
        ID,
        CommandSpec::new("hooks status", tk("Recent hook runs with exit codes and durations (JSON)"), |_, _| Ok(json!(hooks::history()))).example("hooks status"),
    );
    let ids: &'static [&'static str] = Box::leak(HookEvent::ALL.iter().map(|e| e.id()).collect::<Vec<_>>().into_boxed_slice());
    r.command(
        ID,
        CommandSpec::new_output("hooks test", tk("Run an event's hooks now with MANDARA_TEST=1 and report the results"), |a, _| {
            let event = HookEvent::from_id(a.str(0)?).ok_or_else(|| mandara_i18n::t("Unknown event").to_string())?;
            let rule = a.get(1).map(|_| a.int(1)).transpose()?;
            Ok(super::pending(move || {
                let vars = [("test", "1".to_string())];
                let runs = match rule {
                    Some(i) => vec![hooks::test_rule(event, usize::try_from(i).map_err(|_| mandara_i18n::t("No such hook").to_string())?, &vars)?],
                    None => hooks::emit_and_wait(event, &vars),
                };
                Ok(json!({ "event": event.id(), "runs": runs }))
            }))
        })
        .arg(ArgSpec::required("event", ArgKind::Enum, tk("event name, e.g. locked or wallpaper-changed")).choices(ids))
        .arg(ArgSpec::optional("rule", ArgKind::Integer, tk("only this rule (its position in [[hooks.rules]], from 0), even when off")))
        .example("hooks test wallpaper-changed")
        .example("hooks test locked 2"),
    );
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn it_owns_the_hook_commands_and_no_idle_or_session_one() {
        let mut r = PluginRegistry::default();
        crate::plugins::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let mut owned: Vec<&str> = r.commands.all().iter().filter(|c| c.owner == ID).map(|c| c.path).collect();
        owned.sort_unstable();
        assert_eq!(owned, ["hooks list", "hooks status", "hooks test"]);
        assert!(r.commands.all().iter().filter(|c| c.owner == ID).all(|c| !c.works_when_off));
    }

    #[test]
    fn switching_it_off_keeps_the_rules_and_offline_mode() {
        let mut cfg = ShellConfig::default();
        cfg.hooks.rules.push(mandara_config::power::HookRule { event: HookEvent::Locked, command: "true".into(), ..Default::default() });
        cfg.general.offline = true;
        let before = Seen::of(&cfg);
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Automations", false, None).unwrap();
        let off = Seen::of(&cfg);
        assert!(!off.on && off != before, "the shell acts on the switch");
        assert!(off.hooks == before.hooks && off.offline, "rules and Offline mode stay as they were");
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Automations").unwrap();
        let removed = Seen::of(&cfg);
        assert!(!removed.on && removed.hooks == before.hooks && removed.offline);
    }

    /// Letting go drops the rules and both watchers; starting again brings
    /// them back, but only while the plugin is on.
    #[test]
    fn stopping_drops_the_rules_and_watchers_and_resuming_brings_them_back() {
        fn held(cx: &App) -> (bool, bool) {
            (cx.global::<Watching>().0.is_some(), hooks::has_rules(HookEvent::Unlocked))
        }
        crate::test_app::run(&[
            |cx| {
                config(cx).update(cx, |store, _| {
                    store.update(|c| c.hooks.rules.push(mandara_config::power::HookRule { event: HookEvent::Unlocked, command: "true".into(), ..Default::default() }));
                });
                follow(cx);
                assert_eq!(held(cx), (true, true));
                stop(cx);
                assert_eq!(held(cx), (false, false));
                resume(cx);
                assert_eq!(held(cx), (true, true));
                crate::test_app::switch(ID, false, cx);
                resume(cx);
                assert_eq!(held(cx), (false, false), "off: resuming lets go instead");
                assert!(config(cx).read(cx).get().hooks.rules.len() == 1, "the rule stays saved");
            },
        ]);
    }

    #[test]
    fn radio_switches_report_flips_but_not_a_radio_appearing() {
        let radios = |wifi, bluetooth| Radios { wifi, bluetooth };
        let flips = |a: Radios, b: Radios| a.flipped(b).collect::<Vec<_>>();
        let on = radios((true, true), (true, true));
        assert!(flips(Radios::default(), on).is_empty(), "the first reading");
        assert!(flips(on, on).is_empty());
        assert_eq!(flips(on, radios((true, false), (true, true))), [HookEvent::WifiOff]);
        assert_eq!(flips(radios((true, false), (true, false)), on), [HookEvent::WifiOn, HookEvent::BluetoothOn]);
        assert!(flips(on, radios((false, false), (true, true))).is_empty(), "an adapter unplugged");
    }

    #[test]
    fn template_keys_match_written_paths() {
        let files = [PathBuf::from("/home/u/.cache/mandara/themes/ghostty/mandara"), PathBuf::from("/home/u/.config/gtk-4.0/gtk.css")];
        assert_eq!(rendered_keys(&files), ["ghostty", "gtk"]);
        assert!(rendered_keys(&[]).is_empty());
    }
}
