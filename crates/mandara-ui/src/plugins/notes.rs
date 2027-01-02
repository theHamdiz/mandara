//! Notes plugin: Markdown notes in topics (folders of `.md` files, see
//! [`crate::notes_store`]) — a sidebar card, a panel and a bar button — with
//! a topic switcher (chips), fuzzy search across every note, a rendered
//! Markdown view with clickable task lists, and an editor with Markdown
//! keys (see [`crate::markdown`]).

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

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px, size,
};
use mandara_core::ToGpui;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PanelCx, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Output, Zone};
use mandara_theme::{Color, MandaraPalette};
use serde_json::json;

use super::{follow, model_view};
use super::panel_fx::{EXPIRY_MARGIN, redraw_in};
use super::todo::color_of;
use crate::components::glass::Lit as _;
use crate::components::notice::{Level, notice};
use crate::bidi::Bidi as _;
use crate::card_drafts::TextDraft;
use crate::icons::{any_icon, icon};
use crate::kit::{card, icon_button, reveal, text, tokens};
use crate::markdown::{self, Doc, RenderCx};
use crate::notes_store::{DEFAULT_TOPIC, Note, NoteStore, NotesSnapshot, Topic};
use crate::productivity::{Productivity, productivity};
use crate::text_field::TextField;
use crate::todo_lists::{OnDelete, SWATCH_HUES, TONES};

pub const ID: &str = crate::productivity::NOTES_ID;

/// Plugin settings (`[plugins.settings.notes]`, Studio → the plugin's modal).
pub const DEFAULT_TOPIC_KEY: &str = "default_topic";
pub const FOLDER_KEY: &str = crate::productivity::NOTES_FOLDER_KEY;
pub const PREVIEW_KEY: &str = "preview_by_default";
pub const FONT_KEY: &str = "editor_font";
pub const FONT_SIZE_KEY: &str = "editor_size";
pub const DEFAULT_PREVIEW: bool = true;
pub const DEFAULT_FONT_SIZE: i64 = 13;
pub const FONT_SIZE_RANGE: (i64, i64) = (10, 20);

struct Ids {
    new: &'static str,
    delete: &'static str,
    done: &'static str,
    mode: &'static str,
    search: &'static str,
    note: &'static str,
    chips: &'static str,
    chip: &'static str,
    chip_all: &'static str,
    chip_new: &'static str,
    menu: &'static str,
    swatch: &'static str,
    move_to: &'static str,
    view: &'static str,
}

const PANEL_IDS: Ids = Ids {
    new: "panel-new-note",
    delete: "panel-del-note",
    done: "panel-done-note",
    mode: "panel-mode-note",
    search: "panel-search-notes",
    note: "panel-note",
    chips: "panel-topics",
    chip: "panel-topic",
    chip_all: "panel-topic-all",
    chip_new: "panel-topic-new",
    menu: "panel-topic-menu",
    swatch: "panel-topic-swatch",
    move_to: "panel-note-move",
    view: "panel-note-md",
};
const CARD_IDS: Ids = Ids {
    new: "card-new-note",
    delete: "card-del-note",
    done: "card-done-note",
    mode: "card-mode-note",
    search: "card-search-notes",
    note: "card-note",
    chips: "card-topics",
    chip: "card-topic",
    chip_all: "card-topic-all",
    chip_new: "card-topic-new",
    menu: "card-topic-menu",
    swatch: "card-topic-swatch",
    move_to: "card-note-move",
    view: "card-note-md",
};

/// Header buttons.
const BUTTON_PX: f32 = 26.0;
const NEW_FILL_ALPHA: f32 = 0.12;
const EDITOR_GAP_PX: f32 = 6.0;
const DONE_PAD_X_PX: f32 = 12.0;
/// Done label: a half step above the label size.
fn done_text_px() -> f32 {
    text::label() + 0.5
}
/// Note tiles.
const TILE_PAD_X_PX: f32 = 10.0;
const TILE_PAD_Y_PX: f32 = 8.0;
const TILE_RADIUS_PX: f32 = 12.0;
const TILE_ALPHA: f32 = 0.6;
const TILE_TEXT_GAP_PX: f32 = 2.0;
const TILE_DOT_PX: f32 = 7.0;
const LIST_GAP_PX: f32 = 6.0;
/// The empty panel's picture and words in Material.
const M3_EMPTY_H_PX: f32 = 340.0;
/// Block gap: a step above the small spacing.
fn block_gap_px() -> f32 {
    crate::m3::or(tokens::SM + 2.0, 12.0)
}
/// Topic chips (as the to-do list switcher).
fn chip_h_px() -> f32 {
    crate::m3::or(26.0, 30.0)
}
/// Room above and below the chips in their strip (the chevrons sit centred).
const CHIP_STRIP_PAD_PX: f32 = 4.0;
fn chip_pad_x_px() -> f32 {
    crate::m3::or(10.0, 12.0)
}
fn chip_gap_px() -> f32 {
    crate::m3::or(6.0, 8.0)
}
const CHIP_DOT_PX: f32 = 8.0;
fn chip_icon_px() -> f32 {
    crate::m3::or(13.0, 16.0)
}
const CHIP_IDLE_ALPHA: f32 = 0.06;
const CHIP_ACTIVE_ALPHA: f32 = 0.2;
const CHIP_COUNT_ALPHA: f32 = 0.75;
const CHIP_DROP_ALPHA: f32 = 0.35;
const MENU_PAD_PX: f32 = 10.0;
const MENU_RADIUS_PX: f32 = 12.0;
const MENU_BG_ALPHA: f32 = 0.05;
fn menu_button_h_px() -> f32 {
    crate::m3::or(26.0, 30.0)
}
const MENU_BUTTON_PAD_X_PX: f32 = 10.0;
const SWATCH_PX: f32 = 20.0;
const SWATCH_RING_PX: f32 = 2.0;
/// The rendered note scrolls past this height (card) / fills the panel.
const VIEW_MAX_H_PX: f32 = 360.0;
const VIEW_PAD_PX: f32 = 12.0;
const VIEW_RADIUS_PX: f32 = 12.0;
const PANEL_NOTES: usize = 8;
const CARD_NOTES: usize = 4;
fn panel_w_px() -> f32 {
    crate::m3::or(420.0, 404.0)
}
fn panel_h_px() -> f32 {
    crate::m3::or(560.0, 580.0)
}
const BAR_ICON_PX: f32 = 15.0;

/// A topic's name as shown (the shipped default follows the language).
pub fn topic_name(t: &Topic) -> String {
    if t.has_default_name() { mandara_i18n::t("Notes").to_string() } else { t.name.clone() }
}

/// The topic new notes go to: the one shown, else the configured default.
fn target_topic(cx: &App) -> u64 {
    let p = productivity(cx).read(cx);
    match p.notes_topic {
        Some(t) => t,
        None => {
            let cfg = crate::state::config(cx).read(cx).snapshot();
            p.notes.find_topic(&cfg.plugins.setting(ID, DEFAULT_TOPIC_KEY, String::new())).unwrap_or(DEFAULT_TOPIC)
        }
    }
}

fn editor_font(cx: &App) -> (Option<SharedString>, f32) {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let mono = cfg.plugins.setting(ID, FONT_KEY, String::new()) == "mono";
    let size = cfg.plugins.setting(ID, FONT_SIZE_KEY, DEFAULT_FONT_SIZE).clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1) as f32;
    (mono.then(|| crate::fonts::fonts(cx).mono), size)
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Menu {
    Topic { id: u64, confirm: bool },
    Note(u64),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Naming {
    New,
    Rename(u64),
}

/// Per-surface UI state.
#[derive(Default)]
struct NotesUi {
    selected: Option<u64>,
    root: Option<PathBuf>,
    error: Option<String>,
    naming_pending: bool,
    creating: bool,
    transitioning: bool,
    /// The selected note shows its editor (else the rendered Markdown).
    editing: bool,
    searching: bool,
    query: String,
    menu: Option<Menu>,
    naming: Option<Naming>,
    /// The open note's id, text and parsed body (parsed once per edit).
    doc: Option<(u64, String, Rc<Doc>)>,
    /// The title and preview line of each listed note.
    lines: HashMap<u64, Lines>,
    /// The last search and what it found.
    hits: Option<Hits>,
    /// How long the ages on the list stay as drawn.
    ages: Option<Duration>,
    /// The topic switcher (wheel and drag scroll it sideways).
    chips: crate::hstrip::HStrip,
}

type Ui = Rc<RefCell<NotesUi>>;

/// A note's title and preview, as long as it is this note: an edit makes a
/// new one, and only its address is compared (a held [`Weak`] keeps that
/// address from being used again).
struct Lines {
    of: Weak<Note>,
    lang: mandara_i18n::Lang,
    title: SharedString,
    preview: SharedString,
}

impl NotesUi {
    /// `note`'s title and preview, parsed again only after an edit.
    fn lines(&mut self, note: &Arc<Note>) -> (SharedString, SharedString) {
        // An untitled note is named in the shell's language.
        let lang = mandara_i18n::language();
        if let Some(known) = self.lines.get(&note.id)
            && known.lang == lang
            && std::ptr::eq(known.of.as_ptr(), Arc::as_ptr(note))
        {
            return (known.title.clone(), known.preview.clone());
        }
        let (title, preview) = (SharedString::from(note.title()), SharedString::from(note.preview()));
        self.lines.insert(note.id, Lines { of: Arc::downgrade(note), lang, title: title.clone(), preview: preview.clone() });
        (title, preview)
    }

    /// The notes matching `query`, searched again only when the query or a
    /// note changed.
    fn search(&mut self, query: &str, store: &NotesSnapshot) -> Rc<[u64]> {
        if let Some(hits) = &self.hits
            && hits.current(query, store)
        {
            return hits.ids.clone();
        }
        let ids: Rc<[u64]> = store.search(query).into();
        self.hits = Some(Hits { query: query.to_owned(), lang: mandara_i18n::language(), notes: store.notes.iter().map(Arc::downgrade).collect(), ids: ids.clone() });
        ids
    }
}

/// What a search found, with the query and the notes it looked through.
struct Hits {
    query: String,
    lang: mandara_i18n::Lang,
    notes: Vec<Weak<Note>>,
    ids: Rc<[u64]>,
}

impl Hits {
    fn current(&self, query: &str, store: &NotesSnapshot) -> bool {
        self.query == query
            && self.lang == mandara_i18n::language()
            && self.notes.len() == store.notes.len()
            && self.notes.iter().zip(&store.notes).all(|(then, now)| std::ptr::eq(then.as_ptr(), Arc::as_ptr(now)))
    }
}

fn refresh(cx: &mut App) {
    productivity(cx).update(cx, |_, cx| cx.notify());
}

fn set_ui(ui: &Ui, cx: &mut App, f: impl FnOnce(&mut NotesUi)) {
    f(&mut ui.borrow_mut());
    refresh(cx);
}

/// What the notes card was in the middle of when the sidebar let it go
/// ([`crate::card_drafts`]): the open note, the search and a topic being
/// named. A note's text, saved or not, is the model's ([`Productivity::edit_note`]
/// takes every keystroke and saves it), so only where the editor stood is
/// kept. The shown topic is the model's and stays anyway.
#[derive(Debug, PartialEq, Eq)]
struct NotesDraft {
    /// The notes folder this belongs to (note and topic ids are per folder).
    root: u64,
    note: Option<OpenNote>,
    /// The search bar was open, with what was typed in it.
    searching: bool,
    query: Option<TextDraft>,
    naming: Option<(Naming, TextDraft)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenNote {
    id: u64,
    /// In its editor (else rendered).
    editing: bool,
    /// The editor's caret, bytes.
    caret: u32,
}

/// A folder's identity for [`NotesDraft::root`], without keeping its path.
fn root_key(root: &std::path::Path) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut h);
    h.finish()
}

impl NotesDraft {
    /// `None` when the card showed nothing to come back to.
    fn new(root: u64, note: Option<OpenNote>, searching: bool, query: Option<TextDraft>, naming: Option<Naming>, name: Option<TextDraft>) -> Option<Self> {
        let naming = naming.zip(name);
        let query = query.filter(|_| searching);
        (note.is_some() || searching || naming.is_some()).then_some(Self { root, note, searching, query, naming })
    }

    /// What still applies to `store`: a note or topic of another folder,
    /// or one removed meanwhile, is left out.
    fn applicable(mut self, store: &NotesSnapshot) -> Self {
        if self.root != root_key(&store.root) {
            self.note = None;
            self.naming = self.naming.filter(|(naming, _)| *naming == Naming::New);
        }
        self.note = self.note.filter(|n| store.note(n.id).is_some());
        self.naming = self.naming.filter(|(naming, _)| match naming {
            Naming::New => true,
            Naming::Rename(id) => store.topic(*id).is_some(),
        });
        self
    }
}

/// The card's place, saved into a [`NotesDraft`] as its view is released
/// and put back into the next card on the same output.
fn keep_drafts(view: &gpui::AnyView, card: PanelCx, ui: Ui, f: Fields, cx: &mut App) {
    if let Some(draft) = crate::card_drafts::take::<NotesDraft>(card.monitor(), cx) {
        let p = productivity(cx).read(cx);
        let draft = draft.applicable(&p.notes);
        let text = draft.note.and_then(|n| p.notes.note(n.id)).map(|note| note.text.clone());
        let mut u = ui.borrow_mut();
        if let (Some(note), Some(text)) = (draft.note, text) {
            let (font, size) = editor_font(cx);
            f.editor.update(cx, |e, _| {
                e.set(&text);
                e.set_font(font, Some(size));
                e.set_caret(note.caret as usize);
            });
            u.selected = Some(note.id);
            u.editing = note.editing;
        }
        u.searching = draft.searching;
        if let Some(query) = draft.query {
            u.query = query.text().to_owned();
            f.search.update(cx, |s, _| query.restore(s));
        }
        if let Some((naming, name)) = draft.naming {
            f.name.update(cx, |n, _| name.restore(n));
            u.naming = Some(naming);
        }
    }
    crate::card_drafts::on_release(view, cx, move |cx| {
        let (root, note, searching, naming) = {
            let u = ui.borrow();
            let root = u.root.as_deref().map_or_else(|| root_key(&productivity(cx).read(cx).notes.root), root_key);
            let caret = f.editor.read(cx).caret() as u32;
            (root, u.selected.map(|id| OpenNote { id, editing: u.editing, caret }), u.searching, u.naming)
        };
        let query = if searching { f.search.update(cx, |s, _| TextDraft::take(s)) } else { None };
        let name = naming.and_then(|_| f.name.update(cx, |n, _| TextDraft::take(n)));
        crate::card_drafts::keep(card.monitor(), NotesDraft::new(root, note, searching, query, naming, name), cx);
    });
}

/// One surface's fields (note editor, topic name, search).
#[derive(Clone)]
struct Fields {
    editor: Entity<TextField>,
    name: Entity<TextField>,
    search: Entity<TextField>,
}

fn fields(ui: &Ui, cx: &mut App) -> Fields {
    let sel = ui.clone();
    let editor = cx.new(|cx| {
        TextField::new(
            String::new(),
            mandara_i18n::t("Write in Markdown…"),
            true,
            Rc::new(move |value, _, cx| {
                let selected = sel.borrow().selected;
                if let Some(id) = selected {
                    productivity(cx).update(cx, |p, cx| {
                        if sel.borrow().root.as_ref() == Some(&p.notes.root) { p.edit_note(id, &value, cx); }
                    });
                }
            }),
            cx,
        )
        .multiline()
        .markdown()
    });
    let nm = ui.clone();
    let name = cx.new(|cx| {
        TextField::new(
            String::new(),
            mandara_i18n::t("Topic name"),
            false,
            Rc::new(move |value, _, cx| {
                if nm.borrow().naming_pending { return; }
                let naming = nm.borrow().naming;
                let value = value.trim().to_owned();
                if value.is_empty() { return; }
                let pending = productivity(cx).update(cx, |p, cx| match naming {
                    Some(Naming::New) => p.edit_notes(cx, move |store| store.add_topic(&value, None, None).map(Some)),
                    Some(Naming::Rename(id)) => p.edit_notes(cx, move |store| store.rename_topic(id, &value).map(|_| None)),
                    None => Err("no topic is being edited".to_owned()),
                });
                nm.borrow_mut().naming_pending = true;
                let nm = nm.clone();
                complete(pending, cx, move |result, cx| {
                    nm.borrow_mut().naming_pending = false;
                    match result {
                        Ok(id) => {
                            nm.borrow_mut().naming = None;
                            nm.borrow_mut().error = None;
                            if let Some(id) = id { productivity(cx).update(cx, |p, cx| p.set_notes_topic(Some(id), cx)); }
                        }
                        Err(error) => nm.borrow_mut().error = Some(error),
                    }
                    refresh(cx);
                });
                refresh(cx);
            }),
            cx,
        )
    });
    let q = ui.clone();
    let search = cx.new(|cx| {
        TextField::new(
            String::new(),
            mandara_i18n::t("Search every note"),
            true,
            Rc::new(move |value, _, cx| set_ui(&q, cx, |u| u.query = value)),
            cx,
        ).search()
    });
    Fields { editor, name, search }
}

/// Opens a note in this surface (preview or editor per the setting).
fn open(ui: &Ui, f: &Fields, id: u64, edit: bool, window: &mut Window, cx: &mut App) {
    if ui.borrow().transitioning { return; }
    let previous = ui.borrow().selected;
    if let Some(previous) = previous.filter(|previous| *previous != id) {
        // The live field already updates the model; preview fields may be stale.
        let pending = productivity(cx).update(cx, |p, cx| p.settle_note(previous, cx));
        ui.borrow_mut().transitioning = true;
        let (ui, fields, handle) = (ui.clone(), f.clone(), window.window_handle());
        complete(pending, cx, move |result, cx| {
            ui.borrow_mut().transitioning = false;
            match result {
                Ok(_) if productivity(cx).read(cx).note_pending(previous) => refresh(cx),
                Ok(_) => { let _ = handle.update(cx, |_, window, cx| show_note(&ui, &fields, id, edit, window, cx)); }
                Err(error) => set_ui(&ui, cx, |ui| ui.error = Some(error)),
            }
        });
        return;
    }
    show_note(ui, f, id, edit, window, cx);
}

fn show_note(ui: &Ui, f: &Fields, id: u64, edit: bool, window: &mut Window, cx: &mut App) {
    let Some(text) = productivity(cx).read(cx).notes.note(id).map(|note| note.text.clone()) else {
        set_ui(ui, cx, |ui| ui.error = Some(mandara_i18n::t("This item was removed. Your text is still here.").into()));
        return;
    };
    let (font, size) = editor_font(cx);
    f.editor.update(cx, |e, _| {
        e.set(&text);
        e.set_font(font, Some(size));
    });
    if edit {
        f.editor.update(cx, |e, cx| e.focus(window, cx));
    }
    set_ui(ui, cx, |u| {
        u.selected = Some(id);
        u.editing = edit;
        u.menu = None;
    });
}

fn close(ui: &Ui, cx: &mut App) {
    if ui.borrow().transitioning { return; }
    let Some(id) = ui.borrow().selected else { return };
    let pending = productivity(cx).update(cx, |p, cx| p.settle_note(id, cx));
    ui.borrow_mut().transitioning = true;
    let ui = ui.clone();
    complete(pending, cx, move |result, cx| {
        ui.borrow_mut().transitioning = false;
        match result {
            Ok(_) if productivity(cx).read(cx).note_pending(id) => refresh(cx),
            Ok(_) => set_ui(&ui, cx, |ui| { ui.selected = None; ui.error = None; }),
            Err(error) => set_ui(&ui, cx, |ui| ui.error = Some(error)),
        }
    });
}

fn ago(ts: i64) -> String {
    super::clipboard::ago(ts)
}

const SECS_PER_MIN: i64 = 60;
const SECS_PER_HOUR: i64 = 60 * SECS_PER_MIN;
const SECS_PER_DAY: i64 = 24 * SECS_PER_HOUR;

/// How long [`ago`] says the same about a note edited `secs` ago; `None`
/// once it shows the date.
fn ago_lasts(secs: i64) -> Option<Duration> {
    let left = match secs {
        ..SECS_PER_MIN => SECS_PER_MIN - secs,
        SECS_PER_MIN..SECS_PER_HOUR => SECS_PER_MIN - secs % SECS_PER_MIN,
        SECS_PER_HOUR..SECS_PER_DAY => SECS_PER_HOUR - secs % SECS_PER_HOUR,
        _ => return None,
    };
    u64::try_from(left).ok().map(Duration::from_secs)
}

/// What's dragged when a note moves onto a topic chip.
#[derive(Clone)]
struct DragNote {
    id: u64,
    title: SharedString,
    bg: Color,
    fg: Color,
}

impl Render for DragNote {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(chip_h_px())).px(px(chip_pad_x_px())).rounded_full().flex().items_center().bg(self.bg.hsla()).text_color(self.fg.hsla()).text_size(px(text::body_s())).shadow_lg().child(self.title.clone())
    }
}

fn chip(topic: Option<&Topic>, count: usize, active: bool, palette: &MandaraPalette, ids: &'static Ids, ui: &Ui) -> AnyElement {
    let tint = topic.map_or(palette.primary, |t| color_of(palette, &t.color));
    let label = topic.map_or_else(|| mandara_i18n::t("All").to_string(), topic_name);
    let sel = topic.map(|t| t.id);
    let el = match topic {
        Some(t) => div().id((ids.chip, t.id)),
        None => div().id(ids.chip_all),
    };
    let marker = match topic.and_then(|t| t.icon.as_deref()) {
        Some(ic) => any_icon(ic, chip_icon_px(), tint),
        None if topic.is_some() => div().size(px(CHIP_DOT_PX)).flex_none().rounded_full().bg(tint.hsla()).into_any_element(),
        None => icon("note", chip_icon_px(), tint).into_any_element(),
    };
    let ui_menu = ui.clone();
    el.h(px(chip_h_px()))
        .px(px(chip_pad_x_px()))
        .flex_none()
        .row()
        .items_center()
        .gap(px(chip_gap_px()))
        .cursor_pointer()
        .map(|el| {
            if crate::m3::on() {
                return crate::m3::filter_chip(el, active, palette);
            }
            el.rounded_full()
                .text_size(px(text::body_s()))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                .bg(if active { tint.with_alpha(CHIP_ACTIVE_ALPHA).hsla() } else { palette.on_surface.with_alpha(CHIP_IDLE_ALPHA).hsla() })
                .text_color(if active { palette.on_surface.hsla() } else { palette.on_surface_variant.hsla() })
                .hover(|s| s.bg(tint.with_alpha(CHIP_ACTIVE_ALPHA).hsla()))
                .lit_button(chip_h_px())
        })
        .child(marker)
        .child(label)
        .when(count > 0, |el| el.child(div().font_features(crate::fonts::tabular_nums()).text_color(palette.on_surface_variant.with_alpha(CHIP_COUNT_ALPHA).hsla()).child(count.to_string())))
        .on_click({
            let ui = ui.clone();
            move |_, _, cx| {
                if !ui.borrow().chips.dragged() {
                    productivity(cx).update(cx, |p, cx| p.set_notes_topic(sel, cx));
                }
            }
        })
        .when_some(sel, |el, id| {
            el.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                cx.stop_propagation();
                set_ui(&ui_menu, cx, |u| u.menu = Some(Menu::Topic { id, confirm: false }));
            })
            .drag_over::<DragNote>(move |s, _, _, _| s.bg(tint.with_alpha(CHIP_DROP_ALPHA).hsla()))
            .on_drop(move |d: &DragNote, _, cx| {
                let note = d.id;
                store_edit(cx, move |store| store.move_note(note, id));
            })
        })
        .into_any_element()
}

fn menu_button(id: (&'static str, u64), label: &'static str, color: Color, palette: &MandaraPalette, on: impl Fn(&mut App) + 'static) -> AnyElement {
    use crate::components::buttons::{Ink, designed};
    let (fill, hover) = (palette.on_surface.with_alpha(CHIP_IDLE_ALPHA), color.with_alpha(CHIP_ACTIVE_ALPHA));
    let el = div().id(id).h(px(menu_button_h_px())).px(px(MENU_BUTTON_PAD_X_PX));
    designed(el, id, menu_button_h_px(), false, Ink { bg: Some(fill), hover, outline: None }, Some(palette), |el| el.rounded_full().bg(fill.hsla()).hover(move |s| s.bg(hover.hsla())))
        .row()
        .items_center()
        .cursor_pointer()
        .text_size(px(text::body_s()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color.hsla())
        .child(mandara_i18n::t(label))
        .on_click(move |_, _, cx| on(cx))
        .into_any_element()
}

mod btn {
    pub const RENAME: u64 = 1;
    pub const LEFT: u64 = 2;
    pub const RIGHT: u64 = 3;
    pub const DELETE: u64 = 4;
    pub const TO_DEFAULT: u64 = 5;
    pub const DELETE_NOTES: u64 = 6;
    pub const CANCEL: u64 = 7;
    pub const CLOSE: u64 = 9;
}

fn store_edit(cx: &mut App, f: impl FnOnce(&mut NoteStore) -> anyhow::Result<()> + Send + 'static) {
    let result = productivity(cx).update(cx, |p, cx| p.edit_notes(cx, f));
    complete(result, cx, |result, _| {
        if let Err(error) = result { tracing::warn!("notes: {error}"); }
    });
}

fn menu(m: Menu, store: &NotesSnapshot, palette: &MandaraPalette, ids: &'static Ids, ui: &Ui, name_field: &Entity<TextField>) -> Option<AnyElement> {
    let shell = div().id(ids.menu).p(px(MENU_PAD_PX)).rounded(px(crate::style::radius(MENU_RADIUS_PX))).bg(palette.on_surface.with_alpha(MENU_BG_ALPHA).hsla()).flex().flex_col().gap(px(tokens::SM));
    let close = {
        let ui = ui.clone();
        icon_button((ids.menu, btn::CLOSE), "close", BUTTON_PX, palette.on_surface_variant, None, move |_, cx| set_ui(&ui, cx, |u| u.menu = None))
    };
    let title = |s: String| div().flex_1().min_w(px(0.0)).truncate().text_size(px(text::body_s())).font_weight(FontWeight::SEMIBOLD).child(s);
    match m {
        Menu::Topic { id, confirm } => {
            let topic = store.topic(id)?;
            let pos = store.topics.iter().position(|t| t.id == id)?;
            let count = store.count(Some(id));
            let head = div().row().items_center().gap(px(tokens::SM)).child(title(topic_name(topic))).child(close);
            if confirm {
                let ask = mandara_i18n::tf("Delete the topic “{name}”? It has {count} notes.", &[("name", &topic_name(topic)), ("count", &count)]);
                let del = |how: OnDelete| {
                    let ui = ui.clone();
                    move |cx: &mut App| {
                        store_edit(cx, move |s| s.remove_topic(id, how).map(drop));
                        set_ui(&ui, cx, |u| u.menu = None);
                    }
                };
                let cancel = {
                    let ui = ui.clone();
                    move |cx: &mut App| set_ui(&ui, cx, |u| u.menu = Some(Menu::Topic { id, confirm: false }))
                };
                let buttons = div()
                    .row()
                    .flex_wrap()
                    .gap(px(chip_gap_px()))
                    .when(count > 0, |el| el.child(menu_button((ids.menu, btn::TO_DEFAULT), mandara_i18n::tk("Move notes to Notes"), palette.primary, palette, del(OnDelete::MoveToInbox))))
                    .child(menu_button((ids.menu, btn::DELETE_NOTES), if count > 0 { mandara_i18n::tk("Delete notes too") } else { mandara_i18n::tk("Delete") }, palette.urgent_coral, palette, del(OnDelete::DeleteTasks)))
                    .child(menu_button((ids.menu, btn::CANCEL), mandara_i18n::tk("Cancel"), palette.on_surface_variant, palette, cancel));
                return Some(shell.child(head).child(div().text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()).child(ask)).child(buttons).into_any_element());
            }
            let rename = {
                let (ui, field, name) = (ui.clone(), name_field.clone(), topic.name.clone());
                move |cx: &mut App| {
                    field.update(cx, |f, _| f.set(&name));
                    set_ui(&ui, cx, |u| {
                        u.menu = None;
                        u.naming = Some(Naming::Rename(id));
                    });
                }
            };
            let shift = |delta: isize| move |cx: &mut App| store_edit(cx, move |store| {
                let from = store.topics.iter().position(|topic| topic.id == id).ok_or_else(|| anyhow::anyhow!("no such topic"))?;
                store.move_topic(id, from.saturating_add_signed(delta)).map(drop)
            });
            let mut buttons = div().row().flex_wrap().gap(px(chip_gap_px())).child(menu_button((ids.menu, btn::RENAME), mandara_i18n::tk("Rename"), palette.on_surface, palette, rename));
            if pos > 0 {
                buttons = buttons.child(menu_button((ids.menu, btn::LEFT), mandara_i18n::tk("Move left"), palette.on_surface, palette, shift(-1)));
            }
            if pos + 1 < store.topics.len() {
                buttons = buttons.child(menu_button((ids.menu, btn::RIGHT), mandara_i18n::tk("Move right"), palette.on_surface, palette, shift(1)));
            }
            if id != DEFAULT_TOPIC {
                let ui = ui.clone();
                buttons = buttons.child(menu_button((ids.menu, btn::DELETE), mandara_i18n::tk("Delete…"), palette.urgent_coral, palette, move |cx| set_ui(&ui, cx, |u| u.menu = Some(Menu::Topic { id, confirm: true }))));
            }
            let current = topic.color.clone();
            let values: Vec<String> = TONES.iter().map(|t| t.to_string()).chain(SWATCH_HUES.iter().map(|h| format!("hue:{h}"))).collect();
            let swatches = values.into_iter().enumerate().map(|(i, value)| {
                let active = value == current;
                div()
                    .id((ids.swatch, i as u64))
                    .size(px(SWATCH_PX))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(color_of(palette, &value).hsla())
                    .when(active, |el| el.border(px(SWATCH_RING_PX)).border_color(palette.on_surface.hsla()))
                    .on_click(move |_, _, cx| {
                        let v = value.clone();
                        store_edit(cx, move |s| s.recolor_topic(id, &v));
                    })
            });
            Some(shell.child(head).child(buttons).child(div().row().flex_wrap().gap(px(chip_gap_px())).children(swatches)).into_any_element())
        }
        Menu::Note(note) => {
            let n = store.note(note)?;
            let head = div().row().items_center().gap(px(tokens::SM)).child(title(mandara_i18n::t("Move to").to_string())).child(close);
            let targets = store.topics.iter().filter(|t| t.id != n.topic).map(|t| {
                let (tid, tint, ui) = (t.id, color_of(palette, &t.color), ui.clone());
                div()
                    .id((ids.move_to, tid))
                    .h(px(chip_h_px()))
                    .px(px(chip_pad_x_px()))
                    .rounded_full()
                    .row()
                    .items_center()
                    .gap(px(chip_gap_px()))
                    .cursor_pointer()
                    .text_size(px(text::body_s()))
                    .bg(palette.on_surface.with_alpha(CHIP_IDLE_ALPHA).hsla())
                    .hover(|s| s.bg(tint.with_alpha(CHIP_ACTIVE_ALPHA).hsla()))
                    .lit_button(chip_h_px())
                    .child(div().size(px(CHIP_DOT_PX)).rounded_full().bg(tint.hsla()))
                    .child(topic_name(t))
                    .on_click(move |_, _, cx| {
                        store_edit(cx, move |s| s.move_note(note, tid));
                        set_ui(&ui, cx, |u| u.menu = None);
                    })
            });
            Some(shell.child(head).child(div().row().flex_wrap().gap(px(chip_gap_px())).children(targets)).into_any_element())
        }
    }
}

/// The selected note's rendered Markdown (cached per text).
fn rendered(ui: &Ui, id: u64, text_now: &str, palette: &MandaraPalette, ids: &'static Ids, mono: SharedString) -> AnyElement {
    let doc = {
        let mut u = ui.borrow_mut();
        match &u.doc {
            Some((of, t, d)) if *of == id && t == text_now => d.clone(),
            _ => {
                let d = Rc::new(markdown::parse(text_now));
                u.doc = Some((id, text_now.to_string(), d.clone()));
                d
            }
        }
    };
    let toggle: markdown::OnToggle = Rc::new(move |range, _, cx| {
        productivity(cx).update(cx, |p, cx| p.toggle_note_task(id, range, cx));
    });
    let rcx = RenderCx { id: SharedString::from(format!("{}-{id}", ids.view)), on_toggle: Some(toggle), mono };
    markdown::render(&doc, palette, &rcx)
}

#[allow(clippy::too_many_arguments)]
fn body(p: &Productivity, ui: &Ui, f: &Fields, palette: &MandaraPalette, limit: usize, ids: &'static Ids, reveal_cx: Option<&PanelCx>, mono: SharedString) -> AnyElement {
    if !p.notes_ready {
        return div().text_color(palette.on_surface_variant.hsla()).child(
            p.notes_error.as_ref().map_or_else(|| mandara_i18n::t("Loading…").to_owned(), |error| mandara_i18n::tf("Couldn't load: {error}", &[("error", error)]))
        ).into_any_element();
    }

    {
        let mut state = ui.borrow_mut();
        if state.root.as_ref() != Some(&p.notes.root) {
            if state.root.is_some() {
                state.selected = None;
                state.editing = false;
                state.menu = None;
                state.doc = None;
                state.lines.clear();
                state.hits = None;
            }
            state.root = Some(p.notes.root.clone());
        }
    }
    let store = &p.notes;
    let state = ui.borrow();
    let selected = state.selected.filter(|id| store.note(*id).is_some());
    let shown = p.notes_topic;
    let count = store.count(shown);
    let (ui_new, f_new) = (ui.clone(), f.clone());
    let ui_search = ui.clone();
    let searching = state.searching;
    let head = div()
        .row()
        .items_center()
        .gap(px(tokens::SM))
        .children(super::todo::head_title("note", mandara_i18n::t("Notes"), palette))
        .when(count > 0, |el| el.child(div().text_size(px(text::label())).font_features(crate::fonts::tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(count.to_string())))
        .child(icon_button(ids.search, "search", BUTTON_PX, if searching { palette.primary } else { palette.on_surface_variant }, searching.then_some(palette.primary.with_alpha(NEW_FILL_ALPHA)), {
            let search = f.search.clone();
            move |window, cx| {
                let on = !ui_search.borrow().searching;
                if on {
                    search.update(cx, |s, cx| s.focus(window, cx));
                }
                set_ui(&ui_search, cx, |u| {
                    u.searching = on;
                    if !on {
                        u.query.clear();
                    }
                });
            }
        }))
        .child(icon_button(ids.new, "plus", BUTTON_PX, palette.primary, Some(palette.primary.with_alpha(NEW_FILL_ALPHA)), move |window, cx| {
            if ui_new.borrow().creating || ui_new.borrow().transitioning { return; }
            ui_new.borrow_mut().creating = true;
            let topic = target_topic(cx);
            let pending = productivity(cx).update(cx, |p, cx| p.add_note("", topic, cx));
            let handle = window.window_handle();
            let (ui, fields) = (ui_new.clone(), f_new.clone());
            complete(pending, cx, move |result, cx| {
                ui.borrow_mut().creating = false;
                match result {
                    Ok(id) => { let _ = handle.update(cx, |_, window, cx| open(&ui, &fields, id, true, window, cx)); }
                    Err(error) => set_ui(&ui, cx, |ui| ui.error = Some(error)),
                }
            });
        }));
    let mut blocks: Vec<AnyElement> = vec![head.into_any_element()];
    if let Some(error) = store.read_errors.as_ref().and_then(|errors| errors.first()).map(|error| &error.message) {
        blocks.push(notice(Level::Error, mandara_i18n::tf("Couldn't load: {error}", &[("error", error)])).draw(palette).into_any_element());
    }
    if p.has_note_conflicts() {
        blocks.push(notice(Level::Warning, mandara_i18n::t("This item changed elsewhere. Your text is still here.")).draw(palette).into_any_element());
    }
    if let Some(error) = state.error.as_ref().or(p.notes_error.as_ref()) {
        blocks.push(notice(Level::Error, mandara_i18n::tf("Couldn't save: {error}", &[("error", error)])).draw(palette).into_any_element());
    }
    if searching {
        blocks.push(div().child(f.search.clone()).into_any_element());
    }
    // Topic switcher.
    let mut chips: Vec<AnyElement> = Vec::with_capacity(store.topics.len() + 2);
    chips.push(chip(None, store.count(None), shown.is_none(), palette, ids, ui));
    for t in &store.topics {
        chips.push(chip(Some(t), store.count(Some(t.id)), shown == Some(t.id), palette, ids, ui));
    }
    if state.naming.is_none() {
        let (ui, nf) = (ui.clone(), f.name.clone());
        chips.push(
            div()
                .id(ids.chip_new)
                .child(icon_button((ids.chip_new, 0u64), "plus", chip_h_px(), palette.on_surface_variant, Some(palette.on_surface.with_alpha(CHIP_IDLE_ALPHA)), move |window, cx| {
                    nf.update(cx, |f, cx| {
                        f.set("");
                        f.focus(window, cx);
                    });
                    set_ui(&ui, cx, |u| {
                        u.menu = None;
                        u.naming = Some(Naming::New);
                    });
                }))
                .into_any_element(),
        );
    }
    let strip = ui.borrow().chips.clone();
    blocks.push(strip.with_chevrons(ids.chips, strip.row(ids.chips).items_center().gap(px(chip_gap_px())).children(chips), chip_h_px() + CHIP_STRIP_PAD_PX, palette));
    if state.naming.is_some() {
        blocks.push(div().child(f.name.clone()).into_any_element());
    }
    if let Some(m) = state.menu.and_then(|m| menu(m, store, palette, ids, ui, &f.name)) {
        blocks.push(m);
    }
    let editing = state.editing;
    let query = state.query.trim().to_string();
    drop(state);
    // The open note: rendered, or its editor.
    if let Some(id) = selected {
        let note = store.note(id).expect("checked");
        let (ui_done, ui_del, ui_mode, ui_move) = (ui.clone(), ui.clone(), ui.clone(), ui.clone());
        let f_mode = f.clone();
        let content = if editing {
            div().child(f.editor.clone()).into_any_element()
        } else {
            div()
                .id((ids.view, id))
                .max_h(px(VIEW_MAX_H_PX))
                .overflow_y_scroll()
                .p(px(VIEW_PAD_PX))
                .rounded(px(crate::style::radius(VIEW_RADIUS_PX)))
                .bg(palette.surface_container_high.fade(TILE_ALPHA).hsla())
                .child(rendered(ui, id, &note.text, palette, ids, mono.clone()))
                .into_any_element()
        };
        let tint = store.topic(note.topic).map_or(palette.primary, |t| color_of(palette, &t.color));
        let topic_label = store.topic(note.topic).map(topic_name).unwrap_or_default();
        blocks.push(
            div()
                .flex()
                .flex_col()
                .gap(px(EDITOR_GAP_PX))
                .child(content)
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(EDITOR_GAP_PX))
                        .child(
                            div()
                                .id((ids.move_to, 0u64))
                                .flex_1()
                                .min_w(px(0.0))
                                .row()
                                .items_center()
                                .gap(px(tokens::XS))
                                .cursor_pointer()
                                .text_size(px(text::label()))
                                .text_color(palette.on_surface_variant.hsla())
                                .child(div().size(px(TILE_DOT_PX)).rounded_full().bg(tint.hsla()))
                                .child(div().truncate().child(topic_label))
                                .on_click(move |_, _, cx| set_ui(&ui_move, cx, |u| u.menu = Some(Menu::Note(id)))),
                        )
                        .child(icon_button(ids.mode, if editing { "eye" } else { "pencil" }, BUTTON_PX, palette.on_surface_variant, None, move |window, cx| {
                            let now_editing = ui_mode.borrow().editing;
                            if now_editing {
                                productivity(cx).update(cx, |p, cx| {
                                    if let Err(error) = p.flush_notes(cx) { tracing::warn!("saving notes: {error}"); }
                                });
                                set_ui(&ui_mode, cx, |u| u.editing = false);
                            } else {
                                open(&ui_mode, &f_mode, id, true, window, cx);
                            }
                        }))
                        .child(icon_button(ids.delete, "trash", BUTTON_PX, palette.on_surface_variant, None, move |_, cx| {
                            let pending = productivity(cx).update(cx, |p, cx| p.remove_note(id, cx));
                            let ui = ui_del.clone();
                            complete(pending, cx, move |result, cx| match result {
                                Ok(_) => set_ui(&ui, cx, |ui| ui.selected = None),
                                Err(error) => set_ui(&ui, cx, |ui| ui.error = Some(error)),
                            });
                        }))
                        .child(
                            div()
                                .id(ids.done)
                                .px(px(DONE_PAD_X_PX))
                                .h(px(BUTTON_PX))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .bg(palette.primary.hsla())
                                .text_color(palette.on_primary.hsla())
                                .text_size(px(done_text_px()))
                                .font_weight(FontWeight::MEDIUM)
                                .child(mandara_i18n::t("Done"))
                                .on_click(move |_, _, cx| close(&ui_done, cx)),
                        ),
                )
                .into_any_element(),
        );
    }
    // The list: search hits, or the topic's notes, newest first.
    let listed: Vec<&Arc<Note>> = if query.is_empty() {
        ui.borrow_mut().hits = None;
        store.notes.iter().filter(|n| Some(n.id) != selected && shown.is_none_or(|t| n.topic == t) && !n.text.trim().is_empty()).take(limit).collect()
    } else {
        let hits = ui.borrow_mut().search(&query, store);
        hits.iter().filter(|id| Some(**id) != selected).take(limit).filter_map(|id| store.notes.iter().find(|n| n.id == *id)).collect()
    };
    ui.borrow_mut().lines.retain(|id, _| listed.iter().any(|n| n.id == *id));
    // The ages on the list count on by themselves.
    let now = chrono::Local::now().timestamp();
    ui.borrow_mut().ages = listed.iter().filter_map(|n| ago_lasts(now - n.updated)).min();
    let list: Vec<AnyElement> = listed
        .into_iter()
        .map(|n| {
            let (id, ui, f, ui_menu) = (n.id, ui.clone(), f.clone(), ui.clone());
            let (title, preview) = ui.borrow_mut().lines(n);
            // Arabic (RTL) notes read from the right whatever the UI language.
            let rtl = crate::bidi::text_is_rtl(&title);
            let tint = store.topic(n.topic).map_or(palette.primary, |t| color_of(palette, &t.color));
            let drag = DragNote { id, title: title.clone(), bg: palette.primary, fg: palette.on_primary };
            div()
                .id((ids.note, id))
                .px(px(TILE_PAD_X_PX))
                .py(px(TILE_PAD_Y_PX))
                .rounded(px(crate::style::radius(TILE_RADIUS_PX)))
                .bg(palette.surface_container_high.fade(TILE_ALPHA).hsla())
                .hover(|s| s.bg(palette.surface_container_high.hsla()))
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(TILE_TEXT_GAP_PX))
                .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                    cx.stop_propagation();
                    set_ui(&ui_menu, cx, |u| u.menu = Some(Menu::Note(id)));
                })
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(tokens::SM))
                        .when(shown.is_none(), |el| el.child(div().size(px(TILE_DOT_PX)).flex_none().rounded_full().bg(tint.hsla())))
                        .child(div().flex_1().min_w(px(0.0)).truncate().font_weight(FontWeight::MEDIUM).text_size(px(text::body())).when(rtl, |el| el.text_right()).when(!rtl, |el| el.text_left()).child(title))
                        .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(ago(n.updated))),
                )
                .when(!preview.is_empty(), |el| el.child(div().truncate().text_size(px(text::body_s())).when(rtl, |el| el.text_right()).when(!rtl, |el| el.text_left()).text_color(palette.on_surface_variant.hsla()).child(preview)))
                .on_click(move |_, window, cx| {
                    let cfg = crate::state::config(cx).read(cx).snapshot();
                    let preview = cfg.plugins.setting(ID, PREVIEW_KEY, DEFAULT_PREVIEW);
                    open(&ui, &f, id, !preview, window, cx);
                })
                .into_any_element()
        })
        .collect();
    if list.is_empty() && selected.is_none() {
        let msg = if query.is_empty() { mandara_i18n::t("No notes yet. Press + to jot something down.").to_string() } else { mandara_i18n::tf("No note matches “{query}”", &[("query", &query)]) };
        blocks.push(if crate::m3::on() && reveal_cx.is_some() {
            super::panel_fx::empty_state("note", mandara_i18n::t("Notes"), msg, M3_EMPTY_H_PX, palette).into_any_element()
        } else {
            div().py(px(LIST_GAP_PX)).text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()).child(msg).into_any_element()
        });
    } else if !list.is_empty() {
        blocks.push(div().flex().flex_col().gap(px(LIST_GAP_PX)).children(list).into_any_element());
    }
    div()
        .flex()
        .flex_col()
        .gap(px(block_gap_px()))
        .children(blocks.into_iter().enumerate().map(|(i, b)| match reveal_cx {
            Some(r) => reveal(r, i, b),
            None => b,
        }))
        .into_any_element()
}

/// One surface (card or panel). A sidebar card's build (`drafts`: its
/// context) comes back as it was across the sidebar's close.
fn surface(limit: usize, ids: &'static Ids, in_card: bool, reveal_cx: Option<PanelCx>, drafts: Option<PanelCx>, fitted: Option<Rc<Cell<gpui::Size<gpui::Pixels>>>>, window: &mut Window, cx: &mut App) -> gpui::AnyView {
    let ui: Ui = Rc::default();
    let f = fields(&ui, cx);
    let kept = drafts.map(|card| (card, ui.clone(), f.clone()));
    let view = model_view(
        None,
        move |palette, window, cx| {
            if let Some(cell) = &fitted {
                super::extras::fit(cell, panel_w_px(), panel_h_px());
            }
            let mono = crate::fonts::fonts(cx).mono;
            let p = productivity(cx).read(cx);
            let b = body(p, &ui, &f, palette, limit, ids, reveal_cx.as_ref(), mono);
            if let Some(lasts) = ui.borrow_mut().ages.take() {
                redraw_in(lasts + EXPIRY_MARGIN, window, cx);
            }
            if in_card { card(palette).child(b).into_any_element() } else { div().size_full().p(px(tokens::LG)).child(b).into_any_element() }
        },
        window,
        cx,
    );
    follow(&view, &productivity(cx), cx);
    if let Some((card, ui, f)) = kept {
        keep_drafts(&view, card, ui, f, cx);
    }
    view
}

fn note_id(a: &mandara_plugins::Args, i: usize) -> Result<u64, String> {
    a.str(i)?.parse::<u64>().map_err(|_| "id must be a number".to_string())
}

fn topic_arg(store: &NotesSnapshot, key: &str) -> Result<u64, String> {
    store.find_topic(key).ok_or_else(|| mandara_i18n::t("No such topic (use its name or id; see `notes topics`)").to_string())
}

fn note_json(store: &NotesSnapshot, id: u64, full: bool) -> serde_json::Value {
    let Some(n) = store.note(id) else { return serde_json::Value::Null };
    let topic = store.topic(n.topic);
    let mut v = json!({
        "id": n.id, "title": n.title(), "topic": n.topic, "topic_name": topic.map(|t| t.name.clone()),
        "file": n.path.as_ref().map(|p| store.root.join(p)), "updated": n.updated,
    });
    if full {
        v["text"] = json!(n.text);
    }
    v
}

fn topic_json(store: &NotesSnapshot, t: &Topic) -> serde_json::Value {
    json!({ "id": t.id, "name": t.name, "color": t.color, "icon": t.icon, "folder": store.root.join(&t.dir), "notes": store.count(Some(t.id)) })
}

fn edit(cx: &mut App, f: impl FnOnce(&mut NoteStore) -> anyhow::Result<serde_json::Value> + Send + 'static) -> Result<Output, String> {
    let pending = productivity(cx).update(cx, |p, cx| p.edit_notes(cx, f))?;
    Ok(command_reply(pending, Ok))
}

fn command_reply<T: Send + 'static>(
    pending: async_channel::Receiver<crate::productivity::NoteReply<T>>,
    value: impl FnOnce(T) -> Result<serde_json::Value, String> + Send + 'static,
) -> Output {
    let (reply, result) = async_channel::bounded(1);
    mandara_services::runtime::spawn("notes-command", async move {
        let result = match pending.recv().await {
            Ok(done) => done.result().and_then(value).map(|value| value.to_string()),
            Err(error) => Err(error.to_string()),
        };
        let _ = reply.send(result).await;
    });
    Output::Pending(result)
}

fn complete<T: Send + 'static>(
    pending: Result<async_channel::Receiver<crate::productivity::NoteReply<T>>, String>,
    cx: &mut App,
    done: impl FnOnce(Result<T, String>, &mut App) + 'static,
) {
    match pending {
        Err(error) => done(Err(error), cx),
        Ok(pending) => cx.spawn(async move |cx| {
            let result = match pending.recv().await { Ok(reply) => reply.result(), Err(error) => Err(error.to_string()) };
            cx.update(|cx| done(result, cx));
        }).detach(),
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, mandara_i18n::tk("Notes"), mandara_i18n::tk("Markdown notes in topics, saved as .md files"), Some(Zone::Right)).opt_in(), |window, cx, panel_cx| {
        let bar = model_view(None, |palette, _, _| div().flex().items_center().child(icon("note", crate::style::bar_icon(BAR_ICON_PX), palette.on_surface)).into_any_element(), window, cx);
        let cell = Rc::new(Cell::new(size(px(panel_w_px()), px(panel_h_px()))));
        let panel = surface(PANEL_NOTES, &PANEL_IDS, false, Some(panel_cx.clone()), None, Some(cell.clone()), window, cx);
        let sidebar = surface(CARD_NOTES, &CARD_IDS, true, None, panel_cx.is_card().then(|| panel_cx.clone()), None, window, cx);
        PluginInstance {
            bar: Some(bar),
            panel: Some(PanelSpec { view: panel, size: cell }),
            sidebar: Some(sidebar),
            ..PluginInstance::empty()
        }
    });
    // Notes live in the productivity model; the card's parsed-note cache
    // and fields are its own, and where it stood is kept as a draft.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    r.command(
        ID,
        CommandSpec::new("notes list", mandara_i18n::tk("Notes (every topic, or one), most recently edited first"), |a, cx| {
            let p = productivity(cx).read(cx);
            let topic = match a.get(0) {
                Some(_) => Some(topic_arg(&p.notes, &a.rest(0))?),
                None => None,
            };
            Ok(json!(p.notes.notes.iter().filter(|n| topic.is_none_or(|t| n.topic == t) && !n.text.trim().is_empty()).map(|n| note_json(&p.notes, n.id, false)).collect::<Vec<_>>()))
        })
        .arg(ArgSpec::optional("topic", ArgKind::String, mandara_i18n::tk("topic name or id (default: every topic)"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes add", mandara_i18n::tk("Create a note (Markdown); a leading #Topic files it there (made if missing)"), |a, cx| {
            let text = a.rest(0);
            if crate::todo_lists::parse_quick_add(&text).1.is_empty() {
                return Err("note text is empty".into());
            }
            let topic = target_topic(cx);
            edit(cx, move |store| {
                let (tag, body) = crate::todo_lists::parse_quick_add(&text);
                let topic = match tag { Some(tag) => match store.find_topic(tag) { Some(id) => id, None => store.add_topic(tag, None, None)? }, None => topic };
                let id = store.create(topic, body)?;
                Ok(note_json(store, id, false))
            })
        })
        .arg(ArgSpec::required("text", ArgKind::String, mandara_i18n::tk("note text (rest of the line), optionally starting with #Topic")))
        .example("notes add Buy saffron for Friday")
        .example("notes add #Recipes Koshary for six"),
    );
    r.command(
        ID,
        CommandSpec::new("notes show", mandara_i18n::tk("One note's full Markdown text"), |a, cx| {
            let id = note_id(a, 0)?;
            let p = productivity(cx).read(cx);
            p.notes.note(id).map(|_| note_json(&p.notes, id, true)).ok_or(format!("no note {id}"))
        })
        .arg(ArgSpec::required("id", ArgKind::Integer, mandara_i18n::tk("note id from `notes list`"))),
    );
    r.command(
        ID,
        CommandSpec::new("notes search", mandara_i18n::tk("Fuzzy search over every note's title and text"), |a, cx| {
            let q = a.rest(0);
            let p = productivity(cx).read(cx);
            Ok(json!(p.notes.search(&q).into_iter().map(|id| note_json(&p.notes, id, false)).collect::<Vec<_>>()))
        })
        .arg(ArgSpec::required("query", ArgKind::String, mandara_i18n::tk("search text (rest of the line)")))
        .example("notes search koshary"),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes append", mandara_i18n::tk("Append a line to a note"), |a, cx| {
            let id = note_id(a, 0)?;
            let line = a.rest(1);
            edit(cx, move |store| {
                let current = &store.note(id).ok_or_else(|| anyhow::anyhow!("no note {id}"))?.text;
                let text = if current.is_empty() { line } else { format!("{current}\n{line}") };
                store.write(id, &text)?;
                Ok(json!({ "id": id }))
            })
        })
        .arg(ArgSpec::required("id", ArgKind::Integer, mandara_i18n::tk("note id")))
        .arg(ArgSpec::required("text", ArgKind::String, mandara_i18n::tk("line to append"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes move", mandara_i18n::tk("Move a note (its file) to another topic"), |a, cx| {
            let id = note_id(a, 0)?;
            let topic = topic_arg(&productivity(cx).read(cx).notes, &a.rest(1))?;
            edit(cx, move |s| s.move_note(id, topic).map(|_| json!({ "id": id, "topic": topic })))
        })
        .arg(ArgSpec::required("id", ArgKind::Integer, mandara_i18n::tk("note id")))
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name or id")))
        .example("notes move 7 Recipes"),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes delete", mandara_i18n::tk("Delete a note (and its file)"), |a, cx| {
            let id = note_id(a, 0)?;
            let pending = productivity(cx).update(cx, |p, cx| p.remove_note(id, cx))?;
            Ok(command_reply(pending, move |removed| {
                removed.then_some(json!({ "deleted": id })).ok_or_else(|| format!("no note {id}"))
            }))
        })
        .arg(ArgSpec::required("id", ArgKind::Integer, mandara_i18n::tk("note id"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes export", mandara_i18n::tk("Copy a topic's notes (or all) into a folder as .md files"), |a, cx| {
            let p = productivity(cx).read(cx);
            let key = a.str(0)?;
            let topic = if key.eq_ignore_ascii_case("all") { None } else { Some(topic_arg(&p.notes, key)?) };
            let dir: PathBuf = mandara_config::paths::expand_tilde(&a.rest(1));
            edit(cx, move |store| {
                let count = store.export(topic, &dir)?;
                Ok(json!({ "exported": count, "folder": dir }))
            })
        })
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name or id, or all")))
        .arg(ArgSpec::required("dir", ArgKind::String, mandara_i18n::tk("folder to write into (made if missing)")))
        .example("notes export Recipes ~/Documents/recipes"),
    );
    r.command(
        ID,
        CommandSpec::new("notes topics", mandara_i18n::tk("Topics in order, with their folders and note counts"), |_, cx| {
            let p = productivity(cx).read(cx);
            Ok(json!({ "root": p.notes.root, "topics": p.notes.topics.iter().map(|t| topic_json(&p.notes, t)).collect::<Vec<_>>(), "showing": p.notes_topic }))
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes topics add", mandara_i18n::tk("Make a topic (a folder; --color tone|hue:<deg>, --icon name)"), |a, cx| {
            let (words, color) = crate::sidebar_tabs::take_flag(&a.0, "--color");
            let (words, icon) = crate::sidebar_tabs::take_flag(&words, "--icon");
            let name = words.join(" ");
            edit(cx, move |s| {
                let id = s.add_topic(&name, color.as_deref(), icon.as_deref())?;
                Ok(topic_json(s, s.topic(id).expect("added")))
            })
        })
        .arg(ArgSpec::required("name", ArgKind::String, mandara_i18n::tk("topic name (rest of the line)")))
        .example("notes topics add Recipes --color warning"),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes topics rename", mandara_i18n::tk("Rename a topic (and its folder)"), |a, cx| {
            let t = topic_arg(&productivity(cx).read(cx).notes, a.str(0)?)?;
            let name = a.rest(1);
            edit(cx, move |s| s.rename_topic(t, &name).map(|_| json!({ "id": t, "name": name.trim() })))
        })
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name (one word) or id")))
        .arg(ArgSpec::required("name", ArgKind::String, mandara_i18n::tk("new name (rest of the line)"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes topics color", mandara_i18n::tk("Recolour a topic"), |a, cx| {
            let t = topic_arg(&productivity(cx).read(cx).notes, a.str(0)?)?;
            let color = a.str(1)?.to_string();
            edit(cx, move |s| s.recolor_topic(t, &color).map(|_| json!({ "id": t, "color": color })))
        })
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name (one word) or id")))
        .arg(ArgSpec::required("color", ArgKind::String, mandara_i18n::tk("primary, secondary, tertiary, success, warning, urgent or hue:<0-359>"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes topics move", mandara_i18n::tk("Move a topic to a 1-based position"), |a, cx| {
            let t = topic_arg(&productivity(cx).read(cx).notes, a.str(0)?)?;
            let to = usize::try_from(a.int(1)?.max(1) - 1).unwrap_or(0);
            edit(cx, move |s| s.move_topic(t, to).map(|at| json!({ "id": t, "position": at + 1 })))
        })
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name (one word) or id")))
        .arg(ArgSpec::required("position", ArgKind::Integer, mandara_i18n::tk("1 = first"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("notes topics remove", mandara_i18n::tk("Delete a topic; its notes move to the default topic unless `delete` is given"), |a, cx| {
            let t = topic_arg(&productivity(cx).read(cx).notes, a.str(0)?)?;
            let how = if a.get(1) == Some("delete") { OnDelete::DeleteTasks } else { OnDelete::MoveToInbox };
            edit(cx, move |s| s.remove_topic(t, how).map(|n| json!({ "removed": t, "notes": n, "notes_deleted": how == OnDelete::DeleteTasks })))
        })
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name (one word) or id")))
        .arg(ArgSpec::optional("notes", ArgKind::Enum, mandara_i18n::tk("what happens to its notes")).choices(&["move", "delete"])),
    );
    r.command(
        ID,
        CommandSpec::new("notes topics show", mandara_i18n::tk("Show one topic (or all) in the card and panel"), |a, cx| {
            let key = a.rest(0);
            let topic = if key.trim().eq_ignore_ascii_case("all") { None } else { Some(topic_arg(&productivity(cx).read(cx).notes, &key)?) };
            productivity(cx).update(cx, |p, cx| p.set_notes_topic(topic, cx));
            Ok(json!({ "showing": topic }))
        })
        .arg(ArgSpec::required("topic", ArgKind::String, mandara_i18n::tk("topic name or id, or all"))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(root: &str) -> NotesSnapshot {
        let mut s = NotesSnapshot::empty(PathBuf::from(root));
        s.topics.push(Topic { id: 5, name: "Work".into(), ..Topic::default() });
        s.notes.push(Arc::new(Note { id: 9, topic: 5, path: None, text: "# Plan\nhalf-written".into(), updated: 0 }));
        s
    }

    fn typed(text: &str) -> Option<TextDraft> {
        TextDraft::new(text.to_owned(), text.len(), true)
    }

    #[test]
    fn a_card_showing_nothing_keeps_no_draft() {
        assert_eq!(NotesDraft::new(1, None, false, None, None, None), None);
        assert_eq!(NotesDraft::new(1, None, false, typed("stale"), None, None), None, "a closed search's text is no draft");
    }

    #[test]
    fn the_open_note_search_and_topic_name_come_back() {
        let s = store("/notes");
        let note = OpenNote { id: 9, editing: true, caret: 7 };
        let d = NotesDraft::new(root_key(&s.root), Some(note), true, typed("plan"), Some(Naming::Rename(5)), typed("Wo")).unwrap().applicable(&s);
        assert_eq!(d.note, Some(note), "the note, its editor and caret");
        assert!(d.searching);
        assert_eq!(d.query.as_ref().map(TextDraft::text), Some("plan"));
        assert_eq!(d.naming.as_ref().map(|(n, t)| (*n, t.text())), Some((Naming::Rename(5), "Wo")));
    }

    #[test]
    fn another_folder_or_a_removed_note_is_left_out() {
        let s = store("/notes");
        let note = OpenNote { id: 9, editing: false, caret: 0 };
        let other = NotesDraft::new(root_key(std::path::Path::new("/elsewhere")), Some(note), false, None, Some(Naming::Rename(5)), typed("Wo")).unwrap().applicable(&s);
        assert_eq!((other.note, other.naming), (None, None), "ids belong to their folder");
        let new_topic = NotesDraft::new(root_key(std::path::Path::new("/elsewhere")), None, false, None, Some(Naming::New), typed("Ideas")).unwrap().applicable(&s);
        assert_eq!(new_topic.naming.map(|(n, _)| n), Some(Naming::New), "a new topic's name fits any folder");
        let gone = NotesDraft::new(root_key(&s.root), Some(OpenNote { id: 404, ..note }), false, None, Some(Naming::Rename(404)), typed("x")).unwrap().applicable(&s);
        assert_eq!((gone.note, gone.naming), (None, None));
    }

    #[test]
    fn titles_and_searches_are_read_again_only_after_an_edit() {
        let mut s = store("/notes");
        let mut ui = NotesUi::default();
        assert_eq!(ui.lines(&s.notes[0]), ("Plan".into(), "half-written".into()));
        let found = ui.search("plan", &s);
        assert_eq!(&found[..], [9]);
        assert!(Rc::ptr_eq(&found, &ui.search("plan", &s)), "nothing changed");
        assert!(!Rc::ptr_eq(&found, &ui.search("half", &s)), "another query");
        s.notes[0] = Arc::new(Note { id: 9, topic: 5, path: None, text: "# Trip\npacked".into(), updated: 1 });
        assert_eq!(ui.lines(&s.notes[0]), ("Trip".into(), "packed".into()));
        assert!(ui.search("half", &s).is_empty(), "the note no longer says it");
    }

    #[test]
    fn an_age_lasts_until_its_next_step() {
        let secs = |s| Some(Duration::from_secs(s));
        assert_eq!(ago_lasts(-5), secs(65));
        assert_eq!(ago_lasts(10), secs(50));
        assert_eq!(ago_lasts(61), secs(59));
        assert_eq!(ago_lasts(2 * SECS_PER_HOUR + 60), secs(59 * 60));
        assert_eq!(ago_lasts(SECS_PER_DAY), None);
    }

    #[test]
    fn a_typical_draft_is_small() {
        // The note's text is the model's: the draft holds only where it stood.
        let slot = std::mem::size_of::<(Box<str>, NotesDraft)>();
        #[cfg(target_pointer_width = "64")]
        assert_eq!(slot, 112);
        assert!(slot <= 112, "{slot} bytes");
    }
}
