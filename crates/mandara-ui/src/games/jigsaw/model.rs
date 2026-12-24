//! The shell's picture puzzle: one table shared by the panel, the sidebar
//! card and the desktop widget, its records, settings, play clock and
//! saving, and the one sheet of cut pieces they all draw from.
//!
//! The sheet is cut on the blocking pool at the size the largest view on
//! show draws it, once, and freed (memory and texture) shortly after the
//! last view closes. One puzzle is made and one sheet cut at a time;
//! results of work for an older puzzle are dropped.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, Entity, EntityId, SharedString, Task};
use image::RgbImage;
use smallvec::SmallVec;

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::jobs::Jobs;
use super::super::save_io::{self, Persist, Saver};
use super::board::{CELL, COUNTS, DEFAULT_COUNT, Dropped, Game, Place, Stats};
use super::picture::{self, Sheet, Source};
use super::save::{self, Loaded, RECORDS, record};
use mandara_i18n::t;

/// Plugin id (`[plugins.settings.picture-puzzle]`).
pub const ID: &str = "picture-puzzle";
const FILE: &str = "picture-puzzle.json";
/// The pieces are kept this long after the last view closed (a panel
/// opened again at once shows them at once).
const RELEASE_AFTER: Duration = Duration::from_millis(1500);
/// Image files the picker offers.
const PICKER_MIME: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp"];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Index in [`COUNTS`] for new puzzles.
    pub count: u8,
    /// New puzzles deal their pieces turned.
    pub turned: bool,
    /// New puzzles show the finished picture faintly.
    pub ghost: bool,
    pub animations: bool,
    pub undo: bool,
    pub timer: bool,
    pub accent: Accent,
    /// The bar item shows how much is done.
    pub bar_progress: bool,
}

/// The index of the piece count closest to `n`.
pub fn count_index(n: u32) -> u8 {
    (0..COUNTS.len()).min_by_key(|i| u32::from(COUNTS[*i]).abs_diff(n)).unwrap_or(DEFAULT_COUNT) as u8
}

impl Settings {
    pub fn of(cfg: &mandara_config::ShellConfig) -> Self {
        let s = &cfg.plugins;
        let flag = |key: &str, default: bool| s.setting(ID, key, default);
        Self {
            // Studio's choices are text; a number works too.
            count: count_index(s.setting::<String>(ID, "pieces", String::new()).trim().parse().unwrap_or_else(|_| s.setting(ID, "pieces", u32::from(COUNTS[DEFAULT_COUNT])))),
            turned: flag("turned", false),
            ghost: flag("ghost", true),
            animations: flag("animations", true),
            undo: flag("undo", true),
            timer: flag("timer", true),
            accent: Accent::parse(&s.setting::<String>(ID, "accent", String::new())),
            bar_progress: flag("bar_progress", false),
        }
    }
}

/// A new puzzle asked for.
#[derive(Debug)]
struct Request {
    source: Source,
    count: u8,
    turned: bool,
}

impl Request {
    /// Makes the puzzle (blocking), and the copy `id` of a picture that has
    /// none yet.
    fn make(self, seed: u64, id: u64) -> Result<Made, String> {
        let picture = picture::read(&self.source)?;
        let grid = picture::grid_for(&picture, COUNTS[usize::from(self.count).min(COUNTS.len() - 1)]);
        let (copy, wrote) = match self.source {
            Source::Builtin => (None, None),
            // The copy is the whole picture: another cut leaves it alone.
            Source::Kept(id) => (Some(id), None),
            Source::File(_) => {
                picture::keep(&picture, &picture::kept_path(id))?;
                (Some(id), Some(id))
            }
        };
        Ok(Made { game: Game::new(self.count, grid, seed, self.turned), copy, wrote, picture })
    }
}

/// A puzzle fresh from the worker.
struct Made {
    game: Game,
    /// The private copy of its picture, and the one written for it.
    copy: Option<u64>,
    wrote: Option<u64>,
    /// The whole picture.
    picture: RgbImage,
}

/// Reads a save (blocking), and removes the copies it doesn't name: left
/// behind if the shell ended between a new puzzle and its save. Nothing is
/// made before the save is read, so no copy here is a new one.
fn read_save(bytes: &[u8]) -> Option<Loaded> {
    let loaded = save::parse(bytes);
    picture::forget_others(loaded.as_ref().and_then(|(saved, _)| saved.as_ref()).and_then(|s| s.copy));
    loaded
}

/// Where a view that draws pieces sits.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum On {
    Panel,
    Sidebar,
    Desktop,
}

/// The surfaces open now. A closed panel or sidebar keeps its view and
/// never draws it again, so the view can't say itself that it is done.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub panel: bool,
    pub sidebar: bool,
}

impl Open {
    pub fn now(cx: &App) -> Self {
        Self { panel: attention::panel_open(ID, cx), sidebar: crate::state::shell(cx).read(cx).sidebar_visible() || crate::state::config(cx).read(cx).get().sidebar.pinned() }
    }

    pub fn shows(self, on: On) -> bool {
        match on {
            On::Panel => self.panel,
            On::Sidebar => self.sidebar,
            // A widget's view goes with its surface.
            On::Desktop => true,
        }
    }
}

/// A view on show and the device px it draws a cell at.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Need {
    view: EntityId,
    cell: u32,
    on: On,
}

/// Forgets the needs `keep` refuses; whether that was the last of them.
fn drop_needs(needs: &mut SmallVec<[Need; 3]>, keep: impl Fn(&Need) -> bool) -> bool {
    let was = needs.len();
    needs.retain(|n| keep(n));
    was > 0 && needs.is_empty()
}

pub struct Jigsaw {
    pub loaded: bool,
    loading: bool,
    pub game: Option<Game>,
    /// The private copy of its picture (`None`: the bundled one).
    copy: Option<u64>,
    /// Copies of earlier pictures the save on disk may still name.
    leftovers: Vec<PathBuf>,
    pub ghost: bool,
    pub stats: [Stats; RECORDS],
    pub clock: PlayClock,
    attention: Attention,
    pub new_best: bool,
    pub settings: Settings,
    /// Counts puzzles: work done for another one is stale, and so is a
    /// piece a view holds.
    pub epoch: u64,
    /// New puzzles being made.
    jobs: Jobs<Request>,
    /// The piece count and the turning last asked for.
    pub asked: (u8, bool),
    /// The file picker is open.
    picking: bool,
    /// Why the last picture couldn't be used.
    pub error: Option<SharedString>,
    pub sheet: Option<Sheet>,
    /// Pieces are being cut.
    cutting: bool,
    /// The puzzle's copy of its picture is gone.
    pub missing: bool,
    /// The picture of a puzzle just made, until its pieces are cut.
    fresh: Option<RgbImage>,
    /// Views on show and the device px they draw a cell at.
    needs: SmallVec<[Need; 3]>,
    release: Option<Task<()>>,
    saver: Saver,
}

impl Persist for Jigsaw {
    fn saver(&mut self) -> &mut Saver {
        &mut self.saver
    }

    fn snapshot(&self) -> Vec<u8> {
        save::to_bytes(self.game.as_ref().map(|g| (g, self.copy, self.ghost, self.clock.elapsed_ms(Instant::now()))), &self.stats)
    }

    fn file(&self) -> PathBuf {
        save_io::path(FILE)
    }

    fn leftovers(&mut self) -> Option<&mut Vec<PathBuf>> {
        Some(&mut self.leftovers)
    }
}

impl Played for Jigsaw {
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
            save_io::load(FILE, read_save, cx, Self::on_loaded);
        }
    }

    /// Time counts from the first piece moved.
    fn under_way(&self) -> bool {
        self.game.as_ref().is_some_and(|g| g.moves > 0 && !g.won())
    }
}

impl Jigsaw {
    pub fn create(cx: &mut App) -> Entity<Self> {
        let settings = Settings::of(crate::state::config(cx).read(cx).get());
        cx.new(|cx| {
            cx.observe(&crate::state::config(cx), |m: &mut Self, store, cx| {
                let next = Settings::of(store.read(cx).get());
                if next != m.settings {
                    let was = std::mem::replace(&mut m.settings, next);
                    // An untouched puzzle follows the settings at once; one
                    // in play stays as it is until the next one.
                    if (was.count, was.turned) != (next.count, next.turned) && !m.making() && m.game.as_ref().is_some_and(|g| g.moves == 0) {
                        m.again(next.count, next.turned, cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            attention::follow_panel(cx);
            cx.observe(&crate::state::shell(cx), |m: &mut Self, _, cx| {
                if !m.needs.is_empty() {
                    let open = Open::now(cx);
                    m.keep_needs(|n| open.shows(n.on), cx);
                }
            })
            .detach();
            Self::new(settings)
        })
    }

    fn new(settings: Settings) -> Self {
        Self {
            loaded: false,
            loading: false,
            game: None,
            copy: None,
            leftovers: Vec::new(),
            ghost: settings.ghost,
            stats: [Stats::default(); RECORDS],
            clock: PlayClock::default(),
            attention: Attention::default(),
            new_best: false,
            settings,
            epoch: 0,
            jobs: Jobs::default(),
            asked: (settings.count, settings.turned),
            picking: false,
            error: None,
            sheet: None,
            cutting: false,
            missing: false,
            fresh: None,
            needs: SmallVec::new(),
            release: None,
            saver: Saver::default(),
        }
    }

    fn on_loaded(&mut self, parsed: Option<Loaded>, cx: &mut Context<Self>) {
        self.loaded = true;
        if let Some((saved, stats)) = parsed {
            self.stats = stats;
            if let Some(saved) = saved {
                self.clock = PlayClock::starting_at(saved.elapsed_ms);
                (self.game, self.copy, self.ghost) = (Some(saved.game), saved.copy, saved.ghost);
                self.epoch += 1;
            }
        }
        match &self.game {
            Some(_) => self.cut(cx),
            None => self.start(Source::Builtin, self.settings.count, self.settings.turned, cx),
        }
        attention::sync(self);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.attention = Attention::default();
        if attention::sync(self) {
            save_io::changed(self, cx);
        }
        self.epoch += 1;
        self.jobs.forget_waiting();
        self.needs.clear();
        self.free(cx);
        save_io::flush_in_background(self, cx);
    }

    fn source(&self) -> Source {
        self.copy.map_or(Source::Builtin, Source::Kept)
    }

    /// The same picture again, with another cut.
    pub fn again(&mut self, count: u8, turned: bool, cx: &mut Context<Self>) {
        let source = if self.missing { Source::Builtin } else { self.source() };
        self.start(source, count, turned, cx);
    }

    /// Makes a new puzzle of `source` in the background; the one on the
    /// table stays until it is ready, and if the picture can't be used.
    /// Asked again meanwhile, only the newest request follows.
    pub fn start(&mut self, source: Source, count: u8, turned: bool, cx: &mut Context<Self>) {
        (self.error, self.asked) = (None, (count, turned));
        if let Some(job) = self.jobs.ask(Request { source, count, turned }) {
            self.make(job, cx);
        }
        cx.notify();
    }

    fn make(&mut self, job: Request, cx: &mut Context<Self>) {
        let (epoch, seed, id) = (self.epoch, super::super::rng::fresh_seed(), super::super::rng::fresh_seed());
        cx.spawn(async move |weak, cx| {
            let made = mandara_services::runtime::unblock(move || {
                let made = job.make(seed, id);
                // A photo's pixels are many times what the shell keeps.
                mandara_services::memory::request_trim();
                made
            })
            .await;
            let wrote = made.as_ref().ok().and_then(|m| m.wrote);
            let taken = weak.update(cx, |m, cx| m.made(epoch, made, cx)).unwrap_or(false);
            if let Some(id) = wrote.filter(|_| !taken) {
                mandara_services::runtime::unblock(move || {
                    let _ = std::fs::remove_file(picture::kept_path(id));
                })
                .await;
            }
        })
        .detach();
    }

    /// The puzzle asked for is there; whether it is the one on the table
    /// now. It isn't if another was asked for since, or the game was let go.
    fn made(&mut self, epoch: u64, made: Result<Made, String>, cx: &mut Context<Self>) -> bool {
        if let Some(next) = self.jobs.done() {
            self.make(next, cx);
            return false;
        }
        cx.notify();
        if self.epoch != epoch {
            return false;
        }
        match made {
            Ok(made) => {
                self.free(cx);
                self.install(made);
                self.cut(cx);
                save_io::changed(self, cx);
                true
            }
            Err(e) => {
                tracing::warn!("picture puzzle: {e}");
                self.error = Some(t("That picture can't be used").into());
                false
            }
        }
    }

    /// Puts a new puzzle on the table: a new epoch, so nothing held or being
    /// cut of the old one touches it. The old picture's copy goes with the
    /// next save, which no longer names it.
    fn install(&mut self, made: Made) {
        self.epoch += 1;
        if let Some(old) = self.copy.filter(|old| made.copy != Some(*old)) {
            self.leftovers.push(picture::kept_path(old));
        }
        (self.game, self.copy) = (Some(made.game), made.copy);
        self.ghost = self.settings.ghost;
        self.fresh = (!self.needs.is_empty()).then_some(made.picture);
        (self.missing, self.error, self.new_best) = (false, None, false);
        self.clock = PlayClock::default();
    }

    /// The message about the last picture was read.
    pub fn forget_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
    }

    /// A new puzzle is being prepared.
    pub fn making(&self) -> bool {
        self.jobs.busy()
    }

    /// Asks for a picture file, then makes a puzzle of it.
    pub fn pick(&mut self, count: u8, turned: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.picking, true) {
            return;
        }
        self.error = None;
        self.asked = (count, turned);
        let from_panel = self.attention.panel_open;
        cx.spawn(async move |weak, cx| {
            let picked = mandara_services::runtime::unblock(|| {
                let filter = mandara_services::file_chooser::Filter { name: t("Pictures"), mime_types: PICKER_MIME };
                mandara_services::file_chooser::open_file(t("Choose a picture"), &[filter], dirs::picture_dir().filter(|p| p.is_dir()))
            })
            .await;
            let _ = weak.update(cx, |m, cx| {
                m.picking = false;
                match picked {
                    Ok(Some(path)) => {
                        m.start(Source::File(path), count, turned, cx);
                        // The dialog took the keyboard, which closes a panel.
                        if from_panel && !m.attention.panel_open {
                            crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some(ID.into()), cx));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!("picture puzzle: file chooser: {e}");
                        m.error = Some(t("The file chooser couldn't be opened").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A puzzle of the wallpaper `monitor` shows.
    pub fn use_wallpaper(&mut self, count: u8, turned: bool, monitor: Option<&str>, cx: &mut Context<Self>) -> bool {
        let cfg = crate::state::config(cx).read(cx).get();
        self.asked = (count, turned);
        let Some(path) = mandara_config::desktop::effective_wallpaper(cfg.wallpaper.path.as_ref(), &cfg.wallpaper.variants, monitor, cfg.theme.mode.is_dark()) else {
            self.error = Some(t("No wallpaper is set").into());
            cx.notify();
            return false;
        };
        self.start(Source::File(path), count, turned, cx);
        true
    }

    /// A view is on show and draws a cell `cell` device px wide.
    pub fn need(&mut self, view: EntityId, cell: u32, on: On, cx: &mut Context<Self>) {
        self.release = None;
        match self.needs.iter_mut().find(|n| n.view == view) {
            Some(n) => n.cell = cell,
            None => self.needs.push(Need { view, cell, on }),
        }
        self.cut(cx);
    }

    pub fn needed_at(&self, view: EntityId, cell: u32) -> bool {
        self.needs.iter().any(|n| n.view == view && n.cell == cell)
    }

    /// A view closed; the last one leaves the pieces to be freed.
    pub fn unneed(&mut self, view: EntityId, cx: &mut Context<Self>) {
        self.keep_needs(|n| n.view != view, cx);
    }

    fn keep_needs(&mut self, keep: impl Fn(&Need) -> bool, cx: &mut Context<Self>) {
        if drop_needs(&mut self.needs, keep) {
            self.release = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(RELEASE_AFTER).await;
                let _ = weak.update(cx, |m, cx| {
                    m.release = None;
                    m.free(cx);
                });
            }));
        }
    }

    /// Cuts the pieces unless they are there large enough, one sheet at a
    /// time: what is wanted by the time it lands is looked at again then.
    fn cut(&mut self, cx: &mut Context<Self>) {
        let Some(g) = &self.game else { return };
        let Some(wanted) = self.needs.iter().map(|n| n.cell).max() else { return };
        let (grid, seed, epoch) = ((g.cols, g.rows), g.seed, self.epoch);
        let cell = picture::sheet_cell(grid, wanted);
        if self.cutting || self.missing || self.sheet.as_ref().is_some_and(|s| s.cell >= cell) {
            return;
        }
        self.cutting = true;
        let (fresh, source) = (self.fresh.take(), self.source());
        cx.spawn(async move |weak, cx| {
            let sheet = mandara_services::runtime::unblock(move || {
                let whole = match fresh {
                    Some(p) => p,
                    None => picture::read(&source)?,
                };
                Ok::<_, String>(picture::cut(&picture::crop(whole, grid), grid, seed, cell))
            })
            .await;
            let _ = weak.update(cx, |m, cx| {
                if let Some(sheet) = m.landed(epoch, sheet) {
                    m.free(cx);
                    m.sheet = Some(sheet);
                }
                m.cut(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The pieces cut for puzzle `epoch` are there: the sheet to draw from,
    /// unless another puzzle is on the table by now or nobody looks any
    /// more (it isn't worth a texture).
    fn landed(&mut self, epoch: u64, sheet: Result<Sheet, String>) -> Option<Sheet> {
        self.cutting = false;
        if self.epoch != epoch {
            return None;
        }
        match sheet {
            Ok(sheet) => (!self.needs.is_empty()).then_some(sheet),
            Err(e) => {
                tracing::warn!("picture puzzle: {e}");
                self.missing = true;
                None
            }
        }
    }

    /// Frees the pieces' pixels and their texture.
    fn free(&mut self, cx: &mut Context<Self>) {
        self.fresh = None;
        if let Some(sheet) = self.sheet.take() {
            cx.drop_image(sheet.image, None);
            mandara_services::memory::request_trim();
        }
    }

    /// Puts a piece (and all it is joined with) down with its centre at
    /// `to`.
    pub fn put(&mut self, piece: usize, to: (i32, i32), cx: &mut Context<Self>) -> Option<Dropped> {
        self.play(|g| g.put(piece, to), cx)
    }

    pub fn turn(&mut self, piece: usize, cx: &mut Context<Self>) -> Option<Dropped> {
        self.play(|g| g.turned.then(|| g.turn(piece)).flatten(), cx)
    }

    pub fn to_tray(&mut self, piece: usize, slot: usize, cx: &mut Context<Self>) -> bool {
        self.play(|g| g.to_tray(piece, slot).then_some(Dropped::default()), cx).is_some()
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        self.settings.undo && self.play(|g| g.take_back().then_some(Dropped::default()), cx).is_some()
    }

    fn play(&mut self, act: impl FnOnce(&mut Game) -> Option<Dropped>, cx: &mut Context<Self>) -> Option<Dropped> {
        self.error = None;
        let g = self.game.as_mut()?;
        let was_won = g.won();
        let done = act(g)?;
        let record = record(g.count, g.turned);
        if g.moves > 0 && !std::mem::replace(&mut g.counted, true) {
            self.stats[record].played = self.stats[record].played.saturating_add(1);
        }
        let won = !was_won && self.game.as_ref().is_some_and(Game::won);
        attention::sync(self);
        if won {
            self.new_best = self.stats[record].record_win(self.clock.elapsed_ms(Instant::now()));
        }
        save_io::changed(self, cx);
        cx.notify();
        Some(done)
    }

    pub fn toggle_ghost(&mut self, cx: &mut Context<Self>) {
        self.ghost = !self.ghost;
        save_io::changed(self, cx);
        cx.notify();
    }

    pub fn can_undo(&self) -> bool {
        self.settings.undo && self.game.as_ref().is_some_and(Game::can_undo)
    }

    /// The records of the kind of puzzle on the table.
    pub fn records(&self) -> Stats {
        self.game.as_ref().map_or_else(Stats::default, |g| self.stats[record(g.count, g.turned)])
    }

    /// A summary for `mandara msg picture-puzzle status`: every piece with
    /// its number (counted in reading order from 1), where it lies in cells
    /// of the picture (`1,1` is the first place) and its quarter turns.
    pub fn status(&self) -> serde_json::Value {
        let Some(g) = &self.game else { return serde_json::json!({ "loaded": self.loaded, "making": self.making(), "error": self.error.as_deref() }) };
        let place = |v: i32| f64::from(v + CELL / 2) / f64::from(CELL);
        let pieces: Vec<serde_json::Value> = g
            .pieces
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (state, at) = match p.place {
                    Place::Tray => ("tray", None),
                    Place::Table => ("table", Some(g.centre(i))),
                    Place::Placed => ("placed", Some(g.centre(i))),
                };
                serde_json::json!({ "piece": i + 1, "state": state, "at": at.map(|(x, y)| [place(x), place(y)]), "turns": p.turn, "joined": g.members(i).count() })
            })
            .collect();
        serde_json::json!({
            "columns": g.cols,
            "rows": g.rows,
            "count": g.len(),
            "placed": g.placed(),
            "solved": g.won(),
            "turned": g.turned,
            "picture": if self.copy.is_none() { "built-in" } else { "own copy" },
            "picture_missing": self.missing,
            "making": self.making(),
            "error": self.error.as_deref(),
            "moves": g.moves,
            "elapsed_ms": self.clock.elapsed_ms(Instant::now()),
            "clock_running": self.clock.running(),
            "sheet_px": self.sheet.as_ref().map(|s| [s.size.0, s.size.1]),
            "stats": self.records(),
            "tray": g.tray.iter().map(|p| p + 1).collect::<Vec<_>>(),
            "pieces": pieces,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jigsaw() -> Jigsaw {
        Jigsaw::new(Settings::of(&mandara_config::ShellConfig::default()))
    }

    fn picture() -> RgbImage {
        RgbImage::from_pixel(60, 40, image::Rgb([9, 90, 200]))
    }

    fn puzzle(count: u8, grid: (u8, u8), copy: Option<u64>) -> Made {
        Made { game: Game::new(count, grid, 1, false), copy, wrote: copy, picture: picture() }
    }

    /// Views drop the piece they hold when the epoch changes; it changed
    /// only when a new puzzle was asked for, not when it arrived.
    #[test]
    fn a_new_puzzle_is_a_new_epoch_the_moment_it_lies_on_the_table() {
        let mut m = jigsaw();
        m.install(puzzle(5, (20, 15), None));
        let large = m.epoch;
        (m.missing, m.error, m.new_best) = (true, Some("no".into()), true);
        m.install(puzzle(0, (4, 3), None));
        assert_ne!(m.epoch, large);
        assert_eq!((m.missing, m.error.is_some(), m.new_best, m.clock), (false, false, false, PlayClock::default()));
    }

    #[test]
    fn pieces_cut_from_the_old_picture_never_reach_the_new_puzzle() {
        let mut m = jigsaw();
        m.needs.push(Need { view: EntityId::from(1), cell: 10, on: On::Panel });
        m.install(puzzle(1, (6, 4), Some(1)));
        let old = m.epoch;
        let sheet = || picture::cut(&picture(), (6, 4), 1, 10);
        m.cutting = true;
        assert!(m.landed(old, Ok(sheet())).is_some() && !m.cutting);
        // A new puzzle lands while the old one is being cut.
        m.cutting = true;
        m.install(puzzle(1, (6, 4), Some(2)));
        assert!(m.landed(old, Ok(sheet())).is_none() && !m.cutting, "dropped, and the new one may be cut");
        // Nor does the old picture being gone say anything about the new.
        assert!(m.landed(old, Err("gone".into())).is_none() && !m.missing);
        assert!(m.landed(m.epoch, Err("gone".into())).is_none() && m.missing);
        m.needs.clear();
        assert!(m.landed(m.epoch, Ok(sheet())).is_none(), "nobody looks any more");
    }

    #[test]
    fn an_old_copy_waits_for_the_save_and_the_same_picture_keeps_its_own() {
        let mut m = jigsaw();
        m.install(puzzle(1, (6, 4), Some(7)));
        assert!(m.leftovers.is_empty());
        m.install(Made { wrote: None, ..puzzle(2, (8, 6), Some(7)) });
        assert_eq!((m.copy, m.leftovers.len()), (Some(7), 0), "the same picture cut anew");
        m.install(puzzle(2, (8, 6), Some(8)));
        assert_eq!(m.leftovers, [picture::kept_path(7)]);
        m.install(puzzle(2, (8, 6), None));
        assert_eq!((m.copy, m.leftovers.len()), (None, 2), "the bundled picture needs none");
        assert_eq!(m.leftovers[1], picture::kept_path(8));
    }

    #[test]
    fn only_a_picture_from_a_file_is_copied() {
        let made = Request { source: Source::Builtin, count: 1, turned: false }.make(3, 4).unwrap();
        assert_eq!((made.copy, made.wrote, made.game.seed), (None, None, 3));
        let gone = Request { source: Source::File("/nowhere/a.jpg".into()), count: 1, turned: false }.make(3, 4);
        assert!(gone.is_err() && !picture::kept_path(4).exists());
    }

    #[test]
    fn any_number_finds_the_closest_count() {
        assert_eq!(count_index(0), 0);
        assert_eq!(COUNTS.map(|c| count_index(c.into())), [0, 1, 2, 3, 4, 5]);
        assert_eq!(count_index(100), 3);
        assert_eq!(count_index(9_999), 5);
    }

    #[test]
    fn a_closed_panel_or_sidebar_lets_go_of_the_pieces() {
        let need = |id, on| Need { view: EntityId::from(id), cell: 40, on };
        let mut needs: SmallVec<[Need; 3]> = SmallVec::from_iter([need(1, On::Panel), need(2, On::Sidebar), need(3, On::Desktop)]);
        let step = |needs: &mut SmallVec<[Need; 3]>, panel, sidebar| drop_needs(needs, |n| Open { panel, sidebar }.shows(n.on));
        assert!(!step(&mut needs, true, true));
        assert_eq!(needs.len(), 3);
        assert!(!step(&mut needs, false, true));
        assert!(!step(&mut needs, false, false), "a widget still shows them");
        assert_eq!(needs.as_slice(), [need(3, On::Desktop)]);
        assert!(drop_needs(&mut needs, |n| n.view != EntityId::from(3)), "the last view to go frees them");
        assert!(!drop_needs(&mut needs, |_| false), "and only once");
    }
}
