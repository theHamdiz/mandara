//! The shell's number slide: one board shared by the panel, the sidebar
//! card and the desktop widget, its records per size, settings, play clock
//! and saving. The save is read when a view first shows the game.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{App, AppContext as _, Context, Entity};

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::dealt::outdated;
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
                    m.settings = next;
                    if m.game.as_ref().is_some_and(|g| outdated(g, next.side)) {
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
        if self.game.as_ref().is_none_or(|g| outdated(g, self.settings.side)) {
            self.new_game(None, None, cx);
        }
        attention::sync(self, cx);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        attention::stop(self, cx);
        save_io::flush_in_background(self, cx);
    }

    /// A new game (`side`: that size, else the setting's; `seed`: that
    /// board, else a fresh one).
    pub fn new_game(&mut self, side: Option<u8>, seed: Option<u64>, cx: &mut Context<Self>) {
        let picked = side.is_some();
        let game = Game::new(side.unwrap_or(self.settings.side), seed.unwrap_or_else(super::super::rng::fresh_seed));
        self.game = Some(Game { picked, ..game });
        self.clock = PlayClock::default();
        attention::sync(self, cx);
        self.new_best = false;
        self.epoch += 1;
        save_io::changed(self, cx);
        cx.notify();
    }

    /// The next game: of the size picked for this one, else the setting's.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        let picked = self.game.as_ref().filter(|g| g.picked).map(|g| g.side);
        self.new_game(picked, None, cx);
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
        attention::sync(self, cx);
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
        attention::sync(self, cx);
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
    use super::super::super::testing::{in_shell, set_game};
    use super::*;

    /// Picked in the game, also when the settings said the same: whatever
    /// they say later, and after a restart.
    #[test]
    fn a_size_picked_in_the_game_outlasts_the_settings() {
        in_shell(async |mut cx| {
            let model = cx.update(Slide::create);
            let dealt = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| m.game.as_ref().map(|g| g.side).unwrap());
            model.update(&mut cx, |m, cx| m.on_loaded(None, cx));
            set_game(&mut cx, ID, "size", 5);
            assert_eq!(dealt(&cx), 5, "nobody picked it: it follows");
            model.update(&mut cx, |m, cx| m.new_game(Some(5), None, cx));
            set_game(&mut cx, ID, "size", 6);
            assert_eq!(dealt(&cx), 5);
            let saved = model.read_with(&cx, |m, _| m.snapshot());
            model.update(&mut cx, |m, cx| m.on_loaded(save::parse(&saved), cx));
            assert_eq!(dealt(&cx), 5, "read back");
            model.update(&mut cx, |m, cx| m.next(cx));
            assert_eq!(dealt(&cx), 5, "and so does the next one");
            model.update(&mut cx, |m, cx| m.new_game(None, None, cx));
            assert_eq!(dealt(&cx), 6, "as the settings say");
        });
    }

    /// A version that didn't note it: nobody knows, so it stays.
    #[test]
    fn a_size_of_an_older_save_stays() {
        in_shell(async |mut cx| {
            let model = cx.update(Slide::create);
            model.update(&mut cx, |m, cx| m.on_loaded(None, cx));
            let saved = String::from_utf8(model.read_with(&cx, |m, _| m.snapshot())).unwrap();
            set_game(&mut cx, ID, "size", 5);
            for (noted, kind) in [(r#","picked":false"#, 5), ("", 4)] {
                let save = saved.replace(r#","picked":false"#, noted);
                assert_eq!(save == saved, !noted.is_empty());
                model.update(&mut cx, |m, cx| m.on_loaded(save::parse(save.as_bytes()), cx));
                assert_eq!(model.read_with(&cx, |m, _| m.game.as_ref().map(|g| g.side)), Some(kind));
            }
        });
    }
}
