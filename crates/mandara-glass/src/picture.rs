//! The picture behind a pane: the wallpaper, where the desktop has it.

use std::sync::Arc;

use gpui::{Bounds, GlassBand, PANE_LEVELS, PaneBackdrop, Pixels, RenderImage, pane_image_size, pane_level, point, px, size};
use mandara_config::desktop::WallpaperFill;

use crate::Tint;

/// Where the desktop puts a wallpaper on an output: the whole picture, in
/// output-local logical px. It reaches past the output where it is cropped.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Placement {
    /// A wallpaper of `picture` px on an output of `output` logical px drawn
    /// at `scale`. `None` for a repeated one, which is no single picture.
    pub fn new(fill: WallpaperFill, picture: (u32, u32), output: (f32, f32), scale: f32) -> Option<Self> {
        let (iw, ih) = (picture.0.max(1) as f32, picture.1.max(1) as f32);
        let by = match fill {
            WallpaperFill::Stretch => return Some(Self { x: 0.0, y: 0.0, w: output.0, h: output.1 }),
            WallpaperFill::Tile => return None,
            WallpaperFill::Cover => (output.0 / iw).max(output.1 / ih),
            WallpaperFill::Contain => (output.0 / iw).min(output.1 / ih),
            // One picture pixel on each of the output's.
            WallpaperFill::Center => 1.0 / scale.max(f32::EPSILON),
        };
        let (w, h) = (iw * by, ih * by);
        Some(Self { x: (output.0 - w) / 2.0, y: (output.1 - h) / 2.0, w, h })
    }

    /// The same place seen from a surface whose corner is at `origin` on the
    /// output.
    pub fn from_surface(self, origin: (f32, f32)) -> Self {
        Self { x: self.x - origin.0, y: self.y - origin.1, ..self }
    }

    fn bounds(self) -> Bounds<Pixels> {
        Bounds { origin: point(px(self.x), px(self.y)), size: size(px(self.w), px(self.h)) }
    }
}

/// A small copy of a picture with its own smaller sizes beside it, which is
/// what makes any frost a matter of a few looks.
#[derive(Clone, Debug)]
pub struct Copy {
    picture: Arc<RenderImage>,
    size: [u32; 2],
    /// How bright it is on the whole, 0 to 1.
    bright: f32,
}

impl Copy {
    /// Of `picture`, which is as large as the copy is to be. Call it off the
    /// UI thread.
    pub fn new(picture: &image::RgbImage) -> Self {
        let size = [picture.width().max(1), picture.height().max(1)];
        let [w, h] = pane_image_size(size);
        let (row, mut all) = (w as usize * 4, vec![0_u8; w as usize * h as usize * 4]);
        for (from, to) in picture.as_raw().chunks_exact(size[0] as usize * 3).zip(all.chunks_exact_mut(row)) {
            for (from, to) in from.as_chunks::<3>().0.iter().zip(to.as_chunks_mut::<4>().0) {
                *to = [from[2], from[1], from[0], u8::MAX];
            }
        }
        for level in 1..PANE_LEVELS {
            let ([fx, fy, fw, fh], [tx, ty, tw, th]) = (pane_level(size, level - 1), pane_level(size, level));
            let at = |x: u32, y: u32| (fy + y.min(fh - 1)) as usize * row + (fx + x.min(fw - 1)) as usize * 4;
            for y in 0..th {
                for x in 0..tw {
                    let four = [at(x * 2, y * 2), at(x * 2 + 1, y * 2), at(x * 2, y * 2 + 1), at(x * 2 + 1, y * 2 + 1)];
                    let to = (ty + y) as usize * row + (tx + x) as usize * 4;
                    for c in 0..3 {
                        all[to + c] = ((four.iter().map(|i| u32::from(all[i + c])).sum::<u32>() + 2) / 4) as u8;
                    }
                    all[to + 3] = u8::MAX;
                }
            }
        }
        let [x, y, lw, lh] = pane_level(size, PANE_LEVELS - 1);
        let grays = (y..y + lh).flat_map(|y| (x..x + lw).map(move |x| y as usize * row + x as usize * 4)).map(|at| 0.072 * f32::from(all[at]) + 0.715 * f32::from(all[at + 1]) + 0.213 * f32::from(all[at + 2]));
        let bright = grays.sum::<f32>() / (lw * lh).max(1) as f32 / 255.0;
        // (`all` is exactly as large as its size says.)
        let pixels = image::RgbaImage::from_raw(w, h, all).unwrap_or_default();
        Self { picture: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(pixels)])), size, bright }
    }

    /// As [`RenderImage::id`]: another copy has another.
    pub fn id(&self) -> gpui::ImageId {
        self.picture.id
    }

    /// Its pixels, all its sizes beside each other (BGRA).
    pub(crate) fn bytes(&self) -> Option<&[u8]> {
        self.picture.as_bytes(0)
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        (self.size[0], self.size[1])
    }
}

/// The picture a surface's glass shows.
#[derive(Clone, Debug)]
pub struct Backdrop {
    pub copy: Copy,
    /// In the surface's own coordinates.
    pub place: Placement,
    /// The wallpaper's fill colour, beside the picture.
    pub outside: Tint,
}

impl Backdrop {
    pub(crate) fn behind(&self) -> PaneBackdrop<'_> {
        PaneBackdrop { picture: &self.copy.picture, size: self.copy.size, area: self.place.bounds(), outside: Some(self.outside) }
    }

    /// The band for this picture. Over one that is mostly of the other kind,
    /// light glass turns to pearl and dark glass to smoke: held at the edge
    /// of what reads, all of it would be the same gray.
    pub(crate) fn hold(&self, band: GlassBand) -> GlassBand {
        let bright = self.copy.bright;
        if band.low > 0.0 {
            GlassBand { low: band.low.max(toward(PEARL, 1.0 - bright)), ..band }
        } else if band.high < 1.0 {
            GlassBand { high: band.high.min(toward(SMOKE, bright)), ..band }
        } else {
            band
        }
    }

    /// The gray that is hardest to read on where this picture shows through
    /// glass of `coat`.
    pub fn worst(&self, coat: &Coat) -> f32 {
        worst(self.hold(coat.band))
    }

    /// The copy's pixels on each logical one.
    pub(crate) fn density(&self) -> f32 {
        self.copy.size[0] as f32 / self.place.w.max(1.0)
    }
}

/// What a pane does to the picture so that what lies on it can be read: the
/// brightness it holds it in, and the glass's own colour.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Coat {
    pub tint: Tint,
    pub band: GlassBand,
}

/// Text on glass keeps WCAG AA.
const READABLE: f32 = 4.5;
/// How bright dark glass may get and how dark light glass, as grays, whatever
/// the text: still dark glass, and still light.
const DARK_HIGH: (f32, f32) = (0.3, 0.42);
const LIGHT_LOW: (f32, f32) = (0.62, 0.8);
/// How sharply it bends there.
const SHARP: f32 = 3.5;
/// How much stronger colours are than behind it: thick glass gathers them.
const COLOUR: f32 = 1.2;

/// Where the band ends over a picture that suits the glass and over one that
/// doesn't at all.
const PEARL: (f32, f32) = (0.62, 0.76);
const SMOKE: (f32, f32) = (0.42, 0.3);

/// `other`: how much of the other kind a picture is, which starts to count
/// short of the middle.
fn toward((suits, not): (f32, f32), other: f32) -> f32 {
    let t = ((other - 0.4) / 0.4).clamp(0.0, 1.0);
    suits + (not - suits) * t * t * (3.0 - 2.0 * t)
}

impl Coat {
    /// Glass in the colour `tint` under text with the WCAG luminance `text`.
    pub fn new(tint: Tint, text: f32, dark: bool) -> Self {
        // The gray of a WCAG luminance: sRGB's own curve.
        let gray = |luminance: f32| {
            let l = luminance.clamp(0.0, 1.0);
            if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
        };
        let (low, high) = if dark {
            (0.0, gray((text + 0.05) / READABLE - 0.05).clamp(DARK_HIGH.0, DARK_HIGH.1))
        } else {
            (gray((text + 0.05) * READABLE - 0.05).clamp(LIGHT_LOW.0, LIGHT_LOW.1), 1.0)
        };
        Self { tint, band: GlassBand { low, high, shoulder: SHARP, colour: COLOUR } }
    }

    /// The gray on it that is hardest to read on.
    pub fn worst(&self) -> f32 {
        worst(self.band)
    }
}

fn worst(band: GlassBand) -> f32 {
    if band.low > 0.0 { band.low } else { band.high }
}

/// WCAG's luminance of a colour, for what the tests check.
#[cfg(test)]
pub(crate) fn luminance(rgb: [f32; 3]) -> f32 {
    let linear = |v: f32| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: (f32, f32) = (1920.0, 1080.0);

    #[test]
    fn a_wallpaper_lies_where_the_desktop_puts_it() {
        let place = |fill, picture, scale| Placement::new(fill, picture, OUTPUT, scale);
        // The output's own shape: exactly the output, at any scale.
        for scale in [1.0, 1.25, 1.5, 2.0] {
            assert_eq!(place(WallpaperFill::Cover, (3840, 2160), scale), Some(Placement { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }));
        }
        // Twice as wide: half of it is cropped, as much on each side.
        assert_eq!(place(WallpaperFill::Cover, (3840, 1080), 1.0), Some(Placement { x: -960.0, y: 0.0, w: 3840.0, h: 1080.0 }));
        assert_eq!(place(WallpaperFill::Contain, (1080, 1080), 1.0), Some(Placement { x: 420.0, y: 0.0, w: 1080.0, h: 1080.0 }));
        assert_eq!(place(WallpaperFill::Stretch, (10, 1000), 2.0), Some(Placement { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }));
        // Its own size, in the output's real pixels.
        assert_eq!(place(WallpaperFill::Center, (800, 600), 2.0), Some(Placement { x: 760.0, y: 390.0, w: 400.0, h: 300.0 }));
        assert_eq!(place(WallpaperFill::Tile, (64, 64), 1.0), None);
        // From a dock at the bottom.
        let seen = place(WallpaperFill::Cover, (3840, 2160), 1.0).unwrap().from_surface((0.0, 980.0));
        assert_eq!((seen.x, seen.y, seen.h), (0.0, -980.0, 1080.0));
    }

    #[test]
    fn a_copy_holds_its_smaller_sizes() {
        // Left half black, right half white, at odd sizes too.
        for (w, h) in [(64, 36), (101, 57), (1, 1), (3, 200)] {
            let copy = Copy::new(&image::RgbImage::from_fn(w, h, |x, _| image::Rgb([if x * 2 < w { 0 } else { 255 }; 3])));
            let bytes = copy.picture.as_bytes(0).unwrap();
            let whole = pane_image_size([w, h]);
            assert_eq!(bytes.len(), (whole[0] * whole[1] * 4) as usize);
            for level in 0..PANE_LEVELS {
                let [x, y, lw, lh] = pane_level([w, h], level);
                let at = |px: u32, py: u32| bytes[((py * whole[0] + px) * 4) as usize];
                if lw >= 8 {
                    assert_eq!((at(x, y + lh - 1), at(x + lw - 1, y)), (0, 255), "{w}×{h} {level}");
                }
                assert_eq!(bytes[((y * whole[0] + x) * 4 + 3) as usize], 255);
            }
        }
        assert_eq!(Copy::new(&image::RgbImage::new(0, 0)).size(), (1, 1));
    }

    #[test]
    fn glass_suits_how_bright_the_picture_is() {
        let over = |gray: u8, dark: bool| {
            let copy = Copy::new(&image::RgbImage::from_pixel(64, 36, image::Rgb([gray; 3])));
            assert!((copy.bright - f32::from(gray) / 255.0).abs() < 0.01);
            let place = Placement { x: 0.0, y: 0.0, w: 64.0, h: 36.0 };
            Backdrop { copy, place, outside: [0.0; 4] }.hold(Coat::new([0.0; 4], if dark { 0.9 } else { 0.0 }, dark).band)
        };
        assert_eq!((over(230, false).low, over(20, true).high), (LIGHT_LOW.0, Coat::new([0.0; 4], 0.9, true).band.high));
        assert!(over(20, false).low > 0.75 && over(230, true).high < 0.31);
        let clear = Copy::new(&image::RgbImage::new(4, 4));
        assert_eq!(Backdrop { copy: clear, place: Placement { x: 0.0, y: 0.0, w: 4.0, h: 4.0 }, outside: [0.0; 4] }.hold(GlassBand::CLEAR), GlassBand::CLEAR);
    }

    #[test]
    fn text_reads_at_both_ends_of_the_band() {
        let contrast = |a: f32, b: f32| (a.max(b) + 0.05) / (a.min(b) + 0.05);
        // (A gray's luminance is at most its square: text reads better still.)
        let worst = |text, dark| Coat::new([0.0; 4], text, dark).worst();
        for text in [0.6, 0.85, 1.0] {
            assert!(contrast(text, luminance([worst(text, true); 3])) >= READABLE - 0.01, "{text}");
        }
        for text in [0.0, 0.01, 0.08] {
            assert!(contrast(text, luminance([worst(text, false); 3])) >= READABLE - 0.01, "{text}");
        }
        // Text that is faint anyway doesn't make the glass a solid plate.
        assert_eq!((worst(0.1, true), worst(0.4, false)), (DARK_HIGH.0, LIGHT_LOW.1));
    }
}
