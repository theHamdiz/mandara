//! CPUI interpretations of Mandara Login's six Looks.
//!
//! The GPUI versions are elaborate view trees (`view/meridian.rs`,
//! `view/ghostline.rs`, `view/chrome_halo.rs`). This slice keeps their
//! identity in theme tokens and accent colours, so the login screen reads as
//! the same Look without porting thousands of lines of GPUI-specific drawing.

use cpui::{Color, Theme};

use crate::config::{BackgroundMode, GreeterConfig};

pub const ALL: [&str; 6] = [
    "mandara",
    "midnight-card",
    "material-you",
    "ghostline",
    "chrome-halo",
    "meridian",
];

/// Accent for a Look. Named constants: these are design tokens, not user data.
pub fn accent(look: &str) -> Color {
    match look {
        "midnight-card" => Color::hex(0x8ab4f8),
        "material-you" => Color::hex(0xb0a1ff),
        "ghostline" => Color::hex(0x7dd3fc),
        "chrome-halo" => Color::hex(0xf5b8ff),
        "meridian" => Color::hex(0xfbbf24),
        _ => Color::hex(0x2563eb),
    }
}

/// Corner radius for a Look, in logical pixels.
pub fn radius(look: &str) -> f32 {
    match look {
        "midnight-card" => 10.0,
        "ghostline" => 2.0,
        "chrome-halo" => 14.0,
        "meridian" => 20.0,
        _ => 12.0,
    }
}

pub fn apply(look: &str, theme: Theme) -> Theme {
    theme.with_accent(accent(look)).with_radius(radius(look))
}

/// Applies the configured preset and clamps the config's glass/rim tokens to
/// theme opacities. Input comes from the read-only config adapter.
pub fn from_config(config: &GreeterConfig, theme: Theme) -> Theme {
    let look = config.theme.preset.as_str();
    let glass = config.theme.glass.clamp(0.0, 1.0);
    let rim = config.theme.rim.clamp(0.0, 1.0);
    let themed = apply(look, theme);
    Theme {
        muted: themed.muted.alpha(glass.max(0.05)),
        border_strong: themed.border_strong.alpha(rim.max(0.05)),
        ..themed
    }
}

/// Backdrop colour derived from the configured mode. Video and still images
/// are not decoded in this slice; `Auto` behaves as the aurora fallback.
pub fn backdrop(mode: BackgroundMode, theme: &Theme) -> Color {
    match mode {
        BackgroundMode::Video | BackgroundMode::Stills => theme.surface,
        BackgroundMode::Aurora | BackgroundMode::Auto | BackgroundMode::Solid => theme.background,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Theme;

    #[test]
    fn every_named_look_changes_the_theme() {
        for look in ALL {
            let themed = apply(look, Theme::light());
            assert_eq!(themed.accent, accent(look));
            assert_eq!(themed.radius, radius(look));
        }
    }

    #[test]
    fn unknown_look_uses_the_default_accent() {
        assert_eq!(accent("unknown"), accent("mandara"));
    }

    #[test]
    fn config_tokens_drive_the_theme() {
        let config = GreeterConfig::default();
        let themed = from_config(&config, Theme::light());
        assert_eq!(themed.accent, accent(config.theme.preset.as_str()));
        assert!(themed.muted.a <= 1.0);
    }

    #[test]
    fn backdrop_modes_map_without_decoding_images() {
        let theme = Theme::dark();
        assert_eq!(backdrop(BackgroundMode::Auto, &theme), theme.background);
        assert_eq!(backdrop(BackgroundMode::Video, &theme), theme.surface);
    }
}
