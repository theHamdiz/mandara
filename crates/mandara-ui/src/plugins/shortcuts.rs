//! Keyboard shortcuts: a first-party plugin, on by default. It owns Studio
//! → Keyboard Shortcuts: the editor for Mandara's own shortcuts (with
//! chord capture and conflict checks against your compositor config) and
//! the Compositor tab that edits your compositor's native shortcuts. The
//! shortcuts cheatsheet is a different plugin (`keybinds`).
//!
//! Shortcuts must keep working, so switching the plugin off never
//! touches a binding: the ones you made stay in Mandara's compositor
//! drop-in and your compositor's own stay where they are. What stops is
//! the editing: the page offers the plugin instead, the native shortcut
//! scan and conflict lists are released, and no shortcut is captured or
//! written from Studio. It owns no command. Nothing saved is deleted.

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

pub const ID: &str = "shortcuts";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Keyboard shortcuts"), tk("Edit Mandara's shortcuts and your compositor's own"), None), |_, _, _| PluginInstance::empty());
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
    fn it_is_not_the_cheatsheet_and_owns_no_command() {
        assert_ne!(ID, super::super::keybinds::ID);
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        assert!(r.commands.all().iter().all(|c| c.owner != ID));
    }

    #[test]
    fn switching_it_off_keeps_every_binding() {
        let mut cfg = mandara_config::ShellConfig::default();
        assert!(!cfg.compositor.keybinds.is_empty(), "Mandara ships default shortcuts");
        let before = cfg.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Keyboard shortcuts", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(mandara_config::ShellConfig { plugins: before.plugins.clone(), ..cfg.clone() }, before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Keyboard shortcuts").unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.compositor.keybinds, before.compositor.keybinds);
    }
}
