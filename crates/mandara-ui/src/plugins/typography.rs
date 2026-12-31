//! Typography: a first-party plugin, on by default. It owns Studio →
//! Typography (the four families, size and weight), its font library with
//! the `fonts` commands ([`commands`]), and System font sync's automatic
//! pushes of Mandara's families to GTK, Qt and fontconfig. The `fonts sync`
//! command stays core: it syncs (or restores) on demand
//! whether the plugin is on or off.
//!
//! Fonts are essential, so switching the plugin off never changes how
//! anything looks: the shell keeps drawing with the families, size and
//! weight already chosen, installed fonts stay installed, and Studio still
//! shows them. What stops is the
//! extra work: System font sync pushes nothing more by itself, and an
//! automatic sync already queued or running stops before its next target
//! group (what it already wrote stays, so other apps don't change either;
//! `fonts sync` still runs when asked, see `crate::font_sync`). The
//! settings wait behind the plugin's offer on the page, which still keeps
//! the Fontconfig permission handoff `fonts sync` points to.
//! Nothing saved is deleted.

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

pub mod commands;

pub const ID: &str = "typography";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Typography"), tk("Font families, size and weight, a font library, and syncing fonts to your apps"), None), |_, _, _| PluginInstance::empty());
    commands::register(r);
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// Whether the plugin is on, by the registry when there is one.
pub fn on_in(plugins: &PluginsConfig, cx: &App) -> bool {
    cx.try_global::<PluginRegistry>().map_or_else(|| on(plugins), |r| r.is_enabled(ID, plugins))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn it_is_registered_on_by_default_and_owns_the_library_commands() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let mut own: Vec<&str> = r.commands.all().iter().filter(|c| c.owner == ID).map(|c| c.path).collect();
        own.sort_unstable();
        assert_eq!(own, ["fonts install", "fonts list", "fonts reload", "fonts remove", "fonts search", "fonts sources", "fonts sources add", "fonts sources refresh", "fonts sources remove"]);
        // Syncing works with the plugin off, too.
        assert!(r.commands.all().iter().any(|c| c.path == "fonts sync" && c.owner != ID));
    }

    #[test]
    fn switching_it_off_keeps_the_fonts_in_use() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.ui_font = "Cairo".into();
        cfg.typography.scale = 1.1;
        let fonts = cfg.typography.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Typography", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.typography, fonts);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Typography").unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.typography, fonts);
    }
}
