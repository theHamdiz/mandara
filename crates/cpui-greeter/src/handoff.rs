//! VT/session handoff for CPUI Mandara Login.
//!
//! greetd resets the console to text mode before launching a session. The
//! session command is prefixed with `cpui-greeter greeter handoff --` so a
//! short-lived helper can put the VT back into graphics mode, blank it, send
//! stdio to `/dev/null` and `exec` the real session. After greetd accepts
//! `start_session`, the greeter blanks the console itself (matching the GPUI
//! implementation).
//!
//! The privileged part lives behind [`Console`]; tests inject a recorder and
//! never call `prepare()`/`blank()` on a real `/dev/tty`.

use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;

/// The VT operations the handoff needs, kept injectable for tests.
pub trait Console {
    fn prepare(&self) -> bool;
    fn blank(&self) -> bool;
}

pub struct SystemConsole;

impl Console for SystemConsole {
    fn prepare(&self) -> bool {
        crate::vt::prepare()
    }

    fn blank(&self) -> bool {
        crate::vt::blank_if_vt()
    }
}

/// Prepares the console in the handoff child before exec'ing the session.
pub fn prepare_for_session(console: &dyn Console) -> bool {
    console.prepare() && console.blank()
}

/// Prefixes a session argv with this binary's handoff entry.
pub fn wrap_command(session: &[String]) -> Vec<String> {
    wrap_command_with_exe(&handoff_exe(), session)
}

pub fn wrap_command_with_exe(exe: &str, session: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(session.len() + 4);
    out.push(exe.to_string());
    out.push("greeter".into());
    out.push("handoff".into());
    out.push("--".into());
    out.extend(session.iter().cloned());
    out
}

/// Pathname used as argv0 for the handoff helper. Prefer this executable;
/// fall back to the installed name when the running file was replaced.
fn handoff_exe() -> String {
    let reported = std::env::current_exe().ok().and_then(|path| path.into_os_string().into_string().ok());
    let file_ok = reported.as_ref().is_some_and(|path| !path.ends_with(" (deleted)") && Path::new(path).is_file());
    resolve_handoff_exe(reported.as_deref(), file_ok)
}

fn resolve_handoff_exe(reported: Option<&str>, file_ok: bool) -> String {
    if file_ok && let Some(path) = reported.filter(|path| !path.is_empty()) {
        return path.to_string();
    }
    "cpui-greeter".into()
}

/// Entrypoint for `cpui-greeter greeter handoff -- <session…>`.
pub fn run(argv: &[String]) -> Result<(), String> {
    let Some((program, args)) = argv.split_first().filter(|(program, _)| !program.is_empty()) else {
        return Err("handoff needs a session command after --".into());
    };
    let _ = prepare_for_session(&SystemConsole);
    silence_stdio();
    let mut command = Command::new(program);
    command.args(args);
    let error = command.exec();
    Err(format!("exec {program}: {error}"))
}

/// Point stdout/stderr at `/dev/null` so session banners never hit the VT.
fn silence_stdio() {
    let Ok(null) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/null") else {
        return;
    };
    use std::os::fd::IntoRawFd as _;
    let fd = null.into_raw_fd();
    // SAFETY: dup2 onto 1 and 2; null stays open for the lifetime of exec.
    unsafe {
        let _ = libc::dup2(fd, 1);
        let _ = libc::dup2(fd, 2);
        if fd > 2 {
            let _ = libc::close(fd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct RecordingConsole {
        prepared: RefCell<u32>,
        blanked: RefCell<u32>,
    }

    impl Console for RecordingConsole {
        fn prepare(&self) -> bool {
            *self.prepared.borrow_mut() += 1;
            true
        }

        fn blank(&self) -> bool {
            *self.blanked.borrow_mut() += 1;
            true
        }
    }

    #[test]
    fn wrap_prefixes_the_handoff_and_keeps_session_arguments() {
        let wrapped = wrap_command_with_exe(
            "/usr/bin/cpui-greeter",
            &["Hyprland".into(), "--config".into(), "/tmp/x.conf".into()],
        );
        assert_eq!(
            wrapped,
            [
                "/usr/bin/cpui-greeter",
                "greeter",
                "handoff",
                "--",
                "Hyprland",
                "--config",
                "/tmp/x.conf",
            ]
        );
    }

    #[test]
    fn handoff_exe_prefers_a_live_executable() {
        assert_eq!(resolve_handoff_exe(Some("/usr/bin/cpui-greeter"), true), "/usr/bin/cpui-greeter");
        assert_eq!(resolve_handoff_exe(Some("/usr/bin/cpui-greeter (deleted)"), false), "cpui-greeter");
        assert_eq!(resolve_handoff_exe(None, false), "cpui-greeter");
    }

    #[test]
    fn preparing_a_session_uses_only_the_injected_console() {
        // No /dev/tty, no ioctl, no exec: the recorder proves the handoff path.
        let console = RecordingConsole::default();
        assert!(prepare_for_session(&console));
        assert_eq!(*console.prepared.borrow(), 1);
        assert_eq!(*console.blanked.borrow(), 1);
    }

    #[test]
    fn empty_handoff_command_is_rejected() {
        assert!(run(&[]).is_err());
    }
}
