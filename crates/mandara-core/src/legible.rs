//! Text and icons that stay readable on a see-through surface, whatever is
//! behind it ([`gpui::TextGuard`] says how).

use gpui::{AnyElement, App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, TextGuard, Window};

/// `child` with its text and icons kept readable on `fill`, whose alpha is
/// the surface's opacity. `behind` is the most disturbing color that can show
/// through, where it is known; otherwise anything can. A solid `fill` gives
/// `child` back as it is.
pub fn legible(fill: Hsla, behind: Option<gpui::Rgba>, child: impl IntoElement) -> AnyElement {
    match TextGuard::new(fill, behind) {
        Some(guard) => Legible { guard, child: child.into_any_element() }.into_any_element(),
        None => child.into_any_element(),
    }
}

/// The same on glass that holds what shows through it at `ground`: the
/// brightest (dark glass) or darkest (light glass) it gets.
pub fn legible_held(fill: Hsla, ground: gpui::Rgba, child: impl IntoElement) -> AnyElement {
    Legible { guard: TextGuard::held(fill, ground), child: child.into_any_element() }.into_any_element()
}

/// Takes its child's place in the layout.
struct Legible {
    guard: TextGuard,
    child: AnyElement,
}

impl IntoElement for Legible {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Legible {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    // The guard is part of what a cached view inside compares, so it is set
    // here too.
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        window.with_text_guard(Some(self.guard), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        window.with_text_guard(Some(self.guard), |window| self.child.paint(window, cx));
    }
}
