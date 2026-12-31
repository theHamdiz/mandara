//! Catalog discovery and immutable, lazy installation of selected templates.

mod files;
mod apps;

use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use mandara_config::app_themes::{CatalogKind, CatalogSource};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::manifest::{MAX_APPS, Manifest, valid_id};

/// Bound discovery and downloads independently of remote Content-Length.
const MAX_CATALOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PACKAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_FILES: usize = 256;
const REQUEST_TIMEOUT_SECONDS: u64 = 30;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(REQUEST_TIMEOUT_SECONDS);
const MANIFEST_FILE: &str = "template.toml";
const INSTALLED_FILE: &str = "installed.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    #[serde(default)]
    pub md5: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub mode: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub source: String,
    pub name: String,
    /// Product names covered by a shared template, supplied by Mandara.
    #[serde(default)]
    pub aliases: Vec<String>,
    pub category: String,
    pub documentation_url: String,
    /// The files a fetched index lists. A built-in template names none here
    /// (it is unpacked whole), and an empty list isn't written out: it read
    /// as a template with nothing in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
    /// Manifest catalogs supply a selected slice of their shared manifest;
    /// the others keep it in the package, so there is none to write out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Manifest>,
    pub folder: String,
}

impl Entry {
    pub fn qualified_id(&self) -> String {
        format!("{}:{}", self.source, self.id)
    }
}

#[derive(Deserialize)]
struct Cached {
    source: CatalogSource,
    entries: Vec<Entry>,
}
#[derive(Serialize)]
struct CacheRef<'a> {
    source: &'a CatalogSource,
    entries: Vec<serde_json::Value>,
}

/// `entries` as an older Mandara reads them: it needs every entry's `files`,
/// and drops the whole listing without one.
fn stored(entries: &[Entry]) -> Result<Vec<serde_json::Value>> {
    entries
        .iter()
        .map(|entry| {
            let mut value = serde_json::to_value(entry)?;
            if let Some(fields) = value.as_object_mut() {
                fields.entry("files").or_insert_with(|| serde_json::Value::Array(Vec::new()));
            }
            Ok(value)
        })
        .collect()
}

fn same_source(a: &CatalogSource, b: &CatalogSource) -> bool {
    a.id == b.id
        && a.kind == b.kind
        && a.index_url == b.index_url
        && a.files_url == b.files_url
        && a.directory_url == b.directory_url
}

pub trait Transport {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>>;
    /// Whether the caller gave up. Installing checks it between steps that
    /// make no request too (the built-in catalogs make none) and once more
    /// before it publishes a revision.
    fn cancelled(&self) -> bool {
        false
    }
}

fn running(transport: &impl Transport) -> Result<()> {
    ensure!(!transport.cancelled(), "catalog request was cancelled");
    Ok(())
}

pub struct Http(ureq::Agent);
impl Default for Http {
    fn default() -> Self {
        Self(
            mandara_install::http::config_builder()
                .https_only(true)
                .timeout_global(Some(REQUEST_TIMEOUT))
                .build()
                .into(),
        )
    }
}
impl Transport for Http {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        crate::offline::check().map_err(anyhow::Error::msg)?;
        crate::theme_pkg::require_https(url).map_err(anyhow::Error::msg)?;
        let mut response = self
            .0
            .get(url)
            .header(
                "User-Agent",
                concat!("mandara-shell/", env!("CARGO_PKG_VERSION")),
            )
            .call()?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .reader()
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

fn source_dir(root: &Path, source: &CatalogSource) -> Result<PathBuf> {
    ensure!(valid_id(&source.id), "invalid catalog source id");
    Ok(root.join(&source.id))
}

pub fn list(source: &CatalogSource, root: &Path, refresh: bool) -> Result<Vec<Entry>> {
    list_with(source, root, refresh, &Http::default())
}

pub fn list_with(
    source: &CatalogSource,
    root: &Path,
    refresh: bool,
    transport: &impl Transport,
) -> Result<Vec<Entry>> {
    let directory = source_dir(root, source)?;
    let path = directory.join("catalog.json");
    if source.kind == CatalogKind::Builtin {
        // Read from the binary every time (nothing to refresh or cache); a
        // list fetched by an older version is stale now.
        let _ = std::fs::remove_file(&path);
        let mut entries = builtin(source)?;
        apps::annotate(source, &mut entries);
        return Ok(entries);
    }
    if !refresh && let Ok(file) = std::fs::File::open(&path) {
        let mut bytes = Vec::new();
        file.take(MAX_CATALOG_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_CATALOG_BYTES,
            "cached catalog is too large"
        );
        if let Ok(mut cached) = serde_json::from_slice::<Cached>(&bytes)
            && same_source(&cached.source, source)
        {
            validate_entries(source, &cached.entries)?;
            apps::annotate(source, &mut cached.entries);
            return Ok(cached.entries);
        }
    }
    let bytes = transport.get(&source.index_url, MAX_CATALOG_BYTES)?;
    let mut entries = decode(source, &bytes)?;
    apps::annotate(source, &mut entries);
    std::fs::create_dir_all(&directory)?;
    mandara_config::store::write_atomic(
        &path,
        &serde_json::to_vec(&CacheRef {
            source,
            entries: stored(&entries)?,
        })?,
    )?;
    Ok(entries)
}

fn decode(source: &CatalogSource, bytes: &[u8]) -> Result<Vec<Entry>> {
    let entries = match source.kind {
        CatalogKind::Index => {
            #[derive(Deserialize)]
            struct Listing {
                name: String,
                #[serde(default)]
                category: String,
                files: Vec<File>,
            }
            let list: Vec<Listing> = serde_json::from_slice(bytes)?;
            list.into_iter()
                .map(|app| Entry {
                    id: app.name.clone(),
                    source: source.id.clone(),
                    name: app.name.clone(),
                    aliases: Vec::new(),
                    folder: app.name,
                    category: app.category,
                    documentation_url: String::new(),
                    files: app.files,
                    manifest: None,
                })
                .collect::<Vec<_>>()
        }
        CatalogKind::Manifest => manifest_entries(source, std::str::from_utf8(bytes)?)?,
        CatalogKind::Builtin => anyhow::bail!("built-in catalogs are not downloaded"),
    };
    validate_entries(source, &entries)?;
    Ok(entries)
}

/// The built-in snapshot's catalog for `source`: the official one from its
/// shared manifest, the community one from its folders.
fn builtin(source: &CatalogSource) -> Result<Vec<Entry>> {
    builtin_from(&super::bundle::open()?, source)
}

fn builtin_from(bundle: &super::bundle::Bundle<'_>, source: &CatalogSource) -> Result<Vec<Entry>> {
    let catalog = super::bundle::catalog(bundle, source)?;
    let entries = match super::bundle::document(bundle, catalog)? {
        Some(document) => {
            let mut entries = manifest_entries(source, &document)?;
            // An app whose folder the snapshot left out could be reviewed
            // but never installed: it isn't listed. Apps sharing a bundled
            // folder (GTK 3 and 4) all stay.
            entries.retain(|entry| catalog.package(&entry.folder).is_some());
            entries
        }
        None => catalog
            .packages
            .iter()
            .map(|package| Entry {
                id: package.folder.into(),
                source: source.id.clone(),
                name: if package.name.is_empty() { package.folder } else { package.name }.into(),
                aliases: Vec::new(),
                category: package.category.into(),
                documentation_url: String::new(),
                files: Vec::new(),
                manifest: None,
                folder: package.folder.into(),
            })
            .collect(),
    };
    validate_entries(source, &entries)?;
    Ok(entries)
}

/// One entry per `[catalog.<id>]` of a shared manifest, each with its own
/// slice of the manifest's templates ([`Manifest::apps`]).
fn manifest_entries(source: &CatalogSource, text: &str) -> Result<Vec<Entry>> {
    Ok(Manifest::parse(text)?
        .apps()
        .map(|app| Entry {
            id: app.id,
            source: source.id.clone(),
            name: app.metadata.name,
            aliases: Vec::new(),
            category: app.metadata.category,
            documentation_url: app.metadata.documentation_url,
            files: Vec::new(),
            manifest: Some(app.manifest),
            folder: app.folder,
        })
        .collect())
}

fn validate_entries(source: &CatalogSource, entries: &[Entry]) -> Result<()> {
    ensure!(
        entries.len() <= MAX_APPS,
        "catalog has more than {MAX_APPS} apps"
    );
    let mut ids = std::collections::BTreeSet::new();
    for entry in entries {
        apps::validate(&entry.aliases)?;
        ensure!(
            entry.source == source.id && ids.insert(&entry.id),
            "duplicate app or incorrect source in catalog"
        );
        ensure!(
            valid_id(&entry.id) && valid_id(&entry.folder),
            "invalid app directory in catalog"
        );
        validate_files(&entry.files)?;
    }
    Ok(())
}

fn safe_file(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}
fn validate_files(files: &[File]) -> Result<()> {
    ensure!(files.len() <= MAX_FILES, "theme package has too many files");
    let names: std::collections::BTreeSet<_> =
        files.iter().map(|file| file.name.as_str()).collect();
    ensure!(
        names.len() == files.len(),
        "duplicate file in theme package"
    );
    ensure!(
        files.iter().all(|f| safe_file(&f.name)),
        "unsafe path in theme package"
    );
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Installed {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub category: String,
    #[serde(skip)]
    pub(super) lease: Option<std::sync::Arc<std::fs::File>>,
}

/// Install on an explicit selection. Theme changes never fetch the network.
pub fn install(source: &CatalogSource, entry: &Entry, root: &Path) -> Result<Installed> {
    install_with(source, entry, root, &Http::default())
}

/// Puts back a template switched on in the config whose files are not here
/// (`None` when they are, or when this version has no such template): a config written by hand or carried over from
/// another machine names templates this one never unpacked. Only the
/// catalogs built into Mandara, so a theme change still never uses the
/// network.
pub fn restore(source: &CatalogSource, app: &str, root: &Path, cancel: &AtomicBool) -> Result<Option<Installed>> {
    ensure!(valid_id(&source.id) && valid_id(app), "invalid theme id");
    if source.kind != CatalogKind::Builtin || super::file_io::present(&root.join(&source.id).join(app).join(INSTALLED_FILE))? {
        return Ok(None);
    }
    let Some(entry) = builtin(source)?.into_iter().find(|entry| entry.id == app) else { return Ok(None) };
    install_with(source, &entry, root, &Offline(cancel)).map(Some)
}

/// The transport of [`restore`]: it fetches nothing.
struct Offline<'a>(&'a AtomicBool);
impl Transport for Offline<'_> {
    fn get(&self, _: &str, _: u64) -> Result<Vec<u8>> {
        anyhow::bail!("built-in catalogs are not downloaded")
    }

    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

pub fn installed(root: &Path, qualified: &str) -> Result<Installed> {
    let (source, app) = qualified
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("theme id needs a source"))?;
    ensure!(valid_id(source) && valid_id(app), "invalid theme id");
    let directory = root.join(source).join(app);
    let _guard = lock(&directory)?;
    let file = std::fs::File::open(directory.join(INSTALLED_FILE))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "installed theme metadata is too large"
    );
    let mut package: Installed = serde_json::from_slice(&bytes)?;
    let revision = package
        .root
        .strip_prefix(&directory)
        .ok()
        .and_then(|path| path.to_str())
        .unwrap_or_default();
    ensure!(
        revision.len() == 64
            && revision.bytes().all(|c| c.is_ascii_hexdigit())
            && package.root.is_dir(),
        "installed theme has an invalid revision directory"
    );
    Manifest::parse(&toml::to_string(&package.manifest)?)?;
    package.lease = Some(lease(&package.root)?);
    Ok(package)
}

pub fn install_with(
    source: &CatalogSource,
    entry: &Entry,
    root: &Path,
    transport: &impl Transport,
) -> Result<Installed> {
    install_from(super::bundle::open, source, entry, root, transport)
}

/// [`install_with`], reading built-in templates and the Firefox assets from
/// the bundle `bundle` opens (only when the install needs it).
fn install_from<'a>(
    bundle: impl Fn() -> Result<super::bundle::Bundle<'a>>,
    source: &CatalogSource,
    entry: &Entry,
    root: &Path,
    transport: &impl Transport,
) -> Result<Installed> {
    ensure!(
        entry.source == source.id && valid_id(&entry.id) && valid_id(&entry.folder),
        "catalog entry belongs to another source"
    );
    let directory = source_dir(root, source)?.join(&entry.id);
    std::fs::create_dir_all(&directory)?;
    let scratch = tempfile::Builder::new()
        .prefix("download-")
        .tempdir_in(&directory)?;
    // Shared-manifest catalogs keep each template in its folder, which the
    // manifest's input paths name.
    let mut package = Package {
        base: if entry.manifest.is_some() {
            scratch.path().join(&entry.folder)
        } else {
            scratch.path().to_path_buf()
        },
        total: 0,
        hash: Sha256::new(),
    };
    if source.kind == CatalogKind::Builtin {
        running(transport)?;
        let bundle = bundle()?;
        let catalog = super::bundle::catalog(&bundle, source)?;
        let folder = catalog
            .package(&entry.folder)
            .ok_or_else(|| anyhow::anyhow!("this version of Mandara has no built-in template {}", entry.folder))?;
        ensure!(folder.file_count() <= MAX_FILES, "theme package has too many files");
        // Unpacked once, written and dropped: nothing stays in memory.
        let unpacked = super::bundle::unpack(&bundle, folder)?;
        for (name, mode, bytes) in unpacked.files().filter(|(name, _, _)| !screenshot(name)) {
            running(transport)?;
            ensure!(safe_file(name), "unsafe path in theme package");
            package.put(name, bytes, Some(u32::from(mode)))?;
        }
    } else {
        let mut files = entry.files.clone();
        if source.kind == CatalogKind::Manifest {
            files = files::list(source, &entry.folder, transport)?;
        }
        validate_files(&files)?;
        for file in files.iter().filter(|f| f.kind != "dir" && !screenshot(&f.name)) {
            let bytes = transport.get(
                &source
                    .files_url
                    .replace("{app}", &entry.folder)
                    .replace("{file}", &file.name),
                MAX_FILE_BYTES,
            )?;
            verify(file, &bytes)?;
            package.put(&file.name, &bytes, u32::from_str_radix(&file.mode, 8).ok())?;
        }
    }
    let mut manifest = match &entry.manifest {
        Some(manifest) => manifest.clone(),
        None => Manifest::parse(
            &std::fs::read_to_string(scratch.path().join(MANIFEST_FILE))
                .context("theme package has no manifest")?,
        )?,
    };
    super::compat::adapt(&entry.id, &mut manifest);
    ensure!(
        !manifest.templates.is_empty(),
        "theme package has no entries"
    );
    if manifest
        .templates
        .values()
        .any(|template| template.post_action == "firefox-theme")
    {
        // Browser CSS is installed with the selected package from the copy
        // built into Mandara, never fetched by a palette change or a
        // connected extension. The order is the revision's.
        let assets_bundle = bundle()?;
        let assets = super::bundle::firefox_assets(&assets_bundle)?;
        package.base = scratch.path().join(".mandara/firefox");
        for name in FIREFOX_FILES {
            let bytes = assets
                .get(name)
                .ok_or_else(|| anyhow::anyhow!("the built-in Firefox theme has no {name}"))?;
            package.put(name, bytes, None)?;
        }
    }
    let mut hash = package.hash;
    hash.update(serde_json::to_vec(&manifest)?);
    let revision = format!("{:x}", hash.finalize());
    let destination = directory.join(&revision);
    // The last point a cancelled install leaves no trace: the scratch
    // folder goes with it, and the installed revision stays as it was.
    running(transport)?;
    let _guard = lock(&directory)?;
    if !destination.exists() {
        std::fs::rename(scratch.path(), &destination)?;
    }
    let installed = Installed {
        lease: Some(lease(&destination)?),
        root: destination,
        manifest,
        category: entry.category.clone(),
    };
    mandara_config::store::write_atomic(
        &directory.join(INSTALLED_FILE),
        &serde_json::to_vec(&installed)?,
    )?;
    Ok(installed)
}

/// The browser CSS and licence the Firefox template installs, in the order
/// they enter its revision.
const FIREFOX_FILES: [&str; 3] = ["userChrome.css", "userContent.css", "LICENSE"];

/// Screenshots are documentation, never installed.
fn screenshot(name: &str) -> bool {
    name.to_ascii_lowercase().contains("screenshot")
}

/// A package being written to its scratch folder; every file also enters
/// the revision hash (name, then bytes) and the size limit.
struct Package {
    base: PathBuf,
    total: usize,
    hash: Sha256,
}

impl Package {
    fn put(&mut self, name: &str, bytes: &[u8], mode: Option<u32>) -> Result<()> {
        self.total += bytes.len();
        ensure!(
            self.total <= MAX_PACKAGE_BYTES,
            "theme package exceeds {MAX_PACKAGE_BYTES} bytes"
        );
        self.hash.update(name.as_bytes());
        self.hash.update(bytes);
        let path = self.base.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        if let Some(mode) = mode {
            std::fs::set_permissions(
                &path,
                std::fs::Permissions::from_mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 }),
            )?;
        }
        Ok(())
    }
}

fn lock(directory: &Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(directory)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join(".catalog.lock"))?;
    file.lock()?;
    Ok(file)
}

fn lease(directory: &Path) -> Result<std::sync::Arc<std::fs::File>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join(".lease"))?;
    file.lock_shared()?;
    Ok(std::sync::Arc::new(file))
}

/// Keep the current package, any running job and the revisions needed by undo.
pub fn prune(root: &Path, qualified: &str, protected: &[PathBuf]) -> Result<()> {
    let current = installed(root, qualified)?;
    let directory = current
        .root
        .parent()
        .ok_or_else(|| anyhow::anyhow!("package has no parent"))?;
    let _guard = lock(directory)?;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !entry.file_type()?.is_dir()
            || name.len() != 64
            || !name.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            continue;
        }
        let path = entry.path();
        if path == current.root || protected.iter().any(|base| base.starts_with(&path)) {
            continue;
        }
        let in_use = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.join(".lease"))?;
        match in_use.try_lock() {
            Ok(()) => std::fs::remove_dir_all(path)?,
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn verify(file: &File, bytes: &[u8]) -> Result<()> {
    if !file.md5.is_empty() {
        ensure!(
            format!("{:x}", md5::Md5::digest(bytes)).eq_ignore_ascii_case(&file.md5),
            "{} changed since the catalog was loaded; refresh it and try again",
            file.name
        );
    }
    if !file.sha.is_empty() {
        let mut hash = sha1::Sha1::new();
        hash.update(format!("blob {}\0", bytes.len()).as_bytes());
        hash.update(bytes);
        ensure!(
            format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&file.sha),
            "{} changed since the catalog was loaded; refresh it and try again",
            file.name
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fixture {
        calls: Cell<usize>,
    }
    impl Transport for Fixture {
        fn get(&self, url: &str, _: u64) -> Result<Vec<u8>> {
            self.calls.set(self.calls.get() + 1);
            Ok(match url {
                "https://example.invalid/index" => br#"[{"name":"editor","category":"editor","files":[{"name":"template.toml"},{"name":"theme.css"}]}]"#.to_vec(),
                "https://example.invalid/editor/template.toml" => {
                    b"[catalog.editor]\nname = 'Editor'\n[templates.editor]\ninput_path = 'theme.css'\noutput_path = '~/editor/theme.css'\n".to_vec()
                }
                "https://example.invalid/editor/theme.css" => b"color: {{ colors.primary.default.hex }};".to_vec(),
                _ => anyhow::bail!("unexpected request {url}"),
            })
        }
    }
    pub(super) fn source() -> CatalogSource {
        CatalogSource {
            id: "demo".into(),
            name: "Demo".into(),
            kind: CatalogKind::Index,
            index_url: "https://example.invalid/index".into(),
            files_url: "https://example.invalid/{app}/{file}".into(),
            directory_url: String::new(),
        }
    }

    #[test]
    fn discovery_is_cached_and_installation_is_explicit_and_immutable() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture {
            calls: Cell::new(0),
        };
        let apps = list_with(&source(), dir.path(), false, &fixture).unwrap();
        assert_eq!(fixture.calls.get(), 1);
        assert!(!dir.path().join("demo/editor").exists());
        list_with(&source(), dir.path(), false, &fixture).unwrap();
        assert_eq!(fixture.calls.get(), 1);
        let first = install_with(&source(), &apps[0], dir.path(), &fixture).unwrap();
        assert!(first.root.join("theme.css").is_file());
        assert_eq!(
            installed(dir.path(), "demo:editor").unwrap().root,
            first.root
        );
        let second = install_with(&source(), &apps[0], dir.path(), &fixture).unwrap();
        assert_eq!(second.root, first.root);
    }

    /// The built-in catalogs never ask the transport for anything.
    struct Offline;
    impl Transport for Offline {
        fn get(&self, url: &str, _: u64) -> Result<Vec<u8>> {
            panic!("a built-in catalog made a network request: {url}")
        }
    }

    fn defaults() -> Vec<CatalogSource> {
        mandara_config::app_themes::AppThemesConfig::default().sources
    }

    /// The official manifest of [`snapshot`]: two apps sharing a folder.
    const OFFICIAL: &str = "[catalog.gtk3]\nname = 'GTK 3'\n[catalog.gtk4]\nname = 'GTK 4'\n\
        [templates.gtk3]\ninput_path = 'gtk/gtk3.css'\noutput_path = '~/.config/gtk-3.0/mandara.css'\n\
        [templates.gtk4]\ninput_path = 'gtk/gtk4.css'\noutput_path = '~/.config/gtk-4.0/mandara.css'\n";

    /// A snapshot laid out like the shipped one, with templates of its own.
    /// Each release refreshes the shipped snapshot from upstream, so tests
    /// of what a template does never name an upstream template.
    fn snapshot() -> Vec<u8> {
        super::super::bundle::tests::build(&[
            (
                "community",
                None,
                &[
                    (
                        "browser",
                        "Browser",
                        "browser",
                        &[
                            ("colors.json", 0o644, b"{\"bg\": \"{{ colors.surface.default.hex }}\"}\n"),
                            ("template.toml", 0o644, b"[templates.browser]\ninput_path = 'colors.json'\noutput_path = '~/.cache/browser/colors.json'\npost_action = 'firefox-theme'\n"),
                        ],
                    ),
                    (
                        "term",
                        "Term",
                        "terminal",
                        &[
                            ("apply.sh", 0o755, b"#!/bin/sh\n"),
                            ("colors.conf", 0o644, b"bg = {{ colors.surface.default.hex }}\n"),
                            ("template.toml", 0o644, b"[templates.term]\ninput_path = 'colors.conf'\noutput_path = '~/.config/term/mandara.conf'\n"),
                        ],
                    ),
                ],
            ),
            ("official", Some(OFFICIAL), &[("gtk", "", "", &[("gtk3.css", 0o644, b"a {}\n"), ("gtk4.css", 0o644, b"b {}\n")])]),
            (
                super::super::bundle::ASSETS_CATALOG,
                None,
                &[(super::super::bundle::FIREFOX_ASSETS, "", "", &[("userChrome.css", 0o644, b"#nav-bar {}\n"), ("userContent.css", 0o644, b"body {}\n"), ("LICENSE", 0o644, b"MIT License\n")])],
            ),
        ])
    }

    fn parsed(bytes: &[u8]) -> super::super::bundle::Bundle<'_> {
        super::super::bundle::Bundle::parse(bytes).unwrap()
    }

    /// The listed entry `id` of `source` in `bytes`.
    fn entry(bytes: &[u8], source: &CatalogSource, id: &str) -> Entry {
        builtin_from(&parsed(bytes), source).unwrap().into_iter().find(|entry| entry.id == id).unwrap()
    }

    #[test]
    fn the_default_catalogs_list_from_the_binary_without_a_request() {
        let dir = tempfile::tempdir().unwrap();
        // A list an older version fetched and cached is dropped.
        std::fs::create_dir_all(dir.path().join("community")).unwrap();
        std::fs::write(dir.path().join("community/catalog.json"), "{}").unwrap();
        let sources = defaults();
        let community = list_with(&sources[0], dir.path(), false, &Offline).unwrap();
        assert!(!dir.path().join("community/catalog.json").exists());
        assert!(!community.is_empty() && community.iter().all(|entry| entry.source == "community" && entry.manifest.is_none()));
        let official = list_with(&sources[1], dir.path(), true, &Offline).unwrap();
        assert!(!official.is_empty() && official.iter().all(|entry| entry.source == "official" && entry.manifest.is_some()));
        // What a listed entry holds, on a snapshot of known content.
        let bytes = snapshot();
        let term = entry(&bytes, &sources[0], "term");
        assert_eq!((term.folder.as_str(), term.name.as_str(), term.category.as_str(), term.qualified_id().as_str()), ("term", "Term", "terminal", "community:term"));
        let gtk = entry(&bytes, &sources[1], "gtk3");
        assert_eq!((gtk.folder.as_str(), gtk.name.as_str()), ("gtk", "GTK 3"), "official templates live in their manifest's folder");
        assert!(gtk.manifest.is_some());
    }

    #[test]
    fn a_listed_built_in_template_never_looks_empty() {
        let dir = tempfile::tempdir().unwrap();
        let listed = list_with(&defaults()[0], dir.path(), false, &Offline).unwrap();
        let json = serde_json::to_value(&listed[0]).unwrap();
        let on_disk = stored(&listed[..1]).unwrap();
        assert_eq!(on_disk[0]["files"], serde_json::json!([]), "older versions need the field");
        assert!(json.get("files").is_none() && json.get("manifest").is_none(), "{json}");
        let read: Entry = serde_json::from_value(json).unwrap();
        assert!(read.files.is_empty() && read.manifest.is_none());
    }

    #[test]
    fn a_missing_built_in_template_is_put_back_and_nothing_else_is() {
        let dir = tempfile::tempdir().unwrap();
        let (go, stop) = (AtomicBool::new(false), AtomicBool::new(true));
        let community = &defaults()[0];
        assert!(restore(community, "fcitx5", dir.path(), &stop).is_err(), "a cancelled job installs nothing");
        assert!(!dir.path().join("community/fcitx5").join(INSTALLED_FILE).exists());
        let restored = restore(community, "fcitx5", dir.path(), &go).unwrap().expect("it was missing");
        assert_eq!(installed(dir.path(), "community:fcitx5").unwrap().root, restored.root);
        assert!(restore(community, "fcitx5", dir.path(), &go).unwrap().is_none(), "installed: left as it is");
        assert!(restore(community, "no-such-app", dir.path(), &go).unwrap().is_none(), "not in this version: it needs a review");
        assert!(restore(community, "../escape", dir.path(), &go).is_err());
        let fetched = CatalogSource { id: "mine".into(), kind: CatalogKind::Index, ..community.clone() };
        assert!(restore(&fetched, "term", dir.path(), &go).unwrap().is_none(), "a fetched catalog is never contacted");
    }

    #[test]
    fn built_in_templates_install_without_a_request_and_keep_their_revision() {
        let dir = tempfile::tempdir().unwrap();
        let sources = defaults();
        let bytes = snapshot();
        let open = || Ok(parsed(&bytes));
        let term = entry(&bytes, &sources[0], "term");
        let installed = install_from(open, &sources[0], &term, dir.path(), &Offline).unwrap();
        assert!(installed.root.join("template.toml").is_file());
        let script = installed.root.join("apply.sh");
        assert_eq!(std::fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755, "setup scripts stay executable");
        assert_eq!(std::fs::metadata(installed.root.join("colors.conf")).unwrap().permissions().mode() & 0o777, 0o644);
        assert!(!installed.manifest.templates.is_empty());
        // The same snapshot is the same revision: approvals stay valid.
        let again = install_from(open, &sources[0], &term, dir.path(), &Offline).unwrap();
        assert_eq!(again.root, installed.root);
        let gtk = entry(&bytes, &sources[1], "gtk4");
        let installed = install_from(open, &sources[1], &gtk, dir.path(), &Offline).unwrap();
        let input = &installed.manifest.templates.values().next().unwrap().input_path;
        assert_eq!(input, Path::new("gtk/gtk4.css"));
        assert!(installed.root.join(input).is_file(), "{} resolves inside the package", input.display());
    }

    /// The committed snapshot as the shell reads it: every official app its
    /// manifest names is listed (none was left out), and every community
    /// template's own manifest parses, so each listed template installs.
    #[test]
    fn the_shipped_catalogs_list_only_templates_that_install() {
        let bundle = super::super::bundle::open().unwrap();
        let official = bundle.catalog("official").unwrap();
        let document = super::super::bundle::document(&bundle, official).unwrap().unwrap();
        let named = Manifest::parse(&document).unwrap().apps().count();
        let listed = builtin_from(&bundle, &defaults()[1]).unwrap();
        assert_eq!(listed.len(), named, "every official app has its folder");
        let community = bundle.catalog("community").unwrap();
        assert!(community.packages.len() <= MAX_APPS);
        for package in &community.packages {
            let unpacked = super::super::bundle::unpack(&bundle, package).unwrap();
            let manifest = unpacked.get(MANIFEST_FILE).unwrap_or_else(|| panic!("{} has no {MANIFEST_FILE}", package.folder));
            Manifest::parse(std::str::from_utf8(manifest).unwrap()).unwrap_or_else(|error| panic!("{}: {error:#}", package.folder));
        }
    }

    /// A snapshot whose builder left a folder out (too large, too many
    /// files) must not list the official apps living there: they could be
    /// reviewed but never installed. Apps sharing a bundled folder stay.
    #[test]
    fn official_apps_whose_folder_is_not_bundled_are_not_listed() {
        let document = "[catalog.gtk3]\nname = 'GTK 3'\n[catalog.gtk4]\nname = 'GTK 4'\n[catalog.term]\nname = 'Term'\n[catalog.gone]\nname = 'Gone'\n\
            [templates.gtk3]\ninput_path = 'gtk/gtk3.css'\noutput_path = '~/.config/gtk-3.0/mandara.css'\n\
            [templates.gtk4]\ninput_path = 'gtk/gtk4.css'\noutput_path = '~/.config/gtk-4.0/mandara.css'\n\
            [templates.term]\ninput_path = 'term/term.conf'\noutput_path = '~/.config/term/mandara.conf'\n\
            [templates.gone]\ninput_path = 'gone/gone.conf'\noutput_path = '~/.config/gone/mandara.conf'\n";
        let bytes = super::super::bundle::tests::build(&[(
            "official",
            Some(document),
            &[
                ("gtk", "", "", &[("gtk3.css", 0o644, b"a {}\n"), ("gtk4.css", 0o644, b"b {}\n")]),
                ("term", "", "", &[("term.conf", 0o644, b"bg = 1\n")]),
            ],
        )]);
        let bundle = super::super::bundle::Bundle::parse(&bytes).unwrap();
        let source = CatalogSource::builtin("official", "Official templates", "official");
        let listed = builtin_from(&bundle, &source).unwrap();
        assert_eq!(listed.iter().map(|entry| (entry.id.as_str(), entry.folder.as_str())).collect::<Vec<_>>(), [("gtk3", "gtk"), ("gtk4", "gtk"), ("term", "term")]);
        // Everything listed resolves to a bundled folder.
        let catalog = bundle.catalog("official").unwrap();
        assert!(listed.iter().all(|entry| catalog.package(&entry.folder).is_some()));
    }

    /// Cancels at its `at`-th check (counting from zero); never requests.
    struct CancelAt {
        checks: Cell<usize>,
        at: usize,
    }
    impl Transport for CancelAt {
        fn get(&self, url: &str, _: u64) -> Result<Vec<u8>> {
            panic!("a built-in catalog made a network request: {url}")
        }
        fn cancelled(&self) -> bool {
            let check = self.checks.get();
            self.checks.set(check + 1);
            check >= self.at
        }
    }

    /// Installing from the snapshot makes no request, so the cancellation a
    /// request used to check is checked on its own: before unpacking, per
    /// file and before the revision is published. A cancelled install
    /// leaves no revision and no `installed.json` behind.
    #[test]
    fn a_cancelled_built_in_install_publishes_nothing() {
        let sources = defaults();
        let bytes = snapshot();
        let open = || Ok(parsed(&bytes));
        let term = entry(&bytes, &sources[0], "term");
        let complete = CancelAt { checks: Cell::new(0), at: usize::MAX };
        let dir = tempfile::tempdir().unwrap();
        install_from(open, &sources[0], &term, dir.path(), &complete).unwrap();
        let checks = complete.checks.get();
        assert!(checks >= 5, "{checks} checks: before unpacking, per file (three), before publishing");
        for at in 0..checks {
            let dir = tempfile::tempdir().unwrap();
            let error = install_from(open, &sources[0], &term, dir.path(), &CancelAt { checks: Cell::new(0), at }).unwrap_err();
            assert!(error.to_string().contains("cancelled"), "{at}: {error:#}");
            assert!(installed(dir.path(), "community:term").is_err(), "{at}: nothing was published");
            let left: Vec<_> = std::fs::read_dir(dir.path().join("community/term")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            assert!(left.iter().all(|name| name.len() != 64 && !name.to_string_lossy().starts_with("download-")), "{at}: {left:?}");
        }
    }

    #[test]
    fn the_firefox_template_installs_the_built_in_browser_css() {
        let dir = tempfile::tempdir().unwrap();
        let sources = defaults();
        let bytes = snapshot();
        let browser = entry(&bytes, &sources[0], "browser");
        let installed = install_from(|| Ok(parsed(&bytes)), &sources[0], &browser, dir.path(), &Offline).unwrap();
        assert!(installed.manifest.templates.values().any(|template| template.post_action == "firefox-theme"));
        for (name, text) in FIREFOX_FILES.into_iter().zip(["#nav-bar {}\n", "body {}\n", "MIT License\n"]) {
            assert_eq!(std::fs::read_to_string(installed.root.join(".mandara/firefox").join(name)).unwrap(), text, "{name}");
        }
        // A template without the action gets no browser files.
        let term = entry(&bytes, &sources[0], "term");
        let installed = install_from(|| Ok(parsed(&bytes)), &sources[0], &term, dir.path(), &Offline).unwrap();
        assert!(!installed.root.join(".mandara").exists());
    }

    #[test]
    fn catalog_cache_tracks_fetch_settings_without_refetching_a_display_name_change() {
        let source = source();
        let mut renamed = source.clone();
        renamed.name = "Renamed".into();
        assert!(same_source(&source, &renamed));
        renamed.files_url.push_str("?changed");
        assert!(!same_source(&source, &renamed));
    }

    #[test]
    fn pruning_keeps_active_and_undo_revisions_until_their_owners_release_them() {
        crate::test_process::isolated("app_themes::catalog::tests::revision_lease_fixture");
    }

    #[test]
    #[ignore = "the parent checks lease lifetime without descriptors inherited by unrelated child processes"]
    fn revision_lease_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture {
            calls: Cell::new(0),
        };
        let apps = list_with(&source(), dir.path(), false, &fixture).unwrap();
        let current = install_with(&source(), &apps[0], dir.path(), &fixture).unwrap();
        let old = current.root.parent().unwrap().join("a".repeat(64));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("undo.sh"), "saved undo").unwrap();
        let active = lease(&old).unwrap();
        prune(dir.path(), "demo:editor", &[]).unwrap();
        assert!(old.exists());
        drop(active);
        prune(dir.path(), "demo:editor", std::slice::from_ref(&old)).unwrap();
        assert!(old.exists());
        prune(dir.path(), "demo:editor", &[]).unwrap();
        assert!(!old.exists() && current.root.exists());
    }

    #[test]
    fn advertised_checksums_detect_changed_files_before_installation() {
        let mut file = File {
            name: "theme.css".into(),
            md5: "5d41402abc4b2a76b9719d911017c592".into(),
            sha: "b6fc4c620b67d95f953a5c1c1230aaab5db5a1b0".into(),
            ..Default::default()
        };
        verify(&file, b"hello").unwrap();
        assert!(verify(&file, b"different").is_err());
        file.md5.clear();
        assert!(verify(&file, b"different").is_err());
    }

    #[test]
    fn remote_paths_cannot_escape_the_package_directory() {
        for path in ["../outside", "/absolute", "a/../../outside", ""] {
            assert!(!safe_file(path));
        }
        assert!(safe_file("theme/colors.css"));
        let bad = br#"[{"name":"editor","files":[{"name":"../../outside"}]}]"#;
        assert!(decode(&source(), bad).is_err());
    }
}
