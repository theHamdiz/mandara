//! The settings model behind Studio's first real page.
//!
//! Uses the same representation as `mandara msg config get/set`: serialise
//! `ShellConfig` to JSON, address a setting by JSON pointer, edit it, then
//! deserialise back so validation lives in the config crate.

use mandara_config::ShellConfig;
use serde_json::Value;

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
}

/// Mirrors the shell's `config set` command, including third-party plugin
/// settings, which are the one namespace allowed to grow a new key.
fn set_pointer(root: &mut Value, ptr: &str, new: Value) -> Result<(), String> {
    if let Some(slot) = root.pointer_mut(ptr) {
        *slot = new;
        return Ok(());
    }
    if !ptr.starts_with("/plugins/settings/") {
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
    }
}
