//! `cargo xtask cards [NAME…]`: the website's sharing cards (1200×630 JPEG,
//! which every chat and social app can show), drawn by headless Chromium
//! from `assets/artwork/card.html` and the pages listed in `_config.yml`.

use std::path::{Component, Path};

use image::codecs::jpeg::JpegEncoder;
use serde_yaml_ng::Value;

use crate::banners::{Shot, file_url, find_chromium, percent_encode_segment, render_png, temp_work_dir};
use crate::root;

pub const SIZE: (u32, u32) = (1200, 630);
const QUALITY: u8 = 88;
/// Browsers drawing at the same time.
const AT_ONCE: usize = 6;

/// A page of the website and what its card shows.
pub struct Page {
    /// The Markdown file; `None` is the homepage.
    pub source: Option<String>,
    /// The card's file name, without its extension.
    pub card: String,
    pub title: String,
    pub description: String,
    /// A file in `docs/screenshots/`; without one the card shows the phoenix.
    pub picture: Option<String>,
}

/// Every page with a card, the homepage first.
pub fn pages(config: &Path) -> Result<Vec<Page>, String> {
    let text = std::fs::read_to_string(config).map_err(|e| format!("{}: {e}", config.display()))?;
    let config: Value = serde_yaml_ng::from_str(&text).map_err(|e| e.to_string())?;
    let text_of = |value: &Value, key: &str| value[key].as_str().map(str::to_string);
    let page = |source: Option<String>, card: String, value: &Value| {
        let missing = |key: &str| format!("_config.yml: {card} has no {key}");
        let picture = text_of(value, "picture");
        // Both become paths, in `assets/cards/` and `docs/screenshots/`.
        if let Some(name) = [Some(&card), picture.as_ref()].into_iter().flatten().find(|name| !is_file_name(name)) {
            return Err(format!("_config.yml: {name} is not a plain file name"));
        }
        Ok::<_, String>(Page {
            title: text_of(value, "title").ok_or_else(|| missing("title"))?,
            description: text_of(value, "description").ok_or_else(|| missing("description"))?,
            picture,
            source,
            card,
        })
    };
    let mut pages = vec![page(None, "home".into(), &config["home_card"])?];
    for entry in config["defaults"].as_sequence().ok_or("_config.yml: no defaults")? {
        let source = text_of(&entry["scope"], "path").ok_or("_config.yml: a scope without a path")?;
        if source.is_empty() {
            continue;
        }
        let card = text_of(&entry["values"]["image"], "path")
            .and_then(|path| Some(path.strip_prefix("/assets/cards/")?.strip_suffix(".jpg")?.to_string()))
            .ok_or_else(|| format!("_config.yml: {source} has no card"))?;
        pages.push(page(Some(source), card, &entry["values"])?);
    }
    Ok(pages)
}

fn is_file_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == name)
}

pub fn cards(args: &[String]) -> Result<(), String> {
    let browser = find_chromium().ok_or("no Chromium binary: set MANDARA_SITE_BROWSER or install Playwright's Chromium")?;
    let template = file_url(&root().join("assets/artwork/card.html"))?;
    let out = root().join("assets/cards");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let pages = pages(&root().join("_config.yml"))?;
    if let Some(unknown) = args.iter().find(|name| !pages.iter().any(|p| &p.card == *name)) {
        return Err(format!("no page has a card named {unknown}"));
    }
    let work = temp_work_dir("cards")?;
    let chosen: Vec<_> = pages.iter().filter(|p| args.is_empty() || args.contains(&p.card)).collect();
    for group in chosen.chunks(AT_ONCE) {
        std::thread::scope(|scope| {
            let drawn: Vec<_> = group.iter().map(|page| scope.spawn(|| draw(page, &browser, &template, &work, &out))).collect();
            drawn.into_iter().try_for_each(|card| card.join().map_err(|_| "a card's thread stopped".to_string())?)
        })?;
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}

fn draw(page: &Page, browser: &Path, template: &str, work: &Path, out: &Path) -> Result<(), String> {
    let mut url = format!("{template}?title={}&description={}", percent_encode_segment(&page.title), percent_encode_segment(&page.description));
    if let Some(picture) = &page.picture {
        url.push_str(&format!("&picture={}", percent_encode_segment(picture)));
    }
    let png = work.join(format!("{}.png", page.card));
    render_png(browser, &url, &png, Shot { width: SIZE.0, height: SIZE.1, scale: 1 })?;
    let picture = image::open(&png).map_err(|e| e.to_string())?.to_rgb8();
    if picture.dimensions() != SIZE {
        return Err(format!("{}: expected {SIZE:?}, got {:?}", page.card, picture.dimensions()));
    }
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, QUALITY).encode_image(&picture).map_err(|e| e.to_string())?;
    let path = out.join(format!("{}.jpg", page.card));
    std::fs::write(&path, &jpeg).map_err(|e| e.to_string())?;
    println!("{}: {} ({} KiB)", page.source.as_deref().unwrap_or("index.html"), path.display(), jpeg.len() / 1024);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_card_stays_in_its_folder() {
        assert!(super::is_file_name("hero.webp"));
        for name in ["", ".", "..", "../hero.webp", "/etc/hero.webp", "a/hero.webp", "hero.webp/"] {
            assert!(!super::is_file_name(name), "{name}");
        }
    }
}
