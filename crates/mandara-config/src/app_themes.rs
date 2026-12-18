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
/// The endpoints older versions fetched the community catalog from. Mandara
/// never contacts them: see [`LEGACY_DEFAULTS`].
pub const LEGACY_COMMUNITY_INDEX_URL: &str = "https://api.noctalia.dev/templates";
pub const LEGACY_COMMUNITY_FILES_URL: &str = "https://api.noctalia.dev/templates/{app}/{file}";

/// One default catalog source exactly as older versions wrote it.
struct LegacyDefault {
    catalog: &'static str,
    kind: CatalogKind,
    index_url: &'static str,
    files_url: &'static str,
    directory_url: &'static str,
}

/// The two default sources, field for field, as every version before the
/// built-in catalogs saved them. The config file keeps this form for the
/// built-in catalogs, so an older Mandara (which can't read
/// `kind = "builtin"` and would drop the whole `[integrations.app_themes]`
/// table) still reads the file; this version reads exactly these sources as
/// the built-in catalogs and never fetches them. Anything else (pinned to
/// another commit, another server, one URL changed) stays a fetched source.
const LEGACY_DEFAULTS: [LegacyDefault; 2] = [
    LegacyDefault {
        catalog: "community",
        kind: CatalogKind::Index,
        index_url: LEGACY_COMMUNITY_INDEX_URL,
        files_url: LEGACY_COMMUNITY_FILES_URL,
        directory_url: "",
    },
    LegacyDefault {
        catalog: "official",
        kind: CatalogKind::Manifest,
        index_url: "https://raw.githubusercontent.com/noctalia-dev/noctalia/main/assets/templates/builtin.toml",
        files_url: "https://raw.githubusercontent.com/noctalia-dev/noctalia/main/assets/templates/{app}/{file}",
        directory_url: "https://api.github.com/repos/noctalia-dev/noctalia/contents/assets/templates/{app}",
    },
];

impl LegacyDefault {
    fn matches(&self, source: &SavedSource) -> bool {
        source.kind == self.kind
            && source.index_url == self.index_url
            && source.files_url == self.files_url
            && source.directory_url == self.directory_url
    }
}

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
///
/// Saved through [`SavedSource`]: the built-in community and official
/// catalogs are written in the form older versions wrote ([`LEGACY_DEFAULTS`]),
/// and exactly that form reads back as the built-in catalog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedSource", into = "SavedSource")]
pub struct CatalogSource {
    pub id: String,
    pub name: String,
    pub kind: CatalogKind,
    pub index_url: String,
    pub files_url: String,
    pub directory_url: String,
}

/// A catalog source's fields as a file holds them.
#[derive(Serialize, Deserialize)]
struct SavedSource {
    id: String,
    name: String,
    kind: CatalogKind,
    index_url: String,
    #[serde(default)]
    files_url: String,
    #[serde(default)]
    directory_url: String,
}

impl SavedSource {
    /// The fields as they are, built-in catalogs as `kind = "builtin"`.
    fn plain(source: CatalogSource) -> Self {
        let CatalogSource { id, name, kind, index_url, files_url, directory_url } = source;
        Self { id, name, kind, index_url, files_url, directory_url }
    }
}

impl From<SavedSource> for CatalogSource {
    fn from(saved: SavedSource) -> Self {
        if let Some(legacy) = LEGACY_DEFAULTS.iter().find(|legacy| legacy.matches(&saved)) {
            return Self::builtin(&saved.id, &saved.name, legacy.catalog);
        }
        let SavedSource { id, name, kind, index_url, files_url, directory_url } = saved;
        Self { id, name, kind, index_url, files_url, directory_url }
    }
}

impl From<CatalogSource> for SavedSource {
    fn from(source: CatalogSource) -> Self {
        let legacy = source
            .builtin_catalog()
            .and_then(|catalog| LEGACY_DEFAULTS.iter().find(|legacy| legacy.catalog == catalog));
        match legacy {
            Some(legacy) => Self {
                id: source.id,
                name: source.name,
                kind: legacy.kind,
                index_url: legacy.index_url.into(),
                files_url: legacy.files_url.into(),
                directory_url: legacy.directory_url.into(),
            },
            None => Self::plain(source),
        }
    }
}

/// `sources` as a TOML document for editing (Studio → Templates → Template
/// sources), with the built-in catalogs shown as what they are
/// (`kind = "builtin"`, `index_url = "builtin:<catalog>"`). Reading it back
/// as [`CatalogSource`]s accepts that form; the config file itself keeps
/// the form older versions read.
pub fn sources_document(sources: &[CatalogSource]) -> Result<String, toml::ser::Error> {
    #[derive(Serialize)]
    struct Document {
        sources: Vec<SavedSource>,
    }
    toml::to_string_pretty(&Document { sources: sources.iter().cloned().map(SavedSource::plain).collect() })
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
                // Only the shipped catalogs: each has the form older
                // versions read, so the file stays readable by them.
                anyhow::ensure!(
                    source.builtin_catalog().is_some_and(|catalog| LEGACY_DEFAULTS.iter().any(|legacy| legacy.catalog == catalog))
                        && source.files_url.is_empty()
                        && source.directory_url.is_empty(),
                    "a built-in app-template catalog is builtin:community or builtin:official and has no file URLs"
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

    /// What every version before the built-in catalogs wrote for the two
    /// default sources.
    const OLD_DEFAULT_SOURCES: &str = r#"
        [[sources]]
        id = "community"
        name = "Community templates"
        kind = "index"
        index_url = "https://api.noctalia.dev/templates"
        files_url = "https://api.noctalia.dev/templates/{app}/{file}"
        directory_url = ""
        [[sources]]
        id = "official"
        name = "Official templates"
        kind = "manifest"
        index_url = "https://raw.githubusercontent.com/noctalia-dev/noctalia/main/assets/templates/builtin.toml"
        files_url = "https://raw.githubusercontent.com/noctalia-dev/noctalia/main/assets/templates/{app}/{file}"
        directory_url = "https://api.github.com/repos/noctalia-dev/noctalia/contents/assets/templates/{app}"
    "#;

    /// `[integrations.app_themes]` as the versions before the built-in
    /// catalogs read it: two kinds only, so `kind = "builtin"` anywhere
    /// would make them drop the whole table.
    #[derive(Debug, PartialEq, Deserialize)]
    struct OldConfig {
        sources: Vec<OldSource>,
        #[serde(default)]
        enabled: Vec<String>,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct OldSource {
        id: String,
        name: String,
        kind: OldKind,
        index_url: String,
        files_url: String,
        #[serde(default)]
        directory_url: String,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(rename_all = "kebab-case")]
    enum OldKind {
        Index,
        Manifest,
    }

    /// The built-in catalogs read the snapshot and never the network, yet
    /// the file keeps exactly what older versions wrote, so going back to
    /// one keeps the user's catalogs, enabled templates and approvals.
    #[test]
    fn the_built_in_catalogs_are_saved_in_the_form_older_versions_read() {
        let mut config = AppThemesConfig::default();
        assert_eq!(
            config.sources.iter().map(|source| (source.id.as_str(), source.builtin_catalog())).collect::<Vec<_>>(),
            [("community", Some("community")), ("official", Some("official"))]
        );
        config.enabled.push("community:bat".into());
        let encoded = toml::to_string(&config).unwrap();
        assert!(!encoded.contains("\"builtin") && !encoded.contains("builtin:"), "an older version can't read kind = \"builtin\":\n{encoded}");
        let old: OldConfig = toml::from_str(&encoded).expect("an older version reads the saved table");
        assert_eq!(old.sources, toml::from_str::<OldConfig>(OLD_DEFAULT_SOURCES).unwrap().sources, "exactly the old defaults");
        assert_eq!(old.enabled, ["community:bat"]);
        assert_eq!(toml::from_str::<AppThemesConfig>(&encoded).unwrap(), config, "and it reads back as the built-in catalogs");
        // The whole config file, through the store's own serialization.
        let shell = crate::ShellConfig::default();
        let text = toml::to_string_pretty(&shell).unwrap();
        let file: toml::Table = toml::from_str(&text).unwrap();
        let table = file["integrations"]["app_themes"].clone();
        assert!(table.try_into::<OldConfig>().is_ok(), "the saved file's [integrations.app_themes] is readable by an older version");
    }

    #[test]
    fn saved_upstream_sources_move_to_the_built_in_catalogs() {
        // What older versions wrote for the two default sources (one renamed),
        // plus one source the user added, which must stay as it is.
        let old = format!(
            "enabled = [\"community:bat\", \"official:kitty\"]\n[approved]\n\"community:bat\" = \"{}\"\n{}\n[[sources]]\nid = \"mine\"\nname = \"Mine\"\nkind = \"index\"\nindex_url = \"https://example.org/index.json\"\nfiles_url = \"https://example.org/{{app}}/{{file}}\"\n",
            "a".repeat(64),
            OLD_DEFAULT_SOURCES.replace("name = \"Official templates\"", "name = \"My official\"")
        );
        let config: AppThemesConfig = toml::from_str(&old).unwrap();
        assert_eq!(config.sources[0], CatalogSource::builtin("community", "Community templates", "community"));
        assert_eq!(config.sources[1], CatalogSource::builtin("official", "My official", "official"));
        assert_eq!(config.sources[2].kind, CatalogKind::Index, "an added source keeps its own server");
        assert_eq!(config.sources[2].index_url, "https://example.org/index.json");
        assert_eq!(config.enabled, ["community:bat", "official:kitty"], "enabled templates stay enabled");
        assert_eq!(config.approved.len(), 1, "approvals stay; a changed revision asks again on its own");
        config.validate().unwrap();
        let encoded = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<AppThemesConfig>(&encoded).unwrap(), config, "saving and reading again changes nothing");
        assert_eq!(toml::from_str::<OldConfig>(&encoded).unwrap().sources[1].name, "My official");
    }

    /// Only the exact defaults read the snapshot: a source pinned to another
    /// commit, or with any URL of its own, is the user's choice and keeps
    /// downloading what it names.
    #[test]
    fn customized_upstream_sources_are_left_as_they_are() {
        let defaults = toml::from_str::<OldConfig>(OLD_DEFAULT_SOURCES).unwrap();
        let pinned = OLD_DEFAULT_SOURCES.replace("noctalia/main/", "noctalia/0123456789abcdef0123456789abcdef01234567/");
        let mixed_index = OLD_DEFAULT_SOURCES.replace("index_url = \"https://api.noctalia.dev/templates\"", "index_url = \"https://example.org/index.json\"");
        let own_directory = OLD_DEFAULT_SOURCES.replace("contents/assets/templates/{app}", "contents/assets/templates/{app}?ref=v4");
        let other_kind = OLD_DEFAULT_SOURCES.replacen("kind = \"index\"", "kind = \"manifest\"", 1);
        for (case, text, untouched) in [
            ("pinned", pinned, [false, true]),
            ("mixed", mixed_index, [true, false]),
            ("directory", own_directory, [false, true]),
            ("kind", other_kind, [true, false]),
        ] {
            let config: AppThemesConfig = toml::from_str(&text).unwrap();
            for (index, kept) in untouched.into_iter().enumerate() {
                let source = &config.sources[index];
                assert_eq!(source.builtin_catalog().is_none(), kept, "{case}: source {index}");
                if kept {
                    let original = &toml::from_str::<OldConfig>(&text).unwrap().sources[index];
                    assert_eq!((&source.index_url, &source.files_url, &source.directory_url), (&original.index_url, &original.files_url, &original.directory_url), "{case}");
                    assert_ne!(original, &defaults.sources[index], "{case}: the fixture differs from the default");
                }
            }
            let encoded = toml::to_string(&config).unwrap();
            assert_eq!(toml::from_str::<AppThemesConfig>(&encoded).unwrap(), config, "{case}: saved as it was");
        }
    }

    /// Studio's editor shows the built-in catalogs as what they are, and
    /// reads that back.
    #[test]
    fn the_sources_document_names_the_built_in_catalogs() {
        #[derive(Deserialize)]
        struct Document {
            sources: Vec<CatalogSource>,
        }
        let sources = AppThemesConfig::default().sources;
        let document = sources_document(&sources).unwrap();
        assert!(document.contains("kind = \"builtin\"") && document.contains("index_url = \"builtin:official\""), "{document}");
        assert!(!document.contains("https://"), "{document}");
        assert_eq!(toml::from_str::<Document>(&document).unwrap().sources, sources);
    }

    #[test]
    fn built_in_sources_have_no_urls_and_fetched_ones_use_https() {
        let mut config = AppThemesConfig::default();
        config.sources[0].files_url = "https://example.org/{app}/{file}".into();
        assert!(config.validate().is_err());
        config = AppThemesConfig::default();
        config.sources[0].index_url = "builtin:../outside".into();
        assert!(config.validate().is_err());
        // Only the shipped catalogs, which keep a form older versions read;
        // another folder of the built-in assets is no catalog.
        for catalog in ["assets", "comunity"] {
            config = AppThemesConfig::default();
            config.sources[0].index_url = format!("builtin:{catalog}");
            assert!(config.validate().is_err(), "builtin:{catalog}");
        }
        config = AppThemesConfig::default();
        config.sources.reverse();
        config.validate().unwrap();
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
