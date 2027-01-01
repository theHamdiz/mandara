//! What a game's card in the sidebar has of its own: its look, and a row
//! under the game that opens the large board and the game's settings.

use gpui::{App, Div, FontWeight, InteractiveElement as _, KeyDownEvent, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use mandara_config::ShellConfig;
use mandara_config::desktop_cards::GameStyle;
use mandara_core::ToGpui as _;
use mandara_i18n::t;
use mandara_theme::catalog::ensure_contrast;
use mandara_theme::{Color, MandaraPalette};

use super::chrome::{Look, READABLE, is_press};
use super::sudoku::view::Surface;
use crate::bidi::Bidi as _;
use crate::icons::icon;
use crate::kit::{alpha, text, tokens};

/// The setting that picks the card's look, beside the game's other ones.
pub const STYLE_KEY: &str = "sidebar_style";
/// The setting that hides the row.
pub const BUTTONS_KEY: &str = "sidebar_buttons";
/// The row's height. It holds words to read, so it keeps its size however
/// narrow the sidebar makes the board.
pub const FOOT_H: f32 = 26.0;
/// Cells smaller than this are hard to hit: the way to the large board
/// stands out.
const SMALL_CELL_PX: f32 = 20.0;
const FOOT_ICON_PX: f32 = 14.0;
/// The ring round the button that has the keyboard.
const FOCUS_LINE_PX: f32 = 1.5;
const FOOT_PAD_X_PX: f32 = 8.0;
const FOOT_TINT_ALPHA: f32 = 0.14;

/// The look of plugin `id`'s sidebar card; a solid card unless set.
pub fn style(cfg: &ShellConfig, id: &str) -> GameStyle {
    cfg.plugins.setting(id, STYLE_KEY, GameStyle::Solid)
}

/// The colours of a game's view: on the desktop only the glass style lies on
/// glass.
pub fn palette(surface: &Surface, style: GameStyle, window: &mut Window, cx: &mut App) -> MandaraPalette {
    if matches!(surface, Surface::Desktop { .. }) && style != GameStyle::Glass { mandara_core::frame_palette(window, cx) } else { crate::glass::surface_palette(window, cx) }
}

/// The card a game lies on, for its surface and look at width scale `u`.
pub fn plate(surface: &Surface, style: GameStyle, p: &MandaraPalette, u: f32) -> Div {
    let radius = crate::style::card_radius();
    let on_glass = crate::glass::lies_on_glass(p);
    match (style, surface) {
        // (On the desktop it has its surface's pane, in the sidebar that
        // one's: [`crate::cards::Root`].)
        (GameStyle::Glass, Surface::Desktop { .. }) if on_glass => div(),
        (GameStyle::Glass, Surface::Sidebar) if on_glass => div().rounded(px(radius)).bg(p.surface_container.hsla()),
        (_, Surface::Panel(_)) | (GameStyle::Minimal, _) => div(),
        (GameStyle::Glass, Surface::Sidebar) => crate::cards::now_playing::glass(p, radius, 1.0),
        (GameStyle::Glass, _) => crate::cards::now_playing::glass(p, radius * u, 1.0),
        (GameStyle::Solid, Surface::Sidebar) => div().rounded(px(radius)).bg(p.surface_container.hsla()),
        (GameStyle::Solid, _) if crate::m3::on() => crate::cards::now_playing::glass(p, radius * u, 1.0),
        (GameStyle::Solid, _) => div().rounded(px(radius * u)).bg(p.surface_container.hsla()).shadow(crate::plugins::panel_fx::elevation(p, 1.0)),
    }
}

/// Whether the row stands under the game of plugin `id`: in the sidebar,
/// unless its setting hides it.
pub fn has_foot(surface: &Surface, id: &str, cx: &App) -> bool {
    matches!(surface, Surface::Sidebar) && buttons(crate::state::config(cx).read(cx).get(), id)
}

fn buttons(cfg: &ShellConfig, id: &str) -> bool {
    cfg.plugins.setting(id, BUTTONS_KEY, true)
}

/// Whether cells `cell` px wide are hard to hit.
fn small(cell: f32) -> bool {
    cell < SMALL_CELL_PX
}

/// The row under the game of plugin `id`, whose cells are `cell` px wide.
pub fn foot(id: &'static str, cell: f32, look: Look) -> Div {
    let p = look.p;
    let button = |action: &'static str, glyph: &'static str, label: &'static str, color: Color, tint: Option<Color>| {
        let hover = p.on_surface.with_alpha(alpha::HOVER);
        let ring = look.accent;
        div()
            .id((action, 0usize))
            .h_full()
            .min_w(px(0.0))
            .px(px(FOOT_PAD_X_PX - FOCUS_LINE_PX))
            .rounded_full()
            .row()
            .items_center()
            .gap(px(tokens::XS))
            .cursor_pointer()
            .focusable()
            .tab_index(0)
            .border(px(FOCUS_LINE_PX))
            .border_color(gpui::transparent_black())
            .focus_visible(move |s| s.bg(hover.hsla()).border_color(ring.hsla()))
            .when_some(tint, |el, tint| el.bg(tint.hsla()))
            .hover(move |s| s.bg(hover.hsla()))
            .text_size(px(text::label()))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color.hsla())
            .child(icon(glyph, FOOT_ICON_PX, color))
            .child(div().min_w(px(0.0)).truncate().child(label))
    };
    let card = crate::glass::opaque(p.surface_container, p);
    let quiet = look.quiet_on(card);
    let (color, tint) = if small(cell) { (ensure_contrast(look.accent, card.tinted(look.accent, FOOT_TINT_ALPHA), READABLE), Some(look.accent.with_alpha(FOOT_TINT_ALPHA))) } else { (quiet, None) };
    div()
        .h(px(FOOT_H))
        .flex_none()
        .row()
        .items_center()
        .justify_between()
        .gap(px(tokens::SM))
        // Enter and Space press the button, not the board.
        .on_key_down(|e: &KeyDownEvent, _, cx| {
            if is_press(&e.keystroke.key) {
                cx.stop_propagation();
            }
        })
        .child(button("game-enlarge", "expand", t("Enlarge"), color, tint).on_click(move |_, _, cx| crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some(id.into()), cx))))
        .child(button("game-settings", "sliders", t("Settings"), quiet, None).on_click(move |_, _, cx| crate::state::open_studio_at(Some(format!("plugins/{id}/settings")), cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::desktop_cards::GAMES;

    #[test]
    fn a_card_keeps_its_solid_look_until_another_is_picked() {
        // A file from before the setting, and one with a look of its own.
        let old: ShellConfig = toml::from_str("[plugins.settings.sudoku]\ndifficulty = \"hard\"\n[plugins.settings.2048]\nsidebar_style = \"minimal\"\n[plugins.settings.minesweeper]\nsidebar_style = \"wood\"").unwrap();
        assert_eq!(style(&old, "2048"), GameStyle::Minimal);
        for id in GAMES.into_iter().filter(|id| *id != "2048") {
            assert_eq!(style(&old, id), GameStyle::Solid, "{id}");
        }
        assert!(GAMES.into_iter().all(|id| style(&ShellConfig::default(), id) == GameStyle::Solid));
    }

    #[test]
    fn every_game_offers_a_sidebar_card() {
        for id in GAMES {
            assert!(crate::sidebar_tabs::SIDEBAR_WIDGETS.contains(&id), "{id}");
        }
    }

    /// In the narrowest sidebar (its cards are 252 px wide) the classic
    /// boards stay easy to hit; the largest point at the large board.
    #[test]
    fn the_narrowest_sidebar_points_at_the_large_board_only_for_tiny_cells() {
        let u = 252.0 / super::super::mines::view::REF_W;
        let cell = |field| super::super::mines::view::card_cell(field, u);
        assert!(!small(cell((9, 9))));
        assert!(small(cell((16, 16))) && small(cell((30, 16))) && small(cell((30, 24))));
    }
}
