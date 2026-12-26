#![cfg(target_os = "linux")]
//! An explicit lock request ends the grace period of a locker that is already
//! running, through the shell's public entry point, and one that comes too
//! late locks the session again, across a restart of the shell too. On its
//! own: it needs a runtime folder and an environment without a compositor.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(10);
/// How often the test looks for what the shell's threads did.
const POLL: Duration = Duration::from_millis(10);

/// Stands in for a running `mandara lock`, told by its command line: `cat`
/// waits on the FIFO `dir/lock` until it is killed. No script runs.
fn stand_in(dir: &Path) -> Child {
    let locker = Command::new("cat").arg("lock").current_dir(dir).stdin(Stdio::null()).spawn().unwrap();
    let cmdline = format!("/proc/{}/cmdline", locker.id());
    let started = Instant::now();
    while !std::fs::read(&cmdline).is_ok_and(|raw| raw.ends_with(b"\0lock\0")) {
        assert!(started.elapsed() < DEADLINE, "the stand-in did not start");
        std::thread::yield_now();
    }
    locker
}

/// Ends `locker` and waits until the shell has heard it unlock and has
/// locked the session again. The new locker is this test binary, which runs
/// no test as `lock` and ends at once: no test here may have "lock" in its
/// name, or each relock would run it again.
fn relocks_after(mut locker: Child) {
    let heard = mandara_ui::lock::subscribe();
    locker.kill().unwrap();
    locker.wait().unwrap();
    hears(&heard, &[false, true]);
}

/// Waits until the shell has announced `expected` (lock and unlock events)
/// and the locker it started has ended.
fn hears(heard: &async_channel::Receiver<bool>, expected: &[bool]) {
    let started = Instant::now();
    let mut events = Vec::new();
    while !events.ends_with(expected) {
        assert!(started.elapsed() < DEADLINE, "no new lock after the unlock (heard {events:?})");
        match heard.try_recv() {
            Ok(locked) => events.push(locked),
            Err(_) => std::thread::sleep(POLL),
        }
    }
    // That locker ends too, and the session counts as unlocked again. It may
    // end before the thread that started it has removed the relock's flag.
    let flag = mandara_ui::lock::locked_marker().with_file_name("relock");
    while mandara_ui::lock::is_locked() || flag.exists() {
        assert!(started.elapsed() < DEADLINE, "the new locker never ended, or its relock stayed");
        std::thread::sleep(POLL);
    }
}

#[test]
fn explicit_request_ends_the_grace() {
    let runtime = tempfile::tempdir().unwrap();
    // SAFETY: the only test of this binary, so no other thread reads the
    // environment meanwhile (libtest runs it on a thread of its own). Nothing
    // here may reach the desktop the tests run on.
    unsafe {
        for (name, _) in std::env::vars_os().filter(|(name, _)| name != "PATH" && name != "LD_LIBRARY_PATH") {
            std::env::remove_var(name);
        }
        std::env::set_var("XDG_RUNTIME_DIR", runtime.path());
    }
    assert_eq!(mandara_compositor::detect(), None);
    let marker = mandara_ui::lock::locked_marker();
    assert!(marker.starts_with(runtime.path()));
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let (permit, claim, relock) = (marker.with_file_name("lock-grace"), marker.with_file_name("lock-grace.claimed"), marker.with_file_name("relock"));
    let fifo = std::ffi::CString::new(runtime.path().join("lock").into_os_string().into_encoded_bytes()).unwrap();
    // SAFETY: mkfifo(3) on a NUL-terminated path that lives through the call.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

    let locker = stand_in(runtime.path());
    std::fs::write(&marker, locker.id().to_string()).unwrap();
    std::fs::write(&permit, "").unwrap();
    assert_eq!(mandara_ui::lock::lock_with_grace(Some(Duration::from_secs(30))), Ok(false));
    assert!(permit.exists(), "another automatic lock leaves it");
    assert_eq!(mandara_ui::lock::lock_now(), Ok(false));
    assert!(!permit.exists());

    // Too late: it claimed its grace and is unlocking. It is watched, the
    // session doesn't count as locked any more, and the request outlives a
    // restart of the shell. Its marker is gone already: the claim names it.
    std::fs::write(&claim, locker.id().to_string()).unwrap();
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(mandara_ui::lock::lock_now(), Ok(true));
    assert!(relock.exists());
    assert!(mandara_ui::lock::is_locked());
    relocks_after(locker);
    assert!(!relock.exists());

    // The shell restarted while the request was being recorded: the relock
    // is on disk, the marker not yet removed, and the new shell knows
    // nothing. It takes the locker over and still locks once it is gone.
    let locker = stand_in(runtime.path());
    let gone = locker.id();
    std::fs::write(&marker, gone.to_string()).unwrap();
    std::fs::write(&claim, gone.to_string()).unwrap();
    std::fs::write(&relock, "").unwrap();
    mandara_ui::lock::recover();
    assert!(relock.exists() && !marker.exists());
    assert!(mandara_ui::lock::is_locked());
    relocks_after(locker);
    assert!(!relock.exists());

    // It restarted once that locker was gone, before the next one started:
    // only the relock and the claim of a locker that has ended are left.
    // The new shell locks.
    std::fs::write(&claim, gone.to_string()).unwrap();
    std::fs::write(&relock, "").unwrap();
    let heard = mandara_ui::lock::subscribe();
    mandara_ui::lock::recover();
    hears(&heard, &[true]);
    assert!(!relock.exists());
}
