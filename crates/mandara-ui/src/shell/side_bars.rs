//! The side bars inside the shell surface (`[side_bars]`, geometry in
//! [`crate::bar::side`]). Their groups are three more bar zones per side
//! (after the main bar's three): the same chips, panels, input masking and
//! per-output rules as the main bar, laid out down the screen edge.
//!
//! Joined to a top or bottom bar, a side bar is a column of the bar's own
//! fill hanging from it with concave fillets, so the three read as one
//! frame. Separate ones float as glass pills, an island or a slab. An
//! unpinned side bar slides off its edge and comes back when the pointer
//! rests on that edge.

use std::sync::Arc;

use gpui::{AnyElement, Hsla, RenderImage};
use mandara_config::side_bars::{SideBarAccent, SideBarChips, SideBarShape};

use super::*;
use crate::bar::side;

/// Zones of the main bar (start, centre, end); each side bar's three
/// groups (top, middle, bottom) follow, left then right; then every extra
/// bar's three groups.
pub(super) const MAIN_ZONES: usize = 3;
pub(super) const SIDE_ZONES: usize = 2 * GROUPS;
/// The fixed zones before the extra bars (main + side bars).
pub(super) const ZONES: usize = MAIN_ZONES + SIDE_ZONES;
/// Groups per side bar or extra bar.
const GROUPS: usize = 3;

/// What a shell zone belongs to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Zone {
    /// The main bar's start / centre / end group.
    Main(usize),
    /// Side bar `side`'s group.
    Side(usize, usize),
    /// Extra bar `bar`'s group.
    Extra(usize, usize),
}

/// How many zones the surface has with `extras` extra bars.
pub(super) fn zone_count(extras: usize) -> usize {
    ZONES + extras * GROUPS
}

/// `slot`'s zone moved from the extra bar at `old_ids[..]` to the same bar
/// in `new`, keeping its group (bars keep their slots by id when they
/// reorder); `None` when that bar is gone. Zones that aren't an extra bar
/// (the main bar, side bars, a sentinel) are unchanged.
fn remap_extra_zone(
    slot: Option<(usize, usize)>,
    old_ids: &[String],
    new: &[ExtraBar],
) -> Option<(usize, usize)> {
    let (z, i) = slot?;
    let Some(Zone::Extra(e, g)) = zone_kind(z, old_ids.len()) else {
        return Some((z, i));
    };
    let id = old_ids.get(e)?;
    let e = new.iter().position(|bar| bar.id == *id)?;
    Some((ZONES + e * GROUPS + g, i))
}

/// The bar a zone belongs to.
pub(super) fn zone_kind(z: usize, extras: usize) -> Option<Zone> {
    if z < MAIN_ZONES {
        Some(Zone::Main(z))
    } else if z < MAIN_ZONES + SIDE_ZONES {
        let k = z - MAIN_ZONES;
        Some(Zone::Side(k / GROUPS, k % GROUPS))
    } else if z < zone_count(extras) {
        let k = z - ZONES;
        Some(Zone::Extra(k / GROUPS, k % GROUPS))
    } else {
        None
    }
}

/// One extra bar's live state on this output (the primary keeps the
/// existing single-bar state; this is the same bar without spring morphs).
pub(super) struct ExtraBar {
    pub(super) id: String,
    pub(super) bar: mandara_config::BarConfig,
    pub(super) zones: [Vec<Slot>; GROUPS],
    pub(super) metrics: Metrics,
    /// Geometry in bar space (top-oriented), moved onto the screen by
    /// [`ShellView::extra_rect`].
    pub(super) geometry: layout::BarGeometry,
    /// Distance from the screen edge of the bars stacked outside it.
    pub(super) offset: f32,
    /// The extent along the edge (a vertical bar stops between the top and
    /// bottom stacks).
    pub(super) along: f32,
    /// For a vertical bar: where its span starts (below the top stack).
    pub(super) along_offset: f32,
    /// Room between this bar's inner edge and the innermost bar on its edge
    /// (panels start past all of them).
    pub(super) panel_clear: f32,
    pub(super) on: bool,
    /// This bar's own auto-hide (`[bars.<id>.auto_hide]`).
    pub(super) autohide: crate::bar::autohide::AutoHide,
    /// Pending hide after the pointer left this bar.
    pub(super) hide_task: Option<gpui::Task<()>>,
}

impl ExtraBar {
    /// Each group's item lengths, and which wear a capsule of their own.
    fn items(&self, m: &Metrics) -> ([layout::PerItem<f32>; 3], [layout::PerItem<bool>; 3]) {
        let room = m.height - m.chip_inset() * 2.0;
        (
            std::array::from_fn(|g| self.zones[g].iter().map(|s| content_length(s, m.vertical, room)).collect()),
            std::array::from_fn(|g| self.zones[g].iter().map(|s| m.capsule_min > 0.0 && s.capsule).collect()),
        )
    }

    /// [`layout::fit_zones`] of its items as metrics `m` have them.
    fn fit(&self, m: &Metrics, along: f32, dock: Option<f32>) -> layout::ZoneFit {
        let (lengths, capsules) = self.items(m);
        layout::fit_zones(m, along, &lengths, &capsules, dock, self.metrics.zone_rows)
    }

    fn new(id: &str, bar: mandara_config::BarConfig) -> Self {
        let m = Metrics::default_for(bar.effective_layout(), bar.position);
        Self {
            id: id.to_string(),
            bar,
            zones: [Vec::new(), Vec::new(), Vec::new()],
            metrics: m,
            geometry: layout::compute(&m, 1.0, [0.0; 3]),
            offset: 0.0,
            along: 1.0,
            along_offset: 0.0,
            panel_clear: 0.0,
            on: false,
            autohide: crate::bar::autohide::AutoHide::for_extra(),
            hide_task: None,
        }
    }
}

/// Reveal / hide spring of an unpinned side bar (the bar auto-hide's feel).
const REVEAL_SPRING: SpringConfig = SpringConfig::new(320.0, 30.0, 1.0);
/// Shown fraction below which a hidden side bar offers its reveal strip.
const STRIP_BELOW: f32 = 0.5;
/// Alpha of the pill / island wash behind side bar items at strength 1.
const CHIP_WASH_ALPHA: f32 = 0.14;
/// Alpha of an item's wash under the pointer (scaled by its hover).
const HOVER_WASH_ALPHA: f32 = 0.1;

/// The palette role a side bar lights up with.
pub(super) fn accent_color(a: SideBarAccent, p: &MandaraPalette) -> Color {
    match a {
        SideBarAccent::Theme => p.primary,
        SideBarAccent::Secondary => p.secondary,
        SideBarAccent::Tertiary => p.tertiary,
        SideBarAccent::Emerald => p.success_emerald,
        SideBarAccent::Amber => p.warning_amber,
        SideBarAccent::Coral => p.urgent_coral,
    }
}

/// Everything a side bar's layout depends on: its groups re-target when
/// any of it changes.
#[derive(Clone, Debug, PartialEq)]
struct SideKey {
    widths: [f32; 3],
    span: (u32, u32),
    chip: u32,
    metrics: Metrics,
}

/// One side bar's live state on this output.
pub(super) struct SideBar {
    pub(super) zones: [Vec<Slot>; 3],
    /// Group rects and the shared backdrop in rail space (see
    /// [`crate::bar::side`]); the span places them on the screen.
    groups: [SpringValue<Bounds<Pixels>>; 3],
    backdrop: SpringValue<Bounds<Pixels>>,
    pill_radius: SpringValue<Pixels>,
    /// 1 = out, 0 = slid off its edge.
    shown: SpringValue<f32>,
    /// The pointer is on the bar (or rested on its edge long enough).
    hovering: bool,
    hide_task: Option<Task<()>>,
    reveal_task: Option<Task<()>>,
    applied: Option<SideKey>,
    pub(super) metrics: Metrics,
    /// `(y, length)` of the screen edge its items are laid out on.
    pub(super) span: (f32, f32),
    /// Items' extent across the bar.
    pub(super) chip: f32,
    /// It shows on this output this frame.
    pub(super) on: bool,
}

impl SideBar {
    pub(super) fn new(right: bool) -> Self {
        let zero = Bounds::default();
        let spring = SpringConfig::default();
        Self {
            zones: [Vec::new(), Vec::new(), Vec::new()],
            groups: [
                SpringValue::new(zero, spring),
                SpringValue::new(zero, spring),
                SpringValue::new(zero, spring),
            ],
            backdrop: SpringValue::new(zero, spring),
            pill_radius: SpringValue::new(px(INITIAL_PILL_RADIUS_PX), spring),
            shown: SpringValue::new(0.0, REVEAL_SPRING),
            hovering: false,
            hide_task: None,
            reveal_task: None,
            applied: None,
            metrics: Metrics::default_for(
                BarLayout::MinimalEdge,
                if right {
                    BarPosition::Right
                } else {
                    BarPosition::Left
                },
            ),
            span: (0.0, 0.0),
            chip: 0.0,
            on: false,
        }
    }

    pub(super) fn shown(&self) -> f32 {
        self.shown.value().clamp(0.0, 1.0)
    }

    /// The side bar is (mostly) off its edge.
    pub(super) fn hidden(&self) -> bool {
        self.shown() < STRIP_BELOW
    }

    /// The bar's group pill radius right now.
    pub(super) fn pill_radius(&self) -> f32 {
        f32::from(self.pill_radius.value())
    }

    /// Puts everything where it is headed.
    pub(super) fn settle(&mut self) {
        for g in &mut self.groups {
            g.snap_to_target();
        }
        self.backdrop.snap_to_target();
        self.pill_radius.snap_to_target();
        self.shown.snap_to_target();
    }

    fn step(&mut self, dt: f32) -> bool {
        let mut animating = false;
        for g in &mut self.groups {
            animating |= g.step(dt);
        }
        animating |= self.backdrop.step(dt);
        animating |= self.pill_radius.step(dt);
        animating |= self.shown.step(dt);
        for zone in &mut self.zones {
            for slot in zone {
                slot.hover.set_target(if slot.hovered { 1.0 } else { 0.0 });
                animating |= slot.hover.step(dt);
            }
        }
        animating
    }
}

/// How one zone's chips are drawn (the main bar's or a side bar's).
pub(super) struct ZoneLook {
    pub m: Metrics,
    pub pill_radius: f32,
    /// Room across the bar for an item's content (wider content hides).
    pub room: f32,
    /// One capsule under the whole group / one under every item.
    pub group_capsule: bool,
    pub item_capsules: bool,
    pub fill: Color,
    /// What the opacity of capsule colours is multiplied by.
    pub fill_strength: f32,
    pub edge: Option<Color>,
    pub accent: Color,
    pub hover: Color,
    pub separator: BarSeparator,
    /// The shapes of item capsules.
    pub items: crate::bar::items::ItemLook,
    /// The colour of icon-sized items.
    pub icon_fill: Color,
    /// The bar's own colour under the items (round shapes are composited
    /// over it).
    pub under: Color,
    /// This bar's text size and weight (its own scale and weight, else the
    /// interface's).
    pub text_px: f32,
    pub weight: gpui::FontWeight,
}

impl ZoneLook {
    /// Whether `slot` is drawn on a capsule of its own.
    pub fn capsule(&self, slot: &Slot) -> bool {
        slot.capsule || self.item_capsules && slot.look.capsule != ItemCapsule::None
    }
}

impl ShellView {
    /// The slots of zone `z` (main bar, a side bar or an extra bar).
    pub(super) fn zone(&self, z: usize) -> Option<&Vec<Slot>> {
        match zone_kind(z, self.extras.len())? {
            Zone::Main(g) => self.zones.get(g),
            Zone::Side(s, g) => Some(&self.sides[s].zones[g]),
            Zone::Extra(e, g) => self.extras.get(e).map(|bar| &bar.zones[g]),
        }
    }

    pub(super) fn zone_mut(&mut self, z: usize) -> Option<&mut Vec<Slot>> {
        let extras = self.extras.len();
        match zone_kind(z, extras)? {
            Zone::Main(g) => self.zones.get_mut(g),
            Zone::Side(s, g) => Some(&mut self.sides[s].zones[g]),
            Zone::Extra(e, g) => self.extras.get_mut(e).map(|bar| &mut bar.zones[g]),
        }
    }

    /// The bar a zone belongs to: its metrics.
    pub(super) fn zone_metrics(&self, z: usize) -> Metrics {
        match zone_kind(z, self.extras.len()) {
            Some(Zone::Side(s, _)) => self.sides[s].metrics,
            Some(Zone::Extra(e, _)) => self.extras[e].metrics,
            _ => self.metrics,
        }
    }

    /// Whether the visible panel came out of side bar `side`.
    fn panel_from(&self, side: usize) -> bool {
        self.panel_visible
            && self
                .panel_slot
                .and_then(|p| zone_kind(p.0, self.extras.len()))
                .is_some_and(|z| matches!(z, Zone::Side(s, _) if s == side))
    }

    /// Lays out both side bars for this frame and sets where they slide.
    pub(super) fn update_sides(&mut self, cfg: &ShellConfig) {
        let scale = crate::style::radius_scale();
        let bar_here = cfg.bar_on_output(&self.monitor);
        // The side bars span between the extra bars stacked on the top and
        // bottom edges.
        let span = side::span_between(self.surface.1, self.stack_top, self.stack_bottom);
        for s in 0..2 {
            let right = s == 1;
            let from_panel = self.panel_from(s);
            let bar = &mut self.sides[s];
            if !bar_here || !cfg.side_bar_on_output(right, &self.monitor) {
                bar.on = false;
                bar.applied = None;
                bar.hovering = false;
                bar.shown.snap_to(0.0);
                continue;
            }
            let m = side::metrics_on(cfg, right, &self.monitor, scale);
            let chip = cfg.side_bars.items(right, cfg.bar()).chip_size;
            bar.on = true;
            bar.metrics = m;
            bar.span = span;
            bar.chip = chip;
            // Every group fitted into its share of the edge (as the main
            // bar's zones are: `ShellView::fit_zones`).
            let lengths: [smallvec::SmallVec<[f32; 16]>; 3] = std::array::from_fn(|g| {
                bar.zones[g]
                    .iter()
                    .map(|sl| content_length(sl, true, chip))
                    .collect()
            });
            let wanted: [f32; 3] = std::array::from_fn(|g| layout::zone_width(&lengths[g], &m));
            let limits = layout::zone_limits(&m, span.1, wanted);
            let mut widths = [0.0; 3];
            for g in 0..GROUPS {
                let fit = layout::fit_slots(&lengths[g], &m, limits[g], g == GROUPS - 1);
                let mut kept: smallvec::SmallVec<[f32; 16]> = smallvec::SmallVec::new();
                for ((slot, limit), len) in bar.zones[g].iter().zip(fit).zip(&lengths[g]) {
                    slot.limit.set(limit);
                    kept.push(limit.map_or(0.0, |l| len.min(l)));
                }
                widths[g] = layout::zone_width(&kept, &m);
            }
            let key = SideKey {
                widths: widths.map(f32::round),
                span: (span.0 as u32, span.1 as u32),
                chip: chip as u32,
                metrics: m,
            };
            if bar.applied.as_ref() != Some(&key) {
                // The first layout (or the first with items) jumps there.
                let first = bar.applied.as_ref().is_none_or(|k| {
                    k.widths.iter().all(|w| *w <= 0.0) || k.metrics.layout != m.layout
                });
                let geo = layout::compute(&m, span.1, widths);
                for (g, t) in bar.groups.iter_mut().zip(geo.pills) {
                    g.set_target(t);
                }
                bar.backdrop.set_target(geo.backdrop);
                bar.pill_radius.set_target(geo.pill_radius);
                if first {
                    for g in &mut bar.groups {
                        g.snap_to_target();
                    }
                    bar.backdrop.snap_to_target();
                    bar.pill_radius.snap_to_target();
                }
                bar.applied = Some(key);
            }
            let out = cfg.side_bars.side(right).pinned || bar.hovering || from_panel;
            bar.shown.set_target(if out { 1.0 } else { 0.0 });
            if cfg
                .motion
                .reduced(mandara_core::spring::system_reduced_motion())
            {
                bar.shown.snap_to_target();
            }
        }
    }

    pub(super) fn step_sides(&mut self, dt: f32) -> bool {
        let mut animating = false;
        for bar in &mut self.sides {
            animating |= bar.step(dt);
        }
        animating
    }

    /// Horizontal slide of side bar `s` this frame.
    fn side_shift(&self, s: usize) -> f32 {
        let bar = &self.sides[s];
        side::shift(&bar.metrics, s == 1, bar.shown())
    }

    /// A rail-space rect of side bar `s` on the screen, slid as it is now.
    fn side_rect(&self, s: usize, r: Bounds<Pixels>) -> Bounds<Pixels> {
        let bar = &self.sides[s];
        let b = side::to_screen(s == 1, r, self.surface, bar.span.0);
        Bounds {
            origin: point(b.origin.x + px(self.side_shift(s)), b.origin.y),
            size: b.size,
        }
    }

    /// The shape group `g` of side bar `s` lies on, and its radius: its own
    /// pill, or the island all three share.
    pub(super) fn side_pill(&self, s: usize, g: usize, island: bool) -> (Bounds<Pixels>, f32) {
        let bar = &self.sides[s];
        let shape = if island { bar.backdrop.value() } else { bar.groups[g].value() };
        (self.side_rect(s, shape), bar.pill_radius())
    }

    /// Chip rects of every visible slot in side bar zone `z`.
    pub(super) fn side_slot_rects(&self, z: usize) -> SlotRects {
        let Some(Zone::Side(s, g)) = zone_kind(z, self.extras.len()) else {
            return SlotRects::new();
        };
        let bar = &self.sides[s];
        if !bar.on {
            return bar.zones[g].iter().map(|_| None).collect();
        }
        let extents: smallvec::SmallVec<[f32; 16]> = bar.zones[g]
            .iter()
            .map(|sl| {
                sl.limit
                    .get()
                    .map_or(0.0, |l| content_length(sl, true, bar.chip).min(l))
            })
            .collect();
        side::chip_rects(&bar.metrics, bar.groups[g].value(), &extents, bar.chip)
            .into_iter()
            .map(|r| r.map(|r| self.side_rect(s, r)))
            .collect()
    }

    /// Collapsed and expanded rects of a panel opened from a side bar chip.
    pub(super) fn side_panel_rects(
        &self,
        cfg: &ShellConfig,
        (z, i): (usize, usize),
        target: gpui::Size<Pixels>,
    ) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let Zone::Side(s, _) = zone_kind(z, self.extras.len())? else {
            return None;
        };
        let bar = &self.sides[s];
        let chip = self.panel_chip((z, i))?;
        Some(side::panel_rects(
            &bar.metrics,
            s == 1,
            self.surface,
            bar.span,
            chip,
            target,
            cfg.panels.animation,
        ))
    }

    /// Whether side bar `s` draws the main bar's fillet on its side (it is
    /// joined there, out or not).
    pub(super) fn side_takes_corner(&self, cfg: &ShellConfig, s: usize) -> bool {
        cfg.side_bars_join_on(&self.monitor) && self.sides[s].on
    }

    /// A separate side bar's fill: the frame colour, tinted toward its
    /// accent, at its opacity.
    pub(super) fn side_fill(&self, cfg: &ShellConfig, s: usize, palette: &MandaraPalette) -> Color {
        let sb = &cfg.side_bars;
        let base = frame_color(palette);
        let tinted = if sb.tint() > 0.0 {
            base.mix(accent_color(sb.side(s == 1).accent, palette), sb.tint())
        } else {
            base
        };
        tinted.with_alpha(base.alpha() * sb.opacity())
    }

    /// How side bar `s`'s chips are drawn.
    pub(super) fn side_look(
        &self,
        cfg: &ShellConfig,
        s: usize,
        palette: &MandaraPalette,
    ) -> ZoneLook {
        let sb = &cfg.side_bars;
        let accent = accent_color(sb.side(s == 1).accent, palette);
        // This bar's own item look, or the shared one.
        let items = sb.items(s == 1, cfg.bar());
        ZoneLook {
            m: self.sides[s].metrics,
            pill_radius: self.sides[s].pill_radius(),
            room: self.sides[s].chip,
            group_capsule: items.chips == SideBarChips::Island,
            item_capsules: items.chips == SideBarChips::Pills,
            fill_strength: 1.0,
            fill: accent.with_alpha(CHIP_WASH_ALPHA * sb.chip_fill()),
            edge: None,
            accent,
            hover: accent.with_alpha(if cfg.bar().hover_highlight {
                HOVER_WASH_ALPHA
            } else {
                0.0
            }),
            separator: BarSeparator::None,
            items: crate::bar::items::ItemLook {
                item: items.item_shape,
                icon: items.icon_shape,
                radius: self.sides[s].metrics.radius,
                vertical: true,
            },
            icon_fill: crate::bar::items::icon_color(
                items.icon_fill,
                accent.with_alpha(CHIP_WASH_ALPHA * sb.chip_fill()),
                palette,
            ),
            // Joined, the side bar is the main bar's material.
            under: if cfg.side_bars_join_on(&self.monitor) {
                frame_color(palette).with_alpha(
                    frame_color(palette).alpha() * ranges::OPACITY.clamp(cfg.bar().opacity, 1.0),
                )
            } else {
                self.side_fill(cfg, s, palette)
            },
            text_px: bar_text_px(cfg),
            weight: bar_weight_for(cfg, cfg.bar()),
        }
    }

    /// The side bars' own shapes: joined columns with their fillets, or
    /// floating pills / island / slab of glass. `joined_fill` is the main
    /// bar's fill; `(y0, y1)` the screen span a joined column covers (to the
    /// main bar's edge, following its auto-hide); `seam` the overlap that
    /// hides the join on opaque fills.
    pub(super) fn side_frames(
        &self,
        cfg: &ShellConfig,
        palette: &MandaraPalette,
        joined_fill: Hsla,
        (y0, y1): (f32, f32),
        seam: f32,
        scale: f32,
        frost: Option<&Arc<RenderImage>>,
        out: (f32, f32),
        joined_glass: &rearrange::Frame,
        bar_layer: &dyn Fn(f32) -> crate::glass::Layer,
        clear: Option<&dyn Fn(Color, f32) -> crate::glass::Layer>,
    ) -> Vec<AnyElement> {
        let mut els = Vec::new();
        let joined = cfg.side_bars_join_on(&self.monitor);
        let bar_on_top = cfg.bar().position != BarPosition::Bottom;
        let snap = |v: f32| mandara_core::snap(v, scale);
        let sb = &cfg.side_bars;
        let click_through = cfg.bar().click_through;
        for (s, bar) in self.sides.iter().enumerate() {
            if !bar.on {
                continue;
            }
            let right = s == 1;
            let shown = bar.shown();
            let key = rearrange::side_key(s);
            let flies = self.bar_flies(key);
            if joined {
                let joined_glass = rearrange::Frame { layer: bar_layer(1.0), bar: key, flies, ..joined_glass.clone() };
                let joined_fill = joined_glass.fill(joined_fill);
                let col = side::joined_column(
                    right,
                    self.surface.0,
                    bar.metrics.height,
                    shown,
                    (y0, y1),
                    snap(bar.metrics.flare),
                    bar_on_top,
                );
                let (x, y, w, h) = col.rect;
                if w > HIDDEN_EPSILON {
                    // Overlaps the main bar by the seam on opaque fills.
                    let (y, h) = if bar_on_top {
                        (y - seam, h + seam)
                    } else {
                        (y, h + seam)
                    };
                    let (x0, x1) = (snap(x), snap(x + w));
                    let column = Bounds {
                        origin: point(px(x0), px(snap(y))),
                        size: size(px(x1 - x0), px(snap(y + h) - snap(y))),
                    };
                    joined_glass.rect(column);
                    els.push(
                        place(column)
                            .bg(joined_fill)
                            .when(!click_through, |el| el.child(self.mask.region()))
                            .into_any_element(),
                    );
                }
                for &(fx, fy, r, c) in &col.flares {
                    joined_glass.flare(snap(fx), snap(fy), r, c);
                    els.push(concave_flare(snap(fx), snap(fy), r, c, joined_fill));
                }
                continue;
            }
            if shown <= HIDDEN_EPSILON {
                continue;
            }
            // Separate: glass shapes with their own fill, rim and shadow.
            let m = &bar.metrics;
            let body = self.side_fill(cfg, s, palette);
            let fill = if clear.is_some() { gpui::transparent_black() } else { body.hsla() };
            let rim_k = sb.rim_intensity() * if crate::style::borders() { 1.0 } else { 0.0 };
            let rim_width = ranges::BAR_RIM_WIDTH.clamp(
                cfg.bar().rim_width,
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
            let mut depth = if sb.shadow {
                crate::plugins::panel_fx::elevation_scaled(
                    palette,
                    shown,
                    cfg.bar().shadow_strength,
                )
            } else {
                Vec::new()
            };
            depth.extend(rim);
            if clear.is_some() || flies {
                // The sheet of glass has its own light and shadow.
                depth.clear();
            }
            let shapes: smallvec::SmallVec<[(Bounds<Pixels>, f32); 3]> = match sb.shape {
                SideBarShape::Slab => smallvec::smallvec![(bar.backdrop.value(), m.frame_radius())],
                SideBarShape::Island => {
                    smallvec::smallvec![(bar.backdrop.value(), bar.pill_radius())]
                }
                SideBarShape::Pills => bar
                    .groups
                    .iter()
                    .map(|g| (g.value(), bar.pill_radius()))
                    .filter(|(g, _)| f32::from(g.size.width) >= 1.0)
                    .collect(),
            };
            // A frosted side bar carries its own blurred wallpaper.
            let frosted = sb.glass && frost.is_some();
            let glass = match clear {
                Some(clear) => clear(body, crate::glass::cast(sb.shadow, cfg.bar().shadow_strength)),
                None => crate::glass::Layer::Blur(self.blur.layer(cfg.bar().blur && !frosted && fill.a < OPAQUE_ALPHA)),
            };
            let glass = rearrange::Frame {
                layer: glass,
                notes: joined_glass.notes.clone(),
                bar: key,
                coat: rearrange::Coat {
                    fill: body,
                    shadow: crate::glass::cast(sb.shadow, cfg.bar().shadow_strength),
                    rim: (rim_k, rim_width),
                    blur: cfg.bar().blur && !frosted,
                },
                flies,
            };
            let fill = glass.fill(fill);
            for (shape, radius) in shapes {
                let b = self.side_rect(s, shape);
                glass.rounded(b, radius);
                let (x, y) = (f32::from(b.origin.x), f32::from(b.origin.y));
                els.push(
                    place(b)
                        .rounded(px(radius))
                        .shadow(depth.clone())
                        .when_some(frost.filter(|_| sb.glass && !flies), |el, frost| {
                            // The wallpaper, frosted, under a translucent fill.
                            el.child(
                                div()
                                    .absolute()
                                    .size_full()
                                    .rounded(px(radius))
                                    .overflow_hidden()
                                    .child(
                                        gpui::StyledImage::object_fit(
                                            gpui::img(gpui::ImageSource::Render(frost.clone())),
                                            gpui::ObjectFit::Cover,
                                        )
                                        .absolute()
                                        .left(px(-x))
                                        .top(px(-y))
                                        .w(px(out.0))
                                        .h(px(out.1)),
                                    ),
                            )
                        })
                        .child(div().absolute().size_full().rounded(px(radius)).bg(fill))
                        .when(!click_through, |el| el.child(self.mask.region()))
                        .into_any_element(),
                );
            }
        }
        els
    }

    /// Unpinned side bars: the strip on their edge that brings them out
    /// (after `reveal_delay_ms` of rest), and while out a band over them
    /// that starts the hide timer when the pointer leaves.
    pub(super) fn side_triggers(
        &self,
        cfg: &ShellConfig,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut els = Vec::new();
        let (reveal, hide) = (cfg.side_bars.reveal_delay(), cfg.side_bars.hide_delay());
        for (s, bar) in self.sides.iter().enumerate() {
            let right = s == 1;
            if !bar.on || cfg.side_bars.side(right).pinned {
                continue;
            }
            let (y, h) = bar.span;
            if bar.shown() < STRIP_BELOW && !bar.hovering {
                els.push(
                    div()
                        .id(("side-bar-reveal", s))
                        .absolute()
                        .left(px(if right {
                            self.surface.0 - EDGE_STRIP
                        } else {
                            0.0
                        }))
                        .top(px(y))
                        .w(px(EDGE_STRIP))
                        .h(px(h))
                        // Entering counts only on real motion (GPUI keeps a
                        // stale pointer position once it left the surface).
                        .on_mouse_move(cx.listener(
                            move |this, _: &gpui::MouseMoveEvent, window, cx| {
                                if window.is_window_hovered() && this.sides[s].reveal_task.is_none()
                                {
                                    this.arm_side_reveal(s, reveal, cx);
                                }
                            },
                        ))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                            if !*hovered {
                                this.sides[s].reveal_task = None;
                            }
                        }))
                        .child(self.mask.region())
                        .into_any_element(),
                );
            } else {
                // Over the bar without joining the input region (its own
                // shapes already do): leaving it starts the hide timer.
                let depth = layout::exclusive_zone(&bar.metrics);
                let x = if right { self.surface.0 - depth } else { 0.0 };
                els.push(
                    div()
                        .id(("side-bar-band", s))
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(depth))
                        .h(px(h))
                        .on_mouse_move(cx.listener(
                            move |this, _: &gpui::MouseMoveEvent, window, cx| {
                                let bar = &mut this.sides[s];
                                if window.is_window_hovered()
                                    && (!bar.hovering || bar.hide_task.is_some())
                                {
                                    bar.hovering = true;
                                    bar.hide_task = None;
                                    cx.notify();
                                }
                            },
                        ))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if !*hovered {
                                this.schedule_side_hide(s, hide, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
        }
        els
    }

    /// Brings side bar `s` out once the pointer has rested on its edge for
    /// `delay`.
    fn arm_side_reveal(&mut self, s: usize, delay: Duration, cx: &mut Context<Self>) {
        self.sides[s].reveal_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let bar = &mut this.sides[s];
                bar.reveal_task = None;
                bar.hide_task = None;
                bar.hovering = true;
                cx.notify();
            });
        }));
    }

    /// Slides side bar `s` away `delay` after the pointer left it, unless
    /// it comes back.
    fn schedule_side_hide(&mut self, s: usize, delay: Duration, cx: &mut Context<Self>) {
        self.sides[s].hide_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let bar = &mut this.sides[s];
                bar.hide_task = None;
                bar.hovering = false;
                cx.notify();
            });
        }));
    }

    /// Refreshes the extra bars from the config, keeping each bar's plugin
    /// slots when it stays. The primary bar is drawn by the existing
    /// single-bar state; every other visible bar is an extra.
    pub(super) fn sync_extras(&mut self, cfg: &ShellConfig) {
        let primary = cfg.bars.primary_id();
        let old_ids: Vec<String> = self.extras.iter().map(|e| e.id.clone()).collect();
        let mut old = std::mem::take(&mut self.extras);
        let mut extras = Vec::new();
        for (id, bar) in cfg.bars_on_output(&self.monitor) {
            if Some(id) == primary {
                continue;
            }
            let mut extra = match old.iter().position(|e| e.id == id) {
                Some(p) => old.remove(p),
                None => ExtraBar::new(id, bar.clone()),
            };
            // Only copy when the bar actually changed (this runs per frame).
            if extra.bar != *bar {
                extra.bar = bar.clone();
            }
            extra.on = true;
            extras.push(extra);
        }
        // An open panel keeps its source bar when the bars reorder.
        self.origin = remap_extra_zone(self.origin, &old_ids, &extras);
        self.panel_slot = remap_extra_zone(self.panel_slot, &old_ids, &extras);
        self.extras = extras;
    }

    /// Instantiates the extra bars' plugins (only when their placement or
    /// the plugin build changed).
    pub(super) fn ensure_extra_slots(
        &mut self,
        cfg: &ShellConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.extras.is_empty() {
            return;
        }
        let generation = cx.global::<PluginRegistry>().generation;
        let registry_ids: Vec<(String, bool)> = {
            let registry = cx.global::<PluginRegistry>();
            registry
                .placeable()
                .map(|m| (m.id.clone(), registry.is_enabled(&m.id, &cfg.plugins)))
                .collect()
        };
        let enabled = |id: &str| registry_ids.iter().any(|(i, e)| i == id && *e);
        let base_cx = PanelCx::for_monitor(&self.monitor);
        for extra in &mut self.extras {
            let vertical = extra.bar.position.is_vertical();
            let wanted: [Vec<String>; 3] = [&extra.bar.left, &extra.bar.center, &extra.bar.right]
                .map(|ids| extra.bar.shown(ids).filter(|id| enabled(id)).cloned().collect());
            let same = (0..3).all(|g| {
                extra.zones[g].len() == wanted[g].len()
                    && extra.zones[g]
                        .iter()
                        .zip(&wanted[g])
                        .all(|(slot, id)| slot.id == *id)
            }) && extra
                .zones
                .iter()
                .flatten()
                .all(|s| s.generation == generation && s.vertical == vertical);
            if same {
                // Keep the live plugins; still push a scale-only edit.
                Self::refresh_looks(extra.zones.iter_mut().flatten(), &extra.bar, cx);
                continue;
            }
            let mut pool: Vec<Slot> = extra.zones.iter_mut().flat_map(std::mem::take).collect();
            for (g, ids) in wanted.iter().enumerate() {
                extra.zones[g] = ids
                    .iter()
                    .filter_map(|id| Self::slot_for(id, vertical, extra.bar.item_icon_scale(id), &mut pool, &base_cx, window, cx))
                    .collect();
            }
            Self::refresh_looks(extra.zones.iter_mut().flatten(), &extra.bar, cx);
        }
    }

    /// Lays out the extra bars: their stack depth on each edge, their
    /// per-edge span and their resting geometry.
    /// `dock`: the length of a dock between a bar's pills, and which extra
    /// bar that is (`None`: the main one).
    pub(super) fn update_extras(&mut self, cfg: &ShellConfig, dock: Option<(Option<usize>, f32)>) {
        let dock_on = |extra: usize| dock.filter(|(bar, _)| *bar == Some(extra)).map(|(_, dock)| dock);
        let scale = crate::style::radius_scale();
        let depth = |m: &Metrics, bar: &mandara_config::BarConfig| {
            layout::exclusive_zone(m) + bar.window_gap()
        };
        let edge = |p: mandara_config::BarPosition| match p {
            mandara_config::BarPosition::Top => 0,
            mandara_config::BarPosition::Bottom => 1,
            mandara_config::BarPosition::Left => 2,
            mandara_config::BarPosition::Right => 3,
        };
        let main_on = cfg.bar_on_output(&self.monitor)
            && crate::bar::autohide::reserves(cfg.bar());
        let main_edge = edge(cfg.bar().position);
        if self.extras.is_empty() {
            // Still reserve the primary band so side bars don't extend into it.
            let mut total = [0.0f32; 4];
            if main_on {
                total[main_edge] += depth(&self.metrics, cfg.bar());
            }
            self.main_panel_clear = 0.0;
            if self.metrics.vertical {
                self.main_along = (self.surface.1 - total[0] - total[1]).max(0.0);
                self.main_along_offset = total[0];
            } else {
                self.main_along = self.surface.1;
                self.main_along_offset = 0.0;
            }
            self.stack_top = total[0];
            self.stack_bottom = total[1];
            return;
        }
        let mut total = [0.0f32; 4];
        if main_on {
            total[main_edge] += depth(&self.metrics, cfg.bar());
        }
        // (With the rows of a horizontal one's pills: they make its depth.)
        let surface_w = self.surface.0;
        let metrics: smallvec::SmallVec<[Metrics; 2]> = self
            .extras
            .iter()
            .enumerate()
            .map(|(index, extra)| {
                let mut m = Metrics::of_bar(cfg, &extra.bar, false, scale);
                if m.supports_two_row_pills() {
                    m.zone_rows = extra.fit(&m, surface_w, dock_on(index)).0;
                }
                m
            })
            .collect();
        for (extra, m) in self.extras.iter().zip(&metrics) {
            if crate::bar::autohide::reserves(&extra.bar) {
                total[edge(extra.bar.position)] += depth(m, &extra.bar);
            }
        }
        self.main_panel_clear = if main_on {
            (total[main_edge] - depth(&self.metrics, cfg.bar())).max(0.0)
        } else {
            0.0
        };
        let mut used = [0.0f32; 4];
        if main_on {
            used[main_edge] = depth(&self.metrics, cfg.bar());
        }
        // Extra bars auto-hide on their own `[auto_hide]`; the primary bar's
        // observer already tracks this output's coverage, so copy it.
        let (covered, fullscreen) = self.autohide.coverage();
        let keep_open = if self.panel_visible {
            self.panel_slot
                .and_then(|(z, _)| match zone_kind(z, self.extras.len()) {
                    Some(Zone::Extra(e, _)) => Some(e),
                    _ => None,
                })
        } else {
            None
        };
        let primary_peek = self.autohide.peek_until();
        let in_flight = self.flight.is_some();
        for (index, (extra, m)) in self.extras.iter_mut().zip(metrics).enumerate() {
            let e = edge(extra.bar.position);
            let rows_before = extra.metrics.zone_rows;
            extra.metrics = m;
            extra.autohide.sync_coverage(covered, fullscreen);
            // Share the primary's workspace-switch deadline with extras that
            // opted in (the primary observer arms it when any bar wants it).
            if crate::bar::autohide::AutoHide::wants_workspace_peek(&extra.bar)
                && let Some(until) = primary_peek
            {
                extra.autohide.set_peek_until(until);
            }
            extra.autohide
                .update_extra(cfg, &extra.bar, keep_open == Some(index) || in_flight);
            extra.offset = used[e];
            if crate::bar::autohide::reserves(&extra.bar) {
                used[e] += depth(&m, &extra.bar);
            }
            let vertical = m.position.is_vertical();
            extra.along = if vertical {
                (self.surface.1 - total[0] - total[1]).max(0.0)
            } else {
                self.surface.0
            };
            extra.along_offset = if vertical { total[0] } else { 0.0 };
            extra.panel_clear = (total[e] - (extra.offset + depth(&m, &extra.bar))).max(0.0);
            // Fit the groups (the primary's `fit_zones` for this bar).
            let (lengths, capsules) = extra.items(&m);
            if m.notch() {
                // The notch grows to hold its items: a copy, not the config.
                extra.metrics.notch_fit = layout::notch_fit_for(
                    &m,
                    [&lengths[0], &lengths[1], &lengths[2]],
                    [&capsules[0], &capsules[1], &capsules[2]],
                );
            }
            // (Its rows are settled: fitting it again leaves them.)
            let (rows, fits) = layout::fit_zones(&extra.metrics, extra.along, &lengths, &capsules, dock_on(index), rows_before);
            extra.metrics.zone_rows = rows;
            let m = &extra.metrics;
            let mut widths = [0.0f32; 3];
            for (g, fit) in fits.into_iter().enumerate() {
                let mut kept: layout::PerItem<f32> = smallvec::SmallVec::new();
                for ((slot, lim), len) in extra.zones[g].iter().zip(fit).zip(&lengths[g]) {
                    slot.limit.set(lim);
                    kept.push(lim.map_or(0.0, |l| len.min(l)));
                }
                widths[g] = if g == 0 && rows[g] < 2 {
                    layout::start_zone_width_for(&kept, &capsules[g], m)
                } else {
                    layout::zone_width_for_rows(&kept, &capsules[g], m, rows[g])
                };
            }
            extra.geometry = layout::compute(m, extra.along, widths);
        }
        // A vertical primary bar lays its chips out between the extra bars
        // stacked above and below it.
        if self.metrics.vertical {
            self.main_along = (self.surface.1 - total[0] - total[1]).max(0.0);
            self.main_along_offset = total[0];
        } else {
            self.main_along = self.surface.1;
            self.main_along_offset = 0.0;
        }
        self.stack_top = total[0];
        self.stack_bottom = total[1];
    }

    /// A bar-space rect of extra bar `e` on the screen, at its place in the
    /// edge's stack.
    pub(super) fn extra_rect(&self, e: &ExtraBar, r: Bounds<Pixels>) -> Bounds<Pixels> {
        let b = layout::orient(e.metrics.position, r, self.surface);
        let (dx, dy) = match e.metrics.position {
            mandara_config::BarPosition::Top => (0.0, e.offset),
            mandara_config::BarPosition::Bottom => (0.0, -e.offset),
            mandara_config::BarPosition::Left => (e.offset, e.along_offset),
            mandara_config::BarPosition::Right => (-e.offset, e.along_offset),
        };
        let b = Bounds {
            origin: point(b.origin.x + px(dx), b.origin.y + px(dy)),
            size: b.size,
        };
        // This bar's own auto-hide (and the global `bar hide`) slides it off
        // its edge, from where it sits in the stack.
        let (sx, sy) = e.autohide.travel(
            e.metrics.position,
            layout::exclusive_zone(&e.metrics) + e.bar.window_gap() + e.offset,
        );
        Bounds {
            origin: point(b.origin.x + px(sx), b.origin.y + px(sy)),
            size: b.size,
        }
    }

    /// Chip rects of every visible slot in extra bar `e`, group `g`.
    pub(super) fn extra_slot_rects(&self, e: usize, g: usize) -> SlotRects {
        let Some(bar) = self.extras.get(e) else {
            return SlotRects::new();
        };
        let m = &bar.metrics;
        let gb = bar.geometry.pills[g];
        if m.zone_rows[g] >= 2 {
            let (lengths, capsules) = bar.items(m);
            let extents: layout::PerItem<f32> =
                bar.zones[g].iter().zip(&lengths[g]).map(|(s, w)| s.limit.get().map_or(0.0, |l| w.min(l))).collect();
            // (Bar space: a bottom bar's rows are mirrored with it.)
            let flipped = m.position == mandara_config::BarPosition::Bottom;
            return layout::two_row_slots(m, g, &gb, &extents, &capsules[g], flipped)
                .into_iter()
                .map(|r| r.map(|r| self.extra_rect(bar, r)))
                .collect();
        }
        let (y, h) = if m.attached() {
            (f32::from(gb.origin.y), f32::from(gb.size.height))
        } else {
            (
                f32::from(gb.origin.y) + m.pill_inset(),
                f32::from(gb.size.height) - m.pill_inset() * 2.0,
            )
        };
        let mut x = if m.attached() { 0.0 } else { m.pill_inset() };
        let mut out = SlotRects::with_capacity(bar.zones[g].len());
        for slot in &bar.zones[g] {
            let w = slot.limit.get().map_or(0.0, |l| {
                content_length(slot, m.vertical, m.height - m.chip_inset() * 2.0).min(l)
            });
            if w < 1.0 {
                out.push(None);
                continue;
            }
            let chip_w = m.chip_length_for(
                w,
                m.capsule_min > 0.0 && slot.capsule,
            );
            let r = m.slot_rect(&gb, x, y, chip_w, h);
            x += chip_w + m.chip_gap;
            out.push(Some(self.extra_rect(bar, r)));
        }
        out
    }

    /// How extra bar `e`'s chips are drawn.
    pub(super) fn extra_look(
        &self,
        e: usize,
        cfg: &ShellConfig,
        palette: &MandaraPalette,
    ) -> ZoneLook {
        let bar = &self.extras[e];
        let b = &bar.bar;
        let m = bar.metrics;
        let fill = extra_bar_fill(b, palette);
        let (capsule_fill, capsule_edge) = capsule_colors(b, palette);
        ZoneLook {
            m,
            pill_radius: f32::from(bar.geometry.pill_radius),
            room: m.height - m.chip_inset() * 2.0,
            group_capsule: b.capsules
                && m.attached()
                && !b.item_capsules
                && !bar
                    .zones
                    .iter()
                    .flatten()
                    .any(|slot| slot.capsule),
            item_capsules: b.item_capsules,
            fill_strength: b.capsule_strength(),
            fill: capsule_fill,
            edge: if crate::style::ink_outline() > 0.0 {
                Some(crate::plugins::panel_fx::ink(palette))
            } else {
                b.capsule_outline.then_some(capsule_edge)
            },
            accent: palette.primary,
            hover: palette.on_surface.with_alpha(if b.hover_highlight {
                HOVER_CHIP_TINT_ALPHA
            } else {
                0.0
            }),
            separator: b.separator,
            items: crate::bar::items::ItemLook {
                item: b.item_shape,
                icon: b.icon_shape,
                radius: m.radius,
                vertical: m.vertical,
            },
            icon_fill: crate::bar::items::icon_color(b.icon_fill, capsule_fill, palette),
            under: fill,
            text_px: bar_text_px_for(cfg, b),
            weight: bar_weight_for(cfg, b),
        }
    }
}

/// A bar's glass fill: the frame colour tinted toward the accent, at the
/// bar's own opacity.
pub(super) fn extra_bar_fill(bar: &mandara_config::BarConfig, palette: &MandaraPalette) -> Color {
    let base = frame_color(palette);
    let tinted = if bar.tint > 0.0 {
        base.mix(palette.primary, ranges::BAR_TINT.clamp(bar.tint, 0.0))
    } else {
        base
    };
    tinted.with_alpha(base.alpha() * ranges::OPACITY.clamp(bar.opacity, 1.0))
}

/// A slot's content length along its bar; 0 (hidden) for content wider
/// than the room across a side bar (plugins without a compact column
/// form).
pub(super) fn content_length(slot: &Slot, vertical: bool, cross_room: f32) -> f32 {
    if vertical && slot.measured_cross.get() > cross_room + MEASURE_EPSILON_PX {
        return 0.0;
    }
    slot.measured.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_cover_the_main_bar_side_bars_and_extras() {
        assert_eq!(zone_kind(0, 0), Some(Zone::Main(0)));
        assert_eq!(zone_kind(MAIN_ZONES - 1, 0), Some(Zone::Main(2)));
        assert_eq!(zone_kind(MAIN_ZONES, 0), Some(Zone::Side(0, 0)));
        assert_eq!(zone_kind(ZONES - 1, 0), Some(Zone::Side(1, 2)));
        assert_eq!(zone_kind(ZONES, 0), None);
        for s in 0..2 {
            for g in 0..GROUPS {
                assert_eq!(
                    zone_kind(MAIN_ZONES + s * GROUPS + g, 0),
                    Some(Zone::Side(s, g))
                );
            }
        }
        for e in 0..3 {
            for g in 0..GROUPS {
                assert_eq!(
                    zone_kind(ZONES + e * GROUPS + g, 3),
                    Some(Zone::Extra(e, g))
                );
            }
        }
        assert_eq!(zone_kind(ZONES + 3 * GROUPS, 3), None);
        // Panel slot addresses stay clear of the menu / detached ones.
        assert!(ZONES + 3 * GROUPS < DETACHED_SLOT.0 && ZONES + 3 * GROUPS < MENU_SLOT.0);
    }
}
