//! Whether someone is looking at a game, and the clock that follows it.
//!
//! An open panel counts as playing. A sidebar card and a desktop widget are
//! always in sight, so there only play counts: each key or click extends it
//! by [`IDLE`], and letting go of the keyboard ends it.

use std::time::{Duration, Instant};

use gpui::{App, Context};

use super::clock::PlayClock;
use super::save_io::{self, Persist};

/// Without a key or a click on a card for this long, its clock stops (you
/// looked away, or a window covers it).
pub const IDLE: Duration = Duration::from_secs(90);

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Attention {
    pub panel_open: bool,
    until: Option<Instant>,
}

impl Attention {
    pub fn touched(&mut self, now: Instant) {
        self.until = Some(now + IDLE);
    }

    /// Play on a card ended; whether it was going on.
    pub fn left(&mut self) -> bool {
        self.until.take().is_some()
    }

    /// Whether someone is playing, and when play that just went idle ended.
    fn check(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let ended = self.until.take_if(|t| *t <= now).filter(|_| !self.panel_open);
        (self.panel_open || self.until.is_some(), ended)
    }
}

/// A saved game with a play clock.
pub trait Played: Persist {
    /// The plugin whose panel shows the game.
    const ID: &'static str;
    fn watch(&mut self) -> (&mut Attention, &mut PlayClock);
    fn clock(&self) -> &PlayClock;
    /// The clock is on show (the timer isn't switched off).
    fn shows_clock(&self) -> bool;
    fn loaded(&self) -> bool;
    /// Reads the save, once, when something first shows the game.
    fn ensure_loaded(&mut self, cx: &mut Context<Self>);
    /// A game is under way (started, not finished, not being dealt).
    fn under_way(&self) -> bool;
    /// The panel opened or closed.
    fn panel(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            self.ensure_loaded(cx);
        }
    }
}

/// Runs or stops the clock; whether it stopped now.
pub fn sync<T: Played>(this: &mut T) -> bool {
    let now = Instant::now();
    let under_way = this.under_way() && !crate::lock::is_locked();
    let (attention, clock) = this.watch();
    let was = clock.running();
    let (playing, ended) = attention.check(now);
    if let Some(at) = ended.filter(|_| was) {
        clock.pause(at);
    }
    clock.set(under_way && playing, now);
    was && !clock.running()
}

/// [`sync`], saving the time played when the clock stops.
pub fn resync<T: Played>(this: &mut T, cx: &mut Context<T>) {
    if sync(this) {
        save_io::changed(this, cx);
        cx.notify();
    }
}

/// Follows the panel (dropped down or floating) opening and closing. The
/// panel may be what creates the model, so it is looked at once at first.
pub fn follow_panel<T: Played>(cx: &mut Context<T>) {
    cx.observe(&crate::state::shell(cx), |m: &mut T, _, cx| look_at_panel(m, cx)).detach();
    let model = cx.weak_entity();
    cx.defer(move |cx| {
        let _ = model.update(cx, look_at_panel);
    });
}

/// Whether the panel of plugin `id` is open, dropped down or floating.
pub fn panel_open(id: &str, cx: &App) -> bool {
    crate::state::shell(cx).read(cx).panel.as_deref() == Some(id) || crate::floating::live_ids(cx).iter().any(|p| p == id)
}

/// Whether a panel's view has taken the keyboard since the panel opened. A
/// closed panel isn't drawn again until it opens, so its view can't notice
/// by drawing that it closed: the shell's state tells it.
#[derive(Debug, Default)]
pub struct Opening(bool);

impl Opening {
    /// The view draws while its panel is or isn't `open` (a closing one
    /// still draws its last frames): whether it has just opened.
    pub fn drawn(&mut self, open: bool) -> bool {
        open && !std::mem::replace(&mut self.0, true)
    }

    /// The shell's state changed: whether the panel has just closed.
    pub fn followed(&mut self, open: bool) -> bool {
        !open && std::mem::take(&mut self.0)
    }
}

fn look_at_panel<T: Played>(m: &mut T, cx: &mut Context<T>) {
    let open = panel_open(T::ID, cx);
    if m.watch().0.panel_open != open {
        m.watch().0.panel_open = open;
        m.panel(open, cx);
        resync(m, cx);
        cx.notify();
    }
}

/// A key or a click on a card.
pub fn touched<T: Played>(this: &mut T, cx: &mut Context<T>) {
    this.watch().0.touched(Instant::now());
    resync(this, cx);
}

/// The desktop widget let go of the keyboard.
pub fn left<T: Played>(this: &mut T, cx: &mut Context<T>) {
    if this.watch().0.left() {
        resync(this, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A panel takes the keyboard each time it opens, though it draws
    /// nothing between closing and opening again.
    #[test]
    fn a_panel_opened_again_takes_the_keyboard_again() {
        let mut o = Opening::default();
        assert!(!o.followed(false), "it was never open");
        assert!(o.drawn(true) && !o.drawn(true), "once per opening");
        assert!(!o.followed(true), "something else in the shell changed");
        assert!(o.followed(false) && !o.followed(false), "closed, noticed without a frame");
        assert!(!o.drawn(false), "its last frames as it closes");
        assert!(o.drawn(true), "open again");
    }

    #[test]
    fn a_card_is_played_until_it_goes_idle_and_a_panel_while_it_is_open() {
        let t = Instant::now();
        let mut a = Attention::default();
        assert_eq!(a.check(t), (false, None));
        a.touched(t);
        assert_eq!(a.check(t + IDLE / 2), (true, None));
        assert_eq!(a.check(t + IDLE * 3), (false, Some(t + IDLE)), "the clock stops when play did, not when it was noticed");
        assert_eq!(a.check(t + IDLE * 4), (false, None));
        a.touched(t);
        assert!(a.left() && !a.left());
        a.panel_open = true;
        a.touched(t);
        assert_eq!(a.check(t + IDLE * 3), (true, None), "the open panel keeps it going");
    }
}
