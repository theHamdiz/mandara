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
}
