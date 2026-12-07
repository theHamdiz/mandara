//! GPUI-free plugin metadata for the CPUI migration.
//!
//! The production [`mandara_plugins::PluginRegistry`] owns GPUI view builders
//! and command handlers, so CPUI cannot use it without restoring GPUI to its
//! dependency graph.  This module deliberately contains only the parts a
//! CPUI surface needs before the WASM host and the first-party views move:
//! the config-derived enablement state and the public command descriptions.

use std::collections::{BTreeMap, BTreeSet};

use mandara_config::{PluginsConfig, ShellConfig};

/// A built-in plugin known to the first CPUI surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginDescriptor {
    pub id: &'static str,
    pub enabled_by_default: bool,
    pub essential: bool,
}

/// A command description without a GPUI handler.
///
/// The IPC layer remains the command executor during the migration.  Keeping
/// this catalog data-only lets CPUI list and gate commands without taking a
/// dependency on the old renderer's `CommandSpec`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub path: &'static str,
    pub owner: &'static str,
    pub works_when_off: bool,
}

/// The built-ins used by the default bar plus the shell-only essentials.
///
/// Other ids may still enter [`PluginRegistry`] from a person's config.  They
/// stay data-only until their CPUI view (or the third-party WASM host) lands.
pub const BUILTIN_CATALOG: &[PluginDescriptor] = &[
    PluginDescriptor {
        id: "active-window",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "audio",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "bluetooth",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "clipboard",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "clock",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "launcher",
        enabled_by_default: true,
        essential: true,
    },
    PluginDescriptor {
        id: "main-menu",
        enabled_by_default: true,
        essential: true,
    },
    PluginDescriptor {
        id: "media",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "network",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "notifications",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "resources",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "screenshot",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "session",
        enabled_by_default: true,
        essential: true,
    },
    PluginDescriptor {
        id: "tray",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "wallpaper-depth",
        enabled_by_default: true,
        essential: true,
    },
    PluginDescriptor {
        id: "weather",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "workspaces",
        enabled_by_default: true,
        essential: false,
    },
    PluginDescriptor {
        id: "dock",
        enabled_by_default: false,
        essential: false,
    },
    PluginDescriptor {
        id: "notes",
        enabled_by_default: false,
        essential: false,
    },
    PluginDescriptor {
        id: "todo",
        enabled_by_default: false,
        essential: false,
    },
];

/// Command metadata CPUI can expose before it owns command dispatch.
pub const COMMAND_CATALOG: &[CommandDescriptor] = &[
    CommandDescriptor {
        path: "plugins list",
        owner: "core",
        works_when_off: true,
    },
    CommandDescriptor {
        path: "plugins enable",
        owner: "core",
        works_when_off: true,
    },
    CommandDescriptor {
        path: "plugins disable",
        owner: "core",
        works_when_off: true,
    },
    CommandDescriptor {
        path: "plugins remove",
        owner: "core",
        works_when_off: true,
    },
    CommandDescriptor {
        path: "plugins restore",
        owner: "core",
        works_when_off: true,
    },
    CommandDescriptor {
        path: "plugins commands",
        owner: "core",
        works_when_off: true,
    },
    CommandDescriptor {
        path: "plugins run",
        owner: "core",
        works_when_off: true,
    },
];

/// The CPUI-facing state of one configured plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginState {
    pub id: String,
    pub enabled: bool,
    pub known_builtin: bool,
}

/// A config-backed view of the plugin set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginRegistry {
    plugins: BTreeMap<String, PluginState>,
}

impl PluginRegistry {
    /// Builds a registry from the current configuration snapshot.
    pub fn from_config(config: &ShellConfig) -> Self {
        let mut ids = BTreeSet::new();
        ids.extend(BUILTIN_CATALOG.iter().map(|plugin| plugin.id.to_string()));
        ids.extend(config.bar.left.iter().cloned());
        ids.extend(config.bar.center.iter().cloned());
        ids.extend(config.bar.right.iter().cloned());
        ids.extend(
            config
                .sidebar
                .tabs
                .iter()
                .flat_map(|tab| tab.cards.iter().cloned()),
        );
        ids.extend(config.plugins.enabled.iter().cloned());
        ids.extend(config.plugins.disabled.iter().cloned());
        ids.extend(config.plugins.removed.iter().cloned());
        ids.extend(config.plugins.settings.keys().cloned());
        ids.extend(config.plugins.grants.keys().cloned());

        let plugins = ids
            .into_iter()
            .map(|id| {
                let descriptor = BUILTIN_CATALOG.iter().find(|plugin| plugin.id == id);
                let enabled = is_enabled(&id, descriptor, &config.plugins);
                let state = PluginState {
                    id: id.clone(),
                    enabled,
                    known_builtin: descriptor.is_some(),
                };
                (id, state)
            })
            .collect();
        Self { plugins }
    }

    /// A plugin's current state, if it was represented in configuration or
    /// the built-in catalog.
    pub fn get(&self, id: &str) -> Option<&PluginState> {
        self.plugins.get(id)
    }

    /// Every known or configured plugin, sorted by id for stable rendering.
    pub fn plugins(&self) -> impl Iterator<Item = &PluginState> {
        self.plugins.values()
    }

    /// The enabled items in a bar lane, retaining the person's configured
    /// order. Unknown explicitly-enabled ids are retained for a later CPUI or
    /// WASM renderer; unknown disabled ids are not.
    pub fn enabled_bar_items<'a>(
        &'a self,
        items: &'a [String],
    ) -> impl Iterator<Item = &'a PluginState> + 'a {
        items
            .iter()
            .filter_map(|id| self.get(id))
            .filter(|plugin| plugin.enabled)
    }

    /// The command descriptions available to the CPUI command palette.
    pub fn commands(&self) -> &'static [CommandDescriptor] {
        COMMAND_CATALOG
    }
}

fn is_enabled(id: &str, descriptor: Option<&PluginDescriptor>, config: &PluginsConfig) -> bool {
    if descriptor.is_some_and(|plugin| plugin.essential) {
        return true;
    }
    if config.is_removed(id) || config.disabled.iter().any(|disabled| disabled == id) {
        return false;
    }
    descriptor.is_some_and(|plugin| plugin.enabled_by_default)
        || config.enabled.iter().any(|enabled| enabled == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_the_default_bar_plugins_on() {
        let registry = PluginRegistry::from_config(&ShellConfig::default());
        assert!(registry.get("clock").is_some_and(|plugin| plugin.enabled));
        assert!(registry.get("weather").is_some_and(|plugin| plugin.enabled));
        assert!(!registry.get("notes").is_some_and(|plugin| plugin.enabled));
    }

    #[test]
    fn config_controls_opt_in_and_unknown_plugins() {
        let mut config = ShellConfig::default();
        config
            .plugins
            .enabled
            .extend(["notes".into(), "moon-phase".into()]);
        config.plugins.disabled.push("weather".into());
        let registry = PluginRegistry::from_config(&config);

        assert!(registry.get("notes").is_some_and(|plugin| plugin.enabled));
        assert!(
            registry
                .get("moon-phase")
                .is_some_and(|plugin| plugin.enabled && !plugin.known_builtin)
        );
        assert!(!registry.get("weather").is_some_and(|plugin| plugin.enabled));
    }

    #[test]
    fn essentials_stay_enabled_and_bar_order_is_preserved() {
        let mut config = ShellConfig::default();
        config
            .plugins
            .disabled
            .extend(["launcher".into(), "clock".into()]);
        let registry = PluginRegistry::from_config(&config);
        let bar = registry
            .enabled_bar_items(&config.bar.left)
            .map(|plugin| plugin.id.as_str())
            .collect::<Vec<_>>();

        assert!(
            registry
                .get("launcher")
                .is_some_and(|plugin| plugin.enabled)
        );
        assert_eq!(bar, ["launcher", "workspaces", "active-window"]);
        assert!(!registry.get("clock").is_some_and(|plugin| plugin.enabled));
    }
}
