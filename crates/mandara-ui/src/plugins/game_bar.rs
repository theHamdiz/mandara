//! The puzzle games' bar items and commands: what the three have in common.

use std::time::{Duration, Instant};

use gpui::{AnyView, App, Entity, IntoElement, ParentElement, Styled, Window, div, prelude::FluentBuilder as _, px};

use super::fn_view_observing;
use crate::fonts::tabular_nums;
use crate::games::{self, Game, attention::Played};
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

/// The model for a `mandara msg` command: its save is read on the first
/// one, and it is let go a while after the last.
pub(super) fn for_command<T: Game + Played>(cx: &mut App) -> Entity<T> {
    let model = games::model::<T>(cx);
    games::keep_for_command::<T>(cx);
    model.update(cx, |m, cx| m.ensure_loaded(cx));
    model
}
