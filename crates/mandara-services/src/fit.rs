//! Fitting pictures of any shape into a box.

use image::DynamicImage;
use image::imageops::FilterType;

/// How many times the box a picture may be on its way into it.
const ROOM: u64 = 8;

/// `picture` covering a box of `w` × `h` pixels, its middle part. Like
/// `resize_to_fill`, which first scales the whole picture until it covers the
/// box: a line of 2048 × 1 pixels became gigabytes on its way into a square.
pub fn fill(picture: &DynamicImage, w: u32, h: u32, filter: FilterType) -> DynamicImage {
    let (w, h) = (w.max(1), h.max(1));
    let (pw, ph) = (u64::from(picture.width().max(1)), u64::from(picture.height().max(1)));
    // Its size once the shorter side fits.
    let whole = if pw * u64::from(h) > ph * u64::from(w) { (pw * u64::from(h)).div_ceil(ph) * u64::from(h) } else { (ph * u64::from(w)).div_ceil(pw) * u64::from(w) };
    if whole <= ROOM * u64::from(w) * u64::from(h) {
        return picture.resize_to_fill(w, h, filter);
    }
    middle(picture, w, h).resize_exact(w, h, filter)
}

/// The largest middle part of `picture` shaped like a box of `w` × `h`.
pub fn middle(picture: &DynamicImage, w: u32, h: u32) -> DynamicImage {
    let (pw, ph) = (picture.width(), picture.height());
    let part = |of: u32, by: u32, to: u32, most: u32| (u64::from(of) * u64::from(by) / u64::from(to.max(1))).clamp(1, u64::from(most.max(1))) as u32;
    let (cw, ch) = (part(ph, w, h, pw), part(pw, h, w, ph));
    picture.crop_imm((pw - cw.min(pw)) / 2, (ph - ch.min(ph)) / 2, cw, ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_fills_a_box_without_growing_first() {
        for (w, h) in [(12_000, 1), (1, 12_000), (2048, 1)] {
            let line = DynamicImage::new_luma8(w, h);
            let part = middle(&line, 2048, 2048);
            assert_eq!((part.width(), part.height()), (1, 1));
            let filled = fill(&line, 512, 256, FilterType::Triangle);
            assert_eq!((filled.width(), filled.height()), (512, 256));
        }
    }

    #[test]
    fn the_middle_is_kept() {
        let mut picture = image::RgbaImage::new(400, 10);
        for x in 195..205 {
            (0..10).for_each(|y| picture.put_pixel(x, y, image::Rgba([255, 0, 0, 255])));
        }
        let picture = DynamicImage::ImageRgba8(picture);
        assert_eq!(fill(&picture, 20, 20, FilterType::Triangle).into_rgba8().get_pixel(10, 10).0, [255, 0, 0, 255]);
        assert_eq!((middle(&picture, 100, 50).width(), middle(&picture, 100, 50).height()), (20, 10));
    }
}
