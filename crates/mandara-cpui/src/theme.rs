//! Mandara semantic palette tokens translated for CPUI shell surfaces.

use cpui::{Color, Theme};
use mandara_config::ShellConfig;
use mandara_theme::{MandaraPalette, color::Color as MandaraColor, engine::default_palette};

/// Bounds retained from Mandara's typography control until it is exposed as a
/// shared configuration span. They keep a hand-edited scale from making CPUI
/// controls unusably small or large.
const MIN_TYPOGRAPHY_SCALE: f32 = 0.7;
const MAX_TYPOGRAPHY_SCALE: f32 = 2.0;

/// Converts one Mandara OKLCH colour to CPUI's non-premultiplied sRGB colour.
pub fn color(color: MandaraColor) -> Color {
    let [r, g, b, a] = color.to_rgba8();
    Color {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
}

/// Maps Mandara's semantic roles onto CPUI's shell theme roles.
pub fn theme(palette: &MandaraPalette) -> Theme {
    let base = if palette.is_dark {
        Theme::dark()
    } else {
        Theme::light()
    };
    let on_surface = color(palette.on_surface);
    let scrim = if palette.is_dark {
        Color::hex(0x000000).alpha(0.6)
    } else {
        Color::hex(0x000000).alpha(0.35)
    };

    Theme {
        background: color(palette.surface_dim),
        foreground: on_surface,
        surface: color(palette.surface_container),
        muted: color(palette.surface_container_low),
        muted_foreground: color(palette.on_surface_variant),
        border: color(palette.outline),
        border_strong: color(palette.primary_glow),
        accent: color(palette.primary),
        accent_foreground: color(palette.on_primary),
        secondary: color(palette.secondary),
        secondary_foreground: on_surface,
        danger: color(palette.urgent_coral),
        danger_foreground: on_surface,
        success: color(palette.success_emerald),
        success_foreground: on_surface,
        warning: color(palette.warning_amber),
        warning_foreground: on_surface,
        ring: color(palette.primary),
        shadow: color(palette.specular_rim_shadow),
        scrim,
        tooltip: color(palette.surface_container_high),
        tooltip_foreground: on_surface,
        selection: color(palette.primary_container),
        ..base
    }
}

/// The light/dark pair handed to CPUI's options at shell startup.
pub fn themes() -> (Theme, Theme) {
    (
        theme(&default_palette(false)),
        theme(&default_palette(true)),
    )
}

/// Applies the finite, bounded typography scale and bar shape radius from the
/// active shell configuration to both semantic themes.
pub fn themes_with(config: &ShellConfig) -> (Theme, Theme) {
    let scale = if config.typography.scale.is_finite() {
        config
            .typography
            .scale
            .clamp(MIN_TYPOGRAPHY_SCALE, MAX_TYPOGRAPHY_SCALE)
    } else {
        1.0
    };
    let font_size = Theme::light().font_size * scale;
    let radius = config.bar.shape_radius();
    let apply = |theme: Theme| theme.with_font_size(font_size).with_radius(radius);
    let (light, dark) = themes();
    (apply(light), apply(dark))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Theme;
    use mandara_config::ShellConfig;
    use mandara_theme::engine::default_palette;

    #[test]
    fn semantic_roles_map_to_the_cpui_theme() {
        let palette = default_palette(false);
        let mapped = theme(&palette);

        assert_eq!(mapped.background, color(palette.surface_dim));
        assert_eq!(mapped.foreground, color(palette.on_surface));
        assert_eq!(mapped.accent, color(palette.primary));
        assert_eq!(mapped.danger, color(palette.urgent_coral));
    }

    #[test]
    fn light_and_dark_themes_remain_distinct() {
        let (light, dark) = themes();

        assert!(!light.is_dark());
        assert!(dark.is_dark());
        assert_ne!(light.background, dark.background);
    }

    #[test]
    fn config_tokens_are_clamped_and_non_finite_values_fall_back() {
        let mut config = ShellConfig::default();
        config.typography.scale = 1.5;
        config.bar.corner_radius = 18.0;
        let (light, _) = themes_with(&config);
        assert_eq!(light.radius, 18.0);
        assert!(light.font_size > Theme::light().font_size);

        config.typography.scale = f32::NAN;
        config.bar.corner_radius = f32::INFINITY;
        let (fallback, _) = themes_with(&config);
        assert_eq!(fallback.font_size, Theme::light().font_size);
        assert_eq!(fallback.radius, ShellConfig::default().bar.shape_radius());
    }
}
