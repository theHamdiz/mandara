//! A box that stands in for the display: Studio's window, and previews.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Bounds, Corners, Element, ElementId, GlassBand, GlobalElementId, InspectorElementId, IntoElement, LayoutId, PaneShape, PaneStyle, Pixels, Window, px};
use mandara_config::desktop::WallpaperFill;

use crate::{Backdrop, Coat, Placement, material, sheets};

/// Where the box is, shared by its picture and the panes on it.
#[derive(Clone, Default)]
pub struct Stage(Rc<Cell<Bounds<Pixels>>>);

impl Stage {
    /// The wallpaper as it is, filling the positioned parent, its corners
    /// `radius` px round. Add it before what stands on it.
    pub fn picture(&self, backdrop: Backdrop, radius: f32) -> impl IntoElement + use<> {
        Picture { stage: self.clone(), backdrop, radius, coat: None }
    }

    /// The same as one frosted pane: a window's own body.
    pub fn body(&self, backdrop: Backdrop, radius: f32, coat: Coat) -> impl IntoElement + use<> {
        Picture { stage: self.clone(), backdrop, radius, coat: Some(coat) }
    }

    /// Where the stage's picture lies in the window.
    pub(crate) fn place(&self, backdrop: &Backdrop) -> Placement {
        let stage = self.0.get();
        let (w, h) = (f32::from(stage.size.width), f32::from(stage.size.height));
        let whole = Placement { x: 0.0, y: 0.0, w, h };
        Placement::new(WallpaperFill::Cover, backdrop.copy.size(), (w, h), 1.0).unwrap_or(whole).from_surface((-f32::from(stage.origin.x), -f32::from(stage.origin.y)))
    }
}

struct Picture {
    stage: Stage,
    backdrop: Backdrop,
    radius: f32,
    coat: Option<Coat>,
}

impl IntoElement for Picture {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Picture {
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

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {
        self.stage.0.set(bounds);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        self.backdrop.place = self.stage.place(&self.backdrop);
        // No rim: the box ends where its parent does.
        let plain = PaneStyle { edge: px(0.0), bend: px(0.0), merge: px(0.0), dispersion: 0.0, light: 0.0, shade: 0.0, haze: 0.0, levels: [0.0; 2], band: GlassBand::CLEAR };
        let (tint, style) = match self.coat {
            Some(coat) => {
                let frosted = material::pane_style(f32::MAX, 0.0, self.backdrop.hold(coat.band), self.backdrop.density());
                (coat.tint, PaneStyle { haze: frosted.haze, levels: frosted.levels, band: frosted.band, ..plain })
            }
            None => ([0.0; 4], plain),
        };
        sheets::paint(window, &[PaneShape { bounds, corner_radii: Corners::all(px(self.radius)), tint, opacity: 1.0 }], &self.backdrop, &style);
    }
}
