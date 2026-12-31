//! The games' bar items and commands: what they have in common.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::fmt::Display;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};
use mandara_plugins::{Args, Asker, CommandSpec, Output};
use serde_json::Value;

use gpui::{AnyView, App, Entity, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder as _, px};

use super::{follow, model_view};
use crate::fonts::tabular_nums;
use crate::games::{self, Game};
use crate::icons::icon;

const BAR_ICON_PX: f32 = 15.0;
const BAR_GAP_PX: f32 = 5.0;
/// The bar shows whole seconds.
const BAR_TICK: Duration = Duration::from_secs(1);

/// A bar item: the game's glyph and, while `text` has something to say,
/// that beside it (`true`: it changes every second).
pub(super) fn item<T: Game>(model: &Entity<T>, glyph: &'static str, text: fn(&T, Instant) -> Option<(String, bool)>, window: &mut Window, cx: &mut App) -> AnyView {
    let bar = model_view(
        None,
        move |palette, window, cx| {
            let shown = games::if_live::<T>(cx).and_then(|m| text(m.read(cx), Instant::now()));
            if shown.as_ref().is_some_and(|(_, ticks)| *ticks) {
                super::panel_fx::redraw_in(BAR_TICK, window, cx);
            }
            div()
                .flex()
                .items_center()
                .gap(px(BAR_GAP_PX))
                .child(icon(glyph, crate::style::bar_icon(BAR_ICON_PX), palette.on_surface))
                .when_some(shown, |el, (s, _)| el.child(div().font_features(tabular_nums()).child(s)))
                .into_any_element()
        },
        window,
        cx,
    );
    follow(&bar, model, cx);
    bar
}

/// A game's `mandara msg` command. Its save is read on the first one, which
/// waits for it: a key bound to a move works the first time. The model is
/// let go a while after the last. One whose caller has given up by then (it
/// was told that it took too long) doesn't run: asked again, it would run
/// twice.
pub(super) fn command<T: Game>(path: &'static str, summary: &'static str, run: impl Fn(&Args, &Entity<T>, &mut App) -> Result<Value, String> + 'static) -> CommandSpec {
    let run = Rc::new(run);
    CommandSpec::new_output(path, summary, move |args, cx| {
        let model = games::model::<T>(cx);
        games::keep_for_command::<T>(cx);
        let asker = Asker::current();
        if model.read(cx).is_loaded() {
            return if asker.begin() { run(args, &model, cx).map(Output::Value) } else { Err(t("The service did not reply").into()) };
        }
        let (answer, answered) = async_channel::bounded(1);
        let later = {
            // Weak: a game let go meanwhile takes its commands with it.
            let (run, args, model) = (run.clone(), args.clone(), model.downgrade());
            move |cx: &mut App| {
                if let Some(model) = model.upgrade().filter(|_| asker.begin()) {
                    let _ = answer.try_send(run(&args, &model, cx).map(|v| v.to_string()));
                }
            }
        };
        if games::when_loaded(&model, later, cx) { Ok(Output::Pending(answered)) } else { Err(t("Loading…").into()) }
    })
}

/// What a game's command says to an `argument` that is none of `choices`:
/// the words themselves are the same in every language.
pub(super) fn one_of(argument: &str, choices: &[&str]) -> String {
    tf("Argument <{name}> must be one of: {choices}", &[("name", &argument), ("choices", &choices.join(", "))])
}

/// The same to one that isn't from `least` to `most`: a number, or a cell.
pub(super) fn between(argument: &str, least: impl Display, most: impl Display) -> String {
    tf("Argument <{name}> must be between {minimum} and {maximum}", &[("name", &argument), ("minimum", &least), ("maximum", &most)])
}

/// The same where something is left out of `usage`.
pub(super) fn usage(usage: &str) -> String {
    tf("Not enough arguments; usage: {usage}", &[("usage", &usage)])
}

/// The seed a command names, if it does.
pub(super) fn seed(args: &Args) -> Result<Option<u64>, String> {
    args.get(2).map(|s| s.trim().parse().map_err(|_| between("seed", 0, u64::MAX))).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::slide::model::Slide;

    /// Whatever is wrong with a command, it is said in the person's language,
    /// and the words of the command stay what they are.
    #[test]
    fn a_wrong_command_is_answered_in_the_persons_language() {
        use crate::plugins::{minesweeper, number_slide, picture_puzzle, sudoku, tiles};
        use mandara_i18n::{Lang, with_language};
        crate::games::testing::in_shell(async |cx| {
            let mut r = mandara_plugins::PluginRegistry::default();
            for register in [sudoku::register, tiles::register, number_slide::register, minesweeper::register, picture_puzzle::register] {
                register(&mut r);
            }
            // Each game's save is read, and there is a game.
            async fn ready<T: Game>(there: fn(&T) -> bool, cx: &gpui::AsyncApp) {
                let model = cx.update(|cx| {
                    let model = games::model::<T>(cx);
                    games::keep_for_command::<T>(cx);
                    model.update(cx, T::load);
                    model
                });
                while !model.read_with(cx, |m, _| m.is_loaded() && there(m)) {
                    cx.background_executor().timer(Duration::from_millis(5)).await;
                }
            }
            ready::<crate::games::sudoku::model::Sudoku>(|m| m.game.is_some() && m.generating.is_none(), &cx).await;
            ready::<crate::games::tiles::model::Tiles>(|m| m.game.is_some(), &cx).await;
            ready::<Slide>(|m| m.game.is_some(), &cx).await;
            ready::<crate::games::mines::model::Mines>(|m| m.game.is_some(), &cx).await;
            ready::<crate::games::jigsaw::model::Jigsaw>(|_| true, &cx).await;
            let puzzle = cx.update(games::model::<crate::games::jigsaw::model::Jigsaw>);
            puzzle.update(&mut cx.clone(), |m, _| m.game = Some(crate::games::jigsaw::board::Game::new(0, (4, 3), 1, false)));
            for (words, stays) in [
                ("sudoku new evil", "easy, medium, hard, expert"),
                ("sudoku new hard -1", "<seed>"),
                ("sudoku select 0,1", "9,9"),
                ("sudoku digit 0", "<value>"),
                ("sudoku note", "<value>"),
                ("2048 new 9", "6"),
                ("2048 move sideways", "up, down, left, right"),
                ("number-slide new 2", "8"),
                ("number-slide new 4 -1", "<seed>"),
                ("number-slide move", "up, down, left, right"),
                ("number-slide tap 1", "1,1"),
                ("minesweeper new nightmare", "beginner, intermediate, expert, custom"),
                ("minesweeper new expert -1", "<seed>"),
                ("minesweeper open", "1,1"),
                ("minesweeper flag 99,1", "1,1"),
                ("minesweeper chord a", "1,1"),
                ("picture-puzzle new many", "300"),
                ("picture-puzzle wallpaper many", "300"),
                ("picture-puzzle built-in many", "300"),
                ("picture-puzzle online dragons", "birds"),
                ("picture-puzzle online birds many", "<more>"),
                ("picture-puzzle open", "picture-puzzle open <"),
                ("picture-puzzle open a.jpg many", "<more>"),
                ("picture-puzzle move 1", "picture-puzzle move <"),
                ("picture-puzzle move 99 1,1", "12"),
                ("picture-puzzle turn", "12"),
                ("picture-puzzle tray 0", "12"),
            ] {
                let say = |lang| with_language(Some(lang), || cx.update(|cx| r.commands.execute(&words.split(' ').map(String::from).collect::<Vec<_>>(), cx)).err().unwrap_or_else(|| panic!("{words} is fine")));
                let (en, ar) = (say(Lang::En), say(Lang::Ar));
                assert!(en.contains(stays) && ar.contains(stays), "{words}: {en} / {ar}");
                assert!(en.is_ascii() && ar.chars().any(crate::bidi::is_rtl_char), "{words}: {en} / {ar}");
                assert!(!en.starts_with(char::is_lowercase), "{en}");
            }
        });
    }

    /// The caller was told that it took too long, and may have asked again.
    /// Nothing but the caller's own word counts: its answer may still be
    /// waited for by then, as in the shell, where that ends a moment later.
    #[test]
    fn a_command_whose_caller_gave_up_does_not_run() {
        crate::games::testing::in_shell(async |cx| {
            let ran = Rc::new(std::cell::RefCell::new(Vec::new()));
            let spec = {
                let ran = ran.clone();
                command::<Slide>("slide", "", move |args, _, _| {
                    ran.borrow_mut().push(args.0.join(" "));
                    Ok(Value::Null)
                })
            };
            let ask = |asker: &Asker, word: &str| asker.asking(|| cx.update(|cx| (spec.handler)(&Args(vec![word.into()]), cx)));
            let (leaves, stays) = (Asker::default(), Asker::default());
            let (given_up, waits) = (ask(&leaves, "given up").unwrap(), ask(&stays, "waits").unwrap());
            assert!(ran.borrow().is_empty(), "the save is still read");
            leaves.give_up();
            assert!(waits.resolve().await.is_ok());
            assert!(given_up.resolve().await.is_err());
            assert_eq!(*ran.borrow(), ["waits"]);
            // The shell was busy and only now gets to it.
            assert!(ask(&leaves, "late").is_err());
            assert!(ask(&stays, "again").is_ok());
            assert_eq!(*ran.borrow(), ["waits", "again"]);
        });
    }
}
