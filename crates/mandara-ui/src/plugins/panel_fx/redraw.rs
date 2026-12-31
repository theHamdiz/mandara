//! Per-view redraw deadlines. Replaced timers cannot invalidate a newer frame.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, EntityId, Window};
use smallvec::SmallVec;

/// Nearby deadlines share the earlier redraw.
const SLACK: Duration = Duration::from_millis(4);

#[derive(Default)]
struct Pending(HashMap<EntityId, Instant>);

impl Pending {
    fn schedule(&mut self, view: EntityId, due: Instant) -> bool {
        if self.0.get(&view).is_some_and(|existing| *existing <= due + SLACK) {
            return false;
        }
        self.0.insert(view, due);
        true
    }

    fn fired(&mut self, view: EntityId, due: Instant) -> bool {
        if self.0.get(&view) != Some(&due) {
            return false;
        }
        self.0.remove(&view);
        true
    }
}

thread_local! { static PENDING: RefCell<Pending> = RefCell::default(); }

/// Schedule from a visible render. Earlier pending deadlines win; after
/// hiding, the last timer expires without scheduling another one.
pub fn redraw_in(delay: Duration, window: &mut Window, cx: &mut App) {
    let view = window.current_view();
    let due = Instant::now() + delay;
    if !PENDING.with(|pending| pending.borrow_mut().schedule(view, due)) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(delay).await;
        if PENDING.with(|pending| pending.borrow_mut().fired(view, due)) {
            cx.update(|cx| cx.notify(view));
        }
    }).detach();
}

/// The rate of small, long-lived motion, such as drifting weather. It reads smoothly at about 30 fps.
pub const BEAT: Duration = Duration::from_millis(33);

/// Views waiting at once without an allocation.
const WAITING_INLINE: usize = 8;

/// The views waiting for the next beat. One timer wakes them all.
#[derive(Default)]
struct Waiting(SmallVec<[EntityId; WAITING_INLINE]>);

impl Waiting {
    /// Adds `view`; whether it is the first, which sets the timer.
    fn join(&mut self, view: EntityId) -> bool {
        let first = self.0.is_empty();
        if !self.0.contains(&view) {
            self.0.push(view);
        }
        first
    }
}

thread_local! { static WAITING: RefCell<Waiting> = RefCell::default(); }

/// Redraws this view on the next [`BEAT`]. Every view waiting for it is
/// woken together, so cards moving side by side share one frame instead of
/// each asking for its own. Schedule from a visible render: nothing waits
/// once no view asks.
pub fn redraw_on_beat(window: &mut Window, cx: &mut App) {
    let view = window.current_view();
    if !WAITING.with(|waiting| waiting.borrow_mut().join(view)) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(BEAT).await;
        let views = WAITING.with(|waiting| waiting.take()).0;
        cx.update(|cx| {
            for view in views {
                cx.notify(view);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_waiting_for_a_beat_share_one_timer() {
        let mut waiting = Waiting::default();
        let (a, b) = (EntityId::from(1), EntityId::from(2));
        assert!(waiting.join(a), "the first sets the timer");
        assert!(!waiting.join(b));
        assert!(!waiting.join(a), "asking twice in one frame waits once");
        let woken = std::mem::take(&mut waiting).0;
        assert_eq!(woken.as_slice(), [a, b]);
        assert!(!woken.spilled(), "without an allocation");
        assert!(waiting.join(b), "the next frame sets its own");
    }

    #[test]
    fn a_superseded_deadline_cannot_redraw_or_remove_its_replacement() {
        let mut pending = Pending::default();
        let view = EntityId::from(1);
        let now = Instant::now();
        let slow = now + SLACK * 20;
        let fast = now + SLACK;
        assert!(pending.schedule(view, slow));
        assert!(pending.schedule(view, fast));
        assert!(!pending.fired(view, slow));
        assert_eq!(pending.0.get(&view), Some(&fast));
        assert!(pending.fired(view, fast));
        assert!(!pending.fired(view, slow));
        assert!(pending.0.is_empty());
    }

    #[test]
    fn a_new_deadline_survives_an_old_timer_from_the_previous_frame() {
        let mut pending = Pending::default();
        let view = EntityId::from(1);
        let other = EntityId::from(2);
        let now = Instant::now();
        let old = now + SLACK;
        let next = now + SLACK * 4;
        assert!(pending.schedule(view, old));
        assert!(!pending.schedule(view, next));
        assert!(pending.schedule(other, next));
        assert!(pending.fired(view, old));
        assert!(pending.schedule(view, next));
        assert!(!pending.fired(view, old));
        assert!(pending.fired(view, next));
        assert!(pending.fired(other, next));
    }
}
