//! Companions ([`mandara_version::companions`]): where they are, whether they
//! answer, and installing, updating and removing them for exactly the
//! running shell's version.
//!
//! A companion is installed on demand from the shell's own GitHub release
//! (`v<version>`): the release's `SHA256SUMS` must carry a valid signature,
//! `update.json` must match its line there, and the companion archive must
//! match both `update.json` and `SHA256SUMS`; the executable inside it must
//! match `update.json` again. It is written next to the shell under a
//! staging name of its own and renamed into place, while the shell and
//! companion folder are locked ([`mandara_version::companions::lock_shell`])
//! and only if the shell beside it is still the version it was downloaded
//! for. Every change here follows the rules in [`mandara_version::companions`]
//! (one lock, decide under it, check before reporting, recover loudly).
//! Package-managed installs ship companions in their packages and never
//! download them. Staging files an install killed before it finished left
//! behind are removed at the next update or start ([`sweep_staging`]).
//!
//! When the shell updates itself ([`super::apply`]), every installed
//! companion, and every missing one a feature in use needs ([`wanted_by`]),
//! is readied and staged first, then put in place with the shell under
//! one lock, its previous copy kept as `<binary>.old` for
//! [`super::install::rollback`]. One already installed is read before
//! anything is downloaded ([`from_installed`]): a file the release still
//! publishes unchanged is kept, and an earlier release's is rebuilt with a
//! small patch; the whole archive is the fallback. A companion that fails
//! to download keeps its old copy and is reported; the shell update itself
//! is never undone for it.
//!
//! An update from a version that had a feature built in leaves no
//! companion for it: the first start of each version looks for companions
//! features in use need and installs them ([`restore_missing`]), or says
//! how to get them. Nothing is downloaded for a feature not in use.
//!
//! **Rollback pairs.** A companion's `<binary>.old` is only restored with
//! the shell's `mandara.old` it was kept with ([`Backup`]), and only kept
//! with it when it is that shell copy's release (`same_release`).

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_delta::{MANIFEST_FILE, Manifest, Target};
use mandara_i18n::{t, tf, tk, tr};
pub(crate) use mandara_version::companions::identity;
use mandara_version::companions::{Backup, COMPANION_SUBCOMMAND, Handshake, LOCK_TIMEOUT, LockError, Malformed, ShellLock, backup_of, drop_backup, install_command, pair, pair_path};
pub use mandara_version::companions::{AGENT, ALL, BOOT_LOOK, Companion, INFO_FLAG, WALLGEN, find};
use serde::{Deserialize, Serialize};

use super::install::{self, Install};
use super::{AssetJson, Download, MAX_ARCHIVE_BYTES, MAX_BINARY_BYTES, MAX_JSON_BYTES, PatchDownload, Progress, REPO, ReleaseJson, asset_url, fetch, human_size, listed, signed_sums, unexpected};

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

/// The Studio page `companion` is installed from (an English key: translate
/// with `tr`), for every message that sends you there.
pub fn studio_page(companion: &Companion) -> &'static str {
    match companion.id {
        "wallgen" => tk("Wallpaper → Generator"),
        "boot-look" => tk("Themes → Boot"),
        _ => tk("AI Shell Agent"),
    }
}

/// A set of companions: the ones features in use need ([`wanted_by`]).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted(u8);

// One bit per companion.
const _: () = assert!(ALL.len() <= u8::BITS as usize);

impl Wanted {
    /// No companion.
    pub const NONE: Wanted = Wanted(0);

    fn bit(companion: &Companion) -> u8 {
        ALL.iter().position(|c| c.id == companion.id).map_or(0, |i| 1 << i)
    }

    /// This set and `companion`.
    pub fn with(self, companion: &Companion) -> Wanted {
        Wanted(self.0 | Self::bit(companion))
    }

    /// This set without `companion`.
    pub fn without(self, companion: &Companion) -> Wanted {
        Wanted(self.0 & !Self::bit(companion))
    }

    pub fn contains(self, companion: &Companion) -> bool {
        self.0 & Self::bit(companion) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The companions in the set, in [`ALL`]'s order.
    pub fn iter(self) -> impl Iterator<Item = &'static Companion> {
        ALL.iter().copied().filter(move |c| self.contains(c))
    }
}

/// Whether the built-in plugin `id`, one that ships switched off, is on in
/// `plugins`: switched on, and neither switched off nor removed since. The
/// wallpaper generator and Boot look both ship switched off, so this is
/// what the plugin registry decides for them too.
pub fn opt_in_plugin_on(plugins: &mandara_config::PluginsConfig, id: &str) -> bool {
    plugins.enabled.iter().any(|e| e == id) && !plugins.disabled.iter().any(|d| d == id) && !plugins.is_removed(id)
}

/// The companions the features in use in `config` need, and nothing else:
///
/// - the AI Shell Agent, when it is switched on or its settings were
///   changed from the defaults;
/// - the wallpaper generator, when its plugin is on (its schedule runs
///   only then, so a schedule left on with the plugin off needs nothing);
/// - Boot look, when its plugin is on.
pub fn wanted_by(config: &mandara_config::ShellConfig) -> Wanted {
    let agent = &config.launcher.agent;
    let agent_used = agent.enabled || *agent != mandara_config::agent::AgentConfig::default();
    let wallgen_used = opt_in_plugin_on(&config.plugins, mandara_config::wallgen::WALLGEN_ID);
    let boot_used = opt_in_plugin_on(&config.plugins, BOOT_LOOK_PLUGIN);
    let mut wanted = Wanted::NONE;
    for (companion, used) in [(&AGENT, agent_used), (&WALLGEN, wallgen_used), (&BOOT_LOOK, boot_used)] {
        if used {
            wanted = wanted.with(companion);
        }
    }
    wanted
}

/// The Boot look plugin's id.
const BOOT_LOOK_PLUGIN: &str = "boot-look";

/// What a companion answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum State {
    /// Not installed next to the shell.
    Missing,
    /// Speaks this shell's protocol. `current`: the same version as the
    /// shell. An agent of another release refuses this shell's requests,
    /// so it must be updated before it can be used; the other companions
    /// work, and an update brings them in line ([`same_release_only`]).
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
    /// The companion can serve requests from this shell: it speaks its
    /// protocol, and is its release when it must be ([`same_release_only`]:
    /// the agent of another release refuses every request,
    /// `command_agent::decode`, a check that still stands for one replaced
    /// after this status was read).
    pub fn usable(&self) -> bool {
        match self.state {
            State::Ready { current, .. } => current || !same_release_only(self.id),
            _ => false,
        }
    }

    /// One line for people (translated).
    pub fn describe(&self) -> String {
        match &self.state {
            State::Missing => t("Not installed").to_string(),
            State::Ready { version, current: true } => tf("Installed · {version}", &[("version", version)]),
            State::Ready { version, current: false } if same_release_only(self.id) => tf("Installed · {version}: update it to {shell} before using it", &[("version", version), ("shell", &super::running_version())]),
            State::Ready { version, current: false } => tf("Installed · {version} (an update to {shell} is available)", &[("version", version), ("shell", &super::running_version())]),
            State::Incompatible { version, .. } => tf("Version {version} doesn't match this Mandara; update it", &[("version", version)]),
            State::Broken { reason } => tf("Not working: {reason}", &[("reason", reason)]),
        }
    }
}

/// Whether the companion `id` serves only a shell of its own release (the
/// agent: its requests are refused otherwise); the others serve any shell
/// that speaks their protocol, an update only bringing them in line.
fn same_release_only(id: &str) -> bool {
    id == AGENT.id
}

/// Who manages companions for the shell at `shell_exe` (no package
/// manager is asked; the path decides).
pub fn ownership(shell_exe: &Path) -> Ownership {
    if mandara_version::companions::dir_for(shell_exe).is_none() {
        return Ownership::ReadOnly;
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
        Ownership::ReadOnly if shell_exe.is_absolute() => Some(super::install::read_only_note(shell_exe, &format!("mandara install --companion {}", companion.id))),
        Ownership::ReadOnly => Some(tf("{path} isn't writable; re-run `mandara install --companion {id}`", &[("path", &shell_exe.display()), ("id", &companion.id)])),
    }
}

/// A companion's download in a release, from its `update.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionDownload {
    pub archive: Download,
    /// The executable inside the archive.
    pub binary_sha256: String,
    pub binary_size: u64,
    /// Patches to it from earlier releases' builds (absent in answers
    /// cached by older versions).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PatchDownload>,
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
    Some(CompanionDownload {
        archive: super::archive_of(entry, assets)?,
        binary_sha256: entry.binary.sha256.clone(),
        binary_size: entry.binary.size,
        patches: entry.patches.iter().filter_map(|p| super::patch_of(p, assets)).collect(),
    })
}

/// The executable `d` publishes, made from the copy installed at `path`:
/// that copy itself when it is the same file (nothing is downloaded), or
/// rebuilt from it with the patch published for exactly that build. The
/// patch must match the signed `sums`, and the result `update.json`. An
/// error says why the archive is needed instead.
fn from_installed(companion: &Companion, d: &CompanionDownload, sums: &str, path: &Path, progress: &dyn Fn(Progress)) -> Result<Vec<u8>, String> {
    let sha = super::sha256_file(path).map_err(|e| e.to_string())?;
    let same = sha.eq_ignore_ascii_case(&d.binary_sha256);
    let patch = d.patches.iter().find(|p| p.from_sha256.eq_ignore_ascii_case(&sha));
    if !same && patch.is_none() {
        return Err(t("no patch from your version is published").to_string());
    }
    // What is read is checked again below, whatever happened to the file
    // since it was hashed.
    let mut installed = Vec::new();
    super::open_regular(path).and_then(|f| f.take(MAX_BINARY_BYTES).read_to_end(&mut installed)).map_err(|e| e.to_string())?;
    let Some(patch) = patch.filter(|_| !same) else {
        return if mandara_delta::sha256_hex(&installed).eq_ignore_ascii_case(&d.binary_sha256) { Ok(installed) } else { Err(tf("another install changed {path} meanwhile", &[("path", &path.display())])) };
    };
    progress(Progress::Step(tf("Downloading {title} ({size})…", &[("title", &tr(companion.title)), ("size", &human_size(patch.download.size))])));
    let bytes = super::download(&patch.download, patch.download.size.max(1), progress).map_err(|(e, _)| e)?;
    listed(sums, &patch.download.file, &bytes)?;
    mandara_delta::apply_verified(&installed, &bytes, d.binary_size, &d.binary_sha256)
}

/// The executable `d` publishes, by the smallest download: from the copy
/// `installed` when there is one ([`from_installed`]), else the archive.
fn ready_binary(companion: &Companion, d: &CompanionDownload, sums: &str, installed: Option<&Path>, progress: &dyn Fn(Progress)) -> Result<Vec<u8>, String> {
    if let Some(path) = installed {
        match from_installed(companion, d, sums, path, progress) {
            Ok(bin) => return Ok(bin),
            Err(why) => tracing::info!("{} needs its whole archive: {why}", companion.binary),
        }
    }
    fetch_binary(companion, d, sums, progress)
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

/// Locks the shell at `exe` and its companions beside it
/// ([`mandara_version::companions::lock_shell`], the installer's lock too).
pub(crate) fn lock_for(exe: &Path) -> Result<ShellLock, String> {
    mandara_version::companions::lock_shell(exe, LOCK_TIMEOUT).map_err(|e| lock_error(&e))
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
    if running_image(exe, version) {
        return Ok(());
    }
    match shell_version(exe) {
        Some(found) if found.trim_start_matches('v') == version.trim_start_matches('v') => Ok(()),
        Some(found) => Err(tf("{path} is now Mandara {found}, not {version}: restart Mandara and Studio, then install again", &[("path", &exe.display()), ("found", &found), ("version", &version)])),
        None => Err(tf("{path} didn't say its version, so nothing was installed beside it", &[("path", &exe.display())])),
    }
}

/// The version the shell at `exe` says it is (`--version`, bounded);
/// `None` when it doesn't say.
pub(crate) fn shell_version(exe: &Path) -> Option<String> {
    let mut command = Command::new(exe);
    command.arg(VERSION_FLAG);
    bounded_output(command, VERSION_TIMEOUT, MAX_VERSION_BYTES).ok().and_then(|out| String::from_utf8_lossy(&out).split_whitespace().nth(1).map(str::to_string))
}

/// Whether `exe` is this very process's image, and `version` its version
/// (nothing is started or read to know).
#[cfg(target_os = "linux")]
pub(crate) fn running_image(exe: &Path, version: &str) -> bool {
    version == super::running_version() && same_file(Path::new("/proc/self/exe"), exe)
}

/// [`running_image`] where the running image can't be named: never.
#[cfg(not(target_os = "linux"))]
pub(crate) fn running_image(_exe: &Path, _version: &str) -> bool {
    false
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
/// - nothing at all when `dest` already holds `bin`;
/// - a copy already paired with it stays;
/// - otherwise, when the shell has a rollback copy and the companion being
///   replaced is that shell copy's release (`same_release`, asked only
///   then), the companion becomes the copy, paired with it;
/// - else a stale companion copy is dropped: with no shell rollback copy
///   there is no earlier shell to go back to, and a companion that didn't
///   follow an earlier update is no copy for the shell kept now (a
///   rollback then says no matching copy is kept).
///
/// Call with the shell locked ([`lock_for`]).
///
/// [`install::Replaced::NotSynced`] when the companion is in place but its
/// folder couldn't be synced after (a failure before the rename stays an
/// error: the previous one is still installed); one already in place is
/// synced again, so installing it again finishes that.
fn commit(dest: &Path, bin: &[u8], shell_backup: &Path, same_release: &dyn Fn() -> bool) -> std::io::Result<install::Replaced> {
    commit_with(dest, bin, shell_backup, same_release, &access, &install::fsync_dir)
}

/// [`commit`], with `access` saying what you may do with the file at a
/// path ([`access`]) and folders synced with `sync` ([`install::fsync_dir`];
/// tests make it fail).
fn commit_with(dest: &Path, bin: &[u8], shell_backup: &Path, same_release: &dyn Fn() -> bool, access: &dyn Fn(&Path) -> Access, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> std::io::Result<install::Replaced> {
    // Already this very file (a repair or reinstall of the same version)
    // that you can run, or yours and made runnable again: nothing is
    // replaced, so no rollback copy is made of it either. Someone else's
    // that you can't run is replaced below by a copy of your own, as any
    // other file is (when the folder lets you).
    if holds(dest, bin) && make_executable(dest, access)? {
        return Ok(placed(dest, sync(dest.parent().unwrap_or(Path::new(".")))));
    }
    commit_file(dest, stage(dest, bin)?, shell_backup, same_release, sync)
}

/// How a companion in place at `dest` ended, its folder `synced` or not
/// ([`install::Replaced`]).
fn placed(dest: &Path, synced: std::io::Result<()>) -> install::Replaced {
    match synced {
        Ok(()) => install::Replaced::Done,
        Err(e) => install::Replaced::NotSynced(tf(
            "{path} is in place, but its folder couldn't be saved to disk for certain ({error}); installing it again saves it, and until then the machine going down may bring the previous copy back",
            &[("path", &dest.display()), ("error", &e)],
        )),
    }
}

/// Whether you can run the file at `path` (`access`), once its
/// permission to run is put back when it is yours and lost it ([`Access`]).
/// `false`: someone else's you can't run, so it must be replaced by a copy
/// of your own.
fn make_executable(path: &Path, access: &dyn Fn(&Path) -> Access) -> std::io::Result<bool> {
    match access(path) {
        Access::Run => Ok(true),
        Access::Repair => {
            repair_mode(path)?;
            Ok(access(path) == Access::Run)
        }
        Access::Neither => Ok(false),
    }
}

/// Puts back the permission to run the file at `path` (yours, which lost
/// it), on the very file (no copy, the same inode), and syncs it so the
/// repair is on disk before it counts: opened without waiting (a FIFO
/// put there would never answer), changed only when it is a regular file.
fn repair_mode(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, tf("{path} isn't a regular file", &[("path", &path.display())])));
    }
    file.set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE))?;
    file.sync_all()
}

/// Writes `bin` beside `dest` under a staging name of its own (executable,
/// synced), ready to be renamed into place by [`commit_file`]. Removed when
/// dropped, unless it was renamed into place: a failed install never leaves
/// it behind, and never removes another's. It stays locked while it is held
/// (an update holds it through the shell's download), so a sweep of files
/// left behind ([`sweep_staging`]) never takes it.
fn stage(dest: &Path, bin: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = dest.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut staged = tempfile::Builder::new().prefix(&staging_prefix(dest)).suffix(STAGED_SUFFIX).tempfile_in(dir)?;
    // Where files can't be locked, a sweep can't tell it is free either,
    // and leaves it.
    let _ = staged.as_file().try_lock();
    mandara_install::files::write_program(staged.as_file_mut(), bin)?;
    staged.as_file().set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE))?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

/// `.<name>.`: the start of the staging names of `dest`'s files.
fn staging_prefix(dest: &Path) -> String {
    format!(".{}.", dest.file_name().unwrap_or_default().to_string_lossy())
}

/// Whether `name` is a staging name [`stage`] (or [`keep_backup`]) gives
/// a file of `binary`: `.<binary>.<random letters and digits>.new`.
fn staging_name_of(name: &str, binary: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|n| n.strip_prefix(binary))
        .and_then(|n| n.strip_prefix('.'))
        .and_then(|n| n.strip_suffix(STAGED_SUFFIX))
        .is_some_and(|random| !random.is_empty() && random.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// How old a companion's staging file must be before it counts as left
/// behind by an install or update that was killed or lost power.
const STALE_STAGING_AGE: Duration = Duration::from_secs(10 * 60);

/// Suffix of the record an installer keeps of a switch in progress
/// (`.<name>.switch`, `mandara install`'s): its files are what undoes it.
const SWITCH_JOURNAL_SUFFIX: &str = ".switch";

/// Removes the companion staging files ([`stage`]) that an install or
/// update killed (or cut off by a power loss) before it finished left
/// beside the shell at `shell`. Only files named as [`stage`] names a
/// companion's, only plain files at least `age` old, never one an update
/// still holds (locked, [`stage`]), and nothing while an installer's
/// switch stopped halfway is recorded there. Best effort: what was removed
/// is returned. Call with the shell locked (`_lock`).
fn sweep_staging(shell: &Path, age: Duration, _lock: &ShellLock) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    let Some(dir) = mandara_version::companions::path_for(&AGENT, shell).and_then(|p| p.parent().map(Path::to_path_buf)) else { return removed };
    let Ok(entries) = std::fs::read_dir(&dir) else { return removed };
    let names: Vec<String> = entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    if names.iter().any(|n| n.starts_with('.') && n.ends_with(SWITCH_JOURNAL_SUFFIX)) {
        return removed;
    }
    let now = std::time::SystemTime::now();
    for name in names.iter().filter(|n| ALL.iter().any(|c| staging_name_of(n, c.binary))) {
        let path = dir.join(name);
        if !left_behind(&path, now, age) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {
                tracing::info!("removed {}, left behind by an install that didn't finish", path.display());
                removed.push(path);
            }
            Err(e) => tracing::warn!("{} was left behind by an install that didn't finish and couldn't be removed: {e}", path.display()),
        }
    }
    if !removed.is_empty()
        && let Ok(d) = std::fs::File::open(&dir)
    {
        let _ = d.sync_all();
    }
    removed
}

/// Whether the file at `path` is a plain file at least `age` old (at
/// `now`) that nobody holds locked ([`stage`]).
fn left_behind(path: &Path, now: std::time::SystemTime, age: Duration) -> bool {
    let Ok(meta) = path.symlink_metadata() else { return false };
    let old = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|a| a >= age);
    meta.is_file() && old && std::fs::File::open(path).is_ok_and(|f| f.try_lock().is_ok())
}

/// [`sweep_staging`] of files [`STALE_STAGING_AGE`] old, when the shell's
/// folder is free right now (it never waits: a busy folder is being
/// installed into, and the next update or start sweeps).
pub(crate) fn sweep_left_behind(shell: &Path) {
    if let Ok(lock) = mandara_version::companions::lock_shell(shell, Duration::ZERO) {
        sweep_staging(shell, STALE_STAGING_AGE, &lock);
    }
}

/// [`commit`] of a file already [`stage`]d beside `dest`: keeps the
/// rollback copy that goes with the shell's, then renames it into place,
/// folders synced with `sync` (how it ended: [`commit`]).
/// Call with the shell locked ([`lock_for`]).
fn commit_file(dest: &Path, staged: tempfile::NamedTempFile, shell_backup: &Path, same_release: &dyn Fn() -> bool, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> std::io::Result<install::Replaced> {
    let dir = dest.parent().unwrap_or(Path::new("."));
    match backup_of(dest, shell_backup) {
        Backup::Ours => {}
        Backup::None | Backup::Stale if shell_backup.is_file() && dest.is_file() && same_release() => {
            keep_backup(dest)?;
            pair(dest, shell_backup)?;
            std::fs::File::open(pair_path(dest))?.sync_all()?;
        }
        Backup::None | Backup::Stale => drop_backup(dest)?,
    }
    // The rollback copy and its record are on disk before the new
    // companion is: a power loss never leaves a new one whose previous
    // copy is short, or isn't known to go with the shell's.
    sync(dir)?;
    staged.persist(dest).map_err(|e| e.error)?;
    Ok(placed(dest, sync(dir)))
}

/// Makes `dest` its own rollback copy (`<binary>.old`, a hard link or a
/// copy), in place of the one there: the new copy is made under a staging
/// name first and renamed over the old one, so when it can't be made the
/// older copy is still there. Its record goes first (a copy with no record
/// is never restored), and [`pair`] writes the new one. Call with the shell
/// locked ([`lock_for`]).
fn keep_backup(dest: &Path) -> std::io::Result<()> {
    keep_backup_with(dest, &link_or_copy)
}

/// [`keep_backup`], the new copy of `dest` made at a free name by `make`.
fn keep_backup_with(dest: &Path, make: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let dir = dest.parent().unwrap_or(Path::new("."));
    if let Err(e) = std::fs::remove_file(pair_path(dest))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e);
    }
    let copy = tempfile::Builder::new().prefix(&staging_prefix(dest)).suffix(STAGED_SUFFIX).make_in(dir, |path| make(dest, path))?;
    copy.into_temp_path().persist(install::backup_path(dest)).map_err(|e| e.error)
}

/// `file` at `path` too (which must be free): a hard link, or a copy where
/// links aren't possible (synced, so the rollback copy that goes in place
/// is never short after a power loss). A taken `path` fails as such, so
/// another is tried.
fn link_or_copy(file: &Path, path: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(file, path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => std::fs::copy(file, path).and_then(|_| std::fs::File::open(path)?.sync_all()).inspect_err(|_| {
            let _ = std::fs::remove_file(path);
        }),
        Ok(()) => Ok(()),
    }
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
    let bin = ready_binary(companion, &d, &sums, Some(dest.as_path()).filter(|p| p.is_file()), progress)?;
    progress(Progress::Step(t("Installing…").to_string()));
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    commit_settled(companion, shell, &dest, &bin, still_current, &|| same_release(companion, &dest, &install::backup_path(shell)))?;
    Ok(dest)
}

/// Writes `bin` to `dest` beside the shell at `shell` ([`commit`]), with
/// the shell locked and an update of it that stopped halfway settled
/// first ([`install::recover`]): until then `mandara.old` may be a slot
/// that update was filling, which would make the agent's rollback copy
/// look stale and be dropped although a rollback can still reach the
/// shell it goes with. `still_current` must confirm, under the lock, that
/// the shell is still the one asked for.
fn commit_settled(companion: &Companion, shell: &Path, dest: &Path, bin: &[u8], still_current: &dyn Fn() -> Result<(), String>, same_release: &dyn Fn() -> bool) -> Result<(), String> {
    let _lock = lock_for(shell)?;
    settle(companion, shell)?;
    still_current()?;
    match commit(dest, bin, &install::backup_path(shell), same_release).map_err(|e| format!("{}: {e}", dest.display()))? {
        install::Replaced::Done => Ok(()),
        // In place, but not surely on disk: said, so it is installed again
        // (which syncs it), never taken for done.
        install::Replaced::NotSynced(why) => Err(why),
    }
}

/// Whether the companion at `path` is the release of the shell at `shell`:
/// its handshake's version (whatever protocol it speaks), which the shell
/// must say too (`--version`). Both are bounded; one that doesn't answer
/// isn't the same release.
fn same_release(companion: &Companion, path: &Path, shell: &Path) -> bool {
    match probe(companion, path) {
        State::Ready { version, .. } | State::Incompatible { version, .. } => shell_is(shell, &version).is_ok(),
        State::Missing | State::Broken { .. } => false,
    }
}

/// Removes `companion` (and its rollback copy) from beside the running
/// shell, while that shell is still this process's version.
pub fn remove(companion: &'static Companion) -> Result<PathBuf, String> {
    let shell = mandara_config::paths::self_exe();
    if let Some(why) = refusal(companion, ownership(&shell), &shell) {
        return Err(why);
    }
    let path = mandara_version::companions::path_for(companion, &shell).ok_or_else(|| refusal(companion, Ownership::ReadOnly, &shell).unwrap_or_default())?;
    let version = super::running_version();
    remove_with(&shell, &path, &|| {
        shell_is(&shell, version).map_err(|_| tf("{path} isn't the Mandara that asked for this any more (it was updated meanwhile), so the {title} wasn't removed: restart Mandara and Studio, then try again", &[("path", &shell.display()), ("title", &tr(companion.title))]))
    })?;
    Ok(path)
}

/// Removes the companion at `path` beside the shell at `shell`, with its
/// rollback copy, while the shell is locked and only when `still_current`
/// confirms, under that lock, that the shell is still the one the removal
/// was asked for: a removal queued in an older Studio never takes a newer
/// release's agent, or its rollback copy, after an update.
fn remove_with(shell: &Path, path: &Path, still_current: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
    let _lock = lock_for(shell)?;
    still_current()?;
    remove_at(path)
}

/// [`mandara_version::companions::remove_companion`], worded.
fn remove_at(path: &Path) -> Result<(), String> {
    mandara_version::companions::remove_companion(path).map_err(|e| e.to_string())
}

/// The action key of a notification offering to install a companion
/// (`<prefix><id>`); the shell answers it with [`install`].
pub const INSTALL_ACTION_PREFIX: &str = "mandara.companion-install:";

/// Where the check at start for companions missing after an update
/// ([`restore_missing`]) records the versions it ran for, in the cache
/// folder (a file of its own, so it never races the update notifications'
/// record).
const RESTORED_FILE: &str = "companions-restored.json";
/// The start of each companion's key in that record
/// (`companions.<id>`).
const RESTORED_KEY: &str = "companions";

/// What [`restore_missing`] did about one missing companion that a feature
/// in use needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Installed, quietly: nothing to say.
    Installed(&'static Companion),
    /// Installing it failed (why): the notification offers to try again.
    Failed(&'static Companion, String),
    /// A package manager installed Mandara, and its package must bring the
    /// companion: the notification says so.
    Package(&'static Companion),
    /// It can't be installed here (why, [`refusal`]).
    Refused(&'static Companion, String),
}

impl Notice {
    pub fn companion(&self) -> &'static Companion {
        match self {
            Notice::Installed(c) | Notice::Failed(c, _) | Notice::Package(c) | Notice::Refused(c, _) => c,
        }
    }

    /// The notification it needs (summary and body, translated); `None`
    /// for one installed quietly.
    pub fn message(&self) -> Option<(String, String)> {
        let c = self.companion();
        let body = match self {
            Notice::Installed(_) => return None,
            Notice::Failed(_, error) => return Some(failed_message(c, error)),
            Notice::Package(_) => tf("{title} now runs in its own program, {binary}, which your Mandara package didn't install. Install or update Mandara's package with your package manager, then restart Mandara.", &[("title", &tr(c.title)), ("binary", &c.binary)]),
            Notice::Refused(_, reason) => tf("{title} now runs in its own program, {binary}, which isn't installed: {reason}", &[("title", &tr(c.title)), ("binary", &c.binary), ("reason", reason)]),
        };
        Some((needs_summary(c), body))
    }

    /// The Install action its notification offers, `(key, label)`.
    pub fn action(&self) -> Option<(String, String)> {
        matches!(self, Notice::Failed(..)).then(|| install_action(self.companion()))
    }
}

/// "{title} needs its companion", translated.
fn needs_summary(companion: &Companion) -> String {
    tf("{title} needs its companion", &[("title", &tr(companion.title))])
}

/// The notification for a companion a feature in use needs that couldn't
/// be installed (`error`): summary and body, translated, its command
/// naming the running shell. It goes with [`install_action`].
pub fn failed_message(companion: &Companion, error: &str) -> (String, String) {
    let command = install_command(&mandara_config::paths::self_exe(), companion.id);
    let body = tf(
        "{title} now runs in its own program, {binary}, and installing it didn't work ({error}). Press Install to try again, or install it in Studio → {page} or with `{command}`.",
        &[("title", &tr(companion.title)), ("binary", &companion.binary), ("error", &error), ("page", &tr(studio_page(companion))), ("command", &command)],
    );
    (needs_summary(companion), body)
}

/// The notification for a companion just installed from one: summary and
/// body, translated.
pub fn installed_message(companion: &Companion) -> (String, String) {
    (tf("{title} is installed", &[("title", &tr(companion.title))]), tf("{binary} is installed beside Mandara and ready to use.", &[("binary", &companion.binary)]))
}

/// The Install action for `companion`, `(key, label)`.
pub fn install_action(companion: &Companion) -> (String, String) {
    (format!("{INSTALL_ACTION_PREFIX}{}", companion.id), t("Install").to_string())
}

/// The companion an action key ([`install_action`]) asks to install.
pub fn install_action_target(key: &str) -> Option<&'static Companion> {
    key.strip_prefix(INSTALL_ACTION_PREFIX).and_then(find)
}

/// Once per shell version for each companion, when the shell starts: each
/// companion a feature in use needs (`wanted`) that isn't installed beside
/// the running shell (an update from a version that had the feature built
/// in, or a companion removed since) is installed when Mandara manages
/// itself, through the same verified path as `mandara companion install`;
/// so is one that isn't this version's (its download failed during the
/// update). Otherwise, or when that fails, what to tell you is returned:
/// each of those counts as done only once it was shown ([`notice_shown`]),
/// so one that couldn't be is looked at again at the next start. Staging
/// files an install killed before it finished left behind go first
/// ([`sweep_left_behind`]). Blocking: call on a background thread.
pub fn restore_missing(wanted: Wanted) -> Vec<Notice> {
    let shell = mandara_config::paths::self_exe();
    let notices = restore_missing_with(&restored_record(), super::running_version(), &shell, ownership(&shell), wanted, &is_current, &|c| install(c, &|_| {}).map(drop));
    for n in &notices {
        match n {
            Notice::Installed(c) => tracing::info!("{} was missing for a feature in use; installed it", c.binary),
            Notice::Failed(c, e) => tracing::warn!("{} is missing for a feature in use and couldn't be installed: {e}", c.binary),
            Notice::Package(c) | Notice::Refused(c, _) => tracing::warn!("{} is missing for a feature in use", c.binary),
        }
    }
    notices
}

/// Records that the notification of a [`restore_missing`] notice about
/// `companion` was shown, so this version doesn't look at it again.
pub fn notice_shown(companion: &Companion) {
    notice_shown_in(&restored_record(), super::running_version(), companion);
}

/// [`notice_shown`] in `record`, for `version`.
pub fn notice_shown_in(record: &Path, version: &str, companion: &Companion) {
    super::record(record, &restored_key(companion), version);
}

/// [`RESTORED_FILE`] in the cache folder.
fn restored_record() -> PathBuf {
    mandara_config::paths::cache_dir().join(RESTORED_FILE)
}

/// The key of `companion` in [`RESTORED_FILE`].
fn restored_key(companion: &Companion) -> String {
    format!("{RESTORED_KEY}.{}", companion.id)
}

/// Whether the companion at `path` is the running shell's release and
/// answers ([`probe`]).
fn is_current(companion: &Companion, path: &Path) -> bool {
    matches!(probe(companion, path), State::Ready { current: true, .. })
}

/// [`restore_missing`] for the shell at `shell` (managed as `ownership`) of
/// `version`, recorded in `record`; `current` says whether an installed
/// companion is `version`'s (asked only of companions Mandara manages
/// itself), and `install` installs one. A companion is not looked at again
/// for `version` once it needed nothing, was installed, or its notice was
/// shown ([`notice_shown_in`]); a run stopped before the end is done again
/// at the next start. A development build builds its companions itself, so
/// nothing is said about it.
pub fn restore_missing_with(record: &Path, version: &str, shell: &Path, ownership: Ownership, wanted: Wanted, current: &dyn Fn(&Companion, &Path) -> bool, install: &dyn Fn(&'static Companion) -> Result<(), String>) -> Vec<Notice> {
    if ownership == Ownership::SelfManaged {
        sweep_left_behind(shell);
    }
    wanted
        .iter()
        .filter(|c| !super::recorded(record, &restored_key(c), version))
        .filter_map(|c| {
            let installed = mandara_version::companions::path_for(c, shell).filter(|p| p.is_file());
            let notice = match (ownership, installed) {
                (Ownership::SelfManaged, Some(path)) if current(c, &path) => None,
                (Ownership::SelfManaged, _) => Some(match install(c) {
                    Ok(()) => Notice::Installed(c),
                    Err(e) => Notice::Failed(c, e),
                }),
                (_, Some(_)) | (Ownership::Dev, None) => None,
                (Ownership::Managed, None) => Some(Notice::Package(c)),
                (Ownership::ReadOnly, None) => Some(Notice::Refused(c, refusal(c, ownership, shell).unwrap_or_default())),
            };
            // Done, unless there is something to tell: that is done once
            // it was told.
            if notice.as_ref().is_none_or(|n| n.message().is_none()) {
                super::record(record, &restored_key(c), version);
            }
            notice
        })
        .collect()
}

/// What answering an Install action ([`install_action`]) did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// No feature in use needs the companion (any more): nothing was done.
    NotWanted,
    /// It is already there and the running shell's release: nothing was
    /// done.
    Current(PathBuf),
    /// It was installed here.
    Installed(PathBuf),
}

/// Answers an Install action of one of the shell's own notifications:
/// installs `companion` through the verified path ([`install`]) only while a
/// feature in use needs it (`wanted`, [`wanted_by`]) and it is missing or
/// isn't the running shell's release. Blocking: call on a background
/// thread.
pub fn install_asked(companion: &'static Companion, wanted: Wanted) -> Result<Asked, String> {
    let shell = mandara_config::paths::self_exe();
    install_asked_with(&shell, companion, wanted, &is_current, &|c| install(c, &|_| {}))
}

/// [`install_asked`] beside the shell at `shell`; `current` says whether an
/// installed companion is its release, and `install` installs one.
pub fn install_asked_with(shell: &Path, companion: &'static Companion, wanted: Wanted, current: &dyn Fn(&Companion, &Path) -> bool, install: &dyn Fn(&'static Companion) -> Result<PathBuf, String>) -> Result<Asked, String> {
    if !wanted.contains(companion) {
        return Ok(Asked::NotWanted);
    }
    if let Some(path) = mandara_version::companions::path_for(companion, shell).filter(|p| p.is_file())
        && current(companion, &path)
    {
        return Ok(Asked::Current(path));
    }
    install(companion).map(Asked::Installed)
}

/// How updating one companion with the shell went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionUpdate {
    pub id: &'static str,
    pub title: &'static str,
    /// It wasn't installed: a feature in use needs it, so the update added
    /// it ([`ApplyOptions::wanted`](super::ApplyOptions::wanted)).
    pub added: bool,
    /// Why this update couldn't update (or add) it. What is installed now
    /// isn't known for certain: another update may have changed it
    /// meanwhile.
    pub error: Option<String>,
    /// Updated or added, but its folder couldn't be saved to disk for
    /// certain (translated; installing it again saves it).
    pub incomplete: Option<String>,
    /// The command that installs it again beside the shell that was
    /// updated ([`mandara_version::companions::install_command`]).
    pub command: String,
}

/// One companion readied for an update before the shell is replaced:
/// downloaded, verified and written beside the shell under a staging name
/// ([`stage_for_update`]), or why it couldn't be. [`commit_staged`] puts it
/// in place; dropped unused, its staging file goes.
pub struct Staged {
    companion: &'static Companion,
    path: PathBuf,
    /// Its identity when the update began (`None`: it wasn't installed and
    /// is being added for a feature in use).
    before: Option<String>,
    file: Result<StagedFile, String>,
}

/// A staged companion executable and what it holds (as `update.json`
/// published it, and as it was verified).
struct StagedFile {
    file: tempfile::NamedTempFile,
    size: u64,
    sha256: String,
}

/// Before the shell at `exe` is replaced by `info`'s version: readies each
/// companion installed beside it, and each missing one a feature in use
/// needs (`wanted`), for that version, one at a time (so at most one
/// companion is held in memory): made from the installed copy or downloaded
/// ([`ready_binary`]; always downloaded whole with `full_only`), checked
/// against the signed release, then written beside the shell under a
/// staging name. Nothing is put in place yet. A companion that can't be
/// readied carries why.
pub(crate) fn stage_for_update(info: &super::UpdateInfo, exe: &Path, wanted: Wanted, full_only: bool, progress: &dyn Fn(Progress)) -> Vec<Staged> {
    let Some(sums) = info.signed_sums.as_deref() else { return Vec::new() };
    let mut out = Vec::new();
    for companion in ALL.iter().copied() {
        let Some(path) = mandara_version::companions::path_for(companion, exe) else { continue };
        // What is there now, read before anything is downloaded: what
        // changes meanwhile is decided again under the lock.
        let before = identity(&path);
        if before.is_none() && !wanted.contains(companion) {
            continue;
        }
        let file = match info.companions.get(companion.id) {
            None => Err(tf("Mandara {version} has no {title} for {target}", &[("version", &info.latest), ("title", &tr(companion.title)), ("target", &info.target)])),
            Some(d) => ready_binary(companion, d, sums, (before.is_some() && !full_only).then_some(path.as_path()), progress)
                .and_then(|bin| stage(&path, &bin).map_err(|e| format!("{}: {e}", path.display())))
                .map(|file| StagedFile { file, size: d.binary_size, sha256: d.binary_sha256.clone() }),
        };
        out.push(Staged { companion, path, before, file });
    }
    out
}

/// Right after the shell at `exe` was replaced by `info`'s version, with
/// the shell and companion folder still locked (`_lock`): puts each
/// companion [`stage_for_update`] readied in place beside `shell`, the
/// identity of the shell just installed (`None`: it couldn't be read, so no
/// companion is touched and each says why). Each keeps its previous copy for
/// rollback, paired with the shell's; one that failed keeps its current copy
/// (which is what goes with the shell's rollback copy now) and drops a stale
/// rollback copy.
///
/// A companion removed while its download ran stays removed (and isn't
/// listed). One replaced (or, when it was being added, installed) meanwhile
/// counts as done only when it is the very file this update would write;
/// anything else (another party put another file there) is reported as a
/// conflict and left as it is.
pub(crate) fn commit_staged(staged: Vec<Staged>, info: &super::UpdateInfo, exe: &Path, shell: Option<&str>, lock: &ShellLock) -> Vec<CompanionUpdate> {
    let shell_backup = install::backup_path(exe);
    let mut out = Vec::new();
    for Staged { companion, path, before, file } in staged {
        let added = before.is_none();
        let result = match (shell, file) {
            (None, _) => Err(tf("{path} changed while its companions were updating", &[("path", &exe.display())])),
            (Some(_), Err(e)) => Err(e),
            (Some(_), Ok(staged)) => commit_one(&path, before.as_deref(), staged, &shell_backup, &|| same_release(companion, &path, &shell_backup), &access, &install::fsync_dir),
        };
        match result {
            Ok(None) => tracing::info!("{} was removed while it downloaded; it stays removed", companion.binary),
            Ok(Some(replaced)) => {
                if added {
                    tracing::info!("{} {} added for a feature in use", companion.binary, info.latest);
                }
                let incomplete = match replaced {
                    install::Replaced::Done => None,
                    install::Replaced::NotSynced(why) => Some(why),
                };
                out.push(CompanionUpdate { id: companion.id, title: companion.title, added, error: None, incomplete, command: install_command(exe, companion.id) });
            }
            Err(e) => {
                tracing::warn!("{} wasn't updated: {e}", companion.binary);
                // A stale copy that couldn't be dropped is reported too.
                let e = match shell.map(|shell| drop_stale_backup(exe, shell, &path, &shell_backup, lock)) {
                    Some(Err(kept)) => format!("{e}; {kept}"),
                    _ => e,
                };
                out.push(CompanionUpdate { id: companion.id, title: companion.title, added, error: Some(e), incomplete: None, command: install_command(exe, companion.id) });
            }
        }
    }
    out
}

/// The identity of the companion file at `path`, looked at as the slot a
/// companion goes in: `None` when nothing is there (removed: it stays
/// removed), and an error when something else is (a folder, a FIFO, a
/// link that leads nowhere: a conflict, left as it is) or it can't be
/// looked at.
fn slot(path: &Path) -> Result<Option<String>, String> {
    match std::fs::metadata(path) {
        // Nothing at the end of it: the entry itself tells a removal from
        // a link to nowhere.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match path.symlink_metadata() {
            Ok(_) => Err(tf("another install changed {path} meanwhile", &[("path", &path.display())])),
            Err(_) => Ok(None),
        },
        Err(e) => Err(format!("{}: {e}", path.display())),
        Ok(m) if !m.is_file() => Err(tf("another install changed {path} meanwhile", &[("path", &path.display())])),
        Ok(m) => Ok(mandara_version::companions::identity_of(&m)),
    }
}

/// Settles an update of the shell at `exe` that stopped halfway
/// ([`install::recover`]), so `mandara.old` is the copy of the shell the
/// last update that switched replaced, before a companion's rollback copy
/// is decided by it. Call with the shell locked.
fn settle(companion: &Companion, exe: &Path) -> Result<(), String> {
    install::recover(exe).map_err(|e| tf("An update that was stopped halfway couldn't be settled ({error}), so the {title} wasn't installed", &[("error", &e), ("title", &tr(companion.title))]))
}

/// One companion readied by [`stage_for_update`] (`staged`), put in place
/// at `path` under the lock: what was there when it was readied is
/// `before`. `Ok(None)`: it was removed meanwhile and stays removed; else
/// how it was put in place ([`commit`]), folders synced with `sync`.
///
/// - Unchanged since: when it already is the file the update would write
///   and you can run it (or it is yours and made runnable again), nothing
///   is replaced; otherwise the staged file goes in, keeping its rollback
///   copy ([`commit_file`]).
/// - Replaced (or installed) meanwhile: done only when it is exactly that
///   file and you can run it ([`replaced_with`]); anything else is a
///   conflict, left as it is.
fn commit_one(path: &Path, before: Option<&str>, staged: StagedFile, shell_backup: &Path, same_release: &dyn Fn() -> bool, access: &dyn Fn(&Path) -> Access, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<Option<install::Replaced>, String> {
    let StagedFile { file, size, sha256 } = staged;
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    // Nothing there: removed meanwhile (it stays removed), or still to be
    // added. Something that isn't a file (a folder took its place) is a
    // conflict, never a silent skip.
    let now = slot(path)?;
    if now.is_none() && before.is_some() {
        Ok(None)
    } else if now.as_deref() == before {
        if holds_sha(path, size, &sha256) && make_executable(path, access).map_err(at)? {
            Ok(Some(placed(path, sync(path.parent().unwrap_or(Path::new("."))))))
        } else {
            commit_file(path, file, shell_backup, same_release, sync).map(Some).map_err(at)
        }
    } else if replaced_with(path, size, &sha256, access) {
        // Put there by another install, whose own folder sync may have
        // failed: synced again before it counts.
        Ok(Some(placed(path, sync(path.parent().unwrap_or(Path::new("."))))))
    } else {
        Err(tf("another install changed {path} meanwhile", &[("path", &path.display())]))
    }
}

/// Whether another install that replaced the companion at `path` while
/// an update downloaded it put there exactly the file the update would
/// write (`size` bytes hashing to `sha256`), one you can run (`access`):
/// only then does it count as updated.
fn replaced_with(path: &Path, size: u64, sha256: &str, access: &dyn Fn(&Path) -> Access) -> bool {
    holds_sha(path, size, sha256) && access(path) == Access::Run
}

/// Whether the file at `path` holds `size` bytes hashing to `sha256`, read
/// a piece at a time (never whole in memory), and only when it is a
/// regular file (never waited on: [`super::sha256_file`]).
fn holds_sha(path: &Path, size: u64, sha256: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size) && super::sha256_file(path).is_ok_and(|sha| sha.eq_ignore_ascii_case(sha256))
}

/// What you (the user running Mandara) may do with an installed file.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Access {
    /// Run it (the kernel's own execute check for you: owner, group and
    /// other bits, ACLs, root).
    Run,
    /// Not run it, but it is yours, so its mode can be put back.
    Repair,
    /// Neither: it is someone else's, or not a file.
    Neither,
}

/// [`Access`] to the file at `path`.
fn access(path: &Path) -> Access {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(meta) = std::fs::metadata(path) else { return Access::Neither };
    if !meta.is_file() {
        Access::Neither
    } else if rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok() {
        Access::Run
    } else if meta.uid() == rustix::process::geteuid().as_raw() {
        Access::Repair
    } else {
        Access::Neither
    }
}

/// Whether the file at `path` holds exactly `bytes`, compared as it is
/// read (never a second copy in memory).
fn holds(path: &Path, bytes: &[u8]) -> bool {
    use std::os::unix::fs::OpenOptionsExt as _;
    // Opened without waiting (a FIFO there would never answer), and read
    // only when it is a regular file of that size.
    let Ok(mut file) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) else { return false };
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) {
        return false;
    }
    let mut buf = [0; 64 << 10];
    let mut at = 0;
    loop {
        match file.read(&mut buf) {
            Ok(0) => return at == bytes.len(),
            Ok(n) if bytes.get(at..at + n) == Some(&buf[..n]) => at += n,
            Ok(_) => return false,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
}

/// After a companion at `path` failed to follow the shell at `exe`: its
/// rollback copy belonged to an older shell than the one `mandara.old` now
/// holds (the current copy is what pairs with it), so it goes. Checked and
/// dropped under the lock (`_lock`, held by the caller), and only while
/// `exe` is still `shell`: a retry that succeeded meanwhile paired the copy
/// with the shell's. When the copy can't be removed, it stays, and why is
/// returned.
fn drop_stale_backup(exe: &Path, shell: &str, path: &Path, shell_backup: &Path, _lock: &ShellLock) -> Result<(), String> {
    let dropped = if identity(exe).as_deref() == Some(shell) && backup_of(path, shell_backup) == Backup::Stale { drop_backup(path).map_err(|e| e.to_string()) } else { Ok(()) };
    if let Err(e) = &dropped {
        tracing::warn!("{} keeps its rollback copy: {e}", path.display());
    }
    dropped
}

/// Puts back each companion's rollback copy that goes with the shell's
/// (`mandara.old` of `exe`), before the shell itself is restored: a failure
/// stops here, with the shell's copy still in place, so running the
/// rollback again finishes it. Companions whose copy belongs elsewhere,
/// and installed ones with no copy that aren't the restored shell's release,
/// are left as they are; what to do about each is returned (translated):
/// the command that installs it beside `exe`, unless the release being
/// restored has no companions ([`predates_companions`], asked only then).
/// Call with the shell locked (`_lock`).
pub(crate) fn rollback(exe: &Path, _lock: &ShellLock) -> Result<Vec<String>, String> {
    let shell_backup = install::backup_path(exe);
    let companions = ALL.iter().copied().filter_map(|c| Some((c, mandara_version::companions::path_for(c, exe)?)));
    let predates = std::cell::OnceCell::new();
    let command = |c: &Companion| (!*predates.get_or_init(|| predates_companions(&shell_backup))).then(|| install_command(exe, c.id));
    restore_paired(&shell_backup, companions, &|c, path| same_release(c, path, &shell_backup), &command)
}

/// Whether the shell at `shell` is a release from before companions: it
/// answered `companion --help` the way its command-line parser refuses an
/// unknown subcommand, exit status 2 (bounded, its output unread). Any
/// other answer, or one that can't be started or doesn't answer in time,
/// isn't known to be, so the repair command is still given.
/// The status a release's command-line parser exits with on an unknown
/// subcommand.
const USAGE_ERROR: i32 = 2;

fn predates_companions(shell: &Path) -> bool {
    let mut command = Command::new(shell);
    command.args([COMPANION_SUBCOMMAND, "--help"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else { return false };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < VERSION_TIMEOUT => std::thread::sleep(PROBE_POLL),
            _ => break None,
        }
    };
    // Killed and reaped on every path (a no-op once it exited).
    let _ = child.kill();
    let _ = child.wait();
    status.is_some_and(|s| s.code() == Some(USAGE_ERROR))
}

/// [`rollback`] of `companions` (each with its path), for the shell whose
/// rollback copy is `shell_backup`; `same_release` says whether an
/// installed companion with no copy is that shell copy's release, and
/// `command` how to install one again once that copy is restored (`None`:
/// the release being restored can't use or manage companions).
fn restore_paired<'a>(shell_backup: &Path, companions: impl Iterator<Item = (&'a Companion, PathBuf)>, same_release: &dyn Fn(&Companion, &Path) -> bool, command: &dyn Fn(&Companion) -> Option<String>) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    for (companion, path) in companions {
        let title = tr(companion.title);
        // What stays isn't the restored release's: how to install it
        // again, or that this release can't.
        let unusable = || tf("The version being restored can't use or manage the {title}, so it stays as it is, unused, until Mandara is updated again", &[("title", &title)]);
        match backup_of(&path, shell_backup) {
            // Not installed, or already the restored shell's release.
            Backup::None if !path.is_file() || same_release(companion, &path) => {}
            Backup::None => notes.push(command(companion).map_or_else(unusable, |command| tf("No copy of the {title} from the version being restored was kept, so it stays as it is; run `{command}` afterwards", &[("title", &title), ("command", &command)]))),
            Backup::Ours => {
                install::restore(&path).map_err(|e| tf("The {title} couldn't be rolled back ({error}); Mandara itself wasn't changed, so run the rollback again", &[("title", &title), ("error", &e)]))?;
                let _ = std::fs::remove_file(pair_path(&path));
            }
            Backup::Stale => notes.push(command(companion).map_or_else(unusable, |command| tf("The {title}'s previous copy isn't from the version being restored, so it stays as it is; run `{command}` afterwards", &[("title", &title), ("command", &command)]))),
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

    /// An agent of another release (kept beside a new shell after its
    /// update failed) refuses that shell's requests, so it isn't usable, and
    /// its status says it must be updated first; only this release's is.
    /// The other companions of another release stay usable.
    #[test]
    fn only_the_shells_own_release_is_usable() {
        let version = super::super::running_version();
        let status = |state| Status { id: AGENT.id, title: AGENT.title, binary: AGENT.binary, path: PathBuf::new(), size: None, state, ownership: Ownership::SelfManaged, note: None };
        let current = status(State::Ready { version: version.into(), current: true });
        assert!(current.usable());
        let older = status(State::Ready { version: "0.0.1".into(), current: false });
        assert!(!older.usable(), "it would refuse every request");
        let said = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || older.describe());
        assert_eq!(said, format!("Installed · 0.0.1: update it to {version} before using it"));
        for state in [State::Missing, State::Incompatible { version: "9".into(), protocol: 0 }, State::Broken { reason: "x".into() }] {
            assert!(!status(state).usable());
        }
        // The others serve any shell speaking their protocol: one of
        // another release still works, and an update is offered.
        for other in [&WALLGEN, &BOOT_LOOK] {
            let older = Status { id: other.id, title: other.title, binary: other.binary, ..status(State::Ready { version: "0.0.1".into(), current: false }) };
            assert!(older.usable(), "{}", other.id);
            let said = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || older.describe());
            assert_eq!(said, format!("Installed · 0.0.1 (an update to {version} is available)"));
        }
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
        assert_eq!(ownership(Path::new("/usr/bin/mandara")), Ownership::Managed);
        assert_eq!(ownership(Path::new("/nix/store/abc-mandara/bin/mandara")), Ownership::Managed);
        assert_eq!(ownership(Path::new("/src/m/target/release/mandara")), Ownership::Dev);
        assert_eq!(ownership(Path::new("mandara")), Ownership::ReadOnly, "a shell whose place is unknown");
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

    /// [`super::commit`] of a companion that is the shell copy's release
    /// (these pretend programs can't be asked; [`same_release`] has its own
    /// test).
    fn commit(dest: &Path, bin: &[u8], shell_backup: &Path) -> std::io::Result<()> {
        assert_eq!(super::commit(dest, bin, shell_backup, &|| true)?, install::Replaced::Done);
        Ok(())
    }

    /// A companion that already holds the release's bytes but can't be
    /// run (its execute bits were taken away) is made runnable again by a
    /// reinstall, in place: no rollback copy is made of it.
    #[test]
    fn a_matching_companion_that_cant_run_gets_its_permission_back() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let dir = tempfile::tempdir().unwrap();
        let (exe, agent) = (dir.path().join("mandara"), dir.path().join(AGENT.binary));
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&shell_backup, b"\x7fELF previous").unwrap();
        std::fs::write(&agent, b"\x7fELF agent").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(access(&agent), Access::Repair, "yours, not runnable");
        let inode = std::fs::metadata(&agent).unwrap().ino();
        commit(&agent, b"\x7fELF agent", &shell_backup).unwrap();
        assert_eq!(std::fs::metadata(&agent).unwrap().permissions().mode() & 0o777, MODE_EXECUTABLE);
        assert_eq!(std::fs::metadata(&agent).unwrap().ino(), inode, "repaired in place");
        assert_eq!(access(&agent), Access::Run);
        assert!(!install::backup_path(&agent).exists(), "nothing was replaced, so nothing is kept");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent");
    }

    /// A matching companion you can't run and can't repair (another
    /// account's, even with its owner's execute bit) is replaced through
    /// staging by a copy of your own that you can run; a concurrent
    /// replacement counts as updated only when you can run it.
    #[test]
    fn a_matching_companion_you_cant_run_is_replaced_by_your_own() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let dir = tempfile::tempdir().unwrap();
        let (exe, agent) = (dir.path().join("mandara"), dir.path().join(AGENT.binary));
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent").unwrap();
        // Mode 0744 is runnable by its owner only; this one belongs to
        // "another account" (what the kernel would answer for you).
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o744)).unwrap();
        let inode = std::fs::metadata(&agent).unwrap().ino();
        let foreign = |p: &Path| if std::fs::metadata(p).is_ok_and(|m| m.ino() == inode) { Access::Neither } else { access(p) };
        // The size and SHA-256 an update would write.
        let sum = |bytes: &[u8]| {
            let f = dir.path().join("sum");
            std::fs::write(&f, bytes).unwrap();
            let sha = super::super::sha256_file(&f).unwrap();
            std::fs::remove_file(&f).unwrap();
            (bytes.len() as u64, sha)
        };
        let replaced_with = |path: &Path, bytes: &[u8], access: &dyn Fn(&Path) -> Access| {
            let (size, sha) = sum(bytes);
            replaced_with(path, size, &sha, access)
        };
        assert!(!replaced_with(&agent, b"\x7fELF agent", &foreign), "a replacement you can't run isn't an update");
        commit_with(&agent, b"\x7fELF agent", &shell_backup, &|| true, &foreign, &install::fsync_dir).unwrap();
        let meta = std::fs::metadata(&agent).unwrap();
        assert_ne!(meta.ino(), inode, "a new file, not the other account's");
        assert_eq!((meta.uid(), meta.permissions().mode() & 0o777), (rustix::process::geteuid().as_raw(), MODE_EXECUTABLE));
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent");
        assert!(staged_files(dir.path()).is_empty());
        assert!(replaced_with(&agent, b"\x7fELF agent", &access));
        assert!(!replaced_with(&agent, b"\x7fELF other", &access));
        // Yours without any execute bit: neither runnable nor an update.
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!replaced_with(&agent, b"\x7fELF agent", &access));
        assert_eq!(access(&dir.path().join("absent")), Access::Neither);
        assert_eq!(access(dir.path()), Access::Neither, "a folder is no companion");
    }

    /// An update's commit judges the companion in place by what you may
    /// do with it: one already holding the release that you can run stays,
    /// yours but not runnable is repaired in place, another account's is
    /// replaced by the staged copy of your own; one replaced meanwhile
    /// counts as updated only when you can run it.
    #[test]
    fn an_update_commits_by_what_you_can_run() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let dir = tempfile::tempdir().unwrap();
        let (exe, agent) = (dir.path().join("mandara"), dir.path().join(AGENT.binary));
        let shell_backup = install::backup_path(&exe);
        let bin: &[u8] = b"\x7fELF agent";
        std::fs::write(&agent, bin).unwrap();
        let sha = super::super::sha256_file(&agent).unwrap();
        let staged = || StagedFile { file: stage(&agent, bin).unwrap(), size: bin.len() as u64, sha256: sha.clone() };
        let ino = || std::fs::metadata(&agent).unwrap().ino();
        // Yours, not runnable: repaired in place, the staged copy unused.
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o644)).unwrap();
        let (inode, before) = (ino(), identity(&agent));
        assert_eq!(commit_one(&agent, before.as_deref(), staged(), &shell_backup, &|| true, &access, &install::fsync_dir), Ok(Some(install::Replaced::Done)));
        assert_eq!((ino(), access(&agent)), (inode, Access::Run));
        assert!(staged_files(dir.path()).is_empty());
        // Another account's: replaced by your own copy.
        let foreign = |p: &Path| if std::fs::metadata(p).is_ok_and(|m| m.ino() == inode) { Access::Neither } else { access(p) };
        let before = identity(&agent);
        assert_eq!(commit_one(&agent, before.as_deref(), staged(), &shell_backup, &|| true, &foreign, &install::fsync_dir), Ok(Some(install::Replaced::Done)));
        assert_ne!(ino(), inode, "a new file, not the other account's");
        assert_eq!((std::fs::read(&agent).unwrap(), access(&agent)), (bin.to_vec(), Access::Run));
        // Replaced meanwhile by exactly this release: an update only when
        // you can run it.
        let inode = ino();
        let foreign = |p: &Path| if std::fs::metadata(p).is_ok_and(|m| m.ino() == inode) { Access::Neither } else { access(p) };
        let error = commit_one(&agent, Some("another file"), staged(), &shell_backup, &|| true, &foreign, &install::fsync_dir).unwrap_err();
        assert!(error.contains("changed") && error.contains("meanwhile"), "{error}");
        assert_eq!(ino(), inode, "a conflict is left as it is");
        assert_eq!(commit_one(&agent, Some("another file"), staged(), &shell_backup, &|| true, &access, &install::fsync_dir), Ok(Some(install::Replaced::Done)));
        assert!(staged_files(dir.path()).is_empty());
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
        remove_at(&dest).unwrap();
        assert!(!dest.exists());
        remove_at(&dest).unwrap();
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

    /// An update stopped right before its switch leaves `mandara.old` as
    /// the installed shell for a moment; a companion installed meanwhile
    /// settles that update first (under the same lock), so the agent's
    /// rollback copy, paired with the earlier shell copy a rollback can
    /// still reach, is kept and still paired.
    #[test]
    fn a_companion_install_settles_a_stopped_update_first() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        commit(&agent, b"\x7fELF agent A", &shell_backup).unwrap();
        install::replace(&exe, b"\x7fELF shell B").unwrap();
        commit(&agent, b"\x7fELF agent B", &shell_backup).unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        install::replace_stopped_before_the_switch(&exe, b"\x7fELF shell C");
        // `mandara companion install agent` of B (other bytes: the
        // replacement path, not the identical-file one).
        commit_settled(&AGENT, &exe, &agent, b"\x7fELF agent B again", &|| Ok(()), &|| true).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF shell B");
        assert_eq!(std::fs::read(&shell_backup).unwrap(), b"\x7fELF shell 1");
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent A");
        // The rollback reaches the earlier shell and its agent together.
        assert_eq!(rollback(&exe, &lock_for(&exe).unwrap()).unwrap(), Vec::<String>::new());
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent A");
    }

    /// The updater puts staged companions in place under the very lock its
    /// shell replacement holds ([`super::replace_locked`]), and that
    /// replacement settles an update stopped halfway first: `mandara.old`
    /// then is the shell it replaced, never the slot a stopped update
    /// reassigned, so the agent it replaces is kept with that shell.
    #[test]
    fn the_updaters_companion_step_settles_a_stopped_update_first() {
        // What each release answers: the last byte is its version.
        let same = |a: &Path, s: &Path| std::fs::read(a).unwrap().last() == std::fs::read(s).unwrap().last();
        let staged = |path: &Path, bin: &[u8]| {
            let file = stage(path, bin).unwrap();
            let sha256 = super::super::sha256_file(file.path()).unwrap();
            StagedFile { file, size: bin.len() as u64, sha256 }
        };
        // Shell 1 → 2 with agent 1 kept; an update to 3 stopped halfway.
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        install::replace_stopped_before_the_switch(&exe, b"\x7fELF shell 3");
        // The next update to 3, as the updater runs it.
        let before = identity(&agent);
        let lock = lock_for(&exe).unwrap();
        install::replace(&exe, b"\x7fELF shell 3").unwrap();
        assert_eq!(commit_one(&agent, before.as_deref(), staged(&agent, b"\x7fELF agent 3"), &shell_backup, &|| same(&agent, &shell_backup), &access, &install::fsync_dir).unwrap(), Some(install::Replaced::Done));
        drop(lock);
        assert_eq!(std::fs::read(&shell_backup).unwrap(), b"\x7fELF shell 2");
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 2");
        // The rollback reaches shell 2 and its agent together.
        assert_eq!(install::rollback(&exe).unwrap(), Vec::<String>::new());
        assert_eq!((std::fs::read(&exe).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF shell 2".to_vec(), b"\x7fELF agent 2".to_vec()));
    }

    /// The updater's companion step tells a slot that is no companion any
    /// more (a folder took its place while it downloaded) from one that
    /// was removed: that is a conflict, left as it is, not a silent skip;
    /// and it never waits on a FIFO there.
    #[test]
    fn a_companion_slot_that_isnt_a_file_is_reported() {
        let staged = |path: &Path, bin: &[u8]| {
            let file = stage(path, bin).unwrap();
            let sha256 = super::super::sha256_file(file.path()).unwrap();
            StagedFile { file, size: bin.len() as u64, sha256 }
        };
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        let before = identity(&agent);
        std::fs::remove_file(&agent).unwrap();
        let lock = lock_for(&exe).unwrap();
        let commit = |bin: &[u8]| commit_one(&agent, before.as_deref(), staged(&agent, bin), &shell_backup, &|| true, &access, &install::fsync_dir);
        assert_eq!(commit(b"\x7fELF agent 2").unwrap(), None, "removed: stays removed");
        std::fs::create_dir(&agent).unwrap();
        let error = commit(b"\x7fELF agent 2").unwrap_err();
        assert!(error.contains("changed") && error.contains(&agent.display().to_string()), "{error}");
        assert!(agent.is_dir(), "left as it is");
        // A link that leads nowhere is something there, not a removal.
        std::fs::remove_dir(&agent).unwrap();
        std::os::unix::fs::symlink(agent.with_file_name("gone"), &agent).unwrap();
        let error = commit(b"\x7fELF agent 2").unwrap_err();
        assert!(error.contains("changed"), "{error}");
        assert!(agent.symlink_metadata().unwrap().is_symlink(), "left as it is");
        drop(lock);
        std::fs::remove_file(&agent).unwrap();
        let c = std::ffi::CString::new(agent.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let path = agent.clone();
        std::thread::spawn(move || {
            let _ = tx.send((holds(&path, b"\x7fELF agent 2"), super::super::sha256_file(&path).is_err()));
        });
        let answered = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| {
            drop(std::fs::OpenOptions::new().write(true).open(&agent));
            panic!("reading the companion waited on the FIFO");
        });
        assert_eq!(answered, (false, true));
    }

    /// A companion renamed into place whose folder can't be synced after
    /// is reported as in place but not surely on disk, never as the
    /// previous one kept; one that fails before the rename stays an error.
    /// One already in place is synced again (a repair finishes it).
    #[test]
    fn a_companion_not_surely_on_disk_is_reported_as_installed() {
        let (_dir, exe, agent) = shell_with_agent();
        let dir = agent.parent().unwrap().to_path_buf();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        let calls = std::cell::Cell::new(0);
        let after_rename = |_: &Path| {
            calls.set(calls.get() + 1);
            if calls.get() > 1 { Err(std::io::Error::other("sync failed")) } else { Ok(()) }
        };
        let done = commit_with(&agent, b"\x7fELF agent 2", &shell_backup, &|| true, &access, &after_rename).unwrap();
        assert!(matches!(&done, install::Replaced::NotSynced(m) if m.contains("in place") && m.contains("sync failed")), "{done:?}");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 2");
        assert!(staged_files(&dir).is_empty());
        let failing = |_: &Path| Err(std::io::Error::other("sync failed"));
        assert!(commit_with(&agent, b"\x7fELF agent 3", &shell_backup, &|| true, &access, &failing).is_err(), "before the rename: the previous one stays");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 2");
        assert!(matches!(commit_with(&agent, b"\x7fELF agent 2", &shell_backup, &|| true, &access, &failing).unwrap(), install::Replaced::NotSynced(_)), "already in place: synced again");
        assert_eq!(commit_with(&agent, b"\x7fELF agent 2", &shell_backup, &|| true, &access, &install::fsync_dir).unwrap(), install::Replaced::Done);
        // The update's own step says the same.
        let staged = |path: &Path, bin: &[u8]| {
            let file = stage(path, bin).unwrap();
            let sha256 = super::super::sha256_file(file.path()).unwrap();
            StagedFile { file, size: bin.len() as u64, sha256 }
        };
        let before = identity(&agent);
        let lock = lock_for(&exe).unwrap();
        let once = std::cell::Cell::new(0);
        let after_rename = |_: &Path| {
            once.set(once.get() + 1);
            if once.get() > 1 { Err(std::io::Error::other("sync failed")) } else { Ok(()) }
        };
        let done = commit_one(&agent, before.as_deref(), staged(&agent, b"\x7fELF agent 3"), &shell_backup, &|| true, &access, &after_rename).unwrap();
        assert!(matches!(done, Some(install::Replaced::NotSynced(_))), "{done:?}");
        let before = identity(&agent);
        let done = commit_one(&agent, before.as_deref(), staged(&agent, b"\x7fELF agent 3"), &shell_backup, &|| true, &access, &failing).unwrap();
        assert!(matches!(done, Some(install::Replaced::NotSynced(_))), "already in place: synced again");
        // Put there by another install meanwhile (exactly this file): its
        // folder is synced again before it counts.
        let before = identity(&agent);
        let other = agent.with_file_name("other");
        std::fs::write(&other, b"\x7fELF agent 4").unwrap();
        std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(MODE_EXECUTABLE)).unwrap();
        std::fs::rename(&other, &agent).unwrap();
        let done = commit_one(&agent, before.as_deref(), staged(&agent, b"\x7fELF agent 4"), &shell_backup, &|| true, &access, &failing).unwrap();
        assert!(matches!(done, Some(install::Replaced::NotSynced(_))), "a matching replacement: synced again");
        drop(lock);
        // One that lost its permission to run: repaired on the very file
        // (no copy kept), and its folder synced again too.
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o644)).unwrap();
        let inode = std::fs::metadata(&agent).unwrap().ino();
        let had_backup = install::backup_path(&agent).exists();
        assert!(matches!(commit_with(&agent, b"\x7fELF agent 4", &shell_backup, &|| true, &access, &failing).unwrap(), install::Replaced::NotSynced(_)));
        let meta = std::fs::metadata(&agent).unwrap();
        assert_eq!((meta.ino(), meta.permissions().mode() & 0o777), (inode, MODE_EXECUTABLE));
        assert_eq!(install::backup_path(&agent).exists(), had_backup, "no rollback copy made");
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
        assert_eq!(rollback(&exe, &lock_for(&exe).unwrap()).unwrap(), Vec::<String>::new());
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

    /// Reinstalling the very file that is installed (a repair) changes
    /// nothing: it never becomes the rollback copy paired with an older shell.
    #[test]
    fn reinstalling_the_same_file_keeps_no_rollback_copy() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent B").unwrap();
        // The shell went from A to B while the agent wasn't there to follow.
        install::replace(&exe, b"\x7fELF shell B").unwrap();
        let before = identity(&agent);
        commit(&agent, b"\x7fELF agent B", &shell_backup).unwrap();
        assert_eq!(identity(&agent), before, "the file wasn't rewritten");
        assert_eq!(backup_of(&agent, &shell_backup), Backup::None);
        assert!(holds(&agent, b"\x7fELF agent B") && !holds(&agent, b"\x7fELF agent C") && !holds(&agent, b"\x7fELF agent"));
        assert!(!holds(&agent.with_file_name("absent"), b""));
        // Rolling back now restores the shell only.
        install::rollback(&exe).unwrap();
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent B");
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
        // The command installs it beside the very shell restored.
        assert!(matches!(notes.as_slice(), [n] if n.contains(&format!("run `{}` afterwards", install_command(&exe, AGENT.id)))), "{notes:?}");
        // A record whose shell copy was replaced (same path, new file) is stale too.
        std::fs::write(&shell_backup, b"\x7fELF shell 2 rebuilt").unwrap();
        pair(&agent, &shell_backup).unwrap();
        std::fs::write(&shell_backup, b"\x7fELF shell 2 rebuilt, longer").unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Stale);
    }

    /// A rollback to a release from before companions names no command it
    /// doesn't have: what stays beside it is said to be unused until the
    /// next update.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_rollback_to_a_release_without_companions_offers_no_command() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 2").unwrap();
        // The release being restored refuses `companion` as unknown: a
        // program started through the fixture, so the fixture keeps its
        // own name.
        let refuses = fixture::link(exe.parent().unwrap(), Mode::UsageError);
        std::fs::write(&shell_backup, format!("#!{}\n", refuses.display())).unwrap();
        std::fs::set_permissions(&shell_backup, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let notes = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || install::rollback(&exe).unwrap());
        assert!(matches!(notes.as_slice(), [n] if n.contains("can't use or manage the AI Shell Agent") && !n.contains("companion install")), "{notes:?}");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 2", "left as it is");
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
        assert_eq!(rollback(&exe, &lock_for(&exe).unwrap()).unwrap(), Vec::<String>::new());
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
        assert!(drop_stale_backup(&exe, "another shell", &agent, &shell_backup, &lock_for(&exe).unwrap()).is_ok());
        assert!(install::backup_path(&agent).is_file());
        // A retry paired a copy with the shell's: it stays.
        commit(&agent, b"\x7fELF agent 3", &shell_backup).unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        drop_stale_backup(&exe, &shell, &agent, &shell_backup, &lock_for(&exe).unwrap()).unwrap();
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 2");
        // Stale, with the shell unchanged: dropped, record and all.
        std::fs::remove_file(pair_path(&agent)).unwrap();
        drop_stale_backup(&exe, &shell, &agent, &shell_backup, &lock_for(&exe).unwrap()).unwrap();
        assert!(!install::backup_path(&agent).exists() && !pair_path(&agent).exists());
    }

    /// A companion and a shell are the same release when the companion's
    /// handshake and the shell's `--version` name one version, whatever
    /// protocol the companion speaks; one that doesn't answer isn't.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_same_release_is_asked_of_both_programs() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fixture::link(dir.path(), Mode::Version);
        let says = |version: &str| std::fs::write(dir.path().join("version"), version).unwrap();
        says("0.0.1");
        assert!(same_release(&AGENT, &fixture::link(dir.path(), Mode::Older), &shell));
        says("0.0.2");
        assert!(!same_release(&AGENT, &fixture::link(dir.path(), Mode::Older), &shell));
        says("9.9.9");
        assert!(same_release(&AGENT, &fixture::link(dir.path(), Mode::Incompatible), &shell), "an older protocol's own release");
        for mode in [Mode::Garbage, Mode::Failing, Mode::Stranger] {
            assert!(!same_release(&AGENT, &fixture::link(dir.path(), mode), &shell), "{mode:?}");
        }
        assert!(!same_release(&AGENT, &dir.path().join("absent"), &shell));
        assert!(!same_release(&AGENT, &fixture::link(dir.path(), Mode::Incompatible), &dir.path().join("no shell")));
    }

    /// An update that moved the shell on while its companion stayed behind
    /// (its download failed) leaves a companion that isn't the release of
    /// the shell copy a later update keeps: it is never paired with that
    /// copy, and rolling back says no matching copy was kept instead of
    /// restoring a mismatched pair. A companion that is that release is
    /// kept and restored.
    #[test]
    fn a_companion_left_behind_is_never_kept_with_a_later_shell() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent A").unwrap();
        // A → B: the shell updates, the agent stays on A.
        install::replace(&exe, b"\x7fELF shell B").unwrap();
        // B → C: the agent being replaced is A's, not B's.
        install::replace(&exe, b"\x7fELF shell C").unwrap();
        let asked = std::cell::Cell::new(0);
        super::commit(&agent, b"\x7fELF agent C", &shell_backup, &|| {
            asked.set(asked.get() + 1);
            false
        })
        .unwrap();
        assert_eq!(asked.get(), 1);
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent C");
        assert_eq!(backup_of(&agent, &shell_backup), Backup::None, "agent A isn't kept as shell B's copy");
        let command = |_: &Companion| Some(install_command(&exe, AGENT.id));
        let rolled = |same: bool| mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || restore_paired(&shell_backup, [(&AGENT, agent.clone())].into_iter(), &|_, _| same, &command).unwrap());
        let notes = rolled(false);
        assert!(matches!(notes.as_slice(), [n] if n.contains("No copy of the AI Shell Agent") && n.contains(&install_command(&exe, AGENT.id))), "{notes:?}");
        // Restoring a release from before companions: it can't install it.
        let notes = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || restore_paired(&shell_backup, [(&AGENT, agent.clone())].into_iter(), &|_, _| false, &|_| None).unwrap());
        assert!(matches!(notes.as_slice(), [n] if n.contains("can't use or manage the AI Shell Agent") && !n.contains("companion install")), "{notes:?}");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent C", "left as it is");
        // Already the restored shell's release: nothing to say.
        assert_eq!(rolled(true), Vec::<String>::new());
        // C → D with the agent on C, the shell copy's own release: kept,
        // paired and restored (without asking anything more).
        install::replace(&exe, b"\x7fELF shell D").unwrap();
        super::commit(&agent, b"\x7fELF agent D", &shell_backup, &|| true).unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        let notes = restore_paired(&shell_backup, [(&AGENT, agent.clone())].into_iter(), &|_, _| panic!("a paired copy isn't asked about"), &|_| panic!("nothing to say")).unwrap();
        assert_eq!(notes, Vec::<String>::new());
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent C");
        // Not installed: nothing to say.
        std::fs::remove_file(&agent).unwrap();
        assert_eq!(rolled(false), Vec::<String>::new());
    }

    /// A release that refuses `companion` as an unknown subcommand predates
    /// companions; one that knows it, fails otherwise, can't be started or
    /// doesn't answer isn't taken for one.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_shell_that_refuses_the_companion_command_predates_companions() {
        let dir = tempfile::tempdir().unwrap();
        assert!(predates_companions(&fixture::link(dir.path(), Mode::UsageError)));
        assert!(!predates_companions(&fixture::link(dir.path(), Mode::Failing)), "any other failure isn't");
        assert!(!predates_companions(&fixture::link(dir.path(), Mode::Version)));
        // Not a program at all.
        let garbage = dir.path().join("garbage");
        std::fs::write(&garbage, b"\x7fELF not a program").unwrap();
        std::fs::set_permissions(&garbage, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert!(!predates_companions(&garbage));
        assert!(!predates_companions(&dir.path().join("missing")));
        let started = Instant::now();
        assert!(!predates_companions(&fixture::link(dir.path(), Mode::Silent)));
        assert!(started.elapsed() < VERSION_TIMEOUT * 2, "bounded");
    }

    /// A removal is decided under the shell's lock, for the shell version
    /// that asked for it: one queued in an older Studio that runs after an
    /// update removes nothing, rollback copy included.
    #[test]
    fn a_removal_for_another_shell_version_removes_nothing() {
        let (_dir, exe, agent) = shell_with_agent();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        install::replace(&exe, b"\x7fELF shell 2").unwrap();
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        let locked = || matches!(mandara_version::companions::lock_shell(&exe, Duration::ZERO), Err(LockError::Busy(_)));
        let error = remove_with(&exe, &agent, &|| {
            assert!(locked(), "decided with the shell locked");
            Err("a newer Mandara".into())
        })
        .unwrap_err();
        assert_eq!(error, "a newer Mandara");
        assert!(agent.is_file() && install::backup_path(&agent).is_file() && pair_path(&agent).is_file());
        remove_with(&exe, &agent, &|| Ok(())).unwrap();
        assert!(!agent.exists() && !install::backup_path(&agent).exists() && !pair_path(&agent).exists());
    }

    /// Only the features in use want their companions: the agent when it
    /// is on or set up, the wallpaper generator when its plugin is on (not
    /// for a schedule left on with the plugin off: it never runs then),
    /// Boot look when its plugin is on.
    #[test]
    fn only_features_in_use_want_their_companions() {
        let config = |toml: &str| -> mandara_config::ShellConfig { toml::from_str(toml).unwrap() };
        let wanted = |toml: &str| wanted_by(&config(toml)).iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(wanted(""), Vec::<&str>::new(), "a default config uses none of them");
        assert_eq!(wanted("[launcher.agent]\nenabled = true"), ["agent"]);
        assert_eq!(wanted("[launcher.agent]\nengine = 'qwen'"), ["agent"], "set up, even while it is off");
        assert_eq!(wanted("[plugins]\nenabled = ['wallpaper-generator']"), ["wallgen"]);
        assert_eq!(wanted("[plugins.settings.wallpaper-generator.schedule]\nenabled = true"), Vec::<&str>::new(), "a schedule left on with the plugin off never runs");
        assert_eq!(wanted("[plugins]\nenabled = ['wallpaper-generator']\n[plugins.settings.wallpaper-generator.schedule]\nenabled = true"), ["wallgen"]);
        assert_eq!(wanted("[plugins]\nenabled = ['boot-look', 'wallpaper-generator']\ndisabled = ['wallpaper-generator']"), ["boot-look"]);
        assert_eq!(wanted("[plugins]\nenabled = ['boot-look']\nremoved = ['boot-look']"), Vec::<&str>::new());
        assert_eq!(wanted("[launcher.agent]\nenabled = true\n[plugins]\nenabled = ['boot-look', 'wallpaper-generator']"), ["agent", "wallgen", "boot-look"]);
        let set = Wanted::NONE.with(&BOOT_LOOK);
        assert!(set.contains(&BOOT_LOOK) && !set.contains(&AGENT) && !set.is_empty() && Wanted::NONE.is_empty());
        assert_eq!(set.with(&AGENT).without(&BOOT_LOOK), Wanted::NONE.with(&AGENT));
        assert_eq!(set.without(&AGENT), set);
    }

    /// Every message sends you to the page each companion is installed
    /// from.
    #[test]
    fn each_companion_names_its_own_studio_page() {
        assert_eq!(studio_page(&AGENT), "AI Shell Agent");
        assert_eq!(studio_page(&WALLGEN), "Wallpaper → Generator");
        assert_eq!(studio_page(&BOOT_LOOK), "Themes → Boot");
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            for c in ALL {
                let (_, body) = failed_message(c, "offline");
                let command = install_command(&mandara_config::paths::self_exe(), c.id);
                assert!(body.contains(&format!("Studio → {}", studio_page(c))) && body.contains(&format!("`{command}`")) && body.contains("offline"), "{body}");
                assert_eq!(install_action_target(&install_action(c).0), Some(*c));
            }
        });
        assert_eq!(install_action_target("mandara.companion-install:nope"), None);
        assert_eq!(install_action_target("boot-look"), None);
    }

    /// The first start of each version restores what features in use
    /// need, and only that: installed quietly when Mandara manages itself
    /// (also when the one there isn't this version's), a notification
    /// offering Install again when that fails, and for a package, a
    /// development build or a folder that isn't writable, a word only. A
    /// notice counts as done only once it was shown.
    #[test]
    fn missing_companions_are_restored_once_per_version_for_features_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bin/mandara");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"\x7fELF shell").unwrap();
        let (wallgen, boot) = (exe.with_file_name(WALLGEN.binary), exe.with_file_name(BOOT_LOOK.binary));
        std::fs::write(&wallgen, b"\x7fELF wallgen").unwrap();
        let wanted = Wanted::NONE.with(&AGENT).with(&WALLGEN);
        let asked = std::cell::RefCell::new(Vec::new());
        let install = |c: &'static Companion| {
            asked.borrow_mut().push(c.id);
            if c.id == "agent" { Err("offline".to_string()) } else { Ok(()) }
        };
        let current = |_: &Companion, _: &Path| true;
        let stale = |c: &Companion, _: &Path| c.id != "wallgen";
        let record = |n: u8| dir.path().join(format!("record-{n}.json"));
        let restore = |n: u8, version: &str, ownership: Ownership, current: &dyn Fn(&Companion, &Path) -> bool| restore_missing_with(&record(n), version, &exe, ownership, wanted, current, &install);
        // Self-managed: the missing agent is installed (here it fails, so
        // Install is offered), the current wallgen is left alone, Boot look
        // isn't in use.
        let notices = restore(1, "0.54.0", Ownership::SelfManaged, &current);
        assert_eq!(notices, [Notice::Failed(&AGENT, "offline".into())]);
        assert_eq!(asked.take(), ["agent"]);
        assert!(notices[0].action().is_some() && notices[0].message().is_some());
        // Its notice couldn't be shown (no notification service): the next
        // start tries again, and only for it.
        assert_eq!(restore(1, "0.54.0", Ownership::SelfManaged, &current), [Notice::Failed(&AGENT, "offline".into())]);
        assert_eq!(asked.take(), ["agent"]);
        // Shown: once per version …
        notice_shown_in(&record(1), "0.54.0", &AGENT);
        assert_eq!(restore(1, "0.54.0", Ownership::SelfManaged, &current), []);
        assert!(asked.borrow().is_empty());
        // … and again for the next one: a wallgen of another version is
        // installed again too, and that needs no notice to count as done.
        assert_eq!(restore(1, "0.54.1", Ownership::SelfManaged, &stale), [Notice::Failed(&AGENT, "offline".into()), Notice::Installed(&WALLGEN)]);
        assert_eq!(asked.take(), ["agent", "wallgen"]);
        assert_eq!(Notice::Installed(&WALLGEN).message(), None, "installed quietly");
        assert_eq!(restore(1, "0.54.1", Ownership::SelfManaged, &stale), [Notice::Failed(&AGENT, "offline".into())]);
        assert_eq!(asked.take(), ["agent"]);
        // A package: told to bring it with the package, nothing installed,
        // and an installed one is the package's business.
        let notices = restore(2, "0.54.0", Ownership::Managed, &stale);
        assert_eq!(notices, [Notice::Package(&AGENT)]);
        assert!(notices[0].action().is_none());
        let (summary, body) = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || notices[0].message().unwrap());
        assert!(summary.contains("AI Shell Agent") && body.contains("mandara-agent") && body.contains("package"), "{summary} / {body}");
        notice_shown_in(&record(2), "0.54.0", &AGENT);
        assert_eq!(restore(2, "0.54.0", Ownership::Managed, &stale), []);
        // A development build builds its own; a copy that isn't writable
        // says how to switch to one of yours, companion included.
        assert_eq!(restore(3, "0.54.0", Ownership::Dev, &stale), []);
        let notices = restore(4, "0.54.0", Ownership::ReadOnly, &stale);
        assert!(matches!(notices.as_slice(), [Notice::Refused(c, why)] if c.id == "agent" && why.contains("mandara install --companion agent") && why.contains("sudo ln -sf ~/.local/bin/mandara")), "{notices:?}");
        assert!(asked.borrow().is_empty(), "only a self-managed install downloads");
        assert!(!boot.exists());
    }

    /// An Install action installs only what a feature in use needs and
    /// isn't there as the running shell's release: whatever posted it.
    #[test]
    fn an_install_action_installs_only_a_wanted_companion_that_isnt_current() {
        let (_dir, exe, agent) = shell_with_agent();
        let asked = std::cell::RefCell::new(Vec::new());
        let install = |c: &'static Companion| {
            asked.borrow_mut().push(c.id);
            Ok(exe.with_file_name(c.binary))
        };
        let current = |_: &Companion, _: &Path| true;
        let stale = |_: &Companion, _: &Path| false;
        let wanted = Wanted::NONE.with(&AGENT);
        assert_eq!(install_asked_with(&exe, &AGENT, Wanted::NONE, &stale, &install), Ok(Asked::NotWanted));
        assert_eq!(install_asked_with(&exe, &BOOT_LOOK, wanted, &stale, &install), Ok(Asked::NotWanted));
        assert!(asked.borrow().is_empty(), "nothing is downloaded for a feature not in use");
        // Missing: installed.
        assert_eq!(install_asked_with(&exe, &AGENT, wanted, &current, &install), Ok(Asked::Installed(agent.clone())));
        assert_eq!(asked.take(), ["agent"]);
        // There and current: left alone; there but another release's: installed.
        std::fs::write(&agent, b"\x7fELF agent").unwrap();
        assert_eq!(install_asked_with(&exe, &AGENT, wanted, &current, &install), Ok(Asked::Current(agent.clone())));
        assert!(asked.borrow().is_empty());
        assert_eq!(install_asked_with(&exe, &AGENT, wanted, &stale, &install), Ok(Asked::Installed(agent)));
        assert_eq!(asked.take(), ["agent"]);
    }

    /// Only the names [`stage`] gives a companion's files are staging names.
    #[test]
    fn staging_names_are_only_the_ones_stage_gives() {
        for name in [".mandara-agent.a1B2c3.new", ".mandara-wallgen.XyZ987.new", ".mandara-boot-look.q.new"] {
            assert!(ALL.iter().any(|c| staging_name_of(name, c.binary)), "{name}");
        }
        for name in [".mandara-agent.new", ".mandara-agent..new", ".mandara-agent.a-b.new", "mandara-agent.abc123.new", ".mandara.abc123.new", ".mandara-agent.abc123.replaced", ".mandara-agent.old.pair", ".mandara-agentx.abc123.new", ".mandara-agent.switch"] {
            assert!(!ALL.iter().any(|c| staging_name_of(name, c.binary)), "{name}");
        }
    }

    /// Staging files an install killed before it finished left behind (whole
    /// executables) are swept, and nothing else: not a fresh one, not one an
    /// update still holds, not another program's, not a link, and nothing
    /// while an installer's switch stopped halfway is recorded.
    #[test]
    fn staging_files_left_behind_are_swept_and_nothing_else() {
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, exe, agent) = shell_with_agent();
        let folder = agent.parent().unwrap().to_path_buf();
        let long_ago = std::time::SystemTime::now() - STALE_STAGING_AGE - Duration::from_secs(60);
        let staging = |name: &str, old: bool| {
            let path = folder.join(name);
            let file = std::fs::File::create(&path).unwrap();
            file.set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE)).unwrap();
            if old {
                file.set_modified(long_ago).unwrap();
            }
            path
        };
        let left = [staging(&format!(".{}.k1lled.new", AGENT.binary), true), staging(&format!(".{}.P0wer0.new", WALLGEN.binary), true)];
        let fresh = staging(&format!(".{}.fresh1.new", BOOT_LOOK.binary), false);
        let held = staging(&format!(".{}.h0ld3n.new", AGENT.binary), true);
        let holder = std::fs::File::open(&held).unwrap();
        holder.lock().unwrap();
        let others = [staging(".mandara.sh3ll1.new", true), staging(&format!(".{}.old.pair", AGENT.binary), true), staging(&format!(".{}.k3pt00.replaced", AGENT.binary), true)];
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, b"not ours").unwrap();
        let link = folder.join(format!(".{}.l1nk00.new", AGENT.binary));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        // An installer's switch stopped halfway: its files stay.
        let journal = folder.join(".mandara.switch");
        std::fs::write(&journal, b"mandara-switch 2\n").unwrap();
        assert!(sweep_staging(&exe, STALE_STAGING_AGE, &lock_for(&exe).unwrap()).is_empty());
        std::fs::remove_file(&journal).unwrap();
        let mut swept = sweep_staging(&exe, STALE_STAGING_AGE, &lock_for(&exe).unwrap());
        swept.sort();
        let mut expected = left.to_vec();
        expected.sort();
        assert_eq!(swept, expected);
        assert!(left.iter().all(|p| !p.exists()));
        assert!(fresh.exists() && held.exists() && others.iter().all(|p| p.exists()) && link.symlink_metadata().is_ok() && target.exists());
        // Released (its update ended without removing it): swept too.
        // Unlocked by hand: a child another test spawns can hold a copy of
        // the file, and so of the lock, for a moment after this one closes.
        holder.unlock().unwrap();
        assert_eq!(sweep_staging(&exe, STALE_STAGING_AGE, &lock_for(&exe).unwrap()), [held]);
        // A start of a self-managed install sweeps (here nothing is wanted).
        let late = staging(&format!(".{}.l4te00.new", AGENT.binary), true);
        let record = dir.path().join("record.json");
        // The start never waits for the folder, and a child another test
        // spawns can hold a copy of a lock taken above for a moment before
        // it starts its program: a start then sweeps nothing, as when an
        // install runs, and a later one does. (Nothing wanted: a start
        // records nothing, so it can run again.)
        let swept = (0..100).any(|_| {
            assert_eq!(restore_missing_with(&record, "0.54.0", &exe, Ownership::SelfManaged, Wanted::NONE, &|_, _| true, &|_| Ok(())), []);
            !late.exists() || {
                std::thread::sleep(Duration::from_millis(10));
                false
            }
        });
        assert!(swept, "a start sweeps");
        // An update holds the files it stages: they are never swept.
        let staged = stage(&agent, b"\x7fELF agent").unwrap();
        staged.as_file().set_modified(long_ago).unwrap();
        assert!(sweep_staging(&exe, STALE_STAGING_AGE, &lock_for(&exe).unwrap()).is_empty());
        assert!(staged.path().exists());
    }

    /// Making a new rollback copy never loses the one there before it
    /// exists: when it can't be made, the older copy stays (only its record
    /// goes, so it is never restored with the wrong shell).
    #[test]
    fn an_older_rollback_copy_stays_until_its_replacement_exists() {
        let (_dir, exe, agent) = shell_with_agent();
        let folder = agent.parent().unwrap().to_path_buf();
        let shell_backup = install::backup_path(&exe);
        std::fs::write(&shell_backup, b"\x7fELF shell 0").unwrap();
        std::fs::write(&agent, b"\x7fELF agent 1").unwrap();
        std::fs::write(install::backup_path(&agent), b"\x7fELF agent 0").unwrap();
        std::fs::write(pair_path(&agent), b"elsewhere\n").unwrap();
        let full = |_: &Path, _: &Path| Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left"));
        assert_eq!(keep_backup_with(&agent, &full).unwrap_err().kind(), std::io::ErrorKind::StorageFull);
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 0", "the older copy stays");
        assert!(!pair_path(&agent).exists());
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Stale);
        assert!(staged_files(&folder).is_empty());
        // Once it can be made, the new copy replaces it, paired.
        commit(&agent, b"\x7fELF agent 2", &shell_backup).unwrap();
        assert_eq!(std::fs::read(install::backup_path(&agent)).unwrap(), b"\x7fELF agent 1");
        assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 2");
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        assert!(staged_files(&folder).is_empty());
    }

    /// Writers of one companion folder (updates, installs, removals,
    /// rollbacks) take turns.
    #[test]
    fn a_companion_install_waits_for_the_folder_lock() {
        let (_dir, exe, _agent) = shell_with_agent();
        let held = lock_for(&exe).unwrap();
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
