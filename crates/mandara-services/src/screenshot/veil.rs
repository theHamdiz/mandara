//! Making parts of a screenshot unreadable for good.
//!
//! The whole frozen screen is averaged into cells once. A hidden area is
//! drawn from those cells alone, so nothing finer than a cell is left in the
//! picture, and the preview shows exactly what the file will hold.

/// Averages are rounded to this many levels, and then shifted by up to
/// [`JITTER`] at random: comparing a cell with guesses says very little.
const LEVELS: f32 = 8.0;
const JITTER: f32 = 5.0;
/// Bytes per pixel of a frozen frame.
const CHANNELS: usize = 4;

/// How a hidden area looks.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Hide {
    Blur,
    Pixelate,
}

/// The averaged screen. Coordinates are pixels of the frame.
pub struct Veil {
    /// Side of a cell in pixels.
    cell: u32,
    cols: u32,
    rows: u32,
    /// RGB, row by row.
    cells: Vec<[f32; 3]>,
}

impl Veil {
    /// Averages a frozen BGRA frame `width` pixels wide into cells of `cell`
    /// pixels. Call off the UI thread.
    pub fn new(bgra: &[u8], width: u32, cell: u32) -> Self {
        let (cell, stride) = (cell.max(1), (width as usize * CHANNELS).max(CHANNELS));
        let height = bgra.len() / stride;
        let (cols, rows) = (width.div_ceil(cell).max(1), (height as u32).div_ceil(cell).max(1));
        let random = std::hash::RandomState::new();
        let mut cells = Vec::with_capacity(cols as usize * rows as usize);
        let mut sums = vec![[0u32; 4]; cols as usize];
        for band in bgra.chunks(stride * cell as usize) {
            sums.fill([0; 4]);
            for line in band.chunks_exact(stride) {
                for (sum, run) in sums.iter_mut().zip(line.chunks(cell as usize * CHANNELS)) {
                    for pixel in run.as_chunks::<CHANNELS>().0 {
                        sum[0] += u32::from(pixel[2]);
                        sum[1] += u32::from(pixel[1]);
                        sum[2] += u32::from(pixel[0]);
                    }
                    sum[3] += (run.len() / CHANNELS) as u32;
                }
            }
            for sum in &sums {
                let shift = JITTER * (2.0 * unit(&random, cells.len()) - 1.0);
                cells.push(std::array::from_fn(|c| ((sum[c] as f32 / sum[3].max(1) as f32 / LEVELS).round() * LEVELS + shift).clamp(0.0, 255.0)));
            }
        }
        cells.resize(cols as usize * rows as usize, [0.0; 3]);
        Self { cell, cols, rows, cells }
    }

    /// The side of a cell in pixels.
    pub fn cell(&self) -> u32 {
        self.cell
    }

    /// The colour of a cell; past the edges, of the nearest one.
    fn at(&self, col: i64, row: i64) -> [f32; 3] {
        let (col, row) = (col.clamp(0, i64::from(self.cols) - 1), row.clamp(0, i64::from(self.rows) - 1));
        self.cells[(row * i64::from(self.cols) + col) as usize]
    }

    /// The pixelated cells an area `(left, top, right, bottom)` touches: each
    /// cut to the area, with its colour.
    pub fn squares(&self, (left, top, right, bottom): (u32, u32, u32, u32)) -> impl Iterator<Item = ((u32, u32, u32, u32), [u8; 3])> {
        let cell = self.cell;
        let across = left / cell..right.div_ceil(cell).min(self.cols);
        (top / cell..bottom.div_ceil(cell).min(self.rows)).flat_map(move |row| {
            across.clone().map(move |col| {
                let rect = ((col * cell).max(left), (row * cell).max(top), ((col + 1) * cell).min(right), ((row + 1) * cell).min(bottom));
                (rect, self.at(i64::from(col), i64::from(row)).map(|c| c as u8))
            })
        })
    }

    /// The blurred area `(left, top, width, height)` of a screen `scale` times
    /// as large as the frame, as straight RGBA: a cubic B-spline over the
    /// cells, which shows no grid.
    fn blurred(&self, (left, top, width, height): (u32, u32, u32, u32), scale: f32) -> image::RgbaImage {
        let axis = |from: u32, len: u32| -> Vec<(i64, [f32; 4])> {
            (from..from + len)
                .map(|i| {
                    let at = (i as f32 + 0.5) / scale / self.cell as f32 - 0.5;
                    let t = at - at.floor();
                    let u = 1.0 - t;
                    let weights = [u * u * u, 3.0 * t * t * t - 6.0 * t * t + 4.0, 3.0 * u * u * u - 6.0 * u * u + 4.0, t * t * t].map(|w| w / 6.0);
                    (at.floor() as i64 - 1, weights)
                })
                .collect()
        };
        let mix = |weights: &[f32; 4], pick: &dyn Fn(i64) -> [f32; 3]| {
            let mut sum = [0.0f32; 3];
            for (i, w) in weights.iter().enumerate() {
                let c = pick(i as i64);
                for (s, c) in sum.iter_mut().zip(c) {
                    *s += c * w;
                }
            }
            sum
        };
        let (across, down) = (axis(left, width), axis(top, height));
        let first = across.first().map_or(0, |a| a.0);
        let last = across.last().map_or(0, |a| a.0 + 3);
        let mut line = vec![[0.0f32; 3]; (last - first + 1) as usize];
        let mut image = image::RgbaImage::new(width, height);
        for (target, (row, down)) in image.chunks_exact_mut(width as usize * CHANNELS).zip(&down) {
            for (i, out) in line.iter_mut().enumerate() {
                *out = mix(down, &|k| self.at(first + i as i64, row + k));
            }
            for (pixel, (col, weights)) in target.as_chunks_mut::<CHANNELS>().0.iter_mut().zip(&across) {
                let [r, g, b] = mix(weights, &|k| line[(col - first + k) as usize]).map(|c| c.round() as u8);
                *pixel = [r, g, b, 255];
            }
        }
        image
    }
    /// The whole screen blurred, small: `texels` pixels per cell, to be drawn
    /// over the frame at `cell / texels` times its size.
    pub fn blurred_small(&self, texels: u32) -> image::RgbaImage {
        self.blurred((0, 0, self.cols * texels, self.rows * texels), texels as f32 / self.cell as f32)
    }

    /// Replaces the area `(left, top, right, bottom)` of `img`, in pixels of
    /// `img`, whose first pixel is `origin` in the frame.
    pub fn cover(&self, img: &mut image::RgbaImage, origin: (u32, u32), (left, top, right, bottom): (f32, f32, f32, f32), how: Hide) {
        let edge = |v: f32, max: u32| (v.max(0.0) as u32).min(max);
        let (x0, y0) = (edge(left.floor(), img.width()), edge(top.floor(), img.height()));
        let (x1, y1) = (edge(right.ceil(), img.width()), edge(bottom.ceil(), img.height()));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let (ox, oy) = origin;
        match how {
            Hide::Pixelate => {
                for ((l, t, r, b), [red, green, blue]) in self.squares((x0 + ox, y0 + oy, x1 + ox, y1 + oy)) {
                    for y in t..b {
                        for x in l..r {
                            img.put_pixel(x - ox, y - oy, image::Rgba([red, green, blue, 255]));
                        }
                    }
                }
            }
            Hide::Blur => image::imageops::replace(img, &self.blurred((x0 + ox, y0 + oy, x1 - x0, y1 - y0), 1.0), i64::from(x0), i64::from(y0)),
        }
    }
}

/// A number from 0 to 1 that nobody can work out from the picture.
fn unit(random: &std::hash::RandomState, n: usize) -> f32 {
    use std::hash::BuildHasher as _;
    (random.hash_one(n) >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fine black and white stripes, as text would be, as the frame and as
    /// the cropped picture that starts at `origin` in it.
    fn page(w: u32, h: u32, origin: (u32, u32)) -> (Vec<u8>, image::RgbaImage) {
        let shade = |x: u32| if (x / 2).is_multiple_of(2) { 255 } else { 0 };
        let frame = (0..w * h).flat_map(|i| [shade(i % w), shade(i % w), shade(i % w), 255]).collect();
        (frame, image::RgbaImage::from_fn(w - origin.0, h - origin.1, |x, _| image::Rgba([shade(x + origin.0), shade(x + origin.0), shade(x + origin.0), 255])))
    }

    #[test]
    fn a_hidden_area_keeps_no_trace_and_the_rest_stays() {
        let (frame, page) = page(130, 90, (7, 5));
        for how in [Hide::Blur, Hide::Pixelate] {
            let mut img = page.clone();
            Veil::new(&frame, 130, 12).cover(&mut img, (7, 5), (20.0, 10.0, 84.0, 58.0), how);
            for (x, y, p) in img.enumerate_pixels() {
                if (20..84).contains(&x) && (10..58).contains(&y) {
                    assert!((85..=170).contains(&p.0[0]) && p.0[3] == 255, "{how:?} shows the stripes at {x},{y}: {p:?}");
                } else {
                    assert_eq!(p, page.get_pixel(x, y), "{how:?} touches {x},{y}");
                }
            }
            let mut again = page.clone();
            Veil::new(&frame, 130, 12).cover(&mut again, (7, 5), (20.0, 10.0, 84.0, 58.0), how);
            assert_ne!(img, again, "{how:?} is never the same twice");
        }
    }

    #[test]
    fn colours_stay_in_their_place() {
        // Red on the left, blue on the right (BGRA).
        let frame: Vec<u8> = (0..120 * 60).flat_map(|i| if i % 120 < 60 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }).collect();
        let veil = Veil::new(&frame, 120, 10);
        for how in [Hide::Blur, Hide::Pixelate] {
            let mut img = image::RgbaImage::new(120, 60);
            veil.cover(&mut img, (0, 0), (0.0, 0.0, 120.0, 60.0), how);
            let (left, right) = (img.get_pixel(5, 30).0, img.get_pixel(115, 30).0);
            assert!(left[0] > 240 && left[2] < 10 && right[2] > 240 && right[0] < 10, "{how:?} {left:?} {right:?}");
        }
        let small = veil.blurred_small(4);
        assert_eq!(small.dimensions(), (48, 24));
        assert!(small.get_pixel(2, 12).0[0] > 240 && small.get_pixel(45, 12).0[2] > 240);
    }

    #[test]
    fn odd_areas_and_frames_are_fine() {
        let (frame, page) = page(101, 67, (0, 0));
        let veil = Veil::new(&frame, 101, 12);
        for area in [(0.0, 0.0, 0.0, 5.0), (95.0, 60.0, 500.0, 500.0), (-20.0, -3.0, 4.0, 9.0), (300.0, 5.0, 400.0, 9.0), (3.0, 3.0, 4.0, 4.0), (9.0, 9.0, 2.0, 2.0)] {
            for how in [Hide::Blur, Hide::Pixelate] {
                veil.cover(&mut page.clone(), (0, 0), area, how);
            }
        }
        let empty = Veil::new(&[], 0, 12);
        empty.cover(&mut page.clone(), (0, 0), (0.0, 0.0, 20.0, 20.0), Hide::Blur);
        assert_eq!(empty.squares((0, 0, 0, 0)).count(), 0);
    }
}
