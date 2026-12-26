//! skwir, Mandara's Files app (theHamdiz/mandara#398), on a home-folder
//! install, as skwir's author asked in skwir-org/skwir#47:
//!
//! 1. **Release tags only.** The newest published release of [`REPO`]
//!    (never `main`, a draft or a pre-release) that carries
//!    `skwir-<version>-linux-x86_64.tar.gz` and `SHA256SUMS`.
//! 2. **Verified.** From skwir 0.10.0, `SHA256SUMS` must carry both of
//!    skwir's signatures ([`signed`]); it lists every asset, `update.json`
//!    included. Each download is streamed to a file beside the install
//!    (never whole into memory) and checked against its `SHA256SUMS` line
//!    before anything is extracted. No line, or another hash: refused, and
//!    the installed copy stays.
//! 3. **Smallest download first.** An update applies the release's patch
//!    set from the installed version ([`tree`]: the changed files only,
//!    checked one by one) when the installed program is that release's;
//!    anything that fails falls back to the whole tarball, the `.tar.zst`
//!    when the release has one, else the `.tar.gz`.
//! 4. **Extracted safely** into a staging folder beside the install: no
//!    absolute paths, `..`, hard links, devices or links that leave the
//!    folder; the entry count and the unpacked size are bounded.
//!    `share/skwir/channel` is removed from the copy, so skwir never checks
//!    for updates itself and nobody is told twice.
//! 5. **Swapped whole.** The installed folder is renamed aside, the new one
//!    renamed into place (the old one put back if that fails) and the old
//!    one removed afterwards.
//! 6. **Integrated.** Its desktop entries (with `Exec` pointing at the
//!    installed program) and icon go to the user's data folder, so the
//!    launcher and default apps find it; its file chooser portal, `skwir`
//!    and `skw` on PATH, and its search engine restarted ([`integrate`]).
//!
//! Mandara manages skwir only when `[apps] skwir` is on, on 64-bit glibc
//! Linux, for a Mandara installed in the home folder, and when no other
//! skwir is installed: a packaged Mandara lists skwir as an optional
//! dependency and its package manager updates both ([`Blocked`]). Checks
//! run with the shell's and plugins' checks, at the same interval.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use mandara_i18n::{t, tf};
use serde::{Deserialize, Serialize};

use super::install::{self, Install};
use super::{ApplyReport, AssetJson, Download, MIN_INTERVAL, Method, Progress, asset_url, fetch, now_secs, unexpected};

/// skwir's GitHub repository.
pub const REPO: &str = "skwir-org/skwir";
/// The program, and the key of its announcements.
pub const NAME: &str = "skwir";
/// The platform of the only Linux tarball skwir publishes.
pub(crate) const PLATFORM: &str = "linux-x86_64";
/// The installed program, inside the folder.
pub const BINARY: &str = "usr/bin/skwir";
/// Where skwir's packages write how a copy came (skwir's ADR-142): the data
/// folder above `bin`. Removed, so skwir never checks for updates itself.
pub const CHANNEL_FILES: [&str; 2] = ["usr/share/skwir/channel", "share/skwir/channel"];
/// Which release the installed folder holds: `skwir-org/skwir`, then the
/// tag. Written last, once the rest of the copy is on disk.
const SOURCE_FILE: &str = mandara_install::files::SKWIR_SOURCE_FILE;
/// The work folders beside the install (downloads, staging, a removed copy):
/// `tempfile` names them `<prefix><random>`.
const WORK_PREFIXES: [&str; 3] = [".skwir-download-", ".skwir-staging-", ".skwir-removed-"];
/// skwir's desktop entries (the app, and its file viewer), in the tarball's
/// `usr/share/applications`.
pub const DESKTOP_ENTRIES: [&str; 2] = ["org.skwir.skwir.desktop", "org.skwir.skwir.view.desktop"];
const APPLICATIONS: &str = "usr/share/applications";
/// skwir's icon, in the tarball and below the data folder.
const ICON: &str = "icons/hicolor/scalable/apps/org.skwir.skwir.svg";
pub(crate) const TARBALL_SHARE: &str = "usr/share";
/// Marks the desktop entries Mandara wrote (only those are replaced or
/// removed).
pub const ENTRY_MARK: &str = "X-Mandara-Bundled=skwir";
const DESKTOP_GROUP: &str = "[Desktop Entry]";
/// Releases inspected (newest first) for the newest usable one.
const RELEASES_PER_PAGE: u32 = 10;
/// Largest release list read.
const MAX_JSON_BYTES: u64 = 4 << 20;
/// Largest `SHA256SUMS` read (0.9.3's is 8 KB).
const MAX_SUMS_BYTES: u64 = 1 << 20;
/// Largest tarball downloaded (0.9.3's is 239 MB).
const MAX_ARCHIVE_BYTES: u64 = 1 << 30;
/// Largest unpacked total (0.9.3 unpacks to 611 MB).
const MAX_UNPACKED_BYTES: u64 = 3 << 30;
/// Most entries extracted (0.9.3 has 2,010).
const MAX_ENTRIES: usize = 100_000;
/// The whole tarball download, on a slow connection too.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// The last check's answer, in the cache folder.
const CACHE_FILE: &str = "skwir-update.json";
/// Held while skwir is installed, updated or removed (beside the folder).
const LOCK_FILE: &str = ".skwir.lock";
/// Read granularity while hashing.
const HASH_CHUNK: usize = 64 << 10;
/// First bytes of an ELF executable.
const ELF_MAGIC: &[u8] = b"\x7fELF";
/// The system's data folders when `$XDG_DATA_DIRS` is unset.
const DEFAULT_DATA_DIRS: &str = "/usr/local/share:/usr/share";
/// The `.tar.zst` of a release (from skwir 0.10.0).
const ZST_SUFFIX: &str = ".tar.zst";
/// A patch set's file name ends so.
const SET_SUFFIX: &str = ".patch.tar";

/// `skwir-0.9.3-linux-x86_64.tar.gz`.
pub fn archive_name(version: &str) -> String {
    format!("skwir-{}-{PLATFORM}.tar.gz", version.trim_start_matches('v'))
}

/// skwir publishes one Linux build: x86-64, linked against glibc.
pub fn supported() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))
}

/// Where Mandara keeps its copy, and where its desktop entries go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `~/.local/share/mandara/apps/skwir`.
    pub dir: PathBuf,
    /// `~/.local/share` (`$XDG_DATA_HOME`).
    pub data_home: PathBuf,
    /// `~/.local/bin` (`$XDG_BIN_HOME`), where `skwir` and `skw` are linked.
    pub bin_home: PathBuf,
    /// Where the session reads its portals configuration.
    pub portals: integrate::Portals,
}

impl Layout {
    /// The user's.
    pub fn current() -> Layout {
        let data_home = mandara_config::paths::data_home();
        let bin_home = dirs::executable_dir().unwrap_or_else(|| data_home.parent().unwrap_or(&data_home).join("bin"));
        Layout { bin_home, portals: integrate::Portals::current(), ..Layout::under(&data_home) }
    }

    /// Below the data folder `data_home`, with `bin` and `config` beside
    /// it and no desktop or system folders (tests and the sandbox).
    pub fn under(data_home: &Path) -> Layout {
        let beside = data_home.parent().unwrap_or(data_home);
        let portals = integrate::Portals { config_home: beside.join("config"), system: [beside.join("etc"), beside.join("usr/share")], ..Default::default() };
        Layout { dir: data_home.join(mandara_install::files::SKWIR_DIR), data_home: data_home.to_path_buf(), bin_home: beside.join("bin"), portals }
    }

    /// The folder holding [`Layout::dir`] (staging, the swap and the lock
    /// happen there, on the same filesystem).
    fn parent(&self) -> PathBuf {
        self.dir.parent().map(Path::to_path_buf).unwrap_or_else(|| self.data_home.clone())
    }

    /// The installed program.
    pub fn binary(&self) -> PathBuf {
        self.dir.join(BINARY)
    }

    fn entry(&self, id: &str) -> PathBuf {
        self.data_home.join("applications").join(id)
    }

    fn icon(&self) -> PathBuf {
        self.data_home.join(ICON)
    }

    /// The installed release's version (`0.9.3`), when Mandara installed it.
    pub fn installed(&self) -> Option<String> {
        let text = fs::read_to_string(self.dir.join(SOURCE_FILE)).ok()?;
        let mut lines = text.lines();
        (lines.next()? == REPO).then(|| lines.next().unwrap_or_default().trim().trim_start_matches('v').to_string()).filter(|v| !v.is_empty())
    }

    /// Takes the install lock, or says skwir is busy.
    fn lock(&self) -> Result<InstallLock, String> {
        let dir = self.parent();
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join(LOCK_FILE);
        let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).map_err(|_| t("skwir is already being installed or updated").to_string())?;
        let lock = InstallLock(file);
        // Holding the lock, no other run owns a work folder: any still here
        // is what an interrupted one (Ctrl-C, a kill, logging out) left.
        clean_leftovers(&dir);
        Ok(lock)
    }
}

/// The held install lock. Closing the file alone would keep it a moment
/// longer whenever another thread is starting a program: until that child
/// execs it holds a copy of the descriptor, and the lock lives until the
/// last copy closes. Unlocking releases it whoever else has a copy.
struct InstallLock(File);

impl Drop for InstallLock {
    fn drop(&mut self) {
        // Closing the file right after is the fallback.
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

/// Why Mandara leaves skwir alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", content = "detail", rename_all = "kebab-case")]
pub enum Blocked {
    /// `[apps] skwir = false`.
    Off,
    /// Not 64-bit glibc Linux.
    Unsupported,
    /// Mandara came from a package manager (its name, when known): that
    /// manager installs and updates skwir too.
    Packaged(String),
    /// Mandara's binary isn't in a folder you can write.
    NotHome(PathBuf),
    /// Another skwir is installed (where).
    System(PathBuf),
}

impl Blocked {
    /// What it means, for Studio and the CLI.
    pub fn note(&self) -> String {
        match self {
            Blocked::Off => t("skwir is switched off: Mandara doesn't install, check or update it").to_string(),
            Blocked::Unsupported => t("skwir publishes its Linux build for 64-bit Intel and AMD systems with glibc only").to_string(),
            Blocked::Packaged(_) => t("Your package manager installs and updates skwir, along with Mandara").to_string(),
            Blocked::NotHome(_) => t("Mandara isn't installed in your home folder, so it leaves skwir to you").to_string(),
            Blocked::System(path) => tf("Mandara uses the skwir already installed ({path}) and doesn't install a second copy", &[("path", &path.display())]),
        }
    }
}

/// Whether Mandara manages skwir, from what was found (no I/O).
pub fn decide(enabled: bool, supported: bool, mandara: &Install, other: Option<PathBuf>) -> Option<Blocked> {
    if !enabled {
        return Some(Blocked::Off);
    }
    if !supported {
        return Some(Blocked::Unsupported);
    }
    match mandara {
        Install::Managed { manager, .. } => return Some(Blocked::Packaged(manager.clone())),
        Install::ReadOnly(path) => return Some(Blocked::NotHome(path.clone())),
        // A cargo build in your home folder (the sandbox) manages it like an
        // install: it goes to the same place.
        Install::SelfManaged(_) | Install::Dev(_) => {}
    }
    other.map(Blocked::System)
}

/// What Mandara's copy is, and whether Mandara manages it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// The version Mandara installed, if any.
    pub installed: Option<String>,
    pub blocked: Option<Blocked>,
}

impl Status {
    /// Mandara installs, checks and updates skwir.
    pub fn managed(&self) -> bool {
        self.blocked.is_none()
    }
}

/// The status for `[apps] skwir = enabled` (reads the disk and may ask the
/// package manager who owns Mandara: call it off the UI thread).
pub fn status(enabled: bool) -> Status {
    let layout = Layout::current();
    let data_dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| DEFAULT_DATA_DIRS.to_string());
    let data_dirs: Vec<PathBuf> = std::env::split_paths(&data_dirs).collect();
    // The install question can ask a package manager: only when needed.
    let blocked = if !enabled {
        Some(Blocked::Off)
    } else if !supported() {
        Some(Blocked::Unsupported)
    } else {
        decide(enabled, true, &install::detect(), other_copy(&layout, std::env::var_os("PATH").as_deref(), &data_dirs))
    };
    Status { installed: layout.installed(), blocked }
}

/// A skwir Mandara didn't install: `skwir` on `path_var` (or in a system
/// bin folder), a system desktop entry in `data_dirs`, or one in your own
/// data folder without Mandara's mark.
pub fn other_copy(layout: &Layout, path_var: Option<&std::ffi::OsStr>, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    let ours = fs::canonicalize(&layout.dir).ok();
    if let Some(program) = mandara_install::host::find_program(NAME, path_var) {
        let real = fs::canonicalize(&program).unwrap_or_else(|_| program.clone());
        if ours.as_ref().is_none_or(|dir| !real.starts_with(dir)) {
            return Some(program);
        }
    }
    let id = DESKTOP_ENTRIES[0];
    if let Some(entry) = data_dirs.iter().map(|d| d.join("applications").join(id)).find(|p| p.is_file()) {
        return Some(entry);
    }
    let own = layout.entry(id);
    (own.is_file() && !marked(&own)).then_some(own)
}

/// Whether the desktop entry at `path` is one Mandara wrote.
fn marked(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.lines().any(|l| l.trim() == ENTRY_MARK))
}

/// A skwir release to install.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    /// `0.9.3`.
    pub version: String,
    pub notes_url: String,
    /// The Linux tarball.
    pub archive: Download,
    /// The release's `SHA256SUMS`.
    pub sums_url: String,
    /// What else Mandara may download from it: the signatures,
    /// `update.json`, the `.tar.zst` and the patch sets.
    #[serde(default)]
    pub assets: Vec<Download>,
}

impl Release {
    /// The asset named `file`.
    pub fn asset(&self, file: &str) -> Option<&Download> {
        self.assets.iter().find(|a| a.file == file)
    }
}

/// Whether Mandara may download the asset named `name`.
fn wanted(name: &str) -> bool {
    [signed::ED25519_SIG, signed::SLH_DSA_SIG, signed::MANIFEST].contains(&name) || (name.starts_with("skwir-") && (name.ends_with(ZST_SUFFIX) || name.ends_with(SET_SUFFIX)))
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

/// The newest release in a `releases` list that is published (no draft),
/// final (not a pre-release, no pre-release version) and carries the Linux
/// tarball and `SHA256SUMS`.
pub fn pick_release(body: &[u8]) -> Result<Option<Release>, String> {
    let list: Vec<ReleaseJson> = serde_json::from_slice(body).map_err(unexpected)?;
    let usable = list.into_iter().filter(|r| !r.draft && !r.prerelease).filter_map(|r| {
        let version = semver::Version::parse(r.tag_name.trim().trim_start_matches('v')).ok().filter(|v| v.pre.is_empty())?;
        let file = archive_name(&version.to_string());
        let (url, size) = asset_url(&r.assets, &file)?;
        let (sums_url, _) = asset_url(&r.assets, super::SUMS_FILE)?;
        let assets = r.assets.iter().filter(|a| wanted(&a.name)).map(|a| Download { file: a.name.clone(), url: a.browser_download_url.clone(), size: a.size, sha256: None }).collect();
        Some((version.clone(), Release { tag: r.tag_name, version: version.to_string(), notes_url: r.html_url, archive: Download { file, url, size, sha256: None }, sums_url, assets }))
    });
    Ok(usable.max_by(|a, b| a.0.cmp(&b.0)).map(|(_, release)| release))
}

/// `latest` is newer than `installed` (an unreadable version: whenever
/// they differ).
fn newer(latest: &str, installed: &str) -> bool {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v'));
    match (parse(latest), parse(installed)) {
        (Ok(l), Ok(i)) => l.cmp_precedence(&i).is_gt(),
        _ => latest.trim_start_matches('v') != installed.trim_start_matches('v'),
    }
}

/// What a check found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkwirUpdate {
    /// Mandara's copy, when installed.
    pub installed: Option<String>,
    pub release: Release,
    /// Not installed yet, or a newer release.
    pub available: bool,
    pub checked_at: u64,
}

impl SkwirUpdate {
    /// What installing it most likely downloads: the patch set from the
    /// installed version when the release has one, else the smallest
    /// tarball (the `.tar.zst`, else the `.tar.gz`).
    pub fn download(&self) -> &Download {
        let version = &self.release.version;
        // [`apply`] takes a set only with the release's `update.json`.
        let signed = self.release.asset(signed::MANIFEST).is_some();
        let patch = self.installed.as_deref().filter(|_| signed).and_then(|from| self.release.asset(&format!("{NAME}-{from}-to-{version}-{PLATFORM}{SET_SUFFIX}")));
        patch.unwrap_or_else(|| self.full_download())
    }

    /// The whole release it falls back to when no patch set applies: the
    /// `.tar.zst` when the release has its `update.json` (which [`apply`]
    /// needs to take it), else the `.tar.gz`.
    pub fn full_download(&self) -> &Download {
        let zst = || self.release.asset(&format!("{NAME}-{}-{PLATFORM}{ZST_SUFFIX}", self.release.version));
        self.release.asset(signed::MANIFEST).and_then(|_| zst()).unwrap_or(&self.release.archive)
    }

    /// The size of [`SkwirUpdate::download`].
    pub fn download_size(&self) -> u64 {
        self.download().size
    }
}

/// Asks `api` for skwir's newest release (no cache).
pub fn check_with(api: &str, installed: Option<&str>) -> Result<SkwirUpdate, String> {
    let body = fetch::get(&format!("{api}/repos/{REPO}/releases?per_page={RELEASES_PER_PAGE}"), MAX_JSON_BYTES, &|_| {}).map_err(String::from)?;
    let release = pick_release(&body)?.ok_or_else(|| t("skwir has no release for this system yet").to_string())?;
    let available = installed.is_none_or(|v| newer(&release.version, v));
    Ok(SkwirUpdate { installed: installed.map(str::to_string), release, available, checked_at: now_secs() })
}

fn cache_path() -> PathBuf {
    mandara_config::paths::cache_dir().join(CACHE_FILE)
}

/// The last answer, if it is for the installed copy (no network).
pub fn cached(status: &Status) -> Option<SkwirUpdate> {
    if !status.managed() {
        return None;
    }
    let u: SkwirUpdate = serde_json::from_slice(&fs::read(cache_path()).ok()?).ok()?;
    still_valid(&u, status).then_some(u)
}

/// Whether the saved answer `u` still holds: for the installed copy, and
/// not saved by a Mandara that kept no other asset of a signed release
/// (its signatures unknown, it would read as unsigned).
fn still_valid(u: &SkwirUpdate, status: &Status) -> bool {
    u.installed == status.installed && !(u.release.assets.is_empty() && signed::must_be_signed(&u.release.version))
}

/// Checks for skwir's newest release, unless Mandara leaves skwir alone
/// (`Ok(None)`, and no request is made: switching skwir off stops the
/// checks). Without `force`, an answer younger than `interval` is reused.
pub fn check(status: &Status, force: bool, interval: Duration) -> Result<Option<SkwirUpdate>, String> {
    if !status.managed() {
        return Ok(None);
    }
    if !force
        && let Some(u) = cached(status)
        && now_secs().saturating_sub(u.checked_at) < interval.max(MIN_INTERVAL).as_secs()
    {
        return Ok(Some(u));
    }
    let u = check_with(&super::api_base(), status.installed.as_deref())?;
    let path = cache_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(error) = mandara_config::store::write_atomic(&path, &serde_json::to_vec(&u).map_err(|e| e.to_string())?) {
        tracing::warn!("saving the skwir update check: {error:#}");
    }
    Ok(Some(u))
}

/// Records that `u`'s version was announced; `true` the first time.
pub fn first_announcement(u: &SkwirUpdate) -> bool {
    super::first_announcement(NAME, &u.release.version)
}

fn forget_check() {
    let _ = fs::remove_file(cache_path());
}

/// Installs or updates skwir to `u`'s release. `SHA256SUMS` first, with
/// both of skwir's signatures from 0.10.0, then `update.json` against it.
/// An installed copy whose program is the release `from` takes the patch
/// set from it; otherwise, or when the set fails at any step, the smallest
/// tarball is downloaded and [`install_archive`]d. Any failure keeps the
/// installed copy.
pub fn apply(u: &SkwirUpdate, layout: &Layout, progress: &dyn Fn(Progress)) -> Result<ApplyReport, String> {
    if !u.available {
        return Err(tf("skwir {version} is already installed", &[("version", &u.release.version)]));
    }
    // Held from the download to the swap: one install at a time.
    let _lock = layout.lock()?;
    let work = WorkDir::new(&layout.parent(), WORK_PREFIXES[0])?;
    progress(Progress::Step(t("Checking the download…").to_string()));
    let sums = trusted_sums(&u.release)?;
    let target = match u.release.asset(signed::MANIFEST) {
        Some(manifest) => {
            let bytes = fetch::get(&manifest.url, MAX_JSON_BYTES, &|_| {}).map_err(String::from)?;
            let path = work.path().join(signed::MANIFEST);
            write_file(&path, &bytes)?;
            verify_file(&path, &sums, signed::MANIFEST)?;
            Some(signed::parse(&bytes, &u.release.version)?)
        }
        None => None,
    };
    let full = match &target {
        Some(target) => {
            let best = target.best_archive();
            let asset = u.release.asset(&best.file).filter(|_| best.file != u.release.archive.file).unwrap_or(&u.release.archive);
            Download { sha256: Some(if asset.file == best.file { best.sha256.clone() } else { target.archive.sha256.clone() }), ..asset.clone() }
        }
        None => u.release.archive.clone(),
    };
    let mut spent = 0;
    let mut fallback = None;
    if let Some(patch) = target.as_ref().zip(layout.installed()).and_then(|(target, installed)| target.patch_from(&installed).cloned()) {
        match patch_update(&patch, &u.release, &sums, layout, work.path(), progress) {
            Ok((downloaded, warning)) => {
                forget_check();
                return Ok(ApplyReport { method: Method::Delta, version: u.release.version.clone(), downloaded, full_size: full.size, fallback: None, dry_run: false, companions: Vec::new(), incomplete: warning });
            }
            Err((reason, downloaded)) => {
                tracing::warn!("skwir: the patch set from {} wasn't used: {reason}", patch.from);
                spent = downloaded;
                fallback = Some(reason);
            }
        }
    }
    let total = full.size;
    let gz = Download { sha256: target.as_ref().map(|t| t.archive.sha256.clone()), ..u.release.archive.clone() };
    let (downloaded, warning) = match full_install(&full, &sums, &u.release, layout, work.path(), progress) {
        Ok(done) => done,
        // The smaller tarball gone from the release, or unreadable: the
        // `.tar.gz` it was made from, checked the same way.
        Err((reason, downloaded)) if full.file != gz.file => {
            tracing::warn!("skwir: {} wasn't used: {reason}", full.file);
            spent += downloaded;
            fallback = Some(fallback.map_or(reason.clone(), |f| format!("{f}; {reason}")));
            full_install(&gz, &sums, &u.release, layout, work.path(), progress).map_err(|(e, _)| e)?
        }
        Err((reason, _)) => return Err(reason),
    };
    forget_check();
    // skwir brings no companions; a launcher entry that couldn't be
    // written is said (the copy itself is installed).
    Ok(ApplyReport { method: Method::Full, version: u.release.version.clone(), downloaded: spent + downloaded, full_size: total, fallback, dry_run: false, companions: Vec::new(), incomplete: warning })
}

/// Downloads the tarball `asset` (checked against its SHA-256 when
/// `update.json` gave one) and installs it. `Ok` holds what was
/// downloaded and [`finish`]'s warning; `Err`, why, and what was
/// downloaded on the way.
fn full_install(asset: &Download, sums: &str, release: &Release, layout: &Layout, work: &Path, progress: &dyn Fn(Progress)) -> Result<(u64, Option<String>), (String, u64)> {
    progress(Progress::Step(tf("Downloading skwir {version} ({size})…", &[("version", &release.version), ("size", &super::human_size(asset.size))])));
    let path = work.join(&asset.file);
    let downloaded = download(asset, &path, MAX_ARCHIVE_BYTES, progress)?;
    let failed = |e: String| (e, downloaded);
    if let Some(want) = &asset.sha256
        && sha256_file(&path).map_err(|e| failed(format!("{}: {e}", path.display())))? != *want
    {
        return Err(failed(tf("{file} doesn't match skwir's SHA256SUMS, so it wasn't installed", &[("file", &asset.file)])));
    }
    let warning = install_locked(&path, sums, &asset.file, &release.tag, layout, progress).map_err(failed)?;
    let _ = fs::remove_file(&path);
    Ok((downloaded, warning))
}

/// The release's `SHA256SUMS`, with both of skwir's signatures checked
/// when the release must carry them ([`signed::checked_sums`]).
fn trusted_sums(release: &Release) -> Result<String, String> {
    let sums = fetch::get(&release.sums_url, MAX_SUMS_BYTES, &|_| {}).map_err(String::from)?;
    let sig = |name: &str| -> Result<Option<Vec<u8>>, String> { release.asset(name).map(|a| fetch::get(&a.url, signed::MAX_SIG_BYTES, &|_| {}).map_err(String::from)).transpose() };
    let (ed25519, slh_dsa) = (sig(signed::ED25519_SIG)?, sig(signed::SLH_DSA_SIG)?);
    signed::checked_sums(&release_keys(), &release.version, &sums, ed25519.as_deref(), slh_dsa.as_deref())
}

/// Keys trusted instead of skwir's (the end-to-end test only).
static TEST_KEYS: std::sync::OnceLock<signed::Keys> = std::sync::OnceLock::new();

/// Trusts `keys` instead of skwir's release keys, for this process: the
/// end-to-end test signs its mock releases with keys of its own.
#[doc(hidden)]
pub fn trust_keys_for_tests(keys: signed::Keys) {
    let _ = TEST_KEYS.set(keys);
}

fn release_keys() -> signed::Keys {
    TEST_KEYS.get().cloned().unwrap_or_else(signed::Keys::shipped)
}

/// Streams `asset` to the new file `path`, at most `limit` bytes; the size
/// must be the published one. `Err` holds why, and the bytes received.
fn download(asset: &Download, path: &Path, limit: u64, progress: &dyn Fn(Progress)) -> Result<u64, (String, u64)> {
    let total = asset.size;
    let file = File::create(path).map_err(|e| (format!("{}: {e}", path.display()), 0))?;
    let mut out = BufWriter::new(file);
    let received = std::cell::Cell::new(0);
    let got = fetch::get_to(&asset.url, limit, DOWNLOAD_TIMEOUT, &mut out, &|done| {
        received.set(done);
        progress(Progress::Bytes { done, total });
    });
    let downloaded = got.map_err(|e| (String::from(e), received.get()))?;
    let failed = |e: String| (e, downloaded);
    out.into_inner().map_err(|e| failed(e.to_string()))?.sync_all().map_err(|e| failed(e.to_string()))?;
    if total > 0 && downloaded != total {
        return Err(failed(tf("{file} doesn't match skwir's SHA256SUMS, so it wasn't installed", &[("file", &asset.file)])));
    }
    Ok(downloaded)
}

/// Updates the installed copy with `patch`: the installed program must be
/// the release `patch.from`'s, the set must match `update.json` and
/// `SHA256SUMS`, and the new copy is made beside the installed one
/// ([`tree::apply`]), then swapped in. `Err` holds why, and what was
/// downloaded on the way; the installed copy stays.
fn patch_update(patch: &signed::Patch, release: &Release, sums: &str, layout: &Layout, work: &Path, progress: &dyn Fn(Progress)) -> Result<(u64, Option<String>), (String, u64)> {
    let program = sha256_file(&layout.binary()).map_err(|e| (format!("{}: {e}", layout.binary().display()), 0))?;
    if program != patch.from_sha256 {
        return Err((format!("the installed program isn't skwir {}'s", patch.from), 0));
    }
    let asset = release.asset(&patch.file).ok_or_else(|| (format!("{} isn't published", patch.file), 0))?;
    // The release says how large the set is; Mandara bounds it as it
    // bounds a full archive.
    if patch.size > MAX_ARCHIVE_BYTES {
        return Err((format!("{} is larger than {}", patch.file, super::human_size(MAX_ARCHIVE_BYTES)), 0));
    }
    progress(Progress::Step(tf("Downloading the skwir {version} update ({size})…", &[("version", &release.version), ("size", &super::human_size(patch.size))])));
    let path = work.join(&patch.file);
    let set = Download { size: patch.size, ..asset.clone() };
    let downloaded = download(&set, &path, patch.size, progress)?;
    let failed = |e: String| (e, downloaded);
    verify_file(&path, sums, &patch.file).map_err(failed)?;
    if sha256_file(&path).map_err(|e| failed(e.to_string()))? != patch.sha256 {
        return Err(failed(tf("{file} doesn't match skwir's SHA256SUMS, so it wasn't installed", &[("file", &patch.file)])));
    }
    progress(Progress::Step(t("Updating skwir…").to_string()));
    let new = work.join("new");
    // The channel file is gone from Mandara's copy: never made, never read.
    let expect = tree::Expect { name: NAME, target: PLATFORM, from: &patch.from, to: &release.version, skip: &CHANNEL_FILES };
    let bytes = |done, total| progress(Progress::Bytes { done, total });
    // Only the set's files are on disk: it was synced as it was made.
    let made = tree::apply(&layout.dir, &path, &new, &expect, &LIMITS, &bytes)
        .and_then(|()| check_program(&new))
        .and_then(|()| remove_channel(&new))
        .and_then(|()| seal(&new, &release.tag, &|_| Ok(())))
        .and_then(|()| swap(&new, &layout.dir, work));
    let _ = fs::remove_file(&path);
    if let Err(e) = made {
        // Gone before the full download takes its place on disk.
        remove_tree(&new);
        return Err(failed(e));
    }
    sync_dir(&layout.parent());
    Ok((downloaded, finish(layout, &release.version)))
}

/// SHA-256 of the file at `path`, read in chunks.
fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest as _, Sha256};
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(mandara_delta::hex(&hasher.finalize()));
        }
        hasher.update(&buf[..n]);
    }
}

/// The file at `path` (the asset `file`) against its `SHA256SUMS` line: a
/// missing line or another hash refuses it.
pub fn verify_file(path: &Path, sums: &str, file: &str) -> Result<(), String> {
    let want = mandara_delta::sha256sums_lookup(sums, file).ok_or_else(|| tf("{file} isn't listed in skwir's SHA256SUMS, so it wasn't installed", &[("file", &file)]))?;
    let got = sha256_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !got.eq_ignore_ascii_case(&want) {
        return Err(tf("{file} doesn't match skwir's SHA256SUMS, so it wasn't installed", &[("file", &file)]));
    }
    Ok(())
}

/// Installs the downloaded tarball at `archive`: verified, extracted into
/// a staging folder, the update channel removed, then swapped in whole and
/// its desktop entries written. Any failure keeps the installed copy.
pub fn install_archive(archive: &Path, sums: &str, release: &Release, layout: &Layout, progress: &dyn Fn(Progress)) -> Result<(), String> {
    let _lock = layout.lock()?;
    install_locked(archive, sums, &release.archive.file, &release.tag, layout, progress).map(|_| ())
}

/// [`install_archive`] of the asset `file` of the release `tag`, with the
/// install lock held.
/// `Ok` holds [`finish`]'s warning.
fn install_locked(archive: &Path, sums: &str, file: &str, tag: &str, layout: &Layout, progress: &dyn Fn(Progress)) -> Result<Option<String>, String> {
    verify_file(archive, sums, file)?;
    progress(Progress::Step(t("Installing skwir…").to_string()));
    let parent = layout.parent();
    let work = WorkDir::new(&parent, WORK_PREFIXES[1])?;
    let tree = work.path().join("tree");
    unpack(archive, &tree, &LIMITS)?;
    let root = top_folder(&tree)?;
    check_program(&root)?;
    remove_channel(&root)?;
    seal(&root, tag, &sync_filesystem)?;
    swap(&root, &layout.dir, work.path())?;
    sync_dir(&parent);
    Ok(finish(layout, tag.trim_start_matches('v')))
}

/// After a new copy is in place: its desktop entries, icon, file chooser
/// and PATH links, then the search engine still running the old files is
/// stopped. The copy itself works whatever fails here: a launcher entry
/// that couldn't be written is returned as a warning to show (translated,
/// with how to retry), the rest logged.
fn finish(layout: &Layout, version: &str) -> Option<String> {
    let warning = install_entries(layout).err().map(|error| {
        tracing::warn!("skwir: its desktop entries: {error}");
        tf("skwir {version} is installed, but it couldn't be added to your app menu ({error}). Run `mandara update skwir apply` to try again.", &[("version", &version), ("error", &error)])
    });
    integrate::install(layout, &layout.portals);
    integrate::stop_daemon(&layout.dir);
    warning
}

/// Writes the installed copy's desktop entries, icon, file chooser and
/// PATH links again (`mandara update skwir apply` when skwir is up to
/// date): `Ok` holds a warning, as [`finish`] does, without stopping the
/// search engine.
pub fn repair(layout: &Layout) -> Result<Option<String>, String> {
    let _lock = layout.lock()?;
    let Some(version) = layout.installed() else { return Ok(None) };
    let warning = install_entries(layout).err().map(|error| tf("skwir {version} is installed, but it couldn't be added to your app menu ({error}). Run `mandara update skwir apply` to try again.", &[("version", &version), ("error", &error)]));
    integrate::install(layout, &layout.portals);
    Ok(warning)
}

/// A work folder beside the install, removed when dropped even where a
/// copy made in it holds read-only (`555`) folders.
struct WorkDir(tempfile::TempDir);

impl WorkDir {
    fn new(parent: &Path, prefix: &str) -> Result<WorkDir, String> {
        tempfile::Builder::new().prefix(prefix).tempdir_in(parent).map(WorkDir).map_err(|e| format!("{}: {e}", parent.display()))
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        // Before the folder itself goes (TempDir's own drop, right after).
        make_removable(self.0.path());
    }
}

/// Gives its owner write access to every folder below `root` (never
/// through a link), so it can be removed: a release may make a folder
/// `555`, and removal can't empty such a folder.
fn make_removable(root: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&dir) else { continue };
        if !meta.is_dir() {
            continue;
        }
        let mode = meta.permissions().mode();
        if mode & 0o700 != 0o700 {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(mode | 0o700));
        }
        stack.extend(fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()));
    }
}

/// Removes the folder `root` and everything in it, read-only folders
/// included; a failure is logged.
fn remove_tree(root: &Path) {
    make_removable(root);
    match fs::remove_dir_all(root) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("skwir: removing {}: {e}", root.display()),
    }
}

/// Removes the work folders interrupted runs left in `dir` (call with the
/// install lock held). Anything else there is kept.
fn clean_leftovers(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !WORK_PREFIXES.iter().any(|p| name.starts_with(p) && name.len() > p.len()) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        make_removable(&entry.path());
        match fs::remove_dir_all(entry.path()) {
            Ok(()) => tracing::info!("skwir: removed {}, left by an interrupted run", entry.path().display()),
            Err(e) => tracing::warn!("skwir: removing {}: {e}", entry.path().display()),
        }
    }
}

/// Makes the staged copy at `root` durable, then marks it as the release
/// `tag`: `sync` puts the extracted files on disk first, and the marker
/// (synced too) is written last, so a copy cut short by a crash never says
/// it's installed.
pub fn seal(root: &Path, tag: &str, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    sync(root).map_err(|e| io(root, e))?;
    let marker = root.join(SOURCE_FILE);
    let mut file = File::create(&marker).map_err(|e| io(&marker, e))?;
    file.write_all(format!("{REPO}\n{tag}\n").as_bytes()).and_then(|()| file.sync_all()).map_err(|e| io(&marker, e))?;
    sync_dir(root);
    Ok(())
}

/// Flushes the filesystem holding `path` (one `syncfs`, not a call per
/// file of a 600 MB tree).
fn sync_filesystem(path: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        rustix::fs::syncfs(File::open(path)?).map_err(std::io::Error::from)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = path;
        rustix::fs::sync();
        Ok(())
    }
}

/// Makes renames in `dir` durable.
fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

/// What extraction accepts.
#[derive(Copy, Clone, Debug)]
pub struct Limits {
    pub entries: usize,
    pub bytes: u64,
}

/// skwir's: far above a release's (2,010 entries, 611 MB in 0.9.3).
pub const LIMITS: Limits = Limits { entries: MAX_ENTRIES, bytes: MAX_UNPACKED_BYTES };

fn unsafe_entry(path: &Path) -> String {
    tf("The skwir download holds an entry Mandara doesn't install ({path}), so it wasn't installed", &[("path", &path.display())])
}

fn too_large() -> String {
    t("The skwir download is larger than Mandara accepts, so it wasn't installed").to_string()
}

/// A path inside the archive's folder: relative, without `..`.
fn inside(path: &Path) -> bool {
    path.components().next().is_some() && path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// How a tarball is compressed, from its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    Gzip,
    /// zstd (pure Rust, a window of at most 128 MiB: skwir's `--long=27`).
    Zstd,
}

impl Compression {
    pub fn of(file: &str) -> Option<Compression> {
        if file.ends_with(".tar.gz") {
            Some(Compression::Gzip)
        } else if file.ends_with(ZST_SUFFIX) {
            Some(Compression::Zstd)
        } else {
            None
        }
    }
}

/// Extracts the tarball at `archive` (gzip or zstd, by its name) into the new folder `into`:
/// folders, files and symbolic links only. A link must be relative and
/// never step up (`..`), so every link, and every file written through
/// one, stays inside `into`. Hard links, devices, FIFOs and sparse files
/// are refused, as are absolute and `..` paths and archives above
/// `limits`.
pub fn unpack(archive: &Path, into: &Path, limits: &Limits) -> Result<(), String> {
    fs::create_dir(into).map_err(|e| format!("{}: {e}", into.display()))?;
    let file = BufReader::new(File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?);
    let decoder: Box<dyn std::io::Read> = match Compression::of(&archive.file_name().unwrap_or_default().to_string_lossy()) {
        Some(Compression::Zstd) => Box::new(ruzstd::decoding::StreamingDecoder::new(file).map_err(|e| format!("{}: {e}", archive.display()))?),
        _ => Box::new(flate2::read::GzDecoder::new(file)),
    };
    let mut tar = crate::bounded_tar::BoundedTar::new(decoder);
    tar.archive_mut().set_preserve_permissions(false);
    tar.archive_mut().set_unpack_xattrs(false);
    let mut total = 0u64;
    for (count, entry) in tar.entries().map_err(|e| e.to_string())?.enumerate() {
        if count >= limits.entries {
            return Err(too_large());
        }
        let mut entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.header().entry_type();
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        if matches!(kind, tar::EntryType::XGlobalHeader | tar::EntryType::XHeader | tar::EntryType::GNULongName | tar::EntryType::GNULongLink) {
            continue;
        }
        if !inside(&path) {
            return Err(unsafe_entry(&path));
        }
        let dest = into.join(&path);
        let parent_ready = |dest: &Path| dest.parent().map_or(Ok(()), fs::create_dir_all).map_err(|e| e.to_string());
        if kind.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        } else if kind == tar::EntryType::Regular || kind == tar::EntryType::Continuous {
            total = total.saturating_add(entry.size());
            if total > limits.bytes {
                return Err(too_large());
            }
            parent_ready(&dest)?;
            entry.unpack(&dest).map_err(|e| format!("{}: {e}", path.display()))?;
        } else if kind.is_symlink() {
            let target = entry.link_name().map_err(|e| e.to_string())?.map(|t| t.into_owned()).unwrap_or_default();
            if !inside(&target) {
                return Err(unsafe_entry(&path));
            }
            parent_ready(&dest)?;
            if fs::symlink_metadata(&dest).is_ok() {
                fs::remove_file(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
            std::os::unix::fs::symlink(&target, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        } else {
            return Err(unsafe_entry(&path));
        }
    }
    Ok(())
}

/// The release's own folder: the one top-level folder the tarball wraps
/// everything in, else `tree` itself.
fn top_folder(tree: &Path) -> Result<PathBuf, String> {
    let entries: Vec<PathBuf> = fs::read_dir(tree).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    match entries.as_slice() {
        [one] if fs::symlink_metadata(one).is_ok_and(|m| m.is_dir()) => Ok(one.clone()),
        _ => Ok(tree.to_path_buf()),
    }
}

/// The folder holds skwir's program.
fn check_program(root: &Path) -> Result<(), String> {
    let binary = root.join(BINARY);
    let mut magic = [0u8; 4];
    let is_program = fs::symlink_metadata(&binary).is_ok_and(|m| m.is_file()) && File::open(&binary).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && magic == ELF_MAGIC;
    if is_program { Ok(()) } else { Err(t("The skwir download has no skwir program, so it wasn't installed").to_string()) }
}

/// Removes `share/skwir/channel`, so this copy never checks for updates
/// and nobody is told twice; refuses the copy if it stays.
pub fn remove_channel(root: &Path) -> Result<(), String> {
    for rel in CHANNEL_FILES {
        let path = root.join(rel);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
        .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    match CHANNEL_FILES.iter().map(|rel| root.join(rel)).find(|p| fs::symlink_metadata(p).is_ok()) {
        Some(left) => Err(format!("{}: still there", left.display())),
        None => Ok(()),
    }
}

/// Swaps `new` in for `target`: `target` is renamed into `work` first and
/// put back if `new` can't take its place; removed once `new` is there.
pub fn swap(new: &Path, target: &Path, work: &Path) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let previous = work.join("previous");
    let had = match fs::symlink_metadata(target) {
        Ok(_) => {
            fs::rename(target, &previous).map_err(|e| io(target, e))?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io(target, e)),
    };
    if let Err(e) = fs::rename(new, target) {
        if had && let Err(back) = fs::rename(&previous, target) {
            tracing::error!("skwir: putting {} back failed: {back}", target.display());
        }
        return Err(io(target, e));
    }
    if had {
        remove_tree(&previous);
    }
    Ok(())
}

/// `path` as one word of a desktop entry's `Exec`: as it is when plain,
/// else quoted and escaped (the Desktop Entry spec's rules, then the
/// string escape of the file). `None` for a path no entry can hold.
pub fn exec_word(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    if text.chars().all(|c| c.is_ascii_alphanumeric() || "/._+-,:@".contains(c)) {
        return Some(text.to_string());
    }
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    Some(quoted)
}

/// skwir's desktop entry `text` with every `Exec` / `TryExec` that runs
/// `skwir` pointing at `program` (an [`exec_word`]), marked as Mandara's.
pub fn bundled_entry(text: &str, program: &str) -> String {
    let mut out = String::with_capacity(text.len() + program.len() * 2 + ENTRY_MARK.len());
    for line in text.lines() {
        if line.trim() == ENTRY_MARK {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && matches!(key.trim(), "Exec" | "TryExec")
        {
            let value = value.trim_start();
            let (word, rest) = value.split_once(' ').unwrap_or((value, ""));
            if word == NAME || word.ends_with("/skwir") {
                out.push_str(key.trim());
                out.push('=');
                out.push_str(program);
                if !rest.is_empty() {
                    out.push(' ');
                    out.push_str(rest);
                }
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
        if line.trim() == DESKTOP_GROUP {
            out.push_str(ENTRY_MARK);
            out.push('\n');
        }
    }
    out
}

/// Writes `bytes` to `path` through a temporary file beside it.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let tmp = path.with_file_name(format!(".{}.mandara-new", path.file_name().unwrap_or_default().to_string_lossy()));
    let mut file = File::create(&tmp).map_err(io)?;
    file.write_all(bytes).map_err(io)?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io(e)
    })
}

/// skwir's desktop entries and icon in the data folder, from the installed
/// copy. An entry Mandara didn't write is kept as it is.
fn install_entries(layout: &Layout) -> Result<(), String> {
    let program = exec_word(&layout.binary()).ok_or_else(|| tf("skwir can't be started from {path}", &[("path", &layout.binary().display())]))?;
    for id in DESKTOP_ENTRIES {
        let Ok(text) = fs::read_to_string(layout.dir.join(APPLICATIONS).join(id)) else { continue };
        let dest = layout.entry(id);
        if dest.exists() && !marked(&dest) {
            tracing::info!("skwir: keeping {}, which Mandara didn't write", dest.display());
            continue;
        }
        write_file(&dest, bundled_entry(&text, &program).as_bytes())?;
    }
    if let Ok(icon) = fs::read(layout.dir.join(TARBALL_SHARE).join(ICON)) {
        write_file(&layout.icon(), &icon)?;
    }
    Ok(())
}

/// Removes Mandara's copy of skwir, its desktop entries and its icon
/// (only on request: never as a side effect of switching it off).
pub fn remove(layout: &Layout) -> Result<(), String> {
    let _lock = layout.lock()?;
    if fs::symlink_metadata(&layout.dir).is_err() {
        return Err(t("Mandara hasn't installed skwir").to_string());
    }
    for id in DESKTOP_ENTRIES {
        let entry = layout.entry(id);
        if marked(&entry) {
            fs::remove_file(&entry).map_err(|e| format!("{}: {e}", entry.display()))?;
        }
    }
    integrate::remove(layout, &layout.portals)?;
    integrate::stop_daemon(&layout.dir);
    let icon = layout.icon();
    if fs::read(&icon).ok().is_some_and(|bytes| fs::read(layout.dir.join(TARBALL_SHARE).join(ICON)).ok().as_deref() == Some(bytes.as_slice())) {
        let _ = fs::remove_file(&icon);
    }
    // Renamed aside first, so a half-removed folder is never taken for an
    // install.
    let work = WorkDir::new(&layout.parent(), WORK_PREFIXES[2])?;
    fs::rename(&layout.dir, work.path().join("previous")).map_err(|e| format!("{}: {e}", layout.dir.display()))?;
    forget_check();
    Ok(())
}

pub mod integrate;
pub mod signed;
pub mod tree;

#[cfg(test)]
mod tests;
