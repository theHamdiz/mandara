//! Jannah: a constant, gentle reminder of Paradise as the final home: what
//! it is, how to get there, what to do and what to avoid. A reminder from
//! the Qur'an and the hadith, a fresh one at random each time the panel or
//! the sidebar opens (never the one just shown or one shown lately, and
//! the same on every surface open at once): a slim arch glyph in the bar
//! (optionally with today's step), a panel (the reminder under an arch
//! with its meaning and reference, today's step and this week's dots, and
//! Paths, Qur'an, Hadith and Saved), a sidebar card and desktop widgets
//! (`verse`, `quote`, `step`), which keep theirs for a day (or an hour).
//! Opt-in.
//!
//! Content comes from `mandara_services::jannah` (bundled verbatim; Qur'an
//! meanings are fetched once per language from api.alquran.cloud and
//! cached, never while offline). The picking rules live in
//! [`mandara_services::jannah::recent`]; the shell only tells them when a
//! surface opens. Nothing ticks while idle: one timer waits for the
//! widgets' next period (or the morning reminder), and the bar's glint
//! animates only for the moment the item changes. Saved items and done
//! days live in `~/.local/state/mandara/jannah.json`, what was shown
//! lately in `jannah-recent.json` beside it; both are read and written off
//! the UI thread (the latter coalesced).
//!
//! Settings (`[plugins.settings.jannah]`): `rotate` (`daily` / `hourly`),
//! `sources` (`both` / `quran` / `hadith`), `show_translation`,
//! `arabic_size` (`small` / `medium` / `large`), `bar_label` (`glyph` /
//! `step`), `morning_reminder`.
//!
//! Commands: `jannah today|next|prev|peek [n]|show <ref>|search
//! <query>|paths|path <key>|step|step done|step peek [days]|saved|save
//! <ref>|unsave <ref>`.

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
pub(crate) mod panel;
mod share;

#[cfg(test)]
pub(super) use share::longest_export_document;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use gpui::{AnyElement, App, AppContext as _, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_i18n::{Lang, t, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, DesktopWidgetType, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::jannah::catalog::{self, Item, ItemId, catalog};
use mandara_services::jannah::meanings::{self, Meaning, Meanings};
use mandara_services::jannah::paths::Path;
use mandara_services::jannah::recent::{self, Memory, Pool, Reminders};
use mandara_services::jannah::reminders::{self, Plan, Sent};
use mandara_services::jannah::rotation::{self, Rotate, Sources};
use mandara_services::jannah::search::{self, Entry};
use mandara_services::jannah::state::{self, State};
use mandara_theme::{Color, MandaraPalette};
use serde_json::{Value, json};

use super::at_rest::{self, Rest, Rests};
use super::panel_fx::{ViewSet, readable};
use super::{model_view, plugin_lang};
use crate::bidi::Bidi as _;
use crate::fonts::{fonts, tabular_nums};
use crate::icons::icon;
use crate::kit::{card, text, tokens};
use crate::state::config;

use super::settings_cache::{ConfigSettings, SettingsCache};
mod progress;
mod reminder_commands;
use progress::{Progress, ProgressCache};

pub const ID: &str = "jannah";

// ── Sizes & timing ───────────────────────────────────────────────────────

/// Longest Arabic (characters) of a desktop widget's own pick, so most sit
/// there without scrolling.
const WIDGET_LIMIT: usize = 320;
/// Bar chip: glyph size, gap, and the step title's widest run.
const BAR_ICON_PX: f32 = 14.0;
const BAR_GAP_PX: f32 = 6.0;
const BAR_STEP_MAX_PX: f32 = 180.0;
/// The bar's gold glint: how long it sweeps, the band's width and its
/// strongest alpha.
const GLINT: Duration = Duration::from_millis(1100);
const GLINT_BAND_PX: f32 = 6.0;
const GLINT_ALPHA: f32 = 0.85;
/// Sidebar card: glyph, Arabic size, the check.
const SIDEBAR_ICON_PX: f32 = 15.0;
const SIDEBAR_ARABIC_PX: f32 = 19.0;
const SIDEBAR_CHECK_PX: f32 = 26.0;
/// Arabic line height (em): room for tashkeel above and below.
pub(crate) const ARABIC_LINE_EM: f32 = 1.95;
/// The same for a verse with pause signs: they rise 1.8 em above the
/// baseline and a deep tail falls 0.6 em below it.
pub(crate) const VERSE_LINE_EM: f32 = 2.4;

/// The line height (em) `words` need.
pub(crate) fn line_em(words: &str) -> f32 {
    if crate::fonts::has_pause_signs(words) { VERSE_LINE_EM } else { ARABIC_LINE_EM }
}

/// Ticks land this far past the boundary they wait for.
const TICK_MARGIN: Duration = Duration::from_millis(250);
/// What was shown is written this long after the last pick (a burst of
/// opens writes once).
const MEMORY_SAVE_DELAY: Duration = Duration::from_millis(1500);
/// When the next rotation can't be told, look again after this long.
const LONGEST_WAIT: chrono::Duration = chrono::Duration::days(1);
/// Results a `jannah search` returns at most.
const SEARCH_MAX: usize = 50;

// ── Settings ─────────────────────────────────────────────────────────────

/// How large the Arabic is set.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArabicSize {
    Small,
    Medium,
    Large,
}

impl ArabicSize {
    /// The hero's Arabic size, px.
    pub(crate) fn hero_px(self) -> f32 {
        match self {
            ArabicSize::Small => 21.0,
            ArabicSize::Medium => 25.0,
            ArabicSize::Large => 30.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub rotate: Rotate,
    pub sources: Sources,
    pub translation: bool,
    pub arabic_size: ArabicSize,
    pub bar_step: bool,
    pub reminders: Plan,
    /// A spread asks for more reminders than fit between its two times.
    pub crowded: bool,
    /// Exact times that can't be read; the others count.
    pub unread_times: Box<[String]>,
    /// The language Jannah speaks: its own, else Mandara's.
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
            rotate: Rotate::parse(s.setting_str(ID, "rotate").unwrap_or("daily")),
            sources: Sources::parse(s.setting_str(ID, "sources").unwrap_or("both")),
            translation: s.setting(ID, "show_translation", true),
            arabic_size: match s.setting_str(ID, "arabic_size").unwrap_or("medium") {
                "small" => ArabicSize::Small,
                "large" => ArabicSize::Large,
                _ => ArabicSize::Medium,
            },
            bar_step: s.setting_str(ID, "bar_label").unwrap_or("glyph") == "step",
            reminders: reminders_plan(s),
            crowded: crowded(s),
            unread_times: unread_times(s),
            lang: language,
        }
    }
}

/// The `reminder_times` setting, as written: a list, or all of it in one
/// text. What isn't text stays, to be named as unreadable.
pub fn reminder_times(plugins: &mandara_config::PluginsConfig) -> Vec<String> {
    let text = |v: &toml::Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    match plugins.settings.get(ID).and_then(|table| table.get("reminder_times")) {
        Some(toml::Value::Array(list)) => list.iter().map(text).collect(),
        Some(one) => vec![text(one)],
        None => Vec::new(),
    }
}

/// The entries of `reminder_times` that name no time, when exact times are
/// asked for.
fn unread_times(plugins: &mandara_config::PluginsConfig) -> Box<[String]> {
    if reminders::mode(plugins.setting_str(ID, "reminders")) != Some(reminders::TIMES) {
        return Box::default();
    }
    not_times(plugins)
}

/// The entries of `reminder_times` that name no time, in use or not.
fn not_times(plugins: &mandara_config::PluginsConfig) -> Box<[String]> {
    reminders::read_times(&reminder_times(plugins)).1.into_iter().map(str::to_string).collect()
}

/// Whether the settings spread more reminders than fit between the two times.
fn crowded(plugins: &mandara_config::PluginsConfig) -> bool {
    reminders::crowded(
        plugins.setting_str(ID, "reminders"),
        plugins.setting(ID, "reminder_count", reminders::DEFAULT_COUNT),
        plugins.setting_str(ID, "reminder_start").unwrap_or(reminders::DEFAULT_START),
        plugins.setting_str(ID, "reminder_end").unwrap_or(reminders::DEFAULT_END),
    )
}

/// The reminders the settings ask for. Until `reminders` is set, the older
/// `morning_reminder` switch counts, untouched in the file.
fn reminders_plan(plugins: &mandara_config::PluginsConfig) -> Plan {
    Plan::resolve(&reminders::Raw {
        mode: plugins.setting_str(ID, "reminders"),
        morning: plugins.setting(ID, "morning_reminder", false),
        count: plugins.setting(ID, "reminder_count", reminders::DEFAULT_COUNT),
        start: plugins.setting_str(ID, "reminder_start").unwrap_or(reminders::DEFAULT_START),
        end: plugins.setting_str(ID, "reminder_end").unwrap_or(reminders::DEFAULT_END),
        times: &reminder_times(plugins),
    })
}

/// Jannah's own language (`None`: Mandara's), from its `language` setting.
pub(crate) fn own_lang(cx: &App) -> Option<Lang> {
    let config = config(cx).read(cx).snapshot();
    plugin_lang::own_language(config.plugins.setting_str(ID, "language").unwrap_or(plugin_lang::FOLLOW))
}

/// Whether the interface is Arabic (scripture only, no translation).
pub(crate) fn arabic_ui() -> bool {
    mandara_i18n::language() == Lang::Ar
}

/// Whether meanings show under the Arabic (never in Arabic).
pub(crate) fn wants_meaning(s: &Settings) -> bool {
    s.translation && s.lang != Lang::Ar
}

// ── The shared model ─────────────────────────────────────────────────────

/// Where the Qur'an meanings of the interface language stand.
#[derive(Clone)]
pub(crate) enum Fetch {
    Idle,
    Loading,
    Ready(Arc<Meanings>),
    Failed(String),
    /// Offline mode is on: Arabic only.
    Offline,
}

pub(crate) struct Model {
    pub state: State,
    /// Bumped per change; the newest write wins.
    generation: u64,
    progress: RefCell<ProgressCache>,
    pub edition: Option<&'static str>,
    pub fetch: Fetch,
    /// When the last fetch of the meanings failed.
    failed_at: Option<DateTime<Utc>>,
    /// The reminder (its time) that last looked for the meanings
    /// ([`ask_for_reminder`]).
    asked_for: Option<DateTime<Utc>>,
    /// Every view showing Jannah (bar chips, sidebar cards, panels).
    pub views: ViewSet,
    /// The pending wake-up and when it is due.
    timer: Option<Wake>,
    /// A due reminder the notification service didn't take.
    unsent: Option<Unsent>,
    /// The person's reminders as last seen ([`follow_plan`]).
    plan: Option<Plan>,
    /// The search index for `(language, meanings loaded)`.
    pub index: Option<((Lang, bool), Arc<Vec<Entry>>)>,
    /// An item a command asked the panel to open in the reader.
    pub open_request: Option<ItemId>,
    /// What the panel and sidebar show, what was shown lately and the
    /// desktop widgets' pick.
    reminders: Reminders,
    /// The remembered picks were read from disk (until then nothing is
    /// written, and the widgets wait).
    memory_loaded: bool,
    /// A pick happened before they were read: write once they are.
    memory_dirty: bool,
    /// The pending coalesced write of what was shown.
    memory_save: Option<Task<()>>,
    /// Bumped per pick; the newest write wins.
    memory_generation: u64,
    rest: Rest,
}

impl Rests for Model {
    const ID: &'static str = ID;

    fn rest(&mut self) -> &mut Rest {
        &mut self.rest
    }

    fn opens(_: &Shared, _: &mut App) {}

    /// The search index is built again by the next search.
    fn let_go(shared: &Shared, _: &mut App) -> bool {
        shared.borrow_mut().index.take().is_some()
    }
}

impl Model {
    fn new(state: State) -> Self {
        Model {
            state,
            generation: 0,
            progress: RefCell::default(),
            edition: None,
            fetch: Fetch::Idle,
            failed_at: None,
            asked_for: None,
            views: ViewSet::default(),
            timer: None,
            unsent: None,
            plan: None,
            index: None,
            open_request: None,
            reminders: Reminders::default(),
            memory_loaded: false,
            memory_dirty: false,
            memory_save: None,
            memory_generation: 0,
            rest: Rest::default(),
        }
    }

    fn done_on(&self, date: NaiveDate) -> bool {
        self.progress.borrow_mut().day(&self.state, self.generation, date)
    }

    fn progress(&self, date: NaiveDate, week_start: u32) -> Progress {
        self.progress.borrow_mut().get(&self.state, self.generation, date, week_start)
    }
}

pub(crate) type Shared = Rc<RefCell<Model>>;

struct GlobalJannah(Shared);

impl Global for GlobalJannah {}

/// The shell has started: its reminders were looked at once ([`init`]).
struct Started;

impl Global for Started {}

/// The unreadable times last named in the log.
struct Unread(Box<[String]>);

impl Global for Unread {}

/// The model, loaded on first use (the state file is a few KB).
pub(crate) fn model(cx: &mut App) -> Shared {
    if let Some(g) = cx.try_global::<GlobalJannah>() {
        return g.0.clone();
    }
    let mut loaded = Model::new(State::load(&state::path()));
    // With reminders on, the shell's start builds this. Later means they
    // were off until now.
    loaded.plan = cx.has_global::<Started>().then_some(Plan::Off);
    let shared: Shared = Rc::new(RefCell::new(loaded));
    cx.set_global(GlobalJannah(shared.clone()));
    load_memory(&shared, cx);
    follow_surfaces(&shared, cx);
    at_rest::follow(&shared, cx);
    ensure_timer(&shared, cx);
    shared
}

/// Reads what was shown lately off the UI thread (building the catalog
/// there too), then lets the widgets pick and the writes go out.
fn load_memory(shared: &Shared, cx: &mut App) {
    let task = cx.background_spawn(async move { Memory::load(&recent::path(), catalog()) });
    let weak = Rc::downgrade(shared);
    cx.spawn(async move |cx| {
        let loaded = task.await;
        cx.update(|cx| {
            let Some(shared) = weak.upgrade() else { return };
            let dirty = {
                let mut m = shared.borrow_mut();
                m.reminders.merge(loaded);
                m.memory_loaded = true;
                std::mem::take(&mut m.memory_dirty)
            };
            if dirty {
                remember(&shared, cx);
            }
            changed(&shared, cx);
            // A reminder may have waited for it.
            ensure_timer(&shared, cx);
        });
    })
    .detach();
}

/// Tells the picking rules when the panel or the sidebar opens, so the
/// next look draws a fresh reminder (the sidebar's card follows the
/// panel's while both are open). The shell's state is installed before
/// any plugin runs (`init_state`, in the shell and in Studio), and the
/// model is built only once, so there is no later chance to register.
fn follow_surfaces(shared: &Shared, cx: &mut App) {
    let state = crate::state::shell(cx);
    let weak = Rc::downgrade(shared);
    cx.observe(&state, move |state, cx| {
        let Some(shared) = weak.upgrade() else { return };
        let (panel, sidebar) = {
            let s = state.read(cx);
            (s.panel.as_deref() == Some(ID), s.sidebar_visible())
        };
        let opened = shared.borrow_mut().reminders.surfaces(panel, sidebar, Instant::now());
        if opened {
            let views = shared.borrow().views.clone();
            views.notify(cx);
        }
    })
    .detach();
}

/// Writes what was shown lately, once a burst of picks settles, off the UI
/// thread (the newest write wins).
fn remember(shared: &Shared, cx: &mut App) {
    {
        let mut m = shared.borrow_mut();
        m.memory_generation += 1;
        if !m.memory_loaded {
            m.memory_dirty = true;
            return;
        }
        if m.memory_save.is_some() {
            return;
        }
    }
    static WRITTEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let weak = Rc::downgrade(shared);
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(MEMORY_SAVE_DELAY).await;
        cx.update(|cx| {
            let Some(shared) = weak.upgrade() else { return };
            let (memory, generation) = {
                let mut m = shared.borrow_mut();
                m.memory_save = None;
                (m.reminders.memory.clone(), m.memory_generation)
            };
            cx.background_spawn(async move {
                let mut last = WRITTEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if generation > *last {
                    if let Err(e) = memory.save(&recent::path(), catalog()) {
                        tracing::warn!("jannah: saving what was shown: {e}");
                    }
                    *last = generation;
                }
            })
            .detach();
        });
    });
    shared.borrow_mut().memory_save = Some(task);
}

/// Writes the state off the UI thread (the newest change wins).
fn save(shared: &Shared, cx: &mut App) {
    static WRITTEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let (state, generation) = {
        let mut m = shared.borrow_mut();
        m.generation += 1;
        (m.state.clone(), m.generation)
    };
    cx.background_spawn(async move {
        let mut last = WRITTEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if generation > *last {
            if let Err(e) = state.save(&state::path()) {
                tracing::warn!("jannah: saving state: {e}");
            }
            *last = generation;
        }
    })
    .detach();
}

/// After a change: every view and the desktop widgets redraw.
fn changed(shared: &Shared, cx: &mut App) {
    let views = shared.borrow().views.clone();
    views.notify(cx);
    crate::backdrop::refresh(cx);
}

// ── Today ────────────────────────────────────────────────────────────────

/// The items a surface showing at most `limit` characters picks from.
fn pool(s: &Settings, limit: Option<usize>) -> Pool<'static> {
    Pool::new(catalog(), s.sources, limit)
}

/// After a pick: write it down and redraw every surface (after this
/// render: the one drawing may be one of them).
fn picked(shared: &Shared, cx: &mut App) {
    remember(shared, cx);
    let views = shared.borrow().views.clone();
    cx.defer(move |cx| views.notify(cx));
}

/// The reminder the panel and sidebar show: the current one, or a fresh
/// one at random when a surface just opened (or none was shown yet).
pub(crate) fn current(shared: &Shared, s: &Settings, cx: &mut App) -> Option<ItemId> {
    let (id, new) = shared.borrow_mut().reminders.current(&pool(s, None), &mut recent::os_draw);
    if new {
        picked(shared, cx);
    }
    id
}

/// `item`'s fixed number in the pool the reminders are drawn from and the
/// pool's size (`(104, 230)`).
pub(crate) fn number(s: &Settings, item: ItemId) -> Option<(usize, usize)> {
    pool(s, None).number(item)
}

/// The reminder on screen, without drawing one (the bar's glint).
fn shown(shared: &Shared) -> Option<ItemId> {
    shared.borrow().reminders.shown()
}

/// Whether Previous has a reminder to go back to.
pub(crate) fn has_prev(shared: &Shared) -> bool {
    shared.borrow().reminders.has_prev()
}

/// Next on every surface: forward again over what Previous stepped back
/// through, then a fresh reminder.
pub(crate) fn next(shared: &Shared, cx: &mut App) {
    let s = settings(cx);
    shared.borrow_mut().reminders.next(&pool(&s, None), &mut recent::os_draw);
    remember(shared, cx);
    changed(shared, cx);
}

/// Previous on every surface: the reminder shown before; whether there was
/// one.
pub(crate) fn prev(shared: &Shared, cx: &mut App) -> bool {
    let moved = shared.borrow_mut().reminders.prev().is_some();
    if moved {
        changed(shared, cx);
    }
    moved
}

/// A look only: the reminder shown `-by` before this one, or (`by > 0`)
/// another the next pick could bring.
fn look(shared: &Shared, s: &Settings, by: i64) -> Option<ItemId> {
    shared.borrow().reminders.look(&pool(s, None), by, &mut recent::os_draw)
}

/// The desktop widgets' reminder for this period (`None` until what was
/// shown lately is read).
fn widget_item(shared: &Shared, s: &Settings, now: NaiveDateTime, cx: &mut App) -> Option<ItemId> {
    if !shared.borrow().memory_loaded {
        return None;
    }
    let (id, new) = shared.borrow_mut().reminders.widget(&pool(s, Some(WIDGET_LIMIT)), rotation::period(now, s.rotate), &mut recent::os_draw);
    if new {
        remember(shared, cx);
    }
    id
}

/// Today's step.
pub(crate) fn today_step() -> Option<&'static Path> {
    step_in(0)
}

/// The step of the day `days` after today (before it when negative).
pub(crate) fn step_in(days: i64) -> Option<&'static Path> {
    rotation::step(Local::now().date_naive() + chrono::Duration::days(days))
}

/// Marks today's step done (a no-op when it already is); whether it was
/// newly marked.
pub fn mark_step_done(cx: &mut App) -> bool {
    let shared = model(cx);
    let added = shared.borrow_mut().state.mark_done(Local::now().date_naive());
    if added {
        save(&shared, cx);
        changed(&shared, cx);
    }
    added
}

/// Saves or removes an item; whether it is saved now.
pub(crate) fn toggle_saved(shared: &Shared, key: &str, cx: &mut App) -> bool {
    let saved = shared.borrow_mut().state.toggle_saved(key, Local::now().timestamp());
    save(shared, cx);
    changed(shared, cx);
    saved
}

// ── Meanings ─────────────────────────────────────────────────────────────

/// Starts loading the Qur'an meanings of the interface language when they
/// are wanted and not there yet (the cache, else the network unless
/// offline), off the UI thread.
pub(crate) fn ensure_meanings(shared: &Shared, cx: &mut App) {
    let s = settings(cx);
    if !wants_meaning(&s) {
        return;
    }
    let Some(e) = meanings::edition(s.lang.code()) else { return };
    {
        let mut m = shared.borrow_mut();
        if m.edition != Some(e.id) {
            m.edition = Some(e.id);
            m.fetch = Fetch::Idle;
            m.index = None;
        }
        // Offline mode switched off since: try again.
        if matches!(m.fetch, Fetch::Offline) && !mandara_services::offline::is_offline() {
            m.fetch = Fetch::Idle;
        }
        if !matches!(m.fetch, Fetch::Idle) {
            return;
        }
        m.fetch = Fetch::Loading;
    }
    let id = e.id;
    let task = cx.background_spawn(async move {
        if let Some(cached) = meanings::load_cached(id) {
            return Ok(cached);
        }
        if mandara_services::offline::is_offline() {
            return Err(None);
        }
        meanings::fetch(id).map_err(Some)
    });
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            {
                let mut m = shared.borrow_mut();
                // The language may have changed meanwhile.
                if m.edition != Some(id) {
                    return;
                }
                m.fetch = match result {
                    Ok(map) => Fetch::Ready(Arc::new(map)),
                    Err(None) => Fetch::Offline,
                    Err(Some(why)) => {
                        tracing::warn!("jannah: meanings {id}: {why}");
                        m.failed_at = Some(Utc::now());
                        Fetch::Failed(why)
                    }
                };
                m.index = None;
            }
            changed(&shared, cx);
            // A reminder may have waited for them.
            ensure_timer(&shared, cx);
        });
    })
    .detach();
}

/// Lets a failed fetch try again.
pub(crate) fn retry_meanings(shared: &Shared, cx: &mut App) {
    shared.borrow_mut().fetch = Fetch::Idle;
    ensure_meanings(shared, cx);
    changed(shared, cx);
}

/// An item's meaning in the interface language (Qur'an: when fetched;
/// hadith: the dataset or an AI rendering, else the English with its
/// language named).
pub(crate) fn meaning_of(m: &Model, item: &Item) -> Option<Meaning> {
    let lang = mandara_i18n::language();
    if lang == Lang::Ar {
        return None;
    }
    let ready = match &m.fetch {
        Fetch::Ready(map) => Some(map.as_ref()),
        _ => None,
    };
    meanings::meaning(item, lang.code(), ready).or_else(|| {
        let h = item.hadith()?;
        let (text, _) = meanings::hadith_meaning(h, Lang::En.code())?;
        Some(Meaning { text: text.to_string(), credit: t("English").to_string(), ai: false })
    })
}

/// The search index for the interface language, built off the UI thread
/// when missing; `None` until it is ready (the caller is notified).
pub(crate) fn search_index(shared: &Shared, cx: &mut App) -> Option<Arc<Vec<Entry>>> {
    let lang = mandara_i18n::language();
    let (key, meanings) = {
        let m = shared.borrow();
        let meanings = match &m.fetch {
            Fetch::Ready(map) => Some(map.clone()),
            _ => None,
        };
        let key = (lang, meanings.is_some());
        if let Some((k, idx)) = &m.index
            && *k == key
        {
            return Some(idx.clone());
        }
        (key, meanings)
    };
    static BUILDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if BUILDING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return None;
    }
    let task = cx.background_spawn(async move { build_index(lang, meanings.as_deref()) });
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        let idx = Arc::new(task.await);
        BUILDING.store(false, std::sync::atomic::Ordering::Release);
        cx.update(|cx| {
            shared.borrow_mut().index = Some((key, idx));
            let views = shared.borrow().views.clone();
            views.notify(cx);
            at_rest::used(&shared, cx);
        });
    })
    .detach();
    None
}

/// Every item, folded for search in `lang`.
fn build_index(lang: Lang, map: Option<&Meanings>) -> Vec<Entry> {
    let c = catalog();
    let ids: Vec<ItemId> = c.items.iter().map(|i| i.id).collect();
    let arabic = lang == Lang::Ar;
    search::index(
        c,
        &ids,
        |id| {
            let item = c.get(id)?;
            if arabic {
                return None;
            }
            meanings::meaning(item, lang.code(), map).map(|m| m.text)
        },
        |id| c.get(id).map(|i| format!("{} {} {}", catalog::reference(i, false), catalog::reference(i, true), i.key)).unwrap_or_default(),
    )
}

// ── Timer ────────────────────────────────────────────────────────────────

/// The pending wake-up, and everything it was worked out from.
struct Wake {
    key: WakeKey,
    _task: Task<()>,
}

struct WakeKey {
    /// By identity: the settings are resolved once per change.
    settings: Rc<Settings>,
    /// Local time's distance from UTC, seconds.
    offset: i32,
    sent: Sent,
    /// Whether a due reminder can go out now ([`can_remind`]).
    can_remind: bool,
}

impl PartialEq for WakeKey {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.settings, &other.settings) && (self.offset, self.sent, self.can_remind) == (other.offset, other.sent, other.can_remind)
    }
}

/// How long a reminder the notification service didn't take waits before it
/// is offered again.
const OFFER_AGAIN: Duration = Duration::from_secs(60);

/// The due reminder the notification service didn't take: still due, and
/// offered again with the same item.
struct Unsent {
    item: ItemId,
    at: DateTime<Utc>,
}

impl Unsent {
    /// `due`, or the next offer when that comes later (never further off
    /// than [`OFFER_AGAIN`], whatever the clock did).
    fn wait(&self, due: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
        let offer = self.at + OFFER_AGAIN;
        if due > now || offer > now + OFFER_AGAIN { due } else { due.max(offer) }
    }
}

/// Notes how sending `item` went at `now`: one that was `taken` is dealt with
/// (and is the day's morning reminder when that is what goes out); one that
/// wasn't is still due.
fn note_sent<Tz: TimeZone>(m: &mut Model, item: ItemId, taken: bool, plan: &Plan, now: &DateTime<Tz>) {
    if taken {
        m.unsent = None;
        m.state.set_reminded(now.timestamp(), (*plan == Plan::Morning).then(|| now.date_naive()));
    } else {
        m.unsent = Some(Unsent { item, at: now.with_timezone(&Utc) });
    }
}

/// Whether a due reminder can go out: what was shown lately is known (so it
/// is a fresh one) and the meanings are not on their way.
fn can_remind(m: &Model, s: &Settings) -> bool {
    m.memory_loaded && !(wants_meaning(s) && matches!(m.fetch, Fetch::Loading))
}

/// Lets the reminder due since `slot` try a failed fetch again, once, however
/// often it is offered: the network may be back since. When that fails too, the
/// reminder goes out without a meaning.
fn ask_for_reminder(m: &mut Model, slot: DateTime<Utc>) {
    let earlier = m.asked_for.replace(slot);
    // The try of the reminder before it can end when this one is due already:
    // that is news enough, or reminders a minute apart would wait for ever.
    let just_tried = earlier.is_some() && m.failed_at.is_some_and(|at| at >= slot);
    if earlier != Some(slot) && !just_tried && matches!(m.fetch, Fetch::Failed(_)) {
        m.fetch = Fetch::Idle;
    }
}

/// Starts the reminders with the shell, whether or not Jannah is anywhere on
/// screen, and follows the settings. Studio on its own never sends any.
pub(crate) fn init(cx: &mut App) {
    sync(cx);
    cx.set_global(Started);
    cx.observe(&config(cx), |_, cx| sync(cx)).detach();
}

/// Brings the timer in line with the settings. Builds nothing for whoever
/// has no reminders.
fn sync(cx: &mut App) {
    if super::lifecycle::is_on(ID, cx) {
        let s = settings(cx);
        if cx.try_global::<Unread>().map_or(!s.unread_times.is_empty(), |last| last.0 != s.unread_times) {
            if !s.unread_times.is_empty() {
                tracing::warn!("jannah: left out of reminder_times, not times like 08:00: {}", s.unread_times.join(", "));
            }
            cx.set_global(Unread(s.unread_times.clone()));
        }
    }
    if let Some(shared) = cx.try_global::<GlobalJannah>().map(|g| g.0.clone()) {
        ensure_timer(&shared, cx);
    } else if super::lifecycle::is_on(ID, cx) && settings(cx).reminders != Plan::Off {
        model(cx);
    }
}

/// The clock was set, its time zone changed or the computer woke up: the
/// pending wake-up was worked out for another now.
pub(crate) fn clock_changed(cx: &mut App) {
    if let Some(shared) = cx.try_global::<GlobalJannah>().map(|g| g.0.clone()) {
        shared.borrow_mut().timer = None;
        ensure_timer(&shared, cx);
    }
}

/// When to wake up next: for the next reminder or the next rotation,
/// whichever comes first; at once for a reminder that is due.
fn next_wake<Tz: TimeZone>(s: &Settings, sent: &Sent, can_remind: bool, now: &DateTime<Tz>) -> DateTime<Utc> {
    let utc = now.with_timezone(&Utc);
    if can_remind && s.reminders.due(sent, now) {
        return utc;
    }
    let boundary = reminders::moment_of(&now.timezone(), rotation::next_boundary(now.naive_local(), s.rotate)).unwrap_or(utc + LONGEST_WAIT);
    s.reminders.next(sent, now).map_or(boundary, |r| r.min(boundary))
}

/// Keeps exactly one wake-up scheduled ([`next_wake`]). Cheap while nothing
/// changed: every view calls it as it draws. Nothing runs while the plugin
/// is off.
pub(crate) fn ensure_timer(shared: &Shared, cx: &mut App) {
    let on = crate::desktop_plugins::enabled(ID, &config(cx).read(cx).snapshot(), cx);
    // Only the shell sends reminders (Studio on its own has no hub).
    let sends = crate::hub::try_hub(cx).is_some();
    let s = settings(cx);
    let now = Local::now();
    if sends {
        let changed = {
            let mut m = shared.borrow_mut();
            let settled = m.state.settle(now.timestamp());
            follow_plan(&mut m, if on { &s.reminders } else { &Plan::Off }, now.timestamp()) || settled
        };
        if changed {
            save(shared, cx);
        }
    }
    let mut m = shared.borrow_mut();
    if !on {
        m.timer = None;
        return;
    }
    let key = WakeKey { offset: now.offset().local_minus_utc(), sent: m.state.sent(), can_remind: sends && can_remind(&m, &s), settings: s };
    if m.timer.as_ref().is_some_and(|w| w.key == key) {
        return;
    }
    let due = next_wake(&key.settings, &key.sent, key.can_remind, &now);
    let due = m.unsent.as_ref().map_or(due, |u| u.wait(due, now.with_timezone(&Utc)));
    let wait = (due - now.with_timezone(&Utc)).to_std().unwrap_or(Duration::ZERO) + TICK_MARGIN;
    let weak = Rc::downgrade(shared);
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            let Some(shared) = weak.upgrade() else { return };
            shared.borrow_mut().timer = None;
            if sends {
                remind(&shared, cx);
            }
            changed(&shared, cx);
            ensure_timer(&shared, cx);
        });
    });
    m.timer = Some(Wake { key, _task: task });
}

/// Notes the reminders the person has now. Ones just switched on or changed
/// (since the last look, or since the shell last ran) owe nothing from
/// before, and neither do the very first: everything up to `now` counts as
/// dealt with. `true` when that changed the state.
fn follow_plan(m: &mut Model, plan: &Plan, now: i64) -> bool {
    if m.plan.as_ref() == Some(plan) {
        return false;
    }
    let seen = m.plan.replace(plan.clone()).is_some();
    let mark = plan.mark();
    let noted = m.state.reminded_plan != mark;
    m.state.reminded_plan = mark;
    let owes_nothing = mark.is_some() && (seen || noted || m.state.reminded_until.is_none());
    if owes_nothing {
        m.state.reminded_until = Some(now);
    }
    owes_nothing || noted
}

/// Sends the reminder that is due, if one is: a fresh one, in the chosen
/// sources and language. Do not disturb is the notification service's.
fn remind(shared: &Shared, cx: &mut App) {
    let s = settings(cx);
    let _lang = mandara_i18n::scoped(Some(s.lang));
    let now = Local::now();
    let Some(slot) = s.reminders.due_since(&shared.borrow().state.sent(), &now) else { return };
    // Read or fetched first; the timer is set again once they are here.
    ask_for_reminder(&mut shared.borrow_mut(), slot);
    ensure_meanings(shared, cx);
    if !can_remind(&shared.borrow(), &s) {
        return;
    }
    // A fresh one, which nothing brings back soon. What someone is reading in
    // the panel or the sidebar stays there.
    let pool = pool(&s, None);
    let kept = shared.borrow().unsent.as_ref().map(|u| u.item).filter(|id| pool.contains(*id));
    let id = kept.or_else(|| {
        let fresh = shared.borrow_mut().reminders.notify(&pool, &mut recent::os_draw);
        remember(shared, cx);
        fresh
    });
    let Some(item) = id.and_then(|id| catalog().get(id)) else { return };
    let meaning = meaning_of(&shared.borrow(), item).filter(|_| wants_meaning(&s));
    let words = meaning.map_or_else(|| panel::words(item), |m| m.text);
    let taken = super::notifications::try_send(cx, reminder(item, &words));
    note_sent(&mut shared.borrow_mut(), item.id, taken, &s.reminders, &now);
    if taken {
        // Written down at once: a restart never repeats it.
        save(shared, cx);
    } else {
        tracing::warn!("jannah: the notification service took no reminder; it is offered again");
    }
}

/// The notification that shows `words` of `item`; it says when a hadith's
/// narrators are left out, as the panel and the widgets do.
fn reminder(item: &Item, words: &str) -> mandara_services::NotificationCommand {
    // Notifications use the interface's font, which lacks the invisible marks
    // some collections put around punctuation: each would fall to another font
    // and swap a full stop with the quotation mark before it. The words, and
    // the order they read in, are the same without them.
    let words = words.replace(['\u{200E}', '\u{200F}'], "");
    let (body, cut) = meanings::in_notification(&words);
    let open = if cut { t("Read it all") } else { t("Open in Jannah") };
    mandara_services::NotificationCommand::PostActions {
        app: t("Jannah").into(),
        icon: "arch".into(),
        summary: catalog::reference(item, arabic_ui()),
        body: body.into_owned(),
        note: if item.chain().is_some() { t(super::reading::CHAIN_NOTE).into() } else { String::new() },
        whole: true,
        actions: vec![("default".into(), open.into()), (format!("{READ_ACTION}{}", item.key), open.into())],
    }
}

/// The action of a reminder's notification that opens it in the reader,
/// followed by the item's key.
const READ_ACTION: &str = "jannah-read:";

/// The item an own notification's `actions` open when `key` is chosen: the
/// button itself, or a click anywhere on the notification (`default`).
fn read_target<'a>(actions: &'a [(String, String)], key: &str) -> Option<&'a str> {
    // The whole card ("default") opens the item its button names.
    actions.iter().filter(|(k, _)| key == "default" || k == key).find_map(|(k, _)| k.strip_prefix(READ_ACTION))
}

/// Answers an action of a reminder's notification: opens exactly that verse
/// or hadith, whole. `false` when notification `id` isn't one the shell
/// posted for a reminder.
pub(crate) fn answer_notification(id: u32, key: &str, cx: &mut App) -> bool {
    let target = crate::hub::try_hub(cx).and_then(|hub| {
        let hub = hub.read(cx);
        let n = hub.notifications.items.iter().find(|n| n.id == id && n.own)?;
        read_target(&n.actions, key).map(str::to_string)
    });
    target.is_some_and(|reference| open_reference(&reference, cx).is_ok())
}

// ── Desktop widgets ──────────────────────────────────────────────────────

/// What the desktop widgets show this period.
pub fn widget_info(cx: &mut App) -> Option<crate::backdrop::widgets::JannahInfo> {
    let shared = model(cx);
    ensure_timer(&shared, cx);
    let s = settings(cx);
    let own = own_lang(cx);
    let _lang = mandara_i18n::scoped(own);
    if wants_meaning(&s) {
        ensure_meanings(&shared, cx);
    }
    let item = catalog().get(widget_item(&shared, &s, Local::now().naive_local(), cx)?)?;
    let m = shared.borrow();
    let meaning = meaning_of(&m, item).filter(|_| wants_meaning(&s));
    let date = Local::now().date_naive();
    let progress = m.progress(date, crate::plugins::clock::week_start_days(cx));
    let week = progress.week;
    let step = today_step();
    Some(crate::backdrop::widgets::JannahInfo {
        arabic: item.arabic.to_string(),
        ayah_mark: item.verse_ref().map(|(_, a)| catalog::ayah_mark(a)),
        chain_aside: item.chain().is_some(),
        ai: meaning.as_ref().is_some_and(|m| m.ai),
        meaning: meaning.map(|m| m.text),
        reference: catalog::reference(item, false),
        reference_ar: catalog::reference(item, true),
        open: item.key.to_string(),
        step_title: step.map(|p| p.title.to_string()).unwrap_or_default(),
        step_line: step.map(|p| p.line.to_string()).unwrap_or_default(),
        step_done: progress.done,
        week: week.map(|(_, done)| done),
        today: week.iter().position(|(d, _)| *d == date).unwrap_or_default(),
        lang: own,
    })
}

// ── Bar chip ─────────────────────────────────────────────────────────────

/// The bar glint: the item last shown and when the sweep began.
#[derive(Default)]
struct Glint {
    last: Option<ItemId>,
    since: Option<Instant>,
}

/// The gold accent: the theme's warm amber, readable on the surface.
pub(crate) fn gold(palette: &MandaraPalette) -> Color {
    readable(palette.warning_amber, palette)
}

fn bar_view(glint: Rc<RefCell<Glint>>) -> impl Fn(&MandaraPalette, &mut Window, &mut App) -> AnyElement {
    move |palette, window, cx| {
        let shared = model(cx);
        shared.borrow().views.track(window);
        ensure_timer(&shared, cx);
        let s = settings(cx);
        let current = shown(&shared);
        let size = crate::style::bar_icon(BAR_ICON_PX);
        let mut g = glint.borrow_mut();
        if g.last.is_some() && g.last != current && !mandara_core::spring::motion_profile().reduce {
            g.since = Some(Instant::now());
        }
        g.last = current;
        let sweep = g.since.map(|t| t.elapsed().as_secs_f32() / GLINT.as_secs_f32()).filter(|p| *p < 1.0);
        if sweep.is_none() {
            g.since = None;
        }
        drop(g);
        let ink = palette.on_surface_variant;
        let mut glyph = div().relative().size(px(size)).flex_none().child(icon("arch", size, ink));
        if let Some(p) = sweep {
            window.request_animation_frame();
            // A narrow window of gold arch slides across, brightest midway.
            let band = GLINT_BAND_PX;
            let x = -band + (size + band) * p;
            let alpha = (std::f32::consts::PI * p).sin() * GLINT_ALPHA;
            glyph = glyph.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(x))
                    .w(px(band))
                    .h(px(size))
                    .overflow_hidden()
                    .child(div().absolute().top_0().left(px(-x)).child(icon("arch", size, gold(palette).with_alpha(alpha)))),
            );
        }
        let step = s.bar_step.then(today_step).flatten();
        let done = shared.borrow().done_on(Local::now().date_naive());
        div()
            .row()
            .items_center()
            .gap(px(BAR_GAP_PX))
            .font_features(tabular_nums())
            .child(glyph)
            .when_some(step, |el, p| {
                el.child(
                    div()
                        .max_w(px(BAR_STEP_MAX_PX))
                        .truncate()
                        .text_color(if done { gold(palette).hsla() } else { palette.on_surface_variant.hsla() })
                        .child(t(p.title)),
                )
            })
            .into_any_element()
    }
}

// ── Sidebar card ─────────────────────────────────────────────────────────

fn open_panel(cx: &mut App) {
    crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some(ID.into()), cx));
}

/// Opens the panel's reader on `id` (every word, a hadith's chain too).
pub(crate) fn open_item(id: ItemId, cx: &mut App) {
    let shared = model(cx);
    ensure_meanings(&shared, cx);
    {
        let mut m = shared.borrow_mut();
        m.open_request = Some(id);
        // The panel opens for this item: what the sidebar shows stays.
        m.reminders.hold(Instant::now());
    }
    open_panel(cx);
    changed(&shared, cx);
}

/// Opens the reader on the item `reference` names (`2:25`,
/// `bukhari-3245`), e.g. from a desktop widget.
pub fn open_reference(reference: &str, cx: &mut App) -> Result<(), String> {
    open_item(find(reference)?.id, cx);
    Ok(())
}

fn sidebar_view(palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let shared = model(cx);
    shared.borrow().views.track(window);
    ensure_timer(&shared, cx);
    let s = settings(cx);
    if wants_meaning(&s) {
        ensure_meanings(&shared, cx);
    }
    let f = fonts(cx);
    let accent = gold(palette);
    let arabic = arabic_ui();
    // The panel's own reminder (a fresh one when the sidebar opens).
    let item = current(&shared, &s, cx).and_then(|id| catalog().get(id));
    let date = Local::now().date_naive();
    let (meaning, done) = {
        let m = shared.borrow();
        (item.and_then(|i| meaning_of(&m, i)).filter(|_| wants_meaning(&s)), m.done_on(date))
    };
    let head = div()
        .row()
        .items_center()
        .gap(px(tokens::SM))
        .child(icon("arch", SIDEBAR_ICON_PX, accent))
        .child(div().flex_1().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).text_color(palette.on_surface_variant.hsla()).child(t("Jannah")))
        .when_some(item, |el, i| el.child(div().text_size(px(text::label())).font_weight(FontWeight::SEMIBOLD).text_color(accent.hsla()).child(catalog::reference(i, arabic))));
    // Whole, scrolling in the card when it is long; the panel's reader
    // (with a hadith's chain) is one link away.
    let body = item.map(|i| {
        use super::reading::{compact, link};
        let tint = readable(palette.primary, palette);
        let words = panel::words(i);
        let arabic = (div().font_family(f.scripture.clone()).text_size(px(SIDEBAR_ARABIC_PX)).line_height(gpui::relative(line_em(&words))).text_right(), words);
        let meaning = meaning.map(|m| (div().text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()), m.text));
        let id = i.id;
        let open = link("jannah-sidebar-open", t("Open in the reader"), tint, move |cx| open_item(id, cx));
        compact("jannah-sidebar-text", &i.key, std::iter::once(arabic).chain(meaning), panel::end_label(i), accent, i.chain().is_some(), open, palette, window, cx)
    });
    let step = today_step().map(|p| {
        div()
            .id("jannah-sidebar-step")
            .row()
            .items_center()
            .gap(px(tokens::SM))
            .pt(px(tokens::SM))
            .cursor_pointer()
            .child(panel::check(done, SIDEBAR_CHECK_PX, palette))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(if done { t("Today's step · done") } else { t("Today's step") }))
                    .child(div().text_size(px(text::body_s())).font_weight(FontWeight::SEMIBOLD).truncate().child(t(p.title))),
            )
            .on_click(|_, _, cx| {
                mark_step_done(cx);
            })
    });
    card(palette).text_start().flex().flex_col().gap(px(tokens::SM)).child(head).when_some(body, |el, b| el.child(b)).when_some(step, |el, s| el.child(s)).into_any_element()
}

// ── Commands ─────────────────────────────────────────────────────────────

/// An item as JSON (its meaning when known).
fn item_json(shared: &Shared, item: &Item) -> Value {
    let m = shared.borrow();
    let meaning = meaning_of(&m, item);
    json!({
        "key": item.key,
        "kind": if item.is_verse() { "verse" } else { "hadith" },
        "reference": catalog::reference(item, false),
        "reference_ar": catalog::reference(item, true),
        "arabic": item.arabic,
        "arabic_full": item.full_arabic(),
        "meaning": meaning.as_ref().map(|m| m.text.clone()),
        "meaning_credit": meaning.as_ref().map(|m| m.credit.clone()).filter(|c| !c.is_empty()),
        "ai_rendering": meaning.as_ref().is_some_and(|m| m.ai),
        "themes": item.themes().iter().map(|th| th.id()).collect::<Vec<_>>(),
        "link": catalog::link(item),
        "citation": catalog::citation(item, false),
        "saved": m.state.is_saved(&item.key),
        "meaning_status": match (&m.fetch, item.is_verse() && meaning.is_none()) {
            (_, false) => Value::Null,
            (Fetch::Loading | Fetch::Idle, true) => json!("loading"),
            (Fetch::Offline, true) => json!("offline"),
            (Fetch::Failed(why), true) => json!({ "failed": why }),
            (Fetch::Ready(_), true) => json!("unavailable"),
        },
    })
}

fn path_json(p: &'static Path) -> Value {
    let (group, label) = catalog::group_label(&p.group);
    json!({ "key": p.key, "group": group, "group_label": t(label), "title": t(p.title), "line": t(p.line), "evidence": p.evidence })
}

fn find(reference: &str) -> Result<&'static Item, String> {
    catalog().find(reference).and_then(|id| catalog().get(id)).ok_or_else(|| mandara_i18n::tf("No verse or hadith {reference} in Jannah", &[("reference", &reference)]))
}

fn today_json(cx: &mut App) -> Result<Value, String> {
    let shared = model(cx);
    ensure_meanings(&shared, cx);
    let s = settings(cx);
    let item = current(&shared, &s, cx).and_then(|id| catalog().get(id)).ok_or_else(|| t("Nothing to show").to_string())?;
    let can_go_back = has_prev(&shared);
    let (n, of) = number(&s, item.id).unzip();
    Ok(json!({ "item": item_json(&shared, item), "number": n, "of": of, "step": today_step().map(path_json), "rotate": if s.rotate == Rotate::Hourly { "hourly" } else { "daily" }, "has_previous": can_go_back }))
}

fn step_json(cx: &mut App) -> Value {
    let shared = model(cx);
    let date = Local::now().date_naive();
    let m = shared.borrow();
    let progress = m.progress(date, crate::plugins::clock::week_start_days(cx));
    let week = progress.week;
    json!({
        "step": today_step().map(path_json),
        "done_today": progress.done,
        "week": week.iter().map(|(d, done)| json!({ "date": d.format("%Y-%m-%d").to_string(), "done": done })).collect::<Vec<_>>(),
    })
}

fn register_commands(r: &mut PluginRegistry) {
    // Every command answers in Jannah's own language.
    let mut add = |spec: CommandSpec| r.command(ID, plugin_lang::speaking(spec, own_lang));
    add(plugin_lang::language_command(ID, "jannah language", "jannah language ar"));
    add(CommandSpec::new("jannah open", tk("Open the Jannah panel"), |_, cx| {
        open_panel(cx);
        Ok(json!({"panel": ID}))
    }).example("jannah open"));
    add(CommandSpec::new_output("jannah copy-image", tk("Copy a reminder and its design as a complete PNG image"), |a, cx| share::command(&a.rest(0), cx))
        .arg(ArgSpec::required("ref", ArgKind::String, tk("a verse or hadith reference")))
        .example("jannah copy-image 89:30"));
    add(
        CommandSpec::new("jannah peek", tk("Look at another reminder without changing the one shown (negative: the ones shown before)"), |a, cx| {
            let by = if a.get(0).is_some() { a.int(0)? } else { 1 };
            let shared = model(cx);
            ensure_meanings(&shared, cx);
            let s = settings(cx);
            let item = look(&shared, &s, by).and_then(|id| catalog().get(id)).ok_or_else(|| t("Nothing to show").to_string())?;
            Ok(json!({ "peek": by, "item": item_json(&shared, item), "shown_moved": false }))
        })
        .arg(ArgSpec::optional("n", ArgKind::Integer, tk("1 when left out: another at random; negative: that many back through what was shown")))
        .example("jannah peek")
        .example("jannah peek -1"),
    );
    add(
        CommandSpec::new("jannah step peek", tk("Look at the step of a day after today (before it when negative) without marking anything"), |a, _| {
            let days = if a.get(0).is_some() { a.int(0)? } else { 1 };
            let date = Local::now().date_naive() + chrono::Duration::days(days);
            Ok(json!({ "days": days, "date": date.format("%Y-%m-%d").to_string(), "step": step_in(days).map(path_json), "marked": false }))
        })
        .arg(ArgSpec::optional("days", ArgKind::Integer, tk("how many days ahead (1 when left out; negative looks back)")))
        .example("jannah step peek")
        .example("jannah step peek 2"),
    );
    for spec in reminder_commands::all() {
        add(spec);
    }
    add(CommandSpec::new("jannah today", tk("The verse or hadith on screen now and today's step"), |_, cx| today_json(cx)));
    add(
        CommandSpec::new("jannah next", tk("Show a fresh reminder at random (every surface follows)"), |_, cx| {
            let shared = model(cx);
            next(&shared, cx);
            today_json(cx)
        }),
    );
    add(
        CommandSpec::new("jannah prev", tk("Go back to the reminder shown before"), |_, cx| {
            let shared = model(cx);
            let moved = prev(&shared, cx);
            let mut v = today_json(cx)?;
            v["moved"] = json!(moved);
            Ok(v)
        }),
    );
    add(
        CommandSpec::new("jannah show", tk("Open a verse or hadith in the Jannah panel and return it"), |a, cx| {
            let item = find(&a.rest(0))?;
            open_item(item.id, cx);
            Ok(item_json(&model(cx), item))
        })
        .arg(ArgSpec::required("ref", ArgKind::String, tk("2:25, quran-2:25 or bukhari-3245")))
        .example("jannah show 2:25")
        .example("jannah show bukhari-3245"),
    );
    add(
        CommandSpec::new("jannah search", tk("Search the verses and hadith (Arabic without diacritics, or the meaning)"), |a, cx| {
            let shared = model(cx);
            let meanings = match &shared.borrow().fetch {
                Fetch::Ready(m) => Some(m.clone()),
                _ => None,
            };
            let idx = build_index(mandara_i18n::language(), meanings.as_deref());
            let hits = search::search(&idx, &a.rest(0));
            Ok(json!(hits.iter().take(SEARCH_MAX).filter_map(|id| catalog().get(*id)).map(|i| item_json(&shared, i)).collect::<Vec<_>>()))
        })
        .arg(ArgSpec::required("query", ArgKind::String, tk("words in Arabic or in your language")))
        .example("jannah search الجنة")
        .example("jannah search rivers"),
    );
    add(
        CommandSpec::new("jannah paths", tk("The paths to Jannah, by group"), |_, _| {
            Ok(json!(catalog::GROUPS
                .iter()
                .map(|g| {
                    let (id, label) = catalog::group_label(g);
                    let paths: Vec<Value> = mandara_services::jannah::paths::PATHS.iter().filter(|p| catalog::same_group(&p.group, g)).map(path_json).collect();
                    json!({ "group": id, "label": t(label), "paths": paths })
                })
                .collect::<Vec<_>>()))
        }),
    );
    add(
        CommandSpec::new("jannah path", tk("One path with its evidence"), |a, cx| {
            let key = a.str(0)?;
            let p = catalog::path(key).ok_or_else(|| mandara_i18n::tf("No path {key}", &[("key", &key)]))?;
            let shared = model(cx);
            let mut v = path_json(p);
            v["evidence"] = json!(catalog::evidence(p).iter().filter_map(|id| catalog().get(*id)).map(|i| item_json(&shared, i)).collect::<Vec<_>>());
            Ok(v)
        })
        .arg(ArgSpec::required("key", ArgKind::String, tk("a path key from `jannah paths`")))
        .example("jannah path truthfulness"),
    );
    add(CommandSpec::new("jannah step", tk("Today's step and this week's done days"), |_, cx| Ok(step_json(cx))));
    add(
        CommandSpec::new("jannah step done", tk("Mark today's step done"), |_, cx| {
            let newly = mark_step_done(cx);
            let mut v = step_json(cx);
            v["newly_done"] = json!(newly);
            Ok(v)
        }),
    );
    add(
        CommandSpec::new("jannah saved", tk("Your saved verses and hadith, newest first"), |_, cx| {
            let shared = model(cx);
            let saved = shared.borrow().state.saved.clone();
            Ok(json!(saved
                .iter()
                .filter_map(|s| {
                    let item = catalog().find(&s.key).and_then(|id| catalog().get(id))?;
                    let mut v = item_json(&shared, item);
                    v["saved_at"] = json!(s.at);
                    Some(v)
                })
                .collect::<Vec<_>>()))
        }),
    );
    add(
        CommandSpec::new("jannah save", tk("Save a verse or hadith"), |a, cx| {
            let item = find(&a.rest(0))?;
            let shared = model(cx);
            let added = shared.borrow_mut().state.save_item(&item.key, Local::now().timestamp());
            if added {
                save(&shared, cx);
                changed(&shared, cx);
            }
            Ok(json!({ "key": item.key, "saved": true, "newly_saved": added }))
        })
        .arg(ArgSpec::required("ref", ArgKind::String, tk("2:25, quran-2:25 or bukhari-3245")))
        .example("jannah save 2:25"),
    );
    add(
        CommandSpec::new("jannah unsave", tk("Remove a saved verse or hadith"), |a, cx| {
            let item = find(&a.rest(0))?;
            let shared = model(cx);
            let removed = shared.borrow_mut().state.unsave(&item.key);
            if removed {
                save(&shared, cx);
                changed(&shared, cx);
            }
            Ok(json!({ "key": item.key, "saved": false, "removed": removed }))
        })
        .arg(ArgSpec::required("ref", ArgKind::String, tk("2:25, quran-2:25 or bukhari-3245")))
        .example("jannah unsave bukhari-3245"),
    );
}

// ── Registration ─────────────────────────────────────────────────────────

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(ID, tk("Jannah"), tk("A gentle daily reminder of Paradise: a verse or hadith, its meaning and one good step for today (opt-in)"), Some(Zone::Right)).opt_in(),
        |window, cx, panel_cx| {
            let shared = model(cx);
            ensure_timer(&shared, cx);
            let bar = model_view(None, plugin_lang::in_language(own_lang, bar_view(Rc::default())), window, cx);
            let sidebar = model_view(None, plugin_lang::in_language(own_lang, sidebar_view), window, cx);
            let panel = panel::build(panel_cx, window, cx);
            PluginInstance {
                bar: Some(bar),
                panel: Some(panel),
                sidebar: Some(sidebar),
                on_click: None,
                // A right-click marks today's step done.
                on_secondary_click: Some(Rc::new(|_, cx| {
                    mark_step_done(cx);
                })),
            }
        },
    );
    // The day's reminder and catalogue are the plugin's model, shared with its panel and bar.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    // Registered after the plugin (registering clears a plugin's kinds).
    use mandara_config::desktop_widgets::{DesktopWidget, JannahLayout, JannahWidget, Look, Plate, WidgetKind};
    let one = |w: JannahWidget| vec![DesktopWidget { kind: WidgetKind::Jannah(w), ..DesktopWidget::default() }];
    r.desktop_widget(
        DesktopWidgetType::new(ID, "verse", tk("Jannah verse"), tk("Today's verse or hadith in calligraphy under an arch, with its meaning"), "arch", move || {
            one(JannahWidget { look: Look { plate: Plate::Glass, plate_radius: VERSE_PLATE_RADIUS_PX, ..Look::default() }, ..JannahWidget::default() })
        })
        .in_menu(),
    );
    r.desktop_widget(DesktopWidgetType::new(ID, "quote", tk("Jannah quote"), tk("Today's verse or hadith in the quote card's style"), "arch", move || {
        one(JannahWidget { layout: JannahLayout::Quote, ..JannahWidget::default() })
    }));
    r.desktop_widget(DesktopWidgetType::new(ID, "step", tk("Today's step"), tk("One good deed for today, with its check and your week"), "arch", move || {
        one(JannahWidget { layout: JannahLayout::Step, look: Look { plate: Plate::Glass, plate_radius: STEP_PLATE_RADIUS_PX, ..Look::default() }, ..JannahWidget::default() })
    }));
    register_commands(r);
}

/// Plate radii of the new widgets, reference px.
const VERSE_PLATE_RADIUS_PX: f32 = 30.0;
const STEP_PLATE_RADIUS_PX: f32 = 24.0;

/// An item's reference, short enough to stay whole on its chip:
/// `Al-Baqara 2:25`, `Bukhari 3251`.
pub(crate) fn chip_text(item: &Item) -> SharedString {
    if arabic_ui() {
        return catalog::reference(item, true).into();
    }
    match item.hadith() {
        Some(h) => {
            let name = match h.collection {
                mandara_services::jannah::data::Collection::Bukhari => t("Bukhari"),
                mandara_services::jannah::data::Collection::Muslim => t("Muslim"),
            };
            format!("{name} {}", h.reference()).into()
        }
        None => catalog::reference(item, false).into(),
    }
}

/// Opens a link in the browser (off the UI thread).
pub(crate) fn open_link(url: String) {
    std::thread::spawn(move || {
        if let Err(err) = mandara_services::session::open_uri(&url) {
            tracing::warn!("jannah: opening {url}: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Warm views reuse resolved settings; language and config edits still take effect.
    #[test]
    fn settings_cache_tracks_config_and_plugin_language_without_loading_data() {
        let mut config = mandara_config::ShellConfig::default();
        let mut cache = SettingsCache::<Settings>::new();
        let snapshot = Arc::new(config.clone());
        let first = cache.get(&snapshot, Lang::En, ());
        assert!(Rc::ptr_eq(&first, &cache.get(&snapshot, Lang::En, ())));
        assert_eq!(first.rotate, Rotate::Daily);
        config.plugins.settings.entry(ID.into()).or_default().insert("rotate".into(), toml::Value::String("hourly".into()));
        let changed = cache.get(&Arc::new(config), Lang::Ar, ());
        assert!(!Rc::ptr_eq(&first, &changed));
        assert_eq!(changed.lang, Lang::Ar);
        let held = SETTINGS.with(|cache| cache.borrow_mut().get(&snapshot, Lang::En, ()));
        clear_settings();
        assert!(!Rc::ptr_eq(&held, &SETTINGS.with(|cache| cache.borrow_mut().get(&snapshot, Lang::En, ()))));
        clear_settings();
        assert_eq!(changed.rotate, Rotate::Hourly);
    }

    /// Each reminder tries a failed fetch once more, and no more than once,
    /// however often the notification service refuses it.
    #[test]
    fn a_reminder_asks_once_for_meanings_that_failed_to_load() {
        let plan = Plan::resolve(&reminders::Raw { mode: Some("times"), morning: false, count: 1, start: "", end: "", times: &["10:00".to_string(), "11:00".to_string()] });
        let item = catalog().items[3].id;
        let mut m = Model::new(State { reminded_until: Some(cairo("2026-11-03 09:00").timestamp()), ..State::default() });
        // One offer at `at`, as `remind` makes it, on a network that is down:
        // how many requests it made.
        let offer = |m: &mut Model, at: &str, taken: bool| {
            let now = cairo(at);
            let slot = plan.due_since(&m.state.sent(), &now).expect("due");
            ask_for_reminder(m, slot);
            let asked = matches!(m.fetch, Fetch::Idle);
            if asked {
                (m.fetch, m.failed_at) = (Fetch::Failed("no route".into()), Some(now.with_timezone(&Utc)));
                // Back once the fetch has failed.
                ask_for_reminder(m, slot);
                assert!(matches!(m.fetch, Fetch::Failed(_)), "goes out without a meaning");
            }
            note_sent(m, item, taken, &plan, &now);
            asked
        };
        // Something else looked for them before, right after the login.
        (m.fetch, m.failed_at) = (Fetch::Failed("no route".into()), Some(cairo("2026-11-03 10:01").with_timezone(&Utc)));
        assert!(offer(&mut m, "2026-11-03 10:02", false), "tried again");
        assert!(!offer(&mut m, "2026-11-03 10:03", false), "refused, offered again: the same reminder");
        assert!(!offer(&mut m, "2026-11-03 10:04", false));
        // It is never taken; the next one takes its place, then goes out.
        assert!(offer(&mut m, "2026-11-03 11:00", false), "another reminder");
        assert!(!offer(&mut m, "2026-11-03 11:01", true));
        assert!(offer(&mut m, "2026-11-04 10:00", true));
    }

    /// A fetch may take as long as a minute, and reminders may be a minute apart.
    #[test]
    fn a_try_that_ends_when_the_next_reminder_is_due_is_enough_for_it() {
        let at = |text: &str| cairo(text).with_timezone(&Utc);
        let mut m = m();
        m.fetch = Fetch::Failed("no route".into());
        ask_for_reminder(&mut m, at("2026-11-03 10:00"));
        assert!(matches!(m.fetch, Fetch::Idle));
        (m.fetch, m.failed_at) = (Fetch::Failed("no route".into()), Some(at("2026-11-03 10:01")));
        ask_for_reminder(&mut m, at("2026-11-03 10:01"));
        assert!(matches!(m.fetch, Fetch::Failed(_)), "goes out");
        ask_for_reminder(&mut m, at("2026-11-03 10:02"));
        assert!(matches!(m.fetch, Fetch::Idle));
    }

    #[test]
    fn a_mode_written_by_hand_counts_everywhere() {
        let read = |toml: &str| {
            let mut c = mandara_config::PluginsConfig::default();
            c.settings.insert(ID.into(), toml::from_str(toml).unwrap());
            c
        };
        let spread = read("reminders = \" Spread \"\nreminder_count = 100\nreminder_start = \"08:00\"\nreminder_end = \"08:10\"");
        assert!(matches!(reminders_plan(&spread), Plan::Spread { .. }) && crowded(&spread));
        let times = read("reminders = \"TIMES\"\nreminder_times = [\"08:00\", \"later\"]");
        assert!(matches!(reminders_plan(&times), Plan::Times { .. }) && !crowded(&times));
        assert_eq!(&*unread_times(&times), ["later"]);
    }

    fn s() -> Settings {
        Settings { rotate: Rotate::Daily, sources: Sources::Both, translation: true, arabic_size: ArabicSize::Medium, bar_step: false, reminders: Plan::Morning, crowded: false, unread_times: Box::default(), lang: Lang::En }
    }

    fn m() -> Model {
        Model::new(State::default())
    }

    use mandara_services::world_clock::Tz;

    fn cairo(text: &str) -> DateTime<Tz> {
        let wall = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        Tz::Africa__Cairo.from_local_datetime(&wall).unwrap()
    }

    #[test]
    fn the_timer_waits_for_the_rotation_or_the_next_reminder() {
        let morning = Settings { reminders: Plan::Morning, ..s() };
        let off = Settings { reminders: Plan::Off, ..s() };
        let none = Sent::default();
        // Before dawn: the morning reminder comes first.
        assert_eq!(next_wake(&morning, &none, true, &cairo("2026-11-02 05:00")), cairo("2026-11-02 07:00"));
        // In the morning, not yet reminded: now, once it can be sent.
        let nine = cairo("2026-11-02 09:00");
        assert_eq!(next_wake(&morning, &none, true, &nine), nine);
        assert_eq!(next_wake(&morning, &none, false, &nine), cairo("2026-11-03 00:00"));
        let sent = Sent { morning: Some(nine.date_naive()), ..Sent::default() };
        assert_eq!(next_wake(&morning, &sent, true, &nine), cairo("2026-11-03 00:00"));
        // No reminders: the rotation alone.
        assert_eq!(next_wake(&off, &none, true, &nine), cairo("2026-11-03 00:00"));
        assert_eq!(next_wake(&Settings { rotate: Rotate::Hourly, ..off }, &none, true, &nine), cairo("2026-11-02 10:00"));
    }

    #[test]
    fn a_reminder_nobody_took_is_offered_again_until_it_is() {
        let plan = Plan::resolve(&reminders::Raw { mode: Some("times"), morning: false, count: 1, start: "", end: "", times: &["10:00".to_string()] });
        let (now, item) = (cairo("2026-11-03 10:00"), catalog().items[3].id);
        let mut m = Model::new(State { reminded_until: Some(cairo("2026-11-03 09:00").timestamp()), ..State::default() });
        note_sent(&mut m, item, false, &plan, &now);
        assert!(plan.due(&m.state.sent(), &now), "not dealt with");
        // The same one, a minute later, not at once and not over and over.
        let (kept, utc) = (m.unsent.as_ref().unwrap(), now.with_timezone(&Utc));
        assert_eq!(kept.item, item);
        assert_eq!(kept.wait(utc, utc), cairo("2026-11-03 10:01"));
        assert_eq!(kept.wait(utc + OFFER_AGAIN, utc + OFFER_AGAIN), cairo("2026-11-03 10:01"));
        // Something else to wake up for, or a clock set back an hour.
        assert_eq!(kept.wait(utc + Duration::from_secs(9), utc), utc + Duration::from_secs(9));
        let back = cairo("2026-11-03 09:00").with_timezone(&Utc);
        assert_eq!(kept.wait(back, back), back);
        note_sent(&mut m, item, true, &plan, &now);
        assert!(m.unsent.is_none() && !plan.due(&m.state.sent(), &now));
        // Today's morning reminder is another one, until it went out itself.
        assert!(Plan::Morning.due(&m.state.sent(), &now));
        note_sent(&mut m, item, true, &Plan::Morning, &now);
        assert!(!Plan::Morning.due(&m.state.sent(), &now));
    }

    #[test]
    fn reminders_switched_on_or_changed_owe_nothing_from_before() {
        let spread = |start: &str| Plan::resolve(&reminders::Raw { mode: Some("spread"), morning: false, count: 3, start, end: "22:00", times: &[] });
        let mut m = m();
        // The first look ever.
        assert!(follow_plan(&mut m, &spread("08:00"), 100));
        assert_eq!(m.state.sent().until, Some(100));
        assert!(!follow_plan(&mut m, &spread("08:00"), 200), "unchanged");
        assert!(follow_plan(&mut m, &spread("09:00"), 300));
        assert!(follow_plan(&mut m, &Plan::Off, 400), "off is written down");
        assert_eq!((m.state.reminded_plan, m.state.sent().until), (None, Some(300)));
        assert!(follow_plan(&mut m, &spread("09:00"), 500));
        assert_eq!(m.state.sent().until, Some(500));
        // A restart remembers, so what was missed while off can be caught up.
        let mut restarted = Model::new(m.state.clone());
        assert!(!follow_plan(&mut restarted, &spread("09:00"), 900));
        assert_eq!(restarted.state.sent().until, Some(500));
        // Changed in the file while the shell was off: nothing is owed.
        let mut edited = Model::new(m.state.clone());
        assert!(follow_plan(&mut edited, &spread("10:00"), 900));
        assert_eq!(edited.state.sent().until, Some(900));
        // The morning reminder keeps its own day.
        assert!(follow_plan(&mut restarted, &Plan::Morning, 1000), "the spread's mark goes");
        assert_eq!(restarted.state.sent().until, Some(500));
    }

    /// Reminders were on once, then off, and the shell started without them:
    /// switching them on again must not send the one from earlier today.
    #[test]
    fn reminders_switched_on_after_a_start_without_them_owe_nothing() {
        let plan = Plan::resolve(&reminders::Raw { mode: Some("times"), morning: false, count: 1, start: "", end: "", times: &["10:00".to_string()] });
        let now = cairo("2026-11-03 11:00");
        let old = State { reminded_until: Some(cairo("2026-11-03 09:00").timestamp()), reminded_plan: plan.mark(), ..State::default() };
        // A normal restart still brings its one missed reminder.
        let mut restart = Model::new(old.clone());
        follow_plan(&mut restart, &plan, now.timestamp());
        assert!(plan.due(&restart.state.sent(), &now));
        // The model built later in the session ([`model`]).
        let mut late = Model::new(old);
        late.plan = Some(Plan::Off);
        follow_plan(&mut late, &plan, now.timestamp());
        assert!(!plan.due(&late.state.sent(), &now));
    }

    #[test]
    fn a_reminder_says_what_it_leaves_out() {
        let mut seen = [false; 2];
        for lang in mandara_i18n::Lang::ALL {
            let _interface = mandara_i18n::scoped(Some(lang));
            for item in catalog().verse_ids().chain(catalog().hadith_ids()).filter_map(|id| catalog().get(id)) {
                let mandara_services::NotificationCommand::PostActions { note, body, whole, actions, .. } = reminder(item, &panel::words(item)) else { panic!("a reminder has actions") };
                let aside = item.chain().is_some();
                assert_eq!(!note.is_empty(), aside, "{}", item.key);
                assert!(!body.contains(super::super::reading::CHAIN_NOTE), "never among the words");
                // Its card cuts nothing more, and a text that goes on says so.
                assert!(whole);
                let more = body.ends_with('…');
                let whole_text = panel::words(item).replace(['\u{200E}', '\u{200F}'], "");
                assert_eq!(more, body != whole_text.trim(), "{}", item.key);
                assert!(whole_text.starts_with(body.trim_end_matches('…')), "{}", item.key);
                assert!(actions.iter().all(|(_, label)| label == if more { t("Read it all") } else { t("Open in Jannah") }), "{lang:?} {}", item.key);
                seen[usize::from(aside)] = true;
            }
        }
        assert_eq!(seen, [true, true]);
    }

    /// A full stop after a closing quotation mark stays after it (to its
    /// left) in the interface's own font, which lacks the direction marks the
    /// collections put between the two.
    #[test]
    fn a_reminder_keeps_the_order_of_its_closing_marks() {
        let Some((_fonts, system, _)) = crate::fonts::tests::system_with_faces(&["Inter"]) else { return };
        let item = catalog().get(catalog().find("bukhari-2826").unwrap()).unwrap();
        let mandara_services::NotificationCommand::PostActions { body, .. } = reminder(item, &panel::words(item)) else { panic!("a reminder has actions") };
        let at = body.rfind(' ').unwrap();
        let end = &body[body[..at].rfind(' ').map_or(0, |i| i + 1)..];
        let glyphs = crate::fonts::tests::positions(&system, end);
        let x = |c: char| glyphs.iter().find(|g| g.0 == end.rfind(c).unwrap()).unwrap().1;
        assert!(end.rfind('"') < end.rfind('.') && x('.') < x('"'), "{end:?}: {glyphs:?}");
    }

    #[test]
    fn a_notification_opens_its_own_item() {
        let actions = vec![("default".to_string(), String::new()), (format!("{READ_ACTION}bukhari-3245"), String::new())];
        assert_eq!(read_target(&actions, "default"), Some("bukhari-3245"));
        assert_eq!(read_target(&actions, "jannah-read:bukhari-3245"), Some("bukhari-3245"));
        assert_eq!(read_target(&actions, "jannah-read:other"), None);
        // Another of the shell's notifications.
        assert_eq!(read_target(&[("default".to_string(), String::new()), ("install:x".to_string(), String::new())], "default"), None);
        assert_eq!(read_target(&actions[..1], "default"), None);
    }

    #[test]
    fn the_old_switch_is_read_and_left_alone() {
        let plan = |toml: &str| {
            let mut c = mandara_config::PluginsConfig::default();
            c.settings.insert(ID.into(), toml::from_str(toml).unwrap());
            reminders_plan(&c)
        };
        assert_eq!(plan("morning_reminder = true"), Plan::Morning);
        assert_eq!(plan("morning_reminder = false"), Plan::Off);
        assert_eq!(plan(""), Plan::Off);
        assert_eq!(plan("morning_reminder = true\nreminders = \"off\""), Plan::Off);
        assert_eq!(plan("reminders = \"times\"\nreminder_times = [\"21:00\", 7, \"06:30\"]").slots(), [390, 1260]);
        let bad: mandara_config::PluginsConfig = {
            let mut c = mandara_config::PluginsConfig::default();
            c.settings.insert(ID.into(), toml::from_str("reminders = \"times\"\nreminder_times = [\"21:00\", 7, \"later\"]").unwrap());
            c
        };
        assert_eq!(&*unread_times(&bad), ["7", "later"]);
        // Out of use they aren't named, but a change of the times keeps them.
        let mut unused = bad.clone();
        unused.settings.get_mut(ID).unwrap().insert("reminders".into(), "off".into());
        assert!(unread_times(&unused).is_empty());
        assert_eq!(&*not_times(&unused), ["7", "later"]);
        // All in one text, in any digits.
        assert_eq!(plan("reminders = \"times\"\nreminder_times = \"21:00، ٠٦:٣٠\"").slots(), [390, 1260]);
        assert_eq!(plan("reminders = \"spread\"\nreminder_count = 2").slots(), [480, 1320]);
    }

    #[test]
    fn the_widget_pool_holds_only_what_fits() {
        let small = pool(&s(), Some(WIDGET_LIMIT));
        assert!(!small.is_empty());
        assert!(small.iter().all(|id| catalog().get(id).is_some_and(|i| i.len <= WIDGET_LIMIT)));
        assert_eq!(pool(&s(), None).len(), catalog().items.len());
        let quran = pool(&Settings { sources: Sources::Quran, ..s() }, None);
        assert!(quran.iter().all(|id| catalog().get(id).is_some_and(|i| i.is_verse())));
    }

    #[test]
    fn hadith_meanings_fall_back_to_english() {
        let model = m();
        let c = catalog();
        let h = c.get(c.find("bukhari-6094").unwrap()).unwrap();
        let meaning = meaning_of(&model, h);
        // English, Turkish, … have the dataset's text; others the English.
        assert!(meaning.is_some_and(|m| !m.text.is_empty()) || arabic_ui());
    }
}
