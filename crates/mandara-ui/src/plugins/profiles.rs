//! Profiles & backups: a first-party plugin, on by default. It owns Studio
//! → Profiles & Backups (recent changes with Undo, saved profiles, export
//! and import, page resets and the support report) and the `profile
//! list|save|apply|delete` commands.
//!
//! Switched off or removed, `profile …` is refused, Studio stops keeping
//! its list of recent changes and lets go of the settings copies it held
//! for Undo, and the page offers the plugin. Saved profiles stay on disk.
//! Recovery never depends on the plugin: "Reset a page" stays on the page
//! under the offer, and `config export|import|reset` belong to the core,
//! so settings can always be backed up and put back from a terminal.

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "profiles";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Profiles & backups"), tk("Undo recent changes, switch between saved setups, export and import"), None), |_, _, _| PluginInstance::empty());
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
    fn the_plugin_owns_profiles_but_never_backup_or_reset() {
        let r = registry();
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let owner = |path: &str| r.commands.all().iter().find(|c| c.path == path).map(|c| c.owner.clone()).unwrap_or_else(|| panic!("{path} is registered"));
        for path in ["profile list", "profile save", "profile apply", "profile delete"] {
            assert_eq!(owner(path), ID, "{path} is refused while the plugin is off");
        }
        for path in ["config export", "config import", "config reset"] {
            let owner = owner(path);
            assert!(r.manifest(&owner).is_none(), "{path} keeps working with the plugin off ({owner} has no switch)");
        }
    }

    /// Applying a profile or importing settings never switches the plugin
    /// off (which would also drop Studio's Undo history, the apply's own
    /// included) or brings back a removed one: that stays the person's call.
    #[test]
    fn profiles_and_imports_never_switch_it_off_or_on() {
        use mandara_config::profiles::{self, ExportOptions, ProfileScope};
        let mut theirs = mandara_config::ShellConfig::default();
        mandara_plugins::lifecycle::remove(&mut theirs, ID, "Profiles & backups").unwrap();
        let (text, _) = profiles::export_text(&theirs, ExportOptions::default()).unwrap();
        let full = profiles::snapshot(&theirs, "Theirs", "", ProfileScope::Full, "").unwrap();
        let mine = mandara_config::ShellConfig::default();
        assert!(on(&profiles::apply(&mine, &full).unwrap().plugins));
        assert!(on(&profiles::import_text(&text, &mine).unwrap().plugins));
        // Removed here, settings that never removed it keep it removed.
        let mine = theirs;
        let clean = profiles::snapshot(&mandara_config::ShellConfig::default(), "Clean", "", ProfileScope::Full, "").unwrap();
        let (text, _) = profiles::export_text(&mandara_config::ShellConfig::default(), ExportOptions::default()).unwrap();
        for next in [profiles::apply(&mine, &clean).unwrap(), profiles::import_text(&text, &mine).unwrap()] {
            assert!(!on(&next.plugins) && next.plugins.is_removed(ID));
        }
    }

    #[test]
    fn switching_it_off_or_removing_it_changes_nothing_else() {
        let before = mandara_config::ShellConfig::default();
        let mut cfg = before.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Profiles & backups", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        let rest = |c: &mandara_config::ShellConfig| mandara_config::ShellConfig { plugins: before.plugins.clone(), ..c.clone() };
        assert!(rest(&cfg) == before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Profiles & backups").unwrap();
        assert!(!on(&cfg.plugins));
        assert!(rest(&cfg) == before);
    }
}
