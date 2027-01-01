//! A small text field (focus, caret, selection, clipboard, Enter/blur to
//! commit), shared by Studio and the shell's plugins. Multi-line fields
//! insert newlines on Enter and commit on Ctrl+Enter, Escape or blur.
//!
//! Editing keys: ←/→ (Ctrl: by word), Home/End (Ctrl: whole text), ↑/↓ in
//! multi-line fields, Shift with any of them to select, Ctrl+A, Ctrl+C /
//! Ctrl+X / Ctrl+V, Backspace / Delete (Ctrl: a word). Click places the
//! caret, Shift+click extends, drag selects, double-click selects a word.
//! Masked (password) fields never copy or cut to the clipboard.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, StatefulInteractiveElement as _, Styled, UTF16Selection, Window, canvas, div, fill,
    point, prelude::FluentBuilder as _, px, size,
};
use mandara_core::ToGpui;

use crate::bidi::Bidi as _;
use crate::components::glass::Lit as _;

use crate::bidi::ParagraphLayout;

/// Drawn per character of a masked field.
const BULLET: char = '•';
/// Caret bar width and selection highlight opacity.
const CARET_W_PX: f32 = 1.5;
/// The least a field shrinks to, unless [`TextField::set_min_width`] says less.
const MIN_W_PX: f32 = 160.0;
const SELECTION_ALPHA: f32 = 0.3;
/// Side padding of a field drawn in a non-classic input design (the
/// classic field's own).
fn designed_pad_x_px() -> f32 {
    crate::m3::or(12.0, 16.0)
}
/// Where a field's text starts, from its side.
pub fn pad_x_px() -> f32 {
    match crate::style::input_design() {
        crate::components::InputDesign::Classic => CLASSIC_PAD_X_PX,
        _ => designed_pad_x_px(),
    }
}
/// The classic field's side padding.
const CLASSIC_PAD_X_PX: f32 = 12.0;
/// A single-line field's height, unless [`TextField::height`] says more.
fn field_h_px() -> f32 {
    crate::m3::or(32.0, 44.0)
}
/// A multi-line field: its line height, and the space above and below.
pub const LINE_PX: f32 = 19.0;
const MULTILINE_PAD_PX: f32 = 8.0;
/// The classic field's corner (before the corner scale).
const CLASSIC_RADIUS_PX: f32 = 10.0;
/// A search field ([`TextField::search`]): its magnifier, the button that
/// empties it, and the room after that button.
fn search_icon_px() -> f32 {
    crate::m3::or(14.0, 20.0)
}
fn search_clear_px() -> f32 {
    crate::m3::or(24.0, 32.0)
}
const SEARCH_PAD_END_PX: f32 = 4.0;

pub type OnCommit = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Enter in a multi-line field that submits ([`TextField::submits_on_enter`]).
pub type OnSubmit = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct TextField {
    pub value: String,
    /// Caret byte offset into `value`, and the other end of the selection.
    caret: usize,
    anchor: Option<usize>,
    /// Active IME composition (preedit) byte range into `value`, if any.
    marked_range: Option<Range<usize>>,
    /// The text's rows from the last frame (caret, clicks, selection).
    layout: ParagraphLayout,
    /// Set when focus, caret, or value changes so the next paint refreshes
    /// Wayland IME cursor-rectangle coordinates from the updated layout.
    ime_bounds_dirty: Rc<Cell<bool>>,
    /// A drag selection is in progress.
    dragging: bool,
    placeholder: String,
    /// The hint as shown, and the language it is in.
    hint: Option<(mandara_i18n::Lang, gpui::SharedString)>,
    focus: FocusHandle,
    on_commit: OnCommit,
    /// Commit on every keystroke (search boxes) instead of Enter/blur.
    live: bool,
    multiline: bool,
    /// Multi-line, but Enter submits and Shift+Enter breaks the line.
    on_submit: Option<OnSubmit>,
    /// Empty the field after each Enter commit ("Add a task…" inputs).
    clear_on_commit: bool,
    /// Password entry: shows dots, never the text.
    masked: bool,
    /// Markdown editing keys (lists continue on Enter, Ctrl+B/I/K,
    /// Ctrl+Shift+8, Tab / Shift+Tab nest list items).
    markdown: bool,
    /// Editor font family and size (`None`: the surface's).
    font: Option<gpui::SharedString>,
    font_px: Option<f32>,
    min_w_px: f32,
    dirty: bool,
    /// Some editors own outside-click save/cancel at the parent surface.
    commit_on_click_out: bool,
    /// Sits inside a search box that draws the field's design around it
    /// ([`crate::components::inputs`]).
    embedded: bool,
    in_card: bool,
    /// Draws only its text (a toolbar draws the box): [`Self::bare`].
    bare: bool,
    /// Opens with a magnifier and ends with a button that empties it.
    search: bool,
    /// Set by [`Self::height`]; else the design language's own, so a field
    /// that is there when it changes follows it.
    height_px: Option<f32>,
    /// Draws every design whatever `style.input_design` says (Studio's
    /// previews).
    design: Option<crate::components::InputDesign>,
    /// Whether the field was focused when it last drew (its search box's
    /// frame follows it).
    shown_focus: bool,
    max_bytes: Option<usize>,
    /// Typing stops at this many characters.
    max_chars: Option<usize>,
    /// The text was refused: drawn in the error colour.
    invalid: bool,
    /// Rows a multi-line field shows: at least, and at most before it
    /// scrolls (`None`: a minimum height, and as tall as its text).
    rows: Option<(u8, u8)>,
    scroll: gpui::ScrollHandle,
}

/// The part of `text` a field of `value` has room for when it replaces
/// `replaced` and holds at most `max` characters.
fn fit_chars<'a>(text: &'a str, value: &str, replaced: Option<Range<usize>>, max: Option<usize>) -> &'a str {
    let Some(max) = max else { return text };
    let gone = replaced.and_then(|r| value.get(r)).map_or(0, |s| s.chars().count());
    let room = max.saturating_sub(value.chars().count() - gone);
    text.char_indices().nth(room).map_or(text, |(end, _)| &text[..end])
}

impl TextField {
    pub fn new(
        value: String,
        placeholder: impl Into<String>,
        live: bool,
        on_commit: OnCommit,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            caret: value.len(),
            value,
            anchor: None,
            marked_range: None,
            layout: ParagraphLayout::default(),
            ime_bounds_dirty: Rc::new(Cell::new(false)),
            dragging: false,
            // Keep the English key so the placeholder follows live
            // language switches (callers usually pass `t("…")`).
            placeholder: mandara_i18n::untranslate(&placeholder.into()),
            hint: None,
            focus: cx.focus_handle(),
            on_commit,
            live,
            multiline: false,
            on_submit: None,
            clear_on_commit: false,
            masked: false,
            markdown: false,
            font: None,
            font_px: None,
            min_w_px: MIN_W_PX,
            dirty: false,
            commit_on_click_out: true,
            embedded: false,
            in_card: false,
            bare: false,
            search: false,
            height_px: None,
            design: None,
            shown_focus: false,
            max_bytes: None,
            max_chars: None,
            invalid: false,
            rows: None,
            scroll: gpui::ScrollHandle::new(),
        }
    }

    /// Marks the field as sitting in a search box (see [`Self::embedded`])
    /// and returns whether it was focused when it last drew.
    pub fn embed_in_box(&mut self) -> bool {
        self.embedded = true;
        self.shown_focus
    }

    /// The hint that floats into the outlined design's edge once the field
    /// is focused or holds text (single-line fields with a hint): the box
    /// around an embedded field draws it.
    pub fn floating_label(&self) -> Option<gpui::SharedString> {
        let design = self.drawn_design();
        self.label_in(design, self.shown_focus)
    }

    fn label_in(&self, design: crate::components::InputDesign, focused: bool) -> Option<gpui::SharedString> {
        (design == crate::components::InputDesign::Outlined && !self.multiline && !self.placeholder.is_empty() && (focused || !self.value.is_empty()))
            .then(|| gpui::SharedString::from(mandara_i18n::tr(&self.placeholder)))
    }

    /// The field sits inside a search box ([`crate::plugins::extras::search_box`]):
    /// the box draws the field's shape and its focus edge, and the field
    /// itself draws only its text.
    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    /// Draws only the text, never a box, in every design: the field sits in
    /// a toolbar or search bar that draws the shape around it.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// The field lies in a card of its own: the card is the field, so nothing
    /// but the text is drawn in it.
    pub fn in_card(mut self) -> Self {
        self.in_card = true;
        self
    }

    /// A search field that stands on its own: a magnifier before the text, a
    /// button that empties it after, in the shape every field has.
    pub fn search(mut self) -> Self {
        self.search = true;
        self
    }

    /// The height of a single-line field.
    pub fn height(mut self, height: f32) -> Self {
        self.height_px = Some(height);
        self
    }

    /// Empties a search field and says so, leaving the keyboard in it.
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set("");
        self.commit(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Its own design, else the chosen one for fields, or for search boxes.
    fn drawn_design(&self) -> crate::components::InputDesign {
        self.design.unwrap_or_else(|| if self.search { crate::components::inputs::search_design() } else { crate::style::input_design() })
    }

    /// Draws the field in `design` instead of `style.input_design`.
    pub fn design(mut self, design: crate::components::InputDesign) -> Self {
        self.design = Some(design);
        self
    }

    /// Markdown editing keys (see [`crate::markdown`]'s helpers).
    pub fn markdown(mut self) -> Self {
        self.markdown = true;
        self
    }

    /// Sets the editor's font family and size.
    pub fn set_font(&mut self, family: Option<gpui::SharedString>, size: Option<f32>) {
        self.font = family;
        self.font_px = size;
    }

    /// The least width of a field that holds a character or two (a prefix, a
    /// short label), so it fits the slot it sits in.
    pub fn set_min_width(&mut self, width: f32) {
        self.min_w_px = width;
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// In a multi-line field, Enter calls `submit` (after committing the
    /// text) and Shift+Enter starts a new line.
    pub fn submits_on_enter(mut self, submit: OnSubmit) -> Self {
        self.on_submit = Some(submit);
        self
    }

    /// Draws the field as refused (its edge and label in the error colour).
    pub fn set_invalid(&mut self, invalid: bool) {
        self.invalid = invalid;
    }

    /// Stops typing at `max` characters (text already there is kept).
    pub fn set_max_chars(&mut self, max: Option<usize>) {
        self.max_chars = max;
    }

    /// Several lines, from `rows.0` to `rows.1` of them before the text
    /// scrolls, with Enter submitting when `submit` is given; or one line.
    pub fn set_rows(&mut self, rows: Option<(u8, u8)>, submit: Option<OnSubmit>) {
        self.multiline = rows.is_some();
        self.rows = rows;
        self.on_submit = submit;
    }

    fn selected_range(&self) -> Option<Range<usize>> {
        let anchor = self.anchor?;
        (anchor != self.caret).then(|| anchor.min(self.caret)..anchor.max(self.caret))
    }

    /// Bound an editor before copying pasted text into its retained buffer.
    pub fn max_bytes(mut self, limit: usize) -> Self {
        self.max_bytes = Some(limit);
        self.value.truncate(floor_boundary(&self.value, limit));
        self.value.shrink_to(limit);
        self.caret = self.caret.min(self.value.len());
        self.marked_range = crate::ime::clamp_marked_range(&self.value, self.marked_range);
        self
    }

    /// Leave outside-click save/cancel decisions to the parent surface.
    pub fn parent_commits(mut self) -> Self {
        self.commit_on_click_out = false;
        self
    }

    /// Tab reaches the field, in a form that walks its own controls.
    pub fn tab_stop(mut self) -> Self {
        self.focus = self.focus.tab_index(0).tab_stop(true);
        self
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Shows `•` per character instead of the text (passwords).
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn clear_on_commit(mut self) -> Self {
        self.clear_on_commit = true;
        self
    }

    /// Replaces the value unless the user is editing or composing via IME.
    pub fn sync(&mut self, value: &str) {
        if !self.dirty && self.marked_range.is_none() && self.value != value {
            self.set(value);
        }
    }

    /// Changes the hint shown while empty (a plugin's field can change it
    /// between renders); kept as given, already translated.
    pub fn set_placeholder(&mut self, placeholder: &str) {
        if self.placeholder != placeholder {
            self.placeholder.clear();
            self.placeholder.push_str(placeholder);
            self.hint = None;
        }
    }

    /// Replaces the value unconditionally (e.g. switching the edited note).
    pub fn set(&mut self, value: &str) {
        let end = self
            .max_bytes
            .map_or(value.len(), |limit| floor_boundary(value, limit));
        self.value = value[..end].to_string();
        self.caret = self.value.len();
        self.anchor = None;
        self.marked_range = None;
        self.ime_bounds_dirty.set(true);
        self.dirty = false;
    }

    /// The caret's byte offset into [`Self::value`].
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Moves the caret to byte `caret` (clamped to the text and a
    /// character boundary), clearing the selection.
    pub fn set_caret(&mut self, caret: usize) {
        self.caret = floor_boundary(&self.value, caret);
        self.anchor = None;
        self.marked_range = None;
        self.ime_bounds_dirty.set(true);
    }

    /// Whether the text was edited since it was last committed or set.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Puts back text typed earlier (a kept draft, [`crate::card_drafts`])
    /// with its caret, and whether it was still uncommitted, so Enter,
    /// Escape and a click outside act on it as they would have.
    pub fn restore(&mut self, mut value: String, caret: usize, dirty: bool) {
        if let Some(limit) = self.max_bytes {
            value.truncate(floor_boundary(&value, limit));
            value.shrink_to(limit);
        }
        self.value = value;
        self.set_caret(caret);
        self.dirty = dirty;
    }

    /// The caret / selection over the current value (clamped: callers may
    /// replace `value` directly).
    fn edit(&mut self) -> Edit {
        let mut e = Edit {
            text: std::mem::take(&mut self.value),
            caret: self.caret,
            anchor: self.anchor,
        };
        e.clamp();
        e
    }

    fn store(&mut self, e: Edit) {
        self.value = e.text;
        self.caret = e.caret;
        self.anchor = e.anchor;
    }

    /// Selects the whole text, so typing replaces it (renaming something).
    pub fn select_all(&mut self) {
        self.set_caret(self.value.len());
        self.anchor = (!self.value.is_empty()).then_some(0);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dirty = false;
        (self.on_commit)(self.value.clone(), window, cx);
    }

    fn edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dirty = true;
        if self.live {
            self.commit(window, cx);
        }
    }
}

/// Scrolls so that `caret` (as painted) is in sight; whether it moved.
fn reveal(scroll: &gpui::ScrollHandle, caret: Bounds<Pixels>) -> bool {
    let view = scroll.bounds();
    let by = if caret.top() < view.top() {
        view.top() - caret.top()
    } else if caret.bottom() > view.bottom() {
        view.bottom() - caret.bottom()
    } else {
        return false;
    };
    let at = scroll.offset();
    scroll.set_offset(point(at.x, (at.y + by).min(px(0.0))));
    true
}

/// Whether Enter submits: only in a submitting field, and never with Shift
/// (which breaks the line there).
fn submits_on(submitting: bool, shift: bool) -> bool {
    submitting && !shift
}

/// Removes the last word (and any whitespace after it), like Ctrl+Backspace.
pub fn delete_word(s: &mut String) {
    let trimmed = s.trim_end().len();
    s.truncate(trimmed);
    let cut = s
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    s.truncate(cut);
}

/// A text with a caret and an optional selection anchor (byte offsets on
/// char boundaries). Pure editing logic, separate from GPUI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    pub caret: usize,
    pub anchor: Option<usize>,
}

pub(crate) fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

impl Edit {
    pub fn new(text: &str, caret: usize) -> Self {
        let mut e = Edit {
            text: text.to_string(),
            caret,
            anchor: None,
        };
        e.clamp();
        e
    }

    fn clamp(&mut self) {
        self.caret = floor_boundary(&self.text, self.caret);
        self.anchor = self
            .anchor
            .map(|a| floor_boundary(&self.text, a))
            .filter(|a| *a != self.caret);
    }

    /// The selected byte range, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        self.anchor
            .filter(|a| *a != self.caret)
            .map(|a| a.min(self.caret)..a.max(self.caret))
    }

    pub fn selected(&self) -> Option<&str> {
        self.selection().map(|r| &self.text[r])
    }

    fn prev(&self, i: usize) -> usize {
        self.text[..i]
            .char_indices()
            .next_back()
            .map_or(0, |(p, _)| p)
    }

    fn next(&self, i: usize) -> usize {
        self.text[i..]
            .chars()
            .next()
            .map_or(i, |c| i + c.len_utf8())
    }

    /// Start of the word before `i` (skipping whitespace first).
    fn word_left(&self, i: usize) -> usize {
        let before = &self.text[..i];
        let trimmed = before.trim_end().len();
        before[..trimmed]
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(p, c)| p + c.len_utf8())
    }

    /// End of the word after `i` (skipping whitespace first).
    fn word_right(&self, i: usize) -> usize {
        let after = &self.text[i..];
        let lead = after.len() - after.trim_start().len();
        after[lead..]
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(self.text.len(), |(p, _)| i + lead + p)
    }

    fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |p| p + 1)
    }

    fn line_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |p| i + p)
    }

    /// Moves the caret to `to`, extending the selection or dropping it.
    pub fn move_to(&mut self, to: usize, extend: bool) {
        let to = floor_boundary(&self.text, to);
        if extend {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = to;
        self.clamp();
    }

    /// One step backwards (a char or a word); without `extend` a selection
    /// collapses to its start.
    pub fn back(&mut self, word: bool, extend: bool) {
        if let (Some(r), false) = (self.selection(), extend) {
            return self.move_to(r.start, false);
        }
        let to = if word {
            self.word_left(self.caret)
        } else {
            self.prev(self.caret)
        };
        self.move_to(to, extend);
    }

    /// One step forwards (a char or a word).
    pub fn forward(&mut self, word: bool, extend: bool) {
        if let (Some(r), false) = (self.selection(), extend) {
            return self.move_to(r.end, false);
        }
        let to = if word {
            self.word_right(self.caret)
        } else {
            self.next(self.caret)
        };
        self.move_to(to, extend);
    }

    /// Home / End: the line's start or end (`all`: the whole text's).
    pub fn home(&mut self, all: bool, extend: bool) {
        let to = if all { 0 } else { self.line_start(self.caret) };
        self.move_to(to, extend);
    }

    pub fn end(&mut self, all: bool, extend: bool) {
        let to = if all {
            self.text.len()
        } else {
            self.line_end(self.caret)
        };
        self.move_to(to, extend);
    }

    /// ↑ / ↓: the same column (in chars) on the previous / next line.
    pub fn vertical(&mut self, down: bool, extend: bool) {
        let start = self.line_start(self.caret);
        let col = self.text[start..self.caret].chars().count();
        let target_line = if down {
            let end = self.line_end(self.caret);
            if end >= self.text.len() {
                return self.move_to(self.text.len(), extend);
            }
            end + 1
        } else {
            if start == 0 {
                return self.move_to(0, extend);
            }
            self.line_start(start - 1)
        };
        let line_end = self.line_end(target_line);
        let to = self.text[target_line..line_end]
            .char_indices()
            .nth(col)
            .map_or(line_end, |(p, _)| target_line + p);
        self.move_to(to, extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.text.len();
        self.clamp();
    }

    /// The word around the caret (double-click).
    pub fn select_word(&mut self) {
        let at = self.caret;
        let start = self.text[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| !c.is_whitespace())
            .last()
            .map_or(at, |(p, _)| p);
        let end = self.text[at..]
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(self.text.len(), |(p, _)| at + p);
        self.anchor = Some(start);
        self.caret = end;
        self.clamp();
    }

    /// Types `s` over the selection (or at the caret).
    pub fn insert(&mut self, s: &str) {
        let r = self.selection().unwrap_or(self.caret..self.caret);
        self.text.replace_range(r.clone(), s);
        self.caret = r.start + s.len();
        self.anchor = None;
    }

    fn insert_limited(&mut self, text: &str, limit: Option<usize>) {
        let selected = self.selection().map_or(0, |range| range.len());
        let room = limit.map_or(text.len(), |limit| {
            limit.saturating_sub(self.text.len() - selected)
        });
        self.insert(&text[..floor_boundary(text, room)]);
    }

    /// Backspace: the selection, else the char (or word) before the caret.
    pub fn backspace(&mut self, word: bool) {
        if self.selection().is_none() {
            let from = if word {
                self.word_left(self.caret)
            } else {
                self.prev(self.caret)
            };
            self.anchor = Some(from);
        }
        self.insert("");
    }

    /// Delete: the selection, else the char (or word) after the caret.
    pub fn delete(&mut self, word: bool) {
        if self.selection().is_none() {
            let to = if word {
                self.word_right(self.caret)
            } else {
                self.next(self.caret)
            };
            self.anchor = Some(to);
        }
        self.insert("");
    }

    /// Runs a Markdown helper written for "the end of the text" at the
    /// caret: on the text before it, then puts the rest back.
    fn at_caret(&mut self, f: impl FnOnce(&mut String)) {
        let mut before = self.text[..self.caret].to_string();
        let after = self.text[self.caret..].to_string();
        f(&mut before);
        self.caret = before.len();
        self.text = before + &after;
        self.anchor = None;
    }

    /// Runs a line helper (bullet, indent) on the caret's whole line,
    /// keeping the caret on the same character.
    fn on_line<R>(&mut self, f: impl FnOnce(&mut String) -> R) -> R {
        let end = self.line_end(self.caret);
        let start = self.line_start(self.caret);
        let mut head = self.text[..end].to_string();
        let tail = self.text[end..].to_string();
        let before = head.len();
        let out = f(&mut head);
        let delta = head.len() as isize - before as isize;
        self.text = head + &tail;
        self.caret = floor_boundary(
            &self.text,
            (self.caret as isize + delta).max(start as isize) as usize,
        );
        self.anchor = None;
        out
    }

    /// Ctrl+B / Ctrl+I: wraps the selection in `mark`, else opens or
    /// closes it at the caret.
    pub fn toggle_mark(&mut self, mark: &str) {
        match self.selection() {
            Some(r) => {
                let inner = self.text[r.clone()].to_string();
                self.text
                    .replace_range(r.clone(), &format!("{mark}{inner}{mark}"));
                self.anchor = Some(r.start + mark.len());
                self.caret = r.start + mark.len() + inner.len();
            }
            None => self.at_caret(|t| crate::markdown::toggle_mark(t, mark)),
        }
    }

    /// Ctrl+K: makes the selection a link label (`[label](` + the address
    /// to type), else steps `[` → `](` → `)` at the caret.
    pub fn link_step(&mut self) {
        match self.selection() {
            Some(r) => {
                let label = self.text[r.clone()].to_string();
                let link = format!("[{label}](");
                self.text.replace_range(r.clone(), &link);
                self.caret = r.start + link.len();
                self.anchor = None;
            }
            None => self.at_caret(crate::markdown::link_step),
        }
    }

    /// Enter in Markdown: continues a list item at the caret.
    pub fn newline_markdown(&mut self) {
        if self.selection().is_some() {
            self.insert("");
        }
        let mut continued = false;
        self.at_caret(|t| continued = crate::markdown::continue_list(t));
        if !continued {
            self.insert("\n");
        }
    }

    pub fn toggle_bullet(&mut self) {
        self.on_line(crate::markdown::toggle_bullet);
    }

    /// Tab / Shift+Tab on a list item; `false` off one.
    pub fn indent(&mut self, outdent: bool) -> bool {
        self.on_line(|t| crate::markdown::indent(t, outdent))
    }
}

/// Byte offset in a masked field's bullets for byte `i` of the value, and
/// back.
fn masked_index(value: &str, i: usize) -> usize {
    value[..i].chars().count() * BULLET.len_utf8()
}

fn unmasked_index(value: &str, display: usize) -> usize {
    let n = display / BULLET.len_utf8();
    value.char_indices().nth(n).map_or(value.len(), |(p, _)| p)
}

impl TextField {
    /// Applies a key press; returns whether it was handled.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        let m = &k.modifiers;
        let (ctrl, shift) = (m.control, m.shift);
        let mut ed = self.edit();
        // ←/→ follow the screen: in right-to-left text ← moves forwards.
        let rtl = crate::bidi::text_is_rtl(&ed.text);
        let mut edited = false;
        let mut moved = true;
        if self.markdown {
            let handled = match k.key.as_str() {
                "enter" if !ctrl => {
                    crate::ime::finish_unmark(
                        &ed.text,
                        &mut ed.caret,
                        &mut ed.anchor,
                        &mut self.marked_range,
                    );
                    ed.newline_markdown();
                    true
                }
                "b" if ctrl && !shift => {
                    crate::ime::finish_unmark(
                        &ed.text,
                        &mut ed.caret,
                        &mut ed.anchor,
                        &mut self.marked_range,
                    );
                    ed.toggle_mark("**");
                    true
                }
                "i" if ctrl && !shift => {
                    crate::ime::finish_unmark(
                        &ed.text,
                        &mut ed.caret,
                        &mut ed.anchor,
                        &mut self.marked_range,
                    );
                    ed.toggle_mark("_");
                    true
                }
                "k" if ctrl && !shift => {
                    crate::ime::finish_unmark(
                        &ed.text,
                        &mut ed.caret,
                        &mut ed.anchor,
                        &mut self.marked_range,
                    );
                    ed.link_step();
                    true
                }
                "8" | "*" if ctrl && shift => {
                    crate::ime::finish_unmark(
                        &ed.text,
                        &mut ed.caret,
                        &mut ed.anchor,
                        &mut self.marked_range,
                    );
                    ed.toggle_bullet();
                    true
                }
                "tab" if !ctrl && ed.indent(shift) => {
                    self.marked_range = None;
                    true
                }
                _ => false,
            };
            if handled {
                self.store(ed);
                self.ime_bounds_dirty.set(true);
                cx.stop_propagation();
                self.edited(window, cx);
                return true;
            }
        }
        // Any non-character control/navigation key finishes active preedit first
        // so preedit-internal selection (e.g. Wayland `PreeditString` cursor span)
        // is collapsed rather than overwritten or left stale on early returns.
        let unmark = |ed: &mut Edit, marked: &mut Option<Range<usize>>| {
            crate::ime::finish_unmark(&ed.text, &mut ed.caret, &mut ed.anchor, marked);
        };
        match k.key.as_str() {
            "left" if rtl => {
                unmark(&mut ed, &mut self.marked_range);
                ed.forward(ctrl, shift);
            }
            "left" => {
                unmark(&mut ed, &mut self.marked_range);
                ed.back(ctrl, shift);
            }
            "right" if rtl => {
                unmark(&mut ed, &mut self.marked_range);
                ed.back(ctrl, shift);
            }
            "right" => {
                unmark(&mut ed, &mut self.marked_range);
                ed.forward(ctrl, shift);
            }
            "home" => {
                unmark(&mut ed, &mut self.marked_range);
                ed.home(ctrl || !self.multiline, shift);
            }
            "end" => {
                unmark(&mut ed, &mut self.marked_range);
                ed.end(ctrl || !self.multiline, shift);
            }
            "up" if self.multiline => {
                unmark(&mut ed, &mut self.marked_range);
                ed.vertical(false, shift);
            }
            "down" if self.multiline => {
                unmark(&mut ed, &mut self.marked_range);
                ed.vertical(true, shift);
            }
            "a" if ctrl => {
                self.marked_range = None;
                ed.select_all();
            }
            "c" | "x" if ctrl => {
                // Passwords never reach the clipboard.
                unmark(&mut ed, &mut self.marked_range);
                if let Some(sel) = ed.selected().filter(|_| !self.masked) {
                    cx.write_to_clipboard(ClipboardItem::new_string(sel.to_string()));
                    if k.key == "x" {
                        ed.insert("");
                        edited = true;
                    }
                }
            }
            "v" if ctrl => {
                unmark(&mut ed, &mut self.marked_range);
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let text = if self.multiline {
                        std::borrow::Cow::Owned(text)
                    } else {
                        crate::ime::sanitize_single_line(&text)
                    };
                    let text = fit_chars(&text, &ed.text, ed.selection(), self.max_chars);
                    ed.insert_limited(text, self.max_bytes);
                    edited = true;
                }
            }
            "enter" if self.multiline && !ctrl && submits_on(self.on_submit.is_some(), shift) => {
                unmark(&mut ed, &mut self.marked_range);
                self.store(ed);
                self.ime_bounds_dirty.set(true);
                if self.dirty {
                    self.commit(window, cx);
                }
                cx.stop_propagation();
                if let Some(submit) = self.on_submit.clone() {
                    submit(window, cx);
                }
                return true;
            }
            "enter" if self.multiline && !ctrl => {
                unmark(&mut ed, &mut self.marked_range);
                let line = fit_chars("\n", &ed.text, ed.selection(), self.max_chars);
                ed.insert_limited(line, self.max_bytes);
                edited = true;
            }
            "enter" => {
                unmark(&mut ed, &mut self.marked_range);
                self.store(ed);
                self.ime_bounds_dirty.set(true);
                self.commit(window, cx);
                if self.clear_on_commit {
                    self.set("");
                } else {
                    window.blur(cx);
                }
                return true;
            }
            "escape" => {
                unmark(&mut ed, &mut self.marked_range);
                self.store(ed);
                self.ime_bounds_dirty.set(true);
                if self.dirty {
                    self.commit(window, cx);
                }
                window.blur(cx);
                return true;
            }
            "backspace" => {
                unmark(&mut ed, &mut self.marked_range);
                ed.backspace(ctrl);
                edited = true;
            }
            "delete" => {
                unmark(&mut ed, &mut self.marked_range);
                ed.delete(ctrl);
                edited = true;
            }
            _ => {
                moved = false;
                if let Some(ch) = k
                    .key_char
                    .as_ref()
                    .filter(|_| !ctrl && !m.alt && !m.platform)
                {
                    let clean: std::borrow::Cow<'_, str> = if self.multiline {
                        std::borrow::Cow::Borrowed(ch.as_str())
                    } else {
                        crate::ime::sanitize_single_line(ch)
                    };
                    if let Some(marked) =
                        crate::ime::clamp_marked_range(&ed.text, self.marked_range.take())
                    {
                        ed.anchor = Some(marked.start);
                        ed.caret = marked.end;
                    }
                    let clean = fit_chars(&clean, &ed.text, ed.selection(), self.max_chars);
                    ed.insert_limited(clean, self.max_bytes);
                    edited = true;
                    // Stop propagation so GPUI's Wayland fallback does not
                    // insert the same `key_char` a second time through
                    // `EntityInputHandler::replace_text_in_range`.
                    cx.stop_propagation();
                }
            }
        }
        if edited || moved {
            self.marked_range = None;
            self.ime_bounds_dirty.set(true);
        }
        self.store(ed);
        if edited {
            self.edited(window, cx);
        }
        edited || moved
    }

    /// Places the caret at a click (Shift extends the selection; a double
    /// click selects the word).
    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let mut ed = self.edit();
        if let Some(ix) = self.layout.caret_index_at(e.position) {
            let ix = if self.masked {
                unmasked_index(&ed.text, ix)
            } else {
                ix
            };
            ed.move_to(ix, e.modifiers.shift);
            if e.click_count == 2 {
                ed.select_word();
            } else if e.click_count >= 3 {
                ed.select_all();
            }
        }
        self.store(ed);
        self.marked_range = None;
        self.ime_bounds_dirty.set(true);
        self.dragging = e.click_count == 1;
        cx.notify();
    }

    fn drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.dragging || e.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        let Some(ix) = self.layout.caret_index_at(e.position) else {
            return;
        };
        let mut ed = self.edit();
        let ix = if self.masked {
            unmasked_index(&ed.text, ix)
        } else {
            ix
        };
        if ix != ed.caret {
            ed.move_to(ix, true);
            self.store(ed);
            self.ime_bounds_dirty.set(true);
            cx.notify();
        } else {
            self.store(ed);
        }
    }
}

/// The hint an empty field draws, in the current language: it stays behind
/// the caret until the first character. A hint without a translation, such
/// as one a plugin already translated, stays as given.
///
/// Looked up once per language: a caret that blinks redraws the field.
fn empty_hint(kept: &mut Option<(mandara_i18n::Lang, gpui::SharedString)>, placeholder: &str, value: &str) -> Option<gpui::SharedString> {
    if !value.is_empty() || placeholder.is_empty() {
        return None;
    }
    let language = mandara_i18n::language();
    if kept.as_ref().is_none_or(|(known, _)| *known != language) {
        *kept = Some((language, mandara_i18n::tr(placeholder).into()));
    }
    kept.as_ref().map(|(_, hint)| hint.clone())
}

/// Whether what the field shows hugs the right edge: Arabic does, Latin
/// (paths, commands) keeps to the left. A hint goes where its paragraph
/// starts.
fn hugs_right(hint: Option<&str>, value: &str) -> bool {
    hint.map_or_else(|| crate::bidi::text_is_rtl(value), |hint| crate::bidi::paragraph_is_rtl(hint, crate::bidi::rtl()))
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::glass::surface_palette(window, cx);
        let focused = self.focus.is_focused(window);
        if focused {
            crate::floating::note_takes_keys(&self.focus);
        }
        if focused != self.shown_focus {
            self.shown_focus = focused;
            if focused {
                self.ime_bounds_dirty.set(true);
            } else {
                // In-window focus changes (Tab or programmatic blur) do not
                // trigger Wayland `wl_keyboard::Leave`, so clear stale preedit
                // marking here. Cross-window focus loss follows GPUI's Wayland
                // `DeleteText` path for uncommitted preedit.
                crate::ime::finish_unmark(
                    &self.value,
                    &mut self.caret,
                    &mut self.anchor,
                    &mut self.marked_range,
                );
            }
            // A search box drew its frame from the old state: once more.
            if self.embedded {
                window.refresh();
            }
        }
        let empty = self.value.is_empty();
        let multiline = self.multiline;
        let ed = self.edit();
        let (caret, selection) = (ed.caret, ed.selection());
        self.store(ed);
        let marked = (!self.masked)
            .then(|| crate::ime::clamp_marked_range(&self.value, self.marked_range.clone()))
            .flatten();
        let shown = if self.masked {
            BULLET.to_string().repeat(self.value.chars().count())
        } else {
            self.value.clone()
        };
        let display = |i: usize| {
            if self.masked {
                masked_index(&self.value, i)
            } else {
                i
            }
        };
        // Themes → Components → Text fields: the classic box is this one;
        // the other designs draw theirs, or none inside a search box.
        let design = self.drawn_design();
        let hint = empty_hint(&mut self.hint, &self.placeholder, &self.value);
        let rtl = hugs_right(hint.as_deref(), &self.value);
        // The outlined design floats the hint into its edge while focused.
        let hint = hint.filter(|_| !focused || design != crate::components::InputDesign::Outlined);
        let text_el = if let Some(hint) = hint.clone().filter(|_| !focused) {
            crate::bidi::paragraph(hint)
        } else {
            let layout = self.layout.clone();
            let caret_d = display(caret);
            let sel_d = selection
                .filter(|_| focused)
                .map(|r| display(r.start)..display(r.end));
            let marked_d = marked.filter(|_| focused);
            let focus = self.focus.clone();
            let entity = cx.entity();
            let masked = self.masked;
            let ime_bounds_dirty = self.ime_bounds_dirty.clone();
            let scroll = self.rows.is_some().then(|| self.scroll.clone());
            let (caret_color, sel_color, preedit_bg, preedit_underline) = (
                palette.primary.hsla(),
                palette.primary.with_alpha(SELECTION_ALPHA).hsla(),
                palette.primary.with_alpha(crate::ime::PREEDIT_BG_ALPHA).hsla(),
                palette.primary.with_alpha(crate::ime::PREEDIT_UNDERLINE_ALPHA).hsla(),
            );
            div()
                .relative()
                .when_some(hint, |el, hint| el.child(div().absolute().top_0().left_0().right_0().overflow_hidden().child(crate::bidi::paragraph(hint))))
                .child(if multiline { crate::bidi::editable_paragraph(shown, &self.layout) } else { crate::bidi::editable_line(shown, &self.layout, focused.then_some(caret_d)) })
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            if !masked && focused {
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, entity.clone()),
                                    cx,
                                );
                                if ime_bounds_dirty.replace(false) {
                                    if let Some(caret) = layout.caret_bounds(caret_d, px(CARET_W_PX)) && scroll.as_ref().is_some_and(|s| reveal(s, caret)) {
                                        window.request_animation_frame();
                                    }
                                    window.invalidate_character_coordinates();
                                }
                            }
                            if let Some(r) = marked_d.clone() {
                                for b in layout.selection_rects(r) {
                                    window.paint_quad(fill(b, preedit_bg));
                                    let underline = Bounds::new(
                                        point(
                                            b.origin.x,
                                            b.bottom() - px(crate::ime::PREEDIT_UNDERLINE_PX),
                                        ),
                                        size(b.size.width, px(crate::ime::PREEDIT_UNDERLINE_PX)),
                                    );
                                    window.paint_quad(fill(underline, preedit_underline));
                                }
                            }
                            if let Some(r) = sel_d.clone() {
                                for b in layout.selection_rects(r) {
                                    window.paint_quad(fill(b, sel_color));
                                }
                            }
                            if focused && let Some(b) = layout.caret_bounds(caret_d, px(CARET_W_PX))
                            {
                                window.paint_quad(fill(b, caret_color));
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element()
        };
        let classic = design == crate::components::InputDesign::Classic;
        let bare = self.bare || self.embedded || self.in_card;
        // An embedded field's label is its box's to draw.
        let label = if bare { None } else { self.label_in(design, focused) };
        let el = div()
            .id("text-field")
            .track_focus(&self.focus)
            .min_w(px(self.min_w_px))
            .when(!multiline, |el| el.h(px(self.height_px.unwrap_or_else(field_h_px))).row().items_center())
            .when(multiline, |el| {
                el.when(self.rows.is_none(), |el| el.min_h(px(96.0))).py(px(MULTILINE_PAD_PX)).line_height(px(LINE_PX))
            });
        let el = if bare {
            el
        } else if classic {
            el.px(px(CLASSIC_PAD_X_PX))
                .rounded(px(crate::style::radius(CLASSIC_RADIUS_PX)))
                .bg(palette.surface_container_high.hsla())
                .border_1()
                .border_color(if self.invalid {
                    crate::components::inputs::invalid_ink(&palette).hsla()
                } else if focused {
                    palette.primary.hsla()
                } else {
                    palette.surface_container_high.hsla()
                })
                .when(crate::style::glass_controls(), |el| el.relative().lit(px(crate::style::radius(CLASSIC_RADIUS_PX))))
        } else {
            let dress = if self.invalid { crate::components::inputs::dress_invalid } else { crate::components::inputs::dress_labelled };
            dress(
                el.relative().px(px(designed_pad_x_px())),
                design,
                focused,
                multiline,
                label.clone(),
                &palette,
            )
        };
        let search = self.search && !bare;
        let clear = (search && !empty).then(|| {
            let field = cx.entity();
            crate::kit::icon_button("text-field-clear", "close", search_clear_px(), palette.on_surface_variant, None, move |window, cx| field.update(cx, |field, cx| field.clear(window, cx)))
        });
        el.cursor_text()
            .when(search, |el| {
                el.gap(px(crate::components::inputs::SEARCH_GAP_PX))
                    .pad_end(px(SEARCH_PAD_END_PX))
                    .child(crate::icons::icon("search", search_icon_px(), palette.on_surface_variant))
            })
            .when_some(self.font.clone(), |el, f| el.font_family(f))
            .when_some(self.font_px, |el, s| el.text_size(px(s)))
            .text_color(if empty {
                palette.on_surface_variant.with_alpha(0.6).hsla()
            } else {
                palette.on_surface.hsla()
            })
            // The floating label stands out of the field: only the text is clipped then.
            .when(!multiline && label.is_none(), |el| {
                el.whitespace_nowrap().overflow_hidden()
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .when(label.is_some(), |el| {
                        el.whitespace_nowrap().overflow_hidden()
                    })
                    .when(rtl, |el| el.text_right())
                    .when(!rtl, |el| el.text_left())
                    .map(|el| match self.rows {
                        Some((least, most)) => el.child(
                            div()
                                .id("text-rows")
                                .min_h(px(f32::from(least) * LINE_PX))
                                .max_h(px(f32::from(most.max(least)) * LINE_PX))
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .child(text_el),
                        ),
                        None => el.child(text_el),
                    }),
            )
            // Over the field's own press, which places the caret.
            .when_some(clear, |el, clear| el.child(div().flex_none().cursor_pointer().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(clear)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| this.press(e, window, cx)),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.drag(e, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = false),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.key(e, window, cx) {
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.dragging = false;
                crate::ime::finish_unmark(
                    &this.value,
                    &mut this.caret,
                    &mut this.anchor,
                    &mut this.marked_range,
                );
                if this.dirty && this.commit_on_click_out {
                    this.commit(window, cx);
                }
            }))
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.masked {
            return None;
        }
        let range = crate::ime::range_utf16_to_utf8(&self.value, range_utf16);
        *adjusted_range = Some(crate::ime::range_utf8_to_utf16(&self.value, range.clone()));
        Some(self.value[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.masked {
            return None;
        }
        let ed = self.edit();
        let range = ed.selection().unwrap_or(ed.caret..ed.caret);
        let reversed = ed.anchor.is_some_and(|a| a > ed.caret);
        self.store(ed);
        Some(UTF16Selection {
            range: crate::ime::range_utf8_to_utf16(&self.value, range),
            reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.masked {
            return None;
        }
        crate::ime::clamp_marked_range(&self.value, self.marked_range.clone())
            .map(|r| crate::ime::range_utf8_to_utf16(&self.value, r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if crate::ime::finish_unmark(
            &self.value,
            &mut self.caret,
            &mut self.anchor,
            &mut self.marked_range,
        ) {
            self.ime_bounds_dirty.set(true);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.masked {
            return;
        }
        let clean: std::borrow::Cow<'_, str> = if self.multiline {
            std::borrow::Cow::Borrowed(text)
        } else {
            crate::ime::sanitize_single_line(text)
        };
        let replaced = self.marked_range.clone().or_else(|| self.selected_range());
        let clean = fit_chars(&clean, &self.value, replaced, self.max_chars);
        crate::ime::apply_commit(
            &mut self.value,
            &mut self.caret,
            &mut self.anchor,
            &mut self.marked_range,
            range_utf16,
            clean,
            self.max_bytes,
        );
        self.ime_bounds_dirty.set(true);
        self.edited(window, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.masked {
            return;
        }
        let clean: std::borrow::Cow<'_, str> = if self.multiline {
            std::borrow::Cow::Borrowed(new_text)
        } else {
            crate::ime::sanitize_single_line(new_text)
        };
        let replaced = self.marked_range.clone().or_else(|| self.selected_range());
        let clean = fit_chars(&clean, &self.value, replaced, self.max_chars);
        crate::ime::apply_preedit(
            &mut self.value,
            &mut self.caret,
            &mut self.anchor,
            &mut self.marked_range,
            range_utf16,
            clean,
            new_selected_range,
            self.max_bytes,
        );
        self.ime_bounds_dirty.set(true);
        self.edited(window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.masked {
            return None;
        }
        let range = crate::ime::range_utf16_to_utf8(&self.value, range_utf16);
        self.layout
            .selection_rects(range.clone())
            .into_iter()
            .next()
            .or_else(|| self.layout.caret_bounds(range.start, px(CARET_W_PX)))
            .or(Some(element_bounds))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.masked {
            return None;
        }
        let byte = self.layout.caret_index_at(point)?;
        Some(crate::ime::utf8_to_utf16(&self.value, byte))
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        !self.masked
    }
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;

    use super::*;

    #[test]
    fn a_kept_hint_follows_the_language() {
        let mut kept = None;
        let mut hint = |lang| mandara_i18n::with_language(Some(lang), || empty_hint(&mut kept, "Search settings", "").unwrap());
        let english = hint(mandara_i18n::Lang::En);
        assert_eq!(english, "Search settings");
        assert_ne!(hint(mandara_i18n::Lang::Ar), english);
        assert_eq!(hint(mandara_i18n::Lang::En), english);
    }

    #[test]
    fn a_hint_hugs_the_edge_its_translation_reads_from() {
        let right = |hint, value| hugs_right(empty_hint(&mut None, hint, value).as_deref(), value);
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            assert!(right("Search settings", ""), "translated");
            assert!(right("ابحث في الملاحظات", ""), "a plugin's own, translated already");
            assert!(right("Niri وUmbriel", ""), "a sentence that opens with a Latin name");
            assert!(!right("~/Videos", ""), "a path");
            assert!(!right("Search settings", "~/Videos") && right("~/Videos", "مرحبا"), "the text itself");
            assert_eq!(empty_hint(&mut None, "Search settings", "a"), None, "being typed into");
        });
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || assert!(!right("Search settings", "")));
    }

    #[test]
    fn enter_submits_and_shift_enter_breaks_the_line() {
        assert!(submits_on(true, false), "Enter submits a submitting field");
        assert!(!submits_on(true, true), "Shift+Enter is a new line there");
        assert!(!submits_on(false, false), "other multi-line fields keep Enter as a new line");
    }

    #[test]
    fn caret_moves_by_char_word_and_line() {
        let mut e = Edit::new("hello brave world", 0);
        e.forward(false, false);
        assert_eq!(e.caret, 1);
        e.forward(true, false);
        assert_eq!(e.caret, 5);
        e.forward(true, false);
        assert_eq!(e.caret, 11);
        e.back(true, false);
        assert_eq!(e.caret, 6);
        e.end(true, false);
        assert_eq!(e.caret, 17);
        e.home(true, false);
        assert_eq!(e.caret, 0);
        // Multi-byte characters move whole.
        let mut a = Edit::new("مرحبا", 0);
        a.forward(false, false);
        assert_eq!(a.caret, "م".len());
        a.end(true, false);
        a.back(false, false);
        assert_eq!(a.caret, "مرحب".len());
    }

    #[test]
    fn lines_and_columns() {
        let mut e = Edit::new("one\ntwo three\nx", 6);
        e.home(false, false);
        assert_eq!(e.caret, 4);
        e.end(false, false);
        assert_eq!(e.caret, 13);
        e.vertical(true, false);
        assert_eq!(e.caret, 15, "clamped to the short last line");
        e.vertical(false, false);
        assert_eq!(e.caret, 5);
        e.vertical(false, false);
        assert_eq!(e.caret, 1);
    }

    #[test]
    fn selection_edits_and_copies() {
        let mut e = Edit::new("hello world", 0);
        e.forward(true, true);
        assert_eq!(e.selected(), Some("hello"));
        e.insert("bye");
        assert_eq!((e.text.as_str(), e.caret), ("bye world", 3));
        e.select_all();
        assert_eq!(e.selected(), Some("bye world"));
        e.backspace(false);
        assert_eq!(e.text, "");
        let mut d = Edit::new("abc def", 3);
        d.delete(false);
        assert_eq!(d.text, "abcdef");
        d.delete(true);
        assert_eq!(d.text, "abc");
        let mut b = Edit::new("abc def", 7);
        b.backspace(true);
        assert_eq!(b.text, "abc ");
        // A selection collapses to its edge on a plain arrow.
        let mut c = Edit::new("abcdef", 1);
        c.move_to(4, true);
        c.back(false, false);
        assert_eq!((c.caret, c.selection()), (1, None));
        let mut w = Edit::new("one two three", 5);
        w.select_word();
        assert_eq!(w.selected(), Some("two"));
    }

    #[test]
    fn bounded_pastes_keep_utf8_and_replace_only_the_selected_bytes() {
        let mut edit = Edit::new("hello", 5);
        edit.insert_limited(&"界".repeat(100_000), Some(10));
        assert_eq!(edit.text, "hello界");
        assert!(
            edit.text.capacity() < 100,
            "the paste must be bounded before allocation"
        );
        edit.select_all();
        edit.insert_limited("مرحبا", Some(8));
        assert_eq!(edit.text, "مرحب");
        edit.insert_limited("!", Some(8));
        assert_eq!(edit.text, "مرحب");
    }

    #[test]
    fn a_character_limit_counts_characters_and_what_is_replaced() {
        assert_eq!(fit_chars("abcdef", "xy", None, Some(5)), "abc");
        assert_eq!(fit_chars("مرحبا", "xy", None, Some(4)), "مر");
        assert_eq!(fit_chars("abc", "hello", Some(1..4), Some(5)), "abc");
        assert_eq!(fit_chars("abc", "hello", None, Some(3)), "", "text already too long stays, and nothing joins it");
        assert_eq!(fit_chars("abc", "hello", None, None), "abc");
    }

    #[test]
    fn markdown_keys_act_at_the_caret() {
        // Ctrl+B wraps a selection mid-text.
        let mut e = Edit::new("make this bold now", 5);
        e.move_to(9, true);
        e.toggle_mark("**");
        assert_eq!(e.text, "make **this** bold now");
        assert_eq!(e.selected(), Some("this"));
        // Ctrl+K turns the selection into a link label.
        let mut l = Edit::new("see docs here", 4);
        l.move_to(8, true);
        l.link_step();
        assert_eq!(l.text, "see [docs]( here");
        assert_eq!(l.caret, "see [docs](".len());
        l.insert("https://x.y");
        l.link_step();
        assert_eq!(l.text, "see [docs](https://x.y) here");
        // Enter inside the first item of a list continues it there.
        let mut n = Edit::new("- one\n- two", 5);
        n.newline_markdown();
        assert_eq!(n.text, "- one\n- \n- two");
        assert_eq!(n.caret, "- one\n- ".len());
        // The bullet toggles the caret's line, not the last one.
        let mut t = Edit::new("first\nsecond", 2);
        t.toggle_bullet();
        assert_eq!(t.text, "- first\nsecond");
        assert_eq!(t.caret, 4);
        let mut i = Edit::new("- a\n- b", 2);
        assert!(i.indent(false));
        assert_eq!(i.text, "  - a\n- b");
    }

    #[test]
    fn masked_indices_map_to_bullets() {
        assert_eq!(masked_index("pässword", "pä".len()), 2 * BULLET.len_utf8());
        assert_eq!(
            unmasked_index("pässword", 2 * BULLET.len_utf8()),
            "pä".len()
        );
        assert_eq!(unmasked_index("ab", 99), 2);
    }

    #[test]
    fn deletes_last_word() {
        let mut s = String::from("buy fresh bread  ");
        delete_word(&mut s);
        assert_eq!(s, "buy fresh ");
        delete_word(&mut s);
        assert_eq!(s, "buy ");
        let mut one = String::from("word");
        delete_word(&mut one);
        assert_eq!(one, "");
    }

    fn init_test_theme(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            mandara_core::theme::init_theme(
                mandara_theme::ThemeSource::default(),
                true,
                mandara_theme::PaletteAdjustments::default(),
                cx,
            );
        });
    }

    #[gpui::test]
    fn masked_text_field_never_exposes_or_accepts_ime_input(cx: &mut gpui::TestAppContext) {
        init_test_theme(cx);
        let window = cx.add_window(|_, cx| {
            TextField::new("secret".into(), "Password", false, Rc::new(|_, _, _| {}), cx).masked()
        });
        let field = window.root(cx).unwrap();
        let window = gpui::AnyWindowHandle::from(window);
        cx.update_window(window, |_, window, cx| {
            field.update(cx, |f, cx| {
                assert!(!f.accepts_text_input(window, cx));
                let mut adjusted = None;
                assert_eq!(f.text_for_range(0..6, &mut adjusted, window, cx), None);
                assert!(f.selected_text_range(true, window, cx).is_none());
                assert_eq!(f.marked_text_range(window, cx), None);
                f.replace_and_mark_text_in_range(None, "한", Some(0..1), window, cx);
                f.replace_text_in_range(None, "글", window, cx);
                assert_eq!(f.value, "secret");
                assert_eq!(f.marked_range, None);
            });
        })
        .unwrap();
    }

    #[gpui::test]
    fn text_field_ime_preserves_live_composition_and_unmarks_on_shortcuts(
        cx: &mut gpui::TestAppContext,
    ) {
        init_test_theme(cx);
        let window = cx.add_window(|_, cx| {
            TextField::new(String::new(), "Search", true, Rc::new(|_, _, _| {}), cx)
                .multiline()
                .markdown()
        });
        let field = window.root(cx).unwrap();
        let window = gpui::AnyWindowHandle::from(window);
        cx.update_window(window, |_, window, cx| {
            field.update(cx, |f, cx| {
                assert!(f.accepts_text_input(window, cx));
                // Live sync must not wipe an active preedit composition.
                f.replace_and_mark_text_in_range(None, "한", Some(0..1), window, cx);
                assert_eq!(f.value, "한");
                assert_eq!(f.marked_text_range(window, cx), Some(0..1));
                f.sync("external");
                assert_eq!(f.value, "한");
                assert_eq!(f.marked_range, Some(0..3));

                // Markdown shortcut (Ctrl+Shift+8) must unmark before mutating
                // rather than leaving stale marked_range or deleting preedit selection.
                let bullet_key = KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        modifiers: gpui::Modifiers {
                            control: true,
                            shift: true,
                            ..Default::default()
                        },
                        key: "8".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                };
                assert!(f.key(&bullet_key, window, cx));
                assert_eq!(f.value, "- 한");
                assert_eq!(f.marked_range, None);
                assert_eq!(f.anchor, None);

                // Multiline Enter with preedit-internal selection collapses selection
                // before inserting newline instead of overwriting composed text.
                f.replace_and_mark_text_in_range(None, "글", Some(0..1), window, cx);
                assert_eq!(f.value, "- 한글");
                let enter_key = KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        modifiers: Default::default(),
                        key: "enter".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                };
                assert!(f.key(&enter_key, window, cx));
                assert_eq!(f.value, "- 한글\n- ");
                assert_eq!(f.marked_range, None);
                assert_eq!(f.anchor, None);

                // Escape unmarks cleanly.
                f.replace_and_mark_text_in_range(None, "가", Some(0..1), window, cx);
                let esc_key = KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        modifiers: Default::default(),
                        key: "escape".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                };
                assert!(f.key(&esc_key, window, cx));
                assert_eq!(f.marked_range, None);
                assert_eq!(f.anchor, None);
            });
        })
        .unwrap();
    }

    #[gpui::test]
    fn single_line_text_field_sanitizes_newline_key_char(cx: &mut gpui::TestAppContext) {
        init_test_theme(cx);
        let window = cx.add_window(|_, cx| {
            TextField::new("ab".into(), "Search", false, Rc::new(|_, _, _| {}), cx)
        });
        let field = window.root(cx).unwrap();
        let window = gpui::AnyWindowHandle::from(window);
        cx.update_window(window, |_, window, cx| {
            field.update(cx, |f, cx| {
                let lf_key = KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        modifiers: Default::default(),
                        key: "\n".into(),
                        key_char: Some("\n".into()),
                    },
                    is_held: false,
                    prefer_character_input: false,
                };
                assert!(f.key(&lf_key, window, cx));
                assert_eq!(f.value, "ab ");
            });
        })
        .unwrap();
    }
}
