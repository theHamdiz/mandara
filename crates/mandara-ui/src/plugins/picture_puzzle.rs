//! Picture puzzle (opt-in): a jigsaw of an online photo, any picture of
//! yours, your wallpaper or the one that ships with it, from a dozen pieces to three hundred. A bar
//! panel, a sidebar card, a desktop widget and `mandara msg picture-puzzle`
//! share one puzzle, kept across restarts ([`crate::games::jigsaw`]);
//! settings in `[plugins.settings.picture-puzzle]`.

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
use mandara_i18n::{t, tk};
use mandara_services::commons::Subject;
use mandara_plugins::{ArgKind, ArgSpec, DesktopWidgetType, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};

use super::game_bar::{between, one_of, usage};
use crate::games;
use crate::games::jigsaw::board::{CELL, COUNTS};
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
                let cut = |name: &str, v: Option<&str>| match v.map(|v| v.trim().parse::<u32>()) {
                    None => Ok(default),
                    Some(Ok(n)) => Ok(Cut { count: count_index(n), picked: true, ..default }),
                    Some(Err(_)) => Err(between(name, COUNTS[0], COUNTS[COUNTS.len() - 1])),
                };
                ready_for(action, n, m.making())?;
                let piece = || value.and_then(|v| v.trim().parse::<usize>().ok()).filter(|p| (1..=n).contains(p)).map(|p| p - 1).ok_or_else(|| between("value", 1, n));
                Ok(match action {
                    "new" => {
                        let cut = cut("value", value)?;
                        m.next(cut, cx)
                    }
                    "online" => {
                        let subject = match value.map(str::trim).filter(|v| !v.is_empty()) {
                            None => m.subject(),
                            Some(v) => Subject::parse(v).ok_or_else(|| one_of("value", &Subject::ALL.map(Subject::id)))?,
                        };
                        let cut = cut("more", more)?;
                        m.start_online(subject, cut, cx);
                        true
                    }
                    "open" => {
                        let path = value.filter(|v| !v.trim().is_empty()).ok_or_else(|| usage("picture-puzzle open <picture file> [pieces]"))?;
                        let cut = cut("more", more)?;
                        m.start(Source::File(mandara_config::paths::expand_tilde(path)), cut, cx);
                        true
                    }
                    "wallpaper" => {
                        let cut = cut("value", value)?;
                        // The one on the monitor you are on.
                        let monitor = crate::outputs::focused_monitor(cx);
                        m.use_wallpaper(cut, monitor.as_deref(), cx)
                    }
                    "built-in" => {
                        let cut = cut("value", value)?;
                        m.start(Source::Builtin, cut, cx);
                        true
                    }
                    "move" => {
                        let to = more.and_then(parse_place).ok_or_else(|| usage("picture-puzzle move <piece> <column,row>"))?;
                        m.put(piece()?, to, cx).is_some()
                    }
                    "turn" => m.turn(piece()?, cx).is_some(),
                    "tray" => m.to_tray(piece()?, 0, cx),
                    "undo" => m.undo(cx),
                    _ => return Err(one_of("action", &ACTIONS)),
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

    /// Nothing starts without a wallpaper, and nothing is lost: the table
    /// says so, and so does the answer.
    #[test]
    fn a_new_puzzle_that_cannot_start_changes_nothing() {
        use crate::games::testing::{in_shell, set, set_game};
        in_shell(async |mut cx| {
            let mut r = PluginRegistry::default();
            register(&mut r);
            let model = cx.update(games::model::<Jigsaw>);
            model.update(&mut cx, |m, _| m.loaded = true);
            let changed = |words: &str| {
                let words: Vec<String> = words.split(' ').map(String::from).collect();
                match cx.update(|cx| r.commands.execute(&words, cx)) {
                    Ok(mandara_plugins::Output::Value(v)) => v["changed"].as_bool().unwrap(),
                    _ => panic!("no answer at once"),
                }
            };
            set_game(&mut cx.clone(), ID, "picture", "wallpaper");
            set(&mut cx.clone(), |c| c.wallpaper.path = None);
            for command in ["picture-puzzle new", "picture-puzzle new 24", "picture-puzzle wallpaper"] {
                assert!(!changed(command), "{command}");
                assert!(model.read_with(&cx, |m, _| m.error.is_some() && !m.making()));
            }
            set_game(&mut cx.clone(), ID, "picture", "builtin");
            assert!(changed("picture-puzzle new") && model.read_with(&cx, |m, _| m.making()));
        });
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
