//! Wallpaper: Mandara draws the desktop background itself (one
//! `mandara-wallpaper` background layer per output, crossfading between
//! images) and offers a minimal picker — wallpapers floating centred on a
//! light veil, the focused one large in the middle — with thumbnails cached under
//! `~/.cache/mandara/thumbnails/` by bounded jobs on GPUI's background
//! executor.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Task, BoxShadow, Context, Entity, FocusHandle, FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Render, ScrollEvent, StatefulInteractiveElement, Styled,
    StyledImage as _, Window, div, img, point, prelude::FluentBuilder as _, px,
};
use mandara_config::ConfigStore;
use mandara_config::surfaces::defaults::GLASS_BLUR_PX;
use mandara_core::{FrameClock, SpringConfig, SpringValue, ToGpui};
use mandara_i18n::{t, tf};
use mandara_media::picture;
use mandara_services::wallhaven::{self, Wall};
use mandara_theme::{SchemeVariant, ThemeSource};

use crate::bidi::Bidi as _;
use crate::dismiss::KeepInside as _;
use crate::first_frame::{self, FirstFrame};
use crate::fonts::fonts;
use crate::icons::icon;
use crate::kit::text;
use crate::shell::frame_color;
use crate::style::ClipRounded as _;
use crate::state::{ShellState, config, shell, update_config};

mod cache;
mod glass_copy;
pub(crate) use glass_copy::glass_copy;
mod fan;
mod painted;
mod retained;

/// An online wallpaper is prefetched once the pointer rests on it this long (network politeness).
const PREFETCH_DWELL: Duration = Duration::from_millis(450);
/// Online search waits this long after the last keystroke (API rate politeness).
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(600);

/// Image files the library lists (video clips: [`mandara_media::VIDEO_EXTENSIONS`]).
const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];
const THUMB_W: u32 = 720;
const THUMB_H: u32 = 450;
/// Re-encode quality of picker thumbnails.
const THUMB_QUALITY: u8 = 82;
/// Re-encode quality of display copies (wallpapers larger than the output).
const DISPLAY_QUALITY: u8 = 92;
/// Re-encode quality of a video wallpaper's poster (its first frame, shown
/// while it crossfades in and wherever a still is needed): high enough
/// that the hand-over to the live frames is invisible.
const POSTER_QUALITY: u8 = 95;

// ── Library ──────────────────────────────────────────────────────────────

/// Whether `path` is a wallpaper the library lists: an image, or a video
/// (AV1 `.webm`, `.mkv`, `.ivf` play directly; MP4, MOV and other codecs
/// are converted first: [`crate::wallpaper_convert`]).
pub fn is_wallpaper(path: &Path) -> bool {
    path.extension().and_then(|x| x.to_str()).is_some_and(|x| EXTENSIONS.contains(&x.to_ascii_lowercase().as_str())) || mandara_media::is_video(path)
}

/// Whether `path` is a video wallpaper (by extension).
pub fn is_video(path: &Path) -> bool {
    mandara_media::is_video(path)
}

/// Wallpapers (images and video clips) directly inside `dir` (and one
/// level of sub-folders), sorted by name.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    list_depth(dir, 1)
}

/// [`list`] looking `depth` levels of (non-hidden) sub-folders deep.
pub fn list_depth(dir: &Path, depth: u8) -> Vec<PathBuf> {
    fn scan(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            // A link says only that it is one.
            let folder = e.file_type().is_ok_and(|t| if t.is_symlink() { p.is_dir() } else { t.is_dir() });
            if folder {
                if depth > 0 && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                    scan(&p, depth - 1, out);
                }
            } else if is_wallpaper(&p) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    scan(dir, depth, &mut out);
    out.sort_by_cached_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    out
}

pub fn directory(cx: &App) -> PathBuf {
    mandara_config::paths::wallpaper_dir(&config(cx).read(cx).get().wallpaper.directory)
}

/// Bumped when a video still is decoded differently, so a cached poster
/// or thumbnail made the old way is not reused. Image keys ignore it.
const VIDEO_STILL_REV: u32 = 1;

/// A cache key that changes when the file does.
pub(crate) fn cache_key(path: &Path, tag: &str) -> String {
    let meta = std::fs::metadata(path).ok();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    tag.hash(&mut h);
    meta.as_ref().map(|m| m.len()).hash(&mut h);
    meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).hash(&mut h);
    if mandara_media::is_video(path) {
        VIDEO_STILL_REV.hash(&mut h);
    }
    format!("{:016x}.jpg", h.finish())
}

/// Center-crops `img` to `w:h` and resizes it to exactly `w × h`.
pub(crate) fn cover(img: &image::DynamicImage, w: u32, h: u32) -> image::DynamicImage {
    shrink_region(img, cover_region((img.width(), img.height()), w, h), w, h)
}

/// The `(x, y, width, height)` part of a `iw × ih` picture that [`cover`]
/// shows in `w × h`: the largest `w:h` box in its middle.
pub(crate) fn cover_region((iw, ih): (u32, u32), w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (iw, ih) = (iw.max(1), ih.max(1));
    let target = w.max(1) as f32 / h.max(1) as f32;
    let (cw, ch) = if iw as f32 / ih as f32 > target { ((ih as f32 * target) as u32, ih) } else { (iw, (iw as f32 / target) as u32) };
    let (cw, ch) = (cw.clamp(1, iw), ch.clamp(1, ih));
    ((iw - cw) / 2, (ih - ch) / 2, cw, ch)
}

/// The part of a `src`-sized wallpaper its thumbnail shows when drawn
/// covering a `w × h` box: the largest `w:h` box in the middle of the
/// thumbnail's own [`THUMB_W`]:[`THUMB_H`] crop.
fn thumbnail_framed_region(src: (u32, u32), w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (tx, ty, tw, th) = cover_region(src, THUMB_W, THUMB_H);
    let (x, y, cw, ch) = cover_region((tw, th), w, h);
    (tx + x, ty + y, cw, ch)
}

/// The smallest size exactly of the thumbnail's shape that covers
/// `w × h`: the part of a wallpaper its thumbnail shows, at a size whose
/// middle `w × h` is cut at whole pixels with no scaling (the thumbnail's
/// framing of `w × h`, as sharp as the source).
fn thumbnail_shaped_cover(w: u32, h: u32) -> (u32, u32) {
    // The thumbnail's shape in lowest terms (8:5), times the fewest steps
    // that cover both sides.
    let (mut a, mut b) = (THUMB_W, THUMB_H);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let (sw, sh) = (u64::from(THUMB_W / a), u64::from(THUMB_H / a));
    let steps = u64::from(w.max(1)).div_ceil(sw).max(u64::from(h.max(1)).div_ceil(sh));
    ((steps * sw) as u32, (steps * sh) as u32)
}

/// Whether a `w × h` [`cover`] of a `src`-sized wallpaper shows nothing the
/// thumbnail cut away: then a cover of the thumbnail frames it the same.
fn thumbnail_frames(src: (u32, u32), w: u32, h: u32) -> bool {
    let (_, _, cw, ch) = cover_region(src, w, h);
    let (_, _, tw, th) = cover_region(src, THUMB_W, THUMB_H);
    cw <= tw && ch <= th
}

/// Pixel size of the file playback actually opens: the converted copy in
/// the codec this GPU plays, or the source. A leftover copy in another
/// codec is ignored, because conversion can scale a clip down.
fn video_size(path: &Path) -> Option<(u32, u32)> {
    let video = crate::wallpaper_playback::current_video();
    let play = crate::wallpaper_playback::sized_file(path, &video);
    clip_size(&play).or_else(|| (play != path).then(|| clip_size(path)).flatten())
}

fn clip_size(path: &Path) -> Option<(u32, u32)> {
    if let Ok(demux) = mandara_media::Demuxer::open_native(path) {
        let info = demux.info();
        return Some((info.width, info.height));
    }
    mandara_media::ffmpeg::probe(path)
        .ok()
        .map(|probe| (probe.width, probe.height))
}

/// A wallpaper's size in pixels from its header (a video's from its
/// stream), without decoding it.
fn source_size(path: &Path) -> Option<(u32, u32)> {
    if mandara_media::is_video(path) {
        return video_size(path);
    }
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}

/// Whether the cached thumbnail can stand in for the wallpaper in a
/// `w × h` cover crop: it has the pixels ([`thumbnail_covers`]) and frames
/// it the same ([`thumbnail_frames`]), so the picture looks alike whichever
/// it was made from.
fn thumbnail_serves(path: &Path, w: u32, h: u32) -> bool {
    thumbnail_covers(w, h) && source_size(path).is_some_and(|src| thumbnail_frames(src, w, h))
}

/// `img` resized to exactly `w × h` (see [`shrink_region`]).
pub fn shrink(img: &image::DynamicImage, w: u32, h: u32) -> image::DynamicImage {
    shrink_region(img, (0, 0, img.width(), img.height()), w, h)
}

/// The `(x, y, width, height)` region of `img`, resized to exactly
/// `w × h`. A large shrink reads the region in place (no cropped copy) and
/// box-averages it; anything else (an upscale) is resampled from the
/// region in place, one row at a time ([`crate::resample::triangle`]).
pub(crate) fn shrink_region(img: &image::DynamicImage, (x, y, cw, ch): (u32, u32, u32, u32), w: u32, h: u32) -> image::DynamicImage {
    use image::{DynamicImage, GenericImageView as _, imageops};
    let (w, h) = (w.max(1), h.max(1));
    if (cw as f32) < w as f32 * picture::BOX_SHRINK || (ch as f32) < h as f32 * picture::BOX_SHRINK {
        return crate::resample::triangle(img, (x, y, cw, ch), w, h);
    }
    match img {
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(imageops::thumbnail(&*b.view(x, y, cw, ch), w, h)),
        DynamicImage::ImageRgba8(b) => DynamicImage::ImageRgba8(imageops::thumbnail(&*b.view(x, y, cw, ch), w, h)),
        other => DynamicImage::ImageRgba8(imageops::thumbnail(&*other.view(x, y, cw, ch), w, h)),
    }
}

/// `img` scaled to fit within `max_w × max_h`, keeping its shape (like
/// [`image::DynamicImage::resize`], through [`shrink`]).
pub fn fit_within(img: &image::DynamicImage, max_w: u32, max_h: u32) -> image::DynamicImage {
    let (w, h) = within((img.width(), img.height()), max_w, max_h);
    shrink(img, w, h)
}

/// The size [`fit_within`] gives a `w × h` picture.
pub fn within((w, h): (u32, u32), max_w: u32, max_h: u32) -> (u32, u32) {
    let scale = (max_w as f32 / w.max(1) as f32).min(max_h as f32 / h.max(1) as f32);
    (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1))
}

pub(crate) fn save_jpeg(img: &image::DynamicImage, out: &Path, quality: u8) -> Result<(), String> {
    // Already RGB: encoded as it is; otherwise one RGB copy to encode.
    let converted;
    let rgb = match img.as_rgb8() {
        Some(rgb) => rgb,
        None => {
            converted = img.to_rgb8();
            &converted
        }
    };
    save_jpeg_view(rgb, out, quality)
}

/// [`save_jpeg`] of any RGB pixels, encoded where they are.
pub(crate) fn save_jpeg_view(rgb: &impl image::GenericImageView<Pixel = image::Rgb<u8>>, out: &Path, quality: u8) -> Result<(), String> {
    cache::write(out, |writer| image::codecs::jpeg::JpegEncoder::new_with_quality(writer, quality).encode_image(rgb).map_err(|e| e.to_string()))
}

/// A picker thumbnail (cached); a video's comes from its first frame.
pub fn thumbnail(path: &Path) -> Result<PathBuf, String> {
    thumbnail_in(path, &mandara_config::paths::cache_dir())
}

/// The colours of `thumbnail` (a file [`thumbnail`] made) in small, for
/// [`crate::desktop::region_tone`]: what a preview's clock is read against,
/// as on the desktop itself.
pub fn thumbnail_tone(thumbnail: &Path) -> Option<image::RgbImage> {
    Some(image::open(thumbnail).ok()?.thumbnail(TONE_MAP_PX, TONE_MAP_PX).to_rgb8())
}

/// The part of `tone` seen when its picture covers a box `aspect` times as
/// high as it is wide.
pub fn tone_shown(tone: &image::RgbImage, aspect: f32) -> image::RgbImage {
    const WIDE: f32 = 10_000.0;
    let (x, y, w, h) = cover_region(tone.dimensions(), WIDE as u32, (WIDE * aspect) as u32);
    image::imageops::crop_imm(tone, x, y, w, h).to_image()
}

/// [`thumbnail`] with the cache under `cache`.
pub fn thumbnail_in(path: &Path, cache: &Path) -> Result<PathBuf, String> {
    let out = cache.join("thumbnails").join(cache_key(path, &format!("thumb{THUMB_W}")));
    if out.exists() {
        return Ok(out);
    }
    save_jpeg(&made_thumbnail(path)?, &out, THUMB_QUALITY)?;
    Ok(out)
}

/// `path`'s thumbnail pixels, as its JPEG holds them: opaque RGB (an
/// alpha channel isn't kept, so pixels returned without going through
/// the file are the same picture).
fn made_thumbnail(path: &Path) -> Result<image::DynamicImage, String> {
    // An RGB picture (a video's frame) is moved, not copied.
    Ok(image::DynamicImage::ImageRgb8(covered_still(path, THUMB_W, THUMB_H)?.into_rgb8()))
}

/// `path` covered to exactly `w × h` ([`cover`]): decoded natively, or,
/// for a video native decoding can't read (not converted yet), its first
/// frame through ffmpeg ([`video_frame`]).
fn covered_still(path: &Path, w: u32, h: u32) -> Result<image::DynamicImage, String> {
    still_part(path, |size| (cover_region(size, w, h), (w, h))).or_else(|e| video_frame(path, (w, h), w, h, e))
}

/// The part of a wallpaper `pick` chooses for its size, at the size it
/// chooses: for the small pictures that stand for it (thumbnails,
/// previews). Neither the whole decoded picture nor more than a few others
/// are held meanwhile: a JPEG is decoded at the smallest scale that still
/// has the pixels, anything else shrinks as it is read, and jobs wait for
/// their turn by the memory their files take.
fn still_part(path: &Path, pick: impl Fn((u32, u32)) -> (picture::Region, (u32, u32))) -> Result<image::DynamicImage, String> {
    if mandara_media::is_video(path) {
        let _room = video_size(path).map(|(w, h)| picture::Room::wait(u64::from(w) * u64::from(h) * 4));
        let frame = open_still(path)?;
        let (region, (w, h)) = pick((frame.width(), frame.height()));
        return Ok(shrink_region(&frame, region, w, h));
    }
    let _room = picture::Room::for_picture(path);
    let sharp = |size| {
        let ((_, _, cw, ch), (w, h)) = pick(size);
        cw >= w && ch >= h
    };
    let made = match picture::reduced(path, sharp) {
        Ok(Some(small)) => {
            let (region, (w, h)) = pick((small.width(), small.height()));
            return Ok(shrink_region(&small, region, w, h));
        }
        Ok(None) => picture::shrunk(path, pick),
        Err(e) => Err(e),
    };
    made.map_err(|e| format!("{}: {e}", path.display()))
}

/// The whole of a `size` picture scaled to fit `max`, never enlarged.
fn fitting(size: (u32, u32), max: (u32, u32)) -> (picture::Region, (u32, u32)) {
    let to = if size.0 > max.0 || size.1 > max.1 { within(size, max.0, max.1) } else { size };
    ((0, 0, size.0, size.1), to)
}

/// For a video native decoding couldn't read (`unread`, which is returned
/// otherwise): its first frame through ffmpeg, scaled and cropped to fill
/// `fill` as [`cover`] would, of which the middle `w × h` comes out (all
/// of it when `fill` is that size), so the picker shows it before it is
/// converted (choosing it converts it). Only `w × h` is read.
fn video_frame(path: &Path, fill: (u32, u32), w: u32, h: u32, unread: String) -> Result<image::DynamicImage, String> {
    if !mandara_media::is_video(path) {
        return Err(unread);
    }
    match mandara_services::video_convert::frame_within(path, fill, (w, h)).map(|rgb| image::RgbImage::from_raw(w, h, rgb)) {
        Ok(Some(rgb)) => Ok(image::DynamicImage::ImageRgb8(rgb)),
        _ => Err(unread),
    }
}

/// `path`'s thumbnail ([`thumbnail_in`]), decoded. A cached thumbnail that
/// can't be decoded (cut short, damaged) is made again from the original
/// and put in its place with one rename (never removed first: another job
/// may be repairing it too, and a reader always finds a whole file), and
/// the pixels just made are returned, never read back from the shared
/// path. Only an original that can't be read or decoded fails for good.
/// The repaired path is noted for the worker ([`take_repaired_thumbnails`]).
fn decoded_thumbnail(path: &Path, cache: &Path) -> Result<image::DynamicImage, String> {
    let cached = thumbnail_in(path, cache)?;
    if let Ok(img) = image::open(&cached) {
        return Ok(img);
    }
    let thumb = made_thumbnail(path)?;
    save_jpeg(&thumb, &cached, THUMB_QUALITY)?;
    let mut repaired = REPAIRED_THUMBNAILS.lock().unwrap_or_else(|e| e.into_inner());
    if !repaired.contains(&cached) {
        if repaired.len() == MAX_REPAIRED_THUMBNAILS {
            repaired.remove(0);
        }
        repaired.push(cached);
    }
    Ok(thumb)
}

/// Thumbnails [`decoded_thumbnail`] made again since the worker last
/// looked: each file changed under the same path, so GPUI's entry for it
/// (a failed or still pending load of the damaged file) must go.
static REPAIRED_THUMBNAILS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
/// Most repaired thumbnails noted at once (the oldest is let go first).
const MAX_REPAIRED_THUMBNAILS: usize = 64;

/// The thumbnails repaired since the last call ([`REPAIRED_THUMBNAILS`]).
fn take_repaired_thumbnails() -> Vec<PathBuf> {
    std::mem::take(&mut *REPAIRED_THUMBNAILS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Longest edge of a [`preview`] (a large card at 1.5× fits in it).
const PREVIEW_EDGE: u32 = 1600;
/// Re-encode quality of previews.
const PREVIEW_QUALITY: u8 = 88;

/// A wallpaper shown large (Studio's current-wallpaper card): a cached,
/// uncropped copy at most [`PREVIEW_EDGE`] on its longest side, and what
/// the file is.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub file: PathBuf,
    /// The wallpaper's own size in pixels.
    pub size: (u32, u32),
    pub video: bool,
    pub bytes: u64,
}

/// Makes (or finds) the [`Preview`] of `path`. Blocking: call it off the
/// UI thread.
pub fn preview(path: &Path) -> Result<Preview, String> {
    let video = mandara_media::is_video(path);
    let bytes = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    let size = if video {
        video_size(path).ok_or_else(|| format!("{}: unreadable video", path.display()))?
    } else {
        image::image_dimensions(path).map_err(|e| format!("{}: {e}", path.display()))?
    };
    let file = mandara_config::paths::cache_dir().join("thumbnails").join(cache_key(path, &format!("preview{PREVIEW_EDGE}")));
    if !file.exists() {
        // The size it has, not the one a reduced decode comes at.
        let (_, to) = fitting(size, (PREVIEW_EDGE, PREVIEW_EDGE));
        let img = still_part(path, |(w, h)| ((0, 0, w, h), if video { fitting((w, h), (PREVIEW_EDGE, PREVIEW_EDGE)).1 } else { to }))?;
        save_jpeg(&img, &file, PREVIEW_QUALITY)?;
    }
    Ok(Preview { file, size, video, bytes })
}

/// Decodes a wallpaper as a picture: the image itself, or a video's first
/// frame. A picture is decoded once for everyone reading it at the same
/// time ([`mandara_theme::material::open_shared`]).
pub fn open_still(path: &Path) -> Result<std::sync::Arc<image::DynamicImage>, String> {
    if mandara_media::is_video(path) {
        return mandara_media::first_frame(path).map(|frame| std::sync::Arc::new(image::DynamicImage::ImageRgba8(frame)));
    }
    mandara_theme::material::open_shared(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Width of the frosted copy (the GPU stretches it; the blur hides it).
const FROSTED_W: u32 = 640;

/// Where the frosted copy of a wallpaper stands ([`frosted`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frost {
    /// The blurred copy, ready to draw.
    Ready(PathBuf),
    /// Being made in the background; ask again shortly.
    Making,
    /// This wallpaper can't be read (it isn't retried until it changes).
    Unavailable,
}

/// Frosted copies that could not be made (not retried until forgotten).
static FROST_FAILED: std::sync::Mutex<Option<HashSet<PathBuf>>> = std::sync::Mutex::new(None);

/// Whether a frosted copy is being made. One at a time: each decodes the
/// whole wallpaper, and moving the strength's slider asks for many.
static FROST_BUSY: AtomicBool = AtomicBool::new(false);

/// The file of `path`'s copy blurred by `sigma`. The one blurred as designed
/// has the wallpaper's name alone, any other the strength after it.
fn frost_file(path: &Path, sigma: f32) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    std::fs::metadata(path).and_then(|m| m.modified()).ok().hash(&mut h);
    let wallpaper = h.finish();
    let name = if sigma == GLASS_BLUR_PX { format!("{wallpaper:016x}.png") } else { format!("{wallpaper:016x}-{:08x}.png", sigma.to_bits()) };
    mandara_config::paths::cache_dir().join("frosted").join(name)
}

/// Removes the copies of the same wallpaper with another chosen strength:
/// every step of the slider would leave one behind.
fn drop_other_strengths(out: &Path) {
    let Some((wallpaper, _)) = out.file_name().and_then(|name| name.to_str()).and_then(|name| name.split_once('-')) else { return };
    let Some(files) = out.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    for file in files.flatten().map(|file| file.path()).filter(|file| file != out) {
        if file.file_name().and_then(|name| name.to_str()).and_then(|name| name.split_once('-')).is_some_and(|(other, _)| other == wallpaper) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// A small copy of `path`, blurred by `sigma`, for frosted glass (the main
/// menu, the side bars): its cached file when it exists, else made once in
/// the background (callers redraw shortly and ask again).
pub fn frosted(path: &Path, sigma: f32) -> Frost {
    /// Lets the next copy start however this one ended.
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            FROST_BUSY.store(false, Ordering::Release);
        }
    }
    let out = frost_file(path, sigma);
    if out.is_file() {
        return Frost::Ready(out);
    }
    if FROST_FAILED.lock().ok().is_some_and(|f| f.as_ref().is_some_and(|f| f.contains(&out))) {
        return Frost::Unavailable;
    }
    if FROST_BUSY.swap(true, Ordering::AcqRel) {
        return Frost::Making;
    }
    let done = Done;
    let src = path.to_path_buf();
    std::thread::spawn(move || {
        let _done = done;
        let made = (|| -> Result<(), String> {
            let small = picture::small(&still(&src)?, FROSTED_W).map_err(|e| format!("{}: {e}", src.display()))?.into_rgb8();
            let blurred = if sigma > 0.0 { image::imageops::blur(&small, sigma) } else { small };
            cache::write(&out, |writer| image::DynamicImage::ImageRgb8(blurred).write_to(writer, image::ImageFormat::Png).map_err(|e| e.to_string()))
        })();
        match made {
            Ok(()) => drop_other_strengths(&out),
            Err(e) => {
                tracing::debug!("frosted wallpaper: {e}");
                if let Ok(mut f) = FROST_FAILED.lock() {
                    f.get_or_insert_with(HashSet::new).insert(out);
                }
            }
        }
    });
    Frost::Making
}

/// Largest copy shared with the login screen (it fills the screen with
/// a gentle zoom; 1440p covers it without a multi-megabyte file).
const LOGIN_SHARE_MAX: (u32, u32) = (2560, 1600);
const LOGIN_SHARE_QUALITY: u8 = 88;
/// How long a wallpaper has to stay before it is shared: nobody waits for
/// the copy, so it is made after the change itself, and only once for
/// someone trying several.
const LOGIN_SHARE_AFTER: Duration = Duration::from_secs(4);

/// Keeps a copy of your wallpaper where Mandara Login can show it when
/// your account is picked (shell process). Off with
/// `wallpaper.share_with_login = false`; nothing happens until Mandara
/// Login's shared folder exists.
pub fn init_login_share(cx: &mut App) {
    let last: std::rc::Rc<std::cell::RefCell<Option<PathBuf>>> = Default::default();
    // The copy being waited for: another wallpaper replaces it.
    let next: std::rc::Rc<std::cell::RefCell<Option<gpui::Task<()>>>> = Default::default();
    let share = move |cx: &mut App| {
        let c = config(cx).read(cx).snapshot();
        if !c.wallpaper.share_with_login {
            next.borrow_mut().take();
            last.borrow_mut().take();
            return;
        }
        let Some(shown) = mandara_config::desktop::effective_wallpaper(c.wallpaper.path.as_ref(), &c.wallpaper.variants, None, c.theme.mode.is_dark()) else { return };
        if last.borrow().as_ref() == Some(&shown) {
            return;
        }
        *last.borrow_mut() = Some(shown.clone());
        let wait = cx.background_executor().timer(LOGIN_SHARE_AFTER);
        *next.borrow_mut() = Some(cx.background_executor().spawn(async move {
            wait.await;
            if let Err(e) = share_with_login(&shown, Path::new(mandara_config::paths::LOGIN_WALLPAPER_DIR)) {
                tracing::debug!("login screen wallpaper: {e}");
            }
        }));
    };
    share(cx);
    cx.observe(&config(cx), move |_, cx| share(cx)).detach();
}

/// Writes `path` (a picture or a video's first frame) into `dir` as this
/// user's login wallpaper: a JPEG at most [`LOGIN_SHARE_MAX`], replaced
/// atomically.
fn share_with_login(path: &Path, dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if !dir.is_dir() || rustix::fs::access(dir, rustix::fs::Access::WRITE_OK).is_err() {
        return Ok(());
    }
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty() && !u.contains('/')).ok_or("no user name")?;
    let uid = rustix::process::getuid().as_raw();
    // A video's poster, which the desktop itself opens with.
    let picture = still(path)?;
    let img = picture::shrunk(&picture, |size| fitting(size, LOGIN_SHARE_MAX)).map_err(|e| format!("{}: {e}", picture.display()))?.into_rgb8();
    let target = mandara_config::paths::login_wallpaper_target(dir, &user, uid);
    let tmp = dir.join(format!(".{user}.{uid}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut out = std::io::BufWriter::new(file);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, LOGIN_SHARE_QUALITY).encode_image(&img).map_err(|e| e.to_string())?;
    drop((out, img));
    mandara_services::memory::request_trim();
    std::fs::rename(&tmp, &target).map_err(|e| format!("{}: {e}", target.display()))
}

/// The file to read when a wallpaper is needed as a picture (fill copies,
/// the lock screen, previews): the image itself, or for a video its
/// poster, the first frame cached under `~/.cache/mandara/posters/`.
pub fn still(path: &Path) -> Result<PathBuf, String> {
    still_in(path, &mandara_config::paths::cache_dir())
}

/// [`still`] with the cache under `cache`.
pub fn still_in(path: &Path, cache: &Path) -> Result<PathBuf, String> {
    if !mandara_media::is_video(path) {
        return Ok(path.to_path_buf());
    }
    let out = cache.join("posters").join(cache_key(path, "poster"));
    if !out.exists() {
        save_jpeg(&*open_still(path)?, &out, POSTER_QUALITY)?;
        // A whole frame was decoded for it, once per clip.
        mandara_services::memory::request_trim();
    }
    Ok(out)
}

/// Videos whose poster [`still_ready`] already tried to make.
static TRIED: std::sync::Mutex<Option<HashSet<PathBuf>>> = std::sync::Mutex::new(None);

/// A video's converted copy now exists ([`crate::wallpaper_convert`]):
/// forget the poster and thumbnails that failed before it did, so they are
/// made from the copy.
pub(crate) fn forget_failures(path: &Path, cx: &mut App) {
    if let Some(tried) = TRIED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
        tried.remove(path);
    }
    // Keyed by output file: all are forgotten (each is one retry at most).
    *FROST_FAILED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    if let Some(thumbs) = cx.try_global::<GlobalThumbnails>().map(|g| g.0.clone()) {
        thumbs.update(cx, |t, cx| {
            t.forget(path);
            cx.notify();
        });
    }
    crate::glass::retry(cx);
}

/// [`still`] for the UI thread, which must never decode video: the image
/// itself, or a video's poster when it is already cached. A missing poster is
/// generated once on a background thread (shown from the next render on); a
/// video that cannot be decoded is remembered and not tried again.
pub fn still_ready(path: &Path) -> Option<PathBuf> {
    if !mandara_media::is_video(path) {
        return Some(path.to_path_buf());
    }
    let poster = mandara_config::paths::cache_dir().join("posters").join(cache_key(path, "poster"));
    if poster.exists() {
        return Some(poster);
    }
    let first_try = TRIED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashSet::new).insert(path.to_path_buf());
    if first_try {
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("mandara-poster".into())
            .spawn(move || {
                if let Err(e) = still(&path) {
                    tracing::warn!("poster for {}: {e}", path.display());
                }
            })
            .map_err(|e| tracing::warn!("poster thread: {e}"))
            .ok();
    }
    None
}

/// Horizontal lean of a slice: the top edge sits this fraction of the
/// height to the right of the bottom edge.
pub const SHEAR: f32 = 0.2;

/// A wallpaper rendered as a slanted slice (`w × h` box plus the lean):
/// anti-aliased parallelogram with transparent corners, cached as PNG.
pub fn slant(path: &Path, w: u32, h: u32) -> Result<PathBuf, String> {
    use tiny_skia::{FillRule, FilterQuality, IntSize, Paint, PathBuilder, Pattern, Pixmap, SpreadMode, Transform};
    let dir = mandara_config::paths::cache_dir().join("slices");
    // `slant2`: slices made from a thumbnail that framed them differently
    // than the wallpaper would are made again.
    let out = dir.join(cache_key(path, &format!("slant2{w}x{h}")).replace(".jpg", ".png"));
    if out.exists() {
        return Ok(out);
    }
    let cov = if thumbnail_serves(path, w, h) { cover(&decoded_thumbnail(path, &mandara_config::paths::cache_dir())?, w, h) } else { covered_still(path, w, h)? }.to_rgba8();
    let off = (h as f32 * SHEAR).round() as u32;
    let size = IntSize::from_wh(w, h).ok_or("bad size")?;
    // Opaque photos: straight RGBA equals premultiplied.
    let source = Pixmap::from_vec(cov.into_raw(), size).ok_or("bad source")?;
    let mut canvas = Pixmap::new(w + off, h).ok_or("bad canvas")?;
    let mut pb = PathBuilder::new();
    pb.move_to(off as f32, 0.0);
    pb.line_to((w + off) as f32, 0.0);
    pb.line_to(w as f32, h as f32);
    pb.line_to(0.0, h as f32);
    pb.close();
    let shape = pb.finish().ok_or("bad path")?;
    // x' = x + off − SHEAR·y: the photo leans with its frame.
    let paint = Paint { anti_alias: true, shader: Pattern::new(source.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::from_row(1.0, 0.0, -SHEAR, 1.0, off as f32, 0.0)), ..Paint::default() };
    canvas.fill_path(&shape, &paint, FillRule::Winding, Transform::identity(), None);
    // Back to straight alpha for PNG.
    let mut rgba = canvas.take();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let img = image::RgbaImage::from_raw(w + off, h, rgba).ok_or("bad output")?;
    cache::write(&out, |writer| image::DynamicImage::ImageRgba8(img).write_to(writer, image::ImageFormat::Png).map_err(|e| e.to_string()))?;
    let _ = prune(&dir, 400 * 1024 * 1024);
    Ok(out)
}

/// Set when pruning removed fitted images, so the worker forgets where
/// they were (a remembered path to a deleted file would never be redone).
static FIT_PRUNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps a cache directory under `limit` bytes, oldest files first.
/// Returns whether any finished file was removed. Staging files are never
/// counted, and those an encoder may still own ([`cache::is_owned`]) are
/// never removed, however long it has paused (removing one failed its
/// encode's publish, so the picture came late); those left behind by a
/// crash ([`cache::STAGING_STALE`] untouched, no running encoder) are
/// removed whatever the budget, and so is any left
/// [`cache::STAGING_ABANDONED`] untouched, even where its process id now
/// belongs to another process.
fn prune(dir: &Path, limit: u64) -> bool {
    !prune_listed(dir, limit, None).is_empty()
}

/// [`prune`], returning the finished files it removed; `keep` (the file
/// just written, which a clock set back can make the oldest) is never one.
fn prune_listed(dir: &Path, limit: u64, keep: Option<&Path>) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let (modified, path) = (m.modified().ok()?, e.path());
            if cache::is_staging(&path) {
                let age = now.duration_since(modified).unwrap_or_default();
                if age > cache::STAGING_ABANDONED || (age > cache::STAGING_STALE && !cache::is_owned(&path)) {
                    let _ = std::fs::remove_file(&path);
                }
                return None;
            }
            Some((modified, m.len(), path))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= limit {
        return Vec::new();
    }
    files.retain(|f| keep != Some(f.2.as_path()));
    files.sort();
    let mut removed = Vec::new();
    for (_, len, path) in files {
        if total <= limit * 9 / 10 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
            removed.push(path);
        }
    }
    removed
}

/// A copy no larger than the output (physical pixels), so a 6000 px photo
/// isn't kept on the GPU at full size. Small images are used as they are.
pub fn display_copy(path: &Path, w: u32, h: u32) -> Result<PathBuf, String> {
    let out = mandara_config::paths::cache_dir().join("wallpapers").join(cache_key(path, &format!("{w}x{h}")));
    if out.exists() {
        return Ok(out);
    }
    let source = still(path)?;
    let (iw, ih) = image::image_dimensions(&source).map_err(|e| format!("{}: {e}", path.display()))?;
    if iw <= w + w / 4 && ih <= h + h / 4 {
        return Ok(source);
    }
    let img = picture::shrunk(&source, |size| (cover_region(size, w, h), (w, h))).map_err(|e| format!("{}: {e}", source.display()))?;
    save_jpeg(&img, &out, DISPLAY_QUALITY)?;
    Ok(out)
}

// ── Thumbnail cache (background executor) ───────────────────────────────

/// A thumbnail job: `(image, width, height)`; `0 × 0` is the plain
/// picker thumbnail, any other size a slanted slice of that size unless the
/// height carries [`FIT_JOB`], [`PICKER_JOB`] or [`BLUR_JOB`].
pub type Job = (PathBuf, u32, u32);

/// Set on a job's height to ask for a plain [`fit`] picture of
/// `width × (height & !FIT_JOB)` instead of a slanted slice: plugin images
/// (album covers, folder pictures, plugin assets) decoded at their drawn
/// size through the same bounded worker.
pub const FIT_JOB: u32 = 1 << 31;

/// Longest side of a [`fit`] picture (physical px): a plugin can't ask
/// the worker for a huge decode target.
pub const FIT_MAX_SIDE: u32 = 2048;
/// [`fit`] sizes are rounded up to this step, so a plugin choosing odd
/// sizes can't fill the cache with near-identical copies.
pub const FIT_STEP: u32 = 16;
/// Largest picture [`fit`] decodes, read from its header first: about an
/// 8K photo. Anything larger is refused before a byte of pixels is
/// allocated (a tiny, highly compressed file can't expand into gigabytes).
pub const FIT_MAX_SOURCE_PIXELS: u64 = 40_000_000;
pub const FIT_MAX_SOURCE_SIDE: u32 = 12_000;
/// Most bytes the pixels of the one transient full decode behind a [`fit`]
/// may take: the largest allowed picture at 8-bit RGBA (160 MB). The
/// decoder refuses a picture needing more (16-bit colour at that size)
/// before allocating its pixels, whatever its header claimed when it was
/// checked.
pub const FIT_MAX_DECODE_BYTES: u64 = FIT_MAX_SOURCE_PIXELS * 4;
/// Most bytes the decoder may keep beside the pixels while it decodes:
/// a colour profile, text chunks and its own buffers (a PNG drops a
/// profile past it). Counted apart from the pixels, so the two together
/// never pass `FIT_MAX_DECODE_BYTES + FIT_MAX_METADATA_BYTES`.
pub const FIT_MAX_METADATA_BYTES: u64 = 8 * 1024 * 1024;

/// A reader for `path` whose decoder keeps at most `metadata` bytes beside
/// the pixels (a PNG drops a colour profile past it) and refuses a side
/// past [`FIT_MAX_SOURCE_SIDE`].
fn bounded_reader(path: &Path, metadata: u64) -> Result<image::ImageReader<std::io::BufReader<std::fs::File>>, String> {
    Ok(limited(image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| format!("{}: {e}", path.display()))?, metadata))
}

/// `reader` with the limits of [`bounded_reader`].
fn limited<R: std::io::BufRead + std::io::Seek>(mut reader: image::ImageReader<R>, metadata: u64) -> image::ImageReader<R> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(FIT_MAX_SOURCE_SIDE);
    limits.max_image_height = Some(FIT_MAX_SOURCE_SIDE);
    limits.max_alloc = Some(metadata);
    reader.limits(limits);
    reader
}

/// [`open_turned`] for a JPEG or PNG picture held in memory; any other
/// format is refused, and so is a side past `max_side`, both before a pixel
/// is allocated.
pub(crate) fn decode_turned(bytes: &[u8], max_side: u32, room: Room) -> Result<(image::DynamicImage, image::metadata::Orientation), String> {
    use image::ImageDecoder as _;
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    if !matches!(reader.format(), Some(image::ImageFormat::Jpeg | image::ImageFormat::Png)) {
        return Err("not a JPEG or PNG picture".into());
    }
    let png = reader.format() == Some(image::ImageFormat::Png);
    let mut decoder = limited(reader, FIT_MAX_METADATA_BYTES).into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if w.max(h) > max_side {
        return Err(format!("{w} × {h} is more than {max_side} a side"));
    }
    let needed = work(decoder.total_bytes(), png) + bytes.len() as u64;
    if needed > room.all {
        return Err(format!("the picture needs {needed} bytes, more than {}", room.all));
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    Ok((image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?, orientation))
}

/// Decodes `path` within one budget: no side past [`FIT_MAX_SOURCE_SIDE`],
/// at most `metadata` bytes for what the decoder reads before and beside
/// the pixels (a PNG's colour profile and text), and at most `pixels` for
/// the pixels. (The image crate gives a decoder and the pixel buffer each
/// the whole limit, so a large profile could sit beside full-size pixels.)
fn decode_bounded(path: &Path, pixels: u64, metadata: u64) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder as _;
    let failed = |e: image::ImageError| format!("{}: {e}", path.display());
    let decoder = bounded_reader(path, metadata)?.into_decoder().map_err(failed)?;
    let needed = decoder.total_bytes();
    if needed > pixels {
        return Err(format!("{}: the picture needs {needed} bytes, more than {pixels}", path.display()));
    }
    image::DynamicImage::from_decoder(decoder).map_err(failed)
}

/// Why a picture someone chose isn't used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// It takes more room than there is for it.
    TooLarge(String),
    Unusable(String),
}

impl std::fmt::Display for Unfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::TooLarge(why) | Self::Unusable(why)) = self;
        f.write_str(why)
    }
}

impl From<String> for Unfit {
    fn from(why: String) -> Self {
        Self::Unusable(why)
    }
}

/// How much memory decoding one picture may take, in bytes.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Room {
    /// For a file whose decoder holds all of it (all but PNG).
    pub file: u64,
    /// For that and all the decoder works in.
    pub all: u64,
    /// The process has a limit of its own, so a file may take more than it
    /// says it does.
    pub guarded: bool,
}

/// Opens a file of `path` and says how long it is. Asked of what was
/// opened: another may take its name at any moment, and a pipe holds up
/// nobody here.
fn open_regular(path: &Path) -> std::io::Result<(std::fs::File, u64)> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path)?;
    let about = file.metadata()?;
    if about.is_file() { Ok((file, about.len())) } else { Err(std::io::Error::other("not a regular file")) }
}

/// Whether it is an extended WebP. Its header names one size, the frame in
/// it may name a far larger one, and the decoder works out the whole frame
/// before it compares the two.
fn hides_its_size(file: &mut std::fs::File) -> std::io::Result<bool> {
    use std::io::{Read as _, Seek as _};
    let mut head = Vec::with_capacity(16);
    file.by_ref().take(16).read_to_end(&mut head)?;
    file.rewind()?;
    Ok(head.starts_with(b"RIFF") && head.get(8..) == Some(b"WEBPVP8X"))
}

/// Decodes a picture someone chose within `room`, with the way its camera
/// says it is to be turned (turn it once it is small: turning takes a
/// second picture). An animated file gives its first picture; a pipe or a
/// device, which may never end, is refused. No video.
pub(crate) fn open_turned(path: &Path, room: Room) -> Result<(image::DynamicImage, image::metadata::Orientation), Unfit> {
    use image::ImageDecoder as _;
    let too_large = |why: String| Unfit::TooLarge(format!("{}: {why}", path.display()));
    let failed = |e: image::ImageError| match e {
        image::ImageError::Limits(e) => too_large(e.to_string()),
        e => Unfit::Unusable(format!("{}: {e}", path.display())),
    };
    let unread = |e: std::io::Error| format!("{}: {e}", path.display());
    let (mut file, len) = open_regular(path).map_err(unread)?;
    if !room.guarded && hides_its_size(&mut file).map_err(unread)? {
        return Err(too_large("only decoding tells what it takes".into()));
    }
    let file = std::io::BufReader::new(file);
    let reader = match image::ImageFormat::from_path(path) {
        Ok(format) => image::ImageReader::with_format(file, format),
        Err(_) => image::ImageReader::new(file),
    };
    let reader = limited(reader.with_guessed_format().map_err(unread)?, FIT_MAX_METADATA_BYTES);
    let png = reader.format() == Some(image::ImageFormat::Png);
    let held = if png { 0 } else { len };
    // Before the decoder is made: a JPEG's reads the file to its end.
    if held > room.file {
        return Err(too_large(format!("a file of {held} bytes")));
    }
    let mut decoder = reader.into_decoder().map_err(failed)?;
    let needed = decoder.total_bytes();
    if needed > FIT_MAX_DECODE_BYTES || held + work(needed, png) > room.all {
        return Err(too_large(format!("the picture needs {needed} bytes")));
    }
    // Some decoders can't say (or hold broken EXIF): the picture as it is.
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    Ok((image::DynamicImage::from_decoder(decoder).map_err(failed)?, orientation))
}

/// What decoding `needed` bytes of pixels takes at most. A PNG goes row by
/// row into them; a JPEG that comes in passes is worked out in two bytes for
/// each of them first, and the others stay below that.
fn work(needed: u64, png: bool) -> u64 {
    if png { needed } else { needed * 3 }
}

/// Byte budget of the `plugin-images` cache: plugins can draw one picture
/// at several sizes, so the oldest copies go past this.
const FIT_CACHE_BYTES: u64 = 400 * 1024 * 1024;

/// A fit job's size rounded to [`FIT_STEP`] (and clamped).
pub fn fit_size(px: f32) -> u32 {
    let px = if px.is_finite() { px.max(1.0) as u32 } else { 1 };
    px.div_ceil(FIT_STEP).saturating_mul(FIT_STEP).clamp(FIT_STEP, FIT_MAX_SIDE)
}

/// The picture `path` covered to exactly `w × h` ([`cover`]) within
/// [`fit`]'s budget: read row by row when its format allows, else decoded
/// whole ([`decode_bounded`]).
fn covered_bounded(path: &Path, w: u32, h: u32) -> Result<image::DynamicImage, String> {
    let (sw, sh) = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?.into_dimensions().map_err(|e| e.to_string())?;
    if sw > FIT_MAX_SOURCE_SIDE || sh > FIT_MAX_SOURCE_SIDE || u64::from(sw) * u64::from(sh) > FIT_MAX_SOURCE_PIXELS {
        return Err(format!("{}: {sw}×{sh} is too large to show", path.display()));
    }
    let _room = picture::Room::for_picture(path);
    match picture::Rows::streamed(path, false) {
        Ok(Some(rows)) if rows.size() == (sw, sh) => rows.into_fitted(cover_region((sw, sh), w, h), (w, h)).map_err(|e| format!("{}: {e}", path.display())),
        _ => Ok(cover(&decode_bounded(path, FIT_MAX_DECODE_BYTES, FIT_MAX_METADATA_BYTES)?, w, h)),
    }
}

/// `path` cover-cropped to exactly `w × h` (physical px, at most
/// [`FIT_MAX_SIDE`]), cached: PNG when it has transparency, else JPEG.
pub fn fit(path: &Path, w: u32, h: u32) -> Result<PathBuf, String> {
    let (w, h) = (w.clamp(1, FIT_MAX_SIDE), h.clamp(1, FIT_MAX_SIDE));
    let dir = mandara_config::paths::cache_dir().join("plugin-images");
    let key = cache_key(path, &format!("fit{w}x{h}"));
    let (jpeg, png) = (dir.join(&key), dir.join(key.replace(".jpg", ".png")));
    if jpeg.exists() {
        return Ok(jpeg);
    }
    if png.exists() {
        return Ok(png);
    }
    let out = if mandara_media::is_video(path) { cover(&*open_still(path)?, w, h) } else { covered_bounded(path, w, h)? };
    if out.color().has_alpha() {
        use image::ImageEncoder as _;
        let rgba = out.to_rgba8();
        drop(out);
        cache::write(&png, |writer| image::codecs::png::PngEncoder::new(writer).write_image(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8).map_err(|e| e.to_string()))?;
        if prune(&dir, FIT_CACHE_BYTES) {
            FIT_PRUNED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(png)
    } else {
        save_jpeg(&out, &jpeg, THUMB_QUALITY)?;
        if prune(&dir, FIT_CACHE_BYTES) {
            FIT_PRUNED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(jpeg)
    }
}

/// Set on a job's height to ask for a [`picker_image`] of
/// `width × (height & !PICKER_JOB)`: the Rays and Arc pickers' pictures.
pub const PICKER_JOB: u32 = 1 << 30;
/// Set on a job's height to ask for the Arc picker's blurred backdrop
/// ([`picker_backdrop`]; the size is always [`BACKDROP_W`] × [`BACKDROP_H`]).
pub const BLUR_JOB: u32 = 1 << 29;
/// Set with [`PICKER_JOB`]: the picture is framed as the thumbnail frames
/// it ([`Framing::Thumbnail`]), not as the wallpaper ([`Framing::Wallpaper`]).
pub const FRAMED_JOB: u32 = 1 << 28;
/// Longest side of a [`picker_image`] (physical px): a focused ray or the
/// Arc preview on a 4K output fits.
pub const PICKER_MAX_SIDE: u32 = 2048;
/// [`picker_image`] sizes are rounded up to this step, so the cache keys
/// stay stable across tiny size changes.
pub const PICKER_STEP: u32 = 16;
/// Byte budget of the `picker` cache; the oldest copies go past it.
const PICKER_CACHE_BYTES: u64 = 200 * 1024 * 1024;
const PICKER_QUALITY: u8 = 88;
/// The blurred backdrop is this small (the GPU stretches it; the blur hides it).
pub const BACKDROP_W: u32 = 320;
pub const BACKDROP_H: u32 = 200;
const BACKDROP_SIGMA: f32 = 7.0;
/// Counts the prunes that removed picker images. A picker job notes the
/// count at which its file was known to exist (before its cache check, or
/// after its own prune for a file it wrote); a result whose count is older
/// than the worker's when it arrives is not published when a prune since
/// removed its very file (it is left to be asked for again,
/// [`Thumbnails::finish`]). The worker forgets the remembered picker paths
/// those prunes removed, and only those ([`PICKER_PRUNED`]).
static PICKER_PRUNES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The picker files the latest prunes removed, each with the
/// [`PICKER_PRUNES`] count that prune made, oldest first, and the count up
/// to which older ones were let go (past [`MAX_PRUNED_REMEMBERED`]): what a
/// prune removed before that is no longer known, so a picker path from then
/// is treated as removed.
static PICKER_PRUNED: std::sync::Mutex<PrunedFiles> = std::sync::Mutex::new(PrunedFiles { files: std::collections::VecDeque::new(), forgotten: 0 });

/// The picker files prunes removed lately ([`PICKER_PRUNED`]).
struct PrunedFiles {
    files: std::collections::VecDeque<(u64, PathBuf)>,
    forgotten: u64,
}

/// How many removed picker files [`PICKER_PRUNED`] remembers (a prune
/// removes a tenth of the cache's 200 MB, a few hundred files at most).
const MAX_PRUNED_REMEMBERED: usize = 2048;

/// [`prune`] for the picker cache after writing `made` (never removed):
/// counts a prune that removed files in [`PICKER_PRUNES`], records them in
/// [`PICKER_PRUNED`], and returns `made` with the count after it, while
/// `made` is still there. Gone all the same (removed by hand or by another
/// cache cleanup meanwhile), it is a passing failure: asked for again, not
/// reported made.
fn prune_picker(dir: &Path, made: PathBuf) -> Result<(PathBuf, u64), String> {
    let seen = note_picker_pruned(prune_listed(dir, PICKER_CACHE_BYTES, Some(&made)));
    still_there(made, seen)
}

/// `made` with the count `seen`, if its file is still there; else a
/// passing failure ([`Failure::of`]), so the job can be asked for again.
fn still_there(made: PathBuf, seen: u64) -> Result<(PathBuf, u64), String> {
    if made.exists() {
        Ok((made, seen))
    } else {
        Err(cache::failed(format!("{} was removed as it was saved", made.display())))
    }
}

/// Records picker files a prune `removed` (counting it), and returns the
/// [`PICKER_PRUNES`] count after it.
fn note_picker_pruned(removed: Vec<PathBuf>) -> u64 {
    use std::sync::atomic::Ordering::SeqCst;
    if removed.is_empty() {
        return PICKER_PRUNES.load(SeqCst);
    }
    // Removed first, then recorded and counted together: a job that read
    // the count before a removal sees it change, and finds what it removed.
    let mut pruned = PICKER_PRUNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let count = PICKER_PRUNES.load(SeqCst) + 1;
    pruned.files.extend(removed.into_iter().map(|path| (count, path)));
    while pruned.files.len() > MAX_PRUNED_REMEMBERED {
        if let Some((n, _)) = pruned.files.pop_front() {
            pruned.forgotten = pruned.forgotten.max(n);
        }
    }
    PICKER_PRUNES.store(count, SeqCst);
    count
}

/// Lets go of the record of removed picker files when the picker lets go
/// of its pictures (one picker is open at a time, and only it asks for
/// picker pictures). What was in it is no longer known: a result found
/// before now is treated as removed ([`picker_pruned_since`]), so it is
/// asked for again instead of trusted.
fn release_picker_pruned() {
    let mut pruned = PICKER_PRUNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    pruned.files.clear();
    pruned.files.shrink_to_fit();
    pruned.forgotten = PICKER_PRUNES.load(std::sync::atomic::Ordering::SeqCst);
}

/// Whether a prune removed the picker file at `path` lately (it may have
/// been made again since).
fn picker_was_pruned(path: &Path) -> bool {
    let pruned = PICKER_PRUNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    pruned.files.iter().any(|(_, p)| p == path)
}

/// The picker files prunes removed after the [`PICKER_PRUNES`] count
/// `since`; `None` when some of them are no longer known (all may be gone).
fn picker_pruned_since(since: u64) -> Option<Vec<PathBuf>> {
    let pruned = PICKER_PRUNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    (since >= pruned.forgotten).then(|| pruned.files.iter().filter(|(n, _)| *n > since).map(|(_, p)| p.clone()).collect())
}

/// A picker image size (logical px × `scale`) rounded up to [`PICKER_STEP`],
/// both sides shrunk together to at most [`PICKER_MAX_SIDE`].
pub fn picker_size(w: f32, h: f32, scale: f32) -> (u32, u32) {
    let (w, h) = ((w * scale).max(1.0), (h * scale).max(1.0));
    let shrink = (PICKER_MAX_SIDE as f32 / w.max(h)).min(1.0);
    let step = |v: f32| (((v * shrink).ceil() as u32).div_ceil(PICKER_STEP) * PICKER_STEP).clamp(PICKER_STEP, PICKER_MAX_SIDE);
    (step(w), step(h))
}

/// Whether the picker thumbnail ([`THUMB_W`] × [`THUMB_H`]) holds enough
/// pixels for a `w × h` cover crop of it.
fn thumbnail_covers(w: u32, h: u32) -> bool {
    if u64::from(w) * u64::from(THUMB_H) <= u64::from(h) * u64::from(THUMB_W) { h <= THUMB_H } else { w <= THUMB_W }
}

/// What part of a wallpaper a [`picker_image`] shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Framing {
    /// The wallpaper cover-cropped to the picture's shape (Arc's cards).
    Wallpaper,
    /// What the thumbnail shows when drawn covering the picture's box (the
    /// wallpaper's [`THUMB_W`]:[`THUMB_H`] middle, cropped again): the
    /// thumbnail stands in for the picture while it is made, and the two
    /// cross-fade without the framing jumping (Rays' focused ray, Arc's
    /// preview).
    Thumbnail,
}

/// `path` cover-cropped to `w × h` (physical px, at most
/// [`PICKER_MAX_SIDE`]) as `framing` says, for the Rays and Arc pickers,
/// cached as JPEG under `~/.cache/mandara/picker`: made from the cached
/// thumbnail when that has the pixels and frames it the same, else decoded
/// from the wallpaper once.
pub fn picker_image(path: &Path, w: u32, h: u32, framing: Framing) -> Result<PathBuf, String> {
    picker_image_in(path, w, h, framing, &mandara_config::paths::cache_dir())
}

/// [`picker_image`] with the cache under `cache`.
pub fn picker_image_in(path: &Path, w: u32, h: u32, framing: Framing, cache: &Path) -> Result<PathBuf, String> {
    picker_image_counted(path, w, h, framing, cache).map(|(out, _)| out)
}

/// [`picker_image_in`] and the [`PICKER_PRUNES`] count at which its file
/// was known to exist.
fn picker_image_counted(path: &Path, w: u32, h: u32, framing: Framing, cache: &Path) -> Result<(PathBuf, u64), String> {
    let (w, h) = (w.clamp(1, PICKER_MAX_SIDE), h.clamp(1, PICKER_MAX_SIDE));
    let dir = cache.join("picker");
    let tag = match framing {
        Framing::Wallpaper => "pickw",
        Framing::Thumbnail => "pickt",
    };
    let out = dir.join(cache_key(path, &format!("{tag}{w}x{h}")));
    let seen = PICKER_PRUNES.load(std::sync::atomic::Ordering::SeqCst);
    if out.exists() {
        return Ok((out, seen));
    }
    // From the thumbnail only when the result is the same picture: framed
    // as the thumbnail, it always is (given the pixels); framed as the
    // wallpaper, only when the thumbnail cut nothing away it shows.
    let from_thumbnail = match framing {
        Framing::Thumbnail => thumbnail_covers(w, h),
        Framing::Wallpaper => thumbnail_serves(path, w, h),
    };
    let img = if from_thumbnail {
        let thumb = decoded_thumbnail(path, cache)?;
        cover(&thumb, w, h)
    } else {
        let part = still_part(path, |size| {
            let region = match framing {
                Framing::Thumbnail => thumbnail_framed_region(size, w, h),
                Framing::Wallpaper => cover_region(size, w, h),
            };
            (region, (w, h))
        });
        match part {
            Ok(img) => img,
            // A video native decoding can't read yet: its first frame at
            // this size, framed as the wallpaper, or as the thumbnail (the
            // middle of a frame of the thumbnail's shape that covers this
            // size: as sharp, never the small thumbnail scaled up).
            Err(e) => match framing {
                Framing::Wallpaper => video_frame(path, (w, h), w, h, e)?,
                Framing::Thumbnail => video_frame(path, thumbnail_shaped_cover(w, h), w, h, e)?,
            },
        }
    };
    save_jpeg(&img, &out, PICKER_QUALITY)?;
    // The newest file: its own prune removes older ones, never it.
    prune_picker(&dir, out)
}

/// The Arc picker's backdrop: `path`'s thumbnail shrunk to [`BACKDROP_W`] ×
/// [`BACKDROP_H`] and heavily blurred, cached under `~/.cache/mandara/picker`.
pub fn picker_backdrop(path: &Path) -> Result<PathBuf, String> {
    picker_backdrop_in(path, &mandara_config::paths::cache_dir())
}

/// [`picker_backdrop`] with the cache under `cache`.
pub fn picker_backdrop_in(path: &Path, cache: &Path) -> Result<PathBuf, String> {
    picker_backdrop_counted(path, cache).map(|(out, _)| out)
}

/// [`picker_backdrop_in`] and the [`PICKER_PRUNES`] count at which its file
/// was known to exist.
fn picker_backdrop_counted(path: &Path, cache: &Path) -> Result<(PathBuf, u64), String> {
    let dir = cache.join("picker");
    let out = dir.join(cache_key(path, &format!("blur{BACKDROP_W}x{BACKDROP_H}")));
    let seen = PICKER_PRUNES.load(std::sync::atomic::Ordering::SeqCst);
    if out.exists() {
        return Ok((out, seen));
    }
    let src = decoded_thumbnail(path, cache)?;
    let small = cover(&src, BACKDROP_W, BACKDROP_H).to_rgb8();
    drop(src);
    let blurred = image::imageops::blur(&small, BACKDROP_SIGMA);
    drop(small);
    save_jpeg(&image::DynamicImage::ImageRgb8(blurred), &out, PICKER_QUALITY)?;
    prune_picker(&dir, out)
}

/// Most thumbnail decodes in flight at once. Jobs run on GPUI's shared
/// background executor (no dedicated threads); the cap bounds the transient
/// memory of full-size decodes (a 4K JPEG decodes to ~33 MB).
const MAX_THUMB_JOBS: usize = 3;
/// Thumbnails waiting to be made; a page that asks for more drops the
/// least important ones (they are asked for again when shown).
const MAX_QUEUED_THUMBS: usize = 256;
/// Finished and failed thumbnails remembered before the lists start over.
const MAX_REMEMBERED_THUMBS: usize = 4096;
/// Tries of a job that failed for a passing reason (its cache file could
/// not be written: a full disk) before it counts as failed, for
/// [`PASSING_REST`] or until [`Thumbnails::retry_passing`] (the picker
/// opening again).
const MAX_PASSING_TRIES: u8 = 3;
/// How long a job that failed for a passing reason waits before it is
/// tried again when next asked for (not straight away: a full disk would
/// redo every visible picture back to back).
const PASSING_RETRY_AFTER: Duration = Duration::from_secs(2);
/// How long a job that used up its tries counts as failed before it may be
/// tried again (anywhere it is shown: the picker, Studio).
const PASSING_REST: Duration = Duration::from_secs(60);

/// Why a job made nothing.
#[derive(Debug)]
enum Failure {
    /// The wallpaper itself can't be read (gone, or not a picture): asking
    /// again would fail again, until it changes.
    Lasting(String),
    /// The picture was made but its cache file could not be written (a
    /// full disk, a read-only cache): worth another try.
    Passing(String),
}

impl Failure {
    /// Tells a job's error apart: passing when saving the picture failed
    /// ([`cache::write`]'s errors), lasting when the wallpaper could not be
    /// read or decoded (it fails the same way every time, so it is decoded
    /// once, not once per try).
    fn of(err: String) -> Self {
        if cache::is_write_failure(&err) { Failure::Passing(err) } else { Failure::Lasting(err) }
    }
}

/// A job looked up by a borrowed path ([`Thumbnails::get_at`]): the maps
/// are keyed by owned jobs, and building one per lookup copied the path
/// for every picture of every frame.
trait JobKey {
    fn parts(&self) -> (&Path, u32, u32);
}

impl JobKey for Job {
    fn parts(&self) -> (&Path, u32, u32) {
        (&self.0, self.1, self.2)
    }
}

impl JobKey for (&Path, u32, u32) {
    fn parts(&self) -> (&Path, u32, u32) {
        *self
    }
}

impl<'a> std::borrow::Borrow<dyn JobKey + 'a> for Job {
    fn borrow(&self) -> &(dyn JobKey + 'a) {
        self
    }
}

/// Hashes like [`Job`] does (a tuple hashes its fields in order, and a
/// `PathBuf` as its `Path`), as `Borrow` requires.
impl Hash for dyn JobKey + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let (path, w, h) = self.parts();
        path.hash(state);
        w.hash(state);
        h.hash(state);
    }
}

impl PartialEq for dyn JobKey + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for dyn JobKey + '_ {}

/// A waiting job; `window` marks one the picker asked for for the
/// wallpapers around its focus, dropped while still waiting once the focus
/// moved on ([`Thumbnails::request_window`]).
struct Queued {
    job: Job,
    window: bool,
}

#[derive(Default)]
pub struct Thumbnails {
    ready: HashMap<Job, PathBuf>,
    /// Jobs that can't be made ([`Failure::Lasting`]).
    failed: HashSet<Job>,
    /// Jobs that failed for a passing reason: how often in a row, and when
    /// last ([`MAX_PASSING_TRIES`], [`PASSING_RETRY_AFTER`], [`PASSING_REST`]).
    passing: HashMap<Job, (u8, Instant)>,
    requested: HashSet<Job>,
    /// Waiting jobs; the most important is last (popped first).
    queue: Vec<Queued>,
    in_flight: usize,
    /// The [`PICKER_PRUNES`] count the remembered picker paths are from.
    picker_prunes: u64,
}

/// A finished job: the file, and for a picker image the [`PICKER_PRUNES`]
/// count at which it was known to exist.
type Made = (PathBuf, Option<u64>);

impl Thumbnails {
    pub fn get(&self, path: &Path) -> Option<&PathBuf> {
        self.get_at(path, 0, 0)
    }

    pub fn failed(&self, path: &Path) -> bool {
        self.failed_at(path, 0, 0)
    }

    pub fn get_job(&self, job: &Job) -> Option<&PathBuf> {
        self.ready.get(job)
    }

    /// Whether `job` failed (an unreadable or corrupt file, or one whose
    /// picture could not be made in all its tries).
    pub fn failed_job(&self, job: &Job) -> bool {
        self.failed_at(&job.0, job.1, job.2)
    }

    /// [`Self::get_job`] without an owned job.
    pub fn get_at(&self, path: &Path, w: u32, h: u32) -> Option<&PathBuf> {
        self.ready.get(&(path, w, h) as &dyn JobKey)
    }

    /// [`Self::failed_job`] without an owned job.
    pub fn failed_at(&self, path: &Path, w: u32, h: u32) -> bool {
        let key = &(path, w, h) as &dyn JobKey;
        self.failed.contains(key) || (!self.passing.is_empty() && self.passing.get(key).is_some_and(|&(tries, at)| tries >= MAX_PASSING_TRIES && at.elapsed() < PASSING_REST))
    }

    /// Whether `job` is not to be asked for now: made, failed, or failed
    /// for a passing reason too recently ([`PASSING_RETRY_AFTER`]).
    fn settled(&self, job: &Job) -> bool {
        self.ready.contains_key(job) || self.failed_job(job) || (!self.passing.is_empty() && self.passing.get(job).is_some_and(|&(_, at)| at.elapsed() < PASSING_RETRY_AFTER))
    }

    /// When the earliest of `jobs` that failed for a passing reason may be
    /// asked for again: [`PASSING_RETRY_AFTER`] after its last failure, or
    /// [`PASSING_REST`] once its tries are used up. `None` when none waits.
    pub fn next_retry(&self, jobs: &[Job]) -> Option<Instant> {
        if self.passing.is_empty() {
            return None;
        }
        // A wait already over needs no wake-up: the request it comes with
        // asks for the job (and while that runs, nothing is to wake for).
        let now = Instant::now();
        jobs.iter()
            .filter_map(|job| self.passing.get(job))
            .map(|&(tries, at)| at + if tries >= MAX_PASSING_TRIES { PASSING_REST } else { PASSING_RETRY_AFTER })
            .filter(|&when| when > now)
            .min()
    }

    /// Lets the jobs that failed for a passing reason be tried again (from
    /// the start of their tries): the picker opening asks for them anew.
    pub fn retry_passing(&mut self) {
        self.passing.clear();
        self.passing.shrink_to_fit();
    }

    /// Forgets every result for `path` (it changed: a video was converted),
    /// so the next request makes it again.
    pub fn forget(&mut self, path: &Path) {
        self.ready.retain(|job, _| job.0 != path);
        self.failed.retain(|job| job.0 != path);
        self.passing.retain(|job, _| job.0 != path);
    }

    /// Queues plain thumbnails (most important last).
    pub fn request(&mut self, paths: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        self.request_jobs(paths.into_iter().map(|p| (p, 0, 0)), cx);
    }

    /// Queues jobs (most important last: jobs are taken from the end).
    pub fn request_jobs(&mut self, jobs: impl IntoIterator<Item = Job>, cx: &mut Context<Self>) {
        self.enqueue(jobs, false);
        self.pump(cx);
    }

    /// The picker's jobs for the wallpapers around its focus (most
    /// important last). They replace its previous window: whatever of that
    /// is still waiting and not asked for again is dropped (an arrow held
    /// through fifty wallpapers queued a large picture for each, all made
    /// after it was let go). Jobs already running finish.
    pub fn request_window(&mut self, jobs: Vec<Job>, cx: &mut Context<Self>) {
        self.drop_stale_window(&jobs);
        self.enqueue(jobs, true);
        self.pump(cx);
    }

    /// Drops the waiting window jobs that `wanted` does not ask for again.
    fn drop_stale_window(&mut self, wanted: &[Job]) {
        if !self.queue.iter().any(|q| q.window) {
            return;
        }
        let wanted: HashSet<&Job> = wanted.iter().collect();
        let requested = &mut self.requested;
        self.queue.retain(|q| {
            let keep = !q.window || wanted.contains(&q.job);
            if !keep {
                requested.remove(&q.job);
            }
            keep
        });
    }

    fn enqueue(&mut self, jobs: impl IntoIterator<Item = Job>, window: bool) {
        for job in jobs {
            if self.settled(&job) {
                continue;
            }
            if !self.requested.contains(&job) {
                self.requested.insert(job.clone());
                self.queue.push(Queued { job, window });
                // Bounded: past the limit the least important waiting job
                // (the front: the most important is last) is dropped.
                if self.queue.len() > MAX_QUEUED_THUMBS {
                    let dropped = self.queue.remove(0);
                    self.requested.remove(&dropped.job);
                }
            } else if let Some(i) = self.queue.iter().position(|q| q.job == job) {
                // Re-prioritise something already queued; a request from
                // outside the picker's window keeps it for good.
                let mut queued = self.queue.remove(i);
                queued.window &= window;
                self.queue.push(queued);
            }
        }
    }

    /// Records a finished job, the picker cache's prune count being
    /// `prunes`. When that count moved, the remembered picker paths the
    /// prunes since removed are forgotten (made again when next asked for),
    /// and only those: what they spared stays shown. A picker result whose
    /// very file a prune removed since it was found or written is not
    /// published: the job can be asked for again. Returns a published picker
    /// image's path, and whether its file was removed and made again since
    /// it was last remembered (what GPUI holds for it is from the removed
    /// file then).
    fn finish(&mut self, job: Job, result: Result<Made, Failure>, prunes: u64) -> Option<(&Path, bool)> {
        self.requested.remove(&job);
        // The maps only remember where cached files are: past a bound they
        // start over (the files stay on disk).
        if self.ready.len() >= MAX_REMEMBERED_THUMBS {
            self.ready = HashMap::new();
        }
        if self.failed.len() >= MAX_REMEMBERED_THUMBS {
            self.failed = HashSet::new();
        }
        if self.passing.len() >= MAX_REMEMBERED_THUMBS {
            self.passing = HashMap::new();
        }
        let picker = |job: &Job| job.2 & (PICKER_JOB | BLUR_JOB) != 0;
        if self.picker_prunes != prunes {
            match picker_pruned_since(self.picker_prunes) {
                Some(removed) => {
                    let removed: HashSet<&Path> = removed.iter().map(PathBuf::as_path).collect();
                    self.ready.retain(|job, made| !picker(job) || !removed.contains(made.as_path()));
                }
                // Not known which: all of them.
                None => self.ready.retain(|job, _| !picker(job)),
            }
            self.picker_prunes = prunes;
        }
        match result {
            Ok((made, Some(seen))) => {
                self.passing.remove(&job);
                // Removed by a prune since it was found or written: not
                // published (asked for again). Made again after a prune
                // removed it: published, and said so.
                let stale = seen != prunes && picker_pruned_since(seen).is_none_or(|removed| removed.contains(&made));
                if stale {
                    return None;
                }
                let remade = picker_was_pruned(&made);
                let path = self.ready.entry(job).insert_entry(made).into_mut();
                Some((path.as_path(), remade))
            }
            Ok((made, None)) => {
                self.passing.remove(&job);
                self.ready.insert(job, made);
                None
            }
            Err(Failure::Lasting(err)) => {
                tracing::debug!("thumbnail: {err}");
                self.passing.remove(&job);
                self.failed.insert(job);
                None
            }
            Err(Failure::Passing(err)) => {
                // Asked for again when next wanted, up to its tries.
                tracing::debug!("thumbnail (will retry): {err}");
                let (tries, at) = self.passing.entry(job).or_insert((0, Instant::now()));
                // A job past its rest starts its tries over.
                *tries = if *tries >= MAX_PASSING_TRIES { 1 } else { *tries + 1 };
                *at = Instant::now();
                None
            }
        }
    }

    /// Starts queued jobs up to [`MAX_THUMB_JOBS`].
    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.in_flight < MAX_THUMB_JOBS {
            let Some(Queued { job, .. }) = self.queue.pop() else { break };
            self.in_flight += 1;
            let work = job.clone();
            let task = cx.background_executor().spawn(async move {
                let plain = |made: Result<PathBuf, String>| made.map(|p| (p, None));
                let counted = |made: Result<(PathBuf, u64), String>| made.map(|(p, seen)| (p, Some(seen)));
                if work.1 == 0 {
                    plain(thumbnail(&work.0))
                } else if work.2 & FIT_JOB != 0 {
                    plain(fit(&work.0, work.1, work.2 & !FIT_JOB))
                } else if work.2 & PICKER_JOB != 0 {
                    let framing = if work.2 & FRAMED_JOB != 0 { Framing::Thumbnail } else { Framing::Wallpaper };
                    counted(picker_image_counted(&work.0, work.1, work.2 & !(PICKER_JOB | FRAMED_JOB), framing, &mandara_config::paths::cache_dir()))
                } else if work.2 & BLUR_JOB != 0 {
                    counted(picker_backdrop_counted(&work.0, &mandara_config::paths::cache_dir()))
                } else {
                    plain(slant(&work.0, work.1, work.2))
                }
                .map_err(Failure::of)
            });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |t, cx| {
                    t.in_flight -= 1;
                    // Fitted images may have been pruned: they are made again
                    // when next asked for (a cheap check when the file stayed).
                    if FIT_PRUNED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                        t.ready.retain(|job, _| job.2 & FIT_JOB == 0);
                    }
                    match t.finish(job, result, PICKER_PRUNES.load(std::sync::atomic::Ordering::SeqCst)) {
                        // Made again after a prune removed it: anything GPUI
                        // holds for it (a failed load, or one still pending
                        // from while the file was gone) is from the removed
                        // file, so it goes, as for a repaired thumbnail.
                        Some((path, true)) => crate::image_cache::forget_path(path, cx),
                        // The same path may have been drawn while its file was
                        // gone: a failed load must not stick to the new file.
                        Some((path, false)) => {
                            crate::image_cache::forget_failed(path, cx);
                        }
                        None => {}
                    }
                    // A thumbnail a job made again from its original: what
                    // GPUI holds for it (a failed load, or one still reading
                    // the damaged file) is dropped, so it loads the new file.
                    for thumb in take_repaired_thumbnails() {
                        crate::image_cache::forget_path(&thumb, cx);
                    }
                    t.pump(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        if self.queue.is_empty() {
            self.queue.shrink_to_fit();
        }
    }
}

#[derive(Clone)]
struct GlobalThumbnails(Entity<Thumbnails>);
impl Global for GlobalThumbnails {}

pub fn thumbnails(cx: &mut App) -> Entity<Thumbnails> {
    if let Some(g) = cx.try_global::<GlobalThumbnails>() {
        return g.0.clone();
    }
    let entity = cx.new(|_| Thumbnails::default());
    cx.set_global(GlobalThumbnails(entity.clone()));
    entity
}

/// Sets the wallpaper (the theme follows it when "match colors" is on —
/// see [`reconcile_theme`]).
pub fn apply(path: PathBuf, cx: &mut App) {
    crate::plugins::external::live::stop_all(cx);
    update_config(cx, |c| c.wallpaper.path = Some(path.clone()));
    // A video still converting for another choice is no longer wanted. Asked
    // once the config holds `path`, so the clip it replaced isn't in use.
    crate::wallpaper_convert::applied(&path, cx);
}

/// Keeps the theme source consistent with `wallpaper.match_colors`:
/// on → Material You colors from the current wallpaper (remembering the
/// catalog theme it replaced); off → back to that theme. Returns `true` if
/// it changed anything.
pub fn reconcile_theme(c: &mut mandara_config::ShellConfig) -> bool {
    let Some(source) = theme_after(c) else { return false };
    if let (ThemeSource::Preset { preset }, ThemeSource::Wallpaper { .. }) = (&c.theme.source, &source) {
        c.theme.last_preset = Some(preset.clone());
    }
    c.theme.source = source;
    true
}

/// The source [`reconcile_theme`] gives the colours, when it isn't theirs
/// already. It copies nothing until then: every settings change asks.
fn theme_after(c: &mandara_config::ShellConfig) -> Option<ThemeSource> {
    // The colours follow the image on screen: the light / dark variant
    // when one is set, else the main wallpaper.
    let shown = || mandara_config::desktop::effective_wallpaper(c.wallpaper.path.as_ref(), &c.wallpaper.variants, None, c.theme.mode.is_dark());
    match (&c.theme.source, c.wallpaper.match_colors) {
        // A new wallpaper keeps the scheme style; the seed choice resets.
        (ThemeSource::Wallpaper { path, variant, .. }, true) => {
            shown().filter(|wp| path != wp).map(|path| ThemeSource::Wallpaper { path, variant: *variant, seed: 0 })
        }
        (_, true) => shown().map(|path| ThemeSource::Wallpaper { path, variant: SchemeVariant::default(), seed: 0 }),
        (ThemeSource::Wallpaper { .. }, false) => {
            let preset = c.theme.last_preset.clone().unwrap_or_else(|| mandara_theme::DEFAULT_THEME.to_string());
            Some(ThemeSource::Preset { preset })
        }
        (_, false) => None,
    }
}

/// Watches the config and applies [`reconcile_theme`] (shell process).
pub fn init_theme_sync(cx: &mut App) {
    let store = config(cx);
    let sync = |cx: &mut App| {
        if theme_after(config(cx).read(cx).get()).is_some() {
            update_config(cx, |c| {
                reconcile_theme(c);
            });
        }
    };
    sync(cx);
    cx.observe(&store, move |_, cx| sync(cx)).detach();
}

/// A window matching `covers` is on output `monitor`'s active workspace /
/// tags.
fn window_on(monitor: &str, cx: &App, covers: impl Fn(&mandara_compositor::ClientInfo) -> bool) -> bool {
    let Some(hub) = cx.try_global::<crate::hub::GlobalHub>().map(|g| g.0.clone()) else { return false };
    let hub = hub.read(cx);
    let navigation = hub.navigation.get(monitor);
    hub.clients.iter().any(|c| c.monitor == monitor && covers(c) && navigation.is_some_and(|n| n.contains_active(&c.tags)))
}

/// No tiled or fullscreen window covers output `monitor`'s active
/// workspace / tags (so the desktop, and its audio ring, can be seen).
pub(crate) fn desktop_visible(monitor: &str, cx: &App) -> bool {
    !window_on(monitor, cx, |c| c.fullscreen || !c.floating)
}

/// A fullscreen window is on output `monitor`'s active workspace / tags.
pub(crate) fn fullscreen_on(monitor: &str, cx: &App) -> bool {
    window_on(monitor, cx, |c| c.fullscreen)
}

/// A player is playing something with a title.
pub(crate) fn music_playing(cx: &App) -> bool {
    cx.try_global::<crate::hub::GlobalHub>()
        .is_some_and(|g| g.0.read(cx).media.as_ref().is_some_and(|m| m.status == mandara_services::PlaybackStatus::Playing && !m.title.is_empty()))
}

/// Any audio is playing right now — either an MPRIS media track or an active
/// desktop sound stream (Steam games, browsers, voices).
pub(crate) fn audio_playing(cx: &App) -> bool {
    music_playing(cx)
        || cx.try_global::<crate::hub::GlobalHub>().is_some_and(|g| {
            let h = g.0.read(cx);
            h.audio.playback_active && !h.audio.all_muted
        })
}

// ── Background surface ───────────────────────────────────────────────────

/// Changes only when live wallpaper ownership changes.
#[derive(Default)]
pub struct LiveRevision(u64);
impl gpui::Global for LiveRevision {}

pub(crate) fn live_changed(cx: &mut App) {
    let revision = cx.default_global::<LiveRevision>();
    revision.0 = revision.0.wrapping_add(1);
}

/// Whether a renderer owns this output's wallpaper right now.
pub fn live_on(output: &str) -> bool {
    crate::plugins::external::live::covers(output)
}

/// Painted visualizers listen to the spectrum: one is painted, sound plays,
/// and the desktop is in sight, or widgets keep animating while covered
/// ([`crate::backdrop::live_while_covered`], the rule the widget scene shows
/// them by). The depth clock's ring follows the same rule ([`ring_listens`]).
fn visualizers_listen(cfg: &mandara_config::ShellConfig, audio: impl FnOnce() -> bool, visible: impl FnOnce() -> bool, held: impl FnOnce() -> bool) -> bool {
    cfg.desktop.widgets.painted().any(|w| matches!(w.kind, mandara_config::desktop_widgets::WidgetKind::Visualizer(_)))
        && audio()
        && (visible() || crate::backdrop::live_while_covered(cfg, held))
}

/// The depth clock's audio ring listens to the spectrum: the clock is
/// `shown`, the ring is on, sound plays, and the desktop is in sight, or
/// widgets keep animating while covered
/// ([`crate::backdrop::live_while_covered`], as the software renderer's
/// ring does). Every caller says whether its clock shows, so no path keeps
/// the tap open for a ring that isn't drawn.
fn ring_listens(cfg: &mandara_config::ShellConfig, shown: bool, audio: impl FnOnce() -> bool, visible: impl FnOnce() -> bool, held: impl FnOnce() -> bool) -> bool {
    shown && cfg.wallpaper.audio_ring && audio() && (visible() || crate::backdrop::live_while_covered(cfg, held))
}

fn clock_visible(cfg: &mandara_config::ShellConfig, monitor: Option<&str>, editing: bool, enabled: bool) -> bool {
    cfg.wallpaper.enabled && cfg.wallpaper.desktop_clock && enabled
        && (!cfg.desktop.widgets.hidden || editing)
        && cfg.desktop.widgets.depth_clock().is_none_or(|(widget, _)| widget.place.displays.is_empty()
            || monitor.is_some_and(|monitor| widget.place.displays.iter().any(|display| display.eq_ignore_ascii_case(monitor))))
}

/// Whether a load completion still owns the view: same generation and path.
fn load_still_current(load_gen: u64, token: u64, target: Option<&Path>, source: &Path) -> bool {
    load_gen == token && target == Some(source)
}

pub struct WallpaperView {
    config: Entity<ConfigStore>,
    /// Output this background belongs to (for "is the desktop visible").
    monitor: Option<String>,
    /// The configured source path being shown (or being prepared).
    target: Option<PathBuf>,
    current: Option<PathBuf>,
    previous: Option<PathBuf>,
    /// Pixel sizes of the shown images and the fill they were prepared for.
    current_size: (u32, u32),
    previous_size: (u32, u32),
    fill: mandara_config::desktop::WallpaperFill,
    since: Instant,
    /// Wallpaper changes so far (varies each transition's seams and
    /// shards) and where the running one started (Ripple, Shatter).
    changes: u32,
    origin: Option<[f32; 2]>,
    /// Last effect that started (random no-repeat).
    last_transition: Option<mandara_config::desktop::WallpaperTransition>,
    /// Length of the transition that started with [`Self::last_transition`]
    /// (slideshow-owned length or desktop `crossfade_ms`).
    active_crossfade_ms: u64,
    /// Bumped on every [`Self::load`]; completions must match so a stale
    /// same-path job (e.g. fill change) cannot overwrite a newer look.
    load_gen: u64,
    /// When true, this GPUI wallpaper is only a fill under a live scene and
    /// must not steal desktop clicks (the live surface or software canvas owns them).
    /// Otherwise we take right-clicks for the desktop menu — the software
    /// wallpaper canvas is not running when this view exists.
    pass_clicks: bool,
    /// Small copy of the shown wallpaper: picks the clock's ink.
    tone: Option<Arc<image::RgbImage>>,
    /// A change's images for the transition shader, until the next frame
    /// starts playing them, and the transition playing (or, to keep Sketch's
    /// outline, resting on its last frame).
    frames: Option<(crate::wallpaper_shader::Frames, bool)>,
    player: Option<crate::wallpaper_shader::Shared>,
    /// Depth layer 3: the subject cut-out over the clock (and the one
    /// fading out).
    masks: Entity<crate::depth::DepthMasks>,
    cutout: Option<Cutout>,
    retired: Option<Cutout>,
    cutout_key: Option<(PathBuf, PathBuf, u64)>,
    stale_images: Vec<Arc<gpui::RenderImage>>,
    /// Audio ring: spectrum while music plays and the desktop shows.
    tap: std::rc::Rc<std::cell::RefCell<crate::plugins::panel_fx::SpectrumTap>>,
    ring: f32,
    ring_at: Instant,
    /// Date pill text, rebuilt once a minute or when its language, digits or
    /// calendar change.
    date: Option<((i64, crate::desktop::DepthText), crate::desktop::DateLine)>,
    /// Wallpaper-plane widgets when this GPUI layer is the desktop (the
    /// software canvas is off). Cards stay on their own surfaces.
    painted: painted::Host,
}

/// A layer-3 image with its fade.
struct Cutout {
    /// The subject's pixels, cropped to its bounding box.
    image: Arc<gpui::RenderImage>,
    /// Full displayed image size and the crop within it (for placement).
    full: (u32, u32),
    crop: (u32, u32, u32, u32),
    /// Small aligned alpha: how much of the clock the subject covers.
    map: Arc<image::GrayImage>,
    at: Instant,
    fade: Duration,
}

impl Cutout {
    fn progress(&self) -> f32 {
        let t = (self.at.elapsed().as_secs_f32() / self.fade.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

impl WallpaperView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_monitor(None, cx)
    }

    /// The background for output `monitor`.
    pub fn on_monitor(monitor: String, cx: &mut Context<Self>) -> Self {
        Self::with_monitor(Some(monitor), cx)
    }

    fn with_monitor(monitor: Option<String>, cx: &mut Context<Self>) -> Self {
        let config = config(cx);
        cx.observe(&config, |_, _, cx| cx.notify()).detach();
        let masks = crate::depth::masks(cx);
        cx.observe(&masks, |_, _, cx| cx.notify()).detach();
        if let Some(hub) = cx.try_global::<crate::hub::GlobalHub>().map(|g| g.0.clone()) {
            let mut seen = (music_playing(cx), audio_playing(cx));
            cx.observe(&hub, move |_, _, cx| {
                let next = (music_playing(cx), audio_playing(cx));
                if next != std::mem::replace(&mut seen, next) {
                    cx.notify();
                }
            })
            .detach();
        }
        let now = Instant::now();
        Self {
            config,
            monitor,
            target: None,
            current: None,
            previous: None,
            current_size: (0, 0),
            previous_size: (0, 0),
            fill: mandara_config::desktop::WallpaperFill::default(),
            since: now,
            changes: 0,
            origin: None,
            last_transition: None,
            active_crossfade_ms: mandara_config::defaults::WALLPAPER_CROSSFADE_MS,
            load_gen: 0,
            pass_clicks: false,
            tone: None,
            frames: None,
            player: None,
            masks,
            cutout: None,
            retired: None,
            cutout_key: None,
            stale_images: Vec::new(),
            tap: Default::default(),
            ring: 0.0,
            ring_at: now,
            date: None,
            painted: painted::Host::default(),
        }
    }

    /// Prepares a display-sized copy off the UI thread, then crossfades.
    /// A transition the shader draws also gets the outgoing and incoming
    /// images at output size (and Sketch's helper image) from the same job.
    fn load(&mut self, path: PathBuf, size: (u32, u32), fill: mandara_config::desktop::WallpaperFill, cx: &mut Context<Self>) {
        use crate::wallpaper_shader as shader;
        self.fill = fill;
        self.target = Some(path.clone());
        let cfg = self.config.read(cx).get();
        let reduced = cfg.motion.reduced(mandara_core::spring::system_reduced_motion());
        let (picked, crossfade_ms) = crate::slideshow::change_look(&cfg.wallpaper, self.last_transition, crate::slideshow::seed(), cx);
        self.load_gen = self.load_gen.wrapping_add(1);
        let token = self.load_gen;
        let kind = shader::effective(picked, reduced);
        // The shader needs the image shown now (a first wallpaper has none).
        let old = self.current.clone().filter(|_| shader::uses_shader(kind));
        let fill_color = crate::wallpaper_fill::fill_color(&cfg.wallpaper.fill_color);
        let sketch = (kind == mandara_config::desktop::WallpaperTransition::Sketch).then(|| {
            let sk = &cfg.wallpaper.sketch;
            let accent = mandara_core::theme_entity(cx).read(cx).target().primary;
            (shader::existing_mask(&path, crate::depth::Request::of(&cfg.wallpaper)), sk.keep_outline.then_some((sk.ink, accent)))
        });
        let sketch_draw = cfg.wallpaper.sketch.draw();
        let task = cx.background_executor().spawn(async move {
            let (shown, shown_size) = crate::wallpaper_fill::prepare(&path, fill, size.0, size.1)?;
            let decoded = image::open(&shown).ok();
            let tone = decoded.as_ref().map(|i| Arc::new(i.thumbnail(TONE_MAP_PX, TONE_MAP_PX).to_rgb8()));
            let frames = match (old, decoded) {
                (Some(old), Some(img)) => shader_frames(img, &old, fill, size, fill_color, sketch).map_err(|e| tracing::warn!("wallpaper transition: {e}")).ok(),
                _ => None,
            };
            Ok::<_, String>((path, (shown, shown_size), tone, frames))
        });
        // Capture this load's look and generation: a newer load (same path,
        // different fill) must not be overwritten by a stale completion.
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((source, (shown, shown_size), tone, frames)) if load_still_current(this.load_gen, token, this.target.as_deref(), &source) => {
                    this.previous = this.current.take();
                    this.previous_size = this.current_size;
                    this.current = Some(shown);
                    this.current_size = shown_size;
                    this.tone = tone;
                    this.frames = frames;
                    this.since = Instant::now();
                    this.changes = this.changes.wrapping_add(1);
                    this.origin = None;
                    this.last_transition = Some(picked);
                    this.active_crossfade_ms = crossfade_ms;
                    // The old subject leaves with its wallpaper (under a
                    // Sketch, as the wash covers the old image).
                    let mut fade = Duration::from_millis(crossfade_ms.max(1));
                    if picked == mandara_config::desktop::WallpaperTransition::Sketch && this.frames.is_some() {
                        fade = fade.mul_f32(sketch_draw * SKETCH_WASH_RISE);
                    }
                    this.retire(fade);
                    this.cutout_key = None;
                    cx.notify();
                }
                Ok(_) => {}
                Err(err) => tracing::warn!("wallpaper: {err}"),
            });
        })
        .detach();
    }

    fn retire(&mut self, fade: Duration) {
        if let Some(old) = self.retired.take() {
            self.stale_images.push(old.image);
        }
        self.retired = self.cutout.take().map(|c| Cutout { at: Instant::now(), fade, ..c });
    }

    fn clear_cutouts(&mut self) {
        self.stale_images.extend(self.cutout.take().map(|c| c.image));
        self.stale_images.extend(self.retired.take().map(|c| c.image));
        self.cutout_key = None;
    }

    /// Keeps layer 3 in step with the shown wallpaper and its mask.
    fn sync_cutout(&mut self, request: Option<crate::depth::Request>, cx: &mut Context<Self>) {
        let (Some(source), Some(shown)) = (self.target.clone(), self.current.clone()) else { return };
        if request.is_none() {
            if self.cutout.is_some() {
                self.retire(CUTOUT_EXIT_FADE);
                self.cutout_key = None;
            }
            return;
        }
        let status = self.masks.update(cx, |m, cx| m.status(&source, request, cx));
        let crate::depth::MaskStatus::Ready(resolved) = status else {
            if matches!(status, crate::depth::MaskStatus::Unavailable(_)) && self.cutout.is_some() {
                self.retire(CUTOUT_EXIT_FADE);
                self.cutout_key = None;
            }
            return;
        };
        let key = (shown.clone(), resolved.path.clone(), self.masks.read(cx).generation);
        if self.cutout_key.as_ref() == Some(&key) {
            return;
        }
        self.cutout_key = Some(key.clone());
        let mask = resolved.path;
        let task = cx.background_executor().spawn(async move {
            crate::depth::cutout(&shown, &source, &mask).map(|c| (Arc::new(gpui::RenderImage::new(smallvec::smallvec![image::Frame::new(c.bgra)])), Arc::new(c.map), c.full, c.crop))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.cutout_key.as_ref() != Some(&key) {
                    return;
                }
                match result {
                    Ok((image, map, full, crop)) => {
                        this.retire(CUTOUT_FADE);
                        this.cutout = Some(Cutout { image, full, crop, map, at: Instant::now(), fade: CUTOUT_FADE });
                    }
                    Err(err) => tracing::warn!("depth cut-out: {err}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn desktop_visible(&self, cx: &App) -> bool {
        self.monitor.as_deref().is_none_or(|m| desktop_visible(m, cx))
    }

    fn audio_playing(cx: &App) -> bool {
        audio_playing(cx)
    }

    /// Depth layer 2 for this frame (and the redraw it needs).
    ///
    /// When `tap_owned` is true, `bands` is this frame's shared spectrum and
    /// this method must not call [`SpectrumTap::bands`] again (a `false`
    /// request would clear a visualizer subscription). The ring only uses
    /// those bands while its own `want` is true.
    fn clock_layer(
        &mut self,
        cfg: &mandara_config::ShellConfig,
        bands: Option<[f32; mandara_services::spectrum::BANDS]>,
        tap_owned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::AnyElement, Option<gpui::AnyElement>) {
        use crate::desktop;
        let vp = window.viewport_size();
        let (w, h) = (f32::from(vp.width).max(1.0), f32::from(vp.height).max(1.0));
        let wc = &cfg.wallpaper;
        let l = desktop::layout(w, h, wc);
        let now = chrono::Local::now();
        let text = desktop::DepthText::of(cfg);
        let lines = desktop::clock_lines(&now.naive_local(), wc.clock_style, cfg.general.clock_24h, text.eastern());
        let tone = self.tone.as_ref().map(|t| desktop::region_tone(t, (l.center.0 / w, l.center.1 / h), (l.size * 1.3 / w, l.block_h * 0.6 / h)));
        let palette = mandara_core::frame_palette(window, cx);
        let ink = desktop::ink_for(tone, palette.primary);
        let key = (crate::widgets::clock::local_stamp(&now, false), text);
        let date = if wc.show_date {
            if self.date.as_ref().is_none_or(|(k, _)| *k != key) {
                self.date = Some((key, desktop::date_line(cfg, wc.show_weather, cx)));
            }
            self.date.as_ref().map(|(_, d)| d.clone())
        } else {
            None
        };
        // The ring listens only while sound plays and the desktop shows, or
        // while widgets keep animating under windows.
        // `clock_layer` builds the clock it draws.
        let want = ring_listens(cfg, true, || Self::audio_playing(cx), || self.desktop_visible(cx), || crate::backdrop::session_held(cx));
        let bands = if tap_owned {
            bands.filter(|_| want)
        } else {
            crate::plugins::panel_fx::SpectrumTap::bands(&self.tap, want, cx)
        };
        let dt = self.ring_at.elapsed().as_secs_f32().min(RING_MAX_DT_S);
        self.ring_at = Instant::now();
        let target = if bands.is_some() { 1.0 } else { 0.0 };
        self.ring += (target - self.ring) * (1.0 - (-dt * RING_EASE_RATE).exp());
        if self.ring < RING_REST && target == 0.0 {
            self.ring = 0.0;
        }
        let delay = if self.ring > 0.0 || bands.is_some() {
            RING_FRAME
        } else if want {
            // Waiting for sound: poll gently.
            RING_POLL
        } else {
            // Next minute boundary (the clock shows minutes only).
            let into_minute = u64::try_from(now.timestamp_millis().rem_euclid(MS_PER_MINUTE)).unwrap_or(0);
            Duration::from_millis(MS_PER_MINUTE.unsigned_abs() - into_minute) + MINUTE_WAKE_SLACK
        };
        crate::plugins::panel_fx::redraw_in(delay, window, cx);
        desktop::element(desktop::ClockFrame { layout: l, lines, style: wc.clock_style, ink, date, bands, ring: self.ring, fonts: fonts(cx), width: w })
    }
}

impl Render for WallpaperView {
    /// Paint the active wallpaper and release stale images before advancing transitions.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Frame timing (`diagnostics frames`), like the shell's own views.
        let _frame = crate::plugins::diagnostics::frame(cx.entity_id().as_u64());
        for image in self.stale_images.drain(..) {
            let _ = window.drop_image(image);
        }
        let cfg = self.config.read(cx).snapshot();
        let live = self.monitor.as_deref().is_some_and(live_on);
        // Live scenes own the desktop; otherwise this GPUI layer *is* the
        // desktop (software canvas unavailable) and must take right-clicks.
        self.pass_clicks = live;
        if self.pass_clicks {
            window.set_input_region(Some(&[]));
        } else {
            window.set_input_region(None);
        }
        if !cfg.wallpaper.enabled || live {
            self.target = None;
            for shown in [self.current.take(), self.previous.take()].into_iter().flatten() {
                crate::image_cache::evict_path(&shown, window, cx);
            }
            self.clear_cutouts();
            for image in self.stale_images.drain(..) { let _ = window.drop_image(image); }
            self.frames = None;
            self.tone = None;
            self.drop_player(window);
            let mut root = div().size_full().relative();
            let paint_widgets = live && !crate::backdrop::software_enabled();
            let show_clock = live
                && clock_visible(
                    &cfg,
                    self.monitor.as_deref(),
                    crate::desktop_edit::active(cx),
                    crate::desktop_plugins::enabled(mandara_config::desktop_widgets::plugin_ids::CLOCKS, &cfg, cx),
                );
            // Own the tap once when both the depth clock and painted widgets
            // may listen; otherwise let clock_layer open it for the ring alone.
            let spectrum = if show_clock || paint_widgets {
                let want_vis = paint_widgets && visualizers_listen(&cfg, || Self::audio_playing(cx), || self.desktop_visible(cx), || crate::backdrop::session_held(cx));
                let keep_ring = ring_listens(&cfg, show_clock, || Self::audio_playing(cx), || self.desktop_visible(cx), || crate::backdrop::session_held(cx));
                crate::plugins::panel_fx::SpectrumTap::bands(&self.tap, want_vis || keep_ring, cx)
            } else {
                None
            };
            if show_clock {
                let (clock, pill) = self.clock_layer(&cfg, spectrum, true, window, cx);
                root = root.child(clock).children(pill);
            }
            // A live scene covers the wallpaper; the software canvas paints
            // widgets there. When that canvas is off, this GPUI layer must.
            if paint_widgets {
                let vp = window.viewport_size();
                let (vw, vh) = (f32::from(vp.width).max(1.0), f32::from(vp.height).max(1.0));
                let scale = window.scale_factor();
                let bands = spectrum.map(|b| b.to_vec()).unwrap_or_default();
                let primary = mandara_core::frame_palette(window, cx).primary;
                let (behind_widgets, front_widgets, wake) =
                    self.painted.elements(&cfg, self.monitor.as_deref(), (vw, vh), scale, primary, &bands, window, cx);
                if let Some(delay) = wake {
                    crate::plugins::panel_fx::redraw_in(delay, window, cx);
                }
                root = root.children(behind_widgets).children(front_widgets);
            } else {
                for image in self.painted.take_retired() {
                    let _ = window.drop_image(image);
                }
            }
            return self.with_desktop_menu(root, cx);
        }
        // Per-output and light / dark variants, then the main wallpaper.
        let wanted = mandara_config::desktop::effective_wallpaper(cfg.wallpaper.path.as_ref(), &cfg.wallpaper.variants, self.monitor.as_deref(), cfg.theme.mode.is_dark());
        if wanted != self.target || (wanted.is_some() && cfg.wallpaper.fill != self.fill) {
            match wanted {
                Some(path) => {
                    let vp = window.viewport_size();
                    let scale = window.scale_factor();
                    let size = ((f32::from(vp.width) * scale).round() as u32, (f32::from(vp.height) * scale).round() as u32);
                    self.load(path, size, cfg.wallpaper.fill, cx);
                }
                None => {
                    self.target = None;
                    if let Some(shown) = self.current.take() {
                        crate::image_cache::evict_path(&shown, window, cx);
                    }
                    self.clear_cutouts();
                }
            }
        }
        use mandara_config::desktop::WallpaperTransition;
        use crate::wallpaper_shader as shader;
        let reduced = cfg.motion.reduced(mandara_core::spring::system_reduced_motion());
        // Reduced motion: a plain fade (a cut stays a cut). Prefer the
        // effect captured when this change loaded (random rolls once).
        let transition = shader::effective(self.last_transition.unwrap_or(cfg.wallpaper.transition), reduced);
        let instant = transition == WallpaperTransition::None;
        let fade = Duration::from_millis(if instant { 1 } else { self.active_crossfade_ms.max(1) });
        let t = (self.since.elapsed().as_secs_f32() / fade.as_secs_f32()).clamp(0.0, 1.0);
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width).max(1.0), f32::from(vp.height).max(1.0));
        // A Ripple or Shatter starts where the pointer was when it began
        // (or the centre), fixed for the whole transition.
        let pointer = window.mouse_position();
        let pointer = Some((f32::from(pointer.x), f32::from(pointer.y)));
        let origin = *self.origin.get_or_insert_with(|| if cfg.wallpaper.transition_origin == mandara_config::desktop::TransitionOrigin::Pointer { shader::fraction(pointer, (vw, vh)) } else { [0.5, 0.5] });
        // A change the shader draws starts playing on this frame.
        if let Some((frames, subject)) = self.frames.take() {
            self.drop_player(window);
            if self.previous.is_some() && shader::uses_shader(transition) {
                let palette = mandara_core::frame_palette(window, cx);
                let dominant = self.tone.as_deref().map_or(palette.primary, shader::dominant);
                let look = shader::Look {
                    kind: transition,
                    origin,
                    focus: shader::fraction(pointer, (vw, vh)),
                    seed: self.changes.wrapping_mul(0x9e37_79b9),
                    intensity: cfg.motion.intensity(),
                    logical: (vw, vh),
                    scale: window.scale_factor(),
                    rtl: cfg.general.locale.is_rtl(),
                    accent: palette.primary,
                    dominant,
                    sketch: cfg.wallpaper.sketch.clone(),
                    subject,
                };
                self.player = Some(std::rc::Rc::new(std::cell::RefCell::new(shader::Player::new(look, frames, fade))));
            }
        }
        let keep_outline = transition == WallpaperTransition::Sketch && cfg.wallpaper.sketch.keep_outline;
        let playing = self.player.as_ref().map(|p| p.borrow().state());
        match playing {
            Some(shader::State::Done) if keep_outline => {
                // Its last frame (with the faint outline) stays as the wallpaper.
                if let Some(p) = &self.player {
                    p.borrow_mut().settle(window);
                }
            }
            Some(shader::State::Done | shader::State::Lost) => self.drop_player(window),
            Some(_) => window.request_animation_frame(),
            None => {}
        }
        if t < 1.0 {
            window.request_animation_frame();
        } else if let Some(old) = self.previous.take() {
            // The crossfade is over: release the outgoing image (decoded
            // copy + atlas texture), unless it is shown again.
            if self.current.as_ref() != Some(&old) {
                crate::image_cache::evict_path(&old, window, cx);
            }
        }
        let eased = t * t * (3.0 - 2.0 * t);

        // Layer 2 (clock) needs a wallpaper to sit in; layer 3 needs both.
        let clock = self.current.is_some() && clock_visible(&cfg, self.monitor.as_deref(), crate::desktop_edit::active(cx), crate::desktop_plugins::enabled(mandara_config::desktop_widgets::plugin_ids::CLOCKS, &cfg, cx));
        // The subject cut-out is aligned to a cover-cropped image only.
        let covers = self.fill == mandara_config::desktop::WallpaperFill::Cover;
        let editing = crate::desktop_edit::active(cx);
        let behind_widget = (!cfg.desktop.widgets.hidden || editing)
            && cfg.desktop.widgets.painted().any(|w| w.place.depth == mandara_config::desktop_widgets::Depth::Behind);
        let request = if covers && (clock || behind_widget) { crate::depth::Request::of(&cfg.wallpaper) } else { None };
        self.sync_cutout(request, cx);
        // One SpectrumTap request per frame: the audio ring and painted
        // visualizers share it; a lone `false` would clear the other.
        let want_vis = visualizers_listen(&cfg, || Self::audio_playing(cx), || self.desktop_visible(cx), || crate::backdrop::session_held(cx));
        let keep_ring = ring_listens(&cfg, clock, || Self::audio_playing(cx), || self.desktop_visible(cx), || crate::backdrop::session_held(cx));
        let spectrum = crate::plugins::panel_fx::SpectrumTap::bands(&self.tap, want_vis || keep_ring, cx);
        let bands = spectrum.map(|b| b.to_vec()).unwrap_or_default();
        let (clock_el, pill_el) = match clock.then(|| self.clock_layer(&cfg, spectrum, true, window, cx)) {
            Some((c, p)) => (Some(c), p),
            None => (None, None),
        };
        let fading = |c: &Cutout| c.progress() < 1.0;
        if self.cutout.as_ref().is_some_and(fading) || self.retired.as_ref().is_some_and(fading) {
            window.request_animation_frame();
        }
        if self.retired.as_ref().is_some_and(|r| !fading(r))
            && let Some(r) = self.retired.take() {
                self.stale_images.push(r.image);
            }
        let crossfading = self.previous.is_some();
        // A subject may overlap the clock but never swallow it; the date
        // pill rises above a subject that would hide it.
        let clock_layout = crate::desktop::layout(vw, vh, &cfg.wallpaper);
        let frac = |b: (f32, f32, f32, f32)| (b.0 / vw, b.1 / vh, b.2 / vw, b.3 / vh);
        let digits = frac(crate::desktop::digit_box(&clock_layout, cfg.wallpaper.clock_style));
        let limit = |c: &Cutout| -> f32 { crate::depth::overlap_alpha(crate::depth::coverage(&c.map, digits)) };
        let pill_on_top = self.cutout.as_ref().is_some_and(|c| crate::depth::coverage(&c.map, frac(crate::desktop::pill_box(&clock_layout))) * limit(c) > crate::desktop::PILL_LIFT);
        let (pill_below, pill_above) = if pill_on_top { (None, pill_el) } else { (pill_el, None) };
        let cut = |c: &Cutout, alpha: f32| {
            let (x, y, w, h) = crate::depth::cover_rect(c.full, c.crop, (vw, vh));
            img(gpui::ImageSource::Render(c.image.clone())).absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).object_fit(ObjectFit::Fill).opacity(alpha)
        };

        let scale = window.scale_factor();
        let fill = self.fill;
        let layer = |p: &PathBuf, size: (u32, u32)| crate::wallpaper_fill::layer(p, size, fill, (vw, vh), scale);
        let rtl = cfg.general.locale.is_rtl();
        let fill_bg = (fill != mandara_config::desktop::WallpaperFill::Cover && self.current.is_some()).then(|| crate::wallpaper_fill::fill_color(&cfg.wallpaper.fill_color).hsla());
        let (previous_size, current_size) = (self.previous_size, self.current_size);
        // The new subject (layer 3) arrives with its image: under a Sketch,
        // with the fill, not while the lines are drawn.
        let sketching = self.player.is_some() && transition == WallpaperTransition::Sketch;
        let subject_in = match (crossfading, sketching) {
            (false, _) => 1.0,
            (true, false) => eased,
            (true, true) => {
                let draw = cfg.wallpaper.sketch.draw();
                let f = ((t - draw) / (1.0 - draw).max(f32::EPSILON)).clamp(0.0, 1.0);
                f * f * (3.0 - 2.0 * f)
            }
        };
        let wallpaper: Vec<gpui::AnyElement> = match (self.player.as_ref(), self.current.as_ref(), self.previous.as_ref()) {
            // The shader draws both images (the whole viewport, fill included).
            (Some(player), _, _) => vec![shader::TransitionElement(player.clone()).into_any_element()],
            (None, Some(cur), Some(prev)) if crossfading => {
                // Fade, Wipe, or a change the shader could not take: layers.
                let kind = if matches!(transition, WallpaperTransition::Wipe | WallpaperTransition::None) { transition } else { WallpaperTransition::Fade };
                vec![layer(prev, previous_size), crate::wallpaper_fill::reveal(layer(cur, current_size), kind, eased, (vw, vh), rtl)]
            }
            (None, Some(cur), _) => vec![layer(cur, current_size)],
            (None, None, Some(p)) => vec![layer(p, previous_size)],
            (None, None, None) => Vec::new(),
        };
        // Studio → Desktop → Widgets items: the software canvas paints them
        // when it is running; this GPUI layer must when it is the desktop.
        let primary = mandara_core::frame_palette(window, cx).primary;
        let (behind_widgets, front_widgets, wake) = self.painted.elements(&cfg, self.monitor.as_deref(), (vw, vh), scale, primary, &bands, window, cx);
        if let Some(delay) = wake {
            crate::plugins::panel_fx::redraw_in(delay, window, cx);
        }
        self.with_desktop_menu(
            div()
                .size_full()
                .relative()
                // 1 · wallpaper (crossfading)
                .when_some(fill_bg, |el, bg| el.bg(bg))
                .children(wallpaper)
                // 2 · clock, date, weather, audio ring
                .when_some(clock_el, |el, c| el.child(c))
                .when_some(pill_below, |el, p| el.child(p))
                // 2b · widgets behind the subject
                .children(behind_widgets)
                // 3 · the subject in front of the clock / behind-widgets
                .when_some(self.retired.as_ref(), |el, c| el.child(cut(c, (1.0 - c.progress()) * limit(c))))
                .when_some(self.cutout.as_ref(), |el, c| el.child(cut(c, c.progress() * limit(c) * subject_in)))
                .when_some(pill_above, |el, p| el.child(p))
                // 4 · wallpaper-plane widgets in front
                .children(front_widgets),
            cx,
        )
    }
}

impl WallpaperView {
    /// Ends the transition the shader plays: its textures leave the atlas.
    fn drop_player(&mut self, window: &mut Window) {
        if let Some(p) = self.player.take() {
            p.borrow_mut().release(window);
        }
    }

    /// Right-click / drag handlers for the desktop menu when this layer owns input.
    fn with_desktop_menu(&self, root: gpui::Div, cx: &mut Context<Self>) -> AnyElement {
        if self.pass_clicks {
            return root.into_any_element();
        }
        root.on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, window, cx| {
            this.open_desktop_menu((f32::from(e.position.x), f32::from(e.position.y)), window, true, cx);
        }))
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            if e.pressed_button != Some(MouseButton::Right) {
                return;
            }
            let Some(output) = this.monitor.as_deref() else { return };
            crate::desktop_menu::drag_moved(output, (f32::from(e.position.x), f32::from(e.position.y)), cx);
        }))
        .on_mouse_up(MouseButton::Right, cx.listener(|this, e: &MouseUpEvent, _, cx| {
            let Some(output) = this.monitor.as_deref() else { return };
            crate::desktop_menu::drag_released(output, (f32::from(e.position.x), f32::from(e.position.y)), cx);
        }))
        .into_any_element()
    }

    fn open_desktop_menu(&self, at: (f32, f32), window: &Window, held: bool, cx: &mut App) {
        let Some(output) = self.monitor.clone() else { return };
        let vp = window.viewport_size();
        let size = Some((f32::from(vp.width), f32::from(vp.height)));
        crate::desktop_text::after_save(cx, move |cx| {
            if let Err(output) = crate::bar::gaps::route(output, at, size, cx) {
                if held {
                    crate::desktop_menu::open_pressed(&output, at, size, cx);
                } else {
                    crate::desktop_menu::open_sized(&output, at, size, cx);
                }
            }
        });
    }
}

/// The shader's images for a change from the shown image `old` (a display
/// copy) to `new` (decoded), placed for `fill` at output `size`, and
/// Sketch's helper image; `bool` = it has the subject. Blocking: run on a
/// background job. `sketch` = (subject mask, keep-the-outline colour).
fn shader_frames(
    new: image::DynamicImage,
    old: &std::path::Path,
    fill: mandara_config::desktop::WallpaperFill,
    size: (u32, u32),
    fill_color: mandara_theme::Color,
    sketch: Option<(Option<PathBuf>, Option<(mandara_config::desktop::SketchInk, mandara_theme::Color)>)>,
) -> Result<(crate::wallpaper_shader::Frames, bool), String> {
    use crate::wallpaper_shader as shader;
    let mut to = crate::backdrop::paint::background(new, fill, size, fill_color)?;
    let (mut aux, mut subject) = (None, false);
    if let Some((mask, keep)) = sketch {
        let mask = mask.and_then(|m| shader::aux_mask(&m, fill, size));
        subject = mask.is_some();
        let keep = keep.map(|(ink, accent)| {
            let [r, g, b, _] = shader::sketch_colours(ink, accent, shader::dominant(&to.tone)).0.to_rgba8();
            [r, g, b]
        });
        aux = Some(shader::build_aux(to.frame.data_mut(), size, mask.as_ref(), keep));
    }
    let to = shader::Image::from_frame(to.frame);
    let old = image::open(old).map_err(|e| format!("{}: {e}", old.display()))?;
    let from = crate::backdrop::paint::background(old, fill, size, fill_color)?;
    let from = shader::Image::from_frame(from.frame);
    Ok((shader::Frames { from, to, aux }, subject))
}

/// Sketch: share of its drawing phase the wash takes to settle (the old
/// subject leaves as fast).
const SKETCH_WASH_RISE: f32 = 0.3;

/// Side of the downscaled copy used to pick clock ink from the wallpaper.
const TONE_MAP_PX: u32 = 160;
/// Audio ring: frame period while visible, poll period while waiting for
/// sound, easing rate (1/s), rest threshold and longest easing step.
const RING_FRAME: Duration = Duration::from_millis(33);
const RING_POLL: Duration = Duration::from_millis(250);
const RING_EASE_RATE: f32 = 5.0;
const RING_REST: f32 = 0.005;
const RING_MAX_DT_S: f32 = 0.25;
/// Milliseconds per minute, and the slack after a minute boundary before
/// the clock redraws (so the new minute is already current).
const MS_PER_MINUTE: i64 = 60_000;
const MINUTE_WAKE_SLACK: Duration = Duration::from_millis(20);

/// Fade of a depth cut-out arriving (and of the one it replaces).
const CUTOUT_FADE: Duration = Duration::from_millis(400);
/// Fade of a cut-out leaving because depth was switched off / unavailable.
const CUTOUT_EXIT_FADE: Duration = Duration::from_millis(350);

// ── Picker overlay ───────────────────────────────────────────────────────

/// The "video" badge on picker cards: inset from the card corner, height,
/// glyph size and glass opacity.
const BADGE_INSET: f32 = crate::kit::tokens::MD;
const BADGE_H: f32 = crate::kit::tokens::XL + crate::kit::tokens::XS;
fn badge_icon() -> f32 {
    text::label()
}
const BADGE_GLASS: f32 = 0.86;

/// The badge marking a video wallpaper (`label`: with the word, else the
/// glyph alone for narrow slices).
fn video_badge(palette: &mandara_theme::MandaraPalette, label: bool) -> gpui::Div {
    div()
        .absolute()
        .top(px(BADGE_INSET))
        .h(px(BADGE_H))
        .min_w(px(BADGE_H))
        .px(px(if label { crate::kit::tokens::SM } else { 0.0 }))
        .rounded_full()
        .bg(frame_color(palette).with_alpha(BADGE_GLASS).hsla())
        .row()
        .items_center()
        .justify_center()
        .gap(px(crate::kit::tokens::XS))
        .text_size(px(text::label()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.on_surface.hsla())
        .child(icon("play", badge_icon(), palette.on_surface))
        .when(label, |el| el.child(t("Video")))
}

/// The badge marking a wallpaper the generator made: the video badge's
/// glass at the bottom corner, the paintbrush in the accent color.
fn generated_badge(palette: &mandara_theme::MandaraPalette, label: bool) -> gpui::Div {
    div()
        .absolute()
        .bottom(px(BADGE_INSET))
        .h(px(BADGE_H))
        .min_w(px(BADGE_H))
        .px(px(if label { crate::kit::tokens::SM } else { 0.0 }))
        .rounded_full()
        .bg(frame_color(palette).with_alpha(BADGE_GLASS).hsla())
        .row()
        .items_center()
        .justify_center()
        .gap(px(crate::kit::tokens::XS))
        .text_size(px(text::label()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.on_surface.hsla())
        .child(icon("brush", badge_icon(), palette.primary))
        .when(label, |el| el.child(t("Generated")))
}

/// The mark on a card whose file can't be read: glyph size and opacity.
const UNREADABLE_GLYPH: f32 = 22.0;
const UNREADABLE_ALPHA: f32 = 0.6;

/// Progress fractions are shown as whole percents.
const PERCENT: f32 = 100.0;

const PICKER_SPRING: SpringConfig = SpringConfig::new(320.0, 22.0, 1.0);
/// Focused card width; neighbours shrink to `SMALL_W` (all 16:10).
/// Carousel side-tile width at size 1.0; the focused tile is
/// `picker_focus` times wider.
const SMALL_W: f32 = 340.0;
const GAP: f32 = 26.0;
/// Carousel: the focused card's widest share of the output, and the range
/// of `picker_focus` (how many times wider than the side cards it is).
const CAROUSEL_MAX_W: f32 = 0.62;
const CAROUSEL_MIN_FOCUS: f32 = 1.5;
const CAROUSEL_MAX_FOCUS: f32 = 4.0;
/// Carousel cards' width to height.
const CARD_ASPECT: f32 = 1.6;
/// Carousel and Slices: their focused item sits this far above the
/// output's middle, and the controls this far below it.
const CAROUSEL_RAISE: f32 = 30.0;
const CAROUSEL_CONTROLS_GAP: f32 = 30.0;
/// The least room the controls keep from the output's bottom edge.
const CONTROLS_MARGIN: f32 = 8.0;

/// Where the picker's wallpapers come from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Source {
    Local,
    Wallhaven,
}

/// Wallhaven browsing state.
#[derive(Default)]
struct Online {
    /// Parallel to `all`: the result behind each entry.
    walls: Vec<Wall>,
    page: u32,
    last_page: u32,
    loading: bool,
    error: Option<String>,
    /// Debounced search after typing.
    search_task: Option<Task<()>>,
    /// Full-resolution prefetch of the focused result.
    prefetch_task: Option<Task<()>>,
    prefetch_for: Option<String>,
    /// A result being downloaded to apply.
    applying: Option<String>,
}

pub struct PickerView {
    shell: Entity<ShellState>,
    source: Source,
    online: Online,
    thumbs: Entity<Thumbnails>,
    focus: FocusHandle,
    all: Vec<PathBuf>,
    shown: Vec<usize>,
    query: String,
    selected: usize,
    offset: SpringValue<f32>,
    appear: SpringValue<f32>,
    clock: FrameClock,
    closing: bool,
    /// Waits for the size of the output it opened for, a few frames at
    /// most: without a limit it stayed invisible on an output of another
    /// size, holding the keyboard, and Esc never reached it
    /// ([`crate::first_frame`]).
    first: FirstFrame,
    scroll_accum: f32,
    /// Wallpaper generator: the local items made by it (the "Generated"
    /// marker, Remix), the picker's own job and its last error.
    generated: HashSet<PathBuf>,
    gen_job: Option<u64>,
    gen_error: Option<String>,
    /// Images drawn (thumbnails, slices, previews): each frame releases
    /// from GPUI's image cache the ones it neither drew nor still wants, and
    /// the picker releases the rest when it goes, or their decoded pixels
    /// stayed for good. `evicting` is the sweep's reused scratch list.
    retained: retained::Retained,
    evicting: Vec<PathBuf>,
    /// Rays and Arc: what their last request to the thumbnail worker was
    /// for, so frames that only move the spring do not ask again, and
    /// whether the worker finished something since (asked again then).
    jobs_key: Option<u64>,
    jobs_dirty: bool,
    /// When a picture of the current window that failed for a passing
    /// reason may be asked for again, and the timer that asks then (an idle
    /// picker asks for nothing on its own). Dropped, with the timer, when
    /// the window changes to one without such a picture, and when the
    /// picker closes or goes.
    retry_wake: Option<(Instant, Task<()>)>,
    /// Arc: the names under its cards, made once per wallpaper.
    captions: HashMap<PathBuf, gpui::SharedString>,
    /// Which wallpaper the last press was on, so a click picks only what
    /// its press and release were both on as they were drawn.
    presses: Presses,
    /// Arc and Slices: whether the pointer is over a card or slice (it
    /// shows the hand there).
    over_item: bool,
    /// Arc: whether the pointer is over the preview as painted (it shows
    /// the hand there, not in the corners its rounding cuts away, where a
    /// press closes the picker).
    over_preview: bool,
}

/// Which wallpaper a press was on. Listeners act on the frame that was
/// drawn when the pointer moved, so each one carries the generation of the
/// list it was drawn from: once the list changed (a filter, another
/// source), a slot no longer names what was drawn there, and such a press or
/// release picks nothing. A press is remembered by the wallpaper (its place
/// in the whole list) and the element it was on, not by its slot, so a
/// release over the same slot now holding another wallpaper, or over
/// another element, picks nothing either. The wallpaper itself is checked
/// too (its identity, [`PickerView::identity`]): a list that changed what a
/// place holds without a new generation still picks nothing.
#[derive(Default)]
struct Presses {
    /// The generation of the list (`all` and `shown`) as it is now.
    list: u64,
    /// The wallpaper under the last press.
    pressed: Option<Pressed>,
}

/// A wallpaper under a press: the element it was drawn by, the list's
/// generation then, the wallpaper's index in `all` and its identity.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Pressed {
    on: &'static str,
    list: u64,
    item: usize,
    wall: u64,
}

impl Presses {
    /// The list changed what its slots hold.
    fn changed(&mut self) {
        self.list = self.list.wrapping_add(1);
        self.pressed = None;
    }

    /// The wallpaper `slot` of the element `on` showed in a frame drawn from
    /// the list's generation `drawn`: none once the list changed since.
    /// `identity` names the wallpaper at an index of `all`.
    fn item(&self, on: &'static str, drawn: u64, slot: Option<usize>, shown: &[usize], identity: &dyn Fn(usize) -> u64) -> Option<Pressed> {
        slot.filter(|_| drawn == self.list).and_then(|slot| shown.get(slot)).map(|&item| Pressed { on, list: drawn, item, wall: identity(item) })
    }

    /// A press on `slot` of the element `on` (none: on no wallpaper) of a
    /// frame drawn from `drawn`; nothing is remembered while the picker
    /// closes. Elements under the pointer hear a press in turn, the top one
    /// first; one that holds a wallpaper there keeps the press from the
    /// rest, so the last one that heard it is what it was on.
    fn press(&mut self, on: &'static str, drawn: u64, slot: Option<usize>, shown: &[usize], identity: &dyn Fn(usize) -> u64, closing: bool) {
        self.pressed = if closing { None } else { self.item(on, drawn, slot, shown, identity) };
    }

    /// A release on `slot` of the element `on` of a frame drawn from
    /// `drawn`: the slot to pick, when the press was on the same wallpaper
    /// of the same element and the picker is not closing. A release on an
    /// element the press was not on leaves the press to that one.
    fn release(&mut self, on: &'static str, drawn: u64, slot: Option<usize>, shown: &[usize], identity: &dyn Fn(usize) -> u64, closing: bool) -> Option<usize> {
        let pressed = self.pressed.filter(|p| p.on == on)?;
        self.pressed = None;
        let released = self.item(on, drawn, slot, shown, identity);
        slot.filter(|_| !closing && Some(pressed) == released)
    }
}

impl PickerView {
    pub fn new(expected: (f32, f32), window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell(cx);
        cx.observe(&shell, |this: &mut Self, shell, cx| {
            this.closing = !shell.read(cx).wallpaper_open;
            cx.notify();
        })
        .detach();
        let thumbs = thumbnails(cx);
        // Pictures that could not be made for a passing reason (a full
        // disk) are tried again now.
        thumbs.update(cx, |t, _| t.retry_passing());
        cx.observe(&thumbs, |this: &mut Self, _, cx| {
            this.jobs_dirty = true;
            cx.notify();
        })
        .detach();
        cx.observe(&config(cx), |_, _, cx| cx.notify()).detach();
        // A video converting for the wallpaper shows its progress here.
        cx.observe_global::<crate::wallpaper_convert::Conversions>(|_, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        first_frame::guard("wallpaper picker", window, cx, |this| this.first.drawn(), |this, cx| this.close(cx));
        let all = list(&directory(cx));
        let current = config(cx).read(cx).get().wallpaper.path.clone();
        let selected = current.and_then(|c| all.iter().position(|p| *p == c)).unwrap_or(0);
        let mut offset = SpringValue::new(selected as f32, PICKER_SPRING);
        offset.set_target(selected as f32);
        // No local wallpapers: browse Wallhaven instead (only with the
        // opt-in Wallhaven plugin on; otherwise no request is ever made).
        let online_first = all.is_empty() && config(cx).read(cx).get().wallhaven_enabled();
        let mut this = Self {
            shell,
            source: Source::Local,
            online: Online::default(),
            thumbs,
            focus,
            shown: (0..all.len()).collect(),
            all,
            query: String::new(),
            selected,
            offset,
            appear: SpringValue::new(0.0, PICKER_SPRING),
            clock: FrameClock::new(),
            closing: false,
            first: FirstFrame::new(expected),
            scroll_accum: 0.0,
            generated: HashSet::new(),
            gen_job: None,
            gen_error: None,
            retained: retained::Retained::default(),
            evicting: Vec::new(),
            jobs_key: None,
            jobs_dirty: true,
            retry_wake: None,
            captions: HashMap::new(),
            presses: Presses::default(),
            over_item: false,
            over_preview: false,
        };
        // A picker removed without its outro (its output went away) still
        // lets go of its images.
        cx.on_release(|this: &mut Self, cx| {
            // Its waiting pictures will not be shown.
            this.thumbs.update(cx, |t, cx| t.request_window(Vec::new(), cx));
            release_picker_pruned();
            let mut released = false;
            for path in this.retained.drain() {
                crate::image_cache::forget_path(&path, cx);
                released = true;
            }
            if released {
                mandara_services::memory::request_trim();
            }
        })
        .detach();
        if crate::plugins::wallpaper_generator::enabled(cx) {
            this.generated = crate::plugins::wallpaper_generator::model::generated_among(&this.all);
            let generator = crate::plugins::wallpaper_generator::wallgen(cx);
            cx.observe(&generator, |this: &mut Self, generator, cx| this.generator_changed(&generator, cx)).detach();
        }
        if online_first {
            this.set_source(Source::Wallhaven, cx);
        }
        this
    }

    /// Switches between the local folder and Wallhaven.
    fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if source == self.source {
            return;
        }
        self.source = source;
        self.query.clear();
        self.selected = 0;
        self.offset = SpringValue::new(0.0, PICKER_SPRING);
        self.online = Online::default();
        match source {
            Source::Local => {
                self.all = list(&directory(cx));
                self.shown = (0..self.all.len()).collect();
                if crate::plugins::wallpaper_generator::enabled(cx) {
                    self.generated = crate::plugins::wallpaper_generator::model::generated_among(&self.all);
                }
            }
            Source::Wallhaven => {
                self.all.clear();
                self.shown.clear();
                self.search_online(true, cx);
            }
        }
        self.presses.changed();
        cx.notify();
    }

    /// Fetches a Wallhaven page (and its previews): a fresh search when
    /// `reset`, else the next page appended.
    fn search_online(&mut self, reset: bool, cx: &mut Context<Self>) {
        let cfg = config(cx).read(cx).snapshot();
        if (self.online.loading && !reset) || !cfg.wallhaven_enabled() {
            return;
        }
        let text = if self.query.trim().is_empty() { cfg.wallpaper.wallhaven_query.clone() } else { self.query.clone() };
        let page = if reset { 1 } else { self.online.page + 1 };
        let q = wallhaven::Query { text, sorting: if self.query.trim().is_empty() { cfg.wallpaper.wallhaven_sorting.clone() } else { "relevance".into() }, atleast: "1920x1080".into(), page };
        self.online.loading = true;
        self.online.error = None;
        let task = cx.background_executor().spawn(async move {
            let page = wallhaven::search(&q)?;
            // Previews in parallel, keeping result order.
            let previews: Vec<Option<PathBuf>> = std::thread::scope(|s| {
                let handles: Vec<_> = page.walls.iter().map(|w| s.spawn(move || wallhaven::preview(w).ok())).collect();
                handles.into_iter().map(|h| h.join().ok().flatten()).collect()
            });
            Ok::<_, String>((page, previews))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.online.loading = false;
                match result {
                    Ok((page, previews)) => {
                        if reset {
                            this.all.clear();
                            this.online.walls.clear();
                            this.selected = 0;
                            this.offset = SpringValue::new(0.0, PICKER_SPRING);
                            // A further page only adds slots; a new search
                            // fills the old ones with other wallpapers.
                            this.presses.changed();
                        }
                        for (w, p) in page.walls.into_iter().zip(previews) {
                            if let Some(p) = p {
                                this.all.push(p);
                                this.online.walls.push(w);
                            }
                        }
                        this.shown = (0..this.all.len()).collect();
                        this.online.page = page.page;
                        this.online.last_page = page.last_page;
                        if this.all.is_empty() {
                            this.online.error = Some(t("No Wallhaven results").into());
                        }
                    }
                    Err(e) => this.online.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Wallhaven: loads the focused result at full resolution after a short
    /// dwell (sharper preview, instant apply), and the next page near the end.
    fn online_upkeep(&mut self, cx: &mut Context<Self>) {
        if self.source != Source::Wallhaven {
            return;
        }
        if !self.online.loading && self.online.page < self.online.last_page && self.selected + 5 >= self.shown.len() && !self.shown.is_empty() {
            self.search_online(false, cx);
        }
        let Some(&i) = self.shown.get(self.selected) else { return };
        let Some(wall) = self.online.walls.get(i).cloned() else { return };
        if self.online.prefetch_for.as_deref() == Some(wall.id.as_str()) || self.all[i].starts_with(wallhaven::download_dir()) {
            return;
        }
        self.online.prefetch_for = Some(wall.id.clone());
        self.online.prefetch_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREFETCH_DWELL).await;
            let w = wall.clone();
            let full = cx.background_executor().spawn(async move { wallhaven::download(&w) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(path) = full
                    && let Some(pos) = this.online_slot(&wall.id) {
                        this.all[pos] = path;
                    }
                cx.notify();
            });
        }));
    }

    /// Where the Wallhaven result `id` is in `all` now; none once the
    /// picker shows local wallpapers (or another search without it).
    fn online_slot(&self, id: &str) -> Option<usize> {
        if self.source != Source::Wallhaven {
            return None;
        }
        self.online.walls.iter().position(|w| w.id == id).filter(|&i| i < self.all.len())
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        self.shell.update(cx, |s, cx| s.set_wallpaper_picker(false, cx));
    }

    /// The focused local wallpaper, if the generator made it.
    fn focused_generated(&self) -> Option<&PathBuf> {
        if self.source != Source::Local {
            return None;
        }
        self.shown.get(self.selected).map(|&i| &self.all[i]).filter(|p| self.generated.contains(*p))
    }

    /// Generate: a variation of the focused generated wallpaper, else a
    /// random one; a second press while it runs cancels it.
    fn generate(&mut self, cx: &mut Context<Self>) {
        use crate::plugins::wallpaper_generator as wg;
        let generator = wg::wallgen(cx);
        if self.gen_job.is_some() && generator.read(cx).busy() {
            generator.update(cx, |w, cx| w.cancel(cx));
            return;
        }
        let base = self.focused_generated().and_then(|p| mandara_wallgen_model::recipe_for(p));
        self.gen_error = None;
        match wg::generate_from_picker(base, cx) {
            Ok(id) => self.gen_job = Some(id),
            Err(e) => self.gen_error = Some(e),
        }
        cx.notify();
    }

    /// The picker's job ended: list the new file and focus it.
    fn generator_changed(&mut self, generator: &Entity<crate::plugins::wallpaper_generator::Wallgen>, cx: &mut Context<Self>) {
        let Some(job) = self.gen_job else {
            cx.notify();
            return;
        };
        let Some(finished) = generator.read(cx).finished.clone().filter(|f| f.id == job) else {
            cx.notify();
            return;
        };
        self.gen_job = None;
        match finished.result {
            Ok(done) if self.source == Source::Local => {
                self.all = list(&directory(cx));
                self.generated = crate::plugins::wallpaper_generator::model::generated_among(&self.all);
                self.query.clear();
                self.shown = (0..self.all.len()).collect();
                self.presses.changed();
                if let Some(slot) = self.all.iter().position(|p| *p == done.file.path) {
                    self.selected = slot;
                }
            }
            Ok(_) => {}
            Err(e) => self.gen_error = Some(e),
        }
        cx.notify();
    }

    /// Re-filters by the query, keeping the selected image selected when
    /// it still matches.
    fn filter(&mut self) {
        if self.source == Source::Wallhaven {
            return;
        }
        let keep = self.shown.get(self.selected).copied();
        let q = self.query.to_lowercase();
        self.shown = (0..self.all.len()).filter(|&i| q.is_empty() || self.all[i].file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().contains(&q))).collect();
        self.presses.changed();
        let selected = keep.and_then(|k| self.shown.iter().position(|&i| i == k));
        self.selected = selected.unwrap_or(0);
        if selected.is_none() {
            self.offset = SpringValue::new(0.0, PICKER_SPRING);
        }
    }

    /// The step the right arrow takes: the next wallpaper, or the previous
    /// one where the layout runs right to left (Rays and Arc in RTL
    /// languages put the following wallpapers on the left).
    fn forward(&self, cx: &App) -> isize {
        let mirrored = matches!(config(cx).read(cx).get().wallpaper.picker_style, mandara_config::PickerStyle::Rays | mandara_config::PickerStyle::Arc);
        if mirrored && mandara_i18n::language().is_rtl() { -1 } else { 1 }
    }

    /// Whether the thumbnail worker should be asked for the jobs of `key`:
    /// not when they were asked for and the worker finished nothing since.
    fn jobs_due(&mut self, key: u64) -> bool {
        if self.jobs_key == Some(key) && !self.jobs_dirty {
            return false;
        }
        self.jobs_key = Some(key);
        self.jobs_dirty = false;
        true
    }

    fn step(&mut self, delta: isize) {
        if self.shown.is_empty() {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, self.shown.len() as isize - 1) as usize;
    }

    fn apply_selected(&mut self, cx: &mut Context<Self>) {
        let Some(&i) = self.shown.get(self.selected) else { return };
        if self.source == Source::Wallhaven && !self.all[i].starts_with(wallhaven::download_dir()) {
            let Some(wall) = self.online.walls.get(i).cloned() else { return };
            self.online.applying = Some(wall.id.clone());
            let id = wall.id.clone();
            cx.spawn(async move |this, cx| {
                let full = cx.background_executor().spawn(async move { wallhaven::download(&wall) }).await;
                let _ = this.update(cx, |this, cx| {
                    this.online.applying = None;
                    match full {
                        Ok(path) => {
                            // Into the list only while the same result is
                            // still there (not after a new search or a
                            // switch to local wallpapers).
                            if let Some(slot) = this.online_slot(&id) {
                                this.all[slot] = path.clone();
                            }
                            apply(path, cx);
                        }
                        Err(e) => this.online.error = Some(e),
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        // Videos are checked (and converted when they need it) first.
        crate::wallpaper_convert::choose(self.all[i].clone(), cx);
    }

    /// Typing in Wallhaven mode searches after a pause.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        if self.source != Source::Wallhaven {
            self.filter();
            return;
        }
        self.online.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.search_online(true, cx));
        }));
    }

    fn on_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        match k.key.as_str() {
            "escape" if !self.query.is_empty() => {
                self.query.clear();
                self.query_changed(cx);
            }
            "tab" if config(cx).read(cx).get().wallhaven_enabled() => {
                let next = if self.source == Source::Local { Source::Wallhaven } else { Source::Local };
                self.set_source(next, cx);
            }
            "escape" => self.close(cx),
            "left" => self.step(-self.forward(cx)),
            "right" => self.step(self.forward(cx)),
            "pageup" => self.step(-5),
            "pagedown" => self.step(5),
            "home" => self.step(-(self.shown.len() as isize)),
            "end" => self.step(self.shown.len() as isize),
            // Closing: Enter, like a click, applies nothing.
            "enter" if !self.closing => self.apply_selected(cx),
            "backspace" => {
                if self.query.pop().is_some() {
                    self.query_changed(cx);
                }
            }
            _ => {
                // Typed text only: no line breaks (the search box is one line).
                if let Some(ch) = k.key_char.as_ref().filter(|ch| !k.modifiers.control && !k.modifiers.alt && !ch.contains(breaks_line)) {
                    self.query.push_str(ch);
                    self.query_changed(cx);
                }
            }
        }
        self.online_upkeep(cx);
        cx.notify();
    }
}

/// Horizontal centre of a carousel card `rel` slots from the focused one
/// (focused cards `big` wide, others `small`), interpolated continuously so
/// the carousel glides while the offset spring moves.
fn slot_center(rel: f32, big: f32, small: f32, gap: f32) -> f32 {
    rel.signum() * (rel.abs() * (small + gap) + (big - small) / 2.0 * rel.abs().min(1.0))
}

/// How many carousel cards fit on either side of the focused one.
fn carousel_reach(sw: f32, small: f32, gap: f32) -> isize {
    ((sw / 2.0) / (small + gap)).ceil() as isize + 1
}

fn slot_width(rel: f32, big: f32, small: f32) -> f32 {
    small + (big - small) * (1.0 - rel.abs()).clamp(0.0, 1.0)
}

/// Carousel: where its cards are painted, the picker `shown` that far
/// (cards rise and fan out from the centre `(cx0, cy0)` as it appears) on
/// an output `sw` wide, corners scaled by `radius_scale` (the corner
/// setting).
#[derive(Copy, Clone)]
struct Carousel {
    cx0: f32,
    cy0: f32,
    small: f32,
    big: f32,
    gap: f32,
    shown: f32,
    sw: f32,
    radius_scale: f32,
}

impl Carousel {
    /// Box `(x, y, w, h)` of the card `rel` places from the focus.
    fn card(&self, rel: f32) -> (f32, f32, f32, f32) {
        let w = slot_width(rel, self.big, self.small);
        let h = w / CARD_ASPECT;
        let x = self.cx0 + slot_center(rel, self.big, self.small, self.gap) * (0.85 + 0.15 * self.shown) - w / 2.0;
        let y = self.cy0 - h / 2.0 + (1.0 - self.shown) * 50.0;
        (x, y, w, h)
    }

    /// Corner radius the card `rel` places from the focus is painted with
    /// (rounder in focus).
    fn radius(&self, rel: f32) -> f32 {
        (14.0 + 8.0 * (1.0 - rel.abs()).clamp(0.0, 1.0)) * self.radius_scale
    }

    /// Whether `p` is on the card `rel` places from the focus as painted
    /// ([`rounded_box_holds`]).
    fn holds(&self, rel: f32, p: (f32, f32)) -> bool {
        rounded_box_holds(self.card(rel), self.radius(rel), p)
    }

    /// Whether the card `rel` places from the focus is on screen.
    fn on_screen(&self, rel: f32) -> bool {
        let (x, _, w, _) = self.card(rel);
        x + w >= 0.0 && x <= self.sw
    }

    /// The slot (out of `lo..=hi`) whose card, painted with the focus at
    /// `offset`, holds `p`. Later cards are painted over earlier ones, so
    /// the frontmost card under `p` wins, and a card behind it is found
    /// only where it shows (also through a rounded corner of the one in
    /// front).
    fn slot_at(&self, p: (f32, f32), offset: f32, lo: usize, hi: usize) -> Option<usize> {
        (lo..=hi).rev().find(|&slot| {
            let rel = slot as f32 - offset;
            self.on_screen(rel) && self.holds(rel, p)
        })
    }
}

/// Whether `p` is on an upright `(x, y, w, h)` box painted with corners
/// rounded by `radius`: in the box and not in a corner its rounding cuts
/// away. A corner never rounds past half the shorter side (as painted).
fn rounded_box_holds((x, y, w, h): (f32, f32, f32, f32), radius: f32, p: (f32, f32)) -> bool {
    if !(p.0 >= x && p.0 <= x + w && p.1 >= y && p.1 <= y + h) {
        return false;
    }
    let r = radius.clamp(0.0, w.min(h) / 2.0);
    // The nearest point of the box shrunk by `r`: within `r` of it.
    let (cx, cy) = (p.0.clamp(x + r, x + w - r), p.1.clamp(y + r, y + h - r));
    (p.0 - cx).powi(2) + (p.1 - cy).powi(2) <= r * r
}

/// Slices layout (Omarchy-style): a large 16:9 preview with slanted slices
/// overlapping on either side.
#[derive(Copy, Clone)]
struct Slices {
    preview_x: f32,
    center_y: f32,
    expanded: (f32, f32),
    slice: (f32, f32),
    spacing: f32,
}

impl Slices {
    fn new(sw: f32, sh: f32, size: f32, center_y: f32) -> Self {
        let ew = (sw * 0.5 * size).min(sw * 0.86);
        let eh = (sh * 0.7).min(ew * 9.0 / 16.0);
        let slice = (ew * 0.28, eh * 0.94);
        Self { preview_x: (sw - ew) / 2.0, center_y, expanded: (ew, eh), slice, spacing: -slice.0 * 0.2 }
    }

    fn step(&self) -> f32 {
        self.slice.0 + self.spacing
    }

    /// How many slices fit on either side of the preview.
    fn reach(&self) -> isize {
        ((self.preview_x / self.step()).ceil() as isize).clamp(1, 6) + 1
    }

    /// Box `(x, y, w, h)` of the item `rel` (integer) places from the focus.
    fn box_at(&self, rel: f32) -> (f32, f32, f32, f32) {
        let (ew, eh) = self.expanded;
        let (w, h, x) = if rel.abs() < 1e-4 {
            (ew, eh, self.preview_x)
        } else if rel < 0.0 {
            (self.slice.0, self.slice.1, self.preview_x + rel * self.step())
        } else {
            (self.slice.0, self.slice.1, self.preview_x + ew + self.spacing + (rel - 1.0) * self.step())
        };
        (x, self.center_y - h / 2.0, w, h)
    }

    /// Interpolated box for a fractional position (the strip glides).
    fn lerp(&self, rel: f32) -> (f32, f32, f32, f32) {
        let a = rel.floor();
        let t = rel - a;
        let (l, r) = (self.box_at(a), self.box_at(a + 1.0));
        (l.0 + (r.0 - l.0) * t, l.1 + (r.1 - l.1) * t, l.2 + (r.2 - l.2) * t, l.3 + (r.3 - l.3) * t)
    }

    /// Whether the item `rel` places from the focus is on an output `sw`
    /// wide.
    fn on_screen(&self, rel: f32, sw: f32) -> bool {
        let [_, tr, _, bl] = self.outline(rel, 0.0);
        tr.0 >= 0.0 && bl.0 <= sw
    }

    /// The slanted outline the item `rel` places from the focus is painted
    /// as, `rise` lower (its pictures are slanted alike): top left, top
    /// right, bottom right, bottom left. The top edge leans [`SHEAR`] of
    /// the height to the right of the bottom one.
    fn outline(&self, rel: f32, rise: f32) -> [(f32, f32); 4] {
        let (x, y, w, h) = self.lerp(rel);
        let (y, lean) = (y + rise, SHEAR * h);
        let left = x - lean / 2.0;
        [(left + lean, y), (left + w + lean, y), (left + w, y + h), (left, y + h)]
    }

    /// The outline a press on the item `rel` places from the focus finds
    /// it in, `rise` lower: its frame ([`Self::outline`]), and with its
    /// `large` picture painted, that picture too. Both pictures are made
    /// slanted at their own shape and stretched to the item's box, so while
    /// the strip glides (the box between a slice's shape and the preview's)
    /// the large one leans less than the frame; the two share the box's top
    /// right and bottom left corners, so the one leaning less holds both.
    fn hit_outline(&self, rel: f32, rise: f32, large: bool) -> [(f32, f32); 4] {
        let [tl, tr, br, bl] = self.outline(rel, rise);
        if !large {
            return [tl, tr, br, bl];
        }
        // The large picture's lean: its share of the made picture's width
        // (its height's SHEAR beside its width), of the box's width.
        let (ew, eh) = self.expanded;
        let share = SHEAR * eh / (ew + SHEAR * eh);
        let lean = (tl.0 - bl.0).min(share * (tr.0 - bl.0));
        [(bl.0 + lean, tl.1), tr, (tr.0 - lean, bl.1), bl]
    }

    /// Whether `p` is on the item `rel` places from the focus as it is
    /// painted, `rise` lower, its `large` picture painted or not
    /// ([`Self::hit_outline`]).
    fn contains(&self, rel: f32, rise: f32, large: bool, p: (f32, f32)) -> bool {
        let [tl, tr, br, bl] = self.hit_outline(rel, rise, large);
        let h = bl.1 - tl.1;
        if h <= 0.0 || p.1 < tl.1 || p.1 > bl.1 {
            return false;
        }
        // The slanted sides at the pointer's height.
        let down = (p.1 - tl.1) / h;
        p.0 >= tl.0 + (bl.0 - tl.0) * down && p.0 <= tr.0 + (br.0 - tr.0) * down
    }

    /// The slot (out of `lo..=hi`) whose slice, painted with the focus at
    /// `offset` and `rise` lower (the slots in `large` with their large
    /// picture painted), holds `p`. Slices nearer the focus are painted
    /// over farther ones (of two as near, the later one), so they win.
    fn slot_at(&self, p: (f32, f32), offset: f32, rise: f32, lo: usize, hi: usize, large: LargeShown) -> Option<usize> {
        let mut front: Option<(f32, usize)> = None;
        for slot in lo..=hi {
            let rel = slot as f32 - offset;
            if front.is_some_and(|(d, _)| rel.abs() > d) {
                continue;
            }
            if self.contains(rel, rise, large.has(slot), p) {
                front = Some((rel.abs(), slot));
            }
        }
        front.map(|(_, slot)| slot)
    }
}

/// Slices: the slots whose large picture is painted (at most the two the
/// strip glides between).
#[derive(Copy, Clone, Default, Debug)]
struct LargeShown([Option<usize>; 2]);

impl LargeShown {
    fn add(&mut self, slot: usize) {
        if let Some(free) = self.0.iter_mut().find(|s| s.is_none()) {
            *free = Some(slot);
        }
    }

    fn has(&self, slot: usize) -> bool {
        self.0.contains(&Some(slot))
    }
}

// ── Rays and Arc ─────────────────────────────────────────────────────────

/// Rays: how open the fan is while the picker appears (0–1, then fully).
const RAYS_OPEN: f32 = 0.55;
/// Rays: the theme-coloured backdrop the seams between rays show.
const RAYS_SCRIM: f32 = 1.0;
/// Rays: the focused ray's picture is made at this share of its device size.
const RAYS_DETAIL: f32 = 0.8;
/// Rays: opacity of the rays beside the focused one, how much each further
/// one loses, and the least any keeps.
const RAYS_SIDE_ALPHA: f32 = 0.74;
const RAYS_FADE: f32 = 0.06;
const RAYS_MIN_ALPHA: f32 = 0.45;
/// Rays and Arc: how opaque what stands in for a picture that is not ready
/// is (the theme's raised surface).
const LOADING_ALPHA: f32 = 0.7;
/// Rays: badges sit this far out along a ray's middle.
const RAYS_BADGE_AT: f32 = 0.84;
/// Rays: the hub badge's diameter, ring and glass.
const RAYS_HUB_D: f32 = 58.0;
const RAYS_HUB_RING: f32 = 2.0;
const RAYS_HUB_GLASS: f32 = 0.96;
/// Width of the column badges are centred in.
const BADGE_COLUMN_W: f32 = 160.0;
/// The controls pill's height, and its distance from the output's edge
/// when it sits at the top (Arc) or the bottom (Rays).
const CONTROLS_H: f32 = 42.0;
const CONTROLS_EDGE: f32 = 26.0;
/// How far the controls travel while the picker appears.
const CONTROLS_RISE: f32 = 30.0;

/// Arc: the backdrop's theme-coloured scrim (and the veil while it loads).
const ARC_SCRIM: f32 = 0.52;
const ARC_VEIL: f32 = 0.6;
/// Arc: the preview fills the band between the controls and the cards (so
/// smaller cards leave it more room) up to this share of the output's
/// width; the gap around it, its corners and its picture's detail.
const ARC_PREVIEW_MAX: f32 = 0.7;
const ARC_PREVIEW_GAP: f32 = 30.0;
const ARC_PREVIEW_RADIUS: f32 = 18.0;
const ARC_PREVIEW_DETAIL: f32 = 0.9;
/// Arc: the least height its preview keeps; on a short output at a large
/// picker size the cards shrink to leave it.
const ARC_PREVIEW_MIN_H: f32 = 140.0;
/// Arc: card corners and the caption's gap below a card (a caption is cut
/// short to its box's width, as measured when it is laid out).
const ARC_CARD_RADIUS: f32 = 12.0;
/// Arc without its preview: a card this focused names its badges.
const ARC_BADGE_LABEL_FOCUS: f32 = 0.9;
const ARC_CAPTION_GAP: f32 = 8.0;
/// Carousel: its cards' element id (presses on them are remembered by it).
const CAROUSEL_ID: &str = "wall";
/// Slices: they rise this far while the picker appears.
const SLICES_RISE: f32 = 40.0;
/// Arc: the preview's element id (presses on it are remembered by it).
const ARC_PREVIEW_ID: &str = "arc-preview";
/// Arc: a caption's line height, in its text size (it is hit as a box this
/// tall under the card).
const ARC_CAPTION_LINE: f32 = 1.4;
/// Arc: the outline shows from this focus on (a turned card's outline
/// would not follow its turn; near the focus it is upright).
const ARC_OUTLINE_FROM: f32 = 0.7;
/// Arc: cards and preview rise this far while the picker appears.
const ARC_RISE: f32 = 60.0;
/// Arc: opacity of the cards beside the focused one, how much each further
/// one loses, and the least any keeps.
const ARC_SIDE_ALPHA: f32 = 0.86;
const ARC_FADE: f32 = 0.05;
const ARC_MIN_ALPHA: f32 = 0.5;
/// The check on the current wallpaper's preview: inset, size and glyph.
const CURRENT_INSET: f32 = 12.0;
const CURRENT_SIZE: f32 = 26.0;
const CURRENT_GLYPH: f32 = 15.0;

/// Opacity of an item `rel` slots from the focused one: `side` beside it,
/// losing `fade` per further slot down to `min`.
fn side_alpha(rel: f32, side: f32, fade: f32, min: f32) -> f32 {
    let d = rel.abs();
    if d <= 1.0 { 1.0 - (1.0 - side) * d } else { (side - fade * (d - 1.0)).max(min) }
}

/// What the Rays and Arc layers draw from, per frame.
struct PickerFrame<'a> {
    sw: f32,
    sh: f32,
    size: f32,
    offset: f32,
    /// How far the picker has appeared (0–1).
    alpha: f32,
    rtl: bool,
    palette: &'a mandara_theme::MandaraPalette,
    current: Option<&'a Path>,
    names: bool,
}

/// What becomes of the picker's retry wake-up, armed for `armed`, when the
/// window's next retry is `next`: `None` to leave it (the same moment),
/// else the moment to arm it for (`Some(None)`: cancel it).
fn rearm(armed: Option<Instant>, next: Option<Instant>) -> Option<Option<Instant>> {
    (armed != next).then_some(next)
}

/// How a sharper picture (`detail`, drawn once decoded) fades in at `e`
/// (0–1) over the picture that stands in for it, in an item drawn at
/// opacity `a` (its element's, which multiplies each picture's own): the
/// stand-in's own opacity (`None`: left out) and the sharper one's.
///
/// The two should look like one picture, `e` of the sharper over `1 − e`
/// of the stand-in, seen at `a`. GPUI has no group opacity (no offscreen
/// layer per item): each picture blends on its own, so two pictures each at
/// `a` cover more than `a` (and an opaque stand-in under a fading picture
/// covers more), and the item's coverage stepped when the sharper picture
/// decoded or the stand-in was dropped. With the sharper picture at
/// `y = a·e` and the stand-in at `x = (a − y)/(1 − y)`, both pictures
/// opaque, source-over gives exactly that group: the backdrop keeps
/// `(1 − x)(1 − y) = 1 − a`, the sharper picture weighs `y = a·e` and the
/// stand-in `(1 − y)·x = a·(1 − e)`. Returned relative to `a`: `e`, and
/// `(1 − e)/(1 − a·e)`; at `a = 1` the stand-in stays opaque. It is left
/// out once the sharper one alone is the picture (`e = 1`).
fn crossfade(detail_drawn: bool, e: f32, a: f32) -> (Option<f32>, f32) {
    if !detail_drawn {
        return (Some(1.0), e);
    }
    let (e, a) = (e.clamp(0.0, 1.0), a.clamp(0.0, 1.0));
    if e >= 1.0 {
        return (None, 1.0);
    }
    (Some((1.0 - e) / (1.0 - a * e)), e)
}

/// Arc: the opacities of the two wallpapers the spring is between, `t` of
/// the way from the base to the next, drawn as one picture seen at `a` (the
/// layer's opacity, which multiplies each): the next weighs `t` of it and
/// the base the rest ([`crossfade`]), once the next is drawn; until then the
/// base alone is the picture.
fn between(t: f32, a: f32, next_drawn: bool) -> [f32; 2] {
    if next_drawn { [crossfade(true, t, a).0.unwrap_or(0.0), t] } else { [1.0, t] }
}

/// Whether `c` breaks a line or a paragraph where text is laid out: the
/// control characters (line feed, carriage return, the bidi paragraph
/// separators, next line) and the line and paragraph separators.
fn breaks_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// `text` on one line: every line or paragraph break a space. A label
/// that is laid out on two lines paints past the box that takes its
/// clicks. Borrowed back when there is nothing to replace.
fn one_line(text: std::borrow::Cow<'_, str>) -> std::borrow::Cow<'_, str> {
    if text.contains(breaks_line) { text.replace(breaks_line, " ").into() } else { text }
}

/// How a wallpaper is named in the picker: its file name without the
/// extension, dashes and underscores spaced, on one line.
fn wallpaper_name(path: &Path) -> String {
    path.file_stem().map(|s| one_line(s.to_string_lossy()).replace(['-', '_'], " ")).unwrap_or_default()
}

/// The Arc caption of `path`: its name, made once (`captions`). It is cut
/// short where it is drawn, to the width of its box: a count of characters
/// says nothing of how wide they are.
fn caption(captions: &mut HashMap<PathBuf, gpui::SharedString>, path: &Path) -> gpui::SharedString {
    if let Some(c) = captions.get(path) {
        return c.clone();
    }
    let name: gpui::SharedString = wallpaper_name(path).into();
    captions.insert(path.to_path_buf(), name.clone());
    name
}

/// The slots from `reach` before `selected` to `reach` after it, of `n`.
fn slot_window(selected: usize, n: usize, reach: isize) -> (usize, usize) {
    let lo = (selected as isize - reach).max(0) as usize;
    let hi = ((selected as isize + reach).max(0) as usize).min(n.saturating_sub(1));
    (lo, hi)
}

/// A spring at `offset` (moving at `velocity`) heading for `target`, brought
/// to within `reach` slots of it: the displacement and the velocity shrink
/// by the same factor, so the spring keeps the shape of its motion over the
/// shorter way. Within reach it is unchanged.
fn within_reach(offset: f32, velocity: f32, target: f32, reach: f32) -> (f32, f32) {
    let away = offset - target;
    if away.abs() <= reach {
        return (offset, velocity);
    }
    let shrink = reach.max(0.0) / away.abs();
    (target + away * shrink, velocity * shrink)
}

/// The slot the spring at `offset` is nearest (of `n`, at least one): the
/// layouts draw the slots around it.
fn nearest_slot(offset: f32, n: usize) -> usize {
    (offset.round().max(0.0) as usize).min(n.saturating_sub(1))
}

/// The slot the Arc preview shows most, drawn from `base` (fully) with
/// `base + 1` over it (`t` opaque), each only when its picture is ready:
/// the one a click on the preview applies. None while neither shows at
/// least half of the preview (nothing ready yet, or only the next one,
/// still faint): a click then applies nothing.
fn preview_target(base: usize, t: f32, base_drawn: bool, next_drawn: bool) -> Option<usize> {
    let next = if next_drawn { t.clamp(0.0, 1.0) } else { 0.0 };
    let under = if base_drawn { 1.0 - next } else { 0.0 };
    if next_drawn && next >= 0.5 {
        Some(base + 1)
    } else if under >= 0.5 {
        Some(base)
    } else {
        None
    }
}

/// The Arc layout on a `sw × sh` output at picker size `size`, and the
/// preview's box between the controls and the cards. On a short output at
/// a large size the cards shrink so the preview keeps
/// [`ARC_PREVIEW_MIN_H`]; where even the smallest cards leave it less (a
/// tiny output), the preview is left out, the cards fit under the controls
/// and the focused card, raised and outlined, is the one a click applies.
fn arc_geometry(sw: f32, sh: f32, size: f32, rtl: bool) -> (fan::ArcLayout, Option<(f32, f32, f32, f32)>) {
    let top = CONTROLS_EDGE + CONTROLS_H + ARC_PREVIEW_GAP;
    let fitted = fan::ArcLayout::fit_size(sh, size, top + ARC_PREVIEW_MIN_H + ARC_PREVIEW_GAP);
    let arc = fan::ArcLayout::new(sw, sh, fitted, rtl);
    let preview = fan::preview_box(sw, top, arc.top() - ARC_PREVIEW_GAP, sw * ARC_PREVIEW_MAX);
    if preview.3 >= ARC_PREVIEW_MIN_H - 0.5 {
        return (arc, Some(preview));
    }
    (fan::ArcLayout::new(sw, sh, fan::ArcLayout::fit_size(sh, size, top), rtl), None)
}

/// Carousel: the side cards' and the focused card's widths and the gap
/// between cards at picker size `size` and focus ratio `focus` on a
/// `sw × sh` output. The focused card is at most [`CAROUSEL_MAX_W`] of the
/// width and short enough for it and the controls under it to stay on the
/// output; side cards are never wider than [`CAROUSEL_MIN_FOCUS`] times
/// less than it (which only shows on a small output at a large size, where
/// they were wider than the focused card).
fn carousel_metrics(sw: f32, sh: f32, size: f32, focus: f32) -> (f32, f32, f32) {
    let small = SMALL_W * size;
    // The card's bottom half, the gap and the controls under the centre.
    let below = sh - carousel_centre(sh) - CAROUSEL_CONTROLS_GAP - CONTROLS_H - CONTROLS_MARGIN;
    let big = (small * focus.clamp(CAROUSEL_MIN_FOCUS, CAROUSEL_MAX_FOCUS)).min(sw * CAROUSEL_MAX_W).min(2.0 * below * CARD_ASPECT).max(1.0);
    (small.min(big / CAROUSEL_MIN_FOCUS), big, GAP * size)
}

/// Carousel and Slices: the height their focused item is centred at.
fn carousel_centre(sh: f32) -> f32 {
    sh / 2.0 - CAROUSEL_RAISE
}

/// The slots within `reach` of `selected` (of `n`), the nearest last: the
/// thumbnail worker takes the most important job from the end.
fn slots_by_distance(selected: usize, n: usize, reach: isize) -> impl Iterator<Item = usize> {
    let sel = selected as isize;
    let n = n as isize;
    (0..=reach.max(0)).rev().flat_map(move |d| [sel + d, sel - d].into_iter().take(if d == 0 { 1 } else { 2 })).filter(move |&i| i >= 0 && i < n).map(|i| i as usize)
}

/// The picker's list as its job builders see it: the wallpapers and the
/// ones shown, slot by slot.
#[derive(Copy, Clone)]
struct JobList<'a> {
    all: &'a [PathBuf],
    shown: &'a [usize],
}

impl JobList<'_> {
    /// The wallpaper in `slot`, as a `w × h` job.
    fn job(&self, slot: usize, w: u32, h: u32) -> Job {
        (self.all[self.shown[slot]].clone(), w, h)
    }

    /// Pushes the `w × h` jobs of the slots within `reach` of `centre`, the
    /// farthest first (the worker takes the most important from the end).
    fn around(&self, jobs: &mut Vec<Job>, centre: usize, reach: isize, w: u32, h: u32) {
        jobs.extend(slots_by_distance(centre, self.shown.len(), reach).map(|slot| self.job(slot, w, h)));
    }
}

/// [`PickerView::jobs_key`] for the list as `list` holds it: what a
/// window's jobs depend on (the selection, the slot `near` the spring, how
/// far they reach, the sizes, the wallpapers there, and `extra`).
fn window_key(list: JobList, selected: usize, tag: u8, sizes: [u32; 4], near: usize, reach: isize, extra: usize) -> u64 {
    let n = list.shown.len();
    let (lo, _) = slot_window(selected.min(near), n, reach);
    let (_, hi) = slot_window(selected.max(near), n, reach);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (tag, sizes, selected, near, reach, extra).hash(&mut h);
    for &i in &list.shown[lo..=hi] {
        list.all[i].hash(&mut h);
    }
    h.finish()
}

/// Slices' jobs key and whether the selection is on screen (an output
/// `sw` wide, the strip `drawn` there): worked out once a frame, both the
/// key and the order ([`slices_jobs`]) follow it, so the waiting jobs are
/// put in their new order as soon as the selection comes on screen.
fn slices_key(list: JobList, slices: &Slices, selected: usize, drawn: &Drawn, sw: f32, sizes: [u32; 4]) -> (u64, bool) {
    let shown = slices.on_screen(selected as f32 - drawn.offset, sw);
    (window_key(list, selected, 3, sizes, drawn.near, drawn.reach, usize::from(shown)), shown)
}

/// Slices' jobs, the most important last: the slices around the
/// selection the spring heads for, then those drawn around the spring
/// (`drawn`), and the large pictures of the selection and its neighbours
/// after them once the selection is on screen (`shown`); until then (a
/// long jump still gliding) those wait behind every slice drawn.
fn slices_jobs(list: JobList, selected: usize, drawn: &Drawn, shown: bool, reach: isize, slice: (u32, u32), large: (u32, u32)) -> Vec<Job> {
    let mut jobs = Vec::new();
    if !shown {
        list.around(&mut jobs, selected, 1, large.0, large.1);
    }
    list.around(&mut jobs, selected, reach, slice.0, slice.1);
    list.around(&mut jobs, drawn.near, drawn.reach, slice.0, slice.1);
    if shown {
        list.around(&mut jobs, selected, 1, large.0, large.1);
    }
    jobs
}

/// Rays' jobs, the most important last: the large pictures (`detail`) of
/// the selection's neighbours, the thumbnails around the selection the
/// spring heads for, those of the rays drawn around `near` (the one the
/// spring is nearest), and the selection's large picture once it is drawn
/// (the thumbnail stands in for it until then).
fn rays_jobs(list: JobList, selected: usize, near: usize, reach: isize, detail: (u32, u32)) -> Vec<Job> {
    let mut jobs = Vec::new();
    list.around(&mut jobs, selected, 1, detail.0, detail.1);
    list.around(&mut jobs, selected, reach, 0, 0);
    list.around(&mut jobs, near, reach, 0, 0);
    if near == selected {
        jobs.push(list.job(selected, detail.0, detail.1));
    }
    jobs
}

/// What Arc draws: the cards' pictures, and the preview's (none when it is
/// left out).
#[derive(Copy, Clone)]
struct ArcSizes {
    card: (u32, u32),
    preview: Option<(u32, u32)>,
}

/// Arc's jobs, the most important last: the selection's and its
/// neighbours' large previews and backdrops, the cards around the
/// selection, the cards drawn around `near`, then the backdrops of the
/// wallpapers the spring is between (`base` and `next`) and the thumbnails
/// that stand in for their previews; and the selection's own preview once
/// it is drawn.
fn arc_jobs(list: JobList, selected: usize, near: usize, reach: isize, sizes: ArcSizes, base: usize, next: Option<usize>) -> Vec<Job> {
    let mut jobs = Vec::new();
    let blur = (BACKDROP_W, BACKDROP_H | BLUR_JOB);
    if let Some((w, h)) = sizes.preview {
        list.around(&mut jobs, selected, 1, w, h);
    }
    list.around(&mut jobs, selected, 1, blur.0, blur.1);
    list.around(&mut jobs, selected, reach, sizes.card.0, sizes.card.1);
    list.around(&mut jobs, near, reach, sizes.card.0, sizes.card.1);
    for slot in next.into_iter().chain([base]) {
        jobs.push(list.job(slot, blur.0, blur.1));
        if sizes.preview.is_some() {
            jobs.push(list.job(slot, 0, 0));
        }
    }
    if let (true, Some((w, h))) = (near == selected, sizes.preview) {
        jobs.push(list.job(selected, w, h));
    }
    jobs
}

/// The key under which the picker asked for no pictures at all.
const NO_JOBS: u64 = 0;

/// What a layout draws this frame: the spring's place (brought within
/// reach of the selection) and the slots around the one it is nearest.
#[derive(Copy, Clone, Debug)]
struct Drawn {
    offset: f32,
    near: usize,
    lo: usize,
    hi: usize,
    /// How far either side of `near` the slots drawn reach.
    reach: isize,
}

/// The slots a layout draws at spring `offset` (of `n`), `reach` being how
/// many fit either side of the focused one at rest: the one the spring is
/// nearest and `reach + 1` either side of it. Between two slots the one
/// past `reach` already turns in on one side; a window of `reach` around
/// the rounded offset would leave it out until the offset crosses the
/// half-way point, and it would pop in. Slots off screen are culled where
/// they are drawn.
fn drawn_window(offset: f32, n: usize, reach: isize) -> Drawn {
    let near = nearest_slot(offset, n);
    let (lo, hi) = slot_window(near, n, reach + 1);
    Drawn { offset, near, lo, hi, reach: reach + 1 }
}

impl PickerView {
    /// The offset spring brought to within `reach` slots of the selection
    /// ([`within_reach`]), and the slots then drawn ([`drawn_window`]). A long jump (End, Home, a page) glides over
    /// the last `reach` slots rather than over slots far from them, or past
    /// a window that is not on screen at all.
    fn offset_within(&mut self, offset: f32, reach: isize) -> Drawn {
        let target = self.selected as f32;
        let (pulled, velocity) = within_reach(offset, self.offset.velocity()[0], target, reach as f32);
        if pulled != offset {
            self.offset.snap_to(pulled);
            self.offset.set_target(target);
            self.offset.add_velocity([velocity, 0.0, 0.0, 0.0]);
        }
        drawn_window(pulled, self.shown.len(), reach)
    }

    /// Applies the wallpaper in `slot` (the one a preview shows), selecting it.
    fn apply_slot(&mut self, slot: usize, cx: &mut Context<Self>) {
        if self.closing || slot >= self.shown.len() {
            return;
        }
        self.selected = slot;
        self.apply_selected(cx);
    }

    fn by_distance(&self, reach: isize) -> impl Iterator<Item = usize> + use<> {
        slots_by_distance(self.selected, self.shown.len(), reach)
    }

    /// A key for the jobs of a layout (`tag`) at the given sizes, drawn
    /// around `near` and heading for the selection, `reach` slots either
    /// side of each (and anything else the jobs depend on in `extra`).
    fn jobs_key(&self, tag: u8, sizes: [u32; 4], near: usize, reach: isize, extra: usize) -> u64 {
        window_key(self.job_list(), self.selected, tag, sizes, near, reach, extra)
    }

    /// The list as the job builders see it.
    fn job_list(&self) -> JobList<'_> {
        JobList { all: &self.all, shown: &self.shown }
    }

    /// Asks the thumbnail worker for the picker's pictures (`jobs` builds
    /// them, the most important last) when `key` is new or the worker
    /// finished something since. While the picker closes or shows nothing,
    /// its waiting jobs are dropped instead: none of them could be seen.
    fn want_jobs(&mut self, key: u64, jobs: impl FnOnce(&Self) -> Vec<Job>, cx: &mut Context<Self>) {
        let idle = self.closing || self.shown.is_empty();
        if !self.jobs_due(if idle { NO_JOBS } else { key }) {
            return;
        }
        let jobs = if idle { Vec::new() } else { jobs(self) };
        let retry = self.thumbs.read(cx).next_retry(&jobs);
        self.wake_for_retry(retry, cx);
        self.thumbs.update(cx, |t, cx| t.request_window(jobs, cx));
    }

    /// Asks for the window's jobs again at `at` (a picture that failed for
    /// a passing reason may be tried then), replacing any earlier wake-up;
    /// `None` cancels it.
    fn wake_for_retry(&mut self, at: Option<Instant>, cx: &mut Context<Self>) {
        let Some(at) = rearm(self.retry_wake.as_ref().map(|(when, _)| *when), at) else { return };
        self.retry_wake = at.map(|at| {
            let wait = at.saturating_duration_since(Instant::now());
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.retry_wake = None;
                    this.jobs_dirty = true;
                    cx.notify();
                });
            });
            (at, task)
        });
    }

    /// Selects `slot`, or applies it when it is already selected.
    fn pick(&mut self, slot: usize, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if self.selected == slot {
            self.apply_selected(cx);
        } else {
            self.selected = slot;
            self.online_upkeep(cx);
        }
        cx.notify();
    }

    /// A press on `slot` of the element `on`, in a frame drawn from the
    /// list's generation `drawn` ([`Presses`]).
    fn press(&mut self, on: &'static str, drawn: u64, slot: Option<usize>) {
        let mut presses = std::mem::take(&mut self.presses);
        presses.press(on, drawn, slot, &self.shown, &|i| self.identity(i), self.closing);
        self.presses = presses;
    }

    /// Which wallpaper index `i` of `all` is: a Wallhaven result by its id
    /// (its preview and its full picture are the same wallpaper), a local
    /// one by its path.
    fn identity(&self, i: usize) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match self.online.walls.get(i).filter(|_| self.source == Source::Wallhaven) {
            Some(wall) => (0u8, wall.id.as_str()).hash(&mut h),
            None => (1u8, self.all.get(i)).hash(&mut h),
        }
        h.finish()
    }

    /// A release on `slot` of the element `on`, in a frame drawn from
    /// `drawn`: picks it when the press was on the same wallpaper there
    /// ([`Presses`]).
    fn release(&mut self, on: &'static str, drawn: u64, slot: Option<usize>, cx: &mut Context<Self>) {
        let mut presses = std::mem::take(&mut self.presses);
        let picked = presses.release(on, drawn, slot, &self.shown, &|i| self.identity(i), self.closing);
        self.presses = presses;
        if let Some(slot) = picked {
            self.pick(slot, cx);
        }
    }

    /// One layer that takes the clicks of the items `hit` finds under the
    /// pointer (as they are painted): a press on one is kept inside the
    /// picker, a press `inside` the layout but on none of them does nothing
    /// (a seam), and any other press reaches the picker's dismissing root.
    /// With `hover`, the pointer shows the hand over an item.
    fn click_layer(&self, id: &'static str, hit: impl Fn((f32, f32)) -> Option<usize> + Copy + 'static, inside: impl Fn((f32, f32)) -> bool + 'static, hover: bool, cx: &mut Context<Self>) -> AnyElement {
        let drawn = self.presses.list;
        let at = |p: gpui::Point<gpui::Pixels>| (f32::from(p.x), f32::from(p.y));
        div()
            .id(id)
            .absolute()
            .inset_0()
            .when(hover && self.over_item, |el| el.cursor_pointer())
            .when(hover, |el| {
                el.on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                    let over = hit(at(e.position)).is_some();
                    if over != this.over_item {
                        this.over_item = over;
                        cx.notify();
                    }
                }))
            })
            // Presses of any button on what is painted stay inside the
            // picker (a right press on an item must not dismiss it, see
            // [`crate::dismiss::KeepInside`]); only the left one is a click.
            .on_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                let p = at(e.position);
                let slot = hit(p);
                if e.button == MouseButton::Left {
                    this.press(id, drawn, slot);
                }
                if slot.is_some() || inside(p) {
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| this.release(id, drawn, hit(at(e.position())), cx)))
            .into_any_element()
    }

    /// The video / generated badges and the unreadable mark of a wallpaper,
    /// stacked in a column centred on `(x, y)`.
    fn marks(&self, path: &Path, unreadable: bool, label: bool, at: (f32, f32), alpha: f32, palette: &mandara_theme::MandaraPalette) -> Option<AnyElement> {
        let is_video = mandara_media::is_video(path);
        let is_generated = self.generated.contains(path);
        if !is_video && !is_generated && !unreadable {
            return None;
        }
        Some(
            div()
                .absolute()
                .left(px(at.0 - BADGE_COLUMN_W / 2.0))
                .top(px(at.1 - BADGE_H))
                .w(px(BADGE_COLUMN_W))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(crate::kit::tokens::XS))
                .opacity(alpha)
                .when(is_video, |el| el.child(video_badge(palette, label).relative().top(px(0.0)).inset_start(px(0.0))))
                .when(is_generated, |el| el.child(generated_badge(palette, label).relative().bottom(px(0.0)).inset_start(px(0.0))))
                .when(unreadable, |el| el.child(icon("close", UNREADABLE_GLYPH, palette.on_surface_variant.with_alpha(UNREADABLE_ALPHA))))
                .into_any_element(),
        )
    }

    /// Rays: the wallpapers as wedges fanning out from a hub at the top
    /// centre, the focused one widest and pointing down; the seams show a
    /// theme-coloured backdrop. Each wedge is its picture cut on the GPU.
    fn rays_layer(&mut self, f: &PickerFrame, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![div().absolute().inset_0().bg(frame_color(f.palette).with_alpha(RAYS_SCRIM * f.alpha).hsla()).into_any_element()];
        let rays = fan::Rays::new(f.sw, f.sh, f.size, RAYS_OPEN + (1.0 - RAYS_OPEN) * f.alpha, f.rtl);
        if !self.shown.is_empty() {
            // The focused ray's picture, made for its size at rest and framed
            // as its thumbnail, which stands in for it until it is ready.
            let rest = fan::Rays::new(f.sw, f.sh, f.size, 1.0, f.rtl);
            let (_, _, fw, fh) = rest.frame(rest.span(0.0));
            let (bw, bh) = picker_size(fw * RAYS_DETAIL, fh * RAYS_DETAIL, window.scale_factor());
            let detail_job = bh | PICKER_JOB | FRAMED_JOB;
            let reach = rays.reach();
            // The rays on screen are drawn around the spring; their
            // thumbnails come first, then those around the selection it is
            // heading for, and the large pictures of the selection and its
            // neighbours.
            let d = self.offset_within(f.offset, reach);
            let (offset, lo, hi) = (d.offset, d.lo, d.hi);
            self.want_jobs(self.jobs_key(1, [bw, bh, 0, 0], d.near, d.reach, 0), |this| rays_jobs(this.job_list(), this.selected, d.near, d.reach, (bw, detail_job)), cx);
            let thumbs = self.thumbs.read(cx);
            let mut marks = Vec::new();
            for slot in lo..=hi {
                let path = &self.all[self.shown[slot]];
                let rel = slot as f32 - offset;
                let span = rays.span(rel);
                if !rays.visible(span) {
                    // Off screen for now, about to turn in.
                    if let Some(p) = thumbs.get(path) {
                        self.retained.keep(p);
                    }
                    continue;
                }
                let (x, y, w, h) = rays.frame(span);
                let e = (1.0 - rel.abs()).clamp(0.0, 1.0);
                let thumb = thumbs.get(path);
                let detail = thumbs.get_at(path, bw, detail_job).filter(|_| e > 0.0);
                for p in thumb.into_iter().chain(detail) {
                    self.retained.mark(p);
                }
                let unreadable = thumb.is_none() && detail.is_none() && thumbs.failed(path);
                // A picture shows once GPUI has decoded it, not when its file
                // is made: until then the thumbnail stays under the large one,
                // and the placeholder under both.
                let (thumb, detail) = (thumb.map(|p| crate::image_cache::picture(p, cx)), detail.map(|p| crate::image_cache::picture(p, cx)));
                let detail_drawn = detail.as_ref().is_some_and(|d| d.1);
                let drawn = detail_drawn || thumb.as_ref().is_some_and(|t| t.1);
                let alpha = side_alpha(rel, RAYS_SIDE_ALPHA, RAYS_FADE, RAYS_MIN_ALPHA) * f.alpha;
                if !drawn {
                    // Not drawn yet: the ray's own outline (the output cut by
                    // the same two lines its picture is cut by), filled.
                    let outline = rays.outline(span);
                    let fill = f.palette.surface_container_high.fade(LOADING_ALPHA * alpha).hsla();
                    out.push(
                        gpui::canvas(
                            |_, _, _| {},
                            move |_, _, window, _| {
                                let mut b = gpui::PathBuilder::fill();
                                for (i, &(x, y)) in outline.iter().enumerate() {
                                    if i == 0 { b.move_to(point(px(x), px(y))) } else { b.line_to(point(px(x), px(y))) }
                                }
                                b.close();
                                if let Ok(path) = b.build() {
                                    window.paint_path(path, fill);
                                }
                            },
                        )
                        .absolute()
                        .inset_0()
                        .into_any_element(),
                    );
                }
                if thumb.is_some() || detail.is_some() {
                    let (under, over) = crossfade(detail_drawn, e, alpha);
                    let picture = div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .opacity(alpha)
                        .when_some(thumb.zip(under), |el, ((p, _), under)| el.child(img(p).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(under)))
                        .when_some(detail, |el, (p, _)| el.child(img(p).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(over)));
                    out.push(fan::cut(picture, rays.cuts(span)).into_any_element());
                }
                marks.extend(self.marks(path, unreadable, e > 0.5, rays.anchor(span, RAYS_BADGE_AT), alpha, f.palette));
            }
            // The focus's and its neighbours' large pictures stay ready.
            for slot in self.by_distance(1) {
                if let Some(p) = thumbs.get_at(&self.all[self.shown[slot]], bw, detail_job) {
                    self.retained.keep(p);
                }
            }
            // One layer takes the clicks: the ray painted under the pointer,
            // its seams excluded ([`fan::Rays::contains`]). A press on a seam
            // is inside the fan and does nothing; one outside it dismisses
            // the picker.
            let ray_at = move |p: (f32, f32)| rays.slot_at(p, offset, lo, hi);
            out.push(self.click_layer("rays", ray_at, move |p| rays.in_fan(p, offset, lo, hi), false, cx));
            out.extend(marks);
        }
        // The hub: which wallpaper of how many.
        let (hx, hy) = rays.hub;
        let total = self.shown.len();
        out.push(
            div()
                .absolute()
                .left(px(hx - RAYS_HUB_D / 2.0))
                .top(px(hy - RAYS_HUB_D / 2.0))
                .size(px(RAYS_HUB_D))
                .rounded_full()
                .bg(frame_color(f.palette).with_alpha(RAYS_HUB_GLASS).hsla())
                .border(px(RAYS_HUB_RING))
                .border_color(f.palette.primary.hsla())
                .shadow(vec![BoxShadow { color: gpui::black().opacity(0.28), offset: point(px(0.0), px(crate::kit::tokens::XS)), blur_radius: px(crate::kit::tokens::LG), spread_radius: px(0.0), inset: false }])
                .opacity(f.alpha)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .font_features(crate::fonts::tabular_nums())
                // Over the rays: the pointer is on the hub, not on the ray
                // under it, so a release here applies nothing.
                .block_mouse_except_scroll()
                .keep_inside()
                .child(div().text_size(px(text::title())).font_weight(FontWeight::SEMIBOLD).line_height(px(text::title())).child(format!("{}", (self.selected + 1).min(total))))
                .child(div().text_size(px(text::caption())).line_height(px(text::caption())).text_color(f.palette.on_surface_variant.hsla()).child(format!("/ {total}")))
                .into_any_element(),
        );
        out
    }

    /// Arc: the focused wallpaper blurred behind everything, a large
    /// preview of it, and portrait cards along a shallow arc at the bottom,
    /// each turned (on the GPU) to follow it.
    fn arc_layer(&mut self, f: &PickerFrame, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![div().absolute().inset_0().bg(frame_color(f.palette).with_alpha(ARC_VEIL * f.alpha).hsla()).into_any_element()];
        if self.shown.is_empty() {
            return out;
        }
        let scale = window.scale_factor();
        let (arc, preview) = arc_geometry(f.sw, f.sh, f.size, f.rtl);
        let (cw, ch) = arc.focused_size();
        let (cjw, cjh) = picker_size(cw, ch, scale);
        let card_job = cjh | PICKER_JOB;
        // The preview's picture is framed as the thumbnail, which stands in
        // for it while it is made (the two look alike).
        let (pjw, pjh) = preview.map(|p| picker_size(p.2 * ARC_PREVIEW_DETAIL, p.3 * ARC_PREVIEW_DETAIL, scale)).unwrap_or((0, 0));
        let preview_job = pjh | PICKER_JOB | FRAMED_JOB;
        let reach = arc.reach();
        let d = self.offset_within(f.offset, reach);
        let (offset, lo, hi) = (d.offset, d.lo, d.hi);
        // The backdrop and preview cross-fade between the two wallpapers the
        // spring is between.
        let n = self.shown.len();
        let base = (offset.floor().max(0.0) as usize).min(n - 1);
        let t = (offset - base as f32).clamp(0.0, 1.0);
        let next = (base + 1 < n && t > 0.0).then_some(base + 1);
        // What is drawn comes first: the cards around the spring, then the
        // backdrop and preview of the wallpapers it is between, their
        // thumbnails standing in for the preview; before them, the cards
        // around the selection and its (and its neighbours') large pictures.
        let sizes = ArcSizes { card: (cjw, card_job), preview: preview.map(|_| (pjw, preview_job)) };
        self.want_jobs(self.jobs_key(2, [cjw, cjh, pjw, pjh], d.near, d.reach, base * 2 + usize::from(next.is_some())), |this| arc_jobs(this.job_list(), this.selected, d.near, d.reach, sizes, base, next), cx);
        let thumbs = self.thumbs.read(cx);
        let rise = (1.0 - f.alpha) * ARC_RISE;
        let layers = [Some(base), next];
        let mut drawn = [false; 2];
        let mut preview_el = preview.map(|(px_, py_, pw, ph)| {
            div()
                .id(ARC_PREVIEW_ID)
                .absolute()
                .left(px(px_))
                .top(px(py_ + rise))
                .w(px(pw))
                .h(px(ph))
                .rounded(px(crate::style::radius(ARC_PREVIEW_RADIUS)))
                .bg(f.palette.surface_container_high.fade(0.6).hsla())
                .shadow(vec![BoxShadow { color: gpui::black().opacity(0.32), offset: point(px(0.0), px(crate::kit::tokens::MD)), blur_radius: px(crate::kit::tokens::XXL * 1.5), spread_radius: px(0.0), inset: false }])
                .opacity(f.alpha)
        });
        // Each layer's backdrop (blurred) and the preview's picture: its own
        // picture over the thumbnail (framed alike), which shows until GPUI
        // has decoded the picture; what the preview has drawn is what
        // shows, not which files exist. Under a drawn picture the thumbnail
        // would only add to its opacity: it is left out then.
        let mut blurs: [Option<(gpui::ImageSource, bool)>; 2] = [None, None];
        let mut pictures: [smallvec::SmallVec<[gpui::ImageSource; 2]>; 2] = Default::default();
        for (i, slot) in layers.into_iter().enumerate() {
            let Some(slot) = slot else { continue };
            let path = &self.all[self.shown[slot]];
            if let Some(blur) = thumbs.get_at(path, BACKDROP_W, BACKDROP_H | BLUR_JOB) {
                self.retained.mark(blur);
                blurs[i] = Some(crate::image_cache::picture(blur, cx));
            }
            if preview_el.is_none() {
                continue;
            }
            let detail = thumbs.get_at(path, pjw, preview_job);
            let thumb = thumbs.get(path);
            for p in detail.into_iter().chain(thumb) {
                self.retained.mark(p);
            }
            let detail = detail.map(|p| crate::image_cache::picture(p, cx));
            let thumb = thumb.map(|p| crate::image_cache::picture(p, cx));
            let detail_drawn = detail.as_ref().is_some_and(|d| d.1);
            drawn[i] = detail_drawn || thumb.as_ref().is_some_and(|t| t.1);
            pictures[i].extend(thumb.filter(|_| !detail_drawn).into_iter().chain(detail).map(|(src, _)| src));
        }
        let blur_weights = between(t, f.alpha, blurs[1].as_ref().is_some_and(|b| b.1));
        let preview_weights = between(t, f.alpha, drawn[1] && next.is_some());
        for (i, blur) in blurs.into_iter().enumerate() {
            if let Some((src, _)) = blur {
                out.push(img(src).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(blur_weights[i] * f.alpha).into_any_element());
            }
        }
        if let Some(mut el) = preview_el.take() {
            let rounded = px(crate::style::radius(ARC_PREVIEW_RADIUS));
            for (i, layer) in pictures.into_iter().enumerate() {
                for src in layer {
                    el = el.child(img(src).absolute().inset_0().size_full().rounded(rounded).object_fit(ObjectFit::Cover).opacity(preview_weights[i]));
                }
            }
            preview_el = Some(el);
        }
        // The focus's and its neighbours' backdrops and previews stay ready.
        for slot in self.by_distance(1) {
            let path = &self.all[self.shown[slot]];
            for p in thumbs.get_at(path, BACKDROP_W, BACKDROP_H | BLUR_JOB).into_iter().chain(thumbs.get_at(path, pjw, preview_job)) {
                self.retained.keep(p);
            }
        }
        out.push(div().absolute().inset_0().bg(frame_color(f.palette).with_alpha(ARC_SCRIM * f.alpha).hsla()).into_any_element());
        // The preview's badges, check and click are the wallpaper it shows
        // most of the ones it has drawn; while it has drawn too little of
        // any, a click on it applies nothing.
        if let Some(el) = preview_el {
            let target = preview_target(base, t, drawn[0], drawn[1] && next.is_some());
            let target_path = target.map(|slot| self.all[self.shown[slot]].as_path());
            // The wallpaper this frame paints there (its identity).
            let painted = target.map(|slot| self.identity(self.shown[slot]));
            let is_current = target_path.is_some() && f.current == target_path;
            let drawn_list = self.presses.list;
            // Presses count only on the preview as painted, its rounded
            // corners cut away: one beside them (in its box) is on the
            // backdrop and dismisses the picker.
            let preview_box = preview.map(|(x, y, w, h)| (x, y + rise, w, h)).unwrap_or_default();
            let preview_radius = crate::style::radius(ARC_PREVIEW_RADIUS);
            let on_preview = move |p: gpui::Point<gpui::Pixels>| rounded_box_holds(preview_box, preview_radius, (f32::from(p.x), f32::from(p.y)));
            let el = el
                .when(target_path.is_some_and(mandara_media::is_video), |el| el.child(video_badge(f.palette, true).inset_start(px(BADGE_INSET))))
                .when(target_path.is_some_and(|p| self.generated.contains(p)), |el| el.child(generated_badge(f.palette, true).inset_start(px(BADGE_INSET))))
                .when(is_current, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(CURRENT_INSET))
                            .inset_end(px(CURRENT_INSET))
                            .size(px(CURRENT_SIZE))
                            .rounded_full()
                            .bg(f.palette.primary.hsla())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("check", CURRENT_GLYPH, f.palette.on_primary)),
                    )
                })
                .when(target.is_some() && self.over_preview, |el| el.cursor_pointer())
                .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                    let over = on_preview(e.position);
                    if over != this.over_preview {
                        this.over_preview = over;
                        cx.notify();
                    }
                }))
                // A press of any button on the painted preview stays inside
                // the picker even before a picture shows; only a release on
                // the same wallpaper applies it. Only the wallpaper this
                // frame painted: a press or release once another is in its
                // place picks nothing.
                .on_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if !on_preview(e.position) {
                        return;
                    }
                    cx.stop_propagation();
                    if e.button == MouseButton::Left {
                        let target = target.filter(|&slot| this.shown.get(slot).map(|&i| this.identity(i)) == painted);
                        this.press(ARC_PREVIEW_ID, drawn_list, target);
                    }
                }))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                    let target = target.filter(|&slot| this.shown.get(slot).map(|&i| this.identity(i)) == painted && on_preview(e.position()));
                    let mut presses = std::mem::take(&mut this.presses);
                    let picked = presses.release(ARC_PREVIEW_ID, drawn_list, target, &this.shown, &|i| this.identity(i), this.closing);
                    this.presses = presses;
                    if let Some(slot) = picked {
                        this.apply_slot(slot, cx);
                    }
                    cx.notify();
                }));
            out.push(el.into_any_element());
        }
        // Far cards first so nearer ones overlap them.
        let radius = crate::style::radius(ARC_CARD_RADIUS);
        let caption_h = text::label() * ARC_CAPTION_LINE;
        let shape = fan::CardShape { radius, caption: f.names.then_some((ARC_CAPTION_GAP, ARC_CAPTION_GAP, caption_h)) };
        let loading = f.palette.surface_container_high;
        let mut order: smallvec::SmallVec<[usize; 72]> = (lo..=hi).collect();
        order.sort_by(|a, b| (*b as f32 - offset).abs().total_cmp(&(*a as f32 - offset).abs()));
        let mut card_marks = Vec::new();
        for slot in order {
            let path = &self.all[self.shown[slot]];
            let rel = slot as f32 - offset;
            let card = arc.card(rel);
            let (w, h) = card.size;
            let (x, y) = (card.centre.0 - w / 2.0, card.centre.1 - h / 2.0 + rise);
            let picture = thumbs.get_at(path, cjw, card_job);
            if !arc.paints(rel, rise) {
                // Off screen for now, about to slide in (and taking no
                // presses: [`fan::ArcLayout::card_at`] asks the same).
                if let Some(p) = picture {
                    self.retained.keep(p);
                }
                continue;
            }
            let unreadable = picture.is_none() && thumbs.failed_at(path, cjw, card_job);
            if let Some(p) = picture {
                self.retained.mark(p);
            }
            let picture = picture.map(|p| crate::image_cache::picture(p, cx));
            let drawn = picture.as_ref().is_some_and(|p| p.1);
            let alpha = side_alpha(rel, ARC_SIDE_ALPHA, ARC_FADE, ARC_MIN_ALPHA) * f.alpha;
            let outline = ((card.focus - ARC_OUTLINE_FROM) / (1.0 - ARC_OUTLINE_FROM)).clamp(0.0, 1.0);
            let caption = f.names.then(|| caption(&mut self.captions, path));
            // The preview carries the focused wallpaper's badges; without
            // one, each card carries its own, upright (round, so a turn does
            // not show) at the spot of the card they mark, which follows its
            // turn. A badge drawn inside the card would be split: its glyph
            // turned with the card, its round backdrop not.
            let raised = fan::Card { centre: (card.centre.0, card.centre.1 + rise), ..card };
            if preview.is_none() {
                card_marks.extend(self.marks(path, false, card.focus > ARC_BADGE_LABEL_FOCUS, raised.world((0.0, BADGE_INSET + BADGE_H - h / 2.0)), alpha, f.palette));
            }
            let marks = unreadable.then(|| div().absolute().inset_0().flex().items_center().justify_center().child(icon("close", UNREADABLE_GLYPH, f.palette.on_surface_variant.with_alpha(UNREADABLE_ALPHA))));
            // Until its picture is ready, the card's turned outline is
            // filled where the picture will be (fills are not turned with
            // the card; this is painted turned).
            let placeholder = (!drawn).then(|| {
                let fill = loading.with_alpha(LOADING_ALPHA).hsla();
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        if let Some(path) = raised.path(shape) {
                            window.paint_path(path, fill);
                        }
                    },
                )
                .absolute()
                .inset_0()
            });
            // The click layer below finds the card under a click as it is
            // painted (turned, rounded, with its caption); the card's own
            // box is upright.
            let el = div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .rounded(px(radius))
                .border_2()
                .border_color(gpui::white().opacity(0.9 * outline))
                .opacity(alpha)
                .shadow(vec![BoxShadow { color: gpui::black().opacity(0.3), offset: point(px(0.0), px(crate::kit::tokens::SM)), blur_radius: px(crate::kit::tokens::XL), spread_radius: px(-crate::kit::tokens::XS), inset: false }])
                .when_some(placeholder, |el, p| el.child(p))
                .when_some(picture, |el, (p, _)| el.child(img(p).absolute().inset_0().size_full().rounded(px(radius)).object_fit(ObjectFit::Cover)))
                .when_some(marks, |el, m| el.child(m))
                .when_some(caption, |el, c| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(h + ARC_CAPTION_GAP))
                            .left(px(-ARC_CAPTION_GAP))
                            .w(px(w + 2.0 * ARC_CAPTION_GAP))
                            .h(px(caption_h))
                            // Cut short (…) to the box that takes its clicks,
                            // by measured width; nothing is drawn past it.
                            // Laid out as a block, not a flex row: a flex
                            // item would be as wide as its whole name and
                            // never be cut. No overflow clip: a clip is
                            // upright, the caption turns with its card.
                            .text_center()
                            .line_height(px(caption_h))
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(text::label()))
                            .font_weight(if card.focus > 0.5 { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .text_color(f.palette.on_surface.with_alpha(ARC_SIDE_ALPHA + (1.0 - ARC_SIDE_ALPHA) * card.focus).hsla())
                            .child(c),
                    )
                });
            out.push(fan::turned(el, card.angle).into_any_element());
        }
        // One layer over the cards takes their clicks, finding the card
        // under the pointer as it is painted, the nearest first; a press
        // elsewhere reaches the preview or dismisses the picker.
        out.extend(card_marks);
        let card_at = move |p: (f32, f32)| arc.card_at(p, offset, rise, lo, hi, shape);
        out.push(self.click_layer("arc-cards", card_at, |_| false, true, cx));
        out
    }
}

impl Render for PickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Frame timing (`diagnostics frames`), like the shell's own views.
        let _frame = crate::plugins::diagnostics::frame(cx.entity_id().as_u64());
        let vp = window.viewport_size();
        let (sw, sh) = (f32::from(vp.width), f32::from(vp.height));
        if !self.first.ready((sw, sh)) && !self.closing {
            window.request_animation_frame();
            return div().id("picker-root").size_full().track_focus(&self.focus).into_any_element();
        }
        let palette = mandara_core::frame_palette(window, cx);
        let f = fonts(cx);
        let cfg = config(cx).read(cx).snapshot();
        // Exit without overshoot; the entrance keeps its spring.
        self.appear.set_config(if self.closing { SpringConfig::critical(420.0) } else { PICKER_SPRING });
        self.appear.set_target(if self.closing { 0.0 } else { 1.0 });
        self.offset.set_target(self.selected as f32);
        let dt = self.clock.tick(Instant::now());
        let moving = self.appear.step(dt) | self.offset.step(dt);
        if self.closing && self.appear.value() <= 0.01 {
            release_picker_pruned();
            let mut released = false;
            for path in self.retained.drain() {
                crate::image_cache::evict_path(&path, window, cx);
                released = true;
            }
            // The pictures' decoded pixels are back with the allocator: hand
            // what it can of them back to the system (coalesced, off the UI).
            if released {
                mandara_services::memory::request_trim();
            }
            window.remove_window();
            return div().id("picker-root").size_full().into_any_element();
        }
        if moving {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }
        // What this frame draws or still wants is marked below; the rest is
        // released at its end.
        self.retained.begin_frame();
        let appear = self.appear.value().clamp(0.0, 1.2);
        let shown_alpha = appear.min(1.0);
        let offset = self.offset.value();
        let (cx0, cy0) = (sw / 2.0, carousel_centre(sh));
        let style = cfg.wallpaper.picker_style;
        let size = cfg.wallpaper.picker_size.clamp(0.6, 1.6);
        // Carousel metrics.
        let (small, big, gap) = carousel_metrics(sw, sh, size, cfg.wallpaper.picker_focus);
        // Slices metrics.
        let slices = Slices::new(sw, sh, size, cy0);
        let reach = match style {
            mandara_config::PickerStyle::Carousel => carousel_reach(sw, small, gap),
            mandara_config::PickerStyle::Slices => slices.reach(),
            // Rays and Arc work out their own.
            mandara_config::PickerStyle::Rays | mandara_config::PickerStyle::Arc => 0,
        };
        // Nothing shown, or closing: the picker's waiting pictures are
        // dropped (the layouts ask for theirs below otherwise).
        if self.closing || self.shown.is_empty() {
            self.want_jobs(NO_JOBS, |_| Vec::new(), cx);
        }

        let current = cfg.wallpaper.path.clone();
        let mut cards: Vec<AnyElement> = Vec::new();
        let mut layer: Vec<AnyElement> = Vec::new();
        if matches!(style, mandara_config::PickerStyle::Rays | mandara_config::PickerStyle::Arc) {
            let frame = PickerFrame { sw, sh, size, offset, alpha: shown_alpha, rtl: mandara_i18n::language().is_rtl(), palette: &palette, current: current.as_deref(), names: cfg.wallpaper.picker_names };
            layer = if style == mandara_config::PickerStyle::Rays { self.rays_layer(&frame, window, cx) } else { self.arc_layer(&frame, window, cx) };
        }
        if style == mandara_config::PickerStyle::Slices && !self.shown.is_empty() {
            // Slanted variants at device-pixel sizes (quantized so the cache
            // keys stay stable), the preview one a bit under full resolution.
            let scale = window.scale_factor();
            let q8 = |v: f32| ((v * scale / 8.0).round() * 8.0).max(8.0) as u32;
            let (sjw, sjh) = (q8(slices.slice.0), q8(slices.slice.1));
            let (bjw, bjh) = (q8(slices.expanded.0 * 0.8), q8(slices.expanded.1 * 0.8));
            // The slices drawn around the spring come first, then those
            // around the selection; its and its neighbours' large ones
            // before both once it is drawn, after both until then.
            let d = self.offset_within(offset, reach);
            let (offset, lo, hi) = (d.offset, d.lo, d.hi);
            let (key, selected_shown) = slices_key(self.job_list(), &slices, self.selected, &d, sw, [sjw, sjh, bjw, bjh]);
            self.want_jobs(key, |this| slices_jobs(this.job_list(), this.selected, &d, selected_shown, reach, (sjw, sjh), (bjw, bjh)), cx);
            let thumbs = self.thumbs.read(cx);
            let rise = (1.0 - shown_alpha) * SLICES_RISE;
            // Far slices first so nearer ones overlap them.
            let mut order: smallvec::SmallVec<[usize; 24]> = (lo..=hi).collect();
            order.sort_by(|a, b| (*b as f32 - offset).abs().total_cmp(&(*a as f32 - offset).abs()));
            // The focus's and its neighbours' large slices stay ready.
            for slot in self.by_distance(1) {
                if let Some(p) = thumbs.get_at(&self.all[self.shown[slot]], bjw, bjh) {
                    self.retained.keep(p);
                }
            }
            let mut large_shown = LargeShown::default();
            for slot in order {
                let path = &self.all[self.shown[slot]];
                let rel = slot as f32 - offset;
                // The slanted outline the slice is painted as (its pictures
                // are slanted alike) and the box around it.
                let pts = slices.outline(rel, rise);
                let (left, y, width, h) = (pts[3].0, pts[0].1, pts[1].0 - pts[3].0, pts[3].1 - pts[0].1);
                let lean = pts[0].0 - pts[3].0;
                let slice_img = thumbs.get_at(path, sjw, sjh);
                if left + width < 0.0 || left > sw {
                    // Off screen for now, about to slide in.
                    if let Some(p) = slice_img {
                        self.retained.keep(p);
                    }
                    continue;
                }
                let e = (1.0 - rel.abs()).clamp(0.0, 1.0);
                let is_video = mandara_media::is_video(path);
                let is_generated = self.generated.contains(path);
                let big_img = thumbs.get_at(path, bjw, bjh);
                for p in slice_img.into_iter().chain(big_img.filter(|_| e > 0.0)) {
                    self.retained.mark(p);
                }
                // An unreadable file (corrupt, or not an image despite its
                // name) says so instead of looking forever like it loads.
                let unreadable = slice_img.is_none() && big_img.is_none() && thumbs.failed_at(path, sjw, sjh);
                // Ready once GPUI has decoded a picture, not when its file is
                // made: until then the placeholder shows, and the slice stays
                // under the large one until that one shows.
                let big_img = big_img.filter(|_| e > 0.0).map(|p| crate::image_cache::picture(p, cx));
                let slice_img = slice_img.map(|p| crate::image_cache::picture(p, cx));
                let big_drawn = big_img.as_ref().is_some_and(|b| b.1);
                if big_drawn {
                    large_shown.add(slot);
                }
                let ready = big_drawn || slice_img.as_ref().is_some_and(|s| s.1);
                let placeholder = palette.surface_container_high.fade(0.7);
                let (under, over) = crossfade(big_drawn, e, shown_alpha);
                cards.push(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(y))
                        .w(px(width))
                        .h(px(h))
                        .opacity(shown_alpha)
                        .when_some(slice_img.zip(under), |el, ((p, _), under)| el.child(img(p).absolute().inset_0().size_full().object_fit(ObjectFit::Fill).opacity(under)))
                        .when_some(big_img, |el, (p, _)| el.child(img(p).absolute().inset_0().size_full().object_fit(ObjectFit::Fill).opacity(over)))
                        // Frame: dim when unfocused, light rim brightening with focus.
                        .child(
                            gpui::canvas(
                                |_, _, _| {},
                                move |_, _, window, _| {
                                    let shape = |mut pb: gpui::PathBuilder| {
                                        for (i, (px_, py_)) in pts.iter().enumerate() {
                                            let pt = point(px(*px_), px(*py_));
                                            if i == 0 { pb.move_to(pt) } else { pb.line_to(pt) }
                                        }
                                        pb.close();
                                        pb.build().ok()
                                    };
                                    if !ready {
                                        if let Some(path) = shape(gpui::PathBuilder::fill()) {
                                            window.paint_path(path, placeholder.hsla());
                                        }
                                    } else if e < 1.0
                                        && let Some(path) = shape(gpui::PathBuilder::fill()) {
                                            window.paint_path(path, gpui::black().opacity(0.16 * (1.0 - e)));
                                        }
                                    if let Some(path) = shape(gpui::PathBuilder::stroke(px(1.0 + e))) {
                                        window.paint_path(path, gpui::Rgba { r: 1.0, g: 0.97, b: 0.93, a: 0.28 + 0.72 * e });
                                    }
                                },
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .when(unreadable, |el| el.child(div().absolute().inset_0().flex().items_center().justify_center().child(icon("close", UNREADABLE_GLYPH, palette.on_surface_variant.with_alpha(UNREADABLE_ALPHA)))))
                        // Inside the slant: the top edge starts one lean in.
                        // On the left in every language, like the strip.
                        .when(is_video, |el| el.child(video_badge(&palette, false).left(px(lean + BADGE_INSET))))
                        .when(is_generated, |el| el.child(generated_badge(&palette, false).left(px(BADGE_INSET))))
                        .into_any_element(),
                );
            }
            // One layer over the slices takes their clicks, finding the slice
            // under the pointer as it is painted (slanted), the nearest
            // first; a press elsewhere dismisses the picker.
            let slice_at = move |p: (f32, f32)| slices.slot_at(p, offset, rise, lo, hi, large_shown);
            cards.push(self.click_layer("slices", slice_at, |_| false, true, cx));
        } else if style == mandara_config::PickerStyle::Carousel && !self.shown.is_empty() {
            // The cards drawn around the spring come first, then those
            // around the selection (a few more, ready to slide in).
            let d = self.offset_within(offset, reach);
            let (offset, lo, hi) = (d.offset, d.lo, d.hi);
            self.want_jobs(
                self.jobs_key(4, [0; 4], d.near, reach + 4, 0),
                |this| {
                    let (list, mut jobs) = (this.job_list(), Vec::new());
                    list.around(&mut jobs, this.selected, reach + 4, 0, 0);
                    list.around(&mut jobs, d.near, d.reach, 0, 0);
                    jobs
                },
                cx,
            );
            let thumbs = self.thumbs.read(cx);
            let carousel = Carousel { cx0, cy0, small, big, gap, shown: shown_alpha, sw, radius_scale: crate::style::radius_scale() };
            for slot in lo..=hi {
                let path = &self.all[self.shown[slot]];
                let rel = slot as f32 - offset;
                // Entrance: cards rise and fan out from the centre.
                let (x, y, w, h) = carousel.card(rel);
                let thumb = thumbs.get(path);
                if !carousel.on_screen(rel) {
                    // Off screen for now, about to slide in.
                    if let Some(p) = thumb {
                        self.retained.keep(p);
                    }
                    continue;
                }
                let focus = (1.0 - rel.abs()).clamp(0.0, 1.0);
                let alpha = (1.0 - (rel.abs() - 1.0).max(0.0) * 0.16).clamp(0.25, 1.0) * shown_alpha;
                let radius = carousel.radius(rel);
                let is_current = current.as_deref() == Some(path.as_path());
                let is_video = mandara_media::is_video(path);
                let is_generated = self.generated.contains(path);
                if let Some(p) = thumb {
                    self.retained.mark(p);
                }
                // Shown once GPUI has decoded it; the placeholder until then.
                let thumb = thumb.map(|p| crate::image_cache::picture(p, cx));
                let drawn = thumb.as_ref().is_some_and(|t| t.1);
                let failed = thumbs.failed(path);
                cards.push(
                    div()
                        .id(("wall", slot))
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(radius))
                        .clip_rounded()
                        .opacity(alpha)
                        .bg(palette.surface_container_high.fade(0.6).hsla())
                        .shadow(vec![BoxShadow {
                            color: gpui::black().opacity(0.22 + 0.2 * focus),
                            offset: point(px(0.0), px(8.0 + 10.0 * focus)),
                            blur_radius: px(18.0 + 22.0 * focus),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                        .when(focus > 0.6, |el| el.border_2().border_color(gpui::white().opacity(0.85)))
                        .when(!drawn, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(if failed { "close" } else { "image" }, UNREADABLE_GLYPH, palette.on_surface_variant.with_alpha(UNREADABLE_ALPHA))),
                            )
                        })
                        .when_some(thumb, |el, (t, _)| el.child(img(t).absolute().inset_0().size_full().rounded(px(radius)).object_fit(ObjectFit::Cover)))
                        .when(is_video, |el| el.child(video_badge(&palette, true).inset_start(px(BADGE_INSET))))
                        .when(is_generated, |el| el.child(generated_badge(&palette, true).inset_start(px(BADGE_INSET))))
                        .when(is_current, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(10.0))
                                    .inset_end(px(10.0))
                                    .size(px(24.0))
                                    .rounded_full()
                                    .bg(palette.primary.hsla())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("check", 14.0, palette.on_primary)),
                            )
                        })
                        // Its presses (and the hand) are the click layer's,
                        // on the card as painted: a press in a corner its
                        // rounding cuts away reaches a card behind it, or
                        // dismisses the picker.
                        .into_any_element(),
                );
            }
            // One layer over the cards takes their clicks, finding the card
            // painted under the pointer, the frontmost first: the press is
            // remembered by the wallpaper drawn there, and the click picks it
            // only when its release is on the same one (a release over a card
            // in front of it is on that one). A press elsewhere dismisses.
            let card_at = move |p: (f32, f32)| carousel.slot_at(p, offset, lo, hi);
            cards.push(self.click_layer(CAROUSEL_ID, card_at, |_| false, true, cx));
        }

        // The light controls: one floating pill under the focused card.
        let online = self.source == Source::Wallhaven;
        let name = if online {
            match (&self.online.applying, &self.online.error, self.online.loading && self.all.is_empty()) {
                (Some(_), _, _) => t("Downloading…").to_string(),
                (_, Some(e), _) => e.clone(),
                (_, _, true) => t("Searching Wallhaven…").to_string(),
                _ => self.shown.get(self.selected).and_then(|&i| self.online.walls.get(i)).map(|w| tf("Wallhaven · {resolution}", &[("resolution", &w.resolution)])).unwrap_or_default(),
            }
        } else {
            self.shown.get(self.selected).map(|&i| wallpaper_name(&self.all[i])).unwrap_or_default()
        };
        // The wallpaper generator's controls (local folder, plugin on).
        let generator = self.source == Source::Local && crate::plugins::wallpaper_generator::enabled(cx);
        let generating = self.gen_job.and(crate::plugins::wallpaper_generator::existing(cx)).and_then(|g| g.read(cx).progress()).map(|(p, _)| p);
        let remix = self.focused_generated().cloned();
        // Errors too: the pill holds one line.
        let name = match (&self.gen_error, generating) {
            (Some(e), None) if generator => one_line(e.into()).into_owned(),
            _ => one_line(name.into()).into_owned(),
        };
        // A video converting for the wallpaper (local folder).
        let converting = crate::wallpaper_convert::running(cx).filter(|_| !online);
        let problem = crate::wallpaper_convert::problem(cx).filter(|_| !online && converting.is_none());
        let show_name = cfg.wallpaper.picker_names || converting.is_some() || problem.is_some();
        // The conversion's status and problems hold one line too.
        let name = match converting {
            Some((path, progress)) => {
                let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let status = match progress {
                    Some(p) => tf("Converting {name}… {percent}%", &[("name", &file), ("percent", &((p * PERCENT).round() as u32))]),
                    None => tf("Converting {name}…", &[("name", &file)]),
                };
                one_line(status.into()).into_owned()
            }
            None => problem.map_or(name, |p| one_line(p.into()).into_owned()),
        };
        let match_colors = cfg.wallpaper.match_colors;
        let glass = frame_color(&palette).with_alpha(0.92);
        let pill_btn = |id: &'static str, icon_name: &'static str, label: Option<gpui::SharedString>, on: bool| {
            div()
                .id(id)
                .h(px(30.0))
                .px(px(if label.is_some() { 12.0 } else { 8.0 }))
                .rounded_full()
                .row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .text_size(px(text::body_s()))
                .font_weight(FontWeight::MEDIUM)
                .bg(if on { palette.primary.hsla() } else { gpui::transparent_black() })
                .text_color(if on { palette.on_primary.hsla() } else { palette.on_surface.hsla() })
                .when(on, |el| el.hover(|s| s.opacity(0.9)))
                .when(!on, |el| el.hover(|s| s.bg(palette.on_surface.with_alpha(0.08).hsla())))
                .child(icon(icon_name, 14.0, if on { palette.on_primary } else { palette.on_surface_variant }))
                .when_some(label, |el, l| el.child(l))
        };
        let searching = !self.query.is_empty();
        let controls = div()
            .id("picker-controls")
            .row()
            .items_center()
            .gap(px(4.0))
            .h(px(42.0))
            .px(px(6.0))
            .rounded_full()
            .bg(glass.hsla())
            .shadow(vec![BoxShadow { color: gpui::black().opacity(0.2), offset: point(px(0.0), px(6.0)), blur_radius: px(18.0), spread_radius: px(0.0), inset: false }])
            // Over the wallpapers in every layout: the pointer is on the
            // controls, not on what is under them, so a release here applies
            // nothing (the wheel still steps through them).
            .block_mouse_except_scroll()
            .keep_inside()
            .child(
                div()
                    .px(px(10.0))
                    .row()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon("search", 13.0, palette.on_surface_variant))
                    .child(
                        div()
                            .min_w(px(90.0))
                            .text_size(px(text::body_s()))
                            .text_color(if searching { palette.on_surface.hsla() } else { palette.on_surface_variant.with_alpha(0.75).hsla() })
                            .child(if searching { format!("{}▏", self.query) } else if online { t("Search Wallhaven").to_string() } else { t("Type to filter").to_string() }),
                    ),
            )
            .child(div().w(px(1.0)).h(px(18.0)).bg(palette.on_surface.with_alpha(0.12).hsla()))
            .child(
                div()
                    .px(px(12.0))
                    .max_w(px(260.0))
                    .truncate()
                    .text_size(px(text::body_s()))
                    .font_weight(FontWeight::MEDIUM)
                    .child(if online { name } else if self.all.is_empty() { one_line(tf("No images in {directory}", &[("directory", &cfg.wallpaper.directory)]).into()).into_owned() } else if show_name { name } else { String::new() }),
            )
            .child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).font_features(crate::fonts::tabular_nums()).child(format!("{} / {}", (self.selected + 1).min(self.shown.len()), self.shown.len())))
            .child(div().w(px(1.0)).h(px(18.0)).mx(px(6.0)).bg(palette.on_surface.with_alpha(0.12).hsla()))
            .when(cfg.wallhaven_enabled(), |el| {
                el.child(pill_btn("wall-source", if online { "cloud" } else { "image" }, Some(if online { "Wallhaven" } else { t("Local") }.into()), online).on_click(cx.listener(|this, _, _, cx| {
                    let next = if this.source == Source::Local { Source::Wallhaven } else { Source::Local };
                    this.set_source(next, cx);
                })))
            })
            .child(pill_btn("wall-match", "sun", Some(t("Match colors").into()), match_colors).on_click(|_, _, cx| update_config(cx, |c| c.wallpaper.match_colors = !c.wallpaper.match_colors)))
            // Wallpaper generator: Remix the focused generated one in
            // Studio, or Generate a new one (a second press cancels).
            .when(generator && remix.is_some(), |el| {
                el.child(pill_btn("wall-remix", "sliders", Some(t("Remix").into()), false).on_click(cx.listener(move |this, _, _, cx| {
                    let Some(path) = this.focused_generated().cloned() else { return };
                    match crate::plugins::wallpaper_generator::remix_in_studio(&path, cx) {
                        Ok(()) => this.close(cx),
                        Err(e) => this.gen_error = Some(e),
                    }
                    cx.notify();
                })))
            })
            .when(generator, |el| {
                let label: gpui::SharedString = match generating {
                    Some(Some(p)) => tf("Generating… {percent}%", &[("percent", &((p * PERCENT).round() as u32))]).into(),
                    Some(None) => t("Generating…").into(),
                    None => t("Generate").into(),
                };
                el.child(
                    pill_btn("wall-generate", if generating.is_some() { "close" } else { "brush" }, Some(label), generating.is_some())
                        .font_features(crate::fonts::tabular_nums())
                        .on_click(cx.listener(|this, _, _, cx| this.generate(cx))),
                )
            })
            .child(pill_btn("wall-random", "refresh", None, false).on_click(cx.listener(|this, _, _, cx| {
                if !this.shown.is_empty() {
                    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize).unwrap_or(0);
                    this.selected = n % this.shown.len();
                    this.apply_selected(cx);
                }
                cx.notify();
            })))
            .child(pill_btn("wall-close", "close", None, false).on_click(cx.listener(|this, _, _, cx| this.close(cx))));
        let controls_top = match style {
            mandara_config::PickerStyle::Carousel => cy0 + big / CARD_ASPECT / 2.0 + CAROUSEL_CONTROLS_GAP + (1.0 - shown_alpha) * CONTROLS_RISE,
            mandara_config::PickerStyle::Slices => cy0 + slices.expanded.1 / 2.0 + CAROUSEL_CONTROLS_GAP + (1.0 - shown_alpha) * CONTROLS_RISE,
            // Rays: a slim bar at the bottom centre; Arc: at the top.
            mandara_config::PickerStyle::Rays => sh - CONTROLS_EDGE - CONTROLS_H + (1.0 - shown_alpha) * CONTROLS_RISE,
            mandara_config::PickerStyle::Arc => CONTROLS_EDGE - (1.0 - shown_alpha) * CONTROLS_RISE,
        };
        // Rays and Arc draw their own backdrop.
        // Pictures this frame neither drew nor wants next leave GPUI's image
        // cache now, not when the picker closes.
        self.retained.sweep(&mut self.evicting);
        for path in self.evicting.drain(..) {
            crate::image_cache::evict_path(&path, window, cx);
        }
        let veil = if matches!(style, mandara_config::PickerStyle::Rays | mandara_config::PickerStyle::Arc) { 0.0 } else { 0.32 * shown_alpha };

        div()
            .id("picker-root")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .font_family(f.ui.clone())
            .text_color(palette.on_surface.hsla())
            .text_size(px(13.0 * cfg.typography.scale))
            // A light veil so the floating cards read against any desktop.
            .bg(gpui::black().opacity(veil))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.on_key(e, cx)))
            .scrolls_by_touch(self.shown.len() > 1)
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(40.0));
                this.scroll_accum += f32::from(d.y) + f32::from(d.x);
                while this.scroll_accum.abs() >= 40.0 {
                    this.step(if this.scroll_accum > 0.0 { -1 } else { 1 });
                    this.scroll_accum -= 40.0 * this.scroll_accum.signum();
                }
                this.online_upkeep(cx);
                cx.notify();
            }))
            // Cards and controls stop propagation, so any press reaching the
            // root is outside them: dismiss.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close(cx)))
            .children(layer)
            .children(cards)
            .child(div().absolute().left_0().right_0().top(px(controls_top)).flex().justify_center().opacity(shown_alpha).child(controls))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The slider's steps leave one copy behind, next to the usual one and
    /// other wallpapers'.
    #[test]
    fn one_copy_of_a_chosen_strength_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let wall = dir.path().join("wall.png");
        std::fs::write(&wall, b"x").unwrap();
        let names = [GLASS_BLUR_PX, 4.0, 4.5].map(|sigma| frost_file(&wall, sigma).file_name().unwrap().to_owned());
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), 3);
        let files = names.map(|name| dir.path().join(name));
        let other = dir.path().join("0123456789abcdef-40800000.png");
        for file in files.iter().chain([&other]) {
            std::fs::write(file, b"x").unwrap();
        }
        drop_other_strengths(&files[0]);
        assert!(files.iter().all(|file| file.exists()));
        drop_other_strengths(&files[2]);
        assert_eq!(files.each_ref().map(|file| file.exists()), [true, false, true]);
        assert!(other.exists() && wall.exists());
    }

    /// GPUI-painted visualizers on a covered output: the spectrum is asked
    /// for when widgets keep animating while covered (else the bars stay
    /// flat), still not while locked or with the screens off, and exactly
    /// as before with the setting off.
    #[test]
    fn covered_painted_visualizers_ask_for_the_spectrum_only_when_asked() {
        use mandara_config::desktop_widgets::{DesktopWidget, PlaneVisualizer, WidgetKind};
        let mut cfg = mandara_config::ShellConfig::default();
        let (sound, covered, seen, held) = (|| true, || false, || true, || true);
        let free = || false;
        assert!(!visualizers_listen(&cfg, sound, seen, free), "no visualizer, no tap");
        cfg.desktop.widgets.items.push(DesktopWidget { kind: WidgetKind::Visualizer(PlaneVisualizer::default()), ..Default::default() });
        assert!(visualizers_listen(&cfg, sound, seen, free));
        assert!(!visualizers_listen(&cfg, || false, seen, free), "silence");
        assert!(!visualizers_listen(&cfg, sound, covered, free), "covered, setting off");
        cfg.desktop.widgets.animate_while_covered = true;
        assert!(visualizers_listen(&cfg, sound, covered, free), "covered, setting on");
        assert!(!visualizers_listen(&cfg, sound, covered, held), "locked or screens off");
        assert!(!visualizers_listen(&cfg, || false, covered, free), "silence");
    }

    /// The depth clock's ring on the GPUI renderer follows the same rule
    /// as its visualizers: it keeps listening on a covered desktop only
    /// when widgets animate while covered, and never while locked or with
    /// the screens off.
    #[test]
    fn covered_depth_clock_ring_listens_only_when_asked() {
        let mut cfg = mandara_config::ShellConfig::default();
        let (sound, covered, seen, held, free) = (|| true, || false, || true, || true, || false);
        cfg.wallpaper.audio_ring = false;
        assert!(!ring_listens(&cfg, true, sound, seen, free), "ring off");
        cfg.wallpaper.audio_ring = true;
        assert!(ring_listens(&cfg, true, sound, seen, free));
        assert!(!ring_listens(&cfg, false, sound, seen, free), "no clock shown, no ring to feed");
        assert!(!ring_listens(&cfg, true, || false, seen, free), "silence");
        assert!(!ring_listens(&cfg, true, sound, covered, free), "covered, setting off");
        cfg.desktop.widgets.animate_while_covered = true;
        assert!(ring_listens(&cfg, true, sound, covered, free), "covered, setting on");
        assert!(!ring_listens(&cfg, false, sound, covered, free), "covered, no clock shown");
        assert!(!ring_listens(&cfg, true, sound, covered, held), "locked or screens off");
    }

    /// A plugin picture's one full decode is bounded by the decoder's own
    /// allocation limit, not only by the header read before it.
    #[test]
    fn plugin_picture_decodes_are_bounded_in_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.png");
        image::RgbaImage::from_pixel(100, 100, image::Rgba([1, 2, 3, 255])).save(&path).unwrap();
        let image = decode_bounded(&path, 100 * 100 * 4, 64 * 1024).unwrap();
        assert_eq!((image.width(), image.height()), (100, 100));
        assert!(decode_bounded(&path, 100 * 100 * 4 - 1, 64 * 1024).is_err(), "one byte short is refused before decoding");
    }

    /// Reading a plugin's picture row by row gives the pixels decoding it
    /// whole did, whatever its format, and refuses the same pictures.
    #[test]
    fn plugin_pictures_are_covered_like_whole_ones() {
        let dir = tempfile::tempdir().unwrap();
        let sample = image::RgbaImage::from_fn(403, 251, |x, y| image::Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x + y) % 256) as u8, if x > 200 { 255 } else { (y % 256) as u8 }]));
        let whole = image::DynamicImage::ImageRgba8(sample);
        let file = |name: &str, img: &image::DynamicImage| {
            let path = dir.path().join(name);
            img.save(&path).unwrap();
            path
        };
        let opaque = image::DynamicImage::ImageRgb8(whole.to_rgb8());
        let grey = image::DynamicImage::ImageLuma8(whole.to_luma8());
        for path in [file("a.png", &whole), file("o.png", &opaque), file("g.png", &grey), file("o.jpg", &opaque), file("g.jpg", &grey), file("a.webp", &whole)] {
            for (w, h) in [(64, 64), (200, 40), (403, 251), (500, 600)] {
                let old = cover(&decode_bounded(&path, FIT_MAX_DECODE_BYTES, FIT_MAX_METADATA_BYTES).unwrap(), w, h);
                let new = covered_bounded(&path, w, h).unwrap();
                assert_eq!(old.color().has_alpha(), new.color().has_alpha(), "{}", path.display());
                assert!(old.to_rgba8() == new.to_rgba8(), "{} at {w}×{h}", path.display());
            }
        }
        let wide = file("wide.png", &image::DynamicImage::ImageRgb8(image::RgbImage::new(FIT_MAX_SOURCE_SIDE + 1, 1)));
        assert!(covered_bounded(&wide, 8, 8).unwrap_err().contains("too large"));
    }

    /// A PNG's colour profile counts against the metadata budget, not
    /// beside a full pixel budget: past it the profile is never kept (the
    /// decoder stops inflating it at the budget), the pixels still decode,
    /// and a profile within it is kept.
    #[test]
    fn png_metadata_and_pixels_share_one_budget() {
        use image::ImageEncoder as _;
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, profile: usize| {
            let path = dir.path().join(name);
            let mut encoder = image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap());
            encoder.set_icc_profile(vec![0; profile]).unwrap();
            encoder.write_image(&[9; 8 * 8 * 4], 8, 8, image::ExtendedColorType::Rgba8).unwrap();
            path
        };
        let (pixels, metadata) = (8 * 8 * 4, 64 * 1024);
        let profile = |path: &Path| {
            use image::ImageDecoder as _;
            bounded_reader(path, metadata).unwrap().into_decoder().unwrap().icc_profile().unwrap().map(|p| p.len())
        };
        let (small, huge) = (png("small.png", 4 * 1024), png("huge.png", 1024 * 1024));
        assert_eq!(profile(&small), Some(4 * 1024));
        assert_eq!(profile(&huge), None, "a 1 MiB profile is not kept within a 64 KiB budget");
        assert!(decode_bounded(&small, pixels, metadata).is_ok());
        assert!(decode_bounded(&huge, pixels, metadata).is_ok(), "the pixels still decode without it");
    }

    /// Large shrinks box-average without a cropped copy; small ones still
    /// resample. Both land exactly on the asked size and keep the colours.
    #[test]
    fn fallback_clocks_follow_widget_visibility_and_display_placement() {
        use mandara_config::desktop_widgets::{DesktopWidget, WidgetKind, ClockWidget};
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.wallpaper.enabled = true;
        cfg.wallpaper.desktop_clock = true;
        let mut clock = DesktopWidget { kind: WidgetKind::Clock(ClockWidget::with_face(mandara_config::desktop_widgets::ClockFace::Stacked)), ..Default::default() };
        clock.place.displays = vec!["DP-1".into()];
        cfg.desktop.widgets.items = vec![clock];
        assert!(clock_visible(&cfg, Some("dp-1"), false, true));
        assert!(!clock_visible(&cfg, Some("DP-2"), false, true));
        assert!(!clock_visible(&cfg, Some("DP-1"), false, false));
        cfg.desktop.widgets.hidden = true;
        assert!(!clock_visible(&cfg, Some("DP-1"), false, true));
        assert!(clock_visible(&cfg, Some("DP-1"), true, true));
    }

    #[test]
    fn picker_sizes_are_stepped_and_bounded() {
        assert_eq!(picker_size(100.0, 50.0, 1.5), (160, 80), "device pixels, rounded up to the step");
        let (w, h) = picker_size(4000.0, 2000.0, 1.0);
        assert_eq!(w, PICKER_MAX_SIDE);
        assert!(h.abs_diff(PICKER_MAX_SIDE / 2) <= PICKER_STEP, "both sides shrink together: {h}");
        assert_eq!(picker_size(0.0, -3.0, 1.0), (PICKER_STEP, PICKER_STEP));
        // The thumbnail serves crops it has the pixels for.
        assert!(thumbnail_covers(THUMB_W, THUMB_H) && thumbnail_covers(300, 400) && thumbnail_covers(720, 200));
        assert!(!thumbnail_covers(300, 600) && !thumbnail_covers(1000, 400));
    }

    /// An idle picker is woken when a picture of its window that failed for
    /// a passing reason may be tried again: the earliest such moment among
    /// the window's jobs, after the short wait or after the rest; none for
    /// jobs outside the window, nor once the wait is over (the request
    /// that comes with it asks for the job).
    #[test]
    fn the_picker_wakes_when_a_window_job_may_be_retried() {
        let mut t = Thumbnails::default();
        let (a, b, gone): (Job, Job, Job) = ((PathBuf::from("/walls/a.png"), 0, 0), (PathBuf::from("/walls/b.png"), 0, 0), (PathBuf::from("/walls/c.png"), 0, 0));
        assert_eq!(t.next_retry(&[a.clone(), b.clone()]), None, "nothing failed");
        let now = Instant::now();
        t.passing.insert(a.clone(), (1, now - Duration::from_millis(500)));
        t.passing.insert(b.clone(), (MAX_PASSING_TRIES, now - Duration::from_secs(10)));
        t.passing.insert(gone.clone(), (1, now));
        let window = [a.clone(), b.clone()];
        let at = t.next_retry(&window).expect("a waits");
        let expect = now - Duration::from_millis(500) + PASSING_RETRY_AFTER;
        assert!(at.saturating_duration_since(expect) < Duration::from_millis(1) && expect.saturating_duration_since(at) < Duration::from_millis(1), "the short wait of a");
        // Without a, b's rest is next.
        let rest = t.next_retry(std::slice::from_ref(&b)).expect("b rests");
        assert!(rest > now + Duration::from_secs(45), "after its rest");
        // A job outside the window does not wake it.
        assert_eq!(t.next_retry(&[]), None);
        // A wait that is over needs no wake-up; the job is asked for.
        t.passing.insert(a.clone(), (1, now - PASSING_RETRY_AFTER - Duration::from_millis(1)));
        assert_eq!(t.next_retry(std::slice::from_ref(&a)), None);
        t.enqueue([a.clone()], true);
        assert!(t.requested.contains(&a), "asked for once its wait is over");

        // The wake-up: armed for a new moment, kept for the same one,
        // cancelled when the window has nothing to retry (it closed, or
        // moved on), armed again after it fired (it clears itself).
        let soon = now + PASSING_RETRY_AFTER;
        assert_eq!(rearm(None, Some(soon)), Some(Some(soon)));
        assert_eq!(rearm(Some(soon), Some(soon)), None, "no new timer every frame");
        assert_eq!(rearm(Some(soon), Some(soon + PASSING_REST)), Some(Some(soon + PASSING_REST)));
        assert_eq!(rearm(Some(soon), None), Some(None), "cancelled");
        assert_eq!(rearm(None, None), None);
    }

    /// A sharper picture fades in over its stand-in in an item drawn at
    /// opacity `a` (which multiplies each picture's own): the two look like
    /// one picture seen at `a` at every step, whatever `a`. The item covers
    /// exactly `a` of what lies behind it (it stepped when the sharper
    /// picture decoded or the stand-in was dropped), the sharper picture
    /// weighs `a·e` and the stand-in `a·(1 − e)`, and the stand-in is left
    /// out only once the sharper picture alone is the picture.
    #[test]
    fn crossfades_look_like_one_picture_at_the_items_opacity() {
        for a in [1.0, 0.87, 0.5, 0.25, 0.0] {
            for detail_drawn in [false, true] {
                for step in 0..=20 {
                    let e = step as f32 / 20.0;
                    let (under, over) = crossfade(detail_drawn, e, a);
                    // What each picture is drawn at: its own opacity times
                    // the item's. One not yet decoded draws nothing.
                    let x = under.map_or(0.0, |u| a * u);
                    let y = if detail_drawn { a * over } else { 0.0 };
                    assert!((0.0..=1.0 + 1e-6).contains(&x) && (0.0..=1.0 + 1e-6).contains(&y), "opacities in range: {x} {y}");
                    // Source-over, the stand-in first: what is left of the
                    // backdrop, and what each picture contributes.
                    let through = (1.0 - x) * (1.0 - y);
                    let (sharp, stand) = (y, (1.0 - y) * x);
                    let want_sharp = if detail_drawn { a * e } else { 0.0 };
                    let near = |v: f32, w: f32| (v - w).abs() < 1e-5;
                    assert!(near(through, 1.0 - a), "covers {} instead of {a} at e {e}, detail drawn {detail_drawn}", 1.0 - through);
                    assert!(near(sharp, want_sharp) && near(stand, a - want_sharp), "weights {sharp}/{stand} at a {a}, e {e}, detail drawn {detail_drawn}");
                }
            }
        }
        // Left out only once the sharper picture alone is the picture.
        assert!(crossfade(true, 1.0, 0.5).0.is_none() && crossfade(false, 1.0, 0.5).0.is_some() && crossfade(true, 0.99, 0.5).0.is_some());
        // An opaque item keeps an opaque stand-in under the fading picture.
        assert_eq!(crossfade(true, 0.5, 1.0), (Some(1.0), 0.5));
        // Arc's backdrop and preview between two wallpapers, as the picker
        // opens or closes while the spring moves: one picture at `a`.
        for a in [1.0, 0.6, 0.3] {
            for t in [0.0, 0.25, 0.5, 0.9] {
                let [base, next] = between(t, a, true);
                let (x, y) = (a * base, a * next);
                assert!(((1.0 - x) * (1.0 - y) - (1.0 - a)).abs() < 1e-5 && (y - a * t).abs() < 1e-5, "a {a}, t {t}");
                assert_eq!(between(t, a, false)[0], 1.0, "the base alone until the next is drawn");
            }
        }
    }

    /// A wallpaper named across lines is named on one line (an Arc caption
    /// laid out on two lines painted past the box that takes its clicks),
    /// whichever break it holds; names without one are borrowed back.
    #[test]
    fn wallpaper_names_and_captions_stay_on_one_line() {
        for brk in ['\n', '\r', '\u{0b}', '\u{0c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}'] {
            let path = PathBuf::from(format!("/walls/sea{brk}side_at-dusk.png"));
            assert_eq!(wallpaper_name(&path), "sea side at dusk", "{:?}", brk);
            let mut captions = HashMap::new();
            assert_eq!(caption(&mut captions, &path).as_ref(), "sea side at dusk");
        }
        assert_eq!(wallpaper_name(Path::new("/walls/Ras El Tin.jpg")), "Ras El Tin");
        assert!(matches!(one_line("no breaks".into()), std::borrow::Cow::Borrowed(_)));
        assert_eq!(one_line("disk\nfull".into()), "disk full");
    }

    /// A picture that could not be made because its cache file could not
    /// be written (a full disk) is tried again, a bounded number of times,
    /// and again once the picker reopens; one whose wallpaper can't be read
    /// is not.
    #[test]
    fn passing_failures_are_retried_within_a_bound() {
        let root = std::env::temp_dir().join(format!("mandara-picker-retry-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("wall.png");
        image::RgbImage::from_pixel(64, 40, image::Rgb([10, 90, 160])).save(&src).unwrap();
        let junk = root.join("junk.png");
        std::fs::write(&junk, b"not a picture").unwrap();
        // A cache whose folder is a file: nothing can be written there.
        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"").unwrap();
        let err = thumbnail_in(&src, &blocked).unwrap_err();
        assert!(matches!(Failure::of(err), Failure::Passing(_)), "the wallpaper reads: the write failed");
        // A truncated picture (its header reads, its pixels don't) and one
        // that isn't a picture fail for good: not decoded again per try.
        let bytes = std::fs::read(&src).unwrap();
        let cut = root.join("cut.png");
        std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
        for bad in [&junk, &cut, &root.join("gone.png")] {
            let err = thumbnail_in(bad, &root.join("cache")).unwrap_err();
            assert!(matches!(Failure::of(err), Failure::Lasting(_)), "{}", bad.display());
        }

        let mut t = Thumbnails::default();
        let job: Job = (src.clone(), 0, 0);
        // Pretends the last failure was `ago` back.
        let age = |t: &mut Thumbnails, ago: Duration| t.passing.get_mut(&job).unwrap().1 = Instant::now() - ago;
        for tries in 1..=MAX_PASSING_TRIES {
            t.enqueue([job.clone()], true);
            assert!(t.requested.contains(&job), "asked for again (try {tries})");
            t.queue.clear();
            assert!(t.finish(job.clone(), Err(Failure::Passing("disk full".into())), 0).is_none());
            assert_eq!(t.failed_job(&job), tries == MAX_PASSING_TRIES, "failed only once its tries are spent ({tries})");
            // Not straight away: only once it has waited.
            t.enqueue([job.clone()], true);
            assert!(!t.requested.contains(&job), "no back-to-back retries");
            age(&mut t, PASSING_RETRY_AFTER);
        }
        t.enqueue([job.clone()], true);
        assert!(!t.requested.contains(&job), "a broken disk does not spin");
        // After a rest it may be tried again, from the start of its tries.
        age(&mut t, PASSING_REST);
        assert!(!t.failed_job(&job));
        t.enqueue([job.clone()], true);
        assert!(t.requested.contains(&job));
        t.queue.clear();
        t.finish(job.clone(), Err(Failure::Passing("disk full".into())), 0);
        assert_eq!(t.passing[&job].0, 1, "tries start over");
        // The picker opens again: tried anew straight away.
        t.retry_passing();
        assert!(!t.failed_job(&job));
        t.enqueue([job.clone()], true);
        assert!(t.requested.contains(&job));
        t.queue.clear();
        // Made at last: its tries are forgotten.
        t.finish(job.clone(), Err(Failure::Passing("disk full".into())), 0);
        t.finish(job.clone(), Ok((PathBuf::from("/cache/thumb.jpg"), None)), 0);
        assert!(!t.passing.contains_key(&job) && t.get_job(&job).is_some());
        // A lasting failure stays, however often the picker opens.
        let bad: Job = (junk.clone(), 0, 0);
        t.finish(bad.clone(), Err(Failure::Lasting("not a picture".into())), 0);
        t.retry_passing();
        assert!(t.failed_job(&bad));
        t.enqueue([bad.clone()], true);
        assert!(!t.requested.contains(&bad));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Lookups by a borrowed path find exactly what the owned job finds.
    #[test]
    fn thumbnail_lookups_borrow_the_path() {
        let mut t = Thumbnails::default();
        let wall = PathBuf::from("/walls/a.png");
        t.ready.insert((wall.clone(), 0, 0), PathBuf::from("/cache/a-thumb.jpg"));
        t.ready.insert((wall.clone(), 320, 480 | PICKER_JOB), PathBuf::from("/cache/a-pick.jpg"));
        t.failed.insert((wall.clone(), BACKDROP_W, BACKDROP_H | BLUR_JOB));
        assert_eq!(t.get(&wall), Some(&PathBuf::from("/cache/a-thumb.jpg")));
        assert_eq!(t.get_at(&wall, 320, 480 | PICKER_JOB), t.get_job(&(wall.clone(), 320, 480 | PICKER_JOB)));
        assert!(t.get_at(&wall, 320, 480 | PICKER_JOB).is_some());
        assert!(t.get_at(&wall, 320, 480).is_none() && t.get_at(Path::new("/walls/b.png"), 0, 0).is_none());
        assert!(t.failed_at(&wall, BACKDROP_W, BACKDROP_H | BLUR_JOB) && !t.failed(&wall));
        // Equal paths spelled differently are the same key, as for `PathBuf`.
        assert!(t.get(Path::new("/walls//a.png")).is_some());
    }

    /// The picker's window requests replace each other while waiting: an
    /// arrow held through fifty wallpapers leaves only the last window's
    /// jobs queued, not a large picture for every wallpaper passed. Jobs
    /// already running and requests from outside the window stay.
    #[test]
    fn a_moving_window_drops_its_stale_waiting_jobs() {
        let wall = |i: usize| PathBuf::from(format!("/walls/{i:02}.png"));
        let window = |sel: usize| -> Vec<Job> {
            let mut jobs: Vec<Job> = (sel.saturating_sub(2)..=sel + 2).map(|i| (wall(i), 0, 0)).collect();
            jobs.extend((sel.saturating_sub(1)..=sel + 1).map(|i| (wall(i), 2048, 1104 | PICKER_JOB)));
            jobs.push((wall(sel), BACKDROP_W, BACKDROP_H | BLUR_JOB));
            jobs
        };
        let mut t = Thumbnails::default();
        // A launcher picture asked for outside the picker, and one of the
        // picker's own also asked for from outside.
        let fit = (wall(0), 256, 256 | FIT_JOB);
        t.enqueue([fit.clone()], false);
        t.enqueue(window(0), true);
        // Two jobs start (popped from the end, as `pump` does).
        let running: Vec<Job> = (0..2).map(|_| t.queue.pop().unwrap().job).collect();
        t.enqueue([(wall(1), 0, 0)], false);
        for sel in 1..50 {
            let jobs = window(sel);
            t.drop_stale_window(&jobs);
            t.enqueue(jobs, true);
        }
        let queued: HashSet<&Job> = t.queue.iter().map(|q| &q.job).collect();
        let last: HashSet<Job> = window(49).into_iter().collect();
        assert!(t.queue.len() <= last.len() + 2, "{} jobs waiting", t.queue.len());
        for q in &t.queue {
            assert!(last.contains(&q.job) || !q.window, "stale window job still waiting: {:?}", q.job);
        }
        assert!(queued.contains(&fit), "a request from outside the picker stays");
        assert!(queued.contains(&(wall(1), 0, 0)), "a job asked for outside the window too stays");
        let picker_jobs = t.queue.iter().filter(|q| q.job.2 & (PICKER_JOB | BLUR_JOB) != 0).count();
        assert_eq!(picker_jobs, 4, "the last focus's three large pictures and backdrop");
        // Requested = waiting + running, so finished running jobs clear and
        // dropped ones can be asked for again.
        assert_eq!(t.requested.len(), t.queue.len() + running.iter().filter(|j| !queued.contains(j)).count());
        for job in &running {
            assert!(t.requested.contains(job), "running jobs are not cancelled: {job:?}");
        }
        t.enqueue(window(0), true);
        assert!(t.queue.iter().any(|q| q.job == (wall(0), 2048, 1104 | PICKER_JOB)), "a dropped job can be asked for again");
        // Nothing shown (a filter matching nothing, the picker closing): an
        // empty window drops every waiting picker job, and only those.
        t.drop_stale_window(&[]);
        assert!(t.queue.iter().all(|q| !q.window), "no picker job waits");
        assert!(t.queue.iter().any(|q| q.job == fit) && t.queue.iter().any(|q| q.job == (wall(1), 0, 0)), "requests from outside the picker stay");
        assert_eq!(t.requested.len(), t.queue.len() + running.iter().filter(|j| !t.queue.iter().any(|q| &q.job == *j)).count());
    }

    #[test]
    fn picker_slots_are_bounded_and_nearest_last() {
        assert_eq!(slot_window(5, 20, 3), (2, 8));
        assert_eq!(slot_window(1, 20, 3), (0, 4));
        assert_eq!(slot_window(18, 20, 3), (15, 19));
        assert_eq!(slot_window(0, 0, 3), (0, 0));
        assert_eq!(slots_by_distance(5, 20, 2).collect::<Vec<_>>(), [7, 3, 6, 4, 5]);
        assert_eq!(slots_by_distance(0, 3, 2).collect::<Vec<_>>(), [2, 1, 0], "nothing outside the list");
        assert_eq!(slots_by_distance(0, 0, 2).count(), 0);
        assert!((side_alpha(0.0, 0.7, 0.1, 0.4) - 1.0).abs() < 1e-6 && (side_alpha(1.0, 0.7, 0.1, 0.4) - 0.7).abs() < 1e-6);
        assert!((side_alpha(-9.0, 0.7, 0.1, 0.4) - 0.4).abs() < 1e-6, "never below the floor");
    }

    /// A long jump (End from the first of fifty wallpapers, at the largest
    /// size) used to draw the rays around the target while the spring
    /// still turned the fan around the start, so none was on screen. The
    /// spring is now brought within the layout's reach of the target and
    /// the rays are drawn around it: some are always on screen, and the
    /// glide keeps its shape over the shorter way.
    #[test]
    fn a_long_jump_keeps_the_rays_and_cards_on_screen() {
        let (n, selected) = (50usize, 49usize);
        let rays = fan::Rays::new(2560.0, 1440.0, 1.6, 1.0, false);
        let reach = rays.reach();
        let visible = |offset: f32, (lo, hi): (usize, usize)| (lo..=hi).filter(|&slot| rays.visible(rays.span(slot as f32 - offset))).count();
        assert_eq!(visible(0.0, slot_window(selected, n, reach)), 0, "the old window around the target, the fan at the start: blank");
        let (offset, velocity) = within_reach(0.0, 12.0, selected as f32, reach as f32);
        assert!((selected as f32 - offset - reach as f32).abs() < 1e-4, "{offset}");
        let shrink = reach as f32 / selected as f32;
        assert!((velocity - 12.0 * shrink).abs() < 1e-4, "the velocity shrinks with the way: {velocity}");
        let drawn = slot_window(nearest_slot(offset, n), n, reach);
        assert!(visible(offset, drawn) >= reach as usize, "the rays around the spring are on screen");
        assert!(drawn.0 <= selected - reach as usize && drawn.1 == selected);
        // Within reach (an arrow press), nothing changes.
        assert_eq!(within_reach(48.3, -2.0, 49.0, reach as f32), (48.3, -2.0));
        assert_eq!(within_reach(52.0, 1.5, 49.0, 2.0), (51.0, 1.0), "from either side");

        let (arc, _) = arc_geometry(2560.0, 1440.0, 1.6, false);
        let reach = arc.reach();
        let (offset, _) = within_reach(0.0, 0.0, selected as f32, reach as f32);
        let (lo, hi) = slot_window(nearest_slot(offset, n), n, reach);
        let on_screen = (lo..=hi).filter(|&slot| {
            let card = arc.card(slot as f32 - offset);
            card.centre.0 + card.size.0 / 2.0 > 0.0 && card.centre.0 - card.size.0 / 2.0 < 2560.0
        });
        assert!(on_screen.count() > 1, "Arc cards are on screen during the glide");

        // The pictures asked for cover what is drawn now, and come before
        // what the spring heads for: every ray and card drawn around the
        // spring is asked for, and the large pictures of the selection
        // (still slots away) wait behind them. A job asked for twice counts
        // where it was asked for last (the worker moves it there).
        let all: Vec<PathBuf> = (0..n).map(|i| PathBuf::from(format!("/w/{i:02}.jpg"))).collect();
        let shown: Vec<usize> = (0..n).collect();
        let list = JobList { all: &all, shown: &shown };
        let rank = |jobs: &[Job], job: &Job| jobs.iter().rposition(|j| j == job).unwrap_or_else(|| panic!("{job:?} is not asked for"));
        let rays = fan::Rays::new(2560.0, 1440.0, 1.6, 1.0, false);
        let reach = rays.reach();
        let (offset, _) = within_reach(0.0, 0.0, selected as f32, reach as f32);
        let near = nearest_slot(offset, n);
        let detail = (512, 896 | PICKER_JOB | FRAMED_JOB);
        let jobs = rays_jobs(list, selected, near, reach, detail);
        let target = rank(&jobs, &(all[selected].clone(), detail.0, detail.1));
        let (lo, hi) = slot_window(near, n, reach);
        for (slot, path) in all.iter().enumerate().take(hi + 1).skip(lo) {
            assert!(rank(&jobs, &(path.clone(), 0, 0)) > target, "Rays: the drawn ray {slot} first");
        }
        assert_eq!(jobs.last(), Some(&(all[near].clone(), 0, 0)), "the ray the spring is nearest first of all");
        // At rest the selection's large picture comes first.
        assert_eq!(rays_jobs(list, selected, selected, reach, detail).last(), Some(&(all[selected].clone(), detail.0, detail.1)));
        // Slices alike: while the selection is still slots away, every
        // slice drawn comes before its and its neighbours' large pictures;
        // once it is drawn, those come first.
        let slices = Slices::new(2560.0, 1440.0, 1.0, carousel_centre(1440.0));
        let reach = slices.reach();
        let (offset, _) = within_reach(0.0, 0.0, selected as f32, reach as f32);
        let drawn = drawn_window(offset, n, reach);
        let shown = slices.on_screen(selected as f32 - drawn.offset, 2560.0);
        assert!(!shown, "the selection is not on screen yet");
        let (small, large) = ((360, 680), (1024, 576));
        let jobs = slices_jobs(list, selected, &drawn, shown, reach, small, large);
        let first_small = (drawn.lo..=drawn.hi).map(|slot| rank(&jobs, &(all[slot].clone(), small.0, small.1))).min().unwrap();
        for path in &all[selected.saturating_sub(1)..=(selected + 1).min(n - 1)] {
            assert!(rank(&jobs, &(path.clone(), large.0, large.1)) < first_small, "Slices: the large picture of {path:?} waits behind every slice drawn");
        }
        assert_eq!(jobs.last(), Some(&(all[drawn.near].clone(), small.0, small.1)), "the slice the spring is nearest first of all");
        // The selection comes on screen while the slot nearest the spring
        // stays the same: the key changes there, so the waiting jobs are
        // put in their new order then, not when the spring next moves on.
        let sizes = [small.0, small.1, large.0, large.1];
        let (mut was, mut flipped) = (None, false);
        for step in 0..=200 {
            let drawn = drawn_window(selected as f32 - 6.0 + step as f32 * 0.03, n, reach);
            let (key, shown) = slices_key(list, &slices, selected, &drawn, 2560.0, sizes);
            if let Some((near, old_key, old_shown)) = was
                && near == drawn.near
            {
                assert_eq!(key == old_key, shown == old_shown, "the key follows the selection coming on screen");
                flipped |= shown != old_shown;
            }
            was = Some((drawn.near, key, shown));
        }
        assert!(flipped, "it comes on screen between two frames with the same nearest slot");
        let at_rest = drawn_window(selected as f32, n, reach);
        assert!(slices.on_screen(0.0, 2560.0));
        assert_eq!(slices_jobs(list, selected, &at_rest, true, reach, small, large).last(), Some(&(all[selected].clone(), large.0, large.1)), "drawn: its large picture first");
        let (arc, preview) = arc_geometry(2560.0, 1440.0, 1.6, false);
        assert!(preview.is_some());
        let reach = arc.reach();
        let (offset, _) = within_reach(0.0, 0.0, selected as f32, reach as f32);
        let (near, base) = (nearest_slot(offset, n), offset.floor() as usize);
        let sizes = ArcSizes { card: (272, 368 | PICKER_JOB), preview: Some((1600, 1008 | PICKER_JOB | FRAMED_JOB)) };
        let jobs = arc_jobs(list, selected, near, reach, sizes, base, Some(base + 1));
        let target = rank(&jobs, &(all[selected].clone(), 1600, 1008 | PICKER_JOB | FRAMED_JOB));
        let (lo, hi) = slot_window(near, n, reach);
        for (slot, path) in all.iter().enumerate().take(hi + 1).skip(lo) {
            assert!(rank(&jobs, &(path.clone(), 272, 368 | PICKER_JOB)) > target, "Arc: the drawn card {slot} first");
        }
        for slot in [base, base + 1] {
            assert!(rank(&jobs, &(all[slot].clone(), 0, 0)) > target && rank(&jobs, &(all[slot].clone(), BACKDROP_W, BACKDROP_H | BLUR_JOB)) > target, "the preview drawn now stands in for {slot}");
        }
        let without = arc_jobs(list, selected, near, reach, ArcSizes { preview: None, ..sizes }, base, None);
        assert!(without.iter().all(|j| j.1 != 1600 && j.1 != 0), "no preview, none of its pictures");
    }

    /// The Arc preview keeps a usable height on a short output at the
    /// largest size (1024 × 600 at 1.6 left it a pixel tall) by making the
    /// cards smaller; a tall output keeps the asked size and preview. Where
    /// even the smallest cards leave it too little (400 × 300 at 1.6 left
    /// it 1.6 × 1 px), it is left out and the cards fit under the controls.
    #[test]
    fn the_arc_preview_keeps_its_room_on_a_short_output() {
        let (arc, preview) = arc_geometry(1024.0, 600.0, 1.6, false);
        let (x, y, w, h) = preview.expect("room for the preview");
        assert!(h >= ARC_PREVIEW_MIN_H - 1e-3 && w > h, "{w} × {h}");
        assert!(y >= CONTROLS_EDGE + CONTROLS_H && y + h <= arc.top() - ARC_PREVIEW_GAP + 1e-3 && x >= 0.0, "between the controls and the cards");
        let (full, _) = arc_geometry(1024.0, 600.0, 1.0, false);
        assert!(arc.focused_size().0 <= full.focused_size().0 * 1.6, "the cards shrank");
        let (tall, tall_preview) = arc_geometry(2560.0, 1440.0, 1.6, false);
        assert_eq!(tall.focused_size(), fan::ArcLayout::new(2560.0, 1440.0, 1.6, false).focused_size(), "room enough: unchanged");
        assert!(tall_preview.is_some_and(|p| p.3 > ARC_PREVIEW_MIN_H));
        for (sw, sh) in [(400.0, 300.0), (640.0, 360.0)] {
            let (arc, preview) = arc_geometry(sw, sh, 1.6, false);
            assert!(preview.is_none(), "{sw}×{sh}: no room, no preview");
            assert!(arc.top() >= CONTROLS_EDGE + CONTROLS_H, "{sw}×{sh}: the cards stay under the controls: {}", arc.top());
            // Without the preview, each card carries its badges: their
            // column starts inside the card, at its turned top, whatever
            // its turn.
            for rel in [-2.0, -0.6, 0.0, 0.4, 1.0, 2.5] {
                let card = arc.card(rel);
                let at = card.world((0.0, BADGE_INSET + BADGE_H - card.size.1 / 2.0));
                let top = (at.0, at.1 - BADGE_H / 2.0);
                assert!(card.contains(top, fan::CardShape::default()), "{sw}×{sh}: the badge of the card at {rel} is on it");
            }
        }
    }

    /// Every layout keeps its focused item (and Arc its preview, when it
    /// has one) a positive box on the output, under or over its controls
    /// as it should, at every size on small outputs, and the click that
    /// finds it there finds the focused slot: what is hit is what is drawn.
    #[test]
    fn every_layout_keeps_its_items_on_small_outputs() {
        let sizes = (0..=11).map(|i| 0.5 + 0.1 * i as f32);
        for (sw, sh) in [(400.0, 300.0), (640.0, 360.0), (1024.0, 600.0), (2560.0, 1440.0)] {
            let on_screen = |(x, y, w, h): (f32, f32, f32, f32), what: &str| {
                assert!(w >= 1.0 && h >= 1.0 && x >= -0.01 && y >= -0.01 && x + w <= sw + 0.01 && y + h <= sh + 0.01, "{sw}×{sh} {what}: {x} {y} {w} {h}");
            };
            for size in sizes.clone() {
                let what = |layout: &str| format!("{layout} at {size}");
                // Rays: the focused ray is on the output, as wide as a usable
                // target, and hit where it is painted.
                let rays = fan::Rays::new(sw, sh, size, 1.0, false);
                let span = rays.span(0.0);
                let outline = rays.outline(span);
                assert!(fan::area(&outline) > 1000.0, "{sw}×{sh} {}: {}", what("Rays"), fan::area(&outline));
                let n = outline.len() as f32;
                let mid = (outline.iter().map(|p| p.0).sum::<f32>() / n, outline.iter().map(|p| p.1).sum::<f32>() / n);
                assert_eq!(rays.slot_at(mid, 3.0, 0, 6), Some(3), "{}", what("Rays"));
                on_screen(rays.frame(span), &what("Rays"));
                assert!(sh - CONTROLS_EDGE - CONTROLS_H > fan::RAYS_HUB_Y, "{}: the controls below the hub", what("Rays"));
                // Arc: the focused card and its caption on the output, under
                // the controls; the preview between them when it is there.
                let (arc, preview) = arc_geometry(sw, sh, size, false);
                let card = arc.card(0.0);
                let card_box = (card.centre.0 - card.size.0 / 2.0, card.centre.1 - card.size.1 / 2.0, card.size.0, card.size.1);
                on_screen(card_box, &what("Arc card"));
                assert!(card_box.1 >= CONTROLS_EDGE + CONTROLS_H - 0.01, "{sw}×{sh} {}: under the controls", what("Arc"));
                assert!(card_box.1 + card_box.3 + ARC_CAPTION_GAP + text::label() * ARC_CAPTION_LINE <= sh, "{}: the caption fits", what("Arc"));
                let shape = fan::CardShape { radius: ARC_CARD_RADIUS, caption: None };
                assert_eq!(arc.card_at(card.centre, 0.0, 0.0, 0, 6, shape), Some(0), "{}", what("Arc"));
                if let Some(p) = preview {
                    on_screen(p, &what("Arc preview"));
                    assert!(p.3 >= ARC_PREVIEW_MIN_H - 0.5 && p.1 >= CONTROLS_EDGE + CONTROLS_H && p.1 + p.3 <= arc.top(), "{sw}×{sh} {}: {p:?}", what("Arc preview"));
                } else {
                    assert!(sh < 700.0, "{sw}×{sh} {}: only tiny outputs lose the preview", what("Arc"));
                }
                // Slices: the focused slice and the controls under it.
                let cy = carousel_centre(sh);
                let slices = Slices::new(sw, sh, size, cy);
                let pts = slices.outline(0.0, 0.0);
                on_screen((pts[3].0, pts[0].1, pts[1].0 - pts[3].0, pts[3].1 - pts[0].1), &what("Slices"));
                assert!(cy + slices.expanded.1 / 2.0 + CAROUSEL_CONTROLS_GAP + CONTROLS_H <= sh, "{sw}×{sh} {}: the controls fit", what("Slices"));
                let middle = ((pts[0].0 + pts[2].0) / 2.0, (pts[0].1 + pts[2].1) / 2.0);
                assert_eq!(slices.slot_at(middle, 3.0, 0.0, 0, 6, LargeShown::default()), Some(3), "{}", what("Slices"));
                // Carousel: the focused card and the controls under it; the
                // side cards are never wider than it.
                for focus in [1.5, DEFAULT_FOCUS, 4.0] {
                    let (small, big, _) = carousel_metrics(sw, sh, size, focus);
                    assert!(small < big, "{sw}×{sh} {}: side {small} focused {big}", what("Carousel"));
                    let h = big / CARD_ASPECT;
                    on_screen((sw / 2.0 - big / 2.0, cy - h / 2.0, big, h), &what("Carousel"));
                    assert!(cy + h / 2.0 + CAROUSEL_CONTROLS_GAP + CONTROLS_H <= sh - CONTROLS_MARGIN + 0.01, "{sw}×{sh} {}: the controls fit", what("Carousel"));
                }
            }
        }
        // Large outputs keep the carousel as it was.
        assert_eq!(carousel_metrics(2560.0, 1440.0, 1.0, DEFAULT_FOCUS), (SMALL_W, SMALL_W * DEFAULT_FOCUS, GAP));
        assert_eq!(carousel_metrics(1920.0, 1080.0, 1.6, DEFAULT_FOCUS), (SMALL_W * 1.6, 1920.0 * CAROUSEL_MAX_W, GAP * 1.6));
    }

    const DEFAULT_FOCUS: f32 = mandara_config::defaults::WALLPAPER_PICKER_FOCUS;

    /// Every slot any of a layout's items shows on the output at any
    /// offset of the spring, mid-glide included, is in the window it draws,
    /// asks pictures for and hits: none pops in at a half-way point.
    #[test]
    fn every_item_on_screen_is_in_the_drawn_window() {
        let n = 40usize;
        let offsets = (0..=(n - 1) * 20).map(|i| i as f32 / 20.0);
        for (sw, sh) in [(400.0, 300.0), (640.0, 360.0), (1024.0, 600.0), (1920.0, 1080.0), (2560.0, 1440.0), (3840.0, 1080.0), (5120.0, 1440.0)] {
            for size in [0.5, 0.6, 0.8, 1.0, 1.3, 1.6] {
                for rtl in [false, true] {
                    let rays = fan::Rays::new(sw, sh, size, 1.0, rtl);
                    let (arc, _) = arc_geometry(sw, sh, size, rtl);
                    let slices = Slices::new(sw, sh, size, carousel_centre(sh));
                    let (small, big, gap) = carousel_metrics(sw, sh, size, DEFAULT_FOCUS);
                    for offset in offsets.clone() {
                        let check = |layout: &str, reach: isize, shows: &dyn Fn(f32) -> bool| {
                            let d = drawn_window(offset, n, reach);
                            for slot in 0..n {
                                if shows(slot as f32 - offset) {
                                    assert!((d.lo..=d.hi).contains(&slot), "{layout} {sw}×{sh} at {size} (rtl {rtl}), offset {offset}: slot {slot} shows outside {}..={}", d.lo, d.hi);
                                }
                            }
                        };
                        check("Rays", rays.reach(), &|rel| rays.visible(rays.span(rel)));
                        check("Arc", arc.reach(), &|rel| {
                            let c = arc.card(rel);
                            let r = (c.size.0.hypot(c.size.1)) / 2.0;
                            c.centre.0 + r > 0.0 && c.centre.0 - r < sw && c.centre.1 - r < sh
                        });
                        if !rtl {
                            check("Slices", slices.reach(), &|rel| {
                                let pts = slices.outline(rel, 0.0);
                                pts[1].0 > 0.0 && pts[3].0 < sw
                            });
                            check("Carousel", carousel_reach(sw, small, gap), &|rel| {
                                let (w, x) = (slot_width(rel, big, small), sw / 2.0 + slot_center(rel, big, small, gap));
                                x + w / 2.0 > 0.0 && x - w / 2.0 < sw
                            });
                        }
                    }
                }
            }
        }
    }

    /// Slices are hit where they are painted: slanted, the nearer one over
    /// the farther where they overlap, and not in the corners their boxes
    /// have but their slant leaves out.
    #[test]
    fn slices_are_hit_where_they_are_painted() {
        let slices = Slices::new(2560.0, 1440.0, 1.0, 690.0);
        let [tl, tr, br, bl] = slices.outline(1.0, 0.0);
        let h = bl.1 - tl.1;
        assert!((tl.0 - bl.0 - SHEAR * h).abs() < 1e-3 && (tr.0 - br.0 - SHEAR * h).abs() < 1e-3, "the top leans right");
        // The box's top-left corner is outside the slant: not this slice.
        let corner = (bl.0 + 2.0, tl.1 + 2.0);
        assert!(!slices.contains(1.0, 0.0, false, corner));
        assert!(slices.contains(1.0, 0.0, false, ((tl.0 + br.0) / 2.0, (tl.1 + br.1) / 2.0)));
        // The focused preview and the first slice overlap; the preview is
        // nearer the focus, so painted over it, and wins.
        let focus = slices.outline(0.0, 0.0);
        let both = ((focus[1].0 + focus[2].0) / 2.0 - 2.0, (focus[1].1 + focus[2].1) / 2.0);
        assert!(slices.contains(0.0, 0.0, false, both) && slices.contains(1.0, 0.0, false, both), "they overlap there");
        assert_eq!(slices.slot_at(both, 5.0, 0.0, 0, 9, LargeShown::default()), Some(5));
        assert_eq!(slices.slot_at(both, 6.0, 0.0, 0, 9, LargeShown::default()), Some(6), "focused on the other one now");
        // Rising with the picker moves the hit area with the slices.
        let mid = ((focus[0].0 + focus[2].0) / 2.0, (focus[0].1 + focus[2].1) / 2.0);
        assert_eq!(slices.slot_at((mid.0, mid.1 + 40.0), 5.0, 40.0, 0, 9, LargeShown::default()), Some(5));
        assert_eq!(slices.slot_at((mid.0, 2.0), 5.0, 0.0, 0, 9, LargeShown::default()), None, "above them");
        // Halfway between two wallpapers on a 2560×1440 output (size 1):
        // slot 5's box is between a slice's shape and the preview's, and its
        // large picture (made 1024×576, leaning 115 px of 1139) is stretched
        // to it, so it leans less than the frame. A press on that picture,
        // near its upper edge, picks it; it would miss the frame alone.
        let slices = Slices::new(2560.0, 1440.0, 1.0, 690.0);
        let mut large = LargeShown::default();
        large.add(5);
        let press = (543.0, 351.0);
        assert_eq!(slices.slot_at(press, 5.5, 0.0, 0, 9, LargeShown::default()), None, "outside the frame");
        assert_eq!(slices.slot_at(press, 5.5, 0.0, 0, 9, large), Some(5), "on the painted picture");
        let [_, _, _, bl] = slices.outline(-0.5, 0.0);
        let painted_left = bl.0 + 115.0 / 1139.0 * (slices.outline(-0.5, 0.0)[1].0 - bl.0) * (1.0 - (press.1 - slices.outline(-0.5, 0.0)[0].1) / (bl.1 - slices.outline(-0.5, 0.0)[0].1));
        assert!((painted_left - 522.0).abs() < 2.0, "the picture's edge there: {painted_left}");
        // Left of the painted picture: nothing, so the press dismisses.
        assert_eq!(slices.slot_at((painted_left - 6.0, 351.0), 5.5, 0.0, 0, 9, large), None);
    }

    /// A picture just written is never removed by its own cache cleanup,
    /// even when a clock set back makes it the oldest file; one gone all the
    /// same is not reported made but left to be asked for again.
    #[test]
    fn a_picker_file_survives_its_own_prune() {
        let dir = std::env::temp_dir().join(format!("mandara-picker-keep-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let file = |name: &str, at: Option<std::time::SystemTime>| {
            let path = dir.join(name);
            std::fs::write(&path, [0u8; 100]).unwrap();
            if let Some(at) = at {
                std::fs::File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
            }
            path
        };
        let others = [file("a.jpg", None), file("b.jpg", None), file("c.jpg", None)];
        let made = file("made.jpg", Some(old));
        let removed = prune_listed(&dir, 250, Some(&made));
        assert!(made.exists() && !removed.contains(&made), "its own prune keeps it");
        assert!(!removed.is_empty() && removed.iter().all(|p| others.contains(p)), "the others go instead");
        assert_eq!(still_there(made.clone(), 7), Ok((made.clone(), 7)));
        std::fs::remove_file(&made).unwrap();
        let gone = still_there(made, 7).unwrap_err();
        assert!(matches!(Failure::of(gone), Failure::Passing(_)), "asked for again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A press counts on a rounded box only where it is painted: in its
    /// body and edges, not in the corners its rounding cuts away, and its
    /// rounding never passes half its shorter side.
    #[test]
    fn rounded_boxes_are_hit_where_they_are_painted() {
        let b = (100.0, 50.0, 400.0, 250.0);
        let r = 18.0;
        assert!(rounded_box_holds(b, r, (300.0, 175.0)), "the body");
        assert!(rounded_box_holds(b, r, (100.0, 175.0)) && rounded_box_holds(b, r, (300.0, 50.0)), "the edges");
        for corner in [(101.0, 51.0), (499.0, 51.0), (101.0, 299.0), (499.0, 299.0)] {
            assert!(!rounded_box_holds(b, r, corner), "{corner:?} is cut away");
            assert!(rounded_box_holds(b, 0.0, corner), "{corner:?} is square without rounding");
        }
        assert!(rounded_box_holds(b, r, (100.0 + r * 0.4, 50.0 + r * 0.4)), "inside the curve");
        assert!(!rounded_box_holds(b, r, (99.0, 175.0)) && !rounded_box_holds(b, r, (300.0, 301.0)), "outside the box");
        // A pill at most: past half the height it rounds no further.
        assert_eq!(rounded_box_holds(b, 10_000.0, (100.0 + 30.0, 55.0)), rounded_box_holds(b, 125.0, (100.0 + 30.0, 55.0)));
        // The Arc preview: a press one pixel in from its corner is on the
        // backdrop, one in its body on the wallpaper.
        let preview = fan::preview_box(2560.0, 200.0, 1000.0, 1400.0);
        let radius = crate::style::radius(ARC_PREVIEW_RADIUS);
        assert!(radius > 2.0);
        assert!(!rounded_box_holds(preview, radius, (preview.0 + 1.0, preview.1 + 1.0)));
        assert!(rounded_box_holds(preview, radius, (preview.0 + preview.2 / 2.0, preview.1 + preview.3 / 2.0)));
    }

    /// Carousel cards that overlap (as they fan out while the picker
    /// appears) are found as painted: the later card over the earlier one,
    /// so a release over the card in front is on that card, and the card
    /// behind is found only where it shows.
    #[test]
    fn carousel_presses_find_the_frontmost_card() {
        let (sw, sh) = (2560.0, 1440.0);
        let (small, big, gap) = carousel_metrics(sw, sh, 1.0, 1.0);
        let carousel = Carousel { cx0: sw / 2.0, cy0: carousel_centre(sh), small, big, gap, shown: 0.0, sw, radius_scale: 1.0 };
        let (back, front) = (carousel.card(0.0), carousel.card(1.0));
        assert!(front.0 < back.0 + back.2, "they overlap while the picker appears");
        // Where both are: the front one (slot 6 over slot 5).
        let both = ((front.0 + back.0 + back.2) / 2.0, front.1 + front.3 / 2.0);
        assert_eq!(carousel.slot_at(both, 5.0, 0, 9), Some(6));
        // Where only the back one shows: it.
        let exposed = (back.0 + 4.0, back.1 + back.3 / 2.0);
        assert!(exposed.0 < front.0);
        assert_eq!(carousel.slot_at(exposed, 5.0, 0, 9), Some(5));
        // Beside every card: none, so the press dismisses.
        assert_eq!(carousel.slot_at((2.0, 2.0), 5.0, 0, 9), None);
        let last = carousel.card(1.0);
        assert_eq!(carousel.slot_at((last.0 + last.2 + 2.0, last.1 + last.3 / 2.0), 5.0, 0, 6), None, "right of the last card drawn");
        // Through the front card's rounded corner the back one shows: it is
        // found there, though the point is in the front card's box.
        let corner = (front.0 + 1.0, front.1 + 1.0);
        assert!(corner.0 < back.0 + back.2 && corner.1 > back.1 + carousel.radius(0.0), "the back card is there, past its own corner");
        assert_eq!(carousel.slot_at(corner, 5.0, 0, 9), Some(5), "seen through the corner");
        // Just inside the corner's curve: the front card.
        let r = carousel.radius(1.0);
        let inside = (front.0 + r * 0.4, front.1 + r * 0.4);
        assert_eq!(carousel.slot_at(inside, 5.0, 0, 9), Some(6));
        // Rounder corners (the corner setting) cut more away.
        let round = Carousel { radius_scale: 2.0, ..carousel };
        assert!(round.radius(1.0) > r);
        assert_eq!(round.slot_at(inside, 5.0, 0, 9), Some(5));
    }

    /// A click picks only what its press and release were both on, as they
    /// were drawn: the same wallpaper (not just the same slot, which a
    /// filter can fill with another), on the same element, from a frame of
    /// the list as it is, never while the picker closes.
    #[test]
    fn clicks_pick_the_wallpaper_they_were_pressed_and_released_on() {
        let mut p = Presses::default();
        let shown = [0usize, 1, 2, 3];
        let same = |i: usize| i as u64;
        let list = p.list;
        p.press("rays", list, Some(2), &shown, &same, false);
        assert_eq!(p.release("rays", list, Some(2), &shown, &same, false), Some(2));
        p.press("rays", list, None, &shown, &same, false);
        assert_eq!(p.release("rays", list, Some(2), &shown, &same, false), None, "pressed outside every ray");
        p.press("rays", list, Some(1), &shown, &same, false);
        assert_eq!(p.release("rays", list, Some(2), &shown, &same, false), None, "released on another");
        p.press("rays", list, Some(2), &shown, &same, false);
        assert_eq!(p.release("rays", list, None, &shown, &same, false), None);
        p.press("rays", list, Some(2), &shown, &same, false);
        assert_eq!(p.release("rays", list, Some(2), &shown, &same, true), None, "closing");
        p.press("rays", list, Some(2), &shown, &same, true);
        assert_eq!(p.release("rays", list, Some(2), &shown, &same, false), None, "pressed while closing");
        // Pressed on A in slot 0; a filter leaves only B, in slot 0 too.
        p.press("arc-cards", list, Some(0), &shown, &same, false);
        p.changed();
        let filtered = [3usize];
        assert_eq!(p.release("arc-cards", p.list, Some(0), &filtered, &same, false), None, "the same slot, another wallpaper");
        // A listener from a frame drawn before the change finds nothing.
        p.press("arc-cards", list, Some(0), &filtered, &same, false);
        assert_eq!(p.pressed, None, "a stale frame's slot names nothing");
        // The same wallpaper in another slot after a re-filter still counts
        // only from frames of the list as it is.
        p.press("arc-cards", p.list, Some(0), &filtered, &same, false);
        assert_eq!(p.release("arc-cards", p.list, Some(0), &filtered, &same, false), Some(0));
        // Pressed on the preview: the card layer over it hears the release
        // first and leaves the press to the preview.
        p.press("arc-cards", p.list, None, &filtered, &same, false);
        p.press(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &same, false);
        assert_eq!(p.release("arc-cards", p.list, None, &filtered, &same, false), None);
        assert_eq!(p.release(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &same, false), Some(0), "the preview applies it");
        // Pressed on a card, released on the preview of the same wallpaper.
        p.press("arc-cards", p.list, Some(0), &filtered, &same, false);
        assert_eq!(p.release("arc-cards", p.list, None, &filtered, &same, false), None);
        assert_eq!(p.release(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &same, false), None, "not pressed there");
        // A late download put another wallpaper where the pressed one was,
        // in the same generation: the release picks nothing. The same
        // wallpaper at full size (one identity) still counts.
        p.press(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &same, false);
        assert_eq!(p.release(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &|i| i as u64 + 100, false), None, "another wallpaper in its place");
        p.press(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &same, false);
        assert_eq!(p.release(ARC_PREVIEW_ID, p.list, Some(0), &filtered, &same, false), Some(0), "the same wallpaper, upgraded");
    }

    /// The Arc preview applies the wallpaper it shows most of the pictures
    /// it has drawn; nothing while it has drawn too little of any. Right
    /// was pressed (selection 1) and the spring is at 0.7, but slot 1's
    /// picture is not ready: the preview still shows slot 0, which a click
    /// applies.
    #[test]
    fn the_arc_preview_applies_what_it_shows() {
        assert_eq!(preview_target(0, 0.3, true, true), Some(0));
        assert_eq!(preview_target(0, 0.7, true, true), Some(1));
        assert_eq!(preview_target(0, 0.7, true, false), Some(0), "the next one is not drawn yet");
        assert_eq!(preview_target(0, 0.7, false, true), Some(1));
        assert_eq!(preview_target(0, 0.3, false, true), None, "only a faint picture");
        assert_eq!(preview_target(0, 0.0, false, false), None, "nothing drawn");
        assert_eq!(preview_target(4, 0.0, true, false), Some(4), "at rest");
        assert_eq!(nearest_slot(0.3, 5), 0);
        assert_eq!(nearest_slot(-0.2, 5), 0, "an overshoot before the first");
        assert_eq!(nearest_slot(9.0, 5), 4);
    }

    /// A picture is framed the same whether it was made from the thumbnail
    /// or from the wallpaper: framed as the wallpaper, the thumbnail serves
    /// only when it cut nothing away the picture shows; framed as the
    /// thumbnail, any size shows the thumbnail's part.
    #[test]
    fn thumbnail_reuse_never_changes_the_framing() {
        // The thumbnail of a 16:9 wallpaper is its 16:10 middle: a portrait
        // card's crop is inside it, a wider crop is not.
        assert!(thumbnail_frames((1920, 1080), 272, 368) && thumbnail_frames((1920, 1080), THUMB_W, THUMB_H));
        assert!(!thumbnail_frames((1920, 1080), 640, 300), "wider than 16:10 shows what the thumbnail cut");
        assert!(!thumbnail_frames((1000, 2000), 272, 368), "a portrait wallpaper's thumbnail cut most of it");
        assert!(thumbnail_frames((1600, 1000), 300, 300) && thumbnail_frames((1600, 1000), 700, 300), "a 16:10 wallpaper is its thumbnail's framing");
        assert_eq!(thumbnail_framed_region((1920, 1080), 272, 368), cover_region((1920, 1080), 272, 368), "where the thumbnail serves, both frame alike");
        // A portrait wallpaper, red growing from top to bottom.
        let root = std::env::temp_dir().join(format!("mandara-picker-framing-test-{}", std::process::id()));
        let cache = root.join("cache");
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("tall.png");
        image::RgbImage::from_fn(1000, 2000, |_, y| image::Rgb([(y * 255 / 1999) as u8, 90, 160])).save(&src).unwrap();
        let red = |p: &Path, row: f32| {
            let img = image::open(p).unwrap().to_rgb8();
            let y = ((img.height() - 1) as f32 * row) as u32;
            img.get_pixel(img.width() / 2, y)[0] as i32
        };
        // Framed as the wallpaper: the card shows 1000 × 1353 of it (rows
        // 323–1676), small or large, never the thumbnail's 625 rows.
        let small = picker_image_in(&src, 272, 368, Framing::Wallpaper, &cache).unwrap();
        let large = picker_image_in(&src, 1088, 1472, Framing::Wallpaper, &cache).unwrap();
        for p in [&small, &large] {
            assert!((red(p, 0.0) - 41).abs() <= 4 && (red(p, 1.0) - 213).abs() <= 4, "{}: {} … {}", p.display(), red(p, 0.0), red(p, 1.0));
        }
        // Framed as the thumbnail: its 16:10 middle (rows 687–1312), from the
        // thumbnail when small enough and from the wallpaper when not.
        let small = picker_image_in(&src, 272, 368, Framing::Thumbnail, &cache).unwrap();
        let large = picker_image_in(&src, 1088, 1472, Framing::Thumbnail, &cache).unwrap();
        for p in [&small, &large] {
            assert!((red(p, 0.0) - 88).abs() <= 4 && (red(p, 1.0) - 167).abs() <= 4, "{}: {} … {}", p.display(), red(p, 0.0), red(p, 1.0));
        }
        let thumb = image::open(thumbnail_in(&src, &cache).unwrap()).unwrap().to_rgb8();
        assert!((thumb.get_pixel(THUMB_W / 2, 0)[0] as i32 - 88).abs() <= 4, "the thumbnail's own top row");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A picker image found in the cache and then pruned by another job
    /// before its result arrives is not published (it would name a deleted
    /// file for good): it can be asked for again, and the next run makes it
    /// anew. Remembered picker paths a prune removed are forgotten; those
    /// it spared, and other thumbnails, stay.
    #[test]
    fn a_pruned_picker_image_is_not_published() {
        let root = std::env::temp_dir().join(format!("mandara-picker-prune-test-{}", std::process::id()));
        let cache = root.join("cache");
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("wall.png");
        image::RgbImage::from_fn(640, 400, |x, _| image::Rgb([(x % 256) as u8, 90, 160])).save(&src).unwrap();
        let job: Job = (src.clone(), 160, 208 | PICKER_JOB);
        let plain: Job = (src.clone(), 0, 0);
        let (made, _) = picker_image_counted(&src, 160, 208, Framing::Wallpaper, &cache).unwrap();
        let mut t = Thumbnails { picker_prunes: PICKER_PRUNES.load(std::sync::atomic::Ordering::SeqCst), ..Thumbnails::default() };
        t.enqueue([plain.clone()], false);
        assert!(t.finish(plain.clone(), Ok((PathBuf::from("/cache/thumb.jpg"), None)), t.picker_prunes).is_none(), "a plain thumbnail is not a picker image");
        // A worker finds the image (a cache hit)...
        t.enqueue([job.clone()], true);
        let (hit, seen) = picker_image_counted(&src, 160, 208, Framing::Wallpaper, &cache).unwrap();
        assert_eq!(hit, made);
        // ...another prunes it before the hit is published.
        std::fs::remove_file(&hit).unwrap();
        let prunes = note_picker_pruned(vec![hit.clone()]);
        assert_eq!(t.finish(job.clone(), Ok((hit.clone(), Some(seen))), prunes), None, "stale: not published");
        assert!(t.get_job(&job).is_none() && !t.failed_job(&job));
        assert!(t.get_job(&plain).is_some(), "other thumbnails stay");
        // It can be asked for again, and is made anew: published, as a file
        // made again (what GPUI holds for its path is from the removed one).
        t.enqueue([job.clone()], true);
        assert!(t.requested.contains(&job), "asked for again");
        let (again, seen) = picker_image_counted(&src, 160, 208, Framing::Wallpaper, &cache).unwrap();
        assert!(again.exists() && seen == prunes);
        assert_eq!(t.finish(job.clone(), Ok((again.clone(), Some(seen))), prunes), Some((again.as_path(), true)), "published");
        assert_eq!(t.get_job(&job), Some(&again));
        // A prune that spared it keeps it shown, and a result found before
        // that prune is still published.
        let other: Job = (src.clone(), 320, 416 | PICKER_JOB);
        let (other_made, other_seen) = picker_image_counted(&src, 320, 416, Framing::Wallpaper, &cache).unwrap();
        let prunes = note_picker_pruned(vec![root.join("cache/picker/someone-else.jpg")]);
        assert_eq!(t.finish(other.clone(), Ok((other_made.clone(), Some(other_seen))), prunes).map(|(p, _)| p.to_path_buf()), Some(other_made.clone()), "its file stayed");
        assert_eq!(t.get_job(&job), Some(&again), "spared: still shown");
        // A prune that removed it forgets it with the next result; the
        // others stay.
        let prunes = note_picker_pruned(vec![again.clone()]);
        assert_eq!(t.finish(plain.clone(), Ok((PathBuf::from("/cache/thumb.jpg"), None)), prunes), None);
        assert!(t.get_job(&job).is_none() && t.get_job(&plain).is_some() && t.get_job(&other) == Some(&other_made));
        // Once the picker lets go of its pictures the record goes too: what
        // it held is no longer known, so a result from before is treated as
        // removed (asked for again, not trusted).
        let before = note_picker_pruned(vec![root.join("cache/picker/late.jpg")]);
        release_picker_pruned();
        {
            let pruned = PICKER_PRUNED.lock().unwrap();
            assert!(pruned.files.is_empty() && pruned.files.capacity() == 0, "released");
        }
        assert_eq!(picker_pruned_since(before - 1), None, "older results are not trusted");
        let (late, late_seen) = picker_image_counted(&src, 640, 832, Framing::Wallpaper, &cache).unwrap();
        assert!(late_seen >= before);
        assert_eq!(picker_pruned_since(late_seen).map(|removed| removed.is_empty()), Some(true), "newer ones are");
        assert!(late.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Picker images are made once per size from the thumbnail (or the
    /// wallpaper when larger), keyed by size, and the backdrop is a small
    /// blurred copy; a cache over its budget loses its oldest files.
    #[test]
    fn picker_images_are_cached_by_size_and_pruned() {
        let root = std::env::temp_dir().join(format!("mandara-picker-test-{}", std::process::id()));
        let cache = root.join("cache");
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("wall.png");
        image::RgbImage::from_fn(1600, 1000, |x, _| if x < 800 { image::Rgb([200, 40, 40]) } else { image::Rgb([40, 40, 200]) }).save(&src).unwrap();
        let card = picker_image_in(&src, 272, 368, Framing::Wallpaper, &cache).unwrap();
        assert_eq!(image::image_dimensions(&card).unwrap(), (272, 368));
        assert!(cache.join("thumbnails").read_dir().unwrap().next().is_some(), "made from the thumbnail");
        assert_eq!(picker_image_in(&src, 272, 368, Framing::Wallpaper, &cache).unwrap(), card, "cached");
        let big = picker_image_in(&src, 1200, 1600, Framing::Wallpaper, &cache).unwrap();
        assert_ne!(big, card, "each size has its own key");
        assert_eq!(image::image_dimensions(&big).unwrap(), (1200, 1600));
        assert_eq!(image::image_dimensions(picker_image_in(&src, 9000, 9000, Framing::Wallpaper, &cache).unwrap()).unwrap(), (PICKER_MAX_SIDE, PICKER_MAX_SIDE), "clamped");
        assert_ne!(picker_image_in(&src, 272, 368, Framing::Thumbnail, &cache).unwrap(), card, "each framing has its own key");
        let blur = picker_backdrop_in(&src, &cache).unwrap();
        assert_eq!(image::image_dimensions(&blur).unwrap(), (BACKDROP_W, BACKDROP_H));
        let px = image::open(&blur).unwrap().to_rgb8();
        let mid = px.get_pixel(BACKDROP_W / 2, BACKDROP_H / 2);
        assert!(mid[0] > 60 && mid[2] > 60, "blurred across the edge: {mid:?}");
        // Pruning keeps a directory under its budget, oldest first.
        let dir = root.join("prune");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..4u64 {
            let f = dir.join(format!("{i}"));
            std::fs::write(&f, vec![0u8; 1000]).unwrap();
            std::fs::File::options().write(true).open(&f).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000 + i)).unwrap();
        }
        assert!(!prune(&dir, 4000), "within budget");
        assert!(prune(&dir, 2500));
        assert!(!dir.join("0").exists() && !dir.join("1").exists() && dir.join("2").exists() && dir.join("3").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The budget pruner leaves the staging files of encodes still running
    /// alone (removing one failed that encode's publish) and does not count
    /// them, even when they are the oldest, and even when one has paused
    /// past the age a left-behind file is known by; staging files left
    /// behind by a crash (no running encoder owns them) go, whatever the
    /// budget.
    #[test]
    fn pruning_spares_running_encodes_and_clears_left_behind_ones() {
        let dir = std::env::temp_dir().join(format!("mandara-prune-staging-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now();
        let file = |name: &str, len: usize, age: Duration| {
            let f = dir.join(name);
            std::fs::write(&f, vec![0u8; len]).unwrap();
            std::fs::File::options().write(true).open(&f).unwrap().set_modified(now - age).unwrap();
            f
        };
        // Finished pictures, a minute old and newer.
        let finished: Vec<_> = (0..4u64).map(|i| file(&format!("{i:016x}.jpg"), 1000, Duration::from_secs(60 - i * 10))).collect();
        // An encode running for two minutes (the oldest file here, and big),
        // one of this process's paused for an hour, one of a process still
        // running (the first one), and ones a crash left an hour ago (a
        // process that is gone, and this one's own, no longer owned).
        let pid = std::process::id();
        let running = file(&format!(".{:016x}.jpg.{pid}.7.tmp", 9), 5000, Duration::from_secs(120));
        let paused = file(&format!(".{:016x}.jpg.{pid}.8.tmp", 9), 5000, Duration::from_secs(3600));
        let _owner = cache::Pending::own(paused.clone());
        let elsewhere = file(".00000000000000bb.jpg.1.4.tmp", 5000, Duration::from_secs(3600));
        let left = file(".00000000000000aa.jpg.2147483646.3.tmp", 5000, Duration::from_secs(3600));
        let left_here = file(&format!(".{:016x}.jpg.{pid}.9.tmp", 9), 5000, Duration::from_secs(3600));
        // A crash's file left two days ago whose process id a running
        // process (the first one) has since taken.
        let reused = file(".00000000000000cc.jpg.1.5.tmp", 5000, Duration::from_secs(2 * 24 * 3600));
        assert!(cache::is_staging(&running) && cache::is_staging(&left) && !cache::is_staging(&finished[0]));
        // Within budget without the staging files: nothing finished goes,
        // the left-behind staging files do.
        assert!(!prune(&dir, 4000), "staging files are not counted");
        assert!(running.exists() && !left.exists() && !left_here.exists() && finished.iter().all(|f| f.exists()));
        assert!(paused.exists() && elsewhere.exists(), "an encoder that may still own its file keeps it");
        assert!(!reused.exists(), "a day untouched, a staging file goes whoever has its process id");
        // Over budget: the oldest finished pictures go, the running encode stays.
        assert!(prune(&dir, 2500));
        assert!(running.exists(), "a running encode keeps its staging file");
        assert!(!finished[0].exists() && !finished[1].exists() && finished[2].exists() && finished[3].exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// During the entrance on a 2560×1440 output at size 0.6, focused on
    /// slot 20 of 33 or more, the card 12 slots on is not painted yet (its
    /// upright top is below the output) though its turned body reaches a
    /// point on it: a press there is no card's, and reaches the picker
    /// behind (dismissing it). Painted cards are still hit by their turned
    /// shape.
    #[test]
    fn an_arc_card_that_isnt_painted_takes_no_press() {
        let (arc, _) = arc_geometry(2560.0, 1440.0, 0.6, false);
        let shape = fan::CardShape { radius: crate::style::radius(ARC_CARD_RADIUS), caption: None };
        let (offset, rise) = (20.0, (1.0 - 0.30) * ARC_RISE);
        let p = (2318.4, 1438.4);
        assert!(!arc.paints(12.0, rise), "slot 32 isn't painted yet");
        assert!(arc.card(12.0).contains((p.0, p.1 - rise), shape), "its turned body reaches the point");
        assert_eq!(arc.card_at(p, offset, rise, 0, 40, shape), None);
        // Once the entrance is over it is painted, and hit as it is.
        assert!(arc.paints(12.0, 0.0));
        let card = arc.card(12.0);
        assert_eq!(arc.card_at(card.centre, offset, 0.0, 0, 40, shape), Some(32));
    }

    /// A cached thumbnail that can't be decoded (cut short) is made again
    /// from the readable original: an Arc card and its backdrop come out,
    /// rather than failing for good.
    #[test]
    fn a_damaged_cached_thumbnail_is_made_again_from_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let (src, cache) = (dir.path().join("wall.png"), dir.path().join("cache"));
        image::RgbImage::from_pixel(1600, 1000, image::Rgb([200, 40, 40])).save(&src).unwrap();
        let thumb = thumbnail_in(&src, &cache).unwrap();
        let cut = std::fs::read(&thumb).unwrap()[..20].to_vec();
        std::fs::write(&thumb, &cut).unwrap();
        assert!(image::open(&thumb).is_err());
        let card = picker_image_in(&src, 272, 368, Framing::Thumbnail, &cache).unwrap();
        assert_eq!(image::open(card).unwrap().width(), 272);
        assert!(image::open(&thumb).is_ok(), "the thumbnail was made again");
        std::fs::write(&thumb, &cut).unwrap();
        let backdrop = picker_backdrop_in(&src, &cache).unwrap();
        assert_eq!(image::open(backdrop).unwrap().width(), BACKDROP_W);
        assert!(take_repaired_thumbnails().contains(&thumb), "the worker hears of the repaired thumbnail");
        // An original that can't be read still fails.
        std::fs::write(&thumb, &cut).unwrap();
        std::fs::write(&src, b"not a picture").unwrap();
        assert!(picker_image_in(&src, 200, 300, Framing::Thumbnail, &cache).is_err());
    }

    /// A thumbnail made again after its cached copy was damaged is the
    /// opaque picture its JPEG holds, also for a picture with transparency:
    /// what is built from the repaired pixels (a slice keeps alpha) looks
    /// the same as what is built from the file.
    #[test]
    fn a_repaired_thumbnail_is_opaque_like_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (src, cache) = (dir.path().join("wall.png"), dir.path().join("cache"));
        image::RgbaImage::from_fn(1600, 1000, |x, _| if x < 800 { image::Rgba([200, 40, 40, 0]) } else { image::Rgba([40, 40, 200, 255]) }).save(&src).unwrap();
        let thumb = thumbnail_in(&src, &cache).unwrap();
        assert!(!image::open(&thumb).unwrap().color().has_alpha());
        std::fs::write(&thumb, b"cut short").unwrap();
        let repaired = decoded_thumbnail(&src, &cache).unwrap();
        assert!(!repaired.color().has_alpha(), "{:?}", repaired.color());
        // Where the original is transparent, the repaired pixels are as
        // opaque as the file's.
        assert_eq!(repaired.to_rgba8().get_pixel(10, 10)[3], 255);
        assert_eq!(image::open(&thumb).unwrap().to_rgba8().get_pixel(10, 10)[3], 255);
    }

    /// A video the player can't read before it is converted still shows its
    /// first frame (through ffmpeg) in every picker picture, framed as the
    /// wallpaper or as the thumbnail, and its damaged thumbnail is made
    /// again the same way. Skipped without ffmpeg.
    #[test]
    fn an_unconverted_video_shows_its_first_frame_everywhere() {
        let Some((ffmpeg, _)) = mandara_media::hw::ffmpeg_tools() else {
            eprintln!("skipped: no ffmpeg or ffprobe");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (src, cache) = (dir.path().join("clip.mp4"), dir.path().join("cache"));
        let made = std::process::Command::new(ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=320x200:rate=10", "-t", "1", "-c:v", "mpeg4", "-y"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(mandara_media::Demuxer::open_native(&src).is_err(), "not readable natively before it is converted");
        assert!(open_still(&src).is_ok(), "ffmpeg still supplies the first frame");
        // Larger than the thumbnail: not made from it.
        let (w, h) = (THUMB_W * 2, THUMB_H * 2);
        assert!(!thumbnail_covers(w, h));
        for framing in [Framing::Wallpaper, Framing::Thumbnail] {
            let out = picker_image_in(&src, w, h, framing, &cache).unwrap_or_else(|e| panic!("{framing:?}: {e}"));
            let img = image::open(out).unwrap();
            assert_eq!((img.width(), img.height()), (w, h), "{framing:?}");
        }
        let thumb = thumbnail_in(&src, &cache).unwrap();
        std::fs::write(&thumb, b"cut short").unwrap();
        let repaired = decoded_thumbnail(&src, &cache).unwrap();
        assert_eq!((repaired.width(), repaired.height()), (THUMB_W, THUMB_H));
        assert!(image::open(&thumb).is_ok(), "the thumbnail was made again");
        // A wallpaper-framed cover at any size comes from a frame that size.
        let framed = covered_still(&src, 300, 500).unwrap();
        assert_eq!((framed.width(), framed.height()), (300, 500));
    }

    /// Framed as its thumbnail and larger than it, an unconverted video's
    /// picture is read at its own size from a frame as sharp as the clip,
    /// never the small thumbnail scaled up (a large picture with no more in
    /// it), and shows the part of the clip the thumbnail does, not the
    /// wallpaper's framing of it. Skipped without ffmpeg.
    #[test]
    fn an_unconverted_videos_large_thumbnail_framing_is_sharp() {
        let Some(ffmpeg) = mandara_services::video_convert::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (src, cache) = (dir.path().join("clip.mp4"), dir.path().join("cache"));
        // Wider than the thumbnail: it shows the clip's middle 1920 × 1200.
        let made = std::process::Command::new(ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=2880x1200:rate=5", "-t", "0.4", "-c:v", "mpeg4", "-q:v", "2", "-y"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        let thumb = decoded_thumbnail(&src, &cache).unwrap();
        // Detail: how much neighbouring pixels differ.
        let detail = |img: &image::GrayImage| img.rows().map(|row| row.collect::<Vec<_>>().windows(2).map(|p| u64::from(p[0][0].abs_diff(p[1][0]))).sum::<u64>()).sum::<u64>();
        let small = |img: &image::DynamicImage| image::imageops::thumbnail(&img.to_luma8(), 96, 40);
        let off = |a: &image::GrayImage, b: &image::GrayImage| a.pixels().zip(b.pixels()).map(|(p, q)| u64::from(p[0].abs_diff(q[0]))).sum::<u64>() / u64::from(a.width() * a.height());
        // Of the thumbnail's shape, of a wide strip (wider than the
        // thumbnail, so its framing isn't the wallpaper's), both with more
        // in the clip than in the thumbnail, and of a tall card (whose
        // middle the clip itself holds at little more than the thumbnail
        // does: framed alike, at its size).
        for (w, h, more) in [(1440, 900, true), (2000, 600, true), (1024, 1792, false)] {
            let out = picker_image_in(&src, w, h, Framing::Thumbnail, &cache).unwrap();
            let sharp = image::open(out).unwrap();
            assert_eq!((sharp.width(), sharp.height()), (w, h));
            let upscaled = cover(&thumb, w, h);
            let (a, b) = (detail(&sharp.to_luma8()), detail(&upscaled.to_luma8()));
            assert!(!more || a * 10 > b * 13, "{w}x{h}: sharper than the thumbnail scaled up: {a} vs {b}");
            let (x, y) = (small(&sharp), small(&upscaled));
            assert!(off(&x, &y) < 12, "{w}x{h}: the thumbnail's framing: {}", off(&x, &y));
        }
        let wide = image::open(picker_image_in(&src, 2000, 600, Framing::Thumbnail, &cache).unwrap()).unwrap();
        let as_wallpaper = image::open(picker_image_in(&src, 2000, 600, Framing::Wallpaper, &cache).unwrap()).unwrap();
        let (t, wp) = (small(&wide), small(&as_wallpaper));
        assert!(off(&t, &wp) > 20, "the wallpaper's framing differs: {}", off(&t, &wp));
    }

    /// The smallest box exactly of the thumbnail's shape covering a size
    /// covers it and is no larger than needed (a step of the shape at most).
    #[test]
    fn a_thumbnail_shaped_cover_is_the_smallest_that_covers() {
        for (w, h) in [(1440, 900), (2000, 1250), (1024, 1792), (2048, 2048), (300, 1000), (2048, 300), (1, 1), (721, 451)] {
            let (fw, fh) = thumbnail_shaped_cover(w, h);
            assert!(fw >= w && fh >= h, "{w}x{h}: {fw}x{fh}");
            assert_eq!(u64::from(fw) * u64::from(THUMB_H), u64::from(fh) * u64::from(THUMB_W), "{w}x{h}: {fw}x{fh} is exactly the thumbnail's shape");
            assert!(fw < w + 8 || fh < h + 5, "{w}x{h}: {fw}x{fh} is no larger than needed");
        }
        assert_eq!(thumbnail_shaped_cover(1440, 900), (1440, 900));
        assert_eq!(thumbnail_shaped_cover(1024, 1792), (2872, 1795));
    }

    /// Jobs repairing the same damaged thumbnail while it is damaged again
    /// (each time in one rename, as another version's writer would) all
    /// get its pixels: a repair never removes the shared file, nor reads
    /// it back.
    #[test]
    fn repairing_a_shared_thumbnail_never_loses_it() {
        let dir = tempfile::tempdir().unwrap();
        let (src, cache) = (dir.path().join("wall.png"), dir.path().join("cache"));
        image::RgbImage::from_pixel(1600, 1000, image::Rgb([40, 200, 40])).save(&src).unwrap();
        let thumb = thumbnail_in(&src, &cache).unwrap();
        let cut = std::fs::read(&thumb).unwrap()[..20].to_vec();
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let staged = dir.path().join("cut.jpg");
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::fs::write(&staged, &cut).unwrap();
                    std::fs::rename(&staged, &thumb).unwrap();
                }
            });
            let jobs: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        for _ in 0..40 {
                            let img = decoded_thumbnail(&src, &cache).unwrap();
                            assert_eq!((img.width(), img.height()), (THUMB_W, THUMB_H));
                        }
                    })
                })
                .collect();
            for job in jobs {
                let joined = job.join();
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                joined.unwrap();
            }
        });
    }

    #[test]
    fn shrinking_is_exact_and_keeps_the_picture() {
        // Left half red, right half blue.
        let src = image::RgbImage::from_fn(800, 400, |x, _| if x < 400 { image::Rgb([220, 30, 30]) } else { image::Rgb([30, 30, 220]) });
        let img = image::DynamicImage::ImageRgb8(src);
        let big = shrink(&img, 200, 100);
        assert_eq!((big.width(), big.height()), (200, 100));
        let px = big.to_rgb8();
        assert!(px.get_pixel(20, 50)[0] > 200 && px.get_pixel(180, 50)[2] > 200, "colours stay where they were");
        let small = shrink(&img, 700, 350);
        assert_eq!((small.width(), small.height()), (700, 350), "a small shrink resamples to the exact size");
        // A square cover of the wide picture is its middle: half red, half blue.
        let square = cover(&img, 100, 100).to_rgb8();
        assert_eq!(square.dimensions(), (100, 100));
        assert!(square.get_pixel(10, 50)[0] > 200 && square.get_pixel(90, 50)[2] > 200);
        let fitted = fit_within(&img, 300, 300);
        assert_eq!((fitted.width(), fitted.height()), (300, 150), "fit keeps the shape");
    }

    #[test]
    fn match_colors_switches_and_restores_theme() {
        let mut c = mandara_config::ShellConfig::default();
        c.theme.source = ThemeSource::Preset { preset: "rose-pine".into() };
        c.wallpaper.path = Some(PathBuf::from("/w/a.jpg"));
        c.wallpaper.match_colors = true;
        assert!(reconcile_theme(&mut c));
        assert_eq!(c.theme.source, ThemeSource::Wallpaper { path: "/w/a.jpg".into(), variant: SchemeVariant::default(), seed: 0 });
        assert!(!reconcile_theme(&mut c), "stable once applied");
        c.wallpaper.path = Some(PathBuf::from("/w/b.jpg"));
        assert!(reconcile_theme(&mut c));
        assert!(matches!(&c.theme.source, ThemeSource::Wallpaper { path, .. } if path.ends_with("b.jpg")));
        // A light / dark variant on screen drives the colours.
        let dark = c.theme.mode.is_dark();
        let variant = Some(PathBuf::from("/w/variant.jpg"));
        if dark { c.wallpaper.variants.dark = variant } else { c.wallpaper.variants.light = variant }
        assert!(reconcile_theme(&mut c));
        assert!(matches!(&c.theme.source, ThemeSource::Wallpaper { path, .. } if path.ends_with("variant.jpg")));
        c.wallpaper.match_colors = false;
        assert!(reconcile_theme(&mut c));
        assert_eq!(c.theme.source, ThemeSource::Preset { preset: "rose-pine".into() });
    }

    #[test]
    fn cover_crops_to_aspect() {
        let img = image::DynamicImage::new_rgb8(1000, 400);
        let out = cover(&img, 480, 300);
        assert_eq!((out.width(), out.height()), (480, 300));
        let tall = image::DynamicImage::new_rgb8(300, 900);
        assert_eq!(cover(&tall, 480, 300).dimensions_tuple(), (480, 300));
    }

    trait Dims {
        fn dimensions_tuple(&self) -> (u32, u32);
    }
    impl Dims for image::DynamicImage {
        fn dimensions_tuple(&self) -> (u32, u32) {
            (self.width(), self.height())
        }
    }

    #[test]
    fn lists_images_sorted_and_skips_others() {
        let dir = std::env::temp_dir().join(format!("mandara-wall-test-{}", std::process::id()));
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        for name in ["b.jpg", "A.PNG", "notes.txt"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        std::fs::write(sub.join("c.webp"), b"x").unwrap();
        let names: Vec<String> = list(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["A.PNG", "b.jpg", "c.webp"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stale_same_path_load_is_rejected() {
        let a = PathBuf::from("/w/a.jpg");
        let b = PathBuf::from("/w/b.jpg");
        // Newer gen wins even when the path matches (fill change, reverse finish).
        assert!(load_still_current(2, 2, Some(a.as_path()), &a));
        assert!(!load_still_current(2, 1, Some(a.as_path()), &a));
        assert!(!load_still_current(2, 2, Some(b.as_path()), &a));
        assert!(!load_still_current(2, 2, None, &a));
    }
}
