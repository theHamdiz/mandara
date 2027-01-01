//! Changes to the displays, one at a time: a change on trial is undone by
//! itself unless it is kept, and saved profiles apply on their own when
//! monitors come and go.
//!
//! A profile waits only while the trial can still finish. The trial ends
//! once a monitor it shows something on stays away, and gives up when
//! undoing it keeps failing. A connected display is left on, and what was
//! there before stays at hand ([`Slot::Owed`]) until it, or an arrangement
//! someone asks for, has reached the screens. Monitors that aren't
//! connected then keep theirs until they are ([`Away`]).
//!
//! The way back is on disk before a change is sent to the screens, so it
//! outlives this process at any moment. [`Trials::follow`] looks
//! again at monitors that came or went meanwhile: it is woken by the end
//! of the trial, nothing polls.

use std::borrow::Cow;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use futures::future::{BoxFuture, Either, FutureExt as _, pending, select};
use mandara_config::outputs::DisplayProfile;
use parking_lot::Mutex;

use super::way_back::{Absent, Unnoted, WayBack};
use super::*;

/// The displays a trial runs on, and what it waits and works with.
pub(super) trait Screens: Send + Sync + 'static {
    /// Following the monitors lasts as long as this.
    type Watch: Send;
    fn heads(&self) -> Result<Vec<Head>, String>;
    /// Applies `configs` on top of the current state and returns the state
    /// before the change. `first` hears of that state before anything is
    /// sent, and may still refuse.
    fn apply(&self, configs: &[OutputConfig], first: &mut dyn FnMut(&[Head]) -> Result<(), String>) -> Result<Vec<Head>, Unapplied>;
    fn arrange(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, Unapplied> {
        self.apply_settled(configs, None, &mut |_| Ok(()))
    }
    /// [`Self::apply`], again on top of the newest state while the monitors
    /// change under it, as they do at login and after waking up; not again
    /// once `stop` is set.
    fn apply_settled(&self, configs: &[OutputConfig], stop: Option<&AtomicBool>, first: &mut dyn FnMut(&[Head]) -> Result<(), String>) -> Result<Vec<Head>, Unapplied> {
        for _ in 1..SETTLING_ATTEMPTS {
            match self.apply(configs, first) {
                Err(Unapplied { outdated: true, .. }) if !stop.is_some_and(|stop| stop.load(Ordering::Acquire)) => {}
                done => return done,
            }
        }
        self.apply(configs, first)
    }
    /// Reports the monitors, now and each time one comes or goes.
    fn watch(&self, on_change: Box<dyn FnMut(Vec<Head>) + Send>) -> Result<Self::Watch, String>;
    /// Whether this is a laptop with its lid closed.
    fn lid_closed(&self) -> bool;
    /// Keeps the way back for the next process, should this one end; `None`
    /// once it is no longer needed.
    fn note(&self, way_back: Option<&WayBack>) -> Result<(), Unnoted>;
    /// The way back a process that ended has left. It is this one's now.
    fn left_behind(&self) -> Result<Option<WayBack>, Unnoted>;
    /// The end of another process' change, by what was there before it
    /// (nothing if that isn't known). `None`: nobody can tell.
    fn end_elsewhere(&self) -> impl Future<Output = Option<Vec<OutputConfig>>> + Send;
    /// The next answer of a compositor that gave none.
    fn answer(&self) -> impl Future<Output = ()> + Send;

    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep_until(&self, at: Instant) -> impl Future<Output = ()> + Send {
        crate::runtime::sleep(at.saturating_duration_since(Instant::now()))
    }
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        crate::runtime::spawn("display-revert", task);
    }
    /// Runs blocking `work` off the runtime's own threads.
    fn unblock<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> impl Future<Output = T> + Send {
        crate::runtime::unblock(work)
    }
    /// [`Self::unblock`], in turn with the other display operations.
    fn queue<T: Send + 'static>(&self, work: impl FnOnce() -> Result<T, String> + Send + 'static) -> impl Future<Output = Result<T, String>> + Send {
        jobs::run(work)
    }
}

/// Why an arrangement isn't known to be on the screens.
#[derive(Debug)]
pub(super) struct Unapplied {
    pub error: String,
    /// It was sent, but nobody said what became of it: a compositor that is
    /// busy changing the mode may still get there.
    pub in_doubt: bool,
    /// The monitors changed before it was taken: it was meant for a state
    /// that is gone.
    pub outdated: bool,
}

impl From<String> for Unapplied {
    fn from(error: String) -> Self {
        Self { error, in_doubt: false, outdated: false }
    }
}

impl From<Unapplied> for String {
    fn from(unapplied: Unapplied) -> Self {
        unapplied.error
    }
}

/// Each attempt starts from a state the compositor has just told, so a few
/// see out monitors that come up one after the other.
const SETTLING_ATTEMPTS: usize = 5;
/// How far a monitor's refresh rate may be from the one asked for: a
/// computed mode rarely has it to the millihertz.
const REFRESH_TOLERANCE_MHZ: u32 = 500;
/// Undoing a change is tried again only while it still can be; nothing
/// runs once it was kept, undone, replaced or given up.
const REVERT_RETRY_SECONDS: u64 = 1;
/// Four attempts cover short compositor reloads without leaving an idle job.
/// A compositor that answers nothing gets one more once it does.
const MAX_REVERT_ATTEMPTS: usize = 4;
fn revert_retry_delay(attempts: usize) -> Option<Duration> {
    (attempts < MAX_REVERT_ATTEMPTS).then(|| Duration::from_secs(REVERT_RETRY_SECONDS << attempts.saturating_sub(1)))
}

/// Some links drop their monitor for a moment when its mode changes: the
/// trial goes on when it is back this soon.
const LINK_DROP_GRACE: Duration = Duration::from_secs(2);

/// Undoing a test before the process ends takes this long at most, also when
/// no monitor is connected: the shell's supervisor kills it two seconds
/// later. The rest is up to the next one, by what is on disk.
const FINISH_WITHIN: Duration = Duration::from_secs(6);

/// Compositors round scales to what their buffers allow.
const SCALE_TOLERANCE: f64 = 0.01;

/// The scale of a display nobody chose one for.
const PLAIN_SCALE: f32 = 1.0;

/// How a change being tested stands.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TestState {
    /// Nothing was tested, or the last change stayed.
    #[default]
    Idle,
    /// It is undone when the countdown ends.
    Counting,
    /// Time is up, and undoing it hasn't reached the screens yet.
    Reverting,
    /// The arrangement from before it is back.
    Reverted,
    /// Undoing it kept failing. Reverting by hand tries again.
    Failed,
}

/// A tested change that stays.
#[derive(Debug)]
pub struct Kept {
    /// The arrangement as it is on the screens.
    pub heads: Vec<Head>,
    /// The saved profile that was tested, if it was one.
    pub profile: Option<String>,
    /// Adaptive sync someone chose meanwhile, by connector.
    vrr: Vec<(String, VrrMode)>,
}

impl Kept {
    /// What to save.
    pub fn arrangement(&self) -> Vec<OutputConfig> {
        asked_for(&self.heads, &self.vrr)
    }
}

/// `heads` with the adaptive sync chosen for them.
fn asked_for(heads: &[Head], vrr: &[(String, VrrMode)]) -> Vec<OutputConfig> {
    heads.iter().map(|head| OutputConfig { vrr: vrr.iter().find(|(name, _)| *name == head.name).map(|(_, vrr)| *vrr), ..head.to_config() }).collect()
}

/// `heads` to arrange again after a reload: adaptive sync as it was asked
/// for, or as it is where a compositor reports just that.
fn to_put_back(heads: &[Head], vrr: &[(String, VrrMode)], kind: Option<CompositorKind>) -> Vec<OutputConfig> {
    let mut all = asked_for(heads, vrr);
    if !super::syncs_for_fullscreen(kind) {
        for (output, head) in all.iter_mut().zip(heads) {
            output.vrr = output.vrr.or(head.as_shown().vrr);
        }
    }
    all
}

struct Trial {
    /// What to restore.
    before: Vec<OutputConfig>,
    deadline: Instant,
    /// Every trial has its own, so a stale timer never undoes a newer one.
    generation: u64,
    /// The monitors connected when the change was made.
    monitors: Vec<String>,
    /// Those it shows something on: without one of them it can't be judged.
    needs: BTreeSet<Link>,
    /// How the screens were before it, if nobody said that it is on them.
    in_doubt: Option<Vec<Head>>,
    /// The saved profile it tests: kept, that is the one used last.
    profile: Option<String>,
    /// Adaptive sync it asks for, and the tests before it did.
    vrr: Vec<(String, VrrMode)>,
    /// Dropping it wakes the countdown.
    wake: Sender<()>,
}

/// The way back from a trial that is over but not undone yet.
struct Owed {
    before: Vec<OutputConfig>,
    generation: u64,
    /// Held while the countdown still tries; dropping it wakes that.
    trying: Option<Sender<()>>,
}

/// The last change that was tested.
#[derive(Default)]
enum Slot {
    /// It stayed, or something else took its place.
    #[default]
    Settled,
    Undone,
    Trial(Trial),
    /// Nothing waits for this one any longer.
    Owed(Owed),
}

impl Slot {
    fn before(&self) -> Option<&[OutputConfig]> {
        match self {
            Slot::Settled | Slot::Undone => None,
            Slot::Trial(Trial { before, .. }) | Slot::Owed(Owed { before, .. }) => Some(before),
        }
    }

    /// Whether restoring it was given up.
    fn failed(&self) -> bool {
        matches!(self, Slot::Owed(Owed { trying: None, .. }))
    }
}

/// How monitors were that went away before a change to them was undone: a
/// compositor may remember that change, and bring it back with them.
#[derive(Default)]
struct Away {
    before: Vec<Absent>,
    /// Held while someone waits for them; dropping it wakes that.
    waiting: Option<Sender<()>>,
}

/// Whether one that went away is among `heads`: on its own connector, or
/// found on another for the first time. Another monitor there isn't it.
fn is_back(absent: &Absent, heads: &[Head]) -> bool {
    let config = &absent.config;
    let (known, serial) = (|serial: &str| !serial.trim().is_empty(), &config.serial);
    heads.iter().any(|head| {
        (&head.make, &head.model) == (&config.make, &config.model)
            && (head.serial == *serial || !known(serial) || !known(&head.serial))
            && (head.name == config.name || !absent.elsewhere && wanted(head, heads, std::slice::from_ref(config)).is_some())
    })
}

/// Whether the screens are as `configs` asked for.
fn shows(heads: &[Head], configs: &[OutputConfig]) -> bool {
    plan(heads, configs).is_ok_and(|planned| {
        heads.iter().zip(planned).all(|(head, planned)| match planned {
            Planned::Disable => !head.enabled,
            Planned::Enable { mode, x, y, transform, scale, .. } => {
                let in_mode = match mode {
                    PlannedMode::Listed(i) => head.current_mode == Some(i),
                    PlannedMode::Custom { width, height, .. } => head.current().is_some_and(|now| (now.width, now.height) == (width, height)),
                    PlannedMode::Preferred(_) => true,
                };
                head.enabled && in_mode && (x, y, transform) == (head.x, head.y, head.transform) && (scale - head.scale).abs() < SCALE_TOLERANCE
            }
        })
    })
}

/// Whether the screens are as the saved `configs` have them, with what
/// [`shows`] passes over: adaptive sync, where the monitor says it, and a
/// custom mode's refresh rate.
fn restored(heads: &[Head], configs: &[OutputConfig]) -> bool {
    shows(heads, configs)
        && plan(heads, configs).is_ok_and(|planned| {
            heads.iter().zip(planned).all(|(head, planned)| match planned {
                Planned::Disable => true,
                Planned::Enable { mode, adaptive_sync, .. } => {
                    let at_rate = match mode {
                        PlannedMode::Custom { refresh_mhz, .. } => refresh_mhz == 0 || head.current().is_some_and(|now| now.refresh_mhz.abs_diff(refresh_mhz) < REFRESH_TOLERANCE_MHZ),
                        PlannedMode::Listed(_) | PlannedMode::Preferred(_) => true,
                    };
                    at_rate && adaptive_sync.is_none_or(|on| head.adaptive_sync == Some(on))
                }
            })
        })
}

/// The monitors connected, twins counted, whichever connector they are on.
fn monitors(heads: &[Head]) -> Vec<String> {
    let mut all: Vec<String> = heads.iter().map(Head::identity).collect();
    all.sort_unstable();
    all
}

/// The last arrangement someone chose, applied or kept after a trial.
struct Chosen {
    /// The [`Trials::ended`] count it brought.
    number: u64,
    /// The monitors it was made for.
    monitors: Vec<String>,
}

/// What became of an automatic arrangement.
pub(super) enum Automatic {
    Applied(Applied),
    /// Someone's own change is on trial or on its way: look again when
    /// that ended.
    Yielded,
    /// Another process is at a change of its own.
    Elsewhere,
    /// Its owner stopped.
    Stopped,
}

/// Monitors that came or went during a change someone asked for.
struct Held {
    heads: Vec<Head>,
    /// How many changes had ended by then: only a later end counts.
    since: u64,
}

/// Whether undoing a change reached the screens.
enum Settled {
    Restored,
    /// No monitor is connected, so there is nothing to restore it on.
    NoMonitor,
}

/// What the countdown does next.
#[derive(Debug, PartialEq)]
enum Next {
    Done,
    Retry(Duration),
    /// Undo the change as soon as a monitor is connected again.
    AwaitMonitor,
    /// Undo it once the compositor answers again.
    AwaitAnswer,
}

enum Event {
    Cancelled,
    Monitors(BTreeSet<Link>),
    /// The monitors can't be followed any longer.
    Unwatched,
    Due,
}

/// Whether a head would be on with `configs` applied.
fn stays_on(head: &Head, heads: &[Head], configs: &[OutputConfig]) -> bool {
    wanted(head, heads, configs).map_or(head.enabled, |c| c.enabled)
}

/// Laptop panels, by connector.
fn is_internal(head: &Head) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|kind| head.name.starts_with(kind))
}

/// `before`, with a connected display on: when it would leave none, the
/// one showing something now, else the laptop's panel, else the first, in
/// the mode the monitor prefers. Nobody sees the panel of a laptop with
/// its lid closed, so there any other display comes first.
fn with_a_display_on(heads: &[Head], before: &[OutputConfig], lid_closed: impl FnOnce() -> bool) -> Vec<OutputConfig> {
    let mut configs = before.to_vec();
    if heads.iter().any(|h| stays_on(h, heads, before)) {
        return configs;
    }
    let lid_closed = heads.iter().any(is_internal) && !heads.iter().all(is_internal) && lid_closed();
    if let Some(head) = heads.iter().min_by_key(|h| (lid_closed && is_internal(h), !h.enabled, !is_internal(h))) {
        configs.retain(|c| c.name != head.name);
        configs.push(plainly_on(head, OutputConfig { x: Some(0), y: Some(0), ..named_after(head, OutputConfig::default()) }));
    }
    configs
}

/// `config` for a display that was off, or is on only by a change nobody
/// kept: what it leaves open isn't taken from the screen, but is plain, in
/// the mode the monitor prefers, else its largest.
fn plainly_on(head: &Head, config: OutputConfig) -> OutputConfig {
    let best = || head.modes.iter().filter(|m| m.width > 0 && m.height > 0).max_by_key(|m| (m.preferred, i64::from(m.width) * i64::from(m.height), m.refresh_mhz));
    let (width, height, refresh_mhz) = match best().filter(|_| config.width.is_none()) {
        Some(m) => (Some(m.width as u32), Some(m.height as u32), Some(m.refresh_mhz.max(0) as u32).filter(|r| *r > 0)),
        None => (config.width, config.height, config.refresh_mhz),
    };
    OutputConfig {
        enabled: true,
        width,
        height,
        refresh_mhz,
        scale: config.scale.or(Some(PLAIN_SCALE)),
        transform: config.transform.or(Some(Transform::Normal)),
        vrr: config.vrr.or(Some(VrrMode::Off)),
        ..config
    }
}

/// `config` for exactly this head.
fn named_after(head: &Head, config: OutputConfig) -> OutputConfig {
    OutputConfig { name: head.name.clone(), make: head.make.clone(), model: head.model.clone(), serial: head.serial.clone(), ..config }
}

/// `configs` on top of `before`, for the connected `heads`: what `configs`
/// leaves open is as it was before.
fn on_top_of(heads: &[Head], before: &[OutputConfig], configs: &[OutputConfig]) -> Vec<OutputConfig> {
    let both = |asked: &OutputConfig, before: &OutputConfig| OutputConfig {
        width: asked.width.or(before.width),
        height: asked.height.or(before.height),
        refresh_mhz: if asked.width.is_some() { asked.refresh_mhz } else { asked.refresh_mhz.or(before.refresh_mhz) },
        scale: asked.scale.or(before.scale),
        transform: asked.transform.or(before.transform),
        x: asked.x.or(before.x),
        y: asked.y.or(before.y),
        vrr: asked.vrr.or(before.vrr),
        ..asked.clone()
    };
    heads
        .iter()
        .filter_map(|head| {
            let config = match (wanted(head, heads, configs), wanted(head, heads, before)) {
                (Some(asked), Some(before)) if asked.enabled && !before.enabled => plainly_on(head, both(asked, before)),
                (Some(asked), Some(before)) => both(asked, before),
                (one, other) => one.or(other)?.clone(),
            };
            Some(named_after(head, config))
        })
        .collect()
}

pub(super) fn still_testing() -> String {
    mandara_i18n::t("A display change is still being tested; keep or revert it first").into()
}

/// Every arrangement made here goes through one of these, so a trial, its
/// end, an automatic profile and a compositor reload never interleave.
pub(super) struct Trials<S> {
    screens: S,
    /// Held while the screens change.
    operation: Mutex<()>,
    /// Only ever held for a moment: the interface asks for the countdown.
    slot: Mutex<Slot>,
    away: Mutex<Away>,
    /// The process is about to end: no test begins any more.
    closing: AtomicBool,
    generation: AtomicU64,
    /// Counts explicit changes, as they are asked for.
    revision: AtomicU64,
    /// Counts explicit changes, as they end: applied, kept, undone, given
    /// up or refused.
    ended: AtomicU64,
    chosen: Mutex<Option<Chosen>>,
    waiting: Mutex<Vec<Sender<()>>>,
}

impl<S: Screens> Trials<S> {
    pub fn new(screens: S) -> Self {
        Self {
            screens,
            operation: Mutex::default(),
            slot: Mutex::default(),
            away: Mutex::default(),
            closing: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            ended: AtomicU64::new(0),
            chosen: Mutex::default(),
            waiting: Mutex::default(),
        }
    }

    pub fn revision(&self) -> Revision {
        Revision(self.revision.load(Ordering::SeqCst))
    }

    /// An explicit change begins: anything automatic planned before yields.
    fn asked(&self) -> Revision {
        Revision(self.revision.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn ended(&self) -> u64 {
        self.ended.load(Ordering::SeqCst)
    }

    fn testing(&self) -> bool {
        matches!(*self.slot.lock(), Slot::Trial(_))
    }

    pub fn state(&self) -> TestState {
        match &*self.slot.lock() {
            Slot::Settled => TestState::Idle,
            Slot::Undone => TestState::Reverted,
            Slot::Trial(trial) if trial.deadline > self.screens.now() => TestState::Counting,
            Slot::Trial(_) | Slot::Owed(Owed { trying: Some(_), .. }) => TestState::Reverting,
            Slot::Owed(Owed { trying: None, .. }) => TestState::Failed,
        }
    }

    /// Seconds left before a pending trial is undone.
    pub fn remaining(&self) -> Option<Duration> {
        match &*self.slot.lock() {
            Slot::Trial(trial) => Some(trial.deadline.saturating_duration_since(self.screens.now())),
            _ => None,
        }
    }

    /// Fills the slot, and what is on disk with it.
    fn put(&self, slot: Slot) {
        *self.slot.lock() = slot;
        self.note();
    }

    /// Notes what this process would leave behind. Another that is still at
    /// a change of its own keeps its note.
    fn note(&self) {
        if let Err(Unnoted::Failed(error)) = self.screens.note(self.left(&self.slot.lock()).as_ref()) {
            tracing::warn!("displays: noting the arrangement from before the test: {error}");
        }
    }

    fn left(&self, slot: &Slot) -> Option<WayBack> {
        let away = self.away.lock().before.clone();
        let before = slot.before().unwrap_or_default().to_vec();
        (slot.before().is_some() || !away.is_empty()).then(|| WayBack { before, failed: slot.failed(), away })
    }

    /// Takes over what a process that ended has left to undo, and begins to.
    /// One that couldn't undo it leaves that to whoever asks. Under
    /// `operation`, which the undoing waits for. Whether another process is
    /// at a change of its own.
    fn take_over(&'static self) -> bool {
        if self.can_revert() {
            return false;
        }
        let WayBack { before, failed, away } = match self.screens.left_behind() {
            Ok(Some(way_back)) => way_back,
            Ok(None) => return false,
            Err(Unnoted::Taken) => return true,
            Err(Unnoted::Failed(error)) => {
                tracing::warn!("displays: looking for the arrangement from before a test: {error}");
                return false;
            }
        };
        let ours = self.away.lock().before.len();
        self.remember(away);
        if before.is_empty() {
            if self.away.lock().before.len() != ours {
                self.note();
            }
        } else if failed {
            self.put(Slot::Owed(Owed { before, generation: self.next_generation(), trying: None }));
        } else {
            tracing::info!("displays: undoing a change whose countdown ended with its process");
            self.undo_from_now(before);
        }
        self.wait_for_those_away();
        false
    }

    /// Waits while another process is at a change of its own. Whether the
    /// screens are as they were before that, or it left undoing it to this
    /// one. A change that was kept is what someone chose.
    async fn undone_elsewhere(&'static self) -> bool {
        let mut before = Vec::new();
        loop {
            match self.screens.end_elsewhere().await {
                Some(known) if !known.is_empty() => before = known,
                Some(_) => {}
                None => return false,
            }
            let was = before.clone();
            let look = move || {
                let _operation = self.operation.lock();
                if self.take_over() {
                    return None;
                }
                Some(self.can_revert() || !was.is_empty() && self.screens.heads().is_ok_and(|heads| shows(&heads, &was)))
            };
            if let Some(undone) = self.screens.unblock(look).await {
                return undone;
            }
        }
    }

    /// Adds `absent` to those that went away.
    fn remember(&self, absent: impl IntoIterator<Item = Absent>) {
        let same = |a: &OutputConfig, b: &OutputConfig| (&a.name, &a.make, &a.model, &a.serial) == (&b.name, &b.make, &b.model, &b.serial);
        let mut away = self.away.lock();
        for absent in absent {
            match away.before.iter_mut().find(|known| same(&known.config, &absent.config)) {
                Some(known) => known.elsewhere |= absent.elsewhere,
                None => away.before.push(absent),
            }
        }
    }

    /// Ends a change that was tested with `slot`, now that an arrangement
    /// for `heads` is on the screens. Monitors that aren't there keep theirs
    /// until they are.
    fn end(&'static self, slot: Slot, heads: &[Head]) {
        let ended = std::mem::replace(&mut *self.slot.lock(), slot);
        self.sort_away(ended.before().unwrap_or_default(), heads);
        self.note();
    }

    /// How those among `heads` were that went away and that nobody has got
    /// to since they are back.
    fn those_back(&self, heads: &[Head]) -> Vec<OutputConfig> {
        self.away.lock().before.iter().filter(|absent| is_back(absent, heads)).map(|absent| absent.config.clone()).collect()
    }

    /// Those of `before` that aren't among `heads` are away now, and `heads`
    /// no longer are. One on another connector is, for its own.
    fn sort_away(&'static self, before: &[OutputConfig], heads: &[Head]) {
        self.remember(before.iter().map(|config| Absent { config: config.clone(), elsewhere: false }));
        {
            let mut away = self.away.lock();
            for absent in &mut away.before {
                absent.elsewhere |= is_back(absent, heads);
            }
            away.before.retain(|absent| !is_back(absent, heads));
        }
        self.wait_for_those_away();
    }

    /// [`Self::resume`], unless the screens are changing right now.
    pub fn look_up(&'static self) {
        if let Some(_operation) = self.operation.try_lock() {
            self.take_over();
        }
    }

    /// Undoes a change whose countdown ended with its process. One that
    /// couldn't be undone waits for someone to ask.
    pub fn resume(&'static self) {
        let _operation = self.operation.lock();
        self.take_over();
    }

    /// Starts undoing a change right away, as a countdown that is up.
    fn undo_from_now(&'static self, before: Vec<OutputConfig>) {
        let generation = self.next_generation();
        let (wake, cancelled) = async_channel::bounded(1);
        self.put(Slot::Owed(Owed { before, generation, trying: Some(wake) }));
        self.screens.spawn(self.countdown(generation, self.screens.now(), cancelled));
    }

    /// Undoes what is still on trial, or is about to be, and returns once it
    /// is undone or can't be within [`FINISH_WITHIN`]. What was asked for but
    /// hasn't begun won't.
    pub fn finish(&'static self) -> BoxFuture<'static, ()> {
        // Boxed here: only for screens of any kind can the compiler tell
        // that this may move between threads.
        async move {
            self.closing.store(true, Ordering::SeqCst);
            let too_long = self.screens.sleep_until(self.screens.now() + FINISH_WITHIN);
            let ends = self.ends();
            let begin = move || {
                // An arrangement on its way to the screens gets there first.
                let _operation = self.operation.lock();
                let before = self.slot.lock().before().map(<[_]>::to_vec);
                if let Some(before) = before
                    && matches!(self.state(), TestState::Counting | TestState::Reverting)
                {
                    self.asked();
                    self.undo_from_now(before);
                }
                Ok::<_, String>(())
            };
            let undone = async {
                // Behind whatever waits for its turn, unless that is too much.
                if self.screens.queue(begin).await.is_err() {
                    self.screens.unblock(begin).await.ok();
                }
                while self.state() == TestState::Reverting && ends.recv().await.is_ok() {}
            };
            select(std::pin::pin!(undone), std::pin::pin!(too_long)).await;
            self.closing.store(false, Ordering::SeqCst);
        }
        .boxed()
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// What was there before the last tested change, until that is kept,
    /// undone or replaced. Under `operation`.
    fn before(&'static self) -> Option<Vec<OutputConfig>> {
        self.take_over();
        self.slot.lock().before().map(<[_]>::to_vec)
    }

    pub fn can_revert(&self) -> bool {
        matches!(*self.slot.lock(), Slot::Trial(_) | Slot::Owed(_))
    }

    /// What the countdown `of` restores, while that is still its business.
    fn before_of(&self, of: u64) -> Option<Vec<OutputConfig>> {
        match &*self.slot.lock() {
            Slot::Trial(Trial { before, generation, .. }) | Slot::Owed(Owed { before, generation, trying: Some(_) }) if *generation == of => Some(before.clone()),
            _ => None,
        }
    }

    /// Hears of every end of a change someone asked for, from now on.
    fn ends(&self) -> Receiver<()> {
        let (tx, rx) = async_channel::bounded(1);
        let mut waiting = self.waiting.lock();
        waiting.retain(|w| !w.is_closed());
        waiting.push(tx);
        rx
    }

    /// A change someone asked for ended: it is their choice for the
    /// monitors `chosen`, or it doesn't stay. Tells those who waited.
    fn over(&self, chosen: Option<Vec<String>>) {
        {
            let mut last = self.chosen.lock();
            let number = self.ended.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(monitors) = chosen {
                *last = Some(Chosen { number, monitors });
            }
        }
        self.waiting.lock().retain(|w| w.force_send(()).is_ok());
    }

    /// A change someone asked for never reached the screens: what yielded
    /// to it may go on, unless a trial is still running.
    fn refused(&self) {
        if !self.testing() {
            self.over(None);
        }
    }

    /// Applies `configs`, trying again while the monitors settle until
    /// `stop` is set, and reads the screens back.
    fn arrange_and_snapshot(&self, configs: &[OutputConfig], stop: Option<&AtomicBool>) -> Result<Vec<Head>, String> {
        let mut before = Vec::new();
        let applied = self.screens.apply_settled(configs, stop, &mut |heads| {
            before = heads.to_vec();
            Ok(())
        });
        let accepted = match applied {
            Ok(_) => self.screens.heads(),
            // It may still get there, and nobody would know.
            Err(Unapplied { error, in_doubt: true, .. }) => Err(error),
            Err(refused) => return Err(refused.error),
        };
        accepted_snapshot(&before, || accepted, |outputs| Ok(self.screens.arrange(outputs).map(|_| ())?))
    }

    /// `configs`, taking the place of a change that wasn't kept: whatever
    /// they don't mention goes back to how it was before that, so nothing
    /// untested stays.
    fn in_its_place<'a>(&'static self, configs: &'a [OutputConfig]) -> Result<Cow<'a, [OutputConfig]>, String> {
        let mut before = self.before().unwrap_or_default();
        if before.is_empty() && self.away.lock().before.is_empty() {
            return Ok(Cow::Borrowed(configs));
        }
        let heads = self.screens.heads()?;
        before.extend(self.those_back(&heads));
        if before.is_empty() {
            return Ok(Cow::Borrowed(configs));
        }
        let all = on_top_of(&heads, &before, configs);
        // Only an arrangement that is all off by itself is refused as such.
        let lit = heads.iter().any(|h| stays_on(h, &heads, configs));
        Ok(Cow::Owned(if lit { with_a_display_on(&heads, &all, || self.screens.lid_closed()) } else { all }))
    }

    /// An arrangement reached the screens in place of the last tested
    /// change: there is nothing left to undo.
    fn settled(&'static self, heads: &[Head]) {
        self.end(Slot::Settled, heads);
    }

    /// Applies an arrangement someone asked for. It replaces a change on
    /// trial, whose countdown must not undo it later.
    pub fn apply_and_snapshot(&'static self, configs: &[OutputConfig]) -> Result<Applied, String> {
        let revision = self.asked();
        let _operation = self.operation.lock();
        let heads = self.in_its_place(configs).and_then(|configs| self.arrange_and_snapshot(&configs, None)).inspect_err(|_| self.refused())?;
        self.settled(&heads);
        self.over(Some(monitors(&heads)));
        Ok(Applied { revision, heads })
    }

    /// Applies an automatic arrangement unless its owner stopped or someone
    /// began a change of their own since `expected`, or ended one after the
    /// first `since`.
    pub fn apply_if_active(&'static self, configs: &[OutputConfig], (expected, since): (Revision, u64), stop: &AtomicBool) -> Result<Automatic, String> {
        let _operation = self.operation.lock();
        if stop.load(Ordering::Acquire) {
            return Ok(Automatic::Stopped);
        }
        if self.testing() || self.revision() != expected || self.ended() != since {
            return Ok(Automatic::Yielded);
        }
        if self.take_over() {
            return Ok(Automatic::Elsewhere);
        }
        let revision = self.asked();
        let heads = self.arrange_and_snapshot(&self.in_its_place(configs)?, Some(stop))?;
        self.settled(&heads);
        Ok(Automatic::Applied(Applied { revision, heads }))
    }

    /// Restores `saved`, or the profile for these monitors, unless someone
    /// began a change since `expected`. One that another process is testing
    /// is waited for.
    pub async fn restore(&'static self, saved: Vec<OutputConfig>, profiles: Option<mandara_config::outputs::DisplaysConfig>, expected: Revision) -> Result<(), String> {
        let wanted = Arc::new((saved, profiles));
        loop {
            let wanted = wanted.clone();
            if self.screens.unblock(move || self.restore_now(&wanted.0, wanted.1.as_ref(), expected)).await? || !self.undone_elsewhere().await {
                return Ok(());
            }
        }
    }

    /// Whether it could: not while another process tests a change.
    fn restore_now(&'static self, saved: &[OutputConfig], profiles: Option<&mandara_config::outputs::DisplaysConfig>, expected: Revision) -> Result<bool, String> {
        let _operation = self.operation.lock();
        if self.revision() != expected || self.testing() {
            return Ok(true);
        }
        if self.take_over() {
            return Ok(false);
        }
        let heads = self.screens.heads()?;
        let profile = profiles.and_then(|profiles| profiles.matching_profile(&identities(&heads)));
        let saved = profile.map_or(saved, |profile| profile.outputs.as_slice());
        if self.revision() == expected && !saved.is_empty() {
            self.screens.arrange(&self.in_its_place(saved)?)?;
            self.settled(&heads);
        }
        Ok(true)
    }

    pub fn reload_preserving<T>(&'static self, saved: &[OutputConfig], preserve_current: bool, expected: Revision, reload: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let _operation = self.operation.lock();
        let live = self.screens.heads().ok();
        let preserved = live.as_ref().filter(|_| preserve_current || self.revision() != expected || self.testing() || self.take_over()).map(|heads| match &*self.slot.lock() {
            Slot::Trial(trial) => to_put_back(heads, &trial.vrr, super::detected()),
            _ => to_put_back(heads, &[], super::detected()),
        });
        let result = reload()?;
        // Always arranged again, even if the monitors still look the same:
        // Sway and scroll answer before they reload, and put their file's
        // displays back only after that.
        match preserved {
            // The same arrangement as before: whatever is still to undo is.
            Some(current) if !current.is_empty() => {
                self.screens.arrange(&current)?;
            }
            _ => {
                if let Some(heads) = live.filter(|_| !saved.is_empty()) {
                    self.screens.arrange(&self.in_its_place(saved)?)?;
                    self.settled(&heads);
                }
            }
        }
        Ok(result)
    }

    // ── A change on trial ───────────────────────────────────────────────────

    pub fn try_edits(&'static self, before: &[OutputConfig], draft: &[OutputConfig], wait: Duration) -> Result<(), String> {
        self.asked();
        let _operation = self.operation.lock();
        let merged = self.screens.heads().and_then(|heads| merge_edits(before, draft, &heads.iter().map(Head::to_config).collect::<Vec<_>>()));
        self.begin(&merged.inspect_err(|_| self.refused())?, wait)
    }

    pub fn try_change(&'static self, configs: &[OutputConfig], wait: Duration) -> Result<(), String> {
        self.asked();
        let _operation = self.operation.lock();
        self.begin(configs, wait)
    }

    /// [`Self::try_change`] to the saved profile `id`.
    pub fn try_profile(&'static self, configs: &[OutputConfig], id: String, wait: Duration) -> Result<(), String> {
        self.asked();
        let _operation = self.operation.lock();
        self.begin(configs, wait)?;
        if let Slot::Trial(trial) = &mut *self.slot.lock() {
            trial.profile = Some(id);
        }
        Ok(())
    }

    /// Applies `configs` and starts the countdown. The state from before
    /// the first of several chained trials is the one restored, with the
    /// monitors that came since as they were found.
    ///
    /// The way back is there before anything is sent: this process may end
    /// while the screens change.
    fn begin(&'static self, configs: &[OutputConfig], wait: Duration) -> Result<(), String> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(mandara_i18n::t("The displays changed meanwhile; try again").into());
        }
        self.take_over();
        let generation = self.next_generation();
        let (wake, cancelled) = async_channel::bounded(1);
        let mut wake = Some(wake);
        let mut earlier = None;
        let applied = self.screens.apply(configs, &mut |heads| {
            let trial = Slot::Trial(Trial {
                before: self.before_with(heads),
                vrr: self.chosen_vrr(heads, configs),
                deadline: self.screens.now() + wait,
                generation,
                monitors: monitors(heads),
                needs: heads.iter().filter(|h| stays_on(h, heads, configs)).map(link).collect(),
                in_doubt: None,
                profile: None,
                wake: wake.take().ok_or("asked twice")?,
            });
            self.screens.note(self.left(&trial).as_ref()).map_err(|unnoted| match unnoted {
                Unnoted::Taken => still_testing(),
                Unnoted::Failed(error) => mandara_i18n::tf("The test didn't start, as the current arrangement couldn't be saved: {error}", &[("error", &error)]),
            })?;
            earlier = Some((std::mem::replace(&mut *self.slot.lock(), trial), heads.to_vec()));
            Ok(())
        });
        let in_doubt = matches!(applied, Err(Unapplied { in_doubt: true, .. }));
        let earlier = match (applied, earlier) {
            // In doubt, it counts as applied: the countdown undoes it.
            (Ok(_) | Err(Unapplied { in_doubt: true, .. }), Some(earlier)) => earlier,
            (applied, earlier) => {
                if let Some((slot, _)) = earlier {
                    self.put(slot);
                }
                self.refused();
                return applied.map(|_| ()).map_err(String::from);
            }
        };
        let deadline = self.screens.now() + wait;
        let (slot, heads) = earlier;
        if let Slot::Trial(trial) = &mut *self.slot.lock() {
            trial.deadline = deadline;
            // What nobody can see on the screens isn't waited for.
            trial.in_doubt = (in_doubt && !shows(&heads, configs)).then(|| heads.clone());
        }
        self.sort_away(slot.before().filter(|_| slot.failed()).unwrap_or_default(), &heads);
        self.note();
        self.screens.spawn(self.countdown(generation, deadline, cancelled));
        Ok(())
    }

    /// Adaptive sync `configs` ask for, over what the test before this one did.
    fn chosen_vrr(&self, heads: &[Head], configs: &[OutputConfig]) -> Vec<(String, VrrMode)> {
        let earlier = match &*self.slot.lock() {
            Slot::Trial(trial) => trial.vrr.clone(),
            _ => Vec::new(),
        };
        let mut chosen: Vec<_> = heads.iter().filter_map(|head| Some((head.name.clone(), wanted(head, heads, configs)?.vrr?))).collect();
        for (name, vrr) in earlier {
            if !chosen.iter().any(|(other, _)| *other == name) {
                chosen.push((name, vrr));
            }
        }
        chosen
    }

    /// What a test that begins with `heads` restores. An arrangement that
    /// couldn't be restored may be days old: what is on the screens now is
    /// what someone sees and works with, unless that is nothing.
    fn before_with(&self, heads: &[Head]) -> Vec<OutputConfig> {
        let slot = self.slot.lock();
        let stale = slot.failed() && heads.iter().any(|h| h.enabled);
        let mut before = slot.before().filter(|_| !stale).unwrap_or_default().to_vec();
        before.extend(self.those_back(heads));
        let came: Vec<_> = heads.iter().filter(|h| wanted(h, heads, &before).is_none()).map(Head::as_shown).collect();
        before.extend(came);
        before
    }

    pub fn confirm_and_snapshot(&'static self) -> Result<Option<Kept>, String> {
        let _operation = self.operation.lock();
        if !self.testing() {
            return Ok(None);
        }
        self.asked();
        let heads = self.screens.heads()?;
        // The monitor it was for just went: this isn't what they saw.
        if !heads.iter().any(|h| h.enabled) {
            return Err(mandara_i18n::t("The displays changed meanwhile; try again").into());
        }
        let (made_for, in_doubt, profile, vrr) = match &mut *self.slot.lock() {
            Slot::Trial(trial) => (trial.monitors.clone(), trial.in_doubt.clone(), trial.profile.clone(), trial.vrr.clone()),
            _ => return Ok(None),
        };
        // It is still on its way: nobody has seen it yet. A compositor may
        // adjust what it was asked for, so any change will do.
        let unchanged = |before: Vec<Head>| heads.iter().all(|now| before.iter().find(|head| head.name == now.name).is_none_or(|head| head == now));
        if in_doubt.is_some_and(unchanged) {
            return Err(mandara_i18n::t("Display controls are busy; try again in a moment").into());
        }
        // All of it stays, also on a monitor that went meanwhile.
        *self.slot.lock() = Slot::Settled;
        self.settled(&heads);
        self.over(Some(made_for));
        Ok(Some(Kept { heads, profile, vrr }))
    }

    /// The arrangement on the screens, for someone who wants to save it: not
    /// while it is only being tested.
    pub fn heads_to_save(&'static self) -> Result<Vec<Head>, String> {
        let _operation = self.operation.lock();
        if self.take_over() || matches!(self.state(), TestState::Counting | TestState::Reverting) {
            return Err(still_testing());
        }
        self.screens.heads()
    }

    /// What is on the screens stays, and the arrangement that couldn't be
    /// restored is forgotten, but for monitors that aren't there. A change
    /// still on trial isn't.
    pub fn dismiss(&'static self) -> Result<bool, String> {
        let _operation = self.operation.lock();
        self.take_over();
        let failed = self.slot.lock().failed();
        if failed {
            self.end(Slot::Settled, &self.screens.heads()?);
            self.over(None);
        }
        Ok(failed)
    }

    /// Undoes a change on trial, or one that couldn't be undone by itself.
    pub fn revert_now(&'static self) -> Result<bool, String> {
        let _operation = self.operation.lock();
        let Some(before) = self.before() else { return Ok(false) };
        self.asked();
        match self.settle(&before)? {
            Settled::Restored => Ok(true),
            Settled::NoMonitor => Err(mandara_i18n::t("The displays changed meanwhile; try again").into()),
        }
    }

    /// Restores `before` as far as the connected monitors allow, which ends
    /// the trial.
    fn settle(&'static self, before: &[OutputConfig]) -> Result<Settled, String> {
        let heads = self.screens.heads()?;
        if heads.is_empty() {
            return Ok(Settled::NoMonitor);
        }
        let before = [before, &self.those_back(&heads)].concat();
        self.screens.arrange(&with_a_display_on(&heads, &before, || self.screens.lid_closed()))?;
        self.end(Slot::Undone, &heads);
        self.over(None);
        Ok(Settled::Restored)
    }

    /// The last resort once restoring kept failing: leaves the screens as
    /// they are, but never all of them off. Whether the compositor answers.
    fn leave_a_display_on(&self) -> bool {
        let Ok(heads) = self.screens.heads() else { return false };
        if !heads.is_empty()
            && !heads.iter().any(|h| h.enabled)
            && let Err(Unapplied { error, .. }) = self.screens.arrange(&with_a_display_on(&heads, &[], || self.screens.lid_closed()))
        {
            tracing::warn!("displays: turning a display on failed: {error}");
        }
        true
    }

    /// The trial is over for everyone who waits for it, though its way back
    /// is still owed. `trying`: the countdown goes on restoring it.
    fn owe(&self, trying: bool) {
        {
            let mut slot = self.slot.lock();
            *slot = match std::mem::take(&mut *slot) {
                Slot::Trial(Trial { before, generation, wake, .. }) => Slot::Owed(Owed { before, generation, trying: trying.then_some(wake) }),
                Slot::Owed(Owed { before, generation, trying: wake }) => Slot::Owed(Owed { before, generation, trying: wake.filter(|_| trying) }),
                other => other,
            };
        }
        self.note();
        self.over(None);
    }

    /// Undoes the change of the countdown `generation`, for the `attempts`th
    /// time. `cut`: monitors went away, so nothing may wait for it any
    /// longer, whether or not it can be undone right now.
    fn undo(&'static self, generation: u64, attempts: usize, watched: bool, cut: bool) -> Next {
        let _operation = self.operation.lock();
        let Some(before) = self.before_of(generation) else { return Next::Done };
        let error = match self.settle(&before) {
            Ok(Settled::Restored) => return Next::Done,
            Ok(Settled::NoMonitor) if watched => return Next::AwaitMonitor,
            Ok(Settled::NoMonitor) => "no monitor is connected".to_string(),
            Err(error) => error,
        };
        if let Some(delay) = revert_retry_delay(attempts) {
            tracing::debug!("displays: undoing the tested change: {error}");
            if cut {
                self.owe(true);
            }
            return Next::Retry(delay);
        }
        tracing::warn!("displays: undoing the tested change failed: {error}");
        // One that is frozen gets one more try when it answers. This process
        // may be gone by then: the next goes on undoing it.
        let frozen = !self.leave_a_display_on() && attempts == MAX_REVERT_ATTEMPTS;
        self.owe(frozen);
        if frozen { Next::AwaitAnswer } else { Next::Done }
    }

    /// Whether the trial `generation` can't finish with `connected`: a
    /// monitor it shows something on is gone. With none connected there is
    /// nothing to restore it on yet. While another test is being applied it
    /// may miss one: that test may still be refused.
    fn misses(&self, generation: u64, connected: &BTreeSet<Link>) -> bool {
        !connected.is_empty() && matches!(&*self.slot.lock(), Slot::Trial(t) if t.generation != generation || !t.needs.is_subset(connected))
    }

    /// The monitors from now on, starting with those connected now.
    fn monitors(&self) -> Option<(S::Watch, Receiver<BTreeSet<Link>>)> {
        let (tx, monitors) = async_channel::bounded(1);
        self.screens
            .watch(Box::new(move |heads| {
                let _ = tx.force_send(links(&heads));
            }))
            .inspect_err(|error| tracing::warn!("displays: following the monitors during a test: {error}"))
            .ok()
            .map(|watch| (watch, monitors))
    }

    /// Follows the monitors for as long as the trial lasts, and undoes it
    /// when its time is up or it can't finish.
    async fn countdown(&'static self, generation: u64, deadline: Instant, cancelled: Receiver<()>) {
        let mut watch = self.monitors();
        // When to undo it next; `None` while no monitor is connected.
        let mut due = Some(deadline);
        // A monitor it needs is gone: when to stop waiting for it.
        let mut grace = None;
        let mut attempts = 0;
        loop {
            let wake = due.into_iter().chain(grace).min();
            let cut = match self.next_event(&cancelled, watch.as_ref().map(|(_, monitors)| monitors), wake).await {
                Event::Cancelled => return,
                Event::Unwatched => {
                    watch = None;
                    // Nobody will tell when a monitor returns.
                    due.get_or_insert_with(|| self.screens.now());
                    continue;
                }
                // What it waited for.
                Event::Monitors(connected) if due.is_none() => {
                    if connected.is_empty() {
                        continue;
                    }
                    true
                }
                Event::Monitors(connected) => {
                    let missing = self.misses(generation, &connected);
                    if !missing || attempts == 0 {
                        grace = missing.then(|| grace.unwrap_or_else(|| self.screens.now() + LINK_DROP_GRACE));
                        continue;
                    }
                    true
                }
                Event::Due if wake == due => false,
                Event::Due => {
                    grace = None;
                    let gone = move || {
                        let _operation = self.operation.lock();
                        self.screens.heads().map_or(true, |heads| self.misses(generation, &links(&heads)))
                    };
                    if !self.screens.unblock(gone).await {
                        continue;
                    }
                    true
                }
            };
            attempts += 1;
            grace = None;
            let watched = watch.is_some();
            match self.screens.unblock(move || self.undo(generation, attempts, watched, cut)).await {
                Next::Done => return,
                Next::Retry(delay) => due = Some(self.screens.now() + delay),
                Next::AwaitMonitor => {
                    // Followed afresh, it hears of a monitor that came back
                    // before anyone waited for it.
                    watch = self.monitors();
                    due = watch.is_none().then(|| self.screens.now());
                    attempts = 0;
                }
                Next::AwaitAnswer => {
                    self.screens.answer().await;
                    due = Some(self.screens.now());
                }
            }
        }
    }

    // ── Monitors that went away during a test ───────────────────────────────

    /// Waits for them while there are any.
    fn wait_for_those_away(&'static self) {
        let mut away = self.away.lock();
        if away.before.is_empty() {
            away.waiting = None;
        } else if away.waiting.as_ref().is_none_or(Sender::is_closed) {
            let (wake, cancelled) = async_channel::bounded(1);
            away.waiting = Some(wake);
            self.screens.spawn(self.welcome_back(cancelled));
        }
    }

    /// Follows the monitors, and gives each that is back the arrangement it
    /// had before the test.
    async fn welcome_back(&'static self, cancelled: Receiver<()>) {
        let Some((_watch, monitors)) = self.monitors() else { return };
        let mut attempts = 0;
        let mut due = None;
        loop {
            match self.next_event(&cancelled, Some(&monitors), due).await {
                Event::Cancelled | Event::Unwatched => return,
                Event::Monitors(_) => attempts = 0,
                Event::Due => {}
            }
            attempts += 1;
            due = match self.screens.unblock(|| self.restore_those_back()).await {
                Ok(true) => None,
                // That is no failed attempt, and ends by itself.
                Ok(false) => {
                    attempts = 0;
                    self.screens.end_elsewhere().await.map(|_| self.screens.now())
                }
                Err(error) => {
                    tracing::debug!("displays: restoring a monitor that is back: {error}");
                    // As for a change on trial: one more try after a freeze.
                    if attempts == MAX_REVERT_ATTEMPTS && self.screens.unblock(|| self.screens.heads().is_err()).await {
                        self.screens.answer().await;
                        Some(self.screens.now())
                    } else {
                        revert_retry_delay(attempts).map(|delay| self.screens.now() + delay)
                    }
                }
            };
        }
    }

    /// Whether it could: not while another process tests a change.
    fn restore_those_back(&'static self) -> Result<bool, String> {
        let _operation = self.operation.lock();
        // Another process may have ended meanwhile, and left its way back
        // where this one notes its own.
        if self.take_over() {
            return Ok(false);
        }
        let heads = self.screens.heads()?;
        let back = self.those_back(&heads);
        if !back.is_empty() {
            self.screens.arrange(&with_a_display_on(&heads, &back, || self.screens.lid_closed()))?;
            self.sort_away(&[], &heads);
            self.note();
        }
        Ok(true)
    }

    async fn next_event(&self, cancelled: &Receiver<()>, monitors: Option<&Receiver<BTreeSet<Link>>>, wake: Option<Instant>) -> Event {
        let monitors = async {
            match monitors {
                Some(monitors) => monitors.recv().await.map_or(Event::Unwatched, Event::Monitors),
                None => pending().await,
            }
        };
        let due = async {
            match wake {
                Some(at) => self.screens.sleep_until(at).await,
                None => pending().await,
            }
            Event::Due
        };
        let cancelled = async {
            let _ = cancelled.recv().await;
            Event::Cancelled
        };
        let (monitors, due) = (std::pin::pin!(monitors), std::pin::pin!(due));
        let changed = select(monitors, due);
        match select(std::pin::pin!(cancelled), changed).await {
            Either::Left((event, _)) => event,
            Either::Right((either, _)) => either.factor_first().0,
        }
    }

    // ── Saved profiles that apply themselves ────────────────────────────────

    /// The monitors to look at again, unless the change they waited for is
    /// still on, or someone chose an arrangement for these very monitors.
    fn look_again(&self, held: &mut Option<Held>) -> Option<Vec<Head>> {
        let ended = self.ended();
        let held = held.take_if(|held| ended > held.since)?;
        let chosen = self.chosen.lock().as_ref().is_some_and(|c| c.number > held.since && c.monitors == monitors(&held.heads));
        (!chosen).then_some(held.heads)
    }

    /// Applies the profile that `matching` picks each time the monitors
    /// change, until `heads` closes. What comes in during a change someone
    /// asked for is looked at when that ends.
    pub fn follow(
        &'static self,
        heads: Receiver<Vec<Head>>,
        stop: Arc<AtomicBool>,
        mut matching: impl FnMut(&BTreeSet<String>) -> Option<DisplayProfile>,
        mut applied: impl FnMut(DisplayProfile, Applied),
    ) -> impl Future<Output = ()> {
        let ends = self.ends();
        async move {
            let mut held: Option<Held> = None;
            loop {
                let looked = match select(std::pin::pin!(heads.recv()), std::pin::pin!(ends.recv())).await {
                    Either::Left((Ok(mut newest), _)) => {
                        while let Ok(newer) = heads.try_recv() {
                            newest = newer;
                        }
                        newest
                    }
                    Either::Right((Ok(()), _)) => match self.look_again(&mut held) {
                        Some(heads) => heads,
                        None => continue,
                    },
                    _ => return,
                };
                held = None;
                // Read before anything that could end meanwhile.
                let since = self.ended();
                if self.testing() {
                    held = Some(Held { heads: looked, since });
                    continue;
                }
                let Some(mut profile) = matching(&identities(&looked)) else { continue };
                if profile.is_saved_arrangement() {
                    // Never dark: a screen it keeps off comes on once the
                    // others are gone.
                    profile.outputs = with_a_display_on(&looked, &profile.outputs, || self.screens.lid_closed());
                    if restored(&looked, &profile.outputs) {
                        continue;
                    }
                    tracing::info!("displays: putting the saved arrangement back");
                } else {
                    tracing::info!("displays: applying profile {:?}", profile.name);
                }
                let (outputs, stopped, expected) = (profile.outputs.clone(), stop.clone(), self.revision());
                match self.screens.queue(move || self.apply_if_active(&outputs, (expected, since), &stopped)).await {
                    Ok(Automatic::Applied(now)) if !stop.load(Ordering::Acquire) && self.revision() == now.revision => applied(profile, now),
                    Ok(Automatic::Yielded) => held = Some(Held { heads: looked, since }),
                    Ok(Automatic::Elsewhere) => {
                        if self.undone_elsewhere().await {
                            held = Some(Held { heads: looked, since });
                            self.over(None);
                        }
                    }
                    Ok(Automatic::Applied(_) | Automatic::Stopped) => {}
                    Err(error) => tracing::warn!("applying automatic display profile: {error}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
