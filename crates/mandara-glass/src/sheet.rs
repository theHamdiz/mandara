//! Glass the size of its parent.

use gpui::{App, Bounds, Corners, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, Position, Style, Window, px, relative};

use crate::material::{self, Optics};

/// See [`sheet`].
#[derive(Copy, Clone)]
pub struct Sheet {
    corners: Option<Corners<Pixels>>,
    tint: Option<Hsla>,
    optics: Optics,
    hovered: bool,
}

/// Lights the rim of something already painted at `bounds`, for controls that
/// lay themselves out.
pub fn light_at(window: &mut Window, bounds: Bounds<Pixels>, radius: Pixels) {
    material::paint(window, bounds, Corners::all(radius), gpui::transparent_black(), Optics::Light(1.0));
}

/// Glass filling its parent, which is `relative` and adds it before its
/// label. Rounded as a capsule; lights its rim over the parent's own colour.
pub const fn sheet() -> Sheet {
    Sheet { corners: None, tint: None, optics: Optics::Light(1.0), hovered: false }
}

impl Sheet {
    /// With these corners.
    pub fn corners(mut self, corners: impl Into<Corners<Pixels>>) -> Self {
        self.corners = Some(corners.into());
        self
    }

    /// In this colour over what is under it, instead of the material's milk.
    pub fn tint(mut self, tint: Hsla) -> Self {
        self.tint = Some(tint);
        self
    }

    /// Bending what is under it: for glass over pictures, text or edges. On
    /// a plain surface nothing would show of it.
    pub fn bends(mut self, bends: bool) -> Self {
        self.optics = if bends { Optics::Bends } else { Optics::Light(1.0) };
        self
    }

    /// Lying over writing: it bends and frosts what is under it.
    pub fn floats(mut self) -> Self {
        self.optics = Optics::Floats;
        self
    }

    /// Only there while the pointer is on it. Its parent has a hover style of
    /// its own, which draws both again as the pointer comes and goes.
    pub fn hovered(mut self) -> Self {
        self.hovered = true;
        self
    }
}

impl IntoElement for Sheet {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

/// The style of an element as large as its parent, out of its layout.
pub(crate) fn filling() -> Style {
    let mut style = Style { position: Position::Absolute, ..Style::default() };
    style.inset.top = px(0.0).into();
    style.inset.left = px(0.0).into();
    style.size.width = relative(1.0).into();
    style.size.height = relative(1.0).into();
    style
}

impl Element for Sheet {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(filling(), [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) -> Option<Hitbox> {
        self.hovered.then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), hitbox: &mut Option<Hitbox>, window: &mut Window, _: &mut App) {
        if hitbox.as_ref().is_some_and(|hitbox| !hitbox.is_hovered(window)) {
            return;
        }
        let corners = self.corners.unwrap_or_else(|| Corners::all(bounds.size.width.min(bounds.size.height) / 2.0));
        let tint = self.tint.unwrap_or_else(|| material::milk(1.0));
        material::paint(window, bounds, corners, tint, self.optics);
    }
}
