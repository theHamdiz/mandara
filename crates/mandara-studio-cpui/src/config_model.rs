//! The settings model behind Studio's first real page.
//!
//! Uses the same representation as `mandara msg config get/set`: serialise
//! `ShellConfig` to JSON, address a setting by JSON pointer, edit it, then
//! deserialise back so validation lives in the config crate.

use mandara_config::ShellConfig;
use serde_json::Value;

use crate::plugin_catalog;

#[derive(Debug, Default)]
pub struct ConfigModel {
    config: ShellConfig,
}

impl ConfigModel {
    pub fn snapshot(&self) -> &ShellConfig {
        &self.config
    }

    pub fn get(&self, pointer: &str) -> Option<Value> {
        serde_json::to_value(&self.config).ok()?.pointer(pointer).cloned()
    }

    pub fn number(&self, pointer: &str) -> Option<f64> {
        self.get(pointer).and_then(|value| value.as_f64())
    }

    pub fn boolean(&self, pointer: &str) -> Option<bool> {
        self.get(pointer).and_then(|value| value.as_bool())
    }

    pub fn set(&mut self, pointer: &str, value: Value) -> Result<(), String> {
        let mut tree = serde_json::to_value(&self.config).map_err(|e| e.to_string())?;
        set_pointer(&mut tree, pointer, value)?;
        self.config = serde_json::from_value(tree).map_err(|e| format!("invalid value for {pointer}: {e}"))?;
        Ok(())
    }

    /// Built-ins default on (and are turned off via `disabled`); third-party
    /// plugins default off (and are turned on via `enabled`).
    pub fn plugin_enabled(&self, id: &str) -> bool {
        let ids = |value: Option<Value>| {
            value
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        };
        if plugin_catalog::is_builtin(id) {
            !ids(self.get("/plugins/disabled")).iter().any(|entry| entry == id)
        } else {
            ids(self.get("/plugins/enabled")).iter().any(|entry| entry == id)
        }
    }

    pub fn set_plugin_enabled(&mut self, id: &str, on: bool) -> Result<(), String> {
        let pointer = if plugin_catalog::is_builtin(id) { "/plugins/disabled" } else { "/plugins/enabled" };
        let mut tree = serde_json::to_value(&self.config).map_err(|e| e.to_string())?;
        let list = tree
            .pointer_mut(pointer)
            .and_then(Value::as_array_mut)
            .ok_or_else(|| format!("{pointer}: not a list"))?;
        let add = if plugin_catalog::is_builtin(id) { !on } else { on };
        list.retain(|value| value.as_str() != Some(id));
        if add {
            list.push(Value::from(id));
        }
        self.config = serde_json::from_value(tree).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn grants(&self, id: &str) -> Vec<String> {
        self.get(&format!("/plugins/grants/{id}/capabilities"))
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect()
    }

    pub fn set_grant(&mut self, id: &str, capability: &str, on: bool) -> Result<(), String> {
        let pointer = format!("/plugins/grants/{id}/capabilities");
        let mut current = self.grants(id);
        if on && !current.iter().any(|value| value == capability) {
            current.push(capability.to_string());
        }
        if !on {
            current.retain(|value| value != capability);
        }
        self.set(&pointer, Value::from(current))
    }

    pub fn settings_keys(&self, id: &str) -> Vec<String> {
        self.get(&format!("/plugins/settings/{id}"))
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default()
            .keys()
            .cloned()
            .collect()
    }
}

/// Mirrors the shell's `config set` command. Plugin settings and grants are
/// the namespaces allowed to grow a new key.
fn set_pointer(root: &mut Value, ptr: &str, new: Value) -> Result<(), String> {
    if let Some(slot) = root.pointer_mut(ptr) {
        *slot = new;
        return Ok(());
    }
    if !ptr.starts_with("/plugins/settings/") && !ptr.starts_with("/plugins/grants/") {
        return Err(format!("no setting at {ptr}"));
    }
    let mut node = root;
    let parts: Vec<String> = ptr.trim_start_matches('/').split('/').map(|p| p.replace("~1", "/").replace("~0", "~")).collect();
    for (i, part) in parts.iter().enumerate() {
        let map = node.as_object_mut().ok_or_else(|| format!("{ptr}: not a table"))?;
        if i + 1 == parts.len() {
            map.insert(part.clone(), new);
            return Ok(());
        }
        node = map.entry(part.clone()).or_insert_with(|| Value::Object(Default::default()));
    }
    Err(format!("no setting at {ptr}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_default_bar_settings() {
        let model = ConfigModel::default();
        assert!(model.number("/bar/height").is_some());
        assert!(model.boolean("/bar/show_seconds").is_some());
    }

    #[test]
    fn writes_a_bar_height_through_the_config_schema() {
        let mut model = ConfigModel::default();
        model.set("/bar/height", Value::from(42.0)).unwrap();
        assert_eq!(model.snapshot().bar.height, 42.0);
        assert_eq!(model.number("/bar/height"), Some(42.0));
    }

    #[test]
    fn writes_a_switch() {
        let mut model = ConfigModel::default();
        model.set("/bar/show_seconds", Value::Bool(true)).unwrap();
        assert!(model.snapshot().bar.show_seconds);
    }

    #[test]
    fn unknown_pointers_are_rejected() {
        let mut model = ConfigModel::default();
        assert!(model.set("/bar/no_such_setting", Value::Bool(true)).is_err());
    }

    #[test]
    fn plugin_settings_can_add_a_key() {
        let mut model = ConfigModel::default();
        model.set("/plugins/settings/demo/key", Value::from("NEW")).unwrap();
        assert_eq!(model.get("/plugins/settings/demo/key"), Some(Value::from("NEW")));
        assert_eq!(model.settings_keys("demo"), vec!["key".to_string()]);
    }

    #[test]
    fn builtins_default_on_and_third_party_default_off() {
        let mut model = ConfigModel::default();
        assert!(model.plugin_enabled("clock"));
        assert!(!model.plugin_enabled("moon-phase"));

        model.set_plugin_enabled("clock", false).unwrap();
        assert!(!model.plugin_enabled("clock"));
        model.set_plugin_enabled("clock", true).unwrap();
        assert!(model.plugin_enabled("clock"));

        model.set_plugin_enabled("moon-phase", true).unwrap();
        assert!(model.plugin_enabled("moon-phase"));
    }

    #[test]
    fn grants_are_toggled_by_capability() {
        let mut model = ConfigModel::default();
        assert!(model.grants("moon-phase").is_empty());
        model.set_grant("moon-phase", "media.read", true).unwrap();
        assert_eq!(model.grants("moon-phase"), vec!["media.read".to_string()]);
        model.set_grant("moon-phase", "media.read", false).unwrap();
        assert!(model.grants("moon-phase").is_empty());
    }
}
