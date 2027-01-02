//! Workspaces / tags plugin.
//!
//! Each tag (MangoWM, River, dwl) or workspace (Niri, Hyprland, Umbriel, Sway, scroll) is a pill showing its
//! number and the icons of the apps on it; empty ones show only the number.
//! Apps without a themed icon get a generated monogram tile. Every active tag
//! carries a liquid capsule whose leading edge springs fast and trailing edge
//! slow, so it stretches as it travels; capsules on neighbouring active tags
//! (a MangoWM composite view) melt into one shape through a smooth minimum of
//! their distance fields, and one Oklab gradient runs across them all.
//! Left-click views, right-click toggles into a composite view (MangoWM
//! `toggleview`), middle-click toggles the focused window onto the tag.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Background, Bounds, ColorSpace, InteractiveElement, IntoElement, MouseButton,
    ObjectFit, ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, Window, div, fill, img, linear_color_stop, linear_gradient, point, px, size,
};
use mandara_compositor::{ClientInfo, NavigationModel};
use mandara_core::liquid::{self, Axis, Capsule, Outline};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_plugins::{
    ArgKind, ArgSpec, CommandSpec, PluginInstance, PluginManifest, PluginRegistry, Zone,
};
use mandara_services::toplevels::Toplevel;
use mandara_theme::{Color, MandaraPalette};
use serde_json::json;
use smallvec::SmallVec;

use super::domain_view;
use super::panel_fx::{SMALL_ICON_PX, TINT_FILL, TINT_HOVER, WASH_TRACK, alpha};
use crate::bidi::Bidi as _;
use crate::fonts::tabular_nums;
use crate::hub::Domains;
use crate::hub::hub;
use crate::icons::icon;
use crate::kit::text;

pub const ID: &str = "workspaces";

const PILL_H: f32 = 22.0;
const NUMBER_W: f32 = 22.0;
/// Approximate width of one character in a named workspace pill.
/// Fixed because the pill is sized before its label is measured.
const LABEL_CHAR_W_PX: f32 = 8.0;
/// Horizontal padding around a named workspace label.
/// Fixed so a named pill keeps the same inset on every bar.
const LABEL_PAD_PX: f32 = 12.0;
const ICON: f32 = 14.0;
const ICON_GAP: f32 = 3.0;
const MAX_ICONS: usize = 3;
const GAP: f32 = 2.0;
/// Extra width of the `+N` overflow label.
const OVERFLOW_W_PX: f32 = 16.0;
/// Pills with apps tuck the number closer to the icons…
const NUMBER_TUCK_PX: f32 = 4.0;
/// …and pad both ends.
const APPS_PAD_PX: f32 = 8.0;
/// Horizontal padding of the number beside app icons.
const NUMBER_PAD_PX: f32 = 2.0;
/// Empty tags dim their number to this alpha.
const EMPTY_ALPHA: f32 = 0.55;
/// The `+N` overflow label.
const OVERFLOW_TEXT_PX: f32 = 9.5;
const OVERFLOW_ALPHA: f32 = 0.8;
/// Highest tag / workspace number accepted from the CLI.
const MAX_TAG: i64 = 32;

// MangoWM / Umbriel layout pill and keymode (submap) badge.
const LAYOUT_PAD_X_PX: f32 = 9.0;
const LAYOUT_GAP_PX: f32 = 5.0;
const LAYOUT_TEXT_PX: f32 = 10.5;
/// The layout pill fades from this opacity as it pops in.
const LAYOUT_MIN_OPACITY: f32 = 0.35;
/// Its glyph grows from this share of its size.
const LAYOUT_GLYPH_MIN: f32 = 0.8;
/// The pop spring may overshoot to this.
const POP_MAX: f32 = 1.2;
/// The pop rests within one 8-bit opacity step.
const POP_REST: f32 = 1.0 / 255.0;
const KEYMODE_PAD_X_PX: f32 = 8.0;
const KEYMODE_TEXT_PX: f32 = 10.0;
/// Gap between the tag strip, layout pill and keymode badge.
const STRIP_GAP_PX: f32 = 6.0;

const FAST: SpringConfig = SpringConfig::new(420.0, 32.0, 1.0);
const SLOW: SpringConfig = SpringConfig::new(170.0, 24.0, 1.0);
/// The indicator rests once within a quarter pixel of its target.
const WORM_REST_PX: f32 = 0.25;
/// The lead edge is "moving right" past this much travel.
const WORM_DIRECTION_PX: f32 = 0.5;

/// A spring counts as resting below this speed, in units per second per
/// unit of rest distance.
const REST_SPEED_PER_UNIT: f32 = 10.0;

/// Steps `spring` and snaps it to rest once it is within `rest` of its
/// target and nearly still — the core's tiny default epsilon keeps a pixel
/// spring animating for many invisible frames. Returns whether it moves.
fn step_visible(spring: &mut SpringValue<f32>, dt: f32, rest: f32) -> bool {
    if !spring.step(dt) {
        return false;
    }
    let near = (spring.value() - spring.target()).abs() < rest;
    let slow = spring.velocity()[0].abs() < rest * REST_SPEED_PER_UNIT;
    if near && slow {
        spring.snap_to_target();
        return false;
    }
    true
}

/// Smooth-minimum blend distance of the indicator blobs, px. Two active
/// pills [`GAP`] apart fuse into one liquid shape with a soft waist about
/// three quarters of the pill's thickness (smaller values pinch it into a
/// sharp notch, larger ones flatten it into a plain bar); with an inactive
/// pill between them they sit 26 px or more apart, past this reach, and stay
/// two clean capsules.
const LIQUID_K_PX: f32 = 14.0;
/// Outline sample spacing along the strip, logical px: one device pixel or
/// finer up to 2× scale, and cosine-packed even finer at the round tips.
const LIQUID_SPACING_PX: f32 = 0.5;
/// CSS gradient angles that run along a horizontal / vertical strip.
const ALONG_X_DEG: f32 = 90.0;
const HALF_TURN_DEG: f32 = 180.0;
const ALONG_Y_DEG: f32 = 180.0;
/// Below this length a shape or the gradient run is drawn in one colour
/// (the gradient's stops would collapse onto each other).
const MIN_GRADIENT_PX: f32 = 0.5;
/// Half-width of the anti-aliased ring along a merged outline, logical px.
/// The fade itself is one device pixel wide whatever this is; the ring only
/// has to hold it (half a device pixel each side) at every supported scale.
const FRINGE_PX: f32 = 1.0;
/// GPUI's path shader anti-aliases a triangle along the curve
/// `s² − t = 0` of its interpolated `(s, t)` coordinates, at
/// `alpha = clamp(0.5 − f / |∇f|)` with `f = s² − t`, and only where `s`
/// varies. Setting `t` to the signed distance from the edge (inside
/// positive) and `s = FRINGE_S × t` makes `f ≈ −t`, so the shader fades
/// exactly across the edge; this keeps `s²` negligible while `∇s` stays
/// above the shader's 0.001-per-pixel cut-off up to 50× scale.
const FRINGE_S: f32 = 0.05;
/// Active blobs kept inline before spilling to the heap.
const BLOBS_INLINE: usize = 9;

/// One active-tag indicator blob: a capsule whose two ends spring
/// independently.
struct Blob {
    /// The pill it rests on, or `None` while it shrinks away.
    pill: Option<usize>,
    start: SpringValue<f32>,
    end: SpringValue<f32>,
}

impl Blob {
    /// A dot at `at`, about to grow.
    fn seed(pill: usize, at: f32) -> Self {
        Self {
            pill: Some(pill),
            start: SpringValue::new(at, FAST),
            end: SpringValue::new(at, FAST),
        }
    }

    fn span(&self) -> (f32, f32) {
        let (a, b) = (self.start.value(), self.end.value());
        (a.min(b), a.max(b))
    }

    fn centre(&self) -> f32 {
        (self.start.value() + self.end.value()) * 0.5
    }

    fn animating(&self) -> bool {
        self.start.is_animating() || self.end.is_animating()
    }

    fn set_targets(&mut self, (start, end): (f32, f32)) {
        self.start.set_target(start);
        self.end.set_target(end);
    }

    /// Picks the springs for this frame. Travelling, the edge in the
    /// direction of travel leads (fast) and the other trails (slow), so the
    /// blob stretches like a worm; growing, shrinking or settling, both ends
    /// move briskly and symmetrically.
    fn choose_springs(&mut self) {
        let ds = self.start.target() - self.start.value();
        let de = self.end.target() - self.end.value();
        let (start, end) = if ds > WORM_DIRECTION_PX && de > WORM_DIRECTION_PX {
            (SLOW, FAST)
        } else if ds < -WORM_DIRECTION_PX && de < -WORM_DIRECTION_PX {
            (FAST, SLOW)
        } else {
            (FAST, FAST)
        };
        self.start.set_config(start);
        self.end.set_config(end);
    }
}

/// The active indicator: one blob per active tag, merged with a smooth
/// minimum where they meet (see [`mandara_core::liquid`]). The shapes are
/// rebuilt only when a blob moved; idle, it costs one comparison a render.
struct Liquid {
    blobs: Vec<Blob>,
    clock: FrameClock,
    init: bool,
    /// Blob spans (sorted) and half-thickness the shapes were built from.
    spans: SmallVec<[(f32, f32); BLOBS_INLINE]>,
    half: f32,
    /// Lone blobs, drawn as exact anti-aliased capsules.
    quads: SmallVec<[(f32, f32); BLOBS_INLINE]>,
    /// Merged groups, traced.
    outline: Outline,
    /// The gradient runs across this span of the strip, the same for every
    /// shape, so a blob keeps its colours as it joins or leaves a group.
    gradient: (f32, f32),
    caps: SmallVec<[Capsule; BLOBS_INLINE]>,
}

impl Liquid {
    fn new() -> Self {
        Self {
            blobs: Vec::new(),
            clock: FrameClock::new(),
            init: false,
            spans: SmallVec::new(),
            half: 0.0,
            quads: SmallVec::new(),
            outline: Outline::default(),
            gradient: (0.0, 0.0),
            caps: SmallVec::new(),
        }
    }

    /// Matches blobs to the `active` pills (sorted indices into `pills`,
    /// each pill's `(start, end)` along the strip). Blobs on pills that stay
    /// active keep their place; a pill that turns active takes over the
    /// nearest blob that lost its pill — so viewing another tag sends the
    /// indicator travelling there — or else grows a new blob from its centre;
    /// leftover blobs shrink into their pill's centre and disappear.
    fn reconcile(&mut self, active: &[usize], pills: &[(f32, f32)]) {
        if !self.init {
            self.init = true;
            self.blobs.extend(active.iter().filter_map(|&i| {
                let (s, e) = *pills.get(i)?;
                let mut b = Blob::seed(i, s);
                b.end.snap_to(e);
                Some(b)
            }));
            return;
        }
        let centre = |(s, e): (f32, f32)| (s + e) * 0.5;
        for b in &mut self.blobs {
            if b.pill
                .is_some_and(|i| !active.contains(&i) || i >= pills.len())
            {
                b.pill = None;
                let c = centre((b.start.target(), b.end.target()));
                b.set_targets((c, c));
            }
        }
        for &i in active {
            let Some(&span) = pills.get(i) else { continue };
            if let Some(b) = self.blobs.iter_mut().find(|b| b.pill == Some(i)) {
                b.set_targets(span);
                continue;
            }
            let free = self
                .blobs
                .iter_mut()
                .filter(|b| b.pill.is_none())
                .min_by(|a, b| {
                    (a.centre() - centre(span))
                        .abs()
                        .total_cmp(&(b.centre() - centre(span)).abs())
                });
            match free {
                Some(b) => {
                    b.pill = Some(i);
                    b.set_targets(span);
                }
                None => {
                    let mut b = Blob::seed(i, centre(span));
                    b.set_targets(span);
                    self.blobs.push(b);
                }
            }
        }
    }

    /// Steps every blob by `dt`; returns whether any still moves. Blobs that
    /// finished shrinking are dropped.
    fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for b in &mut self.blobs {
            b.choose_springs();
            moving |= step_visible(&mut b.start, dt, WORM_REST_PX)
                | step_visible(&mut b.end, dt, WORM_REST_PX);
        }
        self.blobs.retain(|b| b.pill.is_some() || b.animating());
        moving
    }

    /// [`Self::step`] on the frame clock; zero work while everything rests.
    fn advance(&mut self, now: Instant) -> bool {
        if !self.blobs.iter().any(Blob::animating) {
            self.blobs.retain(|b| b.pill.is_some());
            self.clock.idle();
            return false;
        }
        let dt = self.clock.tick(now);
        let moving = self.step(dt);
        if !moving {
            self.clock.idle();
        }
        moving
    }

    /// Rebuilds the drawn shapes for a strip `2 × half` thick, if any blob
    /// moved since the last build.
    fn rebuild(&mut self, half: f32) {
        let mut spans: SmallVec<[(f32, f32); BLOBS_INLINE]> =
            self.blobs.iter().map(Blob::span).collect();
        spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        if spans == self.spans && half == self.half {
            return;
        }
        self.spans = spans;
        self.half = half;
        self.caps.clear();
        self.caps.extend(
            self.spans
                .iter()
                .map(|&(s, e)| Capsule::from_span(s, e, half)),
        );
        self.quads.clear();
        self.outline.clear();
        for group in liquid::groups(&self.caps, LIQUID_K_PX) {
            if group.len() == 1 {
                self.quads.push(self.spans[group.start]);
            } else {
                self.outline
                    .trace(&self.caps[group], LIQUID_K_PX, half, LIQUID_SPACING_PX);
            }
        }
        self.gradient = self
            .spans
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &(s, e)| {
                (lo.min(s), hi.max(e))
            });
    }

    /// Whether `u` (along the strip) lies inside a blob.
    fn covers(&self, u: f32) -> bool {
        self.spans.iter().any(|&(s, e)| u >= s && u <= e)
    }

    /// The fill of a shape spanning `a..b` along the strip: its slice of the
    /// shared `from → to` gradient, interpolated in Oklab so it never greys.
    fn fill_between(&self, a: f32, b: f32, from: Color, to: Color, angle: f32) -> Background {
        let (len, (g0, g1)) = (b - a, self.gradient);
        if mandara_core::material::flat_colors()
            || len < MIN_GRADIENT_PX
            || g1 - g0 < MIN_GRADIENT_PX
        {
            return from.hsla().into();
        }
        linear_gradient(
            angle,
            linear_color_stop(from.hsla(), (g0 - a) / len),
            linear_color_stop(to.hsla(), (g1 - a) / len),
        )
        .color_space(ColorSpace::Oklab)
    }

    /// Paints the shapes with the strip's top-left at `origin`. With
    /// `mirrored`, the strip's length, it runs right to left.
    fn paint(
        &self,
        window: &mut Window,
        origin: Point<Pixels>,
        axis: Axis,
        mirrored: Option<f32>,
        from: Color,
        to: Color,
    ) {
        let angle = match (axis, mirrored) {
            (Axis::Vertical, _) => ALONG_Y_DEG,
            (_, None) => ALONG_X_DEG,
            (_, Some(_)) => ALONG_X_DEG + HALF_TURN_DEG,
        };
        let screen = |u: f32| mirrored.map_or(u, |len| len - u);
        let o = [f32::from(origin.x), f32::from(origin.y)];
        let half = self.half;
        let at = |p: [f32; 2]| {
            let [x, y] = axis.to_xy(o, half, [screen(p[0]), p[1]]);
            point(px(x), px(y))
        };
        for &(a, b) in &self.quads {
            let r = ((b - a) * 0.5).min(half);
            let (along, across) = (b - a, r * 2.0);
            let size = if axis == Axis::Vertical {
                size(px(across), px(along))
            } else {
                size(px(along), px(across))
            };
            window.paint_quad(
                fill(
                    Bounds::new(at([if mirrored.is_some() { b } else { a }, -r]), size),
                    self.fill_between(a, b, from, to, angle),
                )
                .corner_radii(px(r)),
            );
            if crate::style::glass_controls() {
                // Clear of its neighbours: a piece of glass over the strip.
                let body = Bounds::new(at([if mirrored.is_some() { b } else { a }, -r]), size);
                mandara_glass::light_at(window, body, px(r));
            }
        }
        // Each merged piece is a band |v| < e(u), built from raw triangles
        // (no tessellator, no overlap): a solid strip between its edges inset
        // by the fringe, and a ring straddling the true edge whose fragments
        // fade analytically over one device pixel, matching the capsules'
        // SDF edges instead of the coarser MSAA staircase.
        let solid = (point(0.0, 1.0), point(0.0, 1.0), point(0.0, 1.0));
        for contour in self.outline.contours() {
            let top = liquid::top_edge(contour);
            let (Some(first), Some(last)) = (top.first(), top.last()) else {
                continue;
            };
            let thickness = top.iter().map(|p| p[1].abs()).fold(0.0, f32::max);
            let d = FRINGE_PX.min(thickness * 0.5);
            let offset = |i: usize, by: f32| {
                let ([u, v], [nu, nv]) = (contour[i], liquid::normal(contour, i));
                [u + nu * by, v + nv * by]
            };
            let mut path = gpui::Path::new(at(*first));
            for i in 0..top.len() - 1 {
                let ([u0, v0], [u1, v1]) = (offset(i, -d), offset(i + 1, -d));
                let (t0, t1, b0, b1) = (at([u0, v0]), at([u1, v1]), at([u0, -v0]), at([u1, -v1]));
                path.push_triangle((t0, t1, b1), solid);
                path.push_triangle((t0, b1, b0), solid);
            }
            let (inner, outer) = (point(FRINGE_S * d, d), point(-FRINGE_S * d, -d));
            for i in 0..contour.len() {
                let j = (i + 1) % contour.len();
                let (i0, i1, o0, o1) = (
                    at(offset(i, -d)),
                    at(offset(j, -d)),
                    at(offset(i, d)),
                    at(offset(j, d)),
                );
                path.push_triangle((i0, o0, o1), (inner, outer, outer));
                path.push_triangle((i0, o1, i1), (inner, outer, inner));
            }
            window.paint_path(
                path,
                self.fill_between(first[0] - d, last[0] + d, from, to, angle),
            );
        }
    }
}

fn dispatch(
    cx: &mut gpui::App,
    f: impl FnOnce(&dyn mandara_compositor::CompositorBackend) -> anyhow::Result<()>,
) -> Result<(), String> {
    let backend = hub(cx)
        .read(cx)
        .compositor
        .clone()
        .ok_or("no supported compositor is running")?;
    f(backend.as_ref()).map_err(|e| format!("{e:#}"))
}

fn runs(hub: &crate::hub::Hub, kind: mandara_compositor::CompositorKind) -> bool {
    hub.compositor.as_ref().is_some_and(|c| c.kind() == kind)
}

/// Icon of a dwl layout by its symbol. The symbols are the person's own
/// (`config.h`): the ones dwl ships are known, the rest get a plain icon.
fn dwl_glyph(symbol: &str) -> &'static str {
    match symbol {
        "[]=" => "sidebar",
        "><>" => "window",
        // Monocle shows how many windows it holds: `[M]`, `[3]`.
        s if s.strip_prefix('[').and_then(|s| s.strip_suffix(']')).is_some_and(|s| s == "M" || (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))) => "maximize",
        _ => "grid",
    }
}

/// The tag / workspace after (`forward`) or before the active one on
/// `monitor`, in bar order; `None` at either end (it doesn't wrap).
pub fn neighbour(model: &NavigationModel, forward: bool) -> Option<u32> {
    let ids: Vec<(u32, bool)> = match model {
        NavigationModel::BitmaskTags { tags, .. } => {
            tags.iter().map(|t| (t.id, t.active)).collect()
        }
        NavigationModel::Workspaces { workspaces } => {
            workspaces.iter().map(|w| (w.id, w.active)).collect()
        }
    };
    let at = ids.iter().position(|(_, active)| *active)?;
    let next = if forward {
        at.checked_add(1)?
    } else {
        at.checked_sub(1)?
    };
    ids.get(next).map(|(id, _)| *id)
}

/// Views the next (`forward`) or previous tag / workspace of `monitor`
/// (scrolling over empty bar space).
pub fn step(monitor: &str, forward: bool, cx: &mut gpui::App) -> Result<(), String> {
    let next = hub(cx)
        .read(cx)
        .navigation
        .get(monitor)
        .and_then(|m| neighbour(m, forward));
    match next {
        Some(id) => dispatch(cx, |b| b.select_primary(monitor, id)),
        None => Ok(()),
    }
}

thread_local! {
    /// Focus steps the compositor hasn't been asked for yet, oldest first;
    /// `None` while nothing is asking.
    static FOCUS_STEPS: RefCell<Option<VecDeque<(String, bool)>>> = const { RefCell::new(None) };
}

/// Focuses the next (`forward`) or previous window on `monitor`'s active
/// workspace, cycling around at the ends. The compositor is asked off the UI
/// thread, one step after the other.
pub fn focus_step(monitor: &str, forward: bool, cx: &mut gpui::App) -> Result<(), String> {
    let backend = hub(cx).read(cx).compositor.clone().ok_or("no supported compositor is running")?;
    let step = (monitor.to_string(), forward);
    let asking = FOCUS_STEPS.with_borrow_mut(|steps| {
        let asking = steps.is_some();
        steps.get_or_insert_default().push_back(step);
        asking
    });
    if asking {
        return Ok(());
    }
    cx.spawn(async move |cx| {
        while let Some((monitor, forward)) = next_focus_step() {
            let backend = backend.clone();
            let (stepped, monitor) = cx.background_executor().spawn(async move { (backend.focus_window_step(&monitor, forward), monitor) }).await;
            match stepped {
                Ok(true) => {}
                Ok(false) => {
                    if let Some(id) = cx.update(|cx| focus_listed(&monitor, forward, cx))
                        && !focus_arrives(id, cx).await
                    {
                        // The window won't take the focus: neither would the
                        // steps after it lead anywhere.
                        FOCUS_STEPS.with_borrow_mut(|steps| steps.as_mut().map(VecDeque::clear));
                    }
                }
                Err(err) => tracing::warn!("scrolling through windows: {err:#}"),
            }
        }
    })
    .detach();
    Ok(())
}

/// The oldest step left; with none left, the next one starts asking again.
fn next_focus_step() -> Option<(String, bool)> {
    FOCUS_STEPS.with_borrow_mut(|steps| {
        let step = steps.as_mut()?.pop_front();
        if step.is_none() {
            *steps = None;
        }
        step
    })
}

/// How long a window asked for may take to get the focus.
const FOCUS_ANSWER: Duration = Duration::from_millis(300);

/// Waits until window `id` has the focus, so the next step goes on from it;
/// `false` when it doesn't get it in time.
async fn focus_arrives(id: u64, cx: &mut gpui::AsyncApp) -> bool {
    let (tx, rx) = async_channel::bounded(1);
    let late = tx.clone();
    let _watch = cx.update(|cx| {
        let windows = crate::windows::windows(cx)?;
        let focused = move |windows: &crate::windows::Windows| windows.list().iter().any(|w| w.id == id && w.activated);
        if focused(windows.read(cx)) {
            let _ = tx.try_send(true);
        }
        Some(cx.observe(&windows, move |windows, cx| {
            if focused(windows.read(cx)) {
                let _ = tx.try_send(true);
            }
        }))
    });
    let timer = cx.background_executor().timer(FOCUS_ANSWER);
    let _late = cx.background_executor().spawn(async move {
        timer.await;
        let _ = late.try_send(false);
    });
    rx.recv().await.unwrap_or(false)
}

/// [`focus_step`] by the window list. Returns the window asked for.
fn focus_listed(monitor: &str, forward: bool, cx: &mut gpui::App) -> Option<u64> {
    let next = crate::windows::windows(cx).and_then(|windows| {
        let here = windows_here(windows.read(cx).list(), monitor, hub(cx).read(cx));
        super::dock::model::focus_cycle_target(&here, forward).filter(|w| !w.activated).map(|w| w.id)
    });
    if let Some(id) = next {
        crate::windows::activate(id, cx);
    }
    next
}

/// The windows on `monitor`'s active workspace, without minimized ones.
fn windows_here(list: &[Toplevel], monitor: &str, hub: &crate::hub::Hub) -> Vec<Toplevel> {
    // Windows are known by app and title only: one with a twin on another
    // workspace may be that twin, so it counts only while it has the focus.
    let surely_here = |w: &Toplevel| hub.clients.iter().filter(|c| c.app_id == w.app_id && c.title == w.title).all(|c| crate::switcher::client_visible(c, hub));
    list.iter()
        .filter(|w| !w.minimized && !crate::windows::is_shell(&w.app_id))
        .filter(|w| w.outputs.is_empty() || w.outputs.iter().any(|o| o == monitor))
        .filter(|w| w.activated || surely_here(w))
        .cloned()
        .collect()
}

thread_local! {
    /// Wheel travel over a pill or title not yet turned into a step, per
    /// monitor (touchpads send many small scrolls per swipe) and apart for
    /// workspaces and windows.
    static PILL_SCROLL: RefCell<HashMap<(String, bool), f32>> = RefCell::new(HashMap::new());
}

/// The step (`true`: up) that `notches` more over `monitor`'s pills or title
/// complete, for its `windows` or its workspaces.
fn pill_step(monitor: &str, windows: bool, notches: f32) -> Option<bool> {
    PILL_SCROLL.with_borrow_mut(|m| crate::shell::take_scroll_step(m.entry((monitor.to_string(), windows)).or_default(), notches))
}

/// Wheel travel over a pill. Only Shift reads the sideways axis, where
/// Shift+wheel arrives on Wayland: a plain sideways swipe is no step.
fn pill_notches(e: &gpui::ScrollEvent, shift: bool) -> f32 {
    let notches = crate::shell::scroll_notches(e);
    if notches != 0.0 || !shift {
        return notches;
    }
    match e.delta {
        gpui::ScrollDelta::Lines(l) => l.x,
        gpui::ScrollDelta::Pixels(p) => f32::from(p.x) / crate::plugins::audio::SCROLL_PX_PER_LINE,
    }
}

/// Scrolling over a pill or the active window's title: steps workspaces, or
/// the focus through the `windows` of the workspace. Accumulates through the
/// same threshold as `bar_scroll`.
///
/// Many compositors tell only the focused window that Shift is held, so
/// Shift+wheel over a pill is the shortcut and the title the way that always
/// works.
pub(super) fn wheel(e: &gpui::ScrollEvent, monitor: &str, windows: bool, cx: &mut gpui::App) {
    let Some(up) = pill_step(monitor, windows, pill_notches(e, e.modifiers.shift)) else {
        return;
    };
    let result = if windows {
        focus_step(monitor, !up, cx)
    } else {
        step(monitor, !up, cx)
    };
    if let Err(err) = result {
        tracing::warn!("scrolling on the bar: {err}");
    }
}

/// Tag-number labels, formatted once per thread.
fn number_label(id: u32) -> SharedString {
    thread_local! {
        static LABELS: RefCell<HashMap<u32, SharedString>> = RefCell::new(HashMap::new());
    }
    LABELS.with(|l| {
        l.borrow_mut()
            .entry(id)
            .or_insert_with(|| id.to_string().into())
            .clone()
    })
}

/// One pill, normalized from either navigation model. Borrows the hub's
/// state for the duration of a render (no per-frame `String` clones).
struct Pill<'a> {
    id: u32,
    label: SharedString,
    /// Known by a name rather than a number.
    named: bool,
    active: bool,
    urgent: bool,
    /// Windows are on it (shown or not as icons).
    occupied: bool,
    apps: SmallVec<[&'a str; MAX_ICONS]>,
    extra: usize,
}

/// East Asian wide and fullwidth letters, which draw about one em across.
fn wide_letter(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}

/// Width of a named label. Latin keeps the narrow estimate; wide letters use the label em.
fn label_span(label: &str) -> f32 {
    use unicode_segmentation::UnicodeSegmentation as _;
    let mut chars = 0usize;
    let mut width = 0.0;
    for grapheme in label.graphemes(true) {
        chars += 1;
        width += if grapheme.chars().any(wide_letter) {
            text::label()
        } else {
            LABEL_CHAR_W_PX
        };
    }
    if chars > SHORT_NAME_CHARS {
        (width + LABEL_PAD_PX).max(NUMBER_W)
    } else {
        NUMBER_W
    }
}

impl Pill<'_> {
    /// The number's colour, and whether it is bold: a place with windows
    /// stands out from an empty one, also when the compositor doesn't say
    /// which windows they are (River, dwl) or app icons are off.
    fn number_ink(&self, under: bool, palette: &MandaraPalette) -> (Color, bool) {
        if under {
            (palette.on_primary, true)
        } else if self.urgent {
            (palette.urgent_coral, self.occupied)
        } else if self.occupied {
            (palette.on_surface, true)
        } else {
            (crate::glass::hint(palette, EMPTY_ALPHA), false)
        }
    }

    fn width(&self) -> f32 {
        if self.apps.is_empty() {
            label_span(&self.label)
        } else {
            let n = self.apps.len() as f32;
            let extra = if self.extra > 0 { OVERFLOW_W_PX } else { 0.0 };
            label_span(&self.label) - NUMBER_TUCK_PX
                + n * crate::style::bar_icon(ICON)
                + (n - 1.0) * ICON_GAP
                + extra
                + APPS_PAD_PX
        }
    }
}

/// How the bar draws its pills (`[plugins.settings.workspaces]`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub labels: Labels,
    /// Hide tags / workspaces without windows (the active and urgent ones
    /// stay).
    pub hide_empty: bool,
    /// The icons of the apps on each pill.
    pub app_icons: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            labels: Labels::Auto,
            hide_empty: false,
            app_icons: true,
        }
    }
}

/// What a pill says.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Labels {
    /// Its number, or a workspace name short enough to fit.
    Auto,
    /// Always its number.
    Number,
    /// A dot.
    Dots,
}

/// The dot a pill shows with [`Labels::Dots`].
const DOT_LABEL: &str = "•";

impl Look {
    fn of(cfg: &mandara_config::ShellConfig) -> Self {
        let labels = match cfg.plugins.setting_str(ID, "labels").unwrap_or("auto") {
            "number" => Labels::Number,
            "dots" => Labels::Dots,
            _ => Labels::Auto,
        };
        Self {
            labels,
            hide_empty: cfg.plugins.setting(ID, "hide_empty", false),
            app_icons: cfg.plugins.setting(ID, "app_icons", true),
        }
    }
}

/// Distinct apps per tag counted without a heap allocation.
const APPS_INLINE: usize = 8;
/// Workspace names this short are shown instead of their number.
const SHORT_NAME_CHARS: usize = 2;
/// Longest unnumbered name drawn in full on a pill, in graphemes.
/// Fixed so a long bookmark name cannot crowd the rest of the bar.
const NAME_LABEL_CHARS: usize = 16;

fn pills<'a>(
    model: &'a NavigationModel,
    clients: &'a [ClientInfo],
    monitor: &str,
    look: Look,
) -> Vec<Pill<'a>> {
    let apps_on = |id: u32| -> (SmallVec<[&'a str; MAX_ICONS]>, usize) {
        let mut seen: SmallVec<[&'a str; APPS_INLINE]> = SmallVec::new();
        for c in clients.iter().filter(|c| {
            (monitor.is_empty() || c.monitor.is_empty() || c.monitor == monitor)
                && c.tags.contains(&id)
        }) {
            if !c.app_id.is_empty() && !seen.contains(&c.app_id.as_str()) {
                seen.push(c.app_id.as_str());
            }
        }
        let extra = seen.len().saturating_sub(MAX_ICONS);
        (seen.into_iter().take(MAX_ICONS).collect(), extra)
    };
    let label = |id: u32, name: &str, named: bool| -> SharedString {
        match (look.labels, name) {
            (Labels::Dots, _) => DOT_LABEL.into(),
            (Labels::Auto, n) if !n.is_empty() && n.chars().count() <= SHORT_NAME_CHARS => {
                n.to_string().into()
            }
            // Named places, including DriftWM bookmarks and Pinnacle tags,
            // show their name.
            (Labels::Auto, n) if named && !n.is_empty() => {
                use unicode_segmentation::UnicodeSegmentation as _;
                n.graphemes(true)
                    .take(NAME_LABEL_CHARS)
                    .collect::<String>()
                    .into()
            }
            // A workspace without a number (Sway's `web`): its id is made
            // up, so the start of its name stands in for the number.
            (_, n) if mandara_compositor::is_unnumbered(id) && !n.is_empty() => {
                n.chars().take(SHORT_NAME_CHARS).collect::<String>().into()
            }
            _ => number_label(id),
        }
    };
    let mk = |id: u32, name: &str, named: bool, active: bool, urgent: bool, occupied: bool| {
        let (apps, extra) = apps_on(id);
        // Hidden when empty: no windows, not shown, not asking for you.
        if look.hide_empty && !active && !urgent && !occupied && apps.is_empty() {
            return None;
        }
        let occupied = occupied || !apps.is_empty();
        let (apps, extra) = if look.app_icons {
            (apps, extra)
        } else {
            (SmallVec::new(), 0)
        };
        Some(Pill {
            id,
            label: label(id, name, named),
            named,
            active,
            urgent,
            occupied,
            apps,
            extra,
        })
    };
    match model {
        NavigationModel::BitmaskTags { tags, .. } => tags
            .iter()
            .filter_map(|t| mk(t.id, &t.name, !t.name.is_empty(), t.active, t.urgent, t.occupied))
            .collect(),
        NavigationModel::Workspaces { workspaces } => workspaces
            .iter()
            .filter_map(|w| {
                mk(
                    w.id,
                    &w.name,
                    mandara_compositor::is_unnumbered(w.id),
                    w.active,
                    w.urgent,
                    w.occupied,
                )
            })
            .collect(),
    }
}

/// Monogram tile: OKLCH lightness on dark / light themes and chroma.
const MONO_L: (f32, f32) = (0.62, 0.70);
const MONO_CHROMA: f32 = 0.11;
/// Corner radius and letter size as fractions of the tile.
const MONO_RADIUS_FRAC: f32 = 0.3;
const MONO_TEXT_FRAC: f32 = 0.62;
/// Gradient angle and the lightness swing across it.
const MONO_ANGLE_DEG: f32 = 150.0;
const MONO_SHADE: f32 = 0.06;
/// Hue hash: seed, multiplier and the hue circle in degrees.
const HASH_SEED: u32 = 7;
const HASH_MUL: u32 = 31;
const HUE_DEGREES: u32 = 360;
/// Monogram letters / hues cached before the cache is reset.
const MONO_CACHE_CAP: usize = 256;

/// A stable hue (degrees) for `name`.
pub fn name_hue(name: &str) -> f32 {
    (name.bytes().fold(HASH_SEED, |h, b| {
        h.wrapping_mul(HASH_MUL).wrapping_add(u32::from(b))
    }) % HUE_DEGREES) as f32
}

/// A generated icon for apps without a themed one: a soft rounded tile with
/// the app's initial in a stable, hue-hashed tint.
pub fn monogram(app_id: &str, size: f32, palette: &MandaraPalette) -> AnyElement {
    thread_local! {
        /// app id → (initial, hue): resolving the app name reads desktop
        /// entries, so it is done once per app, not per frame.
        static LETTERS: RefCell<HashMap<String, (SharedString, f32)>> = RefCell::new(HashMap::new());
    }
    let (letter, hue) = LETTERS.with(|m| {
        let mut m = m.borrow_mut();
        if let Some(hit) = m.get(app_id) {
            return hit.clone();
        }
        if m.len() >= MONO_CACHE_CAP {
            m.clear();
        }
        let name = crate::plugins::window::app_name(app_id);
        let letter: SharedString = name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "•".into())
            .into();
        let hit = (letter, name_hue(app_id));
        m.insert(app_id.to_string(), hit.clone());
        hit
    });
    let bg = Color::oklch(
        if palette.is_dark { MONO_L.0 } else { MONO_L.1 },
        MONO_CHROMA,
        hue,
    );
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(crate::style::radius(size * MONO_RADIUS_FRAC)))
        .bg(mandara_core::oklab_gradient(
            MONO_ANGLE_DEG,
            bg.lighten(MONO_SHADE),
            bg.lighten(-MONO_SHADE),
        ))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * MONO_TEXT_FRAC))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(
            bg.best_on(Color::hex("#ffffff"), Color::hex("#14110f"))
                .hsla(),
        )
        .child(letter)
        .into_any_element()
}

/// A resolved app icon kept ready to draw (no per-frame path clones).
#[derive(Clone)]
enum AppIcon {
    /// Monochrome symbolic SVG, tinted at draw time.
    Symbolic(SharedString),
    Raster(Arc<Path>),
    Missing,
}

/// Resolved icons cached before the cache is reset.
const ICON_CACHE_CAP: usize = 256;

thread_local! {
    /// `[full colour, monochrome]` app id → icon, plus the config generation
    /// the entries were resolved under (a config change can switch the
    /// icon theme, so it drops the cache).
    static ICONS: RefCell<(usize, [HashMap<String, AppIcon>; 2])> = RefCell::new((0, Default::default()));
    /// [`crate::icon_theme::file_revision`] the entries were resolved under.
    static ICON_FILES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Drops every cached app icon (the icon theme changed).
pub fn clear_icon_cache() {
    ICONS.with(|c| c.borrow_mut().1.iter_mut().for_each(HashMap::clear));
    crate::plugins::dock::atlas::clear();
}

/// Drops cached icons when icons were installed or removed since they were
/// resolved, whichever surface asks first.
fn sync_icon_files() {
    let files = crate::icon_theme::file_revision();
    if ICON_FILES.replace(files) != files {
        ICONS.with(|c| c.borrow_mut().1.iter_mut().for_each(HashMap::clear));
    }
}

/// Drops cached icons when the shell config changed since they were
/// resolved. Call from a render that draws app icons.
pub fn sync_icon_cache(cx: &gpui::App) {
    let generation = Arc::as_ptr(&crate::state::config(cx).read(cx).snapshot()) as usize;
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if c.0 != generation {
            c.0 = generation;
            c.1.iter_mut().for_each(HashMap::clear);
        }
    });
}

fn resolve_icon(app_id: &str, monochrome: bool) -> AppIcon {
    sync_icon_files();
    ICONS.with(|c| {
        let mut c = c.borrow_mut();
        let map = &mut c.1[usize::from(monochrome)];
        if let Some(hit) = map.get(app_id) {
            return hit.clone();
        }
        if map.len() >= ICON_CACHE_CAP {
            map.clear();
        }
        // A symbolic icon that draws nothing (unreadable, or no shapes)
        // would leave a blank where the icon goes: use the colour one.
        let found = crate::apps::icon_for_app_id(app_id, monochrome)
            .filter(|i| !i.symbolic || crate::icon_raster::svg_draws(&i.path));
        let found = if found.is_none() && monochrome {
            crate::apps::icon_for_app_id(app_id, false).filter(|i| !i.symbolic)
        } else {
            found
        };
        let icon = match found {
            Some(i) if i.symbolic => {
                AppIcon::Symbolic(i.path.to_string_lossy().into_owned().into())
            }
            Some(i) => AppIcon::Raster(i.path.into()),
            None => AppIcon::Missing,
        };
        map.insert(app_id.to_string(), icon.clone());
        icon
    })
}

/// The app's icon from the installed theme — monochrome symbolic (tinted
/// with `tint`) when preferred and available, else full color — or a
/// generated monogram.
pub fn app_icon(
    app_id: &str,
    size: f32,
    tint: Color,
    monochrome: bool,
    palette: &MandaraPalette,
) -> AnyElement {
    app_icon_at(app_id, size, size, tint, monochrome, palette)
}

/// [`app_icon`] drawn at `size` from a bitmap decoded for `decode_size`
/// (at least `size`). An icon whose size animates (the dock's
/// magnification) passes the largest size it reaches, so it keeps one
/// bitmap the whole way instead of blanking while each new size decodes.
/// An icon file that fails to decode shows the app's monogram instead of
/// a blank (a workspace pill kept room for an icon that never drew, its
/// number pushed aside: issue #20).
pub fn app_icon_at(
    app_id: &str,
    size: f32,
    decode_size: f32,
    tint: Color,
    monochrome: bool,
    palette: &MandaraPalette,
) -> AnyElement {
    let fallback = || {
        let (app_id, palette) = (app_id.to_string(), palette.clone());
        move || monogram(&app_id, size, &palette)
    };
    match resolve_icon(app_id, monochrome) {
        AppIcon::Symbolic(path) => gpui::svg()
            .external_path(path)
            .size(px(size))
            .flex_none()
            .text_color(tint.hsla())
            .into_any_element(),
        AppIcon::Raster(path) if crate::icon_raster::handles(&path) => div()
            .size(px(size))
            .flex_none()
            .child(
                img(crate::icon_raster::source(&path, decode_size.max(size)))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(fallback()),
            )
            .into_any_element(),
        AppIcon::Raster(path) => div()
            .size(px(size))
            .flex_none()
            .child(
                img(path)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(fallback()),
            )
            .into_any_element(),
        AppIcon::Missing => monogram(app_id, size, palette),
    }
}

/// Already-resolved dock icons to retain when a launcher surface is released.
pub(crate) fn cached_raster_icon_path(app_id: &str) -> Option<Arc<Path>> {
    sync_icon_files();
    ICONS.with_borrow(|cache| match cache.1[0].get(app_id) {
        Some(AppIcon::Raster(path)) if crate::icon_raster::handles(path) => Some(path.clone()),
        _ => None,
    })
}

/// Icon and display name of a MangoWM layout code (`T`, `S`, `VS`, …).
fn layout_label(code: &str) -> (&'static str, &'static str) {
    const LAYOUTS: &[(&str, &str, &str)] = &[
        ("T", "sidebar", mandara_i18n::tk("Tile")),
        ("S", "skip", mandara_i18n::tk("Scroller")),
        ("G", "grid", mandara_i18n::tk("Grid")),
        ("M", "maximize", mandara_i18n::tk("Monocle")),
        ("K", "window", mandara_i18n::tk("Deck")),
        ("CT", "sidebar", mandara_i18n::tk("Center tile")),
        ("RT", "sidebar", mandara_i18n::tk("Right tile")),
        ("VT", "sidebar", mandara_i18n::tk("Vertical tile")),
        ("VS", "skip", mandara_i18n::tk("Vertical scroller")),
        ("VG", "grid", mandara_i18n::tk("Vertical grid")),
        ("VK", "window", mandara_i18n::tk("Vertical deck")),
        ("TG", "grid", mandara_i18n::tk("Tgmix")),
        // Umbriel's per-workspace layouts.
        ("scrolling", "skip", mandara_i18n::tk("Scrolling")),
        ("dwindle", "sidebar", mandara_i18n::tk("Dwindle")),
        ("master", "sidebar", mandara_i18n::tk("Master")),
        ("stacking", "window", mandara_i18n::tk("Stacking")),
        // Sway's container layouts.
        ("splith", "sidebar", mandara_i18n::tk("Split horizontally")),
        ("splitv", "sidebar", mandara_i18n::tk("Split vertically")),
        ("tabbed", "window", mandara_i18n::tk("Tabbed")),
        ("stacked", "window", mandara_i18n::tk("Stacked")),
        // scroll's modes: where a new window goes.
        ("horizontal", "skip", mandara_i18n::tk("Side by side")),
        ("vertical", "skip", mandara_i18n::tk("One above another")),
    ];
    // River's layout generator names itself (`rivertile - left`).
    let code = if code.trim().starts_with("rivertile") {
        "T"
    } else {
        code.trim()
    };
    LAYOUTS
        .iter()
        .find(|(c, ..)| c.eq_ignore_ascii_case(code))
        .map_or(("grid", mandara_i18n::tk("Layout")), |&(_, glyph, name)| {
            (glyph, name)
        })
}

/// A tag's `+N` label for apps past the icons shown.
fn overflow(extra: usize, fg: Color) -> AnyElement {
    div()
        .text_size(px(OVERFLOW_TEXT_PX))
        .text_color(fg.with_alpha(OVERFLOW_ALPHA).hsla())
        .child(format!("+{extra}"))
        .into_any_element()
}

/// A tag's clicks: left views it, right toggles it into the composite
/// view, middle toggles the focused window onto it. Scrolling over it
/// steps workspaces (plain wheel) or window focus (Shift+wheel).
fn tag_actions(
    el: gpui::Stateful<gpui::Div>,
    monitor: &SharedString,
    id: u32,
) -> gpui::Stateful<gpui::Div> {
    let (m1, m2, m3) = (monitor.clone(), monitor.clone(), monitor.clone());
    el.on_click(move |_, _, cx| {
        let _ = dispatch(cx, |b| b.select_primary(&m1, id));
    })
    .on_mouse_down(MouseButton::Right, move |_, _, cx| {
        cx.stop_propagation();
        let _ = dispatch(cx, |b| b.toggle_secondary(&m2, id));
    })
    .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
        cx.stop_propagation();
        let _ = dispatch(cx, |b| b.toggle_client_tag(None, id));
    })
    .on_scroll(move |e: &gpui::ScrollEvent, _, cx| {
        cx.stop_propagation();
        wheel(e, &m3, e.modifiers.shift, cx);
    })
}

/// Gap between shaped tag buttons, and between the buttons of a
/// connected group.
const SHAPED_GAP_PX: f32 = 4.0;
const CONNECTED_GAP_PX: f32 = 2.0;
/// An app icon's share of a square button.
const SHAPED_ICON_SHARE: f32 = 0.62;
/// Empty buttons: the raised surface nudged toward the text colour; tags
/// with apps on a bar without an icon colour: the accent's container tone
/// toward the raised surface.
const EMPTY_MIX: f32 = 0.08;
const BUSY_MIX: f32 = 0.5;
/// A button under the pointer.
const SHAPED_HOVER_OPACITY: f32 = 0.85;

/// What a shaped tag button shows: one app icon in a square button (the
/// first app on it, while app icons are on), else its label; a wide
/// button shows the label and every app icon of the pill.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Face<'a> {
    Icon(&'a str),
    Label,
}

fn face<'a>(p: &Pill<'a>, square: bool) -> Face<'a> {
    match p.apps.first() {
        Some(app) if square => Face::Icon(app),
        _ => Face::Label,
    }
}

/// The tags as buttons in the bar's own shapes
/// ([`crate::bar::items::TagButtons`]): the one you're on in the accent,
/// tags with windows in the bar's icon colour (with app icons off too),
/// empty ones in the raised surface, each with its app icon (or icons) as the shipped pills show
/// them.
fn shaped_strip(
    list: &[Pill],
    b: crate::bar::items::TagButtons,
    monitor: &SharedString,
    monochrome: bool,
    palette: &MandaraPalette,
) -> AnyElement {
    use mandara_config::surfaces::{BarIconFill, BarItemShape};
    let count = list.len();
    let square = b.square();
    let empty = palette
        .surface_container_high
        .mix(palette.on_surface, EMPTY_MIX);
    // Tags with windows wear the bar's icon colour, like its other round
    // buttons; with no icon colour of its own, a tone of the accent.
    let busy = match b.fill {
        BarIconFill::Match => palette
            .primary_container
            .mix(palette.surface_container_high, BUSY_MIX),
        fill => crate::bar::items::icon_color(fill, palette.primary_container, palette),
    };
    let icon_px = (b.thick * SHAPED_ICON_SHARE).max(crate::style::bar_icon(ICON));
    let gap = if b.look.item == BarItemShape::Connected && !square {
        CONNECTED_GAP_PX
    } else {
        SHAPED_GAP_PX
    };
    // Material's capsule is the container: only the place shown, or one that
    // calls, has a pill of its own in it.
    let quiet = crate::m3::on() && b.look.item == BarItemShape::Connected && !square;
    let children = list.iter().enumerate().map(|(i, p)| {
        let at = if !b.look.vertical && crate::bidi::rtl() { count - 1 - i } else { i };
        let mut placed = b.place(p.width(), at, count);
        if quiet {
            placed.tile = crate::bar::items::Tile::Rounded(gpui::Corners::all(px(b.thick / 2.0)));
        }
        let (fill, fg) = if p.active {
            (palette.primary, palette.on_primary)
        } else if p.urgent {
            (palette.urgent_coral, palette.on_primary)
        } else if p.occupied {
            (if quiet { busy.with_alpha(0.0) } else { busy }, palette.on_surface)
        } else {
            (if quiet { empty.with_alpha(0.0) } else { empty }, palette.on_surface_variant)
        };
        let button = div()
            .id(("tag", i))
            .relative()
            .flex_none()
            .w(placed.bounds.size.width)
            .h(placed.bounds.size.height)
            .row()
            .items_center()
            .justify_center()
            .gap(px(ICON_GAP))
            .cursor_pointer()
            .text_size(px(text::label()))
            .font_weight(if p.active || p.occupied {
                gpui::FontWeight::SEMIBOLD
            } else {
                gpui::FontWeight::NORMAL
            })
            .text_color(fg.hsla())
            .hover(|s| s.opacity(SHAPED_HOVER_OPACITY))
            .child(crate::shell::item_tile(
                &placed,
                fill,
                None,
            ));
        let button = match face(p, square) {
            Face::Icon(app) => button.child(app_icon(app, icon_px, fg, monochrome, palette)),
            Face::Label if square && p.named => {
                use unicode_segmentation::UnicodeSegmentation as _;
                button.child(SharedString::from(
                    p.label
                        .graphemes(true)
                        .take(SHORT_NAME_CHARS)
                        .collect::<String>(),
                ))
            }
            Face::Label if square => button.child(p.label.clone()),
            Face::Label => {
                let mut button = button.child(
                    div()
                        .px(px(if p.apps.is_empty() {
                            0.0
                        } else {
                            NUMBER_PAD_PX
                        }))
                        .child(p.label.clone()),
                );
                for app in &p.apps {
                    button = button.child(app_icon(
                        app,
                        crate::style::bar_icon(ICON),
                        fg,
                        monochrome,
                        palette,
                    ));
                }
                if p.extra > 0 {
                    button = button.child(overflow(p.extra, fg));
                }
                button
            }
        };
        tag_actions(button, monitor, p.id)
    });
    gpui::prelude::FluentBuilder::when(div().row().items_center(), b.look.vertical, |el| {
        el.flex_col()
    })
    .gap(px(gap))
    .font_features(tabular_nums())
    .children(children)
    .into_any_element()
}

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(
            ID,
            mandara_i18n::tk("Workspaces"),
            mandara_i18n::tk("Tags / workspaces with their apps"),
            Some(Zone::Left),
        ),
        |window, cx, panel_cx| {
            let liquid = Rc::new(RefCell::new(Liquid::new()));
            // MangoWM layout pill: (layout shown, pop spring, clock).
            let layout_anim = Rc::new(RefCell::new((
                String::new(),
                SpringValue::new(1.0, FAST),
                FrameClock::new(),
            )));
            let monitor: SharedString = panel_cx.monitor().to_string().into();
            let bar = domain_view(
                Domains::NAVIGATION
                    .union(Domains::CLIENTS)
                    .union(Domains::KEYBOARD),
                None,
                move |palette, window, cx| {
                    sync_icon_cache(cx);
                    let cx_ref: &gpui::App = cx;
                    let h = hub(cx_ref).read(cx_ref);
                    let Some(model) = h
                        .navigation
                        .get(monitor.as_ref())
                        .or_else(|| h.navigation.values().next())
                    else {
                        return div().into_any_element();
                    };
                    let cfg = crate::state::config(cx_ref).read(cx_ref).snapshot();
                    let list = pills(model, &h.clients, &monitor, Look::of(&cfg));
                    let monochrome =
                        cfg.appearance.bar_icons == mandara_config::IconStyle::Monochrome;
                    // A side bar stacks number-only pills in a column.
                    let vertical = crate::bar::vertical(cx_ref);
                    let along = |p: &Pill| if vertical { PILL_H } else { p.width() };

                    // A bar that shapes its items gives every tag a button in
                    // its own shapes; otherwise the shipped pills and liquid.
                    let strip =
                        if let Some(buttons) = crate::bar::items::tag_buttons(&cfg, vertical, ID) {
                            shaped_strip(&list, buttons, &monitor, monochrome, palette)
                        } else {
                            // Pixel layout of every pill (along the strip).
                            let mut xs: SmallVec<[(f32, f32); APPS_INLINE * 2]> =
                                SmallVec::with_capacity(list.len());
                            let mut x = 0.0;
                            for p in &list {
                                xs.push((x, along(p)));
                                x += along(p) + GAP;
                            }
                            // One liquid blob per active tag; neighbours fuse.
                            let spans: SmallVec<[(f32, f32); APPS_INLINE * 2]> =
                                xs.iter().map(|&(x, w)| (x, x + w)).collect();
                            let active: SmallVec<[usize; BLOBS_INLINE]> = list
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| p.active)
                                .map(|(i, _)| i)
                                .collect();
                            let strip_len = (x - GAP).max(0.0);
                            let (axis, half) = if vertical {
                                (Axis::Vertical, NUMBER_W / 2.0)
                            } else {
                                (Axis::Horizontal, PILL_H / 2.0)
                            };
                            let mirrored = (!vertical && crate::bidi::rtl()).then_some(strip_len);
                            let mut blobs = liquid.borrow_mut();
                            blobs.reconcile(&active, &spans);
                            if blobs.advance(Instant::now()) {
                                window.request_animation_frame();
                            }
                            blobs.rebuild(half);
                            let indicator = {
                                let liquid = liquid.clone();
                                let (from, to) =
                                    (palette.accent_gradient_start, palette.accent_gradient_end);
                                gpui::canvas(
                                    |_, _, _| {},
                                    move |bounds: Bounds<Pixels>, (), window, _| {
                                        liquid.borrow().paint(window, bounds.origin, axis, mirrored, from, to)
                                    },
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .w(px(if vertical { NUMBER_W } else { strip_len }))
                                .h(px(if vertical {
                                    strip_len
                                } else {
                                    PILL_H
                                }))
                            };

                            let hover = palette
                                .on_surface
                                .with_alpha(alpha(WASH_TRACK, palette))
                                .hsla();
                            let children = list.iter().enumerate().map(|(i, p)| {
                                let (px0, pw) = xs[i];
                                let centre = px0 + pw / 2.0;
                                let under = blobs.covers(centre);
                                let (fg, strong) = p.number_ink(under, palette);
                                let mut pill = div()
                                    .id(("tag", i))
                                    .h(px(PILL_H))
                                    .w(px(if vertical { NUMBER_W } else { pw }))
                                    .flex_none()
                                    .rounded_full()
                                    .row()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(ICON_GAP))
                                    .cursor_pointer()
                                    .text_size(px(text::label()))
                                    .font_weight(if strong {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(fg.hsla())
                                    .hover(move |s| s.bg(hover))
                                    .child(
                                        div()
                                            .px(px(if p.apps.is_empty() {
                                                0.0
                                            } else {
                                                NUMBER_PAD_PX
                                            }))
                                            .child(
                                                if vertical
                                                    && p.named
                                                {
                                                    use unicode_segmentation::UnicodeSegmentation as _;
                                                    SharedString::from(
                                                        p.label
                                                            .graphemes(true)
                                                            .take(SHORT_NAME_CHARS)
                                                            .collect::<String>(),
                                                    )
                                                } else {
                                                    p.label.clone()
                                                },
                                            ),
                                    );
                                for app in p.apps.iter().filter(|_| !vertical) {
                                    pill = pill.child(app_icon(
                                        app,
                                        crate::style::bar_icon(ICON),
                                        fg,
                                        monochrome,
                                        palette,
                                    ));
                                }
                                if p.extra > 0 && !vertical {
                                    pill = pill.child(overflow(p.extra, fg));
                                }
                                tag_actions(pill, &monitor, p.id)
                            });
                            gpui::prelude::FluentBuilder::when(
                                div().relative().row(),
                                vertical,
                                |el| el.flex_col(),
                            )
                            .gap(px(GAP))
                            .font_features(tabular_nums())
                            .child(indicator)
                            .children(children)
                            .into_any_element()
                        };
                    if vertical {
                        return strip;
                    }
                    // MangoWM: the active tag's layout; Umbriel: the active
                    // workspace's own layout (click cycles either), and a badge
                    // for non-default keymodes / submaps.
                    let active_layout = match model {
                        // Pinnacle's layouts belong to the user's config program,
                        // which names none and takes no request; dwl names its
                        // layout as soon as it reports.
                        NavigationModel::BitmaskTags { active_layout, .. } if active_layout.is_empty()
                            && h.keymode.is_empty()
                            && (runs(h, mandara_compositor::CompositorKind::Pinnacle) || runs(h, mandara_compositor::CompositorKind::Dwl)) => return strip,
                        NavigationModel::BitmaskTags { active_layout, .. } => active_layout,
                        NavigationModel::Workspaces { workspaces } => match workspaces
                            .iter()
                            .find(|w| w.active)
                            .map(|w| &w.layout)
                            .filter(|l| !l.is_empty())
                        {
                            Some(layout) => layout,
                            None => return strip,
                        },
                    };
                    let keymode = h.keymode.as_str();
                    let dwl = runs(h, mandara_compositor::CompositorKind::Dwl);
                    let (glyph, name) = if dwl {
                        // Its symbol, as it is in dwl: brackets stay in
                        // order in a right-to-left bar.
                        (dwl_glyph(active_layout), SharedString::from(crate::bidi::ltr_isolate(active_layout)))
                    } else {
                        let (glyph, name) = layout_label(active_layout);
                        (glyph, mandara_i18n::tr(name).into())
                    };
                    // dwl as shipped shows its layout but takes no request.
                    let switches = !dwl || h.compositor.as_ref().is_some_and(|c| c.missing_access().is_none());
                    let pop = {
                        let mut l = layout_anim.borrow_mut();
                        if l.0 != *active_layout {
                            l.0.clone_from(active_layout);
                            l.1.snap_to(0.0);
                            l.1.set_target(1.0);
                        }
                        if l.1.is_animating() {
                            let dt = l.2.tick(Instant::now());
                            if step_visible(&mut l.1, dt, POP_REST) {
                                window.request_animation_frame();
                            } else {
                                l.2.idle();
                            }
                        }
                        l.1.value().clamp(0.0, POP_MAX)
                    };
                    // Material: its container and the content on it, not a wash.
                    let (fill, hover, secondary) = if crate::style::material() {
                        let (container, content) = crate::components::badges::container(palette.secondary, palette.is_dark);
                        (container, container.mix(content, crate::components::tonal::HOVER), content)
                    } else {
                        (palette.secondary.with_alpha(TINT_FILL.0), palette.secondary.with_alpha(TINT_HOVER.0), palette.secondary)
                    };
                    // The layout pill is a button: it follows the button design
                    // picked under Themes → Components.
                    let ink = crate::components::buttons::Ink {
                        bg: Some(fill),
                        hover,
                        outline: None,
                    };
                    let layout_pill = div()
                        .id("mango-layout")
                        .h(px(PILL_H))
                        .px(px(LAYOUT_PAD_X_PX));
                    let layout_pill = crate::components::buttons::designed(
                        layout_pill,
                        "mango-layout",
                        PILL_H,
                        false,
                        ink,
                        Some(palette),
                        |el| {
                            el.rounded_full()
                                .bg(fill.hsla())
                                .hover(move |s| s.bg(hover.hsla()))
                        },
                    );
                    let layout_pill = layout_pill
                        .row()
                        .items_center()
                        .gap(px(LAYOUT_GAP_PX))
                        .text_color(secondary.hsla())
                        .text_size(px(LAYOUT_TEXT_PX))
                        // As tall as the pill: the text is then centred to
                        // the nearest pixel.
                        .line_height(px(PILL_H))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .opacity(LAYOUT_MIN_OPACITY + (1.0 - LAYOUT_MIN_OPACITY) * pop.min(1.0))
                        .child(icon(
                            glyph,
                            SMALL_ICON_PX * (LAYOUT_GLYPH_MIN + (1.0 - LAYOUT_GLYPH_MIN) * pop),
                            secondary,
                        ))
                        .child(name);
                    let layout_pill = if switches {
                        // Of the display this bar is on, focused or not.
                        let monitor = monitor.clone();
                        layout_pill.cursor_pointer().on_click(move |_, _, cx| {
                            let _ = dispatch(cx, |b| b.cycle_layout(&monitor));
                        })
                    } else {
                        layout_pill
                    };
                    let mode = (!keymode.is_empty() && keymode != "default").then(|| {
                        // A badge: shaped like the chips of the current design.
                        let chip = crate::style::chip_design();
                        div()
                            .h(px(PILL_H))
                            .px(px(KEYMODE_PAD_X_PX))
                            .rounded(px(crate::components::chips::chip_radius(chip, PILL_H)))
                            .flex()
                            .items_center()
                            .bg(palette.tertiary.hsla())
                            .text_color(palette.on_primary.hsla())
                            .text_size(px(KEYMODE_TEXT_PX))
                            .line_height(px(PILL_H))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(keymode.to_uppercase())
                    });
                    div()
                        .row()
                        .items_center()
                        .gap(px(STRIP_GAP_PX))
                        .child(strip)
                        .child(layout_pill)
                        .children(mode)
                        .into_any_element()
                },
                window,
                cx,
            );
            PluginInstance {
                bar: Some(bar),
                ..PluginInstance::empty()
            }
        },
    );

    r.command(
        ID,
        CommandSpec::new(
            "workspace list",
            mandara_i18n::tk("Tags / workspaces per monitor"),
            |_, cx| Ok(serde_json::to_value(&hub(cx).read(cx).navigation).unwrap_or_default()),
        ),
    );
    for (path, summary, action) in [
        (
            "workspace view",
            mandara_i18n::tk("Show only this tag / focus this workspace"),
            0u8,
        ),
        (
            "workspace toggle",
            mandara_i18n::tk("Toggle tag into the composite view (MangoWM `toggleview`)"),
            1,
        ),
        (
            "workspace tag-window",
            mandara_i18n::tk("Toggle the focused window onto a tag (`toggletag`)"),
            2,
        ),
    ] {
        r.command(
            ID,
            CommandSpec::new(path, summary, move |a, cx| {
                let tag = u32::try_from(a.int(0)?.clamp(1, MAX_TAG)).unwrap_or(1);
                dispatch(cx, |b| match action {
                    0 => b.select_primary("", tag),
                    1 => b.toggle_secondary("", tag),
                    _ => b.toggle_client_tag(None, tag),
                })?;
                Ok(json!({ "tag": tag }))
            })
            .arg(ArgSpec::required(
                "tag",
                ArgKind::Integer,
                mandara_i18n::tk("tag / workspace number"),
            ))
            .example("workspace view 3"),
        );
    }
    r.command(
        ID,
        CommandSpec::new(
            "workspace cycle-layout",
            mandara_i18n::tk("Switch to the next tiling layout"),
            |_, cx| {
                dispatch(cx, |b| b.cycle_layout(""))?;
                Ok(json!("ok"))
            },
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swipe_steps_once_and_sideways_only_with_shift() {
        let line = crate::plugins::audio::SCROLL_PX_PER_LINE;
        let swipe = |x: f32, y: f32| gpui::ScrollEvent { delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(x), gpui::px(y))), ..Default::default() };
        assert_eq!(pill_notches(&swipe(line, 0.0), false), 0.0);
        assert_eq!(pill_notches(&swipe(line, 0.0), true), 1.0);
        assert_eq!(pill_notches(&swipe(0.0, -line), false), -1.0);
        let steps: Vec<_> = (0..4).filter_map(|_| pill_step("DP-1", false, pill_notches(&swipe(0.0, -line / 4.0), false))).collect();
        assert_eq!(steps, [false], "four quarter notches are one step");
        assert_eq!(pill_step("DP-1", true, 0.75), None);
        assert_eq!(pill_step("DP-1", false, 0.25), None, "travel towards a window is none towards a workspace");
        assert_eq!(pill_step("DP-1", true, 0.25), Some(true));
    }

    #[gpui::test]
    async fn a_step_waits_for_the_window_before_it(cx: &mut gpui::TestAppContext) {
        let list = [1, 2].map(|id| Toplevel { id, activated: id == 1, ..Default::default() });
        let windows = cx.update(|cx| crate::windows::init_for_test(list.to_vec(), cx));
        let waiting = cx.spawn(async |mut cx| focus_arrives(2, &mut cx).await);
        cx.run_until_parked();
        assert!(!waiting.is_ready());
        windows.update(cx, |w, cx| w.focus_for_test(2, cx));
        assert!(waiting.await);
        let refused = cx.spawn(async |mut cx| focus_arrives(1, &mut cx).await);
        cx.executor().advance_clock(FOCUS_ANSWER);
        assert!(!refused.await);
    }

    #[test]
    fn the_wheel_visits_this_workspaces_windows_only() {
        let window = |id: u64, output: &str| Toplevel { id, app_id: format!("app{id}"), title: format!("{id}"), outputs: vec![output.into()], ..Default::default() };
        let client = |id: u64, tag: u32| ClientInfo { id, app_id: format!("app{id}"), title: format!("{id}"), monitor: "DP-1".into(), tags: vec![tag], ..Default::default() };
        let mut hub = crate::hub::Hub::default();
        hub.clients = vec![client(1, 1), client(2, 2), client(3, 1), client(4, 1)];
        hub.navigation.insert(
            "DP-1".into(),
            NavigationModel::Workspaces { workspaces: [1, 2].map(|id| mandara_compositor::WorkspaceStatus { id, name: id.to_string(), active: id == 1, occupied: true, urgent: false, layout: String::new() }).into() },
        );
        let list = [window(4, "DP-1"), window(1, "DP-1"), window(2, "DP-1"), Toplevel { minimized: true, ..window(3, "DP-1") }, window(5, "DP-2")];
        let here = windows_here(&list, "DP-1", &hub);
        assert_eq!(here.iter().map(|w| w.id).collect::<Vec<_>>(), [4, 1]);

        // Window 1 and one on the other workspace look the same: either may
        // be the one there, unless it has the focus.
        hub.clients.push(ClientInfo { tags: vec![2], ..client(1, 2) });
        let twins = [window(4, "DP-1"), Toplevel { activated: true, ..window(1, "DP-1") }, window(1, "DP-1")];
        let here = windows_here(&twins, "DP-1", &hub);
        assert_eq!(here.iter().map(|w| (w.id, w.activated)).collect::<Vec<_>>(), [(4, false), (1, true)]);
    }

    #[test]
    fn app_icons_are_looked_up_again_after_icons_were_installed() {
        const APP: &str = "org.mandara.test.installed-later";
        let put = |icon| ICONS.with_borrow_mut(|c| c.1[0].insert(APP.into(), icon));
        assert!(matches!(resolve_icon(APP, false), AppIcon::Missing));
        put(AppIcon::Symbolic("stale.svg".into()));
        crate::icon_theme::refresh_files();
        assert!(matches!(resolve_icon(APP, false), AppIcon::Missing), "looked up, not remembered");
        // The dock asks for a remembered file first.
        put(AppIcon::Raster(Arc::from(Path::new("/stale.png"))));
        assert!(cached_raster_icon_path(APP).is_some());
        crate::icon_theme::refresh_files();
        assert!(cached_raster_icon_path(APP).is_none());
    }

    /// Label-mode parsing keeps the same fallback when TOML is not a string.
    #[test]
    fn label_modes_read_borrowed_settings() {
        let mut config = mandara_config::ShellConfig::default();
        assert_eq!(Look::of(&config).labels, Labels::Auto);
        for (value, expected) in [
            ("dots", Labels::Dots),
            ("number", Labels::Number),
            ("unknown", Labels::Auto),
        ] {
            config
                .plugins
                .settings
                .entry(ID.into())
                .or_default()
                .insert("labels".into(), toml::Value::String(value.into()));
            assert_eq!(Look::of(&config).labels, expected);
        }
        config
            .plugins
            .settings
            .get_mut(ID)
            .unwrap()
            .insert("labels".into(), toml::Value::Integer(2));
        assert_eq!(Look::of(&config).labels, Labels::Auto);
    }

    use mandara_compositor::TagStatus;

    /// Umbriel's workspace layouts get their own names on the layout pill;
    /// an unknown code falls back to the generic "Layout".
    #[test]
    fn umbriel_layouts_are_named() {
        assert_eq!(layout_label("scrolling").1, "Scrolling");
        assert_eq!(layout_label("dwindle").1, "Dwindle");
        assert_eq!(layout_label("master").1, "Master");
        assert_eq!(layout_label("stacking").1, "Stacking");
        assert_eq!(layout_label("S").1, "Scroller", "MangoWM's codes still win");
        assert_eq!(
            layout_label("splith").1,
            "Split horizontally",
            "Sway's container layouts"
        );
        assert_eq!(layout_label("tabbed").1, "Tabbed");
        assert_eq!(
            layout_label("rivertile - left").1,
            "Tile",
            "River's rivertile"
        );
        assert_eq!(layout_label("spiral").1, "Layout");
        assert_eq!(layout_label("horizontal").1, "Side by side", "scroll's modes");
        assert_eq!(layout_label("vertical").1, "One above another");
        for (symbol, glyph) in [("[]=", "sidebar"), ("><>", "window"), ("[M]", "maximize"), ("[12]", "maximize"), ("[]", "grid"), ("(@)", "grid")] {
            assert_eq!(dwl_glyph(symbol), glyph, "dwl's {symbol}");
        }
    }

    fn tag(id: u32, active: bool) -> TagStatus {
        TagStatus {
            id,
            name: String::new(),
            active,
            occupied: false,
            urgent: false,
            client_count: 0,
            layout: "T".into(),
        }
    }

    fn client(app: &str, tag: u32) -> ClientInfo {
        ClientInfo {
            id: tag as u64,
            app_id: app.into(),
            monitor: "M".into(),
            tags: vec![tag],
            ..Default::default()
        }
    }

    #[test]
    fn scrolling_steps_to_the_neighbour_without_wrapping() {
        let tags = NavigationModel::BitmaskTags {
            tags: vec![tag(1, false), tag(2, true), tag(3, false)],
            active_layout: "T".into(),
            keymode: String::new(),
        };
        assert_eq!(
            (neighbour(&tags, true), neighbour(&tags, false)),
            (Some(3), Some(1))
        );
        let first = NavigationModel::BitmaskTags {
            tags: vec![tag(1, true), tag(2, false)],
            active_layout: "T".into(),
            keymode: String::new(),
        };
        assert_eq!(neighbour(&first, false), None, "no wrap past the first tag");
        let ws = |id: u32, active: bool| mandara_compositor::WorkspaceStatus {
            id,
            name: String::new(),
            active,
            occupied: false,
            urgent: false,
            layout: String::new(),
        };
        let spaces = NavigationModel::Workspaces {
            workspaces: vec![ws(4, false), ws(7, true)],
        };
        assert_eq!(
            (neighbour(&spaces, false), neighbour(&spaces, true)),
            (Some(4), None)
        );
    }

    /// `cfg` with `style` and its preset's items: the bar's zones and,
    /// for a style with a rail, the left side bar's groups.
    fn styled(style: mandara_config::bar_styles::BarStyle) -> mandara_config::ShellConfig {
        let mut cfg = mandara_config::ShellConfig::default();
        style.apply(&mut cfg);
        let ids = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let [l, c, r] = style.zones();
        let bar = cfg.bar_mut();
        (bar.left, bar.center, bar.right) = (ids(l), ids(c), ids(r));
        if let Some([t, m, b]) = style.rail() {
            (
                cfg.side_bars.left.top,
                cfg.side_bars.left.middle,
                cfg.side_bars.left.bottom,
            ) = (ids(t), ids(m), ids(b));
        }
        cfg
    }

    #[test]
    fn every_bar_style_shows_app_icons_in_its_own_tag_buttons() {
        use mandara_config::bar_styles::BarStyle;
        let ws = |id: u32| mandara_compositor::WorkspaceStatus {
            id,
            name: id.to_string(),
            active: id == 1,
            occupied: id == 2,
            urgent: false,
            layout: String::new(),
        };
        let models = [
            NavigationModel::BitmaskTags {
                tags: vec![tag(1, true), tag(2, false), tag(3, false)],
                active_layout: "T".into(),
                keymode: String::new(),
            },
            NavigationModel::Workspaces {
                workspaces: vec![ws(1), ws(2), ws(3)],
            },
        ];
        let clients = vec![client("zed", 2)];
        for style in BarStyle::ALL {
            let mut cfg = styled(style);
            // Where the preset puts the tags: its rail, or the bar itself.
            let on_rail = cfg.side_bar_on(false)
                && cfg
                    .side_bars
                    .left
                    .zones()
                    .iter()
                    .any(|z| z.iter().any(|id| id == ID));
            assert!(
                on_rail
                    || cfg
                        .bar()
                        .left
                        .iter()
                        .chain(&cfg.bar().center)
                        .any(|id| id == ID),
                "{style:?} places the tags"
            );
            let vertical = on_rail || cfg.bar().position.is_vertical();
            let buttons = crate::bar::items::tag_buttons(&cfg, vertical, ID)
                .unwrap_or_else(|| panic!("{style:?}: tags take the bar's shapes"));
            assert_eq!(buttons.look.vertical, vertical);
            assert!(
                (crate::bar::items::TAG_MIN_PX..=crate::bar::items::TAG_MAX_PX)
                    .contains(&buttons.thick),
                "{style:?}"
            );
            for model in &models {
                // App icons on (the default): the tag with an app shows it.
                let list = pills(model, &clients, "M", Look::of(&cfg));
                let busy = list.iter().find(|p| p.id == 2).unwrap();
                match face(busy, buttons.square()) {
                    Face::Icon(app) => assert_eq!(app, "zed", "{style:?}"),
                    Face::Label => assert!(
                        !buttons.square() && busy.apps.as_slice() == ["zed"],
                        "{style:?}: a wide button shows the icons beside the number"
                    ),
                }
                assert_eq!(
                    face(list.iter().find(|p| p.id == 3).unwrap(), buttons.square()),
                    Face::Label,
                    "an empty tag shows its number"
                );
                // Off: numbers only, in every style.
                cfg.plugins
                    .settings
                    .entry(ID.into())
                    .or_default()
                    .insert("app_icons".into(), false.into());
                let list = pills(model, &clients, "M", Look::of(&cfg));
                assert!(
                    list.iter()
                        .all(|p| p.apps.is_empty() && face(p, buttons.square()) == Face::Label),
                    "{style:?}"
                );
                assert!(
                    list.iter().find(|p| p.id == 2).is_some_and(|p| p.occupied),
                    "{style:?}: a tag with windows still reads as busy"
                );
                cfg.plugins.settings.remove(ID);
            }
            // Every button sits inside the bar's thickness, in its shapes.
            for i in 0..3 {
                let placed = buttons.place(NUMBER_W, i, 3);
                let across = if vertical {
                    placed.bounds.size.width
                } else {
                    placed.bounds.size.height
                };
                assert!(f32::from(across) <= buttons.thick + 1e-3, "{style:?}");
            }
        }
        // The shipped bar keeps its liquid pills (and their icons).
        assert!(
            crate::bar::items::tag_buttons(&mandara_config::ShellConfig::default(), false, ID)
                .is_none()
        );
    }

    #[test]
    fn pill_looks_hide_empty_tags_drop_icons_and_relabel() {
        let mut t3 = tag(3, false);
        t3.urgent = true;
        let model = NavigationModel::BitmaskTags {
            tags: vec![tag(1, false), tag(2, true), t3, tag(4, false)],
            active_layout: "T".into(),
            keymode: String::new(),
        };
        let clients = vec![client("zed", 1)];
        let hide = Look {
            hide_empty: true,
            ..Look::default()
        };
        let ids: Vec<u32> = pills(&model, &clients, "M", hide)
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(
            ids,
            [1, 2, 3],
            "empty tag 4 hides; the active and the urgent one stay"
        );
        let bare = pills(
            &model,
            &clients,
            "M",
            Look {
                app_icons: false,
                ..Look::default()
            },
        );
        assert!(bare[0].apps.is_empty() && bare[0].width() == NUMBER_W);
        let dots = pills(
            &model,
            &clients,
            "M",
            Look {
                labels: Labels::Dots,
                ..Look::default()
            },
        );
        assert!(dots.iter().all(|p| p.label.as_ref() == DOT_LABEL));
        let ws = |id: u32, name: &str| mandara_compositor::WorkspaceStatus {
            id,
            name: name.into(),
            active: id == 1,
            occupied: false,
            urgent: false,
            layout: String::new(),
        };
        let named = NavigationModel::Workspaces {
            workspaces: vec![ws(1, "ω"), ws(2, "browser")],
        };
        let auto: Vec<String> = pills(&named, &[], "M", Look::default())
            .iter()
            .map(|p| p.label.to_string())
            .collect();
        assert_eq!(
            auto,
            ["ω", "2"],
            "short names show, long ones fall back to the number"
        );
        let numbers: Vec<String> = pills(
            &named,
            &[],
            "M",
            Look {
                labels: Labels::Number,
                ..Look::default()
            },
        )
        .iter()
        .map(|p| p.label.to_string())
        .collect();
        assert_eq!(numbers, ["1", "2"]);
    }

    #[test]
    fn named_tags_show_their_name_and_more_than_nine_all_have_a_pill() {
        let model = NavigationModel::BitmaskTags {
            tags: (1..=12)
                .map(|id| TagStatus {
                    name: match id {
                        1 => "terminal".into(),
                        12 => "ab".into(),
                        _ => String::new(),
                    },
                    ..tag(id, id == 1 || id == 11)
                })
                .collect(),
            active_layout: String::new(),
            keymode: String::new(),
        };
        let shown = |labels| {
            pills(&model, &[], "M", Look { labels, ..Look::default() })
                .iter()
                .map(|p| p.label.to_string())
                .collect::<Vec<_>>()
        };
        let auto = shown(Labels::Auto);
        assert_eq!((auto.len(), auto[0].as_str(), auto[1].as_str(), auto[10].as_str(), auto[11].as_str()), (12, "terminal", "2", "11", "ab"));
        assert_eq!(shown(Labels::Number)[0], "1", "a tag always has its place's number");
        assert_eq!(neighbour(&model, true), Some(2));
    }

    #[test]
    fn pills_carry_unique_apps_capped_at_three() {
        let model = NavigationModel::BitmaskTags {
            tags: vec![tag(1, true), tag(2, false)],
            active_layout: "T".into(),
            keymode: String::new(),
        };
        let clients = vec![
            client("zed", 1),
            client("zed", 1),
            client("firefox", 1),
            client("a", 1),
            client("b", 1),
            client("c", 1),
        ];
        let p = pills(&model, &clients, "M", Look::default());
        assert_eq!(p[0].apps.as_slice(), ["zed", "firefox", "a"]);
        assert_eq!(p[0].extra, 2);
        assert!(p[1].apps.is_empty());
        assert_eq!(p[1].width(), NUMBER_W, "empty tags show only their number");
        assert!(p[0].width() > NUMBER_W);
    }

    /// Five number-only pills laid out like the bar does.
    fn strip() -> Vec<(f32, f32)> {
        (0..5)
            .map(|i| i as f32 * (NUMBER_W + GAP))
            .map(|x| (x, x + NUMBER_W))
            .collect()
    }

    /// Runs the blobs to rest at 144 Hz.
    fn settle(l: &mut Liquid) {
        let mut frames = 0;
        while l.step(1.0 / 144.0) {
            frames += 1;
            assert!(frames < 10_000, "the springs never rest");
        }
    }

    fn pills_of(l: &Liquid) -> Vec<Option<usize>> {
        let mut p: Vec<_> = l.blobs.iter().map(|b| b.pill).collect();
        p.sort();
        p
    }

    #[test]
    fn active_sets_map_to_blobs() {
        let s = strip();
        let half = PILL_H / 2.0;
        // Contiguous: two blobs that melt into one traced shape.
        let mut l = Liquid::new();
        l.reconcile(&[1, 2], &s);
        assert_eq!(pills_of(&l), [Some(1), Some(2)]);
        l.rebuild(half);
        assert!(l.quads.is_empty());
        assert_eq!(l.outline.contours().count(), 1, "adjacent tags fuse");
        assert!(l.covers(s[1].0 + NUMBER_W / 2.0) && l.covers(s[2].0 + NUMBER_W / 2.0));
        assert!(!l.covers(s[3].0 + NUMBER_W / 2.0));
        // Non-contiguous: two separate exact capsules.
        let mut l = Liquid::new();
        l.reconcile(&[0, 2], &s);
        l.rebuild(half);
        assert_eq!(l.quads.as_slice(), [s[0], s[2]]);
        assert!(l.outline.is_empty());
        assert!(
            !l.covers(s[1].0 + NUMBER_W / 2.0),
            "the tag between stays uncovered"
        );
        // Empty: nothing drawn.
        let mut l = Liquid::new();
        l.reconcile(&[], &s);
        l.rebuild(half);
        assert!(l.blobs.is_empty() && l.quads.is_empty() && l.outline.is_empty());
    }

    #[test]
    fn viewing_another_tag_moves_the_same_blob() {
        let s = strip();
        let mut l = Liquid::new();
        l.reconcile(&[0], &s);
        l.reconcile(&[3], &s);
        assert_eq!(
            pills_of(&l),
            [Some(3)],
            "the indicator travels, it doesn't respawn"
        );
        assert_eq!(
            l.blobs[0].start.value(),
            s[0].0,
            "starting from where it was"
        );
        l.step(1.0 / 144.0);
        let (a, b) = l.blobs[0].span();
        assert!(b - a > NUMBER_W, "it stretches as it travels");
        settle(&mut l);
        assert_eq!(l.blobs[0].span(), s[3]);
    }

    #[test]
    fn toggled_tags_grow_and_shrink_in_place() {
        let s = strip();
        let mut l = Liquid::new();
        l.reconcile(&[0], &s);
        l.reconcile(&[0, 2], &s);
        assert_eq!(pills_of(&l), [Some(0), Some(2)]);
        let grown = l.blobs.iter().find(|b| b.pill == Some(2)).unwrap();
        let centre = (s[2].0 + s[2].1) / 2.0;
        assert_eq!(
            grown.span(),
            (centre, centre),
            "a new blob grows from its pill's centre"
        );
        settle(&mut l);
        assert_eq!(
            l.blobs.iter().find(|b| b.pill == Some(2)).unwrap().span(),
            s[2]
        );
        // Toggling it off shrinks it into its centre, then drops it.
        l.reconcile(&[0], &s);
        assert_eq!(pills_of(&l), [None, Some(0)]);
        settle(&mut l);
        assert_eq!(pills_of(&l), [Some(0)]);
        assert_eq!(l.blobs[0].span(), s[0], "the remaining blob never moved");
    }

    #[test]
    fn wide_names_reserve_the_label_em() {
        let wide = Pill {
            id: mandara_compositor::UNNUMBERED_ID_BASE,
            label: "界界界界界界界界界界界界界界界界".into(),
            named: true,
            active: false,
            urgent: false,
            occupied: false,
            apps: SmallVec::new(),
            extra: 0,
        };
        assert!(wide.width() >= 16.0 * text::label() + LABEL_PAD_PX);
        let latin = Pill {
            id: mandara_compositor::UNNUMBERED_ID_BASE,
            label: "web".into(),
            named: true,
            active: false,
            urgent: false,
            occupied: false,
            apps: SmallVec::new(),
            extra: 0,
        };
        assert_eq!(latin.width(), 3.0 * LABEL_CHAR_W_PX + LABEL_PAD_PX);
    }

    /// dwl and River say that a tag has windows, not which ones.
    #[test]
    fn a_tag_with_unnamed_windows_stands_out_from_an_empty_one() {
        let palette = mandara_theme::engine::default_palette(true);
        let tag = |id: u32, occupied: bool, active: bool| TagStatus { id, name: String::new(), active, occupied, urgent: false, client_count: 0, layout: String::new() };
        let model = NavigationModel::BitmaskTags { tags: vec![tag(1, false, true), tag(2, true, false), tag(3, false, false)], active_layout: String::new(), keymode: String::new() };
        let list = pills(&model, &[], "M", Look::default());
        let ink: Vec<_> = list.iter().map(|p| p.number_ink(p.active, &palette)).collect();
        assert_eq!(ink[0], (palette.on_primary, true));
        assert_eq!(ink[1], (palette.on_surface, true));
        assert!(!ink[2].1 && ink[2].0 != ink[1].0);
    }

    #[test]
    fn idle_blobs_skip_rebuilds() {
        let s = strip();
        let mut l = Liquid::new();
        l.reconcile(&[1, 2], &s);
        l.rebuild(PILL_H / 2.0);
        let before = l.outline.contours().next().unwrap().as_ptr();
        l.reconcile(&[1, 2], &s);
        assert!(!l.advance(Instant::now()), "nothing moves");
        l.rebuild(PILL_H / 2.0);
        assert_eq!(l.outline.contours().next().unwrap().as_ptr(), before);
    }
}
