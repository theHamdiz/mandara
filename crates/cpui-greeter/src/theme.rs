//! `MandaraPalette` → `cpui::Theme` for the login screen.
//!
//! The greeter reuses Mandara's OKLCH palette engine; CPUI receives sRGB
//! semantic roles through one conversion point.

use cpui::{Color, Theme};
use mandara_theme::{MandaraPalette, engine::default_palette};

pub fn color(color: mandara_theme::Color) -> Color {
    let [r, g, b, a] = color.to_rgba8();
    Color {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
}

pub fn theme(palette: &MandaraPalette) -> Theme {
    let base = if palette.is_dark { Theme::dark() } else { Theme::light() };
    let on = color(palette.on_surface);
    Theme {
        background: color(palette.surface_dim),
        foreground: on,
        surface: color(palette.surface_container),
        muted: color(palette.surface_container_low),
        muted_foreground: color(palette.on_surface_variant),
        border: color(palette.outline),
        accent: color(palette.primary),
        accent_foreground: color(palette.on_primary),
        danger: color(palette.urgent_coral),
        success: color(palette.success_emerald),
        warning: color(palette.warning_amber),
        ring: color(palette.primary),
        shadow: color(palette.specular_rim_shadow),
        tooltip: color(palette.surface_container_high),
        tooltip_foreground: on,
        selection: color(palette.primary_container),
        ..base
    }
}

fn with_roundness(mut theme: Theme, roundness: f32) -> Theme {
    let roundness = if roundness.is_finite() { roundness.clamp(0.0, 1.0) } else { 1.0 };
    theme.radius_sm = theme.control_height_sm * roundness / 2.0;
    theme.radius = theme.control_height * roundness / 2.0;
    theme.radius_lg = theme.control_height_lg * roundness / 2.0;
    theme
}

fn with_alpha(mut color: Color, alpha: f32) -> Color {
    color.a = alpha.clamp(0.0, 1.0);
    color
}

/// CPUI native fields share one frame implementation, so styles are mapped
/// to its surface, border, focus, radius, and shadow tokens. This preserves
/// a visibly distinct, static treatment without replacing the secure native
/// text input or pretending CPUI can draw GPUI's custom per-edge geometry.
fn with_password_field_style(
    mut theme: Theme,
    config: &crate::config::GreeterConfig,
    palette: &MandaraPalette,
) -> Theme {
    let surface_dim = color(palette.surface_dim);
    let surface_high = color(palette.surface_container_high);
    let outline = color(palette.outline);
    let foreground = color(palette.on_surface);
    let accent = color(palette.primary);
    match config.password.style {
        crate::config::FieldStyle::Glass => {
            let glass = if config.theme.glass.is_finite() { config.theme.glass.clamp(0.0, 1.0) } else { 0.18 };
            let rim = if config.theme.rim.is_finite() { config.theme.rim.clamp(0.0, 1.0) } else { 0.6 };
            theme.surface.a = glass;
            theme.border.a = 0.42 * rim;
            theme.border_strong.a = 0.6 * rim;
        }
        crate::config::FieldStyle::Solid => {}
        crate::config::FieldStyle::Outline => {
            theme.surface.a = 0.0;
            theme.border = with_alpha(foreground, 0.52);
            theme.border_strong = with_alpha(foreground, 0.82);
            theme.shadow.a = 0.0;
        }
        crate::config::FieldStyle::Underline => {
            theme.surface.a = 0.0;
            theme.border = with_alpha(accent, 0.48);
            theme.border_strong = with_alpha(accent, 0.78);
            theme.shadow.a = 0.0;
        }
        crate::config::FieldStyle::Inset => {
            theme.surface = surface_dim;
            theme.border = with_alpha(outline, 0.9);
            theme.border_strong = outline;
            theme.shadow = with_alpha(theme.shadow, 0.55);
        }
        crate::config::FieldStyle::Filled => {
            theme.surface = surface_high;
            theme.border = with_alpha(color(palette.on_surface_variant), 0.55);
            theme.border_strong = with_alpha(accent, 0.76);
            theme.shadow.a = 0.04;
        }
        crate::config::FieldStyle::Terminal => {
            theme.surface.a = 0.0;
            theme.border = with_alpha(accent, 0.72);
            theme.border_strong = accent;
            theme.ring = with_alpha(accent, 0.2);
            theme.shadow.a = 0.0;
        }
        crate::config::FieldStyle::Recessed => {
            theme.surface = surface_dim;
            theme.border = with_alpha(outline, 0.78);
            theme.border_strong = with_alpha(accent, 0.8);
            theme.shadow = with_alpha(theme.shadow, 0.62);
        }
    }
    theme
}

/// Maps the shared accessibility choices onto CPUI's native control tokens.
/// Custom backdrop art stays static; this only changes the interaction
/// surfaces, typography, and CPUI's own transitions.
fn with_accessibility(mut theme: Theme, config: &crate::config::GreeterConfig) -> Theme {
    if config.accessibility.large_text {
        for size in [&mut theme.font_size, &mut theme.font_size_sm, &mut theme.font_size_heading, &mut theme.font_size_title] {
            *size *= 1.2;
        }
        for size in [
            &mut theme.control_height_sm,
            &mut theme.control_height,
            &mut theme.control_height_lg,
            &mut theme.row_height,
            &mut theme.spacing,
        ] {
            *size *= 1.2;
        }
    }
    if config.accessibility.reduced_motion {
        theme.motion = 0.0;
    }
    theme
}

/// Contrast is applied after the field-style translation so every style keeps
/// the same readable opaque surface when the user requests high contrast.
fn with_high_contrast(mut theme: Theme, config: &crate::config::GreeterConfig) -> Theme {
    if config.accessibility.high_contrast {
        theme.surface.a = 1.0;
        theme.muted.a = 1.0;
        theme.border = theme.foreground;
        theme.border_strong = theme.foreground;
        theme.ring = theme.accent;
        theme.shadow.a = 0.0;
    }
    theme
}

/// Resolves the same catalog palette and optional accent override as the
/// GPUI greeter, then maps its semantic roles to CPUI.
pub fn theme_for_config(config: &crate::config::GreeterConfig) -> Theme {
    theme_for_config_seed(config, None)
}

/// Resolves a one-time Material palette from the selected wallpaper when the
/// shared config asks for it.  A missing or disabled seed keeps the catalog
/// palette, so an unavailable image never changes login-screen contrast.
pub fn theme_for_config_seed(config: &crate::config::GreeterConfig, seed: Option<mandara_theme::Color>) -> Theme {
    let dark = !config.draws_light();
    let mut palette = seed
        .filter(|_| config.theme.from_wallpaper)
        .map(|seed| mandara_theme::material::palette_from_seed(seed, mandara_theme::SchemeVariant::TonalSpot, dark))
        .or_else(|| {
            mandara_theme::catalog::find(&config.theme.preset)
                .or_else(|| mandara_theme::catalog::find(mandara_theme::DEFAULT_THEME))
                .map(|entry| entry.palette(dark))
        })
        .unwrap_or_else(|| default_palette(dark));
    if let Ok(accent) = mandara_theme::Color::from_hex(config.theme.accent.trim()) {
        palette.primary = accent;
        palette.primary_glow = accent.with_alpha(0.5);
        palette.accent_gradient_start = accent;
        palette.accent_gradient_end = accent.rotate_hue(25.0).scale_chroma(1.15);
    }
    with_high_contrast(
        with_password_field_style(
            with_roundness(with_accessibility(theme(&palette), config), config.theme.roundness),
            config,
            &palette,
        ),
        config,
    )
}

pub fn themes() -> (Theme, Theme) {
    (theme(&default_palette(false)), theme(&default_palette(true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_map_to_both_appearances() {
        let (light, dark) = themes();
        assert!(!light.is_dark());
        assert!(dark.is_dark());
        assert_eq!(light.accent, color(default_palette(false).primary));
    }

    #[test]
    fn configured_palette_uses_the_catalog_and_accent_override() {
        let mut config = crate::config::GreeterConfig::default();
        config.theme.preset = "night-citrine".into();
        config.theme.accent = "#ff0000".into();

        let resolved = theme_for_config(&config);
        assert!(resolved.is_dark());
        assert_eq!(resolved.accent, Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    }

    #[test]
    fn configured_roundness_controls_native_corner_radii() {
        let mut config = crate::config::GreeterConfig::default();
        config.theme.roundness = 0.0;
        let square = theme_for_config(&config);
        assert_eq!((square.radius_sm, square.radius, square.radius_lg), (0.0, 0.0, 0.0));

        config.theme.roundness = 1.0;
        let pill = theme_for_config(&config);
        assert_eq!(pill.radius_sm, pill.control_height_sm / 2.0);
        assert_eq!(pill.radius, pill.control_height / 2.0);
        assert_eq!(pill.radius_lg, pill.control_height_lg / 2.0);

        config.theme.roundness = f32::NAN;
        assert_eq!(theme_for_config(&config).radius, pill.radius);
    }

    #[test]
    fn configured_glass_tokens_only_affect_glass_controls() {
        let mut config = crate::config::GreeterConfig::default();
        config.theme.glass = 0.26;
        config.theme.rim = 0.5;

        let glass = theme_for_config(&config);
        assert_eq!(glass.surface.a, 0.26);
        assert_eq!(glass.border.a, 0.21);
        assert_eq!(glass.border_strong.a, 0.3);

        config.password.style = crate::config::FieldStyle::Solid;
        let solid = theme_for_config(&config);
        assert_eq!(solid.surface.a, 1.0);
        assert_eq!(solid.border.a, 1.0);
    }

    #[test]
    fn configured_password_field_styles_keep_distinct_native_tokens() {
        let mut config = crate::config::GreeterConfig::default();
        let glass = theme_for_config(&config);

        config.password.style = crate::config::FieldStyle::Outline;
        let outline = theme_for_config(&config);
        config.password.style = crate::config::FieldStyle::Underline;
        let underline = theme_for_config(&config);
        config.password.style = crate::config::FieldStyle::Inset;
        let inset = theme_for_config(&config);
        config.password.style = crate::config::FieldStyle::Filled;
        let filled = theme_for_config(&config);
        config.password.style = crate::config::FieldStyle::Terminal;
        let terminal = theme_for_config(&config);
        config.password.style = crate::config::FieldStyle::Recessed;
        let recessed = theme_for_config(&config);

        assert_eq!(outline.surface.a, 0.0);
        assert_eq!(underline.surface.a, 0.0);
        assert_ne!(outline.border, underline.border);
        assert_ne!(inset.surface, filled.surface);
        assert_ne!(terminal.border, underline.border);
        assert_ne!(recessed.shadow, filled.shadow);
        assert_ne!(glass.surface, outline.surface);
    }

    #[test]
    fn wallpaper_seed_replaces_the_catalog_palette_only_when_enabled() {
        let mut config = crate::config::GreeterConfig::default();
        let seed = mandara_theme::Color::from_rgba8(220, 42, 85, 255);

        let catalog = theme_for_config(&config);
        assert_eq!(theme_for_config_seed(&config, Some(seed)), catalog);

        config.theme.from_wallpaper = true;
        let dynamic = theme_for_config_seed(&config, Some(seed));
        assert_ne!(dynamic.accent, catalog.accent);
        assert_eq!(theme_for_config_seed(&config, None), catalog);

        config.theme.accent = "#00ff00".into();
        assert_eq!(theme_for_config_seed(&config, Some(seed)).accent, Color { r: 0.0, g: 1.0, b: 0.0, a: 1.0 });
    }

    #[test]
    fn accessibility_tokens_expand_native_controls_and_remove_motion() {
        let mut config = crate::config::GreeterConfig::default();
        config.accessibility.large_text = true;
        config.accessibility.high_contrast = true;
        config.accessibility.reduced_motion = true;

        let accessible = theme_for_config(&config);
        let ordinary = theme(&mandara_theme::engine::default_palette(true));

        assert_eq!(accessible.font_size, ordinary.font_size * 1.2);
        assert_eq!(accessible.control_height, ordinary.control_height * 1.2);
        assert_eq!(accessible.motion, 0.0);
        assert_eq!(accessible.surface.a, 1.0);
        assert_eq!(accessible.border.a, 1.0);
    }
}
