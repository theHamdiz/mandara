//! How a bar's items travel when its arrangement changes: another edge,
//! another style, a look or preset with other bars, an item moved.
//!
//! Nothing here is a canned animation. A [`Plan`] compares where everything
//! *was* with where it is *going*: items that stay together travel together
//! as one plate, each on a path of its own, and how long that takes and when
//! it sets out follow from how far it has to go. Items that have nowhere to
//! go leave over their bar's edge, new ones come in from theirs.
//!
//! Pure geometry over plain values. The shell ([`crate::shell`]) captures the
//! two arrangements and draws the plan; a plan exists only while it plays.

use gpui::{Bounds, Pixels, Size, point, px, size};
use mandara_core::{SpringConfig, SpringValue};
use smallvec::SmallVec;

/// A short hop runs on the bar's own spring; the way across the whole screen
/// takes this many times as long.
const LONGEST_STRETCH: f32 = 1.35;
/// Time between two plates setting out, in seconds, and the longest the last
/// one waits: many items leave closer together.
const GAP_S: f32 = 0.018;
const LONGEST_WAIT_S: f32 = 0.16;
/// How far a path bows toward the middle of the screen, as a share of its
/// length, and from which length on (px) it starts to: short hops are
/// straight. So is a way past the middle itself, and what is this far from
/// it bows all it can.
const BOW: f32 = 0.14;
const BOW_FROM_PX: f32 = 80.0;
const BOW_FULL_PX: f32 = 480.0;
const BOW_ASIDE_PX: f32 = 240.0;
/// Extra room around a group's items on the plate that carries them, px.
const PLATE_PAD_PX: f32 = 6.0;
/// How far over its edge a leaving item goes, and a new one comes from, px.
const EDGE_TRAVEL_PX: f32 = 22.0;
/// A move shorter than this is nothing to animate, px.
const STILL_PX: f32 = 1.0;
/// Progress closer to its end than this can't be seen (half a pixel of the
/// way across a 4K screen).
const REST: f32 = 0.0004;
/// Share of the way after which new items come in.
const FRESH_AFTER: f32 = 0.45;

/// The edge a bar sits on, as the direction out of the screen.
pub type Outward = (f32, f32);

/// One visible item of an arrangement.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: gpui::SharedString,
    /// The shell's zone and place in it.
    pub at: (usize, usize),
    pub rect: Bounds<Pixels>,
    /// The bar it is on: an index into [`Scene::bars`].
    pub bar: usize,
}

/// One bar of an arrangement, as far as its items' flight is concerned.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// Which bar it is, whatever edge it sits on.
    pub key: u32,
    pub vertical: bool,
    pub outward: Outward,
    /// What makes it another shape altogether: a strip, an island, pills.
    pub style: u8,
    /// How far it has to go to be off its edge, px.
    pub depth: f32,
}

impl Bar {
    /// The same shape in the same place: then only its items move.
    fn is(&self, other: &Self) -> bool {
        (self.key, self.vertical, self.outward, self.style) == (other.key, other.vertical, other.outward, other.style)
    }
}

/// A shape of its own that items lie on: a pill or an island, not a strip
/// along the edge.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Pill {
    /// The zone that lies on it (an island has one of these for each).
    pub zone: usize,
    pub plate: Plate,
}

/// Where everything is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub items: Vec<Item>,
    pub bars: SmallVec<[Bar; 4]>,
    pub pills: SmallVec<[Pill; 6]>,
    /// How fast each item goes, px a second. Empty: they all rest.
    pub speeds: Vec<(f32, f32)>,
    /// The corner radius of everything else.
    pub radius: f32,
}

impl Scene {
    /// Whether `bar` of this scene is there in `other` as it is.
    pub fn keeps(&self, bar: usize, other: &Scene) -> bool {
        self.bars.get(bar).is_some_and(|b| other.bars.iter().any(|o| b.is(o)))
    }

    /// How fast `items` go together.
    fn speed(&self, items: &[usize]) -> (f32, f32) {
        let (x, y) = items.iter().filter_map(|i| self.speeds.get(*i)).fold((0.0, 0.0), |sum, v| (sum.0 + v.0, sum.1 + v.1));
        let n = items.len().max(1) as f32;
        (x / n, y / n)
    }

    fn pill(&self, zone: usize) -> Option<&Pill> {
        self.pills.iter().find(|p| p.zone == zone)
    }

    /// Whether the items at `a` and `b` lie on one shape: the same pill or
    /// island, or the same part of a strip.
    fn together(&self, a: usize, b: usize) -> bool {
        let (za, zb) = (self.items[a].at.0, self.items[b].at.0);
        za == zb || matches!((self.pill(za), self.pill(zb)), (Some(a), Some(b)) if a.plate.rect == b.plate.rect)
    }
}

/// A plate an item (or a group) travels on.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Plate {
    pub rect: Bounds<Pixels>,
    pub radius: f32,
    /// 0 – 1, of the bar's own colour.
    pub alpha: f32,
}

/// What becomes of the items on a leg.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    /// From its old place to its new one.
    Moves,
    /// Nowhere to go: off over its edge.
    Leaves,
    /// New here: in from its edge.
    Arrives,
}

/// One item of a leg.
#[derive(Clone, Debug, PartialEq)]
pub struct Rider {
    /// Its index in the old and the new scene.
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// One plate's way.
#[derive(Clone, Debug)]
pub struct Leg {
    pub fate: Fate,
    pub riders: SmallVec<[Rider; 4]>,
    pub from: Plate,
    pub to: Plate,
    /// The side its path bows to, px at the middle of the way.
    bow: (f32, f32),
    /// Seconds until it sets out.
    wait: f32,
    way: SpringValue<f32>,
    /// It carries a visible plate at the middle of the way even if neither
    /// end has one (an item that leaves a strip for another strip).
    lifts: bool,
}

/// A rearrangement under way.
#[derive(Clone, Debug)]
pub struct Plan {
    pub legs: Vec<Leg>,
    /// For each bar of the new scene, whether it was there before, as it is.
    pub kept: SmallVec<[bool; 4]>,
}

fn center(r: &Bounds<Pixels>) -> (f32, f32) {
    (f32::from(r.origin.x) + f32::from(r.size.width) / 2.0, f32::from(r.origin.y) + f32::from(r.size.height) / 2.0)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// What turns folds up over the first part of its way and unfolds over the
/// last, so that it is small in between, not a wide and tall empty box.
const FOLDS: (f32, f32) = (0.0, 0.55);
const UNFOLDS: (f32, f32) = (0.45, 1.0);

/// The size of something between `a` and `b`.
fn size_between(a: Size<Pixels>, b: Size<Pixels>, k: f32) -> (f32, f32) {
    let ((aw, ah), (bw, bh)) = ((f32::from(a.width), f32::from(a.height)), (f32::from(b.width), f32::from(b.height)));
    if (bw - aw) * (bh - ah) >= 0.0 {
        return (mix(aw, bw, k), mix(ah, bh, k));
    }
    let side = |a: f32, b: f32| {
        let (e0, e1) = if b < a { FOLDS } else { UNFOLDS };
        mix(a, b, ramp(e0, e1, k))
    };
    (side(aw, bw), side(ah, bh))
}

/// 0 below `e0`, 1 above `e1`, smooth between.
pub fn ramp(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn shifted(r: Bounds<Pixels>, (dx, dy): (f32, f32)) -> Bounds<Pixels> {
    Bounds { origin: point(r.origin.x + px(dx), r.origin.y + px(dy)), size: r.size }
}

fn union(rects: impl Iterator<Item = Bounds<Pixels>>) -> Option<Bounds<Pixels>> {
    super::layout::union_iter(rects)
}

/// `r` with room around it, never past `within`.
fn padded(r: Bounds<Pixels>, within: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let pad = px(PLATE_PAD_PX);
    let grown = Bounds {
        origin: point(r.origin.x - pad, r.origin.y - pad),
        size: size(r.size.width + pad * 2.0, r.size.height + pad * 2.0),
    };
    within.map_or(r, |w| grown.intersect(&w))
}

/// The plate under `items` of `scene`: their pill when they are all there is
/// on it, or the part of it they cover. On a strip it is their own outline,
/// and can't be seen: the strip is under them already.
fn plate(scene: &Scene, items: &[usize]) -> Plate {
    let first = &scene.items[items[0]];
    let around = union(items.iter().map(|i| scene.items[*i].rect)).unwrap_or(first.rect);
    let Some(Pill { plate, .. }) = scene.pill(first.at.0) else {
        return Plate { rect: around, radius: scene.radius, alpha: 0.0 };
    };
    let alone = (0..scene.items.len()).filter(|i| scene.together(items[0], *i)).count() == items.len();
    Plate { rect: if alone { plate.rect } else { padded(around, Some(plate.rect)) }, ..*plate }
}

impl Leg {
    fn new(fate: Fate, riders: SmallVec<[Rider; 4]>, from: Plate, to: Plate, spring: SpringConfig, (w, h): (f32, f32), stays: bool) -> Self {
        let (a, b) = (center(&from.rect), center(&to.rect));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let far = dx.hypot(dy);
        // The further, the longer: as the square root, so that a long way is
        // flown faster than a short one.
        let time = mix(1.0, LONGEST_STRETCH, (far / w.hypot(h).max(1.0)).sqrt().min(1.0));
        let spring = SpringConfig::new(spring.stiffness / (time * time), spring.damping / time, spring.mass).for_a_way_of(far);
        let (nx, ny) = if far > 0.0 { (-dy / far, dx / far) } else { (0.0, 0.0) };
        // How far to its side the middle of the screen is.
        let aside = (w / 2.0 - (a.0 + b.0) / 2.0) * nx + (h / 2.0 - (a.1 + b.1) / 2.0) * ny;
        let bow = far * BOW * ramp(BOW_FROM_PX, BOW_FULL_PX, far) * (aside / BOW_ASIDE_PX).clamp(-1.0, 1.0);
        let mut way = SpringValue::new(0.0, spring).with_rest_epsilon(REST);
        way.set_target(1.0);
        Self { fate, riders, from, to, bow: (nx * bow, ny * bow), wait: 0.0, way, lifts: far > BOW_FROM_PX && !stays }
    }

    /// Sets out at `speed`, px a second: what it has of it along its way.
    fn pushed(mut self, (x, y): (f32, f32)) -> Self {
        let (a, b) = (center(&self.from.rect), center(&self.to.rect));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let far = dx.hypot(dy);
        if far > STILL_PX {
            self.way.add_velocity([(x * dx + y * dy) / (far * far), 0.0, 0.0, 0.0]);
        }
        self
    }

    /// How fast it goes, px a second.
    pub fn speed(&self) -> (f32, f32) {
        if self.wait > 0.0 {
            return (0.0, 0.0);
        }
        let (a, b) = (center(&self.from.rect), center(&self.to.rect));
        let v = self.way.velocity()[0];
        ((b.0 - a.0) * v, (b.1 - a.1) * v)
    }

    /// Whether it is on its way already.
    fn goes(&self) -> bool {
        self.way.velocity()[0] != 0.0
    }

    fn distance(&self) -> f32 {
        let (a, b) = (center(&self.from.rect), center(&self.to.rect));
        (b.0 - a.0).hypot(b.1 - a.1)
    }

    /// How far along it is: 0 – 1, a little past 1 while it lands.
    pub fn progress(&self) -> f32 {
        self.way.value()
    }

    /// Where its plate is now.
    pub fn plate(&self) -> Plate {
        let k = self.progress();
        let inside = k.clamp(0.0, 1.0);
        let (a, b) = (&self.from.rect, &self.to.rect);
        let (ca, cb) = (center(a), center(b));
        // (Nothing of the bow is left at either end.)
        let arc = 4.0 * inside * (1.0 - inside);
        let (cx, cy) = (mix(ca.0, cb.0, k) + self.bow.0 * arc, mix(ca.1, cb.1, k) + self.bow.1 * arc);
        let (w, h) = size_between(a.size, b.size, inside);
        let lift = if self.lifts { ramp(0.0, 0.5, arc) } else { 0.0 };
        Plate {
            rect: Bounds { origin: point(px(cx - w / 2.0), px(cy - h / 2.0)), size: size(px(w), px(h)) },
            radius: mix(self.from.radius, self.to.radius, inside),
            alpha: mix(self.from.alpha, self.to.alpha, inside).max(lift),
        }
    }

    /// How much it is in the air: 0 at either end, 1 on the way.
    pub fn lift(&self) -> f32 {
        let k = self.progress().clamp(0.0, 1.0);
        if self.lifts { 4.0 * k * (1.0 - k) } else { 0.0 }
    }

    /// Where a rider that was at `old` and will be at `new` is now: it keeps
    /// its seat on the plate.
    pub fn seat(&self, old: Option<Bounds<Pixels>>, new: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
        let (Some(a), Some(b)) = (old.or(new), new.or(old)) else { return self.plate().rect };
        let k = self.progress().clamp(0.0, 1.0);
        let plate = self.plate();
        let (pc, fc, tc) = (center(&plate.rect), center(&self.from.rect), center(&self.to.rect));
        let (ca, cb) = (center(&a), center(&b));
        let (off_a, off_b) = match self.fate {
            Fate::Moves => ((ca.0 - fc.0, ca.1 - fc.1), (cb.0 - tc.0, cb.1 - tc.1)),
            // (Both ends are the same place, over the edge and on the bar.)
            Fate::Leaves => ((ca.0 - fc.0, ca.1 - fc.1), (ca.0 - fc.0, ca.1 - fc.1)),
            Fate::Arrives => ((cb.0 - tc.0, cb.1 - tc.1), (cb.0 - tc.0, cb.1 - tc.1)),
        };
        let (cx, cy) = (pc.0 + mix(off_a.0, off_b.0, k), pc.1 + mix(off_a.1, off_b.1, k));
        let (w, h) = size_between(a.size, b.size, k);
        Bounds { origin: point(px(cx - w / 2.0), px(cy - h / 2.0)), size: size(px(w), px(h)) }
    }

    /// How visible its riders are.
    pub fn presence(&self) -> f32 {
        let k = self.progress().clamp(0.0, 1.0);
        match self.fate {
            Fate::Moves => 1.0,
            Fate::Leaves => 1.0 - ramp(0.0, 0.8, k),
            Fate::Arrives => ramp(0.1, 0.9, k),
        }
    }

    /// Moves it on by `dt` seconds. `true` until it has landed.
    fn step(&mut self, dt: f32) -> bool {
        // (Motion may have been switched off since: then nothing waits.)
        if self.wait > 0.0 && !mandara_core::spring::motion_profile().reduce {
            // (A bar that doesn't animate doesn't wait either.)
            let speed = mandara_core::spring::surface_speed();
            self.wait = if speed > 0.0 { self.wait - dt * mandara_core::spring::time_scale() * speed } else { 0.0 };
            return true;
        }
        self.way.step_tuned(dt)
    }
}

impl Plan {
    /// How everything in `old` gets to its place in `new` on a screen of
    /// `surface`, on the bar's `spring`.
    pub fn new(old: &Scene, new: &Scene, surface: (f32, f32), spring: SpringConfig) -> Self {
        let kept: SmallVec<[bool; 4]> = (0..new.bars.len()).map(|b| new.keeps(b, old)).collect();
        let mut legs: Vec<Leg> = Vec::new();
        // The same plugin, one that was on the same bar first: placed twice,
        // each of the two keeps its own.
        let mut taken: SmallVec<[bool; 32]> = SmallVec::from_elem(false, old.items.len());
        let mut from: SmallVec<[Option<usize>; 32]> = SmallVec::from_elem(None, new.items.len());
        for same_bar in [true, false] {
            for (n, item) in new.items.iter().enumerate().filter(|(n, _)| from[*n].is_none()).collect::<SmallVec<[_; 32]>>() {
                let found = old.items.iter().enumerate().position(|(o, was)| {
                    !taken[o] && was.id == item.id && (!same_bar || old.bars[was.bar].key == new.bars[item.bar].key)
                });
                if let Some(o) = found {
                    taken[o] = true;
                    from[n] = Some(o);
                }
            }
        }
        // A plate stands in for a bar's own shape only where that is going
        // or not there yet.
        let was_kept = |o: usize| old.keeps(old.items[o].bar, new);
        let over_kept = |p: Plate, kept: bool| if kept { Plate { alpha: 0.0, ..p } } else { p };
        // Neighbours that stay neighbours along the same axis share a plate.
        let mut groups: Vec<SmallVec<[(usize, usize); 4]>> = Vec::new();
        for (n, o) in from.iter().enumerate().filter_map(|(n, o)| Some((n, (*o)?))) {
            let (a, b) = (&old.items[o], &new.items[n]);
            let turns = old.bars[a.bar].vertical != new.bars[b.bar].vertical;
            let together = (!turns && !(was_kept(o) && kept[b.bar]))
                .then(|| {
                    groups.iter_mut().find(|g| {
                        let (go, gn) = g[0];
                        old.together(go, o)
                            && new.together(gn, n)
                            && old.bars[old.items[go].bar].vertical == new.bars[new.items[gn].bar].vertical
                    })
                })
                .flatten();
            match together {
                Some(group) => group.push((o, n)),
                None => groups.push(SmallVec::from_slice(&[(o, n)])),
            }
        }
        for group in groups {
            let olds: SmallVec<[usize; 8]> = group.iter().map(|(o, _)| *o).collect();
            let news: SmallVec<[usize; 8]> = group.iter().map(|(_, n)| *n).collect();
            let (stays_old, stays_new) = (was_kept(olds[0]), kept[new.items[news[0]].bar]);
            let a = over_kept(plate(old, &olds), stays_old);
            let b = over_kept(plate(new, &news), stays_new);
            let riders = group.iter().map(|(o, n)| Rider { old: Some(*o), new: Some(*n) }).collect();
            legs.push(Leg::new(Fate::Moves, riders, a, b, spring, surface, stays_old && stays_new).pushed(old.speed(&olds)));
        }
        legs.retain(|leg| !leg.is_still(old, new));
        // The nearest lands first: it sets out first, and the rest follow in
        // the order they will arrive in.
        legs.sort_by(|a, b| a.distance().total_cmp(&b.distance()));
        let gap = GAP_S.min(LONGEST_WAIT_S / legs.len().max(1) as f32);
        for (i, leg) in legs.iter_mut().enumerate() {
            leg.wait = if leg.goes() { 0.0 } else { gap * i as f32 };
        }
        let moving = legs.len();
        let over = |r: Plate, out: Outward| Plate { rect: shifted(r.rect, (out.0 * EDGE_TRAVEL_PX, out.1 * EDGE_TRAVEL_PX)), alpha: 0.0, ..r };
        for (o, item) in old.items.iter().enumerate().filter(|(o, _)| !taken[*o]) {
            let here = Plate { rect: item.rect, ..over_kept(plate(old, &[o]), was_kept(o)) };
            let riders = SmallVec::from_elem(Rider { old: Some(o), new: None }, 1);
            legs.push(Leg::new(Fate::Leaves, riders, here, over(here, old.bars[item.bar].outward), spring, surface, true).pushed(old.speed(&[o])));
        }
        // New ones come in once the others are mostly there.
        let after = if moving == 0 { 0.0 } else { FRESH_AFTER * settle_s(spring) + gap * moving as f32 };
        for (n, item) in new.items.iter().enumerate().filter(|(n, _)| from[*n].is_none()) {
            let here = Plate { rect: item.rect, ..over_kept(plate(new, &[n]), kept[item.bar]) };
            let riders = SmallVec::from_elem(Rider { old: None, new: Some(n) }, 1);
            let mut leg = Leg::new(Fate::Arrives, riders, over(here, new.bars[item.bar].outward), here, spring, surface, true);
            leg.wait = after;
            legs.push(leg);
        }
        Self { legs, kept }
    }

    /// Points every leg at where its riders are to be now: a bar may still
    /// be settling (an item that grows, a dock that makes room).
    pub fn aim(&mut self, old: &Scene, new: &Scene) {
        for leg in &mut self.legs {
            let news: SmallVec<[usize; 8]> = leg.riders.iter().filter_map(|r| r.new).collect();
            if news.is_empty() || news.iter().any(|n| *n >= new.items.len()) {
                continue;
            }
            let to = Plate { alpha: leg.to.alpha, ..plate(new, &news) };
            if leg.fate == Fate::Arrives {
                let (a, b) = (center(&leg.from.rect), center(&leg.to.rect));
                leg.to = Plate { rect: new.items[news[0]].rect, ..to };
                leg.from = Plate { rect: shifted(leg.to.rect, (a.0 - b.0, a.1 - b.1)), ..leg.from };
            } else {
                leg.to = to;
            }
        }
        debug_assert!(self.legs.iter().flat_map(|l| &l.riders).filter_map(|r| r.old).all(|o| o < old.items.len()));
    }

    /// Moves everything on by `dt` seconds. `true` while anything is still on
    /// its way.
    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for leg in &mut self.legs {
            moving |= leg.step(dt);
        }
        moving
    }

    /// How much of it has landed, 0 – 1: what the bars' own shapes go by.
    /// (Of what moves; with nothing in common, of what comes and goes.)
    pub fn landed(&self) -> f32 {
        let mean = |legs: &mut dyn Iterator<Item = &Leg>| {
            let (sum, count) = legs.fold((0.0, 0), |(sum, n), leg| (sum + leg.progress().clamp(0.0, 1.0), n + 1));
            (count > 0).then_some(sum / count as f32)
        };
        mean(&mut self.legs.iter().filter(|l| l.fate == Fate::Moves)).or_else(|| mean(&mut self.legs.iter())).unwrap_or(1.0)
    }

    /// Whether one plate is the whole of `pill`, at the start of its way or
    /// (`landing`) at the end: it is drawn as that plate then.
    pub fn carries(&self, pill: &Bounds<Pixels>, landing: bool) -> bool {
        self.legs.iter().any(|leg| {
            let end = if landing { &leg.to } else { &leg.from };
            leg.fate == Fate::Moves && end.alpha > 0.0 && end.rect == *pill
        })
    }

    /// The leg that takes item `old` of the old scene away.
    pub fn leg_from(&self, old: usize) -> Option<(&Leg, &Rider)> {
        self.legs.iter().find_map(|leg| Some((leg, leg.riders.iter().find(|r| r.old == Some(old))?)))
    }

    /// The leg that brings item `new` of the new scene.
    pub fn leg_of(&self, new: usize) -> Option<(&Leg, &Rider)> {
        self.legs.iter().find_map(|leg| Some((leg, leg.riders.iter().find(|r| r.new == Some(new))?)))
    }
}

impl Leg {
    /// Nothing on it moves or changes its size.
    fn is_still(&self, old: &Scene, new: &Scene) -> bool {
        self.from.alpha == 0.0
            && self.to.alpha == 0.0
            && self.riders.iter().all(|r| {
                let (Some(o), Some(n)) = (r.old, r.new) else { return false };
                let (a, b) = (old.items[o].rect, new.items[n].rect);
                [a.origin.x - b.origin.x, a.origin.y - b.origin.y, a.size.width - b.size.width, a.size.height - b.size.height]
                    .into_iter()
                    .all(|d| f32::from(d).abs() < STILL_PX)
            })
    }
}

/// About how long `spring` takes, in seconds.
fn settle_s(spring: SpringConfig) -> f32 {
    4.0 / (spring.damping / (2.0 * spring.mass.max(f32::EPSILON))).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f32, f32) = (1600.0, 1000.0);

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
    }

    fn bar(vertical: bool, outward: Outward, style: u8) -> Bar {
        Bar { key: 0, vertical, outward, style, depth: 38.0 }
    }

    fn pill(zone: usize, rect: Bounds<Pixels>) -> Pill {
        Pill { zone, plate: Plate { rect, radius: 21.0, alpha: 1.0 } }
    }

    /// A bar along the top (or the bottom) with these items, 60 px each.
    fn across(ids: &[&str], y: f32, style: u8) -> Scene {
        let items = ids.iter().enumerate().map(|(i, id)| Item { id: (*id).to_owned().into(), at: (0, i), rect: rect(20.0 + 70.0 * i as f32, y, 60.0, 30.0), bar: 0 });
        Scene { items: items.collect(), bars: SmallVec::from_elem(bar(false, (0.0, if y < 500.0 { -1.0 } else { 1.0 }), style), 1), radius: 15.0, ..Scene::default() }
    }

    fn down(ids: &[&str]) -> Scene {
        let items = ids.iter().enumerate().map(|(i, id)| Item { id: (*id).to_owned().into(), at: (0, i), rect: rect(4.0, 20.0 + 50.0 * i as f32, 30.0, 40.0), bar: 0 });
        Scene { items: items.collect(), bars: SmallVec::from_elem(bar(true, (-1.0, 0.0), 0), 1), radius: 15.0, ..Scene::default() }
    }

    fn plan(old: &Scene, new: &Scene) -> Plan {
        Plan::new(old, new, SCREEN, SpringConfig::default())
    }

    /// Plays `plan` at 144 Hz, and says for how many seconds.
    fn play(plan: &mut Plan, mut each: impl FnMut(&Plan)) -> f32 {
        for frame in 0..1000 {
            each(plan);
            if !plan.step(1.0 / 144.0) {
                return frame as f32 / 144.0;
            }
        }
        panic!("it never lands");
    }

    #[test]
    fn a_bar_that_changes_sides_takes_its_items_along_together() {
        let (old, new) = (across(&["a", "b", "c"], 4.0, 0), across(&["a", "b", "c"], 960.0, 0));
        let mut p = plan(&old, &new);
        assert_eq!(p.legs.len(), 1, "one plate for all three");
        assert_eq!(p.legs[0].riders.len(), 3);
        // It starts exactly where it was and ends exactly where it will be.
        assert_eq!(p.legs[0].seat(Some(old.items[1].rect), Some(new.items[1].rect)), old.items[1].rect);
        let took = play(&mut p, |p| {
            // In formation: the gaps between them never change.
            let at = |i: usize| p.legs[0].seat(Some(old.items[i].rect), Some(new.items[i].rect));
            assert!((f32::from(at(1).origin.x - at(0).origin.x) - 70.0).abs() < 0.01);
        });
        assert_eq!(p.legs[0].seat(Some(old.items[1].rect), Some(new.items[1].rect)), new.items[1].rect);
        assert!((0.25..0.9).contains(&took), "{took}");
    }

    /// Another change on the way: what flew goes on as fast, and nothing that
    /// is in the air waits for its turn.
    #[test]
    fn what_is_in_the_air_sets_out_again_as_fast_as_it_went() {
        let (top, left) = (across(&["a", "b", "c"], 4.0, 0), down(&["a", "b", "c"]));
        let mut first = plan(&top, &left);
        for _ in 0..30 {
            first.step(1.0 / 144.0);
        }
        let mut air = left.clone();
        for (i, item) in air.items.iter_mut().enumerate() {
            let (leg, _) = first.leg_of(i).unwrap();
            item.rect = leg.seat(None, Some(item.rect));
            item.at.0 = 100 + i;
            air.speeds.push(leg.speed());
        }
        let bottom = across(&["a", "b", "c"], 960.0, 0);
        let second = plan(&air, &bottom);
        for (i, v) in air.speeds.iter().enumerate() {
            let (leg, _) = second.leg_of(i).unwrap();
            assert_eq!(leg.wait, 0.0);
            let (a, b) = (center(&leg.from.rect), center(&leg.to.rect));
            let way = (b.0 - a.0, b.1 - a.1);
            let along = |v: (f32, f32)| (v.0 * way.0 + v.1 * way.1) / way.0.hypot(way.1);
            assert!(v.0.hypot(v.1) > 10.0, "{v:?}");
            assert!((along(leg.speed()) - along(*v)).abs() < 0.5, "{:?} {v:?}", leg.speed());
        }
    }

    #[test]
    fn a_bar_that_turns_sends_each_item_on_its_own_nearest_first() {
        let p = plan(&across(&["a", "b", "c", "d"], 4.0, 0), &down(&["a", "b", "c", "d"]));
        assert_eq!(p.legs.len(), 4);
        for pair in p.legs.windows(2) {
            assert!(pair[0].distance() <= pair[1].distance() && pair[0].wait < pair[1].wait);
        }
    }

    #[test]
    fn paths_bow_toward_the_middle_of_the_screen() {
        let at = |x: f32| {
            let (mut old, mut new) = (across(&["a"], 960.0, 0), across(&["a"], 4.0, 0));
            old.items[0].rect.origin.x = px(x);
            new.items[0].rect.origin.x = px(x);
            let mut p = plan(&old, &new);
            let (mut least, mut most) = (x, x);
            play(&mut p, |p| {
                let now = f32::from(p.legs[0].plate().rect.origin.x);
                (least, most) = (least.min(now), most.max(now));
            });
            (x - least, most - x)
        };
        let (left, right, middle) = (at(20.0), at(1520.0), at(770.0));
        assert!(left.0 < 0.5 && left.1 > 60.0, "{left:?}");
        assert!(right.1 < 0.5 && right.0 > 60.0, "{right:?}");
        assert!(middle.0 < 0.5 && middle.1 < 0.5, "{middle:?}");
    }

    #[test]
    fn what_turns_folds_up_before_it_unfolds() {
        let (row, column) = (size(px(240.0), px(28.0)), size(px(28.0), px(250.0)));
        assert_eq!((size_between(row, column, 0.0), size_between(row, column, 1.0)), ((240.0, 28.0), (28.0, 250.0)));
        let largest = (0..=20).map(|i| size_between(row, column, i as f32 / 20.0)).map(|(w, h)| w * h).fold(0.0, f32::max);
        assert!(largest <= 250.0 * 28.0 * 1.01, "{largest}");
        // What only grows takes the whole way for it.
        assert_eq!(size_between(row, size(px(300.0), px(40.0)), 0.5), (270.0, 34.0));
    }

    #[test]
    fn a_longer_way_takes_longer_but_not_in_proportion() {
        let one = |to: f32| {
            let mut p = plan(&across(&["a"], 4.0, 0), &across(&["a"], to, 0));
            let mut frames = 0;
            play(&mut p, |p| frames += u32::from(p.landed() < 0.95));
            frames as f32
        };
        let (near, far) = (one(104.0), one(904.0));
        assert!(far > near && far < near * 2.5, "{near} {far}");
    }

    #[test]
    fn items_that_go_leave_over_their_edge_and_new_ones_come_in_after() {
        let (old, new) = (across(&["a", "gone"], 4.0, 0), across(&["a", "new"], 960.0, 0));
        let mut p = plan(&old, &new);
        let leg = |p: &Plan, fate| p.legs.iter().find(|l| l.fate == fate).cloned().unwrap();
        let (leaves, arrives) = (leg(&p, Fate::Leaves), leg(&p, Fate::Arrives));
        assert!(leaves.to.rect.origin.y < leaves.from.rect.origin.y, "off the top");
        assert!(arrives.from.rect.origin.y > arrives.to.rect.origin.y, "in from the bottom");
        assert!(arrives.wait > leg(&p, Fate::Moves).wait);
        assert_eq!((leaves.presence(), arrives.presence()), (1.0, 0.0));
        play(&mut p, |_| {});
        assert_eq!((leg(&p, Fate::Leaves).presence(), leg(&p, Fate::Arrives).presence()), (0.0, 1.0));
        assert_eq!(p.landed(), 1.0);
    }

    #[test]
    fn on_a_bar_that_stays_only_what_moves_moves() {
        let (old, new) = (across(&["a", "b", "c"], 4.0, 0), across(&["a", "c", "b"], 4.0, 0));
        let p = plan(&old, &new);
        assert_eq!(p.kept.as_slice(), [true]);
        assert_eq!(p.legs.len(), 2, "a stays where it is");
        assert!(p.legs.iter().all(|l| l.plate().alpha == 0.0), "the bar is under them already");
        assert!(plan(&old, &old).legs.is_empty(), "nothing changed, nothing to do");
        // The same items on another kind of bar: that is a new one.
        assert_eq!(plan(&old, &across(&["a", "b", "c"], 4.0, 1)).kept.as_slice(), [false]);
    }

    #[test]
    fn a_plugin_placed_twice_keeps_its_two_places_apart() {
        let two = |y| across(&["tray", "clock", "tray"], y, 0);
        let (old, new) = (two(4.0), two(960.0));
        let p = plan(&old, &new);
        let riders: Vec<_> = p.legs.iter().flat_map(|l| &l.riders).map(|r| (r.old, r.new)).collect();
        assert_eq!(riders, [(Some(0), Some(0)), (Some(1), Some(1)), (Some(2), Some(2))]);
    }

    #[test]
    fn items_take_their_pill_along_and_part_of_one_when_it_splits() {
        let mut old = across(&["a", "b"], 10.0, 2);
        old.pills.push(pill(0, rect(14.0, 4.0, 142.0, 42.0)));
        let whole = plan(&old, &across(&["a", "b"], 960.0, 0));
        assert_eq!(whole.legs[0].from, old.pills[0].plate);
        assert!(whole.carries(&old.pills[0].plate.rect, false));
        // One goes to the start, the other to the end: two plates, each from
        // the part of the pill it was on.
        let mut apart = across(&["a", "b"], 960.0, 0);
        apart.items[1].at = (2, 0);
        apart.items[1].rect = rect(1500.0, 960.0, 60.0, 30.0);
        let split = plan(&old, &apart);
        assert_eq!(split.legs.len(), 2);
        for leg in &split.legs {
            assert!(f32::from(leg.from.rect.size.width) < 142.0);
            assert_eq!(leg.from.rect.intersect(&old.pills[0].plate.rect), leg.from.rect, "never past the pill");
        }
    }

    #[test]
    fn an_island_travels_whole_whatever_zones_its_items_are_in() {
        let on_island = |y: f32| {
            let mut scene = across(&["a", "b", "c"], y + 6.0, 1);
            let whole = rect(14.0, y, 212.0, 42.0);
            for (zone, item) in scene.items.iter_mut().enumerate() {
                item.at = (zone, 0);
            }
            scene.pills.extend((0..3).map(|zone| pill(zone, whole)));
            scene
        };
        let (old, new) = (on_island(4.0), on_island(954.0));
        let p = plan(&old, &new);
        assert_eq!(p.legs.len(), 1);
        assert!(p.carries(&old.pills[0].plate.rect, false) && p.carries(&new.pills[0].plate.rect, true));
    }

    #[test]
    fn a_strip_shows_through_only_while_its_items_are_in_the_air() {
        let mut p = plan(&across(&["a"], 4.0, 0), &across(&["a"], 960.0, 0));
        assert_eq!(p.legs[0].plate().alpha, 0.0);
        let mut most = 0.0f32;
        play(&mut p, |p| most = most.max(p.legs[0].plate().alpha));
        assert_eq!((most, p.legs[0].plate().alpha), (1.0, 0.0));
    }

    #[test]
    fn a_landing_that_is_still_moving_is_followed() {
        let (old, mut new) = (across(&["a"], 4.0, 0), across(&["a"], 960.0, 0));
        let mut p = plan(&old, &new);
        p.step(0.02);
        new.items[0].rect = rect(300.0, 960.0, 80.0, 30.0);
        p.aim(&old, &new);
        play(&mut p, |_| {});
        assert_eq!(p.legs[0].seat(Some(old.items[0].rect), Some(new.items[0].rect)), new.items[0].rect);
    }
}
