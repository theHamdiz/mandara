//! Hover panels (`[hover_panels.<id>]`) on the shell surface: a thin trigger
//! at an edge or corner and a panel that slides or fades in. Widgets are the
//! plugins' sidebar cards, built when a panel opens and dropped once it has
//! closed, so a closed panel costs nothing.
//!
//! An open panel closes `close_delay_ms` after the pointer leaves it, unless
//! it is held (`keep_open`, or clicked with `click_to_pin`); a held panel
//! closes on Esc (once it has keyboard focus) or a click outside.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyView, App, Context, FontWeight, Global, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Task, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use mandara_config::ShellConfig;
use mandara_config::hover_panels::{
    CLOCK_WIDGET, HoverPanel, MAX_PANELS, PanelEdge, PanelLook, PanelPreset, add_preset,
};
use mandara_core::{InputMaskRegistry, SpringConfig, SpringValue, ToGpui as _};
use mandara_plugins::{ArgKind, ArgSpec, CardRelease, CommandSpec, PanelCx, PluginRegistry};
use mandara_theme::MandaraPalette;
use serde_json::json;

use crate::kit::text;

/// How far an overlay rises while it fades in: a motion cue, not a layout size.
const OVERLAY_RISE_PX: f32 = 16.0;
/// The clock widget's time, as a multiple of the headline size.
const CLOCK_SCALE: f32 = 2.5;
/// Below this a closing panel is invisible and can be dropped.
const HIDDEN: f32 = 0.002;
/// How often an open clock redraws: the finest unit a time format shows.
const CLOCK_TICK: Duration = Duration::from_secs(1);

/// A rectangle of the shell surface: x, y, width, height.
pub type Area = (f32, f32, f32, f32);

struct PanelState {
    progress: SpringValue<f32>,
    open: bool,
    pinned: bool,
    on_trigger: bool,
    on_panel: bool,
    /// The pending open or close; replacing it cancels the other.
    timer: Option<Task<()>>,
    /// Cards by plugin id.
    cards: Vec<(String, AnyView)>,
    built: bool,
    /// Redraws the clock while the panel is open.
    tick: Option<Task<()>>,
    /// Last drawn height, the slide distance of top and bottom drawers.
    height: Rc<Cell<f32>>,
}

impl PanelState {
    fn new() -> Self {
        Self {
            progress: SpringValue::new(0.0, SpringConfig::SNAPPY),
            open: false,
            pinned: false,
            on_trigger: false,
            on_panel: false,
            timer: None,
            cards: Vec::new(),
            built: false,
            tick: None,
            height: Rc::default(),
        }
    }

    fn set_open(&mut self, open: bool) {
        self.open = open;
        if open {
            self.progress.set_target(1.0);
        } else {
            self.pinned = false;
            self.progress.set_exit_target(0.0);
        }
    }
}

/// Panels open on any display, so card resources are not released under one.
#[derive(Default)]
struct OpenPanels(HashMap<String, usize>);
impl Global for OpenPanels {}

/// Whether a hover panel is open on `output`: its cards are on screen.
pub fn open_on(output: &str, cx: &App) -> bool {
    cx.try_global::<OpenPanels>()
        .is_some_and(|open| open.0.get(output).is_some_and(|n| *n > 0))
}

/// Asks a display's shell surface to show a panel (a bar widget did).
#[derive(Default)]
struct Requests(Vec<(String, String, bool)>);
impl Global for Requests {}

/// A click (`by_hover` false) toggles panel `id` and holds it open; a
/// resting pointer only opens it.
pub fn request(monitor: &str, id: &str, by_hover: bool, cx: &mut App) {
    cx.default_global::<Requests>()
        .0
        .push((monitor.to_string(), id.to_string(), by_hover));
    crate::state::shell(cx).update(cx, |_, cx| cx.notify());
}

pub fn any_open(cx: &App) -> bool {
    cx.try_global::<OpenPanels>()
        .is_some_and(|open| open.0.values().any(|n| *n > 0))
}

/// The hover panels of one display's shell surface.
pub struct HoverPanels {
    monitor: String,
    panels: HashMap<String, PanelState>,
}

impl HoverPanels {
    pub fn new(monitor: String) -> Self {
        Self {
            monitor,
            panels: HashMap::new(),
        }
    }

    /// Whether a panel is open, so clicks outside must be caught.
    pub fn is_open(&self) -> bool {
        self.panels.values().any(|p| p.open)
    }

    /// Closes every panel (Esc, a click outside).
    pub fn close_all(&mut self, cx: &mut App) {
        for panel in self.panels.values_mut() {
            panel.timer = None;
            panel.on_panel = false;
            panel.on_trigger = false;
            panel.set_open(false);
        }
        self.publish(cx);
    }

    fn publish(&self, cx: &mut App) {
        let count = self.panels.values().filter(|p| p.open).count();
        cx.default_global::<OpenPanels>()
            .0
            .insert(self.monitor.clone(), count);
    }

    fn fullscreen(&self, cx: &App) -> bool {
        crate::bar::autohide::coverage(crate::hub::hub(cx).read(cx), &self.monitor).1
    }

    /// The pointer entered or left a panel's trigger or body.
    fn hover<V: 'static>(
        &mut self,
        id: &str,
        on_panel: bool,
        hovered: bool,
        get: fn(&mut V) -> &mut HoverPanels,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let fullscreen = self.fullscreen(cx);
        let cfg = crate::state::config(cx).read(cx).snapshot();
        let Some(panel) = cfg.hover_panels.get(id).map(HoverPanel::sanitized) else {
            return;
        };
        let Some(state) = self.panels.get_mut(id) else {
            return;
        };
        let flag = if on_panel {
            &mut state.on_panel
        } else {
            &mut state.on_trigger
        };
        // Pointer motion repeats this; only a change restarts a timer.
        if *flag == hovered {
            return;
        }
        *flag = hovered;
        let inside = state.on_panel || state.on_trigger;
        let held = panel.keep_open || state.pinned;
        let (open, delay) = match (state.open, inside) {
            (false, true) if !fullscreen => (true, panel.open_delay_ms),
            (true, false) if !held => (false, panel.close_delay_ms),
            _ => {
                state.timer = None;
                return;
            }
        };
        let id = id.to_string();
        state.timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                let panels = get(view);
                if let Some(state) = panels.panels.get_mut(&id) {
                    // No hover-out arrives when the pointer leaves the surface.
                    if open && !window.is_window_hovered() {
                        state.on_trigger = false;
                        return;
                    }
                    state.set_open(open);
                    panels.publish(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn pin<V: 'static>(&mut self, id: &str, cx: &mut Context<V>) {
        if let Some(state) = self.panels.get_mut(id)
            && state.open
        {
            state.pinned = true;
            state.timer = None;
            cx.notify();
        }
    }

    /// Builds the cards of a panel that just opened.
    fn build(&mut self, id: &str, panel: &HoverPanel, window: &mut Window, cx: &mut App) {
        let base = PanelCx::for_monitor(&self.monitor);
        let plugins = crate::state::config(cx).read(cx).snapshot();
        let mut cards = Vec::new();
        for plugin in panel.widgets.iter().filter(|w| *w != CLOCK_WIDGET) {
            let registry = cx.global::<PluginRegistry>();
            if !registry.is_enabled(plugin, &plugins.plugins) {
                continue;
            }
            let Some(build) = registry.get(plugin).map(|f| f.build.clone()) else {
                continue;
            };
            let card_cx = base.for_card();
            let card = mandara_plugins::guard(&format!("plugin `{plugin}` startup"), || {
                build(window, cx, card_cx)
            })
            .and_then(|instance| instance.sidebar);
            cards.extend(card.map(|view| (plugin.clone(), view)));
        }
        if let Some(state) = self.panels.get_mut(id) {
            state.cards = cards;
            state.built = true;
        }
    }

    /// Drops the views of a closed panel, then what its cards keep outside them.
    fn release(panel: &HoverPanel, state: &mut PanelState, cx: &mut App) {
        state.cards.clear();
        state.built = false;
        state.tick = None;
        let ids = panel.widgets.clone();
        cx.defer(move |cx| {
            if crate::state::shell(cx).read(cx).sidebar_visible() || any_open(cx) {
                return;
            }
            let hooks: Vec<_> = {
                let registry = cx.global::<PluginRegistry>();
                ids.iter()
                    .filter_map(|id| match registry.get(id)?.card.as_ref()? {
                        CardRelease::Shared(release) => Some(release.clone()),
                        CardRelease::Views => None,
                    })
                    .collect()
            };
            for hook in hooks {
                hook(cx);
            }
            mandara_services::memory::request_trim();
        });
    }

    /// Triggers and panels for this surface. `screen` is the whole surface's
    /// size, `area` the part panels may cover (beside the bar).
    #[allow(clippy::too_many_arguments)]
    pub fn elements<V: 'static>(
        &mut self,
        cfg: &ShellConfig,
        screen: (f32, f32),
        area: Area,
        dt: f32,
        mask: &InputMaskRegistry,
        palette: &MandaraPalette,
        get: fn(&mut V) -> &mut HoverPanels,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Vec<AnyElement> {
        // Forget panels removed or switched off in the config.
        self.panels
            .retain(|id, _| cfg.hover_panels.get(id).is_some_and(|p| p.enabled));
        let mut asked = HashMap::new();
        cx.default_global::<Requests>()
            .0
            .retain(|(monitor, id, by_hover)| {
                let mine = *monitor == self.monitor;
                if mine {
                    asked.insert(id.clone(), *by_hover);
                }
                !mine
            });
        let mut triggers = Vec::new();
        let mut bodies = Vec::new();
        let enabled = cfg.hover_panels.iter().filter(|(_, p)| p.enabled);
        for (index, (id, panel)) in enabled.take(MAX_PANELS).enumerate() {
            let panel = panel.sanitized();
            let edge = panel.edge.mirrored(crate::bidi::rtl());
            self.panels
                .entry(id.clone())
                .or_insert_with(PanelState::new);
            triggers.push(Self::trigger(
                index, id, &panel, edge, screen, mask, get, cx,
            ));

            let Some(state) = self.panels.get_mut(id) else {
                continue;
            };
            if let Some(by_hover) = asked.remove(id) {
                state.timer = None;
                if by_hover {
                    state.set_open(true);
                } else if state.open {
                    state.set_open(false);
                } else {
                    state.set_open(true);
                    state.pinned = true;
                }
                window.request_animation_frame();
            }
            if state.progress.step(dt) {
                window.request_animation_frame();
            }
            if !state.open && state.progress.value() <= HIDDEN {
                if state.built {
                    Self::release(&panel, state, cx);
                }
                continue;
            }
            let has_clock = panel.widgets.iter().any(|w| w == CLOCK_WIDGET);
            if !state.open {
                state.tick = None;
            } else if has_clock && state.tick.is_none() {
                state.tick = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(CLOCK_TICK).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            }
            if state.open && !state.built {
                self.build(id, &panel, window, cx);
            }
            if let Some(state) = self.panels.get(id) {
                bodies.push(Self::body(
                    index, id, &panel, edge, area, state, mask, palette, get, cx,
                ));
            }
        }
        self.publish(cx);
        // Panels above every trigger, so an open one keeps its pointer.
        triggers.extend(bodies);
        triggers
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger<V: 'static>(
        index: usize,
        id: &str,
        panel: &HoverPanel,
        edge: PanelEdge,
        (sw, sh): (f32, f32),
        mask: &InputMaskRegistry,
        get: fn(&mut V) -> &mut HoverPanels,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let (h, v) = edge.sides();
        let depth = panel.trigger;
        let width = match (h, v) {
            (0, _) => sw * panel.trigger_length,
            _ => depth,
        };
        let height = match (h, v) {
            (_, 0) => sh * panel.trigger_length,
            _ => depth,
        };
        let along = |side: i8, full: f32, len: f32| match side {
            -1 => 0.0,
            0 => (full - len) / 2.0,
            _ => full - len,
        };
        let (on_hover_id, on_move_id) = (id.to_string(), id.to_string());
        div()
            .id(("hover-panel-trigger", index))
            .absolute()
            .left(px(along(h, sw, width)))
            .top(px(along(v, sh, height)))
            .w(px(width))
            .h(px(height))
            .on_hover(
                cx.listener(move |view: &mut V, hovered: &bool, window, cx| {
                    // GPUI re-tests hover on repaint against a stale position
                    // once the pointer has left the surface.
                    if *hovered && !window.is_window_hovered() {
                        return;
                    }
                    get(view).hover(&on_hover_id, false, *hovered, get, window, cx);
                }),
            )
            // The arrival a stale hover state can miss.
            .on_mouse_move(cx.listener(
                move |view: &mut V, e: &gpui::MouseMoveEvent, window, cx| {
                    if e.pressed_button.is_none() && window.is_window_hovered() {
                        get(view).hover(&on_move_id, false, true, get, window, cx);
                    }
                },
            ))
            .child(mask.region())
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn body<V: 'static>(
        index: usize,
        id: &str,
        panel: &HoverPanel,
        edge: PanelEdge,
        (x, y, w, h): Area,
        state: &PanelState,
        mask: &InputMaskRegistry,
        palette: &MandaraPalette,
        get: fn(&mut V) -> &mut HoverPanels,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let (side, end) = edge.sides();
        let p = state.progress.value().max(0.0);
        let hidden = 1.0 - p;
        let margin = panel.margin;
        let width = panel.width.min(w - margin * 2.0).max(0.0);
        let max_h = (h - margin * 2.0).max(0.0);
        let drawer = panel.look == PanelLook::Drawer;
        // Corners slide sideways; the top and bottom edges slide up or down.
        let (dx, dy) = match (drawer, side) {
            (false, _) => (0.0, hidden * OVERLAY_RISE_PX),
            (true, 0) => {
                let drawn = state.height.get();
                let travel = if drawn > 0.0 { drawn } else { max_h };
                (0.0, f32::from(end) * hidden * (travel + margin))
            }
            (true, _) => (f32::from(side) * hidden * (width + margin), 0.0),
        };
        let r = crate::style::radius(panel.radius);
        // A drawer attached to an edge keeps that edge's corners square.
        let attached = drawer && margin == 0.0;
        let corner = |a: bool, b: bool| px(if attached && (a || b) { 0.0 } else { r });
        let measured = state.height.clone();
        let (hover_id, pin_id) = (id.to_string(), id.to_string());
        let click_to_pin = panel.click_to_pin;

        let mut card = div()
            .id(("hover-panel", index))
            .relative()
            .left(px(dx))
            .top(px(dy))
            .w(px(width))
            .max_h(px(max_h))
            .when(panel.height > 0.0, |el| el.h(px(panel.height.min(max_h))))
            .flex()
            .flex_col()
            .gap(px(panel.gap))
            .p(px(panel.padding))
            .bg(palette.surface_container_low.hsla())
            .rounded_tl(corner(side < 0, end < 0))
            .rounded_tr(corner(side > 0, end < 0))
            .rounded_bl(corner(side < 0, end > 0))
            .rounded_br(corner(side > 0, end > 0))
            .text_color(palette.on_surface.hsla())
            .overflow_y_scroll()
            .when(!drawer, |el| el.opacity(p.min(1.0)))
            .occlude()
            .on_hover(
                cx.listener(move |view: &mut V, hovered: &bool, window, cx| {
                    if *hovered && !window.is_window_hovered() {
                        return;
                    }
                    get(view).hover(&hover_id, true, *hovered, get, window, cx);
                }),
            )
            .capture_any_mouse_down(cx.listener(
                move |view: &mut V, _: &gpui::MouseDownEvent, _, cx| {
                    if click_to_pin {
                        get(view).pin(&pin_id, cx);
                    }
                },
            ))
            .child(mask.region())
            .child(
                canvas(
                    move |bounds, _, _| measured.set(f32::from(bounds.size.height)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        // A panel with nothing to draw says so, not just its padding.
        let empty = !panel
            .widgets
            .iter()
            .any(|w| w == CLOCK_WIDGET || state.cards.iter().any(|(id, _)| id == w));
        if empty {
            card = card.child(div().flex_none().child(mandara_i18n::t("Nothing here yet")));
        }
        // Side by side, each card takes an equal share of the width.
        let columns = f32::from(panel.columns.max(1));
        let cell = (panel.width - 2.0 * panel.padding - (columns - 1.0) * panel.gap) / columns;
        if panel.columns > 1 {
            card = card.flex_row().flex_wrap().items_start();
        }
        for widget in &panel.widgets {
            if widget == CLOCK_WIDGET {
                card = card.child(div().flex_none().w(px(cell)).child(clock(cx, palette)));
            } else if let Some((_, view)) = state.cards.iter().find(|(id, _)| id == widget) {
                card = card.child(div().flex_none().w(px(cell)).child(view.clone()));
            }
        }

        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .flex()
            .flex_col()
            .map(|el| match side {
                -1 => el.items_start().pl(px(margin)),
                0 => el.items_center(),
                _ => el.items_end().pr(px(margin)),
            })
            .map(|el| match end {
                -1 => el.justify_start().pt(px(margin)),
                0 => el.justify_center(),
                _ => el.justify_end().pb(px(margin)),
            })
            .child(card)
            .into_any_element()
    }
}

/// The large clock widget, in the lock screen's time format.
fn clock(cx: &App, palette: &MandaraPalette) -> gpui::Div {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let now = chrono::Local::now();
    let pattern = cfg.datetime.lock_time_pattern(cfg.general.clock_24h);
    // A bad hand-written pattern must not panic the shell.
    let mut time = String::new();
    if std::fmt::Write::write_fmt(&mut time, format_args!("{}", now.format(&pattern))).is_err() {
        time = now.format("%H:%M").to_string();
    }
    let date = crate::plugins::plugin_lang::date(now.date_naive(), "%A, %-d %B");
    div()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .text_size(px(text::HEADLINE * CLOCK_SCALE))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(crate::fonts::tabular_nums())
                .child(time),
        )
        .child(
            div()
                .text_size(px(text::TITLE))
                .text_color(palette.on_surface_variant.hsla())
                .child(date),
        )
}

pub fn register(r: &mut PluginRegistry) {
    r.command(
        "core",
        CommandSpec::new(
            "hoverpanels add",
            mandara_i18n::tk("Add a hover panel from a preset: volume, controls, clock, dashboard, session or utilities"),
            |a, cx| {
                let preset = PanelPreset::parse(a.str(0)?).ok_or_else(|| {
                    mandara_i18n::t("The presets are: volume, controls, clock, dashboard, session, utilities").to_string()
                })?;
                let mut panels = crate::state::config(cx)
                    .read(cx)
                    .snapshot()
                    .hover_panels
                    .clone();
                let id = add_preset(&mut panels, preset).ok_or_else(|| {
                    mandara_i18n::t("There is no room for another hover panel").to_string()
                })?;
                let added = panels[&id].clone();
                let key = id.clone();
                crate::state::update_config(cx, move |c| {
                    c.hover_panels.insert(key, added);
                });
                Ok(json!({ "id": id }))
            },
        )
        .arg(
            ArgSpec::required("preset", ArgKind::Enum, mandara_i18n::tk("which preset"))
                .choices(&PanelPreset::IDS),
        )
        .example("hoverpanels add volume"),
    );
}
