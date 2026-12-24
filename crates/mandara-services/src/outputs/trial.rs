//! Changes to the displays, one at a time: a change on trial is undone by
//! itself unless it is kept, and saved profiles apply on their own when
//! monitors come and go.
//!
//! A profile waits only while the trial can still finish. The trial ends
//! once a monitor it shows something on stays away, and gives up when
//! undoing it keeps failing. A connected display is left on, and what was
//! there before stays at hand ([`Slot::Owed`]) until it, or an arrangement
//! someone asks for, has reached the screens. [`Trials::follow`] looks
//! again at monitors that came or went meanwhile: it is woken by the end
//! of the trial, nothing polls.

use std::borrow::Cow;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use futures::future::{Either, pending, select};
use mandara_config::outputs::DisplayProfile;
use parking_lot::Mutex;

use super::way_back::WayBack;
use super::*;

/// The displays a trial runs on, and what it waits and works with.
pub(super) trait Screens: Send + Sync + 'static {
    /// Following the monitors lasts as long as this.
    type Watch: Send;
    fn heads(&self) -> Result<Vec<Head>, String>;
    /// Applies `configs` on top of the current state and returns the state
    /// before the change.
    fn apply(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, String>;
    /// Reports the monitors, now and each time one comes or goes.
    fn watch(&self, on_change: Box<dyn FnMut(Vec<Head>) + Send>) -> Result<Self::Watch, String>;
    /// Whether this is a laptop with its lid closed.
    fn lid_closed(&self) -> bool;
    /// Keeps the way back for the next process, should this one end; `None`
    /// once it is no longer needed.
    fn note(&self, way_back: Option<&WayBack>);
    /// The way back a process that ended has left. It is this one's now.
    fn left_behind(&self) -> Option<WayBack>;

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

/// Undoing a change is tried again only while it still can be; nothing
/// runs once it was kept, undone, replaced or given up.
const REVERT_RETRY_SECONDS: u64 = 1;
/// Four attempts cover short compositor reloads without leaving an idle job.
const MAX_REVERT_ATTEMPTS: usize = 4;
fn revert_retry_delay(attempts: usize) -> Option<Duration> {
    (attempts < MAX_REVERT_ATTEMPTS).then(|| Duration::from_secs(REVERT_RETRY_SECONDS << attempts.saturating_sub(1)))
}

/// Some links drop their monitor for a moment when its mode changes: the
/// trial goes on when it is back this soon.
const LINK_DROP_GRACE: Duration = Duration::from_secs(2);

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
    fn way_back(&self) -> Option<WayBack> {
        match self {
            Slot::Settled | Slot::Undone => None,
            Slot::Trial(Trial { before, .. }) => Some(WayBack { before: before.clone(), failed: false }),
            Slot::Owed(Owed { before, trying, .. }) => Some(WayBack { before: before.clone(), failed: trying.is_none() }),
        }
    }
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

/// Every arrangement made here goes through one of these, so a trial, its
/// end, an automatic profile and a compositor reload never interleave.
pub(super) struct Trials<S> {
    screens: S,
    /// Held while the screens change.
    operation: Mutex<()>,
    /// Only ever held for a moment: the interface asks for the countdown.
    slot: Mutex<Slot>,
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
        self.screens.note(slot.way_back().as_ref());
        *self.slot.lock() = slot;
    }

    /// Takes over what a process that ended has left to undo. Under
    /// `operation`.
    fn take_over(&self) -> Option<WayBack> {
        if self.can_revert() {
            return None;
        }
        let way_back = self.screens.left_behind()?;
        let generation = self.next_generation();
        self.put(Slot::Owed(Owed { before: way_back.before.clone(), generation, trying: None }));
        Some(way_back)
    }

    /// [`Self::resume`], unless the screens are changing right now.
    pub fn look_up(&'static self) {
        if let Some(_operation) = self.operation.try_lock() {
            self.go_on();
        }
    }

    /// Undoes a change whose countdown ended with its process. One that
    /// couldn't be undone waits for someone to ask.
    pub fn resume(&'static self) {
        let _operation = self.operation.lock();
        self.go_on();
    }

    fn go_on(&'static self) {
        if let Some(WayBack { before, failed: false }) = self.take_over() {
            tracing::info!("displays: undoing a change whose countdown ended with its process");
            self.undo_from_now(before);
        }
    }

    /// Starts undoing a change right away, as a countdown that is up.
    fn undo_from_now(&'static self, before: Vec<OutputConfig>) {
        let generation = self.next_generation();
        let (wake, cancelled) = async_channel::bounded(1);
        self.put(Slot::Owed(Owed { before, generation, trying: Some(wake) }));
        self.screens.spawn(self.countdown(generation, self.screens.now(), cancelled));
    }

    /// Undoes what is still on trial, and returns once it is or can't be.
    pub async fn finish(&'static self) {
        let ends = self.ends();
        let begin = move || {
            let _operation = self.operation.lock();
            if matches!(self.state(), TestState::Counting | TestState::Reverting)
                && let Some(before) = self.before()
            {
                self.asked();
                self.undo_from_now(before);
            }
        };
        self.screens.unblock(begin).await;
        while self.state() == TestState::Reverting && ends.recv().await.is_ok() {}
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// What was there before the last tested change, until that is kept,
    /// undone or replaced. Under `operation`.
    fn before(&self) -> Option<Vec<OutputConfig>> {
        self.take_over();
        match &*self.slot.lock() {
            Slot::Trial(Trial { before, .. }) | Slot::Owed(Owed { before, .. }) => Some(before.clone()),
            Slot::Settled | Slot::Undone => None,
        }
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

    fn arrange_and_snapshot(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, String> {
        let before = self.screens.apply(configs)?;
        accepted_snapshot(&before, || self.screens.heads(), |outputs| self.screens.apply(outputs).map(|_| ()))
    }

    /// `configs`, taking the place of a change that wasn't kept: whatever
    /// they don't mention goes back to how it was before that, so nothing
    /// untested stays.
    fn in_its_place<'a>(&self, configs: &'a [OutputConfig]) -> Result<Cow<'a, [OutputConfig]>, String> {
        let Some(before) = self.before() else { return Ok(Cow::Borrowed(configs)) };
        let heads = self.screens.heads()?;
        let all = on_top_of(&heads, &before, configs);
        // Only an arrangement that is all off by itself is refused as such.
        let lit = heads.iter().any(|h| stays_on(h, &heads, configs));
        Ok(Cow::Owned(if lit { with_a_display_on(&heads, &all, || self.screens.lid_closed()) } else { all }))
    }

    /// An arrangement reached the screens in place of the last tested
    /// change: there is nothing left to undo.
    fn settled(&self) {
        self.put(Slot::Settled);
    }

    /// Applies an arrangement someone asked for. It replaces a change on
    /// trial, whose countdown must not undo it later.
    pub fn apply_and_snapshot(&self, configs: &[OutputConfig]) -> Result<Applied, String> {
        let revision = self.asked();
        let _operation = self.operation.lock();
        let heads = self.in_its_place(configs).and_then(|configs| self.arrange_and_snapshot(&configs)).inspect_err(|_| self.refused())?;
        self.settled();
        self.over(Some(monitors(&heads)));
        Ok(Applied { revision, heads })
    }

    /// Applies an automatic arrangement unless its owner stopped or someone
    /// began a change of their own since `expected`, or ended one after the
    /// first `since`.
    pub fn apply_if_active(&self, configs: &[OutputConfig], (expected, since): (Revision, u64), stop: &AtomicBool) -> Result<Automatic, String> {
        let _operation = self.operation.lock();
        if stop.load(Ordering::Acquire) {
            return Ok(Automatic::Stopped);
        }
        if self.testing() || self.revision() != expected || self.ended() != since {
            return Ok(Automatic::Yielded);
        }
        let revision = self.asked();
        let heads = self.arrange_and_snapshot(&self.in_its_place(configs)?)?;
        self.settled();
        Ok(Automatic::Applied(Applied { revision, heads }))
    }

    pub fn restore(&self, saved: &[OutputConfig], profiles: Option<&mandara_config::outputs::DisplaysConfig>, expected: Revision) -> Result<(), String> {
        let _operation = self.operation.lock();
        if self.revision() != expected || self.testing() {
            return Ok(());
        }
        let heads = self.screens.heads()?;
        let profile = profiles.and_then(|profiles| profiles.matching_profile(&identities(&heads)));
        let saved = profile.map_or(saved, |profile| profile.outputs.as_slice());
        if self.revision() == expected && !saved.is_empty() {
            self.screens.apply(&self.in_its_place(saved)?)?;
            self.settled();
        }
        Ok(())
    }

    pub fn reload_preserving<T>(&self, saved: &[OutputConfig], preserve_current: bool, expected: Revision, reload: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let _operation = self.operation.lock();
        let live = self.screens.heads().ok();
        let preserved = live.as_ref().filter(|_| preserve_current || self.revision() != expected || self.testing()).map(|heads| heads.iter().map(Head::to_config).collect::<Vec<_>>());
        let result = reload()?;
        match preserved {
            // The same arrangement as before: whatever is still to undo is.
            Some(current) if !current.is_empty() => {
                self.screens.apply(&current)?;
            }
            None if live.is_some() && !saved.is_empty() => {
                self.screens.apply(&self.in_its_place(saved)?)?;
                self.settled();
            }
            _ => {}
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

    /// Applies `configs` and starts the countdown. The state from before
    /// the first of several chained trials is the one restored, with the
    /// monitors that came since as they were found.
    fn begin(&'static self, configs: &[OutputConfig], wait: Duration) -> Result<(), String> {
        let heads = self.screens.apply(configs).inspect_err(|_| self.refused())?;
        let generation = self.next_generation();
        let (wake, cancelled) = async_channel::bounded(1);
        let deadline = self.screens.now() + wait;
        let mut before = self.before().unwrap_or_default();
        let new: Vec<OutputConfig> = heads.iter().filter(|h| wanted(h, &heads, &before).is_none()).map(Head::to_config).collect();
        before.extend(new);
        let needs = heads.iter().filter(|h| stays_on(h, &heads, configs)).map(link).collect();
        self.put(Slot::Trial(Trial { before, deadline, generation, monitors: monitors(&heads), needs, wake }));
        self.screens.spawn(self.countdown(generation, deadline, cancelled));
        Ok(())
    }

    pub fn confirm_and_snapshot(&self) -> Result<Option<Vec<Head>>, String> {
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
        let made_for = match &*self.slot.lock() {
            Slot::Trial(trial) => trial.monitors.clone(),
            _ => return Ok(None),
        };
        self.settled();
        self.over(Some(made_for));
        Ok(Some(heads))
    }

    /// Undoes a change on trial, or one that couldn't be undone by itself.
    pub fn revert_now(&self) -> Result<bool, String> {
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
    fn settle(&self, before: &[OutputConfig]) -> Result<Settled, String> {
        let heads = self.screens.heads()?;
        if heads.is_empty() {
            return Ok(Settled::NoMonitor);
        }
        self.screens.apply(&with_a_display_on(&heads, before, || self.screens.lid_closed()))?;
        self.put(Slot::Undone);
        self.over(None);
        Ok(Settled::Restored)
    }

    /// The last resort once restoring kept failing: leaves the screens as
    /// they are, but never all of them off.
    fn leave_a_display_on(&self) {
        let lit = self.screens.heads().and_then(|heads| {
            if heads.is_empty() || heads.iter().any(|h| h.enabled) {
                return Ok(());
            }
            self.screens.apply(&with_a_display_on(&heads, &[], || self.screens.lid_closed())).map(|_| ())
        });
        if let Err(error) = lit {
            tracing::warn!("displays: turning a display on failed: {error}");
        }
    }

    /// The trial is over for everyone who waits for it, though its way back
    /// is still owed. `trying`: the countdown goes on restoring it.
    fn owe(&self, trying: bool) {
        let way_back = {
            let mut slot = self.slot.lock();
            *slot = match std::mem::take(&mut *slot) {
                Slot::Trial(Trial { before, generation, wake, .. }) => Slot::Owed(Owed { before, generation, trying: trying.then_some(wake) }),
                Slot::Owed(Owed { before, generation, trying: wake }) => Slot::Owed(Owed { before, generation, trying: wake.filter(|_| trying) }),
                other => other,
            };
            slot.way_back()
        };
        self.screens.note(way_back.as_ref());
        self.over(None);
    }

    /// Undoes the change of the countdown `generation`, for the `attempts`th
    /// time. `cut`: monitors went away, so nothing may wait for it any
    /// longer, whether or not it can be undone right now.
    fn undo(&self, generation: u64, attempts: usize, watched: bool, cut: bool) -> Next {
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
        self.leave_a_display_on();
        self.owe(false);
        Next::Done
    }

    /// Whether the trial `generation` can't finish with `connected`: a
    /// monitor it shows something on is gone. With none connected there is
    /// nothing to restore it on yet.
    fn misses(&self, generation: u64, connected: &BTreeSet<Link>) -> bool {
        !connected.is_empty() && matches!(&*self.slot.lock(), Slot::Trial(t) if t.generation == generation && !t.needs.is_subset(connected))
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
                    let gone = move || self.screens.heads().map_or(true, |heads| self.misses(generation, &links(&heads)));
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
            }
        }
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
                let Some(profile) = matching(&identities(&looked)) else { continue };
                tracing::info!("displays: applying profile {:?}", profile.name);
                let (outputs, stopped, expected) = (profile.outputs.clone(), stop.clone(), self.revision());
                match self.screens.queue(move || self.apply_if_active(&outputs, (expected, since), &stopped)).await {
                    Ok(Automatic::Applied(now)) if !stop.load(Ordering::Acquire) && self.revision() == now.revision => applied(profile, now),
                    Ok(Automatic::Yielded) => held = Some(Held { heads: looked, since }),
                    Ok(Automatic::Applied(_) | Automatic::Stopped) => {}
                    Err(error) => tracing::warn!("applying automatic display profile: {error}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
