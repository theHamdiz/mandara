//! Resource monitor: samples the shell's process (found through
//! [`ShellLink`]) and Studio's own process from `/proc`, once a second
//! while the Performance page is on screen (and not at all otherwise).
//! Studio runs as its own process, so the shell figures never include it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, AsyncApp, Entity, Global};

/// How many samples the sparklines keep (one per second).
pub const HISTORY: usize = 60;
const INTERVAL: Duration = Duration::from_secs(1);
/// The shell's pid is re-resolved over IPC every this many samples.
const PID_REFRESH_SAMPLES: u32 = 10;
/// Percent per whole (CPU time / wall time → percent of one core).
const PERCENT: f32 = 100.0;
/// KiB per MiB.
const KIB_PER_MIB: f32 = 1024.0;
#[cfg(any(test, not(target_os = "freebsd")))]
const KIB_PER_GIB: u64 = 1024 * 1024;
const BYTES_PER_KIB: u64 = 1024;
/// Shortest interval CPU usage is computed over (guards a zero divisor).
const MIN_SAMPLE_SECS: f32 = 1e-3;
/// `/proc/<pid>/stat` fields after the command name: state is 0.
#[cfg(any(test, not(target_os = "freebsd")))]
const STAT_UTIME: usize = 11;
#[cfg(any(test, not(target_os = "freebsd")))]
const STAT_STIME: usize = 12;
#[cfg(any(test, not(target_os = "freebsd")))]
const STAT_THREADS: usize = 17;

/// Resolves the running shell's pid (over IPC); installed by the app.
#[derive(Clone)]
pub struct ShellLink(pub Arc<dyn Fn() -> Option<u32> + Send + Sync>);
impl Global for ShellLink {}

/// The running shell's `info` reply (over IPC), or `None` when no shell
/// answers; installed by the app. Called off the UI thread.
#[derive(Clone)]
pub struct ShellInfo(pub Arc<dyn Fn() -> Option<serde_json::Value> + Send + Sync>);
impl Global for ShellInfo {}

/// Which shell process answered `info`: its `instance`, new on every start
/// (also a restart in place, which keeps the pid), or, from a shell older
/// than that field, its pid.
pub(crate) fn shell_identity(info: &serde_json::Value) -> Option<String> {
    match info.get("instance").and_then(serde_json::Value::as_str) {
        Some(instance) => Some(format!("instance {instance}")),
        None => info.get("pid").and_then(serde_json::Value::as_u64).map(|pid| format!("pid {pid}")),
    }
}

/// Runs a shell command over IPC (`["restart"]`, `["quit"]`); installed by
/// the app. Called off the UI thread.
#[derive(Clone)]
pub struct ShellIpc(pub Arc<dyn Fn(Vec<String>) -> Result<(), String> + Send + Sync>);
impl Global for ShellIpc {}

/// Commands whose IPC round trip is still running.
static IPC_IN_FLIGHT: std::sync::Mutex<Vec<Vec<String>>> = std::sync::Mutex::new(Vec::new());

/// Takes a command out of [`IPC_IN_FLIGHT`] when its call ends.
struct InFlight(Vec<String>);

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut running = IPC_IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = running.iter().position(|c| *c == self.0) {
            running.swap_remove(i);
        }
    }
}

impl ShellIpc {
    /// Sends `args` from a thread of its own and logs a failure. A click on a
    /// button whose command is still running is ignored, so repeated clicks
    /// never pile up threads.
    pub(crate) fn fire(&self, args: Vec<String>) {
        {
            let mut running = IPC_IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
            if running.contains(&args) {
                return;
            }
            running.push(args.clone());
        }
        let ipc = self.0.clone();
        std::thread::spawn(move || {
            let _done = InFlight(args.clone());
            if let Err(err) = ipc(args.clone()) {
                tracing::warn!("`{}` failed: {err}", args.join(" "));
            }
        });
    }
}

/// Runs a shell command over IPC and returns its JSON result
/// (`["compositor", "clients"]`, `["diagnostics", "frames"]`); installed by
/// the app. Called off the UI thread.
#[derive(Clone)]
pub struct ShellQuery(pub Arc<dyn Fn(Vec<String>) -> Result<serde_json::Value, QueryError> + Send + Sync>);

#[derive(Debug)]
pub enum QueryError {
    Unavailable(String),
    Failed(String),
}
impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Failed(message) => f.write_str(message),
        }
    }
}
impl Global for ShellQuery {}

/// Queries the shell off the UI thread; `None` when Studio runs without the
/// app's IPC hooks (tests, embedding).
pub fn query(args: &[&str], cx: &App) -> Option<gpui::Task<Result<serde_json::Value, String>>> {
    query_map(args, cx, std::convert::identity)
}

/// Keep snapshot parsing on the same blocking worker as the IPC read.
pub(crate) fn query_map<T: Send + 'static>(args: &[&str], cx: &App, map: impl FnOnce(Result<serde_json::Value, String>) -> T + Send + 'static) -> Option<gpui::Task<T>> {
    let q = cx.try_global::<ShellQuery>()?.clone();
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    Some(cx.spawn(async move |_| {
        mandara_services::runtime::unblock(move || map((q.0)(args).map_err(|error| error.to_string())))
            .await
    }))
}

/// One process reading.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// Percent of one core (like `top`): 100 = one core fully busy.
    pub cpu: f32,
    /// Resident memory in MiB.
    pub rss_mib: f32,
    pub threads: u32,
    /// Video memory in MiB, from the DRM driver's per-process accounting
    /// (`None` where the driver doesn't report it).
    pub vram_mib: Option<f32>,
}

#[derive(Default)]
pub struct PerfMonitor {
    pub shell_pid: Option<u32>,
    pub shell: VecDeque<Usage>,
    pub studio: Usage,
    pub cores: usize,
    /// A sampling loop is running.
    polling: bool,
    /// The running loop's session, bumped by [`PerfMonitor::end_session`]:
    /// a loop from an older session drops its reading and stops.
    session: u64,
    /// Shell readings taken so far: `shell` holds the newest of them.
    taken: u64,
    /// The first reading Performance's page may show. Switched off while
    /// Home keeps the sampler (and its CPU trend) going, Performance starts
    /// again from the newest reading, as after [`PerfMonitor::end_session`].
    performance_from: u64,
    /// How many such cutoffs there were. A reading that started before the
    /// latest one and lands after it is Home's only.
    cutoffs: u64,
}

impl PerfMonitor {
    pub fn latest(&self) -> Option<Usage> {
        self.shell.back().copied()
    }

    /// The readings Performance's page graphs: the kept history, from
    /// the newest reading at its last switch-off on.
    pub fn performance_history(&self) -> std::collections::vec_deque::Iter<'_, Usage> {
        let first_kept = self.taken.saturating_sub(self.shell.len() as u64);
        let skip = self.performance_from.saturating_sub(first_kept).min(self.shell.len() as u64) as usize;
        self.shell.range(skip..)
    }

    /// The newest reading Performance's page may show (see
    /// [`Self::performance_history`]); Home uses [`Self::latest`].
    pub fn performance_latest(&self) -> Option<Usage> {
        self.performance_history().next_back().copied()
    }

    /// Average shell CPU over Performance's history.
    pub fn average_cpu(&self) -> f32 {
        let history = self.performance_history();
        let n = history.len();
        if n == 0 {
            return 0.0;
        }
        history.map(|u| u.cpu).sum::<f32>() / n as f32
    }

    pub fn peak_rss(&self) -> f32 {
        self.performance_history().map(|u| u.rss_mib).fold(0.0, f32::max)
    }

    pub fn peak_vram(&self) -> f32 {
        self.performance_history().filter_map(|u| u.vram_mib).fold(0.0, f32::max)
    }

    /// Keeps a new shell reading, the oldest going past [`HISTORY`].
    fn record(&mut self, usage: Usage) {
        self.shell.push_back(usage);
        self.taken += 1;
        while self.shell.len() > HISTORY {
            self.shell.pop_front();
        }
    }

    /// Keeps a shell reading that started when [`Self::cutoffs`] was
    /// `started`. One still being read at a cutoff goes to Home's trend
    /// only: Performance, back on, never shows it.
    fn record_read(&mut self, usage: Usage, started: u64) {
        self.record(usage);
        if started != self.cutoffs {
            self.performance_from = self.taken;
        }
    }

    /// The cutoff count a reading starting now is stamped with.
    fn cutoffs(&self) -> u64 {
        self.cutoffs
    }

    /// Performance was switched off or removed while Home keeps sampling:
    /// Home's CPU trend stays, and Performance, switched back on, shows
    /// nothing older than the newest reading, nor a reading that was still
    /// on its way.
    pub(crate) fn forget_for_performance(&mut self) {
        // Never backward: a reading already left out stays out.
        self.performance_from = self.performance_from.max(self.taken.saturating_sub(1));
        self.cutoffs = self.cutoffs.wrapping_add(1);
    }

    /// The sampler stopped (nothing on screen shows the figures, or
    /// Performance was switched off on its page): let go of the history
    /// and its storage. The newest reading stays, so a page shown again
    /// doesn't flash "not running" before its first new sample.
    fn release_history(&mut self) {
        let newest = self.shell.pop_back();
        self.shell = newest.into_iter().collect();
    }

    /// Starts a sampling session; `None` while one already runs.
    fn begin(&mut self) -> Option<u64> {
        (!std::mem::replace(&mut self.polling, true)).then_some(self.session)
    }

    /// Whether `session` is still the running one.
    fn current(&self, session: u64) -> bool {
        self.polling && self.session == session
    }

    /// The Performance plugin was switched off or removed with nothing else
    /// showing the figures: the running loop's session ends at once, so a
    /// reading still on its way is dropped (even if the plugin is switched
    /// straight back on, which starts a new session), and the history goes
    /// with its storage. The newest reading stays, as when the sampler stops
    /// ([`Self::release_history`]), so Home's Shell status doesn't flash
    /// "not running" before its first new sample.
    pub(crate) fn end_session(&mut self) {
        self.session = self.session.wrapping_add(1);
        self.polling = false;
        self.release_history();
        self.forget_for_performance();
        self.studio = Usage::default();
    }
}

/// Raw counters from `/proc/<pid>/stat` + `status`.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Raw {
    ticks: u64,
    rss_kib: u64,
    threads: u32,
    vram_kib: Option<u64>,
}

/// FreeBSD: `kern.proc.pid.<pid>` (CPU time in microseconds; DRM fdinfo
/// has no FreeBSD counterpart, so no VRAM figure).
#[cfg(target_os = "freebsd")]
fn read_raw(pid: u32) -> Option<Raw> {
    let p = mandara_services::freebsd::procs::one(pid)?;
    Some(Raw { ticks: p.runtime_us, rss_kib: p.rss / BYTES_PER_KIB, threads: p.threads, vram_kib: None })
}

/// Units of [`Raw::ticks`] per second.
#[cfg(target_os = "freebsd")]
fn ticks_per_second() -> f32 {
    mandara_services::freebsd::procs::RUNTIME_PER_SECOND
}

#[cfg(not(target_os = "freebsd"))]
fn ticks_per_second() -> f32 {
    rustix::param::clock_ticks_per_second() as f32
}

#[cfg(not(target_os = "freebsd"))]
fn read_raw(pid: u32) -> Option<Raw> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let raw = parse_stat(&stat, &std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?)?;
    Some(Raw { vram_kib: read_vram_kib(pid), ..raw })
}

#[cfg(not(target_os = "freebsd"))]
/// Video memory of `pid`: every open DRM file reports its client's usage in
/// `/proc/<pid>/fdinfo` (one GPU client can be open through several files,
/// so each client id counts once).
fn read_vram_kib(pid: u32) -> Option<u64> {
    let mut clients = std::collections::HashMap::new();
    for entry in std::fs::read_dir(format!("/proc/{pid}/fdinfo")).ok()?.flatten() {
        if let Some((client, kib)) = std::fs::read_to_string(entry.path()).ok().as_deref().and_then(parse_fdinfo) {
            clients.insert(client, kib);
        }
    }
    (!clients.is_empty()).then(|| clients.values().sum())
}

#[cfg(any(test, not(target_os = "freebsd")))]
/// Keys drivers use for device-local memory in fdinfo (amdgpu, then the
/// generic DRM region name used by i915 / xe and others).
const VRAM_KEYS: &[&str] = &["drm-memory-vram", "drm-total-local0"];

#[cfg(any(test, not(target_os = "freebsd")))]
/// `(client id, KiB)` from one fdinfo file, if it is a DRM client that
/// reports device memory.
fn parse_fdinfo(text: &str) -> Option<(String, u64)> {
    let field = |key: &str| {
        text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':').map(str::trim))
    };
    let client = field("drm-client-id")?.to_string();
    let value = VRAM_KEYS.iter().find_map(|k| field(k))?;
    let mut parts = value.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    let kib = match parts.next() {
        Some("MiB") => n * KIB_PER_MIB as u64,
        Some("GiB") => n * KIB_PER_GIB,
        Some("KiB") => n,
        // Bare numbers are bytes.
        _ => n / BYTES_PER_KIB,
    };
    Some((client, kib))
}

#[cfg(any(test, not(target_os = "freebsd")))]
/// Parses `utime + stime`, the thread count and `VmRSS`. The command name
/// in `stat` may contain spaces, so fields are counted after the last `)`.
fn parse_stat(stat: &str, status: &str) -> Option<Raw> {
    let rest = stat.get(stat.rfind(')')? + 1..)?;
    // After the name: state(0) ppid(1) … utime(11) stime(12) … num_threads(17)
    let mut fields = rest.split_whitespace();
    let utime: u64 = fields.nth(STAT_UTIME)?.parse().ok()?;
    let stime: u64 = fields.nth(STAT_STIME - STAT_UTIME - 1)?.parse().ok()?;
    let threads: u32 = fields.nth(STAT_THREADS - STAT_STIME - 1)?.parse().ok()?;
    let rss_kib = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(0);
    Some(Raw { ticks: utime + stime, rss_kib, threads, vram_kib: None })
}

fn usage(prev: Option<(Raw, Instant)>, now: (Raw, Instant), hz: f32) -> Usage {
    let cpu = match prev {
        Some((p, t)) if now.0.ticks >= p.ticks => {
            let secs = now.1.duration_since(t).as_secs_f32().max(MIN_SAMPLE_SECS);
            (now.0.ticks - p.ticks) as f32 / hz / secs * PERCENT
        }
        _ => 0.0,
    };
    Usage { cpu, rss_mib: now.0.rss_kib as f32 / KIB_PER_MIB, threads: now.0.threads, vram_mib: now.0.vram_kib.map(|k| k as f32 / KIB_PER_MIB) }
}

/// The monitor (idle until [`poll_while`] runs it).
pub fn new(cx: &mut App) -> Entity<PerfMonitor> {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    cx.new(|_| PerfMonitor { cores, ..Default::default() })
}

/// Samples every [`INTERVAL`] (notifying observers) for as long as `active`
/// says the numbers are on screen; a no-op while a loop already runs.
pub fn poll_while(monitor: &Entity<PerfMonitor>, active: impl Fn(&mut AsyncApp) -> bool + 'static, cx: &mut App) {
    let Some(session) = monitor.update(cx, |m, _| m.begin()) else {
        return;
    };
    let link = cx.try_global::<ShellLink>().cloned();
    let weak = monitor.downgrade();
    cx.spawn(async move |cx| {
        let hz = ticks_per_second();
        let me = std::process::id();
        let mut shell_prev: Option<(Raw, Instant)> = None;
        let mut studio_prev: Option<(Raw, Instant)> = None;
        let mut pid: Option<u32> = weak.read_with(cx, |m, _| m.shell_pid).ok().flatten();
        let mut lookups = 0u32;
        loop {
            // Ended from outside (Performance switched off): a newer
            // session owns the monitor now, so leave it untouched.
            if !weak.read_with(cx, |m, _| m.current(session)).unwrap_or(false) {
                return;
            }
            if !active(cx) {
                let _ = weak.update(cx, |m, _| {
                    m.polling = false;
                    m.release_history();
                });
                return;
            }
            let link = link.clone();
            let known = pid;
            let started = weak.read_with(cx, |m, _| m.cutoffs()).unwrap_or_default();
            // Re-resolve the pid every few samples (or until found), off the UI thread.
            let refresh = known.is_none() || lookups.is_multiple_of(PID_REFRESH_SAMPLES);
            lookups = lookups.wrapping_add(1);
            let (next_pid, shell_raw, studio_raw) = cx
                .background_executor()
                .spawn(async move {
                    let pid = if refresh { link.and_then(|l| (l.0)()).or(known) } else { known };
                    let shell = pid.and_then(read_raw).map(|r| (r, Instant::now()));
                    (shell.and(pid), shell, read_raw(me).map(|r| (r, Instant::now())))
                })
                .await;
            if next_pid != pid {
                shell_prev = None;
            }
            pid = next_pid;
            let alive = weak
                .update(cx, |m, cx| {
                    // Ended while this sample was read: drop it.
                    if !m.current(session) {
                        return false;
                    }
                    m.shell_pid = pid;
                    match shell_raw {
                        Some(now) => m.record_read(usage(shell_prev, now, hz), started),
                        None => m.shell.clear(),
                    }
                    if let Some(now) = studio_raw {
                        m.studio = usage(studio_prev, now, hz);
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !alive {
                return;
            }
            shell_prev = shell_raw;
            studio_prev = studio_raw;
            cx.background_executor().timer(INTERVAL).await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_spaces_in_name() {
        let stat = "4242 (mandara (bar)) S 1 4242 4242 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 17 0 123 456 789";
        let status = "Name:\tmandara\nVmRSS:\t  81920 kB\nThreads:\t17\n";
        let raw = parse_stat(stat, status).unwrap();
        assert_eq!(raw, Raw { ticks: 300, rss_kib: 81920, threads: 17, vram_kib: None });
    }

    #[test]
    fn stopping_keeps_only_the_newest_reading() {
        let mut m = PerfMonitor::default();
        for i in 0..HISTORY {
            m.shell.push_back(Usage { cpu: i as f32, ..Default::default() });
        }
        m.release_history();
        assert_eq!(m.shell.len(), 1);
        assert!(m.shell.capacity() < HISTORY, "the history's storage is let go");
        assert_eq!(m.latest().map(|u| u.cpu), Some((HISTORY - 1) as f32));
        m.shell.clear();
        m.release_history();
        assert!(m.latest().is_none());
    }

    #[test]
    fn switching_performance_off_ends_the_sampling_session() {
        let mut m = PerfMonitor::default();
        let first = m.begin().expect("a page starts sampling");
        assert!(m.begin().is_none(), "one loop at a time");
        for i in 0..HISTORY {
            m.shell.push_back(Usage { cpu: i as f32, ..Default::default() });
        }
        m.studio.cpu = 5.0;
        m.end_session();
        assert!(!m.current(first), "a reading still on its way is dropped");
        assert_eq!(m.shell.len(), 1, "only the newest reading is kept");
        assert!(m.shell.capacity() < HISTORY, "the history's storage is let go");
        assert_eq!(m.latest().map(|u| u.cpu), Some((HISTORY - 1) as f32), "Home keeps the newest reading, not \"not running\"");
        assert_eq!(m.studio, Usage::default());
        // Switched straight back on: a new session, and the old loop's
        // session stays over.
        let second = m.begin().expect("sampling starts again");
        assert_ne!(first, second);
        assert!(m.current(second) && !m.current(first));
    }

    /// Switched off while Home shows: Home's CPU trend stays, and
    /// Performance, switched back on, graphs nothing from before but the
    /// newest reading, then the new ones.
    #[test]
    fn performance_back_on_shows_no_history_from_before_its_switch_off() {
        let mut m = PerfMonitor::default();
        let reading = |i: usize| Usage { cpu: i as f32, rss_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32) };
        for i in 0..HISTORY + 5 {
            m.record(reading(i));
        }
        assert_eq!(m.performance_history().len(), HISTORY);
        m.forget_for_performance();
        assert_eq!(m.shell.len(), HISTORY, "Home's CPU trend survives");
        let newest = reading(HISTORY + 4);
        assert_eq!(m.performance_history().copied().collect::<Vec<_>>(), [newest], "only the newest reading");
        assert_eq!(m.peak_rss(), newest.rss_mib);
        assert_eq!(m.peak_vram(), newest.vram_mib.unwrap_or_default());
        assert_eq!(m.average_cpu(), newest.cpu);
        m.record(reading(1));
        assert_eq!(m.performance_history().len(), 2);
        assert_eq!(m.peak_rss(), newest.rss_mib, "a new, lower reading doesn't bring the old peaks back");
        // The sampler stops, then starts again: still nothing older.
        m.release_history();
        m.record(reading(2));
        assert_eq!(m.performance_history().count(), 2);
        m.shell.clear();
        assert_eq!(m.performance_history().count(), 0);
    }

    /// With Home showing, a reading that started before Performance was
    /// switched off and lands after it joins Home's CPU trend but never
    /// shows in Performance, even once it is back on.
    #[test]
    fn a_reading_in_flight_at_a_switch_off_never_shows_in_performance() {
        let mut m = PerfMonitor::default();
        let reading = |i: usize| Usage { cpu: i as f32, rss_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32) };
        for i in 0..5 {
            m.record_read(reading(i), m.cutoffs());
        }
        assert_eq!(m.performance_history().len(), 5, "no cutoff yet: all of them");
        let in_flight = m.cutoffs();
        m.forget_for_performance();
        m.record_read(reading(90), in_flight);
        assert_eq!(m.latest(), Some(reading(90)), "Home's trend has it");
        assert_eq!(m.shell.len(), 6);
        assert_eq!(m.performance_history().count(), 0, "Performance doesn't");
        assert_eq!((m.peak_rss(), m.peak_vram(), m.average_cpu()), (0.0, 0.0, 0.0));
        m.record_read(reading(6), m.cutoffs());
        assert_eq!(m.performance_history().copied().collect::<Vec<_>>(), [reading(6)], "only what was read since");
        assert_eq!(m.peak_rss(), reading(6).rss_mib);
    }

    /// A reading left out at one switch-off stays out through the next
    /// on/off cycle, before any new reading lands.
    #[test]
    fn a_reading_left_out_stays_out_after_another_switch_off() {
        let mut m = PerfMonitor::default();
        let reading = |i: usize| Usage { cpu: i as f32, rss_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32) };
        for i in 0..5 {
            m.record_read(reading(i), m.cutoffs());
        }
        let in_flight = m.cutoffs();
        m.forget_for_performance();
        m.record_read(reading(90), in_flight);
        m.forget_for_performance();
        assert_eq!(m.performance_history().count(), 0, "the crossing reading doesn't come back");
        assert_eq!((m.peak_rss(), m.peak_vram(), m.average_cpu()), (0.0, 0.0, 0.0));
        m.record_read(reading(6), m.cutoffs());
        assert_eq!(m.performance_history().copied().collect::<Vec<_>>(), [reading(6)]);
    }

    /// Performance's figures come from the newest reading it may show, not
    /// from one only Home's trend has.
    #[test]
    fn performance_figures_skip_a_reading_left_out() {
        let mut m = PerfMonitor::default();
        let reading = |i: usize| Usage { cpu: i as f32, rss_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32) };
        assert_eq!(m.performance_latest(), None);
        m.record_read(reading(1), m.cutoffs());
        assert_eq!(m.performance_latest(), Some(reading(1)));
        let in_flight = m.cutoffs();
        m.forget_for_performance();
        m.record_read(reading(90), in_flight);
        assert_eq!(m.latest(), Some(reading(90)), "Home shows it");
        assert_eq!(m.performance_latest(), None, "Performance waits for its own");
        m.record_read(reading(2), m.cutoffs());
        assert_eq!(m.performance_latest(), Some(reading(2)));
    }

    #[test]
    fn cpu_percent_from_tick_delta() {
        let t0 = Instant::now();
        let a = Raw { ticks: 100, rss_kib: 2048, threads: 4, vram_kib: None };
        let b = Raw { ticks: 150, rss_kib: 2048, threads: 4, vram_kib: None };
        let u = usage(Some((a, t0)), (b, t0 + Duration::from_secs(1)), 100.0);
        assert!((u.cpu - 50.0).abs() < 0.5);
        assert!((u.rss_mib - 2.0).abs() < 1e-3);
        assert_eq!(usage(None, (b, t0), 100.0).cpu, 0.0);
    }

    #[test]
    fn reads_own_process() {
        let raw = read_raw(std::process::id()).unwrap();
        assert!(raw.rss_kib > 0 && raw.threads >= 1);
    }

    #[test]
    fn video_memory_counts_each_gpu_client_once() {
        let amd = "pos:\t0\nflags:\t02100002\ndrm-driver:\tamdgpu\ndrm-client-id:\t6661\ndrm-memory-vram:\t187036 KiB\ndrm-memory-gtt: \t4104 KiB\n";
        assert_eq!(parse_fdinfo(amd), Some(("6661".into(), 187036)));
        assert_eq!(parse_fdinfo("drm-client-id:\t7\ndrm-total-local0:\t12 MiB\n"), Some(("7".into(), 12 * 1024)));
        assert_eq!(parse_fdinfo("drm-client-id:\t8\ndrm-total-local0:\t2048\n"), Some(("8".into(), 2)));
        // Not a DRM file, or a driver without device memory.
        assert_eq!(parse_fdinfo("pos:\t0\nflags:\t02\n"), None);
        assert_eq!(parse_fdinfo("drm-client-id:\t9\ndrm-memory-gtt:\t4104 KiB\n"), None);
    }
}
