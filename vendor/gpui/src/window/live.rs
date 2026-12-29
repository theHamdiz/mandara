//! Mandara patch 25: quads that move between two draws.
//!
//! A meter in a panel moves with every refresh of the screen while nothing
//! around it changes. Drawing the window for it lays out and paints the whole
//! panel again, several milliseconds for a few rounded bars. [`Window::paint_live`]
//! paints such quads in a layer of their own and keeps the closure that did.
//! On the next frames only those quads are painted again, straight into the
//! finished scene, and the scene is presented. Anything else that changes
//! draws the window as usual, which paints them too.

use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use collections::FxHashSet;

use super::{Frame, Window};
use crate::{App, Bounds, ContentMask, DrawPhase, EdgeFadeChain, EdgeFadeId, EntityId, Pixels, ScaledPixels, Scene, scene::{PaintOperation, Primitive}};

/// Paints the quads inside the bounds it is given. `false` once they stand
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

/// Live quads of a frame.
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
    every: Duration,
    /// Refreshes since they were painted.
    waited: u32,
    /// Their primitives among the scene's paint operations.
    operations: Range<usize>,
    /// Their first quad: as inserted, then (in a finished scene) as sorted.
    first: usize,
}

impl Frame {
    /// Finds the live quads in the scene that is about to be sorted: they are
    /// one layer, so they stay together.
    pub(super) fn place_live(&mut self) {
        for live in &mut self.live {
            live.first = self.scene.sorted_place(live.first);
        }
    }
}

impl Window {
    /// Paints quads that move on their own within `bounds`, over what was
    /// painted before and under what comes after. While `paint` returns true
    /// it is called again on every refresh of the screen, or on every second,
    /// third and so on, whichever comes closest to `every`, without drawing
    /// anything else of the window. It may paint quads only, inside `bounds`,
    /// and no more of them than when the view was drawn; when it paints more
    /// or returns false, its view is drawn again. Nothing is called while
    /// `bounds` are scrolled out of view.
    pub fn paint_live(&mut self, bounds: Bounds<Pixels>, every: Duration, paint: LivePaint, cx: &mut App) {
        let (mask, edge_fade, opacity, view) = (self.content_mask(), self.edge_fade(), self.element_opacity(), self.current_view());
        if bounds.intersect(&mask.bounds).is_empty() {
            return;
        }
        let live = self.paint_layer(bounds, |window| {
            let (start, first) = (window.next_frame.scene.len(), window.next_frame.scene.quads.len());
            window.next_frame.scene.keep_clipped = true;
            let moves = paint(bounds, window, cx);
            window.next_frame.scene.keep_clipped = false;
            let operations = start..window.next_frame.scene.len();
            (moves && window.next_frame.scene.only_quads(operations.clone())).then(|| LiveQuads { paint: Some(paint), view, bounds, mask, edge_fade, opacity, every, waited: 0, operations, first })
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
            let (start, first) = (next.scene.len(), next.scene.quads.len());
            next.scene.keep_clipped = true;
            next.scene.replay(quads.operations.clone(), &last.scene);
            next.scene.keep_clipped = false;
            at = quads.operations.end;
            // One that ended keeps its place, so that later ranges hold.
            let operations = start..next.scene.len();
            let paint = quads.paint.clone().filter(|_| !operations.is_empty());
            next.live.push(LiveQuads { paint, operations, first, ..quads.clone() });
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
            self.invalidator.set_phase(DrawPhase::Paint);
            // Mandara patch: restore the scroll edge-fade chain alongside the content mask.
            let moves = self.with_content_mask_and_edge_fade(Some(live.mask.clone()), live.edge_fade.bands(), |window| {
                window.with_element_opacity(Some(live.opacity), |window| {
                    window.next_frame.scene.push_layer(Bounds::default());
                    window.next_frame.scene.keep_clipped = true;
                    let moves = paint(live.bounds, window, cx);
                    window.next_frame.scene.keep_clipped = false;
                    moves
                })
            });
            self.invalidator.set_phase(DrawPhase::None);
            let scene = &mut self.next_frame.scene;
            if moves && scene.only_quads(1..scene.len()) && scene.quads.len() <= live.operations.len() {
                self.rendered_frame.scene.put_quads(live.first, live.operations.clone(), scene);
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

impl Scene {
    /// The operations are quads, at least one.
    fn only_quads(&self, operations: Range<usize>) -> bool {
        let operations = &self.paint_operations[operations];
        !operations.is_empty() && operations.iter().all(|op| matches!(op, PaintOperation::Primitive(Primitive::Quad(_))))
    }

    /// Where the quad inserted as number `first` goes once the quads are
    /// sorted by their order, which keeps equal ones as they were inserted.
    fn sorted_place(&self, first: usize) -> usize {
        let Some(order) = self.quads.get(first).map(|quad| quad.order) else { return first };
        let equal = self.quads[..first].iter().filter(|quad| quad.order == order).count();
        equal + self.quads.iter().filter(|quad| quad.order < order).count()
    }

    /// Replaces the quads from `first` on, and their `operations`, with
    /// `from_scene.quads`, remapping any scroll edge-fade ids into `self`.
    /// The ones left over take no room.
    fn put_quads(&mut self, first: usize, operations: Range<usize>, from_scene: &Scene) {
        // Mandara patch: remap fade ids from `from_scene` into `self` (deduplicated).
        let mut remapped_fades: smallvec::SmallVec<[EdgeFadeId; 8]> = from_scene
            .quads
            .iter()
            .map(|quad| {
                let old_id = EdgeFadeId(quad.background.edge_fade_id());
                if old_id == EdgeFadeId::NONE {
                    EdgeFadeId::NONE
                } else {
                    self.remap_edge_fade_id(old_id, from_scene)
                }
            })
            .collect();
        let places = self.quads[first..].iter_mut().zip(&mut self.paint_operations[operations]);
        for (i, (place, operation)) in places.enumerate() {
            let quad = match from_scene.quads.get(i) {
                Some(quad) => {
                    let mut quad = crate::Quad { order: place.order, ..*quad };
                    if let Some(fade_id) = remapped_fades.get_mut(i) {
                        quad.background.set_edge_fade_id(fade_id.0);
                    }
                    quad
                }
                None => crate::Quad { bounds: Bounds::<ScaledPixels>::default(), ..*place },
            };
            *place = quad;
            *operation = PaintOperation::Primitive(Primitive::Quad(quad));
        }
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
        let drawn = &scene.quads[live.first..live.first + live.operations.len()];
        let kept: Vec<_> = scene.paint_operations[live.operations.clone()].iter().map(|op| if let PaintOperation::Primitive(Primitive::Quad(q)) = op { *q } else { panic!("a quad") }).collect();
        assert!(drawn.iter().zip(&kept).all(|(a, b)| a.bounds == b.bounds));
        assert!(live.first >= 2 && live.first + drawn.len() < scene.quads.len(), "one over them");
        assert!(scene.quads[live.first - 1].order < drawn[0].order && drawn[drawn.len() - 1].order < scene.quads[live.first + drawn.len()].order);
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
                let ids: Vec<u32> = scene.quads[live.first..live.first + live.operations.len()]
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
                    for quad in &scene.quads[live.first..live.first + live.operations.len()] {
                        assert_eq!(quad.background.edge_fade_id(), initial_fade_id);
                    }
                    assert_eq!(scene.edge_fades().len(), initial_table_len);
                })
                .unwrap();
        }
    }
}
