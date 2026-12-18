//! Maintenance: a first-party plugin, on by default. It owns Studio →
//! Maintenance: the installation's health checks with their repairs,
//! optional downloads (OCR and depth models, the Qur'an text), the cache
//! size and clearing, and the list of configuration backups to restore.
//!
//! Switched off or removed, no check or storage scan runs when the page
//! opens, the last results are released, and the page offers the plugin.
//! "Back up now" and "Factory reset" stay below the offer: recovering a
//! setup never waits for a plugin. Downloaded models, data and backups stay
//! on disk, and the plugins that use them keep working.

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "maintenance";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Maintenance"), tk("Health checks with repairs, downloads, caches and backups"), None), |_, _, _| PluginInstance::empty());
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
    fn it_is_registered_on_by_default() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        assert!(r.commands.all().iter().all(|c| c.owner != ID), "it owns no command, so nothing is refused while it is off");
    }

    #[test]
    fn switching_it_off_or_removing_it_changes_nothing_else() {
        let before = mandara_config::ShellConfig::default();
        let mut cfg = before.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Maintenance", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        let rest = |c: &mandara_config::ShellConfig| mandara_config::ShellConfig { plugins: before.plugins.clone(), ..c.clone() };
        assert!(rest(&cfg) == before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Maintenance").unwrap();
        assert!(!on(&cfg.plugins));
        assert!(rest(&cfg) == before);
    }
}
