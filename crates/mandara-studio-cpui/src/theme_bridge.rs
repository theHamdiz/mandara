//! `MandaraPalette` semantic tokens → CPUI theme tokens.
//!
//! One place to map OKLCH-derived Mandara colours into the sRGB, non-premultiplied
//! `cpui::Color`. Sizes and radii stay CPUI defaults until the design-token
//! ratchet is ported with the rest of Studio.

use cpui::{Color, Theme};
use mandara_config::ShellConfig;
use mandara_theme::{MandaraPalette, color::Color as MandaraColor, engine::default_palette};

use crate::tokens::spacing;

/// Converts one Mandara OKLCH colour to CPUI's sRGB components.
pub fn color(color: MandaraColor) -> Color {
    let [r, g, b, a] = color.to_rgba8();
    Color {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }
}

/// Maps every colour role Mandara Studio needs onto a CPUI theme.
pub fn theme(palette: &MandaraPalette) -> Theme {
    let base = if palette.is_dark { Theme::dark() } else { Theme::light() };
    let on = color(palette.on_surface);
    let scrim_color = if palette.is_dark {
        Color::hex(0x000000).alpha(0.6)
    } else {
        Color::hex(0x000000).alpha(0.35)
    };

    Theme {
        background: color(palette.surface_dim),
        foreground: on,
        surface: color(palette.surface_container),
        muted: color(palette.surface_container_low),
        muted_foreground: color(palette.on_surface_variant),
        border: color(palette.outline),
        border_strong: color(palette.primary_glow),
        accent: color(palette.primary),
        accent_foreground: color(palette.on_primary),
        secondary: color(palette.secondary),
        secondary_foreground: on,
        danger: color(palette.urgent_coral),
        danger_foreground: on,
        success: color(palette.success_emerald),
        success_foreground: on,
        warning: color(palette.warning_amber),
        warning_foreground: on,
        ring: color(palette.primary),
        shadow: color(palette.specular_rim_shadow),
        scrim: scrim_color,
        tooltip: color(palette.surface_container_high),
        tooltip_foreground: on,
        selection: color(palette.primary_container),
        ..base
    }
}

/// The pair handed to `Options::themes`, so system light/dark works on day one.
pub fn themes() -> (Theme, Theme) {
    (theme(&default_palette(false)), theme(&default_palette(true)))
}

/// Applies Mandara's text scale and bar corner radius to the token bridge.
pub fn themes_with(config: &ShellConfig) -> (Theme, Theme) {
    let scale = if config.typography.scale.is_finite() { config.typography.scale.clamp(0.7, 2.0) } else { crate::tokens::FALLBACK_SCALE };
    let radius = config.bar.corner_radius.clamp(0.0, spacing::XXL);
    let body = Theme::light().font_size * scale;
    let apply = |tokens: Theme| tokens.with_font_size(body).with_radius(radius);
    (apply(theme(&default_palette(false))), apply(theme(&default_palette(true))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_roles_are_mapped() {
        let palette = default_palette(false);
        let mapped = theme(&palette);
        assert_eq!(mapped.background, color(palette.surface_dim));
        assert_eq!(mapped.foreground, color(palette.on_surface));
        assert_eq!(mapped.accent, color(palette.primary));
        assert_eq!(mapped.danger, color(palette.urgent_coral));
        assert!(!mapped.is_dark());
    }

    #[test]
    fn dark_palette_produces_a_dark_theme() {
        let (light, dark) = themes();
        assert!(!light.is_dark());
        assert!(dark.is_dark());
        assert_ne!(light.background, dark.background);
    }

    #[test]
    fn config_tokens_drive_size_and_radius() {
        let mut config = ShellConfig::default();
        config.typography.scale = 1.5;
        config.bar.corner_radius = spacing::LG;
        let (light, _) = themes_with(&config);
        assert_eq!(light.radius, spacing::LG);
        assert!(light.font_size > Theme::light().font_size);
    }
}
