//! The taskbar's window previews: a picture of each of an app's windows in
//! the item's panel, to switch to one or close it.
//!
//! It is an ordinary panel, so it pins and pops out like any other. Up to
//! `preview_count` pictures stand side by side; an app with more windows
//! gets a compact list that scrolls (or, with `preview_scroll =
//! "horizontal"`, the same pictures in a row that scrolls sideways). The
//! pictures live only while they are drawn ([`crate::window_pictures`]).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Entity, FontWeight, Global, ImageSource, InteractiveElement as _, IntoElement, MouseButton, ObjectFit, ParentElement as _, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img, prelude::FluentBuilder as _, px, size,
};
use mandara_config::taskbar::{PreviewScroll, TaskbarPreviews, TaskbarSettings};
use mandara_core::ToGpui as _;
use mandara_i18n::t;
use mandara_plugins::PanelSpec;
use mandara_services::toplevels::{Toplevel, ToplevelCommand};
use mandara_theme::MandaraPalette;

use super::super::panel_fx::{empty_state, readable};
use super::super::view::domain_view_observing;
use super::{ID, Slot};
use crate::bidi::Bidi as _;
use crate::hstrip::HStrip;
use crate::hub::Domains;
use crate::kit::{icon_button, text, tokens};
use crate::scrollbar::ScrollbarState;

/// The panel's padding and the gap between pictures.
const PAD_PX: f32 = 12.0;
const GAP_PX: f32 = 8.0;
/// A card round its picture: padding, title row, and the picture's shape.
const CARD_PAD_PX: f32 = 8.0;
const TITLE_H_PX: f32 = 24.0;
const TITLE_GAP_PX: f32 = 6.0;
const ASPECT: f32 = 0.6;
const CARD_RADIUS_PX: f32 = 14.0;
/// A list row: height, picture, and the most rows before it scrolls.
const ROW_H_PX: f32 = 60.0;
const ROW_PICTURE_W_PX: f32 = 80.0;
const ROW_GAP_PX: f32 = 2.0;
const ROW_RADIUS_PX: f32 = 10.0;
const LIST_W_PX: f32 = 340.0;
const LIST_ROWS: f32 = 6.0;
/// An app without windows (its last one was closed while pinned).
const EMPTY_W_PX: f32 = 260.0;
const EMPTY_H_PX: f32 = 140.0;
/// Icons, and the close button.
const ICON_PX: f32 = 16.0;
const FALLBACK_ICON_PX: f32 = 40.0;
const ROW_FALLBACK_ICON_PX: f32 = 24.0;
const CLOSE_PX: f32 = 22.0;
/// State layers: the well behind a picture, hover, press, and the window
/// that has the focus.
const WELL_ALPHA: f32 = 0.06;
const HOVER_ALPHA: f32 = 0.08;
const PRESS_ALPHA: f32 = 0.13;
const FOCUSED_ALPHA: f32 = 0.14;
/// The card or row the keyboard is on.
const KEYS_ALPHA: f32 = 0.26;

/// What the panel shows: an app of the taskbar, or one of its windows when
/// each has a button of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct About {
    key: String,
    window: Option<u64>,
}

impl About {
    pub(super) fn of(slot: &Slot) -> Self {
        Self { key: slot.key.clone(), window: slot.only_window() }
    }
}

#[derive(Default)]
struct Model {
    about: Option<About>,
    /// Its last window closed, and the panel with it: opened next by
    /// command, the panel is about the focused app.
    gone: bool,
}

struct GlobalModel(Entity<Model>);
impl Global for GlobalModel {}

fn model(cx: &mut App) -> Entity<Model> {
    if let Some(m) = cx.try_global::<GlobalModel>() {
        return m.0.clone();
    }
    let m = cx.new(|_| Model::default());
    cx.set_global(GlobalModel(m.clone()));
    m
}

/// The app the open panel shows (`None`: closed, or opened by command).
pub(super) fn shown(cx: &App) -> Option<About> {
    if !crate::games::attention::panel_open(ID, cx) {
        return None;
    }
    cx.try_global::<GlobalModel>()?.0.read(cx).about.clone()
}

/// Chooses what the panel shows.
pub(super) fn show(about: About, cx: &mut App) {
    model(cx).update(cx, |m, cx| {
        m.gone = false;
        if m.about.as_ref() != Some(&about) {
            m.about = Some(about);
            cx.notify();
        }
    });
}

/// A click between the buttons: the focused app's windows, with previews on.
pub(super) fn toggle(cx: &mut App) {
    let on = TaskbarSettings::from_plugins(&crate::state::config(cx).read(cx).get().plugins).previews != TaskbarPreviews::Off;
    if on {
        model(cx).update(cx, |m, _| m.about = None);
        crate::state::shell(cx).update(cx, |s, cx| s.toggle_panel(ID, cx));
    }
}

/// Draws the bar item again when the panel opens, closes or changes app
/// (its button is marked).
pub(super) fn follow(bar: &AnyView, cx: &mut App) {
    let m = model(cx);
    super::super::follow(bar, &m, cx);
    let shell = crate::state::shell(cx);
    let mut was = false;
    super::super::follow_with(bar, &shell, move |_, cx| {
        let open = crate::games::attention::panel_open(ID, cx);
        if open && !was {
            m.update(cx, |m, _| {
                if std::mem::take(&mut m.gone) {
                    m.about = None;
                }
            });
        }
        std::mem::replace(&mut was, open) != open
    }, cx);
}

/// The windows the panel shows, most recently used first.
fn windows_of(about: Option<&About>, slots: &[Slot], list: &[Toplevel]) -> Vec<Toplevel> {
    let ids: Vec<u64> = match about {
        Some(About { window: Some(id), .. }) => vec![*id],
        Some(About { key, .. }) => slots.iter().find(|s| s.key == *key).map(|s| s.windows.clone()).unwrap_or_default(),
        // By command: the focused app's, else the one used last.
        None => list
            .first()
            .and_then(|last| slots.iter().find(|s| s.focused).or_else(|| slots.iter().find(|s| s.windows.contains(&last.id))))
            .map(|s| s.windows.clone())
            .unwrap_or_default(),
    };
    list.iter().filter(|w| ids.contains(&w.id)).cloned().collect()
}

/// How `n` windows lay out.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Layout {
    Empty,
    /// Pictures side by side; `scrolls` when some are out of sight.
    Row { scrolls: bool },
    List,
}

fn layout(n: usize, s: &TaskbarSettings) -> Layout {
    if n == 0 {
        Layout::Empty
    } else if n <= s.preview_count as usize {
        Layout::Row { scrolls: false }
    } else if s.preview_scroll == PreviewScroll::Horizontal {
        Layout::Row { scrolls: true }
    } else {
        Layout::List
    }
}

fn picture_h(width: f32) -> f32 {
    (width * ASPECT).round()
}

fn card_h(s: &TaskbarSettings) -> f32 {
    CARD_PAD_PX * 2.0 + TITLE_H_PX + TITLE_GAP_PX + picture_h(s.preview_width - CARD_PAD_PX * 2.0)
}

/// The panel's size for `n` windows.
fn panel_size(n: usize, s: &TaskbarSettings) -> (f32, f32) {
    let (w, h) = match layout(n, s) {
        Layout::Empty => (EMPTY_W_PX, EMPTY_H_PX),
        Layout::Row { .. } => {
            let across = n.min(s.preview_count as usize) as f32;
            (across * s.preview_width + (across - 1.0) * GAP_PX, card_h(s))
        }
        Layout::List => {
            let rows = (n as f32).min(LIST_ROWS);
            // Half a row more says there is more below.
            let more = if n as f32 > LIST_ROWS { ROW_H_PX / 2.0 } else { 0.0 };
            (LIST_W_PX, rows * ROW_H_PX + (rows - 1.0) * ROW_GAP_PX + more)
        }
    };
    (w + PAD_PX * 2.0, h + PAD_PX * 2.0)
}

/// Switches to window `w`, and puts the panel away unless it is kept.
fn activate(w: &Toplevel, cx: &mut App) {
    if w.minimized
        && let Some(windows) = crate::windows::windows(cx)
    {
        windows.read(cx).send(ToplevelCommand::SetMinimized(w.id, false));
    }
    crate::windows::activate(w.id, cx);
    crate::state::shell(cx).update(cx, |s, cx| {
        if s.panel.as_deref() == Some(ID) {
            s.dismiss_panel(cx);
        }
    });
}

/// The panel and its view.
pub(super) fn panel(window: &mut Window, cx: &mut App) -> PanelSpec {
    let windows = crate::windows::init(cx);
    let catalog = crate::apps::changes::init(cx);
    let m = model(cx);
    let start = panel_size(1, &TaskbarSettings::default());
    let cell = Rc::new(Cell::new(size(px(start.0), px(start.1))));
    let (size_cell, follow) = (cell.clone(), windows.clone());
    let (strip, scroll, bar) = (HStrip::new(), ScrollHandle::new(), ScrollbarState::new());
    let view = domain_view_observing(
        Domains::NONE,
        None,
        {
            let m = m.clone();
            move |cx| {
                cx.observe(&m, |_, _, cx| cx.notify()).detach();
                Some(cx.observe(&follow, |_, _, cx| cx.notify()))
            }
        },
        move |palette, window, cx| {
            let cfg = crate::state::config(cx).read(cx).snapshot();
            let s = TaskbarSettings::from_plugins(&cfg.plugins);
            let about = m.read(cx).about.clone();
            let shown = {
                let list = windows.read(cx).list();
                let slots = super::slots(&cfg.dock.pinned, list, &[], &catalog.read(cx).apps);
                windows_of(about.as_ref(), &slots, list)
            };
            // Previews were switched off: no picture is taken any more.
            let shown = if s.previews == TaskbarPreviews::Off { Vec::new() } else { shown };
            // The last window closed, or that: nothing to show, so the panel
            // goes (one kept open says so instead).
            if shown.is_empty() {
                let shell = crate::state::shell(cx);
                if shell.read(cx).panel.as_deref() == Some(ID) && about.is_some() {
                    let m = m.clone();
                    cx.defer(move |cx| {
                        if shell.update(cx, |s, cx| s.dismiss_panel(cx)) {
                            m.update(cx, |m, _| m.gone = true);
                        }
                    });
                }
            }
            let (w, h) = panel_size(shown.len(), &s);
            size_cell.set(size(px(w), px(h)));
            let mono = cfg.appearance.bar_icons == mandara_config::IconStyle::Monochrome;
            let body = match layout(shown.len(), &s) {
                Layout::Empty => empty_state("window", t("No open windows"), t("Pictures of an app's windows show here"), EMPTY_H_PX, palette).into_any_element(),
                Layout::Row { scrolls: false } => div().row().gap(px(GAP_PX)).children(shown.iter().map(|w| card(w, &s, None, mono, palette, window, cx))).into_any_element(),
                Layout::Row { scrolls: true } => {
                    let cards: Vec<_> = shown.iter().map(|w| card(w, &s, Some(&strip), mono, palette, window, cx)).collect();
                    let row = strip.row("taskbar-preview-row").gap(px(GAP_PX)).children(cards);
                    strip.with_chevrons("taskbar-preview-more", row, card_h(&s), palette)
                }
                Layout::List => {
                    let rows: Vec<_> = shown.iter().map(|w| list_row(w, mono, palette, window, cx)).collect();
                    let list = div().id("taskbar-preview-list").size_full().overflow_y_scroll().track_scroll(&scroll).flex().flex_col().gap(px(ROW_GAP_PX)).children(rows);
                    crate::scrollbar::with_scrollbar(list, &scroll, &bar, palette).size_full().into_any_element()
                }
            };
            div().size_full().p(px(PAD_PX)).child(body).into_any_element()
        },
        window,
        cx,
    );
    PanelSpec { view, size: cell }
}

/// The picture of `w` in a well `width` px wide, or its app's icon where
/// there is none (yet). Captured only while it can be seen: an app with many
/// windows scrolls past most of them.
fn picture(w: &Toplevel, width: f32, icon: f32, radius: f32, mono: bool, palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let (seen, watch) = crate::window_pictures::in_view(("taskbar-preview-well", w.id).into(), window, cx);
    let shot = seen.then(|| crate::window_pictures::picture("taskbar-preview", w.id, width, window, cx)).flatten();
    let well = div()
        .relative()
        .child(watch)
        .flex_none()
        .w(px(width))
        .h(px(picture_h(width)))
        .rounded(px(crate::style::radius(radius)))
        .overflow_hidden()
        .bg(palette.on_surface.with_alpha(WELL_ALPHA).hsla())
        .flex()
        .items_center()
        .justify_center();
    match shot {
        Some(image) => well.child(img(ImageSource::Render(image)).size_full().rounded(px(crate::style::radius(radius))).object_fit(ObjectFit::Contain)),
        None => well.child(super::super::workspaces::app_icon(&w.app_id, icon, palette.on_surface_variant, mono, palette)),
    }
}

/// The window's name: its title, else its app's.
fn caption(w: &Toplevel) -> String {
    if w.title.trim().is_empty() { super::super::window::app_name(&w.app_id) } else { w.title.clone() }
}

fn close_button(w: &Toplevel, palette: &MandaraPalette) -> impl IntoElement + use<> {
    let id = w.id;
    icon_button(("taskbar-preview-close", id), "close", CLOSE_PX, palette.on_surface_variant, None, move |_, cx| {
        cx.stop_propagation();
        crate::windows::close(id, cx);
    })
}

/// The clickable ground of a card or row: a click (Enter, Space) switches to
/// the window, a middle click (Delete) closes it.
fn ground(w: &Toplevel, radius: f32, strip: Option<&HStrip>, palette: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let accent = readable(palette.primary, palette);
    let (hover, press) = (palette.on_surface.with_alpha(HOVER_ALPHA), palette.on_surface.with_alpha(PRESS_ALPHA));
    let (target, id, strip, focus) = (w.clone(), w.id, strip.cloned(), accent.with_alpha(KEYS_ALPHA));
    div()
        .id(("taskbar-preview", w.id))
        .focusable()
        .tab_index(0)
        .focus_visible(move |s| s.bg(focus.hsla()))
        .flex_none()
        .rounded(px(crate::style::radius(radius)))
        .cursor_pointer()
        .when(w.activated, |el| el.bg(accent.with_alpha(FOCUSED_ALPHA).hsla()))
        .when(!w.activated, |el| el.hover(move |s| s.bg(hover.hsla())).active(move |s| s.bg(press.hsla())))
        .on_click(move |_, _, cx| {
            // The end of a drag along the row is no click.
            if !strip.as_ref().is_some_and(HStrip::dragged) {
                activate(&target, cx);
            }
        })
        .on_mouse_down(MouseButton::Middle, move |_, _, cx| crate::windows::close(id, cx))
        .on_key_down(move |e, _, cx| {
            if e.keystroke.key == "delete" {
                cx.stop_propagation();
                crate::windows::close(id, cx);
            }
        })
}

fn title(w: &Toplevel, palette: &MandaraPalette) -> impl IntoElement + use<> {
    div()
        .flex_1()
        .min_w(px(0.0))
        .truncate()
        .text_start()
        .text_size(px(text::BODY_S))
        .when(w.activated, |el| el.font_weight(FontWeight::MEDIUM))
        .text_color(palette.on_surface.hsla())
        .child(crate::bidi::paragraph(caption(w)))
}

fn card(w: &Toplevel, s: &TaskbarSettings, strip: Option<&HStrip>, mono: bool, palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let head = div()
        .h(px(TITLE_H_PX))
        .row()
        .items_center()
        .gap(px(TITLE_GAP_PX))
        .child(super::super::workspaces::app_icon(&w.app_id, ICON_PX, palette.on_surface, mono, palette))
        .child(title(w, palette))
        .child(close_button(w, palette));
    ground(w, CARD_RADIUS_PX, strip, palette)
        .w(px(s.preview_width))
        .h(px(card_h(s)))
        .p(px(CARD_PAD_PX))
        .flex()
        .flex_col()
        .gap(px(TITLE_GAP_PX))
        .child(head)
        .child(picture(w, s.preview_width - CARD_PAD_PX * 2.0, FALLBACK_ICON_PX, CARD_RADIUS_PX - CARD_PAD_PX, mono, palette, window, cx))
        .into_any_element()
}

fn list_row(w: &Toplevel, mono: bool, palette: &MandaraPalette, window: &mut Window, cx: &mut App) -> AnyElement {
    let inset = (ROW_H_PX - picture_h(ROW_PICTURE_W_PX)) / 2.0;
    let state = w.minimized.then(|| div().text_size(px(text::LABEL)).text_start().text_color(palette.on_surface_variant.hsla()).child(t("minimized")));
    ground(w, ROW_RADIUS_PX, None, palette)
        .w_full()
        .h(px(ROW_H_PX))
        .px(px(inset))
        .row()
        .items_center()
        .gap(px(tokens::SM))
        .child(picture(w, ROW_PICTURE_W_PX, ROW_FALLBACK_ICON_PX, ROW_RADIUS_PX - inset / 2.0, mono, palette, window, cx))
        .child(div().flex_1().min_w(px(0.0)).flex().flex_col().child(div().w_full().flex().child(title(w, palette))).children(state))
        .child(close_button(w, palette))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: u64, app: &str, activated: bool) -> Toplevel {
        Toplevel { id, app_id: app.into(), title: format!("{app} {id}"), activated, ..Default::default() }
    }

    #[test]
    fn the_panel_shows_the_right_windows() {
        let list = [win(3, "foot", true), win(2, "firefox", false), win(1, "foot", false)];
        let slots = super::super::slots(&["firefox".into(), "gimp".into()], &list, &[], &[]);
        let ids = |about: Option<&About>| windows_of(about, &slots, &list).iter().map(|w| w.id).collect::<Vec<_>>();
        let about = |key: &str, window| About { key: key.into(), window };
        assert_eq!(ids(Some(&about("foot", None))), [3, 1], "most recently used first");
        assert_eq!(ids(Some(&about("foot", Some(1)))), [1], "a button per window shows that window");
        assert_eq!(ids(Some(&about("firefox", None))), [2]);
        assert!(ids(Some(&about("gimp", None))).is_empty() && ids(Some(&about("gone", None))).is_empty());
        assert_eq!(ids(None), [3, 1], "by command: the focused app");
    }

    #[test]
    fn four_side_by_side_then_a_list_of_bounded_height() {
        let s = TaskbarSettings::default();
        assert_eq!(layout(0, &s), Layout::Empty);
        assert_eq!(layout(4, &s), Layout::Row { scrolls: false });
        assert_eq!(layout(5, &s), Layout::List);
        let sideways = TaskbarSettings { preview_scroll: PreviewScroll::Horizontal, ..s.clone() };
        assert_eq!(layout(5, &sideways), Layout::Row { scrolls: true });
        let w = |n, s: &TaskbarSettings| panel_size(n, s).0;
        assert!(w(1, &s) < w(2, &s) && w(3, &s) < w(4, &s));
        assert_eq!(w(4, &sideways), w(40, &sideways), "a row never grows past its count");
        assert_eq!(panel_size(7, &s), panel_size(70, &s), "a list stops growing");
    }

    /// Only a button that stands for one window of several shows just that
    /// one.
    #[test]
    fn a_button_is_about_its_app_or_its_window() {
        // Also one that has no title (yet).
        let list = [win(1, "foot", true), Toplevel { title: String::new(), ..win(2, "foot", false) }];
        let grouped = super::super::slots(&[], &list, &[], &[]);
        assert_eq!(About::of(&grouped[0]), About { key: "foot".into(), window: None });
        let split = super::super::ungroup(grouped, &list);
        assert_eq!(split.iter().map(|s| About::of(s).window).collect::<Vec<_>>(), [Some(1), Some(2)]);
    }
}
