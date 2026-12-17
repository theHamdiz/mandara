//! Keeps Mandara Login's installed copy current after updates.
//!
//! greetd runs root-owned copies (the binary at
//! [`crate::install::INSTALLED_EXE`], its config, the console drop-in), so
//! an update of your own `mandara` doesn't reach the login screen by
//! itself. Every way of updating calls [`refresh`] once the new binary is
//! in place (`mandara update apply`, Studio's Update now), and so do
//! Studio's "Update login screen" and the shell's one-time notification
//! when that didn't happen. It elevates through the admin helper and polkit
//! ([`mandara_config::admin::setup_and_run`]), at most once per version
//! ([`stamp`]); a refusal releases the version so the next try asks again.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use mandara_install::LoginProbe as _;

/// How a refresh went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Mandara Login isn't the login screen, or it is already current.
    NotNeeded,
    /// The login screen now runs this version.
    Refreshed,
    /// Another process already refreshes this version.
    AlreadyClaimed,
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
/// `exe`: another build of the binary, an older greetd command (one that
/// flashes the console), or no console drop-in. Reads `/etc` and compares
/// both binaries: call it off the UI thread.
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
fn refresh_argv() -> Vec<OsString> {
    ["greeter", "use", "mandara", "--apply"].map(OsString::from).to_vec()
}

/// The per-version record that the login screen was refreshed (or is
/// being refreshed) for `version`.
pub fn stamp(version: &str) -> PathBuf {
    stamp_in(&mandara_config::paths::state_dir(), version)
}

fn stamp_in(state: &Path, version: &str) -> PathBuf {
    state.join("greeter-refresh").join(version)
}

/// Claims the stamp with exclusive creation (`O_EXCL`), or overwrites it
/// with `retry` (someone asked again on purpose). `Ok(true)`: this process
/// refreshes; `Ok(false)`: another one already claimed it; `Err(())`: I/O
/// failure.
fn claim_stamp_at(stamp: &Path, version: &str, retry: bool) -> Result<bool, ()> {
    use std::io::Write as _;
    let Some(parent) = stamp.parent() else {
        return Err(());
    };
    std::fs::create_dir_all(parent).map_err(|_| ())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if retry {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut file = match options.open(stamp) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => return Err(()),
    };
    if file.write_all(version.as_bytes()).is_err() {
        // Don't leave an empty exclusive stamp that blocks later retries.
        let _ = std::fs::remove_file(stamp);
        return Err(());
    }
    Ok(true)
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

/// Elevates from this running image so root copies its inode into Mandara
/// Login: the stamp is claimed first, so a second update process (a
/// supervised restart, a retry) never prompts twice; a failure releases it
/// for the next try. `retry` asks even when the stamp is taken.
pub fn elevate(version: &str, retry: bool) -> Outcome {
    elevate_with(&stamp(version), version, retry, || {
        let (program, argv) = mandara_config::admin::setup_and_run(refresh_argv()).map_err(|e| format!("could not prepare the admin helper: {e}"))?;
        let out = Command::new(program).args(argv).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(format!("{} ({})", tail(&out), out.status)) }
    })
}

/// [`elevate`] with the elevated step injected (tests).
fn elevate_with(stamp: &Path, version: &str, retry: bool, run: impl FnOnce() -> Result<(), String>) -> Outcome {
    match claim_stamp_at(stamp, version, retry) {
        Ok(true) => {}
        Ok(false) => return Outcome::AlreadyClaimed,
        Err(()) => return Outcome::Failed(format!("could not record the login screen refresh in {}", stamp.display())),
    }
    match run() {
        Ok(()) => {
            tracing::info!("refreshed the installed Mandara Login copy for {version}");
            Outcome::Refreshed
        }
        Err(error) => {
            let _ = std::fs::remove_file(stamp);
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
        Ok(out) if out.status.success() => Outcome::Refreshed,
        Ok(out) => Outcome::Failed(tail(&out)),
        Err(error) => Outcome::Failed(format!("{}: {error}", exe.display())),
    }
}

/// The per-version record that the shell offered the refresh already.
fn offer_stamp_in(state: &Path, version: &str) -> PathBuf {
    state.join("greeter-refresh-offered").join(version)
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

    #[test]
    fn root_runs_the_same_switch_studio_does() {
        let argv = refresh_argv();
        assert_eq!(argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["greeter", "use", "mandara", "--apply"]);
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
        assert_eq!(claim_stamp_at(&stamp, "0.42.3", false), Ok(true));
        assert_eq!(std::fs::read_to_string(&stamp).unwrap(), "0.42.3");
        assert_eq!(claim_stamp_at(&stamp, "0.42.3", false), Ok(false));
        assert_eq!(claim_stamp_at(&stamp, "0.42.3", true), Ok(true));
    }

    #[test]
    fn a_failed_refresh_frees_the_version_for_the_next_try() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = stamp_in(dir.path(), "0.53.2");
        let refused = elevate_with(&stamp, "0.53.2", false, || Err("Request dismissed".into()));
        assert_eq!(refused, Outcome::Failed("Request dismissed".into()));
        assert!(!refused.ok());
        assert!(!stamp.exists(), "a refusal must not block the next try");
        assert_eq!(elevate_with(&stamp, "0.53.2", false, || Ok(())), Outcome::Refreshed);
        assert!(stamp.exists());
        // Done for this version: a second update process never prompts.
        let mut asked = false;
        assert_eq!(
            elevate_with(&stamp, "0.53.2", false, || {
                asked = true;
                Ok(())
            }),
            Outcome::AlreadyClaimed
        );
        assert!(!asked);
        // A deliberate retry asks again.
        assert_eq!(elevate_with(&stamp, "0.53.2", true, || Ok(())), Outcome::Refreshed);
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
    }

    #[test]
    fn failure_messages_keep_the_last_lines() {
        use std::os::unix::process::ExitStatusExt as _;
        let out = std::process::Output { status: std::process::ExitStatus::from_raw(126 << 8), stdout: b"one\ntwo\n".to_vec(), stderr: b"\nthree\nfour\n".to_vec() };
        assert_eq!(tail(&out), "two\nthree\nfour");
    }
}
