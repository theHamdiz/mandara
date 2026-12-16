//! Companions ([`mandara_version::companions`]): where they are, whether they
//! answer, and installing, updating and removing them for exactly the
//! running shell's version.
//!
//! A companion is installed on demand from the shell's own GitHub release
//! (`v<version>`): the release's `SHA256SUMS` must carry a valid signature,
//! `update.json` must match its line there, and the companion archive must
//! match both `update.json` and `SHA256SUMS`; the executable inside it must
//! match `update.json` again. It is written next to the shell as
//! `.<binary>.new` and renamed into place. Package-managed installs ship
//! companions in their packages and never download them.
//!
//! When the shell updates itself ([`super::apply`]), every installed
//! companion is updated to the same version afterwards, its previous copy
//! kept as `<binary>.old` for [`super::install::rollback`]. A companion that
//! fails to update keeps its old copy and is reported; the shell update
//! itself is never undone for it.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_delta::{MANIFEST_FILE, Manifest, Target};
use mandara_i18n::{t, tf, tr};
pub use mandara_version::companions::{AGENT, ALL, Companion, DIR_ENV, INFO_FLAG, find};
use serde::{Deserialize, Serialize};

use super::install::{self, Install};
use super::{AssetJson, Download, MAX_ARCHIVE_BYTES, MAX_BINARY_BYTES, MAX_JSON_BYTES, Progress, REPO, ReleaseJson, asset_url, fetch, human_size, listed, signed_sums, unexpected};

/// Longest a companion may take to answer [`INFO_FLAG`].
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_POLL: Duration = Duration::from_millis(10);
/// Largest [`INFO_FLAG`] answer read.
const MAX_INFO_BYTES: usize = 4096;
/// Suffix of a companion being written next to its final name.
const STAGED_SUFFIX: &str = ".new";
/// Mode of an installed companion.
const MODE_EXECUTABLE: u32 = 0o755;

/// Where `companion` belongs for the running shell. `None` when the shell's
/// own path is unknown: the companion then counts as missing.
pub fn locate(companion: &Companion) -> Option<PathBuf> {
    mandara_version::companions::path_for(companion, &mandara_config::paths::self_exe())
}

/// Whether `companion` exists next to the running shell (a file check only;
/// [`status`] also asks it what it is).
pub fn present(companion: &Companion) -> bool {
    locate(companion).is_some_and(|path| path.is_file())
}

/// What a companion answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum State {
    /// Not installed next to the shell.
    Missing,
    /// Speaks this shell's protocol. `current`: the same version as the
    /// shell (otherwise it works, but an update brings it in line).
    Ready { version: String, current: bool },
    /// Speaks another protocol: it must be updated before it can be used.
    Incompatible { version: String, protocol: u32 },
    /// Present but didn't answer as a companion (damaged, wrong file, …).
    Broken { reason: String },
}

/// Who looks after the companions of this shell.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ownership {
    /// Installed by Mandara itself: companions install, update and remove here.
    SelfManaged,
    /// A package manager (or Nix) installed the shell and ships its companions.
    Managed,
    /// A cargo build: companions are built next to it.
    Dev,
    /// The shell's folder isn't writable.
    ReadOnly,
}

/// One companion's status, for Studio, the CLI and `mandara msg agent status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub id: &'static str,
    pub title: &'static str,
    pub binary: &'static str,
    /// Where it belongs (empty when the shell's own path is unknown).
    pub path: PathBuf,
    /// Size of the installed file.
    pub size: Option<u64>,
    #[serde(flatten)]
    pub state: State,
    pub ownership: Ownership,
    /// Why it can't be installed or removed here ([`refusal`]), translated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Status {
    /// The companion can serve requests from this shell.
    pub fn usable(&self) -> bool {
        matches!(self.state, State::Ready { .. })
    }

    /// One line for people (translated).
    pub fn describe(&self) -> String {
        match &self.state {
            State::Missing => t("Not installed").to_string(),
            State::Ready { version, current: true } => tf("Installed · {version}", &[("version", version)]),
            State::Ready { version, current: false } => tf("Installed · {version} (an update to {shell} is available)", &[("version", version), ("shell", &super::running_version())]),
            State::Incompatible { version, .. } => tf("Version {version} doesn't match this Mandara; update it", &[("version", version)]),
            State::Broken { reason } => tf("Not working: {reason}", &[("reason", reason)]),
        }
    }
}

/// The JSON line a companion prints for [`INFO_FLAG`].
#[derive(Deserialize)]
struct Info {
    id: String,
    version: String,
    protocol: u32,
}

/// Who manages companions for the shell at `shell_exe` (no package
/// manager is asked; the path decides). [`DIR_ENV`] makes its folder
/// self-managed when it is writable.
pub fn ownership(shell_exe: &Path) -> Ownership {
    let Some(dir) = mandara_version::companions::dir_for(shell_exe) else { return Ownership::ReadOnly };
    if std::env::var_os(DIR_ENV).is_some_and(|d| Path::new(&d).is_absolute()) {
        return if rustix::fs::access(&dir, rustix::fs::Access::WRITE_OK).is_ok() { Ownership::SelfManaged } else { Ownership::ReadOnly };
    }
    match install::classify(shell_exe, &|_| None) {
        Install::SelfManaged(_) => Ownership::SelfManaged,
        Install::Managed { .. } => Ownership::Managed,
        Install::Dev(_) => Ownership::Dev,
        Install::ReadOnly(_) => Ownership::ReadOnly,
    }
}

/// Asks the executable at `path` what it is (blocking: at most
/// [`PROBE_TIMEOUT`], even when it never exits or a process it started keeps
/// its output open). Call on a background thread.
pub fn probe(companion: &Companion, path: &Path) -> State {
    if !path.is_file() {
        return State::Missing;
    }
    let mut child = match Command::new(path).arg(INFO_FLAG).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(e) => return State::Broken { reason: e.to_string() },
    };
    let answer = answer(&mut child);
    // Killed and reaped on every path (a no-op once it exited).
    let _ = child.kill();
    let _ = child.wait();
    let out = match answer {
        Ok(out) => out,
        Err(reason) => return State::Broken { reason },
    };
    match serde_json::from_slice::<Info>(out.trim_ascii()) {
        Ok(info) if info.id != companion.id => State::Broken { reason: tf("it is the {id} companion", &[("id", &info.id)]) },
        Ok(info) if info.protocol != companion.protocol => State::Incompatible { version: info.version, protocol: info.protocol },
        Ok(info) => State::Ready { current: info.version == super::running_version(), version: info.version },
        Err(e) => State::Broken { reason: e.to_string() },
    }
}

/// What `child` printed before it exited successfully, reading its output
/// without ever blocking so [`PROBE_TIMEOUT`] always holds. At most
/// [`MAX_INFO_BYTES`] are kept (a longer answer fails to parse).
fn answer(child: &mut std::process::Child) -> Result<Vec<u8>, String> {
    let mut stdout = child.stdout.take().ok_or_else(|| t("it didn't answer").to_string())?;
    let flags = rustix::fs::fcntl_getfl(&stdout).map_err(|e| e.to_string())?;
    rustix::fs::fcntl_setfl(&stdout, flags | rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut open = true;
    let start = Instant::now();
    loop {
        if open {
            open = read_available(&mut stdout, &mut out).map_err(|e| e.to_string())?;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // Whatever it wrote before exiting is in the pipe now; a
                // process it left behind can't hold the read open.
                if open {
                    read_available(&mut stdout, &mut out).map_err(|e| e.to_string())?;
                }
                return if status.success() { Ok(out) } else { Err(status.to_string()) };
            }
            Ok(None) if start.elapsed() < PROBE_TIMEOUT => std::thread::sleep(PROBE_POLL),
            Ok(None) => return Err(t("it didn't answer").to_string()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Reads what `pipe` (non-blocking) holds into `out`, up to
/// [`MAX_INFO_BYTES`]. `Ok(false)`: it reached the end, or the limit.
fn read_available(pipe: &mut std::process::ChildStdout, out: &mut Vec<u8>) -> std::io::Result<bool> {
    let mut buf = [0; 512];
    loop {
        let room = MAX_INFO_BYTES.saturating_sub(out.len()).min(buf.len());
        if room == 0 {
            return Ok(false);
        }
        match pipe.read(&mut buf[..room]) {
            Ok(0) => return Ok(false),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// `companion`'s status for the shell at `shell_exe` (blocking).
pub fn status_at(companion: &'static Companion, shell_exe: &Path) -> Status {
    let path = mandara_version::companions::path_for(companion, shell_exe);
    let size = path.as_deref().and_then(|p| std::fs::metadata(p).ok()).filter(|m| m.is_file()).map(|m| m.len());
    let ownership = ownership(shell_exe);
    let note = refusal(companion, ownership, shell_exe);
    let state = path.as_deref().map_or(State::Missing, |p| probe(companion, p));
    Status { id: companion.id, title: companion.title, binary: companion.binary, state, size, ownership, note, path: path.unwrap_or_default() }
}

/// `companion`'s status for the running shell (blocking).
pub fn status(companion: &'static Companion) -> Status {
    status_at(companion, &mandara_config::paths::self_exe())
}

/// Every companion's status (blocking).
pub fn statuses() -> Vec<Status> {
    let exe = mandara_config::paths::self_exe();
    ALL.iter().map(|c| status_at(c, &exe)).collect()
}

/// Why companions can't be installed or removed here (translated), or
/// `None` when they can.
pub fn refusal(companion: &Companion, ownership: Ownership, shell_exe: &Path) -> Option<String> {
    match ownership {
        Ownership::SelfManaged => None,
        Ownership::Managed => Some(t("Installed by your package manager, together with Mandara").to_string()),
        Ownership::Dev => Some(tf("{path} is a development build: build the companion next to it with `cargo build -p {package}`", &[("path", &shell_exe.display()), ("package", &companion.package)])),
        Ownership::ReadOnly => Some(tf("{path} isn't writable; re-run `mandara install --companion {id}`", &[("path", &mandara_version::companions::dir_for(shell_exe).as_deref().unwrap_or(shell_exe).display()), ("id", &companion.id)])),
    }
}

/// A companion's download in a release, from its `update.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionDownload {
    pub archive: Download,
    /// The executable inside the archive.
    pub binary_sha256: String,
    pub binary_size: u64,
}

/// The companions a release publishes for `target`, from its (verified)
/// `update.json`.
pub(crate) fn downloads(manifest: &Manifest, assets: &[AssetJson], target: &str) -> BTreeMap<String, CompanionDownload> {
    ALL.iter()
        .filter_map(|c| {
            let entry = manifest.companion(c.id, target)?;
            Some((c.id.to_string(), download_for(entry, assets)?))
        })
        .collect()
}

fn download_for(entry: &Target, assets: &[AssetJson]) -> Option<CompanionDownload> {
    let (url, _) = asset_url(assets, &entry.archive.file)?;
    Some(CompanionDownload {
        archive: Download { file: entry.archive.file.clone(), url, size: entry.archive.size, sha256: Some(entry.archive.sha256.clone()) },
        binary_sha256: entry.binary.sha256.clone(),
        binary_size: entry.binary.size,
    })
}

/// Downloads `d`, checks it against `update.json` and the signed
/// `SHA256SUMS`, and returns the executable inside, checked again.
fn fetch_binary(companion: &Companion, d: &CompanionDownload, sums: &str, progress: &dyn Fn(Progress)) -> Result<Vec<u8>, String> {
    progress(Progress::Step(tf("Downloading {title} ({size})…", &[("title", &tr(companion.title)), ("size", &human_size(d.archive.size))])));
    let archive = super::download(&d.archive, MAX_ARCHIVE_BYTES, progress).map_err(|(e, _)| e)?;
    listed(sums, &d.archive.file, &archive)?;
    let path = companion.archive_binary();
    let bin = mandara_delta::archive::extract_file(archive.as_slice(), &path, MAX_BINARY_BYTES).map_err(|e| e.to_string())?.ok_or_else(|| tf("The archive has no {path}", &[("path", &path)]))?;
    drop(archive);
    if bin.len() as u64 != d.binary_size || !mandara_delta::sha256_hex(&bin).eq_ignore_ascii_case(&d.binary_sha256) {
        return Err(tf("{path} in the archive doesn't match update.json", &[("path", &path)]));
    }
    if !bin.starts_with(install::ELF_MAGIC) {
        return Err(tf("{path} in the archive isn't an executable", &[("path", &path)]));
    }
    Ok(bin)
}

/// Writes `bin` to `dest` atomically (`.<name>.new`, fsync, rename), with no
/// rollback copy: a fresh install or a reinstall has no matching earlier
/// shell to go back to, so a stale `<name>.old` is removed too.
fn write_new(dest: &Path, bin: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = dest.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let staged = dest.with_file_name(format!(".{}{STAGED_SUFFIX}", dest.file_name().unwrap_or_default().to_string_lossy()));
    let result = (|| {
        let mut f = std::fs::File::create(&staged)?;
        f.write_all(bin)?;
        f.set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE))?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&staged, dest)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    } else {
        let _ = std::fs::remove_file(install::backup_path(dest));
    }
    result
}

/// The release of `version` (`releases/tags/v<version>`).
fn release(api: &str, version: &str) -> Result<ReleaseJson, String> {
    let version = version.trim_start_matches('v');
    let body = fetch::get(&format!("{api}/repos/{REPO}/releases/tags/v{version}"), MAX_JSON_BYTES, &|_| {}).map_err(|f| match f {
        fetch::Fetch::NotFound => tf("Mandara {version} has no published release (a development build?)", &[("version", &version)]),
        other => other.into(),
    })?;
    serde_json::from_slice(&body).map_err(unexpected)
}

/// The verified `update.json` of a release.
fn manifest(assets: &[AssetJson], sums: &str, version: &str) -> Result<Manifest, String> {
    let (url, _) = asset_url(assets, MANIFEST_FILE).ok_or_else(|| tf("The release has no {file}", &[("file", &MANIFEST_FILE)]))?;
    let bytes = fetch::get(&url, MAX_JSON_BYTES, &|_| {}).map_err(String::from)?;
    listed(sums, MANIFEST_FILE, &bytes)?;
    let m = Manifest::parse(&bytes)?;
    if m.version.trim_start_matches('v') != version.trim_start_matches('v') {
        return Err(tf("{file} describes {other} instead of {version}", &[("file", &MANIFEST_FILE), ("other", &m.version), ("version", &version)]));
    }
    Ok(m)
}

/// Installs `companion` for the running shell, from its own version's
/// release. Returns where it was installed.
pub fn install(companion: &'static Companion, progress: &dyn Fn(Progress)) -> Result<PathBuf, String> {
    let shell = mandara_config::paths::self_exe();
    if let Some(why) = refusal(companion, ownership(&shell), &shell) {
        return Err(why);
    }
    let dest = mandara_version::companions::path_for(companion, &shell).ok_or_else(|| refusal(companion, Ownership::ReadOnly, &shell).unwrap_or_default())?;
    install_with(&super::api_base(), super::running_version(), &super::running_target(), companion, &dest, progress)?;
    Ok(dest)
}

/// [`install`] from `api`, for `version` and `target`, into `dest`.
pub fn install_with(api: &str, version: &str, target: &str, companion: &Companion, dest: &Path, progress: &dyn Fn(Progress)) -> Result<(), String> {
    crate::offline::check()?;
    progress(Progress::Step(tf("Looking up Mandara {version}…", &[("version", &version)])));
    let release = release(api, version)?;
    let sums = signed_sums(&release.assets, version.trim_start_matches('v'))?;
    let manifest = manifest(&release.assets, &sums, version)?;
    let d = manifest
        .companion(companion.id, target)
        .and_then(|entry| download_for(entry, &release.assets))
        .ok_or_else(|| tf("Mandara {version} has no {title} for {target}", &[("version", &version), ("title", &tr(companion.title)), ("target", &target)]))?;
    let bin = fetch_binary(companion, &d, &sums, progress)?;
    progress(Progress::Step(t("Installing…").to_string()));
    write_new(dest, &bin).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Removes `companion` (and its rollback copy) from beside the running shell.
pub fn remove(companion: &'static Companion) -> Result<PathBuf, String> {
    let shell = mandara_config::paths::self_exe();
    if let Some(why) = refusal(companion, ownership(&shell), &shell) {
        return Err(why);
    }
    let path = mandara_version::companions::path_for(companion, &shell).ok_or_else(|| refusal(companion, Ownership::ReadOnly, &shell).unwrap_or_default())?;
    remove_at(&path)?;
    Ok(path)
}

fn remove_at(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let _ = std::fs::remove_file(install::backup_path(path));
    Ok(())
}

/// How updating one companion with the shell went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionUpdate {
    pub id: &'static str,
    pub title: &'static str,
    /// Why it wasn't updated (it keeps its previous version).
    pub error: Option<String>,
}

/// After the shell at `exe` was replaced by `info`'s version: updates every
/// companion installed beside it to that version, one at a time (so at most
/// one companion is held in memory). Each keeps its previous copy for
/// rollback; one that fails keeps its current copy and drops a rollback
/// copy that no longer matches the shell's.
pub(crate) fn update_installed(info: &super::UpdateInfo, exe: &Path, progress: &dyn Fn(Progress)) -> Vec<CompanionUpdate> {
    let Some(sums) = info.signed_sums.as_deref() else { return Vec::new() };
    let mut out = Vec::new();
    for companion in ALL.iter().copied() {
        let Some(path) = mandara_version::companions::path_for(companion, exe).filter(|p| p.is_file()) else { continue };
        let result = match info.companions.get(companion.id) {
            None => Err(tf("Mandara {version} has no {title} for {target}", &[("version", &info.latest), ("title", &tr(companion.title)), ("target", &info.target)])),
            Some(d) => fetch_binary(companion, d, sums, progress).and_then(|bin| {
                progress(Progress::Step(tf("Installing {title}…", &[("title", &tr(companion.title))])));
                install::replace(&path, &bin).map_err(|e| format!("{}: {e}", path.display()))
            }),
        };
        if let Err(e) = &result {
            tracing::warn!("{} wasn't updated: {e}", companion.binary);
            // Its rollback copy belonged to an older shell than the one
            // `mandara.old` now holds; the current copy is what pairs with it.
            let _ = std::fs::remove_file(install::backup_path(&path));
        }
        out.push(CompanionUpdate { id: companion.id, title: companion.title, error: result.err() });
    }
    out
}

/// Puts each companion's `<binary>.old` back, after the shell at `exe` was
/// rolled back. Errors are returned per companion.
pub(crate) fn rollback(exe: &Path) -> Vec<(&'static str, String)> {
    let mut failed = Vec::new();
    for companion in ALL.iter().copied() {
        let Some(path) = mandara_version::companions::path_for(companion, exe) else { continue };
        if install::backup_path(&path).is_file()
            && let Err(e) = install::restore(&path)
        {
            failed.push((companion.id, e));
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        // A copy of `sh` started with a script argument would be simpler, but
        // the probe passes only INFO_FLAG: a script with a shebang it is.
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(MODE_EXECUTABLE)).unwrap();
        path
    }

    fn probe_retrying(path: &Path) -> State {
        // A fork elsewhere in the test binary may briefly hold the fresh
        // script open for writing ("Text file busy").
        for _ in 0..100 {
            match probe(&AGENT, path) {
                State::Broken { reason } if reason.contains("busy") => std::thread::sleep(Duration::from_millis(20)),
                other => return other,
            }
        }
        probe(&AGENT, path)
    }

    #[test]
    fn the_handshake_tells_ready_incompatible_broken_and_missing_apart() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(probe(&AGENT, &dir.path().join("absent")), State::Missing);
        let version = super::super::running_version();
        let ready = fixture(dir.path(), "ready", &format!("echo '{}'", AGENT.info_json(version)));
        assert_eq!(probe_retrying(&ready), State::Ready { version: version.into(), current: true });
        let older = fixture(dir.path(), "older", &format!("echo '{}'", AGENT.info_json("0.0.1")));
        assert_eq!(probe_retrying(&older), State::Ready { version: "0.0.1".into(), current: false });
        let other = mandara_version::companions::Companion { protocol: AGENT.protocol + 1, ..AGENT };
        let incompatible = fixture(dir.path(), "incompatible", &format!("echo '{}'", other.info_json("9.9.9")));
        assert_eq!(probe_retrying(&incompatible), State::Incompatible { version: "9.9.9".into(), protocol: AGENT.protocol + 1 });
        let stranger = mandara_version::companions::Companion { id: "other", ..AGENT };
        assert!(matches!(probe_retrying(&fixture(dir.path(), "stranger", &format!("echo '{}'", stranger.info_json(version)))), State::Broken { .. }));
        assert!(matches!(probe_retrying(&fixture(dir.path(), "failing", "exit 3")), State::Broken { .. }));
        assert!(matches!(probe_retrying(&fixture(dir.path(), "garbage", "echo hello")), State::Broken { .. }));
    }

    /// A companion that never answers, or answers and leaves a process
    /// holding its output open, can't hold the probe past its timeout.
    #[test]
    fn a_silent_companion_is_broken_within_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let silent = fixture(dir.path(), "silent", "exec sleep 30");
        let started = Instant::now();
        let state = probe_retrying(&silent);
        assert!(started.elapsed() < PROBE_TIMEOUT + Duration::from_secs(1), "{:?}", started.elapsed());
        assert!(matches!(state, State::Broken { .. }), "{state:?}");
        // It answers, then exits, while a process it started keeps the pipe.
        let pid = dir.path().join("pid");
        let version = super::super::running_version();
        let lingering = fixture(dir.path(), "lingering", &format!("sleep 30 &\necho $! > '{}'\necho '{}'", pid.display(), AGENT.info_json(version)));
        let started = Instant::now();
        let state = probe_retrying(&lingering);
        let elapsed = started.elapsed();
        if let Some(pid) = std::fs::read_to_string(&pid).ok().and_then(|p| p.trim().parse::<i32>().ok()) {
            // SAFETY: kill(2) on the fixture's own background sleep.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert_eq!(state, State::Ready { version: version.into(), current: true });
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    #[test]
    fn package_and_development_installs_refuse_with_a_reason() {
        let exe = Path::new("/usr/bin/mandara");
        assert_eq!(refusal(&AGENT, Ownership::SelfManaged, exe), None);
        for o in [Ownership::Managed, Ownership::Dev, Ownership::ReadOnly] {
            assert!(refusal(&AGENT, o, exe).is_some_and(|r| !r.is_empty()), "{o:?}");
        }
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            assert!(refusal(&AGENT, Ownership::Managed, exe).unwrap().contains("package manager"));
            assert!(refusal(&AGENT, Ownership::Dev, exe).unwrap().contains("cargo build -p mandara-agent"));
        });
        if std::env::var_os(DIR_ENV).is_none() {
            assert_eq!(ownership(Path::new("/usr/bin/mandara")), Ownership::Managed);
            assert_eq!(ownership(Path::new("/nix/store/abc-mandara/bin/mandara")), Ownership::Managed);
            assert_eq!(ownership(Path::new("/src/m/target/release/mandara")), Ownership::Dev);
        }
    }

    #[test]
    fn installs_are_atomic_and_drop_stale_rollback_copies() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("bin/mandara-agent");
        write_new(&dest, b"\x7fELF one").unwrap();
        std::fs::write(install::backup_path(&dest), b"\x7fELF stale").unwrap();
        write_new(&dest, b"\x7fELF two").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"\x7fELF two");
        assert!(!install::backup_path(&dest).exists());
        assert!(!dir.path().join("bin/.mandara-agent.new").exists());
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, MODE_EXECUTABLE);
        remove_at(&dest).unwrap();
        assert!(!dest.exists());
        remove_at(&dest).unwrap();
    }
}
