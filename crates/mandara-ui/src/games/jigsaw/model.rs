//! The shell's picture puzzle: one table shared by the panel, the sidebar
//! card and the desktop widget, its records, settings, play clock and
//! saving, and the one sheet of cut pieces they all draw from.
//!
//! The sheet is cut on the blocking pool at the size the largest view on
//! show draws it, once, and freed (memory and texture) shortly after the
//! last view closes. One puzzle is made and one sheet cut at a time;
//! results of work for an older puzzle are dropped.
//!
//! A puzzle of an online photo asks for it when the puzzle is started, and
//! only then: a saved one has its own copy, and nothing is fetched ahead.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, Entity, EntityId, SharedString, Task};
use image::RgbImage;
use mandara_services::commons::{self, Credit, Failure, Photo, Subject};
use smallvec::SmallVec;

use super::super::Accent;
use super::super::attention::{self, Attention, Played};
use super::super::clock::PlayClock;
use super::super::dealt::outdated;
use super::super::jobs::Jobs;
use super::super::save_io::{self, Persist, Saver};
use super::board::{CELL, COUNTS, DEFAULT_COUNT, Dropped, Game, Place, Stats};
use super::picture::{self, Sheet, Source, Whole};
use super::save::{self, Loaded, RECORDS, record};
use crate::wallpaper::Unfit;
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
    /// What a new puzzle shows unless a picture is picked.
    pub picture: NewPicture,
    /// What online photos show.
    pub subject: Subject,
}

/// The `picture` setting.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum NewPicture {
    #[default]
    Online,
    /// The one that ships with the game.
    Builtin,
    Wallpaper,
    /// One to choose.
    Own,
}

impl NewPicture {
    pub const ALL: [Self; 4] = [Self::Online, Self::Builtin, Self::Wallpaper, Self::Own];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Builtin => "built-in",
            Self::Wallpaper => "wallpaper",
            Self::Own => "own",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == s.trim())
    }
}

/// The index of the piece count closest to `n`.
pub fn count_index(n: u32) -> u8 {
    (0..COUNTS.len()).min_by_key(|i| u32::from(COUNTS[*i]).abs_diff(n)).unwrap_or(DEFAULT_COUNT) as u8
}

/// How a puzzle is cut.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Cut {
    /// Index in [`COUNTS`].
    pub count: u8,
    pub turned: bool,
    /// Picked in the game. Else it is what the settings say once the puzzle
    /// lies on the table.
    pub picked: bool,
}

impl Cut {
    pub fn now(self, settings: &Settings) -> Self {
        if self.picked { self } else { settings.cut() }
    }

    /// A puzzle of `picture`, cut so.
    fn deal(self, picture: &RgbImage, seed: u64) -> Game {
        let grid = picture::grid_for(picture, COUNTS[usize::from(self.count).min(COUNTS.len() - 1)]);
        let mut game = Game::new(self.count, grid, seed, self.turned);
        game.picked = self.picked;
        game
    }
}

impl Settings {
    pub fn cut(&self) -> Cut {
        Cut { count: self.count, turned: self.turned, picked: false }
    }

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
            picture: NewPicture::parse(&s.setting::<String>(ID, "picture", String::new())).unwrap_or_default(),
            subject: Subject::parse(&s.setting::<String>(ID, "subject", String::new())).unwrap_or_default(),
        }
    }
}

/// The picture a new puzzle is to show.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Want {
    /// One that is here, with whose it is.
    Here(Source, Option<Credit>),
    Online(Subject),
}

/// A new puzzle asked for.
#[derive(Debug)]
struct Request {
    want: Want,
    cut: Cut,
}

/// What the table shows instead of the photo asked for, and why.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Instead {
    /// The first puzzle has the built-in picture.
    OfflineMode,
    NoPhoto,
    /// The puzzle that was there stays as it was.
    KeptOffline,
    Kept,
}

impl Instead {
    pub fn message(self) -> &'static str {
        match self {
            Self::OfflineMode => t("Offline mode is on, so here is the built-in picture"),
            Self::NoPhoto => t("No online photo right now, so here is the built-in picture"),
            Self::KeptOffline => t("Offline mode is on, so your puzzle stays"),
            Self::Kept => t("No online photo right now, so your puzzle stays"),
        }
    }
}

/// Why no puzzle was made.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// The picture can't be used.
    Picture(Unfit),
    /// No photo was to be had, and there is a puzzle to go on with.
    Photo(Instead),
}

impl Request {
    /// Makes the puzzle (blocking), and the copy `id` of a picture that has
    /// none yet. `photo` is what came of looking for an online one; without
    /// it the first puzzle shows the built-in picture and says so, and one
    /// already `there` is left alone.
    fn make(self, seed: u64, id: u64, photo: Option<Result<Photo, Failure>>, there: bool, cancel: &AtomicBool) -> Result<Made, Refused> {
        let keep = |picture: &RgbImage| picture::keep(picture, id);
        let wallpaper = matches!(self.want, Want::Here(Source::Wallpaper(_), _));
        let (picture, copy, wrote, credit, instead) = match self.want {
            Want::Here(source, credit) => {
                let picture = picture::read(&source, cancel).map_err(Refused::Picture)?;
                let (copy, wrote) = match source {
                    Source::Builtin => (None, None),
                    // The copy is the whole picture: another cut leaves it
                    // alone.
                    Source::Kept(id) => (Some(id), None),
                    Source::File(_) | Source::Wallpaper(_) => {
                        keep(&picture).map_err(|e| Refused::Picture(e.into()))?;
                        (Some(id), Some(id))
                    }
                };
                (picture, copy, wrote, credit, None)
            }
            Want::Online(_) => {
                let photo = photo.unwrap_or(Err(Failure::Cancelled));
                let offline = matches!(photo, Err(Failure::Offline));
                let kept = photo.map_err(|e| e.to_string()).and_then(|photo| {
                    let picture = picture::read_photo(&photo.bytes)?;
                    keep(&picture)?;
                    Ok((picture, photo.credit))
                });
                match kept {
                    Ok((picture, credit)) => (picture, Some(id), Some(id), Some(credit), None),
                    Err(e) => {
                        tracing::info!("picture puzzle: {e}");
                        if there {
                            return Err(Refused::Photo(if offline { Instead::KeptOffline } else { Instead::Kept }));
                        }
                        let instead = if offline { Instead::OfflineMode } else { Instead::NoPhoto };
                        (picture::read(&Source::Builtin, cancel).map_err(Refused::Picture)?, None, None, None, Some(instead))
                    }
                }
            }
        };
        Ok(Made { game: self.cut.deal(&picture, seed), copy, wrote, credit, wallpaper, instead, picture })
    }
}

/// A puzzle fresh from the worker.
struct Made {
    game: Game,
    /// The private copy of its picture, and the one written for it.
    copy: Option<u64>,
    wrote: Option<u64>,
    credit: Option<Credit>,
    wallpaper: bool,
    instead: Option<Instead>,
    /// The whole picture.
    picture: RgbImage,
}

/// The puzzle on its way: it can be called off at any moment.
struct Making {
    cancel: Arc<AtomicBool>,
    /// An online photo's: ends the wait at once; the request itself ends
    /// soon after.
    photo: Option<async_channel::Sender<Result<Photo, Failure>>>,
}

impl Making {
    fn call_off(self) {
        commons::call_off(&self.cancel);
        if let Some(photo) = self.photo {
            let _ = photo.try_send(Err(Failure::Cancelled));
        }
    }
}

/// How the first puzzle ever comes to the table.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum First {
    /// It is there, on its way, or was called off.
    Not,
    /// Nobody asked for a puzzle: a card or a widget waits with the choices,
    /// and Commons isn't asked for a photo.
    Waits,
    Online,
    Builtin,
    Wallpaper,
}

/// Reads a save (blocking), and removes the copies it doesn't name: left
/// behind if the shell ended between a new puzzle and its save. A save that
/// can't be read is set aside, or stays, with its picture: someone may put it
/// back.
fn read_save(bytes: &[u8]) -> Option<Loaded> {
    let loaded = save::parse(bytes)?;
    if let Some(aside) = save_io::set_aside(&save_io::path(FILE), bytes) {
        picture::forget_others(loaded.0.as_ref().and_then(|s| s.copy), &aside);
    }
    Some(loaded)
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

/// The finished picture's fade over its pieces.
const REVEAL: Duration = Duration::from_millis(700);

/// What the table is drawn from: the pieces, or the picture once it is
/// whole.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Draw {
    Pieces,
    Whole,
}

enum Drawn {
    Pieces(Sheet),
    Whole(Whole),
}

/// A sheet cut at this many times the size needed is cut again: it takes
/// ten times the room.
const TOO_LARGE: u32 = 3;

/// A view on show and the device px it draws a cell of this puzzle at (0:
/// it hasn't seen the puzzle yet).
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
    pub copy: Option<u64>,
    /// Whose photo it is, if it was found online.
    pub credit: Option<Credit>,
    /// The picture on the table was the wallpaper.
    pub wallpaper: bool,
    /// The photo asked for wasn't to be had (until the next move).
    pub instead: Option<Instead>,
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
    on_its_way: Option<Making>,
    /// A first puzzle was dealt, or called off.
    begun: bool,
    /// The first photo was called off: only someone asking starts another.
    declined: bool,
    /// The cut last asked for.
    pub asked: Cut,
    /// The file picker is open.
    picking: bool,
    /// Why the last picture couldn't be used.
    pub error: Option<SharedString>,
    pub sheet: Option<Sheet>,
    /// The finished picture, which takes the pieces' place.
    pub whole: Option<Whole>,
    /// Since when it fades in over them, and what lets go of them after.
    fade: Option<(Instant, Task<()>)>,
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
        save::to_bytes(self.game.as_ref().map(|game| save::Table { game, copy: self.copy, credit: self.credit.as_ref(), wallpaper: self.wallpaper, ghost: self.ghost, elapsed_ms: self.clock.elapsed_ms(Instant::now()) }), &self.stats, self.declined)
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

    fn panel(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            self.ensure_loaded(cx);
            self.begin(cx);
        }
    }
}

impl Jigsaw {
    pub fn create(cx: &mut App) -> Entity<Self> {
        let settings = Settings::of(crate::state::config(cx).read(cx).get());
        cx.new(|cx| {
            cx.observe(&crate::state::config(cx), |m: &mut Self, store, cx| {
                let next = Settings::of(store.read(cx).get());
                if next != m.settings {
                    m.settings = next;
                    m.follow_settings(cx);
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
            cx.observe_global::<crate::sidebar_tabs::TabShown>(|m, cx| {
                // The card that is on show says so again as it is drawn.
                if m.needs.iter().any(|n| n.on == On::Sidebar) {
                    m.keep_needs(|n| n.on != On::Sidebar, cx);
                    cx.notify();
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
            credit: None,
            wallpaper: false,
            instead: None,
            leftovers: Vec::new(),
            ghost: settings.ghost,
            stats: [Stats::default(); RECORDS],
            clock: PlayClock::default(),
            attention: Attention::default(),
            new_best: false,
            settings,
            epoch: 0,
            jobs: Jobs::default(),
            on_its_way: None,
            begun: false,
            declined: false,
            asked: settings.cut(),
            picking: false,
            error: None,
            sheet: None,
            whole: None,
            fade: None,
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
        if let Some((saved, stats, declined)) = parsed {
            (self.stats, self.declined) = (stats, declined);
            if let Some(saved) = saved {
                self.clock = PlayClock::starting_at(saved.elapsed_ms);
                (self.game, self.copy, self.credit, self.wallpaper, self.ghost) = (Some(saved.game), saved.copy, saved.credit, saved.wallpaper, saved.ghost);
                self.epoch += 1;
            }
        }
        self.follow_settings(cx);
        self.cut(cx);
        attention::sync(self, cx);
        cx.notify();
        // After the commands that waited for the save: one of them may say
        // which puzzle comes first.
        let model = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = model.update(cx, Self::begin);
        });
    }

    /// Cuts the puzzle on the table anew if the settings ask for another cut
    /// than it was dealt with. One on its way is cut as they say by then.
    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let cut = self.settings.cut();
        if !self.making() && self.game.as_ref().is_some_and(|g| outdated(g, (cut.count, cut.turned))) {
            self.again(cut, cx);
        }
    }

    fn first(&self, opened: bool) -> First {
        if !self.loaded || self.begun || self.game.is_some() || self.making() {
            First::Not
        } else {
            match self.settings.picture {
                NewPicture::Builtin => First::Builtin,
                NewPicture::Wallpaper => First::Wallpaper,
                NewPicture::Online if opened && !self.declined => First::Online,
                NewPicture::Online | NewPicture::Own => First::Waits,
            }
        }
    }

    /// Deals the first puzzle once the game is opened.
    fn begin(&mut self, cx: &mut Context<Self>) {
        // Someone opened the game's own panel. A sidebar that comes into
        // sight with its card isn't that, nor a panel floating since login.
        let opened = crate::state::shell(cx).read(cx).panel.as_deref() == Some(ID);
        let cut = self.settings.cut();
        match self.first(opened) {
            First::Not | First::Waits => {}
            First::Online => self.start_online(self.settings.subject, cut, cx),
            First::Builtin => self.start(Source::Builtin, cut, cx),
            First::Wallpaper => {
                self.begun = true;
                self.use_wallpaper(cut, crate::outputs::focused_monitor(cx).as_deref(), cx);
            }
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.call_off();
        commons::forget();
        attention::stop(self, cx);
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
    pub fn again(&mut self, cut: Cut, cx: &mut Context<Self>) {
        let want = if self.missing { Want::Here(Source::Builtin, None) } else { Want::Here(self.source(), self.credit.clone()) };
        self.ask(want, cut, cx);
    }

    /// The next puzzle when nobody says of what: a picture of your own
    /// stays, else what the settings say. Whether one is on its way, or the
    /// file chooser that leads to it.
    pub fn next(&mut self, cut: Cut, cx: &mut Context<Self>) -> bool {
        let own = self.copy.is_some() && self.credit.is_none() && !self.wallpaper && !self.missing;
        if own {
            self.again(cut, cx);
            return true;
        }
        match self.settings.picture {
            NewPicture::Online => self.start_online(self.subject(), cut, cx),
            NewPicture::Builtin => self.start(Source::Builtin, cut, cx),
            NewPicture::Wallpaper => return self.use_wallpaper(cut, crate::outputs::focused_monitor(cx).as_deref(), cx),
            NewPicture::Own => return self.pick(cut, cx),
        }
        true
    }

    /// The subject of the photo on the table, else the one in the settings.
    pub fn subject(&self) -> Subject {
        self.credit.as_ref().map_or(self.settings.subject, |c| c.subject)
    }

    /// Makes a new puzzle of `source` in the background; the one on the
    /// table stays until it is ready, and if the picture can't be used.
    /// Asked again meanwhile, only the newest request follows.
    pub fn start(&mut self, source: Source, cut: Cut, cx: &mut Context<Self>) {
        self.ask(Want::Here(source, None), cut, cx);
    }

    /// [`Self::start`] with a photo from Wikimedia Commons, or the built-in
    /// picture if there is none to be had.
    pub fn start_online(&mut self, subject: Subject, cut: Cut, cx: &mut Context<Self>) {
        self.ask(Want::Online(subject), cut, cx);
    }

    fn ask(&mut self, want: Want, cut: Cut, cx: &mut Context<Self>) {
        (self.error, self.asked, self.begun) = (None, cut, true);
        // What is still on its way is no longer wanted.
        self.call_off();
        if let Some(job) = self.jobs.ask(Request { want, cut }) {
            self.make(job, cx);
        }
        cx.notify();
    }

    fn make(&mut self, job: Request, cx: &mut Context<Self>) {
        let (epoch, seed, id) = (self.epoch, super::super::rng::fresh_seed(), super::super::rng::fresh_seed());
        let cancel = Arc::new(AtomicBool::new(false));
        let mut making = Making { cancel: cancel.clone(), photo: None };
        let photo = match job.want {
            Want::Here(..) => None,
            Want::Online(subject) => {
                let (done, photo) = async_channel::bounded(1);
                let cancel = cancel.clone();
                making.photo = Some(done.clone());
                cx.background_executor()
                    .spawn(mandara_services::runtime::unblock(move || {
                        let _ = done.try_send(commons::photo(subject, picture::KEEP_PX, seed, &cancel));
                    }))
                    .detach();
                Some(photo)
            }
        };
        self.on_its_way = Some(making);
        cx.spawn(async move |weak, cx| {
            let photo = match photo {
                Some(photo) => Some(photo.recv().await.unwrap_or(Err(Failure::Cancelled))),
                None => None,
            };
            // Not read before: the table may have changed meanwhile.
            let there = weak.update(cx, |m, _| m.game.is_some() && !m.missing).unwrap_or(false);
            let wanted = cancel.clone();
            let called_off = move || cancel.load(Ordering::Relaxed);
            if called_off() || matches!(photo, Some(Err(Failure::Cancelled))) {
                let _ = weak.update(cx, |m, cx| m.called_off(cx));
                return;
            }
            let made = mandara_services::runtime::unblock(move || {
                let made = job.make(seed, id, photo, there, &wanted);
                // A photo's pixels are many times what the shell keeps.
                mandara_services::memory::request_trim();
                made
            })
            .await;
            let wrote = made.as_ref().ok().and_then(|m| m.wrote);
            let taken = weak
                .update(cx, |m, cx| {
                    // Too late to stop the work, not to leave the table alone.
                    if called_off() {
                        m.called_off(cx);
                        return false;
                    }
                    m.made(epoch, made, cx)
                })
                .unwrap_or(false);
            if let Some(id) = wrote.filter(|_| !taken) {
                mandara_services::runtime::unblock(move || {
                    let _ = std::fs::remove_file(picture::kept_path(id));
                })
                .await;
            }
        })
        .detach();
    }

    /// Calls off the puzzle on its way, if one is.
    fn call_off(&mut self) {
        if let Some(making) = self.on_its_way.take() {
            making.call_off();
        }
    }

    /// Stops making a new puzzle; the one on the table stays.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.jobs.forget_waiting();
        if self.game.is_none() && self.fetching() {
            self.declined = true;
            save_io::changed(self, cx);
        }
        self.call_off();
        cx.notify();
    }

    /// A photo is on its way.
    pub fn fetching(&self) -> bool {
        self.on_its_way.as_ref().is_some_and(|m| m.photo.is_some())
    }

    /// The puzzle was called off: what was asked for since comes next.
    fn called_off(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.jobs.done() {
            self.make(next, cx);
        }
        cx.notify();
    }

    /// The puzzle asked for is there; whether it is the one on the table
    /// now. It isn't if another was asked for since, or the game was let go.
    fn made(&mut self, epoch: u64, made: Result<Made, Refused>, cx: &mut Context<Self>) -> bool {
        self.on_its_way = None;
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
                attention::sync(self, cx);
                save_io::changed(self, cx);
                true
            }
            Err(Refused::Photo(instead)) => {
                self.instead = Some(instead);
                // The settings may have changed while it was looked for.
                self.follow_settings(cx);
                false
            }
            Err(Refused::Picture(e)) => {
                tracing::warn!("picture puzzle: {e}");
                self.error = Some(match e {
                    Unfit::TooLarge(_) => t("That picture is too large"),
                    Unfit::Unusable(_) => t("That picture can't be used"),
                }.into());
                false
            }
        }
    }

    /// Puts a new puzzle on the table: a new epoch, so nothing held or being
    /// cut of the old one touches it. The old picture's copy goes with the
    /// next save, which no longer names it.
    fn install(&mut self, mut made: Made) {
        self.epoch += 1;
        self.declined = false;
        // The settings changed while it was made.
        let cut = self.settings.cut();
        if outdated(&made.game, (cut.count, cut.turned)) {
            made.game = cut.deal(&made.picture, made.game.seed);
        }
        if let Some(old) = self.copy.filter(|old| made.copy != Some(*old)) {
            self.leftovers.push(picture::kept_path(old));
        }
        // Another cut of the same copy is still what it was.
        self.wallpaper = made.wallpaper || self.wallpaper && made.copy.is_some() && made.copy == self.copy;
        (self.game, self.copy, self.credit, self.instead) = (Some(made.game), made.copy, made.credit, made.instead);
        self.ghost = self.settings.ghost;
        // The views say anew how large they draw this grid.
        self.needs.iter_mut().for_each(|n| n.cell = 0);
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

    /// Asks for a picture file, then makes a puzzle of it. `false`: it is
    /// being asked for already.
    pub fn pick(&mut self, cut: Cut, cx: &mut Context<Self>) -> bool {
        if std::mem::replace(&mut self.picking, true) {
            return false;
        }
        self.error = None;
        self.asked = cut;
        let from_panel = self.attention.panel_open;
        let from_sidebar = crate::state::shell(cx).read(cx).sidebar_visible();
        // The dialog takes the keyboard, which closes a panel or a sidebar:
        // the game stays until the picture picked is on the table.
        super::super::hold::<Self>(cx);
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
                        m.start(Source::File(path), cut, cx);
                        // Back to where it was picked.
                        crate::state::shell(cx).update(cx, |s, cx| {
                            if from_panel && s.panel.as_deref() != Some(ID) {
                                s.set_panel(Some(ID.into()), cx);
                            } else if from_sidebar && !s.sidebar_visible() {
                                s.set_sidebar(true, cx);
                            }
                        });
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!("picture puzzle: file chooser: {e}");
                        m.error = Some(t("The file chooser couldn't be opened").into());
                    }
                }
                cx.notify();
            });
            cx.update(super::super::let_go::<Self>);
        })
        .detach();
        true
    }

    /// A puzzle of the wallpaper `monitor` shows.
    pub fn use_wallpaper(&mut self, cut: Cut, monitor: Option<&str>, cx: &mut Context<Self>) -> bool {
        let cfg = crate::state::config(cx).read(cx).get();
        self.asked = cut;
        let Some(path) = mandara_config::desktop::effective_wallpaper(cfg.wallpaper.path.as_ref(), &cfg.wallpaper.variants, monitor, cfg.theme.mode.is_dark()) else {
            self.error = Some(t("No wallpaper is set").into());
            cx.notify();
            return false;
        };
        self.start(Source::Wallpaper(path), cut, cx);
        true
    }

    /// A view is on show and draws a cell `cell` device px wide (0: there is
    /// no puzzle to draw yet).
    pub fn need(&mut self, view: EntityId, cell: u32, on: On, cx: &mut Context<Self>) {
        self.release = None;
        match self.needs.iter_mut().find(|n| n.view == view) {
            Some(n) => n.cell = cell,
            None => self.needs.push(Need { view, cell, on }),
        }
        self.begin(cx);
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

    /// What to draw now, and the size of its cells (`None`: it is there).
    fn to_cut(&self) -> Option<(Draw, u32)> {
        let g = self.game.as_ref().filter(|_| !self.cutting && !self.missing)?;
        let cell = picture::sheet_cell((g.cols, g.rows), self.needs.iter().map(|n| n.cell).max().filter(|cell| *cell > 0)?);
        let (what, there) = if g.won() { (Draw::Whole, self.whole.as_ref().map(|w| w.cell)) } else { (Draw::Pieces, self.sheet.as_ref().map(|s| s.cell)) };
        there.is_none_or(|there| there < cell || there > cell * TOO_LARGE).then_some((what, cell))
    }

    /// Cuts the pieces, or draws the finished picture, unless it is there
    /// large enough; one at a time: what is wanted by the time it lands is
    /// looked at again then.
    fn cut(&mut self, cx: &mut Context<Self>) {
        let (Some(g), Some((what, cell))) = (&self.game, self.to_cut()) else { return };
        let (grid, seed, epoch) = ((g.cols, g.rows), g.seed, self.epoch);
        self.cutting = true;
        let (fresh, source) = (self.fresh.take(), self.source());
        cx.spawn(async move |weak, cx| {
            let drawn = mandara_services::runtime::unblock(move || {
                let picture = match fresh {
                    Some(p) => p,
                    None => picture::read(&source, &AtomicBool::new(false)).map_err(|e| e.to_string())?,
                };
                let picture = picture::crop(picture, grid);
                match what {
                    Draw::Pieces => Ok(Drawn::Pieces(picture::cut(&picture, grid, seed, cell))),
                    Draw::Whole => picture::whole(&picture, grid, seed, cell).map(Drawn::Whole),
                }
            })
            .await;
            let _ = weak.update(cx, |m, cx| {
                match m.landed(epoch, drawn) {
                    Some(Drawn::Pieces(sheet)) => {
                        m.free(cx);
                        m.sheet = Some(sheet);
                    }
                    Some(Drawn::Whole(whole)) => m.reveal(whole, cx),
                    None => {}
                }
                m.cut(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The finished picture fades in over the pieces, if they are on
    /// screen, and takes their place.
    fn reveal(&mut self, whole: Whole, cx: &mut Context<Self>) {
        let fades = self.whole.is_none() && self.sheet.is_some() && self.settings.animations && !mandara_core::spring::motion_profile().reduce;
        if !fades {
            self.free(cx);
            self.whole = Some(whole);
            return;
        }
        self.whole = Some(whole);
        let end = cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(REVEAL).await;
            let _ = weak.update(cx, |m, cx| {
                m.fade = None;
                m.free_pieces(cx);
                cx.notify();
            });
        });
        self.fade = Some((Instant::now(), end));
    }

    /// How much of the finished picture shows over the pieces.
    pub fn revealed(&self, now: Instant) -> f32 {
        self.fade.as_ref().map_or(1.0, |(since, _)| {
            let t = (now.saturating_duration_since(*since).as_secs_f32() / REVEAL.as_secs_f32()).min(1.0);
            t * t * (3.0 - 2.0 * t)
        })
    }

    /// What was drawn for puzzle `epoch` is there: worth keeping unless another puzzle is on the table by now or nobody looks any
    /// more (it isn't worth a texture).
    fn landed<T>(&mut self, epoch: u64, drawn: Result<T, String>) -> Option<T> {
        self.cutting = false;
        if self.epoch != epoch {
            return None;
        }
        match drawn {
            Ok(drawn) => (!self.needs.is_empty()).then_some(drawn),
            Err(e) => {
                tracing::warn!("picture puzzle: {e}");
                self.missing = true;
                None
            }
        }
    }

    /// Frees every pixel and texture.
    fn free(&mut self, cx: &mut Context<Self>) {
        (self.fresh, self.fade) = (None, None);
        if let Some(whole) = self.whole.take() {
            cx.drop_image(whole.image, None);
            mandara_services::memory::request_trim();
        }
        self.free_pieces(cx);
    }

    fn free_pieces(&mut self, cx: &mut Context<Self>) {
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
        (self.error, self.instead) = (None, None);
        let g = self.game.as_mut()?;
        let was_won = g.won();
        let done = act(g)?;
        let record = record(g.count, g.turned);
        if g.moves > 0 && !std::mem::replace(&mut g.counted, true) {
            self.stats[record].played = self.stats[record].played.saturating_add(1);
        }
        let won = !was_won && self.game.as_ref().is_some_and(Game::won);
        attention::sync(self, cx);
        if won {
            self.new_best = self.stats[record].record_win(self.clock.elapsed_ms(Instant::now()));
            self.cut(cx);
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
            "picture": match (&self.credit, self.copy) {
                (Some(_), _) => "online",
                (None, Some(_)) => "own copy",
                (None, None) => "built-in",
            },
            "credit": self.credit,
            "note": self.instead.map(Instead::message),
            "picture_missing": self.missing,
            "making": self.making(),
            "error": self.error.as_deref(),
            "moves": g.moves,
            "elapsed_ms": self.clock.elapsed_ms(Instant::now()),
            "clock_running": self.clock.running(),
            "sheet_px": self.sheet.as_ref().map(|s| [s.size.0, s.size.1]),
            "whole_px": self.whole.as_ref().map(|w| [u32::from(g.cols) * w.cell, u32::from(g.rows) * w.cell]),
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

    fn picked(count: u8, turned: bool) -> Cut {
        Cut { count, turned, picked: true }
    }

    fn picture() -> RgbImage {
        RgbImage::from_pixel(60, 40, image::Rgb([9, 90, 200]))
    }

    /// One whose cut was picked in the game.
    fn puzzle(count: u8, grid: (u8, u8), copy: Option<u64>) -> Made {
        let mut game = Game::new(count, grid, 1, false);
        game.picked = true;
        Made { game, copy, wrote: copy, credit: None, wallpaper: false, instead: None, picture: picture() }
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
        assert!(m.landed::<Sheet>(old, Err("gone".into())).is_none() && !m.missing);
        assert!(m.landed::<Sheet>(m.epoch, Err("gone".into())).is_none() && m.missing);
        m.needs.clear();
        assert!(m.landed(m.epoch, Ok(sheet())).is_none(), "nobody looks any more");
    }

    /// A view says how large it draws a cell of this puzzle. What it said
    /// of the last one means nothing: 300 pieces cut at the size of 12
    /// take twenty times the room.
    #[test]
    fn a_new_puzzle_is_cut_at_the_size_its_own_grid_is_drawn_at() {
        for (grids, sizes) in [([(4, 3), (20, 15)], [125, 25]), ([(20, 15), (4, 3)], [25, 125])] {
            let mut m = jigsaw();
            m.needs.push(Need { view: EntityId::from(1), cell: 0, on: On::Panel });
            for (grid, size) in grids.into_iter().zip(sizes) {
                m.install(puzzle(0, grid, None));
                m.sheet = None;
                assert_eq!(m.to_cut(), None, "{grid:?}: no view has seen it yet");
                m.needs[0].cell = size;
                assert_eq!(m.to_cut(), Some((Draw::Pieces, size)));
                m.sheet = Some(picture::cut(&picture(), grid, 1, size));
                assert_eq!(m.to_cut(), None);
            }
        }
        // A far larger sheet than anyone needs is replaced; one a little
        // larger serves a smaller view beside or after a large one.
        let mut m = jigsaw();
        m.needs.push(Need { view: EntityId::from(1), cell: 40, on: On::Sidebar });
        m.install(puzzle(0, (4, 3), None));
        m.needs[0].cell = 40;
        m.sheet = Some(picture::cut(&picture(), (4, 3), 1, 90));
        assert_eq!(m.to_cut(), None);
        m.sheet = Some(picture::cut(&picture(), (4, 3), 1, 200));
        assert_eq!(m.to_cut(), Some((Draw::Pieces, 40)));
        // Solved, the whole picture takes the pieces' place.
        for p in &mut m.game.as_mut().unwrap().pieces {
            p.place = super::super::board::Place::Placed;
        }
        assert_eq!(m.to_cut(), Some((Draw::Whole, 40)));
        m.whole = Some(picture::whole(&picture(), (4, 3), 1, 40).unwrap());
        assert_eq!((m.to_cut(), m.revealed(Instant::now())), (None, 1.0));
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
        let made = Request { want: Want::Here(Source::Builtin, None), cut: picked(1, false) }.make(3, 4, None, false, &AtomicBool::new(false)).unwrap();
        assert_eq!((made.copy, made.wrote, made.game.seed), (None, None, 3));
        let gone = Request { want: Want::Here(Source::File("/nowhere/a.jpg".into()), None), cut: picked(1, false) }.make(3, 4, None, false, &AtomicBool::new(false));
        assert!(gone.is_err() && !picture::kept_path(4).exists());
    }

    fn credit() -> Credit {
        Credit { subject: Subject::Birds, title: "A gull".into(), author: "Ann".into(), licence: "CC0".into(), page: "https://commons.wikimedia.org/wiki/File:A.jpg".into() }
    }

    /// Whatever goes wrong with a photo, there is a puzzle, and a line that
    /// says why it shows another picture.
    #[test]
    fn without_a_photo_the_built_in_picture_is_dealt_and_says_so() {
        let photo = |bytes: &[u8]| Ok(Photo { bytes: bytes.into(), credit: credit() });
        let huge = {
            // Far larger than any photo asked for.
            picture::claiming(20_000, 20_000)
        };
        for (got, instead) in [
            (Err(Failure::Offline), Instead::OfflineMode),
            (Err(Failure::Busy), Instead::NoPhoto),
            (Err(Failure::Unreachable("no route".into())), Instead::NoPhoto),
            (photo(b"\xFF\xD8\xFFbroken"), Instead::NoPhoto),
            (photo(b"GIF89a"), Instead::NoPhoto),
            (photo(&huge), Instead::NoPhoto),
        ] {
            let ask = || Request { want: Want::Online(Subject::Birds), cut: picked(1, true) };
            let again = match &got {
                Ok(p) => photo(&p.bytes),
                Err(e) => Err(e.clone()),
            };
            let made = ask().make(3, 5, Some(got), false, &AtomicBool::new(false)).unwrap();
            assert_eq!((made.instead, made.copy, made.credit, made.game.turned), (Some(instead), None, None, true));
            // Nobody loses a half-finished puzzle to a bad connection.
            let kept = if instead == Instead::OfflineMode { Instead::KeptOffline } else { Instead::Kept };
            assert_eq!(ask().make(3, 5, Some(again), true, &AtomicBool::new(false)).err(), Some(Refused::Photo(kept)));
        }
        assert!(!picture::kept_path(5).exists());
    }

    #[test]
    fn a_photo_keeps_its_credit_until_another_picture_takes_its_place() {
        let mut m = jigsaw();
        m.install(Made { wallpaper: true, ..puzzle(1, (6, 4), Some(5)) });
        m.install(puzzle(2, (8, 6), Some(5)));
        assert!(m.wallpaper, "another cut of it");
        m.install(Made { credit: Some(credit()), ..puzzle(1, (6, 4), Some(7)) });
        assert!(!m.wallpaper);
        assert_eq!((m.credit.as_ref(), m.subject()), (Some(&credit()), Subject::Birds));
        let (saved, ..) = save::parse(&m.snapshot()).unwrap();
        assert_eq!(saved.unwrap().credit, Some(credit()));
        m.install(Made { instead: Some(Instead::NoPhoto), ..puzzle(1, (6, 4), None) });
        assert_eq!((m.credit.clone(), m.instead, m.subject()), (None, Some(Instead::NoPhoto), Subject::Surprise));
    }

    /// A game whose save was read: there was none.
    fn unplayed(cx: &mut App) -> Entity<Jigsaw> {
        let model = Jigsaw::create(cx);
        model.update(cx, |m, _| (m.loaded, m.loading) = (true, true));
        model
    }

    /// Its own number of pieces, whatever the settings say later; else what
    /// they say, also when they changed while it was made.
    #[test]
    fn a_cut_picked_in_the_game_outlasts_the_settings() {
        use super::super::super::testing::{in_shell, set_game};
        in_shell(async |mut cx| {
            let model = cx.update(unplayed);
            async fn made(model: &Entity<Jigsaw>, cx: &gpui::AsyncApp) -> (u8, bool) {
                let since = Instant::now();
                while model.read_with(cx, |m, _| m.making() || m.game.is_none()) {
                    assert!(since.elapsed() < std::time::Duration::from_secs(20));
                    cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
                }
                model.read_with(cx, |m, _| m.game.as_ref().map(|g| (COUNTS[usize::from(g.count)] as u8, g.picked)).unwrap())
            }
            let (small, large) = (picked(count_index(12), false), picked(count_index(24), false));
            set_game(&mut cx, ID, "pieces", 12);
            // The settings change while it is made.
            model.update(&mut cx, |m, cx| m.start(Source::Builtin, m.settings.cut(), cx));
            set_game(&mut cx, ID, "pieces", 24);
            assert_eq!(made(&model, &cx).await, (24, false));
            set_game(&mut cx, ID, "pieces", 12);
            assert_eq!(made(&model, &cx).await, (12, false), "nobody picked it: it follows");
            // The same as the settings say, and yet picked.
            model.update(&mut cx, |m, cx| m.start(Source::Builtin, small, cx));
            assert_eq!(made(&model, &cx).await, (12, true));
            set_game(&mut cx, ID, "pieces", 24);
            assert_eq!(made(&model, &cx).await, (12, true));
            // Picked, and the settings change while it is made.
            model.update(&mut cx, |m, cx| m.start(Source::Builtin, large, cx));
            set_game(&mut cx, ID, "pieces", 12);
            assert_eq!(made(&model, &cx).await, (24, true));
            // Read back, noted or not.
            let saved = String::from_utf8(model.read_with(&cx, |m, _| m.snapshot())).unwrap();
            for save in [saved.clone(), saved.replace(r#","picked":true"#, "")] {
                model.update(&mut cx, |m, cx| m.on_loaded(save::parse(save.as_bytes()), cx));
                assert_eq!(made(&model, &cx).await, (24, true));
            }
            model.update(&mut cx, |m, cx| m.on_loaded(save::parse(saved.replace(r#""picked":true"#, r#""picked":false"#).as_bytes()), cx));
            assert_eq!(made(&model, &cx).await, (12, false));
        });
    }

    /// `begin` itself, from every place that calls it.
    #[test]
    fn opening_the_panel_asks_for_a_photo_and_nothing_else_does() {
        super::super::super::testing::in_shell(async |cx| {
            let model = cx.update(unplayed);
            let asked = |cx: &gpui::AsyncApp| model.read_with(cx, |m, _| (m.begun, m.making()));
            // Cards in the sidebar and on the desktop come into sight.
            cx.update(|cx| {
                crate::state::shell(cx).update(cx, |s, cx| s.set_sidebar(true, cx));
                model.update(cx, |m, cx| {
                    m.need(EntityId::from(1), 0, On::Sidebar, cx);
                    m.need(EntityId::from(2), 0, On::Desktop, cx);
                });
            });
            assert_eq!(asked(&cx), (false, false), "a card");
            // A panel that floats since login: open, and nobody opened it.
            cx.update(|cx| model.update(cx, |m, cx| m.panel(true, cx)));
            assert_eq!(asked(&cx), (false, false), "a floating panel");
            // Nor does another game's panel.
            cx.update(|cx| crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some("sudoku".into()), cx)));
            cx.update(|cx| model.update(cx, |m, cx| m.panel(true, cx)));
            assert_eq!(asked(&cx), (false, false), "another panel");
            cx.update(|cx| crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some(ID.into()), cx)));
            assert_eq!(asked(&cx), (true, true), "the game's own");
        });
    }

    /// A video that never gets anywhere: the next picture, Cancel and
    /// switching the game off all end it.
    #[test]
    fn a_video_that_stalls_holds_up_nothing() {
        super::super::super::testing::in_shell(async |cx| {
            let model = cx.update(unplayed);
            let settled = async || {
                let since = std::time::Instant::now();
                while model.read_with(&cx, |m, _| m.making()) {
                    assert!(since.elapsed() < std::time::Duration::from_secs(20), "it still waits");
                    cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                }
            };
            let stall = || {
                cx.update(|cx| model.update(cx, |m, cx| m.start(Source::File("/hang.mp4".into()), picked(0, false), cx)));
            };
            let moment = std::time::Duration::from_millis(400);
            stall();
            cx.background_executor().timer(moment).await;
            assert!(model.read_with(&cx, |m, _| m.making() && !m.fetching()), "it stalls");
            // Another picture.
            cx.update(|cx| model.update(cx, |m, cx| m.start(Source::Builtin, picked(0, false), cx)));
            settled().await;
            assert!(model.read_with(&cx, |m, _| m.game.is_some() && m.error.is_none()));
            // Cancel: the puzzle on the table stays, and nobody complains.
            stall();
            cx.background_executor().timer(moment).await;
            let epoch = model.read_with(&cx, |m, _| m.epoch);
            cx.update(|cx| model.update(cx, |m, cx| m.cancel(cx)));
            settled().await;
            assert!(model.read_with(&cx, |m, _| m.epoch == epoch && m.game.is_some() && m.error.is_none()));
            // The game goes.
            stall();
            cx.background_executor().timer(moment).await;
            cx.update(|cx| model.update(cx, |m, cx| m.stop(cx)));
            settled().await;
        });
    }

    /// Its card stays when the sidebar shows another tab, and is drawn no
    /// more: it can't say itself that nobody looks.
    #[test]
    fn another_tab_lets_go_of_the_pieces_a_card_shows() {
        super::super::super::testing::in_shell(async |cx| {
            let (sidebar, desktop) = (EntityId::from(1), EntityId::from(2));
            let model = cx.update(|cx| {
                let model = unplayed(cx);
                crate::state::shell(cx).update(cx, |s, cx| s.set_sidebar(true, cx));
                model.update(cx, |m, _| {
                    m.install(puzzle(0, (4, 3), None));
                    m.needs = SmallVec::from_iter([Need { view: sidebar, cell: 40, on: On::Sidebar }]);
                });
                model
            });
            cx.update(|cx| cx.set_global(crate::sidebar_tabs::TabShown));
            model.read_with(&cx, |m, _| assert!(m.needs.is_empty() && m.release.is_some(), "freed soon, unless a card asks again"));
            // One that is on show does, before that.
            cx.update(|cx| model.update(cx, |m, cx| m.need(sidebar, 40, On::Sidebar, cx)));
            model.update(&mut cx.clone(), |m, _| {
                assert!(m.release.is_none());
                m.needs.push(Need { view: desktop, cell: 20, on: On::Desktop });
            });
            cx.update(|cx| cx.set_global(crate::sidebar_tabs::TabShown));
            model.read_with(&cx, |m, _| assert!(m.needs.len() == 1 && m.needs[0].view == desktop && m.release.is_none(), "a widget is no tab's"));
        });
    }

    /// Commons is asked for the first puzzle only once someone opens the
    /// game: not where a card, a widget or a command loads it, not for a
    /// saved puzzle, and not again after it was called off.
    #[test]
    fn a_photo_is_asked_for_only_when_an_opened_game_needs_one() {
        let mut m = jigsaw();
        assert_eq!(m.first(true), First::Not, "the save isn't read yet");
        m.loaded = true;
        assert_eq!((m.first(false), m.first(true)), (First::Waits, First::Online));
        for (picture, first) in [(NewPicture::Builtin, First::Builtin), (NewPicture::Wallpaper, First::Wallpaper), (NewPicture::Own, First::Waits)] {
            m.settings.picture = picture;
            assert_eq!((m.first(false), m.first(true)), (first, first), "nobody is asked for these");
        }
        m.settings.picture = NewPicture::Online;
        m.begun = true;
        assert_eq!(m.first(true), First::Not, "it was called off");
        // And stays so when the game is let go and opened again.
        (m.begun, m.declined) = (false, true);
        assert_eq!(m.first(true), First::Waits);
        assert_eq!(save::parse(&m.snapshot()).map(|(saved, _, declined)| (saved.is_none(), declined)), Some((true, true)));
        m.install(puzzle(1, (6, 4), None));
        assert!(!m.declined, "a puzzle is a new start");
        let mut saved = jigsaw();
        saved.loaded = true;
        saved.install(puzzle(1, (6, 4), None));
        assert_eq!(saved.first(true), First::Not);
    }

    #[test]
    fn calling_off_ends_the_wait_and_the_request() {
        let mut m = jigsaw();
        let (done, photo) = async_channel::bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        m.on_its_way = Some(Making { cancel: cancel.clone(), photo: Some(done.clone()) });
        assert!(m.fetching());
        m.call_off();
        assert!(cancel.load(Ordering::Relaxed) && !m.fetching());
        assert!(matches!(photo.try_recv(), Ok(Err(Failure::Cancelled))));
        // A photo that still arrives finds nobody waiting.
        drop(photo);
        assert!(done.try_send(Err(Failure::Busy)).is_err());
    }

    #[test]
    fn online_photos_are_the_default_and_a_setting() {
        let of = |text: &str| Settings::of(&toml::from_str(&format!("[plugins.settings.picture-puzzle]\n{text}")).unwrap());
        assert_eq!((of("pieces = \"48\"").picture, of("").subject), (NewPicture::Online, Subject::Surprise));
        for picture in NewPicture::ALL {
            assert_eq!(of(&format!("picture = \"{}\"", picture.id())).picture, picture);
        }
        assert_eq!(of("picture = \"wood\"").picture, NewPicture::Online);
        assert_eq!((of("subject = \"space\"").subject, of("subject = \"people\"").subject), (Subject::Space, Subject::Surprise));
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
