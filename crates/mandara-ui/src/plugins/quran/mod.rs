//! Qur'an: a reader and companion for the whole Qur'an. The panel (Home
//! with "continue reading", the khatm ring, the ayah of the day and the
//! juz grid; the 114 surahs; the mushaf-like reader with study mode;
//! bookmarks; search), recitation of an ayah, a range or a whole surah
//! with the ayah being recited glowing in the reader, a bar chip (a book,
//! or a small wave and `surah:ayah` while reciting), a sidebar card and
//! desktop widgets (`ayah`, `progress`). Opt-in.
//!
//! Content comes from `mandara_services::quran`: the Tanzil Uthmani text
//! with its index and, outside Arabic, the meaning in the interface
//! language are downloaded on first use (about 3.8 MB from
//! api.alquran.cloud), verified and kept; recitations are fetched per ayah
//! and cached. Loading, downloads, search and audio all run off the UI
//! thread; nothing ticks while idle (the bar's wave animates only while a
//! recitation plays). Where you read, the khatm, bookmarks and the reader's
//! mode live in `~/.local/state/mandara/quran.json`.
//!
//! Settings (`[plugins.settings.quran]`): `reciter`, `translation` (an
//! edition id for your language; empty = the default), `arabic_size`
//! (`small` / `medium` / `large`).
//!
//! Commands: `quran surahs|read <surah[:ayah]>|today|search <q>|bookmark
//! add|remove <ref>|bookmarks|play <ref|surah>|pause|resume|stop|download|
//! status|remove|editions`.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

pub mod art;
mod panel;
mod reader;
mod share;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Local;
use gpui::{AnyElement, App, AppContext as _, Bounds, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Task, Window, canvas, div, point, prelude::FluentBuilder as _, px, size};
use mandara_core::ToGpui;
use mandara_i18n::{Lang, t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, DesktopWidgetType, Output, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::quran::player::{self, Event, Player, Reciter, Snapshot, Status};
use mandara_services::quran::search::{self, Index};
use mandara_services::quran::state::{self, State};
use mandara_services::quran::store::{self, Progress};
use mandara_services::quran::{Quran, Ref, Selection, Translation, daily};
use mandara_theme::{Color, MandaraPalette};
use serde_json::{Value, json};

use super::panel_fx::{EXPIRY_MARGIN, ViewSet, arabic_digits, partner, redraw_in};
use super::at_rest::{self, Rest, Rests};
use super::{model_view, plugin_lang};
use crate::bidi::Bidi as _;
use crate::fonts::{fonts, tabular_nums};
use crate::icons::icon;
use crate::kit::{card, text, tokens};
use crate::state::config;

use super::settings_cache::{ConfigSettings, SettingsCache};

pub const ID: &str = "quran";

// ── Sizes & timing ───────────────────────────────────────────────────────

/// Bar chip: glyph size, gap, the wave's bars and how it moves.
const BAR_ICON_PX: f32 = 14.0;
const BAR_GAP_PX: f32 = 6.0;
const WAVE_BARS: usize = 4;
const WAVE_BAR_W_PX: f32 = 2.5;
const WAVE_BAR_GAP_PX: f32 = 2.0;
const WAVE_MIN_PX: f32 = 3.0;
const WAVE_MAX_PX: f32 = 13.0;
/// How strongly the output level lifts the wave, and its floor.
const WAVE_LEVEL_GAIN: f32 = 6.0;
const WAVE_LEVEL_MIN: f32 = 0.25;
/// Slow, out-of-phase breathing (rad/s, per-bar step, phase step).
const WAVE_RATE: f32 = 5.2;
const WAVE_RATE_STEP: f32 = 0.9;
const WAVE_PHASE_STEP: f32 = 1.3;
/// The wave moves this often while a recitation plays.
const CHIP_FRAME: Duration = Duration::from_millis(40);
/// Paused: the wave rests at this share of its height and alpha.
const PAUSED_SCALE: f32 = 0.45;
/// Sidebar card: icon, Arabic size, clamped lines, the ring.
const SIDEBAR_ICON_PX: f32 = 15.0;
const SIDEBAR_ARABIC_PX: f32 = 19.0;
const SIDEBAR_NAME_PX: f32 = 20.0;
const SIDEBAR_RING_PX: f32 = 40.0;
const SIDEBAR_RING_STROKE: f32 = 3.5;
/// Arabic line height (em): room for the pause signs above and the deep
/// tails below, the same for every verse.
pub(crate) const ARABIC_LINE_EM: f32 = super::jannah::VERSE_LINE_EM;
/// Reading positions are written at most this often.
const SAVE_DELAY: Duration = Duration::from_millis(1500);
/// Results a search returns at most.
pub(crate) const SEARCH_MAX: usize = 200;
const COMMAND_SEARCH_MAX: usize = 50;
/// The reader's glow fades from one ayah to the next over this long.
pub(crate) const GLOW_MOVE: Duration = Duration::from_millis(450);

// ── Settings ─────────────────────────────────────────────────────────────

/// How large the reader sets the Arabic.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArabicSize {
    Small,
    Medium,
    Large,
}

impl ArabicSize {
    /// The reader's Arabic size, px.
    pub(crate) fn reader_px(self) -> f32 {
        match self {
            ArabicSize::Small => 22.0,
            ArabicSize::Medium => 26.0,
            ArabicSize::Large => 31.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub reciter: &'static Reciter,
    /// The chosen translation edition (empty: the language's default).
    pub translation: String,
    pub arabic_size: ArabicSize,
    /// The language the Qur'an plugin speaks (and shows the meaning in):
    /// its own, else Mandara's.
    pub lang: Lang,
}

thread_local! {
    static SETTINGS: RefCell<SettingsCache<Settings>> = const { RefCell::new(SettingsCache::new()) };
}

/// Release only resolved configuration when the plugin is switched off.
pub(super) fn clear_settings() {
    SETTINGS.with(|cache| cache.borrow_mut().clear());
}

pub(crate) fn settings(cx: &App) -> Rc<Settings> {
    let config = config(cx).read(cx).snapshot();
    let language = plugin_lang::resolved(plugin_lang::own_language(config.plugins.setting_str(ID, "language").unwrap_or(plugin_lang::FOLLOW)));
    SETTINGS.with(|cache| cache.borrow_mut().get(&config, language, ()))
}

impl ConfigSettings for Settings {
    type Scope = ();

    fn resolve(cfg: &mandara_config::ShellConfig, language: Lang, (): ()) -> Self {
        let s = &cfg.plugins;
        Settings {
            reciter: player::reciter_or_default(s.setting_str(ID, "reciter").unwrap_or(player::DEFAULT_RECITER)),
            translation: s.setting(ID, "translation", String::new()),
            arabic_size: match s.setting_str(ID, "arabic_size").unwrap_or("medium") {
                "small" => ArabicSize::Small,
                "large" => ArabicSize::Large,
                _ => ArabicSize::Medium,
            },
            lang: language,
        }
    }
}

/// The Qur'an plugin's own language (`None`: Mandara's), from its
/// `language` setting.
pub(crate) fn own_lang(cx: &App) -> Option<Lang> {
    let config = config(cx).read(cx).snapshot();
    plugin_lang::own_language(config.plugins.setting_str(ID, "language").unwrap_or(plugin_lang::FOLLOW))
}

/// Whether the interface is Arabic (the text only, no translation).
pub(crate) fn arabic_ui() -> bool {
    mandara_i18n::language() == Lang::Ar
}

pub(crate) use super::plugin_lang::digits;

/// The meaning edition the settings and language ask for.
pub(crate) fn wanted_edition(cx: &App) -> Option<String> {
    let s = settings(cx);
    mandara_services::quran::meaning_edition(s.lang.code(), &s.translation)
}

/// The gold accent (the same as Jannah's).
pub(crate) fn gold(palette: &MandaraPalette) -> Color {
    super::jannah::gold(palette)
}

/// The ornate end-of-ayah mark with its number (`﴿٢٥٥﴾`).
pub(crate) fn ayah_mark(n: u16) -> String {
    mandara_services::jannah::catalog::ayah_mark(n)
}

// ── The shared model ─────────────────────────────────────────────────────

/// Everything loaded: the text, its meaning and what is built from them.
pub(crate) struct Book {
    pub q: Quran,
    pub meaning: Option<Translation>,
    index: OnceLock<Index>,
    /// The ayahs of the day, in their order.
    pub daily: Vec<u16>,
    /// Each juz' opening word(s), for the juz grid.
    pub juz_words: Vec<String>,
}

impl Book {
    fn new(q: Quran, meaning: Option<Translation>) -> Self {
        let daily = daily::candidates(&q);
        let juz_words = (1..=mandara_services::quran::text::JUZS)
            .map(|j| {
                let text = q.juz_start(j).and_then(|r| q.ayah(r)).map(|a| a.text.as_str()).unwrap_or("");
                // The rub' el hizb mark (۞) and pause marks aren't words.
                text.split(' ').filter(|w| w.chars().any(char::is_alphabetic)).take(1).collect::<Vec<_>>().join(" ")
            })
            .collect();
        Self { q, meaning, index: OnceLock::new(), daily, juz_words }
    }

    /// The search index, built by the first search (blocking).
    pub fn index(&self) -> &Index {
        self.index.get_or_init(|| Index::build(&self.q, self.meaning.as_ref()))
    }

    pub fn edition(&self) -> Option<&str> {
        self.meaning.as_ref().map(|m| m.edition.as_str())
    }

    /// The meaning of global ayah `g`, when downloaded.
    pub fn meaning_of(&self, g: u16) -> Option<&str> {
        self.meaning.as_ref()?.at(g)
    }

    /// Today's ayah (global number).
    pub fn today(&self) -> Option<u16> {
        self.ayah_of_day(0)
    }

    /// The ayah of the day `days` after today (before it when negative).
    pub fn ayah_of_day(&self, days: i64) -> Option<u16> {
        daily::pick(&self.daily, Local::now().date_naive() + chrono::Duration::days(days))
    }

    /// Where ayah `g` is, beside its surah's name in calligraphy: the
    /// reference, or in Arabic (where that would say the name twice) the
    /// ayah's place in the surah.
    pub fn place(&self, g: u16) -> String {
        match self.q.at(g).and_then(|r| Some((r, self.q.surah(r.surah)?))) {
            Some((r, s)) if arabic_ui() => digits(tf("Ayah {ayah} of {ayahs} · Juz {juz}", &[("ayah", &r.ayah), ("ayahs", &s.ayahs), ("juz", &self.q.ayah(r).map_or(1, |a| a.juz))])),
            _ => self.reference(g),
        }
    }

    /// `Al-Baqara 2:255`, or `البقرة ٢:٢٥٥` in Arabic.
    pub fn reference(&self, g: u16) -> String {
        let Some(r) = self.q.at(g) else { return String::new() };
        let Some(s) = self.q.surah(r.surah) else { return r.to_string() };
        if arabic_ui() { format!("{} {}", s.plain_name(), arabic_digits(&r.to_string())) } else { format!("{} {r}", s.transliteration) }
    }
}

/// Where the content stands.
#[derive(Clone)]
pub(crate) enum Data {
    /// Not looked at yet.
    Idle,
    /// Loading from disk or downloading (see [`Model::progress`]).
    Working,
    Ready(Arc<Book>),
    Failed(String),
    /// Offline mode is on and nothing is downloaded.
    Offline,
    /// Removed by you: downloaded again only when asked.
    Removed,
}

/// What the panel should show on its next render.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Open {
    /// The reader at a global ayah.
    Reader(u16),
}

pub(crate) struct Model {
    pub data: Data,
    /// The download's progress while one runs.
    pub progress: Option<Progress>,
    /// Why the meaning couldn't be loaded (the text still shows).
    pub meaning_error: Option<String>,
    /// A load is running.
    pending: bool,
    /// The `quran load` reads of the saved files: one lands only while it
    /// is the latest and no removal came after it.
    saved_loads: SavedLoads,
    /// The edition the last load was for (`Some(None)`: Arabic only), so a
    /// failure isn't retried in a loop.
    tried: Option<Option<String>>,
    /// Offline mode was on when it was tried (try again once it's off).
    tried_offline: bool,
    pub state: State,
    generation: u64,
    save_timer: Option<Task<()>>,
    pub views: ViewSet,
    pub player: Player,
    /// The recitation as the player last reported it.
    pub playback: Snapshot,
    /// The last recitation error (shown once in the panel).
    pub play_error: Option<String>,
    /// The ayah recited before the current one and when it moved on (the
    /// reader's glow fades across).
    pub glow: Option<(Option<u16>, Instant)>,
    pub open_request: Option<Open>,
    /// `quran download` calls waiting for the running load.
    waiters: Vec<async_channel::Sender<()>>,
    /// The book was let go and reads again when wanted: what
    /// `quran status` says of it meanwhile.
    resting: Option<About>,
    /// What shows the book beside the panel: it stays meanwhile.
    shown: Shown,
    rest: Rest,
}

/// The places beside the panel that show the book.
#[derive(Copy, Clone, Default, PartialEq, Eq)]
struct Shown {
    /// The sidebar's card is there.
    card: bool,
    /// A widget is on the desktop.
    widget: bool,
}

impl Shown {
    /// `place` shows it no more: whether that was the last one.
    fn gone(&mut self, place: fn(&mut Self) -> &mut bool) -> bool {
        std::mem::take(place(self)) && *self == Self::default()
    }
}

/// What `quran status` says of a loaded book.
#[derive(Clone, Default)]
struct About {
    edition: Option<String>,
    name: Option<String>,
    last: Option<String>,
}

impl About {
    fn of(book: &Book, state: &State) -> Self {
        Self {
            edition: book.edition().map(str::to_string),
            name: book.meaning.as_ref().map(|m| m.name.clone()),
            last: state.last.and_then(|g| book.q.at(g)).map(|r| r.to_string()),
        }
    }
}

impl Model {
    /// The book is on its way back from disk (nothing to download, nothing
    /// to say about it).
    pub(super) fn returning(&self) -> bool {
        self.resting.is_some() && matches!(self.data, Data::Idle | Data::Working)
    }
}

impl Rests for Model {
    const ID: &'static str = ID;

    fn rest(&mut self) -> &mut Rest {
        &mut self.rest
    }

    fn opens(shared: &Shared, cx: &mut App) {
        if shared.borrow().resting.is_some() {
            ensure(shared, cx);
        }
    }

    /// Unless something shows the book, it is being recited, or its meaning
    /// is missing: reading it again would go and download that unasked.
    fn let_go(shared: &Shared, _: &mut App) -> bool {
        let mut m = shared.borrow_mut();
        if m.shown != Shown::default() || m.pending || m.meaning_error.is_some() || m.playback.status != Status::Stopped {
            return false;
        }
        let Data::Ready(book) = &m.data else { return false };
        m.resting = Some(About::of(book, &m.state));
        m.data = Data::Idle;
        m.tried = None;
        true
    }
}

pub(crate) type Shared = Rc<RefCell<Model>>;

struct GlobalQuran(Shared);

impl Global for GlobalQuran {}

/// The model, made on first use (the state file is a few KB).
pub(crate) fn model(cx: &mut App) -> Shared {
    if let Some(g) = cx.try_global::<GlobalQuran>() {
        return g.0.clone();
    }
    let (tx, rx) = async_channel::unbounded::<Event>();
    let player = Player::new(move |ev| {
        let _ = tx.try_send(ev);
    });
    let shared: Shared = Rc::new(RefCell::new(Model {
        data: Data::Idle,
        progress: None,
        meaning_error: None,
        pending: false,
        saved_loads: SavedLoads::default(),
        tried: None,
        tried_offline: false,
        state: State::load(&state::path()),
        generation: 0,
        save_timer: None,
        views: ViewSet::default(),
        player,
        playback: Snapshot::default(),
        play_error: None,
        glow: None,
        open_request: None,
        waiters: Vec::new(),
        resting: None,
        shown: Shown::default(),
        rest: Rest::default(),
    }));
    cx.set_global(GlobalQuran(shared.clone()));
    at_rest::follow(&shared, cx);
    // The player's events, as they come (no polling).
    let weak = Rc::downgrade(&shared);
    cx.spawn(async move |cx| {
        while let Ok(ev) = rx.recv().await {
            let Some(shared) = weak.upgrade() else { break };
            cx.update(|cx| on_player(&shared, ev, cx));
        }
    })
    .detach();
    shared
}

/// Every view showing the plugin redraws (and the desktop widgets).
pub(crate) fn changed(shared: &Shared, cx: &mut App) {
    let views = shared.borrow().views.clone();
    views.notify(cx);
    crate::backdrop::refresh(cx);
}

/// The loaded book, if any.
pub(crate) fn book(shared: &Shared) -> Option<Arc<Book>> {
    match &shared.borrow().data {
        Data::Ready(b) => Some(b.clone()),
        _ => None,
    }
}

// ── State ────────────────────────────────────────────────────────────────

/// Writes the state off the UI thread (the newest change wins).
fn save_now(shared: &Shared, cx: &mut App) {
    static WRITTEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let (state, generation) = {
        let mut m = shared.borrow_mut();
        m.generation += 1;
        m.save_timer = None;
        (m.state.clone(), m.generation)
    };
    // The desktop's progress widget follows the saved place.
    crate::backdrop::refresh(cx);
    cx.background_spawn(async move {
        let mut last = WRITTEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if generation > *last {
            if let Err(e) = state.save(&state::path()) {
                tracing::warn!("quran: saving state: {e}");
            }
            *last = generation;
        }
    })
    .detach();
}

/// Saves soon (reading positions change as you scroll).
fn save_soon(shared: &Shared, cx: &mut App) {
    if shared.borrow().save_timer.is_some() {
        return;
    }
    let weak = Rc::downgrade(shared);
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        cx.update(|cx| {
            if let Some(shared) = weak.upgrade() {
                save_now(&shared, cx);
            }
        });
    });
    shared.borrow_mut().save_timer = Some(task);
}

/// Reading (or listening) reached global ayah `g`.
pub(crate) fn read_at(shared: &Shared, g: u16, cx: &mut App) {
    // The khatm's notification speaks the plugin's language.
    let _lang = mandara_i18n::scoped(own_lang(cx));
    let completed = {
        let mut m = shared.borrow_mut();
        if m.state.last == Some(g) {
            return;
        }
        m.state.read_at(g, Local::now().timestamp())
    };
    if completed {
        let khatms = shared.borrow().state.khatms;
        super::notifications::send(
            cx,
            mandara_services::NotificationCommand::Post { app: t("Qur'an").into(), icon: "book".into(), summary: t("Khatm complete").into(), body: tf("May Allah accept it from you. That makes {n}.", &[("n", &khatms)]) },
        );
        save_now(shared, cx);
    } else {
        save_soon(shared, cx);
    }
    let views = shared.borrow().views.clone();
    views.notify(cx);
}

/// Bookmarks or un-bookmarks `r`; whether it is one now.
pub(crate) fn toggle_bookmark(shared: &Shared, r: Ref, cx: &mut App) -> bool {
    let on = shared.borrow_mut().state.toggle_bookmark(r, Local::now().timestamp());
    save_now(shared, cx);
    changed(shared, cx);
    on
}

/// Switches the reader between flowing Arabic and study mode.
pub(crate) fn set_study(shared: &Shared, study: bool, cx: &mut App) {
    shared.borrow_mut().state.study = study;
    save_now(shared, cx);
    changed(shared, cx);
}

// ── Loading & downloading ────────────────────────────────────────────────

/// Loads the content (from disk, else downloading it) when it isn't there
/// or the meaning's edition changed; never loops on a failure.
pub(crate) fn ensure(shared: &Shared, cx: &mut App) {
    let want = wanted_edition(cx);
    {
        let m = shared.borrow();
        if m.pending {
            return;
        }
        let tried = m.tried.as_ref() == Some(&want) && !(m.tried_offline && !mandara_services::offline::is_offline());
        match &m.data {
            Data::Ready(b) if b.edition() == want.as_deref() || tried => return,
            Data::Failed(_) if tried => return,
            Data::Offline if mandara_services::offline::is_offline() => return,
            Data::Removed => return,
            _ => {}
        }
    }
    load(shared, want, cx);
}

/// Asks again after a failure (or after a removal).
pub(crate) fn retry(shared: &Shared, cx: &mut App) {
    {
        let mut m = shared.borrow_mut();
        m.tried = None;
        if matches!(m.data, Data::Failed(_) | Data::Offline | Data::Removed) {
            m.data = Data::Idle;
        }
    }
    ensure(shared, cx);
    changed(shared, cx);
}

type Loaded = Result<(Book, Option<String>), String>;

/// Loads (and downloads what is missing) off the UI thread; progress
/// arrives over a channel as bytes do.
fn load(shared: &Shared, edition: Option<String>, cx: &mut App) {
    {
        let mut m = shared.borrow_mut();
        m.pending = true;
        m.tried = Some(edition.clone());
        m.tried_offline = mandara_services::offline::is_offline();
        m.progress = None;
        if !matches!(m.data, Data::Ready(_)) {
            m.data = Data::Working;
        }
    }
    let (tx, rx) = async_channel::unbounded::<Progress>();
    let task = cx.background_spawn(async move {
        let report = move |p: Progress| {
            let _ = tx.try_send(p);
        };
        let loaded: Loaded = match store::ensure(edition.as_deref(), &report) {
            Ok((q, meaning)) => Ok((Book::new(q, meaning), None)),
            // The meaning failed: the text alone, with the reason.
            Err(e) => match store::load_text() {
                Some(q) => Ok((Book::new(q, None), Some(e))),
                None => Err(e),
            },
        };
        loaded
    });
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        while let Ok(p) = rx.recv().await {
            cx.update(|cx| {
                shared.borrow_mut().progress = Some(p);
                let views = shared.borrow().views.clone();
                views.notify(cx);
            });
        }
        let loaded = task.await;
        cx.update(|cx| {
            {
                let mut m = shared.borrow_mut();
                m.pending = false;
                m.progress = None;
                m.resting = None;
                for w in m.waiters.drain(..) {
                    let _ = w.try_send(());
                }
                match loaded {
                    Ok((book, meaning_error)) => {
                        m.data = Data::Ready(Arc::new(book));
                        m.meaning_error = meaning_error;
                    }
                    Err(e) if mandara_services::offline::is_offline() => {
                        tracing::info!("quran: {e}");
                        m.data = Data::Offline;
                    }
                    Err(e) => {
                        tracing::warn!("quran: {e}");
                        m.data = Data::Failed(e);
                    }
                }
            }
            changed(&shared, cx);
            at_rest::used(&shared, cx);
        });
    })
    .detach();
}

/// Starts the download (or the load from disk) now, and resolves when it is
/// done: for `quran download`.
fn download_command(cx: &mut App) -> Output {
    let shared = model(cx);
    let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
    retry(&shared, cx);
    let (done_tx, done_rx) = async_channel::bounded::<()>(1);
    if shared.borrow().pending {
        shared.borrow_mut().waiters.push(done_tx);
    } else {
        let _ = done_tx.try_send(());
    }
    let weak = Rc::downgrade(&shared);
    cx.spawn(async move |cx| {
        let _ = done_rx.recv().await;
        let v = cx.update(|_| weak.upgrade().map(|s| status_json(&s)));
        let _ = tx.try_send(match v {
            Some(v) if matches!(v.get("state").and_then(Value::as_str), Some("failed" | "offline")) => Err(v.get("error").and_then(Value::as_str).map_or_else(mandara_services::offline::blocked, str::to_string)),
            Some(v) => Ok(v.to_string()),
            None => Err(t("The Qur'an plugin stopped").into()),
        });
    })
    .detach();
    Output::Pending(rx)
}

/// Whether `quran load` reads the saved files: only while nothing is
/// loaded and no load runs (a running load reads them itself, and a loaded
/// book already holds the text a stopped download saved).
fn loads_saved(data: &Data, pending: bool) -> bool {
    !pending && !matches!(data, Data::Ready(_))
}

/// Hands out a ticket to each `quran load` read of the saved files and
/// takes them all back on a removal, so a read still on its way when the
/// files are removed (or a newer read starts) never brings the book back.
#[derive(Default)]
struct SavedLoads(u64);

impl SavedLoads {
    /// A ticket for a read starting now; any earlier one stops counting.
    fn start(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1);
        self.0
    }

    /// The files are removed: no read under way may land.
    fn call_off(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }

    /// Whether the read holding `ticket` may land, with `data` loaded now
    /// and `pending` whether an ordinary load runs.
    fn lands(&self, ticket: u64, data: &Data, pending: bool) -> bool {
        self.0 == ticket && loads_saved(data, pending)
    }
}

/// What `quran load` makes of the saved files: the text, with the meaning
/// saved for `edition` (else why it is missing), or nothing.
fn saved_book(text: Option<Quran>, meaning: Option<Translation>, edition: Option<&str>) -> Option<(Book, Option<String>)> {
    let missing = (edition.is_some() && meaning.is_none()).then(|| t("The meaning isn't downloaded yet").to_string());
    Some((Book::new(text?, meaning), missing))
}

/// Loads what is saved and downloads nothing: for `quran load`, which
/// Studio sends when Maintenance was switched off part-way through its
/// download, so a plugin left removed (or never loaded) reads the text now
/// saved. It counts as tried, so the missing meaning waits until asked for
/// (the panel's retry, Studio's Resume or `quran download`).
fn load_command(cx: &mut App) -> Output {
    let shared = model(cx);
    let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
    if !loads_saved(&shared.borrow().data, shared.borrow().pending) {
        let _ = tx.try_send(Ok(status_json(&shared).to_string()));
        return Output::Pending(rx);
    }
    let ticket = shared.borrow_mut().saved_loads.start();
    let want = wanted_edition(cx);
    let edition = want.clone();
    let task = cx.background_spawn(async move { saved_book(store::load_text(), edition.as_deref().and_then(store::load_meaning), edition.as_deref()) });
    cx.spawn(async move |cx| {
        let saved = task.await;
        cx.update(|cx| {
            if let Some((book, meaning_error)) = saved {
                let mut m = shared.borrow_mut();
                if m.saved_loads.lands(ticket, &m.data, m.pending) {
                    m.data = Data::Ready(Arc::new(book));
                    m.resting = None;
                    m.meaning_error = meaning_error;
                    m.tried = Some(want);
                    m.tried_offline = mandara_services::offline::is_offline();
                }
            }
            changed(&shared, cx);
            let _ = tx.try_send(Ok(status_json(&shared).to_string()));
            at_rest::used(&shared, cx);
        });
    })
    .detach();
    Output::Pending(rx)
}

/// Removes every download (stopping a recitation first).
fn remove_command(cx: &mut App) -> Output {
    let shared = model(cx);
    shared.borrow().player.stop();
    {
        let mut m = shared.borrow_mut();
        m.data = Data::Removed;
        m.resting = None;
        m.saved_loads.call_off();
        m.progress = None;
        m.tried = None;
    }
    changed(&shared, cx);
    let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
    cx.background_spawn(async move {
        let _ = tx.try_send(store::remove().map(|freed| json!({ "removed": true, "freed_bytes": freed }).to_string()));
    })
    .detach();
    Output::Pending(rx)
}

// ── Recitation ───────────────────────────────────────────────────────────

/// Recites `sel` with the chosen reciter.
pub(crate) fn play(shared: &Shared, sel: Selection, cx: &mut App) -> Result<Vec<u16>, String> {
    let book = book(shared).ok_or_else(|| t("The Qur'an isn't downloaded yet").to_string())?;
    let queue: Vec<u16> = book.q.globals(sel).collect();
    let first = *queue.first().ok_or_else(|| t("Nothing to recite").to_string())?;
    let options = settings(cx);
    let reciter = options.reciter;
    let index = mandara_services::quran::audio::AyahIndex::new(&book.q);
    if mandara_services::offline::is_offline() && !mandara_services::quran::audio::cached(reciter.id, first, &index) {
        return Err(t("Offline mode is on and this recitation isn't downloaded yet").into());
    }
    shared.borrow_mut().play_error = None;
    shared.borrow().player.recite(queue.clone(), reciter.id, index, options.lang);
    sync_playback(shared);
    Ok(queue)
}

/// Takes the player's state now (commands answer before its events land).
fn sync_playback(shared: &Shared) {
    let snap = shared.borrow().player.snapshot();
    shared.borrow_mut().playback = snap;
}

/// Recites from global ayah `g` to the end of its surah.
pub(crate) fn play_from(shared: &Shared, g: u16, cx: &mut App) -> Result<(), String> {
    let book = book(shared).ok_or_else(|| t("The Qur'an isn't downloaded yet").to_string())?;
    let r = book.q.at(g).ok_or_else(|| t("Nothing to recite").to_string())?;
    let end = book.q.surah(r.surah).map(|s| s.first + s.ayahs - 1).unwrap_or(g);
    play(shared, Selection::Range(g, end), cx).map(|_| ())
}

/// Pauses or resumes; whether anything changed.
pub(crate) fn toggle_pause(shared: &Shared) -> bool {
    let p = shared.borrow().player.clone();
    p.pause() || p.resume()
}

/// What the panel says of a recitation's download: the whole percent
/// (`None` inside while its size isn't known yet).
fn download_percent(s: &Snapshot) -> Option<Option<u64>> {
    s.download.map(|d| (d.total > 0).then(|| d.done.saturating_mul(100) / d.total))
}

fn on_player(shared: &Shared, ev: Event, cx: &mut App) {
    let snap = shared.borrow().player.snapshot();
    let before = shared.borrow().playback.current();
    // Its bytes arrive many times a second; the panel shows whole percents.
    if matches!(ev, Event::Download(_)) {
        let mut m = shared.borrow_mut();
        let same = download_percent(&m.playback) == download_percent(&snap);
        m.playback = snap;
        drop(m);
        if !same {
            changed(shared, cx);
        }
        return;
    }
    match &ev {
        Event::Error(e) => shared.borrow_mut().play_error = Some(e.clone()),
        Event::Ayah(g) => {
            shared.borrow_mut().glow = Some((before, Instant::now()));
            read_at(shared, *g, cx);
        }
        Event::Status(_) | Event::Finished | Event::Download(_) => {}
    }
    let over = snap.status == Status::Stopped;
    shared.borrow_mut().playback = snap;
    changed(shared, cx);
    if over {
        at_rest::used(shared, cx);
    }
}

// ── Opening ──────────────────────────────────────────────────────────────

pub(crate) fn open_panel(cx: &mut App) {
    crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some(ID.into()), cx));
}

/// Opens the reader at global ayah `g`.
pub(crate) fn open_at(shared: &Shared, g: u16, cx: &mut App) {
    shared.borrow_mut().open_request = Some(Open::Reader(g));
    open_panel(cx);
    changed(shared, cx);
}

/// Opens the reader at the ayah `reference` names (`2:255`), e.g. from a
/// desktop widget.
pub fn open_reference(reference: &str, cx: &mut App) -> Result<(), String> {
    let (shared, book) = need_book(cx)?;
    let g = global_of(&book, reference)?;
    open_at(&shared, g, cx);
    Ok(())
}

/// Where "continue" goes: the last-read ayah (or the beginning).
pub(crate) fn continue_at(shared: &Shared) -> u16 {
    shared.borrow().state.last.filter(|g| *g < mandara_services::quran::text::AYAHS).unwrap_or(1)
}

/// Opens the reader where you left off (the desktop's progress widget).
pub fn continue_reading(cx: &mut App) {
    let shared = model(cx);
    ensure(&shared, cx);
    let g = continue_at(&shared);
    open_at(&shared, g, cx);
}

/// Opens a link in the browser (off the UI thread).
pub(crate) fn open_link(url: String) {
    std::thread::spawn(move || {
        if let Err(err) = mandara_services::session::open_uri(&url) {
            tracing::warn!("quran: opening {url}: {err}");
        }
    });
}

/// quran.com's page for an ayah.
pub(crate) fn link(r: Ref) -> String {
    format!("https://quran.com/{}/{}", r.surah, r.ayah)
}

/// An ayah to paste: the Arabic with its mark, its meaning when asked,
/// and the reference.
pub(crate) fn copy_text(book: &Book, g: u16, with_meaning: bool) -> String {
    let (Some(r), Some(a)) = (book.q.at(g), book.q.ayah_at(g)) else { return String::new() };
    let head = format!("{} {}", a.text, ayah_mark(r.ayah));
    match book.meaning_of(g).filter(|_| with_meaning) {
        Some(m) => format!("{head}\n\n{m}\n\n— {}", book.reference(g)),
        None => format!("{head}\n\n— {}", book.reference(g)),
    }
}

/// A place that showed the book is gone: after the last one, the book rests
/// again.
fn unshown(cx: &mut App, place: fn(&mut Shown) -> &mut bool) {
    let Some(shared) = cx.try_global::<GlobalQuran>().map(|g| g.0.clone()) else { return };
    let last = shared.borrow_mut().shown.gone(place);
    if last {
        at_rest::used(&shared, cx);
    }
}

// ── Desktop widgets ──────────────────────────────────────────────────────

/// No widget of the plugin is on the desktop.
pub fn off_the_desktop(cx: &mut App) {
    unshown(cx, |shown| &mut shown.widget);
}

/// What the desktop widgets show (`None` until the content is loaded).
pub fn widget_info(cx: &mut App) -> Option<crate::backdrop::widgets::QuranInfo> {
    let own = own_lang(cx);
    let _lang = mandara_i18n::scoped(own);
    let shared = model(cx);
    shared.borrow_mut().shown.widget = true;
    ensure(&shared, cx);
    let book = book(&shared)?;
    let today = book.today()?;
    let r = book.q.at(today)?;
    let m = shared.borrow();
    let last = m.state.last.and_then(|g| book.q.at(g)).unwrap_or(Ref::new(1, 1));
    let surah = book.q.surah(last.surah)?;
    let playing = m.playback.current().filter(|_| matches!(m.playback.status, Status::Playing | Status::Loading));
    // Verbatim: the ayah of the day is picked to fit a card; a
    // longer one scrolls there.
    let text = book.q.ayah_at(today)?.text.clone();
    Some(crate::backdrop::widgets::QuranInfo {
        arabic: text,
        ayah_mark: ayah_mark(r.ayah),
        meaning: book.meaning_of(today).filter(|_| !arabic_ui()).map(str::to_string),
        reference: {
            let s = book.q.surah(r.surah)?;
            format!("{} {r}", s.transliteration)
        },
        reference_ar: {
            let s = book.q.surah(r.surah)?;
            format!("{} {}", s.plain_name(), arabic_digits(&r.to_string()))
        },
        open: r.to_string(),
        progress: m.state.progress(),
        khatms: m.state.khatms,
        surah_ar: surah.short_name().to_string(),
        surah: surah.transliteration.clone(),
        ayah: last.ayah,
        ayahs: surah.ayahs,
        juz: book.q.ayah(last).map(|a| a.juz).unwrap_or(1),
        reciting: playing.and_then(|g| book.q.at(g)).map(|r| r.to_string()),
        lang: own,
    })
}

// ── Bar chip ─────────────────────────────────────────────────────────────

thread_local! {
    /// When the wave started, for its phase.
    static WAVE_T0: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// The wave's bar heights at `level`, `seconds` after it started moving
/// (`None`: paused, at rest).
fn wave_heights(level: f32, seconds: Option<f32>) -> [f32; WAVE_BARS] {
    let scale = if seconds.is_some() { 1.0 } else { PAUSED_SCALE };
    let lift = (level * WAVE_LEVEL_GAIN).clamp(WAVE_LEVEL_MIN, 1.0) * scale;
    std::array::from_fn(|i| {
        let k = i as f32;
        let phase = seconds.unwrap_or(0.0) * (WAVE_RATE + k * WAVE_RATE_STEP) + k * WAVE_PHASE_STEP;
        WAVE_MIN_PX + (WAVE_MAX_PX - WAVE_MIN_PX) * lift * (0.55 + 0.45 * phase.sin())
    })
}

/// The recitation's wave. Only its bars are painted again while it moves:
/// the bar around it stays as it is.
fn wave(player: Player, moving_since: Option<Instant>, accent: Color) -> impl IntoElement {
    let alpha = if moving_since.is_some() { 1.0 } else { PAUSED_SCALE + 0.2 };
    let inks: [gpui::Hsla; WAVE_BARS] = std::array::from_fn(|i| accent.mix(partner(accent), i as f32 / WAVE_BARS as f32).with_alpha(alpha).hsla());
    let paint = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
        let heights = wave_heights(player.level(), moving_since.map(|t| t.elapsed().as_secs_f32()));
        for (i, (h, ink)) in heights.into_iter().zip(inks).enumerate() {
            let at = point(bounds.left() + px(i as f32 * (WAVE_BAR_W_PX + WAVE_BAR_GAP_PX)), bounds.top() + (bounds.size.height - px(h)) / 2.0);
            window.paint_quad(gpui::fill(Bounds::new(at, size(px(WAVE_BAR_W_PX), px(h))), ink).corner_radii(px(WAVE_BAR_W_PX / 2.0)));
        }
        true
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            if moving_since.is_some() {
                window.paint_live(bounds, CHIP_FRAME, Rc::new(paint), cx);
            } else {
                paint(bounds, window, cx);
            }
        },
    )
    .flex_none()
    .w(px(WAVE_BARS as f32 * (WAVE_BAR_W_PX + WAVE_BAR_GAP_PX) - WAVE_BAR_GAP_PX))
    .h(px(WAVE_MAX_PX))
}

fn bar_view(palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let shared = model(cx);
    let (current, status, player) = {
        let m = shared.borrow();
        m.views.track(window);
        (m.playback.current(), m.playback.status, m.player.clone())
    };
    let ink = palette.on_surface_variant;
    let Some(g) = current else {
        WAVE_T0.with(|c| c.set(None));
        return icon("book", crate::style::bar_icon(BAR_ICON_PX), ink).into_any_element();
    };
    let playing = matches!(status, Status::Playing | Status::Loading);
    let t0 = WAVE_T0.with(|c| {
        let t = c.get().unwrap_or_else(Instant::now);
        c.set(Some(t));
        t
    });
    let label = book(&shared).and_then(|b| b.q.at(g)).map(|r| digits(r.to_string())).unwrap_or_default();
    div()
        .row()
        .items_center()
        .gap(px(BAR_GAP_PX))
        .font_features(tabular_nums())
        .child(wave(player, playing.then_some(t0), gold(palette)))
        .child(div().text_color(if playing { palette.on_surface.hsla() } else { ink.hsla() }).child(label))
        .into_any_element()
}

/// Draws the current view again at the next local midnight, for what is
/// picked by the day.
pub(crate) fn redraw_at_midnight(window: &mut Window, cx: &mut App) {
    let now = Local::now();
    let midnight = now.date_naive().succ_opt().and_then(|d| d.and_hms_opt(0, 0, 0)).and_then(|t| t.and_local_timezone(Local).earliest());
    if let Some(left) = midnight.and_then(|m| (m - now).to_std().ok()) {
        redraw_in(left + EXPIRY_MARGIN, window, cx);
    }
}

// ── Sidebar card ─────────────────────────────────────────────────────────

fn sidebar_view(palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let shared = model(cx);
    shared.borrow().views.track(window);
    redraw_at_midnight(window, cx);
    shared.borrow_mut().shown.card = true;
    ensure(&shared, cx);
    let f = fonts(cx);
    let accent = gold(palette);
    let muted = palette.on_surface_variant;
    let head = |trailing: Option<AnyElement>| {
        div()
            .row()
            .items_center()
            .gap(px(tokens::SM))
            .child(icon("book", SIDEBAR_ICON_PX, accent))
            .child(div().flex_1().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).text_color(muted.hsla()).child(t("Qur'an")))
            .when_some(trailing, |el, x| el.child(x))
    };
    let Some(book) = book(&shared) else {
        let line = match &shared.borrow().data {
            Data::Working => t("Getting the Qur'an ready…"),
            Data::Failed(_) => t("The download didn't finish; open the panel to try again"),
            Data::Offline => t("Offline mode is on: the Qur'an downloads once you're online"),
            _ => t("Open the panel to download the Qur'an"),
        };
        return card(palette)
            .flex()
            .flex_col()
            .gap(px(tokens::SM))
            .child(head(None))
            .child(div().id("quran-sidebar-open").cursor_pointer().text_size(px(text::body_s())).text_color(muted.hsla()).child(line).on_click(|_, _, cx| open_panel(cx)))
            .into_any_element();
    };
    let (progress, last) = {
        let m = shared.borrow();
        (m.state.progress(), continue_at(&shared))
    };
    let ring = div()
        .relative()
        .size(px(SIDEBAR_RING_PX))
        .flex_none()
        .child(crate::icons::ring(progress, SIDEBAR_RING_PX, SIDEBAR_RING_STROKE, accent, accent.with_alpha(0.18)))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(text::label() - 1.0))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular_nums())
                .text_color(accent.hsla())
                .child(digits(format!("{}%", (progress * 100.0).floor() as u32))),
        )
        .into_any_element();
    let r = book.q.at(last).unwrap_or(Ref::new(1, 1));
    let surah = book.q.surah(r.surah);
    let resume = {
        let shared = shared.clone();
        div()
            .id("quran-sidebar-continue")
            .flex()
            .flex_col()
            .cursor_pointer()
            .child(div().text_size(px(text::label())).text_color(muted.hsla()).child(t("Continue reading")))
            .child(
                div()
                    .row()
                    .items_baseline()
                    .gap(px(tokens::SM))
                    .child(div().font_family(f.scripture.clone()).text_size(px(SIDEBAR_NAME_PX)).text_color(accent.hsla()).child(surah.map(|s| s.short_name().to_string()).unwrap_or_default()))
                    .child(div().text_size(px(text::body_s())).font_weight(FontWeight::SEMIBOLD).font_features(tabular_nums()).child(book.place(last))),
            )
            .on_click(move |_, _, cx| open_at(&shared, last, cx))
    };
    let today = book.today().map(|g| {
        use super::reading::{compact, link};
        let a = book.q.ayah_at(g).map(|a| a.text.clone()).unwrap_or_default();
        let mark = book.q.at(g).map(|r| ayah_mark(r.ayah)).unwrap_or_default();
        let tint = super::panel_fx::readable(palette.primary, palette);
        // Whole with its meaning, scrolling in the card when it is long; the
        // reader is one link away.
        let arabic = (div().font_family(f.scripture.clone()).text_size(px(SIDEBAR_ARABIC_PX)).line_height(gpui::relative(ARABIC_LINE_EM)).text_right(), format!("{a}\u{00A0}{mark}"));
        let meaning = book.meaning_of(g).filter(|_| !arabic_ui()).map(|m| (div().text_size(px(text::body_s())).text_color(muted.hsla()), m.to_string()));
        let open = {
            let shared = shared.clone();
            link("quran-sidebar-open", t("Open in the reader"), tint, move |cx| open_at(&shared, g, cx))
        };
        let key = book.reference(g);
        div()
            .pt(px(tokens::SM))
            .flex()
            .flex_col()
            .gap(px(tokens::XS))
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(tokens::SM))
                    .child(div().flex_1().text_size(px(text::label())).font_weight(FontWeight::SEMIBOLD).text_color(accent.hsla()).child(t("Ayah of the day")))
                    .child(div().text_size(px(text::label())).text_color(muted.hsla()).font_features(tabular_nums()).child(key.clone())),
            )
            .child(compact("quran-sidebar-text", &key, std::iter::once(arabic).chain(meaning), t("End of the verse"), accent, false, open, palette, window, cx))
    });
    card(palette).text_start().flex().flex_col().gap(px(tokens::SM)).child(head(Some(ring))).child(resume).when_some(today, |el, x| el.child(x)).into_any_element()
}

// ── Commands ─────────────────────────────────────────────────────────────

fn surah_json(book: &Book, n: u16) -> Value {
    let Some(s) = book.q.surah(n) else { return Value::Null };
    json!({
        "number": s.number,
        "name": s.name,
        "name_short": s.short_name(),
        "transliteration": s.transliteration,
        "meaning": s.meaning,
        "revelation": s.revelation.id(),
        "ayahs": s.ayahs,
        "first_global": s.first,
        "juz": book.q.ayah(Ref::new(n, 1)).map(|a| a.juz),
        "bismillah": s.has_bismillah(),
    })
}

fn ayah_json(shared: &Shared, book: &Book, g: u16) -> Value {
    let (Some(r), Some(a)) = (book.q.at(g), book.q.ayah_at(g)) else { return Value::Null };
    json!({
        "ref": r.to_string(),
        "surah": r.surah,
        "ayah": r.ayah,
        "global": g,
        "reference": book.reference(g),
        "arabic": a.text,
        "meaning": book.meaning_of(g),
        "meaning_edition": book.edition(),
        "juz": a.juz,
        "page": a.page,
        "sajda": a.sajda,
        "link": link(r),
        "bookmarked": shared.borrow().state.is_bookmarked(r),
    })
}

/// Commands that answer without the book, so they never wait for one that
/// was let go (or have its missing files downloaded): the panel opens at
/// once and the book follows, `quran load` and `quran download` read it
/// themselves, and nothing is recited while it is away.
const WITHOUT_BOOK: &[&str] =
    &["quran open", "quran language", "quran status", "quran load", "quran download", "quran remove", "quran editions", "quran pause", "quran resume", "quran stop"];

/// `spec`, answering once a book that was let go is read again (a few
/// hundredths of a second, off the UI thread). With a book loaded, or none
/// at all, it answers as it did.
fn with_book(mut spec: CommandSpec) -> CommandSpec {
    if WITHOUT_BOOK.contains(&spec.path) {
        return spec;
    }
    let handler = spec.handler.clone();
    spec.handler = Rc::new(move |args, cx| {
        let shared = model(cx);
        if !shared.borrow().returning() {
            let answer = handler(args, cx);
            at_rest::used(&shared, cx);
            return answer;
        }
        ensure(&shared, cx);
        let (back_tx, back) = async_channel::bounded::<()>(1);
        shared.borrow_mut().waiters.push(back_tx);
        let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
        let (handler, args, lang) = (handler.clone(), args.clone(), own_lang(cx));
        cx.spawn(async move |cx| {
            let _ = back.recv().await;
            let answer = cx.update(|cx| {
                let _lang = mandara_i18n::scoped(lang);
                handler(&args, cx)
            });
            let _ = tx.try_send(match answer {
                Ok(Output::Value(v)) => Ok(v.to_string()),
                Ok(Output::Pending(rx)) => rx.recv().await.unwrap_or_else(|_| Err(t("The Qur'an plugin stopped").into())),
                Err(e) => Err(e),
            });
        })
        .detach();
        Ok(Output::Pending(rx))
    });
    spec
}

/// The loaded book, or why there is none (for commands).
fn need_book(cx: &mut App) -> Result<(Shared, Arc<Book>), String> {
    let shared = model(cx);
    ensure(&shared, cx);
    let b = book(&shared);
    match (b, &shared.borrow().data) {
        (Some(b), _) => Ok((shared.clone(), b)),
        (None, Data::Working | Data::Idle) => Err(t("The Qur'an is still downloading; try again in a moment (`quran status`)").into()),
        (None, Data::Offline) => Err(t("Offline mode is on and the Qur'an isn't downloaded yet").into()),
        (None, Data::Removed) => Err(t("The Qur'an was removed; run `quran download`").into()),
        (None, Data::Failed(e)) => Err(tf("The download failed: {error} (`quran download` tries again)", &[("error", e)])),
        (None, Data::Ready(_)) => Err(t("The Qur'an isn't loaded").into()),
    }
}

fn select(book: &Book, text: &str) -> Result<Selection, String> {
    book.q.select(text)
}

/// The ayah a reference names (a surah alone: its first ayah).
fn global_of(book: &Book, text: &str) -> Result<u16, String> {
    let sel = select(book, text)?;
    book.q.globals(sel).next().ok_or_else(|| tf("No surah or ayah {reference}", &[("reference", &text)]))
}

fn playback_json(shared: &Shared, book: Option<&Book>) -> Value {
    let m = shared.borrow();
    let s = &m.playback;
    let current = s.current();
    json!({
        "status": s.status,
        "reciter": (!s.reciter.is_empty()).then(|| s.reciter.clone()),
        "current": current.and_then(|g| book.and_then(|b| b.q.at(g))).map(|r| r.to_string()),
        "queue_length": s.queue.len(),
        "position": (!s.queue.is_empty()).then_some(s.index + 1),
        "download": s.download,
        "error": m.play_error,
    })
}

fn status_json(shared: &Shared) -> Value {
    let book = book(shared);
    let m = shared.borrow();
    // One let go is as ready as a loaded one: it is on disk.
    let about = book.as_ref().map(|b| About::of(b, &m.state)).or_else(|| m.resting.clone());
    let (state, error) = match &m.data {
        Data::Idle | Data::Working if m.returning() => ("ready", None),
        Data::Idle => ("idle", None),
        Data::Working => ("downloading", None),
        Data::Ready(_) => ("ready", None),
        Data::Failed(e) => ("failed", Some(e.clone())),
        Data::Offline => ("offline", None),
        Data::Removed => ("removed", None),
    };
    let progress = m.progress.map(|p| json!({ "stage": p.stage, "done_bytes": p.done, "total_bytes": p.total }));
    let About { edition, name, last } = about.unwrap_or_default();
    drop(m);
    json!({
        "state": state,
        "error": error,
        "progress": progress,
        "meaning_edition": edition,
        "meaning_name": name,
        "meaning_error": shared.borrow().meaning_error,
        "source": "Tanzil Uthmani text via api.alquran.cloud",
        "last_read": last,
        "khatm_progress": shared.borrow().state.progress(),
        "khatms": shared.borrow().state.khatms,
        "bookmarks": shared.borrow().state.bookmarks.len(),
        "recitation": playback_json(shared, book.as_deref()),
    })
}

/// `quran status`: the model's state plus what is on disk (read off the
/// UI thread).
fn status_command(cx: &mut App) -> Output {
    let shared = model(cx);
    let mut v = status_json(&shared);
    let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
    cx.background_spawn(async move {
        let u = store::usage();
        v["disk"] = json!({ "text_bytes": u.text_bytes, "meanings": u.meanings, "audio_files": u.audio_files, "audio_bytes": u.audio_bytes, "total_bytes": u.total(), "folder": store::dir(), "audio_folder": store::cache_dir() });
        let _ = tx.try_send(Ok(v.to_string()));
    })
    .detach();
    Output::Pending(rx)
}

fn register_commands(r: &mut PluginRegistry) {
    // Every command answers in the plugin's own language, once a book let go
    // is back.
    let mut cmd = |spec: CommandSpec| r.command(ID, plugin_lang::speaking(with_book(spec), own_lang));
    cmd(plugin_lang::language_command(ID, "quran language", "quran language fr"));
    cmd(CommandSpec::new("quran open", tk("Open the Qur'an panel"), |_, cx| {
        open_panel(cx);
        Ok(json!({"panel": ID}))
    }).example("quran open"));
    cmd(CommandSpec::new_output("quran copy-image", tk("Copy an ayah and its design as a complete PNG image"), |a, cx| share::command(&a.rest(0), cx))
        .arg(ArgSpec::required("ref", ArgKind::String, tk("an ayah, such as 2:255")))
        .example("quran copy-image 2:255"));
    cmd(
        CommandSpec::new("quran peek", tk("Look at the ayah of another day (days after today, or before it when negative) without moving your place"), |a, cx| {
            let days = if a.get(0).is_some() { a.int(0)? } else { 1 };
            let (shared, book) = need_book(cx)?;
            let g = book.ayah_of_day(days).ok_or_else(|| t("Nothing to show").to_string())?;
            let mut v = ayah_json(&shared, &book, g);
            v["days"] = json!(days);
            v["date"] = json!((Local::now().date_naive() + chrono::Duration::days(days)).format("%Y-%m-%d").to_string());
            v["place_moved"] = json!(false);
            Ok(v)
        })
        .arg(ArgSpec::optional("days", ArgKind::Integer, tk("how many days ahead (1 when left out; negative looks back)")))
        .example("quran peek")
        .example("quran peek 7"),
    );
    cmd(
        CommandSpec::new("quran surahs", tk("The 114 surahs: names, meaning, Makki or Madani and ayah counts"), |_, cx| {
            let (_, book) = need_book(cx)?;
            Ok(json!((1..=mandara_services::quran::text::SURAHS).map(|n| surah_json(&book, n)).collect::<Vec<_>>()))
        }),
    );
    cmd(
        CommandSpec::new("quran read", tk("Open the reader at a surah or ayah and return its text and meaning"), |a, cx| {
            let (shared, book) = need_book(cx)?;
            let sel = select(&book, &a.rest(0))?;
            let globals: Vec<u16> = book.q.globals(sel).collect();
            let first = *globals.first().ok_or_else(|| t("Nothing to read").to_string())?;
            open_at(&shared, first, cx);
            read_at(&shared, first, cx);
            let surah = book.q.at(first).map(|r| surah_json(&book, r.surah)).unwrap_or(Value::Null);
            Ok(json!({ "surah": surah, "ayahs": globals.iter().map(|g| ayah_json(&shared, &book, *g)).collect::<Vec<_>>() }))
        })
        .arg(ArgSpec::required("ref", ArgKind::String, tk("a surah (2, al-baqara) or an ayah (2:255), or a range (2:255-257)")))
        .example("quran read 2:255")
        .example("quran read al-kahf")
        .example("quran read 36"),
    );
    cmd(
        CommandSpec::new("quran today", tk("The ayah of the day with its meaning"), |_, cx| {
            let (shared, book) = need_book(cx)?;
            let g = book.today().ok_or_else(|| t("Nothing to show").to_string())?;
            Ok(ayah_json(&shared, &book, g))
        }),
    );
    cmd(
        CommandSpec::new_output("quran search", tk("Search the Arabic (without diacritics) and the meaning; every word must match"), |a, cx| {
            let (shared, book) = need_book(cx)?;
            let query = a.rest(0);
            let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
            let task = cx.background_spawn({
                let book = book.clone();
                async move { search::search(book.index(), &book.q, &query, COMMAND_SEARCH_MAX) }
            });
            cx.spawn(async move |cx| {
                let hits = task.await;
                let v = cx.update(|_| json!({ "total": hits.total, "shown": hits.ayahs.len(), "ayahs": hits.ayahs.iter().map(|g| ayah_json(&shared, &book, *g)).collect::<Vec<_>>() }));
                let _ = tx.try_send(Ok(v.to_string()));
            })
            .detach();
            Ok(Output::Pending(rx))
        })
        .arg(ArgSpec::required("query", ArgKind::String, tk("words in Arabic or in your language, or a reference")))
        .example("quran search الحي القيوم")
        .example("quran search patience"),
    );
    cmd(
        CommandSpec::new("quran bookmarks", tk("Your bookmarked ayahs, newest first"), |_, cx| {
            let (shared, book) = need_book(cx)?;
            let marks = shared.borrow().state.bookmarks.clone();
            Ok(json!(marks
                .iter()
                .filter_map(|b| {
                    let g = book.q.global(b.at_ref)?;
                    let mut v = ayah_json(&shared, &book, g);
                    v["bookmarked_at"] = json!(b.at);
                    Some(v)
                })
                .collect::<Vec<_>>()))
        }),
    );
    for (path, add) in [("quran bookmark add", true), ("quran bookmark remove", false)] {
        cmd(
            CommandSpec::new(path, if add { tk("Bookmark an ayah") } else { tk("Remove a bookmark") }, move |a, cx| {
                let (shared, book) = need_book(cx)?;
                let g = global_of(&book, &a.rest(0))?;
                let at = book.q.at(g).ok_or_else(|| t("Nothing to bookmark").to_string())?;
                let changed_now = {
                    let mut m = shared.borrow_mut();
                    if add { m.state.bookmark(at, Local::now().timestamp()) } else { m.state.unbookmark(at) }
                };
                if changed_now {
                    save_now(&shared, cx);
                    changed(&shared, cx);
                }
                Ok(json!({ "ref": at.to_string(), "bookmarked": add, "changed": changed_now }))
            })
            .arg(ArgSpec::required("ref", ArgKind::String, tk("an ayah: 2:255 or al-baqara:255")))
            .example(if add { "quran bookmark add 2:255" } else { "quran bookmark remove 2:255" }),
        );
    }
    cmd(
        CommandSpec::new("quran play", tk("Recite an ayah, a range or a whole surah (the reader follows along)"), |a, cx| {
            let (shared, book) = need_book(cx)?;
            let sel = select(&book, &a.rest(0))?;
            let queue = play(&shared, sel, cx)?;
            changed(&shared, cx);
            Ok(json!({ "status": "loading", "reciter": settings(cx).reciter.id, "first": book.q.at(queue[0]).map(|r| r.to_string()), "last": queue.last().and_then(|g| book.q.at(*g)).map(|r| r.to_string()), "ayahs": queue.len() }))
        })
        .arg(ArgSpec::required("ref", ArgKind::String, tk("2:255, 2:255-257, 2:255- (to the surah's end), 36 or yaseen")))
        .example("quran play 1")
        .example("quran play 2:255")
        .example("quran play 2:285-286"),
    );
    cmd(
        CommandSpec::new("quran pause", tk("Pause the recitation"), |_, cx| {
            let shared = model(cx);
            let paused = shared.borrow().player.pause();
            sync_playback(&shared);
            let mut v = playback_json(&shared, book(&shared).as_deref());
            v["changed"] = json!(paused);
            Ok(v)
        }),
    );
    cmd(
        CommandSpec::new("quran resume", tk("Resume a paused recitation where it stopped"), |_, cx| {
            let shared = model(cx);
            let resumed = shared.borrow().player.resume();
            sync_playback(&shared);
            let mut v = playback_json(&shared, book(&shared).as_deref());
            v["changed"] = json!(resumed);
            Ok(v)
        }),
    );
    cmd(
        CommandSpec::new("quran stop", tk("Stop the recitation"), |_, cx| {
            let shared = model(cx);
            shared.borrow().player.stop();
            sync_playback(&shared);
            Ok(playback_json(&shared, book(&shared).as_deref()))
        }),
    );
    cmd(CommandSpec::new_output("quran download", tk("Download the Qur'an and the meaning in your language now (or load them); waits until done"), |_, cx| Ok(download_command(cx))));
    cmd(CommandSpec::new_output("quran status", tk("What is downloaded and loaded, its size, the khatm and the recitation"), |_, cx| Ok(status_command(cx))));
    cmd(CommandSpec::new_output("quran load", tk("Load the downloaded Qur'an from disk, downloading nothing; what is missing waits for `quran download`"), |_, cx| Ok(load_command(cx))));
    cmd(CommandSpec::new_output("quran remove", tk("Remove the downloaded text, meanings and cached recitations"), |_, cx| Ok(remove_command(cx))));
    cmd(
        CommandSpec::new_output("quran editions", tk("The translations available in your language (for Studio's translation setting)"), |_, cx| {
            let lang = mandara_i18n::language().code();
            let current = wanted_edition(cx);
            let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
            cx.background_spawn(async move {
                let result = store::editions().map(|list| {
                    let mine: Vec<Value> = list
                        .into_iter()
                        .filter(|e| e.language == lang)
                        .map(|e| json!({ "identifier": e.identifier, "name": e.name, "english_name": e.english_name, "current": current.as_deref() == Some(e.identifier.as_str()) }))
                        .collect();
                    json!({ "language": lang, "editions": mine }).to_string()
                });
                let _ = tx.try_send(result);
            })
            .detach();
            Ok(Output::Pending(rx))
        }),
    );
}

// ── Registration ─────────────────────────────────────────────────────────

/// Plate radius of the ayah widget, reference px.
const AYAH_PLATE_RADIUS_PX: f32 = 30.0;
const PROGRESS_PLATE_RADIUS_PX: f32 = 26.0;

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(ID, tk("Qur'an"), tk("Read the whole Qur'an with its meaning, listen to it recited, keep your place and your khatm (opt-in)"), Some(Zone::Right)).opt_in(),
        |window, cx, panel_cx| {
            let shared = model(cx);
            // The content downloads when the plugin is first switched on.
            ensure(&shared, cx);
            let bar = model_view(None, plugin_lang::in_language(own_lang, bar_view), window, cx);
            let sidebar = model_view(None, plugin_lang::in_language(own_lang, sidebar_view), window, cx);
            let panel = panel::build(panel_cx, window, cx);
            PluginInstance {
                bar: Some(bar),
                panel: Some(panel),
                sidebar: Some(sidebar),
                on_click: None,
                // A right-click pauses or resumes a recitation.
                on_secondary_click: Some(Rc::new(|_, cx| {
                    let shared = model(cx);
                    if toggle_pause(&shared) {
                        changed(&shared, cx);
                    }
                })),
            }
        },
    );
    // The text the card showed rests once nothing else shows it.
    r.sidebar_card(ID, mandara_plugins::CardRelease::shared(|cx| unshown(cx, |shown| &mut shown.card)));
    // Registered after the plugin (registering clears a plugin's kinds).
    use mandara_config::desktop_widgets::{DesktopWidget, Look, Plate, QuranLayout, QuranWidget, WidgetKind};
    let one = |w: QuranWidget| vec![DesktopWidget { kind: WidgetKind::Quran(w), ..DesktopWidget::default() }];
    r.desktop_widget(
        DesktopWidgetType::new(ID, "ayah", tk("Ayah of the day"), tk("Today's ayah in calligraphy under an arch, with its meaning"), "book", move || {
            one(QuranWidget { look: Look { plate: Plate::Glass, plate_radius: AYAH_PLATE_RADIUS_PX, ..Look::default() }, ..QuranWidget::default() })
        })
        .in_menu(),
    );
    r.desktop_widget(DesktopWidgetType::new(ID, "progress", tk("Khatm progress"), tk("Your khatm as a ring, with the surah you're reading and a click to continue"), "book", move || {
        one(QuranWidget { layout: QuranLayout::Progress, look: Look { plate: Plate::Glass, plate_radius: PROGRESS_PLATE_RADIUS_PX, ..Look::default() }, ..QuranWidget::default() })
    }));
    register_commands(r);
}

/// A surah's name for a heading: Arabic in Arabic, else the
/// transliteration.
pub(crate) fn surah_title(book: &Book, n: u16) -> SharedString {
    book.q.surah(n).map(|s| if arabic_ui() { s.plain_name() } else { s.transliteration.clone() }).unwrap_or_default().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_speaks_in_whole_percents() {
        let at = |done, total| Snapshot { download: Some(player::DownloadProgress { done, total }), ..Snapshot::default() };
        assert_eq!(download_percent(&Snapshot::default()), None);
        assert_eq!(download_percent(&at(10, 0)), Some(None));
        assert_eq!(download_percent(&at(500, 1000)), download_percent(&at(509, 1000)));
        assert_ne!(download_percent(&at(509, 1000)), download_percent(&at(510, 1000)));
    }

    #[test]
    fn the_wave_rests_lower_than_it_plays_and_stays_in_its_box() {
        assert_eq!(wave_heights(1.0, None), wave_heights(1.0, None));
        for (rest, plays) in wave_heights(1.0, None).into_iter().zip(wave_heights(1.0, Some(0.0))) {
            assert!(rest < plays);
        }
        for tenth in 0..100 {
            assert!(wave_heights(1.0, Some(tenth as f32 / 10.0)).iter().all(|h| (WAVE_MIN_PX..WAVE_MAX_PX + 0.01).contains(h)));
        }
    }

    fn tiny() -> Quran {
        serde_json::from_value(json!({"format":1,"edition":"quran-uthmani","bismillah":"","surahs":[{"number":1,"name":"الفاتحة","transliteration":"Al-Fatihah","meaning":"The Opening","revelation":"makki","ayahs":1,"first":1}],"ayahs":[{"text":"كلمة","juz":1,"page":1,"hizb_quarter":1,"sajda":false}],"juz_starts":[{"surah":1,"ayah":1}]})).unwrap()
    }

    /// `quran load` (sent by Studio when its download stopped part-way)
    /// brings a removed, failed or idle plugin to the saved text, and the
    /// saved meaning when there is one; it never replaces a loaded book or
    /// races a running load, and with no text saved it changes nothing.
    #[test]
    fn loading_what_is_saved_reads_the_text_without_its_missing_meaning() {
        for data in [Data::Removed, Data::Idle, Data::Failed("x".into()), Data::Offline, Data::Working] {
            assert!(loads_saved(&data, false));
            assert!(!loads_saved(&data, true), "a running load reads the files itself");
        }
        let (book, missing) = saved_book(Some(tiny()), None, Some("en.sahih")).expect("the text is saved");
        assert!(book.meaning.is_none());
        assert!(missing.is_some(), "the meaning waits, and the panel offers it");
        assert!(!loads_saved(&Data::Ready(Arc::new(book)), false));
        let meaning = Translation { edition: "en.sahih".into(), name: "n".into(), language: "en".into(), rtl: false, texts: vec!["m".into()] };
        let (book, missing) = saved_book(Some(tiny()), Some(meaning), Some("en.sahih")).unwrap();
        assert_eq!((book.edition(), missing), (Some("en.sahih"), None));
        assert!(saved_book(Some(tiny()), None, None).is_some_and(|(_, missing)| missing.is_none()), "Arabic only");
        assert!(saved_book(None, None, Some("en.sahih")).is_none(), "nothing saved, nothing loaded");
    }

    /// A `quran remove` after a `quran load` started takes the read back:
    /// it doesn't bring the removed book back, though the state it finds
    /// (Removed) is one a load fills. A load started after the removal
    /// still lands, and only the newest of two reads does.
    #[test]
    fn a_removal_calls_off_a_saved_load_still_on_its_way() {
        let mut loads = SavedLoads::default();
        let read = loads.start();
        assert!(loads.lands(read, &Data::Idle, false));
        loads.call_off();
        assert!(!loads.lands(read, &Data::Removed, false), "removed after the read began");
        let again = loads.start();
        assert!(loads.lands(again, &Data::Removed, false), "a load after the removal reads what is left");
        assert!(!loads.lands(again, &Data::Removed, true), "a running load reads the files itself");
        let newer = loads.start();
        assert!(!loads.lands(again, &Data::Idle, false));
        assert!(loads.lands(newer, &Data::Idle, false));
    }

    /// The book rests again once the last place that shows it is gone, told
    /// once.
    #[test]
    fn the_last_place_gone_lets_the_book_rest() {
        let mut shown = Shown { card: true, widget: true };
        assert!(!shown.gone(|s| &mut s.widget), "the card still shows it");
        assert!(!shown.gone(|s| &mut s.widget));
        assert!(shown.gone(|s| &mut s.card));
        assert!(!shown.gone(|s| &mut s.card), "already gone");
    }

    /// Asking about the plugin, or loading and removing its files, must not
    /// wait for the book or have anything downloaded.
    #[test]
    fn commands_without_the_book_are_real_ones_and_answer_as_they_are() {
        let mut r = PluginRegistry::default();
        register(&mut r);
        for path in WITHOUT_BOOK {
            assert!(r.commands.all().iter().any(|c| c.path == *path), "{path}");
            let spec = CommandSpec::new(path, "", |_, _| Ok(Value::Null));
            let handler = spec.handler.clone();
            assert!(Rc::ptr_eq(&with_book(spec).handler, &handler), "{path}");
        }
        let spec = CommandSpec::new("quran today", "", |_, _| Ok(Value::Null));
        let handler = spec.handler.clone();
        assert!(!Rc::ptr_eq(&with_book(spec).handler, &handler));
    }

    /// Warm views reuse resolved settings; language and config edits still take effect.
    #[test]
    fn settings_cache_tracks_config_and_plugin_language_without_loading_data() {
        let mut config = mandara_config::ShellConfig::default();
        let mut cache = SettingsCache::<Settings>::new();
        let snapshot = Arc::new(config.clone());
        let first = cache.get(&snapshot, Lang::En, ());
        assert!(Rc::ptr_eq(&first, &cache.get(&snapshot, Lang::En, ())));
        assert!(first.translation.is_empty());
        config.plugins.settings.entry(ID.into()).or_default().insert("translation".into(), toml::Value::String("demo-edition".into()));
        let changed = cache.get(&Arc::new(config), Lang::Ar, ());
        assert!(!Rc::ptr_eq(&first, &changed));
        assert_eq!(changed.lang, Lang::Ar);
        let held = SETTINGS.with(|cache| cache.borrow_mut().get(&snapshot, Lang::En, ()));
        clear_settings();
        assert!(!Rc::ptr_eq(&held, &SETTINGS.with(|cache| cache.borrow_mut().get(&snapshot, Lang::En, ()))));
        clear_settings();
        assert_eq!(changed.translation, "demo-edition");
    }


    #[test]
    fn sizes_grow() {
        assert!(ArabicSize::Small.reader_px() < ArabicSize::Medium.reader_px() && ArabicSize::Medium.reader_px() < ArabicSize::Large.reader_px());
        assert!(WAVE_MIN_PX < WAVE_MAX_PX && (0.0..1.0).contains(&PAUSED_SCALE));
    }

    #[test]
    fn marks_and_digits() {
        assert_eq!(ayah_mark(255), "\u{FD3F}٢٥٥\u{FD3E}");
        assert_eq!(link(Ref::new(2, 255)), "https://quran.com/2/255");
    }
}
