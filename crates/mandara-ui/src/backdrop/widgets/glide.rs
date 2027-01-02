//! How desktop widgets get from one arrangement to the next: a look applied,
//! a widget added, moved, restyled or removed, a bar that now takes another
//! edge. What is on both desktops glides from where it is to its new place
//! and size; what is new rises in and what is gone sinks away.
//!
//! Every widget is painted once, where it will be. Its planes are then shown
//! elsewhere, smaller and fainter by the compositor, until they are there: a
//! frame on the way paints nothing.

use std::mem::Discriminant;

use mandara_core::shm_canvas::{SCALE_DENOMINATOR, View};
use mandara_core::{SpringConfig, SpringValue};
use smallvec::SmallVec;

use super::*;

/// The way to a new place.
const WAY: SpringConfig = SpringConfig::new(150.0, 21.0, 1.0);
/// What is left of a way that can't be seen, physical px, and of a size.
const WAY_REST_PX: f32 = 0.4;
const SIZE_REST: f32 = 0.002;
/// How far below its place a widget rises from, and sinks to, logical px,
/// and how much smaller it is there.
const RISE_PX: f32 = 14.0;
const SINK_PX: f32 = 10.0;
const SHRINK: f32 = 0.04;
/// How long it takes to appear, and to go; and, when one look of a widget
/// becomes another on the way, when the new one begins.
const FADE_IN_S: f32 = 0.30;
const FADE_OUT_S: f32 = 0.22;
const HAND_OVER_S: f32 = 0.08;
/// One after the other: each of those that stay, and each new one, which
/// wait until the others are on their way.
const NEXT_S: f32 = 0.03;
const ARRIVE_S: f32 = 0.14;
const NEXT_ARRIVAL_S: f32 = 0.05;
/// A widget changed again this soon is being edited (a slider is dragged):
/// it shows at once.
const EDITED_AGAIN: Duration = Duration::from_millis(600);
/// The most a widget grows or shrinks into another.
const SIZES: (f32, f32) = (0.4, 2.5);

/// The planes of a widget on its way out, by where it was in the list.
fn ghost_planes(i: usize) -> (usize, usize) {
    planes(ranges::MAX_WIDGETS + i)
}

/// Those of the wallpaper's own clock.
fn clock_ghost_planes() -> [usize; 3] {
    let ((a, b), (c, _)) = (ghost_planes(ranges::MAX_WIDGETS), ghost_planes(ranges::MAX_WIDGETS + 1));
    [a, b, c]
}

/// A plane as it was painted: where, and how large its picture is (a soft
/// one is small, and shown larger).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Piece {
    pub plane: usize,
    pub rect: Rect,
    pub buffer: (u32, u32),
}

impl Piece {
    fn whole(plane: usize, rect: Rect) -> Self {
        Self { plane, rect, buffer: (rect.w, rect.h) }
    }
}

fn pieces(planes: (usize, usize), rects: (Rect, Rect)) -> [Piece; 2] {
    [Piece::whole(planes.0, rects.0), Piece::whole(planes.1, rects.1)]
}

/// The clock among the wallpaper's own layers: a widget in all but name, and
/// it goes its ways like one.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockShown {
    /// What it looks like, wherever it is and however large.
    pub look: u64,
    /// Its box, physical px.
    pub outer: Box4,
    pub pieces: [Piece; 3],
}

/// A widget's box: physical `x, y, w, h`.
pub type Box4 = (f32, f32, f32, f32);

fn middle(b: Box4) -> (f32, f32) {
    (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0)
}

/// One length for its size, whatever its proportions.
fn extent(b: Box4) -> f32 {
    (b.2 * b.3).max(1.0).sqrt()
}

/// Where planes are shown instead of where they were painted.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Pose {
    by: (f32, f32),
    scale: f32,
    alpha: f32,
}

impl Pose {
    const REST: Self = Self { by: (0.0, 0.0), scale: 1.0, alpha: 1.0 };

    fn of(self, b: Box4) -> Box4 {
        let (cx, cy) = middle(b);
        let (w, h) = (b.2 * self.scale, b.3 * self.scale);
        (cx + self.by.0 - w / 2.0, cy + self.by.1 - h / 2.0, w, h)
    }

    /// Shows `pieces` (the planes of a widget in the box `outer`) so; at
    /// rest, where and as large as they were painted.
    fn show(self, host: &mut impl Planes, id: u32, pieces: &[Piece], outer: Box4, scale120: u32) {
        let (cx, cy) = middle(outer);
        let k = scale120 as f32 / SCALE_DENOMINATOR as f32;
        for &Piece { plane, rect: r, buffer } in pieces {
            if r.is_empty() || !host.is_mapped(id, plane) {
                continue;
            }
            let view = (self.by != (0.0, 0.0) || self.scale != 1.0).then(|| {
                let x = cx + self.by.0 + (r.x as f32 - cx) * self.scale;
                let y = cy + self.by.1 + (r.y as f32 - cy) * self.scale;
                let side = |v: u32| ((v as f32 * self.scale / k).round() as i32).max(1);
                View { source: (0.0, 0.0, f64::from(buffer.0), f64::from(buffer.1)), dest: ((x / k).round() as i32, (y / k).round() as i32, side(r.w), side(r.h)) }
            });
            host.set_view(id, plane, view);
            host.set_alpha(id, plane, self.alpha);
        }
    }
}

/// Coming or going, `0.0` – `1.0` over `lasts` seconds.
#[derive(Copy, Clone, Debug)]
struct Fade {
    age: f32,
    lasts: f32,
    out: bool,
}

/// A widget on its way.
pub(super) struct Glide {
    x: SpringValue<f32>,
    y: SpringValue<f32>,
    /// Its size less one.
    size: SpringValue<f32>,
    fade: Option<Fade>,
    wait: f32,
}

impl Glide {
    /// From `by` beside its place and `scale` times its size.
    fn from(by: (f32, f32), scale: f32, wait: f32) -> Self {
        let way = WAY.for_a_way_of(by.0.hypot(by.1));
        let spring = |v: f32, rest: f32| {
            let mut s = SpringValue::new(v, way).with_rest_epsilon(rest);
            s.set_target(0.0);
            s
        };
        Self { x: spring(by.0, WAY_REST_PX), y: spring(by.1, WAY_REST_PX), size: spring(scale - 1.0, SIZE_REST), fade: None, wait }
    }

    /// From the box `shown` to the box `now`. `hands_over`: what was there
    /// looked otherwise, and fades out on the way.
    fn between(shown: Box4, now: Box4, hands_over: bool, wait: f32) -> Self {
        let ((ax, ay), (bx, by)) = (middle(shown), middle(now));
        let mut it = Self::from((ax - bx, ay - by), (extent(shown) / extent(now)).clamp(SIZES.0, SIZES.1), wait);
        it.fade = hands_over.then_some(Fade { age: -HAND_OVER_S, lasts: FADE_IN_S, out: false });
        it
    }

    /// Up and into sight.
    fn rises(k: f32, wait: f32) -> Self {
        let mut it = Self::from((0.0, RISE_PX * k), 1.0 - SHRINK, wait);
        it.fade = Some(Fade { age: 0.0, lasts: FADE_IN_S, out: false });
        it
    }

    /// Where it is, out of sight: what it becomes takes it along.
    fn hands_over(wait: f32) -> Self {
        Self { fade: Some(Fade { age: 0.0, lasts: FADE_IN_S, out: true }), ..Self::from((0.0, 0.0), 1.0, wait) }
    }

    /// Down and out of sight.
    fn away(k: f32) -> Self {
        let mut it = Self::from((0.0, 0.0), 1.0, 0.0);
        it.y.set_target(SINK_PX * k);
        it.size.set_target(-SHRINK);
        it.fade = Some(Fade { age: 0.0, lasts: FADE_OUT_S, out: true });
        it
    }

    fn pose(&self) -> Pose {
        let alpha = self.fade.map_or(1.0, |f| {
            let t = (f.age / f.lasts).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            if f.out { 1.0 - t } else { t }
        });
        Pose { by: (self.x.value(), self.y.value()), scale: 1.0 + self.size.value(), alpha }
    }

    /// Its place is `by` from where it was: it goes on from where it is.
    fn shift(&mut self, by: (f32, f32)) {
        self.x.shift(by.0);
        self.y.shift(by.1);
    }

    /// `true` until it is there.
    fn step(&mut self, dt: f32) -> bool {
        let speed = mandara_core::spring::time_scale();
        if self.wait > 0.0 {
            self.wait -= dt * speed;
            return true;
        }
        let mut moving = [&mut self.x, &mut self.y, &mut self.size].into_iter().fold(false, |m, s| s.step_tuned(dt) | m);
        if let Some(f) = self.fade.as_mut() {
            f.age += dt * speed;
            if f.age < f.lasts {
                moving = true;
            } else if f.out {
                // Out of sight: whatever is left of its way isn't seen.
                return false;
            } else {
                self.fade = None;
            }
        }
        moving
    }
}

/// How a widget that isn't painted yet comes to its place.
#[derive(Copy, Clone, Debug)]
pub(super) enum Arrival {
    /// It is new.
    Rises { wait: f32 },
    /// It was there, or one of its kind: in this box, looking otherwise.
    /// `hands_over`: the planes of that one fade out on the way.
    From { shown: Box4, hands_over: bool, wait: f32 },
}

/// What a [`Ghost`] turns into.
#[derive(Clone, Debug, PartialEq)]
enum Becomes {
    /// The widget of this name.
    Widget(String),
    /// The wallpaper's own clock.
    Clock,
}

/// The planes of a widget that is gone, or has another look now.
pub(super) struct Ghost {
    pieces: SmallVec<[Piece; 3]>,
    outer: Box4,
    behind: bool,
    envelope: Rect,
    glide: Glide,
    /// It goes with this one.
    becomes: Option<Becomes>,
}

/// The wallpaper's own clock, where it is and where it was before.
#[derive(Default)]
struct ClockWay {
    shown: Option<ClockShown>,
    /// When it last changed.
    changed: Option<Instant>,
    glide: Option<Glide>,
    /// What it was, or the clock that is gone.
    ghost: Option<Ghost>,
    /// It came or went just now: a clock among the widgets may be the same.
    fresh: bool,
}

impl ClockWay {
    /// The box it is seen in now.
    fn seen(&self) -> Option<Box4> {
        let shown = self.shown.as_ref()?;
        Some(self.glide.as_ref().map_or(Pose::REST, |g| g.pose()).of(shown.outer))
    }
}

/// What [`OutWidgets`] keeps of its widgets' ways.
#[derive(Default)]
pub(super) struct Ways {
    ghosts: Vec<Ghost>,
    clock: ClockWay,
    /// Nothing glides now: the whole desktop changes (a wallpaper's
    /// transition takes a picture of it).
    pub still: bool,
    /// The output the widgets were last arranged on: on another everything is
    /// elsewhere, and a first arrangement comes from nowhere.
    on: Option<((u32, u32), u32)>,
    stepped: Option<Instant>,
    /// A widget that held scratch memory was let go of.
    freed: bool,
}

/// The state's part: see [`super::State`].
#[derive(Default)]
pub(super) struct Way {
    kind: Option<Discriminant<WidgetKind>>,
    look: u64,
    /// When its look last changed.
    pub(super) changed: Option<Instant>,
    arrival: Option<Arrival>,
    glide: Option<Box<Glide>>,
}

/// [`content_key`] without where it is anchored, which changes little of what
/// is seen: the two needn't fade into each other.
fn look_key(w: &DesktopWidget) -> u64 {
    let place = &w.place;
    key((cache_key::debug(&w.kind), place.opacity.to_bits(), place.rotation.to_bits(), place.flip_x, place.flip_y))
}

fn is_clock(kind: Discriminant<WidgetKind>) -> bool {
    kind == std::mem::discriminant(&WidgetKind::Clock(Default::default()))
}

impl Way {
    pub fn of(w: &DesktopWidget) -> Self {
        Self { kind: Some(std::mem::discriminant(&w.kind)), look: look_key(w), ..Self::default() }
    }
}

impl Ways {
    /// Everything was taken off the desktop.
    pub fn forget(&mut self) {
        self.ghosts.clear();
        self.clock = ClockWay::default();
    }
}

impl State {
    /// The box it is seen in now.
    fn seen(&self) -> Box4 {
        self.way.glide.as_ref().map_or(Pose::REST, |g| g.pose()).of(self.outer)
    }

    /// It is laid out where it will be; `before`: its box until then, if it
    /// only moved. Sends it on its way there.
    pub(super) fn lands(&mut self, before: Option<Box4>, scale120: u32) {
        let now = self.outer;
        match self.way.arrival.take() {
            Some(Arrival::Rises { wait }) => {
                let k = scale120 as f32 / SCALE_DENOMINATOR as f32;
                self.way.glide = Some(Box::new(Glide::rises(k, wait)));
            }
            Some(Arrival::From { shown, hands_over, wait }) => {
                self.way.glide = Some(Box::new(Glide::between(shown, now, hands_over, wait)));
            }
            None => {
                let Some(before) = before else { return };
                let by = (before.0 - now.0, before.1 - now.1);
                match self.way.glide.as_mut() {
                    Some(glide) => glide.shift(by),
                    None => self.way.glide = Some(Box::new(Glide::from(by, 1.0, 0.0))),
                }
            }
        }
    }
}

impl OutWidgets {
    /// Something is on its way.
    pub fn gliding(&self) -> bool {
        self.clock_glides() || !self.ways.ghosts.is_empty() || self.states.iter().any(|st| st.way.glide.is_some())
    }

    /// A widget is shown, or fades out.
    pub fn any(&self) -> bool {
        self.ways.clock.ghost.is_some() || !self.ways.ghosts.is_empty() || self.states.iter().any(|st| !st.id.is_empty())
    }

    /// The wallpaper's own clock is on its way, or something that was it.
    pub fn clock_glides(&self) -> bool {
        self.ways.clock.glide.is_some() || self.ways.clock.ghost.is_some()
    }

    /// Before the wallpaper's own clock is painted as `next`: sends it on its
    /// way there from where it is. `true` when its planes are given away to
    /// what it was: all of `next` is to be painted. Before the widgets are
    /// arranged, of which one may become it, or it one.
    pub fn clock_goes(&mut self, host: &mut impl Planes, o: &OutputCx<'_>, next: Option<ClockShown>, visible: bool) -> bool {
        let clock = &mut self.ways.clock;
        clock.fresh = false;
        if clock.shown.is_none() && next.is_none() {
            return false;
        }
        let may = visible && !self.ways.still && self.ways.on == Some((o.physical, o.scale120)) && !mandara_core::spring::motion_profile().reduce;
        let drop = |ghost: Option<Ghost>, host: &mut _| {
            for piece in ghost.into_iter().flat_map(|g| g.pieces) {
                Planes::remove_plane(host, o.id, piece.plane);
            }
        };
        if !may {
            drop(clock.ghost.take(), host);
            if clock.glide.take().is_some() && let Some(shown) = &clock.shown {
                Pose::REST.show(host, o.id, &shown.pieces, shown.outer, o.scale120);
            }
            clock.shown = next;
            return false;
        }
        if clock.shown == next {
            return false;
        }
        let seen = clock.seen();
        let was = std::mem::replace(&mut clock.shown, next);
        if clock.glide.is_none() && clock.ghost.is_none() {
            self.ways.stepped = None;
        }
        let k = o.scale120 as f32 / SCALE_DENOMINATOR as f32;
        let fades = host.supports_alpha();
        let ghost = |host: &mut _, was: ClockShown, glide: Glide, becomes: Option<Becomes>| {
            let mut pieces: SmallVec<[Piece; 3]> = SmallVec::from_slice(&was.pieces);
            for (piece, aside) in pieces.iter_mut().zip(clock_ghost_planes()) {
                Planes::swap_planes(host, o.id, piece.plane, aside);
                piece.plane = aside;
            }
            let envelope = pieces.iter().fold(Rect::default(), |r, p| r.union(&p.rect));
            Some(Ghost { pieces, outer: was.outer, behind: true, envelope, glide, becomes })
        };
        match (was, seen, &clock.shown) {
            (Some(was), Some(seen), Some(now)) => {
                // (A minute went by, or its ink changed: it is where it was.)
                if (was.look, was.outer) == (now.look, now.outer) {
                    return false;
                }
                let edited = clock.changed.replace(Instant::now()).is_some_and(|at| at.elapsed() < EDITED_AGAIN);
                let same = was.look == now.look || edited || !fades;
                let mut glide = Glide::between(seen, now.outer, !same, 0.0);
                if same && let Some(before) = &clock.glide {
                    (glide.fade, glide.wait) = (before.fade, before.wait);
                }
                clock.glide = Some(glide);
                if !same {
                    drop(clock.ghost.take(), host);
                    clock.ghost = ghost(host, was, Glide::hands_over(0.0), Some(Becomes::Clock));
                }
                !same
            }
            (Some(was), Some(seen), None) if fades => {
                drop(clock.ghost.take(), host);
                let (from, to) = (middle(seen), middle(was.outer));
                let mut glide = Glide::away(k);
                glide.shift((from.0 - to.0, from.1 - to.1));
                clock.glide = None;
                clock.ghost = ghost(host, was, glide, None);
                clock.fresh = true;
                true
            }
            (None, _, Some(_)) if fades => {
                clock.glide = Some(Glide::rises(k, ARRIVE_S));
                clock.fresh = true;
                false
            }
            _ => {
                clock.glide = None;
                false
            }
        }
    }

    #[cfg(test)]
    pub fn forget_clock_edits(&mut self) {
        self.ways.clock.changed = None;
    }

    /// Whether the widgets may move to their places from now on.
    pub fn keep_still(&mut self, still: bool) {
        self.ways.still = still;
    }

    /// Everything is where it belongs, at once.
    fn settle(&mut self, host: &mut impl Planes, id: u32, scale120: u32) {
        self.drop_ghosts(host, id);
        for (i, st) in self.states.iter_mut().enumerate() {
            st.way.arrival = None;
            if st.way.glide.take().is_some() {
                Pose::REST.show(host, id, &pieces(planes(i), (st.rect, st.live_rect)), st.outer, scale120);
            }
        }
    }

    /// Whether [`Self::arrange`] let go of scratch memory, once.
    pub(super) fn took_scratch(&mut self) -> bool {
        std::mem::take(&mut self.ways.freed)
    }

    fn drop_ghosts(&mut self, host: &mut impl Planes, id: u32) {
        for piece in self.ways.ghosts.drain(..).flat_map(|ghost| ghost.pieces) {
            host.remove_plane(id, piece.plane);
        }
    }

    /// Before the widgets of `scene` (with the [`content_key`]s `cfgs`) are
    /// painted: finds each one that is there already, gives it its planes,
    /// and sends off those that are gone. `true` when widgets may glide.
    pub(super) fn arrange(&mut self, host: &mut impl Planes, o: &OutputCx<'_>, scene: &WidgetScene, cfgs: &[Option<u64>], visible: bool) -> bool {
        let on = Some((o.physical, o.scale120));
        let known = std::mem::replace(&mut self.ways.on, on) == on;
        let reduced = mandara_core::spring::motion_profile().reduce;
        if !known || self.ways.still || reduced || !(visible || scene.items.is_empty()) {
            self.settle(host, o.id, o.scale120);
            return false;
        }
        let same = |st: &State, i: usize| match cfgs.get(i).copied().flatten() {
            Some(cfg) => st.cfg == cfg && scene.items[i].id == st.id,
            None => st.id.is_empty(),
        };
        if self.states.len() >= cfgs.len() && self.states.iter().enumerate().all(|(i, st)| same(st, i)) {
            return true;
        }
        self.drop_ghosts(host, o.id);
        self.ways.freed = self.states.iter().enumerate().any(|(i, st)| !same(st, i) && st.scratch() > 0);
        let now = Instant::now();
        let k = o.scale120 as f32 / SCALE_DENOMINATOR as f32;
        let mut old: Vec<Option<State>> = std::mem::take(&mut self.states).into_iter().map(|st| (!st.id.is_empty()).then_some(st)).collect();
        // Who is who: the widget itself, else one of its kind.
        let mut was: SmallVec<[Option<usize>; super::ranges::MAX_WIDGETS]> = SmallVec::from_elem(None, cfgs.len());
        for by_id in [true, false] {
            for (i, w) in scene.items.iter().enumerate().take(cfgs.len()) {
                if cfgs[i].is_none() || was[i].is_some() {
                    continue;
                }
                let kind = Some(std::mem::discriminant(&w.kind));
                was[i] = (0..old.len()).find(|j| !was.contains(&Some(*j)) && old[*j].as_ref().is_some_and(|st| st.way.kind == kind && (!by_id || st.id == w.id)));
            }
        }
        let fades = host.supports_alpha();
        // Every widget that leaves its planes puts them aside first, so that
        // another may take its place.
        let stays = |i: usize, j: usize, st: &State| i == j && (Some(st.cfg) == cfgs[i] && st.id == scene.items[i].id);
        // Its planes show the new one at once.
        let direct = |st: &State, i: usize| !fades || st.way.look == look_key(&scene.items[i]) || st.way.changed.is_some_and(|at| now.saturating_duration_since(at) < EDITED_AGAIN);
        for (j, st) in old.iter().enumerate() {
            let Some(st) = st else { continue };
            let to = was.iter().position(|w| *w == Some(j));
            if !to.is_some_and(|i| stays(i, j, st) || (i == j && direct(st, i))) {
                let (from, aside) = (planes(j), ghost_planes(j));
                host.swap_planes(o.id, from.0, aside.0);
                host.swap_planes(o.id, from.1, aside.1);
            }
        }
        self.states.resize_with(cfgs.len(), State::default);
        let (mut moved, mut new) = (0, 0);
        for (i, w) in scene.items.iter().enumerate().take(cfgs.len()) {
            let Some(cfg) = cfgs[i] else { continue };
            let fresh = |arrival: Option<Arrival>, changed: Option<Instant>| State { id: w.id.clone(), cfg, way: Way { arrival, changed, ..Way::of(w) }, ..State::default() };
            let Some((j, st)) = was[i].and_then(|j| Some((j, old[j].take()?))) else {
                // The clock that was among the wallpaper's layers is this one.
                let clock = &mut self.ways.clock;
                if matches!(w.kind, WidgetKind::Clock(_))
                    && clock.fresh
                    && let Some(ghost) = clock.ghost.as_mut().filter(|g| g.becomes.is_none())
                {
                    clock.fresh = false;
                    let shown = ghost.glide.pose().of(ghost.outer);
                    ghost.glide = Glide::hands_over(0.0);
                    ghost.becomes = Some(Becomes::Widget(w.id.clone()));
                    self.states[i] = fresh(Some(Arrival::From { shown, hands_over: true, wait: 0.0 }), Some(now));
                    continue;
                }
                let arrival = fades.then_some(Arrival::Rises { wait: ARRIVE_S + new as f32 * NEXT_ARRIVAL_S });
                new += 1;
                self.states[i] = fresh(arrival, None);
                continue;
            };
            let take = |host: &mut _| {
                let (to, aside) = (planes(i), ghost_planes(j));
                Planes::swap_planes(host, o.id, aside.0, to.0);
                Planes::swap_planes(host, o.id, aside.1, to.1);
            };
            if st.cfg == cfg && st.id == w.id {
                if i != j {
                    take(host);
                }
                self.states[i] = st;
                continue;
            }
            let painted = !(st.rect.is_empty() && st.live_rect.is_empty());
            let (shown, direct) = (st.seen(), direct(&st, i));
            let arrival = painted.then_some(Arrival::From { shown, hands_over: !direct, wait: moved as f32 * NEXT_S });
            if direct {
                if i != j {
                    take(host);
                }
            } else {
                moved += 1;
                self.ways.ghosts.push(Ghost {
                    pieces: SmallVec::from_slice(&pieces(ghost_planes(j), (st.rect, st.live_rect))),
                    outer: st.outer,
                    behind: st.behind,
                    envelope: st.envelope,
                    glide: Glide::hands_over(moved as f32 * NEXT_S),
                    becomes: Some(Becomes::Widget(w.id.clone())),
                });
            }
            self.states[i] = fresh(arrival, Some(now));
        }
        // What nobody took is gone.
        for (j, st) in old.into_iter().enumerate() {
            let Some(st) = st else { continue };
            if !fades {
                let (a, b) = ghost_planes(j);
                host.remove_plane(o.id, a);
                host.remove_plane(o.id, b);
                continue;
            }
            let seen = st.seen();
            let (from, to) = (middle(seen), middle(st.outer));
            let mut glide = Glide::away(k);
            glide.shift((from.0 - to.0, from.1 - to.1));
            let mut becomes = None;
            // A clock here goes on as the one among the wallpaper's layers.
            let clock = &mut self.ways.clock;
            if clock.fresh
                && st.way.kind.is_some_and(is_clock)
                && let Some(shown) = &clock.shown
            {
                clock.fresh = false;
                clock.glide = Some(Glide::between(seen, shown.outer, true, 0.0));
                (glide, becomes) = (Glide::hands_over(0.0), Some(Becomes::Clock));
            }
            let pieces = SmallVec::from_slice(&pieces(ghost_planes(j), (st.rect, st.live_rect)));
            self.ways.ghosts.push(Ghost { pieces, outer: st.outer, behind: st.behind, envelope: st.envelope, glide, becomes });
        }
        self.ways.stepped = None;
        true
    }

    /// The planes of what fades out, under the others.
    pub(super) fn stack_ghosts(&self, layers: &mut Layers) {
        for ghost in self.ways.clock.ghost.iter().chain(&self.ways.ghosts) {
            let list = if ghost.behind { &mut layers.behind } else { &mut layers.front };
            list.extend(ghost.pieces.iter().map(|piece| piece.plane));
            if ghost.behind {
                layers.reach = layers.reach.union(&ghost.envelope);
            }
        }
    }

    /// Shows everything that is on its way where it is now.
    pub(super) fn show_ways(&self, host: &mut impl Planes, id: u32, scale120: u32) {
        for (i, st) in self.states.iter().enumerate() {
            if let Some(glide) = &st.way.glide {
                glide.pose().show(host, id, &pieces(planes(i), (st.rect, st.live_rect)), st.outer, scale120);
            }
        }
        let clock = &self.ways.clock;
        if let (Some(glide), Some(shown)) = (&clock.glide, &clock.shown) {
            glide.pose().show(host, id, &shown.pieces, shown.outer, scale120);
        }
        for ghost in clock.ghost.iter().chain(&self.ways.ghosts) {
            let mut pose = ghost.glide.pose();
            let seen = ghost.becomes.as_ref().and_then(|it| match it {
                Becomes::Widget(name) => self.states.iter().find(|st| st.id == *name).map(State::seen),
                Becomes::Clock => clock.seen(),
            });
            if let Some(seen) = seen {
                // In the middle of the one it becomes, and as large.
                let ((ax, ay), (bx, by)) = (middle(seen), middle(ghost.outer));
                pose.by = (ax - bx, ay - by);
                pose.scale = (extent(seen) / extent(ghost.outer)).clamp(SIZES.0, SIZES.1);
            }
            pose.show(host, id, &ghost.pieces, ghost.outer, scale120);
        }
    }

    /// A frame of whatever is on its way, `true` until all of it is there.
    pub fn step_glides(&mut self, host: &mut impl Planes, id: u32, scale120: u32, now: Instant) -> bool {
        if !self.gliding() {
            return false;
        }
        let dt = self.ways.stepped.replace(now).map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32());
        let mut stays = |ghost: &mut Ghost| {
            let on = ghost.glide.step(dt);
            if !on {
                for piece in &ghost.pieces {
                    host.remove_plane(id, piece.plane);
                }
            }
            on
        };
        self.ways.ghosts.retain_mut(&mut stays);
        let clock = &mut self.ways.clock;
        if clock.ghost.as_mut().is_some_and(|ghost| !stays(ghost)) {
            clock.ghost = None;
        }
        if clock.glide.as_mut().is_some_and(|glide| !glide.step(dt)) {
            clock.glide = None;
            if let Some(shown) = &clock.shown {
                Pose::REST.show(host, id, &shown.pieces, shown.outer, scale120);
            }
        }
        for (i, st) in self.states.iter_mut().enumerate() {
            if st.way.glide.as_mut().is_some_and(|glide| !glide.step(dt)) {
                st.way.glide = None;
                Pose::REST.show(host, id, &pieces(planes(i), (st.rect, st.live_rect)), st.outer, scale120);
            }
        }
        self.show_ways(host, id, scale120);
        self.gliding()
    }
}
