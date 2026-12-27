//! Keeps Mandara Login's installed copy current after updates.
//!
//! greetd runs root-owned copies (the binary at
//! [`crate::install::INSTALLED_EXE`], its config, the console drop-in), so
//! an update of your own `mandara` doesn't reach the login screen by
//! itself. Replacing them needs your password, so it only happens for a
//! version whose login screen changed ([`crate::revision`]). Every way of updating calls [`refresh`] once the new binary is
//! in place (`mandara update apply`, Studio's Update now), and so do
//! Studio's "Update login screen" and the shell's one-time notification
//! when that didn't happen. It elevates through polkit, at most once per
//! version ([`stamp`]): straight into this build when root already owns a
//! copy of it (a package, a system image, a current admin helper), else
//! through [`mandara_config::admin::setup_and_run`], which first installs
//! the admin helper. A refusal releases the version so the next try asks
//! again.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use mandara_install::LoginProbe as _;
use mandara_install::installer::LOGIN_REFRESH_SKIPPED;

/// How a refresh went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Mandara Login isn't the login screen, or it is already current.
    NotNeeded,
    /// The login screen now runs this version.
    Refreshed,
    /// Another process already refreshes this version.
    AlreadyClaimed,
    /// Root found another login screen chosen meanwhile and changed nothing.
    Skipped,
    /// It couldn't: no admin helper, the password prompt was refused or
    /// dismissed, or the elevated step failed. The text says why.
    Failed(String),
}

impl Outcome {
    /// Whether the login screen is (or is being made) current.
    pub fn ok(&self) -> bool {
        !matches!(self, Outcome::Failed(_))
    }
}

/// Whether Mandara Login is the login screen and runs something older than
/// `exe`: another login screen ([`crate::revision`]; a new build with the
/// same one is current), an older greetd command (one that flashes the
/// console), or no console drop-in. Reads `/etc` and asks both binaries:
/// call it off the UI thread.
pub fn outdated(exe: &Path) -> bool {
    let probe = crate::install_probe::InstallerProbe;
    probe.active() && probe.outdated(exe)
}

/// The binary an update refreshes the login screen from: this install,
/// unless it is a development build (`target/…/mandara`), which never
/// becomes the login screen by itself.
pub fn installed_exe() -> Option<PathBuf> {
    use mandara_services::self_update::install::{self, Install};
    match install::detect() {
        Install::Dev(_) => None,
        other => Some(other.path().to_path_buf()),
    }
}

/// argv run as root: the same `greeter use` call as Studio's switch. The
/// admin helper copies the running binary, so the subcommand comes first.
/// `--refresh-only`: root checks at the last moment that Mandara Login
/// still is the login screen, never switches display managers and keeps the
/// login compositor's own config files.
fn refresh_argv() -> Vec<OsString> {
    ["greeter", "use", "mandara", "--apply", "--refresh-only"].map(OsString::from).to_vec()
}

/// The polkit call running `args` as root in this build: `root_copy` (a
/// root-owned copy of it: the package's own binary on a read-only `/usr`,
/// or a current admin helper) runs directly; without one, one approval
/// installs the admin helper first.
fn elevation(root_copy: Option<PathBuf>, args: Vec<OsString>) -> std::io::Result<(OsString, Vec<OsString>)> {
    match root_copy {
        Some(exe) => Ok(mandara_config::admin::pkexec(&exe, args)),
        None => mandara_config::admin::setup_and_run(args),
    }
}

/// The exit status of `mandara update refresh-greeter` when another process
/// already refreshes this version (`EX_TEMPFAIL`).
pub const ALREADY_CLAIMED_EXIT: i32 = 75;

/// The exit status `mandara update refresh-greeter` ends with for `outcome`.
pub fn exit_code(outcome: &Outcome) -> i32 {
    match outcome {
        Outcome::NotNeeded | Outcome::Refreshed => 0,
        Outcome::AlreadyClaimed => ALREADY_CLAIMED_EXIT,
        Outcome::Skipped => LOGIN_REFRESH_SKIPPED,
        Outcome::Failed(_) => 1,
    }
}

/// What the new binary's `refresh-greeter` reported, from its exit status.
fn child_outcome(code: Option<i32>, output: impl FnOnce() -> String) -> Outcome {
    match code {
        Some(0) => Outcome::Refreshed,
        Some(ALREADY_CLAIMED_EXIT) => Outcome::AlreadyClaimed,
        Some(LOGIN_REFRESH_SKIPPED) => Outcome::Skipped,
        _ => Outcome::Failed(output()),
    }
}

/// The per-version record that the login screen was refreshed (or is
/// being refreshed) for `version`.
pub fn stamp(version: &str) -> PathBuf {
    stamp_in(&mandara_config::paths::state_dir(), version)
}

fn stamp_in(state: &Path, version: &str) -> PathBuf {
    state.join("greeter-refresh").join(version)
}

/// One attempt's claim on a version's stamp: the stamp holds the version
/// and this token, so only the attempt that owns it now releases it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Claim(String);

impl Claim {
    fn new() -> Claim {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        Claim(format!("{}-{nanos}", std::process::id()))
    }

    fn contents(&self, version: &str) -> String {
        format!("{version}\n{}\n", self.0)
    }
}

/// Runs `f` holding the stamps' folder lock (`flock` on `.lock`), so a claim,
/// a retry and a release never interleave.
fn locked<T>(dir: &Path, f: impl FnOnce() -> T) -> Result<T, ()> {
    use std::os::fd::AsRawFd as _;
    std::fs::create_dir_all(dir).map_err(|_| ())?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock")).map_err(|_| ())?;
    // SAFETY: flock on a file this function owns; released when it closes.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(());
    }
    Ok(f())
}

/// Claims the stamp when it is free, or takes it over with `retry`
/// (someone asked again on purpose). `Ok(Some)`: this attempt refreshes and
/// owns the stamp; `Ok(None)`: another one already claimed it; `Err(())`:
/// I/O failure.
fn claim_stamp_at(stamp: &Path, version: &str, retry: bool) -> Result<Option<Claim>, ()> {
    let dir = stamp.parent().ok_or(())?;
    locked(dir, || {
        if !retry && std::fs::symlink_metadata(stamp).is_ok() {
            return Ok(None);
        }
        let claim = Claim::new();
        // Written whole and renamed into place: a reader never sees half.
        let tmp = stamp.with_extension(format!("claim-{}", claim.0));
        std::fs::write(&tmp, claim.contents(version)).map_err(|_| ())?;
        std::fs::rename(&tmp, stamp).map_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(Some(claim))
    })?
}

/// Frees the stamp for the next try, only while `claim` still owns it: a
/// retry that took it over keeps it.
fn release_stamp_at(stamp: &Path, version: &str, claim: &Claim) {
    let Some(dir) = stamp.parent() else { return };
    let _ = locked(dir, || {
        if std::fs::read_to_string(stamp).is_ok_and(|text| text == claim.contents(version)) {
            let _ = std::fs::remove_file(stamp);
        }
    });
}

/// This process's own image: the inode root copies through
/// [`mandara_config::admin::setup_and_run`].
pub fn running_image() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        PathBuf::from(format!("/proc/{}/exe", std::process::id()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::current_exe().unwrap_or_default()
    }
}

/// The last lines of a child's output, for a failure message.
fn tail(out: &std::process::Output) -> String {
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join("\n")
}

/// Elevates into this very build to refresh Mandara Login: the stamp is
/// claimed first, so a second update process (a supervised restart, a
/// retry) never prompts twice; a failure releases it for the next try.
/// `retry` asks even when the stamp is taken.
pub fn elevate(version: &str, retry: bool) -> Outcome {
    elevate_with(&stamp(version), version, retry, || {
        let (program, argv) = elevation(mandara_config::admin::current_copy_exe(mandara_config::admin::RootCopy::Shell), refresh_argv()).map_err(|e| format!("could not prepare the admin helper: {e}"))?;
        let out = Command::new(program).args(argv).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        match out.status.code() {
            Some(0) => Ok(Ran::Refreshed),
            Some(LOGIN_REFRESH_SKIPPED) => Ok(Ran::Skipped),
            _ => Err(format!("{} ({})", tail(&out), out.status)),
        }
    })
}

/// What the elevated `greeter use mandara --refresh-only` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ran {
    Refreshed,
    /// Another login screen is chosen: nothing changed.
    Skipped,
}

/// [`elevate`] with the elevated step injected (tests).
fn elevate_with(stamp: &Path, version: &str, retry: bool, run: impl FnOnce() -> Result<Ran, String>) -> Outcome {
    let claim = match claim_stamp_at(stamp, version, retry) {
        Ok(Some(claim)) => claim,
        Ok(None) => return Outcome::AlreadyClaimed,
        Err(()) => return Outcome::Failed(format!("could not record the login screen refresh in {}", stamp.display())),
    };
    match run() {
        Ok(Ran::Refreshed) => {
            tracing::info!("refreshed the installed Mandara Login copy for {version}");
            Outcome::Refreshed
        }
        // Not a refresh: nothing is recorded as done.
        Ok(Ran::Skipped) => {
            release_stamp_at(stamp, version, &claim);
            tracing::info!("left the login screen alone: Mandara Login is no longer chosen");
            Outcome::Skipped
        }
        Err(error) => {
            release_stamp_at(stamp, version, &claim);
            tracing::warn!("could not refresh Mandara Login: {error}");
            Outcome::Failed(error)
        }
    }
}

/// Refreshes the login screen from `exe`, the binary just installed at
/// `version`, when it is Mandara Login and runs something older. Root
/// copies the *running* image, so when this process still runs the
/// pre-update binary it re-invokes `exe` (`mandara update refresh-greeter`)
/// to elevate from the new one. Blocks on the password prompt: call it off
/// the UI thread. `retry` is a deliberate retry (a button or a
/// notification) that asks even when this version was tried already.
pub fn refresh(exe: &Path, version: &str, retry: bool) -> Outcome {
    if !outdated(exe) {
        return Outcome::NotNeeded;
    }
    if mandara_config::admin::same_contents(&running_image(), exe) {
        return elevate(version, retry);
    }
    let mut args: Vec<&OsStr> = ["update", "refresh-greeter", version].map(OsStr::new).to_vec();
    if retry {
        args.push(OsStr::new("--retry"));
    }
    match Command::new(exe).args(args).stdin(Stdio::null()).output() {
        Ok(out) => child_outcome(out.status.code(), || tail(&out)),
        Err(error) => Outcome::Failed(format!("{}: {error}", exe.display())),
    }
}

/// The per-version record that the shell offered the refresh already.
fn offer_stamp_in(state: &Path, version: &str) -> PathBuf {
    state.join("greeter-refresh-offered").join(version)
}

/// Takes back the offer of `version`, when its notification couldn't be
/// shown: the next start offers it again.
pub fn withdraw_offer(version: &str) {
    withdraw_offer_in(&mandara_config::paths::state_dir(), version);
}

fn withdraw_offer_in(state: &Path, version: &str) {
    let _ = std::fs::remove_file(offer_stamp_in(state, version));
}

/// For the shell at start: the binary to refresh the login screen from,
/// when Mandara Login is outdated and `version` wasn't offered yet. Marks
/// the offer as made, so it shows once per version.
pub fn offer_due(version: &str) -> Option<PathBuf> {
    let exe = installed_exe()?;
    offer_due_in(&mandara_config::paths::state_dir(), version, || outdated(&exe)).then_some(exe)
}

fn offer_due_in(state: &Path, version: &str, outdated: impl FnOnce() -> bool) -> bool {
    let offered = offer_stamp_in(state, version);
    if offered.exists() || !outdated() {
        return false;
    }
    if let Some(parent) = offered.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&offered, version);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package's root-owned binary refreshes the login screen itself, so
    /// nothing is installed under a read-only `/usr/local`; only without
    /// one does the approval install the admin helper first.
    #[test]
    fn elevation_installs_the_admin_helper_only_without_a_root_copy() {
        let (program, argv) = elevation(Some(PathBuf::from("/usr/bin/mandara")), refresh_argv()).unwrap();
        assert_eq!(program, "pkexec");
        assert_eq!(argv[0], "/usr/bin/mandara");
        assert_eq!(&argv[1..], refresh_argv().as_slice());
        assert!(!argv.iter().any(|a| a.to_string_lossy().contains("/usr/local")), "{argv:?}");
        let (program, argv) = elevation(None, refresh_argv()).unwrap();
        assert_eq!(program, "pkexec");
        assert_eq!(argv[0], "/bin/sh");
        assert!(argv.iter().any(|a| a == mandara_config::admin::ADMIN_EXE), "{argv:?}");
    }

    /// Root only refreshes: it never switches display managers.
    #[test]
    fn root_runs_a_refresh_only_switch() {
        let argv = refresh_argv();
        assert_eq!(argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["greeter", "use", "mandara", "--apply", "--refresh-only"]);
    }

    /// The new binary's answer survives the process boundary: "someone else
    /// refreshes this version" is never reported as done.
    #[test]
    fn the_childs_outcome_crosses_the_process_boundary() {
        for outcome in [Outcome::Refreshed, Outcome::AlreadyClaimed, Outcome::Skipped, Outcome::Failed("Request dismissed".into())] {
            assert_eq!(child_outcome(Some(exit_code(&outcome)), || "Request dismissed".into()), outcome);
        }
        assert_eq!(child_outcome(None, || "killed".into()), Outcome::Failed("killed".into()));
    }

    /// A retry that took over the stamp keeps it when the attempt it
    /// replaced fails, so a third, automatic refresh doesn't start.
    #[test]
    fn a_retry_keeps_its_claim_when_an_older_attempt_fails() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = stamp_in(dir.path(), "0.54.0");
        let first = claim_stamp_at(&stamp, "0.54.0", false).unwrap().expect("free");
        let retry = claim_stamp_at(&stamp, "0.54.0", true).unwrap().expect("a retry takes over");
        assert_ne!(first, retry);
        release_stamp_at(&stamp, "0.54.0", &first);
        assert!(stamp.exists(), "the retry still owns it");
        assert_eq!(claim_stamp_at(&stamp, "0.54.0", false).unwrap(), None, "no third attempt");
        release_stamp_at(&stamp, "0.54.0", &retry);
        assert!(!stamp.exists(), "the owner frees it");
    }

    #[test]
    fn the_stamp_is_per_version() {
        let first = stamp("0.42.3");
        let second = stamp("0.42.4");
        assert_ne!(first, second);
        assert!(first.ends_with("greeter-refresh/0.42.3"));
    }

    #[test]
    fn claiming_is_exclusive_unless_retrying() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = stamp_in(dir.path(), "0.42.3");
        let claim = claim_stamp_at(&stamp, "0.42.3", false).unwrap().expect("free");
        assert_eq!(std::fs::read_to_string(&stamp).unwrap(), claim.contents("0.42.3"));
        assert!(std::fs::read_to_string(&stamp).unwrap().starts_with("0.42.3\n"));
        assert_eq!(claim_stamp_at(&stamp, "0.42.3", false), Ok(None));
        assert!(claim_stamp_at(&stamp, "0.42.3", true).unwrap().is_some());
    }

    #[test]
    fn a_failed_refresh_frees_the_version_for_the_next_try() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = stamp_in(dir.path(), "0.53.2");
        let refused = elevate_with(&stamp, "0.53.2", false, || Err("Request dismissed".into()));
        assert_eq!(refused, Outcome::Failed("Request dismissed".into()));
        assert!(!refused.ok());
        assert!(!stamp.exists(), "a refusal must not block the next try");
        assert_eq!(elevate_with(&stamp, "0.53.2", false, || Ok(Ran::Refreshed)), Outcome::Refreshed);
        assert!(stamp.exists());
        // Done for this version: a second update process never prompts.
        let mut asked = false;
        assert_eq!(
            elevate_with(&stamp, "0.53.2", false, || {
                asked = true;
                Ok(Ran::Refreshed)
            }),
            Outcome::AlreadyClaimed
        );
        assert!(!asked);
        // A deliberate retry asks again.
        assert_eq!(elevate_with(&stamp, "0.53.2", true, || Ok(Ran::Refreshed)), Outcome::Refreshed);
    }

    /// Root skipping the refresh (another login screen chosen) is neither
    /// done nor failed, and records nothing as done for the version.
    #[test]
    fn a_skipped_refresh_records_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = stamp_in(dir.path(), "0.54.1");
        let skipped = elevate_with(&stamp, "0.54.1", false, || Ok(Ran::Skipped));
        assert_eq!(skipped, Outcome::Skipped);
        assert!(!stamp.exists(), "a skipped refresh isn't a completed one");
        assert_eq!(child_outcome(Some(exit_code(&Outcome::Skipped)), String::new), Outcome::Skipped);
        assert_ne!(exit_code(&Outcome::Skipped), 0);
    }

    #[test]
    fn the_shell_offers_once_per_version_and_only_when_outdated() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!offer_due_in(dir.path(), "0.53.2", || false));
        assert!(!offer_stamp_in(dir.path(), "0.53.2").exists(), "nothing outdated, nothing recorded");
        assert!(offer_due_in(dir.path(), "0.53.2", || true));
        let mut checked = false;
        assert!(!offer_due_in(dir.path(), "0.53.2", || {
            checked = true;
            true
        }));
        assert!(!checked, "an offered version isn't checked again");
        assert!(offer_due_in(dir.path(), "0.53.3", || true));
        // A notification that couldn't be shown gives the offer back.
        withdraw_offer_in(dir.path(), "0.53.3");
        assert!(offer_due_in(dir.path(), "0.53.3", || true));
        assert!(offer_stamp_in(dir.path(), "0.53.2").exists(), "only that version's offer");
    }

    #[test]
    fn failure_messages_keep_the_last_lines() {
        use std::os::unix::process::ExitStatusExt as _;
        let out = std::process::Output { status: std::process::ExitStatus::from_raw(126 << 8), stdout: b"one\ntwo\n".to_vec(), stderr: b"\nthree\nfour\n".to_vec() };
        assert_eq!(tail(&out), "two\nthree\nfour");
    }
}
