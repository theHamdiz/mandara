//! Surface grain (`Grain`): a fine procedural texture any surface can wear
//! (the dock, the taskbar, and later cards, bars, panels and Studio).
//!
//! One settings type for every surface, so they all offer the same styles
//! and bounds. [`Grain::default`] is off: tables written before a surface
//! had grain load without it, and a surface only shows grain once someone
//! picks a style. Every number is clamped to a named [`Span`] (`ranges`)
//! when read, so a hand-edited value can never become loud or costly.
//! Re-exported from [`crate::desktop`].

use serde::{Deserialize, Serialize};

use crate::surfaces::Span;

/// The grain's look (`style`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GrainStyle {
    /// No grain (the default).
    #[default]
    None,
    /// An even, single-pixel sand: light and dark specks in equal measure.
    Fine,
    /// Soft clumps of grain, like fast photographic film.
    Film,
    /// Short horizontal fibres over a faint tooth, like laid paper.
    Paper,
    /// Sparse dark flecks on a clean surface, like speckled stone.
    Speckle,
}

impl GrainStyle {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Fine,
        Self::Film,
        Self::Paper,
        Self::Speckle,
    ];
}

/// The colour of the specks (`tint`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GrainTint {
    /// Pure white and black specks.
    #[default]
    Neutral,
    /// Light and dark specks in the hue of the surface's palette.
    Surface,
}

impl GrainTint {
    pub const ALL: [Self; 2] = [Self::Neutral, Self::Surface];
}

/// Default values.
pub mod defaults {
    /// Strongest speck alpha: subtle, visible on close look.
    pub const AMOUNT: f32 = 0.05;
    /// Shipped strength for Studio, cards, bars, the launcher and panels.
    pub const SURFACE_AMOUNT: f32 = 0.035;
    /// Shipped strength for the dock.
    pub const DOCK_AMOUNT: f32 = 0.045;
    /// Speck size, logical px.
    pub const SCALE: f32 = 1.0;
    pub const CONTRAST: f32 = 1.0;
}

/// Named bounds of the grain's numbers.
pub mod ranges {
    use super::Span;

    /// Strongest speck alpha: never more than a texture, never a pattern.
    pub const AMOUNT: Span = Span::new(0.0, 0.12, 0.005);
    /// Speck size, logical px.
    pub const SCALE: Span = Span::new(1.0, 3.0, 0.25);
    /// How far specks spread from faint to strong.
    pub const CONTRAST: Span = Span::new(0.5, 1.5, 0.05);
}

/// Grain over a surface. Read it through the accessors (or [`Self::sanitized`]):
/// they clamp every number to [`ranges`].
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grain {
    /// Missing on configs written before film grain shipped: stay off.
    #[serde(default = "missing_style")]
    pub style: GrainStyle,
    /// Strongest speck alpha, 0–0.12.
    #[serde(default = "missing_amount")]
    pub amount: f32,
    /// Speck size, 1–3 logical px.
    #[serde(default = "missing_scale")]
    pub scale: f32,
    /// Spread from faint to strong specks, 0.5–1.5.
    #[serde(default = "missing_contrast")]
    pub contrast: f32,
    #[serde(default = "missing_tint")]
    pub tint: GrainTint,
    /// A different random field (two surfaces side by side need not match).
    #[serde(default)]
    pub seed: u32,
}

fn missing_style() -> GrainStyle {
    GrainStyle::None
}
fn missing_amount() -> f32 {
    defaults::AMOUNT
}
fn missing_scale() -> f32 {
    defaults::SCALE
}
fn missing_contrast() -> f32 {
    defaults::CONTRAST
}
fn missing_tint() -> GrainTint {
    GrainTint::Neutral
}

/// Grain omitted from an existing config: the look that config already had.
pub fn absent() -> Grain {
    Grain {
        style: GrainStyle::None,
        amount: defaults::AMOUNT,
        scale: defaults::SCALE,
        contrast: defaults::CONTRAST,
        tint: GrainTint::Neutral,
        seed: 0,
    }
}

/// Surface grain omitted from an existing config.
pub fn absent_surfaces() -> SurfaceGrain {
    SurfaceGrain {
        studio: absent(),
        cards: absent(),
        bars: absent(),
        launcher: absent(),
        panels: absent(),
    }
}

impl Default for Grain {
    /// Film grain at the shipped surface strength.
    fn default() -> Self {
        Self {
            style: GrainStyle::Film,
            amount: defaults::SURFACE_AMOUNT,
            scale: defaults::SCALE,
            contrast: defaults::CONTRAST,
            tint: GrainTint::Neutral,
            seed: 0,
        }
    }
}

impl Grain {
    /// The dock's shipped grain: film, a little stronger, tinted with the surface.
    pub fn dock_default() -> Self {
        Self {
            style: GrainStyle::Film,
            amount: defaults::DOCK_AMOUNT,
            scale: defaults::SCALE,
            contrast: defaults::CONTRAST,
            tint: GrainTint::Surface,
            seed: 0,
        }
    }
}

impl Grain {
    /// Grain in `style` at the default strength.
    pub fn with_style(style: GrainStyle) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    pub fn amount(&self) -> f32 {
        ranges::AMOUNT.clamp(self.amount, defaults::AMOUNT)
    }

    pub fn scale(&self) -> f32 {
        ranges::SCALE.clamp(self.scale, defaults::SCALE)
    }

    pub fn contrast(&self) -> f32 {
        ranges::CONTRAST.clamp(self.contrast, defaults::CONTRAST)
    }

    /// Whether anything is drawn.
    pub fn is_on(&self) -> bool {
        self.style != GrainStyle::None && self.amount() > 0.0
    }

    /// Every number inside its range.
    pub fn sanitized(&self) -> Self {
        Self {
            amount: self.amount(),
            scale: self.scale(),
            contrast: self.contrast(),
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_film_and_inside_its_ranges() {
        let g = Grain::default();
        assert!(g.is_on());
        assert_eq!(g.style, GrainStyle::Film);
        assert_eq!(g.amount, defaults::SURFACE_AMOUNT);
        assert_eq!(g.tint, GrainTint::Neutral);
        assert_eq!(g.sanitized(), g);
        assert!(Grain::with_style(GrainStyle::Film).is_on());
        assert!(
            !Grain {
                amount: 0.0,
                ..Grain::with_style(GrainStyle::Fine)
            }
            .is_on(),
            "zero amount draws nothing"
        );
        assert!(
            !Grain {
                style: GrainStyle::None,
                ..Grain::default()
            }
            .is_on()
        );
        // A table without the keys keeps the look older configs already had.
        let empty: Grain = toml::from_str("").unwrap();
        assert_eq!(empty, absent());
        assert!(!empty.is_on());
        let partial: Grain = toml::from_str("style = \"paper\"\n").unwrap();
        assert_eq!(
            partial,
            Grain {
                style: GrainStyle::Paper,
                ..absent()
            }
        );
        let dock = Grain::dock_default();
        assert_eq!(
            (dock.style, dock.amount, dock.tint),
            (GrainStyle::Film, defaults::DOCK_AMOUNT, GrainTint::Surface)
        );
    }

    #[test]
    fn every_number_is_clamped() {
        let wild = Grain {
            style: GrainStyle::Speckle,
            amount: 5.0,
            scale: 40.0,
            contrast: -3.0,
            tint: GrainTint::Surface,
            seed: 9,
        };
        let s = wild.sanitized();
        assert_eq!(
            (s.amount, s.scale, s.contrast),
            (ranges::AMOUNT.max, ranges::SCALE.max, ranges::CONTRAST.min)
        );
        assert_eq!(
            (s.style, s.tint, s.seed),
            (GrainStyle::Speckle, GrainTint::Surface, 9),
            "choices are kept"
        );
        let nan = Grain {
            amount: f32::NAN,
            scale: f32::INFINITY,
            contrast: f32::NAN,
            ..Grain::default()
        };
        let cleaned = nan.sanitized();
        assert_eq!(
            (cleaned.amount, cleaned.scale, cleaned.contrast),
            (defaults::AMOUNT, defaults::SCALE, defaults::CONTRAST),
            "non-finite values fall back to the defaults"
        );
    }

    #[test]
    fn ids_are_kebab_case_and_complete() {
        let ids = |v: Vec<serde_json::Value>| {
            v.into_iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(GrainStyle::ALL
                .iter()
                .map(|s| serde_json::to_value(s).unwrap())
                .collect()),
            ["none", "fine", "film", "paper", "speckle"]
        );
        assert_eq!(
            ids(GrainTint::ALL
                .iter()
                .map(|s| serde_json::to_value(s).unwrap())
                .collect()),
            ["neutral", "surface"]
        );
    }
}

/// Grain for each surface family (`[grain.studio]`, `[grain.cards]`, …).
/// Each surface ships with film grain and can be changed on its own.
/// The dock and the taskbar keep their own.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SurfaceGrain {
    /// Mandara Studio's window, behind its pages.
    #[serde(default = "absent")]
    pub studio: Grain,
    /// Cards and grouped surfaces (Studio's and the shell's).
    #[serde(default = "absent")]
    pub cards: Grain,
    /// The bars and their capsules.
    #[serde(default = "absent")]
    pub bars: Grain,
    /// The launcher.
    #[serde(default = "absent")]
    pub launcher: Grain,
    /// Drop-down and plugin panels.
    #[serde(default = "absent")]
    pub panels: Grain,
}

#[cfg(test)]
mod surface_tests {
    use super::*;

    #[test]
    fn every_surface_starts_with_film_grain_and_reads_its_own_table() {
        let g = SurfaceGrain::default();
        assert!(
            [g.studio, g.cards, g.bars, g.launcher, g.panels]
                .iter()
                .all(|g| g.style == GrainStyle::Film
                    && g.amount == defaults::SURFACE_AMOUNT
                    && g.tint == GrainTint::Neutral)
        );
        let g: SurfaceGrain = toml::from_str("[bars]\nstyle = \"paper\"\namount = 9.0\n").unwrap();
        assert_eq!(g.bars.style, GrainStyle::Paper);
        assert!(g.bars.amount() <= ranges::AMOUNT.max, "clamped when read");
        assert_eq!(
            g.cards.style,
            GrainStyle::None,
            "a surface omitted from an existing file stays as it was"
        );
        let off: SurfaceGrain = toml::from_str("[cards]\nstyle = \"none\"\n").unwrap();
        assert_eq!(off.cards.style, GrainStyle::None);
    }
}
