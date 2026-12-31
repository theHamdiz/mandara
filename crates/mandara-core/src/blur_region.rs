//! Blur behind Mandara's own shapes, through the compositor.
//!
//! The bar's surface is large and mostly empty, so the compositor must be
//! told which part of it is glass. While a frame is built, every shape that
//! lets the background through is registered with the geometry it is drawn
//! with ([`BlurLayer`]); [`BlurRegistry::commit`], last in the tree, compares
//! the shapes with the previous frame's and sends a new region only when one
//! moved. The region travels with the frame it belongs to, so the blur
//! follows a morphing panel exactly.
//!
//! Regions are made of whole surface-local pixels, so round corners become
//! rows. Shapes are kept as they are until something changed: a steady frame
//! compares a handful of values and builds no rows.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Bounds, Corners, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Position, Style, Window, point, px, size};
use smallvec::SmallVec;

use crate::frame::{DrawerEnd, Edge, FlareCenter, drawer_parts};

/// A rectangle `(x, y, w, h)` in whole surface-local pixels.
type IRect = (i32, i32, i32, i32);

/// A body on the region's pixel grid, with its corners' reach (top left, top
/// right, bottom left, bottom right), round or cut at 45 degrees.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Body {
    rect: IRect,
    reach: [i32; 4],
    cut: bool,
}

/// One glass shape.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Shape {
    Body(Body),
    /// The part of the first body inside the second (`true`) or outside it.
    Part(Body, Body, bool),
    /// The filled part of a concave fillet's square.
    Flare { x: i32, y: i32, r: i32, center: FlareCenter },
}

/// How far in from its side a corner's edge sits, `row` rows from its end.
fn inset(reach: i32, row: i32, cut: bool) -> i32 {
    if row >= reach {
        return 0;
    }
    let (r, d) = (f64::from(reach), f64::from(reach) - f64::from(row) - 0.5);
    let edge = if cut { d } else { r - (r * r - d * d).max(0.0).sqrt() };
    edge.round() as i32
}

/// Joins neighbouring rows of the same extent, then hands them on.
struct Rows<'a> {
    out: &'a mut Vec<Bounds<Pixels>>,
    open: Option<IRect>,
}

impl Rows<'_> {
    fn row(&mut self, x: i32, y: i32, w: i32, h: i32) {
        if w <= 0 || h <= 0 {
            return;
        }
        match &mut self.open {
            Some((ox, oy, ow, oh)) if *ox == x && *ow == w && *oy + *oh == y => *oh += h,
            open => {
                let last = open.replace((x, y, w, h));
                self.send(last);
            }
        }
    }

    fn send(&mut self, rect: Option<IRect>) {
        if let Some((x, y, w, h)) = rect {
            self.out.push(Bounds { origin: point(px(x as f32), px(y as f32)), size: size(px(w as f32), px(h as f32)) });
        }
    }

    fn end(mut self) {
        let last = self.open.take();
        self.send(last);
    }
}

impl Body {
    fn new(bounds: Bounds<Pixels>, corners: Corners<Pixels>, cut: bool) -> Option<Self> {
        let edge = |v: Pixels| f32::from(v).round() as i32;
        let (x, y) = (edge(bounds.origin.x), edge(bounds.origin.y));
        // Both edges are rounded, not the size: neighbours that share an
        // edge share it here too.
        let (w, h) = (edge(bounds.origin.x + bounds.size.width) - x, edge(bounds.origin.y + bounds.size.height) - y);
        if w <= 0 || h <= 0 {
            return None;
        }
        let reach = |r: Pixels| edge(r).clamp(0, w.min(h) / 2);
        let reach = [reach(corners.top_left), reach(corners.top_right), reach(corners.bottom_left), reach(corners.bottom_right)];
        Some(Self { rect: (x, y, w, h), reach, cut })
    }

    /// The body's start and end on row `y`; empty where it has none.
    fn span(&self, y: i32) -> (i32, i32) {
        let (left, top, w, h) = self.rect;
        let (row, below) = (y - top, top + h - 1 - y);
        if row < 0 || below < 0 {
            return (left, left);
        }
        let [tl, tr, bl, br] = self.reach;
        let side = |upper: i32, lower: i32| inset(upper, row, self.cut).max(inset(lower, below, self.cut));
        let (start, end) = (left + side(tl, bl), left + w - side(tr, br));
        (start, end.max(start))
    }

    fn rows(&self, out: &mut Vec<Bounds<Pixels>>) {
        let (x, y, w, h) = self.rect;
        let [tl, tr, bl, br] = self.reach;
        let (top, bottom) = (y + tl.max(tr), y + h - bl.max(br));
        let mut rows = Rows { out, open: None };
        let mut row = |y: i32| {
            let (start, end) = self.span(y);
            rows.row(start, y, end - start, 1);
        };
        (y..top).for_each(&mut row);
        rows.row(x, top, w, bottom - top);
        for y in bottom..y + h {
            let (start, end) = self.span(y);
            rows.row(start, y, end - start, 1);
        }
        rows.end();
    }
}

impl Shape {
    /// Adds the shape's rows.
    fn rows(self, out: &mut Vec<Bounds<Pixels>>) {
        match self {
            Shape::Body(body) => body.rows(out),
            Shape::Part(outer, inner, inside) => {
                let lines = || outer.rect.1..outer.rect.1 + outer.rect.3;
                // What `inner` cuts a row of `outer` into: before it, in it,
                // after it.
                let cut = |y: i32| {
                    let ((a, b), (c, d)) = (outer.span(y), inner.span(y));
                    let (c, d) = if c == d { (b, b) } else { (c.clamp(a, b), d.clamp(a, b)) };
                    [(a, c), (c, d), (d, b)]
                };
                for part in if inside { 1..2 } else { 0..3 } {
                    if !inside && part == 1 {
                        continue;
                    }
                    let mut rows = Rows { out: &mut *out, open: None };
                    for y in lines() {
                        let (start, end) = cut(y)[part];
                        rows.row(start, y, end - start, 1);
                    }
                    rows.end();
                }
            }
            Shape::Flare { x, y, r, center } => {
                let mut rows = Rows { out, open: None };
                let on_right = matches!(center, FlareCenter::TopLeft | FlareCenter::BottomLeft);
                let hugs_top = matches!(center, FlareCenter::BottomLeft | FlareCenter::BottomRight);
                for i in 0..r {
                    let w = inset(r, if hugs_top { i } else { r - 1 - i }, false);
                    rows.row(if on_right { x + r - w } else { x }, y + i, w, 1);
                }
                rows.end();
            }
        }
    }
}

#[derive(Default)]
struct Inner {
    /// Shapes of the frame being built.
    pending: SmallVec<[Shape; 16]>,
    /// Shapes the compositor blurs behind now.
    sent: SmallVec<[Shape; 16]>,
    /// The region's rows, reused.
    rows: Vec<Bounds<Pixels>>,
}

/// A window's glass shapes. Cheap to clone (shared handle).
#[derive(Clone, Default)]
pub struct BlurRegistry {
    inner: Rc<RefCell<Inner>>,
}

impl BlurRegistry {
    /// An empty registry: nothing is blurred until a shape is registered.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a frame: forgets shapes a frame that was never painted left.
    pub fn begin(&self) {
        self.inner.borrow_mut().pending.clear();
    }

    /// Where shapes of one material are registered; `on` when it is to be
    /// blurred and lets the background through.
    pub fn layer(&self, on: bool) -> BlurLayer {
        BlurLayer { registry: on.then(|| self.clone()) }
    }

    /// An invisible element that applies the frame's shapes. Place it last,
    /// after the input mask's: that one commits the surface.
    pub fn commit(&self) -> impl IntoElement {
        Commit(self.clone())
    }

    /// Sends the frame's shapes when they differ from the last ones.
    pub fn flush(&self, window: &Window) {
        self.flush_with(|rows| window.set_blur_region(rows));
    }

    /// [`Self::flush`] with the surface call injected (tests).
    fn flush_with(&self, apply: impl FnOnce(Option<&[Bounds<Pixels>]>)) {
        let Inner { pending, sent, rows } = &mut *self.inner.borrow_mut();
        if pending != sent {
            rows.clear();
            for shape in pending.iter() {
                shape.rows(rows);
            }
            std::mem::swap(pending, sent);
            apply((!rows.is_empty()).then_some(rows.as_slice()));
        }
        pending.clear();
    }
}

/// [`BlurRegistry::commit`]: takes no room, and holds the registry itself, so
/// a frame allocates nothing for it.
struct Commit(BlurRegistry);

impl IntoElement for Commit {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Commit {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style { position: Position::Absolute, ..Style::default() };
        style.size = size(px(0.0).into(), px(0.0).into());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        self.0.flush(window);
    }
}

/// A rectangle whose corners are round, or cut at 45 degrees by their reach.
#[derive(Copy, Clone, Debug)]
pub struct Outline {
    pub bounds: Bounds<Pixels>,
    pub corners: Corners<Pixels>,
    pub cut: bool,
}

impl Outline {
    fn body(&self) -> Option<Body> {
        Body::new(self.bounds, self.corners, self.cut)
    }
}

/// Registers the shapes of one material; does nothing while it isn't blurred.
#[derive(Clone)]
pub struct BlurLayer {
    registry: Option<BlurRegistry>,
}

impl BlurLayer {
    fn push(&self, shape: Shape) {
        if let Some(registry) = &self.registry {
            registry.inner.borrow_mut().pending.push(shape);
        }
    }

    /// A rectangle with round corners.
    pub fn rounded(&self, bounds: Bounds<Pixels>, corners: Corners<Pixels>) {
        self.outline(Outline { bounds, corners, cut: false });
    }

    /// A plain rectangle.
    pub fn rect(&self, bounds: Bounds<Pixels>) {
        self.rounded(bounds, Corners::default());
    }

    /// A whole outline.
    pub fn outline(&self, outline: Outline) {
        if self.registry.is_some()
            && let Some(body) = outline.body()
        {
            self.push(Shape::Body(body));
        }
    }

    /// The part of `outer` that is `inside` `inner`, or the rest of it.
    pub fn part(&self, outer: Outline, inner: Outline, inside: bool) {
        if self.registry.is_none() {
            return;
        }
        let Some(outer) = outer.body() else { return };
        match inner.body() {
            Some(inner) => self.push(Shape::Part(outer, inner, inside)),
            None if inside => {}
            None => self.push(Shape::Body(outer)),
        }
    }

    /// A [`crate::frame::concave_flare`].
    pub fn flare(&self, x: f32, y: f32, r: f32, center: FlareCenter) {
        let (x0, y0) = (x.round() as i32, y.round() as i32);
        let r = ((x + r).round() as i32 - x0).min((y + r).round() as i32 - y0);
        if r > 0 {
            self.push(Shape::Flare { x: x0, y: y0, r, center });
        }
    }

    /// A [`crate::frame::edge_drawer_ends`].
    pub fn drawer(&self, edge: Edge, (x, y, w, h): (f32, f32, f32, f32), start: DrawerEnd, end: DrawerEnd, scale: f32) {
        if self.registry.is_none() {
            return;
        }
        if let Some(parts) = drawer_parts(edge, x, y, w, h, start, end, scale) {
            self.rounded(parts.body, parts.corners);
            for (x, y, r, center) in parts.flares {
                self.flare(x, y, r, center);
            }
        }
    }
}

#[cfg(test)]
mod tests;
