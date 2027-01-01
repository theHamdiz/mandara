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

use std::fs;
use std::path::{Path, PathBuf};

use mandara_i18n::{t, tf};

use super::bundled::{App, InstallLock, Limits, MAX_JSON_BYTES, WorkDir, ZST_SUFFIX, check_program, download, exec_word, other_program, remove_tree, seal, sha256_file, swap, sync_dir, sync_filesystem, top_folder, unpack, verify_file, write_file};
pub use super::bundled::{Release, Status};
use super::{ApplyReport, Download, Method, Progress, fetch};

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
/// skwir's desktop entries (the app, and its file viewer), in the tarball's
/// `usr/share/applications`.
pub const DESKTOP_ENTRIES: [&str; 2] = ["org.skwir.skwir.desktop", "org.skwir.skwir.view.desktop"];
/// Where they go, below the data folder.
const APPLICATIONS_DIR: &str = "applications";
const APPLICATIONS: &str = "usr/share/applications";
/// skwir's icon, in the tarball and below the data folder.
const ICON: &str = "icons/hicolor/scalable/apps/org.skwir.skwir.svg";
pub(crate) const TARBALL_SHARE: &str = "usr/share";
/// Marks the desktop entries Mandara wrote (only those are replaced or
/// removed).
pub const ENTRY_MARK: &str = "X-Mandara-Bundled=skwir";
const DESKTOP_GROUP: &str = "[Desktop Entry]";
/// Largest `SHA256SUMS` read (0.9.3's is 8 KB).
const MAX_SUMS_BYTES: u64 = 1 << 20;
/// Largest tarball downloaded (0.9.3's is 239 MB).
const MAX_ARCHIVE_BYTES: u64 = 1 << 30;
/// Largest unpacked total (0.9.3 unpacks to 611 MB).
const MAX_UNPACKED_BYTES: u64 = 3 << 30;
/// Most entries extracted (0.9.3 has 2,010).
const MAX_ENTRIES: usize = 100_000;
/// A patch set's file name ends so.
const SET_SUFFIX: &str = ".patch.tar";

/// skwir, for the code it shares with the other apps.
pub const APP: App = App {
    name: NAME,
    repo: REPO,
    binary: BINARY,
    source_file: mandara_install::files::SKWIR_SOURCE_FILE,
    lock_file: ".skwir.lock",
    work_prefixes: [".skwir-download-", ".skwir-staging-", ".skwir-removed-"],
    cache_file: "skwir-update.json",
    unsupported: mandara_i18n::tk("{app} publishes its Linux build for 64-bit Intel and AMD systems with glibc only"),
    pick: pick_release,
    cache_holds: assets_known,
};

/// skwir's newest usable release in a `releases` list.
pub fn pick_release(body: &[u8]) -> Result<Option<Release>, String> {
    super::bundled::pick_release(body, &super::bundled::Rules::finals(archive_name, wanted))
}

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
        self.data_home.join(APPLICATIONS_DIR).join(id)
    }

    fn icon(&self) -> PathBuf {
        self.data_home.join(ICON)
    }

    /// The installed release's version (`0.9.3`), when Mandara installed it.
    pub fn installed(&self) -> Option<String> {
        APP.installed(&self.dir)
    }

    fn lock(&self) -> Result<InstallLock, String> {
        APP.lock(&self.parent(), &self.dir)
    }
}

/// The status for `[apps] skwir = enabled` (reads the disk and may ask the
/// package manager who owns Mandara: call it off the UI thread).
pub fn status(enabled: bool) -> Status {
    let layout = Layout::current();
    APP.status(&layout.dir, enabled, supported(), |data_dirs| other_copy(&layout, std::env::var_os("PATH").as_deref(), data_dirs))
}

/// A skwir Mandara didn't install: `skwir` on `path_var` (or in a system
/// bin folder), a system desktop entry in `data_dirs`, or one in your own
/// data folder without Mandara's mark.
pub fn other_copy(layout: &Layout, path_var: Option<&std::ffi::OsStr>, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(program) = other_program(NAME, &layout.dir, path_var) {
        return Some(program);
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

/// Whether Mandara may download the asset named `name`.
fn wanted(name: &str) -> bool {
    [signed::ED25519_SIG, signed::SLH_DSA_SIG, signed::MANIFEST].contains(&name) || (name.starts_with("skwir-") && (name.ends_with(ZST_SUFFIX) || name.ends_with(SET_SUFFIX)))
}

impl super::bundled::Update {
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

/// Whether a saved answer still holds: not when it was saved by a Mandara
/// that kept no other asset of a signed release (its signatures unknown,
/// it would read as unsigned).
fn assets_known(u: &super::bundled::Update) -> bool {
    !(u.release.assets.is_empty() && signed::must_be_signed(&u.release.version))
}

/// Installs or updates skwir to `u`'s release. `SHA256SUMS` first, with
/// both of skwir's signatures from 0.10.0, then `update.json` against it.
/// An installed copy whose program is the release `from` takes the patch
/// set from it; otherwise, or when the set fails at any step, the smallest
/// tarball is downloaded and [`install_archive`]d. Any failure keeps the
/// installed copy.
pub fn apply(u: &super::bundled::Update, layout: &Layout, progress: &dyn Fn(Progress)) -> Result<ApplyReport, String> {
    if !u.available {
        return Err(tf("{app} {version} is already installed", &[("app", &NAME), ("version", &u.release.version)]));
    }
    // Held from the download to the swap: one install at a time.
    let _lock = layout.lock()?;
    let work = WorkDir::new(&layout.parent(), APP.work_prefixes[0])?;
    progress(Progress::Step(t("Checking the download…").to_string()));
    let sums = trusted_sums(&u.release)?;
    let target = match u.release.asset(signed::MANIFEST) {
        Some(manifest) => {
            let bytes = fetch::get(&manifest.url, MAX_JSON_BYTES, &|_| {}).map_err(String::from)?;
            let path = work.path().join(signed::MANIFEST);
            write_file(&path, &bytes)?;
            verify_file(&APP, &path, &sums, signed::MANIFEST)?;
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
                APP.forget_check();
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
    APP.forget_check();
    // skwir brings no companions; a launcher entry that couldn't be
    // written is said (the copy itself is installed).
    Ok(ApplyReport { method: Method::Full, version: u.release.version.clone(), downloaded: spent + downloaded, full_size: total, fallback, dry_run: false, companions: Vec::new(), incomplete: warning })
}

/// Downloads the tarball `asset` (checked against its SHA-256 when
/// `update.json` gave one) and installs it. `Ok` holds what was
/// downloaded and [`finish`]'s warning; `Err`, why, and what was
/// downloaded on the way.
fn full_install(asset: &Download, sums: &str, release: &Release, layout: &Layout, work: &Path, progress: &dyn Fn(Progress)) -> Result<(u64, Option<String>), (String, u64)> {
    progress(Progress::Step(tf("Downloading {app} {version} ({size})…", &[("app", &NAME), ("version", &release.version), ("size", &super::human_size(asset.size))])));
    let path = work.join(&asset.file);
    let downloaded = download(&APP, asset, &path, MAX_ARCHIVE_BYTES, progress)?;
    let failed = |e: String| (e, downloaded);
    if let Some(want) = &asset.sha256
        && sha256_file(&path).map_err(|e| failed(format!("{}: {e}", path.display())))? != *want
    {
        return Err(failed(tf("{file} doesn't match {app}'s SHA256SUMS, so it wasn't installed", &[("app", &NAME), ("file", &asset.file)])));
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
    let downloaded = download(&APP, &set, &path, patch.size, progress)?;
    let failed = |e: String| (e, downloaded);
    verify_file(&APP, &path, sums, &patch.file).map_err(failed)?;
    if sha256_file(&path).map_err(|e| failed(e.to_string()))? != patch.sha256 {
        return Err(failed(tf("{file} doesn't match {app}'s SHA256SUMS, so it wasn't installed", &[("app", &NAME), ("file", &patch.file)])));
    }
    progress(Progress::Step(t("Updating skwir…").to_string()));
    let new = work.join("new");
    // The channel file is gone from Mandara's copy: never made, never read.
    let expect = tree::Expect { name: NAME, target: PLATFORM, from: &patch.from, to: &release.version, skip: &CHANNEL_FILES };
    let bytes = |done, total| progress(Progress::Bytes { done, total });
    // Only the set's files are on disk: it was synced as it was made.
    let made = tree::apply(&layout.dir, &path, &new, &expect, &LIMITS, &bytes)
        .and_then(|()| check_program(&APP, &new))
        .and_then(|()| remove_channel(&new))
        .and_then(|()| seal(&APP, &new, &release.tag, &|_| Ok(())))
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
    verify_file(&APP, archive, sums, file)?;
    progress(Progress::Step(tf("Installing {app}…", &[("app", &NAME)])));
    let parent = layout.parent();
    let work = WorkDir::new(&parent, APP.work_prefixes[1])?;
    let tree = work.path().join("tree");
    unpack(&APP, archive, &tree, &LIMITS)?;
    let root = top_folder(&tree)?;
    check_program(&APP, &root)?;
    remove_channel(&root)?;
    seal(&APP, &root, tag, &sync_filesystem)?;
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
        tf("{app} {version} is installed, but it couldn't be added to your app menu ({error}). Run `{command}` to try again.", &[("app", &NAME), ("command", &"mandara update skwir apply"), ("version", &version), ("error", &error)])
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
    let warning = install_entries(layout).err().map(|error| tf("{app} {version} is installed, but it couldn't be added to your app menu ({error}). Run `{command}` to try again.", &[("app", &NAME), ("command", &"mandara update skwir apply"), ("version", &version), ("error", &error)]));
    integrate::install(layout, &layout.portals);
    Ok(warning)
}

/// skwir's: far above a release's (2,010 entries, 611 MB in 0.9.3).
pub const LIMITS: Limits = Limits { entries: MAX_ENTRIES, bytes: MAX_UNPACKED_BYTES };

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

/// skwir's desktop entries and icon in the data folder, from the installed
/// copy. An entry Mandara didn't write is kept as it is.
fn install_entries(layout: &Layout) -> Result<(), String> {
    let program = exec_word(&layout.binary()).ok_or_else(|| tf("{app} can't be started from {path}", &[("app", &NAME), ("path", &layout.binary().display())]))?;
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
    refresh_mime_cache(layout);
    Ok(())
}

/// The list of what each app opens is read again: with an older one there,
/// no app finds skwir for folders (or still finds the one removed).
fn refresh_mime_cache(layout: &Layout) {
    let folder = layout.data_home.join(APPLICATIONS_DIR);
    let ran = std::process::Command::new("update-desktop-database").arg("-q").arg(&folder).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    if let Err(error) = ran {
        tracing::debug!("update-desktop-database: {error}");
    }
}

/// Removes Mandara's copy of skwir, its desktop entries and its icon
/// (only on request: never as a side effect of switching it off).
pub fn remove(layout: &Layout) -> Result<(), String> {
    let _lock = layout.lock()?;
    if fs::symlink_metadata(&layout.dir).is_err() {
        return Err(tf("Mandara hasn't installed {app}", &[("app", &NAME)]));
    }
    for id in DESKTOP_ENTRIES {
        let entry = layout.entry(id);
        if marked(&entry) {
            fs::remove_file(&entry).map_err(|e| format!("{}: {e}", entry.display()))?;
            // A default that is gone leaves folders to whichever app says it
            // opens them, often a terminal.
            // Every desktop's list, not only this one's.
            let all = fs::read_dir(&layout.portals.config_home).into_iter().flatten().flatten();
            for list in all.filter(|f| f.file_name().to_str().is_some_and(|name| name == "mimeapps.list" || name.ends_with("-mimeapps.list"))) {
                if let Err(error) = mandara_config::apps::forget_default_at(&list.path(), id) {
                    tracing::warn!("skwir: {error:#}");
                }
            }
        }
    }
    refresh_mime_cache(layout);
    integrate::remove(layout, &layout.portals)?;
    integrate::stop_daemon(&layout.dir);
    let icon = layout.icon();
    if fs::read(&icon).ok().is_some_and(|bytes| fs::read(layout.dir.join(TARBALL_SHARE).join(ICON)).ok().as_deref() == Some(bytes.as_slice())) {
        let _ = fs::remove_file(&icon);
    }
    // Renamed aside first, so a half-removed folder is never taken for an
    // install.
    let work = WorkDir::new(&layout.parent(), APP.work_prefixes[2])?;
    fs::rename(&layout.dir, work.path().join("previous")).map_err(|e| format!("{}: {e}", layout.dir.display()))?;
    APP.forget_check();
    Ok(())
}

pub mod integrate;
pub mod signed;
pub mod tree;

#[cfg(test)]
mod tests;
