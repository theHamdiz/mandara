//! The bodies of the shell's liquid glass (`[style.glass]`): bars, panels,
//! the launcher, pop-ups, the dock and Studio's window. They show a small
//! copy of the wallpaper, one for every surface on it; the controls on them
//! are [`crate::components::glass`].
//!
//! The copy is made off the UI thread, one at a time, when a surface first
//! asks for it; until it is there (and where Mandara draws no wallpaper, or
//! a tiled one) the surface keeps its other look. It is dropped when nothing
//! is made of glass any more.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Bounds, Corners, Div, Entity, Global, ParentElement as _, Pixels, Styled as _, Window, div, point, px, size};
use mandara_config::ShellConfig;
use mandara_config::desktop::WallpaperFill;
use mandara_config::outputs::{DisplaysConfig, SurfaceKind, assignment};
use mandara_config::schema::BarPosition;
use gpui::layer_shell::Anchor;
use mandara_core::{BlurLayer, DrawerEnd, Edge, FlareCenter, LayerSurfaceSpec};
pub use mandara_glass::Stage;
use mandara_glass::{Backdrop, Coat, Pane, Placement, Sheets, Tint};
use mandara_theme::{Color, MandaraPalette};

/// The copy's longer side, px: what the softest glass still bends crisply.
pub(crate) const COPY_EDGE: u32 = 1280;
/// How far a shape that touches the screen's edge goes on past it, so no rim
/// shows there. Further than any rim is wide.
const PAST_SCREEN: f32 = 96.0;
/// Within this of the screen's edge is at it (bars snap to device pixels).
const AT_EDGE: f32 = 0.75;
/// How near two shapes flow into one another, logical px.
const JOIN_PX: f32 = 14.0;
/// How long a wallpaper that couldn't be read rests before it's tried again,
/// as on the desktop itself.
const RETRY: Duration = Duration::from_secs(30);
/// How much of its own colour the milkiest glass has.
const TINT: f32 = 0.9;

/// Which copy: the wallpaper it is of, and the colour its see-through parts
/// lie on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Key {
    pub(crate) path: PathBuf,
    pub(crate) ground: [u8; 3],
}

/// A finished copy.
pub(crate) struct Picture {
    pub(crate) copy: mandara_glass::Copy,
    /// The wallpaper's own size, px.
    pub(crate) size: (u32, u32),
}

/// What one display's glass shows.
struct Output {
    name: String,
    /// The settings `key` was read from: a frame with the same ones looks
    /// nothing up.
    settings: Weak<ShellConfig>,
    key: Option<Key>,
    /// The one before stays until its successor is ready.
    shown: Option<Rc<Picture>>,
}

/// The copies in use.
#[derive(Default)]
struct Store {
    outputs: Vec<Output>,
    ready: Vec<(Key, Rc<Picture>)>,
    making: Option<Key>,
    /// What couldn't be read, and when: tried again after [`RETRY`].
    failed: Vec<(Key, Instant)>,
    /// A page of Studio shows what glass is like while nothing is made of it.
    preview: bool,
}

struct GlobalStore(Entity<Store>);
impl Global for GlobalStore {}

/// Whether any surface is made of glass: of the shell, or of a Studio with a
/// look of its own.
fn wanted() -> bool {
    crate::style::glass_bars() || crate::style::glass_panels()
}

fn store(cx: &mut App) -> Entity<Store> {
    if let Some(store) = cx.try_global::<GlobalStore>() {
        return store.0.clone();
    }
    let store = cx.new(|_| Store::default());
    cx.set_global(GlobalStore(store.clone()));
    cx.observe(&crate::state::config(cx), {
        let store = store.clone();
        move |_, cx| refresh(&store, cx)
    })
    .detach();
    cx.observe_global::<crate::overlays::Outputs>({
        let store = store.clone();
        move |cx| refresh(&store, cx)
    })
    .detach();
    store
}

/// Other settings or displays: every output gets the copy of its wallpaper,
/// also while no glass is open on it. Nothing stays of a display that is gone,
/// or once glass is switched off.
fn refresh(store: &Entity<Store>, cx: &mut App) {
    if store.read(cx).outputs.is_empty() {
        return;
    }
    if !wanted() && !store.read(cx).preview {
        store.update(cx, |store, _| (store.outputs, store.ready, store.failed) = Default::default());
        mandara_services::memory::request_trim();
        return;
    }
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let gone = |name: &str| cx.try_global::<crate::overlays::Outputs>().is_some_and(|there| !name.is_empty() && !there.0.iter().any(|output| output.name == name));
    let found: Vec<Option<Option<Key>>> = store.read(cx).outputs.iter().map(|output| (!gone(&output.name)).then(|| key_of(&cfg, &output.name, cx))).collect();
    store.update(cx, |store, cx| {
        let mut keys = found.iter();
        store.outputs.retain(|_| keys.next().is_some_and(Option::is_some));
        for (output, key) in store.outputs.iter_mut().zip(found.into_iter().flatten()) {
            (output.settings, output.key) = (Arc::downgrade(&cfg), key);
        }
        // (Most settings have nothing to do with it.)
        if store.settle() {
            cx.notify();
        }
    });
    make(store, cx);
}

/// A page that showed what glass is like is left: unless something is made of
/// it, its copy goes.
pub fn release(cx: &mut App) {
    if let Some(store) = cx.try_global::<GlobalStore>().map(|store| store.0.clone()) {
        store.update(cx, |store, _| store.preview = false);
        refresh(&store, cx);
    }
}

/// The wallpaper of `monitor`, if Mandara draws one there.
fn key_of(cfg: &ShellConfig, monitor: &str, cx: &App) -> Option<Key> {
    let w = &cfg.wallpaper;
    // (Studio's has no name.)
    let there = w.enabled && (monitor.is_empty() || crate::outputs::with_geometries(cx, |all| has_wallpaper(&cfg.displays, monitor, all.iter().map(|output| output.name.as_str()))));
    let path = there.then(|| mandara_config::desktop::effective_wallpaper(w.path.as_ref(), &w.variants, Some(monitor), cfg.theme.mode.is_dark())).flatten()?;
    let [r, g, b, _] = crate::wallpaper_fill::fill_color(&w.fill_color).to_rgba8();
    Some(Key { path, ground: [r, g, b] })
}

/// Whether the wallpaper is meant for `monitor`, one of `all`. Displays can also be chosen by make and model, which aren't known
/// here: where no connector fits the choice, every display counts.
fn has_wallpaper<'a>(displays: &DisplaysConfig, monitor: &str, mut all: impl Iterator<Item = &'a str>) -> bool {
    let chosen = |name: &str| assignment(displays, SurfaceKind::Wallpaper, name);
    chosen(monitor) || !all.any(chosen)
}

/// A wallpaper that couldn't be read may be readable now.
pub(crate) fn retry(cx: &mut App) {
    if let Some(store) = cx.try_global::<GlobalStore>().map(|store| store.0.clone()) {
        store.update(cx, |store, _| store.failed.clear());
        make(&store, cx);
    }
}

/// Whether the wallpaper shows through glass on `window`'s display now, or
/// on any for Studio, which knows none.
fn showing(window: &Window, cx: &mut App) -> bool {
    let own = cx.has_global::<crate::overlays::Outputs>().then(|| crate::outputs::name_of(window, cx)).flatten();
    match own {
        Some(monitor) => look(&monitor, cx).is_some(),
        None => store(cx).read(cx).outputs.iter().any(|output| output.shown.is_some()),
    }
}

impl Store {
    /// Points every output at its copy and lets go of those nobody shows.
    /// Whether any shows another than before.
    fn settle(&mut self) -> bool {
        let mut changed = false;
        for output in &mut self.outputs {
            let before = output.shown.as_ref().map(Rc::as_ptr);
            match &output.key {
                Some(key) => {
                    if let Some((_, picture)) = self.ready.iter().find(|(of, _)| of == key) {
                        output.shown = Some(picture.clone());
                    } else if self.failed.iter().any(|(of, _)| of == key) {
                        output.shown = None;
                    }
                }
                None => output.shown = None,
            }
            changed |= output.shown.as_ref().map(Rc::as_ptr) != before;
        }
        let outputs = &self.outputs;
        let asked = |key: &Key| outputs.iter().any(|output| output.key.as_ref() == Some(key));
        self.ready.retain(|(key, _)| asked(key));
        self.failed.retain(|(key, _)| asked(key));
        changed
    }

    /// The next copy to make, if none is being made.
    fn next(&mut self) -> Option<Key> {
        if self.making.is_some() {
            return None;
        }
        let key = self.outputs.iter().filter_map(|output| output.key.as_ref()).find(|key| !self.failed.iter().any(|(of, _)| of == *key) && !self.ready.iter().any(|(of, _)| of == *key))?;
        self.making = Some(key.clone());
        self.making.clone()
    }

    fn finish(&mut self, made: Result<Picture, String>) {
        let Some(key) = self.making.take() else { return };
        match made {
            Ok(picture) => self.ready.push((key, Rc::new(picture))),
            Err(error) => {
                tracing::debug!("glass: {error}");
                self.failed.push((key, Instant::now()));
            }
        }
        self.settle();
    }

    /// Lets what failed long enough ago be tried again. Whether there was any.
    fn rested(&mut self) -> bool {
        let before = self.failed.len();
        self.failed.retain(|(_, at)| at.elapsed() < RETRY);
        self.failed.len() < before
    }
}

/// Makes what is missing, one copy after another.
fn make(store: &Entity<Store>, cx: &mut App) {
    let Some(key) = store.update(cx, |store, _| store.next()) else { return };
    // (A thread of its own: reading a large picture, or a video's poster,
    // would hold up everything else that runs in the background.)
    let (tx, made) = async_channel::bounded(1);
    let reading = std::thread::Builder::new().name("mandara-glass".into()).spawn(move || {
        let _ = tx.send_blocking(crate::wallpaper::glass_copy(&key));
    });
    if let Err(error) = reading {
        return store.update(cx, |store, _| store.finish(Err(error.to_string())));
    }
    let store = store.clone();
    cx.spawn(async move |cx| {
        let made = made.recv().await.unwrap_or_else(|_| Err("the copy was given up".into()));
        cx.update(|cx| {
            store.update(cx, |store, cx| {
                store.finish(made);
                cx.notify();
            });
            mandara_services::memory::request_trim();
            make(&store, cx);
        });
    })
    .detach();
}

/// The wallpaper behind a surface of `monitor` whose corner is at `origin` on
/// it. `None` while there is none to show. The view that asks is drawn again
/// when that changes. Studio's monitor has no name: its glass stands on a
/// [`Stage`], wherever its window is.
pub(crate) fn backdrop(monitor: &str, origin: (f32, f32), scale: f32, cx: &mut App) -> Option<Backdrop> {
    let (picture, fill, cfg) = look(monitor, cx)?;
    let output = if monitor.is_empty() { (picture.size.0 as f32, picture.size.1 as f32) } else { crate::plugins::dock::output_size(monitor, cx) };
    let place = Placement::new(fill, picture.size, output, scale)?;
    let outside = crate::wallpaper_fill::fill_color(&cfg.wallpaper.fill_color).to_srgba();
    Some(Backdrop { copy: picture.copy.clone(), place: place.from_surface(origin), outside: [outside.red, outside.green, outside.blue, 1.0] })
}

/// The copy `monitor` shows and how it lies there, asked for if need be.
/// `None` for a tiled one: glass can't show those.
fn look(monitor: &str, cx: &mut App) -> Option<(Rc<Picture>, WallpaperFill, Arc<ShellConfig>)> {
    let store = store(cx);
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let settings = Arc::downgrade(&cfg);
    let known = store.read(cx).outputs.iter().any(|output| output.name == monitor && output.settings.ptr_eq(&settings));
    if !known {
        let key = key_of(&cfg, monitor, cx);
        store.update(cx, |store, _| {
            match store.outputs.iter_mut().find(|output| output.name == monitor) {
                Some(output) => (output.settings, output.key) = (settings, key),
                None => store.outputs.push(Output { name: monitor.to_owned(), settings, key, shown: None }),
            }
            store.settle();
        });
        make(&store, cx);
    } else if !store.read(cx).failed.is_empty() && store.update(cx, |store, _| store.rested()) {
        make(&store, cx);
    }
    let output = store.read(cx).outputs.iter().find(|output| output.name == monitor)?;
    let fill = crate::backdrop::video::effective_fill(&output.key.as_ref()?.path, cfg.wallpaper.fill);
    (fill != WallpaperFill::Tile).then(|| output.shown.clone()).flatten().map(|picture| (picture, fill, cfg))
}

/// Glass in the colour `body`, holding what is behind it so that the
/// palette's text reads on it.
pub(crate) fn coat(body: Color, palette: &MandaraPalette) -> Coat {
    Coat::new(tint(body), palette.on_surface.relative_luminance(), palette.is_dark)
}

fn tint(body: Color) -> Tint {
    let body = body.to_srgba();
    [body.red, body.green, body.blue, mandara_glass::material().tint.powi(2) * TINT]
}

/// What text on glass has to be readable on: the glass's own colour, and the
/// gray that is hardest to read on where the wallpaper shows through.
#[derive(Copy, Clone)]
pub(crate) struct Ground {
    fill: gpui::Hsla,
    worst: gpui::Rgba,
}

impl Ground {
    pub(crate) fn of(backdrop: &Backdrop, coat: &Coat) -> Self {
        let [r, g, b, _] = coat.tint;
        let gray = backdrop.worst(coat);
        Self { fill: gpui::Rgba { r, g, b, a: 1.0 }.into(), worst: gpui::Rgba { r: gray, g: gray, b: gray, a: 1.0 } }
    }
}

/// `child` with its text and icons readable on glass or, without any, on
/// `fill` with `behind` showing through at worst.
pub(crate) fn legible_over(glass: Option<Ground>, fill: gpui::Hsla, behind: Option<gpui::Rgba>, child: impl gpui::IntoElement) -> gpui::AnyElement {
    match glass {
        Some(ground) => mandara_core::legible_held(ground.fill, ground.worst, child),
        None => mandara_core::legible(fill, behind, child),
    }
}

/// The same on a surface that is one of these or, without one, `fill`.
pub fn legible_on(behind: Option<&Behind>, fill: gpui::Hsla, child: impl gpui::IntoElement) -> gpui::AnyElement {
    legible_over(behind.map(|behind| Ground::of(&behind.backdrop, &behind.coat)), fill, None, child)
}

/// Keeps what is written on a surface of glass readable, whatever its
/// wallpaper: every view that draws on [`Behind`] ends with it.
pub trait ReadOn: gpui::IntoElement + Sized {
    /// Without glass it is as it was.
    fn read_on(self, behind: Option<&Behind>) -> gpui::AnyElement {
        match behind {
            Some(_) => legible_on(behind, gpui::transparent_black(), self),
            None => self.into_any_element(),
        }
    }
}

impl<E: gpui::IntoElement> ReadOn for E {}

/// What a surface of glass is made of: see [`behind`].
#[derive(Clone)]
pub struct Behind {
    backdrop: Backdrop,
    coat: Coat,
    /// A box in place of the display.
    stage: Option<Stage>,
}

impl Behind {
    /// The body of an element with these corners: its first child.
    pub fn pane(&self, corners: impl Into<Corners<Pixels>>) -> Pane {
        mandara_glass::pane(self.backdrop.clone(), corners, self.coat).on(self.stage.clone())
    }

    /// The body of a drawer at `rect` (x, y, w, h) that hangs from `edge`,
    /// widening into it by `flare`.
    pub(crate) fn drawer(&self, rect: (f32, f32, f32, f32), edge: Edge, radius: f32, flare: f32) -> Div {
        let (x, y, w, h) = rect;
        let (across, along) = if matches!(edge, Edge::Top | Edge::Bottom) { (flare, 0.0) } else { (0.0, flare) };
        div()
            .absolute()
            .left(px(x - across))
            .top(px(y - along))
            .w(px(w + across * 2.0))
            .h(px(h + along * 2.0))
            .overflow_hidden()
            .child(self.pane(px(radius)).hanging(edge, px(flare)))
    }

    /// The same in another colour.
    pub(crate) fn coloured(mut self, body: Color) -> Self {
        self.coat.tint = tint(body);
        self
    }

    /// Standing in a box like the display, for previews.
    pub fn staged(mut self, stage: &Stage) -> Self {
        self.stage = Some(stage.clone());
        self
    }

    /// The wallpaper as it is, filling a box ([`Self::staged`]).
    pub fn picture(&self, radius: f32) -> impl gpui::IntoElement + use<> {
        self.stage.clone().unwrap_or_default().picture(self.backdrop.clone(), radius)
    }

    /// One frosted pane as large as a window: its body ([`Self::staged`]).
    pub fn body(&self, radius: f32) -> impl gpui::IntoElement + use<> {
        self.stage.clone().unwrap_or_default().body(self.backdrop.clone(), radius, self.coat)
    }
}

/// What lies behind a panel whose surface starts at `origin` on `monitor`, if
/// panels are glass and there is a wallpaper to show. The surface is then a
/// [`Behind::pane`] instead of its fill, and what lies on it is drawn in
/// [`on_glass`].
pub(crate) fn behind(monitor: &str, origin: (f32, f32), palette: &MandaraPalette, window: &Window, cx: &mut App) -> Option<Behind> {
    crate::style::glass_panels().then(|| seen(monitor, origin, palette, window.scale_factor(), cx)).flatten()
}

/// The same for a surface that covers its whole display.
pub(crate) fn behind_whole(palette: &MandaraPalette, window: &Window, cx: &mut App) -> Option<Behind> {
    if !crate::style::glass_panels() {
        return None;
    }
    let monitor = crate::outputs::name_of(window, cx).unwrap_or_default();
    behind(&monitor, (0.0, 0.0), palette, window, cx)
}

/// Gives a card its body: a pane, or its own fill without one.
pub(crate) trait Bodied: gpui::Styled + gpui::ParentElement + Sized {
    /// Call it before the card's content is added. `radius`: the card's.
    fn bodied(self, behind: Option<&Behind>, radius: f32, fill: impl Into<gpui::Fill>) -> Self {
        match behind {
            Some(behind) => self.child(behind.pane(px(radius))),
            None => self.bg(fill),
        }
    }
}

impl<E: gpui::Styled + gpui::ParentElement> Bodied for E {}

/// The same for the dock and what belongs to the bars.
pub(crate) fn behind_bar(monitor: &str, origin: (f32, f32), palette: &MandaraPalette, scale: f32, cx: &mut App) -> Option<Behind> {
    crate::style::glass_bars().then(|| seen(monitor, origin, palette, scale, cx)).flatten()
}

/// The same for a surface the compositor places by `spec`, clear of what the
/// shell keeps free at the display's edges.
pub(crate) fn behind_spec(spec: &LayerSurfaceSpec, palette: &MandaraPalette, window: &Window, cx: &mut App) -> Option<Behind> {
    if !crate::style::glass_panels() {
        return None;
    }
    let monitor = crate::outputs::name_of(window, cx).unwrap_or_default();
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let live = crate::bar::gaps::Live::on(&cfg, &monitor, cx);
    let kept = [BarPosition::Top, BarPosition::Right, BarPosition::Bottom, BarPosition::Left].map(|edge| crate::shell::ExclusionView::zone_for(edge, &cfg, &monitor, &live));
    let origin = spec_origin(spec, crate::plugins::dock::output_size(&monitor, cx), kept);
    behind(&monitor, origin, palette, window, cx)
}

/// Where the compositor puts a surface on an output of `output` px whose
/// edges (top, right, bottom, left) keep `kept` px free.
fn spec_origin(spec: &LayerSurfaceSpec, output: (f32, f32), kept: [f32; 4]) -> (f32, f32) {
    let margin = [spec.margin.0, spec.margin.1, spec.margin.2, spec.margin.3].map(f32::from);
    let along = |near: bool, far: bool, start: f32, end: f32, room: f32, len: f32| match (near, far) {
        (true, false) => start,
        (false, true) => room - end - len,
        _ => (start + room - end - len) / 2.0,
    };
    let [top, right, bottom, left] = std::array::from_fn(|i| kept[i] + margin[i]);
    (
        along(spec.anchor.contains(Anchor::LEFT), spec.anchor.contains(Anchor::RIGHT), left, right, output.0, f32::from(spec.size.width)),
        along(spec.anchor.contains(Anchor::TOP), spec.anchor.contains(Anchor::BOTTOM), top, bottom, output.1, f32::from(spec.size.height)),
    )
}

/// The frame's palette for what lies on panels, [`on_glass`] while they are
/// made of it and there is a wallpaper to show through.
pub fn surface_palette(window: &mut Window, cx: &mut App) -> MandaraPalette {
    palette_on(crate::style::glass_panels(), window, cx)
}

/// The same for the shell's own view: its bars, and the panels' frames.
pub(crate) fn shell_palette(window: &mut Window, cx: &mut App) -> MandaraPalette {
    palette_on(wanted(), window, cx)
}

fn palette_on(glass: bool, window: &mut Window, cx: &mut App) -> MandaraPalette {
    let palette = mandara_core::frame_palette(window, cx);
    if glass && showing(window, cx) { on_glass(palette) } else { palette }
}

/// A raised part of a bar of glass: nothing where the bar isn't one.
pub(crate) fn on_bar(palette: &MandaraPalette, window: &Window, cx: &mut App) -> Option<Color> {
    (crate::style::glass_bars() && showing(window, cx)).then(|| on_glass(palette.clone()).surface_container)
}

/// For Studio, which knows no display: put it on a [`Stage`].
pub fn anywhere(palette: &MandaraPalette, cx: &mut App) -> Option<Behind> {
    if !wanted() {
        // (Until [`release`]: the copy isn't made again with every setting.)
        store(cx).update(cx, |store, _| store.preview = true);
    }
    seen("", (0.0, 0.0), palette, 1.0, cx)
}

fn seen(monitor: &str, origin: (f32, f32), palette: &MandaraPalette, scale: f32, cx: &mut App) -> Option<Behind> {
    Some(Behind { backdrop: backdrop(monitor, origin, scale, cx)?, coat: coat(crate::shell::frame_color(palette), palette), stage: None })
}

/// The glass the desktop's widgets are painted on, for each of `outputs`.
/// Empty unless surfaces are glass.
pub(crate) fn plates(outputs: &[String], palette: &MandaraPalette, cx: &mut App) -> Vec<(String, mandara_glass::Plate)> {
    if !crate::style::glass_panels() {
        return Vec::new();
    }
    outputs
        .iter()
        .filter_map(|output| {
            let behind = seen(output, (0.0, 0.0), palette, crate::plugins::dock::output_scale(output, cx), cx)?;
            Some((output.clone(), mandara_glass::Plate::new(behind.backdrop, behind.coat)))
        })
        .collect()
}

/// Runs `then` whenever there is another copy to show.
pub(crate) fn watch(then: fn(&mut App), cx: &mut App) {
    let store = store(cx);
    cx.observe(&store, move |_, cx| then(cx)).detach();
}

/// What cards, tracks and raised parts on glass are: a veil of light over it,
/// and how dense each is, dark and light.
const VEIL: [(f32, f32); 3] = [(0.06, 0.26), (0.09, 0.34), (0.14, 0.44)];

/// The palette for what lies on glass: its cards, tracks and fields let the
/// glass through, and its faint text is strong enough for it.
pub fn on_glass(mut palette: MandaraPalette) -> MandaraPalette {
    let light = if palette.is_dark { palette.on_surface } else { palette.surface_base.lighten(1.0) };
    let cards = [&mut palette.surface_container_low, &mut palette.surface_container, &mut palette.surface_container_high];
    for (card, veil) in cards.into_iter().zip(VEIL) {
        *card = light.with_alpha(if palette.is_dark { veil.0 } else { veil.1 });
    }
    // (On the densest card: a dark one is lighter than the glass it lies on.)
    let gray = coat(palette.surface_base, &palette).worst();
    let worst = ((if palette.is_dark { gray + VEIL[2].0 * (1.0 - gray) } else { gray }) * 255.0).round() as u8;
    let worst = Color::from_rgba8(worst, worst, worst, u8::MAX).relative_luminance();
    let contrast = |ink: Color| { let ink = ink.relative_luminance(); (ink.max(worst) + 0.05) / (ink.min(worst) + 0.05) };
    let (faint, strong) = (palette.on_surface_variant, palette.on_surface);
    palette.on_surface_variant = (0..INK_STEPS).map(|i| faint.mix(strong, i as f32 / INK_STEPS as f32)).find(|ink| contrast(*ink) >= FAINT_READABLE).unwrap_or(strong);
    palette
}

/// The alpha of a focused field's edge on glass.
const FOCUS_EDGE_ALPHA: f32 = 0.55;

/// Whether `palette` is for what lies on panels of glass.
pub(crate) fn lies_on_glass(palette: &MandaraPalette) -> bool {
    crate::style::glass_panels() && palette.surface_container.alpha() < 1.0
}

/// How strong faint writing, hints above all, stays on glass.
const HINT_ALPHA: f32 = 0.9;

/// The ink of a hint drawn at `alpha`: on glass, whose colours show through
/// it, it fades less.
pub(crate) fn hint(palette: &MandaraPalette, alpha: f32) -> Color {
    palette.on_surface_variant.with_alpha(if lies_on_glass(palette) { alpha.max(HINT_ALPHA) } else { alpha })
}

/// The edge of a focused field: a ring of the accent, a softer one on glass.
pub(crate) fn focus_edge(palette: &MandaraPalette) -> Color {
    if lies_on_glass(palette) { palette.primary.with_alpha(FOCUS_EDGE_ALPHA) } else { palette.primary }
}

/// What `fill`, a recess in a card, is on this palette: on glass the recess
/// shades it, elsewhere it is the fill.
pub fn recess(fill: Color, palette: &MandaraPalette) -> Color {
    if lies_on_glass(palette) { fill.with_alpha(RECESS) } else { fill }
}

/// How dense the shade of a [`recess`] is.
const RECESS: f32 = 0.3;

/// Faint text keeps this contrast at worst, and is brought there in steps.
const FAINT_READABLE: f32 = 4.5;
const INK_STEPS: u32 = 8;

/// [`on_glass`] undone, for what covers other content: menus, dialogs.
pub fn solid(palette: &MandaraPalette) -> MandaraPalette {
    MandaraPalette {
        surface_container_low: opaque(palette.surface_container_low, palette),
        surface_container: opaque(palette.surface_container, palette),
        surface_container_high: opaque(palette.surface_container_high, palette),
        ..palette.clone()
    }
}

/// `card` as it looks on the theme's surface, letting nothing through: the
/// background of a drop-down or a dialog over other content.
pub fn opaque(card: Color, palette: &MandaraPalette) -> Color {
    if card.alpha() >= 1.0 { card } else { palette.surface_base.with_alpha(1.0).mix(card.with_alpha(1.0), card.alpha()) }
}

/// How far shapes of one sheet reach out to join, at least `fillet` px where
/// edges meet.
pub(crate) fn join(fillet: f32) -> f32 {
    fillet.max(JOIN_PX)
}

/// The share of a full shadow a glass surface casts, by its own settings.
pub(crate) fn cast(on: bool, strength: f32) -> f32 {
    match crate::style::ink_shadow() > 0.0 {
        // (Every inked surface stands on the same hard one.)
        true => 1.0,
        false if on => mandara_config::surfaces::ranges::INTENSITY.clamp(strength, 1.0),
        false => 0.0,
    }
}

/// Where the bar's shapes are registered while it is drawn: for the
/// compositor to blur behind, or as parts of the bar's own sheet of glass.
/// Both are told the same geometry.
#[derive(Clone)]
pub(crate) enum Layer {
    Blur(BlurLayer),
    Clear(Clear),
}

#[derive(Clone)]
pub(crate) struct Clear {
    pub(crate) sheets: Sheets,
    pub(crate) tint: Tint,
    pub(crate) opacity: f32,
    /// How strong its shadow is: see [`cast`].
    pub(crate) shadow: f32,
    /// The surface, logical px.
    pub(crate) surface: (f32, f32),
    /// How far a drawer goes on behind the edge it hangs from: through the
    /// bar it came out of.
    pub(crate) behind: f32,
    /// Nothing of this sheet is where a drawer hangs (its bar isn't glass):
    /// the drawer brings the edge it flares into.
    pub(crate) alone: bool,
}

impl Layer {
    pub(crate) fn rounded(&self, bounds: Bounds<Pixels>, corners: Corners<Pixels>) {
        match self {
            Self::Blur(layer) => layer.rounded(bounds, corners),
            // (A side that is square goes on past the screen like a strip's.)
            Self::Clear(clear) => clear.add(past_screen(bounds, corners, clear.surface), corners),
        }
    }

    pub(crate) fn rect(&self, bounds: Bounds<Pixels>) {
        match self {
            Self::Blur(layer) => layer.rect(bounds),
            Self::Clear(clear) => clear.add(past_screen(bounds, Corners::default(), clear.surface), Corners::default()),
        }
    }

    pub(crate) fn flare(&self, x: f32, y: f32, r: f32, center: FlareCenter) {
        match self {
            Self::Blur(layer) => layer.flare(x, y, r, center),
            // Shapes round off where they meet by themselves: only the
            // screen's edge isn't one.
            Self::Clear(clear) => {
                if let Some(slab) = (r > 0.0).then(|| screen_side((x, y, r), clear.surface)).flatten() {
                    clear.sheets.add_edge(slab, clear.tint, clear.opacity);
                }
            }
        }
    }

    pub(crate) fn drawer(&self, edge: Edge, rect: (f32, f32, f32, f32), start: DrawerEnd, end: DrawerEnd, scale: f32) {
        match self {
            Self::Blur(layer) => layer.drawer(edge, rect, start, end, scale),
            Self::Clear(clear) => {
                let (x, y, w, h) = rect;
                if w < 1.0 || h < 1.0 {
                    return;
                }
                let at_screen = match edge {
                    Edge::Top => y <= AT_EDGE,
                    Edge::Bottom => y + h >= clear.surface.1 - AT_EDGE,
                    Edge::Left => x <= AT_EDGE,
                    Edge::Right => x + w >= clear.surface.0 - AT_EDGE,
                };
                let behind = if at_screen { PAST_SCREEN } else { clear.behind };
                let (a, b) = (px(start.radius), px(end.radius));
                let none = Corners::<Pixels>::default();
                let (body, corners) = match edge {
                    Edge::Top => ((x, y - behind, w, h + behind), Corners { bottom_left: a, bottom_right: b, ..none }),
                    Edge::Bottom => ((x, y, w, h + behind), Corners { top_left: a, top_right: b, ..none }),
                    Edge::Left => ((x - behind, y, w + behind, h), Corners { top_right: a, bottom_right: b, ..none }),
                    Edge::Right => ((x, y, w + behind, h), Corners { top_left: a, bottom_left: b, ..none }),
                };
                clear.add(rect_of(body), corners);
                if at_screen || clear.alone {
                    let (before, after) = (start.flare * 3.0, end.flare * 3.0);
                    clear.sheets.add_edge(
                        rect_of(match edge {
                            Edge::Top => (x - before, y - PAST_SCREEN, w + before + after, PAST_SCREEN),
                            Edge::Bottom => (x - before, y + h, w + before + after, PAST_SCREEN),
                            Edge::Left => (x - PAST_SCREEN, y - before, PAST_SCREEN, h + before + after),
                            Edge::Right => (x + w, y - before, PAST_SCREEN, h + before + after),
                        }),
                        clear.tint,
                        clear.opacity,
                    );
                }
            }
        }
    }
}

impl Clear {
    fn add(&self, bounds: Bounds<Pixels>, corners: Corners<Pixels>) {
        self.sheets.add(bounds, corners, self.tint, self.opacity, self.shadow);
    }
}

fn rect_of((x, y, w, h): (f32, f32, f32, f32)) -> Bounds<Pixels> {
    Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
}

/// `bounds`, its square sides at the screen's edge moved past it.
fn past_screen(bounds: Bounds<Pixels>, corners: Corners<Pixels>, (w, h): (f32, f32)) -> Bounds<Pixels> {
    let square = |a: Pixels, b: Pixels| a <= px(0.0) && b <= px(0.0);
    let (mut x0, mut y0) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (mut x1, mut y1) = (x0 + f32::from(bounds.size.width), y0 + f32::from(bounds.size.height));
    if x0 <= AT_EDGE && square(corners.top_left, corners.bottom_left) {
        x0 -= PAST_SCREEN;
    }
    if y0 <= AT_EDGE && square(corners.top_left, corners.top_right) {
        y0 -= PAST_SCREEN;
    }
    if x1 >= w - AT_EDGE && square(corners.top_right, corners.bottom_right) {
        x1 += PAST_SCREEN;
    }
    if y1 >= h - AT_EDGE && square(corners.bottom_left, corners.bottom_right) {
        y1 += PAST_SCREEN;
    }
    rect_of((x0, y0, x1 - x0, y1 - y0))
}

/// The piece of the screen's edge the fillet at `(x, y, r)` curves into, as a
/// shape just outside it. `None` for one between two shapes.
fn screen_side((x, y, r): (f32, f32, f32), (w, h): (f32, f32)) -> Option<Bounds<Pixels>> {
    let (along_x, along_y) = ((x - r * 2.0, r * 5.0), (y - r * 2.0, r * 5.0));
    let side = if x <= AT_EDGE {
        (-PAST_SCREEN, along_y.0, PAST_SCREEN, along_y.1)
    } else if x + r >= w - AT_EDGE {
        (w, along_y.0, PAST_SCREEN, along_y.1)
    } else if y <= AT_EDGE {
        (along_x.0, -PAST_SCREEN, along_x.1, PAST_SCREEN)
    } else if y + r >= h - AT_EDGE {
        (along_x.0, h, along_x.1, PAST_SCREEN)
    } else {
        return None;
    };
    Some(rect_of(side))
}

#[cfg(test)]
mod tests {
    use super::*;

    use mandara_config::outputs::ScreenChoice;

    fn key(wallpaper: &str) -> Key {
        Key { path: wallpaper.into(), ground: [0; 3] }
    }

    fn output(name: &str, wallpaper: &str) -> Output {
        Output { name: name.into(), settings: Weak::new(), key: Some(key(wallpaper)), shown: None }
    }

    fn picture() -> Picture {
        Picture { copy: mandara_glass::Copy::new(&image::RgbImage::new(2, 2)), size: (2, 2) }
    }

    #[test]
    fn a_surface_is_where_the_compositor_puts_it() {
        let spec = |anchor, margin: [f32; 4]| LayerSurfaceSpec {
            role: mandara_core::SurfaceRole::Osd,
            layer: gpui::layer_shell::Layer::Top,
            anchor,
            size: size(px(400.0), px(100.0)),
            margin: (px(margin[0]), px(margin[1]), px(margin[2]), px(margin[3])),
            exclusive_zone: None,
            keyboard: gpui::layer_shell::KeyboardInteractivity::None,
            display: None,
        };
        let at = |anchor, margin| spec_origin(&spec(anchor, margin), (1920.0, 1080.0), [40.0, 0.0, 60.0, 0.0]);
        assert_eq!(at(Anchor::TOP | Anchor::RIGHT, [0.0; 4]), (1520.0, 40.0));
        // Reaching back over the bar.
        assert_eq!(at(Anchor::TOP | Anchor::LEFT, [-40.0, 0.0, 0.0, 0.0]), (0.0, 0.0));
        assert_eq!(at(Anchor::BOTTOM, [0.0, 0.0, 10.0, 0.0]), (760.0, 910.0));
        assert_eq!(at(Anchor::empty(), [0.0; 4]), (760.0, 480.0));
    }

    #[test]
    fn glass_shows_a_wallpaper_only_where_there_is_one() {
        let mut displays = DisplaysConfig::default();
        let on = |displays: &DisplaysConfig, monitor: &str| has_wallpaper(displays, monitor, ["DP-1", "HDMI-A-1"].into_iter());
        assert!(on(&displays, "DP-1") && on(&displays, "HDMI-A-1"));
        let set = displays.surfaces.get_mut(SurfaceKind::Wallpaper);
        (set.show_on, set.outputs) = (ScreenChoice::Selected, vec!["DP-1".into()]);
        assert!(on(&displays, "DP-1") && !on(&displays, "HDMI-A-1"));
        // By make and model: nobody can tell which one it is.
        displays.surfaces.get_mut(SurfaceKind::Wallpaper).outputs = vec!["LG Electronics LG HDR 4K 1".into()];
        assert!(on(&displays, "DP-1") && on(&displays, "HDMI-A-1"));
    }

    #[test]
    fn cards_on_glass_let_it_through_and_text_stays() {
        for dark in [true, false] {
            let solid = mandara_theme::engine::default_palette(dark);
            let glass = on_glass(solid.clone());
            assert!(glass.surface_container.alpha() < 0.6 && glass.surface_container_high.alpha() < 0.6);
            let (back, near) = (super::solid(&glass), |a: Color, b: Color| (a.lightness() - b.lightness()).abs() < 0.12);
            assert!(back.surface_container.alpha() == 1.0 && near(back.surface_container, solid.surface_container));
            assert_eq!((glass.surface_base, glass.on_surface, glass.primary), (solid.surface_base, solid.on_surface, solid.primary));
        }
    }

    #[test]
    fn displays_share_a_copy_and_keep_the_last_until_the_next_is_ready() {
        let mut store = Store { outputs: vec![output("A", "/one"), output("B", "/one")], ..Store::default() };
        assert_eq!(store.next(), Some(key("/one")));
        assert_eq!(store.next(), None, "one at a time");
        store.finish(Ok(picture()));
        let shown = |store: &Store| store.outputs.iter().map(|o| o.shown.as_ref().map(|p| p.copy.id())).collect::<Vec<_>>();
        let first = shown(&store);
        assert!(first[0].is_some() && first[0] == first[1]);
        assert_eq!(store.next(), None, "both have it");
        // Display B gets another wallpaper.
        store.outputs[1].key = Some(key("/two"));
        store.settle();
        assert_eq!(shown(&store), first, "the old one stays meanwhile");
        store.next().unwrap();
        store.finish(Ok(picture()));
        assert!(shown(&store)[1] != first[1] && shown(&store)[0] == first[0]);
        assert_eq!(store.ready.len(), 2);
        // Then A too: nobody shows the first one.
        store.outputs[0].key = store.outputs[1].key.clone();
        store.settle();
        assert_eq!(store.ready.len(), 1);
        // One that can't be read isn't tried again, and shows nothing.
        store.outputs[0].key = Some(key("/broken"));
        store.settle();
        store.next().unwrap();
        store.finish(Err("no".into()));
        assert!(shown(&store)[0].is_none() && shown(&store)[1].is_some());
        assert_eq!(store.next(), None);
        // Not before it had a rest.
        assert!(!store.rested());
        store.failed[0].1 -= RETRY;
        assert!(store.rested());
        assert_eq!(store.next(), Some(key("/broken")));
        store.finish(Err("no".into()));
        store.outputs[0].key = None;
        store.settle();
        assert!(store.failed.is_empty());
    }

    #[test]
    fn shapes_at_the_screen_go_on_past_it() {
        let screen = (1920.0, 1080.0);
        let past_screen = |bounds, screen| past_screen(bounds, Corners::default(), screen);
        // A strip along the top, and the same one part slid away.
        assert_eq!(past_screen(rect_of((0.0, 0.0, 1920.0, 32.0)), screen), rect_of((-96.0, -96.0, 2112.0, 128.0)));
        assert_eq!(past_screen(rect_of((0.0, -20.0, 1920.0, 32.0)), screen), rect_of((-96.0, -116.0, 2112.0, 128.0)));
        // One clear of it stays as it is.
        assert_eq!(past_screen(rect_of((10.0, 10.0, 300.0, 32.0)), screen), rect_of((10.0, 10.0, 300.0, 32.0)));
        // A side bar at the left, round at its free side; one that is round
        // everywhere is a card.
        let (bar, free) = (rect_of((0.0, 32.0, 300.0, 900.0)), Corners { top_right: px(16.0), bottom_right: px(16.0), ..Corners::default() });
        assert_eq!(super::past_screen(bar, free, screen), rect_of((-96.0, 32.0, 396.0, 900.0)));
        assert_eq!(super::past_screen(bar, Corners::all(px(16.0)), screen), bar);
    }

    #[test]
    fn a_fillet_at_the_screen_gets_the_edge_it_curves_into() {
        let screen = (1920.0, 1080.0);
        assert_eq!(screen_side((0.0, 32.0, 16.0), screen), Some(rect_of((-96.0, 0.0, 96.0, 80.0))));
        assert_eq!(screen_side((1904.0, 32.0, 16.0), screen), Some(rect_of((1920.0, 0.0, 96.0, 80.0))));
        assert_eq!(screen_side((40.0, 0.0, 16.0), screen), Some(rect_of((8.0, -96.0, 80.0, 96.0))));
        // Between the bar and a sidebar.
        assert_eq!(screen_side((400.0, 32.0, 16.0), screen), None);
    }

    #[test]
    fn a_drawer_hangs_from_the_bar_or_brings_its_own_edge() {
        let count = |alone: bool, y: f32| {
            let sheets = Sheets::default();
            let clear = Clear { sheets: sheets.clone(), tint: [0.1; 4], opacity: 1.0, shadow: 1.0, surface: (1920.0, 600.0), behind: 32.0, alone };
            Layer::Clear(clear).drawer(Edge::Top, (100.0, y, 400.0, 300.0), DrawerEnd::flared(16.0, 16.0), DrawerEnd::flared(16.0, 16.0), 1.0);
            sheets.len()
        };
        assert_eq!(count(false, 32.0), 1);
        assert_eq!(count(true, 32.0), 2);
        // The notch hangs from the screen itself.
        assert_eq!(count(false, 0.0), 2);
    }
}
