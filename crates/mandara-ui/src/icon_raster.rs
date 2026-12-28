//! Colour app icons decoded at the size they are drawn.
//!
//! `img(path)` decodes through GPUI's resource loader at the file's own
//! size: an SVG app icon renders at twice its intrinsic size (a 512 px
//! canvas becomes a 1024² BGRA bitmap, 4 MiB) and a PNG at whatever the
//! theme ships. The dock's Applications grid showed ~100 of them at 44 px
//! and held ~90 MiB. [`icon`] renders through [`SizedIcon`], an asset keyed
//! by path *and* device-pixel size, so each icon costs its drawn size
//! (66² × 4 B ≈ 17 KiB at 44 px × 1.5); [`forget`] drops one again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{App, Asset, ImageCacheError, ImageSource, RenderImage, Window};

/// Device pixels are rounded up to a multiple of this, so a size that
/// springs a little (magnification, hover) reuses one bitmap.
const SIZE_STEP_PX: u32 = 8;
/// Largest bitmap edge decoded for an icon.
const MAX_EDGE_PX: u32 = 512;

/// A colour icon file at a device-pixel edge.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct IconKey {
    pub path: Arc<Path>,
    pub edge: u32,
}

/// [`Asset`] that decodes [`IconKey`]s off the UI thread.
pub enum SizedIcon {}

impl Asset for SizedIcon {
    type Source = IconKey;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    /// Moves file reads and SVG rasterization to a background task that owns
    /// the decode key independently of the element that requested it.
    fn load(source: Self::Source, cx: &mut App) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        cx.background_executor().spawn(async move { decode(&source.path, source.edge) })
    }
}

/// The device-pixel edge an icon of `size` logical px is decoded at.
pub fn edge_for(size: f32, scale: f32) -> u32 {
    let px = (size.max(1.0) * scale.max(0.5)).ceil() as u32;
    px.div_ceil(SIZE_STEP_PX).saturating_mul(SIZE_STEP_PX).clamp(SIZE_STEP_PX, MAX_EDGE_PX)
}

thread_local! {
    /// The edge each icon file was last drawn at, so a size change keeps
    /// drawing that bitmap while the new one decodes instead of blanking
    /// for a frame or two (one small entry per icon file).
    static LAST_EDGE: RefCell<HashMap<Arc<Path>, u32>> = RefCell::new(HashMap::new());
}

/// An image source that draws `path` decoded for `size` logical px.
/// Its previous device-size bitmap may be shown while a replacement loads;
/// callers that own a temporary icon set must evict its cached edges separately.
pub fn source(path: &Path, size: f32) -> ImageSource {
    let path: Arc<Path> = Arc::from(path);
    ImageSource::Custom(Arc::new(move |window: &mut Window, cx: &mut App| {
        let edge = edge_for(size, window.scale_factor());
        match window.use_asset::<SizedIcon>(&IconKey { path: path.clone(), edge }, cx) {
            Some(ready) => {
                if ready.is_ok() {
                    LAST_EDGE.with_borrow_mut(|last| last.insert(path.clone(), edge));
                }
                Some(ready)
            }
            None => {
                let previous = LAST_EDGE.with_borrow(|last| last.get(&path).copied()).filter(|e| *e != edge)?;
                window.get_asset::<SizedIcon>(&IconKey { path: path.clone(), edge: previous }, cx)
            }
        }
    }))
}

/// Drops `path`'s decoded bitmap for `size` (and its atlas texture in
/// `window`); it is decoded again when next drawn.
pub fn forget(path: &Path, size: f32, window: &mut Window, cx: &mut App) {
    let key = IconKey { path: Arc::from(path), edge: edge_for(size, window.scale_factor()) };
    if let Some(Ok(image)) = window.get_asset::<SizedIcon>(&key, cx) {
        cx.drop_image(image, Some(window));
    }
    cx.remove_asset::<SizedIcon>(&key);
}

/// [`forget`] for the bitmap decoded at device-pixel `edge` ([`edge_for`]).
pub fn forget_edge(path: &Path, edge: u32, window: &mut Window, cx: &mut App) {
    let key = IconKey { path: Arc::from(path), edge };
    if let Some(Ok(image)) = window.get_asset::<SizedIcon>(&key, cx) {
        cx.drop_image(image, Some(window));
    }
    cx.remove_asset::<SizedIcon>(&key);
}

/// [`forget_edge`] without a window: the bitmap and its texture in every
/// window that is not being updated right now. Never starts a decode.
pub fn forget_cached_edge(path: &Path, edge: u32, cx: &mut App) {
    let key = IconKey { path: Arc::from(path), edge };
    if let Some(Ok(image)) = cx.loaded_asset::<SizedIcon>(&key) {
        cx.drop_image(image, None);
    }
    cx.remove_asset::<SizedIcon>(&key);
}

/// Drops the bitmaps of every icon drawn so far, at any size: the files
/// changed on disk. Never starts a decode.
pub fn forget_all(cx: &mut App) {
    DRAWS.take();
    for path in LAST_EDGE.take().into_keys() {
        for edge in (SIZE_STEP_PX..=MAX_EDGE_PX).step_by(SIZE_STEP_PX as usize) {
            forget_cached_edge(&path, edge, cx);
        }
    }
}

/// [`forget`] without a window (the window and its atlas are gone): drops
/// the decoded bitmap drawn at `size` on a `scale` output.
pub fn forget_cached(path: &Path, size: f32, scale: f32, cx: &mut App) {
    forget_cached_edge(path, edge_for(size, scale), cx);
}

/// Borrows embedded artwork or owns file bytes for this decode, then returns
/// one owned BGRA frame. Raster sources still decode before shrinking; only
/// the returned bitmap is bounded by `edge`, not peak decoder memory.
fn decode(path: &Path, edge: u32) -> Result<Arc<RenderImage>, ImageCacheError> {
    let bytes = match crate::launcher_art::asset(path) {
        Some(bytes) => std::borrow::Cow::Borrowed(bytes),
        None => std::borrow::Cow::Owned(read_file(path)?),
    };
    let is_svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
    let rgba = if is_svg { render_svg(&bytes, edge)? } else { scale_raster(&bytes, edge)? };
    Ok(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(to_bgra(rgba))])))
}

/// The largest icon file read. Scalable icons are kilobytes; the biggest
/// raster ones a few megabytes.
const MAX_FILE_BYTES: u64 = 32 << 20;

/// Reads an icon file (the programs that name it can name anything).
fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    mandara_theme::file::read_regular(path, MAX_FILE_BYTES)
}

/// How a gzip stream starts (a compressed SVG, `.svgz`).
const GZIP_MAGIC: &[u8] = &[0x1f, 0x8b];

/// Parses an SVG from another program. It never loads another file (by
/// default usvg reads any path an `<image>` names, whole; `data:` images
/// still draw), and a compressed one holds at most [`MAX_FILE_BYTES`] (usvg
/// unpacks any amount).
pub(crate) fn svg_tree(bytes: &[u8]) -> Result<resvg::usvg::Tree, resvg::usvg::Error> {
    use resvg::usvg::{Error, ImageHrefResolver, Options, Tree};
    let embedded = ImageHrefResolver::default_data_resolver();
    let options = Options {
        resources_dir: None,
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(move |mime, data, options| if data.starts_with(GZIP_MAGIC) { None } else { embedded(mime, data, options) }),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let text = if bytes.starts_with(GZIP_MAGIC) { std::borrow::Cow::Owned(unzip(bytes).ok_or(Error::MalformedGZip)?) } else { std::borrow::Cow::Borrowed(bytes) };
    Tree::from_str(std::str::from_utf8(&text).map_err(|_| Error::NotAnUtf8Str)?, &options)
}

/// A gzip stream of at most [`MAX_FILE_BYTES`], unpacked.
fn unzip(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes).take(MAX_FILE_BYTES + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX_FILE_BYTES).then_some(out)
}

/// The SVG fitted into an `edge`² canvas (aspect kept, centred).
fn render_svg(bytes: &[u8], edge: u32) -> Result<image::RgbaImage, ImageCacheError> {
    let tree = svg_tree(bytes).map_err(|e| ImageCacheError::Asset(e.to_string().into()))?;
    let size = tree.size();
    let k = edge as f32 / size.width().max(size.height()).max(1.0);
    let (w, h) = (((size.width() * k).round() as u32).max(1), ((size.height() * k).round() as u32).max(1));
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or_else(|| ImageCacheError::Asset("bad icon size".into()))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    // tiny-skia is premultiplied; RenderImage wants straight alpha.
    let mut data = pm.take();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(w, h, data).ok_or_else(|| ImageCacheError::Asset("bad icon buffer".into()))
}

/// A raster icon, shrunk to fit `edge` when larger (never enlarged: GPUI
/// scales it up on the GPU).
fn scale_raster(bytes: &[u8], edge: u32) -> Result<image::RgbaImage, ImageCacheError> {
    let img = image::load_from_memory(bytes).map_err(|e| ImageCacheError::Image(Arc::new(e)))?;
    if img.width().max(img.height()) <= edge {
        return Ok(img.into_rgba8());
    }
    Ok(img.resize(edge, edge, image::imageops::FilterType::Triangle).into_rgba8())
}

fn to_bgra(mut rgba: image::RgbaImage) -> image::RgbaImage {
    for px in rgba.pixels_mut() {
        px.0.swap(0, 2);
    }
    rgba
}

thread_local! {
    /// [`svg_draws`] per file, checked once: app icons are resolved again
    /// after every config change.
    static DRAWS: RefCell<HashMap<std::path::PathBuf, bool>> = RefCell::new(HashMap::new());
}

/// Whether the SVG at `path` draws anything: it reads and parses and has at
/// least one shape. A symbolic app icon that doesn't is skipped for the
/// colour one (an empty one left a blank in the bar). Checked once per file.
pub fn svg_draws(path: &Path) -> bool {
    if let Some(hit) = DRAWS.with_borrow(|d| d.get(path).copied()) {
        return hit;
    }
    let draws = read_file(path).ok().and_then(|bytes| svg_tree(&bytes).ok()).is_some_and(|tree| tree.root().has_children());
    DRAWS.with_borrow_mut(|d| d.insert(path.to_path_buf(), draws));
    draws
}

/// `path` decoded for `size` logical px when [`handles`] it, else the file
/// as GPUI loads it: an app or tray icon is never kept at its file's size
/// (a scalable icon at twice its canvas, a 256 px PNG for an 18 px slot).
pub fn sized(path: &Path, size: f32) -> ImageSource {
    if handles(path) { source(path, size) } else { ImageSource::from(path.to_path_buf()) }
}

/// Whether a path is drawn through [`source`] (everything `img` handles
/// as a still image: SVG, PNG, JPEG, WebP).
pub fn handles(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "svg" | "svgz" | "png" | "jpg" | "jpeg" | "webp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_and_tray_icons_are_decoded_at_the_size_drawn() {
        for file in ["/usr/share/icons/hicolor/scalable/apps/a.svg", "/i/b.PNG", "/i/c.webp"] {
            assert!(matches!(sized(Path::new(file), 18.0), ImageSource::Custom(_)), "{file}");
        }
        // Formats the sized decoder doesn't read still load as files.
        assert!(matches!(sized(Path::new("/i/d.xpm"), 18.0), ImageSource::Resource(_)));
    }

    #[test]
    fn empty_or_broken_svgs_draw_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            p
        };
        let shape = write("a.svg", r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path d="M1 1h14v14H1z"/></svg>"#);
        let empty = write("b.svg", r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"></svg>"#);
        let broken = write("c.svg", "not an svg");
        assert!(svg_draws(&shape));
        assert!(!svg_draws(&empty));
        assert!(!svg_draws(&broken));
        assert!(!svg_draws(&dir.path().join("missing.svg")));
    }

    /// An icon another program chose can't make the shell read other files:
    /// neither through an `<image>` in an SVG (here and in GPUI's own
    /// renderer) nor by being something other than a file.
    #[test]
    fn icons_never_read_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("other.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255])).save(&png).unwrap();
        let svg = |href: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="{href}" width="16" height="16"/></svg>"#);
        let data = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16'%3E%3Crect width='16' height='16'/%3E%3C/svg%3E";
        let gpui = gpui::SvgRenderer::new(Arc::new(()));
        for (href, drawn) in [(png.to_str().unwrap(), false), (data, true)] {
            let body = svg(href);
            let ours = render_svg(body.as_bytes(), 16).unwrap();
            assert_eq!(ours.pixels().any(|p| p[3] > 0), drawn, "icon decoder: {href}");
            let image = gpui.render_single_frame(body.as_bytes(), 1.0).unwrap();
            assert_eq!(image.as_bytes(0).unwrap().iter().any(|b| *b > 0), drawn, "GPUI: {href}");
        }
        let device = dir.path().join("zero.svg");
        std::os::unix::fs::symlink("/dev/zero", &device).unwrap();
        assert!(decode(&device, 16).is_err() && !svg_draws(&device));
    }

    /// A small compressed SVG can't unpack to more than an icon file may hold,
    /// on its own or inside another SVG; an ordinary one still draws.
    #[test]
    fn compressed_svgs_stay_bounded() {
        use std::io::Write as _;
        let zipped = |padding: u64| {
            let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            out.write_all(br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16"/>"#).unwrap();
            std::io::copy(&mut std::io::Read::take(std::io::repeat(b' '), padding), &mut out).unwrap();
            out.write_all(b"</svg>").unwrap();
            out.finish().unwrap()
        };
        let (small, large) = (zipped(16), zipped(MAX_FILE_BYTES));
        assert!((large.len() as u64) < MAX_FILE_BYTES / 10);
        let gpui = gpui::SvgRenderer::new(Arc::new(()));
        assert!(render_svg(&small, 16).is_ok() && gpui.render_single_frame(&small, 1.0).is_ok());
        assert!(render_svg(&large, 16).is_err() && gpui.render_single_frame(&large, 1.0).is_err());
        // usvg reads `data:` text percent-encoded.
        let href: String = small.iter().map(|b| format!("%{b:02x}")).collect();
        let outer = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="data:image/svg+xml,{href}" width="16" height="16"/></svg>"#);
        assert!(render_svg(outer.as_bytes(), 16).unwrap().pixels().all(|p| p[3] == 0));
        assert!(gpui.render_single_frame(outer.as_bytes(), 1.0).unwrap().as_bytes(0).unwrap().iter().all(|b| *b == 0));
    }

    #[test]
    fn edges_round_up_and_stay_bounded() {
        assert_eq!(edge_for(44.0, 1.5), 72);
        assert_eq!(edge_for(44.0, 1.0), 48);
        assert_eq!(edge_for(0.0, 1.0), SIZE_STEP_PX);
        assert_eq!(edge_for(4000.0, 2.0), MAX_EDGE_PX);
    }

    #[test]
    fn bundled_launcher_art_is_coloured_and_sized_without_a_file() {
        for path in crate::launcher_art::ICONS.iter().map(|icon| icon.path).chain([crate::launcher_art::PHOENIX_PATH]).chain(crate::launcher_art::PARTNER_APPS.iter().map(|app| app.path)) {
            for edge in [24, 40, 64] {
                let image = decode(Path::new(path), edge).unwrap();
                assert!(image.size(0).width.0 <= edge as i32 && image.size(0).height.0 <= edge as i32, "{path}");
                let bytes = image.as_bytes(0).unwrap();
                assert!(bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0), "{path} is blank");
                assert!(bytes.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0 && pixel[0] != pixel[2]), "{path} lost its colours");
            }
        }
    }

    #[test]
    fn svg_and_png_decode_at_the_drawn_size() {
        let dir = std::env::temp_dir().join(format!("mandara-icon-raster-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let svg = dir.join("big.svg");
        std::fs::write(&svg, r##"<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="512"><rect width="1024" height="512" fill="#ff0000"/></svg>"##).unwrap();
        let img = decode(&svg, 72).unwrap();
        assert_eq!((img.size(0).width.0, img.size(0).height.0), (72, 36), "fitted, aspect kept");
        // BGRA: red lands in the third byte.
        let first = &img.as_bytes(0).unwrap()[..4];
        assert_eq!((first[2], first[0], first[3]), (255, 0, 255));
        let png = dir.join("big.png");
        image::RgbaImage::from_pixel(256, 256, image::Rgba([0, 0, 255, 255])).save(&png).unwrap();
        assert_eq!(decode(&png, 48).unwrap().size(0).width.0, 48);
        let small = dir.join("small.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255])).save(&small).unwrap();
        assert_eq!(decode(&small, 48).unwrap().size(0).width.0, 16, "never enlarged");
        assert!(handles(&svg) && handles(&png) && !handles(&dir.join("x.xpm")));
        let _ = std::fs::remove_dir_all(dir);
    }
}
