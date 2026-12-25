//! The games' bar items and commands: what they have in common.

use std::rc::Rc;
use std::time::{Duration, Instant};

use mandara_i18n::t;
use mandara_plugins::{Args, Asker, CommandSpec, Output};
use serde_json::Value;

use gpui::{AnyView, App, Entity, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder as _, px};

use super::fn_view_observing;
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
    let model = model.clone();
    fn_view_observing(
        None,
        move |cx| Some(cx.observe(&model, |_, _, cx| cx.notify())),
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
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::slide::model::Slide;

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
