//! What a panel is made of: the sheet that is as tall as what it holds, its
//! top bar, hero, cards and list headings.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels, ScrollHandle, SharedString, Size, StatefulInteractiveElement as _, Styled as _, canvas, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

use super::{BODY_MEDIUM, CORNER_L_PLUS, CORNER_XL, Roles, TITLE_LARGE, TITLE_SMALL, Tone, corner, line};
use crate::bidi::Bidi as _;
use crate::scrollbar::{ScrollbarState, with_scrollbar};

/// How wide panels are: a compact window.
pub const PANEL_W: f32 = 412.0;
const PAD: f32 = 16.0;
/// What a sheet adds above and below its blocks.
pub const SHEET_PAD_Y: f32 = PAD * 1.5;
const GAP: f32 = 16.0;
pub(crate) const TOP_BAR_H: f32 = 56.0;
const HERO_PAD: f32 = 20.0;
const CARD_PAD: f32 = 16.0;
/// A height within this of the last one is the same.
const SAME_PX: f32 = 0.5;

/// A panel that takes the height of what it holds and scrolls where the
/// screen is lower. Kept by the panel's view.
pub struct Sheet {
    size: Rc<Cell<Size<Pixels>>>,
    scroll: ScrollHandle,
    bar: Rc<ScrollbarState>,
}

impl Sheet {
    /// Writes its size to the panel's `size`, which the shell follows.
    pub fn new(size: Rc<Cell<Size<Pixels>>>) -> Self {
        Self { size, scroll: ScrollHandle::new(), bar: ScrollbarState::new() }
    }

    /// The panel, `width` wide, around `blocks`.
    pub fn draw(&self, width: f32, blocks: impl IntoIterator<Item = AnyElement>, p: &MandaraPalette) -> AnyElement {
        let size = self.size.clone();
        // The body keeps its width and height while the panel springs open
        // around it: nothing wraps or moves on the way.
        let measure = canvas(
            move |b, _, _| {
                let now = Size { width: px(width), height: b.size.height };
                let was = size.get();
                if was.width != now.width || (was.height - now.height).abs() > px(SAME_PX) {
                    size.set(now);
                }
            },
            |_, (), _, _| {},
        );
        let body = div().relative().w(px(width)).flex_none().p(px(PAD)).pt(px(PAD / 2.0)).flex().flex_col().gap(px(GAP)).child(measure.absolute().top_0().left_0().size_full()).children(blocks);
        let scroller = div().id("m3-sheet").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(body);
        with_scrollbar(scroller, &self.scroll, &self.bar, p).size_full().into_any_element()
    }
}

/// The small top app bar: what the panel is, how it stands, its actions.
pub fn top_bar(title: impl Into<SharedString>, status: Option<SharedString>, actions: impl IntoIterator<Item = AnyElement>, p: &MandaraPalette) -> Div {
    div()
        .min_h(px(TOP_BAR_H))
        .pad_start(px(crate::kit::tokens::XS))
        .row()
        .items_center()
        .gap(px(crate::kit::tokens::XS))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(line(title, TITLE_LARGE, p.on_surface))
                .when_some(status, |el, s| el.child(line(s, BODY_MEDIUM, p.on_surface_variant))),
        )
        .children(actions)
}

/// The card that leads a panel, in a container of its own.
pub fn hero(tone: Tone) -> Div {
    div().w_full().flex_none().p(px(HERO_PAD)).rounded(corner(CORNER_XL)).bg(tone.bg.hsla()).text_color(tone.fg.hsla())
}

/// A filled card.
pub fn card(p: &MandaraPalette) -> Div {
    let tone = Tone::surface(p);
    div().w_full().flex_none().p(px(CARD_PAD)).rounded(corner(CORNER_L_PLUS)).bg(tone.bg.hsla()).text_color(tone.fg.hsla())
}

/// The heading over a list, with what stands at its end.
pub fn subheader(label: impl Into<SharedString>, trailing: Option<AnyElement>, p: &MandaraPalette) -> Div {
    div().px(px(crate::kit::tokens::XS)).pb(px(crate::kit::tokens::SM)).row().items_center().justify_between().gap(px(crate::kit::tokens::SM)).child(line(label, TITLE_SMALL, Roles::of(p).accent_text)).children(trailing)
}
