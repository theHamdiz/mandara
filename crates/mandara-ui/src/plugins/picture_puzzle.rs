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
use mandara_i18n::tk;
use mandara_services::commons::Subject;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, DesktopWidgetType, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};

use crate::games;
use crate::games::jigsaw::board::CELL;
use crate::games::jigsaw::model::{Jigsaw, count_index};
use crate::games::jigsaw::picture::Source;
use crate::games::jigsaw::view::{JigsawView, panel_size};
use crate::games::sudoku::view::Surface;

pub use crate::games::jigsaw::model::ID;

const GLYPH: &str = "jigsaw";
const ACTIONS: [&str; 10] = ["status", "new", "online", "open", "wallpaper", "built-in", "move", "turn", "tray", "undo"];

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
        CommandSpec::new(ID, tk("Play the picture puzzle: a new one from any picture, moving pieces, undo and where they lie"), |a, cx| {
            let action = a.get(0).unwrap_or("status");
            let (value, more) = (a.get(1), a.get(2));
            let model = super::game_bar::for_command::<Jigsaw>(cx);
            let changed = model.update(cx, |m, cx| -> Result<bool, String> {
                if action == "status" {
                    return Ok(false);
                }
                if !m.loaded {
                    return Err(mandara_i18n::t("Loading…").into());
                }
                let n = m.game.as_ref().map_or(0, games::jigsaw::board::Game::len);
                let count = |v: Option<&str>| v.map_or(Ok(m.settings.count), |v| v.trim().parse::<u32>().map(count_index).map_err(|_| "a number of pieces (12 to 300)".to_string()));
                let piece = || value.and_then(|v| v.trim().parse::<usize>().ok()).filter(|p| (1..=n).contains(p)).map(|p| p - 1).ok_or_else(|| format!("a piece from 1 to {n}"));
                let turned = m.settings.turned;
                Ok(match action {
                    "new" => {
                        let count = count(value)?;
                        m.next(count, turned, cx);
                        true
                    }
                    "online" => {
                        let subject = match value.map(str::trim).filter(|v| !v.is_empty()) {
                            None => m.subject(),
                            Some(v) => Subject::parse(v).ok_or_else(|| format!("a subject: {}", Subject::ALL.map(Subject::id).join(", ")))?,
                        };
                        let count = count(more)?;
                        m.start_online(subject, count, turned, cx);
                        true
                    }
                    "open" => {
                        let path = value.filter(|v| !v.trim().is_empty()).ok_or_else(|| "open <picture file> [pieces]".to_string())?;
                        let count = count(more)?;
                        m.start(Source::File(mandara_config::paths::expand_tilde(path)), count, turned, cx);
                        true
                    }
                    "wallpaper" => {
                        let count = count(value)?;
                        // The one on the monitor you are on.
                        let monitor = crate::outputs::focused_monitor(cx);
                        m.use_wallpaper(count, turned, monitor.as_deref(), cx)
                    }
                    "built-in" => {
                        let count = count(value)?;
                        m.start(Source::Builtin, count, turned, cx);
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
    fn places_parse_as_column_and_row_of_the_picture() {
        assert_eq!(parse_place("1,1"), Some((500, 500)));
        assert_eq!(parse_place("2.5, 1"), Some((2000, 500)));
        assert_eq!(parse_place("0,-1"), Some((-500, -1500)));
        for bad in ["", "2", "a,1", "1,", "NaN,1", "inf,1", "1e9,1"] {
            assert_eq!(parse_place(bad), None, "{bad}");
        }
    }
}
