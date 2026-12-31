//! Window switcher: a first-party plugin, on by default. It owns the
//! Alt-Tab overlay ([`crate::switcher`]), its `switcher
//! next|prev|open|commit|cancel|demo|status|bind [--grouped]` command
//! (`--grouped` opens it grouped by workspace, see
//! [`crate::switcher::groups`]) and Studio → Window Switcher.
//!
//! Switched off or removed, an open switcher closes, the window previews it
//! keeps between openings are dropped and `switcher …` answers that the
//! plugin is off, so the compositor's Alt+Tab binding opens nothing. The
//! binding itself, and every saved switcher setting, is left as it is, so
//! switching the plugin back on brings Alt+Tab straight back. The window
//! commands the shell itself needs (`window list|focus|close|…`) keep
//! working. Screen time shares Studio's page but is its own plugin and is
//! unaffected.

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

use gpui::App;
use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "window-switcher";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Window switcher"), tk("Alt-Tab between your windows, with live previews"), None), |_, _, _| PluginInstance::empty());
    crate::switcher::register(r);
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// Stops what the plugin owns outside its command: the open overlay and
/// the previews kept between openings.
pub fn stop(cx: &mut App) {
    crate::switcher::stop(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        r
    }

    #[test]
    fn on_until_switched_off_or_removed() {
        let mut plugins = PluginsConfig::default();
        assert!(on(&plugins));
        plugins.disabled.push(ID.into());
        assert!(!on(&plugins));
        plugins.disabled.clear();
        plugins.removed.push(ID.into());
        assert!(!on(&plugins));
    }

    #[test]
    fn the_plugin_owns_the_switcher_command_but_not_the_window_commands() {
        let r = registry();
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let owner = |path: &str| r.commands.all().iter().find(|c| c.path == path).map(|c| c.owner.clone());
        assert_eq!(owner("switcher").as_deref(), Some(ID), "switcher commands are refused while the plugin is off");
        for path in ["window list", "window focus", "window close"] {
            let owner = owner(path).unwrap_or_else(|| panic!("{path} is registered"));
            assert!(r.manifest(&owner).is_none(), "{path} keeps working with the plugin off ({owner} has no switch)");
        }
    }

    #[test]
    fn switching_it_off_keeps_the_saved_switcher_settings() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.switcher.max_columns = 3;
        let before = cfg.switcher.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Window switcher", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.switcher, before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Window switcher").unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.switcher, before);
    }
}
