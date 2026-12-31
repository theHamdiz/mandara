//! Bar geometry shared by the shell host.

pub mod autohide;
pub mod badge;
pub mod gaps;
pub mod items;
pub mod layout;
pub(crate) mod scrim;
pub mod side;

use std::cell::Cell;

use gpui::{
    AnyElement, App, Bounds, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    Pixels, Window,
};

thread_local! {
    /// The axis of the bar whose item or panel is being laid out right now
    /// (`Some(true)`: a side bar), set by [`Oriented`]. A side bar beside a
    /// top bar holds the same plugins in their column form, so the config's
    /// bar position alone can't tell a plugin which form to draw.
    static AXIS: Cell<Option<bool>> = const { Cell::new(None) };
    /// The room across the bar for the item being laid out, logical px.
    static ACROSS: Cell<f32> = const { Cell::new(0.0) };
}

/// Whether the bar item or panel being drawn sits on a side bar: bar
/// plugins then draw their compact column form (stacked clock digits, a
/// vertical tag strip, icons over values). Content wider than the side bar
/// is hidden by the shell. Outside a bar item it follows the bar's edge.
pub fn vertical(cx: &App) -> bool {
    AXIS.with(Cell::get).unwrap_or_else(|| {
        crate::state::config(cx)
            .read(cx)
            .get()
            .bar()
            .position
            .is_vertical()
    })
}

/// The room the bar item being drawn has across its bar, logical px: its
/// height on a top or bottom bar, its width on a side bar. 0 outside a bar
/// item and until its first place is known.
pub fn across() -> f32 {
    ACROSS.get()
}

/// Runs `f` with [`vertical`] and [`fn@across`] answering these.
fn with_axis<R>(axis: bool, across: f32, f: impl FnOnce() -> R) -> R {
    let before = (AXIS.replace(Some(axis)), ACROSS.replace(across));
    let out = f();
    AXIS.set(before.0);
    ACROSS.set(before.1);
    out
}

/// The bar that holds `plugin`, preferring one whose axis matches
/// `vertical`. Falls back to the primary when the plugin is not placed.
pub(crate) fn bar_for_plugin<'a>(
    cfg: &'a mandara_config::ShellConfig,
    plugin: &str,
    vertical: bool,
) -> &'a mandara_config::BarConfig {
    let mut fallback = None;
    for (_, bar) in cfg.bars.in_order() {
        if !bar.shows_item(plugin) {
            continue;
        }
        if bar.position.is_vertical() == vertical {
            return bar;
        }
        fallback = Some(bar);
    }
    fallback.unwrap_or_else(|| cfg.bar())
}

/// Lays out and paints `child` (a plugin's bar item or panel) for a bar on
/// a side edge or not: plugins asking [`vertical`] while they render get
/// that answer. A transparent wrapper: the child keeps its own layout.
pub struct Oriented {
    vertical: bool,
    across: f32,
    child: AnyElement,
}

/// `child` drawn for a side bar (`vertical`) or a top / bottom one.
pub fn oriented(vertical: bool, child: impl IntoElement) -> Oriented {
    Oriented {
        vertical,
        across: 0.0,
        child: child.into_any_element(),
    }
}

impl Oriented {
    /// The room it has across the bar ([`fn@across`]).
    pub fn with_across(mut self, across: f32) -> Self {
        self.across = across;
        self
    }
}

impl IntoElement for Oriented {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for Oriented {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Uncached views render here.
        (
            with_axis(self.vertical, self.across, || self.child.request_layout(window, cx)),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Cached views re-render here.
        with_axis(self.vertical, self.across, || {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        with_axis(self.vertical, self.across, || self.child.paint(window, cx));
    }
}

/// Keeps a bar's `icon_scale` active while a child view lays out and paints
/// (GPUI may render a cached `AnyView` after the tree-building closure ends).
pub struct IconScaled {
    scale: f32,
    child: AnyElement,
}

/// `child` drawn with bar icons scaled by `scale`.
pub fn icon_scaled(scale: f32, child: impl IntoElement) -> IconScaled {
    IconScaled {
        scale,
        child: child.into_any_element(),
    }
}

impl IntoElement for IconScaled {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for IconScaled {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (
            crate::style::with_bar_icon_scale(self.scale, || self.child.request_layout(window, cx)),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        crate::style::with_bar_icon_scale(self.scale, || {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        crate::style::with_bar_icon_scale(self.scale, || self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axis_and_the_room_are_scoped_and_nest() {
        let now = || (AXIS.get(), across());
        assert_eq!(now(), (None, 0.0));
        with_axis(true, 40.0, || {
            assert_eq!(now(), (Some(true), 40.0));
            with_axis(false, 28.0, || assert_eq!(now(), (Some(false), 28.0)));
            assert_eq!(now(), (Some(true), 40.0), "an inner item restores the outer one's");
        });
        assert_eq!(now(), (None, 0.0));
    }
}
