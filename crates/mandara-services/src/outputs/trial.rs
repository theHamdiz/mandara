//! Changes to the displays, one at a time: a change on trial is undone by
//! itself unless it is kept, and saved profiles apply on their own when
//! monitors come and go.
//!
//! A profile waits only while the trial can still finish. The trial ends
//! at once when a monitor it shows something on goes away, and gives up
//! when undoing it keeps failing. Either way a connected display is left
//! on, and [`Trials::follow`] looks again at monitors that came or went
//! meanwhile: it is woken by the end of the trial, nothing polls.

use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use futures::future::{Either, pending, select};
use mandara_config::outputs::DisplayProfile;
use parking_lot::Mutex;

use super::*;

/// The displays a trial runs on.
pub(super) trait Screens: Send + Sync + 'static {
    /// Following the monitors lasts as long as this.
    type Watch: Send;
    fn heads(&self) -> Result<Vec<Head>, String>;
    /// Applies `configs` on top of the current state and returns the state
    /// before the change.
    fn apply(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, String>;
    /// Reports the monitors, now and each time one comes or goes.
    fn watch(&self, on_change: Box<dyn FnMut(Vec<Head>) + Send>) -> Result<Self::Watch, String>;
}

/// Undoing a change is tried again only while it still can be; nothing
/// runs once it was kept, undone, replaced or given up.
const REVERT_RETRY_SECONDS: u64 = 1;
/// Four attempts cover short compositor reloads without leaving an idle job.
const MAX_REVERT_ATTEMPTS: usize = 4;
fn revert_retry_delay(attempts: usize) -> Option<Duration> {
    (attempts < MAX_REVERT_ATTEMPTS).then(|| Duration::from_secs(REVERT_RETRY_SECONDS << attempts.saturating_sub(1)))
}

struct Pending {
    /// What to restore.
    before: Vec<OutputConfig>,
    deadline: Instant,
    /// Bumped by every new trial and every end of one, so a stale timer
    /// never restores over a newer change.
    generation: u64,
    /// The monitors connected when the change was made.
    connected: BTreeSet<String>,
    /// Those it shows something on: without one of them it can't be judged.
    needs: BTreeSet<String>,
    /// Dropping it wakes the countdown.
    _cancel: Sender<()>,
}

/// How a change someone asked for ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Ended {
    /// It stays (applied, or kept after a trial), rather than undone,
    /// given up or refused.
    kept: bool,
    /// The monitors it was made for.
    connected: BTreeSet<String>,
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
#[derive(Default)]
struct Held(Option<Vec<Head>>);

impl Held {
    /// The monitors to look at now that the change `ended`. One that stays
    /// wins when it was made for these very monitors.
    fn after(&mut self, ended: &Ended) -> Option<Vec<Head>> {
        self.0.take().filter(|heads| !ended.kept || identities(heads) != ended.connected)
    }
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
    /// The trial is over, but its arrangement isn't restored yet. The
    /// number of arrangements so far tells whether a newer one came.
    RestoreLate { before: Vec<OutputConfig>, arrangements: u64 },
}

enum Event {
    Cancelled,
    Monitors(BTreeSet<String>),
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
/// the mode the monitor prefers.
fn with_a_display_on(heads: &[Head], before: &[OutputConfig]) -> Vec<OutputConfig> {
    let mut configs = before.to_vec();
    if heads.iter().any(|h| stays_on(h, heads, before)) {
        return configs;
    }
    if let Some(head) = heads.iter().min_by_key(|h| (!h.enabled, !is_internal(h))) {
        let mode = head.modes.iter().filter(|m| m.width > 0 && m.height > 0).max_by_key(|m| (m.preferred, i64::from(m.width) * i64::from(m.height), m.refresh_mhz));
        configs.retain(|c| c.name != head.name && c.identity() != head.identity());
        configs.push(OutputConfig {
            name: head.name.clone(),
            make: head.make.clone(),
            model: head.model.clone(),
            serial: head.serial.clone(),
            enabled: true,
            width: mode.map(|m| m.width as u32),
            height: mode.map(|m| m.height as u32),
            refresh_mhz: mode.map(|m| m.refresh_mhz.max(0) as u32).filter(|r| *r > 0),
            x: Some(0),
            y: Some(0),
            ..Default::default()
        });
    }
    configs
}

/// Every arrangement made here goes through one of these, so a trial, its
/// end, an automatic profile and a compositor reload never interleave.
pub(super) struct Trials<S> {
    screens: S,
    /// Held while the screens change.
    operation: Mutex<()>,
    /// Only ever held for a moment: the interface asks for the countdown.
    pending: Mutex<Option<Pending>>,
    generation: AtomicU64,
    /// Counts explicit changes, as they are asked for.
    revision: AtomicU64,
    /// Counts arrangements that reached the screens, under `operation`.
    arrangements: AtomicU64,
    waiting: Mutex<Vec<Sender<Ended>>>,
}

impl<S: Screens> Trials<S> {
    pub fn new(screens: S) -> Self {
        Self {
            screens,
            operation: Mutex::default(),
            pending: Mutex::default(),
            generation: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            arrangements: AtomicU64::new(0),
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

    fn testing(&self) -> bool {
        self.pending.lock().is_some()
    }

    /// Seconds left before a pending trial is undone.
    pub fn remaining(&self) -> Option<Duration> {
        self.pending.lock().as_ref().map(|p| p.deadline.saturating_duration_since(Instant::now()))
    }

    /// The newest end of a change someone asked for, from now on.
    fn ends(&self) -> Receiver<Ended> {
        let (tx, rx) = async_channel::bounded(1);
        let mut waiting = self.waiting.lock();
        waiting.retain(|w| !w.is_closed());
        waiting.push(tx);
        rx
    }

    fn arrange(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, String> {
        let before = self.screens.apply(configs)?;
        self.arrangements.fetch_add(1, Ordering::SeqCst);
        Ok(before)
    }

    fn arrange_and_snapshot(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, String> {
        let before = self.arrange(configs)?;
        accepted_snapshot(&before, || self.screens.heads(), |outputs| self.arrange(outputs).map(|_| ()))
    }

    /// Applies an arrangement someone asked for. It replaces a change on
    /// trial, whose countdown must not undo it later.
    pub fn apply_and_snapshot(&self, configs: &[OutputConfig]) -> Result<Applied, String> {
        let revision = self.asked();
        let _operation = self.operation.lock();
        let heads = self.arrange_and_snapshot(configs).inspect_err(|_| self.refused())?;
        self.over(true, identities(&heads));
        Ok(Applied { revision, heads })
    }

    /// Applies an automatic arrangement unless its owner stopped or someone
    /// began a change of their own since `expected`.
    pub fn apply_if_active(&self, configs: &[OutputConfig], expected: Revision, stop: &AtomicBool) -> Result<Automatic, String> {
        let _operation = self.operation.lock();
        if stop.load(Ordering::Acquire) {
            return Ok(Automatic::Stopped);
        }
        if self.testing() || self.revision() != expected {
            return Ok(Automatic::Yielded);
        }
        let revision = self.asked();
        let heads = self.arrange_and_snapshot(configs)?;
        Ok(Automatic::Applied(Applied { revision, heads }))
    }

    pub fn restore(&self, saved: &[OutputConfig], profiles: Option<&mandara_config::outputs::DisplaysConfig>, expected: Revision) -> Result<(), String> {
        let _operation = self.operation.lock();
        if self.revision() != expected {
            return Ok(());
        }
        let heads = self.screens.heads()?;
        let profile = profiles.and_then(|profiles| profiles.matching_profile(&identities(&heads)));
        let saved = profile.map_or(saved, |profile| profile.outputs.as_slice());
        if self.revision() == expected && !saved.is_empty() {
            self.arrange(saved)?;
        }
        Ok(())
    }

    pub fn reload_preserving<T>(&self, saved: &[OutputConfig], preserve_current: bool, expected: Revision, reload: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let _operation = self.operation.lock();
        let live = self.screens.heads().ok();
        let current;
        let restore = if (preserve_current || self.revision() != expected || self.testing())
            && let Some(heads) = &live
        {
            current = heads.iter().map(Head::to_config).collect::<Vec<_>>();
            current.as_slice()
        } else {
            saved
        };
        let result = reload()?;
        if live.is_some() && !restore.is_empty() {
            self.arrange(restore)?;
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
    /// the first of several chained trials is the one restored.
    fn begin(&'static self, configs: &[OutputConfig], wait: Duration) -> Result<(), String> {
        let heads = self.arrange(configs).inspect_err(|_| self.refused())?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (cancel, cancelled) = async_channel::bounded(1);
        let deadline = Instant::now() + wait;
        {
            let mut pending = self.pending.lock();
            let before = match pending.take() {
                Some(old) => old.before,
                None => heads.iter().map(Head::to_config).collect(),
            };
            let needs = heads.iter().filter(|h| stays_on(h, &heads, configs)).map(Head::identity).collect();
            *pending = Some(Pending { before, deadline, generation, connected: identities(&heads), needs, _cancel: cancel });
        }
        crate::runtime::spawn("display-revert", self.countdown(generation, deadline, cancelled));
        Ok(())
    }

    /// Ends the pending trial, if any.
    fn end(&self, kept: bool) -> bool {
        let connected = self.pending.lock().as_ref().map(|p| p.connected.clone());
        let Some(connected) = connected else { return false };
        self.over(kept, connected);
        true
    }

    /// A change someone asked for ended, and with it any trial: its timer
    /// is stale from here on. Tells those who waited.
    fn over(&self, kept: bool, connected: BTreeSet<String>) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.pending.lock().take();
        let ended = Ended { kept, connected };
        self.waiting.lock().retain(|w| w.force_send(ended.clone()).is_ok());
    }

    /// A change someone asked for never reached the screens: what yielded
    /// to it may go on, unless a trial is still running.
    fn refused(&self) {
        if !self.testing() {
            self.over(false, BTreeSet::new());
        }
    }

    /// What the trial `generation` restores, while it is still the pending one.
    fn before(&self, generation: Option<u64>) -> Option<Vec<OutputConfig>> {
        self.pending.lock().as_ref().filter(|p| generation.is_none_or(|g| p.generation == g)).map(|p| p.before.clone())
    }

    pub fn confirm_and_snapshot(&self) -> Result<Option<Vec<Head>>, String> {
        let _operation = self.operation.lock();
        if !self.testing() {
            return Ok(None);
        }
        self.asked();
        let heads = self.screens.heads()?;
        if heads.is_empty() {
            return Err(mandara_i18n::t("The displays changed meanwhile; try again").into());
        }
        self.end(true);
        Ok(Some(heads))
    }

    pub fn revert_now(&self) -> Result<bool, String> {
        let _operation = self.operation.lock();
        let Some(before) = self.before(None) else { return Ok(false) };
        self.asked();
        match self.settle(&before)? {
            Settled::Restored => Ok(self.end(false)),
            Settled::NoMonitor => Err(mandara_i18n::t("The displays changed meanwhile; try again").into()),
        }
    }

    /// Restores `before` as far as the connected monitors allow.
    fn settle(&self, before: &[OutputConfig]) -> Result<Settled, String> {
        let heads = self.screens.heads()?;
        if heads.is_empty() {
            return Ok(Settled::NoMonitor);
        }
        self.arrange(&with_a_display_on(&heads, before))?;
        Ok(Settled::Restored)
    }

    /// The last resort once restoring kept failing: leaves the screens as
    /// they are, but never all of them off.
    fn leave_a_display_on(&self) {
        let lit = self.screens.heads().and_then(|heads| {
            if heads.is_empty() || heads.iter().any(|h| h.enabled) {
                return Ok(());
            }
            self.arrange(&with_a_display_on(&heads, &[])).map(|_| ())
        });
        if let Err(error) = lit {
            tracing::warn!("displays: turning a display on failed: {error}");
        }
    }

    /// The countdown ran out: undoes the change, for the `attempts`th time.
    fn expire(&self, generation: u64, attempts: usize, watched: bool) -> Next {
        let _operation = self.operation.lock();
        let Some(before) = self.before(Some(generation)) else { return Next::Done };
        let error = match self.settle(&before) {
            Ok(Settled::Restored) => {
                self.end(false);
                return Next::Done;
            }
            Ok(Settled::NoMonitor) if watched => return Next::AwaitMonitor,
            Ok(Settled::NoMonitor) => "no monitor is connected".to_string(),
            Err(error) => error,
        };
        if let Some(delay) = revert_retry_delay(attempts) {
            return Next::Retry(delay);
        }
        tracing::warn!("displays: undoing the tested change failed: {error}");
        self.leave_a_display_on();
        self.end(false);
        Next::Done
    }

    /// Whether the trial `generation` can't finish with `connected`: a
    /// monitor it shows something on is gone. With none connected there is
    /// nothing to restore it on yet.
    fn cut_short(&self, generation: u64, connected: &BTreeSet<String>) -> bool {
        !connected.is_empty() && self.pending.lock().as_ref().is_some_and(|p| p.generation == generation && !p.needs.is_subset(connected))
    }

    /// Ends the trial `generation` whether or not its arrangement could be
    /// restored: nothing automatic waits for it any longer.
    fn abandon(&self, generation: u64) -> Next {
        let _operation = self.operation.lock();
        let Some(before) = self.before(Some(generation)) else { return Next::Done };
        match self.settle(&before) {
            Ok(Settled::NoMonitor) => Next::AwaitMonitor,
            Ok(Settled::Restored) => {
                self.end(false);
                Next::Done
            }
            Err(error) => {
                tracing::debug!("displays: the monitors are still changing: {error}");
                self.end(false);
                Next::RestoreLate { before, arrangements: self.arrangements.load(Ordering::SeqCst) }
            }
        }
    }

    /// Restores what an abandoned trial left, unless another arrangement
    /// reached the screens since. Returns when to try again.
    fn restore_late(&self, before: &[OutputConfig], arrangements: u64, attempts: usize) -> Option<Duration> {
        let _operation = self.operation.lock();
        if self.arrangements.load(Ordering::SeqCst) != arrangements {
            return None;
        }
        let error = self.settle(before).err()?;
        let delay = revert_retry_delay(attempts);
        if delay.is_none() {
            tracing::warn!("displays: restoring the arrangement failed: {error}");
            self.leave_a_display_on();
        }
        delay
    }

    /// Follows the monitors for as long as the trial lasts.
    async fn countdown(&'static self, generation: u64, deadline: Instant, cancelled: Receiver<()>) {
        let (tx, monitors) = async_channel::bounded(1);
        let watch = self.screens.watch(Box::new(move |heads| {
            let _ = tx.force_send(identities(&heads));
        }));
        if let Err(error) = &watch {
            tracing::warn!("displays: following the monitors during a test: {error}");
        }
        self.count(generation, deadline, cancelled, monitors).await;
    }

    async fn count(&'static self, generation: u64, deadline: Instant, cancelled: Receiver<()>, monitors: Receiver<BTreeSet<String>>) {
        let mut monitors = Some(monitors);
        let mut due = Some(deadline);
        let mut attempts = 0;
        let (before, arrangements) = loop {
            let next = match next_event(&cancelled, monitors.as_ref(), due).await {
                Event::Cancelled => return,
                Event::Unwatched => {
                    monitors = None;
                    // Nobody will tell when a monitor returns.
                    due.get_or_insert_with(Instant::now);
                    continue;
                }
                Event::Monitors(connected) => {
                    let overdue = due.is_none() && !connected.is_empty();
                    if !overdue && !self.cut_short(generation, &connected) {
                        continue;
                    }
                    crate::runtime::unblock(move || self.abandon(generation)).await
                }
                Event::Due => {
                    attempts += 1;
                    let watched = monitors.is_some();
                    crate::runtime::unblock(move || self.expire(generation, attempts, watched)).await
                }
            };
            match next {
                Next::Done => return,
                Next::Retry(delay) => due = Some(Instant::now() + delay),
                Next::AwaitMonitor => due = None,
                Next::RestoreLate { before, arrangements } => break (before, arrangements),
            }
        };
        // Over for everyone else; only the screens are still to settle.
        let mut attempts = 1;
        while let Some(delay) = revert_retry_delay(attempts) {
            crate::runtime::sleep(delay).await;
            attempts += 1;
            let before = before.clone();
            if crate::runtime::unblock(move || self.restore_late(&before, arrangements, attempts)).await.is_none() {
                return;
            }
        }
    }

    // ── Saved profiles that apply themselves ────────────────────────────────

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
            let mut held = Held::default();
            loop {
                let looked = match select(std::pin::pin!(heads.recv()), std::pin::pin!(ends.recv())).await {
                    Either::Left((Ok(mut newest), _)) => {
                        while let Ok(newer) = heads.try_recv() {
                            newest = newer;
                        }
                        newest
                    }
                    Either::Right((Ok(ended), _)) => match held.after(&ended) {
                        Some(heads) => heads,
                        None => continue,
                    },
                    _ => return,
                };
                held = Held::default();
                if self.testing() {
                    held = Held(Some(looked));
                    continue;
                }
                let Some(profile) = matching(&identities(&looked)) else { continue };
                tracing::info!("displays: applying profile {:?}", profile.name);
                let (outputs, stopped, expected) = (profile.outputs.clone(), stop.clone(), self.revision());
                match jobs::run(move || self.apply_if_active(&outputs, expected, &stopped)).await {
                    Ok(Automatic::Applied(now)) if !stop.load(Ordering::Acquire) && self.revision() == now.revision => applied(profile, now),
                    Ok(Automatic::Yielded) => held = Held(Some(looked)),
                    Ok(Automatic::Applied(_) | Automatic::Stopped) => {}
                    Err(error) => tracing::warn!("applying automatic display profile: {error}"),
                }
            }
        }
    }
}

async fn next_event(cancelled: &Receiver<()>, monitors: Option<&Receiver<BTreeSet<String>>>, due: Option<Instant>) -> Event {
    let monitors = async {
        match monitors {
            Some(monitors) => monitors.recv().await.map_or(Event::Unwatched, Event::Monitors),
            None => pending().await,
        }
    };
    let due = async {
        match due {
            Some(due) => crate::runtime::sleep(due.saturating_duration_since(Instant::now())).await,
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

#[cfg(test)]
mod tests;
