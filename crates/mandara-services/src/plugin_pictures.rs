//! Pictures handed to third-party plugins: kept in files of their own in the
//! session's memory, read for the codes on them and their pixels, and made
//! from a plugin's own.
//!
//! Everything here decodes or encodes a picture and is for a worker thread.
//! A plugin never names a file: the shell looks its handle up.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::{DynamicImage, GrayImage, ImageFormat, RgbaImage};

/// Largest picture read, in pixels and along a side: a phone's photo and
/// an 8K screen fit.
pub const MAX_PIXELS: u64 = 34_000_000;
pub const MAX_SIDE: u32 = 12_000;
/// Codes are looked for in the picture at this size first, where a camera's
/// noise is gone, and then at its own (up to the second).
const CODE_SIDES: [u32; 2] = [1400, 4200];
/// Most codes read from one picture, and their text in all.
pub const MAX_CODES: usize = 32;
const MAX_CODE_TEXT: usize = 128 * 1024;
/// Most bytes of pixels one answer carries.
pub const MAX_PIXEL_BYTES: usize = 2 * 1024 * 1024;
/// Longest side of a picture a plugin makes, enlarged.
pub const MAX_MADE_SIDE: u32 = 2048;

/// Where a session's private pictures are.
fn folder() -> Result<PathBuf, String> {
    mandara_theme::desktop_colors::runtime_dir().map(|dir| dir.join("mandara/plugin-pictures")).ok_or_else(|| "this session has no private folder".into())
}

/// Writes `picture` to a private file: its path and size.
pub fn keep(picture: &RgbaImage) -> Result<(PathBuf, u64), String> {
    keep_in(&folder()?, picture)
}

fn keep_in(dir: &Path, picture: &RgbaImage) -> Result<(PathBuf, u64), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let bytes = png(picture)?;
    let name = format!("{}-{}.png", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    crate::private_fs::write_atomic(dir, &name, &bytes).map_err(|e| e.to_string())?;
    Ok((dir.join(name), bytes.len() as u64))
}

/// Deletes what a shell that crashed left. Asked once as plugins load.
pub fn sweep() {
    if let Ok(dir) = folder() {
        clear_left_over(&dir);
    }
}

/// Pictures of a process that ended without deleting them (a crash).
fn clear_left_over(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let owner = name.to_str().and_then(|n| n.trim_start_matches('.').split_once('-')).and_then(|(pid, _)| pid.parse::<u32>().ok());
        if owner.is_some_and(|pid| !Path::new("/proc").join(pid.to_string()).exists()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `picture` as a PNG, quickly rather than small.
pub fn png(picture: &RgbaImage) -> Result<Vec<u8>, String> {
    use image::ImageEncoder as _;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive)
        .write_image(picture.as_raw(), picture.width(), picture.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn bounded<R: std::io::BufRead + std::io::Seek>(reader: image::ImageReader<R>) -> Result<DynamicImage, String> {
    use image::ImageDecoder as _;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("the picture is {width} × {height} pixels (at most {} million)", MAX_PIXELS / 1_000_000));
    }
    let turned = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    picture.apply_orientation(turned);
    Ok(picture)
}

/// The picture at `path`, upright.
pub fn open(path: &Path) -> Result<DynamicImage, String> {
    let reader = image::ImageReader::open(path).and_then(image::ImageReader::with_guessed_format).map_err(|e| e.to_string())?;
    bounded(reader)
}

/// A picture that was copied or sent, upright.
pub fn read(bytes: &[u8]) -> Result<DynamicImage, String> {
    bounded(image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?)
}

/// `picture` no longer than `side` along either side.
pub fn within(picture: DynamicImage, side: u32) -> DynamicImage {
    if picture.width().max(picture.height()) <= side { picture } else { picture.resize(side, side, image::imageops::FilterType::Triangle) }
}

/// The text of every QR code in `picture`, light on dark too.
pub fn codes(picture: &GrayImage) -> Vec<String> {
    let mut last = 0;
    for side in CODE_SIDES {
        let longest = picture.width().max(picture.height());
        // Smaller than the last look: it was whole then.
        if longest.min(side) <= last {
            break;
        }
        last = longest.min(side);
        let smaller = (longest > side).then(|| {
            let by = f64::from(side) / f64::from(longest);
            let part = |of: u32| ((f64::from(of) * by) as u32).max(1);
            image::imageops::thumbnail(picture, part(picture.width()), part(picture.height()))
        });
        let at = smaller.as_ref().unwrap_or(picture);
        for inverted in [false, true] {
            let found = codes_at(at, inverted);
            if !found.is_empty() {
                return found;
            }
        }
    }
    Vec::new()
}

fn codes_at(picture: &GrayImage, inverted: bool) -> Vec<String> {
    let (width, row) = (picture.width() as usize, picture.as_raw());
    let flip = if inverted { u8::MAX } else { 0 };
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(width, picture.height() as usize, |x, y| row[y * width + x] ^ flip);
    let mut room = MAX_CODE_TEXT;
    let mut found: Vec<String> = Vec::new();
    for grid in prepared.detect_grids() {
        let Ok((_, text)) = grid.decode() else { continue };
        if found.len() >= MAX_CODES || text.len() > room {
            break;
        }
        if !text.is_empty() && !found.contains(&text) {
            room -= text.len();
            found.push(text);
        }
    }
    found
}

/// The pixels of `picture` no longer than `side` along either side: its size
/// and, a pixel, one byte of gray or four of colour.
pub fn pixels(picture: DynamicImage, side: u32, gray: bool) -> (u32, u32, Vec<u8>) {
    let each = if gray { 1 } else { 4 };
    let most = f64::sqrt((MAX_PIXEL_BYTES / each) as f64) as u32;
    let small = within(picture, side.clamp(1, most));
    let (width, height) = (small.width(), small.height());
    (width, height, if gray { small.into_luma8().into_raw() } else { small.into_rgba8().into_raw() })
}

/// How a plugin sends its own picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    Gray,
    Rgba,
}

/// A picture of a plugin's own pixels, each drawn `scale` × `scale` large.
pub fn make(width: u32, height: u32, format: Pixels, bytes: &[u8], scale: u32) -> Result<RgbaImage, String> {
    let side = |of: u32| of.checked_mul(scale).filter(|s| (1..=MAX_MADE_SIDE).contains(s)).ok_or_else(|| format!("a picture is 1 to {MAX_MADE_SIDE} pixels along each side"));
    let (w, h) = (side(width)?, side(height)?);
    let each = match format {
        Pixels::Gray => 1,
        Pixels::Rgba => 4,
    };
    let wanted = width as usize * height as usize * each;
    if bytes.len() != wanted {
        return Err(format!("{width} × {height} pixels are {wanted} bytes, not {}", bytes.len()));
    }
    Ok(RgbaImage::from_fn(w, h, |x, y| {
        let at = ((y / scale) as usize * width as usize + (x / scale) as usize) * each;
        match format {
            Pixels::Gray => image::Rgba([bytes[at], bytes[at], bytes[at], u8::MAX]),
            Pixels::Rgba => image::Rgba([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]),
        }
    }))
}

/// Writes `picture` in the format `path` asks for by its name (PNG without
/// one): its bytes.
pub fn encoded(picture: DynamicImage, path: &Path) -> Result<Vec<u8>, String> {
    let format = ImageFormat::from_path(path).unwrap_or(ImageFormat::Png);
    let mut bytes = Cursor::new(Vec::new());
    match format {
        ImageFormat::Jpeg => picture.into_rgb8().write_to(&mut bytes, format).map_err(|e| e.to_string())?,
        ImageFormat::WebP => picture.write_to(&mut bytes, format).map_err(|e| e.to_string())?,
        _ => return png(&picture.into_rgba8()),
    }
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A QR code of `text`, `scale` px a module, on a background of `side`.
    fn code(text: &str, scale: u32, side: u32, inverted: bool) -> GrayImage {
        let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).unwrap();
        let (dark, light) = if inverted { (235, 20) } else { (20, 235) };
        let from = side.saturating_sub(code.size() as u32 * scale) / 2;
        GrayImage::from_fn(side, side, |x, y| {
            let at = |v: u32| if v < from { -1 } else { ((v - from) / scale) as i32 };
            image::Luma([if code.get_module(at(x), at(y)) { dark } else { light }])
        })
    }

    #[test]
    fn codes_are_read_small_large_and_light_on_dark() {
        let text = "https://mandara.sh/مندرة";
        for (scale, side, inverted) in [(3, 150, false), (6, 400, true), (40, 3000, false), (4, 3600, false)] {
            assert_eq!(codes(&code(text, scale, side, inverted)), [text], "{scale} {side} {inverted}");
        }
        assert!(codes(&GrayImage::from_pixel(300, 300, image::Luma([255]))).is_empty());
        assert!(codes(&GrayImage::new(1, 1)).is_empty());
    }

    #[test]
    fn a_kept_picture_is_private_and_comes_back_the_same() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let picture = RgbaImage::from_fn(7, 5, |x, y| image::Rgba([x as u8 * 30, y as u8 * 40, 9, 255 - x as u8]));
        let (path, bytes) = keep_in(&dir.path().join("pictures"), &picture).unwrap();
        let about = std::fs::metadata(&path).unwrap();
        assert!(about.len() == bytes && about.permissions().mode() & 0o777 == 0o600);
        assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(open(&path).unwrap().into_rgba8(), picture);
    }

    #[test]
    fn only_pictures_of_processes_that_ended_are_cleared() {
        let dir = tempfile::tempdir().unwrap();
        // (Process 1 always runs; no process has the highest number.)
        for name in ["1-0.png", "4294967295-3.png", "notes.txt"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        clear_left_over(dir.path());
        let mut left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["1-0.png", "notes.txt"]);
    }

    #[test]
    fn pictures_that_are_too_large_or_none_are_refused() {
        let wide = png(&RgbaImage::new(MAX_SIDE + 1, 1)).unwrap();
        assert!(read(&wide).unwrap_err().contains("pixels"));
        assert!(read(b"<svg/>").is_err());
        assert!(open(Path::new("/dev/null")).is_err());
    }

    #[test]
    fn pixels_fit_one_answer_at_any_size() {
        let (w, h, gray) = pixels(DynamicImage::new_rgb8(3000, 1000), u32::MAX, true);
        assert!(w > h && gray.len() == (w * h) as usize && gray.len() <= MAX_PIXEL_BYTES);
        let (w, h, colour) = pixels(DynamicImage::new_rgb8(3000, 3000), u32::MAX, false);
        assert!(colour.len() == (w * h * 4) as usize && colour.len() <= MAX_PIXEL_BYTES);
        assert_eq!(pixels(DynamicImage::new_rgb8(10, 5), 100, true).0, 10, "never enlarged");
    }

    #[test]
    fn made_pictures_are_checked_and_enlarged_sharply() {
        let made = make(2, 1, Pixels::Gray, &[0, 255], 3).unwrap();
        assert_eq!(made.dimensions(), (6, 3));
        assert!(made.get_pixel(2, 2).0 == [0, 0, 0, 255] && made.get_pixel(3, 0).0 == [255, 255, 255, 255]);
        assert!(make(2, 2, Pixels::Rgba, &[0; 15], 1).is_err());
        for (w, h, scale) in [(0, 1, 1), (1, 1, 0), (u32::MAX, 1, 2), (1024, 1, 3)] {
            assert!(make(w, h, Pixels::Gray, &[0], scale).is_err(), "{w} {h} {scale}");
        }
    }

    #[test]
    fn a_picture_is_saved_as_what_its_name_says() {
        let picture = || DynamicImage::new_rgba8(4, 4);
        let format = |name: &str| image::guess_format(&encoded(picture(), Path::new(name)).unwrap()).unwrap();
        assert_eq!(format("a.jpg"), ImageFormat::Jpeg);
        assert_eq!(format("a.webp"), ImageFormat::WebP);
        assert!(format("a.png") == ImageFormat::Png && format("a") == ImageFormat::Png && format("a.gif") == ImageFormat::Png);
    }
}
