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

/// Resolves the same catalog palette and optional accent override as the
/// GPUI greeter, then maps its semantic roles to CPUI.
pub fn theme_for_config(config: &crate::config::GreeterConfig) -> Theme {
    let dark = !config.draws_light();
    let mut palette = mandara_theme::catalog::find(&config.theme.preset)
        .or_else(|| mandara_theme::catalog::find(mandara_theme::DEFAULT_THEME))
        .map(|entry| entry.palette(dark))
        .unwrap_or_else(|| default_palette(dark));
    if let Ok(accent) = mandara_theme::Color::from_hex(config.theme.accent.trim()) {
        palette.primary = accent;
        palette.primary_glow = accent.with_alpha(0.5);
        palette.accent_gradient_start = accent;
        palette.accent_gradient_end = accent.rotate_hue(25.0).scale_chroma(1.15);
    }
    theme(&palette)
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
}
