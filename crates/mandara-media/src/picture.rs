//! Pictures from files, read without holding more of them than needed.
//!
//! * [`Rows`] hands out a JPEG's or PNG's pixels a few rows at a time, or
//!   puts them straight into a caller's buffer: a wallpaper is decoded into
//!   the very frame the compositor reads, and a picture larger than what is
//!   wanted is shrunk ([`Rows::fitted`]) as it is read.
//! * [`shrunk`] is a whole small picture made that way: the same pixels as
//!   decoding all of it and shrinking the result, with a few rows held.
//! * [`reduced`] asks a JPEG's decoder for a quarter or an eighth of the
//!   size, the quickest way to a small picture.
//! * [`open_shared`] decodes a whole picture once for everyone who wants it
//!   at the same time.
//! * [`Room`] keeps jobs that decode pictures from running together when
//!   they would need too much memory between them.
//!
//! Formats that can only be decoded whole (WebP, 16-bit or interlaced PNG,
//! gray, CMYK or progressive JPEG) go through the same calls, from a whole decode.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::SystemTime;

use image::error::{DecodingError, ImageFormatHint, LimitError, LimitErrorKind};
use image::{DynamicImage, ImageBuffer, ImageDecoder as _, ImageError, ImageFormat, ImageResult, RgbImage};
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::{JpegDecoder, ScanlineReadStatus};

use crate::file::{open_regular, read_regular};
use crate::resample;

/// Channels of an opaque and of a see-through picture.
const RGB: usize = 3;
const RGBA: usize = 4;
/// Most rows a JPEG decoder makes at once (16 per block row, twice that in
/// the tallest sampling it knows).
const STRIP_ROWS: usize = 32;
/// Rows decoded at a time straight into their place.
const DIRECT_ROWS: usize = 128;
/// Read buffer over the file.
const READ_BUFFER: usize = 64 * 1024;
/// Largest picture decoded, in bytes of pixels: the image crate's own limit
/// (a small, highly compressed file can't expand into gigabytes).
pub const MAX_PIXEL_BYTES: u64 = 512 * 1024 * 1024;
/// From this much smaller on, a picture is box-averaged straight to its
/// size instead of resampled: the same anti-aliased result for a large
/// shrink, in less time.
pub const BOX_SHRINK: f32 = 1.25;

/// A part of a picture: `(x, y, width, height)`.
pub type Region = (u32, u32, u32, u32);

type Jpeg = JpegDecoder<Cursor<Vec<u8>>>;

enum Source {
    /// `strip` holds `have` decoded rows, of which `used` were handed out.
    Jpeg { decoder: Box<Jpeg>, strip: Vec<u8>, have: usize, used: usize },
    Png { reader: Box<png::Reader<BufReader<File>>>, row: Vec<u8> },
    /// `strip` holds the last rows turned into RGB or RGBA, for a picture
    /// that is something else (gray, 16 bits a sample).
    Whole { img: Arc<DynamicImage>, strip: Vec<u8> },
}

/// A picture handed out from its top row to its bottom one.
pub struct Rows {
    path: PathBuf,
    size: (u32, u32),
    channels: usize,
    source: Source,
    /// Rows handed out so far.
    at: u32,
    /// Says when nobody waits for this picture any more.
    stale: Option<Stale>,
}

/// Whether work in progress has become useless.
pub type Stale = Box<dyn Fn() -> bool + Send>;

fn jpeg_error(e: impl std::error::Error + Send + Sync + 'static) -> ImageError {
    ImageError::Decoding(DecodingError::new(ImageFormat::Jpeg.into(), e))
}

fn png_error(e: png::DecodingError) -> ImageError {
    match e {
        png::DecodingError::IoError(e) => ImageError::IoError(e),
        png::DecodingError::LimitsExceeded => ImageError::Limits(LimitError::from_kind(LimitErrorKind::InsufficientMemory)),
        e => ImageError::Decoding(DecodingError::new(ImageFormat::Png.into(), e)),
    }
}

fn cut_short() -> ImageError {
    ImageError::Decoding(DecodingError::new(ImageFormatHint::Unknown, "the picture ends too soon"))
}

/// The options the image crate decodes a JPEG with.
fn jpeg_options() -> DecoderOptions {
    DecoderOptions::default().set_strict_mode(false).set_max_width(usize::MAX).set_max_height(usize::MAX)
}

/// The largest JPEG file read: the decoder takes all of it at once.
const MAX_JPEG_BYTES: u64 = 512 << 20;

/// The decoder of a colour JPEG that comes in one pass, with its headers
/// read. `None` for the layouts the image crate gives as something else than
/// RGB, and for a picture sent in several passes: a decoder holds twice its
/// pixels until the last one, so its readers share one ([`open_shared`]).
fn jpeg(path: &Path) -> ImageResult<Option<Jpeg>> {
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(read_regular(path, MAX_JPEG_BYTES)?), jpeg_options());
    decoder.decode_headers().map_err(jpeg_error)?;
    Ok(in_one_pass(&decoder).then_some(decoder))
}

/// Whether [`jpeg`] takes the picture whose headers `decoder` read.
fn in_one_pass<R: zune_core::bytestream::ZByteReaderTrait>(decoder: &JpegDecoder<R>) -> bool {
    let colour = matches!(decoder.input_colorspace(), Some(ColorSpace::YCbCr | ColorSpace::RGB));
    colour && decoder.buffers_all_coefficients() == Some(false)
}

fn png(file: File) -> ImageResult<Option<png::Reader<BufReader<File>>>> {
    let mut decoder = png::Decoder::new_with_limits(BufReader::with_capacity(READ_BUFFER, file), png::Limits { bytes: MAX_PIXEL_BYTES as usize });
    decoder.set_transformations(png::Transformations::EXPAND);
    // Unused here, and as large as whoever wrote the file likes.
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let reader = decoder.read_info().map_err(png_error)?;
    let plain = matches!(reader.output_color_type(), (png::ColorType::Rgb | png::ColorType::Rgba, png::BitDepth::Eight)) && !reader.info().interlaced;
    Ok(plain.then_some(reader))
}

/// What a file is, by its first bytes.
fn format_of(file: &mut File) -> ImageResult<Option<ImageFormat>> {
    let mut head = Vec::with_capacity(16);
    file.by_ref().take(16).read_to_end(&mut head)?;
    file.rewind()?;
    Ok(image::guess_format(&head).ok())
}

impl Rows {
    /// Opens `path` by its contents. A JPEG comes as RGBA with `rgba`, else
    /// as RGB; other pictures as they are ([`Self::channels`]).
    pub fn open(path: &Path, rgba: bool) -> ImageResult<Self> {
        match Self::streamed(path, rgba)? {
            Some(rows) => Ok(rows),
            None => Ok(Self::of(path, open_shared(path)?)),
        }
    }

    /// [`Self::open`] for a file that comes row by row without being held
    /// whole; `None` for any other.
    pub fn streamed(path: &Path, rgba: bool) -> ImageResult<Option<Self>> {
        let mut file = open_regular(path)?;
        let format = format_of(&mut file)?;
        if format == Some(ImageFormat::Jpeg)
            && let Some(mut decoder) = jpeg(path)?
            && let Some((w, h)) = decoder.dimensions()
        {
            let (space, channels) = if rgba { (ColorSpace::RGBA, RGBA) } else { (ColorSpace::RGB, RGB) };
            decoder.set_options(jpeg_options().jpeg_set_out_colorspace(space));
            return Self::sized(path, (w as u32, h as u32), channels, Source::Jpeg { decoder: Box::new(decoder), strip: Vec::new(), have: 0, used: 0 }).map(Some);
        }
        if format == Some(ImageFormat::Png)
            && let Some(reader) = png(file)?
        {
            let size = reader.info().size();
            let channels = if reader.output_color_type().0 == png::ColorType::Rgba { RGBA } else { RGB };
            return Self::sized(path, size, channels, Source::Png { reader: Box::new(reader), row: Vec::new() }).map(Some);
        }
        Ok(None)
    }

    /// The rows of an already decoded picture.
    pub fn of_image(img: Arc<DynamicImage>) -> Self {
        Self::of(Path::new(""), img)
    }

    /// The rows of a picture read from `path`.
    fn of(path: &Path, img: Arc<DynamicImage>) -> Self {
        let channels = if img.color().has_alpha() { RGBA } else { RGB };
        Self { path: path.to_path_buf(), size: (img.width(), img.height()), channels, source: Source::Whole { img, strip: Vec::new() }, at: 0, stale: None }
    }

    fn sized(path: &Path, size: (u32, u32), channels: usize, source: Source) -> ImageResult<Self> {
        if size.0 == 0 || size.1 == 0 {
            return Err(cut_short());
        }
        if u64::from(size.0) * u64::from(size.1) * channels as u64 > MAX_PIXEL_BYTES {
            return Err(ImageError::Limits(LimitError::from_kind(LimitErrorKind::InsufficientMemory)));
        }
        Ok(Self { path: path.to_path_buf(), size, channels, source, at: 0, stale: None })
    }

    /// Stops with an error, between two rows, once `stale` says so.
    pub fn unless(mut self, stale: Stale) -> Self {
        self.stale = Some(stale);
        self
    }

    fn wanted(&self) -> ImageResult<()> {
        match &self.stale {
            Some(stale) if stale() => Err(ImageError::IoError(std::io::Error::new(std::io::ErrorKind::Interrupted, "no longer wanted"))),
            _ => Ok(()),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// 3 (RGB) or 4 (RGBA, straight alpha) bytes a pixel.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Nothing shows through any pixel, whatever the channels.
    pub fn opaque(&self) -> bool {
        self.channels == RGB || matches!(self.source, Source::Jpeg { .. })
    }

    /// Bytes of one row.
    fn line(&self) -> usize {
        self.size.0 as usize * self.channels
    }

    /// The next row, `None` after the last one.
    pub fn next_row(&mut self) -> ImageResult<Option<&[u8]>> {
        if self.at >= self.size.1 {
            return Ok(None);
        }
        self.wanted()?;
        let line = self.line();
        let failed = match &mut self.source {
            Source::Jpeg { decoder, strip, have, used } if *used == *have => {
                strip.resize(STRIP_ROWS * line, 0);
                *used = 0;
                *have = 0;
                match decoder.scanline_output().read_scanlines(strip, line) {
                    Ok(ScanlineReadStatus::RowsProcessed { rows }) if rows > 0 => {
                        *have = rows;
                        false
                    }
                    _ => true,
                }
            }
            _ => false,
        };
        if failed {
            self.whole()?;
        }
        let y = self.at as usize;
        self.at += 1;
        let channels = self.channels;
        match &mut self.source {
            Source::Jpeg { strip, used, .. } => {
                *used += 1;
                Ok(Some(&strip[(*used - 1) * line..*used * line]))
            }
            Source::Png { reader, row } => {
                row.resize(line, 0);
                reader.read_row(row).map_err(png_error)?.ok_or_else(cut_short)?;
                Ok(Some(row))
            }
            Source::Whole { img, strip } => {
                let as_it_is = match &**img {
                    DynamicImage::ImageRgb8(_) => channels == RGB,
                    DynamicImage::ImageRgba8(_) => channels == RGBA,
                    _ => false,
                };
                if as_it_is {
                    return Ok(Some(&img.as_bytes()[y * line..][..line]));
                }
                let first = y % STRIP_ROWS;
                if first == 0 || strip.is_empty() {
                    // A few rows at a time: a second whole copy would be as
                    // large as the picture.
                    let top = (y - first) as u32;
                    let part = img.crop_imm(0, top, img.width(), (STRIP_ROWS as u32).min(img.height() - top));
                    *strip = if channels == RGBA { part.into_rgba8().into_raw() } else { part.into_rgb8().into_raw() };
                }
                Ok(Some(&strip[first * line..][..line]))
            }
        }
    }

    /// The scanline reader gave up on a JPEG (cut short, damaged): the
    /// lenient whole-picture decoder takes over where it stopped, so the
    /// file shows as far as it goes, as it does everywhere else.
    fn whole(&mut self) -> ImageResult<()> {
        let img = open_shared(&self.path)?;
        if (img.width(), img.height()) != self.size {
            return Err(cut_short());
        }
        self.source = Source::Whole { img, strip: Vec::new() };
        Ok(())
    }

    /// Puts the whole picture into `out`, whose rows are `stride` bytes
    /// apart, without a copy on the way where the decoder allows it.
    pub fn read_into(&mut self, out: &mut [u8], stride: usize) -> ImageResult<()> {
        let (line, h) = (self.line(), self.size.1 as usize);
        while (self.at as usize) < h {
            let y = self.at as usize;
            self.wanted()?;
            let end = out.len().min((y + DIRECT_ROWS) * stride);
            if let Source::Jpeg { decoder, have, used, .. } = &mut self.source
                && have == used
                && let Ok(ScanlineReadStatus::RowsProcessed { rows }) = decoder.scanline_output().read_scanlines(&mut out[y * stride..end], stride)
                && rows > 0
            {
                self.at += rows as u32;
                continue;
            }
            if let Some(row) = self.next_row()? {
                out[y * stride..][..line].copy_from_slice(row);
            }
        }
        Ok(())
    }

    /// The rows of `region` resized to exactly `w × h`, handed to `emit`
    /// with their number ([`Self::channels`] bytes a pixel): box-averaged
    /// when a lot smaller, else resampled. The pixels are the ones a whole
    /// decode, crop and resize would give.
    pub fn fitted(mut self, (x, y, cw, ch): Region, (w, h): (u32, u32), emit: impl FnMut(u32, &[u8])) -> ImageResult<()> {
        let inside = |at: u32, len: u32, of: u32| len > 0 && at.checked_add(len).is_some_and(|end| end <= of);
        if !inside(x, cw, self.size.0) || !inside(y, ch, self.size.1) || w == 0 || h == 0 {
            return Err(cut_short());
        }
        let boxed = (cw, ch) != (w, h) && cw as f32 >= w as f32 * BOX_SHRINK && ch as f32 >= h as f32 * BOX_SHRINK;
        let channels = self.channels;
        let part = x as usize * channels..(x + cw) as usize * channels;
        while self.at < y {
            self.next_row()?;
        }
        let (from, to) = ((cw, ch), (w, h));
        if from == to {
            let mut emit = emit;
            for y in 0..h {
                emit(y, &self.next_row()?.ok_or_else(cut_short)?[part.clone()]);
            }
            return Ok(());
        }
        let next = |out: &mut [u8]| {
            out.copy_from_slice(&self.next_row()?.ok_or_else(cut_short)?[part.clone()]);
            Ok(())
        };
        match (channels == RGBA, boxed) {
            (false, false) => resample::triangle_rows::<RGB, _>(from, to, next, emit),
            (false, true) => resample::box_rows::<RGB, _>(from, to, next, emit),
            (true, false) => resample::triangle_rows::<RGBA, _>(from, to, next, emit),
            (true, true) => resample::box_rows::<RGBA, _>(from, to, next, emit),
        }
    }

    /// [`Self::fitted`] as a picture.
    pub fn into_fitted(self, region: Region, (w, h): (u32, u32)) -> ImageResult<DynamicImage> {
        let channels = self.channels;
        let mut pixels = Vec::with_capacity(w as usize * h as usize * channels);
        self.fitted(region, (w, h), |_, row| pixels.extend_from_slice(row))?;
        picture(pixels, (w, h), channels)
    }
}

fn picture(pixels: Vec<u8>, (w, h): (u32, u32), channels: usize) -> ImageResult<DynamicImage> {
    let made = if channels == RGBA { ImageBuffer::from_raw(w, h, pixels).map(DynamicImage::ImageRgba8) } else { ImageBuffer::from_raw(w, h, pixels).map(DynamicImage::ImageRgb8) };
    made.ok_or_else(cut_short)
}

/// A picture's size from its header.
pub fn dimensions(path: &Path) -> ImageResult<(u32, u32)> {
    image::ImageReader::new(BufReader::new(open_regular(path)?)).with_guessed_format()?.into_dimensions()
}

/// The part `region` picks of `path` (given the picture's size), resized to
/// the size it picks: exactly the pixels of decoding all of `path` and
/// resizing that part ([`Rows::fitted`]).
pub fn shrunk(path: &Path, pick: impl FnOnce((u32, u32)) -> (Region, (u32, u32))) -> ImageResult<DynamicImage> {
    let rows = Rows::open(path, false)?;
    let (region, size) = pick(rows.size());
    rows.into_fitted(region, size)
}

/// `path` scaled to fit `edge × edge`, box-averaged: the pixels of
/// [`DynamicImage::thumbnail`] on the whole picture.
pub fn thumbnail(path: &Path, edge: u32) -> ImageResult<DynamicImage> {
    let (w, h) = dimensions(path)?;
    let ratio = (f64::from(edge) / f64::from(w.max(1))).min(f64::from(edge) / f64::from(h.max(1)));
    let side = |len: u32| ((f64::from(len) * ratio).round() as u32).max(1);
    let to = (side(w), side(h));
    if (w as f32) < to.0 as f32 * BOX_SHRINK || (h as f32) < to.1 as f32 * BOX_SHRINK {
        // Hardly smaller, or larger: not much to hold.
        return Ok(open_shared(path)?.thumbnail(edge, edge));
    }
    shrunk(path, |_| ((0, 0, w, h), to))
}

/// The size [`reduced`] decodes a `size` JPEG at for `enough`: the smaller
/// of a quarter and an eighth that still has those pixels. Not a half: the
/// decoder holds [`REDUCED_BYTES`] for every pixel it makes, several times
/// what reading the full rows and averaging them takes.
fn reduction(size: (u32, u32), enough: impl Fn((u32, u32)) -> bool) -> Option<JpegScale> {
    [(JpegScale::Eighth, 8), (JpegScale::Quarter, 4)].into_iter().find(|(_, by)| enough((size.0.div_ceil(*by), size.1.div_ceil(*by)))).map(|(scale, _)| scale)
}

/// A small copy of `path` that is still large `enough` (asked with the size
/// it would have): a JPEG decoded straight to a quarter or an eighth of its
/// size. `None` when it has to be read at full size (another format, or
/// nothing smaller is enough): use [`shrunk`].
pub fn reduced(path: &Path, enough: impl Fn((u32, u32)) -> bool) -> ImageResult<Option<DynamicImage>> {
    let mut file = open_regular(path)?;
    if format_of(&mut file)? != Some(ImageFormat::Jpeg) {
        return Ok(None);
    }
    drop(file);
    let Some(mut decoder) = jpeg(path)? else { return Ok(None) };
    let Some((w, h)) = decoder.dimensions() else { return Ok(None) };
    let Some(scale) = reduction((w as u32, h as u32), enough) else { return Ok(None) };
    decoder.set_options(jpeg_options().jpeg_set_out_colorspace(ColorSpace::RGB).jpeg_set_scale(scale));
    let Some((w, h)) = decoder.output_dimensions() else { return Ok(None) };
    // One it can't reduce (an unusual coding) is read at full size.
    let Ok(pixels) = decoder.decode() else { return Ok(None) };
    Ok(RgbImage::from_raw(w as u32, h as u32, pixels).map(DynamicImage::ImageRgb8))
}

/// `path` scaled to fit `edge × edge` for something small on screen: like
/// [`thumbnail`], but a JPEG comes from the smallest scale its decoder has
/// that is still at least that large. Waits for its [`Room`].
pub fn small(path: &Path, edge: u32) -> ImageResult<DynamicImage> {
    let _room = Room::for_picture(path);
    match reduced(path, |(w, h)| w.max(h) >= edge)? {
        Some(img) => Ok(img.thumbnail(edge, edge)),
        None => thumbnail(path, edge),
    }
}

/// Decodes an image file by its contents, not its name: album art, cached
/// downloads and notification images often have no (or a wrong) extension,
/// which [`image::open`] would refuse.
pub fn open_image(path: &Path) -> ImageResult<DynamicImage> {
    image::ImageReader::new(BufReader::new(open_regular(path)?)).with_guessed_format()?.decode()
}

/// One decode of a file, shared by everyone who asks for it while it's in
/// use ([`open_shared`]).
enum Shared {
    /// Someone is decoding it; wait for them.
    Decoding,
    /// Decoded; alive while any caller still holds it.
    Ready(Weak<DynamicImage>),
}

/// A file as decoded: its path, size and modification time (a changed file
/// is a new image).
type SharedKey = (PathBuf, u64, Option<SystemTime>);

fn shared() -> &'static (Mutex<HashMap<SharedKey, Shared>>, Condvar) {
    static SHARED: OnceLock<(Mutex<HashMap<SharedKey, Shared>>, Condvar)> = OnceLock::new();
    SHARED.get_or_init(|| (Mutex::new(HashMap::new()), Condvar::new()))
}

/// Decodes `path` like [`open_image`], once for all the callers that want
/// it at the same time: a wallpaper switch has the renderer, the frosted
/// copy, the depth effect and the theme's colours all reading the same
/// picture, and a separate full-size decode each would hold several copies
/// of an 8K image at once. A second caller waits for the decode in flight
/// and gets the same pixels; nothing is kept once the last caller is done.
pub fn open_shared(path: &Path) -> ImageResult<Arc<DynamicImage>> {
    let meta = std::fs::metadata(path).map_err(ImageError::IoError)?;
    let key: SharedKey = (path.to_path_buf(), meta.len(), meta.modified().ok());
    let (lock, ready) = shared();
    let mut map = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        match map.get(&key) {
            Some(Shared::Ready(weak)) => match weak.upgrade() {
                Some(image) => return Ok(image),
                None => break,
            },
            Some(Shared::Decoding) => map = ready.wait(map).unwrap_or_else(|e| e.into_inner()),
            None => break,
        }
    }
    map.insert(key.clone(), Shared::Decoding);
    drop(map);
    // A decoder panic must not leave `Decoding` behind: every later caller
    // for this picture would wait on it forever.
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open_image(path).map(Arc::new)));
    let mut map = lock.lock().unwrap_or_else(|e| e.into_inner());
    let result = match decoded {
        Ok(result) => result,
        Err(panic) => {
            map.remove(&key);
            drop(map);
            ready.notify_all();
            std::panic::resume_unwind(panic);
        }
    };
    map.retain(|_, slot| !matches!(slot, Shared::Ready(weak) if weak.strong_count() == 0));
    match &result {
        Ok(image) => {
            map.insert(key, Shared::Ready(Arc::downgrade(image)));
        }
        // Waiting callers try again themselves.
        Err(_) => {
            map.remove(&key);
        }
    }
    drop(map);
    ready.notify_all();
    result
}

/// What a JPEG decoded at a reduced size holds for each pixel it makes:
/// three planes of two-byte samples, and the RGB made from them.
const REDUCED_BYTES: u64 = 9;

/// Bytes pictures being decoded in the background may take together.
const ROOM: u64 = 48 * 1024 * 1024;

fn taken() -> &'static (Mutex<u64>, Condvar) {
    static TAKEN: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());
    &TAKEN
}

/// A background job's share of the memory pictures may take ([`Room::wait`]),
/// given back when dropped.
pub struct Room(u64);

impl Room {
    /// Waits until `bytes` more fit beside what other jobs hold. A job
    /// larger than all of it runs alone. Blocking: never on the UI thread,
    /// and never while holding another `Room`.
    pub fn wait(bytes: u64) -> Self {
        let (lock, freed) = taken();
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        while *held > 0 && *held + bytes > ROOM {
            held = freed.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        *held += bytes;
        Self(bytes)
    }

    /// [`Self::wait`] for reading `path`: what its decoder will hold,
    /// judged from its header. Nothing for a file that can't be read.
    pub fn for_picture(path: &Path) -> Self {
        Self::wait(decode_bytes(path).unwrap_or(0))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let (lock, freed) = taken();
        *lock.lock().unwrap_or_else(|e| e.into_inner()) -= self.0;
        freed.notify_all();
    }
}

/// Bytes of pixels [`Rows`] holds of `path` when it has to be decoded whole
/// (16-bit samples count twice); `None` when it comes a few rows at a time.
/// Judged from the header.
pub fn whole_bytes(path: &Path) -> ImageResult<Option<u64>> {
    let mut file = open_regular(path)?;
    let streams = match format_of(&mut file)? {
        Some(ImageFormat::Jpeg) => {
            let mut decoder = JpegDecoder::new_with_options(BufReader::new(file), jpeg_options());
            decoder.decode_headers().map_err(jpeg_error)?;
            in_one_pass(&decoder)
        }
        Some(ImageFormat::Png) => png(file)?.is_some(),
        _ => false,
    };
    if streams {
        return Ok(None);
    }
    let decoder = image::ImageReader::new(BufReader::new(open_regular(path)?)).with_guessed_format()?.into_decoder()?;
    Ok(Some(decoder.total_bytes()))
}

/// About how much reading `path` through [`Rows`] or [`reduced`] holds: the
/// file, a few rows and a quarter-size copy for a JPEG that comes in one
/// pass, two bytes a sample more for one that comes in several, a few rows
/// for a PNG that comes in order, and the whole picture for the rest.
fn decode_bytes(path: &Path) -> Option<u64> {
    let mut file = open_regular(path).ok()?;
    let len = file.metadata().ok()?.len();
    let bytes = |w: u32, h: u32| u64::from(w) * u64::from(h) * RGBA as u64;
    match format_of(&mut file).ok()? {
        Some(ImageFormat::Jpeg) => {
            let mut decoder = JpegDecoder::new_with_options(BufReader::new(file), jpeg_options());
            decoder.decode_headers().ok()?;
            let (w, h) = decoder.dimensions()?;
            let whole = if in_one_pass(&decoder) { 0 } else { bytes(w as u32, h as u32) };
            let quarter = (w as u64).div_ceil(4) * (h as u64).div_ceil(4) * REDUCED_BYTES;
            Some(len + bytes(w as u32, 2 * STRIP_ROWS as u32) + quarter + whole)
        }
        format => {
            let (w, h) = dimensions(path).ok()?;
            let strip = bytes(w, STRIP_ROWS as u32);
            let Some(whole) = whole_bytes(path).ok()? else { return Some(strip) };
            Some(if format == Some(ImageFormat::Png) { whole + strip } else { len + whole.max(bytes(w, h)) })
        }
    }
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    use super::*;

    /// Issue #16: album art cached without an extension still decodes.
    /// A wallpaper switch reads one picture from several threads at once:
    /// they share one decode, and a changed file is decoded again.
    #[test]
    fn concurrent_readers_share_one_decode() {
        let path = std::env::temp_dir().join(format!("mandara-shared-picture-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(64, 32, image::Rgba([10, 120, 200, 255])).save(&path).unwrap();
        let barrier = std::sync::Barrier::new(4);
        let images: Vec<Arc<image::DynamicImage>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        open_shared(&path).unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(images.windows(2).all(|w| Arc::ptr_eq(&w[0], &w[1])), "every reader got the same pixels");
        drop(images);
        image::RgbaImage::from_pixel(16, 16, image::Rgba([250, 10, 10, 255])).save(&path).unwrap();
        let changed = open_shared(&path).unwrap();
        assert_eq!((changed.width(), changed.height()), (16, 16), "a changed file is decoded again");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn images_open_by_content_not_name() {
        let path = std::env::temp_dir().join(format!("mandara-art-{}", std::process::id()));
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 40, 40, 255])).save_with_format(&path, image::ImageFormat::Png).unwrap();
        assert!(image::open(&path).is_err(), "image::open goes by the extension");
        let img = open_image(&path).unwrap();
        assert_eq!((img.width(), img.height()), (4, 4));
        std::fs::remove_file(&path).unwrap();
    }

    /// A picture with smooth areas, hard edges and noise.
    fn sample(w: u32, h: u32, alpha: bool) -> DynamicImage {
        let mut s = 0x9e37_79b9_u32;
        let img = RgbaImage::from_fn(w, h, |x, y| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (s >> 27) as u8;
            let band = if (x / 23 + y / 17) % 3 == 0 { 200 } else { 30 };
            image::Rgba([(x * 200 / w) as u8 + noise, band + noise, (y * 200 / h) as u8 + noise, if alpha { (x * 255 / w) as u8 } else { u8::MAX }])
        });
        if alpha { DynamicImage::ImageRgba8(img) } else { DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).into_rgb8()) }
    }

    /// Every kind of file the reader treats differently.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let (rgb, rgba) = (sample(403, 251, false), sample(403, 251, true));
        let save = |name: &str, img: &DynamicImage, format| {
            let path = dir.join(name);
            img.save_with_format(&path, format).unwrap();
            path
        };
        // As large as the others; the encoder here makes none of these.
        let interlaced = dir.join("interlaced.png");
        std::fs::write(&interlaced, include_bytes!("../tests/interlaced.png")).unwrap();
        vec![
            interlaced,
            save("a.jpg", &rgb, ImageFormat::Jpeg),
            save("gray.jpg", &DynamicImage::ImageLuma8(rgb.to_luma8()), ImageFormat::Jpeg),
            save("b.png", &rgb, ImageFormat::Png),
            save("c.png", &rgba, ImageFormat::Png),
            save("gray.png", &DynamicImage::ImageLuma8(rgb.to_luma8()), ImageFormat::Png),
            save("deep.png", &DynamicImage::ImageRgb16(rgb.to_rgb16()), ImageFormat::Png),
            save("d.webp", &rgb, ImageFormat::WebP),
        ]
    }

    /// Reading a row at a time changes no pixel: straight into a buffer,
    /// cropped, shrunk by averaging, resampled up and down, or as a
    /// thumbnail.
    #[test]
    fn rows_give_the_pixels_of_a_whole_decode() {
        let dir = tempfile::tempdir().unwrap();
        for path in files(dir.path()) {
            let whole = open_image(&path).unwrap();
            let rows = Rows::open(&path, true).unwrap();
            assert_eq!(rows.size(), (whole.width(), whole.height()));
            let channels = rows.channels();
            let as_read = |img: &DynamicImage| if channels == RGBA { img.to_rgba8().into_raw() } else { img.to_rgb8().into_raw() };
            let stride = 403 * channels + 5;
            let mut out = vec![0u8; stride * 251];
            let mut rows = rows;
            rows.read_into(&mut out, stride).unwrap();
            let packed: Vec<u8> = out.chunks(stride).flat_map(|row| &row[..403 * channels]).copied().collect();
            assert!(packed == as_read(&whole), "{path:?}: read into a buffer");
            for (region, to) in [((0, 0, 403, 251), (160, 100)), ((31, 20, 300, 200), (97, 61)), ((3, 4, 390, 240), (800, 500)), ((0, 0, 403, 251), (390, 240)), ((50, 60, 70, 80), (70, 80))] {
                let ours = Rows::open(&path, true).unwrap().into_fitted(region, to).unwrap();
                let (x, y, w, h) = region;
                let part = DynamicImage::ImageRgba8(whole.to_rgba8()).crop_imm(x, y, w, h);
                let theirs = if (w, h) != to && w as f32 >= to.0 as f32 * BOX_SHRINK && h as f32 >= to.1 as f32 * BOX_SHRINK {
                    DynamicImage::ImageRgba8(image::imageops::thumbnail(&part, to.0, to.1))
                } else {
                    part.resize_exact(to.0, to.1, image::imageops::FilterType::Triangle)
                };
                assert!(ours.as_bytes() == as_read(&theirs), "{path:?}: {region:?} to {to:?}");
            }
            for edge in [40, 128, 390, 600] {
                assert!(thumbnail(&path, edge).unwrap().to_rgba8() == whole.thumbnail(edge, edge).to_rgba8(), "{path:?}: fitted in {edge}");
            }
            assert!(shrunk(&path, |_| ((400, 0, 10, 10), (5, 5))).is_err(), "a part outside the picture");
        }
    }

    /// A JPEG that ends early shows as far as it goes, as with the image
    /// crate; anything unreadable is an error, never a panic.
    #[test]
    fn damaged_pictures_show_what_they_have_or_fail() {
        let dir = tempfile::tempdir().unwrap();
        for path in files(dir.path()) {
            let bytes = std::fs::read(&path).unwrap();
            for keep in [0, 1, 20, bytes.len() / 3, bytes.len() * 9 / 10] {
                let cut = dir.path().join("cut");
                std::fs::write(&cut, &bytes[..keep]).unwrap();
                let ours = thumbnail(&cut, 64).map(|img| img.to_rgba8());
                match open_image(&cut) {
                    Ok(whole) => assert!(ours.unwrap() == whole.thumbnail(64, 64).to_rgba8(), "{path:?} cut to {keep}"),
                    Err(_) => assert!(ours.is_err(), "{path:?} cut to {keep}"),
                }
                let _ = reduced(&cut, |_| true);
            }
        }
        assert!(Rows::open(&dir.path().join("missing"), false).is_err());
    }

    /// A decoder keeps twice the pixels of a JPEG that comes in several
    /// passes: a wallpaper change has several readers of one, not decoders.
    #[test]
    fn readers_of_a_progressive_jpeg_share_one_decode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.jpg");
        std::fs::write(&path, include_bytes!("../tests/progressive.jpg")).unwrap();
        let (a, b) = (Rows::open(&path, true).unwrap(), Rows::open(&path, false).unwrap());
        assert!(matches!((&a.source, &b.source), (Source::Whole { img: a, .. }, Source::Whole { img: b, .. }) if Arc::ptr_eq(a, b)));
        assert!(reduced(&path, |_| true).unwrap().is_none(), "no decoder of its own");
        assert_eq!(thumbnail(&path, 8).unwrap().to_rgb8(), open_image(&path).unwrap().thumbnail(8, 8).to_rgb8());
    }

    #[test]
    fn a_jpeg_is_reduced_to_the_smallest_size_that_is_enough() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        sample(400, 240, false).save_with_format(&path, ImageFormat::Jpeg).unwrap();
        let at_least = |w: u32| reduced(&path, move |(rw, _)| rw >= w).unwrap().map(|img| (img.width(), img.height()));
        assert_eq!(at_least(50), Some((50, 30)));
        assert_eq!(at_least(51), Some((100, 60)));
        assert_eq!(at_least(101), None, "a half costs more than reading it at full size");
        // It is the same picture, only smaller.
        let (small, whole) = (reduced(&path, |(w, _)| w >= 100).unwrap().unwrap().to_rgb8(), open_image(&path).unwrap());
        let averaged = image::imageops::thumbnail(&whole.to_rgb8(), 100, 60);
        let off: u64 = small.as_raw().iter().zip(averaged.as_raw()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        assert!(off / (small.as_raw().len() as u64) < 3, "off by {off} over {} values", small.as_raw().len());
        let png = dir.path().join("a.png");
        whole.save_with_format(&png, ImageFormat::Png).unwrap();
        assert!(reduced(&png, |_| true).unwrap().is_none());
    }

    /// Large pictures wait for each other, small ones go together, and one
    /// larger than all the room still gets its turn.
    #[test]
    fn jobs_share_the_room_for_pictures() {
        let first = Room::wait(ROOM * 3);
        let (tx, rx) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            let _room = Room::wait(ROOM / 2);
            let _beside = Room::wait(ROOM / 4);
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(50)).is_err(), "no room beside the large one");
        drop(first);
        rx.recv().unwrap();
        waiting.join().unwrap();
        let dir = tempfile::tempdir().unwrap();
        for path in files(dir.path()) {
            let (pixels, strip) = (403 * 251, 403 * STRIP_ROWS as u64 * 4);
            let held = decode_bytes(&path).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            let whole = match name {
                "a.jpg" | "b.png" | "c.png" => None,
                "gray.jpg" | "gray.png" => Some(pixels),
                "deep.png" => Some(pixels * 6),
                "d.webp" | "interlaced.png" => Some(pixels * 3),
                other => panic!("{other}"),
            };
            assert_eq!(whole_bytes(&path).unwrap(), whole, "{name}");
            match (name, whole) {
                ("b.png" | "c.png", _) => assert_eq!(held, strip, "{name}"),
                ("gray.png" | "deep.png" | "interlaced.png", Some(whole)) => assert_eq!(held, whole + strip, "{name}"),
                (_, None) => assert!(held < pixels * 4, "{name}: {held}"),
                (_, Some(_)) => assert!(held > pixels * 4, "{name}: {held}"),
            }
        }
        assert_eq!(decode_bytes(Path::new("/nonexistent")), None);
    }
}
