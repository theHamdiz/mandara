//! Resource monitor: samples the shell (found through [`ShellLink`]) with
//! every other Mandara process, and Studio's own process, from `/proc`, once
//! a second while Home or the Performance page is on screen (and not at all
//! otherwise). Studio has figures of its own, so the shell's never include
//! it. Memory is the fair share (PSS): a page shared with other programs
//! counts by its part.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, AsyncApp, Entity, Global};
#[cfg(any(test, not(target_os = "freebsd")))]
use mandara_core::drm_usage;

/// How many samples the sparklines keep (one per second).
pub const HISTORY: usize = 60;
const INTERVAL: Duration = Duration::from_secs(1);
/// The shell's pid is re-resolved over IPC every this many samples.
const PID_REFRESH_SAMPLES: u32 = 10;
/// Percent per whole (CPU time / wall time → percent of one core).
const PERCENT: f32 = 100.0;
/// KiB per MiB.
const KIB_PER_MIB: f32 = 1024.0;
#[cfg(target_os = "freebsd")]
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
    /// Memory in MiB.
    pub memory_mib: f32,
    /// Whether that is the fair share (PSS), not the resident memory (RSS),
    /// which counts shared pages whole: FreeBSD has only the latter.
    pub fair: bool,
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

    pub fn peak_memory(&self) -> f32 {
        // Of the same figure as the newest reading's.
        let fair = self.performance_latest().is_some_and(|u| u.fair);
        self.performance_history().filter(|u| u.fair == fair).map(|u| u.memory_mib).fold(0.0, f32::max)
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

/// Raw counters of one process, from `/proc/<pid>/stat`, `status` and
/// `smaps_rollup`.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Raw {
    ticks: u64,
    resident_kib: u64,
    /// See [`Usage::fair`].
    fair_kib: Option<u64>,
    threads: u32,
    vram_kib: Option<u64>,
}

/// FreeBSD: `kern.proc.pid.<pid>` (CPU time in microseconds; DRM fdinfo
/// has no FreeBSD counterpart, so no VRAM figure).
#[cfg(target_os = "freebsd")]
fn read_raw(pid: u32) -> Option<Raw> {
    let p = mandara_services::freebsd::procs::one(pid)?;
    Some(Raw { ticks: p.runtime_us, resident_kib: p.rss / BYTES_PER_KIB, fair_kib: None, threads: p.threads, vram_kib: None })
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
    let fair_kib = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok().and_then(|text| kib_field(&text, "Pss:"));
    Some(Raw { fair_kib, vram_kib: read_vram_kib(pid), ..raw })
}

/// The figure of `key` in the kernel's `Key:   123 kB` lines.
#[cfg(any(test, not(target_os = "freebsd")))]
fn kib_field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix(key))?.split_whitespace().next()?.parse().ok()
}

/// Several processes read at one moment; the first is the one they belong to.
struct Reading {
    each: Vec<(u32, Raw)>,
    at: Instant,
}

impl Reading {
    /// `first` and then `others`, those of them that still run.
    fn of(first: u32, others: impl IntoIterator<Item = u32>) -> Option<Self> {
        let mut each = vec![(first, read_raw(first)?)];
        each.extend(others.into_iter().filter(|pid| *pid != first).filter_map(|pid| Some((pid, read_raw(pid)?))));
        Some(Self { each, at: Instant::now() })
    }

    /// The shell with Mandara's other processes (its supervisor, a lock
    /// screen, a video's decoder), all but this one.
    fn of_shell(shell: u32) -> Option<Self> {
        use mandara_services::self_update::processes;
        let me = std::process::id();
        let others = processes::image(shell).map(|exe| processes::running(&exe)).unwrap_or_default();
        Self::of(shell, others.into_iter().filter(|pid| *pid != me))
    }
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
/// `(client id, KiB)` from one fdinfo file, if it is a DRM client that
/// reports device memory.
fn parse_fdinfo(text: &str) -> Option<(String, u64)> {
    Some((drm_usage::field(text, "drm-client-id")?.to_string(), drm_usage::vram_kib(text)?))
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
    Some(Raw { ticks: utime + stime, resident_kib: kib_field(status, "VmRSS:").unwrap_or(0), fair_kib: None, threads, vram_kib: None })
}

/// What `now`'s processes use together. CPU counts those that were there at
/// `prev` too: one that came or went since has no interval to divide by.
fn usage(prev: Option<&Reading>, now: &Reading, hz: f32) -> Usage {
    let cpu = prev.map_or(0.0, |prev| {
        let secs = now.at.duration_since(prev.at).as_secs_f32().max(MIN_SAMPLE_SECS);
        let before = |pid: u32| prev.each.iter().find(|(p, _)| *p == pid).map(|(_, raw)| raw.ticks);
        let ticks: u64 = now.each.iter().filter_map(|(pid, raw)| raw.ticks.checked_sub(before(*pid)?)).sum();
        ticks as f32 / hz / secs * PERCENT
    });
    let all = || now.each.iter().map(|(_, raw)| raw);
    let vram = all().filter_map(|raw| raw.vram_kib).reduce(|a, b| a + b);
    // The fair share of all, or the resident memory of all: never both in
    // one sum.
    let fair: Option<u64> = all().map(|raw| raw.fair_kib).sum();
    Usage {
        cpu,
        memory_mib: fair.unwrap_or_else(|| all().map(|raw| raw.resident_kib).sum()) as f32 / KIB_PER_MIB,
        fair: fair.is_some(),
        threads: all().map(|raw| raw.threads).sum(),
        vram_mib: vram.map(|kib| kib as f32 / KIB_PER_MIB),
    }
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
        let mut shell_prev: Option<Reading> = None;
        let mut studio_prev: Option<Reading> = None;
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
                    let shell = pid.and_then(Reading::of_shell);
                    (pid.filter(|_| shell.is_some()), shell, Reading::of(me, []))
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
                    match &shell_raw {
                        Some(now) => m.record_read(usage(shell_prev.as_ref(), now, hz), started),
                        None => m.shell.clear(),
                    }
                    if let Some(now) = &studio_raw {
                        m.studio = usage(studio_prev.as_ref(), now, hz);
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
        assert_eq!(raw, Raw { ticks: 300, resident_kib: 81920, fair_kib: None, threads: 17, vram_kib: None });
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
        let reading = |i: usize| Usage { cpu: i as f32, memory_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32), fair: true };
        for i in 0..HISTORY + 5 {
            m.record(reading(i));
        }
        assert_eq!(m.performance_history().len(), HISTORY);
        m.forget_for_performance();
        assert_eq!(m.shell.len(), HISTORY, "Home's CPU trend survives");
        let newest = reading(HISTORY + 4);
        assert_eq!(m.performance_history().copied().collect::<Vec<_>>(), [newest], "only the newest reading");
        assert_eq!(m.peak_memory(), newest.memory_mib);
        assert_eq!(m.peak_vram(), newest.vram_mib.unwrap_or_default());
        assert_eq!(m.average_cpu(), newest.cpu);
        m.record(reading(1));
        assert_eq!(m.performance_history().len(), 2);
        assert_eq!(m.peak_memory(), newest.memory_mib, "a new, lower reading doesn't bring the old peaks back");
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
        let reading = |i: usize| Usage { cpu: i as f32, memory_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32), fair: true };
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
        assert_eq!((m.peak_memory(), m.peak_vram(), m.average_cpu()), (0.0, 0.0, 0.0));
        m.record_read(reading(6), m.cutoffs());
        assert_eq!(m.performance_history().copied().collect::<Vec<_>>(), [reading(6)], "only what was read since");
        assert_eq!(m.peak_memory(), reading(6).memory_mib);
    }

    /// A reading left out at one switch-off stays out through the next
    /// on/off cycle, before any new reading lands.
    #[test]
    fn a_reading_left_out_stays_out_after_another_switch_off() {
        let mut m = PerfMonitor::default();
        let reading = |i: usize| Usage { cpu: i as f32, memory_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32), fair: true };
        for i in 0..5 {
            m.record_read(reading(i), m.cutoffs());
        }
        let in_flight = m.cutoffs();
        m.forget_for_performance();
        m.record_read(reading(90), in_flight);
        m.forget_for_performance();
        assert_eq!(m.performance_history().count(), 0, "the crossing reading doesn't come back");
        assert_eq!((m.peak_memory(), m.peak_vram(), m.average_cpu()), (0.0, 0.0, 0.0));
        m.record_read(reading(6), m.cutoffs());
        assert_eq!(m.performance_history().copied().collect::<Vec<_>>(), [reading(6)]);
    }

    /// Performance's figures come from the newest reading it may show, not
    /// from one only Home's trend has.
    #[test]
    fn performance_figures_skip_a_reading_left_out() {
        let mut m = PerfMonitor::default();
        let reading = |i: usize| Usage { cpu: i as f32, memory_mib: 100.0 + i as f32, threads: 1, vram_mib: Some(50.0 + i as f32), fair: true };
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
    fn a_peak_is_of_the_figure_shown() {
        let reading = |memory_mib, fair| Usage { cpu: 0.0, memory_mib, threads: 1, vram_mib: None, fair };
        let mut m = PerfMonitor::default();
        for (memory, fair) in [(60.0, true), (100.0, false), (55.0, true)] {
            m.record_read(reading(memory, fair), m.cutoffs());
        }
        assert_eq!(m.peak_memory(), 60.0);
    }

    #[test]
    fn figures_add_up_every_process() {
        let t0 = Instant::now();
        let raw = |ticks, vram_kib| Raw { ticks, resident_kib: 4096, fair_kib: Some(2048), threads: 4, vram_kib };
        let before = Reading { each: vec![(1, raw(100, None)), (2, raw(10, None)), (3, raw(900, None))], at: t0 };
        // 3 has gone, 4 is new: neither has an interval.
        let after = Reading { each: vec![(1, raw(150, Some(1024))), (2, raw(20, None)), (4, raw(5000, Some(1024)))], at: t0 + Duration::from_secs(1) };
        let u = usage(Some(&before), &after, 100.0);
        assert!((u.cpu - 60.0).abs() < 0.5, "{}", u.cpu);
        assert_eq!((u.memory_mib, u.vram_mib, u.threads, u.fair), (6.0, Some(2.0), 12, true));
        assert_eq!(usage(None, &after, 100.0).cpu, 0.0);
        assert_eq!(usage(None, &before, 100.0).vram_mib, None, "no driver reported any");
        let mixed = Reading { each: vec![(1, raw(1, None)), (2, Raw { fair_kib: None, ..raw(1, None) })], at: t0 };
        let u = usage(None, &mixed, 100.0);
        assert_eq!((u.fair, u.memory_mib), (false, 8.0), "what one can't tell, the sum leaves out for all");
    }

    /// The fair share never counts more than what is resident.
    #[test]
    fn reads_own_process() {
        let me = std::process::id();
        let raw = read_raw(me).unwrap();
        assert!(raw.resident_kib > 0 && raw.threads >= 1);
        assert_eq!(raw.fair_kib.is_some(), cfg!(target_os = "linux"));
        // (The two are read one after the other, while other tests allocate.)
        let sane = |raw: Raw| raw.fair_kib.map_or(cfg!(not(target_os = "linux")), |fair| fair <= raw.resident_kib + 1024);
        assert!((0..20).any(|_| sane(read_raw(me).unwrap())));
        assert_eq!(Reading::of(me, [me, u32::MAX]).unwrap().each.len(), 1, "once, and only what runs");
        assert_eq!(kib_field("Rss:    8220 kB\nPss:    4110 kB\nPss_Anon: 1 kB\n", "Pss:"), Some(4110));
    }

    #[test]
    fn video_memory_counts_each_gpu_client_once() {
        let amd = "pos:\t0\nflags:\t02100002\ndrm-driver:\tamdgpu\ndrm-client-id:\t6661\ndrm-memory-vram:\t187036 KiB\ndrm-memory-gtt: \t4104 KiB\n";
        assert_eq!(parse_fdinfo(amd), Some(("6661".into(), 187036)));
        assert_eq!(parse_fdinfo("drm-client-id:\t7\ndrm-total-local0:\t12 MiB\n"), Some(("7".into(), 12 * 1024)));
        assert_eq!(parse_fdinfo("drm-client-id:\t8\ndrm-total-local0:\t2048\n"), Some(("8".into(), 2)));
        // More than there is.
        assert_eq!(parse_fdinfo("drm-client-id:\t45\ndrm-total-vram:\t240276 KiB\ndrm-purgeable-vram:\t714 MiB\ndrm-memory-vram:\t955608 KiB\n"), Some(("45".into(), 240276)));
        // Not a DRM file, or a driver without device memory.
        assert_eq!(parse_fdinfo("pos:\t0\nflags:\t02\n"), None);
        assert_eq!(parse_fdinfo("drm-client-id:\t9\ndrm-memory-gtt:\t4104 KiB\n"), None);
    }
}
