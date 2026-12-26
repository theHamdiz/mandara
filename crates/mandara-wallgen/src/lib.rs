//! Mandara's procedural wallpaper engine, shipped as the `mandara-wallgen`
//! companion beside the shell (see [`serve`] for its protocol).
//!
//! A [`Recipe`] (style, seed, palette, parameters, light or dark) fully
//! determines a wallpaper. [`render`] turns it into pixels at any size:
//! deterministic (same recipe and size, same pixels on every machine) and
//! resolution-independent (a 1080p and an 8K render are the same picture).
//! [`save`] writes it as compact lossless WebP (or PNG / JPEG) with a
//! hidden recipe sidecar so it can be re-rendered or remixed later, and
//! [`render_video`] writes a seamless AV1 loop.
//!
//! * [`Style`]: thirteen styles, each with its own [`ParamSpec`] table, plus
//!   [`COMMON_PARAMS`] (tone, color, finish, framing, motion) shared by all.
//! * [`PaletteSpec`]: curated [`palettes`], custom hex stops or the live
//!   shell theme; every blend happens in OKLab.
//! * Scheduling helpers: [`next_due`] and [`prune`].
//!
//! The recipes, styles, palettes and file bookkeeping live in
//! `mandara-wallgen-model`, which the shell links; this engine is linked
//! only into the companion, which the wallpaper-generator plugin, the
//! picker and Studio start for every picture.

mod color;
mod dither;
mod fmath;
mod noise;
mod output;
mod palette;
mod render;
pub mod serve;
mod styles;
mod video;

use image::RgbImage;
use mandara_wallgen_model::output as files;
use mandara_wallgen_model::{params, recipe, style};

pub use mandara_wallgen_model::{COMMON_PARAMS, DEFAULT_JPEG_QUALITY, DEFAULT_PALETTE, Format, Generated, MAX_PIXELS, MAX_STOPS, MIN_STOPS, NamedPalette, OutputOptions, PALETTES, PaletteSpec, ParamSpec, RECIPE_VERSION, Recipe, Resolution, Style, VideoOptions, is_due, is_generated, named_palette, next_due, palettes, parse_hex, protocol, prune, recipe_for, sidecar_path};
pub use output::{encode, encode_resolved};
pub use video::{render_video, render_video_announced};

/// Identifies this engine in recipe sidecars.
pub const ENGINE: &str = concat!("mandara-wallgen ", env!("CARGO_PKG_VERSION"));

/// Renders `recipe` at `width × height` (each at least 1).
pub fn render(recipe: &Recipe, width: u32, height: u32) -> RgbImage {
    render::render_rgb8(recipe, width, height, 0.0, false)
}

/// A fast render for live previews (≈320 × 180 in milliseconds). It is
/// the same picture as [`render`], skipping refinements (edge
/// supersampling) that only show at full size.
pub fn preview(recipe: &Recipe, width: u32, height: u32) -> RgbImage {
    render::render_rgb8(recipe, width, height, 0.0, true)
}

/// Frame of the recipe's seamless loop at phase `t ∈ [0, 1)`;
/// `render_frame(r, w, h, 0.0) == render(r, w, h)` and `t = 1` equals `t = 0`.
pub fn render_frame(recipe: &Recipe, width: u32, height: u32, t: f32) -> RgbImage {
    render::render_rgb8(recipe, width, height, t, false)
}

/// Renders `recipe` at `options.resolution` and writes it to
/// `options.dir` (atomically), with its recipe sidecar.
pub fn save(recipe: &Recipe, options: &OutputOptions) -> Result<Generated, String> {
    save_announced(recipe, options, &|_, _| Ok(()))
}

/// [`save`], calling `announce` with the file's and its sidecar's paths
/// once both are in place under a name no other file had
/// ([`files::publish`]).
pub fn save_announced(recipe: &Recipe, options: &OutputOptions, announce: &dyn Fn(&std::path::Path, &std::path::Path) -> Result<(), String>) -> Result<Generated, String> {
    use std::io::Write as _;
    let (width, height) = options.resolution.size();
    let img = render(recipe, width, height);
    // `Lossless` resolves to WebP or PNG here, and names the file by it.
    let (bytes, format) = encode_resolved(&img, options.format)?;
    drop(img);
    let stem = options.name.clone().unwrap_or_else(|| files::default_stem(recipe, width, height));
    std::fs::create_dir_all(&options.dir).map_err(|e| files::io_error(&files::first_path(&options.dir, &stem, format.extension()), &e))?;
    let tmp = files::staging_path(&options.dir, &stem, format.extension());
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(&bytes)?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(files::io_error(&tmp, &e));
    }
    let (path, recipe_path) = files::publish(&tmp, &options.dir, &stem, format.extension(), recipe, (width, height), "image", ENGINE, announce)?;
    Ok(Generated { path, recipe_path, width, height, bytes: bytes.len() as u64 })
}

/// The help, and the message for a call it doesn't understand, in your
/// language (`LANG`); command names and flags stay as they are typed.
pub fn usage() -> String {
    use mandara_i18n::{t, tf};
    let b = mandara_version::companions::WALLGEN.binary;
    let rows = [
        (format!("{b} --companion-info"), t("print the companion's id, version and protocol as JSON")),
        (format!("{b} --version"), t("print the version")),
        (format!("{b} serve"), t("serve one request on standard input")),
    ];
    let width = rows.iter().map(|(command, _)| command.chars().count()).max().unwrap_or(0);
    let mut out = tf("{binary}: Mandara's wallpaper generator, started by the shell.", &[("binary", &b)]);
    out.push_str("\n\n");
    out.push_str(t("Usage:"));
    for (command, what) in rows {
        out.push_str(&format!("\n  {command:<width$}  {what}"));
    }
    out.push_str("\n\n");
    out.push_str(&tf("Install or update it in Mandara Studio → Wallpaper → Generator, or with {command}.", &[("command", &"`mandara companion install wallgen`")]));
    out
}

#[cfg(test)]
mod usage_tests {
    /// The help comes in your language, with every command and flag as it
    /// is typed.
    #[test]
    fn the_help_is_translated_and_keeps_its_commands() {
        let english = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), super::usage);
        let french = mandara_i18n::with_language(Some(mandara_i18n::Lang::Fr), super::usage);
        assert_ne!(english, french);
        assert!(english.contains("Usage:") && !french.contains("Usage:"));
        for typed in ["mandara-wallgen --companion-info", "mandara-wallgen --version", "mandara-wallgen serve", "`mandara companion install wallgen`"] {
            assert!(english.contains(typed) && french.contains(typed), "{typed}");
        }
    }
}
