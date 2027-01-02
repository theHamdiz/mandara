//! Pixels of the desktop background, shared by the live software renderer
//! ([`super`]) and the offscreen preview (`mandara msg wallpaper
//! render-preview`), so the preview is exactly what the desktop shows.
//!
//! Everything is in *physical* pixels of the output. The wallpaper is
//! scaled once to the output with its fill mode; the clock layer is split
//! into small planes (halo, digits, date pill, audio ring) and the depth
//! subject is cropped to where the clock layer can be under it, so a
//! per-minute redraw only touches the digits.

use std::path::Path;
use std::sync::Arc;

use image::{DynamicImage, GrayImage, RgbImage};
use mandara_config::desktop::WallpaperFill;
use mandara_config::{ClockStyle, WallpaperConfig};
use mandara_core::shm_canvas::{Frame, Patch, Rect, SCALE_DENOMINATOR, snap};
use mandara_media::picture::Rows;
use mandara_theme::Color;
use tiny_skia::{FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Transform};

use crate::desktop::{self, ClockLayout, DateLine, Ink};
use crate::lock::paint::{self as lp, Font, TextPainter};

/// Side of the downscaled copy used to pick the clock's ink.
pub const TONE_MAP_PX: u32 = 160;
/// The halo is a wide Gaussian glow: its plane is drawn this many times
/// smaller and scaled up by the compositor (`wp_viewporter`).
pub const HALO_DOWNSCALE: u32 = 8;
/// Halo geometry, as fractions of the digit size / clock block height
/// (the GPUI layer's `BoxShadow`: blur radius = Gaussian σ).
const HALO_HALF_W_EM: f32 = 1.2;
const HALO_HALF_H_BLOCK: f32 = 0.42;
const HALO_SIGMA_EM: f32 = 0.9;
/// How far (in σ) the Gaussian tail is drawn, and how far it can still be
/// seen under a depth subject (beyond ~2σ the glow is below 1/255).
const HALO_DRAW_SIGMAS: f32 = 3.0;
const HALO_VISIBLE_SIGMAS: f32 = 2.0;
/// Gaussian-integral samples per pixel (as GPUI's shadow shader).
const HALO_SAMPLES: usize = 4;
/// Slack around the digits' advance box for glyph overhang, in em.
const DIGIT_PAD_EM: f32 = 0.15;
const DIGIT_PAD_V_EM: f32 = 0.25;
/// Date pill metrics in logical px at k = 1 (as the GPUI pill).
const PILL_H: f32 = 34.0;
const PILL_PAD: f32 = 16.0;
const PILL_GAP: f32 = 10.0;
const PILL_TEXT: f32 = 14.0;
const PILL_HIJRI_GAP: f32 = 5.0;
const PILL_WEATHER_GAP: f32 = 6.0;
const PILL_ICON: f32 = 15.0;
/// Separator dot diameter and pill border, logical px (not scaled by k).
const PILL_DOT: f32 = 3.0;
const PILL_BORDER: f32 = 1.0;
const PILL_WEIGHT: u16 = 500;
const PILL_HIJRI_WEIGHT: u16 = 600;
const PILL_LABEL_OPACITY: f32 = 0.75;
/// Opacity of the pill's border and separator dots (of the ink colour).
const PILL_BORDER_ALPHA: f32 = 0.14;
const PILL_DOT_ALPHA: f32 = 0.45;
/// Audio ring: stroke widths (logical px), amplitude (fraction of the
/// radius) and opacities of the resting circle and the spectrum.
const RING_BASE_WIDTH: f32 = 1.0;
const RING_WAVE_WIDTH: f32 = 2.0;
pub const RING_AMP: f32 = 0.09;
const RING_BASE_ALPHA: f32 = 0.16;
const RING_WAVE_ALPHA: f32 = 0.5;
/// The ring with nothing over it ([`desktop::ring_arcs`]).
const WHOLE_RING: (f32, f32) = (0.0, 1.0);
/// Anti-aliasing margin around stroked shapes, logical px.
const AA_MARGIN: f32 = 2.0;
/// Viewbox of the bundled icons.
const ICON_VIEWBOX: f32 = 24.0;

// ── Background ───────────────────────────────────────────────────────────

/// A wallpaper scaled to the output, with what the clock needs from it.
pub struct Background {
    /// Opaque RGBA at the output's physical size, in the memory the
    /// compositor is given.
    pub frame: Frame,
    /// Small copy for picking the clock's ink.
    pub tone: RgbImage,
}

/// Opens a picture to be placed: its rows, asked for as RGBA when they can
/// go onto the canvas as they are.
type Opener<'a> = dyn FnMut(bool) -> Result<Rows, String> + 'a;

/// Places `img` on a `w × h` canvas for `fill` (bands in `fill_color`).
pub fn background(img: DynamicImage, fill: WallpaperFill, size: (u32, u32), fill_color: Color) -> Result<Background, String> {
    let img = Arc::new(img);
    let whole = (img.width(), img.height());
    place(whole, fill, size, fill_color, false, &mut |_| Ok(Rows::of_image(img.clone())))
}

/// Places the picture `open` gives (`iw × ih`) on a `w × h` canvas for
/// `fill`, bands in `fill_color`. `flat` takes a see-through picture's
/// colours as they are (what its display copy, a JPEG, holds).
///
/// Memory: the canvas is the only full-size buffer. Rows go onto it as they
/// are read, resampled one at a time where the sizes differ, so neither the
/// decoded picture nor a resampled copy of it exists beside it.
pub(crate) fn place((iw, ih): (u32, u32), fill: WallpaperFill, (w, h): (u32, u32), fill_color: Color, flat: bool, open: &mut Opener<'_>) -> Result<Background, String> {
    let (iw, ih) = (iw.max(1), ih.max(1));
    let whole = (0, 0, iw, ih);
    let centered = |cw: u32, ch: u32| ((w as i32 - cw as i32) / 2, (h as i32 - ch as i32) / 2);
    let mut frame = Frame::new(w, h).map_err(|e| format!("{e:#}"))?;
    // What part of the picture goes on the canvas, at which size and where.
    let (region, to, at, tiles) = match fill {
        // The display copy has the output's size already.
        WallpaperFill::Cover | WallpaperFill::Stretch if (iw, ih) == (w, h) => (whole, (w, h), (0, 0), None),
        WallpaperFill::Cover => (crate::wallpaper::cover_region((iw, ih), w, h), (w, h), (0, 0), None),
        WallpaperFill::Stretch => (whole, (w, h), (0, 0), None),
        WallpaperFill::Contain => {
            let s = (w as f32 / iw as f32).min(h as f32 / ih as f32);
            let fit = (((iw as f32 * s).round() as u32).max(1), ((ih as f32 * s).round() as u32).max(1));
            (whole, fit, centered(fit.0, fit.1), None)
        }
        WallpaperFill::Center => (whole, (iw, ih), centered(iw, ih), None),
        WallpaperFill::Tile => {
            let (cols, rows, k) = crate::wallpaper_fill::tile_grid(w as f32, h as f32, iw as f32, ih as f32);
            let tile = (((iw as f32 * k).round() as u32).max(1), ((ih as f32 * k).round() as u32).max(1));
            (whole, tile, (0, 0), Some((cols, rows)))
        }
    };
    let covers = at.0 <= 0 && at.1 <= 0 && at.0 + to.0 as i32 >= w as i32 && at.1 + to.1 as i32 >= h as i32;
    let inside = at.0 >= 0 && at.1 >= 0 && at.0 as u32 + to.0 <= w && at.1 as u32 + to.1 <= h;
    let direct = region == whole && to == (iw, ih) && inside;
    let mut rows = open(direct)?;
    let opaque = flat || rows.opaque();
    if !covers || !opaque {
        let [r, g, b, _] = fill_color.to_rgba8();
        for px in frame.data_mut().as_chunks_mut::<4>().0 {
            *px = [r, g, b, u8::MAX];
        }
    }
    let failed = |e: image::ImageError| e.to_string();
    if direct && rows.opaque() && rows.channels() == 4 {
        let (from, stride) = ((at.1 as usize * w as usize + at.0 as usize) * 4, w as usize * 4);
        rows.read_into(&mut frame.data_mut()[from..], stride).map_err(failed)?;
    } else {
        let (channels, data) = (rows.channels(), frame.data_mut());
        rows.fitted(region, to, |y, row| {
            let at = (at.0, at.1 + y as i32);
            match channels {
                4 if opaque => over_row::<4, true>(data, (w, h), row, at),
                4 => over_row::<4, false>(data, (w, h), row, at),
                _ => over_row::<3, true>(data, (w, h), row, at),
            }
        })
        .map_err(failed)?;
    }
    if let Some((cols, rows)) = tiles {
        repeat_tile(frame.data_mut(), (w as usize, h as usize), (to.0 as usize, to.1 as usize), (cols as usize, rows as usize));
    }
    let tone = tone_map(frame.data(), (w, h));
    Ok(Background { frame, tone })
}

/// Copies the finished tile in the top left corner of the `w × h` canvas
/// over the rest of it.
fn repeat_tile(data: &mut [u8], (w, h): (usize, usize), (tw, th): (usize, usize), (cols, rows): (usize, usize)) {
    let line = w * 4;
    for y in 0..th.min(h) {
        for col in 1..cols {
            let x = col * tw;
            if x < w {
                let from = y * line;
                data.copy_within(from..from + tw.min(w - x) * 4, from + x * 4);
            }
        }
    }
    for row in 1..rows {
        let y = row * th;
        if y < h {
            data.copy_within(0..th.min(h - y) * line, y * line);
        }
    }
}

/// One row of `N`-channel pixels (RGB or straight RGBA; `OPAQUE`: whatever
/// their alpha says) over the opaque canvas `dst` (`w × h`) from `(x, y)`
/// on, clipped.
fn over_row<const N: usize, const OPAQUE: bool>(dst: &mut [u8], (w, h): (u32, u32), row: &[u8], (x, y): (i32, i32)) {
    let src = row.as_chunks::<N>().0;
    let (x0, x1) = (x.max(0), (x + src.len() as i32).min(w as i32));
    if y < 0 || y >= h as i32 || x1 <= x0 {
        return;
    }
    let line = y as usize * w as usize;
    let out = dst[(line + x0 as usize) * 4..(line + x1 as usize) * 4].as_chunks_mut::<4>().0;
    for (d, s) in out.iter_mut().zip(&src[(x0 - x) as usize..]) {
        match if OPAQUE { u8::MAX } else { s[3] } {
            u8::MAX => *d = [s[0], s[1], s[2], u8::MAX],
            0 => {}
            a => {
                let (a, inv) = (a as u32, 255 - a as u32);
                for c in 0..3 {
                    d[c] = ((s[c] as u32 * a + d[c] as u32 * inv + 127) / 255) as u8;
                }
            }
        }
    }
}

/// Box-averaged copy at most [`TONE_MAP_PX`] on its long side.
fn tone_map(data: &[u8], (w, h): (u32, u32)) -> RgbImage {
    let k = (TONE_MAP_PX as f32 / w.max(h) as f32).min(1.0);
    let (tw, th) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    RgbImage::from_fn(tw, th, |tx, ty| {
        let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1).min(w));
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1).min(h));
        let mut sum = [0u64; 3];
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * w + x) * 4) as usize;
                for c in 0..3 {
                    sum[c] += data[i + c] as u64;
                }
            }
        }
        let n = ((x1 - x0) * (y1 - y0)).max(1) as u64;
        image::Rgb([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8])
    })
}

// ── Depth subject (layer 3) ──────────────────────────────────────────────

/// The subject's pixels (wallpaper × mask alpha, premultiplied) inside its
/// bounding box, and a small map of the aligned alpha for coverage queries.
pub struct CutSource {
    pub rect: Rect,
    /// `None` once painted: the live canvas releases the pixels (a 4K
    /// subject is ~25 MiB) and cuts them out again only for a repaint.
    pub pixmap: Option<Pixmap>,
    pub map: GrayImage,
}

impl CutSource {
    /// The same subject without its pixels (geometry and coverage map only).
    pub fn released(&self) -> Self {
        Self { rect: self.rect, pixmap: None, map: self.map.clone() }
    }
}

/// The subject's alpha at the size of a `size` background: a cover crop of
/// the wallpaper, so the mask is one too.
fn subject_alpha(mask: &Path, size: (u32, u32)) -> Result<GrayImage, String> {
    Ok(crate::depth::align(&crate::depth::load_alpha(mask)?, size, true))
}

/// Cuts the subject described by `mask` out of the scaled background.
pub fn cut_source(bg: &Frame, mask: &Path) -> Result<Option<CutSource>, String> {
    let size = (bg.width(), bg.height());
    Ok(cut_from_alpha(bg.data(), size, &subject_alpha(mask, size)?))
}

/// [`cut_source`] of an opaque covering wallpaper read from `open`
/// (`iw × ih`), with no background beside the subject: for cutting it out
/// again.
pub(crate) fn cut_reading((iw, ih): (u32, u32), (w, h): (u32, u32), mask: &Path, open: &mut Opener<'_>) -> Result<Option<CutSource>, String> {
    let alpha = subject_alpha(mask, (w, h))?;
    let Some(mut cut) = Cutter::new(&alpha) else { return Ok(None) };
    let rows = open(false)?;
    let region = if (iw, ih) == (w, h) { (0, 0, w, h) } else { crate::wallpaper::cover_region((iw, ih), w, h) };
    let channels = rows.channels();
    rows.fitted(region, (w, h), |y, row| if channels == 4 { cut.row::<4>(y, row) } else { cut.row::<3>(y, row) }).map_err(|e| e.to_string())?;
    Ok(Some(cut.done()))
}

/// Cuts the subject out of the scaled background `bg` (RGBA, `size`) with
/// `alpha` (the mask at the background's size).
pub fn cut_from_alpha(bg: &[u8], size: (u32, u32), alpha: &GrayImage) -> Option<CutSource> {
    let mut cut = Cutter::new(alpha)?;
    for (y, row) in bg.chunks_exact(size.0 as usize * 4).enumerate() {
        cut.row::<4>(y as u32, row);
    }
    Some(cut.done())
}

/// A subject being cut out of a background that comes in rows.
struct Cutter<'a> {
    alpha: &'a GrayImage,
    rect: Rect,
    pixmap: Pixmap,
}

impl<'a> Cutter<'a> {
    fn new(alpha: &'a GrayImage) -> Option<Self> {
        let (x, y, w, h) = crate::depth::alpha_bounds(alpha)?;
        Some(Self { alpha, rect: Rect::new(x as i32, y as i32, w, h), pixmap: Pixmap::new(w, h)? })
    }

    /// Row `y` of the background, opaque pixels of `N` bytes.
    fn row<const N: usize>(&mut self, y: u32, row: &[u8]) {
        let (x, w) = (self.rect.x as usize, self.rect.w as usize);
        let Some(line) = (y as usize).checked_sub(self.rect.y as usize).filter(|l| *l < self.rect.h as usize) else { return };
        let alpha = &self.alpha.as_raw()[y as usize * self.alpha.width() as usize + x..][..w];
        let out = &mut self.pixmap.data_mut()[line * w * 4..][..w * 4];
        for ((d, s), a) in out.as_chunks_mut::<4>().0.iter_mut().zip(&row.as_chunks::<N>().0[x..]).zip(alpha) {
            if *a == 0 {
                continue;
            }
            for c in 0..3 {
                d[c] = ((s[c] as u32 * *a as u32 + 127) / 255) as u8;
            }
            d[3] = *a;
        }
    }

    fn done(self) -> CutSource {
        let (w, h) = self.alpha.dimensions();
        let map_w = crate::depth::COVERAGE_MAP_W;
        let map = image::imageops::thumbnail(self.alpha, map_w, (map_w * h / w.max(1)).max(1));
        CutSource { rect: self.rect, pixmap: Some(self.pixmap), map }
    }
}

// ── Clock layer geometry ────────────────────────────────────────────────

/// Font family names (resolved against what is installed).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontNames {
    pub ui: String,
    pub display: String,
    pub arabic: String,
    /// Monospace (desktop widgets).
    pub mono: String,
    /// User-configured fallback families (`typography.fallback_fonts`).
    pub fallbacks: Vec<String>,
    /// Typography → Desktop widgets (the display face when unset).
    pub widgets: String,
    /// One widget's own family (`font = "custom"`); set per widget.
    pub custom: String,
    /// Scripture (Qur'anic Naskh); empty = the Arabic face.
    pub scripture: String,
    /// Hadith (Amiri); empty = the Arabic face.
    pub hadith: String,
}

impl From<&crate::fonts::Fonts> for FontNames {
    fn from(f: &crate::fonts::Fonts) -> Self {
        Self { ui: f.ui.to_string(), display: f.display.to_string(), arabic: f.arabic.to_string(), mono: f.mono.to_string(), fallbacks: f.fallbacks.clone(), widgets: f.widgets.to_string(), custom: String::new(), scripture: f.scripture.to_string(), hadith: f.hadith.to_string() }
    }
}

impl FontNames {
    /// The four Typography families, with the widgets font following the
    /// display face (tests, previews without the resolved fonts).
    pub fn new(ui: &str, display: &str, arabic: &str, mono: &str) -> Self {
        Self { ui: ui.into(), display: display.into(), arabic: arabic.into(), mono: mono.into(), fallbacks: Vec::new(), widgets: display.into(), custom: String::new(), scripture: String::new(), hadith: String::new() }
    }

    /// These names for a widget with `look`: its own family filled in.
    pub fn for_look<'a>(&'a self, look: Option<&'a mandara_config::desktop_widgets::Look>) -> WidgetFonts<'a> {
        let custom = look.map(|l| l.font_family.trim()).filter(|f| !f.is_empty()).unwrap_or(&self.widgets);
        WidgetFonts { names:self, role_override:look.map_or(Default::default(),|look|look.font), custom }
    }
}

/// Font selection for one paint pass, borrowing the scene and widget settings.
#[derive(Clone, Copy)]
pub struct WidgetFonts<'a> {
    pub(crate) names: &'a FontNames,
    pub(crate) role_override: mandara_config::desktop_widgets::FontRole,
    pub(crate) custom: &'a str,
}

/// What the clock layer shows on one output.
pub struct DecorInput<'a> {
    /// Output size in logical px and its scale ×120.
    pub logical: (f32, f32),
    pub scale120: u32,
    pub cfg: &'a WallpaperConfig,
    pub lines: &'a [String],
    pub date: Option<&'a DateLine>,
    pub ink: Ink,
    pub fonts: &'a FontNames,
    /// Edges the clock keeps clear of (the bar), logical px.
    pub safe: mandara_config::desktop_widgets::Insets,
    pub pill: Pill<'a>,
    /// The digits in two colours by turns (hours over minutes).
    pub two_tone: bool,
}

/// What the date pill is made of, and the colour of what stands on it.
#[derive(Copy, Clone, Debug)]
pub enum Pill<'a> {
    /// The clock's own ink, thinned.
    Own,
    Glass(&'a mandara_glass::Plate, Color),
    /// One solid colour.
    Flat(Color, Color),
}

impl Pill<'_> {
    /// Changes with how it looks.
    pub fn key(&self) -> ([u64; 12], [[u8; 4]; 2]) {
        match self {
            Self::Own => Default::default(),
            Self::Glass(glass, ink) => (glass.key(), [ink.to_rgba8(); 2]),
            Self::Flat(fill, ink) => (Default::default(), [fill.to_rgba8(), ink.to_rgba8()]),
        }
    }
}

impl DecorInput<'_> {
    pub fn scale(&self) -> f32 {
        self.scale120 as f32 / SCALE_DENOMINATOR as f32
    }

    pub fn layout(&self) -> ClockLayout {
        desktop::layout_in(self.logical.0, self.logical.1, self.cfg, self.safe)
    }
}

/// One element of the date pill.
#[derive(Clone, Debug, PartialEq)]
enum PillItem {
    Text { text: String, arabic: bool, opacity: f32, w: f32 },
    Dot,
    Icon(&'static str),
    Gap(f32),
}

/// Where each clock-layer plane goes (physical px, snapped to the grid).
#[derive(Clone, Debug, PartialEq)]
pub struct DecorGeometry {
    pub layout: ClockLayout,
    pub scale: f32,
    pub output: Rect,
    /// Halo plane: area and its (smaller) buffer size.
    pub halo: Rect,
    pub halo_buffer: (u32, u32),
    /// Where the halo is still visible (for the depth cut-out).
    pub halo_visible: Rect,
    pub digits: Rect,
    /// Each line's text origin (top-left, physical, absolute).
    lines: Vec<(f32, f32)>,
    pub pill: Option<Rect>,
    pill_items: Vec<PillItem>,
    pill_box: (f32, f32, f32, f32),
    pub ring: Rect,
}

/// Unpatched GPUI drew a variable font at its default instance whatever
/// weight was asked for; Mandara's vendored text system applies the `wght`
/// axis like cosmic-text does, so the desktop clock uses the requested
/// weights. `true` mimics the old GPUI look (variable faces at their
/// default weight, e.g. regular rather than bold stacked digits).
const MATCH_GPUI_VARIABLE_WEIGHTS: bool = false;

/// Faces already inspected: `(family, weight) → default weight` of a
/// variable face (`None` for a static one).
static VARIABLE_FACES: std::sync::Mutex<Vec<((String, u16), Option<u16>)>> = std::sync::Mutex::new(Vec::new());

/// Default `wght` of the face `family` / `weight` resolves to, when that
/// face is variable.
fn variable_default(text: &mut TextPainter, family: &str, weight: u16) -> Option<u16> {
    let key = (family.to_string(), weight);
    if let Ok(cache) = VARIABLE_FACES.lock()
        && let Some((_, v)) = cache.iter().find(|(k, _)| *k == key)
    {
        return *v;
    }
    let db = text.font_system().db();
    let families = [cosmic_text::fontdb::Family::Name(family)];
    let found = db
        .query(&cosmic_text::fontdb::Query { families: &families, weight: cosmic_text::fontdb::Weight(weight), ..Default::default() })
        .and_then(|id| db.with_face_data(id, sfnt_default_weight).flatten());
    if let Ok(mut cache) = VARIABLE_FACES.lock() {
        cache.push((key, found));
    }
    found
}

/// The weight GPUI would draw `family` at.
fn shown_weight(text: &mut TextPainter, family: &str, weight: u16) -> u16 {
    if MATCH_GPUI_VARIABLE_WEIGHTS { variable_default(text, family, weight).unwrap_or(weight) } else { weight }
}

/// Default of the `wght` axis of an sfnt face (`fvar`), if it has one.
fn sfnt_default_weight(data: &[u8], index: u32) -> Option<u16> {
    let be16 = |o: usize| data.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let be32 = |o: usize| data.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    // A collection (`ttcf`) lists each face's offset table.
    let base = if data.get(0..4) == Some(b"ttcf") { be32(12 + 4 * index as usize)? } else { 0 };
    let tables = be16(base + 4)?;
    let fvar = (0..tables).find_map(|i| {
        let rec = base + 12 + 16 * i;
        (data.get(rec..rec + 4) == Some(b"fvar")).then(|| be32(rec + 8)).flatten()
    })?;
    let (axes, count, size) = (be16(fvar + 4)?, be16(fvar + 8)?, be16(fvar + 10)?);
    (0..count).find_map(|i| {
        let a = fvar + axes + i * size;
        // Tag, then min / default / max as 16.16 fixed.
        (data.get(a..a + 4) == Some(b"wght")).then(|| be32(a + 8).map(|v| (v >> 16) as u16)).flatten()
    })
}

fn digit_font<'a>(style: ClockStyle, fonts: &'a FontNames, size: f32, text: &mut TextPainter) -> Font<'a> {
    let (family, weight) = match style {
        ClockStyle::Stacked => (fonts.display.as_str(), 700),
        ClockStyle::Classic => (fonts.display.as_str(), 300),
        ClockStyle::Arabic => (fonts.arabic.as_str(), 600),
    };
    Font { family, size, weight: shown_weight(text, family, weight), tabular: true, tracking: 0.0 }
}

fn pill_font<'a>(fonts: &'a FontNames, arabic: bool, size: f32, text: &mut TextPainter) -> Font<'a> {
    let (family, weight) = if arabic { (fonts.arabic.as_str(), PILL_HIJRI_WEIGHT) } else { (fonts.ui.as_str(), PILL_WEIGHT) };
    Font { family, size, weight: shown_weight(text, family, weight), tabular: true, tracking: 0.0 }
}

impl DecorGeometry {
    pub fn new(input: &DecorInput<'_>, text: &mut TextPainter) -> Self {
        let s = input.scale();
        let l = input.layout();
        let g = input.scale120;
        let output = Rect::new(0, 0, (input.logical.0 * s).round() as u32, (input.logical.1 * s).round() as u32);
        let (cx, cy) = (l.center.0 * s, l.center.1 * s);
        let px = |v: f32| v * s;

        // Halo: GPUI's blurred rounded box around the digits.
        let (hw, hh, sigma) = (px(l.size * HALO_HALF_W_EM), px(l.block_h * HALO_HALF_H_BLOCK), px(l.size * HALO_SIGMA_EM));
        let around = |sigmas: f32| snap(Rect::from_edges(cx - hw - sigmas * sigma, cy - hh - sigmas * sigma, cx + hw + sigmas * sigma, cy + hh + sigmas * sigma), g).intersect(&output);
        let halo = around(HALO_DRAW_SIGMAS);
        let halo_visible = around(HALO_VISIBLE_SIGMAS);
        let halo_buffer = (halo.w.div_ceil(HALO_DOWNSCALE).max(1), halo.h.div_ceil(HALO_DOWNSCALE).max(1));

        // Digits, one centred line each.
        let font = digit_font(input.cfg.clock_style, input.fonts, px(l.size), text);
        let block_top = cy - px(l.block_h) / 2.0;
        let mut lines = Vec::new();
        let mut max_w: f32 = 0.0;
        for (i, line) in input.lines.iter().enumerate() {
            let (w, lh) = text.measure(line, &font);
            let top = block_top + i as f32 * px(l.line_h) + (px(l.line_h) - lh) / 2.0;
            lines.push((cx - w / 2.0, top));
            max_w = max_w.max(w);
        }
        let (pad, vpad) = (px(l.size * DIGIT_PAD_EM), px(l.size * DIGIT_PAD_V_EM));
        let digits = snap(Rect::from_edges(cx - max_w / 2.0 - pad, block_top - vpad, cx + max_w / 2.0 + pad, block_top + px(l.block_h) + vpad), g).intersect(&output);

        // Date pill: measured items, centred under the clock.
        let mut pill_items = Vec::new();
        let mut pill = None;
        let mut pill_box = (0.0, 0.0, 0.0, 0.0);
        if let Some(d) = input.date.filter(|d| !d.is_empty()) {
            let k = l.k;
            let size = px(PILL_TEXT * k);
            let mut measure = |t: &str, arabic: bool| {
                let font = pill_font(input.fonts, arabic, size, text);
                text.measure(t, &font).0
            };
            let txt = |t: &str, arabic: bool, opacity: f32, m: &mut dyn FnMut(&str, bool) -> f32| PillItem::Text { text: t.to_string(), arabic, opacity, w: m(t, arabic) };
            // Each part after the first is set off by a dot.
            let dot = |items: &mut Vec<PillItem>| {
                if !items.is_empty() {
                    items.push(PillItem::Gap(px(PILL_GAP * k)));
                    items.push(PillItem::Dot);
                    items.push(PillItem::Gap(px(PILL_GAP * k)));
                }
            };
            if !d.gregorian.is_empty() {
                pill_items.push(txt(&d.gregorian, false, 1.0, &mut measure));
            }
            if !d.hijri_ar.1.is_empty() {
                dot(&mut pill_items);
                // Day, month, year in reading order. Arabic among a
                // left-to-right pill's parts still reads from the right.
                let (day, month, year) = &d.hijri_ar;
                let parts = if d.hijri_arabic && !d.rtl { [year, month, day] } else { [day, month, year] };
                for (i, part) in parts.into_iter().enumerate() {
                    if i > 0 {
                        pill_items.push(PillItem::Gap(px(PILL_HIJRI_GAP * k)));
                    }
                    pill_items.push(txt(part, d.hijri_arabic, 1.0, &mut measure));
                }
            }
            if let Some((icon, temp, label)) = &d.weather {
                dot(&mut pill_items);
                pill_items.push(PillItem::Icon(icon));
                pill_items.push(PillItem::Gap(px(PILL_WEATHER_GAP * k)));
                pill_items.push(txt(temp, false, 1.0, &mut measure));
                pill_items.push(PillItem::Gap(px(PILL_WEATHER_GAP * k)));
                pill_items.push(txt(label, false, PILL_LABEL_OPACITY, &mut measure));
            }
            // Drawn from the left, so the first part ends up at the right.
            if d.rtl {
                pill_items.reverse();
            }
            let inner: f32 = pill_items
                .iter()
                .map(|i| match i {
                    PillItem::Text { w, .. } => *w,
                    PillItem::Dot => px(PILL_DOT),
                    PillItem::Icon(_) => px(PILL_ICON * k),
                    PillItem::Gap(g) => *g,
                })
                .sum();
            let (w, h) = (inner + 2.0 * px(PILL_PAD * k), px(PILL_H * k));
            pill_box = (cx - w / 2.0, px(l.pill_top), w, h);
            let r = snap(Rect::from_edges(pill_box.0 - px(AA_MARGIN), pill_box.1 - px(AA_MARGIN), pill_box.0 + w + px(AA_MARGIN), pill_box.1 + h + px(AA_MARGIN)), g).intersect(&output);
            pill = (!r.is_empty()).then_some(r);
        }

        // Audio ring: the breathing circle at full amplitude.
        let reach = px(l.ring_r * (1.0 + RING_AMP) + RING_WAVE_WIDTH + AA_MARGIN);
        let ring = snap(Rect::from_edges(cx - reach, cy - reach, cx + reach, cy + reach), g).intersect(&output);

        Self { layout: l, scale: s, output, halo, halo_buffer, halo_visible, digits, lines, pill, pill_items, pill_box, ring }
    }

    /// The pill's box as fractions of the output (coverage queries).
    pub fn pill_fraction(&self) -> (f32, f32, f32, f32) {
        let (w, h) = (self.output.w.max(1) as f32, self.output.h.max(1) as f32);
        let b = self.pill_box;
        (b.0 / w, b.1 / h, (b.0 + b.2) / w, (b.1 + b.3) / h)
    }

    /// The digits' box as fractions of the output (coverage queries).
    pub fn digits_fraction(&self, style: ClockStyle) -> (f32, f32, f32, f32) {
        let (lw, lh) = (self.output.w.max(1) as f32 / self.scale, self.output.h.max(1) as f32 / self.scale);
        let b = desktop::digit_box(&self.layout, style);
        (b.0 / lw, b.1 / lh, b.2 / lw, b.3 / lh)
    }

    /// Everything the clock layer can draw over (where a depth subject must
    /// be redrawn on top): halo, digits, the pill when it sits below the
    /// subject, and the ring when it is enabled.
    pub fn reach(&self, pill_below: bool, ring: bool) -> Rect {
        let mut r = self.halo_visible.union(&self.digits);
        if pill_below && let Some(p) = self.pill {
            r = r.union(&p);
        }
        if ring {
            r = r.union(&self.ring);
        }
        r
    }
}

// ── Clock layer painters ────────────────────────────────────────────────

fn gaussian(x: f32, sigma: f32) -> f32 {
    (-(x * x) / (2.0 * sigma * sigma)).exp() / ((2.0 * std::f32::consts::PI).sqrt() * sigma)
}

/// Abramowitz–Stegun style approximation.
fn erf(v: f32) -> f32 {
    let (s, a) = (v.signum(), v.abs());
    let r1 = 1.0 + (0.278_393 + (0.230_389 + (0.000_972 + 0.078_108 * a) * a) * a) * a;
    let r2 = r1 * r1;
    s - s / (r2 * r2)
}

fn blur_along_x(x: f32, y: f32, sigma: f32, corner: f32, half: (f32, f32)) -> f32 {
    let delta = (half.1 - corner - y.abs()).min(0.0);
    let curved = half.0 - corner + (corner * corner - delta * delta).max(0.0).sqrt();
    let k = std::f32::consts::FRAC_1_SQRT_2 / sigma;
    let lo = 0.5 + 0.5 * erf((x - curved) * k);
    let hi = 0.5 + 0.5 * erf((x + curved) * k);
    hi - lo
}

/// Coverage of a blurred rounded box (summed along y) at `p` relative
/// to the box centre.
fn shadow_alpha(p: (f32, f32), half: (f32, f32), corner: f32, sigma: f32) -> f32 {
    let (low, high) = (p.1 - half.1, p.1 + half.1);
    let start = (-HALO_DRAW_SIGMAS * sigma).clamp(low, high);
    let end = (HALO_DRAW_SIGMAS * sigma).clamp(low, high);
    let step = (end - start) / HALO_SAMPLES as f32;
    let mut y = start + step * 0.5;
    let mut alpha = 0.0;
    for _ in 0..HALO_SAMPLES {
        alpha += blur_along_x(p.0, p.1 - y, sigma, corner, half) * gaussian(y, sigma) * step;
        y += step;
    }
    alpha
}

/// The legibility halo into its (downscaled) buffer.
pub fn paint_halo(pm: &mut PixmapMut<'_>, geo: &DecorGeometry, ink: &Ink) {
    let (s, l) = (geo.scale, &geo.layout);
    let (cx, cy) = (l.center.0 * s, l.center.1 * s);
    let half = (l.size * HALO_HALF_W_EM * s, l.block_h * HALO_HALF_H_BLOCK * s);
    let corner = (l.size * s).min(half.0).min(half.1);
    let sigma = l.size * HALO_SIGMA_EM * s;
    let (bw, bh) = (pm.width(), pm.height());
    let (fx, fy) = (geo.halo.w as f32 / bw as f32, geo.halo.h as f32 / bh as f32);
    let [r, g, b, a] = ink.halo.to_rgba8();
    let a = a as f32 / 255.0;
    let data = pm.data_mut();
    for y in 0..bh {
        let py = geo.halo.y as f32 + (y as f32 + 0.5) * fy - cy;
        for x in 0..bw {
            let px = geo.halo.x as f32 + (x as f32 + 0.5) * fx - cx;
            let cov = (shadow_alpha((px, py), half, corner, sigma) * a).clamp(0.0, 1.0);
            let i = ((y * bw + x) * 4) as usize;
            data[i] = (r as f32 * cov).round() as u8;
            data[i + 1] = (g as f32 * cov).round() as u8;
            data[i + 2] = (b as f32 * cov).round() as u8;
            data[i + 3] = (cov * 255.0).round() as u8;
        }
    }
}

/// The clock digits into the digits plane.
pub fn paint_digits(pm: &mut PixmapMut<'_>, text: &mut TextPainter, geo: &DecorGeometry, input: &DecorInput<'_>) {
    let font = digit_font(input.cfg.clock_style, input.fonts, geo.layout.size * geo.scale, text);
    let (ox, oy) = (geo.digits.x as f32, geo.digits.y as f32);
    let two_tone = input.two_tone && input.cfg.clock_style == ClockStyle::Stacked;
    for (row, (line, (x, y))) in input.lines.iter().zip(&geo.lines).enumerate() {
        if !two_tone {
            text.draw(pm, line, &font, x - ox, y - oy, input.ink.fg, 1.0);
            continue;
        }
        let count = line.chars().count();
        for (i, (at, digit)) in line.char_indices().enumerate() {
            let before = if at == 0 { 0.0 } else { text.measure(&line[..at], &font).0 };
            let accent = super::widgets::layout::takes_accent(i, count, row % 2 == 1);
            let color = if accent { input.ink.accent } else { input.ink.fg };
            text.draw(pm, &line[at..at + digit.len_utf8()], &font, x - ox + before, y - oy, color, 1.0);
        }
    }
}

/// The surface tone of the date pill.
fn pill_surface(ink: &Ink) -> Color {
    if ink.light { Color::oklch(0.1, 0.0, 0.0).with_alpha(0.2) } else { Color::oklch(1.0, 0.0, 0.0).with_alpha(0.38) }
}

/// A bundled icon at `size` px, tinted with `color`.
pub fn icon_pixmap(name: &str, size: u32, color: Color) -> Option<Pixmap> {
    let svg = crate::icons::svg_source(name)?;
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    let mut pm = Pixmap::new(size.max(1), size.max(1))?;
    let k = size as f32 / ICON_VIEWBOX;
    resvg::render(&tree, Transform::from_scale(k, k), &mut pm.as_mut());
    let [r, g, b, a] = color.to_rgba8();
    for px in pm.data_mut().as_chunks_mut::<4>().0 {
        let cov = px[3] as u32 * a as u32 / 255;
        px[0] = (r as u32 * cov / 255) as u8;
        px[1] = (g as u32 * cov / 255) as u8;
        px[2] = (b as u32 * cov / 255) as u8;
        px[3] = cov as u8;
    }
    Some(pm)
}

/// The date pill (Gregorian · Hijri · weather) into its plane.
pub fn paint_pill(pm: &mut PixmapMut<'_>, text: &mut TextPainter, geo: &DecorGeometry, input: &DecorInput<'_>) {
    let Some(rect) = geo.pill else { return };
    let (s, k) = (geo.scale, geo.layout.k);
    let mut ink = input.ink;
    let (ox, oy) = (rect.x as f32, rect.y as f32);
    let (x, y, w, h) = (geo.pill_box.0 - ox, geo.pill_box.1 - oy, geo.pill_box.2, geo.pill_box.3);
    let bw = PILL_BORDER * s;
    let body = lp::rounded_rect(x, y, w, h, h / 2.0);
    match input.pill {
        Pill::Glass(glass, text) => {
            super::glass_plate::paint(pm, glass, (ox, oy), &body, 1.0);
            ink.fg = text;
        }
        Pill::Flat(fill, text) => {
            lp::fill(pm, &body, &lp::solid(fill, 1.0));
            ink.fg = text;
        }
        Pill::Own => {
            lp::fill(pm, &body, &lp::solid(pill_surface(&ink), 1.0));
            lp::stroke(pm, &lp::rounded_rect(x + bw / 2.0, y + bw / 2.0, w - bw, h - bw, (h - bw) / 2.0), &lp::solid(ink.fg.with_alpha(PILL_BORDER_ALPHA), 1.0), bw);
        }
    }
    let size = PILL_TEXT * k * s;
    let mid = y + h / 2.0;
    let mut cx = x + PILL_PAD * k * s;
    for item in &geo.pill_items {
        match item {
            PillItem::Text { text: t, arabic, opacity, w } => {
                let font = pill_font(input.fonts, *arabic, size, text);
                let (_, lh) = text.measure(t, &font);
                text.draw(pm, t, &font, cx, mid - lh / 2.0, ink.fg, *opacity);
                cx += w;
            }
            PillItem::Dot => {
                let d = PILL_DOT * s;
                lp::fill(pm, &lp::circle(cx + d / 2.0, mid, d / 2.0), &lp::solid(ink.fg.with_alpha(PILL_DOT_ALPHA), 1.0));
                cx += d;
            }
            PillItem::Icon(name) => {
                let side = PILL_ICON * k * s;
                if let Some(icon) = icon_pixmap(name, side.round() as u32, ink.fg) {
                    pm.draw_pixmap((cx).round() as i32, (mid - side / 2.0).round() as i32, icon.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                }
                cx += side;
            }
            PillItem::Gap(g) => cx += g,
        }
    }
}

/// The audio ring (`bands` live levels, `ring` its fade `0..=1`), left out
/// under the date pill: its text shows through the pill's glass.
pub fn paint_ring(pm: &mut PixmapMut<'_>, geo: &DecorGeometry, bands: &[f32], ring: f32, accent: Color) {
    let s = geo.scale;
    let l = &geo.layout;
    let (cx, cy) = (l.center.0 * s - geo.ring.x as f32, l.center.1 * s - geo.ring.y as f32);
    let r = l.ring_r * s;
    let (left, top, w, h) = geo.pill_box;
    let pill = (w > 0.0).then_some((left - geo.ring.x as f32, top - geo.ring.y as f32, w, h));
    // Each line is filled as a band (outer contour, inner contour, even-odd)
    // instead of stroked: same pixels, a fraction of tiny-skia's stroker cost.
    let band = |r_of: &dyn Fn(f32) -> f32, width: f32| {
        let at = |t: f32, side: f32| {
            let a = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let rr = (r_of(t.rem_euclid(1.0)) + side).max(0.0);
            (cx + rr * a.cos(), cy + rr * a.sin())
        };
        let clear = desktop::RING_CLEAR * s;
        let arcs = pill.map_or_else(|| smallvec::smallvec![WHOLE_RING], |pill| desktop::ring_arcs(|t| desktop::off_pill(at(t, 0.0), pill) - clear));
        let mut pb = PathBuilder::new();
        for arc in arcs {
            for (i, t) in desktop::ring_turns(arc).enumerate() {
                let (x, y) = at(t, width / 2.0);
                if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
            }
            // The whole ring has two contours; an arc turns back at its end.
            let whole = arc == WHOLE_RING;
            if whole {
                pb.close();
            }
            for (i, t) in desktop::ring_turns(arc).rev().enumerate() {
                let (x, y) = at(t, -width / 2.0);
                if i == 0 && whole { pb.move_to(x, y) } else { pb.line_to(x, y) }
            }
            pb.close();
        }
        pb.finish()
    };
    let paint = |alpha: f32| -> Paint<'static> { lp::solid(accent.with_alpha(alpha), 1.0) };
    if let Some(p) = band(&|_| r, RING_BASE_WIDTH * s) {
        pm.fill_path(&p, &paint(RING_BASE_ALPHA * ring), FillRule::EvenOdd, Transform::identity(), None);
    }
    let amp = r * RING_AMP;
    if let Some(p) = band(&|t| desktop::ring_radius(r, bands, t, amp), RING_WAVE_WIDTH * s) {
        pm.fill_path(&p, &paint(RING_WAVE_ALPHA * ring), FillRule::EvenOdd, Transform::identity(), None);
    }
}

/// The part of the depth subject inside `rect` (absolute, physical), at
/// `opacity` (how much of the clock it may hide).
pub fn paint_cut(pm: &mut PixmapMut<'_>, cut: &CutSource, rect: Rect, opacity: f32) {
    let Some(pixels) = &cut.pixmap else { return };
    let paint = PixmapPaint { opacity: opacity.clamp(0.0, 1.0), ..PixmapPaint::default() };
    pm.draw_pixmap(cut.rect.x - rect.x, cut.rect.y - rect.y, pixels.as_ref(), &paint, Transform::identity(), None);
}

/// Something the desktop's planes are drawn onto, one over the other, the
/// way the compositor composes them.
pub trait Canvas {
    /// Draws a plane's pixels at `dest` (absolute; a smaller buffer is
    /// scaled bilinearly).
    fn compose(&mut self, plane: &Pixmap, dest: Rect, opacity: f32);
}

impl Canvas for PixmapMut<'_> {
    fn compose(&mut self, plane: &Pixmap, dest: Rect, opacity: f32) {
        let (sx, sy) = (dest.w as f32 / plane.width().max(1) as f32, dest.h as f32 / plane.height().max(1) as f32);
        let quality = if (sx - 1.0).abs() < f32::EPSILON && (sy - 1.0).abs() < f32::EPSILON { FilterQuality::Nearest } else { FilterQuality::Bilinear };
        let paint = PixmapPaint { opacity, quality, ..PixmapPaint::default() };
        self.draw_pixmap(0, 0, plane.as_ref(), &paint, Transform::from_row(sx, 0.0, 0.0, sy, dest.x as f32, dest.y as f32), None);
    }
}

/// A frame that remembers what was under everything drawn on it, so the
/// wallpaper alone comes back without a second copy of it.
pub struct Undoable<'a> {
    pub frame: &'a mut Frame,
    pub under: Vec<Patch>,
}

impl Canvas for Undoable<'_> {
    fn compose(&mut self, plane: &Pixmap, dest: Rect, opacity: f32) {
        // A scaled plane's soft edge may reach a pixel past its rectangle.
        let touched = Rect::new(dest.x - 1, dest.y - 1, dest.w + 2, dest.h + 2);
        let patch = self.frame.draw_undoably(touched, |pm, top| pm.compose(plane, Rect::new(dest.x, dest.y - top, dest.w, dest.h), opacity));
        if !patch.is_empty() {
            self.under.push(patch);
        }
    }
}

/// [`Canvas::compose`] on a pixmap.
pub fn compose(dst: &mut PixmapMut<'_>, plane: &Pixmap, dest: Rect, opacity: f32) {
    dst.compose(plane, dest, opacity);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    /// Every fill already supplies opaque pixels; the canvas root need not
    /// repeat its colour behind the wallpaper plane.
    #[test]
    fn every_wallpaper_fill_covers_the_canvas_without_a_solid_root() {
        let source = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([220, 90, 30, [0, 128, 255][(x + y) as usize % 3]]));
        for fill in [WallpaperFill::Cover, WallpaperFill::Contain, WallpaperFill::Stretch, WallpaperFill::Center, WallpaperFill::Tile] {
            for size in [(17, 9), (5, 23)] {
                let painted = background(DynamicImage::ImageRgba8(source.clone()), fill, size, Color::from_rgba8(40, 70, 110, 255)).unwrap();
                assert_eq!((painted.frame.width(), painted.frame.height()), size);
                assert!(painted.frame.data().as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255), "{fill:?} at {size:?}");
            }
        }
    }

    #[test]
    fn fills_place_the_image() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(40, 20, image::Rgba([200, 10, 10, 255])));
        let black = Color::hex("#000000");
        let cover = background(img.clone(), WallpaperFill::Cover, (30, 30), black).unwrap();
        assert!(cover.frame.data().as_chunks::<4>().0.iter().all(|p| p[0] > 190 && p[3] == 255));
        let contain = background(img.clone(), WallpaperFill::Contain, (40, 40), black).unwrap();
        let at = |pm: &Frame, x: u32, y: u32| pm.data()[((y * pm.width() + x) * 4) as usize];
        assert_eq!(at(&contain.frame, 20, 2), 0, "band above");
        assert!(at(&contain.frame, 20, 20) > 190, "image in the middle");
        let center = background(img.clone(), WallpaperFill::Center, (60, 60), black).unwrap();
        assert_eq!(at(&center.frame, 5, 30), 0);
        assert!(at(&center.frame, 30, 30) > 190);
        let tile = background(img, WallpaperFill::Tile, (100, 50), black).unwrap();
        assert!(at(&tile.frame, 95, 45) > 190, "tiles reach the far corner");
        assert!(cover.tone.width() <= TONE_MAP_PX && cover.tone.get_pixel(0, 0).0[0] > 190);
    }

    #[test]
    fn rgb_pictures_are_placed_like_their_rgba_copies() {
        let rgb = image::RgbImage::from_fn(37, 23, |x, y| image::Rgb([(x * 7) as u8, (y * 11) as u8, ((x + y) * 5) as u8]));
        let fill = Color::hex("#203040");
        for mode in [WallpaperFill::Cover, WallpaperFill::Contain, WallpaperFill::Center, WallpaperFill::Stretch, WallpaperFill::Tile] {
            for size in [(37, 23), (50, 50), (90, 40), (20, 12)] {
                let from_rgb = background(DynamicImage::ImageRgb8(rgb.clone()), mode, size, fill).unwrap();
                let from_rgba = background(DynamicImage::ImageRgba8(DynamicImage::ImageRgb8(rgb.clone()).to_rgba8()), mode, size, fill).unwrap();
                assert_eq!(from_rgb.frame.data(), from_rgba.frame.data(), "{mode:?} at {size:?}");
            }
        }
    }

    #[test]
    fn gray_and_16_bit_tiles_are_placed_like_their_rgba_copies() {
        let gray = image::GrayImage::from_fn(13, 9, |x, y| image::Luma([(x * 17 + y * 5) as u8]));
        let fill = Color::hex("#203040");
        let wide = DynamicImage::ImageRgb16(DynamicImage::ImageLuma8(gray.clone()).to_rgb16());
        for img in [DynamicImage::ImageLuma8(gray), wide] {
            for size in [(13, 9), (100, 50), (40, 70)] {
                let ours = background(img.clone(), WallpaperFill::Tile, size, fill).unwrap();
                let rgba = background(DynamicImage::ImageRgba8(img.to_rgba8()), WallpaperFill::Tile, size, fill).unwrap();
                assert_eq!(ours.frame.data(), rgba.frame.data(), "{:?} at {size:?}", img.color());
            }
        }
    }

    #[test]
    fn translucent_images_blend_over_the_fill() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(10, 10, image::Rgba([255, 255, 255, 128])));
        let bg = background(img, WallpaperFill::Stretch, (10, 10), Color::hex("#000000")).unwrap();
        let p = &bg.frame.data()[55 * 4..][..4];
        assert_eq!(p[3], 255);
        assert!((120..=135).contains(&p[0]));
    }

    /// Placing row by row gives the pixels of placing the whole resized
    /// picture, one pixel at a time.
    #[test]
    fn rows_land_where_whole_pictures_did() {
        let fill = [32u8, 48, 64];
        let color = Color::from_rgba8(fill[0], fill[1], fill[2], 255);
        for alpha in [false, true] {
            for (iw, ih) in [(64u32, 36u32), (48, 27), (30, 40), (9, 7), (90, 50)] {
                let pixel = |x: u32, y: u32| [(x * 9 + y) as u8, (y * 13) as u8, (x * y) as u8, if alpha { (x * 31 + y * 17) as u8 } else { 255 }];
                let rgba = RgbaImage::from_fn(iw, ih, |x, y| image::Rgba(pixel(x, y)));
                let img = if alpha { DynamicImage::ImageRgba8(rgba) } else { DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).to_rgb8()) };
                for mode in [WallpaperFill::Cover, WallpaperFill::Contain, WallpaperFill::Center, WallpaperFill::Stretch, WallpaperFill::Tile] {
                    let (w, h) = (64u32, 36u32);
                    let centered = |p: &DynamicImage| ((w as i32 - p.width() as i32) / 2, (h as i32 - p.height() as i32) / 2);
                    let whole = (0, 0, iw, ih);
                    let resized = |to: (u32, u32)| crate::wallpaper::shrink_region(&img, whole, to.0, to.1);
                    let (placed, at) = match mode {
                        WallpaperFill::Cover | WallpaperFill::Stretch if (iw, ih) == (w, h) => (img.clone(), (0, 0)),
                        WallpaperFill::Cover => (crate::wallpaper::cover(&img, w, h), (0, 0)),
                        WallpaperFill::Stretch => (resized((w, h)), (0, 0)),
                        WallpaperFill::Contain => {
                            let s = (w as f32 / iw as f32).min(h as f32 / ih as f32);
                            let fit = resized(((iw as f32 * s).round() as u32, (ih as f32 * s).round() as u32));
                            let at = centered(&fit);
                            (fit, at)
                        }
                        WallpaperFill::Center => (img.clone(), centered(&img)),
                        WallpaperFill::Tile => (img.clone(), (0, 0)),
                    };
                    let placed = placed.to_rgba8();
                    let ours = background(img.clone(), mode, (w, h), color).unwrap();
                    for (i, got) in ours.frame.data().as_chunks::<4>().0.iter().enumerate() {
                        let (mut x, mut y) = (i as i32 % w as i32 - at.0, i as i32 / w as i32 - at.1);
                        if mode == WallpaperFill::Tile {
                            (x, y) = (x % placed.width() as i32, y % placed.height() as i32);
                        }
                        let inside = x >= 0 && y >= 0 && x < placed.width() as i32 && y < placed.height() as i32;
                        let mut want = [fill[0], fill[1], fill[2], 255];
                        if inside {
                            let s = placed.get_pixel(x as u32, y as u32).0;
                            for c in 0..3 {
                                want[c] = ((s[c] as u32 * s[3] as u32 + fill[c] as u32 * (255 - s[3] as u32) + 127) / 255) as u8;
                            }
                        }
                        assert_eq!(*got, want, "{mode:?} {iw} × {ih} alpha {alpha} pixel {i}");
                    }
                }
            }
        }
    }

    /// What is painted onto a frame comes off again without a trace, even
    /// where the parts overlap or stick out.
    #[test]
    fn painted_parts_come_off_again() {
        let mut frame = Frame::new(50, 30).unwrap();
        for (i, b) in frame.data_mut().iter_mut().enumerate() {
            *b = if i % 4 == 3 { 255 } else { (i * 7) as u8 };
        }
        let clean = frame.data().to_vec();
        let mut plane = Pixmap::new(20, 10).unwrap();
        plane.fill(tiny_skia::Color::from_rgba8(200, 30, 90, 120));
        let parts = [(Rect::new(5, 5, 20, 10), 1.0), (Rect::new(12, 8, 20, 10), 0.5), (Rect::new(-6, -3, 33, 17), 1.0), (Rect::new(40, 25, 20, 10), 1.0)];
        let mut plain = Pixmap::from_vec(clean.clone(), tiny_skia::IntSize::from_wh(50, 30).unwrap()).unwrap();
        for (rect, opacity) in parts {
            plain.as_mut().compose(&plane, rect, opacity);
        }
        for bgra in [false, true] {
            let mut canvas = Undoable { frame: &mut frame, under: Vec::new() };
            for (rect, opacity) in parts {
                canvas.compose(&plane, rect, opacity);
            }
            let under = canvas.under;
            assert_eq!(frame.data(), plain.data(), "the same pixels as painting without undo");
            assert!(under.iter().map(Patch::len).sum::<usize>() < clean.len() * 2);
            if bgra {
                frame.to_bgra();
            }
            mandara_core::shm_canvas::restore(&mut frame, &under);
            let mut want = clean.clone();
            if bgra {
                want.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            }
            assert!(frame.data() == want);
        }
    }

    /// A subject drawn over its own picture changes only what covers it.
    #[test]
    fn only_changed_pixels_are_kept_for_undoing() {
        let mut frame = Frame::new(400, 300).unwrap();
        frame.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate().for_each(|(i, p)| *p = [i as u8, (i / 400) as u8, 90, 255]);
        let picture = Pixmap::from_vec(frame.data().to_vec(), tiny_skia::IntSize::from_wh(400, 300).unwrap()).unwrap();
        let mut clock = Pixmap::new(30, 100).unwrap();
        clock.fill(tiny_skia::Color::WHITE);
        let mut canvas = Undoable { frame: &mut frame, under: Vec::new() };
        canvas.compose(&picture, Rect::new(0, 0, 400, 300), 1.0);
        assert!(canvas.under.is_empty(), "nothing changed");
        canvas.compose(&clock, Rect::new(200, 60, 30, 100), 1.0);
        canvas.compose(&picture, Rect::new(0, 0, 400, 300), 1.0);
        let under = canvas.under;
        assert_eq!(under.iter().map(Patch::len).collect::<Vec<_>>(), [30 * 100 * 4; 2]);
        assert_eq!(under[1].rect(), Rect::new(200, 60, 30, 100));
        mandara_core::shm_canvas::restore(&mut frame, &under);
        assert!(frame.data() == picture.data());
    }

    #[test]
    fn halo_matches_a_gaussian_box() {
        let (half, sigma) = ((50.0, 20.0), 10.0);
        let centre = shadow_alpha((0.0, 0.0), half, 10.0, sigma);
        assert!(centre > 0.95 && centre <= 1.01, "{centre}");
        let edge = shadow_alpha((50.0, 0.0), half, 10.0, sigma);
        assert!((edge - 0.5).abs() < 0.05, "half at the edge: {edge}");
        assert!(shadow_alpha((50.0 + 3.0 * sigma, 0.0), half, 10.0, sigma) < 0.01);
    }

    #[test]
    fn decor_planes_are_snapped_and_inside_the_output() {
        let cfg = WallpaperConfig::default();
        let fonts = FontNames::new("Inter", "Inter", "Cairo", "JetBrains Mono");
        let date = DateLine { gregorian: "Tuesday, 27 October".into(), hijri_ar: ("٥".into(), "جمادى الأولى".into(), "١٤٤٨".into()), hijri_arabic: true, rtl: true, hijri_latin: String::new(), weather: Some(("sun", "23°".into(), "Clear".into())) };
        let lines = vec!["21".to_string(), "05".to_string()];
        let ink = desktop::ink_for(None, Color::oklch(0.6, 0.1, 200.0));
        let input = DecorInput { logical: (2560.0, 1440.0), scale120: 180, cfg: &cfg, lines: &lines, date: Some(&date), ink, fonts: &fonts, safe: Default::default(), pill: Pill::Own, two_tone: false };
        let mut text = TextPainter::new();
        let geo = DecorGeometry::new(&input, &mut text);
        assert_eq!(geo.output, Rect::new(0, 0, 3840, 2160));
        let step = mandara_core::shm_canvas::grid_step(180) as i32;
        for r in [geo.halo, geo.digits, geo.ring, geo.pill.unwrap()] {
            assert!(!r.is_empty());
            assert_eq!(r.intersect(&geo.output), r, "{r:?} inside");
            assert!(r.x % step == 0 && r.y % step == 0, "{r:?} on the grid");
        }
        assert!(geo.halo_buffer.0 * HALO_DOWNSCALE >= geo.halo.w);
        let p = geo.pill.unwrap();
        assert!(p.y > geo.digits.y && (p.x + p.w as i32 / 2 - 1920).abs() < 8, "pill centred under the clock: {p:?}");
        // The digits plane paints something.
        let mut pm = Pixmap::new(geo.digits.w, geo.digits.h).unwrap();
        paint_digits(&mut pm.as_mut(), &mut text, &geo, &input);
        assert!(pm.data().as_chunks::<4>().0.iter().any(|p| p[3] > 200));
        let mut pill = Pixmap::new(p.w, p.h).unwrap();
        paint_pill(&mut pill.as_mut(), &mut text, &geo, &input);
        assert!(pill.data().as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    }

    #[test]
    fn the_date_pill_reads_in_the_direction_of_its_language() {
        let cfg = WallpaperConfig::default();
        let fonts = FontNames::new("Inter", "Inter", "Alexandria", "JetBrains Mono");
        let ink = desktop::ink_for(None, Color::oklch(0.6, 0.1, 200.0));
        let mut text = TextPainter::new();
        // The pill's parts as they stand on the screen, from left to right.
        let mut on_screen = |hijri_arabic: bool, rtl: bool| {
            let date = DateLine { gregorian: "date".into(), hijri_ar: ("day".into(), "month".into(), "year".into()), hijri_arabic, rtl, hijri_latin: String::new(), weather: Some(("sun", "23°".into(), "Clear".into())) };
            let input = DecorInput { logical: (2560.0, 1440.0), scale120: 180, cfg: &cfg, lines: &[], date: Some(&date), ink, fonts: &fonts, safe: Default::default(), pill: Pill::Own, two_tone: false };
            let geo = DecorGeometry::new(&input, &mut text);
            let gaps: Vec<f32> = geo.pill_items.iter().filter_map(|i| if let PillItem::Gap(g) = i { Some(*g) } else { None }).collect();
            let parts = geo.pill_items.iter().filter_map(|i| match i {
                PillItem::Text { text, .. } => Some(text.as_str()),
                PillItem::Dot => Some("·"),
                PillItem::Icon(name) => Some(name),
                PillItem::Gap(_) => None,
            });
            (parts.collect::<Vec<_>>().join(" "), gaps, geo.pill_box)
        };
        assert_eq!(on_screen(false, false).0, "date · day month year · sun 23° Clear");
        // An Arabic Hijri date on an English clock still reads from the right.
        assert_eq!(on_screen(true, false).0, "date · year month day · sun 23° Clear");
        // Arabic, and Persian or Urdu with their own month names: the date
        // is at the right, the weather at the left.
        for hijri_arabic in [true, false] {
            let (_, gaps, pill_box) = on_screen(hijri_arabic, false);
            let (parts, mut mirrored, mirrored_box) = on_screen(hijri_arabic, true);
            assert_eq!(parts, "Clear 23° sun · year month day · date");
            mirrored.reverse();
            assert_eq!(mirrored, gaps, "the spacing goes with the parts");
            assert!((mirrored_box.2 - pill_box.2).abs() < 1.0, "the same width: {mirrored_box:?} {pill_box:?}");
        }
    }

    /// Its text shows through the pill's glass, so a line behind it would
    /// strike it through. Elsewhere the ring is what it was.
    #[test]
    fn the_ring_leaves_out_the_date_pill() {
        let fonts = FontNames::new("Inter", "Inter", "Alexandria", "JetBrains Mono");
        let accent = Color::oklch(0.7, 0.12, 200.0);
        let ink = desktop::ink_for(None, accent);
        let mut text = TextPainter::new();
        let line = |gregorian: &str, hijri: bool, weather: bool| DateLine {
            gregorian: gregorian.into(),
            hijri_ar: if hijri { ("15".into(), "رجب".into(), "1448".into()) } else { Default::default() },
            hijri_arabic: hijri,
            rtl: false,
            hijri_latin: String::new(),
            weather: weather.then(|| ("sun", "20°".into(), "Teilweise bewölkt".into())),
        };
        let loud: Vec<f32> = (0..32).map(|i| 1.0 - i as f32 / 64.0).collect();
        for (clock_scale, scale120) in [(1.0, 120), (1.0, 180), (0.6, 120), (1.6, 240)] {
            let cfg = WallpaperConfig { clock_scale, ..WallpaperConfig::default() };
            let mut ring = |date: Option<&DateLine>, bands: &[f32]| {
                let input = DecorInput { logical: (1920.0, 1080.0), scale120, cfg: &cfg, lines: &[], date, ink, fonts: &fonts, safe: Default::default(), pill: Pill::Own, two_tone: false };
                let geo = DecorGeometry::new(&input, &mut text);
                let mut pm = Pixmap::new(geo.ring.w, geo.ring.h).unwrap();
                paint_ring(&mut pm.as_mut(), &geo, bands, 1.0, accent);
                (geo, pm)
            };
            for bands in [&[][..], &loud] {
                let (_, whole) = ring(None, bands);
                // The default line, a short one, and a long German one.
                for date in [line("Friday, 25 December", false, true), line("25", false, false), line("Donnerstag, 24. Dezember", true, true)] {
                    let (geo, cut) = ring(Some(&date), bands);
                    let (left, top, w, h) = geo.pill_box;
                    let pill = (left - geo.ring.x as f32, top - geo.ring.y as f32, w, h);
                    // The piece of the ring an edge falls into ends early.
                    let beside = (geo.layout.ring_r * 0.06 + 2.0) * geo.scale;
                    let mut hidden = 0;
                    for (i, (a, b)) in whole.pixels().iter().zip(cut.pixels()).enumerate() {
                        let at = ((i as u32 % cut.width()) as f32 + 0.5, (i as u32 / cut.width()) as f32 + 0.5);
                        let away = desktop::off_pill(at, pill);
                        if away < -1.5 * geo.scale {
                            assert_eq!(b.alpha(), 0, "{} at {at:?}", date.gregorian);
                            hidden += u32::from(a.alpha() > 0);
                        } else if away > beside {
                            assert_eq!(a, b, "{} at {at:?}", date.gregorian);
                        }
                    }
                    assert!(hidden > 0, "the ring runs under the line");
                }
                // No line, or an empty one: the whole ring.
                let (geo, cut) = ring(Some(&line("", false, false)), bands);
                assert!(geo.pill.is_none() && cut.data() == whole.data());
            }
        }
    }

    #[test]
    fn reads_the_default_weight_of_variable_faces() {
        // Minimal sfnt: one table record (`fvar`) and one `wght` axis.
        let mut f = vec![0u8; 12 + 16];
        f[4..6].copy_from_slice(&1u16.to_be_bytes());
        f[12..16].copy_from_slice(b"fvar");
        f[20..24].copy_from_slice(&28u32.to_be_bytes());
        let mut fvar = vec![0u8; 16];
        fvar[4..6].copy_from_slice(&16u16.to_be_bytes());
        fvar[8..10].copy_from_slice(&1u16.to_be_bytes());
        fvar[10..12].copy_from_slice(&20u16.to_be_bytes());
        let mut axis = vec![0u8; 20];
        axis[0..4].copy_from_slice(b"wght");
        axis[8..12].copy_from_slice(&(400u32 << 16).to_be_bytes());
        f.extend(fvar);
        f.extend(axis);
        assert_eq!(sfnt_default_weight(&f, 0), Some(400));
        f[12..16].copy_from_slice(b"glyf");
        assert_eq!(sfnt_default_weight(&f, 0), None);
    }

    #[test]
    fn cut_source_crops_to_the_subject() {
        let dir = std::env::temp_dir().join(format!("mandara-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mask = dir.join("m.png");
        GrayImage::from_fn(40, 20, |_, y| image::Luma([if y >= 10 { 255 } else { 0 }])).save(&mask).unwrap();
        let mut bg = Frame::new(40, 20).unwrap();
        for px in bg.data_mut().as_chunks_mut::<4>().0 {
            *px = [100, 150, 200, 255];
        }
        let cut = cut_source(&bg, &mask).unwrap().unwrap();
        // Cut out again from the picture's rows, without a background.
        let img = Arc::new(DynamicImage::ImageRgb8(RgbImage::from_pixel(40, 20, image::Rgb([100, 150, 200]))));
        let again = cut_reading((40, 20), (40, 20), &mask, &mut |_| Ok(Rows::of_image(img.clone()))).unwrap().unwrap();
        assert_eq!((again.rect, again.pixmap.as_ref().unwrap().data(), again.map.as_raw()), (cut.rect, cut.pixmap.as_ref().unwrap().data(), cut.map.as_raw()));
        assert_eq!(cut.rect, Rect::new(0, 10, 40, 10));
        assert_eq!(cut.pixmap.as_ref().unwrap().pixel(3, 3).unwrap().green(), 150);
        let released = cut.released();
        assert!(released.pixmap.is_none());
        assert_eq!((released.rect, released.map.dimensions()), (cut.rect, cut.map.dimensions()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
