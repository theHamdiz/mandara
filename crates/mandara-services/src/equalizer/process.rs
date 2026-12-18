//! The real equalizer process: `pipewire -c <config>`, started so it can't
//! outlive the shell.
//!
//! * It is started from the equalizer's own thread with a parent-death
//!   signal (`PR_SET_PDEATHSIG` on Linux, `PROC_PDEATHSIG_CTL` on FreeBSD):
//!   SIGTERM reaches it as soon as that thread (with the shell) ends,
//!   however the shell ends.
//! * In its own process group, so a terminal's Ctrl-C for the shell
//!   doesn't skip the shell's own clean stop.
//! * Its errors go to `equalizer.log`, read back when it dies.
//!
//! On a system with neither mechanism the process would be left after a
//! crash; [`super::supervisor::Supervisor::clean_stale`] ends it at the
//! next start (only Linux and FreeBSD are supported).

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::supervisor::{Child, Spawner};

/// How often a stopping process is checked.
const POLL: Duration = Duration::from_millis(20);

pub struct Real;

pub struct RealChild(std::process::Child);

impl Child for RealChild {
    fn id(&self) -> u32 {
        self.0.id()
    }

    fn try_wait(&mut self) -> Option<String> {
        match self.0.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            Ok(None) => None,
            Err(e) => Some(e.to_string()),
        }
    }

    fn terminate(&mut self, grace: Duration) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let Ok(pid) = i32::try_from(self.0.id()) else { return };
        // SAFETY: `pid` is our own unreaped child.
        unsafe { libc::kill(pid, libc::SIGTERM) };
        let until = Instant::now() + grace;
        while Instant::now() < until {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(POLL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Spawner for Real {
    type Child = RealChild;

    fn spawn(&mut self, program: &Path, conf: &Path, log: &Path) -> io::Result<RealChild> {
        use std::os::unix::fs::OpenOptionsExt as _;
        use std::os::unix::process::CommandExt as _;
        let log = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(log)?;
        let mut command = Command::new(program);
        command.arg("-c").arg(conf).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log).current_dir("/").process_group(0);
        let parent = std::process::id();
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || crate::renderer_worker::parent_death_signal(libc::SIGTERM, parent));
        }
        command.spawn().map(RealChild)
    }

    fn is_ours(&self, pid: u32, conf: &Path) -> bool {
        is_equalizer_args(&process_args(pid), conf)
    }

    fn kill(&self, pid: u32) {
        let Ok(raw) = i32::try_from(pid) else { return };
        // SAFETY: `is_ours` checked that this pid is a stale equalizer.
        unsafe { libc::kill(raw, libc::SIGTERM) };
        let until = Instant::now() + super::supervisor::STOP_GRACE;
        // SAFETY: signal 0 only checks that the process exists.
        while Instant::now() < until && unsafe { libc::kill(raw, 0) } == 0 {
            std::thread::sleep(POLL);
        }
        // SAFETY: as above; it ignored SIGTERM.
        if unsafe { libc::kill(raw, 0) } == 0 && is_equalizer_args(&process_args(pid), Path::new("")) {
            unsafe { libc::kill(raw, libc::SIGKILL) };
        }
    }
}

/// A process's arguments, NUL-separated (empty once it is gone).
fn process_args(pid: u32) -> Vec<u8> {
    #[cfg(target_os = "freebsd")]
    {
        crate::freebsd::procs::args(pid)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default()
    }
}

/// Whether `args` are `… pipewire -c <conf>` (any `conf` when it is empty:
/// a process already known to be ours, checked again before the kill).
fn is_equalizer_args(args: &[u8], conf: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let mut parts = args.split(|b| *b == 0).filter(|p| !p.is_empty());
    let Some(program) = parts.next() else { return false };
    let is_pipewire = program.rsplit(|b| *b == b'/').next() == Some(b"pipewire");
    let rest: Vec<&[u8]> = parts.collect();
    let conf = conf.as_os_str().as_bytes();
    let names_conf = rest.windows(2).any(|w| w[0] == b"-c" && (conf.is_empty() && w[1].ends_with(b"/equalizer.conf") || w[1] == conf));
    is_pipewire && names_conf
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn only_an_equalizer_with_our_config_is_ours() {
        let conf = PathBuf::from("/run/user/1000/mandara/equalizer.conf");
        assert!(is_equalizer_args(b"/usr/bin/pipewire\0-c\0/run/user/1000/mandara/equalizer.conf\0", &conf));
        assert!(is_equalizer_args(b"pipewire\0-c\0/run/user/1000/mandara/equalizer.conf\0", &conf));
        assert!(!is_equalizer_args(b"/usr/bin/pipewire\0", &conf), "the sound server itself");
        assert!(!is_equalizer_args(b"/usr/bin/pipewire\0-c\0filter-chain.conf\0", &conf), "someone else's filter chain");
        assert!(!is_equalizer_args(b"/usr/bin/vim\0-c\0/run/user/1000/mandara/equalizer.conf\0", &conf), "a pid reused by another program");
        assert!(!is_equalizer_args(b"", &conf), "gone");
        assert!(is_equalizer_args(b"pipewire\0-c\0/tmp/x/equalizer.conf\0", Path::new("")));
    }

    /// A real child (`sh -c 'exec sleep 30'` standing in for
    /// `pipewire -c conf`): started, seen running, stopped and reaped.
    #[test]
    fn a_real_child_stops_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = Real.spawn(Path::new("/bin/sh"), Path::new("exec sleep 30"), &dir.path().join("log")).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(child.try_wait().is_none(), "running");
        let started = Instant::now();
        child.terminate(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(4), "SIGTERM ends it without waiting out the grace");
        assert!(child.try_wait().is_some());
    }
}
