//! The restart supervisor: `mandara` with no subcommand.
//!
//! It runs `mandara run` as a child and brings it back when it dies, and
//! also when it stops answering: a watchdog probes the shell's IPC socket
//! (the probe is answered by the shell's UI thread, see
//! [`ipc::WATCHDOG_COMMAND`]) and kills a shell that misses several probes in
//! a row, which then restarts like any other crash. Shutdown asks the shell to
//! stop with `SIGTERM` and kills it if it has not exited within
//! [`SHUTDOWN_GRACE`]. Once the shell has stopped for good, the supervisor
//! removes the desktop colors file it left (see [`tidy_after`]).

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use mandara_config::{ConfigStore, paths};
use mandara_theme::desktop_colors;

use crate::ipc;

/// Exit code a shell uses to ask its supervisor for an immediate restart.
pub const RESTART_CODE: i32 = 75;
/// Exit code of a `mandara run` that could not be the session's shell
/// ([`NotTheInstance`]): another instance holds the IPC socket, or there is
/// no Wayland session. Such a shell wrote nothing; nothing else in Mandara
/// exits with this code.
pub const NOT_THE_INSTANCE_CODE: i32 = 76;

/// Why a starting `mandara run` cannot be the session's shell. It exits
/// with [`NOT_THE_INSTANCE_CODE`] (see [`exit_code_for`]).
#[derive(Debug)]
pub enum NotTheInstance {
    /// Another instance answers on this IPC socket.
    AnotherInstance(std::path::PathBuf),
    /// `WAYLAND_DISPLAY` is not set.
    NoWaylandSession,
}

impl std::fmt::Display for NotTheInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AnotherInstance(socket) => write!(f, "another Mandara instance is already running ({})", socket.display()),
            Self::NoWaylandSession => f.write_str("Mandara Shell requires a Wayland session (WAYLAND_DISPLAY is not set)"),
        }
    }
}

impl std::error::Error for NotTheInstance {}

/// The exit code `mandara run` ends with for `error`: [`NOT_THE_INSTANCE_CODE`]
/// when it could not be the session's shell, `None` (the usual failure)
/// otherwise.
pub fn exit_code_for(error: &anyhow::Error) -> Option<i32> {
    error.downcast_ref::<NotTheInstance>().map(|_| NOT_THE_INSTANCE_CODE)
}
/// Crashes are counted over this window…
const CRASH_WINDOW: Duration = Duration::from_secs(60);
/// …and supervision gives up after more than this many in it.
const MAX_CRASHES: usize = 6;
/// Restart delay after the first crash; it doubles with each further one…
const BACKOFF_FIRST: Duration = Duration::from_millis(250);
/// …up to this.
const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// Restarts the shell asked for itself (`mandara msg restart`) that come back
/// at once; further ones inside [`CRASH_WINDOW`] are slowed down like crashes,
/// so a shell that exits with [`RESTART_CODE`] on every start cannot spin.
const FREE_RESTARTS: usize = 2;
/// How often the running shell is probed.
const PROBE_INTERVAL: Duration = Duration::from_secs(5);
/// How long one probe may take before it counts as unanswered.
const PROBE_TIMEOUT: Duration = Duration::from_secs(6);
/// Consecutive unanswered probes after which the shell is killed.
const MAX_MISSES: u32 = 3;
/// A shell that has not answered yet gets this long to start before its
/// silence counts.
const STARTUP_GRACE: Duration = Duration::from_secs(90);
/// After `SIGTERM`, a shell that is still running is killed after this many
/// seconds.
const SHUTDOWN_GRACE: libc::c_uint = 8;

/// What one probe of the shell found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    /// The shell replied (a refusal counts).
    Answered,
    /// No reply in time, or nobody listening.
    Silent,
}

/// What the watchdog makes of the latest probe.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// Healthy, or still starting.
    Alive,
    /// This many probes in a row have gone unanswered.
    Missed(u32),
    /// Too many in a row: kill the shell.
    Hung,
}

/// Counts unanswered probes of one shell run.
struct Watchdog {
    started: Instant,
    /// Whether the shell has answered at least once: from then on its
    /// silence counts at once.
    answered: bool,
    misses: u32,
}

impl Watchdog {
    fn new(started: Instant) -> Self {
        Self { started, answered: false, misses: 0 }
    }

    fn observe(&mut self, probe: Probe, now: Instant) -> Verdict {
        match probe {
            Probe::Answered => {
                self.answered = true;
                self.misses = 0;
                Verdict::Alive
            }
            // Starting up (the UI thread is not running yet): not a hang.
            Probe::Silent if !self.answered && now.duration_since(self.started) < STARTUP_GRACE => Verdict::Alive,
            Probe::Silent => {
                self.misses += 1;
                if self.misses >= MAX_MISSES { Verdict::Hung } else { Verdict::Missed(self.misses) }
            }
        }
    }

    /// Starts counting again (the shell was left running).
    fn forgive(&mut self) {
        self.misses = 0;
    }
}

/// Runs the probes off the supervisor's thread: connecting to a socket whose
/// owner has stopped accepting can block, and the supervisor must still get
/// to kill that shell. A probe that has not finished is waited for again
/// instead of starting another thread beside it.
#[derive(Default)]
struct Prober {
    pending: Option<mpsc::Receiver<Probe>>,
}

impl Prober {
    fn probe(&mut self, timeout: Duration, run: impl FnOnce() -> Probe + Send + 'static) -> Probe {
        let rx = match self.pending.take() {
            Some(rx) => rx,
            None => {
                let (tx, rx) = mpsc::channel();
                let spawned = std::thread::Builder::new().name("mandara-watchdog-probe".into()).spawn(move || {
                    let _ = tx.send(run());
                });
                if let Err(err) = spawned {
                    tracing::warn!("watchdog: could not start a probe thread: {err}");
                    return Probe::Silent;
                }
                rx
            }
        };
        match rx.recv_timeout(timeout) {
            Ok(probe) => probe,
            Err(RecvTimeoutError::Timeout) => {
                self.pending = Some(rx);
                Probe::Silent
            }
            Err(RecvTimeoutError::Disconnected) => Probe::Silent,
        }
    }
}

/// One probe over the IPC socket.
fn probe_socket(socket: &std::path::Path) -> Probe {
    probe_of(ipc::send(socket, &[ipc::WATCHDOG_COMMAND.to_string()]))
}

/// Any reply proves the shell's IPC thread is alive, including a refusal
/// ("too busy", "too many requests"): a shell saturated with other clients
/// must not be killed. Only a timeout or a failed connection is a miss.
fn probe_of<E>(reply: Result<ipc::WireResponse, E>) -> Probe {
    if reply.is_ok() { Probe::Answered } else { Probe::Silent }
}

/// How long to wait before the next start, or that supervision gives up.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Restart(Duration),
    /// Crashes in the window.
    GiveUp(usize),
}

/// Remembers recent crashes and restart requests.
#[derive(Default)]
struct Restarts {
    crashes: Vec<Instant>,
    requested: Vec<Instant>,
}

fn backoff(doublings: usize) -> Duration {
    let doublings = u32::try_from(doublings).unwrap_or(u32::MAX);
    BACKOFF_FIRST.saturating_mul(2u32.saturating_pow(doublings)).min(BACKOFF_MAX)
}

fn record(events: &mut Vec<Instant>, now: Instant) -> usize {
    events.retain(|t| now.duration_since(*t) < CRASH_WINDOW);
    events.push(now);
    events.len()
}

impl Restarts {
    /// The shell crashed (or was killed as unresponsive).
    fn crashed(&mut self, now: Instant) -> Next {
        let count = record(&mut self.crashes, now);
        if count > MAX_CRASHES { Next::GiveUp(count) } else { Next::Restart(backoff(count - 1)) }
    }

    /// The shell asked to be restarted: immediately at first, then slowed
    /// down; it never gives up, since a person can legitimately restart often.
    fn requested(&mut self, now: Instant) -> Duration {
        let count = record(&mut self.requested, now);
        if count <= FREE_RESTARTS { Duration::ZERO } else { backoff(count - FREE_RESTARTS - 1) }
    }
}

/// Sleeps for `duration`, returning early when `stop` is set by a signal
/// (`nanosleep` is cut short by the signal handler).
fn sleep_unless_stopped(duration: Duration, stop: &std::sync::atomic::AtomicBool) {
    use std::sync::atomic::Ordering;
    // Avoid `libc::time_t`: deprecated on musl (width will change); cast into
    // the platform `timespec` fields (`c_long` is i64 on FreeBSD / LP64).
    let mut left = libc::timespec {
        tv_sec: i64::try_from(duration.as_secs()).unwrap_or(i64::MAX) as _,
        tv_nsec: duration.subsec_nanos() as libc::c_long,
    };
    while !stop.load(Ordering::SeqCst) {
        let request = left;
        // SAFETY: both pointers refer to live timespecs.
        if unsafe { libc::nanosleep(&request, &mut left) } == 0 {
            return;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return;
        }
    }
}

/// Runs `mandara run` as a child and restarts it whenever it exits
/// abnormally (panic that escaped, signal, GPU loss…) or stops answering. A
/// clean exit (`mandara msg quit`) ends supervision; too many crashes in a
/// short time stop restarts so a broken build can't spin forever.
pub fn supervise() -> Result<()> {
    // Under `dwl -s mandara` the standard input is dwl's status pipe, which
    // has to be read for as long as dwl runs: here, because the shell comes
    // and goes.
    mandara_compositor::dwl::relay::claim_stdin();
    let socket = paths::ipc_socket();
    let runtime_dir = mandara_theme::desktop_colors::runtime_dir();
    let supervision = || {
        let mut ownership = Ownership::default();
        let ended = run_until_stopped(&mut ownership, runtime_dir.as_deref());
        Supervised { ended, owned: ownership.owned, left: ownership.left }
    };
    tidy_after(runtime_dir.as_deref(), supervision, || another_instance(&socket))
}

/// How supervision ended.
struct Supervised {
    ended: Result<()>,
    /// Whether one of its shells could have written the file (see
    /// [`Ownership`]).
    owned: bool,
    /// The file as its last shell left it (see [`Ownership::left`]).
    left: Option<desktop_colors::Stamp>,
}

/// Whether any shell of this supervisor ran as the session's instance: one
/// that answered the watchdog, or ended any way but with
/// [`NOT_THE_INSTANCE_CODE`] (a crash, a signal, a quit). A shell refused as
/// a second instance, or started without a Wayland session, wrote nothing.
#[derive(Debug, Default)]
struct Ownership {
    owned: bool,
    /// The file as it was the moment the last shell was reaped: the one it
    /// left, however recently it wrote it. `None` when there was none, or
    /// when that shell was refused (the file is the running instance's).
    left: Option<desktop_colors::Stamp>,
}

impl Ownership {
    fn answered(&mut self, probe: Probe) {
        self.owned |= probe == Probe::Answered;
    }

    /// A shell ended with `status`, leaving the file stamped `left`.
    fn exited(&mut self, status: std::process::ExitStatus, left: Option<desktop_colors::Stamp>) {
        let refused = status.code() == Some(NOT_THE_INSTANCE_CODE);
        self.owned |= !refused;
        self.left = if refused { None } else { left };
    }
}

/// The stamp of the file in `runtime_dir` now; `None` when there is no file
/// or it cannot be looked at (then nothing is removed).
fn left_in(runtime_dir: Option<&std::path::Path>) -> Option<desktop_colors::Stamp> {
    desktop_colors::stamp(runtime_dir?).ok().flatten()
}

/// Whether a Mandara shell answers on `socket`: the same test a starting
/// shell uses to refuse to be a second instance.
fn another_instance(socket: &std::path::Path) -> bool {
    another_instance_within(socket, INSTANCE_CHECK_TIMEOUT)
}

/// How long the check before removal waits for a connection.
const INSTANCE_CHECK_TIMEOUT: Duration = Duration::from_secs(1);

/// [`another_instance`], bounded: connecting to a socket whose owner has
/// stopped accepting can block, so the connection is tried on its own thread.
/// When it cannot tell in `timeout`, it says yes, and the file is kept.
fn another_instance_within(socket: &std::path::Path, timeout: Duration) -> bool {
    let socket = socket.to_path_buf();
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("mandara-instance-check".into()).spawn(move || {
        let _ = tx.send(std::os::unix::net::UnixStream::connect(&socket).is_ok());
    });
    if spawned.is_err() {
        return true;
    }
    rx.recv_timeout(timeout).unwrap_or(true)
}

/// Runs `supervision` to its end, then removes the desktop colors file from
/// `runtime_dir` when one of its shells could have written it (see
/// [`Supervised::owned`]), no other instance runs now (`instance_running`)
/// and the file is still the one its last shell left ([`Supervised::left`]):
/// a successor's write, even of the same bytes, is a new file and stays.
/// Supervision ends only once no shell
/// will run again, and a shell stopped with `SIGTERM` (logout,
/// `systemctl --user stop`) or killed never got to remove the file itself.
/// Between restarts the file stays: the next shell finds it in place. A
/// second supervisor whose shells were all refused leaves the running
/// instance's file alone.
fn tidy_after(runtime_dir: Option<&std::path::Path>, supervision: impl FnOnce() -> Supervised, instance_running: impl FnOnce() -> bool) -> Result<()> {
    use desktop_colors::Outcome;
    let Supervised { ended, owned, left } = supervision();
    let Some(dir) = runtime_dir else { return ended };
    if !owned {
        return ended;
    }
    if instance_running() {
        tracing::info!("another Mandara instance is running; {} stays", desktop_colors::FILE_NAME);
        return ended;
    }
    // The shell left no file of its own.
    let Some(left) = left else { return ended };
    match desktop_colors::remove_if_unchanged(dir, left) {
        Ok(Outcome::Removed) => tracing::info!("removed {} after the shell stopped", desktop_colors::FILE_NAME),
        Ok(Outcome::Kept) => tracing::info!("{} was written after the shell stopped; it stays", desktop_colors::FILE_NAME),
        Ok(_) => {}
        Err(error) => tracing::warn!("{}: {error}", dir.join(desktop_colors::FILE_NAME).display()),
    }
    ended
}

/// The restart loop of [`supervise`]: returns once no shell will run again.
/// Records in `ownership` how its shells answered and ended.
fn run_until_stopped(ownership: &mut Ownership, runtime_dir: Option<&std::path::Path>) -> Result<()> {
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    static STOP: AtomicBool = AtomicBool::new(false);
    /// The running shell's pid (0 between runs), for the signal handlers.
    static CHILD: AtomicI32 = AtomicI32::new(0);
    /// Asks the shell to stop and schedules its kill.
    fn terminate(pid: libc::pid_t) {
        // SAFETY: kill(2) and alarm(2) are async-signal-safe; the pid is our own child.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
            libc::alarm(SHUTDOWN_GRACE);
        }
    }
    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
        let pid = CHILD.load(Ordering::SeqCst);
        if pid > 0 {
            terminate(pid);
        }
    }
    extern "C" fn on_alarm(_: libc::c_int) {
        let pid = CHILD.load(Ordering::SeqCst);
        if pid > 0 {
            // SAFETY: kill(2) is async-signal-safe; the pid is our own child.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
    // SAFETY: the handlers only touch atomics and async-signal-safe calls.
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGALRM, on_alarm as *const () as libc::sighandler_t);
    }
    let exe = paths::self_exe();
    let socket = paths::ipc_socket();
    let mut restarts = Restarts::default();
    loop {
        // A stop that arrived while waiting out a delay: no new shell.
        if STOP.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("run").env("MANDARA_SUPERVISED", "1");
        // SAFETY: prctl/procctl in the forked child before exec; no allocation.
        unsafe {
            cmd.pre_exec(|| {
                // The shell dies with its supervisor.
                #[cfg(target_os = "linux")]
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                #[cfg(target_os = "freebsd")]
                {
                    let mut signal = libc::SIGTERM;
                    libc::procctl(libc::P_PID, 0, libc::PROC_PDEATHSIG_CTL, (&raw mut signal).cast());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().context("starting the shell")?;
        let started = Instant::now();
        let pid = libc::pid_t::try_from(child.id()).context("shell pid out of range")?;
        CHILD.store(pid, Ordering::SeqCst);
        // A signal that landed before the pid was published.
        if STOP.load(Ordering::SeqCst) {
            terminate(pid);
        }
        // The exit is reaped on its own thread so this one can probe the
        // shell meanwhile; nothing wakes this thread while the shell is fine
        // except the probe interval.
        let (exited_tx, exited) = mpsc::channel();
        std::thread::Builder::new()
            .name("mandara-supervisor-wait".into())
            .spawn(move || {
                let _ = exited_tx.send(child.wait());
            })
            .context("watching the shell")?;
        let mut watchdog = Watchdog::new(started);
        let mut prober = Prober::default();
        let mut killed = false;
        let status = loop {
            match exited.recv_timeout(PROBE_INTERVAL) {
                Ok(status) => break status.context("waiting for the shell")?,
                Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the thread waiting for the shell ended unexpectedly"),
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Stopping, or already killed and about to be reaped.
            if STOP.load(Ordering::SeqCst) || killed {
                continue;
            }
            let socket = socket.clone();
            let probe = prober.probe(PROBE_TIMEOUT, move || probe_socket(&socket));
            ownership.answered(probe);
            match watchdog.observe(probe, Instant::now()) {
                Verdict::Alive => {}
                Verdict::Missed(misses) => tracing::warn!("Mandara did not answer the watchdog ({misses} of {MAX_MISSES})"),
                Verdict::Hung => {
                    if ConfigStore::open_default().map(|s| s.get().general.auto_restart).unwrap_or(true) {
                        tracing::error!("Mandara stopped answering ({MAX_MISSES} watchdog probes in a row); killing it");
                        // SAFETY: plain kill(2) on our own child, which is not reaped before its exit is received.
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                        }
                        killed = true;
                    } else {
                        tracing::warn!("Mandara has stopped answering; auto-restart is off (Studio → General), so it is left running");
                        watchdog.forgive();
                    }
                }
            }
        };
        CHILD.store(0, Ordering::SeqCst);
        ownership.exited(status, left_in(runtime_dir));
        if STOP.load(Ordering::SeqCst) {
            return Ok(());
        }
        if status.success() {
            return Ok(());
        }
        // `mandara msg restart`: come back at once (a few times in a row).
        if status.code() == Some(RESTART_CODE) {
            sleep_unless_stopped(restarts.requested(Instant::now()), &STOP);
            continue;
        }
        let auto_restart = ConfigStore::open_default().map(|s| s.get().general.auto_restart).unwrap_or(true);
        if !auto_restart {
            tracing::warn!("Mandara exited abnormally; auto-restart is off (Studio → General), so it stays stopped");
            return Ok(());
        }
        let why = match (killed, status.code(), status.signal()) {
            (true, ..) => "it stopped answering".to_string(),
            (_, _, Some(sig)) => format!("signal {sig}"),
            (_, Some(code), _) => format!("exit code {code}"),
            _ => "unknown reason".into(),
        };
        match restarts.crashed(Instant::now()) {
            Next::GiveUp(crashes) => {
                tracing::error!("Mandara crashed {crashes} times in a minute ({why}); not restarting. Run `mandara run` to see the error.");
                anyhow::bail!("shell crash loop");
            }
            Next::Restart(delay) => {
                tracing::warn!("Mandara exited ({why}); restarting in {} ms", delay.as_millis());
                sleep_unless_stopped(delay, &STOP);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn at(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    #[test]
    fn a_silent_shell_is_left_alone_while_it_starts() {
        let start = Instant::now();
        let mut dog = Watchdog::new(start);
        for secs in (0..STARTUP_GRACE.as_secs()).step_by(5) {
            assert_eq!(dog.observe(Probe::Silent, at(start, secs)), Verdict::Alive);
        }
    }

    #[test]
    fn silence_after_the_grace_period_counts_even_if_it_never_answered() {
        let start = Instant::now();
        let mut dog = Watchdog::new(start);
        let late = STARTUP_GRACE.as_secs();
        assert_eq!(dog.observe(Probe::Silent, at(start, late)), Verdict::Missed(1));
        assert_eq!(dog.observe(Probe::Silent, at(start, late + 5)), Verdict::Missed(2));
        assert_eq!(dog.observe(Probe::Silent, at(start, late + 10)), Verdict::Hung);
    }

    #[test]
    fn once_it_has_answered_silence_counts_at_once_and_an_answer_resets_the_count() {
        let start = Instant::now();
        let mut dog = Watchdog::new(start);
        assert_eq!(dog.observe(Probe::Answered, at(start, 1)), Verdict::Alive);
        for round in 0..3 {
            let base = 10 + round * 100;
            assert_eq!(dog.observe(Probe::Silent, at(start, base)), Verdict::Missed(1));
            assert_eq!(dog.observe(Probe::Silent, at(start, base + 5)), Verdict::Missed(2));
            assert_eq!(dog.observe(Probe::Answered, at(start, base + 10)), Verdict::Alive);
        }
        assert_eq!(dog.observe(Probe::Silent, at(start, 500)), Verdict::Missed(1));
        assert_eq!(dog.observe(Probe::Silent, at(start, 505)), Verdict::Missed(2));
        assert_eq!(dog.observe(Probe::Silent, at(start, 510)), Verdict::Hung);
    }

    #[test]
    fn a_forgiven_shell_needs_a_full_run_of_misses_again() {
        let start = Instant::now();
        let mut dog = Watchdog::new(start);
        dog.observe(Probe::Answered, start);
        for secs in [10, 15] {
            dog.observe(Probe::Silent, at(start, secs));
        }
        assert_eq!(dog.observe(Probe::Silent, at(start, 20)), Verdict::Hung);
        dog.forgive();
        assert_eq!(dog.observe(Probe::Silent, at(start, 25)), Verdict::Missed(1));
    }

    #[test]
    fn crashes_back_off_and_give_up_after_the_cap() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        assert_eq!(restarts.crashed(at(start, 0)), Next::Restart(Duration::from_millis(250)));
        assert_eq!(restarts.crashed(at(start, 1)), Next::Restart(Duration::from_millis(500)));
        assert_eq!(restarts.crashed(at(start, 2)), Next::Restart(Duration::from_secs(1)));
        assert_eq!(restarts.crashed(at(start, 3)), Next::Restart(Duration::from_secs(2)));
        assert_eq!(restarts.crashed(at(start, 4)), Next::Restart(Duration::from_secs(4)));
        assert_eq!(restarts.crashed(at(start, 5)), Next::Restart(BACKOFF_MAX));
        assert_eq!(restarts.crashed(at(start, 6)), Next::GiveUp(MAX_CRASHES + 1));
    }

    #[test]
    fn old_crashes_leave_the_window() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        for secs in 0..MAX_CRASHES as u64 {
            restarts.crashed(at(start, secs));
        }
        let later = CRASH_WINDOW.as_secs() + MAX_CRASHES as u64;
        assert_eq!(restarts.crashed(at(start, later)), Next::Restart(BACKOFF_FIRST));
    }

    #[test]
    fn requested_restarts_are_free_at_first_then_throttled_and_never_give_up() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        assert_eq!(restarts.requested(at(start, 0)), Duration::ZERO);
        assert_eq!(restarts.requested(at(start, 1)), Duration::ZERO);
        assert_eq!(restarts.requested(at(start, 2)), BACKOFF_FIRST);
        assert_eq!(restarts.requested(at(start, 3)), BACKOFF_FIRST * 2);
        for secs in 4..40 {
            assert!(restarts.requested(at(start, secs)) <= BACKOFF_MAX);
        }
        assert_eq!(restarts.requested(at(start, 41)), BACKOFF_MAX);
        // A calm minute later it is immediate again, and crashes are counted apart.
        assert_eq!(restarts.requested(at(start, 200)), Duration::ZERO);
        assert_eq!(restarts.crashed(at(start, 200)), Next::Restart(BACKOFF_FIRST));
    }

    #[test]
    fn a_probe_that_never_finishes_is_waited_for_not_repeated() {
        let spawned = Arc::new(AtomicUsize::new(0));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let mut prober = Prober::default();
        let count = spawned.clone();
        assert_eq!(
            prober.probe(Duration::from_millis(30), move || {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = release_rx.recv();
                Probe::Answered
            }),
            Probe::Silent
        );
        // Still blocked: the next round waits on the same probe.
        let count = spawned.clone();
        assert_eq!(
            prober.probe(Duration::from_millis(30), move || {
                count.fetch_add(1, Ordering::SeqCst);
                Probe::Answered
            }),
            Probe::Silent
        );
        release_tx.send(()).unwrap();
        assert_eq!(prober.probe(Duration::from_secs(5), || Probe::Silent), Probe::Answered);
        assert_eq!(spawned.load(Ordering::SeqCst), 1);
        // Finished: the next probe is a new one.
        assert_eq!(prober.probe(Duration::from_secs(5), || Probe::Answered), Probe::Answered);
    }

    #[test]
    fn a_refusal_is_an_answer_and_only_a_failed_exchange_is_silence() {
        assert_eq!(probe_of::<()>(Ok(ipc::WireResponse::ok(serde_json::json!("pong")))), Probe::Answered);
        assert_eq!(probe_of::<()>(Ok(ipc::WireResponse::err("the shell is too busy to take another request"))), Probe::Answered);
        assert_eq!(probe_of::<()>(Ok(ipc::WireResponse::err("too many requests at once"))), Probe::Answered);
        assert_eq!(probe_of(Err("timed out")), Probe::Silent);
    }

    #[test]
    fn a_stop_cuts_the_wait_between_restarts_short() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(true);
        let begun = Instant::now();
        sleep_unless_stopped(Duration::from_secs(30), &stop);
        assert!(begun.elapsed() < Duration::from_secs(5));
        let go = AtomicBool::new(false);
        let begun = Instant::now();
        sleep_unless_stopped(Duration::from_millis(50), &go);
        assert!(begun.elapsed() >= Duration::from_millis(50));
    }

    /// The file as a shell writes it, `preset`'s colours.
    fn write_colors(dir: &std::path::Path, preset: &str) -> std::path::PathBuf {
        let palette = mandara_theme::catalog::find(preset).unwrap().palette(true);
        desktop_colors::write_atomic(dir, &desktop_colors::render(&palette)).unwrap();
        dir.join(desktop_colors::FILE_NAME)
    }

    /// The file the shell wrote, the moment before it ended.
    fn desktop_colors_in(dir: &std::path::Path) -> std::path::PathBuf {
        write_colors(dir, "mandara-corniche")
    }

    #[test]
    fn a_file_written_after_supervision_ended_is_a_successors() {
        let dir = tempfile::tempdir().unwrap();
        let file = desktop_colors_in(dir.path());
        // A successor bound the socket after the check, then wrote its file.
        let successor_writes = || {
            write_colors(dir.path(), "montaza-twilight");
            false
        };
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), successor_writes).unwrap();
        assert!(file.is_file(), "the successor's file stays");
        // The same colours, written again: still a new file, and it stays.
        let successor_writes_the_same = || {
            write_colors(dir.path(), "mandara-corniche");
            false
        };
        desktop_colors_in(dir.path());
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), successor_writes_the_same).unwrap();
        assert!(file.is_file(), "the successor's identical file stays");
    }

    #[test]
    fn a_file_the_shell_wrote_just_before_it_was_killed_still_goes() {
        let dir = tempfile::tempdir().unwrap();
        // The shell wrote, and was killed in the same instant: its file's
        // time is no earlier than the end of supervision (a coarse clock
        // can even put it after).
        let supervision = || {
            let file = desktop_colors_in(dir.path());
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(1)).unwrap();
            let mut ownership = Ownership::default();
            ownership.exited(killed(libc::SIGKILL), left_in(Some(dir.path())));
            Supervised { ended: Ok(()), owned: ownership.owned, left: ownership.left }
        };
        tidy_after(Some(dir.path()), supervision, || false).unwrap();
        assert!(!dir.path().join(desktop_colors::FILE_NAME).exists(), "its own file goes, however recent");
    }

    #[test]
    fn the_file_is_stamped_as_each_shell_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut ownership = Ownership::default();
        ownership.exited(exit(1), left_in(Some(dir.path())));
        assert_eq!(ownership.left, None, "no file yet");
        desktop_colors_in(dir.path());
        let first = left_in(Some(dir.path()));
        assert!(first.is_some());
        ownership.exited(exit(1), first);
        assert_eq!(ownership.left, first);
        // A later shell's write is another stamp.
        write_colors(dir.path(), "montaza-twilight");
        let second = left_in(Some(dir.path()));
        assert_ne!(second, first);
        ownership.exited(killed(libc::SIGTERM), second);
        assert_eq!(ownership.left, second);
        // A refused shell's file is the running instance's: none is ours.
        ownership.exited(exit(NOT_THE_INSTANCE_CODE), second);
        assert_eq!(ownership.left, None);
        assert!(ownership.owned, "an earlier shell still ran");
        assert_eq!(left_in(None), None, "no runtime folder");
    }

    #[test]
    fn an_instance_that_does_not_accept_in_time_counts_as_running() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("mandara.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        use std::os::fd::AsRawFd as _;
        // A backlog of none, never accepted: one connection waits in the
        // queue, and the next connect blocks.
        // SAFETY: listen(2) on a socket this test owns.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let _queued = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        let started = Instant::now();
        assert!(another_instance_within(&socket, Duration::from_millis(200)), "unsure: the file is kept");
        assert!(started.elapsed() < Duration::from_secs(2), "bounded");
        // A plain answer comes at once.
        drop(listener);
        assert!(!another_instance_within(&socket, Duration::from_secs(5)));
    }

    /// Supervision of a shell that ran as the instance, ending now.
    fn ran(dir: &std::path::Path, ended: Result<()>) -> Supervised {
        Supervised { ended, owned: true, left: left_in(Some(dir)) }
    }

    #[test]
    fn the_desktop_colors_file_goes_once_supervision_ends_however_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let file = desktop_colors_in(dir.path());
        let mut ran_shell = false;
        let supervision = || {
            assert!(file.is_file(), "still there while the shell runs");
            ran_shell = true;
            ran(dir.path(), Ok(()))
        };
        tidy_after(Some(dir.path()), supervision, || false).unwrap();
        assert!(ran_shell);
        assert!(!file.exists(), "removed after a stop");
        // Supervision that failed (a crash loop) is reported as it was.
        let file = desktop_colors_in(dir.path());
        let ended = tidy_after(Some(dir.path()), || ran(dir.path(), Err(anyhow::anyhow!("shell crash loop"))), || false);
        assert_eq!(ended.unwrap_err().to_string(), "shell crash loop");
        assert!(!file.exists(), "removed after a crash loop too");
        // Nothing there, or no runtime folder: nothing to do.
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), || false).unwrap();
        tidy_after(None, || ran(dir.path(), Ok(())), || false).unwrap();
    }

    /// How a shell ended: `exit(code)`, or killed by `signal`.
    fn exit(code: i32) -> std::process::ExitStatus {
        use std::os::unix::process::ExitStatusExt as _;
        std::process::ExitStatus::from_raw(code << 8)
    }

    fn killed(signal: i32) -> std::process::ExitStatus {
        use std::os::unix::process::ExitStatusExt as _;
        std::process::ExitStatus::from_raw(signal)
    }

    /// Supervision whose shells ended with `exits`, never answering a probe.
    fn ended_with(dir: &std::path::Path, exits: &[std::process::ExitStatus]) -> Supervised {
        let mut ownership = Ownership::default();
        for &status in exits {
            ownership.exited(status, left_in(Some(dir)));
        }
        Supervised { ended: Err(anyhow::anyhow!("shell crash loop")), owned: ownership.owned, left: ownership.left }
    }

    #[test]
    fn a_shell_that_could_not_be_the_instance_exits_with_its_own_code() {
        let socket = std::path::PathBuf::from("/run/user/1000/mandara.sock");
        let another = anyhow::Error::from(NotTheInstance::AnotherInstance(socket));
        assert_eq!(another.to_string(), "another Mandara instance is already running (/run/user/1000/mandara.sock)");
        assert_eq!(exit_code_for(&another), Some(NOT_THE_INSTANCE_CODE));
        assert_eq!(exit_code_for(&another.context("starting the shell")), Some(NOT_THE_INSTANCE_CODE));
        let no_wayland = anyhow::Error::from(NotTheInstance::NoWaylandSession);
        assert_eq!(no_wayland.to_string(), "Mandara Shell requires a Wayland session (WAYLAND_DISPLAY is not set)");
        assert_eq!(exit_code_for(&no_wayland), Some(NOT_THE_INSTANCE_CODE));
        assert_eq!(exit_code_for(&anyhow::anyhow!("opening config")), None, "any other failure exits as usual");
        // Distinct from every other code the supervisor reads.
        assert_ne!(NOT_THE_INSTANCE_CODE, RESTART_CODE);
        assert!(![0, 1, 101].contains(&NOT_THE_INSTANCE_CODE));
    }

    #[test]
    fn a_shell_owns_the_session_unless_it_was_refused() {
        let mut ownership = Ownership::default();
        ownership.answered(Probe::Silent);
        ownership.exited(exit(NOT_THE_INSTANCE_CODE), None);
        assert!(!ownership.owned, "refused, never answered");
        ownership.answered(Probe::Answered);
        assert!(ownership.owned, "answered the watchdog");
        for status in [exit(0), exit(1), exit(101), exit(RESTART_CODE), killed(libc::SIGSEGV), killed(libc::SIGKILL), killed(libc::SIGTERM)] {
            let mut ownership = Ownership::default();
            ownership.exited(status, None);
            assert!(ownership.owned, "{status:?}");
        }
    }

    #[test]
    fn a_fast_crash_loop_still_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = desktop_colors_in(dir.path());
        // Each shell wrote the file and crashed before the first probe.
        let crashes = [exit(1), killed(libc::SIGSEGV), exit(101), exit(1), exit(1), exit(1), exit(1)];
        let ended = tidy_after(Some(dir.path()), || ended_with(dir.path(), &crashes), || false);
        assert!(ended.is_err());
        assert!(!file.exists(), "a shell that ran wrote it, so it goes");
        // Stopped by a signal within its first seconds: the same.
        let file = desktop_colors_in(dir.path());
        tidy_after(Some(dir.path()), || ended_with(dir.path(), &[killed(libc::SIGTERM)]), || false).unwrap_err();
        assert!(!file.exists());
    }

    #[test]
    fn a_supervisor_whose_shells_were_all_refused_leaves_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = desktop_colors_in(dir.path());
        let written = std::fs::read(&file).unwrap();
        let refused = [exit(NOT_THE_INSTANCE_CODE); 7];
        // Even with nobody answering on the socket by now.
        tidy_after(Some(dir.path()), || ended_with(dir.path(), &refused), || false).unwrap_err();
        assert_eq!(std::fs::read(&file).unwrap(), written);
    }

    #[test]
    fn a_second_supervisor_leaves_the_running_instances_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = desktop_colors_in(dir.path());
        let written = std::fs::read(&file).unwrap();
        // The running instance holds the socket.
        let socket = dir.path().join("mandara.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(another_instance(&socket));
        // Every shell of the second supervisor was refused, so none answered
        // the watchdog; it gave up after its crash loop.
        let refused = || Supervised { ended: Err(anyhow::anyhow!("shell crash loop")), owned: false, left: left_in(Some(dir.path())) };
        let ended = tidy_after(Some(dir.path()), refused, || another_instance(&socket));
        assert_eq!(ended.unwrap_err().to_string(), "shell crash loop");
        assert_eq!(std::fs::read(&file).unwrap(), written, "the live shell's file stays");
        // Refused, with auto-restart off: still left alone, even with no one
        // answering any more.
        tidy_after(Some(dir.path()), || Supervised { ended: Ok(()), owned: false, left: left_in(Some(dir.path())) }, || false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), written);
        // A shell that ran, while another instance answers now: left alone.
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), || another_instance(&socket)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), written);
        // Once that instance has gone (its socket file stale), the file goes.
        drop(listener);
        assert!(!another_instance(&socket), "a stale socket answers nobody");
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), || another_instance(&socket)).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn a_desktop_colors_file_that_is_not_mandaras_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(mandara_theme::desktop_colors::FILE_NAME);
        std::fs::write(&file, "version = 1\nname = \"Another desktop\"\n").unwrap();
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), || false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "version = 1\nname = \"Another desktop\"\n");
        std::fs::remove_file(&file).unwrap();
        let elsewhere = dir.path().join("elsewhere.toml");
        desktop_colors_in(dir.path());
        std::fs::rename(&file, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        tidy_after(Some(dir.path()), || ran(dir.path(), Ok(())), || false).unwrap();
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink(), "a link is never followed");
        assert!(elsewhere.is_file());
    }
}
