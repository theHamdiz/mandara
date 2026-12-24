//! From a picture to pieces, off the UI thread.
//!
//! A chosen picture is decoded once within the shell's decode limits,
//! turned the way up its camera says, laid on paper if it is see-through,
//! cropped to the grid and kept as a small private copy, so the puzzle goes
//! on when the original is moved or deleted. All pieces are then cut into
//! one sheet: one bitmap and one texture, whatever their number.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::RenderImage;
use image::{DynamicImage, RgbImage, RgbaImage};
use tiny_skia::{FillRule, Mask, Transform};

use super::board::grid;
use super::shape::{Cut, REACH};
use crate::plugins::render_image::PreparedImage;

/// Longest side of the private copy.
pub const KEEP_PX: u32 = 1600;
const KEEP_QUALITY: u8 = 90;
/// What shows through a see-through picture.
const PAPER: [u8; 3] = [0xF3, 0xF0, 0xEA];
/// Smallest picture worth cutting.
const MIN_PX: u32 = 16;
/// Device px of a cell: enough to see, and a sheet a texture can hold.
const CELL_PX: (u32, u32) = (8, 400);
const MAX_SHEET_PX: u32 = 4096;
/// The rounded look of a piece's edge: its width as a share of a cell, and
/// how much the light side gains and the dark side loses.
const BEVEL_FRAC: f32 = 0.028;
const BEVEL: (f32, f32) = (0.34, 0.42);

/// The picture that ships with the game.
const BUILTIN: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/games/picture-puzzle/default.svg"));

/// Where a new puzzle's picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf),
    Builtin,
    /// The puzzle's own copy again.
    Kept(PathBuf),
}

/// The private copy of puzzle `seed`'s picture.
pub fn kept_path(seed: u64) -> PathBuf {
    mandara_config::paths::data_dir().join("games").join(format!("{KEPT_PREFIX}{seed:016x}.jpg"))
}

const KEPT_PREFIX: &str = "picture-puzzle-";

/// Removes the copies of earlier puzzles, all but `keep` (blocking).
pub fn forget_others(keep: &[PathBuf]) {
    let Ok(dir) = std::fs::read_dir(mandara_config::paths::data_dir().join("games")) else { return };
    for file in dir.flatten() {
        let path = file.path();
        let ours = file.file_name().to_str().is_some_and(|n| n.starts_with(KEPT_PREFIX) && n.ends_with(".jpg"));
        if ours && !keep.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A picture without transparency.
fn on_paper(picture: DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let rgba = picture.into_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (to, from) in out.as_chunks_mut::<3>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
        let a = u32::from(from[3]);
        for i in 0..to.len() {
            to[i] = ((u32::from(from[i]) * a + u32::from(PAPER[i]) * (255 - a) + 127) / 255) as u8;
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
    RgbaImage::from_raw(w, h, drawn.take()).map(|p| on_paper(p.into())).ok_or_else(|| "bad picture buffer".to_string())
}

/// Reads a picture, upright and without transparency, at most [`KEEP_PX`]
/// long (blocking).
pub fn read(source: &Source) -> Result<RgbImage, String> {
    let picture = match source {
        Source::Builtin => return draw_builtin(KEEP_PX),
        Source::File(path) | Source::Kept(path) => crate::wallpaper::open_upright(path)?,
    };
    let (w, h) = (picture.width(), picture.height());
    if w.min(h) < MIN_PX {
        return Err(format!("{w} × {h} is too small for a puzzle"));
    }
    let k = (KEEP_PX as f32 / w.max(h) as f32).min(1.0);
    if k == 1.0 {
        return Ok(on_paper(picture));
    }
    let side = |v: u32| ((v as f32 * k).round() as u32).max(1);
    let small = picture.resize_exact(side(w), side(h), image::imageops::FilterType::Triangle);
    // The full-size pixels go before anything else is made.
    drop(picture);
    Ok(on_paper(small))
}

/// The grid for about `count` pieces of a picture this size.
pub fn grid_for(picture: &RgbImage, count: u16) -> (u8, u8) {
    grid(count, picture.width() as f32 / picture.height() as f32)
}

/// Cuts the picture's middle to the grid's shape.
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
pub fn keep(picture: &RgbImage, path: &Path) -> Result<(), String> {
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
    let (pw, ph) = (cols * cell, rows * cell);
    let scaled;
    let picture = if picture.dimensions() == (pw, ph) {
        picture
    } else {
        scaled = image::imageops::resize(picture, pw, ph, image::imageops::FilterType::Triangle);
        &scaled
    };
    let outlines = Cut::new(grid.0, grid.1, seed);
    let bevel = ((cell as f32 * BEVEL_FRAC).round() as usize).max(1);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 90]))
    }

    fn read_file(path: &Path) -> Result<RgbImage, String> {
        read(&Source::File(path.to_path_buf()))
    }

    #[test]
    fn the_builtin_picture_draws_opaque_and_detailed() {
        let p = read(&Source::Builtin).unwrap();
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
        assert_eq!(read_file(&big).unwrap().dimensions(), (1600, 400));
        let tiny = dir.path().join("tiny.png");
        stripes(20, 8).save(&tiny).unwrap();
        assert!(read_file(&tiny).unwrap_err().contains("too small"));
        let text = dir.path().join("notes.png");
        std::fs::write(&text, "not a picture").unwrap();
        assert!(read_file(&text).is_err());
        assert!(read_file(&dir.path().join("gone.png")).is_err());
    }

    /// A small file can claim any size: it is refused before its pixels
    /// are allocated.
    #[test]
    fn a_picture_past_the_decode_limits_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claims.png");
        let (w, h) = (11_000u32, 11_000u32);
        let mut png = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png, w, h);
            e.set_color(png::ColorType::Rgb);
            // Its pixels start (or it isn't a PNG at all), and never come.
            e.write_header().unwrap().write_chunk(png::chunk::IDAT, &[0x78, 0x9c]).unwrap();
        }
        std::fs::write(&path, png).unwrap();
        let e = read_file(&path).unwrap_err();
        assert!(e.contains("more than") || e.contains("limit"), "{e}");
    }

    #[test]
    fn a_sideways_photo_is_turned_upright() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let mut jpeg = Vec::new();
        stripes(64, 32).write_with_encoder(image::codecs::jpeg::JpegEncoder::new(&mut jpeg)).unwrap();
        // An EXIF block saying "rotate 90° clockwise" (orientation 6).
        let tiff: &[u8] = &[b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0];
        let mut with = jpeg[..2].to_vec();
        with.extend([0xFF, 0xE1]);
        with.extend((2 + 6 + tiff.len() as u16).to_be_bytes());
        with.extend(b"Exif\0\0");
        with.extend(tiff);
        with.extend(&jpeg[2..]);
        std::fs::write(&path, with).unwrap();
        let p = read_file(&path).unwrap();
        assert_eq!(p.dimensions(), (32, 64));
        // Red grew to the right; turned, it grows downward.
        assert!(p.get_pixel(16, 60).0[0] > p.get_pixel(16, 4).0[0] + 100);
    }

    #[test]
    fn see_through_pictures_lie_on_paper_and_animations_give_their_first_picture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clear.png");
        RgbaImage::from_fn(40, 40, |x, _| image::Rgba([200, 0, 0, if x < 20 { 0 } else { 255 }])).save(&path).unwrap();
        let p = read_file(&path).unwrap();
        assert_eq!((p.get_pixel(2, 2).0, p.get_pixel(38, 2).0), (PAPER, [200, 0, 0]));

        let path = dir.path().join("moving.gif");
        let mut gif = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        for c in [[0, 0, 255, 255], [255, 255, 0, 255]] {
            gif.encode_frame(image::Frame::new(RgbaImage::from_pixel(32, 32, image::Rgba(c)))).unwrap();
        }
        drop(gif);
        assert_eq!(read_file(&path).unwrap().get_pixel(5, 5).0, [0, 0, 255]);
    }

    #[test]
    fn the_copy_outlives_the_original_and_older_copies_go() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("a.png");
        stripes(900, 600).save(&original).unwrap();
        let p = read_file(&original).unwrap();
        let grid = grid_for(&p, 24);
        let p = crop(p, grid);
        let copy = dir.path().join("copy.jpg");
        keep(&p, &copy).unwrap();
        std::fs::remove_file(&original).unwrap();
        let again = read(&Source::Kept(copy)).unwrap();
        assert_eq!(again.dimensions(), p.dimensions());
        assert_eq!(crop(again, grid).dimensions(), p.dimensions(), "cropped once");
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

    /// `cargo test --release -p mandara-ui cutting_time -- --ignored --nocapture`
    #[test]
    #[ignore = "prints timings"]
    fn cutting_time() {
        let t = std::time::Instant::now();
        let p = read(&Source::Builtin).unwrap();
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
