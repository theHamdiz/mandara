//! Performance: a first-party plugin, on by default. It owns Studio →
//! Performance: the shell's CPU, memory and video memory sampled once a
//! second, Studio's own usage, and the frame-time and memory diagnostics
//! polled from the shell while the page is open.
//!
//! Switched off or removed, the page samples and polls nothing and offers
//! the plugin; Restart shell and Quit Mandara stay below the offer, since
//! getting a stuck shell back must never wait for a plugin. The
//! `diagnostics …` commands are support tools and keep answering from a
//! terminal, and Home's Shell status keeps its own sample while Home is
//! open. Nothing is saved by this plugin, so switching it off loses
//! nothing.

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

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "performance";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Performance"), tk("Live CPU, memory and frame times for the shell and Studio"), None), |_, _, _| PluginInstance::empty());
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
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
    fn diagnostics_keep_answering_with_the_plugin_off() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let diagnostics: Vec<_> = r.commands.all().iter().filter(|c| c.path.starts_with("diagnostics ")).collect();
        assert!(!diagnostics.is_empty());
        for c in diagnostics {
            assert!(r.manifest(&c.owner).is_none(), "{} keeps working with the plugin off ({} has no switch)", c.path, c.owner);
        }
    }

    #[test]
    fn switching_it_off_or_removing_it_changes_nothing_else() {
        let before = mandara_config::ShellConfig::default();
        let mut cfg = before.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Performance", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        let rest = |c: &mandara_config::ShellConfig| mandara_config::ShellConfig { plugins: before.plugins.clone(), ..c.clone() };
        assert!(rest(&cfg) == before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Performance").unwrap();
        assert!(!on(&cfg.plugins));
        assert!(rest(&cfg) == before);
    }
}
