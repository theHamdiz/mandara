//! Planner input shares the latest layout across redraws. Its time runs in
//! reading order: earlier hours at the left, at the right in Arabic.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::{Cell, RefCell};

use gpui::{Bounds, Pixels, SharedString};
use mandara_i18n::{Lang, language, tf};

use crate::slider_model::Track;

/// Hours the planner spans, half of them on each side of now.
pub(super) const PLANNER_HOURS: i64 = 24;

type EndLabels = [SharedString; 2];

thread_local! {
    static END_LABELS: RefCell<Option<(Lang, EndLabels)>> = const { RefCell::new(None) };
}

/// "−12 h" and "+12 h" under the track, built once a language: a drag draws
/// them on every frame.
pub(super) fn end_labels() -> EndLabels {
    let lang = language();
    END_LABELS.with_borrow_mut(|kept| match kept {
        Some((of, labels)) if *of == lang => labels.clone(),
        _ => {
            let half = tf("{n} h", &[("n", &(PLANNER_HOURS / 2))]);
            let labels = ["−", "+"].map(|sign| crate::bidi::signed(sign, &half, lang.is_rtl()).into());
            kept.insert((lang, labels)).1.clone()
        }
    })
}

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

    #[test]
    fn the_ends_follow_the_language() {
        for (language, expected) in [(Lang::En, ["−12 h", "+12 h"]), (Lang::Ar, ["\u{200f}\u{200e}−12 س", "\u{200f}\u{200e}+12 س"]), (Lang::En, ["−12 h", "+12 h"])] {
            let _language = mandara_i18n::scoped(Some(language));
            assert_eq!(end_labels(), expected);
        }
    }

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
