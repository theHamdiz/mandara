//! Palettes: curated named sets (the Mandara signatures, community
//! favourites and a few moods), custom hex stops, or colors handed in from
//! the live shell theme. The engine (`mandara-wallgen`) resolves each one to
//! a scheme: its stops ordered from deepest to brightest, with a smooth OKLab
//! ramp through them.

use mandara_i18n::tk;
use serde::{Deserialize, Serialize};

/// Fewest and most stops a palette may have.
pub const MIN_STOPS: usize = 2;
pub const MAX_STOPS: usize = 8;
/// The palette used when a spec resolves to fewer than [`MIN_STOPS`] colors.
pub const DEFAULT_PALETTE: &str = "mandara-corniche";

/// A curated palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NamedPalette {
    /// Stable kebab-case id (used in recipes).
    pub id: &'static str,
    /// English label, marked for translation (`mandara_i18n::tr` it).
    pub label: &'static str,
    /// `#rrggbb` stops, deepest first.
    pub colors: &'static [&'static str],
}

const fn named(id: &'static str, label: &'static str, colors: &'static [&'static str]) -> NamedPalette {
    NamedPalette { id, label, colors }
}

/// Every curated palette: the Mandara signatures first.
pub const PALETTES: &[NamedPalette] = &[
    named("mandara-corniche", tk("Mandara Corniche"), &["#040d18", "#0a2238", "#134d66", "#2aa3a8", "#5fe0d4", "#e9c98b"]),
    named("montaza-twilight", tk("Montaza Twilight"), &["#0b0818", "#211845", "#4b2f7f", "#b9a0ff", "#ff9d7d", "#ffc56e"]),
    named("mandara-obsidian", tk("Mandara Obsidian"), &["#030303", "#100f0d", "#262016", "#1f7a58", "#3fdc9a", "#ebc56a"]),
    named("pharos-night", tk("Pharos Night"), &["#050817", "#101a32", "#2b4a8c", "#7eabff", "#ff92b4", "#ffd56e"]),
    named("qaitbay-citadel", tk("Qaitbay Citadel"), &["#15110d", "#2b2219", "#5e4a33", "#72c4db", "#e48f7b", "#f2b66c"]),
    named("stanley-sunset", tk("Stanley Sunset"), &["#160e1b", "#2a1c32", "#6a3b6e", "#c69eff", "#ff8c8f", "#ffba6e"]),
    named("catppuccin-mocha", tk("Catppuccin Mocha"), &["#11111b", "#1e1e2e", "#45475a", "#89b4fa", "#cba6f7", "#f5c2e7", "#fab387"]),
    named("rose-pine", tk("Rosé Pine"), &["#12101b", "#191724", "#26233a", "#31748f", "#c4a7e7", "#ebbcba", "#f6c177"]),
    named("tokyo-night", tk("Tokyo Night"), &["#101014", "#1a1b26", "#24283b", "#3d59a1", "#7aa2f7", "#bb9af7", "#7dcfff"]),
    named("kanagawa", tk("Kanagawa"), &["#16161d", "#1f1f28", "#2d4f67", "#7e9cd8", "#957fb8", "#ffa066", "#e6c384"]),
    named("nord", tk("Nord"), &["#1d222b", "#2e3440", "#4c566a", "#5e81ac", "#88c0d0", "#b48ead", "#ebcb8b"]),
    named("gruvbox", tk("Gruvbox"), &["#141617", "#1d2021", "#3c3836", "#458588", "#8ec07c", "#fabd2f", "#fe8019"]),
    named("dracula", tk("Dracula"), &["#14151b", "#21222c", "#44475a", "#6272a4", "#bd93f9", "#ff79c6", "#8be9fd"]),
    named("sunset", tk("Sunset"), &["#140b26", "#3a1752", "#8a2a6a", "#e0505e", "#ff9a5a", "#ffd88a"]),
    named("forest", tk("Forest"), &["#07130e", "#10291f", "#245840", "#5c9a63", "#b8cf86", "#f0e4b4"]),
    named("desert", tk("Desert"), &["#1e120c", "#4a2a19", "#94532e", "#d38f53", "#ecc387", "#f8e6c4"]),
    named("ocean", tk("Ocean"), &["#020b17", "#05264a", "#0a5486", "#1a9cc0", "#7ddcdc", "#e6fbff"]),
    named("rose-gold", tk("Rose Gold"), &["#160f11", "#3a2328", "#7d4a52", "#cc8d86", "#f0c2ad", "#fbe6d8"]),
    named("mono", tk("Monochrome"), &["#09090b", "#18181c", "#34343a", "#66666e", "#b4b4bc", "#f1f1f3"]),
];

/// Every curated palette (see [`PALETTES`]).
pub fn palettes() -> &'static [NamedPalette] {
    PALETTES
}

/// The curated palette with this id.
pub fn named_palette(id: &str) -> Option<&'static NamedPalette> {
    PALETTES.iter().find(|p| p.id == id)
}

/// Where a recipe's colors come from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PaletteSpec {
    /// A curated palette by id ([`palettes`]).
    Named(String),
    /// Hex stops (`#rrggbb`), 2–8.
    Custom(Vec<String>),
    /// Colors from the live shell theme, passed in by the caller.
    Theme(Vec<String>),
}

impl Default for PaletteSpec {
    fn default() -> Self {
        PaletteSpec::Named(DEFAULT_PALETTE.into())
    }
}

/// `#rrggbb` / `rrggbb` / `#rgb` → bytes.
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    let b = s.strip_prefix('#').unwrap_or(s);
    if !b.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize, n: usize| u8::from_str_radix(&b[i..i + n], 16).ok();
    match b.len() {
        6 => Some([byte(0, 2)?, byte(2, 2)?, byte(4, 2)?]),
        3 => Some([byte(0, 1)? * 17, byte(1, 1)? * 17, byte(2, 1)? * 17]),
        _ => None,
    }
}

impl PaletteSpec {
    /// The hex stops this spec names (unvalidated).
    pub fn hex_stops(&self) -> Vec<String> {
        match self {
            PaletteSpec::Named(id) => named_palette(id).map(|p| p.colors.iter().map(|c| (*c).to_string()).collect()).unwrap_or_default(),
            PaletteSpec::Custom(c) | PaletteSpec::Theme(c) => c.clone(),
        }
    }

    /// Whether this spec resolves on its own (known id, 2–8 valid hex
    /// stops) rather than falling back to the default palette.
    pub fn is_valid(&self) -> bool {
        let stops = self.hex_stops();
        (MIN_STOPS..=MAX_STOPS).contains(&stops.len()) && stops.iter().all(|s| parse_hex(s).is_some())
    }

    /// Display label: the curated name, or a generic one.
    pub fn label(&self) -> &'static str {
        match self {
            PaletteSpec::Named(id) => named_palette(id).map_or(tk("Custom"), |p| p.label),
            PaletteSpec::Custom(_) => tk("Custom"),
            PaletteSpec::Theme(_) => tk("Current theme"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_palette_is_valid() {
        let mut ids = std::collections::BTreeSet::new();
        for p in PALETTES {
            assert!(ids.insert(p.id), "duplicate {}", p.id);
            let spec = PaletteSpec::Named(p.id.into());
            assert!(spec.is_valid(), "{}", p.id);
            assert_eq!(spec.hex_stops().len(), p.colors.len());
        }
        assert!(PALETTES.len() >= 15);
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("#0a1520"), Some([10, 21, 32]));
        assert_eq!(parse_hex("FFF"), Some([255, 255, 255]));
        assert_eq!(parse_hex(" #abc "), Some([0xAA, 0xBB, 0xCC]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#ggg"), None);
    }

    #[test]
    fn invalid_specs_are_told_apart() {
        assert!(!PaletteSpec::Custom(vec!["#ff0000".into(), "nope".into()]).is_valid());
        assert!(!PaletteSpec::Named("no-such".into()).is_valid());
        assert!(!PaletteSpec::Custom(vec!["#101010".into(); 12]).is_valid());
        assert!(PaletteSpec::Theme(vec!["#101820".into(), "#5fe0d4".into()]).is_valid());
    }
}
