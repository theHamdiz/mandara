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
    /// Whether a visible pill exists on the left side of the screen.
    pub has_left: bool,
    /// Whether a visible pill exists on the right side of the screen.
    pub has_right: bool,
    /// Whether the bar's center zone has no items and no rendered pill.
    pub center_empty: bool,
    /// Output width in logical pixels (for screen-center fallback).
    pub surface_width: f32,
}

impl InlineSpan {
    /// True when both side pills are present (dock centers between them for
    /// equal margins). When only one side has a pill, the dock stays centered
    /// on the screen instead.
    pub fn both_sides(&self) -> bool {
        self.has_left && self.has_right
    }

    /// Target horizontal center for an inline dock: midpoint between the two
    /// side pills when both are present, else the screen center.
    pub fn center_x(&self) -> f32 {
        if self.both_sides() {
            (self.left_end_x + self.right_start_x) / 2.0
        } else {
            self.surface_width / 2.0
        }
    }

    /// Maximum width available for an inline dock keeping `clearance` px clear
    /// of the side pills (equal gap between both pills when both exist, or
    /// symmetric around the screen center when only one pill exists).
    pub fn budget(&self, clearance: f32) -> f32 {
        if self.both_sides() {
            (self.right_start_x - self.left_end_x - clearance * 2.0).max(0.0)
        } else {
            self.symmetric_budget(clearance)
        }
    }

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

/// Natural (unshrunk) horizontal width requested by an inline dock per output,
/// so `BarPillRows::Auto` can wrap side pills onto two rows before the dock
/// has to shrink.
#[derive(Default)]
struct DockNaturalWidths(BTreeMap<String, f32>);
impl Global for DockNaturalWidths {}

/// Publishes the inline dock's natural width for `monitor`. Returns `true`
/// when it changed significantly (avoiding per-frame churn).
pub fn publish_dock_natural_width(monitor: &str, width: Option<f32>, cx: &mut App) -> bool {
    let map = &mut cx.default_global::<DockNaturalWidths>().0;
    match width {
        Some(w) => {
            let changed = map.get(monitor).is_none_or(|old| (*old - w).abs() > 0.5);
            if changed {
                map.insert(monitor.to_string(), w);
            }
            changed
        }
        None => map.remove(monitor).is_some(),
    }
}

/// Resolved row counts (`[start, center, end]`) per output for horizontal
/// `FloatingPills` bars so `ExclusionView` reserves the actual two-row height.
#[derive(Default)]
struct BarZoneRows(BTreeMap<String, [u8; 3]>);
impl Global for BarZoneRows {}

/// Publishes resolved row counts for `monitor`. Returns `true` if changed.
pub fn publish_zone_rows(monitor: &str, rows: Option<[u8; 3]>, cx: &mut App) -> bool {
    let map = &mut cx.default_global::<BarZoneRows>().0;
    match rows {
        Some(r) => {
            if map.get(monitor) == Some(&r) {
                false
            } else {
                map.insert(monitor.to_string(), r);
                true
            }
        }
        None => map.remove(monitor).is_some(),
    }
}

/// Last published row counts for `monitor`, if any.
pub fn zone_rows_for(monitor: &str, cx: &App) -> [u8; 3] {
    cx.try_global::<BarZoneRows>()
        .and_then(|m| m.0.get(monitor).copied())
        .unwrap_or([1, 1, 1])
}

/// Last published natural width of the inline dock on `monitor`, if any.
pub fn dock_natural_width(monitor: &str, cx: &App) -> Option<f32> {
    cx.try_global::<DockNaturalWidths>()
        .and_then(|m| m.0.get(monitor).copied())
}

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
    let mut has_left = false;
    let mut has_right = false;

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
            has_left = true;
        } else if x0 >= center_x {
            right_start_x = right_start_x.min(x0);
            has_right = true;
        } else {
            // A side pill crossed the screen center: leave zero room so the
            // dock falls back safely above the bar.
            left_end_x = center_x;
            right_start_x = center_x;
            has_left = true;
            has_right = true;
        }
    }

    Some(InlineSpan {
        left_end_x,
        right_start_x,
        has_left,
        has_right,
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
    fn computes_gap_center_with_both_pills_and_screen_center_with_one() {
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
        assert!(span.both_sides());
        assert_eq!(span.left_end_x, 200.0);
        assert_eq!(span.right_start_x, 1588.0);
        // Both sides present: centered between left_end_x and right_start_x with equal margins.
        assert!((span.center_x() - 894.0).abs() < 0.01);
        assert!((span.budget(12.0) - (1588.0 - 200.0 - 24.0)).abs() < 0.01);
        // Symmetric budget remains available for callers comparing against screen center.
        assert!((span.symmetric_budget(12.0) - 1232.0).abs() < 0.01);

        // Single side pill (right only): stays centered on the screen.
        let right_only = compute_inline_span(
            [pill(0.0, 0.0), pill(0.0, 0.0), pill(1588.0, 320.0)],
            1920.0,
            BarPosition::Bottom,
            BarLayout::FloatingPills,
            true,
            false,
        )
        .unwrap();
        assert!(!right_only.both_sides());
        assert!((right_only.center_x() - 960.0).abs() < 0.01);
        assert!((right_only.budget(12.0) - 1232.0).abs() < 0.01);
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
