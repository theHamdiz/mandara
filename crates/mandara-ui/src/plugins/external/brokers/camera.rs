//! `camera.use`: one camera for the plugin whose panel shows what it sees.
//!
//! The person starts it with a click, and it runs only while the plugin shows
//! the live picture ([`picture`]) large enough to be seen: closed, scrolled
//! away, covered, locked or no longer allowed, it is let go after [`UNSEEN`].
//! What counts is a frame that was drawn with enough of the picture in it
//! ([`seen`]), and until there is one the plugin gets nothing. It doesn't get
//! a stream: it asks for one picture, or for the codes in front of the
//! camera, and the host draws the preview.
//!
//! The camera is read on a thread of its own, codes are looked for on
//! another. A picture nobody asked for is neither decoded nor copied.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, ElementId, IntoElement as _, RenderImage, Styled as _, WeakEntity, Window, canvas};
use mandara_plugins::extension::Capability;
use mandara_plugins::wasm::Request;
use mandara_services::camera::{self, Camera};
use mandara_services::plugin_pictures;
use serde_json::{Value, json};

use super::hand_over::{Made, found, kept, work};
use super::{deliver, loaded, text};

/// A live picture smaller than this (logical px) doesn't show the person
/// what the camera sees.
const MIN_SHOWN: (f32, f32) = (96.0, 72.0);
/// The camera is let go once its picture wasn't drawn for this long.
const UNSEEN: Duration = Duration::from_secs(3);
/// What was found after the picture was last drawn this long ago waits until
/// it is drawn again.
const FRESH: Duration = Duration::from_secs(1);
/// Time between two pictures of the preview, and between two looks for codes.
const PREVIEW_EVERY: Duration = Duration::from_millis(50);
const CODES_EVERY: Duration = Duration::from_millis(200);
/// Largest preview, and the size codes are looked for in, physical px.
const PREVIEW_SIDE: u32 = 640;
const CODES_SIDE: u32 = 1280;
/// Requests waiting for a code or a picture.
const MAX_WAITING: usize = 8;
const OFF: &str = "the camera is off";

/// What the camera's threads are asked for, and told.
#[derive(Default)]
struct Wanted {
    stop: AtomicBool,
    /// The preview is on screen, and its last picture was taken.
    preview: AtomicBool,
    codes: AtomicBool,
    still: AtomicBool,
}

enum News {
    Preview(Arc<RenderImage>, (u32, u32)),
    Codes(Vec<String>),
    Still(image::RgbaImage),
    Ended(Result<(), String>),
}

struct Session {
    plugin: String,
    camera: Camera,
    number: u64,
    wanted: Arc<Wanted>,
    /// The request waiting for the first picture.
    starting: Option<u64>,
    /// When a frame last showed what the camera sees; the start, before one.
    seen: Instant,
    /// Such a frame was drawn at all.
    shown: bool,
    size: (u32, u32),
    image: Option<Arc<RenderImage>>,
    scans: Vec<u64>,
    /// Requests for a picture, and whether its codes too.
    stills: Vec<(u64, bool)>,
}

/// One element for the live picture: drawn again with each new one.
pub(crate) struct Shown;

#[derive(Default)]
struct State {
    session: Option<Session>,
    last: u64,
    /// The thread of the session before: the next one waits for it, since a
    /// camera opens once.
    thread: Option<JoinHandle<()>>,
    shown: Vec<(String, WeakEntity<Shown>)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub(super) fn run(plugin: &str, r: &Request, cx: &mut App) -> Option<Result<Value, String>> {
    let mine = STATE.with_borrow(|s| s.session.as_ref().is_some_and(|s| s.plugin == plugin));
    match r.operation.as_str() {
        "cameras" => work(plugin, r.id, Capability::Camera, || {
            let cameras: Vec<Value> = camera::list().into_iter().map(|c| json!({ "id": c.id, "name": c.name })).collect();
            Ok(Made::Reply(json!({ "cameras": cameras })))
        }, cx).err().map(Err),
        "start" => start(plugin, r, cx).err().map(Err),
        "stop" => {
            if mine {
                end(OFF, cx);
            }
            Some(Ok(json!({ "on": false })))
        }
        "status" => Some(Ok(STATE.with_borrow(|s| match s.session.as_ref().filter(|_| mine) {
            Some(s) => json!({ "on": s.starting.is_none(), "camera": s.camera.id, "name": s.camera.name, "width": s.size.0, "height": s.size.1 }),
            None => json!({ "on": false }),
        }))),
        "scan" | "picture" => STATE.with_borrow_mut(|s| {
            let Some(s) = s.session.as_mut().filter(|_| mine) else { return Some(Err(OFF.into())) };
            if s.scans.len() + s.stills.len() >= MAX_WAITING {
                return Some(Err("too many requests are waiting for the camera".into()));
            }
            // (Looked for from the next frame that shows the picture.)
            if r.operation == "scan" {
                s.scans.push(r.id);
            } else {
                s.stills.push((r.id, r.payload.get("codes").and_then(Value::as_bool).unwrap_or(false)));
            }
            None
        }),
        _ => Some(Err("unknown operation".into())),
    }
}

fn start(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    if crate::lock::is_locked() {
        return Err("the screen is locked".into());
    }
    if STATE.with_borrow(|s| s.session.as_ref().is_some_and(|s| s.plugin != plugin)) {
        return Err("another plugin is using the camera".into());
    }
    let id = text(&r.payload, "camera");
    let mirror = r.payload.get("mirror").and_then(Value::as_bool).unwrap_or(true);
    end("the camera was started again", cx);
    let (number, before, wanted) = STATE.with_borrow_mut(|s| {
        s.last += 1;
        (s.last, s.thread.take(), Arc::new(Wanted::default()))
    });
    let (tx, rx) = async_channel::unbounded();
    let asked = wanted.clone();
    let wish = id.clone();
    let thread = std::thread::Builder::new()
        .name("mandara-camera".into())
        .spawn(move || {
            if let Some(before) = before {
                let _ = before.join();
            }
            let end = camera_of(&wish).and_then(|camera| {
                let _ = tx.send_blocking((Some(camera.clone()), None));
                watch(&camera.id, &asked, mirror, &|news| tx.send_blocking((None, Some(news))).is_ok())
            });
            let _ = tx.send_blocking((None, Some(News::Ended(end))));
        })
        .map_err(|e| e.to_string())?;
    let camera = Camera { id, name: String::new() };
    STATE.with_borrow_mut(|s| {
        s.thread = Some(thread);
        s.session = Some(Session { plugin: plugin.to_string(), camera, number, wanted, starting: Some(r.id), seen: cx.background_executor().now(), shown: false, size: (0, 0), image: None, scans: Vec::new(), stills: Vec::new() });
    });
    cx.spawn(async move |cx| {
        while let Ok((camera, news)) = rx.recv().await {
            let go_on = cx.update(|cx| {
                let current = STATE.with_borrow_mut(|s| {
                    let session = s.session.as_mut().filter(|s| s.number == number);
                    if let (Some(session), Some(camera)) = (session, camera) {
                        session.camera = camera;
                    }
                    s.session.as_ref().is_some_and(|s| s.number == number)
                });
                if current && let Some(news) = news {
                    hear(news, cx);
                }
                current
            });
            if !go_on {
                break;
            }
        }
    })
    .detach();
    Ok(())
}

/// The camera `id`, or the first one.
fn camera_of(id: &str) -> Result<Camera, String> {
    let mut cameras = camera::list().into_iter();
    if id.is_empty() { cameras.next().ok_or_else(|| "no camera is connected".into()) } else { cameras.find(|c| c.id == id).ok_or_else(|| "that camera isn't connected".into()) }
}

/// Reads camera `id` until it is told to stop, and `tell`s what is wanted.
fn watch(id: &str, wanted: &Wanted, mirror: bool, tell: &(dyn Fn(News) -> bool + Sync)) -> Result<(), String> {
    // (Long enough ago for the first picture of each.)
    let ago = |t: Option<Instant>, every: Duration| t.is_none_or(|t| t.elapsed() >= every);
    let (look, looks) = std::sync::mpsc::sync_channel::<image::GrayImage>(0);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            // (Codes are wanted until someone had them.)
            for picture in looks {
                let codes = plugin_pictures::codes(&picture);
                drop(picture);
                if !codes.is_empty() && !tell(News::Codes(codes)) {
                    return;
                }
            }
        });
        // Dropped with this closure: the scanner ends with the camera.
        let look = look;
        let on = |flag: &AtomicBool| flag.load(Ordering::Acquire);
        let mut first = true;
        // Both look at the same clocks: what is due, before a picture is
        // decoded, and then what it is for.
        let clocks = std::cell::Cell::new((None, None));
        camera::run(
            id,
            &wanted.stop,
            || {
                let (previewed, scanned) = clocks.get();
                on(&wanted.still) || (on(&wanted.preview) && ago(previewed, PREVIEW_EVERY)) || (on(&wanted.codes) && ago(scanned, CODES_EVERY))
            },
            |picture| {
                let (mut previewed, mut scanned) = clocks.get();
                let mut heard = true;
                if first || (on(&wanted.preview) && ago(previewed, PREVIEW_EVERY)) {
                    first = false;
                    previewed = Some(Instant::now());
                    wanted.preview.store(false, Ordering::Release);
                    let (w, h) = picture.fitted(PREVIEW_SIDE, PREVIEW_SIDE);
                    let mut shown = picture.rgba(w, h);
                    if mirror {
                        image::imageops::flip_horizontal_in_place(&mut shown);
                    }
                    heard &= tell(News::Preview(crate::switcher::render_image(shown), (picture.width, picture.height)));
                }
                if on(&wanted.codes) && ago(scanned, CODES_EVERY) {
                    scanned = Some(Instant::now());
                    let (w, h) = picture.fitted(CODES_SIDE, CODES_SIDE);
                    // Not when the scanner still looks at the one before.
                    let _ = look.try_send(image::imageops::grayscale(&picture.rgba(w, h)));
                }
                if wanted.still.swap(false, Ordering::AcqRel) {
                    heard &= tell(News::Still(picture.rgba(picture.width, picture.height)));
                }
                clocks.set((previewed, scanned));
                heard
            },
        )
    })
}

/// Whether the camera may go on: allowed still, and the screen not locked.
fn allowed(plugin: &str) -> bool {
    !crate::lock::is_locked() && loaded(plugin).is_some_and(|p| p.borrow().as_ref().is_some_and(|p| p.access().allows(&Capability::Camera)))
}

fn hear(news: News, cx: &mut App) {
    let Some(plugin) = STATE.with_borrow(|s| s.session.as_ref().map(|s| s.plugin.clone())) else { return };
    if !allowed(&plugin) {
        return end(OFF, cx);
    }
    let now = cx.background_executor().now();
    match news {
        News::Preview(image, size) => {
            let (old, started) = STATE.with_borrow_mut(|s| {
                let Some(s) = &mut s.session else { return (None, None) };
                s.size = size;
                let started = s.starting.take().map(|id| (id, json!({ "camera": s.camera.id, "name": s.camera.name, "width": size.0, "height": size.1 })));
                (s.image.replace(image), started)
            });
            if let Some(old) = old {
                cx.drop_image(old, None);
            }
            if let Some((id, about)) = started {
                // From now the plugin has to show it.
                STATE.with_borrow_mut(|s| s.session.iter_mut().for_each(|s| s.seen = now));
                deliver(&plugin, id, Ok(about), cx);
                watch_shown(cx);
            }
            // The next one is taken once this one was drawn.
            redraw(&plugin, cx);
        }
        News::Codes(codes) => {
            let waiting = STATE.with_borrow_mut(|s| {
                s.session.as_mut().filter(|s| s.fresh(now)).map(|s| {
                    s.wanted.codes.store(false, Ordering::Release);
                    std::mem::take(&mut s.scans)
                })
            });
            for id in waiting.into_iter().flatten() {
                deliver(&plugin, id, Ok(json!({ "codes": found(&codes) })), cx);
            }
        }
        News::Still(picture) => {
            let waiting = STATE.with_borrow_mut(|s| s.session.as_mut().map(|s| std::mem::take(&mut s.stills)).unwrap_or_default());
            let picture = Arc::new(picture);
            for (id, codes) in waiting {
                let picture = picture.clone();
                if let Err(e) = work(&plugin, id, Capability::Camera, move || kept(&picture, codes), cx) {
                    deliver(&plugin, id, Err(e), cx);
                }
            }
        }
        News::Ended(result) => end(&result.err().unwrap_or_else(|| OFF.into()), cx),
    }
}

/// Lets the camera go; what waits for it gets `reason`.
fn end(reason: &str, cx: &mut App) {
    let Some(session) = STATE.with_borrow_mut(|s| s.session.take()) else { return };
    session.wanted.stop.store(true, Ordering::Release);
    if let Some(image) = session.image {
        cx.drop_image(image, None);
    }
    for id in session.starting.into_iter().chain(session.scans).chain(session.stills.into_iter().map(|(id, _)| id)) {
        deliver(&session.plugin, id, Err(reason.into()), cx);
    }
    redraw(&session.plugin, cx);
    mandara_services::memory::request_trim();
}

/// Plugin `plugin` cancelled these requests, or unloaded (`None`).
pub(super) fn stop(plugin: &str, ids: Option<&[u64]>, cx: &mut App) {
    let over = STATE.with_borrow_mut(|s| {
        let Some(s) = s.session.as_mut().filter(|s| s.plugin == plugin) else { return false };
        let Some(ids) = ids else { return true };
        s.scans.retain(|id| !ids.contains(id));
        s.stills.retain(|(id, _)| !ids.contains(id));
        if s.scans.is_empty() {
            s.wanted.codes.store(false, Ordering::Release);
        }
        s.starting.is_some_and(|id| ids.contains(&id))
    });
    if over {
        end(OFF, cx);
    }
}

// ── The live picture ─────────────────────────────────────────────────────

impl Session {
    fn fresh(&self, now: Instant) -> bool {
        self.shown && now.saturating_duration_since(self.seen) < FRESH
    }
}

/// What plugin `plugin`'s camera sees now, for the element `key`, and what tells that a frame showed it: a child of the
/// element's box. `None` while the camera is off.
pub(crate) fn picture(key: ElementId, plugin: &str, window: &mut Window, cx: &mut App) -> (Option<Arc<RenderImage>>, AnyElement) {
    window.use_keyed_state(ElementId::NamedChild(Arc::new(key), "camera".into()), cx, |_, cx| Shown::new(plugin, cx));
    let of = plugin.to_string();
    let watch = canvas(
        move |bounds, window, cx| {
            let part = bounds.intersect(&window.content_mask().bounds).size;
            if f32::from(part.width) >= MIN_SHOWN.0 && f32::from(part.height) >= MIN_SHOWN.1 {
                seen(&of, cx);
            }
        },
        |_, _, _, _| {},
    );
    let image = STATE.with_borrow(|s| s.session.as_ref().filter(|s| s.plugin == plugin).and_then(|s| s.image.clone()));
    (image, watch.absolute().top_0().left_0().size_full().into_any_element())
}

/// A frame shows what plugin `plugin`'s camera sees: it goes on, and what the
/// plugin asked for is looked for.
fn seen(plugin: &str, cx: &App) {
    let now = cx.background_executor().now();
    STATE.with_borrow_mut(|s| {
        // (A frame before the first picture shows nothing.)
        let Some(s) = s.session.as_mut().filter(|s| s.plugin == plugin && s.starting.is_none()) else { return };
        (s.seen, s.shown) = (now, true);
        s.wanted.preview.store(true, Ordering::Release);
        if !s.scans.is_empty() {
            s.wanted.codes.store(true, Ordering::Release);
        }
        if !s.stills.is_empty() {
            s.wanted.still.store(true, Ordering::Release);
        }
    });
}

impl Shown {
    fn new(plugin: &str, cx: &mut Context<Self>) -> Self {
        let weak = cx.weak_entity();
        STATE.with_borrow_mut(|s| {
            s.shown.retain(|(_, e)| e.upgrade().is_some());
            s.shown.push((plugin.to_string(), weak));
        });
        Self
    }
}

/// Draws the elements for plugin `plugin`'s camera again.
fn redraw(plugin: &str, cx: &mut App) {
    let shown: Vec<_> = STATE.with_borrow_mut(|s| {
        s.shown.retain(|(_, e)| e.upgrade().is_some());
        s.shown.iter().filter(|(p, _)| p == plugin).filter_map(|(_, e)| e.upgrade()).collect()
    });
    for element in &shown {
        element.update(cx, |_, cx| cx.notify());
    }
}

/// Ends the session once its picture wasn't drawn for [`UNSEEN`]: looked at
/// when that would be, so a few times a minute while the camera is on.
fn watch_shown(cx: &mut App) {
    let Some(number) = STATE.with_borrow(|s| s.session.as_ref().map(|s| s.number)) else { return };
    cx.spawn(async move |cx| {
        let mut wait = UNSEEN;
        loop {
            cx.background_executor().timer(wait).await;
            let left = cx.update(|cx| {
                let now = cx.background_executor().now();
                let seen = STATE.with_borrow(|s| s.session.as_ref().filter(|s| s.number == number).map(|s| s.seen))?;
                let left = UNSEEN.saturating_sub(now.saturating_duration_since(seen));
                if left.is_zero() {
                    end("the camera stopped: the plugin doesn't show what it sees", cx);
                    return None;
                }
                Some(left)
            });
            match left {
                Some(left) => wait = left,
                None => break,
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    /// A session without a camera, its first picture there unless `starting`.
    fn pretend(plugin: &str, starting: Option<u64>, cx: &mut App) -> Arc<Wanted> {
        let wanted = Arc::new(Wanted::default());
        let camera = Camera { id: "video0".into(), name: "Camera".into() };
        let seen = cx.background_executor().now();
        STATE.with_borrow_mut(|s| {
            s.last += 1;
            s.session = Some(Session { plugin: plugin.into(), camera, number: s.last, wanted: wanted.clone(), starting, seen, shown: false, size: (0, 0), image: None, scans: vec![4], stills: vec![(5, false)] });
        });
        watch_shown(cx);
        wanted
    }

    fn stopped(w: &Wanted) -> bool {
        w.stop.load(Ordering::Acquire)
    }

    fn asked(w: &Wanted) -> [bool; 3] {
        [&w.preview, &w.codes, &w.still].map(|flag| flag.load(Ordering::Acquire))
    }

    #[gpui::test]
    fn the_camera_runs_only_while_its_picture_is_drawn(cx: &mut TestAppContext) {
        let wanted = cx.update(|cx| pretend("scanner", None, cx));
        for _ in 0..4 {
            cx.executor().advance_clock(UNSEEN / 2);
            cx.update(|cx| seen("scanner", cx));
            cx.run_until_parked();
            assert!(!stopped(&wanted));
        }
        cx.executor().advance_clock(UNSEEN / 2);
        cx.update(|cx| seen("other", cx));
        cx.run_until_parked();
        assert!(!stopped(&wanted), "not at once");
        cx.executor().advance_clock(UNSEEN / 2);
        cx.run_until_parked();
        assert!(stopped(&wanted), "another plugin's picture doesn't count");
        assert!(STATE.with_borrow(|s| s.session.is_none()));
    }

    #[gpui::test]
    fn a_plugin_that_never_shows_it_gets_nothing_and_has_no_camera(cx: &mut TestAppContext) {
        let fresh = |cx: &mut App| {
            let now = cx.background_executor().now();
            STATE.with_borrow(|s| s.session.as_ref().is_some_and(|s| s.fresh(now)))
        };
        let wanted = cx.update(|cx| pretend("scanner", None, cx));
        assert!(asked(&wanted) == [false; 3] && !cx.update(fresh), "neither codes nor a picture");
        cx.executor().advance_clock(UNSEEN);
        cx.run_until_parked();
        assert!(stopped(&wanted));
        let wanted = cx.update(|cx| pretend("scanner", None, cx));
        cx.update(|cx| seen("scanner", cx));
        assert!(asked(&wanted) == [true; 3] && cx.update(fresh), "what waited is looked for");
        cx.executor().advance_clock(FRESH);
        assert!(!cx.update(fresh), "a code found once it is hidden waits");
    }

    #[gpui::test]
    fn an_unloaded_plugin_lets_the_camera_go(cx: &mut TestAppContext) {
        let wanted = cx.update(|cx| pretend("scanner", Some(1), cx));
        wanted.codes.store(true, Ordering::Release);
        cx.update(|cx| stop("other", None, cx));
        cx.update(|cx| stop("scanner", Some(&[4]), cx));
        assert!(!stopped(&wanted) && !wanted.codes.load(Ordering::Acquire), "only the cancelled look for codes ends");
        cx.update(|cx| stop("scanner", None, cx));
        assert!(stopped(&wanted));
        let starting = cx.update(|cx| pretend("scanner", Some(1), cx));
        cx.update(|cx| stop("scanner", Some(&[1]), cx));
        assert!(stopped(&starting), "cancelled while it starts");
    }
}
