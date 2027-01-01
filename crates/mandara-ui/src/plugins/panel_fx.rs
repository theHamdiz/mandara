//! Shared visual vocabulary for the rich dashboard panels (media, prayer
//! times, resources, network, Bluetooth, clipboard, sound, notifications):
//! chromatic-glass cards, theme-aware accents, the panel silhouette for
//! clean rounded clipping, headers, switches, signal bars, thick sliders,
//! SDF bar sparklines, dotted progress rings, the live spectrum tap, a
//! coalesced per-view redraw timer that only runs while a panel is on
//! screen, and the design tokens every built-in plugin shares.

// AI agents: follow the rules for plugin code in docs/performance.md.

mod redraw;
pub use redraw::{BEAT, redraw_in, redraw_on_beat};
pub(crate) mod controls;
pub(super) mod visibility;

use crate::bidi::Bidi as _;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AsyncApp, Bounds, BoxShadow, Div, ElementId, EntityId, FontWeight,
    InteractiveElement as _, IntoElement as _, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled, Window, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui, glass_rim, oklab_gradient};
use mandara_i18n::tf;
use mandara_theme::{Color, MandaraPalette};
use smallvec::SmallVec;

use crate::fonts::tabular_nums;
use crate::icons::icon;
use crate::kit::text;
use crate::slider_visualizer::External;

// ── Design tokens shared by every built-in plugin ────────────────────────
//
// Spacing steps and text sizes live in `crate::kit::{tokens, text}`; these
// are the panel-specific ones. Alpha pairs are `(dark, light)` theme.

// The old names, until every panel uses the ones below.
pub const SECTION_H_PX: f32 = 18.0;
pub const HEADER_H: f32 = 38.0;
pub const HEADER_CHIP_PX: f32 = 36.0;
pub const PILL_H_PX: f32 = 28.0;
pub const CHIP_H_PX: f32 = 24.0;

/// Corner radius of a chromatic-glass card.
pub const CARD_RADIUS_PX: f32 = 18.0;
/// Smallest radius a card nested in a panel may get.
pub const MIN_INNER_RADIUS_PX: f32 = 8.0;
/// Height of a section label row.
pub fn section_h_px() -> f32 {
    if crate::m3::on() { 28.0 } else { 18.0 }
}
/// Height of [`header`].
pub fn header_h() -> f32 {
    if crate::m3::on() { 56.0 } else { 38.0 }
}
/// Side of the gradient icon chip in a panel [`header`].
pub fn header_chip_px() -> f32 {
    if crate::m3::on() { 44.0 } else { 36.0 }
}
/// Header icon chip corner radius as a fraction of its side.
const ICON_CHIP_RADIUS_FRAC: f32 = 0.34;
/// Header icon glyph size as a fraction of its chip.
const ICON_CHIP_GLYPH_FRAC: f32 = 0.53;
/// Header gap between the icon chip and the titles.
const HEADER_GAP_PX: f32 = 12.0;
/// Height of a value [`chip`].
pub fn chip_h_px() -> f32 {
    if crate::m3::on() { 32.0 } else { 24.0 }
}
const CHIP_PAD_X_PX: f32 = 9.0;
const CHIP_GAP_PX: f32 = 5.0;
/// Small glyphs inside chips, links and buttons.
pub const SMALL_ICON_PX: f32 = 12.0;
/// Height of a [`pill_button`].
pub fn pill_h_px() -> f32 {
    if crate::m3::on() { 32.0 } else { 28.0 }
}
const PILL_PAD_X_PX: f32 = 11.0;
pub(crate) const PILL_ICON_PX: f32 = 13.0;
/// Pill label size: half a step above the label size.
fn pill_text_px() -> f32 {
    text::label() + 0.5
}
/// Height of a text link / "show more" pill.
pub const LINK_H_PX: f32 = 20.0;
/// Horizontal padding of a text link pill.
pub const LINK_PAD_X_PX: f32 = 7.0;
/// Height of the edge fade on scrollable panel lists.
pub const LIST_FADE_PX: f32 = 28.0;

/// The card a list lies on, its corners `radius` and its padding `pad`. In
/// the designs that fill the rows themselves there is none, only its height.
pub fn list_card(palette: &MandaraPalette, radius: f32, pad: f32) -> Div {
    if crate::style::list_design() == crate::components::ListDesign::Classic {
        glass_card(palette).rounded(px(radius)).p(px(pad))
    } else {
        div().py(px(pad))
    }
}

/// [`scroll_list`] of rows, in the list design picked under Themes →
/// Components; the rows round themselves with
/// [`crate::components::lists::radius`].
pub fn rows_list<I>(id: impl Into<ElementId>, height: f32, gap: f32, rows: I, palette: &MandaraPalette) -> AnyElement
where
    I: IntoIterator<Item: gpui::IntoElement, IntoIter: ExactSizeIterator>,
{
    scroll_list(id, height, gap, crate::components::lists::items(palette, gap, rows))
}

/// A fixed-height vertical scrolling list of `children` spaced by `gap`,
/// fading scrolled edges smoothly to transparent.
pub fn scroll_list(
    id: impl Into<ElementId>,
    height: f32,
    gap: f32,
    children: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .h(px(height))
        .overflow_y_scroll()
        .scroll_fade(px(LIST_FADE_PX))
        .flex()
        .flex_col()
        .gap(px(gap))
        .children(children)
        .into_any_element()
}

/// Faint ink washes over the surface: `(dark, light)` alphas.
pub const WASH_FAINT: (f32, f32) = (0.035, 0.04);
pub const WASH_SOFT: (f32, f32) = (0.06, 0.05);
pub const WASH_TRACK: (f32, f32) = (0.08, 0.07);
pub const WASH_STRONG: (f32, f32) = (0.14, 0.12);
pub const WASH_IDLE_BAR: (f32, f32) = (0.16, 0.14);
/// Tinted fills behind tonal buttons and their hover: `(dark, light)`.
pub const TINT_FILL: (f32, f32) = (0.16, 0.12);
pub const TINT_HOVER: (f32, f32) = (0.26, 0.2);
/// Hover wash behind text links.
pub const LINK_HOVER_ALPHA: f32 = 0.1;

/// Picks the dark or light half of an alpha pair for `palette`.
pub fn alpha((dark, light): (f32, f32), palette: &MandaraPalette) -> f32 {
    if palette.is_dark { dark } else { light }
}

/// `on_surface` at the theme's alpha from `pair`.
pub fn wash(pair: (f32, f32), palette: &MandaraPalette) -> Color {
    palette.on_surface.with_alpha(alpha(pair, palette))
}

// ── Redraw scheduling ────────────────────────────────────────────────────

/// Added to "redraw when this expires" delays so the deadline has passed.
pub const EXPIRY_MARGIN: Duration = Duration::from_millis(20);

/// The views that display one plugin model. Async results (a finished
/// scan, a command's reply) notify exactly these views instead of
/// refreshing every window of the shell, which also bypasses GPUI's view
/// caches. Views register themselves from their render; dropped views (a
/// sidebar card is rebuilt each time the sidebar opens) are forgotten at
/// the next notification.
#[derive(Clone, Default)]
pub struct ViewSet(Rc<RefCell<SmallVec<[EntityId; 4]>>>);

/// More registered views than this means dropped ones piled up between
/// notifications: the oldest is forgotten (live views re-register when
/// they render).
const VIEWSET_CAP: usize = 32;

impl ViewSet {
    /// Registers the view being rendered (call from its render).
    pub fn track(&self, window: &Window) {
        let view = window.current_view();
        let mut views = self.0.borrow_mut();
        if !views.contains(&view) {
            if views.len() >= VIEWSET_CAP {
                views.remove(0);
            }
            views.push(view);
        }
    }

    /// Re-renders every registered view (hidden ones cost nothing),
    /// forgetting the ones that were dropped.
    pub fn notify(&self, cx: &mut App) {
        let views = {
            let mut views = self.0.borrow_mut();
            views.retain(|view| cx.entity_alive(*view));
            views.clone()
        };
        for view in views {
            cx.notify(view);
        }
    }

    /// Registered views (tests and diagnostics).
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }

    /// [`Self::notify`] from an async task.
    pub fn notify_async(&self, cx: &AsyncApp) {
        cx.update(|cx| self.notify(cx));
    }
}

// ── Live readouts ────────────────────────────────────────────────────────

/// Changes smaller than this (one displayed percent) are invisible in a
/// rounded percentage readout.
pub const PERCENT_STEP: f32 = 0.01;

/// Percent labels `0%..=100%`, formatted once per thread instead of every
/// frame.
pub fn percent_text(frac: f32) -> SharedString {
    const STEPS: usize = 101;
    thread_local! {
        static LABELS: Vec<SharedString> = (0..STEPS).map(|p| SharedString::from(format!("{p}%"))).collect();
    }
    let i = (frac.clamp(0.0, 1.0) / PERCENT_STEP).round() as usize;
    LABELS.with(|l| l[i.min(STEPS - 1)].clone())
}

const SECS_PER_MINUTE: i64 = 60;
const SECS_PER_HOUR: i64 = 60 * SECS_PER_MINUTE;
const SECS_PER_DAY: i64 = 24 * SECS_PER_HOUR;

/// A length of time (not an age): `45 sec`, `8 min`, `4 h 12 min`,
/// `3 d 2 h`, for "up {span}" / "created {span} ago". Its own i18n keys:
/// the compact `{n}m` / `{n}h` keys mean "N minutes / hours ago" in
/// several catalogs.
pub fn duration_short(secs: i64) -> String {
    let s = secs.max(0);
    if s < SECS_PER_MINUTE {
        tf("{n} sec", &[("n", &s)])
    } else if s < SECS_PER_HOUR {
        tf("{n} min", &[("n", &(s / SECS_PER_MINUTE))])
    } else if s < SECS_PER_DAY {
        tf(
            "{h} h {m} min",
            &[
                ("h", &(s / SECS_PER_HOUR)),
                ("m", &((s % SECS_PER_HOUR) / SECS_PER_MINUTE)),
            ],
        )
    } else {
        tf(
            "{d} d {h} h",
            &[
                ("d", &(s / SECS_PER_DAY)),
                ("h", &((s % SECS_PER_DAY) / SECS_PER_HOUR)),
            ],
        )
    }
}

/// A formatted label cached with the value it was formatted from, so a
/// readout re-formats only when its value changes (not on every frame).
#[derive(Clone, Debug, Default)]
pub struct Cached<K: PartialEq> {
    key: Option<K>,
    text: SharedString,
}

impl<K: PartialEq> Cached<K> {
    /// The label for `key`, formatting it with `format` only on change.
    pub fn get(&mut self, key: K, format: impl FnOnce(&K) -> String) -> SharedString {
        if self.key.as_ref() != Some(&key) {
            self.text = format(&key).into();
            self.key = Some(key);
        }
        self.text.clone()
    }
}

/// A displayed value easing toward live samples (bar chips, meters).
/// Moves smaller than `snap_below` jump straight to the sample — springing
/// a 2 % CPU wiggle drove half a second of full-window frames per sample —
/// and the spring rests as soon as it is within `settle` of its target, so
/// animation frames are requested only while the motion is visible.
pub struct Readout {
    spring: SpringValue<f32>,
    clock: FrameClock,
    snap_below: f32,
    settle: f32,
}

impl Readout {
    pub fn new(config: SpringConfig, snap_below: f32, settle: f32) -> Self {
        Self {
            spring: SpringValue::new(0.0, config),
            clock: FrameClock::new(),
            snap_below,
            settle,
        }
    }

    /// [`Readout::show`], or the sample itself at once while motion is
    /// reduced (no animation frames at all).
    pub fn show_reduced(&mut self, target: f32, reduced: bool, window: &Window) -> f32 {
        if reduced {
            self.spring.snap_to(target);
            self.clock.idle();
            return target;
        }
        self.show(target, window)
    }

    /// The value to draw this frame for the live sample `target`; requests
    /// the next frame while the spring is visibly moving.
    pub fn show(&mut self, target: f32, window: &Window) -> f32 {
        if target != self.spring.target() {
            if (target - self.spring.value()).abs() < self.snap_below {
                self.spring.snap_to(target);
            } else {
                self.spring.set_target(target);
            }
        }
        if !self.spring.is_animating() {
            self.clock.idle();
            return self.spring.value();
        }
        let dt = self.clock.tick(Instant::now());
        self.spring.step(dt);
        if (self.spring.value() - target).abs() < self.settle {
            self.spring.snap_to_target();
            self.clock.idle();
        } else {
            window.request_animation_frame();
        }
        self.spring.value()
    }
}

// ── Silhouette & surfaces ────────────────────────────────────────────────

/// The rounded silhouette of the panel content area. GPUI clips children to
/// a parent's *rectangle* only, so every full-bleed layer (backdrops,
/// gradients, grain) must carry these radii itself or its square corners
/// poke past the panel's curve.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PanelShape {
    /// Radius of the two corners facing away from the bar / toward it.
    pub top: f32,
    pub bottom: f32,
}

impl PanelShape {
    /// The silhouette of the panel being drawn (one opened from a side bar
    /// beside a top bar is free at both ends, see [`crate::bar::vertical`]).
    pub fn of(cx: &App) -> Self {
        Self::with_axis(
            crate::state::config(cx).read(cx).get(),
            crate::bar::vertical(cx),
        )
    }

    /// The silhouette for `cfg`: the panel radius (after the global
    /// roundness) less the panel's inner padding, so content corners stay
    /// concentric with the panel's own.
    pub fn for_config(cfg: &mandara_config::ShellConfig) -> Self {
        Self::with_axis(cfg, cfg.bar().position.is_vertical())
    }

    /// [`Self::for_config`] for a panel opened from a side bar (`vertical`)
    /// or a top / bottom one.
    fn with_axis(cfg: &mandara_config::ShellConfig, vertical: bool) -> Self {
        let bar = cfg.bar();
        let attached = cfg.bar_layout().is_attached();
        let r = crate::style::concentric(
            crate::style::panel_radius(bar),
            cfg.panel_padding(attached),
        );
        // (Beside a side bar the panel's top and bottom are both free.)
        if attached && !vertical {
            // Attached panels grow out of the bar: square on the bar side.
            if bar.position == mandara_config::BarPosition::Bottom {
                Self {
                    top: r,
                    bottom: 0.0,
                }
            } else {
                Self {
                    top: 0.0,
                    bottom: r,
                }
            }
        } else {
            Self { top: r, bottom: r }
        }
    }

    /// Applies the silhouette's corner radii to `el`.
    pub fn clip<E: Styled>(self, el: E) -> E {
        el.rounded_tl(px(self.top))
            .rounded_tr(px(self.top))
            .rounded_bl(px(self.bottom))
            .rounded_br(px(self.bottom))
    }

    /// Concentric radius for a card inset `pad` from the panel edge.
    pub fn inner(self, pad: f32) -> f32 {
        crate::style::concentric(self.top.max(self.bottom), pad)
            .max(crate::style::radius(crate::m3::or(MIN_INNER_RADIUS_PX, crate::m3::CORNER_L_PLUS)))
    }
}

/// OKLCH lightness band accents are clamped into on dark glass.
const READABLE_DARK_L: (f32, f32) = (0.72, 0.86);
/// OKLCH lightness band accents are clamped into on light paper.
const READABLE_LIGHT_L: (f32, f32) = (0.40, 0.52);
/// Chroma boost that keeps darkened accents saturated on light paper.
const READABLE_LIGHT_CHROMA: f32 = 1.05;

/// An accent nudged into a band that reads on the current surface: luminous
/// on dark glass, deep and saturated on light paper.
fn readable_uncached(c: Color, palette: &MandaraPalette) -> Color {
    if palette.is_dark {
        c.with_lightness(c.lightness().clamp(READABLE_DARK_L.0, READABLE_DARK_L.1))
    } else {
        c.with_lightness(c.lightness().clamp(READABLE_LIGHT_L.0, READABLE_LIGHT_L.1))
            .scale_chroma(READABLE_LIGHT_CHROMA)
    }
}

/// Palette roles are fixed for a theme; gamut mapping them on every frame is
/// wasted work, so keep the few results seen so far.
pub fn readable(c: Color, palette: &MandaraPalette) -> Color {
    thread_local! {
        static CACHE: RefCell<Vec<((Color, bool), Color)>> = const { RefCell::new(Vec::new()) };
    }
    let key = (c, palette.is_dark);
    CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some((_, out)) = cache.iter().find(|(k, _)| *k == key) {
            return *out;
        }
        let out = readable_uncached(c, palette);
        if cache.len() >= 16 {
            cache.remove(0);
        }
        cache.push((key, out));
        out
    })
}

/// Hue rotation (degrees) from an accent to its gradient partner.
pub const PARTNER_HUE_DEG: f32 = 25.0;
/// Chroma boost of the gradient partner.
const PARTNER_CHROMA: f32 = 1.12;

/// The hue-rotated partner of an accent used as a gradient end.
fn partner_uncached(c: Color) -> Color {
    c.rotate_hue(PARTNER_HUE_DEG).scale_chroma(PARTNER_CHROMA)
}

/// The accent roles repeat across bars and frames; memoise the hue rotation.
pub fn partner(c: Color) -> Color {
    thread_local! {
        static CACHE: RefCell<Vec<(Color, Color)>> = const { RefCell::new(Vec::new()) };
    }
    CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some((_, out)) = cache.iter().find(|(key, _)| *key == c) {
            return *out;
        }
        let out = partner_uncached(c);
        if cache.len() >= 16 {
            cache.remove(0);
        }
        cache.push((c, out));
        out
    })
}

/// Specular rim alphas `(light edge, shade edge)` on dark glass.
const RIM_DARK: (f32, f32) = (0.10, 0.28);
/// Specular rim alphas `(light edge, shade edge)` on light paper.
const RIM_LIGHT: (f32, f32) = (0.7, 0.06);

/// Subtle 1 px specular rim (top-left light, bottom shade) for cards; none
/// without borders (`style.borders`).
pub fn rim(palette: &MandaraPalette) -> Vec<BoxShadow> {
    // Ink outlines replace the glass rim.
    if crate::style::ink_outline() > 0.0 || !crate::style::borders() {
        return Vec::new();
    }
    if palette.is_dark {
        glass_rim(
            palette.specular_rim_light.with_alpha(RIM_DARK.0),
            palette.specular_rim_shadow.with_alpha(RIM_DARK.1),
        )
    } else {
        glass_rim(
            Color::oklch(1.0, 0.0, 0.0).with_alpha(RIM_LIGHT.0),
            palette.specular_rim_shadow.with_alpha(RIM_LIGHT.1),
        )
    }
}

/// Hairline edge alpha of a floating surface `(dark, light)`.
const SURFACE_EDGE_ALPHA: (f32, f32) = (0.085, 0.10);
/// Upper bound of the theme's rim-intensity multiplier.
const MAX_RIM_INTENSITY: f32 = 2.0;

/// The edge of a floating surface (dropdown panel): one even hairline of
/// constant opacity all the way round — no directional highlight that fades
/// along the curve and reads as patchy over busy wallpapers. Drawn as the
/// surface's 1 px border (an SDF quad edge, blended over the fill).
/// `intensity` is the theme's rim-intensity adjustment.
pub fn surface_edge(palette: &MandaraPalette, intensity: f32) -> Color {
    if crate::style::ink_outline() > 0.0 {
        return ink(palette);
    }
    let k = if crate::style::borders() {
        intensity.clamp(0.0, MAX_RIM_INTENSITY)
    } else {
        0.0
    };
    palette
        .on_surface
        .with_alpha(alpha(SURFACE_EDGE_ALPHA, palette) * k)
}

/// The ink of inked outlines (`[style.ink]`), a touch of the accent's hue:
/// near black on light surfaces; on dark ones a light ink, so the comic
/// edge stays strong (text keeps its own colours, so contrast holds).
pub fn ink(palette: &MandaraPalette) -> Color {
    let l = if palette.is_dark { INK_LIGHT_L } else { INK_L };
    Color::oklch(l, INK_CHROMA, palette.primary.hue())
}

/// The hard shadow's ink: near black in both schemes (the outline above
/// it is light in dark mode: a two-tone edge).
pub fn shadow_ink(palette: &MandaraPalette) -> Color {
    Color::oklch(INK_SHADOW_L, INK_CHROMA, palette.primary.hue())
}

/// Lightness and chroma of the ink: dark ink, light ink, shadow ink.
const INK_L: f32 = 0.16;
const INK_LIGHT_L: f32 = 0.9;
const INK_SHADOW_L: f32 = 0.08;
const INK_CHROMA: f32 = 0.03;

/// The fill a glass card starts from at its top (a speech bubble's tail
/// continues it).
pub fn glass_card_top(palette: &MandaraPalette) -> Color {
    let (top, _) = if palette.is_dark {
        SHEEN_DARK
    } else {
        SHEEN_LIGHT
    };
    palette.surface_container.lighten(top)
}

/// The width of a floating surface's edge ([`surface_edge`]): the ink
/// outline, else the hairline.
pub fn edge_px() -> f32 {
    let ink = crate::style::ink_outline();
    if ink > 0.0 { ink } else { 1.0 }
}

/// A card's or item's thinner ink outline (none without ink).
pub fn ink_detail_px() -> f32 {
    let ink = crate::style::ink_outline();
    if ink > 0.0 {
        (ink * INK_DETAIL_SHARE).max(1.0)
    } else {
        0.0
    }
}

/// Cards and bar items take this share of the surface outline.
const INK_DETAIL_SHARE: f32 = 0.66;

/// The ink texture over a surface's far corner (`[style.ink] texture`),
/// filling its parent; `None` without one. One shared image, drawn once.
pub fn ink_texture(palette: &MandaraPalette) -> Option<gpui::AnyElement> {
    ink_texture_as(crate::style::ink_texture(), palette)
}

/// The same shared texture from an explicit appearance snapshot.
pub fn ink_texture_as(
    texture: mandara_config::desktop::SurfaceTexture,
    palette: &MandaraPalette,
) -> Option<gpui::AnyElement> {
    use gpui::{IntoElement as _, StyledImage as _};
    let hatch = match texture {
        mandara_config::desktop::SurfaceTexture::None => return None,
        mandara_config::desktop::SurfaceTexture::Halftone => false,
        mandara_config::desktop::SurfaceTexture::Hatch => true,
    };
    // Dark ink reads weakly on dark glass: a little stronger there.
    let alpha = if palette.is_dark {
        INK_TEXTURE_DARK
    } else {
        1.0
    };
    Some(
        gpui::img(gpui::ImageSource::Render(
            mandara_core::material::ink_texture(hatch),
        ))
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(gpui::ObjectFit::Cover)
        .opacity(alpha)
        .into_any_element(),
    )
}

const INK_TEXTURE_DARK: f32 = 0.9;

/// The hard offset shadow of inked surfaces, `progress` fading it in.
pub fn ink_shadow(palette: &MandaraPalette, offset: f32, progress: f32) -> Vec<BoxShadow> {
    let d = offset * if crate::bidi::rtl() { -1.0 } else { 1.0 };
    vec![BoxShadow {
        color: shadow_ink(palette)
            .with_alpha(progress.clamp(0.0, 1.0))
            .hsla(),
        offset: point(px(d), px(offset)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// Lightness of the shadow ink under floating panels.
const SHADOW_INK_L: f32 = 0.12;
/// Share of the surface chroma the shadow ink keeps, and its cap.
const SHADOW_INK_CHROMA: (f32, f32) = (0.6, 0.03);
/// `(contact, ambient)` shadow alphas on dark and on light themes.
const SHADOW_ALPHA_DARK: (f32, f32) = (0.30, 0.34);
const SHADOW_ALPHA_LIGHT: (f32, f32) = (0.07, 0.11);
/// Contact shadow: y offset and blur.
const CONTACT_DY_PX: f32 = 1.0;
const CONTACT_BLUR_PX: f32 = 2.5;
/// Ambient shadow: base alpha share, y offset / blur at rest and their
/// growth as the panel lifts, and the inward spread.
const AMBIENT_BASE: f32 = 0.4;
const AMBIENT_DY_PX: (f32, f32) = (2.0, 4.0);
const AMBIENT_BLUR_PX: (f32, f32) = (8.0, 8.0);
const AMBIENT_SPREAD_PX: f32 = -2.0;

/// Elevation under a floating panel: a tight contact shadow plus a soft
/// ambient one, both short enough to fade out completely (no clipped
/// shadow edges) and tinted toward the surface hue. `progress` (`0..=1`)
/// lifts the panel as it opens out of its pill.
pub fn elevation(palette: &MandaraPalette, progress: f32) -> Vec<BoxShadow> {
    elevation_scaled(palette, progress, 1.0)
}

/// [`elevation`] with its alphas multiplied by `strength` (`[panels]
/// shadow_strength`, `bar.shadow_strength`); none at 0.
pub fn elevation_scaled(palette: &MandaraPalette, progress: f32, strength: f32) -> Vec<BoxShadow> {
    let strength = mandara_config::surfaces::ranges::INTENSITY.clamp(strength, 1.0);
    let hard = crate::style::ink_shadow();
    if hard > 0.0 {
        return ink_shadow(palette, hard, progress.max(AMBIENT_BASE));
    }
    if !crate::style::shadows() || strength <= 0.0 {
        return Vec::new();
    }
    let p = progress.clamp(0.0, 1.0);
    let ink = Color::oklch(
        SHADOW_INK_L,
        (palette.surface_base.chroma() * SHADOW_INK_CHROMA.0).min(SHADOW_INK_CHROMA.1),
        palette.surface_base.hue(),
    );
    let (contact, ambient) = if palette.is_dark {
        SHADOW_ALPHA_DARK
    } else {
        SHADOW_ALPHA_LIGHT
    };
    let (contact, ambient) = ((contact * strength).min(1.0), (ambient * strength).min(1.0));
    vec![
        BoxShadow {
            color: ink.with_alpha(contact).hsla(),
            offset: point(px(0.0), px(CONTACT_DY_PX)),
            blur_radius: px(CONTACT_BLUR_PX),
            spread_radius: px(0.0),
            inset: false,
        },
        BoxShadow {
            color: ink
                .with_alpha(ambient * (AMBIENT_BASE + (1.0 - AMBIENT_BASE) * p))
                .hsla(),
            offset: point(px(0.0), px(AMBIENT_DY_PX.0 + AMBIENT_DY_PX.1 * p)),
            blur_radius: px(AMBIENT_BLUR_PX.0 + AMBIENT_BLUR_PX.1 * p),
            spread_radius: px(AMBIENT_SPREAD_PX),
            inset: false,
        },
    ]
}

/// Vertical sheen of a glass card: `(top lift, bottom drop)` in OKLCH
/// lightness on dark and on light themes.
const SHEEN_DARK: (f32, f32) = (0.018, -0.008);
const SHEEN_LIGHT: (f32, f32) = (0.012, -0.006);
/// Gradient angle (degrees) for top → bottom fills.
pub const ANGLE_DOWN_DEG: f32 = 180.0;
/// Gradient angle (degrees) for left → right fills.
pub const ANGLE_RIGHT_DEG: f32 = 90.0;
/// Half a turn: flips a gradient angle for right-to-left layouts.
pub const HALF_TURN_DEG: f32 = 180.0;
/// Gradient angle (degrees) for diagonal fills.
pub const ANGLE_DIAGONAL_DEG: f32 = 135.0;

/// A chromatic-glass card: tonal container fill with a faint vertical sheen
/// and the specular rim.
pub fn glass_card(palette: &MandaraPalette) -> Div {
    use crate::components::surfaces::{CardSurface as _, Fill};
    let base = palette.surface_container;
    let fill = if crate::m3::on() {
        Fill(crate::m3::Tone::surface(palette).bg, None)
    } else {
        let (top, bottom) = if palette.is_dark { SHEEN_DARK } else { SHEEN_LIGHT };
        Fill(base.lighten(top), Some(base.lighten(bottom)))
    };
    // Children (art, hover fills, bands) are clipped to the rounded corners.
    // Shaped and lifted in the card designs of Themes → Components.
    div().clipped_card_surface(
        crate::style::radius(crate::style::or_material(CARD_RADIUS_PX, CARD_RADIUS_PX, crate::m3::CORNER_L_PLUS)),
        fill,
        rim(palette),
        palette,
    )
}

/// A soft coloured glow behind an element (SDF shadow, no hard edge).
pub fn glow(color: Color, blur: f32, spread: f32, dy: f32) -> BoxShadow {
    BoxShadow {
        color: color.hsla(),
        offset: point(px(0.0), px(dy)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

/// Small uppercase-ish section label with an optional trailing element.
pub fn section(label: &'static str, palette: &MandaraPalette, trailing: Option<AnyElement>) -> Div {
    div()
        .row()
        .items_center()
        .justify_between()
        .h(px(section_h_px()))
        .map(|el| {
            if crate::m3::on() {
                return el.px(px(crate::kit::tokens::XS)).child(crate::m3::line(crate::m3::label(label), crate::m3::TITLE_SMALL, palette.primary));
            }
            el.child(
                div()
                    .text_size(px(text::label()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.on_surface_variant.hsla())
                    .child(label),
            )
        })
        .when_some(trailing, |el, t| el.child(t))
}

/// A tiny pill with an icon and a tabular value (`up 4d 2h`, `Qibla 136°`):
/// an assist chip in the chip design picked under Themes → Components
/// (`style.chip_design`).
pub fn chip(
    icon_name: &'static str,
    value: impl Into<SharedString>,
    tint: Color,
    palette: &MandaraPalette,
) -> Div {
    use crate::components::ChipDesign;
    let design = crate::style::chip_design();
    if crate::m3::on() && design == ChipDesign::Connected {
        return crate::m3::chip(icon_name, value, tint, palette);
    }
    let classic = design == ChipDesign::Classic;
    let tabs = design == ChipDesign::Tabs;
    div()
        .h(px(chip_h_px()))
        .px(px(CHIP_PAD_X_PX))
        .when(classic, |el| {
            crate::components::glass::Lit::lit(el.rounded_full().bg(wash(WASH_SOFT, palette).hsla()), px(chip_h_px() / 2.0))
        })
        // Tabs: a label over a hairline.
        .when(tabs, |el| {
            el.border_b_1()
                .border_color(crate::components::chips::tab_line(palette).hsla())
        })
        .when(!classic && !tabs, |el| {
            el.rounded(px(crate::components::chips::chip_radius(design, chip_h_px())))
                .border_1()
                .border_color(crate::components::chips::outline(palette).hsla())
        })
        .row()
        .items_center()
        .gap(px(CHIP_GAP_PX))
        .flex_none()
        .font_features(tabular_nums())
        .text_size(px(text::label()))
        .text_color(palette.on_surface_variant.hsla())
        .child(icon(icon_name, SMALL_ICON_PX, tint))
        .child(value.into())
}

// ── Sample history & graphs ──────────────────────────────────────────────

/// Fixed-capacity sample history (oldest first).
#[derive(Clone, Debug)]
pub struct History {
    values: VecDeque<f32>,
    capacity: usize,
    last_push: Option<Instant>,
}

impl History {
    pub fn new(capacity: usize) -> Self {
        Self {
            values: VecDeque::with_capacity(capacity),
            capacity,
            last_push: None,
        }
    }

    /// Appends `v` unless the previous sample is younger than `min_gap`.
    pub fn push_every(&mut self, v: f32, min_gap: Duration, now: Instant) -> bool {
        if self
            .last_push
            .is_some_and(|t| now.duration_since(t) < min_gap)
        {
            return false;
        }
        self.last_push = Some(now);
        if self.values.len() == self.capacity {
            self.values.pop_front();
        }
        self.values.push_back(v.clamp(0.0, 1.0));
        true
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        self.values.iter().copied()
    }

    pub fn peak(&self) -> f32 {
        self.values.iter().copied().fold(0.0, f32::max)
    }

    pub fn mean(&self) -> f32 {
        if self.values.is_empty() {
            0.0
        } else {
            self.values.iter().sum::<f32>() / self.values.len() as f32
        }
    }
}

/// Sparkline well: inner padding, corner radius, column gap / radius /
/// minimum height, and how much the oldest column fades.
const SPARK_PAD_PX: f32 = 3.0;
const SPARK_RADIUS_PX: f32 = 8.0;
const SPARK_GAP_PX: f32 = 2.0;
const SPARK_COL_RADIUS_PX: f32 = 1.5;
const SPARK_COL_MIN_PX: f32 = 2.0;
const SPARK_AGE_FADE: f32 = 0.6;

/// A bar-column sparkline drawn with rounded SDF quads (no tessellated
/// paths). Columns are right-aligned so the newest sample sits at the right
/// edge; older columns fade out, and each column's colour blends from
/// `from` to `to` with its value in OKLab. One element paints them all.
pub fn sparkline(
    history: &History,
    height: f32,
    from: Color,
    to: Color,
    palette: &MandaraPalette,
) -> Div {
    let cap = history.capacity().max(1);
    let samples: Box<[f32]> = history.iter().collect();
    let radius = px(crate::style::radius(SPARK_COL_RADIUS_PX));
    let columns = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (col, gap) = spark_column(w, cap);
            // Slots before the first sample stay empty.
            let first = cap - samples.len();
            window.paint_layer(bounds, |window| {
                for (i, &v) in samples.iter().enumerate() {
                    let slot = (first + i) as f32;
                    let tall = (v * h).max(SPARK_COL_MIN_PX);
                    let age = 1.0 - slot / cap as f32; // 1 = oldest
                    let ink = from.mix(to, v).with_alpha(1.0 - age * SPARK_AGE_FADE);
                    let at = bounds.origin + point(px(slot * (col + gap)), px(h - tall));
                    window.paint_quad(fill(Bounds::new(at, size(px(col), px(tall))), ink.hsla()).corner_radii(radius));
                }
            });
        },
    );
    div()
        .h(px(height))
        .w_full()
        .p(px(SPARK_PAD_PX))
        .rounded(px(crate::style::radius(SPARK_RADIUS_PX)))
        .bg(wash(WASH_FAINT, palette).hsla())
        .child(columns.size_full())
}

/// How wide each of `cap` columns is in a graph `w` px wide, and the gap
/// after it. A narrow graph shares its width between both, so the columns
/// always end inside its well.
fn spark_column(w: f32, cap: usize) -> (f32, f32) {
    let col = (w - SPARK_GAP_PX * (cap - 1) as f32) / cap as f32;
    if col >= 1.0 {
        return (col, SPARK_GAP_PX);
    }
    let even = w.max(0.0) / (2 * cap - 1) as f32;
    (even, even)
}

/// A horizontal meter: rounded track plus an OKLab gradient fill, in the
/// progress design picked under Themes → Components
/// (`style.progress_design`).
pub fn meter(value: f32, height: f32, from: Color, to: Color, palette: &MandaraPalette) -> Div {
    meter_as(
        crate::style::progress_design(),
        value,
        height,
        from,
        to,
        palette,
    )
}

/// [`meter`] in `design`.
pub fn meter_as(
    design: crate::components::ProgressDesign,
    value: f32,
    height: f32,
    from: Color,
    to: Color,
    palette: &MandaraPalette,
) -> Div {
    if design != crate::components::ProgressDesign::Classic {
        return crate::components::progress::bar(
            value,
            height,
            from,
            to,
            wash(WASH_TRACK, palette),
            design,
        );
    }
    let v = value.clamp(0.0, 1.0);
    // It fills from where reading starts.
    let (from, to) = if crate::bidi::rtl() { (to, from) } else { (from, to) };
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(wash(WASH_TRACK, palette).hsla())
        .row()
        .child(
            div()
                .h_full()
                .w(gpui::relative(v))
                .min_w(px(if v > 0.0 { height } else { 0.0 }))
                .rounded_full()
                .bg(oklab_gradient(ANGLE_RIGHT_DEG, from, to)),
        )
}

/// The leading dot of a [`dot_ring`] is this much larger than the others.
const RING_HEAD_SCALE: f32 = 1.9;
/// Glow under the leading dot: alpha and blur.
const RING_HEAD_GLOW: (f32, f32) = (0.55, 8.0);

/// A ring of `count` dots (SDF circles) filled clockwise from 12 o'clock up
/// to `frac`, coloured `from → to` along the lit arc; the leading dot is
/// larger and glows. `inner` is centred inside the ring.
#[allow(clippy::too_many_arguments)]
pub fn dot_ring(
    frac: f32,
    diameter: f32,
    count: usize,
    dot: f32,
    from: Color,
    to: Color,
    track: Color,
    inner: AnyElement,
) -> Div {
    let frac = frac.clamp(0.0, 1.0);
    // Themes → Components → Progress: the dots are the classic ring; the
    // other designs draw the shared ring as thick as a dot.
    let design = crate::style::progress_design();
    if design != crate::components::ProgressDesign::Classic {
        return div()
            .relative()
            .size(px(diameter))
            .flex_none()
            .child(crate::icons::ring_as(
                design, frac, diameter, dot, from, track,
            ))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(inner),
            );
    }
    let half = diameter / 2.0;
    let r = half - dot;
    let lit = (frac * count as f32).round() as usize;
    let head = lit.saturating_sub(1);
    let dots = (0..count).map(move |i| {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / count as f32;
        let on = i < lit;
        let is_head = on && i == head;
        let d = if is_head { dot * RING_HEAD_SCALE } else { dot };
        let c = if on {
            from.mix(to, i as f32 / count.max(1) as f32)
        } else {
            track
        };
        let (x, y) = (half + r * a.cos() - d / 2.0, half + r * a.sin() - d / 2.0);
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .size(px(d))
            .rounded_full()
            .bg(c.hsla())
            .when(is_head, |el| {
                el.shadow(vec![glow(
                    c.with_alpha(RING_HEAD_GLOW.0),
                    RING_HEAD_GLOW.1,
                    1.0,
                    0.0,
                )])
            })
    });
    div()
        .relative()
        .size(px(diameter))
        .flex_none()
        .children(dots)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(inner),
        )
}

// ── Shared panel components ──────────────────────────────────────────────

/// Icon chip gradient alphas `(accent, partner)`.
const ICON_CHIP_FILL: (f32, f32) = (0.22, 0.12);

/// Icon chip used at the head of every dashboard panel: a soft gradient, or
/// the badge picked under Themes → Components (`style.badge_shape`).
pub fn icon_chip(icon_name: &'static str, accent: Color, side: f32, palette: &MandaraPalette) -> Div {
    icon_chip_as(crate::style::badge_shape(), icon_name, accent, side, palette)
}

/// [`icon_chip`] on a plate in `design`.
pub fn icon_chip_as(design: crate::components::BadgeShape, icon_name: &'static str, accent: Color, side: f32, palette: &MandaraPalette) -> Div {
    use crate::components::badges;
    if let Some(badge) = badges::badge(design, icon_name, icon_name, accent, side, palette) {
        return badge;
    }
    div()
        .size(px(side))
        .flex_none()
        .rounded(px(crate::style::radius(side * ICON_CHIP_RADIUS_FRAC)))
        .bg(oklab_gradient(
            ANGLE_DIAGONAL_DEG,
            accent.with_alpha(ICON_CHIP_FILL.0),
            partner(accent).with_alpha(ICON_CHIP_FILL.1),
        ))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(icon_name, side * ICON_CHIP_GLYPH_FRAC, accent))
}

/// Panel header: icon chip, title + subtitle and optional trailing controls.
pub fn header(
    icon_name: &'static str,
    accent: Color,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    palette: &MandaraPalette,
    trailing: Option<AnyElement>,
) -> Div {
    if crate::m3::on() {
        let subtitle: SharedString = subtitle.into();
        return crate::m3::top_bar(title, (!subtitle.is_empty()).then_some(subtitle), trailing, palette);
    }
    div()
        .h(px(header_h()))
        .row()
        .items_center()
        .gap(px(HEADER_GAP_PX))
        .child(icon_chip(icon_name, accent, header_chip_px(), palette))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(text::title()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .truncate()
                        .child(crate::bidi::paragraph(title)),
                )
                .child(
                    div()
                        .text_size(px(text::label()))
                        .text_color(palette.on_surface_variant.hsla())
                        .truncate()
                        .child(crate::bidi::paragraph(subtitle)),
                ),
        )
        .when_some(trailing, |el, t| el.child(t))
}

/// Switch geometry: track width / height, inner padding and knob side.
const SWITCH_W_PX: f32 = 42.0;
const SWITCH_H_PX: f32 = 24.0;
const SWITCH_PAD_PX: f32 = 3.0;
const SWITCH_KNOB_PX: f32 = SWITCH_H_PX - SWITCH_PAD_PX * 2.0;
/// Knob alpha while off, and the on-state knob glow (alpha, blur).
const SWITCH_KNOB_OFF_ALPHA: f32 = 0.8;
const SWITCH_GLOW: (f32, f32) = (0.35, 6.0);

/// A pill switch with a gradient track when on, in the toggle design picked
/// under Themes → Components (`style.toggle_design`).
pub fn switch(on: bool, palette: &MandaraPalette) -> Div {
    if crate::m3::on() && crate::style::toggle_design() == crate::components::ToggleDesign::Material {
        return crate::m3::switch(on, palette);
    }
    switch_as(crate::style::toggle_design(), on, palette)
}

/// [`switch`] in `design`.
pub fn switch_as(
    design: crate::components::ToggleDesign,
    on: bool,
    palette: &MandaraPalette,
) -> Div {
    if design != crate::components::ToggleDesign::Classic || crate::style::glass_controls() {
        return crate::components::toggles::switch(on, design, palette);
    }
    let accent = readable(palette.primary, palette);
    let knob = if on {
        palette.on_primary
    } else {
        palette.on_surface_variant.with_alpha(SWITCH_KNOB_OFF_ALPHA)
    };
    div()
        .w(px(SWITCH_W_PX))
        .h(px(SWITCH_H_PX))
        .flex_none()
        .rounded_full()
        .p(px(SWITCH_PAD_PX))
        // Mirrored in right-to-left languages: "on" puts the knob at the left.
        .row()
        .when(on, |el| {
            el.justify_end().bg(oklab_gradient(
                ANGLE_RIGHT_DEG,
                palette.primary,
                partner(palette.primary).with_lightness(palette.primary.lightness()),
            ))
        })
        .when(!on, |el| el.bg(wash(WASH_STRONG, palette).hsla()))
        .child(
            div()
                .size(px(SWITCH_KNOB_PX))
                .rounded_full()
                .bg(knob.hsla())
                .when(on, |el| {
                    el.shadow(vec![glow(
                        accent.with_alpha(SWITCH_GLOW.0),
                        SWITCH_GLOW.1,
                        0.0,
                        1.0,
                    )])
                }),
        )
}

/// Signal-bar geometry: row height, bar width / gap, the shortest bar and
/// the step between bars.
const SIGNAL_ROW_PX: f32 = 14.0;
const SIGNAL_BAR_W_PX: f32 = 3.0;
const SIGNAL_GAP_PX: f32 = 2.0;
const SIGNAL_BASE_H_PX: f32 = 5.0;
const SIGNAL_STEP_PX: f32 = 3.0;
/// Number of bars, and the strength (`0..=100`) at which each further bar
/// lights.
const SIGNAL_BARS: usize = 4;
const SIGNAL_THRESHOLDS: [u8; SIGNAL_BARS - 1] = [20, 45, 70];

/// Four rising signal bars for a `0..=100` strength (SDF quads).
pub fn signal_bars(strength: u8, color: Color, palette: &MandaraPalette) -> Div {
    let lit = 1 + SIGNAL_THRESHOLDS.iter().filter(|t| strength >= **t).count();
    let off = wash(WASH_IDLE_BAR, palette);
    div()
        .h(px(SIGNAL_ROW_PX))
        .flex_none()
        .flex()
        .items_end()
        .gap(px(SIGNAL_GAP_PX))
        .children((0..SIGNAL_BARS).map(move |i| {
            div()
                .w(px(SIGNAL_BAR_W_PX))
                .h(px(SIGNAL_BASE_H_PX + i as f32 * SIGNAL_STEP_PX))
                .rounded_full()
                .bg(if i < lit { color.hsla() } else { off.hsla() })
        }))
}

/// A soft tonal pill button (icon + label), in the button design picked
/// under Themes → Components (`style.button_design`).
pub fn pill_button(
    id: impl Into<gpui::ElementId>,
    icon_name: Option<&'static str>,
    label: impl Into<SharedString>,
    tint: Color,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    pill_button_as(
        crate::style::button_design(),
        id,
        icon_name,
        label,
        tint,
        palette,
        on_click,
    )
}

/// [`pill_button`] in `design` (Studio's previews draw every design).
pub fn pill_button_as(
    design: crate::components::ButtonDesign,
    id: impl Into<gpui::ElementId>,
    icon_name: Option<&'static str>,
    label: impl Into<SharedString>,
    tint: Color,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
    let (bg, hover, tint) = if crate::style::material() {
        // Material's tonal button: the accent's container and its content.
        let (container, content) = crate::components::badges::container(tint, palette.is_dark);
        (container, container.mix(content, crate::components::tonal::HOVER), content)
    } else {
        (tint.with_alpha(alpha(TINT_FILL, palette)), tint.with_alpha(alpha(TINT_HOVER, palette)), tint)
    };
    let id: gpui::ElementId = id.into();
    let el = div()
        .id(id.clone())
        .h(px(pill_h_px()))
        .px(px(crate::m3::or(PILL_PAD_X_PX, crate::kit::tokens::MD)))
        .flex_none();
    // Themes → Components → Buttons: a designed shape is drawn before the
    // label (it may sit behind it); the classic pill is this one.
    let el = if design == crate::components::ButtonDesign::Classic {
        crate::components::glass::Lit::lit(el.rounded_full().bg(bg.hsla()).hover(move |s| s.bg(hover.hsla())), px(pill_h_px() / 2.0))
    } else {
        crate::components::buttons::dress(
            el,
            id.clone(),
            pill_h_px(),
            false,
            crate::components::buttons::Ink {
                bg: Some(bg),
                hover,
                outline: None,
            },
            design,
            Some(palette),
        )
    };
    crate::components::ripple::feedback(el, id, crate::components::buttons::clip_radius(design, pill_h_px(), false), tint)
        .row()
        .items_center()
        .gap(px(CHIP_GAP_PX))
        .cursor_pointer()
        .text_size(px(crate::m3::or(pill_text_px(), crate::m3::LABEL_LARGE.px)))
        .font_weight(if crate::m3::on() { crate::m3::LABEL_LARGE.weight } else { FontWeight::SEMIBOLD })
        .text_color(tint.hsla())
        .when_some(icon_name, |el, i| el.child(icon(i, crate::m3::or(PILL_ICON_PX, 18.0), tint)))
        .child(label.into())
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// Empty-state rings: outer diameter, the three ring diameters with their
/// alphas, the glyph size and the gap above the title.
const EMPTY_RINGS_PX: f32 = 76.0;
const EMPTY_RING_D_PX: [f32; 3] = [76.0, 56.0, 38.0];
const EMPTY_RING_ALPHA: [f32; 3] = [0.05, 0.08, 0.14];
const EMPTY_ICON_PX: f32 = 19.0;
const EMPTY_GAP_PX: f32 = 4.0;
const EMPTY_TITLE_GAP_PX: f32 = 8.0;
/// GPUI's default golden-ratio line height, shared by both text nodes.
const EMPTY_TEXT_LEADING: f32 = std::f32::consts::GOLDEN_RATIO;
/// Material's shape, as a share of the rings it stands in for.
const EMPTY_SHAPE_SHARE: f32 = 0.84;
/// The rings never shrink below this, nor the glyph below its share of it.
const EMPTY_RINGS_MIN_PX: f32 = 32.0;
const EMPTY_ICON_MIN_PX: f32 = 14.0;

/// The rings' diameter for an empty state `height` tall: full size when it
/// fits, otherwise what's left after the title and hint, so the icon stays
/// centred in its rings and the rings never run into the title.
fn empty_rings_px(height: f32) -> f32 {
    let text =
        EMPTY_GAP_PX * 2.0 + EMPTY_TITLE_GAP_PX + (text::body() + text::body_s()) * EMPTY_TEXT_LEADING;
    (height - text).clamp(EMPTY_RINGS_MIN_PX, EMPTY_RINGS_PX)
}

/// A designed empty state: concentric tinted rings around an icon, a title
/// and a hint, centred in `height`.
pub fn empty_state(
    icon_name: &'static str,
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    height: f32,
    palette: &MandaraPalette,
) -> Div {
    let hint: SharedString = hint.into();
    let accent = readable(palette.primary, palette);
    let ring = empty_rings_px(height);
    let k = ring / EMPTY_RINGS_PX;
    // `flex_none`: a short panel must not squash the rings' box, or the
    // glyph centres in the squashed box while the rings spill onto the title.
    let rings = div()
        .relative()
        .flex_none()
        .size(px(ring))
        .flex()
        .items_center()
        .justify_center()
        .children(
            EMPTY_RING_D_PX
                .into_iter()
                .zip(EMPTY_RING_ALPHA)
                .map(move |(d, a)| {
                    let d = d * k;
                    let inset = (ring - d) / 2.0;
                    div()
                        .absolute()
                        .left(px(inset))
                        .top(px(inset))
                        .size(px(d))
                        .rounded_full()
                        .bg(accent.with_alpha(a).hsla())
                }),
        );
    let glyph = (EMPTY_ICON_PX * k).max(EMPTY_ICON_MIN_PX);
    let picture = if crate::style::material() {
        use crate::components::badges;
        // One soft shape stands in for the rings, the same in every panel.
        let (plate, ink) = badges::container(palette.primary, palette.is_dark);
        let side = ring * EMPTY_SHAPE_SHARE;
        Some(badges::plate(crate::components::shapes::Shape::Cookie, side, plate, icon(icon_name, glyph, ink)).into_any_element())
    } else {
        None
    };
    let picture = picture.unwrap_or_else(|| rings.child(icon(icon_name, glyph, accent)).into_any_element());
    div()
        .h(px(height))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(EMPTY_GAP_PX))
        .child(picture)
        .child(
            div()
                .flex_none()
                .max_w_full()
                .text_center()
                .mt(px(EMPTY_TITLE_GAP_PX))
                .text_size(px(text::body()))
                .line_height(gpui::relative(EMPTY_TEXT_LEADING))
                .font_weight(FontWeight::SEMIBOLD)
                .child(crate::bidi::paragraph(title)),
        )
        .when(!hint.is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .max_w_full()
                    .text_center()
                    .text_size(px(text::body_s()))
                    .line_height(gpui::relative(EMPTY_TEXT_LEADING))
                    .text_color(palette.on_surface_variant.hsla())
                    .child(crate::bidi::paragraph(hint)),
            )
        })
}

/// A thick slider ([`crate::slider`], the large size): a rounded pill
/// whose gradient fill grows with `value` (`0..=1`), the icon riding inside
/// at the start, drawn in the design picked under Themes → Components
/// (`style.slider_design`, with its handle line). A press jumps to the value under the pointer and drags until
/// release, even outside the pill; while held it draws your value, not the
/// owner's echoes ([`crate::slider_model`]). `on_change` writes a value and
/// returns the write's completion (`None` for a local value set at once, or
/// nothing). Mirrored (fills from the right) in right-to-left languages.
pub fn big_slider<R: crate::slider_model::IntoWrite>(
    id: impl Into<gpui::ElementId>,
    value: f32,
    icon_name: &'static str,
    muted: bool,
    palette: &MandaraPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static,
) -> gpui::Stateful<Div> {
    volume_slider(id, value, icon_name, muted, None, palette, on_change)
}

/// [`big_slider`] for a volume that can be its own visualizer: `sound` is
/// what it draws in its track ([`crate::slider_visualizer`]; `None` is the
/// plain slider).
pub fn volume_slider<R: crate::slider_model::IntoWrite>(
    id: impl Into<gpui::ElementId>,
    value: f32,
    icon_name: &'static str,
    muted: bool,
    sound: Option<crate::slider_visualizer::Sound>,
    palette: &MandaraPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) -> R + 'static,
) -> gpui::Stateful<Div> {
    let look = crate::slider::Look {
        icon: Some(icon_name),
        muted,
        sound,
        ..Default::default()
    };
    crate::slider::slider(
        id.into(),
        value,
        crate::slider::Size::Large,
        look,
        palette,
        on_change,
    )
}

// ── Live audio spectrum ──────────────────────────────────────────────────

/// After a failed subscribe, wait this long before trying again.
const SPECTRUM_RETRY: Duration = Duration::from_secs(5);
/// How often the watchdog checks whether the panel still renders.
const SPECTRUM_WATCHDOG: Duration = Duration::from_millis(700);
/// A panel that hasn't rendered for this long is closed: drop capture.
const SPECTRUM_IDLE: Duration = Duration::from_millis(1200);

/// Holds a [`mandara_services::spectrum::Spectrum`] subscription only while
/// a panel is on screen: [`SpectrumTap::bands`] subscribes on demand and a
/// watchdog drops the handle (stopping capture) once the panel hasn't
/// rendered for a moment, i.e. it was closed.
#[derive(Default)]
pub struct SpectrumTap {
    tap: Option<mandara_services::spectrum::Spectrum>,
    tried: Option<Instant>,
    last_render: Option<Instant>,
    watchdog: bool,
}

impl SpectrumTap {
    /// Current bands while `want` and sound is playing; `None` otherwise.
    pub fn bands(
        this: &Rc<RefCell<SpectrumTap>>,
        want: bool,
        cx: &mut App,
    ) -> Option<[f32; mandara_services::spectrum::BANDS]> {
        let mut s = this.borrow_mut();
        if !want {
            s.tap = None;
            // The next show may subscribe at once. The retry wait is only
            // for a subscribe that failed while the view was still asking.
            s.tried = None;
            return None;
        }
        s.last_render = Some(Instant::now());
        if s.tap.is_none() && s.tried.is_none_or(|t| t.elapsed() > SPECTRUM_RETRY) {
            s.tried = Some(Instant::now());
            s.tap = mandara_services::spectrum::subscribe();
        }
        if s.tap.is_some() && !s.watchdog {
            s.watchdog = true;
            let this = this.clone();
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor().timer(SPECTRUM_WATCHDOG).await;
                    let mut s = this.borrow_mut();
                    if s.tap.is_none() || s.last_render.is_none_or(|t| t.elapsed() > SPECTRUM_IDLE)
                    {
                        s.tap = None;
                        s.watchdog = false;
                        break;
                    }
                }
            })
            .detach();
        }
        s.tap.as_ref().filter(|t| t.is_active()).map(|t| t.bands())
    }
}

/// Spectrum bars: perceptual curve on levels, minimum bar height / width,
/// and the alpha range from quiet to loud.
const SPECTRUM_GAMMA: f32 = 0.85;
const SPECTRUM_MIN_H_PX: f32 = 3.0;
const SPECTRUM_MIN_W_PX: f32 = 2.0;
const SPECTRUM_ALPHA: (f32, f32) = (0.55, 0.45);

/// The audio visualizer: one mirrored, rounded bar per band, tinted along
/// `from → to`. `bands` are live levels `0..=1`; an empty slice draws the
/// resting baseline (silence / paused / no capture) — never fake motion.
/// A panel asks [`crate::slider_visualizer::external`] for its [`External`].
pub fn spectrum_bars(
    _: &External,
    bands: &[f32],
    from: Color,
    to: Color,
    palette: &MandaraPalette,
    height: f32,
    gap: f32,
) -> Div {
    let n = if bands.is_empty() {
        mandara_services::spectrum::BANDS
    } else {
        bands.len()
    };
    let rest = wash(WASH_IDLE_BAR, palette);
    div()
        .h(px(height))
        .w_full()
        .flex()
        .items_center()
        .gap(px(gap))
        .children((0..n).map(move |i| {
            let x = i as f32 / (n - 1).max(1) as f32;
            let (h, c) = match bands.get(i) {
                Some(v) => {
                    let v = v.clamp(0.0, 1.0).powf(SPECTRUM_GAMMA);
                    (
                        (v * height).max(SPECTRUM_MIN_H_PX),
                        from.mix(to, x)
                            .with_alpha(SPECTRUM_ALPHA.0 + SPECTRUM_ALPHA.1 * v),
                    )
                }
                None => (SPECTRUM_MIN_H_PX, rest),
            };
            div()
                .flex_1()
                .min_w(px(SPECTRUM_MIN_W_PX))
                .h(px(h))
                .rounded_full()
                .bg(c.hsla())
        }))
}

/// Code point of ARABIC-INDIC DIGIT ZERO (٠).
const ARABIC_INDIC_ZERO: u32 = 0x0660;

/// Converts ASCII digits to Arabic-Indic digits (٠١٢٣٤٥٦٧٨٩).
pub fn arabic_digits(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                char::from_u32(ARABIC_INDIC_ZERO + (c as u32 - '0' as u32)).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {

    /// The empty state fits the short spaces panels give it (#61): the
    /// rings and the text together never overflow, and tall spaces keep the
    /// full-size rings.
    #[test]
    fn a_narrow_graph_ends_inside_its_well() {
        for w in [30.0, 60.0, 90.0, 150.0, 400.0] {
            for cap in [1, 24, 40, 60] {
                let (col, gap) = spark_column(w, cap);
                let end = cap as f32 * (col + gap) - gap;
                assert!(col > 0.0 && (end - w).abs() < 0.01, "{cap} columns end at {end} of {w}");
            }
        }
    }

    #[test]
    fn empty_state_rings_fit_short_panels() {
        let actual_lines: f32 = [text::body(), text::body_s()]
            .into_iter()
            .map(|size| f32::from(gpui::phi().to_pixels(px(size).into(), px(size))))
            .sum();
        let text = EMPTY_GAP_PX * 2.0 + EMPTY_TITLE_GAP_PX + actual_lines;
        assert_eq!(empty_rings_px(400.0), EMPTY_RINGS_PX);
        for h in [96.0_f32, 110.0, 130.0] {
            let ring = empty_rings_px(h);
            assert!(
                ring + text <= h + 0.01 && ring <= EMPTY_RINGS_PX,
                "{h}: {ring}"
            );
        }
        assert_eq!(empty_rings_px(10.0), EMPTY_RINGS_MIN_PX);
    }

    use super::*;

    #[test]
    fn history_is_bounded_and_rate_limited() {
        let mut h = History::new(3);
        let t = Instant::now();
        assert!(h.push_every(0.2, Duration::from_secs(1), t));
        assert!(!h.push_every(0.9, Duration::from_secs(1), t + Duration::from_millis(500)));
        for (i, v) in [0.4, 0.6, 1.4].into_iter().enumerate() {
            assert!(h.push_every(
                v,
                Duration::from_secs(1),
                t + Duration::from_secs(i as u64 + 1)
            ));
        }
        assert_eq!(h.iter().collect::<Vec<_>>(), vec![0.4, 0.6, 1.0]);
        assert_eq!(h.peak(), 1.0);
        assert!((h.mean() - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn arabic_indic_digits() {
        assert_eq!(arabic_digits("1448"), "١٤٤٨");
        assert_eq!(arabic_digits("4 x"), "٤ x");
    }

    #[test]
    fn percent_labels_are_cached_and_clamped() {
        assert_eq!(percent_text(0.424).as_ref(), "42%");
        assert_eq!(percent_text(1.7).as_ref(), "100%");
        assert_eq!(percent_text(-0.2).as_ref(), "0%");
    }

    #[test]
    fn cached_label_formats_only_on_change() {
        let mut c = Cached::default();
        let mut calls = 0;
        for v in [3, 3, 4] {
            c.get(v, |v| {
                calls += 1;
                v.to_string()
            });
        }
        assert_eq!(calls, 2);
    }

    #[test]
    fn signal_thresholds_match_strength_bands() {
        let lit = |s: u8| 1 + SIGNAL_THRESHOLDS.iter().filter(|t| s >= **t).count();
        assert_eq!(
            [
                lit(0),
                lit(19),
                lit(20),
                lit(44),
                lit(45),
                lit(69),
                lit(70),
                lit(100)
            ],
            [1, 1, 2, 2, 3, 3, 4, 4]
        );
    }
}
