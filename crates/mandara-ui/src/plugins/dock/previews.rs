//! Hover window thumbnail previews for the app dock.
//!
//! Opens a single lightweight layer-shell popover above (or beside) the
//! hovered running app, anchored to the icon's maximum magnified crest so
//! hovering / magnification never covers or bounces the thumbnails. Live
//! pictures come from [`crate::window_pictures`] (released automatically when
//! the popover closes); where the compositor does not provide a picture, each
//! card falls back to the app's icon and window title.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, Global, ImageSource, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit, ParentElement as _,
    Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task,
    Window, div, img, prelude::FluentBuilder as _, px,
};
use mandara_config::dock::{DockConfig, DockPosition};
use mandara_core::{SpringConfig, ToGpui as _};
use mandara_services::toplevels::ToplevelCommand;
use mandara_theme::MandaraPalette;

use super::sheet::{self, Sheet};
use crate::bidi::Bidi as _;
use crate::kit::{icon_button, text};
use crate::windows::Windows;

/// Popover spring (matches the dock's other lightweight popovers).
const OPEN_SPRING: SpringConfig = SpringConfig::new(560.0, 38.0, 1.0);
/// Outer padding, card spacing, and gap between the dock's max crest and the popover.
const PAD_PX: f32 = 10.0;
const GAP_PX: f32 = 8.0;
const ANCHOR_GAP_PX: f32 = 10.0;
const EDGE_MARGIN_PX: f32 = 8.0;
/// Card inner geometry and picture aspect ratio.
const CARD_PAD_PX: f32 = 8.0;
const TITLE_H_PX: f32 = 22.0;
const TITLE_GAP_PX: f32 = 6.0;
const ASPECT: f32 = 0.6;
const CARD_RADIUS_PX: f32 = 12.0;
const POPOVER_RADIUS_PX: f32 = 16.0;
/// Fallback icon and close button sizes inside a preview card.
const FALLBACK_ICON_PX: f32 = 40.0;
const CLOSE_PX: f32 = 20.0;
/// State layers for the picture well, hover, press, and focused window.
const WELL_ALPHA: f32 = 0.06;
const HOVER_ALPHA: f32 = 0.08;
const PRESS_ALPHA: f32 = 0.14;
const FOCUSED_ALPHA: f32 = 0.16;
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
#[derive(Clone, Debug)]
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
    /// Any additional handles still waiting for Wayland teardown (ensures an
    /// orphaned preview window can never stay stuck on screen).
    extras: Vec<gpui::WindowHandle<PreviewPopover>>,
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
    let pic_h = ((w - CARD_PAD_PX * 2.0) * ASPECT).round();
    let h = CARD_PAD_PX * 2.0 + TITLE_H_PX + TITLE_GAP_PX + pic_h;
    (w, h)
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
    if st.handle.is_none() && st.extras.is_empty() && st.active_key.is_none() {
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
    let mut to_close = std::mem::take(&mut st.extras);
    if let Some(h) = st.handle.take() {
        to_close.push(h);
    }
    for h in to_close {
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
    let mut extras = std::mem::take(&mut st.extras);
    if let Some(h) = st.handle.take()
        && h.window_id() != my_id
    {
        extras.push(h);
    }
    super::popover_closed(window.window_handle(), cx);
    window.remove_window();
    for h in extras {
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
    // Drain any leftover extra handles first.
    let stale: Vec<_> = std::mem::take(&mut cx.default_global::<State>().extras);
    for h in stale {
        let _ = h.update(cx, |_, window, _| window.remove_window());
        super::popover_closed(h.into(), cx);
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
    // Use `OnDemand` so Escape reaches this surface and closes the preview.
    let options = sheet::popover_options(
        &target.monitor,
        gpui::layer_shell::KeyboardInteractivity::OnDemand,
        cx,
    );
    let windows = crate::windows::init(cx);
    let monitor = target.monitor.clone();
    let key = target.key.clone();
    let ids = target.window_ids.clone();
    cx.default_global::<State>().opening = true;
    let handle = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            cx.observe(&windows, |this: &mut PreviewPopover, _, cx| {
                this.prune_closed(cx);
                this.rebuild_cards(cx);
                cx.notify();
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
                scroll: ScrollHandle::new(),
                focus,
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
            let st = cx.default_global::<State>();
            if let Some(prev) = st.handle.replace(h) {
                st.extras.push(prev);
            }
            st.active_key = Some(key);
            st.active_monitor = Some(monitor.clone());
            st.active_ids = ids;
            st.pointer_inside = false;
            super::popover_opened(&monitor, h.into(), cx);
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

struct PreviewPopover {
    target: Target,
    windows: Entity<Windows>,
    cards: Vec<CardData>,
    sheet: Sheet,
    scroll: ScrollHandle,
    focus: gpui::FocusHandle,
    region: Option<(i32, i32, i32, i32)>,
    _hover_poll: Task<()>,
}

impl PreviewPopover {
    fn rebuild_cards(&mut self, cx: &App) {
        let list = self.windows.read(cx).list();
        self.cards.clear();
        for w in list {
            if !self.target.window_ids.contains(&w.id) {
                continue;
            }
            let caption = if w.title.trim().is_empty() {
                super::super::window::app_name(&w.app_id)
            } else {
                w.title.clone()
            };
            self.cards.push(CardData {
                id: w.id,
                app_id: w.app_id.clone(),
                caption,
                activated: w.activated,
                minimized: w.minimized,
            });
        }
    }

    fn prune_closed(&mut self, cx: &mut Context<Self>) {
        let alive = self.windows.read(cx).list();
        self.target
            .window_ids
            .retain(|id| alive.iter().any(|w| w.id == *id));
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

    fn render_card(
        card: &CardData,
        card_w: f32,
        mono: bool,
        palette: &MandaraPalette,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let inner_w = card_w - CARD_PAD_PX * 2.0;
        let pic_h = (inner_w * ASPECT).round();
        let (seen, watch) =
            crate::window_pictures::in_view(("dock-preview-well", card.id).into(), window, cx);
        let shot = seen
            .then(|| crate::window_pictures::picture("dock-preview", card.id, inner_w, window, cx))
            .flatten();
        let accent = super::super::panel_fx::readable(palette.primary, palette);
        let (hover, press) = (
            palette.on_surface.with_alpha(HOVER_ALPHA),
            palette.on_surface.with_alpha(PRESS_ALPHA),
        );
        let win_id = card.id;
        let minimized = card.minimized;
        let r = crate::style::radius(CARD_RADIUS_PX);
        let pic_r = crate::style::radius(CARD_RADIUS_PX - CARD_PAD_PX * 0.5);

        let header = div()
            .h(px(TITLE_H_PX))
            .row()
            .items_center()
            .gap(px(TITLE_GAP_PX))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_start()
                    .text_size(px(text::BODY_S))
                    .when(card.activated, |el| el.font_weight(FontWeight::MEDIUM))
                    .text_color(palette.on_surface.hsla())
                    .child(crate::bidi::paragraph(card.caption.clone())),
            )
            .child(icon_button(
                ("dock-preview-close", win_id),
                "close",
                CLOSE_PX,
                palette.on_surface_variant,
                None,
                move |_, cx| {
                    cx.stop_propagation();
                    crate::windows::close(win_id, cx);
                },
            ));

        let well = div()
            .relative()
            .child(watch)
            .w(px(inner_w))
            .h(px(pic_h))
            .rounded(px(pic_r))
            .overflow_hidden()
            .bg(palette.on_surface.with_alpha(WELL_ALPHA).hsla())
            .flex()
            .items_center()
            .justify_center();
        let well = match shot {
            Some(image) => well.child(
                img(ImageSource::Render(image))
                    .size_full()
                    .rounded(px(pic_r))
                    .object_fit(ObjectFit::Contain),
            ),
            None => well.child(super::super::workspaces::app_icon(
                &card.app_id,
                FALLBACK_ICON_PX,
                palette.on_surface_variant,
                mono,
                palette,
            )),
        };

        div()
            .id(("dock-preview-card", win_id))
            .flex_none()
            .w(px(card_w))
            .p(px(CARD_PAD_PX))
            .rounded(px(r))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(TITLE_GAP_PX))
            .when(card.activated, |el| {
                el.bg(accent.with_alpha(FOCUSED_ALPHA).hsla())
            })
            .when(!card.activated, |el| {
                el.hover(move |s| s.bg(hover.hsla()))
                    .active(move |s| s.bg(press.hsla()))
            })
            .on_click(move |_, window, cx| activate_window(win_id, minimized, window, cx))
            .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
                crate::windows::close(win_id, cx);
            })
            .child(header)
            .child(well)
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
        let (cw, _) = card_size(&dock_cfg);
        let opacity = self.sheet.step(false, window, cx).clamp(0.0, 1.0);

        let row = div()
            .id("dock-preview-row")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .row()
            .gap(px(GAP_PX))
            .children(
                self.cards
                    .iter()
                    .map(|c| Self::render_card(c, cw, mono, &palette, window, cx)),
            );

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
            })
            .child(row);
        let panel = crate::components::materials::dress(
            panel,
            &material,
            ph,
            radius,
            &palette,
            scale,
            Some(window.window_handle()),
            cx,
        );

        div()
            .id("dock-preview-backdrop")
            .track_focus(&self.focus)
            .size_full()
            .on_hover(|inside: &bool, _, cx| {
                if !*inside {
                    cx.default_global::<State>().pointer_inside = false;
                    schedule_close(cx);
                }
            })
            .on_mouse_down(MouseButton::Left, |_, window, cx| close_here(window, cx))
            .on_mouse_down(MouseButton::Right, |_, window, cx| close_here(window, cx))
            .on_key_down(|e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    close_here(window, cx);
                }
            })
            .child(panel)
            .into_any_element()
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
