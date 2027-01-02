//! Horizontal strips (filter chips, collection pickers) that scroll the way
//! people expect, not only with a horizontal wheel or touchpad:
//!
//! * a vertical wheel scrolls them sideways;
//! * they can be grabbed and dragged; a press that moved more than
//!   [`DRAG_SLOP_PX`] is a drag, and [`HStrip::dragged`] tells the chips
//!   inside to ignore the click that ends it;
//! * small chevron buttons appear at an edge with more beyond it and page
//!   the strip by most of its width.
//!
//! In right-to-left languages the first chip is at the right. GPUI scrolls
//! only what lies past the right edge, so a strip wider than its place is
//! packed to the left there and starts scrolled all the way to the right.
//! Whether it is wider is known once it was laid out, so a change between
//! the two (a filter, a resize) asks for one more frame.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, ScrollHandle, Stateful, StatefulInteractiveElement as _, Styled as _, div, point,
    prelude::FluentBuilder as _, px,
};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

use crate::bidi::Bidi as _;
use crate::components::glass::{self, Lit as _};
use crate::icons::icon;

/// Movement (logical px) after which a press is a drag, not a click.
pub const DRAG_SLOP_PX: f32 = 4.0;
/// Chevron buttons: side, glyph size and how far one press pages (share of
/// the visible width).
const CHEVRON_PX: f32 = 24.0;
const CHEVRON_ICON_PX: f32 = 13.0;
const PAGE_SHARE: f32 = 0.7;
/// Offsets closer than this to an end count as at that end.
const EDGE_EPSILON_PX: f32 = 1.0;

#[derive(Copy, Clone)]
struct Drag {
    start_x: f32,
    start_offset: f32,
    moved: bool,
}

/// A strip's scroll position and its drag in progress.
#[derive(Clone, Default)]
pub struct HStrip {
    pub scroll: ScrollHandle,
    drag: Rc<Cell<Option<Drag>>>,
    /// Right to left: the scroll range the position was last set for.
    rtl_range: Rc<Cell<f32>>,
    /// Right to left: how far the strip was scrolled from its right end then.
    rtl_gone: Rc<Cell<f32>>,
}

/// The offset (≤ 0) and range to keep for a strip whose scroll range is
/// `max`: right to left, the distance from the right end stays the same
/// when the range changes, so a new strip shows its first chip.
fn settled(offset: f32, seen: f32, max: f32, rtl: bool) -> (f32, f32) {
    match (rtl, max > EDGE_EPSILON_PX) {
        (true, true) => ((offset - (max - seen)).clamp(-max, 0.0), max),
        (true, false) => (0.0, 0.0),
        // Back in a left-to-right language: from the left again.
        (false, _) => (if seen > 0.0 { 0.0 } else { offset }, 0.0),
    }
}

impl HStrip {
    pub fn new() -> Self {
        Self::default()
    }

    /// The press under way moved far enough to be a drag: a chip's click
    /// handler should do nothing.
    pub fn dragged(&self) -> bool {
        self.drag.get().is_some_and(|d| d.moved)
    }

    /// Right to left: the row was laid out for another scroll range than
    /// it turned out to have, so it may be packed to the wrong side.
    fn unsettled(&self) -> bool {
        let seen = self.rtl_range.get();
        let (_, range) = settled(self.scroll.offset().x.into(), seen, self.scroll.max_offset().x.into(), crate::bidi::rtl());
        (range - seen).abs() > EDGE_EPSILON_PX
    }

    /// The offset the strip was left at. GPUI clamps it as soon as fewer
    /// chips are laid out, which would lose the place from the right end.
    fn left_at(&self, max: f32) -> f32 {
        let (offset, seen) = (f32::from(self.scroll.offset().x), self.rtl_range.get());
        if max < seen && offset <= EDGE_EPSILON_PX - max { self.rtl_gone.get() - seen } else { offset }
    }

    /// Moves to `x` (≤ 0), clamped to the content.
    fn set_x(scroll: &ScrollHandle, x: f32) {
        let max = f32::from(scroll.max_offset().x).max(0.0);
        let y = scroll.offset().y;
        scroll.set_offset(point(px(x.clamp(-max, 0.0)), y));
    }

    /// Scrolls as little as shows child `at` whole, clear of the chevron
    /// that stands at an end with more beyond it. It goes by where the child
    /// was last laid out.
    pub fn reveal(&self, at: usize) {
        let Some(child) = self.scroll.bounds_for_item(at) else { return };
        let view = self.scroll.bounds();
        let (start, end) = (f32::from(child.left() - view.left()) - CHEVRON_PX, f32::from(child.right() - view.left()) + CHEVRON_PX);
        let (x, width) = (f32::from(self.scroll.offset().x), f32::from(view.size.width));
        if start + x < 0.0 || end - start > width {
            Self::set_x(&self.scroll, -start);
        } else if end + x > width {
            Self::set_x(&self.scroll, width - end);
        }
    }

    /// The scrolling row (`overflow_x_scroll`, tracked), with the wheel and
    /// drag handling. It already runs in reading order, which the scroll
    /// range relies on: add the children and other layout styles to it.
    pub fn row(&self, id: impl Into<ElementId>) -> Stateful<Div> {
        let (wheel, down, moving, drag_down, drag_move, drag_up, drag_out) =
            (self.scroll.clone(), self.scroll.clone(), self.scroll.clone(), self.drag.clone(), self.drag.clone(), self.drag.clone(), self.drag.clone());
        let rtl = crate::bidi::rtl();
        let old = self.scroll.offset();
        let max = f32::from(self.scroll.max_offset().x);
        let (x, range) = settled(self.left_at(max), self.rtl_range.get(), max, rtl);
        self.rtl_range.set(range);
        self.rtl_gone.set(range + x);
        if x != f32::from(old.x) {
            self.scroll.set_offset(point(px(x), old.y));
        }
        let strip = self.clone();
        div()
            .on_children_prepainted(move |_, window, _| {
                if strip.unsettled() {
                    window.request_animation_frame();
                }
            })
            .id(id)
            .row()
            .when(range > 0.0, |el| el.justify_end())
            // GPUI turns a vertical wheel sideways too: with ours below, a
            // step would count twice, or cancel out right to left.
            .restrict_scroll_to_axis()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(move |e, window, cx| {
                let d = e.delta.pixel_delta(window.line_height());
                // A plain vertical wheel: scroll sideways. Horizontal deltas
                // (touchpads, tilt wheels) are handled by the scroll itself.
                if d.y.abs() > d.x.abs() {
                    // Down goes on towards the last chip.
                    let along = if rtl { -d.y } else { d.y };
                    Self::set_x(&wheel, f32::from(wheel.offset().x) + f32::from(along));
                    window.refresh();
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Left, move |e, _, _| {
                drag_down.set(Some(Drag { start_x: e.position.x.into(), start_offset: down.offset().x.into(), moved: false }));
            })
            .on_mouse_move(move |e, window, _| {
                let Some(mut d) = drag_move.get() else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    drag_move.set(None);
                    return;
                }
                let dx = f32::from(e.position.x) - d.start_x;
                if !d.moved && dx.abs() < DRAG_SLOP_PX {
                    return;
                }
                d.moved = true;
                drag_move.set(Some(d));
                Self::set_x(&moving, d.start_offset + dx);
                window.refresh();
            })
            // Chips' clicks run first (they read `dragged`), then the drag ends.
            .on_mouse_up(MouseButton::Left, move |_, _, _| drag_up.set(None))
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| drag_out.set(None))
    }

    /// `row` with chevrons over the ends that have more beyond them.
    pub fn with_chevrons(&self, id: &'static str, row: Stateful<Div>, height: f32, palette: &MandaraPalette) -> AnyElement {
        let offset = -f32::from(self.scroll.offset().x);
        let max = f32::from(self.scroll.max_offset().x);
        let width = f32::from(self.scroll.bounds().size.width);
        let hover = glass::hover_veil(palette.on_surface, crate::glass::opaque(palette.surface_container_high, palette).mix(palette.primary, 0.18));
        let chevron = |side: &'static str, glyph: &'static str, toward: f32| {
            let scroll = self.scroll.clone();
            div()
                .id((id, if side == "left" { 0u64 } else { 1 }))
                .absolute()
                .top(px((height - CHEVRON_PX) / 2.0))
                .when(side == "left", |el| el.left_0())
                .when(side == "right", |el| el.right_0())
                .size(px(CHEVRON_PX))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .map(|el| glass::plate(el, palette.surface_container_high, CHEVRON_PX / 2.0, palette, || vec![crate::plugins::panel_fx::glow(palette.surface_dim.with_alpha(0.6), 8.0, 0.0, 2.0)]))
                .lit_on_hover(px(CHEVRON_PX / 2.0))
                .hover(move |s| s.bg(hover.hsla()))
                .child(icon(glyph, CHEVRON_ICON_PX, palette.on_surface))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let page = (width * PAGE_SHARE).max(CHEVRON_PX);
                    Self::set_x(&scroll, f32::from(scroll.offset().x) - toward * page);
                    window.refresh();
                })
        };
        div()
            .relative()
            .w_full()
            .h(px(height))
            .child(row.w_full().h(px(height)))
            .when(offset > EDGE_EPSILON_PX, |el| el.child(chevron("left", "chevron-left", -1.0)))
            .when(max - offset > EDGE_EPSILON_PX, |el| el.child(chevron("right", "chevron-right", 1.0)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Pixels, PlatformInput, Render, ScrollDelta, ScrollEvent, Styled as _, Window, WindowHandle, WindowOptions, canvas, div, point, px, size,
    };

    use super::{HStrip, settled};

    const WIDTH: f32 = 200.0;
    const CHIP: f32 = 80.0;

    /// A strip of `chips` chips in a window [`WIDTH`] wide.
    struct Strip {
        strip: HStrip,
        chips: usize,
        width: f32,
        /// Where the first chip was drawn.
        first: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    }

    impl Render for Strip {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let first = self.first.clone();
            let chips = (0..self.chips).map(move |i| {
                let first = first.clone();
                let mark = canvas(move |bounds, _, _| if i == 0 { first.set(bounds) }, |_, _, _, _| {}).size_full();
                div().flex_none().w(px(CHIP)).h_full().child(mark)
            });
            div().w(px(self.width)).h(px(CHIP)).child(self.strip.row("chips").w_full().h_full().children(chips))
        }
    }

    /// A filter that makes the chips fit, or not fit any more, moves them
    /// to the right edge with exactly one more frame.
    #[test]
    fn a_right_to_left_strip_repacks_when_a_filter_makes_it_fit() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            crate::test_app::run(&[|cx| {
                let window: WindowHandle<Strip> = cx
                    .open_window(WindowOptions::default(), |_, cx| cx.new(|_| Strip { strip: HStrip::new(), chips: 1, width: WIDTH, first: Default::default() }))
                    .expect("a window");
                // Draws once: whether another frame is asked for, and where
                // the first chip ends.
                let mut draw = |chips: usize| {
                    window
                        .update(cx, |view, window, cx| {
                            view.chips = chips;
                            window.resize(size(px(WIDTH), px(CHIP)));
                            cx.notify();
                        })
                        .expect("the window");
                    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).expect("a frame");
                    let view = window.read(cx).expect("the view");
                    (view.strip.unsettled(), f32::from(view.first.get().right()))
                };
                assert_eq!(draw(1), (false, WIDTH), "fits from the start");
                assert!(draw(5).0, "too many now");
                assert_eq!(draw(5), (false, WIDTH), "one more frame shows the first chip");
                assert!(draw(4).0, "fewer, still too many");
                assert_eq!(draw(4), (false, WIDTH), "the first chip stays in sight");
                assert!(draw(2).0, "filtered: they fit");
                assert_eq!(draw(2), (false, WIDTH), "at the right edge after one more frame");
                assert_eq!(draw(1), (false, WIDTH), "still fitting: nothing more to ask");
                draw(5);
                assert_eq!(draw(5), (false, WIDTH), "too many again");
                draw(3);
                assert_eq!(draw(3), (false, WIDTH), "fewer, still too many: the first chip stays in place");
            }]);
        });
    }

    /// Turning the wheel down goes on towards the last chip, by as much as
    /// the wheel says: at the left in Arabic, at the right in English.
    #[test]
    fn the_wheel_moves_a_strip_once_in_either_direction() {
        for lang in [mandara_i18n::Lang::En, mandara_i18n::Lang::Ar] {
            mandara_i18n::with_language(Some(lang), || {
                crate::test_app::run(&[|cx| {
                    let strip = HStrip::new();
                    let shown = strip.clone();
                    let window: WindowHandle<Strip> = cx
                        .open_window(WindowOptions::default(), |_, cx| cx.new(|_| Strip { strip: shown, chips: 5, width: WIDTH, first: Default::default() }))
                        .expect("a window");
                    let mut wheel = |down: f32| {
                        cx.update_window(window.into(), |view, window, cx| {
                            window.resize(size(px(WIDTH), px(CHIP)));
                            for _ in 0..2 {
                                cx.notify(view.entity_id());
                                window.draw(cx).clear(cx);
                            }
                            let event = ScrollEvent { position: point(px(WIDTH / 2.0), px(CHIP / 2.0)), delta: ScrollDelta::Pixels(point(px(0.0), px(-down))), ..Default::default() };
                            window.dispatch_event(PlatformInput::Scroll(event), cx);
                        })
                        .expect("the window");
                        f32::from(strip.scroll.offset().x)
                    };
                    let moved = [wheel(CHIP), wheel(5.0 * CHIP), wheel(-CHIP)];
                    let end = WIDTH - 5.0 * CHIP;
                    assert_eq!(moved, if crate::bidi::rtl() { [end + CHIP, 0.0, -CHIP] } else { [-CHIP, end, end + CHIP] }, "on by one chip, to the last one, back by one");
                }]);
            });
        }
    }

    /// A strip left at `offset` when its range was `seen`.
    fn left(offset: f32, seen: f32) -> HStrip {
        let strip = HStrip::new();
        strip.rtl_range.set(seen);
        strip.rtl_gone.set(seen + offset);
        strip.scroll.set_offset(point(px(offset), px(0.0)));
        strip
    }

    /// The layout cuts the offset to a smaller range before the strip sees
    /// it; a scroll sets it too, and may come as the range changes.
    #[test]
    fn a_cut_offset_is_told_from_a_scroll() {
        let now = |offset: f32, seen: f32, x: f32, max: f32| {
            let strip = left(offset, seen);
            strip.scroll.set_offset(point(px(x), px(0.0)));
            strip.left_at(max)
        };
        assert_eq!(now(-200.0, 200.0, -40.0, 40.0), -200.0, "cut to the smaller range");
        assert_eq!(now(-200.0, 200.0, -120.0, 200.0), -120.0, "scrolled");
        assert_eq!(now(-200.0, 200.0, -199.6, 200.0), -199.6, "scrolled a little");
        assert_eq!(now(-200.0, 200.0, -30.0, 100.0), -30.0, "scrolled as the range changed");
        assert_eq!(now(-200.0, 200.0, 0.0, 0.0), -200.0, "everything fits");
        assert_eq!(now(-150.0, 200.0, -100.0, 100.0), -150.0, "scrolled on, then cut");
    }

    /// A strip in a window that gets `wide`r after it was laid out: at its
    /// first chip it stays there, scrolled on it keeps the place.
    #[test]
    fn a_right_to_left_strip_keeps_its_place_in_a_wider_window() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            crate::test_app::run(&[|cx| {
                const CHIPS: usize = 8;
                const WIDER: f32 = 440.0;
                for scrolled in [0.0, 60.0] {
                    let window: WindowHandle<Strip> = cx
                        .open_window(WindowOptions::default(), |_, cx| cx.new(|_| Strip { strip: HStrip::new(), chips: CHIPS, width: WIDTH, first: Default::default() }))
                        .expect("a window");
                    let mut draw = |width: f32, by: f32| {
                        window
                            .update(cx, |view, _, cx| {
                                view.width = width;
                                let x = f32::from(view.strip.scroll.offset().x);
                                HStrip::set_x(&view.strip.scroll, x + by);
                                cx.notify();
                            })
                            .expect("the window");
                        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).expect("a frame");
                        f32::from(window.read(cx).expect("the view").first.get().right())
                    };
                    draw(WIDTH, 0.0);
                    assert_eq!(draw(WIDTH, 0.0), WIDTH);
                    assert_eq!(draw(WIDTH, scrolled), WIDTH + scrolled);
                    draw(WIDER, 0.0);
                    assert_eq!(draw(WIDER, 0.0), WIDER + scrolled, "scrolled by {scrolled}");
                }
            }]);
        });
    }

    /// Turning the wheel down goes on towards the last chip, at the left.
    #[test]
    fn the_wheel_moves_a_right_to_left_strip() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            crate::test_app::run(&[|cx| {
                let strip = HStrip::new();
                let shown = strip.clone();
                let window: WindowHandle<Strip> =
                    cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Strip { strip: shown, chips: 5, width: WIDTH, first: Default::default() })).expect("a window");
                let mut wheel = |down: f32| {
                    cx.update_window(window.into(), |view, window, cx| {
                        window.resize(size(px(WIDTH), px(CHIP)));
                        for _ in 0..2 {
                            cx.notify(view.entity_id());
                            window.draw(cx).clear(cx);
                        }
                        let event = ScrollEvent { position: point(px(WIDTH / 2.0), px(CHIP / 2.0)), delta: ScrollDelta::Pixels(point(px(0.0), px(-down))), ..Default::default() };
                        window.dispatch_event(PlatformInput::Scroll(event), cx);
                    })
                    .expect("the window");
                    f32::from(strip.scroll.offset().x)
                };
                let end = WIDTH - 5.0 * CHIP;
                assert_eq!(wheel(CHIP), end + CHIP);
                assert_eq!(wheel(5.0 * CHIP), 0.0, "the last chip");
                assert_eq!(wheel(-CHIP), -CHIP, "and back");
            }]);
        });
    }

    /// The chip in view stands clear of the chevron, in both directions; at
    /// an end there is none, so the strip goes all the way.
    #[test]
    fn revealing_a_chip_shows_it_beside_the_chevron() {
        for lang in [mandara_i18n::Lang::En, mandara_i18n::Lang::Ar] {
            mandara_i18n::with_language(Some(lang), || {
                crate::test_app::run(&[|cx| {
                    let strip = HStrip::new();
                    let shown = strip.clone();
                    let window: WindowHandle<Strip> =
                        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Strip { strip: shown, chips: 5, width: WIDTH, first: Default::default() })).expect("a window");
                    let mut reveal = |at: usize| {
                        cx.update_window(window.into(), |view, window, cx| {
                            window.resize(size(px(WIDTH), px(CHIP)));
                            for _ in 0..2 {
                                cx.notify(view.entity_id());
                                window.draw(cx).clear(cx);
                            }
                        })
                        .expect("the window");
                        strip.reveal(at);
                        f32::from(strip.scroll.offset().x)
                    };
                    let end = WIDTH - 5.0 * CHIP;
                    // The offset that puts chip `at` before the far chevron.
                    let beside = |at: usize| (at + 1) as f32 * CHIP + super::CHEVRON_PX - WIDTH;
                    let offsets = [reveal(2), reveal(2), reveal(4), reveal(0)];
                    let expected = [-beside(2), -beside(2), end, 0.0];
                    assert_eq!(offsets, if crate::bidi::rtl() { expected.map(|x| end - x) } else { expected });
                }]);
            });
        }
    }

    #[test]
    fn a_right_to_left_strip_starts_at_its_first_chip() {
        // Not laid out yet, or everything fits: nothing to scroll.
        assert_eq!(settled(0.0, 0.0, 0.0, true), (0.0, 0.0));
        // The first layout found 300 px too many: all the way to the right.
        assert_eq!(settled(0.0, 0.0, 300.0, true), (-300.0, 300.0));
        // Scrolled on, then the page got narrower: the same chips stay.
        assert_eq!(settled(-120.0, 300.0, 300.0, true), (-120.0, 300.0));
        assert_eq!(settled(-120.0, 300.0, 350.0, true), (-170.0, 350.0));
        // It fits again.
        assert_eq!(settled(-120.0, 300.0, 0.0, true), (0.0, 0.0));
        // Another language: from the left, then left alone.
        assert_eq!(settled(-120.0, 300.0, 300.0, false), (0.0, 0.0));
        assert_eq!(settled(-120.0, 0.0, 300.0, false), (-120.0, 0.0));
    }
}
