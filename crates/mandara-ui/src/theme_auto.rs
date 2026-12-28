//! Automatic light/dark switching (`theme.auto`): follow the desktop's
//! color-scheme preference, or a daily schedule. `theme.mode` stays the
//! single source of truth everything else reads; this only writes it when
//! the *desired* mode changes (a boundary passes, the desktop flips, or the
//! setting itself changes), so a manual toggle in between is respected.

mod decision;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, Task};
use mandara_config::ThemeAuto;
use mandara_services::appearance::{self, Preference, Reading, parse_hm, scheduled_dark};
use mandara_services::system_theme;

use crate::state::{config, update_config};

/// The light / dark schedule is checked this often (minute resolution; config changes apply at once).
const EVALUATE_EVERY: Duration = Duration::from_secs(30);
/// Without an answer from the portal by then, the shell's mode is written anyway.
const PORTAL_WAIT: Duration = Duration::from_secs(2);
/// The portal reports the shell's own writes back within this time.
const ECHO_WINDOW: Duration = Duration::from_secs(3);
/// The desktop is told about a new mode without the app themes when they
/// take longer than this. Shorter than [`ECHO_WINDOW`]: a request that
/// waits still expects its echo.
const EXPORT_WAIT: Duration = Duration::from_secs(2);
const _: () = assert!(EXPORT_WAIT.as_millis() < ECHO_WINDOW.as_millis());
/// A write still running after this is taken as stuck.
const RUNNING_LIMIT: Duration = Duration::from_secs(30);

struct AutoState {
    /// The desktop preference last reported by the portal.
    system: Option<Preference>,
    decision: Option<decision::Decision>,
    persist: async_channel::Sender<decision::Saved>,
    clock: Option<Task<()>>,
    sync: SystemSync,
    /// The latest request for the desktop writer: its number shifted left
    /// by two, plus `2` for a GTK-only refresh and `1` for dark (`0`: none).
    wanted: Arc<AtomicU64>,
    /// The request the writer last took from `wanted`, stored before it
    /// writes: a portal echo can't overtake the news that it started.
    claimed: Arc<Mutex<Claim>>,
    wake: async_channel::Sender<()>,
}

/// The request the writer took last (`Request::encode`, `0`: none) and when.
type Claim = (u64, Instant);

/// A desktop write request, as `wanted` and `claimed` hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request {
    generation: u64,
    /// The desktop prefers `dark` already: only the GTK 3 variant changes.
    gtk_only: bool,
    dark: bool,
}

impl Request {
    fn encode(self) -> u64 {
        (self.generation << 2) | (u64::from(self.gtk_only) << 1) | u64::from(self.dark)
    }

    fn decode(value: u64) -> Option<Self> {
        (value != 0).then_some(Self { generation: value >> 2, gtk_only: value & 2 != 0, dark: value & 1 == 1 })
    }
}

/// Whether `request` waits for the app themes: it tells the desktop about a
/// mode they aren't written in yet.
fn waits(request: Option<Request>, ready: impl FnOnce(bool) -> bool) -> bool {
    request.is_some_and(|request| !request.gtk_only && !ready(request.dark))
}

/// A desktop write whose echo may still come back from the portal.
#[derive(Clone, Copy)]
struct Outstanding {
    generation: u64,
    /// Asked for, started, or finished: echoes come within
    /// [`ECHO_WINDOW`] of the latest, or while it runs (up to
    /// [`RUNNING_LIMIT`], should the writer never finish).
    at: Instant,
    /// The writer is running it.
    running: bool,
    /// The writer ran it and it changed the desktop's color-scheme.
    ran: bool,
}

impl Outstanding {
    fn expects_echo(&self, now: Instant) -> bool {
        let age = now.saturating_duration_since(self.at);
        age < ECHO_WINDOW || (self.running && age < RUNNING_LIMIT)
    }
}

/// The shell → desktop half of `theme.sync_system`, without the app so
/// its sequences can be tested.
#[derive(Default)]
struct SystemSync {
    /// The desktop's preference was read (or the portal didn't answer in
    /// time), so writing the shell's mode can't overwrite it unread.
    ready: bool,
    /// The portal's last reading (`None`: none yet).
    seen: Option<Preference>,
    /// The mode the desktop should hold: last written, or read from it.
    pushed: Option<bool>,
    /// Write `pushed` again although unchanged (a mode taken from the
    /// desktop still swaps the GTK 3 theme's variant).
    refresh: bool,
    /// Numbers every write request.
    generation: u64,
    /// Writes of light (`[0]`) and dark (`[1]`) not yet echoed: a claimed
    /// one keeps its own marker while a newer one waits in the slot.
    outstanding: [Vec<Outstanding>; 2],
    /// The first reading while following the desktop was taken as `pushed`;
    /// the next write decides whether the shell keeps an override.
    start_reading: bool,
    /// A manual override kept across a restart: the shell shows it, the
    /// desktop keeps its own preference until the shell's mode changes.
    held: Option<bool>,
    /// A late start-up reading kept while the shell's own write runs: the
    /// write's echo replaces it, or it is read once no echo can come.
    deferred: Option<Deferred>,
    /// The request that wrote the shell's mode before the portal answered
    /// (the start-up fallback): later ones are the user's choices.
    fallback: Option<u64>,
    /// The newest request that changed (or may have changed) the desktop's
    /// color-scheme.
    newest_changed: u64,
    /// When the writer finished it.
    newest_changed_at: Option<Instant>,
    /// A live reading matching a write whose outcome isn't known yet: it
    /// is that write's echo only if the write changed the color-scheme.
    held_echo: Option<HeldEcho>,
    /// The shell's mode when the first write was asked for before the
    /// desktop was read.
    unread_mode: Option<bool>,
    /// The mode changed before the desktop was read: the user chose it,
    /// and the start-up reading doesn't replace it.
    chose_unread: bool,
}

/// A reading waiting on request `generation`'s outcome.
#[derive(Clone, Copy, Debug)]
struct HeldEcho {
    generation: u64,
    reading: Preference,
    /// The newest request when it came: a write asked for later is a
    /// newer choice than the reading.
    newest: u64,
}

impl HeldEcho {
    /// The shell asked for a write after it came: that newer choice wins.
    fn superseded(&self, generation: u64) -> bool {
        generation > self.newest
    }
}

/// Where a portal reading comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The watcher's start-up reading.
    Initial,
    /// A start-up reading kept back and read now.
    Replayed,
    /// A color-scheme change the portal reported.
    Live,
    /// A live reading held for a write's outcome and read now: a newer
    /// write may have changed the desktop since.
    Held,
}

/// A start-up reading kept back.
#[derive(Clone, Copy, Debug)]
struct Deferred {
    reading: Preference,
    /// When the watcher took it.
    captured: Instant,
    /// The start-up fallback's request: a later one is the user's newer choice.
    after: u64,
    /// Read then unless a newer reading came (`None`: once the shell's
    /// writes finish without changing the color-scheme).
    until: Option<Instant>,
}

/// What to do with a kept start-up reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Release {
    /// Read it now; it was taken then.
    Now(Preference, Instant),
    /// Read it then, unless a newer reading replaced it.
    At(Instant),
    /// A held live reading turned out to be no echo: read it now.
    Live(Preference),
}

impl SystemSync {
    #[cfg(test)]
    fn reported(&mut self, theme: &mandara_config::ThemeConfig, reported: Preference, now: Instant) -> (bool, Option<bool>) {
        let source = if self.seen.is_none() { Source::Initial } else { Source::Live };
        self.reported_from(theme, reported, source, None, now)
    }

    /// A portal reading: whether it is an observation of the desktop (an
    /// older write's late echo isn't) and the mode the shell takes from it.
    /// Start-up rules apply only to the start-up reading.
    /// `captured`: when a start-up reading was taken (live ones aren't stamped).
    fn reported_from(
        &mut self,
        theme: &mandara_config::ThemeConfig,
        reported: Preference,
        source: Source,
        captured: Option<Instant>,
        now: Instant,
    ) -> (bool, Option<bool>) {
        // A live reading is newer than a deferred start-up one, and than
        // one held for a write's outcome, unless it is a newer write's own
        // reading: the writer may report that one before the held one's
        // outcome reaches here.
        self.deferred = None;
        let held = self.held_echo.take();
        let keep_held = |generation: u64| held.filter(|h| h.generation < generation && generation <= h.newest);
        // Not matching the desktop, every reading is an observation, an
        // older write's echo included: the desktop holds it.
        if theme.sync_system
            && let Some(dark) = reported
        {
            // A reading taken after a newer write finished is no echo of an
            // older one: that write's change is behind it.
            let (newest, newest_at) = (self.newest_changed, self.newest_changed_at);
            let superseded = |o: &Outstanding| o.generation < newest && captured.zip(newest_at).is_some_and(|(taken, at)| taken > at);
            let side = &mut self.outstanding[usize::from(dark)];
            side.retain(|o| !superseded(o));
            // The oldest write still expecting an echo is the one answered.
            let echo = side.iter().enumerate().filter(|(_, o)| o.expects_echo(now)).min_by_key(|(_, o)| o.generation).map(|(i, _)| i);
            if let Some(i) = echo {
                let marker = side[i];
                if self.pushed == Some(dark) {
                    side.remove(i);
                    self.held_echo = keep_held(marker.generation);
                } else if marker.ran {
                    side.remove(i);
                    self.held_echo = keep_held(marker.generation);
                    return (false, None);
                } else {
                    // Not written yet, or not yet known to have changed the
                    // color-scheme: the desktop may have changed on its own.
                    self.held_echo = Some(HeldEcho { generation: marker.generation, reading: reported, newest: self.generation });
                    return (false, None);
                }
            }
        }
        let live = matches!(source, Source::Live | Source::Held);
        let first = !live && self.seen.is_none();
        let repeat = self.seen == Some(reported);
        self.seen = Some(reported);
        self.ready = true;
        if reported.is_some() && reported == self.pushed {
            // The shell's own write coming back, or already in step.
            return (true, None);
        }
        // A start-up reading is taken only by a manual mode, and only while
        // the shell hasn't written its own yet (a late portal). Following
        // the desktop takes every new reading.
        let manual_start = first && theme.auto == ThemeAuto::Manual && self.pushed.is_none() && !self.chose_unread;
        // Following the desktop, the first reading is decision.rs's: it keeps
        // a saved manual override across restarts.
        let ignore = repeat || (first && !manual_start);
        let adopt = adopts(theme, reported, ignore);
        let accepted = theme.sync_system && !repeat && (theme.auto == ThemeAuto::System || manual_start);
        let followed = adopt.or_else(|| reported.filter(|_| accepted));
        if let Some(dark) = followed {
            // The desktop holds it already: following it writes no
            // color-scheme, only the GTK 3 variant.
            // A first reading before the shell wrote anything (a restart).
            self.start_reading = first && !manual_start && self.pushed.is_none();
            self.refresh = self.pushed != Some(dark) || adopt.is_some();
            // A held reading was held because the shell had moved on: the
            // desktop holds it or the newer write's value, so `pushed` stays
            // and the next write sets the color-scheme again.
            let desktop = if source == Source::Held { self.pushed.unwrap_or(dark) } else { dark };
            self.pushed = Some(desktop);
            self.held = None;
        }
        (true, adopt)
    }

    /// The write to send now for the shell's mode `dark`, if any.
    fn push(&mut self, sync: bool, dark: bool, now: Instant) -> Option<Request> {
        if !sync {
            // Turned back on, the shell's mode is written again.
            self.pushed = None;
            self.refresh = false;
            self.held = None;
            self.start_reading = false;
            return None;
        }
        if !self.ready {
            return None;
        }
        if std::mem::take(&mut self.start_reading) && self.pushed.is_some_and(|desktop| desktop != dark) {
            // After a restart the decision kept a manual override the
            // desktop doesn't share: the shell keeps it to itself.
            self.held = Some(dark);
        }
        let target = match self.held {
            Some(held) if held == dark => self.pushed?,
            _ => {
                self.held = None;
                dark
            }
        };
        let changed = self.pushed != Some(target);
        if !changed && !std::mem::take(&mut self.refresh) {
            return None;
        }
        self.refresh = false;
        self.pushed = Some(target);
        self.generation += 1;
        if self.seen.is_none() && self.fallback.is_none() {
            self.fallback = Some(self.generation);
        }
        if changed {
            for side in &mut self.outstanding {
                // Claimed writes past their echo: an unclaimed one stays
                // until it is claimed or taken out of the slot.
                side.retain(|o| !(o.running || o.ran) || o.expects_echo(now));
            }
            self.outstanding[usize::from(target)].push(Outstanding { generation: self.generation, at: now, running: false, ran: false });
        }
        Some(Request { generation: self.generation, gtk_only: !changed, dark: target })
    }

    /// Before anything runs: the shell's mode at start is the baseline a
    /// choice is told from, whenever the first evaluation comes.
    fn starting(dark: bool) -> Self {
        Self { unread_mode: Some(dark), ..Self::default() }
    }

    /// The shell's mode before the desktop was read (also while the saved
    /// decision still loads): a change from the first is the user's choice.
    /// Tracked until the start-up reading is read or the shell's mode is
    /// written, whichever comes first: being ready (the portal is late)
    /// isn't enough while the saved decision still loads.
    fn note_mode(&mut self, dark: bool) {
        if self.seen.is_some() || self.pushed.is_some() {
            return;
        }
        match self.unread_mode {
            None => self.unread_mode = Some(dark),
            Some(first) if first != dark => self.chose_unread = true,
            Some(_) => {}
        }
    }

    /// Drops the echo marker of request `generation`, which was taken out
    /// of the writer's slot before the writer claimed it: it never ran.
    /// A reading held for it is no echo: it comes back to be read.
    fn forget(&mut self, generation: u64, dark: bool) -> Option<Release> {
        self.outstanding[usize::from(dark)].retain(|o| o.generation != generation);
        let generation_now = self.generation;
        self.held_echo.take_if(|h| h.generation == generation).filter(|h| !h.superseded(generation_now)).map(|h| Release::Live(h.reading))
    }

    /// Only following the desktop keeps an override to the shell: any
    /// other automation writes the shell's mode again.
    fn unhold(&mut self) {
        self.start_reading = false;
        self.held = None;
    }

    /// The writer's last claimed request (`Request::encode`, `0`: none),
    /// read before each portal reading, and when it claimed it: its echo
    /// is expected from then until it finishes. An older marker still kept was claimed too (a
    /// displaced one is forgotten at once), its finish notice not yet here.
    fn claimed(&mut self, claimed: u64, at: Instant) {
        let Some(request) = Request::decode(claimed) else { return };
        for o in self.outstanding.iter_mut().flatten() {
            if o.generation <= request.generation && !o.running && !o.ran {
                o.running = true;
                o.at = at;
            }
        }
    }

    /// Whether the watcher's start-up reading waits (`None`: read it now).
    /// It came after the shell asked to write its mode (the portal was
    /// late), so it may predate that write. While the write runs it waits
    /// for [`Self::finished`]; after one changed the color-scheme it waits
    /// out that write's echo (`Some(Some(until))`), which replaces it when
    /// the portal reflects the change; with nothing written it is read now.
    fn defer(&mut self, source: Source, reading: Preference, captured: Instant) -> Option<Option<Instant>> {
        if source != Source::Initial || self.seen.is_some() || self.pushed.is_none() {
            return None;
        }
        // The reading was taken before it arrived here: only the fallback
        // is surely older, a choice requested meanwhile is newer.
        let after = self.fallback.unwrap_or(self.generation);
        // A newer choice reached the desktop, echoed or not, after the
        // reading was taken: it is stale. One taken after that write is
        // fresh, however late it arrives.
        if self.newest_changed > after && self.newest_changed_at.is_some_and(|written| captured <= written) {
            return Some(None);
        }
        // Writes finished before the reading was taken are in it already.
        let markers = || self.outstanding.iter().flatten().filter(|o| !o.ran || o.at >= captured);
        let echoes_until = markers().filter(|o| o.ran).map(|o| o.at + ECHO_WINDOW).max();
        if echoes_until.is_none() && markers().next().is_none() {
            return None;
        }
        self.deferred = Some(Deferred { reading, captured, after, until: echoes_until });
        Some(echoes_until)
    }

    /// The kept start-up reading's timer ran out.
    fn release_due(&mut self, now: Instant) -> Option<Release> {
        let deferred = self.deferred.as_mut()?;
        match deferred.until {
            None => return None,
            // Woken early: wait again rather than leave it stuck.
            Some(until) if until > now => return Some(Release::At(until)),
            Some(_) => deferred.until = None,
        }
        self.settle(now)
    }

    /// What becomes of the kept start-up reading now. A write still queued
    /// or running carries a newer choice: the reading waits for it to
    /// finish. One that changed the color-scheme may still echo: it waits
    /// out that echo. With neither, it is read now.
    fn settle(&mut self, now: Instant) -> Option<Release> {
        let deferred = self.deferred.as_mut()?;
        if deferred.until.is_some() {
            // Its timer is running.
            return None;
        }
        // Writes finished before the reading was taken are in it already.
        let captured = deferred.captured;
        let markers = || self.outstanding.iter().flatten().filter(|o| !o.ran || o.at >= captured);
        if markers().any(|o| !o.ran) {
            return None;
        }
        if let Some(until) = markers().filter(|o| o.expects_echo(now)).map(|o| o.at + ECHO_WINDOW).max() {
            deferred.until = Some(until);
            return Some(Release::At(until));
        }
        self.deferred.take().map(|d| Release::Now(d.reading, d.captured))
    }

    /// The writer finished request `generation` for `dark`. Without a
    /// change of the desktop's color-scheme no echo of it will come, and an
    /// earlier request it replaced before running never echoes either.
    /// Returns what becomes of a kept start-up reading: a newer choice the
    /// writer put on the desktop replaces it, echoed or not.
    fn finished(&mut self, generation: u64, dark: bool, scheme_changed: bool, now: Instant) -> Option<Release> {
        if scheme_changed {
            if generation > self.newest_changed {
                self.newest_changed = generation;
                self.newest_changed_at = Some(now);
            }
            // A newer choice written after the reading was taken replaces it.
            self.deferred.take_if(|d| generation > d.after && d.captured <= now);
        }
        // A reading held for this request was its echo only if it
        // changed the color-scheme (and an older one replaced in the slot
        // never ran): either way its outcome is known now.
        let held = self.held_echo.take_if(|h| h.generation <= generation);
        let echoed = held.is_some_and(|h| h.generation == generation && scheme_changed);
        let mine = &mut self.outstanding[usize::from(dark)];
        if let Some(i) = mine.iter().position(|o| o.generation == generation) {
            if scheme_changed && !echoed {
                mine[i] = Outstanding { at: now, running: false, ran: true, ..mine[i] };
            } else {
                mine.remove(i);
            }
        }
        // The writer runs requests in order: an older one that hasn't run
        // by now was replaced in the slot.
        for side in &mut self.outstanding {
            side.retain(|o| o.generation >= generation || o.ran);
        }
        if let Some(held) = held.filter(|h| !echoed && !h.superseded(self.generation)) {
            return Some(Release::Live(held.reading));
        }
        self.settle(now)
    }
}

/// Whether a preference the desktop reports becomes the shell's mode
/// (`ignore`: a repeat, an echo of the shell's own write, or a start-up
/// reading the shell's own choice wins over). Following the desktop, a
/// new reading also replaces a manual override instead of being written over.
fn adopts(theme: &mandara_config::ThemeConfig, reported: Preference, ignore: bool) -> Option<bool> {
    let dark = reported?;
    let follows = theme.sync_system && !ignore;
    (follows && dark != theme.mode.is_dark()).then_some(dark)
}

fn follows_clock(auto: ThemeAuto) -> bool {
    auto == ThemeAuto::Schedule
}

fn desired(auto: ThemeAuto, light_at: &str, dark_at: &str, system: Option<Preference>) -> Option<bool> {
    match auto {
        ThemeAuto::Manual => None,
        ThemeAuto::System => system.flatten(),
        ThemeAuto::Schedule => {
            let now = chrono::Local::now();
            let minutes = chrono::Timelike::hour(&now) * 60 + chrono::Timelike::minute(&now);
            Some(scheduled_dark(minutes, parse_hm(light_at)?, parse_hm(dark_at)?))
        }
    }
}

fn evaluate(state: &Rc<RefCell<AutoState>>, cx: &mut App) {
    let cfg = config(cx).read(cx).snapshot();
    let t = &cfg.theme;
    let mut st = state.borrow_mut();
    match (follows_clock(t.auto), st.clock.is_some()) {
        (true, false) => {
            let weak = Rc::downgrade(state);
            st.clock = Some(cx.spawn(async move |cx| loop {
                cx.background_executor().timer(EVALUATE_EVERY).await;
                let Some(state) = weak.upgrade() else { break };
                cx.update(|cx| evaluate(&state, cx));
            }));
        }
        (false, true) => st.clock = None,
        _ => {}
    }
    let target = desired(t.auto, &t.light_at, &t.dark_at, st.system);
    // Before anything returns early: a choice made while the saved
    // decision loads counts too.
    // Only a manual mode is the user's: an automation's change isn't.
    if t.sync_system && t.auto == ThemeAuto::Manual {
        st.sync.note_mode(t.mode.is_dark());
    }
    let Some(decision) = st.decision.as_mut() else { return };
    let change = decision.evaluate(t, target);
    if let Some(saved) = change.save
        && let Err(error) = st.persist.try_send(saved)
    {
        tracing::error!("automatic theme state writer stopped: {error}");
    }
    drop(st);
    if let Some(mode) = change.mode {
        tracing::info!("theme: switching to {} ({:?})", if mode.is_dark() { "dark" } else { "light" }, t.auto);
        update_config(cx, |c| c.theme.mode = mode);
        // The store's observer evaluates again with the new mode and writes it.
        return;
    }
    if t.auto != ThemeAuto::System {
        state.borrow_mut().sync.unhold();
    }
    let release = push(state, t.sync_system, t.mode.is_dark());
    released(state, release, cx);
}

/// Writes the shell's mode to the desktop when it changed since the last
/// write. Returns what becomes of a kept start-up reading the write it
/// waited for no longer holds back (it was cancelled).
fn push(state: &Rc<RefCell<AutoState>>, sync: bool, dark: bool) -> Option<Release> {
    let mut st = state.borrow_mut();
    // A request taken out of the slot before the writer claimed it never
    // runs and leaves no echo to wait for (a claimed one is `finished`).
    let request = match st.sync.push(sync, dark, Instant::now()) {
        Some(request) => Some(request.encode()),
        // Off: a write still waiting must not run.
        None if !sync => Some(0),
        None => None,
    };
    let mut held = None;
    if let Some(request) = request
        && let Some(displaced) = Request::decode(st.wanted.swap(request, Ordering::AcqRel))
    {
        held = st.sync.forget(displaced.generation, displaced.dark);
    }
    if request.is_some_and(|r| r != 0) {
        // Full: the writer is already woken and reads the latest mode.
        if let Err(async_channel::TrySendError::Closed(())) = st.wake.try_send(()) {
            tracing::error!("desktop theme writer stopped");
        }
    }
    held.or_else(|| st.sync.settle(Instant::now()))
}

/// The portal reported the desktop's preference.
/// `captured`: when the watcher read it.
fn system_changed(state: &Rc<RefCell<AutoState>>, reported: Preference, source: Source, captured: Instant, cx: &mut App) {
    let theme = config(cx).read(cx).get().theme.clone();
    let adopt = {
        let mut st = state.borrow_mut();
        match st.sync.defer(source, reported, captured) {
            Some(Some(until)) => {
                drop(st);
                release_at(state, until, cx);
                return;
            }
            Some(None) => return,
            None => {}
        }
        let now = Instant::now();
        let (claimed, at) = *st.claimed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        st.sync.claimed(claimed, at);
        let taken = matches!(source, Source::Initial | Source::Replayed).then_some(captured);
        let (observed, adopt) = st.sync.reported_from(&theme, reported, source, taken, now);
        if observed {
            st.system = Some(reported);
        }
        adopt
    };
    if let Some(dark) = adopt {
        tracing::info!("theme: following the desktop to {}", if dark { "dark" } else { "light" });
        // The observer writes it back too, which swaps the GTK 3 variant.
        update_config(cx, |c| c.theme.mode = if dark { mandara_config::ThemeMode::Dark } else { mandara_config::ThemeMode::Light });
    }
    evaluate(state, cx);
}

/// The writer finished a desktop write. Only portal readings say what the
/// desktop prefers, so nothing else changes here.
/// `at`: when the writer finished.
fn desktop_written(state: &Rc<RefCell<AutoState>>, generation: u64, dark: bool, scheme_changed: bool, at: Instant, cx: &mut App) {
    let release = state.borrow_mut().sync.finished(generation, dark, scheme_changed, at);
    released(state, release, cx);
}

/// Reads a kept start-up reading now, or at its time.
fn released(state: &Rc<RefCell<AutoState>>, release: Option<Release>, cx: &mut App) {
    match release {
        Some(Release::Now(reading, captured)) => system_changed(state, reading, Source::Replayed, captured, cx),
        Some(Release::At(until)) => release_at(state, until, cx),
        Some(Release::Live(reading)) => system_changed(state, reading, Source::Held, Instant::now(), cx),
        None => {}
    }
}

/// Reads a kept start-up reading at `until`, unless a newer one came: a
/// portal that doesn't reflect `gsettings` never echoes the shell's write,
/// and then the start-up reading is all it reported.
fn release_at(state: &Rc<RefCell<AutoState>>, until: Instant, cx: &mut App) {
    let state = state.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(until.saturating_duration_since(Instant::now())).await;
        cx.update(|cx| {
            let due = state.borrow_mut().sync.release_due(Instant::now());
            released(&state, due, cx);
        });
    })
    .detach();
}

/// Restore automatic theme state off-thread and follow shared appearance preferences.
pub fn init(cx: &mut App) {
    let initial_theme = config(cx).read(cx).get().theme.clone();
    let path = mandara_config::paths::state_dir().join("theme-auto.json");
    let load_path = path.clone();
    let loaded = cx.background_executor().spawn(async move {
        decision::Saved::load(&load_path).unwrap_or_else(|error| {
            tracing::warn!("automatic theme state: {error:#}");
            None
        })
    });
    let (persist, writes) = async_channel::unbounded::<decision::Saved>();
    cx.background_executor().spawn(async move {
        while let Ok(mut saved) = writes.recv().await {
            while let Ok(newer) = writes.try_recv() {
                saved = newer;
            }
            if let Err(error) = saved.save(&path) {
                tracing::error!("saving automatic theme state: {error:#}");
            }
        }
    }).detach();
    // Latest-wins: one wake slot and the wanted mode, so a stalled
    // `gsettings` never queues work.
    let wanted = Arc::new(AtomicU64::new(0));
    let claimed = Arc::new(Mutex::new((0, Instant::now())));
    let (wake, woken) = async_channel::bounded::<()>(1);
    let (done, finished) = async_channel::bounded::<(u64, bool, bool, Instant)>(1);
    let slot = wanted.clone();
    let taken = claimed.clone();
    let exports = crate::state::palette_exports(cx);
    exports.wakes(wake.clone());
    let late = wake.clone();
    let executor = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        let env = system_theme::Env::current();
        let mut waiting: Option<(Instant, Task<()>)> = None;
        while woken.recv().await.is_ok() {
            // GTK 4 apps repaint when the color-scheme changes, but don't read
            // their stylesheet again when it is written after that. A request
            // that waits stays in the slot, where a newer one replaces it.
            let encoded = slot.load(Ordering::Acquire);
            if waits(Request::decode(encoded), |dark| exports.ready(dark)) {
                let (since, _) = waiting.get_or_insert_with(|| {
                    // Before the timer starts: it is over once that ends.
                    let since = Instant::now();
                    let (timer, late) = (executor.timer(EXPORT_WAIT), late.clone());
                    (since, executor.spawn(async move {
                        timer.await;
                        let _ = late.try_send(());
                    }))
                });
                if since.elapsed() < EXPORT_WAIT {
                    continue;
                }
                tracing::info!("desktop theme: the app themes are late, not waiting for them");
            }
            waiting = None;
            let Some(Request { generation, gtk_only, dark }) = Request::decode(encoded) else { continue };
            // Only the request just checked: a newer one is checked itself.
            if slot.compare_exchange(encoded, 0, Ordering::AcqRel, Ordering::Acquire).is_err() {
                let _ = late.try_send(());
                continue;
            }
            // Before writing, so the UI sees it with the first echo.
            *taken.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = (encoded, Instant::now());
            let report = system_theme::apply(dark, !gtk_only, &env, &system_theme::GsettingsCommand);
            if !report.changed.is_empty() {
                tracing::info!("desktop theme: {} ({})", if dark { "dark" } else { "light" }, report.changed.join(", "));
            }
            if let Some(error) = &report.error {
                tracing::warn!("desktop theme: {error}");
            }
            // An unconfirmed change may echo too: its marker stays for the window.
            let scheme_changed = report.scheme_unconfirmed || report.changed.iter().any(|c| c.ends_with("color-scheme"));
            // Stamped here, like a portal reading when it is taken: the UI
            // may hear of either first.
            // The color-scheme write's own time, when it was made: the GTK
            // targets after it don't hold a reading taken in between back.
            let at = report.scheme_at.unwrap_or_else(Instant::now);
            if done.send((generation, dark, scheme_changed, at)).await.is_err() {
                break;
            }
        }
    }).detach();
    let state = Rc::new(RefCell::new(AutoState { system: None, decision: None, persist, clock: None, sync: SystemSync::starting(initial_theme.mode.is_dark()), wanted, claimed, wake }));
    let s = state.clone();
    cx.spawn(async move |cx| {
        while let Ok((generation, dark, scheme_changed, at)) = finished.recv().await {
            cx.update(|cx| desktop_written(&s, generation, dark, scheme_changed, at, cx));
        }
    })
    .detach();
    let s = state.clone();
    cx.spawn(async move |cx| {
        let saved = loaded.await;
        s.borrow_mut().decision = Some(decision::Decision::new(&initial_theme, saved));
        cx.update(|cx| evaluate(&s, cx));
    }).detach();
    let prefs = appearance::watch();
    let s = state.clone();
    cx.spawn(async move |cx| {
        while let Ok(pref) = prefs.recv().await {
            cx.update(|cx| {
                crate::style::system_motion_changed(pref.reduced_motion, cx);
                // A motion-only update repeats the last scheme reading,
                // which a newer choice of the shell's may have replaced.
                match pref.scheme {
                    Reading::Initial => system_changed(&s, pref.dark, Source::Initial, pref.captured.unwrap_or_else(Instant::now), cx),
                    Reading::Changed => system_changed(&s, pref.dark, Source::Live, Instant::now(), cx),
                    Reading::Unchanged => {}
                }
            });
        }
    })
    .detach();
    let s = state.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(PORTAL_WAIT).await;
        cx.update(|cx| {
            let late = !std::mem::replace(&mut s.borrow_mut().sync.ready, true);
            if late {
                evaluate(&s, cx);
            }
        });
    })
    .detach();
    let s = state;
    let store = config(cx);
    cx.observe(&store, move |_, cx| evaluate(&s, cx)).detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_mode_waits_for_the_app_themes() {
        let request = |gtk_only, dark| Some(Request { generation: 1, gtk_only, dark });
        let light_on_disk = |dark: bool| !dark;
        assert!(waits(request(false, true), light_on_disk));
        assert!(!waits(request(false, false), light_on_disk), "back to the one they have");
        assert!(!waits(request(true, true), light_on_disk), "the desktop has it already");
        assert!(!waits(None, light_on_disk), "nothing to write");
    }

    #[test]
    fn manual_never_decides() {
        assert_eq!(desired(ThemeAuto::Manual, "07:00", "19:00", Some(Some(true))), None);
        assert_eq!(desired(ThemeAuto::System, "07:00", "19:00", Some(Some(false))), Some(false));
        assert_eq!(desired(ThemeAuto::System, "07:00", "19:00", Some(None)), None);
        assert_eq!(desired(ThemeAuto::Schedule, "bad", "19:00", None), None);
        assert!(!follows_clock(ThemeAuto::Manual));
        assert!(!follows_clock(ThemeAuto::System));
        assert!(follows_clock(ThemeAuto::Schedule));
    }

    fn theme(auto: ThemeAuto, dark: bool) -> mandara_config::ThemeConfig {
        let mode = if dark { mandara_config::ThemeMode::Dark } else { mandara_config::ThemeMode::Light };
        mandara_config::ThemeConfig { auto, mode, ..Default::default() }
    }

    #[test]
    fn a_desktop_change_becomes_the_shell_mode() {
        for auto in [ThemeAuto::Manual, ThemeAuto::Schedule] {
            assert_eq!(adopts(&theme(auto, false), Some(true), false), Some(true), "{auto:?}");
            assert_eq!(adopts(&theme(auto, true), Some(false), false), Some(false), "{auto:?}");
            assert_eq!(adopts(&theme(auto, true), Some(true), false), None, "{auto:?}: already");
            assert_eq!(adopts(&theme(auto, true), None, false), None, "{auto:?}: no preference");
        }
        // Following the desktop, a new reading replaces a manual override.
        assert_eq!(adopts(&theme(ThemeAuto::System, false), Some(true), false), Some(true));
        let off = mandara_config::ThemeConfig { sync_system: false, ..theme(ThemeAuto::Manual, false) };
        assert_eq!(adopts(&off, Some(true), false), None);
    }

    #[test]
    fn start_up_manual_takes_the_desktop_and_a_schedule_keeps_its_own() {
        let now = Instant::now();
        let mut sync = SystemSync::default();
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (true, Some(true)));
        assert!(sync.push(true, true, now).is_some(), "the GTK 3 variant still follows");
        assert!(sync.push(true, true, now).is_none());
        let mut sync = SystemSync::default();
        assert_eq!(sync.reported(&theme(ThemeAuto::Schedule, false), Some(true), now), (true, None));
        assert!(sync.push(true, false, now).is_some(), "the schedule's mode is then written");
    }

    #[test]
    fn a_late_portal_never_undoes_the_shell_write() {
        let now = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        let mut sync = SystemSync::default();
        assert!(sync.push(true, false, now).is_none(), "nothing is written before the desktop was read");
        sync.ready = true; // the portal wait ran out
        assert!(sync.push(true, false, now).is_some());
        // The stale first reading arrives long after.
        let later = now + ECHO_WINDOW * 2;
        assert_eq!(sync.reported(&light, Some(true), later), (true, None));
        assert_eq!(sync.reported(&light, Some(false), later), (true, None), "the write landing");
        assert_eq!(sync.reported(&light, Some(true), later), (true, Some(true)), "a real change");
    }

    #[test]
    fn a_desktop_change_matching_an_unwritten_request_is_followed() {
        let now = Instant::now();
        let system = theme(ThemeAuto::System, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        // The shell asks for dark, then light; the writer has claimed dark
        // but not read the key when the desktop turns dark on its own.
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert!(sync.push(true, false, now).is_some());
        assert_eq!(sync.reported(&system, Some(true), now), (false, None), "held");
        // The writer found dark already set: no color-scheme change, so the
        // reading was the desktop's own.
        assert_eq!(sync.finished(dark.generation, true, false, now), Some(Release::Live(Some(true))));
        assert_eq!(sync.reported(&system, Some(true), now), (true, Some(true)), "followed");
        // Displaced from the slot before it ran: the held reading is read.
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap();
        assert!(sync.push(true, false, now).is_some());
        assert_eq!(sync.reported(&system, Some(true), now), (false, None));
        assert_eq!(sync.forget(dark.generation, true), Some(Release::Live(Some(true))));
    }

    #[test]
    fn a_held_reading_survives_the_newer_writes_report() {
        let now = Instant::now();
        // In production order, with the desktop's color-scheme and the
        // shell's mode tracked apart from the sync state.
        // Both light at first.
        let mut desktop: bool;
        let mut shell = false;
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        // The user picks dark, then light: the writer claims dark, light waits.
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        let light = sync.push(true, false, now).unwrap();
        // The desktop turns dark on its own before the dark write reads the key.
        desktop = true;
        let system = |mode: bool| theme(ThemeAuto::System, mode);
        assert_eq!(sync.reported(&system(shell), Some(desktop), now), (false, None), "held");
        // The writer finds dark already set (no change) and queues that
        // notice; it claims light and writes it; light's report comes first.
        sync.claimed(light.encode(), now);
        desktop = false;
        assert_eq!(sync.reported(&system(shell), Some(desktop), now), (true, None), "light's own write, in step");
        // desktop_written(dark): replayed at once, as `released` does.
        let Some(Release::Live(reading)) = sync.finished(dark.generation, true, false, now) else { panic!("released") };
        let (_, adopt) = sync.reported_from(&system(shell), reading, Source::Held, None, now);
        assert_eq!(adopt, Some(true), "the desktop chose dark: followed");
        shell = adopt.unwrap();
        // evaluate pushes the shell's new mode: a color-scheme write, not
        // only GTK, as the desktop holds light now.
        let request = sync.push(true, shell, now).expect("written");
        assert!(request.dark && !request.gtk_only);
        // Light's notice, then the dark write runs and its echo comes back.
        assert!(sync.finished(light.generation, false, true, now).is_none());
        sync.claimed(request.encode(), now);
        desktop = request.dark;
        assert!(sync.finished(request.generation, true, true, now).is_none());
        assert_eq!(sync.reported(&system(shell), Some(desktop), now), (true, None), "its echo, in step");
        assert!(shell, "the shell is dark");
        assert!(desktop, "the desktop's color-scheme is dark");
        // A choice made after the reading came is newer: its write's report
        // replaces the held reading.
        let system = theme(ThemeAuto::System, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.reported(&system, Some(true), now), (false, None), "held");
        // Each displaces the one waiting in the slot.
        let dark_again = sync.push(true, true, now).unwrap();
        assert_eq!(sync.forget(light.generation, false), None);
        let light_again = sync.push(true, false, now).unwrap();
        assert_eq!(sync.forget(dark_again.generation, true), None);
        sync.claimed(light_again.encode(), now);
        assert_eq!(sync.reported(&system, Some(false), now), (true, None));
        assert!(sync.held_echo.is_none(), "older than the user's newer choice");
        // Still held when the newer choices come: they win at its outcome.
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.reported(&system, Some(true), now), (false, None), "held");
        let dark_again = sync.push(true, true, now).unwrap();
        assert_eq!(sync.forget(light.generation, false), None);
        assert!(sync.push(true, false, now).is_some());
        assert_eq!(sync.forget(dark_again.generation, true), None);
        assert_eq!(sync.finished(dark.generation, true, false, now), None, "light, chosen later, isn't overridden");
        assert!(sync.held_echo.is_none());
        // Displaced instead: the same.
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap();
        assert!(sync.push(true, false, now).is_some());
        assert_eq!(sync.reported(&system, Some(true), now), (false, None), "held");
        assert!(sync.push(true, true, now).is_some());
        assert_eq!(sync.forget(dark.generation, true), None, "a newer choice came after it");
        assert_eq!(sync.finished(dark.generation, true, false, now), None);
    }

    #[test]
    fn a_manual_choice_before_the_first_reading_wins() {
        let now = Instant::now();
        let manual = theme(ThemeAuto::Manual, true);
        // Not read yet: the start-up mode is light, then the user picks dark
        // (evaluate notes each mode, also while the saved decision loads).
        let mut sync = SystemSync::default();
        sync.note_mode(false);
        assert!(sync.push(true, false, now).is_none());
        sync.note_mode(true);
        assert!(sync.push(true, true, now).is_none());
        assert_eq!(sync.reported(&manual, Some(false), now), (true, None), "the choice is kept");
        let request = sync.push(true, true, now).unwrap();
        assert!(request.dark && !request.gtk_only, "and written to the desktop");
        // Chosen while the saved decision still loads (no push yet).
        let mut sync = SystemSync::default();
        sync.note_mode(false);
        sync.note_mode(true);
        assert_eq!(sync.reported(&manual, Some(false), now), (true, None), "kept");
        assert!(sync.push(true, true, now).is_some_and(|r| r.dark && !r.gtk_only));
        // Changed before the first evaluation: told from the start-up mode.
        let mut sync = SystemSync::starting(false);
        sync.note_mode(true);
        assert_eq!(sync.reported(&manual, Some(false), now), (true, None), "kept");
        assert!(sync.push(true, true, now).is_some_and(|r| r.dark && !r.gtk_only));
        let mut sync = SystemSync::starting(false);
        sync.note_mode(false);
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (true, Some(true)), "unchanged: adopted");
        // The portal is late (ready) while the decision still loads: nothing
        // is written yet, and a choice then still counts.
        let mut sync = SystemSync { ready: true, ..SystemSync::starting(false) };
        sync.note_mode(true);
        assert_eq!(sync.reported(&manual, Some(false), now), (true, None), "kept");
        assert!(sync.push(true, true, now).is_some_and(|r| r.dark && !r.gtk_only));
        let mut sync = SystemSync { ready: true, ..SystemSync::starting(false) };
        sync.note_mode(false);
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (true, Some(true)), "no choice: adopted");
        // Loading, then pushed, with no change: the reading is taken.
        let mut sync = SystemSync::default();
        sync.note_mode(false);
        assert!(sync.push(true, false, now).is_none());
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (true, Some(true)));
        // Without a choice the start-up reading is still taken.
        let mut sync = SystemSync::default();
        assert!(sync.push(true, false, now).is_none());
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (true, Some(true)));
    }

    #[test]
    fn repeats_and_superseded_echoes_are_not_changes() {
        let now = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        // The portal re-sends an unchanged dark value with a motion change:
        // the shell was toggled light in between and keeps it.
        let mut sync = SystemSync { ready: true, seen: Some(Some(true)), ..SystemSync::default() };
        assert!(sync.push(true, false, now).is_some());
        assert_eq!(sync.reported(&light, Some(true), now), (true, None));
        // Toggle dark then light quickly: the dark write's echo is ignored.
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert!(sync.push(true, false, now).is_some());
        assert_eq!(sync.reported(&light, Some(true), now), (false, None), "held until the dark write's outcome is known");
        assert_eq!(sync.finished(dark.generation, true, true, now), None, "it changed the color-scheme: its echo");
        assert_eq!(sync.reported(&light, Some(false), now), (true, None));
        // The echo was used up: a real change to dark afterwards is followed.
        assert_eq!(sync.reported(&light, Some(true), now), (true, Some(true)));
    }

    #[test]
    fn a_desktop_change_right_after_a_write_is_followed() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), ..SystemSync::default() };
        assert!(sync.push(true, true, now).is_some());
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, true), Some(true), now), (true, None), "echo");
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, true), Some(false), now), (true, Some(false)));
        assert!(sync.push(true, false, now).is_some(), "refresh the GTK 3 variant");
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (true, Some(true)), "back to dark at once");
    }

    #[test]
    fn a_write_that_changed_nothing_leaves_no_echo_behind() {
        let now = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap().generation;
        assert!(sync.push(true, false, now).is_some());
        let _ = sync.finished(dark, true, false, now);
        assert_eq!(sync.reported(&light, Some(true), now), (true, Some(true)));
    }

    #[test]
    fn switching_off_and_on_writes_again() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        assert!(sync.push(true, true, now).is_some());
        assert!(sync.push(true, true, now).is_none(), "unchanged: no second write");
        assert!(sync.push(false, true, now).is_none());
        assert!(sync.push(true, true, now).is_some(), "turned back on, the mode is written");
    }

    #[test]
    fn a_replaced_write_that_never_ran_leaves_no_echo_behind() {
        let now = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), ..SystemSync::default() };
        sync.push(true, true, now).unwrap();
        let second = sync.push(true, false, now).unwrap().generation;
        sync.finished(second, false, false, now); // only the newest ran
        assert_eq!(sync.reported(&light, Some(true), now), (true, Some(true)));
    }

    #[test]
    fn an_answered_echo_never_hides_a_later_change() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(true)), ..SystemSync::default() };
        let first = sync.push(true, false, now).unwrap().generation;
        let _ = sync.finished(first, false, true, now);
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(false), now), (true, None), "its echo");
        assert!(sync.push(true, true, now).is_some());
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, true), Some(true), now), (true, None), "the dark echo");
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, true), Some(false), now), (true, Some(false)), "a real change");
    }

    #[test]
    fn following_the_desktop_writes_no_color_scheme_back() {
        let now = Instant::now();
        let system = theme(ThemeAuto::System, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        assert_eq!(sync.reported(&system, Some(true), now), (true, Some(true)), "the shell follows it");
        let refresh = sync.push(true, true, now);
        assert!(refresh.is_some_and(|r| r.gtk_only), "one GTK-only write");
        assert!(sync.outstanding[1].is_empty(), "no echo expected");
        assert_eq!(sync.reported(&system, Some(false), now), (true, None), "and the next flip is seen");
        assert_eq!(sync.pushed, Some(false));
    }

    #[test]
    fn the_first_follow_system_reading_refreshes_gtk() {
        let now = Instant::now();
        let mut sync = SystemSync::default();
        assert_eq!(sync.reported(&theme(ThemeAuto::System, false), Some(false), now), (true, None));
        assert_eq!(sync.push(true, false, now).map(|r| r.gtk_only), Some(true), "GTK only, shell already light");
        assert!(sync.push(true, false, now).is_none());
    }

    #[test]
    fn a_dropped_queued_write_leaves_no_echo() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let Request { generation, gtk_only, .. } = sync.push(true, true, now).unwrap();
        assert!(!gtk_only);
        sync.forget(generation, true); // taken out of the slot unclaimed
        assert!(sync.push(false, true, now).is_none());
        let off = mandara_config::ThemeConfig { sync_system: false, ..theme(ThemeAuto::Manual, false) };
        assert_eq!(sync.reported(&off, Some(true), now), (true, None), "observed, not dropped as an echo");
        assert!(sync.outstanding.iter().all(Vec::is_empty));
    }

    #[test]
    fn a_manual_start_in_step_with_the_desktop_only_refreshes_gtk() {
        let now = Instant::now();
        let mut sync = SystemSync::default();
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(false), now), (true, None));
        assert_eq!(sync.push(true, false, now).map(|r| r.gtk_only), Some(true));
    }

    #[test]
    fn a_slow_write_keeps_its_echo_until_it_finishes() {
        let start = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, start).unwrap().generation;
        let later = start + ECHO_WINDOW * 2;
        sync.claimed(Request { generation: dark, gtk_only: false, dark: true }.encode(), later);
        assert!(sync.push(true, false, later).is_some(), "the user picks light meanwhile");
        let much_later = later + ECHO_WINDOW * 2;
        assert_eq!(sync.reported(&light, Some(true), much_later), (false, None), "still running: its echo");
    }

    #[test]
    fn following_the_desktop_replaces_a_manual_override_without_writing_it() {
        let now = Instant::now();
        // Follow system, desktop dark, the shell overridden to light.
        let overridden = theme(ThemeAuto::System, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        assert_eq!(sync.reported(&overridden, Some(true), now), (true, Some(true)));
        assert_eq!(sync.push(true, true, now).map(|r| r.gtk_only), Some(true), "GTK only");
    }

    #[test]
    fn a_restart_following_the_desktop_leaves_the_first_reading_to_the_decision() {
        let now = Instant::now();
        let mut sync = SystemSync::default();
        assert_eq!(sync.reported(&theme(ThemeAuto::System, false), Some(true), now), (true, None));
        assert_eq!(sync.push(true, true, now).map(|r| r.gtk_only), Some(true), "only the GTK refresh");
    }

    #[test]
    fn a_kept_override_after_a_restart_writes_no_color_scheme() {
        let now = Instant::now();
        // Before the restart: following a dark desktop, then overridden to light.
        let mut theme = mandara_config::ThemeConfig { sync_system: true, ..theme(ThemeAuto::System, true) };
        let saved = decision::Decision::new(&theme, None).evaluate(&theme, Some(true)).save;
        theme.mode = mandara_config::ThemeMode::Light;
        // The restart: the saved decision and the first portal reading, both dark.
        let mut decision = decision::Decision::new(&theme, saved);
        let mut sync = SystemSync::default();
        let reading = Some(true);
        assert_eq!(sync.reported(&theme, reading, now), (true, None));
        let change = decision.evaluate(&theme, desired(theme.auto, &theme.light_at, &theme.dark_at, Some(reading)));
        assert_eq!(change.mode, None, "the override stays");
        let write = sync.push(true, theme.mode.is_dark(), now);
        assert_eq!(write, Some(Request { generation: 1, gtk_only: true, dark: true }), "no color-scheme write");
        assert!(sync.outstanding.iter().all(Vec::is_empty));
        assert!(sync.push(true, false, now).is_none(), "nor on the next evaluation");
        // Choosing dark and then light again is the user's: that is written.
        assert!(sync.push(true, true, now).is_none(), "the desktop is dark already");
        assert_eq!(sync.push(true, false, now).map(|r| (r.gtk_only, r.dark)), Some((false, false)));
    }

    #[test]
    fn leaving_follow_system_writes_a_kept_override() {
        let now = Instant::now();
        let mut sync = SystemSync::default();
        assert_eq!(sync.reported(&theme(ThemeAuto::System, false), Some(true), now), (true, None));
        assert!(sync.push(true, false, now).is_some_and(|r| r.gtk_only && r.dark), "held");
        // Switched to manual (or a schedule) in Studio: evaluate unholds.
        sync.unhold();
        assert_eq!(sync.push(true, false, now).map(|r| (r.gtk_only, r.dark)), Some((false, false)));
    }

    #[test]
    fn a_portal_report_before_the_start_notice_is_still_an_echo() {
        let start = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, start).unwrap();
        assert!(!dark.gtk_only);
        // The request waits in the slot past the echo window; the user picks
        // light meanwhile. The writer claims dark and writes it before the
        // UI hears of it: only the claimed slot says so.
        let later = start + ECHO_WINDOW * 2;
        assert!(sync.push(true, false, later).is_some());
        sync.claimed(dark.encode(), later);
        assert_eq!(sync.reported(&light, Some(true), later), (false, None), "its echo, not a change");
    }

    #[test]
    fn a_claim_seen_again_never_extends_a_stuck_write() {
        let start = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, start).unwrap();
        sync.claimed(dark.encode(), start);
        sync.push(true, false, start).unwrap();
        let after = start + RUNNING_LIMIT;
        sync.claimed(dark.encode(), after);
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), after), (true, Some(true)));
    }

    #[test]
    fn a_queued_write_never_replaces_a_claimed_one() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        // The writer claims dark 1; the user picks light 2, dark 3 and light 4.
        let dark1 = sync.push(true, true, now).unwrap();
        let light2 = sync.push(true, false, now).unwrap();
        let dark3 = sync.push(true, true, now).unwrap();
        sync.forget(light2.generation, light2.dark); // displaced unclaimed by dark 3
        sync.push(true, false, now).unwrap();
        sync.forget(dark3.generation, dark3.dark); // displaced unclaimed by light 4
        // Dark 1's echo, seen before its finish notice.
        sync.claimed(dark1.encode(), now);
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), now), (false, None), "dark 1's echo: light 4 stays");
        assert_eq!(sync.pushed, Some(false));
    }

    #[test]
    fn an_echo_ahead_of_its_finish_notice_is_still_an_echo() {
        let start = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        // A slow dark write; the writer then claims light before either
        // finish notice arrives, and dark's echo comes first.
        let dark = sync.push(true, true, start).unwrap();
        let later = start + ECHO_WINDOW * 2;
        let light = sync.push(true, false, later).unwrap();
        sync.claimed(light.encode(), later);
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), later), (false, None));
        let _ = sync.finished(dark.generation, true, true, later);
        assert!(sync.outstanding[1].iter().all(|o| o.generation != dark.generation || o.ran));
    }

    #[test]
    fn a_late_start_up_reading_never_replaces_a_newer_write() {
        let now = Instant::now();
        let system = theme(ThemeAuto::System, false);
        // The portal was late: the shell asked to write light first.
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.defer(Source::Initial, Some(true), now), Some(None), "the dark start-up reading may predate the write");
        assert_eq!(sync.defer(Source::Live, Some(true), now), None, "a live report is always read");
        let until = now + ECHO_WINDOW;
        assert_eq!(sync.finished(light.generation, false, true, now), Some(Release::At(until)), "the write changed it: wait for its echo");
        assert_eq!(sync.reported_from(&system, Some(false), Source::Live, None, now), (true, None), "the light echo is the observation");
        assert_eq!(sync.release_due(until), None, "replaced by the echo");
        assert!(sync.deferred.is_none());
        // Read before any write, the start-up reading counts.
        assert_eq!(SystemSync::default().defer(Source::Initial, Some(true), now), None);
    }

    #[test]
    fn a_start_up_reading_without_an_echo_is_read_after_the_window() {
        let now = Instant::now();
        let system = theme(ThemeAuto::System, false);
        // A portal that doesn't reflect gsettings: the write changed it, no echo comes.
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.finished(light.generation, false, true, now), None, "nothing kept yet");
        let until = now + ECHO_WINDOW;
        assert_eq!(sync.defer(Source::Initial, Some(true), now), Some(Some(until)), "after the write: wait out its echo");
        assert_eq!(sync.release_due(now), Some(Release::At(until)), "too early: wait again");
        assert!(matches!(sync.release_due(until), Some(Release::Now(Some(true), _))));
        assert_eq!(sync.reported_from(&system, Some(true), Source::Replayed, None, until), (true, None), "observed, left to the decision");
        assert_eq!(sync.seen, Some(Some(true)));
    }

    #[test]
    fn a_kept_reading_waits_for_a_newer_write_in_flight() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.defer(Source::Initial, Some(false), now), Some(None));
        let until = now + ECHO_WINDOW;
        assert_eq!(sync.finished(light.generation, false, true, now), Some(Release::At(until)));
        // The user picks dark; its write runs past the window.
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert_eq!(sync.release_due(until), None, "dark is still being written");
        assert!(matches!(sync.finished(dark.generation, true, false, until), Some(Release::Now(Some(false), _))), "read once it is done");
    }

    #[test]
    fn a_choice_made_before_the_late_reading_arrives_still_replaces_it() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        // The fallback writes light; the user picks dark; then the light snapshot arrives.
        let light = sync.push(true, false, now).unwrap();
        let dark = sync.push(true, true, now).unwrap();
        sync.forget(light.generation, light.dark); // replaced in the slot
        assert_eq!(sync.defer(Source::Initial, Some(false), now), Some(None));
        sync.claimed(dark.encode(), now);
        assert_eq!(sync.finished(dark.generation, true, true, now), None, "dark, written without an echo, wins");
        assert!(sync.deferred.is_none());
        assert_eq!(sync.release_due(now + ECHO_WINDOW * 2), None);
    }

    #[test]
    fn a_late_reading_after_a_newer_choice_was_written_is_dropped() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert!(sync.finished(light.generation, false, true, now).is_none());
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert!(sync.finished(dark.generation, true, true, now).is_none());
        // Only now the light snapshot arrives, with dark already written.
        assert_eq!(sync.defer(Source::Initial, Some(false), now), Some(None), "not read");
        assert!(sync.deferred.is_none(), "nor kept");
    }

    #[test]
    fn a_late_reading_after_newer_choices_settled_is_dropped() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        // Light 1 is the fallback; dark 2 changes the desktop, no echo comes.
        let light1 = sync.push(true, false, now).unwrap();
        assert!(sync.finished(light1.generation, false, true, now).is_none());
        let dark2 = sync.push(true, true, now).unwrap();
        sync.claimed(dark2.encode(), now);
        assert!(sync.finished(dark2.generation, true, true, now).is_none());
        // Past dark 2's echo window: light 3, then dark 4 before light 3 is claimed.
        let later = now + ECHO_WINDOW * 2;
        let light3 = sync.push(true, false, later).unwrap();
        let dark4 = sync.push(true, true, later).unwrap();
        sync.forget(light3.generation, light3.dark);
        sync.claimed(dark4.encode(), later);
        assert!(sync.finished(dark4.generation, true, false, later).is_none(), "dark 4 changed nothing");
        // The finished requests' markers are gone or expired: no echo is due.
        sync.outstanding.iter_mut().for_each(|side| side.retain(|o| o.expects_echo(later)));
        assert!(sync.outstanding.iter().all(Vec::is_empty), "no markers remain");
        // Only now the light snapshot arrives.
        assert_eq!(sync.defer(Source::Initial, Some(false), now), Some(None), "stale: dropped");
        assert!(sync.deferred.is_none());
    }

    #[test]
    fn a_start_up_reading_taken_after_a_newer_choice_is_fresh() {
        let now = Instant::now();
        let system = theme(ThemeAuto::System, true);
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        // The portal is slow: the fallback writes light, then the user's dark lands.
        let light = sync.push(true, false, now).unwrap();
        assert!(sync.finished(light.generation, false, true, now).is_none());
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert!(sync.finished(dark.generation, true, true, now).is_none());
        // The desktop goes back to light, and only then is the start-up reading taken.
        let captured = now + ECHO_WINDOW * 2;
        assert_eq!(sync.defer(Source::Initial, Some(false), captured), None, "fresh: read now");
        assert_eq!(sync.reported_from(&system, Some(false), Source::Initial, None, captured), (true, None), "observed");
        assert_eq!(sync.seen, Some(Some(false)));
        // Taken before dark was written, the same reading is stale.
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert!(sync.finished(light.generation, false, true, now).is_none());
        let dark = sync.push(true, true, now).unwrap();
        let written = now + ECHO_WINDOW;
        assert!(sync.finished(dark.generation, true, true, written).is_none());
        assert_eq!(sync.defer(Source::Initial, Some(false), now), Some(None), "stale: dropped");
    }

    #[test]
    fn a_fresh_reading_inside_the_fallback_echo_window_is_no_echo() {
        let start = Instant::now();
        let system = theme(ThemeAuto::System, true);
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        // Light (fallback) and the user's dark both land before the watcher reads.
        let light = sync.push(true, false, start).unwrap();
        assert!(sync.finished(light.generation, false, true, start).is_none());
        let dark = sync.push(true, true, start).unwrap();
        sync.claimed(dark.encode(), start);
        let written = start + Duration::from_millis(100);
        assert!(sync.finished(dark.generation, true, true, written).is_none());
        // The desktop goes back to light; the reading is taken still inside light's window.
        let captured = written + Duration::from_millis(100);
        assert!(captured < start + ECHO_WINDOW);
        assert_eq!(sync.defer(Source::Initial, Some(false), captured), None, "fresh");
        assert_eq!(sync.reported_from(&system, Some(false), Source::Initial, Some(captured), captured), (true, None), "observed, not light's echo");
        assert_eq!(sync.seen, Some(Some(false)));
        assert_eq!(sync.pushed, Some(false), "the shell's write target follows the desktop");
    }

    #[test]
    fn a_reading_taken_while_the_gtk_targets_are_written_is_fresh() {
        let start = Instant::now();
        let system = theme(ThemeAuto::System, true);
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, start).unwrap();
        assert!(sync.finished(light.generation, false, true, start).is_none());
        let dark = sync.push(true, true, start).unwrap();
        sync.claimed(dark.encode(), start);
        // Dark's color-scheme lands at `scheme_at`; the desktop goes back to
        // light and the reading is taken while dark's GTK writes still run.
        let scheme_at = start + Duration::from_millis(50);
        let captured = scheme_at + Duration::from_millis(50);
        assert_eq!(sync.defer(Source::Initial, Some(false), captured), Some(None), "dark is still running");
        // The finish notice carries the color-scheme time, not the end of apply.
        let release = sync.finished(dark.generation, true, true, scheme_at);
        let Some(Release::Now(reading, taken)) = release else { panic!("kept and released: {release:?}") };
        assert_eq!((reading, taken), (Some(false), captured));
        assert_eq!(sync.reported_from(&system, reading, Source::Replayed, Some(taken), captured + ECHO_WINDOW), (true, None), "observed");
        // One taken before dark's color-scheme landed is still stale.
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, start).unwrap();
        assert!(sync.finished(light.generation, false, true, start).is_none());
        let dark = sync.push(true, true, start).unwrap();
        assert!(sync.finished(dark.generation, true, true, scheme_at).is_none());
        assert_eq!(sync.defer(Source::Initial, Some(false), start), Some(None), "stale: dropped");
    }

    #[test]
    fn a_fresh_reading_heard_before_the_finish_notice_is_kept() {
        let start = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, start).unwrap();
        assert!(sync.finished(light.generation, false, true, start).is_none());
        let dark = sync.push(true, true, start).unwrap();
        sync.claimed(dark.encode(), start);
        // Dark lands at `written`, the desktop goes back to light, the reading
        // is taken at `captured`, and the UI hears of it before dark's notice.
        let written = start + ECHO_WINDOW;
        let captured = written + ECHO_WINDOW;
        assert_eq!(sync.defer(Source::Initial, Some(false), captured), Some(None), "dark is still in flight here");
        assert!(matches!(sync.finished(dark.generation, true, true, written), Some(Release::Now(Some(false), _))), "taken after dark landed: read");
    }

    #[test]
    fn a_newer_choice_written_without_an_echo_replaces_the_kept_reading() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.defer(Source::Initial, Some(false), now), Some(None));
        assert!(sync.finished(light.generation, false, true, now).is_some());
        // The user picks dark; it is written and changes the color-scheme, but no echo comes.
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert_eq!(sync.finished(dark.generation, true, true, now), None, "the newer choice wins");
        assert!(sync.deferred.is_none());
        assert_eq!(sync.release_due(now + ECHO_WINDOW * 2), None, "nothing replayed later");
        assert_eq!(sync.pushed, Some(true));
    }

    #[test]
    fn a_late_start_up_reading_counts_when_the_write_changed_nothing() {
        let now = Instant::now();
        // No gsettings (or it failed): the write leaves no echo.
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.defer(Source::Initial, Some(true), now), Some(None));
        assert!(matches!(sync.finished(light.generation, false, false, now), Some(Release::Now(Some(true), _))), "read after all");
        assert_eq!(sync.reported_from(&theme(ThemeAuto::System, false), Some(true), Source::Replayed, None, now), (true, None));
        assert_eq!(sync.pushed, Some(true), "the desktop's dark is what the shell follows");
        // Written already and finished without an echo: read at once.
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.finished(light.generation, false, false, now), None);
        assert_eq!(sync.defer(Source::Initial, Some(true), now), None);
    }

    #[test]
    fn a_cancelled_write_releases_the_start_up_reading() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        assert_eq!(sync.defer(Source::Initial, Some(true), now), Some(None));
        assert_eq!(sync.settle(now), None, "the write is still queued");
        // Turned off before the writer took it: it leaves the slot unclaimed.
        assert!(sync.push(false, false, now).is_none());
        sync.forget(light.generation, light.dark);
        assert!(matches!(sync.settle(now), Some(Release::Now(Some(true), _))));
    }

    #[test]
    fn the_first_live_change_is_no_start_up_reading() {
        let now = Instant::now();
        let manual = theme(ThemeAuto::Manual, false);
        let mut sync = SystemSync { ready: true, ..SystemSync::default() };
        let light = sync.push(true, false, now).unwrap();
        sync.forget(light.generation, light.dark); // the write never ran
        // Before any start-up reading, a live dark change: a manual shell follows it.
        assert_eq!(sync.reported_from(&manual, Some(true), Source::Live, None, now), (true, Some(true)));
    }

    #[test]
    fn turned_off_every_reading_is_observed() {
        let now = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, now).unwrap();
        sync.claimed(dark.encode(), now);
        assert!(sync.push(false, true, now).is_none(), "match the desktop turned off");
        let off = mandara_config::ThemeConfig { sync_system: false, ..theme(ThemeAuto::Manual, false) };
        assert_eq!(sync.reported_from(&off, Some(true), Source::Live, None, now), (true, None), "the old write's echo is still an observation");
    }

    #[test]
    fn the_running_limit_counts_from_the_claim() {
        let claim = Instant::now();
        let light = theme(ThemeAuto::Manual, false);
        for (seen_after, echo) in [(RUNNING_LIMIT, false), (ECHO_WINDOW / 2, true)] {
            let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
            let dark = sync.push(true, true, claim).unwrap();
            sync.push(true, false, claim).unwrap();
            // First seen at the reading, claimed long before.
            let now = claim + seen_after;
            sync.claimed(dark.encode(), claim);
            let expected = if echo { (false, None) } else { (true, Some(true)) };
            assert_eq!(sync.reported(&light, Some(true), now), expected, "seen {seen_after:?} after the claim");
        }
    }

    #[test]
    fn requests_round_trip() {
        let request = Request { generation: 41, gtk_only: true, dark: false };
        assert_eq!(Request::decode(request.encode()), Some(request));
        assert_eq!(Request::decode(0), None);
    }

    #[test]
    fn a_stuck_write_stops_hiding_readings() {
        let start = Instant::now();
        let mut sync = SystemSync { ready: true, seen: Some(Some(false)), pushed: Some(false), ..SystemSync::default() };
        let dark = sync.push(true, true, start).unwrap().generation;
        sync.claimed(Request { generation: dark, gtk_only: false, dark: true }.encode(), start);
        sync.push(true, false, start).unwrap();
        let after = start + RUNNING_LIMIT;
        assert_eq!(sync.reported(&theme(ThemeAuto::Manual, false), Some(true), after), (true, Some(true)));
    }
}
