//! Opt-in imported and user-authored application themes.

use std::collections::BTreeMap;

use mandara_theme::templates::custom::{CustomColor, Template};
use serde::{Deserialize, Serialize};

/// Enough for the current catalogs, with a bounded number of jobs and inline styles.
pub const MAX_TEMPLATES: usize = 128;
/// Identifiers are also package directory names.
const MAX_ID_BYTES: usize = 128;
const MAX_SOURCES: usize = 16;
const MAX_INLINE_BYTES: usize = 2 * mandara_theme::templates::custom::MAX_TEMPLATE_BYTES;
/// `index_url` of a catalog served from the snapshot built into Mandara:
/// `builtin:<catalog>`. Nothing about it touches the network.
pub const BUILTIN_SCHEME: &str = "builtin:";
/// The two catalogs built into Mandara (`cargo xtask templates sync`).
pub const BUILTIN_COMMUNITY: &str = "builtin:community";
pub const BUILTIN_OFFICIAL: &str = "builtin:official";
/// The endpoints older versions fetched these catalogs from. They are only
/// recognised, so a saved config moves to the built-in catalogs
/// ([`AppThemesConfig::upgrade_sources`]); Mandara never contacts them.
pub const LEGACY_COMMUNITY_INDEX_URL: &str = "https://api.noctalia.dev/templates";
pub const LEGACY_COMMUNITY_FILES_URL: &str = "https://api.noctalia.dev/templates/{app}/{file}";
const LEGACY_COMMUNITY_PREFIX: &str = "https://api.noctalia.dev/";
const LEGACY_OFFICIAL_PREFIXES: [&str; 2] = [
    "https://raw.githubusercontent.com/noctalia-dev/noctalia/",
    "https://api.github.com/repos/noctalia-dev/noctalia/",
];

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id.bytes().all(|character| {
            character.is_ascii_alphanumeric() || character == b'-' || character == b'_'
        })
}

pub fn valid_approval(fingerprint: &str) -> bool {
    fingerprint.len() == 64 && fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A catalog is read when opened (from the built-in snapshot, or fetched
/// for an added HTTPS source); palette changes use installed files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogSource {
    pub id: String,
    pub name: String,
    pub kind: CatalogKind,
    pub index_url: String,
    #[serde(default)]
    pub files_url: String,
    #[serde(default)]
    pub directory_url: String,
}

impl CatalogSource {
    /// A catalog built into Mandara, named by its id in the snapshot.
    pub fn builtin(id: &str, name: &str, catalog: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: CatalogKind::Builtin,
            index_url: format!("{BUILTIN_SCHEME}{catalog}"),
            files_url: String::new(),
            directory_url: String::new(),
        }
    }

    /// The snapshot catalog a built-in source reads, `None` for a fetched one.
    pub fn builtin_catalog(&self) -> Option<&str> {
        (self.kind == CatalogKind::Builtin)
            .then(|| self.index_url.strip_prefix(BUILTIN_SCHEME))
            .flatten()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CatalogKind {
    Index,
    Manifest,
    /// Served from the snapshot built into Mandara; `index_url` is
    /// `builtin:<catalog>` and there are no file URLs.
    Builtin,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppThemesConfig {
    pub sources: Vec<CatalogSource>,
    /// Catalog ids are qualified by source (`community:bat`).
    pub enabled: Vec<String>,
    /// Consent is bound to the installed revision and its reviewed destinations.
    pub approved: BTreeMap<String, String>,
    pub user: BTreeMap<String, Template>,
    pub custom_colors: BTreeMap<String, CustomColor>,
    /// Template setup commands run only for an explicitly enabled entry.
    pub run_hooks: bool,
}

impl Default for AppThemesConfig {
    fn default() -> Self {
        Self {
            // Both ship inside Mandara: opening the catalog or installing
            // a template makes no network request.
            sources: vec![
                CatalogSource::builtin("community", "Community templates", "community"),
                CatalogSource::builtin("official", "Official templates", "official"),
            ],
            enabled: Vec::new(),
            approved: BTreeMap::new(),
            user: BTreeMap::new(),
            custom_colors: BTreeMap::new(),
            run_hooks: true,
        }
    }
}

impl AppThemesConfig {
    /// Record an explicit activation before any background work can finish.
    pub fn approve(&mut self, id: &str, fingerprint: &str) -> anyhow::Result<()> {
        anyhow::ensure!(id.split_once(':').is_some_and(|(source, app)| valid_id(source) && source != "user" && valid_id(app)) && valid_approval(fingerprint), "invalid app-template approval");
        anyhow::ensure!((self.approved.contains_key(id) || self.approved.len() < MAX_TEMPLATES)
            && (self.enabled.iter().any(|enabled| enabled == id) || self.enabled.len() < MAX_TEMPLATES), "too many app templates");
        self.approved.insert(id.into(), fingerprint.into());
        if !self.enabled.iter().any(|enabled| enabled == id) { self.enabled.push(id.into()); }
        Ok(())
    }

    /// Older versions fetched the community and official catalogs from
    /// their upstream servers. A saved source still pointing there reads
    /// the same catalog from the built-in snapshot instead, keeping its id
    /// and name (so enabled templates and approvals stay attached). Added
    /// sources elsewhere are left alone. Idempotent; returns whether
    /// anything changed.
    pub fn upgrade_sources(&mut self) -> bool {
        let mut changed = false;
        for source in &mut self.sources {
            if source.kind == CatalogKind::Builtin {
                continue;
            }
            let urls = [&source.index_url, &source.files_url, &source.directory_url];
            let catalog = if urls.iter().any(|url| url.starts_with(LEGACY_COMMUNITY_PREFIX)) {
                "community"
            } else if urls.iter().any(|url| LEGACY_OFFICIAL_PREFIXES.iter().any(|prefix| url.starts_with(prefix))) {
                "official"
            } else {
                continue;
            };
            *source = CatalogSource::builtin(&source.id, &source.name, catalog);
            changed = true;
        }
        changed
    }

    pub fn disable_catalog(&mut self, id: &str) {
        self.enabled.retain(|enabled| enabled != id);
        self.approved.remove(id);
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.sources.len() <= MAX_SOURCES,
            "too many app-template sources"
        );
        let sources: std::collections::BTreeSet<_> = self
            .sources
            .iter()
            .map(|source| source.id.as_str())
            .collect();
        anyhow::ensure!(
            sources.len() == self.sources.len()
                && sources.iter().all(|id| valid_id(id) && *id != "user"),
            "app-template source ids must be valid, unique and different from user"
        );
        anyhow::ensure!(
            self.enabled.len() <= MAX_TEMPLATES
                && self.user.len() <= MAX_TEMPLATES
                && self.custom_colors.len() <= MAX_TEMPLATES,
            "too many app templates or custom colors"
        );
        anyhow::ensure!(
            self.user.keys().all(|id| valid_id(id)),
            "invalid user template id"
        );
        let unique: std::collections::BTreeSet<_> =
            self.enabled.iter().map(String::as_str).collect();
        anyhow::ensure!(
            unique.len() == self.enabled.len()
                && self.enabled.iter().all(|id| id
                    .split_once(':')
                    .is_some_and(|(source, app)| valid_id(source) && valid_id(app))),
            "enabled app-template ids must be valid and unique"
        );
        anyhow::ensure!(self.approved.len() <= MAX_TEMPLATES && self.approved.iter().all(|(id, fingerprint)| {
            id.split_once(':').is_some_and(|(source, app)| valid_id(source) && valid_id(app))
                && valid_approval(fingerprint)
        }), "invalid app-template approval");
        for source in &self.sources {
            anyhow::ensure!(
                source.name.len() <= 256
                    && [&source.index_url, &source.files_url, &source.directory_url]
                        .iter()
                        .all(|url| url.len() <= 4096),
                "app-template source metadata is too large"
            );
            if source.kind == CatalogKind::Builtin {
                anyhow::ensure!(
                    source.builtin_catalog().is_some_and(valid_id)
                        && source.files_url.is_empty()
                        && source.directory_url.is_empty(),
                    "a built-in app-template catalog is named builtin:<catalog> and has no file URLs"
                );
                continue;
            }
            anyhow::ensure!(
                [&source.index_url, &source.files_url]
                    .iter()
                    .all(|url| url.starts_with("https://"))
                    && (source.directory_url.is_empty()
                        || source.directory_url.starts_with("https://")),
                "app-template catalogs must use HTTPS"
            );
        }
        for color in self.custom_colors.values() {
            color.validate()?;
        }
        let mut bytes = 0_usize;
        for template in self.user.values() {
            template.validate()?;
            bytes = bytes.saturating_add(template.text_bytes());
            anyhow::ensure!(
                bytes <= MAX_INLINE_BYTES,
                "app templates exceed their combined size limit"
            );
        }
        Ok(())
    }
    pub fn any_enabled(&self) -> bool {
        !self.enabled.is_empty() || self.user.values().any(|t| t.enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_approvals_activate_once_and_disabling_revokes_the_token() {
        let mut config = AppThemesConfig::default();
        let token = "a".repeat(64);
        for invalid in ["", "../outside:app", "user:app", "source:"] { assert!(config.approve(invalid, &token).is_err()); }
        assert!(config.approve("community:app", "bad token").is_err());
        assert!(!config.any_enabled() && config.approved.is_empty());
        config.approve("community:app", &token).unwrap();
        config.approve("community:app", &token).unwrap();
        assert_eq!(config.enabled, ["community:app"]);
        assert_eq!(config.approved["community:app"], token);
        config.validate().unwrap();
        config.disable_catalog("community:app");
        assert!(!config.any_enabled() && config.approved.is_empty());
        config.validate().unwrap();
    }

    #[test]
    fn catalogs_are_available_without_enabling_any_app_or_hook() {
        let config = AppThemesConfig::default();
        assert!(!config.any_enabled());
        assert!(config.run_hooks, "an explicitly enabled template can run its setup unless commands are switched off");
        config.validate().unwrap();
        let encoded = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<AppThemesConfig>(&encoded).unwrap(), config);
        let template: Template = toml::from_str(
            "enabled = true\ninput_path = 'app.css'\noutput_path = ['one.css', 'two.css']\n",
        )
        .unwrap();
        assert_eq!(template.output_path.iter().count(), 2);
    }

    /// The upstream template servers asked not to be relied on: nothing in
    /// a new config may point at them (or anywhere else on the network).
    #[test]
    fn default_catalogs_are_built_in_and_name_no_upstream_host() {
        let config = AppThemesConfig::default();
        let encoded = toml::to_string(&config).unwrap();
        for host in ["noctalia", "api.github.com", "githubusercontent", "https://", "http://"] {
            assert!(!encoded.contains(host), "the default config names {host}:\n{encoded}");
        }
        assert_eq!(
            config.sources.iter().map(|source| (source.id.as_str(), source.builtin_catalog())).collect::<Vec<_>>(),
            [("community", Some("community")), ("official", Some("official"))]
        );
    }

    #[test]
    fn saved_upstream_sources_move_to_the_built_in_catalogs() {
        // What older versions wrote for the two default sources, plus one
        // source the user added, which must stay as it is.
        let old = r#"
            enabled = ["community:bat", "official:kitty"]
            [approved]
            "community:bat" = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            [[sources]]
            id = "community"
            name = "Community templates"
            kind = "index"
            index_url = "https://api.noctalia.dev/templates"
            files_url = "https://api.noctalia.dev/templates/{app}/{file}"
            directory_url = ""
            [[sources]]
            id = "official"
            name = "My official"
            kind = "manifest"
            index_url = "https://raw.githubusercontent.com/noctalia-dev/noctalia/main/assets/templates/builtin.toml"
            files_url = "https://raw.githubusercontent.com/noctalia-dev/noctalia/main/assets/templates/{app}/{file}"
            directory_url = "https://api.github.com/repos/noctalia-dev/noctalia/contents/assets/templates/{app}"
            [[sources]]
            id = "mine"
            name = "Mine"
            kind = "index"
            index_url = "https://example.org/index.json"
            files_url = "https://example.org/{app}/{file}"
        "#;
        let mut config: AppThemesConfig = toml::from_str(old).unwrap();
        let custom = config.sources[2].clone();
        assert!(config.upgrade_sources());
        assert_eq!(config.sources[0], CatalogSource::builtin("community", "Community templates", "community"));
        assert_eq!(config.sources[1], CatalogSource::builtin("official", "My official", "official"));
        assert_eq!(config.sources[2], custom, "an added source keeps its own server");
        assert_eq!(config.enabled, ["community:bat", "official:kitty"], "enabled templates stay enabled");
        assert_eq!(config.approved.len(), 1, "approvals stay; a changed revision asks again on its own");
        config.validate().unwrap();
        assert!(!config.upgrade_sources(), "the upgrade is idempotent");
        let encoded = toml::to_string(&config).unwrap();
        assert!(!encoded.contains("noctalia"));
        assert_eq!(toml::from_str::<AppThemesConfig>(&encoded).unwrap(), config);
    }

    #[test]
    fn built_in_sources_have_no_urls_and_fetched_ones_use_https() {
        let mut config = AppThemesConfig::default();
        config.sources[0].files_url = "https://example.org/{app}/{file}".into();
        assert!(config.validate().is_err());
        config = AppThemesConfig::default();
        config.sources[0].index_url = "builtin:../outside".into();
        assert!(config.validate().is_err());
        config = AppThemesConfig::default();
        config.sources[0].kind = CatalogKind::Index;
        assert!(config.validate().is_err(), "builtin: is not an HTTPS URL");
        // A source written by hand without file URLs is still read.
        let source: CatalogSource = toml::from_str("id = 'extra'\nname = 'Extra'\nkind = 'builtin'\nindex_url = 'builtin:community'\n").unwrap();
        assert_eq!(source.builtin_catalog(), Some("community"));
    }

    #[test]
    fn sources_and_inline_templates_have_explicit_limits() {
        let mut config = AppThemesConfig::default();
        config.sources.push(config.sources[0].clone());
        assert!(config.validate().is_err());
        config = AppThemesConfig::default();
        config.user.insert(
            "large".into(),
            Template {
                content: Some(
                    "x".repeat(mandara_theme::templates::custom::MAX_TEMPLATE_BYTES + 1)
                        .into(),
                ),
                ..Default::default()
            },
        );
        assert!(config.validate().is_err());
    }
}
