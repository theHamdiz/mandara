//! Default apps & startup: a first-party plugin, on by default. It owns the
//! Defaults and Startup tabs of Studio → Applications and the `apps
//! defaults`, `apps default set` and `apps autostart …` commands.
//!
//! Switched off or removed, links and files keep opening in the apps you
//! chose (`mimeapps.list` is every app's, not Mandara's), whatever starts
//! at login keeps starting, Mandara's own runner included, and the dock's
//! "Start at login" keeps working. The terminal, file manager and browser
//! Mandara itself opens stay on the Defaults tab, and `apps preferred`
//! still names them. What stops is Studio's re-reading of `mimeapps.list`
//! and the startup entries every few seconds; it lets go of both lists and
//! the tabs offer the plugin. Nothing saved is deleted.

use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "default-apps";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Default apps & startup"), tk("Choose which app opens what, and what starts when you log in"), None), |_, _, _| PluginInstance::empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::ShellConfig;

    #[test]
    fn it_is_on_by_default_and_owns_only_the_default_and_startup_commands() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &ShellConfig::default().plugins));
        let mut owned: Vec<&str> = r.commands.all().iter().filter(|c| c.owner == ID).map(|c| c.path).collect();
        owned.sort_unstable();
        assert_eq!(owned, ["apps autostart add", "apps autostart disable", "apps autostart enable", "apps autostart list", "apps autostart remove", "apps default set", "apps defaults"]);
        // What Mandara itself opens is never refused.
        let preferred = r.commands.all().iter().find(|c| c.path == "apps preferred").expect("apps preferred");
        assert!(r.manifest(&preferred.owner).is_none());
    }

    #[test]
    fn switching_it_off_keeps_the_apps_and_the_startup_runner() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        let mut cfg = ShellConfig::default();
        cfg.apps.terminal = "ghostty".into();
        cfg.apps.run_autostart = true;
        let apps = cfg.apps.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Default apps & startup", false, None).unwrap();
        assert!(!r.is_enabled(ID, &cfg.plugins));
        assert!(cfg.apps == apps);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Default apps & startup").unwrap();
        assert!(!r.is_enabled(ID, &cfg.plugins));
        assert!(cfg.apps == apps);
    }
}
