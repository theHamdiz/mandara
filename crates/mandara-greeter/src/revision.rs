//! The login screen's own revision, so an update asks for your password
//! only when the login screen really changed.
//!
//! greetd runs a root-owned copy of the whole `mandara` binary, which is
//! another file with every release even when nothing about the login screen
//! is. Replacing that copy needs root, so updates compare
//! [`LOGIN_REVISION`]s instead: both binaries say theirs (`mandara greeter
//! revision`), and equal ones leave the copy, and you, alone. A copy from
//! before revisions existed says none and is refreshed once.
//!
//! Applying a login design in Studio replaces an older copy anyway (it runs
//! as root already), so a copy never has to read a config newer than itself.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Raise it when people need this build on their login screen: a fix or a
/// new look there, a change in how it signs in or hands over to the
/// desktop, or a security fix in code it shares with the shell (PAM and
/// greetd, the lock designs in `mandara_ui::lock`, media decoding).
/// Everyone who uses Mandara Login is then asked for their password once.
pub const LOGIN_REVISION: u32 = 2;

/// The longest a binary may take to say its revision (about 20 ms).
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(5);

/// The login revision of the binary at `exe`; `None` when it doesn't say.
pub fn of(exe: &Path) -> Option<u32> {
    use std::io::Read as _;
    let mut child = Command::new(exe).args(["greeter", "revision"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let until = Instant::now() + ANSWER_WITHIN;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut text = String::new();
    child.stdout.take()?.take(32).read_to_string(&mut text).ok()?;
    status.success().then(|| text.trim().parse().ok()).flatten()
}

/// Whether the login screen's copy at `copy` does for `exe`: the same login
/// revision, or else the very same build. Runs both binaries, and reads
/// both only when neither says a revision: call off the UI thread.
pub fn same_login(exe: &Path, copy: &Path) -> bool {
    match (of(exe), of(copy)) {
        (Some(a), Some(b)) => a == b,
        (None, None) => mandara_config::admin::same_contents(exe, copy),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The code the login screen runs, as of the last look at
    /// [`LOGIN_REVISION`]. The test below says what to do when it differs.
    const LOGIN_SOURCES: u64 = 0x65a2_3894_2ec1_e197;

    /// The modules greetd's copy runs (tests, installing and refreshing are
    /// the shell's side).
    const RUNS_AT_LOGIN: [&str; 19] = [
        "assets.rs", "auth.rs", "background.rs", "config.rs", "console.rs", "greetd.rs", "handoff.rs", "i18n.rs", "lib.rs", "media.rs", "pacing.rs", "power.rs", "session_log.rs", "sessions.rs", "users.rs", "view.rs",
        "view/chrome_halo.rs", "view/ghostline.rs", "view/meridian.rs",
    ];

    /// FNV-1a over the login screen's sources.
    fn sources() -> u64 {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        RUNS_AT_LOGIN.iter().flat_map(|f| std::fs::read(src.join(f)).unwrap()).fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }

    /// Changing the login screen without deciding whether people get it
    /// would leave a fix on the shelf, silently.
    #[test]
    fn a_changed_login_screen_decides_about_its_revision() {
        let now = sources();
        assert_eq!(
            now, LOGIN_SOURCES,
            "the login screen's code changed. If people should get this change on their login screen, raise LOGIN_REVISION (updating then asks for their password once); \
             if not (a refactor, a comment, the shell's side), leave it. Either way set LOGIN_SOURCES to {now:#x}"
        );
    }

    fn says(dir: &Path, name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// Another build with the same login revision needs no refresh; another
    /// revision, or a copy too old to have one, does.
    #[test]
    fn only_another_login_revision_makes_the_copy_old() {
        let dir = tempfile::tempdir().unwrap();
        let new = says(dir.path(), "new", "[ \"$*\" = 'greeter revision' ] && echo 7 # the new build");
        let same = says(dir.path(), "same", "echo 7");
        let older = says(dir.path(), "older", "echo 6");
        let ancient = says(dir.path(), "ancient", "echo \"error: unrecognized subcommand 'revision'\" >&2; exit 2");
        assert_eq!(of(&new), Some(7));
        assert!(same_login(&new, &same), "another file, the same login screen");
        assert!(!same_login(&new, &older));
        assert!(!same_login(&older, &new), "a rollback puts the older login screen back too");
        assert_eq!(of(&ancient), None);
        assert!(!same_login(&new, &ancient));
        assert!(!same_login(&new, &dir.path().join("missing")));
        // Neither says (rolled back to before revisions): the bytes decide.
        assert!(same_login(&ancient, &ancient));
        assert!(!same_login(&ancient, &says(dir.path(), "other", "exit 2")));
    }
}
