//! Triangle-filter resizing one output row at a time.
//!
//! `image`'s `resize` (and `DynamicImage::resize_exact`) filters the whole
//! picture vertically into an `f32` RGBA copy of `source width × new
//! height` pixels (16 bytes each) before filtering it horizontally. Bringing
//! a 1920 × 1080 wallpaper to a 4K output allocated 63 MiB for that copy,
//! a 2880 × 1620 one 95 MiB, on top of the source, a cropped copy of it and
//! the result, every time a wallpaper smaller than the output loaded (and
//! 53 MiB more for a 1600 × 900 depth mask brought to the same size).
//!
//! [`triangle`] and [`triangle_gray`] do the same arithmetic in the same
//! order (so the pixels are identical) with one filtered row of `f32`s alive
//! at a time, and read the cropped region in place. They are also faster:
//! 1920 × 1080 → 3840 × 2160 takes 53 instead of 96 ms.

use image::{DynamicImage, GrayImage, ImageBuffer, Pixel};

/// The triangle (bilinear) kernel, as `image` defines it.
fn kernel(x: f32) -> f32 {
    if x.abs() < 1.0 { 1.0 - x.abs() } else { 0.0 }
}

/// Source taps of one output sample: the first source index and the
/// normalized weights from there on.
struct Taps {
    first: usize,
    weights: Vec<f32>,
}

/// The taps of every output sample when `len` source samples become `out`,
/// computed exactly like `image`'s `vertical_sample` / `horizontal_sample`
/// (triangle filter, support 1).
fn taps(len: u32, out: u32) -> Vec<Taps> {
    let ratio = len as f32 / out as f32;
    let sratio = if ratio < 1.0 { 1.0 } else { ratio };
    let support = sratio;
    (0..out)
        .map(|o| {
            let input = (o as f32 + 0.5) * ratio;
            let left = ((input - support).floor() as i64).clamp(0, i64::from(len) - 1);
            let right = ((input + support).ceil() as i64).clamp(left + 1, i64::from(len));
            let centre = input - 0.5;
            let mut weights: Vec<f32> = (left..right).map(|i| kernel((i as f32 - centre) / sratio)).collect();
            let sum: f32 = weights.iter().sum();
            for w in &mut weights {
                *w /= sum;
            }
            Taps { first: left as usize, weights }
        })
        .collect()
}

/// The `(x, y, width, height)` region of `img` resized to `w × h` with the
/// triangle filter: the pixels of
/// `img.crop_imm(x, y, width, height).resize_exact(w, h, FilterType::Triangle)`
/// without the cropped copy or the full-size float buffer. 8-bit RGB, RGBA
/// and gray are filtered in place; other layouts take `image`'s path.
pub fn triangle(img: &DynamicImage, (x, y, cw, ch): (u32, u32, u32, u32), w: u32, h: u32) -> DynamicImage {
    let region_ok = cw > 0 && ch > 0 && x.saturating_add(cw) <= img.width() && y.saturating_add(ch) <= img.height() && w > 0 && h > 0;
    match img {
        DynamicImage::ImageRgb8(b) if region_ok => DynamicImage::ImageRgb8(resize_px::<3, image::Rgb<u8>>(b.as_raw(), b.width(), (x, y, cw, ch), w, h)),
        DynamicImage::ImageRgba8(b) if region_ok => DynamicImage::ImageRgba8(resize_px::<4, image::Rgba<u8>>(b.as_raw(), b.width(), (x, y, cw, ch), w, h)),
        DynamicImage::ImageLuma8(b) if region_ok => DynamicImage::ImageLuma8(resize_px::<1, image::Luma<u8>>(b.as_raw(), b.width(), (x, y, cw, ch), w, h)),
        // The whole picture needs no cropped copy first.
        other if (x, y, cw, ch) == (0, 0, other.width(), other.height()) => other.resize_exact(w, h, image::imageops::FilterType::Triangle),
        other => other.crop_imm(x, y, cw, ch).resize_exact(w, h, image::imageops::FilterType::Triangle),
    }
}

/// A whole gray image (a depth mask) resized to `w × h`: the pixels of
/// `imageops::resize(img, w, h, FilterType::Triangle)` (see [`triangle`]).
pub fn triangle_gray(img: &GrayImage, w: u32, h: u32) -> GrayImage {
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 || w == 0 || h == 0 {
        return image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle);
    }
    resize_px::<1, image::Luma<u8>>(img.as_raw(), iw, (0, 0, iw, ih), w, h)
}

/// [`triangle`] for `N`-channel 8-bit pixels in `src` (`stride` pixels per
/// row).
fn resize_px<const N: usize, P: Pixel<Subpixel = u8>>(src: &[u8], stride: u32, (x0, y0, cw, ch): (u32, u32, u32, u32), w: u32, h: u32) -> ImageBuffer<P, Vec<u8>> {
    let (stride, line) = (stride as usize * N, cw as usize * N);
    let mut y = y0 as usize;
    let mut out = Vec::with_capacity(w as usize * h as usize * N);
    let filled = triangle_rows::<N, std::convert::Infallible>(
        (cw, ch),
        (w, h),
        |row| {
            row.copy_from_slice(&src[y * stride + x0 as usize * N..][..line]);
            y += 1;
            Ok(())
        },
        |_, row| out.extend_from_slice(row),
    );
    match filled {
        Ok(()) => ImageBuffer::from_raw(w, h, out).unwrap_or_else(|| ImageBuffer::new(w, h)),
        Err(never) => match never {},
    }
}

/// The triangle filter over a picture that arrives a row at a time: `next`
/// fills the next source row (`cw × N` bytes, `ch` of them at most) and
/// `emit` takes each finished row (`w × N` bytes) with its number. Only the
/// source rows one output row needs are held. The pixels are those of
/// [`triangle`].
pub fn triangle_rows<const N: usize, E>((cw, ch): (u32, u32), (w, h): (u32, u32), mut next: impl FnMut(&mut [u8]) -> Result<(), E>, mut emit: impl FnMut(u32, &[u8])) -> Result<(), E> {
    let line = cw as usize * N;
    if (w, h) == (cw, ch) {
        // Same size: the row itself, as `image` copies it.
        let mut row = vec![0u8; line];
        for y in 0..h {
            next(&mut row)?;
            emit(y, &row);
        }
        return Ok(());
    }
    let rows = taps(ch, h);
    let cols = taps(cw, w);
    // The last `held` source rows; source row `y` sits at `y % held`.
    let held = rows.iter().map(|t| t.weights.len()).max().unwrap_or(1).max(1);
    let mut window = vec![0u8; held * line];
    let mut read = 0;
    // One vertically filtered row, then one finished row.
    let mut row = vec![0f32; line];
    let mut done = vec![0u8; w as usize * N];
    for (oy, t) in rows.iter().enumerate() {
        while read < t.first + t.weights.len() {
            next(&mut window[read % held * line..][..line])?;
            read += 1;
        }
        row.fill(0.0);
        for (i, w) in t.weights.iter().enumerate() {
            let src = &window[(t.first + i) % held * line..][..line];
            for (acc, s) in row.iter_mut().zip(src) {
                *acc += f32::from(*s) * w;
            }
        }
        for (px, t) in done.as_chunks_mut::<N>().0.iter_mut().zip(&cols) {
            let mut sum = [0f32; N];
            for (s, w) in row[t.first * N..].as_chunks::<N>().0.iter().zip(&t.weights) {
                for c in 0..N {
                    sum[c] += s[c] * w;
                }
            }
            for c in 0..N {
                px[c] = sum[c].clamp(0.0, f32::from(u8::MAX)).round() as u8;
            }
        }
        emit(oy as u32, &done);
    }
    Ok(())
}

/// Whether [`box_rows`] can shrink `cw × ch` to `w × h`: every output pixel
/// must cover at least one whole source pixel.
pub fn box_fits((cw, ch): (u32, u32), (w, h): (u32, u32)) -> bool {
    w > 0 && h > 0 && cw >= w && ch >= h
}

/// The box average of `image::imageops::thumbnail` over a picture that
/// arrives a row at a time (see [`triangle_rows`] for `next` and `emit`):
/// the same pixels with one row of sums held. Only where [`box_fits`].
pub fn box_rows<const N: usize, E>((cw, ch): (u32, u32), (w, h): (u32, u32), mut next: impl FnMut(&mut [u8]) -> Result<(), E>, mut emit: impl FnMut(u32, &[u8])) -> Result<(), E> {
    // The source samples `[from, to)` of output sample `o`, as `thumbnail`
    // computes them.
    let span = |o: u32, len: u32, ratio: f32| {
        let start = o as f32 * ratio;
        let from = (start.ceil() as u32).min(len - 1);
        (from, ((start + ratio).ceil() as u32).clamp(from, len))
    };
    let (rx, ry) = (cw as f32 / w as f32, ch as f32 / h as f32);
    let cols: Vec<(u32, u32)> = (0..w).map(|x| span(x, cw, rx)).collect();
    let mut src = vec![0u8; cw as usize * N];
    let mut sums = vec![[0u32; N]; w as usize];
    let mut done = vec![0u8; w as usize * N];
    // Source rows read so far; `src` holds the last one.
    let mut read = 0;
    for oy in 0..h {
        let (top, bottom) = span(oy, ch, ry);
        sums.fill([0; N]);
        for y in top..bottom {
            while read <= y {
                next(&mut src)?;
                read += 1;
            }
            let px = src.as_chunks::<N>().0;
            for (sum, &(from, to)) in sums.iter_mut().zip(&cols) {
                for p in &px[from as usize..to as usize] {
                    for c in 0..N {
                        sum[c] += u32::from(p[c]);
                    }
                }
            }
        }
        for ((px, sum), &(from, to)) in done.as_chunks_mut::<N>().0.iter_mut().zip(&sums).zip(&cols) {
            let n = ((to - from) * (bottom - top)).max(1);
            for c in 0..N {
                px[c] = ((sum[c] + n / 2) / n).min(u32::from(u8::MAX)) as u8;
            }
        }
        emit(oy, &done);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::FilterType;

    /// Deterministic noise with smooth areas and hard edges.
    fn picture(w: u32, h: u32, alpha: bool, seed: u32) -> DynamicImage {
        let mut s = seed.wrapping_mul(2_654_435_761).max(1);
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let mut px = |x: u32, y: u32| -> [u8; 4] {
            let n = next();
            let band = if (x / 7 + y / 5).is_multiple_of(3) { 255 } else { 0 };
            [(x * 255 / w.max(1)) as u8, band, n as u8, if alpha { (n >> 8) as u8 } else { u8::MAX }]
        };
        if alpha {
            DynamicImage::ImageRgba8(image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(px(x, y))))
        } else {
            DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
                let [r, g, b, _] = px(x, y);
                image::Rgb([r, g, b])
            }))
        }
    }

    fn reference(img: &DynamicImage, region: (u32, u32, u32, u32), w: u32, h: u32) -> DynamicImage {
        img.crop_imm(region.0, region.1, region.2, region.3).resize_exact(w, h, FilterType::Triangle)
    }

    #[test]
    fn matches_image_resize_exactly() {
        // Upscales (a wallpaper smaller than the output), mild shrinks,
        // mixed axes, crops, one-pixel edges and same-size copies.
        let cases: [((u32, u32), (u32, u32, u32, u32), (u32, u32)); 9] = [
            ((192, 108), (0, 0, 192, 108), (384, 216)),
            ((288, 162), (0, 0, 288, 162), (384, 216)),
            ((300, 200), (10, 20, 240, 135), (384, 216)),
            ((200, 125), (0, 0, 200, 125), (160, 100)),
            ((97, 61), (3, 0, 90, 61), (71, 140)),
            ((1, 1), (0, 0, 1, 1), (5, 3)),
            ((64, 1), (0, 0, 64, 1), (100, 4)),
            ((50, 40), (0, 0, 50, 40), (50, 40)),
            ((33, 47), (5, 6, 20, 30), (19, 31)),
        ];
        for (seed, &((sw, sh), region, (w, h))) in cases.iter().enumerate() {
            let gray = picture(sw, sh, false, seed as u32 + 100).into_luma8();
            if (region.0, region.1, region.2, region.3) == (0, 0, sw, sh) {
                let theirs = image::imageops::resize(&gray, w, h, FilterType::Triangle);
                assert!(triangle_gray(&gray, w, h) == theirs, "gray {sw}x{sh} -> {w}x{h}: pixels differ");
            }
            let gray = DynamicImage::ImageLuma8(gray);
            assert!(triangle(&gray, region, w, h).as_bytes() == reference(&gray, region, w, h).as_bytes(), "gray {sw}x{sh} {region:?} -> {w}x{h}: pixels differ");
            for alpha in [false, true] {
                let img = picture(sw, sh, alpha, seed as u32 + 1);
                let ours = triangle(&img, region, w, h);
                let theirs = reference(&img, region, w, h);
                assert_eq!(ours.color(), theirs.color(), "{sw}x{sh} {region:?} -> {w}x{h}");
                assert!(ours.as_bytes() == theirs.as_bytes(), "{sw}x{sh} {region:?} -> {w}x{h} alpha {alpha}: pixels differ");
            }
        }
    }

    #[test]
    fn the_box_average_matches_images_thumbnail_exactly() {
        for (seed, ((sw, sh), (w, h))) in [((384, 216), (192, 108)), ((397, 211), (160, 100)), ((97, 61), (71, 40)), ((50, 40), (50, 40)), ((301, 7), (4, 5)), ((640, 480), (1, 1))].into_iter().enumerate() {
            assert!(box_fits((sw, sh), (w, h)));
            for alpha in [false, true] {
                let img = picture(sw, sh, alpha, seed as u32 + 30);
                let mut ours = Vec::new();
                let mut y = 0;
                let n = usize::from(img.color().channel_count());
                let line = sw as usize * n;
                let bytes = img.as_bytes();
                let next = |row: &mut [u8]| {
                    row.copy_from_slice(&bytes[y * line..][..line]);
                    y += 1;
                    Ok::<(), ()>(())
                };
                let emit = |_, row: &[u8]| ours.extend_from_slice(row);
                if alpha { box_rows::<4, ()>((sw, sh), (w, h), next, emit) } else { box_rows::<3, ()>((sw, sh), (w, h), next, emit) }.unwrap();
                let theirs = match &img {
                    DynamicImage::ImageRgba8(b) => image::imageops::thumbnail(b, w, h).into_raw(),
                    other => image::imageops::thumbnail(&other.to_rgb8(), w, h).into_raw(),
                };
                assert!(ours == theirs, "{sw}x{sh} -> {w}x{h} alpha {alpha}: pixels differ");
            }
        }
        assert!(!box_fits((50, 40), (51, 40)));
    }

    #[test]
    fn other_layouts_and_bad_regions_take_images_path() {
        let gray16 = DynamicImage::ImageLuma16(image::ImageBuffer::from_fn(40, 30, |x, y| image::Luma([(x * 900 + y * 7) as u16])));
        assert_eq!(triangle(&gray16, (0, 0, 40, 30), 80, 60).as_bytes(), reference(&gray16, (0, 0, 40, 30), 80, 60).as_bytes());
        // A part of it still goes through the crop.
        assert_eq!(triangle(&gray16, (4, 2, 30, 20), 45, 30).as_bytes(), reference(&gray16, (4, 2, 30, 20), 45, 30).as_bytes());
        let rgb = picture(40, 30, false, 9);
        // A region reaching past the picture is clamped by `crop_imm`.
        assert_eq!(triangle(&rgb, (30, 20, 40, 30), 16, 12).as_bytes(), reference(&rgb, (30, 20, 40, 30), 16, 12).as_bytes());
    }
}
