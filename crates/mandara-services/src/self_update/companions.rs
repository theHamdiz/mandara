//! Companions ([`mandara_version::companions`]): where they are, whether they
//! answer, and installing, updating and removing them for exactly the
//! running shell's version.
//!
//! A companion is installed on demand from the shell's own GitHub release
//! (`v<version>`): the release's `SHA256SUMS` must carry a valid signature,
//! `update.json` must match its line there, and the companion archive must
//! match both `update.json` and `SHA256SUMS`; the executable inside it must
//! match `update.json` again. It is written next to the shell under a
//! staging name of its own and renamed into place, while the companion
//! folder is locked ([`mandara_version::companions::lock_folder`]) and only
//! if the shell beside it is still the version it was downloaded for.
//! Package-managed installs ship companions in their packages and never
//! download them.
//!
//! When the shell updates itself ([`super::apply`]), every installed
//! companion is updated to the same version afterwards, its previous copy
//! kept as `<binary>.old` for [`super::install::rollback`]. A companion that
//! fails to update keeps its old copy and is reported; the shell update
//! itself is never undone for it.
//!
//! **Rollback pairs.** A companion's `<binary>.old` is only restored with
//! the shell's `mandara.old` it was kept with: a hidden
//! `.<binary>.old.pair` beside it names that shell copy and its file
//! identity (device, inode, size, modification time), which change
//! whenever the shell's copy is replaced. A copy without a matching record
//! is never restored with the shell. One paired with another
//! installation's shell (two shells sharing one [`DIR_ENV`] folder) is
//! never restored, replaced or removed by this one.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_delta::{MANIFEST_FILE, Manifest, Target};
use mandara_i18n::{t, tf, tr};
use mandara_version::companions::{Handshake, LOCK_TIMEOUT, LockError, Malformed, ShellLock};
pub use mandara_version::companions::{AGENT, ALL, Companion, DIR_ENV, INFO_FLAG, find};
use serde::{Deserialize, Serialize};

use super::install::{self, Install};
use super::{AssetJson, Download, MAX_ARCHIVE_BYTES, MAX_BINARY_BYTES, MAX_JSON_BYTES, Progress, REPO, ReleaseJson, asset_url, fetch, human_size, listed, signed_sums, unexpected};

/// Longest a companion may take to answer [`INFO_FLAG`].
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_POLL: Duration = Duration::from_millis(10);
/// Largest [`INFO_FLAG`] answer read.
const MAX_INFO_BYTES: usize = 4096;
/// Longest the shell beside a companion may take to print `--version`.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest `--version` answer read.
const MAX_VERSION_BYTES: usize = 4096;
/// The shell's version flag.
const VERSION_FLAG: &str = "--version";
/// Suffix of a companion being written next to its final name (after a
/// random part, so two installs never share one).
const STAGED_SUFFIX: &str = ".new";
/// Suffix (after `.<binary>.old`) of the record pairing a companion's
/// rollback copy with the shell's.
const PAIR_SUFFIX: &str = ".pair";
/// Largest pairing record read: a path of `PATH_MAX` bytes, hex-encoded,
/// and its identity.
const MAX_PAIR_BYTES: u64 = 2 * 4096 + 128;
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
    let mut command = Command::new(path);
    command.arg(INFO_FLAG);
    let out = match bounded_output(command, PROBE_TIMEOUT, MAX_INFO_BYTES) {
        Ok(out) => out,
        Err(reason) => return State::Broken { reason },
    };
    match mandara_version::companions::handshake(companion, &out, super::running_version()) {
        Handshake::Ready { version, current } => State::Ready { version, current },
        Handshake::Incompatible { version, protocol } => State::Incompatible { version, protocol },
        Handshake::Foreign { id } => State::Broken { reason: tf("it is the {id} companion", &[("id", &id)]) },
        Handshake::Invalid(why) => State::Broken { reason: malformed(&why) },
    }
}

/// Why an answer isn't a handshake, in the user's language.
fn malformed(why: &Malformed) -> String {
    match why {
        Malformed::NotJson(error) => tf("its answer isn't JSON ({error})", &[("error", error)]),
        Malformed::Fields(got) => tf("its answer has no id, version and protocol: {got}", &[("got", got)]),
    }
}

/// What `command` printed before it exited successfully (stdin and stderr
/// closed), waiting at most `timeout` even when it never exits or a process
/// it started keeps its output open. The child is killed and reaped on
/// every path. An answer longer than `limit` bytes is refused, never cut
/// short (a cut one could still parse).
fn bounded_output(mut command: Command, timeout: Duration, limit: usize) -> Result<Vec<u8>, String> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let answer = answer(&mut child, timeout, limit);
    // Killed and reaped on every path (a no-op once it exited).
    let _ = child.kill();
    let _ = child.wait();
    answer
}

/// What `child` printed before it exited successfully, reading its output
/// without ever blocking so `timeout` always holds. More than `limit`
/// bytes is an error.
fn answer(child: &mut std::process::Child, timeout: Duration, limit: usize) -> Result<Vec<u8>, String> {
    let mut stdout = child.stdout.take().ok_or_else(|| t("it didn't answer").to_string())?;
    let flags = rustix::fs::fcntl_getfl(&stdout).map_err(|e| e.to_string())?;
    rustix::fs::fcntl_setfl(&stdout, flags | rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut open = true;
    let start = Instant::now();
    loop {
        if open {
            open = read_available(&mut stdout, &mut out, limit).map_err(|e| e.to_string())?;
        }
        if out.len() > limit {
            return Err(t("its answer is too long").to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // Whatever it wrote before exiting is in the pipe now; a
                // process it left behind can't hold the read open.
                if open {
                    read_available(&mut stdout, &mut out, limit).map_err(|e| e.to_string())?;
                }
                if out.len() > limit {
                    return Err(t("its answer is too long").to_string());
                }
                return if status.success() { Ok(out) } else { Err(status.to_string()) };
            }
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(PROBE_POLL),
            Ok(None) => return Err(t("it didn't answer").to_string()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Reads what `pipe` (non-blocking) holds into `out`, up to one byte past
/// `limit` (so an answer of exactly `limit` bytes and a longer one are told
/// apart). `Ok(false)`: it reached the end, or past the limit.
fn read_available(pipe: &mut std::process::ChildStdout, out: &mut Vec<u8>, limit: usize) -> std::io::Result<bool> {
    let mut buf = [0; 512];
    loop {
        let room = (limit + 1).saturating_sub(out.len()).min(buf.len());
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

/// The file identity a pairing record keeps (and the updater compares a
/// shell with): device, inode, size and modification time (all change when
/// the file is replaced).
pub(crate) fn identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    let m = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    Some(format!("{} {} {} {} {}", m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

/// `.<binary>.old.pair`: which shell rollback copy `<binary>.old` belongs to.
fn pair_path(companion_path: &Path) -> PathBuf {
    let backup = install::backup_path(companion_path);
    backup.with_file_name(format!(".{}{PAIR_SUFFIX}", backup.file_name().unwrap_or_default().to_string_lossy()))
}

/// Whom a companion's rollback copy belongs to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Backup {
    /// There is none.
    None,
    /// The shell rollback copy given (`mandara.old`): they go back together.
    Ours,
    /// Another installation's shell rollback copy (a shared folder).
    Foreign,
    /// Nobody's any more: no record, or the shell copy it names was replaced.
    Stale,
}

/// Whom `companion_path`'s rollback copy belongs to, for the shell whose
/// rollback copy is `shell_backup`.
fn backup_of(companion_path: &Path, shell_backup: &Path) -> Backup {
    if !install::backup_path(companion_path).is_file() {
        return Backup::None;
    }
    let mut text = String::new();
    let read = std::fs::File::open(pair_path(companion_path)).and_then(|f| f.take(MAX_PAIR_BYTES).read_to_string(&mut text));
    let Some((path, id)) = read.ok().and(text.split_once('\n')).and_then(|(path, id)| Some((decode_path(path)?, id.trim_end()))) else { return Backup::Stale };
    if identity(&path).as_deref() != Some(id) {
        Backup::Stale
    } else if path == shell_backup {
        Backup::Ours
    } else {
        Backup::Foreign
    }
}

/// Records that `companion_path`'s rollback copy goes with `shell_backup`:
/// its path (hex-encoded, so every path round-trips, newlines and all) and
/// its identity, one per line.
fn pair(companion_path: &Path, shell_backup: &Path) -> std::io::Result<()> {
    let id = identity(shell_backup).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, shell_backup.display().to_string()))?;
    std::fs::write(pair_path(companion_path), format!("{}\n{id}\n", encode_path(shell_backup)))
}

/// A path's bytes as lowercase hex.
fn encode_path(path: &Path) -> String {
    use std::fmt::Write as _;
    use std::os::unix::ffi::OsStrExt as _;
    let bytes = path.as_os_str().as_bytes();
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// [`encode_path`] reversed; `None` for anything else.
fn decode_path(hex: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect::<Option<Vec<u8>>>()?;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Drops `companion_path`'s rollback copy and its record.
fn drop_backup(companion_path: &Path) {
    let _ = std::fs::remove_file(pair_path(companion_path));
    let _ = std::fs::remove_file(install::backup_path(companion_path));
}

/// Locks the shell at `exe` and its companion folder
/// ([`mandara_version::companions::lock_shell`], the installer's locks
/// too). `None`: the shell's place is unknown.
pub(crate) fn lock_for(exe: &Path) -> Result<Option<ShellLock>, String> {
    if !exe.parent().is_some_and(Path::is_absolute) {
        return Ok(None);
    }
    let dir = mandara_version::companions::dir_for(exe);
    mandara_version::companions::lock_shell(exe, dir.as_deref(), LOCK_TIMEOUT).map(Some).map_err(|e| lock_error(&e))
}

/// Why a folder couldn't be locked, in the user's language.
fn lock_error(e: &LockError) -> String {
    match e {
        LockError::Busy(dir) => tf("{path} is busy: another Mandara update or install is running", &[("path", &dir.display())]),
        LockError::Failed(dir, error) => format!("{}: {error}", dir.display()),
    }
}

/// Whether the shell at `exe` is (still) Mandara `version`: the running
/// image itself, or a binary that says so (`--version`, bounded). A
/// companion downloaded for one version is never written beside another.
pub(crate) fn shell_is(exe: &Path, version: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if version == super::running_version() && same_file(Path::new("/proc/self/exe"), exe) {
        return Ok(());
    }
    let mut command = Command::new(exe);
    command.arg(VERSION_FLAG);
    let found = bounded_output(command, VERSION_TIMEOUT, MAX_VERSION_BYTES).ok().and_then(|out| String::from_utf8_lossy(&out).split_whitespace().nth(1).map(str::to_string));
    match found {
        Some(found) if found.trim_start_matches('v') == version.trim_start_matches('v') => Ok(()),
        Some(found) => Err(tf("{path} is now Mandara {found}, not {version}: restart Mandara and Studio, then install again", &[("path", &exe.display()), ("found", &found), ("version", &version)])),
        None => Err(tf("{path} didn't say its version, so nothing was installed beside it", &[("path", &exe.display())])),
    }
}

#[cfg(target_os = "linux")]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Writes `bin` to `dest` atomically (a staging file of its own, fsync,
/// rename) and keeps the rollback copy that goes with the shell's
/// (`shell_backup`, its `mandara.old`):
///
/// - a copy already paired with it stays;
/// - otherwise, when the shell has a rollback copy, the companion being
///   replaced becomes the copy, paired with it;
/// - with no shell rollback copy, a stale companion copy is dropped:
///   there is no earlier shell to go back to.
///
/// A copy paired with another installation's shell is never touched. Call
/// with the companion folder locked.
fn commit(dest: &Path, bin: &[u8], shell_backup: &Path) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = dest.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    // Removed when dropped, unless it was renamed into place: a failed
    // install never leaves it behind, and never removes another's.
    let mut staged = tempfile::Builder::new().prefix(&format!(".{name}.")).suffix(STAGED_SUFFIX).tempfile_in(dir)?;
    staged.write_all(bin)?;
    staged.as_file().set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE))?;
    staged.as_file().sync_all()?;
    match backup_of(dest, shell_backup) {
        Backup::Ours | Backup::Foreign => {}
        Backup::None | Backup::Stale if shell_backup.is_file() && dest.is_file() => {
            let backup = install::backup_path(dest);
            drop_backup(dest);
            if std::fs::hard_link(dest, &backup).is_err() {
                std::fs::copy(dest, &backup)?;
            }
            pair(dest, shell_backup)?;
        }
        Backup::None | Backup::Stale => drop_backup(dest),
    }
    staged.persist(dest).map_err(|e| e.error)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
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
    let version = super::running_version();
    install_with(&super::api_base(), version, &super::running_target(), companion, &shell, &|| shell_is(&shell, version), progress)
}

/// [`install`] from `api`, for `version` and `target`, beside the shell at
/// `shell`. The download happens first; then, with the companion folder
/// locked, `still_current` must confirm the shell is still `version` (an
/// update may have replaced it meanwhile) before the companion is written.
/// Returns where it was installed.
pub fn install_with(api: &str, version: &str, target: &str, companion: &Companion, shell: &Path, still_current: &dyn Fn() -> Result<(), String>, progress: &dyn Fn(Progress)) -> Result<PathBuf, String> {
    let dest = mandara_version::companions::path_for(companion, shell).ok_or_else(|| refusal(companion, Ownership::ReadOnly, shell).unwrap_or_default())?;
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
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let _lock = lock_for(shell)?;
    still_current()?;
    commit(&dest, &bin, &install::backup_path(shell)).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(dest)
}

/// Removes `companion` (and its rollback copy) from beside the running shell.
pub fn remove(companion: &'static Companion) -> Result<PathBuf, String> {
    let shell = mandara_config::paths::self_exe();
    if let Some(why) = refusal(companion, ownership(&shell), &shell) {
        return Err(why);
    }
    let path = mandara_version::companions::path_for(companion, &shell).ok_or_else(|| refusal(companion, Ownership::ReadOnly, &shell).unwrap_or_default())?;
    let _lock = lock_for(&shell)?;
    remove_at(&path, &install::backup_path(&shell))?;
    Ok(path)
}

/// Removes the companion at `path`, and its rollback copy unless that
/// belongs to another installation's shell.
fn remove_at(path: &Path, shell_backup: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    if backup_of(path, shell_backup) != Backup::Foreign {
        drop_backup(path);
    }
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
/// one companion is held in memory), each written with the shell and
/// companion folder locked and only while `exe` is still the shell just
/// installed: `shell`, its identity read while the replacement still held
/// the lock (`None`: it couldn't be read, so no companion is touched and
/// each says why). Each keeps its previous copy for rollback, paired with the
/// shell's; one that fails keeps its current copy (which is what goes with
/// the shell's rollback copy now) and drops a stale rollback copy.
///
/// A companion removed while its download ran stays removed (and isn't
/// listed). One replaced meanwhile is already this version: while `exe` is
/// unchanged, every other writer installs only the shell's own version.
pub(crate) fn update_installed(info: &super::UpdateInfo, exe: &Path, shell: Option<&str>, progress: &dyn Fn(Progress)) -> Vec<CompanionUpdate> {
    let Some(sums) = info.signed_sums.as_deref() else { return Vec::new() };
    let shell_backup = install::backup_path(exe);
    let mut out = Vec::new();
    for companion in ALL.iter().copied() {
        let Some(path) = mandara_version::companions::path_for(companion, exe).filter(|p| p.is_file()) else { continue };
        let before = identity(&path);
        let result = match (shell, info.companions.get(companion.id)) {
            (None, _) => Err(tf("{path} changed while its companions were updating", &[("path", &exe.display())])),
            (Some(_), None) => Err(tf("Mandara {version} has no {title} for {target}", &[("version", &info.latest), ("title", &tr(companion.title)), ("target", &info.target)])),
            (Some(shell), Some(d)) => fetch_binary(companion, d, sums, progress).and_then(|bin| {
                progress(Progress::Step(tf("Installing {title}…", &[("title", &tr(companion.title))])));
                let _lock = lock_for(exe)?;
                if identity(exe).as_deref() != Some(shell) {
                    return Err(tf("{path} changed while its companions were updating", &[("path", &exe.display())]));
                }
                let now = identity(&path);
                if now.is_none() {
                    return Ok(false);
                }
                if now == before {
                    commit(&path, &bin, &shell_backup).map_err(|e| format!("{}: {e}", path.display()))?;
                }
                Ok(true)
            }),
        };
        match result {
            Ok(false) => tracing::info!("{} was removed while it downloaded; it stays removed", companion.binary),
            Ok(true) => out.push(CompanionUpdate { id: companion.id, title: companion.title, error: None }),
            Err(e) => {
                tracing::warn!("{} wasn't updated: {e}", companion.binary);
                if let Some(shell) = shell {
                    drop_stale_backup(exe, shell, &path, &shell_backup);
                }
                out.push(CompanionUpdate { id: companion.id, title: companion.title, error: Some(e) });
            }
        }
    }
    out
}

/// After a companion at `path` failed to follow the shell at `exe`: its
/// rollback copy belonged to an older shell than the one `mandara.old` now
/// holds (the current copy is what pairs with it), so it goes. Checked and
/// dropped together under the lock, and only while `exe` is still `shell`:
/// a retry that succeeded meanwhile paired the copy with the shell's. When
/// the lock can't be taken, the copy stays.
fn drop_stale_backup(exe: &Path, shell: &str, path: &Path, shell_backup: &Path) {
    match lock_for(exe) {
        Ok(lock) => {
            if identity(exe).as_deref() == Some(shell) && backup_of(path, shell_backup) == Backup::Stale {
                drop_backup(path);
            }
            drop(lock);
        }
        Err(e) => tracing::warn!("{} keeps its rollback copy: {e}", path.display()),
    }
}

/// Puts back each companion's rollback copy that goes with the shell's
/// (`mandara.old` of `exe`), before the shell itself is restored: a failure
/// stops here, with the shell's copy still in place, so running the
/// rollback again finishes it. Companions whose copy belongs elsewhere are
/// left as they are; what to do about each is returned (translated). Call
/// with the companion folder locked.
pub(crate) fn rollback(exe: &Path) -> Result<Vec<String>, String> {
    restore_paired(&install::backup_path(exe), ALL.iter().copied().filter_map(|c| Some((c, mandara_version::companions::path_for(c, exe)?))))
}

/// [`rollback`] of `companions` (each with its path), for the shell whose
/// rollback copy is `shell_backup`.
fn restore_paired<'a>(shell_backup: &Path, companions: impl Iterator<Item = (&'a Companion, PathBuf)>) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    for (companion, path) in companions {
        let title = tr(companion.title);
        match backup_of(&path, shell_backup) {
            Backup::None => {}
            Backup::Ours => {
                install::restore(&path).map_err(|e| tf("The {title} couldn't be rolled back ({error}); Mandara itself wasn't changed, so run the rollback again", &[("title", &title), ("error", &e)]))?;
                let _ = std::fs::remove_file(pair_path(&path));
            }
            Backup::Foreign => notes.push(tf("The {title}'s previous copy belongs to another Mandara installation, so it stays as it is", &[("title", &title)])),
            Backup::Stale => notes.push(tf("The {title}'s previous copy isn't from the version being restored, so it stays as it is; run `mandara companion install {id}` afterwards", &[("title", &title), ("id", &companion.id)])),
        }
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::test_process::fixture::{self, Mode};

    #[test]
    #[cfg(target_os = "linux")]
    fn the_handshake_tells_ready_incompatible_broken_and_missing_apart() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(probe(&AGENT, &dir.path().join("absent")), State::Missing);
        let version = super::super::running_version();
        let probe = |mode| probe(&AGENT, &fixture::link(dir.path(), mode));
        assert_eq!(probe(Mode::Ready), State::Ready { version: version.into(), current: true });
        assert_eq!(probe(Mode::Older), State::Ready { version: "0.0.1".into(), current: false });
        assert_eq!(probe(Mode::Incompatible), State::Incompatible { version: "9.9.9".into(), protocol: AGENT.protocol + 1 });
        for mode in [Mode::Stranger, Mode::Failing, Mode::Garbage] {
            assert!(matches!(probe(mode), State::Broken { .. }), "{mode:?}");
        }
        // A reply that fills the limit is whole; one byte more is refused,
        // never cut back to the valid reply before it.
        assert_eq!(fixture::INFO_BYTES, MAX_INFO_BYTES);
        assert_eq!(probe(Mode::Filled), State::Ready { version: version.into(), current: true });
        let over = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || probe(Mode::Overfilled));
        assert_eq!(over, State::Broken { reason: "its answer is too long".into() });
    }

    /// Answers that aren't handshakes are explained in the user's language.
    #[test]
    fn malformed_answers_are_explained() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            assert!(malformed(&Malformed::NotJson("expected value".into())).starts_with("its answer isn't JSON (expected value"));
            assert_eq!(malformed(&Malformed::Fields("{}".into())), "its answer has no id, version and protocol: {}");
        });
    }

    /// A companion that never answers, or answers and leaves a process
    /// holding its output open, can't hold the probe past its timeout.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_silent_companion_is_broken_within_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let state = probe(&AGENT, &fixture::link(dir.path(), Mode::Silent));
        assert!(started.elapsed() < PROBE_TIMEOUT + Duration::from_secs(1), "{:?}", started.elapsed());
        assert!(matches!(state, State::Broken { .. }), "{state:?}");
        // It answers, then exits, while a process it started keeps the pipe.
        let started = Instant::now();
        let state = probe(&AGENT, &fixture::link(dir.path(), Mode::Lingering));
        let elapsed = started.elapsed();
        if let Some(pid) = std::fs::read_to_string(dir.path().join("pid")).ok().and_then(|p| p.trim().parse::<i32>().ok()) {
            // SAFETY: kill(2) on the fixture's own sleeping child.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert_eq!(state, State::Ready { version: super::super::running_version().into(), current: true });
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    /// A companion is only written beside the shell it was downloaded for:
    /// the running image passes at once, another binary must say the same
    /// version, and one that doesn't answer (or isn't a program) refuses.
    #[test]
    #[cfg(target_os = "linux")]
    fn companions_are_only_committed_beside_the_shell_they_were_downloaded_for() {
        let version = super::super::running_version();
        assert_eq!(shell_is(&std::env::current_exe().unwrap(), version), Ok(()));
        let dir = tempfile::tempdir().unwrap();
        let shell = fixture::link(dir.path(), Mode::Version);
        std::fs::write(dir.path().join("version"), "0.54.0").unwrap();
        assert_eq!(shell_is(&shell, "0.54.0"), Ok(()));
        assert_eq!(shell_is(&shell, "v0.54.0"), Ok(()));
        let newer = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || shell_is(&shell, "0.53.1").unwrap_err());
        assert!(newer.contains("0.54.0") && newer.contains("0.53.1"), "{newer}");
        let started = Instant::now();
        assert!(shell_is(&fixture::link(dir.path(), Mode::Silent), "0.54.0").is_err());
        assert!(started.elapsed() < VERSION_TIMEOUT + Duration::from_secs(1));
        let fake = dir.path().join("fake");
        std::fs::write(&fake, b"\x7fELF not really").unwrap();
        assert!(shell_is(&fake, "0.54.0").is_err());
        assert!(shell_is(&dir.path().join("absent"), "0.54.0").is_err());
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

    /// A shell `bin/mandara` with an agent beside it, in a fresh folder.
    fn shell_with_agent() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bin/mandara");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"\x7fELF shell 1").unwrap();
        let agent = exe.with_file_name(AGENT.binary);
        (dir, exe, agent)
    }

    fn staged_files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.ends_with(STAGED_SUFFIX)).collect()
    }

    #[test]
    fn installs_are_atomic_and_drop_stale_rollback_copies() {
        let (_dir, exe, dest) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        commit(&dest, b"\x7fELF one", &shell_backup).unwrap();
        std::fs::write(install::backup_path(&dest), b"\x7fELF stale").unwrap();
        commit(&dest, b"\x7fELF two", &shell_backup).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"\x7fELF two");
        assert!(!install::backup_path(&dest).exists() && !pair_path(&dest).exists());
        assert!(staged_files(dest.parent().unwrap()).is_empty());
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, MODE_EXECUTABLE);
        remove_at(&dest, &shell_backup).unwrap();
        assert!(!dest.exists());
        remove_at(&dest, &shell_backup).unwrap();
    }

    /// Two installs at once each write their own staging file, so neither
    /// truncates the other's before it is renamed; a failed one removes only
    /// its own.
    #[test]
    fn concurrent_installs_never_share_a_staging_file() {
        let (_dir, exe, dest) = shell_with_agent();
        let dir = dest.parent().unwrap().to_path_buf();
        let foreign = dir.join(format!(".{}.other{STAGED_SUFFIX}", AGENT.binary));
        std::fs::write(&foreign, b"another install's").unwrap();
        let shell_backup = install::backup_path(&exe);
        std::thread::scope(|s| {
            for n in 0..4u8 {
                let (dest, shell_backup) = (&dest, &shell_backup);
                s.spawn(move || commit(dest, &[b"\x7fELF ".as_slice(), &[b'0' + n; 64 << 10]].concat(), shell_backup).unwrap());
            }
        });
        let installed = std::fs::read(&dest).unwrap();
        assert_eq!(installed.len(), 5 + (64 << 10), "a whole copy, never a truncated one");
        assert!(installed[5..].iter().all(|b| *b == installed[5]));
        // A failing install (its destination is a folder) cleans up its own
        // staging file only.
        let blocked = dir.join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("keep"), b"").unwrap();
        assert!(commit(&blocked, b"\x7fELF x", &shell_backup).is_err());
        assert_eq!(staged_files(&dir), [foreign.file_name().unwrap().to_string_lossy().into_owned()]);
    }

    /// Scenario 1: after a full update, a standalone install keeps the
    /// companion copy that goes with `mandara.old`. Scenario 2: after an
    /// update whose companion failed, it keeps the companion it replaces.
    /// A fresh install (no `mandara.old`) keeps nothing.
    #[test]
    fn standalone_installs_keep_the_copy_that_goes_with_the_shells() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        // Fresh: no shell rollback copy, nothing kept.
        commit(&agent, b"\x7fELF agent A", &shell_backup).unwrap();
        commit(&agent, b"\x7fELF agent A again", &shell_backup).unwrap();
        assert!(!install::backup_path(&agent).exists());
        // Scenario 1: shell and agent update from A to B together …
        install::replace(&exe, b"\x7fELF shell B").unwrap();
        commit(&agent, b"\x7fELF agent B", &shell_backup).unwrap();
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent A again");
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        // … then `mandara companion install agent` reinstalls B: A stays.
        commit(&agent, b"\x7fELF agent B again", &shell_backup).unwrap();
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent A again");
        assert_eq!(rollback(&exe).unwrap(), Vec::<String>::new());
        install::restore(&exe).unwrap();
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent A again");
        assert!(!pair_path(&agent).exists() && !install::backup_path(&agent).exists());
        // Scenario 2: the shell (back on A) updates to C but the agent stays
        // on A (its download failed); installing C keeps A as the paired copy.
        install::replace(&exe, b"\x7fELF shell C").unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::None);
        commit(&agent, b"\x7fELF agent C", &shell_backup).unwrap();
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent A again");
        install::rollback(&exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF shell 1");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent A again");
    }

    /// A companion copy kept with an earlier shell copy is never restored
    /// with a later one: an update interrupted after the shell was replaced
    /// leaves the agent's copy from the update before.
    #[test]
    fn rollback_restores_only_the_companion_copy_kept_with_the_shells() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        // The next update replaces the shell, then stops.
        install::replace(&exe, b"\x7fELF shell 3").unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Stale);
        let notes = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || install::rollback(&exe).unwrap());
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF shell 2");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 2", "agent 1 doesn't go with shell 2");
        assert!(matches!(notes.as_slice(), [n] if n.contains("mandara companion install agent")), "{notes:?}");
        // A record whose shell copy was replaced (same path, new file) is stale too.
        std::fs::write(&shell_backup, b"\x7fELF shell 2 rebuilt").unwrap();
        pair(&agent, &shell_backup).unwrap();
        std::fs::write(&shell_backup, b"\x7fELF shell 2 rebuilt, longer").unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Stale);
    }

    /// A companion that can't be restored stops the rollback before the
    /// shell's copy is used, so running it again finishes the job.
    #[test]
    fn an_interrupted_rollback_can_be_run_again() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        // The agent's place is taken by a folder: it can't be restored.
        std::fs::remove_file(&agent).unwrap();
        std::fs::create_dir(&agent).unwrap();
        std::fs::write(agent.join("x"), b"").unwrap();
        let error = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || install::rollback(&exe).unwrap_err());
        assert!(error.contains("run the rollback again"), "{error}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF shell 2", "the shell wasn't touched");
        assert!(shell_backup.is_file());
        std::fs::remove_dir_all(&agent).unwrap();
        install::rollback(&exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF shell 1");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 1");
        // Interrupted after the agent was restored but before the shell:
        // running it again restores the shell.
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        assert_eq!(rollback(&exe).unwrap(), Vec::<String>::new());
        install::rollback(&exe).unwrap();
        assert_eq!((std::fs::read(&exe).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF shell 1".to_vec(), b"\x7fELF agent 1".to_vec()));
    }

    /// A shell whose path holds a newline (a custom prefix) still pairs
    /// with its companion's rollback copy, and the rollback restores both.
    #[test]
    fn pairing_records_round_trip_any_path() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("odd\nprefix/bin/mandara");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"\x7fELF shell 1").unwrap();
        let agent = exe.with_file_name(AGENT.binary);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        let shell_backup = install::backup_path(&exe);
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        assert_eq!(decode_path(&encode_path(&shell_backup)), Some(shell_backup.clone()));
        for bad in ["", "0", "zz", "6\n"] {
            assert_eq!(decode_path(bad), None, "{bad:?}");
        }
        install::rollback(&exe).unwrap();
        assert_eq!((std::fs::read(&exe).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF shell 1".to_vec(), b"\x7fELF agent 1".to_vec()));
    }

    /// After a companion failed to follow the shell, its stale rollback copy
    /// goes only while the shell is unchanged and the copy is still stale:
    /// one a successful retry paired with the shell stays.
    #[test]
    fn a_stale_rollback_copy_is_dropped_only_while_it_is_stale() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        install::replace(&exe, b"\x7fELF shell 3").unwrap();
        let shell = identity(&exe).unwrap();
        // The shell changed again since: the copy stays.
        drop_stale_backup(&exe, "another shell", &agent, &shell_backup);
        assert!(install::backup_path(&agent).is_file());
        // A retry paired a copy with the shell's: it stays.
        commit(&agent, b"\x7fELF agent 3", &shell_backup).unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        drop_stale_backup(&exe, &shell, &agent, &shell_backup);
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 2");
        // Stale, with the shell unchanged: dropped, record and all.
        std::fs::remove_file(pair_path(&agent)).unwrap();
        drop_stale_backup(&exe, &shell, &agent, &shell_backup);
        assert!(!install::backup_path(&agent).exists() && !pair_path(&agent).exists());
    }

    /// Two shells sharing one companion folder never restore, replace or
    /// remove each other's companion rollback copy.
    #[test]
    fn a_shared_companion_folder_keeps_each_installations_copy_to_itself() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("companions");
        let (a, b) = (root.path().join("a/mandara"), root.path().join("b/mandara"));
        for exe in [&a, &b] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, b"\x7fELF shell 1").unwrap();
            install::replace(exe, b"\x7fELF shell 2").unwrap();
        }
        let agent = shared.join(AGENT.binary);
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        // B's update keeps agent 1 for B.
        commit(&agent, b"\x7fELF agent 2", &install::backup_path(&b)).unwrap();
        assert_eq!(backup_of(&agent, &install::backup_path(&b)), Backup::Ours);
        assert_eq!(backup_of(&agent, &install::backup_path(&a)), Backup::Foreign);
        // A's install leaves B's copy alone; A's removal too.
        commit(&agent, b"\x7fELF agent 2 again", &install::backup_path(&a)).unwrap();
        assert_eq!(backup_of(&agent, &install::backup_path(&b)), Backup::Ours);
        remove_at(&agent, &install::backup_path(&a)).unwrap();
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 1");
        std::fs::write(&agent, b"\x7fELF agent 2").unwrap();
        // A's rollback leaves it too, and says so; B's restores it.
        let notes = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || restore_paired(&install::backup_path(&a), [(&AGENT, agent.clone())].into_iter()).unwrap());
        assert!(matches!(notes.as_slice(), [n] if n.contains("another Mandara installation")), "{notes:?}");
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 1");
        assert_eq!(restore_paired(&install::backup_path(&b), [(&AGENT, agent.clone())].into_iter()).unwrap(), Vec::<String>::new());
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 1");
    }

    /// Writers of one companion folder (updates, installs, removals,
    /// rollbacks) take turns.
    #[test]
    fn a_companion_install_waits_for_the_folder_lock() {
        let (_dir, exe, _agent) = shell_with_agent();
        let held = lock_for(&exe).unwrap().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                let lock = lock_for(&exe);
                tx.send(Instant::now()).unwrap();
                drop(lock);
            });
            std::thread::sleep(Duration::from_millis(200));
            let released = Instant::now();
            drop(held);
            assert!(rx.recv().unwrap() >= released, "it waited for the holder");
        });
    }
}
