//! The equalizer (#376): ten bands with a preamp, run by PipeWire's
//! `filter-chain` in a `pipewire -c` process of its own, with nothing to
//! install beyond PipeWire.
//!
//! * [`conf`] writes the process's configuration (in
//!   `$XDG_RUNTIME_DIR/mandara/`, never in PipeWire's own folders).
//! * [`supervisor`] keeps at most one process running, retries it when it
//!   dies and gives up after a few quick deaths.
//! * [`route`] picks the device it plays to and moves the default output to
//!   the equalizer sink (and back when it stops).
//! * [`Equalizer`] is the thread that ties them together. It exists only
//!   while the equalizer is on: off, nothing of it runs.
//!
//! Band and preset changes are set on the running process
//! (`pw-cli set-param … Props`), so dragging a slider never restarts it;
//! a new output device restarts it, as does a change `pw-cli` can't make.

pub mod conf;
pub mod process;
pub mod route;
pub mod supervisor;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use mandara_config::equalizer::EqualizerSettings;
use mandara_i18n::t;

use route::Snapshot;
use supervisor::{Applied, Event, Files, Plan, Spawner, Supervisor};

/// The program that runs the equalizer.
pub const PROGRAM: &str = "pipewire";
/// The program that changes a running equalizer's bands.
pub const CLI: &str = "pw-cli";
/// How often a running process is checked when nothing else happens.
pub const CHECK_EVERY: Duration = Duration::from_secs(2);
/// A process whose sink hasn't shown up after this long is restarted.
pub const SINK_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest `stop` waits for apps' sound to leave the equalizer once
/// the default is given back: removing a sink that players still play to
/// makes the session manager pause them (as if headphones were unplugged).
pub const HANDOVER_WAIT: Duration = Duration::from_secs(1);
/// How often that wait looks.
const HANDOVER_POLL: Duration = Duration::from_millis(50);
/// How often a waiting `stop` checks that the worker is done (shell exit
/// only; never user-perceivable).
const STOP_POLL: Duration = Duration::from_millis(10);

/// The runtime files (configuration, state) belong to one equalizer
/// thread at a time. A new one (on again within a second of off, or the
/// crash cleanup) waits for its turn on its own thread, never the caller's,
/// so it never ends the process the last one is still handing over, and
/// the last one never removes the new one's files.
static RUNTIME: Mutex<()> = Mutex::new(());

/// `pipewire` on `$PATH`.
pub fn find_program() -> Option<PathBuf> {
    crate::updates::find_program(PROGRAM)
}

/// What is wrong, when something is.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// No sound server to talk to.
    NoServer(String),
    /// No output device to play to.
    NoOutput,
    /// The process died; it is started again shortly.
    Retrying(String),
    /// It died too often, or couldn't start.
    GaveUp(String),
}

impl Problem {
    pub fn message(&self) -> String {
        match self {
            Problem::NoServer(_) => t("The equalizer needs PipeWire's sound server, which isn't answering").to_string(),
            Problem::NoOutput => t("No output to equalize; it starts when one appears").to_string(),
            Problem::Retrying(_) => t("The equalizer stopped; starting it again").to_string(),
            Problem::GaveUp(_) => t("The equalizer keeps stopping, so it was left off. Details are in the log").to_string(),
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            Problem::NoServer(d) | Problem::Retrying(d) | Problem::GaveUp(d) => Some(d),
            Problem::NoOutput => None,
        }
    }
}

/// What the equalizer is doing, for the panel and commands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The process runs and its sink exists.
    pub running: bool,
    /// The output device played to (its node name).
    pub target: Option<String>,
    /// That device's name as shown.
    pub target_name: Option<String>,
    pub problem: Option<Problem>,
}

/// The sound server, as the equalizer uses it (a fake in tests).
pub trait Audio {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    fn set_default(&mut self, sink: &str) -> Result<(), String>;
    /// Sets `params` (a `Props` value) on node `node`; `false` when it
    /// couldn't.
    fn set_live(&mut self, node: u32, params: &str) -> bool;
    /// Apps' streams (not the equalizer's own) playing to its sink.
    fn streams_on_equalizer(&mut self) -> Result<usize, String>;
    /// Waits `d` (the fake only counts).
    fn nap(&mut self, d: Duration);
}

/// The real sound server: the PulseAudio protocol for reading and the
/// default, `pw-cli` for live changes.
pub struct RealAudio {
    cli: Option<PathBuf>,
}

impl Audio for RealAudio {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        crate::audio::equalizer_snapshot()
    }

    fn set_default(&mut self, sink: &str) -> Result<(), String> {
        crate::audio::set_default_output(sink)
    }

    fn set_live(&mut self, node: u32, params: &str) -> bool {
        let Some(cli) = &self.cli else { return false };
        let out = std::process::Command::new(cli).args(["set-param", &node.to_string(), "Props", params]).stdin(std::process::Stdio::null()).output();
        match out {
            Ok(o) => o.status.success() && !String::from_utf8_lossy(&o.stderr).contains("rror"),
            Err(e) => {
                tracing::debug!("equalizer: {CLI}: {e}");
                false
            }
        }
    }

    fn streams_on_equalizer(&mut self) -> Result<usize, String> {
        crate::audio::streams_on_equalizer()
    }

    fn nap(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// One equalizer's state on its thread: generic over the process and the
/// sound server, so its decisions are tested without either.
pub struct Worker<S: Spawner, A: Audio> {
    pub sup: Supervisor<S>,
    pub audio: A,
    pub settings: EqualizerSettings,
    target: Option<String>,
    status: Status,
}

impl<S: Spawner, A: Audio> Worker<S, A> {
    pub fn new(sup: Supervisor<S>, audio: A, settings: EqualizerSettings) -> Self {
        Self { sup, audio, settings, target: None, status: Status::default() }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Ends a process and files a crashed shell left, and gives the
    /// default output back to the device it was taken from.
    pub fn clean_stale(&mut self) {
        let Some(back) = self.sup.clean_stale() else { return };
        if let Ok(snap) = self.audio.snapshot()
            && snap.default.as_deref() != Some(back.as_str())
            && snap.sink(&back).is_some_and(|s| !s.equalizer)
            && let Err(e) = self.audio.set_default(&back)
        {
            tracing::warn!("equalizer: giving the default output back to {back}: {e}");
        }
    }

    /// Brings everything in line with the settings and the sound server.
    pub fn reconcile(&mut self, now: Instant, events: &mut Vec<Event>) {
        let snap = match self.audio.snapshot() {
            Ok(s) => s,
            Err(e) => {
                self.status = Status { problem: Some(Problem::NoServer(e)), ..Status::default() };
                return;
            }
        };
        let Some(route) = route::decide(&snap, self.target.as_deref()) else {
            self.sup.apply(None, now, events);
            self.status = Status { problem: Some(Problem::NoOutput), ..Status::default() };
            return;
        };
        let (curve, preamp) = self.settings.effective(Some(&route.target));
        let description = t("Mandara equalizer");
        let text = conf::generate(&conf::Graph { gains: &curve.gains, preamp, target: &route.target, description });
        let applied = self.sup.apply(Some(Plan { key: route.target.clone(), conf: text }), now, events);
        if applied == Applied::Live {
            let live = snap.equalizer().and_then(|s| s.object_id).is_some_and(|node| self.audio.set_live(node, &conf::live_params(&curve.gains, preamp)));
            if !live {
                tracing::debug!("equalizer: live change not possible; restarting");
                self.sup.restart(now, events);
            }
        }
        self.target = Some(route.target.clone());
        // After a restart the snapshot still shows the old sink: wait for
        // the new one (its arrival is a server change, so this runs again).
        let sink = snap.equalizer().filter(|_| applied != Applied::Restarted);
        if self.sup.running_pid().is_some() {
            if route.take_default && sink.is_some() {
                // Written first, so a crash still gives the default back.
                self.sup.set_restore(Some(route.target.clone()));
                if let Err(e) = self.audio.set_default(conf::SINK_NAME) {
                    tracing::warn!("equalizer: making it the default output: {e}");
                }
            } else if sink.is_some() {
                self.sup.set_restore(Some(route.target.clone()));
            }
            if sink.is_none() && self.sup.running_since().is_some_and(|at| now.saturating_duration_since(at) >= SINK_TIMEOUT) {
                self.sup.fail(now, t("Its output didn't appear in time").to_string(), events);
            }
        }
        self.update_status(&snap, sink.is_some());
    }

    /// One turn of the thread's loop once its messages are read: notices
    /// deaths and due retries, and reconciles when something changed, or
    /// while a running process's sink hasn't shown up. No server event may
    /// ever come for that: it is failed after [`SINK_TIMEOUT`], and a sink
    /// that came before the mixer watch did is still picked up.
    pub fn step(&mut self, now: Instant, dirty: bool, events: &mut Vec<Event>) {
        self.tick(now, events);
        if dirty || !events.is_empty() || self.waiting_for_sink() {
            self.reconcile(now, events);
            self.note(events);
        }
    }

    /// A process runs, but its sink isn't in use yet.
    fn waiting_for_sink(&self) -> bool {
        self.sup.running_pid().is_some() && !self.status.running
    }

    /// Notices a dead process or a due retry.
    pub fn tick(&mut self, now: Instant, events: &mut Vec<Event>) {
        self.sup.tick(now, events);
    }

    fn update_status(&mut self, snap: &Snapshot, sink: bool) {
        let problem = match (self.sup.gave_up(), self.sup.retrying()) {
            (Some(reason), _) => Some(Problem::GaveUp(reason.to_string())),
            (None, true) => Some(Problem::Retrying(self.status.problem.as_ref().and_then(Problem::detail).unwrap_or_default().to_string())),
            _ => None,
        };
        let target_name = self.target.as_deref().and_then(|t| snap.sink(t)).map(|s| s.description.clone()).filter(|d| !d.is_empty());
        self.status = Status { running: self.sup.running_pid().is_some() && sink, target: self.target.clone(), target_name, problem };
    }

    /// Records what `events` say happened (deaths keep their reason).
    pub fn note(&mut self, events: &[Event]) {
        for e in events {
            match e {
                Event::Died { reason, .. } => self.status.problem = Some(Problem::Retrying(reason.clone())),
                Event::GaveUp(reason) | Event::SpawnFailed(reason) => self.status.problem = Some(Problem::GaveUp(reason.clone())),
                Event::Started(_) | Event::Stopped => {}
            }
        }
    }

    /// Stops: the default output goes back to the device first, the apps'
    /// sound follows it there (waited for, up to [`HANDOVER_WAIT`], so no
    /// player is paused as if its output were unplugged), then the process
    /// ends.
    pub fn stop(&mut self, events: &mut Vec<Event>) {
        if let Ok(snap) = self.audio.snapshot()
            && let Some(back) = route::give_back(&snap, self.sup.restore())
        {
            match self.audio.set_default(back) {
                Ok(()) => self.hand_over(),
                Err(e) => tracing::warn!("equalizer: giving the default output back to {back}: {e}"),
            }
        }
        self.sup.stop(events);
        self.target = None;
        self.status = Status::default();
    }

    /// Waits until no app plays to the equalizer's sink any more.
    fn hand_over(&mut self) {
        let mut waited = Duration::ZERO;
        while waited < HANDOVER_WAIT && self.audio.streams_on_equalizer().is_ok_and(|n| n > 0) {
            self.audio.nap(HANDOVER_POLL);
            waited += HANDOVER_POLL;
        }
    }
}

enum Msg {
    Settings(Box<EqualizerSettings>),
    /// The sound server changed (devices, default).
    Changed,
    /// Back from sleep: try again, whatever failed.
    Refresh,
    Stop,
}

/// The running equalizer: its thread, which owns the process. Dropping it
/// stops the equalizer (in the background).
pub struct Equalizer {
    tx: mpsc::Sender<Msg>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Equalizer {
    /// Starts the equalizer with `program` (from [`find_program`]);
    /// `on_status` is called from its thread whenever the status changes.
    pub fn start(program: PathBuf, settings: EqualizerSettings, on_status: impl Fn(Status) + Send + 'static) -> std::io::Result<Self> {
        Self::spawn(&RUNTIME, move |rx, tx| {
            let Some(settings) = asked_while_waiting(&rx, settings) else { return };
            let sup = Supervisor::new(process::Real, Files::runtime(), program);
            let audio = RealAudio { cli: crate::updates::find_program(CLI) };
            let worker = Worker::new(sup, audio, settings);
            run(worker, rx, tx, &on_status);
        })
    }

    /// Runs `body` on the equalizer's thread once it holds `files`, the
    /// lease on the runtime files.
    fn spawn(files: &'static Mutex<()>, body: impl FnOnce(mpsc::Receiver<Msg>, mpsc::Sender<Msg>) + Send + 'static) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let events_tx = tx.clone();
        let thread = std::thread::Builder::new().name("mandara-equalizer".into()).spawn(move || {
            let _turn = files.lock().unwrap_or_else(PoisonError::into_inner);
            body(rx, events_tx);
        })?;
        Ok(Self { tx, thread: Some(thread) })
    }

    pub fn set(&self, settings: EqualizerSettings) {
        let _ = self.tx.send(Msg::Settings(Box::new(settings)));
    }

    /// Back from sleep.
    pub fn refresh(&self) {
        let _ = self.tx.send(Msg::Refresh);
    }

    /// Stops it, waiting up to `wait` for the default output to be given
    /// back and the process to end (shell exit); `None` doesn't wait.
    pub fn stop(mut self, wait: Option<Duration>) {
        let _ = self.tx.send(Msg::Stop);
        let (Some(wait), Some(thread)) = (wait, self.thread.take()) else { return };
        let until = Instant::now() + wait;
        while !thread.is_finished() && Instant::now() < until {
            std::thread::sleep(STOP_POLL);
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

impl Drop for Equalizer {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
    }
}

/// What was asked while the thread waited for its turn: `None` when it
/// was stopped already (nothing starts), else the latest settings.
fn asked_while_waiting(rx: &mpsc::Receiver<Msg>, mut settings: EqualizerSettings) -> Option<EqualizerSettings> {
    for msg in rx.try_iter() {
        match msg {
            Msg::Stop => return None,
            Msg::Settings(s) => settings = *s,
            Msg::Changed | Msg::Refresh => {}
        }
    }
    Some(settings)
}

fn run<S: Spawner, A: Audio>(mut w: Worker<S, A>, rx: mpsc::Receiver<Msg>, tx: mpsc::Sender<Msg>, on_status: &dyn Fn(Status)) {
    let alive = Arc::new(AtomicBool::new(true));
    let mut events = Vec::new();
    w.clean_stale();
    w.reconcile(Instant::now(), &mut events);
    w.note(&events);
    on_status(w.status().clone());
    {
        let alive = alive.clone();
        crate::audio::watch_mixer(move || alive.load(Ordering::Relaxed), move || tx.send(Msg::Changed).is_ok());
    }
    loop {
        let now = Instant::now();
        let wait = w.sup.retry_at().map_or(CHECK_EVERY, |at| at.saturating_duration_since(now).min(CHECK_EVERY));
        let first = rx.recv_timeout(wait);
        let mut dirty = false;
        let mut stop = matches!(first, Err(mpsc::RecvTimeoutError::Disconnected));
        // Coalesce: only the latest settings count.
        for msg in first.ok().into_iter().chain(std::iter::from_fn(|| rx.try_recv().ok())) {
            match msg {
                Msg::Settings(s) => {
                    w.settings = *s;
                    dirty = true;
                }
                Msg::Changed => dirty = true,
                Msg::Refresh => {
                    w.sup.retry_now();
                    dirty = true;
                }
                Msg::Stop => stop = true,
            }
        }
        events.clear();
        if stop {
            alive.store(false, Ordering::Relaxed);
            w.stop(&mut events);
            on_status(Status::default());
            return;
        }
        let before = w.status().clone();
        w.step(Instant::now(), dirty, &mut events);
        if *w.status() != before {
            on_status(w.status().clone());
        }
    }
}

/// After a crash of the shell while the equalizer was on: gives the default
/// output back and removes the leftovers, even if the equalizer is off now.
/// Only a file check when there is nothing to clean.
pub fn clean_after_crash() {
    clean_after_crash_in(&Files::runtime());
}

fn clean_after_crash_in(files: &Files) {
    if !files.state.exists() && !files.conf.exists() {
        return;
    }
    let files = files.clone();
    let _ = std::thread::Builder::new().name("mandara-equalizer-cleanup".into()).spawn(move || {
        let _turn = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
        let sup = Supervisor::new(process::Real, files, Path::new(PROGRAM).to_path_buf());
        let mut w = Worker::new(sup, RealAudio { cli: None }, EqualizerSettings::default());
        w.clean_stale();
    });
}

#[cfg(test)]
mod tests;
