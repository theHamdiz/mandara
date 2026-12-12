//! Full-color artwork for built-in plugins (Studio tiles and detail modals):
//! a 128 px and a 256 px icon and a 960×540 cover per plugin, embedded in
//! the binary. `cargo xtask art` builds them from `assets/plugins/<id>/`
//! into `assets/plugin-art/` (committed: they are build inputs) together
//! with the table below.
//!
//! The bytes are embedded compressed (icons as lossless WebP, covers as
//! JPEG, or lossless WebP when transparent); each image is wrapped in
//! one shared `Arc<Image>` on first use, so GPUI decodes it once and its
//! image cache keeps serving the same texture.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Image, ImageFormat, RenderImage};

/// (id, 1× icon, 2× icon, cover, cover format), generated.
type Entry = (
    &'static str,
    &'static [u8],
    &'static [u8],
    &'static [u8],
    ImageFormat,
);
const ART: &[Entry] = include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/assets/plugin-art/index.rs"
));

/// Side of the 1× icon in pixels; the 2× icon is twice that.
pub const ICON_PX: f32 = 128.0;

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum Variant {
    Icon,
    Icon2x,
    Cover,
}

thread_local! {
    static CACHE: RefCell<HashMap<(&'static str, Variant), Arc<Image>>> = RefCell::new(HashMap::new());
}

fn entry(id: &str) -> Option<&'static Entry> {
    ART.iter().find(|e| e.0 == id)
}

fn cached(id: &str, variant: Variant) -> Option<Arc<Image>> {
    let e = entry(id)?;
    let key = (e.0, variant);
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(hit);
    }
    let (bytes, format) = match variant {
        Variant::Icon => (e.1, ImageFormat::Webp),
        Variant::Icon2x => (e.2, ImageFormat::Webp),
        Variant::Cover => (e.3, e.4),
    };
    let image = Arc::new(Image::from_bytes(format, bytes.to_vec()));
    CACHE.with(|c| c.borrow_mut().insert(key, image.clone()));
    Some(image)
}

/// The Mandara app icon (256 px): Studio's About page and the launcher
/// button's default icon.
const BRAND_ICON: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/brand/mandara-256.png"
));

thread_local! {
    static BRAND: Arc<Image> = Arc::new(Image::from_bytes(ImageFormat::Png, BRAND_ICON.to_vec()));
}

/// The Mandara app icon, decoded once and shared.
pub fn brand_icon() -> Arc<Image> {
    BRAND.with(Arc::clone)
}

/// A built-in plugin's icon for drawing at `scale` device pixels per 1×
/// icon pixel (`side × window scale ÷ ICON_PX`): above 1 the 256 px
/// variant keeps it sharp.
pub fn icon(id: &str, scale: f32) -> Option<Arc<Image>> {
    cached(
        id,
        if scale > 1.0 {
            Variant::Icon2x
        } else {
            Variant::Icon
        },
    )
}

/// A built-in plugin's 16:9 cover.
pub fn cover(id: &str) -> Option<Arc<Image>> {
    cached(id, Variant::Cover)
}

/// Whether built-in `id` has embedded artwork (icon and cover).
pub fn has_art(id: &str) -> bool {
    entry(id).is_some()
}

/// Bytes per decoded RGBA / BGRA pixel.
const BGRA_CHANNELS: usize = 4;

/// Releases the art handed out so far: each icon and cover decode and its
/// texture (see `gpui::ImageSource::evict`) and the embedded bytes' copies.
/// The next draw decodes again. Studio calls it, from `App::defer`, when it
/// leaves the pages that show plugin art.
pub fn release(cx: &mut gpui::App) {
    for image in take_handed_out() {
        gpui::ImageSource::Image(image).evict(cx);
    }
}

/// Empties the cache of handed-out art (capacity included).
fn take_handed_out() -> impl Iterator<Item = Arc<Image>> {
    CACHE
        .with(|c| std::mem::take(&mut *c.borrow_mut()))
        .into_values()
}

/// Releases the brand icon's decode and texture (its 256 px source stays).
pub fn release_brand(cx: &mut gpui::App) {
    gpui::ImageSource::Image(brand_icon()).evict(cx);
}

/// Built-in `id`'s cover cropped to fill `w × h` pixels, ready to draw
/// (BGRA): decoded at the size it is shown, never upscaled past the
/// source (a larger box keeps the aspect at the source's resolution).
/// Blocking: call it off the UI thread.
pub fn cover_thumb(id: &str, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let picture = image::load_from_memory(entry(id)?.3).ok()?;
    Some(fill(picture, w, h))
}

/// [`cover_thumb`] for an image file (a third-party plugin's `cover.png`).
pub fn file_thumb(path: &std::path::Path, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let picture = image::open(path).ok()?;
    Some(fill(picture, w, h))
}

/// [`cover_thumb`] for downloaded bytes (PNG, JPEG, WebP or SVG).
/// Blocking: call it off the UI thread. The source is dropped once the
/// drawn-size crop exists.
pub fn bytes_thumb(bytes: &[u8], w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let picture = if looks_like_svg(bytes) {
        svg_picture(bytes, w.max(h).max(1))?
    } else {
        decode_raster(bytes)?
    };
    Some(fill(picture, w, h))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(0);
    let head = &bytes[start..bytes.len().min(start + 256)];
    head.starts_with(b"<svg") || head.starts_with(b"<?xml") || head.windows(4).any(|w| w == b"<svg")
}

/// Largest edge accepted from a downloaded picture, in pixels.
const MAX_DECODE_EDGE_PX: u32 = 8192;
/// Largest decode allocation accepted from a downloaded picture.
const MAX_DECODE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;

fn decode_raster(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE_PX);
    limits.max_image_height = Some(MAX_DECODE_EDGE_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);
    reader.decode().ok()
}

/// Gzip member header. Embedded SVGZ would expand without a size bound.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Keeps embedded raster and plain SVG data, and refuses SVGZ and oversized payloads.
fn embedded_image(
    mime: &str,
    data: std::sync::Arc<Vec<u8>>,
    opts: &resvg::usvg::Options,
) -> Option<resvg::usvg::ImageKind> {
    if data.starts_with(&GZIP_MAGIC) || data.len() as u64 > MAX_DECODE_ALLOC_BYTES {
        return None;
    }
    (resvg::usvg::ImageHrefResolver::default_data_resolver())(mime, data, opts)
}

fn svg_picture(bytes: &[u8], edge: u32) -> Option<image::DynamicImage> {
    if bytes.starts_with(&GZIP_MAGIC) {
        return None;
    }
    let options = resvg::usvg::Options {
        image_href_resolver: resvg::usvg::ImageHrefResolver {
            resolve_data: Box::new(embedded_image),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &options).ok()?;
    let size = tree.size();
    let k = edge as f32 / size.width().max(size.height()).max(1.0);
    let width = ((size.width() * k).round() as u32).max(1);
    let height = ((size.height() * k).round() as u32).max(1);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(k, k),
        &mut pixmap.as_mut(),
    );
    let mut data = pixmap.take();
    for px in data.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(width, height, data).map(image::DynamicImage::ImageRgba8)
}

fn fill(picture: image::DynamicImage, w: u32, h: u32) -> Arc<RenderImage> {
    let (w, h) = (w.max(1), h.max(1));
    // Never upscale: shrink the box until it fits inside the source.
    let k = (picture.width() as f32 / w as f32)
        .min(picture.height() as f32 / h as f32)
        .min(1.0);
    let (w, h) = (
        ((w as f32 * k).round() as u32).max(1),
        ((h as f32 * k).round() as u32).max(1),
    );
    // Cropped and shrunk in place: no float copy of the whole cover.
    let mut rgba = crate::wallpaper::cover(&picture, w, h).into_rgba8();
    drop(picture);
    for px in rgba.as_chunks_mut::<BGRA_CHANNELS>().0 {
        px.swap(0, 2);
    }
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
        rgba
    )]))
}

/// The 1× icon (kept for existing callers).
pub fn plugin_art(id: &str) -> Option<Arc<Image>> {
    icon(id, 1.0)
}

/// Every plugin with embedded art.
pub fn ids() -> impl Iterator<Item = &'static str> {
    ART.iter().map(|e| e.0)
}

/// Total embedded bytes (diagnostics, tests).
pub fn embedded_bytes() -> usize {
    ART.iter().map(|e| e.1.len() + e.2.len() + e.3.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same ceiling `cargo xtask art` enforces.
    const BUDGET_BYTES: usize = include!("../../../assets/artwork/embedded-budget.rs");

    fn dimensions(bytes: &[u8]) -> (u32, u32) {
        image::load_from_memory(bytes)
            .map(|i| (i.width(), i.height()))
            .unwrap()
    }

    #[test]
    fn every_entry_decodes_at_its_size() {
        assert!(
            ART.len() >= 24,
            "built-in art missing — run `cargo xtask art`"
        );
        for (id, small, large, cover, format) in ART {
            assert_eq!(dimensions(small), (128, 128), "{id}");
            assert_eq!(dimensions(large), (256, 256), "{id}");
            assert_eq!(dimensions(cover), (960, 540), "{id}");
            let guessed = image::guess_format(cover).unwrap();
            assert_eq!(
                *format == ImageFormat::Jpeg,
                guessed == image::ImageFormat::Jpeg,
                "{id}"
            );
        }
    }

    #[test]
    fn art_is_cached_and_within_budget() {
        assert!(
            embedded_bytes() < BUDGET_BYTES,
            "{} bytes",
            embedded_bytes()
        );
        let a = cover("weather").unwrap();
        let b = cover("weather").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!Arc::ptr_eq(
            &icon("weather", 1.0).unwrap(),
            &icon("weather", 2.0).unwrap()
        ));
        assert!(icon("no-such-plugin", 1.0).is_none());
    }

    /// Releasing hands every cached image over (for eviction) and frees the
    /// table; the next use wraps the bytes afresh, with the same GPUI id.
    #[test]
    fn released_art_is_handed_over_and_rebuilt_on_use() {
        let before = icon("weather", 1.0).unwrap();
        let _ = cover("weather").unwrap();
        let taken: Vec<_> = take_handed_out().collect();
        assert!(taken.len() >= 2 && taken.iter().any(|i| Arc::ptr_eq(i, &before)));
        assert!(CACHE.with(|c| c.borrow().is_empty() && c.borrow().capacity() == 0));
        let after = icon("weather", 1.0).unwrap();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(before.id(), after.id(), "same bytes, same decode key");
    }

    #[test]
    fn thumbs_fill_the_box_without_upscaling() {
        let small = cover_thumb("weather", 320, 180).unwrap();
        assert_eq!((small.size(0).width.0, small.size(0).height.0), (320, 180));
        // A wide hero crop keeps its aspect at the source's resolution.
        let wide = cover_thumb("weather", 3000, 1000).unwrap();
        assert_eq!((wide.size(0).width.0, wide.size(0).height.0), (960, 320));
        assert!(cover_thumb("no-such-plugin", 10, 10).is_none());
    }

    fn has_red(image: &RenderImage) -> bool {
        image.as_bytes(0).is_some_and(|px| {
            px.as_chunks::<4>().0.iter()
                .any(|p| p[2] > 200 && p[1] < 40 && p[0] < 40 && p[3] > 200)
        })
    }

    #[test]
    fn embedded_svg_paints_and_embedded_svgz_is_refused() {
        let plain = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="8" height="8"><rect width="8" height="8" fill="#00ff00"/><image width="8" height="8" href="data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI4IiBoZWlnaHQ9IjgiPjxyZWN0IHdpZHRoPSI4IiBoZWlnaHQ9IjgiIGZpbGw9IiNmZjAwMDAiLz48L3N2Zz4="/></svg>"##;
        let painted = bytes_thumb(plain, 8, 8).expect("plain embedded SVG");
        assert!(has_red(&painted), "plain embedded SVG should paint");

        let packed = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#00ff00"/><image width="8" height="8" href="data:image/svg+xml;base64,H4sIAAAAAAAC/22MywqAIBAAf0W2u7vUJUL9mcoH2ANd2j4/vXcbmGFMfYJ6j3xWC5H5XhBFRMukrxJwJCJsBShJG0cLM6i4pxC5ozNlX/lXKZ9ytjB43w4E6EzfuA+sGni5bgAAAA=="/></svg>"##;
        let refused = bytes_thumb(packed, 8, 8).expect("outer SVG still draws");
        assert!(
            !has_red(&refused),
            "embedded SVGZ must not expand into the thumbnail"
        );

        let gzip = [
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff,
        ];
        assert!(svg_picture(&gzip, 8).is_none());
    }
}
