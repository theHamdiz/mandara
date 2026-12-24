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
