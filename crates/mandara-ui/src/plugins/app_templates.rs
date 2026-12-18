//! App templates: a first-party plugin, on by default. It owns Studio →
//! Templates (Mandara's own app themes, the template catalog, your own
//! template document and its sources), the automatic app-theme export
//! that follows the palette, and the `theme export` / `theme apps …`
//! commands.
//!
//! Switched off or removed, Mandara stops writing app themes: a palette
//! change no longer reaches GTK, Qt, terminals or the other apps, and
//! template setup commands don't run. An export already waiting is
//! dropped and one under way stops before its next app or template (a
//! template already being applied finishes, with its setup command). The
//! files it already wrote stay, so every app keeps its current colours and
//! nothing is restored or deleted. The page offers the plugin, the catalog
//! isn't loaded and the commands are refused, except `theme apps disable`:
//! undoing a template always works, and with the plugin off it only runs
//! the undo of the template named (no app theme, no other undo). Your
//! template choices and sources are kept for when it is back on.

use gpui::App;
use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "app-templates";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("App templates"), tk("Your palette in other apps, with a catalog of templates"), None), |_, _, _| PluginInstance::empty());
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
    fn it_owns_the_app_theme_commands() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        for path in ["theme export", "theme apps catalog", "theme apps enable", "theme apps disable", "theme apps import", "theme apps status"] {
            let spec = r.commands.all().iter().find(|c| c.path == path).unwrap_or_else(|| panic!("{path} is registered"));
            assert_eq!(spec.owner, ID, "{path}");
            // Undoing a template never waits for the plugin; the rest does.
            assert_eq!(spec.works_when_off, path == "theme apps disable", "{path}");
        }
        let palette = r.commands.all().iter().find(|c| c.path == "theme seeds").expect("theme seeds");
        assert_ne!(palette.owner, ID, "the palette itself stays core");
    }

    #[test]
    fn switching_it_off_or_removing_it_keeps_the_template_choices() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.integrations.ghostty = true;
        cfg.integrations.app_themes.run_hooks = false;
        let before = cfg.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "App templates", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(mandara_config::ShellConfig { plugins: before.plugins.clone(), ..cfg.clone() }, before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "App templates").unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(mandara_config::ShellConfig { plugins: before.plugins.clone(), ..cfg }, before);
    }
}
