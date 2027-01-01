//! The list of keyboard layouts a right-click on the bar item opens.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Pixels, SharedString, Size, StatefulInteractiveElement as _, Styled, div, px, size};
use mandara_core::ToGpui as _;
use mandara_i18n::t;
use mandara_plugins::{PanelCx, PanelSpec};
use mandara_theme::MandaraPalette;

use super::super::panel_fx::{self, ViewSet};
use super::super::{domain_view_observing, on_panel_shown};
use super::{ID, short_code};
use crate::hub::{Domains, hub};
use crate::kit::{list_row, metrics, reveal, text, title, tokens};

const PANEL_W_PX: f32 = 280.0;
const TITLE_H_PX: f32 = 18.0;
const ROW_GAP_PX: f32 = 2.0;
/// More layouts than this scroll.
const ROWS_SHOWN: usize = 8;
const BADGE_W_PX: f32 = 30.0;
const BADGE_H_PX: f32 = 22.0;
const BADGE_RADIUS_PX: f32 = 7.0;
const CHECK_PX: f32 = 15.0;

/// One layout of the compositor's keymap.
struct Layout {
    name: SharedString,
    /// Its xkb name (`us`), which a label set in Studio may be keyed by.
    xkb: Option<String>,
    code: SharedString,
}

/// What the open panel lists; empty while it is closed.
#[derive(Default)]
struct Layouts {
    list: RefCell<Vec<Layout>>,
    /// The newest look at the keymap; an older one ending later is dropped.
    look: Cell<u64>,
    views: ViewSet,
}

/// How many switches lead from the active layout to `index`.
fn ahead(names: &[&str], active: &str, index: usize) -> Option<usize> {
    let from = names.iter().position(|name| *name == active)?;
    Some((index + names.len() - from) % names.len())
}

fn panel_size(layouts: usize) -> Size<Pixels> {
    let rows = layouts.clamp(1, ROWS_SHOWN) as f32;
    size(px(PANEL_W_PX), px(tokens::LG * 2.0 + TITLE_H_PX + tokens::SM + rows * metrics::row_h() + (rows - 1.0) * ROW_GAP_PX))
}

/// Reads the layouts as the panel opens (off the UI thread) and forgets
/// them as it closes.
fn shown(open: bool, layouts: &Rc<Layouts>, size: &Rc<Cell<Size<Pixels>>>, cx: &mut App) {
    let look = layouts.look.get() + 1;
    layouts.look.set(look);
    if !open {
        layouts.list.take();
        return;
    }
    let task = cx.background_executor().spawn(async {
        let names = mandara_core::keymap::keyboard_layouts().unwrap_or_else(|err| {
            tracing::warn!("keyboard layouts: {err:#}");
            Vec::new()
        });
        let catalog = mandara_config::input::xkb_catalog();
        names.into_iter().map(|name| (catalog.name_for(&name).map(str::to_owned), name)).collect::<Vec<_>>()
    });
    let (layouts, size) = (layouts.clone(), size.clone());
    cx.spawn(async move |cx| {
        let found = task.await;
        cx.update(|cx| {
            if layouts.look.get() != look {
                return;
            }
            size.set(panel_size(found.len()));
            layouts.list.replace(found.into_iter().map(|(xkb, name)| Layout { code: short_code(&name).into(), name: name.into(), xkb }).collect());
            layouts.views.notify(cx);
        });
    })
    .detach();
}

/// Switches to the layout, if the keymap has it, and closes the list.
fn choose(name: &str, layouts: &Layouts, cx: &mut App) {
    let hub = hub(cx).read(cx);
    let Some(backend) = hub.compositor.clone() else { return };
    let list = layouts.list.borrow();
    let names: Vec<&str> = list.iter().map(|layout| layout.name.as_ref()).collect();
    let index = names.iter().position(|of| *of == name);
    let way = index.map(|index| (index, ahead(&names, &hub.keyboard_layout, index)));
    drop(list);
    if let Some((index, ahead)) = way.filter(|(_, ahead)| *ahead != Some(0)) {
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = backend.select_keyboard_layout(index, ahead) {
                    tracing::warn!("switch keyboard layout: {err:#}");
                }
            })
            .detach();
    }
    if !crate::floating::close(ID, cx) {
        crate::state::shell(cx).update(cx, |s, cx| {
            if s.panel.as_deref() == Some(ID) {
                s.set_panel(None, cx);
            }
        });
    }
}

fn badge(code: SharedString, active: bool, palette: &MandaraPalette) -> AnyElement {
    let (fill, ink) = if active { (palette.primary, palette.on_primary) } else { (palette.surface_container_high, palette.on_surface_variant) };
    div()
        .w(px(BADGE_W_PX))
        .h(px(BADGE_H_PX))
        .flex_none()
        .rounded(px(crate::style::radius(BADGE_RADIUS_PX)))
        .flex()
        .items_center()
        .justify_center()
        .bg(fill.hsla())
        .text_color(ink.hsla())
        .text_size(px(text::label()))
        .font_weight(FontWeight::BOLD)
        .child(code)
        .into_any_element()
}

pub(super) fn panel(panel_cx: &PanelCx, window: &mut gpui::Window, cx: &mut App) -> PanelSpec {
    let size = Rc::new(Cell::new(panel_size(2)));
    let layouts: Rc<Layouts> = Rc::default();
    let (p, follows, sized) = (panel_cx.clone(), layouts.clone(), size.clone());
    let view = domain_view_observing(
        Domains::KEYBOARD,
        None,
        move |cx| on_panel_shown(ID, cx, move |open, cx| shown(open, &follows, &sized, cx)),
        move |palette, window, cx| {
            layouts.views.track(window);
            let active = hub(cx).read(cx).keyboard_layout.clone();
            let config = crate::state::config(cx);
            let keyboard = &config.read(cx).get().compositor.input.keyboard;
            let read = layouts.list.borrow();
            // No keymap to read (no keyboard plugged in): the layout the bar
            // shows is the one there is.
            let only = (read.is_empty() && !active.is_empty()).then(|| Layout { code: short_code(&active).into(), name: active.clone().into(), xkb: None });
            let list = only.as_ref().map_or(&read[..], std::slice::from_ref);
            let rows: Vec<AnyElement> = list
                .iter()
                .enumerate()
                .map(|(i, layout)| {
                    let on = layout.name.as_ref() == active;
                    // A label set in Studio → Input wins, as in the bar.
                    let label = keyboard.label_for(&layout.name).or_else(|| layout.xkb.as_deref().and_then(|name| keyboard.label_for(name)));
                    let code = label.map_or_else(|| layout.code.clone(), |label| label.to_owned().into());
                    let check = on.then(|| crate::icons::icon("check", CHECK_PX, palette.primary).into_any_element());
                    let (layouts, name, ring) = (layouts.clone(), layout.name.clone(), palette.primary);
                    list_row(("keyboard-layout", i), badge(code, on, palette), layout.name.clone(), None, check, on, palette, move |_, cx| choose(&name, &layouts, cx))
                        .role(gpui::Role::RadioButton)
                        .aria_label(layout.name.clone())
                        .aria_selected(on)
                        .focusable()
                        .tab_index(0)
                        .border_1()
                        .border_color(ring.with_alpha(0.0).hsla())
                        .focus_visible(move |style| style.border_color(ring.hsla()))
                        .into_any_element()
                })
                .collect();
            let shown = list.len().clamp(1, ROWS_SHOWN) as f32;
            let height = shown * metrics::row_h() + (shown - 1.0) * ROW_GAP_PX;
            div()
                .size_full()
                .p(px(tokens::LG))
                .flex()
                .flex_col()
                .gap(px(tokens::SM))
                .child(reveal(&p, 0, div().h(px(TITLE_H_PX)).child(title(t("Keyboard layout"), palette))))
                .child(reveal(&p, 1, panel_fx::rows_list("keyboard-layouts", height, ROW_GAP_PX, rows, palette)))
                .into_any_element()
        },
        window,
        cx,
    );
    PanelSpec { view, size }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_is_reached_going_round() {
        let names = ["English (US)", "Arabic", "German"];
        assert_eq!(ahead(&names, "Arabic", 2), Some(1));
        assert_eq!(ahead(&names, "German", 1), Some(2));
        assert_eq!(ahead(&names, "Arabic", 1), Some(0));
        assert_eq!(ahead(&names, "French", 1), None);
        assert_eq!(ahead(&[], "French", 0), None);
    }

    #[test]
    fn the_list_is_as_tall_as_its_layouts() {
        assert_eq!(panel_size(0), panel_size(1));
        assert!(panel_size(4).height > panel_size(3).height);
        assert_eq!(panel_size(ROWS_SHOWN + 5), panel_size(ROWS_SHOWN));
    }
}
