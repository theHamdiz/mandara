//! Bar geometry shared by the shell host.

pub mod autohide;
pub mod badge;
pub mod flight;
pub mod gaps;
pub mod items;
pub mod layout;
pub(crate) mod scrim;
pub mod side;

use std::cell::Cell;

use gpui::{
    AnyElement, App, Bounds, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ParentElement as _, Pixels, Styled as _, Window, div, px,
};

thread_local! {
    /// The axis of the bar whose item or panel is being laid out right now
    /// (`Some(true)`: a side bar), set by [`Oriented`]. A side bar beside a
    /// top bar holds the same plugins in their column form, so the config's
    /// bar position alone can't tell a plugin which form to draw.
    static AXIS: Cell<Option<bool>> = const { Cell::new(None) };
    /// The room across the bar for the item being laid out right now, px,
    /// set with the axis (unlimited in a panel).
    static ROOM: Cell<f32> = const { Cell::new(f32::INFINITY) };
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

/// The room the bar item being drawn has across its bar, px: its height on
/// a top or bottom bar, its width on a side bar. 0 where nothing bounds it,
/// as in a panel.
pub fn across() -> f32 {
    Some(ROOM.get()).filter(|room| room.is_finite()).unwrap_or(0.0)
}

/// Runs `f` with [`vertical`] and [`fn@across`] answering for an item with
/// `room` across a side bar (`axis`) or a top or bottom one.
fn with_axis<R>(axis: bool, room: f32, f: impl FnOnce() -> R) -> R {
    let before = (AXIS.with(|a| a.replace(Some(axis))), ROOM.with(|r| r.replace(room)));
    let out = f();
    AXIS.with(|a| a.set(before.0));
    ROOM.with(|r| r.set(before.1));
    out
}

/// A figure in an item's column form, `text_px` big and in tabular digits:
/// one that is a digit too wide for a slim side bar (`100%` where `90%`
/// fits) goes without its percent sign, and only then smaller. The shell
/// would hide the whole item otherwise.
pub fn column_figure(text: gpui::SharedString, text_px: f32, window: &Window) -> gpui::Div {
    let room = ROOM.with(Cell::get).floor();
    let width = |text: &gpui::SharedString| {
        let mut run = window.text_style().to_run(text.len());
        run.font.features = crate::fonts::tabular_nums();
        // (Some figures are drawn a little bolder than the bar's text.)
        if run.font.weight < gpui::FontWeight::MEDIUM {
            run.font.weight = gpui::FontWeight::MEDIUM;
        }
        f32::from(window.text_system().shape_line(text.clone(), px(text_px), &[run], None).width).ceil()
    };
    let (text, text_px) = if room.is_finite() && AXIS.get() == Some(true) { fit_figure(text, text_px, room, width) } else { (text, text_px) };
    div().font_features(crate::fonts::tabular_nums()).text_size(px(text_px)).child(text)
}

/// What [`column_figure`] draws in `room` px, given how wide a text is at
/// its full size.
fn fit_figure(text: gpui::SharedString, text_px: f32, room: f32, width: impl Fn(&gpui::SharedString) -> f32) -> (gpui::SharedString, f32) {
    let whole = width(&text);
    if whole <= room {
        return (text, text_px);
    }
    let (text, wide) = match text.strip_suffix('%') {
        Some(bare) => {
            let bare = gpui::SharedString::from(bare.to_owned());
            let wide = width(&bare);
            (bare, wide)
        }
        None => (text, whole),
    };
    (text, text_px * (room / wide.max(1.0)).clamp(FIGURE_MIN_SCALE, 1.0))
}

/// The smallest a figure gets, as a share of its size: past it nobody can
/// read it.
const FIGURE_MIN_SCALE: f32 = 0.7;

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
    room: f32,
    child: AnyElement,
}

/// `child` drawn for a side bar (`vertical`) or a top / bottom one.
pub fn oriented(vertical: bool, child: impl IntoElement) -> Oriented {
    Oriented {
        vertical,
        room: f32::INFINITY,
        child: child.into_any_element(),
    }
}

impl Oriented {
    /// The room across the bar for the item ([`fn@across`]).
    pub fn room(self, room: f32) -> Self {
        Self { room, ..self }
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
            with_axis(self.vertical, self.room, || self.child.request_layout(window, cx)),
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
        with_axis(self.vertical, self.room, || {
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
        with_axis(self.vertical, self.room, || self.child.paint(window, cx));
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
    fn a_figure_a_digit_too_wide_still_fits_a_slim_bar() {
        // Ten px a digit, twelve the sign.
        let width = |t: &gpui::SharedString| t.chars().map(|c| if c == '%' { 12.0 } else { 10.0 }).sum::<f32>();
        let fit = |t: &'static str, room| fit_figure(t.into(), 11.0, room, width);
        assert_eq!(fit("90%", 32.0), ("90%".into(), 11.0));
        assert_eq!(fit("100%", 42.0), ("100%".into(), 11.0), "with room it stays whole");
        assert_eq!(fit("100%", 32.0), ("100".into(), 11.0));
        assert_eq!(fit("100%", 24.0), ("100".into(), 11.0 * 0.8));
        assert_eq!(fit("104°", 32.0), ("104°".into(), 11.0 * 0.8));
        assert_eq!(fit("100%", 4.0).1, 11.0 * FIGURE_MIN_SCALE);
    }

    #[test]
    fn the_axis_and_the_room_are_scoped_and_nest() {
        let now = || (AXIS.get(), across());
        assert_eq!(now(), (None, 0.0));
        with_axis(true, 32.0, || {
            assert_eq!(now(), (Some(true), 32.0));
            with_axis(false, 28.0, || assert_eq!(now(), (Some(false), 28.0)));
            with_axis(true, f32::INFINITY, || assert_eq!(now(), (Some(true), 0.0), "a panel is unbounded"));
            assert_eq!(now(), (Some(true), 32.0), "an inner item restores the outer one's");
        });
        assert_eq!(now(), (None, 0.0));
    }
}
