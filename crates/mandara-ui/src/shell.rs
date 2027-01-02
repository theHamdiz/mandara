//! The per-output shell surface: one full-screen transparent layer that hosts
//! the bar, every plugin panel and the sidebar.
//!
//! * The bar's zones are runs of plugin slots; each slot is a soft chip whose
//!   content is the plugin's bar view, measured at its intrinsic width.
//! * Clicking a slot pours that plugin's panel out of the bar (edge frame) or
//!   morphs it out of the pill (floating layouts) on an expressive spring.
//! * The sidebar slides in from its edge (left, or right for RTL) on hover
//!   or command; the session dock uses the opposite edge.
//! * Every frame the interactive rects are pushed to the compositor as the
//!   input region, so all transparent pixels click through.

use crate::bidi::Bidi as _;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Bounds, ClickEvent, Context, Corners, Entity,
    EntityId, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Render, StatefulInteractiveElement, StyleRefinement, Styled, Task,
    Window, canvas, div, point, prelude::FluentBuilder as _, px, size,
};
use mandara_config::bar_item_look::{ItemCapsule, ItemLook};
use mandara_config::surfaces::{BarSeparator, SidebarHeader, TabPosition, ranges};
use mandara_config::{BarLayout, BarPosition, ConfigStore, ShellConfig};
use mandara_core::{
    BlurRegistry, DrawerEnd, DrawerFill, Edge, FlareCenter, FrameClock, InputMaskRegistry,
    SpringConfig, SpringValue, ToGpui, concave_flare, edge_drawer_ends,
};
use mandara_plugins::{ClickHandler, PanelCx, PanelSpec, PluginRegistry};
use mandara_theme::{Color, MandaraPalette};

use crate::bar::layout::{self, BarGeometry, Metrics};
use crate::fonts::fonts;
use crate::kit::{reveal, tokens};
use crate::plugins::dock::DockRoom;
use crate::state::{ShellState, config, shell};

mod key_navigation;
mod placement;
mod rearrange;
mod side_bars;
use placement::Placement;
use side_bars::{MAIN_ZONES, Zone, ZoneLook, content_length, zone_count, zone_kind};

/// Opaque fill of the frame, panels and sidebar: a deep tonal surface that
/// reads crisply over anything (no see-through patchiness).
/// The bars' grain (`[grain.bars]`) over a bar shape of corner radius `r`.
fn bar_grain(r: Pixels) -> Option<AnyElement> {
    crate::components::grain::layer(crate::components::grain::Slot::Bars, Corners::all(r))
}

pub fn frame_color(palette: &MandaraPalette) -> Color {
    if crate::style::material() {
        // Material's surface; cards and controls on it are its containers.
        palette.surface_base
    } else if palette.is_dark {
        palette
            .surface_dim
            .mix(palette.surface_base, FRAME_DARK_MIX)
    } else {
        palette.surface_base
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One plugin placed in a bar zone.
struct Slot {
    id: String,
    /// The plugin factory generation this instance was built from.
    generation: u64,
    /// The plugin's bar view wrapped in a cached [`ChipHost`], so the bar
    /// item only rebuilds when the plugin itself notifies — not on every
    /// shell frame (hover springs, panel morphs, other chips).
    host: Option<Entity<ChipHost>>,
    panel: Option<PanelSpec>,
    panel_cx: PanelCx,
    on_click: Option<ClickHandler>,
    on_secondary_click: Option<ClickHandler>,
    measured: Rc<Cell<f32>>,
    measured_cross: Rc<Cell<f32>>,
    /// The room for it there, which [`ChipHost`] draws it for.
    room: Rc<Cell<f32>>,
    /// The most content length this frame's zone fitting leaves the slot
    /// along the bar ([`layout::fit_slots`]); `None` while it is left out of
    /// a full zone.
    limit: Cell<Option<f32>>,
    /// Built for a side bar (its chip host stacks content in a column).
    vertical: bool,
    /// The size of its icons, times their designed size.
    icon_scale: f32,
    /// Whether it wears a capsule of its own on its bar, and how the item
    /// differs there.
    capsule: bool,
    look: ItemLook,
    hover: SpringValue<f32>,
    hovered: bool,
}

/// Minimum initial wait when `panels.leave_delay_ms == 0` so the spawned
/// leave task always yields out of `on_hover` before touching `ShellView`.
const LEAVE_ZERO_YIELD: Duration = Duration::from_millis(1);
/// Minimum pause between re-checks while the pointer stays inside its
/// container (prevents a busy loop when `leave_delay` is zero).
const LEAVE_POLL_FLOOR: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaveState {
    StillInside,
    Left,
    Abort,
}

fn leave_initial_wait(delay: Duration) -> Duration {
    delay.max(LEAVE_ZERO_YIELD)
}

fn leave_recheck_wait(delay: Duration) -> Duration {
    delay.max(LEAVE_POLL_FLOOR)
}

pub struct ShellView {
    config: Entity<ConfigStore>,
    /// A change of arrangement under way, what the last frame showed for the
    /// next one to set out from, and the arrangement that was.
    flight: Option<Box<rearrange::Rearrangement>>,
    shapes: Rc<std::cell::RefCell<Vec<rearrange::Drawn>>>,
    chips: Vec<rearrange::Chip>,
    grounds: Vec<rearrange::Ground>,
    arranged: Option<rearrange::Arranged>,
    main_bar: u32,
    side_shape: mandara_config::side_bars::SideBarShape,
    sides_joined: bool,
    shell: Entity<ShellState>,
    monitor: String,
    mask: InputMaskRegistry,
    /// The glass shapes the compositor blurs behind (`bar.blur`).
    blur: BlurRegistry,
    /// The bar's and the panel's shapes while they are glass.
    sheets: mandara_glass::Sheets,
    focus: FocusHandle,
    /// The bar normally receives keys only after a click.
    keyboard_exclusive: bool,
    /// Switching back to on-demand can itself cause a keyboard leave.
    keyboard_release: crate::dismiss::FocusSettle,
    clock: FrameClock,
    surface: (f32, f32),

    zones: [Vec<Slot>; 3],
    /// The left and right side bars (`[side_bars]`, see [`side_bars`]).
    sides: [side_bars::SideBar; 2],
    /// The other visible bars (`[bars]`, after the primary).
    extras: Vec<side_bars::ExtraBar>,
    /// The rows of the main bar's pills in the last frame.
    zone_rows: [u8; 3],
    /// Room between the primary bar's inner edge and the innermost bar on
    /// its edge (panels start past all of them).
    main_panel_clear: f32,
    /// The chip last clicked: a plugin placed twice (in the bar and a side
    /// bar) opens its panel from the one you clicked.
    origin: Option<(usize, usize)>,
    /// The sidebar's tabs: its cards (only while it shows), selection, menus.
    tabs: crate::sidebar_tabs::SidebarTabs,
    /// Drops the sidebar's cards once it stayed closed for
    /// [`crate::sidebar_tabs::RELEASE_AFTER`] (cancelled when it opens).
    sidebar_release: Option<gpui::Task<()>>,
    /// A panel showed since the frame buffers were last shrunk: their room
    /// (layout nodes, scene lists, dispatch tree) grew for its largest frame.
    frames_grew: bool,
    /// Gives that room back once the panel stayed closed for
    /// [`crate::sidebar_tabs::RELEASE_AFTER`] (cancelled when one shows again).
    frames_release: Option<gpui::Task<()>>,
    /// The main menu panel (right-click on empty bar space).
    menu: Option<(PanelSpec, PanelCx)>,
    /// The detached panel's plugin id and instance (see [`DETACHED_SLOT`]).
    detached: Option<(String, PanelSpec, PanelCx)>,
    /// Only the currently shown panel owns capture work and transient feedback.
    panel_capture: Option<(String, crate::panel_capture::Owner)>,
    placement: Option<Placement>,

    /// This frame's resolved bar / panel geometry settings.
    metrics: Metrics,
    /// The panel / sidebar springs use a custom (untuned) feel.
    panel_custom: bool,
    sidebar_custom: bool,
    groups: [SpringValue<Bounds<Pixels>>; 3],
    /// Software-brightness overlay opacity, animated like the other surfaces.
    soft_dim: SpringValue<f32>,
    pill_alpha: SpringValue<f32>,
    pill_radius: SpringValue<Pixels>,
    backdrop: SpringValue<Bounds<Pixels>>,
    applied: Option<LayoutKey>,
    /// The room each pill has held since it set out for its present size
    /// ([`crate::bar::gaps::held_extent`]): what the dock keeps clear of.
    held_pills: [Bounds<Pixels>; 3],

    panel: SpringValue<Bounds<Pixels>>,
    /// The panel's size when it set out for its present target.
    panel_from: gpui::Size<Pixels>,
    /// Where the open panel's item was last ([`Self::panel_chip`]).
    panel_home: Cell<Option<((usize, usize), Bounds<Pixels>)>>,
    panel_slot: Option<(usize, usize)>,
    panel_visible: bool,
    panel_entered: bool,
    /// A press landed inside the open panel: it now stays until a click
    /// outside, Esc or its bar button — never on pointer drift.
    panel_committed: bool,
    /// Where the open panel rested before its content resized it: a leave
    /// or an outside press inside it was caused by the panel moving.
    panel_shadow: crate::dismiss::ResizeShadow,
    /// The pointer is over the open panel / over its corner tab.
    panel_hovered: bool,
    tab_hovered: bool,
    /// The corner tab (pin, pop out) sliding out of the panel's far edge.
    tab: SpringValue<f32>,
    /// The docked landing ([`ShellState::snap_open`]) already applied.
    landed: Option<(String, String)>,
    sidebar: SpringValue<f32>,
    leave_task: Option<Task<()>>,
    /// Where the sidebar and its floating edge gap were drawn this frame,
    /// if they were.
    sidebar_bounds: Option<Bounds<Pixels>>,
    sidebar_gap_bounds: Option<Bounds<Pixels>>,
    /// Where the open panel's corner tab and the bridge from its chip were
    /// drawn this frame, if they were: part of the panel for leaving it.
    panel_tab_rect: Option<crate::dismiss::Rect>,
    panel_bridge_rect: Option<crate::dismiss::Rect>,
    /// The part of its bar item the open panel comes out of (one app's
    /// button in the taskbar).
    panel_item: Option<Bounds<Pixels>>,
    /// Closes a panel opened by resting on its item once the pointer has
    /// left both.
    peek_task: Option<Task<()>>,
    edge_task: Option<Task<()>>,
    /// A hover menu was opened from this edge. Stay closed after Escape or
    /// an outside click until the pointer leaves the strip.
    edge_menu_hold: bool,
    /// The shell has seen the pointer since the hover menu opened. A later
    /// leave then means the pointer left the strip, even if it went to
    /// another window.
    edge_hold_seen: bool,
    /// One frame has already seen the closed menu with the shell unhovered.
    /// A second such frame means the pointer left through the input mask.
    edge_hold_wait: bool,
    menu_anchor: f32,
    /// Last mouse press anywhere on this surface. Focus/activation changes
    /// shortly after one (e.g. pressing play makes the player window emit
    /// focus events) must never dismiss the panel being used.
    last_press: Option<Instant>,
    /// The panel and sidebar shown here when the keys last went to them.
    keys_for: (Option<String>, bool),
    /// Pending confirmation that keyboard focus really left the surface.
    deactivate_task: Option<Task<()>>,
    /// Progress handle shared with the sidebar cards' staggered reveal.
    sidebar_cx: PanelCx,
    /// Bar auto-hide / per-output visibility, and this frame's bar shift.
    autohide: crate::bar::autohide::AutoHide,
    bar_shift: f32,
    /// The primary bar's layout length along its edge: a vertical bar stops
    /// between extra top/bottom bars.
    main_along: f32,
    /// Where that length starts (the top stack above a vertical bar).
    main_along_offset: f32,
    /// Depths the bars reserve on the top and bottom edges of this output
    /// (the side bars span between them).
    stack_top: f32,
    stack_bottom: f32,
    /// Wheel travel over empty bar space not yet turned into a step.
    empty_scroll: f32,
    /// The frosted wallpaper shown last.
    frost: Option<ShownFrost>,
    /// A redraw waiting for the main menu's frosted wallpaper.
    frost_wait: Option<Task<()>>,
    /// Hot corners (and rounded screen corners).
    corners: crate::corners::HotCorners,
}

/// Everything the bar's pill geometry ([`layout::compute`]) depends on: the
/// pills re-target whenever any of it changes (a Studio slider included).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayoutKey {
    widths: [f32; 3],
    surface: (u32, u32),
    /// Style, position, height, gaps, radii (after the global roundness),
    /// chip spacing, alignment.
    metrics: Metrics,
    /// Available span along a vertical bar (between top/bottom stacks).
    along: u32,
}

/// Whether two items of a horizontal bar sit on the same row.
fn same_row(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    (f32::from(a.origin.y) - f32::from(b.origin.y)).abs() < 1.0
}

pub(crate) fn layout_key(
    widths: [f32; 3],
    metrics: Metrics,
    surface: (f32, f32),
    along: f32,
) -> LayoutKey {
    LayoutKey {
        widths: widths.map(|w| w.round()),
        surface: (surface.0 as u32, surface.1 as u32),
        metrics,
        along: along.round() as u32,
    }
}

/// Blend of `surface_dim` toward `surface_base` for the dark frame fill.
const FRAME_DARK_MIX: f32 = 0.55;
/// Corner radius of the floating pills before the first layout, in px.
const INITIAL_PILL_RADIUS_PX: f32 = 12.0;
/// Element-id stride separating the slots of the three bar zones.
const SLOT_ID_STRIDE: usize = 100;
/// Width of the virtual chip that main-menu / detached panels morph out of.
const ANCHOR_CHIP_W_PX: f32 = 40.0;
/// Base UI text size before the typography scale, in px.
const BASE_TEXT_PX: f32 = 12.5;

/// The bar's text size (typography scale × the bar's own text scale), for
/// bar items that measure their text (marquees).
pub(crate) fn bar_text_px(cfg: &mandara_config::ShellConfig) -> f32 {
    bar_text_px_for(cfg, cfg.bar())
}

/// [`bar_text_px`] for one bar (its own text scale).
pub(crate) fn bar_text_px_for(
    cfg: &mandara_config::ShellConfig,
    bar: &mandara_config::BarConfig,
) -> f32 {
    BASE_TEXT_PX * cfg.typography.scale * bar.text_scale()
}

/// [`bar_weight`] for one bar (its own weight, else the interface's).
pub(crate) fn bar_weight_for(
    cfg: &mandara_config::ShellConfig,
    bar: &mandara_config::BarConfig,
) -> gpui::FontWeight {
    gpui::FontWeight(f32::from(bar.font_weight(cfg.typography.weight)))
}
/// Bar opacity at or above which fills count as opaque (overlap seams).
pub(crate) const OPAQUE_ALPHA: f32 = 0.999;
/// A fading shape is blurred behind once it is this visible: the compositor's
/// blur is on or off, and under a barely drawn shape it would stand alone.
pub(crate) const BLUR_FROM_ALPHA: f32 = 0.5;
/// Specular rim highlight / shade alphas of the floating glass pills.
const RIM_LIGHT_ALPHA: f32 = 0.12;
const RIM_SHADOW_ALPHA: f32 = 0.3;
/// Spring value below which a fading piece is treated as fully hidden.
const HIDDEN_EPSILON: f32 = 0.002;
/// Pill alpha below which the floating pill glass is skipped.
const PILL_VISIBLE_EPSILON: f32 = 0.001;
/// Largest sidebar spring overshoot honoured when drawing.
const SIDEBAR_OVERSHOOT_MAX: f32 = 1.2;
/// Chip radius used before any chip has been measured, in px.
const FALLBACK_CHIP_RADIUS_PX: f32 = 10.0;
/// Bar separators: dot diameter, line width and its share of the chip
/// height, and their ink alpha.
const SEPARATOR_DOT_PX: f32 = 3.0;
const SEPARATOR_LINE_W_PX: f32 = 1.0;
const SEPARATOR_LINE_FRAC: f32 = 0.5;
const SEPARATOR_ALPHA: f32 = 0.22;
/// `bar.capsules`: each zone's soft capsule (its overhang past the chips),
/// and the shipped alpha of each capsule colour (`bar.capsule_fill`, scaled
/// by `bar.capsule_strength`) and of their outline.
const CAPSULE_PAD_PX: f32 = 4.0;
const CAPSULE_ALPHA: f32 = 0.07;
const CAPSULE_CONTAINER_ALPHA: f32 = 0.85;
const CAPSULE_ACCENT_ALPHA: f32 = 0.16;
const CAPSULE_OUTLINE_ALPHA: f32 = 0.35;
/// Outline of a squircle item tile (`bar.capsule_outline`).
const CAPSULE_EDGE_PX: f32 = 1.0;
/// Alpha and thickness of the hairline bar's accent line.
const ACCENT_LINE_ALPHA: f32 = 0.7;
const ACCENT_LINE_PX: f32 = 1.0;
/// Compact sidebar header: button / tab height.
const SIDEBAR_COMPACT_BUTTON_PX: f32 = 24.0;
/// State-layer alphas of bar chips (active panel / hover).
const ACTIVE_CHIP_TINT_ALPHA: f32 = 0.16;
const HOVER_CHIP_TINT_ALPHA: f32 = 0.08;
/// Lightness boost of an active chip's text.
const ACTIVE_TEXT_LIGHTEN: f32 = 0.06;
/// Where unmeasured bar items are laid out (off-screen left), in px.
const OFFSCREEN_X_PX: f32 = -10_000.0;
/// Width changes smaller than this don't re-layout the bar, in px.
const MEASURE_EPSILON_PX: f32 = 0.5;
/// A chip measuring within this of its fitted limit is squeezed to it.
const SQUEEZED_EPSILON_PX: f32 = 1.0;
/// Morph progress after which a panel counts as settled ("entered").
const PANEL_SETTLED_PROGRESS: f32 = 0.92;
/// Horizontal overhang of the hover bridge between a pill and its panel.
const BRIDGE_OVERHANG_PX: f32 = 8.0;
/// Panel content fades in over this morph-progress window.
const CONTENT_FADE_FROM: f32 = 0.25;
const CONTENT_FADE_TO: f32 = 0.7;
/// Sidebar tab strip metrics, in px.
fn sidebar_tab_h_px() -> f32 {
    crate::m3::or(30.0, 36.0)
}
fn sidebar_tab_strip_pad_px() -> f32 {
    crate::m3::or(3.0, 0.0)
}
fn sidebar_pad_px() -> f32 {
    crate::m3::or(14.0, 16.0)
}
fn sidebar_icon_button_px() -> f32 {
    crate::m3::or(30.0, 36.0)
}
const PIN_TINT_ALPHA: f32 = 0.14;
/// Fraction of the free height left clear above/below the sidebar trigger.
const SIDEBAR_TRIGGER_INSET: f32 = 0.1;
/// Launcher / session edge triggers: start and length along their edge as
/// fractions of the surface.
const EDGE_TRIGGER_START: f32 = 0.3;
const EDGE_TRIGGER_SPAN: f32 = 0.4;
/// How soon the main menu looks again for a frosted wallpaper copy that
/// is still being made.
const FROST_RETRY: Duration = Duration::from_millis(150);
/// Exclusive-zone changes smaller than this are ignored, in px.
const ZONE_EPSILON_PX: f32 = 0.5;

/// Hosts one plugin's bar view as its own (cached) GPUI view and records
/// the content's intrinsic width. GPUI re-renders a cached view only when it
/// or a descendant notified, so the 10–20 bar items no longer rebuild on
/// every shell frame; the measurement canvas re-runs exactly when the
/// content may have changed size.
pub struct ChipHost {
    view: AnyView,
    /// The content's extent along the bar (width; height in a side bar).
    measured: Rc<Cell<f32>>,
    /// Its extent across the bar (a side bar hides content wider than it).
    measured_cross: Rc<Cell<f32>>,
    /// The room for it there, which the shell sets as it places the chip.
    room: Rc<Cell<f32>>,
    /// Laid out for a side bar: content stacks in a column.
    vertical: bool,
    /// The bar's `icon_scale`, so its icons follow the bar it sits on.
    icon_scale: f32,
    shell: EntityId,
    /// The bar holding this chip is slid away.
    away: bool,
}

impl Drop for ChipHost {
    fn drop(&mut self) {
        crate::bar::autohide::note_chip_away(self.view.entity_id(), false);
    }
}

impl Render for ChipHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured = self.measured.clone();
        let measured_cross = self.measured_cross.clone();
        let shell = self.shell;
        let vertical = self.vertical;
        let scale = self.icon_scale;
        let rtl = crate::bidi::rtl();
        crate::bar::icon_scaled(
            scale,
            div().size_full().relative().child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    // At most the host's length along the bar (the slot's fitted
                    // limit): content that can shrink (a window title) ellipsizes
                    // there instead of running into the next zone.
                    .when(!vertical, |el| {
                        el.h_full().max_w(gpui::relative(1.0)).flex().items_center()
                    })
                    // Content that can't shrink loses its end there, which is
                    // on the left in a right-to-left language.
                    .when(!vertical && rtl, |el| el.justify_end())
                    .when(vertical, |el| {
                        el.max_h(gpui::relative(1.0))
                            .flex()
                            .flex_col()
                            .items_center()
                    })
                    .whitespace_nowrap()
                    // Typography → Bar font.
                    .font_family(crate::fonts::fonts(cx).bar)
                    // The plugin draws its column form in a side bar.
                    .child(crate::bar::oriented(vertical, self.view.clone()).room(self.room.get()))
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                let (w, h) =
                                    (f32::from(bounds.size.width), f32::from(bounds.size.height));
                                let (along, across) = if vertical { (h, w) } else { (w, h) };
                                let moved = (measured.get() - along).abs() > MEASURE_EPSILON_PX
                                    || (vertical
                                        && (measured_cross.get() - across).abs()
                                            > MEASURE_EPSILON_PX);
                                if moved {
                                    measured.set(along);
                                    measured_cross.set(across);
                                    window.on_next_frame(move |_, cx| cx.notify(shell));
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
            ),
        )
    }
}

/// Width of screen-edge hover strips. Wide enough that the last pixels of
/// travel toward the edge produce motion events inside the strip (an edge-
/// clamped pointer sends no further motion after entering).
const EDGE_STRIP: f32 = 4.0;

/// An edge-menu hold ends after the overlay closes, once this surface can
/// see the pointer and that pointer is no longer on a menu strip. A hold
/// kept while the overlay covers the shell must survive until then.
fn edge_hold_ends(
    hold: bool,
    menu_open: bool,
    window_hovered: bool,
    on_strip: bool,
    seen_hover: bool,
) -> bool {
    // A render can run after Escape before this surface sees the pointer
    // again. Clearing then would reopen the menu under a pointer that
    // never left the edge. Once the shell has seen the pointer, leaving
    // the surface is leaving the strip.
    hold && !menu_open && ((window_hovered && !on_strip) || (!window_hovered && seen_hover))
}

/// Whether the pointer is on a hover-menu strip `output` has on `surface`.
fn pointer_on_menu_strip(
    window: &Window,
    cfg: &mandara_config::ShellConfig,
    output: &str,
    surface: (f32, f32),
) -> bool {
    if !window.is_window_hovered() {
        return false;
    }
    let pointer = window.mouse_position();
    let (x, y) = (f32::from(pointer.x), f32::from(pointer.y));
    let (sw, sh) = surface;
    cfg.edges.menus.iter().filter(|menu| cfg.edge_menu_on(menu, output)).any(|menu| {
        let (left, top, w, h) = match menu.edge {
            mandara_config::bar_menu::EdgeSide::Left => {
                (0.0, sh * EDGE_TRIGGER_START, EDGE_STRIP, sh * EDGE_TRIGGER_SPAN)
            }
            mandara_config::bar_menu::EdgeSide::Right => (
                sw - EDGE_STRIP,
                sh * EDGE_TRIGGER_START,
                EDGE_STRIP,
                sh * EDGE_TRIGGER_SPAN,
            ),
            mandara_config::bar_menu::EdgeSide::Top => {
                (sw * EDGE_TRIGGER_START, 0.0, sw * EDGE_TRIGGER_SPAN, EDGE_STRIP)
            }
            mandara_config::bar_menu::EdgeSide::Bottom => (
                sw * EDGE_TRIGGER_START,
                sh - EDGE_STRIP,
                sw * EDGE_TRIGGER_SPAN,
                EDGE_STRIP,
            ),
        };
        x >= left && x < left + w && y >= top && y < top + h
    })
}
// Shared focus-out settle (see `crate::dismiss`).
use crate::dismiss::DEACTIVATE_SETTLE;

/// Pseudo slot address of the main menu panel.
const MENU_SLOT: (usize, usize) = (usize::MAX, 0);
/// A plugin panel opened while the plugin isn't placed in the bar (from
/// the launcher or `panel open`): anchored at the bar's center.
const DETACHED_SLOT: (usize, usize) = (usize::MAX - 1, 0);

use mandara_config::surfaces::defaults as surface_defaults;
/// The docked panel's corner tab: button side, padding, gap between the
/// buttons, its concave fillets and its slide spring.
const TAB_BUTTON_PX: f32 = 22.0;
const TAB_PAD_PX: f32 = 3.0;
const TAB_GAP_PX: f32 = 2.0;
const TAB_FLARE_PX: f32 = 6.0;
const TAB_SPRING: SpringConfig = SpringConfig::SNAPPY;
/// The tab's buttons fade in over the last part of its slide.
const TAB_CONTENT_FROM: f32 = 0.55;
const PANEL_SPRING: SpringConfig = SpringConfig::new(
    surface_defaults::PANEL_SPRING_STIFFNESS,
    surface_defaults::PANEL_SPRING_DAMPING,
    1.0,
);
const SIDEBAR_SPRING: SpringConfig = SpringConfig::new(
    surface_defaults::SIDEBAR_SPRING_STIFFNESS,
    surface_defaults::SIDEBAR_SPRING_DAMPING,
    1.0,
);

/// The spring a panel / sidebar runs on: its shipped spring (tuned by
/// `[motion]`) or the user's own stiffness / damping, taken as is.
pub(crate) fn spring_for(
    shipped: SpringConfig,
    o: &mandara_config::surfaces::SpringOverride,
) -> (SpringConfig, bool) {
    match o.custom() {
        Some((stiffness, damping)) => (SpringConfig::new(stiffness, damping, shipped.mass), true),
        None => (shipped, false),
    }
}

/// The spring docked panels and floating cards run on (`[panels]
/// spring`), and whether it is a custom one.
pub(crate) fn panel_spring(cfg: &ShellConfig) -> (SpringConfig, bool) {
    spring_for(PANEL_SPRING, &cfg.panels.spring)
}

/// How far a panel's content enters from a choreography's direction, and
/// how far it trails the morph, in px.
const PANEL_ENTRANCE_PX: f32 = 18.0;
const PANEL_PARALLAX_PX: f32 = 22.0;

/// How far a glass panel goes on behind the edge it hangs from: through
/// any bar at the screen's edge and out of sight.
const PANEL_BEHIND_PX: f32 = 200.0;

/// Whether a hover menu owns `edge` of `output`.
fn edge_menu_owns(
    cfg: &mandara_config::ShellConfig,
    output: &str,
    edge: mandara_config::bar_menu::EdgeSide,
) -> bool {
    cfg.edges
        .menus
        .iter()
        .any(|menu| menu.edge == edge && cfg.edge_menu_on(menu, output))
}

/// A frosted wallpaper on screen: the wallpaper, its copy's file and that
/// file decoded.
struct ShownFrost {
    wall: std::path::PathBuf,
    path: std::path::PathBuf,
    image: std::sync::Arc<gpui::RenderImage>,
    /// The darkest and the brightest it gets, for the text over it.
    range: (f32, f32),
}

/// The darkest and brightest gray level (0 to 1) of a picture. A frosted
/// copy is small and blurred, so this reads little and finds no outliers.
fn gray_range(image: &gpui::RenderImage) -> (f32, f32) {
    /// Rec. 709 weights of blue, green and red, the order of its bytes.
    const WEIGHTS: [f32; 3] = [0.0722, 0.7152, 0.2126];
    let bytes = image.as_bytes(0).unwrap_or_default();
    let (low, high) = bytes.as_chunks::<4>().0.iter().fold((f32::MAX, f32::MIN), |(low, high), px| {
        let gray = px.iter().zip(WEIGHTS).map(|(v, w)| f32::from(*v) * w).sum::<f32>() / 255.0;
        (low.min(gray), high.max(gray))
    });
    if low > high { (0.0, 1.0) } else { (low, high) }
}

/// How far a panel's edge has swung past where it comes to rest, moving
/// there from `from`: the content rides along with that part of the bounce.
/// Zero until the edge gets there, so the morph uncovers content that is
/// already in place, and so it stays put when an open panel changes size.
fn overshoot(from: f32, rest: f32, now: f32) -> f32 {
    if from <= rest { (now - rest).max(0.0) } else { (now - rest).min(0.0) }
}

/// The direction a panel opens from: out of the bar it came from.
fn panel_origin(vertical: bool, right: bool, bottom: bool) -> (f32, f32) {
    match (vertical, right, bottom) {
        (true, true, _) => (1.0, 0.0),
        (true, false, _) => (-1.0, 0.0),
        (false, _, true) => (0.0, 1.0),
        (false, _, false) => (0.0, -1.0),
    }
}

/// The choreography's offset of a panel's content at morph `progress`
/// (zero once open).
pub(crate) fn panel_content_offset(
    c: &mandara_core::choreo::Choreography,
    progress: f32,
    vertical: bool,
    right: bool,
    bottom: bool,
    rtl: bool,
) -> (f32, f32) {
    let natural = panel_origin(vertical, right, bottom);
    let (ex, ey) = c.entrance_offset(progress, natural, rtl, PANEL_ENTRANCE_PX);
    let (px_, py_) = c.parallax_offset(progress, natural, rtl, PANEL_PARALLAX_PX);
    (ex + px_, ey + py_)
}

/// A panel's drawn shape `(x, y, w, h)` with the choreography's liquid
/// stretch: it leads along the way it grows, by its length times the
/// stretch for its speed on that axis (`velocity` of the bounds spring:
/// x, y, width, height). Unchanged at rest.
pub(crate) fn pour(
    c: &mandara_core::choreo::Choreography,
    (x, y, w, h): (f32, f32, f32, f32),
    velocity: [f32; 4],
    vertical: bool,
    right: bool,
    bottom: bool,
) -> (f32, f32, f32, f32) {
    if c.stretch <= 0.0 {
        return (x, y, w, h);
    }
    if vertical {
        let extra = w * c.stretch_at(velocity[2]);
        if right {
            (x - extra, y, w + extra, h)
        } else {
            (x, y, w + extra, h)
        }
    } else {
        let extra = h * c.stretch_at(velocity[3]);
        if bottom {
            (x, y - extra, w, h + extra)
        } else {
            (x, y, w, h + extra)
        }
    }
}

/// Steps `spring` under the global profile, or — for a custom spring —
/// under a neutral feel that keeps only reduced motion (and the global
/// speed, applied inside the step).
pub(crate) fn step_spring<T: mandara_core::spring::Springable>(
    spring: &mut SpringValue<T>,
    custom: bool,
    dt: f32,
) -> bool {
    if custom {
        let global = mandara_core::spring::motion_profile();
        spring.step_in(
            dt,
            &mandara_core::spring::MotionProfile {
                feel: SpringConfig::default(),
                reduce: global.reduce,
            },
        )
    } else {
        spring.step(dt)
    }
}

/// Where a zone's chips are, asked for several times a frame.
type SlotRects = layout::PerItem<Option<Bounds<Pixels>>>;

impl ShellView {
    /// The output this surface's bars are on.
    pub(crate) fn monitor(&self) -> &str {
        &self.monitor
    }

    pub fn new(
        monitor: String,
        surface: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = config(cx);
        let shell = shell(cx);
        cx.observe(&config, |_: &mut Self, _, cx| cx.notify())
            .detach();
        cx.observe(&mandara_core::theme_entity(cx), |_, _, cx| cx.notify())
            .detach();
        if !cx.has_global::<crate::bar_menu::Shown>() {
            cx.set_global(crate::bar_menu::Shown(false));
        }
        cx.observe_global::<crate::bar_menu::Shown>(|_, cx| cx.notify())
            .detach();
        cx.observe_in(&shell, window, |this: &mut Self, shell, window, cx| {
            // Only the output showing them takes the keyboard (two bars
            // focusing at once would steal it from each other).
            let s = shell.read(cx);
            if this
                .panel_capture
                .as_ref()
                .is_some_and(|(id, _)| s.panel_on(&this.monitor) != Some(id.as_str()))
            {
                this.panel_capture = None;
            }
            let shows = (s.panel_on(&this.monitor).map(str::to_string), s.sidebar_open && s.sidebar_visible_on(&this.monitor));
            let same = this.keys_for == shows;
            // What is typed into in there keeps the focus.
            if (shows.0.is_some() || shows.1) && !(same && this.focus.contains_focused(window, cx)) {
                this.focus.focus(window, cx);
            }
            if !same {
                this.keys_for = shows;
            }
            cx.notify();
        })
        .detach();
        // Clicking any other window takes keyboard focus away from the shell
        // surface: collapse whatever is open. Clicking *inside* the surface
        // makes MangoWM send a keyboard leave immediately followed by an enter
        // (before the press itself is delivered), so a deactivation only
        // counts once it has lasted a moment.
        cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            tracing::debug!(target: "mandara::dismiss", "surface active = {}", window.is_window_active());
            // The compositor returning the keyboard to the app must not
            // dismiss a panel that just replaced the one typed into.
            let release = std::mem::take(&mut this.keyboard_release);
            if window.is_window_active() || release.remaining(Instant::now()).is_some() {
                this.deactivate_task = None;
                return;
            }
            this.deactivate_task = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(DEACTIVATE_SETTLE).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.deactivate_task = None;
                    if !window.is_window_active() {
                        // The compositor keeps reporting the last window as
                        // focused while this surface has the keyboard, so a
                        // focused client is no sign that one took it: only the
                        // pointer tells (another window really taking focus is
                        // the hub's "another window focused" below).
                        let pointer = window.mouse_position();
                        let in_shadow = window.is_window_hovered() && this.panel_shadow.holds(f32::from(pointer.x), f32::from(pointer.y));
                        let inside = this.pointer_on_panel(window) || in_shadow || this.pointer_on_sidebar(window);
                        if crate::dismiss::deactivation_dismisses(this.last_press, Instant::now(), inside) {
                            this.dismiss("focus moved to another window", cx);
                        }
                    }
                });
            }));
        })
        .detach();
        // Backup for panels opened by keybind/IPC (never focused): when a
        // *window* gains focus, dismiss. Clicking a Mandara surface makes the
        // compositor report "no client focused" — that transition must never
        // dismiss, or clicks inside panels would close them.
        let hub = crate::hub::hub(cx);
        // The last *window* that had focus. "No client focused" (our own
        // surface took focus) is never stored, so focus returning to the
        // same window after a click on Mandara is not a change.
        let mut last_window = hub.read(cx).focused.as_ref().map(|c| c.id);
        // Every chip, panel and card follows the hub's services it shows, so
        // the others (a window title, a clipboard entry) leave the bar alone.
        // The bar itself shows the count of unread notifications.
        window.observes_itself(hub.entity_id());
        let mut unread = hub.read(cx).notifications.unread();
        // (Notification popups live on their own surface: `crate::toasts`.)
        cx.observe(&hub, move |this: &mut Self, hub, cx| {
            let now_unread = hub.read(cx).notifications.unread();
            if now_unread != unread {
                unread = now_unread;
                cx.notify();
            }
            let Some(focus) = hub.read(cx).focused.as_ref().map(|c| c.id) else { return };
            tracing::debug!(target: "mandara::dismiss", "focused client {focus} (last window {last_window:?})");
            if Some(focus) == last_window {
                return;
            }
            last_window = Some(focus);
            this.dismiss("another window focused", cx);
        })
        .detach();
        let zero = Bounds::default();
        let spring = SpringConfig::default();
        let monitor_for_autohide = monitor.clone();
        let monitor_for_corners = monitor.clone();
        crate::floating::register_shell(&monitor, cx.weak_entity(), cx);
        shell.update(cx, |s, _| s.bar_added(&monitor));
        cx.on_release({
            let monitor = monitor.clone();
            move |_, cx| {
                crate::state::shell(cx).update(cx, |s, _| s.bar_gone(&monitor));
                if crate::bar::gaps::publish_inline_span(&monitor, None, cx) {
                    crate::plugins::dock::notify_inline_span(&monitor, cx);
                }
                crate::bar::gaps::publish_rows(&monitor, std::iter::empty(), cx);
            }
        })
        .detach();
        Self {
            config,
            flight: None,
            shapes: Rc::default(),
            chips: Vec::new(),
            grounds: Vec::new(),
            arranged: None,
            main_bar: 0,
            side_shape: Default::default(),
            sides_joined: false,
            shell,
            monitor,
            mask: InputMaskRegistry::new(),
            blur: BlurRegistry::new(),
            sheets: mandara_glass::Sheets::default(),
            focus: cx.focus_handle(),
            keyboard_exclusive: false,
            keyboard_release: Default::default(),
            clock: FrameClock::new(),
            surface,
            zones: [Vec::new(), Vec::new(), Vec::new()],
            sides: [
                side_bars::SideBar::new(false),
                side_bars::SideBar::new(true),
            ],
            extras: Vec::new(),
            zone_rows: [1; 3],
            main_panel_clear: 0.0,
            origin: None,
            sidebar_release: None,
            frames_grew: false,
            frames_release: None,
            tabs: crate::sidebar_tabs::SidebarTabs::new(),
            menu: None,
            detached: None,
            panel_capture: None,
            placement: None,
            metrics: Metrics::default_for(BarLayout::default(), BarPosition::default()),
            panel_custom: false,
            sidebar_custom: false,
            groups: [
                SpringValue::new(zero, spring),
                SpringValue::new(zero, spring),
                SpringValue::new(zero, spring),
            ],
            soft_dim: SpringValue::new(0.0, spring),
            pill_alpha: SpringValue::new(0.0, spring),
            pill_radius: SpringValue::new(px(INITIAL_PILL_RADIUS_PX), spring),
            backdrop: SpringValue::new(zero, spring),
            applied: None,
            held_pills: [zero; 3],
            panel: SpringValue::new(zero, PANEL_SPRING),
            panel_from: zero.size,
            panel_home: Cell::new(None),
            panel_slot: None,
            panel_visible: false,
            panel_entered: false,
            panel_committed: false,
            panel_shadow: Default::default(),
            panel_hovered: false,
            tab_hovered: false,
            tab: SpringValue::new(0.0, TAB_SPRING),
            landed: None,
            sidebar: SpringValue::new(0.0, SIDEBAR_SPRING),
            leave_task: None,
            sidebar_bounds: None,
            sidebar_gap_bounds: None,
            panel_tab_rect: None,
            panel_bridge_rect: None,
            panel_item: None,
            peek_task: None,
            edge_task: None,
            edge_menu_hold: false,
            edge_hold_seen: false,
            edge_hold_wait: false,
            last_press: None,
            deactivate_task: None,
            keys_for: (None, false),
            menu_anchor: 0.0,
            sidebar_cx: PanelCx::new(),
            autohide: crate::bar::autohide::AutoHide::new(
                monitor_for_autohide,
                |v: &mut ShellView| &mut v.autohide,
                cx,
            ),
            bar_shift: 0.0,
            main_along: surface.1,
            main_along_offset: 0.0,
            stack_top: 0.0,
            stack_bottom: 0.0,
            empty_scroll: 0.0,
            frost: None,
            frost_wait: None,
            corners: crate::corners::HotCorners::new(
                monitor_for_corners,
                |v: &mut ShellView| &mut v.corners,
                cx,
            ),
        }
    }

    /// Instantiates plugins for the configured placement (only when it
    /// changed, so live views keep their state across unrelated edits).
    fn ensure_slots(&mut self, cfg: &ShellConfig, window: &mut Window, cx: &mut Context<Self>) {
        let generation = cx.global::<PluginRegistry>().generation;
        // Fast path (every frame): compare in place, without cloning the
        // placement lists.
        let vertical = cfg.bar().position.is_vertical();
        if let Some(placement) = &self.placement
            && placement.matches(cfg, &self.monitor, generation, &self.tabs)
        {
            // Placement membership is unchanged, but how items look can
            // still change — refresh retained hosts without rebuilding
            // plugins.
            Self::refresh_looks(self.zones.iter_mut().flatten(), cfg.bar(), cx);
            return;
        }
        let placement = Placement::new(cfg, &self.monitor, generation);
        let registry_ids: Vec<(String, bool)> = {
            let registry = cx.global::<PluginRegistry>();
            registry
                .placeable()
                .map(|m| (m.id.clone(), registry.is_enabled(&m.id, &cfg.plugins)))
                .collect()
        };
        let enabled = |id: &str| registry_ids.iter().any(|(i, e)| i == id && *e);
        let base_cx = PanelCx::for_monitor(&self.monitor);
        // Live instances are reused when a plugin stays placed.
        let mut pool: Vec<Slot> = self.zones.iter_mut().flat_map(std::mem::take).collect();
        for bar in &mut self.sides {
            pool.extend(bar.zones.iter_mut().flat_map(std::mem::take));
        }
        for (zi, ids) in placement.zones.iter().enumerate() {
            self.zones[zi] = ids
                .iter()
                .filter(|id| enabled(id))
                .filter_map(|id| Self::slot_for(id, vertical, cfg.bar().item_icon_scale(id), &mut pool, &base_cx, window, cx))
                .collect();
        }
        Self::refresh_looks(self.zones.iter_mut().flatten(), cfg.bar(), cx);
        // Side bar items always take their column form.
        for (k, ids) in placement.sides.iter().enumerate() {
            self.sides[k / 3].zones[k % 3] = ids
                .iter()
                .filter(|id| enabled(id))
                .filter_map(|id| Self::slot_for(id, true, cfg.bar().icon_scale(), &mut pool, &base_cx, window, cx))
                .collect();
        }
        let notif_id = crate::plugins::notifications::ID;
        let notif_tab = placement.notifications_tab && enabled(notif_id);
        // Cards are built when the sidebar shows them, not here.
        self.tabs.rebuild(
            &cfg.sidebar.tabs,
            &enabled,
            notif_tab.then_some(notif_id),
            notif_tab,
            &base_cx,
            cx,
        );
        if self.menu.is_none() {
            let build = cx
                .global::<PluginRegistry>()
                .get(crate::plugins::main_menu::ID)
                .map(|f| f.build.clone());
            if let Some(build) = build {
                let menu_cx = base_cx.fork();
                self.menu = mandara_plugins::guard("main menu startup", || {
                    build(window, cx, menu_cx.clone())
                })
                .and_then(|i| i.panel)
                .map(|p| (p, menu_cx));
            }
        }
        // A detached panel's plugin may have been reloaded or removed.
        if self.panel_slot != Some(DETACHED_SLOT) {
            self.detached = None;
        }
        // Slot addresses may have changed.
        self.origin = None;
        self.placement = Some(placement);
        self.applied = None;
    }

    /// A capsule id that is not on the bar must not hide the group capsules.
    fn placed_capsule<'a>(mut slots: impl Iterator<Item = &'a Slot>) -> bool {
        slots.any(|slot| slot.capsule)
    }

    /// Whether the bar that owns zone `z` is slid away.
    fn zone_bar_hidden(&self, z: usize) -> bool {
        match side_bars::zone_kind(z, self.extras.len()) {
            Some(side_bars::Zone::Main(_)) => self.autohide.is_hidden(),
            Some(side_bars::Zone::Extra(e, _)) => self.extras[e].autohide.is_hidden(),
            Some(side_bars::Zone::Side(s, _)) => self.sides[s].hidden(),
            None => false,
        }
    }

    /// Cached chips do not re-render when their bar only slides. Mark each
    /// chip and notify it when its own bar hides or comes back.
    fn sync_chip_away(&mut self, cx: &mut Context<Self>) {
        for z in 0..side_bars::zone_count(self.extras.len()) {
            let away = self.zone_bar_hidden(z);
            let Some(slots) = self.zone_mut(z) else {
                continue;
            };
            for slot in slots {
                let Some(host) = slot.host.as_ref() else {
                    continue;
                };
                if host.read(cx).away == away {
                    continue;
                }
                host.clone().update(cx, |host, cx| {
                    host.away = away;
                    let view = host.view.entity_id();
                    crate::bar::autohide::note_chip_away(view, away);
                    cx.notify();
                    gpui::App::notify(cx, view);
                });
            }
        }
    }

    /// Updates retained chip hosts when only the bar's icon scale changed.
    /// Brings the items of `bar` up to how it has them now.
    fn refresh_looks<'a>(
        slots: impl Iterator<Item = &'a mut Slot>,
        bar: &mandara_config::BarConfig,
        cx: &mut Context<Self>,
    ) {
        for slot in slots {
            slot.capsule = bar.item_has_capsule(&slot.id);
            slot.look = bar.item_look(&slot.id);
            let scale = bar.item_icon_scale(&slot.id);
            if (slot.icon_scale - scale).abs() < f32::EPSILON {
                continue;
            }
            slot.icon_scale = scale;
            if let Some(host) = &slot.host {
                host.update(cx, |host, cx| {
                    host.icon_scale = scale;
                    cx.notify();
                });
            }
        }
    }

    /// The slot showing plugin `id`: its live instance from `pool` when one
    /// was built for the same axis and plugin build, else a new one.
    fn slot_for(
        id: &str,
        vertical: bool,
        icon_scale: f32,
        pool: &mut Vec<Slot>,
        base_cx: &PanelCx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Slot> {
        let (build, generation) = cx
            .global::<PluginRegistry>()
            .get(id)
            .map(|f| (f.build.clone(), f.generation))?;
        // Reuse the live instance unless the plugin was hot-reloaded.
        if let Some(pos) = pool
            .iter()
            .position(|s| {
                s.id == id
                    && s.generation == generation
                    && s.vertical == vertical
                    && s.icon_scale == icon_scale
            })
        {
            // Its new bar says how it looks there.
            return Some(Slot { capsule: false, look: ItemLook::default(), ..pool.remove(pos) });
        }
        let panel_cx = base_cx.fork();
        // A plugin whose builder panics is skipped, not fatal.
        let instance = mandara_plugins::guard(&format!("plugin `{id}` startup"), || {
            build(window, cx, panel_cx.clone())
        })?;
        let measured = Rc::new(Cell::new(0.0));
        let measured_cross = Rc::new(Cell::new(0.0));
        let room = Rc::new(Cell::new(f32::INFINITY));
        let shell_id = cx.entity_id();
        let host = instance.bar.map(|view| {
            cx.new(|_| ChipHost {
                view,
                measured: measured.clone(),
                measured_cross: measured_cross.clone(),
                room: room.clone(),
                vertical,
                icon_scale,
                shell: shell_id,
                away: false,
            })
        });
        Some(Slot {
            id: id.to_string(),
            generation,
            host,
            panel: instance.panel,
            panel_cx,
            on_click: instance.on_click,
            on_secondary_click: instance.on_secondary_click,
            measured,
            measured_cross,
            room,
            limit: Cell::new(Some(f32::INFINITY)),
            vertical,
            icon_scale,
            capsule: false,
            look: ItemLook::default(),
            hover: SpringValue::new(0.0, SpringConfig::SNAPPY),
            hovered: false,
        })
    }

    /// Every zone's width as laid out: its slots fitted into their share
    /// of the bar ([`Self::fit_zones`]).
    fn zone_widths(&self) -> [f32; 3] {
        let m = self.metrics;
        let extents = |zone: &[Slot]| {
            zone.iter()
                .map(|s| self.slot_extent(s))
                .collect::<smallvec::SmallVec<[f32; 16]>>()
        };
        let capsules = |zone: &[Slot]| {
            zone.iter()
                .map(|s| self.slot_capsule(s))
                .collect::<smallvec::SmallVec<[bool; 16]>>()
        };
        [
            if m.zone_rows[0] < 2 {
                layout::start_zone_width_for(&extents(&self.zones[0]), &capsules(&self.zones[0]), &m)
            } else {
                layout::zone_width_for_rows(&extents(&self.zones[0]), &capsules(&self.zones[0]), &m, m.zone_rows[0])
            },
            layout::zone_width_for_rows(&extents(&self.zones[1]), &capsules(&self.zones[1]), &m, m.zone_rows[1]),
            layout::zone_width_for_rows(&extents(&self.zones[2]), &capsules(&self.zones[2]), &m, m.zone_rows[2]),
        ]
    }

    /// Fits each zone into its share of the bar ([`layout::zone_limits`]),
    /// so the zones never run into each other: a long window title is
    /// ellipsized short of the clock instead of sliding under it (issue
    /// #21). Sets every slot's limit for this frame. The notch first grows
    /// to hold its items ([`layout::notch_fit`]), so they're only squeezed
    /// once it reaches the edge. `dock`: the length of a dock between the
    /// pills, which `bar.pill_rows` makes room for.
    fn fit_zones(&mut self, dock: Option<f32>) {
        let along = if self.metrics.vertical {
            self.main_along
        } else {
            layout::bar_axes(&self.metrics, self.surface).0
        };
        let lengths: [smallvec::SmallVec<[f32; 16]>; 3] =
            std::array::from_fn(|z| self.zones[z].iter().map(|s| self.slot_length(s)).collect());
        let capsules: [smallvec::SmallVec<[bool; 16]>; 3] = std::array::from_fn(|z| {
            self.zones[z]
                .iter()
                .map(|s| self.slot_capsule(s))
                .collect()
        });
        if self.metrics.notch() {
            self.metrics.notch_fit = layout::notch_fit_for(
                &self.metrics,
                [&lengths[0], &lengths[1], &lengths[2]],
                [&capsules[0], &capsules[1], &capsules[2]],
            );
        }
        // The start zone's first item may sit in a joined rail's corner.
        if self.metrics.corner > 0.0 {
            self.metrics.corner_item = lengths[0]
                .iter()
                .zip(capsules[0].iter())
                .find(|(w, _)| **w >= 1.0)
                .map_or(0.0, |(w, capsule)| {
                    if *capsule {
                        self.metrics.chip_length_for(*w, true)
                    } else {
                        self.metrics.corner_length(*w)
                    }
                });
        }
        let (rows, fits) = layout::fit_zones(&self.metrics, along, &lengths, &capsules, dock, self.zone_rows);
        self.metrics.zone_rows = rows;
        self.zone_rows = rows;
        for (zone, fit) in self.zones.iter().zip(fits) {
            for (slot, limit) in zone.iter().zip(fit) {
                slot.limit.set(limit);
            }
        }
    }

    /// A slot's length along the bar as laid out: its content, at most its
    /// fitted limit; 0 while it is left out.
    fn slot_extent(&self, slot: &Slot) -> f32 {
        slot.limit
            .get()
            .map_or(0.0, |limit| self.slot_length(slot).min(limit))
    }

    /// A slot's content length along the bar; 0 (hidden) for content wider
    /// than a side bar (plugins without a compact column form).
    fn slot_length(&self, slot: &Slot) -> f32 {
        let m = &self.metrics;
        content_length(slot, m.vertical, m.height - m.chip_inset() * 2.0)
    }

    /// The colour of the tile under `slot`.
    fn tile_color(&self, slot: &Slot, look: &ZoneLook, placed: &crate::bar::items::Placed, palette: &MandaraPalette) -> Color {
        match slot.look.capsule.fill() {
            Some(fill) => capsule_color(fill, look.fill_strength, palette),
            None if placed.icon => look.icon_fill,
            None => look.fill,
        }
    }

    /// Whether this primary-bar slot wears its own capsule.
    fn slot_capsule(&self, slot: &Slot) -> bool {
        self.metrics.capsule_min > 0.0 && slot.capsule
    }

    fn update_targets(&mut self, cfg: &ShellConfig) {
        let widths = self.zone_widths();
        // Items that have no length yet keep the shape that is there; a bar
        // without any (the last one was hidden) lets it go.
        let unmeasured = widths.iter().all(|w| *w <= 0.0) && self.zones.iter().any(|zone| !zone.is_empty());
        if unmeasured || self.surface.0 < 1.0 {
            return;
        }
        let pos = cfg.bar().position;
        let along_for_key = if self.metrics.vertical {
            self.main_along
        } else {
            self.surface.0
        };
        let key = layout_key(widths, self.metrics, self.surface, along_for_key);
        if self.applied.as_ref() == Some(&key) {
            return;
        }
        // Switching edges jumps rather than flying the pills across the screen.
        let first = self
            .applied
            .as_ref()
            .is_none_or(|k| k.metrics.position != pos);
        // Geometry is computed for a top bar, then mirrored for a bottom one
        // (transposed for a side bar). A vertical bar's length stops between
        // the extra bars stacked above and below it.
        let along = if self.metrics.vertical {
            self.main_along
        } else {
            layout::bar_axes(&self.metrics, self.surface).0
        };
        let geo: BarGeometry = layout::compute(&self.metrics, along, widths);
        let surface = self.surface;
        for (s, t) in self.groups.iter_mut().zip(geo.pills) {
            s.set_target(layout::orient(pos, t, surface));
        }
        self.backdrop
            .set_target(layout::orient(pos, geo.backdrop, surface));
        self.pill_radius.set_target(geo.pill_radius);
        self.pill_alpha
            .set_target(if geo.separate_pills { 1.0 } else { 0.0 });
        if first {
            for s in &mut self.groups {
                s.snap_to_target();
            }
            self.backdrop.snap_to_target();
            self.pill_radius.snap_to_target();
            self.pill_alpha.snap_to_target();
        }
        self.applied = Some(key);
    }

    /// The room between the pills of the bar at the bottom edge, for a dock
    /// that shares it: none while no dock may.
    fn inline_span(&mut self, cfg: &ShellConfig) -> Option<crate::bar::gaps::InlineSpan> {
        for (held, spring) in self.held_pills.iter_mut().zip(&self.groups) {
            *held = crate::bar::gaps::held_extent(
                *held,
                spring.value(),
                spring.target(),
                spring.is_animating(),
            );
        }
        if !cfg.dock.share_bar_edge {
            return None;
        }
        let (id, bar) = cfg.bottom_edge_bar(&self.monitor)?;
        let (pills, layout) = if cfg.bars.primary_id() == Some(id) {
            (self.held_pills, self.metrics.layout)
        } else {
            let extra = self.extras.iter().find(|e| e.id == id)?;
            (
                extra.geometry.pills.map(|p| self.extra_rect(extra, p)),
                extra.metrics.layout,
            )
        };
        crate::bar::gaps::compute_inline_span(
            pills,
            self.surface.0,
            bar.position,
            layout,
            bar.center.iter().all(|id| id.trim().is_empty()),
            !crate::bar::autohide::reserves(bar),
        )
    }

    /// Chip rects of every visible slot in a zone, from the zone's animated
    /// bounds.
    fn slot_rects(&self, zone: usize) -> SlotRects {
        match zone_kind(zone, self.extras.len()) {
            Some(Zone::Side(..)) => self.side_slot_rects(zone),
            Some(Zone::Extra(e, g)) => self.extra_slot_rects(e, g),
            Some(Zone::Main(g)) => self.main_slot_rects(g),
            None => SlotRects::new(),
        }
    }

    /// Chip rects of main bar group `zone`.
    fn main_slot_rects(&self, zone: usize) -> SlotRects {
        let m = &self.metrics;
        let g = self.groups[zone].value();
        if m.vertical {
            // Solved in bar space (as a top edge frame), then transposed. A
            // vertical bar's length stops between the extra bars stacked
            // above and below it. The top-stack offset is applied on the
            // screen's along-edge after orient — adding it in bar-space y
            // would shift chips sideways off a left/right bar.
            let along = self.main_along;
            let gb = layout::unorient(m.position, g, self.surface);
            let inset = m.chip_inset();
            let (y, h) = (
                f32::from(m.frame(along).origin.y) + inset,
                m.height - inset * 2.0,
            );
            let mut x = f32::from(gb.origin.x);
            let offset = self.main_along_offset;
            return self.zones[zone]
                .iter()
                .map(|slot| {
                    let w = self.slot_extent(slot);
                    if w < 1.0 {
                        return None;
                    }
                    let chip_w = m.chip_length_for(w, self.slot_capsule(slot));
                    let r = Bounds {
                        origin: point(px(x), px(y)),
                        size: size(px(chip_w), px(h)),
                    };
                    x += chip_w + m.chip_gap;
                    let mut screen = layout::orient(m.position, r, self.surface);
                    screen.origin.y += px(offset);
                    Some(screen)
                })
                .collect();
        }
        let floating = !m.attached();
        let inset = if floating { m.pill_inset() } else { 0.0 };
        if m.zone_rows[zone] >= 2 {
            let extents: layout::PerItem<f32> = self.zones[zone].iter().map(|s| self.slot_extent(s)).collect();
            let capsules: layout::PerItem<bool> = self.zones[zone].iter().map(|s| self.slot_capsule(s)).collect();
            let g = Bounds { origin: point(g.origin.x, g.origin.y + px(self.bar_shift)), ..g };
            return layout::two_row_slots(m, zone, &g, &extents, &capsules, false);
        }
        let (y, h) = if floating {
            (
                f32::from(g.origin.y) + m.pill_inset() + self.bar_shift,
                f32::from(g.size.height) - m.pill_inset() * 2.0,
            )
        } else {
            // The frame's bar-side edge: the band's start (top bar) or its
            // end less the frame (bottom bar).
            let (band_y, band_h) = layout::reserved_band(m, self.surface.1);
            let frame_y = if m.position == BarPosition::Bottom {
                band_y + band_h - m.height - if m.floating_frame { m.edge_gap } else { 0.0 }
            } else {
                f32::from(m.frame(self.surface.0).origin.y)
            };
            (
                frame_y + m.chip_inset() + self.bar_shift,
                m.height - m.chip_inset() * 2.0,
            )
        };
        let mut x = inset;
        // The start zone's first item in a joined rail's corner, at its
        // corner length; the rest start clear of the rail.
        let mut corner = zone == 0 && m.corner_holds_item();
        self.zones[zone]
            .iter()
            .map(|slot| {
                let w = self.slot_extent(slot);
                if w < 1.0 {
                    return None;
                }
                let in_corner = std::mem::take(&mut corner);
                let chip_w = if in_corner {
                    m.corner_item
                } else {
                    m.chip_length_for(w, self.slot_capsule(slot))
                };
                let r = m.slot_rect(&g, x, y, chip_w, h);
                x += chip_w + m.chip_gap + if in_corner { m.corner_gap() } else { 0.0 };
                Some(r)
            })
            .collect()
    }

    /// Instantiates the plugin of a requested panel that isn't in the bar.
    fn ensure_detached(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .shell
            .read(cx)
            .panel_on(&self.monitor)
            .map(str::to_string)
        else {
            return;
        };
        if id == crate::plugins::main_menu::ID
            || self.find_slot(&id).is_some()
            || self.detached.as_ref().is_some_and(|(d, _, _)| *d == id)
        {
            return;
        }
        // A different detached panel is requested while one is shown (or
        // still animating closed): replace it in place. The drawer then
        // morphs from the old panel's rect to the new one, like switching
        // between bar panels. (Waiting for the old one to finish closing
        // left nothing to re-render once it settled, so the new panel never
        // appeared.)
        let enabled = {
            let cfg = crate::state::config(cx).read(cx).snapshot();
            cx.global::<PluginRegistry>().is_enabled(&id, &cfg.plugins)
        };
        let Some(build) = cx
            .global::<PluginRegistry>()
            .get(&id)
            .map(|f| f.build.clone())
            .filter(|_| enabled)
        else {
            return;
        };
        let panel_cx = PanelCx::for_monitor(&self.monitor);
        let pcx = panel_cx.clone();
        if let Some(panel) =
            mandara_plugins::guard(&format!("plugin `{id}` panel"), || build(window, cx, pcx))
                .and_then(|i| i.panel)
        {
            self.detached = Some((id, panel, panel_cx));
        } else {
            // No panel, or it failed: the shell no longer says one is open,
            // and it isn't built again on every frame.
            self.shell.clone().update(cx, |s, cx| {
                if s.panel.as_deref() == Some(id.as_str()) {
                    s.set_panel(None, cx);
                }
            });
        }
    }

    /// Where `id` is placed: the main bar first, then the side bars and the
    /// extra bars.
    fn find_slot(&self, id: &str) -> Option<(usize, usize)> {
        (0..zone_count(self.extras.len())).find_map(|z| {
            self.zone(z)?
                .iter()
                .position(|s| s.id == id)
                .map(|i| (z, i))
        })
    }

    /// The slot `id`'s panel opens from: the chip just clicked when it
    /// shows `id` (a plugin may sit in the bar and a side bar), else its
    /// first placement with a panel.
    fn panel_slot_for(&self, id: &str) -> Option<(usize, usize)> {
        let has_panel = |(z, i): (usize, usize)| {
            self.zone(z)
                .and_then(|zn| zn.get(i))
                .is_some_and(|s| s.id == id && s.panel.is_some())
        };
        // Placed twice: the item the pointer rests on or was clicked in.
        let at_item = self.panel_item.and_then(|item| {
            (0..zone_count(self.extras.len())).find_map(|z| {
                let i = self.slot_rects(z).iter().enumerate().position(|(i, r)| {
                    has_panel((z, i)) && r.is_some_and(|r| r.contains(&item.center()))
                })?;
                Some((z, i))
            })
        });
        at_item.or(self.origin.filter(|o| has_panel(*o))).or_else(|| {
            (0..zone_count(self.extras.len())).find_map(|z| {
                self.zone(z)?
                    .iter()
                    .position(|s| s.id == id && s.panel.is_some())
                    .map(|i| (z, i))
            })
        })
    }

    /// Where a panel comes out of its bar item: the whole item, or the part
    /// of it the panel was opened at, as deep as the item.
    ///
    /// An item that leaves the bar while its panel is open (it grew too wide
    /// for it, or a full bar left it out) keeps the panel where it was: the
    /// panel is what you are using.
    fn panel_chip(&self, slot: (usize, usize)) -> Option<Bounds<Pixels>> {
        let open = self.panel_visible && self.panel_slot == Some(slot);
        match self.shown_panel_chip(slot) {
            Some(chip) => {
                if open {
                    self.panel_home.set(Some((slot, chip)));
                }
                Some(chip)
            }
            None => self.panel_home.get().filter(|(home, _)| open && *home == slot).map(|(_, chip)| chip),
        }
    }

    /// [`Self::panel_chip`] of an item that is on the bar.
    fn shown_panel_chip(&self, (z, i): (usize, usize)) -> Option<Bounds<Pixels>> {
        let mut chip = self.slot_rects(z).get(i).copied().flatten()?;
        // A panel hangs from the whole height of a pill with two rows, clear
        // of the other row.
        let pill = match zone_kind(z, self.extras.len()) {
            Some(Zone::Main(g)) if self.metrics.zone_rows[g] >= 2 => {
                let pill = self.groups[g].value();
                Some(Bounds { origin: point(pill.origin.x, pill.origin.y + px(self.bar_shift)), ..pill })
            }
            Some(Zone::Extra(e, g)) if self.extras[e].metrics.zone_rows[g] >= 2 => {
                Some(self.extra_rect(&self.extras[e], self.extras[e].geometry.pills[g]))
            }
            _ => None,
        };
        if let Some(pill) = pill {
            chip.origin.y = pill.origin.y;
            chip.size.height = pill.size.height;
        }
        let Some(item) = self.panel_item else {
            return Some(chip);
        };
        Some(part_of(chip, item, self.zone_metrics(z).vertical))
    }

    /// The metrics of the bar a panel slot opens from.
    fn slot_metrics(&self, (z, _): (usize, usize)) -> Metrics {
        self.zone_metrics(z)
    }

    /// The plugin a panel slot shows.
    fn slot_plugin(&self, (z, i): (usize, usize)) -> Option<&str> {
        if z == MENU_SLOT.0 {
            Some(crate::plugins::main_menu::ID)
        } else if z == DETACHED_SLOT.0 {
            self.detached.as_ref().map(|(id, _, _)| id.as_str())
        } else {
            self.zone(z)?.get(i).map(|s| s.id.as_str())
        }
    }

    /// The open docked panel's current rect, when it is `id`'s.
    pub(crate) fn shown_rect(&self, id: &str) -> Option<Bounds<Pixels>> {
        let slot = self.panel_slot.filter(|_| self.panel_visible)?;
        (self.slot_plugin(slot)? == id).then(|| self.panel.value())
    }

    fn capture_for(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::panel_capture::Capture> {
        if self
            .panel_capture
            .as_ref()
            .is_none_or(|(current, _)| current != id)
        {
            let state = crate::panel_capture::Owner::new(self.monitor.clone(), cx);
            self.panel_capture = Some((id.to_string(), state));
        }
        self.panel_capture
            .as_ref()
            .expect("capture owner was created")
            .1
            .state
            .clone()
    }

    pub(crate) fn capture_panel(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Result<async_channel::Receiver<Result<String, String>>, String> {
        let bounds = self
            .shown_rect(id)
            .ok_or_else(|| mandara_i18n::t("The panel is not visible").to_string())?;
        let state = self.capture_for(id, cx);
        crate::panel_capture::start(&state, bounds, self.surface, cx)
    }

    /// `id`'s chip in the bar, when it is placed and visible.
    pub(crate) fn chip_rect(&self, id: &str) -> Option<Bounds<Pixels>> {
        let (z, i) = self.find_slot(id)?;
        self.slot_rects(z).get(i).copied().flatten()
    }

    /// Where `id`'s panel rests when open in the bar with content of
    /// `size` (under its chip, or at the bar's centre without one).
    pub(crate) fn dock_target(
        &self,
        cfg: &ShellConfig,
        id: &str,
        size: gpui::Size<Pixels>,
    ) -> Option<Bounds<Pixels>> {
        let slot = self
            .find_slot(id)
            .filter(|_| self.chip_rect(id).is_some())
            .unwrap_or(DETACHED_SLOT);
        self.rects_sized(cfg, slot, size)
            .map(|(_, expanded)| expanded)
    }

    fn panel_spec(&self, (z, i): (usize, usize)) -> Option<&PanelSpec> {
        if z == MENU_SLOT.0 {
            self.menu.as_ref().map(|(p, _)| p)
        } else if z == DETACHED_SLOT.0 {
            self.detached.as_ref().map(|(_, p, _)| p)
        } else {
            self.zone(z)?.get(i)?.panel.as_ref()
        }
    }

    /// What the open panel shares with its plugin.
    fn open_panel_cx(&self) -> Option<&PanelCx> {
        let slot @ (z, i) = self.panel_slot?;
        if slot == MENU_SLOT {
            self.menu.as_ref().map(|(_, cx)| cx)
        } else if slot == DETACHED_SLOT {
            self.detached.as_ref().map(|(_, _, cx)| cx)
        } else {
            Some(&self.zone(z)?.get(i)?.panel_cx)
        }
    }

    /// Collapsed and expanded rects of a panel, in surface coordinates. The
    /// geometry is solved top-oriented and mirrored for a bottom bar, so the
    /// panel springs upward from it.
    fn panel_rects(
        &self,
        cfg: &ShellConfig,
        slot: (usize, usize),
    ) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let target = self.panel_spec(slot)?.size.get();
        self.rects_sized(cfg, slot, target)
    }

    /// [`Self::panel_rects`] for content of `target` size.
    fn rects_sized(
        &self,
        cfg: &ShellConfig,
        (z, i): (usize, usize),
        target: gpui::Size<Pixels>,
    ) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        match zone_kind(z, self.extras.len()) {
            Some(Zone::Side(..)) => return self.side_panel_rects(cfg, (z, i), target),
            Some(Zone::Extra(e, _)) => return self.extra_panel_rects(cfg, e, (z, i), target),
            _ => {}
        }
        let m = &self.metrics;
        let (pos, surface) = (m.position, self.surface);
        let (mut along, away) = layout::bar_axes(m, surface);
        if m.vertical {
            along = self.main_along;
        }
        // Vertical bars lay out in a span that starts after the top stack;
        // measured chips / menu anchors carry that screen offset. Synthetic
        // detached anchors are created in the same screen frame so the
        // translate below stays uniform.
        let along_offset = if m.vertical {
            self.main_along_offset
        } else {
            0.0
        };
        // The originating chip, top-oriented (bar space for a side bar).
        let chip_screen = if z == MENU_SLOT.0 || z == DETACHED_SLOT.0 {
            let x = if z == MENU_SLOT.0 {
                self.menu_anchor
            } else {
                along / 2.0 + along_offset
            };
            Bounds {
                origin: point(
                    px(x - ANCHOR_CHIP_W_PX / 2.0),
                    px(f32::from(m.frame(along).origin.y) + m.chip_inset()),
                ),
                // As deep as the bar's pills: clear of a second row too.
                size: size(px(ANCHOR_CHIP_W_PX), px(m.pill_height(m.max_zone_rows()) - m.chip_inset() * 2.0)),
            }
        } else {
            layout::unorient(pos, self.panel_chip((z, i))?, surface)
        };
        // Beside a side bar the screen frame takes the far edge. Bars
        // stacked inside this one on the same edge (`main_panel_clear`) take
        // their depth out of the room too, so the panel's height cap keeps it
        // on screen after it moves past them.
        let free_h = (away
            - layout::exclusive_zone(m)
            - m.screen_frame
            - self.main_panel_clear)
            .max(f32::EPSILON);
        // Translate into the bounded span for the solve; Morph still opens
        // from the screen-space chip so start and end share a frame.
        let chip = if along_offset != 0.0 {
            Bounds {
                origin: point(chip_screen.origin.x - px(along_offset), chip_screen.origin.y),
                size: chip_screen.size,
            }
        } else {
            chip_screen
        };
        let expanded = layout::dashboard_rect(m, chip, target, along, free_h);
        // Never under an open sidebar (#62): beside it, or over it when
        // there's no room. (A side bar's panels grow across the screen,
        // toward the sidebar: those are only drawn over it.)
        let expanded = match self.open_sidebar_span(cfg) {
            Some(side) if !m.vertical => layout::clear_of_sidebar(m, expanded, side, along),
            _ => expanded,
        };
        // Clear the bars inside this one on the same edge; restore the along
        // offset for vertical bars.
        let expanded = Bounds {
            origin: point(
                expanded.origin.x + px(along_offset),
                expanded.origin.y + px(self.main_panel_clear),
            ),
            size: expanded.size,
        };
        let collapsed = layout::start_rect(m, cfg.panels.animation, chip_screen, expanded);
        Some((
            layout::orient(pos, collapsed, surface),
            layout::orient(pos, expanded, surface),
        ))
    }

    /// Each extra bar's own reveal strip (while hidden) or hover band
    /// (while shown), so `[bars.<id>.auto_hide]` works like the primary's.
    fn extra_autohide_layers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let surface = self.surface;
        for i in 0..self.extras.len() {
            let extra = &self.extras[i];
            if !extra.on {
                continue;
            }
            let mode = crate::bar::autohide::mode_for(
                &extra.bar,
                crate::bar::autohide::hidden_by_command(),
            );
            if mode == mandara_config::desktop::AutoHideMode::Never {
                continue;
            }
            let bottom = extra.metrics.position == BarPosition::Bottom;
            let depth = layout::exclusive_zone(&extra.metrics) + extra.bar.window_gap();
            let top = if bottom {
                surface.1 - extra.offset - depth
            } else {
                extra.offset
            };
            let delay = Duration::from_millis(extra.bar.auto_hide.delay_ms);
            let bar_id = extra.id.clone();
            let moved = cx.listener(move |this: &mut ShellView, _: &MouseMoveEvent, _, cx| {
                let Some(bar) = this.extras.iter_mut().find(|e| e.id == bar_id) else {
                    return;
                };
                // Cancel a pending hide when the pointer returns: hovering
                // stays true until the timer fires, so also watch hide_task.
                if !bar.autohide.hovering() || bar.hide_task.is_some() {
                    bar.autohide.set_hovering(true);
                    bar.hide_task = None;
                    cx.notify();
                }
            });
            let bar_id_leave = extra.id.clone();
            let left = cx.listener(move |this: &mut ShellView, hovered: &bool, _, cx| {
                if *hovered {
                    return;
                }
                let Some(bar) = this.extras.iter_mut().find(|e| e.id == bar_id_leave) else {
                    return;
                };
                if bar.hide_task.is_some() {
                    return;
                }
                let id = bar_id_leave.clone();
                bar.hide_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(bar) = this.extras.iter_mut().find(|e| e.id == id) {
                            bar.autohide.set_hovering(false);
                            bar.hide_task = None;
                        }
                        cx.notify();
                    });
                }));
            });
            let el = if extra.autohide.is_hidden() {
                div()
                    .id(("extra-bar-strip", i))
                    .absolute()
                    .left_0()
                    .top(px(if bottom { surface.1 - EDGE_STRIP } else { 0.0 }))
                    .w(px(surface.0))
                    .h(px(EDGE_STRIP))
                    .on_mouse_move(moved)
                    .on_hover(left)
                    .child(self.mask.region())
            } else {
                div()
                    .id(("extra-bar-band", i))
                    .absolute()
                    .left_0()
                    .top(px(top))
                    .w(px(surface.0))
                    .h(px(depth))
                    .on_mouse_move(moved)
                    .on_hover(left)
            };
            out.push(el.into_any_element());
        }
        out
    }

    /// Collapsed and expanded rects of a panel opened from extra bar `e`:
    /// the same top-oriented geometry, cleared past every bar stacked on
    /// that edge.
    fn extra_panel_rects(
        &self,
        cfg: &ShellConfig,
        e: usize,
        (z, i): (usize, usize),
        target: gpui::Size<Pixels>,
    ) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let bar = self.extras.get(e)?;
        let m = &bar.metrics;
        let (pos, surface) = (m.position, self.surface);
        let along = bar.along;
        let away = if m.vertical { surface.0 } else { surface.1 };
        let chip = layout::unorient(pos, self.panel_chip((z, i))?, surface);
        // Past the bars inside this one on the same edge. Capacity always
        // excludes this bar's stack offset (a floating chip already sits at
        // `bar.offset`, but its free height must still leave room below).
        // Attached panels ignore the chip's away-edge and hang from
        // `bar_far_edge`, so the offset is added back only for them.
        let clear = bar.panel_clear;
        let free_h = (away
            - layout::exclusive_zone(m)
            - m.screen_frame
            - clear
            - bar.offset)
            .max(f32::EPSILON);
        let stack_origin = if m.attached() { bar.offset } else { 0.0 };
        // Vertical: chips carry the top-stack along offset; solve in the
        // bounded span, then restore. Morph keeps the screen-space chip.
        let along_offset = if m.vertical { bar.along_offset } else { 0.0 };
        let chip_screen = chip;
        let chip = if along_offset != 0.0 {
            Bounds {
                origin: point(chip_screen.origin.x - px(along_offset), chip_screen.origin.y),
                size: chip_screen.size,
            }
        } else {
            chip_screen
        };
        let expanded = layout::dashboard_rect(m, chip, target, along, free_h);
        let expanded = match self.open_sidebar_span(cfg) {
            Some(side) if !m.vertical => layout::clear_of_sidebar(m, expanded, side, along),
            _ => expanded,
        };
        let expanded = Bounds {
            origin: point(
                expanded.origin.x + px(along_offset),
                expanded.origin.y + px(clear + stack_origin),
            ),
            size: expanded.size,
        };
        let collapsed = layout::start_rect_stacked(
            m,
            cfg.panels.animation,
            chip_screen,
            expanded,
            stack_origin,
        );
        Some((
            layout::orient(pos, collapsed, surface),
            layout::orient(pos, expanded, surface),
        ))
    }

    /// Where the sidebar rests once open, across the surface, while it is
    /// open (or opening) on this output; `None` while it is closed.
    fn open_sidebar_span(&self, cfg: &ShellConfig) -> Option<(f32, f32)> {
        if self.sidebar.target() < 0.5 {
            return None;
        }
        let m = &self.metrics;
        let width = ranges::SIDEBAR_WIDTH.clamp(
            cfg.sidebar.width,
            mandara_config::defaults::SIDEBAR_WIDTH_PX,
        );
        let right = cfg.sidebar_on_right();
        let beside_bar = if m.vertical && (m.position == BarPosition::Right) == right {
            layout::exclusive_zone(m)
        } else {
            0.0
        };
        Some(layout::sidebar_span(
            self.surface.0,
            width,
            cfg.sidebar.look.inset_with(cfg.bar()),
            beside_bar,
            right,
        ))
    }

    /// A right-click on empty bar space at `at` (surface px): the main menu
    /// there, another menu, or nothing (`bar.right_click`).
    fn bar_right_click(
        &mut self,
        at: gpui::Point<Pixels>,
        position: BarPosition,
        bar: &mandara_config::BarConfig,
        cx: &mut Context<Self>,
    ) {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        match bar.right_click {
            mandara_config::surfaces::BarRightClick::None => {}
            mandara_config::surfaces::BarRightClick::DesktopMenu => {
                // The bar's surface starts at the output's top, or ends at its
                // bottom (a bottom bar).
                let (_, out_h) = crate::plugins::dock::output_size(&self.monitor, cx);
                let dy = if position == BarPosition::Bottom {
                    out_h - self.surface.1
                } else {
                    0.0
                };
                crate::desktop_menu::open(&self.monitor, (x, y + dy), cx);
            }
            mandara_config::surfaces::BarRightClick::MainMenu => {
                let along = if position.is_vertical() { y } else { x };
                toggle_main_menu(&self.monitor, along, cx);
            }
            mandara_config::surfaces::BarRightClick::Menu => {
                let (_, out_h) = crate::plugins::dock::output_size(&self.monitor, cx);
                let dy = if position == BarPosition::Bottom {
                    out_h - self.surface.1
                } else {
                    0.0
                };
                crate::bar_menu::open_bar(&self.monitor, (x, y + dy), position.is_vertical(), cx);
            }
        }
    }

    /// Where a right-click at `at` (output px) on this bar's output, `output`
    /// px big, falls along the bar: `Some` in the strip the bar takes along
    /// its edge while the bar shows ([`layout::band_hit`], with the metrics
    /// this frame already resolved), `None` elsewhere or while it is slid
    /// away.
    pub(crate) fn gap_hit(&self, output: (f32, f32), at: (f32, f32)) -> Option<f32> {
        if self.autohide.is_hidden() {
            return None;
        }
        layout::band_hit(&self.metrics, output, at)
    }

    /// The main menu's frosted wallpaper, decoded and ready to draw: `None`
    /// without a wallpaper Mandara can read, or while the copy is still
    /// being made (a redraw is scheduled) or decoded (GPUI redraws this view
    /// when it is).
    fn menu_frost(
        &mut self,
        cfg: &ShellConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let wall = mandara_config::desktop::effective_wallpaper(
            cfg.wallpaper.path.as_ref(),
            &cfg.wallpaper.variants,
            Some(&self.monitor),
            cfg.theme.mode.is_dark(),
        )?;
        // The last copy stays while one with another strength is on its way,
        // so moving the slider never flashes the menu solid.
        let last = self.frost.as_ref().filter(|frost| frost.wall == wall).map(|frost| frost.image.clone());
        match crate::wallpaper::frosted(&wall, cfg.panels.glass_blur()) {
            crate::wallpaper::Frost::Ready(path) => match window
                .use_asset::<gpui::ImgResourceLoader>(&gpui::Resource::Path(path.as_path().into()), cx)
            {
                Some(Ok(image)) => {
                    let range = match &self.frost {
                        Some(last) if std::sync::Arc::ptr_eq(&last.image, &image) => last.range,
                        _ => gray_range(&image),
                    };
                    let shown = ShownFrost { wall, path, image: image.clone(), range };
                    let path = shown.path.clone();
                    if let Some(old) = self.frost.replace(shown).filter(|old| old.path != path) {
                        crate::image_cache::evict_path(&old.path, window, cx);
                    }
                    Some(image)
                }
                Some(Err(_)) => {
                    // Another display's newer copy took its place on disk:
                    // it is made again on the next frame that needs it.
                    if !path.is_file() {
                        crate::image_cache::forget_failed(&path, cx);
                    }
                    last
                }
                None => last,
            },
            crate::wallpaper::Frost::Making => {
                if self.frost_wait.is_none() {
                    self.frost_wait = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(FROST_RETRY).await;
                        let _ = this.update(cx, |this, cx| {
                            this.frost_wait = None;
                            cx.notify();
                        });
                    }));
                }
                last
            }
            crate::wallpaper::Frost::Unavailable => None,
        }
    }

    /// A middle click on empty bar space: `bar.middle_click`.
    fn bar_middle_click(&mut self, bar: &mandara_config::BarConfig, cx: &mut Context<Self>) {
        let corner = bar.middle_click.clone();
        crate::state::on_bar(&self.monitor, cx, |cx| crate::corners::run(corner.action, &corner.command, cx));
    }

    /// Scrolling over empty bar space: `bar.scroll` (one workspace or
    /// volume step per wheel notch; touchpads add up to a notch first).
    fn bar_scroll(
        &mut self,
        e: &gpui::ScrollEvent,
        bar: &mandara_config::BarConfig,
        cx: &mut Context<Self>,
    ) {
        use mandara_config::surfaces::BarScrollAction;
        let action = bar.scroll;
        if action == BarScrollAction::None {
            return;
        }
        // Up: the previous workspace / louder.
        let Some(up) = take_scroll_step(&mut self.empty_scroll, scroll_notches(e)) else {
            return;
        };
        match action {
            BarScrollAction::Workspaces => {
                if let Err(err) = crate::plugins::workspaces::step(&self.monitor, !up, cx) {
                    tracing::warn!("bar scroll: {err}");
                }
            }
            BarScrollAction::Volume => crate::plugins::audio::nudge_volume(up, cx),
            BarScrollAction::None => {}
        }
    }

    fn update_panel(&mut self, cfg: &ShellConfig, cx: &App) {
        let state = self.shell.read(cx);
        if state.snap_open.is_none() {
            self.landed = None;
        }
        // (A closing panel keeps folding back into its own part.)
        if state.panel_on(&self.monitor).is_some() {
            self.panel_item = state.panel_item();
        }
        let wanted = match state.panel_on(&self.monitor) {
            Some(id) if id == crate::plugins::main_menu::ID && self.menu.is_some() => {
                // (Along the bar: x, or y beside a side bar.)
                self.menu_anchor = state.panel_anchor.unwrap_or(if self.metrics.vertical {
                    self.main_along / 2.0 + self.main_along_offset
                } else {
                    layout::bar_axes(&self.metrics, self.surface).0 / 2.0
                });
                Some(MENU_SLOT)
            }
            Some(id) => self.panel_slot_for(id).or_else(|| {
                self.detached
                    .as_ref()
                    .filter(|(d, _, _)| d == id)
                    .map(|_| DETACHED_SLOT)
            }),
            None => None,
        };
        match wanted {
            Some(slot) => {
                let Some((collapsed, expanded)) = self.panel_rects(cfg, slot) else {
                    return;
                };
                // A floating card just docked here: open where it landed.
                let landed = state.snap_open != self.landed
                    && state.snap_open.as_ref().is_some_and(|(id, out)| {
                        *out == self.monitor && self.slot_plugin(slot) == Some(id.as_str())
                    });
                if landed {
                    self.landed = state.snap_open.clone();
                }
                // The previous panel popped out into a card: no morph from it.
                let left_floating = self
                    .panel_slot
                    .and_then(|s| self.slot_plugin(s))
                    .is_some_and(|id| crate::floating::is_floating(id, cx));
                if !self.panel_visible || landed {
                    self.panel
                        .snap_to(if landed { expanded } else { collapsed });
                    self.panel_visible = true;
                    self.panel_hovered = false;
                    self.tab_hovered = false;
                    self.panel_entered = false;
                    self.panel_committed = false;
                    self.panel_shadow.clear();
                    // A close scheduled for the previous panel must never
                    // hit the one just opened.
                    self.leave_task = None;
                    // Docked on purpose: it stays until dismissed.
                    self.panel_committed = landed;
                } else if self.panel_slot != Some(slot) {
                    if left_floating {
                        self.panel.snap_to(collapsed);
                    }
                    self.panel_entered = false;
                    self.panel_committed = false;
                    self.panel_shadow.clear();
                    self.leave_task = None;
                } else if self.panel.target() != expanded && !self.panel.is_animating() {
                    // The resting panel's content changed size: remember
                    // where it rested, so it shrinking away from a resting
                    // pointer never reads as the user leaving it.
                    self.panel_shadow
                        .resized(rect_of(self.panel.target()), rect_of(expanded));
                }
                self.panel_slot = Some(slot);
                let from = self.panel.value().size;
                if self.panel.set_target(expanded) {
                    self.panel_from = from;
                }
            }
            None if self.panel_visible => {
                // Popped out into a floating card, which lifts off it, or
                // closed for a screenshot: the docked panel goes at once
                // instead of folding back.
                if state.panel_close_at_once
                    || self
                        .panel_slot
                        .and_then(|s| self.slot_plugin(s))
                        .is_some_and(|id| crate::floating::is_floating(id, cx))
                {
                    self.panel_visible = false;
                    self.panel_slot = None;
                }
                // Closing: forget hover/commit state and any pending close,
                // so reopening (even the same panel) starts clean.
                self.panel_entered = false;
                self.panel_hovered = false;
                self.tab_hovered = false;
                self.panel_committed = false;
                self.panel_shadow.clear();
                self.leave_task = None;
                // It folds back into the bar in one motion: an exit target
                // lands on the bar and stays there, where the open spring
                // would swing past it and grow back out for a moment.
                if let Some(slot) = self.panel_slot
                    && let Some((collapsed, _)) = self.panel_rects(cfg, slot)
                {
                    self.panel.set_exit_target(collapsed);
                }
            }
            None => {}
        }
    }

    /// Compare the animated bounds with this slot's collapsed and expanded geometry.
    fn panel_progress(&self, cfg: &ShellConfig) -> f32 {
        match (self.panel_visible, self.panel_slot) {
            (true, Some(slot)) => self
                .panel_rects(cfg, slot)
                .map(|(c, e)| {
                    layout::morph_progress_on(&self.slot_metrics(slot), self.panel.value(), c, e)
                })
                .unwrap_or(0.0),
            _ => 0.0,
        }
    }

    /// Advances every spring; returns whether another frame is needed.
    fn step(
        &mut self,
        dt: f32,
        panel_open: bool,
        motion: &mandara_config::motion::SurfaceMotion,
    ) -> bool {
        let _bar_motion = mandara_core::spring::MotionScope::new(
            mandara_config::motion::surface_speed(motion.bar),
        );
        let mut animating = false;
        for s in &mut self.groups {
            // (And the frame after the last: the dock gets the room a pill
            // leaves once it rests.)
            animating |= s.is_animating() | s.step(dt);
        }
        for zone in &mut self.zones {
            for slot in zone {
                slot.hover.set_target(if slot.hovered { 1.0 } else { 0.0 });
                animating |= slot.hover.step(dt);
            }
        }
        for extra in &mut self.extras {
            for zone in &mut extra.zones {
                for slot in zone {
                    slot.hover.set_target(if slot.hovered { 1.0 } else { 0.0 });
                    animating |= slot.hover.step(dt);
                }
            }
        }
        animating |= self.backdrop.step(dt);
        animating |= self.soft_dim.step(dt);
        animating |= self.pill_radius.step(dt);
        animating |= self.pill_alpha.step(dt);
        {
            let _scope = mandara_core::spring::MotionScope::new(
                mandara_config::motion::surface_speed(motion.sidebar),
            );
            animating |= step_spring(&mut self.sidebar, self.sidebar_custom, dt);
            animating |= self.tabs.step(dt);
        }
        animating |= self.autohide.step(dt);
        for extra in &mut self.extras {
            animating |= extra.autohide.step(dt);
        }
        animating |= self.step_sides(dt);
        let _panel_motion = mandara_core::spring::MotionScope::new(
            mandara_config::motion::surface_speed(motion.panels),
        );
        animating |= self.tab.step(dt);
        if self.panel_visible {
            let moving = step_spring(&mut self.panel, self.panel_custom, dt);
            animating |= moving;
            // Measurement only (`RUST_LOG=mandara::panel_morph=trace`): the
            // animated panel rect per frame, to check the morph's path.
            tracing::trace!(target: "mandara::panel_morph", open = panel_open, moving, bounds = ?self.panel.value(), "panel frame");
            if !moving && !panel_open {
                self.panel_visible = false;
                self.panel_slot = None;
            }
        }
        animating
    }

    /// A panel's frames (a calendar, a process list) grow this window's layout
    /// tree, scene lists and dispatch tree to their largest size, and those
    /// stay at it for the bar's tiny frames afterwards (~2 MiB per output
    /// measured after opening the Clock, Language and Resources panels).
    /// Gives the room back once no panel shows and the sidebar is closed,
    /// [`crate::sidebar_tabs::RELEASE_AFTER`] after the panel finished
    /// closing, so a quick reopen keeps it; the next opening grows it again.
    fn release_panel_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel_visible {
            self.frames_grew = true;
            self.frames_release = None;
        } else if self.frames_grew && self.frames_release.is_none() {
            self.frames_grew = false;
            self.frames_release = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(crate::sidebar_tabs::RELEASE_AFTER)
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.frames_release = None;
                    if this.panel_visible || this.sidebar.value() > HIDDEN_EPSILON {
                        // Still in use: the next frame without a panel tries again.
                        this.frames_grew = true;
                    } else {
                        window.shrink_frame_buffers(cx);
                    }
                });
            }));
        }
    }

    /// Closes the panel shortly after the pointer leaves, unless it comes
    /// back. Losing the hover is not proof of leaving: GPUI drops it after
    /// any key press until the pointer moves again, under a child that
    /// occludes, and on a stale exit, all with the pointer still on the
    /// panel. So the close waits until the pointer is really off it.
    fn schedule_panel_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // How long the pointer may be away before a hover-opened panel or
        // sidebar closes (`panels.leave_delay_ms`).
        let delay = crate::state::config(cx)
            .read(cx)
            .snapshot()
            .panels
            .leave_delay();
        self.leave_task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut wait = leave_initial_wait(delay);
            loop {
                cx.background_executor().timer(wait).await;
                match this.update_in(cx, |this, window, _| {
                    if !this.panel_visible || this.panel_committed {
                        LeaveState::Abort
                    } else if this.pointer_on_panel(window) {
                        LeaveState::StillInside
                    } else {
                        LeaveState::Left
                    }
                }) {
                    Ok(LeaveState::StillInside) => wait = leave_recheck_wait(delay),
                    Ok(LeaveState::Left) => break,
                    Ok(LeaveState::Abort) | Err(_) => return,
                }
            }
            let _ = this.update(cx, |this, cx| {
                tracing::info!(target: "mandara::dismiss", "pointer left panel");
                this.shell.update(cx, |s, cx| {
                    s.dismiss_panel(cx);
                });
            });
        }));
    }

    /// Watches a panel opened by resting the pointer on its bar item: it
    /// closes once the pointer has been off both for `panels.leave_delay_ms`.
    /// Runs only while one is open. Nothing covers the screen for it, so a
    /// click on a window under it reaches that window.
    fn watch_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = self.shell.read(cx);
        let open = shell.panel_on(&self.monitor).is_some();
        if !shell.panel_peeks() || !open {
            // A shortcut made the peek a panel to type into: the pointer
            // leaving it no longer closes it.
            if self.peek_task.take().is_some() && open && shell.panel_types_on(&self.monitor) {
                self.panel_committed = true;
                self.cancel_leave();
            }
            return;
        }
        if self.peek_task.is_some() {
            return;
        }
        let delay = config(cx).read(cx).snapshot().panels.leave_delay();
        self.peek_task = Some(cx.spawn_in(window, async move |this, cx| {
            // When the pointer was first seen off both.
            let mut away: Option<Instant> = None;
            loop {
                cx.background_executor().timer(LEAVE_POLL_FLOOR).await;
                let left = this.update_in(cx, |this, window, cx| {
                    let shell = this.shell.read(cx);
                    if !shell.panel_peeks() || shell.panel_on(&this.monitor).is_none() {
                        LeaveState::Abort
                    } else if crate::peek::resting(cx) || this.pointer_on_peek(window) {
                        LeaveState::StillInside
                    } else {
                        LeaveState::Left
                    }
                });
                match left {
                    Ok(LeaveState::StillInside) => away = None,
                    Ok(LeaveState::Left) if away.get_or_insert_with(Instant::now).elapsed() < delay => {}
                    Ok(LeaveState::Left) => break,
                    Ok(LeaveState::Abort) | Err(_) => return,
                }
            }
            let _ = this.update(cx, |this, cx| {
                tracing::info!(target: "mandara::dismiss", "pointer left peek");
                this.shell.update(cx, |s, cx| {
                    s.dismiss_panel(cx);
                });
            });
        }));
    }

    /// The pointer is on a peeked panel, on the part of the bar it came out
    /// of, or between the two.
    fn pointer_on_peek(&self, window: &Window) -> bool {
        if self.pointer_on_panel(window) {
            return true;
        }
        let Some(item) = self.panel_item.filter(|_| window.is_window_hovered()) else {
            return false;
        };
        let at = window.mouse_position();
        item.contains(&at) || between(item, self.panel.value()).contains(&at)
    }

    fn cancel_leave(&mut self) {
        self.leave_task = None;
    }

    /// [`Self::schedule_panel_leave`] for the sidebar, which closes only once the
    /// pointer is really off it. A visible scrollbar takes the hover from
    /// the sidebar under it, so losing the hover isn't proof of leaving: at
    /// the screen edge that closed the sidebar, the edge trigger reopened
    /// it, and the two took turns.
    fn schedule_sidebar_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let delay = crate::state::config(cx)
            .read(cx)
            .snapshot()
            .panels
            .leave_delay();
        self.leave_task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut wait = leave_initial_wait(delay);
            loop {
                cx.background_executor().timer(wait).await;
                match this.update_in(cx, |this, window, cx| {
                    if this.shell.read(cx).sidebar_open
                        || crate::state::config(cx).read(cx).get().sidebar.pinned()
                    {
                        LeaveState::Abort
                    } else if this.pointer_on_sidebar(window) {
                        LeaveState::StillInside
                    } else {
                        LeaveState::Left
                    }
                }) {
                    Ok(LeaveState::StillInside) => wait = leave_recheck_wait(delay),
                    Ok(LeaveState::Left) => break,
                    Ok(LeaveState::Abort) | Err(_) => return,
                }
            }
            let _ = this.update(cx, |this, cx| {
                tracing::info!(target: "mandara::dismiss", "pointer left sidebar");
                this.shell
                    .update(cx, |s, cx| s.set_sidebar_hover(false, cx));
            });
        }));
    }

    fn pointer_on_sidebar(&self, window: &Window) -> bool {
        if !window.is_window_hovered() {
            return false;
        }
        let pos = window.mouse_position();
        self.sidebar_bounds.is_some_and(|b| b.contains(&pos))
            || self.sidebar_gap_bounds.is_some_and(|b| b.contains(&pos))
    }

    /// Whether the pointer is on the open panel, its corner tab or the
    /// bridge from its chip (where it was last drawn).
    fn pointer_on_panel(&self, window: &Window) -> bool {
        if !self.panel_visible {
            return false;
        }
        let at = window
            .is_window_hovered()
            .then(|| window.mouse_position())
            .map(|p| (f32::from(p.x), f32::from(p.y)));
        crate::dismiss::pointer_over(
            at,
            &[
                Some(rect_of(self.panel.value())),
                self.panel_tab_rect,
                self.panel_bridge_rect,
            ],
        )
    }

    /// Fires an edge action after the configured dwell, unless the pointer
    /// leaves the trigger first.
    fn arm_edge(&mut self, which: EdgeAction, dwell: Duration, cx: &mut Context<Self>) {
        self.edge_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(dwell).await;
            let _ = this.update(cx, |this, cx| {
                // The dock may have been switched on during the dwell.
                let launcher_hover = config(cx).read(cx).get().launcher_hover_enabled();
                let monitor = this.monitor.clone();
                crate::state::on_bar(&monitor, cx, |cx| {
                    crate::state::shell(cx).update(cx, |s, cx| match which {
                        EdgeAction::Launcher if !launcher_hover => {}
                        EdgeAction::Launcher => s.set_launcher(true, cx),
                        EdgeAction::Session => s.set_session(true, cx),
                        EdgeAction::Sidebar => s.hover_sidebar(&monitor, cx),
                        EdgeAction::Menu(_) => {}
                    });
                });
                if let EdgeAction::Menu(which) = which {
                    crate::bar_menu::open_edge(&monitor, which, cx);
                    this.edge_menu_hold = true;
                    this.edge_hold_seen = false;
                    this.edge_hold_wait = false;
                }
            });
        }));
    }

    /// The open panel was pressed: from now on it stays until it is
    /// dismissed, whatever opened it.
    fn commit_panel(&mut self, cx: &mut Context<Self>) {
        self.panel_committed = true;
        self.cancel_leave();
        self.shell.update(cx, |s, cx| s.keep_peek(cx));
    }

    /// A press on the click-outside catcher: closes everything, unless it
    /// landed where the open panel rested a moment ago and the pointer has
    /// not moved away since (the panel shrank out from under it).
    fn press_outside(&mut self, e: &gpui::MouseDownEvent, cx: &mut Context<Self>) {
        if self
            .panel_shadow
            .absorbs_press(f32::from(e.position.x), f32::from(e.position.y))
        {
            tracing::info!(target: "mandara::dismiss", "press ignored: the panel resized under the pointer");
            // Aimed at the panel: it now stays like after a press on it.
            self.commit_panel(cx);
            return;
        }
        self.close_all("click outside", cx);
    }

    /// Closes the panel and the unpinned sidebar unconditionally (explicit
    /// click outside).
    fn close_all(&mut self, reason: &str, cx: &mut Context<Self>) {
        tracing::info!(target: "mandara::dismiss", "close all: {reason}");
        self.shell.update(cx, |s, cx| {
            s.dismiss_panel(cx);
            s.set_sidebar(false, cx);
        });
    }

    /// Collapses the open panel and the (unpinned) sidebar — ignored while
    /// the pointer is over Mandara's own UI.
    fn dismiss(&mut self, reason: &str, cx: &mut Context<Self>) {
        // A window that takes focus right after a press on Mandara (pressing
        // play raises the player, a notification action opens its app) is a
        // consequence of using the panel, not a click elsewhere.
        if !crate::dismiss::focus_loss_dismisses(self.last_press, Instant::now()) {
            tracing::info!(target: "mandara::dismiss", "ignored ({reason}) within press grace");
            return;
        }
        let state = self.shell.read(cx);
        if (state.panel_on(&self.monitor).is_some() && !state.panel_pinned)
            || state.sidebar_visible_on(&self.monitor)
        {
            tracing::info!(target: "mandara::dismiss", "dismiss: {reason}");
            self.shell.update(cx, |s, cx| {
                s.dismiss_panel(cx);
                s.set_sidebar(false, cx);
            });
        }
    }
}

/// Opens (or closes) the main menu on `monitor`'s bar, `along` px down the
/// bar: a right-click on empty bar space, or in a split bar's gaps
/// ([`crate::bar::gaps`]).
pub(crate) fn toggle_main_menu(monitor: &str, along: f32, cx: &mut App) {
    let shell = shell(cx);
    crate::state::on_bar(monitor, cx, |cx| {
        shell.update(cx, |s, cx| {
            s.panel_anchor = Some(along);
            s.toggle_panel(crate::plugins::main_menu::ID, cx);
        })
    })
}

#[derive(Copy, Clone)]
enum EdgeAction {
    Launcher,
    Session,
    Sidebar,
    Menu(usize),
}

/// `part` of a bar item `chip`, as deep as the item: along a horizontal bar
/// its x and width, along a side bar its y and height. A part that no longer
/// lies in the item (it moved) is brought back inside.
fn part_of(chip: Bounds<Pixels>, part: Bounds<Pixels>, vertical: bool) -> Bounds<Pixels> {
    let fit = |start: Pixels, len: Pixels, at: Pixels, want: Pixels| {
        let want = want.min(len);
        (at.max(start).min(start + len - want), want)
    };
    if vertical {
        let (y, h) = fit(chip.origin.y, chip.size.height, part.origin.y, part.size.height);
        Bounds {
            origin: point(chip.origin.x, y),
            size: size(chip.size.width, h),
        }
    } else {
        let (x, w) = fit(chip.origin.x, chip.size.width, part.origin.x, part.size.width);
        Bounds {
            origin: point(x, chip.origin.y),
            size: size(w, chip.size.height),
        }
    }
}

/// The gap a pointer crosses from `item` to `panel`: what lies between their
/// facing edges, as wide as the item.
fn between(item: Bounds<Pixels>, panel: Bounds<Pixels>) -> Bounds<Pixels> {
    let (left, right) = if panel.right() <= item.left() {
        (panel.right(), item.left())
    } else if panel.left() >= item.right() {
        (item.right(), panel.left())
    } else {
        (item.left(), item.right())
    };
    let (top, bottom) = if panel.bottom() <= item.top() {
        (panel.bottom(), item.top())
    } else if panel.top() >= item.bottom() {
        (item.bottom(), panel.top())
    } else {
        (item.top(), item.bottom())
    };
    Bounds::from_corners(point(left, top), point(right, bottom))
}

/// Rounds the auto-hide shift to device pixels (no blurry bar edges).
fn px_snap_shift(shift: f32, scale: f32) -> f32 {
    mandara_core::snap(shift, scale)
}

/// Wheel travel of a scroll event in notches (lines; pixels divided by
/// the line height).
pub(crate) fn scroll_notches(e: &gpui::ScrollEvent) -> f32 {
    match e.delta {
        gpui::ScrollDelta::Lines(l) => l.y,
        gpui::ScrollDelta::Pixels(p) => {
            f32::from(p.y) / crate::plugins::audio::SCROLL_PX_PER_LINE
        }
    }
}

/// Adds `notches` to `acc`. Returns `Some(up)` only when a whole notch
/// has accumulated (and resets `acc`); `None` while still short, so a
/// touchpad's many small steps move one workspace, not ten.
pub(crate) fn take_scroll_step(acc: &mut f32, notches: f32) -> Option<bool> {
    *acc += notches;
    if acc.abs() < 1.0 {
        return None;
    }
    let up = *acc > 0.0;
    *acc = 0.0;
    Some(up)
}

/// A bounds as a [`crate::dismiss::Rect`] (logical pixels).
/// Empty bar space (between and around its items): right click
/// (`bar.right_click`), middle click (`bar.middle_click`) and the scroll
/// wheel (`bar.scroll`). Items occlude it, so their own handlers win.
trait EmptyBarSpace: InteractiveElement + Sized {
    fn empty_bar_space(self, cx: &mut Context<ShellView>) -> Self {
        self.on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                let bar = crate::state::config(cx).read(cx).get().bar().clone();
                let position = this.metrics.position;
                this.bar_right_click(e.position, position, &bar, cx)
            }),
        )
        .on_mouse_down(
            gpui::MouseButton::Middle,
            cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                let bar = crate::state::config(cx).read(cx).get().bar().clone();
                this.bar_middle_click(&bar, cx)
            }),
        )
        .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, _, cx| {
            let bar = crate::state::config(cx).read(cx).get().bar().clone();
            this.bar_scroll(e, &bar, cx)
        }))
    }

    /// [`Self::empty_bar_space`] for an extra bar: its own right-click,
    /// middle-click and scroll settings, not the primary's.
    fn empty_bar_space_for(
        self,
        bar: mandara_config::BarConfig,
        cx: &mut Context<ShellView>,
    ) -> Self {
        let position = bar.position;
        self.on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener({
                let bar = bar.clone();
                move |this, e: &gpui::MouseDownEvent, _, cx| {
                    this.bar_right_click(e.position, position, &bar, cx)
                }
            }),
        )
        .on_mouse_down(
            gpui::MouseButton::Middle,
            cx.listener({
                let bar = bar.clone();
                move |this, _: &gpui::MouseDownEvent, _, cx| this.bar_middle_click(&bar, cx)
            }),
        )
        .on_scroll(cx.listener(move |this, e: &gpui::ScrollEvent, _, cx| {
            this.bar_scroll(e, &bar, cx)
        }))
    }
}

impl<E: InteractiveElement> EmptyBarSpace for E {}

/// Fill and outline colour of the bar's group / item capsules.
fn capsule_colors(bar: &mandara_config::BarConfig, palette: &MandaraPalette) -> (Color, Color) {
    let k = bar.capsule_strength();
    (
        capsule_color(bar.capsule_fill, k, palette),
        palette
            .outline
            .with_alpha((CAPSULE_OUTLINE_ALPHA * k).min(1.0)),
    )
}

/// A capsule's colour at `strength` times its shipped opacity.
fn capsule_color(fill: mandara_config::surfaces::BarCapsuleFill, strength: f32, palette: &MandaraPalette) -> Color {
    use mandara_config::surfaces::BarCapsuleFill;
    match fill {
        BarCapsuleFill::Soft => palette.on_surface.with_alpha(CAPSULE_ALPHA * strength),
        // (On glass the container is a veil: it stays as sheer as it is.)
        BarCapsuleFill::Container => {
            let container = palette.surface_container_high;
            container.with_alpha((CAPSULE_CONTAINER_ALPHA * strength).min(1.0) * container.alpha())
        }
        BarCapsuleFill::Accent => palette.primary.with_alpha(CAPSULE_ACCENT_ALPHA * strength),
    }
}

/// The outline width of a bar item's tile or capsule: the ink's when
/// inked, else the hairline.
fn item_edge_px() -> f32 {
    let ink = crate::plugins::panel_fx::ink_detail_px();
    if ink > 0.0 { ink } else { CAPSULE_EDGE_PX }
}

/// One item's tile: a rounded rectangle, a squircle, or a Material 3
/// Expressive shape ([`crate::components::shapes`]), in `color`, with an
/// optional outline.
pub(crate) fn item_tile(
    placed: &crate::bar::items::Placed,
    color: Color,
    edge: Option<Color>,
) -> AnyElement {
    use crate::bar::items::Tile;
    use crate::components::cut::{Corner, Ink};
    use crate::components::surfaces::Surface as _;
    match placed.tile {
        Tile::Rounded(c) => place(placed.bounds)
            .with_corners(c)
            .bg(color.hsla())
            .when_some(edge, |el, edge| {
                el.border(px(item_edge_px())).border_color(edge.hsla())
            })
            .into_any_element(),
        Tile::Squircle(reach) => {
            let ink = Ink::solid(Some(color), edge.map(|e| (e, item_edge_px())));
            place(placed.bounds)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            crate::components::cut::paint_shape(
                                window,
                                b,
                                Corner::Squircle(reach),
                                ink,
                            )
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        }
        Tile::Shape(shape) => place(placed.bounds)
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, cx| {
                        crate::components::shapes::paint(window, b, shape, color, cx)
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    }
}

fn bounds_of(r: crate::dismiss::Rect) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(r.x), px(r.y)),
        size: size(px(r.w), px(r.h)),
    }
}

fn rect_of(b: Bounds<Pixels>) -> crate::dismiss::Rect {
    crate::dismiss::Rect::new(
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

fn place(b: Bounds<Pixels>) -> gpui::Div {
    div()
        .absolute()
        .left(b.origin.x)
        .top(b.origin.y)
        .w(b.size.width)
        .h(b.size.height)
}

impl Render for ShellView {
    /// Compose this output's shell surfaces and keep their animated layout and input regions in sync.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Frame timing for Studio → Performance (`diagnostics frames`).
        let _frame = crate::plugins::diagnostics::frame(cx.entity_id().as_u64());
        let now = Instant::now();
        let cfg = self.config.read(cx).snapshot();
        if self
            .panel_capture
            .as_ref()
            .is_some_and(|(id, _)| self.shell.read(cx).panel_on(&self.monitor) != Some(id.as_str()))
        {
            self.panel_capture = None;
        }
        let palette = crate::glass::shell_palette(window, cx);
        // Grain for this output's bars, panels and the cards inside them.
        crate::components::grain::prepare(
            crate::components::grain::Slot::Bars,
            &cfg.grain.bars,
            &palette,
            window,
            cx,
        );
        crate::components::grain::prepare(
            crate::components::grain::Slot::Panels,
            &cfg.grain.panels,
            &palette,
            window,
            cx,
        );
        crate::components::grain::prepare(
            crate::components::grain::Slot::Cards,
            &cfg.grain.cards,
            &palette,
            window,
            cx,
        );
        let f = fonts(cx);
        let viewport = window.viewport_size();
        if f32::from(viewport.width) > 1.0 {
            let s = (f32::from(viewport.width), f32::from(viewport.height));
            if s != self.surface {
                tracing::info!(
                    "shell surface {}×{} at render scale {}",
                    s.0,
                    s.1,
                    window.scale_factor()
                );
                self.surface = s;
                self.applied = None;
            }
        }
        self.notice_rearrangement(&cfg);
        self.main_bar = self.main_key(&cfg);
        self.side_shape = cfg.side_bars.shape;
        self.sides_joined = cfg.side_bars_join_on(&self.monitor);
        // Resolved once per frame: geometry, radii (global roundness) and
        // the panel / sidebar springs follow Studio edits immediately.
        self.metrics = Metrics::on_output(&cfg, &self.monitor, crate::style::radius_scale());
        let (panel_spring, panel_custom) = spring_for(PANEL_SPRING, &cfg.panels.spring);
        self.panel.set_config(panel_spring);
        self.panel_custom = panel_custom;
        let (sidebar_spring, sidebar_custom) = spring_for(SIDEBAR_SPRING, &cfg.sidebar.look.spring);
        self.sidebar.set_config(sidebar_spring);
        self.sidebar_custom = sidebar_custom;
        self.sync_extras(&cfg);
        self.ensure_slots(&cfg, window, cx);
        self.ensure_extra_slots(&cfg, window, cx);
        self.ensure_detached(window, cx);
        // Stack depths before primary layout: a vertical bar's available
        // span and the LayoutKey depend on the extras above and below it.
        // (And a horizontal bar's rows before those depths.)
        let dock = cfg
            .dock_can_share_bar_edge(Some(&self.monitor))
            .then(|| crate::bar::gaps::dock_natural_width(&self.monitor, cx))
            .flatten()
            .and_then(|dock| {
                let (id, _) = cfg.bottom_edge_bar(&self.monitor)?;
                Some((self.extras.iter().position(|e| e.id == id), dock))
            });
        if !self.metrics.vertical {
            self.fit_zones(dock.filter(|(extra, _)| extra.is_none()).map(|(_, dock)| dock));
        }
        self.update_extras(&cfg, dock);
        if self.metrics.vertical {
            self.fit_zones(None);
        }
        self.update_targets(&cfg);
        let span = self.inline_span(&cfg);
        if crate::bar::gaps::publish_inline_span(&self.monitor, span, cx) {
            crate::plugins::dock::notify_inline_span(&self.monitor, cx);
        }
        let rows = cfg.bars.primary_id().map(|id| (id, self.metrics.zone_rows)).into_iter();
        let rows = rows.chain(self.extras.iter().map(|e| (e.id.as_str(), e.metrics.zone_rows)));
        crate::bar::gaps::publish_rows(&self.monitor, rows, cx);
        self.update_sides(&cfg);
        self.soft_dim
            .set_target(crate::soft_brightness::alpha(cx).clamp(0.0, 1.0));
        // (After the targets: the notch has grown to hold its items.)
        let m = self.metrics;
        // (Before the panel: an open sidebar moves the panel.)
        // A side bar on the sidebar's edge replaces it.
        let sidebar_up = cfg.sidebar_active()
            && (cfg.sidebar.pinned() || self.shell.read(cx).sidebar_visible_on(&self.monitor));
        // Hiding, it slides off in one motion: it never swings back into
        // view once it reached the edge.
        if sidebar_up {
            self.sidebar.set_target(1.0);
        } else {
            self.sidebar.set_exit_target(0.0);
        }
        self.update_panel(&cfg, cx);
        // GPUI focus routes keys inside this window. A compositor shortcut
        // also needs Wayland to send the keys here in the first place.
        let shell = self.shell.read(cx);
        let exclusive = shell.panel_types_on(&self.monitor)
            && shell.panel.as_deref().is_some_and(|id| self.shown_rect(id).is_some());
        if self.keyboard_exclusive != exclusive {
            use gpui::layer_shell::KeyboardInteractivity;
            self.keyboard_exclusive = exclusive;
            window.set_layer_keyboard_interactivity(if exclusive {
                KeyboardInteractivity::Exclusive
            } else {
                if window.is_window_active() {
                    self.keyboard_release.changed(Instant::now());
                }
                KeyboardInteractivity::OnDemand
            });
        }
        // An attached launcher can grow out of its bar button: say where
        // that rests on this output (only while the launcher is open).
        if self.shell.read(cx).launcher_open {
            // (A side bar's button is not on the launcher's edge.)
            let chip = self
                .find_slot(crate::plugins::session::LAUNCHER_ID)
                .filter(|(z, _)| *z < MAIN_ZONES)
                .and_then(|(z, i)| self.slot_rects(z).get(i).copied().flatten())
                .filter(|_| !m.vertical);
            let bar = self.backdrop.target();
            let anchor = (!m.vertical).then(|| crate::launcher_place::BarAnchor {
                span: (f32::from(bar.origin.x), f32::from(bar.size.width)),
                button: chip.map(|b| (f32::from(b.origin.x), f32::from(b.size.width))),
            });
            crate::launcher_place::publish_anchor(&self.monitor, anchor, cx);
        } else {
            crate::launcher_place::publish_anchor(&self.monitor, None, cx);
        }
        // The main menu is glass with solid cards on it (panels.menu_*),
        // over your frosted wallpaper; until that is decoded (or without a
        // wallpaper Mandara can read) it stays solid, never see-through to
        // the desktop's widgets.
        // Glass bends the wallpaper itself: nothing frosted under it.
        let clear = if crate::style::glass_bars() || crate::style::glass_panels() {
            let (_, out_h) = crate::plugins::dock::output_size(&self.monitor, cx);
            let dy = if cfg.bar().position == BarPosition::Bottom { out_h - self.surface.1 } else { 0.0 };
            crate::glass::backdrop(&self.monitor, (0.0, dy), window.scale_factor(), cx)
        } else {
            None
        };
        let clear_bars = clear.is_some() && crate::style::glass_bars();
        let clear_panels = clear.is_some() && crate::style::glass_panels();
        let menu_frost = if self.panel_slot == Some(MENU_SLOT) && cfg.menu_translucent() && !clear_panels {
            self.menu_frost(&cfg, window, cx)
        } else {
            None
        };
        // What the frosted wallpaper puts behind text at worst.
        let frost_behind = |frost: &Option<ShownFrost>| {
            frost.as_ref().map(|frost| {
                let gray = if palette.is_dark { frost.range.1 } else { frost.range.0 };
                gpui::Rgba { r: gray, g: gray, b: gray, a: 1.0 }
            })
        };
        let menu_behind = menu_frost.as_ref().and_then(|_| frost_behind(&self.frost));
        // Separate glass side bars show the same frosted wallpaper.
        let side_frost =
            if cfg.side_bars.glass && !clear_bars && !cfg.side_bars_join_on(&self.monitor) && self.sides.iter().any(|b| b.on) {
                self.menu_frost(&cfg, window, cx)
            } else {
                None
            };
        let side_behind = side_frost.as_ref().and_then(|_| frost_behind(&self.frost));
        // No glass left to show it on.
        if (clear_panels || !cfg.menu_translucent())
            && (clear_bars || !cfg.side_bars.glass)
            && let Some(old) = self.frost.take()
        {
            crate::image_cache::evict_path(&old.path, window, cx);
        }
        let (panel_open, panel_pinned) = {
            let shell_state = self.shell.read(cx);
            (
                shell_state.panel_on(&self.monitor).is_some(),
                shell_state.panel_pinned,
            )
        };
        // (Nor does it hide while its items are still on their way to it.)
        self.autohide
            .update(&cfg, &self.monitor, panel_open || sidebar_up || self.flight.is_some());
        crate::bar::autohide::note_slid_away(
            window.window_handle().window_id(),
            self.autohide.is_hidden(),
        );
        self.sync_chip_away(cx);
        // The corner tab shows on a settled plugin panel while hovered, and
        // always while pinned.
        let tab_wanted = panel_open
            && self.panel_visible
            && self.panel_slot.is_some()
            && self.panel_progress(&cfg) > PANEL_SETTLED_PROGRESS
            && (self.panel_hovered || self.tab_hovered || panel_pinned);
        self.tab.set_target(if tab_wanted { 1.0 } else { 0.0 });
        let dt = self.clock.tick_vsync(now, window.refresh_interval(cx));
        // (One more frame once it landed: what waited for it goes on then.)
        let flew = self.flight.is_some();
        let flies = self.advance_flight(&cfg, dt) || flew;
        if self.step(dt, panel_open, &cfg.motion.surfaces) | flies {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }

        let attached = m.attached();
        let bar_h = mandara_core::snap(m.height, window.scale_factor());
        let bottom = cfg.bar().position == BarPosition::Bottom;
        let vertical = m.vertical;
        let right_bar = cfg.bar().position == BarPosition::Right;
        // The band the bar reserves; the sidebar fills the rest of the
        // screen's height (below a top bar, above a bottom one; inside the
        // screen frame beside a side bar).
        let (band_y, band_h) = layout::reserved_band(&m, self.surface.1);
        let top = if bottom { 0.0 } else { band_h } + m.screen_frame;
        let free_h = self.surface.1 - band_h - m.screen_frame * 2.0;
        // Auto-hide slides every bar piece off its edge.
        self.bar_shift = px_snap_shift(self.autohide.shift(&cfg, band_h), window.scale_factor());
        let shift = self.bar_shift;
        let shifted = |b: Bounds<Pixels>| Bounds {
            origin: point(b.origin.x, b.origin.y + px(shift)),
            size: b.size,
        };
        let click_through = cfg.bar().click_through;
        let fill = frame_color(&palette);
        // The bar's own surfaces (strip, screen flares, pills, island) honour
        // `bar.opacity`; panels and the sidebar keep the full frame color.
        let bar_fill = if cfg.bar().tint > 0.0 {
            fill.mix(palette.primary, ranges::BAR_TINT.clamp(cfg.bar().tint, 0.0))
        } else {
            fill
        };
        let bar_fill_h = if clear_bars {
            gpui::transparent_black()
        } else {
            bar_fill
                .with_alpha(fill.alpha() * ranges::OPACITY.clamp(cfg.bar().opacity, 1.0))
                .hsla()
        };
        // The same shapes, for the compositor to blur behind while they let
        // the background through.
        self.blur.begin();
        self.sheets.begin();
        let glass_coat = crate::glass::coat(bar_fill, &palette);
        let ground = clear.as_ref().map(|clear| crate::glass::Ground::of(clear, &glass_coat));
        let text_glass = |on_glass: bool| ground.filter(|_| on_glass);
        let (sheets, blur, surface) = (self.sheets.clone(), self.blur.clone(), self.surface);
        let clear_layer = |body: Color, opacity: f32, shadow: f32, behind: f32, alone: bool| {
            crate::glass::Layer::Clear(crate::glass::Clear {
                sheets: sheets.clone(),
                tint: crate::glass::coat(body, &palette).tint,
                opacity,
                shadow,
                surface,
                behind,
                alone,
            })
        };
        let bar_cast = crate::glass::cast(cfg.bar().shadow, cfg.bar().shadow_strength);
        let bar_layer = |opacity: f32| {
            if clear_bars {
                clear_layer(bar_fill, opacity, bar_cast, 0.0, false)
            } else {
                crate::glass::Layer::Blur(blur.layer(cfg.bar().blur && bar_fill_h.a < OPAQUE_ALPHA))
            }
        };
        // (A bar on its way is drawn with its items, over everything: see
        // `rearrange`.)
        self.shapes.borrow_mut().clear();
        let main_flies = self.bar_flies(self.main_bar);
        let rim_k = ranges::INTENSITY.clamp(cfg.bar().rim_intensity, 1.0)
            * if crate::style::borders() { 1.0 } else { 0.0 };
        let rim_width = ranges::BAR_RIM_WIDTH.clamp(
            cfg.bar().rim_width,
            mandara_config::surfaces::defaults::BAR_RIM_WIDTH_PX,
        );
        let bar_coat = rearrange::Coat {
            fill: bar_fill.with_alpha(fill.alpha() * ranges::OPACITY.clamp(cfg.bar().opacity, 1.0)),
            shadow: bar_cast,
            rim: (rim_k, rim_width),
            blur: cfg.bar().blur,
        };
        let bar_glass = rearrange::Frame {
            layer: bar_layer(1.0),
            notes: self.shapes.clone(),
            bar: self.main_bar,
            coat: bar_coat,
            flies: main_flies,
        };
        let strip_fill_h = bar_fill_h;
        let bar_fill_h = bar_glass.fill(strip_fill_h);
        let bar_grain = |r: Pixels| (!main_flies).then(|| bar_grain(r)).flatten();
        let bar_flare = |x: f32, y: f32, r: f32, center: FlareCenter| {
            bar_glass.flare(x, y, r, center);
            concave_flare(x, y, r, center, bar_fill_h)
        };
        // Drop-down panels / side panels carry their own opacity.
        let menu_glass = menu_frost.is_some();
        mandara_core::material::set_flat_colors(cfg.theme.adjustments.flat_colors || crate::style::material());
        let panel_alpha = ranges::OPACITY.clamp(
            if menu_glass {
                cfg.panels.menu_opacity.min(cfg.panels.opacity)
            } else {
                cfg.panels.opacity
            },
            1.0,
        );
        let side_alpha = ranges::OPACITY.clamp(cfg.sidebar.look.opacity, 1.0);
        let panel_radius = crate::style::panel_radius(cfg.bar());
        let side_look = &cfg.sidebar.look;
        let side_radius = crate::style::side_panel_radius(side_look);
        let side_inset = side_look.inset_with(cfg.bar());
        // Glass rim and soft shadow of the bar's floating shapes.
        let bar_rim = mandara_core::glass_rim_width(
            palette
                .specular_rim_light
                .with_alpha(RIM_LIGHT_ALPHA * rim_k),
            palette
                .specular_rim_shadow
                .with_alpha(RIM_SHADOW_ALPHA * rim_k),
            rim_width,
        );
        // Inked (`[style.ink]`): the bar's shapes outlined, on a hard shadow.
        let bar_ink = crate::style::ink_outline();
        let ink_color = crate::plugins::panel_fx::ink(&palette);
        let bar_shadow = if cfg.bar().shadow || crate::style::ink_shadow() > 0.0 {
            crate::plugins::panel_fx::elevation_scaled(&palette, 1.0, cfg.bar().shadow_strength)
        } else {
            Vec::new()
        };
        let bar_depth = |rim: &[gpui::BoxShadow]| -> Vec<gpui::BoxShadow> {
            // (Glass has its own light, and its shadow is under it.)
            if clear_bars || main_flies {
                return Vec::new();
            }
            bar_shadow.iter().chain(rim).cloned().collect()
        };
        // Every frame edge sits on the device pixel grid (no AA seams).
        let scale = window.scale_factor();
        let px_snap = |v: f32| mandara_core::snap(v, scale);
        let pill_alpha = self.pill_alpha.value().clamp(0.0, 1.0);
        let pill_radius = self.pill_radius.value();
        let progress = self.panel_progress(&cfg);
        for z in 0..zone_count(self.extras.len()) {
            for (i, slot) in self.zone(z).into_iter().flatten().enumerate() {
                slot.panel_cx
                    .set_progress(if self.panel_slot == Some((z, i)) {
                        progress
                    } else {
                        0.0
                    });
            }
        }
        if let Some((_, menu_cx)) = &self.menu {
            menu_cx.set_progress(if self.panel_slot == Some(MENU_SLOT) {
                progress
            } else {
                0.0
            });
        }
        if let Some((_, _, d_cx)) = &self.detached {
            d_cx.set_progress(if self.panel_slot == Some(DETACHED_SLOT) {
                progress
            } else {
                0.0
            });
        }
        let sidebar_p = self.sidebar.value().clamp(0.0, SIDEBAR_OVERSHOOT_MAX);
        let sidebar_w = ranges::SIDEBAR_WIDTH.clamp(
            cfg.sidebar.width,
            mandara_config::defaults::SIDEBAR_WIDTH_PX,
        );
        let sidebar_right = cfg.sidebar_on_right();
        // A floating sidebar travels its margin further so it hides fully.
        let travel = sidebar_w + side_inset;
        // A side bar on the sidebar's edge: the sidebar slides out beside it.
        let bar_on_sidebar_edge = vertical && right_bar == sidebar_right;
        let beside_bar = if bar_on_sidebar_edge {
            layout::exclusive_zone(&m)
        } else {
            0.0
        };
        let sidebar_x = mandara_core::snap(
            if sidebar_right {
                self.surface.0 - beside_bar - travel * sidebar_p.min(1.0)
            } else {
                beside_bar + side_inset - travel * (1.0 - sidebar_p.min(1.0))
            },
            window.scale_factor(),
        );
        // Flush, the sidebar is a piece of the bar's frame: the edge frame,
        // the hairline, the notch or a side bar (shared fill, fillets where
        // it meets the bar and the screen edges). It floats otherwise.
        let side_attached = attached && !side_look.floats_with(cfg.bar()) && !m.floating_frame;
        // The sidebar's box: the free height beside the bar, inset all
        // round while floating.
        let (side_top, side_h) = (top + side_inset, (free_h - side_inset * 2.0).max(0.0));
        // Frame pieces overlap by a device pixel to hide seams; translucent
        // fills would double up there, so they butt edge to edge instead.
        let seam = if cfg.bar().opacity >= OPAQUE_ALPHA && !m.floating_frame {
            1.0
        } else {
            0.0
        };
        let side_col = (side_attached && sidebar_p > HIDDEN_EPSILON).then(|| {
            // Beside a side bar on its edge: only what slid out past the bar
            // (plus the seam under it).
            let (x0, x1) = if sidebar_right {
                (
                    sidebar_x,
                    (sidebar_x + sidebar_w).min(
                        self.surface.0 - beside_bar + if bar_on_sidebar_edge { seam } else { 0.0 },
                    ),
                )
            } else {
                (
                    sidebar_x.max(beside_bar - if bar_on_sidebar_edge { seam } else { 0.0 }),
                    sidebar_x + sidebar_w,
                )
            };
            // Its inner edge is the slid edge, whatever the clip.
            let inner_from = if sidebar_right { x0 } else { sidebar_x };
            let mut col = layout::side_column(
                &m,
                self.surface,
                inner_from,
                if sidebar_right {
                    x1 - x0
                } else {
                    x1 - sidebar_x
                },
                sidebar_right,
                (side_top, side_h),
                px_snap(m.flare),
            );
            let (_, y, _, h) = col.column;
            col.column = (x0, y, (x1 - x0).max(0.0), h);
            col
        });

        self.sidebar_bounds = None;
        self.sidebar_gap_bounds = None;
        self.panel_tab_rect = None;
        let mut root = div()
            .id("mandara-shell")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .font_family(f.ui.clone())
            // Right-to-left languages align text blocks to the right.
            .text_start()
            .text_size(px(BASE_TEXT_PX * cfg.typography.scale))
            .font_weight(crate::style::body_weight())
            .text_color(palette.on_surface.hsla())
            // Every press on this surface, whatever is on top of the root: an
            // element's own capture handler runs only while its hitbox is
            // hovered, and the occluding panels, chips and sidebar hide the
            // root's, so presses inside a panel never started the press grace
            // and a focus blip right after one closed it.
            .children({
                // Software dimming: a full-output tint below every shell UI
                // element. It registers no input mask, so clicks still reach
                // the windows underneath.
                let dim = self.soft_dim.value().clamp(0.0, 1.0);
                let tint = div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .size_full()
                    .when(dim > 0.0, |el| el.bg(gpui::black().opacity(dim)));
                let this = cx.entity().downgrade();
                let press = canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let this = this.clone();
                        window.on_mouse_event(move |_: &gpui::MouseDownEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                tracing::debug!(target: "mandara::dismiss", "press");
                                let _ = this
                                    .update(cx, |this, _| this.last_press = Some(Instant::now()));
                            }
                        });
                    },
                )
                .absolute()
                .size_0();
                [tint.into_any_element(), press.into_any_element()]
            })
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let sidebar_up = crate::state::config(cx).read(cx).get().sidebar_active()
                    && (this.shell.read(cx).sidebar_visible_on(&this.monitor)
                        || crate::state::config(cx).read(cx).get().sidebar.pinned());
                if sidebar_up && this.shell.read(cx).panel_on(&this.monitor).is_none() {
                    let cfg = crate::state::config(cx).read(cx).snapshot();
                    let notifications = this.tabs.has_notifications();
                    if this.tabs.handle_key(e, &cfg.sidebar, notifications, cx) {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                }
                let state = this.shell.read(cx);
                let controls_visible = sidebar_up || state.panel_on(&this.monitor).is_some();
                let overlay_open =
                    state.launcher_open || state.session_open || state.wallpaper_open;
                if controls_visible
                    && !overlay_open
                    && key_navigation::traverse(&e.keystroke, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if e.keystroke.key == "escape" {
                    this.shell.update(cx, |s, cx| {
                        s.set_panel(None, cx);
                        s.set_sidebar(false, cx);
                    });
                }
            }));

        // ── Click-outside catcher ────────────────────────────────────────
        // While a panel, the main menu or an unpinned sidebar is open, an
        // invisible full-surface layer joins the input region (beneath the
        // UI), so the first click anywhere else closes it — the reliable
        // popup-menu behaviour, independent of compositor focus hints.
        //
        // This includes a sidebar revealed by hover: without the catcher the
        // pointer leaves the shell surface straight onto a window, GPUI never
        // sees a hover-out, and a click on the already-focused window gives
        // no focus change either — the sidebar would stay open.
        // A pinned panel lets clicks through to your windows.
        // So does one that only peeks: it leaves with the pointer.
        self.watch_peek(window, cx);
        let catcher_active = (panel_open
            && !panel_pinned
            && !self.shell.read(cx).panel_peeks())
            || (cfg.sidebar_active()
                && self.shell.read(cx).sidebar_visible_on(&self.monitor)
                && !cfg.sidebar.pinned());
        self.release_panel_frames(window, cx);
        if catcher_active {
            root = root.child(
                div()
                    .id("outside-catcher")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    // `style.backdrop_dim`: the desktop dims as the panel / sidebar opens.
                    .when(cfg.style.backdrop_dim > 0.0, |el| {
                        let open = progress.max(if cfg.sidebar.pinned() {
                            0.0
                        } else {
                            sidebar_p.min(1.0)
                        });
                        el.bg(gpui::black().opacity(cfg.style.backdrop_dim.clamp(0.0, 1.0) * open))
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                            this.press_outside(e, cx)
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                            this.press_outside(e, cx)
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Middle,
                        cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                            this.press_outside(e, cx)
                        }),
                    )
                    // A pointer the panel shrank away from: its leave counts
                    // once it really moves out of where the panel was.
                    .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| {
                        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                        if this.panel_shadow.pointer_moved(x, y)
                            && !this.panel_committed
                            && this.leave_task.is_none()
                        {
                            this.schedule_panel_leave(window, cx);
                        }
                    }))
                    .child(self.mask.region()),
            );
        }

        // ── The sheet of glass everything below lies on ─────────────
        if let Some(backdrop) = clear {
            let fillet = if attached { m.flare } else { 0.0 };
            root = root.child(self.sheets.sheet(mandara_glass::Glass {
                backdrop,
                merge: crate::glass::join(fillet),
                coat: glass_coat,
                shadows: crate::plugins::panel_fx::elevation_scaled(&palette, 1.0, 1.0),
                thickness: m.height,
            }));
        }

        // ── Frame: bar strip, screen flares, panel drawer, sidebar ────────
        if attached && m.floating_frame {
            // A floating frame: one rounded slab clear of the screen edges.
            let frame = layout::orient(
                m.position,
                m.frame(layout::bar_axes(&m, self.surface).0),
                self.surface,
            );
            bar_glass.rounded(shifted(frame), m.frame_radius());
            root = root.child(
                place(shifted(frame))
                    .id("bar-backdrop")
                    .rounded(px(m.frame_radius()))
                    .bg(bar_fill_h)
                    .children(bar_grain(px(m.frame_radius())))
                    .shadow(bar_depth(&bar_rim))
                    .empty_bar_space(cx)
                    .when(!click_through, |el| el.child(self.mask.region())),
            );
        } else if attached && vertical {
            // A side strip flush with its edge; flares curve into the top
            // and bottom edges (or into the screen frame's opening).
            let strip = layout::reserved_rect(&m, self.surface);
            let (sx, sw_) = (
                px_snap(f32::from(strip.origin.x)),
                px_snap(f32::from(strip.size.width)),
            );
            let r = px_snap(m.flare);
            bar_glass.rect(Bounds {
                origin: point(px(sx), px(0.0)),
                size: size(px(sw_), px(self.surface.1)),
            });
            root = root.child(
                div()
                    .absolute()
                    .left(px(sx))
                    .top_0()
                    .w(px(sw_))
                    .h(px(self.surface.1))
                    .bg(bar_fill_h)
                    .children(bar_grain(px(0.0))),
            );
            if let Some((strips, inner)) = layout::screen_frame(&m, self.surface) {
                for b in strips {
                    bar_glass.rect(b);
                    root = root.child(place(b).bg(bar_fill_h));
                }
                let (ix, iy) = (
                    px_snap(f32::from(inner.origin.x)),
                    px_snap(f32::from(inner.origin.y)),
                );
                let (ix1, iy1) = (
                    px_snap(f32::from(inner.origin.x + inner.size.width)),
                    px_snap(f32::from(inner.origin.y + inner.size.height)),
                );
                // The opening's corners on the sidebar's side move to the
                // sidebar's inner edge (its column draws them).
                let (left_free, right_free) = (
                    side_col.is_none() || sidebar_right,
                    side_col.is_none() || !sidebar_right,
                );
                root = root
                    .when(left_free, |el| {
                        el.child(bar_flare(
                            ix,
                            iy,
                            r,
                            FlareCenter::BottomRight))
                        .child(bar_flare(
                            ix,
                            iy1 - r,
                            r,
                            FlareCenter::TopRight))
                    })
                    .when(right_free, |el| {
                        el.child(bar_flare(
                            ix1 - r,
                            iy,
                            r,
                            FlareCenter::BottomLeft))
                        .child(bar_flare(
                            ix1 - r,
                            iy1 - r,
                            r,
                            FlareCenter::TopLeft))
                    });
            } else if side_col.is_none() || !bar_on_sidebar_edge {
                // (A sidebar out beside the bar carries these to its edge.)
                let (fx, top_c, bottom_c) = if right_bar {
                    (sx - r, FlareCenter::BottomLeft, FlareCenter::TopLeft)
                } else {
                    (sx + sw_, FlareCenter::BottomRight, FlareCenter::TopRight)
                };
                root = root
                    .child(bar_flare(fx, 0.0, r, top_c))
                    .child(bar_flare(
                        fx,
                        self.surface.1 - r,
                        r,
                        bottom_c));
            }
            root = root.child(
                place(self.backdrop.value())
                    .id("bar-backdrop")
                    .empty_bar_space(cx)
                    .when(!click_through, |el| el.child(self.mask.region())),
            );
        } else if attached && m.notch() {
            // The notch hangs from the edge: concave shoulders where it
            // meets the screen edge, rounded far corners, a soft shadow.
            let frame = layout::orient(m.position, m.frame(self.surface.0), self.surface);
            let radius = m.frame_radius();
            // A flush sidebar that reached the notch merges into it: the
            // notch ends square at the sidebar (overlapping it by the seam).
            let (fx, fw, start, end) = match side_col.as_ref().and_then(|c| c.notch) {
                Some((x, w, butt_start, butt_end)) => {
                    let (x, w) = if butt_start {
                        (x - seam, w + seam)
                    } else {
                        (x, w + if butt_end { seam } else { 0.0 })
                    };
                    let shaped = |butt: bool| {
                        if butt {
                            DrawerEnd::BUTT
                        } else {
                            DrawerEnd::flared(radius, m.flare)
                        }
                    };
                    (x, w, shaped(butt_start), shaped(butt_end))
                }
                None => (
                    f32::from(frame.origin.x),
                    f32::from(frame.size.width),
                    DrawerEnd::flared(radius, m.flare),
                    DrawerEnd::flared(radius, m.flare),
                ),
            };
            let fy = f32::from(frame.origin.y) + shift;
            let edge = if bottom { Edge::Bottom } else { Edge::Top };
            if !bar_shadow.is_empty() && !clear_bars && !main_flies {
                let shade = div()
                    .absolute()
                    .left(px(fx))
                    .top(px(fy))
                    .w(px(fw))
                    .h(px(bar_h))
                    .shadow(bar_shadow.clone());
                root = root.child(if bottom {
                    shade.rounded_t(px(radius))
                } else {
                    shade.rounded_b(px(radius))
                });
            }
            bar_glass.drawer(edge, (fx, fy, fw, bar_h), start, end, scale);
            root = root.child(edge_drawer_ends(
                edge, fx, fy, fw, bar_h, start, end, bar_fill_h, scale,
            ));
            // The notch's grain over its body, rounded where it hangs free.
            let free = Corners {
                top_left: px(0.0),
                top_right: px(0.0),
                bottom_left: px(radius),
                bottom_right: px(radius),
            };
            let free = if bottom {
                Corners {
                    top_left: px(radius),
                    top_right: px(radius),
                    bottom_left: px(0.0),
                    bottom_right: px(0.0),
                }
            } else {
                free
            };
            root = root.children(
                (!main_flies).then(|| crate::components::grain::layer(crate::components::grain::Slot::Bars, free)).flatten().map(
                    |g| {
                        div()
                            .absolute()
                            .left(px(fx))
                            .top(px(fy))
                            .w(px(fw))
                            .h(px(bar_h))
                            .child(g)
                    },
                ),
            );
            root = root.child(
                place(shifted(self.backdrop.value()))
                    .id("bar-backdrop")
                    .empty_bar_space(cx)
                    .when(!click_through, |el| el.child(self.mask.region())),
            );
        } else if attached {
            let w = self.surface.0;
            let r = px_snap(m.flare);
            // Screen flares curve away from the bar toward the middle of the
            // screen: below a top strip, above a bottom one.
            let strip_y = if bottom {
                px_snap(band_y + band_h - bar_h)
            } else {
                0.0
            } + shift;
            let (flare_y, left_c, right_c) = if bottom {
                (strip_y - r, FlareCenter::TopRight, FlareCenter::TopLeft)
            } else {
                (
                    bar_h + shift,
                    FlareCenter::BottomRight,
                    FlareCenter::BottomLeft,
                )
            };
            // A sidebar out on one side carries that screen flare to its
            // inner edge; so does a side bar joined there.
            let (left_free, right_free) = (
                (side_col.is_none() || sidebar_right) && !self.side_takes_corner(&cfg, 0),
                (side_col.is_none() || !sidebar_right) && !self.side_takes_corner(&cfg, 1),
            );
            // `bar.screen_frame`: thin strips on the other three edges (a
            // joined side bar draws its own side), fillets in the far
            // corners, and the bar's fillets move in to the strips.
            let bar_edge = if bottom { strip_y } else { strip_y + bar_h };
            let frame = layout::edge_frame(
                &m,
                self.surface,
                bar_edge,
                r,
                [
                    self.side_takes_corner(&cfg, 0),
                    self.side_takes_corner(&cfg, 1),
                ],
            );
            let inset = frame.map_or(0.0, |f| px_snap(f.inset));
            if let Some(f) = frame {
                for (x, y, sw_, sh_) in f.strips.into_iter().flatten() {
                    let (x0, y0) = (px_snap(x), px_snap(y));
                    let strip = Bounds {
                        origin: point(px(x0), px(y0)),
                        size: size(px(px_snap(x + sw_) - x0), px(px_snap(y + sh_) - y0)),
                    };
                    bar_glass.rect(strip);
                    root = root.child(place(strip).bg(bar_fill_h));
                }
                for (fx, fy, fr, c) in f.flares.into_iter().flatten() {
                    root = root.child(bar_flare(px_snap(fx), px_snap(fy), fr, c));
                }
            }
            bar_glass.rect(Bounds {
                origin: point(px(0.0), px(strip_y)),
                size: size(px(w), px(bar_h)),
            });
            root = root
                .child(
                    div()
                        .absolute()
                        .top(px(strip_y))
                        .left_0()
                        .w(px(w))
                        .h(px(bar_h))
                        .bg(bar_fill_h)
                        .children(bar_grain(px(0.0))),
                )
                .when(left_free, |el| {
                    el.child(bar_flare(inset, flare_y, r, left_c))
                })
                .when(right_free, |el| {
                    el.child(bar_flare(
                        w - inset - r,
                        flare_y,
                        r,
                        right_c))
                })
                .child(
                    place(shifted(self.backdrop.value()))
                        .id("bar-backdrop")
                        .empty_bar_space(cx)
                        .when(!click_through, |el| el.child(self.mask.region())),
                );
        } else if pill_alpha < OPAQUE_ALPHA && f32::from(self.backdrop.value().size.width) >= 1.0 {
            bar_glass.fading(
                shifted(self.backdrop.value()),
                f32::from(pill_radius),
                1.0 - pill_alpha,
                (pill_alpha < BLUR_FROM_ALPHA).then(|| bar_layer(1.0 - pill_alpha)),
            );
            root = root.child(
                place(shifted(self.backdrop.value()))
                    .opacity(1.0 - pill_alpha)
                    .rounded(pill_radius)
                    .bg(bar_fill_h)
                    .children(bar_grain(pill_radius))
                    .shadow(bar_depth(&bar_rim))
                    // Empty island space: bar.right_click decides.
                    .when(!click_through, |el| el.empty_bar_space(cx))
                    .when(!click_through, |el| el.child(self.mask.region())),
            );
        }
        if let Some(col) = &side_col {
            // One piece with the bar: its fill, fillets into the bar and the
            // screen edges, overlapping a horizontal bar by the seam.
            let (x, y, w, h) = col.column;
            let (y, h) = if m.notch() || vertical {
                (y, h)
            } else if bottom {
                (y, h + seam)
            } else {
                (y - seam, h + seam)
            };
            let (x0, x1) = (px_snap(x), px_snap(x + w));
            let column = Bounds {
                origin: point(px(x0), px(px_snap(y))),
                size: size(px(x1 - x0), px(px_snap(y + h) - px_snap(y))),
            };
            bar_glass.rect(column);
            root = root.child(place(column).bg(bar_fill_h));
            for &(fx, fy, r, c) in &col.flares {
                root = root.child(bar_flare(px_snap(fx), px_snap(fy), r, c));
            }
            // Beside the notch it fills the bar's band too: that part takes
            // clicks like the rest of the sidebar.
            if m.notch() {
                let band = if bottom {
                    (band_y, band_h)
                } else {
                    (0.0, band_h)
                };
                root = root.child(
                    div()
                        .absolute()
                        .left(px(x0))
                        .top(px(band.0))
                        .w(px(x1 - x0))
                        .h(px(band.1))
                        .child(self.mask.region()),
                );
            }
        } else if sidebar_p > HIDDEN_EPSILON {
            let side_fill = if clear_panels { gpui::transparent_black() } else { fill.with_alpha(fill.alpha() * side_alpha).hsla() };
            let floating_side = side_look.floats_with(cfg.bar());
            // Square along the edge it slides out of.
            let round = |on: bool| px(if on { side_radius } else { 0.0 });
            let side_glass = if clear_panels {
                clear_layer(fill, 1.0, crate::glass::cast(floating_side, cfg.panels.shadow_strength), 0.0, false)
            } else {
                crate::glass::Layer::Blur(self.blur.layer(cfg.bar().blur && side_fill.a < OPAQUE_ALPHA))
            };
            side_glass
                .rounded(
                    Bounds {
                        origin: point(px(sidebar_x), px(side_top)),
                        size: size(px(sidebar_w), px(side_h)),
                    },
                    Corners {
                        top_left: round(floating_side || sidebar_right),
                        bottom_left: round(floating_side || sidebar_right),
                        top_right: round(floating_side || !sidebar_right),
                        bottom_right: round(floating_side || !sidebar_right),
                    },
                );
            root = root.child(
                div()
                    .absolute()
                    .left(px(sidebar_x))
                    .top(px(side_top))
                    .w(px(sidebar_w))
                    .h(px(side_h))
                    .bg(side_fill)
                    .when(floating_side && !clear_panels, |el| {
                        el.rounded(px(side_radius)).shadow(
                            crate::plugins::panel_fx::elevation_scaled(
                                &palette,
                                sidebar_p.min(1.0),
                                cfg.panels.shadow_strength,
                            ),
                        )
                    })
                    .when(!floating_side && !sidebar_right, |el| {
                        el.rounded_r(px(side_radius))
                    })
                    .when(!floating_side && sidebar_right, |el| {
                        el.rounded_l(px(side_radius))
                    }),
            );
        }
        // ── Side bars: joined columns or floating glass ──────────────────
        if self.sides.iter().any(|b| b.on) {
            // A joined column runs from the bar's inner edge (following its
            // auto-hide) to the far screen edge.
            // (Inside a screen frame it ends at the frame's far strip.)
            let far = px_snap(m.frame_strips.max(0.0));
            let joined_span = if bottom {
                (far, px_snap(band_y + band_h - bar_h) + shift)
            } else {
                (bar_h + shift, self.surface.1 - far)
            };
            let out = crate::plugins::dock::output_size(&self.monitor, cx);
            root = root.children(self.side_frames(
                &cfg,
                &palette,
                strip_fill_h,
                joined_span,
                seam,
                scale,
                side_frost.as_ref(),
                out,
                &bar_glass,
                &bar_layer,
                clear_bars.then_some(&|body: Color, shadow: f32| clear_layer(body, 1.0, shadow, 0.0, false)),
            ));
        }
        // Hairline: a 1 px accent line along the bar's inner edge (over the
        // strip), turning down the inner edge of a sidebar joined to it.
        if m.accent_line && attached && !vertical && !m.floating_frame && !main_flies {
            let accent = palette.primary.with_alpha(ACCENT_LINE_ALPHA).hsla();
            let strip_y = if bottom {
                px_snap(band_y + band_h - bar_h)
            } else {
                0.0
            } + shift;
            let line_y = if bottom {
                strip_y
            } else {
                strip_y + bar_h - ACCENT_LINE_PX
            };
            let w = self.surface.0;
            match side_col.as_ref().map(|c| {
                if sidebar_right {
                    px_snap(c.column.0)
                } else {
                    px_snap(c.column.0 + c.column.2) - ACCENT_LINE_PX
                }
            }) {
                Some(inner) => {
                    let (hx, hw) = if sidebar_right {
                        (0.0, inner + ACCENT_LINE_PX)
                    } else {
                        (inner, w - inner)
                    };
                    let (vy, vh) = if bottom {
                        (0.0, line_y + ACCENT_LINE_PX)
                    } else {
                        (line_y, self.surface.1 - line_y)
                    };
                    root = root
                        .child(
                            div()
                                .absolute()
                                .top(px(line_y))
                                .left(px(hx))
                                .w(px(hw.max(0.0)))
                                .h(px(ACCENT_LINE_PX))
                                .bg(accent),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(vy))
                                .left(px(inner))
                                .w(px(ACCENT_LINE_PX))
                                .h(px(vh.max(0.0)))
                                .bg(accent),
                        );
                }
                None => {
                    root = root.child(
                        div()
                            .absolute()
                            .top(px(line_y))
                            .left_0()
                            .w(px(w))
                            .h(px(ACCENT_LINE_PX))
                            .bg(accent),
                    )
                }
            }
        }
        // ── Sidebar content ───────────────────────────────────────────────
        // (Under the drop-down panels: a panel that can't move clear of the
        // sidebar is drawn over it, never blended under its cards, #62.)
        if sidebar_p <= HIDDEN_EPSILON {
            // The next opening picks its tab (the last one, or the first).
            self.tabs.on_hidden();
            // Its cards go once it stays closed.
            if self.tabs.is_live() && self.sidebar_release.is_none() {
                self.sidebar_release = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(crate::sidebar_tabs::RELEASE_AFTER)
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.sidebar_release = None;
                        // The cards' frames grew this window's frame buffers and
                        // layout tree (a Sudoku board is thousands of elements):
                        // give that room back too, before the allocator trim.
                        if this.sidebar.value() <= HIDDEN_EPSILON && this.tabs.release(cx) {
                            window.shrink_frame_buffers(cx);
                        }
                    });
                }));
            }
        } else {
            self.sidebar_release = None;
        }
        if sidebar_p > HIDDEN_EPSILON {
            let h = side_h;
            let compact = side_look.header == SidebarHeader::Compact;
            let (tab_h, icon_btn) = if compact {
                (SIDEBAR_COMPACT_BUTTON_PX, SIDEBAR_COMPACT_BUTTON_PX)
            } else {
                (sidebar_tab_h_px(), sidebar_icon_button_px())
            };
            let card_gap = ranges::CARD_SPACING.clamp(
                side_look.card_spacing,
                mandara_config::surfaces::defaults::CARD_SPACING_PX,
            );
            let sidebar_cx = &self.sidebar_cx;
            sidebar_cx.set_progress(sidebar_p.min(1.0));
            let notifications = self.tabs.has_notifications();
            let sel = self.tabs.resolve(&cfg.sidebar, notifications, cx);
            let cards: Vec<AnyElement> = match sel {
                crate::sidebar_tabs::Sel::Notifications => self
                    .tabs
                    .notifications_view(window, cx)
                    .map(|view| view.into_any_element())
                    .into_iter()
                    .collect(),
                _ => self
                    .tabs
                    .cards(&sel, window, cx)
                    .iter()
                    .enumerate()
                    .map(|(i, card)| reveal(sidebar_cx, i, card.clone()))
                    .collect(),
            };
            let cards = if cards.is_empty() {
                vec![crate::sidebar_tabs::empty_tab(&palette)]
            } else {
                cards
            };
            // The switched-in tab slides from its side and fades in.
            let (slide, fade) = self.tabs.transition();
            let cards = div()
                .relative()
                .left(px(slide))
                .opacity(fade)
                .flex()
                .flex_col()
                .gap(px(card_gap))
                .children(cards);
            let scroll_handle = self.tabs.scroll(&sel);
            let scroll_bar = self.tabs.scrollbar();
            let unread = if notifications {
                crate::hub::hub(cx).read(cx).notifications.unread()
            } else {
                0
            };
            // The header row: the strip, then the pin and close buttons.
            let strip_w = sidebar_w - 2.0 * sidebar_pad_px() - 2.0 * (icon_btn + tokens::XS);
            let tabs = self.tabs.strip(
                &cfg,
                &sel,
                notifications,
                unread,
                tab_h,
                strip_w,
                &palette,
                |v: &mut ShellView| &mut v.tabs,
                window,
                cx,
            );
            let menu_top = match side_look.tab_position {
                TabPosition::Top => sidebar_pad_px() + tab_h + sidebar_tab_strip_pad_px() * 2.0,
                TabPosition::Bottom => sidebar_pad_px(),
            };
            let tab_menu = self.tabs.menu_overlay(
                &cfg,
                menu_top,
                &palette,
                |v: &mut ShellView| &mut v.tabs,
                cx,
            );
            self.sidebar_bounds = Some(Bounds::new(
                point(px(sidebar_x), px(side_top)),
                size(px(sidebar_w), px(h)),
            ));
            root = root.child(
                div()
                    .id("sidebar")
                    .absolute()
                    .left(px(sidebar_x))
                    .top(px(side_top))
                    .w(px(sidebar_w))
                    .h(px(h))
                    .occlude()
                    // Interacting with a hover-revealed sidebar commits to it:
                    // from then on only a click outside or the close button
                    // hides it, never the pointer drifting off or content
                    // shrinking under it (e.g. clearing notifications).
                    .capture_any_mouse_down(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        this.cancel_leave();
                        if !this.shell.read(cx).sidebar_open {
                            this.shell.update(cx, |s, cx| s.set_sidebar(true, cx));
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        if *hovered {
                            this.cancel_leave();
                        } else if !this.shell.read(cx).sidebar_open
                            && !crate::state::config(cx).read(cx).get().sidebar.pinned()
                        {
                            this.schedule_sidebar_leave(window, cx);
                        }
                    }))
                    .child(crate::glass::legible_over(text_glass(clear_panels), fill.with_alpha(fill.alpha() * side_alpha).hsla(), None, {
                        let pinned = cfg.sidebar.pinned();
                        let header = div()
                            .row()
                            .flex_none()
                            .items_center()
                            .gap(px(tokens::XS))
                            .child(tabs)
                            .child(crate::kit::icon_button(
                                "sidebar-pin",
                                if pinned { "pin" } else { "pin-off" },
                                icon_btn,
                                if pinned {
                                    palette.primary
                                } else {
                                    palette.on_surface_variant
                                },
                                pinned.then(|| match crate::m3::on() {
                                    true => crate::m3::Tone::secondary_container(&palette).bg,
                                    false => palette.primary.with_alpha(PIN_TINT_ALPHA),
                                }),
                                move |_, cx| {
                                    crate::state::update_config(cx, |c| {
                                        c.sidebar.set_pinned(!pinned)
                                    })
                                },
                            ))
                            .child(crate::kit::icon_button(
                                "sidebar-close",
                                "close",
                                icon_btn,
                                palette.on_surface_variant,
                                None,
                                |_, cx| {
                                    crate::state::update_config(cx, |c| {
                                        c.sidebar.set_pinned(false)
                                    });
                                    let shell = crate::state::shell(cx);
                                    shell.update(cx, |s, cx| s.set_sidebar(false, cx));
                                },
                            ));
                        let scroll = div()
                            .id("sidebar-scroll")
                            .overflow_y_scroll()
                            .track_scroll(&scroll_handle)
                            .p(px(sidebar_pad_px()))
                            .flex()
                            .flex_col()
                            .gap(px(card_gap));
                        let with_bar = |scroll| {
                            crate::scrollbar::with_scrollbar(
                                scroll,
                                &scroll_handle,
                                &scroll_bar,
                                &palette,
                            )
                        };
                        match side_look.tab_position {
                            // The header scrolls with the cards (the shipped layout).
                            TabPosition::Top => {
                                with_bar(scroll.size_full().child(header).child(cards))
                                    .size_full()
                                    .into_any_element()
                            }
                            // Pinned under the scrolling cards.
                            TabPosition::Bottom => div()
                                .size_full()
                                .flex()
                                .flex_col()
                                .child(
                                    with_bar(scroll.flex_1().min_h(px(0.0)).child(cards))
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .flex()
                                        .flex_col(),
                                )
                                .child(
                                    div()
                                        .px(px(sidebar_pad_px()))
                                        .pb(px(sidebar_pad_px()))
                                        .child(header),
                                )
                                .into_any_element(),
                        }
                    }))
                    .children(tab_menu)
                    .child(self.mask.region()),
            );
        }
        // A panel drawn over the sidebar is solid there, whatever
        // `panels.opacity`: the sidebar never shows through it.
        let over_sidebar = self.panel_visible
            && self
                .sidebar_bounds
                .is_some_and(|s| s.intersects(&self.panel.value()));
        // Fade & slide panels fade in with their travel.
        let panel_fade = if cfg.panels.animation == mandara_config::surfaces::PanelAnimation::Slide
        {
            progress
        } else {
            1.0
        };
        // The bar the open panel came out of: the main bar, a side bar or
        // an extra bar.
        let panel_zone = self
            .panel_slot
            .and_then(|s| zone_kind(s.0, self.extras.len()));
        let pm = self.panel_slot.map_or(m, |s| self.slot_metrics(s));
        let (p_attached, p_vertical, p_right, p_bottom) = (
            pm.attached(),
            pm.vertical,
            pm.position == BarPosition::Right,
            pm.position == BarPosition::Bottom,
        );
        let p_pill_radius = match panel_zone {
            Some(Zone::Side(s, _)) => self.sides[s].pill_radius(),
            Some(Zone::Extra(e, _)) => f32::from(self.extras[e].geometry.pill_radius),
            _ => f32::from(pill_radius),
        };
        // A separate side bar's or an extra bar's panel takes that bar's
        // own fill.
        let panel_bar_fill = match panel_zone {
            Some(Zone::Side(s, _)) if !cfg.side_bars_join_on(&self.monitor) => self.side_fill(&cfg, s, &palette),
            Some(Zone::Extra(e, _)) => side_bars::extra_bar_fill(&self.extras[e].bar, &palette),
            _ => bar_fill.with_alpha(fill.alpha() * ranges::OPACITY.clamp(cfg.bar().opacity, 1.0)),
        };
        // Over the sidebar a panel is solid, whatever it is made of.
        let clear_panel = clear_panels && !over_sidebar;
        // It is blurred like that bar, unless it carries its own frosted
        // wallpaper or is only fading in.
        let panel_blurred = match panel_zone {
            Some(Zone::Extra(e, _)) => self.extras[e].bar.blur,
            _ => cfg.bar().blur,
        } && !menu_glass
            && !clear_panel
            && panel_fade >= BLUR_FROM_ALPHA;
        // What the panel's text stands on.
        let panel_ground = if p_attached {
            panel_bar_fill.with_alpha(panel_opacity(panel_bar_fill.alpha(), panel_alpha, over_sidebar))
        } else {
            fill.with_alpha(panel_opacity(fill.alpha(), panel_alpha, over_sidebar))
        };
        if self.panel_visible {
            let b = self.panel.value();
            let (x, y, w, h) = (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            );
            // Choreography stretch: while it pours, the shape (only its
            // fill, never its content box or input region) leads its
            // travel a little; at rest the stretch is zero.
            let (x, y, w, h) = pour(
                &mandara_core::choreo::choreography(),
                (x, y, w, h),
                self.panel.velocity(),
                p_vertical,
                p_right,
                p_bottom,
            );
            let panel_fill = if clear_panel { gpui::transparent_black() } else { panel_ground.hsla() };
            let panel_glass = if clear_panel {
                // (Through the bar it came out of, to that bar's outer edge.)
                let behind = if pm.floating_frame { pm.height } else { PANEL_BEHIND_PX };
                clear_layer(fill, panel_fade, crate::glass::cast(!p_attached, cfg.panels.shadow_strength), behind, !clear_bars)
            } else {
                crate::glass::Layer::Blur(self.blur.layer(panel_blurred && panel_fill.a < OPAQUE_ALPHA))
            };
            let panel_shape = Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            };
            let drawer = if p_attached {
                let panel_seam = if panel_fill.a >= OPAQUE_ALPHA && panel_fade >= OPAQUE_ALPHA {
                    seam
                } else {
                    0.0
                };
                let (edge, x, y, w, h) = if p_vertical && p_right {
                    (Edge::Right, x, y, w + panel_seam, h)
                } else if p_vertical {
                    (Edge::Left, x - panel_seam, y, w + panel_seam, h)
                } else if p_bottom {
                    (Edge::Bottom, x, y, w, h + panel_seam)
                } else {
                    (Edge::Top, x, y - panel_seam, w, h + panel_seam)
                };
                let end = DrawerEnd::flared(panel_radius, pm.flare);
                let drawer_fill =
                    attached_panel_drawer_fill(panel_fill, panel_bar_fill.hsla(), menu_glass);
                panel_glass.drawer(edge, (x, y, w, h), end, end, scale);
                edge_drawer_ends(edge, x, y, w, h, end, end, drawer_fill, scale)
            } else {
                let radius = px(p_pill_radius + (panel_radius - p_pill_radius) * progress);
                panel_glass.rounded(panel_shape, Corners::all(radius));
                let shape = place(panel_shape).rounded(radius);
                if clear_panel {
                    shape.into_any_element()
                } else {
                shape
                .bg(panel_fill)
                .children(crate::components::grain::layer(
                    crate::components::grain::Slot::Panels,
                    Corners::all(radius),
                ))
                // One even hairline edge + soft elevation (the old
                // top-highlight / bottom-shade rim faded along the
                // corners and looked patchy over busy wallpapers).
                .border(px(crate::plugins::panel_fx::edge_px()))
                .border_color(
                    crate::plugins::panel_fx::surface_edge(
                        &palette,
                        cfg.theme.adjustments.rim_intensity,
                    )
                    .hsla(),
                )
                .shadow(crate::plugins::panel_fx::elevation_scaled(
                    &palette,
                    progress,
                    cfg.panels.shadow_strength,
                ))
                // Inked: the shaded corner's halftone / hatching.
                .when_some(crate::plugins::panel_fx::ink_texture(&palette), |el, t| {
                    el.overflow_hidden().child(t)
                })
                .into_any_element()
                }
            };
            // The main menu's glass shows your wallpaper, blurred, not
            // whatever sits on the desktop behind it (clipped like the
            // panel's content: square where it joins an attached bar).
            if let Some(frost) = menu_frost {
                let (out_w, out_h) = crate::plugins::dock::output_size(&self.monitor, cx);
                let dy = if bottom { out_h - self.surface.1 } else { 0.0 };
                // Match the drawer's rounding rule: attached drawers use snap_rect,
                // floating panels use raw bounds so GPUI rounds both edges identically.
                let (sx, sy, sw, sh) = if p_attached {
                    mandara_core::frame::snap_rect(x, y, w, h, scale)
                } else {
                    (x, y, w, h)
                };
                let snapped_b = Bounds {
                    origin: point(px(sx), px(sy)),
                    size: size(px(sw), px(sh)),
                };
                root = root.child(
                    place(snapped_b)
                        .overflow_hidden()
                        .opacity(panel_fade)
                        .when(p_attached && p_vertical && !p_right, |el| {
                            el.rounded_r(px(panel_radius))
                        })
                        .when(p_attached && p_vertical && p_right, |el| {
                            el.rounded_l(px(panel_radius))
                        })
                        .when(p_attached && !p_vertical && !p_bottom, |el| {
                            el.rounded_b(px(panel_radius))
                        })
                        .when(p_attached && !p_vertical && p_bottom, |el| {
                            el.rounded_t(px(panel_radius))
                        })
                        .when(!p_attached, |el| el.rounded(px(panel_radius)))
                        .child(
                            gpui::StyledImage::object_fit(
                                gpui::img(gpui::ImageSource::Render(frost)),
                                gpui::ObjectFit::Cover,
                            )
                            .absolute()
                            .left(px(-sx))
                            .top(px(-(sy + dy)))
                            .w(px(out_w))
                            .h(px(out_h)),
                        ),
                );
            }
            root = root.child(if panel_fade < 1.0 {
                div()
                    .absolute()
                    .size_full()
                    .opacity(panel_fade)
                    .child(drawer)
                    .into_any_element()
            } else {
                drawer
            });
            // Grain over an attached drawer's body (its rounded free corners).
            if p_attached && !clear_panel {
                root = root.children(
                    crate::components::grain::layer(
                        crate::components::grain::Slot::Panels,
                        Corners::all(px(panel_radius)),
                    )
                    .map(|g| {
                        place(Bounds {
                            origin: point(px(x), px(y)),
                            size: size(px(w), px(h)),
                        })
                        .opacity(panel_fade)
                        .child(g)
                    }),
                );
            }
        }

        // ── Floating pill glass per zone ──────────────────────────────────
        if pill_alpha > PILL_VISIBLE_EPSILON {
            for g in &self.groups {
                let b = g.value();
                if f32::from(b.size.width) < 1.0 {
                    continue;
                }
                bar_glass.fading(
                    shifted(b),
                    f32::from(pill_radius),
                    pill_alpha,
                    (pill_alpha >= BLUR_FROM_ALPHA).then(|| bar_layer(pill_alpha)),
                );
                root = root.child(
                    place(shifted(b))
                        .opacity(pill_alpha)
                        .rounded(pill_radius)
                        .bg(bar_fill_h)
                        .children(bar_grain(pill_radius))
                        .shadow(bar_depth(&bar_rim))
                        .when(bar_ink > 0.0 && !main_flies, |el| {
                            el.border(px(bar_ink)).border_color(ink_color.hsla())
                        })
                        // Empty space on a pill or the island: the main
                        // menu or desktop edit mode (bar.right_click).
                        .when(!click_through, |el| el.empty_bar_space(cx))
                        .when(!click_through, |el| el.child(self.mask.region())),
                );
            }
        }

        // ── Extra bars' glass ─────────────────────────────────────────────
        for (i, extra) in self.extras.iter().enumerate() {
            if !extra.on {
                continue;
            }
            let m = &extra.metrics;
            let extra_fill = side_bars::extra_bar_fill(&extra.bar, &palette);
            let key = rearrange::key_of(&extra.id);
            let flies = self.bar_flies(key);
            let fill = if clear_bars { gpui::transparent_black() } else { extra_fill.hsla() };
            let radius = extra.geometry.pill_radius;
            let rim_k = ranges::INTENSITY.clamp(extra.bar.rim_intensity, 1.0)
                * if crate::style::borders() { 1.0 } else { 0.0 };
            let rim_width = ranges::BAR_RIM_WIDTH.clamp(
                extra.bar.rim_width,
                mandara_config::surfaces::defaults::BAR_RIM_WIDTH_PX,
            );
            let rim = mandara_core::glass_rim_width(
                palette
                    .specular_rim_light
                    .with_alpha(RIM_LIGHT_ALPHA * rim_k),
                palette
                    .specular_rim_shadow
                    .with_alpha(RIM_SHADOW_ALPHA * rim_k),
                rim_width,
            );
            let shadow = if extra.bar.shadow || crate::style::ink_shadow() > 0.0 {
                crate::plugins::panel_fx::elevation_scaled(&palette, 1.0, extra.bar.shadow_strength)
            } else {
                Vec::new()
            };
            let depth: Vec<gpui::BoxShadow> = if clear_bars || flies { Vec::new() } else { shadow.iter().chain(&rim).cloned().collect() };
            let shape_radius = if m.attached() {
                m.frame_radius()
            } else {
                f32::from(radius)
            };
            let glass = if clear_bars {
                clear_layer(extra_fill, 1.0, crate::glass::cast(extra.bar.shadow, extra.bar.shadow_strength), 0.0, false)
            } else {
                crate::glass::Layer::Blur(self.blur.layer(extra.bar.blur && fill.a < OPAQUE_ALPHA))
            };
            let glass = rearrange::Frame {
                layer: glass,
                notes: self.shapes.clone(),
                bar: key,
                coat: rearrange::Coat {
                    fill: extra_fill,
                    shadow: crate::glass::cast(extra.bar.shadow, extra.bar.shadow_strength),
                    rim: (rim_k, rim_width),
                    blur: extra.bar.blur,
                },
                flies,
            };
            let fill = glass.fill(fill);
            let mut draw = |b: Bounds<Pixels>| {
                glass.rounded(b, px_snap(shape_radius));
                place(b)
                    .id(("extra-bar", i))
                    .rounded(px(px_snap(shape_radius)))
                    .bg(fill)
                    .children((!flies).then(|| self::bar_grain(px(shape_radius))).flatten())
                    .shadow(depth.clone())
                    // Empty space on this bar: its own right-click, middle
                    // click and scroll settings.
                    .when(!extra.bar.click_through, |el| {
                        el.empty_bar_space_for(extra.bar.clone(), cx)
                    })
                    .when(!extra.bar.click_through, |el| el.child(self.mask.region()))
            };
            if extra.geometry.separate_pills {
                for pill in extra.geometry.pills {
                    if f32::from(pill.size.width) >= 1.0 {
                        root = root.child(draw(self.extra_rect(extra, pill)));
                    }
                }
            } else {
                root = root.child(draw(self.extra_rect(extra, extra.geometry.backdrop)));
            }
        }
        // Each extra bar's own reveal strip / hover band.
        root = root.children(self.extra_autohide_layers(cx));

        // ── Bars and items on their way to a new arrangement ──────────────
        if self.flight.is_some() {
            let sheet = |body: Color, opacity: f32, shadow: f32| clear_layer(body, opacity, shadow, 0.0, false);
            let sheet: Option<&dyn Fn(Color, f32, f32) -> crate::glass::Layer> = if clear_bars { Some(&sheet) } else { None };
            root = root
                .children(self.flight_shapes(&palette, sheet, scale))
                .children(self.flight_tiles());
        }

        // ── Slot chips + content ──────────────────────────────────────────
        let active_slot = if panel_open { self.panel_slot } else { None };
        // A floating panel's chip stays lit like an open one.
        let floating_ids = crate::floating::live_ids(cx);
        let bar_weight = gpui::FontWeight(f32::from(cfg.bar().font_weight(cfg.typography.weight)));
        let (capsule_fill, capsule_edge) = capsule_colors(cfg.bar(), &palette);
        let hover_k = if cfg.bar().hover_highlight {
            HOVER_CHIP_TINT_ALPHA
        } else {
            0.0
        };
        let main_look = ZoneLook {
            m,
            pill_radius: f32::from(pill_radius),
            room: m.height - m.chip_inset() * 2.0,
            group_capsule: cfg.bar().capsules
                && attached
                && !cfg.bar().item_capsules
                && !Self::placed_capsule(self.zones.iter().flatten()),
            item_capsules: cfg.bar().item_capsules,
            fill_strength: cfg.bar().capsule_strength(),
            fill: capsule_fill,
            edge: if crate::style::ink_outline() > 0.0 {
                Some(crate::plugins::panel_fx::ink(&palette))
            } else {
                cfg.bar().capsule_outline.then_some(capsule_edge)
            },
            accent: palette.primary,
            hover: palette.on_surface.with_alpha(hover_k),
            separator: cfg.bar().separator,
            items: crate::bar::items::ItemLook {
                item: cfg.bar().item_shape,
                icon: cfg.bar().icon_shape,
                radius: m.radius,
                vertical: m.vertical,
            },
            icon_fill: crate::bar::items::icon_color(cfg.bar().icon_fill, capsule_fill, &palette),
            under: bar_fill
                .with_alpha(fill.alpha() * ranges::OPACITY.clamp(cfg.bar().opacity, 1.0)),
            text_px: bar_text_px(&cfg),
            weight: bar_weight,
        };
        let side_looks = [
            self.side_look(&cfg, 0, &palette),
            self.side_look(&cfg, 1, &palette),
        ];
        let extra_looks: Vec<ZoneLook> = (0..self.extras.len())
            .map(|e| self.extra_look(e, &cfg, &palette))
            .collect();
        // What the items look like now, for a change of arrangement to set
        // out from.
        let mut chips = std::mem::take(&mut self.chips);
        chips.clear();
        self.grounds.clear();
        for z in 0..zone_count(self.extras.len()) {
            let look = match zone_kind(z, self.extras.len()) {
                None => continue,
                Some(Zone::Side(s, _)) if !self.sides[s].on => continue,
                Some(Zone::Side(s, _)) => &side_looks[s],
                Some(Zone::Extra(e, _)) if !self.extras[e].on => continue,
                Some(Zone::Extra(e, _)) => &extra_looks[e],
                Some(Zone::Main(_)) => &main_look,
            };
            let slot_behind = if matches!(zone_kind(z, self.extras.len()), Some(Zone::Side(..))) { side_behind } else { None };
            let zm = &look.m;
            let zone_vertical = zm.vertical;
            let rest = self.slot_rects(z);
            // Where they are now: not there yet while the bars change.
            let spots: smallvec::SmallVec<[Option<rearrange::Spot>; 16]> = self
                .zone(z)
                .into_iter()
                .flatten()
                .zip(&rest)
                .enumerate()
                .map(|(i, (slot, rest))| self.spot((z, i), slot.host.as_ref(), *rest))
                .collect();
            // (Where they will be: their capsules and marks are theirs there.)
            let rects: SlotRects = rest.iter().zip(&spots).map(|(rest, spot)| spot.map(|spot| rest.unwrap_or(spot.rect))).collect();
            let arrival = self.bar_arrival(z);
            // Edge-frame chips take the bar radius; chips inside a pill or
            // the island stay concentric with it.
            let chip_radius = rects
                .iter()
                .flatten()
                .next()
                .map(|r| {
                    let half = f32::from(r.size.height.min(r.size.width)) / 2.0;
                    if zm.attached() {
                        zm.radius.min(half)
                    } else {
                        crate::style::concentric(look.pill_radius, zm.pill_inset()).min(half)
                    }
                })
                .unwrap_or(FALLBACK_CHIP_RADIUS_PX);
            // `bar.capsules` / an island side bar: the zone's chips sit on
            // one soft capsule.
            if look.group_capsule
                && arrival > HIDDEN_EPSILON
                && let Some(u) = layout::union_iter(rects.iter().flatten().copied())
            {
                let (pad_x, pad_y) = if zone_vertical {
                    (0.0, CAPSULE_PAD_PX)
                } else {
                    (CAPSULE_PAD_PX, 0.0)
                };
                let (x, y) = (f32::from(u.origin.x) - pad_x, f32::from(u.origin.y) - pad_y);
                let (w, h) = (
                    f32::from(u.size.width) + pad_x * 2.0,
                    f32::from(u.size.height) + pad_y * 2.0,
                );
                let ground = rearrange::Ground {
                    rect: Bounds {
                        origin: point(px(px_snap(x)), px(px_snap(y))),
                        size: size(px(px_snap(w)), px(px_snap(h))),
                    },
                    radius: chip_radius + CAPSULE_PAD_PX * 0.5,
                    fill: look.fill,
                    edge: look.edge,
                    shown: arrival,
                };
                root = root.child(ground.draw(1.0));
                self.grounds.push(ground);
            }
            // `bar.item_capsules` / a pills side bar: every item on a
            // capsule of its own.
            // Their shapes (`bar.item_shape` / `bar.icon_shape`), one per
            // visible item in screen order.
            let tiles: smallvec::SmallVec<[Option<crate::bar::items::Placed>; 16]> =
                if self.zone(z).is_some_and(|slots| slots.iter().any(|slot| look.capsule(slot))) {
                    let item_look = crate::bar::items::ItemLook {
                        radius: chip_radius,
                        ..look.items
                    };
                    let slots = self.zone(z);
                    let mut on: smallvec::SmallVec<[bool; 16]> = smallvec::SmallVec::new();
                    let mut visible: smallvec::SmallVec<[usize; 16]> = smallvec::SmallVec::new();
                    for (i, r) in rects.iter().enumerate() {
                        if r.is_none() {
                            continue;
                        }
                        visible.push(i);
                        on.push(slots.and_then(|slots| slots.get(i)).is_some_and(|slot| look.capsule(slot)));
                    }
                    // A pill's second row starts a new run of capsules.
                    let row_start = if zone_vertical {
                        0
                    } else {
                        visible
                            .windows(2)
                            .position(|w| rects[w[0]].zip(rects[w[1]]).is_some_and(|(a, b)| !same_row(&a, &b)))
                            .map_or(0, |at| at + 1)
                    };
                    let (first, second) = on.split_at(row_start);
                    rects
                        .iter()
                        .enumerate()
                        .map(|(i, r)| {
                            let pos = visible.iter().position(|&slot| slot == i)?;
                            let (index, count) = match pos.checked_sub(row_start) {
                                Some(pos) => crate::bar::items::capsule_run(second, pos)?,
                                None => crate::bar::items::capsule_run(first, pos)?,
                            };
                            let (r, spot) = ((*r)?, spots[i]?);
                            let placed = crate::bar::items::tile(&item_look, r, zm.screen_index(index, count), count);
                            Some(if spot.rect == r { placed } else { rearrange::carried(placed, &r, &spot) })
                        })
                        .collect()
                } else {
                    smallvec::SmallVec::new()
                };
            for (i, placed) in tiles.iter().enumerate() {
                let Some(placed) = placed else { continue };
                let Some(slot) = self.zone(z).and_then(|slots| slots.get(i)) else { continue };
                let color = self.tile_color(slot, look, placed, &palette);
                let shown = spots[i].map_or(1.0, |spot| spot.tile);
                let fade = |c: Color| if shown < 1.0 { c.with_alpha(c.alpha() * shown) } else { c };
                root = root.child(item_tile(placed, fade(color), look.edge.map(fade)));
            }
            // Separator marks centred in the gaps between visible chips.
            if look.separator != BarSeparator::None && arrival >= 1.0 {
                let mut prev: Option<Bounds<Pixels>> = None;
                for r in rects.iter().flatten() {
                    if let Some(p) = prev {
                        // None from the end of one row to the start of the next.
                        if !zone_vertical && !same_row(&p, r) {
                            prev = Some(*r);
                            continue;
                        }
                        // Centred in the gap along the bar (x, or y beside a side bar).
                        let (gap_mid, mid_y, w, h) = if zone_vertical {
                            let mid_x = f32::from(r.origin.x) + f32::from(r.size.width) / 2.0;
                            let gap_y = (f32::from(p.origin.y + p.size.height)
                                + f32::from(r.origin.y))
                                / 2.0;
                            let (w, h) = match look.separator {
                                BarSeparator::Dot => (SEPARATOR_DOT_PX, SEPARATOR_DOT_PX),
                                _ => (
                                    f32::from(r.size.width) * SEPARATOR_LINE_FRAC,
                                    SEPARATOR_LINE_W_PX,
                                ),
                            };
                            (mid_x, gap_y, w, h)
                        } else {
                            // The gap's two sides, whichever item reads first.
                            let gap_mid = f32::from(
                                (p.origin.x + p.size.width).min(r.origin.x + r.size.width) + p.origin.x.max(r.origin.x),
                            ) / 2.0;
                            let mid_y = f32::from(r.origin.y) + f32::from(r.size.height) / 2.0;
                            let (w, h) = match look.separator {
                                BarSeparator::Dot => (SEPARATOR_DOT_PX, SEPARATOR_DOT_PX),
                                _ => (
                                    SEPARATOR_LINE_W_PX,
                                    f32::from(r.size.height) * SEPARATOR_LINE_FRAC,
                                ),
                            };
                            (gap_mid, mid_y, w, h)
                        };
                        root = root.child(
                            div()
                                .absolute()
                                .left(px(px_snap(gap_mid - w / 2.0)))
                                .top(px(px_snap(mid_y - h / 2.0)))
                                .w(px(w))
                                .h(px(h))
                                .rounded_full()
                                .bg(palette.on_surface.with_alpha(SEPARATOR_ALPHA).hsla()),
                        );
                    }
                    prev = Some(*r);
                }
            }
            for (i, slot) in self.zone(z).into_iter().flatten().enumerate() {
                let lift = slot.hover.value().clamp(0.0, 1.0);
                let active = active_slot == Some((z, i)) || floating_ids.contains(&slot.id);
                if let Some(r) = rects[i] {
                    let tint = if active {
                        look.accent.with_alpha(ACTIVE_CHIP_TINT_ALPHA)
                    } else {
                        look.hover.with_alpha(look.hover.alpha() * lift)
                    };
                    let has_action = slot.panel.is_some() || slot.on_click.is_some();
                    let id = slot.id.clone();
                    let id2 = id.clone();
                    // (An item on its way is pressed where it is seen.)
                    let r = spots[i].map_or(r, |spot| spot.rect);
                    root = root.child(
                        place(r)
                            .id(("slot", z * SLOT_ID_STRIDE + i))
                            // Presses on a chip are never "outside": the
                            // chip toggles its own panel.
                            .occlude()
                            .rounded(px(chip_radius))
                            // On a shaped tile the wash follows the tile.
                            .when_some(tiles.get(i).copied().flatten(), |el, placed| {
                                use crate::components::surfaces::Surface as _;
                                el.with_corners(crate::bar::items::wash_corners(&placed))
                            })
                            // Click-through bars: only the chips take input.
                            // (And between two bars, what is on its way.)
                            .when(click_through || self.flight.is_some(), |el| el.child(self.mask.region()))
                            .bg(tint.hsla())
                            .when(has_action, |el| el.cursor_pointer())
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                                if *hovered && !window.is_window_hovered() {
                                    return;
                                }
                                if let Some(slot) = this.zone_mut(z).and_then(|zn| zn.get_mut(i)) {
                                    slot.hovered = *hovered;
                                }
                                // Back on the panel's own chip: keep it open.
                                if *hovered && this.panel_slot == Some((z, i)) {
                                    this.cancel_leave();
                                }
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                let Some(slot) = this.zone(z).and_then(|zn| zn.get(i)) else {
                                    return;
                                };
                                let (handler, has_panel, shell) = (
                                    slot.on_click.clone(),
                                    slot.panel.is_some(),
                                    this.shell.clone(),
                                );
                                // The panel comes out of this chip, even when
                                // the plugin is placed twice.
                                this.origin = Some((z, i));
                                // A plugin's own click handler wins (it may
                                // toggle its panel itself); otherwise the
                                // chip toggles the panel. Either opens on
                                // this bar's output only.
                                crate::state::on_bar(&this.monitor, cx, |cx| {
                                    if let Some(handler) = handler {
                                        mandara_plugins::guard(
                                            &format!("plugin `{id}` click"),
                                            || handler(window, cx),
                                        );
                                    } else if has_panel {
                                        shell.update(cx, |s, cx| s.toggle_panel(&id, cx));
                                    }
                                });
                            }))
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                                    // A plugin's chip owns its right-click; never
                                    // fall through to the bar's main menu.
                                    cx.stop_propagation();
                                    if let Some(handler) = this
                                        .zone(z)
                                        .and_then(|zn| zn.get(i))
                                        .and_then(|s| s.on_secondary_click.clone())
                                    {
                                        this.origin = Some((z, i));
                                        crate::state::on_bar(&this.monitor, cx, |cx| {
                                            mandara_plugins::guard(
                                                &format!("plugin `{id2}` right-click"),
                                                || handler(window, cx),
                                            )
                                        });
                                    }
                                }),
                            ),
                    );
                }
                // Content lays out at its intrinsic width inside a cached
                // host spanning the rest of the surface; the host records
                // that width (see [`ChipHost`]). Its bounds only change when
                // the chip moves, so an idle chip is replayed, not rebuilt.
                let Some(host) = slot.host.clone() else {
                    continue;
                };
                // A bar made slimmer or wider: the item fits itself anew.
                if slot.room.replace(look.room) != look.room {
                    let host = host.entity_id();
                    window.on_next_frame(move |_, cx| cx.notify(host));
                }
                // The host spans the slot's fitted limit along the bar (the
                // content is at most that long; see [`ChipHost`]), and clips
                // content that can't shrink to it.
                let limit = slot.limit.get().unwrap_or(f32::INFINITY);
                let natural = content_length(slot, zone_vertical, look.room);
                let out = rest[i].is_none().then(|| self.squeezed_out(&host)).flatten();
                let clamped = out.as_ref().map_or(rest[i].is_some() && natural >= limit - SQUEEZED_EPSILON_PX, |out| out.clamped);
                // Padded along the bar, or centred in a squared-up item.
                let capsule = zm.capsule_min > 0.0 && slot.capsule;
                let lead = zm.content_inset_for(natural.min(limit), capsule);
                let (x, y, w, h) = match rest[i].filter(|_| spots[i].is_some()) {
                    // A side bar's chip: content centred across, padded along.
                    Some(r) if zone_vertical => (
                        f32::from(r.origin.x)
                            + (f32::from(r.size.width) - slot.measured_cross.get()) / 2.0,
                        f32::from(r.origin.y) + lead,
                        self.surface.0,
                        limit.min(self.surface.1),
                    ),
                    // Centred in its chip (the padding either side is equal;
                    // the item in a rail's corner may be shorter than usual).
                    Some(r) => (
                        f32::from(r.origin.x)
                            + (f32::from(r.size.width) - natural.min(limit)).max(0.0) / 2.0,
                        f32::from(r.origin.y),
                        limit.min(self.surface.0),
                        f32::from(r.size.height),
                    ),
                    // Hidden/unmeasured (or left out of a full zone): render
                    // offscreen-left at its own size so it can be measured.
                    None => (
                        OFFSCREEN_X_PX,
                        0.0,
                        self.surface.0,
                        if matches!(
                            zone_kind(z, self.extras.len()),
                            Some(Zone::Side(..) | Zone::Extra(..))
                        ) {
                            zm.height
                        } else {
                            bar_h
                        },
                    ),
                };
                let mut content = Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
                let (mut shown, mut clip) = (1.0, None);
                if let Some(out) = &out {
                    (content, shown, clip) = (out.content, out.shown, out.clip);
                }
                if let (Some(rest), Some(spot)) = (&rest[i], &spots[i]) {
                    if spot.rect != *rest {
                        content = rearrange::along_with(content, rest, &spot.rect);
                    }
                    shown = spot.content;
                    clip = spot.clip.then_some(spot.rect);
                    chips.push(rearrange::Chip {
                        at: (z, i),
                        rect: spot.rect,
                        content,
                        clamped,
                        text_px: look.text_px,
                        weight: look.weight,
                        under: look.under.hsla(),
                        tile: tiles.get(i).copied().flatten().map(|placed| (placed, self.tile_color(slot, look, &placed, &palette), look.edge)),
                        shown: spot.content,
                        tile_shown: spot.tile,
                    });
                }
                root = root.child(rearrange::clipped(content, clip, |el| {
                    el.when(clamped, |el| el.overflow_hidden())
                        .when(shown < 1.0, |el| el.opacity(shown))
                        .text_size(px(look.text_px))
                        .font_weight(look.weight)
                        .when(active, |el| {
                            el.text_color(look.accent.lighten(ACTIVE_TEXT_LIGHTEN).hsla())
                        })
                        .child(crate::glass::legible_over(
                            text_glass(clear_bars),
                            look.under.hsla(),
                            slot_behind,
                            AnyView::from(host).cached(StyleRefinement::default().size_full()),
                        ))
                }));
            }
        }

        self.chips = chips;
        if self.flight.is_some() {
            root = root.children(self.flight_ghosts(text_glass(clear_bars), scale));
        }

        // ── Panel content ─────────────────────────────────────────────────
        let mut bridge_rect = None;
        if let (true, Some(slot)) = (self.panel_visible, self.panel_slot)
            && let Some(spec) = self.panel_spec(slot)
        {
            let b = self.panel.value();
            let target = spec.size.get();
            // The panel only counts as "entered" once its morph settles: a
            // floating panel starts under the pointer (on the pill) and then
            // slides away from it, which must not read as leaving.
            let settled = progress > PANEL_SETTLED_PROGRESS;
            // Floating layouts leave a gap between the pill and its panel:
            // bridge it so crossing it never counts as leaving.
            if !p_attached
                && !matches!(zone_kind(slot.0, self.extras.len()), Some(Zone::Side(..)))
                && let Some(Some(chip)) = self.slot_rects(slot.0).get(slot.1).copied()
            {
                // (Beside a side bar the gap runs across the screen.)
                let (chip_r, panel_r) = if p_vertical {
                    (layout::transpose(chip), layout::transpose(b))
                } else {
                    (chip, b)
                };
                let (cy0, cy1) = (
                    f32::from(chip_r.origin.y),
                    f32::from(chip_r.origin.y + chip_r.size.height),
                );
                let (py0, py1) = (
                    f32::from(panel_r.origin.y),
                    f32::from(panel_r.origin.y + panel_r.size.height),
                );
                let (y0, y1) = if py0 >= cy1 { (cy1, py0) } else { (py1, cy0) };
                if y1 > y0 {
                    // Across to the panel too, when it moved aside (an
                    // open sidebar under its chip, #62).
                    let (chip_x0, chip_x1) = (
                        f32::from(chip_r.origin.x),
                        f32::from(chip_r.origin.x + chip_r.size.width),
                    );
                    let (panel_x0, panel_x1) = (
                        f32::from(panel_r.origin.x),
                        f32::from(panel_r.origin.x + panel_r.size.width),
                    );
                    let x0 = chip_x0.min(panel_x1) - BRIDGE_OVERHANG_PX;
                    let x1 = chip_x1.max(panel_x0) + BRIDGE_OVERHANG_PX;
                    let bridge = Bounds {
                        origin: point(px(x0), px(y0)),
                        size: size(px(x1 - x0), px(y1 - y0)),
                    };
                    let bridge = if p_vertical {
                        layout::transpose(bridge)
                    } else {
                        bridge
                    };
                    bridge_rect = Some(rect_of(bridge));
                    root = root.child(
                        place(bridge)
                            .id("panel-bridge")
                            .on_hover(cx.listener(|this, hovered: &bool, window, _| {
                                // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                                if *hovered && !window.is_window_hovered() {
                                    return;
                                }
                                if *hovered {
                                    this.cancel_leave();
                                }
                            }))
                            .child(self.mask.region()),
                    );
                }
            }
            // Content: the plugin's natural size, widened by the width
            // scale, held inside the (height-capped) panel and its padding.
            let pad = pm.panel_pad;
            // Capped by the expanded panel (never by the animating rect, so
            // the content doesn't re-layout every frame of the morph).
            let expanded = self
                .panel_rects(&cfg, slot)
                .map(|(_, e)| e.size)
                .unwrap_or(b.size);
            let content_w = (target.width * pm.panel_width_scale)
                .min((expanded.width - px(pad * 2.0)).max(px(0.0)));
            let content_h = target
                .height
                .min((expanded.height - px(pad * 2.0)).max(px(0.0)));
            // Pinned to the bar-side edge so the morph reveals it from the
            // bar: its top (top bar), bottom (bottom bar) or side (side bar).
            // Past its resting size the panel bounces, and the content with
            // it, as one surface.
            let swing = |from: Pixels, rest: Pixels, now: Pixels| px(overshoot(from.into(), rest.into(), now.into()));
            let content_top = if p_vertical {
                (b.size.height - content_h) / 2.0
            } else {
                let swing = swing(self.panel_from.height, expanded.height, b.size.height);
                if p_bottom { b.size.height - content_h - px(pad) - swing } else { px(pad) + swing }
            };
            let content_left = if !p_vertical {
                (b.size.width - content_w) / 2.0
            } else {
                let swing = swing(self.panel_from.width, expanded.width, b.size.width);
                if p_right { b.size.width - content_w - px(pad) - swing } else { px(pad) + swing }
            };
            // Choreography: the content enters from its direction and
            // trails the morph (clipped by the panel; none at rest).
            let (cdx, cdy) = panel_content_offset(
                &mandara_core::choreo::choreography(),
                progress,
                p_vertical,
                p_right,
                p_bottom,
                crate::bidi::rtl(),
            );
            let (content_top, content_left) = (content_top + px(cdy), content_left + px(cdx));
            root = root.child(
                place(b)
                    .id("panel")
                    .occlude()
                    .overflow_hidden()
                    .when(panel_fade < 1.0, |el| el.opacity(panel_fade))
                    .when(p_attached && p_vertical && !p_right, |el| el.rounded_r(px(panel_radius)))
                    .when(p_attached && p_vertical && p_right, |el| el.rounded_l(px(panel_radius)))
                    .when(p_attached && !p_vertical && !p_bottom, |el| el.rounded_b(px(panel_radius)))
                    .when(p_attached && !p_vertical && p_bottom, |el| el.rounded_t(px(panel_radius)))
                    .when(!p_attached, |el| el.rounded(px(panel_radius)))
                    .track_focus(&self.focus)
                    .capture_any_mouse_down(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.commit_panel(cx)))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        this.panel_hovered = *hovered;
                        cx.notify();
                        if *hovered {
                            if settled {
                                this.panel_entered = true;
                            }
                            this.panel_shadow.clear();
                            this.cancel_leave();
                        } else if this.panel_entered && !this.panel_committed && !this.tab_hovered {
                            let pointer = window.mouse_position();
                            if this.panel_shadow.leave_counts(f32::from(pointer.x), f32::from(pointer.y)) {
                                this.schedule_panel_leave(window, cx);
                            } else {
                                tracing::debug!(target: "mandara::dismiss", "leave deferred: the panel resized under the pointer");
                            }
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, _| {
                        if settled {
                            this.panel_entered = true;
                        }
                        this.panel_shadow.clear();
                    }))
                    .child(
                        div()
                            .absolute()
                            .top(content_top)
                            .left(content_left)
                            .w(content_w)
                            .h(content_h)
                            .opacity(smoothstep(CONTENT_FADE_FROM, CONTENT_FADE_TO, progress))
                            // Typography → Panels & plugins font.
                            .font_family(f.panels.clone())
                            // Once the morph has settled the content is a
                            // cached view: it rebuilds only when the plugin
                            // notifies, not when a bar chip or hover spring
                            // re-renders the shell. While morphing it renders
                            // every frame (its reveal follows the progress).
                            // (Drawn for the bar it came out of: a side
                            // bar's panel is free at both ends.)
                            .child(crate::glass::legible_over(
                                text_glass(clear_panel),
                                panel_ground.hsla(),
                                menu_behind,
                                crate::bar::oriented(
                                    p_vertical,
                                    if progress >= 1.0 { spec.view.clone().cached(StyleRefinement::default().size_full()).into_any_element() } else { spec.view.clone().into_any_element() },
                                ),
                            )),
                    )
                    // The plugin sizes itself while it renders, after this
                    // view read its size: when that changed, lay the panel
                    // out again on the very next frame instead of whenever
                    // something else happens to redraw the shell (a hover,
                    // a press), which left a stale tall panel around the
                    // shrunk content until the user touched it.
                    .child({
                        let size_cell = spec.size.clone();
                        canvas(
                            move |_, window, _| {
                                if size_cell.get() != target {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_0()
                    })
                    .child(self.mask.region()),
            );
        }

        self.panel_bridge_rect = bridge_rect;

        // ── The panel's corner tab: pin, pop out and copy image ────────────
        if !self.panel_visible {
            self.panel_capture = None;
        }
        let tab_p = self.tab.value().clamp(0.0, 1.0);
        if tab_p > HIDDEN_EPSILON
            && self.panel_visible
            && self.shell.read(cx).panel_on(&self.monitor).is_some()
            && let Some(slot) = self.panel_slot
            && let Some(id) = self.slot_plugin(slot).map(str::to_string)
        {
            let pinned = self.shell.read(cx).is_pinned(&id);
            let capture = self.capture_for(&id, cx);
            let tab_fill = panel_tab_fill(panel_ground, fill.alpha(), menu_glass);
            let tab_seam = if tab_fill.alpha() >= OPAQUE_ALPHA && panel_fade >= OPAQUE_ALPHA {
                seam
            } else {
                0.0
            };
            let controls = if slot == MENU_SLOT { 1.0 } else { 3.0 };
            let len = controls * TAB_BUTTON_PX + (controls - 1.0) * TAB_GAP_PX + 2.0 * TAB_PAD_PX;
            let depth = TAB_BUTTON_PX + 2.0 * TAB_PAD_PX;
            let t = crate::floating::geom::tab(
                rect_of(self.panel.value()),
                pm.position,
                len,
                depth,
                panel_radius + TAB_FLARE_PX,
                crate::bidi::rtl(),
            );
            self.panel_tab_rect = Some(t.rect);
            let d = depth * tab_p;
            let (dx, dy, dw, dh) = match t.edge {
                Edge::Top => (t.rect.x, t.rect.y - tab_seam, t.rect.w, d + tab_seam),
                Edge::Bottom => (t.rect.x, t.rect.y + depth - d, t.rect.w, d + tab_seam),
                Edge::Left => (t.rect.x - tab_seam, t.rect.y, d + tab_seam, t.rect.h),
                Edge::Right => (t.rect.x + depth - d, t.rect.y, d + tab_seam, t.rect.h),
            };
            let end = DrawerEnd::flared(depth / 2.0, TAB_FLARE_PX);
            let tab_shown = if clear_panel {
                // (Overlapping the panel by less than its corner.)
                clear_layer(fill, panel_fade, crate::glass::cast(!p_attached, cfg.panels.shadow_strength), panel_radius.min(depth), false).drawer(t.edge, (dx, dy, dw, dh), end, end, scale);
                gpui::transparent_black()
            } else {
                self.blur
                    .layer(panel_blurred && tab_fill.alpha() < OPAQUE_ALPHA)
                    .drawer(t.edge, (dx, dy, dw, dh), end, end, scale);
                tab_fill.hsla()
            };
            let drawer = edge_drawer_ends(t.edge, dx, dy, dw, dh, end, end, tab_shown, scale);
            // A panel that colours its whole surface colours its tab as well.
            let ground = self.open_panel_cx().map(|shared| (shared.clone(), shared.ground()));
            // (Inside an edge of the panel's own surface it is of that
            // surface.)
            let tint = ground.as_ref().and_then(|(_, ground)| *ground).filter(|_| pm.panel_pad <= 0.0).map(|[top, bottom]| {
                let tint = if t.edge == Edge::Top { bottom } else { top };
                edge_drawer_ends(t.edge, dx, dy, dw, dh, end, end, tint, scale)
            });
            let drawer = div().absolute().top_0().left_0().size_full().child(drawer).children(tint).into_any_element();
            let (pin_id, float_id, monitor) = (id.clone(), id.clone(), self.monitor.clone());
            let ink = palette.on_surface_variant;
            root = root
                .child(if panel_fade < 1.0 {
                    div()
                        .absolute()
                        .size_full()
                        .opacity(panel_fade)
                        .child(drawer)
                        .into_any_element()
                } else {
                    drawer
                })
                .child(
                    crate::glass::legible_over(text_glass(clear_panel), tab_fill.hsla(), None, place(bounds_of(t.rect))
                        .id("panel-tab")
                        .flex()
                        .when(t.vertical, |el| el.flex_col())
                        .items_center()
                        .justify_center()
                        .gap(px(TAB_GAP_PX))
                        .opacity(smoothstep(TAB_CONTENT_FROM, 1.0, tab_p) * panel_fade)
                        .occlude()
                        .capture_any_mouse_down(cx.listener(
                            |this, _: &gpui::MouseDownEvent, _, cx| this.commit_panel(cx),
                        ))
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                            if *hovered && !window.is_window_hovered() {
                                return;
                            }
                            this.tab_hovered = *hovered;
                            if *hovered {
                                this.cancel_leave();
                            } else if this.panel_entered
                                && !this.panel_committed
                                && !this.panel_hovered
                            {
                                this.schedule_panel_leave(window, cx);
                            }
                            cx.notify();
                        }))
                        .when(slot != MENU_SLOT, |row| {
                            row.child(crate::kit::icon_button(
                                "panel-pin",
                                if pinned { "pin" } else { "pin-off" },
                                TAB_BUTTON_PX,
                                if pinned { palette.primary } else { ink },
                                pinned.then_some(palette.primary.with_alpha(PIN_TINT_ALPHA)),
                                move |_, cx| {
                                    let shell = crate::state::shell(cx);
                                    shell.update(cx, |s, cx| {
                                        if s.is_pinned(&pin_id) {
                                            s.unpin_panel(&pin_id, cx);
                                        } else {
                                            s.pin_panel(&pin_id, cx);
                                        }
                                    });
                                },
                            ))
                            .child(crate::kit::icon_button(
                                "panel-float",
                                "external",
                                TAB_BUTTON_PX,
                                ink,
                                None,
                                move |_, cx| {
                                    let (id, monitor) = (float_id.clone(), monitor.clone());
                                    cx.defer(move |cx| {
                                        if let Err(err) =
                                            crate::floating::float(&id, Some(&monitor), None, cx)
                                        {
                                            tracing::warn!("floating `{id}`: {err}");
                                        }
                                    });
                                },
                            ))
                        })
                        .child(crate::panel_capture::button(
                            &capture,
                            self.panel.value(),
                            self.surface,
                            TAB_BUTTON_PX,
                            ink,
                            &palette,
                            window,
                            cx,
                        ))
                        // The panel draws after this is built: a colour that
                        // changed meanwhile is the next frame's.
                        .children(ground.map(|(shared, shown)| {
                            canvas(
                                move |_, window, _| {
                                    if shared.ground() != shown {
                                        window.request_animation_frame();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_0()
                        }))
                        .child(self.mask.region())),
                );
        }

        // ── Sidebar edge gap + hover trigger ──────────────────────────────
        // A floating sidebar leaves a gap at the screen edge: the pointer
        // resting there counts as on the sidebar. Else it closed the
        // hover-opened sidebar, the edge trigger reopened it under the
        // pointer, and the two took turns for as long as it stayed.
        if sidebar_p > HIDDEN_EPSILON && side_inset > 0.0 && !bar_on_sidebar_edge {
            let gap_x = if sidebar_right {
                (sidebar_x + sidebar_w).max(0.0)
            } else {
                0.0
            };
            let gap_w = if sidebar_right {
                (self.surface.0 - gap_x).max(0.0)
            } else {
                sidebar_x.max(0.0)
            };
            self.sidebar_gap_bounds = Some(Bounds::new(
                point(px(gap_x), px(side_top)),
                size(px(gap_w), px(side_h)),
            ));
            root = root.child(
                div()
                    .id("sidebar-edge-gap")
                    .absolute()
                    .left(px(gap_x))
                    .top(px(side_top))
                    .w(px(gap_w))
                    .h(px(side_h))
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        if *hovered {
                            this.cancel_leave();
                        } else if !this.shell.read(cx).sidebar_open
                            && !crate::state::config(cx).read(cx).get().sidebar.pinned()
                        {
                            this.schedule_sidebar_leave(window, cx);
                        }
                    }))
                    .child(self.mask.region()),
            );
        }
        // (A side bar on the sidebar's edge owns that edge: open the
        // sidebar from the bar or a keybind instead.)
        if cfg.sidebar_active()
            && cfg.sidebar_opens_on_hover(&self.monitor)
            && sidebar_p < 0.5
            && !bar_on_sidebar_edge
            && !edge_menu_owns(
                &cfg,
                &self.monitor,
                if sidebar_right {
                    mandara_config::bar_menu::EdgeSide::Right
                } else {
                    mandara_config::bar_menu::EdgeSide::Left
                },
            )
        {
            let h = free_h;
            root = root.child(
                div()
                    .id("sidebar-trigger")
                    .absolute()
                    .left(px(if sidebar_right {
                        self.surface.0 - EDGE_STRIP
                    } else {
                        0.0
                    }))
                    .top(px(top + h * SIDEBAR_TRIGGER_INSET))
                    .w(px(EDGE_STRIP))
                    .h(px(h * (1.0 - SIDEBAR_TRIGGER_INSET * 2.0)))
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        if *hovered {
                            this.cancel_leave();
                            this.shell
                                .update(cx, |s, cx| s.hover_sidebar(&this.monitor, cx));
                        }
                    }))
                    // Real motion on the edge: the arrival GPUI's hover state
                    // misses after a stale repaint.
                    .on_mouse_move(cx.listener(|this, _: &gpui::MouseMoveEvent, window, cx| {
                        if window.is_window_hovered() {
                            this.cancel_leave();
                            this.shell
                                .update(cx, |s, cx| s.hover_sidebar(&this.monitor, cx));
                        }
                    }))
                    .child(self.mask.region()),
            );
        }

        // ── Bar reveal strip / hover band, hot corners, screen corners ────
        let surface = self.surface;
        root = root.children(self.autohide.elements(
            &cfg,
            &self.monitor,
            surface,
            (band_y, band_h),
            EDGE_STRIP,
            &self.mask,
            |v: &mut ShellView| &mut v.autohide,
            cx,
        ));
        root = root.children(self.corners.elements(
            &cfg,
            surface,
            &self.mask,
            |v: &mut ShellView| &mut v.corners,
            cx,
        ));

        // ── Edge triggers: launcher (bottom) and session dock (right) ─────
        let dwell = Duration::from_millis(cfg.edges.dwell_ms);
        let (edge_start, edge_span) = (EDGE_TRIGGER_START, EDGE_TRIGGER_SPAN);
        let (sw, sh) = self.surface;
        // The dock owns the bottom edge while it's on: the launcher is then
        // click-only (`ShellConfig::launcher_hover_enabled`).
        if cfg.launcher_hover_enabled()
            && !edge_menu_owns(
                &cfg,
                &self.monitor,
                if bottom {
                    mandara_config::bar_menu::EdgeSide::Top
                } else {
                    mandara_config::bar_menu::EdgeSide::Bottom
                },
            )
        {
            root = root.child(
                div()
                    .id("edge-bottom")
                    .absolute()
                    .left(px(sw * edge_start))
                    // A bottom bar owns the bottom edge: the trigger moves
                    // to the top edge instead.
                    .top(px(if bottom { 0.0 } else { sh - EDGE_STRIP }))
                    .w(px(sw * edge_span))
                    .h(px(EDGE_STRIP))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        if *hovered {
                            this.arm_edge(EdgeAction::Launcher, dwell, cx);
                        } else {
                            this.edge_task = None;
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                        if this.edge_task.is_none() {
                            this.arm_edge(EdgeAction::Launcher, dwell, cx);
                        }
                    }))
                    .child(self.mask.region()),
            );
        }
        let niri = crate::hub::hub(cx)
            .read(cx)
            .compositor
            .as_ref()
            .is_some_and(|c| c.kind() == mandara_compositor::CompositorKind::Niri);
        // A side bar on the session dock's edge owns that edge.
        let bar_on_session_edge =
            (vertical && right_bar != sidebar_right) || self.sides[usize::from(!sidebar_right)].on;
        if cfg.edges.session_right
            && !niri
            && !bar_on_session_edge
            && !edge_menu_owns(
                &cfg,
                &self.monitor,
                if sidebar_right {
                    mandara_config::bar_menu::EdgeSide::Left
                } else {
                    mandara_config::bar_menu::EdgeSide::Right
                },
            )
        {
            // The session dock takes the edge opposite the sidebar.
            root = root.child(
                div()
                    .id("edge-session")
                    .absolute()
                    .left(px(if sidebar_right { 0.0 } else { sw - EDGE_STRIP }))
                    .top(px(sh * edge_start))
                    .w(px(EDGE_STRIP))
                    .h(px(sh * edge_span))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        // GPUI re-tests hover on repaint against the last pointer position, stale once the pointer left the surface.
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        if *hovered {
                            this.arm_edge(EdgeAction::Session, dwell, cx);
                        } else {
                            this.edge_task = None;
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                        if this.edge_task.is_none() {
                            this.arm_edge(EdgeAction::Session, dwell, cx);
                        }
                    }))
                    .child(self.mask.region()),
            );
        }
        // ── Unpinned side bars: edge reveal strips / hover bands (on top) ─
        root = root.children(self.side_triggers(&cfg, cx));

        // Hover menus sit on top so the edge the person chose opens them.
        // Built-in edge actions on that edge stay off while the menu is on.
        // The overlay covers this surface, so a hover leave is not the
        // pointer leaving the strip. End the hold only once the overlay is
        // gone and the shell can see the pointer off the strip.
        if self.edge_menu_hold && window.is_window_hovered() {
            self.edge_hold_seen = true;
            self.edge_hold_wait = false;
        }
        let menu_open = crate::bar_menu::shown(cx);
        if edge_hold_ends(
            self.edge_menu_hold,
            menu_open,
            window.is_window_hovered(),
            pointer_on_menu_strip(window, &cfg, &self.monitor, self.surface),
            self.edge_hold_seen,
        ) {
            self.edge_menu_hold = false;
            self.edge_hold_seen = false;
            self.edge_hold_wait = false;
        } else if self.edge_menu_hold
            && !menu_open
            && !window.is_window_hovered()
            && !self.edge_hold_seen
        {
            // The overlay can close while the pointer is already over an
            // application, so this surface never sees a hovered leave.
            // Wait one frame: Escape with the pointer still on the strip
            // becomes hovered again before that frame.
            if self.edge_hold_wait {
                self.edge_menu_hold = false;
                self.edge_hold_wait = false;
            } else {
                self.edge_hold_wait = true;
                window.request_animation_frame();
            }
        }
        for (i, menu) in cfg.edges.menus.iter().enumerate() {
            if !cfg.edge_menu_on(menu, &self.monitor) {
                continue;
            }
            let (left, top, w, h) = match menu.edge {
                mandara_config::bar_menu::EdgeSide::Left => {
                    (0.0, sh * edge_start, EDGE_STRIP, sh * edge_span)
                }
                mandara_config::bar_menu::EdgeSide::Right => {
                    (sw - EDGE_STRIP, sh * edge_start, EDGE_STRIP, sh * edge_span)
                }
                mandara_config::bar_menu::EdgeSide::Top => {
                    (sw * edge_start, 0.0, sw * edge_span, EDGE_STRIP)
                }
                mandara_config::bar_menu::EdgeSide::Bottom => {
                    (sw * edge_start, sh - EDGE_STRIP, sw * edge_span, EDGE_STRIP)
                }
            };
            root = root.child(
                div()
                    .id(("edge-menu", i))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered && !window.is_window_hovered() {
                            return;
                        }
                        if *hovered {
                            if this.edge_menu_hold {
                                return;
                            }
                            let sidebar = crate::state::config(cx)
                                .read(cx)
                                .get()
                                .edges
                                .menus
                                .get(i)
                                .is_some_and(|m| {
                                    m.open == mandara_config::bar_menu::EdgeOpen::Sidebar
                                });
                            this.arm_edge(
                                if sidebar {
                                    EdgeAction::Sidebar
                                } else {
                                    EdgeAction::Menu(i)
                                },
                                dwell,
                                cx,
                            );
                        } else {
                            this.edge_task = None;
                            // The overlay stole the pointer: keep the hold
                            // so Escape or a click does not reopen the menu
                            // while the pointer is still on this edge.
                            if window.is_window_hovered() {
                                this.edge_menu_hold = false;
                            }
                            let sidebar = crate::state::config(cx)
                                .read(cx)
                                .get()
                                .edges
                                .menus
                                .get(i)
                                .is_some_and(|m| {
                                    m.open == mandara_config::bar_menu::EdgeOpen::Sidebar
                                });
                            if sidebar
                                && window.is_window_hovered()
                                && !this.shell.read(cx).sidebar_open
                                && !crate::state::config(cx).read(cx).get().sidebar.pinned()
                            {
                                this.schedule_sidebar_leave(window, cx);
                            }
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                        if this.edge_task.is_none() && !this.edge_menu_hold {
                            let sidebar = crate::state::config(cx)
                                .read(cx)
                                .get()
                                .edges
                                .menus
                                .get(i)
                                .is_some_and(|m| {
                                    m.open == mandara_config::bar_menu::EdgeOpen::Sidebar
                                });
                            this.arm_edge(
                                if sidebar {
                                    EdgeAction::Sidebar
                                } else {
                                    EdgeAction::Menu(i)
                                },
                                dwell,
                                cx,
                            );
                        }
                    }))
                    .child(self.mask.region()),
            );
        }

        // ── Stash: edge catchers, the shake gesture, data drops ──────────
        window.set_accepts_data_drops(crate::plugins::stash::running(cx));
        root = root.children(crate::plugins::stash::catchers(
            &self.monitor,
            self.surface,
            &self.mask,
            cx,
        ));
        root = root.children(crate::plugins::stash::shake_hook(&self.monitor, (0.0, 0.0)));

        // Popups joined to the bar slide with it.
        if cfg.notifications.joined {
            crate::toasts::publish_bar_slide(&self.monitor, self.bar_shift.abs(), cx);
        }
        // The blur goes last: it travels with the frame, while the mask
        // applies at once.
        root.child(self.mask.commit()).child(self.blur.commit())
    }
}

/// Opens the invisible exclusive-zone strips of one output *on demand*.
///
/// Every GPUI window carries a fixed cost (its own swapchain, pipelines,
/// atlases and instance buffers; shader compilation when created), so
/// instead of four strips
/// per output (bar top + bottom, sidebar left + right) only the ones that
/// currently reserve space are created: the bar's edge at start, the
/// sidebar's edge once its mode reserves space, the other bar edge
/// only if the bar moves there. A created strip is kept (it reserves 0 px
/// while unused) so toggling never re-creates surfaces mid-animation.
///
/// In Float mode (the default) the sidebar floats over windows and reserves
/// nothing: reserving on every open makes the compositor re-tile all
/// windows twice per open / close. Push mode asks for exactly that, so its
/// strip is created as soon as the mode is chosen (never on the first open:
/// a new GPUI window mid-slide costs a swapchain and pipelines).
/// Owns an output's strips and their config observer for that output's lifetime.
pub struct ExclusionStrips {
    monitor: String,
    windows: Rc<std::cell::RefCell<Vec<gpui::AnyWindowHandle>>>,
    subscription: gpui::Subscription,
}

impl ExclusionStrips {
    pub fn close(self, cx: &mut App) {
        drop(self.subscription);
        crate::plugins::dock::strips_gone(&self.monitor, cx);
        for handle in self.windows.borrow_mut().drain(..) {
            if cx
                .windows()
                .iter()
                .any(|w| w.window_id() == handle.window_id())
            {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        }
    }
}

pub fn open_exclusion_strips(
    display: Option<gpui::DisplayId>,
    output: (f32, f32),
    monitor: String,
    cx: &mut App,
) -> ExclusionStrips {
    use gpui::layer_shell::Anchor;
    use mandara_core::LayerSurfaceSpec;
    // [bar top, bar bottom, sidebar left, sidebar right]
    // Slots: bar top, bottom, left, right; sidebar left, right.
    let opened: Rc<Cell<[bool; 6]>> = Rc::default();
    let windows = Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened_windows = windows.clone();
    let strips_of = monitor.clone();
    let ensure = move |cx: &mut App| {
        let cfg = config(cx).read(cx).snapshot();
        let sidebar_reserves = sidebar_may_reserve(&cfg);
        let mut state = opened.get();
        let live = crate::bar::gaps::Live::on(&cfg, &monitor, cx);
        for (i, position) in BarPosition::ALL.into_iter().enumerate() {
            let zone = ExclusionView::zone_for(position, &cfg, &monitor, &live);
            if state[i] || zone <= 0.0 {
                continue;
            }
            state[i] = true;
            let (anchor, length) = match position {
                BarPosition::Top => (Anchor::TOP | Anchor::LEFT | Anchor::RIGHT, output.0),
                BarPosition::Bottom => (Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT, output.0),
                BarPosition::Left => (Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM, output.1),
                BarPosition::Right => (Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM, output.1),
            };
            let strip = LayerSurfaceSpec::exclusion_strip(anchor, px(length), px(zone), display);
            match cx.open_window(strip.window_options(), {
                let monitor = monitor.clone();
                move |_, cx| cx.new(|cx| ExclusionView::new(position, cx).on_monitor(monitor))
            }) {
                Ok(handle) => opened_windows.borrow_mut().push(handle.into()),
                Err(err) => {
                    state[i] = false;
                    tracing::error!("exclusion strip: {err:#}");
                }
            }
        }
        for (i, right) in [false, true].into_iter().enumerate() {
            let slot = BarPosition::ALL.len() + i;
            if state[slot] || !sidebar_reserves || cfg.sidebar_on_right() != right {
                continue;
            }
            state[slot] = true;
            let edge = if right { Anchor::RIGHT } else { Anchor::LEFT };
            let strip = LayerSurfaceSpec::exclusion_strip(
                Anchor::TOP | Anchor::BOTTOM | edge,
                px(output.1),
                px(0.0),
                display,
            );
            match cx.open_window(strip.window_options(), {
                let monitor = monitor.clone();
                move |_, cx| cx.new(|cx| SidebarExclusionView::new(right, monitor, cx))
            }) {
                Ok(handle) => opened_windows.borrow_mut().push(handle.into()),
                Err(err) => {
                    state[slot] = false;
                    tracing::error!("sidebar exclusion strip: {err:#}");
                }
            }
        }
        opened.set(state);
    };
    let ensure = Rc::new(ensure);
    ensure(cx);
    let on_config = ensure.clone();
    let subscription = cx.observe(&config(cx), move |_, cx| on_config(cx));
    ExclusionStrips {
        monitor: strips_of,
        windows,
        subscription,
    }
}

/// Whether the sidebar's mode ever reserves its width (Push or Pinned): its
/// exclusion strip is created up front then, never mid-slide.
pub fn sidebar_may_reserve(cfg: &ShellConfig) -> bool {
    cfg.sidebar_active() && cfg.sidebar.mode.reserves_space()
}

/// Whether the sidebar reserves its width right now: always when pinned,
/// while open in Push mode, never in Float mode (it floats as an overlay).
pub fn sidebar_reserves_space(cfg: &ShellConfig, open: bool) -> bool {
    sidebar_may_reserve(cfg) && (cfg.sidebar.pinned() || open)
}

/// Invisible strip on one screen edge reserving the sidebar's width while
/// it is pinned (or open in Push mode), so the compositor tiles windows
/// beside it. One strip lives on each edge; only the one on the sidebar's
/// side reserves.
pub struct SidebarExclusionView {
    config: Entity<ConfigStore>,
    shell: Entity<ShellState>,
    applied: f32,
    right: bool,
    /// The output this strip reserves room on.
    monitor: String,
}

impl SidebarExclusionView {
    pub fn new(right: bool, monitor: String, cx: &mut Context<Self>) -> Self {
        let config = config(cx);
        let shell = crate::state::shell(cx);
        cx.observe(&config, |_, _, cx| cx.notify()).detach();
        // Push mode follows the sidebar opening and closing.
        cx.observe(&shell, |_, _, cx| cx.notify()).detach();
        Self {
            config,
            shell,
            applied: -1.0,
            right,
            monitor,
        }
    }
}

impl Render for SidebarExclusionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cfg = self.config.read(cx).snapshot();
        let open = self.shell.read(cx).sidebar_visible_on(&self.monitor);
        let zone = if sidebar_reserves_space(&cfg, open) && cfg.sidebar_on_right() == self.right {
            cfg.sidebar.width + cfg.sidebar.look.inset_with(cfg.bar())
        } else {
            0.0
        };
        if (zone - self.applied).abs() > ZONE_EPSILON_PX {
            window.set_exclusive_zone(px(zone));
            window.set_input_region(Some(&[]));
            self.applied = zone;
        }
        div().size_full()
    }
}

/// A resize of the bar's exclusive zone waits this long for the value to
/// stop changing (a Studio slider being dragged) before it is applied.
pub const ZONE_SETTLE: Duration = Duration::from_millis(220);

/// When the bar's reserved space follows a new value.
///
/// Every change of an exclusive zone makes the compositor re-tile every
/// window on the output, and each client redraws at its new size. Dragging
/// Studio's bar height applied one per pointer step: all windows (Studio's
/// own among them, moving its slider under the pointer) resized many times
/// a second, and the drag lagged behind the pointer (issue #20). The bar
/// itself still follows each step at once; the space it reserves follows
/// once the value has rested for [`ZONE_SETTLE`]. Reserving space for the
/// first time, releasing it (hide, auto-hide, another edge) and the first
/// value apply at once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ZoneSettle {
    applied: Option<f32>,
    /// A resize waiting for the value to rest, and since when it has.
    pending: Option<(f32, Instant)>,
}

impl ZoneSettle {
    /// The zone to apply now for the wanted `zone`, if any.
    pub fn offer(&mut self, zone: f32, now: Instant) -> Option<f32> {
        let same = |a: f32, b: f32| (a - b).abs() <= ZONE_EPSILON_PX;
        let Some(applied) = self.applied else {
            return self.apply(zone);
        };
        if same(zone, applied) {
            self.pending = None;
            return None;
        }
        if applied <= 0.0 || zone <= 0.0 {
            return self.apply(zone);
        }
        match self.pending {
            Some((value, since)) if same(value, zone) => (now.saturating_duration_since(since)
                >= ZONE_SETTLE)
                .then(|| self.apply(zone))
                .flatten(),
            _ => {
                self.pending = Some((zone, now));
                None
            }
        }
    }

    /// How long until a waiting resize is due (`None`: nothing waits).
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        self.pending
            .map(|(_, since)| ZONE_SETTLE.saturating_sub(now.saturating_duration_since(since)))
    }

    fn apply(&mut self, zone: f32) -> Option<f32> {
        self.applied = Some(zone);
        self.pending = None;
        Some(zone)
    }
}

/// Invisible strip that only reserves the bar's exclusive zone. One strip
/// lives on the top edge and one on the bottom; only the one on the bar's
/// configured edge reserves, so the position can switch live.
pub struct ExclusionView {
    config: Entity<ConfigStore>,
    settle: ZoneSettle,
    /// The dock's room last reserved, and why.
    dock: (DockRoom, f32),
    /// Looks again once a waiting resize is due.
    recheck: Option<Task<()>>,
    position: BarPosition,
    /// The output's connector name (per-output bars / auto-hide).
    monitor: String,
}

impl ExclusionView {
    pub fn new(position: BarPosition, cx: &mut Context<Self>) -> Self {
        let config = config(cx);
        cx.observe(&config, |_, _, cx| cx.notify()).detach();
        // `bar hide` / `bar show` notify the shell state.
        cx.observe(&crate::state::shell(cx), |_, _, cx| cx.notify())
            .detach();
        crate::plugins::dock::observe_inline_fallback(cx, |_, cx| cx.notify()).detach();
        crate::bar::gaps::observe_rows(cx, |_, cx| cx.notify()).detach();
        Self {
            config,
            settle: ZoneSettle::default(),
            dock: Default::default(),
            recheck: None,
            position,
            monitor: String::new(),
        }
    }

    pub fn on_monitor(mut self, monitor: String) -> Self {
        self.monitor = monitor;
        self
    }

    /// The zone this strip should reserve for `cfg` on `monitor`: none when
    /// the bar is hidden there or floats over windows (auto-hide); the bar
    /// plus its gap to windows (`bar.window_gap`) otherwise. A left / right
    /// strip also reserves a pinned side bar's depth, and the bottom one the
    /// dock's where it sits between the bar's pills.
    pub fn zone_for(position: BarPosition, cfg: &ShellConfig, monitor: &str, live: &crate::bar::gaps::Live) -> f32 {
        let scale = crate::style::radius_scale();
        let primary = cfg.bars.primary_id();
        let mut zone = 0.0;
        for (id, bar) in cfg.bars_on_output(monitor) {
            if bar.position != position {
                continue;
            }
            // One reservation rule for every bar: its own auto-hide mode
            // (and the global `bar hide`), exactly as `update_extras`
            // places the stacks.
            if !crate::bar::autohide::reserves(bar) {
                continue;
            }
            let joined = primary == Some(id) && cfg.side_bars_join_on(monitor);
            let m = live.metrics_of(cfg, id, bar, joined, scale);
            zone += layout::exclusive_zone(&m) + bar.window_gap();
        }
        if position.is_vertical() {
            zone += crate::bar::side::reserved(cfg, position == BarPosition::Right, monitor, scale);
        }
        let dock = Self::dock_zone(position, cfg, live);
        // Beside the bar's pills, or after the bar.
        if live.dock == DockRoom::BetweenPills { zone.max(dock) } else { zone + dock }
    }

    /// The dock's part of the strip at `position`.
    pub(crate) fn dock_zone(position: BarPosition, cfg: &ShellConfig, live: &crate::bar::gaps::Live) -> f32 {
        if live.dock == DockRoom::Own || position != BarPosition::Bottom {
            return 0.0;
        }
        cfg.dock.sanitized_reserved().unwrap_or_default()
    }
}

impl Render for ExclusionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cfg = self.config.read(cx).snapshot();
        let live = crate::bar::gaps::Live::on(&cfg, &self.monitor, cx);
        let zone = Self::zone_for(self.position, &cfg, &self.monitor, &live);
        let now = Instant::now();
        // The dock has already moved: its room follows at once.
        let dock = (live.dock, Self::dock_zone(self.position, &cfg, &live));
        let offered = if std::mem::replace(&mut self.dock, dock) == dock { self.settle.offer(zone, now) } else { self.settle.apply(zone) };
        if let Some(zone) = offered {
            window.set_exclusive_zone(px(zone));
            window.set_input_region(Some(&[]));
            self.recheck = None;
            if self.position == BarPosition::Bottom {
                crate::plugins::dock::stand_off(&self.monitor, zone - dock.1, cx);
            }
        } else if let Some(wait) = self.settle.due_in(now) {
            self.recheck = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        div().size_full()
    }
}

/// Overlapping panels fully cover the sidebar, regardless of bar opacity.
fn panel_opacity(base: f32, opacity: f32, over_sidebar: bool) -> f32 {
    if over_sidebar { 1.0 } else { base * opacity }
}

fn attached_panel_drawer_fill(panel_fill: Hsla, bar_fill: Hsla, menu_glass: bool) -> DrawerFill {
    if menu_glass && panel_fill.a < OPAQUE_ALPHA {
        DrawerFill::split(panel_fill, bar_fill)
    } else {
        DrawerFill::uniform(panel_fill)
    }
}

fn panel_tab_fill(panel_ground: Color, frame_alpha: f32, menu_glass: bool) -> Color {
    if menu_glass && panel_ground.alpha() < OPAQUE_ALPHA {
        panel_ground.with_alpha(frame_alpha)
    } else {
        panel_ground
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
    }

    /// Glass has veils where other surfaces have colours: an item's capsule
    /// made of one never turns into a solid plate.
    #[test]
    fn a_container_capsule_stays_a_veil_on_glass() {
        use mandara_config::surfaces::BarCapsuleFill::Container;
        for dark in [true, false] {
            let palette = mandara_theme::engine::default_palette(dark);
            assert!(capsule_color(Container, 2.0, &palette).alpha() > 0.95);
            let glass = crate::glass::on_glass(palette);
            assert!(capsule_color(Container, 2.0, &glass).alpha() <= glass.surface_container_high.alpha());
        }
    }

    #[test]
    fn a_part_of_an_item_stays_inside_it_and_is_as_deep() {
        let chip = rect(100.0, 4.0, 200.0, 30.0);
        assert_eq!(part_of(chip, rect(150.0, 10.0, 24.0, 18.0), false), rect(150.0, 4.0, 24.0, 30.0));
        // The item moved, or got shorter than the part.
        assert_eq!(part_of(chip, rect(20.0, 10.0, 24.0, 18.0), false), rect(100.0, 4.0, 24.0, 30.0));
        assert_eq!(part_of(chip, rect(290.0, 10.0, 24.0, 18.0), false), rect(276.0, 4.0, 24.0, 30.0));
        assert_eq!(part_of(chip, rect(90.0, 10.0, 400.0, 18.0), false), chip);
        let side = rect(4.0, 100.0, 30.0, 200.0);
        assert_eq!(part_of(side, rect(10.0, 290.0, 18.0, 24.0), true), rect(4.0, 276.0, 30.0, 24.0));
    }

    /// Whichever edge the bar is on, the pointer crosses to the panel without
    /// leaving both.
    #[test]
    fn the_way_from_an_item_to_its_panel_has_no_hole() {
        let item = rect(500.0, 500.0, 40.0, 30.0);
        let above = rect(400.0, 200.0, 240.0, 290.0);
        assert_eq!(between(item, above), rect(500.0, 490.0, 40.0, 10.0));
        let below = rect(400.0, 545.0, 240.0, 200.0);
        assert_eq!(between(item, below), rect(500.0, 530.0, 40.0, 15.0));
        let right = rect(552.0, 400.0, 240.0, 200.0);
        assert_eq!(between(item, right), rect(540.0, 500.0, 12.0, 30.0));
        let left = rect(200.0, 400.0, 288.0, 200.0);
        assert_eq!(between(item, left), rect(488.0, 500.0, 12.0, 30.0));
    }

    #[test]
    fn content_follows_only_the_bounce() {
        // Opening: still while it is uncovered, along with the bounce, at rest.
        assert_eq!([30.0, 300.0, 520.0].map(|now| overshoot(30.0, 520.0, now)), [0.0; 3]);
        assert_eq!(overshoot(30.0, 520.0, 531.0), 11.0);
        assert_eq!(overshoot(30.0, 520.0, 516.0), 0.0);
        // An open panel growing by 100 or shrinking by it.
        assert_eq!(overshoot(400.0, 500.0, 400.0), 0.0);
        assert_eq!(overshoot(500.0, 400.0, 500.0), 0.0);
        assert_eq!(overshoot(500.0, 400.0, 394.0), -6.0);
    }

    /// A custom sidebar edge kept to one display leaves the others' own
    /// triggers alone.
    #[test]
    fn a_menu_owns_an_edge_only_on_its_displays() {
        use mandara_config::bar_menu::{EdgeMenu, EdgeOpen, EdgeSide};
        let mut cfg: ShellConfig = toml::from_str(
            "[displays.surfaces.sidebar_hover]\nshow_on = \"selected\"\noutputs = [\"DP-2\"]\n",
        )
        .unwrap();
        cfg.edges.menus = vec![EdgeMenu {
            edge: EdgeSide::Bottom,
            open: EdgeOpen::Sidebar,
            ..Default::default()
        }];
        assert!(edge_menu_owns(&cfg, "DP-2", EdgeSide::Bottom));
        assert!(!edge_menu_owns(&cfg, "eDP-1", EdgeSide::Bottom));
        assert!(!edge_menu_owns(&cfg, "DP-2", EdgeSide::Top));
    }

    #[test]
    fn an_edge_menu_hold_survives_the_overlay_and_ends_off_the_strip() {
        assert!(
            !edge_hold_ends(true, true, false, false, false),
            "the overlay covering the shell is not the pointer leaving"
        );
        assert!(
            !edge_hold_ends(true, false, true, true, true),
            "dismissing with the pointer still on the strip keeps the hold"
        );
        assert!(edge_hold_ends(true, false, true, false, true));
        assert!(
            !edge_hold_ends(true, false, false, false, false),
            "a render before the shell sees the pointer again keeps the hold"
        );
        assert!(
            edge_hold_ends(true, false, false, false, true),
            "leaving the surface after the shell saw the pointer ends the hold"
        );
        assert!(!edge_hold_ends(false, false, true, false, true));
    }

    #[test]
    fn sidebar_overlap_overrides_both_bar_and_panel_opacity() {
        assert_eq!(panel_opacity(0.4, 0.5, true), 1.0);
        assert_eq!(panel_opacity(0.4, 0.5, false), 0.2);
    }

    #[test]
    fn frosted_menu_splits_drawer_flares_to_match_host_bar() {
        let body = gpui::hsla(0.55, 0.3, 0.12, 0.62);
        let bar = gpui::hsla(0.55, 0.3, 0.12, 1.0);
        assert_eq!(
            attached_panel_drawer_fill(body, bar, true),
            DrawerFill::split(body, bar)
        );
        assert_eq!(
            attached_panel_drawer_fill(body, bar, false),
            DrawerFill::uniform(body)
        );
        assert_eq!(
            attached_panel_drawer_fill(bar, bar, true),
            DrawerFill::uniform(bar)
        );
    }

    #[test]
    fn frosted_menu_keeps_hover_tab_opaque() {
        let translucent = Color::oklcha(0.2, 0.05, 220.0, 0.62);
        let opaque = Color::oklcha(0.2, 0.05, 220.0, 1.0);
        assert_eq!(panel_tab_fill(translucent, 1.0, true).alpha(), 1.0);
        assert_eq!(panel_tab_fill(translucent, 1.0, false).alpha(), 0.62);
        assert_eq!(panel_tab_fill(opaque, 1.0, true).alpha(), 1.0);
    }

    #[test]
    fn bar_shape_sliders_re_target_the_pills() {
        let cfg = ShellConfig::default();
        let surface = (2560.0, 1440.0);
        let widths = [120.0, 300.0, 240.0];
        let key = |c: &ShellConfig, scale: f32, w: [f32; 3]| {
            layout_key(w, Metrics::of(c, scale), surface, surface.1)
        };
        let base = key(&cfg, 1.0, widths);
        assert_eq!(
            base,
            key(&cfg, 1.0, [120.2, 299.9, 240.0]),
            "sub-pixel width jitter keeps the layout"
        );
        assert_ne!(
            key(&cfg, 0.5, widths),
            base,
            "the global roundness re-shapes the bar"
        );
        let edits: [fn(&mut ShellConfig); 14] = [
            |c| c.bar_mut().edge_gap += 2.0,
            |c| c.bar_mut().side_gap += 2.0,
            |c| c.bar_mut().corner_radius -= 2.0,
            |c| c.bar_mut().flare_radius += 2.0,
            |c| c.bar_mut().height += 2.0,
            |c| {
                c.bar_mut().position = if c.bar().position == BarPosition::Top {
                    BarPosition::Bottom
                } else {
                    BarPosition::Top
                }
            },
            |c| {
                c.bar_mut().layout = if c.bar().layout == BarLayout::MinimalEdge {
                    BarLayout::FloatingPills
                } else {
                    BarLayout::MinimalEdge
                }
            },
            |c| c.bar_mut().chip_padding += 2.0,
            |c| c.bar_mut().chip_spacing += 2.0,
            |c| c.bar_mut().separator = mandara_config::surfaces::BarSeparator::Dot,
            |c| c.bar_mut().center_align = mandara_config::surfaces::BarCenterAlign::Between,
            |c| c.bar_mut().floating_frame = true,
            |c| c.panels.gap += 2.0,
            |c| c.panels.anchor = mandara_config::surfaces::PanelAnchor::Center,
        ];
        for (i, edit) in edits.iter().enumerate() {
            let mut changed = cfg.clone();
            edit(&mut changed);
            assert_ne!(
                key(&changed, 1.0, widths),
                base,
                "edit {i} must re-layout the bar"
            );
        }
    }

    #[test]
    fn the_reserved_space_follows_a_drag_once_it_rests() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut z = ZoneSettle::default();
        assert_eq!(
            z.offer(34.0, t0),
            Some(34.0),
            "the first value applies at once"
        );
        assert_eq!(z.offer(34.2, at(1)), None, "sub-pixel: nothing to do");
        assert_eq!(z.due_in(at(1)), None);
        // A drag: a new height every 16 ms re-tiles nothing.
        for step in 1..=30u64 {
            assert_eq!(
                z.offer(34.0 + step as f32, at(step * 16)),
                None,
                "step {step} waits"
            );
        }
        let last = at(30 * 16);
        assert_eq!(z.due_in(last), Some(ZONE_SETTLE));
        assert_eq!(
            z.offer(64.0, last + ZONE_SETTLE / 2),
            None,
            "still settling"
        );
        assert_eq!(
            z.offer(64.0, last + ZONE_SETTLE),
            Some(64.0),
            "applied once, at the final value"
        );
        assert_eq!(z.offer(64.0, last + ZONE_SETTLE * 2), None, "and only once");
        // Going back to the applied value cancels a waiting resize.
        assert_eq!(z.offer(70.0, at(2000)), None);
        assert_eq!(z.offer(64.0, at(2010)), None);
        assert_eq!(z.due_in(at(2010)), None);
        // Releasing or reserving the space (hide, auto-hide, another edge)
        // never waits.
        assert_eq!(z.offer(0.0, at(3000)), Some(0.0));
        assert_eq!(z.offer(40.0, at(3001)), Some(40.0));
    }

    #[test]
    fn custom_springs_replace_the_shipped_feel() {
        let mut o = mandara_config::surfaces::SpringOverride::default();
        assert_eq!(spring_for(PANEL_SPRING, &o), (PANEL_SPRING, false));
        o.custom = true;
        o.stiffness = 500.0;
        o.damping = 30.0;
        let (s, custom) = spring_for(PANEL_SPRING, &o);
        assert!(custom);
        assert_eq!((s.stiffness, s.damping), (500.0, 30.0));
    }

    #[test]
    fn zero_leave_delay_never_busy_loops() {
        assert!(
            !leave_initial_wait(Duration::ZERO).is_zero(),
            "zero leave_delay still yields once out of on_hover"
        );
        assert!(
            leave_recheck_wait(Duration::ZERO) >= LEAVE_POLL_FLOOR,
            "zero leave_delay rechecks at a bounded cadence"
        );
        let slow = Duration::from_millis(250);
        assert_eq!(leave_initial_wait(slow), slow);
        assert_eq!(leave_recheck_wait(slow), slow);
    }
}
