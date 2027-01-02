//! Hover window thumbnail previews for the app dock.
//!
//! Opens a single lightweight layer-shell popover above (or beside) the
//! hovered running app, anchored to the icon's maximum magnified crest so
//! hovering / magnification never covers or bounces the thumbnails. Live
//! pictures come from [`crate::window_pictures`] (released automatically when
//! the popover closes); where the compositor does not provide a picture, each
//! card falls back to the app's icon and window title.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, px,
};
use mandara_config::dock::{DockConfig, DockPosition};
use mandara_core::SpringConfig;
use mandara_services::toplevels::{Toplevel, ToplevelCommand};

use super::super::taskbar::previews::{
    GAP_PX, PAD_PX, PreviewCard, PreviewIds, preview_card, preview_card_h, window_caption,
};
use super::sheet::{self, Sheet};
use crate::glass::ReadOn as _;
use crate::hstrip::HStrip;
use crate::windows::Windows;

/// Popover spring (matches the dock's other lightweight popovers).
const OPEN_SPRING: SpringConfig = SpringConfig::new(560.0, 38.0, 1.0);
/// Gap between the dock's max crest and the popover, and output edge margin.
const ANCHOR_GAP_PX: f32 = 10.0;
const EDGE_MARGIN_PX: f32 = 8.0;
/// Outer corner radius of the preview popover surface.
const POPOVER_RADIUS_PX: f32 = 16.0;
/// Interval for checking `window.is_window_hovered()` while the preview
/// popover is open (works around GPUI on Wayland not always emitting
/// `on_hover(false)` when the pointer exits a shrunk input region).
const HOVER_POLL: Duration = Duration::from_millis(100);
/// Grace delay before closing when the pointer leaves the dock icon or popover,
/// giving time to move smoothly from the icon onto a thumbnail card.
pub(super) const HIDE_GRACE: Duration = Duration::from_millis(220);

/// What the open preview popover is currently showing.
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub key: String,
    pub window_ids: Vec<u64>,
    /// Output-local anchor rect extended to the icon's maximum magnified crest.
    pub anchor: (f32, f32, f32, f32),
    pub monitor: String,
}

/// Cached per-card fields rebuilt only when `target` or `Windows` changes, so
/// `render()` never clones `Toplevel` values or allocates captions.
#[derive(Clone, Debug, PartialEq)]
struct CardData {
    id: u64,
    app_id: String,
    caption: String,
    activated: bool,
    minimized: bool,
}

#[derive(Default)]
struct State {
    handle: Option<gpui::WindowHandle<PreviewPopover>>,
    /// Key / monitor / window IDs targeted by the active or pending preview
    /// (prevents re-queuing `open_window` across consecutive render frames).
    active_key: Option<String>,
    active_monitor: Option<String>,
    active_ids: Vec<u64>,
    close_task: Option<Task<()>>,
    /// True while the pointer is resting over the popover surface itself.
    pointer_inside: bool,
    /// Monotonic token so a stale deferred `show` never reopens after leave.
    epoch: u64,
    /// True during `cx.open_window` before `handle` is stored, so the very
    /// first render does not self-close.
    opening: bool,
}
impl Global for State {}

/// Pure placement of the preview popover relative to `anchor` (output-local),
/// clamped inside `output` with `edge` margin on every side.
pub(crate) fn popover_origin(
    position: DockPosition,
    output: (f32, f32),
    anchor: (f32, f32, f32, f32),
    panel: (f32, f32),
    gap: f32,
    edge: f32,
) -> (f32, f32) {
    let max_x = (output.0 - panel.0 - edge).max(edge);
    let max_y = (output.1 - panel.1 - edge).max(edge);
    let (x, y) = match position {
        DockPosition::Bottom => (
            anchor.0 + anchor.2 / 2.0 - panel.0 / 2.0,
            anchor.1 - gap - panel.1,
        ),
        DockPosition::Left => (
            anchor.0 + anchor.2 + gap,
            anchor.1 + anchor.3 / 2.0 - panel.1 / 2.0,
        ),
        DockPosition::Right => (
            anchor.0 - gap - panel.0,
            anchor.1 + anchor.3 / 2.0 - panel.1 / 2.0,
        ),
    };
    (x.clamp(edge, max_x), y.clamp(edge, max_y))
}

fn card_size(cfg: &DockConfig) -> (f32, f32) {
    let w = cfg.preview_width;
    (w, preview_card_h(w))
}

/// Computes `(width, height)` for `count` preview cards, hard-capping width to
/// `output_w - EDGE_MARGIN_PX * 2.0` so horizontal scrolling stays reachable.
pub(crate) fn panel_size(count: usize, cfg: &DockConfig, output_w: f32) -> (f32, f32) {
    let across = count.max(1).min(cfg.preview_count.max(1) as usize) as f32;
    let (cw, ch) = card_size(cfg);
    let desired_w = across * cw + (across - 1.0) * GAP_PX + PAD_PX * 2.0;
    let cap_w = (output_w - EDGE_MARGIN_PX * 2.0).max(cw + PAD_PX * 2.0);
    let w = if output_w > 0.0 {
        desired_w.min(cap_w)
    } else {
        desired_w
    };
    (w, ch + PAD_PX * 2.0)
}

fn window_alive(h: gpui::WindowHandle<PreviewPopover>, cx: &App) -> bool {
    cx.windows().iter().any(|w| w.window_id() == h.window_id())
}

pub(super) fn is_open_on(monitor: &str, cx: &App) -> bool {
    let Some(s) = cx.try_global::<State>() else {
        return false;
    };
    if s.active_monitor.as_deref() != Some(monitor) {
        return false;
    }
    if s.opening {
        return true;
    }
    s.handle.is_some_and(|h| window_alive(h, cx))
}

/// Returns `true` when the open (or opening) preview already matches `monitor`,
/// `key`, and exact `window_ids` — zero allocations.
pub(super) fn matches_target(
    monitor: &str,
    key: &str,
    window_ids: impl Iterator<Item = u64>,
    cx: &App,
) -> bool {
    let Some(s) = cx.try_global::<State>() else {
        return false;
    };
    if !s.opening && !s.handle.is_some_and(|h| window_alive(h, cx)) {
        return false;
    }
    if s.active_monitor.as_deref() != Some(monitor) || s.active_key.as_deref() != Some(key) {
        return false;
    }
    s.active_ids.iter().copied().eq(window_ids)
}

/// Whether a grace-close timer is currently armed.
pub(super) fn has_close_task(cx: &App) -> bool {
    cx.try_global::<State>()
        .is_some_and(|s| s.close_task.is_some())
}

/// Cancels any pending grace close (pointer entered the dock icon or popover).
pub(super) fn cancel_close(cx: &mut App) {
    cx.default_global::<State>().close_task = None;
}

/// Schedules closing after [`HIDE_GRACE`] only if the open preview belongs to
/// `monitor`.
pub(super) fn schedule_close_on(monitor: &str, cx: &mut App) {
    if !is_open_on(monitor, cx) {
        return;
    }
    schedule_close(cx);
}

/// Schedules closing after [`HIDE_GRACE`] unless the pointer moves back onto
/// the popover or a running dock icon.
pub(super) fn schedule_close(cx: &mut App) {
    let st = cx.default_global::<State>();
    st.epoch = st.epoch.wrapping_add(1);
    let my_epoch = st.epoch;
    if st.handle.is_none() && st.active_key.is_none() {
        return;
    }
    if st.pointer_inside {
        return;
    }
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(HIDE_GRACE).await;
        cx.update(|cx| {
            let should_close = cx
                .try_global::<State>()
                .is_some_and(|s| s.epoch == my_epoch && !s.pointer_inside);
            if should_close {
                close(cx);
            }
        });
    });
    cx.default_global::<State>().close_task = Some(task);
}

/// Closes the preview popover if it belongs to `monitor`.
pub(super) fn close_on(monitor: &str, cx: &mut App) {
    if cx
        .try_global::<State>()
        .is_some_and(|s| s.active_monitor.as_deref() == Some(monitor))
    {
        close(cx);
    }
}

/// Immediately closes all preview popover windows (including any orphans).
pub(super) fn close(cx: &mut App) {
    let st = cx.default_global::<State>();
    st.epoch = st.epoch.wrapping_add(1);
    st.close_task = None;
    st.pointer_inside = false;
    st.active_key = None;
    st.active_monitor = None;
    st.active_ids.clear();
    let handle = st.handle.take();
    if let Some(h) = handle {
        let _ = h.update(cx, |_, window, _| window.remove_window());
        super::popover_closed(h.into(), cx);
    }
}

/// Closes the preview popover from inside one of its own event handlers
/// (avoids re-entrant `WindowHandle::update` on the currently borrowed window,
/// which silently failed and left zombie popovers on screen).
fn close_here(window: &mut Window, cx: &mut App) {
    let my_id = window.window_handle().window_id();
    let st = cx.default_global::<State>();
    st.epoch = st.epoch.wrapping_add(1);
    st.close_task = None;
    st.pointer_inside = false;
    st.active_key = None;
    st.active_monitor = None;
    st.active_ids.clear();
    let prev = st.handle.take().filter(|h| h.window_id() != my_id);
    super::popover_closed(window.window_handle(), cx);
    window.remove_window();
    if let Some(h) = prev {
        let _ = h.update(cx, |_, w, _| w.remove_window());
        super::popover_closed(h.into(), cx);
    }
}

/// Shows window previews for `target`, updating the open popover in place when
/// possible so moving between apps never flickers or stacks multiple windows.
pub(super) fn show(target: Target, cx: &mut App) {
    if target.window_ids.is_empty() {
        close(cx);
        return;
    }
    cancel_close(cx);
    let st = cx.default_global::<State>();
    st.epoch = st.epoch.wrapping_add(1);
    st.active_key = Some(target.key.clone());
    st.active_monitor = Some(target.monitor.clone());
    st.active_ids.clear();
    st.active_ids.extend_from_slice(&target.window_ids);

    if let Some(h) = cx.try_global::<State>().and_then(|s| s.handle)
        && window_alive(h, cx)
    {
        let monitor = target.monitor.clone();
        let updated = h.update(cx, |v, _, cx| {
            if v.target.monitor == monitor {
                v.target = target.clone();
                v.rebuild_cards(cx);
                // Keep the already-open popover opaque for instant switching.
                cx.notify();
                true
            } else {
                false
            }
        });
        if updated.unwrap_or(false) {
            return;
        }
    }
    // Close the old handle (e.g. different monitor or compositor-closed) before opening.
    if let Some(old) = cx.default_global::<State>().handle.take() {
        let _ = old.update(cx, |_, window, _| window.remove_window());
        super::popover_closed(old.into(), cx);
    }
    // Never take keyboard focus on a hover preview.
    let options = sheet::popover_options(
        &target.monitor,
        gpui::layer_shell::KeyboardInteractivity::None,
        cx,
    );
    let windows = crate::windows::init(cx);
    let monitor = target.monitor.clone();
    let key = target.key.clone();
    let ids = target.window_ids.clone();
    cx.default_global::<State>().opening = true;
    let handle = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            cx.observe(&windows, |this: &mut PreviewPopover, _, cx| {
                this.prune_closed(cx);
                // Other apps' windows change all day.
                if this.rebuild_cards(cx) {
                    cx.notify();
                }
            })
            .detach();
            // Poll hover state only while this popover is alive so leaving the
            // shrunk Wayland input region always triggers `schedule_close`,
            // without repainting every 100 ms when state is unchanged.
            let hover_poll = cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(HOVER_POLL).await;
                    let keep_going = this.update_in(cx, |_, window, cx| {
                        if !window.is_window_hovered() {
                            let was_inside = cx
                                .try_global::<State>()
                                .is_some_and(|s| s.pointer_inside);
                            if was_inside {
                                cx.default_global::<State>().pointer_inside = false;
                                schedule_close(cx);
                            }
                        }
                        true
                    });
                    if !keep_going.unwrap_or(false) {
                        break;
                    }
                }
            });
            let mut popover = PreviewPopover {
                target,
                windows,
                cards: Vec::new(),
                sheet: Sheet::new(OPEN_SPRING),
                strip: HStrip::new(),
                region: None,
                _hover_poll: hover_poll,
            };
            popover.rebuild_cards(cx);
            popover
        })
    });
    cx.default_global::<State>().opening = false;
    match handle {
        Ok(h) => {
            let prev = cx.default_global::<State>().handle.replace(h);
            let st = cx.default_global::<State>();
            st.active_key = Some(key);
            st.active_monitor = Some(monitor.clone());
            st.active_ids = ids;
            st.pointer_inside = false;
            super::popover_opened(&monitor, h.into(), cx);
            if let Some(prev) = prev {
                let _ = prev.update(cx, |_, window, _| window.remove_window());
                super::popover_closed(prev.into(), cx);
            }
        }
        Err(err) => {
            let st = cx.default_global::<State>();
            st.active_key = None;
            st.active_monitor = None;
            st.active_ids.clear();
            tracing::warn!("dock preview popover: {err:#}");
        }
    }
}

fn activate_window(id: u64, minimized: bool, window: &mut Window, cx: &mut App) {
    if minimized
        && let Some(windows) = crate::windows::windows(cx)
    {
        windows.read(cx).send(ToplevelCommand::SetMinimized(id, false));
    }
    crate::windows::activate(id, cx);
    close_here(window, cx);
}

/// The cards for windows `ids`, in the order of the window list.
fn cards_for(ids: &[u64], list: &[Toplevel]) -> Vec<CardData> {
    list.iter()
        .filter(|w| ids.contains(&w.id))
        .map(|w| CardData {
            id: w.id,
            app_id: w.app_id.clone(),
            caption: window_caption(w),
            activated: w.activated,
            minimized: w.minimized,
        })
        .collect()
}

struct PreviewPopover {
    target: Target,
    windows: Entity<Windows>,
    cards: Vec<CardData>,
    sheet: Sheet,
    strip: HStrip,
    region: Option<(i32, i32, i32, i32)>,
    _hover_poll: Task<()>,
}

impl PreviewPopover {
    /// Reads the cards again. Returns whether any of them changed.
    fn rebuild_cards(&mut self, cx: &App) -> bool {
        let list = self.windows.read(cx).list();
        let cards = cards_for(&self.target.window_ids, list);
        let changed = cards != self.cards;
        self.cards = cards;
        changed
    }

    fn prune_closed(&mut self, cx: &mut Context<Self>) {
        let alive = self.windows.read(cx).list();
        let before = self.target.window_ids.len();
        self.target
            .window_ids
            .retain(|id| alive.iter().any(|w| w.id == *id));
        if self.target.window_ids.len() == before {
            return;
        }
        if let Some(st) = cx.try_global::<State>()
            && st.active_monitor.as_deref() == Some(self.target.monitor.as_str())
            && st.active_key.as_deref() == Some(self.target.key.as_str())
        {
            let ids = self.target.window_ids.clone();
            cx.default_global::<State>().active_ids = ids;
        }
        if self.target.window_ids.is_empty() {
            cx.defer(close);
        }
    }
}

impl Render for PreviewPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Self-cleanup: if State no longer owns this window (and we are not in
        // the middle of opening it), remove it so a stale popover never sticks.
        let my_id = window.window_handle().window_id();
        let owned = cx.try_global::<State>().is_some_and(|s| {
            s.opening || s.handle.is_some_and(|h| h.window_id() == my_id)
        });
        if !owned {
            window.remove_window();
            return div().into_any_element();
        }
        let palette = mandara_core::frame_palette(window, cx);
        let cfg = crate::state::config(cx).read(cx).get();
        let dock_cfg = cfg.dock_sanitized();
        if !dock_cfg.window_previews {
            close_here(window, cx);
            return div().into_any_element();
        }
        let scale = window.scale_factor();
        let (ow, oh) = super::output_size(&self.target.monitor, cx);
        let (pw, ph) = panel_size(self.cards.len(), &dock_cfg, ow);
        let (px0, py0) = popover_origin(
            dock_cfg.position,
            (ow, oh),
            self.target.anchor,
            (pw, ph),
            ANCHOR_GAP_PX,
            EDGE_MARGIN_PX,
        );
        // Only intercept input on the popover card itself so hovering other
        // dock icons beneath immediately switches the preview in place.
        let irect = (
            px0.floor() as i32,
            py0.floor() as i32,
            pw.ceil().max(1.0) as i32,
            ph.ceil().max(1.0) as i32,
        );
        if self.region != Some(irect) {
            let bounds = [gpui::Bounds {
                origin: gpui::point(px(irect.0 as f32), px(irect.1 as f32)),
                size: gpui::size(px(irect.2 as f32), px(irect.3 as f32)),
            }];
            window.set_input_region(Some(&bounds));
            self.region = Some(irect);
        }
        let material = crate::components::materials::Material::dock(&dock_cfg);
        let radius = crate::style::radius(POPOVER_RADIUS_PX);
        let mono = cfg.appearance.bar_icons == mandara_config::IconStyle::Monochrome;
        let (cw, ch) = card_size(&dock_cfg);
        let opacity = self.sheet.step(false, window, cx).clamp(0.0, 1.0);

        let row = self
            .strip
            .row("dock-preview-row")
            .gap(px(GAP_PX))
            .children(self.cards.iter().map(|c| {
                let (win_id, minimized) = (c.id, c.minimized);
                preview_card(
                    PreviewIds {
                        card: "dock-preview",
                        well: "dock-preview-well",
                        close: "dock-preview-close",
                    },
                    PreviewCard {
                        id: win_id,
                        app_id: &c.app_id,
                        caption: &c.caption,
                        activated: c.activated,
                        width: cw,
                        mono,
                        focusable: false,
                    },
                    &self.strip,
                    &palette,
                    move |window, cx| activate_window(win_id, minimized, window, cx),
                    window,
                    cx,
                )
            }));
        let body = self
            .strip
            .with_chevrons("dock-preview-more", row, ch, &palette);

        let panel = div()
            .id("dock-preview-popover")
            .absolute()
            .left(px(px0))
            .top(px(py0))
            .w(px(pw))
            .h(px(ph))
            .p(px(PAD_PX))
            .overflow_hidden()
            .rounded(px(radius))
            .opacity(opacity)
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .on_hover(|inside: &bool, _, cx| {
                cx.default_global::<State>().pointer_inside = *inside;
                if *inside {
                    cancel_close(cx);
                } else {
                    schedule_close(cx);
                }
            });
        // (The popover's surface covers the whole display.)
        let behind = crate::glass::behind_bar(&self.target.monitor, (0.0, 0.0), &palette, scale, cx);
        let panel = crate::components::materials::dress(
            panel,
            &material,
            behind.clone(),
            ph,
            radius,
            &palette,
            scale,
            Some(window.window_handle()),
            cx,
        )
        .child(body);

        div()
            .id("dock-preview-backdrop")
            .size_full()
            .on_hover(|inside: &bool, _, cx| {
                if !*inside {
                    cx.default_global::<State>().pointer_inside = false;
                    schedule_close(cx);
                }
            })
            .child(panel)
            .read_on(behind.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_origin_places_above_bottom_and_clamps_to_output() {
        let output = (1920.0, 1080.0);
        let panel = (450.0, 170.0);
        // Centered bottom anchor.
        let (x, y) = popover_origin(DockPosition::Bottom, output, (900.0, 960.0, 60.0, 120.0), panel, 10.0, 8.0);
        assert!((x - (930.0 - 225.0)).abs() < 0.01);
        assert!((y - (960.0 - 10.0 - 170.0)).abs() < 0.01);

        // Far-left bottom anchor clamps to edge margin.
        let (lx, _) = popover_origin(DockPosition::Bottom, output, (4.0, 960.0, 60.0, 120.0), panel, 10.0, 8.0);
        assert_eq!(lx, 8.0);

        // Left dock places to the right of the anchor crest.
        let (rx, ry) = popover_origin(DockPosition::Left, output, (10.0, 500.0, 120.0, 60.0), panel, 10.0, 8.0);
        assert!((rx - (130.0 + 10.0)).abs() < 0.01);
        assert!((ry - (530.0 - 85.0)).abs() < 0.01);

        // Right dock places to the left of the anchor crest.
        let (rrx, _) = popover_origin(DockPosition::Right, output, (1790.0, 500.0, 120.0, 60.0), panel, 10.0, 8.0);
        assert!((rrx - (1790.0 - 10.0 - 450.0)).abs() < 0.01);
    }

    #[test]
    fn cards_change_only_with_the_windows_they_show() {
        let win = |id: u64, title: &str| Toplevel { id, app_id: "foot".into(), title: title.into(), ..Default::default() };
        let before = cards_for(&[1, 2], &[win(1, "a"), win(2, "b"), win(3, "c")]);
        assert_eq!(before.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(before, cards_for(&[1, 2], &[win(1, "a"), win(2, "b"), win(3, "another page")]));
        assert_ne!(before, cards_for(&[1, 2], &[win(1, "a"), win(2, "renamed"), win(3, "c")]));
    }

    #[test]
    fn panel_size_hard_caps_width_to_output_viewport() {
        let cfg = DockConfig {
            preview_width: 320.0,
            preview_count: 8,
            ..DockConfig::default()
        };
        let (w, _) = panel_size(8, &cfg, 1920.0);
        assert_eq!(w, 1920.0 - EDGE_MARGIN_PX * 2.0);
        let (small_w, _) = panel_size(2, &cfg, 1920.0);
        assert!(small_w < 1920.0);
    }
}
