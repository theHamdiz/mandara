//! A locker that was already running when the shell started.
//!
//! The locker has its own process group and outlives a shell that restarts
//! or crashes while the session is locked. The new shell knows nothing of
//! it (`CHILDREN` is empty), so without this it would treat the session as
//! unlocked: video wallpapers and widgets keep running behind the lock, the
//! idle stages skip their locked steps, and a lock request would start a
//! second locker. The marker file ([`super::locked_marker`]) holds the
//! locker's pid; it counts only when that pid is a live `mandara lock`.

use std::sync::atomic::Ordering;

use super::{ADOPTED_LOCKER, CHILDREN, lock_now, locked_marker, locker_gone};

/// The pid in the marker file, when `alive` says it is a real locker. A
/// marker a crashed locker (or Plasma) left behind, or whose pid was reused
/// by another program, names nobody.
fn locker_in_marker(marker: &str, alive: impl Fn(u32) -> bool) -> Option<u32> {
    let pid: u32 = marker.trim().parse().ok()?;
    alive(pid).then_some(pid)
}

/// Whether `raw`, a process's `/proc/<pid>/cmdline` (NUL-separated), is a
/// real locker: `<exe> lock` without `--demo`.
fn is_locker_cmdline(raw: &[u8]) -> bool {
    let mut args = raw.split(|b| *b == 0);
    args.next(); // the executable
    args.next() == Some(b"lock") && !args.any(|arg| arg == b"--demo")
}

/// Whether process `pid` is a real locker. A missing process, one this user
/// may not look at (another user's, behind `hidepid`), and another command
/// line are a no. Any other error, such as running out of file descriptors,
/// says nothing either way.
fn locker_identity(pid: u32) -> std::io::Result<bool> {
    match std::fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(raw) => Ok(is_locker_cmdline(&raw)),
        Err(err) if rules_out_a_locker(&err) => Ok(false),
        Err(err) => Err(err),
    }
}

/// Whether failing to read a process's command line with `err` says it is
/// no locker of this user's: it is gone, or may not be looked at.
fn rules_out_a_locker(err: &std::io::Error) -> bool {
    matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied)
        || [rustix::io::Errno::SRCH, rustix::io::Errno::PERM].iter().any(|errno| err.raw_os_error() == Some(errno.raw_os_error()))
}

fn is_locker_process(pid: u32) -> bool {
    locker_identity(pid).unwrap_or(false)
}

/// Whether process `pid`, named in a claim, is a running real locker. One
/// that can't be looked at right now (out of file descriptors, say) counts:
/// a claim that wrongly stands only makes a lock wait for an unlock, one
/// wrongly gone loses the lock.
pub fn is_running_locker(pid: u32) -> bool {
    !matches!(locker_identity(pid), Ok(false))
}

/// The running real locker the marker names, if any.
pub fn marker_locker() -> Option<u32> {
    locker_in_marker(&std::fs::read_to_string(locked_marker()).ok()?, is_locker_process)
}

/// Like [`marker_locker`], but a locker that can't be looked at right now
/// (out of file descriptors, say) still counts: only one known to be gone,
/// or to be another program, is left out. For deciding the session is
/// unlocked, where a wrong yes is the harm.
pub fn marker_holder() -> Option<u32> {
    locker_in_marker(&std::fs::read_to_string(locked_marker()).ok()?, |pid| !matches!(locker_identity(pid), Ok(false)))
}

/// How often a locker without a pidfd to wait on is looked at again: only
/// when one can't be opened or polled, which all but never happens.
const EXIT_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// What tells when a process exits.
enum Exit {
    /// It is gone already.
    Gone,
    /// Its pidfd turns readable.
    Pidfd(std::os::fd::OwnedFd),
    /// Without one, it is looked at every [`EXIT_POLL`].
    Looked,
}

/// What tells when process `pid`, while `identity` says it is the one meant,
/// exits. Once its pidfd is open the pid can't name another process, so it
/// is looked at again then: it may have ended, and its pid been reused, since
/// it was found.
fn exit_handle(pid: u32, identity: impl Fn(u32) -> std::io::Result<bool>) -> Exit {
    let Some(raw) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) else { return Exit::Gone };
    match rustix::process::pidfd_open(raw, rustix::process::PidfdFlags::empty()) {
        Ok(fd) => match identity(pid) {
            Ok(false) => Exit::Gone,
            // Unreadable, it is still the locker it was found to be a moment
            // ago: its pidfd is kept.
            Ok(true) | Err(_) => Exit::Pidfd(fd),
        },
        Err(rustix::io::Errno::SRCH) => Exit::Gone,
        Err(err) => {
            tracing::warn!("lock screen: no pidfd for the running locker (pid {pid}), looking at it instead: {err}");
            Exit::Looked
        }
    }
}

/// Blocks until process `pid` has exited. Only an exit ends it: should its
/// pidfd fail, it is looked at instead until `identity` says it is gone, and
/// a look that fails is tried again.
fn wait_for_exit(exit: Exit, pid: u32, identity: impl Fn(u32) -> std::io::Result<bool>) {
    use rustix::event::{PollFd, PollFlags, poll};
    if let Exit::Pidfd(fd) = &exit {
        loop {
            match poll(&mut [PollFd::new(fd, PollFlags::IN)], None) {
                Ok(_) => return,
                Err(rustix::io::Errno::INTR) => {}
                Err(err) => {
                    tracing::warn!("lock screen: watching the running locker (pid {pid}): {err}");
                    break;
                }
            }
        }
    }
    if matches!(exit, Exit::Gone) {
        return;
    }
    while !matches!(identity(pid), Ok(false)) {
        std::thread::sleep(EXIT_POLL);
    }
}

/// Shell startup: takes over a locker that is already running. Until it
/// ends, [`super::is_locked`] is true, and when it ends listeners hear the
/// unlock. A locker that died with the marker left behind never unlocked,
/// so the session is still locked: a new locker is started.
pub fn adopt_running_locker() {
    if CHILDREN.lock().is_ok_and(|c| c.real) {
        return;
    }
    let Some(pid) = marker_locker() else { return };
    tracing::info!("lock screen: found the running locker (pid {pid}) from before this shell started");
    watch(pid);
}

/// Takes over the real locker `pid`, which this shell did not start: until
/// it ends, [`super::is_locked`] is true, and its end is handled as the end
/// of one this shell started. Returns whether it is watched.
pub fn watch(pid: u32) -> bool {
    // Before it is taken over: only its exit ends the watch.
    let exit = exit_handle(pid, locker_identity);
    ADOPTED_LOCKER.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("mandara-lock-adopted".into()).spawn(move || {
        wait_for_exit(exit, pid, locker_identity);
        exited(pid);
    });
    if let Err(err) = spawned {
        tracing::warn!("lock screen: cannot watch the running locker: {err}");
        ADOPTED_LOCKER.store(false, Ordering::Relaxed);
        return false;
    }
    true
}

fn exited(pid: u32) {
    ADOPTED_LOCKER.store(false, Ordering::Relaxed);
    // A locker that unlocked removed the marker before it exited.
    let marker_names_it = std::fs::read_to_string(locked_marker()).is_ok_and(|m| m.trim().parse() == Ok(pid));
    if marker_names_it {
        tracing::error!("lock screen: the running locker (pid {pid}) ended while the session was locked; starting a new one");
        match lock_now() {
            Ok(_) => return,
            Err(err) => tracing::error!("lock screen: {err}"),
        }
    }
    locker_gone(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn only_a_real_lock_command_line_counts() {
        assert!(is_locker_cmdline(b"/usr/bin/mandara\0lock\0"));
        assert!(!is_locker_cmdline(b"/usr/bin/mandara\0lock\0--demo\0--timeout\x0060\0"), "the preview never locks");
        assert!(!is_locker_cmdline(b"/usr/bin/mandara\0msg\0lock\0"));
        assert!(!is_locker_cmdline(b"/usr/bin/mandara\0"));
        assert!(!is_locker_cmdline(b"vim\0lock.txt\0"));
        assert!(!is_locker_cmdline(b""), "a zombie has an empty command line");
    }

    #[test]
    fn the_marker_names_a_locker_only_while_it_runs() {
        let alive = |pid| pid == 4242;
        assert_eq!(locker_in_marker("4242", alive), Some(4242));
        assert_eq!(locker_in_marker("4242\n", alive), Some(4242));
        assert_eq!(locker_in_marker("4243", alive), None, "a pid nobody uses (or another program)");
        assert_eq!(locker_in_marker("", alive), None, "Plasma's marker is empty");
        assert_eq!(locker_in_marker("not a pid", alive), None);
    }

    #[test]
    fn this_test_process_is_not_a_locker() {
        assert!(!is_locker_process(std::process::id()));
    }

    #[test]
    fn waiting_for_a_process_ends_when_it_exits() {
        let mut child = Command::new("sleep").arg("0.3").stdout(Stdio::null()).spawn().expect("sleep");
        let pid = child.id();
        let alive = |_| Ok(true);
        // Running, but no longer the process meant: as good as gone.
        assert!(matches!(exit_handle(pid, |_| Ok(false)), Exit::Gone));
        // One that can't be looked at is not taken for gone: its pidfd stays.
        assert!(matches!(exit_handle(pid, |_| Err(std::io::Error::from_raw_os_error(rustix::io::Errno::MFILE.raw_os_error()))), Exit::Pidfd(_)));
        let started = Instant::now();
        let exit = exit_handle(pid, alive);
        assert!(matches!(exit, Exit::Pidfd(_)));
        wait_for_exit(exit, pid, alive);
        assert!(started.elapsed() >= Duration::from_millis(100), "returned before the process exited");
        child.wait().expect("reap");
        // Gone (and reaped) already: returns at once.
        let started = Instant::now();
        assert!(matches!(exit_handle(pid, alive), Exit::Gone));
        wait_for_exit(Exit::Gone, pid, alive);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// Without a pidfd, only the process's end ends the wait: a look that
    /// fails is tried again.
    #[test]
    fn a_locker_without_a_pidfd_is_looked_at_until_it_ends() {
        let looks = std::cell::Cell::new(0);
        wait_for_exit(Exit::Looked, 1, |_| {
            looks.set(looks.get() + 1);
            match looks.get() {
                1 | 3 => Err(std::io::Error::from_raw_os_error(rustix::io::Errno::MFILE.raw_os_error())),
                2 => Ok(true),
                _ => Ok(false),
            }
        });
        assert_eq!(looks.get(), 4);
    }

    #[test]
    fn a_missing_process_is_no_locker() {
        assert!(matches!(locker_identity(u32::MAX), Ok(false)));
        // Not this test process: a `lock` filter makes its command line one.
        let mut other = Command::new("sleep").arg("5").stdout(Stdio::null()).spawn().expect("sleep");
        assert!(matches!(locker_identity(other.id()), Ok(false)));
        let _ = other.kill();
        let _ = other.wait();
    }

    /// Another user's process, behind `hidepid`, is never this user's
    /// locker; running out of file descriptors says nothing.
    #[test]
    fn only_a_process_out_of_reach_is_ruled_out() {
        let error = |errno: rustix::io::Errno| std::io::Error::from_raw_os_error(errno.raw_os_error());
        for errno in [rustix::io::Errno::NOENT, rustix::io::Errno::SRCH, rustix::io::Errno::ACCESS, rustix::io::Errno::PERM] {
            assert!(rules_out_a_locker(&error(errno)), "{errno:?}");
        }
        for errno in [rustix::io::Errno::MFILE, rustix::io::Errno::NFILE, rustix::io::Errno::NOMEM, rustix::io::Errno::INTR] {
            assert!(!rules_out_a_locker(&error(errno)), "{errno:?}");
        }
    }
}
