//! Desktop cards and GPU visualizers, each on its **own small layer
//! surface** on the Bottom layer (`mandara-desktop`), sized to the piece.
//!
//! Resource rules (they are what makes these affordable):
//!
//! * nothing exists while no card is placed (`[[desktop.widgets.items]]`
//!   of kind `card`, see [`mandara_config::desktop_cards`]);
//! * a surface is created only while its card is *visible* and destroyed
//!   when it hides: the now-playing card while a player is active (plus a
//!   grace period after it stops), a visualizer while music plays (plus
//!   the silence window), the calendar whenever it is placed;
//! * surfaces are as small as the card (a full-output GPUI surface costs
//!   ~130 MiB of VRAM at 4K; a 2560 × 140 strip a few MiB) and take input
//!   only on the card itself (visualizers take none);
//! * a card that comes or goes moves for a moment ([`passage`]); at rest
//!   nothing asks for frames;
//! * visualizers sample the spectrum only while audio plays and stop
//!   drawing after the configured silence (see [`visualizer`]).
//!
//! The host reconciles the open surfaces with the config, the outputs and
//! the media state whenever one of them changes (and once more when a
//! grace period ends) — never per frame.

pub mod calendar_card;
pub mod now_playing;
mod passage;
pub mod visualizer;

use std::time::{Duration, Instant};

use self::passage::{From, Passage, Seen};

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Global, Pixels, Task,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowId, WindowKind, WindowOptions, point, px,
    size,
};
use mandara_config::ShellConfig;
use mandara_config::desktop_cards::{
    self as dc, CALENDAR, FRAMED_BARS, MIRRORED_BARS, NOW_PLAYING, WAVE,
};
use mandara_config::desktop_widgets::{DesktopWidget, Placement};
use mandara_core::SurfaceRole;
use mandara_services::PlaybackStatus;

use crate::glass::ReadOn as _;
use crate::bar::layout::Metrics;
use crate::state::config;

/// Layer-shell exclusive zone `-1`: placed against the whole output,
/// ignoring other surfaces' reserved zones.
const IGNORE_ZONES: f32 = -1.0;

/// Transparent room around a card for its soft shadow (outside the input
/// region, so it never catches clicks).
pub const SHADOW_PAD_PX: f32 = 14.0;
/// The most a card's shadow drops.
const SHADOW_DROP_PX: f32 = 3.0;
/// How many of its blurs a shadow takes to fade out to the eye.
const SHADOW_FADE: f32 = 2.6;

/// The soft shadow under a card: a panel's, drawn in until it ends inside
/// the [`SHADOW_PAD_PX`] around it. A longer one is cut off in a square.
pub(crate) fn elevation(p: &mandara_theme::MandaraPalette) -> Vec<gpui::BoxShadow> {
    let mut shadows = crate::plugins::panel_fx::elevation(p, 1.0);
    for shadow in shadows.iter_mut().filter(|shadow| shadow.blur_radius > px(0.0)) {
        shadow.offset.y = shadow.offset.y.min(px(SHADOW_DROP_PX));
        shadow.blur_radius = shadow.blur_radius.min((px(SHADOW_PAD_PX) - shadow.offset.y - shadow.spread_radius) / SHADOW_FADE);
    }
    shadows
}

/// What a visible card needs from the media & audio state.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaPresence {
    /// A player is loaded (playing or paused).
    pub active: bool,
    pub playing: bool,
    /// At least one unmuted non-MPRIS playback stream (e.g. a Steam game or
    /// browser tab) is actively outputting sound.
    pub audio: bool,
}

impl MediaPresence {
    pub fn of(cx: &App) -> Self {
        let hub = crate::hub::hub(cx);
        let h = hub.read(cx);
        let m = h.media.as_ref();
        Self {
            active: m.is_some_and(|m| m.status != PlaybackStatus::Stopped),
            playing: m.is_some_and(|m| m.status == PlaybackStatus::Playing),
            audio: h.audio.playback_active && !h.audio.all_muted,
        }
    }

    /// True whenever an MPRIS player OR another desktop sound stream is active.
    pub fn audio_playing(self) -> bool {
        self.playing || self.audio
    }
}

/// When the media state last changed in a way cards care about.
#[derive(Copy, Clone, Debug, Default)]
pub struct MediaClock {
    pub seen: MediaPresence,
    /// No active player since then.
    pub inactive_since: Option<Instant>,
    /// Neither media nor audio playing since then.
    pub quiet_since: Option<Instant>,
}

impl MediaClock {
    /// Follows `now_state` (call on every media or audio change).
    pub fn observe(&mut self, state: MediaPresence, now: Instant) {
        if state.active {
            self.inactive_since = None;
        } else if self.seen.active && self.inactive_since.is_none() {
            self.inactive_since = Some(now);
        }
        if state.audio_playing() {
            self.quiet_since = None;
        } else if self.seen.audio_playing() && self.quiet_since.is_none() {
            self.quiet_since = Some(now);
        }
        self.seen = state;
    }
}

/// Whether a card is visible now, and when that may next change.
pub fn visible(
    card: &str,
    widget: &DesktopWidget,
    clock: &MediaClock,
    cfg: &ShellConfig,
    now: Instant,
) -> (bool, Option<Instant>) {
    let within = |since: Option<Instant>, keep: Duration| match since {
        None => (true, None),
        Some(t) if now < t + keep => (true, Some(t + keep)),
        Some(_) => (false, None),
    };
    match card {
        NOW_PLAYING => {
            let opts: dc::NowPlayingOptions = card_opts(widget);
            // Never shown for a player that was never active.
            if !clock.seen.active && clock.inactive_since.is_none() {
                return (false, None);
            }
            within(clock.inactive_since, opts.grace())
        }
        WAVE | FRAMED_BARS | MIRRORED_BARS => {
            if !clock.seen.audio_playing() && clock.quiet_since.is_none() {
                return (false, None);
            }
            within(clock.quiet_since, cfg.visualizers.silence())
        }
        _ => (true, None),
    }
}

fn card_opts<T: serde::de::DeserializeOwned + Default>(w: &DesktopWidget) -> T {
    dc::as_card(w).map(dc::options).unwrap_or_default()
}

/// A card's own size (logical px, without the shadow pad) on an `output`.
pub fn card_size(card: &str, widget: &DesktopWidget, output: (f32, f32)) -> (f32, f32) {
    let k = widget.place.scale();
    match card {
        NOW_PLAYING => now_playing::card_size(&card_opts(widget), k),
        CALENDAR => calendar_card::card_size(&card_opts(widget), k),
        WAVE => (output.0, card_opts::<dc::WaveOptions>(widget).height() * k),
        MIRRORED_BARS => (
            output.0,
            card_opts::<dc::MirroredBarsOptions>(widget).height() * k,
        ),
        FRAMED_BARS => {
            let (w, h) = card_opts::<dc::FramedBarsOptions>(widget).size();
            (w * k, h * k)
        }
        c if dc::parse_plugin_card(c).is_some() => {
            let (w, h) = card_opts::<dc::PluginCardOptions>(widget).size();
            (w * k, h * k)
        }
        dc::SUDOKU => crate::games::sudoku::view::size(
            card_opts::<dc::GameCardOptions>(widget).width(card)
                / crate::games::sudoku::view::REF_W
                * k,
        ),
        dc::TILES => crate::games::tiles::view::size(
            card_opts::<dc::GameCardOptions>(widget).width(card) / crate::games::tiles::view::REF_W
                * k,
        ),
        dc::NUMBER_SLIDE => crate::games::slide::view::size(
            card_opts::<dc::GameCardOptions>(widget).width(card) / crate::games::slide::view::REF_W
                * k,
        ),
        // As tall as the field being played needs.
        dc::MINESWEEPER => crate::games::mines::view::card_size(
            crate::games::mines::model::live_size(),
            card_opts::<dc::GameCardOptions>(widget).width(card) * k,
        ),
        dc::PICTURE_PUZZLE => crate::games::jigsaw::view::card_size(
            card_opts::<dc::GameCardOptions>(widget).width(card) * k,
        ),
        _ => (0.0, 0.0),
    }
}

/// Strips run edge to edge and carry no shadow.
pub fn is_strip(card: &str) -> bool {
    matches!(card, WAVE | MIRRORED_BARS)
}

/// The output area a card may use: the output less every bar stack reserved
/// on each of its edges (and a side bar's reservation), so a bottom-anchored
/// card never runs under an extra bar on the bottom edge.
pub fn usable_area(
    cfg: &ShellConfig,
    monitor: &str,
    output: (f32, f32),
    live: &crate::bar::gaps::Live,
) -> Bounds<Pixels> {
    use mandara_config::BarPosition;
    let (mut x0, mut y0, mut x1, mut y1) = (0.0f32, 0.0f32, output.0, output.1);
    for position in [
        BarPosition::Top,
        BarPosition::Bottom,
        BarPosition::Left,
        BarPosition::Right,
    ] {
        let zone = crate::shell::ExclusionView::zone_for(position, cfg, monitor, live);
        if zone <= 0.0 {
            continue;
        }
        match position {
            BarPosition::Top => y0 = y0.max(zone),
            BarPosition::Bottom => y1 = y1.min(output.1 - zone),
            BarPosition::Left => x0 = x0.max(zone),
            BarPosition::Right => x1 = x1.min(output.0 - zone),
        }
    }
    // A vertical bar's screen frame insets the edges it does not take —
    // including the opposite vertical edge, so a right-anchored card does
    // not sit under the frame strip.
    let frame = if cfg.bar_on_output(monitor) { Metrics::of(cfg, crate::style::radius_scale()).screen_frame } else { 0.0 };
    if frame > 0.0 {
        y0 = y0.max(frame);
        y1 = y1.min(output.1 - frame);
        x0 = x0.max(frame);
        x1 = x1.min(output.0 - frame);
    }
    Bounds {
        origin: point(px(x0), px(y0)),
        size: size(px((x1 - x0).max(0.0)), px((y1 - y0).max(0.0))),
    }
}

/// The surface rect of a card on an output (logical px, output-relative),
/// including its shadow pad.
pub fn surface_rect(
    card: &str,
    place: &Placement,
    area: Bounds<Pixels>,
    card_size: (f32, f32),
    rtl: bool,
) -> Bounds<Pixels> {
    let (ax, ay, aw, ah) = (
        f32::from(area.origin.x),
        f32::from(area.origin.y),
        f32::from(area.size.width),
        f32::from(area.size.height),
    );
    if is_strip(card) {
        let h = card_size.1.min(ah);
        let y = if dc::strip_on_top(place.anchor) {
            ay
        } else {
            ay + ah - h
        };
        return Bounds {
            origin: point(px(ax), px(y)),
            size: size(px(aw), px(h)),
        };
    }
    let (x, y) = dc::card_origin(place, (aw, ah), card_size, rtl);
    let pad = SHADOW_PAD_PX;
    Bounds {
        origin: point(px(ax + x - pad), px(ay + y - pad)),
        size: size(px(card_size.0 + pad * 2.0), px(card_size.1 + pad * 2.0)),
    }
}

/// Layer-surface options of a card surface at `rect` on its output. Games
/// take the keyboard when clicked (`OnDemand`: the compositor gives it on a
/// click and takes it back when you click a window); the other cards never.
fn options(
    rect: Bounds<Pixels>,
    display: Option<gpui::DisplayId>,
    keyboard: KeyboardInteractivity,
) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: rect.size,
        })),
        focus: false,
        show: true,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: SurfaceRole::Desktop.namespace().to_string(),
            layer: Layer::Bottom,
            anchor: Anchor::TOP | Anchor::LEFT,
            // Placed against the whole output (the usable area is already
            // taken into account by the rect).
            exclusive_zone: Some(px(IGNORE_ZONES)),
            exclusive_edge: None,
            margin: Some((rect.origin.y, px(0.0), px(0.0), rect.origin.x)),
            keyboard_interactivity: keyboard,
        }),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(mandara_core::SHELL_APP_ID.to_string()),
        // Cards pace themselves (timers / their own frame cap).
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// One open card surface.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    widget: String,
    card: String,
    output: String,
    /// Surface rect, rounded to whole px (a change re-creates the surface:
    /// layer surfaces can't move).
    rect: (i32, i32, i32, i32),
}

impl Key {
    /// The one of `others` that is this card elsewhere: the same widget, or
    /// another of its kind (a look names its own).
    fn elsewhere<'a>(&self, others: impl Iterator<Item = &'a Key> + Clone) -> Option<&'a Key> {
        let mut kin = others.filter(|k| (&k.card, &k.output) == (&self.card, &self.output));
        kin.clone().find(|k| k.widget == self.widget).or_else(|| kin.next())
    }
}

/// A card window's root: hosts the card view as a child so the card renders
/// inside layout like every other view (GPUI's view-local helpers —
/// redraw timers, image slots — need a view on the render stack).
///
/// Cards of liquid glass have their body from here, which knows where on the
/// display the surface is.
pub struct Root {
    view: gpui::AnyView,
    place: Key,
    /// The card that fades, and its glass with it.
    fades: Option<gpui::Entity<now_playing::NowPlayingView>>,
    /// It is coming, going, or making room.
    passage: Option<Passage>,
    /// Where it can be pressed, as last told the compositor.
    pressed_at: Option<Option<(i32, i32)>>,
}

/// A card fainter than this lets presses through.
const PRESSED_FROM: f32 = 0.5;

/// Whether `card` can be pressed, and its surface's root keeps track of where
/// (the others see to that themselves).
fn is_pressed(card: &str) -> bool {
    card == CALENDAR || dc::GAMES.contains(&card) || dc::parse_plugin_card(card).is_some()
}

impl Root {
    fn new(view: gpui::AnyView, place: Key, from: From) -> Self {
        let passage = Passage::new(from, is_strip(&place.card));
        Self { view, place, fades: None, passage, pressed_at: None }
    }

    /// Presses reach the card where it is seen, and what is below it through
    /// its shadow.
    fn take_presses(&mut self, pose: passage::Pose, window: &mut gpui::Window) {
        if !is_pressed(&self.place.card) {
            return;
        }
        let at = (pose.shown >= PRESSED_FROM).then(|| (pose.by.0.round() as i32, pose.by.1.round() as i32));
        if self.pressed_at.replace(at) == Some(at) {
            return;
        }
        let (_, _, w, h) = self.place.rect;
        let card = at.map(|(x, y)| Bounds {
            origin: point(px(SHADOW_PAD_PX + x as f32), px(SHADOW_PAD_PX + y as f32)),
            size: size(px(w as f32 - 2.0 * SHADOW_PAD_PX), px(h as f32 - 2.0 * SHADOW_PAD_PX)),
        });
        window.set_input_region(Some(card.as_slice()));
    }

    /// Out of sight, then its surface closes.
    fn leave(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        if mandara_core::spring::motion_profile().reduce {
            return self.close(window, cx);
        }
        if self.passage.as_ref().is_some_and(Passage::leaving) {
            return;
        }
        let (away, after) = Passage::away(self.passage.as_ref(), is_strip(&self.place.card));
        self.passage = Some(away);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update_in(cx, |this, window, cx| this.close(window, cx));
        })
        .detach();
    }

    fn close(&self, window: &mut gpui::Window, cx: &mut App) {
        forget(window.window_handle().window_id(), cx);
        window.remove_window();
    }

    /// The card's pane and what it is made of, if it stands on one and
    /// panels are glass.
    fn pane(&self, window: &mut gpui::Window, cx: &mut App) -> Option<(gpui::Div, crate::glass::Behind)> {
        use gpui::{ParentElement as _, Styled as _};
        if !crate::style::glass_panels() || is_strip(&self.place.card) {
            return None;
        }
        let palette = mandara_core::frame_palette(window, cx);
        let (x, y, w, h) = self.place.rect;
        let (scale, faded) = {
            let cfg = crate::state::config(cx).read(cx).get();
            let widget = placed(cfg, &self.place.widget, window.window_handle().window_id(), &self.place.card, cx);
            if dc::GAMES.contains(&self.place.card.as_str()) && widget.is_some_and(|w| card_opts::<dc::GameCardOptions>(w).style != dc::GameStyle::Glass) {
                return None;
            }
            // (The box of bars fades with its bars; other cards don't.)
            (widget.map_or(1.0, |w| w.place.scale()), widget.filter(|_| self.place.card == FRAMED_BARS).map_or(1.0, |w| w.place.opacity()))
        };
        let behind = crate::glass::behind(&self.place.output, (x as f32, y as f32), &palette, window, cx)?;
        let shown = self.fades.as_ref().map_or(faded, |card| card.read(cx).shown());
        let (w, h) = (w as f32 - 2.0 * SHADOW_PAD_PX, h as f32 - 2.0 * SHADOW_PAD_PX);
        let pane = gpui::div().absolute().left(px(SHADOW_PAD_PX)).top(px(SHADOW_PAD_PX)).w(px(w)).h(px(h)).opacity(shown).child(behind.pane(px(crate::style::card_radius() * scale)));
        Some((pane, behind))
    }
}

impl gpui::Render for Root {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, prelude::FluentBuilder as _};
        let under_way = self.passage.as_mut().map(|p| p.step(Instant::now()));
        let pose = self.passage.as_ref().map(Passage::pose);
        if under_way == Some(true) {
            window.request_animation_frame();
        } else if self.passage.as_ref().is_some_and(Passage::leaving) {
            // (Drawn out of sight a last time.)
            self.close(window, cx);
        } else {
            self.passage = None;
        }
        self.take_presses(pose.unwrap_or(passage::Pose::REST), window);
        let (pane, behind) = self.pane(window, cx).unzip();
        gpui::div()
            .relative()
            .size_full()
            .when_some(pose, |el, pose| el.left(px(pose.by.0)).top(px(pose.by.1)).opacity(pose.shown))
            .children(pane)
            .child(self.view.clone())
            .read_on(behind.as_ref())
    }
}

enum Handle {
    NowPlaying(
        WindowHandle<Root>,
        gpui::Entity<now_playing::NowPlayingView>,
    ),
    Other(WindowHandle<Root>),
}

impl Handle {
    fn any(&self) -> AnyWindowHandle {
        match self {
            Handle::NowPlaying(h, _) | Handle::Other(h) => (*h).into(),
        }
    }

    /// Where the card is seen on its surface.
    fn seen(&self, cx: &App) -> Seen {
        let (Handle::NowPlaying(h, _) | Handle::Other(h)) = self;
        h.read(cx).ok().and_then(|root| root.passage.as_ref()).map_or(Seen::REST, Passage::seen)
    }

    /// Closes the surface: once the card is out of sight, or (`now`) at once.
    fn close(&self, now: bool, cx: &mut App) {
        match self {
            Handle::NowPlaying(h, view) => {
                let view = view.clone();
                let _ = h.update(cx, move |_, window, cx| {
                    view.update(cx, |v, cx| v.leave(window, cx))
                });
            }
            Handle::Other(h) => {
                let _ = h.update(cx, |root, window, cx| {
                    if now { window.remove_window() } else { root.leave(window, cx) }
                });
            }
        }
    }
}

struct OpenSurface {
    key: Key,
    /// As it was last shown: it stays like that on its way out.
    widget: DesktopWidget,
    display: Option<gpui::DisplayId>,
    handle: Handle,
}

#[derive(Default)]
struct Host {
    open: Vec<OpenSurface>,
    /// The surfaces of cards on their way out, and their widgets.
    leaving: Vec<(AnyWindowHandle, DesktopWidget)>,
    clock: MediaClock,
    /// Re-check once the earliest grace period ends.
    timer: Option<(Instant, Task<()>)>,
}

impl Global for Host {}

/// Which widget a card's view is, and the surface it is on: for a moment two
/// of one name may be there, one on its way out.
#[derive(Clone)]
pub struct CardOf {
    widget: String,
    surface: WindowId,
}

impl CardOf {
    fn on(window: &gpui::Window, widget: String) -> Self {
        Self { widget, surface: window.window_handle().window_id() }
    }

    /// The widget's name.
    pub(crate) fn id(&self) -> &str {
        &self.widget
    }

    /// The widget as it is set now, if it is a card of kind `card`.
    pub(crate) fn placed<'a>(&self, cfg: &'a ShellConfig, card: &str, cx: &'a App) -> Option<&'a DesktopWidget> {
        placed(cfg, &self.widget, self.surface, card, cx)
    }
}

/// The widget `id` shown on `surface`, if it is a card of kind `card`: on its
/// way out as it was, whatever the configuration has by that name now.
fn placed<'a>(cfg: &'a ShellConfig, id: &str, surface: WindowId, card: &str, cx: &'a App) -> Option<&'a DesktopWidget> {
    let leaving = cx.try_global::<Host>().and_then(|host| host.leaving.iter().find(|(h, _)| h.window_id() == surface));
    leaving.map(|(_, w)| w).or_else(|| cfg.desktop.widgets.get(id)).filter(|w| dc::as_card(w).is_some_and(|c| c.card == card))
}

/// The card's surface `surface` closes.
fn forget(surface: WindowId, cx: &mut App) {
    if let Some(host) = cx.try_global::<Host>()
        && let Some(i) = host.leaving.iter().position(|(h, _)| h.window_id() == surface)
    {
        cx.global_mut::<Host>().leaving.swap_remove(i);
    }
}

fn alive(h: AnyWindowHandle, cx: &App) -> bool {
    cx.windows().iter().any(|w| w.window_id() == h.window_id())
}

fn should_keep_open_surface(
    alive: bool,
    open_key: &Key,
    open_display: Option<gpui::DisplayId>,
    current_display: Option<gpui::DisplayId>,
    want: &[(Key, usize)],
) -> bool {
    alive && open_display == current_display && want.iter().any(|(k, _)| *k == *open_key)
}

fn should_reconcile_on_outputs(
    widgets: &mandara_config::desktop_widgets::DesktopWidgetsConfig,
    editing: bool,
    open: usize,
) -> bool {
    ((!widgets.hidden || editing) && dc::enabled_cards(widgets).next().is_some()) || open > 0
}

fn outputs(cx: &App) -> Vec<mandara_core::OutputGeometry> {
    crate::outputs::geometries(cx)
}

/// Number of card surfaces open right now (tests, diagnostics).
pub fn open_count(cx: &App) -> usize {
    cx.try_global::<Host>().map_or(0, |h| h.open.len())
}

/// Areas that must receive pointer input even when the desktop canvas is
/// above these cards on the same layer.
pub(crate) fn input_exclusions(output: &str, cx: &App) -> Vec<mandara_core::shm_canvas::Rect> {
    let Some(host) = cx.try_global::<Host>() else {
        return Vec::new();
    };
    host.open
        .iter()
        .filter(|s| {
            s.key.output == output
                && !matches!(s.key.card.as_str(), WAVE | FRAMED_BARS | MIRRORED_BARS)
        })
        .map(|s| {
            let (x, y, w, h) = s.key.rect;
            mandara_core::shm_canvas::Rect::new(x, y, w as u32, h as u32)
        })
        .collect()
}

/// Every wanted surface `(key, output index)` and the next time
/// visibility may change.
fn plan(
    cfg: &ShellConfig,
    outs: &[mandara_core::OutputGeometry],
    clock: &MediaClock,
    rtl: bool,
    now: Instant,
    live: impl Fn(&str) -> crate::bar::gaps::Live,
) -> (Vec<(Key, usize)>, Option<Instant>) {
    let mut want = Vec::new();
    let mut next: Option<Instant> = None;
    for (w, c) in dc::enabled_cards(&cfg.desktop.widgets) {
        let (shown, until) = visible(&c.card, w, clock, cfg, now);
        if let Some(t) = until {
            next = Some(next.map_or(t, |n| n.min(t)));
        }
        if !shown {
            continue;
        }
        for (i, o) in outs.iter().enumerate() {
            if !o.has_size() || !w.place.shows_on(&[o.name.as_str()]) {
                continue;
            }
            let output = (o.width as f32, o.height as f32);
            let area = usable_area(cfg, &o.name, output, &live(&o.name));
            let card = card_size(&c.card, w, (f32::from(area.size.width), output.1));
            if card.0 < 1.0 || card.1 < 1.0 {
                continue;
            }
            let r = surface_rect(&c.card, &w.place, area, card, rtl);
            let rect = (
                f32::from(r.origin.x).round() as i32,
                f32::from(r.origin.y).round() as i32,
                f32::from(r.size.width).round() as i32,
                f32::from(r.size.height).round() as i32,
            );
            want.push((
                Key {
                    widget: w.id.clone(),
                    card: c.card.clone(),
                    output: o.name.clone(),
                    rect,
                },
                i,
            ));
        }
    }
    (want, next)
}

/// Re-plans the card surfaces now (desktop edit mode started or ended:
/// hidden cards show while editing).
pub(crate) fn refresh(cx: &mut App) {
    if cx.has_global::<Host>() {
        reconcile(cx);
    }
}

fn reconcile(cx: &mut App) {
    let mut cfg = config(cx).read(cx).snapshot();
    if cfg.desktop.widgets.hidden && !crate::desktop_edit::active(cx) {
        std::sync::Arc::make_mut(&mut cfg)
            .desktop
            .widgets
            .items
            .retain(|w| dc::as_card(w).is_none());
    }
    // Cards whose plugin is switched off aren't shown.
    if cfg
        .desktop
        .widgets
        .items
        .iter()
        .any(|w| dc::as_card(w).is_some() && !crate::desktop_plugins::shows(w, &cfg, cx))
    {
        let snapshot = cfg.clone();
        std::sync::Arc::make_mut(&mut cfg)
            .desktop
            .widgets
            .items
            .retain(|w| {
                dc::as_card(w).is_none() || crate::desktop_plugins::shows(w, &snapshot, cx)
            });
    }
    let now = Instant::now();
    let presence = MediaPresence::of(cx);
    let mut host = cx.remove_global::<Host>();
    host.clock.observe(presence, now);
    let outs = outputs(cx);
    let (want, next) = plan(&cfg, &outs, &host.clock, crate::bidi::rtl(), now, |output| {
        crate::bar::gaps::Live::on(&cfg, output, cx)
    });
    // (Its display may have gone before it was out of sight.)
    host.leaving.retain(|(surface, _)| alive(*surface, cx));
    // Close what is no longer wanted (or whose window / display went away).
    let still = crate::desktop_edit::active(cx) || mandara_core::spring::motion_profile().reduce;
    let mut keep = Vec::new();
    let mut before: Vec<(Key, Seen)> = Vec::new();
    let open = std::mem::take(&mut host.open);
    // What is opened below, and may take the place of one that closes.
    let fresh: Vec<&Key> = want.iter().map(|(key, _)| key).filter(|key| open.iter().all(|entry| entry.key != **key)).collect();
    for mut entry in open {
        let live = alive(entry.handle.any(), cx);
        if !live {
            continue;
        }
        let current_display = crate::outputs::display_for(&entry.key.output, cx);
        if should_keep_open_surface(live, &entry.key, entry.display, current_display, &want) {
            if let Some(w) = cfg.desktop.widgets.get(&entry.key.widget).filter(|w| **w != entry.widget) {
                entry.widget = w.clone();
            }
            keep.push(entry);
        } else {
            tracing::info!(
                "desktop card {} on {}: hidden",
                entry.key.card,
                entry.key.output
            );
            // (One that only makes room is replaced where it is.)
            let next = entry.key.elsewhere(fresh.iter().copied());
            let seen = entry.handle.seen(cx);
            let replaced = next.is_some_and(|key| From::surface(Some((entry.key.rect, seen)), key.rect, still) != From::Nowhere);
            let now = still || replaced || current_display != entry.display;
            if !now && let Handle::Other(surface) = &entry.handle {
                host.leaving.push(((*surface).into(), entry.widget));
            }
            entry.handle.close(now, cx);
            before.push((entry.key, seen));
        }
    }
    host.open = keep;
    for (key, _) in want {
        if host.open.iter().any(|s| s.key == key) {
            continue;
        }
        let Some(shown) = cfg.desktop.widgets.get(&key.widget).cloned() else { continue };
        let was = key.elsewhere(before.iter().map(|(was, _)| was)).and_then(|was| before.iter().find(|(key, _)| key == was));
        let from = From::surface(was.map(|(was, seen)| (was.rect, *seen)), key.rect, still);
        let rect = Bounds {
            origin: point(px(key.rect.0 as f32), px(key.rect.1 as f32)),
            size: size(px(key.rect.2 as f32), px(key.rect.3 as f32)),
        };
        let display = crate::outputs::display_for(&key.output, cx);
        let keyboard = if dc::GAMES.contains(&key.card.as_str()) {
            KeyboardInteractivity::OnDemand
        } else {
            KeyboardInteractivity::None
        };
        let opts = options(rect, display, keyboard);
        let (widget, place) = (key.widget.clone(), key.clone());
        let opened = match key.card.as_str() {
            NOW_PLAYING => {
                let mut inner = None;
                let slot = &mut inner;
                cx.open_window(opts, move |window, cx| {
                    let view = cx.new(|cx| now_playing::NowPlayingView::new(widget, window, cx));
                    *slot = Some(view.clone());
                    // (It fades by itself.)
                    cx.new(|_| Root { fades: Some(view.clone()), ..Root::new(view.into(), place, From::Here) })
                })
                .and_then(|h| {
                    inner
                        .map(|v| Handle::NowPlaying(h, v))
                        .ok_or_else(|| anyhow::anyhow!("no card view"))
                })
            }
            CALENDAR => cx
                .open_window(opts, move |window, cx| {
                    let view = cx.new(|cx| calendar_card::CalendarView::new(CardOf::on(window, widget), window, cx));
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other),
            dc::SUDOKU => cx
                .open_window(opts, move |window, cx| {
                    let model = crate::games::sudoku(cx);
                    let view = cx.new(|cx| {
                        crate::games::sudoku::view::SudokuView::new(
                            model,
                            crate::games::sudoku::view::Surface::Desktop { widget: CardOf::on(window, widget) },
                            window,
                            cx,
                        )
                    });
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other),
            dc::TILES => cx
                .open_window(opts, move |window, cx| {
                    let model = crate::games::tiles(cx);
                    let view = cx.new(|cx| {
                        crate::games::tiles::view::TilesView::new(
                            model,
                            crate::games::sudoku::view::Surface::Desktop { widget: CardOf::on(window, widget) },
                            window,
                            cx,
                        )
                    });
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other),
            dc::NUMBER_SLIDE => cx
                .open_window(opts, move |window, cx| {
                    let model = crate::games::model::<crate::games::slide::model::Slide>(cx);
                    let view = cx.new(|cx| {
                        crate::games::slide::view::SlideView::new(
                            model,
                            crate::games::sudoku::view::Surface::Desktop { widget: CardOf::on(window, widget) },
                            window,
                            cx,
                        )
                    });
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other),
            dc::MINESWEEPER => cx
                .open_window(opts, move |window, cx| {
                    let model = crate::games::model::<crate::games::mines::model::Mines>(cx);
                    let view = cx.new(|cx| {
                        crate::games::mines::view::MinesView::new(
                            model,
                            crate::games::sudoku::view::Surface::Desktop { widget: CardOf::on(window, widget) },
                            None,
                            window,
                            cx,
                        )
                    });
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other),
            dc::PICTURE_PUZZLE => cx
                .open_window(opts, move |window, cx| {
                    let model = crate::games::model::<crate::games::jigsaw::model::Jigsaw>(cx);
                    let view = cx.new(|cx| {
                        crate::games::jigsaw::view::JigsawView::new(
                            model,
                            crate::games::sudoku::view::Surface::Desktop { widget: CardOf::on(window, widget) },
                            window,
                            cx,
                        )
                    });
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other),
            card if dc::parse_plugin_card(card).is_some() => {
                let (card, size) = (
                    card.to_string(),
                    (
                        key.rect.2 as f32 - 2.0 * SHADOW_PAD_PX,
                        key.rect.3 as f32 - 2.0 * SHADOW_PAD_PX,
                    ),
                );
                cx.open_window(opts, move |window, cx| {
                    let view = crate::plugins::external::desktop_card_view(
                        &card, CardOf::on(window, widget), size, window, cx,
                    )
                    .unwrap_or_else(|| cx.new(|_| gpui::Empty).into());
                    cx.new(|_| Root::new(view, place, from))
                })
                .map(Handle::Other)
            }
            card => {
                let kind = visualizer::Kind::of(card);
                cx.open_window(opts, move |window, cx| {
                    let view = cx.new(|cx| visualizer::VisualizerView::new(CardOf::on(window, widget), kind, window, cx));
                    cx.new(|_| Root::new(view.into(), place, from))
                })
                .map(Handle::Other)
            }
        };
        match opened {
            Ok(h) => {
                tracing::info!(
                    "desktop card {} on {}: {}×{} surface",
                    key.card,
                    key.output,
                    key.rect.2,
                    key.rect.3
                );
                host.open.push(OpenSurface {
                    key,
                    widget: shown,
                    display,
                    handle: h,
                });
            }
            Err(err) => tracing::error!("desktop card surface: {err:#}"),
        }
    }
    // Wake up when the earliest grace period ends.
    host.timer = next.filter(|t| *t > now).map(|t| {
        let task = cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(t.saturating_duration_since(Instant::now()) + GRACE_SLACK)
                .await;
            cx.update(reconcile);
        });
        (t, task)
    });
    cx.set_global(host);
    // Over a live scene the desktop canvas leaves the cards' input to them.
    if crate::plugins::external::live::any() {
        crate::backdrop::refresh(cx);
    }
}

/// Added to grace deadlines so the re-check lands after them.
const GRACE_SLACK: Duration = Duration::from_millis(30);

/// What of the config a card host re-plans on (cheap to compare); plugins
/// switched on or off show or hide their cards.
type ConfigKey = (
    mandara_config::desktop_widgets::DesktopWidgetsConfig,
    mandara_config::desktop_cards::VisualizersConfig,
    mandara_config::bars::BarsConfig,
    mandara_config::outputs::DisplaysConfig,
    mandara_config::Locale,
    (Vec<String>, Vec<String>),
    mandara_config::dock::DockConfig,
    mandara_config::side_bars::SideBarsConfig,
);

fn config_key(cfg: &ShellConfig) -> ConfigKey {
    (
        cfg.desktop.widgets.clone(),
        cfg.visualizers.clone(),
        // Every bar, so an edit to any of them moves the cards' usable area.
        cfg.bars.clone(),
        cfg.displays.clone(),
        cfg.general.locale,
        (cfg.plugins.enabled.clone(), cfg.plugins.disabled.clone()),
        // And the dock, whose room the bar's strip keeps, and the side bars,
        // which keep it out of the bar while they are joined.
        cfg.dock.clone(),
        cfg.side_bars.clone(),
    )
}

/// Starts the host: it stays idle (no surfaces, no timers) until a card is
/// placed.
pub fn init(cx: &mut App) {
    cx.set_global(Host::default());
    reconcile(cx);
    let mut last = config_key(&config(cx).read(cx).snapshot());
    cx.observe(&config(cx), move |store, cx| {
        let next = config_key(&store.read(cx).snapshot());
        if next != last {
            last = next;
            reconcile(cx);
        }
    })
    .detach();
    let hub = crate::hub::hub(cx);
    cx.observe(&hub, |_, cx| {
        let presence = MediaPresence::of(cx);
        if cx
            .try_global::<Host>()
            .is_none_or(|h| h.clock.seen == presence)
        {
            return;
        }
        if dc::enabled_cards(&config(cx).read(cx).get().desktop.widgets)
            .next()
            .is_some()
        {
            reconcile(cx);
        } else if cx.has_global::<Host>() {
            // Keep the clock in step while no card is placed.
            cx.global_mut::<Host>()
                .clock
                .observe(presence, Instant::now());
        }
    })
    .detach();
    // The dock moved above the bar or back between its pills, or the pills
    // changed their rows.
    let room_changed = |cx: &mut App| {
        if dc::enabled_cards(&config(cx).read(cx).get().desktop.widgets).next().is_some() {
            reconcile(cx);
        }
    };
    crate::plugins::dock::on_inline_fallback(cx, room_changed).detach();
    crate::bar::gaps::on_rows(cx, room_changed).detach();
    cx.observe_global::<crate::overlays::Outputs>(|cx| {
        let cfg = config(cx).read(cx).snapshot();
        if should_reconcile_on_outputs(
            &cfg.desktop.widgets,
            crate::desktop_edit::active(cx),
            open_count(cx),
        ) {
            reconcile(cx);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(
        cfg: &ShellConfig,
        outs: &[mandara_core::OutputGeometry],
        clock: &MediaClock,
        rtl: bool,
        now: Instant,
    ) -> (Vec<(Key, usize)>, Option<Instant>) {
        super::plan(cfg, outs, clock, rtl, now, |_| Default::default())
    }
    use mandara_config::desktop_widgets::Anchor;

    fn cfg_with(cards: &[(&str, Anchor)]) -> ShellConfig {
        let mut cfg = ShellConfig::default();
        for (c, a) in cards {
            dc::set_card(&mut cfg.desktop.widgets, c, Some(*a));
        }
        cfg
    }

    fn out(name: &str, w: i32, h: i32) -> mandara_core::OutputGeometry {
        mandara_core::OutputGeometry {
            name: name.into(),
            x: 0,
            y: 0,
            width: w,
            height: h,
            mode: None,
        }
    }

    #[test]
    fn a_card_s_shadow_ends_inside_its_surface() {
        for p in [true, false].map(mandara_theme::engine::default_palette) {
            for shadow in elevation(&p).iter().filter(|shadow| shadow.blur_radius > px(0.0)) {
                assert!(shadow.offset.y + shadow.spread_radius + shadow.blur_radius * SHADOW_FADE <= px(SHADOW_PAD_PX + 0.01), "{shadow:?}");
            }
        }
    }

    #[test]
    fn joining_the_side_bars_moves_the_cards() {
        let mut cfg = ShellConfig::default();
        let apart = config_key(&cfg);
        cfg.side_bars.joined = !cfg.side_bars.joined;
        assert!(config_key(&cfg) != apart);
    }

    #[test]
    fn no_cards_no_surfaces() {
        let (want, next) = plan(
            &ShellConfig::default(),
            &[out("DP-1", 2560, 1440)],
            &MediaClock::default(),
            false,
            Instant::now(),
        );
        assert!(want.is_empty() && next.is_none());
    }

    #[test]
    fn media_cards_exist_only_while_media_is_active_then_for_the_grace() {
        let cfg = cfg_with(&[
            (NOW_PLAYING, Anchor::BottomLeft),
            (WAVE, Anchor::Bottom),
            (CALENDAR, Anchor::TopRight),
        ]);
        let outs = [out("DP-1", 2560, 1440)];
        let t0 = Instant::now();
        let mut clock = MediaClock::default();
        clock.observe(MediaPresence::default(), t0);
        // Nothing has played yet: only the calendar.
        let (want, _) = plan(&cfg, &outs, &MediaClock::default(), false, t0);
        assert_eq!(
            want.iter()
                .map(|(k, _)| k.card.as_str())
                .collect::<Vec<_>>(),
            [CALENDAR]
        );
        // Playing: all three.
        clock.observe(
            MediaPresence {
                active: true,
                playing: true,
                audio: false,
            },
            t0,
        );
        let (want, _) = plan(&cfg, &outs, &clock, false, t0);
        assert_eq!(want.len(), 3);
        // Stopped: both media cards linger, the visualizer for the silence
        // window, the card for its grace period; then both are gone.
        let t1 = t0 + Duration::from_secs(1);
        clock.observe(MediaPresence::default(), t1);
        let (want, next) = plan(&cfg, &outs, &clock, false, t1);
        assert_eq!(want.len(), 3);
        assert_eq!(next, Some(t1 + cfg.visualizers.silence()));
        let (want, _) = plan(
            &cfg,
            &outs,
            &clock,
            false,
            t1 + cfg.visualizers.silence() + Duration::from_millis(1),
        );
        assert_eq!(
            want.iter()
                .map(|(k, _)| k.card.as_str())
                .collect::<Vec<_>>(),
            [NOW_PLAYING, CALENDAR]
        );
        let grace = dc::NowPlayingOptions::default().grace();
        let (want, _) = plan(
            &cfg,
            &outs,
            &clock,
            false,
            t1 + grace + Duration::from_millis(1),
        );
        assert_eq!(
            want.iter()
                .map(|(k, _)| k.card.as_str())
                .collect::<Vec<_>>(),
            [CALENDAR]
        );
    }

    #[test]
    fn game_or_browser_audio_opens_visualizers_without_mpris() {
        let cfg = cfg_with(&[
            (NOW_PLAYING, Anchor::BottomLeft),
            (WAVE, Anchor::Bottom),
            (FRAMED_BARS, Anchor::BottomRight),
        ]);
        let outs = [out("DP-1", 2560, 1440)];
        let t0 = Instant::now();
        let mut clock = MediaClock::default();
        clock.observe(
            MediaPresence {
                active: false,
                playing: false,
                audio: true,
            },
            t0,
        );
        let (want, _) = plan(&cfg, &outs, &clock, false, t0);
        assert_eq!(
            want.iter()
                .map(|(k, _)| k.card.as_str())
                .collect::<Vec<_>>(),
            [WAVE, FRAMED_BARS]
        );
        let t1 = t0 + Duration::from_secs(1);
        clock.observe(MediaPresence::default(), t1);
        let (want, _) = plan(
            &cfg,
            &outs,
            &clock,
            false,
            t1 + cfg.visualizers.silence() + Duration::from_millis(1),
        );
        assert!(want.is_empty());
    }

    #[test]
    fn surfaces_are_sized_to_the_card_never_the_output() {
        let cfg = cfg_with(&[
            (NOW_PLAYING, Anchor::BottomLeft),
            (FRAMED_BARS, Anchor::BottomRight),
            (WAVE, Anchor::Bottom),
            (CALENDAR, Anchor::TopRight),
        ]);
        let mut clock = MediaClock::default();
        clock.observe(
            MediaPresence {
                active: true,
                playing: true,
                audio: false,
            },
            Instant::now(),
        );
        let (want, _) = plan(
            &cfg,
            &[out("DP-1", 2560, 1440)],
            &clock,
            false,
            Instant::now(),
        );
        for (k, _) in &want {
            let (w, h) = (k.rect.2, k.rect.3);
            assert!(
                w as i64 * h as i64 <= 2560 * 1440 / 8,
                "{} is {w}×{h}",
                k.card
            );
            assert!(
                k.rect.0 >= -(SHADOW_PAD_PX as i32) && k.rect.1 >= 0,
                "{k:?}"
            );
        }
        let wave = want.iter().find(|(k, _)| k.card == WAVE).unwrap();
        assert_eq!(wave.0.rect.2, 2560, "the wave spans the output");
        assert_eq!(wave.0.rect.1 + wave.0.rect.3, 1440, "on the bottom edge");
        // Below a top bar: the calendar keeps clear of it.
        let cal = want.iter().find(|(k, _)| k.card == CALENDAR).unwrap();
        let zone = crate::bar::layout::exclusive_zone(&Metrics::of(&cfg, 1.0));
        assert!(
            cal.0.rect.1 as f32 + SHADOW_PAD_PX >= zone,
            "{:?}",
            cal.0.rect
        );
    }

    #[test]
    fn side_bar_keeps_cards_beside_it() {
        let mut cfg = cfg_with(&[(CALENDAR, Anchor::TopLeft)]);
        cfg.bar_mut().position = mandara_config::BarPosition::Left;
        let area = usable_area(&cfg, "DP-1", (2560.0, 1440.0), &Default::default());
        assert_eq!(f32::from(area.origin.x), cfg.bar().vertical_width());
        // Its frame is round the displays it shows on, and no other.
        use mandara_config::outputs::{ScreenChoice, ScreenSet};
        let mut one = cfg.clone();
        one.bar_mut().screen_frame = true;
        one.bar_mut().displays = ScreenSet { show_on: ScreenChoice::Selected, outputs: vec!["DP-1".into()] };
        let on = |name| usable_area(&one, name, (2560.0, 1440.0), &Default::default());
        assert!(f32::from(on("DP-1").origin.y) > 0.0);
        assert_eq!(on("DP-2"), Bounds { origin: point(px(0.0), px(0.0)), size: size(px(2560.0), px(1440.0)) });
        let (want, _) = plan(
            &cfg,
            &[out("DP-1", 2560, 1440)],
            &MediaClock::default(),
            false,
            Instant::now(),
        );
        assert!(want[0].0.rect.0 as f32 + SHADOW_PAD_PX > cfg.bar().vertical_width());
    }

    #[test]
    fn plan_ignores_zero_sized_outputs_and_reconcile_tracks_display_ids() {
        let cfg = cfg_with(&[(CALENDAR, Anchor::TopRight)]);
        let (want, _) = plan(
            &cfg,
            &[
                out("HDMI-A-1", 0, 1080),
                out("HDMI-A-2", 2560, 0),
                out("DP-1", 1920, 1080),
            ],
            &MediaClock::default(),
            false,
            Instant::now(),
        );
        assert_eq!(want.len(), 1);
        assert_eq!(want[0].0.output, "DP-1");

        let key = &want[0].0;
        let d1 = Some(gpui::DisplayId::new(1));
        let d2 = Some(gpui::DisplayId::new(2));
        assert!(should_keep_open_surface(true, key, d1, d1, &want));
        assert!(
            !should_keep_open_surface(true, key, d1, d2, &want),
            "recreated wl_output replaces card surface"
        );
        assert!(!should_keep_open_surface(false, key, d1, d1, &want));
        assert!(!should_keep_open_surface(true, key, d1, d1, &[]));

        let empty_cfg = ShellConfig::default();
        assert!(!should_reconcile_on_outputs(
            &empty_cfg.desktop.widgets,
            false,
            0
        ));
        assert!(should_reconcile_on_outputs(
            &empty_cfg.desktop.widgets,
            false,
            1
        ));
        assert!(should_reconcile_on_outputs(&cfg.desktop.widgets, false, 0));
        let mut hidden_cfg = cfg.clone();
        hidden_cfg.desktop.widgets.hidden = true;
        assert!(!should_reconcile_on_outputs(
            &hidden_cfg.desktop.widgets,
            false,
            0
        ));
        assert!(should_reconcile_on_outputs(
            &hidden_cfg.desktop.widgets,
            true,
            0
        ));
    }
}
