//! The model behind every slider in the shell (drawn by [`crate::slider`]:
//! [`crate::kit::slider`], [`crate::plugins::panel_fx::big_slider`]): pointer capture, the value
//! you are dragging, and the writes that carry it to whatever owns the real
//! value (the sound server, a backlight, a local mixer).
//!
//! - **Your value while you drag.** From the press until the release the
//!   slider draws the pointer's value, never the owner's, so the echo of an
//!   older write (which a busy sound server delivers late) can't pull the
//!   fill back under the pointer. After the release it keeps your value
//!   until every write has finished and [`SETTLE`] has passed, then
//!   reconciles to the owner's real value. Changes made elsewhere (volume
//!   keys, pavucontrol, "Mute all") show at once whenever you aren't
//!   dragging.
//! - **One write in flight.** A drag produces a value per pointer event,
//!   far faster than a server answers. Each slider sends one write at a
//!   time; values that arrive meanwhile replace each other, and the latest
//!   goes out when the write in flight completes. Nothing queues up, so the
//!   server never falls behind and the last position always lands.
//! - **Or one write per drag** ([`Commit::OnRelease`]): a track position
//!   only previews while you drag, and the player seeks once, when you let
//!   go. A drag that ends any other way (the release was lost, the touch was
//!   cancelled, the slider left the window, another track plays) seeks
//!   nowhere.
//! - **Capture.** Once pressed, the slider follows the pointer anywhere in
//!   the window (above, below or past its ends) until the button is
//!   released; a press on the track jumps straight to that value. A finger
//!   on a touchscreen does the same: it claims GPUI's touch drag where it
//!   lands on the track, so it drags the slider instead of scrolling.
//! - **Geometry.** [`Track`] maps a pointer position to a value with the
//!   track's insets, so the drawn handle sits under the pointer. Positions
//!   are logical pixels, the space GPUI reports both bounds and pointer
//!   events in, so the mapping is the same at any output scale.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext as _, DispatchPhase, ElementId, EntityId, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Styled as _, TouchDragEvent, TouchPhase, Window, canvas};

/// After the release, the slider keeps your value this long after its last
/// write finished: long enough for the owner to report the final value back
/// (the sound server re-reads the device after each write, slower on a busy
/// machine), short enough that a change made elsewhere shows soon after.
pub const SETTLE: Duration = Duration::from_millis(500);
/// A write that hasn't completed after this long is given up on (an owner
/// that never answers must not freeze the slider).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
/// Values closer than this are the same position: nothing new is written.
pub const SAME_VALUE: f32 = 1e-4;
/// The shortest travel a track is treated as having, in logical px (a
/// zero-width track before its first layout must not divide by zero).
const MIN_TRAVEL_PX: f32 = 1.0;
/// Extra wait after the hold expires before redrawing, so the deadline has
/// surely passed when the view re-renders.
const RECONCILE_MARGIN: Duration = Duration::from_millis(20);

// ── Geometry ─────────────────────────────────────────────────────────────

/// Where a track's values sit: value 0 is `start_inset` logical px in from
/// the reading-start edge, value 1 is `end_inset` px in from the far edge
/// (where the handle's centre is drawn at those values).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    pub start_inset: f32,
    pub end_inset: f32,
}

impl Track {
    /// Values span the whole width (a knob centred on the value).
    pub const EDGE_TO_EDGE: Self = Self { start_inset: 0.0, end_inset: 0.0 };

    /// The distance the handle travels from value 0 to value 1.
    pub fn travel(&self, width: f32) -> f32 {
        (width - self.start_inset - self.end_inset).max(MIN_TRAVEL_PX)
    }

    /// The value (`0..=1`) under a pointer at `x`, for a track at `origin`
    /// that is `width` wide; positions past either end clamp. Mirrored in
    /// right-to-left layouts (value 0 at the right).
    pub fn value_at(&self, x: f32, origin: f32, width: f32, rtl: bool) -> f32 {
        let from_start = if rtl { origin + width - x } else { x - origin };
        ((from_start - self.start_inset) / self.travel(width)).clamp(0.0, 1.0)
    }

    /// Where the handle's centre is drawn for `value` (the inverse of
    /// [`Self::value_at`]).
    pub fn position_of(&self, value: f32, origin: f32, width: f32, rtl: bool) -> f32 {
        let from_start = self.start_inset + value.clamp(0.0, 1.0) * self.travel(width);
        if rtl { origin + width - from_start } else { origin + from_start }
    }
}

// ── Drag and write model (pure) ──────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Dragging,
    /// Released at this instant; holding your value until it settles.
    Released(Instant),
}

/// When a drag writes its value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Commit {
    /// All along, one write in flight (volume, brightness).
    #[default]
    Live,
    /// Once, when you let go (a seek).
    OnRelease,
}

/// One slider's drag state and write coalescing.
#[derive(Clone, Debug, Default)]
pub struct LiveValue {
    commit: Commit,
    phase: Phase,
    /// The value you set (shown while [`Self::holding`]).
    value: f32,
    /// The value of the latest write handed out.
    sent: Option<f32>,
    /// When the write in flight was handed out.
    in_flight: Option<Instant>,
    /// The newest value that arrived while a write was in flight.
    pending: Option<f32>,
    /// When the last write completed.
    last_done: Option<Instant>,
    /// Counts the writes handed out: the latest one's number.
    writes: u64,
}

fn same(a: f32, b: Option<f32>) -> bool {
    b.is_some_and(|b| (a - b).abs() < SAME_VALUE)
}

impl LiveValue {
    /// A slider that writes at `commit`.
    pub fn new(commit: Commit) -> Self {
        Self { commit, ..Default::default() }
    }

    /// The button went down on the track at `value`: the drag starts there.
    /// Returns a value to write now, if any.
    pub fn press(&mut self, value: f32, now: Instant) -> Option<f32> {
        self.expire_write(now);
        if self.in_flight.is_none() {
            // A fresh drag always writes its first value: the owner may
            // have changed since the last one.
            self.sent = None;
        }
        self.phase = Phase::Dragging;
        self.offer(value, now)
    }

    /// The pointer moved to `value` (anywhere in the window) with the left
    /// button `held`. A move without the button ends a drag whose release
    /// was lost: where it would have been let go is unknown, so a
    /// [`Commit::OnRelease`] slider writes nothing. Returns a value to write
    /// now, if any.
    pub fn pointer_moved(&mut self, value: f32, held: bool, now: Instant) -> Option<f32> {
        if self.phase != Phase::Dragging {
            return None;
        }
        if !held {
            if self.commit == Commit::OnRelease {
                self.phase = Phase::Idle;
                return None;
            }
            return self.release(now);
        }
        self.offer(value, now)
    }

    /// The button was released: hold your value until it settles. Returns
    /// the value to write now ([`Commit::OnRelease`]), if any.
    pub fn release(&mut self, now: Instant) -> Option<f32> {
        if self.phase != Phase::Dragging {
            return None;
        }
        self.phase = Phase::Released(now);
        (self.commit == Commit::OnRelease).then(|| self.offer(self.value, now)).flatten()
    }

    /// The write in flight completed. Returns the next value to write (the
    /// newest that arrived meanwhile), if any.
    pub fn write_done(&mut self, now: Instant) -> Option<f32> {
        self.last_done = Some(now);
        match self.pending.take() {
            Some(next) => {
                self.sent = Some(next);
                self.in_flight = Some(now);
                self.writes += 1;
                Some(next)
            }
            None => {
                self.in_flight = None;
                None
            }
        }
    }

    /// The number of the latest write handed out (see [`Self::answered`]).
    pub fn latest_write(&self) -> u64 {
        self.writes
    }

    /// Write number `write` was answered. Only the latest write's answer
    /// completes it: an earlier one, given up after [`WRITE_TIMEOUT`],
    /// answering late must not settle the write that replaced it. Returns
    /// the next value to write, as [`Self::write_done`].
    pub fn answered(&mut self, write: u64, now: Instant) -> Option<f32> {
        if write != self.writes || self.in_flight.is_none() {
            return None;
        }
        self.write_done(now)
    }

    /// Whether you are dragging.
    pub fn dragging(&self) -> bool {
        self.phase == Phase::Dragging
    }

    /// Whether your value is shown instead of the owner's.
    pub fn holding(&self, now: Instant) -> bool {
        match self.phase {
            Phase::Idle => false,
            Phase::Dragging => true,
            Phase::Released(at) => self.writing(now) || now.saturating_duration_since(self.last_done.map_or(at, |d| d.max(at))) < SETTLE,
        }
    }

    /// The value to draw, given the owner's `server` value.
    pub fn shown(&self, server: f32, now: Instant) -> f32 {
        if self.holding(now) { self.value } else { server }
    }

    /// Your value while it is held.
    pub fn held(&self, now: Instant) -> Option<f32> {
        self.holding(now).then_some(self.value)
    }

    /// Your value while it is held or still waiting to be written: a slow
    /// write past [`WRITE_TIMEOUT`] ends the hold, but the value queued
    /// behind it stays the one to step from until it has had its own turn.
    pub fn target(&self, now: Instant) -> Option<f32> {
        let queued = self.pending.is_some() && self.in_flight.is_some_and(|t| now.saturating_duration_since(t) < 2 * WRITE_TIMEOUT);
        (self.holding(now) || queued).then_some(self.value)
    }

    /// How long until the hold ends on its own (released, nothing left to
    /// write); `None` while dragging, writing or already idle.
    pub fn hold_ends_in(&self, now: Instant) -> Option<Duration> {
        let Phase::Released(at) = self.phase else { return None };
        if self.writing(now) {
            return None;
        }
        let quiet = self.last_done.map_or(at, |d| d.max(at));
        Some(SETTLE.saturating_sub(now.saturating_duration_since(quiet)))
    }

    /// How long until the state next needs a look once released: the hold
    /// ends (also a write that never answers, after [`WRITE_TIMEOUT`]), or
    /// a step queued behind a slow write stops being one to step from.
    /// `None` while dragging.
    pub fn reconcile_in(&self, now: Instant) -> Option<Duration> {
        let Phase::Released(at) = self.phase else { return None };
        let quiet = self.last_done.map_or(at, |d| d.max(at)) + SETTLE;
        let until = |t: Instant| t.saturating_duration_since(now);
        if self.holding(now) {
            let lost = self.in_flight.filter(|_| self.writing(now)).map(|t| t + WRITE_TIMEOUT);
            return Some(until(lost.map_or(quiet, |l| l.max(quiet))));
        }
        match self.in_flight.filter(|_| !self.idle(now)) {
            Some(t) => Some(until(t + 2 * WRITE_TIMEOUT)),
            None => Some(Duration::ZERO),
        }
    }

    /// Nothing held and nothing being written: the state can be dropped.
    pub fn finished(&self, now: Instant) -> bool {
        !self.holding(now) && !self.writing(now)
    }

    /// Finished, and no value queued to step from either: a press on
    /// another slider drops it then, never while a step still waits.
    pub fn idle(&self, now: Instant) -> bool {
        self.finished(now) && self.target(now).is_none()
    }

    fn writing(&self, now: Instant) -> bool {
        self.in_flight.is_some_and(|t| now.saturating_duration_since(t) < WRITE_TIMEOUT)
    }

    fn expire_write(&mut self, now: Instant) {
        if self.in_flight.is_some() && !self.writing(now) {
            self.in_flight = None;
            self.pending = None;
        }
    }

    /// Takes `value` as yours: written now when nothing is in flight,
    /// else kept as the next write (replacing an older one).
    fn offer(&mut self, value: f32, now: Instant) -> Option<f32> {
        self.value = value;
        self.expire_write(now);
        if self.commit == Commit::OnRelease && self.dragging() {
            return None;
        }
        if self.in_flight.is_some() {
            // Back at the value in flight: nothing more to write after it.
            self.pending = (!same(value, self.sent)).then_some(value);
            return None;
        }
        if same(value, self.sent) {
            return None;
        }
        self.sent = Some(value);
        self.in_flight = Some(now);
        self.writes += 1;
        Some(value)
    }
}

// ── Shell glue ───────────────────────────────────────────────────────────

/// A started write: `None` when it already finished (a local value set
/// synchronously), else a channel that yields once the owner has applied it
/// (a service request's reply).
pub type Write = Option<async_channel::Receiver<Result<String, String>>>;

/// A write that completes when `window` draws its next frame: for a value
/// applied at once that is costly to apply (a whole config written and
/// mirrored to the shell). The slider then applies at most one value per
/// frame, the latest, however many pointer events the frame brings.
pub fn next_frame(window: &mut Window) -> Write {
    let (tx, rx) = async_channel::bounded(1);
    window.on_next_frame(move |_, _| {
        let _ = tx.try_send(Ok(String::new()));
    });
    window.refresh();
    Some(rx)
}

/// Writes a slider value (`0..=1`) to its owner.
pub type Writer = Rc<dyn Fn(f32, &mut Window, &mut App) -> Write>;

/// What a slider's `on_change` may return: a [`Write`], or nothing for a
/// value applied at once (a local setting, a Studio draft).
pub trait IntoWrite {
    fn into_write(self) -> Write;
}

impl IntoWrite for () {
    fn into_write(self) -> Write {
        None
    }
}

impl IntoWrite for Write {
    fn into_write(self) -> Write {
        self
    }
}

struct Slot {
    model: LiveValue,
    /// Tells this slot from an earlier one under the same key, so a reply
    /// meant for a dropped slot never settles a newer one.
    id: u64,
    writer: Writer,
    /// The view that draws the slider (re-rendered as the value changes).
    view: Option<EntityId>,
    window: AnyWindowHandle,
    /// The [`Rig`] it was pressed on.
    rig: Option<u64>,
    /// See [`held_in`].
    subject: u64,
}

/// Who presses a slider.
#[derive(Default)]
struct Presser {
    view: Option<EntityId>,
    rig: Option<u64>,
    subject: u64,
}

fn next_id() -> u64 {
    NEXT_ID.with(|n| n.replace(n.get() + 1))
}

thread_local! {
    /// Sliders being dragged or settling, by key (the slider's element id).
    static SLOTS: RefCell<HashMap<ElementId, Slot>> = RefCell::new(HashMap::new());
    /// The id the next slot or rig gets.
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// Your value for the slider `key` while it is held (dragging or settling).
pub fn held(key: &ElementId) -> Option<f32> {
    SLOTS.with(|s| s.borrow().get(key).and_then(|slot| slot.model.held(Instant::now())))
}

/// [`held`] for a slider whose values belong to a `subject` (the track a
/// position is in): a drag or a held value from another one is forgotten.
pub fn held_in(key: &ElementId, subject: u64) -> Option<f32> {
    SLOTS.with(|s| {
        let mut s = s.borrow_mut();
        if s.get(key)?.subject != subject {
            s.remove(key);
            return None;
        }
        s.get(key)?.model.held(Instant::now())
    })
}

/// The value to draw for the slider `key`: yours while held, else `server`.
pub fn shown(key: &ElementId, server: f32) -> f32 {
    held(key).unwrap_or(server)
}

/// The value to step from for `key` (see [`LiveValue::target`]): yours while
/// held or queued, else `server`.
pub fn target(key: &ElementId, server: f32) -> f32 {
    SLOTS.with(|s| s.borrow().get(key).and_then(|slot| slot.model.target(Instant::now()))).unwrap_or(server)
}

/// Whether the slider `key` is being dragged (pressed).
pub fn dragging(key: &ElementId) -> bool {
    SLOTS.with(|s| s.borrow().get(key).is_some_and(|slot| slot.model.dragging()))
}

fn notify(view: Option<EntityId>, window: &mut Window, cx: &mut App) {
    match view {
        Some(view) => cx.notify(view),
        None => window.refresh(),
    }
}

/// Hands `value` to the slot's writer and follows the write to completion.
/// `value` is the slot's latest write, just handed out.
fn write(key: &ElementId, value: f32, window: &mut Window, cx: &mut App) {
    let Some((writer, handle, write)) = SLOTS.with(|s| s.borrow().get(key).map(|slot| (slot.writer.clone(), slot.window, (slot.id, slot.model.latest_write())))) else { return };
    match writer(value, window, cx) {
        None => write_done(key, write, window, cx),
        Some(reply) => {
            let key = key.clone();
            cx.spawn(async move |cx| {
                // A dropped reply (service gone) also ends the write.
                let _ = reply.recv().await;
                if cx.update_window(handle, |_, window, cx| write_done(&key, write, window, cx)).is_err() {
                    // The window is gone: drop the slot, unless a newer
                    // write or slot has taken over since.
                    SLOTS.with(|s| {
                        let mut s = s.borrow_mut();
                        if s.get(&key).is_some_and(|slot| (slot.id, slot.model.latest_write()) == write) {
                            s.remove(&key);
                        }
                    });
                }
            })
            .detach();
        }
    }
}

/// Write `write` (slot id, write number) was answered.
fn write_done(key: &ElementId, (slot, number): (u64, u64), window: &mut Window, cx: &mut App) {
    let Some((next, view)) = SLOTS.with(|s| s.borrow_mut().get_mut(key).filter(|it| it.id == slot).map(|it| (it.model.answered(number, Instant::now()), it.view))) else { return };
    match next {
        Some(value) => {
            write(key, value, window, cx);
            // The queued value is held again: draw it, also when a late
            // reply sent it after the hold had ended.
            notify(view, window, cx);
        }
        None => {
            notify(view, window, cx);
            schedule_reconcile(key, cx);
        }
    }
}

/// Redraws the slider once its hold has expired (so it shows the owner's
/// value again) and drops its state once nothing is queued either, looking
/// again until then.
fn schedule_reconcile(key: &ElementId, cx: &mut App) {
    let Some(delay) = SLOTS.with(|s| s.borrow().get(key).and_then(|slot| slot.model.reconcile_in(Instant::now()))) else { return };
    let key = key.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(delay + RECONCILE_MARGIN).await;
        cx.update(|cx| {
            let done = SLOTS.with(|s| {
                let mut s = s.borrow_mut();
                let slot = s.get(&key)?;
                let now = Instant::now();
                let finished = slot.model.finished(now);
                let (view, window) = (slot.view, slot.window);
                // The hold has ended (redraw), but a step still queued
                // behind a slow write keeps the slot to step from.
                let idle = slot.model.idle(now);
                if idle {
                    s.remove(&key);
                }
                // Still held or queued: look again when that ends.
                let again = !idle && !slot_dragging(&s, &key);
                Some((finished.then_some((view, window)), again))
            });
            let Some((done, again)) = done else { return };
            if again {
                schedule_reconcile(&key, cx);
            }
            match done {
                Some((Some(view), _)) => cx.notify(view),
                // A value with no view of its own (a bar chip's nudges):
                // redraw its window so it shows the owner's value again.
                Some((None, window)) => {
                    let _ = cx.update_window(window, |_, window, _| window.refresh());
                }
                None => {}
            }
        });
    })
    .detach();
}

fn slot_dragging(slots: &HashMap<ElementId, Slot>, key: &ElementId) -> bool {
    slots.get(key).is_some_and(|slot| slot.model.dragging())
}

fn press(key: &ElementId, value: f32, Presser { view, rig, subject }: Presser, (writer, commit): (Writer, Commit), window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let mut dropped = Vec::new();
    let to_write = SLOTS.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|k, slot| {
            let idle = slot.model.idle(now);
            if idle && k != key {
                dropped.push((slot.view, slot.window));
            }
            !idle
        });
        let slot = s.entry(key.clone()).or_insert_with(|| {
            Slot { model: LiveValue::new(commit), id: next_id(), writer: writer.clone(), view, window: window.window_handle(), rig, subject }
        });
        slot.writer = writer;
        slot.view = view.or(slot.view);
        slot.window = window.window_handle();
        (slot.rig, slot.subject) = (rig, subject);
        slot.model.press(value, now)
    });
    // A dropped slider whose own reconcile timer has not fired yet shows
    // the owner's value again from here.
    for (dropped_view, handle) in dropped {
        match dropped_view {
            Some(v) => cx.notify(v),
            None if handle == window.window_handle() => window.refresh(),
            None => {
                let _ = cx.update_window(handle, |_, window, _| window.refresh());
            }
        }
    }
    notify(view, window, cx);
    if let Some(v) = to_write {
        write(key, v, window, cx);
    }
}

fn pointer_moved(key: &ElementId, value: f32, held: bool, writer: Writer, window: &mut Window, cx: &mut App) {
    let now = Instant::now();
    let Some((to_write, view, released)) = SLOTS.with(|s| {
        let mut s = s.borrow_mut();
        let slot = s.get_mut(key)?;
        slot.writer = writer;
        let to_write = slot.model.pointer_moved(value, held, now);
        let (view, released) = (slot.view, !slot.model.dragging());
        if released && !slot.model.holding(now) {
            s.remove(key);
        }
        Some((to_write, view, released))
    }) else {
        return;
    };
    notify(view, window, cx);
    if let Some(v) = to_write {
        write(key, v, window, cx);
    }
    if released {
        schedule_reconcile(key, cx);
    }
}

/// The button was released; `writer` is the slider's current one (a seek
/// scales by the length the track has now).
fn release(key: &ElementId, writer: Writer, window: &mut Window, cx: &mut App) {
    let released = SLOTS.with(|s| {
        let mut s = s.borrow_mut();
        let slot = s.get_mut(key)?;
        slot.writer = writer;
        Some((slot.model.release(Instant::now()), slot.view))
    });
    if let Some((to_write, view)) = released {
        notify(view, window, cx);
        if let Some(v) = to_write {
            write(key, v, window, cx);
        }
        schedule_reconcile(key, cx);
    }
}

/// Forgets the drag on `key`: it can't be moved any more (the player took
/// seeking away mid-drag), so nothing is written.
pub fn cancel(key: &ElementId) {
    SLOTS.with(|s| s.borrow_mut().remove(key));
}

/// [`cancel`], and draws the owner's value again.
fn abandon(key: &ElementId, window: &mut Window, cx: &mut App) {
    if let Some(slot) = SLOTS.with(|s| s.borrow_mut().remove(key)) {
        notify(slot.view, window, cx);
    }
}

/// A single step to `value` for the value `key` (a scroll notch on a bar
/// chip): written like a press and release on a slider, so one write is in
/// flight at a time, the newest step goes out next, and [`shown`] keeps
/// returning the stepped value until the owner has caught up. Step from
/// [`target`], not from the owner's value, so quick notches add up.
pub fn nudge(key: &ElementId, value: f32, writer: Writer, window: &mut Window, cx: &mut App) {
    press(key, value, Presser::default(), (writer.clone(), Commit::Live), window, cx);
    release(key, writer, window, cx);
}

/// Makes `el` (the slider's root, positioned `relative`) a slider: a press
/// jumps to the value under the pointer and starts a drag that follows the
/// pointer anywhere in the window until release, with the drag model above.
/// `key` must be the element's id; `on_change` writes a value (`0..=1`).
pub fn bind<R: IntoWrite>(el: gpui::Stateful<gpui::Div>, key: ElementId, track: Track, on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> gpui::Stateful<gpui::Div> {
    bind_on(el, key, (track, Axis::Horizontal { rtl: crate::bidi::rtl() }), Commit::Live, 0, on_change)
}

/// [`bind`] for a track position: it runs left to right in every language,
/// like the player buttons under it, and writes once, when you let go in
/// the `subject` you pressed it in (see [`held_in`]).
pub fn bind_seek<R: IntoWrite>(el: gpui::Stateful<gpui::Div>, key: ElementId, track: Track, subject: u64, on_seek: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> gpui::Stateful<gpui::Div> {
    bind_on(el, key, (track, Axis::Horizontal { rtl: false }), Commit::OnRelease, subject, on_seek)
}

/// [`bind`] for an upright slider: value 0 at the bottom, 1 at the top
/// (the same in either reading direction; `track`'s start is the bottom).
pub fn bind_vertical<R: IntoWrite>(el: gpui::Stateful<gpui::Div>, key: ElementId, track: Track, on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> gpui::Stateful<gpui::Div> {
    bind_on(el, key, (track, Axis::Vertical), Commit::Live, 0, on_change)
}

/// Which way a slider's values run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    /// From the reading start (left, or right in right-to-left text).
    Horizontal { rtl: bool },
    /// Bottom to top.
    Vertical,
}

impl Axis {
    /// The value under a pointer at `p` on a track with bounds `(origin, size)`.
    pub fn value_at(self, track: Track, p: (f32, f32), origin: (f32, f32), size: (f32, f32)) -> f32 {
        match self {
            Axis::Horizontal { rtl } => track.value_at(p.0, origin.0, size.0, rtl),
            // Mirrored like right-to-left: value 0 at the far (bottom) end.
            Axis::Vertical => track.value_at(p.1, origin.1, size.1, true),
        }
    }
}

/// Where a [`Rig`] is kept, under the slider's own element id.
const RIG: &str = "slider-rig";

/// What a slider keeps from frame to frame while it is painted, so a redraw
/// makes none of it anew.
struct Rig {
    /// Tells it from any other slider painted under the same key.
    id: u64,
    key: ElementId,
    commit: Commit,
    /// Calls the newest closure in `on_change`.
    writer: RefCell<Writer>,
    /// The [`Newest`] behind `writer`, kept to take the next frame's closure.
    on_change: RefCell<Rc<dyn Any>>,
    layout: Cell<Layout>,
    hitbox: RefCell<Option<Hitbox>>,
}

/// Where and how a slider was last painted.
#[derive(Clone, Copy)]
struct Layout {
    track: Track,
    axis: Axis,
    bounds: gpui::Bounds<gpui::Pixels>,
    view: EntityId,
    /// See [`held_in`].
    subject: u64,
}

/// A closure replaced in place by the next frame's.
struct Newest<F>(RefCell<F>);

/// The rig as the window's element state, which lives as long as the slider
/// is in every frame. One that is gone (its panel closed, its player quit)
/// can't be let go of any more, so a seek it began is forgotten.
struct Painted(Rc<Rig>);

impl Drop for Painted {
    fn drop(&mut self) {
        if self.0.commit == Commit::OnRelease {
            // The thread may be ending, and its slots gone already.
            let _ = SLOTS.try_with(|s| {
                let mut s = s.borrow_mut();
                if s.get(&self.0.key).is_some_and(|slot| slot.rig == Some(self.0.id) && slot.model.dragging()) {
                    s.remove(&self.0.key);
                }
            });
        }
    }
}

/// `on_change` where the next frame's can take its place, and the writer
/// that calls whichever is there.
fn newest<R: IntoWrite, F: Fn(f32, &mut Window, &mut App) -> R + 'static>(on_change: F) -> (Rc<dyn Any>, Writer) {
    let kept = Rc::new(Newest(RefCell::new(on_change)));
    let calls = kept.clone();
    (kept, Rc::new(move |v, window, cx| (calls.0.borrow())(v, window, cx).into_write()))
}

impl Rig {
    /// This frame's rig for the slider being painted: last frame's, with
    /// this frame's `layout` and `on_change`.
    fn painted<R: IntoWrite, F: Fn(f32, &mut Window, &mut App) -> R + 'static>(key: ElementId, commit: Commit, layout: Layout, on_change: F, window: &mut Window) -> Rc<Self> {
        window.with_global_id(RIG.into(), |id, window| {
            window.with_element_state(id, |last: Option<Painted>, _| {
                let painted = match last.filter(|p| p.0.key == key && p.0.commit == commit) {
                    Some(painted) => {
                        painted.0.layout.set(layout);
                        painted.0.replace(on_change);
                        painted
                    }
                    None => {
                        let (on_change, writer) = newest(on_change);
                        Painted(Rc::new(Rig { id: next_id(), key, commit, writer: RefCell::new(writer), on_change: RefCell::new(on_change), layout: Cell::new(layout), hitbox: RefCell::default() }))
                    }
                };
                (painted.0.clone(), painted)
            })
        })
    }

    fn replace<R: IntoWrite, F: Fn(f32, &mut Window, &mut App) -> R + 'static>(&self, on_change: F) {
        let kept = self.on_change.borrow().clone();
        if let Some(mut slot) = kept.downcast_ref::<Newest<F>>().and_then(|kept| kept.0.try_borrow_mut().ok()) {
            *slot = on_change;
            return;
        }
        // Another closure's type under the same key, or one still running.
        let (on_change, writer) = newest(on_change);
        self.on_change.replace(on_change);
        self.writer.replace(writer);
    }

    fn writer(&self) -> Writer {
        self.writer.borrow().clone()
    }

    fn value_at(&self, p: gpui::Point<gpui::Pixels>) -> f32 {
        let Layout { track, axis, bounds: b, .. } = self.layout.get();
        axis.value_at(track, (f32::from(p.x), f32::from(p.y)), (f32::from(b.origin.x), f32::from(b.origin.y)), (f32::from(b.size.width), f32::from(b.size.height)))
    }

    /// Whether the pointer is on the slider where it is visible (not under
    /// a menu or dialog drawn over it).
    fn hovered(&self, window: &Window) -> bool {
        self.hitbox.borrow().as_ref().is_some_and(|h| h.is_hovered(window))
    }

    /// Whether this slider is being dragged. A seek belongs to the slider
    /// it was pressed on.
    fn dragged(&self) -> bool {
        SLOTS.with(|s| s.borrow().get(&self.key).is_some_and(|slot| slot.model.dragging() && (self.commit == Commit::Live || slot.rig == Some(self.id))))
    }

    fn press(&self, p: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut App) {
        let Layout { view, subject, .. } = self.layout.get();
        press(&self.key, self.value_at(p), Presser { view: Some(view), rig: Some(self.id), subject }, (self.writer(), self.commit), window, cx);
    }

    /// Follows the pointer from this frame on.
    fn listen(self: Rc<Self>, window: &mut Window) {
        // Touch: GPUI offers every new finger as a touch drag before it can
        // become a tap or a scroll. A finger that lands on the track claims
        // it, so the slider jumps to it and follows it like a held mouse
        // button (no tap or scroll follows); fingers elsewhere tap and
        // scroll as usual.
        let rig = self.clone();
        window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            match e.phase {
                TouchPhase::Started if rig.hovered(window) && !window.default_prevented() => {
                    window.prevent_default();
                    cx.stop_propagation();
                    rig.press(e.start_position, window, cx);
                }
                TouchPhase::Moved if rig.dragged() => pointer_moved(&rig.key, rig.value_at(e.position), true, rig.writer(), window, cx),
                TouchPhase::Ended if rig.dragged() => release(&rig.key, rig.writer(), window, cx),
                // The system took the finger away: nobody let go.
                TouchPhase::Cancelled if rig.dragged() => match rig.commit {
                    Commit::Live => release(&rig.key, rig.writer(), window, cx),
                    Commit::OnRelease => abandon(&rig.key, window, cx),
                },
                _ => {}
            }
        });
        let rig = self.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && rig.hovered(window) {
                rig.press(e.position, window, cx);
            }
        });
        // Window-wide: the drag keeps following the pointer after it leaves
        // the track.
        let rig = self.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && rig.dragged() {
                pointer_moved(&rig.key, rig.value_at(e.position), e.pressed_button == Some(MouseButton::Left), rig.writer(), window, cx);
            }
        });
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && self.dragged() {
                release(&self.key, self.writer(), window, cx);
            }
        });
    }
}

fn bind_on<R: IntoWrite>(el: gpui::Stateful<gpui::Div>, key: ElementId, (track, axis): (Track, Axis), commit: Commit, subject: u64, on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static) -> gpui::Stateful<gpui::Div> {
    el.child(
        canvas(
            move |bounds, window, _| {
                let view = window.current_view();
                let rig = Rig::painted(key, commit, Layout { track, axis, bounds, view, subject }, on_change, window);
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                rig.hitbox.replace(Some(hitbox));
                rig
            },
            |_, rig, window, _| rig.listen(window),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-5;

    #[test]
    fn upright_sliders_run_bottom_to_top_in_either_direction() {
        let t = Track { start_inset: 6.0, end_inset: 6.0 };
        // A 120 px tall track at y = 40: value 0 at y = 154, 1 at y = 46.
        let at = |y: f32| Axis::Vertical.value_at(t, (0.0, y), (0.0, 40.0), (20.0, 120.0));
        assert!(at(154.0).abs() < EPS && (at(46.0) - 1.0).abs() < EPS && (at(100.0) - 0.5).abs() < EPS);
        assert_eq!((at(200.0), at(0.0)), (0.0, 1.0), "past either end clamps");
        let h = |rtl| Axis::Horizontal { rtl }.value_at(t, (46.0, 999.0), (40.0, 0.0), (120.0, 20.0));
        assert_eq!((h(false), h(true)), (0.0, 1.0), "horizontal keeps its reading direction");
    }

    #[test]
    fn pointer_maps_to_the_value_under_it_with_insets() {
        // A 300 px track at x = 100 whose handle centre runs 32 px … 292 px.
        let t = Track { start_inset: 32.0, end_inset: 8.0 };
        assert!((t.value_at(132.0, 100.0, 300.0, false)).abs() < EPS, "value 0 at the start inset");
        assert!((t.value_at(392.0, 100.0, 300.0, false) - 1.0).abs() < EPS, "value 1 at the end inset");
        assert!((t.value_at(262.0, 100.0, 300.0, false) - 0.5).abs() < EPS);
        assert_eq!(t.value_at(110.0, 100.0, 300.0, false), 0.0, "inside the start cap clamps to 0");
        assert_eq!(t.value_at(399.0, 100.0, 300.0, false), 1.0, "past the end clamps to 1");
        // Right to left: mirrored.
        assert!((t.value_at(368.0, 100.0, 300.0, true)).abs() < EPS);
        assert!((t.value_at(238.0, 100.0, 300.0, true) - 0.5).abs() < EPS);
        // Round trip: the handle is drawn exactly where the pointer is.
        for rtl in [false, true] {
            for i in 0..=100 {
                let v = i as f32 / 100.0;
                let x = t.position_of(v, 100.0, 300.0, rtl);
                assert!((t.value_at(x, 100.0, 300.0, rtl) - v).abs() < EPS, "round trip at {v} (rtl {rtl})");
            }
        }
        // No layout yet: no division by zero.
        assert_eq!(Track::EDGE_TO_EDGE.value_at(5.0, 0.0, 0.0, false), 1.0);
    }

    #[test]
    fn mapping_is_the_same_at_every_output_scale() {
        // The compositor delivers positions in device pixels; GPUI hands
        // bounds and pointer events to the slider in logical pixels (device
        // / scale). The same physical gesture must pick the same value at
        // 1x, 1.25x and 1.5x, with the track's padding scaled alike.
        let t = Track { start_inset: 32.0, end_inset: 8.0 };
        let (origin, width) = (1336.0_f32, 328.0_f32); // logical
        for frac in [0.0_f32, 0.1, 0.37, 0.5, 0.83, 1.0] {
            let logical_x = t.position_of(frac, origin, width, false);
            for scale in [1.0_f32, 1.25, 1.5] {
                let (dev_x, dev_origin, dev_width) = (logical_x * scale, origin * scale, width * scale);
                let v = t.value_at(dev_x / scale, dev_origin / scale, dev_width / scale, false);
                assert!((v - frac).abs() < 1e-4, "{frac} at scale {scale}: got {v}");
            }
        }
        // Half a device pixel of pointer jitter moves the value by less
        // than one displayed percent at every scale.
        for scale in [1.0_f32, 1.25, 1.5] {
            let a = t.value_at(1500.0, origin, width, false);
            let b = t.value_at(1500.0 + 0.5 / scale, origin, width, false);
            assert!((b - a).abs() < 0.01, "scale {scale}");
        }
    }

    /// A seek previews under the pointer and is sent once, on release, at
    /// the last position; the preview then holds until the player follows.
    #[test]
    fn a_seek_is_written_once_when_you_let_go() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut m = LiveValue::new(Commit::OnRelease);
        assert_eq!(m.press(0.2, t0), None, "pressing only previews");
        for (n, v) in [0.3, 0.45, 0.7].into_iter().enumerate() {
            assert_eq!(m.pointer_moved(v, true, ms(n as u64)), None);
            assert_eq!(m.shown(0.1, ms(n as u64)), v, "the preview follows the pointer");
        }
        assert_eq!(m.release(ms(10)), Some(0.7));
        assert_eq!(m.release(ms(11)), None, "once");
        assert_eq!(m.write_done(ms(12)), None);
        assert_eq!(m.shown(0.1, ms(20)), 0.7, "held while the player catches up");
        assert_eq!(m.shown(0.71, ms(12) + SETTLE), 0.71);
        assert_eq!(m.press(0.7, ms(2000)), None);
        assert_eq!(m.release(ms(2001)), Some(0.7), "the same spot again seeks again");
        // Where a lost release was meant is unknown: no seek, no preview.
        let mut m = LiveValue::new(Commit::OnRelease);
        m.press(0.5, t0);
        assert_eq!(m.pointer_moved(0.9, false, ms(5)), None);
        assert_eq!((m.shown(0.1, ms(5)), m.release(ms(6))), (0.1, None));
        assert_eq!(LiveValue::default().commit, Commit::Live, "every other slider writes all along");
    }

    #[test]
    fn echoes_are_ignored_while_dragging_and_settling() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut m = LiveValue::default();
        assert_eq!(m.shown(0.3, t0), 0.3, "idle: the owner's value");
        assert_eq!(m.press(0.6, t0), Some(0.6), "the press writes at once");
        assert_eq!(m.shown(0.3, ms(1)), 0.6, "a stale echo doesn't move the slider");
        m.pointer_moved(0.7, true, ms(10));
        assert_eq!(m.shown(0.6, ms(11)), 0.7, "the echo of the first write is ignored too");
        m.release(ms(20));
        assert!(m.holding(ms(21)), "released with writes outstanding: still held");
        assert_eq!(m.write_done(ms(100)), Some(0.7), "the newest value goes out next");
        assert_eq!(m.write_done(ms(200)), None);
        assert_eq!(m.shown(0.6, ms(200) + SETTLE / 2), 0.7, "settling after the last write");
        assert_eq!(m.hold_ends_in(ms(200)), Some(SETTLE));
        assert_eq!(m.shown(0.7, ms(200) + SETTLE), 0.7, "reconciled to the owner's value");
        assert_eq!(m.shown(0.25, ms(200) + SETTLE), 0.25, "a later change made elsewhere shows");
        assert!(m.finished(ms(200) + SETTLE));
    }

    #[test]
    fn bursts_keep_one_write_in_flight_and_the_last_value_wins() {
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        let mut written = vec![m.press(0.10, t0).unwrap()];
        for i in 1..=200 {
            assert_eq!(m.pointer_moved(0.10 + i as f32 * 0.004, true, t0), None, "a write is in flight");
        }
        m.release(t0);
        while let Some(v) = m.write_done(t0) {
            written.push(v);
        }
        assert_eq!(written.len(), 2, "200 pointer events: two writes");
        assert!((written[1] - 0.9).abs() < EPS, "the last position lands");
        // Unchanged positions write nothing; returning to the value in
        // flight cancels the pending one.
        let mut m = LiveValue::default();
        assert_eq!(m.press(0.5, t0), Some(0.5));
        assert_eq!(m.pointer_moved(0.6, true, t0), None);
        assert_eq!(m.pointer_moved(0.5, true, t0), None);
        assert_eq!(m.write_done(t0), None, "back where the write in flight goes: nothing more");
        assert_eq!(m.pointer_moved(0.5, true, t0), None, "same position: nothing to write");
        assert_eq!(m.pointer_moved(0.55, true, t0), Some(0.55));
    }

    /// The bar chip's brightness nudges on DDC/CI monitors (with or without
    /// a backlight): each step is a press and release, and its write ends
    /// only when the monitors answer. A display queue that holds 8 jobs
    /// and rejects the rest never fills, and the last step lands.
    #[test]
    fn nudges_never_fill_the_display_queue() {
        const QUEUE: usize = 8;
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        let (mut queued, mut rejected, mut landed) = (Vec::new(), 0, None);
        let mut submit = |v: f32, queued: &mut Vec<f32>| if queued.len() < QUEUE { queued.push(v) } else { rejected += 1 };
        // 40 notches far faster than the monitors answer.
        for i in 1..=40 {
            let step = 0.5 + i as f32 * 0.0125;
            if let Some(v) = m.press(step, t0) {
                submit(v, &mut queued);
            }
            m.release(t0);
            // A monitor answers the oldest job every tenth notch.
            if i % 10 == 0 && !queued.is_empty() {
                landed = Some(queued.remove(0));
                if let Some(v) = m.write_done(t0) {
                    submit(v, &mut queued);
                }
            }
            assert!(queued.len() <= 1, "one write in flight");
        }
        while !queued.is_empty() {
            landed = Some(queued.remove(0));
            if let Some(v) = m.write_done(t0) {
                submit(v, &mut queued);
            }
        }
        assert_eq!(rejected, 0, "the queue never rejected a step");
        assert!((landed.unwrap() - 1.0).abs() < EPS, "the last notch lands");
    }

    /// A Studio setting slider ([`next_frame`]): each write completes when
    /// the window draws its next frame. A 1000 Hz mouse sends ~16 pointer
    /// events a 60 Hz frame; each used to copy, compare, serialise and
    /// mirror the whole config (and resize the bar) on its own. Now at most
    /// one value a frame is applied, the knob is under the pointer the whole
    /// time, and the exact final position is applied after the release.
    #[test]
    fn frame_writes_apply_at_most_one_value_a_frame_and_the_last_lands() {
        const FRAME_US: u64 = 16_667; // 60 Hz
        const POINTER_US: u64 = 1_000; // 1000 Hz mouse
        const DRAG_US: u64 = 600_000;
        let t0 = Instant::now();
        let at = |us: u64| t0 + Duration::from_micros(us);
        let pointer = |us: u64| (0.1 + 0.8 * us as f32 / DRAG_US as f32).min(0.9) + if us == DRAG_US { 0.0123 } else { 0.0 };
        let mut m = LiveValue::default();
        let mut applied: Vec<(u64, f32)> = Vec::new();
        let mut in_flight = false;
        let mut events = 0;
        for us in 0..=DRAG_US + FRAME_US * 3 {
            // A frame boundary completes the write in flight.
            if us % FRAME_US == 0 && in_flight {
                in_flight = false;
                if let Some(v) = m.write_done(at(us)) {
                    applied.push((us / FRAME_US, v));
                    in_flight = true;
                }
            }
            if us % POINTER_US == 0 && us <= DRAG_US {
                events += 1;
                let w = if us == 0 { m.press(pointer(us), at(us)) } else { m.pointer_moved(pointer(us), true, at(us)) };
                if let Some(v) = w {
                    assert!(!in_flight, "one write per frame");
                    applied.push((us / FRAME_US, v));
                    in_flight = true;
                }
                assert_eq!(m.shown(0.0, at(us)), pointer(us), "the knob follows the pointer at once");
            }
            if us == DRAG_US {
                m.release(at(us));
            }
        }
        let frames = DRAG_US / FRAME_US + 1;
        assert!(applied.len() as u64 <= frames + 1, "{} values applied for {events} pointer events over {frames} frames", applied.len());
        for pair in applied.windows(2) {
            assert!(pair[1].0 > pair[0].0, "never two values in one frame: {pair:?}");
        }
        assert_eq!(applied.last().map(|a| a.1), Some(pointer(DRAG_US)), "the exact final value is applied");
    }

    #[test]
    fn a_lost_write_doesnt_freeze_the_slider() {
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        m.press(0.4, t0);
        m.release(t0);
        assert!(m.holding(t0 + WRITE_TIMEOUT / 2));
        assert!(!m.holding(t0 + WRITE_TIMEOUT + SETTLE), "never answered: the owner's value again");
        assert_eq!(m.press(0.8, t0 + WRITE_TIMEOUT + SETTLE), Some(0.8), "and the next drag writes");
    }

    #[test]
    fn notches_behind_a_slow_write_still_add_up() {
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        let notch = |m: &mut LiveValue, now: Instant| {
            let from = m.target(now).unwrap_or(0.5);
            let sent = m.press(from + 0.05, now);
            m.release(now);
            sent
        };
        assert_eq!(notch(&mut m, t0), Some(0.55));
        assert_eq!(notch(&mut m, t0 + Duration::from_millis(100)), None, "0.6 waits behind 0.55");
        // The first write is still out after WRITE_TIMEOUT: the hold ends,
        // but 0.6 is still the level the next notch steps from.
        let late = t0 + WRITE_TIMEOUT + SETTLE;
        assert!(!m.holding(late));
        let third = notch(&mut m, late).expect("written");
        assert!((third - 0.65).abs() < 1e-6, "{third}");
        // An owner that never answers still lets go in the end.
        let mut m = LiveValue::default();
        notch(&mut m, t0);
        notch(&mut m, t0);
        assert_eq!(m.target(t0 + 2 * WRITE_TIMEOUT), None);
        assert!(m.idle(t0 + 2 * WRITE_TIMEOUT), "and its state can go");
    }

    #[test]
    fn a_late_answer_never_settles_the_write_that_replaced_it() {
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        assert_eq!(m.press(0.4, t0), Some(0.4));
        m.release(t0);
        let a = m.latest_write();
        // A never answers in time: C goes out in its place.
        let late = t0 + WRITE_TIMEOUT + SETTLE;
        assert_eq!(m.press(0.6, late), Some(0.6));
        m.release(late);
        let c = m.latest_write();
        assert_ne!(a, c);
        // A answers now: C is still in flight, so the next notch waits.
        assert_eq!(m.answered(a, late), None);
        assert_eq!(m.press(0.65, late), None, "waits behind C");
        // C's own answer sends it.
        assert_eq!(m.answered(c, late), Some(0.65));
    }

    #[test]
    fn a_released_value_is_looked_at_again_until_it_can_go() {
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        m.press(0.55, t0);
        assert_eq!(m.reconcile_in(t0), None, "dragging");
        m.release(t0);
        // Never answered: the hold ends at the write timeout, not before.
        assert_eq!(m.reconcile_in(t0), Some(WRITE_TIMEOUT));
        m.press(0.6, t0);
        m.release(t0);
        // Past it, 0.6 is still queued until twice the timeout.
        let late = t0 + WRITE_TIMEOUT + SETTLE;
        assert_eq!(m.reconcile_in(late), Some(2 * WRITE_TIMEOUT - (WRITE_TIMEOUT + SETTLE)));
        assert_eq!(m.reconcile_in(t0 + 2 * WRITE_TIMEOUT), Some(Duration::ZERO), "idle: drop it now");
    }

    #[test]
    fn a_queued_step_survives_the_cleanup_another_slider_press_runs() {
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        m.press(0.55, t0);
        m.release(t0);
        m.press(0.6, t0);
        m.release(t0);
        // Past WRITE_TIMEOUT the hold has ended, but 0.6 is still queued:
        // the slot is kept when another slider's press drops finished ones.
        let late = t0 + WRITE_TIMEOUT + SETTLE;
        assert!(!m.holding(late));
        assert!(m.finished(late), "the readout shows the owner's value again");
        assert!(!m.idle(late));
        assert_eq!(m.target(late), Some(0.6));
    }

    #[test]
    fn capture_follows_the_pointer_outside_the_track_until_release() {
        let t = Track { start_inset: 32.0, end_inset: 8.0 };
        let (origin, width) = (100.0, 300.0);
        let t0 = Instant::now();
        let mut m = LiveValue::default();
        // Moves before a press do nothing.
        assert_eq!(m.pointer_moved(0.5, true, t0), None);
        assert!(!m.dragging());
        m.press(t.value_at(262.0, origin, width, false), t0);
        m.write_done(t0);
        // The pointer leaves the thin track (its height doesn't matter) and
        // goes past its end: the drag continues, clamped.
        assert_eq!(m.pointer_moved(t.value_at(600.0, origin, width, false), true, t0), Some(1.0));
        m.write_done(t0);
        assert_eq!(m.pointer_moved(t.value_at(-50.0, origin, width, false), true, t0), Some(0.0));
        assert!(m.dragging());
        // A move without the button (a release delivered elsewhere) ends it.
        assert_eq!(m.pointer_moved(0.7, false, t0), None);
        assert!(!m.dragging());
        assert_eq!(m.pointer_moved(0.7, true, t0), None, "no longer captured");
    }

    /// A slow sound server: each write takes `LATENCY` to apply, and its
    /// change event reaches the shell `ECHO` later still. The pointer drags
    /// up, then back down (the reported back-and-forth). The fill must sit
    /// under the pointer the whole time (never pulled back by a stale echo,
    /// never a step behind), at most one write may be in flight, and the
    /// last position must reach the server.
    #[test]
    fn a_slow_server_never_pulls_the_slider_back() {
        const LATENCY: u64 = 90;
        const ECHO: u64 = 140;
        const POINTER_EVERY: u64 = 4; // 250 Hz mouse
        const STEPS: u64 = 150;
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut m = LiveValue::default();
        let mut server = 0.2_f32; // what the shell last heard
        let mut applying: Option<(f32, u64)> = None; // value, done at
        let mut echoes: Vec<(f32, u64)> = Vec::new(); // value, arrives at
        let mut writes = 0;
        // Up to 0.8 over the first half, back down to 0.35.
        let target = |step: u64| {
            let half = STEPS / 2;
            if step <= half { 0.2 + 0.6 * step as f32 / half as f32 } else { 0.8 - 0.45 * (step - half) as f32 / half as f32 }
        };
        let mut pointer = target(0);
        let end = STEPS * POINTER_EVERY;
        for now in 0..end + 2000 {
            // Server progress.
            if let Some((v, done)) = applying
                && now >= done
            {
                echoes.push((v, now + ECHO));
                applying = m.write_done(at(now)).map(|next| (next, now + LATENCY));
            }
            echoes.retain(|&(v, t)| {
                if now >= t {
                    server = v;
                    false
                } else {
                    true
                }
            });
            // Pointer.
            if now % POINTER_EVERY == 0 && now <= end {
                let step = now / POINTER_EVERY;
                pointer = target(step);
                let w = if step == 0 { m.press(pointer, at(now)) } else { m.pointer_moved(pointer, true, at(now)) };
                if let Some(v) = w {
                    assert!(applying.is_none(), "one write in flight");
                    applying = Some((v, now + LATENCY));
                    writes += 1;
                }
            }
            if now == end {
                m.release(at(now));
            }
            let drawn = m.shown(server, at(now));
            if now <= end {
                assert!((drawn - pointer).abs() < EPS, "drawn {drawn} but the pointer is at {pointer} ({now} ms; server says {server})");
            }
        }
        assert!(writes < STEPS / 4, "{writes} writes for {STEPS} pointer events: coalesced");
        assert!((server - target(STEPS)).abs() < EPS, "the last position reached the server");
        assert!((m.shown(server, at(end + 2000)) - target(STEPS)).abs() < EPS, "and is drawn after reconciling");
        assert!(m.finished(at(end + 2000)));
    }
}
