//! The animated sky behind the weather card's text.
//!
//! A frame places a few pictures ([`super::art`]): the cloud field once or
//! twice, sliding, and one small sprite per drop or flake. They are made off
//! the UI thread when a sky is first shown, belong to the card that shows
//! it, and go when the card does. Only lightning still draws paths, during
//! its flash.
//!
//! While the sky moves only its own shapes are painted again, about every
//! [`super::super::panel_fx::BEAT`] (`Window::paint_live`): the card, its
//! texts and whatever is beside it are neither laid out nor painted. A
//! lightning flash draws paths, so for its half second the card is drawn.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use gpui::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, IntoElement, PathBuilder, Pixels, RenderImage, SpriteGeometry, Styled, Task, Window, canvas, fill,
    linear_color_stop, linear_gradient, point, px, radians, size,
};
use mandara_core::ToGpui as _;
use mandara_services::Condition;
use mandara_theme::{Color, MandaraPalette};

use super::super::panel_fx::{ANGLE_DOWN_DEG, ANGLE_RIGHT_DEG, CARD_RADIUS_PX, HALF_TURN_DEG};
use super::art::{self, Bitmap, FIELD_EDGE, FIELD_H, FIELD_W, Field, smooth};

/// Scene time used when animation is off (a pleasant still frame), s.
const STILL_TIME_S: f32 = 2.0;
/// The clock starts over after this long, so that it keeps its precision
/// (a day of seconds no longer tells two frames apart), s.
const CLOCK_WRAP_S: f64 = 7200.0;
/// Pictures fade in over this long once they are made, s.
const FADE_IN_S: f32 = 0.35;
/// Sun and moon: place as fractions of the scene, and radius (px at a 180 px
/// hero, as every size here).
const BODY: (f32, f32) = (0.80, 0.33);
const SUN_R_PX: f32 = 15.0;
const MOON_R_PX: f32 = 23.0;
/// Around the sun, as multiples of its radius: far glow, beams, near glow.
const SUN_GLOW: (f32, f32) = (13.0, 0.80);
const SUN_BEAMS: (f32, f32) = (9.0, 0.55);
const SUN_NEAR: (f32, f32) = (4.0, 1.0);
/// The blinding middle, inside a brim that melts into the glow.
const SUN_CORE: f32 = 0.52;
const SUN_BRIM: f32 = 1.9;
const SUN_BEAM_SPIN: f32 = 0.012;
const SUN_BREATH: (f32, f32) = (0.05, 0.7);
/// Reflections in the lens: how far past the middle, radius, alpha.
const LENS: [(f32, f32, f32); 3] = [(0.62, 0.55, 0.07), (1.05, 0.30, 0.10), (1.42, 0.95, 0.05)];
const MOON_GLOW: (f32, f32) = (7.0, 0.42);
/// Stars: count, band height, radius, alpha and twinkle.
const STARS: u32 = 44;
const STAR_BAND: f32 = 0.85;
const STAR_R_PX: (f32, f32) = (0.45, 0.85);
const STAR_ALPHA: (f32, f32) = (0.30, 0.65);
const STAR_TWINKLE: (f32, f32, f32) = (0.6, 2.4, 0.35);
/// Rain by distance, far to near.
const RAIN: [Drops; 3] = [
    Drops { count: 34, len: 9.0, speed: 250.0, alpha: 0.30 },
    Drops { count: 26, len: 17.0, speed: 420.0, alpha: 0.42 },
    Drops { count: 12, len: 31.0, speed: 660.0, alpha: 0.50 },
];
/// Drizzle keeps this much of the drops, their length and their speed.
const DRIZZLE: (f32, f32, f32) = (0.6, 0.62, 0.55);
/// How far a drop moves sideways per px it falls.
const RAIN_SLANT: f32 = 0.25;
/// Glints where drops land: count, seconds each, size and alpha.
const SPLASHES: u32 = 9;
const SPLASH_S: f32 = 0.55;
const SPLASH_PX: (f32, f32) = (11.0, 1.2);
const SPLASH_ALPHA: f32 = 0.34;
/// Snow by distance, far to near; the near ones are out of focus.
const SNOW: [Flakes; 3] = [
    Flakes { count: 34, r: (0.9, 0.7), speed: 15.0, sway: 5.0, alpha: 0.75 },
    Flakes { count: 20, r: (1.8, 1.1), speed: 26.0, sway: 9.0, alpha: 0.85 },
    Flakes { count: 7, r: (4.5, 3.5), speed: 44.0, sway: 16.0, alpha: 0.38 },
];
const SNOW_SWAY_RATE: (f32, f32) = (0.5, 0.9);
/// Lightning: seconds between strikes, the flash's length, its pulses
/// `(start, strength, decay)`; every so many strikes stay inside the clouds.
const STRIKE_EVERY_S: f32 = 5.3;
const STRIKE_S: f32 = 0.5;
const STRIKE_PULSES: [(f32, f32, f32); 3] = [(0.0, 0.75, 22.0), (0.10, 1.0, 13.0), (0.27, 0.5, 16.0)];
const STRIKE_HIDDEN: u32 = 3;
const BOLT_STEPS: u32 = 13;
const BOLT_SPAN: (f32, f32) = (0.24, 0.95);
/// The bolt's glow and its core: width and alpha.
const BOLT_INKS: [(f32, f32); 2] = [(6.5, 0.22), (1.5, 0.96)];
/// Darkens the text's side of the sky: how much, how far it stays so dark
/// and where it ends (shares of the width). White words keep their contrast
/// on a white cloud.
const SCRIM: (f32, f32, f32) = (0.66, 0.26, 0.66);
/// Haze over the ground in rain and snow.
const HAZE: (f32, f32) = (0.55, 0.42);
/// Sky gradient tint toward the theme accent (top, bottom).
const SKY_TINT: (f32, f32) = (0.1, 0.08);

struct Drops {
    count: u32,
    len: f32,
    speed: f32,
    alpha: f32,
}

struct Flakes {
    count: u32,
    r: (f32, f32),
    speed: f32,
    sway: f32,
    alpha: f32,
}

/// One pass of the cloud field: its height and top as fractions of the
/// scene, px it drifts per second, where it starts and how solid it is.
struct Pass {
    height: f32,
    top: f32,
    drift: f32,
    phase: f32,
    alpha: f32,
}

const fn pass(height: f32, top: f32, drift: f32, phase: f32, alpha: f32) -> Pass {
    Pass { height, top, drift, phase, alpha }
}

/// The field and its passes for a sky, back to front.
fn passes(condition: Condition, day: bool) -> (Field, &'static [Pass]) {
    const WISPS: &[Pass] = &[pass(1.0, 0.0, 2.4, 0.42, 0.85)];
    const MILKY_WAY: &[Pass] = &[pass(1.0, -0.12, 0.5, 0.2, 0.20)];
    const HEAPS: &[Pass] = &[pass(0.55, 0.16, 2.2, 0.36, 0.80), pass(1.02, 0.10, 5.0, 0.30, 1.0)];
    const COVER: &[Pass] = &[pass(1.12, -0.02, 3.4, 0.0, 1.0), pass(0.86, 0.02, 6.2, 0.47, 0.40)];
    const STORM: &[Pass] = &[pass(1.20, -0.03, 4.6, 0.1, 1.0), pass(0.90, 0.0, 8.6, 0.55, 0.45)];
    const MIST: &[Pass] = &[pass(1.0, -0.10, -4.0, 0.2, 0.95), pass(1.15, 0.05, 8.0, 0.6, 1.0)];
    match condition {
        Condition::Clear if day => (Field::Wisps, WISPS),
        Condition::Clear => (Field::Mist, MILKY_WAY),
        Condition::PartlyCloudy => (Field::Heaps, HEAPS),
        Condition::Cloudy | Condition::Snow => (Field::Cover, COVER),
        Condition::Fog => (Field::Mist, MIST),
        Condition::Drizzle | Condition::Rain | Condition::Thunder => (Field::Storm, STORM),
    }
}

/// The clouds' lit and shaded colors.
fn cloud_inks(condition: Condition, day: bool) -> (&'static str, &'static str) {
    match (condition, day) {
        (Condition::Clear, true) => ("#ffffff", "#dfeaf6"),
        (Condition::Clear, false) => ("#a9b2ec", "#4a4f96"),
        (Condition::PartlyCloudy, true) => ("#ffffff", "#a9bcd6"),
        (Condition::PartlyCloudy, false) => ("#6f7aa0", "#161c36"),
        (Condition::Cloudy, true) => ("#dde3ea", "#6f7f95"),
        (Condition::Cloudy, false) => ("#525c72", "#171c2a"),
        (Condition::Fog, true) => ("#eef0f3", "#aab1bc"),
        (Condition::Fog, false) => ("#6b7280", "#2c313c"),
        (Condition::Drizzle, true) => ("#aab6c5", "#54647a"),
        (Condition::Rain, true) => ("#8f9cae", "#36435a"),
        (Condition::Drizzle | Condition::Rain, false) => ("#465169", "#10151f"),
        (Condition::Thunder, _) => ("#6d6990", "#17152a"),
        (Condition::Snow, true) => ("#f2f6fb", "#92a6bf"),
        (Condition::Snow, false) => ("#7685a0", "#26344a"),
    }
}

/// `(top, bottom)` sky colors, tinted toward the theme's primary.
fn sky(condition: Condition, day: bool, palette: &MandaraPalette) -> (Color, Color) {
    let (a, b) = match (condition, day) {
        (Condition::Clear, true) => ("#1f6cc0", "#8cc6ee"),
        (Condition::Clear, false) => ("#070c22", "#2a2a5e"),
        (Condition::PartlyCloudy, true) => ("#2f76bd", "#a3cbe8"),
        (Condition::PartlyCloudy, false) => ("#0c122b", "#343b66"),
        (Condition::Cloudy, true) => ("#66788d", "#a6b2c0"),
        (Condition::Cloudy, false) => ("#1a2030", "#3a4151"),
        (Condition::Fog, true) => ("#878f9c", "#c0c5cd"),
        (Condition::Fog, false) => ("#252933", "#4b505b"),
        (Condition::Drizzle | Condition::Rain, true) => ("#465a71", "#7e90a4"),
        (Condition::Drizzle | Condition::Rain, false) => ("#121926", "#2e3848"),
        (Condition::Thunder, _) => ("#24213a", "#4a4365"),
        (Condition::Snow, true) => ("#7d9aba", "#d3e0ec"),
        (Condition::Snow, false) => ("#1c293c", "#45576f"),
    };
    (Color::hex(a).mix(palette.primary, SKY_TINT.0), Color::hex(b).mix(palette.primary, SKY_TINT.1))
}

/// The scene's fixed inks, parsed from hex once instead of per frame.
struct Ink {
    white: Color,
    star_warm: Color,
    star_cool: Color,
    sun: Color,
    drop: Color,
    flash: Color,
    bolt: Color,
    dark: Color,
}

fn ink() -> &'static Ink {
    static INK: OnceLock<Ink> = OnceLock::new();
    INK.get_or_init(|| Ink {
        white: Color::hex("#ffffff"),
        star_warm: Color::hex("#ffe3c2"),
        star_cool: Color::hex("#cfdcff"),
        sun: Color::hex("#fffdf4"),
        drop: Color::hex("#d8e8ff"),
        flash: Color::hex("#dcd8ff"),
        bolt: Color::hex("#fbf8ff"),
        dark: Color::hex("#0a1424"),
    })
}

// ── Pictures ─────────────────────────────────────────────────────────────

/// What a sky's pictures depend on.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
struct Kind {
    condition: Condition,
    day: bool,
    rtl: bool,
}

/// The pictures of one sky, only those it shows.
struct Pictures {
    kind: Kind,
    field: Arc<RenderImage>,
    /// Around the sun, the moon or a strike.
    glow: Option<Arc<RenderImage>>,
    beams: Option<Arc<RenderImage>>,
    moon: Option<Arc<RenderImage>>,
    /// A raindrop or a snowflake.
    falling: Option<Arc<RenderImage>>,
    since: Instant,
}

impl Pictures {
    fn make(kind: Kind) -> Option<Made> {
        let rgb = |hex: &str| {
            let c = Color::hex(hex).to_rgba8();
            [f32::from(c[0]) / 255.0, f32::from(c[1]) / 255.0, f32::from(c[2]) / 255.0]
        };
        let (field, _) = passes(kind.condition, kind.day);
        let (lit, shade) = cloud_inks(kind.condition, kind.day);
        let open = matches!(kind.condition, Condition::Clear | Condition::PartlyCloudy);
        let glow = match (kind.condition, kind.day) {
            (Condition::Thunder, _) => Some("#e2ddff"),
            (_, true) if open => Some("#fff3cf"),
            (_, false) if open => Some("#c9d3f2"),
            _ => None,
        };
        let falling = match kind.condition {
            Condition::Drizzle | Condition::Rain | Condition::Thunder => Some(art::streak(rgb("#dbe9ff"), RAIN_SLANT)),
            Condition::Snow => Some(art::flake(rgb("#ffffff"))),
            _ => None,
        };
        Some(Made {
            field: image(art::clouds(field, rgb(lit), rgb(shade), kind.rtl))?,
            glow: glow.and_then(|c| image(art::glow(rgb(c)))),
            beams: (open && kind.day).then(|| image(art::beams(rgb("#fff6dc")))).flatten(),
            moon: (open && !kind.day).then(|| image(art::moon())).flatten(),
            falling: falling.and_then(image),
        })
    }

    fn all(&self) -> impl Iterator<Item = Arc<RenderImage>> {
        [Some(&self.field), self.glow.as_ref(), self.beams.as_ref(), self.moon.as_ref(), self.falling.as_ref()].into_iter().flatten().cloned()
    }
}

/// [`Pictures`] as they leave the background thread.
struct Made {
    field: Arc<RenderImage>,
    glow: Option<Arc<RenderImage>>,
    beams: Option<Arc<RenderImage>>,
    moon: Option<Arc<RenderImage>>,
    falling: Option<Arc<RenderImage>>,
}

fn image(b: Bitmap) -> Option<Arc<RenderImage>> {
    // GPUI's images are BGRA in an RGBA buffer.
    let buffer = image::RgbaImage::from_raw(b.width, b.height, b.bgra)?;
    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buffer)])))
}

/// The pictures of the sky a card shows. The card's window keeps it for as
/// long as the card is on screen; without it the pictures are let go.
pub(super) struct Sky {
    shown: Option<Rc<Pictures>>,
    making: Option<(Kind, Task<()>)>,
}

impl Sky {
    /// This card's sky. Call while rendering it.
    pub(super) fn of(key: &'static str, window: &mut Window, cx: &mut App) -> Entity<Self> {
        window.use_keyed_state(key, cx, |_, cx| {
            cx.on_release(|sky: &mut Self, cx| sky.let_go(cx)).detach();
            Self { shown: None, making: None }
        })
    }

    fn let_go(&mut self, cx: &mut App) {
        self.making = None;
        if let Some(old) = self.shown.take() {
            for picture in old.all() {
                cx.drop_image(picture, None);
            }
            drop(old);
            mandara_services::memory::request_trim();
        }
    }

    /// The pictures for `kind`, or the last ones until those are made.
    fn pictures(&mut self, kind: Kind, cx: &mut Context<Self>) -> Option<Rc<Pictures>> {
        let current = self.shown.as_ref().is_some_and(|p| p.kind == kind);
        if current {
            // The sky changed back before the other's pictures were ready.
            self.making = None;
        } else if self.making.as_ref().is_none_or(|(k, _)| *k != kind) {
            let task = cx.spawn(async move |this, cx| {
                let made = cx.background_spawn(async move { Pictures::make(kind) }).await;
                let _ = this.update(cx, |sky, cx| {
                    let making = sky.making.take();
                    if let Some(Made { field, glow, beams, moon, falling }) = made {
                        sky.let_go(cx);
                        sky.shown = Some(Rc::new(Pictures { kind, field, glow, beams, moon, falling, since: Instant::now() }));
                    }
                    cx.notify();
                    // Last: this is the task itself.
                    drop(making);
                });
            });
            self.making = Some((kind, task));
        }
        self.shown.clone()
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────

fn clock() -> f32 {
    static START: OnceLock<Instant> = OnceLock::new();
    (START.get_or_init(Instant::now).elapsed().as_secs_f64() % CLOCK_WRAP_S) as f32
}

/// Deterministic pseudo-random in `0..1` for particle `i`, channel `k`.
fn rand(i: u32, k: u32) -> f32 {
    /// Hash multipliers / resolution.
    const HASH: [u32; 3] = [0x9E37_79B9, 0x85EB_CA6B, 0x2C1B_3C6D];
    const RESOLUTION: u32 = 10_000;
    let mut x = i.wrapping_mul(HASH[0]) ^ k.wrapping_mul(HASH[1]);
    x ^= x >> 15;
    x = x.wrapping_mul(HASH[2]);
    x ^= x >> 12;
    (x % RESOLUTION) as f32 / RESOLUTION as f32
}

/// Where the scene is, its scale and its moment.
struct Stage {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    t: f32,
    rtl: bool,
}

impl Stage {
    fn bounds(&self) -> Bounds<Pixels> {
        rect(self.x, self.y, self.w, self.h)
    }

    /// The sun's or the moon's middle, at the reading end, clear of the text.
    fn body(&self) -> (f32, f32) {
        (self.x + sky_x(self.w * BODY.0, self.w, self.rtl), self.y + self.h * BODY.1)
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Where `x` px from the reading start of a `w` px wide sky lands from its
/// left edge: the art sits at the reading end, opposite the text.
fn sky_x(x: f32, w: f32, rtl: bool) -> f32 {
    if rtl { w - x } else { x }
}

fn circle(window: &mut Window, x: f32, y: f32, r: f32, color: Color) {
    window.paint_quad(fill(rect(x - r, y - r, r * 2.0, r * 2.0), color.hsla()).corner_radii(px(r)));
}

/// A picture at `at`, faded to `alpha`.
fn place(window: &mut Window, picture: &Arc<RenderImage>, at: Bounds<Pixels>, alpha: f32) {
    window.with_element_opacity(Some(alpha), |window| {
        // Only an atlas that is full refuses; the scene goes without it.
        let _ = window.paint_image(at, at, Default::default(), picture.clone(), 0, false);
    });
}

fn centered(window: &mut Window, picture: &Arc<RenderImage>, (x, y): (f32, f32), side: f32, alpha: f32) {
    place(window, picture, rect(x - side / 2.0, y - side / 2.0, side, side), alpha);
}

/// Where the copies of a field `width` wide start so that they cover a sky
/// from 0 to `w`, `slid` px along. As many wherever they have drifted, so
/// that the sky can move without its card being drawn again.
fn copies(slid: f32, width: f32, w: f32) -> impl Iterator<Item = f32> {
    let first = slid.rem_euclid(width) - width;
    let count = (w / width).ceil().max(1.0) as u32 + 1;
    (0..count).map(move |i| first + i as f32 * width)
}

fn clouds(window: &mut Window, s: &Stage, field: &Arc<RenderImage>, passes: &[Pass], fade: f32) {
    window.paint_layer(s.bounds(), |window| {
        for p in passes {
            let height = s.h * p.height;
            let width = height * FIELD_W as f32 / FIELD_H as f32;
            let texel = height / FIELD_H as f32 * FIELD_EDGE as f32;
            let toward = if s.rtl { -1.0 } else { 1.0 };
            for x in copies(toward * (s.t * p.drift * s.scale + p.phase * width), width, s.w) {
                let shown = rect(s.x + x, s.y + s.h * p.top, width, height);
                let whole = rect(s.x + x - texel, s.y + s.h * p.top - texel, width + texel * 2.0, height + texel * 2.0);
                window.with_element_opacity(Some(p.alpha * fade), |window| {
                    let _ = window.paint_image(shown, whole, Default::default(), field.clone(), 0, false);
                });
            }
        }
    });
}

fn sun(window: &mut Window, s: &Stage, p: &Pictures, fade: f32) {
    let (x, y) = s.body();
    let r = SUN_R_PX * s.scale;
    let breath = 1.0 + SUN_BREATH.0 * (s.t * SUN_BREATH.1).sin();
    if let Some(glow) = &p.glow {
        window.paint_layer(s.bounds(), |window| centered(window, glow, (x, y), r * SUN_GLOW.0 * 2.0, SUN_GLOW.1 * breath.min(1.0) * fade));
    }
    if let Some(beams) = &p.beams {
        let turn = SpriteGeometry::rotated(radians(s.t * SUN_BEAM_SPIN * TAU), point(px(x), px(y)));
        window.paint_layer(s.bounds(), |window| window.with_sprite_geometry(turn, |window| centered(window, beams, (x, y), r * SUN_BEAMS.0 * breath, SUN_BEAMS.1 * fade)));
    }
    if let Some(glow) = &p.glow {
        window.paint_layer(s.bounds(), |window| centered(window, glow, (x, y), r * SUN_NEAR.0 * 2.0, SUN_NEAR.1 * fade));
    }
    window.paint_layer(s.bounds(), |window| {
        let blinding = ink().sun.with_alpha(fade).hsla();
        let core = rect(x - r * SUN_CORE, y - r * SUN_CORE, r * SUN_CORE * 2.0, r * SUN_CORE * 2.0);
        window.paint_drop_shadows(core, px(r).into(), &[gpui::BoxShadow { color: blinding, offset: point(px(0.0), px(0.0)), blur_radius: px(r * 0.8), spread_radius: px(r * (SUN_BRIM - 1.0) * SUN_CORE), inset: false }]);
        circle(window, x, y, r * SUN_CORE, ink().sun.with_alpha(fade));
    });
}

/// The sun's reflections in the lens, on the line through the middle.
fn lens(window: &mut Window, s: &Stage, fade: f32) {
    let (x, y) = s.body();
    let (mx, my) = (s.x + s.w / 2.0, s.y + s.h / 2.0);
    window.paint_layer(s.bounds(), |window| {
        for (at, r, alpha) in LENS {
            circle(window, x + (mx - x) * at * 2.0, y + (my - y) * at * 2.0, SUN_R_PX * s.scale * r, ink().sun.with_alpha(alpha * fade));
        }
    });
}

fn stars(window: &mut Window, s: &Stage) {
    let ink = ink();
    window.paint_layer(s.bounds(), |window| {
        for i in 0..STARS {
            let tone = match i % 5 {
                0 => ink.star_warm,
                1 | 2 => ink.star_cool,
                _ => ink.white,
            };
            // Most are faint; a few are bright.
            let bright = rand(i, 5).powi(4);
            let wave = (s.t * (STAR_TWINKLE.0 + rand(i, 3) * STAR_TWINKLE.1) + rand(i, 4) * TAU).sin();
            let alpha = (STAR_ALPHA.0 + STAR_ALPHA.1 * bright) * (1.0 - STAR_TWINKLE.2 * (0.5 + 0.5 * wave));
            circle(window, s.x + rand(i, 1) * s.w, s.y + rand(i, 2) * s.h * STAR_BAND, STAR_R_PX.0 + bright * STAR_R_PX.1, tone.with_alpha(alpha));
        }
    });
}

fn moon(window: &mut Window, s: &Stage, p: &Pictures, fade: f32) {
    let r = MOON_R_PX * s.scale;
    if let Some(glow) = &p.glow {
        window.paint_layer(s.bounds(), |window| centered(window, glow, s.body(), r * MOON_GLOW.0, MOON_GLOW.1 * fade));
    }
    if let Some(moon) = &p.moon {
        window.paint_layer(s.bounds(), |window| centered(window, moon, s.body(), r * 2.0, fade));
    }
}

fn rain(window: &mut Window, s: &Stage, streak: &Arc<RenderImage>, heavy: bool, fade: f32) {
    let (many, long, fast) = if heavy { (1.0, 1.0, 1.0) } else { DRIZZLE };
    window.paint_layer(s.bounds(), |window| {
        for (depth, drops) in RAIN.iter().enumerate() {
            let channel = depth as u32 * 8;
            for i in 0..(drops.count as f32 * many) as u32 {
                let len = drops.len * long * s.scale * (0.8 + rand(i, channel + 1) * 0.4);
                let speed = drops.speed * fast * s.scale * (0.85 + rand(i, channel + 2) * 0.3);
                let span = s.h + len;
                let y = (rand(i, channel + 3) * span + s.t * speed) % span - len;
                let x = rand(i, channel + 4) * (s.w + s.h * RAIN_SLANT) - y * RAIN_SLANT;
                // The picture is a third as wide as it is tall.
                place(window, streak, rect(s.x + x, s.y + y, len / 3.0, len), drops.alpha * (0.7 + rand(i, channel + 5) * 0.3) * fade);
            }
        }
    });
}

/// Glints spreading along the wet ground.
fn splashes(window: &mut Window, s: &Stage, heavy: bool, fade: f32) {
    let ink = ink().drop;
    window.paint_layer(s.bounds(), |window| {
        for i in 0..if heavy { SPLASHES } else { SPLASHES / 2 } {
            let life = s.t / SPLASH_S + rand(i, 40);
            // Each time somewhere else.
            let (turn, at) = (life as u32, life.fract());
            let (w, h) = (SPLASH_PX.0 * s.scale * at.sqrt(), SPLASH_PX.1 * s.scale);
            let x = s.x + rand(turn.wrapping_mul(31) + i, 41) * s.w;
            let y = s.y + s.h * (0.90 + rand(turn.wrapping_mul(31) + i, 42) * 0.08);
            let color = ink.with_alpha(SPLASH_ALPHA * (1.0 - at) * fade).hsla();
            window.paint_quad(fill(rect(x - w / 2.0, y - h / 2.0, w, h), color).corner_radii(px(h / 2.0)));
        }
    });
}

fn snow(window: &mut Window, s: &Stage, flake: &Arc<RenderImage>, fade: f32) {
    window.paint_layer(s.bounds(), |window| {
        for (depth, flakes) in SNOW.iter().enumerate() {
            let channel = depth as u32 * 8;
            for i in 0..flakes.count {
                let r = (flakes.r.0 + rand(i, channel + 1) * flakes.r.1) * s.scale;
                let span = s.h + r * 2.0;
                let y = (rand(i, channel + 2) * span + s.t * flakes.speed * s.scale * (0.75 + rand(i, channel + 3) * 0.5)) % span - r;
                let sway = (s.t * (SNOW_SWAY_RATE.0 + rand(i, channel + 4) * SNOW_SWAY_RATE.1) + rand(i, channel + 5) * TAU).sin();
                let x = rand(i, channel + 6) * s.w + sway * flakes.sway * s.scale;
                centered(window, flake, (s.x + x, s.y + y), r * 2.6, flakes.alpha * fade);
            }
        }
    });
}

/// Haze between the viewer and the ground.
fn haze(window: &mut Window, s: &Stage, tone: Color) {
    let (from, alpha) = HAZE;
    let at = rect(s.x, s.y + s.h * from, s.w, s.h * (1.0 - from));
    let (clear, thick) = (tone.with_alpha(0.0), tone.with_alpha(alpha));
    let haze = fill(at, linear_gradient(ANGLE_DOWN_DEG, linear_color_stop(clear.hsla(), 0.0), linear_color_stop(thick.hsla(), 1.0)));
    window.paint_layer(s.bounds(), |window| window.paint_quad(haze));
}

/// How bright a strike is `at` seconds into it, `0..=1`.
fn flash(at: f32) -> f32 {
    if at >= STRIKE_S {
        return 0.0;
    }
    let peak = STRIKE_PULSES.iter().filter(|(start, ..)| at >= *start).map(|(start, strength, decay)| strength * (-(at - start) * decay).exp()).fold(0.0, f32::max);
    peak * (1.0 - smooth(STRIKE_S * 0.7, STRIKE_S, at))
}

/// A strike every few seconds: the clouds light up from inside and, mostly,
/// a branching bolt comes down.
fn lightning(window: &mut Window, s: &Stage, glow: Option<&Arc<RenderImage>>) {
    let strike = (s.t / STRIKE_EVERY_S) as u32;
    let power = flash(s.t % STRIKE_EVERY_S);
    if power <= 0.0 {
        return;
    }
    let ink = ink();
    window.paint_quad(fill(s.bounds(), ink.flash.with_alpha(0.20 * power).hsla()));
    let mut x = sky_x(s.w * (0.50 + rand(strike, 1) * 0.38), s.w, s.rtl);
    let mut y = s.h * BOLT_SPAN.0;
    if let Some(glow) = glow {
        centered(window, glow, (s.x + x, s.y + y), s.h * 2.1, power);
    }
    if strike % STRIKE_HIDDEN == STRIKE_HIDDEN - 1 {
        return;
    }
    let step = s.h * (BOLT_SPAN.1 - BOLT_SPAN.0) / BOLT_STEPS as f32;
    let lean = (rand(strike, 2) - 0.5) * step * 0.9;
    let mut main = [(0.0, 0.0); BOLT_STEPS as usize + 1];
    for (k, at) in main.iter_mut().enumerate() {
        *at = (s.x + x, s.y + y);
        x += lean + (rand(strike, 10 + k as u32) - 0.5) * step * 2.1;
        y += step * (0.7 + rand(strike, 30 + k as u32) * 0.6);
    }
    for (width, alpha) in BOLT_INKS {
        let mut path = PathBuilder::stroke(px(width * s.scale));
        for (k, (x, y)) in main.iter().enumerate() {
            if k == 0 { path.move_to(point(px(*x), px(*y))) } else { path.line_to(point(px(*x), px(*y))) }
        }
        // Two branches leave it, one to each side.
        for (from, side) in [(3usize, 1.0f32), (6, -1.0)] {
            let (mut x, mut y) = main[from];
            path.move_to(point(px(x), px(y)));
            for k in 0..4 {
                x += side * step * (0.15 + rand(strike, 50 + from as u32 * 5 + k) * 0.75);
                y += step * (0.5 + rand(strike, 80 + from as u32 * 5 + k) * 0.5);
                path.line_to(point(px(x), px(y)));
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, ink.bolt.with_alpha(alpha * power.min(1.0)).hsla());
        }
    }
}

/// The text's side of the sky, a little darker.
fn scrim(window: &mut Window, s: &Stage) {
    let (alpha, held, reach) = SCRIM;
    let dark = ink().dark;
    let w = s.w * reach;
    let angle = if s.rtl { ANGLE_RIGHT_DEG + HALF_TURN_DEG } else { ANGLE_RIGHT_DEG };
    let x = if s.rtl { s.x + s.w - w } else { s.x };
    let scrim = fill(rect(x, s.y, w, s.h), linear_gradient(angle, linear_color_stop(dark.with_alpha(alpha).hsla(), held / reach), linear_color_stop(dark.with_alpha(0.0).hsla(), 1.0)));
    window.paint_layer(s.bounds(), |window| window.paint_quad(scrim));
}

/// Everything a sky is painted from but its moment.
struct Painted {
    pictures: Option<Rc<Pictures>>,
    condition: Condition,
    animate: bool,
    scale: f32,
    rtl: bool,
    flat: bool,
    ground: Color,
}

impl Painted {
    /// Whether a strike lights the sky `t` into the scene.
    fn strikes(&self, t: f32) -> bool {
        self.pictures.is_some() && self.condition == Condition::Thunder && t % STRIKE_EVERY_S < STRIKE_S
    }

    fn paint(&self, t: f32, bounds: Bounds<Pixels>, window: &mut Window) {
        let s = Stage { x: bounds.origin.x.into(), y: bounds.origin.y.into(), w: bounds.size.width.into(), h: bounds.size.height.into(), scale: self.scale, t, rtl: self.rtl };
        window.with_content_mask(Some(ContentMask::rect(bounds)), |window| {
            if let Some(p) = self.pictures.as_deref() {
                let fade = if self.animate { (p.since.elapsed().as_secs_f32() / FADE_IN_S).min(1.0) } else { 1.0 };
                let Kind { condition, day, .. } = p.kind;
                let open = matches!(condition, Condition::Clear | Condition::PartlyCloudy);
                if open && !day {
                    stars(window, &s);
                }
                let (_, passes) = passes(condition, day);
                // High clouds and the Milky Way are behind the sun and
                // the moon.
                if condition == Condition::Clear {
                    clouds(window, &s, &p.field, passes, fade);
                }
                if open {
                    if day { sun(window, &s, p, fade) } else { moon(window, &s, p, fade) }
                }
                if condition != Condition::Clear {
                    clouds(window, &s, &p.field, passes, fade);
                }
                if open && day {
                    lens(window, &s, fade);
                }
                if condition == Condition::Thunder {
                    lightning(window, &s, p.glow.as_ref());
                }
                if let Some(falling) = &p.falling {
                    if !self.flat {
                        haze(window, &s, self.ground);
                    }
                    if condition == Condition::Snow {
                        snow(window, &s, falling, fade);
                    } else {
                        let heavy = condition != Condition::Drizzle;
                        splashes(window, &s, heavy, fade);
                        rain(window, &s, falling, heavy, fade);
                    }
                }
            }
            if !self.flat {
                scrim(window, &s);
            }
        });
    }
}

/// The animated sky for a condition, filling its parent.
pub(super) fn scene(sky_of: Entity<Sky>, condition: Condition, day: bool, palette: &MandaraPalette, animate: bool, scale: f32) -> impl IntoElement {
    let (top, bottom) = sky(condition, day, palette);
    let rtl = crate::bidi::rtl();
    let flat = mandara_core::material::flat_colors();
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, cx| {
            // The sky tells its card once the pictures are there.
            let pictures = sky_of.update(cx, |sky, cx| sky.pictures(Kind { condition, day, rtl }, cx));
            let painted = Painted { condition: pictures.as_ref().map_or(condition, |p| p.kind.condition), pictures, animate, scale, rtl, flat, ground: bottom };
            if !animate {
                return painted.paint(STILL_TIME_S, bounds, window);
            }
            let now = clock();
            if painted.strikes(now) {
                painted.paint(now, bounds, window);
                return super::super::panel_fx::redraw_on_beat(window, cx);
            }
            if painted.pictures.is_none() {
                return painted.paint(now, bounds, window);
            }
            // The first moment is the one being drawn.
            let drawn = Cell::new(Some(now));
            let paint = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
                let now = drawn.take().unwrap_or_else(clock);
                let moves = !painted.strikes(now);
                if moves {
                    painted.paint(now, bounds, window);
                }
                moves
            };
            window.paint_live(bounds, super::super::panel_fx::BEAT, Rc::new(paint), cx);
        },
    )
    .absolute()
    .inset_0()
    .rounded(px(crate::style::radius(CARD_RADIUS_PX)))
    .bg(if flat { top.hsla().into() } else { linear_gradient(ANGLE_DOWN_DEG, linear_color_stop(top.hsla(), 0.0), linear_color_stop(bottom.hsla(), 1.0)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Condition; 8] = [
        Condition::Clear,
        Condition::PartlyCloudy,
        Condition::Cloudy,
        Condition::Fog,
        Condition::Drizzle,
        Condition::Rain,
        Condition::Snow,
        Condition::Thunder,
    ];

    #[test]
    fn the_sky_art_is_mirrored_opposite_the_text() {
        let w = 360.0;
        let body = w * BODY.0;
        assert_eq!(sky_x(body, w, false), body, "left to right as ever");
        assert_eq!(sky_x(body, w, true), w - body);
    }

    #[test]
    fn particle_noise_is_deterministic_and_in_range() {
        for i in 0..64 {
            for k in 0..8 {
                let v = rand(i, k);
                assert!((0.0..1.0).contains(&v));
                assert_eq!(v, rand(i, k));
            }
        }
    }

    #[test]
    fn the_clouds_cover_the_whole_sky_wherever_they_have_drifted() {
        for slid in [-5000.3, -501.0, -0.5, 0.0, 12.7, 500.9, 501.0, 90_000.0] {
            let at: Vec<f32> = copies(slid, 501.0, 388.0).collect();
            assert!(at[0] <= 0.0 && at[at.len() - 1] + 501.0 >= 388.0, "{slid}: {at:?}");
            assert!(at.windows(2).all(|p| (p[1] - p[0] - 501.0).abs() < 0.01), "no gap, no overlap");
            assert_eq!(at.len(), 2, "as many wherever they are");
        }
    }

    #[test]
    fn a_strike_flickers_and_is_over_before_the_next() {
        assert!(flash(0.0) > 0.5 && flash(0.11) > flash(0.09), "it flares up again");
        assert_eq!(flash(STRIKE_S), 0.0);
        const { assert!(STRIKE_S < STRIKE_EVERY_S) };
    }

    #[test]
    fn every_sky_gets_the_pictures_it_draws_and_no_others() {
        for condition in ALL {
            for day in [true, false] {
                let made = Pictures::make(Kind { condition, day, rtl: false }).expect("made");
                let open = matches!(condition, Condition::Clear | Condition::PartlyCloudy);
                assert_eq!(made.beams.is_some(), open && day);
                assert_eq!(made.moon.is_some(), open && !day);
                assert_eq!(made.glow.is_some(), open || condition == Condition::Thunder);
                assert_eq!(made.falling.is_some(), matches!(condition, Condition::Drizzle | Condition::Rain | Condition::Thunder | Condition::Snow));
                let bytes: usize = [Some(&made.field), made.glow.as_ref(), made.beams.as_ref(), made.moon.as_ref(), made.falling.as_ref()].into_iter().flatten().filter_map(|i| i.as_bytes(0)).map(<[u8]>::len).sum();
                assert!(bytes < 512 * 1024, "{condition:?}: {bytes} bytes of pictures");
            }
        }
    }
}
