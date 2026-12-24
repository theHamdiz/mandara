//! The header strip of a sheet that scrolls (the plugin sheets).
//!
//! At the top a sheet's close button floats over its own header, which
//! keeps clear of it. Scrolled, anything may pass under the button, so a
//! slim strip with the sheet's name takes its place: what scrolls goes
//! under the strip, never under a button alone.
//!
//! The strip follows the scroll position: no timer, no animation, and
//! nothing is drawn while the sheet is at its top.

use gpui::{AnyElement, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, ScrollHandle, Styled as _, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;

use crate::tokens::*;

/// The strip's height.
const HEIGHT: f32 = DIM_52_PX;
/// The strip is solid once this much scrolled away, and its name and edge
/// show after as much again: before anything reaches the close button.
const SOLID_AFTER: f32 = SPACE_12_PX;

/// How much of the strip shows, and where the close button is.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Strip {
    /// Its background, `0..=1`.
    solid: f32,
    /// Its name and lower edge, `0..=1`.
    name: f32,
}

impl Strip {
    /// The strip for a sheet scrolled as far as `scroll` says.
    pub(super) fn of(scroll: &ScrollHandle) -> Self {
        Self::at(-f32::from(scroll.offset().y))
    }

    fn at(scrolled: f32) -> Self {
        Self { solid: (scrolled / SOLID_AFTER).clamp(0.0, 1.0), name: ((scrolled - SOLID_AFTER) / SOLID_AFTER).clamp(0.0, 1.0) }
    }

    /// The top of a close button `size` tall that rests at `top`: it moves
    /// to the middle of the strip.
    pub(super) fn close_top(self, top: f32, size: f32) -> f32 {
        top + ((HEIGHT - size) / 2.0 - top) * self.solid
    }

    /// The strip over the sheet's top edge, `name` starting `pad` in and
    /// ending before the close button's `room`. `None` at the top.
    pub(super) fn element(self, name: String, (pad, room): (f32, f32), radius: f32, p: &MandaraPalette) -> Option<AnyElement> {
        let rtl = mandara_i18n::language().is_rtl();
        (self.solid > 0.0).then(|| {
            div()
                .id("sheet-strip")
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(HEIGHT))
                .rounded_t(px(radius))
                .bg(p.surface_container_low.with_alpha(self.solid).hsla())
                // What it covers can't be pressed through it, but scrolls.
                .block_mouse_except_scroll()
                .row()
                .items_center()
                .when(rtl, |el| el.pr(px(pad)).pl(px(room)))
                .when(!rtl, |el| el.pl(px(pad)).pr(px(room)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(TEXT_15_PX))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.on_surface.hsla())
                        .line_clamp(1)
                        .text_ellipsis()
                        .opacity(self.name)
                        .child(mandara_ui::bidi::paragraph(name)),
                )
                .child(div().absolute().bottom_0().left_0().right_0().h(px(BORDER_1_PX)).bg(super::grouped::hairline(p)).opacity(self.name))
                .into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_drawn_at_the_top_and_the_strip_holds_the_button_once_scrolled() {
        let p = mandara_theme::engine::default_palette(true);
        let drawn = |scrolled: f32| Strip::at(scrolled).element("Weather".into(), (SPACE_24_PX, DIM_52_PX), 0.0, &p).is_some();
        // At rest, and pulled past the top.
        assert!(!drawn(0.0) && !drawn(-SPACE_12_PX) && drawn(1.0));
        assert_eq!(Strip::at(0.0).close_top(SPACE_24_PX, 34.0), SPACE_24_PX, "where it always was");
        let scrolled = Strip::at(SOLID_AFTER * 2.0);
        assert_eq!(scrolled, Strip { solid: 1.0, name: 1.0 });
        let top = scrolled.close_top(SPACE_24_PX, 34.0);
        assert_eq!(top, HEIGHT - top - 34.0, "in the middle of the strip");
        assert_eq!(Strip::at(SOLID_AFTER).name, 0.0, "the name waits for a solid strip");
    }
}
