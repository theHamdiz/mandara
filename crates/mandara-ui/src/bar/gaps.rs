//! Right-clicks in the gaps of a split bar (`bar.right_click_gaps`).
//!
//! A split bar (glass pills, the island, the micro pill, the notch, and
//! the bar styles built from them) gives the compositor only its pieces as
//! input region, so a right-click between them lands on the desktop. With
//! the setting on, the desktop asks here first: a click in the strip the
//! bar takes along its edge ([`super::layout::band_hit`]) opens the bar's
//! main menu there instead of the desktop's menu. Anywhere else on the
//! desktop the desktop's menu opens as before, and the main menu's
//! Apps & tools page gains a "Desktop menu" tile that opens it where the
//! gap was clicked ([`open_desktop_menu`]).
//!
//! The check runs once per right-click, never per frame: the setting, then
//! the output's shell surface (looked up in place) and the bar metrics it
//! already resolved for its last frame.

use std::collections::BTreeMap;

use gpui::{App, Bounds, Global, Pixels};
use mandara_config::{BarLayout, BarPosition};

use crate::state::{config, shell};

/// Horizontal gap between the left and right pills of a bottom `FloatingPills`
/// bar on one output, in output-local logical pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct InlineSpan {
    /// Right edge of the innermost pill on the left half of the screen.
    pub left_end_x: f32,
    /// Left edge of the innermost pill on the right half of the screen.
    pub right_start_x: f32,
    /// Whether the bar's center zone has no items and no rendered pill.
    pub center_empty: bool,
    /// Output width in logical pixels (for symmetric screen-center fitting).
    pub surface_width: f32,
}

impl InlineSpan {
    /// Maximum symmetric width centered at `surface_width / 2` keeping
    /// `clearance` px clear of both side pills.
    pub fn symmetric_budget(&self, clearance: f32) -> f32 {
        let center_x = self.surface_width / 2.0;
        let left_room = center_x - self.left_end_x - clearance;
        let right_room = self.right_start_x - center_x - clearance;
        (left_room.min(right_room) * 2.0).max(0.0)
    }
}

/// Last published [`InlineSpan`] per output name.
#[derive(Default)]
struct BarInlineSpans(BTreeMap<String, InlineSpan>);
impl Global for BarInlineSpans {}

/// Computes the inline gap for a horizontal bar from its oriented pill rects.
/// Returns `None` unless the bar is a non-hiding bottom `FloatingPills` bar.
///
/// Pills are classified against `surface_width / 2` so the calculation works
/// identically in left-to-right and right-to-left layouts.
pub fn compute_inline_span(
    pills: [Bounds<Pixels>; 3],
    surface_width: f32,
    position: BarPosition,
    layout: BarLayout,
    center_configured_empty: bool,
    auto_hides: bool,
) -> Option<InlineSpan> {
    if position != BarPosition::Bottom || layout != BarLayout::FloatingPills || auto_hides {
        return None;
    }
    if surface_width < 1.0 {
        return None;
    }
    let center_x = surface_width / 2.0;
    let center_pill_empty = f32::from(pills[1].size.width) <= 0.0;
    let mut left_end_x = 0.0f32;
    let mut right_start_x = surface_width;

    for (i, pill) in pills.iter().enumerate() {
        let w = f32::from(pill.size.width);
        if w <= 0.0 {
            continue;
        }
        // Center pill occupies the gap itself.
        if i == 1 {
            continue;
        }
        let x0 = f32::from(pill.origin.x);
        let x1 = x0 + w;
        if x1 <= center_x {
            left_end_x = left_end_x.max(x1);
        } else if x0 >= center_x {
            right_start_x = right_start_x.min(x0);
        } else {
            // A side pill crossed the screen center: leave zero room so the
            // dock falls back safely above the bar.
            left_end_x = center_x;
            right_start_x = center_x;
        }
    }

    Some(InlineSpan {
        left_end_x,
        right_start_x,
        center_empty: center_configured_empty && center_pill_empty,
        surface_width,
    })
}

/// Updates the stored [`InlineSpan`] for `monitor`. Returns `true` when it
/// changed (so the dock only refreshes when geometry actually moved).
pub fn publish_inline_span(monitor: &str, span: Option<InlineSpan>, cx: &mut App) -> bool {
    let spans = &mut cx.default_global::<BarInlineSpans>().0;
    match span {
        Some(new_span) => {
            if spans.get(monitor) == Some(&new_span) {
                false
            } else {
                spans.insert(monitor.to_string(), new_span);
                true
            }
        }
        None => spans.remove(monitor).is_some(),
    }
}

/// Last published [`InlineSpan`] for `monitor`, if any.
pub fn inline_span(monitor: &str, cx: &App) -> Option<InlineSpan> {
    cx.try_global::<BarInlineSpans>()
        .and_then(|s| s.0.get(monitor).copied())
}

/// The last gap click that opened the main menu: where the "Desktop menu"
/// tile opens the desktop's menu.
#[derive(Default)]
struct LastGap(Option<(String, (f32, f32))>);
impl Global for LastGap {}

/// Whether a right-click on `output` at `at` (output px; the output is
/// `size` px big when the caller knows it) lands in a split bar's gaps
/// while they open the main menu ([`mandara_config::ShellConfig::bar_gaps_open_menu`]),
/// and where along the bar.
pub fn hit(output: &str, at: (f32, f32), size: Option<(f32, f32)>, cx: &App) -> Option<f32> {
    let cfg = config(cx).read(cx).get();
    if !cfg.bar_gaps_open_menu() || !cfg.bar_on_output(output) || super::autohide::hidden_by_command() {
        return None;
    }
    let size = size.unwrap_or_else(|| crate::plugins::dock::output_size(output, cx));
    crate::floating::shell_view(output, cx)?.read(cx).gap_hit(size, at)
}

/// Opens the main menu for a right-click on `output` at `at` when it lands
/// in a split bar's gaps ([`hit`]); `Err` hands the output back, the click
/// being the desktop's.
pub fn route(output: String, at: (f32, f32), size: Option<(f32, f32)>, cx: &mut App) -> Result<(), String> {
    let Some(along) = hit(&output, at, size, cx) else { return Err(output) };
    crate::shell::toggle_main_menu(&output, along, cx);
    cx.default_global::<LastGap>().0 = Some((output, at));
    Ok(())
}

/// The "Desktop menu" tile: closes the main menu and opens the desktop's
/// menu where the gap was right-clicked, or, when the main menu was opened
/// some other way, in the middle of the output it shows on.
pub fn open_desktop_menu(cx: &mut App) {
    let menu = crate::plugins::main_menu::ID;
    let gap = cx.try_global::<LastGap>().and_then(|g| g.0.clone()).filter(|(output, _)| shell(cx).read(cx).panel_on(output) == Some(menu));
    let (output, at) = match gap {
        Some(gap) => gap,
        None => {
            let Some(output) = crate::backdrop::outputs(cx).into_iter().find(|o| shell(cx).read(cx).panel_on(o) == Some(menu)) else { return };
            let (w, h) = crate::plugins::dock::output_size(&output, cx);
            (output, (w / 2.0, h / 2.0))
        }
    };
    shell(cx).update(cx, |s, cx| s.set_panel(None, cx));
    crate::desktop_menu::open(&output, at, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn pill(x: f32, w: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(0.0)),
            size: size(px(w), px(36.0)),
        }
    }

    #[test]
    fn computes_symmetric_budget_for_asymmetric_pills() {
        let pills = [pill(12.0, 188.0), pill(0.0, 0.0), pill(1588.0, 320.0)];
        let span = compute_inline_span(
            pills,
            1920.0,
            BarPosition::Bottom,
            BarLayout::FloatingPills,
            true,
            false,
        )
        .unwrap();
        assert!(span.center_empty);
        assert_eq!(span.left_end_x, 200.0);
        assert_eq!(span.right_start_x, 1588.0);
        // Right side is tighter (960 - 1588? No: 1588 - 960 = 628 vs 960 - 200 = 760).
        // With 12 px clearance: (628 - 12) * 2 = 1232.
        assert!((span.symmetric_budget(12.0) - 1232.0).abs() < 0.01);
    }

    #[test]
    fn rtl_swapped_pills_give_the_same_span() {
        let pills = [pill(1588.0, 320.0), pill(0.0, 0.0), pill(12.0, 188.0)];
        let span = compute_inline_span(
            pills,
            1920.0,
            BarPosition::Bottom,
            BarLayout::FloatingPills,
            true,
            false,
        )
        .unwrap();
        assert_eq!(span.left_end_x, 200.0);
        assert_eq!(span.right_start_x, 1588.0);
    }

    #[test]
    fn pill_crossing_center_yields_zero_room() {
        let pills = [pill(12.0, 1000.0), pill(0.0, 0.0), pill(1600.0, 300.0)];
        let span = compute_inline_span(
            pills,
            1920.0,
            BarPosition::Bottom,
            BarLayout::FloatingPills,
            true,
            false,
        )
        .unwrap();
        assert_eq!(span.symmetric_budget(12.0), 0.0);
    }

    #[test]
    fn rejects_ineligible_bar_states() {
        let pills = [pill(12.0, 188.0), pill(0.0, 0.0), pill(1588.0, 320.0)];
        assert!(compute_inline_span(pills, 1920.0, BarPosition::Top, BarLayout::FloatingPills, true, false).is_none());
        assert!(compute_inline_span(pills, 1920.0, BarPosition::Bottom, BarLayout::MinimalEdge, true, false).is_none());
        assert!(compute_inline_span(pills, 1920.0, BarPosition::Bottom, BarLayout::FloatingPills, true, true).is_none());
        let busy = compute_inline_span(
            [pill(12.0, 188.0), pill(900.0, 120.0), pill(1588.0, 320.0)],
            1920.0,
            BarPosition::Bottom,
            BarLayout::FloatingPills,
            false,
            false,
        )
        .unwrap();
        assert!(!busy.center_empty);
    }
}
