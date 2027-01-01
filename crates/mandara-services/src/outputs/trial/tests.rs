use std::sync::atomic::AtomicUsize;

use async_executor::Executor;
use mandara_config::outputs::DisplaysConfig;

use super::*;
use crate::outputs::{tests::head, way_back::{Store, Unnoted}};

/// The countdown of every test here.
const WAIT: Duration = Duration::from_secs(15);
const SECOND: Duration = Duration::from_secs(1);
const MOMENT: Duration = Duration::from_millis(1);

type OnChange = Box<dyn FnMut(Vec<Head>) + Send>;

/// Someone who follows the monitors.
struct Watcher {
    on_change: OnChange,
    connected: Connected,
    /// Closes when the watch is let go.
    held: Receiver<()>,
}

/// Monitors that take whatever a compositor would, on a clock of their own:
/// time passes when a test says so.
struct Desk {
    heads: Mutex<Vec<Head>>,
    /// Arrangements still to refuse.
    refuse: AtomicUsize,
    /// Arrangements still to come too late, as the monitors changed.
    outdated: AtomicUsize,
    /// How often no monitor is still seen.
    unseen: AtomicUsize,
    /// Whether the monitors can't be followed.
    unwatchable: AtomicBool,
    lid_closed: AtomicBool,
    watchers: Mutex<Vec<Watcher>>,
    now: Mutex<Instant>,
    sleepers: Mutex<Vec<(Instant, Sender<()>)>>,
    /// Whether a monitor comes back as it was arranged last, as with
    /// compositors that keep what was applied.
    remembers: AtomicBool,
    remembered: Mutex<Vec<Head>>,
    /// Arrangements to take without an answer in time.
    unanswered: AtomicUsize,
    /// What these come to, some time.
    landing: Mutex<Option<Vec<Head>>>,
    /// Whether the compositor answers nothing.
    frozen: AtomicBool,
    /// Those who wait until it does, and those who wait for the end of
    /// another process' change.
    waiting: Mutex<Vec<Sender<()>>>,
    /// Runs while the screens change, or refuse to.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Where the way back is noted.
    folder: tempfile::TempDir,
    /// When something tried to arrange the monitors, and whether it could.
    tries: Mutex<Vec<(Instant, bool)>>,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            heads: Mutex::default(),
            refuse: AtomicUsize::new(0),
            outdated: AtomicUsize::new(0),
            unseen: AtomicUsize::new(0),
            unwatchable: AtomicBool::new(false),
            lid_closed: AtomicBool::new(false),
            remembers: AtomicBool::new(false),
            remembered: Mutex::default(),
            unanswered: AtomicUsize::new(0),
            landing: Mutex::default(),
            frozen: AtomicBool::new(false),
            waiting: Mutex::default(),
            meanwhile: Mutex::default(),
            watchers: Mutex::default(),
            now: Mutex::new(Instant::now()),
            sleepers: Mutex::default(),
            folder: tempfile::tempdir().unwrap(),
            tries: Mutex::default(),
        }
    }
}

impl Desk {
    fn undo_file(&self) -> std::path::PathBuf {
        self.folder.path().join("undo.json")
    }

    /// Something happened that others may wait for.
    fn wake(&self) {
        self.waiting.lock().clear();
    }

    /// Until [`Self::wake`].
    async fn woken(&self) {
        let (tx, woken) = async_channel::bounded(1);
        self.waiting.lock().push(tx);
        let _: Result<(), _> = woken.recv().await;
    }

    /// The compositor answers nothing for `true`, and everything again after.
    fn freeze(&self, frozen: bool) {
        self.frozen.store(frozen, Ordering::SeqCst);
        self.wake();
    }

    fn answers(&self) -> Result<(), String> {
        if self.frozen.load(Ordering::SeqCst) { Err("no answer".into()) } else { Ok(()) }
    }

    fn arranged(&self, heads: Vec<Head>) {
        let mut remembered = self.remembered.lock();
        remembered.retain(|known| !heads.iter().any(|h| h.name == known.name));
        remembered.extend(heads.iter().cloned());
        *self.heads.lock() = heads;
    }

    /// The displays that are on, and their scale.
    fn on(&self) -> Vec<(String, f64)> {
        self.heads.lock().iter().filter(|h| h.enabled).map(|h| (h.name.clone(), h.scale)).collect()
    }
}

/// One that arranges a desk's monitors. What it started runs when a test
/// says so.
struct Process {
    desk: Arc<Desk>,
    store: Mutex<Option<Store>>,
    tasks: Executor<'static>,
}

impl Process {
    fn start(desk: &Arc<Desk>) -> Arc<Self> {
        Arc::new(Self { desk: desk.clone(), store: Mutex::new(Some(Store::new(desk.undo_file(), None))), tasks: Executor::new() })
    }
}

impl std::ops::Deref for Process {
    type Target = Desk;
    fn deref(&self) -> &Desk {
        &self.desk
    }
}

fn take_one(left: &AtomicUsize) -> bool {
    left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
}

impl Screens for Arc<Process> {
    type Watch = Sender<()>;

    fn heads(&self) -> Result<Vec<Head>, String> {
        self.answers()?;
        Ok(if take_one(&self.unseen) { Vec::new() } else { self.heads.lock().clone() })
    }

    fn apply(&self, configs: &[OutputConfig], first: &mut dyn FnMut(&[Head]) -> Result<(), String>) -> Result<Vec<Head>, Unapplied> {
        self.answers()?;
        let before = self.heads.lock().clone();
        let planned = plan(&before, configs)?;
        first(&before)?;
        if take_one(&self.outdated) {
            return Err(Unapplied { error: "changed meanwhile".into(), in_doubt: false, outdated: true });
        }
        let refused = take_one(&self.refuse);
        self.tries.lock().push((self.now(), !refused));
        if refused {
            let meanwhile = self.meanwhile.lock().take();
            if let Some(meanwhile) = meanwhile {
                meanwhile();
            }
            return Err("not now".to_string().into());
        }
        let mut heads = before.clone();
        for (head, planned) in heads.iter_mut().zip(planned) {
            head.enabled = matches!(planned, Planned::Enable { .. });
            if let Planned::Enable { mode, scale, .. } = planned {
                head.scale = scale;
                if let PlannedMode::Listed(i) = mode {
                    head.current_mode = Some(i);
                }
            }
        }
        if take_one(&self.unanswered) {
            *self.landing.lock() = Some(heads);
            return Err(Unapplied { error: "no answer".into(), in_doubt: true, outdated: false });
        }
        // A compositor does one thing after the other: with this answered,
        // nothing older is still to come.
        self.landing.lock().take();
        self.arranged(heads);
        let meanwhile = self.meanwhile.lock().take();
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        Ok(before)
    }

    fn watch(&self, mut on_change: OnChange) -> Result<Sender<()>, String> {
        if self.unwatchable.load(Ordering::SeqCst) {
            return Err("no".into());
        }
        let (guard, held) = async_channel::bounded(1);
        let mut connected = Connected::default();
        let heads = self.heads.lock().clone();
        connected.changed(&heads);
        on_change(heads);
        self.watchers.lock().push(Watcher { on_change, connected, held });
        Ok(guard)
    }

    fn lid_closed(&self) -> bool {
        self.lid_closed.load(Ordering::SeqCst)
    }

    fn note(&self, way_back: Option<&WayBack>) -> Result<(), Unnoted> {
        let noted = self.store.lock().as_ref().unwrap().note(way_back);
        self.wake();
        noted
    }

    fn left_behind(&self) -> Result<Option<WayBack>, Unnoted> {
        self.store.lock().as_ref().unwrap().left_behind()
    }

    /// As [`Store::wait`], which would keep the one thread here.
    async fn end_elsewhere(&self) -> Option<Vec<OutputConfig>> {
        let mut before = Vec::new();
        while let Ok(file) = std::fs::File::open(self.undo_file()) {
            if let Ok(noted) = serde_json::from_reader::<_, WayBack>(&file) {
                before = noted.before;
            }
            if file.try_lock_shared().is_ok() {
                break;
            }
            self.woken().await;
        }
        Some(before)
    }

    async fn answer(&self) {
        while self.answers().is_err() {
            self.woken().await;
        }
    }

    fn now(&self) -> Instant {
        *self.now.lock()
    }

    fn sleep_until(&self, at: Instant) -> impl Future<Output = ()> + Send {
        let (tx, rx) = async_channel::bounded(1);
        if at > self.now() {
            self.sleepers.lock().push((at, tx));
        }
        async move {
            let _ = rx.recv().await;
        }
    }

    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn(task).detach();
    }

    async fn unblock<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> T {
        work()
    }

    async fn queue<T: Send + 'static>(&self, work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
        work()
    }
}

/// Generic, as the compiler can't tell for one kind of screens that the
/// task may move between threads.
fn follow<S: Screens>(
    trials: &'static Trials<S>,
    heads: Receiver<Vec<Head>>,
    stop: Arc<AtomicBool>,
    matching: impl FnMut(&BTreeSet<String>) -> Option<DisplayProfile> + Send + 'static,
    applied: impl FnMut(DisplayProfile, Applied) + Send + 'static,
) {
    trials.screens.spawn(trials.follow(heads, stop, matching, applied));
}

/// Generic for the same reason.
fn restore<S: Screens>(trials: &'static Trials<S>, saved: Vec<OutputConfig>) {
    let restored = trials.restore(saved, None, trials.revision());
    trials.screens.spawn(async move { restored.await.unwrap() });
}

/// Generic for the same reason. Lets go of `ended` once it is done.
fn finish<S: Screens>(trials: &'static Trials<S>, ended: Sender<()>) {
    trials.screens.spawn(async move {
        trials.finish().await;
        drop(ended);
    });
}

/// A shell with saved profiles following a desk's monitors.
struct Rig {
    desk: Arc<Desk>,
    process: Arc<Process>,
    trials: &'static Trials<Arc<Process>>,
    stop: Arc<AtomicBool>,
    /// Keeps the shell's own watch.
    follower: Option<Sender<()>>,
    applied: Receiver<String>,
    profiles: Vec<DisplayProfile>,
}

impl Rig {
    fn new(heads: Vec<Head>, profiles: Vec<DisplayProfile>) -> Self {
        Self::matching(heads, profiles, |_, _| {})
    }

    /// `found` runs once a profile was picked, before it is applied.
    fn matching(heads: Vec<Head>, profiles: Vec<DisplayProfile>, found: impl FnMut(&'static Trials<Arc<Process>>, &str) + Send + 'static) -> Self {
        // Nothing was connected yet, so no profile applied.
        let rig = Self::start(&Arc::new(Desk::default()), profiles, found);
        rig.quiet();
        *rig.desk.heads.lock() = heads.clone();
        for watcher in rig.desk.watchers.lock().iter_mut() {
            watcher.connected.changed(&heads);
        }
        rig
    }

    fn start(desk: &Arc<Desk>, profiles: Vec<DisplayProfile>, mut found: impl FnMut(&'static Trials<Arc<Process>>, &str) + Send + 'static) -> Self {
        let process = Process::start(desk);
        let trials: &'static Trials<Arc<Process>> = Box::leak(Box::new(Trials::new(process.clone())));
        let (tx, rx) = async_channel::bounded(1);
        let displays = DisplaysConfig { profiles: profiles.iter().filter(|p| !p.is_saved_arrangement()).cloned().collect(), ..Default::default() };
        let stop = Arc::new(AtomicBool::new(false));
        let (done, applied) = async_channel::unbounded();
        let saved = profiles.iter().find(|p| p.is_saved_arrangement()).cloned();
        let matching = move |connected: &BTreeSet<String>| {
            let profile = displays.matching_profile(connected).cloned().or_else(|| saved.clone());
            profile.inspect(|p| found(trials, &p.name))
        };
        follow(trials, rx, stop.clone(), matching, move |profile, _| {
            let _ = done.try_send(profile.name);
        });
        let follower = process.watch(Box::new(move |heads| {
            let _ = tx.force_send(heads);
        }));
        Self { desk: desk.clone(), process, trials, stop, follower: follower.ok(), applied, profiles }
    }

    /// Another process beside this one, that follows nothing.
    fn beside(&self) -> Self {
        let rig = Self::start(&self.desk, Vec::new(), |_, _| {});
        rig.quiet();
        rig
    }

    /// The process ends, whatever it was doing.
    fn ends(&mut self) {
        self.follower = None;
        self.process.store.lock().take();
        while let Some(task) = self.desk.sleepers.lock().pop() {
            drop(task);
        }
        self.desk.wake();
    }

    /// The shell ends and starts again.
    fn restart(&mut self) {
        self.ends();
        *self = Self::start(&self.desk, self.profiles.clone(), |_, _| {});
        self.trials.resume();
        self.quiet();
    }

    /// Ends the process as Studio does once its window is closed; closes
    /// when it may.
    fn close(&self) -> Receiver<()> {
        let (tx, may_end) = async_channel::bounded(1);
        finish(self.trials, tx);
        self.quiet();
        may_end
    }

    /// The compositor gets to what it gave no answer for.
    fn lands(&self) {
        let heads = self.desk.landing.lock().take().expect("something on its way");
        self.desk.arranged(heads);
    }

    /// The process ends while the screens change to `configs`, which they do.
    fn dies_during(&mut self, configs: &[OutputConfig]) {
        *self.desk.meanwhile.lock() = Some(Box::new(|| std::panic::resume_unwind(Box::new("the end"))));
        let (trials, configs) = (self.trials, configs.to_vec());
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trials.try_change(&configs, WAIT))).unwrap_err();
        self.ends();
    }

    /// Runs everything that can run without time passing.
    fn quiet(&self) {
        while self.process.tasks.try_tick() {}
    }

    /// Lets time pass, from one thing that waits for it to the next.
    fn pass(&self, time: Duration) {
        self.quiet();
        let end = self.now() + time;
        while let Some(next) = self.due().filter(|at| *at <= end) {
            *self.desk.now.lock() = next;
            self.desk.sleepers.lock().retain(|(at, _)| *at > next);
            self.quiet();
        }
        *self.desk.now.lock() = end;
    }

    fn now(&self) -> Instant {
        self.process.now()
    }

    /// When something waits to go on.
    fn due(&self) -> Option<Instant> {
        let mut sleepers = self.desk.sleepers.lock();
        sleepers.retain(|(_, tx)| !tx.is_closed());
        sleepers.iter().map(|(at, _)| *at).min()
    }

    /// The monitors are `heads` from now on, and nobody heard.
    fn silently(&self, heads: Vec<Head>) {
        *self.desk.heads.lock() = heads;
    }

    /// The monitors are `heads` from now on, new ones as the compositor
    /// remembers them.
    fn plug(&self, heads: Vec<Head>) {
        self.connect(self.recalled(heads));
    }

    fn recalled(&self, mut heads: Vec<Head>) -> Vec<Head> {
        if self.desk.remembers.load(Ordering::SeqCst) {
            let here = self.desk.heads.lock().clone();
            let remembered = self.desk.remembered.lock().clone();
            for head in heads.iter_mut().filter(|h| !here.iter().any(|other| other.name == h.name)) {
                if let Some(known) = remembered.iter().find(|known| known.name == head.name) {
                    *head = known.clone();
                }
            }
        }
        heads
    }

    fn connect(&self, heads: Vec<Head>) {
        self.silently(heads.clone());
        let mut watchers = self.desk.watchers.lock();
        watchers.retain(|w| !w.held.is_closed());
        for watcher in watchers.iter_mut() {
            if watcher.connected.changed(&heads) {
                (watcher.on_change)(heads.clone());
            }
        }
        drop(watchers);
        self.quiet();
    }

    fn refuse(&self, times: usize) {
        self.desk.refuse.store(times, Ordering::SeqCst);
    }

    fn test(&self, configs: &[OutputConfig]) {
        self.trials.try_change(configs, WAIT).unwrap();
        self.quiet();
    }

    fn keep(&self) -> bool {
        let kept = self.trials.confirm_and_snapshot().unwrap().is_some();
        self.quiet();
        kept
    }

    fn revert(&self) -> Result<bool, String> {
        let reverted = self.trials.revert_now();
        self.quiet();
        reverted
    }

    fn apply(&self, configs: &[OutputConfig]) -> Result<(), String> {
        let applied = self.trials.apply_and_snapshot(configs).map(|_| ());
        self.quiet();
        applied
    }

    fn on(&self) -> Vec<(String, f64)> {
        self.desk.on()
    }

    /// The seconds from `start` at which something tried to arrange the
    /// monitors since the last time this was asked.
    fn tries(&self, start: Instant) -> Vec<u64> {
        std::mem::take(&mut *self.desk.tries.lock()).into_iter().map(|(at, _)| at.duration_since(start).as_secs()).collect()
    }

    /// The profiles that applied themselves since the last time this was
    /// asked.
    fn profiles(&self) -> Vec<String> {
        std::iter::from_fn(|| self.applied.try_recv().ok()).collect()
    }
}

fn is_on(name: &str, scale: f64) -> Vec<(String, f64)> {
    vec![(name.to_string(), scale)]
}

fn off(name: &str) -> Head {
    Head { enabled: false, current_mode: None, scale: 0.0, ..head(name) }
}

/// The same make, model and serial number as [`head`]`("DP-1")`.
fn twin(name: &str) -> Head {
    Head { name: name.into(), ..head("DP-1") }
}

fn scaled(name: &str, scale: f32) -> OutputConfig {
    OutputConfig { scale: Some(scale), ..head(name).to_config() }
}

fn profile(name: &str, outputs: Vec<OutputConfig>) -> DisplayProfile {
    DisplayProfile::new(name.into(), outputs)
}

/// Profiles for the laptop alone and docked.
fn profiles() -> Vec<DisplayProfile> {
    vec![
        profile("Laptop", vec![scaled("eDP-1", 1.25)]),
        profile("Docked", vec![scaled("DP-1", 1.75), OutputConfig { enabled: false, ..off("eDP-1").to_config() }]),
    ]
}

/// A docked laptop with its panel off, trying the monitor at twice the size.
fn docked(profiles: Vec<DisplayProfile>) -> Rig {
    let rig = Rig::new(vec![head("DP-1"), off("eDP-1")], profiles);
    rig.test(&[scaled("DP-1", 2.0)]);
    assert_eq!(rig.on(), is_on("DP-1", 2.0));
    rig
}

// ── The countdown ───────────────────────────────────────────────────────────

#[test]
fn a_change_nobody_keeps_is_undone_when_its_time_is_up() {
    let rig = docked(Vec::new());
    rig.pass(WAIT - MOMENT);
    assert_eq!((rig.on(), rig.trials.state(), rig.trials.remaining()), (is_on("DP-1", 2.0), TestState::Counting, Some(MOMENT)));
    rig.pass(MOMENT);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
    assert!(rig.due().is_none() && rig.desk.watchers.lock().iter().filter(|w| !w.held.is_closed()).count() == 1, "nothing of it is left running");
    assert_eq!(rig.revert(), Ok(false), "nothing to undo any more");
}

#[test]
fn undoing_is_tried_four_times_and_the_way_back_stays_at_hand() {
    let rig = docked(Vec::new());
    let start = rig.now();
    rig.tries(start);
    rig.refuse(usize::MAX);
    rig.pass(WAIT + SECOND * 3);
    assert_eq!((rig.trials.state(), rig.trials.testing()), (TestState::Reverting, true), "it can still be undone");
    rig.pass(WAIT);
    assert_eq!(rig.tries(start), [15, 16, 18, 22], "then it stops");
    assert_eq!((rig.trials.state(), rig.trials.testing(), rig.trials.remaining()), (TestState::Failed, false, None));
    assert!(rig.due().is_none());
    // By hand it is tried again, as often as someone likes.
    assert!(rig.revert().is_err());
    assert_eq!(rig.trials.state(), TestState::Failed);
    rig.refuse(0);
    assert_eq!(rig.revert(), Ok(true));
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

/// Four attempts take a frozen compositor about half a minute.
#[test]
fn a_frozen_compositor_undoes_the_change_when_it_answers_again() {
    let rig = docked(Vec::new());
    rig.desk.freeze(true);
    rig.pass(WAIT * 20);
    assert_eq!((rig.on(), rig.trials.state(), rig.due()), (is_on("DP-1", 2.0), TestState::Reverting, None), "no timer goes on");
    assert!(!rig.trials.testing(), "nothing waits for it");
    rig.desk.freeze(false);
    rig.quiet();
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));

    // One more try, and no other.
    let rig = docked(Vec::new());
    rig.desk.freeze(true);
    rig.pass(WAIT * 2);
    rig.tries(rig.now());
    rig.refuse(usize::MAX);
    rig.desk.freeze(false);
    rig.pass(WAIT * 2);
    assert_eq!((rig.tries(rig.now()).len(), rig.trials.state(), rig.due()), (1, TestState::Failed, None));
    rig.refuse(0);
    assert_eq!(rig.trials.dismiss(), Ok(true));
    rig.desk.freeze(true);
    rig.desk.freeze(false);
    rig.pass(WAIT * 2);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Idle), "dismissed");
}

#[test]
fn a_monitor_that_is_back_during_a_freeze_is_as_it_was_after_it() {
    let rig = docked(Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    rig.desk.freeze(true);
    rig.plug(vec![head("eDP-1"), head("DP-1")]);
    rig.pass(WAIT * 2);
    assert_eq!((rig.on()[1].1, rig.due()), (2.0, None));
    rig.desk.freeze(false);
    rig.quiet();
    assert_eq!(rig.on()[1], ("DP-1".to_string(), 1.5));
}

#[test]
fn a_frozen_compositor_undoes_nothing_once_something_new_was_arranged() {
    let rig: &'static Rig = Box::leak(Box::new(docked(Vec::new())));
    rig.desk.freeze(true);
    rig.pass(WAIT * 2);
    // Faster than the undoing.
    rig.desk.frozen.store(false, Ordering::SeqCst);
    assert_eq!(rig.trials.apply_and_snapshot(&[scaled("DP-1", 1.0)]).map(|_| ()), Ok(()));
    rig.desk.freeze(false);
    rig.pass(WAIT);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.0), TestState::Idle));
}

/// Studio ended while the compositor was frozen.
#[test]
fn a_shell_that_starts_undoes_what_a_frozen_compositor_kept() {
    let mut rig = docked(Vec::new());
    rig.desk.freeze(true);
    rig.pass(WAIT * 2);
    rig.ends();
    rig.desk.freeze(false);
    rig.restart();
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn an_arrangement_someone_asks_for_clears_the_way_back_once_it_is_on_the_screens() {
    let rig = docked(Vec::new());
    rig.refuse(usize::MAX);
    rig.pass(WAIT * 2);
    assert!(rig.apply(&[scaled("DP-1", 1.0)]).is_err());
    assert!(rig.trials.can_revert(), "refused: nothing changed");
    assert!(rig.trials.try_change(&[scaled("DP-1", 1.0)], WAIT).is_err() && rig.trials.can_revert());
    rig.refuse(0);
    assert_eq!(rig.apply(&[scaled("DP-1", 1.0)]), Ok(()));
    assert_eq!((rig.on(), rig.trials.can_revert(), rig.trials.state()), (is_on("DP-1", 1.0), false, TestState::Idle));
}

#[test]
fn a_test_after_giving_up_restores_what_was_on_the_screens_by_then() {
    let gave_up = || {
        let rig = docked(Vec::new());
        rig.refuse(usize::MAX);
        rig.pass(WAIT * 2);
        rig.refuse(0);
        rig
    };
    let rig = gave_up();
    rig.test(&[scaled("DP-1", 1.0)]);
    rig.pass(WAIT);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Reverted), "days may have passed");
    // Nobody works with screens that are dark.
    let rig = gave_up();
    rig.silently(vec![off("DP-1")]);
    rig.test(&[scaled("DP-1", 1.0)]);
    rig.pass(WAIT);
    assert_eq!(rig.on(), is_on("DP-1", 1.5));
    // One that is refused leaves the first at hand.
    let rig = gave_up();
    rig.refuse(1);
    assert!(rig.trials.try_change(&[scaled("DP-1", 1.0)], WAIT).is_err());
    assert_eq!((rig.trials.state(), rig.revert(), rig.on()), (TestState::Failed, Ok(true), is_on("DP-1", 1.5)));
}

#[test]
fn what_could_not_be_restored_can_be_dismissed() {
    let mut rig = docked(Vec::new());
    assert!(!rig.trials.dismiss().unwrap() && rig.trials.testing(), "a test isn't");
    rig.refuse(usize::MAX);
    rig.pass(WAIT * 2);
    rig.refuse(0);
    // The shell started again meanwhile.
    rig.restart();
    assert_eq!((rig.trials.dismiss(), rig.trials.dismiss()), (Ok(true), Ok(false)));
    assert_eq!((rig.trials.state(), rig.revert(), rig.on()), (TestState::Idle, Ok(false), is_on("DP-1", 2.0)));
    assert!(!rig.desk.undo_file().exists());
}

#[test]
fn dismissing_it_still_restores_a_monitor_that_is_away() {
    let rig = Rig::new(vec![head("DP-1"), head("eDP-1")], Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.test(&[scaled("DP-1", 2.0), scaled("eDP-1", 2.0)]);
    rig.refuse(usize::MAX);
    rig.pass(WAIT * 2);
    rig.refuse(0);
    rig.plug(vec![Head { scale: 2.0, ..head("eDP-1") }]);
    assert_eq!(rig.trials.dismiss(), Ok(true));
    let here = rig.desk.heads.lock().clone();
    rig.plug([here, vec![head("DP-1")]].concat());
    assert_eq!(rig.on(), [("eDP-1".to_string(), 2.0), ("DP-1".to_string(), 1.5)]);
}

#[test]
fn an_arrangement_is_saved_only_once_it_is_chosen() {
    let rig = docked(Vec::new());
    assert_eq!(rig.trials.heads_to_save().unwrap_err(), still_testing());
    rig.refuse(usize::MAX);
    rig.pass(WAIT);
    assert_eq!(rig.trials.heads_to_save().unwrap_err(), still_testing(), "it is being undone");
    rig.pass(WAIT);
    assert_eq!(rig.trials.heads_to_save().unwrap().len(), 2, "what couldn't be undone may be what someone wants");
    rig.refuse(0);
    rig.test(&[scaled("DP-1", 1.0)]);
    assert!(rig.keep() && rig.trials.heads_to_save().is_ok());
}

#[test]
fn what_was_kept_stays_on_a_monitor_that_went_before_that_too() {
    let mut rig = Rig::new(vec![head("DP-1"), head("eDP-1")], Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.test(&[OutputConfig { enabled: false, ..off("DP-1").to_config() }]);
    rig.plug(vec![head("eDP-1")]);
    assert!(rig.keep() && !rig.desk.undo_file().exists());
    rig.restart();
    rig.plug(vec![head("eDP-1"), head("DP-1")]);
    assert_eq!(rig.on(), is_on("eDP-1", 1.5));
}

#[test]
fn no_test_begins_without_a_way_back_on_disk() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    std::fs::create_dir(rig.desk.undo_file().with_extension("new")).unwrap();
    rig.trials.try_change(&[scaled("DP-1", 2.0)], WAIT).unwrap_err();
    assert_eq!((rig.on(), rig.trials.state(), rig.tries(rig.now())), (is_on("DP-1", 1.5), TestState::Idle, Vec::new()));
}

// ── A compositor that takes its time ────────────────────────────────────────

#[test]
fn a_change_that_is_answered_too_late_is_on_trial_like_any_other() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.desk.unanswered.store(1, Ordering::SeqCst);
    rig.test(&[scaled("DP-1", 2.0)]);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Counting), "not there yet");
    rig.pass(SECOND * 3);
    rig.lands();
    assert_eq!(rig.on(), is_on("DP-1", 2.0));
    rig.pass(WAIT);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn a_change_is_kept_only_once_it_is_on_the_screens() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.desk.unanswered.store(1, Ordering::SeqCst);
    rig.test(&[scaled("DP-1", 2.0)]);
    rig.trials.confirm_and_snapshot().unwrap_err();
    assert_eq!(rig.trials.state(), TestState::Counting);
    // Another monitor that came doesn't show it either.
    rig.plug(vec![head("DP-1"), head("eDP-1")]);
    rig.trials.confirm_and_snapshot().unwrap_err();
    // The compositor made something of its own of it.
    *rig.desk.landing.lock() = Some(vec![Head { scale: 1.875, x: 10, ..head("DP-1") }]);
    rig.lands();
    assert!(rig.keep());
    rig.pass(WAIT);
    assert_eq!(rig.on(), is_on("DP-1", 1.875));
}

#[test]
fn what_cannot_be_seen_on_the_screens_does_not_keep_anyone_waiting() {
    let screen = Head { adaptive_sync: Some(false), ..head("DP-1") };
    let rig = Rig::new(vec![screen.clone()], Vec::new());
    rig.desk.unanswered.store(1, Ordering::SeqCst);
    rig.test(&[OutputConfig { vrr: Some(VrrMode::On), ..screen.to_config() }]);
    assert!(rig.keep());
}

#[test]
fn only_the_adaptive_sync_someone_chose_is_kept() {
    // It syncs for fullscreen windows, and none shows: that isn't off.
    let screen = Head { adaptive_sync: Some(false), ..head("DP-1") };
    let kept = |changes: &[OutputConfig]| {
        let rig = Rig::new(vec![screen.clone()], Vec::new());
        changes.iter().for_each(|change| rig.test(std::slice::from_ref(change)));
        rig.trials.confirm_and_snapshot().unwrap().unwrap().arrangement()[0].vrr
    };
    let larger = OutputConfig { scale: Some(2.0), ..screen.to_config() };
    assert_eq!(kept(std::slice::from_ref(&larger)), None);
    for vrr in [VrrMode::Off, VrrMode::On, VrrMode::Fullscreen] {
        let asked = OutputConfig { vrr: Some(vrr), ..screen.to_config() };
        assert_eq!(kept(std::slice::from_ref(&asked)), Some(vrr));
        assert_eq!(kept(&[asked, larger.clone()]), Some(vrr), "a change after it leaves it");
    }
}

#[test]
fn a_monitor_back_without_its_adaptive_sync_or_its_own_rate_is_not_restored() {
    let screen = Head { adaptive_sync: Some(false), ..head("DP-1") };
    let restored = |head: &Head, asked: &OutputConfig| restored(std::slice::from_ref(head), std::slice::from_ref(asked));
    let plain = screen.to_config();
    let synced = OutputConfig { vrr: Some(VrrMode::On), ..plain.clone() };
    assert!(restored(&screen, &plain));
    assert!(!restored(&screen, &synced));
    assert!(restored(&Head { adaptive_sync: Some(true), ..screen.clone() }, &synced));
    assert!(restored(&Head { adaptive_sync: None, ..screen.clone() }, &synced), "it has none to give");
    // 75 Hz isn't one it lists.
    let faster = OutputConfig { width: Some(1920), height: Some(1080), refresh_mhz: Some(75_000), ..plain };
    let at = |refresh_mhz: i32| {
        let mut modes = screen.modes.clone();
        modes.push(Mode { width: 1920, height: 1080, refresh_mhz, preferred: false });
        Head { current_mode: Some(modes.len() - 1), modes, ..screen.clone() }
    };
    assert!(!restored(&at(60_000), &faster));
    assert!(restored(&at(74_973), &faster), "computed modes come close");
}

#[test]
fn a_monitor_that_left_and_returned_in_one_step_is_noticed() {
    let mut connected = Connected::default();
    let as_kept = [Head { scale: 2.0, ..head("DP-1") }];
    connected.returned(1, &as_kept);
    assert!(!connected.returned(1, &[head("DP-1")]), "a change to one that stayed");
    assert!(!connected.returned(2, &[head("DP-1")]), "back as it was");
    assert!(connected.returned(3, &as_kept));
}

#[test]
fn the_screens_show_an_arrangement_or_they_do_not() {
    let screen = Head { scale: 1.0 + 1.0 / 3.0, ..head("DP-1") };
    let asked = OutputConfig { scale: Some(1.33), ..screen.to_config() };
    let shows = |head: &Head, asked: &OutputConfig| shows(std::slice::from_ref(head), std::slice::from_ref(asked));
    assert!(shows(&screen, &asked), "rounded");
    let differ = [
        OutputConfig { scale: Some(1.25), ..asked.clone() },
        OutputConfig { refresh_mhz: Some(30_000), ..asked.clone() },
        OutputConfig { width: Some(1920), height: Some(1080), ..asked.clone() },
        OutputConfig { width: Some(1000), height: Some(1000), refresh_mhz: None, ..asked.clone() },
        OutputConfig { transform: Some(Transform::Rotate90), ..asked.clone() },
        OutputConfig { x: Some(10), ..asked.clone() },
        OutputConfig { enabled: false, ..asked.clone() },
    ];
    for other in differ {
        assert!(!shows(&screen, &other), "{other:?}");
    }
    assert!(!shows(&off("DP-1"), &asked));
}

#[test]
fn an_arrangement_that_is_answered_too_late_is_taken_back() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.desk.unanswered.store(1, Ordering::SeqCst);
    assert!(rig.apply(&[scaled("DP-1", 1.0)]).is_err());
    assert_eq!(rig.tries(rig.now()).len(), 2, "whoever asked was told it isn't there, so it must not be");
}

#[test]
fn a_process_that_ends_while_the_screens_change_leaves_the_way_back() {
    let mut rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.dies_during(&[scaled("DP-1", 2.0)]);
    assert_eq!(rig.on(), is_on("DP-1", 2.0));
    rig.restart();
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn a_refused_test_leaves_nothing_on_disk_and_an_earlier_one_as_it_was() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.refuse(1);
    assert!(rig.trials.try_change(&[scaled("DP-1", 2.0)], WAIT).is_err());
    assert_eq!((rig.trials.state(), rig.desk.undo_file().exists(), rig.due()), (TestState::Idle, false, None));
    rig.test(&[scaled("DP-1", 2.0)]);
    let noted = std::fs::read(rig.desk.undo_file()).unwrap();
    rig.pass(SECOND * 5);
    rig.refuse(1);
    assert!(rig.trials.try_change(&[scaled("DP-1", 1.0)], WAIT).is_err());
    assert_eq!((rig.trials.remaining(), std::fs::read(rig.desk.undo_file()).unwrap()), (Some(WAIT - SECOND * 5), noted));
    rig.pass(WAIT - SECOND * 5);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

/// Studio is closed, or the shell told to quit, on the black screen a mode
/// change begins with.
#[test]
fn ending_while_the_screens_change_waits_and_undoes_it() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    let (reached, change) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    *rig.desk.meanwhile.lock() = Some(Box::new(move || {
        reached.send(()).unwrap();
        wait.recv().unwrap();
    }));
    let trials = rig.trials;
    let test = std::thread::spawn(move || trials.try_change(&[scaled("DP-1", 2.0)], WAIT));
    change.recv().unwrap();
    assert!(trials.can_revert() && rig.desk.undo_file().exists(), "whatever happens now");
    let (tx, may_end) = async_channel::bounded(1);
    finish(trials, tx);
    std::thread::spawn(move || {
        std::thread::sleep(MOMENT * 20);
        go.send(()).unwrap();
    });
    rig.quiet();
    test.join().unwrap().unwrap();
    rig.quiet();
    assert_eq!((rig.on(), rig.trials.state(), may_end.is_closed()), (is_on("DP-1", 1.5), TestState::Reverted, true));
}

#[test]
fn no_test_begins_in_a_process_that_is_about_to_end() {
    let rig = docked(Vec::new());
    rig.refuse(1);
    let may_end = rig.close();
    assert!(rig.trials.try_change(&[scaled("DP-1", 1.0)], WAIT).is_err() && !may_end.is_closed());
    rig.pass(SECOND);
    assert_eq!((rig.on(), may_end.is_closed()), (is_on("DP-1", 1.5), true));
    // Its window was opened again meanwhile.
    rig.test(&[scaled("DP-1", 1.0)]);
}

// ── Monitors that keep what was tested on them ──────────────────────────────

#[test]
fn a_monitor_unplugged_during_its_test_comes_back_as_it_was_before() {
    for saved in [Vec::new(), vec![profile("Laptop", vec![scaled("eDP-1", 1.25)])]] {
        for restart in [false, true] {
            let mut rig = docked(saved.clone());
            rig.desk.remembers.store(true, Ordering::SeqCst);
            rig.plug(vec![off("eDP-1")]);
            rig.pass(LINK_DROP_GRACE);
            assert!(!rig.trials.can_revert() && rig.on().len() == 1, "over for everyone else");
            if restart {
                rig.restart();
            }
            assert_eq!(rig.due(), None, "nothing polls");
            // Busy for a moment, as after any hotplug.
            rig.refuse(1);
            let here = rig.desk.heads.lock().clone();
            rig.plug([here, vec![head("DP-1")]].concat());
            assert!(rig.on().contains(&("DP-1".to_string(), 2.0)), "it remembers");
            rig.pass(SECOND);
            assert!(rig.on().contains(&("DP-1".to_string(), 1.5)), "{:?}", rig.on());
            assert!(!rig.desk.undo_file().exists() && rig.trials.away.lock().waiting.is_none(), "and that is that");
        }
    }
}

#[test]
fn a_monitor_tried_on_another_connector_is_as_it_was_on_its_own_too() {
    let mut rig = docked(Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    let here = |name: &str| vec![head("eDP-1"), Head { scale: 2.0, ..twin(name) }];
    rig.plug(here("DP-2"));
    assert!(rig.on().contains(&("DP-2".to_string(), 1.5)), "{:?}", rig.on());
    // From now on it is as someone wants it there, whatever comes or goes.
    assert_eq!(rig.apply(&[scaled("DP-2", 1.25)]), Ok(()));
    rig.restart();
    rig.plug([here("DP-2"), vec![head("HDMI-A-1")]].concat());
    assert!(rig.on().contains(&("DP-2".to_string(), 2.0)), "{:?}", rig.on());
    rig.plug(vec![head("eDP-1")]);
    rig.plug(here("DP-1"));
    assert!(rig.on().contains(&("DP-1".to_string(), 1.5)), "{:?}", rig.on());
    assert!(!rig.desk.undo_file().exists());
}

#[test]
fn undoing_a_test_also_restores_a_monitor_that_came_back_during_it() {
    let rig = docked(Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    rig.test(&[scaled("eDP-1", 1.25)]);
    // Nobody gets to it on its own.
    rig.refuse(usize::MAX);
    rig.plug(vec![head("eDP-1"), head("DP-1")]);
    rig.pass(WAIT - SECOND);
    rig.refuse(0);
    rig.pass(SECOND);
    assert!(rig.on().contains(&("DP-1".to_string(), 1.5)), "{:?}", rig.on());
    assert!(!rig.desk.undo_file().exists());
}

#[test]
fn waiting_for_a_monitor_keeps_no_other_process_from_testing() {
    let rig = docked(Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    let studio = rig.beside();
    studio.test(&[scaled("eDP-1", 2.0)]);
    assert!(studio.keep());
    rig.plug(vec![Head { scale: 2.0, ..head("eDP-1") }, head("DP-1")]);
    studio.quiet();
    assert_eq!(rig.on(), [("eDP-1".to_string(), 2.0), ("DP-1".to_string(), 1.5)]);
    assert!(!rig.desk.undo_file().exists());
}

#[test]
fn a_monitor_that_is_back_does_not_cost_another_process_its_way_back() {
    let rig = Rig::new(vec![head("DP-1"), head("DP-2"), head("eDP-1")], Vec::new());
    rig.test(&[scaled("DP-1", 2.0), scaled("DP-2", 2.0)]);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    let mut studio = rig.beside();
    studio.dies_during(&[scaled("eDP-1", 2.0)]);
    assert_eq!(rig.on(), is_on("eDP-1", 2.0));
    rig.plug(vec![Head { scale: 2.0, ..head("eDP-1") }, Head { scale: 2.0, ..head("DP-1") }]);
    rig.quiet();
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.5), ("DP-1".to_string(), 1.5)]);
}

#[test]
fn a_monitor_that_is_back_waits_for_the_test_of_another_process() {
    let rig = docked(Vec::new());
    rig.desk.remembers.store(true, Ordering::SeqCst);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    let studio = rig.beside();
    studio.test(&[scaled("eDP-1", 2.0)]);
    let tried = rig.desk.tries.lock().len();
    rig.plug(vec![Head { scale: 2.0, ..head("eDP-1") }, head("DP-1")]);
    rig.pass(WAIT - SECOND);
    assert_eq!(rig.desk.tries.lock().len(), tried, "nobody touches the screens meanwhile");
    studio.quiet();
    assert!(studio.keep());
    rig.pass(WAIT);
    assert_eq!(rig.on(), [("eDP-1".to_string(), 2.0), ("DP-1".to_string(), 1.5)]);
    assert!(rig.due().is_none() && !rig.desk.undo_file().exists());
}

#[test]
fn a_refused_test_does_not_hide_that_the_monitor_of_the_first_is_gone() {
    // It goes before the second test, or while that is being refused.
    for (before, expected) in [(true, SECOND), (false, LINK_DROP_GRACE)] {
        let rig: &'static Rig = Box::leak(Box::new(docked(Vec::new())));
        if before {
            rig.plug(vec![off("eDP-1")]);
            rig.pass(LINK_DROP_GRACE - expected);
        }
        rig.refuse(1);
        *rig.desk.meanwhile.lock() = Some(Box::new(move || rig.plug(if before { vec![off("eDP-1"), off("HDMI-1")] } else { vec![off("eDP-1")] })));
        rig.trials.try_change(&[OutputConfig { enabled: true, ..scaled("eDP-1", 1.0) }], WAIT).unwrap_err();
        rig.pass(expected - MOMENT);
        assert_eq!(rig.on(), [], "{before}");
        rig.pass(MOMENT);
        assert_eq!(rig.on().len(), 1, "{before}: no screen stays dark");
    }
    // Back in time, it stays on trial.
    let rig: &'static Rig = Box::leak(Box::new(docked(Vec::new())));
    let here = rig.desk.heads.lock().clone();
    rig.refuse(1);
    *rig.desk.meanwhile.lock() = Some(Box::new(|| rig.plug(vec![off("eDP-1")])));
    rig.trials.try_change(&[scaled("DP-1", 1.0)], WAIT).unwrap_err();
    rig.plug(here);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Counting));
}

#[test]
fn the_same_model_with_another_serial_number_is_another_monitor() {
    let rig = docked(Vec::new());
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    rig.plug(vec![head("eDP-1"), Head { serial: "another".into(), scale: 1.0, ..head("DP-1") }]);
    assert!(rig.on().contains(&("DP-1".to_string(), 1.0)));
    rig.plug(vec![head("eDP-1")]);
    rig.plug(vec![head("eDP-1"), Head { scale: 2.0, ..head("DP-1") }]);
    assert!(rig.on().contains(&("DP-1".to_string(), 1.5)), "it still has its own to come back to");
}

#[test]
fn another_monitor_on_its_connector_is_not_taken_for_the_one_that_left() {
    let mut nameless = head("DP-1");
    nameless.serial.clear();
    let rig = Rig::new(vec![nameless.clone(), head("eDP-1")], Vec::new());
    rig.test(&[OutputConfig { scale: Some(2.0), ..nameless.to_config() }]);
    rig.plug(vec![head("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    let other = Head { model: "Another".into(), scale: 1.0, ..nameless };
    rig.plug(vec![other, head("eDP-1")]);
    assert_eq!(rig.on()[0], ("DP-1".to_string(), 1.0));
    assert!(rig.desk.undo_file().exists(), "that one may still come");
}

#[test]
fn an_arrangement_for_a_monitor_that_is_back_wins_over_what_it_had() {
    let rig = docked(Vec::new());
    rig.plug(vec![off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    // Back, and arranged before anyone heard of it.
    rig.silently(vec![Head { scale: 2.0, ..head("DP-1") }, head("eDP-1")]);
    assert_eq!(rig.apply(&[scaled("DP-1", 1.0)]), Ok(()));
    let here = rig.desk.heads.lock().clone();
    rig.plug(here);
    rig.pass(WAIT);
    assert_eq!(rig.on()[0], ("DP-1".to_string(), 1.0));
    assert!(!rig.desk.undo_file().exists());
}

#[test]
fn giving_up_frees_the_profiles_and_leaves_a_display_on() {
    let rig = docked(Vec::new());
    // The monitor went without a word, and undoing the change is refused.
    rig.silently(vec![off("eDP-1")]);
    rig.refuse(MAX_REVERT_ATTEMPTS);
    rig.pass(WAIT * 2);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("eDP-1", 1.0), TestState::Failed));

    let rig = docked(profiles());
    rig.refuse(MAX_REVERT_ATTEMPTS);
    rig.pass(WAIT * 2);
    rig.plug(vec![off("eDP-1")]);
    assert_eq!((rig.profiles(), rig.on()), (vec!["Laptop".to_string()], is_on("eDP-1", 1.25)));
    assert!(!rig.trials.can_revert(), "the profile covers every monitor");
}

#[test]
fn chained_tests_restore_the_first_arrangement() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.test(&[scaled("DP-1", 2.0)]);
    rig.pass(WAIT / 2);
    rig.plug(vec![Head { scale: 2.0, ..head("DP-1") }, head("DP-2")]);
    rig.test(&[scaled("DP-1", 1.0), scaled("DP-2", 1.0)]);
    rig.pass(WAIT - MOMENT);
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.0), ("DP-2".to_string(), 1.0)], "the first countdown is stale");
    rig.pass(MOMENT);
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.5), ("DP-2".to_string(), 1.5)], "and the monitor that came since as it was found");
}

#[test]
fn a_test_still_ends_when_the_monitors_cannot_be_followed() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.desk.unwatchable.store(true, Ordering::SeqCst);
    rig.test(&[scaled("DP-1", 2.0)]);
    rig.pass(WAIT);
    assert_eq!(rig.on(), is_on("DP-1", 1.5));
}

/// Whoever keeps the test of a saved profile is told which one it was; the
/// next test is about something else.
#[test]
fn a_kept_test_says_which_profile_it_was() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    let kept = || rig.trials.confirm_and_snapshot().unwrap().and_then(|kept| kept.profile);
    rig.trials.try_profile(&[scaled("DP-1", 2.0)], "desk".into(), WAIT).unwrap();
    rig.quiet();
    assert_eq!(kept().as_deref(), Some("desk"));
    rig.test(&[scaled("DP-1", 1.5)]);
    assert_eq!(kept(), None, "edited by hand");
    rig.trials.try_profile(&[scaled("DP-1", 2.0)], "desk".into(), WAIT).unwrap();
    rig.quiet();
    rig.test(&[scaled("DP-1", 1.5)]);
    assert_eq!(kept(), None, "another test took its place");
}

/// Keeping it and its time running out race for the same change: one of
/// them wins, and the screens are as the winner says.
#[test]
fn keeping_a_change_just_as_its_time_is_up_has_one_winner() {
    for _ in 0..500 {
        let rig = Rig::new(vec![head("DP-1")], Vec::new());
        rig.test(&[scaled("DP-1", 2.0)]);
        let at_once = std::sync::Barrier::new(2);
        let kept = std::thread::scope(|threads| {
            let keep = threads.spawn(|| {
                at_once.wait();
                rig.trials.confirm_and_snapshot().unwrap().is_some()
            });
            at_once.wait();
            rig.pass(WAIT);
            keep.join().unwrap()
        });
        rig.pass(WAIT);
        let (scale, state) = if kept { (2.0, TestState::Idle) } else { (1.5, TestState::Reverted) };
        assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", scale), state));
        assert!(!rig.trials.can_revert() && rig.due().is_none());
    }
}

// ── Monitors that come and go meanwhile ─────────────────────────────────────

#[test]
fn unplugging_the_tested_monitor_applies_the_profile_for_what_is_left() {
    let rig = docked(profiles());
    rig.plug(vec![off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!((rig.profiles(), rig.on()), (vec!["Laptop".to_string()], is_on("eDP-1", 1.25)));
    assert!(!rig.trials.can_revert());
}

#[test]
fn unplugging_the_tested_monitor_without_a_profile_turns_the_laptop_panel_on() {
    let rig = docked(Vec::new());
    rig.plug(vec![off("HDMI-A-1"), off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("eDP-1", 1.0), TestState::Reverted), "one display, the laptop's own");
    let heads = rig.desk.heads.lock();
    assert_eq!(heads[1].current().map(|m| (m.width, m.height, m.refresh_mhz)), Some((3840, 2160, 60_000)), "in the mode it prefers");
}

#[test]
fn with_the_lid_closed_another_display_turns_on() {
    let rig = docked(Vec::new());
    rig.desk.lid_closed.store(true, Ordering::SeqCst);
    rig.plug(vec![off("eDP-1"), off("HDMI-A-1")]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!(rig.on(), is_on("HDMI-A-1", 1.0));
    // With no other display, its own is still better than none.
    let rig = docked(Vec::new());
    rig.desk.lid_closed.store(true, Ordering::SeqCst);
    rig.plug(vec![off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!(rig.on(), is_on("eDP-1", 1.0));
}

#[test]
fn switching_the_plugin_off_during_a_test_still_ends_it_with_a_display_on() {
    let mut rig = docked(profiles());
    rig.stop.store(true, Ordering::Release);
    rig.follower = None;
    rig.plug(vec![off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!((rig.on(), rig.profiles()), (is_on("eDP-1", 1.0), Vec::new()));
}

#[test]
fn a_link_that_drops_for_a_moment_does_not_end_the_test() {
    let rig = docked(Vec::new());
    rig.pass(SECOND * 5);
    for others in [vec![off("eDP-1")], Vec::new()] {
        rig.plug(others);
        rig.pass(LINK_DROP_GRACE - MOMENT);
        rig.plug(vec![Head { scale: 2.0, ..head("DP-1") }, off("eDP-1")]);
        rig.pass(SECOND);
        assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Counting));
    }
    // The countdown went on: 5 + 2 × 3 of its 15 seconds are gone.
    rig.pass(SECOND * 4 - MOMENT);
    assert_eq!(rig.trials.state(), TestState::Counting);
    rig.pass(MOMENT * 3);
    assert_eq!(rig.trials.state(), TestState::Reverted);
    // Time that runs out while the monitor is away ends it too.
    let rig = docked(Vec::new());
    rig.pass(WAIT - SECOND);
    rig.plug(vec![off("eDP-1")]);
    rig.pass(SECOND);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("eDP-1", 1.0), TestState::Reverted));
}

#[test]
fn a_monitor_that_is_back_before_anyone_was_told_keeps_its_test() {
    let rig = docked(Vec::new());
    rig.plug(vec![off("eDP-1")]);
    rig.silently(vec![Head { scale: 2.0, ..head("DP-1") }, off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE + SECOND);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Counting));
}

#[test]
fn only_a_monitor_the_change_shows_something_on_cuts_it_short() {
    let test = |left: Head| {
        let rig = Rig::new(vec![head("DP-1"), head("DP-2")], Vec::new());
        rig.test(&[OutputConfig { enabled: false, ..head("DP-2").to_config() }]);
        rig.plug(vec![left]);
        rig.pass(LINK_DROP_GRACE);
        rig.trials.state()
    };
    assert_eq!(test(head("DP-1")), TestState::Counting, "the one switched off isn't missed");
    assert_eq!(test(off("DP-2")), TestState::Reverted);
}

#[test]
fn one_of_two_identical_monitors_is_missed() {
    let rig = Rig::new(vec![twin("DP-1"), off("DP-2")], Vec::new());
    rig.silently(vec![twin("DP-1"), Head { name: "DP-2".into(), ..off("DP-1") }]);
    let both = [OutputConfig { scale: Some(2.0), ..twin("DP-1").to_config() }, OutputConfig { enabled: false, ..twin("DP-2").to_config() }];
    rig.test(&both);
    rig.plug(vec![Head { name: "DP-2".into(), ..off("DP-1") }]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-2", 1.0), TestState::Reverted));

    let mut connected = Connected::default();
    assert!(connected.changed(&[twin("DP-1"), twin("DP-2")]));
    assert!(!connected.changed(&[Head { scale: 2.0, ..twin("DP-1") }, twin("DP-2")]), "a change to one that stayed");
    assert!(connected.changed(&[twin("DP-2")]));
}

#[test]
fn with_every_monitor_gone_the_change_is_undone_when_one_returns() {
    let rig = docked(Vec::new());
    rig.plug(Vec::new());
    assert!(rig.revert().is_err() && rig.trials.can_revert(), "nothing to undo it on");
    rig.pass(WAIT * 10);
    assert_eq!((rig.trials.state(), rig.due()), (TestState::Reverting, None), "nothing polls");
    rig.plug(vec![Head { scale: 2.0, ..head("DP-1") }]);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

/// The monitor is back before the countdown waits for one, in the same
/// breath as it went: nobody is told of a change.
#[test]
fn a_monitor_that_returned_before_anyone_waited_for_it_is_found() {
    let rig = docked(Vec::new());
    rig.desk.unseen.store(1, Ordering::SeqCst);
    rig.pass(WAIT);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn every_monitor_gone_between_two_attempts_waits_for_one() {
    let rig = docked(Vec::new());
    rig.refuse(1);
    rig.pass(WAIT);
    assert_eq!(rig.trials.state(), TestState::Reverting);
    rig.plug(Vec::new());
    rig.pass(WAIT * 10);
    assert_eq!((rig.trials.state(), rig.due()), (TestState::Reverting, None));
    // What comes back may be busy for a while yet.
    let (start, _) = (rig.now(), rig.refuse(3));
    rig.tries(start);
    rig.plug(vec![Head { scale: 2.0, ..head("DP-1") }]);
    rig.pass(WAIT);
    assert_eq!(rig.tries(start), [0, 1, 3, 7], "every attempt counts afresh");
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn a_late_undo_waits_for_a_monitor_too_and_outlives_a_reload() {
    let rig = docked(Vec::new());
    rig.refuse(1);
    rig.plug(vec![off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE);
    assert_eq!((rig.trials.testing(), rig.trials.state()), (false, TestState::Reverting), "profiles needn't wait for that");
    // The compositor reads its configuration again: not a newer arrangement.
    rig.silently(vec![Head { scale: 2.0, ..head("DP-1") }]);
    rig.trials.reload_preserving(&[], true, rig.trials.revision(), || Ok(())).unwrap();
    rig.plug(Vec::new());
    rig.pass(WAIT);
    assert_eq!((rig.trials.state(), rig.due()), (TestState::Reverting, None));
    rig.plug(vec![Head { scale: 2.0, ..head("DP-1") }, off("eDP-1")]);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn nothing_late_undoes_a_newer_arrangement() {
    let rig = docked(Vec::new());
    rig.refuse(2);
    rig.plug(vec![off("eDP-1")]);
    rig.pass(LINK_DROP_GRACE + SECOND);
    assert_eq!(rig.trials.state(), TestState::Reverting);
    assert_eq!(rig.apply(&[scaled("eDP-1", 1.75)]), Ok(()));
    rig.pass(WAIT * 2);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("eDP-1", 1.75), TestState::Idle));
}

#[test]
fn a_watch_that_ends_while_waiting_for_a_monitor_still_undoes_the_change() {
    let rig = docked(Vec::new());
    rig.plug(Vec::new());
    rig.pass(WAIT);
    let start = rig.now();
    rig.tries(start);
    rig.desk.unwatchable.store(true, Ordering::SeqCst);
    rig.desk.watchers.lock().clear();
    rig.pass(SECOND * 2);
    rig.silently(vec![Head { scale: 2.0, ..head("DP-1") }]);
    rig.pass(SECOND);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
    // Without any monitor it gives up, with the way back at hand.
    let rig = docked(Vec::new());
    rig.plug(Vec::new());
    rig.pass(WAIT);
    rig.desk.unwatchable.store(true, Ordering::SeqCst);
    rig.desk.watchers.lock().clear();
    rig.pass(WAIT);
    assert_eq!((rig.trials.state(), rig.due()), (TestState::Failed, None));
    rig.silently(vec![Head { scale: 2.0, ..head("DP-1") }]);
    assert_eq!((rig.revert(), rig.on()), (Ok(true), is_on("DP-1", 1.5)));
}

#[test]
fn a_reload_puts_adaptive_sync_back_where_it_is_known() {
    let heads = [Head { adaptive_sync: Some(true), ..head("DP-1") }, head("DP-2")];
    let asked = [("DP-2".to_string(), VrrMode::Fullscreen)];
    let vrr = |kind| super::to_put_back(&heads, &asked, kind).into_iter().map(|o| o.vrr).collect::<Vec<_>>();
    assert_eq!(vrr(Some(CompositorKind::Sway)), [Some(VrrMode::On), Some(VrrMode::Fullscreen)]);
    assert_eq!(vrr(Some(CompositorKind::Hyprland)), [None, Some(VrrMode::Fullscreen)], "it only tells the moment");
}

// ── Other arrangements ──────────────────────────────────────────────────────

#[test]
fn an_arrangement_asked_for_during_a_test_leaves_nothing_untested() {
    let rig = Rig::new(vec![head("DP-1"), head("eDP-1"), off("DP-3")], Vec::new());
    rig.test(&[OutputConfig { width: Some(1920), height: Some(1080), ..scaled("DP-1", 2.0) }, scaled("eDP-1", 2.0), OutputConfig { width: Some(1920), height: Some(1080), ..scaled("DP-3", 2.0) }]);
    let made_for = monitors(&rig.desk.heads.lock());
    rig.apply(&[scaled("eDP-1", 1.0), OutputConfig { name: "DP-3".into(), ..Default::default() }]).unwrap();
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.5), ("eDP-1".to_string(), 1.0), ("DP-3".to_string(), 1.0)]);
    let modes: Vec<_> = rig.desk.heads.lock().iter().map(|h| h.current_mode).collect();
    assert_eq!(modes, [Some(0), Some(0), Some(0)], "nothing from the test");
    assert_eq!(rig.trials.chosen.lock().as_ref().map(|c| c.monitors.clone()), Some(made_for));
    rig.pass(WAIT * 2);
    assert_eq!((rig.on().len(), rig.trials.state()), (3, TestState::Idle), "the old countdown undoes nothing");
}

#[test]
fn an_arrangement_asked_for_never_leaves_the_screens_dark() {
    // The panel was off before the test, and the monitor under test went.
    let rig = Rig::new(vec![head("DP-1"), off("eDP-1")], Vec::new());
    rig.test(&[scaled("DP-1", 2.0), scaled("eDP-1", 2.0)]);
    rig.silently(vec![Head { scale: 2.0, ..head("eDP-1") }]);
    rig.apply(&[scaled("HDMI-A-1", 1.0)]).unwrap();
    assert_eq!(rig.on().len(), 1);
    // One that switches everything off is refused, and the test goes on.
    let rig = docked(Vec::new());
    assert!(rig.apply(&[OutputConfig { enabled: false, ..head("DP-1").to_config() }]).is_err());
    assert_eq!(rig.trials.state(), TestState::Counting);
}

#[test]
fn a_monitor_docked_during_the_countdown_gets_its_profile_once_that_ends() {
    for keep in [true, false] {
        let rig = Rig::new(vec![head("eDP-1")], profiles());
        rig.test(&[scaled("eDP-1", 2.0)]);
        rig.plug(vec![head("DP-1"), Head { scale: 2.0, ..head("eDP-1") }]);
        assert!(rig.profiles().is_empty() && rig.trials.testing(), "the test goes on");
        assert!(if keep { rig.keep() } else { rig.revert().unwrap() });
        assert_eq!((rig.profiles(), rig.on()), (vec!["Docked".to_string()], is_on("DP-1", 1.75)), "kept: {keep}");
    }
}

#[test]
fn the_saved_arrangement_returns_with_its_monitors_and_never_leaves_all_dark() {
    let tv_off = OutputConfig { enabled: false, ..off("HDMI-A-1").to_config() };
    let rig = Rig::new(vec![head("DP-1"), off("HDMI-A-1")], vec![DisplayProfile::saved_arrangement(vec![scaled("DP-1", 1.25), tv_off])]);
    rig.plug(vec![off("HDMI-A-1")]);
    assert_eq!(rig.on().len(), 1, "the screen left comes on");
    // Both wake up as the compositor likes them.
    rig.plug(vec![head("DP-1"), head("HDMI-A-1")]);
    assert_eq!(rig.on(), is_on("DP-1", 1.25));
    let tries = rig.desk.tries.lock().len();
    rig.plug(vec![Head { scale: 1.25, ..head("DP-1") }, off("HDMI-A-1"), off("DP-3")]);
    assert_eq!(rig.desk.tries.lock().len(), tries, "nothing to do where it already shows");
}

#[test]
fn monitors_that_are_still_settling_get_the_saved_arrangement_all_the_same() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.desk.outdated.store(SETTLING_ATTEMPTS - 1, Ordering::SeqCst);
    restore(rig.trials, vec![scaled("DP-1", 1.25)]);
    rig.quiet();
    assert_eq!(rig.on(), is_on("DP-1", 1.25));
    // Once its owner stopped, it isn't tried again.
    rig.desk.outdated.store(usize::MAX, Ordering::SeqCst);
    let stop = AtomicBool::new(false);
    let mut first = |_: &[Head]| {
        stop.store(true, Ordering::SeqCst);
        Ok(())
    };
    assert!(rig.process.apply_settled(&[scaled("DP-1", 2.0)], Some(&stop), &mut first).is_err());
    assert_eq!(usize::MAX - rig.desk.outdated.load(Ordering::SeqCst), 1);
    // Not for ever.
    rig.desk.outdated.store(usize::MAX, Ordering::SeqCst);
    assert!(rig.apply(&[scaled("DP-1", 2.0)]).is_err());
    assert_eq!(usize::MAX - rig.desk.outdated.load(Ordering::SeqCst), SETTLING_ATTEMPTS);
}

#[test]
fn a_kept_change_wins_over_the_profile_for_the_same_monitors() {
    let rig = Rig::new(vec![head("eDP-1")], profiles());
    rig.test(&[scaled("eDP-1", 2.0)]);
    // One came and went again.
    rig.plug(vec![head("DP-1"), Head { scale: 2.0, ..head("eDP-1") }]);
    rig.plug(vec![Head { scale: 2.0, ..head("eDP-1") }]);
    assert!(rig.keep());
    assert_eq!((rig.profiles(), rig.on()), (Vec::new(), is_on("eDP-1", 2.0)));
    // Undone, nobody chose this.
    let rig = Rig::new(vec![head("eDP-1")], profiles());
    rig.test(&[scaled("eDP-1", 2.0)]);
    rig.plug(vec![head("DP-1"), Head { scale: 2.0, ..head("eDP-1") }]);
    rig.plug(vec![Head { scale: 2.0, ..head("eDP-1") }]);
    assert_eq!(rig.revert(), Ok(true));
    assert_eq!(rig.profiles(), ["Laptop"]);
}

/// The end of one change is still unheard when a monitor comes during the
/// next: it says nothing about that monitor.
#[test]
fn the_end_of_an_older_change_does_not_drop_newer_monitors() {
    let rig = Rig::new(vec![head("DP-1"), off("eDP-1")], profiles());
    let trials = rig.trials;
    trials.apply_and_snapshot(&[scaled("DP-1", 1.0)]).unwrap();
    trials.try_change(&[scaled("DP-1", 2.0)], WAIT).unwrap();
    // Gone and back again, all before the shell got to look.
    rig.silently(Vec::new());
    let heads = vec![Head { scale: 2.0, ..head("DP-1") }, off("eDP-1")];
    for watcher in rig.desk.watchers.lock().iter_mut() {
        watcher.connected.changed(&[]);
    }
    rig.plug(heads);
    assert!(rig.profiles().is_empty() && trials.testing());
    assert_eq!(rig.revert(), Ok(true));
    assert_eq!((rig.profiles(), rig.on()), (vec!["Docked".to_string()], is_on("DP-1", 1.75)));
}

#[test]
fn what_waits_for_a_change_waits_for_the_end_of_that_one() {
    let rig = docked(Vec::new());
    rig.apply(&[scaled("DP-1", 1.0)]).unwrap();
    let heads = rig.desk.heads.lock().clone();
    let mut held = Some(Held { heads, since: rig.trials.ended() });
    assert!(rig.trials.look_again(&mut held).is_none() && held.is_some(), "that end came before");
    rig.test(&[scaled("DP-1", 2.0)]);
    rig.revert().unwrap();
    assert!(rig.trials.look_again(&mut held).is_some() && held.is_none());
}

#[test]
fn a_profile_that_yielded_applies_once_the_change_is_undone() {
    let mut first = true;
    let rig = Rig::matching(vec![head("DP-1")], profiles(), move |trials, _| {
        if std::mem::take(&mut first) {
            trials.try_change(&[scaled("eDP-1", 2.0)], WAIT).unwrap();
        }
    });
    rig.plug(vec![head("eDP-1")]);
    assert!(rig.profiles().is_empty() && rig.trials.testing(), "someone was faster");
    rig.pass(WAIT);
    assert_eq!((rig.profiles(), rig.on()), (vec!["Laptop".to_string()], is_on("eDP-1", 1.25)));
}

#[test]
fn a_refused_change_lets_the_profile_that_yielded_to_it_go_on() {
    let mut first = true;
    let rig = Rig::matching(vec![head("DP-1")], profiles(), move |trials, _| {
        if std::mem::take(&mut first) {
            assert!(trials.try_change(&[OutputConfig { enabled: false, ..head("eDP-1").to_config() }], WAIT).is_err());
        }
    });
    rig.plug(vec![head("eDP-1")]);
    assert_eq!((rig.profiles(), rig.on()), (vec!["Laptop".to_string()], is_on("eDP-1", 1.25)));
}

#[test]
fn an_automatic_arrangement_yields_to_a_test_a_newer_change_and_a_stop() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    let (go, stop) = (AtomicBool::new(false), AtomicBool::new(true));
    let now = || (rig.trials.revision(), rig.trials.ended());
    let auto = |expected, stop: &AtomicBool| rig.trials.apply_if_active(&[scaled("DP-1", 1.0)], expected, stop).unwrap();
    let before = now();
    assert!(matches!(auto(before, &stop), Automatic::Stopped), "switched off meanwhile");
    rig.test(&[scaled("DP-1", 2.0)]);
    assert!(matches!(auto(now(), &go), Automatic::Yielded), "on trial");
    assert!(rig.keep());
    assert!(matches!(auto(before, &go), Automatic::Yielded), "the screens changed meanwhile");
    assert!(matches!(auto((rig.trials.revision(), before.1), &go), Automatic::Yielded), "a change ended after the monitors were looked at");
    assert_eq!(rig.on(), is_on("DP-1", 2.0));
    assert!(matches!(auto(now(), &go), Automatic::Applied(_)));
    assert_eq!(rig.on(), is_on("DP-1", 1.0));
}

#[test]
fn a_refused_change_leaves_a_running_test_alone() {
    let rig = docked(Vec::new());
    let ended = rig.trials.ended();
    rig.refuse(2);
    assert!(rig.apply(&[scaled("DP-1", 1.25)]).is_err());
    assert!(rig.trials.try_change(&[scaled("DP-1", 1.25)], WAIT).is_err());
    assert_eq!((rig.trials.state(), rig.trials.ended()), (TestState::Counting, ended));
    // Keeping or undoing nothing isn't a change: a profile on its way goes on.
    assert_eq!(rig.revert(), Ok(true));
    let revision = rig.trials.revision();
    assert!(!rig.revert().unwrap() && !rig.keep());
    assert_eq!(rig.trials.revision(), revision);
}

// ── Processes that end meanwhile ────────────────────────────────────────────

#[test]
fn closing_studio_undoes_its_test_before_the_process_ends() {
    let mut studio = docked(Vec::new());
    studio.refuse(2);
    let may_end = studio.close();
    assert_eq!((may_end.is_closed(), studio.trials.state()), (false, TestState::Reverting), "refused so far");
    studio.pass(SECOND);
    assert!(!may_end.is_closed());
    studio.pass(SECOND * 2);
    assert_eq!((may_end.is_closed(), studio.on()), (true, is_on("DP-1", 1.5)));
    assert!(!studio.desk.undo_file().exists());
    studio.ends();
    // Without a test there is nothing to wait for.
    assert!(docked(Vec::new()).keep());
    assert!(Rig::new(vec![head("DP-1")], Vec::new()).close().is_closed());
}

#[test]
fn closing_studio_without_any_monitor_waits_for_one_but_not_for_long() {
    let back = || vec![Head { scale: 2.0, ..head("DP-1") }];
    let mut studio = docked(Vec::new());
    studio.plug(Vec::new());
    let may_end = studio.close();
    studio.pass(FINISH_WITHIN - MOMENT);
    assert!(!may_end.is_closed(), "a link may drop for a moment");
    studio.plug(back());
    assert_eq!((may_end.is_closed(), studio.on()), (true, is_on("DP-1", 1.5)));
    // The next process goes on waiting for it.
    studio.test(&[scaled("DP-1", 2.0)]);
    studio.plug(Vec::new());
    let may_end = studio.close();
    studio.pass(FINISH_WITHIN);
    assert!(may_end.is_closed());
    studio.restart();
    studio.plug(back());
    assert_eq!(studio.on(), is_on("DP-1", 1.5));
}

#[test]
fn closing_studio_while_it_undoes_a_change_or_after_it_gave_up() {
    let studio = docked(Vec::new());
    studio.refuse(MAX_REVERT_ATTEMPTS);
    studio.pass(WAIT);
    assert_eq!(studio.trials.state(), TestState::Reverting);
    let may_end = studio.close();
    assert!(!may_end.is_closed());
    studio.pass(WAIT);
    assert_eq!((may_end.is_closed(), studio.on(), studio.trials.state()), (true, is_on("DP-1", 1.5), TestState::Reverted));

    let studio = docked(Vec::new());
    studio.refuse(usize::MAX);
    studio.pass(WAIT * 2);
    assert_eq!(studio.trials.state(), TestState::Failed);
    assert!(studio.close().is_closed(), "it isn't kept waiting");
}

#[test]
fn what_studio_could_not_undo_the_shell_still_can() {
    let mut studio = docked(Vec::new());
    let shell = studio.beside();
    studio.refuse(MAX_REVERT_ATTEMPTS);
    let may_end = studio.close();
    shell.trials.look_up();
    assert_eq!((shell.revert(), shell.trials.state()), (Ok(false), TestState::Idle), "Studio is still at it");
    studio.pass(WAIT);
    assert!(may_end.is_closed());
    studio.ends();
    shell.trials.look_up();
    assert_eq!((shell.trials.state(), shell.on()), (TestState::Failed, is_on("DP-1", 2.0)), "it waits for someone to ask");
    assert_eq!((shell.revert(), shell.on()), (Ok(true), is_on("DP-1", 1.5)));
    assert!(!shell.desk.undo_file().exists(), "used");
    assert_eq!(shell.beside().revert(), Ok(false));
}

#[test]
fn an_arrangement_the_shell_applies_replaces_what_studio_left() {
    let mut studio = docked(Vec::new());
    let shell = studio.beside();
    studio.refuse(MAX_REVERT_ATTEMPTS);
    studio.close();
    studio.pass(WAIT);
    studio.ends();
    shell.apply(&[scaled("DP-1", 1.0)]).unwrap();
    assert_eq!((shell.revert(), shell.on()), (Ok(false), is_on("DP-1", 1.0)));
    assert!(!shell.desk.undo_file().exists());
}

#[test]
fn a_shell_that_restarts_during_a_test_undoes_it() {
    let mut rig = docked(Vec::new());
    rig.pass(SECOND);
    rig.refuse(1);
    rig.restart();
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Reverting));
    rig.pass(SECOND);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
    // A kept change stays.
    rig.test(&[scaled("DP-1", 2.0)]);
    assert!(rig.keep());
    rig.restart();
    rig.pass(WAIT);
    assert_eq!((rig.on(), rig.trials.state()), (is_on("DP-1", 2.0), TestState::Idle));
}

#[test]
fn a_shell_that_restarts_applies_its_saved_arrangement_over_the_test() {
    let mut rig = Rig::new(vec![head("DP-1"), head("eDP-1")], Vec::new());
    rig.test(&[scaled("DP-1", 2.0), scaled("eDP-1", 2.0)]);
    rig.ends();
    let shell = rig.beside();
    shell.trials.restore_now(&[scaled("eDP-1", 1.25)], None, shell.trials.revision()).unwrap();
    shell.pass(WAIT);
    assert_eq!(shell.on(), [("DP-1".to_string(), 1.5), ("eDP-1".to_string(), 1.25)]);
    assert!(!shell.trials.can_revert() && !shell.desk.undo_file().exists());
}

/// A shell starts while Studio tests a change on its own: its saved
/// arrangement, its profile and its reload stand back.
#[test]
fn a_shell_that_starts_during_a_test_waits_for_its_end() {
    let dp = |scale| vec![scaled("DP-1", scale)];
    for (kept, ends) in [(false, false), (false, true), (true, false), (true, true)] {
        for automatic in [false, true] {
            let mut studio = Rig::new(vec![head("DP-1")], Vec::new());
            studio.test(&dp(2.0));
            let shell = Rig::start(&studio.desk, if automatic { vec![profile("Desk", dp(1.25))] } else { Vec::new() }, |_, _| {});
            shell.trials.resume();
            if !automatic {
                restore(shell.trials, dp(1.25));
            }
            shell.quiet();
            shell.trials.reload_preserving(&dp(1.25), false, shell.trials.revision(), || Ok(())).unwrap();
            assert_eq!((shell.on(), studio.trials.state()), (is_on("DP-1", 2.0), TestState::Counting), "{automatic}");
            // Another test in its place is no end of it.
            studio.test(&dp(2.5));
            shell.quiet();
            assert_eq!(shell.on(), is_on("DP-1", 2.5));
            studio.tries(studio.now());
            if kept {
                assert!(studio.keep());
            } else if !ends {
                studio.pass(WAIT);
            }
            if ends {
                studio.ends();
            }
            shell.quiet();
            let expected = if kept { 2.5 } else { 1.25 };
            assert_eq!(shell.on(), is_on("DP-1", expected), "kept: {kept}, ended: {ends}, a profile: {automatic}");
            assert_eq!(shell.profiles().len(), usize::from(automatic && !kept));
            assert!(shell.due().is_none() && !shell.trials.can_revert() && !shell.desk.undo_file().exists());
        }
    }
}

/// A profile or the saved arrangement may come first, and be refused.
#[test]
fn a_test_whose_process_died_is_undone_even_when_an_arrangement_in_its_place_is_refused() {
    let mut studio = docked(Vec::new());
    let shell = studio.beside();
    studio.ends();
    shell.refuse(1);
    assert!(shell.trials.restore_now(&[scaled("DP-1", 1.25)], None, shell.trials.revision()).is_err());
    shell.quiet();
    assert_eq!((shell.on(), shell.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

#[test]
fn only_one_process_tests_at_a_time() {
    let mut studio = docked(Vec::new());
    let shell = studio.beside();
    let refused = shell.trials.try_change(&[scaled("DP-1", 1.0)], WAIT).unwrap_err();
    assert_eq!(refused, still_testing());
    assert_eq!(shell.trials.heads_to_save().unwrap_err(), still_testing());
    assert_eq!((shell.on(), shell.trials.state()), (is_on("DP-1", 2.0), TestState::Idle));
    assert!(studio.keep());
    studio.ends();
    shell.test(&[scaled("DP-1", 1.0)]);
}

/// Whoever looks first goes on where the other left.
#[test]
fn a_test_whose_process_died_is_undone_by_the_next_that_looks() {
    let mut studio = docked(Vec::new());
    let shell = studio.beside();
    studio.ends();
    shell.trials.look_up();
    shell.quiet();
    assert_eq!((shell.on(), shell.trials.state()), (is_on("DP-1", 1.5), TestState::Reverted));
}

// ── Anything at any time ────────────────────────────────────────────────────

/// Small, seeded and the same everywhere.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
}

/// Every scale a test tries is one of a kind, so a screen that shows it
/// gives an untested change away.
fn a_run(seed: u64) {
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let pool = ["DP-1", "DP-2", "eDP-1", "HDMI-A-1"];
    // DP-1 and DP-2 are the same monitor twice.
    let fresh = |name: &str| if name == "DP-2" { twin(name) } else { head(name) };
    let saved = if seed.is_multiple_of(2) { profiles() } else { Vec::new() };
    let mut rig = Rig::new(vec![head("DP-1"), off("eDP-1")], saved);
    rig.desk.remembers.store(seed.is_multiple_of(3), Ordering::SeqCst);
    let mut untested: Vec<f64> = Vec::new();
    let mut next = 0u16;
    let mut log = Vec::new();
    let mut scale = || {
        next += 1;
        1.0 + f32::from(next) / 1024.0
    };
    for _ in 0..60 {
        let names: Vec<String> = rig.desk.heads.lock().iter().map(|h| h.name.clone()).collect();
        let any = |dice: &mut Dice| (!names.is_empty()).then(|| names[dice.roll(names.len())].clone());
        match dice.roll(17) {
            0..3 => {
                let mut heads = rig.desk.heads.lock().clone();
                let name = pool[dice.roll(pool.len())];
                if let Some(at) = heads.iter().position(|h| h.name == name) {
                    heads.remove(at);
                } else {
                    let on = dice.roll(2) == 0;
                    heads.push(Head { enabled: on, current_mode: on.then_some(0), ..fresh(name) });
                }
                let mut heads = rig.recalled(heads);
                // With nobody else about, the compositor keeps one on.
                if !rig.trials.can_revert() && !heads.iter().any(|h| h.enabled) && let Some(first) = heads.first_mut() {
                    *first = fresh(&first.name);
                }
                log.push(format!("plug {:?}", heads.iter().map(|h| (&h.name, h.enabled)).collect::<Vec<_>>()));
                rig.connect(heads);
            }
            3..6 => {
                let Some(name) = any(&mut dice) else { continue };
                let tried = scale();
                let mut change = OutputConfig { scale: Some(tried), ..fresh(&name).to_config() };
                change.enabled = dice.roll(5) > 0;
                log.push(format!("test {name} at {tried}, on: {}", change.enabled));
                let gave_up = rig.trials.state() == TestState::Failed;
                let seen = rig.on();
                if rig.trials.try_change(&[change], WAIT).is_ok() {
                    if gave_up {
                        // What someone works with is no test any more.
                        untested.retain(|scale| !seen.iter().any(|(_, on)| on == scale));
                    }
                    untested.push(f64::from(tried));
                }
                rig.quiet();
            }
            6 => {
                if let Ok(Some(_)) = rig.trials.confirm_and_snapshot() {
                    log.push("keep".into());
                    untested.clear();
                }
                rig.quiet();
            }
            7 => log.push(format!("revert: {:?}", rig.revert())),
            8 => {
                let Some(name) = any(&mut dice) else { continue };
                let asked = OutputConfig { scale: Some(scale()), ..fresh(&name).to_config() };
                log.push(format!("apply {name}: {:?}", rig.apply(&[asked])));
            }
            9 => {
                let times = dice.roll(7);
                log.push(format!("refuse {times}"));
                rig.refuse(times);
            }
            10 => {
                log.push("reload".into());
                let _ = rig.trials.reload_preserving(&[], true, rig.trials.revision(), || Ok(()));
                rig.quiet();
            }
            11 => {
                log.push("restart".into());
                rig.restart();
            }
            12 => {
                let seen = rig.on();
                if rig.trials.dismiss().unwrap() {
                    log.push("dismiss".into());
                    untested.retain(|scale| !seen.iter().any(|(_, on)| on == scale));
                }
            }
            13 => {
                let Some(name) = any(&mut dice) else { continue };
                let tried = scale();
                log.push(format!("end while testing {name} at {tried}"));
                if take_one(&rig.desk.refuse) {
                    continue;
                }
                if rig.trials.state() == TestState::Failed {
                    // As above.
                    untested.retain(|scale| !rig.on().iter().any(|(_, on)| on == scale));
                }
                untested.push(f64::from(tried));
                rig.desk.unanswered.store(0, Ordering::SeqCst);
                rig.dies_during(&[OutputConfig { scale: Some(tried), ..fresh(&name).to_config() }]);
                rig.restart();
            }
            14 => {
                log.push("slow".into());
                rig.desk.unanswered.store(1, Ordering::SeqCst);
            }
            15 => {
                let seconds = dice.roll(40) as u32;
                log.push(format!("frozen for {seconds} s"));
                rig.desk.freeze(true);
                rig.pass(SECOND * seconds);
                rig.refuse(0);
                rig.desk.freeze(false);
                rig.quiet();
            }
            _ => {
                let seconds = dice.roll(20) as u32;
                log.push(format!("{seconds} s"));
                rig.pass(SECOND * seconds);
            }
        }
        // What the compositor was slow with gets there now.
        let landing = rig.desk.landing.lock().take();
        if let Some(late) = landing {
            let mut heads = rig.desk.heads.lock().clone();
            for head in &mut heads {
                if let Some(late) = late.iter().find(|late| late.name == head.name) {
                    *head = late.clone();
                }
            }
            rig.desk.arranged(heads);
        }
        let shows_untested = rig.desk.heads.lock().iter().any(|h| h.enabled && untested.contains(&h.scale));
        let away = !rig.trials.away.lock().before.is_empty();
        assert!(!shows_untested || rig.trials.can_revert() || away, "seed {seed}: no way back from a change nobody kept, after {log:#?}");
        assert_eq!(rig.trials.can_revert() || away, rig.desk.undo_file().exists(), "seed {seed}: what is on disk is stale after {log:#?}");
        assert_eq!(rig.trials.can_revert(), matches!(rig.trials.state(), TestState::Counting | TestState::Reverting | TestState::Failed));
        if dice.roll(4) == 0 {
            // Everything that waits for time has had it.
            log.push("quiet".into());
            rig.refuse(0);
            while let Some(at) = rig.due() {
                rig.pass(at.saturating_duration_since(rig.now()));
            }
            let heads = rig.desk.heads.lock().clone();
            let shows_untested = heads.iter().any(|h| h.enabled && untested.contains(&h.scale));
            assert!(!shows_untested || rig.trials.can_revert(), "seed {seed}: a monitor kept what was tested after {log:#?}");
            assert!(heads.is_empty() || heads.iter().any(|h| h.enabled), "seed {seed}: every display is off after {log:#?}");
            if heads.is_empty() {
                assert_ne!(rig.trials.state(), TestState::Counting, "seed {seed}: {log:#?}");
            } else {
                assert!(matches!(rig.trials.state(), TestState::Idle | TestState::Reverted | TestState::Failed), "seed {seed}: something still runs after {log:#?}");
            }
        }
    }
}

#[test]
fn whatever_happens_a_display_is_on_and_a_change_nobody_kept_has_a_way_back() {
    (0..1_000).for_each(a_run);
}

/// Sway answers a reload first, and arranges the monitors as its file says a
/// moment later, unless it is asked for another arrangement meanwhile.
#[test]
fn a_reload_that_changes_the_monitors_only_after_its_answer_is_arranged_again() {
    let rig = Rig::new(vec![head("DP-1"), off("eDP-1")], Vec::new());
    let start = rig.now();
    rig.tries(start);
    rig.trials.reload_preserving(&[], true, rig.trials.revision(), || Ok(())).unwrap();
    assert_eq!(rig.tries(start), [0], "the live arrangement is asked for whatever the monitors show");
    // The saved one too, as the shell starts.
    let saved = [OutputConfig { scale: Some(1.5), ..head("DP-1").to_config() }];
    rig.trials.reload_preserving(&saved, false, rig.trials.revision(), || Ok(())).unwrap();
    assert_eq!(rig.tries(start), [0]);
}
