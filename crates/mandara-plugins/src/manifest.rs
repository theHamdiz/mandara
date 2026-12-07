//! GPUI-free plugin manifest types, shared by the GPUI host and the wasm runtime.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PluginOrigin {
    /// Shipped with Mandara.
    Builtin,
    /// Installed by the user from a directory.
    ThirdParty { path: PathBuf },
}

/// Default bar zone for a plugin's bar item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Zone {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    pub origin: PluginOrigin,
    pub enabled_by_default: bool,
    /// Where the bar item goes unless the user places it elsewhere.
    pub zone: Option<Zone>,
    /// Third-party name / description per language code (`[i18n.ar]` in
    /// plugin.toml). Built-in plugins are translated by Mandara's catalogs.
    #[serde(default)]
    pub translations: std::collections::BTreeMap<String, ManifestText>,
    /// Third-party permissions from plugin.toml (`commands`).
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Third-party project page.
    #[serde(default)]
    pub homepage: String,
    /// Third-party source code (plugin.toml `repository`).
    #[serde(default)]
    pub repository: String,
    /// Third-party issue tracker or support page (plugin.toml `support`).
    #[serde(default)]
    pub support: String,
    /// Third-party settings declared with `[[settings]]` (stored in
    /// `[plugins.settings.<id>]`, read with `host::setting`).
    #[serde(default)]
    pub settings: Vec<ManifestSetting>,
}

/// Control type of a [`ManifestSetting`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    /// On / off switch.
    #[default]
    Bool,
    /// A number: a slider with `min` and `max`, otherwise a text field.
    Number,
    /// Free text.
    Text,
    /// One of `choices`.
    Choice,
}

/// One option of a choice setting: `"north"` or `{ value = "north", label = "Northern" }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingChoice {
    Plain(String),
    Labeled { value: String, label: String },
}

impl SettingChoice {
    pub fn value(&self) -> &str {
        match self {
            SettingChoice::Plain(v) | SettingChoice::Labeled { value: v, .. } => v,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            SettingChoice::Plain(v) => v,
            SettingChoice::Labeled { label, .. } => label,
        }
    }
}

/// A setting a third-party plugin declares in plugin.toml:
///
/// ```toml
/// [[settings]]
/// key = "hemisphere"
/// type = "choice"
/// label = "Hemisphere"
/// help = "Which side of the moon is lit"
/// default = "north"
/// choices = [{ value = "north", label = "Northern" }, { value = "south", label = "Southern" }]
/// ```
///
/// Studio renders it in the plugin's settings modal and stores the value in
/// `[plugins.settings.<id>]`, where the plugin reads it with
/// `host::setting(key)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestSetting {
    pub key: String,
    #[serde(rename = "type", default)]
    pub kind: SettingKind,
    /// Shown in Studio (falls back to the key); translated through the
    /// plugin's `locales/` catalog.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub help: String,
    #[serde(default)]
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
    /// Number suffix, e.g. `" min"`.
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub choices: Vec<SettingChoice>,
}

/// Longest accepted setting key.
const MAX_SETTING_KEY: usize = 64;

impl ManifestSetting {
    /// Why this declaration can't be shown, if it can't.
    pub fn validate(&self) -> Result<(), String> {
        let key_ok = !self.key.is_empty() && self.key.len() <= MAX_SETTING_KEY && self.key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if !key_ok {
            return Err(format!("setting key `{}` must be lowercase letters, digits, - or _", self.key));
        }
        if self.kind == SettingKind::Choice && self.choices.is_empty() {
            return Err(format!("choice setting `{}` has no choices", self.key));
        }
        if let (Some(min), Some(max)) = (self.min, self.max)
            && min >= max
        {
            return Err(format!("setting `{}`: min must be below max", self.key));
        }
        if self.step.is_some_and(|s| s <= 0.0) {
            return Err(format!("setting `{}`: step must be positive", self.key));
        }
        let typed = match (&self.default, self.kind) {
            (None, _) => true,
            (Some(toml::Value::Boolean(_)), SettingKind::Bool) => true,
            (Some(toml::Value::Integer(_) | toml::Value::Float(_)), SettingKind::Number) => true,
            (Some(toml::Value::String(_)), SettingKind::Text) => true,
            (Some(toml::Value::String(v)), SettingKind::Choice) => self.choices.iter().any(|c| c.value() == v),
            _ => false,
        };
        if !typed {
            return Err(format!("setting `{}`: default doesn't match its type", self.key));
        }
        Ok(())
    }

    /// The value used until the user changes it.
    pub fn default_json(&self) -> serde_json::Value {
        if let Some(v) = self.default.as_ref().and_then(|v| serde_json::to_value(v).ok()) {
            return v;
        }
        match self.kind {
            SettingKind::Bool => serde_json::Value::Bool(false),
            SettingKind::Number => serde_json::Value::from(self.min.unwrap_or(0.0)),
            SettingKind::Text => serde_json::Value::String(String::new()),
            SettingKind::Choice => serde_json::Value::String(self.choices.first().map(|c| c.value().to_string()).unwrap_or_default()),
        }
    }
}

/// A desktop widget a third-party plugin offers, declared in plugin.toml
/// and drawn by its `render` export with a desktop context:
///
/// ```toml
/// [[widgets]]
/// id = "moon"
/// name = "Moon tonight"
/// description = "Tonight's phase, large"
/// icon = "moon"
/// width = 280
/// height = 200
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestWidget {
    /// Unique within the plugin: lowercase letters, digits and `-`.
    pub id: String,
    /// Translated through the plugin's `locales/` catalog.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// A bundled Mandara icon.
    #[serde(default = "default_widget_icon")]
    pub icon: String,
    /// Logical px at scale 1 (the person can resize it).
    #[serde(default = "default_widget_width")]
    pub width: f32,
    #[serde(default = "default_widget_height")]
    pub height: f32,
}

fn default_widget_icon() -> String {
    "package".into()
}

fn default_widget_width() -> f32 {
    mandara_config::desktop_cards::defaults::PLUGIN_CARD_WIDTH_PX
}

fn default_widget_height() -> f32 {
    mandara_config::desktop_cards::defaults::PLUGIN_CARD_HEIGHT_PX
}

/// Splits widget declarations into the valid ones (at most
/// [`crate::wasm::MAX_DESKTOP_WIDGETS`]) and why the others are skipped.
pub fn split_widgets(widgets: Vec<ManifestWidget>) -> (Vec<ManifestWidget>, Vec<String>) {
    let (mut valid, mut problems): (Vec<ManifestWidget>, Vec<String>) = (Vec::new(), Vec::new());
    for w in widgets {
        if !crate::wasm::valid_widget_id(&w.id) {
            problems.push(format!("widget id `{}` must be lowercase letters, digits or -", w.id));
        } else if valid.iter().any(|v| v.id == w.id) {
            problems.push(format!("duplicate widget `{}` ignored", w.id));
        } else if valid.len() >= crate::wasm::MAX_DESKTOP_WIDGETS {
            problems.push(format!("widget `{}` ignored: at most {} widgets", w.id, crate::wasm::MAX_DESKTOP_WIDGETS));
        } else if w.name.trim().is_empty() {
            problems.push(format!("widget `{}` has no name", w.id));
        } else {
            valid.push(w);
        }
    }
    (valid, problems)
}

/// Splits declarations into the valid ones and why the others are skipped
/// (invalid, or a duplicate key).
pub fn split_settings(settings: Vec<ManifestSetting>) -> (Vec<ManifestSetting>, Vec<String>) {
    let mut seen = std::collections::BTreeSet::new();
    let (mut valid, mut problems) = (Vec::new(), Vec::new());
    for s in settings {
        match s.validate() {
            Ok(()) if seen.insert(s.key.clone()) => valid.push(s),
            Ok(()) => problems.push(format!("duplicate setting `{}` ignored", s.key)),
            Err(e) => problems.push(e),
        }
    }
    (valid, problems)
}

/// Keeps the valid declarations, reporting the others.
pub fn valid_settings(plugin: &str, settings: Vec<ManifestSetting>) -> Vec<ManifestSetting> {
    let (valid, problems) = split_settings(settings);
    for p in problems {
        tracing::warn!("plugin `{plugin}`: {p}");
    }
    valid
}

/// A plugin's name and description in one language.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ManifestText {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

impl PluginManifest {
    /// Shipped, but off until the user enables it (e.g. faith-specific
    /// plugins such as prayer times).
    pub fn opt_in(mut self) -> Self {
        self.enabled_by_default = false;
        self
    }

    pub fn builtin(id: &str, name: &str, description: &str, zone: Option<Zone>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            author: "Mandara".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            origin: PluginOrigin::Builtin,
            enabled_by_default: true,
            zone,
            translations: Default::default(),
            permissions: Vec::new(),
            homepage: String::new(),
            repository: String::new(),
            support: String::new(),
            settings: Vec::new(),
        }
    }

    /// A third-party plugin's source code link ("Source code"), from
    /// `repository` or a GitHub `homepage`.
    pub fn source_url(&self) -> Option<String> {
        crate::extension::source_url(&self.repository, &self.homepage)
    }

    /// Where to report a problem ("Report an issue"): `support`, else the
    /// GitHub repository's issues.
    pub fn issues_url(&self) -> Option<String> {
        crate::extension::issues_url(&self.support, &self.repository, &self.homepage)
    }

    /// The name in the interface language (English fallback).
    pub fn display_name(&self) -> String {
        let lang = mandara_i18n::language();
        match self.origin {
            PluginOrigin::Builtin => mandara_i18n::tr(&self.name),
            PluginOrigin::ThirdParty { .. } => self.translations.get(lang.code()).map(|t| t.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.name.clone()),
        }
    }

    /// The description in the interface language (English fallback).
    pub fn display_description(&self) -> String {
        let lang = mandara_i18n::language();
        match self.origin {
            PluginOrigin::Builtin => mandara_i18n::tr(&self.description),
            PluginOrigin::ThirdParty { .. } => self.translations.get(lang.code()).map(|t| t.description.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.description.clone()),
        }
    }

    pub fn disabled_by_default(mut self) -> Self {
        self.enabled_by_default = false;
        self
    }
}

