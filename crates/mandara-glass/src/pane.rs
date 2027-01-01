//! One pane of glass, as an element.

use gpui::{App, Bounds, Corners, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, PaneShape, Pixels, Window, px, size};
use mandara_core::Edge;
use smallvec::SmallVec;

use crate::{Backdrop, Coat, Stage, material, sheets};

/// A pane of glass over `backdrop`, as large as the positioned parent it is
/// put in, with these corners. Add it before the parent's own children, which
/// then lie on it.
pub fn pane(backdrop: Backdrop, corners: impl Into<Corners<Pixels>>, coat: Coat) -> Pane {
    Pane { backdrop, corners: corners.into(), coat, stage: None, hangs: None }
}

/// How far a hanging pane goes on past its edge, and so does what it hangs
/// from: further than any rim is wide.
const PAST_EDGE: Pixels = px(96.0);

pub struct Pane {
    backdrop: Backdrop,
    corners: Corners<Pixels>,
    coat: Coat,
    stage: Option<Stage>,
    hangs: Option<(Edge, Pixels)>,
}

impl Pane {
    /// On a stage: what is behind it is the stage's picture.
    pub fn on(mut self, stage: Option<Stage>) -> Self {
        self.stage = stage;
        self
    }

    /// Hanging from `edge` of its parent, which clips it: no rim there, and
    /// it widens into that edge by `flare` on both sides, for which the
    /// parent is that much wider than the pane.
    pub fn hanging(mut self, edge: Edge, flare: Pixels) -> Self {
        self.hangs = Some((edge, flare.max(px(0.0))));
        self
    }

    /// Its shapes at `bounds`, and how far they reach to join.
    fn shapes(&self, bounds: Bounds<Pixels>) -> (SmallVec<[PaneShape<Pixels>; 2]>, Pixels) {
        let shape = |bounds: Bounds<Pixels>, corners: Corners<Pixels>| PaneShape { bounds, corner_radii: corners.clamp_radii_for_quad_size(bounds.size), tint: self.coat.tint, opacity: 1.0 };
        let Some((edge, flare)) = self.hangs else { return (smallvec::smallvec![shape(bounds, self.corners)], px(0.0)) };
        let past = PAST_EDGE;
        let (mut body, mut edge_strip) = (bounds, bounds);
        if matches!(edge, Edge::Top | Edge::Bottom) {
            body.origin.x += flare;
            body.size = size(body.size.width - flare * 2.0, body.size.height + past);
            edge_strip.origin.x -= past;
            edge_strip.size = size(edge_strip.size.width + past * 2.0, past);
        } else {
            body.origin.y += flare;
            body.size = size(body.size.width + past, body.size.height - flare * 2.0);
            edge_strip.origin.y -= past;
            edge_strip.size = size(past, edge_strip.size.height + past * 2.0);
        }
        match edge {
            Edge::Top => (body.origin.y, edge_strip.origin.y) = (body.origin.y - past, bounds.top() - past),
            Edge::Bottom => edge_strip.origin.y = bounds.bottom(),
            Edge::Left => (body.origin.x, edge_strip.origin.x) = (body.origin.x - past, bounds.left() - past),
            Edge::Right => edge_strip.origin.x = bounds.right(),
        }
        let mut shapes = smallvec::smallvec![shape(body, self.corners)];
        if flare > px(0.0) {
            shapes.push(shape(edge_strip, Corners::default()));
        }
        (shapes, flare)
    }
}

impl IntoElement for Pane {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Pane {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(crate::sheet::filling(), [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        if let Some(stage) = &self.stage {
            self.backdrop.place = stage.place(&self.backdrop);
        }
        let thickness = f32::from(bounds.size.width.min(bounds.size.height));
        let (shapes, merge) = self.shapes(bounds);
        let style = material::pane_style(thickness, f32::from(merge), self.backdrop.hold(self.coat.band), self.backdrop.density());
        sheets::paint(window, &shapes, &self.backdrop, &style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Copy, Placement};
    use gpui::{GlassBand, point};

    #[test]
    fn a_hanging_pane_has_no_rim_at_its_edge() {
        let backdrop = Backdrop { copy: Copy::new(&image::RgbImage::new(1, 1)), place: Placement { x: 0.0, y: 0.0, w: 9.0, h: 9.0 }, outside: [0.0; 4] };
        let coat = Coat { tint: [0.0; 4], band: GlassBand::CLEAR };
        let at = Bounds { origin: point(px(100.0), px(40.0)), size: size(px(240.0), px(300.0)) };
        let (plain, merge) = pane(backdrop.clone(), px(12.0), coat).shapes(at);
        assert_eq!((plain.len(), plain[0].bounds, merge), (1, at, px(0.0)));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let (shapes, merge) = pane(backdrop.clone(), px(12.0), coat).hanging(edge, px(20.0)).shapes(at);
            let (body, strip) = (shapes[0].bounds, shapes[1].bounds);
            assert_eq!(merge, px(20.0));
            let free = match edge {
                Edge::Top => (body.bottom() == at.bottom(), at.top() - body.top(), strip.bottom() == at.top(), body.left() - at.left()),
                Edge::Bottom => (body.top() == at.top(), body.bottom() - at.bottom(), strip.top() == at.bottom(), body.left() - at.left()),
                Edge::Left => (body.right() == at.right(), at.left() - body.left(), strip.right() == at.left(), body.top() - at.top()),
                Edge::Right => (body.left() == at.left(), body.right() - at.right(), strip.left() == at.right(), body.top() - at.top()),
            };
            assert_eq!(free, (true, PAST_EDGE, true, px(20.0)), "{edge:?}");
        }
        assert_eq!(pane(backdrop, px(12.0), coat).hanging(Edge::Top, px(0.0)).shapes(at).0.len(), 1);
    }
}
