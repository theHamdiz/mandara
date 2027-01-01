//! Expressive lists: filled segments a hair apart, round at the list's ends
//! and around what is selected.

use gpui::{AnyElement, App, Corners, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

use super::{BODY_LARGE, BODY_MEDIUM, CORNER_L, CORNER_S, Tone, corner, line};
use crate::bidi::Bidi as _;
use crate::components::surfaces::Surface as _;

/// Between two segments.
pub const LIST_GAP: f32 = 2.0;
const PAD_X: f32 = 16.0;
const ITEM_GAP: f32 = 12.0;
/// One line of text, and two.
const ONE_LINE_H: f32 = 56.0;
const TWO_LINE_H: f32 = 72.0;

/// How tall an item with or without supporting text is.
pub const fn item_height(two_lines: bool) -> f32 {
    if two_lines { TWO_LINE_H } else { ONE_LINE_H }
}

/// Corners of the `index`th of `count` segments.
pub fn segment_corners(index: usize, count: usize) -> Corners<Pixels> {
    let (outer, inner) = (corner(CORNER_L), corner(CORNER_S));
    let top = if index == 0 { outer } else { inner };
    let bottom = if index + 1 >= count { outer } else { inner };
    Corners { top_left: top, top_right: top, bottom_left: bottom, bottom_right: bottom }
}

/// A list item, built up and then placed in its list ([`Item::at`]).
pub struct Item {
    id: ElementId,
    headline: SharedString,
    supporting: Option<(SharedString, Option<Color>)>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
    selected: bool,
}

impl Item {
    pub fn new(id: impl Into<ElementId>, headline: impl Into<SharedString>) -> Self {
        Self { id: id.into(), headline: headline.into(), supporting: None, leading: None, trailing: None, selected: false }
    }

    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = Some((text.into(), None));
        self
    }

    /// Supporting text in a colour of its own (an error).
    pub fn supporting_in(mut self, text: impl Into<SharedString>, ink: Color) -> Self {
        self.supporting = Some((text.into(), Some(ink)));
        self
    }

    pub fn leading(mut self, el: impl IntoElement) -> Self {
        self.leading = Some(el.into_any_element());
        self
    }

    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The segment as the `index`th of `count`, answering presses.
    pub fn at(self, index: usize, count: usize, p: &MandaraPalette, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
        let tone = self.tone(p);
        let (id, round) = (self.id.clone(), corner(CORNER_L));
        let el = self.segment(index, count, p).hover(move |s| s.bg(tone.hovered().hsla()).rounded(round)).cursor_pointer();
        el.on_click(move |_, window, cx| on_click(window, cx)).map(|el| crate::components::ripple::feedback(el, id, f32::from(round), tone.fg))
    }

    /// The segment, only to read.
    pub fn still(self, index: usize, count: usize, p: &MandaraPalette) -> Stateful<Div> {
        self.segment(index, count, p)
    }

    fn tone(&self, p: &MandaraPalette) -> Tone {
        if self.selected { Tone::secondary_container(p) } else { Tone::surface(p) }
    }

    fn segment(self, index: usize, count: usize, p: &MandaraPalette) -> Stateful<Div> {
        let tone = self.tone(p);
        let corners = if self.selected { Corners::all(corner(CORNER_L)) } else { segment_corners(index, count) };
        let quiet = if self.selected { tone.fg } else { p.on_surface_variant };
        div()
            .id(self.id)
            .w_full()
            .flex_none()
            .min_h(px(item_height(self.supporting.is_some())))
            .px(px(PAD_X))
            .row()
            .items_center()
            .gap(px(ITEM_GAP))
            .with_corners(corners)
            .bg(tone.bg.hsla())
            .text_color(tone.fg.hsla())
            .children(self.leading)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(line(self.headline, BODY_LARGE, tone.fg))
                    .when_some(self.supporting, |el, (text, ink)| el.child(line(text, BODY_MEDIUM, ink.unwrap_or(quiet)))),
            )
            .children(self.trailing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_round_at_its_ends() {
        let (first, middle, last, only) = (segment_corners(0, 3), segment_corners(1, 3), segment_corners(2, 3), segment_corners(0, 1));
        assert_eq!((first.top_left, first.bottom_left), (only.top_left, middle.top_left));
        assert_eq!((last.top_left, last.bottom_left), (middle.top_left, only.top_left));
        assert!(only.top_left > middle.top_left);
    }
}
