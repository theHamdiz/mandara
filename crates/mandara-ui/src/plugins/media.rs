//! Media plugin (MPRIS2): now-playing in the bar and an artwork-themed
//! island panel (surface tint, glow,
//! accents, scrubber and play button derived from the album-art palette in
//! OKLCH, crossfading between tracks), a blurred art backdrop, a live audio
//! spectrum visualizer fed by `mandara_services::spectrum`, a draggable seek
//! scrubber and transport controls; a compact sidebar card.
//!
//! Performance notes: every view shares one [`Snap`] of the player (cloned
//! from the hub only when it changes, with its display strings prepared
//! once); the art theme is cached per artwork + palette; album art is
//! decoded once per track off the UI thread at the size it is drawn (never
//! through GPUI's path-keyed image cache, which keeps every cover ever shown
//! decoded); and panel-only state (decoded art, lyrics, labels) is freed a
//! moment after the panel or card stops rendering.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use super::panel_fx::visibility::Showing;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, App, FontWeight, ImageSource, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, RenderImage, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, Window, div, img, linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px, size,
};
use image::imageops::FilterType;
use mandara_core::{ToGpui, oklab_gradient};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{
    ArgKind, ArgSpec, CommandSpec, Output, PanelCx, PanelSpec, PluginInstance, PluginManifest,
    PluginRegistry, Zone,
};
use mandara_services::{MediaCommand, MediaState, PlaybackStatus};
use mandara_theme::{Color, MandaraPalette, MiniPalette, SeedColor};
use serde_json::json;

use super::{domain_view, domain_view_observing, on_panel_open};
use super::render_image::PreparedImage;
use crate::hub::Domains;
mod jobs;
pub(crate) mod lyrics_view;
use super::panel_fx::{
    ANGLE_DIAGONAL_DEG, ANGLE_DOWN_DEG, Cached, PanelShape, SpectrumTap, alpha,
    glow, readable, redraw_in, wash,
};
use crate::bidi::Bidi as _;
use crate::components::glass::Lit as _;
use crate::fonts::tabular_nums;
use crate::hub::hub;
use crate::icons::icon;
use crate::slider_visualizer::{External, Kind, Sound, external, follow_output, marked, output_sound};
use crate::kit::{card, ellipsize, format_duration, reveal, text, tokens};
use lyrics_view::LyricsPane;

pub const ID: &str = "media";

// ── Layout ───────────────────────────────────────────────────────────────

const PANEL_W: f32 = 420.0;
const PAD: f32 = 18.0;
const HEAD_H: f32 = 26.0;
const ART: f32 = 136.0;
const VIZ_H: f32 = 40.0;
const SCRUB_H: f32 = 38.0;
const TRANSPORT_H: f32 = 60.0;
/// Gaps between the panel's rows (head → info → visualizer → scrubber →
/// transport).
const HEAD_GAP: f32 = 14.0;
const INFO_GAP: f32 = 12.0;
const VIZ_GAP: f32 = 8.0;
const SCRUB_GAP: f32 = 4.0;
/// The scrubber's row when the slider is the visualizer: as much taller as
/// the slider.
const SOUND_SCRUB_H: f32 =
    SCRUB_H + crate::slider::progress_h(false, true) - crate::slider::progress_h(false, false);
/// The playing panel's rows without lyrics, the visualizer and the
/// scrubber: every row has a fixed height (the title clamps to
/// [`TITLE_MAX_LINES`], the info row is the art box).
const ROWS_H: f32 =
    PAD * 2.0 + HEAD_H + HEAD_GAP + ART + INFO_GAP + SCRUB_GAP + TRANSPORT_H;
/// The playing panel without lyrics: with a visualizer above the scrubber,
/// or with the scrubber as the visualizer.
const PLAYING_H: f32 = ROWS_H + VIZ_H + VIZ_GAP + SCRUB_H;
const PLAYING_SOUND_H: f32 = ROWS_H + SOUND_SCRUB_H;
const EMPTY_H: f32 = 216.0;
/// Space above the lyrics pane.
const LYRICS_GAP: f32 = 12.0;
/// Panel size changes smaller than this are ignored (no relayout jitter).
const SIZE_EPSILON_PX: f32 = 0.5;
/// A media player's full own volume (MPRIS `1.0`) in percent, for `media volume set`.
const PLAYER_PERCENT: f64 = 100.0;

/// Head: player pill padding / gap, its icon, and the level glyph.
const HEAD_ROW_GAP_PX: f32 = 8.0;
const PLAYER_PAD_L_PX: f32 = 4.0;
const PLAYER_PAD_R_PX: f32 = 10.0;
const PLAYER_GAP_PX: f32 = 6.0;
const PLAYER_ICON_PX: f32 = 18.0;
const PLAYER_GLYPH_PX: f32 = 11.0;
const PLAYER_GLYPH_BG_ALPHA: f32 = 0.2;
/// Player pill wash `(dark, light)`.
const PLAYER_WASH: (f32, f32) = (0.08, 0.06);
const LEVEL_H_PX: f32 = 12.0;
const LEVEL_BAR_W_PX: f32 = 3.0;
const LEVEL_GAP_PX: f32 = 2.0;
/// Level bar height at silence (share of the glyph) and its minimum.
const LEVEL_FLOOR: f32 = 0.25;
const LEVEL_MIN_PX: f32 = 3.0;
/// Level glyph bands: low, mid and high thirds of the spectrum.
const LEVEL_BANDS: usize = 3;

/// Characters kept of the title in the bar chip and of the player name.
const CHIP_TITLE_CHARS: usize = 34;
const PLAYER_NAME_CHARS: usize = 24;
/// Bar chip: gap, icon size and title width cap.
const CHIP_GAP_PX: f32 = 7.0;
const CHIP_ICON_PX: f32 = 13.0;
const CHIP_TITLE_MAX_W_PX: f32 = 260.0;

/// Info row: gap, art radius and glow (blur, spread, y offset), text sizes.
const INFO_ROW_GAP_PX: f32 = 16.0;
const ART_RADIUS_PX: f32 = 20.0;
const ART_GLOW: (f32, f32, f32) = (22.0, -4.0, 8.0);
const INFO_TEXT_GAP_PX: f32 = 4.0;
const TITLE_PX: f32 = 18.0;
/// Title line height for Latin / Arabic script.
const TITLE_LINE_PX: f32 = 23.0;
const TITLE_LINE_RTL_PX: f32 = 28.0;
const TITLE_MAX_LINES: usize = 2;
/// The title of Material's panel.
const TITLE_M3_PX: f32 = 20.0;
const ALBUM_GAP_PX: f32 = 5.0;
const ALBUM_ICON_PX: f32 = 11.0;
const ALBUM_ICON_ALPHA: f32 = 0.7;
/// Placeholder art: gradient alphas and glyph size share.
const ART_PLACEHOLDER_FILL: (f32, f32) = (0.35, 0.18);
const ART_PLACEHOLDER_GLYPH: f32 = 0.36;

/// Scrubber ([`crate::slider::progress`]): its labels' gap (compact, full).
const SCRUB_LABEL_GAP_PX: (f32, f32) = (3.0, 5.0);
/// The scrubbers' element ids (and drag-state keys).
const PANEL_SCRUBBER: &str = "media-progress";
const SIDEBAR_SCRUBBER: &str = "media-progress-s";
/// Shown instead of the remaining time when the length is unknown.
const UNKNOWN_TIME: &str = "--:--";
/// The live dot's size, and its gap to "Live", as a share of the text size.
const LIVE_DOT_EM: f32 = 0.5;

/// Transport: side button size, icon share and disabled alpha; gaps and
/// play button glow as shares of the play button size; contrast inks.
const SIDE_BUTTON_SCALE: f32 = 0.74;
const BUTTON_ICON_SCALE: f32 = 0.42;
const PLAY_ICON_SCALE: f32 = 0.4;
const DISABLED_ALPHA: f32 = 0.3;
const BUTTON_HOVER_ALPHA: f32 = 0.08;
const TRANSPORT_GAP_SCALE: f32 = 0.32;
const PLAY_GLOW_BLUR_SCALE: f32 = 0.36;
const PLAY_GLOW_SPREAD_PX: f32 = -2.0;
const PLAY_GLOW_DY_SCALE: f32 = 0.1;
/// How much of its colour the play button keeps as glass.
const PLAY_GLASS_ALPHA: f32 = 0.78;
const PLAY_HOVER_OPACITY: f32 = 0.9;
const PLAY_PANEL_PX: f32 = 56.0;
/// Material's transport, as shares of its height: the wide button, its
/// corners while it plays, the glyphs, and the gaps.
const PLAY_W_SHARE: f32 = 1.75;
const PLAY_CORNER_SHARE: f32 = 0.29;
const SIDE_ICON_SHARE: f32 = 0.43;
const SIDE_GAP_SHARE: f32 = 0.14;
const SIDE_FILL_ALPHA: f32 = 0.10;
const PLAY_SIDEBAR_PX: f32 = 40.0;
/// Light / dark ink choices on the play button (OKLCH L, C).
const INK_LIGHT: (f32, f32) = (0.99, 0.0);
const INK_DARK: (f32, f32) = (0.17, 0.02);

/// Empty state: ring diameters with alphas, glyph size, title gap.
const EMPTY_RINGS_PX: f32 = 96.0;
const EMPTY_RING_D_PX: [f32; 3] = [96.0, 72.0, 50.0];
const EMPTY_RING_ALPHA: [f32; 3] = [0.05, 0.08, 0.14];
const EMPTY_ICON_PX: f32 = 22.0;
const EMPTY_GAP_PX: f32 = 4.0;
const EMPTY_TITLE_GAP_PX: f32 = 10.0;

/// Backdrop: blurred art alpha `(dark, light)`, the bottom settle
/// gradient's alpha, the attached-panel seam extent and grain.
const BACKDROP_ALPHA: (f32, f32) = (0.42, 0.34);
const SETTLE_ALPHA: f32 = 0.7;
const SEAM_STOP: f32 = 0.3;
/// How much of all that stays on glass.
const GLASS_SHARE: f32 = 0.3;
/// Gradient angle pointing up (attached bottom bars).
const ANGLE_UP_DEG: f32 = 0.0;

/// Sidebar card: art size / radius.
const SIDE_ART_PX: f32 = 52.0;
const SIDE_ART_RADIUS_PX: f32 = 12.0;
/// How far the card's tonal fill leans toward the art tint (top, bottom).
const SIDE_TINT: (f32, f32) = (0.55, 0.4);

// ── Timing ───────────────────────────────────────────────────────────────

/// Track-change crossfade of the art theme and backdrop.
const FADE: Duration = Duration::from_millis(650);
/// Panel redraw while something moves (spectrum, crossfade, lyrics, drag).
const LIVE_FRAME: Duration = Duration::from_millis(16);
/// Panel redraw while playing without live audio (waits for capture and
/// ticks the time readouts).
const PLAYING_FRAME: Duration = Duration::from_millis(250);
/// Sidebar card redraw while playing (its scrubber and times).
const SIDEBAR_TICK: Duration = Duration::from_secs(1);
/// Between tracks some players publish metadata without a title for a
/// moment: the panel keeps showing the last track of the same player that
/// long instead of collapsing to the empty state and growing back.
const TITLE_GAP_HOLD: Duration = Duration::from_millis(1500);
/// How often the release watchdog checks a closed view.
const RELEASE_CHECK: Duration = Duration::from_secs(2);
/// Panel-only state is freed once its view hasn't rendered for this long.
const RELEASE_AFTER: Duration = Duration::from_secs(5);

// ── Art decoding ─────────────────────────────────────────────────────────

/// Backdrop: decoded cover is shrunk to this many pixels a side, then
/// blurred with this sigma; GPU upscaling reads as a deep gaussian blur.
const BACKDROP_PX: u32 = 56;
const BACKDROP_BLUR_SIGMA: f32 = 5.0;

// ── Art theme ────────────────────────────────────────────────────────────

/// Surface tint from the art's dominant colour: `(lightness, chroma share,
/// chroma cap)` of the top and bottom stops on dark and light themes.
const BG_DARK_TOP: (f32, f32, f32) = (0.27, 0.75, 0.085);
const BG_DARK_BOTTOM: (f32, f32, f32) = (0.165, 0.55, 0.06);
const BG_LIGHT_TOP: (f32, f32, f32) = (0.955, 0.35, 0.04);
const BG_LIGHT_BOTTOM: (f32, f32, f32) = (0.9, 0.5, 0.06);
/// Art glow alpha `(dark, light)`.
const ART_GLOW_ALPHA: (f32, f32) = (0.45, 0.35);

pub(crate) fn send(cx: &mut App, command: MediaCommand) {
    if let Some(service) = hub(cx).read(cx).media_service.clone() {
        service.send(command);
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Arabic-script text gets the Arabic face and single-line truncation
/// (wrapped right-to-left runs don't lay out reliably).
fn is_arabic(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF))
}

// ── Shared player snapshot ───────────────────────────────────────────────

/// A display string with its script direction, prepared once per change.
#[derive(Clone)]
struct Label {
    text: SharedString,
    arabic: bool,
}

impl Label {
    fn new(s: &str) -> Self {
        Self {
            text: SharedString::from(s.to_string()),
            arabic: is_arabic(s),
        }
    }
}

/// The followed player as every media view draws it: cloned from the hub
/// only when it changed, with its strings prepared once.
struct Snap {
    state: MediaState,
    title: Label,
    artist: Label,
    album: Label,
    /// Ellipsized title for the bar chip.
    chip_title: SharedString,
    /// Ellipsized player name for the panel head.
    player: SharedString,
    /// The player's (non-symbolic) app icon.
    app_icon: Option<PathBuf>,
}

impl Snap {
    fn new(state: &MediaState, previous: Option<&Snap>) -> Self {
        // Icon lookups touch the icon theme on disk: reuse the previous one
        // while the player is the same.
        let app_icon = match previous {
            Some(p) if p.state.identity == state.identity => p.app_icon.clone(),
            _ => crate::apps::icon_for_app_id(&state.identity, false)
                .filter(|r| !r.symbolic)
                .map(|r| r.path),
        };
        Self {
            title: Label::new(&state.title),
            artist: Label::new(&state.artist),
            album: Label::new(&state.album),
            chip_title: ellipsize(&state.title, CHIP_TITLE_CHARS).into(),
            player: ellipsize(&state.identity, PLAYER_NAME_CHARS).into(),
            app_icon,
            state: state.clone(),
        }
    }

    fn playing(&self) -> bool {
        self.state.status == PlaybackStatus::Playing
    }
}

thread_local! {
    static SNAP: RefCell<Option<Rc<Snap>>> = const { RefCell::new(None) };
}

/// The current player snapshot (any title), refreshed only on change.
fn snapshot(cx: &App) -> Option<Rc<Snap>> {
    let live = hub(cx).read(cx).media.as_ref();
    SNAP.with(|s| {
        let mut s = s.borrow_mut();
        match (live, s.as_ref()) {
            (None, _) => {
                *s = None;
                None
            }
            (Some(l), Some(snap)) if snap.state == *l => Some(snap.clone()),
            (Some(l), prev) => {
                let snap = Rc::new(Snap::new(l, prev.map(|p| &**p)));
                *s = Some(snap.clone());
                Some(snap)
            }
        }
    })
}

/// The snapshot when a track with a title is loaded.
fn playing_snapshot(cx: &App) -> Option<Rc<Snap>> {
    snapshot(cx).filter(|s| !s.state.title.is_empty())
}

/// `[plugins.settings.media] lyrics`, read once per config change.
fn lyrics_enabled(cx: &App) -> bool {
    thread_local! {
        static CACHE: RefCell<Option<(Weak<mandara_config::ShellConfig>, bool)>> = const { RefCell::new(None) };
    }
    let cfg = crate::state::config(cx).read(cx).snapshot();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        match c.as_ref() {
            Some((seen, on)) if Weak::ptr_eq(seen, &Arc::downgrade(&cfg)) => *on,
            _ => {
                let on = cfg.plugins.setting(ID, "lyrics", true);
                *c = Some((Arc::downgrade(&cfg), on));
                on
            }
        }
    })
}

// ── Art theme ────────────────────────────────────────────────────────────

/// Colours of the panel derived from the artwork (or the shell palette when
/// there is none), already tuned for the current light / dark mode.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct ArtTheme {
    /// Vivid accents (artist text, scrubber, play button, visualizer).
    pub(crate) a: Color,
    pub(crate) b: Color,
    /// Coloured glow under the art and play button.
    pub(crate) glow: Color,
    /// Surface tint gradient (from the dominant colour).
    bg_top: Color,
    bg_bottom: Color,
}

impl ArtTheme {
    fn from_seeds(seeds: &[SeedColor], palette: &MandaraPalette) -> Self {
        let mini = MiniPalette::from_seeds(seeds, palette);
        // The surface takes the art's dominant colour; accents its most
        // chromatic one (MiniPalette's lead) and a hue-distinct partner.
        let dominant = seeds
            .iter()
            .max_by(|x, y| x.proportion.total_cmp(&y.proportion))
            .map(|s| s.color)
            .unwrap_or(palette.primary);
        let c = dominant.chroma();
        let stop = |(l, share, cap): (f32, f32, f32)| {
            dominant.with_lightness(l).with_chroma((c * share).min(cap))
        };
        let (bg_top, bg_bottom) = if palette.is_dark {
            (stop(BG_DARK_TOP), stop(BG_DARK_BOTTOM))
        } else {
            (stop(BG_LIGHT_TOP), stop(BG_LIGHT_BOTTOM))
        };
        ArtTheme {
            a: readable(mini.gradient_start, palette),
            b: readable(mini.gradient_end, palette),
            glow: mini
                .gradient_start
                .with_alpha(alpha(ART_GLOW_ALPHA, palette)),
            bg_top,
            bg_bottom,
        }
    }

    /// The theme for `state`'s artwork, recomputed only when the artwork
    /// clusters or the palette change (palette extraction is not free and
    /// every media view asks every frame).
    pub(crate) fn of(state: &MediaState, palette: &MandaraPalette) -> Self {
        Self::cached(&state.art_seeds, palette)
    }

    fn cached(seeds: &[SeedColor], palette: &MandaraPalette) -> Self {
        thread_local! {
            static CACHE: RefCell<Option<(Vec<SeedColor>, MandaraPalette, ArtTheme)>> = const { RefCell::new(None) };
        }
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if let Some((seen, p, theme)) = c.as_ref()
                && seen.as_slice() == seeds
                && p == palette
            {
                return *theme;
            }
            let theme = Self::from_seeds(seeds, palette);
            *c = Some((seeds.to_vec(), palette.clone(), theme));
            theme
        })
    }

    fn lerp(self, o: ArtTheme, t: f32) -> ArtTheme {
        ArtTheme {
            a: self.a.mix(o.a, t),
            b: self.b.mix(o.b, t),
            glow: self.glow.mix(o.glow, t),
            bg_top: self.bg_top.mix(o.bg_top, t),
            bg_bottom: self.bg_bottom.mix(o.bg_bottom, t),
        }
    }
}

// ── Art decoding & lifetime ──────────────────────────────────────────────

/// Album art decoded once: a square cover at the size it is drawn and,
/// optionally, the blurred backdrop colour field.
#[derive(Default)]
struct ArtImages {
    cover: Option<Arc<RenderImage>>,
    backdrop: Option<Arc<RenderImage>>,
}

/// Decodes `path` once (off the UI thread) into a `cover_px`² cover
/// (centre-cropped like `ObjectFit::Cover`) and, when `blur`, the backdrop.
fn decode_art(path: &Path, cover_px: u32, blur: bool) -> ArtImages {
    let cover_header = (cover_px > 0).then(PreparedImage::new);
    let backdrop_header = blur.then(PreparedImage::new);
    // A large JPEG cover is decoded at the smallest scale that still has
    // the pixels for both.
    let _room = mandara_media::picture::Room::for_picture(path);
    let edge = cover_px.max(BACKDROP_PX);
    let decoded = match mandara_media::picture::reduced(path, |(w, h)| w.min(h) >= edge) {
        Ok(Some(small)) => small,
        _ => match mandara_theme::material::open_image(path) {
            Ok(whole) => whole,
            Err(_) => return ArtImages::default(),
        },
    };
    let cover = (cover_px > 0).then(|| {
        mandara_services::fit::fill(&decoded, cover_px, cover_px, FilterType::Triangle)
            .into_rgba8()
    });
    let small = blur.then(|| decoded.thumbnail(BACKDROP_PX, BACKDROP_PX).into_rgba8());
    drop(decoded);
    let cover = cover_header
        .zip(cover)
        .map(|(header, pixels)| header.finish(pixels));
    let backdrop = backdrop_header
        .zip(small)
        .map(|(header, small)| header.finish(image::imageops::blur(&small, BACKDROP_BLUR_SIGMA)));
    ArtImages { cover, backdrop }
}

/// Device pixels for a `logical` px image in `window`.
fn device_px(logical: f32, window: &Window) -> u32 {
    (logical * window.scale_factor()).ceil().max(1.0) as u32
}

/// Frees images from the window's sprite atlas (dropping the `Arc` alone
/// would leave them on the GPU).
fn drop_images(window: &mut Window, images: impl IntoIterator<Item = Arc<RenderImage>>) {
    for image in images {
        let _ = window.drop_image(image);
    }
}

/// Frees a view's panel-only state once it is off screen and hasn't
/// rendered for [`RELEASE_AFTER`] (the panel or the sidebar closed). A single
/// watchdog per view runs only while the view is on screen, and ends with a
/// view that was replaced.
#[derive(Default)]
struct IdleRelease {
    last: Cell<Option<Instant>>,
    window: Cell<Option<AnyWindowHandle>>,
    armed: Cell<bool>,
}

impl IdleRelease {
    fn touch(
        this: &Rc<Self>,
        showing: &Showing,
        window: &Window,
        cx: &mut App,
        release: impl FnOnce(&mut Window) + 'static,
    ) {
        this.last.set(Some(Instant::now()));
        this.window.set(Some(window.window_handle()));
        if this.armed.replace(true) {
            return;
        }
        let (this, showing) = (this.clone(), showing.clone());
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(RELEASE_CHECK).await;
                // Only the watchdog still holds it: the view is gone.
                if Rc::strong_count(&this) == 1 {
                    break;
                }
                if this.last.get().is_none_or(|t| t.elapsed() >= RELEASE_AFTER) && !cx.update(|cx| showing.now(cx)) {
                    break;
                }
            }
            this.armed.set(false);
            if let Some(handle) = this.window.take() {
                let _ = handle.update(cx, |_, window, _| {
                    release(window);
                    mandara_services::memory::request_trim();
                });
            }
        })
        .detach();
    }
}

/// Per-panel art state: the art-theme crossfade and the decoded cover +
/// blurred backdrop (current + fading-out previous).
struct Fx {
    from: Option<ArtTheme>,
    to: Option<ArtTheme>,
    since: Instant,
    jobs: jobs::Latest<ArtRequest>,
    cover: Option<Arc<RenderImage>>,
    backdrop: Option<Arc<RenderImage>>,
    previous: Option<Arc<RenderImage>>,
    backdrop_since: Instant,
}

impl Fx {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            from: None,
            to: None,
            since: now,
            jobs: jobs::Latest::default(),
            cover: None,
            backdrop: None,
            previous: None,
            backdrop_since: now,
        }
    }

    /// The displayed theme, easing toward `target`; `true` while animating.
    fn theme(&mut self, target: ArtTheme) -> (ArtTheme, bool) {
        let t = ease(self.since.elapsed().as_secs_f32() / FADE.as_secs_f32());
        let shown = match (self.from, self.to) {
            (Some(f), Some(to)) => f.lerp(to, t),
            _ => target,
        };
        if self.to != Some(target) {
            self.from = Some(if self.to.is_some() { shown } else { target });
            self.to = Some(target);
            self.since = Instant::now();
            return (shown, true);
        }
        (shown, t < 1.0)
    }

    /// Frees every decoded image (panel closed); the next open re-decodes.
    fn release(&mut self, window: &mut Window) {
        drop_images(
            window,
            [
                self.cover.take(),
                self.backdrop.take(),
                self.previous.take(),
            ]
            .into_iter()
            .flatten(),
        );
        self.jobs.clear();
        self.from = None;
        self.to = None;
    }
}

/// What [`backdrop`] hands the panel for this frame.
struct Backdrop {
    cover: Option<Arc<RenderImage>>,
    current: Option<Arc<RenderImage>>,
    current_t: f32,
    previous: Option<Arc<RenderImage>>,
    previous_t: f32,
    fading: bool,
}

/// Keeps the cover and blurred backdrop in step with `path`: new art is
/// decoded once in the background (the old cover stays until it lands)
/// and the backdrop crossfades.
fn backdrop(
    fx: &Rc<RefCell<Fx>>,
    path: Option<&Path>,
    window: &mut Window,
    cx: &mut App,
) -> Backdrop {
    {
        let mut f = fx.borrow_mut();
        // (Material shows no blurred cover.)
        if request_art(&mut f.jobs, path, device_px(ART, window), !crate::m3::on()) && path.is_none() {
            let gone = [f.previous.take(), f.cover.take()];
            drop_images(window, gone.into_iter().flatten());
            f.previous = f.backdrop.take();
            f.backdrop_since = Instant::now();
        }
    }
    start_art(fx, window.current_view(), window, cx);
    let mut f = fx.borrow_mut();
    let t = ease(f.backdrop_since.elapsed().as_secs_f32() / FADE.as_secs_f32());
    if t >= 1.0
        && let Some(old) = f.previous.take()
    {
        let _ = window.drop_image(old);
    }
    Backdrop {
        cover: f.cover.clone(),
        current: f.backdrop.clone(),
        current_t: t,
        previous: f.previous.clone(),
        previous_t: 1.0 - t,
        fading: t < 1.0,
    }
}

/// The physical draw size belongs to the request, so a scale change reloads the cover.
#[derive(Clone, PartialEq)]
struct ArtRequest {
    path: PathBuf,
    cover_px: u32,
    blur: bool,
}

fn request_art(
    jobs: &mut jobs::Latest<ArtRequest>,
    path: Option<&Path>,
    cover_px: u32,
    blur: bool,
) -> bool {
    let unchanged = match (jobs.wanted(), path) {
        (Some(old), Some(path)) => old.path == path && old.cover_px == cover_px && old.blur == blur,
        (None, None) => true,
        _ => false,
    };
    if unchanged {
        return false;
    }
    jobs.request(path.map(|path| ArtRequest {
        path: path.to_path_buf(),
        cover_px,
        blur,
    }));
    true
}

trait ArtTarget {
    fn jobs(&mut self) -> &mut jobs::Latest<ArtRequest>;
    fn receive(&mut self, images: ArtImages, window: &mut Window);
}

impl ArtTarget for Fx {
    fn jobs(&mut self) -> &mut jobs::Latest<ArtRequest> {
        &mut self.jobs
    }

    fn receive(&mut self, images: ArtImages, window: &mut Window) {
        let gone = [
            self.previous.take(),
            std::mem::replace(&mut self.cover, images.cover),
        ];
        drop_images(window, gone.into_iter().flatten());
        self.previous = self.backdrop.take();
        self.backdrop = images.backdrop;
        self.backdrop_since = Instant::now();
    }
}

/// A completed worker starts only the most recent request, without keeping its view alive.
fn start_art<T: ArtTarget + 'static>(
    target: &Rc<RefCell<T>>,
    view: gpui::EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(job) = target.borrow_mut().jobs().start() else {
        return;
    };
    let task = cx.background_executor().spawn(async move {
        let images = job.run(|request| decode_art(&request.path, request.cover_px, request.blur));
        if images.is_none() {
            mandara_services::memory::request_trim();
        }
        (job, images)
    });
    let handle = window.window_handle();
    let weak = Rc::downgrade(target);
    cx.spawn(async move |cx| {
        let (job, mut images) = task.await;
        let Some(target) = weak.upgrade() else {
            drop(images);
            mandara_services::memory::request_trim();
            return;
        };
        if !target.borrow_mut().jobs().finish(&job) {
            drop(images.take());
            mandara_services::memory::request_trim();
        }
        if handle
            .update(cx, |_, window, cx| {
                if let Some(images) = images {
                    target.borrow_mut().receive(images, window);
                    cx.notify(view);
                }
                start_art(&target, view, window, cx);
            })
            .is_err()
        {
            target.borrow_mut().jobs().clear();
            mandara_services::memory::request_trim();
        }
    })
    .detach();
}

/// A small decoded cover for the sidebar card (its own size and lifetime).
#[derive(Default)]
pub(crate) struct CoverSlot {
    jobs: jobs::Latest<ArtRequest>,
    image: Option<Arc<RenderImage>>,
}

impl ArtTarget for CoverSlot {
    fn jobs(&mut self) -> &mut jobs::Latest<ArtRequest> {
        &mut self.jobs
    }

    fn receive(&mut self, images: ArtImages, window: &mut Window) {
        drop_images(window, std::mem::replace(&mut self.image, images.cover));
    }
}

impl CoverSlot {
    pub(crate) fn get(
        this: &Rc<RefCell<Self>>,
        path: Option<&Path>,
        side: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        {
            let mut slot = this.borrow_mut();
            if request_art(&mut slot.jobs, path, device_px(side, window), false) && path.is_none() {
                drop_images(window, slot.image.take());
            }
        }
        start_art(this, window.current_view(), window, cx);
        this.borrow().image.clone()
    }

    pub(crate) fn release(&mut self, window: &mut Window) {
        drop_images(window, self.image.take());
        self.jobs.clear();
    }

    /// Whether a cover is decoded or on its way.
    pub(crate) fn holds(&self) -> bool {
        self.image.is_some() || self.jobs.wanted().is_some()
    }

    /// [`Self::release`] from outside a window update: the cover leaves
    /// every window's atlas.
    pub(crate) fn release_everywhere(&mut self, cx: &mut App) {
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
        self.jobs.clear();
    }
}

thread_local! {
    /// The sidebar cards' covers, so closing the sidebar frees them at once
    /// rather than when each card's idle watchdog next looks.
    static SIDE_COVERS: RefCell<Vec<std::rc::Weak<RefCell<CoverSlot>>>> = const { RefCell::new(Vec::new()) };
}

/// The sidebar closed: its cards' covers go now (their views are gone).
fn release_card(cx: &mut App) {
    let covers: Vec<Rc<RefCell<CoverSlot>>> = SIDE_COVERS.with(|c| {
        std::mem::take(&mut *c.borrow_mut())
            .into_iter()
            .filter_map(|w| w.upgrade())
            .collect()
    });
    for cover in covers {
        cover.borrow_mut().release_everywhere(cx);
    }
}

// ── Pieces ───────────────────────────────────────────────────────────────

/// The cover in a fixed `side` slot; a themed placeholder until (or
/// unless) a decoded cover is ready, so nothing moves when it lands.
pub(crate) fn art(
    cover: Option<Arc<RenderImage>>,
    side: f32,
    radius: f32,
    m: &ArtTheme,
) -> AnyElement {
    match cover {
        // The image itself carries the radius: the slot has no clipping
        // container of its own.
        Some(image) => img(ImageSource::Render(image))
            .size(px(side))
            .flex_none()
            .rounded(px(radius))
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => div()
            .size(px(side))
            .flex_none()
            .rounded(px(radius))
            .bg(oklab_gradient(
                ANGLE_DIAGONAL_DEG,
                m.a.with_alpha(ART_PLACEHOLDER_FILL.0),
                m.b.with_alpha(ART_PLACEHOLDER_FILL.1),
            ))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("music", side * ART_PLACEHOLDER_GLYPH, m.a))
            .into_any_element(),
    }
}

/// Small live level glyph for the header: low / mid / high band averages.
fn level_glyph(_: &External, bands: &[f32], color: Color) -> impl IntoElement {
    let n = bands.len();
    let level = |k: usize| -> f32 {
        let s = &bands[k * n / LEVEL_BANDS..(k + 1) * n / LEVEL_BANDS];
        if s.is_empty() {
            0.0
        } else {
            s.iter().sum::<f32>() / s.len() as f32
        }
    };
    div()
        .h(px(LEVEL_H_PX))
        .flex()
        .items_end()
        .gap(px(LEVEL_GAP_PX))
        .children((0..LEVEL_BANDS).map(move |k| {
            let v = level(k).clamp(0.0, 1.0).sqrt();
            div()
                .w(px(LEVEL_BAR_W_PX))
                .h(px(
                    (LEVEL_H_PX * (LEVEL_FLOOR + (1.0 - LEVEL_FLOOR) * v)).max(LEVEL_MIN_PX)
                ))
                .rounded_full()
                .bg(color.hsla())
        }))
}

fn head(
    snap: &Snap,
    level: Option<(&External, &[f32])>,
    m: &ArtTheme,
    palette: &MandaraPalette,
) -> impl IntoElement {
    let playing = snap.playing();
    let status = match snap.state.status {
        PlaybackStatus::Playing => t("Now playing"),
        PlaybackStatus::Paused => t("Paused"),
        PlaybackStatus::Stopped => t("Stopped"),
    };
    div()
        .h(px(HEAD_H))
        .row()
        .items_center()
        .gap(px(HEAD_ROW_GAP_PX))
        .child(
            div()
                .h(px(HEAD_H))
                .pad_start(px(PLAYER_PAD_L_PX))
                .pad_end(px(PLAYER_PAD_R_PX))
                .rounded_full()
                .bg(wash(PLAYER_WASH, palette).hsla())
                .row()
                .items_center()
                .gap(px(PLAYER_GAP_PX))
                .child(match &snap.app_icon {
                    Some(path) => img(crate::icon_raster::sized(path, PLAYER_ICON_PX))
                        .size(px(PLAYER_ICON_PX))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => div()
                        .size(px(PLAYER_ICON_PX))
                        .rounded_full()
                        .bg(m.a.with_alpha(PLAYER_GLYPH_BG_ALPHA).hsla())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("music", PLAYER_GLYPH_PX, m.a))
                        .into_any_element(),
                })
                .child(
                    div()
                        .text_size(px(text::label()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.on_surface_variant.hsla())
                        .child(snap.player.clone()),
                ),
        )
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(text::label()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if playing {
                    m.a.hsla()
                } else {
                    palette.on_surface_variant.hsla()
                })
                .child(status),
        )
        .when_some(level.filter(|_| playing), |el, (external, bands)| {
            el.child(level_glyph(external, bands, m.a))
        })
}

fn script_text(label: &Label, arabic_font: &SharedString) -> gpui::Div {
    let el = div().min_w(px(0.0)).child(label.text.clone());
    if label.arabic {
        el.font_family(arabic_font.clone()).truncate()
    } else {
        el
    }
}

fn info(
    snap: &Snap,
    cover: Option<Arc<RenderImage>>,
    m: &ArtTheme,
    palette: &MandaraPalette,
    arabic: &SharedString,
) -> impl IntoElement {
    let rtl_title = snap.title.arabic;
    let material = crate::m3::on();
    let radius = crate::style::radius(crate::m3::or(ART_RADIUS_PX, crate::m3::CORNER_XL));
    div()
        // As tall as the art box whatever the text: a long title, a missing
        // artist or album never changes the panel's layout.
        .h(px(ART))
        .row()
        .gap(px(INFO_ROW_GAP_PX))
        .items_center()
        // A tight glow that fades out well inside the panel padding.
        .child(
            div()
                .rounded(px(radius))
                .when(!material, |el| el.shadow(vec![glow(m.glow, ART_GLOW.0, ART_GLOW.1, ART_GLOW.2)]))
                .child(art(cover, ART, radius, m)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(INFO_TEXT_GAP_PX))
                .child(
                    script_text(&snap.title, arabic)
                        .text_size(px(crate::m3::or(TITLE_PX, TITLE_M3_PX)))
                        .line_height(px(if rtl_title {
                            TITLE_LINE_RTL_PX
                        } else {
                            TITLE_LINE_PX
                        }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(!rtl_title, |el| {
                            el.clamp_text(TITLE_MAX_LINES)
                        }),
                )
                .when(!snap.state.artist.is_empty(), |el| {
                    el.child(
                        script_text(&snap.artist, arabic)
                            .text_size(px(text::body()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(m.a.hsla())
                            .truncate(),
                    )
                })
                .when(!snap.state.album.is_empty(), |el| {
                    el.child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(ALBUM_GAP_PX))
                            .min_w(px(0.0))
                            .child(icon(
                                "disk",
                                ALBUM_ICON_PX,
                                palette.on_surface_variant.with_alpha(ALBUM_ICON_ALPHA),
                            ))
                            .child(
                                script_text(&snap.album, arabic)
                                    .text_size(px(text::body_s()))
                                    .text_color(palette.on_surface_variant.hsla())
                                    .truncate(),
                            ),
                    )
                }),
        )
}

/// The scrubber's elapsed / remaining labels, formatted only when the
/// displayed second changes.
#[derive(Default)]
struct ScrubLabels {
    elapsed: Cached<u64>,
    remaining: Cached<Option<u64>>,
}

/// The track position slider with its times: click or drag (it previews
/// while dragging; the seek is sent on release). Drawn from `sound` when
/// the slider is the visualizer.
fn scrubber(
    id: &'static str,
    state: &MediaState,
    m: &ArtTheme,
    palette: &MandaraPalette,
    labels: &RefCell<ScrubLabels>,
    compact: bool,
    sound: Option<Sound>,
) -> AnyElement {
    let visualizer = marked(Kind::Progress);
    let live = state.is_live();
    let key = gpui::ElementId::from(id);
    if live && !visualizer {
        // A drag from before the stream went live has nowhere to land.
        crate::slider_model::cancel(&key);
        // No progress, no times: a live stream only says it's live.
        return div()
            .w_full()
            .h_full()
            .min_h(px(crate::slider::progress_h(compact, false)))
            .flex()
            .items_center()
            .justify_center()
            .child(live_label(text::label(), palette))
            .into_any_element();
    }
    let now = Instant::now();
    let length = state.length;
    let seekable = state.can_seek && length.is_some();
    let track = state.track_key();
    let held = crate::slider_model::held_in(&key, track).filter(|_| seekable);
    let look = crate::slider::Progress {
        value: (!live).then(|| held.unwrap_or_else(|| state.progress(now))),
        known: length.is_some(),
        seekable,
        compact,
        colors: (m.a, m.b),
        visualizer,
        sound,
        sound_style: None,
        track,
    };
    let slider = crate::slider::progress(key, look, palette, move |t, _, cx| {
        // The player may have moved on since this frame was drawn.
        let same = snapshot(cx).is_some_and(|now| now.state.track_key() == track);
        if let Some(len) = length.filter(|_| same) {
            send(cx, MediaCommand::SeekTo(len.mul_f32(t)));
        }
    });
    let gap = if compact {
        SCRUB_LABEL_GAP_PX.0
    } else {
        SCRUB_LABEL_GAP_PX.1
    };
    let column = div().flex().flex_col().gap(px(gap)).child(slider);
    if live {
        // In the times' row, clear of the play button under its middle.
        return column
            .child(div().row().child(live_label(text::label(), palette)))
            .into_any_element();
    }
    let shown_pos = match (held, length) {
        (Some(t), Some(len)) => len.mul_f32(t),
        _ => state.position_now(now),
    };
    let (elapsed, remaining) = {
        let mut l = labels.borrow_mut();
        let elapsed = l.elapsed.get(shown_pos.as_secs(), |s| format_duration(*s));
        let remaining = l.remaining.get(
            length.map(|len| len.saturating_sub(shown_pos).as_secs()),
            |r| match r {
                Some(r) => format!("-{}", format_duration(*r)),
                None => UNKNOWN_TIME.into(),
            },
        );
        (elapsed, remaining)
    };
    column
        .child(
            div()
                .flex()
                .justify_between()
                .font_features(tabular_nums())
                .text_size(px(text::label()))
                .text_color(palette.on_surface_variant.hsla())
                .child(elapsed)
                .child(remaining),
        )
        .into_any_element()
}

/// "Live" with a coral dot, in place of a live stream's progress and times
/// (the media panel, the sidebar and the now-playing card).
pub(crate) fn live_label(size: f32, palette: &MandaraPalette) -> AnyElement {
    let dot = size * LIVE_DOT_EM;
    div()
        .row()
        .items_center()
        .gap(px(dot))
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.on_surface_variant.hsla())
        .child(
            div().flex_none().size(px(dot)).rounded_full().bg(readable(
                palette.urgent_coral,
                palette,
            )
            .hsla()),
        )
        .child(t("Live"))
        .into_any_element()
}

fn transport_button(
    id: &'static str,
    icon_name: &'static str,
    side: f32,
    enabled: bool,
    palette: &MandaraPalette,
    over_cover: bool,
    command: MediaCommand,
) -> impl IntoElement {
    let fg = if enabled {
        palette.on_surface
    } else {
        palette.on_surface.with_alpha(DISABLED_ALPHA)
    };
    use crate::components::buttons::{Ink, designed, icon_radius};
    use mandara_config::components::ButtonDesign;
    let hover = palette.on_surface.with_alpha(BUTTON_HOVER_ALPHA);
    // Disabled it shows no hover (a clear one in the designed shapes).
    let ink = Ink {
        bg: None,
        hover: if enabled {
            hover
        } else {
            hover.with_alpha(0.0)
        },
        outline: None,
    };
    let el = div().id(id).size(px(side)).flex_none();
    designed(el, id, side, true, ink, Some(palette), |el| {
        el.rounded_full()
            .when(enabled, |el| el.hover(move |s| s.bg(hover.hsla())))
    })
    .flex()
    .items_center()
    .justify_center()
    .when(enabled, |el| el.cursor_pointer())
    .when(enabled && crate::style::glass_controls(), |el| match crate::style::button_design() {
        // These bring their own edge, or have none.
        ButtonDesign::Glass | ButtonDesign::Cut | ButtonDesign::Leaf => el,
        design => el.relative().child(crate::components::glass::sheet().corners(px(icon_radius(design, side, 0.0))).bends(over_cover)),
    })
    .child(icon(icon_name, side * BUTTON_ICON_SCALE, fg))
    .on_click(move |_, _, cx| {
        if enabled {
            send(cx, command.clone());
        }
    })
}

/// Which transport row (their element ids must differ).
#[derive(Copy, Clone)]
pub(crate) enum Transport {
    Panel,
    Sidebar,
    /// The desktop now-playing card.
    Card,
}

pub(crate) fn transport(
    which: Transport,
    state: &MediaState,
    m: &ArtTheme,
    palette: &MandaraPalette,
    big: f32,
) -> gpui::Div {
    // Only the panel's lie on the cover, blurred behind it.
    let over_cover = matches!(which, Transport::Panel);
    let playing = state.status == PlaybackStatus::Playing;
    let mid = m.a.mix(m.b, 0.5);
    let fg = mid.best_on(
        Color::oklch(INK_LIGHT.0, INK_LIGHT.1, 0.0),
        Color::oklch(INK_DARK.0, INK_DARK.1, mid.hue()),
    );
    let (prev_id, play_id, next_id) = match which {
        Transport::Panel => ("media-prev", "media-play", "media-next"),
        Transport::Sidebar => ("media-prev-s", "media-play-s", "media-next-s"),
        Transport::Card => ("media-prev-c", "media-play-c", "media-next-c"),
    };
    if crate::m3::on() {
        let ink = m.a.best_on(Color::oklch(INK_LIGHT.0, INK_LIGHT.1, 0.0), Color::oklch(INK_DARK.0, INK_DARK.1, m.a.hue()));
        return material_transport((prev_id, play_id, next_id), state, (m.a, ink), palette, big);
    }
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(big * TRANSPORT_GAP_SCALE))
        .child(transport_button(
            prev_id,
            "previous",
            big * SIDE_BUTTON_SCALE,
            state.can_go_previous,
            palette,
            over_cover,
            MediaCommand::Previous,
        ))
        .child(
            div()
                .id(play_id)
                .size(px(big))
                .flex_none()
                .rounded_full()
                .map(|el| {
                    // As glass it lets the cover's colours through.
                    if over_cover && crate::style::glass_controls() {
                        el.relative().child(crate::components::glass::sheet().bends(true).tint(mid.with_alpha(PLAY_GLASS_ALPHA).hsla()))
                    } else {
                        el.relative().bg(oklab_gradient(ANGLE_DIAGONAL_DEG, m.a, m.b)).lit(px(big / 2.0))
                    }
                })
                .shadow(vec![glow(
                    m.glow,
                    big * PLAY_GLOW_BLUR_SCALE,
                    PLAY_GLOW_SPREAD_PX,
                    big * PLAY_GLOW_DY_SCALE,
                )])
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.opacity(PLAY_HOVER_OPACITY))
                .child(icon(
                    if playing { "pause" } else { "play" },
                    big * PLAY_ICON_SCALE,
                    fg,
                ))
                .on_click(|_, _, cx| send(cx, MediaCommand::PlayPause)),
        )
        .child(transport_button(
            next_id,
            "next",
            big * SIDE_BUTTON_SCALE,
            state.can_go_next,
            palette,
            over_cover,
            MediaCommand::Next,
        ))
}

/// Material's transport: one row of filled buttons, the middle one wide and
/// round until it plays, then squared. `accent` is the cover's colour and
/// what is read on it.
fn material_transport(ids: (&'static str, &'static str, &'static str), state: &MediaState, accent: (Color, Color), p: &MandaraPalette, big: f32) -> gpui::Div {
    let playing = state.status == PlaybackStatus::Playing;
    let corner = if playing { big * PLAY_CORNER_SHARE } else { big / 2.0 };
    let side = |id, glyph, enabled: bool, command: MediaCommand| {
        let bg = p.on_surface.with_alpha(SIDE_FILL_ALPHA);
        let hover = p.on_surface.with_alpha(SIDE_FILL_ALPHA + crate::m3::HOVER);
        div()
            .id(id)
            .w(px(big))
            .h(px(big))
            .flex_none()
            .rounded(px(big / 2.0))
            .bg(bg.hsla())
            .flex()
            .items_center()
            .justify_center()
            .child(icon(glyph, big * SIDE_ICON_SHARE, if enabled { p.on_surface } else { p.on_surface.with_alpha(DISABLED_ALPHA) }))
            .when(enabled, |el| el.cursor_pointer().hover(move |s| s.bg(hover.hsla())).on_click(move |_, _, cx| send(cx, command.clone())))
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(big * SIDE_GAP_SHARE))
        .child(side(ids.0, "previous", state.can_go_previous, MediaCommand::Previous))
        .child(
            div()
                .id(ids.1)
                .w(px(big * PLAY_W_SHARE))
                .h(px(big))
                .flex_none()
                .rounded(px(corner))
                .bg(accent.0.hsla())
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.opacity(PLAY_HOVER_OPACITY))
                .child(icon(if playing { "pause" } else { "play" }, big * SIDE_ICON_SHARE, accent.1))
                .on_click(|_, _, cx| send(cx, MediaCommand::PlayPause)),
        )
        .child(side(ids.2, "next", state.can_go_next, MediaCommand::Next))
}

fn empty(p: &PanelCx, palette: &MandaraPalette, idle_player: Option<&str>) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let rings = div()
        .relative()
        .size(px(EMPTY_RINGS_PX))
        .flex()
        .items_center()
        .justify_center()
        .children(
            EMPTY_RING_D_PX
                .into_iter()
                .zip(EMPTY_RING_ALPHA)
                .map(move |(d, a)| {
                    let inset = (EMPTY_RINGS_PX - d) / 2.0;
                    div()
                        .absolute()
                        .left(px(inset))
                        .top(px(inset))
                        .size(px(d))
                        .rounded_full()
                        .bg(accent.with_alpha(a).hsla())
                }),
        )
        .child(icon("music", EMPTY_ICON_PX, accent));
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(EMPTY_GAP_PX))
        .child(reveal(p, 0, rings))
        .child(reveal(
            p,
            1,
            div()
                .mt(px(EMPTY_TITLE_GAP_PX))
                .text_size(px(text::title()))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("Nothing playing")),
        ))
        .child(reveal(
            p,
            2,
            div()
                .text_size(px(text::body_s()))
                .text_color(palette.on_surface_variant.hsla())
                .child(match idle_player {
                    Some(name) => tf(
                        "{name} is idle — start something to see it here",
                        &[("name", &name)],
                    ),
                    None => t("Play music or video in any MPRIS player").to_string(),
                }),
        ))
        .into_any_element()
}

/// Sound without a player: there is no track, so no slider to draw it, and
/// this visualizer always shows.
fn active_audio(
    p: &PanelCx,
    palette: &MandaraPalette,
    visualizer: &External,
    bands: &[f32],
    cx: &App,
) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let accent_end = readable(palette.secondary, palette);
    div()
        .size_full()
        .p(px(PAD))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(HEAD_GAP))
        .child(reveal(
            p,
            0,
            div()
                .row()
                .items_center()
                .gap(px(HEAD_ROW_GAP_PX))
                .child(icon("volume-2", CHIP_ICON_PX, accent))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(EMPTY_GAP_PX))
                        .child(
                            div()
                                .text_size(px(text::title()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("Live audio")),
                        )
                        .child(
                            div()
                                .text_size(px(text::body_s()))
                                .text_color(palette.on_surface_variant.hsla())
                                .child(t("Visualizing sound from apps and games")),
                        ),
                ),
        ))
        .child(reveal(
            p,
            1,
            super::visualizer::media_visualizer(
                visualizer, bands, None, accent, accent_end, palette, VIZ_H, cx,
            ),
        ))
        .into_any_element()
}

/// A full-bleed layer cut to the panel's rounded silhouette.
fn layer(shape: PanelShape) -> gpui::Div {
    shape.clip(div().absolute().top_0().left_0().size_full())
}

/// `image` stretched over the whole panel, half a texel past its edges on
/// every side: there, smoothing would mix in whatever lies next to the
/// image in the texture atlas. The panel's own clip cuts the rest away.
fn texture(shape: PanelShape, image: Arc<RenderImage>, fit: ObjectFit, height: f32) -> gpui::Div {
    let texels = image.size(0);
    let past = half_texel((PANEL_W, height), (i32::from(texels.width), i32::from(texels.height)));
    let grown = |r: f32| if r > 0.0 { r + past } else { 0.0 };
    let shape = PanelShape {
        top: grown(shape.top),
        bottom: grown(shape.bottom),
    };
    div()
        .absolute()
        .inset(px(-past))
        .child(shape.clip(img(ImageSource::Render(image)).size_full().object_fit(fit)))
}

/// The mean colour along `image`'s top or bottom edge.
fn edge_color(image: &RenderImage, top: bool) -> Option<Color> {
    const PIXEL: usize = 4;
    let row = usize::try_from(i32::from(image.size(0).width)).ok()? * PIXEL;
    let bytes = image.as_bytes(0)?;
    let row = if top { bytes.get(..row)? } else { bytes.get(bytes.len().checked_sub(row)?..)? };
    let mut sum = [0_usize; PIXEL];
    for pixel in row.as_chunks::<PIXEL>().0 {
        for (sum, v) in sum.iter_mut().zip(pixel) {
            *sum += usize::from(*v);
        }
    }
    let [b, g, r, _] = sum.map(|s| (s / (row.len() / PIXEL).max(1)) as u8);
    Some(Color::from_rgba8(r, g, b, u8::MAX))
}

/// `layers` painted over each other, the first at the bottom, as one colour.
fn stacked(layers: impl Iterator<Item = Color>) -> Color {
    let ([r, g, b], a) = layers.fold(([0.0_f32; 3], 0.0_f32), |(under, covered), layer| {
        let c = layer.to_srgba();
        let over = |v: f32, u: f32| v * c.alpha + u * (1.0 - c.alpha);
        ([over(c.red, under[0]), over(c.green, under[1]), over(c.blue, under[2])], over(1.0, covered))
    });
    let channel = |v: f32| (v / a.max(f32::EPSILON) * f32::from(u8::MAX)).round() as u8;
    Color::from_rgba8(channel(r), channel(g), channel(b), u8::MAX).with_alpha(a)
}

/// Half a texel of an image of `texels` stretched over `area`, in whole
/// pixels.
fn half_texel(area: (f32, f32), texels: (i32, i32)) -> f32 {
    let side = |a: f32, t: i32| a / t.max(1) as f32;
    (side(area.0, texels.0).max(side(area.1, texels.1)) / 2.0).ceil()
}

/// What the panel is showing, as far as its size is concerned.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PanelState {
    /// No player, or one with nothing loaded.
    Empty,
    /// A track (whatever of its metadata, art or lyrics has arrived).
    Track,
}

/// The panel's height. It depends only on whether a track is shown, on
/// the lyrics setting (`Some(rows)` when lyrics are on) and on whether the
/// scrubber is the visualizer (`!visualizer` row) — never on the
/// track's metadata, its art, the playback status or the lyrics lookup —
/// so a track change, late metadata or a press on play / pause never
/// resizes the panel under the pointer.
fn panel_height(state: PanelState, lyrics_rows: Option<u32>, visualizer: bool) -> f32 {
    match state {
        PanelState::Empty => EMPTY_H,
        PanelState::Track => {
            let rows_h = if visualizer {
                PLAYING_H
            } else {
                PLAYING_SOUND_H
            };
            rows_h + lyrics_rows.map_or(0.0, |rows| LYRICS_GAP + lyrics_view::pane_height(rows))
        }
    }
}

/// Holds the last titled track over a brief title gap of the same player
/// ([`TITLE_GAP_HOLD`]).
#[derive(Default)]
struct TitleGap {
    last: Option<Rc<Snap>>,
    since: Option<Instant>,
}

impl TitleGap {
    /// The snapshot to draw (`None`: the empty state), and how long a held
    /// track stays up unless a title arrives first.
    fn resolve(
        &mut self,
        live: Option<Rc<Snap>>,
        now: Instant,
    ) -> (Option<Rc<Snap>>, Option<Duration>) {
        match live {
            Some(snap) if !snap.state.title.is_empty() => {
                self.last = Some(snap.clone());
                self.since = None;
                (Some(snap), None)
            }
            live => {
                let same_player = match (&live, &self.last) {
                    (Some(l), Some(last)) => l.state.bus_name == last.state.bus_name,
                    _ => false,
                };
                let since = *self.since.get_or_insert(now);
                let left = TITLE_GAP_HOLD.saturating_sub(now.saturating_duration_since(since));
                if same_player && !left.is_zero() {
                    return (self.last.clone(), Some(left));
                }
                self.last = None;
                (live.filter(|s| !s.state.title.is_empty()), None)
            }
        }
    }
}

/// How many rows of lyrics the panel shows; `None` with lyrics off.
fn lyrics_rows(cx: &App) -> Option<u32> {
    lyrics_enabled(cx).then(|| {
        let rows = crate::state::config(cx).read(cx).get().plugins.setting(
            ID,
            "lyrics_rows",
            f64::from(lyrics_view::DEFAULT_ROWS),
        );
        rows.round().clamp(0.0, f64::from(lyrics_view::MAX_ROWS)) as u32
    })
}

/// The height the panel opens at: the one its first frame will set.
fn opening_height(cx: &App) -> f32 {
    if snapshot(cx).is_some_and(|s| !s.state.title.is_empty()) {
        panel_height(PanelState::Track, lyrics_rows(cx), external([Kind::Progress]).is_some())
    } else {
        panel_height(PanelState::Empty, None, true)
    }
}

fn set_size(cell: &Cell<gpui::Size<gpui::Pixels>>, height: f32) {
    if (f32::from(cell.get().height) - height).abs() > SIZE_EPSILON_PX {
        cell.set(size(px(PANEL_W), px(height)));
    }
}

fn panel_view(
    p: PanelCx,
    size_cell: Rc<Cell<gpui::Size<gpui::Pixels>>>,
) -> impl Fn(&MandaraPalette, &mut Window, &mut App) -> AnyElement {
    let fx = Rc::new(RefCell::new(Fx::new()));
    let tap = Rc::new(RefCell::new(SpectrumTap::default()));
    let lyrics = LyricsPane::new();
    let labels = Rc::new(RefCell::new(ScrubLabels::default()));
    let keeper = Rc::new(IdleRelease::default());
    let gap = Rc::new(RefCell::new(TitleGap::default()));
    let showing = Showing::Panel(p.downgrade());
    move |palette, window, cx| {
        let visible = p.progress() > 0.0;
        if visible {
            let (fx, lyrics, labels, gap) =
                (fx.clone(), lyrics.clone(), labels.clone(), gap.clone());
            IdleRelease::touch(&keeper, &showing, window, cx, move |window| {
                fx.borrow_mut().release(window);
                lyrics.borrow_mut().release();
                *labels.borrow_mut() = ScrubLabels::default();
                *gap.borrow_mut() = TitleGap::default();
            });
        }
        let (snap, held) = gap.borrow_mut().resolve(snapshot(cx), Instant::now());
        if let Some(left) = held.filter(|_| visible) {
            redraw_in(left, window, cx);
        }
        let audio_active = crate::wallpaper::audio_playing(cx);
        p.set_ground(None);
        let Some(snap) = snap else {
            set_size(&size_cell, panel_height(PanelState::Empty, None, true));
            if audio_active {
                let bands = SpectrumTap::bands(&tap, visible, cx);
                if visible {
                    redraw_in(
                        if bands.is_some() {
                            LIVE_FRAME
                        } else {
                            PLAYING_FRAME
                        },
                        window,
                        cx,
                    );
                }
                return active_audio(
                    &p,
                    palette,
                    &External::WITHOUT_SLIDERS,
                    bands.as_ref().map_or(&[][..], |b| &b[..]),
                    cx,
                );
            }
            SpectrumTap::bands(&tap, false, cx);
            let idle = snapshot(cx);
            return empty(
                &p,
                palette,
                idle.as_ref().map(|s| s.state.identity.as_str()),
            );
        };
        let state = &snap.state;
        let playing = snap.playing();
        // Synced lyrics (`plugins.settings.media.lyrics`): fetched only
        // while the panel is open.
        let lyrics_rows = lyrics_rows(cx);
        let show_lyrics = lyrics_rows.is_some();
        if let Some(rows) = lyrics_rows {
            lyrics.borrow_mut().set_rows(rows);
            LyricsPane::sync(&lyrics, state, visible, window, cx);
        }
        // The scrubber is this panel's slider: as a visualizer itself, it
        // is the only one.
        let external = external([Kind::Progress]);
        let height = panel_height(PanelState::Track, lyrics_rows, external.is_some());
        set_size(&size_cell, height);
        let shape = PanelShape::of(cx);
        let (cfg_attached, attached, bottom_bar) = {
            let cfg = crate::state::config(cx).read(cx).get();
            (
                cfg.bar_layout().is_attached(),
                cfg.bar_layout().is_attached() && !crate::bar::vertical(cx),
                cfg.bar().position == mandara_config::BarPosition::Bottom,
            )
        };
        let surface = crate::shell::frame_color(palette);

        let (m, theme_moving) = fx.borrow_mut().theme(ArtTheme::of(state, palette));
        let fonts = crate::fonts::fonts(cx);
        let (lyrics_el, lyrics_move_in) = if show_lyrics {
            let (el, moves_in) = lyrics.borrow_mut().element(
                state,
                (m.a, m.b),
                palette,
                &fonts.ui,
                &fonts.arabic,
                PANEL_W - PAD * 2.0,
                window.scale_factor(),
            );
            (Some(el), moves_in)
        } else {
            (None, None)
        };
        let art = backdrop(&fx, state.art_path.as_deref(), window, cx);
        let bands = SpectrumTap::bands(
            &tap,
            external.is_some() && visible && (playing || audio_active),
            cx,
        );
        let sound = output_sound(Kind::Progress, visible, playing, window, cx);
        if visible {
            let frame = if bands.is_some()
                || theme_moving
                || art.fading
                || crate::slider_model::dragging(&PANEL_SCRUBBER.into())
            {
                Some(LIVE_FRAME)
            } else if playing {
                // Waiting for sound (or no capture): poll gently, tick time.
                Some(PLAYING_FRAME)
            } else {
                None
            };
            if let Some(frame) = frame.into_iter().chain(lyrics_move_in).min() {
                redraw_in(frame.max(LIVE_FRAME), window, cx);
            }
        }

        // On glass the art only colours what shows through.
        let glass = crate::style::glass_panels();
        let share = if glass { GLASS_SHARE } else { 1.0 };
        let art_alpha = alpha(BACKDROP_ALPHA, palette) * p.progress() * share;
        let backdrop_layer = |image: Arc<RenderImage>, a: f32| {
            layer(shape)
                .opacity(a)
                .child(texture(shape, image, ObjectFit::Cover, height))
        };
        // Attached panels blend into the bar: fade the tint in from the
        // frame colour along the bar-side edge so there is no seam.
        let seam = (attached && !glass).then(|| {
            let angle = if bottom_bar {
                ANGLE_UP_DEG
            } else {
                ANGLE_DOWN_DEG
            };
            layer(shape).bg(linear_gradient(
                angle,
                linear_color_stop(surface.hsla(), 0.0),
                linear_color_stop(surface.with_alpha(0.0).hsla(), SEAM_STOP),
            ))
        });
        let edge = |top: bool| {
            let tint = if top || crate::m3::on() { m.bg_top } else { m.bg_bottom };
            if crate::m3::on() {
                return tint.hsla();
            }
            let image = |image: &Option<Arc<RenderImage>>, t: f32| image.as_ref().and_then(|i| edge_color(i, top)).map(|c| c.with_alpha(art_alpha * t));
            let settle = (!top).then(|| m.bg_bottom.with_alpha(SETTLE_ALPHA * share));
            stacked([Some(tint.with_alpha(share)), image(&art.previous, art.previous_t), image(&art.current, art.current_t), settle].into_iter().flatten()).hsla()
        };
        // (Inside an edge of the panel's own surface the buttons' tab is of
        // that surface.)
        let flush = crate::state::config(cx).read(cx).get().panel_padding(cfg_attached) <= 0.0;
        p.set_ground(flush.then(|| [edge(true), edge(false)]));
        let ring_art = art.cover.clone().map(ImageSource::Render);
        // Material: one flat surface of the cover's colour.
        let flat = crate::m3::on();
        let body = shape.clip(div().size_full().relative().overflow_hidden());
        let body = if flat {
            body.child(layer(shape).bg(m.bg_top.hsla()))
        } else {
            body
            // 1 · art-tinted surface gradient
            .child(layer(shape).bg(oklab_gradient(ANGLE_DOWN_DEG, m.bg_top.with_alpha(share), m.bg_bottom.with_alpha(share))))
            // 2 · blurred artwork colour field (crossfading between tracks)
            .when_some(
                art.previous.filter(|_| art.previous_t > 0.0),
                |el, image| el.child(backdrop_layer(image, art_alpha * art.previous_t)),
            )
            .when_some(art.current, |el, image| {
                el.child(backdrop_layer(image, art_alpha * art.current_t))
            })
            // 3 · settle the colour field toward the tint at the bottom
            .child(layer(shape).bg(oklab_gradient(
                ANGLE_DOWN_DEG,
                m.bg_bottom.with_alpha(0.0),
                m.bg_bottom.with_alpha(SETTLE_ALPHA * share),
            )))
            .when_some(seam, |el, s| el.child(s))
            // 4 · anti-banding grain
            .when(!glass, |el| el.child(texture(
                shape,
                mandara_core::material::grain_image(),
                ObjectFit::Fill,
                height,
            )))
        };
        body.child(
                div()
                    .size_full()
                    .relative()
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .child(reveal(
                        &p,
                        0,
                        head(
                            &snap,
                            external.as_ref().zip(bands.as_ref().map(|b| &b[..])),
                            &m,
                            palette,
                        ),
                    ))
                    .child(div().h(px(HEAD_GAP)))
                    .child(reveal(
                        &p,
                        1,
                        info(&snap, art.cover, &m, palette, &fonts.arabic),
                    ))
                    .when_some(lyrics_el, |el, lyr| {
                        el.child(div().h(px(LYRICS_GAP))).child(reveal(&p, 2, lyr))
                    })
                    .child(div().h(px(INFO_GAP)))
                    .when_some(external.as_ref(), |el, external| {
                        el.child(reveal(
                            &p,
                            2,
                            super::visualizer::media_visualizer(
                                external,
                                bands.as_ref().map_or(&[][..], |b| &b[..]),
                                ring_art,
                                m.a,
                                m.b,
                                palette,
                                VIZ_H,
                                cx,
                            ),
                        ))
                        .child(div().h(px(VIZ_GAP)))
                    })
                    .child(reveal(
                        &p,
                        3,
                        div()
                            .h(px(if external.is_some() {
                                SCRUB_H
                            } else {
                                SOUND_SCRUB_H
                            }))
                            .child(scrubber(
                                PANEL_SCRUBBER,
                                state,
                                &m,
                                palette,
                                &labels,
                                false,
                                sound,
                            )),
                    ))
                    .child(div().h(px(SCRUB_GAP)))
                    .child(reveal(
                        &p,
                        4,
                        div()
                            .h(px(TRANSPORT_H))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(transport(
                                Transport::Panel,
                                state,
                                &m,
                                palette,
                                PLAY_PANEL_PX,
                            )),
                    )),
            )
            .into_any_element()
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(
            ID,
            tk("Media"),
            tk("MPRIS now playing and controls"),
            Some(Zone::Center),
        ),
        |window, cx, panel_cx| {
            let bar = domain_view(
                Domains::MEDIA,
                None,
                |palette, _, cx| {
                    let Some(snap) = playing_snapshot(cx) else {
                        return div().into_any_element();
                    };
                    let playing = snap.playing();
                    // `[plugins.settings.media]`: the track beside the icon, and
                    // whether a paused player keeps its bar item.
                    let (title, keep_paused) = {
                        let settings = &crate::state::config(cx).read(cx).get().plugins;
                        (
                            settings.setting(ID, "bar_title", true),
                            !settings.setting(ID, "hide_when_paused", false),
                        )
                    };
                    if !playing && !keep_paused {
                        return div().into_any_element();
                    }
                    let m = ArtTheme::of(&snap.state, palette);
                    div()
                        .flex()
                        .items_center()
                        .gap(px(CHIP_GAP_PX))
                        .child(icon(
                            if playing { "music" } else { "pause" },
                            crate::style::bar_icon(CHIP_ICON_PX),
                            if playing {
                                m.a
                            } else {
                                palette.on_surface_variant
                            },
                        ))
                        .when(title, |el| {
                            el.child(
                                div()
                                    .max_w(px(CHIP_TITLE_MAX_W_PX))
                                    .truncate()
                                    .text_color(palette.on_surface_variant.hsla())
                                    .child(snap.chip_title.clone()),
                            )
                        })
                        .into_any_element()
                },
                window,
                cx,
            );
            let size_cell = Rc::new(Cell::new(size(px(PANEL_W), px(opening_height(cx)))));
            let opening = size_cell.clone();
            let panel = domain_view_observing(
                Domains::MEDIA.union(Domains::AUDIO),
                None,
                move |cx| on_panel_open(ID, cx, move |cx| set_size(&opening, opening_height(cx))),
                panel_view(panel_cx.clone(), size_cell.clone()),
                window,
                cx,
            );
            let side_labels = Rc::new(RefCell::new(ScrubLabels::default()));
            let side_cover = Rc::new(RefCell::new(CoverSlot::default()));
            SIDE_COVERS.with(|c| {
                let mut c = c.borrow_mut();
                c.retain(|w| w.strong_count() > 0);
                c.push(Rc::downgrade(&side_cover));
            });
            let side_keeper = Rc::new(IdleRelease::default());
            let side_showing = Showing::Card(panel_cx.monitor().into());
            let sidebar = domain_view_observing(
                Domains::MEDIA,
                None,
                |cx| follow_output(Kind::Progress, cx),
                move |palette, window, cx| {
                    let Some(snap) = playing_snapshot(cx) else {
                        return div().into_any_element();
                    };
                    let state = &snap.state;
                    {
                        let (cover, labels) = (side_cover.clone(), side_labels.clone());
                        IdleRelease::touch(&side_keeper, &side_showing, window, cx, move |window| {
                            cover.borrow_mut().release(window);
                            *labels.borrow_mut() = ScrubLabels::default();
                        });
                    }
                    // Only the scrubber and times move: tick while playing
                    // (a live stream shows neither).
                    if snap.playing() && !state.is_live() {
                        redraw_in(SIDEBAR_TICK, window, cx);
                    }
                    let sound = output_sound(
                        Kind::Progress,
                        true,
                        snap.playing(),
                        window,
                        cx,
                    );
                    let m = ArtTheme::of(state, palette);
                    let cover = CoverSlot::get(
                        &side_cover,
                        state.art_path.as_deref(),
                        SIDE_ART_PX,
                        window,
                        cx,
                    );
                    let arabic = crate::fonts::fonts(cx).arabic;
                    card(palette)
                        .bg(if crate::m3::on() {
                            palette.surface_container.tinted(m.bg_top, SIDE_TINT.0).hsla().into()
                        } else {
                            oklab_gradient(
                                ANGLE_DOWN_DEG,
                                palette.surface_container.tinted(m.bg_top, SIDE_TINT.0),
                                palette.surface_container.tinted(m.bg_bottom, SIDE_TINT.1),
                            )
                        })
                        .flex()
                        .flex_col()
                        .gap(px(tokens::MD))
                        .child(
                            div()
                                .row()
                                .gap(px(tokens::MD))
                                .items_center()
                                .child(art(
                                    cover,
                                    SIDE_ART_PX,
                                    crate::style::radius(SIDE_ART_RADIUS_PX),
                                    &m,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex()
                                        .flex_col()
                                        .child(
                                            script_text(&snap.title, &arabic)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .truncate(),
                                        )
                                        .child(
                                            script_text(&snap.artist, &arabic)
                                                .text_size(px(text::label()))
                                                .text_color(m.a.hsla())
                                                .truncate(),
                                        ),
                                ),
                        )
                        .child(scrubber(
                            SIDEBAR_SCRUBBER,
                            state,
                            &m,
                            palette,
                            &side_labels,
                            true,
                            sound,
                        ))
                        .child(transport(
                            Transport::Sidebar,
                            state,
                            &m,
                            palette,
                            PLAY_SIDEBAR_PX,
                        ))
                        .into_any_element()
                },
                window,
                cx,
            );
            PluginInstance {
                bar: Some(bar),
                panel: Some(PanelSpec {
                    view: panel,
                    size: size_cell,
                }),
                sidebar: Some(sidebar),
                on_click: None,
                on_secondary_click: Some(Rc::new(|_, cx| send(cx, MediaCommand::PlayPause))),
            }
        },
    );
    // The card's cover is decoded for it alone: freed when the sidebar closes.
    r.sidebar_card(ID, mandara_plugins::CardRelease::shared(release_card));

    for (path, summary, command) in [
        (
            "media play-pause",
            tk("Toggle playback"),
            MediaCommand::PlayPause,
        ),
        ("media next", tk("Next track"), MediaCommand::Next),
        (
            "media previous",
            tk("Previous track"),
            MediaCommand::Previous,
        ),
    ] {
        r.command(
            ID,
            CommandSpec::new(path, summary, move |_, cx| {
                send(cx, command.clone());
                Ok(json!("ok"))
            }),
        );
    }
    r.command(
        ID,
        CommandSpec::new_output(
            "media seek",
            tk("Seek to a position in seconds"),
            |a, cx| {
                let secs = a.number(0)?.max(0.0);
                let service = hub(cx).read(cx).media_service.clone().ok_or_else(|| t("Nothing playing").to_string())?;
                Ok(Output::Pending(service.request(MediaCommand::SeekTo(Duration::from_secs_f64(secs)))))
            },
        )
        .arg(ArgSpec::required(
            "seconds",
            ArgKind::Number,
            tk("absolute position"),
        ))
        .example("media seek 90"),
    );
    r.command(
        ID,
        CommandSpec::new("media status", tk("Now-playing information"), |_, cx| {
            Ok(match hub(cx).read(cx).media.clone() {
                None => json!(null),
                Some(m) => json!({
                    "player": m.identity,
                    "status": format!("{:?}", m.status).to_lowercase(),
                    "title": m.title,
                    "artist": m.artist,
                    "album": m.album,
                    "position": m.position_now(Instant::now()).as_secs_f64(),
                    "length": m.length.map(|l| l.as_secs_f64()),
                    "art": m.art_path,
                    // The player's own volume (0–1) when it lets you change it.
                    "volume": m.volume,
                }),
            })
        }),
    );
    r.command(
        ID,
        CommandSpec::new_output(
            "media volume set",
            tk("Set the media player's own volume in percent (0-100)"),
            |a, cx| {
                let percent = a.number(0)?.clamp(0.0, PLAYER_PERCENT);
                let h = hub(cx).read(cx);
                if h.media.as_ref().and_then(|m| m.volume).is_none() {
                    return Err(t("This player doesn't let you change its volume").into());
                }
                let service = h
                    .media_service
                    .clone()
                    .ok_or_else(|| t("Nothing playing").to_string())?;
                Ok(Output::Pending(service.request(MediaCommand::SetVolume(
                    percent / PLAYER_PERCENT,
                ))))
            },
        )
        .arg(ArgSpec::required("percent", ArgKind::Number, "0-100").range(0.0, PLAYER_PERCENT))
        .example("media volume set 40"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_theme::SeedColor;

    #[test]
    fn the_button_tab_gets_the_colour_of_the_panel_edge_beside_it() {
        // (Blue, green, red, as GPUI has them: a red top row, a blue bottom one.)
        let bgra = vec![0, 0, 255, 255, 0, 0, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255];
        let image = RenderImage::new([image::Frame::new(image::RgbaImage::from_raw(2, 2, bgra).unwrap())]);
        let (red, blue) = (Color::from_rgba8(255, 0, 0, 255), Color::from_rgba8(0, 0, 255, 255));
        assert_eq!(edge_color(&image, true).unwrap().to_srgba().red, red.to_srgba().red);
        assert_eq!(edge_color(&image, false).unwrap().to_srgba().blue, blue.to_srgba().blue);
        // Over each other: what is opaque hides what is under it, a veil mixes.
        let over = stacked([red, blue].into_iter()).to_srgba();
        assert!(over.red < 0.01 && over.blue > 0.99 && over.alpha > 0.99, "{over:?}");
        let mixed = stacked([red, blue.with_alpha(0.5)].into_iter()).to_srgba();
        assert!((mixed.red - 0.5).abs() < 0.02 && (mixed.blue - 0.5).abs() < 0.02, "{mixed:?}");
        let veil = stacked([red.with_alpha(0.5)].into_iter()).to_srgba();
        assert!(veil.red > 0.98 && (veil.alpha - 0.5).abs() < 0.01, "{veil:?}");
    }

    #[test]
    fn blurred_backdrop_is_small_bgra() {
        let dir = std::env::temp_dir().join(format!("mandara-media-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("art.png");
        image::RgbaImage::from_fn(200, 200, |x, _| {
            image::Rgba([if x < 100 { 255 } else { 0 }, 0, 40, 255])
        })
        .save(&path)
        .unwrap();
        let art = decode_art(&path, 64, true);
        let img = art.backdrop.expect("decodes");
        let bytes = img.as_bytes(0).unwrap();
        // Top-left pixel was pure red (RGBA) → stored as BGRA: blue byte last.
        assert_eq!(bytes.len(), (BACKDROP_PX * BACKDROP_PX * 4) as usize);
        assert!(bytes[2] > 150 && bytes[0] < 100, "{:?}", &bytes[..4]);
        let cover = art.cover.expect("cover decoded at the drawn size");
        assert_eq!(cover.as_bytes(0).unwrap().len(), 64 * 64 * 4);
        let missing = decode_art(&dir.join("missing.png"), 64, true);
        assert!(missing.cover.is_none() && missing.backdrop.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Moving decode buffers preserves channels, transparency and filtering for PNG variants.
    #[test]
    fn consumed_album_art_matches_the_previous_cover_and_blur_pixels() {
        let directory = tempfile::tempdir().unwrap();
        let rgba = image::RgbaImage::from_fn(9, 5, |x, y| {
            image::Rgba([(x * 23) as u8, (y * 47) as u8, 71, ((x + y) * 17) as u8])
        });
        let source = image::DynamicImage::ImageRgba8(rgba);
        let variants = [
            source.clone(),
            image::DynamicImage::ImageRgb8(source.to_rgb8()),
            image::DynamicImage::ImageLuma8(source.to_luma8()),
            image::DynamicImage::ImageLumaA8(source.to_luma_alpha8()),
        ];
        let bgra = |image: &image::RgbaImage| {
            image
                .pixels()
                .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
                .collect::<Vec<_>>()
        };
        for (index, variant) in variants.iter().enumerate() {
            let path = directory.path().join(format!("art-{index}.png"));
            variant.save(&path).unwrap();
            let decoded = mandara_theme::material::open_image(&path).unwrap();
            for (side, blur) in [(0, false), (4, false), (0, true), (4, true)] {
                let actual = decode_art(&path, side, blur);
                if side > 0 {
                    let expected = decoded
                        .resize_to_fill(side, side, FilterType::Triangle)
                        .to_rgba8();
                    assert_eq!(actual.cover.unwrap().as_bytes(0).unwrap(), bgra(&expected));
                } else {
                    assert!(actual.cover.is_none());
                }
                if blur {
                    let small = decoded.thumbnail(BACKDROP_PX, BACKDROP_PX).to_rgba8();
                    let expected = image::imageops::blur(&small, BACKDROP_BLUR_SIGMA);
                    assert_eq!(
                        actual.backdrop.unwrap().as_bytes(0).unwrap(),
                        bgra(&expected)
                    );
                } else {
                    assert!(actual.backdrop.is_none());
                }
            }
        }
        let rgba = source.into_rgba8();
        let pointer = rgba.as_ptr();
        let rendered = PreparedImage::new().finish(rgba);
        assert_eq!(
            rendered.as_bytes(0).unwrap().as_ptr(),
            pointer,
            "BGRA conversion keeps the owned allocation"
        );
    }

    #[test]
    fn art_requests_include_physical_size_and_backdrop_mode() {
        let mut jobs = jobs::Latest::default();
        let path = Path::new("art.png");
        assert!(request_art(&mut jobs, Some(path), 52, false));
        let first = jobs.start().unwrap();
        assert!(!request_art(&mut jobs, Some(path), 52, false));
        assert!(request_art(&mut jobs, Some(path), 104, false));
        assert!(!jobs.finish(&first));
        let scaled = jobs.start().unwrap();
        assert_eq!(scaled.run(|request| request.cover_px), Some(104));
        assert!(request_art(&mut jobs, Some(path), 104, true));
        assert!(!jobs.finish(&scaled));
        assert!(request_art(&mut jobs, None, 104, true));
        assert!(jobs.start().is_none());
    }

    #[test]
    fn detects_arabic_script() {
        assert!(is_arabic("أبا هندٍ فلا تعجل علينا"));
        assert!(is_arabic("Live: ذات المجد"));
        assert!(!is_arabic("Sea Breeze (Extended Mix)"));
    }

    #[test]
    fn art_theme_follows_the_artwork() {
        let dark = mandara_theme::catalog::find(mandara_theme::DEFAULT_THEME)
            .unwrap()
            .palette(true);
        let seed = |hex: &str, proportion: f32| {
            let color = Color::hex(hex);
            SeedColor {
                color,
                proportion,
                hue: color.hue(),
                chroma: color.chroma() * 300.0,
                tone: color.lightness() * 100.0,
            }
        };
        // A mostly red cover with a teal detail.
        let t = ArtTheme::from_seeds(&[seed("#c0392b", 0.7), seed("#1abc9c", 0.3)], &dark);
        let red = Color::hex("#c0392b").hue();
        assert!(
            mandara_theme::color::shortest_hue_delta(t.bg_top.hue(), red).abs() < 20.0,
            "surface follows the dominant hue"
        );
        assert!(
            t.bg_top.lightness() < 0.35,
            "dark mode keeps a deep surface"
        );
        // No art → the theme's own accent.
        let none = ArtTheme::from_seeds(&[], &dark);
        assert!(
            mandara_theme::color::shortest_hue_delta(none.bg_top.hue(), dark.primary.hue()).abs()
                < 1.0
        );
        // Crossfade endpoints.
        assert_eq!(t.lerp(none, 0.0), t);
        assert!(t.lerp(none, 1.0).bg_top.lightness() - none.bg_top.lightness() < 1e-4);
    }

    #[test]
    fn theme_tween_eases_between_tracks() {
        let p = mandara_theme::catalog::find(mandara_theme::DEFAULT_THEME)
            .unwrap()
            .palette(true);
        let a = ArtTheme::from_seeds(&[], &p);
        let b = ArtTheme {
            bg_top: Color::hex("#402020"),
            ..a
        };
        let mut fx = Fx::new();
        assert_eq!(fx.theme(a).0, a);
        let (shown, moving) = fx.theme(b);
        assert!(moving);
        assert_eq!(shown, a, "a new target starts from what is on screen");
    }

    #[test]
    fn art_theme_is_cached_per_artwork_and_palette() {
        let p = mandara_theme::catalog::find(mandara_theme::DEFAULT_THEME)
            .unwrap()
            .palette(true);
        assert_eq!(ArtTheme::cached(&[], &p), ArtTheme::from_seeds(&[], &p));
        let light = mandara_theme::catalog::find(mandara_theme::DEFAULT_THEME)
            .unwrap()
            .palette(false);
        assert_eq!(
            ArtTheme::cached(&[], &light),
            ArtTheme::from_seeds(&[], &light),
            "a palette change recomputes"
        );
    }

    #[test]
    fn textures_reach_half_a_texel_past_the_panel() {
        // The grain is finer than the blurred cover, and a wide cover's
        // texels are as large as its short side makes them.
        assert_eq!(half_texel((420.0, 512.0), (256, 256)), 1.0);
        assert_eq!(half_texel((420.0, 512.0), (56, 56)), 5.0);
        assert_eq!(half_texel((420.0, 512.0), (56, 32)), 8.0);
        assert_eq!(half_texel((420.0, 512.0), (0, 0)), 256.0, "never divides by zero");
    }

    #[test]
    fn panel_heights_fit_content() {
        const { assert!(PLAYING_H > EMPTY_H) };
        const { assert!(PLAYING_H < 420.0) };
        // The rows a playing panel stacks, all fixed: it can't be taller
        // than this sum, nor shorter.
        assert_eq!(panel_height(PanelState::Track, None, true), PLAYING_H);
        // The scrubber as the visualizer gives the row above it back.
        assert_eq!(
            panel_height(PanelState::Track, None, true)
                - panel_height(PanelState::Track, None, false),
            VIZ_H + VIZ_GAP - (SOUND_SCRUB_H - SCRUB_H)
        );
        const { assert!(PLAYING_SOUND_H < PLAYING_H) };
        assert!(
            TITLE_MAX_LINES as f32 * TITLE_LINE_PX
                + text::body()
                + text::body_s()
                + 2.0 * INFO_TEXT_GAP_PX
                < ART,
            "the info text fits the art box"
        );
    }

    fn snap(bus: &str, title: &str) -> Rc<Snap> {
        let mut state = MediaState::default();
        (state.bus_name, state.identity, state.title) = (bus.into(), "Demo".into(), title.into());
        Rc::new(Snap {
            title: Label::new(&state.title),
            artist: Label::new(&state.artist),
            album: Label::new(&state.album),
            chip_title: SharedString::default(),
            player: SharedString::default(),
            app_icon: None,
            state,
        })
    }

    /// The panel's height through everything that happens around a track
    /// change: late metadata, art arriving, play / pause, a stop.
    #[test]
    fn panel_height_is_constant_across_track_states() {
        for rows in [
            None,
            Some(lyrics_view::DEFAULT_ROWS),
            Some(lyrics_view::MAX_ROWS),
        ] {
            let expected = panel_height(PanelState::Track, rows, true);
            let base = snap("org.mpris.MediaPlayer2.demo", "Short One");
            let mut states = vec![base.state.clone()];
            let mut s = base.state.clone();
            // Title first, the rest later (slow players).
            s.artist = "Nobody Known".into();
            states.push(s.clone());
            s.album = "An Album With A Title Long Enough To Need Truncating Twice Over".into();
            s.length = Some(Duration::from_secs(187));
            states.push(s.clone());
            s.art_path = Some(PathBuf::from("/nonexistent/art.png"));
            states.push(s.clone());
            s.title = "A Title So Long It Wraps Onto A Second Line And Then Some More Words Past The Clamp".into();
            states.push(s.clone());
            s.title = "أبا هندٍ فلا تعجل علينا".into();
            states.push(s.clone());
            for status in [
                PlaybackStatus::Playing,
                PlaybackStatus::Paused,
                PlaybackStatus::Stopped,
            ] {
                s.status = status;
                states.push(s.clone());
            }
            for st in &states {
                let shown = if st.title.is_empty() {
                    PanelState::Empty
                } else {
                    PanelState::Track
                };
                assert_eq!(
                    panel_height(shown, rows, true),
                    expected,
                    "{:?} / {:?}",
                    st.title,
                    st.status
                );
            }
        }
        assert!(
            panel_height(PanelState::Track, Some(lyrics_view::DEFAULT_ROWS), true)
                > panel_height(PanelState::Track, None, true)
        );
    }

    #[test]
    fn a_brief_title_gap_keeps_the_track_up() {
        let t0 = Instant::now();
        let mut gap = TitleGap::default();
        let a = snap("org.mpris.MediaPlayer2.demo", "Short One");
        assert!(
            gap.resolve(Some(a.clone()), t0)
                .0
                .is_some_and(|s| Rc::ptr_eq(&s, &a))
        );
        // The next track's metadata arrives without a title first.
        let untitled = snap("org.mpris.MediaPlayer2.demo", "");
        let (shown, left) = gap.resolve(Some(untitled.clone()), t0);
        assert!(
            shown.is_some_and(|s| Rc::ptr_eq(&s, &a)),
            "the last track stays up"
        );
        assert_eq!(left, Some(TITLE_GAP_HOLD));
        let b = snap("org.mpris.MediaPlayer2.demo", "Montaza Garden Walk");
        assert!(
            gap.resolve(Some(b.clone()), t0 + TITLE_GAP_HOLD / 2)
                .0
                .is_some_and(|s| Rc::ptr_eq(&s, &b))
        );
        // A gap that lasts is a real stop.
        gap.resolve(Some(untitled.clone()), t0);
        assert!(
            gap.resolve(Some(untitled.clone()), t0 + TITLE_GAP_HOLD)
                .0
                .is_none(),
            "after the hold: empty state"
        );
        // Another player, or none at all, shows the empty state at once.
        let mut gap = TitleGap::default();
        gap.resolve(Some(a.clone()), t0);
        assert!(
            gap.resolve(Some(snap("org.mpris.MediaPlayer2.other", "")), t0)
                .0
                .is_none()
        );
        let mut gap = TitleGap::default();
        gap.resolve(Some(a), t0);
        assert!(gap.resolve(None, t0).0.is_none(), "the player quit");
    }
}
