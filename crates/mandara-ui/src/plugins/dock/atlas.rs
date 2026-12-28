//! Disk-backed dock icon atlas: decode → optional squircle bake → cache under
//! `~/.cache/mandara/dock-icons/`, then hand a bounded RGBA tile to GPUI and
//! drop the CPU buffer.
//!
//! Cap is 128×128 RGBA8 (64 KiB). Content is hashed with `sha2` (workspace).
//! Bakes never run on the UI thread: [`peek_or_queue`] only returns a ready
//! tile, and schedules a background bake on miss.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use sha2::{Digest, Sha256};

/// Largest dock atlas edge, device pixels.
pub const ATLAS_EDGE: u32 = 128;
/// Cap for source icon files (same order as stack image previews).
pub const ICON_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Optical inset of irregular icons inside a baked squircle (share of edge).
const INSET_FRAC: f32 = 0.10;
/// Superellipse exponent for continuous-curvature squircles.
const SQUIRCLE_N: f32 = 4.5;
/// Soft mask edge width in normalised units (~1 px at 128).
const MASK_AA: f32 = 0.04;
/// Corner alpha samples used to detect an already-squircle silhouette.
const CORNER_PROBE: u32 = 3;
/// Mean corner alpha below which a body's corners count as rounded: clear,
/// or only under the soft shadow a theme draws around its tiles.
const CORNER_ALPHA: f32 = 96.0;
/// Alpha above which a pixel is the icon itself and not its shadow.
const SOLID_ALPHA: u8 = 128;
/// Smallest share of the canvas, each way, a ready-made tile's body covers
/// (icon themes keep a margin for the shadow).
const TILE_BODY: f32 = 0.7;
/// Largest difference between a ready-made tile's sides, share of the longer.
const TILE_SKEW: f32 = 0.1;
/// Version of the tiles in the disk cache: raised when a bake draws
/// differently, so older tiles are not used again.
const BAKE_VERSION: u8 = 2;
/// Fill ratio above which an opaque rounded square is left alone.
const FULL_BLEED_FILL: f32 = 0.82;

/// Width of the soft outline of [`Shape::Edged`], share of the edge.
const OUTLINE_FRAC: f32 = 0.016;
/// Strength of that outline.
const OUTLINE_ALPHA: f32 = 0.25;

/// What a bake does with an icon.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Shape {
    /// Irregular icons are set in the shared squircle; tiles stay as drawn.
    Squircle,
    /// As drawn, with a soft dark outline, for a pale icon on a light dock.
    Edged,
}

/// Cache key: `Arc<Path>` so UI lookups clone the pointer, not a `PathBuf`.
type CacheKey = (Arc<Path>, u32, Shape);

/// Ready atlas paths (or remembered misses). Shared with bake threads.
static RESOLVED: LazyLock<Mutex<HashMap<CacheKey, Option<Arc<Path>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// Bakes already scheduled for this process.
static PENDING: LazyLock<Mutex<HashSet<CacheKey>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
/// Idle docks subscribe so a finished bake can wake them without a poll.
static WAKERS: LazyLock<Mutex<Vec<async_channel::Sender<()>>>> = LazyLock::new(|| Mutex::new(Vec::new()));
/// Optional cache root (tests); production uses the XDG cache.
static CACHE_ROOT: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));

/// Bumped when a background bake finishes so the dock can redraw.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Current bake generation (dock compares against its last seen value).
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Stream of bake completions — idle docks await this then `cx.notify()`.
pub fn subscribe() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::unbounded();
    if let Ok(mut w) = WAKERS.lock() {
        w.push(tx);
    }
    rx
}

fn announce() {
    if let Ok(mut w) = WAKERS.lock() {
        w.retain(|tx| tx.try_send(()).is_ok());
    }
}

/// Drops in-process atlas lookups (icon theme / config changed).
pub fn clear() {
    if let Ok(mut c) = RESOLVED.lock() {
        c.clear();
    }
    if let Ok(mut p) = PENDING.lock() {
        p.clear();
    }
}

/// Directory for normalised dock tiles (`~/.cache/mandara/dock-icons/`).
pub fn cache_dir() -> PathBuf {
    if let Ok(g) = CACHE_ROOT.lock()
        && let Some(root) = g.as_ref()
    {
        return root.clone();
    }
    mandara_config::paths::cache_dir().join("dock-icons")
}

fn key(source: &Arc<Path>, edge: u32, shape: Shape) -> CacheKey {
    (source.clone(), edge, shape)
}

/// Content-addressed cache path for a source file + bake options.
pub fn cache_path(source: &Path, edge: u32, shape: Shape) -> PathBuf {
    let mut h = Sha256::new();
    h.update([BAKE_VERSION]);
    h.update(source.to_string_lossy().as_bytes());
    if let Some(bytes) = crate::launcher_art::partner_asset(source) {
        // Carried in the program: its content stands in for a file's date.
        h.update(bytes);
    } else if let Ok(meta) = fs::metadata(source) {
        h.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified()
            && let Ok(d) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            h.update(d.as_secs().to_le_bytes());
            h.update(d.subsec_nanos().to_le_bytes());
        }
    }
    h.update(edge.to_le_bytes());
    h.update([shape as u8]);
    let dig = h.finalize();
    cache_dir().join(format!("{dig:x}.png"))
}

/// Load a cached `edge`² tile, or `None` if missing / wrong size.
pub fn load_cached(path: &Path, edge: u32) -> Option<image::RgbaImage> {
    let img = image::open(path).ok()?.into_rgba8();
    if img.width() != edge || img.height() != edge {
        return None;
    }
    Some(img)
}

/// Persist an `edge`² tile as PNG (creates the cache directory).
pub fn store_cached(path: &Path, rgba: &image::RgbaImage) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Explicit PNG: a `.tmp` extension alone makes `Image::save` fail.
    let tmp = path.with_extension(format!("png.{}.tmp", std::process::id()));
    rgba.save_with_format(&tmp, image::ImageFormat::Png).map_err(std::io::Error::other)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Ready atlas path for a paint, or `None` while a bake is pending / failed.
/// Never decodes, stats, or bakes on the calling (UI) thread.
pub fn peek_or_queue(path: &Arc<Path>, edge: u32, shape: Shape) -> Option<Arc<Path>> {
    let edge = edge.clamp(8, ATLAS_EDGE);
    let k = key(path, edge, shape);
    if let Ok(map) = RESOLVED.lock()
        && let Some(hit) = map.get(&k)
    {
        return hit.clone();
    }
    // Pending before any disk work — paints during a bake must not stat.
    let already = match PENDING.lock() {
        Ok(mut pending) => !pending.insert(k.clone()),
        Err(_) => return None,
    };
    if already {
        return None;
    }
    let src = path.clone();
    let bake_key = k.clone();
    let spawned = std::thread::Builder::new()
        .name("mandara-dock-atlas".into())
        .spawn(move || {
            let outcome = bake_to_disk(&src, edge, shape);
            if let Ok(mut map) = RESOLVED.lock() {
                map.insert(bake_key.clone(), outcome);
            }
            if let Ok(mut pending) = PENDING.lock() {
                pending.remove(&bake_key);
            }
            GENERATION.fetch_add(1, Ordering::Relaxed);
            announce();
        });
    if spawned.is_err()
        && let Ok(mut pending) = PENDING.lock()
    {
        pending.remove(&k);
    }
    None
}

fn bake_to_disk(path: &Path, edge: u32, shape: Shape) -> Option<Arc<Path>> {
    let cache = cache_path(path, edge, shape);
    if cache.is_file() {
        return Some(Arc::from(cache.into_boxed_path()));
    }
    // `normalize_file` already writes the tile; do not encode twice.
    let _tile = normalize_file(path, edge, shape)?;
    if cache.is_file() {
        Some(Arc::from(cache.into_boxed_path()))
    } else {
        None
    }
}

/// The box around the icon itself, without its shadow: left, top, width,
/// height. `None` when nothing in it is solid.
fn solid_body(img: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, px) in img.enumerate_pixels() {
        if px.0[3] > SOLID_ALPHA {
            (x0, y0) = (x0.min(x), y0.min(y));
            (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
        }
    }
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// Whether `img` is already a rounded square / squircle: a solid body with
/// rounded corners that fills the canvas, or nearly so with a soft shadow in
/// the margin around it.
pub fn looks_like_squircle(img: &image::RgbaImage) -> bool {
    let (iw, ih) = img.dimensions();
    let Some((left, top, w, h)) = solid_body(img) else { return false };
    if w < 8 || h < 8 || (w as f32) < iw as f32 * TILE_BODY || (h as f32) < ih as f32 * TILE_BODY {
        return false;
    }
    if w.abs_diff(h) as f32 > w.max(h) as f32 * TILE_SKEW {
        return false;
    }
    let alpha = |x: u32, y: u32| img.get_pixel(left + x, top + y).0[3];
    let solid = (0..h).map(|y| (0..w).filter(|x| alpha(*x, y) > SOLID_ALPHA).count()).sum::<usize>();
    if (solid as f32) < (w * h) as f32 * FULL_BLEED_FILL {
        return false;
    }
    let mut corner_alpha = 0u32;
    for (x0, y0) in [(0, 0), (w - CORNER_PROBE, 0), (0, h - CORNER_PROBE), (w - CORNER_PROBE, h - CORNER_PROBE)] {
        for dy in 0..CORNER_PROBE {
            for dx in 0..CORNER_PROBE {
                corner_alpha += u32::from(alpha(x0 + dx, y0 + dy));
            }
        }
    }
    (corner_alpha as f32) < CORNER_ALPHA * (4 * CORNER_PROBE * CORNER_PROBE) as f32
}

fn dominant_rgb(img: &image::RgbaImage) -> [u8; 3] {
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for px in img.pixels() {
        if px.0[3] > 64 {
            sum[0] += u64::from(px.0[0]);
            sum[1] += u64::from(px.0[1]);
            sum[2] += u64::from(px.0[2]);
            n += 1;
        }
    }
    if n == 0 {
        return [36, 40, 48];
    }
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

/// Continuous-curvature squircle coverage with a soft AA rim.
fn squircle_coverage(x: f32, y: f32, n: f32) -> f32 {
    let v = x.abs().powf(n) + y.abs().powf(n);
    if v <= 1.0 - MASK_AA {
        1.0
    } else if v >= 1.0 + MASK_AA {
        0.0
    } else {
        let t = ((1.0 + MASK_AA) - v) / (2.0 * MASK_AA);
        t.clamp(0.0, 1.0)
    }
}

/// Bake `src` into an `edge`² freestanding squircle tile (inset only — no plate wash).
pub fn bake_squircle(src: image::RgbaImage, edge: u32) -> image::RgbaImage {
    let edge = edge.clamp(8, ATLAS_EDGE);
    let mut out = image::RgbaImage::new(edge, edge);
    let _tone = dominant_rgb(&src);
    let inset = (edge as f32 * INSET_FRAC).round().max(1.0);
    let inner = (edge as f32 - inset * 2.0).max(1.0);
    let (sw, sh) = src.dimensions();
    let scale = inner / (sw.max(sh).max(1) as f32);
    let nw = (sw as f32 * scale).round().max(1.0) as u32;
    let nh = (sh as f32 * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Triangle);
    drop(src);
    let ox = ((edge - nw) / 2) as i32;
    let oy = ((edge - nh) / 2) as i32;
    let half = (edge as f32 - 1.0) * 0.5;

    for y in 0..edge {
        for x in 0..edge {
            let nx = (x as f32 - half) / half;
            let ny = (y as f32 - half) / half;
            let mask = squircle_coverage(nx, ny, SQUIRCLE_N);
            if mask <= 0.0 {
                continue;
            }
            let mut px = [0u8; 4];
            let sx = x as i32 - ox;
            let sy = y as i32 - oy;
            if sx >= 0 && sy >= 0 && (sx as u32) < nw && (sy as u32) < nh {
                let s = resized.get_pixel(sx as u32, sy as u32).0;
                if s[3] > 0 {
                    let a = f32::from(s[3]) / 255.0 * mask;
                    px = [s[0], s[1], s[2], (a * 255.0) as u8];
                }
            }
            // Specular on the squircle's top rim only (first opaque row per
            // column), and only where the icon reaches it: on a clear pixel
            // the light would show as a stray mark above the icon.
            if px[3] > SOLID_ALPHA && mask > 0.5 && y > 0 {
                let above = squircle_coverage((x as f32 - half) / half, ((y - 1) as f32 - half) / half, SQUIRCLE_N);
                if above < 0.25 {
                    let a = 0.22 * mask;
                    for c in &mut px[..3] {
                        *c = (255.0 * a + f32::from(*c) * (1.0 - a)) as u8;
                    }
                }
            }
            if px[3] > 0 {
                out.put_pixel(x, y, image::Rgba(px));
            }
        }
    }
    out
}

/// Fit `src` into an `edge`² canvas (centred, aspect kept) without a plate.
pub fn fit_tile(src: image::RgbaImage, edge: u32) -> image::RgbaImage {
    let edge = edge.clamp(8, ATLAS_EDGE);
    let (sw, sh) = src.dimensions();
    if sw == edge && sh == edge {
        return src;
    }
    let scale = edge as f32 / sw.max(sh).max(1) as f32;
    let nw = (sw as f32 * scale).round().max(1.0) as u32;
    let nh = (sh as f32 * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Triangle);
    drop(src);
    let mut out = image::RgbaImage::new(edge, edge);
    let ox = (edge - nw) / 2;
    let oy = (edge - nh) / 2;
    image::imageops::overlay(&mut out, &resized, i64::from(ox), i64::from(oy));
    out
}

/// `src` over a soft dark outline of itself.
fn outline(src: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = src.dimensions();
    let r = (w.max(h) as f32 * OUTLINE_FRAC).round().max(1.0) as i32;
    let around: Vec<(i32, i32)> = (-r..=r).flat_map(|y| (-r..=r).map(move |x| (x, y))).filter(|(x, y)| x * x + y * y <= r * r).collect();
    let alpha = |x: i32, y: i32| if (0..w as i32).contains(&x) && (0..h as i32).contains(&y) { src.get_pixel(x as u32, y as u32).0[3] } else { 0 };
    image::RgbaImage::from_fn(w, h, |x, y| {
        let px = src.get_pixel(x, y).0;
        if px[3] == 255 {
            return image::Rgba(px);
        }
        let near = around.iter().map(|(dx, dy)| alpha(x as i32 + dx, y as i32 + dy)).max().unwrap_or(0);
        let own = f32::from(px[3]) / 255.0;
        let all = own + f32::from(near) / 255.0 * OUTLINE_ALPHA * (1.0 - own);
        if all <= 0.0 {
            return image::Rgba([0; 4]);
        }
        let shade = |c: u8| (f32::from(c) * own / all).round() as u8;
        image::Rgba([shade(px[0]), shade(px[1]), shade(px[2]), (all * 255.0).round() as u8])
    })
}

/// Decode `path` at most `edge` and bake it into `shape`, using the disk
/// cache. Returns RGBA8; caller uploads then drops. Safe for background threads.
pub fn normalize_file(path: &Path, edge: u32, shape: Shape) -> Option<image::RgbaImage> {
    let edge = edge.clamp(8, ATLAS_EDGE);
    let cache = cache_path(path, edge, shape);
    if let Some(hit) = load_cached(&cache, edge) {
        return Some(hit);
    }
    let bytes = match crate::launcher_art::partner_asset(path) {
        Some(bytes) => std::borrow::Cow::Borrowed(bytes),
        None => std::borrow::Cow::Owned(mandara_theme::file::read_regular(path, ICON_MAX_BYTES).ok()?),
    };
    let is_svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
    let mut rgba = if is_svg { render_svg(&bytes, edge)? } else { decode_raster(&bytes, edge)? };
    let tile = match shape {
        Shape::Squircle if !looks_like_squircle(&rgba) => bake_squircle(std::mem::take(&mut rgba), edge),
        Shape::Squircle => fit_tile(std::mem::take(&mut rgba), edge),
        Shape::Edged => outline(&fit_tile(std::mem::take(&mut rgba), edge)),
    };
    let _ = store_cached(&cache, &tile);
    Some(tile)
}

fn render_svg(bytes: &[u8], edge: u32) -> Option<image::RgbaImage> {
    let tree = crate::icon_raster::svg_tree(bytes).ok()?;
    let size = tree.size();
    let k = edge as f32 / size.width().max(size.height()).max(1.0);
    let (w, h) = (((size.width() * k).round() as u32).max(1), ((size.height() * k).round() as u32).max(1));
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let mut data = pm.take();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(w, h, data)
}

fn decode_raster(bytes: &[u8], edge: u32) -> Option<image::RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (sw, sh) = img.dimensions();
    if sw.max(sh) <= edge {
        return Some(img);
    }
    // Keep aspect ratio (never stretch to a square).
    let scale = edge as f32 / sw.max(sh) as f32;
    let nw = (sw as f32 * scale).round().max(1.0) as u32;
    let nh = (sh as f32 * scale).round().max(1.0) as u32;
    Some(image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serialize tests that override [`cache_dir`] (process-wide).
    static TEST_SERIAL: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    fn with_cache_dir<R>(dir: PathBuf, f: impl FnOnce() -> R) -> R {
        let _serial = TEST_SERIAL.lock().expect("atlas test serial");
        {
            let mut g = CACHE_ROOT.lock().expect("cache root");
            *g = Some(dir);
        }
        let out = f();
        if let Ok(mut g) = CACHE_ROOT.lock() {
            *g = None;
        }
        out
    }

    #[test]
    fn atlas_edge_is_128() {
        assert_eq!(ATLAS_EDGE, 128);
    }

    #[test]
    fn irregular_icons_bake_and_cache() {
        let dir = tempfile::tempdir().unwrap();
        with_cache_dir(dir.path().join("dock-icons"), || {
            let src = dir.path().join("blob.png");
            let mut img = image::RgbaImage::new(64, 64);
            for y in 20..44 {
                for x in 20..44 {
                    img.put_pixel(x, y, image::Rgba([200, 40, 40, 255]));
                }
            }
            img.save(&src).unwrap();
            assert!(!looks_like_squircle(&img));
            let tile = normalize_file(&src, 64, Shape::Squircle).expect("bake");
            assert_eq!(tile.dimensions(), (64, 64));
            assert!(tile.pixels().any(|p| p.0[3] > 0));
            // Disk atlas must land a PNG after normalize (store_cached succeeded).
            let on_disk = cache_path(&src, 64, Shape::Squircle);
            assert!(on_disk.is_file(), "expected cache file at {}", on_disk.display());
            // No mid-icon white stripe from a misplaced specular row.
            let mid = tile.get_pixel(32, 20).0;
            assert!(mid[3] == 0 || mid[0] < 250, "specular must not paint a full white row through content");
            let again = normalize_file(&src, 64, Shape::Squircle).expect("cache hit");
            assert_eq!(tile.as_raw(), again.as_raw());
        });
    }

    #[test]
    fn full_bleed_squircle_is_detected() {
        let mut img = image::RgbaImage::new(64, 64);
        let half = 31.5_f32;
        for y in 0..64 {
            for x in 0..64 {
                let nx = (x as f32 - half) / half;
                let ny = (y as f32 - half) / half;
                let a = if nx.abs().powf(4.5) + ny.abs().powf(4.5) <= 1.0 { 255 } else { 0 };
                img.put_pixel(x, y, image::Rgba([30, 140, 220, a]));
            }
        }
        assert!(looks_like_squircle(&img));
        let fit = fit_tile(img, 128);
        assert_eq!(fit.dimensions(), (128, 128));
    }

    /// A rounded square of `body` px in a 64 px canvas, over a soft shadow.
    fn shadowed_tile(body: u32) -> image::RgbaImage {
        let margin = (64 - body) as f32 / 2.0;
        let half = body as f32 / 2.0;
        image::RgbaImage::from_fn(64, 64, |x, y| {
            let at = |v: u32| (v as f32 + 0.5 - margin - half).abs() / half;
            let (nx, ny) = (at(x), at(y));
            if nx.powf(5.0) + ny.powf(5.0) <= 1.0 {
                image::Rgba([240, 240, 240, 255])
            } else if nx.max(ny) < 1.08 {
                image::Rgba([0, 0, 0, 50])
            } else {
                image::Rgba([0; 4])
            }
        })
    }

    #[test]
    fn a_tile_with_a_shadow_around_it_keeps_its_own_shape_and_size() {
        let tile = shadowed_tile(56);
        assert!(looks_like_squircle(&tile));
        let dir = tempfile::tempdir().unwrap();
        with_cache_dir(dir.path().join("dock-icons"), || {
            let src = dir.path().join("tile.png");
            tile.save(&src).unwrap();
            assert_eq!(solid_body(&normalize_file(&src, 64, Shape::Squircle).unwrap()), solid_body(&tile));
        });
        // Too much margin, a wide shape or square corners: still shaped.
        assert!(!looks_like_squircle(&shadowed_tile(36)));
        let wide = image::RgbaImage::from_fn(64, 64, |_, y| image::Rgba([90, 90, 90, if (8..56).contains(&y) { 255 } else { 0 }]));
        assert!(!looks_like_squircle(&wide));
        assert!(!looks_like_squircle(&image::RgbaImage::from_pixel(64, 64, image::Rgba([90, 90, 90, 255]))));
    }

    #[test]
    fn shaping_an_icon_never_marks_the_space_around_it() {
        let src = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([200, 40, 40, if (20..44).contains(&x) && (20..44).contains(&y) { 255 } else { 0 }]));
        let tile = bake_squircle(src, 128);
        let (left, top, w, h) = solid_body(&tile).unwrap();
        for (x, y, px) in tile.enumerate_pixels() {
            let near = (left.saturating_sub(2)..left + w + 2).contains(&x) && (top.saturating_sub(2)..top + h + 2).contains(&y);
            assert!(near || px.0[3] == 0, "stray mark at {x},{y}");
        }
    }

    #[test]
    fn an_edged_icon_is_outlined_and_otherwise_unchanged() {
        let src = image::RgbaImage::from_fn(128, 128, |x, y| image::Rgba([245, 245, 245, if (32..96).contains(&x) && (32..96).contains(&y) { 255 } else { 0 }]));
        let out = outline(&src);
        assert_eq!(out.get_pixel(64, 64), src.get_pixel(64, 64));
        assert_eq!(out.get_pixel(30, 64).0, [0, 0, 0, 64]);
        assert_eq!(out.get_pixel(20, 64).0[3], 0);
    }

    #[test]
    fn cache_paths_differ_by_options() {
        let p = Path::new("/tmp/demo.png");
        assert_ne!(cache_path(p, 128, Shape::Squircle), cache_path(p, 128, Shape::Edged));
        assert_ne!(cache_path(p, 64, Shape::Squircle), cache_path(p, 128, Shape::Squircle));
    }

    #[test]
    fn oversized_sources_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        with_cache_dir(dir.path().join("dock-icons"), || {
            let src = dir.path().join("huge.bin");
            fs::write(&src, vec![0u8; (ICON_MAX_BYTES as usize) + 8]).unwrap();
            assert!(normalize_file(&src, 64, Shape::Squircle).is_none());
        });
    }
}
