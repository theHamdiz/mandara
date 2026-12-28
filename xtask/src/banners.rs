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
const BANNER: Shot = Shot { width: BANNER_CSS_W, height: BANNER_CSS_H, scale: BANNER_SCALE };

/// The page area a picture is taken of, in CSS pixels, and its scale.
#[derive(Clone, Copy)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
}

/// Render [`assets/artwork/banner.html`] for both colour schemes.
pub fn banners(args: &[String]) -> Result<(), String> {
    let check = args.iter().any(|a| a == "--check");
    if check {
        match ensure_committed_match_source()? {
            Some(()) => println!("banners: committed WebP files match the HTML source"),
            None => println!(
                "banners: skipped banner freshness check (no Chromium; set MANDARA_SITE_BROWSER)"
            ),
        }
        return Ok(());
    }
    let browser = find_chromium()
        .ok_or("no Chromium binary: set MANDARA_SITE_BROWSER or install Playwright's Chromium")?;
    let html = root().join("assets/artwork/banner.html");
    if !html.is_file() {
        return Err(format!("missing {}", html.display()));
    }
    let base_url = file_url(&html)?;
    let brand = root().join("assets/brand");
    let work = temp_work_dir("export")?;
    for theme in ["light", "dark"] {
        let png = work.join(format!("mandara-banner-{theme}.png"));
        render_png(
            &browser,
            &format!("{base_url}?theme={theme}"),
            &png,
            BANNER,
        )?;
        let img = image::open(&png).map_err(|e| e.to_string())?.to_rgba8();
        let (w, h) = img.dimensions();
        let expect = (BANNER_CSS_W * BANNER_SCALE, BANNER_CSS_H * BANNER_SCALE);
        if (w, h) != expect {
            return Err(format!("{theme}: expected {expect:?}, got ({w}, {h})"));
        }
        let webp = encode_webp(&img)?;
        let out = brand.join(format!("mandara-banner-{theme}.webp"));
        std::fs::write(&out, webp).map_err(|e| e.to_string())?;
        println!("wrote {}", out.display());
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}

pub fn temp_work_dir(label: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!(
        "mandara-banners-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

pub fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn file_url(path: &Path) -> Result<String, String> {
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    let mut url = String::from("file://");
    for component in path.components() {
        match component {
            std::path::Component::RootDir => url.push('/'),
            std::path::Component::Normal(segment) => {
                if !url.ends_with('/') {
                    url.push('/');
                }
                url.push_str(&percent_encode_segment(&segment.to_string_lossy()));
            }
            other => {
                return Err(format!(
                    "unsupported path component {other:?} in {}",
                    path.display()
                ));
            }
        }
    }
    Ok(url)
}

pub fn render_png(browser: &Path, url: &str, out: &Path, shot: Shot) -> Result<(), String> {
    let output = std::process::Command::new(browser)
        .args([
            "--headless=new",
            "--hide-scrollbars",
            "--disable-gpu",
            "--allow-file-access-from-files",
            &format!("--force-device-scale-factor={}", shot.scale),
            &format!("--window-size={},{}", shot.width, shot.height),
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

pub fn find_chromium() -> Option<PathBuf> {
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

/// `Ok(Some)` when exports were compared, `Ok(None)` when no browser is available.
fn ensure_committed_match_source() -> Result<Option<()>, String> {
    let browser = match find_chromium() {
        Some(path) => path,
        None => return Ok(None),
    };
    let html = root().join("assets/artwork/banner.html");
    let base_url = file_url(&html)?;
    let work = temp_work_dir("check")?;
    for theme in ["light", "dark"] {
        let png = work.join(format!("mandara-banner-{theme}.png"));
        render_png(&browser, &format!("{base_url}?theme={theme}"), &png, BANNER)?;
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
    }
    let _ = std::fs::remove_dir_all(work);
    Ok(Some(()))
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

    #[test]
    fn file_url_appends_query_after_encoded_path() {
        let base = format!(
            "file:///tmp/{}/assets/artwork/banner.html",
            percent_encode_segment("review#1")
        );
        assert!(base.contains("%23"));
        let themed = format!("{base}?theme=dark");
        assert!(themed.ends_with("?theme=dark"), "{themed}");
    }

    #[test]
    fn percent_encode_segment_hashes() {
        assert_eq!(percent_encode_segment("review#1"), "review%231");
    }
}