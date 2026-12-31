//! Plugin lifecycle in the running shell: switching plugins on and off,
//! removing and restoring built-ins (rules in
//! [`mandara_plugins::lifecycle`]), refusing commands of off plugins, and
//! stopping the background work an off plugin owns.
//!
//! What stops where:
//! * bar items, panels and sidebar cards: the shell instantiates only
//!   enabled plugins, so their views, timers and the shared pollers they
//!   hold (containers, updates, services, drives, power, net speed…) end
//!   with the last instance;
//! * clipboard history and the CPU / memory sampler: [`crate::hub`];
//! * weather requests: `hub::ensure_weather`;
//! * privacy monitor (Privacy center and the indicators): `alerts::configure_privacy`;
//! * tray host, soundscapes playback, the equalizer and the Pomodoro timer: [`sync`] here;
//! * on-screen pills and their triggers: [`crate::osd`];
//! * event hooks: [`crate::powerctl::hooks`];
//! * automatic display profiles: [`super::displays`];
//! * the Alt-Tab switcher's overlay and previews: [`super::window_switcher::stop`];
//! * screen-time tracking and the dock check the registry themselves.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::App;
use mandara_i18n::{t, tf};
use mandara_plugins::{CommandGate, PluginOrigin, PluginRegistry};

use crate::state::{config, update_config};

mod switches;
use switches::Switches;

/// What to do with a plugin.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Enable,
    Disable,
    /// Built-ins only: off and out of every layout, until restored.
    Remove,
    Restore,
}

/// Whether plugin `id` is on under the live config.
pub fn is_on(id: &str, cx: &App) -> bool {
    let Some(registry) = cx.try_global::<PluginRegistry>() else { return true };
    registry.is_enabled(id, &config(cx).read(cx).get().plugins)
}

/// Why commands of plugin `owner` can't run now (it is off or removed), or
/// `None` when they can (on, or not a plugin: `core`, `lock`, …).
pub fn off_reason(owner: &str, cx: &App) -> Option<String> {
    let registry = cx.try_global::<PluginRegistry>()?;
    let manifest = &registry.get(owner)?.manifest;
    let plugins = &config(cx).read(cx).get().plugins;
    if registry.is_enabled(owner, plugins) {
        return None;
    }
    let name = manifest.display_name();
    Some(if plugins.is_removed(owner) {
        tf("{plugin} was removed. Restore it in Studio → Plugins or with `mandara msg plugins restore {id}`", &[("plugin", &name), ("id", &owner)])
    } else {
        tf("{plugin} is off. Turn it on in Studio → Plugins or with `mandara msg plugins enable {id}`", &[("plugin", &name), ("id", &owner)])
    })
}

/// Applies `action` to plugin `id` and writes the config (the shell
/// follows live). Unknown ids may still be switched on or off (a
/// third-party plugin that isn't loaded yet); removing and restoring are
/// for built-in plugins.
pub fn apply(id: &str, action: Action, cx: &mut App) -> Result<(), String> {
    let manifest = cx.try_global::<PluginRegistry>().and_then(|r| r.get(id)).map(|f| f.manifest.clone());
    let (name, zone, builtin) = match &manifest {
        Some(m) => (m.display_name(), m.zone, m.origin == PluginOrigin::Builtin),
        None => (id.to_string(), None, false),
    };
    if matches!(action, Action::Remove | Action::Restore) && !builtin {
        return Err(if manifest.is_some() {
            t("Only Mandara's own plugins are removed this way; uninstall third-party plugins from their page in Studio → Plugins").to_string()
        } else {
            tf("No Mandara plugin `{id}`; see `mandara msg plugins list`", &[("id", &id)])
        });
    }
    let mut result = Ok(());
    update_config(cx, |c| {
        result = match action {
            Action::Enable => mandara_plugins::lifecycle::set_enabled(c, id, &name, true, zone),
            Action::Disable => mandara_plugins::lifecycle::set_enabled(c, id, &name, false, zone),
            Action::Remove => mandara_plugins::lifecycle::remove(c, id, &name),
            Action::Restore => {
                mandara_plugins::lifecycle::restore(c, id, zone);
                Ok(())
            }
        };
    });
    result
}

/// Installs the command gate and starts following plugin switches.
pub fn init(cx: &mut App) {
    cx.set_global(CommandGate(Rc::new(off_reason)));
    super::equalizer::startup(cx);
    sync(cx);
    cx.observe(&config(cx), |_, cx| sync(cx)).detach();
    // Radio's player lives outside its views, and a sidebar card is built
    // only when its tab first shows.
    super::radio::resume_at_startup(cx);
}

thread_local! {
    /// The plugin switches [`sync`] last acted on.
    static LAST: RefCell<Switches> = const { RefCell::new(Switches::new()) };
}

/// Stops what an off plugin owns outside its views. Runs on every config
/// change; returns at once unless the plugin switches moved.
fn sync(cx: &mut App) {
    // Follows its settings while on; off, only checks the switch.
    super::equalizer::sync(cx);
    for (id, release) in ALWAYS_CHECKED {
        if !is_on(id, cx) {
            release(cx);
        }
    }
    // Stash follows its settings (shake level) on every config change.
    if is_on(super::stash::ID, cx) {
        super::stash::start(cx);
    }
    let changed = {
        let store = config(cx);
        let current = store.read(cx);
        LAST.with(|last| last.borrow_mut().changed(&current.get().plugins))
    };
    if !changed {
        return;
    }
    for (id, release) in RELEASES {
        if !is_on(id, cx) {
            release(cx);
        }
    }
}

/// What each plugin owns outside its views, let go when it is switched
/// off ([`sync`], in this order) or restarted ([`restart`]).
const RELEASES: &[(&str, fn(&mut App))] = &[
    (super::reddit::ID, |_| super::reddit::stop()),
    (super::prayer::ID, |_| super::prayer::clear_settings()),
    (super::jannah::ID, |_| super::jannah::clear_settings()),
    (super::hadith::ID, |_| super::hadith::clear_settings()),
    (super::quran::ID, |_| super::quran::clear_settings()),
    (super::home_assistant::ID, |_| super::home_assistant::stop()),
    (super::local_ai::ID, |_| super::local_ai::stop()),
    (super::phone_connect::ID, |_| super::phone_connect::stop()),
    (super::feeds::ID, super::feeds::stop),
    (super::stash::ID, super::stash::stop),
    (super::window_switcher::ID, super::window_switcher::stop),
    (super::tray::ID, super::tray::stop),
    (crate::osd::ID, crate::osd::stop),
    (crate::powerctl::hooks::ID, crate::powerctl::hooks::stop),
    (super::displays::ID, super::displays::stop),
    (super::soundscapes::ID, |_| super::soundscapes::stop()),
    (super::radio::ID, super::radio::stop),
    (crate::productivity::POMODORO_ID, pause_pomodoro),
];

/// Releases [`sync`] checks on every config change, ahead of the rest.
/// Their views hold the model they were built with, so only
/// switching the plugin off (which ends those views) lets it go: a
/// [`restart`] leaves them running rather than split them from a new one.
const ALWAYS_CHECKED: &[(&str, fn(&mut App))] = &[
    (super::backups::ID, |_| super::backups::stop()),
    (super::app_permissions::ID, |_| super::app_permissions::stop()),
    // The games save and let their model go.
    (super::sudoku::ID, crate::games::stop_sudoku),
    (super::tiles::ID, crate::games::stop_tiles),
    (super::picture_puzzle::ID, crate::games::stop::<crate::games::jigsaw::model::Jigsaw>),
    (super::number_slide::ID, crate::games::stop::<crate::games::slide::model::Slide>),
    (super::minesweeper::ID, crate::games::stop::<crate::games::mines::model::Mines>),
];

/// The running Pomodoro timer pauses.
fn pause_pomodoro(cx: &mut App) {
    if let Some(p) = cx.try_global::<crate::productivity::GlobalProductivity>().map(|g| g.0.clone()) {
        p.update(cx, |p, cx| {
            if p.pomodoro.running() {
                p.pause();
                cx.notify();
            }
        });
    }
}

/// Plugin `id`'s release on a [`restart`], if it owns anything outside its
/// views that no view holds on to ([`ALWAYS_CHECKED`] plugins don't qualify).
fn releaser(id: &str) -> Option<fn(&mut App)> {
    RELEASES.iter().find(|(owner, _)| *owner == id).map(|(_, release)| *release)
}

/// Restarts plugins `ids`, the shell's half of a Studio switch off and
/// straight back on, without writing a switch: each one that is on now
/// lets go of what it owns outside its views once, as switching it off
/// does, and carries on. One that is off now (switched off meanwhile)
/// stays off. Returns the plugins restarted.
pub fn restart(ids: &[String], cx: &mut App) -> Vec<String> {
    let plan = restarts(ids, |id| is_on(id, cx));
    run_restarts(&plan, cx, releaser, |id, cx| {
        // Back on: what an on plugin starts by itself starts again.
        if let Some((_, resume)) = RESUMES.iter().find(|(owner, _)| *owner == id) {
            resume(cx);
        }
    });
    plan
}

/// What starts again after a [`restart`]'s release.
const RESUMES: &[(&str, fn(&mut App))] = &[
    (super::stash::ID, super::stash::start),
    (crate::osd::ID, crate::osd::resume),
    (crate::powerctl::hooks::ID, crate::powerctl::hooks::resume),
    (super::displays::ID, super::displays::ensure_hotplug),
];

/// Runs a restart `plan`: each plugin's release, then `resume` for it.
fn run_restarts<C>(plan: &[String], cx: &mut C, releaser: impl Fn(&str) -> Option<fn(&mut C)>, resume: impl Fn(&str, &mut C)) {
    for id in plan {
        if let Some(release) = releaser(id) {
            release(cx);
        }
        resume(id, cx);
    }
}

/// The plugins of `ids` a restart acts on: each once, and only while `on`.
fn restarts(ids: &[String], on: impl Fn(&str) -> bool) -> Vec<String> {
    let mut plan: Vec<String> = Vec::new();
    for id in ids {
        if !plan.contains(id) && on(id) {
            plan.push(id.clone());
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use mandara_config::ShellConfig;

    /// A restart acts on each plugin once, and not at all on one that is
    /// off by the time it arrives (switched off in the shell meanwhile).
    #[test]
    fn a_restart_acts_once_and_only_on_a_plugin_still_on() {
        let ids: Vec<String> = ["window-switcher", "stash", "window-switcher"].map(String::from).into();
        assert_eq!(super::restarts(&ids, |_| true), ["window-switcher", "stash"]);
        assert_eq!(super::restarts(&ids, |id| id != "window-switcher"), ["stash"]);
        assert!(super::restarts(&ids, |_| false).is_empty());
    }

    /// Each planned plugin is let go once, then carries on; one with
    /// nothing outside its views just carries on.
    #[test]
    fn a_restart_runs_each_release_once_then_carries_on() {
        let plan: Vec<String> = ["window-switcher", "clock"].map(String::from).into();
        let mut log: Vec<String> = Vec::new();
        let releaser = |id: &str| (id == "window-switcher").then_some((|log: &mut Vec<String>| log.push("released".into())) as fn(&mut Vec<String>));
        super::run_restarts(&plan, &mut log, releaser, |id, log| log.push(format!("on {id}")));
        assert_eq!(log, ["released", "on window-switcher", "on clock"]);
    }

    /// Every plugin `sync` stops when switched off is released by a
    /// restart the same way, the window switcher included.
    #[test]
    fn a_restart_releases_what_switching_off_does() {
        for id in [super::super::window_switcher::ID, super::super::stash::ID, super::super::tray::ID, crate::osd::ID, crate::powerctl::hooks::ID, super::super::displays::ID, crate::productivity::POMODORO_ID] {
            assert!(super::releaser(id).is_some(), "{id}");
        }
        assert!(super::releaser("clock").is_none(), "only views: nothing to let go");
        for (id, _) in super::RESUMES {
            assert!(super::releaser(id).is_some(), "{id} starts again only after letting go");
        }
        let mut seen = std::collections::HashSet::new();
        assert!(super::RELEASES.iter().chain(super::ALWAYS_CHECKED).all(|(id, _)| seen.insert(*id)), "each plugin once");
    }

    /// Backups', App permissions' and the games' views keep the model they
    /// were built with: a restart that let it go would leave them on the old
    /// one while the next lookup made a second (two backup jobs could then
    /// run at once, or two games write the same save). Only switching them off, which ends those views, releases it.
    #[test]
    fn a_restart_leaves_alone_a_model_its_views_hold() {
        let games = [super::super::sudoku::ID, super::super::tiles::ID, super::super::picture_puzzle::ID, super::super::number_slide::ID, super::super::minesweeper::ID];
        for id in [super::super::backups::ID, super::super::app_permissions::ID].into_iter().chain(games) {
            assert!(super::ALWAYS_CHECKED.iter().any(|(owner, _)| *owner == id), "{id} is released when switched off");
            assert!(super::releaser(id).is_none(), "{id} is not released by a restart");
        }
    }
    use mandara_plugins::{PluginOrigin, PluginRegistry};

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        r
    }

    /// The built-ins that ship switched off (README: "ship switched off").
    const OPT_IN: &[&str] = &[
        "2048",
        "app-installer",
        "app-permissions",
        "authenticator",
        "backups",
        "bar-visualizer",
        "boot-look",
        "breaks",
        "ci",
        "color-picker",
        "containers",
        "crashes",
        "cursors",
        "dock",
        "drives",
        "equalizer",
        "feeds",
        "git-repos",
        "hadith",
        "home-assistant",
        "icon-themes",
        "jannah",
        "keybinds",
        "local-ai",
        "minesweeper",
        "mini-stats",
        "net-speed",
        "notes",
        "number-slide",
        "phone-connect",
        "picture-puzzle",
        "pomodoro",
        "ports",
        "prayer-times",
        "presentation",
        "privacy",
        "processes",
        "progress",
        "quran",
        "radio",
        "reddit",
        "screen-time",
        "services",
        "share",
        "sound-themes",
        "soundscapes",
        "stash",
        "sudoku",
        "tailscale",
        "taskbar",
        "todo",
        "translator",
        "updates",
        "uptime",
        "wallhaven",
        "wallpaper-generator",
        "world-clock",
    ];

    /// What a fresh install shows: the bar essentials, quick settings,
    /// media, weather, wallpaper, screenshot and clipboard; and the desktop
    /// widget plugins (they draw nothing until a widget is placed, and the
    /// widgets people already have must keep showing).
    const ON_BY_DEFAULT: &[&str] = &[
        "active-window",
        "app-templates",
        "audio",
        "automations",
        "bluetooth",
        "clipboard",
        "clock",
        "compositor",
        "date-time",
        "default-apps",
        "desktop-calendar",
        "desktop-clocks",
        "desktop-countdown",
        "desktop-decorations",
        "desktop-fun",
        "desktop-identity",
        "desktop-info",
        "desktop-monitor",
        "desktop-now-playing",
        "desktop-productivity",
        "desktop-sky",
        "desktop-visualizers",
        "desktop-weather",
        "desktop-world-clock",
        "displays",
        "gpui-universe",
        "input-devices",
        "keyboard-layout",
        "language",
        "launcher",
        "main-menu",
        "maintenance",
        "media",
        "motion",
        "network",
        "notifications",
        "osd",
        "performance",
        "power",
        "privacy-center",
        "profiles",
        "quick-settings",
        "resources",
        "screenshot",
        "session",
        "shortcuts",
        "tray",
        "typography",
        "users",
        "wallpaper",
        "wallpaper-depth",
        "weather",
        "window-switcher",
        "workspaces",
    ];

    #[test]
    fn opt_in_builtins_are_off_by_default_and_prayer_times_among_them() {
        let r = registry();
        let mut off: Vec<&str> = r.manifests().filter(|m| m.origin == PluginOrigin::Builtin && !m.enabled_by_default).map(|m| m.id.as_str()).collect();
        off.sort_unstable();
        assert_eq!(off, OPT_IN);
        let c = ShellConfig::default();
        for id in OPT_IN {
            assert!(!r.is_enabled(id, &c.plugins), "{id} must be off in a fresh config");
            assert!(c.plugin_places(id).is_empty(), "{id} must not be in the default layout");
        }
    }

    #[test]
    fn a_fresh_install_turns_on_exactly_the_calm_default_set() {
        let r = registry();
        let c = ShellConfig::default();
        let mut on: Vec<&str> = r.manifests().filter(|m| m.origin == PluginOrigin::Builtin && r.is_enabled(&m.id, &c.plugins)).map(|m| m.id.as_str()).collect();
        on.sort_unstable();
        assert_eq!(on, ON_BY_DEFAULT);
        // Every plugin the default bar and sidebar show is on.
        for lane in mandara_config::LayoutLane::ALL {
            for id in c.layout_lane(lane) {
                assert!(r.is_enabled(id, &c.plugins), "{id} is in the default layout but off");
            }
        }
    }

    #[test]
    fn plugins_switched_off_by_default_since_0_2_stay_on_in_older_configs() {
        let r = registry();
        // The upgrade's list names real built-ins that now ship switched off.
        for (id, why) in mandara_config::upgrade::OPT_IN_SINCE_V1 {
            assert!(OPT_IN.contains(id), "{id} is in the upgrade list but ships on");
            assert!(!why.is_empty());
        }
        // A 0.1 config: its plugins table has no defaults version.
        let mut old: ShellConfig = toml::from_str("[plugins]\nenabled = [\"dock\"]\n").unwrap();
        mandara_config::upgrade::upgrade(&mut old);
        for (id, _) in mandara_config::upgrade::OPT_IN_SINCE_V1 {
            assert!(r.is_enabled(id, &old.plugins), "{id} was on under the old defaults and must stay on");
        }
        assert!(r.is_enabled("wallhaven", &old.plugins), "Wallhaven browsing was on by default");
        assert!(!r.is_enabled("cursors", &old.plugins), "no cursor was set");
        for id in ON_BY_DEFAULT {
            assert!(r.is_enabled(id, &old.plugins), "{id}");
        }
    }

    #[test]
    fn every_essential_plugin_is_a_registered_builtin() {
        let r = registry();
        for (id, why) in mandara_plugins::lifecycle::ESSENTIAL {
            let m = &r.get(id).unwrap_or_else(|| panic!("{id} is not registered")).manifest;
            assert_eq!(m.origin, PluginOrigin::Builtin, "{id}");
            assert!(!why.is_empty());
            let mut c = ShellConfig::default();
            c.plugins.disabled.push(id.to_string());
            assert!(r.is_enabled(id, &c.plugins), "{id} stays on");
        }
    }

    #[test]
    fn commands_of_off_plugins_say_so_and_core_commands_run() {
        // The gate's verdict depends only on the registry and the config.
        let r = registry();
        let mut c = ShellConfig::default();
        let prayer = r.commands.all().iter().find(|s| s.path == "prayer next").expect("prayer next");
        assert!(!prayer.works_when_off && !r.is_enabled(&prayer.owner, &c.plugins), "prayer times off: `prayer next` is refused");
        let dock = r.commands.all().iter().find(|s| s.path == "dock").expect("dock");
        assert!(dock.works_when_off, "`dock on` must work while the dock is off");
        c.plugins.enabled.push("prayer-times".into());
        assert!(r.is_enabled(&prayer.owner, &c.plugins));
        // `core` and other non-plugin owners are never gated.
        assert!(r.commands.all().iter().filter(|s| s.owner == "core").all(|s| r.get(&s.owner).is_none()));
    }
}
