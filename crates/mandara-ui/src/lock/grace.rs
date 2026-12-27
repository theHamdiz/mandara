//! The lock grace period (`idle.lock_grace_s`): for a moment after an
//! automatic lock, any input unlocks without a password.
//!
//! It is for someone still at the machine, so it ends early when that may no
//! longer be true: once the machine has slept, and once something asks for
//! the session to be locked outright (before sleep, on lid close, `mandara
//! msg lock`, `loginctl lock-session`). The locker is a separate process, so
//! the shell tells it through a permit file: the grace holds only while the
//! file is there, and a missing one means the password.
//!
//! The unlock itself comes a moment after the input, and the input may be the
//! very key that suspends the machine. So the locker claims the permit right
//! before it unlocks: a request that came first has removed it, and one that
//! comes later finds it claimed and has the session locked again.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment variable passing the grace period to the locker: its length
/// and the [`Reading`] when it was granted, in milliseconds.
const ENV: &str = "MANDARA_LOCK_GRACE_MS";

/// How far the two clocks of a [`Reading`] may drift apart before the gap
/// counts as sleep. They are read one right after the other, so anything
/// longer than a scheduling hiccup is a suspend.
const SLEEP_SLACK: Duration = Duration::from_millis(250);

/// The time, with and without the time the machine spent asleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reading {
    /// Stands still while the machine sleeps (what `Instant` uses).
    awake: Duration,
    /// Keeps counting while it sleeps.
    total: Duration,
}

impl Reading {
    fn now() -> Self {
        use rustix::time::{ClockId, clock_gettime};
        #[cfg(target_os = "linux")]
        const TOTAL: ClockId = ClockId::Boottime;
        // Setting the clock forward ends a grace too, which is harmless.
        #[cfg(not(target_os = "linux"))]
        const TOTAL: ClockId = ClockId::Realtime;
        let read = |id| Duration::try_from(clock_gettime(id)).unwrap_or_default();
        Self { awake: read(ClockId::Monotonic), total: read(TOTAL) }
    }

    /// The time since `earlier`, sleep included.
    fn since(self, earlier: Self) -> Duration {
        self.total.saturating_sub(earlier.total).max(self.awake.saturating_sub(earlier.awake))
    }

    /// Whether the machine has slept since `earlier`.
    fn slept_since(self, earlier: Self) -> bool {
        self.since(earlier).saturating_sub(self.awake.saturating_sub(earlier.awake)) >= SLEEP_SLACK
    }
}

/// `$XDG_RUNTIME_DIR/mandara/lock-grace`: exists while the running locker
/// may still unlock without a password.
fn permit() -> PathBuf {
    super::locked_marker().with_file_name("lock-grace")
}

/// Exists while a locker is unlocking, and names it from the start: it
/// writes its pid in its permit and renames that to this, or puts one in
/// place when the password was right.
fn claimed(permit: &Path) -> PathBuf {
    permit.with_extension("claimed")
}

/// Shell: lets the locker `command` starts use a grace of `length`. Without
/// a permit on disk the locker asks for the password right away.
pub fn grant(command: &mut std::process::Command, length: Duration) {
    let permit = permit();
    let written = permit.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&permit, ""));
    match written {
        Ok(()) => {
            command.env(ENV, env_value(length, Reading::now()));
        }
        Err(err) => tracing::warn!("lock screen: no grace period ({}: {err})", permit.display()),
    }
}

fn env_value(length: Duration, granted: Reading) -> String {
    format!("{} {} {}", length.as_millis(), granted.awake.as_millis(), granted.total.as_millis())
}

/// From now on the running locker, if any, needs the password. Returns
/// whether that is too late: it is unlocking.
pub fn revoke() -> bool {
    revoke_at(&permit(), super::adopt::is_running_locker)
}

fn revoke_at(permit: &Path, alive: impl Fn(u32) -> bool) -> bool {
    match std::fs::remove_file(permit) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => tracing::error!("lock screen: the grace period could not be ended ({}: {err})", permit.display()),
    }
    claim_stands(&claimed(permit), alive)
}

/// Whether the claim at `path` is a locker's that is still running (`alive`).
/// Only the shell removes a claim, so one is left behind by a locker the
/// shell didn't start (`mandara lock` run by hand or by an idle daemon), and
/// it must not count for the next locker. An empty one comes from a locker
/// of an older version, which wrote its pid after the rename.
fn claim_stands(path: &Path, alive: impl Fn(u32) -> bool) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| {
        let text = text.trim();
        text.is_empty() || text.parse().is_ok_and(&alive)
    })
}

/// The running locker that claimed its grace and is unlocking, once its pid
/// is written in the claim.
pub fn claimant() -> Option<u32> {
    claim_pid().filter(|pid| super::adopt::is_running_locker(*pid))
}

/// The pid written in the claim, whether or not it still runs: for a pid
/// already known to be a locker.
pub fn claim_pid() -> Option<u32> {
    std::fs::read_to_string(claimed(&permit())).ok()?.trim().parse().ok()
}

/// Writes this process's pid as the claim at `path`, whole: it is written
/// beside it and renamed into place.
fn write_claim(path: &Path) {
    let pid = std::process::id().to_string();
    let part = path.with_extension(format!("part-{pid}"));
    if std::fs::write(&part, &pid).and_then(|()| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(part);
    }
}

/// Shell: no locker with a grace is running any more.
pub fn clear() {
    let permit = permit();
    let _ = std::fs::remove_file(claimed(&permit));
    let _ = std::fs::remove_file(permit);
}

/// Locker: the password was right and the unlock is on its way, so a lock
/// asked for from now on has to come after it.
pub fn unlocking() {
    write_claim(&claimed(&permit()));
}

/// Whether this process is a locker that was started with a grace period.
pub fn given() -> bool {
    std::env::var_os(ENV).is_some()
}

/// Locker: the grace period it was started with.
#[derive(Debug)]
pub struct Grace {
    length: Duration,
    permit: PathBuf,
    /// When the shell granted it: sleep counts from here, as the machine can
    /// sleep while the locker is still starting.
    granted: Reading,
    /// When the lock was confirmed: the length counts from here.
    since: Option<Reading>,
}

impl Grace {
    pub fn from_env() -> Option<Self> {
        Self::parse(&std::env::var(ENV).ok()?)
    }

    fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split(' ').map(|ms| ms.parse().ok().map(Duration::from_millis));
        let (length, awake, total) = (parts.next()??, parts.next()??, parts.next()??);
        (!length.is_zero()).then(|| Self { length, permit: permit(), granted: Reading { awake, total }, since: None })
    }

    /// The compositor confirmed the lock: the period starts.
    pub fn start(&mut self) {
        self.since = Some(Reading::now());
    }

    /// Whether input unlocks without a password now.
    pub fn holds(&self) -> bool {
        self.holds_at(Reading::now())
    }

    fn holds_at(&self, now: Reading) -> bool {
        self.since.is_some_and(|since| now.since(since) < self.length) && !now.slept_since(self.granted) && self.permit.exists()
    }

    /// Uses the grace up, right before unlocking with it. `false` when it
    /// has ended since the input that used it: then the password is needed.
    pub fn claim(self) -> bool {
        self.claim_at(Reading::now())
    }

    fn claim_at(self, now: Reading) -> bool {
        use std::io::Write as _;
        if now.slept_since(self.granted) {
            return false;
        }
        // Its pid goes in first, so the claim names its locker from the moment
        // it exists. Never created here: a permit the shell removed stays so.
        let named = std::fs::OpenOptions::new().write(true).truncate(true).open(&self.permit).and_then(|mut f| f.write_all(std::process::id().to_string().as_bytes()));
        named.is_ok() && std::fs::rename(&self.permit, claimed(&self.permit)).is_ok()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const LENGTH: Duration = Duration::from_secs(30);

    /// A started grace period of 30 s with its permit in `dir`.
    pub fn started(dir: &std::path::Path) -> Grace {
        let permit = dir.join("lock-grace");
        std::fs::write(&permit, "").unwrap();
        let now = Reading::now();
        Grace { length: LENGTH, permit, granted: now, since: Some(now) }
    }

    fn after(grace: &Grace, awake: Duration, asleep: Duration) -> Reading {
        let since = grace.since.unwrap();
        Reading { awake: since.awake + awake, total: since.total + awake + asleep }
    }

    #[test]
    fn holds_for_its_length_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut grace = started(dir.path());
        assert!(grace.holds());
        assert!(grace.holds_at(after(&grace, LENGTH / 2, Duration::ZERO)));
        assert!(!grace.holds_at(after(&grace, LENGTH, Duration::ZERO)));
        grace.since = None;
        assert!(!grace.holds(), "not before the lock is confirmed");
    }

    /// `Instant` stands still while the machine sleeps: a lock one second
    /// before a night of sleep was still inside its grace in the morning.
    #[test]
    fn sleeping_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let grace = started(dir.path());
        let second = Duration::from_secs(1);
        assert!(!grace.holds_at(after(&grace, second, Duration::from_secs(8 * 60 * 60))));
        assert!(!grace.holds_at(after(&grace, second, second)), "even a nap shorter than the grace");
        assert!(grace.holds_at(after(&grace, second, Duration::ZERO)));
        let night = after(&grace, second, Duration::from_secs(8 * 60 * 60));
        assert!(!grace.claim_at(night), "between the input and the unlock");

        let mut grace = started(dir.path());
        grace.since = Some(after(&grace, second, Duration::from_secs(8 * 60 * 60)));
        assert!(!grace.holds_at(grace.since.unwrap()), "while the locker was starting");
    }

    #[test]
    fn the_shell_can_end_it() {
        let dir = tempfile::tempdir().unwrap();
        let grace = started(dir.path());
        assert!(!revoke_at(&grace.permit, |_| true));
        assert!(!grace.holds());
        assert!(!grace.claim());
    }

    /// Either the request or the unlock comes first, and the shell knows.
    #[test]
    fn a_request_after_the_claim_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let grace = started(dir.path());
        let permit = grace.permit.clone();
        assert!(grace.claim());
        assert!(revoke_at(&permit, |_| true));
        // The password was right while the permit was still there.
        std::fs::write(&permit, "").unwrap();
        assert!(revoke_at(&permit, |_| true) && !permit.exists());
    }

    /// A claim left by a locker that is gone (one the shell didn't start, so
    /// nobody removed it) doesn't make the next lock request wait for an unlock.
    #[test]
    fn a_claim_counts_only_while_its_locker_runs() {
        let dir = tempfile::tempdir().unwrap();
        let grace = started(dir.path());
        let permit = grace.permit.clone();
        assert!(grace.claim());
        let me = std::process::id();
        assert_eq!(std::fs::read_to_string(claimed(&permit)).unwrap(), me.to_string(), "it names its locker");
        assert!(revoke_at(&permit, |pid| pid == me));
        assert!(!revoke_at(&permit, |_| false), "that locker is gone");
        std::fs::write(claimed(&permit), "").unwrap();
        assert!(revoke_at(&permit, |_| false), "an older locker's, before its pid");
        std::fs::write(claimed(&permit), "not a pid").unwrap();
        assert!(!revoke_at(&permit, |_| true));
    }

    /// A restart of the shell may come at any moment of a claim: it never
    /// finds one that doesn't name its locker. And a claim never brings back
    /// a permit the shell removed.
    #[test]
    fn a_claim_names_its_locker_from_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let grace = started(dir.path());
        let permit = grace.permit.clone();
        std::fs::remove_file(&permit).unwrap();
        assert!(!grace.claim());
        assert!(!permit.exists() && !claimed(&permit).exists());
        write_claim(&claimed(&permit));
        assert_eq!(std::fs::read_to_string(claimed(&permit)).unwrap(), std::process::id().to_string());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing is left beside it");
    }

    #[test]
    fn the_locker_reads_what_the_shell_grants() {
        let granted = Reading { awake: Duration::from_secs(5), total: Duration::from_secs(9) };
        let grace = Grace::parse(&env_value(LENGTH, granted)).unwrap();
        assert_eq!((grace.length, grace.granted), (LENGTH, granted));
        assert!(Grace::parse("0 5000 9000").is_none() && Grace::parse("30000").is_none() && Grace::parse("").is_none());
    }
}
