//! Number slide (opt-in): the sliding number puzzle on boards from 3 × 3 to
//! 8 × 8, in a bar panel, a sidebar card and a desktop widget, with
//! `mandara msg number-slide`. One game is shared by all of them and kept
//! across restarts ([`crate::games::slide`]); settings in
//! `[plugins.settings.number-slide]`.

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

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AppContext as _, px, size};
use mandara_config::desktop_cards as dc;
use mandara_config::desktop_widgets::Anchor;
use mandara_i18n::tk;
use mandara_plugins::{ArgKind, ArgSpec, DesktopWidgetType, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};

use super::game_bar::{between, one_of, seed};
use crate::games::slide::board::{MAX_SIDE, MIN_SIDE};
use crate::games::slide::model::Slide;
use crate::games::slide::view::{SlideView, size as view_size};
use crate::games::sudoku::view::Surface;
use crate::games::tiles::board::Dir;
use crate::games::{self, clock::format_ms};

pub use crate::games::slide::model::ID;

const GLYPH: &str = "number-slide";
const ACTIONS: [&str; 5] = ["status", "new", "move", "tap", "undo"];

/// `3,2` (row, column from 1) on a board of `rows` × `cols`.
pub(super) fn parse_cell(s: &str, rows: usize, cols: usize) -> Result<usize, String> {
    let wanted = || between("value", "1,1", format_args!("{rows},{cols}"));
    let (r, c) = s.split_once(',').ok_or_else(wanted)?;
    let part = |v: &str, n: usize| v.trim().parse::<usize>().ok().filter(|v| (1..=n).contains(v)).ok_or_else(wanted);
    Ok((part(r, rows)? - 1) * cols + part(c, cols)? - 1)
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Number slide"), tk("Slide the numbered tiles into order, on boards from 3 × 3 to 8 × 8"), Some(Zone::Right)).opt_in(), |window, cx, panel_cx| {
        let model = games::model::<Slide>(cx);
        if panel_cx.is_card() {
            // A sidebar card: only the card (it holds the model while it lives).
            let sidebar = cx.new(|cx| SlideView::new(model, Surface::Sidebar, window, cx));
            return PluginInstance { sidebar: Some(sidebar.into()), ..PluginInstance::empty() };
        }
        let bar = super::game_bar::item(
            &model,
            GLYPH,
            |m, now| {
                m.game.as_ref().filter(|g| m.settings.bar_time && g.moves > 0 && !g.won)?;
                Some((format_ms(m.clock.elapsed_ms(now)), m.clock.running()))
            },
            window,
            cx,
        );
        let (w, h) = view_size(1.0);
        let panel = cx.new(|cx| SlideView::new(model, Surface::Panel(panel_cx), window, cx));
        PluginInstance { bar: Some(bar), panel: Some(PanelSpec { view: panel.into(), size: Rc::new(Cell::new(size(px(w), px(h)))) }), ..PluginInstance::empty() }
    });
    // The game's model goes (saved) with its last view: `games::join`.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    r.desktop_widget(
        DesktopWidgetType::new(ID, "card", tk("Number slide"), tk("Slide the numbers into order right on the desktop: click a tile, or use the arrows"), GLYPH, || vec![dc::new_card(dc::NUMBER_SLIDE, Anchor::Center)]).in_menu(),
    );
    r.command(
        ID,
        super::game_bar::command::<Slide>(ID, tk("Play number slide: a new board, moves, undo and the tiles"), |a, model, cx| {
            let action = a.get(0).unwrap_or("status");
            let value = a.get(1);
            let changed = model.update(cx, |m, cx| -> Result<bool, String> {
                if action == "status" {
                    return Ok(false);
                }
                let side = usize::from(m.game.as_ref().ok_or_else(|| mandara_i18n::t("Loading…").to_string())?.side);
                Ok(match action {
                    "new" => {
                        let side = value.map(|v| v.trim().parse::<u8>().ok().filter(|s| (MIN_SIDE..=MAX_SIDE).contains(s)).ok_or_else(|| between("value", MIN_SIDE, MAX_SIDE))).transpose()?;
                        m.new_game(side, seed(a)?, cx);
                        true
                    }
                    "move" => m.slide(value.and_then(Dir::parse).ok_or_else(|| one_of("value", &Dir::WORDS))?, false, cx),
                    "tap" => m.tap(parse_cell(value.unwrap_or_default(), side, side)?, cx),
                    "undo" => m.undo(cx),
                    _ => return Err(one_of("action", &ACTIONS)),
                })
            })?;
            let mut status = model.read(cx).status();
            status["changed"] = changed.into();
            Ok(status)
        })
        .arg(ArgSpec::optional("action", ArgKind::Enum, tk("what to do (default: status)")).choices(&ACTIONS))
        .arg(ArgSpec::optional("value", ArgKind::String, tk("a board size 3–8 for new, a direction for move, a cell (row,column) for tap")))
        .arg(ArgSpec::optional("seed", ArgKind::Integer, tk("deal this puzzle again (new only)")))
        .example("number-slide new 5")
        .example("number-slide tap 2,3")
        .example("number-slide move left")
        .example("number-slide status"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_parse_as_row_and_column_within_the_board() {
        assert_eq!(parse_cell("1,1", 4, 4), Ok(0));
        assert_eq!(parse_cell("2, 3", 4, 4), Ok(6));
        assert_eq!(parse_cell("16,30", 16, 30), Ok(479));
        for bad in ["", "3", "0,1", "5,1", "1,5", "a,b", "-1,2"] {
            assert!(parse_cell(bad, 4, 4).is_err(), "{bad}");
        }
    }
}
