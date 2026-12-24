//! Minesweeper (opt-in): three classic levels and custom fields, with a
//! first click that always opens an area and, if you like, fields that
//! never need a guess. A bar panel, a sidebar card, a desktop widget and
//! `mandara msg minesweeper` share one game, kept across restarts
//! ([`crate::games::mines`]); settings in `[plugins.settings.minesweeper]`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AppContext as _, px, size};
use mandara_config::desktop_cards as dc;
use mandara_config::desktop_widgets::Anchor;
use mandara_i18n::tk;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, DesktopWidgetType, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};

use super::number_slide::parse_cell;
use crate::games::mines::board::{Level, State};
use crate::games::mines::model::{Mines, live_size};
use crate::games::mines::view::{MinesView, panel_size};
use crate::games::sudoku::view::Surface;
use crate::games::{self, clock::format_ms};

pub use crate::games::mines::model::ID;

const GLYPH: &str = "minesweeper";
const ACTIONS: [&str; 7] = ["status", "new", "open", "flag", "chord", "undo", "flag-mode"];

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Minesweeper"), tk("Clear the field without setting off a mine, from beginner to expert or a size of your own"), Some(Zone::Right)).opt_in(), |window, cx, panel_cx| {
        let model = games::model::<Mines>(cx);
        if panel_cx.is_card() {
            // A sidebar card: only the card (it holds the model while it lives).
            let sidebar = cx.new(|cx| MinesView::new(model, Surface::Sidebar, None, window, cx));
            return PluginInstance { sidebar: Some(sidebar.into()), ..PluginInstance::empty() };
        }
        let bar = super::game_bar::item(
            &model,
            GLYPH,
            |m, now| {
                m.game.as_ref().filter(|g| m.settings.bar_time && g.state == State::Playing)?;
                Some((format_ms(m.clock.elapsed_ms(now)), m.clock.running()))
            },
            window,
            cx,
        );
        // The panel follows the level's size.
        let (w, h) = panel_size(live_size());
        let panel_px = Rc::new(Cell::new(size(px(w), px(h))));
        let panel = cx.new(|cx| MinesView::new(model, Surface::Panel(panel_cx), Some(panel_px.clone()), window, cx));
        PluginInstance { bar: Some(bar), panel: Some(PanelSpec { view: panel.into(), size: panel_px }), ..PluginInstance::empty() }
    });
    // The game's model goes (saved) with its last view: `games::join`.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    r.desktop_widget(
        DesktopWidgetType::new(ID, "card", tk("Minesweeper"), tk("Clear a minefield right on the desktop: click to open, right click to flag"), GLYPH, || vec![dc::new_card(dc::MINESWEEPER, Anchor::Center)]).in_menu(),
    );
    r.command(
        ID,
        CommandSpec::new(ID, tk("Play minesweeper: a new field, opening, flags and the field as you see it"), |a, cx| {
            let action = a.get(0).unwrap_or("status");
            let value = a.get(1);
            let model = super::game_bar::for_command::<Mines>(cx);
            let changed = model.update(cx, |m, cx| -> Result<bool, String> {
                if action == "status" {
                    return Ok(false);
                }
                let shape = m.game.as_ref().ok_or_else(|| mandara_i18n::t("Loading…").to_string())?.shape;
                let cell = || parse_cell(value.unwrap_or_default(), shape.h.into(), shape.w.into());
                Ok(match action {
                    "new" => {
                        let level = value.map(|v| Level::parse(v).ok_or_else(|| format!("unknown level {v:?} (beginner, intermediate, expert, custom)"))).transpose()?;
                        let seed = a.get(2).map(|s| s.parse::<u64>().map_err(|e| format!("seed: {e}"))).transpose()?;
                        m.new_game(level, seed, cx);
                        true
                    }
                    "open" => m.open(cell()?, cx),
                    "flag" => m.mark(cell()?, cx),
                    "chord" => m.chord(cell()?, cx),
                    "undo" => m.undo(cx),
                    "flag-mode" => {
                        m.toggle_flag_mode(cx);
                        true
                    }
                    other => return Err(format!("unknown action {other:?}")),
                })
            })?;
            let mut status = model.read(cx).status();
            status["changed"] = changed.into();
            Ok(status)
        })
        .arg(ArgSpec::optional("action", ArgKind::Enum, tk("what to do (default: status)")).choices(&ACTIONS))
        .arg(ArgSpec::optional("value", ArgKind::String, tk("a level for new, a cell (row,column) for open, flag and chord")))
        .arg(ArgSpec::optional("seed", ArgKind::Integer, tk("deal this puzzle again (new only)")))
        .example("minesweeper new expert")
        .example("minesweeper open 5,5")
        .example("minesweeper flag 1,3")
        .example("minesweeper status"),
    );
}
