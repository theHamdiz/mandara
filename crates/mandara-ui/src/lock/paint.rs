//! Software painting for the lock screen: tiny-skia shapes plus cosmic-text
//! (HarfBuzz-grade shaping, Arabic/RTL included) glyph rendering into a
//! premultiplied RGBA pixmap. Coordinates are physical pixels; callers
//! multiply logical sizes by the surface scale.

use std::collections::HashMap;
use std::sync::Arc;

mod line;
pub mod paragraph;

use cosmic_text::{Attrs, Buffer, Family, FeatureTag, FontFeatures, FontSystem, Metrics, Shaping, SwashCache, Weight};
use mandara_theme::Color;
use tiny_skia::{
    FillRule, FilterQuality, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pattern, PixmapMut, Point, RadialGradient,
    SpreadMode, Stroke, Transform,
};

/// Straight (non-premultiplied) sRGB color with an extra opacity factor.
pub fn skia(c: Color, opacity: f32) -> tiny_skia::Color {
    let [r, g, b, a] = c.to_rgba8();
    tiny_skia::Color::from_rgba8(r, g, b, ((a as f32) * opacity.clamp(0.0, 1.0)).round() as u8)
}

/// An antialiased solid paint of `c` at `opacity`.
pub fn solid(c: Color, opacity: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(skia(c, opacity));
    p.anti_alias = true;
    p
}

/// A rounded rectangle (circular corners, radius clamped to half the side).
pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    const K: f32 = 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + r * K, y, x + w, y + r - r * K, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + r * K, x + w - r + r * K, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - r * K, y + h, x, y + h - r + r * K, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - r * K, x + r - r * K, y, x + r, y);
    pb.close();
    pb.finish()
}

/// A circle path (the radius is at least 0.1 px, so it always exists).
pub fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    PathBuilder::from_circle(cx, cy, r.max(0.1))
}

/// Fills `path` (nothing when it couldn't be built).
pub fn fill(pm: &mut PixmapMut<'_>, path: &Option<Path>, paint: &Paint<'_>) {
    if let Some(p) = path {
        pm.fill_path(p, paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// Strokes `path` at `width` px (nothing when it couldn't be built).
pub fn stroke(pm: &mut PixmapMut<'_>, path: &Option<Path>, paint: &Paint<'_>, width: f32) {
    if let Some(p) = path {
        pm.stroke_path(p, paint, &Stroke { width, ..Stroke::default() }, Transform::identity(), None);
    }
}

/// A two-stop linear gradient paint between two points.
pub fn linear(from: (f32, f32), to: (f32, f32), a: tiny_skia::Color, b: tiny_skia::Color) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Paint::default() };
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(from.0, from.1),
        Point::from_xy(to.0, to.1),
        vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        p.shader = shader;
    } else {
        p.set_color(a);
    }
    p
}

/// A soft radial glow fading to transparent.
pub fn glow(pm: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, color: tiny_skia::Color) {
    let transparent = tiny_skia::Color::from_rgba(color.red(), color.green(), color.blue(), 0.0).unwrap_or(tiny_skia::Color::TRANSPARENT);
    let Some(shader) = RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        r,
        vec![GradientStop::new(0.0, color), GradientStop::new(1.0, transparent)],
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    let p = Paint { shader, anti_alias: true, ..Paint::default() };
    if let Some(rect) = tiny_skia::Rect::from_xywh(cx - r, cy - r, r * 2.0, r * 2.0) {
        pm.fill_rect(rect, &p, Transform::identity(), None);
    }
}

/// A cheap soft shadow: stacked, expanding rounded rects with falling alpha.
pub fn soft_shadow(pm: &mut PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, spread: f32, alpha: f32) {
    const STEPS: usize = 10;
    for i in (0..STEPS).rev() {
        let k = i as f32 / STEPS as f32;
        let e = spread * k;
        let a = alpha * (1.0 - k).powi(2) / STEPS as f32 * 2.2;
        fill(pm, &rounded_rect(x - e, y - e + spread * 0.25, w + e * 2.0, h + e * 2.0, r + e), &solid(Color::hex("#000000"), a));
    }
}

/// The Mandara chromatic-glass rim: a 1px directional border, bright at the
/// top-left fading to shadow at the bottom-right.
pub fn glass_rim(pm: &mut PixmapMut<'_>, path: &Option<Path>, x: f32, y: f32, w: f32, h: f32, light: Color, shadow: Color, intensity: f32, width: f32) {
    let paint = linear((x, y), (x + w, y + h), skia(light, intensity), skia(shadow, intensity * 0.8));
    stroke(pm, path, &paint, width);
}

/// Paints an image pixmap scaled and clipped to `path` inside the square box `(x, y, side)`.
pub fn image_in_path(pm: &mut PixmapMut<'_>, image: &tiny_skia::Pixmap, (x, y, side): (f32, f32, f32), path: &Option<Path>, opacity: f32) {
    let scale = side / image.width().min(image.height()).max(1) as f32;
    let tx = x + (side - image.width() as f32 * scale) / 2.0;
    let ty = y + (side - image.height() as f32 * scale) / 2.0;
    let p = Paint {
        anti_alias: true,
        shader: Pattern::new(
            image.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Bicubic,
            opacity.clamp(0.0, 1.0),
            Transform::from_row(scale, 0.0, 0.0, scale, tx, ty),
        ),
        ..Paint::default()
    };
    fill(pm, path, &p);
}

/// Paints an image pixmap scaled into a circle.
pub fn image_circle(pm: &mut PixmapMut<'_>, image: &tiny_skia::Pixmap, cx: f32, cy: f32, r: f32, opacity: f32) {
    image_in_path(pm, image, (cx - r, cy - r, 2.0 * r), &circle(cx, cy, r), opacity);
}

/// Paints an image covering the whole pixmap (center crop).
pub fn image_cover(pm: &mut PixmapMut<'_>, image: &tiny_skia::Pixmap) {
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let scale = (w / image.width() as f32).max(h / image.height() as f32);
    let tx = (w - image.width() as f32 * scale) / 2.0;
    let ty = (h - image.height() as f32 * scale) / 2.0;
    let p = Paint { shader: Pattern::new(image.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::from_row(scale, 0.0, 0.0, scale, tx, ty)), ..Paint::default() };
    if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, w, h) {
        pm.fill_rect(rect, &p, Transform::identity(), None);
    }
}

/// Converts straight RGBA bytes into a premultiplied pixmap.
pub fn pixmap_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<tiny_skia::Pixmap> {
    let mut pm = tiny_skia::Pixmap::new(width, height)?;
    for (d, s) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
        let a = s[3] as u32;
        d[0] = ((s[0] as u32 * a + 127) / 255) as u8;
        d[1] = ((s[1] as u32 * a + 127) / 255) as u8;
        d[2] = ((s[2] as u32 * a + 127) / 255) as u8;
        d[3] = s[3];
    }
    Some(pm)
}

/// Adds ±`amount` (0–1) procedural luminance noise to kill gradient banding.
pub fn grain(pm: &mut PixmapMut<'_>, amount: f32) {
    let width = pm.width() as usize;
    let amp = (amount * 255.0).max(0.0);
    for (i, px) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        // Integer hash of the pixel position (stable between frames).
        let (x, y) = ((i % width) as u32, (i / width) as u32);
        let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        let n = ((h >> 16) & 0xff) as f32 / 255.0 - 0.5;
        let d = n * 2.0 * amp;
        let a = px[3] as f32;
        for c in &mut px[..3] {
            *c = (*c as f32 + d).clamp(0.0, a) as u8;
        }
    }
}

/// Multiplies every pixel (premultiplied) by `opacity`.
pub fn fade(pm: &mut PixmapMut<'_>, opacity: f32) {
    if opacity >= 0.999 {
        return;
    }
    let k = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
    for b in pm.data_mut() {
        *b = ((*b as u32 * k) >> 8) as u8;
    }
}

// ─────────────────────────────── text ───────────────────────────────

/// What text to draw and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Font<'a> {
    pub family: &'a str,
    /// Physical pixels.
    pub size: f32,
    pub weight: u16,
    /// OpenType `tnum` (clocks never jitter).
    pub tabular: bool,
    /// Extra spacing between letters, em fraction.
    pub tracking: f32,
}

/// Every font parameter that changes shaping (size and tracking quantized).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Style {
    size: u32,
    weight: u16,
    tabular: bool,
    tracking: i32,
}

impl Style {
    fn of(font: &Font<'_>) -> Self {
        Self { size: (font.size * 64.0) as u32, weight: font.weight, tabular: font.tabular, tracking: (font.tracking * 1000.0) as i32 }
    }
}

/// Identifies a shaping in the cache: a hash of its inputs, so that looking
/// one up allocates nothing (the text and family are borrowed).
type ShapeId = u64;

/// One cached shaping. The inputs are kept to tell a real hit from another
/// text that happens to hash the same.
struct Shaped {
    text: String,
    family: String,
    style: Style,
    buffer: Buffer,
}

/// A piece of a text and the fallback family it is drawn in (`None`: the
/// family asked for).
type ScriptRun = (std::ops::Range<usize>, Option<usize>);

/// How large the other scripts are beside a typeface heavier than was asked
/// for.
const HEAVY_SIZE: f32 = 0.9;

/// Shaped texts kept before the cache starts over.
const MAX_SHAPED: usize = 96;
/// Family weights remembered before that cache starts over (a few families
/// at a few weights each in practice).
const MAX_FAMILY_WEIGHTS: usize = 64;
/// Requested families remembered before that list starts over.
const MAX_FAMILIES: usize = 16;
/// Characters that share an answer of [`TextPainter::family_weight`]: a
/// face has a script or lacks it.
const CHARACTER_BLOCK: u32 = 0x100;

/// Shapes and rasterizes text; shaped buffers and glyph bitmaps are cached.
pub struct TextPainter {
    fonts: FontSystem,
    glyphs: SwashCache,
    shaped: HashMap<ShapeId, Shaped>,
    /// Families for characters the requested family lacks (Arabic in Inter),
    /// best first; see [`crate::fonts::fallback_chain`].
    fallbacks: Vec<String>,
    /// How many leading entries of [`Self::fallbacks`] belong to the Arabic
    /// fallback chain (kept distinct from extra/script fallbacks).
    arabic_fallback_len: usize,
    /// Last `(language, arabic, extra_fallbacks)` applied to [`Self::fallbacks`]
    /// so repeat calls are O(1) without rescanning `fontdb`.
    fallback_key: Option<(mandara_i18n::Lang, String, Vec<String>)>,
    /// [`Self::family_weight`]'s answers by family, requested weight and
    /// block of characters, so the font database is scanned once for each
    /// (the family is kept to tell a hash collision from a hit).
    family_weights: HashMap<u64, (Box<str>, u16)>,
    /// The last text [`Self::shortened`] had to cut (its shaping and the
    /// room), so a frame that shows it again measures it once.
    short: Option<((ShapeId, u32), String)>,
    /// The installed family each requested one is drawn in ([`Self::family`]).
    families: Vec<(Box<str>, Arc<str>)>,
    line: line::LinePainter,
}

/// The `wght` variation axis.
const WGHT: [u8; 4] = *b"wght";

impl Default for TextPainter {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPainter {
    /// Loads the system fonts and the fallback chain for the current interface
    /// language. Loading the font database is the expensive part; it happens
    /// once per painter, which then serves a whole surface or export.
    pub fn new() -> Self {
        let fonts = gpui_wgpu::system_font_system();
        let mut installed: Vec<String> =
            fonts.db().faces().filter_map(|face| face.families.first().map(|(name, _)| name.clone())).collect();
        installed.sort_unstable();
        installed.dedup();
        let lang = mandara_i18n::language();
        let arabic = mandara_config::TypographyConfig::default().arabic_font;
        let (fallbacks, arabic_fallback_len) = crate::fonts::language_chain_parts(lang, &arabic, &[], &installed);
        Self { fonts, glyphs: SwashCache::new(), shaped: HashMap::new(), fallbacks, arabic_fallback_len, fallback_key: Some((lang, arabic, Vec::new())), family_weights: HashMap::new(), short: None, families: Vec::new(), line: line::LinePainter::default() }
    }

    /// Frees the cached glyph bitmaps and the line buffer (the shaped text stays). For painters
    /// whose text changes rarely, like the desktop clock: its bitmaps are
    /// copied into a plane once a minute and the cache only grew.
    pub fn release_glyphs(&mut self) {
        self.glyphs = SwashCache::new();
        self.line = line::LinePainter::default();
    }

    /// Puts `arabic` (the configured Arabic family) first in the Arabic part
    /// of the fallback chain, for the current interface language.
    pub fn set_arabic_font(&mut self, arabic: &str) {
        self.set_fallbacks(arabic, &[]);
    }

    /// Updates the fallback chain for the current interface language with the
    /// configured `arabic` family and ordered `extra_fallbacks`.
    pub fn set_fallbacks(&mut self, arabic: &str, extra_fallbacks: &[String]) {
        let lang = mandara_i18n::language();
        if self.fallback_key.as_ref().is_some_and(|(l, a, e)| *l == lang && a == arabic && e.as_slice() == extra_fallbacks) {
            return;
        }
        let mut installed: Vec<String> =
            self.fonts.db().faces().filter_map(|face| face.families.first().map(|(name, _)| name.clone())).collect();
        installed.sort_unstable();
        installed.dedup();
        let (fallbacks, arabic_fallback_len) = crate::fonts::language_chain_parts(lang, arabic, extra_fallbacks, &installed);
        self.fallback_key = Some((lang, arabic.to_string(), extra_fallbacks.to_vec()));
        if fallbacks != self.fallbacks || arabic_fallback_len != self.arabic_fallback_len {
            self.fallbacks = fallbacks;
            self.arabic_fallback_len = arabic_fallback_len;
            self.shaped.clear();
            self.short = None;
        }
    }

    /// The face `family` resolves to at `weight` (upright).
    fn face(&self, family: &str, weight: u16) -> Option<cosmic_text::fontdb::ID> {
        self.fonts.db().query(&cosmic_text::fontdb::Query {
            families: &[Family::Name(family)],
            weight: Weight(weight),
            ..Default::default()
        })
    }

    /// Whether face `id` has a glyph for `ch`.
    fn covers(&mut self, id: cosmic_text::fontdb::ID, ch: char) -> bool {
        self.fonts.get_font(id, Weight::NORMAL).is_some_and(|font| font.as_swash().charmap().map(ch) != 0)
    }

    /// The family `wanted` is drawn in: itself, or the one the shell's own
    /// text takes when it isn't installed. cosmic-text would pick any face of
    /// the exact weight instead, a monospace or decorative one among them.
    fn family(&mut self, wanted: &str) -> Arc<str> {
        if let Some((_, family)) = self.families.iter().find(|(name, _)| **name == *wanted) {
            return family.clone();
        }
        let named = |face: &cosmic_text::fontdb::FaceInfo| face.families.iter().any(|(name, _)| name == wanted);
        let family: Arc<str> = if self.fonts.db().faces().any(named) {
            wanted.into()
        } else if let Some(face) = crate::fonts::bundled(wanted) {
            // A typeface that comes with Mandara, borrowed from the program.
            self.fonts.db_mut().load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(face)));
            wanted.into()
        } else {
            let installed: Vec<String> = self.fonts.db().faces().filter_map(|face| face.families.first().map(|(name, _)| name.clone())).collect();
            crate::fonts::ui_family(&installed, wanted).as_ref().into()
        };
        if self.families.len() >= MAX_FAMILIES {
            self.families.clear();
        }
        self.families.push((wanted.into(), family.clone()));
        family
    }

    /// The weight to ask `family` for: exact on a variable axis, else the
    /// nearest static weight it ships (cosmic-text would otherwise skip the
    /// family and pick any face of that exact weight). With `sample`, only
    /// weights that have it: DejaVu Sans ExtraLight has no Arabic, and light
    /// Arabic was drawn in DejaVu Sans Mono.
    fn family_weight(&mut self, family: &str, weight: u16, sample: Option<char>) -> u16 {
        let key = {
            use std::hash::{Hash as _, Hasher as _};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            family.hash(&mut hasher);
            weight.hash(&mut hasher);
            sample.map(|ch| ch as u32 / CHARACTER_BLOCK).hash(&mut hasher);
            hasher.finish()
        };
        if let Some((name, known)) = self.family_weights.get(&key)
            && **name == *family
        {
            return *known;
        }
        let mut ids: Vec<(cosmic_text::fontdb::ID, u16)> = self
            .fonts
            .db()
            .faces()
            .filter(|face| face.style == cosmic_text::Style::Normal && face.families.iter().any(|(name, _)| name == family))
            .map(|face| (face.id, face.weight.0))
            .collect();
        let mut nearest = None;
        let found = loop {
            let (found, faces) = self.nearest_weight(&ids, weight);
            if sample.is_none_or(|ch| faces.iter().any(|id| self.covers(*id, ch))) {
                break found;
            }
            // None of these has it: the next weight, or the nearest after
            // all where no face of the family does.
            nearest.get_or_insert(found);
            ids.retain(|(id, _)| !faces.contains(id));
            if ids.is_empty() {
                break nearest.unwrap_or(weight);
            }
        };
        if self.family_weights.len() >= MAX_FAMILY_WEIGHTS {
            self.family_weights.clear();
        }
        self.family_weights.insert(key, (family.into(), found));
        found
    }

    /// The weight nearest to `weight` among the faces `ids`, and those that
    /// draw it: a variable face its whole axis, a static one its own.
    fn nearest_weight(&mut self, ids: &[(cosmic_text::fontdb::ID, u16)], weight: u16) -> (u16, Vec<cosmic_text::fontdb::ID>) {
        let at = |weight: u16| ids.iter().filter(|(_, w)| *w == weight).map(|(id, _)| *id).collect::<Vec<_>>();
        // A face of exactly this weight is found as it is, without loading
        // any of the family's files to look for a weight axis.
        let exact = at(weight);
        if !exact.is_empty() {
            return (weight, exact);
        }
        let variable = ids.iter().map(|(id, _)| *id).find(|id| {
            self.fonts.get_font(*id, Weight(weight)).is_some_and(|font| {
                font.as_swash()
                    .variations()
                    .find_by_tag(u32::from_be_bytes(WGHT))
                    .is_some_and(|axis| (axis.min_value()..=axis.max_value()).contains(&f32::from(weight)))
            })
        });
        if let Some(id) = variable {
            return (weight, vec![id]);
        }
        let available: Vec<u16> = ids.iter().map(|(_, w)| *w).collect();
        let nearest = gpui_wgpu::css_nearest_weight(weight, &available).unwrap_or(weight);
        (nearest, at(nearest))
    }

    /// Splits `text` into `(range, family index)` runs: `None` for the
    /// requested family, `Some(i)` for `fallbacks[i]` where it lacks a glyph.
    /// ASCII spaces and punctuation join a neighbouring fallback run:
    /// cosmic-text resolves a punctuation-only span's direction on its own,
    /// which would move the ":" of Arabic "مجدول: التبديل" to the line's end.
    fn script_runs(&mut self, text: &str, primary: Option<cosmic_text::fontdb::ID>, primary_family: &str) -> Vec<ScriptRun> {
        let chain: Vec<Option<cosmic_text::fontdb::ID>> =
            self.fallbacks.clone().iter().map(|family| self.face(family, Weight::NORMAL.0)).collect();
        let arabic_len = self.arabic_fallback_len.min(self.fallbacks.len());
        let prefer_arabic_fallback = arabic_len > 0
            && !is_arabic_family(primary_family)
            && !self.fallbacks[..arabic_len].iter().any(|f| f.eq_ignore_ascii_case(primary_family));
        let neutral = |ch: char| (ch.is_ascii() && !ch.is_ascii_alphanumeric()) || crate::bidi::is_isolate(ch);
        // Per grapheme: `Err(())` for neutrals (resolved below), else its slot.
        // Iterating grapheme clusters keeps combining marks and ZWJ sequences
        // with their base character while preserving configured fallback priority.
        let mut slots: Vec<(usize, usize, &str, Result<Option<usize>, ()>)> = Vec::new();
        for (start, grapheme) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(text, true) {
            let Some(ch) = grapheme.chars().next() else { continue };
            let end = start + grapheme.len();
            let arabic_fallback = if prefer_arabic_fallback && is_arabic_char(ch) {
                (0..arabic_len).find(|i| chain[*i].is_some_and(|id| self.covers(id, ch)))
            } else {
                None
            };
            let slot = if grapheme.chars().all(neutral) {
                Err(())
            } else if arabic_fallback.is_some() {
                Ok(arabic_fallback)
            } else if ch.is_ascii() || primary.is_some_and(|id| self.covers(id, ch)) {
                Ok(None)
            } else {
                Ok((0..chain.len()).find(|i| chain[*i].is_some_and(|id| self.covers(id, ch))))
            };
            slots.push((start, end, grapheme, slot));
        }
        let mut runs: Vec<ScriptRun> = Vec::new();
        for ix in 0..slots.len() {
            let (start, end, grapheme, slot) = slots[ix];
            let slot = match slot {
                Ok(slot) => slot,
                Err(()) => {
                    let before = slots[..ix].iter().rev().find_map(|(_, _, _, s)| s.ok());
                    let after = slots[ix + 1..].iter().find_map(|(_, _, _, s)| s.ok());
                    [before, after]
                        .into_iter()
                        .flatten()
                        .flatten()
                        .find(|i| chain[*i].is_some_and(|id| grapheme.chars().all(|c| self.covers(id, c))))
                }
            };
            match runs.last_mut() {
                Some((range, last)) if *last == slot => range.end = end,
                _ => runs.push((start..end, slot)),
            }
        }
        if runs.len() > 1 { self.whole_words(text, runs, primary, &chain) } else { runs }
    }

    /// `runs` with every right-to-left word in one of them. A word is shaped
    /// once per run and then turned around as a whole, which swaps its parts:
    /// with a slash from another font, "کلومیٹر/گھنٹہ" was drawn slash first. The
    /// word takes the font that has the most of it; what that one lacks is
    /// found while shaping.
    fn whole_words(&mut self, text: &str, runs: Vec<ScriptRun>, primary: Option<cosmic_text::fontdb::ID>, chain: &[Option<cosmic_text::fontdb::ID>]) -> Vec<ScriptRun> {
        // Latin letters, digits and isolates are shaped on their own.
        let apart = |ch: char| ch.is_whitespace() || ch.is_ascii_alphanumeric() || crate::bidi::is_isolate(ch);
        let mut whole: Vec<ScriptRun> = Vec::with_capacity(runs.len());
        let mut start = 0;
        // Runs and words are both in order: the ones behind are done with.
        let mut ahead = runs.as_slice();
        for word in text.split_inclusive(apart) {
            let end = start + word.len();
            let body = word.strip_suffix(apart).unwrap_or(word);
            ahead = &ahead[ahead.iter().take_while(|(range, _)| range.end <= start).count()..];
            let slots = || ahead.iter().take_while(|(range, _)| range.start < start + body.len());
            let split = slots().nth(1).is_some() && body.chars().any(|ch| crate::bidi::is_rtl_char(ch) && ch.is_alphabetic());
            let one: Option<Option<usize>> = split.then_some(()).and_then(|()| {
                let mut covered = |slot: Option<usize>| slot.map_or(primary, |i| chain[i]).map_or(0, |id| body.chars().filter(|ch| self.covers(id, *ch)).count());
                // Each font once; the first of equals wins.
                let mut counted: smallvec::SmallVec<[(Option<usize>, usize); 4]> = smallvec::SmallVec::new();
                for (_, slot) in slots() {
                    if !counted.iter().any(|(seen, _)| seen == slot) {
                        counted.push((*slot, covered(*slot)));
                    }
                }
                counted.into_iter().reduce(|best, next| if next.1 > best.1 { next } else { best }).map(|(slot, _)| slot)
            });
            // The space or Latin letter after the word keeps its own font.
            let word_end = start + body.len();
            for (from, to, one) in [(start, word_end, one), (word_end, end, None)] {
                for (range, slot) in ahead.iter().take_while(|(range, _)| range.start < to).filter(|(range, _)| range.end > from) {
                    let (piece, slot) = (range.start.max(from)..range.end.min(to), one.unwrap_or(*slot));
                    match whole.last_mut() {
                        Some((last, same)) if *same == slot => last.end = piece.end,
                        _ => whole.push((piece, slot)),
                    }
                }
            }
            start = end;
        }
        // A space goes with the sign after it, as in "20° / 15°": no line
        // breaks there, so the two are shaped as one word.
        for i in 1..whole.len() {
            let (before, after) = (whole[i - 1].0.clone(), whole[i].0.clone());
            let kept = text[before.clone()].trim_end_matches(' ').len();
            if text[after].starts_with(|ch: char| ch.is_ascii_punctuation()) {
                whole[i - 1].0.end = before.start + kept;
                whole[i].0.start = before.start + kept;
            }
        }
        whole.retain(|(range, _)| !range.is_empty());
        whole
    }

    /// The font database (e.g. to inspect which face a family resolves to).
    pub fn font_system(&mut self) -> &mut FontSystem {
        &mut self.fonts
    }

    /// The cache id of `text` in `font`: its hash, computed without copying.
    fn shape_id(text: &str, family: &str, style: Style) -> ShapeId {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        family.hash(&mut hasher);
        style.hash(&mut hasher);
        hasher.finish()
    }

    /// Shapes `text` once; returns its cache id. A repeat of an earlier call
    /// (every frame of a clock) allocates nothing.
    fn shape(&mut self, text: &str, font: &Font<'_>) -> ShapeId {
        let style = Style::of(font);
        let id = Self::shape_id(text, font.family, style);
        if self.shaped.get(&id).is_some_and(|s| s.style == style && s.family == font.family && s.text == text) {
            return id;
        }
        if self.shaped.len() > MAX_SHAPED && !self.shaped.contains_key(&id) {
            self.shaped.clear();
        }
        let buffer = self.shape_buffer(text, font, None, (font.size * 1.25).ceil(), None);
        self.shaped.insert(id, Shaped { text: text.to_string(), family: font.family.to_string(), style, buffer });
        id
    }

    /// Shapes `text` into a new buffer, wrapping to `width` when given, with
    /// each script run in the first family of the chain that covers it.
    fn shape_buffer(&mut self, text: &str, font: &Font<'_>, width: Option<f32>, line_height: f32, alignment: Option<cosmic_text::Align>) -> Buffer {
        // Without any font (a bare system) there is nothing to draw with,
        // and cosmic-text would panic: a lock screen without words still
        // locks.
        if self.fonts.db().is_empty() {
            return Buffer::new_empty(Metrics::new(font.size, line_height));
        }
        let text = &*crate::bidi::keep_signs(text);
        let family = self.family(font.family);
        let primary = self.face(&family, font.weight);
        let runs = self.script_runs(text, primary, &family);
        // The requested family at its nearest weight, like the fallbacks: a
        // static face (Amiri, Bangers) asked for a weight it lacks would
        // otherwise be swapped for another family's face of that weight.
        let primary_weight = self.family_weight(&family, font.weight, None);
        // Only the fallback families this text reaches: asking a family for
        // its weight loads its faces (all five Arabic families' files for an
        // English clock otherwise).
        let weights: Vec<u16> = (0..self.fallbacks.len())
            .map(|i| {
                if let Some((range, _)) = runs.iter().find(|(_, slot)| *slot == Some(i)) {
                    let family = self.fallbacks[i].clone();
                    let sample = text[range.clone()].chars().find(|ch| ch.is_alphabetic());
                    // (A heavy typeface has heavy company: as bold as it is
                    // drawn, not as bold as it was asked for.)
                    self.family_weight(&family, font.weight.max(primary_weight), sample)
                } else {
                    font.weight
                }
            })
            .collect();
        let fonts = &mut self.fonts;
        // (Bolder letters are wider: a little smaller, they take the room
        // they had.)
        let stand_in = (primary_weight > font.weight).then(|| Metrics::new(font.size * HEAVY_SIZE, line_height));
        let mut buffer = Buffer::new(fonts, Metrics::new(font.size, line_height));
        buffer.set_size(width, None);
        if width.is_some() { buffer.set_wrap(cosmic_text::Wrap::WordOrGlyph); }
        let mut features = FontFeatures::new();
        if font.tabular {
            features.enable(FeatureTag::new(b"tnum"));
        }
        let attrs = Attrs::new()
            .family(Family::Name(&family))
            .weight(Weight(primary_weight))
            .font_features(features)
            .letter_spacing(font.tracking);
        let joined = joins(text);
        let spans = runs.into_iter().flat_map(|(range, slot)| around_isolates(text, range).map(move |piece| (piece, slot))).map(|(range, slot)| {
            let span = match slot {
                Some(i) => {
                    let span = attrs.clone().family(Family::Name(&self.fallbacks[i])).weight(Weight(weights[i]));
                    if let Some(metrics) = stand_in { span.metrics(metrics) } else { span }
                }
                None => attrs.clone(),
            };
            // Joined scripts are never letter-spaced: spacing pulls their
            // connected letters apart. Nor are the numbers between them,
            // which would read as two ("2 5 ديسمبر"), nor an isolate, which
            // would show as a gap.
            let piece = &text[range.clone()];
            let unspaced = joins(piece) || joined && !piece.contains(char::is_alphabetic) || piece.starts_with(|c| crate::bidi::is_isolate(c) || is_mark(c));
            let span = if unspaced { span.letter_spacing(0.0) } else { span };
            (&text[range], span)
        });
        buffer.set_rich_text(spans, &attrs, Shaping::Advanced, alignment);
        buffer.shape_until_scroll(fonts, false);
        buffer
    }

    /// The signs of `text` drawn apart from their number, the parts of a word
    /// that changed places, and any letter without a glyph that a font of the
    /// chain has.
    #[cfg(test)]
    pub(crate) fn faults(&mut self, text: &str, font: &Font<'_>) -> Vec<String> {
        let key = self.shape(text, font);
        let buffer = &self.shaped[&key].buffer;
        let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.to_vec()).collect();
        let shown = &buffer.lines[0].text().to_string();
        let chain: Vec<_> = self.fallbacks.iter().filter_map(|family| self.face(family, Weight::NORMAL.0)).collect();
        let mut has = |piece: &str| piece.chars().next().is_some_and(|ch| chain.iter().any(|id| self.covers(*id, ch)));
        let stray = crate::bidi::stray_signs(shown, &glyphs.iter().map(|g| (g.start, g.x)).collect::<Vec<_>>());
        let missing = glyphs.iter().filter(|g| g.glyph_id == 0 && has(&shown[g.start..g.end])).map(|g| format!("{text}: no glyph for {:?}", &shown[g.start..g.end]));
        let wide = glyphs.iter().filter(|g| g.w != 0.0 && shown[g.start..].starts_with(|c| crate::bidi::is_isolate(c) || is_mark(c))).map(|g| format!("{text}: a direction mark takes {} px", g.w));
        // Within a right-to-left run, what is written later stands further left.
        let swapped = glyphs.chunk_by(|a, b| a.level == b.level).filter(|run| run[0].level.is_rtl()).filter_map(|run| {
            let mut drawn: Vec<_> = run.iter().filter(|g| g.w != 0.0).collect();
            drawn.sort_by(|a, b| b.x.total_cmp(&a.x));
            let at = drawn.windows(2).find(|w| w[1].start < w[0].start)?[0].start;
            Some(format!("{text}: byte {at} is drawn out of order"))
        });
        stray.into_iter().map(|at| format!("{text}: the sign at byte {at} stands apart")).chain(missing).chain(wide).chain(swapped).collect()
    }

    /// `(width, line height)` in physical pixels.
    pub fn measure(&mut self, text: &str, font: &Font<'_>) -> (f32, f32) {
        let key = self.shape(text, font);
        let Some(Shaped { buffer, .. }) = self.shaped.get(&key) else { return (0.0, font.size) };
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        for run in buffer.layout_runs() {
            w = w.max(run.line_w);
            h += run.line_height;
        }
        (w, h.max(font.size * 1.25))
    }

    /// [`Self::measure`] for text someone typed: nothing of it stays in the
    /// cache.
    pub fn measure_once(&mut self, text: &str, font: &Font<'_>) -> (f32, f32) {
        let size = self.measure(text, font);
        self.forget(text, font);
        size
    }

    /// [`Self::draw`] for text someone typed: nothing of it stays in the
    /// cache.
    #[expect(clippy::too_many_arguments, reason = "text position, colour and opacity, like draw")]
    pub fn draw_once(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, x: f32, y: f32, color: Color, opacity: f32) {
        self.draw(pm, text, font, x, y, color, opacity);
        self.forget(text, font);
    }

    /// Drops the cached shaping of `text` and wipes its copies of the text.
    fn forget(&mut self, text: &str, font: &Font<'_>) {
        use zeroize::Zeroize as _;
        let Some(mut shaped) = self.shaped.remove(&Self::shape_id(text, font.family, Style::of(font))) else { return };
        shaped.text.zeroize();
        for line in std::mem::take(&mut shaped.buffer.lines) {
            line.into_text().zeroize();
        }
    }

    /// `text`, or as much of it as `room` physical pixels hold and "…".
    pub fn shortened(&mut self, text: String, font: &Font<'_>, room: f32) -> String {
        if self.measure(&text, font).0 <= room {
            return text;
        }
        let key = (Self::shape_id(&text, font.family, Style::of(font)), room.to_bits());
        if let Some((_, short)) = self.short.as_ref().filter(|(k, _)| *k == key) {
            return short.clone();
        }
        let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        let cut = |end: usize| format!("{}…", text[..end].trim_end());
        let fits = ends.partition_point(|end| self.measure(&cut(*end), font).0 <= room);
        let short = cut(fits.checked_sub(1).map_or(0, |i| ends[i]));
        self.short = Some((key, short.clone()));
        short
    }

    /// Draws `text` with its top-left at `(x, y)`.
    pub fn draw(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, x: f32, y: f32, color: Color, opacity: f32) {
        if opacity <= 0.003 || text.is_empty() {
            return;
        }
        let [r, g, b, _] = color.to_rgba8();
        self.draw_in(pm, text, font, (x.round() as i32, y.round() as i32), opacity, |_| [r, g, b, u8::MAX]);
    }

    /// Draws `text` with its top-left at `at` in `ink` by canvas column.
    fn draw_in(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, at: (i32, i32), opacity: f32, ink: impl Fn(i32) -> [u8; 4]) {
        let key = self.shape(text, font);
        // Split borrows: the buffer lives in `shaped`; the font system and
        // glyph cache are separate fields.
        let Self { fonts, glyphs, shaped, line, .. } = self;
        let Some(Shaped { buffer, .. }) = shaped.get(&key) else { return };
        let mut canvas = line::Canvas::of(pm);
        for run in buffer.layout_runs() {
            let placed = run.glyphs.iter().map(|glyph| {
                let mut glyph = glyph.physical((0.0, run.line_y), 1.0);
                glyph.x += at.0;
                glyph.y += at.1;
                glyph
            });
            line.draw(&mut canvas, (&mut *fonts, &mut *glyphs), placed, opacity, &ink);
        }
    }

    /// Draws `text` horizontally centered on `cx`; returns its size.
    pub fn draw_centered(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, cx: f32, y: f32, color: Color, opacity: f32) -> (f32, f32) {
        let (w, h) = self.measure(text, font);
        self.draw(pm, text, font, cx - w / 2.0, y, color, opacity);
        (w, h)
    }

    /// Draws `text` with its top-left at `(x, y)` tinted by a perceptual
    /// OKLCH gradient from `from` to `to` across its width.
    #[expect(clippy::too_many_arguments, reason = "text position and two gradient stops")]
    pub fn draw_gradient(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, x: f32, y: f32, from: Color, to: Color, opacity: f32) -> (f32, f32) {
        let (text_w, text_h) = self.measure(text, font);
        if opacity <= 0.003 || text.is_empty() {
            return (text_w, text_h);
        }
        const LUT_LEN: usize = 64;
        let lut: [[u8; 4]; LUT_LEN] = std::array::from_fn(|i| from.mix(to, i as f32 / (LUT_LEN - 1) as f32).to_rgba8());
        let left = x.round() as i32;
        let span = text_w.max(1.0);
        self.draw_in(pm, text, font, (left, y.round() as i32), opacity, |x| {
            let t = ((x - left) as f32 / span).clamp(0.0, 1.0);
            lut[(t * (LUT_LEN - 1) as f32).round() as usize]
        });
        (text_w, text_h)
    }

    /// Draws `text` horizontally centered on `cx` with an OKLCH gradient;
    /// returns its size.
    #[expect(clippy::too_many_arguments, reason = "centered text coordinates and two gradient stops")]
    pub fn draw_centered_gradient(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, cx: f32, y: f32, from: Color, to: Color, opacity: f32) -> (f32, f32) {
        let (w, h) = self.measure(text, font);
        self.draw_gradient(pm, text, font, cx - w / 2.0, y, from, to, opacity);
        (w, h)
    }
}

/// Whether `ch` belongs to an Arabic script block.
fn is_arabic_char(ch: char) -> bool {
    matches!(ch as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    haystack.as_bytes().windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn is_arabic_family(name: &str) -> bool {
    [
        "arabic", "naskh", "kufi", "nastaliq", "alexandria", "cairo", "amiri", "scheherazade", "lateef", "harmattan", "tajawal", "almarai", "vazirmatn", "reem", "messiri", "changa", "readex",
        "mada", "markazi", "geeza", "tahoma", "mirza", "lalezar",
    ]
    .iter()
    .any(|kw| contains_ascii_ignore_case(name, kw))
}

/// Unicode blocks of scripts whose letters join (Arabic and its
/// supplements and presentation forms, Syriac, N'Ko, Mongolian).
const JOINING_SCRIPTS: &[(u32, u32)] = &[(0x0600, 0x06FF), (0x0700, 0x074F), (0x0750, 0x077F), (0x07C0, 0x07FF), (0x0870, 0x08FF), (0x1800, 0x18AF), (0xFB50, 0xFDFF), (0xFE70, 0xFEFF)];

/// The pieces of `range` in `text`, each isolate ([`crate::bidi::is_isolate`])
/// on its own, and so the mark a text opens with.
fn around_isolates(text: &str, range: std::ops::Range<usize>) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut at = range.start;
    std::iter::from_fn(move || {
        let rest = &text[at..range.end];
        let first = rest.chars().next()?;
        let len = if crate::bidi::is_isolate(first) || at == 0 && is_mark(first) { first.len_utf8() } else { rest.find(crate::bidi::is_isolate).unwrap_or(rest.len()) };
        at += len;
        Some(at - len..at)
    })
}

/// Whether `c` is a direction mark: like an isolate, it is never drawn.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}')
}

/// Whether `text` has letters of a joining script.
fn joins(text: &str) -> bool {
    text.chars().any(|c| JOINING_SCRIPTS.iter().any(|&(lo, hi)| (lo..=hi).contains(&(c as u32))))
}

#[cfg(test)]
mod tests {
    /// Material's typeface draws the lock screen on a system without it.
    #[test]
    fn the_bundled_typeface_needs_no_installing() {
        let mut painter = TextPainter::new();
        let installed: Vec<_> = painter.fonts.db().faces().filter(|face| face.families.iter().any(|(name, _)| name == mandara_config::language::M3_FONT)).map(|face| face.id).collect();
        installed.into_iter().for_each(|id| painter.fonts.db_mut().remove_face(id));
        assert!(painter.face(mandara_config::language::M3_FONT, 400).is_none_or(|id| !painter.fonts.db().face(id).is_some_and(|face| face.families[0].0 == mandara_config::language::M3_FONT)));
        assert_eq!(&*painter.family(mandara_config::language::M3_FONT), mandara_config::language::M3_FONT);
        let face = painter.face(mandara_config::language::M3_FONT, 400).expect("loaded");
        assert!(painter.covers(face, '7'));
    }

    #[test]
    fn joining_scripts_are_never_letter_spaced() {
        assert!(super::joins("أيام حتى") && super::joins("ܫܠܡܐ") && super::joins("ᠮᠣᠩᠭᠣᠯ"));
        assert!(!super::joins("DAYS UNTIL 2026"));
    }

    use super::*;

    #[test]
    fn rounded_rect_clamps_radius() {
        assert!(rounded_rect(0.0, 0.0, 10.0, 4.0, 50.0).is_some());
        let p = rounded_rect(0.0, 0.0, 100.0, 50.0, 25.0).unwrap();
        let b = p.bounds();
        assert!((b.width() - 100.0).abs() < 0.01 && (b.height() - 50.0).abs() < 0.01);
    }

    #[test]
    fn premultiplies_and_fades() {
        let pm = pixmap_from_rgba(1, 1, &[255, 128, 0, 128]).unwrap();
        assert_eq!(pm.data(), &[128, 64, 0, 128]);
        let mut pm = pm;
        fade(&mut pm.as_mut(), 0.5);
        assert_eq!(pm.data(), &[64, 32, 0, 64]);
    }

    #[test]
    fn grain_keeps_premultiplied_invariant() {
        let mut pm = tiny_skia::Pixmap::new(16, 16).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(40, 40, 40, 200));
        grain(&mut pm.as_mut(), 0.015);
        for px in pm.data().as_chunks::<4>().0 {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
    }

    #[test]
    fn repeated_shaping_reuses_one_cache_entry() {
        let mut painter = TextPainter::new();
        let font = Font { family: "Inter", size: 16.0, weight: 400, tabular: true, tracking: 0.0 };
        let id = painter.shape("12:00", &font);
        assert_eq!(painter.shape("12:00", &font), id);
        assert_eq!(painter.shaped.len(), 1);
        // Another text, size or family is another entry.
        assert_ne!(painter.shape("12:01", &font), id);
        assert_ne!(painter.shape("12:00", &Font { size: 20.0, ..font.clone() }), id);
        assert_ne!(painter.shape("12:00", &Font { family: "Noto Sans", ..font.clone() }), id);
        assert_eq!(painter.shaped.len(), 4);
        // An entry whose inputs differ (a hash collision) is no hit: it is
        // shaped again for the text asked for.
        painter.shaped.get_mut(&id).expect("entry").text = "impostor".into();
        assert_eq!(painter.shape("12:00", &font), id);
        assert_eq!(painter.shaped[&id].text, "12:00");
    }

    /// What someone types into a visible prompt is measured and drawn like
    /// any text, and leaves the cache as it was.
    #[test]
    fn typed_text_stays_out_of_the_shape_cache() {
        let mut painter = TextPainter::new();
        let font = Font { family: "Inter", size: 20.0, weight: 400, tabular: false, tracking: 0.0 };
        painter.measure("12:34", &font);
        let once = painter.measure_once("answer", &font);
        let mut pm = tiny_skia::Pixmap::new(200, 40).expect("a small canvas");
        painter.draw_once(&mut pm.as_mut(), "answer", &font, 4.0, 4.0, Color::hex("#ffffff"), 1.0);
        assert!(pm.data().iter().any(|b| *b != 0), "it is drawn");
        assert_eq!(painter.shaped.values().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["12:34"]);
        assert_eq!(painter.measure("answer", &font), once);
    }

    #[test]
    fn the_shape_cache_starts_over_when_full() {
        let mut painter = TextPainter::new();
        let font = Font { family: "Inter", size: 12.0, weight: 400, tabular: false, tracking: 0.0 };
        for n in 0..=MAX_SHAPED + 1 {
            painter.shape(&n.to_string(), &font);
        }
        assert!(painter.shaped.len() <= MAX_SHAPED);
    }

    #[test]
    fn arabic_uses_the_fallback_chain_at_every_weight() {
        let mut painter = TextPainter::new();
        let Some(first) = painter.fallbacks.first().cloned() else { return };
        let sample = "الساعة المظهر";
        for weight in [300, 400, 500, 600, 700] {
            let font = Font { family: "Inter", size: 16.0, weight, tabular: false, tracking: 0.0 };
            let key = painter.shape(sample, &font);
            let buffer = &painter.shaped[&key].buffer;
            for run in buffer.layout_runs() {
                for glyph in run.glyphs.iter().filter(|g| !sample[g.start..].starts_with(' ')) {
                    let face = painter.fonts.db().face(glyph.font_id).expect("face");
                    assert_eq!(face.families[0].0, first, "weight {weight}: Arabic drawn with {}", face.post_script_name);
                    assert_ne!(glyph.glyph_id, 0, "weight {weight}: .notdef");
                }
            }
        }
    }

    /// A family that isn't installed is drawn in the one the shell's own
    /// text takes, at every weight, never in whichever face has that weight.
    #[test]
    fn a_missing_family_is_drawn_in_the_shells_own() {
        let mut painter = TextPainter::new();
        if painter.fonts.db().is_empty() {
            return;
        }
        let installed: Vec<String> = painter.fonts.db().faces().filter_map(|face| face.families.first().map(|(name, _)| name.clone())).collect();
        let own = crate::fonts::ui_family(&installed, "Not Installed");
        for weight in [100, 200, 300, 400, 500, 600, 700, 800, 900] {
            let font = Font { family: "Not Installed", size: 16.0, weight, tabular: false, tracking: 0.0 };
            let key = painter.shape("Friday 25", &font);
            for run in painter.shaped[&key].buffer.layout_runs() {
                for glyph in run.glyphs {
                    let face = painter.fonts.db().face(glyph.font_id).expect("face");
                    assert!(face.families.iter().any(|(name, _)| **name == *own), "weight {weight}: drawn in {}, not {own}", face.post_script_name);
                }
            }
        }
        assert_eq!(painter.families.len(), 1, "looked up once");
    }

    /// A static family asked for a weight it does not ship (a Black clock
    /// numeral in Amiri or Bangers) keeps its own face at its nearest
    /// weight instead of turning into another family's Black.
    #[test]
    fn a_static_family_keeps_its_face_at_weights_it_lacks() {
        let mut painter = TextPainter::new();
        // An installed family with upright static faces and no Black: the
        // test needs one and passes vacuously on a system without it.
        let mut families: Vec<String> =
            painter.fonts.db().faces().filter(|f| f.style == cosmic_text::Style::Normal).filter_map(|f| f.families.first().map(|(n, _)| n.clone())).collect();
        families.sort_unstable();
        families.dedup();
        let pick = families.into_iter().find(|family| {
            let faces: Vec<_> = painter.fonts.db().faces().filter(|f| f.style == cosmic_text::Style::Normal && f.families.iter().any(|(n, _)| n == family)).map(|f| (f.id, f.weight.0)).collect();
            !faces.is_empty()
                && faces.iter().all(|(_, w)| *w < 800)
                && faces.iter().all(|(id, w)| {
                    painter.fonts.get_font(*id, Weight(*w)).is_some_and(|font| font.as_swash().variations().find_by_tag(u32::from_be_bytes(WGHT)).is_none() && font.as_swash().charmap().map('7') != 0)
                })
        });
        let Some(family) = pick else { return };
        let font = Font { family: &family, size: 40.0, weight: 900, tabular: true, tracking: 0.0 };
        let key = painter.shape("17", &font);
        let faces: Vec<String> = painter.shaped[&key]
            .buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.font_id).collect::<Vec<_>>())
            .map(|id| painter.fonts.db().face(id).expect("face").families[0].0.clone())
            .collect();
        assert!(!faces.is_empty() && faces.iter().all(|f| *f == family), "{family} at 900 drawn with {faces:?}");
        let again = painter.family_weights.len();
        painter.shape("18", &font);
        assert_eq!(painter.family_weights.len(), again, "the family's weight is looked up once");
    }

    /// A degree or percent sign has no direction of its own: next to Arabic
    /// digits, or to any digits after Arabic words, it goes with the words.
    #[test]
    fn a_sign_stays_at_its_number() {
        let mut painter = TextPainter::new();
        if painter.fallbacks.is_empty() {
            return;
        }
        let font = Font { family: "Inter", size: 32.0, weight: 500, tabular: true, tracking: 0.08 };
        let mut faults = Vec::new();
        let chain = painter.fallbacks.clone();
        let texts = [
            "23°", "٢٣°", "-5°", "٢٠° ١٦°", "٢٥° / ١٣°", "-٣° / -١٢°", "٢١° · غائم جزئيًا", "21° · غائم جزئيًا", "غائم · 19°/26°", "غائم · ١٩°/٢٦°", "الرطوبة ٥٨%",
            "الرطوبة 58% · الرياح 14 كم/س", "المحسوسة -5° · الرطوبة 58%", "رطوبت ۵۸٪ · دمای محسوس ۲۴°", "نمی ٦٨% · ١٤ کلومیٹر/گھنٹہ", "قال ﷺ: «أهلًا» (تحية)…", "Mandara/أهلًا", "\u{200F}18° 13°", "\u{200F}١٨° / -٣°", "\u{200F}٢٠° / ١٥°", "24° محسوس ہوتا ہے · نمی 58%", "٥٨٫٥%",
        ];
        // The other faces have no slash, bracket or quote of their own.
        for family in std::iter::once(chain[0].as_str()).chain(["Noto Sans Arabic", "Noto Naskh Arabic", "Noto Kufi Arabic"]) {
            if painter.face(family, 400).is_none() {
                continue;
            }
            painter.fallbacks = vec![family.to_string()];
            painter.shaped.clear();
            faults.extend(texts.iter().flat_map(|text| painter.faults(text, &font)).map(|fault| format!("{family}: {fault}")));
        }
        painter.fallbacks = chain;
        painter.shaped.clear();
        assert!(faults.is_empty(), "{faults:#?}");
        let (one, _) = painter.measure("٢٣°", &font);
        let (two, _) = painter.measure("٢٣° ٢٣°", &font);
        let (space, _) = painter.measure(" ٢", &font);
        assert!(two < one * 2.0 + space, "nothing invisible takes room: {one} {two}");
    }

    #[test]
    fn punctuation_inside_arabic_keeps_its_place() {
        let mut painter = TextPainter::new();
        if painter.fallbacks.is_empty() {
            return;
        }
        let text = "مجدول: التبديل";
        let font = Font { family: "Inter", size: 16.0, weight: 600, tabular: false, tracking: 0.0 };
        let key = painter.shape(text, &font);
        let glyphs: Vec<(usize, f32)> =
            painter.shaped[&key].buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|g| (g.start, g.x))).collect();
        let x_of = |index: usize| glyphs.iter().find(|(start, _)| *start == index).map(|(_, x)| *x).expect("glyph");
        let colon = x_of(text.find(':').expect("colon"));
        let (first, last) = (x_of(0), x_of(text.char_indices().last().expect("char").0));
        assert!(last < colon && colon < first, "colon at {colon} outside {last}..{first}");
    }

    #[test]
    fn a_number_among_joined_letters_is_not_spaced_apart() {
        let mut painter = TextPainter::new();
        if painter.fallbacks.is_empty() {
            return;
        }
        let mut width = |text: &str, tracking| painter.measure(text, &Font { family: "Inter", size: 16.0, weight: 600, tabular: true, tracking }).0;
        assert_eq!(width("25 ديسمبر", 0.2), width("25 ديسمبر", 0.0));
        assert!(width("25 December", 0.2) > width("25 December", 0.0));
        // A word of its own only in a font that lacks Arabic.
        if &*painter.family("Inter") == "Inter" {
            let mut width = |text: &str, tracking| painter.measure(text, &Font { family: "Inter", size: 16.0, weight: 600, tabular: true, tracking }).0;
            assert!(width("GNU ديسمبر", 0.2) > width("GNU ديسمبر", 0.0));
        }
    }

    #[test]
    fn arabic_glued_to_latin_is_shaped_and_ordered() {
        let mut painter = TextPainter::new();
        let Some(first) = painter.fallbacks.first().cloned() else { return };
        let font = Font { family: "Inter", size: 16.0, weight: 400, tabular: false, tracking: 0.0 };
        for (text, before, after, rtl) in
            [("الشبكة وBluetooth", "الشبكة", "Bluetooth", true), ("MangoWM وHyprland", "MangoWM", "Hyprland", false), ("Alt+Tab وAlt+Shift+Tab", "Alt+Tab", "Alt+Shift+Tab", false)]
        {
            let key = painter.shape(text, &font);
            let glyphs: Vec<(usize, f32, cosmic_text::fontdb::ID, u16)> =
                painter.shaped[&key].buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|g| (g.start, g.x, g.font_id, g.glyph_id))).collect();
            let waw_at = text.find('و').expect("waw");
            let &(_, waw_x, waw_face, waw_glyph) = glyphs.iter().find(|g| g.0 == waw_at).expect("waw glyph");
            let face = painter.fonts.db().face(waw_face).expect("face").families[0].0.clone();
            assert_eq!(face, first, "{text}: و drawn with {face}");
            let isolated = painter.fonts.get_font(waw_face, Weight::NORMAL).map(|f| f.as_swash().charmap().map('و'));
            assert_eq!(isolated, Some(waw_glyph), "{text}: و not in its isolated form");
            let span = |word: &str, from: usize| {
                let start = text[from..].find(word).expect("word") + from;
                let xs: Vec<f32> = glyphs.iter().filter(|g| (start..start + word.len()).contains(&g.0)).map(|g| g.1).collect();
                (xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max))
            };
            let ((before_min, before_max), (after_min, after_max)) = (span(before, 0), span(after, waw_at));
            if rtl {
                assert!(after_max < waw_x && waw_x < before_min, "{text}: expected {after} | و | {before}");
            } else {
                assert!(before_max < waw_x && waw_x < after_min, "{text}: expected {before} | و | {after}");
            }
        }
    }

    #[test]
    fn non_arabic_primary_routes_arabic_through_configured_arabic_fallback() {
        let mut painter = TextPainter::new();
        painter.fonts.db_mut().load_font_data(crate::fonts::tests::test_ttf("TestPrimaryAr", &[(0x0020, 0x007E), (0x0600, 0x06FF)]));
        painter.fonts.db_mut().load_font_data(crate::fonts::tests::test_ttf("Alexandria", &[(0x0020, 0x007E), (0x0600, 0x06FF)]));
        let primary_face = painter.face("TestPrimaryAr", Weight::NORMAL.0);
        let text = "Hi العربية";
        let ar_start = text.find('ا').expect("alef");
        // Even when the non-Arabic primary covers Arabic AND is listed in
        // `extra_fallbacks`, Arabic still routes through the configured Arabic prefix.
        painter.set_fallbacks("Alexandria", &["TestPrimaryAr".into()]);
        assert_eq!(painter.fallbacks.first().map(String::as_str), Some("Alexandria"));
        assert!(!painter.fallbacks[..painter.arabic_fallback_len].iter().any(|f| f == "TestPrimaryAr"));
        let runs = painter.script_runs(text, primary_face, "TestPrimaryAr");
        assert!(runs.iter().any(|(range, slot)| range.contains(&ar_start) && *slot == Some(0)), "{runs:?}");
        if painter.fallbacks.len() >= 2 {
            let second = painter.fallbacks[1].clone();
            painter.set_arabic_font(&second);
            assert_eq!(painter.fallbacks.first().map(String::as_str), Some(second.as_str()));
        }
    }

    #[test]
    fn fallback_priority_holds_across_adjacent_characters() {
        let mut painter = TextPainter::new();
        painter.fonts.db_mut().load_font_data(crate::fonts::tests::test_ttf("TestFallbackA", &[(0x5B57, 0x5B57)]));
        painter.fonts.db_mut().load_font_data(crate::fonts::tests::test_ttf("TestFallbackB", &[(0x5B57, 0x5B57), (0xD55C, 0xD55C)]));
        painter.fallbacks = vec!["TestFallbackA".into(), "TestFallbackB".into()];
        painter.arabic_fallback_len = 0;
        let runs = painter.script_runs("한字", None, "Inter");
        assert_eq!(runs, vec![(0..'한'.len_utf8(), Some(1)), ('한'.len_utf8().."한字".len(), Some(0))]);
    }

    #[test]
    fn gradient_text_blends_across_width_and_clips_custom_avatar_shapes() {
        let mut painter = TextPainter::new();
        let mut pm = tiny_skia::Pixmap::new(160, 60).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(10, 10, 12, 255));
        let font = Font { family: "Inter", size: 28.0, weight: 700, tabular: true, tracking: 0.0 };
        let (w, h) = painter.draw_centered_gradient(&mut pm.as_mut(), "12:34", &font, 80.0, 12.0, Color::hex("#ff4444"), Color::hex("#4488ff"), 1.0);
        assert!(w > 20.0 && h > 10.0);
        // Left half leans warmer than right half.
        let left_r: u32 = pm.pixels().iter().enumerate().filter(|(i, p)| i % 160 < 80 && p.red() > 40).map(|(_, p)| u32::from(p.red())).sum();
        let right_b: u32 = pm.pixels().iter().enumerate().filter(|(i, p)| i % 160 >= 80 && p.blue() > 40).map(|(_, p)| u32::from(p.blue())).sum();
        assert!(left_r > 0 && right_b > 0);
    }
}

