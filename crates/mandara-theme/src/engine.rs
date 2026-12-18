//! Theme resolution and the 450 ms OKLCH palette crossfade.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::material::{SchemeVariant, SeedColor, extract_seeds, palette_from_seed};
use crate::palette::{MandaraPalette, PaletteAdjustments, comment_safe_name};
use crate::catalog::{self, DEFAULT_THEME};

/// Duration of a full-shell palette crossfade.
pub const THEME_TRANSITION: Duration = Duration::from_millis(450);

/// Where the active palette comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ThemeSource {
    /// A catalog theme by id (built-in or user TOML).
    Preset { preset: String },
    Wallpaper {
        path: PathBuf,
        variant: SchemeVariant,
        /// Which extracted seed leads (0 = Material's top-scored color).
        #[serde(default)]
        seed: usize,
    },
    Seed { color: Color, variant: SchemeVariant },
}

impl Default for ThemeSource {
    fn default() -> Self {
        ThemeSource::Preset { preset: DEFAULT_THEME.to_string() }
    }
}

/// The default theme's palette (always available: it is built in).
pub fn default_palette(dark: bool) -> MandaraPalette {
    catalog::find(DEFAULT_THEME).expect("default theme is built in").palette(dark)
}

/// Result of resolving a [`ThemeSource`].
#[derive(Clone, Debug)]
pub struct ResolvedTheme {
    pub palette: MandaraPalette,
    /// Ranked seed clusters (wallpaper sources only), for Studio badges.
    pub seeds: Vec<SeedColor>,
}

impl ThemeSource {
    /// Resolves to a dark or light palette. Wallpaper decoding is blocking;
    /// call from a background executor.
    pub fn resolve(&self, dark: bool) -> anyhow::Result<ResolvedTheme> {
        Ok(match self {
            ThemeSource::Preset { preset } => {
                let def = catalog::find(preset).ok_or_else(|| anyhow::anyhow!("unknown theme {preset:?}"))?;
                ResolvedTheme { palette: def.palette(dark), seeds: Vec::new() }
            }
            ThemeSource::Seed { color, variant } => {
                ResolvedTheme { palette: palette_from_seed(*color, *variant, dark), seeds: Vec::new() }
            }
            ThemeSource::Wallpaper { path, variant, seed } => {
                let seeds = extract_seeds(path, 4)?;
                let lead = seeds.get(*seed).or(seeds.first()).map(|s| s.color).unwrap_or(Color::hex("#4285f4"));
                let mut palette = palette_from_seed(lead, *variant, dark);
                // A wallpaper file name is untrusted text that ends up in the
                // header of every generated app theme.
                palette.name = comment_safe_name(&format!(
                    "{} · {}",
                    path.file_stem().and_then(|s| s.to_str()).unwrap_or("Wallpaper"),
                    variant.display_name()
                )).into();
                ResolvedTheme { palette, seeds }
            }
        })
    }
}

/// Emphasized-decelerate cubic Bézier, `cubic-bezier(0.05, 0.7, 0.1, 1.0)`.
pub const EMPHASIZED_DECELERATE: CubicBezier = CubicBezier::new(0.05, 0.7, 0.1, 1.0);
/// Standard Material easing, `cubic-bezier(0.2, 0.0, 0.0, 1.0)`.
pub const STANDARD: CubicBezier = CubicBezier::new(0.2, 0.0, 0.0, 1.0);

/// CSS-style cubic Bézier timing function.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CubicBezier {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    fn sample(a1: f32, a2: f32, t: f32) -> f32 {
        // B(t) = 3(1-t)²t·a1 + 3(1-t)t²·a2 + t³
        let mt = 1.0 - t;
        3.0 * mt * mt * t * a1 + 3.0 * mt * t * t * a2 + t * t * t
    }

    fn sample_derivative(a1: f32, a2: f32, t: f32) -> f32 {
        let mt = 1.0 - t;
        3.0 * mt * mt * a1 + 6.0 * mt * t * (a2 - a1) + 3.0 * t * t * (1.0 - a2)
    }

    /// Maps linear progress `x` to eased progress.
    pub fn ease(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        if x == 0.0 || x == 1.0 {
            return x;
        }
        // Newton-Raphson, falling back to bisection when the slope is flat.
        let mut t = x;
        for _ in 0..8 {
            let err = Self::sample(self.x1, self.x2, t) - x;
            if err.abs() < 1e-5 {
                return Self::sample(self.y1, self.y2, t);
            }
            let d = Self::sample_derivative(self.x1, self.x2, t);
            if d.abs() < 1e-6 {
                break;
            }
            t = (t - err / d).clamp(0.0, 1.0);
        }
        let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
        t = x;
        for _ in 0..32 {
            let v = Self::sample(self.x1, self.x2, t);
            if (v - x).abs() < 1e-5 {
                break;
            }
            if v < x {
                lo = t;
            } else {
                hi = t;
            }
            t = (lo + hi) * 0.5;
        }
        Self::sample(self.y1, self.y2, t)
    }
}

/// Owns the active palette and animates between palettes in OKLCH.
///
/// This type is UI-agnostic: the GPUI layer wraps it in an `Entity` and calls
/// [`ThemeEngine::sample`] once per animation frame.
#[derive(Clone, Debug)]
pub struct ThemeEngine {
    source: ThemeSource,
    dark: bool,
    adjustments: PaletteAdjustments,
    /// Unadjusted palette for the current source.
    base: MandaraPalette,
    seeds: Vec<SeedColor>,
    /// Palette on screen when the current transition started.
    from: MandaraPalette,
    /// Adjusted target palette.
    to: MandaraPalette,
    /// Last `(base, adjustments, result)`; both inputs are `Copy`-comparable,
    /// so repeated slider frames reuse the derivation instead of gamut-mapping
    /// every token again.
    cached_adjusted: Option<(MandaraPalette, PaletteAdjustments, MandaraPalette)>,
    started: Option<Instant>,
    duration: Duration,
    /// Whether the target is the source's own colours (or the fallback a
    /// failed resolve settled on), not a [`ThemeEngine::provisional`]
    /// stand-in.
    resolved: bool,
    /// The newest background resolve ([`ThemeEngine::begin_resolve`]): only
    /// its result is applied, and only its failure may settle on the
    /// fallback.
    resolve_ticket: u64,
    /// The source and look of that resolve, while it is under way and once
    /// it has failed: the fallback shown then is not that source's colours.
    requested: Option<(ThemeSource, bool)>,
}

impl ThemeEngine {
    pub fn new(source: ThemeSource, dark: bool, adjustments: PaletteAdjustments) -> Self {
        let resolved = source.resolve(dark).unwrap_or_else(|err| {
            tracing::warn!("theme source failed to resolve ({err:#}); falling back to Mandara Corniche");
            ResolvedTheme { palette: default_palette(dark), seeds: Vec::new() }
        });
        Self::from_resolved(source, dark, adjustments, resolved)
    }

    /// An engine for `source` that has not been resolved yet: it shows the
    /// default palette until [`ThemeEngine::apply_resolved`] brings the real
    /// colours, so the caller can resolve a slow source (a wallpaper to
    /// decode) off the thread that draws.
    pub fn provisional(source: ThemeSource, dark: bool, adjustments: PaletteAdjustments) -> Self {
        let resolved = ResolvedTheme { palette: default_palette(dark), seeds: Vec::new() };
        Self { resolved: false, ..Self::from_resolved(source, dark, adjustments, resolved) }
    }

    /// Construct from background-resolved colours without repeating extraction.
    pub fn from_resolved(source: ThemeSource, dark: bool, adjustments: PaletteAdjustments, resolved: ResolvedTheme) -> Self {
        let to = resolved.palette.adjusted(&adjustments);
        Self {
            source,
            dark,
            adjustments,
            base: resolved.palette,
            seeds: resolved.seeds,
            from: to.clone(),
            to,
            cached_adjusted: None,
            started: None,
            duration: THEME_TRANSITION,
            resolved: true,
            resolve_ticket: 0,
            requested: None,
        }
    }

    pub fn source(&self) -> &ThemeSource {
        &self.source
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    pub fn adjustments(&self) -> &PaletteAdjustments {
        &self.adjustments
    }

    pub fn seeds(&self) -> &[SeedColor] {
        &self.seeds
    }

    /// The palette the engine is heading towards.
    pub fn target(&self) -> &MandaraPalette {
        &self.to
    }

    /// Whether [`ThemeEngine::target`] is the source's own palette: false
    /// while a [`ThemeEngine::provisional`] engine still shows its stand-in.
    pub fn is_resolved(&self) -> bool {
        self.resolved
    }

    /// A background resolve of `source` in the `dark` look starts: its
    /// ticket for [`ThemeEngine::apply_resolved_for`] and
    /// [`ThemeEngine::keep_fallback`]. A newer resolve, or a
    /// [`ThemeEngine::set_source`], supersedes it.
    pub fn begin_resolve(&mut self, source: &ThemeSource, dark: bool) -> u64 {
        self.resolve_ticket += 1;
        self.requested = Some((source.clone(), dark));
        self.resolve_ticket
    }

    /// Whether the engine shows `source` in the `dark` look, is resolving it
    /// now, or failed to resolve it last: asking for it again would start
    /// nothing new. A source whose resolve was superseded (and so never
    /// shown) is asked for again.
    pub fn is_heading_for(&self, source: &ThemeSource, dark: bool) -> bool {
        match &self.requested {
            Some((requested, requested_dark)) => requested == source && *requested_dark == dark,
            None => self.source == *source && self.dark == dark,
        }
    }

    /// The resolve holding `ticket` succeeded: crossfades to it when it is
    /// still the newest. Whether it was applied.
    pub fn apply_resolved_for(&mut self, ticket: u64, resolved: ResolvedTheme, now: Instant) -> bool {
        if ticket != self.resolve_ticket {
            return false;
        }
        let Some((source, dark)) = self.requested.take() else { return false };
        self.apply_resolved(source, dark, resolved, now);
        true
    }

    /// The resolve holding `ticket` failed. When it is still the newest and
    /// the engine is unresolved, the palette shown now stands as the theme
    /// (Mandara Corniche, for a provisional engine); a superseded failure
    /// changes nothing while a newer resolve is under way. Whether it
    /// settled.
    pub fn keep_fallback(&mut self, ticket: u64) -> bool {
        if ticket != self.resolve_ticket {
            return false;
        }
        // `requested` stays: the source that failed, not the one shown.
        if self.resolved {
            return false;
        }
        self.resolved = true;
        true
    }

    pub fn set_duration(&mut self, duration: Duration) {
        self.duration = duration;
    }

    /// Starts a crossfade to an already-resolved theme.
    pub fn apply_resolved(&mut self, source: ThemeSource, dark: bool, resolved: ResolvedTheme, now: Instant) {
        self.source = source;
        self.dark = dark;
        self.base = resolved.palette;
        self.seeds = resolved.seeds;
        self.resolved = true;
        self.retarget(now);
    }

    /// Resolves synchronously and crossfades. Prefer
    /// [`ThemeSource::resolve`] on a background thread for wallpapers.
    pub fn set_source(&mut self, source: ThemeSource, dark: bool, now: Instant) -> anyhow::Result<()> {
        let resolved = source.resolve(dark)?;
        // Applied: any background resolve still under way is superseded. A
        // source that failed to resolve changes nothing, so that resolve
        // still lands.
        self.resolve_ticket += 1;
        self.requested = None;
        self.apply_resolved(source, dark, resolved, now);
        Ok(())
    }

    /// Updates Studio adjustments. Slider drags apply instantly (no tween) so
    /// the live preview tracks the pointer at full frame rate.
    pub fn set_adjustments(&mut self, adjustments: PaletteAdjustments, animate: bool, now: Instant) {
        self.adjustments = adjustments;
        if animate {
            self.retarget(now);
        } else {
            self.to = self.adjusted();
            self.from = self.to.clone();
            self.started = None;
        }
    }

    /// Derive the adjusted palette, reusing the last result when neither the
    /// base nor the adjustments changed (common during a Studio slider drag).
    fn adjusted(&mut self) -> MandaraPalette {
        if let Some((base, adjustments, out)) = &self.cached_adjusted
            && *base == self.base
            && *adjustments == self.adjustments
        {
            return out.clone();
        }
        let out = self.base.adjusted(&self.adjustments);
        self.cached_adjusted = Some((self.base.clone(), self.adjustments, out.clone()));
        out
    }

    fn retarget(&mut self, now: Instant) {
        // Start from whatever is on screen right now so interrupted
        // transitions never jump.
        let (current, _) = self.sample(now);
        self.from = current;
        self.to = self.adjusted();
        self.started = Some(now);
    }

    /// Returns the palette to render at `now`, and whether a transition is
    /// still running (i.e. another animation frame is needed).
    pub fn sample(&self, now: Instant) -> (MandaraPalette, bool) {
        let Some(start) = self.started else {
            return (self.to.clone(), false);
        };
        let elapsed = now.saturating_duration_since(start);
        if elapsed >= self.duration || self.duration.is_zero() {
            return (self.to.clone(), false);
        }
        let x = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        (self.from.lerp(&self.to, EMPHASIZED_DECELERATE.ease(x)), true)
    }

    /// Clears a finished transition (cheap to call every frame).
    pub fn settle(&mut self, now: Instant) {
        if let Some(start) = self.started
            && now.saturating_duration_since(start) >= self.duration
        {
            self.started = None;
            self.from = self.to.clone();
        }
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        self.sample(now).1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjusted_palette_cache_tracks_its_inputs() {
        let mut engine = ThemeEngine::new(ThemeSource::default(), false, PaletteAdjustments::default());
        let plain = engine.adjusted();
        assert_eq!(plain, *engine.target());

        let shifted = PaletteAdjustments { lightness_shift: 0.08, ..Default::default() };
        engine.adjustments = shifted;
        let lightened = engine.adjusted();
        assert_ne!(lightened.primary.to_hex(), plain.primary.to_hex());
        assert_eq!(lightened, engine.adjusted(), "unchanged inputs must reuse the cached derivation");

        engine.adjustments = PaletteAdjustments::default();
        assert_eq!(engine.adjusted(), plain, "a reverted adjustment must invalidate the cache");
    }

    #[test]
    fn bezier_endpoints_and_monotonic() {
        let e = EMPHASIZED_DECELERATE;
        assert_eq!(e.ease(0.0), 0.0);
        assert_eq!(e.ease(1.0), 1.0);
        let mut prev = 0.0;
        for i in 1..=100 {
            let v = e.ease(i as f32 / 100.0);
            assert!(v >= prev - 1e-4, "not monotonic at {i}");
            prev = v;
        }
        // Decelerate curve front-loads progress.
        assert!(e.ease(0.25) > 0.6);
        // Linear bezier is identity.
        let lin = CubicBezier::new(0.25, 0.25, 0.75, 0.75);
        assert!((lin.ease(0.37) - 0.37).abs() < 1e-3);
    }

    #[test]
    fn transition_runs_for_450ms_and_settles() {
        let t0 = Instant::now();
        let mut engine = ThemeEngine::new(ThemeSource::default(), true, PaletteAdjustments::default());
        let start_primary = engine.target().primary;
        engine
            .set_source(ThemeSource::Preset { preset: "montaza-twilight".into() }, true, t0)
            .unwrap();
        let (mid, animating) = engine.sample(t0 + Duration::from_millis(200));
        assert!(animating);
        assert_ne!(mid.primary.to_hex(), start_primary.to_hex());
        let (end, animating) = engine.sample(t0 + Duration::from_millis(451));
        assert!(!animating);
        assert_eq!(end.primary.to_hex(), catalog::find("montaza-twilight").unwrap().palette(true).primary.to_hex());
        engine.settle(t0 + Duration::from_millis(500));
        assert!(!engine.is_animating(t0 + Duration::from_millis(500)));
    }

    #[test]
    fn interrupted_transition_starts_from_current_frame() {
        let t0 = Instant::now();
        let mut engine = ThemeEngine::new(ThemeSource::default(), true, PaletteAdjustments::default());
        engine
            .set_source(ThemeSource::Preset { preset: "mandara-obsidian".into() }, true, t0)
            .unwrap();
        let t1 = t0 + Duration::from_millis(100);
        let (on_screen, _) = engine.sample(t1);
        engine.set_source(ThemeSource::Preset { preset: "tokyo-night".into() }, true, t1).unwrap();
        let (restart, _) = engine.sample(t1);
        assert_eq!(restart.primary.to_hex(), on_screen.primary.to_hex());
    }

    #[test]
    fn light_mode_crossfades_to_light_palette() {
        let t0 = Instant::now();
        let mut engine = ThemeEngine::new(ThemeSource::default(), true, PaletteAdjustments::default());
        engine.set_source(ThemeSource::default(), false, t0).unwrap();
        assert!(!engine.is_dark());
        let (end, _) = engine.sample(t0 + Duration::from_millis(500));
        assert!(!end.is_dark);
        assert!(end.surface_base.lightness() > 0.9);
    }

    #[test]
    fn a_wallpaper_file_name_cannot_inject_into_the_palette_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("evil\nINJECTED = 1\u{2028}x.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 40, 255])).save_with_format(&path, image::ImageFormat::Png).unwrap();
        let source = ThemeSource::Wallpaper { path, variant: SchemeVariant::Vibrant, seed: 0 };
        let name = source.resolve(true).unwrap().palette.name;
        assert!(!name.contains(['\n', '\r', '\u{2028}']), "{name:?}");
        assert!(name.starts_with("evil INJECTED = 1 x"), "{name:?}");
    }

    #[test]
    fn missing_wallpaper_falls_back() {
        let source = ThemeSource::Wallpaper {
            path: "/definitely/not/here.png".into(),
            variant: SchemeVariant::Vibrant,
            seed: 0,
        };
        assert!(source.resolve(true).is_err());
        let engine = ThemeEngine::new(source, true, PaletteAdjustments::default());
        assert_eq!(engine.target().name.as_ref(), "Mandara Corniche");
    }

    #[test]
    fn background_resolved_palettes_match_direct_construction_in_both_modes() {
        let source = ThemeSource::Seed { color: Color::oklch(0.7, 0.1, 220.0), variant: SchemeVariant::TonalSpot };
        let adjustments = PaletteAdjustments { hue_shift: 12.0, ..Default::default() };
        for dark in [false, true] {
            let direct = ThemeEngine::new(source.clone(), dark, adjustments);
            let resolved = ThemeEngine::from_resolved(source.clone(), dark, adjustments, source.resolve(dark).unwrap());
            assert_eq!(direct.target(), resolved.target());
            assert_eq!(direct.source(), resolved.source());
            assert_eq!(direct.is_dark(), resolved.is_dark());
            assert_eq!(direct.adjustments(), resolved.adjustments());
            assert_eq!(direct.seeds().len(), resolved.seeds().len());
        }
    }

    #[test]
    fn a_provisional_engine_is_unresolved_until_its_colours_or_its_fallback_arrive() {
        let seed = ThemeSource::Seed { color: Color::oklch(0.7, 0.1, 220.0), variant: SchemeVariant::TonalSpot };
        let t0 = Instant::now();
        let mut engine = ThemeEngine::provisional(seed.clone(), true, PaletteAdjustments::default());
        assert!(!engine.is_resolved(), "the stand-in is not the theme");
        engine.set_adjustments(PaletteAdjustments { hue_shift: 4.0, ..Default::default() }, false, t0);
        assert!(!engine.is_resolved(), "tuning does not resolve it");
        engine.apply_resolved(seed.clone(), true, seed.resolve(true).unwrap(), t0);
        assert!(engine.is_resolved());

        let missing = ThemeSource::Wallpaper { path: "/definitely/not/here.png".into(), variant: SchemeVariant::Vibrant, seed: 0 };
        let mut failed = ThemeEngine::provisional(missing.clone(), false, PaletteAdjustments::default());
        assert!(!failed.is_resolved());
        let ticket = failed.begin_resolve(&missing, false);
        assert!(failed.keep_fallback(ticket));
        assert!(failed.is_resolved());
        assert!(!failed.keep_fallback(ticket), "settled once");
        assert_eq!(failed.target(), &default_palette(false), "the fallback stands");

        assert!(ThemeEngine::new(missing, true, PaletteAdjustments::default()).is_resolved(), "resolved, or fallen back, at once");
        assert!(ThemeEngine::from_resolved(seed.clone(), true, PaletteAdjustments::default(), seed.resolve(true).unwrap()).is_resolved());
    }

    #[test]
    fn a_superseded_failure_does_not_settle_on_the_fallback() {
        let missing = ThemeSource::Wallpaper { path: "/definitely/not/here.png".into(), variant: SchemeVariant::Vibrant, seed: 0 };
        let mut engine = ThemeEngine::provisional(missing, true, PaletteAdjustments::default());
        let startup = engine.begin_resolve(&ThemeSource::default(), true);
        let second = engine.begin_resolve(&ThemeSource::default(), true);
        let newest = engine.begin_resolve(&ThemeSource::default(), true);
        assert!(!engine.keep_fallback(startup), "the startup wallpaper was superseded");
        assert!(!engine.keep_fallback(second), "and so was the second");
        assert!(!engine.is_resolved(), "the newest is still under way");
        assert!(engine.keep_fallback(newest), "the newest failed too: the fallback stands");
        assert!(engine.is_resolved());
    }

    fn wallpaper(name: &str) -> ThemeSource {
        ThemeSource::Wallpaper { path: format!("/definitely/not/{name}.png").into(), variant: SchemeVariant::Vibrant, seed: 0 }
    }

    fn colours(preset: &str, dark: bool) -> ResolvedTheme {
        ThemeSource::Preset { preset: preset.into() }.resolve(dark).unwrap()
    }

    #[test]
    fn only_the_newest_resolve_is_applied() {
        let t0 = Instant::now();
        let (a, b) = (wallpaper("a"), wallpaper("b"));
        let mut engine = ThemeEngine::provisional(a.clone(), true, PaletteAdjustments::default());
        let first = engine.begin_resolve(&a, true);
        let second = engine.begin_resolve(&b, true);
        // A finishes after B was asked for: not applied.
        assert!(!engine.apply_resolved_for(first, colours("montaza-twilight", true), t0));
        assert!(!engine.is_resolved());
        assert_eq!(engine.source(), &a, "nothing applied");
        // B fails: its failure still settles on the fallback.
        assert!(engine.keep_fallback(second));
        assert_eq!(engine.target(), &default_palette(true));

        // B succeeds instead: applied as B.
        let mut engine = ThemeEngine::provisional(a.clone(), true, PaletteAdjustments::default());
        engine.begin_resolve(&a, true);
        let second = engine.begin_resolve(&b, true);
        assert!(engine.apply_resolved_for(second, colours("montaza-twilight", true), t0));
        assert_eq!(engine.source(), &b);
        assert!(!engine.apply_resolved_for(second, colours("mandara-obsidian", true), t0), "once");
    }

    #[test]
    fn reselecting_the_wallpaper_being_read_asks_for_it_again() {
        let t0 = Instant::now();
        let (a, b) = (wallpaper("a"), wallpaper("b"));
        let mut engine = ThemeEngine::provisional(a.clone(), true, PaletteAdjustments::default());
        let startup = engine.begin_resolve(&a, true);
        assert!(engine.is_heading_for(&a, true), "an unrelated edit restarts nothing");
        assert!(!engine.is_heading_for(&a, false), "the other look is a new request");
        let second = engine.begin_resolve(&b, true);
        assert!(engine.is_heading_for(&b, true));
        // Back to A while B is being read: A is asked for again.
        assert!(!engine.is_heading_for(&a, true));
        let again = engine.begin_resolve(&a, true);
        assert!(!engine.keep_fallback(second), "B's failure no longer counts");
        assert!(!engine.apply_resolved_for(startup, colours("montaza-twilight", true), t0), "the first read of A was superseded");
        assert!(engine.apply_resolved_for(again, colours("montaza-twilight", true), t0));
        assert_eq!(engine.source(), &a);
        assert!(engine.is_heading_for(&a, true), "shown now");
    }

    #[test]
    fn a_theme_set_at_once_supersedes_a_resolve_under_way() {
        let t0 = Instant::now();
        let a = wallpaper("a");
        let preset = ThemeSource::Preset { preset: "montaza-twilight".into() };
        let mut engine = ThemeEngine::provisional(a.clone(), true, PaletteAdjustments::default());
        let pending = engine.begin_resolve(&a, true);
        engine.set_source(preset.clone(), true, t0).unwrap();
        assert!(engine.is_heading_for(&preset, true));
        assert!(!engine.apply_resolved_for(pending, colours("mandara-obsidian", true), t0));
        assert!(!engine.keep_fallback(pending));
        assert_eq!(engine.source(), &preset);
    }

    #[test]
    fn a_theme_that_fails_to_resolve_leaves_the_resolve_under_way() {
        let t0 = Instant::now();
        let w = wallpaper("w");
        let unknown = ThemeSource::Preset { preset: "no-such-preset".into() };
        let mut engine = ThemeEngine::provisional(w.clone(), true, PaletteAdjustments::default());
        let startup = engine.begin_resolve(&w, true);
        assert!(engine.set_source(unknown, true, t0).is_err());
        assert!(engine.is_heading_for(&w, true), "still reading W");
        assert!(engine.apply_resolved_for(startup, colours("montaza-twilight", true), t0));
        assert_eq!(engine.source(), &w);
        // Or its failure still settles on the fallback.
        let mut engine = ThemeEngine::provisional(w.clone(), true, PaletteAdjustments::default());
        let startup = engine.begin_resolve(&w, true);
        assert!(engine.set_source(ThemeSource::Preset { preset: "no-such-preset".into() }, true, t0).is_err());
        assert!(engine.keep_fallback(startup));
        assert!(engine.is_resolved());
    }

    #[test]
    fn a_wallpaper_whose_read_was_superseded_by_a_failure_is_read_again() {
        let t0 = Instant::now();
        let (a, b) = (wallpaper("a"), wallpaper("b"));
        // Startup wallpaper A is being read when unreadable B is picked.
        let mut engine = ThemeEngine::provisional(a.clone(), true, PaletteAdjustments::default());
        engine.begin_resolve(&a, true);
        let failing = engine.begin_resolve(&b, true);
        assert!(engine.keep_fallback(failing), "B failed: the fallback stands");
        assert_eq!(engine.source(), &a, "the stand-in's source, never shown");
        assert!(engine.is_heading_for(&b, true), "B again is not read again on every edit");
        assert!(!engine.is_heading_for(&a, true), "A was never resolved: picking it reads it");
        let again = engine.begin_resolve(&a, true);
        assert!(engine.apply_resolved_for(again, colours("montaza-twilight", true), t0));
        assert!(engine.is_heading_for(&a, true));
        // A resolved engine that fails to read a new wallpaper keeps its
        // colours, and going back to its own source is a new request.
        let preset = ThemeSource::Preset { preset: "montaza-twilight".into() };
        let mut engine = ThemeEngine::new(preset.clone(), true, PaletteAdjustments::default());
        let failing = engine.begin_resolve(&b, true);
        assert!(!engine.keep_fallback(failing));
        assert!(engine.is_heading_for(&b, true));
        assert!(!engine.is_heading_for(&preset, true));
    }
}
