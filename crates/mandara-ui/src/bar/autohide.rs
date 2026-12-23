//! Bar auto-hide (`[bar.auto_hide]`) and per-output bar visibility
//! (`[displays.surfaces.bar]`, with the legacy `bar.monitors` honoured).
//!
//! The bar slides off its edge on a spring (the shell surface itself never
//! moves, per the Caelestia input-masking law); while hidden only a thin
//! reveal strip along that edge stays in the input region. Touching it
//! slides the bar back; leaving the bar for `delay_ms` hides it again.
//! An open panel or sidebar always keeps the bar out.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, div, px,
};
use mandara_config::desktop::AutoHideMode;
use mandara_config::{BarPosition, ShellConfig};
use mandara_core::{InputMaskRegistry, SpringConfig, SpringValue};

use crate::hub::Hub;

/// Reveal / hide spring (a touch softer than chip hovers).
const REVEAL_SPRING: SpringConfig = SpringConfig::new(320.0, 30.0, 1.0);
/// How long the bar peeks out after a workspace / tag switch.
const WORKSPACE_PEEK: Duration = Duration::from_millis(1200);
/// Shown fraction below which the reveal strip is offered.
const STRIP_BELOW: f32 = 0.5;
/// Extra travel past the band so shadows / flares leave the screen too, px.
const HIDE_OVERSHOOT_PX: f32 = 2.0;
/// Element id of the reveal strip and of the hover band.
const STRIP_ID: &str = "bar-reveal-strip";
const BAND_ID: &str = "bar-hover-band";

/// `bar hide` / `bar show`: the bar was put away by command until shown
/// again (not saved; a restart brings it back). It hides like auto-hide
/// "Always": touching its edge still peeks it out.
static HIDDEN_BY_COMMAND: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The windows whose bar is slid away right now (auto-hide or `bar
    /// hide`; a handful at most, one per output). Live bar chips there skip
    /// their faster ticks until the bar comes back.
    static SLID_AWAY: std::cell::RefCell<Vec<gpui::WindowId>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Bar chip views whose own bar is slid away. A chip is cached, so the
    /// shell marks it and notifies it when that bar hides or comes back.
    static CHIP_AWAY: std::cell::RefCell<Vec<gpui::EntityId>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Records whether the bar in `window` is slid away (the shell, on every
/// render of that bar).
pub fn note_slid_away(window: gpui::WindowId, away: bool) {
    SLID_AWAY.with(|s| {
        let mut s = s.borrow_mut();
        match (s.iter().position(|w| *w == window), away) {
            (None, true) => s.push(window),
            (Some(i), false) => {
                s.swap_remove(i);
            }
            _ => {}
        }
    });
}

/// Whether the bar in `window` is slid away (a chip drawn there is off
/// screen).
pub fn slid_away(window: gpui::WindowId) -> bool {
    SLID_AWAY.with(|s| s.borrow().contains(&window))
}

/// Records whether the bar holding chip view `view` is slid away.
pub fn note_chip_away(view: gpui::EntityId, away: bool) {
    CHIP_AWAY.with(|s| {
        let mut s = s.borrow_mut();
        match (s.iter().position(|id| *id == view), away) {
            (None, true) => s.push(view),
            (Some(i), false) => {
                s.swap_remove(i);
            }
            _ => {}
        }
    });
}

/// Whether the bar holding chip view `view` is slid away.
pub fn chip_away(view: gpui::EntityId) -> bool {
    CHIP_AWAY.with(|s| s.borrow().contains(&view))
}

/// Whether `bar hide` put the bar away.
pub fn hidden_by_command() -> bool {
    HIDDEN_BY_COMMAND.load(Ordering::Relaxed)
}

/// Puts the bar away (`true`) or brings it back; the caller notifies the
/// shell state so every bar and exclusion strip re-evaluates.
pub fn set_hidden_by_command(hidden: bool) {
    HIDDEN_BY_COMMAND.store(hidden, Ordering::Relaxed);
}

/// Whether the bar is shown on output `monitor` at all.
pub fn bar_on_monitor(cfg: &ShellConfig, monitor: &str) -> bool {
    cfg.bar_on_output(monitor)
}

/// Whether the bar should reserve its exclusive zone on `monitor`: always
/// for "never hide" and "hide for fullscreen" (fullscreen windows ignore
/// zones anyway); never when it floats over windows.
pub fn reserves_space(cfg: &ShellConfig, monitor: &str) -> bool {
    bar_on_monitor(cfg, monitor)
        && matches!(mode(cfg), AutoHideMode::Never | AutoHideMode::Fullscreen)
}

/// The auto-hide mode in effect: a side bar always stays (its reveal strip
/// would sit on the edge windows scroll and drag against).
pub fn mode(cfg: &ShellConfig) -> AutoHideMode {
    mode_with(cfg, hidden_by_command())
}

/// [`mode`] with the `bar hide` state given: a bar put away by command
/// hides like "Always" (and frees its space) until shown again.
pub fn mode_with(cfg: &ShellConfig, hidden: bool) -> AutoHideMode {
    if cfg.bar().position.is_vertical() {
        AutoHideMode::Never
    } else if hidden {
        AutoHideMode::Always
    } else {
        cfg.bar().auto_hide.mode
    }
}

/// The auto-hide mode in effect for `bar` (an extra bar's own settings): a
/// side (vertical) bar always stays, and `bar hide` hides any bar like
/// "Always".
pub fn mode_for(bar: &mandara_config::BarConfig, hidden: bool) -> AutoHideMode {
    if bar.position.is_vertical() {
        AutoHideMode::Never
    } else if hidden {
        AutoHideMode::Always
    } else {
        bar.auto_hide.mode
    }
}

/// Whether `bar` reserves its exclusive zone right now (ignoring the
/// pointer): "never hide" and "hide for fullscreen" do, the others float
/// over windows.
pub fn reserves(bar: &mandara_config::BarConfig) -> bool {
    matches!(
        mode_for(bar, hidden_by_command()),
        AutoHideMode::Never | AutoHideMode::Fullscreen
    )
}

/// `(any window covers the workspace, a fullscreen window is shown)` on
/// `monitor`'s active workspace / tags.
pub fn coverage(hub: &Hub, monitor: &str) -> (bool, bool) {
    let navigation = hub.navigation.get(monitor);
    let mut covered = false;
    let mut fullscreen = false;
    for c in hub
        .clients
        .iter()
        .filter(|c| c.monitor == monitor && !c.minimized)
    {
        let named_active = navigation.is_some_and(|n| {
            n.active_ids()
                .any(mandara_compositor::is_unnumbered)
        });
        let visible = c.special_shown
            || navigation.is_some_and(|n| n.contains_active(&c.tags))
            || (c.fullscreen && c.tags.is_empty() && !named_active && !c.on_special);
        if !visible {
            continue;
        }
        covered |= c.fullscreen || !c.floating;
        fullscreen |= c.fullscreen;
    }
    (covered, fullscreen)
}

/// Whether the bar should currently be hidden (ignoring the pointer).
pub fn wants_hidden(mode: AutoHideMode, covered: bool, fullscreen: bool) -> bool {
    match mode {
        AutoHideMode::Never => false,
        AutoHideMode::Always => true,
        AutoHideMode::Overlap => covered,
        AutoHideMode::Fullscreen => fullscreen,
    }
}

pub struct AutoHide {
    /// 1 = fully shown, 0 = fully hidden.
    shown: SpringValue<f32>,
    /// The pointer is on the bar (or its reveal strip).
    hovering: bool,
    /// Pending hide after the pointer left.
    hide_task: Option<Task<()>>,
    /// Hold the bar out until then (workspace switch peek).
    peek_until: Option<Instant>,
    last_active: Option<Vec<u32>>,
    covered: bool,
    fullscreen: bool,
}

impl AutoHide {
    /// Starts tracking window coverage for `monitor`; `get` reaches this
    /// state inside the host view.
    pub fn new<V: 'static>(
        monitor: String,
        get: fn(&mut V) -> &mut AutoHide,
        cx: &mut Context<V>,
    ) -> Self {
        let hub = crate::hub::hub(cx);
        cx.observe(&hub, move |this: &mut V, hub, cx| {
            let (covered, fullscreen) = coverage(hub.read(cx), &monitor);
            let active = hub
                .read(cx)
                .navigation
                .get(&monitor)
                .map(|n| n.active_ids().collect::<Vec<_>>());
            let state = get(this);
            let mut changed = (covered, fullscreen) != (state.covered, state.fullscreen);
            state.covered = covered;
            state.fullscreen = fullscreen;
            if active != state.last_active {
                if state.last_active.is_some() {
                    let cfg = crate::state::config(cx).read(cx).get();
                    // Any bar on this config may opt into the peek — the
                    // primary tracks the deadline so extras can copy it.
                    let any = cfg
                        .bars
                        .in_order()
                        .any(|(_, bar)| bar.auto_hide.reveal_on_workspace_switch);
                    if any {
                        state.peek_until = Some(Instant::now() + WORKSPACE_PEEK);
                        // Re-render once the peek is over.
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(WORKSPACE_PEEK).await;
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                        changed = true;
                    }
                }
                state.last_active = active;
            }
            if changed {
                cx.notify();
            }
        })
        .detach();
        Self {
            shown: SpringValue::new(1.0, REVEAL_SPRING),
            hovering: false,
            hide_task: None,
            peek_until: None,
            last_active: None,
            covered: false,
            fullscreen: false,
        }
    }

    /// Sets the spring target for this frame.
    pub fn update(&mut self, cfg: &ShellConfig, monitor: &str, keep_out: bool) {
        let shown = if !bar_on_monitor(cfg, monitor) {
            false
        } else {
            // Only the primary bar's own setting reveals it; extras copy the
            // shared deadline when they opt in.
            let peeking = self.peek_until.is_some_and(|t| Instant::now() < t)
                && cfg.bar().auto_hide.reveal_on_workspace_switch;
            keep_out
                || self.hovering
                || peeking
                || !wants_hidden(mode(cfg), self.covered, self.fullscreen)
        };
        self.shown.set_target(if shown { 1.0 } else { 0.0 });
        if cfg
            .motion
            .reduced(mandara_core::spring::system_reduced_motion())
        {
            self.shown.snap_to_target();
        }
    }

    /// An extra bar's auto-hide state: the same springs, without a hub
    /// observer of its own (the shell copies the primary bar's coverage on
    /// the same output every frame).
    pub fn for_extra() -> Self {
        Self {
            shown: SpringValue::new(1.0, REVEAL_SPRING),
            hovering: false,
            hide_task: None,
            peek_until: None,
            last_active: None,
            covered: false,
            fullscreen: false,
        }
    }

    /// The coverage last seen on this output.
    pub fn coverage(&self) -> (bool, bool) {
        (self.covered, self.fullscreen)
    }

    /// Copies the output's coverage (taken from the primary bar's state).
    pub fn sync_coverage(&mut self, covered: bool, fullscreen: bool) {
        self.covered = covered;
        self.fullscreen = fullscreen;
    }

    /// The workspace-switch peek deadline, when one is armed.
    pub fn peek_until(&self) -> Option<Instant> {
        self.peek_until
    }

    /// Whether this bar itself should honour a workspace peek.
    pub fn wants_workspace_peek(bar: &mandara_config::BarConfig) -> bool {
        bar.auto_hide.reveal_on_workspace_switch
    }

    /// Sets the spring target for an extra bar from its own `[auto_hide]`.
    pub fn update_extra(
        &mut self,
        cfg: &ShellConfig,
        bar: &mandara_config::BarConfig,
        keep_out: bool,
    ) {
        let mode = mode_for(bar, hidden_by_command());
        // Honour a stored deadline only while this bar still opts in — an
        // opt-out mid-peek must hide immediately, not wait out the old timer.
        let peeking = self.peek_until.is_some_and(|t| Instant::now() < t)
            && Self::wants_workspace_peek(bar);
        let shown = keep_out
            || self.hovering
            || peeking
            || !wants_hidden(mode, self.covered, self.fullscreen);
        self.shown.set_target(if shown { 1.0 } else { 0.0 });
        if cfg
            .motion
            .reduced(mandara_core::spring::system_reduced_motion())
        {
            self.shown.snap_to_target();
        }
    }

    /// Arms a workspace-switch peek until `until` (shared with the primary).
    pub fn set_peek_until(&mut self, until: Instant) {
        self.peek_until = Some(until);
    }

    /// How far the bar is hidden (0 shown, 1 hidden).
    pub fn hidden_fraction(&self) -> f32 {
        1.0 - self.shown.value().clamp(0.0, 1.0)
    }

    /// Whether the pointer is on this bar (or its reveal strip).
    pub fn hovering(&self) -> bool {
        self.hovering
    }

    /// Sets the pointer state directly (an extra bar's layers schedule
    /// their own hide timer).
    pub fn set_hovering(&mut self, hovering: bool) {
        self.hovering = hovering;
    }

    /// Vertical shift of a bar on `position` for a band `band_h` px tall.
    pub fn shift_for(&self, position: BarPosition, band_h: f32) -> f32 {
        let travel = (band_h + HIDE_OVERSHOOT_PX) * self.hidden_fraction();
        if position == BarPosition::Bottom {
            travel
        } else {
            -travel
        }
    }

    /// How far a bar on `position` slides off its edge to hide: its depth
    /// `depth` plus the overshoot, in screen px.
    pub fn travel(&self, position: BarPosition, depth: f32) -> (f32, f32) {
        let d = (depth + HIDE_OVERSHOOT_PX) * self.hidden_fraction();
        match position {
            BarPosition::Top => (0.0, -d),
            BarPosition::Bottom => (0.0, d),
            BarPosition::Left => (-d, 0.0),
            BarPosition::Right => (d, 0.0),
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.shown.step(dt)
    }

    /// Vertical shift of every bar piece for a band `band_h` px tall.
    pub fn shift(&self, cfg: &ShellConfig, band_h: f32) -> f32 {
        self.shift_for(cfg.bar().position, band_h)
    }

    /// The bar is (mostly) off-screen.
    pub fn is_hidden(&self) -> bool {
        self.shown.value() < STRIP_BELOW
    }

    fn set_hover<V: 'static>(
        &mut self,
        hovered: bool,
        delay: Duration,
        get: fn(&mut V) -> &mut AutoHide,
        cx: &mut Context<V>,
    ) {
        if hovered {
            self.hovering = true;
            self.hide_task = None;
            cx.notify();
            return;
        }
        self.hide_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let state = get(this);
                state.hovering = false;
                state.hide_task = None;
                cx.notify();
            });
        }));
    }

    /// The reveal strip while hidden, or a non-blocking hover band over the
    /// bar while shown (so leaving the bar starts the hide timer).
    pub fn elements<V: 'static>(
        &self,
        cfg: &ShellConfig,
        monitor: &str,
        surface: (f32, f32),
        band: (f32, f32),
        strip_px: f32,
        mask: &InputMaskRegistry,
        get: fn(&mut V) -> &mut AutoHide,
        cx: &mut Context<V>,
    ) -> Option<AnyElement> {
        if mode(cfg) == AutoHideMode::Never || !bar_on_monitor(cfg, monitor) {
            return None;
        }
        let delay = Duration::from_millis(cfg.bar().auto_hide.delay_ms);
        let bottom = cfg.bar().position == BarPosition::Bottom;
        // Entering counts only on real pointer motion: GPUI keeps the last
        // pointer position after it left the surface, so a hover computed
        // from it when the strip / band appears would be stale (the bar
        // would reveal itself or never hide).
        let left =
            move |this: &mut V, hovered: &bool, _: &mut gpui::Window, cx: &mut Context<V>| {
                if !*hovered {
                    get(this).set_hover(false, delay, get, cx);
                }
            };
        let moved = move |this: &mut V,
                          _: &gpui::MouseMoveEvent,
                          _: &mut gpui::Window,
                          cx: &mut Context<V>| {
            if !get(this).hovering || get(this).hide_task.is_some() {
                get(this).set_hover(true, delay, get, cx);
            }
        };
        if self.is_hidden() {
            Some(
                div()
                    .id(STRIP_ID)
                    .absolute()
                    .left_0()
                    .top(px(if bottom { surface.1 - strip_px } else { 0.0 }))
                    .w(px(surface.0))
                    .h(px(strip_px))
                    .on_mouse_move(cx.listener(moved))
                    .on_hover(cx.listener(left))
                    .child(mask.region())
                    .into_any_element(),
            )
        } else {
            // Tracks the pointer over the bar band without joining the
            // input region (the bar's own pieces already do).
            Some(
                div()
                    .id(BAND_ID)
                    .absolute()
                    .left_0()
                    .top(px(band.0))
                    .w(px(surface.0))
                    .h(px(band.1))
                    .on_mouse_move(cx.listener(moved))
                    .on_hover(cx.listener(left))
                    .into_any_element(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_workspaces_count_for_coverage_and_the_switcher() {
        use mandara_compositor::{
            ClientInfo, NavigationModel, UNNUMBERED_ID_BASE, WorkspaceStatus,
        };
        let mut hub = Hub::default();
        hub.navigation.insert(
            "DP-1".into(),
            NavigationModel::Workspaces {
                workspaces: vec![WorkspaceStatus {
                    id: UNNUMBERED_ID_BASE,
                    name: "web".into(),
                    active: true,
                    occupied: true,
                    urgent: false,
                    layout: String::new(),
                }],
            },
        );
        hub.clients.push(ClientInfo {
            monitor: "DP-1".into(),
            tags: vec![UNNUMBERED_ID_BASE],
            fullscreen: true,
            ..Default::default()
        });
        assert_eq!(coverage(&hub, "DP-1"), (true, true));
        assert!(crate::switcher::client_visible(&hub.clients[0], &hub));
        hub.clients[0].minimized = true;
        assert_eq!(coverage(&hub, "DP-1"), (false, false));
        assert!(
            crate::switcher::client_visible(&hub.clients[0], &hub),
            "a minimized window remains reachable"
        );
        hub.clients[0].minimized = false;
        hub.clients[0].tags = vec![UNNUMBERED_ID_BASE + 1];
        assert_eq!(coverage(&hub, "DP-1"), (false, false));
        assert!(!crate::switcher::client_visible(&hub.clients[0], &hub));
        hub.clients[0].tags.clear();
        hub.clients[0].on_special = true;
        hub.clients[0].special_shown = true;
        hub.clients[0].fullscreen = true;
        assert_eq!(coverage(&hub, "DP-1"), (true, true));
        hub.clients[0].special_shown = false;
        assert_eq!(coverage(&hub, "DP-1"), (false, false));
    }

    #[test]
    fn slid_away_bars_are_tracked_per_window() {
        let (a, b) = (gpui::WindowId::from(7u64), gpui::WindowId::from(8u64));
        note_slid_away(a, true);
        note_slid_away(a, true);
        assert!(slid_away(a) && !slid_away(b));
        note_slid_away(b, true);
        note_slid_away(a, false);
        assert!(!slid_away(a) && slid_away(b));
        note_slid_away(b, false);
        SLID_AWAY.with(|s| assert!(s.borrow().is_empty(), "nothing kept once every bar is back"));
    }

    #[test]
    fn chip_away_follows_the_bar_that_holds_the_chip() {
        let (a, b) = (gpui::EntityId::from(3u64), gpui::EntityId::from(4u64));
        note_chip_away(a, true);
        note_chip_away(a, true);
        assert!(chip_away(a) && !chip_away(b));
        note_chip_away(b, true);
        note_chip_away(a, false);
        assert!(!chip_away(a) && chip_away(b));
        note_chip_away(b, false);
        CHIP_AWAY.with(|s| assert!(s.borrow().is_empty(), "nothing kept once every chip is back"));
    }

    #[test]
    fn each_bar_reserves_by_its_own_auto_hide() {
        let mut bar = mandara_config::BarConfig::default();
        bar.auto_hide.mode = AutoHideMode::Always;
        assert!(!reserves(&bar), "an always-hidden bar floats over windows");
        assert_eq!(mode_for(&bar, false), AutoHideMode::Always);
        bar.auto_hide.mode = AutoHideMode::Fullscreen;
        assert!(reserves(&bar));
        // A side bar always stays, whatever it asks for.
        bar.position = BarPosition::Left;
        bar.auto_hide.mode = AutoHideMode::Always;
        assert!(reserves(&bar) && mode_for(&bar, false) == AutoHideMode::Never);
    }

    #[test]
    fn modes_decide_visibility() {
        assert!(!wants_hidden(AutoHideMode::Never, true, true));
        assert!(wants_hidden(AutoHideMode::Always, false, false));
        assert!(
            wants_hidden(AutoHideMode::Overlap, true, false)
                && !wants_hidden(AutoHideMode::Overlap, false, false)
        );
        assert!(
            wants_hidden(AutoHideMode::Fullscreen, true, true)
                && !wants_hidden(AutoHideMode::Fullscreen, true, false)
        );
    }

    #[test]
    fn hiding_by_command_frees_the_space_except_beside_a_side_bar() {
        let mut cfg = ShellConfig::default();
        assert_eq!(mode_with(&cfg, true), AutoHideMode::Always);
        assert_eq!(mode_with(&cfg, false), AutoHideMode::Never);
        cfg.bar_mut().auto_hide.mode = AutoHideMode::Fullscreen;
        assert_eq!(
            mode_with(&cfg, true),
            AutoHideMode::Always,
            "the command wins over the configured mode"
        );
        cfg.bar_mut().position = BarPosition::Left;
        assert_eq!(
            mode_with(&cfg, true),
            AutoHideMode::Never,
            "a side bar always stays"
        );
    }

    #[test]
    fn an_extra_bar_stops_peeking_when_it_opts_out() {
        let mut state = AutoHide::for_extra();
        state.set_peek_until(Instant::now() + Duration::from_secs(30));
        let mut bar = mandara_config::BarConfig::default();
        bar.auto_hide.mode = AutoHideMode::Always;
        bar.auto_hide.reveal_on_workspace_switch = true;
        let cfg = ShellConfig::default();
        state.update_extra(&cfg, &bar, false);
        assert!(
            (state.shown.value() - 1.0).abs() < 0.01,
            "opted-in peek keeps it shown"
        );
        bar.auto_hide.reveal_on_workspace_switch = false;
        state.update_extra(&cfg, &bar, false);
        assert!(
            state.shown.target() < 0.5,
            "opt-out hides immediately despite the stored deadline"
        );
    }

    #[test]
    fn space_is_reserved_only_when_the_bar_stays() {
        let mut cfg = ShellConfig::default();
        assert!(reserves_space(&cfg, "DP-1"));
        cfg.bar_mut().auto_hide.mode = AutoHideMode::Fullscreen;
        assert!(reserves_space(&cfg, "DP-1"));
        cfg.bar_mut().auto_hide.mode = AutoHideMode::Overlap;
        assert!(!reserves_space(&cfg, "DP-1"));
        cfg.bar_mut().auto_hide.mode = AutoHideMode::Never;
        cfg.bar_mut().monitors = " eDP-1, HDMI-A-1".into();
        assert!(!reserves_space(&cfg, "DP-1") && reserves_space(&cfg, "eDP-1"));
        // The Displays page's assignment replaces the old list.
        cfg.bar_mut().monitors.clear();
        cfg.displays.surfaces.bar = mandara_config::outputs::ScreenSet {
            show_on: mandara_config::outputs::ScreenChoice::Selected,
            outputs: vec!["DP-1".into()],
        };
        assert!(reserves_space(&cfg, "DP-1") && !reserves_space(&cfg, "eDP-1"));
    }
}
