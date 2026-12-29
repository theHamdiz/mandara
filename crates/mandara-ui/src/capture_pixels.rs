//! One frozen screen buffer shared by the snipping and eyedropper overlays.

use std::sync::Arc;

use gpui::RenderImage;
use mandara_services::screencopy::Capture;

/// Bytes in a tightly packed RGBA/BGRA pixel.
const CHANNELS: usize = 4;

/// Move RGBA into GPUI's BGRA layout without copying the frame.
/// Call off the UI thread; the capture retains only output geometry afterward.
pub(crate) fn freeze(capture: &mut Capture) -> Option<Arc<RenderImage>> {
    if capture.width == 0 || capture.height == 0 { return None; }
    let expected = (capture.width as usize).checked_mul(capture.height as usize)?.checked_mul(CHANNELS)?;
    if capture.rgba.len() != expected { return None; }
    let mut pixels = std::mem::take(&mut capture.rgba);
    for pixel in pixels.as_chunks_mut::<CHANNELS>().0 { pixel.swap(0, 2); }
    let buffer = image::RgbaImage::from_raw(capture.width, capture.height, pixels)?;
    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buffer)])))
}

/// Output pixel origin and size shared by the snipping badge and export.
pub(crate) fn crop_bounds(capture: &Capture, (x, y, w, h): (f32, f32, f32, f32)) -> (u32, u32, u32, u32) {
    let scale = capture.scale();
    let edge = |v: f32, max: u32| ((v * scale).round().max(0.0) as u32).min(max);
    let (x0, y0) = (edge(x, capture.width), edge(y, capture.height));
    let (x1, y1) = (edge(x + w, capture.width).max(x0), edge(y + h, capture.height).max(y0));
    (x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

/// Crop an output-local logical rectangle from frozen BGRA into straight RGBA.
/// Only the selected pixels are copied, including at fractional output scales.
pub(crate) fn crop(capture: &Capture, bgra: &[u8], rect: (f32, f32, f32, f32)) -> image::RgbaImage {
    let (x0, y0, width, height) = crop_bounds(capture, rect);
    let mut result = image::RgbaImage::new(width, height);
    if x0 >= capture.width || y0 >= capture.height { return result; }
    let stride = capture.width as usize * CHANNELS;
    let row = width as usize * CHANNELS;
    for (dy, target) in result.chunks_exact_mut(row).enumerate() {
        let offset = (y0 as usize + dy) * stride + x0 as usize * CHANNELS;
        if let Some(source) = bgra.get(offset..offset + row) {
            for (target, source) in target.as_chunks_mut::<CHANNELS>().0.iter_mut().zip(source.as_chunks::<CHANNELS>().0) {
                *target = [source[2], source[1], source[0], source[3]];
            }
        }
    }
    result
}

/// Whether `other` has the size of `bgra`, the frozen pixels of `capture`.
pub(crate) fn comparable(capture: &Capture, bgra: &[u8], other: &Capture) -> bool {
    (capture.width, capture.height) == (other.width, other.height) && other.rgba.len() == bgra.len()
}

/// The part of a frozen screen that another frame of the same moment draws
/// differently: the pointer, when only one of the two has it. A video that
/// moved on in between is in it as well, and all of it: the patch over the
/// frozen screen is always the whole other frame, never a mix of the two.
#[derive(Clone)]
pub(crate) struct Patch {
    /// Its place in the frame, in physical pixels.
    x: u32,
    y: u32,
    image: Arc<RenderImage>,
}

impl Patch {
    /// What `other` draws differently from `bgra`, the frozen pixels of
    /// `capture`; `None` when nothing is or the two can't be compared. Call
    /// off the UI thread. Only that part is kept, not the whole frame.
    pub(crate) fn between(capture: &Capture, bgra: &[u8], other: &Capture) -> Option<Self> {
        if !comparable(capture, bgra, other) {
            return None;
        }
        let stride = capture.width as usize * CHANNELS;
        let same = |a: &[u8; CHANNELS], b: &[u8; CHANNELS]| *a == [b[2], b[1], b[0], b[3]];
        let pixels = |row: usize| {
            let range = row * stride..(row + 1) * stride;
            bgra[range.clone()].as_chunks::<CHANNELS>().0.iter().zip(other.rgba[range].as_chunks::<CHANNELS>().0)
        };
        let differs = |row: &usize| pixels(*row).any(|(a, b)| !same(a, b));
        let height = capture.height as usize;
        let top = (0..height).find(differs)?;
        let bottom = (top..height).rev().find(differs)?;
        let last = capture.width as usize - 1;
        let (mut left, mut right) = (last, 0);
        for row in top..=bottom {
            left = left.min(pixels(row).take(left).position(|(a, b)| !same(a, b)).unwrap_or(left));
            right = pixels(row).rev().take(last - right).position(|(a, b)| !same(a, b)).map_or(right, |from_end| last - from_end);
        }
        let mut image = image::RgbaImage::new((right + 1 - left) as u32, (bottom + 1 - top) as u32);
        let row = (right + 1 - left) * CHANNELS;
        for (dy, target) in image.chunks_exact_mut(row).enumerate() {
            let from = (top + dy) * stride + left * CHANNELS;
            target.copy_from_slice(&other.rgba[from..from + row]);
            for pixel in target.as_chunks_mut::<CHANNELS>().0 { pixel.swap(0, 2); }
        }
        Some(Self { x: left as u32, y: top as u32, image: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(image)])) })
    }

    /// The patch to draw over the frozen screen, and where, in the output's
    /// logical coordinates.
    pub(crate) fn placed(&self, scale: f32) -> (Arc<RenderImage>, [f32; 4]) {
        let size = self.image.size(0);
        let rect = [self.x as f32, self.y as f32, i32::from(size.width) as f32, i32::from(size.height) as f32];
        (self.image.clone(), rect.map(|v| v / scale))
    }

    /// Lays the patch over `crop`, whose first pixel is `origin` in the frame.
    pub(crate) fn lay_over(&self, crop: &mut image::RgbaImage, origin: (u32, u32)) {
        let Some(bytes) = self.image.as_bytes(0) else { return };
        let width = i32::from(self.image.size(0).width) as usize;
        for (dy, line) in bytes.chunks_exact(width * CHANNELS).enumerate() {
            let Some(y) = (self.y + dy as u32).checked_sub(origin.1).filter(|y| *y < crop.height()) else { continue };
            for (dx, pixel) in line.as_chunks::<CHANNELS>().0.iter().enumerate() {
                if let Some(x) = (self.x + dx as u32).checked_sub(origin.0).filter(|x| *x < crop.width()) {
                    crop.put_pixel(x, y, image::Rgba([pixel[2], pixel[1], pixel[0], pixel[3]]));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freeze_reuses_the_frame_and_crop_preserves_colour_scale_and_origin() {
        let mut capture = Capture { output: "left".into(), logical: (-100, 0, 100, 50), width: 150, height: 75,
            rgba: (0..150 * 75).flat_map(|i| [(i % 150) as u8, (i / 150) as u8, 20, 128]).collect() };
        let pointer = capture.rgba.as_ptr();
        let reference = capture.crop_logical(10.0, 10.0, 20.0, 10.0);
        let frozen = freeze(&mut capture).unwrap();
        assert!(capture.rgba.is_empty());
        assert_eq!(frozen.as_bytes(0).unwrap().as_ptr(), pointer);
        assert_eq!(frozen.as_bytes(0).unwrap().len(), 150 * 75 * CHANNELS);
        let selected = crop(&capture, frozen.as_bytes(0).unwrap(), (10.0, 10.0, 20.0, 10.0));
        assert_eq!(selected.dimensions(), (30, 15));
        assert_eq!(selected, reference);
        assert_eq!(crop(&capture, frozen.as_bytes(0).unwrap(), (-10.0, -10.0, 20.0, 20.0)).dimensions(), (15, 15));
        assert_eq!(crop(&capture, frozen.as_bytes(0).unwrap(), (100.0, 50.0, 20.0, 20.0)).get_pixel(0, 0).0, [0; CHANNELS]);
    }

    /// The pointer's part is found, kept alone and laid over a crop.
    #[test]
    fn a_patch_holds_only_what_differs_and_lands_in_place() {
        let frame = |changed: &[(usize, usize)]| {
            let mut rgba: Vec<u8> = (0..40 * 30).flat_map(|i| [(i % 40) as u8, (i / 40) as u8, 20, 255]).collect();
            for (x, y) in changed { rgba[(y * 40 + x) * CHANNELS..][..CHANNELS].copy_from_slice(&[200, 100, 50, 255]); }
            Capture { output: "left".into(), logical: (0, 0, 20, 15), width: 40, height: 30, rgba }
        };
        let mut plain = frame(&[]);
        let frozen = freeze(&mut plain).unwrap();
        let bgra = frozen.as_bytes(0).unwrap();
        assert!(Patch::between(&plain, bgra, &frame(&[])).is_none(), "nothing differs");
        for changed in [&[(12, 6), (10, 9), (15, 8)][..], &[(0, 0)], &[(39, 29)], &[(0, 29), (39, 0)], &[(20, 3)]] {
            let with = frame(changed);
            let patch = Patch::between(&plain, bgra, &with).unwrap();
            let span = |pick: fn(&(usize, usize)) -> usize| (changed.iter().map(pick).min().unwrap() as f32, changed.iter().map(pick).max().unwrap() as f32);
            let ((left, right), (top, bottom)) = (span(|c| c.0), span(|c| c.1));
            assert_eq!(patch.placed(2.0).1, [left / 2.0, top / 2.0, (right - left + 1.0) / 2.0, (bottom - top + 1.0) / 2.0], "{changed:?}");
            // Over the whole screen it is the other frame, pixel for pixel.
            let mut whole = crop(&plain, bgra, (0.0, 0.0, 20.0, 15.0));
            patch.lay_over(&mut whole, (0, 0));
            assert_eq!(whole.as_raw(), &with.rgba, "{changed:?}");
            for rect in [(0.0, 0.0, 20.0, 15.0), (5.5, 3.5, 4.0, 3.0), (0.0, 0.0, 6.0, 4.0)] {
                let mut selected = crop(&plain, bgra, rect);
                let (x, y, ..) = crop_bounds(&plain, rect);
                patch.lay_over(&mut selected, (x, y));
                assert_eq!(selected, with.crop_logical(rect.0, rect.1, rect.2, rect.3), "{changed:?} {rect:?}");
            }
        }
        let mut other = frame(&[(1, 1)]);
        other.width = 30;
        assert!(Patch::between(&plain, bgra, &other).is_none(), "another size");
        assert!(!comparable(&plain, bgra, &other), "so the button isn't offered");
        assert!(comparable(&plain, bgra, &frame(&[])), "a hidden pointer changes nothing, and the button stays");
    }

    /// Reject malformed frame lengths without taking ownership of the caller's pixels.
    #[test]
    fn freeze_rejects_incomplete_or_oversized_frames_without_consuming_them() {
        for bytes in [3, 5] {
            let mut capture = Capture { output: String::new(), logical: (0, 0, 1, 1), width: 1, height: 1, rgba: vec![0; bytes] };
            assert!(freeze(&mut capture).is_none());
            assert_eq!(capture.rgba.len(), bytes);
        }
    }
}
