//! "Use my image": how your SVG or PNG is laid out on the boot splash, the
//! GRUB theme and the Limine wallpaper. Drawing happens in the
//! `mandara-boot-look` companion.

use serde::{Deserialize, Serialize};

/// Largest image file accepted.
pub const MAX_FILE: u64 = 24 << 20;
/// Largest SVG accepted (text).
pub const MAX_SVG: u64 = 4 << 20;
/// Largest raster side accepted, and the largest output side.
pub const MAX_SIDE: u32 = 8192;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Spinner {
    #[default]
    Ring,
    Dots,
    None,
}

impl Spinner {
    pub const ALL: [Spinner; 3] = [Spinner::Ring, Spinner::Dots, Spinner::None];

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "ring" => Some(Spinner::Ring),
            "dots" => Some(Spinner::Dots),
            "none" | "off" => Some(Spinner::None),
            _ => None,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Spinner::Ring => "ring",
            Spinner::Dots => "dots",
            Spinner::None => "none",
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Position {
    #[default]
    Center,
    Upper,
    /// Below a centred menu (Limine draws its entries in the middle).
    Lower,
}

impl Position {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "center" | "centre" | "middle" => Some(Position::Center),
            "upper" | "top" => Some(Position::Upper),
            "lower" | "bottom" => Some(Position::Lower),
            _ => None,
        }
    }

    /// The image's vertical centre, as a share of the screen height.
    pub fn y(self) -> f32 {
        match self {
            Position::Center => 0.5,
            Position::Upper => 0.38,
            Position::Lower => 0.74,
        }
    }
}

/// How the image is laid out, and in which colours.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Options {
    /// `RRGGBB`.
    pub background: [u8; 3],
    /// Spinner, password field and menu highlight.
    pub accent: [u8; 3],
    pub spinner: Spinner,
    /// The image's height as a share of the screen's (`0.1..=0.8`).
    pub scale: f32,
    pub position: Position,
    /// Fill the whole screen with the image (photos) instead of placing
    /// it on the background colour (logos). `None`: decided by the image
    /// (an opaque picture fills, an SVG or a transparent one is placed).
    pub fill: Option<bool>,
}

impl Default for Options {
    fn default() -> Self {
        Self { background: [0x0b, 0x10, 0x1a], accent: [0x7c, 0xd5, 0xc4], spinner: Spinner::Ring, scale: 0.28, position: Position::Center, fill: None }
    }
}

pub const SCALE_RANGE: (f32, f32) = (0.1, 0.8);

impl Options {
    pub fn clamped(mut self) -> Self {
        self.scale = if self.scale.is_finite() { self.scale.clamp(SCALE_RANGE.0, SCALE_RANGE.1) } else { Options::default().scale };
        self
    }
}
