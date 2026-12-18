//! What the wallpaper generator works with, without its engine: a
//! [`Recipe`] (style, seed, palette, parameters, light or dark) fully
//! determines a wallpaper; [`Style`]s carry their [`ParamSpec`] tables,
//! [`PaletteSpec`]s name curated, custom or theme colors, and generated
//! files carry a hidden recipe sidecar ([`recipe_for`], [`prune`]).
//!
//! The shell, the wallpaper-generator plugin and Studio use this crate; the
//! pixels come from the `mandara-wallgen` companion, which they start for
//! previews, stills and video loops (see `mandara_services::wallgen`).

pub mod output;
pub mod palette;
pub mod params;
pub mod protocol;
pub mod recipe;
pub mod resolution;
pub mod rng;
pub mod schedule;
pub mod style;
pub mod video;

pub use output::{DEFAULT_JPEG_QUALITY, Format, Generated, OutputOptions, is_generated, prune, recipe_for, sidecar_path};
pub use palette::{DEFAULT_PALETTE, MAX_STOPS, MIN_STOPS, NamedPalette, PALETTES, PaletteSpec, named_palette, palettes, parse_hex};
pub use params::{COMMON_PARAMS, ParamSpec};
pub use recipe::{RECIPE_VERSION, Recipe};
pub use resolution::{MAX_PIXELS, Resolution};
pub use schedule::{is_due, next_due};
pub use style::Style;
pub use video::VideoOptions;
