//! Whether someone is looking at a game, and the clock that follows it.
//!
//! An open panel counts as playing. A sidebar card and a desktop widget are
//! always in sight, so there only play counts: each key or click extends it
//! by [`IDLE`], and letting go of the keyboard ends it. The clock knows that
//! end itself, so whatever reads it late (a save, a command) counts no more,
//! and one task per game stops it then, whether anything draws the game or
//! not. Nothing waits while the clock stands or an open panel keeps it going.

use std::time::{Duration, Instant};

use gpui::{App, Context, EntityId, Task};

use super::clock::PlayClock;
use super::save_io::{self, Persist};

/// Without a key or a click on a card for this long, its clock stops (you
/// looked away, or a window covers it).
pub const IDLE: Duration = Duration::from_secs(90);

#[derive(Debug, Default)]
pub struct Attention {
    pub panel_open: bool,
    until: Option<Instant>,
    /// The view that was played on last.
    on: Option<EntityId>,
    /// Looks again when play ends unless something extends it. There only
    /// while the clock runs toward an end.
    alarm: Option<Task<()>>,
}

impl Attention {
    pub fn touched(&mut self, view: EntityId, now: Instant) {
        (self.until, self.on) = (Some(now + IDLE), Some(view));
    }

    /// Play on `view` ended; whether it was going on there. Another card may
    /// have taken over meanwhile.
    pub fn left(&mut self, view: EntityId) -> bool {
        self.on == Some(view) && self.until.take().is_some()
    }

    /// Whether someone is playing.
    fn playing(&mut self, now: Instant) -> bool {
        self.until.take_if(|t| *t <= now);
        self.panel_open || self.until.is_some()
    }

    /// When play ends without another key or click (`None`: an open panel
    /// keeps it going).
    fn ends(&self) -> Option<Instant> {
        self.until.filter(|_| !self.panel_open)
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
pub fn sync<T: Played>(this: &mut T, cx: &mut Context<T>) -> bool {
    let was = this.clock().running();
    follow(this, Instant::now());
    arm(this, cx);
    let runs = this.clock().running();
    if runs != was {
        // The bar item ticks, or stops ticking.
        cx.notify();
    }
    was && !runs
}

/// The clock runs while a game under way is played on an unlocked screen.
fn follow<T: Played>(this: &mut T, now: Instant) {
    let under_way = this.under_way() && !crate::lock::is_locked();
    let (attention, clock) = this.watch();
    if attention.playing(now) && under_way { clock.run(attention.ends(), now) } else { clock.pause(now) }
}

/// Makes sure one task looks again when the clock's run ends, and none does
/// if it has no end. Play that was extended meanwhile arms it anew then,
/// rather than at every key.
fn arm<T: Played>(this: &mut T, cx: &mut Context<T>) {
    let (attention, clock) = this.watch();
    let Some(at) = clock.ends() else {
        attention.alarm = None;
        return;
    };
    attention.alarm.get_or_insert_with(|| {
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
            let _ = weak.update(cx, |m, cx| {
                m.watch().0.alarm = None;
                resync(m, cx);
            });
        })
    });
}

/// [`sync`], saving the time played when the clock stops.
pub fn resync<T: Played>(this: &mut T, cx: &mut Context<T>) {
    if sync(this, cx) {
        save_io::changed(this, cx);
    }
}

/// Nobody plays any more (the model is about to go): the clock and its task
/// stop. Play that had ended before counts up to its end.
pub fn stop<T: Played>(this: &mut T, cx: &mut Context<T>) {
    *this.watch().0 = Attention::default();
    resync(this, cx);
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

/// A key or a click on the card `view`.
pub fn touched<T: Played>(this: &mut T, view: EntityId, cx: &mut Context<T>) {
    this.watch().0.touched(view, Instant::now());
    resync(this, cx);
}

/// The desktop widget `view` let go of the keyboard.
pub fn left<T: Played>(this: &mut T, view: EntityId, cx: &mut Context<T>) {
    if this.watch().0.left(view) {
        resync(this, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game under way, with no save behind it.
    #[derive(Default)]
    struct Fake {
        attention: Attention,
        clock: PlayClock,
        saver: save_io::Saver,
    }

    impl Persist for Fake {
        fn saver(&mut self) -> &mut save_io::Saver {
            &mut self.saver
        }
        fn snapshot(&self) -> Vec<u8> {
            Vec::new()
        }
        fn file(&self) -> std::path::PathBuf {
            std::path::PathBuf::new()
        }
    }

    impl Played for Fake {
        const ID: &'static str = "fake";
        fn watch(&mut self) -> (&mut Attention, &mut PlayClock) {
            (&mut self.attention, &mut self.clock)
        }
        fn clock(&self) -> &PlayClock {
            &self.clock
        }
        fn shows_clock(&self) -> bool {
            false
        }
        fn loaded(&self) -> bool {
            true
        }
        fn ensure_loaded(&mut self, _: &mut Context<Self>) {}
        fn under_way(&self) -> bool {
            true
        }
    }

    fn card() -> EntityId {
        EntityId::from(1)
    }

    /// With the timer hidden nothing draws while nobody plays, so the next
    /// click may be the first to notice that play had ended.
    #[test]
    fn an_hour_away_is_no_playing_time_though_a_click_is_what_ends_it() {
        let (t, away) = (Instant::now(), Duration::from_secs(3600));
        let mut g = Fake::default();
        let touched_at = |g: &mut Fake, now| {
            g.attention.touched(card(), now);
            follow(g, now);
        };
        touched_at(&mut g, t);
        assert!(g.clock.running());
        touched_at(&mut g, t + IDLE / 2);
        touched_at(&mut g, t + away);
        assert!(g.clock.running(), "playing again");
        let played = IDLE / 2 + IDLE;
        assert_eq!(Duration::from_millis(g.clock.elapsed_ms(t + away)), played);
        assert_eq!(Duration::from_millis(g.clock.elapsed_ms(t + away + IDLE / 3)), played + IDLE / 3);
    }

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
        assert!(!a.playing(t));
        a.touched(card(), t);
        assert_eq!((a.playing(t + IDLE / 2), a.ends()), (true, Some(t + IDLE)));
        assert_eq!((a.playing(t + IDLE * 3), a.ends()), (false, None));
        a.touched(card(), t);
        assert!(!a.left(EntityId::from(2)) && a.playing(t), "the widget it was played on before lost the keyboard");
        assert!(a.left(card()) && !a.left(card()));
        a.panel_open = true;
        a.touched(card(), t);
        assert_eq!((a.playing(t), a.ends()), (true, None), "the open panel keeps it going");
        assert!(a.playing(t + IDLE * 3));
    }

    use super::super::mines::model::Mines;
    use super::super::slide::model::Slide;
    use super::super::sudoku::model::Sudoku;
    use super::super::{Game, Models, model, stop as let_go};
    use gpui::{AsyncApp, Entity};

    /// A click on a card `ago`.
    fn clicked<T: Played>(m: &mut T, ago: Duration, cx: &mut Context<T>) {
        let then = Instant::now() - ago;
        m.watch().0.touched(card(), then);
        follow(m, then);
        arm(m, cx);
    }

    async fn until<T: Played>(m: &Entity<T>, cx: &AsyncApp, what: &str, is: impl Fn(&T) -> bool) {
        let since = Instant::now();
        while !m.read_with(cx, |m, _| is(m)) {
            assert!(since.elapsed() < Duration::from_secs(20), "waited for {what}");
            cx.background_executor().timer(Duration::from_millis(5)).await;
        }
    }

    /// Time played, however late one asks.
    fn played(clock: &PlayClock) -> Duration {
        Duration::from_millis(clock.elapsed_ms(Instant::now() + IDLE * 40))
    }

    /// Games under way that no view shows.
    async fn games(cx: &AsyncApp) -> (Entity<Slide>, Entity<Mines>, Entity<Sudoku>) {
        let (slide, mines, sudoku) = cx.update(|cx| (model::<Slide>(cx), model::<Mines>(cx), model::<Sudoku>(cx)));
        cx.update(|cx| {
            slide.update(cx, |m, cx| {
                m.new_game(Some(4), Some(1), cx);
                assert!((0..16).any(|c| m.tap(c, cx)));
            });
            mines.update(cx, |m, cx| {
                m.settings.no_guess = false;
                m.new_game(None, Some(1), cx);
                assert!(m.open(0, cx));
            });
        });
        until(&sudoku, cx, "a puzzle", Played::under_way).await;
        (slide, mines, sudoku)
    }

    /// The sidebar closed on a card just played, with the timer off: only
    /// the clock's own task is there to stop it, and then nothing is.
    #[test]
    fn a_game_nothing_draws_stops_its_clock_where_play_ended() {
        async fn runs_out<T: Played>(m: &Entity<T>, cx: &AsyncApp) {
            m.update(&mut cx.clone(), |m, cx| {
                clicked(m, IDLE - Duration::from_millis(40), cx);
                assert!(m.clock().running() && m.watch().0.alarm.is_some());
            });
            until(m, cx, "the clock to stop", |m| !m.clock().running()).await;
            m.update(&mut cx.clone(), |m, _| {
                assert_eq!(played(m.clock()), IDLE);
                assert!(m.watch().0.alarm.is_none(), "nothing waits any more");
                assert!(m.saver().dirty(), "it is saved");
            });
        }
        super::super::testing::in_shell(async |cx| {
            let (slide, mines, sudoku) = games(&cx).await;
            cx.update(|cx| slide.update(cx, |m, _| m.settings.timer = false));
            runs_out(&slide, &cx).await;
            runs_out(&mines, &cx).await;
            runs_out(&sudoku, &cx).await;
        });
    }

    /// Each click extends play; the task looks again rather than once per
    /// click, and goes when play is left or the panel opens.
    #[test]
    fn a_later_click_moves_the_end() {
        super::super::testing::in_shell(async |cx| {
            let (slide, ..) = games(&cx).await;
            slide.update(&mut cx.clone(), |m, cx| {
                clicked(m, IDLE - Duration::from_millis(40), cx);
                touched(m, card(), cx);
            });
            cx.background_executor().timer(Duration::from_millis(120)).await;
            slide.update(&mut cx.clone(), |m, cx| {
                assert!(m.clock().running() && m.watch().0.alarm.is_some());
                m.watch().0.panel_open = true;
                resync(m, cx);
                assert!(m.clock().running() && m.watch().0.alarm.is_none(), "the open panel has no end");
                m.watch().0.panel_open = false;
                left(m, card(), cx);
                assert!(!m.clock().running() && m.watch().0.alarm.is_none());
            });
        });
    }

    /// Whoever asks before the task has run (a save, a command, the plugin
    /// switched off) gets the time played, not the hour since.
    #[test]
    fn letting_a_game_go_saves_no_time_away() {
        fn goes<T: Played + Game>(m: &Entity<T>, cx: &mut App) {
            m.update(cx, |m, cx| {
                clicked(m, IDLE * 40, cx);
                assert_eq!(played(m.clock()), IDLE, "a status or a save meanwhile");
            });
            let_go::<T>(cx);
            m.update(cx, |m, _| {
                assert!(!m.clock().running() && m.watch().0.alarm.is_none());
                assert_eq!(played(m.clock()), IDLE);
            });
        }
        super::super::testing::in_shell(async |cx| {
            let (slide, mines, sudoku) = games(&cx).await;
            cx.update(|cx| {
                goes(&slide, cx);
                goes(&mines, cx);
                assert!(cx.global::<Models>().locks.is_some());
                goes(&sudoku, cx);
                assert!(cx.global::<Models>().locks.is_none(), "nothing listens for locks with no game left");
            });
        });
    }

    /// An open panel keeps its clock going, but not behind a locked screen.
    #[test]
    fn a_locked_screen_stops_the_clock_of_an_open_panel() {
        async fn away<T: Played>(m: &Entity<T>, cx: &AsyncApp, play: impl FnOnce(&mut T, &mut Context<T>)) {
            m.update(&mut cx.clone(), |m, cx| {
                m.watch().0.panel_open = true;
                resync(m, cx);
                assert!(m.clock().running());
            });
            crate::lock::testing::pretend(true);
            until(m, cx, "the lock to stop the clock", |m| !m.clock().running()).await;
            let before = m.read_with(cx, |m, _| played(m.clock()));
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let back = Instant::now();
            crate::lock::testing::pretend(false);
            until(m, cx, "the clock to go on", |m| m.clock().running()).await;
            m.update(&mut cx.clone(), |m, cx| {
                play(m, cx);
                let now = Duration::from_millis(m.clock().elapsed_ms(Instant::now()));
                assert!(now >= before && now <= before + back.elapsed(), "{before:?} before, {now:?} now");
            });
        }
        super::super::testing::in_shell(async |cx| {
            let (slide, mines, sudoku) = games(&cx).await;
            away(&slide, &cx, |m, cx| assert!(m.undo(cx) || (0..16).any(|c| m.tap(c, cx)))).await;
            away(&mines, &cx, |m, cx| assert!((0..64).any(|c| m.mark(c, cx)))).await;
            away(&sudoku, &cx, |m, cx| assert!(m.digit(5, true, cx))).await;
        });
    }
}
