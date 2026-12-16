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
