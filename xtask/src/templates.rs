//! `cargo xtask templates sync [--check | --pinned] [--keep-on-failure]`:
//! the app templates built into Mandara (Studio → Templates).
//!
//! `sync` downloads the community catalog (every template folder of
//! `noctalia-dev/community-templates`) and the official one
//! (`assets/templates/**` of `noctalia-dev/noctalia`, plus the browser CSS
//! the Firefox template installs and the MIT licence) as tarballs of their
//! current commits, straight from GitHub's git hosting, and writes
//! `crates/mandara-services/data/app-templates/`:
//!
//! - `bundle.bin`: the snapshot, one zstd frame per template folder behind
//!   a small index (the layout is `mandara-services`'
//!   `app_themes/bundle/format.rs`, included below so both sides agree);
//! - `SOURCES.toml`: where each catalog came from (repository and commit),
//!   its counts and sizes, and its licence notice;
//! - `LICENSE-official`: the official templates' MIT licence, verbatim.
//!
//! The output depends only on the two commits: files and folders are
//! sorted, nothing records a time, and the compression level is fixed, so
//! syncing the same commits again writes the same bytes. Files a template
//! can't use are left out: screenshots (the installer skipped them too)
//! and preview images no file of the template mentions.
//!
//! - `--pinned` rebuilds from the commits `SOURCES.toml` records instead of
//!   the newest ones (a reproducibility check: nothing should change).
//! - `--check` downloads nothing but the branch heads: it checks the
//!   committed bundle against its checksums, reads every frame (the
//!   official manifest included) the way the shell does, and reports
//!   whether upstream moved since (exit status 1 when it did).
//! - `--keep-on-failure` turns a failed download, or a snapshot that
//!   can't be built or written, into a warning and keeps the committed
//!   snapshot: releases refresh the snapshot with it (`cargo xtask bump
//!   --refresh-templates`) and must never fail because GitHub is
//!   unreachable or upstream broke. A licence that is no longer MIT still
//!   stops it.
//!
//! A single template that can't be bundled (a `template.toml` the shell's
//! own reader refuses, too many files, a file or folder too large, a name
//! too long) is left out with a warning; the others are kept. The official
//! manifest the bundle carries lists only apps whose folder was bundled.
//! Before anything is written, the bundle is read back the way the shell
//! reads it ([`verify`]): a snapshot it would refuse is never kept.
//!
//! Builds never touch the network: the shell embeds whatever is committed.

#[path = "../../crates/mandara-services/src/app_themes/bundle/format.rs"]
mod format;
/// The shell's own template-manifest reader: a snapshot is checked the way
/// the shell reads it, so a release never ships a catalog it refuses.
#[path = "../../crates/mandara-services/src/app_themes/manifest.rs"]
#[expect(dead_code, reason = "the shell's whole manifest module; the sync uses its reader, not its user-template entry points")]
mod manifest;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{Result, flag, root};
use format::{Bundle, CatalogSpec, FileEntry, Frame, PackageSpec};
use manifest::{MAX_APPS, Manifest, valid_id};

/// Where the snapshot lives, relative to the workspace root.
pub const OUT_DIR: &str = "crates/mandara-services/data/app-templates";
const BUNDLE_FILE: &str = "bundle.bin";
const SOURCES_FILE: &str = "SOURCES.toml";
const LICENSE_FILE: &str = "LICENSE-official";
/// zstd's strongest regular level: the bundle is written once per release
/// and read many times, and unpacking speed barely depends on the level.
const LEVEL: i32 = 19;
/// A repository tarball larger than this is not a template catalog.
const MAX_TARBALL_BYTES: u64 = 512 << 20;
/// One template file larger than this is not a template.
const MAX_FILE_BYTES: u64 = 8 << 20;
/// The ref listing of a repository (a few kilobytes in practice).
const MAX_REFS_BYTES: u64 = 4 << 20;
const TIMEOUT_SECONDS: u64 = 300;
/// Image files kept only when another file of their template names them.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico"];
const USER_AGENT: &str = concat!("mandara-xtask/", env!("CARGO_PKG_VERSION"));

/// One upstream repository the snapshot reads.
#[derive(Clone, Copy)]
struct Upstream {
    catalog: &'static str,
    repository: &'static str,
    branch: &'static str,
}

const COMMUNITY: Upstream = Upstream { catalog: "community", repository: "noctalia-dev/community-templates", branch: "main" };
const OFFICIAL: Upstream = Upstream { catalog: "official", repository: "noctalia-dev/noctalia", branch: "main" };
/// Shared assets from the official repository, not offered as templates.
const ASSETS: &str = "assets";
const FIREFOX: &str = "firefox";
const OFFICIAL_TEMPLATES: &str = "assets/templates/";
const OFFICIAL_DOCUMENT: &str = "builtin.toml";
/// The browser CSS (`assets/firefox_theme/css/…`) and the licence, under
/// the names the installer writes.
const FIREFOX_FILES: &[(&str, &str)] = &[
    ("assets/firefox_theme/css/userChrome.css", "userChrome.css"),
    ("assets/firefox_theme/css/userContent.css", "userContent.css"),
    ("LICENSE", "LICENSE"),
];

/// A regular file of a repository at one commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoFile {
    pub path: String,
    pub executable: bool,
    pub bytes: Vec<u8>,
}

/// The files of one repository the snapshot needs, at one commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub commit: String,
    pub files: Vec<RepoFile>,
    /// Paths of files too large for a template, not read: their folders
    /// are left out whole rather than bundled without them.
    pub rejected: Vec<String>,
}

/// The files `read_tarball` keeps, and the paths it refused as too large.
pub struct Tarball {
    pub files: Vec<RepoFile>,
    pub rejected: Vec<String>,
}

/// What a sync writes.
#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    pub bundle: Vec<u8>,
    pub sources: String,
    pub license: Vec<u8>,
}

pub fn templates(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("sync") => sync(&args[1..]),
        _ => Err("usage: cargo xtask templates sync [--check | --pinned] [--keep-on-failure]".into()),
    }
}

fn sync(args: &[String]) -> Result<()> {
    let dir = root().join(OUT_DIR);
    if flag(args, "--check") {
        return check(&dir, flag(args, "--keep-on-failure"));
    }
    let pinned = if flag(args, "--pinned") { Some(recorded(&dir)?) } else { None };
    let fetched = (|| -> Result<(Snapshot, Snapshot)> {
        let agent = agent();
        let commit = |upstream: &Upstream| match &pinned {
            Some(commits) => commits.get(upstream.catalog).cloned().ok_or_else(|| format!("{SOURCES_FILE} records no {} commit", upstream.catalog)),
            None => head(&agent, upstream),
        };
        let community = download(&agent, &COMMUNITY, &commit(&COMMUNITY)?, wanted_community)?;
        let official = download(&agent, &OFFICIAL, &commit(&OFFICIAL)?, wanted_official)?;
        Ok((community, official))
    })();
    let keep_on_failure = flag(args, "--keep-on-failure");
    let (community, official) = match fetched {
        Ok(snapshots) => snapshots,
        Err(error) if keep_on_failure => {
            warn(&format!("could not download the app templates, keeping the committed snapshot: {error}"));
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let Some((output, changed)) = refresh(&dir, &community, &official, keep_on_failure)? else {
        return Ok(());
    };
    let bundle = Bundle::parse(&output.bundle)?;
    for catalog in &bundle.catalogs {
        println!("{:<10} {} {:>4} folders", catalog.id, catalog.commit, catalog.packages.len());
    }
    println!(
        "{}: {} bytes, {}",
        Path::new(OUT_DIR).join(BUNDLE_FILE).display(),
        output.bundle.len(),
        if changed { "updated" } else { "unchanged" }
    );
    Ok(())
}

/// Builds the snapshot from two downloads and writes it to `dir`, returning
/// it and whether anything changed. A licence that is no longer MIT always
/// stops the sync. With `keep_on_failure`, any other failure to build or
/// write it is a warning that keeps the committed snapshot (`None`), like a
/// failed download: a release never fails because upstream broke. A write
/// that failed and couldn't put the committed files back is an error even
/// then: that snapshot is no longer whole.
fn refresh(dir: &Path, community: &Snapshot, official: &Snapshot, keep_on_failure: bool) -> Result<Option<(Output, bool)>> {
    refresh_with(dir, community, official, keep_on_failure, write)
}

fn refresh_with(
    dir: &Path,
    community: &Snapshot,
    official: &Snapshot,
    keep_on_failure: bool,
    write: impl FnOnce(&Path, &Output) -> std::result::Result<bool, WriteFailed>,
) -> Result<Option<(Output, bool)>> {
    licence(official)?;
    let output = match build(community, official) {
        Ok(output) => output,
        Err(error) if keep_on_failure => {
            warn(&format!("could not build the app templates, keeping the committed snapshot: {error}"));
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    match write(dir, &output) {
        Ok(changed) => Ok(Some((output, changed))),
        Err(failed) if keep_on_failure && failed.restored => {
            warn(&format!("could not write the app templates, keeping the committed snapshot: {}", failed.message));
            Ok(None)
        }
        Err(failed) => Err(failed.message),
    }
}

/// The official templates' licence, which must still be MIT.
fn licence(official: &Snapshot) -> Result<Vec<u8>> {
    let license = official.files.iter().find(|file| file.path == "LICENSE").map(|file| file.bytes.clone()).unwrap_or_default();
    if !String::from_utf8_lossy(&license).contains("MIT License") {
        return Err("the official templates' LICENSE is no longer the MIT licence; review it before bundling".into());
    }
    Ok(license)
}

/// The committed bundle is intact, reads as the shell reads it and matches
/// `SOURCES.toml`; reports whether upstream moved since.
fn check(dir: &Path, keep_on_failure: bool) -> Result<()> {
    let recorded = committed(dir)?;
    let agent = agent();
    let mut moved = Vec::new();
    for upstream in [COMMUNITY, OFFICIAL] {
        let current = match head(&agent, &upstream) {
            Ok(current) => current,
            Err(error) if keep_on_failure => {
                warn(&format!("could not reach {}: {error}", upstream.repository));
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let bundled = recorded.get(upstream.catalog).map(String::as_str).unwrap_or_default();
        if current == bundled {
            println!("{:<10} up to date at {current}", upstream.catalog);
        } else {
            println!("{:<10} moved: {bundled} → {current}", upstream.catalog);
            moved.push(upstream.catalog);
        }
    }
    if moved.is_empty() {
        Ok(())
    } else {
        Err(format!("upstream moved ({}); run `cargo xtask templates sync`", moved.join(", ")))
    }
}

/// Checks the committed snapshot without the network: every frame
/// (packages and the official manifest) unpacks and reads as the shell
/// reads it ([`verify`]), and `SOURCES.toml` records the commits the bundle
/// does. Returns those commits.
fn committed(dir: &Path) -> Result<BTreeMap<String, String>> {
    let bytes = std::fs::read(dir.join(BUNDLE_FILE)).map_err(|e| format!("{BUNDLE_FILE}: {e}"))?;
    let bundle = verify(&bytes)?;
    let recorded = recorded(dir)?;
    for (id, commit) in &recorded {
        if bundle.catalog(id).map(|catalog| catalog.commit) != Some(commit.as_str()) {
            return Err(format!("{SOURCES_FILE} and {BUNDLE_FILE} disagree about the {id} commit"));
        }
    }
    Ok(recorded)
}

fn warn(message: &str) {
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        println!("::warning title=App templates::{message}");
    } else {
        eprintln!("warning: {message}");
    }
}

/// The commits `SOURCES.toml` records, by catalog.
fn recorded(dir: &Path) -> Result<BTreeMap<String, String>> {
    #[derive(serde::Deserialize)]
    struct Sources {
        catalog: Vec<Recorded>,
    }
    #[derive(serde::Deserialize)]
    struct Recorded {
        id: String,
        commit: String,
    }
    let text = std::fs::read_to_string(dir.join(SOURCES_FILE)).map_err(|e| format!("{SOURCES_FILE}: {e}"))?;
    let sources: Sources = toml::from_str(&text).map_err(|e| format!("{SOURCES_FILE}: {e}"))?;
    Ok(sources.catalog.into_iter().map(|catalog| (catalog.id, catalog.commit)).collect())
}

#[expect(deprecated, reason = "as in `mandara_install::http::crypto`")]
fn agent() -> ureq::Agent {
    use ureq::tls::TlsConfig;
    // `ureq` has no encryption library of its own; see `mandara_install::http`.
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().unversioned_rustls_crypto_provider(provider).build())
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(TIMEOUT_SECONDS)))
        .build()
        .into()
}

fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<impl Read> {
    let response = agent.get(url).header("User-Agent", USER_AGENT).call().map_err(|e| format!("{url}: {e}"))?;
    Ok(response.into_body().into_with_config().limit(limit).reader())
}

/// The commit a branch points at, from git's own ref advertisement (no
/// API call, so no rate limit and no token).
fn head(agent: &ureq::Agent, upstream: &Upstream) -> Result<String> {
    let url = format!("https://github.com/{}.git/info/refs?service=git-upload-pack", upstream.repository);
    let mut text = String::new();
    get(agent, &url, MAX_REFS_BYTES)?.read_to_string(&mut text).map_err(|e| format!("{url}: {e}"))?;
    branch_commit(&text, upstream.branch).ok_or_else(|| format!("{} has no branch {}", upstream.repository, upstream.branch))
}

/// Finds `refs/heads/<branch>` in a smart-HTTP ref advertisement.
fn branch_commit(advertisement: &str, branch: &str) -> Option<String> {
    let wanted = format!("refs/heads/{branch}");
    advertisement.split('\n').find_map(|line| {
        // A pkt-line: four hex digits of length, then "<sha> <ref>", with
        // capabilities after a NUL on the first ref.
        let line = line.get(4..)?;
        let (commit, name) = line.split_once(' ')?;
        let name = name.split('\0').next()?;
        (name == wanted && commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())).then(|| commit.to_string())
    })
}

fn download(agent: &ureq::Agent, upstream: &Upstream, commit: &str, wanted: fn(&str) -> bool) -> Result<Snapshot> {
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{}: {commit} is not a commit", upstream.repository));
    }
    let url = format!("https://codeload.github.com/{}/tar.gz/{commit}", upstream.repository);
    eprintln!("downloading {url}");
    let Tarball { files, rejected } = read_tarball(get(agent, &url, MAX_TARBALL_BYTES)?, wanted)?;
    Ok(Snapshot { commit: commit.to_string(), files, rejected })
}

/// The regular files of a repository tarball whose path (below its one
/// top-level folder) `wanted` accepts, sorted by path. A file larger than a
/// template file can be is not read but recorded in `rejected`: one such
/// file costs at most its own template ([`build`] leaves its folder out,
/// or only the file when it is an image no template uses).
pub fn read_tarball(reader: impl Read, wanted: fn(&str) -> bool) -> Result<Tarball> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    let mut files = Vec::new();
    let mut rejected = Vec::new();
    for entry in archive.entries().map_err(|e| format!("tarball: {e}"))? {
        let mut entry = entry.map_err(|e| format!("tarball: {e}"))?;
        if entry.header().entry_type() != tar::EntryType::Regular {
            continue;
        }
        let path = entry.path().map_err(|e| format!("tarball: {e}"))?.to_string_lossy().into_owned();
        let Some((_, path)) = path.split_once('/') else { continue };
        if !wanted(path) {
            continue;
        }
        if entry.size() > MAX_FILE_BYTES {
            rejected.push(path.to_string());
            continue;
        }
        let executable = entry.header().mode().map_err(|e| format!("{path}: {e}"))? & 0o111 != 0;
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes).map_err(|e| format!("{path}: {e}"))?;
        files.push(RepoFile { path: path.to_string(), executable, bytes });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    rejected.sort();
    Ok(Tarball { files, rejected })
}

/// Whether the shell leaves a template's file out on install: its path
/// inside the template folder mentions a screenshot (the shell's own rule,
/// `catalog::screenshot`), so it isn't bundled either.
fn screenshot(inside: &str) -> bool {
    inside.to_ascii_lowercase().contains("screenshot")
}

/// A file inside a template folder (not the repository's own files).
fn wanted_community(path: &str) -> bool {
    path.split_once('/').is_some_and(|(folder, inside)| !folder.starts_with('.') && !screenshot(inside))
}

fn wanted_official(path: &str) -> bool {
    path.strip_prefix(OFFICIAL_TEMPLATES).is_some_and(|rest| !screenshot(rest.split_once('/').map_or(rest, |(_, inside)| inside))) || FIREFOX_FILES.iter().any(|(from, _)| *from == path)
}

/// A template folder on its way into the bundle.
struct Folder<'a> {
    folder: &'a str,
    name: String,
    category: String,
    /// Path inside the folder, executable bit, bytes.
    files: Vec<(&'a str, bool, &'a [u8])>,
}

fn image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Whether a file of `files` other than an image or a Markdown page names
/// `file` (by its file name): a template uses it.
fn used(files: &[(&str, bool, &[u8])], file: &str) -> bool {
    let base = file.rsplit('/').next().unwrap_or(file);
    files.iter().any(|(other, _, bytes)| !image(other) && !other.to_ascii_lowercase().ends_with(".md") && bytes.windows(base.len()).any(|window| window == base.as_bytes()))
}

/// Drops images no other file of the folder names (README pictures).
fn drop_unused_images(files: &mut Vec<(&str, bool, &[u8])>) {
    let keep: Vec<bool> = files.iter().map(|(name, _, _)| !image(name) || used(files, name)).collect();
    let mut keep = keep.into_iter();
    files.retain(|_| keep.next().unwrap_or(true));
}

/// `[catalog.<folder>]`'s display name and category in `template.toml`.
fn catalog_metadata(folder: &str, manifest: &[u8]) -> Result<(String, String)> {
    let text = std::str::from_utf8(manifest).map_err(|_| format!("{folder}/template.toml is not UTF-8"))?;
    let table: toml::Table = text.parse().map_err(|e| format!("{folder}/template.toml: {e}"))?;
    let entry = table.get("catalog").and_then(|catalog| catalog.get(folder));
    let field = |key: &str| entry.and_then(|entry| entry.get(key)).and_then(toml::Value::as_str).unwrap_or_default().trim().to_string();
    let name = field("name");
    Ok((if name.is_empty() { folder.to_string() } else { name }, field("category")))
}

/// Groups `files` (paths below `prefix`) into folders, sorted by folder.
fn folders<'a>(files: &'a [RepoFile], prefix: &str) -> BTreeMap<&'a str, Vec<(&'a str, bool, &'a [u8])>> {
    let mut out: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for file in files {
        if let Some((folder, name)) = file.path.strip_prefix(prefix).and_then(|path| path.split_once('/')) {
            out.entry(folder).or_default().push((name, file.executable, file.bytes.as_slice()));
        }
    }
    out
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    zstd::bulk::compress(bytes, LEVEL).map_err(|e| format!("zstd: {e}"))
}

/// Unpacks a frame the way the shell does (`bundle::inflate`: ruzstd, at
/// most one byte past the recorded length), so a frame only the reference
/// decoder accepts fails here and not on a user's machine.
fn inflate(compressed: &[u8], unpacked: u32) -> Result<Vec<u8>> {
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(compressed).map_err(|e| format!("zstd: {e}"))?;
    let mut bytes = Vec::with_capacity(unpacked as usize);
    (&mut decoder).take(u64::from(unpacked) + 1).read_to_end(&mut bytes).map_err(|e| format!("zstd: {e}"))?;
    if bytes.len() != unpacked as usize {
        return Err("a bundle frame has the wrong length".into());
    }
    Ok(bytes)
}

/// Statistics for `SOURCES.toml`.
#[derive(Default)]
struct Counts {
    packages: usize,
    files: usize,
    bytes: usize,
    packed: usize,
}

/// Builds the bundle, `SOURCES.toml` and the licence from two snapshots.
///
/// The result is read back the way the shell reads it ([`verify`]) before
/// it is returned: a snapshot the shell would refuse is an error, never a
/// release.
pub fn build(community: &Snapshot, official: &Snapshot) -> Result<Output> {
    let mut data = Vec::new();
    // Checked before anything is appended, so a refused frame leaves the
    // data as it was and its folder can be skipped.
    let mut frame = |bytes: &[u8], counts: &mut Counts| -> Result<Frame> {
        let unpacked = frame_size(bytes)?;
        let packed = compress(bytes)?;
        let frame = Frame {
            offset: u32::try_from(data.len()).map_err(|_| "bundle too large")?,
            len: u32::try_from(packed.len()).map_err(|_| "frame too large")?,
            unpacked,
        };
        counts.bytes += bytes.len();
        counts.packed += packed.len();
        data.extend_from_slice(&packed);
        Ok(frame)
    };
    let mut community_counts = Counts::default();
    let mut packages = Vec::new();
    for (folder, mut files) in folders(&community.files, "") {
        if !valid_id(folder) {
            warn(&format!("skipping community/{folder}: not a template id"));
            continue;
        }
        if let Some(path) = rejected_file(community, "", folder, &files) {
            warn(&format!("skipping community/{folder}: {path} is larger than a template file can be"));
            continue;
        }
        let Some((_, _, manifest)) = files.iter().find(|(name, _, _)| *name == "template.toml") else {
            warn(&format!("skipping community/{folder}: no template.toml"));
            continue;
        };
        // One broken template never costs the others theirs. Its manifest
        // must be one the shell installs.
        let packed = catalog_metadata(folder, manifest).and_then(|(name, category)| {
            shell_manifest(&format!("{folder}/template.toml"), manifest)?;
            drop_unused_images(&mut files);
            package(Folder { folder, name, category, files }, &mut frame, &mut community_counts)
        });
        match packed {
            Ok(package) => packages.push(package),
            Err(error) => warn(&format!("skipping community/{folder}: {error}")),
        }
    }
    community_counts.packages = packages.len();
    community_counts.files = packages.iter().map(|p: &Owned| p.files.len()).sum();

    let mut official_counts = Counts::default();
    let document = official
        .files
        .iter()
        .find(|file| file.path == format!("{OFFICIAL_TEMPLATES}{OFFICIAL_DOCUMENT}"))
        .ok_or_else(|| format!("{}{OFFICIAL_DOCUMENT} is missing", OFFICIAL_TEMPLATES))?;
    // Which folders can be bundled is settled before anything is packed
    // (the manifest's frame comes first, and it lists only those).
    let mut bundled = Vec::new();
    for (folder, mut files) in folders(&official.files, OFFICIAL_TEMPLATES) {
        if !valid_id(folder) {
            warn(&format!("skipping official/{folder}: not a template id"));
            continue;
        }
        if let Some(path) = rejected_file(official, OFFICIAL_TEMPLATES, folder, &files) {
            warn(&format!("skipping official/{folder}: {path} is larger than a template file can be"));
            continue;
        }
        drop_unused_images(&mut files);
        let mut fits = |bytes: &[u8], _: &mut Counts| frame_size(bytes).map(|unpacked| Frame { unpacked, ..Frame::default() });
        match package(Folder { folder, name: String::new(), category: String::new(), files: files.clone() }, &mut fits, &mut Counts::default()) {
            Ok(_) => bundled.push((folder, files)),
            Err(error) => warn(&format!("skipping official/{folder}: {error}")),
        }
    }
    // The shared manifest lists only what was bundled: an app whose folder
    // was left out could be reviewed but never installed.
    let document = official_document(&document.bytes, |folder| bundled.iter().any(|(name, _)| *name == folder))?;
    let document_frame = frame(document.as_bytes(), &mut official_counts)?;
    let mut official_packages = Vec::with_capacity(bundled.len());
    for (folder, files) in bundled {
        official_packages.push(package(Folder { folder, name: String::new(), category: String::new(), files }, &mut frame, &mut official_counts).map_err(|error| format!("official/{folder}: {error}"))?);
    }
    official_counts.packages = official_packages.len();
    official_counts.files = official_packages.iter().map(|p| p.files.len()).sum::<usize>() + 1;

    let mut assets_counts = Counts::default();
    let mut firefox = Vec::new();
    for (from, name) in FIREFOX_FILES {
        let file = official.files.iter().find(|file| file.path == *from).ok_or_else(|| format!("{from} is missing"))?;
        firefox.push((*name, file.executable, file.bytes.as_slice()));
    }
    firefox.sort_by(|a, b| a.0.cmp(b.0));
    let firefox = package(Folder { folder: FIREFOX, name: String::new(), category: String::new(), files: firefox }, &mut frame, &mut assets_counts)?;
    assets_counts.packages = 1;
    assets_counts.files = firefox.files.len();
    let license = licence(official)?;
    for (id, packages) in [(COMMUNITY.catalog, &packages), (OFFICIAL.catalog, &official_packages)] {
        if packages.len() > format::MAX_PACKAGES {
            return Err(format!("the {id} catalog has more than {} templates", format::MAX_PACKAGES));
        }
    }

    let specs = [
        catalog_spec(COMMUNITY.catalog, COMMUNITY.repository, &community.commit, None, &packages),
        catalog_spec(OFFICIAL.catalog, OFFICIAL.repository, &official.commit, Some(document_frame), &official_packages),
        catalog_spec(ASSETS, OFFICIAL.repository, &official.commit, None, std::slice::from_ref(&firefox)),
    ];
    let bundle = format::encode(&specs, &data)?;
    verify(&bundle)?;
    let sources = sources_toml(&[
        (COMMUNITY.catalog, COMMUNITY.repository, "", &community.commit, &community_counts),
        (OFFICIAL.catalog, OFFICIAL.repository, OFFICIAL_TEMPLATES.trim_end_matches('/'), &official.commit, &official_counts),
        (ASSETS, OFFICIAL.repository, "assets/firefox_theme/css", &official.commit, &assets_counts),
    ]);
    Ok(Output { bundle, sources, license })
}

/// The unpacked length of a frame of `bytes`, if a package may be that large.
fn frame_size(bytes: &[u8]) -> Result<u32> {
    u32::try_from(bytes.len()).ok().filter(|len| *len <= format::MAX_UNPACKED_BYTES).ok_or_else(|| "larger than a template folder can be".to_string())
}

/// A file of `folder` (below `prefix`) too large to read that the folder
/// needs. An image no other file of `files` (the folder's) names is a README
/// picture [`drop_unused_images`] would leave out anyway: it is left out
/// instead of costing the folder.
fn rejected_file<'a>(snapshot: &'a Snapshot, prefix: &str, folder: &str, files: &[(&str, bool, &[u8])]) -> Option<&'a str> {
    snapshot.rejected.iter().map(String::as_str).find(|path| {
        path.strip_prefix(prefix)
            .and_then(|path| path.split_once('/'))
            .is_some_and(|(name, inside)| name == folder && (!image(inside) || used(files, inside)))
    })
}

/// `bytes` read by the shell's own manifest reader, as installing reads it.
fn shell_manifest(name: &str, bytes: &[u8]) -> Result<Manifest> {
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{name} is not UTF-8"))?;
    Manifest::parse(text).map_err(|error| format!("{name}: {error:#}"))
}

/// The official manifest as the bundle carries it: upstream's text, minus
/// every app the shell couldn't install (its folder wasn't bundled, or its
/// id or folder isn't a directory name) and the templates only those apps
/// used. Nothing else of the text changes; when nothing is left out it is
/// upstream's, byte for byte. A manifest the shell refuses, before or
/// after, fails the build.
fn official_document(bytes: &[u8], bundled: impl Fn(&str) -> bool) -> Result<String> {
    let name = format!("{OFFICIAL_TEMPLATES}{OFFICIAL_DOCUMENT}");
    let manifest = shell_manifest(&name, bytes)?;
    let (kept, dropped): (Vec<_>, Vec<_>) = manifest.apps().partition(|app| app.valid() && bundled(&app.folder));
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{name} is not UTF-8"))?;
    if dropped.is_empty() {
        return Ok(text.to_string());
    }
    let used: std::collections::BTreeSet<&str> = kept.iter().flat_map(|app| app.manifest.templates.keys().map(String::as_str)).collect();
    let mut document: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{name}: {e}"))?;
    for app in &dropped {
        let why = if app.valid() { "isn't bundled" } else { "is not a template id" };
        warn(&format!("leaving official/{} out of the catalog: its folder {} {why}", app.id, app.folder));
        if let Some(catalog) = document.get_mut("catalog").and_then(toml_edit::Item::as_table_like_mut) {
            catalog.remove(&app.id);
        }
        if let Some(templates) = document.get_mut("templates").and_then(toml_edit::Item::as_table_like_mut) {
            for key in app.manifest.templates.keys().filter(|key| !used.contains(key.as_str())) {
                templates.remove(key);
            }
        }
    }
    let text = document.to_string();
    let left = shell_manifest(&name, text.as_bytes())?;
    if !left.apps().map(|app| app.id).eq(kept.into_iter().map(|app| app.id)) {
        return Err(format!("{name}: leaving out what wasn't bundled changed the other apps"));
    }
    Ok(text)
}

/// Reads a bundle the way the shell does, failing on anything it would
/// refuse: every frame unpacks to files matching their checksums; a
/// catalog's shared manifest parses with the shell's reader and every app
/// it lists lives in a bundled folder; a catalog of folders (the community
/// one) has a manifest the shell installs in each; every listed id is a
/// directory name and no catalog lists more than the shell takes; the
/// Firefox assets are there.
fn verify(bytes: &[u8]) -> Result<Bundle<'_>> {
    let bundle = Bundle::parse(bytes)?;
    for catalog in &bundle.catalogs {
        let listed = catalog.document.is_none() && catalog.id != ASSETS;
        for package in &catalog.packages {
            let raw = inflate(bundle.frame(package.frame), package.frame.unpacked)?;
            if package.files().count() != package.file_count() {
                return Err(format!("{}/{} has a damaged file list", catalog.id, package.folder));
            }
            let mut manifest = None;
            for file in package.files() {
                let bytes = &raw[file.offset as usize..file.offset as usize + file.len as usize];
                if Sha256::digest(bytes)[..] != file.sha256 {
                    return Err(format!("{}/{}/{} does not match its checksum", catalog.id, package.folder, file.name));
                }
                if file.name == "template.toml" {
                    manifest = Some(bytes);
                }
            }
            if listed {
                if !valid_id(package.folder) {
                    return Err(format!("{}/{} is not a template id", catalog.id, package.folder));
                }
                let manifest = manifest.ok_or_else(|| format!("{}/{} has no template.toml", catalog.id, package.folder))?;
                shell_manifest(&format!("{}/{}/template.toml", catalog.id, package.folder), manifest)?;
            }
        }
        let mut apps = if listed { catalog.packages.len() } else { 0 };
        if let Some(frame) = catalog.document {
            let name = format!("the {} catalog's manifest", catalog.id);
            let text = inflate(bundle.frame(frame), frame.unpacked)?;
            for app in shell_manifest(&name, &text)?.apps() {
                if !app.valid() {
                    return Err(format!("{name} lists {} in {}, not template ids", app.id, app.folder));
                }
                if catalog.package(&app.folder).is_none() {
                    return Err(format!("{name} lists {} but its folder {} isn't bundled", app.id, app.folder));
                }
                apps += 1;
            }
        }
        if apps > MAX_APPS {
            return Err(format!("the {} catalog lists more than {MAX_APPS} templates", catalog.id));
        }
    }
    // The installer looks the Firefox assets up by folder.
    if bundle.catalog(ASSETS).and_then(|catalog| catalog.package(FIREFOX)).is_none() {
        return Err("the bundle lost the Firefox assets".into());
    }
    Ok(bundle)
}

/// A folder's files packed into one frame, with their index records.
struct Owned {
    folder: String,
    name: String,
    category: String,
    frame: Frame,
    files: Vec<(String, u16, u32, u32, [u8; 32])>,
}

fn package(mut folder: Folder<'_>, frame: &mut impl FnMut(&[u8], &mut Counts) -> Result<Frame>, counts: &mut Counts) -> Result<Owned> {
    folder.files.sort_by(|a, b| a.0.cmp(b.0));
    if folder.files.len() > format::MAX_FILES {
        return Err(format!("more than {} files", format::MAX_FILES));
    }
    // The index stores every string with a 16-bit length.
    let names = [folder.folder, folder.name.as_str(), folder.category.as_str()].into_iter().chain(folder.files.iter().map(|(name, _, _)| *name));
    if let Some(long) = names.into_iter().find(|text| text.len() > usize::from(u16::MAX)) {
        return Err(format!("a name of {} bytes is longer than the bundle can store", long.len()));
    }
    let mut raw = Vec::new();
    let mut files = Vec::with_capacity(folder.files.len());
    for (name, executable, bytes) in &folder.files {
        let offset = u32::try_from(raw.len()).map_err(|_| "template folder too large")?;
        let len = u32::try_from(bytes.len()).map_err(|_| "template file too large")?;
        files.push((name.to_string(), if *executable { 0o755 } else { 0o644 }, offset, len, Sha256::digest(bytes).into()));
        raw.extend_from_slice(bytes);
    }
    Ok(Owned { folder: folder.folder.to_string(), name: folder.name, category: folder.category, frame: frame(&raw, counts)?, files })
}

fn catalog_spec<'a>(id: &'a str, repository: &'a str, commit: &'a str, document: Option<Frame>, packages: &'a [Owned]) -> CatalogSpec<'a> {
    CatalogSpec {
        id,
        repository,
        commit,
        document,
        packages: packages
            .iter()
            .map(|package| PackageSpec {
                folder: &package.folder,
                name: &package.name,
                category: &package.category,
                frame: package.frame,
                files: package
                    .files
                    .iter()
                    .map(|(name, mode, offset, len, sha256)| FileEntry { name, mode: *mode, offset: *offset, len: *len, sha256: *sha256 })
                    .collect(),
            })
            .collect(),
    }
}

fn sources_toml(catalogs: &[(&str, &str, &str, &str, &Counts)]) -> String {
    let mut out = String::from(
        "# The app templates built into Mandara (Studio → Templates), written by\n\
         # `cargo xtask templates sync` with bundle.bin. Don't edit it by hand: sync again.\n\
         # The release workflow refreshes the snapshot, so each release ships the newest one.\n\
         format = 1\n",
    );
    for (id, repository, path, commit, counts) in catalogs {
        let notice = match *id {
            "community" => "Each template is the work of its authors in the repository above, bundled unchanged except that screenshots and preview images no template uses are left out. The repository has no licence file of its own; each folder's README.md credits and documents its template.",
            "official" => "MIT licence, copyright the repository's authors: see LICENSE-official (bundled with the templates as well).",
            _ => "MIT licence, copyright the repository's authors: see LICENSE-official. Installed with the Firefox template, with its LICENSE.",
        };
        out.push_str(&format!(
            "\n[[catalog]]\nid = \"{id}\"\nrepository = \"https://github.com/{repository}\"\npath = \"{path}\"\ncommit = \"{commit}\"\nfolders = {}\nfiles = {}\nbytes = {}\npacked = {}\nnotice = \"{notice}\"\n",
            counts.packages, counts.files, counts.bytes, counts.packed
        ));
    }
    out
}

/// A write that didn't complete, and whether the committed files it had
/// already replaced were put back (the committed snapshot is whole).
#[derive(Debug)]
struct WriteFailed {
    message: String,
    restored: bool,
}

/// One changed file: its staged copy, its target and what the target held.
struct Staged {
    name: &'static str,
    partial: PathBuf,
    path: PathBuf,
    original: Option<Vec<u8>>,
}

/// Writes what changed; returns whether anything did.
fn write(dir: &Path, output: &Output) -> std::result::Result<bool, WriteFailed> {
    write_with(dir, output, &mut |from, to| std::fs::rename(from, to))
}

/// [`write`], moving files into place with `rename`.
fn write_with(dir: &Path, output: &Output, rename: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>) -> std::result::Result<bool, WriteFailed> {
    // Nothing is replaced before every file is staged.
    let untouched = |message: String| WriteFailed { message, restored: true };
    std::fs::create_dir_all(dir).map_err(|e| untouched(format!("{}: {e}", dir.display())))?;
    // Every changed file is written next to its target first and only then
    // renamed into place. If a rename fails, the files already replaced get
    // their committed bytes back, so the committed snapshot stays whole
    // rather than half replaced.
    let mut staged: Vec<Staged> = Vec::new();
    for (name, bytes) in [(BUNDLE_FILE, output.bundle.as_slice()), (SOURCES_FILE, output.sources.as_bytes()), (LICENSE_FILE, output.license.as_slice())] {
        let path = dir.join(name);
        let original = match std::fs::read(&path) {
            Ok(original) if original == bytes => continue,
            Ok(original) => Some(original),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                discard(&staged);
                return Err(untouched(format!("{}: {error}", path.display())));
            }
        };
        let partial = dir.join(format!(".{name}.partial"));
        let written = std::fs::write(&partial, bytes);
        staged.push(Staged { name, partial, path, original });
        if let Err(error) = written {
            discard(&staged);
            return Err(untouched(format!("{}: {error}", dir.join(name).display())));
        }
    }
    for (done, file) in staged.iter().enumerate() {
        if let Err(error) = rename(&file.partial, &file.path) {
            discard(&staged[done..]);
            let message = format!("{}: {error}", file.path.display());
            return Err(match restore(dir, &staged[..done], rename) {
                Ok(()) => WriteFailed { message, restored: true },
                Err(restore) => WriteFailed { message: format!("{message}; putting the committed snapshot back failed too: {restore}"), restored: false },
            });
        }
    }
    Ok(!staged.is_empty())
}

/// Removes staged copies that never replaced their targets.
fn discard(staged: &[Staged]) {
    for file in staged {
        let _ = std::fs::remove_file(&file.partial);
    }
}

/// Gives files already replaced their committed bytes back (a file that
/// didn't exist is removed again), newest first; reports every failure.
fn restore(dir: &Path, replaced: &[Staged], rename: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>) -> std::result::Result<(), String> {
    let mut failures = Vec::new();
    for file in replaced.iter().rev() {
        let restored = match &file.original {
            Some(bytes) => {
                let copy = dir.join(format!(".{}.restore", file.name));
                let put = std::fs::write(&copy, bytes).and_then(|()| rename(&copy, &file.path));
                if put.is_err() {
                    let _ = std::fs::remove_file(&copy);
                }
                put
            }
            None => std::fs::remove_file(&file.path),
        };
        if let Err(error) = restored {
            failures.push(format!("{}: {error}", file.path.display()));
        }
    }
    if failures.is_empty() { Ok(()) } else { Err(failures.join("; ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A codeload-style tarball: one top-level `<repo>-<commit>/` folder,
    /// a pax global header and a symlink, which are skipped.
    fn tarball(top: &str, files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut global = tar::Header::new_ustar();
        global.set_entry_type(tar::EntryType::XGlobalHeader);
        global.set_size(0);
        global.set_cksum();
        builder.append_data(&mut global, "pax_global_header", std::io::empty()).unwrap();
        for (path, mode, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(*mode);
            header.set_mtime(1_700_000_000);
            header.set_cksum();
            builder.append_data(&mut header, format!("{top}/{path}"), *bytes).unwrap();
        }
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_cksum();
        builder.append_link(&mut link, format!("{top}/bat/link"), "template.toml").unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }

    const COMMUNITY_COMMIT: &str = "1111111111111111111111111111111111111111";
    const OFFICIAL_COMMIT: &str = "2222222222222222222222222222222222222222";

    fn fixtures() -> (Vec<u8>, Vec<u8>) {
        let community = tarball(
            &format!("community-templates-{COMMUNITY_COMMIT}"),
            &[
                ("README.md", 0o644, b"# Community templates\n"),
                (".github/workflows/ci.yml", 0o644, b"on: push\n"),
                ("zed/template.toml", 0o644, b"[catalog.zed]\nname = \"Zed\"\ncategory = \"editor\"\n[templates.zed]\ninput_path = \"zed.json\"\noutput_path = \"~/.config/zed/themes/mandara.json\"\n"),
                ("zed/zed.json", 0o644, b"{\"accent\": \"{{ colors.primary.default.hex }}\"}\n"),
                ("bat/template.toml", 0o644, b"[catalog.bat]\nname = \"Bat\"\ncategory = \"terminal\"\n[templates.bat]\ninput_path = \"bat.tmTheme\"\noutput_path = \"~/.config/bat/themes/mandara.tmTheme\"\npost_hook = \"bash '{{ config_dir }}/apply.sh'\"\n"),
                ("bat/apply.sh", 0o755, b"#!/bin/sh\nbat cache --build\ncp wallpaper.png \"$HOME\"\n"),
                ("bat/bat.tmTheme", 0o644, b"<plist/>\n"),
                ("bat/README.md", 0o644, b"![preview](preview.png)\n"),
                ("bat/preview.png", 0o644, b"\x89PNG preview"),
                ("bat/wallpaper.png", 0o644, b"\x89PNG used by apply.sh"),
                ("bat/screenshot.png", 0o644, b"\x89PNG screenshot"),
                ("not a template/template.toml", 0o644, b""),
                ("loose/notes.txt", 0o644, b"no manifest"),
            ],
        );
        let official = tarball(
            &format!("noctalia-{OFFICIAL_COMMIT}"),
            &[
                ("LICENSE", 0o644, b"MIT License\n\nCopyright (c) the authors\n"),
                ("README.md", 0o644, b"elsewhere\n"),
                ("assets/templates/builtin.toml", 0o644, b"[catalog.gtk3]\nname = \"GTK 3\"\ncategory = \"system\"\n[templates.gtk3]\ninput_path = \"gtk/gtk3.css\"\noutput_path = \"~/.config/gtk-3.0/mandara.css\"\n"),
                ("assets/templates/gtk/gtk3.css", 0o644, b"@define-color accent {{ colors.primary.default.hex }};\n"),
                ("assets/templates/gtk/apply.sh", 0o755, b"#!/bin/sh\n"),
                ("assets/firefox_theme/css/userChrome.css", 0o644, b"/* chrome */\n"),
                ("assets/firefox_theme/css/userContent.css", 0o644, b"/* content */\n"),
                ("assets/wallpaper.png", 0o644, b"\x89PNG not a template"),
            ],
        );
        (community, official)
    }

    fn snapshot(commit: &str, tarball: &[u8], wanted: fn(&str) -> bool) -> Snapshot {
        let Tarball { files, rejected } = read_tarball(tarball, wanted).unwrap();
        Snapshot { commit: commit.into(), files, rejected }
    }

    fn snapshots() -> (Snapshot, Snapshot) {
        let (community, official) = fixtures();
        (
            snapshot(COMMUNITY_COMMIT, &community, wanted_community),
            snapshot(OFFICIAL_COMMIT, &official, wanted_official),
        )
    }

    #[test]
    fn syncing_the_same_commits_writes_the_same_bytes() {
        let (community, official) = snapshots();
        let first = build(&community, &official).unwrap();
        // A second download of the same commits, in another archive order.
        let (mut again, official_again) = snapshots();
        again.files.reverse();
        again.files.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(build(&again, &official_again).unwrap(), first);
        let dir = tempfile::tempdir().unwrap();
        assert!(write(dir.path(), &first).unwrap());
        assert!(!write(dir.path(), &first).unwrap(), "an unchanged snapshot rewrites nothing");
        assert_eq!(recorded(dir.path()).unwrap()["community"], COMMUNITY_COMMIT);
        assert_eq!(recorded(dir.path()).unwrap()["official"], OFFICIAL_COMMIT);
        assert_eq!(std::fs::read(dir.path().join(LICENSE_FILE)).unwrap(), b"MIT License\n\nCopyright (c) the authors\n");
        let other = Snapshot { commit: "3333333333333333333333333333333333333333".into(), ..community };
        assert_ne!(build(&other, &official).unwrap().bundle, first.bundle, "the commit is recorded");
    }

    #[test]
    fn the_bundle_keeps_templates_and_leaves_out_what_they_cannot_use() {
        let (community, official) = snapshots();
        let output = build(&community, &official).unwrap();
        let bundle = Bundle::parse(&output.bundle).unwrap();
        let catalog = bundle.catalog("community").unwrap();
        assert_eq!(catalog.commit, COMMUNITY_COMMIT);
        assert_eq!(catalog.repository, "noctalia-dev/community-templates");
        assert_eq!(catalog.packages.iter().map(|p| (p.folder, p.name, p.category)).collect::<Vec<_>>(), [("bat", "Bat", "terminal"), ("zed", "Zed", "editor")]);
        let bat = catalog.package("bat").unwrap();
        let names: Vec<_> = bat.files().map(|f| (f.name, f.mode)).collect();
        assert_eq!(names, [("README.md", 0o644), ("apply.sh", 0o755), ("bat.tmTheme", 0o644), ("template.toml", 0o644), ("wallpaper.png", 0o644)], "screenshots and unused previews are left out");
        let raw = inflate(bundle.frame(bat.frame), bat.frame.unpacked).unwrap();
        for file in bat.files() {
            let bytes = &raw[file.offset as usize..(file.offset + file.len) as usize];
            assert_eq!(Sha256::digest(bytes)[..], file.sha256);
        }
        let official_catalog = bundle.catalog("official").unwrap();
        let document = official_catalog.document.unwrap();
        assert!(inflate(bundle.frame(document), document.unpacked).unwrap().starts_with(b"[catalog.gtk3]"));
        assert_eq!(official_catalog.package("gtk").unwrap().files().map(|f| f.name).collect::<Vec<_>>(), ["apply.sh", "gtk3.css"]);
        let firefox = bundle.catalog(ASSETS).unwrap().package(FIREFOX).unwrap();
        assert_eq!(firefox.files().map(|f| f.name).collect::<Vec<_>>(), ["LICENSE", "userChrome.css", "userContent.css"]);
        assert!(output.sources.contains(&format!("commit = \"{OFFICIAL_COMMIT}\"")));
        assert!(output.sources.contains("folders = 2"));
    }

    #[test]
    fn a_licence_that_is_no_longer_mit_stops_the_sync() {
        let (community, mut official) = snapshots();
        official.files.iter_mut().find(|file| file.path == "LICENSE").unwrap().bytes = b"All rights reserved\n".to_vec();
        assert!(build(&community, &official).unwrap_err().contains("MIT"));
    }

    #[test]
    fn branch_heads_come_from_the_ref_advertisement() {
        let advertisement = "001e# service=git-upload-pack\n0000015b1234567890123456789012345678901234567890 HEAD\0multi_ack thin-pack side-band\n003fabcdefabcdefabcdefabcdefabcdefabcdefabcd refs/heads/develop\n003f0123456789abcdef0123456789abcdef01234567 refs/heads/main\n0000";
        assert_eq!(branch_commit(advertisement, "main").as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));
        assert_eq!(branch_commit(advertisement, "develop").as_deref(), Some("abcdefabcdefabcdefabcdefabcdefabcdefabcd"));
        assert!(branch_commit(advertisement, "missing").is_none());
        assert!(branch_commit("0000", "main").is_none());
    }

    #[test]
    fn the_committed_snapshot_is_intact_and_recorded() {
        let dir = root().join(OUT_DIR);
        // As `templates sync --check` reads it, without the network: every
        // frame, the official manifest included, read as the shell reads it.
        let recorded = committed(&dir).unwrap();
        let bytes = std::fs::read(dir.join(BUNDLE_FILE)).unwrap();
        let bundle = Bundle::parse(&bytes).unwrap();
        for catalog in &bundle.catalogs {
            assert_eq!(recorded.get(catalog.id).map(String::as_str), Some(catalog.commit));
        }
        assert!(std::fs::read_to_string(dir.join(LICENSE_FILE)).unwrap().contains("MIT License"));
    }

    fn file(path: &str, bytes: &[u8]) -> RepoFile {
        RepoFile { path: path.into(), executable: false, bytes: bytes.to_vec() }
    }

    #[test]
    fn one_broken_template_is_left_out_and_the_others_kept() {
        let (mut community, official) = snapshots();
        // Not UTF-8, not TOML.
        community.files.push(file("broken/template.toml", b"\xff\xfe[catalog"));
        community.files.push(file("unparsable/template.toml", b"[catalog.unparsable\nname ="));
        // More files than a template may have.
        community.files.push(file("crowded/template.toml", b"[catalog.crowded]\nname = \"Crowded\"\n[templates.crowded]\ninput_path = \"part000.conf\"\noutput_path = \"~/.config/crowded.conf\"\n"));
        for i in 0..format::MAX_FILES {
            community.files.push(file(&format!("crowded/part{i:03}.conf"), b"x"));
        }
        // Valid TOML the shell still refuses (a template id that is no
        // directory name), so it could never be installed.
        community.files.push(file("refused/template.toml", b"[catalog.refused]\nname = \"Refused\"\n[templates.\"bad id\"]\ninput_path = \"x.conf\"\noutput_path = \"~/.config/x.conf\"\n"));
        // A display name longer than the index can store.
        let long = format!("[catalog.verbose]\nname = \"{}\"\n[templates.verbose]\ninput_path = \"v.conf\"\noutput_path = \"~/.config/v.conf\"\n", "v".repeat(usize::from(u16::MAX) + 1));
        community.files.push(file("verbose/template.toml", long.as_bytes()));
        // Larger than a folder may unpack to (refused before compressing).
        community.files.push(file("huge/template.toml", b"[catalog.huge]\nname = \"Huge\"\n[templates.huge]\ninput_path = \"part0.bin\"\noutput_path = \"~/.config/huge.bin\"\n"));
        let chunk = vec![0u8; 7 << 20];
        for i in 0..5 {
            community.files.push(file(&format!("huge/part{i}.bin"), &chunk));
        }
        community.files.sort_by(|a, b| a.path.cmp(&b.path));
        let output = build(&community, &official).unwrap();
        let bundle = Bundle::parse(&output.bundle).unwrap();
        let folders: Vec<_> = bundle.catalog("community").unwrap().packages.iter().map(|p| p.folder).collect();
        assert_eq!(folders, ["bat", "zed"]);
        assert!(output.sources.contains("folders = 2"));
        assert_eq!(output, build(&snapshots().0, &official).unwrap(), "the skipped folders leave no trace");
    }

    #[test]
    fn a_snapshot_that_cannot_be_built_keeps_the_committed_one_when_asked() {
        let (community, official) = snapshots();
        let dir = tempfile::tempdir().unwrap();
        let committed = build(&community, &official).unwrap();
        write(dir.path(), &committed).unwrap();
        let files = || [BUNDLE_FILE, SOURCES_FILE, LICENSE_FILE].map(|name| std::fs::read(dir.path().join(name)).unwrap());
        let before = files();
        let newer = Snapshot { commit: "4444444444444444444444444444444444444444".into(), ..community.clone() };
        for missing in [format!("{OFFICIAL_TEMPLATES}{OFFICIAL_DOCUMENT}"), "assets/firefox_theme/css/userChrome.css".to_string()] {
            let mut broken = official.clone();
            broken.files.retain(|file| file.path != missing);
            assert!(refresh(dir.path(), &newer, &broken, false).unwrap_err().contains("missing"), "{missing}");
            assert!(refresh(dir.path(), &newer, &broken, true).unwrap().is_none(), "{missing}");
            assert_eq!(files(), before, "{missing}: the committed snapshot stays whole");
        }
        // The licence check is never excused.
        let mut relicensed = official.clone();
        relicensed.files.iter_mut().find(|file| file.path == "LICENSE").unwrap().bytes = b"All rights reserved\n".to_vec();
        assert!(refresh(dir.path(), &newer, &relicensed, true).unwrap_err().contains("MIT"));
        assert_eq!(files(), before);
        // A good snapshot replaces it.
        let (written, changed) = refresh(dir.path(), &newer, &official, true).unwrap().unwrap();
        assert!(changed);
        assert_eq!(files()[0], written.bundle);
        assert!(!dir.path().join(format!(".{BUNDLE_FILE}.partial")).exists());
    }

    /// The snapshot never decides whether a release happens: it is left out
    /// of the component hashes `cargo xtask bump` compares.
    #[test]
    fn the_snapshot_is_left_out_of_the_release_hashes() {
        assert!(mandara_version::manifest::UNHASHED.contains(&OUT_DIR));
    }

    /// One file too large for a template costs only its own template: the
    /// download goes on, and the folder is left out whole rather than
    /// bundled without it. An image no template uses (a README picture)
    /// costs only itself: it would be left out anyway.
    #[test]
    fn an_oversized_file_leaves_out_only_its_template() {
        let big = vec![0u8; MAX_FILE_BYTES as usize + 1];
        let tarball = tarball(
            &format!("community-templates-{COMMUNITY_COMMIT}"),
            &[
                ("oversized/template.toml", 0o644, b"[catalog.oversized]\nname = \"Oversized\"\n[templates.oversized]\ninput_path = \"small.conf\"\noutput_path = \"~/.config/o.conf\"\n"),
                ("oversized/small.conf", 0o644, b"x = 1\n"),
                ("oversized/data.bin", 0o644, &big),
                // A README picture too large to read costs only itself; an
                // image a template uses costs its folder, as any file does.
                ("zed/README.md", 0o644, b"![preview](preview.gif)\n"),
                ("zed/preview.gif", 0o644, &big),
                ("used/template.toml", 0o644, b"[catalog.used]\nname = \"Used\"\n[templates.used]\ninput_path = \"used.conf\"\noutput_path = \"~/.config/used.conf\"\npost_hook = \"sh '{{ config_dir }}/apply.sh'\"\n"),
                ("used/used.conf", 0o644, b"x = 1\n"),
                ("used/apply.sh", 0o755, b"#!/bin/sh\ncp wallpaper.png \"$HOME\"\n"),
                ("used/wallpaper.png", 0o644, &big),
                ("zed/template.toml", 0o644, b"[catalog.zed]\nname = \"Zed\"\n[templates.zed]\ninput_path = \"zed.json\"\noutput_path = \"~/.config/zed/themes/mandara.json\"\n"),
                ("zed/zed.json", 0o644, b"{}\n"),
            ],
        );
        let community = snapshot(COMMUNITY_COMMIT, &tarball, wanted_community);
        assert_eq!(community.rejected, ["oversized/data.bin", "used/wallpaper.png", "zed/preview.gif"]);
        assert!(community.files.iter().all(|file| !community.rejected.contains(&file.path)), "never read");
        let (_, official) = snapshots();
        let output = build(&community, &official).unwrap();
        let bundle = Bundle::parse(&output.bundle).unwrap();
        let catalog = bundle.catalog("community").unwrap();
        assert_eq!(catalog.packages.iter().map(|p| p.folder).collect::<Vec<_>>(), ["zed"]);
        assert_eq!(catalog.package("zed").unwrap().files().map(|f| f.name).collect::<Vec<_>>(), ["README.md", "template.toml", "zed.json"]);
    }

    /// The bundle leaves out what the shell would skip on install: any file
    /// whose path inside its template folder mentions a screenshot, at any
    /// depth and in any case. The folder's own name doesn't count.
    #[test]
    fn screenshots_are_left_out_by_the_shells_rule() {
        for (path, kept) in [
            ("bat/apply.sh", true),
            ("bat/screenshot.png", false),
            ("bat/screenshots/dark.png", false),
            ("bat/docs/ScreenShot-light.webp", false),
            ("screenshot-tool/template.toml", true),
            ("loose.txt", false),
            (".github/screenshot.png", false),
        ] {
            assert_eq!(wanted_community(path), kept, "community {path}");
        }
        for (path, kept) in [
            ("assets/templates/builtin.toml", true),
            ("assets/templates/gtk/gtk3.css", true),
            ("assets/templates/gtk/Screenshots/gtk.png", false),
            ("assets/templates/screenshot-tool/a.conf", true),
            ("assets/templates/screenshot.png", false),
            ("assets/firefox_theme/css/userChrome.css", true),
            ("assets/wallpaper.png", false),
        ] {
            assert_eq!(wanted_official(path), kept, "official {path}");
        }
    }

    /// `verify` reads every frame with the shell's decoder (ruzstd), which
    /// must accept the reference encoder's output at the level `sync`
    /// uses, and holds a frame to its recorded length as the shell does.
    #[test]
    fn frames_are_read_back_with_the_shells_decoder() {
        let text: Vec<u8> = (0..50_000u32).flat_map(|i| format!("color{} = #{:06x}\n", i % 977, i.wrapping_mul(2_654_435_761) >> 8).into_bytes()).collect();
        let packed = compress(&text).unwrap();
        let len = u32::try_from(text.len()).unwrap();
        assert_eq!(inflate(&packed, len).unwrap(), text);
        assert!(inflate(&packed, len - 1).is_err(), "longer than recorded");
        assert!(inflate(&packed, len + 1).is_err(), "shorter than recorded");
        assert!(inflate(&packed[..packed.len() / 2], len).is_err(), "truncated");
        assert!(inflate(b"not zstd", 8).is_err());
    }

    /// The official manifest in the bundle names only apps whose folder was
    /// bundled, so everything the shell lists installs; apps sharing a
    /// bundled folder stay, and the rest of the text is upstream's.
    #[test]
    fn the_official_manifest_lists_only_bundled_apps() {
        let (community, mut official) = snapshots();
        let upstream = "[catalog.gtk3]\nname = \"GTK 3\"\ncategory = \"system\"\n[catalog.gtk4]\nname = \"GTK 4\"\n[catalog.crowded]\nname = \"Crowded\"\n[catalog.heavy]\nname = \"Heavy\"\n\
            # gtk3 and gtk4 share the gtk folder\n\
            [templates.gtk3]\ninput_path = \"gtk/gtk3.css\"\noutput_path = \"~/.config/gtk-3.0/mandara.css\"\n\
            [templates.gtk4]\ninput_path = \"gtk/gtk4.css\"\noutput_path = \"~/.config/gtk-4.0/mandara.css\"\n\
            [templates.crowded]\ninput_path = \"crowded/a.conf\"\noutput_path = \"~/.config/crowded.conf\"\n\
            [templates.crowded_extra]\ninput_path = \"crowded/b.conf\"\noutput_path = \"~/.config/crowded-extra.conf\"\n\
            [templates.heavy]\ninput_path = \"heavy/a.conf\"\noutput_path = \"~/.config/heavy.conf\"\n";
        official.files.iter_mut().find(|file| file.path.ends_with(OFFICIAL_DOCUMENT)).unwrap().bytes = upstream.as_bytes().to_vec();
        official.files.push(file("assets/templates/gtk/gtk4.css", b"b {}\n"));
        // Too many files, and a file too large to read.
        for i in 0..=format::MAX_FILES {
            official.files.push(file(&format!("assets/templates/crowded/{i:03}.conf"), b"x"));
        }
        official.files.push(file("assets/templates/heavy/a.conf", b"x"));
        official.rejected.push("assets/templates/heavy/huge.bin".into());
        official.files.sort_by(|a, b| a.path.cmp(&b.path));
        let output = build(&community, &official).unwrap();
        let bundle = Bundle::parse(&output.bundle).unwrap();
        let catalog = bundle.catalog("official").unwrap();
        assert_eq!(catalog.packages.iter().map(|p| p.folder).collect::<Vec<_>>(), ["gtk"]);
        let frame = catalog.document.unwrap();
        let document = String::from_utf8(inflate(bundle.frame(frame), frame.unpacked).unwrap()).unwrap();
        let manifest = Manifest::parse(&document).unwrap();
        assert_eq!(manifest.apps().map(|app| (app.id, app.folder)).collect::<Vec<_>>(), [("gtk3".to_string(), "gtk".to_string()), ("gtk4".into(), "gtk".into())]);
        assert_eq!(manifest.templates.keys().collect::<Vec<_>>(), ["gtk3", "gtk4"], "the templates only the left-out apps used are gone");
        assert!(document.contains("# gtk3 and gtk4 share the gtk folder\n[templates.gtk3]\ninput_path = \"gtk/gtk3.css\""), "the rest is upstream's text:\n{document}");
        // Nothing left out: upstream's bytes exactly.
        let (community, official) = snapshots();
        let output = build(&community, &official).unwrap();
        let bundle = Bundle::parse(&output.bundle).unwrap();
        let frame = bundle.catalog("official").unwrap().document.unwrap();
        let upstream = &official.files.iter().find(|file| file.path.ends_with(OFFICIAL_DOCUMENT)).unwrap().bytes;
        assert_eq!(&inflate(bundle.frame(frame), frame.unpacked).unwrap(), upstream);
    }

    /// A manifest the shell's reader refuses would cost the whole official
    /// catalog: it fails the build, and a release keeps the committed one.
    #[test]
    fn an_official_manifest_the_shell_refuses_keeps_the_committed_snapshot() {
        let (community, official) = snapshots();
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &build(&community, &official).unwrap()).unwrap();
        let before = std::fs::read(dir.path().join(BUNDLE_FILE)).unwrap();
        let mut refused = official.clone();
        refused.commit = "5555555555555555555555555555555555555555".into();
        refused.files.iter_mut().find(|file| file.path.ends_with(OFFICIAL_DOCUMENT)).unwrap().bytes =
            b"[catalog.gtk3]\nname = \"GTK 3\"\n[templates.\"gtk 3\"]\ninput_path = \"gtk/gtk3.css\"\noutput_path = \"~/x.css\"\n".to_vec();
        assert!(build(&community, &refused).unwrap_err().contains("builtin.toml"));
        assert!(refresh(dir.path(), &community, &refused, true).unwrap().is_none());
        assert_eq!(std::fs::read(dir.path().join(BUNDLE_FILE)).unwrap(), before);
    }

    /// A bundle with an official manifest `document` (one `gtk` folder) and
    /// the Firefox assets, packed directly.
    fn bundle_with(document: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut frame = |bytes: &[u8]| {
            let packed = compress(bytes).unwrap();
            let frame = Frame { offset: data.len() as u32, len: packed.len() as u32, unpacked: bytes.len() as u32 };
            data.extend_from_slice(&packed);
            frame
        };
        let document = frame(document);
        let package = |folder, frame, name, bytes: &[u8]| PackageSpec {
            folder,
            name: "",
            category: "",
            frame,
            files: vec![FileEntry { name, mode: 0o644, offset: 0, len: bytes.len() as u32, sha256: Sha256::digest(bytes).into() }],
        };
        let (css, licence) = (b"a {}\n", b"MIT License\n");
        let gtk = package("gtk", frame(css), "gtk3.css", css);
        let firefox = package(FIREFOX, frame(licence), "LICENSE", licence);
        let specs = [
            CatalogSpec { id: "official", repository: "r", commit: OFFICIAL_COMMIT, document: Some(document), packages: vec![gtk] },
            CatalogSpec { id: ASSETS, repository: "r", commit: OFFICIAL_COMMIT, document: None, packages: vec![firefox] },
        ];
        format::encode(&specs, &data).unwrap()
    }

    /// The release check reads every frame the way the shell does, the
    /// official manifest included: one that doesn't unpack, that the
    /// shell's reader refuses, or that lists an app without its folder,
    /// fails it.
    #[test]
    fn the_check_reads_the_official_manifest_as_the_shell_does() {
        let good = b"[catalog.gtk3]\nname = 'GTK 3'\n[templates.gtk3]\ninput_path = 'gtk/gtk3.css'\noutput_path = '~/x.css'\n";
        verify(&bundle_with(good)).unwrap();
        let unbundled = b"[catalog.gtk3]\nname = 'GTK 3'\n[catalog.gone]\nname = 'Gone'\n[templates.gtk3]\ninput_path = 'gtk/gtk3.css'\noutput_path = '~/x.css'\n[templates.gone]\ninput_path = 'gone/a.css'\noutput_path = '~/y.css'\n";
        assert!(verify(&bundle_with(unbundled)).unwrap_err().contains("gone"));
        let refused = b"[catalog.gtk3]\nname = 'GTK 3'\n[templates.'gtk 3']\ninput_path = 'gtk/gtk3.css'\noutput_path = '~/x.css'\n";
        assert!(verify(&bundle_with(refused)).is_err());
        // A damaged manifest frame, through `templates sync --check`'s
        // offline half: the package checksums alone would pass.
        let (community, official) = snapshots();
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &build(&community, &official).unwrap()).unwrap();
        committed(dir.path()).unwrap();
        let mut bytes = std::fs::read(dir.path().join(BUNDLE_FILE)).unwrap();
        let frame = Bundle::parse(&bytes).unwrap().catalog("official").unwrap().document.unwrap();
        let data = 12 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        // The frame's zstd magic number.
        bytes[data + frame.offset as usize] ^= 0xff;
        std::fs::write(dir.path().join(BUNDLE_FILE), &bytes).unwrap();
        Bundle::parse(&bytes).expect("the index alone still reads");
        assert!(committed(dir.path()).is_err());
    }

    /// A rename that fails halfway through a write puts back what it had
    /// replaced, so "kept the committed snapshot" is true; if even that
    /// fails, the sync fails, `--keep-on-failure` or not.
    #[test]
    fn a_failed_write_restores_the_committed_snapshot_or_fails() {
        let (community, official) = snapshots();
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &build(&community, &official).unwrap()).unwrap();
        let files = || [BUNDLE_FILE, SOURCES_FILE, LICENSE_FILE].map(|name| std::fs::read(dir.path().join(name)).unwrap());
        let before = files();
        let leftovers = || std::fs::read_dir(dir.path()).unwrap().filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with('.')).count();
        let newer = Snapshot { commit: "6666666666666666666666666666666666666666".into(), ..community.clone() };
        let output = build(&newer, &official).unwrap();
        // The bundle is renamed into place, then SOURCES.toml fails.
        let mut sources_fail = |from: &Path, to: &Path| {
            if to.ends_with(SOURCES_FILE) { Err(std::io::Error::other("disk full")) } else { std::fs::rename(from, to) }
        };
        let failed = write_with(dir.path(), &output, &mut sources_fail).unwrap_err();
        assert!(failed.restored && failed.message.contains("disk full"), "{failed:?}");
        assert_eq!(files(), before, "the replaced bundle.bin is back");
        assert_eq!(leftovers(), 0, "no staged or restore copies stay");
        // Putting it back fails too: the snapshot is mixed, which is an error.
        let mut renames = 0;
        let mut then_nothing = |from: &Path, to: &Path| {
            renames += 1;
            if renames == 1 { std::fs::rename(from, to) } else { Err(std::io::Error::other("read-only")) }
        };
        let failed = write_with(dir.path(), &output, &mut then_nothing).unwrap_err();
        assert!(!failed.restored && failed.message.contains("failed too"), "{failed:?}");
        assert_eq!(leftovers(), 0);
        // Through the sync: a restored failure keeps the snapshot with a
        // warning; an unrestored one is an error even with keep-on-failure.
        std::fs::write(dir.path().join(BUNDLE_FILE), &before[0]).unwrap();
        let restored = refresh_with(dir.path(), &newer, &official, true, |dir, output| write_with(dir, output, &mut sources_fail));
        assert!(restored.unwrap().is_none());
        assert_eq!(files(), before);
        let mut renames = 0;
        let mixed = refresh_with(dir.path(), &newer, &official, true, |dir, output| {
            write_with(dir, output, &mut |from, to| {
                renames += 1;
                if renames == 1 { std::fs::rename(from, to) } else { Err(std::io::Error::other("read-only")) }
            })
        });
        assert!(mixed.unwrap_err().contains("failed too"));
    }
}
