//! Menus: the container's colour, an item's state layer and its text.

use mandara_theme::{Color, MandaraPalette};

use super::{HOVER, LABEL_LARGE, set};

/// The colour a menu's card has.
pub fn menu_fill(p: &MandaraPalette) -> Color {
    p.surface_container
}

/// An item under the pointer or the keyboard, over `ink`, its text.
pub fn menu_hover(p: &MandaraPalette, ink: Color) -> Color {
    menu_fill(p).mix(ink, HOVER)
}

/// An item's text.
pub fn menu_text<E: gpui::Styled>(el: E) -> E {
    set(el, LABEL_LARGE)
}
