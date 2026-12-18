//! Motion: a first-party plugin, on by default. It owns Studio → Motion
//! (the animation presets with their live preview, choreography and
//! per-surface speeds) and the `motion presets` / `motion preset`
//! commands.
//!
//! Motion is essential, so switching the plugin off never changes how
//! the desktop moves: every spring, choreography and speed already chosen
//! keeps applying. What stops is the extra: the presets, their preview and
//! the tuning rows wait behind the plugin's offer, and the preset commands
//! are refused. The accessibility switches (Follow system preference and
//! Motion intensity, plus Reduce motion in Quick settings) always stay
//! reachable. Nothing saved is deleted.

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "motion";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Motion"), tk("Animation presets, choreography and per-surface speeds"), None), |_, _, _| PluginInstance::empty());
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
    fn it_owns_the_preset_commands() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        for path in ["motion presets", "motion preset"] {
            let spec = r.commands.all().iter().find(|c| c.path == path).unwrap_or_else(|| panic!("{path} is registered"));
            assert_eq!(spec.owner, ID, "{path}");
        }
    }

    #[test]
    fn switching_it_off_keeps_the_motion_in_use() {
        let mut cfg = mandara_config::ShellConfig::default();
        mandara_config::motion::Preset::ALL[1].apply_to(&mut cfg);
        let motion = cfg.motion;
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Motion", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.motion, motion);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Motion").unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(cfg.motion, motion);
    }
}
