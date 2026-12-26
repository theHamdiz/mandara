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
use crate::{App, Bounds, ContentMask, DrawPhase, EntityId, Pixels, ScaledPixels, Scene, scene::{PaintOperation, Primitive}};

/// Paints the quads inside the bounds it is given. `false` once they stand
/// still: their view is then drawn again as usual.
pub type LivePaint = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App) -> bool>;

/// A frame this much early still counts as on time: screens don't refresh at
/// a whole number of milliseconds.
const EARLY: Duration = Duration::from_millis(2);

/// Live quads of a frame.
#[derive(Clone)]
pub(crate) struct LiveQuads {
    /// `None` once they stand still.
    paint: Option<LivePaint>,
    view: EntityId,
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
    opacity: f32,
    every: Duration,
    due: Instant,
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
    /// it is called again with the screen's refresh, at most once in `every`,
    /// without drawing anything else of the window. It may paint quads only,
    /// inside `bounds`, and no more of them than when the view was drawn;
    /// when it paints more or returns false, its view is drawn again.
    pub fn paint_live(&mut self, bounds: Bounds<Pixels>, every: Duration, paint: LivePaint, cx: &mut App) {
        let (mask, opacity, view) = (self.content_mask(), self.element_opacity(), self.current_view());
        let live = self.paint_layer(bounds, |window| {
            let (start, first) = (window.next_frame.scene.len(), window.next_frame.scene.quads.len());
            let moves = paint(bounds, window, cx);
            let operations = start..window.next_frame.scene.len();
            (moves && window.next_frame.scene.only_quads(operations.clone())).then(|| LiveQuads { paint: Some(paint), view, bounds, mask, opacity, every, due: Instant::now() + every, operations, first })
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
            next.scene.replay(quads.operations.clone(), &last.scene);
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

    /// Paints the live quads whose time has come into the last scene.
    fn move_live(&mut self, cx: &mut App) {
        let moves = |window: &Window| window.rendered_frame.live.iter().any(|live| live.paint.is_some());
        if !moves(self) {
            return;
        }
        // A dirty window is drawn in this very frame. What it reuses still
        // waits for the next one.
        if !self.invalidator.is_dirty() {
            let now = Instant::now();
            let mut all = std::mem::take(&mut self.rendered_frame.live);
            let mut ended: FxHashSet<EntityId> = FxHashSet::default();
            for live in &mut all {
                let Some(paint) = live.paint.clone().filter(|_| live.due <= now + EARLY) else { continue };
                // Keeps its rhythm, unless it fell behind.
                live.due = (live.due + live.every).max(now);
                debug_assert_eq!(self.next_frame.scene.len(), 0);
                self.invalidator.set_phase(DrawPhase::Paint);
                let moves = self.with_content_mask(Some(live.mask.clone()), |window| {
                    window.with_element_opacity(Some(live.opacity), |window| {
                        window.next_frame.scene.push_layer(Bounds::default());
                        paint(live.bounds, window, cx)
                    })
                });
                self.invalidator.set_phase(DrawPhase::None);
                let scene = &mut self.next_frame.scene;
                if moves && scene.only_quads(1..scene.len()) && scene.quads.len() <= live.operations.len() {
                    self.rendered_frame.scene.put_quads(live.first, live.operations.clone(), &scene.quads);
                    self.needs_present.set(true);
                } else {
                    live.paint = None;
                    ended.insert(live.view);
                }
                scene.clear();
            }
            self.rendered_frame.live = all;
            for view in ended {
                cx.notify(view);
            }
        }
        if moves(self) {
            self.wait_for_live();
        }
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
    /// `quads`. The ones left over take no room.
    fn put_quads(&mut self, first: usize, operations: Range<usize>, quads: &[crate::Quad]) {
        let places = self.quads[first..].iter_mut().zip(&mut self.paint_operations[operations]);
        for (i, (place, operation)) in places.enumerate() {
            let quad = match quads.get(i) {
                Some(quad) => crate::Quad { order: place.order, ..*quad },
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

    /// The window is drawn for something else: the meter's view is reused,
    /// moves on in the new scene, and still asks for one frame at a time.
    #[crate::test]
    fn a_reused_view_keeps_its_live_quads(cx: &mut TestAppContext) {
        let window = open(cx);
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
}
