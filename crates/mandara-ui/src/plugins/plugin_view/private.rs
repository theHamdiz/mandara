//! Pictures of a plugin that never reach the thumbnail cache on disk: files
//! the person chose, parts of their screen, camera pictures, and those shown
//! whole (`fit` = `contain`).
//!
//! A picture belongs to the element that draws it ([`picture`]): decoded off
//! the UI thread at the size it is drawn, one at a time for all plugins, and
//! freed with the element.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, ElementId, RenderImage, WeakEntity, Window};
use mandara_plugins::wasm::ImageEntry;
use mandara_services::plugin_pictures;

/// Longest side decoded for one element, physical px.
const MAX_SIDE: u32 = 2048;

/// What an element draws.
#[derive(Clone, PartialEq)]
struct Wish {
    /// (Keeps a private picture's file for as long as it is drawn.)
    entry: ImageEntry,
    size: (u32, u32),
    whole: bool,
}

struct Hold {
    wish: Wish,
    image: Option<Arc<RenderImage>>,
}

#[derive(Default)]
struct Waiting {
    queue: VecDeque<WeakEntity<Hold>>,
    running: bool,
}

thread_local! {
    static WAITING: RefCell<Waiting> = RefCell::new(Waiting::default());
}

/// The picture `entry` for the element `key` drawn at `size` (logical px),
/// all of it (`whole`) or filling that: `None` until it is decoded, and for a
/// file that is no picture.
pub(super) fn picture(key: ElementId, entry: ImageEntry, size: (f32, f32), whole: bool, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let scale = window.scale_factor();
    let side = |of: f32| ((of * scale).ceil() as u32).clamp(1, MAX_SIDE);
    let wish = Wish { entry, size: (side(size.0), side(size.1)), whole };
    let first = wish.clone();
    let hold = window.use_keyed_state(ElementId::NamedChild(Arc::new(key), "private".into()), cx, |_, cx| Hold::new(first, cx));
    if hold.read(cx).wish != wish {
        hold.update(cx, |hold, cx| {
            // Another picture leaves at once; the same one stays until it is
            // there at its new size.
            if hold.wish.entry != wish.entry {
                hold.clear(cx);
            }
            hold.wish = wish;
            hold.ask(cx);
        });
    }
    hold.read(cx).image.clone()
}

impl Hold {
    fn new(wish: Wish, cx: &mut Context<Self>) -> Self {
        cx.on_release(|hold, cx| {
            hold.clear(cx);
            mandara_services::memory::request_trim();
        })
        .detach();
        let hold = Self { wish, image: None };
        hold.ask(cx);
        hold
    }

    fn clear(&mut self, cx: &mut App) {
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
    }

    fn ask(&self, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        WAITING.with_borrow_mut(|w| {
            if !w.queue.contains(&me) {
                w.queue.push_back(me);
            }
        });
        cx.defer(pump);
    }
}

/// Decodes the next picture still drawn, unless one is under way.
fn pump(cx: &mut App) {
    let next = WAITING.with_borrow_mut(|w| {
        if w.running {
            return None;
        }
        let next = std::iter::from_fn(|| w.queue.pop_front()).find(|h| h.upgrade().is_some());
        w.running = next.is_some();
        next
    });
    let Some(hold) = next else { return };
    let Some(wish) = hold.upgrade().map(|h| h.read(cx).wish.clone()) else { return };
    cx.spawn(async move |cx| {
        let job = wish.clone();
        let made = cx.background_spawn(async move { mandara_plugins::guard("plugin picture", || decoded(&job)).flatten() }).await;
        cx.update(|cx| {
            WAITING.with_borrow_mut(|w| w.running = false);
            if let (Some(hold), Some(image)) = (hold.upgrade(), made) {
                hold.update(cx, |hold, cx| {
                    // It may show something else by now.
                    if hold.wish == wish {
                        hold.clear(cx);
                        hold.image = Some(image);
                        cx.notify();
                    }
                });
            }
            pump(cx);
        });
    })
    .detach();
}

fn decoded(wish: &Wish) -> Option<Arc<RenderImage>> {
    use image::imageops::FilterType::Triangle;
    let picture = plugin_pictures::open(&wish.entry.path).inspect_err(|e| tracing::debug!("plugin picture: {e}")).ok()?;
    let (w, h) = wish.size;
    let larger = (picture.width() > w, picture.height() > h);
    let fitted = match (wish.whole, larger) {
        (_, (false, false)) => picture,
        (true, _) => picture.resize(w, h, Triangle),
        // (Cut first: a plugin can make a picture one pixel high.)
        (false, _) => {
            let part = mandara_services::fit::middle(&picture, w, h);
            let size = (part.width().min(w), part.height().min(h));
            part.resize_exact(size.0, size.1, Triangle)
        }
    };
    Some(crate::switcher::render_image(fitted.into_rgba8()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use mandara_plugins::wasm::ImageOrigin;

    fn size(image: &RenderImage) -> (i32, i32) {
        let s = image.size(0);
        (s.width.0, s.height.0)
    }

    #[gpui::test]
    fn a_picture_is_decoded_at_its_size_and_freed_with_its_element(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        image::RgbaImage::new(400, 100).save(&path).unwrap();
        let entry = ImageEntry { path: path.clone(), origin: ImageOrigin::PickedPicture };
        let wish = |whole| Wish { entry: entry.clone(), size: (100, 50), whole };
        assert_eq!(size(&decoded(&wish(true)).unwrap()), (100, 25));
        assert_eq!(size(&decoded(&wish(false)).unwrap()), (100, 50));
        assert_eq!(size(&decoded(&Wish { size: (900, 900), ..wish(true) }).unwrap()), (400, 100), "never enlarged");
        let thin = dir.path().join("thin.png");
        image::RgbaImage::new(2048, 1).save(&thin).unwrap();
        let thin = ImageEntry { path: thin, origin: ImageOrigin::PickedPicture };
        assert_eq!(size(&decoded(&Wish { entry: thin, size: (512, 512), whole: false }).unwrap()), (1, 1), "never larger on the way");
        let (hold, gone) = cx.update(|cx| (cx.new(|cx| Hold::new(wish(true), cx)), cx.new(|cx| Hold::new(wish(false), cx))));
        cx.update(|_| drop(gone));
        cx.run_until_parked();
        let freed = cx.read(|cx| Arc::downgrade(hold.read(cx).image.as_ref().expect("decoded")));
        WAITING.with_borrow(|w| assert!(w.queue.is_empty() && !w.running));
        cx.update(|_| drop(hold));
        cx.run_until_parked();
        assert!(freed.upgrade().is_none());
    }
}
