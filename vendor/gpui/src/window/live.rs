//! Mandara patch 25: shapes that move between two draws.
//!
//! A meter in a panel moves with every refresh of the screen while nothing
//! around it changes. Drawing the window for it lays out and paints the whole
//! panel again, several milliseconds for a few rounded bars. [`Window::paint_live`]
//! paints such quads, shadows, icons and pictures in a layer of their own and keeps
//! the closure that did. On the next frames only those are painted again,
//! straight into the finished scene, and the scene is presented. Anything else
//! that changes draws the window as usual, which paints them too.

use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use collections::FxHashSet;
use smallvec::SmallVec;

use super::{Frame, Window};
use crate::{App, Bounds, ContentMask, DrawPhase, EdgeFadeChain, EdgeFadeId, EntityId, Pixels, ScaledPixels, Scene, scene::{PaintOperation, Primitive, PrimitiveKind}, text_guard::TextGuard};

/// Paints the shapes inside the bounds it is given. `false` once they stand
/// still: their view is then drawn again as usual.
pub type LivePaint = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App) -> bool>;

/// How many of the last refreshes tell the screen's rate, and the longest
/// time between two of them that still counts as one.
const GAPS: usize = 15;
const LONGEST_GAP: Duration = Duration::from_millis(100);

/// The time between two refreshes of the window's screen, from those that
/// moved live quads.
#[derive(Default)]
pub(crate) struct Refresh {
    last: Option<Instant>,
    /// In microseconds; 0 where none was seen yet.
    gaps: [u32; GAPS],
    next: usize,
}

impl Refresh {
    /// Another refresh, `now`.
    fn tick(&mut self, now: Instant) {
        let gap = self.last.replace(now).map(|last| now.saturating_duration_since(last));
        if let Some(gap) = gap.filter(|gap| *gap <= LONGEST_GAP) {
            self.gaps[self.next] = (gap.as_micros() as u32).max(1);
            self.next = (self.next + 1) % GAPS;
        }
    }

    /// Every how many refreshes comes closest to `every`. A whole number of
    /// them keeps the motion even, which a fixed time can't on a screen
    /// whose rate isn't a multiple of it.
    fn steps(&self, every: Duration) -> u32 {
        let mut gaps = self.gaps;
        gaps.sort_unstable();
        let seen = &gaps[gaps.partition_point(|gap| *gap == 0)..];
        let Some(middle) = seen.get(seen.len() / 2) else { return 1 };
        // Their mean, without the late frames and the ones they push together.
        let usual = seen.iter().filter(|gap| (middle / 2..=middle * 3 / 2).contains(gap));
        let (sum, count) = usual.fold((0u32, 0u32), |(sum, count), gap| (sum + gap, count + 1));
        let steps = every.as_micros() as f64 * f64::from(count) / f64::from(sum);
        // A little under a half goes up, so that 90 Hz isn't on the fence.
        ((steps + 0.55) as u32).max(1)
    }
}

/// Runs of one kind of shape that need no allocation. A meter is one run, a
/// weather sky about six.
const RUNS_INLINE: usize = 2;

/// Shapes of one kind that were painted one after another and stay together
/// when the scene is sorted.
#[derive(Clone, Copy, Debug)]
struct Run {
    kind: PrimitiveKind,
    /// The first one among the live shapes' operations, and how many follow
    /// one another.
    operation: usize,
    len: usize,
    /// The place of the first among the shapes of its kind: as inserted,
    /// then (in a finished scene) as sorted.
    first: usize,
}

/// Live shapes of a frame.
#[derive(Clone)]
pub(crate) struct LiveQuads {
    /// `None` once they stand still.
    paint: Option<LivePaint>,
    view: EntityId,
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
    /// Mandara patch: scroll edge-fade chain active when the live quads were painted.
    edge_fade: EdgeFadeChain<Pixels>,
    opacity: f32,
    /// Icons keep the ink and the edge the guard gives them.
    text_guard: Option<TextGuard>,
    every: Duration,
    /// Refreshes since they were painted.
    waited: u32,
    /// Their primitives among the scene's paint operations.
    operations: Range<usize>,
    runs: SmallVec<[Run; RUNS_INLINE]>,
}

/// How many shapes of each kind that can be live a scene holds.
#[derive(Clone, Copy)]
struct Counts {
    shadows: usize,
    quads: usize,
    icons: usize,
    pictures: usize,
}

impl Frame {
    /// Finds the live shapes in the scene that is about to be sorted: those
    /// of a run share an order (and a texture), so they stay together.
    pub(super) fn place_live(&mut self) {
        for run in self.live.iter_mut().flat_map(|live| &mut live.runs) {
            run.first = self.scene.sorted_place(run.kind, run.first);
        }
    }
}

impl Window {
    /// Paints shapes that move on their own within `bounds`, over what was
    /// painted before and under what comes after. While `paint` returns true
    /// it is called again on every refresh of the screen, or on every second,
    /// third and so on, whichever comes closest to `every`, without drawing
    /// anything else of the window. It may paint quads, drop shadows,
    /// tinted icons and pictures inside `bounds`, in layers of their own where one goes over
    /// another, always the same ones in the same order (quads alone may be
    /// fewer than when the view was drawn). When it paints something else or
    /// returns false, its view is drawn again. Nothing is called while
    /// `bounds` are scrolled out of view.
    pub fn paint_live(&mut self, bounds: Bounds<Pixels>, every: Duration, paint: LivePaint, cx: &mut App) {
        let (mask, edge_fade, opacity, text_guard, view) = (self.content_mask(), self.edge_fade(), self.element_opacity(), self.text_guard, self.current_view());
        if bounds.intersect(&mask.bounds).is_empty() {
            return;
        }
        let live = self.paint_layer(bounds, |window| {
            let (start, before) = (window.next_frame.scene.len(), window.next_frame.scene.counts());
            window.next_frame.scene.keep_clipped = true;
            let moves = paint(bounds, window, cx);
            window.next_frame.scene.keep_clipped = false;
            let operations = start..window.next_frame.scene.len();
            let runs = moves.then(|| window.next_frame.scene.runs(operations.clone(), before)).flatten()?;
            Some(LiveQuads { paint: Some(paint), view, bounds, mask, edge_fade, opacity, text_guard, every, waited: 0, operations, runs })
        });
        if let Some(live) = live {
            self.next_frame.live.push(live);
            self.wait_for_live();
        }
    }

    /// Copies a reused part of the last scene, live quads and all.
    pub(super) fn replay_live(&mut self, range: Range<usize>, live: Range<usize>) {
        let (next, last) = (&mut self.next_frame, &self.rendered_frame);
        let mut at = range.start;
        for quads in &last.live[live] {
            next.scene.replay(at..quads.operations.start, &last.scene);
            let (start, before) = (next.scene.len(), next.scene.counts());
            next.scene.keep_clipped = true;
            next.scene.replay(quads.operations.clone(), &last.scene);
            next.scene.keep_clipped = false;
            at = quads.operations.end;
            // One that ended keeps its place, so that later ranges hold.
            let operations = start..next.scene.len();
            let runs = next.scene.runs(operations.clone(), before);
            let paint = quads.paint.clone().filter(|_| runs.is_some());
            next.live.push(LiveQuads { paint, operations, runs: runs.unwrap_or_default(), ..quads.clone() });
        }
        next.scene.replay(at..range.end, &last.scene);
    }

    /// Asks for the next refresh, once however many live quads there are.
    fn wait_for_live(&mut self) {
        if !self.live_waits.replace(true) {
            self.on_next_frame(|window, cx| {
                window.live_waits.set(false);
                window.move_live(cx);
            });
        }
    }

    /// Paints the live quads whose turn it is into the last scene. In a
    /// window that is about to be drawn as well: the views it reuses take
    /// them from there.
    fn move_live(&mut self, cx: &mut App) {
        if !self.live_moves() {
            return;
        }
        self.live_refresh.tick(Instant::now());
        let mut all = std::mem::take(&mut self.rendered_frame.live);
        let mut ended: FxHashSet<EntityId> = FxHashSet::default();
        let mut painted = false;
        for live in &mut all {
            live.waited += 1;
            let Some(paint) = live.paint.clone().filter(|_| live.waited >= self.live_refresh.steps(live.every)) else { continue };
            live.waited = 0;
            debug_assert_eq!(self.next_frame.scene.len(), 0);
            let pictures = self.next_frame.painted_images.len();
            self.invalidator.set_phase(DrawPhase::Paint);
            // Mandara patch: restore the scroll edge-fade chain alongside the content mask.
            let moves = self.with_content_mask_and_edge_fade(Some(live.mask.clone()), live.edge_fade.bands(), |window| {
                window.with_element_opacity(Some(live.opacity), |window| {
                    window.with_text_guard(live.text_guard, |window| {
                        window.next_frame.scene.push_layer(Bounds::default());
                        window.next_frame.scene.keep_clipped = true;
                        let moves = paint(live.bounds, window, cx);
                        window.next_frame.scene.keep_clipped = false;
                        moves
                    })
                })
            });
            self.invalidator.set_phase(DrawPhase::None);
            // The last frame lists the pictures already.
            self.next_frame.painted_images.truncate(pictures);
            let scene = &mut self.next_frame.scene;
            if moves && self.rendered_frame.scene.put_live(&live.runs, live.operations.clone(), scene) {
                painted = true;
            } else {
                live.paint = None;
                ended.insert(live.view);
            }
            scene.clear();
            self.current_scene_edge_fade = None;
        }
        self.rendered_frame.live = all;
        for view in ended {
            cx.notify(view);
        }
        if painted {
            self.needs_present.set(true);
        }
        if self.live_moves() {
            if !painted {
                // Nothing changes on this refresh; the next one counts too.
                self.platform_window.wait_for_refresh();
            }
            self.wait_for_live();
        }
    }

    fn live_moves(&self) -> bool {
        self.rendered_frame.live.iter().any(|live| live.paint.is_some())
    }
}

impl Primitive {
    /// What the scene sorts a shape that can be live by, besides its kind.
    fn live_key(&self) -> Option<(PrimitiveKind, u32, u32)> {
        match self {
            Primitive::Shadow(shadow) => Some((PrimitiveKind::Shadow, shadow.order, 0)),
            Primitive::Quad(quad) => Some((PrimitiveKind::Quad, quad.order, 0)),
            Primitive::MonochromeSprite(sprite) => Some((PrimitiveKind::MonochromeSprite, sprite.order, sprite.tile.texture_id.index)),
            Primitive::PolychromeSprite(sprite) => Some((PrimitiveKind::PolychromeSprite, sprite.order, sprite.tile.texture_id.index)),
            _ => None,
        }
    }
}

impl Scene {
    fn counts(&self) -> Counts {
        Counts { shadows: self.shadows.len(), quads: self.quads.len(), icons: self.monochrome_sprites.len(), pictures: self.polychrome_sprites.len() }
    }

    /// The shapes among `operations`, the scene having held `counts` of them
    /// before. `None` when there are none, or some that can't be live.
    fn runs(&self, operations: Range<usize>, mut counts: Counts) -> Option<SmallVec<[Run; RUNS_INLINE]>> {
        let mut runs: SmallVec<[Run; RUNS_INLINE]> = SmallVec::new();
        let mut last = None;
        for (operation, op) in self.paint_operations[operations].iter().enumerate() {
            let PaintOperation::Primitive(primitive) = op else {
                last = None;
                continue;
            };
            let key = primitive.live_key()?;
            let count = match key.0 {
                PrimitiveKind::Shadow => &mut counts.shadows,
                PrimitiveKind::Quad => &mut counts.quads,
                PrimitiveKind::MonochromeSprite => &mut counts.icons,
                _ => &mut counts.pictures,
            };
            match runs.last_mut().filter(|_| last == Some(key)) {
                Some(run) => run.len += 1,
                None => runs.push(Run { kind: key.0, operation, len: 1, first: *count }),
            }
            *count += 1;
            last = Some(key);
        }
        (!runs.is_empty()).then_some(runs)
    }

    /// Where the shape of `kind` inserted as number `first` goes once they are
    /// sorted by their order, which keeps equal ones as they were inserted.
    fn sorted_place(&self, kind: PrimitiveKind, first: usize) -> usize {
        fn place<T, K: Ord>(all: &[T], first: usize, key: impl Fn(&T) -> K) -> usize {
            let Some(own) = all.get(first).map(&key) else { return first };
            let equal = all[..first].iter().filter(|other| key(other) == own).count();
            equal + all.iter().filter(|other| key(other) < own).count()
        }
        match kind {
            PrimitiveKind::Shadow => place(&self.shadows, first, |shadow| shadow.order),
            PrimitiveKind::Quad => place(&self.quads, first, |quad| quad.order),
            PrimitiveKind::MonochromeSprite => place(&self.monochrome_sprites, first, |sprite| (sprite.order, sprite.tile.texture_id.index)),
            _ => place(&self.polychrome_sprites, first, |sprite| (sprite.order, sprite.tile.texture_id.index)),
        }
    }

    /// Whether the scene (one layer, painted live) holds the shapes of `runs`
    /// again, one for one. Quads alone may be fewer.
    fn fits(&self, runs: &[Run], operations: usize) -> bool {
        let painted = &self.paint_operations[1..];
        if let [run] = runs
            && run.kind == PrimitiveKind::Quad
            && run.len == operations
        {
            return !painted.is_empty() && painted.len() <= operations && self.quads.len() == painted.len();
        }
        let mut count = 0;
        let same = runs.iter().all(|run| {
            count += run.len;
            let Some(shapes) = painted.get(run.operation..run.operation + run.len) else { return false };
            let key = |op: &PaintOperation| if let PaintOperation::Primitive(primitive) = op { primitive.live_key().map(|key| (key.0, key.2)) } else { None };
            let first = key(&shapes[0]);
            first.is_some_and(|(kind, _)| kind == run.kind) && shapes.iter().all(|op| key(op) == first)
        });
        same && painted.len() == operations && count == self.shadows.len() + self.quads.len() + self.monochrome_sprites.len() + self.polychrome_sprites.len()
    }

    /// Replaces the live shapes of `runs`, and their `operations`, with those
    /// `painted` now, remapping any scroll edge-fade ids into `self`. Quads
    /// left over take no room. `false`, changing nothing, when they are other
    /// shapes than before.
    fn put_live(&mut self, runs: &[Run], operations: Range<usize>, painted: &Scene) -> bool {
        if runs.is_empty() || !painted.fits(runs, operations.len()) || !self.keeps_textures(runs, painted) {
            return false;
        }
        for run in runs {
            for i in 0..run.len {
                let (at, place) = (operations.start + run.operation + i, run.first + i);
                let shape = match painted.paint_operations.get(1 + run.operation + i) {
                    Some(PaintOperation::Primitive(shape)) => {
                        let mut shape = shape.clone();
                        // Mandara patch: remap fade ids from `painted` into `self` (deduplicated).
                        let fade = shape.edge_fade_id();
                        if fade != EdgeFadeId::NONE {
                            let fade = self.remap_edge_fade_id(fade, painted);
                            shape.set_edge_fade_id(fade);
                        }
                        shape
                    }
                    _ => Primitive::Quad(crate::Quad { bounds: Bounds::<ScaledPixels>::default(), ..self.quads[place] }),
                };
                let shape = match shape {
                    Primitive::Shadow(shadow) => {
                        let kept = &mut self.shadows[place];
                        *kept = crate::Shadow { order: kept.order, ..shadow };
                        Primitive::Shadow(*kept)
                    }
                    Primitive::Quad(quad) => {
                        let kept = &mut self.quads[place];
                        *kept = crate::Quad { order: kept.order, ..quad };
                        Primitive::Quad(*kept)
                    }
                    Primitive::MonochromeSprite(sprite) => {
                        let kept = &mut self.monochrome_sprites[place];
                        *kept = crate::MonochromeSprite { order: kept.order, ..sprite };
                        Primitive::MonochromeSprite(*kept)
                    }
                    Primitive::PolychromeSprite(sprite) => {
                        let kept = &mut self.polychrome_sprites[place];
                        *kept = crate::PolychromeSprite { order: kept.order, ..sprite };
                        Primitive::PolychromeSprite(*kept)
                    }
                    _ => continue,
                };
                self.paint_operations[at] = PaintOperation::Primitive(shape);
            }
        }
        true
    }

    /// Whether every icon and picture of `runs` is still painted from the texture it
    /// was sorted by.
    fn keeps_textures(&self, runs: &[Run], painted: &Scene) -> bool {
        runs.iter().all(|run| {
            let kept = match run.kind {
                PrimitiveKind::MonochromeSprite => self.monochrome_sprites.get(run.first).map(|sprite| sprite.tile.texture_id),
                PrimitiveKind::PolychromeSprite => self.polychrome_sprites.get(run.first).map(|sprite| sprite.tile.texture_id),
                _ => return true,
            };
            let now = match &painted.paint_operations[1 + run.operation] {
                PaintOperation::Primitive(Primitive::MonochromeSprite(sprite)) => Some(sprite.tile.texture_id),
                PaintOperation::Primitive(Primitive::PolychromeSprite(sprite)) => Some(sprite.tile.texture_id),
                _ => None,
            };
            now == kept
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::{AnyView, AnyWindowHandle, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render, StyleRefinement, Styled, TestAppContext, canvas, div, fill, point, px, red, size};

    thread_local! {
        /// How often the meter's view was drawn, and the window around it.
        static RENDERS: Cell<usize> = const { Cell::new(0) };
        static AROUND: Cell<usize> = const { Cell::new(0) };
        /// The height the live quads take, how many there are, and whether
        /// they still move.
        static METER: Cell<(f32, usize, bool)> = const { Cell::new((0.0, 0, true)) };
    }

    /// Three bars that move on their own, between a quad under them and one
    /// over them.
    struct Meter;

    impl Render for Meter {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            RENDERS.set(RENDERS.get() + 1);
            let part = |x: f32| div().absolute().left(px(x)).top_0().w(px(30.0)).h(px(40.0)).bg(red());
            div().relative().size_full().child(part(0.0)).child(
                canvas(|_, _, _| {}, |bounds, _, window, cx| {
                    let paint: LivePaint = Rc::new(|bounds, window, _| {
                        let (h, n, moves) = METER.get();
                        for i in 0..n {
                            window.paint_quad(fill(Bounds::new(point(bounds.left() + px(10.0 * i as f32), bounds.top()), size(px(8.0), px(h))), red()));
                        }
                        moves
                    });
                    window.paint_live(bounds, Duration::ZERO, paint, cx);
                })
                .absolute()
                .left(px(10.0))
                .top_0()
                .w(px(30.0))
                .h(px(40.0)),
            )
            .child(part(20.0).id("over"))
        }
    }

    struct Beside {
        meter: Entity<Meter>,
    }

    impl Render for Beside {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            AROUND.set(AROUND.get() + 1);
            let row = || StyleRefinement::default().w_full().h(px(50.0));
            div().size_full().child(div().h(px(20.0)).w_full().bg(red())).child(AnyView::from(self.meter.clone()).cached(row()))
        }
    }

    fn open(cx: &mut TestAppContext) -> AnyWindowHandle {
        METER.set((5.0, 3, true));
        let window: AnyWindowHandle = cx.add_window(|_, cx| Beside { meter: cx.new(|_| Meter) }).into();
        window.update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        RENDERS.set(0);
        AROUND.set(0);
        window
    }

    /// The live bars' heights, as they are drawn and as they are kept for a
    /// view that is reused, and whether they lie between their neighbours.
    fn bars(window: &Window) -> Vec<f32> {
        let scene = &window.rendered_frame.scene;
        let live = &window.rendered_frame.live[0];
        let first = live.runs[0].first;
        let drawn = &scene.quads[first..first + live.operations.len()];
        let kept: Vec<_> = scene.paint_operations[live.operations.clone()].iter().map(|op| if let PaintOperation::Primitive(Primitive::Quad(q)) = op { *q } else { panic!("a quad") }).collect();
        assert!(drawn.iter().zip(&kept).all(|(a, b)| a.bounds == b.bounds));
        assert!(first >= 2 && first + drawn.len() < scene.quads.len(), "one over them");
        assert!(scene.quads[first - 1].order < drawn[0].order && drawn[drawn.len() - 1].order < scene.quads[first + drawn.len()].order);
        let scale = window.scale_factor();
        drawn.iter().map(|q| q.bounds.size.height.0 / scale).collect()
    }

    /// A refresh of the screen (a window something changed in is drawn then);
    /// how often the meter's view was drawn for it, and the window.
    fn refresh(window: &AnyWindowHandle, cx: &mut TestAppContext) -> (usize, usize) {
        window.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap();
        cx.run_until_parked();
        (RENDERS.take(), AROUND.take())
    }

    #[crate::test]
    fn live_quads_move_without_drawing_their_view(cx: &mut TestAppContext) {
        let window = open(cx);
        for h in [9.0, 30.0, 12.0] {
            METER.set((h, 3, true));
            window.update(cx, |_, window, _| window.needs_present.set(false)).unwrap();
            assert_eq!(refresh(&window, cx), (0, 0));
            assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [h; 3]);
            assert!(window.update(cx, |_, window, _| window.needs_present.get()).unwrap());
        }
        // Fewer of them leave the others without room, and they come back.
        METER.set((9.0, 2, true));
        assert_eq!(refresh(&window, cx), (0, 0));
        assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [9.0, 9.0, 0.0]);
        METER.set((9.0, 3, true));
        assert_eq!(refresh(&window, cx), (0, 0));
        assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [9.0; 3]);
    }

    #[crate::test]
    fn their_view_is_drawn_when_they_stop_or_need_more_room(cx: &mut TestAppContext) {
        let window = open(cx);
        METER.set((9.0, 4, true));
        assert_eq!(refresh(&window, cx), (1, 1), "more quads than it was drawn with");
        assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [9.0; 4]);
        METER.set((9.0, 4, false));
        assert_eq!(refresh(&window, cx), (1, 1), "they stand still");
        assert_eq!(window.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap(), 0, "and ask for no frame");
    }

    /// Each screen gets the even motion closest to the rate asked for.
    #[test]
    fn a_whole_number_of_refreshes_passes_between_two_paints() {
        let steps = |hz: f64, every: u64| {
            let (start, mut refresh) = (Instant::now(), Refresh::default());
            assert_eq!(refresh.steps(Duration::from_micros(every)), 1, "nothing is known yet");
            for i in 0..40u32 {
                // Half a millisecond early or late, and one that took long.
                let off = [0.0005, -0.0005, 0.0003, 0.0][i as usize % 4] + if i == 30 { 0.02 } else { 0.0 };
                refresh.tick(start + Duration::from_secs_f64(1.0 + f64::from(i) / hz + off));
            }
            refresh.steps(Duration::from_micros(every))
        };
        let rates = [(56.0, 1, 2), (60.0, 1, 2), (61.0, 1, 2), (75.0, 1, 3), (100.0, 2, 3), (120.0, 2, 4), (144.0, 2, 5), (165.0, 3, 6), (240.0, 4, 8)];
        for (hz, sixty, thirty) in rates {
            assert_eq!((steps(hz, 16_667), steps(hz, 33_333)), (sixty, thirty), "{hz} Hz");
            assert_eq!(steps(hz, 0), 1, "every refresh");
        }
    }

    /// A bar that is out of sight for now keeps its place.
    #[crate::test]
    fn quads_outside_the_mask_keep_their_places(cx: &mut TestAppContext) {
        let window = open(cx);
        window
            .update(cx, |_, window, _| {
                let mask = ContentMask::rect(Bounds::new(point(px(0.0), px(0.0)), size(px(20.0), px(20.0))));
                let quad = |x: f32| fill(Bounds::new(point(px(x), px(0.0)), size(px(8.0), px(8.0))), red());
                window.invalidator.set_phase(DrawPhase::Paint);
                window.with_content_mask(Some(mask), |window| {
                    window.paint_quad(quad(0.0));
                    window.paint_quad(quad(40.0));
                    assert_eq!(window.next_frame.scene.quads.len(), 1, "as ever");
                    window.next_frame.scene.keep_clipped = true;
                    window.paint_quad(quad(40.0));
                    window.next_frame.scene.keep_clipped = false;
                    assert_eq!(window.next_frame.scene.quads.len(), 2);
                });
                window.invalidator.set_phase(DrawPhase::None);
                window.next_frame.scene.clear();
            })
            .unwrap();
    }

    /// An icon that breathes changes its colour in place, and only that.
    #[crate::test]
    fn live_icons_change_colour_without_drawing_their_view(cx: &mut TestAppContext) {
        const DOT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8"/></svg>"#;
        thread_local! {
            static DRAWS: Cell<usize> = const { Cell::new(0) };
            static ALPHA: Cell<f32> = const { Cell::new(1.0) };
        }
        struct Bolt;
        impl Render for Bolt {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                DRAWS.set(DRAWS.get() + 1);
                let icon = |ink: fn() -> f32| {
                    move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                        let ink = red().opacity(ink());
                        window.paint_svg(bounds, "dot.svg".into(), Some(DOT), crate::TransformationMatrix::unit(), ink, cx).is_ok()
                    }
                };
                let still = canvas(|_, _, _| {}, move |bounds, _, window, cx| assert!(icon(|| 0.5)(bounds, window, cx)));
                let live = canvas(|_, _, _| {}, move |bounds, _, window, cx| window.paint_live(bounds, Duration::ZERO, Rc::new(icon(|| ALPHA.get())), cx));
                div().flex().child(still.size(px(8.0))).child(live.size(px(8.0)))
            }
        }
        let window: AnyWindowHandle = cx.add_window(|_, _| Bolt).into();
        window.update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        DRAWS.set(0);
        let alphas = |window: &Window| window.rendered_frame.scene.monochrome_sprites.iter().map(|icon| icon.color.a).collect::<Vec<_>>();
        assert_eq!(window.update(cx, |_, window, _| alphas(window)).unwrap(), [0.5, 1.0]);
        for alpha in [0.75, 0.25] {
            ALPHA.set(alpha);
            window.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap();
            cx.run_until_parked();
            assert_eq!(window.update(cx, |_, window, _| alphas(window)).unwrap(), [0.5, alpha]);
        }
        assert_eq!(DRAWS.get(), 0, "the view around it is not drawn");
    }

    /// The window is drawn for something else: the meter's view is reused,
    /// moves on in the new scene, and still asks for one frame at a time.
    #[crate::test]
    fn a_reused_view_keeps_its_live_quads(cx: &mut TestAppContext) {
        let window = open(cx);
        // Something beside it changes before every refresh.
        for h in [17.0, 28.0, 6.0] {
            METER.set((h, 3, true));
            let changed = window.update(cx, |view, window, cx| {
                cx.notify(view.entity_id());
                assert!(window.invalidator.is_dirty());
                window.simulate_next_frame(cx)
            });
            assert_eq!(changed.unwrap(), 1);
            assert_eq!((RENDERS.take(), AROUND.take()), (0, 1), "only what is around it");
            assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [h; 3]);
        }
        for h in [7.0, 21.0] {
            METER.set((h, 3, true));
            assert_eq!(refresh(&window, cx), (0, 0));
            window.update(cx, |view, _, cx| cx.notify(view.entity_id())).unwrap();
            assert_eq!((RENDERS.take(), AROUND.take()), (0, 1));
            assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [h; 3]);
        }
        METER.set((33.0, 3, true));
        assert_eq!(window.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap(), 1);
        assert_eq!(window.update(cx, |_, window, _| bars(window)).unwrap(), [33.0; 3]);
    }

    #[crate::test]
    fn live_quads_keep_scroll_edge_fade_across_refreshes(cx: &mut TestAppContext) {
        use crate::EdgeFadeBand;

        struct FadedMeter;

        impl Render for FadedMeter {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().relative().size_full().child(
                    canvas(
                        |_, _, _| {},
                        |bounds, _, window, cx| {
                            let mask = ContentMask::rect(bounds);
                            let fade = EdgeFadeBand::vertical(bounds.top(), px(12.0), bounds.bottom(), px(12.0));
                            let paint: LivePaint = Rc::new(|bounds, window, _| {
                                let (h, n, moves) = METER.get();
                                for i in 0..n {
                                    window.paint_quad(fill(Bounds::new(point(bounds.left() + px(10.0 * i as f32), bounds.top()), size(px(8.0), px(h))), red()));
                                }
                                moves
                            });
                            window.with_content_mask_and_edge_fade(Some(mask), &[fade], |window| {
                                window.paint_live(bounds, Duration::ZERO, paint, cx);
                            });
                        },
                    )
                    .w(px(40.0))
                    .h(px(40.0)),
                )
            }
        }

        METER.set((8.0, 2, true));
        let window: AnyWindowHandle = cx.add_window(|_, _| FadedMeter).into();
        window.update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();

        let (initial_fade_id, initial_table_len) = window
            .update(cx, |_, window, _| {
                let scene = &window.rendered_frame.scene;
                let live = &window.rendered_frame.live[0];
                let first = live.runs[0].first;
                let ids: Vec<u32> = scene.quads[first..first + live.operations.len()]
                    .iter()
                    .map(|q| q.background.edge_fade_id())
                    .collect();
                assert_eq!(ids.len(), 2);
                assert_ne!(ids[0], EdgeFadeId::NONE.0);
                assert_eq!(ids[0], ids[1]);
                (ids[0], scene.edge_fades().len())
            })
            .unwrap();

        for h in [14.0, 26.0, 10.0] {
            METER.set((h, 2, true));
            window.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap();
            cx.run_until_parked();
            window
                .update(cx, |_, window, _| {
                    let scene = &window.rendered_frame.scene;
                    let live = &window.rendered_frame.live[0];
                    let first = live.runs[0].first;
                    for quad in &scene.quads[first..first + live.operations.len()] {
                        assert_eq!(quad.background.edge_fade_id(), initial_fade_id);
                    }
                    assert_eq!(scene.edge_fades().len(), initial_table_len);
                })
                .unwrap();
        }
    }

    thread_local! {
        /// Where the sky's shapes are, how many clouds it has, and how often
        /// its view was drawn.
        static SKY: Cell<(f32, usize)> = const { Cell::new((0.0, 2)) };
        static SKIES: Cell<usize> = const { Cell::new(0) };
        static PICTURE: std::cell::OnceCell<std::sync::Arc<crate::RenderImage>> = const { std::cell::OnceCell::new() };
    }

    fn picture() -> std::sync::Arc<crate::RenderImage> {
        PICTURE.with(|kept| kept.get_or_init(|| std::sync::Arc::new(crate::RenderImage::new(SmallVec::from_elem(image::Frame::new(image::RgbaImage::new(4, 4)), 1)))).clone())
    }

    /// Clouds, a sun with its glow over them and drops over that, then a
    /// caption on top that doesn't move.
    struct SkyView;

    impl Render for SkyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            SKIES.set(SKIES.get() + 1);
            div()
                .relative()
                .size_full()
                .child(
                    canvas(|_, _, _| {}, |bounds, _, window, cx| {
                        let paint: LivePaint = Rc::new(|bounds, window, _| {
                            let (x, clouds) = SKY.get();
                            let at = |x: f32, side: f32| Bounds::new(bounds.origin + point(px(x), px(0.0)), size(px(side), px(side)));
                            let place = |window: &mut Window, at: Bounds<Pixels>| window.paint_image(at, at, Default::default(), picture(), 0, false).unwrap();
                            for i in 0..clouds {
                                place(window, at(x + i as f32 * 5.0, 20.0));
                            }
                            window.paint_layer(bounds, |window| {
                                window.paint_drop_shadows(at(x, 10.0), Default::default(), &[crate::BoxShadow { color: red(), offset: point(px(0.0), px(0.0)), blur_radius: px(2.0), spread_radius: px(1.0), inset: false }]);
                                window.paint_quad(fill(at(x, 10.0), red()));
                            });
                            window.paint_layer(bounds, |window| {
                                for i in 0..3 {
                                    place(window, at(x + i as f32, 2.0));
                                }
                            });
                            true
                        });
                        window.paint_live(bounds, Duration::ZERO, paint, cx);
                    })
                    .absolute()
                    .inset_0(),
                )
                .child(div().absolute().inset_0().bg(red()))
        }
    }

    struct Under {
        sky: Entity<SkyView>,
    }

    impl Render for Under {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(AnyView::from(self.sky.clone()).cached(StyleRefinement::default().w(px(60.0)).h(px(40.0))))
        }
    }

    /// The left edges of every live shape as they are drawn, by run, checked
    /// against those kept for a view that is reused.
    fn shapes(window: &Window) -> Vec<(PrimitiveKind, Vec<f32>)> {
        let scene = &window.rendered_frame.scene;
        let live = &window.rendered_frame.live[0];
        let scale = window.scale_factor();
        let mut below = 0;
        live.runs
            .iter()
            .map(|run| {
                let kept = &scene.paint_operations[live.operations.clone()][run.operation..run.operation + run.len];
                let drawn = (run.first..run.first + run.len).map(|i| match run.kind {
                    PrimitiveKind::Shadow => (scene.shadows[i].bounds, scene.shadows[i].order),
                    PrimitiveKind::Quad => (scene.quads[i].bounds, scene.quads[i].order),
                    _ => (scene.polychrome_sprites[i].bounds, scene.polychrome_sprites[i].order),
                });
                let edges = drawn
                    .zip(kept)
                    .map(|((bounds, order), op)| {
                        let PaintOperation::Primitive(kept) = op else { panic!("a shape") };
                        assert_eq!(*kept.bounds(), bounds);
                        assert!(order >= below, "over the ones before");
                        below = order;
                        bounds.origin.x.0 / scale
                    })
                    .collect();
                (run.kind, edges)
            })
            .collect()
    }

    #[crate::test]
    fn pictures_shadows_and_layers_move_without_drawing_their_view(cx: &mut TestAppContext) {
        SKY.set((1.0, 2));
        let window: AnyWindowHandle = cx.add_window(|_, cx| Under { sky: cx.new(|_| SkyView) }).into();
        window.update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        SKIES.set(0);
        let at = |x: f32| {
            use PrimitiveKind::{PolychromeSprite as Picture, Quad, Shadow};
            vec![(Picture, vec![x, x + 5.0]), (Shadow, vec![x - 1.0]), (Quad, vec![x]), (Picture, vec![x, x + 1.0, x + 2.0])]
        };
        assert_eq!(window.update(cx, |_, window, _| shapes(window)).unwrap(), at(1.0));
        // Also far out of sight, and back.
        for x in [4.0, 9.0, 500.0, 3.0] {
            SKY.set((x, 2));
            let pictures = window.update(cx, |_, window, _| window.rendered_frame.painted_images.len()).unwrap();
            refresh(&window, cx);
            assert_eq!(SKIES.take(), 0);
            window
                .update(cx, |_, window, _| {
                    assert_eq!(shapes(window), at(x));
                    assert_eq!((window.rendered_frame.painted_images.len(), window.next_frame.painted_images.len()), (pictures, 0), "listed once");
                })
                .unwrap();
        }
        // A window drawn again around it keeps it where it is, still moving.
        window.update(cx, |_, window, cx| { window.draw(cx).clear(cx); }).unwrap();
        SKIES.set(0);
        SKY.set((7.0, 2));
        refresh(&window, cx);
        assert_eq!((SKIES.take(), window.update(cx, |_, window, _| shapes(window)).unwrap()), (0, at(7.0)));
        // Another number of clouds, more or fewer, needs the view.
        for clouds in [3, 2] {
            SKY.set((7.0, clouds));
            refresh(&window, cx);
            assert_eq!(SKIES.take(), 1);
            assert_eq!(window.update(cx, |_, window, _| shapes(window)[0].1.len()).unwrap(), clouds);
        }
    }
}
