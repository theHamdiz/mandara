//! The mark of the chosen option in a row, list or grid.
//!
//! It is drawn in two parts, around the options: [`Under`] them is the lit
//! pill the chosen label rests on, [`Over`] them the clear glass that the
//! pill becomes on its way, bending the labels it passes. [`Chosen`] tells
//! both where the option is.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use gpui::{App, Bounds, Corners, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Window, point};

use crate::flow::{Flow, Shape};
use crate::material::{self, Optics};
use crate::sheet::filling;

/// Marks laid out but not painted yet; far more than a frame has.
const PLACES: usize = 128;

#[derive(Copy, Clone)]
enum Place {
    None,
    /// The chosen option: where it is in the window, and which it is.
    Option(Bounds<Pixels>, usize),
    Shape(Shape),
}

thread_local! {
    static PLACE: RefCell<[Place; PLACES]> = const { RefCell::new([Place::None; PLACES]) };
    /// The mark whose options are being laid out.
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    static NEXT: Cell<usize> = const { Cell::new(0) };
}

/// The mark of a choice. Its parent is `relative` and holds [`Under`] first,
/// then the options, the chosen one with a [`Chosen`] in it, then [`Over`].
/// One choice doesn't lie inside an option of another.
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

fn place(slot: usize) -> Place {
    PLACE.with_borrow(|places| places[slot])
}

fn set_place(slot: usize, to: Place) {
    PLACE.with_borrow_mut(|places| places[slot] = to);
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
            type PrepaintState = usize;

            fn id(&self) -> Option<ElementId> {
                ($id)(self)
            }

            fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
                None
            }

            fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
                (window.request_layout(filling(), [], cx), ())
            }

            fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) -> usize {
                self.place(bounds)
            }

            fn paint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), slot: &mut usize, window: &mut Window, _: &mut App) {
                self.draw(id, bounds, *slot, window);
            }
        }
    };
}

fills_parent!(Under, |this: &Under| Some(this.id.clone()));
fills_parent!(Over, |_: &Over| None);
fills_parent!(Chosen, |_: &Chosen| None);

impl Under {
    fn place(&self, _: Bounds<Pixels>) -> usize {
        let slot = NEXT.get();
        NEXT.set((slot + 1) % PLACES);
        CURRENT.set(slot);
        set_place(slot, Place::None);
        slot
    }

    fn draw(&self, id: Option<&GlobalElementId>, bounds: Bounds<Pixels>, slot: usize, window: &mut Window) {
        let (Some(id), Place::Option(option, chosen)) = (id, place(slot)) else {
            return;
        };
        // Kept relative to the parent, so scrolling isn't motion.
        let at = Bounds::new(option.origin - bounds.origin, option.size);
        let (mut shape, moving) = window.with_element_state(id, |flow: Option<Flow>, _| {
            let mut flow = flow.unwrap_or_else(|| Flow::new(chosen, at));
            flow.go(chosen, at);
            let moving = flow.step(Instant::now());
            ((flow.shape(), moving), flow)
        });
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
        set_place(slot, Place::Shape(shape));
        let rest = (1.0 - shape.lift) * self.opacity;
        if rest > 0.0 {
            within(window, self.clipped, bounds, |window| material::paint_shape(window, &shape, self.radius, self.fill.opacity(rest), Optics::Light(rest)));
        }
    }
}

impl Over {
    fn place(&self, _: Bounds<Pixels>) -> usize {
        CURRENT.get()
    }

    fn draw(&self, _: Option<&GlobalElementId>, bounds: Bounds<Pixels>, slot: usize, window: &mut Window) {
        let Place::Shape(shape) = place(slot) else {
            return;
        };
        if shape.lift > 0.0 {
            within(window, self.clipped, bounds, |window| material::paint_shape(window, &shape, self.radius, material::milk(0.4 * shape.lift), Optics::Lifted(shape.lift)));
        }
    }
}

impl Chosen {
    fn place(&self, bounds: Bounds<Pixels>) -> usize {
        let slot = CURRENT.get();
        set_place(slot, Place::Option(bounds, self.0));
        slot
    }

    fn draw(&self, _: Option<&GlobalElementId>, _: Bounds<Pixels>, _: usize, _: &mut Window) {}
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
