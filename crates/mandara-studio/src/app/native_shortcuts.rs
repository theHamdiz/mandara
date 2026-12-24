//! A lazy native shortcut list and a draft that writes only on Save. The
//! page belongs to the Keyboard shortcuts plugin: while it is off the page
//! offers it and nothing is scanned, captured or written.

mod rows;
mod details;
mod view;

use super::{
    StudioView, compositor_page,
    page_tabs::{self, PageTab},
};
use crate::{ShellQuery, latest::Latest, text_field::TextField, tokens::*};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    ListSizingBehavior, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder as _, px, uniform_list,
};
use mandara_config::{
    ShellConfig,
    compositor::Keybind,
    keybinds::{Binding, BindingId},
};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tr};
use mandara_services::shortcuts::{self, Session, Undo};
use mandara_theme::MandaraPalette;
use mandara_ui::{bidi::Bidi as _, icons::icon};
use std::rc::Rc;

/// Enough room for both a readable action column and the value editor.
const SPLIT_WIDTH: f32 = DIM_380_PX * 2.0;
/// The detail pane stays readable without consuming the action column.
const DETAILS_WIDTH: f32 = DIM_360_PX;
/// A key chord and two text lines, with clear space above and below.
const ROW_HEIGHT: f32 = DIM_76_PX;
/// Minimum page navigation step before the list's first layout.
const PAGE_ROWS: usize = 4;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum WorkspaceLayout { Split, List, Editor }
fn workspace_layout(width: f32, editing: bool) -> WorkspaceLayout {
    if width >= SPLIT_WIDTH { WorkspaceLayout::Split }
    else if editing { WorkspaceLayout::Editor }
    else { WorkspaceLayout::List }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ShortcutsTab {
    #[default]
    Mandara,
    Compositor,
}
impl ShortcutsTab {
    pub const ALL: [Self; 2] = [Self::Mandara, Self::Compositor];
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "mandara" | "shell" => Some(Self::Mandara),
            "compositor" => Some(Self::Compositor),
            _ => None,
        }
    }
}
impl PageTab for ShortcutsTab {
    fn slug(self) -> &'static str {
        match self {
            Self::Mandara => "mandara",
            Self::Compositor => "compositor",
        }
    }
    fn label(self) -> String {
        t(match self {
            Self::Mandara => "Mandara",
            Self::Compositor => "Compositor",
        })
        .into()
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Mandara => "keyboard",
            Self::Compositor => "monitor",
        }
    }
}

struct Data {
    session: Session,
    source_label: SharedString,
    rows: Rc<[rows::Row]>,
    /// The file to change them in, when Mandara can change none of them.
    elsewhere: Option<SharedString>,
}
impl Data {
    fn new(session: Session, rows: Vec<rows::Row>) -> Self {
        let source_label = format!("{} · {}", session.target.name(), session.root.display()).into();
        let mut bindings = session.scan.sources.iter().flat_map(|source| &source.bindings).peekable();
        let elsewhere = (bindings.peek().is_some() && bindings.all(|bind| bind.read_only.is_some()))
            .then(|| mandara_services::app_install::tilde(&session.root).into());
        Self { session, source_label, rows: rows.into(), elsewhere }
    }
}

struct Draft {
    id: BindingId,
    binding: Binding,
    fields: Vec<Option<Entity<TextField>>>,
}

impl Draft {
    fn dirty(&self, cx: &gpui::App) -> bool {
        self.fields.iter().zip(&self.binding.fields).any(|(input, field)| {
            input.as_ref().is_some_and(|input| input.read(cx).value != field.value)
        })
    }
}

/// The notification's title for a shortcut change that failed after the
/// plugin went off.
const SHORTCUT_FAILED: &str = mandara_i18n::tk("A compositor shortcut change failed");

enum SaveRequest {
    Values(BindingId, Vec<String>),
    Undo(Undo),
}

#[derive(Default)]
pub(super) struct Editor {
    requests: Latest<Vec<Keybind>>,
    data: Option<Rc<Data>>,
    filtered: Rc<[usize]>,
    query: String,
    search: Option<Entity<TextField>>,
    draft: Option<Draft>,
    undo: Option<Undo>,
    /// Stops a Save or Undo still on its way to writing when the plugin
    /// goes off ([`shortcuts::Ticket`]).
    stops: shortcuts::Stops,
    busy: bool,
    loading: bool,
    message: Option<(bool, String)>,
    visible: bool,
    cursor: usize,
    list_focus: Option<gpui::FocusHandle>,
    scroll: gpui::UniformListScrollHandle,
    detail_scroll: gpui::ScrollHandle,
}
impl Editor {
    fn available_undo(&self) -> Option<&Undo> {
        if self.busy || self.draft.is_some() {
            None
        } else {
            self.undo.as_ref()
        }
    }
    /// The Keyboard shortcuts plugin went off: what hiding releases, plus
    /// an unsaved draft (and its fields) and the last message, and a Save
    /// or Undo that hasn't begun writing stops (one already writing
    /// finishes as a whole). The compact undo token stays, so a saved edit
    /// can still be undone once it is back on.
    pub fn discard(&mut self) {
        self.stops.stop();
        self.release();
        self.draft = None;
        self.message = None;
    }
    /// User drafts and the compact undo token survive hiding. Scan rows do not.
    pub fn release(&mut self) {
        self.visible = false;
        self.requests.set(None);
        self.data = None;
        self.filtered = Rc::default();
        self.search = None;
        self.loading = false;
        self.list_focus = None;
        self.scroll = Default::default();
        self.detail_scroll = Default::default();
    }
    /// A Save or Undo came back. One that committed always leaves its undo
    /// token, even if the plugin went off while it was writing. Its success,
    /// or its refusal by the switch-off, is shown only when the plugin
    /// hasn't gone off since it was asked (`ticket`): a switch-off already
    /// let go of the message, and a late reply mustn't bring one back. A
    /// failure is never dropped: one that came after the plugin went off
    /// (past the last check, so a restore or the live reload failed, or an
    /// earlier interrupted change couldn't be put back) is kept for the page
    /// and returned, so the caller posts it as a notification too.
    fn finished(&mut self, undo: bool, result: Result<shortcuts::Saved, String>, ticket: &shortcuts::Ticket) -> Option<String> {
        self.busy = false;
        let current = !ticket.stopped();
        match result {
            Ok(saved) => {
                self.undo = saved.undo;
                self.draft = None;
                if current {
                    self.message = Some((true, if undo { t("Shortcuts restored.") } else { t("Shortcuts saved.") }.into()));
                }
                self.requests.refresh();
                None
            }
            Err(error) if current => {
                self.message = Some((false, error));
                None
            }
            Err(_) if ticket.refused() => None,
            Err(error) => {
                self.message = Some((false, error.clone()));
                Some(error)
            }
        }
    }
    fn refilter(&mut self) {
        self.filtered = self.data.as_ref().map_or_else(Rc::default, |data| {
            rows::filter(&data.rows, &self.query).into()
        });
        self.cursor = 0;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
    }
}

fn button(
    id: &'static str,
    glyph: &'static str,
    text: impl Into<SharedString>,
    filled: bool,
    p: &MandaraPalette,
) -> gpui::Stateful<gpui::Div> {
    let focus = p.primary.hsla();
    compositor_page::button(id, glyph, text, filled, p)
        .focusable()
        .tab_index(0)
        .focus(move |style| style.border_2().border_color(focus))
}

impl StudioView {
    pub fn show_shortcuts_tab(&mut self, tab: ShortcutsTab, cx: &mut Context<Self>) {
        self.show(crate::registry::Section::Shortcuts, cx);
        self.shortcuts_tab = tab;
        self.native_shortcuts.release();
        cx.notify();
    }

    pub(super) fn shortcuts_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !shortcuts_on(cfg, cx) {
            // Off: every binding keeps working; only the editing stopped
            // (released when it went off, `plugin_release`).
            return self.plugin_gate(mandara_ui::plugins::shortcuts::ID, &SHORTCUTS_GATE, p, window, cx);
        }
        let tabs = page_tabs::bar(
            "shortcut-tabs",
            &ShortcutsTab::ALL,
            self.shortcuts_tab,
            p,
            |view, tab, _, _, cx| {
                view.shortcuts_tab = tab;
                view.capturing = None;
                view.native_shortcuts.release();
                super::keybind_conflicts::release(cx);
                cx.notify();
            },
            window,
            cx,
        );
        if !window.is_visible() {
            self.native_shortcuts.release();
            super::keybind_conflicts::release(cx);
            return tabs;
        }
        let body = match self.shortcuts_tab {
            ShortcutsTab::Mandara => self.shortcuts(cfg, p, cx),
            ShortcutsTab::Compositor => self.compositor_shortcuts(cfg, p, window, cx),
        };
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_18_PX))
            .w_full().min_h(px(0.0))
            .when(self.shortcuts_tab == ShortcutsTab::Compositor, |el| el.flex_1())
            .child(tabs)
            .child(body)
            .into_any_element()
    }

    fn native_scan(&mut self, cfg: &ShellConfig, cx: &mut Context<Self>) {
        let state = &mut self.native_shortcuts;
        if !state.visible {
            return;
        }
        if state.requests.desired().map(Vec::as_slice) != Some(cfg.compositor.keybinds.as_slice()) {
            let keys = cfg.compositor.keybinds.clone();
            state.requests.set(Some(keys));
        }
        let Some(request) = state.requests.begin() else {
            return;
        };
        state.loading = true;
        let keys = request.key.clone();
        cx.spawn(async move |view, cx| {
            let result = mandara_services::runtime::unblock(move || {
                let session = shortcuts::load()?;
                // Mandara binds nothing where the compositor keeps its own
                // settings, so no key there is also Mandara's.
                let mandara: &[_] = if session.target.self_configured() { &[] } else { &keys };
                let rows = rows::build(&session, mandara);
                Ok::<_, anyhow::Error>((session, rows))
            })
            .await;
            let _ = view.update(cx, |view, cx| {
                let state = &mut view.native_shortcuts;
                if state.requests.finish(request) {
                    state.loading = false;
                    match result {
                        Ok((session, rows)) => {
                            state.data = Some(Rc::new(Data::new(session, rows)));
                            state.refilter();
                        }
                        Err(error) => state.message = Some((false, format!("{error:#}"))),
                    }
                }
                let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
                view.native_scan(&cfg, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn native_select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_shortcuts.busy || self.native_shortcuts.draft.as_ref().is_some_and(|draft| draft.dirty(cx)) {
            return;
        }
        let Some(data) = &self.native_shortcuts.data else {
            return;
        };
        let Some(row) = data.rows.get(index) else {
            return;
        };
        let source = &data.session.scan.sources[row.source];
        let binding = source.bindings[row.binding].clone();
        let Some(id) = source.binding_id(row.binding) else {
            return;
        };
        self.native_shortcuts.cursor = self
            .native_shortcuts
            .filtered
            .iter()
            .position(|candidate| *candidate == index)
            .unwrap_or_default();
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        let fields = binding
            .fields
            .iter()
            .map(|field| {
                if binding.read_only.is_some() || field.read_only.is_some() {
                    return None;
                }
                let view = cx.entity().downgrade();
                Some(cx.new(|cx| {
                    let mut input = TextField::new(
                        field.value.clone(),
                        t("Value"),
                        true,
                        Rc::new(move |_, _, cx| {
                            let _ = view.update(cx, |_, cx| cx.notify());
                        }),
                        cx,
                    )
                    .parent_commits();
                    input.set_font(Some(mono.clone()), Some(TEXT_12_5_PX));
                    input
                }))
            })
            .collect();
        self.native_shortcuts.detail_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.native_shortcuts.draft = Some(Draft {
            id,
            binding,
            fields,
        });
        let first = self
            .native_shortcuts
            .draft
            .as_ref()
            .and_then(|draft| draft.fields.iter().flatten().next())
            .cloned();
        if let Some(input) = first {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn native_save(&mut self, undo: bool, cx: &mut Context<Self>) {
        if self.native_shortcuts.busy || undo && self.native_shortcuts.available_undo().is_none() {
            return;
        }
        // Made now, so a switch-off from here until the write begins stops
        // it, in Studio or only in the shell (`shortcuts::Ticket`).
        let ticket = {
            let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
            if !shortcuts_on(&cfg, cx) {
                return;
            }
            self.native_shortcuts.stops.ticket(cfg.plugins.switch_offs(mandara_ui::plugins::shortcuts::ID))
        };
        let submitted = ticket.clone();
        let Some(query) = cx.try_global::<ShellQuery>().cloned() else {
            self.native_shortcuts.message = Some((
                false,
                t("Connect to the running shell before saving shortcuts.").into(),
            ));
            cx.notify();
            return;
        };
        let request = if undo {
            let Some(edit) = self.native_shortcuts.available_undo() else {
                return;
            };
            SaveRequest::Undo(edit.clone())
        } else {
            let Some(draft) = &self.native_shortcuts.draft else {
                return;
            };
            if draft.binding.read_only.is_some() {
                return;
            }
            SaveRequest::Values(
                draft.id.clone(),
                draft
                    .fields
                    .iter()
                    .zip(&draft.binding.fields)
                    .map(|(input, field)| {
                        input.as_ref().map_or_else(
                            || field.value.clone(),
                            |input| input.read(cx).value.clone(),
                        )
                    })
                    .collect(),
            )
        };
        self.native_shortcuts.busy = true;
        self.native_shortcuts.message = None;
        cx.spawn(async move |view, cx| {
            let result = mandara_services::runtime::unblock(move || {
                let preferences = || {
                    let value = (query.0)(vec![
                        "compositor".into(),
                        "shortcuts".into(),
                        "state".into(),
                    ])
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
                    serde_json::from_value(value).map_err(Into::into)
                };
                match request {
                    SaveRequest::Values(id, values) => shortcuts::save(&id, &values, &ticket, &preferences),
                    SaveRequest::Undo(edit) => shortcuts::undo(&edit, &ticket, &preferences),
                }
                .map_err(|error| format!("{error:#}"))
            })
            .await;
            let _ = view.update(cx, |view, cx| {
                if let Some(error) = view.native_shortcuts.finished(undo, result, &submitted) {
                    // The page may be gone (the plugin is off): say it where
                    // it is seen, too.
                    mandara_services::desktop_notify::post(t("Mandara Studio"), "dialog-warning", t(SHORTCUT_FAILED), &error);
                }
                let cfg = mandara_ui::state::config(cx).read(cx).snapshot();
                view.native_scan(&cfg, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

fn row_target(current: usize, count: usize, page: usize, key: &str) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let page = if page == 0 { PAGE_ROWS } else { page };
    let last = count - 1;
    let current = current.min(last);
    match key {
        "up" => Some(current.saturating_sub(1)),
        "down" => Some((current + 1).min(last)),
        "home" => Some(0),
        "end" => Some(last),
        "pageup" => Some(current.saturating_sub(page)),
        "pagedown" => Some(current.saturating_add(page).min(last)),
        _ => None,
    }
}

impl StudioView {
    /// Keyboard shortcuts was switched off or removed: stop capturing and
    /// let go of the native scan, an unsaved draft, the conflict lists and
    /// the binding fields, and stop a native Save or Undo that hasn't begun
    /// writing. Every binding keeps working.
    pub(super) fn release_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.capturing = None;
        self.native_shortcuts.discard();
        super::keybind_conflicts::release(cx);
        self.list_fields.retain(|key, _| !key.starts_with("bind-"));
    }
}

/// Whether the Keyboard shortcuts plugin is on (its registry's word).
pub(super) fn shortcuts_on(cfg: &ShellConfig, cx: &gpui::App) -> bool {
    cx.try_global::<mandara_plugins::PluginRegistry>().map_or_else(|| mandara_ui::plugins::shortcuts::on(&cfg.plugins), |r| r.is_enabled(mandara_ui::plugins::shortcuts::ID, &cfg.plugins))
}

const SHORTCUTS_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        mandara_i18n::tk("Lets you add and change Mandara's shortcuts by pressing the keys, and flags chords already taken"),
        mandara_i18n::tk("Lists your compositor's own shortcuts and edits them safely, with a backup and undo"),
    ],
    wont: &[mandara_i18n::tk("Remove or stop a shortcut you already have when you switch it off")],
};

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::keybinds;

    #[test]
    fn switching_the_plugin_off_discards_what_hiding_keeps() {
        let mut editor = Editor { message: Some((true, "Saved".into())), visible: true, ..Default::default() };
        editor.release();
        assert!(!editor.visible && editor.message.is_some(), "hiding the page keeps the message (and a draft)");
        editor.discard();
        assert!(editor.message.is_none() && editor.draft.is_none() && editor.data.is_none() && editor.search.is_none());
    }

    /// CodeRabbit #356: a Save or Undo handed to the worker before the
    /// plugin went off stops before it writes; hiding the page doesn't stop
    /// it. A late reply brings back no message, but a committed save keeps
    /// its undo for when the plugin is back on.
    #[test]
    fn switching_off_stops_a_pending_save_and_a_late_reply_keeps_only_its_undo() {
        let undo_token = || Undo::Native(mandara_config::keybinds::UndoEdit { id: BindingId { file: "wm".into(), target: "wm".into(), fingerprint: 1, index: 0 }, values: vec!["Super+T".into()] });
        let mut editor = Editor { busy: true, visible: true, ..Default::default() };
        let hidden = editor.stops.ticket(0);
        editor.release();
        assert!(!hidden.stopped(), "hiding the page lets a save finish");
        editor.finished(false, Ok(shortcuts::Saved { undo: Some(undo_token()) }), &hidden);
        assert!(!editor.busy && editor.undo.is_some());
        assert_eq!(editor.message.as_ref().map(|(ok, _)| *ok), Some(true), "a current reply speaks");

        for result in [Ok(shortcuts::Saved { undo: Some(undo_token()) }), Err(t(shortcuts::SWITCHED_OFF).to_owned())] {
            let committed = result.is_ok();
            let mut editor = Editor { busy: true, visible: true, undo: None, ..Default::default() };
            let pending = editor.stops.ticket(0);
            editor.discard();
            assert!(pending.stopped(), "switching off stops it before it writes");
            assert!(editor.busy, "the worker is still out, so no second save starts");
            if !committed {
                // The worker's check refused it.
                assert!(pending.live().is_err());
            }
            assert_eq!(editor.finished(false, result, &pending), None);
            assert!(!editor.busy && editor.message.is_none(), "no message comes back after the switch-off");
            assert_eq!(editor.undo.is_some(), committed, "a committed save keeps its undo");
            assert!(!editor.stops.ticket(0).stopped(), "the next request, once back on, starts fresh");
        }
    }

    /// CodeRabbit #356: a write that crossed the last check before the
    /// switch-off and then failed (its restore, say, naming the backup) is
    /// never dropped: the page keeps it for when the plugin is back on and
    /// the caller posts it as a notification.
    #[test]
    fn a_failure_past_the_switch_off_still_reaches_you() {
        let mut editor = Editor { busy: true, visible: true, ..Default::default() };
        let pending = editor.stops.ticket(0);
        editor.discard();
        let failure = "could not restore wm; your backup is wm.bak".to_owned();
        assert_eq!(editor.finished(false, Err(failure.clone()), &pending).as_deref(), Some(failure.as_str()), "notified");
        assert_eq!(editor.message, Some((false, failure)), "and kept for the page");
    }

    #[test]
    fn narrow_windows_keep_the_list_or_editor_at_full_height() {
        assert_eq!(workspace_layout(DIM_1000_PX, false), WorkspaceLayout::Split);
        assert_eq!(workspace_layout(DIM_1000_PX, true), WorkspaceLayout::Split);
        assert_eq!(workspace_layout(DIM_420_PX, false), WorkspaceLayout::List);
        assert_eq!(workspace_layout(DIM_420_PX, true), WorkspaceLayout::Editor);
    }

    #[test]
    fn keyboard_navigation_reaches_offscreen_bindings_and_clamps_after_filtering() {
        assert_eq!(row_target(0, 4096, PAGE_ROWS, "end"), Some(4095));
        assert_eq!(row_target(4095, 4096, PAGE_ROWS, "down"), Some(4095));
        assert_eq!(row_target(4095, 2, PAGE_ROWS, "up"), Some(0));
        assert_eq!(row_target(0, 4096, PAGE_ROWS, "pagedown"), Some(4));
        assert_eq!(row_target(4, 4096, PAGE_ROWS, "pageup"), Some(0));
        assert_eq!(row_target(0, 0, PAGE_ROWS, "home"), None);
        assert_eq!(row_target(0, 4096, 12, "pagedown"), Some(12));
        assert_eq!(row_target(100, 4096, 12, "pageup"), Some(88));
        assert_eq!(row_target(0, 4096, 0, "pagedown"), Some(PAGE_ROWS));
    }

    #[test]
    fn hiding_releases_scan_data_without_cancelling_a_save_or_losing_the_user_draft() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wm.toml");
        std::fs::write(&path, "[keybinds]\nspawn_terminal='Super+T'\n").unwrap();
        let session = Session {
            environment: Default::default(),
            primary_mod_is_alt: false,
            target: mandara_config::compositor::Target::Aqueous,
            root: path.clone(),
            scan: keybinds::scan_from(mandara_config::compositor::Target::Aqueous, &path),
        };
        let id = session.scan.sources[0].binding_id(0).unwrap();
        let binding = session.scan.sources[0].bindings[0].clone();
        let mut editor = Editor {
            data: Some(Rc::new({ let rows = rows::build(&session, &[]); Data::new(session, rows) })),
            draft: Some(Draft {
                id: id.clone(),
                binding,
                fields: vec![None, None],
            }),
            undo: Some(Undo::Native(mandara_config::keybinds::UndoEdit {
                id,
                values: vec!["spawn_terminal".into(), "Super+T".into()],
            })),
            busy: true,
            visible: true,
            ..Default::default()
        };
        editor.requests.set(Some(Vec::new()));
        let reply = editor.requests.begin().unwrap();
        editor.release();
        assert!(editor.data.is_none() && editor.filtered.is_empty() && !editor.visible);
        assert!(editor.draft.is_some() && editor.undo.is_some() && editor.busy);
        assert!(editor.available_undo().is_none());
        assert!(!editor.requests.finish(reply));
        assert!(editor.requests.begin().is_none());
        editor.busy = false;
        assert!(editor.available_undo().is_none());
        assert!(editor.draft.is_some());
        editor.draft = None;
        assert!(editor.available_undo().is_some());
        editor.busy = true;
        assert!(editor.available_undo().is_none());
    }
}
