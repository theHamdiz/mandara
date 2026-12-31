//! Users: a first-party plugin, on by default. It owns Studio → Users (the
//! accounts on this computer, their photos, passwords and automatic login)
//! and Studio's watch of AccountsService while that page has been opened.
//! It has no commands.
//!
//! Switched off or removed, the page offers the plugin, lets go of the
//! accounts it had read and of any form left open, and the watch ends with
//! its system-bus connection. Everything about the accounts stays: they are
//! the system's, so photos, passwords and automatic login don't change, and
//! the login screen, the lock screen and the avatar in the main menu read
//! them without the plugin. A change already waiting for your password
//! finishes or is cancelled in that prompt.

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

use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "users";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Users"), tk("Add people to this computer and look after their accounts and photos"), None), |_, _, _| PluginInstance::empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::ShellConfig;

    #[test]
    fn it_is_on_until_switched_off_or_removed_and_owns_no_command() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        let mut cfg = ShellConfig::default();
        assert!(r.is_enabled(ID, &cfg.plugins));
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Users", false, None).unwrap();
        assert!(!r.is_enabled(ID, &cfg.plugins));
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Users", true, None).unwrap();
        assert!(r.is_enabled(ID, &cfg.plugins));
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Users").unwrap();
        assert!(!r.is_enabled(ID, &cfg.plugins));
        assert!(r.commands.all().iter().all(|c| c.owner != ID), "nothing else is refused while it is off");
    }
}
