//! Studio's own appearance, independent of desktop Looks.

mod presets;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

use crate::desktop::StyleConfig;
use crate::surfaces::Span;
use crate::{MotionConfig, ShellConfig, ThemeMode, TypographyConfig};
use mandara_theme::{Color, PaletteAdjustments, SchemeVariant, ThemeSource};

pub use presets::{StudioLook, StudioLookDef};

/// An absent snapshot preserves the existing shell-following appearance.
/// A selected Look stores its values, so later desktop changes cannot alter it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioAppearance {
    pub look: StudioLook,
    pub theme: StudioPalette,
    pub style: StyleConfig,
    pub typography: TypographyConfig,
    pub motion: MotionConfig,
    #[serde(deserialize_with = "saved_frame")]
    pub frame: StudioFrame,
}

impl Default for StudioAppearance {
    fn default() -> Self {
        StudioLook::default().appearance()
    }
}

/// A fixed palette stays independent of wallpaper changes and desktop schedules.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioPalette {
    pub mode: ThemeMode,
    pub color: Color,
    pub variant: SchemeVariant,
    pub adjustments: PaletteAdjustments,
    pub transition_ms: u64,
}

impl Default for StudioPalette {
    fn default() -> Self {
        let [r, g, b, a] = Color::oklch(0.68, 0.12, 220.0).to_rgba8();
        Self {
            mode: ThemeMode::Dark,
            color: Color::from_rgba8(r, g, b, a),
            variant: SchemeVariant::TonalSpot,
            adjustments: Default::default(),
            transition_ms: crate::defaults::THEME_TRANSITION_MS,
        }
    }
}

impl StudioPalette {
    pub fn source(&self) -> ThemeSource {
        ThemeSource::Seed {
            color: self.color,
            variant: self.variant,
        }
    }
}

/// The window's structure; control designs remain shared with the shell.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FrameDesign {
    #[default]
    Classic,
    Glass,
    Header,
    Chassis,
    Console,
    Comic,
    Editorial,
    Terminal,
}

impl FrameDesign {
    /// The glass sidebar's tint over the window's fill.
    pub const GLASS_SIDEBAR: f32 = 0.7;

    /// How opaque this design's sidebar is in a window whose fill is
    /// `window` opaque: glass lets a little of the window through.
    pub fn sidebar_opacity(self, window: f32) -> f32 {
        match self {
            FrameDesign::Glass => 1.0 - (1.0 - Self::GLASS_SIDEBAR) * (1.0 - window.clamp(0.0, 1.0)),
            _ => 1.0,
        }
    }
}

/// A saved frame; one from before the sidebar had its own opacity keeps the
/// sidebar it had.
fn saved_frame<'de, D: serde::Deserializer<'de>>(from: D) -> Result<StudioFrame, D::Error> {
    #[derive(Deserialize)]
    struct Saved {
        sidebar_opacity: Option<f32>,
        #[serde(flatten)]
        frame: StudioFrame,
    }
    let Saved { sidebar_opacity, mut frame } = Saved::deserialize(from)?;
    frame.sidebar_opacity = sidebar_opacity.unwrap_or_else(|| frame.design.sidebar_opacity(frame.opacity));
    Ok(frame)
}

/// Window and navigation measurements in logical pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioFrame {
    pub design: FrameDesign,
    pub header_accent: bool,
    /// The window's own fill, behind the pages; the sidebar has its own.
    pub opacity: f32,
    /// The sidebar's fill. Absent (saved before it existed), it is what the
    /// design gave it ([`FrameDesign::sidebar_opacity`]).
    pub sidebar_opacity: f32,
    /// Blur what shows through the pages, or through the sidebar (needs a
    /// compositor that can).
    pub blur: bool,
    pub sidebar_blur: bool,
    pub controls_at_start: bool,
    /// Interior frame padding; the painted silhouette fills the native window.
    pub inset: f32,
    pub radius: f32,
    pub border: f32,
    pub title_height: f32,
    pub sidebar_width: f32,
    pub sidebar_inset: f32,
    pub nav_height: f32,
    pub nav_radius: f32,
    pub card_radius: f32,
    pub card_padding: f32,
}

impl Default for StudioFrame {
    fn default() -> Self {
        Self {
            design: FrameDesign::Classic,
            header_accent: false,
            opacity: 1.0,
            sidebar_opacity: 1.0,
            blur: false,
            sidebar_blur: false,
            controls_at_start: false,
            inset: 0.0,
            radius: 18.0,
            border: 1.0,
            title_height: 46.0,
            sidebar_width: 252.0,
            sidebar_inset: 0.0,
            nav_height: 38.0,
            nav_radius: 9.0,
            card_radius: 18.0,
            card_padding: 18.0,
        }
    }
}

/// Bounds keep hand-edited frame settings usable at the minimum window size.
pub mod ranges {
    use super::Span;
    pub const INSET: Span = Span::new(0.0, 28.0, 1.0);
    pub const RADIUS: Span = Span::new(0.0, 48.0, 1.0);
    pub const BORDER: Span = Span::new(0.0, 6.0, 0.5);
    pub const OPACITY: Span = Span::new(0.5, 1.0, 0.01);
    pub const TITLE_HEIGHT: Span = Span::new(32.0, 80.0, 1.0);
    pub const SIDEBAR_WIDTH: Span = Span::new(180.0, 340.0, 1.0);
    pub const NAV_HEIGHT: Span = Span::new(28.0, 56.0, 1.0);
}

impl StudioFrame {
    pub fn bounded(&self) -> Self {
        let d = Self::default();
        Self {
            inset: ranges::INSET.clamp(self.inset, d.inset),
            radius: ranges::RADIUS.clamp(self.radius, d.radius),
            border: ranges::BORDER.clamp(self.border, d.border),
            opacity: ranges::OPACITY.clamp(self.opacity, d.opacity),
            sidebar_opacity: ranges::OPACITY.clamp(self.sidebar_opacity, d.sidebar_opacity),
            title_height: ranges::TITLE_HEIGHT.clamp(self.title_height, d.title_height),
            sidebar_width: ranges::SIDEBAR_WIDTH.clamp(self.sidebar_width, d.sidebar_width),
            sidebar_inset: ranges::INSET.clamp(self.sidebar_inset, d.sidebar_inset),
            nav_height: ranges::NAV_HEIGHT.clamp(self.nav_height, d.nav_height),
            nav_radius: ranges::RADIUS.clamp(self.nav_radius, d.nav_radius),
            card_radius: crate::surfaces::ranges::CARD_RADIUS
                .clamp(self.card_radius, d.card_radius),
            card_padding: crate::surfaces::ranges::CARD_PADDING
                .clamp(self.card_padding, d.card_padding),
            ..self.clone()
        }
    }
}

impl ShellConfig {
    /// Studio resolves its own fonts only after the user chooses a Studio Look.
    pub fn studio_typography(&self) -> &TypographyConfig {
        self.studio
            .as_deref()
            .map_or(&self.typography, |studio| &studio.typography)
    }
}
