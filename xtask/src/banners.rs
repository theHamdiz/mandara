//! `cargo xtask banners`: export the README banner from [`banner.html`] with
//! headless Chromium (lossless WebP at 2560×800, transparent).

use std::path::{Path, PathBuf};

use image::RgbaImage;
use mandara_webp::encode_rgba;

use crate::root;

fn encode_webp(img: &RgbaImage) -> Result<Vec<u8>, String> {
    encode_rgba(img.as_raw(), img.width(), img.height(), &[]).map_err(|e| e.to_string())
}

const BANNER_CSS_W: u32 = 1280;
const BANNER_CSS_H: u32 = 400;
const BANNER_SCALE: u32 = 2;

/// Render [`assets/artwork/banner.html`] for both colour schemes.
pub fn banners(args: &[String]) -> Result<(), String> {
    let check = args.iter().any(|a| a == "--check");
    if check {
        ensure_committed_match_source()?;
        println!("banners: committed WebP files match the HTML source");
        return Ok(());
    }
    let browser = find_chromium()
        .ok_or("no Chromium binary: set MANDARA_SITE_BROWSER or install Playwright's Chromium")?;
    let html = root().join("assets/artwork/banner.html");
    if !html.is_file() {
        return Err(format!("missing {}", html.display()));
    }
    let url = format!(
        "file://{}",
        html.canonicalize().map_err(|e| e.to_string())?.display()
    );
    let brand = root().join("assets/brand");
    for theme in ["light", "dark"] {
        let png = std::env::temp_dir().join(format!("mandara-banner-{theme}.png"));
        render_png(&browser, &format!("{url}?theme={theme}"), &png)?;
        let img = image::open(&png).map_err(|e| e.to_string())?.to_rgba8();
        let (w, h) = img.dimensions();
        let expect = (BANNER_CSS_W * BANNER_SCALE, BANNER_CSS_H * BANNER_SCALE);
        if (w, h) != expect {
            return Err(format!("{theme}: expected {expect:?}, got ({w}, {h})"));
        }
        let webp = encode_webp(&img)?;
        let out = brand.join(format!("mandara-banner-{theme}.webp"));
        std::fs::write(&out, webp).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(png);
        println!("wrote {}", out.display());
    }
    Ok(())
}

fn render_png(browser: &Path, url: &str, out: &Path) -> Result<(), String> {
    let output = std::process::Command::new(browser)
        .args([
            "--headless=new",
            "--hide-scrollbars",
            "--disable-gpu",
            "--allow-file-access-from-files",
            &format!("--force-device-scale-factor={BANNER_SCALE}"),
            &format!("--window-size={BANNER_CSS_W},{BANNER_CSS_H}"),
            "--default-background-color=00000000",
            &format!("--screenshot={}", out.display()),
            url,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "chromium screenshot failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if !out.is_file() {
        return Err(format!("chromium did not write {}", out.display()));
    }
    Ok(())
}

fn find_chromium() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("MANDARA_SITE_BROWSER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let home = std::env::var_os("HOME")?;
    let cache = PathBuf::from(home).join(".cache/ms-playwright");
    let Ok(entries) = std::fs::read_dir(&cache) else {
        return None;
    };
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("chromium-"))
        .filter(|e| e.path().is_dir())
        .flat_map(|e| {
            [
                e.path().join("chrome-linux64/chrome"),
                e.path().join("chrome-linux/chrome"),
            ]
        })
        .filter(|p| p.is_file())
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

fn ensure_committed_match_source() -> Result<(), String> {
    let browser = match find_chromium() {
        Some(p) => p,
        None => return Ok(()),
    };
    let html = root().join("assets/artwork/banner.html");
    let url = format!(
        "file://{}",
        html.canonicalize().map_err(|e| e.to_string())?.display()
    );
    for theme in ["light", "dark"] {
        let png = std::env::temp_dir().join(format!("mandara-banner-check-{theme}.png"));
        render_png(&browser, &format!("{url}?theme={theme}"), &png)?;
        let fresh = image::open(&png).map_err(|e| e.to_string())?.to_rgba8();
        let committed_path = root().join(format!("assets/brand/mandara-banner-{theme}.webp"));
        let committed = image::open(&committed_path)
            .map_err(|e| e.to_string())?
            .to_rgba8();
        if fresh.dimensions() != committed.dimensions() {
            return Err(format!(
                "{theme}: re-export banners (size drift); run `cargo xtask banners`"
            ));
        }
        let fresh_webp = encode_webp(&fresh)?;
        let on_disk = std::fs::read(&committed_path).map_err(|e| e.to_string())?;
        if fresh_webp != on_disk {
            return Err(format!(
                "{theme}: banners are stale; run `cargo xtask banners` after editing banner.html"
            ));
        }
        let _ = std::fs::remove_file(png);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_webp_round_trip_matches_rgba() {
        let sample = image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 4]));
        let bytes = encode_rgba(sample.as_raw(), 4, 4, &[]).unwrap();
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [1, 2, 3, 4]);
    }
}
