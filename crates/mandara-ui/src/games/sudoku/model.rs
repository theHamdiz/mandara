//! The shell's Sudoku: one game shared by the panel and the desktop widget,
//! its settings (resolved once per config change), the play clock and
//! saving. Puzzles are generated on the blocking pool; a newer request
//! makes an older one's result stale.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{App, AppContext as _, Context, Entity};

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::save_io::{self, Persist, Saver};
use super::grid::{self, CELLS, Difficulty};
use super::play::{Game, Stats};
use super::save::File;

/// Plugin id (`[plugins.settings.sudoku]`).
pub const ID: &str = "sudoku";
const FILE: &str = "sudoku.json";

/// `[plugins.settings.sudoku]`, resolved.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// What "New game" deals.
    pub difficulty: Difficulty,
    /// Shade the selected cell's row, column and box.
    pub peers: bool,
    /// Shade every cell holding the selected digit.
    pub same: bool,
    /// Mark digits that clash with their row, column or box.
    pub conflicts: bool,
    /// Show the clock.
    pub timer: bool,
    /// Offer hints.
    pub hints: bool,
    /// A digit clears its pencil marks from the cell's peers.
    pub clear_notes: bool,
    /// Count entries that disagree with the solution.
    pub mistakes: bool,
    pub accent: Accent,
    /// The bar item shows the clock while you play.
    pub bar_time: bool,
}

impl Settings {
    pub fn of(cfg: &mandara_config::ShellConfig) -> Self {
        let s = &cfg.plugins;
        let flag = |key: &str, default: bool| s.setting(ID, key, default);
        Self {
            difficulty: Difficulty::parse(&s.setting::<String>(ID, "difficulty", String::new())).unwrap_or(Difficulty::Medium),
            peers: flag("highlight_peers", true),
            same: flag("highlight_same", true),
            conflicts: flag("conflicts", true),
            timer: flag("timer", true),
            hints: flag("hints", true),
            clear_notes: flag("clear_notes", true),
            mistakes: flag("mistakes", true),
            accent: Accent::parse(&s.setting::<String>(ID, "accent", String::new())),
            bar_time: flag("bar_time", false),
        }
    }
}

pub struct Sudoku {
    pub loaded: bool,
    pub game: Option<Game>,
    pub stats: [Stats; 4],
    pub clock: PlayClock,
    pub selected: Option<u8>,
    /// Digits go in as pencil marks.
    pub notes_mode: bool,
    /// A puzzle is being dealt.
    pub generating: Option<Difficulty>,
    request: u64,
    /// When the current game was solved (the celebration's start).
    pub solved_at: Option<Instant>,
    pub settings: Settings,
    attention: Attention,
    saver: Saver,
}

impl Persist for Sudoku {
    fn saver(&mut self) -> &mut Saver {
        &mut self.saver
    }

    fn snapshot(&self) -> Vec<u8> {
        File::new(self.game.as_ref(), self.clock.elapsed_ms(Instant::now()), &self.stats).to_bytes()
    }

    fn file(&self) -> PathBuf {
        save_io::path(FILE)
    }
}

impl Played for Sudoku {
    const ID: &'static str = ID;

    fn watch(&mut self) -> (&mut Attention, &mut PlayClock) {
        (&mut self.attention, &mut self.clock)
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

    // It starts as the model is made.
    fn ensure_loaded(&mut self, _: &mut Context<Self>) {}

    /// Time counts from the first look at a puzzle until it is solved.
    fn under_way(&self) -> bool {
        self.game.as_ref().is_some_and(|g| !g.won) && self.generating.is_none()
    }
}

impl Sudoku {
    /// The model, loading its file on the blocking pool; config changes
    /// re-resolve the settings and the shell's panel state drives the clock.
    pub fn create(cx: &mut App) -> Entity<Self> {
        let settings = Settings::of(crate::state::config(cx).read(cx).get());
        cx.new(|cx| {
            cx.observe(&crate::state::config(cx), |m: &mut Self, store, cx| {
                let next = Settings::of(store.read(cx).get());
                if next != m.settings {
                    m.settings = next;
                    cx.notify();
                }
            })
            .detach();
            attention::follow_panel(cx);
            save_io::load(FILE, File::parse, cx, Self::on_loaded);
            Self::new(settings)
        })
    }

    fn new(settings: Settings) -> Self {
        Self {
            loaded: false,
            game: None,
            stats: [Stats::default(); 4],
            clock: PlayClock::default(),
            selected: None,
            notes_mode: false,
            generating: None,
            request: 0,
            solved_at: None,
            settings,
            attention: Attention::default(),
            saver: Saver::default(),
        }
    }

    fn on_loaded(&mut self, parsed: Option<(Option<Game>, [Stats; 4])>, cx: &mut Context<Self>) {
        self.loaded = true;
        if let Some((game, stats)) = parsed {
            self.stats = stats;
            if let Some(g) = game {
                self.clock = PlayClock::starting_at(g.elapsed_ms);
                self.solved_at = None;
                self.selected = first_open(&g);
                self.game = Some(g);
            }
        }
        if self.game.is_none() {
            self.new_game(self.settings.difficulty, None, cx);
        }
        attention::sync(self, cx);
        cx.notify();
    }

    /// Saves and stops the clock (the plugin was switched off).
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        attention::stop(self, cx);
        save_io::flush_in_background(self, cx);
    }

    /// Deals a new puzzle (`seed`: a given one, else a fresh one).
    pub fn new_game(&mut self, difficulty: Difficulty, seed: Option<u64>, cx: &mut Context<Self>) {
        self.request += 1;
        let request = self.request;
        self.generating = Some(difficulty);
        attention::sync(self, cx);
        cx.notify();
        let seed = seed.unwrap_or_else(super::super::rng::fresh_seed);
        cx.spawn(async move |this, cx| {
            let puzzle = mandara_services::runtime::unblock(move || grid::generate(difficulty, seed)).await;
            let _ = this.update(cx, |m, cx| {
                if m.request != request {
                    return;
                }
                let game = Game::new(difficulty, seed, &puzzle);
                m.selected = first_open(&game);
                m.game = Some(game);
                m.generating = None;
                m.notes_mode = false;
                m.solved_at = None;
                m.clock = PlayClock::default();
                let s = &mut m.stats[difficulty.index()];
                s.played = s.played.saturating_add(1);
                attention::sync(m, cx);
                save_io::changed(m, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Which puzzle this is: another number for every one asked for.
    pub fn dealt(&self) -> u64 {
        self.request
    }

    /// Whether there is a board to play on: not while another one is dealt
    /// to take its place, nor once it is solved.
    pub fn playing(&self) -> bool {
        self.under_way()
    }

    pub fn select(&mut self, cell: usize, cx: &mut Context<Self>) {
        if cell < CELLS && self.selected != Some(cell as u8) {
            self.selected = Some(cell as u8);
            cx.notify();
        }
    }

    /// Moves the selection, wrapping at the edges.
    pub fn step(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) {
        let at = self.selected.map_or(40, |c| c as i32);
        let (r, c) = ((at / 9 + dy).rem_euclid(9), (at % 9 + dx).rem_euclid(9));
        self.select((r * 9 + c) as usize, cx);
    }

    pub fn toggle_notes_mode(&mut self, cx: &mut Context<Self>) {
        self.notes_mode = !self.notes_mode;
        cx.notify();
    }

    /// A digit from the pad or the keyboard: a pencil mark in notes mode
    /// (or with `note`), else an entry.
    pub fn digit(&mut self, d: u8, note: bool, cx: &mut Context<Self>) -> bool {
        let (Some(cell), Some(game)) = (self.selected.map(usize::from), self.game.as_mut()) else { return false };
        let changed = if note || self.notes_mode {
            game.toggle_note(cell, d)
        } else {
            let e = game.enter(cell, d, self.settings.clear_notes);
            if e.won {
                self.solved(cx);
            }
            e.changed
        };
        self.after(changed, cx)
    }

    pub fn erase(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(cell), Some(game)) = (self.selected.map(usize::from), self.game.as_mut()) else { return false };
        let changed = game.erase(cell);
        self.after(changed, cx)
    }

    pub fn hint(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.settings.hints {
            return false;
        }
        let prefer = self.selected.map(usize::from);
        let clear = self.settings.clear_notes;
        let Some(game) = self.game.as_mut() else { return false };
        let Some((cell, e)) = game.hint(prefer, clear) else { return false };
        self.selected = Some(cell as u8);
        if e.won {
            self.solved(cx);
        }
        self.after(true, cx)
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(cell) = self.game.as_mut().and_then(Game::undo) else { return false };
        self.selected = Some(cell as u8);
        self.after(true, cx)
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(cell) = self.game.as_mut().and_then(Game::redo) else { return false };
        self.selected = Some(cell as u8);
        if self.game.as_ref().is_some_and(|g| g.won) && self.solved_at.is_none() {
            self.solved(cx);
        }
        self.after(true, cx)
    }

    fn after(&mut self, changed: bool, cx: &mut Context<Self>) -> bool {
        if changed {
            save_io::changed(self, cx);
            cx.notify();
        }
        changed
    }

    fn solved(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.clock.pause(now);
        self.solved_at = Some(now);
        if let Some(g) = &self.game {
            let ms = self.clock.elapsed_ms(now);
            self.stats[g.difficulty.index()].record_win(ms, g.mistakes == 0 && g.hints == 0);
        }
        attention::sync(self, cx);
    }

    /// A summary for `mandara msg sudoku status`.
    pub fn status(&self) -> serde_json::Value {
        let now = Instant::now();
        match &self.game {
            None => serde_json::json!({ "loaded": self.loaded, "generating": self.generating.map(Difficulty::id) }),
            Some(g) => serde_json::json!({
                "difficulty": g.difficulty.id(),
                "seed": g.seed,
                "left": g.left(),
                "mistakes": g.mistakes,
                "hints": g.hints,
                "elapsed_ms": self.clock.elapsed_ms(now),
                "clock_running": self.clock.running(),
                "solved": g.won,
                "selected": self.selected,
                "notes_mode": self.notes_mode,
                "board": grid::format(&g.values),
                "generating": self.generating.map(Difficulty::id),
                "stats": self.stats[g.difficulty.index()],
            }),
        }
    }
}

/// The first cell you can write in (where the selection starts).
fn first_open(g: &Game) -> Option<u8> {
    (0..CELLS).find(|&i| !g.is_given(i) && g.values[i] == 0).map(|i| i as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::Game as _;

    /// The first command ever: it waits for a board, not just for the save
    /// that isn't there.
    #[test]
    fn it_is_ready_once_there_is_a_board() {
        crate::games::testing::in_shell(async |cx| {
            let model = cx.update(|cx| {
                let model = cx.new(|_| Sudoku::new(Settings::of(&mandara_config::ShellConfig::default())));
                model.update(cx, |m, cx| m.on_loaded(None, cx));
                model
            });
            model.read_with(&cx, |m, _| assert!(m.loaded && m.game.is_none() && !m.is_loaded()));
            while model.read_with(&cx, |m, _| m.game.is_none()) {
                cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
            }
            model.read_with(&cx, |m, _| assert!(m.is_loaded()));
        });
    }
}
