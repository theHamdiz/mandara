//! Planner input shares the latest layout across redraws. Its time runs in
//! reading order: earlier hours at the left, at the right in Arabic.

use std::cell::Cell;

use gpui::{Bounds, Pixels};
use mandara_i18n::language;

use crate::slider_model::Track;

/// Where along the track's width (`0..=1` from its left edge) the time
/// `fraction` (`0` the earliest) is drawn.
pub(super) fn across(fraction: f32) -> f32 {
    if language().is_rtl() { 1.0 - fraction } else { fraction }
}

/// The time under the pointer: the inverse of [`across`].
pub(super) fn fraction(bounds: &Cell<Bounds<Pixels>>, x: Pixels) -> f32 {
    let bounds = bounds.get();
    Track::EDGE_TO_EDGE.value_at(f32::from(x), f32::from(bounds.origin.x), f32::from(bounds.size.width), language().is_rtl())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{point, px, size};

    use super::*;

    /// A prior handler follows relayout, while another planner keeps separate bounds.
    #[test]
    fn retained_handlers_follow_relayout_and_keep_independent_geometry() {
        let _language = mandara_i18n::scoped(Some(mandara_i18n::Lang::En));
        let bounds = Rc::new(Cell::new(Bounds::new(point(px(10.0), px(0.0)), size(px(100.0), px(10.0)))));
        let handler = bounds.clone();
        let other = Cell::new(Bounds::<Pixels>::default());
        assert!(Rc::ptr_eq(&bounds, &handler));
        assert_eq!(fraction(&handler, px(35.0)), 0.25);
        bounds.set(Bounds::new(point(px(20.0), px(0.0)), size(px(50.0), px(10.0))));
        assert_eq!(fraction(&handler, px(35.0)), 0.3);
        assert_eq!(fraction(&handler, px(-10.0)), 0.0);
        assert_eq!(fraction(&handler, px(100.0)), 1.0);
        assert_eq!(other.get(), Bounds::default());
        // The earliest hour is at the reading start, drawn and picked alike.
        for (language, earliest, latest) in [(mandara_i18n::Lang::En, 20.0, 70.0), (mandara_i18n::Lang::Ar, 70.0, 20.0)] {
            let _language = mandara_i18n::scoped(Some(language));
            assert_eq!(fraction(&handler, px(earliest)), 0.0);
            assert_eq!(fraction(&handler, px(latest)), 1.0);
            for time in [0.0, 0.25, 0.5, 1.0] {
                assert_eq!(fraction(&handler, px(20.0 + 50.0 * across(time))), time);
            }
        }
        bounds.set(Bounds::default());
        assert_eq!(fraction(&handler, px(0.5)), 0.5);
    }
}
