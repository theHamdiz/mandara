//! Privacy center: a first-party plugin, on by default. It owns Studio →
//! Privacy (offline mode, what the privacy indicators watch and the apps
//! they never report) and the privacy monitor that watches the
//! microphone, the camera and screen sharing for the Privacy indicators
//! plugin's bar chip and the privacy pill.
//!
//! Switched off or removed, the privacy monitor stops watching for the
//! indicators and Studio's page offers the plugin instead. Saved settings
//! are kept. Offline mode is a safety switch, so it keeps its saved value
//! while the plugin is off: switching the plugin off never lets Mandara go
//! back online.
//!
//! Presentation mode following screen sharing is its own (opt-in) feature
//! and is unaffected: while it is set to follow sharing, the screen, and
//! only the screen, is still watched for it, so sharing still shows the
//! "Screen sharing" notice (and the Privacy chip, where placed). Nothing
//! else is watched (`alerts::privacy_watch`).

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "privacy-center";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Privacy center"), tk("Offline mode, and what the privacy indicators watch and ignore"), None), |_, _, _| PluginInstance::empty());
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// Whether the privacy monitor may run: the indicators plugin shows what
/// it finds, this plugin owns the watching. Both must be on.
pub fn monitor_allowed(registry: Option<&PluginRegistry>, plugins: &PluginsConfig) -> bool {
    on(plugins) && registry.is_none_or(|r| r.is_enabled(super::privacy::ID, plugins) && r.is_enabled(ID, plugins))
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
    fn the_monitor_needs_both_the_center_and_the_indicators() {
        let r = registry();
        let mut plugins = PluginsConfig::default();
        // Fresh install: the center is on, the indicators chip is opt-in.
        assert!(r.is_enabled(ID, &plugins));
        assert!(!monitor_allowed(Some(&r), &plugins));
        plugins.enabled.push(super::super::privacy::ID.into());
        assert!(monitor_allowed(Some(&r), &plugins));
        // Off: the monitor stops even with the chip on.
        plugins.disabled.push(ID.into());
        assert!(!monitor_allowed(Some(&r), &plugins));
        // Removed: the same.
        plugins.disabled.clear();
        plugins.removed.push(ID.into());
        assert!(!monitor_allowed(Some(&r), &plugins));
        assert!(!monitor_allowed(None, &plugins));
    }

    #[test]
    fn switching_it_off_keeps_offline_mode_and_the_saved_settings() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.general.offline = true;
        cfg.privacy.ignore_microphone.push("assistant".into());
        let before = cfg.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Privacy center", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert!(cfg.general.offline, "switching the plugin off never turns offline mode off");
        assert_eq!(cfg.privacy, before.privacy);
    }
}
