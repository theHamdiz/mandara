//! What the apps Mandara brings along on a home-folder install share:
//! skwir, its Files app ([`super::skwir`]), Playhead, its Music app
//! ([`super::playhead`]), and con, a terminal you can add ([`super::con`]).
//! An app is a folder of its own in Mandara's data folder, made from the
//! newest release that carries its Linux tarball and checksums: streamed to a file, checked, extracted into a
//! staging folder that accepts nothing unsafe, then swapped in whole. A
//! failure at any step keeps the installed copy. Mandara leaves an app
//! alone when it is switched off, when a package manager owns Mandara, and
//! when you installed the app yourself ([`Blocked`]).

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use mandara_i18n::tf;
use serde::{Deserialize, Serialize};

use super::install::Install;
use super::{AssetJson, Download, MIN_INTERVAL, Progress, asset_url, con, fetch, now_secs, playhead, skwir, tarball, unexpected};

/// What tells one app from another here.
pub struct App {
    /// Its name, and the key of its announcements.
    pub name: &'static str,
    /// Its GitHub repository.
    pub repo: &'static str,
    /// Its program, inside its folder.
    pub binary: &'static str,
    /// In its folder: which release it holds (the repository, then the
    /// tag). Written last, once the rest of the copy is on disk.
    pub source_file: &'static str,
    /// Beside its folder: held while it is installed, updated or removed.
    pub lock_file: &'static str,
    /// The work folders beside its folder (downloads, staging, a removed
    /// copy): `tempfile` names them `<prefix><random>`.
    pub work_prefixes: [&'static str; 3],
    /// The last check's answer, in the cache folder.
    pub cache_file: &'static str,
    /// Which systems it has no build for (a catalog key with `{app}`).
    pub unsupported: &'static str,
    /// Its newest usable release in a `releases` list.
    pub pick: fn(&[u8]) -> Result<Option<Release>, String>,
    /// Whether a saved answer still holds, beyond being for the installed
    /// copy.
    pub cache_holds: fn(&Update) -> bool,
}

impl App {
    /// The release in the folder `dir`, when Mandara installed it.
    pub fn installed(&self, dir: &Path) -> Option<String> {
        let text = fs::read_to_string(dir.join(self.source_file)).ok()?;
        let mut lines = text.lines();
        (lines.next()? == self.repo).then(|| lines.next().unwrap_or_default().trim().trim_start_matches('v').to_string()).filter(|v| !v.is_empty())
    }

    /// Whether the folder `dir` is a copy Mandara put there: its marker
    /// names the app's repository.
    pub(super) fn owns(&self, dir: &Path) -> bool {
        fs::read_to_string(dir.join(self.source_file)).is_ok_and(|text| text.lines().next() == Some(self.repo))
    }

    /// Takes the install lock in the folder `parent`, or says the app is
    /// busy. `target` is the app's folder there: a copy an interrupted swap
    /// left aside goes back to it.
    pub(super) fn lock(&self, parent: &Path, target: &Path) -> Result<InstallLock, String> {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        let path = parent.join(self.lock_file);
        let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).map_err(|_| tf("{app} is already being installed or updated", &[("app", &self.name)]))?;
        let lock = InstallLock(file);
        // Holding the lock, no other run owns a work folder: any still here
        // is what an interrupted one (Ctrl-C, a kill, logging out) left.
        put_back(self, parent, target);
        clean_leftovers(self, parent);
        Ok(lock)
    }

    fn cache_path(&self) -> PathBuf {
        mandara_config::paths::cache_dir().join(self.cache_file)
    }

    /// The last answer, if it is for the installed copy (no network).
    pub fn cached(&self, status: &Status) -> Option<Update> {
        if !status.managed() {
            return None;
        }
        let u: Update = serde_json::from_slice(&fs::read(self.cache_path()).ok()?).ok()?;
        self.still_valid(&u, status).then_some(u)
    }

    /// Whether the saved answer `u` still holds.
    pub(super) fn still_valid(&self, u: &Update, status: &Status) -> bool {
        u.installed == status.installed && (self.cache_holds)(u)
    }

    /// Checks for the newest release, unless Mandara leaves the app alone
    /// (`Ok(None)`, and no request is made: switching it off stops the
    /// checks). Without `force`, an answer younger than `interval` is
    /// reused.
    pub fn check(&self, status: &Status, force: bool, interval: Duration) -> Result<Option<Update>, String> {
        if !status.managed() {
            return Ok(None);
        }
        if !force
            && let Some(u) = self.cached(status)
            && now_secs().saturating_sub(u.checked_at) < interval.max(MIN_INTERVAL).as_secs()
        {
            return Ok(Some(u));
        }
        let u = check_with(self, &super::api_base(), status.installed.as_deref())?;
        let path = self.cache_path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Err(error) = mandara_config::store::write_atomic(&path, &serde_json::to_vec(&u).map_err(|e| e.to_string())?) {
            tracing::warn!("saving the {} update check: {error:#}", self.name);
        }
        Ok(Some(u))
    }

    pub(super) fn forget_check(&self) {
        let _ = fs::remove_file(self.cache_path());
    }

    /// Records that `u`'s version was announced; `true` the first time.
    pub fn first_announcement(&self, u: &Update) -> bool {
        super::first_announcement(self.name, &u.release.version)
    }

    /// The status, from whether it is switched on, has a build for this
    /// system (`supported`), and the copy it finds that isn't Mandara's.
    /// That and who owns Mandara are only looked up when needed.
    pub(super) fn status(&self, dir: &Path, enabled: bool, supported: bool, other: impl FnOnce(&[PathBuf]) -> Option<PathBuf>) -> Status {
        let blocked = if !enabled {
            Some(Blocked::Off)
        } else if !supported {
            Some(Blocked::Unsupported)
        } else {
            let data_dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| DEFAULT_DATA_DIRS.to_string());
            let data_dirs: Vec<PathBuf> = std::env::split_paths(&data_dirs).collect();
            decide(enabled, true, &super::install::detect(), other(&data_dirs))
        };
        Status { installed: self.installed(dir), blocked }
    }
}

/// The program `name` on `path_var` (or in a system bin folder) that isn't
/// in the folder `dir`, even through a link.
pub(super) fn other_program(name: &str, dir: &Path, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let ours = fs::canonicalize(dir).ok();
    let program = mandara_install::host::find_program(name, path_var)?;
    let real = fs::canonicalize(&program).unwrap_or_else(|_| program.clone());
    ours.as_ref().is_none_or(|dir| !real.starts_with(dir)).then_some(program)
}

/// Read granularity while hashing.
pub(super) const HASH_CHUNK: usize = 64 << 10;

/// First bytes of an ELF executable.
pub(super) const ELF_MAGIC: &[u8] = b"\x7fELF";

/// The system's data folders when `$XDG_DATA_DIRS` is unset.
pub(super) const DEFAULT_DATA_DIRS: &str = "/usr/local/share:/usr/share";

/// The `.tar.zst` of a release (from skwir 0.10.0).
pub(super) const ZST_SUFFIX: &str = ".tar.zst";

/// Largest release list read.
pub(super) const MAX_JSON_BYTES: u64 = 4 << 20;

/// Releases inspected (newest first) for the newest usable one.
pub(super) const RELEASES_PER_PAGE: u32 = 10;

/// The whole tarball download, on a slow connection too.
pub(super) const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// The held install lock. Closing the file alone would keep it a moment
/// longer whenever another thread is starting a program: until that child
/// execs it holds a copy of the descriptor, and the lock lives until the
/// last copy closes. Unlocking releases it whoever else has a copy.
pub(super) struct InstallLock(File);

impl Drop for InstallLock {
    fn drop(&mut self) {
        // Closing the file right after is the fallback.
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

/// Why Mandara leaves an app alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", content = "detail", rename_all = "kebab-case")]
pub enum Blocked {
    /// Its switch in `[apps]` is off.
    Off,
    /// It has no build for this system.
    Unsupported,
    /// Mandara came from a package manager (its name, when known): that
    /// manager installs and updates the app too.
    Packaged(String),
    /// Mandara's binary isn't in a folder you can write.
    NotHome(PathBuf),
    /// Another copy is installed (where).
    System(PathBuf),
}

impl Blocked {
    /// What it means, for Studio and the CLI.
    pub fn note(&self, app: &App) -> String {
        match self {
            Blocked::Off => tf("{app} is switched off: Mandara doesn't install, check or update it", &[("app", &app.name)]),
            Blocked::Unsupported => tf(app.unsupported, &[("app", &app.name)]),
            Blocked::Packaged(_) => tf("Your package manager installs and updates {app}, along with Mandara", &[("app", &app.name)]),
            Blocked::NotHome(_) => tf("Mandara isn't installed in your home folder, so it leaves {app} to you", &[("app", &app.name)]),
            Blocked::System(path) => tf("Mandara uses the {app} already installed ({path}) and doesn't install a second copy", &[("app", &app.name), ("path", &path.display())]),
        }
    }
}

/// Whether Mandara manages an app, from what was found (no I/O).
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
    /// Mandara installs, checks and updates the app.
    pub fn managed(&self) -> bool {
        self.blocked.is_none()
    }
}

/// A release to install.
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
    /// What else Mandara may download from it (skwir's signatures,
    /// `update.json`, `.tar.zst` and patch sets).
    #[serde(default)]
    pub assets: Vec<Download>,
}

impl Release {
    /// The asset named `file`.
    pub fn asset(&self, file: &str) -> Option<&Download> {
        self.assets.iter().find(|a| a.file == file)
    }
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

/// Which of a project's releases count, and what their files are called.
pub struct Rules {
    /// The Linux tarball of a version.
    pub archive_name: fn(&str) -> String,
    /// The checksums that list it.
    pub sums_file: &'static str,
    /// Whether a version counts.
    pub accepts: fn(&semver::Version) -> bool,
    /// Which of the other assets to keep.
    pub wanted: fn(&str) -> bool,
}

impl Rules {
    /// Final versions only, with a `SHA256SUMS`.
    pub fn finals(archive_name: fn(&str) -> String, wanted: fn(&str) -> bool) -> Rules {
        Rules { archive_name, sums_file: super::SUMS_FILE, accepts: |v| v.pre.is_empty(), wanted }
    }
}

/// The newest release in a `releases` list that is published (no draft),
/// not marked as a pre-release, of a version `rules` accepts, and carries
/// the Linux tarball and its checksums.
pub fn pick_release(body: &[u8], rules: &Rules) -> Result<Option<Release>, String> {
    let list: Vec<ReleaseJson> = serde_json::from_slice(body).map_err(unexpected)?;
    let usable = list.into_iter().filter(|r| !r.draft && !r.prerelease).filter_map(|r| {
        let version = semver::Version::parse(r.tag_name.trim().trim_start_matches('v')).ok().filter(rules.accepts)?;
        let file = (rules.archive_name)(&version.to_string());
        let (url, size) = asset_url(&r.assets, &file)?;
        let (sums_url, _) = asset_url(&r.assets, rules.sums_file)?;
        let assets = r.assets.iter().filter(|a| (rules.wanted)(&a.name)).map(|a| Download { file: a.name.clone(), url: a.browser_download_url.clone(), size: a.size, sha256: None }).collect();
        Some((version.clone(), Release { tag: r.tag_name, version: version.to_string(), notes_url: r.html_url, archive: Download { file, url, size, sha256: None }, sums_url, assets }))
    });
    Ok(usable.max_by(|a, b| a.0.cmp(&b.0)).map(|(_, release)| release))
}

/// `latest` is newer than `installed` (an unreadable version: whenever
/// they differ).
pub(super) fn newer(latest: &str, installed: &str) -> bool {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v'));
    match (parse(latest), parse(installed)) {
        (Ok(l), Ok(i)) => l.cmp_precedence(&i).is_gt(),
        _ => latest.trim_start_matches('v') != installed.trim_start_matches('v'),
    }
}

/// What a check found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// Mandara's copy, when installed.
    pub installed: Option<String>,
    pub release: Release,
    /// Not installed yet, or a newer release.
    pub available: bool,
    pub checked_at: u64,
}

/// Refuses an address nothing may be downloaded from: only https counts,
/// and plain http to this computer (tests, a mirror of yours). An app
/// whose checksums aren't signed is only as safe as the way they came.
pub(super) fn secure(url: &str) -> Result<(), String> {
    let uri = url.parse::<ureq::http::Uri>().ok();
    let safe = uri.as_ref().is_some_and(|uri| match uri.scheme_str() {
        Some("https") => true,
        Some("http") => matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    });
    if safe { Ok(()) } else { Err(tf("{url} isn't a secure address (https), so nothing was downloaded", &[("url", &url)])) }
}

/// Asks `api` for the app's newest release (no cache).
pub fn check_with(app: &App, api: &str, installed: Option<&str>) -> Result<Update, String> {
    secure(api)?;
    let body = fetch::get(&format!("{api}/repos/{}/releases?per_page={RELEASES_PER_PAGE}", app.repo), MAX_JSON_BYTES, &|_| {}).map_err(String::from)?;
    let release = (app.pick)(&body)?.ok_or_else(|| tf("{app} has no release for this system yet", &[("app", &app.name)]))?;
    let available = installed.is_none_or(|v| newer(&release.version, v));
    Ok(Update { installed: installed.map(str::to_string), release, available, checked_at: now_secs() })
}

/// Streams `asset` to the new file `path`, at most `limit` bytes; the size
/// must be the published one. `Err` holds why, and the bytes received.
pub(super) fn download(app: &App, asset: &Download, path: &Path, limit: u64, progress: &dyn Fn(Progress)) -> Result<u64, (String, u64)> {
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
        return Err(failed(tf("{file} doesn't match {app}'s SHA256SUMS, so it wasn't installed", &[("app", &app.name), ("file", &asset.file)])));
    }
    Ok(downloaded)
}

/// SHA-256 of the file at `path`, read in chunks.
pub(super) fn sha256_file(path: &Path) -> std::io::Result<String> {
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
pub fn verify_file(app: &App, path: &Path, sums: &str, file: &str) -> Result<(), String> {
    let want = mandara_delta::sha256sums_lookup(sums, file).ok_or_else(|| tf("{file} isn't listed in {app}'s SHA256SUMS, so it wasn't installed", &[("app", &app.name), ("file", &file)]))?;
    let got = sha256_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !got.eq_ignore_ascii_case(&want) {
        return Err(tf("{file} doesn't match {app}'s SHA256SUMS, so it wasn't installed", &[("app", &app.name), ("file", &file)]));
    }
    Ok(())
}

/// A work folder beside the install, removed when dropped even where a
/// copy made in it holds read-only (`555`) folders.
pub(super) struct WorkDir(tempfile::TempDir);

impl WorkDir {
    pub(super) fn new(parent: &Path, prefix: &str) -> Result<WorkDir, String> {
        tempfile::Builder::new().prefix(prefix).tempdir_in(parent).map(WorkDir).map_err(|e| format!("{}: {e}", parent.display()))
    }

    pub(super) fn path(&self) -> &Path {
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
pub(super) fn make_removable(root: &Path) {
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
pub(super) fn remove_tree(root: &Path) {
    make_removable(root);
    match fs::remove_dir_all(root) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("removing {}: {e}", root.display()),
    }
}

/// Puts the installed copy back when a run was cut short between
/// [`swap`]'s two renames: `target` is gone and the copy it held waits as
/// [`PREVIOUS`] in a work folder (call with the install lock held). A copy
/// you removed isn't brought back.
pub(super) fn put_back(app: &App, dir: &Path, target: &Path) {
    if !fs::symlink_metadata(target).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return;
    }
    let [downloads, staging, _removed] = app.work_prefixes;
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let previous = entry.path().join(PREVIOUS);
        if !(name.starts_with(downloads) || name.starts_with(staging)) || !entry.file_type().is_ok_and(|t| t.is_dir()) || !app.owns(&previous) {
            continue;
        }
        match fs::rename(&previous, target) {
            Ok(()) => {
                sync_dir(dir);
                tracing::info!("{}: put back {}, which an interrupted update had moved aside", app.name, target.display());
                return;
            }
            Err(e) => tracing::warn!("{}: putting {} back: {e}", app.name, target.display()),
        }
    }
}

/// Removes the work folders interrupted runs left in `dir` (call with the
/// install lock held). Anything else there is kept.
pub(super) fn clean_leftovers(app: &App, dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !app.work_prefixes.iter().any(|p| name.starts_with(p) && name.len() > p.len()) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        make_removable(&entry.path());
        match fs::remove_dir_all(entry.path()) {
            Ok(()) => tracing::info!("{}: removed {}, left by an interrupted run", app.name, entry.path().display()),
            Err(e) => tracing::warn!("{}: removing {}: {e}", app.name, entry.path().display()),
        }
    }
}

/// Makes the staged copy at `root` durable, then marks it as the release
/// `tag`: `sync` puts the extracted files on disk first, and the marker
/// (synced too) is written last, so a copy cut short by a crash never says
/// it's installed.
pub fn seal(app: &App, root: &Path, tag: &str, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    sync(root).map_err(|e| io(root, e))?;
    let marker = root.join(app.source_file);
    let mut file = File::create(&marker).map_err(|e| io(&marker, e))?;
    file.write_all(format!("{}\n{tag}\n", app.repo).as_bytes()).and_then(|()| file.sync_all()).map_err(|e| io(&marker, e))?;
    sync_dir(root);
    Ok(())
}

/// Flushes the filesystem holding `path` (one `syncfs`, not a call per
/// file of a 600 MB tree).
pub(super) fn sync_filesystem(path: &Path) -> std::io::Result<()> {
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
pub(super) fn sync_dir(dir: &Path) {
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

pub(super) fn unsafe_entry(app: &App, path: &Path) -> String {
    tf("The {app} download holds an entry Mandara doesn't install ({path}), so it wasn't installed", &[("app", &app.name), ("path", &path.display())])
}

pub(super) fn too_large(app: &App) -> String {
    tf("The {app} download is larger than Mandara accepts, so it wasn't installed", &[("app", &app.name)])
}

/// A path inside the archive's folder: relative, without `..`.
pub(super) fn inside(path: &Path) -> bool {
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
pub fn unpack(app: &App, archive: &Path, into: &Path, limits: &Limits) -> Result<(), String> {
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
            return Err(too_large(app));
        }
        let mut entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.header().entry_type();
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        if matches!(kind, tar::EntryType::XGlobalHeader | tar::EntryType::XHeader | tar::EntryType::GNULongName | tar::EntryType::GNULongLink) {
            continue;
        }
        if !inside(&path) {
            return Err(unsafe_entry(app, &path));
        }
        let dest = into.join(&path);
        let parent_ready = |dest: &Path| dest.parent().map_or(Ok(()), fs::create_dir_all).map_err(|e| e.to_string());
        if kind.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        } else if kind == tar::EntryType::Regular || kind == tar::EntryType::Continuous {
            total = total.saturating_add(entry.size());
            if total > limits.bytes {
                return Err(too_large(app));
            }
            parent_ready(&dest)?;
            entry.unpack(&dest).map_err(|e| format!("{}: {e}", path.display()))?;
        } else if kind.is_symlink() {
            let target = entry.link_name().map_err(|e| e.to_string())?.map(|t| t.into_owned()).unwrap_or_default();
            if !inside(&target) {
                return Err(unsafe_entry(app, &path));
            }
            parent_ready(&dest)?;
            if fs::symlink_metadata(&dest).is_ok() {
                fs::remove_file(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
            std::os::unix::fs::symlink(&target, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        } else {
            return Err(unsafe_entry(app, &path));
        }
    }
    Ok(())
}

/// The release's own folder: the one top-level folder the tarball wraps
/// everything in, else `tree` itself.
pub(super) fn top_folder(tree: &Path) -> Result<PathBuf, String> {
    let entries: Vec<PathBuf> = fs::read_dir(tree).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    match entries.as_slice() {
        [one] if fs::symlink_metadata(one).is_ok_and(|m| m.is_dir()) => Ok(one.clone()),
        _ => Ok(tree.to_path_buf()),
    }
}

/// The folder holds the app's program.
pub(super) fn check_program(app: &App, root: &Path) -> Result<(), String> {
    let binary = root.join(app.binary);
    let mut magic = [0u8; 4];
    let is_program = fs::symlink_metadata(&binary).is_ok_and(|m| m.is_file()) && File::open(&binary).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && magic == ELF_MAGIC;
    if is_program { Ok(()) } else { Err(tf("The {app} download has no {app} program, so it wasn't installed", &[("app", &app.name)])) }
}

/// The replaced copy, in the work folder of the run that moved it there.
pub(super) const PREVIOUS: &str = "previous";

/// Swaps `new` in for `target`: `target` is renamed into `work` first and
/// put back if `new` can't take its place; removed once `new` is there.
pub fn swap(new: &Path, target: &Path, work: &Path) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let previous = work.join(PREVIOUS);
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
            tracing::error!("putting {} back failed: {back}", target.display());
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

/// Writes `bytes` to `path` through a temporary file beside it.
pub(super) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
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

/// The apps, for the places that treat them alike (Studio, the update
/// checks, `mandara update` and the installer's questions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bundled {
    Skwir,
    Playhead,
    Con,
}

impl Bundled {
    pub const ALL: [Bundled; 3] = [Bundled::Skwir, Bundled::Playhead, Bundled::Con];

    pub fn app(self) -> &'static App {
        match self {
            Bundled::Skwir => &skwir::APP,
            Bundled::Playhead => &playhead::PLAYHEAD.app,
            Bundled::Con => &con::CON.app,
        }
    }

    /// Whether only you add it: nothing installs it by itself, and it isn't
    /// brought up where it isn't installed.
    pub fn optional(self) -> bool {
        matches!(self, Bundled::Con)
    }

    /// Its key in `[apps]`, and its word in `mandara update`.
    pub fn key(self) -> &'static str {
        match self {
            Bundled::Skwir => "skwir",
            Bundled::Playhead => "playhead",
            Bundled::Con => "con",
        }
    }

    /// Whether its switch in `[apps]` is on.
    pub fn enabled(self, apps: &mandara_config::apps::AppsConfig) -> bool {
        match self {
            Bundled::Skwir => apps.skwir,
            Bundled::Playhead => apps.playhead,
            Bundled::Con => apps.con,
        }
    }

    /// Reads the disk and may ask the package manager who owns Mandara:
    /// call it off the UI thread.
    pub fn status(self, enabled: bool) -> Status {
        match self {
            Bundled::Skwir => skwir::status(enabled),
            Bundled::Playhead => playhead::status(enabled),
            Bundled::Con => con::status(enabled),
        }
    }

    /// Where a plain tarball app's copy is (skwir has a layout of its own).
    fn tarball(self) -> Option<tarball::Layout> {
        match self {
            Bundled::Skwir => None,
            Bundled::Playhead => Some(tarball::Layout::current(&playhead::PLAYHEAD)),
            Bundled::Con => Some(tarball::Layout::current(&con::CON)),
        }
    }

    /// The folder and the program of Mandara's copy.
    pub fn place(self) -> (PathBuf, PathBuf) {
        match self.tarball() {
            Some(layout) => (layout.dir.clone(), layout.binary()),
            None => (skwir::Layout::current().dir, skwir::Layout::current().binary()),
        }
    }

    /// The command that opens Mandara's copy, as the app menu does: with
    /// the options its entry gives it.
    pub fn open_argv(self) -> Vec<String> {
        let program = self.place().1.to_string_lossy().into_owned();
        self.tarball()
            .and_then(|layout| std::fs::read_to_string(layout.data_home.join("applications").join(layout.spec.desktop_entry)).ok())
            .map(|text| mandara_config::apps::exec_words(&mandara_config::apps::parse_desktop("", &text).exec))
            .filter(|words| words.first() == Some(&program))
            .unwrap_or_else(|| vec![program])
    }

    /// The version Mandara installed, if any.
    pub fn installed(self) -> Option<String> {
        self.app().installed(&self.place().0)
    }

    /// Installs `u`, unless another copy (or a package manager's Mandara)
    /// turned up since the check. Whether its switch is on is the caller's
    /// to say.
    pub fn apply(self, u: &Update, progress: &dyn Fn(Progress)) -> Result<super::ApplyReport, String> {
        if let Some(blocked) = self.status(true).blocked {
            return Err(blocked.note(self.app()));
        }
        match self.tarball() {
            Some(layout) => tarball::apply(u, &layout, progress),
            None => skwir::apply(u, &skwir::Layout::current(), progress),
        }
    }

    pub fn repair(self) -> Result<Option<String>, String> {
        match self.tarball() {
            Some(layout) => tarball::repair(&layout),
            None => skwir::repair(&skwir::Layout::current()),
        }
    }

    pub fn remove(self) -> Result<(), String> {
        match self.tarball() {
            Some(layout) => tarball::remove(&layout),
            None => skwir::remove(&skwir::Layout::current()),
        }
    }
}
