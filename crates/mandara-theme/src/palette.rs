//! The `MandaraPalette` semantic token set and its derivation rules.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::color::{Color, lerp, shortest_hue_delta};

/// A palette name that is safe to print into a generated file's comment
/// header or attribute: control characters (a newline would end a `#` or `//`
/// comment and let the rest of the name be read as configuration), Unicode
/// line and paragraph separators and bidirectional overrides become spaces,
/// and `*/` can no longer close a `/* */` comment early. Names come from
/// wallpaper file names and user theme files, so no template may print
/// [`MandaraPalette::name`] without this.
pub fn comment_safe_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        let hostile = c.is_control()
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if hostile {
            out.push(' ');
        } else if c == '/' && out.ends_with('*') {
            out.push_str(" /");
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// Every semantic design token the shell renders with.
///
/// Surfaces form an elevation ladder; glass and rim tokens drive the
/// chromatic-glass material; accent and status roles are harmonized against
/// `primary` so the whole shell reads as one family.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MandaraPalette {
    /// Shared across sampled palettes and transition frames.
    pub name: Arc<str>,
    pub is_dark: bool,

    // Surface hierarchy
    pub surface_dim: Color,
    pub surface_base: Color,
    pub surface_container_low: Color,
    pub surface_container: Color,
    pub surface_container_high: Color,
    pub surface_glass_tint: Color,
    pub specular_rim_light: Color,
    pub specular_rim_shadow: Color,

    // Content
    pub on_surface: Color,
    pub on_surface_variant: Color,
    pub outline: Color,

    // Accents & harmony
    pub primary: Color,
    pub on_primary: Color,
    pub primary_container: Color,
    pub primary_glow: Color,
    pub secondary: Color,
    pub tertiary: Color,
    pub accent_gradient_start: Color,
    pub accent_gradient_end: Color,

    // Semantic status roles
    pub urgent_coral: Color,
    pub success_emerald: Color,
    pub warning_amber: Color,
}

/// Iterates `(token_name, color)` pairs; keeps the Studio swatch matrix,
/// template exporters and interpolation in lock-step with the struct.
macro_rules! palette_tokens {
    ($mac:ident) => {
        $mac! {
            surface_dim,
            surface_base,
            surface_container_low,
            surface_container,
            surface_container_high,
            surface_glass_tint,
            specular_rim_light,
            specular_rim_shadow,
            on_surface,
            on_surface_variant,
            outline,
            primary,
            on_primary,
            primary_container,
            primary_glow,
            secondary,
            tertiary,
            accent_gradient_start,
            accent_gradient_end,
            urgent_coral,
            success_emerald,
            warning_amber
        }
    };
}

/// How far apart text and surfaces are kept ([`PaletteAdjustments::contrast`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Contrast {
    /// The palette as it comes.
    #[default]
    Standard,
    /// Text reaches [`MC_MIN_CONTRAST`] on every surface, secondary text and
    /// accents WCAG AA; the palette's surfaces stay as they are.
    Medium,
    /// Surfaces and text pushed apart until all text reaches WCAG AAA
    /// ([`HC_MIN_CONTRAST`]) and outlines stay clearly visible.
    High,
}

impl Contrast {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Medium, Self::High];
}

/// User-facing tuning applied on top of any palette source (Studio sliders).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedAdjustments", into = "SavedAdjustments")]
pub struct PaletteAdjustments {
    /// Multiplies every accent's chroma (`1.0` = unchanged).
    pub chroma_scale: f32,
    /// Added to every token's lightness.
    pub lightness_shift: f32,
    /// Rotates every chromatic token's hue, in degrees.
    pub hue_shift: f32,
    /// Overrides the glass tint opacity, `0..=1`.
    pub glass_opacity: Option<f32>,
    /// Scales the specular rim alpha (`1.0` = unchanged).
    pub rim_intensity: f32,
    /// Accessibility: how far text and surfaces are pushed apart.
    pub contrast: Contrast,
    /// Render flat solid colors everywhere instead of accent/surface gradients.
    pub flat_colors: bool,
    /// Draw the palette in Material 3's roles. Decided by the design
    /// language, so it is neither read from a file nor written to one.
    pub material: bool,
}

impl Default for PaletteAdjustments {
    fn default() -> Self {
        Self {
            chroma_scale: 1.0,
            lightness_shift: 0.0,
            hue_shift: 0.0,
            glass_opacity: None,
            rim_intensity: 1.0,
            contrast: Contrast::Standard,
            flat_colors: false,
            material: false,
        }
    }
}

/// [`PaletteAdjustments`] as a file holds them. Before there were three
/// levels of contrast there was a switch, `high_contrast`: it is read where
/// `contrast` is missing, and still written, so a version from before does as
/// chosen.
#[derive(Serialize, Deserialize)]
#[serde(default = "SavedAdjustments::unset")]
struct SavedAdjustments {
    chroma_scale: f32,
    lightness_shift: f32,
    hue_shift: f32,
    glass_opacity: Option<f32>,
    rim_intensity: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    contrast: Option<Contrast>,
    high_contrast: bool,
    flat_colors: bool,
}

impl SavedAdjustments {
    /// What a file that says nothing holds.
    fn unset() -> Self {
        Self { contrast: None, ..PaletteAdjustments::default().into() }
    }
}

impl From<SavedAdjustments> for PaletteAdjustments {
    fn from(s: SavedAdjustments) -> Self {
        let SavedAdjustments { chroma_scale, lightness_shift, hue_shift, glass_opacity, rim_intensity, contrast, high_contrast, flat_colors } = s;
        let contrast = contrast.unwrap_or(if high_contrast { Contrast::High } else { Contrast::Standard });
        Self { chroma_scale, lightness_shift, hue_shift, glass_opacity, rim_intensity, contrast, flat_colors, material: false }
    }
}

impl From<PaletteAdjustments> for SavedAdjustments {
    fn from(a: PaletteAdjustments) -> Self {
        let PaletteAdjustments { chroma_scale, lightness_shift, hue_shift, glass_opacity, rim_intensity, contrast, flat_colors, material: _ } = a;
        Self { chroma_scale, lightness_shift, hue_shift, glass_opacity, rim_intensity, contrast: Some(contrast), high_contrast: contrast == Contrast::High, flat_colors }
    }
}

impl PaletteAdjustments {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }
}

/// High contrast: OKLCH lightness of surfaces scaled toward black (dark) or
/// lifted toward white (light), text / outline lightness targets, and the
/// contrast every text token must reach (WCAG AAA).
const HC_DARK_SURFACE_SCALE: f32 = 0.55;
const HC_LIGHT_SURFACE_LIFT: f32 = 0.6;
const HC_TEXT_DARK: f32 = 0.99;
const HC_TEXT_VARIANT_DARK: f32 = 0.92;
const HC_OUTLINE_DARK: f32 = 0.8;
const HC_TEXT_LIGHT: f32 = 0.08;
const HC_TEXT_VARIANT_LIGHT: f32 = 0.2;
const HC_OUTLINE_LIGHT: f32 = 0.35;
pub const HC_MIN_CONTRAST: f32 = 7.0;
/// Accents (icons, large text) reach WCAG AA on the base surface.
const HC_ACCENT_CONTRAST: f32 = 4.5;
/// Medium contrast: what body text reaches on every surface, and what
/// secondary text and accents do (WCAG AA).
pub const MC_MIN_CONTRAST: f32 = 7.0;
pub const MC_VARIANT_CONTRAST: f32 = 5.5;
/// Outlines on the base surface (WCAG's 3:1 for shapes).
const MC_OUTLINE_CONTRAST: f32 = 3.0;
/// How far Material's low, default and high containers lie from its surface
/// (tones 10, 12 and 17 over 6; 96, 94 and 92 under 98), in OKLCH lightness:
/// a neutral of tone `t` has `(t + 16) / 116`.
const M3_STEPS_DARK: [f32; 3] = [4.0 / 116.0, 6.0 / 116.0, 11.0 / 116.0];
const M3_STEPS_LIGHT: [f32; 3] = [-2.0 / 116.0, -4.0 / 116.0, -6.0 / 116.0];
/// The chroma a container may have on a gray surface.
const M3_SURFACE_CHROMA: f32 = 0.02;
/// Degrees between a theme's first two accents from which the second is
/// another colour; the share of the first's chroma Material's keeps, and its
/// most.
const M3_SECOND_HUE: f32 = 45.0;
const M3_SECOND_CHROMA: (f32, f32) = (0.6, 0.065);
/// Container lightness on dark and light themes (Material's tones 30 / 90).
const CONTAINER_L: (f32, f32) = (0.34, 0.92);
/// Content on a container (tones 90 / 10).
const ON_CONTAINER_L: (f32, f32) = (0.93, 0.22);
/// Share of the accent's chroma a container keeps, and its content.
const CONTAINER_CHROMA: f32 = 0.7;
const ON_CONTAINER_CHROMA: f32 = 0.45;
/// What text reaches on every step (WCAG AA).
const M3_TEXT_CONTRAST: f32 = 4.5;
/// Lightness step used when nudging a token toward the contrast target.
const HC_STEP: f32 = 0.02;

/// Hue rotation of the accent gradient's end stop, degrees (CLAUDE.md).
pub const ACCENT_HUE_ROTATION_DEG: f32 = 25.0;
/// Chroma boost of the accent gradient's end stop (×).
pub const ACCENT_CHROMA_BOOST: f32 = 1.25;
/// OKLCH lightness lift of the accent gradient's end stop.
pub const ACCENT_LIGHTNESS_LIFT: f32 = 0.02;
/// Glow: OKLCH lightness shift on dark / light themes, chroma boost and
/// opacity.
pub const GLOW_LIFT_DARK: f32 = 0.06;
pub const GLOW_LIFT_LIGHT: f32 = -0.04;
pub const GLOW_CHROMA_BOOST: f32 = 1.12;
pub const GLOW_ALPHA: f32 = 0.55;
/// `on_primary` candidates: near-white / near-black OKLCH lightness and
/// chroma, tinted with the primary's hue.
const ON_PRIMARY_LIGHT: (f32, f32) = (0.99, 0.01);
const ON_PRIMARY_DARK: (f32, f32) = (0.18, 0.03);

/// Accent gradient end: hue +25°, chroma boosted 25% (then gamut-mapped).
pub fn accent_gradient_end_for(primary: Color) -> Color {
    primary.rotate_hue(ACCENT_HUE_ROTATION_DEG).scale_chroma(ACCENT_CHROMA_BOOST).lighten(ACCENT_LIGHTNESS_LIFT)
}

/// A luminous halo version of `primary` for glows and focus rings.
pub fn glow_for(primary: Color, is_dark: bool) -> Color {
    let l = if is_dark { GLOW_LIFT_DARK } else { GLOW_LIFT_LIGHT };
    primary.lighten(l).scale_chroma(GLOW_CHROMA_BOOST).with_alpha(GLOW_ALPHA)
}

/// The container of `accent` on a dark or light theme, and its content.
pub fn container(accent: Color, is_dark: bool) -> (Color, Color) {
    let pick = |(dark, light): (f32, f32)| if is_dark { dark } else { light };
    let tone = |l: f32, chroma: f32| Color::oklch(l, accent.chroma() * chroma, accent.hue()).gamut_mapped();
    (tone(pick(CONTAINER_L), CONTAINER_CHROMA), tone(pick(ON_CONTAINER_L), ON_CONTAINER_CHROMA))
}

impl MandaraPalette {
    /// [`Self::name`] made safe to print into a generated file; see
    /// [`comment_safe_name`].
    pub fn template_name(&self) -> String {
        comment_safe_name(&self.name)
    }

    /// Recomputes the tokens that are defined relative to `primary`. Call after
    /// overriding `primary` by hand.
    pub fn rederive_accents(&mut self) {
        self.primary_glow = glow_for(self.primary, self.is_dark);
        self.accent_gradient_start = self.primary;
        self.accent_gradient_end = accent_gradient_end_for(self.primary);
        self.on_primary = self.primary.best_on(
            Color::oklch(ON_PRIMARY_LIGHT.0, ON_PRIMARY_LIGHT.1, self.primary.hue()),
            Color::oklch(ON_PRIMARY_DARK.0, ON_PRIMARY_DARK.1, self.primary.hue()),
        );
    }

    /// Interpolates every token in OKLCH. `t` is clamped to `0..=1`.
    pub fn lerp(&self, other: &MandaraPalette, t: f32) -> MandaraPalette {
        let t = t.clamp(0.0, 1.0);
        macro_rules! mix_all {
            ($($field:ident),*) => {
                MandaraPalette {
                    name: if t < 0.5 { self.name.clone() } else { other.name.clone() },
                    is_dark: if t < 0.5 { self.is_dark } else { other.is_dark },
                    $($field: self.$field.mix(other.$field, t),)*
                }
            };
        }
        palette_tokens!(mix_all)
    }

    /// Applies Studio tuning sliders.
    pub fn adjusted(&self, adj: &PaletteAdjustments) -> MandaraPalette {
        if adj.is_identity() {
            return self.clone();
        }
        let mut out = self.clone();
        let tweak = |c: Color, accent: bool| -> Color {
            let chroma = if accent { c.chroma() * adj.chroma_scale } else { c.chroma() };
            Color::oklcha(
                c.lightness() + adj.lightness_shift,
                chroma,
                c.hue() + adj.hue_shift,
                c.alpha(),
            )
            .gamut_mapped()
        };
        macro_rules! apply {
            ($($field:ident),*) => {
                $(
                    let accent = matches!(
                        stringify!($field),
                        "primary" | "primary_glow" | "secondary" | "tertiary"
                            | "accent_gradient_start" | "accent_gradient_end" | "primary_container"
                            | "urgent_coral" | "success_emerald" | "warning_amber"
                    );
                    out.$field = tweak(self.$field, accent);
                )*
            };
        }
        palette_tokens!(apply);
        if let Some(opacity) = adj.glass_opacity {
            out.surface_glass_tint = out.surface_glass_tint.with_alpha(opacity);
        }
        out.specular_rim_light = out
            .specular_rim_light
            .with_alpha((self.specular_rim_light.alpha() * adj.rim_intensity).clamp(0.0, 1.0));
        out.specular_rim_shadow = out
            .specular_rim_shadow
            .with_alpha((self.specular_rim_shadow.alpha() * adj.rim_intensity).clamp(0.0, 1.0));
        if adj.material {
            out.apply_material(adj.glass_opacity.is_none());
        }
        match adj.contrast {
            Contrast::Standard => {}
            Contrast::Medium => out.apply_medium_contrast(),
            Contrast::High => out.apply_high_contrast(),
        }
        if adj.material {
            out.without_light();
        }
        out
    }

    /// Material 3's tonal ladder instead of glass. Surfaces keep the theme's own base and hue and step away
    /// from it as Material's tones do. `solid`: they are opaque too.
    fn apply_material(&mut self, solid: bool) {
        let (base, steps) = (self.surface_base, if self.is_dark { M3_STEPS_DARK } else { M3_STEPS_LIGHT });
        // A dark theme that already steps further keeps its own step (from
        // black, Material's is hardly seen); a light one's cards turn heavy.
        // No container is more colourful than the surface under it.
        let most = base.chroma().max(M3_SURFACE_CHROMA);
        let step = |own: Color, by: f32| {
            let l = base.lightness() + by;
            let l = if by >= 0.0 { l.max(own.lightness()) } else { l };
            Color::oklcha(l.clamp(0.0, 1.0), own.chroma().min(most), own.hue(), own.alpha()).gamut_mapped()
        };
        self.surface_container_low = step(self.surface_container_low, steps[0]);
        self.surface_container = step(self.surface_container, steps[1]);
        self.surface_container_high = step(self.surface_container_high, steps[2]);
        self.primary_container = container(self.primary, self.is_dark).0;
        // Material's second colour is the first, quieter: it fills what there
        // is most of. The theme's own second accent is the third, for a touch.
        if shortest_hue_delta(self.primary.hue(), self.secondary.hue()).abs() > M3_SECOND_HUE {
            self.tertiary = self.secondary;
            self.secondary = Color::oklch(self.primary.lightness(), (self.primary.chroma() * M3_SECOND_CHROMA.0).min(M3_SECOND_CHROMA.1), self.primary.hue()).gamut_mapped();
        }
        if solid {
            self.surface_glass_tint = self.surface_glass_tint.with_alpha(1.0);
        }
        let ladder = self.ladder();
        self.on_surface = self.stepped(self.on_surface, &ladder, M3_TEXT_CONTRAST);
        self.on_surface_variant = self.stepped(self.on_surface_variant, &ladder, M3_TEXT_CONTRAST);
        self.keep_on_primary_readable();
    }

    /// No rim, no glow, no gradient: what Material's flat roles leave out.
    fn without_light(&mut self) {
        self.specular_rim_light = self.specular_rim_light.with_alpha(0.0);
        self.specular_rim_shadow = self.specular_rim_shadow.with_alpha(0.0);
        self.primary_glow = self.primary_glow.with_alpha(0.0);
        (self.accent_gradient_start, self.accent_gradient_end) = (self.primary, self.primary);
    }

    /// This palette as the Material 3 design language draws it.
    pub fn in_material(&self) -> MandaraPalette {
        self.adjusted(&PaletteAdjustments { material: true, ..Default::default() })
    }

    /// The surfaces of the ladder, darkest or lightest first.
    fn ladder(&self) -> [Color; 5] {
        [self.surface_dim, self.surface_base, self.surface_container_low, self.surface_container, self.surface_container_high]
    }

    /// `c` moved away from `surfaces` in small steps until it has `target`
    /// contrast on each of them, or no lightness is left.
    pub fn stepped(&self, c: Color, surfaces: &[Color], target: f32) -> Color {
        let step = if self.is_dark { HC_STEP } else { -HC_STEP };
        let worst = |c: Color| surfaces.iter().map(|s| c.contrast_ratio(*s)).fold(f32::INFINITY, f32::min);
        let mut c = c;
        while worst(c) < target && (0.0..=1.0).contains(&(c.lightness() + step)) {
            c = Color::oklcha(c.lightness() + step, c.chroma(), c.hue(), c.alpha()).gamut_mapped();
        }
        c
    }

    /// Moves text, outlines and accents away from the surfaces, which stay
    /// as they are, until each reaches its medium target.
    fn apply_medium_contrast(&mut self) {
        let ladder = self.ladder();
        self.on_surface = self.stepped(self.on_surface, &ladder, MC_MIN_CONTRAST);
        self.on_surface_variant = self.stepped(self.on_surface_variant, &ladder, MC_VARIANT_CONTRAST);
        self.outline = self.stepped(self.outline, &ladder, MC_OUTLINE_CONTRAST);
        let primary = self.stepped(self.primary, &ladder[1..2], HC_ACCENT_CONTRAST);
        if primary != self.primary {
            self.primary = primary;
            self.rederive_accents();
        }
        self.keep_on_primary_readable();
    }

    /// Ink on the primary that is under WCAG AA becomes plain white or black:
    /// one of them always reaches it.
    fn keep_on_primary_readable(&mut self) {
        if self.on_primary.contrast_ratio(self.primary) < HC_ACCENT_CONTRAST {
            self.on_primary = self.primary.best_on(Color::oklch(1.0, 0.0, 0.0), Color::oklch(0.0, 0.0, 0.0));
        }
    }

    /// Separates surfaces and content until every text token reaches
    /// [`HC_MIN_CONTRAST`] on every surface of the ladder.
    fn apply_high_contrast(&mut self) {
        let dark = self.is_dark;
        let surface = |c: Color| {
            let l = if dark { c.lightness() * HC_DARK_SURFACE_SCALE } else { c.lightness() + (1.0 - c.lightness()) * HC_LIGHT_SURFACE_LIFT };
            Color::oklcha(l, c.chroma(), c.hue(), c.alpha()).gamut_mapped()
        };
        self.surface_dim = surface(self.surface_dim);
        self.surface_base = surface(self.surface_base);
        self.surface_container_low = surface(self.surface_container_low);
        self.surface_container = surface(self.surface_container);
        self.surface_container_high = surface(self.surface_container_high);
        let (text, variant, outline) = if dark { (HC_TEXT_DARK, HC_TEXT_VARIANT_DARK, HC_OUTLINE_DARK) } else { (HC_TEXT_LIGHT, HC_TEXT_VARIANT_LIGHT, HC_OUTLINE_LIGHT) };
        let set_l = |c: Color, l: f32| Color::oklcha(l, c.chroma().min(0.04), c.hue(), c.alpha()).gamut_mapped();
        self.on_surface = set_l(self.on_surface, text);
        self.on_surface_variant = set_l(self.on_surface_variant, variant);
        self.outline = set_l(self.outline, outline);
        let ladder = self.ladder();
        self.on_surface = self.stepped(self.on_surface, &ladder, HC_MIN_CONTRAST);
        self.on_surface_variant = self.stepped(self.on_surface_variant, &ladder, HC_MIN_CONTRAST);
        // Accents must stay readable as text / icons on the base surface.
        self.primary = self.stepped(self.primary, &ladder[1..2], HC_ACCENT_CONTRAST);
        self.rederive_accents();
        self.keep_on_primary_readable();
    }

    /// `(token_name, color)` pairs in declaration order.
    pub fn tokens(&self) -> Vec<(&'static str, Color)> {
        macro_rules! list {
            ($($field:ident),*) => { vec![$((stringify!($field), self.$field)),*] };
        }
        palette_tokens!(list)
    }

    /// Looks a token up by name.
    pub fn token(&self, name: &str) -> Option<Color> {
        self.tokens().into_iter().find(|(n, _)| *n == name).map(|(_, c)| c)
    }

    /// Sets a token by name; returns `false` for unknown names.
    pub fn set_token(&mut self, name: &str, color: Color) -> bool {
        macro_rules! set {
            ($($field:ident),*) => {
                match name {
                    $(stringify!($field) => { self.$field = color; true })*
                    _ => false,
                }
            };
        }
        palette_tokens!(set)
    }

    /// WCAG contrast of `on_surface` against the opaque result of the glass
    /// tint over `surface_dim` — the worst realistic case for bar text.
    pub fn glass_text_contrast(&self) -> f32 {
        let backdrop = self.surface_glass_tint.over(self.surface_dim);
        self.on_surface.contrast_ratio(backdrop)
    }
}

/// Mixes two lightness values; exported for ladders built elsewhere.
pub fn mix_lightness(a: f32, b: f32, t: f32) -> f32 {
    lerp(a, b, t)
}

#[cfg(test)]
mod ownership_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn comment_safe_names_lose_line_breaks_and_comment_terminators() {
        assert_eq!(super::comment_safe_name("Rosé Pine · Vibrant"), "Rosé Pine · Vibrant");
        assert_eq!(super::comment_safe_name("a\nb\r\nc\td"), "a b  c d");
        assert_eq!(super::comment_safe_name("x */ y"), "x * / y");
        assert_eq!(super::comment_safe_name("**/"), "** /");
        assert_eq!(super::comment_safe_name("a\u{2028}b\u{2029}c\u{202e}d"), "a b c d");
        assert_eq!(super::comment_safe_name("\n"), "");
        for hostile in ["*/", "\n\n*/\n/", "*\n/", "*\u{2028}/"] {
            let safe = super::comment_safe_name(hostile);
            assert!(!safe.contains("*/") && !safe.chars().any(char::is_control), "{safe:?}");
        }
    }

    use super::*;
    use crate::catalog;

    /// Material's palette: steps at least as far apart as its tones, flat
    /// accents, no light, readable text, in every theme and contrast.
    #[test]
    fn material_is_tonal_flat_and_readable_in_every_theme() {
        for def in catalog::all() {
            for dark in [true, false] {
                let own = def.palette(dark);
                for contrast in Contrast::ALL {
                    let p = own.adjusted(&PaletteAdjustments { material: true, contrast, ..Default::default() });
                    let what = format!("{} (dark {dark}, {contrast:?})", p.name);
                    assert_eq!([p.specular_rim_light.alpha(), p.specular_rim_shadow.alpha(), p.primary_glow.alpha()], [0.0; 3], "{what}: unlit");
                    assert_eq!((p.accent_gradient_start, p.accent_gradient_end), (p.primary, p.primary), "{what}: flat");
                    for (name, surface) in ["surface", "low", "container", "high"].into_iter().zip([p.surface_base, p.surface_container_low, p.surface_container, p.surface_container_high]) {
                        for text in [p.on_surface, p.on_surface_variant] {
                            assert!(text.contrast_ratio(surface) >= M3_TEXT_CONTRAST - 0.05, "{what}: text on {name}: {}", text.contrast_ratio(surface));
                        }
                    }
                    if contrast == Contrast::Standard {
                        assert_eq!(p.surface_base.hue(), own.surface_base.hue(), "{what}: the theme's own surface");
                        let step = (p.surface_container_high.lightness() - p.surface_base.lightness()).abs();
                        assert!(step >= 5.5 / 116.0 || p.surface_base.lightness() > 0.99, "{what}: {step}");
                    }
                }
            }
        }
    }

    #[test]
    fn material_is_never_written_to_a_file() {
        let a = PaletteAdjustments { material: true, hue_shift: 4.0, ..Default::default() };
        let text = serde_json::to_string(&a).unwrap();
        assert!(!text.contains("material"), "{text}");
        assert_eq!(serde_json::from_str::<PaletteAdjustments>(&text).unwrap(), PaletteAdjustments { material: false, ..a });
    }

    #[test]
    fn surface_ladder_is_monotonic_for_dark_themes() {
        for t in catalog::builtin() {
            let p = t.palette(true);
            let ladder = [p.surface_base, p.surface_container_low, p.surface_container, p.surface_container_high];
            for pair in ladder.windows(2) {
                assert!(pair[0].lightness() <= pair[1].lightness() + 1e-3, "{}: dark ladder not ascending", p.name);
            }
        }
    }

    #[test]
    fn light_ladder_descends() {
        for t in catalog::builtin() {
            let p = t.palette(false);
            assert!(!p.is_dark);
            assert!(p.surface_container_high.lightness() <= p.surface_base.lightness() + 1e-3, "{}", p.name);
        }
    }

    #[test]
    fn accent_gradient_rotates_hue_by_25() {
        let p = catalog::find("mandara-corniche").unwrap().palette(true);
        let delta = crate::color::shortest_hue_delta(p.accent_gradient_start.hue(), p.accent_gradient_end.hue());
        assert!((delta - 25.0).abs() < 1.5, "delta = {delta}");
    }

    #[test]
    fn lerp_endpoints_and_token_access() {
        let a = catalog::find("mandara-corniche").unwrap().palette(true);
        let b = catalog::find("montaza-twilight").unwrap().palette(true);
        assert_eq!(a.lerp(&b, 0.0).primary.to_hex(), a.primary.to_hex());
        assert_eq!(a.lerp(&b, 1.0).primary.to_hex(), b.primary.to_hex());
        assert_eq!(a.tokens().len(), 22);
        let mut c = a.clone();
        assert!(c.set_token("primary", b.primary));
        assert_eq!(c.token("primary"), Some(b.primary));
        assert!(!c.set_token("nope", b.primary));
    }

    #[test]
    fn high_contrast_reaches_aaa_on_every_surface() {
        for t in catalog::builtin() {
            for dark in [true, false] {
                let p = t.palette(dark).adjusted(&PaletteAdjustments { contrast: Contrast::High, ..Default::default() });
                for s in [p.surface_dim, p.surface_base, p.surface_container_low, p.surface_container, p.surface_container_high] {
                    assert!(p.on_surface.contrast_ratio(s) >= HC_MIN_CONTRAST, "{} dark={dark}: on_surface {}", p.name, p.on_surface.contrast_ratio(s));
                    assert!(p.on_surface_variant.contrast_ratio(s) >= HC_MIN_CONTRAST - 0.05, "{} dark={dark}: variant {}", p.name, p.on_surface_variant.contrast_ratio(s));
                }
            }
        }
    }

    /// Medium lifts what is hard to read and leaves the surfaces, so a theme
    /// keeps its character; each level reads at least as well as the last.
    #[test]
    fn medium_contrast_reads_well_on_every_surface_and_keeps_them() {
        for t in catalog::builtin() {
            for dark in [true, false] {
                let plain = t.palette(dark);
                let p = plain.adjusted(&PaletteAdjustments { contrast: Contrast::Medium, ..Default::default() });
                assert_eq!(p.ladder().map(|c| c.to_hex()), plain.ladder().map(|c| c.to_hex()), "{} dark={dark}", p.name);
                for s in p.ladder() {
                    assert!(p.on_surface.contrast_ratio(s) >= MC_MIN_CONTRAST, "{} dark={dark}: on_surface {}", p.name, p.on_surface.contrast_ratio(s));
                    assert!(p.on_surface_variant.contrast_ratio(s) >= MC_VARIANT_CONTRAST - 0.05, "{} dark={dark}: variant {}", p.name, p.on_surface_variant.contrast_ratio(s));
                    assert!(p.outline.contrast_ratio(s) >= MC_OUTLINE_CONTRAST - 0.05, "{} dark={dark}: outline {}", p.name, p.outline.contrast_ratio(s));
                }
                assert!(p.primary.contrast_ratio(p.surface_base) >= HC_ACCENT_CONTRAST, "{} dark={dark}: primary {}", p.name, p.primary.contrast_ratio(p.surface_base));
                assert!(p.on_primary.contrast_ratio(p.primary) >= HC_ACCENT_CONTRAST, "{} dark={dark}: on_primary {}", p.name, p.on_primary.contrast_ratio(p.primary));
            }
        }
    }

    /// A primary that is clear enough keeps its ink and its gradient, as the
    /// theme chose them; any other ink on it ends up readable.
    #[test]
    fn more_contrast_never_costs_the_ink_on_the_primary() {
        let hex = |h: &str| Color::from_hex(h).unwrap();
        let with = |primary: &str, on_primary: &str| {
            let mut p = catalog::find("mandara-obsidian").unwrap().palette(true);
            for (token, c) in [("surface_dim", "#000000"), ("surface_base", "#000000"), ("primary", primary), ("on_primary", on_primary), ("accent_gradient_end", "#3366ff")] {
                assert!(p.set_token(token, hex(c)));
            }
            p
        };
        let adjusted = |p: &MandaraPalette, contrast| p.adjusted(&PaletteAdjustments { contrast, ..Default::default() });
        let plain = with("#767676", "#ffffff");
        let p = adjusted(&plain, Contrast::Medium);
        for token in ["primary", "on_primary", "accent_gradient_end", "primary_glow"] {
            assert_eq!(p.token(token).unwrap().to_hex(), plain.token(token).unwrap().to_hex(), "{token}");
        }
        for grey in 0u8..=255 {
            let g = format!("#{grey:02x}{grey:02x}{grey:02x}");
            for contrast in [Contrast::Medium, Contrast::High] {
                let p = adjusted(&with(&g, &g), contrast);
                let ratio = p.on_primary.contrast_ratio(p.primary);
                assert!(ratio >= HC_ACCENT_CONTRAST, "{g} {contrast:?}: {ratio:.2}");
            }
        }
    }

    /// The switch from before the three levels reads as high contrast, stays
    /// in the file for older versions, and never overrules the level.
    #[test]
    fn the_old_contrast_switch_is_read_and_written() {
        let read = |json: &str| serde_json::from_str::<PaletteAdjustments>(json).unwrap();
        assert_eq!(read("{}"), PaletteAdjustments::default());
        assert_eq!(read(r#"{"high_contrast":true}"#).contrast, Contrast::High);
        assert_eq!(read(r#"{"high_contrast":false,"chroma_scale":1.2}"#), PaletteAdjustments { chroma_scale: 1.2, ..Default::default() });
        assert_eq!(read(r#"{"high_contrast":true,"contrast":"standard"}"#).contrast, Contrast::Standard);
        assert_eq!(read(r#"{"high_contrast":false,"contrast":"medium"}"#).contrast, Contrast::Medium);
        for contrast in Contrast::ALL {
            let a = PaletteAdjustments { contrast, hue_shift: 12.0, glass_opacity: Some(0.5), flat_colors: true, ..Default::default() };
            let saved = serde_json::to_value(a).unwrap();
            assert_eq!(saved["high_contrast"], serde_json::Value::from(contrast == Contrast::High));
            assert_eq!(serde_json::from_value::<PaletteAdjustments>(saved).unwrap(), a);
        }
    }

    #[test]
    fn adjustments_shift_hue_and_glass() {
        let p = catalog::find("mandara-corniche").unwrap().palette(true);
        let adj = PaletteAdjustments { hue_shift: 30.0, glass_opacity: Some(0.4), ..Default::default() };
        let q = p.adjusted(&adj);
        let d = crate::color::shortest_hue_delta(p.primary.hue(), q.primary.hue());
        assert!((d - 30.0).abs() < 2.0);
        assert!((q.surface_glass_tint.alpha() - 0.4).abs() < 1e-4);
        assert_eq!(p.adjusted(&PaletteAdjustments::default()), p);
    }
}
