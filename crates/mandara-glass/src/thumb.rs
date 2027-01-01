//! The knob of a switch or a slider.

use gpui::{App, Bounds, BoxShadow, Corners, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Refineable as _, Style, StyleRefinement, Styled, Window, fill, point, px, size};

use crate::flow::Shape;
use crate::material::{self, Optics};

/// How far it grows while it is held, and how far it may stretch, as shares
/// of its height.
const SWELL: f32 = 0.3;
const STRETCH: f32 = 0.5;
/// Its shadow at rest: alpha, drop and blur, px.
const SHADOW: (f32, f32, f32) = (0.22, 1.0, 4.0);

/// See [`thumb`].
pub struct Thumb {
    fill: Hsla,
    lift: f32,
    stretch: f32,
    upright: bool,
    radius: Option<Pixels>,
    style: StyleRefinement,
}

/// A knob in `fill`, placed and sized by its style. `lift` of the way (0 to
/// 1) to being held it is clear glass, larger, and shows the track under it.
pub fn thumb(fill: Hsla, lift: f32) -> Thumb {
    Thumb { fill, lift: if lift.is_finite() { lift.clamp(0.0, 1.2) } else { 0.0 }, stretch: 0.0, upright: false, radius: None, style: StyleRefinement::default() }
}

impl Thumb {
    /// Drawn out along its track by moving fast: 0 to 1.
    pub fn stretch(mut self, stretch: f32) -> Self {
        self.stretch = if stretch.is_finite() { stretch.clamp(0.0, 1.0) } else { 0.0 };
        self
    }

    /// On a track that runs up and down.
    pub fn upright(mut self, upright: bool) -> Self {
        self.upright = upright;
        self
    }

    /// With these corners instead of round ends.
    pub fn radius(mut self, radius: Pixels) -> Self {
        self.radius = Some(radius);
        self
    }

    /// Paints it, resting at `bounds`, for controls that lay themselves out.
    pub fn paint_at(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let body = self.drawn(bounds);
        let half = body.size.width.min(body.size.height) / 2.0;
        let radius = self.radius.map_or(half, |r| r.min(half));
        let solid = 1.0 - self.lift.min(1.0);
        let shade = |alpha: f32, drop: f32, blur: f32| BoxShadow { color: gpui::black().opacity(alpha), offset: point(px(0.0), px(drop)), blur_radius: px(blur), spread_radius: px(0.0), inset: false };
        window.paint_drop_shadows(body, Corners::all(radius), &[shade(SHADOW.0 * (0.4 + 0.6 * solid), SHADOW.1 + 2.0 * self.lift, SHADOW.2 + 6.0 * self.lift)]);
        // First the glass, over the track; then what is left of the solid
        // knob.
        if self.lift > 0.0 {
            let shape = Shape { body, drop: None, lift: self.lift };
            material::paint_shape(window, &shape, Some(radius), material::milk(0.5), Optics::Lifted(self.lift.min(1.0)));
        }
        if solid > 0.0 {
            window.paint_quad(fill(body, self.fill.opacity(solid)).corner_radii(radius));
        }
    }

    /// Where it is drawn when it rests at `at`.
    fn drawn(&self, at: Bounds<Pixels>) -> Bounds<Pixels> {
        let side = at.size.width.min(at.size.height);
        let swell = side * (SWELL * self.lift);
        let long = side * (STRETCH * self.stretch * self.lift.min(1.0));
        let (w, h) = if self.upright { (swell - long * 0.3, swell + long) } else { (swell + long, swell - long * 0.3) };
        Bounds::new(point(at.origin.x - w / 2.0, at.origin.y - h / 2.0), size(at.size.width + w, at.size.height + h))
    }
}

impl Styled for Thumb {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl IntoElement for Thumb {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Thumb {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.refine(&self.style);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        self.paint_at(bounds, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_around_its_place() {
        let at = Bounds::new(point(px(10.0), px(20.0)), size(px(26.0), px(20.0)));
        assert_eq!(thumb(gpui::white(), 0.0).stretch(1.0).drawn(at), at, "nothing of it shows at rest");
        for upright in [false, true] {
            let held = thumb(gpui::white(), 1.0).stretch(1.0).upright(upright).drawn(at);
            assert!((held.center().x - at.center().x).abs() < px(0.01) && (held.center().y - at.center().y).abs() < px(0.01));
            let (w, h) = (held.size.width - at.size.width, held.size.height - at.size.height);
            assert!(if upright { h > w } else { w > h }, "drawn out along the track");
            assert!(w > px(0.0) && h > px(0.0));
        }
        assert_eq!(thumb(gpui::white(), f32::NAN).lift, 0.0);
    }
}
