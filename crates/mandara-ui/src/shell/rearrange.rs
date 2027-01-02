//! The bars' way from one arrangement to the next: another edge, another
//! style, a look or preset, an item moved. What was on screen in the last
//! frame sets out from there, along the paths [`crate::bar::flight`] works
//! out, to where the new arrangement has it.
//!
//! Every output is one surface, so the live items travel themselves: no
//! pictures are taken. An item that turns (a row in a top bar, a column in a
//! side bar) is built anew for its new bar; the old one goes along until the
//! new one has taken over. At rest this costs two short lists, written over
//! in place every frame; the rest exists only while something moves.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Arc, Weak};

use gpui::{AnyElement, Hsla};
use mandara_config::side_bars::SideBarShape;
use smallvec::SmallVec;

use super::*;
use crate::bar::flight::{Bar, Fate, Item, Pill, Plan, Plate, Scene, ramp};
use crate::bar::items::Placed;
use crate::glass::Layer;

/// The style of a bar that is leaving: no bar is the same again.
const LEAVING: u8 = u8::MAX;
/// New items are given this many frames to say how long they are.
const MOST_WAIT: u32 = 3;
/// The zones an arrangement caught in the air stands in, one per plate.
const IN_THE_AIR: usize = 1 << 16;
/// A bar leaves in the first part of the way, and the next one is there
/// before its items are.
const LEAVES: (f32, f32) = (0.0, 0.45);
const ARRIVES: (f32, f32) = (0.3, 0.85);
/// A pill several plates share with others fades where they take off and
/// land.
const PILL_LEAVES: (f32, f32) = (0.0, 0.3);
const PILL_ARRIVES: (f32, f32) = (0.7, 1.0);
/// How visible an item's old and new self are, `k` along their way. One that
/// turns hands over halfway, folded up: the old self is gone before the new
/// one shows. Selves of one size pass into each other.
fn selves(k: f32, turns: bool) -> (f32, f32) {
    if turns { (1.0 - ramp(0.26, 0.48, k), ramp(0.48, 0.7, k)) } else { (1.0 - ramp(0.5, 0.7, k), ramp(0.3, 0.5, k)) }
}
/// Fills fainter than this are not worth a blur behind them.
const BLUR_FROM: f32 = 0.5;

/// What a bar's shape is made of.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Coat {
    pub fill: Color,
    /// Its shadow's strength (0: none), and its rim's with its width.
    pub shadow: f32,
    pub rim: (f32, f32),
    pub blur: bool,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum Outline {
    Rect(Bounds<Pixels>),
    Flare(f32, f32, f32, FlareCenter),
    Rounded(Bounds<Pixels>, f32),
    Drawer(Edge, (f32, f32, f32, f32), DrawerEnd, DrawerEnd),
}

/// One shape of a bar as it was drawn.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Drawn {
    bar: u32,
    outline: Outline,
    coat: Coat,
    alpha: f32,
}

/// Where a bar's shapes are registered while it is drawn: as
/// [`Layer`] does, and noted for a bar that changes next. A bar that is on
/// its way is only noted: [`ShellView::flight_shapes`] draws it.
#[derive(Clone)]
pub(super) struct Frame {
    pub layer: Layer,
    pub notes: Rc<RefCell<Vec<Drawn>>>,
    pub bar: u32,
    pub coat: Coat,
    pub flies: bool,
}

impl Frame {
    fn note(&self, outline: Outline, alpha: f32) {
        self.notes.borrow_mut().push(Drawn { bar: self.bar, outline, coat: self.coat, alpha });
    }

    /// The colour to draw a shape of it in: none while it flies.
    pub fn fill(&self, fill: Hsla) -> Hsla {
        if self.flies { gpui::transparent_black() } else { fill }
    }

    pub fn rect(&self, b: Bounds<Pixels>) {
        self.note(Outline::Rect(b), 1.0);
        if !self.flies {
            self.layer.rect(b);
        }
    }

    pub fn flare(&self, x: f32, y: f32, r: f32, center: FlareCenter) {
        self.note(Outline::Flare(x, y, r, center), 1.0);
        if !self.flies {
            self.layer.flare(x, y, r, center);
        }
    }

    pub fn rounded(&self, b: Bounds<Pixels>, radius: f32) {
        self.note(Outline::Rounded(b, radius), 1.0);
        if !self.flies {
            self.layer.rounded(b, Corners::all(px(radius)));
        }
    }

    /// A shape that is fading: `layer` is registered only where it counts.
    pub fn fading(&self, b: Bounds<Pixels>, radius: f32, alpha: f32, layer: Option<Layer>) {
        self.note(Outline::Rounded(b, radius), alpha);
        if let Some(layer) = layer.filter(|_| !self.flies) {
            layer.rounded(b, Corners::all(px(radius)));
        }
    }

    pub fn drawer(&self, edge: Edge, rect: (f32, f32, f32, f32), start: DrawerEnd, end: DrawerEnd, scale: f32) {
        self.note(Outline::Drawer(edge, rect, start, end), 1.0);
        if !self.flies {
            self.layer.drawer(edge, rect, start, end, scale);
        }
    }
}

/// An item as it was drawn.
#[derive(Clone)]
pub(super) struct Chip {
    pub at: (usize, usize),
    pub rect: Bounds<Pixels>,
    /// Its content's box, and how that is set.
    pub content: Bounds<Pixels>,
    pub clamped: bool,
    pub text_px: f32,
    pub weight: gpui::FontWeight,
    pub under: Hsla,
    pub tile: Option<(Placed, Color, Option<Color>)>,
    /// How visible its content and its capsule were.
    pub shown: f32,
    pub tile_shown: f32,
}

impl Chip {
    /// As it is seen at `spot`.
    fn moved(&self, spot: &Spot) -> Self {
        Self {
            rect: spot.rect,
            content: along_with(self.content, &self.rect, &spot.rect),
            tile: self.tile.map(|(placed, color, edge)| (carried(placed, &self.rect, spot), color, edge)),
            shown: spot.content,
            tile_shown: spot.tile,
            ..*self
        }
    }

    /// Where it is while nothing has set out yet.
    fn spot(&self) -> Spot {
        Spot { rect: self.rect, content: self.shown, tile: self.tile_shown, clip: false, lift: 0.0 }
    }
}

/// How deep a frame round the screen is at its left, top, right and bottom:
/// each side comes in from its own edge. All `None` for a bar that is at one
/// edge only.
fn frame_sides(shapes: &[Drawn], bar: u32, (w, h): (f32, f32)) -> [Option<f32>; 4] {
    const FLUSH_PX: f32 = 1.0;
    let mut sides = [None; 4];
    for drawn in shapes.iter().filter(|d| d.bar == bar) {
        let Outline::Rect(b) = drawn.outline else { continue };
        let (x, y) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
        let side = match bw > bh {
            true if y <= FLUSH_PX => 1,
            true if y + bh >= h - FLUSH_PX => 3,
            false if x <= FLUSH_PX => 0,
            false if x + bw >= w - FLUSH_PX => 2,
            _ => continue,
        };
        sides[side] = Some(bw.min(bh));
    }
    if sides.iter().flatten().count() > 1 { sides } else { [None; 4] }
}

/// Which way, and how far, a shape of such a frame is off the screen.
fn frame_way(outline: &Outline, sides: &[Option<f32>; 4], (w, h): (f32, f32)) -> (f32, f32) {
    let across = |v: f32, all: f32, near: usize, far: usize| match v < all / 2.0 {
        true => -sides[near].unwrap_or(0.0),
        false => sides[far].unwrap_or(0.0),
    };
    match *outline {
        Outline::Rect(b) => {
            let middle = middle(&b);
            if b.size.width > b.size.height {
                (0.0, across(f32::from(middle.y), h, 1, 3))
            } else {
                (across(f32::from(middle.x), w, 0, 2), 0.0)
            }
        }
        // (A rounded corner goes with both its sides.)
        Outline::Flare(x, y, ..) => (across(x, w, 0, 2), across(y, h, 1, 3)),
        Outline::Rounded(..) | Outline::Drawer(..) => (0.0, 0.0),
    }
}

/// The capsule a whole zone sits on, as it was drawn.
#[derive(Copy, Clone)]
pub(super) struct Ground {
    pub rect: Bounds<Pixels>,
    pub radius: f32,
    pub fill: Color,
    pub edge: Option<Color>,
    /// How visible it was.
    pub shown: f32,
}

impl Ground {
    /// `left`: how much of it is still to be seen.
    pub fn draw(&self, left: f32) -> gpui::Div {
        place(self.rect)
            .rounded(px(self.radius))
            .opacity(self.shown * left)
            .bg(self.fill.hsla())
            .when_some(self.edge, |el, edge| el.border(px(super::item_edge_px())).border_color(edge.hsla()))
    }
}

/// An item of the old arrangement, still there until it has arrived.
struct Ghost {
    host: Option<Entity<ChipHost>>,
    chip: Chip,
}

/// A change of arrangement under way.
pub(super) struct Rearrangement {
    old: Scene,
    /// One for each item of `old`.
    ghosts: Vec<Ghost>,
    shapes: Vec<Drawn>,
    grounds: Vec<Ground>,
    new: Scene,
    /// Worked out as soon as the new items are measured.
    plan: Option<Plan>,
    waited: u32,
}

/// Where an item is drawn while it is on its way.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Spot {
    pub rect: Bounds<Pixels>,
    /// How visible its content and its own capsule are.
    pub content: f32,
    pub tile: f32,
    /// It changes its size on the way: what has no room yet is cut off.
    pub clip: bool,
    /// How much it is in the air (0 – 1).
    pub lift: f32,
}

/// A way on which an item grows or shrinks by more than this cuts it, px.
const SAME_SIZE_PX: f32 = 2.0;

fn resizes(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    f32::from(a.size.width - b.size.width).abs() > SAME_SIZE_PX || f32::from(a.size.height - b.size.height).abs() > SAME_SIZE_PX
}

fn middle(r: &Bounds<Pixels>) -> gpui::Point<Pixels> {
    point(r.origin.x + r.size.width * 0.5, r.origin.y + r.size.height * 0.5)
}

/// `b` moved along with an item that rests at `rest` and is now at `now`.
pub(super) fn along_with(b: Bounds<Pixels>, rest: &Bounds<Pixels>, now: &Bounds<Pixels>) -> Bounds<Pixels> {
    let (from, to) = (middle(rest), middle(now));
    Bounds { origin: point(b.origin.x + to.x - from.x, b.origin.y + to.y - from.y), size: b.size }
}

/// A capsule in the air is round all over, whatever its neighbours on the
/// bar make of it: at most this, px.
const IN_AIR_RADIUS_PX: f32 = 16.0;

/// The capsule of an item that rests at `rest`, where the item is now: a
/// badge stays one, and a capsule is as long as its item.
pub(super) fn carried(placed: Placed, rest: &Bounds<Pixels>, spot: &Spot) -> Placed {
    let (a, b) = (rest.size, spot.rect.size);
    let bounds = if placed.icon {
        crate::bar::items::centred_square(spot.rect, f32::from(b.width.min(b.height).min(placed.bounds.size.width)))
    } else {
        let over = (a.width - placed.bounds.size.width, a.height - placed.bounds.size.height);
        let size = size((b.width - over.0).max(px(0.0)), (b.height - over.1).max(px(0.0)));
        let middle = middle(&spot.rect);
        Bounds { origin: point(middle.x - size.width * 0.5, middle.y - size.height * 0.5), size }
    };
    lifted(Placed { bounds, ..placed }, spot.lift)
}

/// `placed` as it is that far up.
fn lifted(placed: Placed, lift: f32) -> Placed {
    if lift <= 0.0 {
        return placed;
    }
    let crate::bar::items::Tile::Rounded(corners) = placed.tile else { return placed };
    let round = placed.bounds.size.width.min(placed.bounds.size.height).min(px(IN_AIR_RADIUS_PX * 2.0)) * 0.5;
    let k = lift.clamp(0.0, 1.0);
    let corner = |c: Pixels| c + (round - c) * k;
    let corners = Corners {
        top_left: corner(corners.top_left),
        top_right: corner(corners.top_right),
        bottom_left: corner(corners.bottom_left),
        bottom_right: corner(corners.bottom_right),
    };
    Placed { tile: crate::bar::items::Tile::Rounded(corners), ..placed }
}

/// An item's content at `b`, cut off at `clip`.
pub(super) fn clipped(b: Bounds<Pixels>, clip: Option<Bounds<Pixels>>, content: impl FnOnce(gpui::Div) -> gpui::Div) -> AnyElement {
    match clip {
        None => content(place(b)).into_any_element(),
        Some(clip) => place(clip)
            .overflow_hidden()
            .child(content(place(Bounds { origin: b.origin - clip.origin, size: b.size })))
            .into_any_element(),
    }
}

/// A bar's key: its id, which it keeps on every edge.
pub(super) fn key_of(id: &str) -> u32 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish() as u32
}

/// The side bars' keys.
pub(super) fn side_key(s: usize) -> u32 {
    key_of(if s == 0 { "side-bar:left" } else { "side-bar:right" })
}

/// Everything that says which item is where, for one output: equal while
/// only sizes and colours change.
fn arrangement(cfg: &ShellConfig, output: &str) -> u64 {
    let mut h = DefaultHasher::new();
    let list = |h: &mut DefaultHasher, ids: &mut dyn Iterator<Item = &String>| {
        ids.for_each(|id| id.hash(h));
        u8::MAX.hash(h);
    };
    cfg.bars.primary_id().hash(&mut h);
    for (id, bar) in cfg.bars_on_output(output) {
        id.hash(&mut h);
        (bar.position as u8, bar.effective_layout() as u8, bar.floating_frame).hash(&mut h);
        for zone in [&bar.left, &bar.center, &bar.right] {
            list(&mut h, &mut bar.shown(zone));
        }
    }
    for right in [false, true] {
        if cfg.side_bar_on_output(right, output) {
            let side = cfg.side_bars.side(right);
            (right, cfg.side_bars.shape as u8, cfg.side_bars_join_on(output)).hash(&mut h);
            for zone in side.zones() {
                list(&mut h, &mut side.shown(zone));
            }
        }
    }
    for ids in [&cfg.plugins.disabled, &cfg.plugins.enabled, &cfg.plugins.removed] {
        list(&mut h, &mut ids.iter());
    }
    h.finish()
}

/// The configuration an arrangement was last read from, and what it was.
pub(super) type Arranged = (Weak<ShellConfig>, u64);

fn outward(position: BarPosition) -> (f32, f32) {
    match position {
        BarPosition::Top => (0.0, -1.0),
        BarPosition::Bottom => (0.0, 1.0),
        BarPosition::Left => (-1.0, 0.0),
        BarPosition::Right => (1.0, 0.0),
    }
}

fn bar_of(key: u32, m: &Metrics, offset: f32) -> Bar {
    let style = m.layout as u8 * 8 + u8::from(m.floating_frame) * 2 + u8::from(m.notch());
    Bar { key, vertical: m.vertical, outward: outward(m.position), style, depth: layout::exclusive_zone(m) + offset + m.flare }
}

impl ShellView {
    /// Before the new configuration is laid out: if it arranges the bars
    /// differently, what is on screen now is where everything sets out from.
    pub(super) fn notice_rearrangement(&mut self, cfg: &Arc<ShellConfig>) {
        if self.arranged.as_ref().is_some_and(|(seen, _)| std::ptr::eq(seen.as_ptr(), Arc::as_ptr(cfg))) {
            return;
        }
        let now = arrangement(cfg, &self.monitor);
        let before = self.arranged.replace((Arc::downgrade(cfg), now));
        if before.is_none_or(|(_, before)| before == now) {
            return;
        }
        let still = mandara_core::spring::motion_profile().reduce
            || cfg.motion.reduced(mandara_core::spring::system_reduced_motion())
            || mandara_config::motion::surface_speed(cfg.motion.surfaces.bar) == 0.0;
        // (Without a main bar here there is none to be away.)
        let away = (cfg.bar_on_output(&self.monitor) && self.autohide.is_hidden()) || self.extras.iter().any(|e| e.on && e.autohide.is_hidden());
        if still || away || self.chips.is_empty() {
            self.flight = None;
            return;
        }
        // Changed again before anything set out: it all still stands where it
        // did, and sets out for the newest arrangement.
        if let Some(mut flight) = self.flight.take_if(|f| f.plan.is_none()) {
            (flight.new, flight.waited) = (Scene::default(), 0);
            self.flight = Some(flight);
            self.applied = None;
            return;
        }
        let mut old = Scene { radius: self.metrics.radius, ..Scene::default() };
        self.scene_bars(&mut old);
        let flying = self.flight.take();
        let in_air = flying.as_ref().and_then(|f| f.plan.as_ref().map(|plan| (f, plan)));
        match in_air {
            // Turned round on the way: from the plates as they are.
            Some((_, plan)) => old.pills.extend(
                plan.legs.iter().enumerate().map(|(i, leg)| Pill { zone: IN_THE_AIR + i, plate: leg.plate() }),
            ),
            None => self.scene_pills(&mut old),
        }
        let mut ghosts = Vec::with_capacity(self.chips.len());
        for mut chip in std::mem::take(&mut self.chips) {
            let (z, i) = chip.at;
            let Some(slot) = self.zone(z).and_then(|zone| zone.get(i)) else { continue };
            let Some(bar) = self.bar_index(&old, z) else { continue };
            let mut host = slot.host.clone();
            let (mut at, mut speed) = (chip.at, (0.0, 0.0));
            if let Some((f, plan)) = in_air
                && let Some(n) = f.new.items.iter().position(|item| item.at == chip.at)
                && let Some((l, rider)) = plan.legs.iter().enumerate().find_map(|(l, leg)| Some((l, leg.riders.iter().find(|r| r.new == Some(n))?)))
            {
                (at, speed) = ((IN_THE_AIR + l, i), plan.legs[l].speed());
                // Its old self goes on while that is the one to be seen.
                if let Some(o) = rider.old
                    && f.ghosts[o].host != host
                    && let Some(spot) = self.old_spot(f, o).filter(|spot| spot.content > chip.shown)
                {
                    (host, chip) = (f.ghosts[o].host.clone(), f.ghosts[o].chip.moved(&spot));
                }
            }
            old.items.push(Item { id: slot.id.clone().into(), at, rect: chip.rect, bar });
            old.speeds.push(speed);
            ghosts.push(Ghost { host, chip });
        }
        // What was leaving is there still: it goes on, or comes back.
        if let Some((f, plan)) = in_air {
            for (l, leg) in plan.legs.iter().enumerate().filter(|(_, leg)| leg.fate == Fate::Leaves) {
                let Some(o) = leg.riders.first().and_then(|r| r.old) else { continue };
                let Some(spot) = self.old_spot(f, o).filter(|spot| spot.content > HIDDEN_EPSILON) else { continue };
                let (item, was) = (&f.old.items[o], &f.old.bars[f.old.items[o].bar]);
                let bar = old.bars.iter().position(|b| b.key == was.key).unwrap_or_else(|| {
                    old.bars.push(Bar { style: LEAVING, ..was.clone() });
                    old.bars.len() - 1
                });
                let chip = f.ghosts[o].chip.moved(&spot);
                old.items.push(Item { id: item.id.clone(), at: (IN_THE_AIR + l, o), rect: chip.rect, bar });
                old.speeds.push(leg.speed());
                ghosts.push(Ghost { host: f.ghosts[o].host.clone(), chip });
            }
        }
        // (The list of shapes is written over in this frame.)
        let shapes = self.shapes.borrow().clone();
        let mut grounds = std::mem::take(&mut self.grounds);
        // (And those that were going go on.)
        if let Some(f) = &self.flight {
            let left = f.grounds_left();
            grounds.extend(f.grounds.iter().map(|ground| Ground { shown: ground.shown * left, ..*ground }).filter(|ground| ground.shown > HIDDEN_EPSILON));
        }
        self.flight = Some(Box::new(Rearrangement { old, ghosts, shapes, grounds, new: Scene::default(), plan: None, waited: 0 }));
        self.applied = None;
    }

    /// The main bar's key.
    pub(super) fn main_key(&self, cfg: &ShellConfig) -> u32 {
        cfg.bars.primary_id().map_or(0, key_of)
    }

    fn scene_bars(&self, scene: &mut Scene) {
        scene.bars.push(bar_of(self.main_bar, &self.metrics, 0.0));
        for (s, side) in self.sides.iter().enumerate().filter(|(_, side)| side.on) {
            let style = self.side_shape as u8 * 2 + u8::from(self.sides_joined);
            scene.bars.push(Bar { style, ..bar_of(side_key(s), &side.metrics, 0.0) });
        }
        scene.bars.extend(self.extras.iter().filter(|e| e.on).map(|e| bar_of(key_of(&e.id), &e.metrics, e.offset)));
    }

    /// Which of the scene's bars zone `z` is on.
    fn bar_index(&self, scene: &Scene, z: usize) -> Option<usize> {
        let key = match zone_kind(z, self.extras.len())? {
            Zone::Main(_) => return Some(0),
            Zone::Side(s, _) => side_key(s),
            Zone::Extra(e, _) => key_of(&self.extras.get(e)?.id),
        };
        scene.bars.iter().position(|b| b.key == key)
    }

    fn scene_pills(&self, scene: &mut Scene) {
        let mut pill = |zone: usize, rect: Bounds<Pixels>, radius: f32| {
            if f32::from(rect.size.width) >= 1.0 {
                scene.pills.push(Pill { zone, plate: Plate { rect, radius, alpha: 1.0 } });
            }
        };
        if !self.metrics.attached() {
            let apart = self.pill_alpha.target() > 0.5;
            for (z, group) in self.groups.iter().enumerate() {
                let rect = if apart { group.value() } else { self.backdrop.value() };
                // (As it is drawn: an auto-hidden bar may be on its way out.)
                pill(z, Bounds { origin: point(rect.origin.x, rect.origin.y + px(self.bar_shift)), ..rect }, f32::from(self.pill_radius.value()));
            }
        }
        if !self.sides_joined && self.side_shape != SideBarShape::Slab {
            for s in (0..2).filter(|s| self.sides[*s].on) {
                for g in 0..3 {
                    let (rect, radius) = self.side_pill(s, g, self.side_shape == SideBarShape::Island);
                    pill(MAIN_ZONES + s * 3 + g, rect, radius);
                }
            }
        }
        for (e, extra) in self.extras.iter().enumerate().filter(|(_, e)| e.on && !e.metrics.attached()) {
            for g in 0..3 {
                let shape = if extra.geometry.separate_pills { extra.geometry.pills[g] } else { extra.geometry.backdrop };
                pill(side_bars::ZONES + e * 3 + g, self.extra_rect(extra, shape), f32::from(extra.geometry.pill_radius));
            }
        }
    }

    /// Where the items of `scene` rest now. Ones that have no room (or
    /// nothing to show) stay where they were.
    fn scene_rects(&self, scene: &mut Scene) {
        let mut zone = (usize::MAX, SlotRects::new());
        for item in &mut scene.items {
            if zone.0 != item.at.0 {
                zone = (item.at.0, self.slot_rects(item.at.0));
            }
            if let Some(rect) = zone.1.get(item.at.1).copied().flatten() {
                item.rect = rect;
            }
        }
        scene.pills.clear();
        self.scene_pills(scene);
    }

    fn scene_items(&self, scene: &mut Scene) {
        for z in 0..zone_count(self.extras.len()) {
            let Some(bar) = self.bar_index(scene, z) else { continue };
            for (i, (slot, rect)) in self.zone(z).into_iter().flatten().zip(self.slot_rects(z)).enumerate() {
                if let Some(rect) = rect {
                    scene.items.push(Item { id: slot.id.clone().into(), at: (z, i), rect, bar });
                }
            }
        }
    }

    /// Every item that shows anything has said how long it is.
    fn all_measured(&self) -> bool {
        (0..zone_count(self.extras.len()))
            .flat_map(|z| self.zone(z).into_iter().flatten())
            .all(|slot| slot.host.is_none() || slot.measured.get() > 0.0)
    }

    /// Moves a change of arrangement on by `dt` seconds. `true` while it is
    /// under way.
    pub(super) fn advance_flight(&mut self, cfg: &ShellConfig, dt: f32) -> bool {
        let Some(mut flight) = self.flight.take() else { return false };
        let under_way = self.advance(&mut flight, cfg, dt);
        if under_way {
            self.flight = Some(flight);
        }
        under_way
    }

    fn advance(&mut self, flight: &mut Rearrangement, cfg: &ShellConfig, dt: f32) -> bool {
        let _bar_motion = mandara_core::spring::MotionScope::new(mandara_config::motion::surface_speed(cfg.motion.surfaces.bar));
        if let Some(plan) = &mut flight.plan {
            self.scene_rects(&mut flight.new);
            plan.aim(&flight.old, &flight.new);
            return plan.step(dt);
        }
        // The shapes stand where they belong; only the items' plates move.
        for spring in &mut self.groups {
            spring.snap_to_target();
        }
        self.backdrop.snap_to_target();
        self.pill_radius.snap_to_target();
        self.pill_alpha.snap_to_target();
        for side in &mut self.sides {
            side.settle();
        }
        if flight.new.bars.is_empty() {
            flight.new.radius = self.metrics.radius;
            self.scene_bars(&mut flight.new);
        }
        flight.waited += 1;
        if flight.waited < MOST_WAIT && !self.all_measured() {
            return true;
        }
        self.scene_pills(&mut flight.new);
        self.scene_items(&mut flight.new);
        let plan = Plan::new(&flight.old, &flight.new, self.surface, SpringConfig::default());
        // (Everything stayed where it is: an item without anything to show
        // was added.)
        if plan.legs.is_empty() && plan.kept.iter().all(|kept| *kept) && flight.old.bars.len() == flight.new.bars.len() {
            return false;
        }
        flight.plan = Some(plan);
        true
    }

    /// Whether the bar with this key is drawn by its flight now, not at rest.
    pub(super) fn bar_flies(&self, key: u32) -> bool {
        self.flight.as_ref().is_some_and(|f| f.flies(key))
    }

    /// Whether anything in zone `z` may be on its way.
    pub(super) fn bar_arrival(&self, z: usize) -> f32 {
        let Some(f) = &self.flight else { return 1.0 };
        let Some(bar) = self.bar_index(&f.new, z) else { return 1.0 };
        match &f.plan {
            _ if f.new.keeps(bar, &f.old) => 1.0,
            Some(plan) => ramp(PILL_ARRIVES.0, PILL_ARRIVES.1, plan.landed()),
            None => 0.0,
        }
    }

    /// Where the item at `at`, which rests at `rest`, is drawn now; `None`
    /// while it is not there yet.
    pub(super) fn spot(&self, at: (usize, usize), host: Option<&Entity<ChipHost>>, rest: Option<Bounds<Pixels>>) -> Option<Spot> {
        let here = rest.map(|rect| Spot { rect, content: 1.0, tile: 1.0, clip: false, lift: 0.0 });
        let Some(f) = &self.flight else { return here };
        let ghost = host.and_then(|host| f.ghosts.iter().position(|g| g.host.as_ref() == Some(host)));
        let Some(plan) = &f.plan else {
            return ghost.map(|o| f.ghosts[o].chip.spot());
        };
        let Some(n) = f.new.items.iter().position(|item| item.at == at) else {
            // (It had nothing to show when the others set out.)
            let k = ramp(PILL_ARRIVES.0, PILL_ARRIVES.1, plan.landed());
            return here.map(|spot| Spot { content: k, tile: k, ..spot });
        };
        let Some((leg, rider)) = plan.leg_of(n) else { return here };
        let old = rider.old.map(|o| f.old.items[o].rect);
        let k = leg.progress().clamp(0.0, 1.0);
        let turns = old.is_some_and(|old| resizes(&old, &f.new.items[n].rect));
        let was = rider.old.map(|o| &f.ghosts[o].chip);
        let taken_over = match was {
            Some(was) if rider.old == ghost => was.shown + (1.0 - was.shown) * k,
            _ => selves(k, turns).1,
        };
        let tile = was.filter(|was| was.tile.is_some()).map(|was| was.tile_shown + (1.0 - was.tile_shown) * k);
        Some(Spot {
            rect: leg.seat(old, Some(f.new.items[n].rect)),
            content: leg.presence() * taken_over,
            tile: tile.unwrap_or_else(|| leg.presence() * ramp(0.5, 1.0, k)),
            clip: turns,
            lift: leg.lift(),
        })
    }

    /// Where an item is that still has its place in a zone, but no room there
    /// any more: it goes like one that was taken away, as long as it was.
    pub(super) fn squeezed_out(&self, host: &Entity<ChipHost>) -> Option<Leaving> {
        let f = self.flight.as_ref()?;
        let o = f.ghosts.iter().position(|ghost| ghost.host.as_ref() == Some(host))?;
        let (leg, _) = f.plan.as_ref()?.leg_from(o)?;
        if leg.fate != Fate::Leaves { return None }
        let (spot, chip) = (self.old_spot(f, o).filter(|spot| spot.content > HIDDEN_EPSILON)?, &f.ghosts[o].chip);
        Some(Leaving { content: along_with(chip.content, &chip.rect, &spot.rect), clamped: chip.clamped, shown: spot.content, clip: spot.clip.then_some(spot.rect) })
    }

    /// The bars' shapes and the items' plates on their way, as one piece of
    /// the bars' material. `glass`: the sheet they are part of, if they are
    /// glass.
    pub(super) fn flight_shapes(&self, palette: &MandaraPalette, glass: Option<&dyn Fn(Color, f32, f32) -> Layer>, scale: f32) -> Vec<AnyElement> {
        let Some(f) = &self.flight else { return Vec::new() };
        let landed = f.plan.as_ref().map_or(0.0, Plan::landed);
        let mut els = Vec::new();
        let mut shown: SmallVec<[Drawn; 8]> = SmallVec::new();
        let mut draw = |drawn: Drawn| {
            if drawn.alpha > HIDDEN_EPSILON {
                els.extend(self.shape(&drawn, palette, glass, scale));
                shown.push(drawn);
            }
        };
        let now: SmallVec<[Drawn; 8]> = self.shapes.borrow_mut().extract_if(.., |d| f.flies(d.bar)).collect();
        // The pills as they are in this frame: their springs went on since the
        // items' plates were sent after them.
        let mut here = Scene::default();
        self.scene_pills(&mut here);
        for (shapes, scene, other, landing) in [(&f.shapes[..], &f.old, &f.new, false), (&now[..], &f.new, &f.old, true)] {
            for drawn in shapes {
                let Some(b) = scene.bars.iter().position(|b| b.key == drawn.bar) else { continue };
                if scene.keeps(b, other) {
                    continue;
                }
                let bar = &scene.bars[b];
                let pills = if landing { &here.pills } else { &scene.pills };
                let pill = match drawn.outline {
                    Outline::Rounded(rect, _) => pills.iter().find(|p| p.plate.rect == rect).map(|p| p.zone),
                    _ => None,
                };
                let carried = |zone| f.plan.as_ref().is_some_and(|plan| scene.pills.iter().any(|p| p.zone == zone && plan.carries(&p.plate.rect, landing)));
                let alpha = match pill {
                    Some(zone) if carried(zone) => 0.0,
                    Some(_) if landing => ramp(PILL_ARRIVES.0, PILL_ARRIVES.1, landed),
                    Some(_) => 1.0 - ramp(PILL_LEAVES.0, PILL_LEAVES.1, landed),
                    None => 1.0,
                };
                let off = match pill {
                    Some(_) => 0.0,
                    None if landing => 1.0 - ramp(ARRIVES.0, ARRIVES.1, landed),
                    None => ramp(LEAVES.0, LEAVES.1, landed),
                };
                let sides = frame_sides(shapes, drawn.bar, self.surface);
                let way = if sides.iter().any(Option::is_some) {
                    frame_way(&drawn.outline, &sides, self.surface)
                } else {
                    (bar.outward.0 * bar.depth, bar.outward.1 * bar.depth)
                };
                let by = (way.0 * off, way.1 * off);
                // (Once off its edge nothing of it is left: a frame round
                // the screen reaches further than its bar.)
                let alpha = alpha * (1.0 - ramp(0.6, 1.0, off));
                draw(Drawn { outline: drawn.outline.moved(by), alpha: drawn.alpha * alpha, ..*drawn });
            }
        }
        if let Some(plan) = &f.plan {
            let coat = |shapes: &[Drawn], scene: &Scene, item: Option<usize>| {
                let bar = scene.bars.get(scene.items.get(item?)?.bar)?.key;
                shapes.iter().find(|d| d.bar == bar).map(|d| d.coat)
            };
            let kept = self.shapes.borrow();
            for leg in &plan.legs {
                let plate = leg.plate();
                let alpha = plate.alpha * if leg.fate == Fate::Moves { 1.0 } else { leg.presence() };
                let (Some(rider), true) = (leg.riders.first(), alpha > HIDDEN_EPSILON) else { continue };
                let from = coat(&f.shapes, &f.old, rider.old);
                let to = coat(&now, &f.new, rider.new).or_else(|| coat(&kept, &f.new, rider.new));
                let (Some(from), Some(to)) = (from.or(to), to.or(from)) else { continue };
                let drawn = Drawn { bar: 0, outline: Outline::Rounded(plate.rect, plate.radius), coat: from.mix(&to, leg.progress()), alpha };
                els.extend(self.shape(&drawn, palette, glass, scale));
            }
        }
        // What this frame showed, for a change that comes in the middle.
        self.shapes.borrow_mut().extend(shown);
        els
    }

    fn shape(&self, drawn: &Drawn, palette: &MandaraPalette, glass: Option<&dyn Fn(Color, f32, f32) -> Layer>, scale: f32) -> Option<AnyElement> {
        let coat = &drawn.coat;
        let fill = coat.fill.with_alpha(coat.fill.alpha() * drawn.alpha).hsla();
        let layer = match glass {
            Some(glass) => glass(coat.fill, drawn.alpha, coat.shadow),
            None => Layer::Blur(self.blur.layer(coat.blur && drawn.alpha >= BLUR_FROM && fill.a < OPAQUE_ALPHA)),
        };
        let depth = |rim: bool| -> Vec<gpui::BoxShadow> {
            let mut depth = if coat.shadow > 0.0 {
                crate::plugins::panel_fx::elevation_scaled(palette, drawn.alpha, coat.shadow * drawn.alpha)
            } else {
                Vec::new()
            };
            if rim && coat.rim.0 > 0.0 {
                let k = coat.rim.0 * drawn.alpha;
                depth.extend(mandara_core::glass_rim_width(
                    palette.specular_rim_light.with_alpha(RIM_LIGHT_ALPHA * k),
                    palette.specular_rim_shadow.with_alpha(RIM_SHADOW_ALPHA * k),
                    coat.rim.1,
                ));
            }
            depth
        };
        let el = match drawn.outline {
            Outline::Rect(b) => {
                layer.rect(b);
                place(b).bg(fill).into_any_element()
            }
            Outline::Flare(x, y, r, center) => {
                layer.flare(x, y, r, center);
                concave_flare(x, y, r, center, fill)
            }
            Outline::Rounded(b, radius) => {
                layer.rounded(b, Corners::all(px(radius)));
                place(b)
                    .rounded(px(radius))
                    .bg(fill)
                    .when(glass.is_none(), |el| el.shadow(depth(true)))
                    .into_any_element()
            }
            Outline::Drawer(edge, rect, start, end) => {
                layer.drawer(edge, rect, start, end, scale);
                edge_drawer_ends(edge, rect.0, rect.1, rect.2, rect.3, start, end, fill, scale)
            }
        };
        // (Glass draws its shapes itself.)
        glass.is_none().then_some(el)
    }

    /// Where item `o` of the old arrangement is now, and how visible it and
    /// its capsule still are; `None` once (or if) it stays where it is.
    fn old_spot(&self, f: &Rearrangement, o: usize) -> Option<Spot> {
        let was = &f.ghosts[o].chip;
        let rect = was.rect;
        let Some(plan) = &f.plan else { return Some(was.spot()) };
        let (leg, rider) = plan.leg_from(o)?;
        let k = leg.progress().clamp(0.0, 1.0);
        let new = rider.new.map(|n| &f.new.items[n]);
        // (One that has a capsule at both ends keeps it: the new one is
        // drawn all the way.)
        let keeps_tile = new.is_some_and(|new| self.has_tile(new.at));
        let turns = new.is_some_and(|new| resizes(&rect, &new.rect));
        Some(Spot {
            rect: leg.seat(Some(rect), new.map(|new| new.rect)),
            content: was.shown * leg.presence() * if new.is_some() { selves(k, turns).0 } else { 1.0 },
            tile: if keeps_tile { 0.0 } else { was.tile_shown * leg.presence() * (1.0 - ramp(0.0, 0.5, k)) },
            clip: turns,
            lift: leg.lift(),
        })
    }

    /// The capsules of zones and of items that have none where they are going.
    pub(super) fn flight_tiles(&self) -> Vec<AnyElement> {
        let Some(f) = &self.flight else { return Vec::new() };
        let left = f.grounds_left();
        let grounds = f.grounds.iter().filter(|_| left > HIDDEN_EPSILON).map(|ground| ground.draw(left).into_any_element());
        let tiles = f
            .ghosts
            .iter()
            .enumerate()
            .filter_map(|(o, ghost)| {
                let (placed, color, edge) = ghost.chip.tile.as_ref()?;
                let spot = self.old_spot(f, o).filter(|spot| spot.tile > HIDDEN_EPSILON)?;
                let fade = |c: Color| c.with_alpha(c.alpha() * spot.tile);
                Some(item_tile(&carried(*placed, &ghost.chip.rect, &spot), fade(*color), edge.map(fade)))
            });
        grounds.chain(tiles).collect()
    }

    /// The items that are leaving, and the old selves of those that turn:
    /// over the capsules of the new ones.
    pub(super) fn flight_ghosts(&self, glass: Option<crate::glass::Ground>, scale: f32) -> Vec<AnyElement> {
        let Some(f) = &self.flight else { return Vec::new() };
        let snap = |v: Pixels| px(mandara_core::snap(f32::from(v), scale));
        let live = |host: &Entity<ChipHost>| {
            (0..zone_count(self.extras.len()))
                .flat_map(|z| self.zone(z).into_iter().flatten())
                .any(|slot| slot.host.as_ref() == Some(host))
        };
        f.ghosts
            .iter()
            .enumerate()
            .filter_map(|(o, Ghost { host, chip })| {
                let host = host.as_ref().filter(|host| !live(host))?;
                let spot = self.old_spot(f, o).filter(|spot| spot.content > HIDDEN_EPSILON)?;
                let content = along_with(chip.content, &chip.rect, &spot.rect);
                let content = Bounds { origin: point(snap(content.origin.x), snap(content.origin.y)), size: content.size };
                Some(clipped(content, spot.clip.then_some(spot.rect), |place| {
                    place
                        .when(chip.clamped, |el| el.overflow_hidden())
                        .opacity(spot.content)
                        .text_size(px(chip.text_px))
                        .font_weight(chip.weight)
                        .child(crate::glass::legible_over(
                            glass,
                            chip.under,
                            None,
                            AnyView::from(host.clone()).cached(StyleRefinement::default().size_full()),
                        ))
                }))
            })
            .collect()
    }

    fn has_tile(&self, at: (usize, usize)) -> bool {
        self.chips.iter().any(|chip| chip.at == at && chip.tile.is_some())
    }
}

/// An item that is leaving, as its host draws it.
pub(super) struct Leaving {
    pub content: Bounds<Pixels>,
    pub clamped: bool,
    pub shown: f32,
    pub clip: Option<Bounds<Pixels>>,
}

impl Rearrangement {
    /// How much of the old zones' capsules is still to be seen.
    fn grounds_left(&self) -> f32 {
        1.0 - ramp(PILL_LEAVES.0, PILL_LEAVES.1, self.plan.as_ref().map_or(0.0, Plan::landed))
    }

    /// The bar with this key was not there before, or not like this.
    fn flies(&self, key: u32) -> bool {
        self.new.bars.iter().position(|b| b.key == key).is_some_and(|b| !self.new.keeps(b, &self.old))
    }
}

impl Coat {
    fn mix(&self, to: &Self, k: f32) -> Self {
        let k = k.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * k;
        Self {
            fill: self.fill.mix(to.fill, k).with_alpha(mix(self.fill.alpha(), to.fill.alpha())),
            shadow: mix(self.shadow, to.shadow),
            rim: (mix(self.rim.0, to.rim.0), mix(self.rim.1, to.rim.1)),
            blur: self.blur || to.blur,
        }
    }
}

impl Outline {
    fn moved(self, (dx, dy): (f32, f32)) -> Self {
        let shift = |b: Bounds<Pixels>| Bounds { origin: point(b.origin.x + px(dx), b.origin.y + px(dy)), size: b.size };
        match self {
            Self::Rect(b) => Self::Rect(shift(b)),
            Self::Flare(x, y, r, c) => Self::Flare(x + dx, y + dy, r, c),
            Self::Rounded(b, r) => Self::Rounded(shift(b), r),
            Self::Drawer(edge, (x, y, w, h), start, end) => Self::Drawer(edge, (x + dx, y + dy, w, h), start, end),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_side_of_a_frame_comes_from_its_own_edge() {
        use super::*;
        let coat = Coat { fill: Color::from_rgba8(0, 0, 0, 255), blur: false, shadow: 0.0, rim: (0.0, 1.0) };
        let at = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
        let drawn = |outline| Drawn { bar: 1, outline, coat, alpha: 1.0 };
        let strip = drawn(Outline::Rect(at(0.0, 0.0, 40.0, 1000.0)));
        assert_eq!(frame_sides(&[strip], 1, (1600.0, 1000.0)), [None; 4], "a bar at one edge");
        let corner = Outline::Flare(1588.0, 8.0, 12.0, FlareCenter::BottomLeft);
        let frame = [
            strip,
            drawn(Outline::Rect(at(40.0, 0.0, 1560.0, 8.0))),
            drawn(Outline::Rect(at(1588.0, 8.0, 12.0, 992.0))),
            drawn(Outline::Rect(at(40.0, 994.0, 1548.0, 6.0))),
            drawn(corner),
        ];
        let sides = frame_sides(&frame, 1, (1600.0, 1000.0));
        assert_eq!(sides, [Some(40.0), Some(8.0), Some(12.0), Some(6.0)]);
        let way = |i: usize| frame_way(&frame[i].outline, &sides, (1600.0, 1000.0));
        assert_eq!([way(0), way(1), way(2), way(3), way(4)], [(-40.0, 0.0), (0.0, -8.0), (12.0, 0.0), (0.0, 6.0), (12.0, -8.0)]);
    }

    #[test]
    fn one_self_of_an_item_shows_at_a_time() {
        for i in 0..=100 {
            let k = i as f32 / 100.0;
            let (old, new) = super::selves(k, true);
            assert!(old == 0.0 || new == 0.0, "{k}: {old} {new}");
            // (And never a gap where it need not fold.)
            let (old, new) = super::selves(k, false);
            assert!(old.max(new) == 1.0, "{k}: {old} {new}");
        }
    }

    use super::*;

    const OUTPUT: &str = "DP-1";

    #[test]
    fn only_what_moves_items_counts_as_another_arrangement() {
        let cfg = ShellConfig::default();
        let before = arrangement(&cfg, OUTPUT);
        let after = |edit: fn(&mut ShellConfig)| {
            let mut cfg = cfg.clone();
            edit(&mut cfg);
            arrangement(&cfg, OUTPUT)
        };
        for edit in [
            (|c| c.bar_mut().height += 2.0) as fn(&mut ShellConfig),
            |c| c.bar_mut().opacity = 0.5,
            |c| c.theme.mode = c.theme.mode.toggled(),
        ] {
            assert_eq!(after(edit), before);
        }
        for edit in [
            (|c| c.bar_mut().position = BarPosition::Left) as fn(&mut ShellConfig),
            |c| c.bar_mut().layout = BarLayout::FloatingPills,
            |c| c.bar_mut().left.reverse(),
            |c| {
                let last = c.bar_mut().right.pop().unwrap();
                c.bar_mut().left.push(last);
            },
        ] {
            assert_ne!(after(edit), before);
        }
    }

    #[test]
    fn what_rides_along_keeps_its_place_on_the_item() {
        let b = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
        // The content of a wide item, on the same item grown tall elsewhere.
        assert_eq!(along_with(b(10.0, 0.0, 60.0, 30.0), &b(0.0, 0.0, 80.0, 30.0), &b(0.0, 500.0, 30.0, 80.0)), b(-15.0, 525.0, 60.0, 30.0));
    }
}
