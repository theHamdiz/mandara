//! GPUI Universe: apps and libraries built with GPUI, from the
//! awesome-gpui list. A first-party plugin, on by default: its page in
//! Studio (Studio → GPUI Universe), the launcher's Universe provider and
//! the `universe search|open` commands. Switched off or removed, Mandara
//! downloads nothing from the list, the launcher leaves Universe out and
//! Studio's page offers the plugin instead.

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "gpui-universe";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("GPUI Universe"), tk("Browse apps and libraries built with GPUI, in Studio and the launcher"), None), |_, _, _| PluginInstance::empty());
    crate::universe_search::register(r);
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't (the launcher's search context). It ships switched on, so only
/// switching it off or removing it turns it off.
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
}
