//! The mark of the chosen option in a row, list or grid.
//!
//! It is drawn in two parts, around the options: [`Under`] them is the lit
//! pill the chosen label rests on, [`Over`] them the clear glass that the
//! pill becomes on its way, bending the labels it passes. [`Chosen`] tells
//! both where the option is.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::{App, Bounds, Corners, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Window, point};

use crate::flow::{Flow, Shape};
use crate::material::{self, Optics};
use crate::sheet::filling;

#[derive(Copy, Clone, Default)]
enum Place {
    #[default]
    None,
    /// The chosen option: where it is in the window, and which it is.
    Option(Bounds<Pixels>, usize),
    Shape(Shape),
}

/// What [`Under`], [`Over`] and [`Chosen`] share, kept with the window for as
/// long as the mark is drawn.
#[derive(Default)]
pub struct Mark {
    place: Cell<Place>,
    flow: Cell<Option<Flow>>,
}

thread_local! {
    /// The mark whose options are being laid out.
    static CURRENT: RefCell<Option<Rc<Mark>>> = const { RefCell::new(None) };
}

fn current() -> Option<Rc<Mark>> {
    CURRENT.with_borrow(Clone::clone)
}

/// The mark of a choice. Its parent is `relative` and holds [`Under`] first,
/// then the options, the chosen one with a [`Chosen`] in it, then [`Over`].
/// One choice doesn't lie inside an option of another, and no option is a
/// cached view of its own: the chosen one tells its place on every frame.
pub fn selection(id: impl Into<ElementId>, fill: Hsla) -> (Under, Over) {
    (Under { id: id.into(), fill, radius: None, clipped: false, opacity: 1.0, line: None }, Over { radius: None, clipped: false })
}

/// The bar under the chosen tab, `thick`: as wide as its [`Chosen`] and on
/// its lower edge. It stretches to the next tab and is drawn in there. It is
/// plain colour, not glass, and needs no [`Over`].
pub fn underline(id: impl Into<ElementId>, fill: Hsla, thick: Pixels) -> Under {
    Under { line: Some(thick), ..selection(id, fill).0 }
}

/// Where the bar of `shape` is: from the following drop to the front.
fn stretched(shape: &Shape, thick: Pixels) -> Bounds<Pixels> {
    let body = shape.body;
    let (mut left, mut right) = (body.left(), body.right());
    if let Some(drop) = shape.drop {
        (left, right) = (left.min(drop.left()), right.max(drop.right()));
    }
    Bounds::from_corners(point(left, body.bottom() - thick), point(right, body.bottom()))
}

/// The mark at rest. See [`selection`].
pub struct Under {
    id: ElementId,
    fill: Hsla,
    radius: Option<Pixels>,
    clipped: bool,
    opacity: f32,
    line: Option<Pixels>,
}

/// The mark on its way. See [`selection`].
pub struct Over {
    radius: Option<Pixels>,
    clipped: bool,
}

/// Fills the chosen option, which its number tells from the others. See
/// [`selection`].
pub struct Chosen(pub usize);

impl Under {
    /// With these corners instead of round ends.
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    /// Cut off at the parent's edges, for lists that scroll.
    pub fn clipped(mut self) -> Self {
        self.clipped = true;
        self
    }
}

impl Under {
    /// Fading with the option it marks.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
}

impl Over {
    /// As [`Under::radius`].
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    /// As [`Under::clipped`].
    pub fn clipped(mut self) -> Self {
        self.clipped = true;
        self
    }
}

/// Runs `paint` inside `bounds` only, if `clipped`.
fn within(window: &mut Window, clipped: bool, bounds: Bounds<Pixels>, paint: impl FnOnce(&mut Window)) {
    let mask = clipped.then(|| gpui::ContentMask::rect(bounds));
    window.with_content_mask(mask, paint);
}

macro_rules! fills_parent {
    ($element:ty, $id:expr) => {
        impl IntoElement for $element {
            type Element = Self;

            fn into_element(self) -> Self {
                self
            }
        }

        impl Element for $element {
            type RequestLayoutState = ();
            type PrepaintState = Option<Rc<Mark>>;

            fn id(&self) -> Option<ElementId> {
                ($id)(self)
            }

            fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
                None
            }

            fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
                (window.request_layout(filling(), [], cx), ())
            }

            fn prepaint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) -> Option<Rc<Mark>> {
                self.place(id, bounds, window)
            }

            fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), mark: &mut Option<Rc<Mark>>, window: &mut Window, _: &mut App) {
                if let Some(mark) = mark {
                    self.draw(mark, bounds, window);
                }
            }
        }
    };
}

fills_parent!(Under, |this: &Under| Some(this.id.clone()));
fills_parent!(Over, |_: &Over| None);
fills_parent!(Chosen, |_: &Chosen| None);

impl Under {
    fn place(&self, id: Option<&GlobalElementId>, _: Bounds<Pixels>, window: &mut Window) -> Option<Rc<Mark>> {
        let mark = id.map(|id| {
            window.with_element_state(id, |mark: Option<Rc<Mark>>, _| {
                let mark = mark.unwrap_or_default();
                (mark.clone(), mark)
            })
        });
        if let Some(mark) = &mark {
            mark.place.set(Place::None);
        }
        CURRENT.set(mark.clone());
        mark
    }

    fn draw(&self, mark: &Mark, bounds: Bounds<Pixels>, window: &mut Window) {
        let Place::Option(option, chosen) = mark.place.get() else {
            // Nothing is chosen: the next mark appears where it belongs.
            mark.flow.set(None);
            return;
        };
        // Kept relative to the parent, so scrolling isn't motion.
        let at = Bounds::new(option.origin - bounds.origin, option.size);
        let mut flow = mark.flow.take().unwrap_or_else(|| Flow::new(chosen, at));
        flow.go(chosen, at);
        let moving = flow.step(Instant::now());
        let mut shape = flow.shape();
        mark.flow.set(Some(flow));
        if moving {
            window.request_animation_frame();
        }
        shape.body.origin += bounds.origin;
        if let Some(drop) = &mut shape.drop {
            drop.origin += bounds.origin;
        }
        if let Some(thick) = self.line {
            let round = Corners { top_left: thick, top_right: thick, ..Corners::default() };
            let bar = gpui::quad(stretched(&shape, thick), round, self.fill.opacity(self.opacity), gpui::Edges::default(), gpui::transparent_black(), gpui::BorderStyle::default());
            within(window, self.clipped, bounds, |window| window.paint_quad(bar));
            return;
        }
        mark.place.set(Place::Shape(shape));
        let rest = (1.0 - shape.lift) * self.opacity;
        if rest > 0.0 {
            within(window, self.clipped, bounds, |window| material::paint_shape(window, &shape, self.radius, self.fill.opacity(rest), Optics::Light(rest)));
        }
    }
}

impl Over {
    fn place(&self, _: Option<&GlobalElementId>, _: Bounds<Pixels>, _: &mut Window) -> Option<Rc<Mark>> {
        current()
    }

    fn draw(&self, mark: &Mark, bounds: Bounds<Pixels>, window: &mut Window) {
        let Place::Shape(shape) = mark.place.get() else {
            return;
        };
        if shape.lift > 0.0 {
            within(window, self.clipped, bounds, |window| material::paint_shape(window, &shape, self.radius, material::milk(0.4 * shape.lift), Optics::Lifted(shape.lift)));
        }
    }
}

impl Chosen {
    fn place(&self, _: Option<&GlobalElementId>, bounds: Bounds<Pixels>, _: &mut Window) -> Option<Rc<Mark>> {
        CURRENT.with_borrow(|mark| {
            if let Some(mark) = mark {
                mark.place.set(Place::Option(bounds, self.0));
            }
        });
        None
    }

    fn draw(&self, _: &Mark, _: Bounds<Pixels>, _: &mut Window) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, size};

    #[test]
    fn a_bar_reaches_from_where_it_was_to_where_it_goes() {
        let at = |x: f32, w: f32| Bounds::new(point(px(x), px(0.0)), size(px(w), px(48.0)));
        let bar = |drop| stretched(&Shape { body: at(100.0, 40.0), drop, lift: 0.0 }, px(3.0));
        assert_eq!(bar(None), Bounds::new(point(px(100.0), px(45.0)), size(px(40.0), px(3.0))));
        assert_eq!(bar(Some(at(20.0, 30.0))), Bounds::new(point(px(20.0), px(45.0)), size(px(120.0), px(3.0))));
        assert_eq!(bar(Some(at(120.0, 50.0))).right(), px(170.0));
    }
}
