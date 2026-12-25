//! The shell's minesweeper: one field shared by the panel, the sidebar card
//! and the desktop widget, its records per level, settings, play clock and
//! saving. The save is read when a view first shows the game; fields that
//! never need a guess are worked out on the blocking pool.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, Entity};

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::dealt::outdated;
use super::super::jobs::Jobs;
use super::super::save_io::{self, Persist, Saver};
use super::board::{Face, Game, Level, RECORDS, Shape, State, Stats};
use super::save::{self, Loaded, Saved};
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

    /// The field they ask for.
    fn field(&self) -> (Level, Shape) {
        (self.level, self.shape(self.level))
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

/// A field takes this long before the game says it is being prepared:
/// most are there sooner, and a word that flashes past only distracts.
const PREPARING_AFTER: Duration = Duration::from_millis(200);

/// A field to work out for a first click.
struct Lay {
    field: Box<Game>,
    cell: usize,
    seed: u64,
    /// The game it is for.
    dealt: u64,
    /// Set once that game is gone.
    stop: Arc<AtomicBool>,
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
    /// It takes long enough to say so.
    pub preparing: bool,
    /// Fields being worked out, one at a time, and how to stop the latest.
    jobs: Jobs<Lay>,
    stop: Arc<AtomicBool>,
    /// Tells the latest game's worker from an older one's.
    dealt: u64,
    /// The seed of the field to lay, as asked for (`None`: a fresh one). It
    /// stays until the next game: a model let go before its mines are laid
    /// saves it.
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
        save::to_bytes(self.game.as_ref(), self.clock.elapsed_ms(Instant::now()), self.seed, &self.stats)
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
                    m.settings = next;
                    // Not under the first click, while its field is laid.
                    if m.laying.is_none() && m.game.as_ref().is_some_and(|g| outdated(g, next.field())) {
                        m.new_game(None, None, cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            attention::follow_panel(cx);
            Self::new(settings)
        })
    }

    fn new(settings: Settings) -> Self {
        Self {
            loaded: false,
            loading: false,
            game: None,
            stats: [Stats::default(); RECORDS],
            clock: PlayClock::default(),
            attention: Attention::default(),
            flag_mode: false,
            laying: None,
            preparing: false,
            jobs: Jobs::default(),
            stop: Arc::default(),
            dealt: 0,
            seed: None,
            new_best: false,
            settings,
            saver: Saver::default(),
        }
    }

    fn on_loaded(&mut self, parsed: Option<Loaded>, cx: &mut Context<Self>) {
        self.loaded = true;
        if let Some((game, stats)) = parsed {
            self.stats = stats;
            if let Some(Saved { game, elapsed_ms, seed }) = game {
                self.clock = PlayClock::starting_at(elapsed_ms);
                (self.game, self.seed) = (Some(game), seed);
                self.resized(cx);
            }
        }
        if self.game.as_ref().is_none_or(|g| outdated(g, self.settings.field())) {
            self.new_game(None, None, cx);
        }
        attention::sync(self, cx);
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
        self.call_off();
        attention::stop(self, cx);
        save_io::flush_in_background(self, cx);
    }

    /// A new game (`level`: that one, else the setting's; `seed`: that
    /// field, else a fresh one).
    pub fn new_game(&mut self, level: Option<Level>, seed: Option<u64>, cx: &mut Context<Self>) {
        let picked = level.is_some();
        let level = level.unwrap_or(self.settings.level);
        self.game = Some(Game { picked, ..Game::new(level, self.settings.shape(level)) });
        self.call_off();
        self.seed = seed;
        self.clock = PlayClock::default();
        attention::sync(self, cx);
        self.new_best = false;
        self.resized(cx);
        save_io::changed(self, cx);
        cx.notify();
    }

    /// The next game: of the level picked for this one, else the setting's.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        let picked = self.game.as_ref().filter(|g| g.picked).map(|g| g.level);
        self.new_game(picked, None, cx);
    }

    /// Which game this is: another number for every field dealt.
    pub fn dealt(&self) -> u64 {
        self.dealt
    }

    /// Nobody waits for the field being worked out any more.
    fn call_off(&mut self) {
        self.dealt += 1;
        (self.laying, self.preparing) = (None, false);
        self.stop.store(true, Ordering::Relaxed);
        self.jobs.forget_waiting();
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
        let seed = self.seed.unwrap_or_else(super::super::rng::fresh_seed);
        if let Some(record) = g.level.record() {
            let s = &mut self.stats[record];
            s.played = s.played.saturating_add(1);
        }
        if !self.settings.no_guess {
            g.lay(cell, seed);
            return self.play(|g| g.open(cell), cx);
        }
        self.laying = Some(cell);
        self.stop = Arc::default();
        let (dealt, job) = (self.dealt, Lay { field: Box::new(g.clone()), cell, seed, dealt: self.dealt, stop: self.stop.clone() });
        if let Some(job) = self.jobs.ask(job) {
            Self::work_out(job, cx);
        }
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(PREPARING_AFTER).await;
            let _ = weak.update(cx, |m, cx| {
                if m.dealt == dealt && m.laying.is_some() {
                    m.preparing = true;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
        true
    }

    /// Works a field out on the blocking pool, then the one waiting.
    fn work_out(mut job: Lay, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let job = mandara_services::runtime::unblock(move || {
                solver::lay(&mut job.field, job.cell, job.seed, &job.stop);
                job
            })
            .await;
            let _ = weak.update(cx, |m, cx| {
                if let Some(next) = m.jobs.done() {
                    Self::work_out(next, cx);
                }
                let cell = job.cell;
                if m.laid(job) {
                    m.play(|g| g.open(cell), cx);
                }
            });
        })
        .detach();
    }

    /// A field was worked out: puts its mines into the game that asked for
    /// them; whether it is still on.
    fn laid(&mut self, job: Lay) -> bool {
        // Another game started meanwhile: its field is its own.
        if self.dealt != job.dealt {
            return false;
        }
        (self.laying, self.preparing) = (None, false);
        let Some(g) = self.game.as_mut() else { return false };
        // Flags set while waiting stay.
        let marks: Vec<_> = (0..g.len()).map(|c| g.mark(c)).collect();
        *g = *job.field;
        for (c, mark) in marks.into_iter().enumerate() {
            g.set_mark(c, mark);
        }
        true
    }

    pub fn chord(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        self.play(|g| g.chord(cell), cx)
    }

    /// Flag, question mark, nothing. Not on the cell a field is being
    /// worked out for: it opens as soon as that is done.
    pub fn mark(&mut self, cell: usize, cx: &mut Context<Self>) -> bool {
        if self.laying == Some(cell) {
            return false;
        }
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
        attention::sync(self, cx);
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

#[cfg(test)]
mod tests {
    use super::super::super::testing::{in_shell, set_game};
    use super::super::board::Mark;
    use super::*;

    fn waiting() -> (Mines, Lay) {
        let mut m = Mines::new(Settings::of(&mandara_config::ShellConfig::default()));
        let game = Game::new(Level::Beginner, m.settings.shape(Level::Beginner));
        let mut field = Box::new(game.clone());
        field.lay(40, 3);
        m.game = Some(game);
        m.laying = Some(40);
        let job = Lay { field, cell: 40, seed: 3, dealt: m.dealt, stop: m.stop.clone() };
        (m, job)
    }

    /// Picked in the game, also when the settings said the same: whatever
    /// they say later, and after a restart.
    #[test]
    fn a_level_picked_in_the_game_outlasts_the_settings() {
        in_shell(async |mut cx| {
            let model = cx.update(Mines::create);
            let dealt = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| m.game.as_ref().map(|g| g.level).unwrap());
            model.update(&mut cx, |m, cx| m.on_loaded(None, cx));
            set_game(&mut cx, ID, "level", "expert");
            assert_eq!(dealt(&cx), Level::Expert, "nobody picked it: it follows");
            model.update(&mut cx, |m, cx| m.new_game(Some(Level::Expert), None, cx));
            set_game(&mut cx, ID, "level", "beginner");
            assert_eq!(dealt(&cx), Level::Expert);
            let saved = model.read_with(&cx, |m, _| m.snapshot());
            model.update(&mut cx, |m, cx| m.on_loaded(save::parse(&saved), cx));
            assert_eq!(dealt(&cx), Level::Expert, "read back");
            model.update(&mut cx, |m, cx| m.next(cx));
            assert_eq!(dealt(&cx), Level::Expert, "and so does the next one");
            model.update(&mut cx, |m, cx| m.new_game(None, None, cx));
            assert_eq!(dealt(&cx), Level::Beginner, "as the settings say");
        });
    }

    /// Let go of before its first click, and while its field is worked out.
    #[test]
    fn a_field_asked_for_is_still_the_one_after_a_restart() {
        in_shell(async |mut cx| {
            for (no_guess, clicked) in [(false, false), (true, false), (true, true)] {
                set_game(&mut cx, ID, "no_guess", no_guess);
                let model = cx.update(Mines::create);
                model.update(&mut cx, |m, cx| {
                    m.on_loaded(None, cx);
                    m.new_game(Some(Level::Beginner), Some(7), cx);
                    assert_eq!(clicked && m.open(40, cx), clicked);
                });
                let saved = model.read_with(&cx, |m, _| m.snapshot());
                let again = cx.update(Mines::create);
                again.update(&mut cx, |m, cx| {
                    m.on_loaded(save::parse(&saved), cx);
                    assert_eq!(m.seed, Some(7), "{no_guess} {clicked}");
                    m.settings.no_guess = false;
                    assert!(m.open(40, cx));
                    let mut asked = Game::new(Level::Beginner, Level::Beginner.shape().unwrap());
                    asked.lay(40, 7);
                    let mines = |g: &Game| (0..g.len()).filter(|c| g.mine(*c)).collect::<Vec<_>>();
                    assert_eq!(mines(m.game.as_ref().unwrap()), mines(&asked));
                    m.new_game(None, None, cx);
                    assert_eq!(m.seed, None, "the next one is any field");
                });
            }
        });
    }

    /// A version that didn't note it: nobody knows, so it stays.
    #[test]
    fn a_level_of_an_older_save_stays() {
        in_shell(async |mut cx| {
            let model = cx.update(Mines::create);
            model.update(&mut cx, |m, cx| m.on_loaded(None, cx));
            let saved = String::from_utf8(model.read_with(&cx, |m, _| m.snapshot())).unwrap();
            set_game(&mut cx, ID, "level", "expert");
            for (noted, kind) in [(r#","picked":false"#, Level::Expert), ("", Level::Beginner)] {
                let save = saved.replace(r#","picked":false"#, noted);
                assert_eq!(save == saved, !noted.is_empty());
                model.update(&mut cx, |m, cx| m.on_loaded(save::parse(save.as_bytes()), cx));
                assert_eq!(model.read_with(&cx, |m, _| m.game.as_ref().map(|g| g.level)), Some(kind));
            }
        });
    }

    #[test]
    fn flags_set_while_a_field_is_worked_out_stay() {
        let (mut m, job) = waiting();
        assert!(m.game.as_mut().unwrap().set_mark(7, Mark::Flag));
        assert!(m.laid(job) && m.laying.is_none());
        let g = m.game.as_mut().unwrap();
        assert_eq!((g.mark(7), g.flags, g.state), (Mark::Flag, 1, State::Playing));
        assert!(g.open(40));
    }

    #[test]
    fn a_new_game_calls_the_field_being_worked_out_off() {
        let (mut m, job) = waiting();
        m.preparing = true;
        m.jobs.ask(Lay { field: job.field.clone(), stop: job.stop.clone(), ..job });
        m.jobs.ask(Lay { field: job.field.clone(), stop: job.stop.clone(), ..job });
        m.call_off();
        assert!(job.stop.load(Ordering::Relaxed), "its worker ends at once");
        assert!(m.jobs.done().is_none(), "and nothing waits behind it");
        assert_eq!((m.laying, m.preparing), (None, false));
        assert!(!m.laid(job), "a field that still arrives belongs to no game");
        assert_eq!(m.game.as_ref().unwrap().state, State::Fresh);
    }
}
