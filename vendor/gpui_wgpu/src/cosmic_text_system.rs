use anyhow::{Context as _, Ok, Result};
use collections::HashMap;
use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, Font as CosmicTextFont,
    FontFeatures as CosmicFontFeatures, FontSystem, ShapeBuffer, ShapeLine, Stretch, Style, Weight,
};
use gpui::{
    Bounds, DevicePixels, FallbackFontClass, Font, FontFallbacks, FontFeatures, FontId,
    FontMetrics, FontRun, GlyphId, IsZero as _, LineLayout, MissingGlyph, MissingGlyphSink, Pixels,
    PlatformTextSystem, RenderGlyphParams, SUBPIXEL_VARIANTS_X, SUBPIXEL_VARIANTS_Y, ShapedGlyph,
    ShapedRun, SharedString, Size, TextRenderingMode, point, size,
};

use itertools::Itertools;
use parking_lot::RwLock;
use smallvec::SmallVec;
use std::{
    borrow::Cow,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use swash::{
    scale::{Render, ScaleContext, Source, StrikeWith},
    zeno::{Format, Vector},
};
use unicode_segmentation::UnicodeSegmentation;

pub struct CosmicTextSystem(RwLock<CosmicTextSystemState>);

// ── Mandara patch 6: script fallback chain + variable weights ───────────
// See `MANDARA-PATCHES.md` § 6.

/// Families tried, in order, for characters a font without its own
/// `FontFallbacks` cannot render (e.g. Arabic in Inter), together with how
/// many leading entries belong to the Arabic fallback chain.
static DEFAULT_FALLBACKS: std::sync::RwLock<(Vec<String>, usize)> =
    std::sync::RwLock::new((Vec::new(), 0));
/// Bumped whenever `DEFAULT_FALLBACKS` changes, so text systems re-resolve it.
static DEFAULT_FALLBACKS_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Sets the process-wide fallback chain used for every font that has no
/// `FontFallbacks` of its own (Mandara patch). Families that are not
/// installed are skipped. Each fallback family is matched at the weight it
/// actually provides closest to the requested one (CSS font matching), so a
/// semibold run never escapes to an unrelated face that happens to ship a 600.
pub fn set_default_font_fallbacks(families: Vec<String>) {
    let arabic_len = families.len();
    set_default_font_fallbacks_with_arabic_len(families, arabic_len);
}

/// Same as [`set_default_font_fallbacks`], while keeping the leading
/// `arabic_len` Arabic-chain families separate from later user or script
/// fallbacks so listing a non-Arabic primary as an extra fallback never
/// disables forced Arabic fallback.
pub fn set_default_font_fallbacks_with_arabic_len(families: Vec<String>, arabic_len: usize) {
    let arabic_len = arabic_len.min(families.len());
    let mut current = DEFAULT_FALLBACKS
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if current.0 != families || current.1 != arabic_len {
        *current = (families, arabic_len);
        DEFAULT_FALLBACKS_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

// ── Mandara patch 24: CJK faces in the common fallback ─────────────────
// See `MANDARA-PATCHES.md` § 24.

/// CJK families tried after cosmic-text's common fallbacks, after the one
/// that matches the locale. They draw the CJK punctuation and full-width
/// forms (`、` `，` `。`), which are script `Common`: cosmic-text has no script
/// fallback for them, and its own common list (Noto Sans, DejaVu, symbols,
/// emoji) lacks them, so it tried every face in the database in turn, which
/// mapped each one's file and kept its shaper for the life of the process
/// (162 files on the GPUI Universe page, all for three marks that GPUI's
/// line wrapper measures one character at a time).
const CJK_COMMON_FALLBACKS: &[&str] = &[
    "Noto Sans CJK SC",
    "Noto Sans CJK TC",
    "Noto Sans CJK HK",
    "Noto Sans CJK JP",
    "Noto Sans CJK KR",
    "Source Han Sans SC",
    "Source Han Sans",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Droid Sans Fallback",
];

/// The `CJK_COMMON_FALLBACKS` family for `locale`'s language and region.
fn locale_cjk_family(locale: &str) -> &'static str {
    let lower = locale.to_ascii_lowercase().replace('_', "-");
    let lang = lower.split('-').next().unwrap_or_default();
    match lang {
        "ja" => "Noto Sans CJK JP",
        "ko" => "Noto Sans CJK KR",
        "zh" if lower.contains("-hk") || lower.contains("-mo") => "Noto Sans CJK HK",
        "zh" if lower.contains("-tw") || lower.contains("-hant") => "Noto Sans CJK TC",
        _ => "Noto Sans CJK SC",
    }
}

/// Families drawn only where they were asked for by name, never picked as a
/// fallback, however few fonts are installed (Mandara patch 24).
pub const NEVER_FALLBACK: &[&str] = &["Cairo"];

/// cosmic-text's platform fallback with the CJK families appended to its
/// common list (the locale's first) and without [`NEVER_FALLBACK`].
struct MandaraFallback {
    common: Vec<&'static str>,
}

impl MandaraFallback {
    fn new(locale: &str) -> Self {
        use cosmic_text::Fallback as _;
        let platform = cosmic_text::PlatformFallback.common_fallback();
        let first = locale_cjk_family(locale);
        let mut common = Vec::with_capacity(platform.len() + CJK_COMMON_FALLBACKS.len());
        common.extend_from_slice(platform);
        common.push(first);
        common.extend(CJK_COMMON_FALLBACKS.iter().copied().filter(|family| *family != first));
        Self { common }
    }
}

impl cosmic_text::Fallback for MandaraFallback {
    fn common_fallback(&self) -> &[&'static str] {
        &self.common
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        NEVER_FALLBACK
    }

    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        cosmic_text::Fallback::script_fallback(&cosmic_text::PlatformFallback, script, locale)
    }
}

/// A font system with every installed face and [`MandaraFallback`].
pub fn system_font_system() -> FontSystem {
    let (locale, db) = FontSystem::new().into_locale_and_db();
    let fallback = MandaraFallback::new(&locale);
    FontSystem::new_with_locale_and_db_and_fallback(locale, db, fallback)
}

/// Narrowest word space (em) in text drawn by a fallback-chain face. A
/// 0.22 em space, next to Arabic letters that overhang their advance (a
/// final ح), made «البحث في» read as one word at 12–13 px; Noto Sans Arabic
/// uses 0.26 em, Alexandria 0.27 em and Inter 0.28 em.
const FALLBACK_MIN_WORD_SPACE_EM: f32 = 0.34;

/// Characters that share one answer of `fallback_weight` (Mandara patch 6):
/// a face has a script or lacks it.
const CHARACTER_BLOCK: u32 = 0x100;

/// The `wght` axis tag.
const WGHT: [u8; 4] = *b"wght";
/// CSS font matching: requests in `[400, 500]` first look upward to 500.
const CSS_NORMAL_WEIGHT: u16 = 400;
const CSS_MEDIUM_WEIGHT: u16 = 500;

/// The weight CSS font matching picks for `wanted` among `available`
/// (CSS Fonts 4 § 5.2). `None` when `available` is empty.
pub fn css_nearest_weight(wanted: u16, available: &[u16]) -> Option<u16> {
    let below = || available.iter().copied().filter(|w| *w < wanted).max();
    let above = || available.iter().copied().filter(|w| *w > wanted).min();
    if available.contains(&wanted) {
        return Some(wanted);
    }
    if (CSS_NORMAL_WEIGHT..=CSS_MEDIUM_WEIGHT).contains(&wanted) {
        available
            .iter()
            .copied()
            .filter(|w| *w > wanted && *w <= CSS_MEDIUM_WEIGHT)
            .min()
            .or_else(below)
            .or_else(above)
    } else if wanted < CSS_NORMAL_WEIGHT {
        below().or_else(above)
    } else {
        above().or_else(below)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    family: SharedString,
    features: FontFeatures,
    fallbacks: Option<FontFallbacks>,
}

impl FontKey {
    fn new(family: SharedString, features: FontFeatures, fallbacks: Option<FontFallbacks>) -> Self {
        Self {
            family,
            features,
            fallbacks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LoadedFontKey {
    database_id: cosmic_text::fontdb::ID,
    font: FontKey,
}

struct CosmicTextSystemState {
    font_system: FontSystem,
    scratch: ShapeBuffer,
    swash_scale_context: ScaleContext,
    pending_glyph_images: HashMap<RenderGlyphParams, swash::scale::image::Image>,
    /// Contains all already loaded fonts, including all faces. Indexed by `FontId`.
    loaded_fonts: Vec<LoadedFont>,
    loaded_font_ids_by_key: HashMap<LoadedFontKey, FontId>,
    /// Caches the `FontId`s associated with a specific family to avoid iterating the font database
    /// for every font face in a family.
    font_ids_by_family_cache: HashMap<FontKey, SmallVec<[FontId; 4]>>,
    /// Mandara patch 23: every face of a family by its requested name, in
    /// database order, so a primary font loads only the face it matches.
    family_faces_cache: HashMap<SharedString, SmallVec<[cosmic_text::fontdb::ID; 8]>>,
    system_font_fallback: String,
    missing_glyph_sink: Option<Arc<dyn MissingGlyphSink>>,
    /// Mandara patch 6: the resolved `DEFAULT_FALLBACKS`, its Arabic-chain
    /// prefix length, and its generation.
    default_chain: Arc<[(FontId, SharedString)]>,
    default_arabic_chain_len: usize,
    default_chain_generation: u64,
    /// `(family, requested weight, italic)` → weight to request from that family.
    fallback_weight_cache: HashMap<(SharedString, u16, bool, u32), Weight>,
    /// `wght` axis range per face (`None`: not a variable-weight face).
    wght_axis_cache: HashMap<cosmic_text::fontdb::ID, Option<(f32, f32)>>,
    /// `(static font, weight)` → its variable-weight instance.
    weight_instances: HashMap<(FontId, u16), FontId>,
}

struct LoadedFont {
    font: Arc<CosmicTextFont>,
    features: CosmicFontFeatures,
    has_color_glyphs: bool,
    /// resolved at load time so `layout_line` shares one chain across faces.
    /// `Arc` keeps clone cheap on the per-run hot path.
    user_fallback_chain: Arc<[(FontId, SharedString)]>,
    /// Mandara patch 6: for an instance of a variable face, the weight it is
    /// shaped at and the normalized axis coordinates it is drawn with.
    instance_weight: Option<Weight>,
    coords: SmallVec<[i16; 4]>,
    /// Mandara patch 25: its own font was removed and `font` stands in for
    /// it. Never handed out again: glyph caches still hold the old one's
    /// pictures under this id.
    removed: bool,
}

struct FontMatchProperties {
    primary_family_name: SharedString,
    stretch: Stretch,
    style: Style,
    weight: Weight,
    features: CosmicFontFeatures,
    fallback_chain: Arc<[(FontId, SharedString)]>,
    arabic_fallback_len: usize,
}

impl FontMatchProperties {
    fn attributes<'a>(&'a self, font_id: FontId, family_name: &'a str) -> Attrs<'a> {
        Attrs::new()
            .metadata(font_id.0)
            .family(Family::Name(family_name))
            .stretch(self.stretch)
            .style(self.style)
            .weight(self.weight)
            .font_features(self.features.clone())
    }
}

impl CosmicTextSystem {
    /// Returns the selected face's weight and style, which may differ from the request.
    pub fn font_weight_and_style(
        &self,
        font_id: FontId,
    ) -> Result<(gpui::FontWeight, gpui::FontStyle)> {
        let state = self.0.read();
        let font = state
            .loaded_fonts
            .get(font_id.0)
            .context("invalid font ID")?;
        let face = state
            .font_system
            .db()
            .face(font.font.id())
            .context("font face not found")?;
        let style = match face.style {
            cosmic_text::Style::Normal => gpui::FontStyle::Normal,
            cosmic_text::Style::Italic => gpui::FontStyle::Italic,
            cosmic_text::Style::Oblique => gpui::FontStyle::Oblique,
        };
        let weight = font.instance_weight.unwrap_or(face.weight);
        Ok((gpui::FontWeight(weight.0 as f32), style))
    }

    /// Mandara patch 6: the face a font id draws with, for diagnostics and
    /// tests: its first family name, the weight it is drawn at (a variable
    /// instance's weight, else the face's), and its substitution (GSUB)
    /// feature tags, e.g. `init`/`medi`/`fina` for Arabic joining.
    pub fn face_summary(&self, font_id: FontId) -> Option<(String, u16, Vec<String>)> {
        let state = self.0.read();
        let font = state.loaded_fonts.get(font_id.0)?;
        let face = state.font_system.db().face(font.font.id())?;
        let family = face.families.first()?.0.clone();
        let weight = font.instance_weight.unwrap_or(face.weight).0;
        let substitutions = font
            .font
            .as_swash()
            .features()
            .filter(|feature| feature.action() == swash::Action::Substitution)
            .map(|feature| String::from_utf8_lossy(&feature.tag().to_be_bytes()).into_owned())
            .collect();
        Some((family, weight, substitutions))
    }

    /// Mandara patch 24: how many font files this text system has mapped
    /// (each file once, however many of its faces are in use).
    pub fn mapped_font_files(&self) -> usize {
        let state = self.0.read();
        let mut paths: Vec<&std::path::Path> = state
            .font_system
            .db()
            .faces()
            .filter_map(|face| match &face.source {
                cosmic_text::fontdb::Source::SharedFile(path, _) => Some(path.as_path()),
                _ => None,
            })
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths.len()
    }

    /// Mandara patch 25: makes the faces read from files below `dir` exactly
    /// those of `files`. The new files are read before the lock is taken, so
    /// a call from a background thread never holds up drawing for them. See
    /// `MANDARA-PATCHES.md` § 25.
    fn sync_files(&self, dir: &std::path::Path, files: &[std::path::PathBuf]) -> bool {
        use cosmic_text::fontdb::{Database, ID, Source};
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let wanted: collections::HashSet<&std::path::Path> = files.iter().map(|file| file.as_path()).collect();
        let mut known: collections::HashSet<std::path::PathBuf> = Default::default();
        let mut gone: Vec<ID> = Vec::new();
        for face in self.0.read().font_system.db().faces() {
            let (Source::File(path) | Source::SharedFile(path, _)) = &face.source else {
                continue;
            };
            if !path.starts_with(dir) {
                continue;
            }
            if wanted.contains(path.as_path()) {
                known.insert(path.clone());
            } else {
                gone.push(face.id);
            }
        }
        let mut new = Database::new();
        for file in files.iter().filter(|file| !known.contains(*file)) {
            if let Err(error) = new.load_font_file(file) {
                log::warn!("font file {}: {error}", file.display());
            }
        }
        if gone.is_empty() && new.is_empty() {
            return false;
        }
        self.0.write().change_faces(&gone, new.faces().cloned().collect());
        true
    }

    /// Builds reports for unresolved source indices after an outer text system
    /// has applied its own fallback.
    pub fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        self.0
            .read()
            .missing_glyphs(text, font_runs, missing_text_indices)
    }

    pub fn new(system_font_fallback: &str) -> Self {
        let font_system = system_font_system();

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: HashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: HashMap::default(),
            font_ids_by_family_cache: HashMap::default(),
            family_faces_cache: HashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_glyph_sink: None,
            default_chain: Arc::from(Vec::new()),
            default_arabic_chain_len: 0,
            default_chain_generation: 0,
            fallback_weight_cache: HashMap::default(),
            wght_axis_cache: HashMap::default(),
            weight_instances: HashMap::default(),
        }))
    }

    pub fn new_without_system_fonts(system_font_fallback: &str) -> Self {
        let font_system = FontSystem::new_with_locale_and_db(
            "en-US".to_string(),
            cosmic_text::fontdb::Database::new(),
        );

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: HashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: HashMap::default(),
            font_ids_by_family_cache: HashMap::default(),
            family_faces_cache: HashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_glyph_sink: None,
            default_chain: Arc::from(Vec::new()),
            default_arabic_chain_len: 0,
            default_chain_generation: 0,
            fallback_weight_cache: HashMap::default(),
            wght_axis_cache: HashMap::default(),
            weight_instances: HashMap::default(),
        }))
    }
}

impl PlatformTextSystem for CosmicTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.write().add_fonts(fonts)
    }

    // Mandara patch 25.
    fn sync_font_files(&self, dir: &std::path::Path, files: &[std::path::PathBuf]) -> Result<bool> {
        Ok(self.sync_files(dir, files))
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.0.write().missing_glyph_sink = sink;
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut result = self
            .0
            .read()
            .font_system
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|family| family.0.clone()))
            .collect_vec();
        result.sort_unstable();
        result.dedup();
        result
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let mut state = self.0.write();
        // Mandara patch 23: only the face that matches is loaded.
        let best = state.load_primary_face(font)?;

        // Mandara patch 6: a variable face serves every weight on its axis.
        Ok(state.weight_instance(best, Weight(font.weight.0.round() as u16)))
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.0.write().prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        let state = self.0.read();
        let loaded_font = state.loaded_font(font_id);
        let metrics = loaded_font.font.as_swash().metrics(&loaded_font.coords);

        FontMetrics {
            units_per_em: metrics.units_per_em as u32,
            ascent: metrics.ascent,
            descent: -metrics.descent,
            line_gap: metrics.leading,
            underline_position: metrics.underline_offset,
            underline_thickness: metrics.stroke_size,
            cap_height: metrics.cap_height,
            x_height: metrics.x_height,
            bounding_box: Bounds {
                origin: point(0.0, 0.0),
                size: size(metrics.max_width, metrics.ascent + metrics.descent),
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        let lock = self.0.read();
        let loaded_font = lock.loaded_font(font_id);
        let glyph_metrics = loaded_font.font.as_swash().glyph_metrics(&loaded_font.coords);
        let glyph_id = glyph_id.0 as u16;
        Ok(Bounds {
            origin: point(0.0, 0.0),
            size: size(
                glyph_metrics.advance_width(glyph_id),
                glyph_metrics.advance_height(glyph_id),
            ),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.write().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.write().rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.write().layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        TextRenderingMode::Subpixel
    }

    // Mandara patch 6: report fallback-chain changes so GPUI drops cached line layouts.
    fn font_fallbacks_generation(&self) -> usize {
        DEFAULT_FALLBACKS_GENERATION.load(Ordering::Acquire) as usize
    }
}

impl CosmicTextSystemState {
    fn loaded_font(&self, font_id: FontId) -> &LoadedFont {
        &self.loaded_fonts[font_id.0]
    }

    fn font_match_properties(&self, font_id: FontId) -> Option<FontMatchProperties> {
        let loaded_font = self.loaded_font(font_id);
        let Some(face) = self.font_system.db().face(loaded_font.font.id()) else {
            log::warn!("font face not found in database for font_id {:?}", font_id);
            return None;
        };
        let Some(first_family) = face.families.first() else {
            log::warn!("font face has no family names for font_id {:?}", font_id);
            return None;
        };

        // Mandara patch 6: fonts without their own chain use the default one.
        let (fallback_chain, arabic_fallback_len) = if loaded_font.user_fallback_chain.is_empty() {
            (Arc::clone(&self.default_chain), self.default_arabic_chain_len)
        } else {
            let len = loaded_font.user_fallback_chain.len();
            (Arc::clone(&loaded_font.user_fallback_chain), len)
        };
        Some(FontMatchProperties {
            primary_family_name: first_family.0.clone().into(),
            stretch: face.stretch,
            style: face.style,
            weight: loaded_font.instance_weight.unwrap_or(face.weight),
            features: loaded_font.features.clone(),
            fallback_chain,
            arabic_fallback_len,
        })
    }

    fn prewarm_fonts(&mut self, font_ids: &[FontId]) {
        self.sync_default_chain();
        for &font_id in font_ids {
            let Some(properties) = self.font_match_properties(font_id) else {
                continue;
            };
            let primary_attributes =
                properties.attributes(font_id, &properties.primary_family_name);
            self.font_system.get_font_matches(&primary_attributes);

            for (fallback_id, fallback_name) in &*properties.fallback_chain {
                let fallback_attributes = properties.attributes(*fallback_id, fallback_name);
                self.font_system.get_font_matches(&fallback_attributes);
            }
        }
    }

    #[profiling::function]
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.font_ids_by_family_cache.clear();
        self.family_faces_cache.clear();
        // Mandara patch 6: new faces may change chains and weight matches.
        self.fallback_weight_cache.clear();
        self.default_chain_generation = u64::MAX;
        let db = self.font_system.db_mut();
        for bytes in fonts {
            db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes)));
        }
        Ok(())
    }

    /// Mandara patch 25: takes the faces `gone` out of the database and puts
    /// `new` in.
    fn change_faces(&mut self, gone: &[cosmic_text::fontdb::ID], new: Vec<cosmic_text::fontdb::FaceInfo>) {
        use cosmic_text::fontdb::Source;
        self.font_ids_by_family_cache.clear();
        self.family_faces_cache.clear();
        self.fallback_weight_cache.clear();
        self.default_chain_generation = u64::MAX;
        let db = self.font_system.db_mut();
        // Only a face text was drawn with has its file mapped.
        let read = gone.iter().any(|id| db.face(*id).is_some_and(|face| matches!(face.source, Source::SharedFile(..))));
        for id in gone {
            db.remove_face(*id);
        }
        for face in new {
            db.push_face_info(face);
        }
        if read {
            self.forget_faces(gone);
        }
    }

    /// Mandara patch 25: lets go of everything read from the faces `gone`,
    /// which are no longer in the database. cosmic-text keeps every font it
    /// has read and has no way to drop one, so its system is built anew
    /// around the same database, and the fonts in use are taken from it. A
    /// `FontId` is an index others hold on to, so a removed font's entry
    /// stays, drawing with another font until the next layout asks again.
    fn forget_faces(&mut self, gone: &[cosmic_text::fontdb::ID]) {
        let empty = FontSystem::new_with_locale_and_db(String::new(), cosmic_text::fontdb::Database::new());
        let (locale, db) = std::mem::replace(&mut self.font_system, empty).into_locale_and_db();
        let fallback = MandaraFallback::new(&locale);
        self.font_system = FontSystem::new_with_locale_and_db_and_fallback(locale, db, fallback);
        for id in gone {
            self.wght_axis_cache.remove(id);
        }
        let removed: Vec<bool> = self.loaded_fonts.iter().map(|loaded| gone.contains(&loaded.font.id())).collect();
        self.loaded_font_ids_by_key.retain(|key, _| !gone.contains(&key.database_id));
        self.weight_instances.retain(|(base, _), _| !removed[base.0]);
        self.pending_glyph_images.retain(|params, _| !removed[params.font_id.0]);
        for (loaded, removed) in self.loaded_fonts.iter_mut().zip(&removed) {
            if !removed {
                let weight = loaded.instance_weight.unwrap_or(Weight::NORMAL);
                if let Some(font) = self.font_system.get_font(loaded.font.id(), weight) {
                    loaded.font = font;
                }
            }
        }
        let stand_in = removed.iter().position(|removed| !removed).map(|ix| Arc::clone(&self.loaded_fonts[ix].font));
        let empty_chain: Arc<[(FontId, SharedString)]> = Arc::from(Vec::new());
        self.default_chain = Arc::clone(&empty_chain);
        for ix in 0..self.loaded_fonts.len() {
            let loaded = &mut self.loaded_fonts[ix];
            if removed[ix] {
                if let Some(font) = &stand_in {
                    loaded.font = Arc::clone(font);
                }
                loaded.removed = true;
                loaded.instance_weight = None;
                loaded.coords = SmallVec::new();
                loaded.user_fallback_chain = Arc::clone(&empty_chain);
            } else if loaded.user_fallback_chain.iter().any(|(id, _)| removed[id.0]) {
                loaded.user_fallback_chain = loaded.user_fallback_chain.iter().filter(|(id, _)| !removed[id.0]).cloned().collect();
            }
        }
    }

    /// Mandara patch 23: the face of `font.family` that best matches its
    /// weight and style among those that can be primary, loaded alone. The
    /// family's other faces (every other weight, slant and width) are
    /// neither parsed nor mapped until a request matches them: loading them
    /// all mapped each face's file and built its shaper data for the life
    /// of the process, while an interface draws a few weights of a family.
    /// Picks the face [`find_best_match`] would pick among the eligible
    /// faces, as loading the whole family did.
    #[profiling::function]
    fn load_primary_face(&mut self, font: &Font) -> Result<FontId> {
        let user_fallback_chain = self.user_fallback_chain(&font.features, font.fallbacks.as_ref())?;
        let loaded_font_key = FontKey::new(font.family.clone(), font.features.clone(), font.fallbacks.clone());
        let mut faces = self.family_faces(&font.family);
        let cosmic_features = cosmic_font_features(&font.features)?;
        while !faces.is_empty() {
            let ix = find_best_match(font, &faces, self.font_system.db())?;
            // `remove`, not `swap_remove`: ties keep database order.
            let database_id = faces.remove(ix);
            let postscript_name = self
                .font_system
                .db()
                .face(database_id)
                .map(|face| face.post_script_name.clone())
                .unwrap_or_default();
            let key = LoadedFontKey {
                database_id,
                font: loaded_font_key.clone(),
            };
            if let Some(&font_id) = self.loaded_font_ids_by_key.get(&key) {
                // A script-only face may already be cached as a fallback.
                let has_m = self.loaded_fonts[font_id.0].font.as_swash().charmap().map('m') != 0;
                if !can_be_primary(has_m, &postscript_name) {
                    continue;
                }
                self.loaded_fonts[font_id.0].user_fallback_chain = Arc::clone(&user_fallback_chain);
                return Ok(font_id);
            }
            let loaded = self
                .font_system
                .get_font(database_id, cosmic_text::Weight::NORMAL)
                .context("Could not load font")?;
            // See `load_family`: a face without 'm' can't be measured as a
            // primary font, but stays in the database for fallback.
            if !can_be_primary(loaded.as_swash().charmap().map('m') != 0, &postscript_name) {
                continue;
            }
            let font_id = FontId(self.loaded_fonts.len());
            self.loaded_fonts.push(LoadedFont {
                font: loaded,
                features: cosmic_features,
                has_color_glyphs: has_color_glyphs(self.font_system.db(), database_id),
                user_fallback_chain,
                instance_weight: None,
                coords: SmallVec::new(),
                removed: false,
            });
            self.loaded_font_ids_by_key.insert(key, font_id);
            return Ok(font_id);
        }
        anyhow::bail!("requested font family contains no font matching the other parameters")
    }

    /// Mandara patch 23: the database ids of `family`'s faces (after the
    /// system font name is resolved), in database order; one database pass
    /// per family.
    fn family_faces(&mut self, family: &SharedString) -> SmallVec<[cosmic_text::fontdb::ID; 8]> {
        if let Some(faces) = self.family_faces_cache.get(family) {
            return faces.clone();
        }
        let name = gpui::font_name_with_fallbacks(family, &self.system_font_fallback);
        let faces: SmallVec<[cosmic_text::fontdb::ID; 8]> = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|(face_family, _)| face_family.as_str() == name))
            .map(|face| face.id)
            .collect();
        self.family_faces_cache.insert(family.clone(), faces.clone());
        faces
    }

    /// A font's own fallback families (`Font::fallbacks`), resolved to their
    /// first primary-capable face each; missing families are dropped so a
    /// typo in settings still lets the primary family load.
    fn user_fallback_chain(
        &mut self,
        features: &FontFeatures,
        fallbacks: Option<&FontFallbacks>,
    ) -> Result<Arc<[(FontId, SharedString)]>> {
        let Some(fallbacks) = fallbacks.filter(|fallbacks| !fallbacks.fallback_list().is_empty()) else {
            return Ok(Arc::from(Vec::new()));
        };
        let mut chain: Vec<(FontId, SharedString)> = Vec::new();
        for fallback_name in fallbacks.fallback_list() {
            let fb_key = FontKey::new(SharedString::from(fallback_name.clone()), features.clone(), None);
            let fb_ids = if let Some(cached) = self.font_ids_by_family_cache.get(&fb_key) {
                cached.clone()
            } else {
                let loaded = self.load_family(fallback_name, features, None)?;
                self.font_ids_by_family_cache.insert(fb_key.clone(), loaded.clone());
                loaded
            };
            let Some(&fb_id) = fb_ids.first() else {
                continue;
            };
            let db_id = self.loaded_fonts[fb_id.0].font.id();
            if let Some(face) = self.font_system.db().face(db_id)
                && let Some(family) = face.families.first()
            {
                chain.push((fb_id, SharedString::from(family.0.clone())));
            }
        }
        Ok(Arc::from(chain))
    }

    /// Mandara patch: loads faces eligible for primary text measurements.
    /// Rechecks primary acceptance even for a cached script fallback.
    /// Patch 23: only a font's own fallback families still load whole.
    #[profiling::function]
    fn load_family(
        &mut self,
        name: &str,
        features: &FontFeatures,
        fallbacks: Option<&FontFallbacks>,
    ) -> Result<SmallVec<[FontId; 4]>> {
        let loaded_font_key = FontKey::new(
            SharedString::from(name.to_owned()),
            features.clone(),
            fallbacks.cloned(),
        );

        // recurse with `fallbacks = None` so a fallback family cannot pull in
        // another chain.
        let user_fallback_chain = self.user_fallback_chain(features, fallbacks)?;

        let name = gpui::font_name_with_fallbacks(name, &self.system_font_fallback);

        let families = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|family| *name == family.0))
            .map(|face| (face.id, face.post_script_name.clone()))
            .collect::<SmallVec<[_; 4]>>();

        let cosmic_features = cosmic_font_features(features)?;

        let mut loaded_font_ids = SmallVec::new();
        for (database_id, postscript_name) in families {
            let key = LoadedFontKey {
                database_id,
                font: loaded_font_key.clone(),
            };
            if let Some(&font_id) = self.loaded_font_ids_by_key.get(&key) {
                // A script-only face may already be cached as a fallback.
                let has_m = self.loaded_fonts[font_id.0].font.as_swash().charmap().map('m') != 0;
                if !can_be_primary(has_m, &postscript_name) {
                    continue;
                }
                self.loaded_fonts[font_id.0].user_fallback_chain = Arc::clone(&user_fallback_chain);
                loaded_font_ids.push(font_id);
                continue;
            }

            let font = self
                .font_system
                .get_font(database_id, cosmic_text::Weight::NORMAL)
                .context("Could not load font")?;

            // This only decides whether a face can be a primary font. The
            // editor measures layout with the width of 'm' and would panic
            // without it.
            //
            // Don't remove the face from the font database. Arabic, Devanagari
            // and emoji fonts often have no Latin glyphs, and they are exactly
            // what cosmic-text falls back to when the primary font lacks a
            // glyph.
            //
            // Mandara patch 8: a known colour emoji font may be primary too,
            // for text that is only emoji (Mandara asks for it by name only
            // there); otherwise its glyphs are reached only through the
            // fallback, which picks a text font's flat symbol first.
            if !can_be_primary(font.as_swash().charmap().map('m') != 0, &postscript_name) {
                continue;
            };

            let font_id = FontId(self.loaded_fonts.len());
            loaded_font_ids.push(font_id);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: cosmic_features.clone(),
                has_color_glyphs: has_color_glyphs(self.font_system.db(), database_id),
                user_fallback_chain: Arc::clone(&user_fallback_chain),
                instance_weight: None,
                coords: SmallVec::new(),
                removed: false,
            });
            self.loaded_font_ids_by_key.insert(key, font_id);
        }

        Ok(loaded_font_ids)
    }

    /// Mandara patch 6: re-resolves `DEFAULT_FALLBACKS` after it changed.
    fn sync_default_chain(&mut self) {
        let generation = DEFAULT_FALLBACKS_GENERATION.load(Ordering::Relaxed);
        if generation == self.default_chain_generation {
            return;
        }
        let (families, arabic_len) = DEFAULT_FALLBACKS
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut chain: Vec<(FontId, SharedString)> = Vec::with_capacity(families.len());
        let mut arabic_chain_len = 0usize;
        for (ix, family) in families.iter().enumerate() {
            if let Some(id) = self.load_chain_face(family)
                && !chain.iter().any(|(_, name)| name.as_ref() == family.as_str())
            {
                chain.push((id, SharedString::from(family.clone())));
                if ix < arabic_len {
                    arabic_chain_len = chain.len();
                }
            }
        }
        self.default_chain = Arc::from(chain);
        self.default_arabic_chain_len = arabic_chain_len;
        self.default_chain_generation = generation;
    }

    /// Mandara patch 11: the face of `family` that stands for it in the
    /// default chain (its charmap decides coverage): the upright face
    /// closest to regular, loaded alone. A fallback can lack Latin glyphs.
    /// Loading the whole family (every weight,
    /// width and slant) mapped all of their files and shaper data although
    /// text in the chain's script asks cosmic-text for the face it needs at
    /// its weight anyway: for an English interface, five Arabic families'
    /// 53 files for a script that may never appear.
    /// Shares the loaded-face cache with primary fonts, which must recheck
    /// their own eligibility before reuse. The selected fallback does not
    /// attach another user fallback chain.
    fn load_chain_face(&mut self, family: &str) -> Option<FontId> {
        let name = gpui::font_name_with_fallbacks(family, &self.system_font_fallback);
        // Upright first, then nearest to regular; ties keep database order.
        let database_id = self.font_system.db().faces()
            .filter(|face| face.families.iter().any(|(face_family, _)| *name == *face_family))
            .min_by_key(|face| {
                let slanted = !matches!(face.style, Style::Normal);
                u32::from(slanted) * u32::from(u16::MAX)
                    + u32::from(face.weight.0.abs_diff(CSS_NORMAL_WEIGHT))
            })?.id;
        let key = LoadedFontKey {
            database_id,
            font: FontKey::new(SharedString::from(family.to_owned()), FontFeatures::default(), None),
        };
        if let Some(&font_id) = self.loaded_font_ids_by_key.get(&key) {
            self.loaded_fonts[font_id.0].user_fallback_chain = Arc::from(Vec::new());
            return Some(font_id);
        }
        // Fallback coverage needs no Latin measurement glyph. Indic
        // faces commonly lack 'm' and must still serve their script.
        let has_color_glyphs = has_color_glyphs(self.font_system.db(), database_id);
        let font = self.font_system.get_font(database_id, cosmic_text::Weight::NORMAL)?;
        let font_id = FontId(self.loaded_fonts.len());
        self.loaded_fonts.push(LoadedFont {
            font,
            features: CosmicFontFeatures::new(),
            has_color_glyphs,
            user_fallback_chain: Arc::from(Vec::new()),
            instance_weight: None,
            coords: SmallVec::new(),
            removed: false,
        });
        self.loaded_font_ids_by_key.insert(key, font_id);
        Some(font_id)
    }

    /// Mandara patch 6: the `wght` axis range of a face, if it has one.
    fn wght_axis(&mut self, id: cosmic_text::fontdb::ID) -> Option<(f32, f32)> {
        if let Some(axis) = self.wght_axis_cache.get(&id) {
            return *axis;
        }
        let axis = self
            .font_system
            .db()
            .with_face_data(id, |data, index| {
                let font = swash::FontRef::from_index(data, index as usize)?;
                let axis = font
                    .variations()
                    .find_by_tag(swash::Tag::from_be_bytes(WGHT))?;
                Some((axis.min_value(), axis.max_value()))
            })
            .flatten();
        self.wght_axis_cache.insert(id, axis);
        axis
    }

    /// Mandara patch 6: whether a face has a glyph for `ch`, read without
    /// keeping the face loaded.
    fn face_has(&self, id: cosmic_text::fontdb::ID, ch: char) -> bool {
        self.font_system
            .db()
            .with_face_data(id, |data, index| swash::FontRef::from_index(data, index as usize).is_some_and(|font| font.charmap().map(ch) != 0))
            .unwrap_or(false)
    }

    /// Mandara patch 6: the weight to request from fallback `family` for a
    /// run at `weight`. cosmic-text only uses a family at an exact weight (or
    /// on a variable axis) and otherwise falls through to any face of that
    /// weight, e.g. a decorative Kufi for semibold Arabic. Only weights that
    /// have `sample` count: DejaVu Sans ExtraLight has no Arabic, so light
    /// Arabic escaped from DejaVu Sans to any other face.
    fn fallback_weight(&mut self, family: &SharedString, weight: Weight, italic: bool, sample: char) -> Weight {
        let key = (family.clone(), weight.0, italic, sample as u32 / CHARACTER_BLOCK);
        if let Some(weight) = self.fallback_weight_cache.get(&key) {
            return *weight;
        }
        let faces: SmallVec<[(cosmic_text::fontdb::ID, u16, bool); 16]> = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|(name, _)| name == family.as_ref()))
            .map(|face| (face.id, face.weight.0, !matches!(face.style, Style::Normal)))
            .collect();
        let same_style = faces.iter().any(|(_, _, slanted)| *slanted == italic);
        let mut candidates: SmallVec<[(cosmic_text::fontdb::ID, u16, bool); 16]> = SmallVec::new();
        for (id, face_weight, slanted) in faces {
            if same_style && slanted != italic {
                continue;
            }
            let variable = self.wght_axis(id).is_some_and(|(min, max)| (min..=max).contains(&f32::from(weight.0)));
            candidates.push((id, face_weight, variable));
        }
        let mut nearest = None;
        let resolved = loop {
            let found = if candidates.iter().any(|(_, _, variable)| *variable) {
                weight.0
            } else {
                let available: SmallVec<[u16; 16]> = candidates.iter().map(|(_, weight, _)| *weight).collect();
                match css_nearest_weight(weight.0, &available) {
                    Some(found) => found,
                    // No face of the family has it: the nearest after all.
                    None => break nearest.unwrap_or(weight),
                }
            };
            let draws = |(_, face_weight, variable): &(_, u16, bool)| *variable || *face_weight == found;
            if candidates.iter().filter(|face| draws(face)).any(|(id, ..)| self.face_has(*id, sample)) {
                break Weight(found);
            }
            nearest.get_or_insert(Weight(found));
            candidates.retain(|face| !draws(face));
        };
        self.fallback_weight_cache.insert(key, resolved);
        resolved
    }

    /// Mandara patch 6: `font_id` drawn at `weight` when its face is variable
    /// (GPUI otherwise shapes and draws every variable face at its default
    /// instance). Static faces, and the default instance, return `font_id`.
    fn weight_instance(&mut self, font_id: FontId, weight: Weight) -> FontId {
        let loaded = &self.loaded_fonts[font_id.0];
        let db_id = loaded.font.id();
        let Some((min, max)) = self.wght_axis(db_id) else {
            return font_id;
        };
        let weight = Weight((f32::from(weight.0).clamp(min, max)).round() as u16);
        let loaded = &self.loaded_fonts[font_id.0];
        if loaded.instance_weight == Some(weight) {
            return font_id;
        }
        let is_default = self.font_system.db().face(db_id).map(|face| face.weight) == Some(weight);
        if is_default && loaded.instance_weight.is_none() {
            return font_id;
        }
        // Instances hang off the static entry (the default instance).
        let base = self
            .weight_instances
            .iter()
            .find_map(|((base, _), instance)| (*instance == font_id).then_some(*base))
            .unwrap_or(font_id);
        if is_default {
            return base;
        }
        if let Some(instance) = self.weight_instances.get(&(base, weight.0)) {
            return *instance;
        }
        let Some(font) = self.font_system.get_font(db_id, weight) else {
            return font_id;
        };
        let coords = font
            .as_swash()
            .variations()
            .normalized_coords([(swash::Tag::from_be_bytes(WGHT), f32::from(weight.0))])
            .collect();
        let base_font = &self.loaded_fonts[base.0];
        let instance = LoadedFont {
            font,
            features: base_font.features.clone(),
            has_color_glyphs: base_font.has_color_glyphs,
            user_fallback_chain: Arc::clone(&base_font.user_fallback_chain),
            instance_weight: Some(weight),
            coords,
            removed: false,
        };
        let instance_id = FontId(self.loaded_fonts.len());
        self.loaded_fonts.push(instance);
        self.weight_instances.insert((base, weight.0), instance_id);
        instance_id
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        let loaded_font = self.loaded_font(font_id);
        let glyph_metrics = loaded_font.font.as_swash().glyph_metrics(&loaded_font.coords);
        Ok(Size {
            width: glyph_metrics.advance_width(glyph_id.0 as u16),
            height: glyph_metrics.advance_height(glyph_id.0 as u16),
        })
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let glyph_id = self.loaded_font(font_id).font.as_swash().charmap().map(ch);
        if glyph_id == 0 {
            None
        } else {
            Some(GlyphId(glyph_id.into()))
        }
    }

    fn raster_bounds(&mut self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let Some(image) = self.render_glyph_image(params)? else {
            return Ok(Bounds::default());
        };
        let bounds = Bounds {
            origin: point(image.placement.left.into(), (-image.placement.top).into()),
            size: size(image.placement.width.into(), image.placement.height.into()),
        };
        if !bounds.is_zero() {
            self.pending_glyph_images.insert(params.clone(), image);
        }
        Ok(bounds)
    }

    #[profiling::function]
    fn rasterize_glyph(
        &mut self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        }

        let mut image = match self.pending_glyph_images.remove(params) {
            Some(image) => image,
            None => self
                .render_glyph_image(params)?
                .context("no glyph image for nonempty raster bounds")?,
        };
        let bitmap_size = glyph_bounds.size;
        match image.content {
            swash::scale::image::Content::Color | swash::scale::image::Content::SubpixelMask => {
                // Convert from RGBA to BGRA.
                for pixel in image.data.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                Ok((bitmap_size, image.data))
            }
            swash::scale::image::Content::Mask => {
                if params.subpixel_rendering {
                    // We must always return RGBA data when subpixel rendering is requested.
                    let expanded = image.data.iter().flat_map(|&a| [a, a, a, a]).collect();
                    Ok((bitmap_size, expanded))
                } else {
                    Ok((bitmap_size, image.data))
                }
            }
        }
    }

    fn render_glyph_image(
        &mut self,
        params: &RenderGlyphParams,
    ) -> Result<Option<swash::scale::image::Image>> {
        let loaded_font = &self.loaded_fonts[params.font_id.0];
        let font_ref = loaded_font.font.as_swash();
        let pixel_size = f32::from(params.font_size);

        let subpixel_offset = Vector::new(
            params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
            params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
        );

        let mut scaler = self
            .swash_scale_context
            .builder(font_ref)
            .size(pixel_size * params.scale_factor)
            .hint(true)
            .normalized_coords(&loaded_font.coords)
            .build();

        let sources: &[Source] = if params.is_emoji {
            &[
                Source::ColorOutline(0),
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::Outline,
            ]
        } else {
            &[Source::Bitmap(StrikeWith::ExactSize), Source::Outline]
        };

        let mut renderer = Render::new(sources);
        if params.subpixel_rendering {
            // There seems to be a bug in Swash where the B and R values are swapped.
            renderer
                .format(Format::subpixel_bgra())
                .offset(subpixel_offset);
        } else {
            renderer.format(Format::Alpha).offset(subpixel_offset);
        }

        let glyph_id: u16 = params.glyph_id.0.try_into()?;
        Ok(renderer.render(&mut scaler, glyph_id))
    }

    /// This is used when cosmic_text has chosen a fallback font instead of using the requested
    /// font, typically to handle some unicode characters. When this happens, `loaded_fonts` may not
    /// yet have an entry for this fallback font, and so one is added.
    ///
    /// Note that callers shouldn't use this `FontId` somewhere that will retrieve the corresponding
    /// `LoadedFont.features`, as it will have an arbitrarily chosen or empty value. The only
    /// current use of this field is for the *input* of `layout_line`, and so it's fine to use
    /// `font_id_for_cosmic_id` when computing the *output* of `layout_line`.
    fn font_id_for_cosmic_id(&mut self, id: cosmic_text::fontdb::ID) -> Result<FontId> {
        if let Some(ix) = self
            .loaded_fonts
            .iter()
            .position(|loaded_font| !loaded_font.removed && loaded_font.font.id() == id)
        {
            Ok(FontId(ix))
        } else {
            let font = self
                .font_system
                .get_font(id, cosmic_text::Weight::NORMAL)
                .context("failed to get fallback font from cosmic-text font system")?;
            let font_id = FontId(self.loaded_fonts.len());
            self.loaded_fonts.push(LoadedFont {
                font,
                features: CosmicFontFeatures::new(),
                has_color_glyphs: has_color_glyphs(self.font_system.db(), id),
                user_fallback_chain: Arc::from(Vec::new()),
                instance_weight: None,
                coords: SmallVec::new(),
                removed: false,
            });

            Ok(font_id)
        }
    }

    #[profiling::function]
    fn layout_line(&mut self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        self.sync_default_chain();
        if contains_paragraph_separator(text) {
            self.layout_line_with_separators(text, font_size, font_runs)
        } else {
            self.layout_line_no_separators(text, font_size, font_runs)
        }
    }

    fn layout_line_with_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> LineLayout {
        let mut layout = LineLayout {
            font_size,
            len: text.len(),
            ..Default::default()
        };
        let mut paragraph_start = 0;

        for (separator_start, separator) in text
            .char_indices()
            .filter(|(_, character)| is_paragraph_separator(*character))
        {
            let separator_end = separator_start + separator.len_utf8();
            self.shape_segment(
                text,
                paragraph_start..separator_start,
                font_size,
                font_runs,
                &mut layout,
            );
            self.shape_segment(
                text,
                separator_start..separator_end,
                font_size,
                font_runs,
                &mut layout,
            );
            paragraph_start = separator_end;
        }

        self.shape_segment(
            text,
            paragraph_start..text.len(),
            font_size,
            font_runs,
            &mut layout,
        );

        layout
    }

    fn shape_segment(
        &mut self,
        text: &str,
        range: Range<usize>,
        font_size: Pixels,
        font_runs: &[FontRun],
        layout: &mut LineLayout,
    ) {
        if range.is_empty() {
            return;
        }

        let segment_font_runs = clip_font_runs(font_runs, range.clone());
        let segment =
            self.layout_line_no_separators(&text[range.clone()], font_size, &segment_font_runs);

        let mut segment_runs = segment.runs;
        for run in &mut segment_runs {
            for glyph in &mut run.glyphs {
                glyph.index += range.start;
                glyph.position.x += layout.width;
            }
        }

        for mut run in segment_runs {
            if let Some(same_run) = layout
                .runs
                .last_mut()
                .filter(|last| last.font_id == run.font_id)
            {
                same_run.glyphs.append(&mut run.glyphs);
            } else {
                layout.runs.push(run);
            }
        }

        layout.width += segment.width;
        layout.ascent = layout.ascent.max(segment.ascent);
        layout.descent = layout.descent.max(segment.descent);
    }

    fn layout_line_no_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> LineLayout {
        let mut attrs_list = AttrsList::new(&Attrs::new());
        let mut offs = 0;
        // Mandara patch 6: families of the fallback chains in play (their
        // word spaces get widened below).
        let mut chain_families: SmallVec<[SharedString; 8]> = SmallVec::new();
        for run in font_runs {
            let run_end = offs + run.len;

            let Some(properties) = self.font_match_properties(run.font_id) else {
                offs = run_end;
                continue;
            };

            let primary_attrs = properties.attributes(run.font_id, &properties.primary_family_name);
            for (_, family) in properties.fallback_chain.iter() {
                if !chain_families.contains(family) {
                    chain_families.push(family.clone());
                }
            }
            let spans = if properties.fallback_chain.is_empty() {
                let mut spans = SmallVec::<[RunSpan; 4]>::new();
                spans.push(RunSpan {
                    start: offs,
                    end: run_end,
                    slot: None,
                    font_id: run.font_id,
                });
                spans
            } else {
                let loaded_fonts = &self.loaded_fonts;
                let covers = |id: FontId, ch: char| charmap_covers(loaded_fonts, id, ch);
                // Mandara patch 6: non-Arabic primaries (such as Nerd Font monospace
                // fonts that embed bare Arabic presentation glyphs) route Arabic
                // runs to the configured Arabic fallback prefix unless the primary is
                // already an Arabic face or part of the Arabic fallback prefix.
                let arabic_len = properties
                    .arabic_fallback_len
                    .min(properties.fallback_chain.len());
                let prefer_arabic_fallback = arabic_len > 0
                    && !is_arabic_family(&properties.primary_family_name)
                    && !properties.fallback_chain[..arabic_len]
                        .iter()
                        .any(|(_, f)| f.eq_ignore_ascii_case(&properties.primary_family_name));
                let arabic_fallback_prefix = if prefer_arabic_fallback { arabic_len } else { 0 };
                compute_run_spans(
                    text,
                    offs,
                    run.len,
                    run.font_id,
                    &properties.fallback_chain,
                    arabic_fallback_prefix,
                    &covers,
                )
            };

            // Mandara patch 6: ask each fallback family this text reaches
            // for a weight it has.
            let italic = !matches!(properties.style, Style::Normal);
            let fallback_weights: SmallVec<[Weight; 4]> = properties
                .fallback_chain
                .iter()
                .enumerate()
                .map(|(ix, (_, family_name))| {
                    let Some(span) = spans.iter().find(|span| span.slot == Some(ix)) else {
                        return properties.weight;
                    };
                    let drawn = &text[span.start..span.end];
                    let sample = drawn.chars().find(|ch| ch.is_alphabetic()).or_else(|| drawn.chars().next());
                    self.fallback_weight(family_name, properties.weight, italic, sample.unwrap_or(' '))
                })
                .collect();
            let fallback_attrs: SmallVec<[Attrs<'_>; 4]> = properties
                .fallback_chain
                .iter()
                .zip(&fallback_weights)
                .map(|((font_id, family_name), weight)| {
                    properties.attributes(*font_id, family_name).weight(*weight)
                })
                .collect();

            for span in spans {
                let attrs = match span.slot {
                    None => &primary_attrs,
                    Some(ix) => &fallback_attrs[ix],
                };
                attrs_list.add_span(span.start..span.end, attrs);
            }
            offs = run_end;
        }

        let line = ShapeLine::new(
            &mut self.font_system,
            text,
            &attrs_list,
            cosmic_text::Shaping::Advanced,
            4,
        );
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            f32::from(font_size),
            None, // We do our own wrapping
            // Mandara patch 6: `Wrap::None` takes cosmic-text 0.19's
            // single-line path, which drops a leading run whose direction
            // differs from the line's (the "5" of RTL "5 د"). With no width
            // the word-wrapping path never wraps and lays such runs out.
            cosmic_text::Wrap::Word,
            Ellipsize::None,
            None,
            &mut layout_lines,
            None,
            cosmic_text::Hinting::Disabled,
        );

        // Mandara patch 6: a right-to-left word in two weights.
        if let Some(line) = layout_lines.first_mut() {
            order_right_to_left_glyphs(&mut line.glyphs);
        }

        let Some(layout) = layout_lines.first() else {
            return LineLayout {
                font_size,
                width: Pixels::ZERO,
                ascent: Pixels::ZERO,
                descent: Pixels::ZERO,
                runs: Vec::new(),
                len: text.len(),
            };
        };

        let missing_glyphs = self.missing_glyph_sink.as_ref().map(|_| {
            self.missing_glyphs(
                text,
                font_runs,
                layout
                    .glyphs
                    .iter()
                    .filter(|glyph| glyph.glyph_id == 0)
                    .map(|glyph| glyph.start),
            )
        });

        let mut runs: Vec<ShapedRun> = Vec::new();
        // Mandara patch 6: `(x, extra)` for each word space drawn by a
        // fallback-chain face.
        let mut widened_spaces: SmallVec<[(f32, f32); 8]> = SmallVec::new();
        let min_space = f32::from(font_size) * FALLBACK_MIN_WORD_SPACE_EM;
        for glyph in &layout.glyphs {
            if text[glyph.start..].starts_with(' ')
                && glyph.w < min_space
                && self.font_system.db().face(glyph.font_id).is_some_and(|face| {
                    face.families
                        .iter()
                        .any(|(name, _)| chain_families.iter().any(|f| f.as_ref() == name))
                })
            {
                widened_spaces.push((glyph.x, min_space - glyph.w));
            }
            let mut font_id = FontId(glyph.metadata);
            let mut loaded_font = self.loaded_font(font_id);
            if loaded_font.font.id() != glyph.font_id {
                match self.font_id_for_cosmic_id(glyph.font_id) {
                    std::result::Result::Ok(resolved_id) => {
                        font_id = resolved_id;
                        loaded_font = self.loaded_font(font_id);
                    }
                    Err(error) => {
                        log::warn!(
                            "failed to resolve cosmic font id {:?}: {error:#}",
                            glyph.font_id
                        );
                        continue;
                    }
                }
            }
            // Mandara patch 6: draw variable faces at the weight they were shaped at.
            let other_weight = loaded_font.instance_weight != Some(glyph.font_weight);
            if other_weight && self.wght_axis(glyph.font_id).is_some() {
                font_id = self.weight_instance(font_id, glyph.font_weight);
            }
            let loaded_font = self.loaded_font(font_id);

            let shaped_glyph = ShapedGlyph {
                id: GlyphId(glyph.glyph_id as u32),
                position: point(glyph.x.into(), glyph.y.into()),
                // Mandara patch 26: fonts measure up, the line goes down.
                offset: point(
                    (glyph.x_offset * glyph.font_size).into(),
                    (-glyph.y_offset * glyph.font_size).into(),
                ),
                index: glyph.start,
                is_emoji: loaded_font.has_color_glyphs,
            };

            if let Some(last_run) = runs
                .last_mut()
                .filter(|last_run| last_run.font_id == font_id)
            {
                last_run.glyphs.push(shaped_glyph);
            } else {
                runs.push(ShapedRun {
                    font_id,
                    glyphs: vec![shaped_glyph],
                });
            }
        }

        if let Some((sink, missing_glyphs)) = self.missing_glyph_sink.as_ref().zip(missing_glyphs) {
            sink.report(missing_glyphs);
        }

        // Mandara patch 6: open up word spaces in fallback (Arabic) text,
        // shifting everything visually after each widened space.
        let mut width = layout.w;
        if !widened_spaces.is_empty() {
            for glyph in runs.iter_mut().flat_map(|run| run.glyphs.iter_mut()) {
                let x = f32::from(glyph.position.x);
                let shift: f32 = widened_spaces
                    .iter()
                    .filter(|(space_x, _)| *space_x < x)
                    .map(|(_, extra)| extra)
                    .sum();
                glyph.position.x = (x + shift).into();
            }
            width += widened_spaces.iter().map(|(_, extra)| extra).sum::<f32>();
        }

        let (ascent, descent) = self.line_extent(font_runs, f32::from(font_size));
        LineLayout {
            font_size,
            width: width.into(),
            ascent: ascent.into(),
            descent: descent.into(),
            runs,
            len: text.len(),
        }
    }

    /// Mandara patch 32: a line's ascent and descent come from the fonts that
    /// were asked for, not from the fallbacks some of its letters needed.
    /// Arabic beside Latin then rests on the same baseline, down to the pixel.
    fn line_extent(&self, font_runs: &[FontRun], font_size: f32) -> (f32, f32) {
        font_runs.iter().fold((0.0, 0.0), |(ascent, descent), run| {
            let font = self.loaded_font(run.font_id);
            let metrics = font.font.as_swash().metrics(&font.coords);
            let scale = font_size / f32::from(metrics.units_per_em.max(1));
            (
                f32::max(ascent, metrics.ascent * scale),
                f32::max(descent, metrics.descent * scale),
            )
        })
    }

    fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        let mut missing_text_indices = missing_text_indices.into_iter().peekable();
        if missing_text_indices.peek().is_none() {
            return Vec::new();
        }
        let mut missing_text_indices = missing_text_indices.collect::<Vec<_>>();
        missing_text_indices.sort_unstable();
        missing_text_indices.dedup();

        let mut font_run_index = 0;
        let mut font_run_end = font_runs.first().map_or(0, |font_run| font_run.len);
        let mut missing_glyphs = Vec::new();
        let mut missing_index = 0;
        for (grapheme_start, grapheme) in text.grapheme_indices(true) {
            let grapheme_end = grapheme_start + grapheme.len();
            while missing_text_indices
                .get(missing_index)
                .is_some_and(|text_index| *text_index < grapheme_start)
            {
                missing_index += 1;
            }
            let Some(&text_index) = missing_text_indices.get(missing_index) else {
                break;
            };
            if text_index >= grapheme_end {
                continue;
            }

            while font_run_end <= text_index && font_run_index + 1 < font_runs.len() {
                font_run_index += 1;
                let Some(font_run) = font_runs.get(font_run_index) else {
                    break;
                };
                font_run_end += font_run.len;
            }
            let font_class = self.fallback_font_class(
                font_runs
                    .get(font_run_index)
                    .or_else(|| font_runs.last())
                    .map(|font_run| font_run.font_id),
            );
            missing_glyphs.push(MissingGlyph::new(grapheme.into(), font_class));
            while missing_text_indices
                .get(missing_index)
                .is_some_and(|text_index| *text_index < grapheme_end)
            {
                missing_index += 1;
            }
        }
        missing_glyphs
    }

    fn fallback_font_class(&self, font_id: Option<FontId>) -> FallbackFontClass {
        let Some(font_id) = font_id else {
            return FallbackFontClass::Proportional;
        };
        let loaded_font = self.loaded_font(font_id);
        let is_monospace = self
            .font_system
            .db()
            .face(loaded_font.font.id())
            .is_some_and(|face| face.monospaced);
        if is_monospace {
            FallbackFontClass::Monospace
        } else {
            FallbackFontClass::Proportional
        }
    }
}

#[inline(always)]
fn is_paragraph_separator(character: char) -> bool {
    unicode_bidi::bidi_class(character) == unicode_bidi::BidiClass::B
}

fn contains_paragraph_separator(text: &str) -> bool {
    if text
        .bytes()
        .any(|byte| matches!(byte, b'\n' | b'\r' | 0x1c | 0x1d | 0x1e))
    {
        return true;
    }

    !text.is_ascii() && text.chars().any(is_paragraph_separator)
}

fn clip_font_runs(font_runs: &[FontRun], range: Range<usize>) -> SmallVec<[FontRun; 4]> {
    let mut clipped = SmallVec::new();
    let mut offs = 0;
    for run in font_runs {
        let run_start = offs;
        offs += run.len;
        if offs <= range.start {
            continue;
        }
        if run_start >= range.end {
            break;
        }
        let start = run_start.max(range.start);
        let end = offs.min(range.end);
        if start < end {
            clipped.push(FontRun {
                len: end - start,
                font_id: run.font_id,
            });
        }
    }
    clipped
}

// Mandara patch 23: candidates are database faces, matched before any is loaded.
#[cfg(feature = "font-kit")]
fn find_best_match(
    font: &Font,
    candidates: &[cosmic_text::fontdb::ID],
    db: &cosmic_text::fontdb::Database,
) -> Result<usize> {
    let candidate_properties = candidates
        .iter()
        .map(|database_id| {
            let face_info = db
                .face(*database_id)
                .context("font face not found in database")?;
            Ok(face_info_into_properties(face_info))
        })
        .collect::<Result<SmallVec<[_; 8]>>>()?;

    let ix =
        font_kit::matching::find_best_match(&candidate_properties, &font_into_properties(font))
            .context("requested font family contains no font matching the other parameters")?;

    Ok(ix)
}

#[cfg(not(feature = "font-kit"))]
fn find_best_match(
    font: &Font,
    candidates: &[cosmic_text::fontdb::ID],
    db: &cosmic_text::fontdb::Database,
) -> Result<usize> {
    if candidates.is_empty() {
        anyhow::bail!("requested font family contains no font matching the other parameters");
    }
    if candidates.len() == 1 {
        return Ok(0);
    }

    let target_weight = font.weight.0;
    let target_italic = matches!(
        font.style,
        gpui::FontStyle::Italic | gpui::FontStyle::Oblique
    );

    let mut best_index = 0;
    let mut best_score = u32::MAX;

    for (index, database_id) in candidates.iter().enumerate() {
        let face_info = db
            .face(*database_id)
            .context("font face not found in database")?;

        let is_italic = matches!(
            face_info.style,
            cosmic_text::Style::Italic | cosmic_text::Style::Oblique
        );
        let style_penalty: u32 = if is_italic == target_italic { 0 } else { 1000 };
        let weight_diff = (face_info.weight.0 as i32 - target_weight as i32).unsigned_abs();
        let score = style_penalty + weight_diff;

        if score < best_score {
            best_score = score;
            best_index = index;
        }
    }

    Ok(best_index)
}

/// one contiguous slice of a `FontRun` that maps to a single slot. `slot` is
/// `None` for the primary font and `Some(ix)` for `fallback_chain[ix]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunSpan {
    start: usize,
    end: usize,
    slot: Option<usize>,
    font_id: FontId,
}

fn is_arabic_codepoint(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF
    )
}

/// Mandara patch 6: a letter (or mark) of a right-to-left script.
fn is_rtl_letter(ch: char) -> bool {
    is_arabic_codepoint(ch) || matches!(ch as u32, 0x0590..=0x05FF | 0xFB1D..=0xFB4F)
}

/// Mandara patch 27: an invisible character that only sets the direction of
/// the text around it. The joiners U+200C and U+200D are none: they shape
/// letters and emoji.
fn is_direction_control(ch: char) -> bool {
    matches!(ch, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Mandara patch 6: punctuation outside ASCII with no direction of its own.
fn is_typographic_mark(ch: char) -> bool {
    matches!(ch, '…' | '–' | '—' | '·' | '•' | '«' | '»' | '‹' | '›' | '“' | '”' | '‘' | '’')
}

fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(n.len())
        .any(|w| w.eq_ignore_ascii_case(n))
}

fn is_arabic_family(name: &str) -> bool {
    [
        "arabic",
        "naskh",
        "kufi",
        "nastaliq",
        "alexandria",
        "cairo",
        "amiri",
        "scheherazade",
        "lateef",
        "harmattan",
        "tajawal",
        "almarai",
        "vazirmatn",
        "reem",
        "messiri",
        "changa",
        "readex",
        "mada",
        "markazi",
        "geeza",
        "tahoma",
        "mirza",
        "lalezar",
    ]
    .iter()
    .any(|kw| contains_ascii_ignore_case(name, kw))
}

/// walks `text[run_offset..run_offset + run_len]` and groups codepoints into
/// spans. inheriting codepoints stay in the current span so shaping clusters
/// like emoji zwj sequences and combining marks are not torn apart.
fn compute_run_spans(
    text: &str,
    run_offset: usize,
    run_len: usize,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    arabic_fallback_prefix: usize,
    covers: &impl Fn(FontId, char) -> bool,
) -> SmallVec<[RunSpan; 4]> {
    let mut spans = SmallVec::new();
    let run_end = run_offset + run_len;
    if run_end <= run_offset {
        return spans;
    }
    if fallback_chain.is_empty() {
        spans.push(RunSpan {
            start: run_offset,
            end: run_end,
            slot: None,
            font_id: primary,
        });
        return spans;
    }
    let run_text = &text[run_offset..run_end];
    let mut span_start = run_offset;
    let mut span_slot: Option<usize> = None;
    let mut span_font_id = primary;
    for (grapheme_idx, grapheme) in run_text.grapheme_indices(true) {
        let abs = run_offset + grapheme_idx;
        let ch = grapheme.chars().next().unwrap_or('\0');
        let next_slot = pick_covering_slot(
            ch,
            span_slot,
            primary,
            fallback_chain,
            arabic_fallback_prefix,
            covers,
        );
        if next_slot == span_slot {
            continue;
        }
        if abs > span_start {
            spans.push(RunSpan {
                start: span_start,
                end: abs,
                slot: span_slot,
                font_id: span_font_id,
            });
        }
        span_start = abs;
        span_slot = next_slot;
        span_font_id = slot_font_id(next_slot, primary, fallback_chain);
    }
    if span_start < run_end {
        spans.push(RunSpan {
            start: span_start,
            end: run_end,
            slot: span_slot,
            font_id: span_font_id,
        });
    }
    absorb_neutral_spans(text, &mut spans, fallback_chain, covers);
    unify_arabic_words(text, &mut spans, primary, fallback_chain, covers);
    spans
}

/// Mandara patch 6: gives every Arabic word one span. cosmic-text shapes a
/// word once per span and then reverses the whole word for a right-to-left
/// line, which swaps the parts: with ﷺ in another face than the comma after
/// it, "ﷺ،" was drawn comma first. The word takes the face of its span that
/// covers the most of it; cosmic-text finds what that face lacks and keeps
/// the order.
fn unify_arabic_words(
    text: &str,
    spans: &mut SmallVec<[RunSpan; 4]>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
) {
    if spans.len() < 2 {
        return;
    }
    // Latin letters and digits run the other way and are shaped apart.
    let in_word = |ch: char| !ch.is_whitespace() && !ch.is_ascii_alphanumeric();
    let mut unified: SmallVec<[RunSpan; 4]> = SmallVec::with_capacity(spans.len());
    let push = |out: &mut SmallVec<[RunSpan; 4]>, span: RunSpan| {
        if span.start == span.end {
            return;
        }
        match out.last_mut() {
            Some(last) if last.slot == span.slot && last.end == span.start => last.end = span.end,
            _ => out.push(span),
        }
    };
    // The end of what `unified` holds.
    let mut done = spans[0].start;
    let run_end = spans[spans.len() - 1].end;
    for ix in 0..spans.len() {
        let span = spans[ix];
        if span.end <= done {
            continue;
        }
        let from = span.start.max(done);
        let head = text[from..span.end]
            .char_indices()
            .rev()
            .take_while(|(_, ch)| in_word(*ch))
            .last()
            .map_or(span.end, |(at, _)| from + at);
        let tail = text[span.end..run_end]
            .char_indices()
            .find(|(_, ch)| !in_word(*ch))
            .map_or(run_end, |(at, _)| span.end + at);
        if head == span.end || tail == span.end {
            push(&mut unified, RunSpan { start: from, ..span });
            done = span.end;
            continue;
        }
        // The word is looked through once, whatever number of spans it has.
        let word = &text[head..tail];
        let parts = || spans[ix..].iter().take_while(|part| part.start < tail);
        if !word.chars().any(is_arabic_codepoint) {
            for part in parts() {
                push(
                    &mut unified,
                    RunSpan { start: part.start.max(from), end: part.end.min(tail), ..*part },
                );
            }
            done = tail;
            continue;
        }
        // Each face in it, and how much of it that face covers.
        let mut faces: SmallVec<[(Option<usize>, FontId, usize); 4]> = SmallVec::new();
        for part in parts() {
            if faces.iter().all(|(slot, ..)| *slot != part.slot) {
                faces.push((part.slot, slot_font_id(part.slot, primary, fallback_chain), 0));
            }
        }
        for ch in word.chars() {
            for (_, font_id, covered) in &mut faces {
                *covered += usize::from(covers(*font_id, ch));
            }
        }
        // The first of equals wins.
        let slot = faces
            .iter()
            .rev()
            .max_by_key(|(.., covered)| *covered)
            .map_or(span.slot, |(slot, ..)| *slot);
        push(&mut unified, RunSpan { start: from, end: head, ..span });
        push(
            &mut unified,
            RunSpan { start: head, end: tail, slot, font_id: slot_font_id(slot, primary, fallback_chain) },
        );
        done = tail;
    }
    *spans = unified;
}

/// Mandara patch 6: moves spans made only of ASCII spaces and punctuation
/// into a neighbouring fallback span that can draw them. cosmic-text
/// resolves the direction of a punctuation-only span on its own, so the ":"
/// in Arabic "مجدول: التبديل" (Inter between two Arabic spans) was laid out
/// left-to-right and drawn at the wrong end of the line. Typographic marks
/// ("…", "–", "»") move too when they touch right-to-left letters: the spans
/// of one word are laid out in typing order, so the "…" of "اختر صورة…" was
/// drawn between the two words.
fn absorb_neutral_spans(
    text: &str,
    spans: &mut SmallVec<[RunSpan; 4]>,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
) {
    split_touching_marks(text, spans);
    let is_neutral = |span: &RunSpan| {
        let beside_rtl = || {
            text[..span.start].chars().next_back().is_some_and(is_rtl_letter)
                || text[span.end..].chars().next().is_some_and(is_rtl_letter)
        };
        let marks = &text[span.start..span.end];
        marks.chars().all(|ch| {
            (ch.is_ascii() && !ch.is_ascii_alphanumeric()) || is_typographic_mark(ch)
        }) && (marks.is_ascii() || beside_rtl())
    };
    for ix in 0..spans.len() {
        if spans[ix].slot.is_some() || !is_neutral(&spans[ix]) {
            continue;
        }
        let neighbours = [ix.checked_sub(1), Some(ix + 1)];
        let target = neighbours.into_iter().flatten().find_map(|n| {
            let slot = spans.get(n)?.slot?;
            let font_id = fallback_chain.get(slot)?.0;
            text[spans[ix].start..spans[ix].end]
                .chars()
                .all(|ch| covers(font_id, ch))
                .then_some((slot, font_id))
        });
        if let Some((slot, font_id)) = target {
            spans[ix].slot = Some(slot);
            spans[ix].font_id = font_id;
        }
    }
    let mut merged: SmallVec<[RunSpan; 4]> = SmallVec::with_capacity(spans.len());
    for span in spans.drain(..) {
        match merged.last_mut() {
            Some(last) if last.slot == span.slot && last.end == span.start => last.end = span.end,
            _ => merged.push(span),
        }
    }
    *spans = merged;
}

/// Mandara patch 6: puts the glyphs of each right-to-left run into reading
/// order. [`unify_arabic_words`] keeps a word in one span where one font
/// was asked for; a word with a bold part has two, and cosmic-text lays
/// them out in typing order: the brackets around a bold name were drawn as
/// ")تابع(". Runs already in order are only looked at.
fn order_right_to_left_glyphs(glyphs: &mut [cosmic_text::LayoutGlyph]) {
    for run in glyphs.chunk_by_mut(|a, b| a.level == b.level) {
        let (Some(first), Some(last)) = (run.first(), run.last()) else {
            continue;
        };
        if !first.level.is_rtl() {
            continue;
        }
        // A right-to-left line stores its glyphs from the right edge, a
        // left-to-right one from the left.
        let from_right = first.x > last.x;
        let mut edge = if from_right { first.x + first.w } else { first.x };
        let in_order = if from_right {
            run.is_sorted_by_key(|glyph| glyph.start)
        } else {
            run.is_sorted_by_key(|glyph| std::cmp::Reverse(glyph.start))
        };
        if in_order {
            continue;
        }
        // Stable: the glyphs of one cluster (a letter and its marks) keep
        // the order their font gave them.
        if from_right {
            run.sort_by_key(|glyph| glyph.start);
        } else {
            run.sort_by_key(|glyph| std::cmp::Reverse(glyph.start));
        }
        for glyph in run {
            if from_right {
                edge -= glyph.w;
                glyph.x = edge;
            } else {
                glyph.x = edge;
                edge += glyph.w;
            }
        }
    }
}

/// Splits the punctuation touching a right-to-left word off a primary-font
/// span that goes on with a number or a Latin word: in "الأفضل: 0:06" the
/// colon belongs to the word before it, not to the time.
fn split_touching_marks(text: &str, spans: &mut SmallVec<[RunSpan; 4]>) {
    let is_mark = |ch: char| ch.is_ascii_punctuation() || is_typographic_mark(ch);
    let mut ix = 0;
    while ix < spans.len() {
        let RunSpan { start, end, slot, font_id } = spans[ix];
        ix += 1;
        if slot.is_some() {
            continue;
        }
        let part = &text[start..end];
        let rest = part.trim_start_matches(is_mark);
        if rest.is_empty() {
            continue;
        }
        let after_word = text[..start].chars().next_back().is_some_and(is_rtl_letter);
        let before_word = text[end..].chars().next().is_some_and(is_rtl_letter);
        // Only marks closed off by a space: "word: 5", not "word-5".
        let head = if after_word && rest.starts_with(char::is_whitespace) { part.len() - rest.len() } else { 0 };
        let body = part.trim_end_matches(is_mark);
        let tail = if before_word && body.ends_with(char::is_whitespace) { part.len() - body.len() } else { 0 };
        if head > 0 {
            spans.insert(ix - 1, RunSpan { start, end: start + head, slot, font_id });
            spans[ix].start = start + head;
            ix += 1;
        }
        if tail > 0 {
            spans[ix - 1].end = end - tail;
            spans.insert(ix, RunSpan { start: end - tail, end, slot, font_id });
            ix += 1;
        }
    }
}

fn slot_font_id(
    slot: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
) -> FontId {
    match slot {
        None => primary,
        Some(ix) => fallback_chain[ix].0,
    }
}

fn pick_covering_slot(
    ch: char,
    current: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    arabic_fallback_prefix: usize,
    covers: &impl Fn(FontId, char) -> bool,
) -> Option<usize> {
    if (ch as u32) <= 0x7F {
        return None;
    }
    // Mandara patch 27: nothing of it is drawn, so any font will do.
    if is_direction_control(ch) {
        return current;
    }
    if arabic_fallback_prefix > 0
        && is_arabic_codepoint(ch)
        && let Some(slot) = fallback_chain[..arabic_fallback_prefix.min(fallback_chain.len())]
            .iter()
            .position(|(fb_id, _)| covers(*fb_id, ch))
    {
        return Some(slot);
    }
    if covers(primary, ch) {
        return None;
    }

    // Mandara patch 6: always honor configured fallback priority order across
    // adjacent characters (grapheme clusters stay intact in `compute_run_spans`
    // and joined Arabic words are unified by `unify_arabic_words`).
    fallback_chain
        .iter()
        .position(|(fb_id, _)| covers(*fb_id, ch))
}

fn charmap_covers(loaded_fonts: &[LoadedFont], id: FontId, ch: char) -> bool {
    loaded_fonts
        .get(id.0)
        .is_some_and(|loaded| loaded.font.as_swash().charmap().map(ch) != 0)
}

fn cosmic_font_features(features: &FontFeatures) -> Result<CosmicFontFeatures> {
    let mut result = CosmicFontFeatures::new();
    for feature in features.0.iter() {
        let name_bytes: [u8; 4] = feature
            .0
            .as_bytes()
            .try_into()
            .context("Incorrect feature flag format")?;

        let tag = cosmic_text::FeatureTag::new(&name_bytes);

        result.set(tag, feature.1);
    }
    Ok(result)
}

#[cfg(feature = "font-kit")]
fn font_into_properties(font: &gpui::Font) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match font.style {
            gpui::FontStyle::Normal => font_kit::properties::Style::Normal,
            gpui::FontStyle::Italic => font_kit::properties::Style::Italic,
            gpui::FontStyle::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(font.weight.0),
        stretch: Default::default(),
    }
}

#[cfg(feature = "font-kit")]
fn face_info_into_properties(
    face_info: &cosmic_text::fontdb::FaceInfo,
) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match face_info.style {
            cosmic_text::Style::Normal => font_kit::properties::Style::Normal,
            cosmic_text::Style::Italic => font_kit::properties::Style::Italic,
            cosmic_text::Style::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(face_info.weight.0.into()),
        stretch: match face_info.stretch {
            cosmic_text::Stretch::Condensed => font_kit::properties::Stretch::CONDENSED,
            cosmic_text::Stretch::Expanded => font_kit::properties::Stretch::EXPANDED,
            cosmic_text::Stretch::ExtraCondensed => font_kit::properties::Stretch::EXTRA_CONDENSED,
            cosmic_text::Stretch::ExtraExpanded => font_kit::properties::Stretch::EXTRA_EXPANDED,
            cosmic_text::Stretch::Normal => font_kit::properties::Stretch::NORMAL,
            cosmic_text::Stretch::SemiCondensed => font_kit::properties::Stretch::SEMI_CONDENSED,
            cosmic_text::Stretch::SemiExpanded => font_kit::properties::Stretch::SEMI_EXPANDED,
            cosmic_text::Stretch::UltraCondensed => font_kit::properties::Stretch::ULTRA_CONDENSED,
            cosmic_text::Stretch::UltraExpanded => font_kit::properties::Stretch::ULTRA_EXPANDED,
        },
    }
}

// Mandara patch 11: primary fonts need a Latin measurement glyph.
/// Whether a face may be a primary font (see [`CosmicTextSystemState::load_family`]):
/// it has an 'm' to measure with, or it is a known emoji font or one of
/// the icon fonts let through without one. Fallback-only faces do not need it.
fn can_be_primary(has_m: bool, postscript_name: &str) -> bool {
    // HACK: To let the storybook run and render Windows caption icons. We should actually do better font fallback.
    const ALLOWED_BAD_FONT_NAMES: [&str; 2] = [
        "SegoeFluentIcons", // NOTE: Segoe fluent icons postscript name is inconsistent
        "Segoe Fluent Icons",
    ];
    has_m || ALLOWED_BAD_FONT_NAMES.contains(&postscript_name) || check_is_known_emoji_font(postscript_name)
}

fn check_is_known_emoji_font(postscript_name: &str) -> bool {
    // TODO: Include other common emoji fonts
    postscript_name == "NotoColorEmoji"
}

fn has_color_glyphs(db: &cosmic_text::fontdb::Database, id: cosmic_text::fontdb::ID) -> bool {
    db.with_face_data(id, |data, face_index| {
        ttf_parser::Face::parse(data, face_index)
            .map(|face| {
                let tables = face.tables();
                tables.colr.is_some() || tables.cbdt.is_some() || tables.sbix.is_some()
            })
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "test-support")]
    use std::{cell::RefCell, rc::Rc};
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    // Mandara patch 11.
    #[test]
    fn primary_fonts_need_a_latin_measurement_glyph() {
        assert!(can_be_primary(true, "Cairo-Regular"));
        assert!(!can_be_primary(false, "NotoSansArabicUI-Regular"));
        assert!(can_be_primary(false, "NotoColorEmoji"));
        assert!(can_be_primary(false, "Segoe Fluent Icons") && can_be_primary(false, "SegoeFluentIcons"));
    }

    const NOTO_DEVANAGARI: &[u8] = include_bytes!("../test_data/NotoSansDevanagari-Regular.ttf");

    #[test]
    fn script_only_face_can_join_the_default_chain() -> Result<()> {
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        system.add_fonts(vec![Cow::Borrowed(NOTO_DEVANAGARI)])?;
        let mut state = system.0.write();
        let id = state.load_chain_face("Noto Sans Devanagari").expect("an installed script fallback");
        let charmap = state.loaded_fonts[id.0].font.as_swash().charmap();
        assert_eq!(charmap.map('m'), 0);
        assert_ne!(charmap.map('अ'), 0);
        assert_eq!(state.loaded_fonts.len(), 1);
        Ok(())
    }

    #[test]
    fn script_only_chain_shapes_devanagari_with_a_latin_primary() -> Result<()> {
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        system.add_fonts(vec![Cow::Borrowed(IBM_PLEX), Cow::Borrowed(NOTO_DEVANAGARI)])?;
        let primary = system.font_id(&gpui::font("IBM Plex Sans"))?;
        let mut state = system.0.write();
        let fallback = state.load_chain_face("Noto Sans Devanagari").expect("script fallback");
        state.default_chain = Arc::from([(fallback, SharedString::from("Noto Sans Devanagari"))]);
        let latin = state.layout_line_no_separators("Latin", gpui::px(14.0), &[FontRun { len: 5, font_id: primary }]);
        for text in ["नमस्ते", "मराठी", "क्षेत्र"] {
            let layout = state.layout_line_no_separators(text, gpui::px(14.0), &[FontRun { len: text.len(), font_id: primary }]);
            // Mandara patch 32.
            assert_eq!((layout.ascent, layout.descent), (latin.ascent, latin.descent), "{text}: on the Latin baseline");
            assert!(layout.width > Pixels::ZERO);
            assert!(!layout.runs.is_empty());
            assert!(layout.runs.iter().all(|run| run.font_id == fallback));
            assert!(layout.runs.iter().flat_map(|run| &run.glyphs).all(|glyph| glyph.id.0 != 0));
        }
        assert_eq!(state.loaded_fonts.len(), 2, "only the primary and selected fallback are needed");
        Ok(())
    }

    // Mandara patch 23.
    #[test]
    fn a_primary_font_loads_only_the_faces_it_matches() -> Result<()> {
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        system.add_fonts(vec![
            Cow::Borrowed(LILEX),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/lilex/Lilex-Bold.ttf")),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/lilex/Lilex-Italic.ttf")),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/lilex/Lilex-BoldItalic.ttf")),
        ])?;
        let regular = system.font_id(&gpui::font("Lilex"))?;
        assert_eq!(system.0.read().loaded_fonts.len(), 1, "one face of four");
        assert_eq!(system.font_weight_and_style(regular)?, (gpui::FontWeight::NORMAL, gpui::FontStyle::Normal));
        let bold = system.font_id(&gpui::Font { weight: gpui::FontWeight::BOLD, ..gpui::font("Lilex") })?;
        assert_ne!(bold, regular);
        assert_eq!(system.font_weight_and_style(bold)?, (gpui::FontWeight::BOLD, gpui::FontStyle::Normal));
        // Semibold has no face of its own: the nearest one (bold) is reused.
        let semibold = system.font_id(&gpui::Font { weight: gpui::FontWeight::SEMIBOLD, ..gpui::font("Lilex") })?;
        assert_eq!(semibold, bold);
        let italic = system.font_id(&gpui::Font { style: gpui::FontStyle::Italic, ..gpui::font("Lilex") })?;
        assert_eq!(system.font_weight_and_style(italic)?, (gpui::FontWeight::NORMAL, gpui::FontStyle::Italic));
        assert_eq!(system.0.read().loaded_fonts.len(), 3, "bold italic was never asked for");
        assert!(system.font_id(&gpui::font("No Such Family")).is_err());
        Ok(())
    }

    #[test]
    fn primary_font_cannot_reuse_a_script_only_fallback() -> Result<()> {
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        system.add_fonts(vec![Cow::Borrowed(IBM_PLEX), Cow::Borrowed(NOTO_DEVANAGARI)])?;
        assert!(system.0.write().load_chain_face("Noto Sans Devanagari").is_some());
        assert!(system.font_id(&gpui::font("Noto Sans Devanagari")).is_err());
        assert!(system.font_id(&gpui::font("IBM Plex Sans")).is_ok());
        Ok(())
    }

    #[test]
    fn all_font_names_tracks_available_families() -> Result<()> {
        let text_system = gpui::TextSystem::new(Arc::new(
            CosmicTextSystem::new_without_system_fonts("IBM Plex Sans"),
        ));
        assert!(text_system.all_font_names().is_empty());

        text_system.add_fonts(vec![Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/lilex/Lilex-Regular.ttf"
        ))])?;
        assert_eq!(text_system.all_font_names(), ["Lilex"]);

        text_system.add_fonts(vec![
            Cow::Borrowed(IBM_PLEX),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/lilex/Lilex-Bold.ttf")),
        ])?;
        assert_eq!(text_system.all_font_names(), ["IBM Plex Sans", "Lilex"]);
        Ok(())
    }

    /// Mandara patch 25: a font file added and removed while running.
    #[test]
    fn font_files_come_and_go_with_everything_read_from_them() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("gpui-wgpu-font-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("devanagari.ttf");
        std::fs::write(&file, NOTO_DEVANAGARI)?;
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        system.add_fonts(vec![Cow::Borrowed(IBM_PLEX)])?;
        let files = [file.clone()];
        assert!(system.sync_font_files(&dir, &files)?);
        assert!(!system.sync_font_files(&dir, &files)?, "nothing new");
        assert!(system.all_font_names().iter().any(|name| name == "Noto Sans Devanagari"));
        let plex = system.font_id(&gpui::font("IBM Plex Sans"))?;
        let runs = |id| [FontRun { len: "नमस्ते".len(), font_id: id }];
        let line = system.layout_line("नमस्ते", gpui::px(16.), &runs(plex));
        let used = line.runs[0].font_id;
        assert_ne!(used, plex);
        assert_eq!(system.mapped_font_files(), 1);
        let data = {
            let state = system.0.read();
            Arc::downgrade(&state.loaded_fonts[used.0].font)
        };

        assert!(system.sync_font_files(&dir, &[])?);
        assert!(data.upgrade().is_none(), "the removed font is freed");
        assert_eq!(system.mapped_font_files(), 0);
        assert!(!system.all_font_names().iter().any(|name| name == "Noto Sans Devanagari"));
        // Ids handed out before stay usable, and the other font works on.
        system.font_metrics(used);
        assert_eq!(system.font_id(&gpui::font("IBM Plex Sans"))?, plex);
        system.layout_line("नमस्ते abc", gpui::px(16.), &[FontRun { len: "नमस्ते abc".len(), font_id: used }]);
        // A file elsewhere is never touched.
        assert!(!system.sync_font_files(std::path::Path::new("/elsewhere"), &[])?);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Glyph caches are keyed by `FontId`: the id of a removed font must
    /// never come back for the font that stands in for it.
    #[test]
    fn a_removed_font_is_never_taken_for_its_stand_in() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("gpui-wgpu-stand-in-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("lilex.ttf");
        std::fs::write(&file, LILEX)?;
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        assert!(system.sync_font_files(&dir, std::slice::from_ref(&file))?);
        // Loaded before the font that will stand in for it.
        let removed = system.font_id(&gpui::font("Lilex"))?;
        system.add_fonts(vec![Cow::Borrowed(IBM_PLEX), Cow::Borrowed(NOTO_DEVANAGARI)])?;
        let plex = system.font_id(&gpui::font("IBM Plex Sans"))?;
        assert_eq!(removed, FontId(0));
        assert!(system.sync_font_files(&dir, &[])?);
        {
            let mut state = system.0.write();
            let id = state.loaded_fonts[plex.0].font.id();
            assert_eq!(state.loaded_fonts[removed.0].font.id(), id, "it stands in");
            assert_eq!(state.font_id_for_cosmic_id(id)?, plex);
        }
        // A letter Devanagari's face lacks falls back to the same id.
        let text = "नमस्ते abc";
        for run in system.layout_line(text, gpui::px(16.), &[FontRun { len: text.len(), font_id: plex }]).runs {
            assert_ne!(run.font_id, removed);
        }
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// A wrapper kept from before knows the widths letters had without the
    /// new font.
    #[test]
    fn lines_wrap_by_the_fonts_there_are_now() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("gpui-wgpu-wrap-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("devanagari.ttf");
        std::fs::write(&file, NOTO_DEVANAGARI)?;
        let breaks = |system: &Arc<gpui::TextSystem>| -> Vec<usize> {
            let text = "कखगघ ".repeat(12);
            let mut wrapper = system.line_wrapper(gpui::font("IBM Plex Sans"), gpui::px(16.));
            let fragments = [gpui::LineFragment::text(&text)];
            wrapper.wrap_line(&fragments, gpui::px(150.), Default::default()).map(|boundary| boundary.ix).collect()
        };
        let system = Arc::new(gpui::TextSystem::new(Arc::new(text_system()?)));
        let before = breaks(&system);
        assert!(system.sync_font_files(&dir, std::slice::from_ref(&file))?);
        let fresh = {
            let platform = text_system()?;
            platform.sync_font_files(&dir, std::slice::from_ref(&file))?;
            breaks(&Arc::new(gpui::TextSystem::new(Arc::new(platform))))
        };
        assert_ne!(before, fresh, "the letters are as wide with the font as without");
        assert_eq!(breaks(&system), fresh);
        // One in use while they change, as the files are synced on another
        // thread than text is drawn on, isn't kept for the next line.
        let handle = {
            let mut wrapper = system.line_wrapper(gpui::font("IBM Plex Sans"), gpui::px(16.));
            let text = "कखगघ ".repeat(12);
            let _ = wrapper.wrap_line(&[gpui::LineFragment::text(&text)], gpui::px(150.), Default::default()).count();
            wrapper
        };
        assert!(system.sync_font_files(&dir, &[])?);
        drop(handle);
        assert_eq!(breaks(&system), before);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn color_glyph_support_is_detected_from_tables() -> Result<()> {
        let platform_text_system = Arc::new(CosmicTextSystem::new_without_system_fonts("Lilex"));
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system.clone()));
        text_system.add_fonts(vec![
            Cow::Borrowed(LILEX),
            Cow::Borrowed(include_bytes!("../../gpui/test_fonts/GpuiTestColor.ttf")),
        ])?;

        let monochrome_id = platform_text_system.font_id(&gpui::font("Lilex"))?;
        let color_id = platform_text_system.font_id(&gpui::font("GpuiTestColor"))?;
        assert!(
            !platform_text_system
                .0
                .read()
                .loaded_font(monochrome_id)
                .has_color_glyphs
        );
        assert!(
            platform_text_system
                .0
                .read()
                .loaded_font(color_id)
                .has_color_glyphs
        );

        let layout = platform_text_system.layout_line(
            "Am",
            gpui::px(16.0),
            &[gpui::FontRun {
                font_id: color_id,
                len: 2,
            }],
        );
        let glyphs = layout
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .collect::<Vec<_>>();
        // The fixture maps 'm' to glyph 3, not to a variation selector.
        assert_eq!(
            glyphs.iter().map(|glyph| glyph.id.0).collect::<Vec<_>>(),
            [1, 3]
        );
        assert!(glyphs.iter().all(|glyph| glyph.is_emoji));

        let bounds = |glyph_id| {
            platform_text_system.glyph_raster_bounds(&RenderGlyphParams {
                font_id: color_id,
                glyph_id: GlyphId(glyph_id),
                font_size: gpui::px(16.0),
                subpixel_variant: Default::default(),
                scale_factor: 1.0,
                is_emoji: true,
                subpixel_rendering: false,
                dilation: 0,
            })
        };
        assert!(!bounds(1)?.is_zero());
        assert!(bounds(3)?.is_zero());

        Ok(())
    }

    fn fid(i: usize) -> FontId {
        FontId(i)
    }

    fn chain(ids: &[usize]) -> SmallVec<[(FontId, SharedString); 4]> {
        ids.iter()
            .map(|&i| (fid(i), SharedString::from(format!("fb{i}"))))
            .collect()
    }

    fn span(start: usize, end: usize, slot: Option<usize>, font_id: FontId) -> RunSpan {
        RunSpan {
            start,
            end,
            slot,
            font_id,
        }
    }

    const IBM_PLEX: &[u8] =
        include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
    const LILEX: &[u8] = include_bytes!("../../../assets/fonts/lilex/Lilex-Regular.ttf");

    /// Every code point of `Bidi_Class=B`, each of which starts a new bidi
    /// paragraph and so can split one line into mixed-direction paragraphs.
    const SEPARATORS: &[char] = &[
        '\u{000a}', '\u{000d}', '\u{001c}', '\u{001d}', '\u{001e}', '\u{0085}', '\u{2029}',
    ];

    fn text_system() -> Result<CosmicTextSystem> {
        let text_system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        text_system.add_fonts(vec![Cow::Borrowed(IBM_PLEX)])?;
        Ok(text_system)
    }

    #[test]
    fn cached_font_resolution_does_not_wait_for_cold_lookups() -> Result<()> {
        for family in [".ZedSans", "Missing Font"] {
            let platform_text_system = Arc::new(text_system()?);
            let text_system = gpui::TextSystem::new(platform_text_system.clone());
            let cached = gpui::font(family);
            let expected = platform_text_system.font_id(&gpui::font(".ZedSans"))?;
            assert_eq!(text_system.resolve_font(&cached), expected);
            let (sender, receiver) = mpsc::channel();

            thread::scope(|scope| {
                let backend = platform_text_system.0.read();
                let deadline = Instant::now() + Duration::from_secs(5);
                let cold = scope.spawn(|| text_system.resolve_font(&cached.clone().bold()));
                while !platform_text_system.0.is_locked_exclusive() && Instant::now() < deadline {
                    thread::yield_now();
                }
                let cold_waiting = platform_text_system.0.is_locked_exclusive();
                let warm = scope.spawn(|| sender.send(text_system.resolve_font(&cached)));
                let result =
                    receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                drop(backend);
                let cold_result = cold.join();
                let warm_result = warm.join();

                assert!(cold_waiting);
                assert_eq!(result.expect("cached lookup blocked"), expected);
                assert_eq!(cold_result.expect("cold lookup panicked"), expected);
                warm_result
                    .expect("warm lookup panicked")
                    .expect("receiver dropped");
            });
        }
        Ok(())
    }

    #[test]
    fn adding_fonts_retries_cached_font_failures() -> Result<()> {
        let platform_text_system = Arc::new(CosmicTextSystem::new_without_system_fonts("Lilex"));
        let text_system = gpui::TextSystem::new(platform_text_system.clone());
        text_system.add_fonts(vec![Cow::Borrowed(IBM_PLEX)])?;
        let original_fallback = platform_text_system.font_id(&gpui::font(".ZedSans"))?;
        let requests = [
            gpui::Font::default(),
            gpui::font("Lilex"),
            gpui::font("Missing Font"),
        ];
        for requested in &requests {
            assert_eq!(text_system.resolve_font(requested), original_fallback);
        }
        assert_eq!(
            text_system.get_font_for_id(original_fallback),
            Some(gpui::font(".ZedSans"))
        );

        text_system.add_fonts(vec![Cow::Borrowed(LILEX)])?;
        for (requested, resolved) in requests.iter().zip([".SystemUIFont", "Lilex", ".ZedMono"]) {
            let installed = platform_text_system.font_id(&gpui::font(resolved))?;
            assert_ne!(installed, original_fallback);
            assert_eq!(text_system.resolve_font(requested), installed);
        }
        Ok(())
    }

    #[test]
    fn font_properties_describe_the_selected_face() -> Result<()> {
        let text_system = text_system()?;
        let regular = gpui::font("IBM Plex Sans");
        let regular_id = text_system.font_id(&regular)?;
        for (weight, style) in [
            (gpui::FontWeight::MEDIUM, gpui::FontStyle::Normal),
            (gpui::FontWeight::BOLD, gpui::FontStyle::Italic),
            (gpui::FontWeight::NORMAL, gpui::FontStyle::Oblique),
        ] {
            let requested = Font {
                weight,
                style,
                ..regular.clone()
            };
            let font_id = text_system.font_id(&requested)?;
            assert_eq!(font_id, regular_id);
            assert_eq!(
                text_system.font_weight_and_style(font_id)?,
                (gpui::FontWeight::NORMAL, gpui::FontStyle::Normal)
            );
        }
        Ok(())
    }

    fn layout_text(text_system: &CosmicTextSystem, text: &str) -> Result<LineLayout> {
        let font_id = text_system.font_id(&gpui::font("IBM Plex Sans"))?;
        let runs = [FontRun {
            len: text.len(),
            font_id,
        }];
        Ok(text_system.layout_line(text, gpui::px(14.0), &runs))
    }

    /// Mirrors the original crash: mixed-direction text reaching the shaper
    /// through `shape_text`, which only splits lines on `\n`.
    #[test]
    fn shape_text_with_mixed_direction_paragraphs() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system));
        let window_text_system = gpui::WindowTextSystem::new(text_system);

        let text: SharedString = "first line\n\u{05d0}\u{001c}A".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("IBM Plex Sans"),
            ..Default::default()
        }];

        let lines = window_text_system.shape_text(text, gpui::px(14.0), &runs, None, None)?;

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].len(), "\u{05d0}\u{001c}A".len());
        assert!(lines[1].width() > Pixels::ZERO);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn reports_graphemes_that_exhaust_font_fallback() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let dispatcher = gpui::TestDispatcher::new(0);
        let cx =
            gpui::TestAppContext::build_with_text_system(dispatcher, None, platform_text_system);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let observed = observed.clone();
            cx.on_missing_glyphs(move |missing_glyphs, _| {
                observed.borrow_mut().extend_from_slice(missing_glyphs);
            })
        });
        let text: SharedString = "界".into();

        cx.update(|cx| {
            let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
            let runs = [gpui::TextRun {
                len: text.len(),
                font: gpui::font("IBM Plex Sans"),
                ..Default::default()
            }];
            text_system.shape_line(text, gpui::px(14.0), &runs, None);
        });
        cx.run_until_parked();

        let observed = observed.borrow();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].grapheme(), "界");
        assert_eq!(
            observed[0].font_class(),
            gpui::FallbackFontClass::Proportional
        );
        Ok(())
    }

    #[test]
    fn combines_missing_glyphs_from_one_grapheme() -> Result<()> {
        let text_system = text_system()?;
        let font_id = text_system.font_id(&gpui::font("IBM Plex Sans"))?;
        let text = "x\u{0301}";
        let runs = [FontRun {
            len: text.len(),
            font_id,
        }];

        let missing_glyphs = text_system
            .0
            .read()
            .missing_glyphs(text, &runs, [0, "x".len()]);

        assert_eq!(missing_glyphs.len(), 1);
        assert_eq!(missing_glyphs[0].grapheme(), text);
        Ok(())
    }

    #[test]
    fn adding_fonts_invalidates_cached_line_layouts() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system.clone()));
        let window_text_system = gpui::WindowTextSystem::new(text_system.clone());
        let text: SharedString = "cached text".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("IBM Plex Sans"),
            ..Default::default()
        }];

        let first_layout = window_text_system.shape_line(text.clone(), gpui::px(14.0), &runs, None);
        let cached_layout =
            window_text_system.shape_line(text.clone(), gpui::px(14.0), &runs, None);
        assert!(std::ptr::eq::<LineLayout>(
            &**first_layout,
            &**cached_layout
        ));
        let loaded_font_count = platform_text_system.0.read().loaded_fonts.len();

        text_system.add_fonts(vec![Cow::Borrowed(LILEX)])?;

        let refreshed_layout = window_text_system.shape_line(text, gpui::px(14.0), &runs, None);
        assert!(!std::ptr::eq::<LineLayout>(
            &**first_layout,
            &**refreshed_layout
        ));
        assert_eq!(
            platform_text_system.0.read().loaded_fonts.len(),
            loaded_font_count
        );
        Ok(())
    }

    #[test]
    fn layout_line_with_mixed_direction_paragraphs() -> Result<()> {
        let text_system = text_system()?;

        for separator in SEPARATORS {
            for text in [
                format!("\u{05d0}{separator}A"),
                format!("A{separator}\u{05d0}"),
            ] {
                let layout = layout_text(&text_system, &text)?;

                assert_eq!(layout.len, text.len(), "{text:?}");
                assert!(layout.width > Pixels::ZERO, "{text:?}");
                assert!(
                    layout.runs.iter().any(|run| !run.glyphs.is_empty()),
                    "{text:?}"
                );
            }
        }

        Ok(())
    }

    #[test]
    fn layout_line_with_separators_at_line_edges() -> Result<()> {
        let text_system = text_system()?;

        for text in [
            "\u{001c}",
            "\u{001c}\u{001c}",
            "\u{001c}\u{05d0}",
            "\u{05d0}\u{001c}",
            "\u{05d0}\u{001c}\u{001c}A",
            "\u{001c}\u{05d0}\u{001c}A\u{001c}",
        ] {
            let layout = layout_text(&text_system, text)?;
            assert_eq!(layout.len, text.len(), "{text:?}");
        }

        Ok(())
    }

    /// Glyph indices must stay absolute and positions ordered across segment
    /// boundaries, otherwise cursor placement and hit testing desync. Uses
    /// single-direction text so visual order matches logical order.
    #[test]
    fn layout_line_keeps_indices_and_positions_ordered_across_paragraphs() -> Result<()> {
        let text_system = text_system()?;
        let text = "ab\u{001c}cd\u{2029}ef";
        let layout = layout_text(&text_system, text)?;

        let glyphs: Vec<_> = layout.runs.iter().flat_map(|run| &run.glyphs).collect();
        assert!(!glyphs.is_empty());

        for glyph in &glyphs {
            assert!(glyph.index < text.len(), "{:?}", glyph.index);
            assert!(text.is_char_boundary(glyph.index), "{:?}", glyph.index);
        }
        for pair in glyphs.windows(2) {
            assert!(pair[0].index < pair[1].index);
            assert!(pair[0].position.x <= pair[1].position.x);
        }

        // Every segment contributes width, so the whole line is wider than its
        // leading paragraph alone.
        assert!(layout.width > layout_text(&text_system, "ab")?.width);
        Ok(())
    }

    /// A font run boundary that does not line up with a paragraph boundary must
    /// still be clipped to the right segments.
    #[test]
    fn layout_line_with_font_run_straddling_a_separator() -> Result<()> {
        let text_system = text_system()?;
        let font_id = text_system.font_id(&gpui::font("IBM Plex Sans"))?;
        let text = "ab\u{001c}\u{05d0}\u{05d1}";

        // The run boundary falls inside the trailing RTL paragraph.
        let runs = [
            FontRun {
                len: "ab\u{001c}\u{05d0}".len(),
                font_id,
            },
            FontRun {
                len: "\u{05d1}".len(),
                font_id,
            },
        ];
        let layout = text_system.layout_line(text, gpui::px(14.0), &runs);

        assert_eq!(layout.len, text.len());
        assert!(layout.width > Pixels::ZERO);
        Ok(())
    }

    /// Lines with no separator take the fast path and must be shaped exactly as
    /// they were before paragraph splitting existed.
    #[test]
    fn layout_line_without_separators_takes_fast_path() -> Result<()> {
        let text_system = text_system()?;

        for text in [
            "hello world",
            "\u{05d0}\u{05d1}\u{05d2}",
            "mixed \u{05d0}\u{05d1}",
        ] {
            assert!(!contains_paragraph_separator(text), "{text:?}");
            let layout = layout_text(&text_system, text)?;
            assert_eq!(layout.len, text.len(), "{text:?}");
            assert!(layout.width > Pixels::ZERO, "{text:?}");
        }

        Ok(())
    }

    /// cosmic-text sums word widths to get a line's width but accumulates glyph
    /// advances to position glyphs, so a trailing zero-advance glyph (here a
    /// zero-width space) can land a few ulps past the width. When that glyph is a
    /// wrap boundary, the row before it extends past the line's width, and hit
    /// testing in that sliver used to panic (ZED-BW8, ZED-75K, ZED-81Z).
    #[test]
    fn index_for_position_past_line_width() -> Result<()> {
        let text_system = Arc::new(gpui::TextSystem::new(Arc::new(text_system()?)));
        let window_text_system = gpui::WindowTextSystem::new(text_system);
        let text: SharedString = "Warning: this will delete files\u{200b}".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("IBM Plex Sans"),
            ..Default::default()
        }];
        let lines =
            window_text_system.shape_text(text, gpui::px(14.), &runs, Some(gpui::px(4.)), None)?;
        let line = &lines[0];
        let width = line.unwrapped_layout.width;
        let boundary_glyph = |row: usize| {
            let boundary = line.wrap_boundaries()[row];
            &line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix]
        };
        let row = (1..line.wrap_boundaries().len())
            .find(|row| boundary_glyph(*row).position.x > width)
            .expect("trailing zero-width space should be a wrap boundary past the line width");
        let row_start_x = f32::from(boundary_glyph(row - 1).position.x);
        let row_end = boundary_glyph(row);

        let mut x = f32::from(width) - row_start_x;
        while x + row_start_x < f32::from(width) {
            x = x.next_up();
        }
        assert!(gpui::px(x + row_start_x) < row_end.position.x);

        let line_height = gpui::px(20.);
        let position = gpui::point(gpui::px(x), line_height * row as f32 + gpui::px(1.));
        assert_eq!(
            line.index_for_position(position, line_height),
            Err(row_end.index)
        );
        Ok(())
    }

    #[test]
    fn paragraph_separator_detection() {
        for separator in SEPARATORS {
            assert!(is_paragraph_separator(*separator), "{separator:?}");
            assert!(contains_paragraph_separator(&format!("a{separator}b")));
        }

        for text in [
            "",
            "plain ascii",
            "\u{05d0}",
            "tab\there",
            "emoji \u{1f600}",
        ] {
            assert!(!contains_paragraph_separator(text), "{text:?}");
        }
    }

    #[test]
    fn font_runs_are_clipped_to_segment() {
        let runs = [
            FontRun {
                len: 3,
                font_id: fid(1),
            },
            FontRun {
                len: 4,
                font_id: fid(2),
            },
        ];

        assert_eq!(clip_font_runs(&runs, 0..7).as_slice(), &runs);
        assert_eq!(
            clip_font_runs(&runs, 2..5).as_slice(),
            &[
                FontRun {
                    len: 1,
                    font_id: fid(1)
                },
                FontRun {
                    len: 2,
                    font_id: fid(2)
                },
            ]
        );
        assert_eq!(
            clip_font_runs(&runs, 3..7).as_slice(),
            &[FontRun {
                len: 4,
                font_id: fid(2)
            }]
        );
        assert!(clip_font_runs(&runs, 5..5).is_empty());
    }

    #[test]
    fn primary_wins_over_current_fallback_when_primary_covers() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |id: FontId, _: char| id == fid(0) || id == fid(1);
        assert_eq!(
            pick_covering_slot('a', Some(0), primary, &fb, 0, &covers),
            None
        );
    }

    #[test]
    fn primary_preferred_over_fallback_when_both_cover() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, _: char| true;
        assert_eq!(
            pick_covering_slot('a', None, primary, &fb, 0, &covers),
            None
        );
    }

    #[test]
    fn falls_through_chain_in_order() {
        let primary = fid(0);
        let fb = chain(&[1, 2, 3]);
        // only fallback 2 at index 1 covers.
        let covers = |id: FontId, _: char| id == fid(2);
        assert_eq!(
            pick_covering_slot('字', None, primary, &fb, 0, &covers),
            Some(1)
        );
    }

    #[test]
    fn no_coverage_returns_primary() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |_: FontId, _: char| false;
        // nothing covers. return `None` so the `cosmic-text` built in script
        // fallback can take over during shaping.
        assert_eq!(
            pick_covering_slot('\u{1F600}', Some(1), primary, &fb, 0, &covers),
            None
        );
    }

    #[test]
    fn empty_chain_always_returns_primary() {
        let primary = fid(0);
        let fb: SmallVec<[(FontId, SharedString); 4]> = SmallVec::new();
        let covers = |_: FontId, _: char| false;
        assert_eq!(
            pick_covering_slot('a', None, primary, &fb, 0, &covers),
            None
        );
    }

    #[test]
    fn slot_font_id_resolution() {
        let primary = fid(7);
        let fb = chain(&[10, 20]);
        assert_eq!(slot_font_id(None, primary, &fb), fid(7));
        assert_eq!(slot_font_id(Some(0), primary, &fb), fid(10));
        assert_eq!(slot_font_id(Some(1), primary, &fb), fid(20));
    }

    #[test]
    fn run_spans_with_no_chain_emit_one_primary_span() {
        let primary = fid(0);
        let fb: SmallVec<[(FontId, SharedString); 4]> = SmallVec::new();
        let covers = |_: FontId, _: char| false;
        let text = "hello";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 0, &covers);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), None, primary)]);
    }

    #[test]
    fn run_spans_use_byte_offsets_for_multibyte_chars() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // primary covers ascii. fallback covers cjk.
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let text = "a字b";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 0, &covers);
        // '字' is 3 bytes so split is at 1 then 4.
        assert_eq!(
            spans.as_slice(),
            &[
                span(0, 1, None, primary),
                span(1, 4, Some(0), fid(1)),
                span(4, 5, None, primary),
            ]
        );
    }

    #[test]
    fn run_spans_respect_run_offset() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        // outer text has a prefix that is not part of this run.
        let text = "xx字y";
        let run_offset = 2;
        let run_len = text.len() - run_offset;
        let spans = compute_run_spans(text, run_offset, run_len, primary, &fb, 0, &covers);
        assert_eq!(
            spans.as_slice(),
            &[span(2, 5, Some(0), fid(1)), span(5, 6, None, primary)]
        );
    }

    #[test]
    fn run_spans_keep_combining_marks_with_base_in_fallback() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // primary covers ascii only. fallback covers the base char.
        // combining mark must stay in the fallback span even when fallback
        // does not advertise coverage of it.
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                ch == '\u{0905}'
            }
        };
        // \u{0905} devanagari short a + \u{0902} candrabindu mark.
        let text = "\u{0905}\u{0902}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 0, &covers);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_keep_zwj_inside_emoji_cluster() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // only fallback covers the emoji codepoints. zwj must not split.
        let covers = |id: FontId, ch: char| id == fid(1) && ch != '\u{200D}';
        // family zwj sequence woman zwj girl.
        let text = "\u{1F469}\u{200D}\u{1F467}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 0, &covers);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_collapse_adjacent_same_slot() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let text = "字字字";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 0, &covers);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_preserve_fallback_priority_across_adjacent_characters() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        // Fallback 0 covers '字'; fallback 1 covers both '한' and '字'.
        let covers = |id: FontId, ch: char| match id.0 {
            0 => ch.is_ascii(),
            1 => ch == '字',
            2 => ch == '한' || ch == '字',
            _ => false,
        };
        let text = "한字";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 0, &covers);
        assert_eq!(
            spans.as_slice(),
            &[
                span(0, '한'.len_utf8(), Some(1), fid(2)),
                span('한'.len_utf8(), text.len(), Some(0), fid(1)),
            ]
        );
    }

    /// The pieces of `text`, each with the slot that draws it, for a Latin
    /// primary beside an Arabic face that also has punctuation.
    fn arabic_pieces(text: &str) -> Vec<(&str, Option<usize>)> {
        let primary = fid(0);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                !is_arabic_codepoint(ch) && ch != '😀'
            } else {
                is_arabic_codepoint(ch) || ch.is_ascii_punctuation() || is_typographic_mark(ch)
            }
        };
        compute_run_spans(text, 0, text.len(), primary, &chain(&[1]), 1, &covers)
            .iter()
            .map(|span| (&text[span.start..span.end], span.slot))
            .collect()
    }

    #[test]
    fn punctuation_stays_in_the_font_of_the_arabic_word_it_touches() {
        assert_eq!(arabic_pieces("ينجح: 5"), [("ينجح:", Some(0)), (" 5", None)]);
        assert_eq!(arabic_pieces("المكتب, Fontconfig"), [("المكتب,", Some(0)), (" Fontconfig", None)]);
        assert_eq!(arabic_pieces("5 (خط) MB"), [("5 ", None), ("(خط)", Some(0)), (" MB", None)]);
        assert_eq!(arabic_pieces("الخطوط…"), [("الخطوط…", Some(0))]);
        assert_eq!(arabic_pieces("أول «Inter»"), [("أول", Some(0)), (" «Inter»", None)]);
        // Nothing Arabic beside it: left alone.
        assert_eq!(arabic_pieces("Size: 5"), [("Size: 5", None)]);
    }

    // Mandara patch 27: slot 0 has Arabic but no direction controls, slot 1
    // has both, as Alexandria and Noto Sans Arabic do.
    #[test]
    fn direction_controls_never_choose_a_font() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let pieces = |text: &str| -> Vec<(String, Option<usize>)> {
            let covers = |id: FontId, ch: char| match id.0 {
                0 => ch.is_ascii(),
                1 => is_arabic_codepoint(ch) && ch != '\u{061C}' || ch.is_ascii_punctuation(),
                _ => is_arabic_codepoint(ch) || is_direction_control(ch) || matches!(ch, '\u{200C}' | '\u{200D}'),
            };
            compute_run_spans(text, 0, text.len(), primary, &fb, fb.len(), &covers)
                .iter()
                .map(|span| (text[span.start..span.end].to_string(), span.slot))
                .collect()
        };
        let controls = ['\u{061C}', '\u{200E}', '\u{200F}'].into_iter().chain('\u{202A}'..='\u{202E}').chain('\u{2066}'..='\u{2069}');
        for control in controls {
            for word in [format!("{control}خط"), format!("خ{control}ط"), format!("خط{control}")] {
                assert_eq!(pieces(&word), [(word.clone(), Some(0))], "{word:?}");
            }
            let latin = format!("a{control}b");
            assert_eq!(pieces(&latin), [(latin.clone(), None)], "{latin:?}");
            assert_eq!(pieces(&control.to_string()), [(control.to_string(), None)]);
        }
        assert_eq!(pieces("و\u{200E}--all"), [("و\u{200E}--".into(), Some(0)), ("all".into(), None)]);
        assert_eq!(pieces("stereo/\u{200E}،"), [("stereo".into(), None), ("/\u{200E}،".into(), Some(0))]);
        // A joiner shapes the letters beside it, so its font still counts.
        assert!(!is_direction_control('\u{200C}') && !is_direction_control('\u{200D}'));
    }

    // Mandara patch 6.
    #[test]
    fn typographic_marks_stay_with_right_to_left_letters() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // Inter has the marks and no Arabic; the fallback has both.
        let covers = |id: FontId, ch: char| {
            id != primary || !(is_rtl_letter(ch) || ch == '字')
        };
        for text in ["اختر صورة…", "«الإسكندرية»", "صورة – لعبة"] {
            let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 1, &covers);
            assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))], "{text}");
        }
        for text in ["Loading…", "字…"] {
            let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 1, &covers);
            assert_eq!(spans.last().unwrap().slot, None, "{text}: only beside right-to-left letters");
        }
        // A fallback without the mark doesn't take it for its own, but the
        // word stays one span: apart, the mark would be drawn before it.
        let bare = |id: FontId, ch: char| (id == primary) != is_rtl_letter(ch);
        let text = "صورة…";
        let at = text.len() - '…'.len_utf8();
        let mut spans = SmallVec::from_iter([span(0, at, Some(0), fid(1)), span(at, text.len(), None, primary)]);
        absorb_neutral_spans(text, &mut spans, &fb, &bare);
        assert_eq!(spans.last().unwrap().slot, None);
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, 1, &bare);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    // Mandara patch 6.
    #[test]
    fn punctuation_touching_a_right_to_left_word_leaves_the_numbers_beside_it() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| id != primary || !is_rtl_letter(ch);
        let parts = |text: &'static str| -> Vec<(&'static str, bool)> {
            compute_run_spans(text, 0, text.len(), primary, &fb, 1, &covers)
                .iter()
                .map(|s| (&text[s.start..s.end], s.slot.is_some()))
                .collect()
        };
        assert_eq!(parts("الأفضل: 0:06"), [("الأفضل:", true), (" 0:06", false)]);
        assert_eq!(parts("15 (قطعة"), [("15 ", false), ("(قطعة", true)]);
        // A mark that belongs to the number or the Latin word stays with it.
        assert_eq!(parts("قطعة (15)"), [("قطعة", true), (" (15)", false)]);
        assert_eq!(parts("Best: صورة"), [("Best: ", false), ("صورة", true)]);
    }

    // Mandara patch 6.
    #[test]
    fn a_word_of_many_spans_is_looked_through_once() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let asked = std::cell::Cell::new(0usize);
        // The spans of a word whose letters take turns between two faces,
        // both of which have every other letter; the second face has one more.
        let unify = |text: &str| {
            let mut spans: SmallVec<[RunSpan; 4]> = SmallVec::new();
            for (ix, (at, ch)) in text.char_indices().enumerate() {
                let slot = Some(ix % 2);
                spans.push(span(at, at + ch.len_utf8(), slot, slot_font_id(slot, primary, &fb)));
            }
            asked.set(0);
            unify_arabic_words(text, &mut spans, primary, &fb, &|id, ch| {
                asked.set(asked.get() + 1);
                if id == fid(1) { ch == 'ب' } else { ch == 'م' }
            });
            (spans, asked.get())
        };
        for pairs in [2, 8, 64] {
            let text = "بم".repeat(pairs) + "مم";
            let (spans, asked) = unify(&text);
            assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(1), fid(2))]);
            assert_eq!(asked, 2 * text.chars().count(), "once for each letter and face");
        }
        // Equals: the first face keeps the word.
        let text = "بم".repeat(4);
        assert_eq!(unify(&text).0.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
        // A word without Arabic keeps its spans, and nothing is asked.
        let (spans, asked) = unify("字文字文 字");
        assert_eq!((spans.len(), asked), (6, 0));
        assert!(spans.iter().zip(&spans[1..]).all(|(a, b)| a.end == b.start));
    }

    #[test]
    fn run_spans_empty_run_returns_no_spans() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, _: char| true;
        let spans = compute_run_spans("anything", 3, 0, primary, &fb, 0, &covers);
        assert!(spans.is_empty());
    }

    #[test]
    fn arabic_prefers_fallback_over_non_arabic_primary_covering_arabic() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |_: FontId, _: char| true;
        assert_eq!(
            pick_covering_slot('م', None, primary, &fb, 1, &covers),
            Some(0),
            "non-Arabic font that embeds Arabic still delegates to configured Arabic fallback"
        );
        assert_eq!(
            pick_covering_slot('م', None, primary, &fb, 0, &covers),
            None,
            "explicit Arabic primary keeps its own glyphs"
        );
        assert_eq!(
            pick_covering_slot('A', None, primary, &fb, 1, &covers),
            None,
            "Latin stays on primary"
        );
        // Only the Arabic prefix overrides primary; a later extra fallback never hijacks Arabic from primary.
        let extra_only = |id: FontId, _: char| id == primary || id == fid(2);
        assert_eq!(
            pick_covering_slot('م', None, primary, &fb, 1, &extra_only),
            None,
            "extra fallback outside Arabic prefix must not hijack Arabic from primary"
        );
    }
}
