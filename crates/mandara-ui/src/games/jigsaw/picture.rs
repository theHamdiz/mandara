//! From a picture to pieces, off the UI thread.
//!
//! A chosen picture is decoded within the shell's decode limits, shrunk
//! straight from the decoded pixels, laid on paper if it is see-through,
//! turned the way up its camera says and kept as a small private copy, so
//! the puzzle goes on when the original is moved or deleted. The copy is
//! the whole picture and written once: every puzzle of it crops it to its
//! own grid in memory. All pieces are then cut into one sheet: one bitmap
//! and one texture, whatever their number.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::RenderImage;
use image::{DynamicImage, GenericImageView as _, RgbImage, RgbaImage};
use tiny_skia::{FillRule, Mask, Paint, Pixmap, Stroke, Transform};

use super::board::grid;
use super::shape::{Cut, REACH};
use crate::plugins::render_image::PreparedImage;
use crate::wallpaper::{Room, Unfit, open_turned};

/// Longest side of the private copy.
pub const KEEP_PX: u32 = 1600;
const KEEP_QUALITY: u8 = 90;
/// What shows through a see-through picture.
const PAPER: [u8; 3] = [0xF3, 0xF0, 0xEA];
/// Longest side of a photo from the network: Commons is asked for one
/// about [`KEEP_PX`] long and answers in steps of its own.
const PHOTO_MAX_PX: u32 = 4096;
/// What decoding a picture may take in the shell itself: a PNG of 8 to 10
/// megapixels, a JPEG of 4. A larger one has a process of its own
/// ([`super::worker`]).
pub(super) const IN_SHELL: Room = Room { file: 4 << 20, all: 40 << 20, guarded: false };
/// The private copy is no larger than [`KEEP_PX`], however dense.
const KEPT: Room = Room { file: 16 << 20, all: 40 << 20, guarded: false };
/// Smallest picture worth cutting.
const MIN_PX: u32 = 16;
/// Device px of a cell: enough to see, and a sheet a texture can hold.
const CELL_PX: (u32, u32) = (8, 400);
const MAX_SHEET_PX: u32 = 4096;
/// The rounded look of a piece's edge: how much the light side gains and the
/// dark side loses, and one px of it for so many of the picture's longest
/// side, whether that is cut into 12 pieces or 300.
const BEVEL: (f32, f32) = (0.34, 0.42);
const BEVEL_PER_PX: f32 = 700.0;
/// The seams of a finished picture: black, this wide and this strong.
const SEAM_PX: f32 = 1.0;
const SEAM_ALPHA: f32 = 0.16;

/// The picture that ships with the game.
const BUILTIN: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/games/picture-puzzle/default.svg"));

/// Where a new puzzle's picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf),
    Wallpaper(PathBuf),
    Builtin,
    /// A private copy made earlier.
    Kept(u64),
}

/// The private copy `id`.
pub fn kept_path(id: u64) -> PathBuf {
    folder().join(format!("{KEPT_PREFIX}{id:016x}.jpg"))
}

fn folder() -> PathBuf {
    let data = if cfg!(test) { std::env::temp_dir().join(format!("mandara-test-{}", std::process::id())) } else { mandara_config::paths::data_dir() };
    data.join("games")
}

const KEPT_PREFIX: &str = "picture-puzzle-";

/// Removes every copy but `keep`, left behind when the shell ended before
/// it could, and those a save set aside names: `aside` is what that one
/// holds, readable or not (blocking).
pub fn forget_others(keep: Option<u64>, aside: &[u8]) {
    forget_in(&folder(), keep, aside);
}

/// The copies made since the shell started. What an earlier run left behind
/// is none of these: a load that was overtaken by a newer game, whose save it
/// can't know, leaves them alone. (Eight bytes a puzzle.)
static MADE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn forget_in(folder: &Path, keep: Option<u64>, aside: &[u8]) {
    let made = |id: u64| MADE.lock().unwrap_or_else(PoisonError::into_inner).contains(&id);
    // Numbers in what may be cut off or of another version.
    let named = |id| aside.split(|b| !b.is_ascii_digit()).any(|n| std::str::from_utf8(n).ok().and_then(|n| n.parse().ok()) == Some(id));
    let Ok(dir) = std::fs::read_dir(folder) else { return };
    for file in dir.flatten() {
        let name = file.file_name();
        let id = name.to_str().and_then(|n| n.strip_prefix(KEPT_PREFIX)?.strip_suffix(".jpg")).map(|id| u64::from_str_radix(id, 16).ok());
        if id.is_some_and(|id| id.is_none_or(|id| keep != Some(id) && !named(id) && !made(id))) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Lays a pixel on paper.
fn on_paper([r, g, b, a]: [u8; 4]) -> [u8; 3] {
    let a = u32::from(a);
    let mix = |v: u8, paper: u8| ((u32::from(v) * a + u32::from(paper) * (255 - a) + 127) / 255) as u8;
    [mix(r, PAPER[0]), mix(g, PAPER[1]), mix(b, PAPER[2])]
}

/// `picture` without transparency at `to`, no larger than it is: every new
/// pixel is the mean of the ones it covers. Besides the result it holds
/// three rows of sums, whatever the picture's size.
fn shrink(picture: &DynamicImage, to: (u32, u32)) -> RgbImage {
    match picture {
        DynamicImage::ImageRgb8(p) => shrink_rows(p.dimensions(), to, |y| line(p, p.width(), y).iter().copied()),
        DynamicImage::ImageRgba8(p) => shrink_rows(p.dimensions(), to, |y| line(p, p.width(), y).iter().copied().map(on_paper)),
        p => shrink_rows((p.width(), p.height()), to, |y| (0..p.width()).map(move |x| on_paper(p.get_pixel(x, y).0))),
    }
}

/// Row `y` of tightly packed pixels.
fn line<const N: usize>(pixels: &[u8], width: u32, y: u32) -> &[[u8; N]] {
    let len = width as usize * N;
    pixels[y as usize * len..][..len].as_chunks::<N>().0
}

/// [`shrink`] over the rows `row` reads. Exact: a source pixel counts in
/// whole parts, `width` of the result to each across and `height` down.
fn shrink_rows<R: Iterator<Item = [u8; 3]>>((w, h): (u32, u32), (to_w, to_h): (u32, u32), row: impl Fn(u32) -> R) -> RgbImage {
    let (to_w, to_h) = (to_w.clamp(1, w), to_h.clamp(1, h));
    let mut out = RgbImage::new(to_w, to_h);
    // One place more: the last pixel's share past the end, always nothing.
    let places = to_w as usize + 1;
    let mut across = vec![[0u32; 3]; places];
    let (mut now, mut next) = (vec![[0u64; 3]; places], vec![[0u64; 3]; places]);
    let whole = u64::from(w) * u64::from(h);
    let mut lines = out.rows_mut();
    // How much of the current place is still to fill.
    let mut left_y = h;
    for y in 0..h {
        across.fill([0; 3]);
        let (mut at, mut left) = (0, w);
        for pixel in row(y) {
            let first = left.min(to_w);
            for (c, v) in pixel.into_iter().enumerate() {
                across[at][c] += u32::from(v) * first;
            }
            left -= first;
            if left == 0 {
                (at, left) = (at + 1, w - (to_w - first));
                if first < to_w {
                    for (c, v) in pixel.into_iter().enumerate() {
                        across[at][c] += u32::from(v) * (to_w - first);
                    }
                }
            }
        }
        let first = left_y.min(to_h);
        for ((now, next), sum) in now.iter_mut().zip(&mut next).zip(&across) {
            for c in 0..sum.len() {
                now[c] += u64::from(sum[c]) * u64::from(first);
                next[c] += u64::from(sum[c]) * u64::from(to_h - first);
            }
        }
        left_y -= first;
        if left_y == 0 {
            left_y = h - (to_h - first);
            for (to, sum) in lines.next().into_iter().flatten().zip(&now) {
                to.0 = sum.map(|v| ((v + whole / 2) / whole) as u8);
            }
            std::mem::swap(&mut now, &mut next);
            next.fill([0; 3]);
        }
    }
    out
}

fn draw_builtin(width: u32) -> Result<RgbImage, String> {
    let tree = resvg::usvg::Tree::from_data(BUILTIN, &resvg::usvg::Options::default()).map_err(|e| e.to_string())?;
    let k = width as f32 / tree.size().width();
    let mut drawn = tiny_skia::Pixmap::new(width, (tree.size().height() * k).round() as u32).ok_or("no room for the picture")?;
    resvg::render(&tree, Transform::from_scale(k, k), &mut drawn.as_mut());
    let (w, h) = (drawn.width(), drawn.height());
    // The picture covers its canvas: premultiplied is straight.
    RgbaImage::from_raw(w, h, drawn.take()).map(|p| shrink(&p.into(), (w, h))).ok_or_else(|| "bad picture buffer".to_string())
}

/// Reads a picture, upright and without transparency, at most [`KEEP_PX`]
/// long (blocking, and no use once `cancel` is set).
pub(crate) fn read(source: &Source, cancel: &AtomicBool) -> Result<RgbImage, Unfit> {
    match source {
        Source::Builtin => Ok(draw_builtin(KEEP_PX)?),
        Source::File(path) | Source::Wallpaper(path) => read_file(path, cancel),
        Source::Kept(id) => decode(&kept_path(*id), KEPT),
    }
}

/// A small picture is decoded here, a large one and a video in a process of
/// their own.
fn read_file(path: &Path, cancel: &AtomicBool) -> Result<RgbImage, Unfit> {
    if !mandara_media::is_video(path) {
        match decode(path, IN_SHELL) {
            Err(Unfit::TooLarge(_)) => {}
            done => return done,
        }
    }
    super::worker::decode(path, cancel)
}

/// Decodes a picture there is `room` for (blocking).
pub(super) fn decode(path: &Path, room: Room) -> Result<RgbImage, Unfit> {
    Ok(settle(open_turned(path, room)?)?)
}

/// A video's first frame (blocking).
pub(super) fn first_frame(path: &Path) -> Result<RgbImage, Unfit> {
    Ok(settle((DynamicImage::ImageRgba8(mandara_media::first_frame(path)?), image::metadata::Orientation::NoTransforms))?)
}

/// [`read`] for a photo that came over the network.
pub fn read_photo(bytes: &[u8]) -> Result<RgbImage, String> {
    settle(crate::wallpaper::decode_turned(bytes, PHOTO_MAX_PX, IN_SHELL)?)
}

fn settle((picture, orientation): (DynamicImage, image::metadata::Orientation)) -> Result<RgbImage, String> {
    let (w, h) = (picture.width(), picture.height());
    let k = (KEEP_PX as f32 / w.max(h) as f32).min(1.0);
    let side = |v: u32| (v as f32 * k).round() as u32;
    let to = (side(w), side(h));
    // A long strip has the pixels only until it is shrunk.
    if to.0.min(to.1) < MIN_PX {
        return Err(format!("{w} × {h} is too small for a puzzle"));
    }
    let small = shrink(&picture, to);
    // The full-size pixels go before anything else is made.
    drop(picture);
    let mut small = DynamicImage::ImageRgb8(small);
    small.apply_orientation(orientation);
    Ok(small.into_rgb8())
}

/// The grid for about `count` pieces of a picture this size.
pub fn grid_for(picture: &RgbImage, count: u16) -> (u8, u8) {
    grid(count, picture.width() as f32 / picture.height() as f32)
}

/// The picture's middle in the grid's shape.
pub fn crop(picture: RgbImage, (cols, rows): (u8, u8)) -> RgbImage {
    let (w, h) = picture.dimensions();
    let cell = (w as f32 / f32::from(cols)).min(h as f32 / f32::from(rows));
    let (cw, ch) = (((cell * f32::from(cols)) as u32).clamp(1, w), ((cell * f32::from(rows)) as u32).clamp(1, h));
    if (cw, ch) == (w, h) {
        return picture;
    }
    image::imageops::crop_imm(&picture, (w - cw) / 2, (h - ch) / 2, cw, ch).to_image()
}

/// Writes the private copy (blocking).
pub fn keep(picture: &RgbImage, id: u64) -> Result<(), String> {
    // Before there is a file to find.
    MADE.lock().unwrap_or_else(PoisonError::into_inner).push(id);
    write_copy(picture, &kept_path(id))
}

fn write_copy(picture: &RgbImage, path: &Path) -> Result<(), String> {
    let mut bytes = Vec::new();
    picture.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, KEEP_QUALITY)).map_err(|e| e.to_string())?;
    super::super::save_io::write(path, &bytes)
}

/// Every piece of a puzzle, cut out side by side in one image.
#[derive(Clone)]
pub struct Sheet {
    pub image: Arc<RenderImage>,
    /// Device px of a cell, and of the room around it for knobs.
    pub cell: u32,
    pub margin: u32,
    /// Pieces in a row of the sheet.
    pub across: u32,
    pub size: (u32, u32),
}

impl Sheet {
    /// Side of one piece's box.
    pub fn side(&self) -> u32 {
        self.cell + 2 * self.margin
    }

    /// A piece's box in the sheet.
    pub fn corner(&self, piece: usize) -> (u32, u32) {
        let piece = piece as u32;
        (piece % self.across * self.side(), piece / self.across * self.side())
    }

    /// Whether a piece has any of itself at `(x, y)`, in cells from the
    /// middle of its own cell, upright.
    pub fn covers(&self, piece: usize, (x, y): (f32, f32)) -> bool {
        let half = self.side() as f32 / 2.0;
        let (px, py) = (x * self.cell as f32 + half, y * self.cell as f32 + half);
        let side = self.side() as f32;
        if !(0.0..side).contains(&px) || !(0.0..side).contains(&py) {
            return false;
        }
        let (cx, cy) = self.corner(piece);
        let at = ((cy + py as u32) as usize * self.size.0 as usize + (cx + px as u32) as usize) * 4 + 3;
        self.image.as_bytes(0).and_then(|b| b.get(at)).is_some_and(|a| *a > u8::MAX / 2)
    }
}

/// The cell size a sheet is really cut at, for a wanted one.
pub fn sheet_cell((cols, rows): (u8, u8), wanted: u32) -> u32 {
    let pieces = u32::from(cols) * u32::from(rows);
    let mut cell = wanted.clamp(CELL_PX.0, CELL_PX.1);
    while cell > CELL_PX.0 && layout(pieces, cell).2 > MAX_SHEET_PX {
        cell -= 1;
    }
    cell
}

/// `(margin, pieces across, longest side)` of a sheet.
fn layout(pieces: u32, cell: u32) -> (u32, u32, u32) {
    let margin = (cell as f32 * REACH).ceil() as u32 + 2;
    let across = (pieces as f32).sqrt().ceil() as u32;
    (margin, across, across.max(pieces.div_ceil(across)) * (cell + 2 * margin))
}

/// `picture` at `cell` device px for each cell of `grid`.
fn fit(picture: &RgbImage, grid: (u8, u8), cell: u32) -> Cow<'_, RgbImage> {
    let (w, h) = (u32::from(grid.0) * cell, u32::from(grid.1) * cell);
    if picture.dimensions() == (w, h) {
        Cow::Borrowed(picture)
    } else if w <= picture.width() && h <= picture.height() {
        Cow::Owned(shrink_rows(picture.dimensions(), (w, h), |y| line(picture, picture.width(), y).iter().copied()))
    } else {
        Cow::Owned(image::imageops::resize(picture, w, h, image::imageops::FilterType::Triangle))
    }
}

/// Width of the pieces' rounded edge.
fn bevel(grid: (u8, u8), cell: u32) -> usize {
    ((u32::from(grid.0.max(grid.1)) * cell) as f32 / BEVEL_PER_PX).round().max(1.0) as usize
}

/// The finished picture in one piece.
#[derive(Clone)]
pub struct Whole {
    pub image: Arc<RenderImage>,
    /// Device px of a cell.
    pub cell: u32,
}

/// A cropped picture as it is once the puzzle is solved: whole, its seams a
/// hairline, `cell` device px for each cell (blocking).
pub fn whole(picture: &RgbImage, grid: (u8, u8), seed: u64, cell: u32) -> Result<Whole, String> {
    let prepared = PreparedImage::new();
    let picture = fit(picture, grid, cell);
    let mut drawn = Pixmap::new(picture.width(), picture.height()).ok_or("no room for the picture")?;
    for (to, from) in drawn.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(line::<3>(&picture, picture.width() * picture.height(), 0)) {
        *to = [from[0], from[1], from[2], u8::MAX];
    }
    drop(picture);
    if let Some(seams) = Cut::new(grid.0, grid.1, seed).seams(cell as f32) {
        let mut ink = Paint { anti_alias: true, ..Paint::default() };
        ink.set_color(tiny_skia::Color::from_rgba(0.0, 0.0, 0.0, SEAM_ALPHA).ok_or("bad seam")?);
        drawn.stroke_path(&seams, &ink, &Stroke { width: SEAM_PX, ..Stroke::default() }, Transform::identity(), None);
    }
    let (w, h) = (drawn.width(), drawn.height());
    // Opaque: premultiplied is straight.
    let image = RgbaImage::from_raw(w, h, drawn.take()).ok_or("bad picture buffer")?;
    Ok(Whole { image: prepared.finish(image), cell })
}

/// Cuts a cropped picture into its pieces, `cell` device px each
/// (blocking).
pub fn cut(picture: &RgbImage, grid: (u8, u8), seed: u64, cell: u32) -> Sheet {
    // The retained handle first, the working buffers after it.
    let prepared = PreparedImage::new();
    let (cols, rows) = (u32::from(grid.0), u32::from(grid.1));
    let pieces = cols * rows;
    let (margin, across, _) = layout(pieces, cell);
    let side = cell + 2 * margin;
    let (w, h) = (across * side, pieces.div_ceil(across) * side);
    let mut sheet = RgbaImage::new(w, h);
    let picture = &*fit(picture, grid, cell);
    let outlines = Cut::new(grid.0, grid.1, seed);
    let bevel = bevel(grid, cell);
    if let Some(mut mask) = Mask::new(side, side) {
        for piece in 0..pieces {
            let Some(path) = outlines.outline(piece as usize, cell as f32, margin as f32) else { continue };
            mask.clear();
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            let (col, row) = (piece % cols, piece / cols);
            stamp(&mut sheet, (piece % across * side, piece / across * side), picture, ((col * cell) as i32 - margin as i32, (row * cell) as i32 - margin as i32), mask.data(), side as usize, bevel);
        }
    }
    Sheet { image: prepared.finish(sheet), cell, margin, across, size: (w, h) }
}

/// Copies one piece's pixels into its box, lit from the top left.
fn stamp(sheet: &mut RgbaImage, to: (u32, u32), picture: &RgbImage, from: (i32, i32), mask: &[u8], side: usize, bevel: usize) {
    let (pw, ph) = (picture.width() as i32, picture.height() as i32);
    let width = sheet.width() as usize;
    let out = sheet.as_flat_samples_mut().samples;
    let source = picture.as_raw();
    let cover = |x: usize, y: usize| mask.get(y * side + x).copied().map_or(0.0, f32::from) / 255.0;
    for y in 0..side {
        for x in 0..side {
            let a = mask[y * side + x];
            if a == 0 {
                continue;
            }
            let sx = (from.0 + x as i32).clamp(0, pw - 1) as usize;
            let sy = (from.1 + y as i32).clamp(0, ph - 1) as usize;
            let pixel = &source[(sy * pw as usize + sx) * 3..][..3];
            // Where the piece ends toward the light it shines, away from
            // it it falls into shade.
            let light = (1.0 - cover(x.saturating_sub(bevel), y.saturating_sub(bevel))) * BEVEL.0;
            let shade = (1.0 - cover((x + bevel).min(side - 1), (y + bevel).min(side - 1))) * BEVEL.1;
            let at = ((to.1 as usize + y) * width + to.0 as usize + x) * 4;
            for (to, v) in out[at..at + 3].iter_mut().zip(pixel) {
                let v = f32::from(*v);
                *to = ((v + (255.0 - v) * light) * (1.0 - shade)).round() as u8;
            }
            out[at + 3] = a;
        }
    }
}

/// A PNG that says it is `w` × `h`; its pixels start and never come.
#[cfg(test)]
pub fn claiming(w: u32, h: u32) -> Vec<u8> {
    let mut png = Vec::new();
    let mut e = png::Encoder::new(&mut png, w, h);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_chunk(png::chunk::IDAT, &[0x78, 0x9c]).unwrap();
    png
}

#[cfg(test)]
mod tests {
    use super::*;

    static NOT: AtomicBool = AtomicBool::new(false);

    fn stripes(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 90]))
    }

    #[test]
    fn the_builtin_picture_draws_opaque_and_detailed() {
        let p = read(&Source::Builtin, &AtomicBool::new(false)).unwrap();
        assert_eq!(p.dimensions(), (KEEP_PX, (KEEP_PX * 2).div_ceil(3)));
        // Every piece of the hardest puzzle has something to go by.
        let (cols, rows) = grid_for(&p, 24);
        let (cw, ch) = (p.width() / u32::from(cols), p.height() / u32::from(rows));
        for i in 0..u32::from(cols) * u32::from(rows) {
            let part = image::imageops::crop_imm(&p, i % u32::from(cols) * cw, i / u32::from(cols) * ch, cw, ch).to_image();
            let lum = |f: fn(u8, u8) -> u8, start| part.pixels().map(|p| p.0[0]).fold(start, f);
            assert!(lum(u8::max, 0) - lum(u8::min, 255) > 6, "piece {i} is flat");
        }
    }

    #[test]
    fn large_pictures_shrink_and_tiny_ones_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.png");
        stripes(4000, 1000).save(&big).unwrap();
        assert_eq!(read_file(&big, &NOT).unwrap().dimensions(), (1600, 400));
        let tiny = dir.path().join("tiny.png");
        stripes(20, 8).save(&tiny).unwrap();
        assert!(read_file(&tiny, &NOT).unwrap_err().to_string().contains("too small"));
        let strip = dir.path().join("strip.png");
        stripes(10_000, 16).save(&strip).unwrap();
        assert!(read_file(&strip, &NOT).unwrap_err().to_string().contains("too small"), "it would be 1600 × 3");
        stripes(10_000, 100).save(&strip).unwrap();
        assert_eq!(read_file(&strip, &NOT).unwrap().dimensions(), (1600, 16));
        let text = dir.path().join("notes.png");
        std::fs::write(&text, "not a picture").unwrap();
        assert!(read_file(&text, &NOT).is_err());
        assert!(read_file(&dir.path().join("gone.png"), &NOT).is_err());
    }

    /// A small file can claim any size: it is refused before its pixels
    /// are allocated.
    #[test]
    fn a_picture_past_the_decode_limits_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claims.png");
        std::fs::write(&path, claiming(11_000, 11_000)).unwrap();
        let e = read_file(&path, &NOT).unwrap_err();
        assert!(matches!(e, Unfit::TooLarge(_)), "{e}");
    }

    #[test]
    fn a_pieces_edge_is_as_wide_at_12_pieces_as_at_300() {
        for longest in [560, 1120, 2240] {
            assert_eq!(bevel((4, 3), longest / 4), bevel((20, 15), longest / 20));
        }
        assert_eq!((bevel((4, 3), 140), bevel((4, 3), 280)), (1, 2));
    }

    /// Finished, the picture is the reward: no frame, no bevel, and seams
    /// that hardly darken it.
    #[test]
    fn the_finished_picture_has_faint_seams_and_no_edge() {
        let picture = RgbImage::from_pixel(240, 160, image::Rgb([200, 160, 120]));
        let w = whole(&picture, (6, 4), 9, 40).unwrap();
        let size = w.image.size(0);
        assert_eq!((size.width.0, size.height.0, w.cell), (240, 160, 40));
        let bytes = w.image.as_bytes(0).unwrap();
        // Blue first, as the renderer wants it.
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&bytes[(y * 240 + x) * 4..][..4]).unwrap();
        let (plain, mut touched) = ([120, 160, 200, 255], 0);
        for y in 0..160 {
            for x in 0..240 {
                let [b, g, r, a] = at(x, y);
                assert!(a == 255 && b >= 96 && g >= 128 && r >= 160, "{:?} at {x},{y}", at(x, y));
                touched += usize::from(at(x, y) != plain);
            }
        }
        assert!((800..6000).contains(&touched), "{touched} px of seams");
        // Only where a seam ends does it reach the edge.
        let edge = (0..240).flat_map(|x| [(x, 0), (x, 159)]).chain((0..160).flat_map(|y| [(0, y), (239, y)]));
        assert!(edge.filter(|(x, y)| at(*x, *y) != plain).count() <= 16 * 3);
    }

    /// A photo is refused by the size in its header, long before one of
    /// your own of that size would be.
    #[test]
    fn a_photo_larger_than_commons_was_asked_for_is_refused_by_its_header() {
        for (w, h) in [(4097, 600), (600, 4097), (5000, 5000)] {
            let e = read_photo(&claiming(w, h)).unwrap_err();
            assert!(e.contains(&format!("{w} × {h}")) && e.contains("4096"), "{e}");
        }
        // Within the sides, and still more than the shell has room for.
        assert!(read_photo(&claiming(4096, 4096)).unwrap_err().contains("more than"));
        // This one is let in, and fails for its missing pixels only.
        let e = read_photo(&claiming(4096, 2000)).unwrap_err();
        assert!(!e.contains("more than"), "{e}");
        let mut jpeg = Vec::new();
        stripes(1920, 1280).write_with_encoder(image::codecs::jpeg::JpegEncoder::new(&mut jpeg)).unwrap();
        assert_eq!(read_photo(&jpeg).unwrap().dimensions(), (1600, 1067));
    }

    #[test]
    fn shrinking_takes_the_mean_of_what_a_pixel_covers() {
        // Two dark, one light, across; one row light, two dark, down.
        let p = RgbImage::from_fn(3, 3, |x, y| image::Rgb([if x == 2 { 255 } else { 0 }, if y == 0 { 240 } else { 0 }, 60]));
        assert_eq!(shrink(&p.clone().into(), (1, 1)).get_pixel(0, 0).0, [85, 80, 60]);
        let half = shrink(&p.clone().into(), (2, 2));
        // 1.5 source pixels each way: a third of the second is the light one.
        assert_eq!((half.get_pixel(0, 0).0, half.get_pixel(1, 1).0), ([0, 160, 60], [170, 0, 60]));
        assert_eq!(shrink(&p.clone().into(), (3, 3)), p, "the same size changes nothing");
        // Any pixel format, and never past the picture's own size.
        let deep = DynamicImage::ImageRgb8(p.clone()).into_rgba16();
        assert_eq!(shrink(&deep.into(), (9, 9)), p);
        for (w, h, to) in [(4001, 7, (1600, 3)), (17, 900, (5, 899)), (1600, 1067, (561, 374))] {
            let flat = RgbImage::from_pixel(w, h, image::Rgb([255, 1, 128]));
            let small = shrink(&flat.into(), to);
            assert_eq!(small.dimensions(), to);
            assert!(small.pixels().all(|p| p.0 == [255, 1, 128]), "{w} × {h} to {to:?}");
        }
    }

    /// Opening a pipe waits for someone to write to it, for ever.
    #[test]
    fn a_pipe_or_a_folder_is_refused_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("photo.jpg");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        for path in [pipe.as_path(), dir.path(), Path::new("/dev/zero")] {
            assert!(read_file(path, &NOT).unwrap_err().to_string().contains("not a regular file"), "{}", path.display());
        }
    }

    /// Decoding a phone's photo takes more than the whole shell has.
    #[test]
    fn a_large_picture_is_not_decoded_in_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let refused = |path: &Path, room| matches!(open_turned(path, room), Err(Unfit::TooLarge(_)));
        save_photo(&stripes(3000, 2000), 6, &path("photo.jpg"));
        RgbaImage::from_pixel(4000, 3000, image::Rgba([9, 9, 9, 128])).save(path("large.png")).unwrap();
        for name in ["photo.jpg", "large.png"] {
            assert!(refused(&path(name), IN_SHELL), "{name}");
        }
        // They come all the same, turned and on paper.
        let p = read_file(&path("photo.jpg"), &NOT).unwrap();
        assert_eq!(p.dimensions(), (1067, 1600));
        assert!(p.get_pixel(500, 1500).0[0] > p.get_pixel(500, 100).0[0] + 100);
        let p = read_file(&path("large.png"), &NOT).unwrap();
        assert_eq!((p.dimensions(), p.get_pixel(3, 3).0), ((1600, 1200), on_paper([9, 9, 9, 128])));
        // Small ones stay: two and eight megapixels.
        stripes(1920, 1280).save(path("small.jpg")).unwrap();
        stripes(4000, 2000).save(path("small.png")).unwrap();
        for name in ["small.jpg", "small.png"] {
            assert!(open_turned(&path(name), IN_SHELL).is_ok(), "{name}");
        }
    }

    /// A JPEG is read whole, whatever its header says.
    #[test]
    fn a_small_picture_in_a_huge_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        stripes(64, 32).save(&path).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_len(65 << 20).unwrap();
        let e = read_file(&path, &NOT).unwrap_err();
        assert!(matches!(e, Unfit::TooLarge(_)), "{e}");
    }

    /// A canvas of 64 pixels around a frame that says it has 16383 a side:
    /// the decoder would work in 400 MB before it saw they differ.
    fn hiding() -> Vec<u8> {
        let chunk = |name: &[u8; 4], data: &[u8]| [name.as_slice(), &(data.len() as u32).to_le_bytes(), data].concat();
        // A key frame, then its start code and sides.
        let mut frame = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a, 0xff, 0x3f, 0xff, 0x3f];
        frame.resize(512, 0);
        let body = [b"WEBP".as_slice(), &chunk(b"VP8X", &[0, 0, 0, 0, 63, 0, 0, 63, 0, 0]), &chunk(b"VP8 ", &frame)].concat();
        chunk(b"RIFF", &body)
    }

    #[test]
    fn a_webp_that_hides_its_size_is_not_decoded_in_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.webp");
        std::fs::write(&path, hiding()).unwrap();
        assert!(matches!(open_turned(&path, IN_SHELL), Err(Unfit::TooLarge(_))));
        let e = read_file(&path, &NOT).unwrap_err();
        assert!(matches!(e, Unfit::Unusable(_)), "{e}");
        // One that has nothing to hide stays.
        stripes(300, 200).save(&path).unwrap();
        assert!(open_turned(&path, IN_SHELL).is_ok());
    }

    #[test]
    fn a_broken_large_picture_is_broken_and_not_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        std::fs::write(&path, claiming(6000, 6000)).unwrap();
        assert!(matches!(read_file(&path, &NOT), Err(Unfit::Unusable(_))));
        std::fs::write(&path, claiming(13_000, 600)).unwrap();
        assert!(matches!(read_file(&path, &NOT), Err(Unfit::TooLarge(_))));
    }

    #[test]
    fn a_sideways_photo_is_turned_upright() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        // EXIF 6: rotate 90° clockwise.
        save_photo(&stripes(64, 32), 6, &path);
        let p = read_file(&path, &NOT).unwrap();
        assert_eq!(p.dimensions(), (32, 64));
        // Red grew to the right; turned, it grows downward.
        assert!(p.get_pixel(16, 60).0[0] > p.get_pixel(16, 4).0[0] + 100);
    }

    #[test]
    fn see_through_pictures_lie_on_paper_and_animations_give_their_first_picture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clear.png");
        RgbaImage::from_fn(40, 40, |x, _| image::Rgba([200, 0, 0, if x < 20 { 0 } else { 255 }])).save(&path).unwrap();
        let p = read_file(&path, &NOT).unwrap();
        assert_eq!((p.get_pixel(2, 2).0, p.get_pixel(38, 2).0), (PAPER, [200, 0, 0]));

        let path = dir.path().join("moving.gif");
        let mut gif = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        for c in [[0, 0, 255, 255], [255, 255, 0, 255]] {
            gif.encode_frame(image::Frame::new(RgbaImage::from_pixel(32, 32, image::Rgba(c)))).unwrap();
        }
        drop(gif);
        assert_eq!(read_file(&path, &NOT).unwrap().get_pixel(5, 5).0, [0, 0, 255]);
    }

    #[test]
    fn the_copy_is_the_whole_picture_whatever_the_puzzle() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("a.png");
        stripes(1000, 610).save(&original).unwrap();
        let p = read_file(&original, &NOT).unwrap();
        let copy = dir.path().join("copy.jpg");
        write_copy(&p, &copy).unwrap();
        std::fs::remove_file(&original).unwrap();
        let again = read_file(&copy, &NOT).unwrap();
        assert_eq!(again.dimensions(), (1000, 610));
        // One puzzle after another loses nothing: each crops the whole.
        for count in super::super::board::COUNTS {
            let grid = grid_for(&again, count);
            assert_eq!((grid, crop(again.clone(), grid).dimensions()), (grid_for(&p, count), crop(p.clone(), grid).dimensions()));
        }
    }

    #[test]
    fn only_the_current_puzzles_copy_stays() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let (kept, old, other) = (file("picture-puzzle-000000000000000a.jpg"), file("picture-puzzle-000000000000000b.jpg"), file("notes.jpg"));
        for f in [&kept, &old, &other] {
            std::fs::write(f, "x").unwrap();
        }
        forget_in(dir.path(), Some(10), b"");
        assert!(kept.exists() && !old.exists() && other.exists());
        forget_in(dir.path(), None, b"");
        assert!(!kept.exists() && other.exists());
        forget_in(&file("nowhere"), None, b"");
    }

    /// The game was let go of while its save was still being read, and the
    /// next one has made a puzzle since: that load knows nothing of it.
    #[test]
    fn a_load_that_was_overtaken_leaves_a_new_copy_alone() {
        let (new, old) = (0xC0_9100, 0xC0_9101);
        keep(&RgbImage::new(4, 4), new).unwrap();
        std::fs::write(kept_path(old), "x").unwrap();
        // Only what is named here is this test's to look at.
        forget_in(&folder(), None, b"");
        assert!(kept_path(new).exists() && !kept_path(old).exists());
        std::fs::remove_file(kept_path(new)).unwrap();
    }

    /// A save of a newer version, or a broken one, can be put back: its
    /// picture is there still.
    #[test]
    fn a_save_set_aside_keeps_its_picture() {
        let dir = tempfile::tempdir().unwrap();
        let file = |id: u64| dir.path().join(format!("{KEPT_PREFIX}{id:016x}.jpg"));
        let (aside, now, old) = (u64::MAX - 5, 71, 7);
        for id in [aside, now, old] {
            std::fs::write(file(id), "x").unwrap();
        }
        // Cut off in the middle, and naming a number `old` is a part of.
        let bytes = format!(r#"{{"v":2,"game":{{"grid":[4,3],"seed":1717,"copy": {aside},"gho"#);
        forget_in(dir.path(), Some(now), bytes.as_bytes());
        assert_eq!([aside, now, old].map(|id| file(id).exists()), [true, true, false]);
        forget_in(dir.path(), Some(now), b"\xFF\x00");
        assert!(!file(aside).exists() && file(now).exists(), "the next one set aside takes its place");
    }

    #[test]
    fn any_shape_of_picture_crops_to_square_cells() {
        for (w, h) in [(1600, 900), (900, 1600), (1000, 1000), (1600, 60), (31, 900)] {
            for count in super::super::board::COUNTS {
                let p = stripes(w, h);
                let grid = grid_for(&p, count);
                let c = crop(p, grid);
                let cell = (c.width() as f32 / f32::from(grid.0), c.height() as f32 / f32::from(grid.1));
                assert!((cell.0 - cell.1).abs() <= 1.0, "{w}x{h} {count}: {cell:?}");
            }
        }
    }

    #[test]
    fn a_sheet_holds_every_piece_in_one_bounded_image() {
        let p = crop(stripes(300, 200), (6, 4));
        let s = cut(&p, (6, 4), 1, 40);
        assert_eq!(s.image.size(0).width.0 as u32, s.size.0);
        for piece in 0..24 {
            assert!(s.covers(piece, (0.0, 0.0)), "{piece}: its middle");
            assert!(!s.covers(piece, (0.84, 0.84)) && !s.covers(piece, (5.0, 0.0)), "{piece}: past its corner");
        }
        // The flat pixels of a middle are the picture's own (BGRA).
        let (x, y) = s.corner(8);
        let at = (((y + s.side() / 2) * s.size.0 + x + s.side() / 2) * 4) as usize;
        let got = &s.image.as_bytes(0).unwrap()[at..at + 4];
        // Piece 8: column 2, row 1.
        assert!(got[2].abs_diff(106) < 6 && got[1].abs_diff(95) < 6 && got[0] == 90 && got[3] == 255, "{got:?}");
        for (grid, wanted) in [((20, 15), 400), ((2, 2), 9_999), ((25, 14), 1)] {
            let cell = sheet_cell(grid, wanted);
            assert!(layout(u32::from(grid.0) * u32::from(grid.1), cell).2 <= MAX_SHEET_PX && cell >= CELL_PX.0);
        }
    }

    /// `photo` saved as a JPEG whose EXIF block says `orientation`.
    fn save_photo(photo: &RgbImage, orientation: u8, path: &Path) {
        let mut jpeg = Vec::new();
        photo.write_with_encoder(image::codecs::jpeg::JpegEncoder::new(&mut jpeg)).unwrap();
        let tiff: [u8; 26] = [b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation, 0, 0, 0, 0, 0, 0];
        let mut with = jpeg[..2].to_vec();
        with.extend([0xFF, 0xE1]);
        with.extend((2 + 6 + tiff.len() as u16).to_be_bytes());
        with.extend(b"Exif\0\0");
        with.extend(tiff);
        with.extend(&jpeg[2..]);
        std::fs::write(path, with).unwrap();
    }

    /// `cargo test -p mandara-ui photo_memory -- --ignored --nocapture`
    #[test]
    #[ignore = "prints memory"]
    fn photo_memory() {
        let mib = |key: &str| {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            status.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.split_whitespace().next()?.parse::<f32>().ok()).unwrap() / 1024.0
        };
        let dir = tempfile::tempdir().unwrap();
        // Grain, as a camera's: the file is as large as a real one.
        let grain = |x: u32, y: u32| (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(1_597_334_677)).wrapping_mul(3_266_489_917) >> 28;
        for (name, orientation) in [("upright", 1), ("on its side", 6)] {
            let path = dir.path().join("photo.jpg");
            save_photo(&RgbImage::from_fn(6000, 4000, |x, y| image::Rgb([(x / 24) as u8, (y / 16) as u8, 90].map(|v: u8| v.saturating_add(grain(x, y) as u8)))), orientation, &path);
            let size = std::fs::metadata(&path).unwrap().len();
            let before = mib("VmRSS:");
            std::fs::write("/proc/self/clear_refs", "5").unwrap();
            let t = std::time::Instant::now();
            let picture = read_file(&path, &NOT).unwrap();
            eprintln!("24 MP {name}, {:.1} MiB file: {:?} in {:?}, peak {:+.0} MiB over {before:.0}", size as f32 / 1_048_576.0, picture.dimensions(), t.elapsed(), mib("VmHWM:") - before);
        }
    }

    /// `cargo test --release -p mandara-ui cutting_time -- --ignored --nocapture`
    #[test]
    #[ignore = "prints timings"]
    fn cutting_time() {
        let t = std::time::Instant::now();
        let p = read(&Source::Builtin, &AtomicBool::new(false)).unwrap();
        eprintln!("draw: {:?}", t.elapsed());
        for (count, cell) in [(12, 140), (300, 26), (300, 52)] {
            let grid = grid_for(&p, count);
            let c = crop(p.clone(), grid);
            let t = std::time::Instant::now();
            let s = cut(&c, grid, 1, cell);
            eprintln!("{count} pieces at {cell} px: {:?}, sheet {:?}, {} KiB", t.elapsed(), s.size, s.size.0 * s.size.1 * 4 / 1024);
        }
    }
}
