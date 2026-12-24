//! The shell's minesweeper: one field shared by the panel, the sidebar card
//! and the desktop widget, its records per level, settings, play clock and
//! saving. The save is read when a view first shows the game; fields that
//! never need a guess are worked out on the blocking pool.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use gpui::{App, AppContext as _, Context, Entity};

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::save_io::{self, Persist, Saver};
use super::board::{Face, Game, Level, RECORDS, Shape, State, Stats};
use super::save::{self, Loaded};
use super::solver;

/// Plugin id (`[plugins.settings.minesweeper]`).
pub const ID: &str = "minesweeper";
const FILE: &str = "minesweeper.json";

/// The custom field until the settings say otherwise.
pub const CUSTOM_DEFAULT: Shape = Shape { w: 20, h: 14, mines: 45 };

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Level for new games, and the custom field.
    pub level: Level,
    pub custom: Shape,
    /// Deal fields that never need a guess.
    pub no_guess: bool,
    /// Question marks after flags.
    pub questions: bool,
    /// A click on a number with all its flags opens the rest.
    pub chords: bool,
    /// A losing click can be taken back.
    pub undo: bool,
    pub timer: bool,
    pub accent: Accent,
    /// The bar item shows the clock while a game is on.
    pub bar_time: bool,
}

impl Settings {
    pub fn of(cfg: &mandara_config::ShellConfig) -> Self {
        let s = &cfg.plugins;
        let flag = |key: &str, default: bool| s.setting(ID, key, default);
        let count = |key: &str, default: u32| s.setting(ID, key, default);
        Self {
            level: Level::parse(&s.setting::<String>(ID, "level", String::new())).unwrap_or_default(),
            custom: Shape::custom(count("width", CUSTOM_DEFAULT.w.into()), count("height", CUSTOM_DEFAULT.h.into()), count("mines", CUSTOM_DEFAULT.mines.into())),
            no_guess: flag("no_guess", false),
            questions: flag("questions", true),
            chords: flag("chords", true),
            undo: flag("undo", true),
            timer: flag("timer", true),
            accent: Accent::parse(&s.setting::<String>(ID, "accent", String::new())),
            bar_time: flag("bar_time", false),
        }
    }

    pub fn shape(&self, level: Level) -> Shape {
        level.shape().unwrap_or(self.custom)
    }
}

/// The field's size while a model is alive (`width << 8 | height`; 0:
/// none), for the desktop widget's height.
static LIVE: AtomicU32 = AtomicU32::new(0);

/// The size of the field on show; until one is, the smallest level's (the
/// surfaces follow as soon as the save is read).
pub fn live_size() -> (u8, u8) {
    /// A beginner's field.
    const FIRST: (u8, u8) = (9, 9);
    match LIVE.load(Ordering::Relaxed) {
        0 => FIRST,
        v => ((v >> u8::BITS) as u8, v as u8),
    }
}

pub struct Mines {
    pub loaded: bool,
    loading: bool,
    pub game: Option<Game>,
    pub stats: [Stats; RECORDS],
    pub clock: PlayClock,
    attention: Attention,
    /// Clicks set flags (touch screens, and commands).
    pub flag_mode: bool,
    /// The first click, while a field without guesses is worked out for it.
    pub laying: Option<usize>,
    /// Tells the latest game's worker from an older one's.
    dealt: u64,
    /// The seed of the field to lay (`None`: a fresh one).
    seed: Option<u64>,
    /// This win was the level's fastest.
    pub new_best: bool,
    pub settings: Settings,
    saver: Saver,
}

impl Persist for Mines {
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

impl Played for Mines {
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

    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.loading, true) {
            save_io::load(FILE, save::parse, cx, Self::on_loaded);
        }
    }

    /// Time counts from the first click.
    fn under_way(&self) -> bool {
        self.game.as_ref().is_some_and(|g| g.state == State::Playing)
    }
}

impl Mines {
    pub fn create(cx: &mut App) -> Entity<Self> {
        let settings = Settings::of(crate::state::config(cx).read(cx).get());
        cx.new(|cx| {
            cx.observe(&crate::state::config(cx), |m: &mut Self, store, cx| {
                let next = Settings::of(store.read(cx).get());
                if next != m.settings {
                    let was = std::mem::replace(&mut m.settings, next);
                    // An untouched field follows the settings at once; a
                    // game in play stays as it is until the next one.
                    let moved = (was.level, was.shape(was.level)) != (next.level, next.shape(next.level));
                    if moved && m.laying.is_none() && m.game.as_ref().is_some_and(|g| g.state == State::Fresh && g.flags == 0) {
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
                stats: [Stats::default(); RECORDS],
                clock: PlayClock::default(),
                attention: Attention::default(),
                flag_mode: false,
                laying: None,
                dealt: 0,
                seed: None,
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
                self.resized(cx);
            }
        }
        if self.game.is_none() {
            self.new_game(None, None, cx);
        }
        attention::sync(self);
        cx.notify();
    }

    /// The field may have another size: the desktop widget's height follows.
    fn resized(&self, cx: &mut Context<Self>) {
        let size = self.game.as_ref().map_or(0, |g| u32::from(g.shape.w) << u8::BITS | u32::from(g.shape.h));
        if LIVE.swap(size, Ordering::Relaxed) != size {
            cx.defer(crate::cards::refresh);
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        LIVE.store(0, Ordering::Relaxed);
        self.attention = Attention::default();
        if attention::sync(self) {
            save_io::changed(self, cx);
        }
        save_io::flush_in_background(self, cx);
    }

    /// A new game (`level`: that one, else the setting's; `seed`: that
    /// field, else a fresh one).
    pub fn new_game(&mut self, level: Option<Level>, seed: Option<u64>, cx: &mut Context<Self>) {
        let level = level.unwrap_or(self.settings.level);
        self.game = Some(Game::new(level, self.settings.shape(level)));
        self.dealt += 1;
        self.laying = None;
        self.seed = seed;
        self.clock = PlayClock::default();
        self.new_best = false;
        self.resized(cx);
        save_io::changed(self, cx);
        cx.notify();
    }

    /// Opens `cell`; the first click lays the mines. Whether it did (or
    /// will, once the field is worked out).
    pub fn open(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.game.as_mut().filter(|_| self.laying.is_none()) else { return false };
        if g.state != State::Fresh {
            return self.play(|g| g.open(cell), cx);
        }
        if cell >= g.len() || g.mark(cell) == super::board::Mark::Flag {
            return false;
        }
        let seed = self.seed.take().unwrap_or_else(super::super::rng::fresh_seed);
        if let Some(record) = g.level.record() {
            let s = &mut self.stats[record];
            s.played = s.played.saturating_add(1);
        }
        if !self.settings.no_guess {
            g.lay(cell, seed);
            return self.play(|g| g.open(cell), cx);
        }
        self.laying = Some(cell);
        let (mut field, dealt) = (Box::new(g.clone()), self.dealt);
        cx.spawn(async move |weak, cx| {
            let field = mandara_services::runtime::unblock(move || {
                solver::lay(&mut field, cell, seed);
                field
            })
            .await;
            let _ = weak.update(cx, |m, cx| {
                // Another game started meanwhile: its field is its own.
                if m.dealt != dealt {
                    return;
                }
                m.laying = None;
                if let Some(g) = m.game.as_mut() {
                    // Flags set while waiting stay.
                    let marks: Vec<_> = (0..g.len()).map(|c| g.mark(c)).collect();
                    *g = *field;
                    for (c, mark) in marks.into_iter().enumerate() {
                        g.set_mark(c, mark);
                    }
                }
                m.play(|g| g.open(cell), cx);
            });
        })
        .detach();
        cx.notify();
        true
    }

    pub fn chord(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        self.play(|g| g.chord(cell), cx)
    }

    /// Flag, question mark, nothing.
    pub fn mark(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        let questions = self.settings.questions;
        self.play(|g| g.cycle_mark(cell, questions), cx)
    }

    /// The main click: opens a cell, or flags it in flag mode, or opens
    /// around a number.
    pub fn click(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.game.as_ref().filter(|g| cell < g.len()) else { return false };
        if g.is_open(cell) {
            self.settings.chords && self.chord(cell, cx)
        } else if self.flag_mode {
            self.mark(cell, cx)
        } else {
            self.open(cell, cx)
        }
    }

    pub fn toggle_flag_mode(&mut self, cx: &mut Context<Self>) {
        self.flag_mode = !self.flag_mode;
        cx.notify();
    }

    fn play(&mut self, act: impl FnOnce(&mut Game) -> bool, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.game.as_mut() else { return false };
        let won = g.state == State::Won;
        if !act(g) {
            return false;
        }
        attention::sync(self);
        if let Some(g) = self.game.as_ref().filter(|g| g.state == State::Won && !won) {
            let ms = self.clock.elapsed_ms(Instant::now());
            self.new_best = g.level.record().is_some_and(|r| self.stats[r].record_win(ms, g.assisted));
        }
        save_io::changed(self, cx);
        cx.notify();
        true
    }

    /// Takes a losing click back.
    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        self.settings.undo && self.play(Game::take_back, cx)
    }

    pub fn can_undo(&self) -> bool {
        self.settings.undo && self.game.as_ref().is_some_and(|g| matches!(g.state, State::Lost(_)))
    }

    /// The records of the level being played (`None`: a custom field).
    pub fn records(&self) -> Option<Stats> {
        self.game.as_ref()?.level.record().map(|r| self.stats[r])
    }

    /// A summary for `mandara msg minesweeper status`. Hidden mines stay
    /// hidden: `#` closed, `F` flag, `?` question mark, `.` empty, a digit;
    /// after a loss `*` a mine, `X` the one that went off, `!` a wrong flag.
    pub fn status(&self) -> serde_json::Value {
        let Some(g) = &self.game else { return serde_json::json!({ "loaded": self.loaded }) };
        let w = usize::from(g.shape.w);
        let rows: Vec<String> = (0..usize::from(g.shape.h))
            .map(|r| {
                (0..w)
                    .map(|c| match g.face(r * w + c) {
                        Face::Closed => '#',
                        Face::Flag => 'F',
                        Face::Ask => '?',
                        Face::Open(0) => '.',
                        Face::Open(n) => char::from(b'0' + n),
                        Face::Mine => '*',
                        Face::Blast => 'X',
                        Face::WrongFlag => '!',
                    })
                    .collect()
            })
            .collect();
        serde_json::json!({
            "level": g.level.key(),
            "width": g.shape.w,
            "height": g.shape.h,
            "mines": g.shape.mines,
            "mines_left": g.left(),
            "state": match g.state { _ if self.laying.is_some() => "laying", State::Fresh => "fresh", State::Playing => "playing", State::Won => "won", State::Lost(_) => "lost" },
            "no_guess": g.no_guess,
            "taken_back": g.assisted,
            "elapsed_ms": self.clock.elapsed_ms(Instant::now()),
            "clock_running": self.clock.running(),
            "flag_mode": self.flag_mode,
            "field": rows,
            "stats": self.records(),
        })
    }
}

