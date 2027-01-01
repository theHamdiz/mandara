//! Dragging the launcher's pinned apps into another order, in its grid and
//! its lists, while nothing is typed.
//!
//! Nothing is kept or drawn for it until an app is picked up. Dropped on
//! another pinned app it takes that one's place, and the rest close up;
//! dropped anywhere else it stays where it was.

use std::path::PathBuf;

use gpui::{
    AppContext, Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, img, px,
};
use mandara_core::ToGpui;
use mandara_theme::{Color, MandaraPalette};

use super::{Item, LauncherView};
use crate::kit::text;
use crate::state::update_config;

/// The accent behind the app a dragged one would take the place of.
const TARGET_ALPHA: f32 = 0.22;
const CHIP_H: f32 = 28.0;
const CHIP_PAD_X: f32 = 12.0;

/// The pinned app being dragged, by its id.
struct PinDrag(String);

/// What follows the pointer: the app's icon, or its name without one.
struct Ghost {
    icon: Option<PathBuf>,
    name: SharedString,
    size: f32,
    /// Where in the tile it was picked up: the icon sits under the pointer.
    at: Point<Pixels>,
    bg: Color,
    fg: Color,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let held = match &self.icon {
            Some(path) if crate::icon_raster::handles(path) => img(crate::icon_raster::source(path, self.size)).size(px(self.size)).into_any_element(),
            Some(path) => img(path.clone()).size(px(self.size)).into_any_element(),
            None => div()
                .h(px(CHIP_H))
                .px(px(CHIP_PAD_X))
                .rounded_full()
                .flex()
                .items_center()
                .bg(self.bg.hsla())
                .text_color(self.fg.hsla())
                .text_size(px(text::body_s()))
                .child(crate::bidi::paragraph(self.name.clone()))
                .into_any_element(),
        };
        div().pl((self.at.x - px(self.size / 2.0)).max(px(0.0))).pt((self.at.y - px(self.size / 2.0)).max(px(0.0))).child(held)
    }
}

impl LauncherView {
    /// `el`, the tile or row of `item`, with dragging if it is a pinned app.
    pub(super) fn with_pin_drag(&self, el: Stateful<Div>, item: &Item, size: f32, palette: &MandaraPalette, cx: &mut Context<Self>) -> Stateful<Div> {
        let Item::App(app) = item else { return el };
        if self.app_menu.is_some() || !self.query.trim().is_empty() || !self.ctx.pinned.iter().any(|p| p.eq_ignore_ascii_case(&app.id)) {
            return el;
        }
        let (view, target) = (cx.weak_entity(), app.id.clone());
        let (accent, on_accent) = (palette.primary, palette.on_primary);
        // As large as in its tile: the same picture, let go with the launcher's.
        let size = crate::icon_shape::inner(crate::icon_shape::current(cx), size);
        el.on_drag(PinDrag(app.id.clone()), move |drag, at, _, cx| {
            let app = view.upgrade().and_then(|view| view.read(cx).ctx.catalog.apps.iter().find(|app| app.id == drag.0).map(|app| (app.icon.clone(), app.name.clone())));
            let (icon, name) = app.unwrap_or_default();
            cx.new(|_| Ghost { icon, name: name.into(), size, at, bg: accent, fg: on_accent })
        })
        .drag_over::<PinDrag>(move |style, _, _, _| style.bg(accent.with_alpha(TARGET_ALPHA).hsla()))
        .on_drop(cx.listener(move |this, drag: &PinDrag, _, cx| this.move_pin(&drag.0, &target, cx)))
    }

    /// Gives the pinned app `id` the place of the pinned app `target`.
    fn move_pin(&mut self, id: &str, target: &str, cx: &mut Context<Self>) {
        let mut moved = false;
        update_config(cx, |c| moved = take_place(&mut c.launcher.pinned, id, target));
        if !moved {
            return;
        }
        self.pins_changed(cx);
        self.selected = self.results.iter().position(|item| matches!(item, Item::App(app) if app.id.eq_ignore_ascii_case(id))).unwrap_or(0);
        if self.grid_active() {
            self.reveal_selected();
        }
    }
}

/// Moves `id` to where `target` is in `pinned`; the ones between close up.
/// Whether anything moved.
fn take_place(pinned: &mut Vec<String>, id: &str, target: &str) -> bool {
    let place = |id: &str| pinned.iter().position(|p| p.eq_ignore_ascii_case(id));
    let (Some(from), Some(to)) = (place(id), place(target)) else { return false };
    if from == to {
        return false;
    }
    let app = pinned.remove(from);
    pinned.insert(to, app);
    true
}

#[cfg(test)]
mod tests {
    use super::take_place;

    #[test]
    fn a_dragged_pin_takes_the_place_it_is_dropped_on() {
        let start = ["a", "gone", "B", "c"].map(String::from).to_vec();
        let after = |id: &str, target: &str| {
            let mut pinned = start.clone();
            let moved = take_place(&mut pinned, id, target);
            assert_eq!(moved, pinned != start);
            pinned.concat()
        };
        assert_eq!(after("a", "b"), "goneBac", "towards the end it lands after the one it was dropped on");
        assert_eq!(after("c", "a"), "cagoneB", "towards the start, before it");
        assert_eq!(after("b", "B"), "agoneBc", "dropped on itself");
        assert_eq!(after("x", "a"), "agoneBc", "unpinned meanwhile");
    }
}
