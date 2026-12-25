//! Picture puzzle (opt-in): a jigsaw of an online photo, any picture of
//! yours, your wallpaper or the one that ships with it, from a dozen pieces to three hundred. A bar
//! panel, a sidebar card, a desktop widget and `mandara msg picture-puzzle`
//! share one puzzle, kept across restarts ([`crate::games::jigsaw`]);
//! settings in `[plugins.settings.picture-puzzle]`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AppContext as _, px, size};
use mandara_config::desktop_cards as dc;
use mandara_config::desktop_widgets::Anchor;
use mandara_i18n::{t, tk};
use mandara_services::commons::Subject;
use mandara_plugins::{ArgKind, ArgSpec, DesktopWidgetType, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};

use crate::games;
use crate::games::jigsaw::board::CELL;
use crate::games::jigsaw::model::{Cut, Jigsaw, count_index};
use crate::games::jigsaw::picture::Source;
use crate::games::jigsaw::view::{JigsawView, panel_size};
use crate::games::sudoku::view::Surface;

pub use crate::games::jigsaw::model::ID;

const GLYPH: &str = "jigsaw";
const ACTIONS: [&str; 10] = ["status", "new", "online", "open", "wallpaper", "built-in", "move", "turn", "tray", "undo"];

/// The ones that need a puzzle.
const ON_THE_TABLE: [&str; 4] = ["move", "turn", "tray", "undo"];

/// Says what is missing for `action` with `pieces` pieces there: a puzzle,
/// and how to get one. While one is made, the one there is about to go.
fn ready_for(action: &str, pieces: usize, making: bool) -> Result<(), String> {
    if !ON_THE_TABLE.contains(&action) {
        Ok(())
    } else if making {
        Err(t("The puzzle is still being made").into())
    } else if pieces == 0 {
        Err(t("There is no puzzle yet. Start one with `picture-puzzle new`.").into())
    } else {
        Ok(())
    }
}

/// `2,3` or `2.5,1`: a place in cells of the picture, column first, `1,1`
/// the first piece's own.
fn parse_place(s: &str) -> Option<(i32, i32)> {
    /// Far past any table.
    const FAR: f32 = 1000.0;
    let part = |v: &str| v.trim().parse::<f32>().ok().filter(|v| v.abs() <= FAR).map(|v| ((v - 0.5) * CELL as f32).round() as i32);
    let (x, y) = s.split_once(',')?;
    Some((part(x)?, part(y)?))
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Picture puzzle"), tk("Turn any picture into a jigsaw and put it together piece by piece"), Some(Zone::Right)).opt_in(), |window, cx, panel_cx| {
        let model = games::model::<Jigsaw>(cx);
        if panel_cx.is_card() {
            // A sidebar card: only the card (it holds the model while it lives).
            let sidebar = cx.new(|cx| JigsawView::new(model, Surface::Sidebar, window, cx));
            return PluginInstance { sidebar: Some(sidebar.into()), ..PluginInstance::empty() };
        }
        let bar = super::game_bar::item(
            &model,
            GLYPH,
            |m, _| {
                let g = m.game.as_ref().filter(|g| m.settings.bar_progress && g.moves > 0 && !g.won())?;
                Some((crate::bidi::ltr_isolate(&format!("{}/{}", g.placed(), g.len())), false))
            },
            window,
            cx,
        );
        let (w, h) = panel_size();
        let panel = cx.new(|cx| JigsawView::new(model, Surface::Panel(panel_cx), window, cx));
        PluginInstance { bar: Some(bar), panel: Some(PanelSpec { view: panel.into(), size: Rc::new(Cell::new(size(px(w), px(h)))) }), ..PluginInstance::empty() }
    });
    // The game's model goes (saved) with its last view: `games::join`.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    r.desktop_widget(
        DesktopWidgetType::new(ID, "card", tk("Picture puzzle"), tk("Put a jigsaw of your own picture together right on the desktop"), GLYPH, || vec![dc::new_card(dc::PICTURE_PUZZLE, Anchor::Center)]).in_menu(),
    );
    r.command(
        ID,
        super::game_bar::command::<Jigsaw>(ID, tk("Play the picture puzzle: a new one from any picture, moving pieces, undo and where they lie"), |a, model, cx| {
            let action = a.get(0).unwrap_or("status");
            let (value, more) = (a.get(1), a.get(2));
            let changed = model.update(cx, |m, cx| -> Result<bool, String> {
                if action == "status" {
                    return Ok(false);
                }
                let n = m.game.as_ref().map_or(0, games::jigsaw::board::Game::len);
                // A number is a choice, whatever the settings say.
                let default = m.settings.cut();
                let cut = |v: Option<&str>| match v.map(|v| v.trim().parse::<u32>()) {
                    None => Ok(default),
                    Some(Ok(n)) => Ok(Cut { count: count_index(n), picked: true, ..default }),
                    Some(Err(_)) => Err("a number of pieces (12 to 300)".to_string()),
                };
                ready_for(action, n, m.making())?;
                let piece = || value.and_then(|v| v.trim().parse::<usize>().ok()).filter(|p| (1..=n).contains(p)).map(|p| p - 1).ok_or_else(|| format!("a piece from 1 to {n}"));
                Ok(match action {
                    "new" => {
                        let cut = cut(value)?;
                        m.next(cut, cx);
                        true
                    }
                    "online" => {
                        let subject = match value.map(str::trim).filter(|v| !v.is_empty()) {
                            None => m.subject(),
                            Some(v) => Subject::parse(v).ok_or_else(|| format!("a subject: {}", Subject::ALL.map(Subject::id).join(", ")))?,
                        };
                        let cut = cut(more)?;
                        m.start_online(subject, cut, cx);
                        true
                    }
                    "open" => {
                        let path = value.filter(|v| !v.trim().is_empty()).ok_or_else(|| "open <picture file> [pieces]".to_string())?;
                        let cut = cut(more)?;
                        m.start(Source::File(mandara_config::paths::expand_tilde(path)), cut, cx);
                        true
                    }
                    "wallpaper" => {
                        let cut = cut(value)?;
                        // The one on the monitor you are on.
                        let monitor = crate::outputs::focused_monitor(cx);
                        m.use_wallpaper(cut, monitor.as_deref(), cx)
                    }
                    "built-in" => {
                        let cut = cut(value)?;
                        m.start(Source::Builtin, cut, cx);
                        true
                    }
                    "move" => {
                        let to = more.and_then(parse_place).ok_or_else(|| "move <piece> <column,row>".to_string())?;
                        m.put(piece()?, to, cx).is_some()
                    }
                    "turn" => m.turn(piece()?, cx).is_some(),
                    "tray" => m.to_tray(piece()?, 0, cx),
                    "undo" => m.undo(cx),
                    other => return Err(format!("unknown action {other:?}")),
                })
            })?;
            let mut status = model.read(cx).status();
            status["changed"] = changed.into();
            Ok(status)
        })
        .arg(ArgSpec::optional("action", ArgKind::Enum, tk("what to do (default: status)")).choices(&ACTIONS))
        .arg(ArgSpec::optional("value", ArgKind::String, tk("a number of pieces for new, wallpaper and built-in, a subject for online, a file for open, a piece for move, turn and tray")))
        .arg(ArgSpec::optional("more", ArgKind::String, tk("where to move the piece (column,row), or how many pieces to cut an opened picture into")))
        .example("picture-puzzle open ~/Pictures/beach.jpg 48")
        .example("picture-puzzle online birds 96")
        .example("picture-puzzle wallpaper 96")
        .example("picture-puzzle move 5 2,1")
        .example("picture-puzzle status"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_puzzle_a_move_says_how_to_start_one() {
        for action in ON_THE_TABLE {
            assert!(ACTIONS.contains(&action), "{action}");
            assert!(ready_for(action, 0, false).unwrap_err().contains("picture-puzzle new"), "{action}");
            assert!(!ready_for(action, 0, true).unwrap_err().contains("picture-puzzle new"), "{action}: one is on its way");
            assert_eq!(ready_for(action, 12, false), Ok(()));
            assert_eq!(ready_for(action, 12, true), ready_for(action, 0, true), "{action} would be lost with the old one");
        }
        for action in ACTIONS.into_iter().filter(|a| !ON_THE_TABLE.contains(a)) {
            assert_eq!(ready_for(action, 0, false), Ok(()), "{action}");
        }
    }

    #[test]
    fn places_parse_as_column_and_row_of_the_picture() {
        assert_eq!(parse_place("1,1"), Some((500, 500)));
        assert_eq!(parse_place("2.5, 1"), Some((2000, 500)));
        assert_eq!(parse_place("0,-1"), Some((-500, -1500)));
        for bad in ["", "2", "a,1", "1,", "NaN,1", "inf,1", "1e9,1"] {
            assert_eq!(parse_place(bad), None, "{bad}");
        }
    }
}
