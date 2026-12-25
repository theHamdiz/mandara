//! The shell's number slide: one board shared by the panel, the sidebar
//! card and the desktop widget, its records per size, settings, play clock
//! and saving. The save is read when a view first shows the game.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{App, AppContext as _, Context, Entity};

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::save_io::{self, Persist, Saver};
use super::super::tiles::board::Dir;
use super::board::{DEFAULT_SIDE, Game, MAX_SIDE, SIZES, Stats, clamp_side, size_index};
use super::save::{self, Loaded};

/// Plugin id (`[plugins.settings.number-slide]`).
pub const ID: &str = "number-slide";
const FILE: &str = "number-slide.json";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Board side for new games (3–8).
    pub side: u8,
    /// Tiles glide (off, or reduced motion: they jump).
    pub animations: bool,
    pub undo: bool,
    /// Tint the tiles that are where they belong.
    pub mark_placed: bool,
    pub timer: bool,
    pub accent: Accent,
    /// The bar item shows the clock while a game is on.
    pub bar_time: bool,
}

impl Settings {
    pub fn of(cfg: &mandara_config::ShellConfig) -> Self {
        let s = &cfg.plugins;
        let flag = |key: &str, default: bool| s.setting(ID, key, default);
        Self {
            side: clamp_side(s.setting(ID, "size", u32::from(DEFAULT_SIDE)).min(u32::from(MAX_SIDE)) as u8),
            animations: flag("animations", true),
            undo: flag("undo", true),
            mark_placed: flag("mark_placed", true),
            timer: flag("timer", true),
            accent: Accent::parse(&s.setting::<String>(ID, "accent", String::new())),
            bar_time: flag("bar_time", false),
        }
    }
}

/// Whether the board on show is dealt anew for changed settings: an
/// untouched one follows a new size at once. One in play keeps its size
/// until the next one, and so does one whose size was picked in the game
/// while something else changes.
fn follows(was: &Settings, next: &Settings, g: &Game) -> bool {
    was.side != next.side && g.moves == 0 && !g.won && g.side != next.side
}

/// Whether a saved board was dealt before the size setting changed, and
/// nobody has touched it since or picked its size.
fn outdated(now: &Settings, g: &Game) -> bool {
    g.moves == 0 && !g.won && !g.picked && g.side != now.side
}

pub struct Slide {
    pub loaded: bool,
    loading: bool,
    pub game: Option<Game>,
    pub stats: [Stats; SIZES],
    pub clock: PlayClock,
    attention: Attention,
    /// Bumped when the board changes other than by a move (a new game, a
    /// load): views put the tiles there instead of gliding them.
    pub epoch: u64,
    /// This win was the size's fastest.
    pub new_best: bool,
    pub settings: Settings,
    saver: Saver,
}

impl Persist for Slide {
    fn saver(&mut self) -> &mut Saver {
        &mut self.saver
    }

    fn snapshot(&self) -> Vec<u8> {
        save::to_bytes(self.game.as_ref(), self.clock.elapsed_ms(Instant::now()), &self.stats)
    }

    fn file(&self) -> PathBuf {
        save_io::path(FILE)
    }
}

impl Played for Slide {
    const ID: &'static str = ID;

    fn watch(&mut self) -> (&mut Attention, &mut PlayClock) {
        (&mut self.attention, &mut self.clock)
    }

    /// Time counts from the first move.
    fn under_way(&self) -> bool {
        self.game.as_ref().is_some_and(|g| !g.won && g.moves > 0)
    }

    fn clock(&self) -> &PlayClock {
        &self.clock
    }

    fn shows_clock(&self) -> bool {
        self.settings.timer
    }

    fn loaded(&self) -> bool {
        self.loaded
    }

    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.loading, true) {
            save_io::load(FILE, save::parse, cx, Self::on_loaded);
        }
    }
}

impl Slide {
    pub fn create(cx: &mut App) -> Entity<Self> {
        let settings = Settings::of(crate::state::config(cx).read(cx).get());
        cx.new(|cx| {
            cx.observe(&crate::state::config(cx), |m: &mut Self, store, cx| {
                let next = Settings::of(store.read(cx).get());
                if next != m.settings {
                    let was = std::mem::replace(&mut m.settings, next);
                    if m.game.as_ref().is_some_and(|g| follows(&was, &next, g)) {
                        m.new_game(None, None, cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            attention::follow_panel(cx);
            Self {
                loaded: false,
                loading: false,
                game: None,
                stats: [Stats::default(); SIZES],
                clock: PlayClock::default(),
                attention: Attention::default(),
                epoch: 0,
                new_best: false,
                settings,
                saver: Saver::default(),
            }
        })
    }

    fn on_loaded(&mut self, parsed: Option<Loaded>, cx: &mut Context<Self>) {
        self.loaded = true;
        if let Some((game, stats)) = parsed {
            self.stats = stats;
            if let Some((game, ms)) = game {
                self.clock = PlayClock::starting_at(ms);
                self.game = Some(game);
            }
        }
        self.epoch += 1;
        if self.game.as_ref().is_none_or(|g| outdated(&self.settings, g)) {
            self.new_game(None, None, cx);
        }
        attention::sync(self);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.attention = Attention::default();
        if attention::sync(self) {
            save_io::changed(self, cx);
        }
        save_io::flush_in_background(self, cx);
    }

    /// A new game (`side`: that size, else the setting's; `seed`: that
    /// board, else a fresh one).
    pub fn new_game(&mut self, side: Option<u8>, seed: Option<u64>, cx: &mut Context<Self>) {
        let side = clamp_side(side.unwrap_or(self.settings.side));
        let game = Game::new(side, seed.unwrap_or_else(super::super::rng::fresh_seed));
        self.game = Some(Game { picked: side != self.settings.side, ..game });
        self.clock = PlayClock::default();
        self.new_best = false;
        self.epoch += 1;
        save_io::changed(self, cx);
        cx.notify();
    }

    /// Slides the tile in `cell` toward the gap; whether it could.
    pub fn tap(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        self.play(|g| g.tap(cell), cx)
    }

    pub fn slide(&mut self, dir: Dir, whole_line: bool, cx: &mut Context<Self>) -> bool {
        self.play(|g| g.slide(dir, whole_line), cx)
    }

    fn play(&mut self, act: impl FnOnce(&mut Game) -> bool, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.game.as_mut() else { return false };
        if !act(g) {
            return false;
        }
        if g.count() {
            let s = &mut self.stats[size_index(g.side)];
            s.played = s.played.saturating_add(1);
        }
        attention::sync(self);
        if let Some(g) = self.game.as_ref().filter(|g| g.won) {
            let ms = self.clock.elapsed_ms(Instant::now());
            self.new_best = self.stats[size_index(g.side)].record_win(ms, g.moves);
        }
        save_io::changed(self, cx);
        cx.notify();
        true
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.settings.undo || !self.game.as_mut().is_some_and(Game::take_back) {
            return false;
        }
        attention::sync(self);
        save_io::changed(self, cx);
        cx.notify();
        true
    }

    pub fn can_undo(&self) -> bool {
        self.settings.undo && self.game.as_ref().is_some_and(|g| !g.won && !g.undo.is_empty())
    }

    /// The records of the size being played.
    pub fn records(&self) -> Stats {
        self.game.as_ref().map_or_else(Stats::default, |g| self.stats[size_index(g.side)])
    }

    /// A summary for `mandara msg number-slide status`.
    pub fn status(&self) -> serde_json::Value {
        let Some(g) = &self.game else { return serde_json::json!({ "loaded": self.loaded }) };
        let rows: Vec<&[u8]> = g.cells[..g.len()].chunks(usize::from(g.side)).collect();
        serde_json::json!({
            "size": g.side,
            "moves": g.moves,
            "in_place": g.placed(),
            "solved": g.won,
            "elapsed_ms": self.clock.elapsed_ms(Instant::now()),
            "clock_running": self.clock.running(),
            "can_undo": self.can_undo(),
            "board": rows,
            "stats": self.records(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_size_setting_deals_an_untouched_board_anew() {
        let was = Settings::of(&mandara_config::ShellConfig::default());
        // Picked in the game: the setting still says 4 × 4.
        let mut g = Game::new(6, 1);
        assert!(!follows(&was, &Settings { mark_placed: !was.mark_placed, accent: Accent::Tertiary, ..was }, &g), "another setting leaves it");
        let next = Settings { side: 5, ..was };
        assert!(follows(&was, &next, &g));
        assert!(!follows(&was, &Settings { side: 6, ..was }, &g), "it has that size");
        assert!((0..36).any(|c| g.tap(c)));
        assert!(!follows(&was, &next, &g), "in play");
    }

    #[test]
    fn a_size_set_while_the_game_was_away_counts_for_an_untouched_board() {
        let now = Settings::of(&toml::from_str("[plugins.settings.number-slide]\nsize = 5").unwrap());
        assert_eq!(now.side, 5);
        let mut g = Game::new(4, 1);
        assert!(outdated(&now, &g) && !outdated(&now, &Game::new(5, 1)));
        assert!(!outdated(&now, &Game { picked: true, ..g.clone() }), "its size was picked in the game");
        assert!((0..16).any(|c| g.tap(c)));
        assert!(!outdated(&now, &g), "in play");
    }
}
