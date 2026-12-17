//! The life of the equalizer's `pipewire -c` process: at most one at a
//! time, started from a plan (target device + config text), restarted when
//! the device changes, retried with a growing delay when it dies, given up
//! after a few quick deaths, and stopped (with its files removed) when the
//! equalizer goes off.
//!
//! The process itself comes from a [`Spawner`], so this logic is tested
//! without PipeWire. The real one ([`super::process::Real`]) asks the
//! kernel to end the child when the thread that started it ends
//! (`PR_SET_PDEATHSIG` on Linux, `PROC_PDEATHSIG_CTL` on FreeBSD), so it
//! never outlives the shell.
//!
//! Files, in `$XDG_RUNTIME_DIR/mandara/`: `equalizer.conf` (the config),
//! `equalizer.state` (the child's pid and the output to give back the
//! default to) and `equalizer.log` (the child's errors). Any of them left
//! from a crash is cleaned up by [`Supervisor::clean_stale`].

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// First retry delay after the process died; doubles each time.
pub const RETRY_FIRST: Duration = Duration::from_secs(1);
/// Longest retry delay.
pub const RETRY_MAX: Duration = Duration::from_secs(16);
/// Deaths in a row before giving up.
pub const MAX_FAILURES: u32 = 5;
/// A process that ran this long counts as healthy: its death starts the
/// count over.
pub const STABLE_AFTER: Duration = Duration::from_secs(60);
/// How long a stopping process gets before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(2);
/// The tail of the log kept for messages, bytes.
pub const LOG_TAIL: usize = 600;

/// A running child process.
pub trait Child {
    fn id(&self) -> u32;
    /// `Some(reason)` once it has exited.
    fn try_wait(&mut self) -> Option<String>;
    /// Ends it (politely, then by force after `grace`) and reaps it.
    fn terminate(&mut self, grace: Duration);
}

/// Starts equalizer processes.
pub trait Spawner {
    type Child: Child;
    /// Starts `program -c conf`, its errors going to `log`.
    fn spawn(&mut self, program: &Path, conf: &Path, log: &Path) -> io::Result<Self::Child>;
    /// Whether `pid` is still an equalizer started with `conf` (a crash
    /// left it behind).
    fn is_ours(&self, pid: u32, conf: &Path) -> bool;
    /// Ends the stale process `pid`.
    fn kill(&self, pid: u32);
}

/// Where the supervisor keeps its files.
#[derive(Clone, Debug, PartialEq)]
pub struct Files {
    pub conf: PathBuf,
    pub state: PathBuf,
    pub log: PathBuf,
}

impl Files {
    pub fn in_dir(dir: &Path) -> Self {
        Self { conf: dir.join("equalizer.conf"), state: dir.join("equalizer.state"), log: dir.join("equalizer.log") }
    }

    /// `$XDG_RUNTIME_DIR/mandara/` (the cache folder without a runtime dir).
    pub fn runtime() -> Self {
        let base = dirs::runtime_dir().map(|d| d.join("mandara")).unwrap_or_else(|| mandara_config::paths::cache_dir().join("runtime"));
        Self::in_dir(&base)
    }

    fn remove_all(&self) {
        for f in [&self.conf, &self.state, &self.log] {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// `equalizer.state`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub pid: Option<u32>,
    /// The output that was (and should again be) the default.
    pub restore: Option<String>,
}

impl State {
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }
}

/// Writes `text` to `path` through a temporary file, so a reader never sees
/// half of it; the folder is created private to you.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// What the supervisor should run.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// Changing it restarts the process (the output device).
    pub key: String,
    /// The config text; a change with the same key is applied live.
    pub conf: String,
}

/// What happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Started(u32),
    Stopped,
    /// It died; retried after the delay.
    Died { reason: String, retry_in: Duration },
    /// It died too often; no more retries until the plan changes.
    GaveUp(String),
    /// It couldn't be started at all.
    SpawnFailed(String),
}

/// How [`Supervisor::apply`] took a plan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Applied {
    /// Nothing to do.
    #[default]
    Same,
    /// Same device, new values: set them on the running process.
    Live,
    /// The process was (re)started or stopped.
    Restarted,
    /// Waiting for a retry, or given up.
    Waiting,
}

struct Running<C> {
    child: C,
    key: String,
    started: Instant,
}

pub struct Supervisor<S: Spawner> {
    spawner: S,
    files: Files,
    program: PathBuf,
    plan: Option<Plan>,
    running: Option<Running<S::Child>>,
    failures: u32,
    retry_at: Option<Instant>,
    gave_up: Option<String>,
    restore: Option<String>,
}

impl<S: Spawner> Supervisor<S> {
    pub fn new(spawner: S, files: Files, program: PathBuf) -> Self {
        Self { spawner, files, program, plan: None, running: None, failures: 0, retry_at: None, gave_up: None, restore: None }
    }

    /// Ends what a crashed shell left: its equalizer process (only if it
    /// is still ours) and its files. Returns the output that was the
    /// default before the equalizer took over, to give it back.
    pub fn clean_stale(&mut self) -> Option<String> {
        let state = State::load(&self.files.state);
        if let Some(pid) = state.as_ref().and_then(|s| s.pid)
            && self.running.as_ref().is_none_or(|r| r.child.id() != pid)
            && self.spawner.is_ours(pid, &self.files.conf)
        {
            tracing::info!("equalizer: ending process {pid} left from an earlier run");
            self.spawner.kill(pid);
        }
        if self.running.is_none() {
            self.files.remove_all();
        }
        state.and_then(|s| s.restore)
    }

    pub fn running_pid(&self) -> Option<u32> {
        self.running.as_ref().map(|r| r.child.id())
    }

    pub fn gave_up(&self) -> Option<&str> {
        self.gave_up.as_deref()
    }

    pub fn retrying(&self) -> bool {
        self.retry_at.is_some()
    }

    pub fn files(&self) -> &Files {
        &self.files
    }

    /// Remembers the output to give the default back to (kept in the state
    /// file, so it survives a crash).
    pub fn set_restore(&mut self, restore: Option<String>) {
        if self.restore != restore {
            self.restore = restore;
            self.save_state();
        }
    }

    pub fn restore(&self) -> Option<&str> {
        self.restore.as_deref()
    }

    fn save_state(&self) {
        if self.running.is_none() && self.restore.is_none() {
            let _ = std::fs::remove_file(&self.files.state);
            return;
        }
        let state = State { pid: self.running_pid(), restore: self.restore.clone() };
        if let Ok(text) = serde_json::to_string(&state)
            && let Err(e) = write_atomic(&self.files.state, &text)
        {
            tracing::warn!("equalizer: {}: {e}", self.files.state.display());
        }
    }

    /// Runs `plan` (`None`: nothing). A new device restarts the process; new
    /// values for the same device are written and reported as
    /// [`Applied::Live`] for the caller to set on the running process.
    pub fn apply(&mut self, plan: Option<Plan>, now: Instant, events: &mut Vec<Event>) -> Applied {
        let Some(plan) = plan else {
            let had = self.running.is_some() || self.plan.is_some();
            self.plan = None;
            self.retry_at = None;
            self.gave_up = None;
            self.failures = 0;
            self.stop_child(events);
            let _ = std::fs::remove_file(&self.files.conf);
            return if had { Applied::Restarted } else { Applied::Same };
        };
        if self.plan.as_ref() == Some(&plan) {
            return if self.running.is_some() { Applied::Same } else { self.start_when_due(now, events) };
        }
        // Something you changed: a fresh start for retries.
        self.gave_up = None;
        self.failures = 0;
        self.retry_at = None;
        let same_device = self.running.as_ref().is_some_and(|r| r.key == plan.key);
        self.plan = Some(plan);
        if same_device {
            self.write_conf();
            return Applied::Live;
        }
        self.stop_child(events);
        self.start(now, events)
    }

    /// Starts over with the current plan (a live change didn't take).
    pub fn restart(&mut self, now: Instant, events: &mut Vec<Event>) -> Applied {
        self.stop_child(events);
        self.retry_at = None;
        self.start(now, events)
    }

    /// Notices a death and starts a due retry.
    pub fn tick(&mut self, now: Instant, events: &mut Vec<Event>) {
        if let Some(r) = self.running.as_mut()
            && let Some(reason) = r.child.try_wait()
        {
            let ran = now.saturating_duration_since(r.started);
            self.running = None;
            self.save_state();
            self.died(now, ran, reason, events);
            return;
        }
        if self.running.is_none() && self.plan.is_some() && self.gave_up.is_none() {
            self.start_when_due(now, events);
        }
    }

    /// Ends a process that runs but doesn't work (its sink never showed
    /// up), counted like a death.
    pub fn fail(&mut self, now: Instant, reason: String, events: &mut Vec<Event>) {
        let Some(mut r) = self.running.take() else { return };
        r.child.terminate(STOP_GRACE);
        self.save_state();
        self.died(now, now.saturating_duration_since(r.started), reason, events);
    }

    /// When the running process started.
    pub fn running_since(&self) -> Option<Instant> {
        self.running.as_ref().map(|r| r.started)
    }

    /// Tries again at once, whatever failed before (back from sleep).
    pub fn retry_now(&mut self) {
        self.gave_up = None;
        self.failures = 0;
        self.retry_at = None;
    }

    fn died(&mut self, now: Instant, ran: Duration, reason: String, events: &mut Vec<Event>) {
        if ran >= STABLE_AFTER {
            self.failures = 0;
        }
        self.failures += 1;
        let reason = match self.log_tail() {
            Some(tail) => format!("{reason}: {tail}"),
            None => reason,
        };
        if self.failures >= MAX_FAILURES {
            tracing::warn!("equalizer: giving up after {} failures: {reason}", self.failures);
            self.retry_at = None;
            self.gave_up = Some(reason.clone());
            events.push(Event::GaveUp(reason));
        } else {
            let retry_in = retry_delay(self.failures);
            tracing::warn!("equalizer: process ended ({reason}); retrying in {retry_in:?}");
            self.retry_at = Some(now + retry_in);
            events.push(Event::Died { reason, retry_in });
        }
    }

    /// When the next retry is due.
    pub fn retry_at(&self) -> Option<Instant> {
        self.retry_at
    }

    /// Stops everything and removes the files (the equalizer is off).
    pub fn stop(&mut self, events: &mut Vec<Event>) {
        self.plan = None;
        self.retry_at = None;
        self.stop_child(events);
        self.restore = None;
        self.files.remove_all();
    }

    fn start_when_due(&mut self, now: Instant, events: &mut Vec<Event>) -> Applied {
        if self.gave_up.is_some() || self.retry_at.is_some_and(|at| now < at) {
            return Applied::Waiting;
        }
        self.retry_at = None;
        self.start(now, events)
    }

    fn write_conf(&self) -> bool {
        let Some(plan) = &self.plan else { return false };
        match write_atomic(&self.files.conf, &plan.conf) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("equalizer: writing {}: {e}", self.files.conf.display());
                false
            }
        }
    }

    fn start(&mut self, now: Instant, events: &mut Vec<Event>) -> Applied {
        // Never two: whatever runs ends first.
        self.stop_child(events);
        let Some(key) = self.plan.as_ref().map(|p| p.key.clone()) else { return Applied::Same };
        if !self.write_conf() {
            events.push(Event::SpawnFailed(format!("can't write {}", self.files.conf.display())));
            return Applied::Waiting;
        }
        let _ = std::fs::remove_file(&self.files.log);
        match self.spawner.spawn(&self.program, &self.files.conf, &self.files.log) {
            Ok(child) => {
                let pid = child.id();
                self.running = Some(Running { child, key, started: now });
                self.save_state();
                events.push(Event::Started(pid));
                Applied::Restarted
            }
            Err(e) => {
                let reason = e.to_string();
                tracing::warn!("equalizer: can't start {}: {reason}", self.program.display());
                self.gave_up = Some(reason.clone());
                events.push(Event::SpawnFailed(reason));
                Applied::Waiting
            }
        }
    }

    fn stop_child(&mut self, events: &mut Vec<Event>) {
        if let Some(mut r) = self.running.take() {
            r.child.terminate(STOP_GRACE);
            self.save_state();
            events.push(Event::Stopped);
        }
    }

    /// The last line or so of the child's errors.
    fn log_tail(&self) -> Option<String> {
        let text = std::fs::read(&self.files.log).ok()?;
        let tail = &text[text.len().saturating_sub(LOG_TAIL)..];
        let text = String::from_utf8_lossy(tail);
        text.lines().rev().map(str::trim).find(|l| !l.is_empty()).map(str::to_string)
    }
}

/// The delay before retry number `failures` (1-based).
pub fn retry_delay(failures: u32) -> Duration {
    RETRY_FIRST.saturating_mul(1 << failures.saturating_sub(1).min(8)).min(RETRY_MAX)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    pub(crate) struct Log {
        pub spawned: Vec<u32>,
        pub terminated: Vec<u32>,
        pub killed: Vec<u32>,
        /// Pids that will report an exit at the next check.
        pub dying: Vec<u32>,
        pub fail_spawn: bool,
        /// Stale pids that still look like ours.
        pub ours: Vec<u32>,
        next: u32,
    }

    impl Log {
        pub fn alive(&self) -> usize {
            self.spawned.iter().filter(|p| !self.terminated.contains(p) && !self.exited(**p)).count()
        }
        fn exited(&self, _pid: u32) -> bool {
            false
        }
    }

    pub(crate) struct Fake(pub Rc<RefCell<Log>>);
    pub(crate) struct FakeChild(u32, Rc<RefCell<Log>>, bool);

    impl Child for FakeChild {
        fn id(&self) -> u32 {
            self.0
        }
        fn try_wait(&mut self) -> Option<String> {
            let mut log = self.1.borrow_mut();
            let pos = log.dying.iter().position(|p| *p == self.0)?;
            log.dying.remove(pos);
            log.terminated.push(self.0);
            self.2 = true;
            Some("exit status: 1".into())
        }
        fn terminate(&mut self, _grace: Duration) {
            if !self.2 {
                self.1.borrow_mut().terminated.push(self.0);
                self.2 = true;
            }
        }
    }

    impl Spawner for Fake {
        type Child = FakeChild;
        fn spawn(&mut self, _program: &Path, conf: &Path, _log: &Path) -> io::Result<FakeChild> {
            assert!(conf.exists(), "the config is written before the process starts");
            let mut log = self.0.borrow_mut();
            if log.fail_spawn {
                return Err(io::Error::new(io::ErrorKind::NotFound, "pipewire: not found"));
            }
            log.next += 1;
            let pid = 1000 + log.next;
            log.spawned.push(pid);
            Ok(FakeChild(pid, self.0.clone(), false))
        }
        fn is_ours(&self, pid: u32, _conf: &Path) -> bool {
            self.0.borrow().ours.contains(&pid)
        }
        fn kill(&self, pid: u32) {
            self.0.borrow_mut().killed.push(pid);
        }
    }

    pub(crate) fn supervisor(dir: &Path) -> (Supervisor<Fake>, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log::default()));
        (Supervisor::new(Fake(log.clone()), Files::in_dir(dir), PathBuf::from("/usr/bin/pipewire")), log)
    }

    fn plan(key: &str, conf: &str) -> Option<Plan> {
        Some(Plan { key: key.into(), conf: conf.into() })
    }

    #[test]
    fn starts_restarts_on_a_new_device_and_stops_when_off() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, log) = supervisor(dir.path());
        let (now, mut ev) = (Instant::now(), Vec::new());
        assert_eq!(s.apply(plan("speakers", "a"), now, &mut ev), Applied::Restarted);
        assert_eq!(ev, vec![Event::Started(1001)]);
        assert_eq!(std::fs::read_to_string(&s.files().conf).unwrap(), "a");
        assert_eq!(State::load(&s.files().state).unwrap().pid, Some(1001));
        ev.clear();
        assert_eq!(s.apply(plan("speakers", "a"), now, &mut ev), Applied::Same);
        assert_eq!(s.apply(plan("speakers", "b"), now, &mut ev), Applied::Live, "new gains, same device: no restart");
        assert_eq!(std::fs::read_to_string(&s.files().conf).unwrap(), "b", "the file follows, for a later restart");
        assert!(ev.is_empty());
        assert_eq!(s.apply(plan("headphones", "c"), now, &mut ev), Applied::Restarted);
        assert_eq!(ev, vec![Event::Stopped, Event::Started(1002)]);
        assert_eq!(log.borrow().alive(), 1, "never two processes");
        ev.clear();
        assert_eq!(s.apply(None, now, &mut ev), Applied::Restarted);
        assert_eq!(ev, vec![Event::Stopped]);
        assert_eq!(log.borrow().alive(), 0);
        assert!(!s.files().conf.exists() && !s.files().state.exists(), "off leaves no files");
        assert_eq!(s.apply(None, now, &mut ev), Applied::Same);
    }

    #[test]
    fn a_dying_process_is_retried_with_backoff_then_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, log) = supervisor(dir.path());
        let mut now = Instant::now();
        let mut ev = Vec::new();
        s.apply(plan("speakers", "a"), now, &mut ev);
        std::fs::write(&s.files().log, "noise\n[E] could not load mandatory module \"libpipewire-module-filter-chain\"\n").unwrap();
        for attempt in 1..MAX_FAILURES {
            ev.clear();
            let pid = s.running_pid().unwrap();
            log.borrow_mut().dying.push(pid);
            s.tick(now, &mut ev);
            let delay = retry_delay(attempt);
            assert!(matches!(&ev[..], [Event::Died { reason, retry_in }] if *retry_in == delay && reason.contains("filter-chain")), "{ev:?}");
            ev.clear();
            s.tick(now + delay / 2, &mut ev);
            assert!(ev.is_empty() && s.running_pid().is_none(), "not before the delay");
            now += delay;
            s.tick(now, &mut ev);
            assert!(matches!(ev[..], [Event::Started(_)]), "retried: {ev:?}");
            assert_eq!(log.borrow().alive(), 1);
            // Its log goes with the old process.
            std::fs::write(&s.files().log, "again filter-chain\n").unwrap();
        }
        ev.clear();
        log.borrow_mut().dying.push(s.running_pid().unwrap());
        s.tick(now, &mut ev);
        assert!(matches!(&ev[..], [Event::GaveUp(_)]), "{ev:?}");
        ev.clear();
        s.tick(now + RETRY_MAX * 4, &mut ev);
        assert!(ev.is_empty() && s.gave_up().is_some(), "given up stays given up");
        assert_eq!(s.apply(plan("speakers", "a"), now, &mut ev), Applied::Waiting, "the same plan doesn't retry");
        assert_eq!(s.apply(plan("speakers", "b"), now, &mut ev), Applied::Restarted, "a new choice tries again");
        assert_eq!(retry_delay(1), RETRY_FIRST);
        assert_eq!(retry_delay(2), RETRY_FIRST * 2);
        assert_eq!(retry_delay(30), RETRY_MAX);
    }

    #[test]
    fn a_long_healthy_run_resets_the_count() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, log) = supervisor(dir.path());
        let mut now = Instant::now();
        let mut ev = Vec::new();
        s.apply(plan("speakers", "a"), now, &mut ev);
        for _ in 0..MAX_FAILURES * 2 {
            now += STABLE_AFTER;
            log.borrow_mut().dying.push(s.running_pid().unwrap());
            ev.clear();
            s.tick(now, &mut ev);
            assert!(matches!(ev[..], [Event::Died { retry_in, .. }] if retry_in == RETRY_FIRST), "{ev:?}");
            now += RETRY_FIRST;
            s.tick(now, &mut ev);
        }
    }

    #[test]
    fn a_missing_program_fails_once_without_spinning() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, log) = supervisor(dir.path());
        log.borrow_mut().fail_spawn = true;
        let mut ev = Vec::new();
        let now = Instant::now();
        assert_eq!(s.apply(plan("speakers", "a"), now, &mut ev), Applied::Waiting);
        assert!(matches!(&ev[..], [Event::SpawnFailed(r)] if r.contains("not found")));
        ev.clear();
        s.tick(now + RETRY_MAX, &mut ev);
        assert!(ev.is_empty(), "no retry loop");
    }

    #[test]
    fn stale_processes_and_files_from_a_crash_are_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, log) = supervisor(dir.path());
        let files = s.files().clone();
        write_atomic(&files.conf, "old").unwrap();
        std::fs::write(&files.log, "old").unwrap();
        write_atomic(&files.state, r#"{"pid":4242,"restore":"alsa_output.speakers"}"#).unwrap();
        log.borrow_mut().ours.push(4242);
        assert_eq!(s.clean_stale().as_deref(), Some("alsa_output.speakers"));
        assert_eq!(log.borrow().killed, vec![4242]);
        assert!(!files.conf.exists() && !files.state.exists() && !files.log.exists());
        // A pid that is someone else's now is left alone.
        write_atomic(&files.state, r#"{"pid":77,"restore":null}"#).unwrap();
        assert_eq!(s.clean_stale(), None);
        assert_eq!(log.borrow().killed, vec![4242], "pid 77 isn't an equalizer");
        assert_eq!(s.clean_stale(), None, "nothing left: nothing to do");
    }

    #[test]
    fn the_restore_target_survives_in_the_state_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, _log) = supervisor(dir.path());
        let mut ev = Vec::new();
        s.apply(plan("speakers", "a"), Instant::now(), &mut ev);
        s.set_restore(Some("speakers".into()));
        assert_eq!(State::load(&s.files().state), Some(State { pid: Some(1001), restore: Some("speakers".into()) }));
        s.stop(&mut ev);
        assert!(!s.files().state.exists());
    }
}
