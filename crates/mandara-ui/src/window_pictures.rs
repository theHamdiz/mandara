//! Live pictures of windows for whoever draws them: the taskbar's previews
//! and plugins allowed to show one (`windows.preview`).
//!
//! A picture belongs to the element that draws it. [`picture`] keeps a
//! [`Hold`] in the element's own state, so the window is captured when the
//! element first appears and its pixels are freed when it is no longer
//! drawn: a closed panel keeps nothing. While it is on screen the picture
//! follows the window's title and focus (a page that finished loading, the
//! window you just left), at most once per [`REFRESH`]; nothing polls.
//!
//! Windows asked for together are captured in one batch on one thread, and
//! a batch stops before its next window once nobody shows what is left.

use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, ElementId, Global, IntoElement, RenderImage, SharedString, Styled as _, Subscription, Task, WeakEntity, Window, canvas};
use mandara_services::toplevels::Toplevel;
use mandara_services::window_capture::Target;

/// A window whose title or focus keeps changing is captured again at most
/// this often.
const REFRESH: Duration = Duration::from_secs(2);
/// Widest picture kept, physical px, and its tallest shape.
const MAX_WIDTH: f32 = 640.0;
const MAX_ASPECT: f32 = 1.0;

/// One element's picture.
struct Hold {
    window: u64,
    /// Physical px it is drawn at.
    width: u32,
    image: Option<Arc<RenderImage>>,
    /// The window's title and focus when it was last captured.
    seen: Option<(String, bool)>,
    asked: Option<Instant>,
    /// A change inside [`REFRESH`], captured once it has passed.
    later: Option<Task<()>>,
    _windows: Option<Subscription>,
}

/// What is shown now, and the capture under way.
#[derive(Default)]
struct Pictures {
    /// Each with its window.
    holds: Vec<(u64, WeakEntity<Hold>)>,
    queue: Vec<u64>,
    running: Option<Arc<Batch>>,
}
impl Global for Pictures {}

/// The batch under way, shared with the thread that captures it: that one
/// knows first which pictures it has, before another window's turn.
#[derive(Default)]
struct Batch {
    demand: Mutex<Demand>,
    stop: AtomicBool,
}

#[derive(Default)]
struct Demand {
    /// Those not captured yet.
    windows: Vec<u64>,
    /// Those drawn now.
    shown: Vec<u64>,
}

impl Batch {
    fn new(windows: Vec<u64>, shown: Vec<u64>) -> Self {
        Self { demand: Mutex::new(Demand { windows, shown }), stop: AtomicBool::new(false) }
    }

    /// Changes what is wanted, and stops capturing once none of the windows
    /// still to come is shown.
    fn now(&self, change: impl FnOnce(&mut Demand)) {
        let mut demand = self.demand.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut demand);
        if !demand.windows.iter().any(|w| demand.shown.contains(w)) {
            self.stop.store(true, Ordering::Release);
        }
    }

    fn keep_for(&self, shown: Vec<u64>) {
        self.now(|demand| demand.shown = shown);
    }

    /// Window `id` was captured.
    fn captured(&self, id: u64) {
        self.now(|demand| demand.windows.retain(|w| *w != id));
    }
}

/// Whether the box of the element `key` can be seen (not scrolled away), and
/// what finds that out: a child of the box. The view is drawn again when it
/// changes.
pub fn in_view(key: ElementId, window: &mut Window, cx: &mut App) -> (bool, AnyElement) {
    let seen = window.use_keyed_state(ElementId::NamedChild(Arc::new(key), "in-view".into()), cx, |_, _| false);
    let shown = *seen.read(cx);
    let watch = canvas(
        move |bounds, window, cx| {
            let now = bounds.intersects(&window.content_mask().bounds);
            if now != *seen.read(cx) {
                // After this frame: it is being laid out.
                window.defer(cx, move |_, cx| {
                    seen.update(cx, |seen, cx| {
                        *seen = now;
                        cx.notify();
                    });
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element();
    (shown, watch)
}

/// The picture of window `id` for the element `key` (one of its own, since
/// each asks for its own size), drawn `width` logical px wide: `None` until it is captured, and where the compositor can't.
/// Dropped with the element.
pub fn picture(key: impl Into<ElementId>, id: u64, width: f32, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let physical = (width * window.scale_factor()).clamp(1.0, MAX_WIDTH).round() as u32;
    let key = ElementId::NamedChild(Arc::new(key.into()), SharedString::from(format!("window-{id}")));
    let hold = window.use_keyed_state(key, cx, |_, cx| Hold::new(id, physical, cx));
    if hold.read(cx).width != physical {
        hold.update(cx, |hold, cx| hold.resized(physical, cx));
    }
    hold.read(cx).image.clone()
}

impl Hold {
    fn new(window: u64, width: u32, cx: &mut Context<Self>) -> Self {
        let windows = crate::windows::windows(cx);
        let follow = windows.map(|w| cx.observe(&w, |hold: &mut Self, _, cx| hold.window_changed(cx)));
        cx.on_release(|hold, cx| {
            if let Some(image) = hold.image.take() {
                cx.drop_image(image, None);
            }
            cx.default_global::<Pictures>().shown_changed();
        })
        .detach();
        let weak = cx.weak_entity();
        let pictures = cx.default_global::<Pictures>();
        pictures.holds.push((window, weak));
        pictures.go_on();
        let mut hold = Self { window, width, image: None, seen: None, asked: None, later: None, _windows: follow };
        hold.ask(cx);
        hold
    }

    fn now(&self, cx: &App) -> Option<(String, bool)> {
        let windows = crate::windows::windows(cx)?;
        windows.read(cx).list().iter().find(|w| w.id == self.window).map(|w| (w.title.clone(), w.activated))
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.later = None;
        self.asked = Some(Instant::now());
        self.seen = self.now(cx);
        let queue = &mut cx.default_global::<Pictures>().queue;
        if !queue.contains(&self.window) {
            queue.push(self.window);
        }
        // Everything drawn in this frame goes into one batch.
        cx.defer(capture);
    }

    fn window_changed(&mut self, cx: &mut Context<Self>) {
        let now = self.now(cx);
        if now.is_none() && !open(self.window, cx) {
            // It closed: there is no picture of it any more.
            (self.later, self.seen) = (None, None);
            if let Some(image) = self.image.take() {
                cx.drop_image(image, None);
                cx.notify();
            }
            return;
        }
        if now != self.seen {
            self.again(cx);
        }
    }

    /// It is drawn at another size now.
    fn resized(&mut self, width: u32, cx: &mut Context<Self>) {
        self.width = width;
        self.again(cx);
    }

    /// Captures it again, now or once [`REFRESH`] has passed.
    fn again(&mut self, cx: &mut Context<Self>) {
        if self.later.is_some() {
            return;
        }
        let wait = self.asked.map_or(Duration::ZERO, |at| REFRESH.saturating_sub(at.elapsed()));
        if wait.is_zero() {
            return self.ask(cx);
        }
        self.later = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |hold, cx| hold.ask(cx));
        }));
    }
}

impl Pictures {
    fn shown(&self) -> impl Iterator<Item = gpui::Entity<Hold>> + '_ {
        self.holds.iter().filter_map(|(_, h)| h.upgrade())
    }

    /// An element is gone: a batch capturing only for it stops, and with
    /// the last one the freed pixels go back to the system.
    fn shown_changed(&mut self) {
        self.holds.retain(|(_, h)| h.upgrade().is_some());
        self.go_on();
        if self.holds.is_empty() {
            *self = Self { running: self.running.take(), ..Self::default() };
            mandara_services::memory::request_trim();
        }
    }

    /// The batch under way ends once nobody shows a window still to come.
    fn go_on(&self) {
        if let Some(batch) = &self.running {
            batch.keep_for(self.windows());
        }
    }

    /// The windows drawn now.
    fn windows(&self) -> Vec<u64> {
        self.holds.iter().map(|(w, _)| *w).collect()
    }

    /// The windows to capture next: those asked for that are still shown.
    fn next(&mut self) -> Vec<u64> {
        let mut wanted = std::mem::take(&mut self.queue);
        wanted.retain(|w| self.holds.iter().any(|(held, hold)| held == w && hold.upgrade().is_some()));
        wanted
    }
}

/// Whether window `id` is still open (`true` without a window list).
fn open(id: u64, cx: &App) -> bool {
    crate::windows::windows(cx).is_none_or(|w| w.read(cx).list().iter().any(|w| w.id == id))
}

/// Captures what is waiting, unless a batch is under way (it asks again
/// when it ends).
fn capture(cx: &mut App) {
    let pictures = cx.default_global::<Pictures>();
    if pictures.running.is_some() || pictures.queue.is_empty() {
        return;
    }
    let wanted = pictures.next();
    let holds: Vec<_> = pictures.shown().collect();
    let width = holds.iter().map(|h| h.read(cx)).filter(|h| wanted.contains(&h.window)).map(|h| h.width).max();
    let (Some(width), Some(windows)) = (width, crate::windows::windows(cx)) else { return };
    let (targets, ids) = targets(&wanted, windows.read(cx).list());
    if ids.is_empty() {
        return;
    }
    let pictures = cx.global_mut::<Pictures>();
    let batch = Arc::new(Batch::new(ids.iter().map(|(_, id)| *id).collect(), pictures.windows()));
    pictures.running = Some(batch.clone());
    let max = (width, (width as f32 * MAX_ASPECT).round() as u32);
    let (tx, rx) = async_channel::unbounded::<(u64, Arc<RenderImage>)>();
    let started = std::thread::Builder::new().name("mandara-window-pictures".into()).spawn(move || {
        let wanted: Vec<usize> = ids.iter().map(|(at, _)| *at).collect();
        let result = mandara_services::window_capture::capture_known(&targets, &wanted, max, &batch.stop, |at, img| {
            let Some((_, id)) = ids.iter().find(|(i, _)| *i == at) else { return true };
            batch.captured(*id);
            !tx.is_closed() && tx.send_blocking((*id, crate::switcher::render_image(img))).is_ok()
        });
        if let Err(err) = result {
            tracing::debug!("window pictures: {err:#}");
        }
    });
    if let Err(err) = started {
        tracing::warn!("window pictures: {err}");
        cx.global_mut::<Pictures>().running = None;
        return;
    }
    cx.spawn(async move |cx| {
        while let Ok((id, image)) = rx.recv().await {
            cx.update(|cx| land(id, image, cx));
        }
        cx.update(|cx| {
            cx.global_mut::<Pictures>().running = None;
            capture(cx);
        });
    })
    .detach();
}

/// Every open window as a capture target, and which of them are `wanted`
/// (where they are, and their ids).
fn targets(wanted: &[u64], list: &[Toplevel]) -> (Vec<Target>, Vec<(usize, u64)>) {
    let all = list.iter().map(|w| Target { app_id: w.app_id.clone(), title: w.title.clone() }).collect();
    (all, list.iter().enumerate().filter(|(_, w)| wanted.contains(&w.id)).map(|(at, w)| (at, w.id)).collect())
}

/// Hands a fresh picture to the elements showing window `id`; with none
/// left, or the window closed meanwhile, its pixels go at once.
fn land(id: u64, image: Arc<RenderImage>, cx: &mut App) {
    if !open(id, cx) {
        return;
    }
    let holds: Vec<_> = cx.default_global::<Pictures>().shown().collect();
    for hold in holds {
        if hold.read(cx).window != id {
            continue;
        }
        let old = hold.update(cx, |h, cx| {
            cx.notify();
            h.image.replace(image.clone())
        });
        if let Some(old) = old {
            cx.drop_image(old, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static SEEN: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Four boxes, one under the other, in a scrolled area with room for two.
    struct Boxes;
    impl gpui::Render for Boxes {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            use gpui::{InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, div, px};
            SEEN.take();
            let boxes: Vec<_> = (0..4u32)
                .map(|i| {
                    let (seen, watch) = in_view(ElementId::from(("box", i)), window, cx);
                    SEEN.with_borrow_mut(|s| s.push(seen));
                    div().relative().flex_none().w(px(80.0)).h(px(50.0)).child(watch)
                })
                .collect();
            div().id("area").w(px(80.0)).h(px(90.0)).flex().flex_col().overflow_y_scroll().children(boxes)
        }
    }

    #[test]
    fn only_boxes_that_are_not_scrolled_away_are_in_view() {
        crate::test_app::run(&[
            |cx| {
                let window = cx.open_window(gpui::WindowOptions::default(), |_, cx| gpui::AppContext::new(cx, |_| Boxes)).unwrap();
                gpui::AnyWindowHandle::from(window).update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
                assert_eq!(SEEN.take(), [false; 4], "not known before the first drawing");
            },
            |cx| {
                let window = cx.windows()[0];
                window.update(cx, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
                assert_eq!(SEEN.take(), [true, true, false, false]);
            },
        ]);
    }
    use gpui::{AppContext as _, TestAppContext};

    fn pixels() -> Arc<RenderImage> {
        crate::switcher::render_image(image::RgbaImage::new(2, 2))
    }

    fn window(id: u64) -> Toplevel {
        Toplevel { id, app_id: "app".into(), title: format!("window {id}"), ..Default::default() }
    }

    #[test]
    fn a_batch_stops_once_nobody_shows_its_windows() {
        let batch = Batch::new(vec![1, 2], vec![1]);
        batch.keep_for(vec![2, 9]);
        assert!(!batch.stop.load(Ordering::Acquire), "window 2 is still shown");
        batch.keep_for(vec![9]);
        assert!(batch.stop.load(Ordering::Acquire));
    }

    #[test]
    fn a_batch_stops_once_only_pictures_that_came_are_shown() {
        // Both orders: hidden before the picture of the last shown one is
        // taken, and after. Only the capturing thread has seen it so far.
        for hidden_first in [true, false] {
            let batch = Arc::new(Batch::new(vec![1, 2, 3], vec![1, 2]));
            let mut pictures = Pictures { running: Some(batch.clone()), ..Default::default() };
            pictures.holds = vec![(1, WeakEntity::new_invalid())];
            if hidden_first {
                pictures.go_on();
            }
            assert!(!batch.stop.load(Ordering::Acquire), "window 1 is still to come");
            batch.captured(1);
            pictures.go_on();
            assert!(batch.stop.load(Ordering::Acquire), "window 1 has its picture");
        }
        let batch = Batch::new(vec![1, 2, 3], vec![1]);
        batch.captured(1);
        assert!(batch.stop.load(Ordering::Acquire), "known before the next window's turn");
    }

    #[gpui::test]
    fn a_window_no_longer_shown_is_not_captured_next(cx: &mut TestAppContext) {
        // A batch under way: this test captures nothing.
        cx.update(|cx| cx.default_global::<Pictures>().running = Some(Arc::new(Batch::new(vec![1, 2], Vec::new()))));
        let (_shown, gone) = cx.update(|cx| (cx.new(|cx| Hold::new(1, 200, cx)), cx.new(|cx| Hold::new(2, 200, cx))));
        cx.read(|cx| assert_eq!(cx.global::<Pictures>().queue, [1, 2]));
        cx.update(|_| drop(gone));
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(cx.global_mut::<Pictures>().next(), [1]));
    }

    #[test]
    fn closed_windows_are_not_captured() {
        let (targets, ids) = targets(&[3, 1, 7], &[window(1), window(2), window(3)]);
        assert_eq!(ids, [(0, 1), (2, 3)], "each id beside its own target");
        assert_eq!(targets.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["window 1", "window 2", "window 3"]);
    }

    /// The whole life of a picture: it lands on the elements showing its
    /// window only, a newer one replaces it, and it is freed with the last
    /// element; one landing after that keeps nothing.
    #[gpui::test]
    fn a_picture_lives_as_long_as_it_is_shown(cx: &mut TestAppContext) {
        let (mine, other) = cx.update(|cx| (cx.new(|cx| Hold::new(1, 200, cx)), cx.new(|cx| Hold::new(2, 200, cx))));
        let first = pixels();
        let freed = Arc::downgrade(&first);
        cx.update(|cx| land(1, first, cx));
        cx.read(|cx| assert!(mine.read(cx).image.is_some() && other.read(cx).image.is_none()));
        let second = pixels();
        let kept = Arc::downgrade(&second);
        cx.update(|cx| land(1, second, cx));
        cx.run_until_parked();
        assert!(freed.upgrade().is_none(), "replaced, so freed");
        assert!(kept.upgrade().is_some());
        let batch = Arc::new(Batch::new(vec![1, 2], vec![1, 2]));
        let running = batch.clone();
        cx.update(|cx| cx.global_mut::<Pictures>().running = Some(running));
        cx.update(|_| drop(mine));
        cx.run_until_parked();
        assert!(kept.upgrade().is_none(), "freed with its element");
        assert!(!batch.stop.load(Ordering::Acquire), "the other window is still shown");
        cx.update(|_| drop(other));
        cx.run_until_parked();
        assert!(batch.stop.load(Ordering::Acquire), "nobody left to capture for");
        cx.read(|cx| {
            let p = cx.global::<Pictures>();
            assert!(p.holds.capacity() == 0 && p.queue.capacity() == 0);
        });
        let late = pixels();
        let gone = Arc::downgrade(&late);
        cx.update(|cx| land(1, late, cx));
        cx.run_until_parked();
        assert!(gone.upgrade().is_none());
    }

    /// A window that closes takes its picture with it, whatever is on its
    /// way; one drawn at another size is captured again.
    #[gpui::test]
    fn a_closed_window_leaves_no_picture(cx: &mut TestAppContext) {
        let windows = cx.update(|cx| {
            // A batch under way: this test captures nothing.
            cx.default_global::<Pictures>().running = Some(Arc::new(Batch::new(vec![1], Vec::new())));
            crate::windows::init_for_test(vec![window(1), window(2)], cx)
        });
        let hold = cx.update(|cx| cx.new(|cx| Hold::new(1, 200, cx)));
        cx.run_until_parked();
        cx.update(|cx| hold.update(cx, |h, cx| h.resized(400, cx)));
        cx.read(|cx| assert!(hold.read(cx).width == 400 && hold.read(cx).later.is_some(), "asked again, not at once"));
        let shown = pixels();
        let freed = Arc::downgrade(&shown);
        cx.update(|cx| land(1, shown, cx));
        assert!(freed.upgrade().is_some());
        cx.update(|cx| windows.update(cx, |w, cx| {
            w.state.toplevels.remove(0);
            cx.notify();
        }));
        cx.run_until_parked();
        cx.read(|cx| assert!(hold.read(cx).image.is_none() && hold.read(cx).later.is_none()));
        assert!(freed.upgrade().is_none());
        let late = pixels();
        let gone = Arc::downgrade(&late);
        cx.update(|cx| land(1, late, cx));
        cx.run_until_parked();
        assert!(gone.upgrade().is_none(), "one that was under way counts for nothing");
    }
}
