//! The desktop background (`mandara-wallpaper` layer) drawn in software
//! into `wl_shm` buffers on its own Wayland connection and thread — no GPU
//! context, no swapchain.
//!
//! A GPUI window per output cost ~131 MiB of VRAM (four 3840 × 2160
//! swapchain images) plus the wallpaper texture, to show a picture that
//! changes once a minute. Here every output gets a
//! [`mandara_core::shm_canvas`] canvas whose planes are:
//!
//! | plane | content | redrawn |
//! |---|---|---|
//! | `WALLPAPER_A/B` | the wallpaper pre-scaled to the output with its fill mode | on wallpaper / fill / size change |
//! | `VIDEO_FILL` | one opaque pixel stretched behind a non-covering video | on fill / size change |
//! | `RING` | audio ring (its bounding box only) | ≤ 30 fps while music plays and the desktop shows |
//! | `HALO` | the clock's legibility glow, 1/8 resolution, scaled by the compositor | when the clock moves or the ink changes |
//! | `DIGITS` | the time | once a minute |
//! | `PILL` | Gregorian · Hijri date · weather | when they change |
//! | `CUT_A/B` | the depth subject, cropped to where the clock layer can be | when the clock moves or the mask changes |
//!
//! A video wallpaper ([`video`]) shows its first frame on the wallpaper
//! plane like a still, then plays there: each decoded frame is converted
//! straight into the plane's buffer at the clip's frame rate (capped),
//! paused whenever the desktop can't be seen.
//!
//! Wallpaper crossfades run in the compositor (`wp_alpha_modifier_v1` on the
//! incoming plane, zero CPU); wipes crop it with `wp_viewporter`. Every
//! other transition plays on the GPU, through a temporary surface over the
//! planes that exists only while it plays ([`overlay`]); without one it
//! falls back to the planes' fade.
//! The clock layer sits *between* a wallpaper and its depth subject, and no
//! stack of per-plane alphas fades such a sandwich as one picture. So during
//! a transition the live planes keep showing the outgoing desktop, and the
//! incoming wallpaper plane, on top of them all, carries the whole incoming
//! desktop baked in once ([`bake`]): the screen is exactly the old desktop
//! fading to the new one. When it ends, the plane gets the wallpaper's own
//! pixels back and the live planes switch over in the same commit.
//! Static planes keep no copy once the compositor released their buffer.
//!
//! Niri has a second surface ([`Backdrop`]) behind its workspaces. It holds
//! a copy for the Overview; with `wallpaper.still_on_niri` it holds the only
//! one ([`Want::still`]): the canvas of the workspaces is see-through, and
//! only a transition still plays there, over the outgoing picture behind.
//!
//! The GPUI side ([`init`]) only gathers what the shell knows — config,
//! theme, fonts, date line, depth masks, whether the desktop is visible and
//! music plays — into a [`Scene`] and posts it when it changes. Set
//! `MANDARA_WALLPAPER_RENDERER=gpui` for the old GPUI windows.
//!
//! The other way, the renderer posts right-clicks on the desktop (the
//! canvas root takes the pointer; [`crate::desktop_menu`] opens there) and,
//! only while [`crate::desktop_edit`] is active, where every widget was
//! painted ([`OutputBoxes`]), so the edit outlines match the pixels.

mod glass_plate;
pub mod overlay;
pub mod paint;
pub mod video;
pub mod widgets;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, Global};
use image::RgbImage;
use mandara_config::desktop::{WallpaperFill, WallpaperTransition, effective_wallpaper};
use mandara_config::outputs::{DisplaysConfig, SurfaceKind, assignment_any};
use mandara_config::desktop_widgets::{Container, Insets};
use mandara_config::WallpaperConfig;
use mandara_core::shm_canvas::{CanvasLayer, FRAME_TIMEOUT, Frame, Host, OutputInfo, Patch, Place, Rect, View, Waker, snap};
use mandara_theme::Color;

use self::paint::{Canvas, CutSource, DecorGeometry, DecorInput, FontNames};
use crate::desktop::{self, DateLine, PILL_LIFT};
use crate::lock::paint::TextPainter;

/// `MANDARA_WALLPAPER_RENDERER=gpui` selects the GPUI windows instead.
pub const RENDERER_ENV: &str = "MANDARA_WALLPAPER_RENDERER";

/// Whether the software renderer draws the desktop (the default).
pub fn software_enabled() -> bool {
    std::env::var(RENDERER_ENV).map(|v| !v.trim().eq_ignore_ascii_case("gpui")).unwrap_or(true)
}

/// How long a wallpaper that failed to load (a missing or unreadable file)
/// rests before it's tried again.
const LOAD_RETRY: Duration = Duration::from_secs(30);
/// Linux input codes of the left and right mouse buttons (`BTN_LEFT`,
/// `BTN_RIGHT`).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

// Plane indices on each canvas.
const WALLPAPER: [usize; 2] = [0, 1];
const RING: usize = 2;
const HALO: usize = 3;
const DIGITS: usize = 4;
const PILL: usize = 5;
const CUT: [usize; 2] = [6, 7];

/// Audio ring: frame period while drawn, poll period while waiting for
/// sound, easing rate (1/s), rest threshold, longest easing step, the
/// visibility below which it is not drawn, and the spectrum retry period.
const RING_FRAME: Duration = Duration::from_millis(33);
const RING_POLL: Duration = Duration::from_millis(250);
/// Poll while a Niri backdrop paint waits for its canvas to configure.
/// Without a deadline the primary host's wait would block forever on a
/// static desktop and never pump the secondary socket.
const BACKDROP_CONFIGURE_POLL: Duration = Duration::from_millis(50);
const RING_EASE_RATE: f32 = 5.0;
const RING_REST: f32 = 0.005;
const RING_MAX_DT_S: f32 = 0.25;
const RING_DRAW_MIN: f32 = 0.01;
const SPECTRUM_RETRY: Duration = Duration::from_secs(2);
/// Milliseconds per minute, and the slack after a minute boundary before
/// the clock redraws (so the new minute is already current).
const MS_PER_MINUTE: i64 = 60_000;
const MINUTE_WAKE_SLACK: Duration = Duration::from_millis(20);
/// Fade of a depth cut-out arriving, and of one leaving because depth was
/// switched off / became unavailable.
const CUTOUT_FADE: Duration = Duration::from_millis(400);
const CUTOUT_EXIT_FADE: Duration = Duration::from_millis(350);
/// Free the depth subject's pixels once its plane is painted (the
/// compositor holds the buffer; a repaint cuts them out again). Never
/// while the desktop is being edited: every drag step repaints the
/// subject, and cutting it out of a 4K wallpaper again each time held
/// edit mode to a frame or two a second.
const RELEASE_CUT_PIXELS: bool = true;
/// Shortest crossfade honoured, ms.
const MIN_TRANSITION_MS: u64 = 1;
/// Gap between the preview's two system samples (rates need a delta).
const PREVIEW_SAMPLE_GAP: Duration = Duration::from_millis(250);
/// Region around the clock (in em / block heights) sampled for its ink.
const TONE_HALF_W_EM: f32 = 1.3;
const TONE_HALF_H_BLOCK: f32 = 0.6;

// ── Scene (GPUI → renderer) ──────────────────────────────────────────────

/// Everything the renderer needs from the shell.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub enabled: bool,
    pub wallpaper: WallpaperConfig,
    /// Outputs showing a plugin's live scene ([`crate::plugins::external::live`]),
    /// with a picture of it for the widgets' ink. Their wallpaper isn't
    /// painted, and the canvas moves to the bottom layer, above the scene.
    live: HashMap<String, Option<PathBuf>>,
    /// Desktop cards on those outputs: the canvas leaves their pointer input
    /// to them (they share its layer then).
    live_card_input: HashMap<String, Vec<Rect>>,
    /// Outputs whose live scene may play now (the video rules).
    live_play: Vec<String>,
    pub dark: bool,
    pub h24: bool,
    pub rtl: bool,
    pub displays: DisplaysConfig,
    pub primary: Color,
    pub fonts: FontNames,
    pub date: Option<DateLine>,
    /// Ready depth masks per wallpaper, and the masks' generation.
    pub masks: HashMap<PathBuf, PathBuf>,
    pub mask_generation: u64,
    /// Outputs (connector names) whose audio ring should listen.
    pub ring: Vec<String>,
    /// Reduced motion: wallpapers switch without a transition.
    pub reduce_motion: bool,
    /// Displays the depth clock shows on (empty = all).
    pub depth_clock_displays: Vec<String>,
    /// Desktop widgets (`[desktop.widgets]`).
    pub widgets: widgets::WidgetScene,
    /// Edges the clock and widgets keep clear of (logical px) on outputs
    /// showing the bar, and on the others.
    pub safe_bar: Insets,
    /// The outputs (connector names) where the bar keeps something else: its
    /// pills take two rows, or the side bars join it only there.
    pub safe_apart: Vec<(String, Insets)>,
    pub safe_bare: Insets,
    /// Desktop edit mode is on: report where the widgets are painted.
    pub editing: bool,
    /// Outputs (connector names) whose video wallpaper may play now
    /// ([`video::may_play`]); empty when no output shows a video.
    pub video_play: Vec<String>,
    /// The depth clock's own digits and font.
    pub depth: DepthLook,
    /// Motion intensity (0..1): a transition's displacement and pieces.
    pub intensity: f32,
    /// Transitions may play on a temporary GPU surface ([`overlay`]).
    pub overlay: bool,
}

/// How the depth clock writes its time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DepthLook {
    /// Eastern Arabic digits.
    pub eastern: bool,
    /// The digits in two colours by turns.
    pub two_tone: bool,
    /// The family of the stacked and classic digits (`None`: the display
    /// face).
    pub family: Option<String>,
}

/// Where a widget is painted on an output, logical px `[x, y, w, h]`:
/// its visible bounds and the box its placement positions (they differ by
/// the effect margin and anti-aliasing).
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetGeom {
    pub id: String,
    pub bounds: [f32; 4],
    pub outer: [f32; 4],
}

/// The painted widgets of one output (edit mode).
#[derive(Clone, Debug, PartialEq)]
pub struct OutputBoxes {
    /// Connector name.
    pub output: String,
    /// Logical size.
    pub size: (f32, f32),
    /// What the clock and widgets keep clear of here (logical px).
    pub safe: Insets,
    /// The depth clock's digits and date pill.
    pub clock: Option<[f32; 4]>,
    pub widgets: Vec<WidgetGeom>,
}

impl Scene {
    /// The wallpaper with nothing on it, for the time before the shell
    /// knows the rest; `None` when it isn't a still picture everywhere.
    fn wallpaper_only(cfg: &mandara_config::ShellConfig) -> Option<Self> {
        let w = &cfg.wallpaper;
        let v = &w.variants;
        let moves = [&w.path, &v.light, &v.dark].into_iter().flatten().chain(v.monitors.values()).any(|p| video::is_video(p));
        if !w.enabled || moves {
            return None;
        }
        Some(Self {
            enabled: true,
            wallpaper: WallpaperConfig { desktop_clock: false, ..w.clone() },
            live: HashMap::new(),
            live_card_input: HashMap::new(),
            live_play: Vec::new(),
            dark: cfg.theme.mode.is_dark(),
            h24: cfg.general.clock_24h,
            rtl: cfg.general.locale.is_rtl(),
            displays: cfg.displays.clone(),
            primary: Color::default(),
            fonts: FontNames::default(),
            date: None,
            masks: HashMap::new(),
            mask_generation: 0,
            ring: Vec::new(),
            reduce_motion: cfg.motion.reduced(mandara_core::spring::system_reduced_motion()),
            depth_clock_displays: Vec::new(),
            widgets: widgets::WidgetScene::default(),
            safe_bar: Insets::default(),
            safe_apart: Vec::new(),
            safe_bare: Insets::default(),
            editing: false,
            video_play: Vec::new(),
            depth: DepthLook::default(),
            intensity: cfg.motion.intensity(),
            overlay: false,
        })
    }

    /// What the desktop keeps clear of on the output known by `names`
    /// (logical px).
    fn safe_for(&self, names: &[String]) -> Insets {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        if let Some((_, safe)) = self.safe_apart.iter().find(|(output, _)| names.contains(&output.as_str())) {
            *safe
        } else if assignment_any(&self.displays, SurfaceKind::Bar, &names) {
            self.safe_bar
        } else {
            self.safe_bare
        }
    }
}

enum Msg {
    Scene(Box<Scene>),
    Edit(String, widgets::actions::Action),
    TextEditing(bool),
    /// How far the transition surface `.1` of output `.0` is.
    Overlay(u32, u64, overlay::Reply),
    /// This wallpaper can be shown now (a video's converted copy is
    /// ready): load it again without waiting for [`LOAD_RETRY`].
    Retry(PathBuf),
}

enum Event {
    /// The renderer's outputs (connector names).
    Outputs(Vec<String>),
    /// A right-click on the desktop: output, logical position, and the
    /// output's logical size as the canvas knows it (the menu covers
    /// exactly that output, even one connected after startup).
    Menu(String, f32, f32, Option<(f32, f32)>),
    /// The right button that opened the menu, still held, moved (or was
    /// let go: `true`) at this logical position of that output.
    MenuDrag(String, f32, f32, bool),
    /// The pointer (or a drag) was shaken over the desktop at this logical
    /// position of that output (Stash).
    Shake(String, f32, f32),
    /// Painted widget geometry (edit mode).
    Boxes(Vec<OutputBoxes>),
    /// A click (or a scroll step) on an output's widget, on its clickable
    /// area.
    Widget(String, String, widgets::actions::Action),
    Edit(String, widgets::actions::Action, crate::desktop_text::placement::Placement),
    FinishText,
    /// The renderer could not start; the shell falls back to GPUI.
    Failed(String),
    /// This wallpaper could not be shown (the reason): the shell converts
    /// a video that needs it, or says why ([`crate::wallpaper_convert`]).
    LoadFailed(PathBuf, String),
    /// Cover an output with a GPU surface for a transition ([`overlay`]).
    Overlay(Box<overlay::Request>),
    /// The desktop output `.0`'s surface `.1` changes to.
    OverlayBring(u32, u64, Box<overlay::Incoming>),
    /// Output `.0`'s change `.1` was settled without its surface: close it.
    OverlayCancel(u32, u64),
    /// The planes show the new desktop under output `.0`'s surface `.1`:
    /// it may start moving.
    OverlaySwapped(u32, u64),
}

// ── GPUI side ────────────────────────────────────────────────────────────

struct Driver {
    tx: mpsc::Sender<Msg>,
    waker: Arc<Waker>,
    outputs: Vec<String>,
    last: Option<Scene>,
    /// The idle manager / the power policy are observed (once a video
    /// wallpaper needs to know about screens off / battery).
    watching_idle: bool,
    watching_power: bool,
    /// Whether another copy of the wallpaper for glass redraws the desktop.
    watching_glass: bool,
    /// Transition surfaces that failed in a row (none after
    /// [`overlay::FAILURES_BEFORE_OFF`]).
    overlay_failures: u32,
}

#[derive(Clone)]
struct GlobalBackdrop(Rc<RefCell<Driver>>);
impl Global for GlobalBackdrop {}

/// The outputs (connector names) the desktop is drawn on.
pub(crate) fn outputs(cx: &App) -> Vec<String> {
    cx.try_global::<GlobalBackdrop>().map(|g| g.0.borrow().outputs.clone()).unwrap_or_default()
}

/// Whether the software renderer is running in this process.
pub fn running(cx: &App) -> bool {
    cx.has_global::<GlobalBackdrop>()
}

/// A running renderer's ends.
struct Launched {
    tx: mpsc::Sender<Msg>,
    waker: Arc<Waker>,
    events: async_channel::Receiver<Event>,
}

impl Launched {
    fn on(layer: CanvasLayer) -> anyhow::Result<Self> {
        let waker = Arc::new(Waker::new()?);
        let (tx, rx) = mpsc::channel();
        let (ev_tx, events) = async_channel::unbounded();
        let thread_waker = waker.clone();
        std::thread::Builder::new().name("mandara-wallpaper".into()).spawn(move || {
            if let Err(err) = run(layer, rx, thread_waker, ev_tx.clone()) {
                tracing::error!("wallpaper renderer stopped: {err:#}");
                let _ = ev_tx.send_blocking(Event::Failed(format!("{err:#}")));
            }
        })?;
        Ok(Self { tx, waker, events })
    }
}

/// The renderer [`head_start`] launched, until [`init`] takes it over.
static HEAD_START: Mutex<Option<Launched>> = Mutex::new(None);

/// Puts the wallpaper on screen while the rest of the shell is still
/// starting: the renderer needs nothing of it, and the picture's memory is
/// back before the interface asks for its own. The clock and the widgets
/// follow with [`init`]'s first scene.
pub fn head_start(cfg: &mandara_config::ShellConfig) {
    if !software_enabled() {
        return;
    }
    let Some(scene) = Scene::wallpaper_only(cfg) else { return };
    match Launched::on(CanvasLayer::Background) {
        Ok(renderer) => {
            if renderer.tx.send(Msg::Scene(Box::new(scene))).is_ok() {
                renderer.waker.wake();
            }
            if let Ok(mut held) = HEAD_START.lock() {
                *held = Some(renderer);
            }
        }
        Err(err) => tracing::warn!("wallpaper: {err:#}"),
    }
}

/// Starts the renderer on the background layer. `fallback` runs (once) if
/// it cannot start, e.g. to open the GPUI windows instead.
pub fn init(fallback: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    init_on(CanvasLayer::Background, fallback, cx);
}

/// [`init`] on a chosen layer (`Overlay` for screenshots).
pub fn init_on(layer: CanvasLayer, fallback: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    if running(cx) {
        return;
    }
    let head_start = HEAD_START.lock().ok().and_then(|mut h| h.take()).filter(|_| layer == CanvasLayer::Background);
    let Launched { tx, waker, events: ev_rx } = match head_start.map_or_else(|| Launched::on(layer), Ok) {
        Ok(renderer) => renderer,
        Err(err) => {
            tracing::error!("wallpaper renderer: {err:#}");
            fallback(cx);
            return;
        }
    };
    let driver = Rc::new(RefCell::new(Driver { tx, waker, outputs: Vec::new(), last: None, watching_idle: false, watching_power: false, watching_glass: false, overlay_failures: 0 }));
    cx.set_global(GlobalBackdrop(driver));
    crate::plugins::diagnostics::set_software_wallpaper(true);

    let mut fallback = Some(fallback);
    cx.spawn(async move |cx| {
        while let Ok(event) = ev_rx.recv().await {
            cx.update(|cx| match event {
                Event::Outputs(names) => {
                    if let Some(g) = cx.try_global::<GlobalBackdrop>() {
                        g.0.borrow_mut().outputs = names;
                    }
                    refresh(cx);
                }
                Event::Menu(output, x, y, size) => {
                    // In a split bar's gaps it may be the bar's main menu.
                    crate::desktop_text::after_save(cx, move |cx| {
                        if let Err(output) = crate::bar::gaps::route(output, (x, y), size, cx) {
                            crate::desktop_menu::open_pressed(&output, (x, y), size, cx);
                        }
                    });
                }
                Event::MenuDrag(output, x, y, released) => {
                    if released {
                        crate::desktop_menu::drag_released(&output, (x, y), cx);
                    } else {
                        crate::desktop_menu::drag_moved(&output, (x, y), cx);
                    }
                }
                Event::Shake(output, x, y) => crate::plugins::stash::shake_at(&output, (x, y), cx),
                Event::Boxes(boxes) => crate::desktop_edit::on_boxes(boxes, cx),
                Event::Widget(output, id, action) => {
                    crate::desktop_text::after_save(cx, move |cx| crate::state::on_bar(&output, cx, |cx| crate::desktop_actions::run(&id, action, cx)));
                }
                Event::Edit(id, action, placement) => crate::desktop_text::open(id, action, placement, cx),
                Event::FinishText => { crate::desktop_text::finish(cx); }
                Event::Overlay(req) => overlay::open(*req, overlay_reply, cx),
                Event::OverlayBring(out, serial, incoming) => {
                    if !overlay::bring(out, serial, *incoming, cx) {
                        overlay_reply(out, serial, overlay::Reply::Failed, cx);
                    }
                }
                Event::OverlayCancel(out, serial) => overlay::close(out, Some(serial), cx),
                Event::OverlaySwapped(out, serial) => overlay::swapped(out, serial, cx),
                Event::LoadFailed(path, why) => crate::wallpaper_convert::unshowable(path, why, cx),
                Event::Failed(why) => {
                    tracing::warn!("wallpaper: software renderer unavailable ({why}); using GPUI windows");
                    crate::plugins::diagnostics::set_software_wallpaper(false);
                    cx.remove_global::<GlobalBackdrop>();
                    if let Some(f) = fallback.take() {
                        f(cx);
                    }
                }
            });
        }
    })
    .detach();

    let config = crate::state::config(cx);
    cx.observe(&config, |_, cx| refresh(cx)).detach();
    let theme = mandara_core::theme_entity(cx);
    cx.observe(&theme, |_, cx| refresh(cx)).detach();
    let masks = crate::depth::masks(cx);
    cx.observe(&masks, |_, cx| refresh(cx)).detach();
    if let Some(hub) = cx.try_global::<crate::hub::GlobalHub>().map(|g| g.0.clone()) {
        // Only the sources a scene reads rebuild it: windows (visibility,
        // playback), audio (Steam/browser playback), media, weather and
        // notifications (widgets). Network, clipboard and keyboard changes
        // leave it as it was.
        let sources = crate::hub::Domains::MEDIA
            .union(crate::hub::Domains::AUDIO)
            .union(crate::hub::Domains::WEATHER)
            .union(crate::hub::Domains::NOTIFICATIONS)
            .union(crate::hub::Domains::NAVIGATION)
            .union(crate::hub::Domains::FOCUS)
            .union(crate::hub::Domains::CLIENTS);
        let mut seen = hub.read(cx).revision(sources);
        cx.observe(&hub, move |hub, cx| {
            let now = hub.read(cx).revision(sources);
            if now != std::mem::replace(&mut seen, now) {
                refresh(cx);
            }
        })
        .detach();
    }
    cx.observe_global::<crate::fonts::Fonts>(refresh).detach();
    // A bar that grows by a row leaves the widgets less room.
    cx.observe_global::<crate::bar::gaps::BarRows>(refresh).detach();
    // Displays may differ in what their bars keep.
    cx.observe_global::<crate::overlays::Outputs>(refresh).detach();
    // Calendar events (the calendar widgets).
    if let Some(store) = crate::calendar::store(cx) {
        cx.observe(&store, |_, cx| refresh(cx)).detach();
    }
    // To-dos, notes and the focus timer (their desktop widgets).
    if let Some(p) = cx.try_global::<crate::productivity::GlobalProductivity>().map(|g| g.0.clone()) {
        cx.observe(&p, |_, cx| refresh(cx)).detach();
    }
    // Video wallpapers stop while the session is locked (a channel wait:
    // no cost until a lock happens).
    let locks = crate::lock::subscribe();
    cx.spawn(async move |cx| {
        while locks.recv().await.is_ok() {
            cx.update(refresh);
        }
    })
    .detach();
    // The date pill changes at minute boundaries (the Hijri day at Maghrib).
    // A scene with no date and no widgets has nothing that moves with time.
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(until_next_minute()).await;
            cx.update(|cx| {
                let timed = cx.try_global::<GlobalBackdrop>().is_some_and(|g| g.0.borrow().last.as_ref().is_some_and(|s| s.date.is_some() || !s.widgets.items.is_empty()));
                if timed {
                    refresh(cx);
                }
            });
        }
    })
    .detach();
    refresh(cx);
}

fn until_next_minute() -> Duration {
    let into = u64::try_from(chrono::Local::now().timestamp_millis().rem_euclid(MS_PER_MINUTE)).unwrap_or(0);
    Duration::from_millis(MS_PER_MINUTE.unsigned_abs() - into) + MINUTE_WAKE_SLACK
}

/// Wakes the renderer so time-dependent widgets (the desktop clock) redraw
/// now: the clock was set, or its time zone changed.
pub(crate) fn wake(cx: &mut App) {
    if let Some(driver) = cx.try_global::<GlobalBackdrop>().map(|g| g.0.clone()) {
        driver.borrow().waker.wake();
    }
    refresh(cx);
}

/// Tells the renderer how far a transition surface is; failures in a row
/// turn the surfaces off.
fn overlay_reply(out: u32, serial: u64, reply: overlay::Reply, cx: &mut App) {
    let Some(driver) = cx.try_global::<GlobalBackdrop>().map(|g| g.0.clone()) else { return };
    let off = {
        let mut d = driver.borrow_mut();
        d.overlay_failures = if reply == overlay::Reply::Failed { d.overlay_failures + 1 } else { 0 };
        if d.tx.send(Msg::Overlay(out, serial, reply)).is_ok() {
            d.waker.wake();
        }
        d.overlay_failures >= overlay::FAILURES_BEFORE_OFF
    };
    if off {
        tracing::warn!("wallpaper transitions: GPU surface failed {} times; staying on the planes", overlay::FAILURES_BEFORE_OFF);
        refresh(cx);
    }
}

/// Loads `path` again on every output showing it (its video's converted
/// copy is ready), then rebuilds the scene.
pub(crate) fn retry(path: &Path, cx: &mut App) {
    if let Some(driver) = cx.try_global::<GlobalBackdrop>().map(|g| g.0.clone()) {
        let d = driver.borrow();
        if d.tx.send(Msg::Retry(path.to_path_buf())).is_ok() {
            d.waker.wake();
        }
    }
    refresh(cx);
}

/// Rebuilds the scene and posts it if it changed.
pub(crate) fn refresh(cx: &mut App) {
    let Some(driver) = cx.try_global::<GlobalBackdrop>().map(|g| g.0.clone()) else { return };
    let outputs = driver.borrow().outputs.clone();
    let mut scene = build_scene(&outputs, cx);
    scene.overlay = overlay::allowed_by_env() && driver.borrow().overlay_failures < overlay::FAILURES_BEFORE_OFF;
    let moves = !scene.video_play.is_empty() || !scene.live.is_empty() || scene_has_video(&scene, &outputs);
    let (idle, battery) = power_watches(moves, || crate::state::config(cx).read(cx).get().desktop.widgets.animate_while_covered);
    if idle {
        watch_power(&driver, battery, cx);
    }
    if crate::style::glass_panels() && !std::mem::replace(&mut driver.borrow_mut().watching_glass, true) {
        crate::glass::watch(refresh, cx);
    }
    // Live scenes pause where the desktop can't be seen, like videos.
    crate::wallpaper_playback::refresh(cx);
    crate::wallpaper_convert::note_wallpaper(cx);
    crate::wallpaper_convert::ensure_shown(cx);
    let mut d = driver.borrow_mut();
    if d.last.as_ref() == Some(&scene) {
        return;
    }
    crate::plugins::diagnostics::set_desktop_widget_items(scene.widgets.items.len());
    d.last = Some(scene.clone());
    if d.tx.send(Msg::Scene(Box::new(scene))).is_ok() {
        d.waker.wake();
    }
}

/// Locate a widget only when its text is requested; idle rendering keeps
/// no additional geometry table or editor window.
pub(crate) fn edit_widget(widget: &str, action: widgets::actions::Action, cx: &App) -> Result<(), String> {
    let missing = || mandara_i18n::tf("No desktop widget {id}", &[("id", &widget)]);
    let driver = cx.try_global::<GlobalBackdrop>().ok_or_else(missing)?.0.borrow();
    driver.tx.send(Msg::Edit(widget.to_owned(), action)).map_err(|_| missing())?;
    driver.waker.wake();
    Ok(())
}

pub(crate) fn text_editing(active: bool, cx: &App) {
    if let Some(driver) = cx.try_global::<GlobalBackdrop>() {
        let driver = driver.0.borrow();
        if driver.tx.send(Msg::TextEditing(active)).is_ok() { driver.waker.wake(); }
    }
}

/// Whether any output's wallpaper is a video.
fn scene_has_video(scene: &Scene, outputs: &[String]) -> bool {
    let w = &scene.wallpaper;
    w.enabled && outputs.iter().map(Some).chain([None]).any(|o| effective_wallpaper(w.path.as_ref(), &w.variants, o.map(String::as_str), scene.dark).is_some_and(|p| video::is_video(&p)))
}

/// What [`refresh`] must observe beyond the scene's own sources: the idle
/// manager (screens off) and, with `battery`, the power policy. A moving
/// wallpaper (a video, a live scene) needs both. Widgets that keep
/// animating while covered need screens off only: it is what makes a
/// covered output rest on a dark display, and what wakes it again. Still
/// wallpapers without that setting never pay for either (the setting isn't
/// even read while the wallpaper moves).
fn power_watches(wallpaper_moves: bool, animate_covered: impl FnOnce() -> bool) -> (bool, bool) {
    (wallpaper_moves || animate_covered(), wallpaper_moves)
}

/// Observes the screens-off state and, with `battery`, the battery state
/// (see [`power_watches`]). Each is observed once.
fn watch_power(driver: &Rc<RefCell<Driver>>, battery: bool, cx: &mut App) {
    let (idle, power) = {
        let d = driver.borrow();
        (d.watching_idle, d.watching_power)
    };
    if !idle && let Some(m) = crate::powerctl::idle::manager(cx) {
        cx.observe(&m, |_, cx| refresh(cx)).detach();
        driver.borrow_mut().watching_idle = true;
    }
    if battery && !power && let Some(p) = crate::powerctl::battery::policy(cx) {
        cx.observe(&p, |_, cx| refresh(cx)).detach();
        driver.borrow_mut().watching_power = true;
    }
}

/// Outputs whose video wallpaper may play now: none unless one shows a
/// video (so stills never look anything up).
fn video_outputs(cfg: &mandara_config::ShellConfig, outputs: &[String], dark: bool, cx: &App) -> Vec<String> {
    let w = &cfg.wallpaper;
    if !w.enabled || w.video.still_frame {
        return Vec::new();
    }
    let videos: Vec<&String> = outputs.iter().filter(|o| !crate::plugins::external::live::covers(o) && effective_wallpaper(w.path.as_ref(), &w.variants, Some(o), dark).is_some_and(|p| video::is_video(&p))).collect();
    playing(&w.video, videos, cx)
}

/// Of `outputs` (showing something that moves), the ones where it may play
/// now under `rules`.
fn playing(rules: &mandara_config::desktop::WallpaperVideo, outputs: Vec<&String>, cx: &App) -> Vec<String> {
    let conditions = crate::wallpaper_playback::conditions(cx);
    outputs.into_iter().filter(|output| crate::wallpaper_playback::may_play(rules, output, conditions, cx)).cloned().collect()
}

/// Resolve one desktop scene, including any widget position currently being dragged.
fn build_scene(outputs: &[String], cx: &mut App) -> Scene {
    let mut cfg = crate::state::config(cx).read(cx).snapshot();
    let editing = crate::desktop_edit::active(cx);
    // A widget being dragged in edit mode is drawn where the pointer has
    // it, ahead of the config (written on release).
    let mut moving = None;
    if let Some((id, place)) = crate::desktop_edit::live_place(cx) {
        let c = std::sync::Arc::make_mut(&mut cfg);
        if let Some(w) = c.desktop.widgets.get_mut(&id) {
            w.place = place;
            mandara_config::desktop_widgets::sync_depth_clock(c);
        }
        moving = Some(id);
    }
    // A subject moving with its workspace over a wallpaper that stays
    // still would show twice.
    if stays_still(&cfg.wallpaper) {
        std::sync::Arc::make_mut(&mut cfg).wallpaper.depth_effect = false;
    }
    // Hidden widgets (the depth clock too) are shown again while editing.
    if cfg.desktop.widgets.hidden && !editing {
        let c = std::sync::Arc::make_mut(&mut cfg);
        c.desktop.widgets.items.clear();
        c.wallpaper.desktop_clock = false;
    }
    // The clocks plugin switched off takes the depth clock with it.
    if cfg.wallpaper.desktop_clock && !crate::desktop_plugins::enabled(mandara_config::desktop_widgets::plugin_ids::CLOCKS, &cfg, cx) {
        std::sync::Arc::make_mut(&mut cfg).wallpaper.desktop_clock = false;
    }
    let w = &cfg.wallpaper;
    let dark = cfg.theme.mode.is_dark();
    let mut widgets = widget_scene(&cfg, outputs, cx);
    widgets.moving = moving.filter(|_| !widgets.items.is_empty());
    if w.desktop_clock || !widgets.items.is_empty() {
        let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
        widgets.glass = crate::glass::plates(outputs, &palette, cx);
        widgets.on_surface = palette.on_surface;
        widgets.grounds = (!widgets.glass.is_empty()).then(|| {
            let tile = crate::glass::on_glass(palette.clone()).surface_container_high;
            vec![widgets::Ground { plate: palette.surface_container, ink: palette.on_surface, accent: None, tile }]
        });
        if crate::m3::on() {
            widgets.grounds = Some(crate::m3::desktop_grounds(&palette));
        }
    }
    let depth = (w.desktop_clock || widgets.any_behind()) && w.depth_effect && w.fill == WallpaperFill::Cover;
    let request = if depth { crate::depth::Request::of(w) } else { None };
    let entity = crate::depth::masks(cx);
    let mut masks = HashMap::new();
    if w.enabled && request.is_some() {
        let mut paths: Vec<PathBuf> = outputs.iter().filter_map(|o| effective_wallpaper(w.path.as_ref(), &w.variants, Some(o), dark)).collect();
        if paths.is_empty() {
            paths.extend(effective_wallpaper(w.path.as_ref(), &w.variants, None, dark));
        }
        paths.sort();
        paths.dedup();
        // Videos have no depth subject (it moves).
        paths.retain(|p| !video::is_video(p));
        for p in paths {
            if let crate::depth::MaskStatus::Ready(r) = entity.update(cx, |m, cx| m.status(&p, request, cx)) {
                masks.insert(p, r.path);
            }
        }
    }
    let date = (w.enabled && w.desktop_clock && w.show_date).then(|| desktop::date_line(&cfg, w.show_weather, cx));
    let video_play = video_outputs(&cfg, outputs, dark, cx);
    let ring = if w.enabled && w.desktop_clock && w.audio_ring && crate::wallpaper::audio_playing(cx) {
        ring_outputs(outputs, live_while_covered(&cfg, || session_held(cx)), |o| crate::wallpaper::desktop_visible(o, cx))
    } else {
        Vec::new()
    };
    let fonts = FontNames::from(&crate::fonts::fonts(cx));
    let depth = cfg
        .desktop
        .widgets
        .depth_clock()
        .map(|(_, c)| DepthLook {
            eastern: desktop::depth_lingo(c, &cfg).eastern,
            two_tone: depth_two_tone(c, &cfg),
            family: depth_family(c, &fonts),
        })
        .unwrap_or_default();
    // Slideshow changes may have their own transition.
    let mut wallpaper = w.clone();
    crate::slideshow::scene_transition(&mut wallpaper, cx);
    let live: HashMap<String, Option<PathBuf>> = if w.enabled { crate::plugins::external::live::shown().into_iter().filter(|(o, _)| outputs.contains(o)).collect() } else { HashMap::new() };
    let live_card_input = live.keys().map(|o| (o.clone(), crate::cards::input_exclusions(o, cx))).collect();
    let safe_bar = widgets::safe_insets(&cfg, true, &Default::default());
    // A scene plays under the video wallpaper's pause rules; "still frame"
    // is a video setting, and a scene was asked for to move.
    let mut rules = w.video.clone();
    rules.still_frame = false;
    let live_play = playing(&rules, live.keys().collect(), cx);
    let safe_bare = widgets::safe_insets(&cfg, false, &Default::default());
    Scene {
        depth,
        enabled: w.enabled,
        wallpaper,
        live,
        live_card_input,
        live_play,
        dark,
        h24: cfg.general.clock_24h,
        rtl: cfg.general.locale.is_rtl(),
        displays: cfg.displays.clone(),
        primary: mandara_core::theme_entity(cx).read(cx).target().primary,
        fonts,
        date,
        masks,
        mask_generation: entity.read(cx).generation,
        ring,
        reduce_motion: cfg.motion.reduced(mandara_core::spring::system_reduced_motion()),
        depth_clock_displays: cfg.desktop.widgets.depth_clock().map(|(w, _)| w.place.displays.clone()).unwrap_or_default(),
        widgets,
        safe_bar,
        safe_apart: safe_apart(&cfg, safe_bar, safe_bare, cx),
        safe_bare,
        editing,
        video_play,
        intensity: cfg.motion.intensity(),
        overlay: false,
    }
}

/// The outputs that keep something else free than their share of `bar` (the
/// bar shows there, by the displays' own setting) and `bare`: its pills take
/// two rows there, or the bars have displays of their own.
fn safe_apart(cfg: &mandara_config::ShellConfig, bar: Insets, bare: Insets, cx: &App) -> Vec<(String, Insets)> {
    crate::outputs::with_geometries(cx, |all| {
        let here = all.iter().map(|o| (&o.name, widgets::safe_insets_on(cfg, &o.name, &crate::bar::gaps::Live::on(cfg, &o.name, cx))));
        let usual = |name: &str| if assignment_any(&cfg.displays, SurfaceKind::Bar, &[name]) { bar } else { bare };
        here.filter(|(name, safe)| *safe != usual(name)).map(|(name, safe)| (name.clone(), safe)).collect()
    })
}

/// The widgets part of the scene. Visibility and playback are looked up
/// only while a widget needs them. Also used by the GPUI wallpaper path
/// when the software canvas is off ([`crate::wallpaper`]).
/// What the dock keeps free on each of `outputs` it shows on, logical px.
fn dock_insets(cfg: &mandara_config::ShellConfig, outputs: &[String]) -> Vec<(String, Insets)> {
    use mandara_config::dock::DockPosition;
    let dock = cfg.dock_sanitized();
    let Some(zone) = dock.reserved() else { return Vec::new() };
    let mut insets = Insets::default();
    match dock.position {
        DockPosition::Bottom => insets.bottom = zone,
        DockPosition::Left => insets.left = zone,
        DockPosition::Right => insets.right = zone,
    }
    outputs.iter().enumerate().filter(|(i, name)| cfg.dock_on_output(name, *i)).map(|(_, name)| (name.clone(), insets)).collect()
}

/// Widgets hold their last frame while a tiled or fullscreen window covers
/// the desktop (that is what keeps the GPU idle while nothing shows), unless
/// the user asked for them to keep animating behind windows.
fn note_visibility(ws: &mut widgets::WidgetScene, cfg: &mandara_config::ShellConfig, outputs: &[String], cx: &App) {
    let screens_off = crate::powerctl::idle::manager(cx).is_some_and(|m| m.read(cx).screens_off());
    let animate_covered = cfg.desktop.widgets.animate_while_covered;
    ws.set_visibility(outputs, screens_off, crate::lock::is_locked(), |output| animate_covered || crate::wallpaper::desktop_visible(output, cx));
}

pub(crate) fn widget_scene(cfg: &mandara_config::ShellConfig, outputs: &[String], cx: &mut App) -> widgets::WidgetScene {
    use mandara_config::desktop_widgets::WidgetKind;
    // A widget whose plugin is switched off isn't drawn.
    let items: Vec<_> = cfg.desktop.widgets.painted().filter(|w| crate::desktop_plugins::shows(w, cfg, cx)).map(|w| w.clone().following(&cfg.datetime).in_language(cfg.style.language)).collect();
    if !items.iter().any(|w| matches!(w.kind, WidgetKind::Quran(_))) {
        crate::plugins::quran::off_the_desktop(cx);
    }
    if items.is_empty() {
        crate::desktop_media::retain_asked(cx);
        let mut ws = widgets::WidgetScene::default();
        // (A clock that was just switched off goes out of sight where the
        // desktop shows.)
        note_visibility(&mut ws, cfg, outputs, cx);
        return ws;
    }
    let mut ws = widgets::WidgetScene { items, units: cfg.units(), wind_unit: cfg.weather.wind_unit, h24: cfg.general.clock_24h, rtl: cfg.general.locale.is_rtl(), week_start: crate::plugins::clock::week_start_days(cx), ..widgets::WidgetScene::default() };
    if ws.items.iter().any(widgets::fits_display) && crate::desktop_plugins::enabled(crate::plugins::dock::ID, cfg, cx) {
        // In the order the dock itself counts them.
        let measured: Option<Vec<String>> = cx.try_global::<crate::overlays::Outputs>().map(|all| all.0.iter().filter(|o| o.has_size()).map(|o| o.name.clone()).collect());
        ws.docks = dock_insets(cfg, measured.as_deref().unwrap_or(outputs));
    }
    let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
    ws.on_surface = palette.on_surface;
    ws.surface = palette.surface_container;
    let weather_wanted = ws.items.iter().any(|w| matches!(&w.kind, WidgetKind::Clock(c) if c.weather));
    if weather_wanted {
        ws.weather = crate::hub::hub(cx).read(cx).weather.weather.clone().map(|w| (crate::plugins::weather::condition_icon(w.condition, w.is_day), cfg.units().format_degrees(w.temp)));
    }
    if ws.items.iter().any(|w| matches!(w.kind, WidgetKind::Weather(_))) {
        ws.forecast = crate::hub::hub(cx).read(cx).weather.weather.as_ref().map(|w| widgets::Forecast::from_weather(w, &crate::plugins::weather::location_name(cfg)));
    }
    // The Hijri date, while a widget may show it (the day turns at Maghrib).
    let hijri = ws.items.iter().any(|w| {
        w.kind.locale().is_some_and(|l| l.calendar.hijri()) || matches!(&w.kind, WidgetKind::Countdown(_)) || matches!(&w.kind, WidgetKind::Clock(c) if c.face == mandara_config::desktop_widgets::ClockFace::Template && c.lines.iter().any(|l| l.text.contains("{hijri}")))
    });
    if hijri {
        ws.hijri = Some(desktop::hijri_today(cfg, cx));
        ws.hijri_offset = desktop::hijri_offset(cfg);
    }
    if ws.items.iter().any(|w| matches!(&w.kind, WidgetKind::WorldClock(c) if c.cities.is_empty())) {
        ws.world_cities = crate::plugins::world_clock::city_entries(cfg);
    }
    ws.data = widget_data(&ws.items, cfg, outputs, cx);
    note_visibility(&mut ws, cfg, outputs, cx);
    if ws.any_visualizer() || ws.items.iter().any(|w| matches!(w.kind, WidgetKind::Pet(_))) {
        ws.music = crate::wallpaper::music_playing(cx);
        ws.audio = crate::wallpaper::audio_playing(cx);
    }
    ws
}

/// Most notes the scene carries, and the characters of each one's text.
const SCENE_NOTES: usize = 24;
const NOTE_BODY_CHARS: usize = 1200;

/// What the widget collection's kinds show, read only for the kinds
/// placed.
fn widget_data(items: &[mandara_config::desktop_widgets::DesktopWidget], cfg: &mandara_config::ShellConfig, outputs: &[String], cx: &mut App) -> widgets::WidgetData {
    use mandara_config::desktop_widgets::WidgetKind as K;
    let has = |f: fn(&K) -> bool| items.iter().any(|w| f(&w.kind));
    let mut d = widgets::WidgetData::default();
    if has(|k| matches!(k, K::Sky(_))) {
        let q = crate::plugins::weather::query(cfg);
        d.place = Some((q.latitude, q.longitude));
    }
    if has(|k| matches!(k, K::Date(_))) {
        d.events = calendar_events(items, cfg, cx);
    }
    // Profile, fetch, glance and the rest must not wait on the notebook /
    // to-do store: an early return here left those widgets with no data
    // (and fetch with no layout at all) while Studio's preview still showed
    // sample content (#268).
    if let Some(p) = cx.try_global::<crate::productivity::GlobalProductivity>().map(|g| g.0.clone()) {
        let p = p.read(cx);
        if has(|k| matches!(k, K::Todo(_))) {
            let mut todos: Vec<widgets::TodoItem> = p.book.todos.iter().map(|t| widgets::TodoItem { id: t.id, text: t.text.clone(), done: t.done, list: t.list }).collect();
            // Open tasks first, newest first within each.
            todos.sort_by_key(|t| t.done);
            d.todos = todos;
            d.lists = p.book.lists.iter().map(|l| (l.id, l.name.clone())).collect();
        }
        if has(|k| matches!(k, K::Note(_) | K::Notebook(_))) {
            d.notes = p.notes.notes.iter().filter(|n| !n.text.trim().is_empty()).take(SCENE_NOTES).map(|n| widgets::NoteItem { title: n.title(), body: n.preview().chars().take(NOTE_BODY_CHARS).collect() }).collect();
        }
        if has(|k| matches!(k, K::Pomodoro(_))) {
            let t = &p.pomodoro;
            let now_ms = chrono::Local::now().timestamp_millis();
            let phase = match t.phase {
                crate::productivity::Phase::Focus => mandara_i18n::tk("Focus"),
                crate::productivity::Phase::ShortBreak => mandara_i18n::tk("Short break"),
                crate::productivity::Phase::LongBreak => mandara_i18n::tk("Long break"),
            };
            let ms = |d: Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
            // Rounded to whole seconds so a scene rebuilt mid-second compares equal.
            let ends = t.running().then(|| (now_ms + ms(t.left())).div_euclid(SECOND_MS) * SECOND_MS);
            d.pomodoro = Some(widgets::PomodoroState { phase, ends_ms: ends, paused_ms: ms(t.paused_left), length_ms: ms(t.length), running: t.running(), completed: t.completed, long_every: crate::productivity::PomodoroRules::from_config(cx).long_every });
        }
    }
    if let Some(turns) = cx.try_global::<crate::desktop_actions::Turns>() {
        let ours = turns.0.iter().filter(|(id, _)| items.iter().any(|w| &w.id == *id));
        d.turns = ours.clone().map(|(k, v)| (k.clone(), v.0)).collect();
        d.poked = ours.map(|(k, v)| (k.clone(), v.1)).collect();
    }
    identity_data(&mut d, items, cfg, cx);
    media_data(&mut d, items, cx);
    if has(|k| matches!(k, K::Fetch(_))) {
        d.fetch = crate::desktop_info::fetch(cx);
        if d.palette.is_empty() {
            d.palette = theme_palette(cx);
        }
    }
    // Only while the Screen time plugin records: otherwise the widget says
    // it's off (and how to turn it on) instead of showing stale days.
    if let Some(days) = items.iter().find_map(|w| if let K::ScreenTime(s) = &w.kind { Some(s.days) } else { None })
        && crate::desktop_plugins::enabled(crate::plugins::screen_time::ID, cfg, cx)
    {
        d.screen = crate::desktop_info::screen(days.clamp(mandara_config::widget_kinds::ranges::SCREEN_DAYS.0, mandara_config::widget_kinds::ranges::SCREEN_DAYS.1), cx);
    }
    let prayer_on = crate::desktop_plugins::enabled(crate::plugins::prayer::ID, cfg, cx);
    if has(|k| matches!(k, K::Prayer(_))) && prayer_on {
        d.prayer = Some(crate::desktop_info::prayer(cfg, cx));
    }
    if has(|k| matches!(k, K::Jannah(_))) && crate::desktop_plugins::enabled(crate::plugins::jannah::ID, cfg, cx) {
        d.jannah = crate::plugins::jannah::widget_info(cx);
    }
    if has(|k| matches!(k, K::Hadith(_))) && crate::desktop_plugins::enabled(crate::plugins::hadith::ID, cfg, cx) {
        d.hadith = crate::plugins::hadith::widget_info(cx);
    }
    if has(|k| matches!(k, K::Quran(_))) && crate::desktop_plugins::enabled(crate::plugins::quran::ID, cfg, cx) {
        d.quran = crate::plugins::quran::widget_info(cx);
    }
    if has(|k| matches!(k, K::Glance(_))) {
        d.glance = Some(crate::desktop_info::glance(cfg, prayer_on, cx));
    }
    feeds_data(&mut d, items, outputs, cx);
    crate::desktop_media::retain_asked(cx);
    d
}

/// The fetched feeds (GitHub, rates, AI usage, games): each widget's last
/// answer, and a new fetch only while the desktop can be seen and the
/// widget may ask (its online or log switch on).
fn feeds_data(d: &mut widgets::WidgetData, items: &[mandara_config::desktop_widgets::DesktopWidget], outputs: &[String], cx: &mut App) {
    use mandara_config::desktop_widgets::WidgetKind as K;
    use mandara_config::widget_kinds::{count, ranges};
    let feeds = items.iter().filter(|w| matches!(w.kind, K::Github(_) | K::Currency(_) | K::AiUsage(_) | K::Games(_)));
    let mut feeds = feeds.peekable();
    if feeds.peek().is_none() {
        return;
    }
    let seen = !crate::lock::is_locked() && outputs.iter().any(|o| crate::wallpaper::desktop_visible(o, cx));
    for w in feeds {
        match &w.kind {
            K::Github(g) if !g.user.trim().is_empty() => {
                let f = crate::desktop_feeds::github(&g.user, seen && g.online, cx);
                d.github.insert(w.id.clone(), f);
            }
            K::Currency(c) => {
                let f = crate::desktop_feeds::rates(&c.base, seen && c.online, cx);
                d.rates.insert(w.id.clone(), f);
            }
            K::AiUsage(a) if a.read_logs => {
                let f = crate::desktop_feeds::ai_usage(count(a.days, ranges::AI_DAYS).max(widgets::feeds::WEEK_DAYS), seen, cx);
                d.ai_usage.insert(w.id.clone(), f);
            }
            K::Games(g) => {
                let f = crate::desktop_feeds::games(seen, cx);
                let edge = (widgets::feeds::COVER_W * w.place.scale() * PICTURE_DENSITY).round().max(1.0) as u32;
                let list = f.value.as_ref().map(|list| {
                    list.iter()
                        .take(count(g.count, ranges::GAMES) as usize)
                        .map(|s| widgets::GameItem { appid: s.appid, name: s.name.clone(), cover: s.cover.as_deref().and_then(|p| crate::desktop_media::picture(p, edge, cx)) })
                        .collect()
                });
                d.games = widgets::Feed { value: list, error: f.error, loading: f.loading };
            }
            _ => {}
        }
    }
}

/// What plays, for the media widgets: the track, its art at the largest
/// widget's size and, when a lyrics widget shows, its synced lines.
fn media_data(d: &mut widgets::WidgetData, items: &[mandara_config::desktop_widgets::DesktopWidget], cx: &mut App) {
    use mandara_config::desktop_widgets::{MediaLayout, WidgetKind as K};
    let media: Vec<&mandara_config::desktop_widgets::MediaWidget> = items.iter().filter_map(|w| if let K::Media(m) = &w.kind { Some(m) } else { None }).collect();
    if media.is_empty() {
        return;
    }
    let Some(state) = crate::hub::try_hub(cx).and_then(|h| h.read(cx).media.clone()) else { return };
    if state.status == mandara_services::PlaybackStatus::Stopped && state.title.is_empty() {
        return;
    }
    let size = items.iter().filter_map(|w| if let K::Media(m) = &w.kind { Some(m.size * w.place.scale()) } else { None }).fold(0.0, f32::max);
    let art = state.art_path.as_deref().and_then(|p| crate::desktop_media::picture(p, (size * PICTURE_DENSITY).round().max(1.0) as u32, cx));
    let now_ms = chrono::Local::now().timestamp_millis();
    let ms = |d: Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
    let wants_lyrics = media.iter().any(|m| m.layout == MediaLayout::Lyrics);
    let (lyrics, loading) = if wants_lyrics { crate::desktop_media::lyrics(&state, cx) } else { (Vec::new(), false) };
    d.media = Some(widgets::MediaInfo {
        title: state.title.clone(),
        artist: state.artist.clone(),
        playing: state.status == mandara_services::PlaybackStatus::Playing,
        position_ms: ms(state.position),
        // The two clocks are read a moment apart: rounded, so that the same
        // position is the same scene.
        at_ms: (now_ms - ms(state.position_at.elapsed()) + POSITION_STEP_MS / 2).div_euclid(POSITION_STEP_MS) * POSITION_STEP_MS,
        rate: state.rate,
        length_ms: state.length.map(ms).unwrap_or(0),
        live: state.is_live(),
        art,
        lyrics,
        lyrics_loading: loading,
    });
}

/// How exactly a song's position is kept.
const POSITION_STEP_MS: i64 = 50;

/// Physical px a picture is decoded for: its reference size at the
/// tallest display's density (a 4K screen is twice the reference).
const PICTURE_DENSITY: f32 = 2.0;

/// The profile, tiles, toggles, levels, palette and pictures the placed
/// widgets show.
fn identity_data(d: &mut widgets::WidgetData, items: &[mandara_config::desktop_widgets::DesktopWidget], cfg: &mandara_config::ShellConfig, cx: &mut App) {
    use mandara_config::desktop_widgets::WidgetKind as K;
    use widgets::actions::Action;
    let edge = |size: f32, scale: f32| (size * scale * PICTURE_DENSITY).round().max(1.0) as u32;
    for w in items {
        match &w.kind {
            K::Profile(_) if d.me.is_none() => {
                let me = crate::plugins::main_menu::me();
                let avatar = me.picture.as_deref().and_then(|p| crate::desktop_media::picture(p, edge(PROFILE_AVATAR_PX, w.place.scale()), cx));
                let dnd = crate::hub::try_hub(cx).is_some_and(|h| h.read(cx).notifications.dnd);
                d.me = Some(widgets::MeInfo { name: me.name, login: me.login, host: me.host, uptime_s: crate::desktop_info::whole_minutes(crate::plugins::main_menu::uptime_secs().unwrap_or(0)), avatar, dnd });
            }
            K::Shortcuts(sw) => {
                let mut tiles = Vec::new();
                if sw.folders {
                    // The home folders that exist (named by the user-dirs
                    // config, else the usual English names).
                    let defaults = || {
                        let home = dirs::home_dir().unwrap_or_default();
                        let named = [(dirs::document_dir(), "Documents"), (dirs::download_dir(), "Downloads"), (dirs::picture_dir(), "Pictures"), (dirs::audio_dir(), "Music"), (dirs::video_dir(), "Videos")];
                        std::iter::once(home.clone()).chain(named.into_iter().map(|(d, name)| d.unwrap_or_else(|| home.join(name)))).filter(|p| p.is_dir()).map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>()
                    };
                    let list = if sw.items.is_empty() { defaults() } else { sw.items.clone() };
                    for item in list {
                        let path = mandara_config::paths::expand_tilde(item.trim());
                        let label = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| item.clone());
                        tiles.push(widgets::TileItem { label, action: Action::Open(path.to_string_lossy().to_string()), icon: None, glyph: "folder" });
                    }
                } else {
                    let list = if sw.items.is_empty() { cfg.dock.pinned.clone() } else { sw.items.clone() };
                    let apps = crate::desktop_media::apps(cx);
                    for item in list {
                        let item = item.trim().to_string();
                        if item.contains("://") {
                            let label = item.split("://").nth(1).unwrap_or(&item).trim_end_matches('/').to_string();
                            tiles.push(widgets::TileItem { label, action: Action::Open(item), icon: None, glyph: "globe" });
                            continue;
                        }
                        let id = item.trim_end_matches(".desktop").to_string();
                        let Some((name, icon)) = apps.as_ref().and_then(|a| a.get(&id).cloned()) else { continue };
                        let icon = icon.and_then(|p| crate::desktop_media::picture(&p, edge(TILE_ICON_PX, w.place.scale()), cx));
                        tiles.push(widgets::TileItem { label: name, action: Action::Launch(id), icon, glyph: "grid" });
                    }
                }
                d.tiles.insert(w.id.clone(), tiles);
            }
            K::Toggles(_) if d.toggles.is_empty() => {
                d.toggles = crate::desktop_actions::TOGGLES.iter().filter_map(|t| crate::desktop_actions::toggle_state(t, cx).map(|on| (t.to_string(), on))).collect();
            }
            K::Sliders(_) if d.levels.is_empty() => {
                d.levels = ["volume", "brightness"].into_iter().filter_map(|t| crate::desktop_actions::level(t, cx).map(|v| (t.to_string(), v))).collect();
            }
            K::Palette(_) if d.palette.is_empty() => d.palette = theme_palette(cx),
            K::Photo(p) => {
                let folder = if p.folder.trim().is_empty() { dirs::picture_dir().unwrap_or_default() } else { mandara_config::paths::expand_tilde(p.folder.trim()) };
                let list = crate::desktop_media::folder_pictures(&folder, cx);
                if !list.is_empty() {
                    let minutes = u64::from(p.minutes.clamp(mandara_config::widget_kinds::ranges::PHOTO_MINUTES.0, mandara_config::widget_kinds::ranges::PHOTO_MINUTES.1));
                    let slot = chrono::Local::now().timestamp().max(0) as u64 / (minutes * SECS_PER_MINUTE);
                    let turn = u64::from(d.turns.get(&w.id).copied().unwrap_or(0));
                    let path = list[((slot + turn) % list.len() as u64) as usize].clone();
                    let size = p.width.max(p.height) * w.place.scale();
                    if let Some(pic) = crate::desktop_media::picture(&path, edge(size, 1.0), cx) {
                        d.pictures.insert(w.id.clone(), pic);
                    }
                }
            }
            K::Pet(x) => {
                let pose = if widgets::pets::asleep(&chrono::Local::now()) { widgets::pets::sprites::Pose::Asleep } else { widgets::pets::sprites::Pose::Awake };
                if let Some(drawn) = crate::desktop_media::pet(&w.id, x.animal, x.coat, edge(x.size, w.place.scale()), pose, cx) {
                    d.pets.insert(w.id.clone(), drawn);
                }
            }
            K::Sticker(st) if !st.image.trim().is_empty() => {
                let path = mandara_config::paths::expand_tilde(st.image.trim());
                if let Some(pic) = crate::desktop_media::picture(&path, edge(st.size, w.place.scale()), cx) {
                    d.pictures.insert(w.id.clone(), pic);
                }
            }
            _ => {}
        }
    }
}

/// The theme's colours with their names (catalog keys), as `0xRRGGBB`.
fn theme_palette(cx: &App) -> Vec<(String, u32)> {
    let p = mandara_core::theme_entity(cx).read(cx).target().clone();
    palette_colors(&p)
}

/// Shared palette swatches keep catalog keys until the widget chooses its language.
fn palette_colors(p: &mandara_theme::MandaraPalette) -> Vec<(String, u32)> {
    let rgb = |c: mandara_theme::Color| {
        let [r, g, b, _] = c.to_rgba8();
        (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
    };
    [
        (mandara_i18n::tk("Primary"), p.primary),
        (mandara_i18n::tk("Secondary"), p.secondary),
        (mandara_i18n::tk("Tertiary"), p.tertiary),
        (mandara_i18n::tk("Surface"), p.surface_container),
        (mandara_i18n::tk("Text"), p.on_surface),
        (mandara_i18n::tk("Urgent"), p.urgent_coral),
        (mandara_i18n::tk("Success"), p.success_emerald),
        (mandara_i18n::tk("Warning"), p.warning_amber),
    ]
    .into_iter()
    .map(|(n, c)| (n.to_string(), rgb(c)))
    .collect()
}

/// Reference sizes of the avatar and app icons the identity widgets draw.
const PROFILE_AVATAR_PX: f32 = 96.0;
const TILE_ICON_PX: f32 = 48.0;
const SECS_PER_MINUTE: u64 = 60;

/// Milliseconds in a second.
const SECOND_MS: i64 = 1000;
/// Days of events the calendar widgets look ahead (the month grid's
/// remaining weeks).
const EVENT_DAYS: i64 = 42;
/// Most events the scene carries.
const SCENE_EVENTS: usize = 64;

/// The first day a placed calendar shows as its own month's.
fn first_shown_day(items: &[mandara_config::desktop_widgets::DesktopWidget], today: chrono::NaiveDate, hijri: widgets::lingo::HijriDate, offset: i64) -> chrono::NaiveDate {
    use widgets::lingo::{DayCount, Lingo};
    items
        .iter()
        .filter_map(|w| if let mandara_config::desktop_widgets::WidgetKind::Date(d) = &w.kind { Some(&d.locale) } else { None })
        .map(|locale| DayCount::of(&Lingo::of(locale, false, None), today, Some(hijri), offset).first())
        .min()
        .unwrap_or(today)
}

/// `events` soonest first, the most a scene carries: what is over makes
/// room before what is to come.
fn capped(mut events: Vec<widgets::EventItem>, now_ms: i64) -> Vec<widgets::EventItem> {
    events.sort_by_key(|e| e.start_ms);
    let mut over = events.len().saturating_sub(SCENE_EVENTS);
    events.retain(|e| {
        let drop = over > 0 && e.end_ms <= now_ms;
        over -= usize::from(drop);
        !drop
    });
    events.truncate(SCENE_EVENTS);
    events
}

/// Calendar events from the start of the month a card shows on, soonest first.
fn calendar_events(items: &[mandara_config::desktop_widgets::DesktopWidget], cfg: &mandara_config::ShellConfig, cx: &App) -> Vec<widgets::EventItem> {
    if !cfg.calendar.enabled {
        return Vec::new();
    }
    let Some(store) = crate::calendar::store(cx) else { return Vec::new() };
    let now = chrono::Local::now();
    let first = first_shown_day(items, now.date_naive(), desktop::hijri_today(cfg, cx), desktop::hijri_offset(cfg));
    let from = mandara_services::calendar::day_start(first);
    let colors = crate::calendar::SourceColors::of(&cfg.calendar);
    let rgb = |c: mandara_theme::Color| {
        let [r, g, b, _] = c.to_rgba8();
        (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
    };
    let out: Vec<widgets::EventItem> = store
        .read(cx)
        .between(from, now + chrono::Duration::days(EVENT_DAYS))
        .into_iter()
        .map(|o| widgets::EventItem {
            day: o.start.date_naive(),
            // An all-day event ends at the next midnight.
            last_day: (o.end - chrono::Duration::seconds(1)).date_naive().max(o.start.date_naive()),
            start_ms: o.start.timestamp_millis(),
            end_ms: o.end.timestamp_millis(),
            all_day: o.all_day,
            title: o.summary.clone(),
            color: colors.get(o.source).map(rgb),
        })
        .collect();
    capped(out, now.timestamp_millis())
}

// ── Renderer thread ──────────────────────────────────────────────────────

/// Whether Niri keeps the wallpaper in place behind its workspaces.
fn stays_still(w: &WallpaperConfig) -> bool {
    w.still_on_niri && mandara_compositor::detected() == Some(mandara_compositor::CompositorKind::Niri)
}

/// What a wallpaper plane should show.
#[derive(Clone, Debug, PartialEq)]
struct Want {
    path: PathBuf,
    live: bool,
    /// Shown by the [`Backdrop`] alone, so it stays in place while the
    /// workspaces move.
    still: bool,
    fill: WallpaperFill,
    fill_color: String,
    size: (u32, u32),
}

/// A depth mask and the masks' generation it was resolved in.
type CutKey = (PathBuf, u64);

enum Job {
    /// The outgoing wallpaper again and its subject, for a transition
    /// surface to start from.
    Old { out: u32, serial: u64, result: Result<(paint::Background, Option<CutSource>), String> },
    Loaded { out: u32, serial: u64, want: Want, result: Result<Loaded, String> },
    Cut { out: u32, want: Want, key: CutKey, result: Result<Option<CutSource>, String> },
}

/// A wallpaper ready to show.
struct Loaded {
    bg: paint::Background,
    cut: Option<(CutSource, CutKey)>,
    /// Sketch's helper image ([`crate::wallpaper_shader::build_aux`]).
    aux: Option<crate::wallpaper_shader::Image>,
    /// That image has the subject.
    subject: bool,
}

/// The picture jobs of one output: one at a time, and only the newest
/// request's to its end, however quickly wallpapers are changed.
#[derive(Default)]
struct Loader {
    /// Serial of the newest request.
    newest: AtomicU64,
    turn: Mutex<()>,
}

impl Loader {
    /// Runs `job` when its turn comes, unless a newer request came first.
    fn run<T>(&self, serial: u64, job: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let _turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        if self.newest.load(Ordering::Acquire) != serial {
            return Err("a newer wallpaper was chosen".into());
        }
        job()
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum CutFade {
    Shown,
    In(Instant),
    Out(Instant),
}

struct Slot {
    want: Want,
    tone: RgbImage,
    cut: Option<Arc<CutSource>>,
    cut_key: Option<CutKey>,
    cut_fade: CutFade,
    /// A cut-only job for this key is running.
    cut_loading: Option<CutKey>,
    /// The cut's pixels were released after painting and a repaint needs
    /// them again ([`Self::cut_loading`] then re-cuts the same key).
    cut_refresh: bool,
}

/// A change playing on a transition surface ([`overlay`]), until the planes
/// under it show the new desktop.
struct Cover {
    /// The surface's own serial: it stays for the newest change when
    /// wallpapers are changed quickly.
    serial: u64,
    stage: Stage,
}

enum Stage {
    /// It opens with the old desktop; shown without it if it hasn't
    /// reported by then.
    Opening(Instant),
    /// It covers the output while the new wallpaper loads.
    Loading,
    /// It takes the new desktop (same deadline).
    Taking(Box<Taking>, Instant),
}

/// The new desktop while a surface uploads it.
struct Taking {
    want: Want,
    /// Baked, and shared with the surface.
    frame: Arc<Frame>,
    /// The wallpaper's own pixels under what was baked onto it.
    under: Vec<Patch>,
    tone: RgbImage,
    cut: Option<(CutSource, CutKey)>,
}

/// What [`show`] does with a loaded wallpaper.
enum Plan {
    /// The transition picked for this change, as the planes play it.
    Auto(WallpaperTransition),
    /// Instantly (under a transition surface, or in its place).
    Cut,
}

/// What a load job makes besides the wallpaper for Sketch: the subject
/// mask of the incoming wallpaper, and the line colour to leave a faint
/// outline in (keep the outline), if any.
type SketchPrep = (Option<PathBuf>, Option<(mandara_config::desktop::SketchInk, Color)>);

/// How long a transition surface may take to report.
const PENDING_SLACK: Duration = Duration::from_secs(3);

struct Trans {
    from: usize,
    kind: WallpaperTransition,
    start: Instant,
    dur: Duration,
    rtl: bool,
    /// The incoming wallpaper's own pixels under what was baked onto its
    /// plane ([`bake`]); put back when the transition ends.
    under: Vec<Patch>,
    /// The incoming wallpaper alone, for the [`Backdrop`] to show from the
    /// end of the transition on ([`Want::still`]).
    behind: Option<Frame>,
    /// Over, but the backdrop can't show that yet: this plane does.
    held: bool,
    /// The baked desktop includes the incoming depth subject (one cut out
    /// later fades in once the transition is over).
    baked_cut: bool,
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct Geom {
    logical: (u32, u32),
    physical: (u32, u32),
    scale120: u32,
}

/// Content keys of the planes last painted (repaint only on change).
#[derive(Default)]
struct Painted {
    halo: Option<u64>,
    digits: Option<u64>,
    pill: Option<u64>,
    cut: [Option<u64>; 2],
    order: Vec<usize>,
    geo: Option<DecorGeometry>,
    accent: Option<Color>,
}

struct Out {
    id: u32,
    name: String,
    aliases: Vec<String>,
    geom: Option<Geom>,
    slots: [Option<Slot>; 2],
    cur: usize,
    serial: u64,
    loading: Option<(u64, Want)>,
    /// Transition chosen when the current load started; consumed by
    /// [`show`] so prep and play agree. `None` while idle.
    play_transition: Option<WallpaperTransition>,
    /// Last effect actually started (for random no-repeat).
    last_transition: Option<WallpaperTransition>,
    /// The last wallpaper that failed to load and when: not retried before
    /// [`LOAD_RETRY`], so a missing file isn't re-read on every pass.
    failed: Option<(Want, Instant)>,
    trans: Option<Trans>,
    /// A change playing on a transition surface ([`overlay`]).
    cover: Option<Cover>,
    /// Report to the shell, after the next commit, that the planes show
    /// the new desktop under that surface.
    swapped: Option<u64>,
    loader: Arc<Loader>,
    painted: Painted,
    ring: f32,
    ring_at: Instant,
    ring_painted: Option<Instant>,
    widgets: widgets::OutWidgets,
}

impl Out {
    fn new(info: &OutputInfo) -> Self {
        Self {
            id: info.id,
            name: info.name.clone(),
            aliases: Vec::new(),
            geom: None,
            slots: [None, None],
            cur: 0,
            serial: 0,
            loading: None,
            play_transition: None,
            last_transition: None,
            failed: None,
            trans: None,
            cover: None,
            swapped: None,
            loader: Arc::default(),
            painted: Painted::default(),
            ring: 0.0,
            ring_at: Instant::now(),
            ring_painted: None,
            widgets: widgets::OutWidgets::default(),
        }
    }

    fn reset(&mut self) {
        self.slots = [None, None];
        self.trans = None;
        self.cover = None;
        self.loading = None;
        self.play_transition = None;
        self.painted = Painted::default();
        self.ring = 0.0;
        self.ring_painted = None;
        self.widgets.clear();
    }

    /// The canvas a still wallpaper was on is gone: it isn't shown any more.
    fn forget_still(&mut self) {
        if self.current().is_some_and(|s| s.want.still) {
            self.slots = [None, None];
            self.trans = None;
        }
    }

    /// The serial of a new request, which makes older jobs useless.
    fn next_load(&mut self) -> u64 {
        self.serial += 1;
        self.loader.newest.store(self.serial, Ordering::Release);
        self.serial
    }

    fn current(&self) -> Option<&Slot> {
        self.slots[self.cur].as_ref()
    }

    /// The slot whose desktop the live planes (clock layer, widgets, depth
    /// subject) show: the outgoing one during a transition (the incoming
    /// desktop is baked into its wallpaper plane), the current one otherwise.
    fn live_slot(&self) -> usize {
        self.trans.as_ref().map_or(self.cur, |t| t.from)
    }
}

struct Renderer {
    text_editing: bool,
    /// Shared, so a step borrows nothing of the engine and copies nothing.
    scene: Option<Arc<Scene>>,
    outs: Vec<Out>,
    text: Option<TextPainter>,
    alpha: bool,
    viewport: bool,
    jobs_tx: mpsc::Sender<Job>,
    waker: Arc<Waker>,
    tap: Option<mandara_services::spectrum::Spectrum>,
    tap_tried: Option<Instant>,
    reported: Option<Vec<String>>,
    /// Widget geometry last posted in edit mode.
    boxes: Option<Vec<OutputBoxes>>,
    /// Desktop widget services (system monitor sampler, spectrum).
    wshared: widgets::Shared,
    /// Playing video wallpapers, and what each output last painted of one.
    videos: video::Videos,
    video_states: HashMap<u32, video::OutVideo>,
    events: async_channel::Sender<Event>,
    /// Niri Overview / between-workspace wallpaper copy (`place-within-backdrop`).
    backdrop: Backdrop,
}

fn key(parts: impl std::fmt::Debug) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{parts:?}").hash(&mut h);
    h.finish()
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn run(layer: CanvasLayer, rx: mpsc::Receiver<Msg>, waker: Arc<Waker>, events: async_channel::Sender<Event>) -> anyhow::Result<()> {
    let mut host = Host::connect(layer, mandara_core::SurfaceRole::Wallpaper.namespace())?;
    tracing::info!("wallpaper: software renderer (alpha modifier: {}, viewporter: {})", host.supports_alpha(), host.supports_viewport());
    let (jobs_tx, jobs_rx) = mpsc::channel();
    let mut r = Renderer {
        text_editing: false,
        scene: None,
        outs: Vec::new(),
        text: None,
        alpha: host.supports_alpha(),
        viewport: host.supports_viewport(),
        jobs_tx,
        waker: waker.clone(),
        tap: None,
        tap_tried: None,
        reported: None,
        boxes: None,
        wshared: widgets::Shared::default(),
        videos: video::Videos::default(),
        video_states: HashMap::new(),
        events: events.clone(),
        // Niri's Overview / between-workspace backdrop needs its own copy:
        // the interactive wallpaper stays out of `place-within-backdrop` so
        // desktop clicks work (#239), and this passive surface fills the grey.
        backdrop: Backdrop { host: niri_backdrop_host(), pending: HashMap::new() },
    };
    loop {
        let mut new_scene = false;
        loop {
            match rx.try_recv() {
                Ok(Msg::Scene(s)) => {
                    r.scene = Some(Arc::from(s));
                    new_scene = true;
                }
                Ok(Msg::Edit(widget, action)) => {
                    if !r.report_edit(&widget, &action, None, &events) {
                        tracing::warn!(widget, "desktop widget is not painted on a connected output");
                    }
                }
                Ok(Msg::TextEditing(active)) => r.text_editing = active,
                Ok(Msg::Overlay(out, serial, reply)) => r.on_overlay(out, serial, reply, &mut host),
                Ok(Msg::Retry(path)) => {
                    for out in &mut r.outs {
                        out.failed = out.failed.take().filter(|(w, _)| w.path != path);
                    }
                    r.videos.forget(&path);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if host.take_changed() {
            r.sync_outputs(&host, &events);
            r.sync_backdrop_canvases(&host);
        }
        if let Some(bd) = r.backdrop.host.as_mut()
            && bd.take_changed()
        {
            r.sync_backdrop_canvases(&host);
        }
        // A closed secondary canvas is retried after backoff; that deadline
        // is in `next_wake`, but only `sync_backdrop_canvases` calls
        // `ensure_canvas` again.
        if r.backdrop.host.as_ref().is_some_and(|bd| bd.canvas_due(Instant::now())) {
            r.sync_backdrop_canvases(&host);
        }
        while let Ok(job) = jobs_rx.try_recv() {
            r.on_job(job, &mut host);
        }
        let now = Instant::now();
        r.step(&mut host, now);
        if new_scene {
            // What a change of the desktop (a widget dragged, a setting
            // moved) costs here: `diagnostics frames` → `desktop_ms`.
            crate::plugins::diagnostics::record_desktop(now.elapsed());
        }
        r.report_boxes(&events);
        if r.report_presses(&mut host, &events) {
            // A widget's text was scrolled: shown at once.
            r.step(&mut host, Instant::now());
        }
        r.report_drag(&mut host, &events);
        host.release_idle();
        if let Some(bd) = r.backdrop.host.as_mut() {
            bd.release_idle();
        }
        let deadline = r.next_wake(&host, Instant::now()).map(|d| Instant::now() + d);
        // Pointer motion over the desktop only moves the stored position
        // (and follows a right-drag on the menu): sleep on until something
        // else happens (or a press arrives).
        while !host.wait_with(deadline.map(|d| d.saturating_duration_since(Instant::now())), &waker, r.backdrop.host.as_ref())? {
            r.backdrop.pump();
            r.report_drag(&mut host, &events);
        }
        r.backdrop.pump();
    }
}

/// Second Wayland connection for Niri's Overview / between-workspace
/// backdrop wallpaper. `None` on every other compositor, or when the
/// connection fails (the interactive wallpaper still runs).
fn niri_backdrop_host() -> Option<Host> {
    if mandara_compositor::detected() != Some(mandara_compositor::CompositorKind::Niri) {
        return None;
    }
    match Host::connect_with(CanvasLayer::Background, mandara_core::SurfaceRole::WallpaperBackdrop.namespace(), false) {
        Ok(host) => {
            tracing::info!("wallpaper: Niri overview backdrop surface");
            Some(host)
        }
        Err(err) => {
            tracing::warn!("wallpaper: Niri overview backdrop unavailable ({err:#})");
            None
        }
    }
}

impl Renderer {
    fn report_edit(&self, widget: &str, action: &widgets::actions::Action, output: Option<&str>, events: &async_channel::Sender<Event>) -> bool {
        let Some((out, bounds, geom)) = self.outs.iter().filter(|out| output.is_none_or(|name| out.name == name)).find_map(|out| Some((out, out.widgets.bounds(widget)?, out.geom?))) else { return false };
        let k = mandara_core::shm_canvas::SCALE_DENOMINATOR as f32 / geom.scale120.max(1) as f32;
        let placement = crate::desktop_text::placement::Placement {
            output: out.name.clone(),
            bounds: [bounds.x as f32 * k, bounds.y as f32 * k, bounds.w as f32 * k, bounds.h as f32 * k],
            output_size: (geom.logical.0 as f32, geom.logical.1 as f32),
        };
        events.send_blocking(Event::Edit(widget.to_owned(), action.clone(), placement)).is_ok()
    }

    /// Right-clicks on the desktop go to the shell; left clicks (a finger's
    /// tap is one) and scroll
    /// steps on a widget's clickable area run its action (scrolling over a
    /// level nudges it, over a long text it moves the text); other buttons
    /// do nothing. `true` when a text moved and is to be painted.
    fn report_presses(&mut self, host: &mut Host, events: &async_channel::Sender<Event>) -> bool {
        use mandara_core::shm_canvas::{SCALE_DENOMINATOR, SCROLL_DOWN, SCROLL_UP, SHAKE};
        use widgets::actions::Action;
        let mut scrolled = false;
        // A finger on a long text moves it.
        if let Some(s) = host.take_swipe()
            && let Some(out) = self.outs.iter_mut().find(|o| o.id == s.output && !o.name.is_empty())
        {
            let k = out.geom.map_or(0.0, |g| g.scale120 as f32 / SCALE_DENOMINATOR as f32);
            scrolled = k > 0.0 && out.widgets.swipe((s.x as f32 * k, s.y as f32 * k), (s.dx as f32 * k, s.dy as f32 * k), s.begins);
        }
        for p in host.take_presses() {
            let Some(at) = self.outs.iter().position(|o| o.id == p.output && !o.name.is_empty()) else { continue };
            if matches!(p.button, SCROLL_UP | SCROLL_DOWN) {
                let out = &mut self.outs[at];
                let k = out.geom.map_or(0.0, |g| g.scale120 as f32 / SCALE_DENOMINATOR as f32);
                if k > 0.0 && out.widgets.scroll((p.x as f32 * k, p.y as f32 * k), p.button == SCROLL_DOWN) {
                    scrolled = true;
                    continue;
                }
            }
            let out = &self.outs[at];
            match p.button {
                SHAKE => {
                    let _ = events.send_blocking(Event::Shake(out.name.clone(), p.x as f32, p.y as f32));
                }
                BTN_RIGHT => {
                    let size = out.geom.map(|g| (g.logical.0 as f32, g.logical.1 as f32));
                    let _ = events.send_blocking(Event::Menu(out.name.clone(), p.x as f32, p.y as f32, size));
                }
                BTN_LEFT | SCROLL_UP | SCROLL_DOWN => {
                    let Some(geom) = out.geom else { continue };
                    let k = geom.scale120 as f32 / SCALE_DENOMINATOR as f32;
                    let Some((id, action)) = out.widgets.hit((p.x as f32 * k, p.y as f32 * k)) else {
                        if p.button == BTN_LEFT && self.text_editing { let _ = events.send_blocking(Event::FinishText); }
                        continue;
                    };
                    let action = match (p.button, action) {
                        (BTN_LEFT, a) => a,
                        (b, Action::Level(what, _) | Action::Step(what, _)) => Action::Step(what, if b == SCROLL_UP { 1 } else { -1 }),
                        _ => continue,
                    };
                    if action.edits_text() {
                        self.report_edit(&id, &action, Some(&out.name), events);
                    } else {
                        let _ = events.send_blocking(Event::Widget(out.name.clone(), id, action));
                    }
                }
                _ => {}
            }
        }
        scrolled
    }

    /// Follows the right button held since it opened the desktop menu:
    /// the newest position, or the release (other buttons' drags are not
    /// the menu's).
    fn report_drag(&self, host: &mut Host, events: &async_channel::Sender<Event>) {
        let Some(d) = host.take_drag().filter(|d| d.button == BTN_RIGHT) else { return };
        let Some(out) = self.outs.iter().find(|o| o.id == d.output && !o.name.is_empty()) else { return };
        let _ = events.send_blocking(Event::MenuDrag(out.name.clone(), d.x as f32, d.y as f32, d.released));
    }

    /// In edit mode, posts where the widgets were painted when it changed.
    fn report_boxes(&mut self, events: &async_channel::Sender<Event>) {
        let Some(scene) = self.scene.as_ref().filter(|s| s.editing) else {
            self.boxes = None;
            return;
        };
        let mut all = Vec::new();
        for out in &self.outs {
            let Some(geom) = out.geom else { continue };
            let k = mandara_core::shm_canvas::SCALE_DENOMINATOR as f32 / geom.scale120.max(1) as f32;
            let logical = |r: Rect| [r.x as f32 * k, r.y as f32 * k, r.w as f32 * k, r.h as f32 * k];
            let clock = out.painted.geo.as_ref().map(|g| g.pill.map_or(g.digits, |p| g.digits.union(&p))).filter(|r| !r.is_empty()).map(logical);
            let widgets = out
                .widgets
                .geometry()
                .into_iter()
                .map(|(id, bounds, (x, y, w, h))| WidgetGeom { id, bounds: logical(bounds), outer: [x * k, y * k, w * k, h * k] })
                .collect();
            all.push(OutputBoxes { output: out.name.clone(), size: (geom.logical.0 as f32, geom.logical.1 as f32), safe: scene.safe_for(&out.aliases), clock, widgets });
        }
        if self.boxes.as_ref() != Some(&all) {
            self.boxes = Some(all.clone());
            let _ = events.send_blocking(Event::Boxes(all));
        }
    }

    fn sync_outputs(&mut self, host: &Host, events: &async_channel::Sender<Event>) {
        let infos = host.outputs();
        self.outs.retain_mut(|o| {
            let there = infos.iter().any(|i| i.id == o.id);
            if !there {
                uncover(o, events);
            }
            there
        });
        // Drop Niri backdrop paints for outputs that are gone; keep entries
        // for connected canvases that have not configured yet.
        self.backdrop.pending.retain(|id, _| infos.iter().any(|i| i.id == *id));
        for info in &infos {
            let out = match self.outs.iter_mut().position(|o| o.id == info.id) {
                Some(i) => &mut self.outs[i],
                None => {
                    self.outs.push(Out::new(info));
                    self.outs.last_mut().expect("just pushed")
                }
            };
            out.name = info.name.clone();
            out.aliases = [&info.name, &info.identity, &info.description].into_iter().filter(|s| !s.is_empty()).cloned().collect();
            let geom = match (info.logical, info.physical) {
                (Some(logical), Some(physical)) => Some(Geom { logical, physical, scale120: info.scale120 }),
                _ => None,
            };
            if !info.has_canvas && out.geom.is_some() {
                uncover(out, events);
                out.reset();
            }
            if geom != out.geom {
                out.geom = geom;
                out.painted = Painted { order: Vec::new(), ..Painted::default() };
            }
        }
        let names: Vec<String> = infos.iter().map(|i| i.name.clone()).filter(|n| !n.is_empty()).collect();
        if self.reported.as_ref() != Some(&names) {
            self.reported = Some(names.clone());
            let _ = events.send_blocking(Event::Outputs(names));
        }
    }

    /// Keeps the Niri backdrop host's canvases aligned with the interactive
    /// wallpaper's outputs (same `wl_output` globals).
    fn sync_backdrop_canvases(&mut self, main: &Host) {
        if let Some(bd) = self.backdrop.host.as_mut() {
            let have: HashSet<u32> = bd.outputs().iter().filter(|o| o.has_canvas).map(|o| o.id).collect();
            for info in main.outputs() {
                bd.ensure_canvas(info.id, None);
                // A new canvas is empty, and a wallpaper that stays still
                // shows on it alone: load it again.
                if !have.contains(&info.id) && !self.backdrop.pending.contains_key(&info.id)
                    && let Some(out) = self.outs.iter_mut().find(|o| o.id == info.id)
                {
                    out.forget_still();
                }
            }
        }
        self.backdrop.pump();
    }

    fn step(&mut self, host: &mut Host, now: Instant) {
        let Some(scene) = self.scene.clone() else { return };
        for i in 0..self.outs.len() {
            if let Err(err) = self.step_output(host, i, &scene, now) {
                tracing::warn!("wallpaper on {}: {err:#}", self.outs[i].name);
            }
        }
        // How many Widgets-tab items currently have a mapped plane (across
        // every output). Differs from `desktop_widgets` / layout geometry
        // when a paint has not attached a buffer yet (#268).
        let mapped = self.outs.iter().map(|o| o.widgets.mapped_count(host, o.id)).sum();
        crate::plugins::diagnostics::set_desktop_widgets_mapped(mapped);
        self.step_video(host, &scene, now);
        self.step_ring(host, &scene, now);
        if !scene.widgets.items.is_empty() || self.wshared.sampler.is_some() || self.wshared.listening() {
            self.step_widgets(host, &scene, now);
        }
    }

    /// Plays the video wallpapers on screen (nothing at all without one).
    fn step_video(&mut self, host: &mut Host, scene: &Scene, now: Instant) {
        let mut shown: Vec<(PathBuf, Vec<video::Consumer>)> = Vec::new();
        for out in &self.outs {
            let (Some(geom), Some(slot)) = (out.geom, out.current()) else { continue };
            if slot.want.live || !video::is_video(&slot.want.path) {
                continue;
            }
            // Mid-transition the plane holds its poster (or last frame).
            let allowed = out.trans.is_none() && scene.video_play.contains(&out.name);
            let [r, g, b, _] = crate::wallpaper_fill::fill_color(&slot.want.fill_color).to_rgba8();
            let c = video::Consumer { id: out.id, plane: WALLPAPER[out.cur], physical: geom.physical, scale120: geom.scale120, fill: slot.want.fill, fill_color: [r, g, b, u8::MAX], allowed, behind: slot.want.still };
            if c.behind && let Some(bd) = self.backdrop.host.as_mut() {
                bd.set_order(c.id, &[video::FILL_PLANE, WALLPAPER[0], WALLPAPER[1]]);
            }
            match shown.iter_mut().find(|(p, _)| *p == slot.want.path) {
                Some((_, list)) => list.push(c),
                None => shown.push((slot.want.path.clone(), vec![c])),
            }
        }
        if shown.is_empty() && self.videos.is_empty() {
            return;
        }
        let outs = &self.outs;
        self.video_states.retain(|id, _| outs.iter().any(|o| o.id == *id));
        self.videos.step(&mut video::Hosts { canvas: host, behind: self.backdrop.host.as_mut() }, &shown, &mut self.video_states, &scene.wallpaper.video, &self.waker, now);
    }

    fn step_output(&mut self, host: &mut Host, i: usize, scene: &Scene, now: Instant) -> anyhow::Result<()> {
        let out = &mut self.outs[i];
        let id = out.id;
        let names: Vec<&str> = out.aliases.iter().map(String::as_str).collect();
        let assigned = scene.enabled && !out.name.is_empty() && assignment_any(&scene.displays, SurfaceKind::Wallpaper, &names);
        if !assigned {
            host.remove_canvas(id);
            self.backdrop.clear(id);
            uncover(out, &self.events);
            out.reset();
            out.geom = None;
            return Ok(());
        }
        let live = scene.live.get(&out.name);
        // On the bottom layer the desktop widgets stay above the scene (on
        // the background layer) and below windows.
        if host.ensure_canvas(id, live.map(|_| CanvasLayer::Bottom)) {
            uncover(out, &self.events);
            out.reset();
            out.geom = None;
        }
        let Some(geom) = out.geom else { return Ok(()) };
        host.exclude_from_input(id, scene.live_card_input.get(&out.name).map_or(&[], Vec::as_slice));
        let w = &scene.wallpaper;
        // Over a scene the wallpaper isn't painted; a picture of the scene
        // (else the wallpaper) only chooses the widgets' ink.
        let ink = live.cloned().flatten();
        let path = ink.clone().or_else(|| effective_wallpaper(w.path.as_ref(), &w.variants, Some(&out.name), scene.dark));
        let want = path.map(|path| Want {
            fill: if ink.is_some() { WallpaperFill::Cover } else { video::effective_fill(&path, w.fill) },
            path,
            live: live.is_some(),
            still: live.is_none() && stays_still(w) && self.backdrop.host.is_some(),
            fill_color: w.fill_color.clone(),
            size: geom.physical,
        });
        let Some(want) = want else {
            // No wallpaper image: leave the canvas transparent so another
            // daemon can draw the picture, but still paint Widgets-tab items
            // on it. Clearing them here made Studio's preview look fine
            // (it paints alone) while the live desktop stayed empty (#268).
            for p in WALLPAPER.into_iter().chain(CUT).chain([RING, HALO, DIGITS, PILL, video::FILL_PLANE]) {
                host.hide(id, p);
            }
            out.slots = [None, None];
            out.trans = None;
            uncover(out, &self.events);
            out.loading = None;
            out.play_transition = None;
            out.painted.cut = [None, None];
            out.painted.geo = None;
            out.painted.digits = None;
            out.painted.halo = None;
            out.painted.pill = None;
            host.set_base(id, None);
            self.backdrop.clear(id);
            let text = text_painter(&mut self.text, scene);
            if self.outs[i].widgets.gliding() && !host.frame_ready(id) {
                return Ok(());
            }
            decor(host, &mut self.outs[i], scene, text, self.viewport, &self.wshared)?;
            let gliding = self.outs[i].widgets.step_glides(host, id, geom.scale120, Instant::now());
            host.commit(id, gliding)?;
            return Ok(());
        };
        // Load what should be shown (what a transition surface is taking
        // counts as shown).
        let taking = out.cover.as_ref().and_then(|c| if let Stage::Taking(t, _) = &c.stage { Some(&t.want) } else { None });
        let shown = taking.or(out.current().map(|s| &s.want)) == Some(&want);
        let taking = taking.is_some();
        let pending = out.loading.as_ref().is_some_and(|(_, w)| *w == want);
        let resting = out.failed.as_ref().is_some_and(|(w, at)| *w == want && at.elapsed() < LOAD_RETRY);
        if shown && !taking && out.loading.is_some() {
            // Back to what is still there before the other one arrived.
            out.next_load();
            out.loading = None;
            out.play_transition = None;
            uncover(out, &self.events);
        }
        // A surface about to change its desktop finishes that first.
        if !shown && !pending && !resting && !taking {
            let serial = out.next_load();
            out.loading = Some((serial, want.clone()));
            // The same picture only moves to the other surface.
            let moved = out.current().is_some_and(|s| Want { still: want.still, ..s.want.clone() } == want);
            let kind = if moved { WallpaperTransition::None } else { scene.wallpaper.change_transition(out.last_transition, crate::slideshow::seed()) };
            out.play_transition = Some(kind);
            let jobs = Jobs { tx: self.jobs_tx.clone(), waker: self.waker.clone() };
            match (out.cover.as_ref().map(|c| &c.stage), overlay_start(scene, out, &want, kind)) {
                // Still opening: it asks for the newest one when it is there.
                (Some(Stage::Opening(_)), Some(_)) => {}
                (Some(_), Some(_)) => load_want(scene, out, true, &jobs),
                (None, Some((old, cut))) => spawn_old(out, old, cut, &jobs),
                (_, None) => {
                    uncover(out, &self.events);
                    load_want(scene, out, false, &jobs);
                }
            }
        }
        // A transition surface that never reported: go on without it.
        let late = out.cover.as_ref().is_some_and(|c| matches!(&c.stage, Stage::Opening(at) | Stage::Taking(_, at) if now >= *at));
        if late {
            tracing::warn!("wallpaper transition on {}: the surface didn't report; showing the new wallpaper", out.name);
            let serial = out.cover.as_ref().map_or(0, |c| c.serial);
            let _ = self.events.send_blocking(Event::OverlayCancel(id, serial));
            self.on_overlay(id, serial, overlay::Reply::Failed, host);
        }
        let out = &mut self.outs[i];
        // Depth masks of the shown slots.
        let wanted_cut = out.current().and_then(|s| mask_for(scene, &s.want));
        let cur = out.cur;
        if let Some(slot) = out.slots[cur].as_mut() {
            match &wanted_cut {
                None if slot.cut.is_some() && !matches!(slot.cut_fade, CutFade::Out(_)) => {
                    slot.cut_fade = CutFade::Out(if self.alpha { now } else { now.checked_sub(CUTOUT_EXIT_FADE).unwrap_or(now) });
                    slot.cut_key = None;
                }
                Some(k) if slot.cut_key.as_ref() != Some(k) && slot.cut_loading.as_ref() != Some(k) => {
                    slot.cut_loading = Some(k.clone());
                    spawn_cut(id, slot.want.clone(), k.clone(), self.jobs_tx.clone(), self.waker.clone());
                }
                _ => {}
            }
        }
        // Animations and the clock layer.
        let animating = out.trans.is_some() || out.slots.iter().flatten().any(|s| matches!(s.cut_fade, CutFade::In(_) | CutFade::Out(_))) || out.widgets.gliding();
        if animating && !host.frame_ready(id) {
            return Ok(());
        }
        self.step_transition(host, i, now)?;
        let text = text_painter(&mut self.text, scene);
        decor(host, &mut self.outs[i], scene, text, self.viewport, &self.wshared)?;
        // The planes hold the pixels; the next repaint is a minute away.
        text.release_glyphs();
        let (tx, waker) = (&self.jobs_tx, &self.waker);
        for slot in self.outs[i].slots.iter_mut().flatten() {
            if std::mem::take(&mut slot.cut_refresh) && slot.cut_loading.is_none()
                && let Some(k) = slot.cut_key.clone()
            {
                tracing::debug!("depth cut-out: cutting the released subject again for a repaint");
                slot.cut_loading = Some(k.clone());
                spawn_cut(id, slot.want.clone(), k, tx.clone(), waker.clone());
            }
        }
        apply_alphas(host, &mut self.outs[i], self.alpha, now);
        let out = &mut self.outs[i];
        // (From after the painting, which the first frame would skip over.)
        let gliding = out.widgets.step_glides(host, id, geom.scale120, Instant::now());
        let animating = gliding || out.trans.is_some() || out.slots.iter().flatten().any(|s| matches!(s.cut_fade, CutFade::In(_) | CutFade::Out(_)));
        host.commit(id, animating)?;
        if let Some(serial) = out.swapped.take() {
            let _ = self.events.send_blocking(Event::OverlaySwapped(id, serial));
        }
        Ok(())
    }

    /// A transition surface covers its output (the new wallpaper is loaded
    /// now), took the new desktop (the planes change under it), or is not
    /// there (the change goes on without it).
    fn on_overlay(&mut self, id: u32, serial: u64, reply: overlay::Reply, host: &mut Host) {
        let Some(scene) = self.scene.as_ref() else { return };
        let Some(i) = self.outs.iter().position(|o| o.id == id) else { return };
        let out = &mut self.outs[i];
        let Some(cover) = out.cover.take_if(|c| c.serial == serial) else { return };
        let jobs = Jobs { tx: self.jobs_tx.clone(), waker: self.waker.clone() };
        match (cover.stage, reply) {
            (Stage::Opening(_), overlay::Reply::Covered) => {
                out.cover = Some(Cover { serial, stage: Stage::Loading });
                load_want(scene, out, true, &jobs);
            }
            (Stage::Opening(_), _) => {
                out.play_transition = Some(WallpaperTransition::Fade);
                load_want(scene, out, false, &jobs);
            }
            // Its picture is on the way and fades in.
            (Stage::Loading, overlay::Reply::Failed) => out.play_transition = Some(WallpaperTransition::Fade),
            (stage @ Stage::Loading, _) => out.cover = Some(Cover { serial, stage }),
            (Stage::Taking(taking, _), reply) => {
                let Taking { want, frame, under, tone, cut } = *taking;
                let frame = Arc::try_unwrap(frame).or_else(|shared| shared.duplicate());
                let shown = frame.and_then(|mut frame| {
                    mandara_core::shm_canvas::restore(&mut frame, &under);
                    drop(under);
                    let ring_bands = Vec::new();
                    let text = text_painter(&mut self.text, scene);
                    let mut cx = BakeCx { text, viewport: self.viewport, wshared: &self.wshared, ring_bands: &ring_bands };
                    show(host, out, want, paint::Background { frame, tone }, cut, scene, self.alpha, &mut cx, Plan::Cut, &mut self.backdrop)
                });
                match shown {
                    Ok(()) if reply == overlay::Reply::Taken => out.swapped = Some(serial),
                    Ok(()) => {}
                    Err(err) => {
                        tracing::warn!("wallpaper on {}: {err:#}", out.name);
                        // The surface must not play over planes that couldn't change.
                        let _ = self.events.send_blocking(Event::OverlayCancel(id, serial));
                    }
                }
            }
        }
    }

    /// Advances a running wallpaper transition.
    fn step_transition(&mut self, host: &mut Host, i: usize, now: Instant) -> anyhow::Result<()> {
        let alpha = self.alpha;
        let out = &mut self.outs[i];
        let (id, to) = (out.id, out.cur);
        let Some(t) = out.trans.as_ref() else { return Ok(()) };
        let Some(geom) = out.geom else { return Ok(()) };
        let p = (now.saturating_duration_since(t.start).as_secs_f32() / t.dur.as_secs_f32().max(f32::EPSILON)).clamp(0.0, 1.0);
        let e = smoothstep(p);
        match t.kind {
            WallpaperTransition::Fade if alpha => host.set_alpha(id, WALLPAPER[to], e),
            WallpaperTransition::Wipe | WallpaperTransition::Grow | WallpaperTransition::Ripple | WallpaperTransition::Tide | WallpaperTransition::Tear => host.set_view(id, WALLPAPER[to], Some(reveal(t.kind, e, geom, t.rtl))),
            _ => {}
        }
        // No free buffer for the wallpaper's own pixels, or no backdrop yet
        // for one that stays still: the baked desktop
        // stays at full strength and the next frame tries again.
        if p >= 1.0 && !finish_transition(host, out, alpha, &mut self.backdrop)? {
            tracing::debug!("wallpaper transition: the wallpaper can't take over yet");
        }
        Ok(())
    }

    fn on_job(&mut self, job: Job, host: &mut Host) {
        match job {
            Job::Old { out, serial, result } => self.on_old(out, serial, result, host),
            Job::Loaded { out, serial, want, result } => {
                let Some(i) = self.outs.iter().position(|o| o.id == out) else { return };
                if self.outs[i].loading.as_ref().is_none_or(|(g, _)| *g != serial) {
                    return;
                }
                self.outs[i].loading = None;
                let Loaded { bg, cut, aux, subject } = match result {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::warn!("wallpaper: {err} (trying again in {} s)", LOAD_RETRY.as_secs());
                        // Said once, not on every retry (live scenes report
                        // their own problems).
                        let first = self.outs[i].failed.as_ref().is_none_or(|(w, _)| w.path != want.path);
                        if first && !want.live {
                            let _ = self.events.try_send(Event::LoadFailed(want.path.clone(), err));
                        }
                        self.outs[i].failed = Some((want, Instant::now()));
                        self.outs[i].play_transition = None;
                        uncover(&mut self.outs[i], &self.events);
                        return;
                    }
                };
                // Shown: a later failure of the same file is news again.
                self.outs[i].failed = None;
                let fits = self.outs[i].geom.is_some_and(|g| g.physical == want.size);
                let Some(scene) = self.scene.as_ref().filter(|_| fits) else {
                    self.outs[i].play_transition = None;
                    uncover(&mut self.outs[i], &self.events);
                    return;
                };
                let ring_bands = self.tap.as_ref().filter(|t| t.is_active()).map(|t| t.bands().to_vec()).unwrap_or_default();
                let text = text_painter(&mut self.text, scene);
                let mut cx = BakeCx { text, viewport: self.viewport, wshared: &self.wshared, ring_bands: &ring_bands };
                let kind = self.outs[i].play_transition.take().unwrap_or(scene.wallpaper.transition);
                self.outs[i].last_transition = Some(kind);
                let out = &mut self.outs[i];
                if out.cover.is_some() {
                    bring(out, want, Loaded { bg, cut, aux, subject }, kind, scene, host, &mut cx, &self.events);
                    return;
                }
                if let Err(err) = show(host, out, want, bg, cut, scene, self.alpha, &mut cx, Plan::Auto(kind), &mut self.backdrop) {
                    tracing::warn!("wallpaper on {}: {err:#}", out.name);
                }
            }
            Job::Cut { out, want, key, result } => {
                let alpha = self.alpha;
                let Some(o) = self.outs.iter_mut().find(|o| o.id == out) else { return };
                let Some(index) = o.slots.iter().position(|s| s.as_ref().is_some_and(|s| s.want == want)) else { return };
                let Some(slot) = o.slots[index].as_mut() else { return };
                if slot.cut_loading.as_ref() != Some(&key) {
                    return;
                }
                slot.cut_loading = None;
                // A re-cut of the shown subject (pixels released) keeps its fade.
                let refresh = slot.cut_key.as_ref() == Some(&key) && slot.cut.as_ref().is_some_and(|c| c.pixmap.is_none());
                match result {
                    Ok(Some(cut)) => {
                        slot.cut = Some(Arc::new(cut));
                        if !refresh {
                            slot.cut_fade = if alpha { CutFade::In(Instant::now()) } else { CutFade::Shown };
                        }
                    }
                    Ok(None) => slot.cut = None,
                    Err(err) => {
                        tracing::warn!("depth cut-out: {err}");
                        slot.cut = None;
                    }
                }
                slot.cut_key = Some(key);
                // Only this slot's plane changes (the other's key covers
                // what it depends on).
                o.painted.cut[index] = None;
            }
        }
    }

    /// The outgoing wallpaper is there again: bakes that desktop and opens
    /// the transition surface with it.
    fn on_old(&mut self, id: u32, serial: u64, result: Result<(paint::Background, Option<CutSource>), String>, host: &mut Host) {
        let Some(scene) = self.scene.as_ref() else { return };
        let Some(out) = self.outs.iter_mut().find(|o| o.id == id) else { return };
        if out.loading.as_ref().is_none_or(|(g, _)| *g != serial) {
            return;
        }
        let text = text_painter(&mut self.text, scene);
        let ring_bands = self.tap.as_ref().filter(|t| t.is_active()).map(|t| t.bands().to_vec()).unwrap_or_default();
        let mut cx = BakeCx { text, viewport: self.viewport, wshared: &self.wshared, ring_bands: &ring_bands };
        let kind = out.play_transition.unwrap_or(scene.wallpaper.transition);
        let request = result.and_then(|(old, cut)| {
            // A fade still running ends here, or the change does without.
            if !finish_transition(host, out, self.alpha, &mut self.backdrop).map_err(|e| format!("{e:#}"))? {
                return Err("the last transition is still on the planes".into());
            }
            old_desktop(out, old, cut, kind, scene, host, &mut cx).ok_or_else(|| "the output changed".into())
        });
        let opened = request.map(|req| self.events.send_blocking(Event::Overlay(Box::new(req))).is_ok());
        match opened {
            Ok(true) => out.cover = Some(Cover { serial, stage: Stage::Opening(Instant::now() + PENDING_SLACK) }),
            other => {
                // Without it the change plays on the planes.
                if let Err(err) = other {
                    tracing::warn!("wallpaper transition: {err}");
                }
                load_want(scene, out, false, &Jobs { tx: self.jobs_tx.clone(), waker: self.waker.clone() });
            }
        }
    }

    /// Desktop widgets: starts / stops their services and repaints their
    /// live planes (seconds, readings, visualizer frames) where due.
    fn step_widgets(&mut self, host: &mut Host, scene: &Scene, now: Instant) {
        let names: Vec<Vec<String>> = self.outs.iter().filter(|o| o.geom.is_some()).map(|o| o.aliases.clone()).collect();
        let refs: Vec<Vec<&str>> = names.iter().map(|n| n.iter().map(String::as_str).collect()).collect();
        widgets::step_services(&mut self.wshared, &scene.widgets, &refs, now);
        if scene.widgets.items.is_empty() {
            return;
        }
        let text = text_painter(&mut self.text, scene);
        let clock = chrono::Local::now();
        for out in &mut self.outs {
            let Some(geom) = out.geom else { continue };
            // Tone and subject come from the slot when it exists; without
            // one (no wallpaper set), auto ink falls back to the theme
            // primary, as the widgets' own planes do. Skipping the output
            // instead left a due visualizer frame unpainted, so its wake
            // came round at once, again and again.
            let slot = out.slots[out.live_slot()].as_ref();
            let aliases: Vec<&str> = out.aliases.iter().map(String::as_str).collect();
            let o = widgets::OutputCx {
                id: out.id,
                names: &aliases,
                logical: (geom.logical.0 as f32, geom.logical.1 as f32),
                physical: geom.physical,
                scale120: geom.scale120,
                tone: slot.map(|s| &s.tone),
                primary: scene.primary,
                fonts: &scene.fonts,
                depth: scene.wallpaper.depth_effect && scene.wallpaper.fill == WallpaperFill::Cover,
                subject: slot.and_then(|s| s.cut.as_deref()).map(|c| &c.map),
                safe: scene.safe_for(&out.aliases).scaled(geom.scale120 as f32 / mandara_core::shm_canvas::SCALE_DENOMINATOR as f32),
            };
            let started = Instant::now();
            match widgets::step_live(host, &mut out.widgets, &o, &scene.widgets, &self.wshared, text, clock, now) {
                Ok(true) => {
                    // What one live frame (seconds, readings, an animation)
                    // costs: `diagnostics frames` → `desktop_live_ms`.
                    crate::plugins::diagnostics::record_desktop_live(started.elapsed());
                    let _ = host.commit(out.id, true);
                }
                Ok(false) => {}
                Err(err) => tracing::warn!("desktop widgets on {}: {err:#}", out.name),
            }
        }
    }

    fn step_ring(&mut self, host: &mut Host, scene: &Scene, now: Instant) {
        let wants: Vec<bool> = self
            .outs
            .iter()
            .map(|o| scene.wallpaper.audio_ring && o.painted.geo.is_some() && scene.ring.contains(&o.name))
            .collect();
        if wants.iter().any(|w| *w) {
            if self.tap.is_none() && self.tap_tried.is_none_or(|t| t.elapsed() > SPECTRUM_RETRY) {
                self.tap_tried = Some(now);
                self.tap = mandara_services::spectrum::subscribe();
            }
        } else {
            self.tap = None;
        }
        let bands = self.tap.as_ref().filter(|t| t.is_active()).map(|t| t.bands());
        for (out, want) in self.outs.iter_mut().zip(wants) {
            let id = out.id;
            let target = if want && bands.is_some() { 1.0 } else { 0.0 };
            let dt = now.saturating_duration_since(out.ring_at).as_secs_f32().min(RING_MAX_DT_S);
            let due = out.ring_painted.is_none_or(|t| now.saturating_duration_since(t) >= RING_FRAME);
            if !due && out.ring > 0.0 {
                continue;
            }
            out.ring_at = now;
            out.ring += (target - out.ring) * (1.0 - (-dt * RING_EASE_RATE).exp());
            if out.ring < RING_REST && target == 0.0 {
                out.ring = 0.0;
            }
            // (It waits for a clock that is on its way.)
            let (Some(geo), Some(accent), false) = (out.painted.geo.clone(), out.painted.accent, out.widgets.clock_glides()) else {
                host.hide(id, RING);
                continue;
            };
            if out.ring > RING_DRAW_MIN {
                if !host.frame_ready(id) {
                    continue;
                }
                let levels = bands.map(|b| b.to_vec()).unwrap_or_default();
                let ring = out.ring;
                match host.paint(id, RING, Place::Rect(geo.ring), None, true, true, |pm| paint::paint_ring(pm, &geo, &levels, ring, accent)) {
                    Ok(true) => {
                        out.ring_painted = Some(now);
                        let _ = host.commit(id, true);
                    }
                    Ok(false) => {}
                    Err(err) => tracing::warn!("audio ring: {err:#}"),
                }
            } else if host.is_mapped(id, RING) {
                host.hide(id, RING);
                out.ring_painted = None;
                let _ = host.commit(id, false);
            }
        }
    }

    fn next_wake(&self, host: &Host, now: Instant) -> Option<Duration> {
        let scene = self.scene.as_ref()?;
        let mut wake: Option<Duration> = None;
        let mut at = |d: Duration| wake = Some(wake.map_or(d, |w| w.min(d)));
        if let Some(d) = self.videos.next_wake(now) {
            at(d);
        }
        // A canvas the compositor closed is made again after a wait.
        if let Some(d) = host.next_canvas_retry(now) {
            at(d);
        }
        if let Some(bd) = self.backdrop.host.as_ref()
            && let Some(d) = bd.next_canvas_retry(now)
        {
            at(d);
        }
        // Keep pumping the secondary socket while paints wait for Configure.
        if !self.backdrop.pending.is_empty() {
            at(BACKDROP_CONFIGURE_POLL);
        }
        for out in &self.outs {
            let animating = out.widgets.gliding() || out.trans.is_some() || out.slots.iter().flatten().any(|s| matches!(s.cut_fade, CutFade::In(_) | CutFade::Out(_)));
            if out.trans.as_ref().is_some_and(|t| t.held) {
                at(BACKDROP_CONFIGURE_POLL);
            } else if animating {
                // Woken by the frame callback; the timeout covers a hidden desktop.
                at(if host.frame_ready(out.id) { Duration::ZERO } else { FRAME_TIMEOUT });
            }
            if let Some(Stage::Opening(deadline) | Stage::Taking(_, deadline)) = out.cover.as_ref().map(|c| &c.stage) {
                at(deadline.saturating_duration_since(now));
            }
            if out.ring > 0.0 {
                at(frame_wake(RING_FRAME, out.ring_painted, host.frame_wait(out.id), now));
            } else if scene.ring.contains(&out.name) && scene.wallpaper.audio_ring {
                at(RING_POLL);
            }
            if out.painted.digits.is_some() {
                at(until_next_minute());
            }
            if !scene.widgets.items.is_empty() && out.geom.is_some() {
                let names: Vec<&str> = out.aliases.iter().map(String::as_str).collect();
                if let Some(d) = widgets::next_wake(&out.widgets, &names, &scene.widgets, &self.wshared, chrono::Local::now(), now, host.frame_wait(out.id)) {
                    at(d);
                }
            }
        }
        wake
    }
}

/// Widgets, and the depth clock's audio ring, stay live on an output a
/// window covers: the user asked for it
/// (`desktop.widgets.animate_while_covered`) and the session isn't `held`
/// (see [`session_held`]). Off, nothing else is read.
pub(crate) fn live_while_covered(cfg: &mandara_config::ShellConfig, held: impl FnOnce() -> bool) -> bool {
    cfg.desktop.widgets.animate_while_covered && !held()
}

/// The outputs the depth clock's audio ring listens on: those whose desktop
/// is `visible`, or all of them while `covered_live`
/// ([`live_while_covered`]).
fn ring_outputs(outputs: &[String], covered_live: bool, visible: impl Fn(&str) -> bool) -> Vec<String> {
    outputs.iter().filter(|o| covered_live || visible(o)).cloned().collect()
}

/// The session is locked or its screens are off: no desktop can be seen,
/// covered or not.
pub(crate) fn session_held(cx: &App) -> bool {
    crate::lock::is_locked() || crate::powerctl::idle::manager(cx).is_some_and(|m| m.read(cx).screens_off())
}

/// When a live plane painted at `last` (every `period`) next needs a step:
/// a period after its last paint, but never before the compositor can take
/// a frame. `frame_wait` is [`Host::frame_wait`], zero once the last frame
/// callback came or timed out. A covered output whose callbacks are
/// withheld would otherwise get a zero wait on every pass and spin until
/// the timeout; a callback that does arrive wakes the loop sooner.
pub(crate) fn frame_wake(period: Duration, last: Option<Instant>, frame_wait: Duration, now: Instant) -> Duration {
    last.map_or(Duration::ZERO, |t| period.saturating_sub(now.saturating_duration_since(t))).max(frame_wait)
}

/// The ready depth mask for `want`, if depth applies to it.
fn mask_for(scene: &Scene, want: &Want) -> Option<CutKey> {
    let w = &scene.wallpaper;
    if want.live || !((w.desktop_clock || scene.widgets.any_behind()) && w.depth_effect && w.fill == WallpaperFill::Cover) || video::is_video(&want.path) {
        return None;
    }
    scene.masks.get(&want.path).map(|m| (m.clone(), scene.mask_generation))
}

/// Where background jobs report.
struct Jobs {
    tx: mpsc::Sender<Job>,
    waker: Arc<Waker>,
}

/// Whether a change from `out`'s shown wallpaper to `want` plays on a
/// transition surface: then the wallpaper it starts from and that one's
/// depth mask. `kind` is the effect already chosen for this change (random
/// or fixed).
fn overlay_start(scene: &Scene, out: &Out, want: &Want, kind: WallpaperTransition) -> Option<(Want, Option<CutKey>)> {
    use crate::wallpaper_shader::{effective, uses_shader};
    let shown = out.current()?;
    let still = |w: &Want| !w.live && !video::is_video(&w.path);
    let plays = scene.overlay && uses_shader(effective(kind, scene.reduce_motion)) && still(want) && still(&shown.want) && shown.want.size == want.size;
    plays.then(|| (shown.want.clone(), shown.cut_key.clone()))
}

/// Closes `out`'s transition surface: its planes still show the desktop it
/// covers them with.
fn uncover(out: &mut Out, events: &async_channel::Sender<Event>) {
    if let Some(cover) = out.cover.take() {
        let _ = events.send_blocking(Event::OverlayCancel(out.id, cover.serial));
    }
}

/// Starts loading what `out` asked for last. `covered`: it plays on a
/// transition surface, which for Sketch needs a helper image too.
fn load_want(scene: &Scene, out: &Out, covered: bool, jobs: &Jobs) {
    let Some((serial, want)) = out.loading.clone() else { return };
    let mask = mask_for(scene, &want);
    let kind = crate::wallpaper_shader::effective(out.play_transition.unwrap_or(scene.wallpaper.transition), scene.reduce_motion);
    let sketch = (covered && kind == WallpaperTransition::Sketch).then(|| {
        let sk = &scene.wallpaper.sketch;
        let mask = crate::wallpaper_shader::existing_mask(&want.path, crate::depth::Request::of(&scene.wallpaper));
        (mask, sk.keep_outline.then_some((sk.ink, scene.primary)))
    });
    let (id, loader, tx, waker) = (out.id, out.loader.clone(), jobs.tx.clone(), jobs.waker.clone());
    let job = move || {
        let result = loader.run(serial, || load(&want, mask, sketch, &stale(&loader, serial)));
        let _ = tx.send(Job::Loaded { out: id, serial, want, result });
        waker.wake();
    };
    if let Err(err) = std::thread::Builder::new().name("mandara-wp-load".into()).spawn(job) {
        tracing::warn!("wallpaper loader: {err}");
    }
}

/// Says when a newer request than `serial` came.
fn stale(loader: &Arc<Loader>, serial: u64) -> Arc<dyn Fn() -> bool + Send + Sync> {
    let loader = loader.clone();
    Arc::new(move || loader.newest.load(Ordering::Acquire) != serial)
}

fn load(want: &Want, mask: Option<CutKey>, sketch: Option<SketchPrep>, stale: &Arc<dyn Fn() -> bool + Send + Sync>) -> Result<Loaded, String> {
    let mut bg = load_background(want, stale)?;
    let cut = match &mask {
        Some(k) => paint::cut_source(&bg.frame, &k.0).unwrap_or_else(|e| {
            tracing::warn!("depth cut-out: {e}");
            None
        }),
        None => None,
    }
    .zip(mask);
    let (mut aux, mut subject) = (None, false);
    if let Some((mask, keep)) = sketch {
        let mask = mask.and_then(|m| crate::wallpaper_shader::aux_mask(&m, want.fill, want.size));
        subject = mask.is_some();
        let keep = keep.map(|(ink, accent)| {
            let (line, _) = crate::wallpaper_shader::sketch_colours(ink, accent, crate::wallpaper_shader::dominant(&bg.tone));
            let [r, g, b, _] = line.to_rgba8();
            [r, g, b]
        });
        aux = Some(crate::wallpaper_shader::build_aux(bg.frame.data_mut(), want.size, mask.as_ref(), keep));
    }
    Ok(Loaded { bg, cut, aux, subject })
}

/// Reads `old`, the wallpaper `out` shows, again (the planes keep no copy).
fn spawn_old(out: &Out, old: Want, cut: Option<CutKey>, jobs: &Jobs) {
    let Some(serial) = out.loading.as_ref().map(|l| l.0) else { return };
    let (id, loader, tx, waker) = (out.id, out.loader.clone(), jobs.tx.clone(), jobs.waker.clone());
    let job = move || {
        let result = loader.run(serial, || {
            let bg = load_background(&old, &stale(&loader, serial))?;
            let cut = cut.and_then(|k| paint::cut_source(&bg.frame, &k.0).ok().flatten());
            Ok((bg, cut))
        });
        let _ = tx.send(Job::Old { out: id, serial, result });
        waker.wake();
    };
    if let Err(err) = std::thread::Builder::new().name("mandara-wp-load".into()).spawn(job) {
        tracing::warn!("wallpaper loader: {err}");
    }
}

fn spawn_cut(out: u32, want: Want, key: CutKey, tx: mpsc::Sender<Job>, waker: Arc<Waker>) {
    let job = move || {
        let color = crate::wallpaper_fill::fill_color(&want.fill_color);
        let result = crate::wallpaper_fill::cut_out(&want.path, want.size, color, &key.0, &mandara_config::paths::cache_dir());
        let _ = tx.send(Job::Cut { out, want, key, result });
        waker.wake();
    };
    if let Err(err) = std::thread::Builder::new().name("mandara-wp-cut".into()).spawn(job) {
        tracing::warn!("depth cut-out loader: {err}");
    }
}

/// Reads the wallpaper onto a canvas of its output's size.
fn load_background(want: &Want, stale: &Arc<dyn Fn() -> bool + Send + Sync>) -> Result<paint::Background, String> {
    crate::wallpaper_fill::load(&want.path, want.fill, want.size, crate::wallpaper_fill::fill_color(&want.fill_color), &mandara_config::paths::cache_dir(), stale)
}

/// What [`bake`] needs besides the output and the scene.
struct BakeCx<'a> {
    text: &'a mut TextPainter,
    /// The halo plane is scaled up by the compositor (`wp_viewporter`).
    viewport: bool,
    wshared: &'a widgets::Shared,
    /// Live audio levels for the ring (empty while silent).
    ring_bands: &'a [f32],
}

/// The shared text painter, synced with `scene`'s Arabic and user fallback
/// families (cached inside `TextPainter`).
fn text_painter<'a>(text: &'a mut Option<TextPainter>, scene: &Scene) -> &'a mut TextPainter {
    let text = text.get_or_insert_with(TextPainter::new);
    text.set_fallbacks(&scene.fonts.arabic, &scene.fonts.fallbacks);
    text
}

fn write_root_pixels(dst: &mut [u8], src: &Frame, abgr: bool) {
    if src.is_bgra() != abgr {
        dst.copy_from_slice(src.data());
        return;
    }
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.data().as_chunks::<4>().0.iter()) {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

/// Paints the wallpaper on the root for compositors that mirror only that
/// buffer (Umbriel's overview). It needs full resolution: a smaller copy is
/// stretched back up by the compositor and looks blurry. The fallback is
/// recorded too, for when `commit` cannot reuse the pixel root.
/// Returns whether the pixel buffer was attached (`false` when the canvas
/// is not ready or the upload failed — callers that queue paints keep them).
fn paint_overview_root(host: &mut Host, id: u32, frame: &Frame, fallback: Option<[u8; 4]>) -> bool {
    host.set_base(id, fallback);
    let size = (frame.width(), frame.height());
    match host.set_base_pixels(id, size, |dst, abgr| write_root_pixels(dst, frame, abgr)) {
        Ok(true) => true,
        Ok(false) => false,
        Err(err) => {
            tracing::warn!("wallpaper overview root: {err:#}");
            false
        }
    }
}

/// The surface Niri keeps in place behind its workspaces
/// (`place-within-backdrop`): seen in the Overview and between workspaces,
/// and through them with [`Want::still`].
struct Backdrop {
    /// `None` on every other compositor.
    host: Option<Host>,
    /// Wallpapers waiting for their canvas to configure.
    pending: HashMap<u32, Frame>,
}

impl Backdrop {
    /// Shows `frame` on `id`. A copy waits only when that canvas is not
    /// configured yet.
    fn paint(&mut self, id: u32, frame: &Frame) {
        if self.host.is_none() || self.show(id, frame) {
            return;
        }
        match frame.duplicate() {
            Ok(copy) => {
                self.pending.insert(id, copy);
            }
            Err(err) => tracing::warn!("niri wallpaper backdrop: {err:#}"),
        }
    }

    /// Shows `frame` on `id` if that canvas takes it right now.
    fn show(&mut self, id: u32, frame: &Frame) -> bool {
        self.pending.remove(&id);
        let Some(bd) = self.host.as_mut() else { return false };
        let _ = bd.pump();
        bd.ensure_canvas(id, None);
        let _ = bd.pump();
        backdrop_ready(bd, id) && show_on_backdrop(bd, id, frame)
    }

    fn clear(&mut self, id: u32) {
        self.pending.remove(&id);
        let Some(bd) = self.host.as_mut() else { return };
        hide_backdrop_video(bd, id);
        bd.set_base(id, None);
        let _ = bd.commit(id, false);
    }

    /// Reads the connection and paints any wallpaper that was waiting for
    /// its canvas to configure.
    fn pump(&mut self) {
        let Some(bd) = self.host.as_mut() else { return };
        if let Err(err) = bd.pump() {
            // Asking a lost connection again would never end.
            tracing::warn!("niri wallpaper backdrop: {err:#}");
            self.host = None;
            self.pending.clear();
            return;
        }
        self.pending.retain(|id, frame| !(backdrop_ready(bd, *id) && show_on_backdrop(bd, *id, frame)));
    }
}

fn backdrop_ready(bd: &Host, id: u32) -> bool {
    bd.outputs().iter().any(|o| o.id == id && o.logical.is_some())
}

/// `false` when it has to be tried again.
fn show_on_backdrop(bd: &mut Host, id: u32, frame: &Frame) -> bool {
    if !paint_overview_root(bd, id, frame, None) {
        return false;
    }
    hide_backdrop_video(bd, id);
    match bd.commit(id, false) {
        Ok(_) => true,
        Err(err) => {
            tracing::warn!("niri wallpaper backdrop: {err:#}");
            false
        }
    }
}

/// Takes away the planes a video that stays still played on.
fn hide_backdrop_video(bd: &mut Host, id: u32) {
    for plane in WALLPAPER.into_iter().chain([video::FILL_PLANE]) {
        if bd.is_mapped(id, plane) {
            bd.remove_plane(id, plane);
        }
    }
}

/// Puts a freshly loaded wallpaper on screen (starting its transition).
#[allow(clippy::too_many_arguments)]
fn show(
    host: &mut Host,
    out: &mut Out,
    want: Want,
    bg: paint::Background,
    cut: Option<(CutSource, CutKey)>,
    scene: &Scene,
    alpha: bool,
    cx: &mut BakeCx<'_>,
    plan: Plan,
    backdrop: &mut Backdrop,
) -> anyhow::Result<()> {
    let id = out.id;
    // An interrupted transition ends where it is. If its wallpaper cannot
    // get its own pixels back right now, its plane still holds a baked
    // desktop that must not become the outgoing one: cut to the new one.
    let mut cut_in = false;
    if out.trans.is_some() && !finish_transition(host, out, alpha, backdrop)? {
        out.trans = None;
        cut_in = true;
    }
    let first = out.current().is_none();
    let size_changed = out.current().is_some_and(|s| s.want.size != want.size);
    let incoming = if first { out.cur } else { 1 - out.cur };
    let from = out.cur;
    // Reduced motion fades; what a transition surface would play, the
    // planes crop and fade (`WallpaperTransition::software`).
    let kind = match plan {
        Plan::Auto(kind) => crate::wallpaper_shader::effective(kind, scene.reduce_motion).software(),
        Plan::Cut => WallpaperTransition::None,
    };
    let instant = want.live || out.current().is_some_and(|s| s.want.live || s.want.still != want.still) || cut_in || first || size_changed || kind == WallpaperTransition::None || (kind == WallpaperTransition::Fade && !alpha) || (kind != WallpaperTransition::Fade && !host.supports_viewport());
    let animated = !instant && incoming != from;
    host.hide(id, WALLPAPER[incoming]);
    host.hide(id, CUT[incoming]);
    host.set_view(id, WALLPAPER[incoming], None);
    host.set_alpha(id, WALLPAPER[incoming], 1.0);
    let (cut, cut_key) = match cut {
        Some((c, k)) => (Some(Arc::new(c)), Some(k)),
        None => (None, None),
    };
    let slot = Slot { want: want.clone(), tone: bg.tone, cut, cut_key, cut_fade: CutFade::Shown, cut_loading: None, cut_refresh: false };
    let mut frame = bg.frame;
    // Live scenes sit on Background under a transparent canvas; an opaque
    // root would cover them. Otherwise, on Umbriel, the root carries the
    // wallpaper for its overview, which mirrors only that buffer; elsewhere
    // nothing reads it, so it stays a 1 × 1 fill instead of a full-output
    // copy of the plane's pixels. Hyprland's fallback is opaque black so the
    // wallpaper planes still composite.
    if want.live {
        host.set_base(id, None);
    } else if overview_mirrors_root() {
        paint_overview_root(host, id, &frame, hyprland_opaque_root());
    } else {
        host.set_base(id, hyprland_opaque_root());
    }
    // Niri's Overview / between-workspace backdrop is a separate surface:
    // keep it filled even when the interactive root stays transparent.
    // One that stays still is seen there through this canvas too, so it
    // changes once the transition over it is done.
    let behind = if want.still && animated { Some(frame.duplicate()?) } else { None };
    if behind.is_none() {
        backdrop.paint(id, &frame);
    }
    // A transition shows the whole incoming desktop on the incoming plane
    // (module docs), baked onto the frame the loader filled; what it covers
    // is put back at its end.
    let (mut baked, mut under) = (None, Vec::new());
    if !want.live {
        if animated {
            let mut canvas = paint::Undoable { frame: &mut frame, under };
            baked = bake(&mut canvas, out, &slot, scene, cx);
            // One that stays still has its own pixels in `behind`.
            under = if want.still { Vec::new() } else { canvas.under };
        }
        if (animated || !want.still) && host.attach(id, WALLPAPER[incoming], frame, !under.is_empty())?.is_err() {
            anyhow::bail!("the output is not ready for the wallpaper");
        }
    }
    out.slots[incoming] = Some(slot);
    out.cur = incoming;
    out.painted.cut[incoming] = None;
    if !animated {
        out.trans = None;
        host.hide(id, video::FILL_PLANE);
        if incoming != from {
            host.hide(id, WALLPAPER[from]);
            host.hide(id, CUT[from]);
            out.slots[from] = None;
        }
    } else {
        let geom = out.geom.unwrap_or(Geom { logical: want.size, physical: want.size, scale120: mandara_core::shm_canvas::SCALE_DENOMINATOR });
        let dur = Duration::from_millis(scene.wallpaper.crossfade_ms.max(MIN_TRANSITION_MS));
        match kind {
            WallpaperTransition::Fade => host.set_alpha(id, WALLPAPER[incoming], 0.0),
            _ => host.set_view(id, WALLPAPER[incoming], Some(reveal(kind, 0.0, geom, scene.rtl))),
        }
        out.trans = Some(Trans { from, kind, start: Instant::now(), dur, rtl: scene.rtl, under, behind, held: false, baked_cut: baked == Some(true) });
    }
    Ok(())
}

/// Whether the compositor's overview shows only the canvas root (Umbriel),
/// so the root must hold the wallpaper's pixels.
fn overview_mirrors_root() -> bool {
    mandara_compositor::detected() == Some(mandara_compositor::CompositorKind::Umbriel)
}

/// Opaque black root under wallpaper planes on Hyprland; elsewhere the
/// root is transparent, or carries the wallpaper copy on Umbriel. On
/// Umbriel it is used only when that copy cannot be painted; live scenes
/// keep a transparent root.
fn hyprland_opaque_root() -> Option<[u8; 4]> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").map(|_| [0, 0, 0, 255])
}

/// How the change to a wallpaper toned `tone` looks on `out`'s surface.
fn look(host: &Host, out: &Out, geom: Geom, kind: WallpaperTransition, tone: &RgbImage, subject: bool, scene: &Scene) -> crate::wallpaper_shader::Look {
    use crate::wallpaper_shader::{Look, dominant, fraction};
    let logical = (geom.logical.0 as f32, geom.logical.1 as f32);
    let pointer = host.pointer().filter(|p| p.0 == out.id).map(|p| (p.1 as f32, p.2 as f32));
    let origin = if scene.wallpaper.transition_origin == mandara_config::desktop::TransitionOrigin::Pointer { fraction(pointer, logical) } else { [0.5, 0.5] };
    Look {
        kind,
        origin,
        focus: fraction(pointer, logical),
        seed: (out.serial as u32).wrapping_mul(0x9e37_79b9) ^ out.id,
        intensity: scene.intensity,
        logical,
        scale: geom.physical.0 as f32 / logical.0.max(1.0),
        rtl: scene.rtl,
        accent: scene.primary,
        dominant: dominant(tone),
        sketch: scene.wallpaper.sketch.clone(),
        subject,
    }
}

/// The request that covers `out` with its own desktop: `old`, the wallpaper
/// it shows, with `cut`, its subject (the planes released those pixels),
/// and all that its live planes show. `None` when `old` no longer fits.
fn old_desktop(out: &Out, old: paint::Background, cut: Option<CutSource>, kind: WallpaperTransition, scene: &Scene, host: &Host, cx: &mut BakeCx<'_>) -> Option<overlay::Request> {
    let (geom, shown) = (out.geom?, out.current()?);
    let mut frame = old.frame;
    if geom.physical != (frame.width(), frame.height()) {
        return None;
    }
    let slot = Slot { want: shown.want.clone(), tone: shown.tone.clone(), cut: cut.map(Arc::new).or_else(|| shown.cut.clone()), cut_key: shown.cut_key.clone(), cut_fade: CutFade::Shown, cut_loading: None, cut_refresh: false };
    bake(&mut frame.pixmap()?, out, &slot, scene, cx);
    let kind = crate::wallpaper_shader::effective(kind, scene.reduce_motion);
    Some(overlay::Request {
        out: out.id,
        serial: out.serial,
        output: out.name.clone(),
        logical: geom.logical,
        look: look(host, out, geom, kind, &old.tone, false, scene),
        from: crate::wallpaper_shader::Image::from_frame(frame),
        duration: Duration::from_millis(scene.wallpaper.crossfade_ms.max(MIN_TRANSITION_MS)),
    })
}

/// Bakes the incoming desktop, as the planes will show it, and hands it to
/// `out`'s transition surface.
#[allow(clippy::too_many_arguments)]
fn bring(out: &mut Out, want: Want, loaded: Loaded, kind: WallpaperTransition, scene: &Scene, host: &Host, cx: &mut BakeCx<'_>, events: &async_channel::Sender<Event>) {
    let (Some(geom), Some(serial)) = (out.geom, out.cover.as_ref().map(|c| c.serial)) else { return };
    let Loaded { bg, cut, aux, subject } = loaded;
    let paint::Background { mut frame, tone } = bg;
    let (cut, cut_key) = cut.map_or((None, None), |(c, k)| (Some(Arc::new(c)), Some(k)));
    let slot = Slot { want: want.clone(), tone, cut, cut_key, cut_fade: CutFade::Shown, cut_loading: None, cut_refresh: false };
    let mut canvas = paint::Undoable { frame: &mut frame, under: Vec::new() };
    bake(&mut canvas, out, &slot, scene, cx);
    let under = canvas.under;
    frame.to_bgra();
    let frame = Arc::new(frame);
    let kind = crate::wallpaper_shader::effective(kind, scene.reduce_motion);
    let look = look(host, out, geom, kind, &slot.tone, subject, scene);
    let incoming = overlay::Incoming { to: crate::wallpaper_shader::Image::shared(frame.clone()), aux, look };
    let Slot { tone, cut, cut_key, .. } = slot;
    let cut = cut.and_then(Arc::into_inner).zip(cut_key);
    // A shell that is gone has no surface either: the deadline shows it.
    let _ = events.send_blocking(Event::OverlayBring(out.id, serial, Box::new(incoming)));
    out.cover = Some(Cover { serial, stage: Stage::Taking(Box::new(Taking { want, frame, under, tone, cut }), Instant::now() + PENDING_SLACK) });
}

/// Ends the running transition: the incoming wallpaper stays alone, with
/// its own pixels painted back over the baked desktop (the live planes
/// switch to it in the same commit). `false` while no buffer is free for
/// that, or the backdrop can't show it yet: the transition stays, at its end, for the next frame to finish.
fn finish_transition(host: &mut Host, out: &mut Out, alpha: bool, backdrop: &mut Backdrop) -> anyhow::Result<bool> {
    let id = out.id;
    let Some(t) = out.trans.as_ref() else { return Ok(true) };
    // A plane of another size is replaced by the reload that size change
    // started.
    let fits = out.geom.zip(out.current()).is_some_and(|(g, slot)| g.physical == slot.want.size);
    if fits && !t.under.is_empty() && !host.repair(id, WALLPAPER[out.cur], &t.under)? {
        return Ok(false);
    }
    // Behind first: this plane still covers it with the same picture.
    if let Some(t) = out.trans.as_mut()
        && let Some(frame) = &t.behind
        && !backdrop.show(id, frame)
    {
        t.held = true;
        return Ok(false);
    }
    let Some(mut t) = out.trans.take() else { return Ok(true) };
    if t.behind.is_some() {
        backdrop.pump();
        host.hide(id, WALLPAPER[out.cur]);
    }
    // Up to half a frame of pixels, needed until here.
    if !std::mem::take(&mut t.under).is_empty() {
        mandara_services::memory::request_trim();
    }
    host.set_alpha(id, WALLPAPER[out.cur], 1.0);
    host.set_view(id, WALLPAPER[out.cur], None);
    host.hide(id, video::FILL_PLANE);
    if t.from != out.cur {
        host.hide(id, WALLPAPER[t.from]);
        host.hide(id, CUT[t.from]);
        out.slots[t.from] = None;
        out.painted.cut[t.from] = None;
    }
    // A subject cut out after the desktop was baked was not on screen:
    // it fades in now, as one arriving at rest does.
    if !t.baked_cut
        && alpha
        && let Some(slot) = out.slots[out.cur].as_mut()
        && slot.cut.is_some()
        && !matches!(slot.cut_fade, CutFade::Out(_))
    {
        slot.cut_fade = CutFade::In(Instant::now());
    }
    out.painted.cut[out.cur] = None;
    Ok(true)
}

/// The incoming wallpaper's crop at eased progress `e` (wipe from the
/// reading side; grow and ripple from the centre, as a rectangle; tide
/// from the bottom edge; tear as a band opening from the middle seam).
fn reveal(kind: WallpaperTransition, e: f32, g: Geom, rtl: bool) -> View {
    let (lw, lh) = (g.logical.0.max(1) as i32, g.logical.1.max(1) as i32);
    let (pw, ph) = (g.physical.0 as f64, g.physical.1 as f64);
    let (x, y, w, h) = match kind {
        WallpaperTransition::Grow | WallpaperTransition::Ripple => {
            let (w, h) = (((lw as f32 * e).round() as i32).max(1), ((lh as f32 * e).round() as i32).max(1));
            ((lw - w) / 2, (lh - h) / 2, w, h)
        }
        WallpaperTransition::Tide => {
            let h = ((lh as f32 * e).round() as i32).max(1);
            (0, lh - h, lw, h)
        }
        WallpaperTransition::Tear => {
            let w = ((lw as f32 * e).round() as i32).max(1);
            ((lw - w) / 2, 0, w, lh)
        }
        _ => {
            let w = ((lw as f32 * e).round() as i32).max(1);
            (if rtl { lw - w } else { 0 }, 0, w, lh)
        }
    };
    let (sx, sy) = (pw / lw as f64, ph / lh as f64);
    let src_x = (x as f64 * sx).clamp(0.0, pw - 1.0);
    let src_y = (y as f64 * sy).clamp(0.0, ph - 1.0);
    let src_w = (w as f64 * sx).clamp(1.0, pw - src_x);
    let src_h = (h as f64 * sy).clamp(1.0, ph - src_y);
    View { source: (src_x, src_y, src_w, src_h), dest: (x, y, w, h) }
}

/// Lays out and paints the clock layer (only the planes whose content
/// changed) and the depth cut-out over it, for the live slot
/// ([`Out::live_slot`]).
///
/// Widgets-tab items need only the output's geometry: they paint even when
/// the wallpaper slot is not ready yet (still loading, failed, or no image
/// at all). The depth clock and subject cut-out still wait for a slot.
fn decor(host: &mut Host, out: &mut Out, scene: &Scene, text: &mut TextPainter, viewport: bool, wshared: &widgets::Shared) -> anyhow::Result<()> {
    let id = out.id;
    let cfg = &scene.wallpaper;
    let has_widgets = !scene.widgets.items.is_empty();
    let live = out.live_slot();
    let Some(geom) = out.geom else {
        hide_decor(host, out);
        return Ok(());
    };
    let names: Vec<String> = out.aliases.clone();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let frame = out.slots[live].as_ref().filter(|_| clock_shows_here(scene, &names)).map(|slot| ClockFrame::new(scene, &out.aliases, geom, &slot.tone, text));
    out.widgets.keep_still(out.trans.is_some() || out.cover.is_some());
    let visible = names.iter().any(|name| scene.widgets.visible.iter().any(|v| v == name));
    let o = output_cx(out, scene, geom, &names, None, None);
    if out.widgets.clock_goes(host, &o, frame.as_ref().map(|f| f.shown(cfg, viewport)), visible && !scene.editing) {
        (out.painted.halo, out.painted.digits, out.painted.pill) = (None, None, None);
    }
    // (The last widget fades out before all is put away.)
    if !(cfg.desktop_clock || has_widgets || out.widgets.any()) {
        hide_decor(host, out);
        return Ok(());
    }
    let legacy = if let Some(frame) = frame {
        depth_clock(host, out, scene, text, viewport, geom, frame)?
    } else {
        if out.painted.geo.is_some() || out.painted.digits.is_some() || out.painted.halo.is_some() || out.painted.pill.is_some() {
            for p in [RING, HALO, DIGITS, PILL] {
                host.hide(id, p);
            }
            out.painted.halo = None;
            out.painted.digits = None;
            out.painted.pill = None;
            out.painted.geo = None;
            out.painted.accent = None;
        }
        None
    };

    // Desktop widgets: their planes, and where the subject must cover them.
    // Run with an empty list too: the planes of widgets that went away (or
    // were switched off) are removed there, not just forgotten. Tone and
    // subject come from the slot when it exists; without one, auto ink
    // falls back to the theme primary (#268).
    let layers = {
        let slot = out.slots[live].as_ref();
        let tone = slot.map(|s| &s.tone);
        let subject = slot.and_then(|s| s.cut.as_deref()).map(|c| &c.map);
        let wallpaper_key = key(slot.map(|s| &s.want.path));
        let o = output_cx(out, scene, geom, &names, tone, subject);
        widgets::step_static(host, &mut out.widgets, &o, &scene.widgets, wshared, text, chrono::Local::now(), wallpaper_key)?
    };

    // Layer 3: the live slot's subject over the clock layer and the widgets
    // behind it. The other slot has no plane: during a transition it is
    // the incoming one, baked into its wallpaper plane.
    let clock = legacy.as_ref().map(|(geo, _)| geo);
    let cut_now = out.slots[live].as_ref().and_then(|s| s.cut.as_deref());
    // While editing, the subject covers all it can at once: a widget
    // dragged behind it then never makes it cut a larger area again (that
    // repaint cost most of each drag step at 4K). Drawing the subject over
    // the wallpaper it comes from changes no pixel.
    let reach = match cut_now {
        Some(c) if scene.editing && !layers.behind.is_empty() => layers.reach.union(&c.rect),
        _ => layers.reach,
    };
    let plan = subject_plan(clock, cfg, cut_now, reach, geom);
    let release = RELEASE_CUT_PIXELS && !scene.editing;
    for (s, &plane) in CUT.iter().enumerate() {
        let shown = if s == live { out.slots[s].as_ref().and_then(|slot| slot.cut.clone()) } else { None };
        let Some(cut) = shown else {
            host.hide(id, plane);
            out.painted.cut[s] = None;
            continue;
        };
        let (rect, limit) = (plan.rect, plan.limit);
        if rect.is_empty() || limit <= 0.0 {
            host.hide(id, plane);
            out.painted.cut[s] = None;
            // Nothing on this layer sits under the subject: don't keep its
            // pixels (a 4K subject is ~14 MiB); a later overlap cuts it again.
            if release && cut.pixmap.is_some() && let Some(slot) = out.slots[s].as_mut() {
                slot.cut = Some(Arc::new(cut.released()));
            }
            continue;
        }
        let k = out.slots[s].as_ref().map(|slot| key((rect, limit, &slot.want, &slot.cut_key)));
        if out.painted.cut[s] == k {
            // Kept through edit mode: freed on the first pass after it.
            if release && cut.pixmap.is_some() && let Some(slot) = out.slots[s].as_mut() {
                slot.cut = Some(Arc::new(cut.released()));
            }
            continue;
        }
        if cut.pixmap.is_none() {
            // Released after the last paint: the loop re-cuts it (the
            // plane keeps its previous pixels meanwhile).
            if let Some(slot) = out.slots[s].as_mut() {
                slot.cut_refresh = true;
            }
            continue;
        }
        if host.paint(id, plane, Place::Rect(rect), None, false, true, |pm| paint::paint_cut(pm, &cut, rect, limit))? {
            out.painted.cut[s] = k;
            if release && let Some(slot) = out.slots[s].as_mut() {
                slot.cut = Some(Arc::new(cut.released()));
            }
        }
    }

    let order = stack_order(out.trans.as_ref().map(|t| t.from), out.cur, plan.pill_on_top, &layers.behind, &layers.front);
    if out.painted.order != order {
        host.set_order(id, &order);
        out.painted.order = order;
    }
    match legacy {
        Some((geo, ink)) => {
            out.painted.accent = Some(ink.accent);
            out.painted.geo = Some(geo);
        }
        None => {
            out.painted.accent = None;
            out.painted.geo = None;
        }
    }
    Ok(())
}

/// Whether the depth clock shows on the output known by `names`.
fn clock_shows_here(scene: &Scene, names: &[&str]) -> bool {
    scene.wallpaper.desktop_clock && (scene.depth_clock_displays.is_empty() || scene.depth_clock_displays.iter().any(|d| names.iter().any(|n| n.eq_ignore_ascii_case(d))))
}

/// The output as the desktop widgets see it, over the wallpaper `tone`
/// with the subject `subject`.
fn output_cx<'a>(out: &Out, scene: &'a Scene, geom: Geom, names: &'a [&'a str], tone: Option<&'a RgbImage>, subject: Option<&'a image::GrayImage>) -> widgets::OutputCx<'a> {
    let cfg = &scene.wallpaper;
    widgets::OutputCx {
        id: out.id,
        names,
        logical: (geom.logical.0 as f32, geom.logical.1 as f32),
        physical: geom.physical,
        scale120: geom.scale120,
        tone,
        primary: scene.primary,
        fonts: &scene.fonts,
        depth: cfg.depth_effect && cfg.fill == WallpaperFill::Cover,
        subject,
        safe: scene.safe_for(&out.aliases).scaled(geom.scale120 as f32 / mandara_core::shm_canvas::SCALE_DENOMINATOR as f32),
    }
}

/// How a depth subject goes over the clock layer.
#[derive(Copy, Clone, Debug, PartialEq)]
struct SubjectPlan {
    /// The date pill rises above the subject (it would be hidden).
    pill_on_top: bool,
    /// The subject plane (physical px; empty = no plane).
    rect: Rect,
    /// Its opacity: a subject may overlap the clock, never swallow it.
    limit: f32,
}

/// The subject plane for `cut` over the clock `clock` (when it shows here)
/// and widgets behind the subject reaching `widgets_reach`.
fn subject_plan(clock: Option<&DecorGeometry>, cfg: &WallpaperConfig, cut: Option<&CutSource>, widgets_reach: Rect, geom: Geom) -> SubjectPlan {
    let Some(cut) = cut else { return SubjectPlan { pill_on_top: false, rect: Rect::default(), limit: 0.0 } };
    let limit = match clock {
        Some(geo) => crate::depth::overlap_alpha(crate::depth::coverage(&cut.map, geo.digits_fraction(cfg.clock_style))),
        // Widgets alone: the subject is drawn in full.
        None => 1.0,
    };
    let pill_on_top = clock.is_some_and(|geo| geo.pill.is_some() && crate::depth::coverage(&cut.map, geo.pill_fraction()) * limit > PILL_LIFT);
    let reach = clock.map(|geo| geo.reach(!pill_on_top, cfg.audio_ring)).unwrap_or_default().union(&widgets_reach);
    let output = Rect::new(0, 0, geom.physical.0, geom.physical.1);
    SubjectPlan { pill_on_top, rect: snap(reach.intersect(&cut.rect), geom.scale120).intersect(&output), limit }
}

/// Plane stacking, bottom to top. At rest: the wallpaper, audio ring, halo,
/// digits, the date pill (below the subject unless lifted), widgets behind
/// the subject, the subject, widgets in front. During a transition from
/// slot `from` that is the outgoing desktop, and the incoming wallpaper
/// plane (the whole incoming desktop baked in, [`bake`]) goes over it all.
fn stack_order(from: Option<usize>, cur: usize, pill_on_top: bool, behind: &[usize], front: &[usize]) -> Vec<usize> {
    let live = from.unwrap_or(cur);
    let mut order = vec![WALLPAPER[1 - live], WALLPAPER[live], RING, HALO, DIGITS];
    if from.is_some() {
        // The incoming plane goes on top instead.
        order.remove(0);
    }
    order.insert(0, video::FILL_PLANE);
    if !pill_on_top {
        order.push(PILL);
    }
    order.extend(behind);
    order.extend([CUT[1 - live], CUT[live]]);
    if pill_on_top {
        order.push(PILL);
    }
    order.extend(front);
    if from.is_some() {
        order.push(WALLPAPER[1 - live]);
    }
    order
}

/// The depth clock's layout and ink over a wallpaper.
struct ClockFrame {
    geo: DecorGeometry,
    ink: desktop::Ink,
    lines: Vec<String>,
    safe: Insets,
    /// The families, the digits set in the clock's own font.
    fonts: FontNames,
    /// What the date pill is made of, if surfaces are glass.
    glass: Option<mandara_glass::Plate>,
}

impl ClockFrame {
    /// The clock of `scene` on an output known by `aliases`, inked for the
    /// wallpaper whose small copy is `tone`.
    fn new(scene: &Scene, aliases: &[String], geom: Geom, tone: &RgbImage, text: &mut TextPainter) -> Self {
        let cfg = &scene.wallpaper;
        let (lw, lh) = (geom.logical.0 as f32, geom.logical.1 as f32);
        let safe = scene.safe_for(aliases);
        let l = desktop::layout_in(lw, lh, cfg, safe);
        let tone = desktop::region_tone(tone, (l.center.0 / lw, l.center.1 / lh), (l.size * TONE_HALF_W_EM / lw, l.block_h * TONE_HALF_H_BLOCK / lh));
        let ink = desktop::ink_for(Some(tone), scene.primary);
        let lines = desktop::clock_lines(&chrono::Local::now().naive_local(), cfg.clock_style, scene.h24, scene.depth.eastern);
        let fonts = FontNames { display: scene.depth.family.clone().unwrap_or_else(|| scene.fonts.display.clone()), ..scene.fonts.clone() };
        let input = DecorInput { logical: (lw, lh), scale120: geom.scale120, cfg, lines: &lines, date: scene.date.as_ref(), ink, fonts: &fonts, safe, pill: paint::Pill::Own, two_tone: scene.depth.two_tone };
        let geo = DecorGeometry::new(&input, text);
        let names: Vec<&str> = aliases.iter().map(String::as_str).collect();
        let glass = geo.pill.and_then(|_| scene.widgets.plate(&names, geom.scale120));
        Self { geo, ink, lines, safe, fonts, glass }
    }

    /// What its ways go by: its look and where its planes are.
    fn shown(&self, cfg: &WallpaperConfig, viewport: bool) -> widgets::ClockShown {
        let geo = &self.geo;
        let pill = geo.pill.unwrap_or_default();
        let ((x0, y0, x1, y1), s) = (desktop::clock_box(&geo.layout, cfg), geo.scale);
        let whole = |plane, rect: Rect| widgets::Piece { plane, rect, buffer: (rect.w, rect.h) };
        let halo = widgets::Piece { buffer: if viewport { geo.halo_buffer } else { (geo.halo.w, geo.halo.h) }, ..whole(HALO, geo.halo) };
        widgets::ClockShown {
            look: {
                // (Asked for on every frame of its way.)
                let mut look = std::collections::hash_map::DefaultHasher::new();
                (std::mem::discriminant(&cfg.clock_style), &self.fonts.display, geo.pill.is_some()).hash(&mut look);
                look.finish()
            },
            outer: (x0 * s, y0 * s, (x1 - x0) * s, (y1 - y0) * s),
            pieces: [halo, whole(DIGITS, geo.digits), whole(PILL, pill)],
        }
    }

    fn pill<'a>(&'a self, scene: &Scene) -> paint::Pill<'a> {
        match (&self.glass, scene.widgets.grounds.as_deref()) {
            (Some(glass), _) => paint::Pill::Glass(glass, scene.widgets.on_surface),
            (None, Some(grounds)) => grounds.get(Container::Secondary as usize).map_or(paint::Pill::Own, |g| paint::Pill::Flat(g.plate, g.ink)),
            (None, None) => paint::Pill::Own,
        }
    }

    fn input<'a>(&'a self, scene: &'a Scene, geom: Geom) -> DecorInput<'a> {
        let logical = (geom.logical.0 as f32, geom.logical.1 as f32);
        DecorInput { logical, scale120: geom.scale120, cfg: &scene.wallpaper, lines: &self.lines, date: scene.date.as_ref(), ink: self.ink, fonts: &self.fonts, safe: self.safe, pill: self.pill(scene), two_tone: scene.depth.two_tone }
    }
}

/// [`depth_two_tone`] of the desktop's own depth clock.
pub fn two_tone(cfg: &mandara_config::ShellConfig) -> bool {
    cfg.desktop.widgets.depth_clock().is_some_and(|(_, clock)| depth_two_tone(clock, cfg))
}

/// Whether the depth clock's digits take turns in two colours: Material's do.
fn depth_two_tone(clock: &mandara_config::desktop_widgets::ClockWidget, cfg: &mandara_config::ShellConfig) -> bool {
    clock.face_options.two_tone || cfg.style.language == mandara_config::desktop::DesignLanguage::Material
}

/// The family of the depth clock's digits, unless it is the display face's.
fn depth_family(clock: &mandara_config::desktop_widgets::ClockWidget, fonts: &FontNames) -> Option<String> {
    (clock.look.font != mandara_config::desktop_widgets::FontRole::Display).then(|| widgets::draw::family(&fonts.for_look(Some(&clock.look)), clock.look.font).to_string())
}

/// The depth clock as Studio's preview shows it.
pub struct DepthPicture {
    pub image: image::RgbaImage,
    /// Where it lies on the preview, its pixels.
    pub rect: Rect,
    /// The box its place keeps clear of the edges (`x, y, w, h`), there too:
    /// without the picture's own margins.
    pub outer: (f32, f32, f32, f32),
    /// The point its place puts on the display, from `outer`'s corner.
    pub hold: (f32, f32),
}

/// What a preview of a display is painted for: `width` pixels for its
/// `logical` size, clear of `safe` (logical px) and over `tone`, a small
/// copy of its wallpaper.
pub struct DepthPreview<'a> {
    pub logical: (f32, f32),
    pub width: u32,
    pub safe: Insets,
    pub tone: Option<&'a RgbImage>,
    pub primary: Color,
}

/// Paints `cfg`'s depth clock, its digits and its date pill, as it stands on
/// that display ([`ClockFrame`]); `None` without one.
pub fn depth_preview(cfg: &mandara_config::ShellConfig, on: &DepthPreview<'_>, fonts: &FontNames, text: &mut TextPainter, cx: &App) -> Option<DepthPicture> {
    let (_, clock) = cfg.desktop.widgets.depth_clock()?;
    let (w, (lw, lh)) = (&cfg.wallpaper, on.logical);
    let l = desktop::layout_in(lw, lh, w, on.safe);
    let tone = on.tone.map(|tone| desktop::region_tone(tone, (l.center.0 / lw, l.center.1 / lh), (l.size * TONE_HALF_W_EM / lw, l.block_h * TONE_HALF_H_BLOCK / lh)));
    let lines = desktop::clock_lines(&chrono::Local::now().naive_local(), w.clock_style, cfg.general.clock_24h, desktop::depth_eastern(cfg));
    let date = w.show_date.then(|| desktop::date_line(cfg, w.show_weather, cx));
    let fonts = FontNames { display: depth_family(clock, fonts).unwrap_or_else(|| fonts.display.clone()), ..fonts.clone() };
    let scale120 = (on.width as f32 / lw * mandara_core::shm_canvas::SCALE_DENOMINATOR as f32).round() as u32;
    let input = DecorInput { logical: on.logical, scale120, cfg: w, lines: &lines, date: date.as_ref(), ink: desktop::ink_for(tone, on.primary), fonts: &fonts, safe: on.safe, pill: paint::Pill::Own, two_tone: depth_two_tone(clock, cfg) };
    let geo = DecorGeometry::new(&input, text);
    let rect = geo.pill.map_or(geo.digits, |pill| geo.digits.union(&pill));
    let mut all = tiny_skia::Pixmap::new(rect.w, rect.h)?;
    let mut lay = |at: Rect, draw: &mut dyn FnMut(&mut tiny_skia::PixmapMut<'_>)| {
        let mut plane = tiny_skia::Pixmap::new(at.w, at.h)?;
        draw(&mut plane.as_mut());
        paint::compose(&mut all.as_mut(), &plane, Rect::new(at.x - rect.x, at.y - rect.y, at.w, at.h), 1.0);
        Some(())
    };
    lay(geo.digits, &mut |plane| paint::paint_digits(plane, text, &geo, &input))?;
    if let Some(pill) = geo.pill {
        lay(pill, &mut |plane| paint::paint_pill(plane, text, &geo, &input))?;
    }
    let (x0, y0, x1, y1) = desktop::clock_box(&geo.layout, w);
    let s = geo.scale;
    let hold = ((geo.layout.center.0 - x0) * s, (geo.layout.center.1 - y0) * s);
    Some(DepthPicture { image: widgets::straight(all)?, rect, outer: (x0 * s, y0 * s, (x1 - x0) * s, (y1 - y0) * s), hold })
}

/// The depth clock's planes (glow, digits, date pill); returns its
/// geometry and ink for the subject and the audio ring.
fn depth_clock(host: &mut Host, out: &mut Out, scene: &Scene, text: &mut TextPainter, viewport: bool, geom: Geom, frame: ClockFrame) -> anyhow::Result<Option<(DecorGeometry, desktop::Ink)>> {
    let id = out.id;
    let cfg = &scene.wallpaper;
    let input = frame.input(scene, geom);
    let (geo, ink, l) = (&frame.geo, frame.ink, &frame.geo.layout);

    let k = key((geo.halo, geo.halo_buffer, ink.halo.to_rgba8(), l.center, l.size, l.block_h));
    if out.painted.halo != Some(k) {
        let place = if viewport { Place::Scaled { rect: geo.halo, buffer: geo.halo_buffer } } else { Place::Rect(geo.halo) };
        if !geo.halo.is_empty() && host.paint(id, HALO, place, None, false, true, |pm| paint::paint_halo(pm, geo, &ink))? {
            out.painted.halo = Some(k);
        }
    }
    let k = key((geo.digits, &frame.lines, ink.fg.to_rgba8(), input.two_tone.then(|| ink.accent.to_rgba8()), cfg.clock_style, &frame.fonts, l.size, l.line_h));
    if out.painted.digits != Some(k) && !geo.digits.is_empty() && host.paint(id, DIGITS, Place::Rect(geo.digits), None, false, true, |pm| paint::paint_digits(pm, text, geo, &input))? {
        out.painted.digits = Some(k);
    }
    match geo.pill {
        Some(rect) => {
            let k = key((rect, &scene.date, ink.fg.to_rgba8(), ink.light, &scene.fonts, l.k, frame.pill(scene).key()));
            if out.painted.pill != Some(k) && host.paint(id, PILL, Place::Rect(rect), None, false, true, |pm| paint::paint_pill(pm, text, geo, &input))? {
                out.painted.pill = Some(k);
            }
        }
        None => {
            host.hide(id, PILL);
            out.painted.pill = None;
        }
    }
    Ok(Some((frame.geo, ink)))
}

/// Paints, over `slot`'s wallpaper already in `pm`, everything the live
/// planes would show for it — audio ring, halo, digits, date pill, widgets
/// behind the subject, the subject, a lifted pill, widgets in front — with
/// the painters and decisions of [`decor`], composed as the compositor
/// stacks those planes ([`paint::compose`]). Run once when a transition
/// starts; `None` when there is nothing to draw, else whether the subject
/// was drawn.
fn bake(pm: &mut impl Canvas, out: &Out, slot: &Slot, scene: &Scene, cx: &mut BakeCx<'_>) -> Option<bool> {
    let geom = out.geom?;
    let cfg = &scene.wallpaper;
    let has_widgets = !scene.widgets.items.is_empty();
    if !(cfg.desktop_clock || has_widgets) {
        return None;
    }
    let names: Vec<&str> = out.aliases.iter().map(String::as_str).collect();
    let clock = clock_shows_here(scene, &names).then(|| ClockFrame::new(scene, &out.aliases, geom, &slot.tone, cx.text));
    let cut = slot.cut.as_deref();
    let o = output_cx(out, scene, geom, &names, Some(&slot.tone), cut.map(|c| &c.map));
    let now = chrono::Local::now();
    let layer = |r: Rect, paint: &mut dyn FnMut(&mut tiny_skia::PixmapMut<'_>)| {
        let mut plane = tiny_skia::Pixmap::new(r.w.max(1), r.h.max(1))?;
        paint(&mut plane.as_mut());
        Some(plane)
    };
    let plan_pill = subject_plan(clock.as_ref().map(|c| &c.geo), cfg, cut, Rect::default(), geom).pill_on_top;
    let mut pill = None;
    if let Some(frame) = &clock {
        let (geo, ink, input) = (&frame.geo, frame.ink, frame.input(scene, geom));
        let text = &mut *cx.text;
        if out.ring > RING_DRAW_MIN && let Some(p) = layer(geo.ring, &mut |p| paint::paint_ring(p, geo, cx.ring_bands, out.ring, ink.accent)) {
            pm.compose(&p, geo.ring, 1.0);
        }
        if !geo.halo.is_empty() {
            let (w, h) = if cx.viewport { geo.halo_buffer } else { (geo.halo.w, geo.halo.h) };
            if let Some(p) = layer(Rect::new(0, 0, w, h), &mut |p| paint::paint_halo(p, geo, &ink)) {
                pm.compose(&p, geo.halo, 1.0);
            }
        }
        if !geo.digits.is_empty() && let Some(p) = layer(geo.digits, &mut |p| paint::paint_digits(p, text, geo, &input)) {
            pm.compose(&p, geo.digits, 1.0);
        }
        pill = geo.pill.and_then(|r| layer(r, &mut |p| paint::paint_pill(p, text, geo, &input)).map(|p| (p, r)));
    }
    if !plan_pill && let Some((p, r)) = &pill {
        pm.compose(p, *r, 1.0);
    }
    let behind = if has_widgets { widgets::compose_side(pm, &o, &scene.widgets, cx.wshared, &out.widgets, cx.text, &now, true) } else { Rect::default() };
    let plan = subject_plan(clock.as_ref().map(|c| &c.geo), cfg, cut, behind, geom);
    let mut drew_cut = false;
    if let Some(c) = cut.filter(|c| c.pixmap.is_some())
        && !plan.rect.is_empty()
        && plan.limit > 0.0
        && let Some(p) = layer(plan.rect, &mut |p| paint::paint_cut(p, c, plan.rect, plan.limit))
    {
        pm.compose(&p, plan.rect, 1.0);
        drew_cut = true;
    }
    if plan_pill && let Some((p, r)) = &pill {
        pm.compose(p, *r, 1.0);
    }
    if has_widgets {
        widgets::compose_side(pm, &o, &scene.widgets, cx.wshared, &out.widgets, cx.text, &now, false);
    }
    Some(drew_cut)
}

fn hide_decor(host: &mut Host, out: &mut Out) {
    for p in [RING, HALO, DIGITS, PILL].into_iter().chain(CUT) {
        host.hide(out.id, p);
    }
    out.widgets.remove_all(host, out.id);
    let order = stack_order(out.trans.as_ref().map(|transition| transition.from), out.cur, false, &[], &[]);
    if out.painted.order != order {
        host.set_order(out.id, &order);
        out.painted.order = order;
    }
    let order = std::mem::take(&mut out.painted.order);
    out.painted = Painted { order, ..Painted::default() };
}

/// Alpha multipliers of the subject planes: their own fade in / out (a
/// wallpaper transition never fades them: the outgoing desktop stays whole
/// under the incoming one, [`stack_order`]).
fn apply_alphas(host: &mut Host, out: &mut Out, alpha: bool, now: Instant) {
    let id = out.id;
    for (s, &plane) in CUT.iter().enumerate() {
        let Some(slot) = out.slots[s].as_mut() else { continue };
        let fade = match slot.cut_fade {
            CutFade::Shown => 1.0,
            CutFade::In(t0) => {
                let f = now.saturating_duration_since(t0).as_secs_f32() / CUTOUT_FADE.as_secs_f32();
                if f >= 1.0 {
                    slot.cut_fade = CutFade::Shown;
                }
                smoothstep(f)
            }
            CutFade::Out(t0) => {
                let f = now.saturating_duration_since(t0).as_secs_f32() / CUTOUT_EXIT_FADE.as_secs_f32();
                if f >= 1.0 {
                    slot.cut = None;
                    slot.cut_fade = CutFade::Shown;
                    host.hide(id, plane);
                    out.painted.cut[s] = None;
                    continue;
                }
                1.0 - smoothstep(f)
            }
        };
        if alpha {
            host.set_alpha(id, plane, fade);
        }
    }
}

// ── Offscreen preview (same painters) ────────────────────────────────────

/// Composes exactly what the live canvas shows for `input` (wallpaper,
/// halo, digits, pill, depth subject; no audio ring) into a PNG.
pub fn render_preview(input: &desktop::PreviewInput) -> Result<serde_json::Value, String> {
    let (pw, ph) = input.size;
    let scale120 = ((input.scale.max(0.25)) * mandara_core::shm_canvas::SCALE_DENOMINATOR as f32).round() as u32;
    let scale = scale120 as f32 / mandara_core::shm_canvas::SCALE_DENOMINATOR as f32;
    let (lw, lh) = (pw as f32 / scale, ph as f32 / scale);
    let cfg = &input.cfg;
    let want = Want { path: input.wallpaper.clone(), live: false, still: false, fill: cfg.fill, fill_color: cfg.fill_color.clone(), size: (pw, ph) };
    let paint::Background { frame: mut canvas, tone } = load_background(&want, &(Arc::new(|| false) as _))?;
    let fonts = FontNames::from(&input.fonts);
    let mut info = serde_json::json!({ "path": input.out, "size": [pw, ph], "scale": scale, "clock": input.lines, "renderer": "software" });
    let ws = &input.widgets;
    let behind_widgets = ws.any_behind();
    let mut text = TextPainter::new();
    text.set_fallbacks(&fonts.arabic, &fonts.fallbacks);
    let depth = cfg.depth_effect && cfg.fill == WallpaperFill::Cover && !stays_still(cfg);
    let mask = if cfg.desktop_clock || behind_widgets {
        crate::depth::resolve(&input.wallpaper, if depth { crate::depth::Request::of(cfg) } else { None }, false)
    } else {
        Err("no clock or widget behind the subject".to_string())
    };
    let cut = match &mask {
        Ok(r) => paint::cut_source(&canvas, &r.path)?,
        Err(_) => None,
    };
    let now = chrono::Local::now();
    let names: [&str; 0] = [];
    let o = widgets::OutputCx { id: 0, names: &names, logical: (lw, lh), physical: (pw, ph), scale120, tone: Some(&tone), primary: input.primary, fonts: &fonts, depth, subject: None, safe: Insets::default() };
    let sampler = ws.items.iter().any(|w| matches!(w.kind, mandara_config::desktop_widgets::WidgetKind::Monitor(_))).then(|| {
        let mut s = widgets::sysmon::Sampler::waiting();
        let mut wants = widgets::sysmon::Wants::default();
        for w in &ws.items {
            if let mandara_config::desktop_widgets::WidgetKind::Monitor(m) = &w.kind {
                wants.add(&m.rows);
            }
        }
        // Two samples: rates and CPU load need a delta.
        s.sample(wants, Instant::now());
        std::thread::sleep(PREVIEW_SAMPLE_GAP);
        s.sample(wants, Instant::now());
        s
    });
    let bands = widgets::preview_bands();
    let mut canvas = canvas.pixmap().ok_or("bad canvas")?;
    let compose_widgets = |canvas: &mut tiny_skia::PixmapMut<'_>, text: &mut TextPainter, behind: bool| {
        for w in ws.items.iter().filter(|w| (w.place.depth == mandara_config::desktop_widgets::Depth::Behind && depth) == behind) {
            widgets::compose(canvas, w, &o, ws, sampler.as_ref(), text, &now, &bands);
        }
    };
    let mut limit = 1.0;
    let mut pill_on_top = false;
    let mut pill = None;
    let mut reach = None;
    if cfg.desktop_clock {
        let l = desktop::layout(lw, lh, cfg);
        let tone = desktop::region_tone(&tone, (l.center.0 / lw, l.center.1 / lh), (l.size * TONE_HALF_W_EM / lw, l.block_h * TONE_HALF_H_BLOCK / lh));
        let ink = desktop::ink_for(Some(tone), input.primary);
        let date = input.date.as_ref();
        let dinput = DecorInput { logical: (lw, lh), scale120, cfg, lines: &input.lines, date, ink, fonts: &fonts, safe: Default::default(), pill: paint::Pill::Own, two_tone: input.two_tone };
        let geo = DecorGeometry::new(&dinput, &mut text);
        let plane = |w: u32, h: u32| tiny_skia::Pixmap::new(w.max(1), h.max(1)).ok_or_else(|| "bad plane size".to_string());
        let mut halo = plane(geo.halo_buffer.0, geo.halo_buffer.1)?;
        paint::paint_halo(&mut halo.as_mut(), &geo, &ink);
        canvas.compose(&halo, geo.halo, 1.0);
        let mut digits = plane(geo.digits.w, geo.digits.h)?;
        paint::paint_digits(&mut digits.as_mut(), &mut text, &geo, &dinput);
        canvas.compose(&digits, geo.digits, 1.0);
        pill = match geo.pill {
            Some(r) => {
                let mut pm = plane(r.w, r.h)?;
                paint::paint_pill(&mut pm.as_mut(), &mut text, &geo, &dinput);
                Some((pm, r))
            }
            None => None,
        };
        // Same decisions as the live canvas: the subject may overlap the
        // clock but never swallow it; the pill rises above a subject that
        // would hide it.
        limit = cut.as_ref().map(|c| crate::depth::overlap_alpha(crate::depth::coverage(&c.map, geo.digits_fraction(cfg.clock_style)))).unwrap_or(0.0);
        let pill_cover = match (&cut, geo.pill) {
            (Some(c), Some(_)) => crate::depth::coverage(&c.map, geo.pill_fraction()),
            _ => 0.0,
        };
        pill_on_top = pill_cover * limit > PILL_LIFT;
        if !pill_on_top && let Some((pm, r)) = &pill {
            canvas.compose(pm, *r, 1.0);
        }
        reach = Some(geo.reach(!pill_on_top, cfg.audio_ring));
        let mask_info = match &mask {
            Ok(r) => serde_json::json!({ "mask": r.path, "source": r.source, "detail": r.detail, "drawn": limit, "pill_coverage": pill_cover, "pill_on_top": pill_on_top }),
            Err(e) => serde_json::json!({ "mask": null, "reason": e }),
        };
        info["depth"] = mask_info;
        info["ink"] = serde_json::json!(if ink.light { "light" } else { "dark" });
        info["planes"] = serde_json::json!({
            "halo": [geo.halo.x, geo.halo.y, geo.halo.w, geo.halo.h, geo.halo_buffer.0, geo.halo_buffer.1],
            "digits": [geo.digits.x, geo.digits.y, geo.digits.w, geo.digits.h],
            "pill": geo.pill.map(|r| vec![r.x as i64, r.y as i64, r.w as i64, r.h as i64]),
            "ring": [geo.ring.x, geo.ring.y, geo.ring.w, geo.ring.h],
        });
    }
    compose_widgets(&mut canvas, &mut text, true);
    // The subject over the clock layer (all of it when widgets sit behind:
    // where nothing is under it, it repeats the wallpaper's own pixels).
    if let Some(c) = &cut {
        let full = Rect::new(0, 0, pw, ph);
        let area = if behind_widgets { full } else { reach.unwrap_or_default() };
        let rect = snap(area.intersect(&c.rect), scale120).intersect(&full);
        if !rect.is_empty() && limit > 0.0 {
            let mut pm = tiny_skia::Pixmap::new(rect.w.max(1), rect.h.max(1)).ok_or("bad plane size")?;
            paint::paint_cut(&mut pm.as_mut(), c, rect, limit);
            canvas.compose(&pm, rect, 1.0);
            info["cut_plane"] = serde_json::json!([rect.x, rect.y, rect.w, rect.h]);
        }
    }
    if pill_on_top && let Some((pm, r)) = &pill {
        canvas.compose(pm, *r, 1.0);
    }
    compose_widgets(&mut canvas, &mut text, false);
    info["widgets"] = serde_json::json!(ws.items.iter().map(|w| w.id.clone()).collect::<Vec<_>>());
    // Straight alpha for PNG (the canvas is opaque).
    if let Some(dir) = input.out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    image::save_buffer_with_format(&input.out, canvas.data_mut(), pw, ph, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom() -> Geom {
        Geom { logical: (2560, 1440), physical: (3840, 2160), scale120: 180 }
    }

    #[test]
    fn only_the_display_whose_bar_grew_keeps_a_second_row_free() {
        let inset = |top| Insets { top, ..Insets::default() };
        let scene = Scene { safe_bar: inset(40.0), safe_apart: vec![("DP-2".into(), inset(70.0))], ..widgets_alone(widgets::WidgetScene::default()) };
        assert_eq!(scene.safe_for(&["DP-1".into()]).top, 40.0);
        assert_eq!(scene.safe_for(&["DP-2".into(), "Wide".into()]).top, 70.0);

        // The bar has displays of its own, whatever the older setting says.
        use mandara_config::outputs::{ScreenChoice, ScreenSet};
        let only = |name: &str| ScreenSet { show_on: ScreenChoice::Selected, outputs: vec![name.into()] };
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.displays.surfaces.bar = only("DP-1");
        cfg.bar_mut().displays = only("DP-2");
        let on = |cfg: &mandara_config::ShellConfig, output: &str| widgets::safe_insets_on(cfg, output, &Default::default());
        let [bar, none] = [true, false].map(|here| widgets::safe_insets(&cfg, here, &Default::default()));
        assert_eq!((on(&cfg, "DP-1"), on(&cfg, "DP-2")), (none, bar));
        assert!(bar.top > none.top);
        // Another bar is kept clear of as well, behind the main one or alone.
        let mut two = cfg.clone();
        let second = mandara_config::BarConfig { displays: ScreenSet::default(), ..two.bar().clone() };
        two.bars.bars.insert("second".into(), second);
        assert_eq!(on(&two, "DP-1"), bar);
        assert_eq!(on(&two, "DP-2").top, bar.top * 2.0 - none.top);
        // With the space the first keeps before the next.
        two.bar_mut().window_gap = 32.0;
        assert_eq!(on(&two, "DP-2").top, bar.top * 2.0 - none.top + 32.0);
        let bare = inset(5.0);
        let scene = Scene { displays: cfg.displays, safe_bare: bare, ..scene };
        assert_eq!(scene.safe_for(&["DP-2".into()]).top, 70.0, "read also where the older setting has no bar");
        assert_eq!(scene.safe_for(&["DP-3".into()]), bare);
    }

    #[test]
    fn calendars_gather_events_from_the_first_day_they_show() {
        use mandara_config::desktop_widgets::{Calendar, DateWidget, DesktopWidget, WidgetKind};
        let day = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let card = |calendar| {
            let mut date = DateWidget::default();
            date.locale.calendar = calendar;
            DesktopWidget { kind: WidgetKind::Date(date), ..Default::default() }
        };
        // 5 January 2027 is 26 Rajab 1448, a month that began on 11 December.
        let from = |items: &[DesktopWidget]| first_shown_day(items, day(2027, 1, 5), (1448, 7, 26), 0);
        assert_eq!(from(&[card(Calendar::Gregorian)]), day(2027, 1, 1));
        assert_eq!(from(&[card(Calendar::Both)]), day(2027, 1, 1));
        assert_eq!(from(&[card(Calendar::Gregorian), card(Calendar::Hijri)]), day(2026, 12, 11));
        // Early in a Hijri month a Gregorian card reaches further back.
        assert_eq!(first_shown_day(&[card(Calendar::Hijri), card(Calendar::Gregorian)], day(2027, 1, 15), (1448, 8, 6), 0), day(2027, 1, 1));
    }

    #[test]
    fn a_full_calendar_keeps_what_is_to_come() {
        let event = |start_ms| widgets::EventItem { day: Default::default(), last_day: Default::default(), start_ms, end_ms: start_ms + 1, all_day: false, title: String::new(), color: None };
        let starts = |n: i64, now| capped((0..n).rev().map(event).collect(), now).iter().map(|e| e.start_ms).collect::<Vec<_>>();
        let most = SCENE_EVENTS as i64;
        assert_eq!(starts(10, 5), (0..10).collect::<Vec<_>>(), "all fit");
        assert_eq!(starts(most + 10, 40), (10..most + 10).collect::<Vec<_>>(), "the oldest go first");
        assert_eq!(starts(most * 2, 3), (3..most + 3).collect::<Vec<_>>(), "then the furthest");
    }

    /// A covered output whose frame callbacks are withheld: the ring and a
    /// visualizer that are due must sleep until the compositor can take a
    /// frame, never get a zero wait (a busy loop until the timeout).
    #[test]
    fn a_due_frame_never_spins_while_its_callback_is_outstanding() {
        let start = Instant::now();
        let now = start + Duration::from_secs(1);
        let visualizer_60 = Duration::from_secs_f32(1.0 / 60.0);
        for period in [RING_FRAME, visualizer_60] {
            for last in [None, Some(start), Some(now - period), Some(now)] {
                for wait in [Duration::from_millis(1), FRAME_TIMEOUT / 2, FRAME_TIMEOUT] {
                    let d = frame_wake(period, last, wait, now);
                    assert!(!d.is_zero() && d >= wait, "{period:?} {last:?} {wait:?} → {d:?}");
                }
            }
        }
        // Callbacks arriving normally keep the configured frame period.
        let ready = Duration::ZERO;
        assert_eq!(frame_wake(RING_FRAME, Some(now), ready, now), RING_FRAME);
        assert_eq!(frame_wake(RING_FRAME, Some(now - Duration::from_millis(10)), ready, now), RING_FRAME - Duration::from_millis(10));
        assert_eq!(frame_wake(visualizer_60, Some(now), ready, now), visualizer_60);
        // Due with nothing outstanding: paint at once.
        assert_eq!(frame_wake(RING_FRAME, Some(start), ready, now), Duration::ZERO);
        assert_eq!(frame_wake(RING_FRAME, None, ready, now), Duration::ZERO);
    }

    /// Covered outputs stay live only when asked, and never while the
    /// session is locked or its screens are off; off, the session isn't
    /// even looked at.
    #[test]
    fn covered_outputs_stay_live_only_when_asked_and_seen() {
        let mut cfg = mandara_config::ShellConfig::default();
        assert!(!live_while_covered(&cfg, || panic!("off reads nothing")));
        cfg.desktop.widgets.animate_while_covered = true;
        assert!(live_while_covered(&cfg, || false));
        assert!(!live_while_covered(&cfg, || true), "locked or screens off");
    }

    /// Animate while covered with a still wallpaper: the idle manager is
    /// observed (so a screens-off change rebuilds the scene), and that
    /// rebuild rests covered outputs (ring and widgets) while the screens
    /// are off and wakes them when they come back. Off, still wallpapers
    /// observe nothing, as before.
    #[test]
    fn screens_off_rests_covered_outputs_and_screens_on_wakes_them() {
        assert_eq!(power_watches(false, || false), (false, false), "still wallpaper, setting off");
        assert_eq!(power_watches(false, || true), (true, false), "still wallpaper, setting on: screens only");
        assert_eq!(power_watches(true, || panic!("a moving wallpaper reads nothing more")), (true, true));

        let mut cfg = mandara_config::ShellConfig::default();
        cfg.desktop.widgets.animate_while_covered = true;
        let outputs = ["DP-1".to_string(), "DP-2".to_string()];
        let visible = |o: &str| o == "DP-2"; // DP-1 is covered by a tiled window
        let mut ws = widgets::WidgetScene { items: vec![Default::default()], ..Default::default() };
        let mut rebuild = |screens_off: bool| {
            let covered = live_while_covered(&cfg, || screens_off);
            ws.set_visibility(&outputs, screens_off, false, |o| cfg.desktop.widgets.animate_while_covered || visible(o));
            (ring_outputs(&outputs, covered, visible), ws.visible.clone())
        };
        let both = outputs.to_vec();
        assert_eq!(rebuild(false), (both.clone(), both.clone()), "screens on: covered DP-1 stays live");
        let (ring, widgets) = rebuild(true);
        assert_eq!(ring, ["DP-2".to_string()], "screens off: covered DP-1 rests");
        assert!(widgets.is_empty(), "screens off: no widget is live");
        assert_eq!(rebuild(false), (both.clone(), both), "screens on again: DP-1 wakes");
    }

    #[test]
    fn overview_root_copy_follows_the_shm_byte_order() {
        let src = [10, 20, 30, 40];
        let mut frame = Frame::new(1, 1).unwrap();
        frame.data_mut().copy_from_slice(&src);
        for stored in ["R, G, B, A", "B, G, R, A"] {
            let mut abgr = [0; 4];
            write_root_pixels(&mut abgr, &frame, true);
            assert_eq!(abgr, src, "from {stored}");
            let mut argb = [0; 4];
            write_root_pixels(&mut argb, &frame, false);
            assert_eq!(argb, [30, 20, 10, 40], "from {stored}");
            frame.to_bgra();
        }
    }

    /// Four quick changes: jobs run one at a time, those no longer wanted
    /// do nothing, and one under way hears that it is.
    #[test]
    fn only_the_newest_wallpaper_is_loaded_to_the_end() {
        let loader = Arc::new(Loader::default());
        let (running, most, finished) = (AtomicU64::new(0), AtomicU64::new(0), Mutex::new(Vec::new()));
        loader.newest.store(1, Ordering::Release);
        std::thread::scope(|threads| {
            let (started, first) = mpsc::channel();
            for serial in 1..=4u64 {
                let (loader, running, most, finished, started) = (&loader, &running, &most, &finished, started.clone());
                if serial > 1 {
                    loader.newest.store(serial, Ordering::Release);
                }
                let gone = stale(loader, serial);
                threads.spawn(move || {
                    let done = loader.run(serial, || {
                        most.fetch_max(running.fetch_add(1, Ordering::AcqRel) + 1, Ordering::AcqRel);
                        let _ = started.send(());
                        let mut waited = Duration::ZERO;
                        while serial != 4 && !gone() && waited < Duration::from_secs(10) {
                            std::thread::sleep(Duration::from_millis(1));
                            waited += Duration::from_millis(1);
                        }
                        running.fetch_sub(1, Ordering::AcqRel);
                        if gone() { Err("stopped".to_string()) } else { Ok(()) }
                    });
                    if done.is_ok() {
                        finished.lock().unwrap().push(serial);
                    }
                });
                if serial == 1 {
                    first.recv().unwrap();
                }
            }
        });
        assert_eq!(*finished.lock().unwrap(), [4]);
        assert_eq!(most.load(Ordering::Acquire), 1, "one picture at a time");
    }

    #[test]
    fn wipes_follow_the_reading_direction() {
        let v = reveal(WallpaperTransition::Wipe, 0.25, geom(), false);
        assert_eq!(v.dest, (0, 0, 640, 1440));
        assert_eq!(v.source, (0.0, 0.0, 960.0, 2160.0));
        let v = reveal(WallpaperTransition::Wipe, 0.25, geom(), true);
        assert_eq!(v.dest, (1920, 0, 640, 1440));
        assert_eq!(v.source.0, 2880.0);
        // Never an empty viewport (protocol error).
        let v = reveal(WallpaperTransition::Wipe, 0.0, geom(), false);
        assert!(v.dest.2 >= 1 && v.source.2 >= 1.0);
    }

    #[test]
    fn grow_reveals_from_the_centre_inside_the_buffer() {
        let v = reveal(WallpaperTransition::Grow, 0.5, geom(), false);
        assert_eq!(v.dest, (640, 360, 1280, 720));
        assert_eq!(v.source, (960.0, 540.0, 1920.0, 1080.0));
        let full = reveal(WallpaperTransition::Grow, 1.0, geom(), false);
        assert!(full.source.0 + full.source.2 <= 3840.0 && full.source.1 + full.source.3 <= 2160.0);
    }

    // ── Crossfade compositing (synthetic planes) ─────────────────────────

    /// Frame size of the synthetic desktops.
    const W: u32 = 48;
    const H: u32 = 32;
    /// Largest deviation from the exact blend allowed (8-bit rounding of the
    /// compositor's over operator, twice).
    const BLEND_TOLERANCE: u8 = 2;
    /// What the old stacking (subjects faded with the transition over a
    /// shared clock layer) got wrong by, at least, in these scenes.
    const OLD_STACK_ERROR: u8 = 20;
    /// Mid-fade progress values checked.
    const PROGRESS: [f32; 3] = [0.25, 0.5, 0.75];
    /// The clock: a soft halo and opaque digit blocks, frame px.
    const HALO_RECT: Rect = Rect::new(6, 2, 36, 26);
    const DIGITS_RECT: Rect = Rect::new(14, 7, 20, 14);

    /// An opaque wallpaper whose channels follow `f(x, y)`.
    fn wallpaper(f: impl Fn(u32, u32) -> [u8; 3]) -> tiny_skia::Pixmap {
        let mut pm = tiny_skia::Pixmap::new(W, H).unwrap();
        for (i, px) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let [r, g, b] = f(i as u32 % W, i as u32 / W);
            px.copy_from_slice(&[r, g, b, u8::MAX]);
        }
        pm
    }

    /// A premultiplied plane of `r`'s size, colour `rgb` at coverage `a(x, y)`.
    fn plane(r: Rect, rgb: [u8; 3], a: impl Fn(u32, u32) -> f32) -> tiny_skia::Pixmap {
        let mut pm = tiny_skia::Pixmap::new(r.w, r.h).unwrap();
        for (i, px) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let cov = a(i as u32 % r.w, i as u32 / r.w).clamp(0.0, 1.0);
            let k = |c: u8| (c as f32 * cov).round() as u8;
            px.copy_from_slice(&[k(rgb[0]), k(rgb[1]), k(rgb[2]), (cov * 255.0).round() as u8]);
        }
        pm
    }

    /// One desktop: wallpaper, clock layer (in its ink) and depth subject.
    struct Desk {
        wallpaper: tiny_skia::Pixmap,
        halo: tiny_skia::Pixmap,
        digits: tiny_skia::Pixmap,
        /// The subject plane and where it goes.
        cut: Option<(tiny_skia::Pixmap, Rect)>,
    }

    impl Desk {
        fn new(wallpaper: tiny_skia::Pixmap, ink: [u8; 3], mask: Option<image::GrayImage>, limit: f32) -> Self {
            let (hw, hh) = (HALO_RECT.w as f32 / 2.0, HALO_RECT.h as f32 / 2.0);
            let halo = plane(HALO_RECT, ink, |x, y| 0.55 * (1.0 - ((x as f32 - hw) / hw).powi(2) - ((y as f32 - hh) / hh).powi(2)));
            let digits = plane(DIGITS_RECT, ink, |x, y| if (x / 3 + y / 4) % 2 == 0 { 1.0 } else { 0.0 });
            let cut = mask.and_then(|m| paint::cut_from_alpha(wallpaper.data(), (wallpaper.width(), wallpaper.height()), &m)).and_then(|c| {
                // As the live canvas: the subject only where the clock layer reaches.
                let rect = snap(HALO_RECT.union(&DIGITS_RECT).intersect(&c.rect), SCALE_1X);
                let mut pm = tiny_skia::Pixmap::new(rect.w, rect.h)?;
                paint::paint_cut(&mut pm.as_mut(), &c, rect, limit);
                Some((pm, rect))
            });
            Self { wallpaper, halo, digits, cut }
        }

        /// The planes over the wallpaper, bottom to top, by plane index.
        fn layers(&self, slot: usize) -> Vec<(usize, &tiny_skia::Pixmap, Rect)> {
            let mut l = vec![(HALO, &self.halo, HALO_RECT), (DIGITS, &self.digits, DIGITS_RECT)];
            l.extend(self.cut.as_ref().map(|(pm, r)| (CUT[slot], pm, *r)));
            l
        }

        /// The desktop alone, composed as the compositor stacks its planes.
        fn composite(&self) -> tiny_skia::Pixmap {
            let mut pm = self.wallpaper.clone();
            self.bake(&mut pm);
            pm
        }

        /// What a transition paints on the incoming plane ([`bake`]): the
        /// clock layer and the subject over the wallpaper already there.
        fn bake(&self, pm: &mut tiny_skia::Pixmap) {
            for (_, p, r) in self.layers(0) {
                paint::compose(&mut pm.as_mut(), p, r, 1.0);
            }
        }
    }

    /// Scale 1 (grid step 1).
    const SCALE_1X: u32 = mandara_core::shm_canvas::SCALE_DENOMINATOR;

    /// The compositor: `planes` (index → pixels, place, alpha multiplier)
    /// stacked in `order` over black.
    fn screen(order: &[usize], planes: &[(usize, &tiny_skia::Pixmap, Rect, f32)]) -> tiny_skia::Pixmap {
        let mut out = tiny_skia::Pixmap::new(W, H).unwrap();
        out.fill(tiny_skia::Color::BLACK);
        for i in order {
            for (_, pm, r, a) in planes.iter().filter(|p| p.0 == *i) {
                paint::compose(&mut out.as_mut(), pm, *r, *a);
            }
        }
        out
    }

    /// Largest channel difference between `got` and `(1 − e)·a + e·b` in `r`.
    fn deviation(got: &tiny_skia::Pixmap, a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap, e: f32, r: Rect) -> u8 {
        let mut worst = 0;
        for y in r.y as u32..r.bottom() as u32 {
            for x in r.x as u32..r.right() as u32 {
                let i = ((y * W + x) * 4) as usize;
                for c in 0..3 {
                    let want = ((1.0 - e) * a.data()[i + c] as f32 + e * b.data()[i + c] as f32).round() as i32;
                    worst = worst.max((got.data()[i + c] as i32 - want).unsigned_abs() as u8);
                }
            }
        }
        worst
    }

    /// The renderer's planes mid-transition from slot 0 (`old`) to slot 1
    /// (`new`, baked into its wallpaper plane) at eased progress `e`.
    fn mid_fade(old: &Desk, new: &Desk, e: f32) -> tiny_skia::Pixmap {
        let (from, cur) = (0, 1);
        let mut baked = new.wallpaper.clone();
        new.bake(&mut baked);
        let full = Rect::new(0, 0, W, H);
        let mut planes = vec![(WALLPAPER[from], &old.wallpaper, full, 1.0), (WALLPAPER[cur], &baked, full, e)];
        planes.extend(old.layers(from).into_iter().map(|(i, p, r)| (i, p, r, 1.0)));
        screen(&stack_order(Some(from), cur, false, &[], &[]), &planes)
    }

    /// What the stacking before baking showed: both wallpapers, one clock
    /// layer (the incoming ink), each subject faded with the transition.
    fn old_mid_fade(old: &Desk, new: &Desk, e: f32) -> tiny_skia::Pixmap {
        let full = Rect::new(0, 0, W, H);
        let mut planes = vec![(WALLPAPER[0], &old.wallpaper, full, 1.0), (WALLPAPER[1], &new.wallpaper, full, e)];
        planes.extend(new.layers(1).into_iter().filter(|(i, ..)| !CUT.contains(i)).map(|(i, p, r)| (i, p, r, 1.0)));
        planes.extend(old.cut.as_ref().map(|(p, r)| (CUT[0], p, *r, 1.0 - e)));
        planes.extend(new.cut.as_ref().map(|(p, r)| (CUT[1], p, *r, e)));
        screen(&[WALLPAPER[0], WALLPAPER[1], HALO, DIGITS, CUT[0], CUT[1]], &planes)
    }

    /// A subject filling the lower part, with a feathered top edge.
    fn dunes() -> image::GrayImage {
        image::GrayImage::from_fn(W, H, |x, y| image::Luma([((y as f32 - 14.0 - (x as f32 / 6.0).sin() * 3.0) * 60.0).clamp(0.0, 255.0) as u8]))
    }

    /// A round subject on the left.
    fn blob() -> image::GrayImage {
        image::GrayImage::from_fn(W, H, |x, y| image::Luma([((10.0 - ((x as f32 - 16.0).powi(2) + (y as f32 - 14.0).powi(2)).sqrt()) * 50.0).clamp(0.0, 255.0) as u8]))
    }

    fn desks(old_mask: Option<image::GrayImage>, new_mask: Option<image::GrayImage>) -> (Desk, Desk) {
        let violet = wallpaper(|x, y| [60 + x as u8, 40 + y as u8 * 2, 120]);
        let dune = wallpaper(|x, y| [240 - x as u8, 190 - y as u8 * 3, 150 + (x as u8 % 7) * 5]);
        // Light ink on the dark wallpaper, dark ink on the light one.
        (Desk::new(violet, [245, 240, 255], old_mask, 1.0), Desk::new(dune, [30, 20, 15], new_mask, 0.8))
    }

    /// A desktop with these widgets and nothing else.
    fn widgets_alone(widgets: widgets::WidgetScene) -> Scene {
        Scene {
            enabled: true,
            wallpaper: WallpaperConfig { desktop_clock: false, ..WallpaperConfig::default() },
            live: HashMap::new(),
            live_card_input: HashMap::new(),
            live_play: Vec::new(),
            dark: true,
            h24: true,
            rtl: false,
            displays: DisplaysConfig::default(),
            primary: Color::oklch(0.6, 0.15, 200.0),
            fonts: FontNames::default(),
            date: None,
            masks: HashMap::new(),
            mask_generation: 0,
            ring: Vec::new(),
            reduce_motion: false,
            depth_clock_displays: Vec::new(),
            widgets,
            safe_bar: Insets::default(),
            safe_apart: Vec::new(),
            safe_bare: Insets::default(),
            editing: false,
            video_play: Vec::new(),
            depth: DepthLook::default(),
            intensity: 1.0,
            overlay: false,
        }
    }

    #[test]
    fn a_transition_keeps_a_scrolled_text_where_it_is() {
        use widgets::tests::{Recorder, compose_from, long_text, on_text, paint_on};
        const SIZE: (u32, u32) = (1920, 1080);
        let (widget, items) = long_text(Default::default());
        let scene = widgets_alone(items);
        let mut out = Out::new(&OutputInfo { id: 1, name: "DP-1".into(), identity: String::new(), description: String::new(), logical: Some(SIZE), physical: Some(SIZE), scale120: SCALE_1X, has_canvas: true });
        out.aliases = vec!["DP-1".into()];
        let geom = Geom { logical: SIZE, physical: SIZE, scale120: SCALE_1X };
        out.geom = Some(geom);
        let (mut host, mut text, shared) = (Recorder::default(), TextPainter::new(), widgets::Shared::default());
        paint_on(&mut host, &mut out.widgets, &scene.widgets, &mut text, chrono::Local::now());
        // The desktop it comes from and the one it goes to, a dark and a light
        // one, whichever way round.
        let slots = [20, 235].map(|level| Slot {
            want: Want { path: PathBuf::new(), live: false, still: false, fill: WallpaperFill::Cover, fill_color: String::new(), size: SIZE },
            tone: RgbImage::from_pixel(16, 9, image::Rgb([level; 3])),
            cut: None,
            cut_key: None,
            cut_fade: CutFade::Shown,
            cut_loading: None,
            cut_refresh: false,
        });
        let mut check = |out: &Out, row: usize| {
            for slot in &slots {
                let mut baked = tiny_skia::Pixmap::new(SIZE.0, SIZE.1).unwrap();
                let mut cx = BakeCx { text: &mut text, viewport: true, wshared: &shared, ring_bands: &[] };
                assert_eq!(bake(&mut baked.as_mut(), out, slot, &scene, &mut cx), Some(false));
                let names = ["DP-1"];
                let o = output_cx(out, &scene, geom, &names, Some(&slot.tone), None);
                let mut from = |row| {
                    let mut want = tiny_skia::Pixmap::new(SIZE.0, SIZE.1).unwrap();
                    compose_from(&mut want, &widget, &o, &scene.widgets, &mut text, row);
                    want
                };
                assert!(baked.data() == from(row).data(), "row {row} is on top");
                assert!(baked.data() != from(row + 1).data(), "rows differ");
            }
        };
        check(&out, 0);
        assert!(out.widgets.scroll(on_text(&out.widgets), true));
        check(&out, widgets::flow::STEP_ROWS);
        assert!(out.widgets.scroll(on_text(&out.widgets), false));
        check(&out, 0);
    }

    #[test]
    fn crossfades_blend_the_whole_desktops() {
        let clock = HALO_RECT.union(&DIGITS_RECT);
        let full = Rect::new(0, 0, W, H);
        for (name, old_mask, new_mask) in [("to a subject", None, Some(dunes())), ("from a subject", Some(dunes()), None), ("subject to subject", Some(blob()), Some(dunes()))] {
            let (old, new) = desks(old_mask, new_mask);
            let (a, b) = (old.composite(), new.composite());
            let mut old_worst = 0;
            for e in PROGRESS {
                let got = mid_fade(&old, &new, e);
                let d = deviation(&got, &a, &b, e, clock);
                assert!(d <= BLEND_TOLERANCE, "{name} at {e}: the clock area is {d} levels off the blend");
                assert!(deviation(&got, &a, &b, e, full) <= BLEND_TOLERANCE, "{name} at {e}: the frame is off the blend");
                old_worst = old_worst.max(deviation(&old_mid_fade(&old, &new, e), &a, &b, e, clock));
            }
            // The check catches the rectangle the old stacking showed.
            assert!(old_worst >= OLD_STACK_ERROR, "{name}: the old stacking was only {old_worst} levels off");
        }
    }

    #[test]
    fn a_transition_ends_on_the_live_desktop() {
        // At the end the incoming plane gets its own pixels back and the live
        // planes show the new desktop: no pop from the baked picture.
        for new_mask in [Some(dunes()), None] {
            let (old, new) = desks(Some(blob()), new_mask);
            let full = Rect::new(0, 0, W, H);
            let baked = mid_fade(&old, &new, 1.0);
            let mut planes = vec![(WALLPAPER[1], &new.wallpaper, full, 1.0)];
            planes.extend(new.layers(1).into_iter().map(|(i, p, r)| (i, p, r, 1.0)));
            let live = screen(&stack_order(None, 1, false, &[], &[]), &planes);
            assert!(deviation(&live, &baked, &baked, 0.0, full) <= BLEND_TOLERANCE);
        }
        // A mask cut out mid-fade was not baked: its plane starts the usual
        // fade-in from nothing, so the first live frame is the baked one.
        let (old, new) = desks(None, None);
        let (_, late) = desks(None, Some(dunes()));
        let baked = mid_fade(&old, &new, 1.0);
        let full = Rect::new(0, 0, W, H);
        let (cut, rect) = late.cut.as_ref().unwrap();
        let fade_in = smoothstep(0.0);
        let mut planes = vec![(WALLPAPER[1], &new.wallpaper, full, 1.0), (CUT[1], cut, *rect, fade_in)];
        planes.extend(new.layers(1).into_iter().map(|(i, p, r)| (i, p, r, 1.0)));
        let live = screen(&stack_order(None, 1, false, &[], &[]), &planes);
        assert!(deviation(&live, &baked, &baked, 0.0, full) <= BLEND_TOLERANCE);
    }

    #[test]
    fn stacking_puts_the_baked_incoming_plane_on_top() {
        let (behind, front) = ([PLANE_A], [PLANE_B]);
        // At rest: as it always was.
        assert_eq!(stack_order(None, 1, false, &behind, &front), vec![video::FILL_PLANE, WALLPAPER[0], WALLPAPER[1], RING, HALO, DIGITS, PILL, PLANE_A, CUT[0], CUT[1], PLANE_B]);
        assert_eq!(stack_order(None, 0, true, &[], &[]), vec![video::FILL_PLANE, WALLPAPER[1], WALLPAPER[0], RING, HALO, DIGITS, CUT[1], CUT[0], PILL]);
        // Mid-transition from slot 0 to 1: the outgoing desktop, whole, under
        // the incoming wallpaper plane.
        let order = stack_order(Some(0), 1, false, &behind, &front);
        assert_eq!(order.first(), Some(&video::FILL_PLANE));
        assert_eq!(order.get(1), Some(&WALLPAPER[0]));
        assert_eq!(order.last(), Some(&WALLPAPER[1]));
        assert!(order.windows(2).any(|w| w == [CUT[1], CUT[0]]), "the outgoing subject is the top one: {order:?}");
    }

    /// Widget plane indices for the stacking test.
    const PLANE_A: usize = widgets::PLANE_BASE;
    const PLANE_B: usize = widgets::PLANE_BASE + 1;

    #[test]
    fn the_dock_keeps_its_edge_on_the_displays_it_shows_on() {
        let outputs = ["DP-1".to_string(), "HDMI-A-1".to_string()];
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.dock.reserve_space = true;
        cfg.dock.auto_hide = mandara_config::dock::DockAutoHide::Never;
        cfg.dock.position = mandara_config::dock::DockPosition::Left;
        cfg.dock.displays = mandara_config::workflow::DockDisplays::Primary;
        let zone = cfg.dock_sanitized().band().round();
        assert_eq!(dock_insets(&cfg, &outputs), [("DP-1".to_string(), Insets { left: zone, ..Default::default() })]);
        cfg.dock.reserve_space = false;
        assert!(dock_insets(&cfg, &outputs).is_empty(), "windows go under it, and so may widgets");
    }
}
