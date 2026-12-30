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
use std::rc::Rc;

use gpui::{App, Bounds, Context, Global, Pixels, Subscription};
use mandara_config::{BarConfig, BarLayout, BarPosition, ShellConfig};

use super::layout::Metrics;
use crate::plugins::dock::DockRoom;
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

/// Bars and the rows their pills take ([`Metrics::zone_rows`]).
type Rows = Rc<[(String, [u8; 3])]>;

/// What the bars and the dock on one output settled on by themselves, which
/// the settings alone don't say: what their reservations go by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// Who keeps the dock's room.
    pub dock: DockRoom,
    /// The bars with pills on two rows.
    rows: Option<Rows>,
    /// Whether the side bars join the main bar here (`None`: no output known).
    joined: Option<bool>,
}

impl Live {
    pub fn on(cfg: &ShellConfig, monitor: &str, cx: &App) -> Self {
        Self {
            dock: crate::plugins::dock::room_on(cfg, monitor, cx),
            rows: rows_on(monitor, cx).cloned(),
            joined: Some(cfg.side_bars_join_on(monitor)),
        }
    }

    /// [`Self::on`] for a surface that may not know its output yet.
    pub fn on_any(cfg: &ShellConfig, monitor: Option<&str>, cx: &App) -> Self {
        monitor.map_or_else(Self::default, |monitor| Self::on(cfg, monitor, cx))
    }

    /// The metrics of bar `id` as it stands.
    pub fn metrics_of(&self, cfg: &ShellConfig, id: &str, bar: &BarConfig, joined: bool, radius_scale: f32) -> Metrics {
        let mut m = Metrics::of_bar(cfg, bar, joined, radius_scale);
        if m.supports_two_row_pills()
            && let Some((_, rows)) = self.rows.iter().flat_map(|r| r.iter()).find(|(bar, _)| bar == id)
        {
            m.zone_rows = *rows;
        }
        m
    }

    /// The main bar's metrics as it stands.
    pub fn main_metrics(&self, cfg: &ShellConfig, radius_scale: f32) -> Metrics {
        let joined = self.joined.unwrap_or_else(|| cfg.side_bars_join());
        match cfg.bars.primary_id() {
            Some(id) => self.metrics_of(cfg, id, cfg.bar(), joined, radius_scale),
            None => Metrics::of_bar(cfg, cfg.bar(), joined, radius_scale),
        }
    }
}

/// The room a pill takes while it moves to `target`: all it has covered
/// since it set out, so that the dock never moves in under a pill still
/// shrinking, and makes way at once for one that grows.
pub fn held_extent(
    held: Bounds<Pixels>,
    now: Bounds<Pixels>,
    target: Bounds<Pixels>,
    moving: bool,
) -> Bounds<Pixels> {
    if !moving {
        return target;
    }
    let mut all: Option<Bounds<Pixels>> = None;
    for b in [held, now, target] {
        if f32::from(b.size.width) > 0.0 {
            all = Some(all.map_or(b, |a| a.union(&b)));
        }
    }
    all.unwrap_or(target)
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

/// Publishes the inline dock's natural width for `monitor`, and says whether
/// it changed.
pub fn publish_dock_natural_width(monitor: &str, width: Option<f32>, cx: &mut App) -> bool {
    let same = match (dock_natural_width(monitor, cx), width) {
        (Some(old), Some(new)) => (old - new).abs() <= NATURAL_WIDTH_EPSILON_PX,
        (old, new) => old == new,
    };
    if same {
        return false;
    }
    let map = &mut cx.default_global::<DockNaturalWidths>().0;
    match width {
        Some(w) => {
            map.insert(monitor.to_string(), w);
        }
        None => {
            map.remove(monitor);
        }
    }
    true
}

/// Forgets the natural width of docks that are gone, and says whose.
pub fn drop_dock_widths(there: impl Fn(&str) -> bool, cx: &mut App) -> Vec<String> {
    let gone: Vec<String> = cx
        .try_global::<DockNaturalWidths>()
        .map(|all| all.0.keys().filter(|monitor| !there(monitor)).cloned().collect())
        .unwrap_or_default();
    if !gone.is_empty() {
        cx.default_global::<DockNaturalWidths>().0.retain(|monitor, _| !gone.contains(monitor));
    }
    gone
}

/// The smallest change of a dock's length its bar hears of, px.
const NATURAL_WIDTH_EPSILON_PX: f32 = 0.5;

/// Last published natural width of the inline dock on `monitor`, if any.
pub fn dock_natural_width(monitor: &str, cx: &App) -> Option<f32> {
    cx.try_global::<DockNaturalWidths>()
        .and_then(|m| m.0.get(monitor).copied())
}

/// The bars with pills on two rows, per output.
#[derive(Default)]
pub struct BarRows(BTreeMap<String, Rows>);
impl Global for BarRows {}

fn rows_on<'a>(monitor: &str, cx: &'a App) -> Option<&'a Rows> {
    cx.try_global::<BarRows>().and_then(|rows| rows.0.get(monitor))
}

/// Says how many rows the pills of `monitor`'s `bars` take. Those who watch
/// ([`observe_rows`]) hear of it only when it changed.
pub fn publish_rows<'a>(monitor: &str, bars: impl Iterator<Item = (&'a str, [u8; 3])> + Clone, cx: &mut App) {
    let tall = bars.filter(|(_, rows)| rows.iter().any(|n| *n > 1));
    let mut now = tall.clone();
    let kept = rows_on(monitor, cx).map_or(&[][..], |rows| rows);
    if kept.iter().all(|(id, rows)| now.next().is_some_and(|(bar, new)| bar == id && new == *rows)) && now.next().is_none() {
        return;
    }
    let tall: Rows = tall.map(|(id, rows)| (id.to_string(), rows)).collect();
    let all = &mut cx.default_global::<BarRows>().0;
    if tall.is_empty() {
        all.remove(monitor);
    } else {
        all.insert(monitor.to_string(), tall);
    }
}

/// Calls `f` when a bar's pills take another row, or give one back.
pub fn observe_rows<V: 'static>(cx: &mut Context<V>, mut f: impl FnMut(&mut V, &mut Context<V>) + 'static) -> Subscription {
    cx.observe_global::<BarRows>(move |view, cx| f(view, cx))
}

/// [`observe_rows`] for the whole app.
pub fn on_rows(cx: &mut App, f: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<BarRows>(f)
}

/// The outputs where the main bar has pills on two rows.
pub fn main_on_two_rows<'a>(cfg: &'a ShellConfig, cx: &'a App) -> impl Iterator<Item = &'a str> {
    let main = cfg.bars.primary_id();
    let of_main = move |rows: &Rows| rows.iter().any(|(id, _)| Some(id.as_str()) == main);
    cx.try_global::<BarRows>().into_iter().flat_map(|all| all.0.iter()).filter(move |(_, rows)| of_main(rows)).map(|(output, _)| output.as_str())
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
    // (Read first: this runs every frame, and taking the global to write to
    // tells everyone who watches it.)
    if inline_span(monitor, cx) == span {
        return false;
    }
    let spans = &mut cx.default_global::<BarInlineSpans>().0;
    match span {
        Some(span) => {
            // (Its place is there after the first time: no new name.)
            if let Some(kept) = spans.get_mut(monitor) {
                *kept = span;
            } else {
                spans.insert(monitor.to_string(), span);
            }
        }
        None => {
            spans.remove(monitor);
        }
    }
    true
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

    #[test]
    fn a_bar_with_two_rows_keeps_its_whole_height_free() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        cfg.bar_mut().position = BarPosition::Bottom;
        let id = cfg.bars.primary_id().unwrap().to_string();
        let live = Live { rows: Some([(id, [1, 1, 2])].into()), ..Live::default() };
        let one = Metrics::of(&cfg, 1.0);
        let two = live.main_metrics(&cfg, 1.0);
        let row = two.row_height() + crate::bar::layout::ROW_GAP_PX;
        assert!((two.bar_far_edge() - one.bar_far_edge() - row).abs() < 0.01);
        let zone = |live: &Live| crate::shell::ExclusionView::zone_for(BarPosition::Bottom, &cfg, "DP-1", live);
        assert!(zone(&live) > zone(&Live::default()));
        let depth = |live: &Live| crate::launcher_place::edge_depths_for(&cfg, Some("DP-1"), 1.0, live).1;
        assert!((depth(&live) - depth(&Live::default()) - row).abs() < 0.01);
        // Only the glass pills have rows.
        cfg.bar_mut().layout = BarLayout::MinimalEdge;
        assert_eq!(live.main_metrics(&cfg, 1.0), Metrics::of(&cfg, 1.0));
    }

    #[test]
    fn a_second_bar_elsewhere_leaves_side_bars_joined_here() {
        use mandara_config::outputs::{ScreenChoice, ScreenSet};
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        cfg.bar_mut().pill_rows = mandara_config::BarPillRows::Double;
        cfg.side_bars.enabled = true;
        cfg.side_bars.left.enabled = true;
        cfg.side_bars.joined = true;
        let displays = ScreenSet { show_on: ScreenChoice::Selected, outputs: vec!["HDMI-A-1".into()] };
        cfg.bars.add(BarConfig { position: cfg.bar().position, displays, ..BarConfig::default() }, None);
        assert!(cfg.side_bars_join_on("DP-1") && !cfg.side_bars_join_on("HDMI-A-1"));
        let live = |joined| Live { joined: Some(joined), ..Live::default() };
        for (output, joined) in [("DP-1", true), ("HDMI-A-1", false)] {
            let drawn = Metrics::on_output(&cfg, output, 1.0);
            assert_eq!(drawn.supports_two_row_pills(), !joined, "{output}: joined, it is the edge frame");
            assert_eq!(live(joined).main_metrics(&cfg, 1.0).bar_far_edge(), drawn.bar_far_edge(), "{output}: what it keeps is what it draws");
            assert_eq!(crate::bar::side::metrics_on(&cfg, false, output, 1.0).edge_gap == 0.0, joined, "{output}");
        }
    }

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
    fn a_pill_keeps_its_room_until_it_has_shrunk() {
        let (wide, narrow) = (pill(12.0, 300.0), pill(12.0, 100.0));
        let mid = pill(12.0, 180.0);
        // Shrinking: the old room, until it rests.
        let held = held_extent(wide, mid, narrow, true);
        assert_eq!(f32::from(held.size.width), 300.0);
        assert_eq!(held_extent(held, narrow, narrow, false), narrow);
        // Growing: the new room at once.
        assert_eq!(f32::from(held_extent(narrow, mid, wide, true).size.width), 300.0);
        // Appearing from nothing: no room at the place it had none.
        assert_eq!(held_extent(pill(0.0, 0.0), pill(0.0, 0.0), narrow, true), narrow);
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
