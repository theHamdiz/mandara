//! A pane painted without a GPU, for what Mandara draws into its own
//! pictures: the desktop's widgets. The same optics as `shaders_pane.wgsl`
//! and `shaders_glass.wgsl`, from the same copy of the wallpaper.
//!
//! The flat middle is smooth, so it is looked at on a coarse grid; only the
//! rim is done pixel by pixel. A plate is painted again only when it, its place
//! or the wallpaper changes.

use gpui::{PANE_LEVELS, PaneStyle, pane_image_size, pane_level};

use crate::material::{self, Material};
use crate::{Backdrop, Coat};

/// As in the shaders.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
const LIGHT: [f32; 2] = [-0.42, -0.9075];
const RIM_LOOKS: u32 = 6;
/// Past this far in, logical px, neither light nor shade is left.
const RIM_REACH: f32 = 20.0;
/// The coarsest grid the middle is looked at on, px.
const COARSEST: usize = 4;

type Rgb = [f32; 3];

/// What plates on one display are made of.
#[derive(Clone, Debug)]
pub struct Plate {
    /// The wallpaper in the display's own pixels.
    backdrop: Backdrop,
    coat: Coat,
    material: Material,
    /// The display's pixels on each logical one.
    scale: f32,
}

/// Two are the same when they look the same.
impl PartialEq for Plate {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

/// The picture a plate is painted into: premultiplied RGBA, and where its
/// corner is on the display, px.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u8],
    pub size: (u32, u32),
    pub origin: (f32, f32),
}

impl Plate {
    /// `backdrop` in the display's logical px. Call it on the UI thread,
    /// whose [`crate::material`] it takes.
    pub fn new(backdrop: Backdrop, coat: Coat) -> Self {
        Self { backdrop, coat, material: crate::material(), scale: 1.0 }
    }

    /// On a display of `scale` px to each logical one.
    pub fn scaled(&self, scale: f32) -> Self {
        let (mut plate, by) = (self.clone(), scale / self.scale);
        let p = &mut plate.backdrop.place;
        (p.x, p.y, p.w, p.h) = (p.x * by, p.y * by, p.w * by, p.h * by);
        plate.scale = scale;
        plate
    }

    /// Changes with anything that changes its pixels.
    pub fn key(&self) -> [u64; 12] {
        let pair = |a: f32, b: f32| u64::from(a.to_bits()) << 32 | u64::from(b.to_bits());
        let (p, m, band) = (&self.backdrop.place, &self.material, &self.coat.band);
        let ([r, g, b, a], [or, og, ob, oa]) = (self.coat.tint, self.backdrop.outside);
        [
            self.backdrop.copy.id().0 as u64,
            pair(p.x, p.y),
            pair(p.w, p.h),
            pair(r, g),
            pair(b, a),
            pair(band.low, band.high),
            pair(band.shoulder, band.colour),
            pair(m.bend, m.dispersion),
            pair(m.light, m.tint),
            pair(m.blur, self.scale),
            pair(or, og),
            pair(ob, oa),
        ]
    }

    /// The gray on it that is hardest to read on.
    pub fn worst(&self) -> f32 {
        self.backdrop.worst(&self.coat)
    }

    /// Paints glass over `canvas` where `cover` (0 to 255 for each of its
    /// pixels) is. `outline`: closed lines round it, in the canvas's own px;
    /// `side`: its shorter side there.
    pub fn paint(&self, canvas: &mut Canvas<'_>, cover: &[u8], outline: &[Vec<[f32; 2]>], side: f32, opacity: f32) {
        let (w, h) = (canvas.size.0 as usize, canvas.size.1 as usize);
        let Some(optics) = Optics::new(self, side) else { return };
        if w == 0 || h == 0 || cover.len() < w * h || canvas.pixels.len() < w * h * 4 {
            return;
        }
        let Some((x0, y0, x1, y1)) = covered(cover, w, h) else { return };
        let (bw, bh) = (x1 - x0, y1 - y0);
        let rim = Rim::of(outline, (x0, y0, bw, bh), (RIM_REACH * self.scale).min(side));
        let at = |x: usize, y: usize| [canvas.origin.0 + x as f32 + 0.5, canvas.origin.1 + y as f32 + 0.5];
        // The middle, on its grid.
        let step = ((1.0 / optics.density.max(0.01)) as usize).clamp(1, COARSEST);
        let (gw, gh) = (bw.div_ceil(step) + 1, bh.div_ceil(step) + 1);
        let mut grid = Vec::with_capacity(gw * gh);
        for gy in 0..gh {
            for gx in 0..gw {
                grid.push(optics.flat(at(x0 + gx * step, y0 + gy * step)));
            }
        }
        for y in y0..y1 {
            let (gy, ty) = ((y - y0) / step, ((y - y0) % step) as f32 / step as f32);
            for x in x0..x1 {
                let covered = cover[y * w + x];
                if covered == 0 {
                    continue;
                }
                let near = rim.at(x - x0, y - y0);
                let rgb = match near {
                    Some((depth, n)) if depth < optics.edge => optics.sloped(at(x, y), depth, n),
                    _ => {
                        let (gx, tx) = ((x - x0) / step, ((x - x0) % step) as f32 / step as f32);
                        let i = gy * gw + gx;
                        let (top, bottom) = (mix(grid[i], grid[i + 1], tx), mix(grid[i + gw], grid[i + gw + 1], tx));
                        mix(top, bottom, ty)
                    }
                };
                let (depth, n) = near.unwrap_or((f32::MAX, [0.0, 0.0]));
                let rgb = optics.finish(rgb, n, depth);
                // Half a step of noise, so slow gradients never band.
                let noise = (52.982_918 * (x as f32 * 0.067_110_56 + y as f32 * 0.005_837_15).fract()).fract() - 0.5;
                let a = f32::from(covered) / 255.0 * opacity;
                for (c, out) in canvas.pixels[(y * w + x) * 4..][..4].iter_mut().enumerate() {
                    let top = if c < 3 { rgb[c] * 255.0 + noise } else { 255.0 };
                    *out = (top * a + f32::from(*out) * (1.0 - a) + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// The smallest box round everything covered.
fn covered(cover: &[u8], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    let row = |y: &usize| cover[y * w..][..w].iter().any(|c| *c > 0);
    let (y0, y1) = ((0..h).find(row)?, (0..h).rev().find(row)? + 1);
    let column = |x: &usize| (y0..y1).any(|y| cover[y * w + x] > 0);
    Some(((0..w).find(column)?, y0, (0..w).rev().find(column)? + 1, y1))
}

/// How far in each pixel near the outline is, and which way is out.
struct Rim {
    width: usize,
    /// The way to the nearest point of the outline, or too far.
    to: Vec<[f32; 2]>,
}

const FAR: f32 = 1e6;

impl Rim {
    fn of(outline: &[Vec<[f32; 2]>], (x0, y0, w, h): (usize, usize, usize, usize), reach: f32) -> Self {
        let mut to = vec![[FAR, 0.0]; w * h];
        for line in outline.iter().filter(|line| line.len() > 1) {
            for (i, a) in line.iter().enumerate() {
                let b = line[(i + 1) % line.len()];
                // (The pixels' centres, in the box's own px.)
                let (a, b) = ([a[0] - x0 as f32 - 0.5, a[1] - y0 as f32 - 0.5], [b[0] - x0 as f32 - 0.5, b[1] - y0 as f32 - 0.5]);
                let d = [b[0] - a[0], b[1] - a[1]];
                let long = d[0] * d[0] + d[1] * d[1];
                let range = |a: f32, b: f32, len: usize| ((a.min(b) - reach).max(0.0) as usize, ((a.max(b) + reach + 1.0).max(0.0) as usize).min(len));
                let ((left, right), (top, bottom)) = (range(a[0], b[0], w), range(a[1], b[1], h));
                for y in top..bottom {
                    for x in left..right {
                        let p = [x as f32 - a[0], y as f32 - a[1]];
                        let t = if long > 0.0 { ((p[0] * d[0] + p[1] * d[1]) / long).clamp(0.0, 1.0) } else { 0.0 };
                        let way = [d[0] * t - p[0], d[1] * t - p[1]];
                        let best = &mut to[y * w + x];
                        if way[0] * way[0] + way[1] * way[1] < best[0] * best[0] + best[1] * best[1] {
                            *best = way;
                        }
                    }
                }
            }
        }
        // (A box reaches further than the lines' own reach at its corners.)
        for way in &mut to {
            if way[0].hypot(way[1]) > reach {
                *way = [FAR, 0.0];
            }
        }
        Self { width: w, to }
    }

    fn at(&self, x: usize, y: usize) -> Option<(f32, [f32; 2])> {
        let way = self.to[y * self.width + x];
        if way[0] >= FAR {
            return None;
        }
        let depth = way[0].hypot(way[1]);
        Some((depth, if depth > 1e-3 { [way[0] / depth, way[1] / depth] } else { [0.0, 0.0] }))
    }
}

/// A plate's optics, in the display's px.
struct Optics<'a> {
    bytes: &'a [u8],
    row: usize,
    levels: [[f32; 4]; PANE_LEVELS],
    place: [f32; 4],
    outside: [f32; 4],
    tint: [f32; 4],
    style: PaneStyle,
    edge: f32,
    bend: f32,
    scale: f32,
    density: f32,
}

impl<'a> Optics<'a> {
    fn new(plate: &'a Plate, side: f32) -> Option<Self> {
        let (copy, scale) = (&plate.backdrop.copy, plate.scale.max(0.1));
        let size = copy.size();
        let size = [size.0, size.1];
        let density = plate.backdrop.density();
        let style = material::pane_style_of(&plate.material, side / scale, 0.0, plate.backdrop.hold(plate.coat.band), density * scale);
        let p = plate.backdrop.place;
        Some(Self {
            bytes: copy.bytes()?,
            row: pane_image_size(size)[0] as usize,
            levels: std::array::from_fn(|level| pane_level(size, level).map(|v| v as f32)),
            place: [p.x, p.y, p.w.max(1.0), p.h.max(1.0)],
            outside: plate.backdrop.outside,
            tint: plate.coat.tint,
            edge: f32::from(style.edge) * scale,
            bend: f32::from(style.bend) * scale,
            style,
            scale,
            density,
        })
    }

    fn place(&self, p: [f32; 2]) -> [f32; 2] {
        [(p[0] - self.place[0]) / self.place[2], (p[1] - self.place[1]) / self.place[3]]
    }

    fn pixel(&self, x: usize, y: usize) -> Rgb {
        let at = (y * self.row + x) * 4;
        // (The copy is BGRA.)
        match self.bytes.get(at..at + 3) {
            Some(p) => [f32::from(p[2]) / 255.0, f32::from(p[1]) / 255.0, f32::from(p[0]) / 255.0],
            None => [0.0; 3],
        }
    }

    /// One of the picture's sizes at `at`, in its own texels.
    fn texel(&self, level: usize, at: [f32; 2]) -> Rgb {
        let [x, y, w, h] = self.levels[level];
        let (u, v) = (at[0].clamp(0.5, w - 0.5) - 0.5, at[1].clamp(0.5, h - 0.5) - 0.5);
        let (left, top) = (u.floor(), v.floor());
        let (right, bottom) = ((left + 1.0).min(w - 1.0), (top + 1.0).min(h - 1.0));
        let look = |u: f32, v: f32| self.pixel((x + u) as usize, (y + v) as usize);
        mix(mix(look(left, top), look(right, top), u - left), mix(look(left, bottom), look(right, bottom), u - left), v - top)
    }

    fn clear(&self, uv: [f32; 2]) -> Rgb {
        self.between(self.style.levels[0], |level| {
            let [_, _, w, h] = self.levels[level];
            self.texel(level, [uv[0] * w, uv[1] * h])
        })
    }

    fn haze(&self, uv: [f32; 2]) -> Rgb {
        self.between(self.style.levels[1], |level| self.spline(level, uv))
    }

    fn between(&self, size: f32, look: impl Fn(usize) -> Rgb) -> Rgb {
        let low = (size.max(0.0) as usize).min(PANE_LEVELS - 1);
        let part = size.fract();
        if part < 0.02 { look(low) } else { mix(look(low), look((low + 1).min(PANE_LEVELS - 1)), part) }
    }

    /// A size so small that its texels would show: a cubic spline through
    /// them, in four looks.
    fn spline(&self, level: usize, uv: [f32; 2]) -> Rgb {
        let [_, _, w, h] = self.levels[level];
        let axis = |at: f32| {
            let at = at - 0.5;
            let base = at.floor();
            let t = at - base;
            let s = 1.0 - t;
            let (w0, w1, w3) = (s * s * s / 6.0, 2.0 / 3.0 - t * t * (1.0 - 0.5 * t), t * t * t / 6.0);
            let first = w0 + w1;
            (first, base - 0.5 + w1 / first, base + 1.5 + w3 / (1.0 - first))
        };
        let ((fx, ax, bx), (fy, ay, by)) = (axis(uv[0] * w), axis(uv[1] * h));
        let line = |y: f32| mix(self.texel(level, [bx, y]), self.texel(level, [ax, y]), fx);
        mix(line(by), line(ay), fy)
    }

    /// The flat middle, before the glass's own colour.
    fn flat(&self, p: [f32; 2]) -> Rgb {
        let uv = self.place(p);
        let hazy = self.style.haze;
        let mut rgb = if hazy < 1.0 { self.clear(uv) } else { [0.0; 3] };
        if hazy > 0.0 {
            rgb = mix(rgb, self.haze(uv), hazy);
        }
        self.held(rgb, uv)
    }

    /// The slope at the rim.
    fn sloped(&self, p: [f32; 2], depth: f32, n: [f32; 2]) -> Rgb {
        let steep = slope(depth, self.edge);
        if steep <= 0.0 || self.bend == 0.0 {
            return self.flat(p);
        }
        let apart = self.style.dispersion;
        let (mut rgb, mut weights) = ([0.0; 3], [0.0; 3]);
        for i in 0..RIM_LOOKS {
            let count = RIM_LOOKS as f32;
            let (along, hue) = ((i as f32 + 0.5) / count - 0.5, 2.0 * (((i * 5 + 2) % RIM_LOOKS) as f32 + 0.5) / count - 1.0);
            let reach = along + self.bend * slope(depth + along, self.edge) * (1.0 + apart * hue);
            let weight = if apart > 0.0 { [sat(hue * 1.5 + 0.25), 1.0 - hue.abs() * 0.8, sat(0.25 - hue * 1.5)] } else { [1.0; 3] };
            let look = self.clear(self.place([p[0] - n[0] * reach, p[1] - n[1] * reach]));
            for c in 0..3 {
                rgb[c] += look[c] * weight[c];
                weights[c] += weight[c];
            }
        }
        let rgb = std::array::from_fn(|c| rgb[c] / weights[c]);
        // The rim of thick glass stays clearer than its body.
        let t = sat(depth / self.edge.max(0.01));
        let hazy = self.style.haze * (0.3 + 0.7 * t * t * (3.0 - 2.0 * t));
        let lean = self.bend * steep * 0.4;
        let uv = self.place([p[0] - n[0] * lean, p[1] - n[1] * lean]);
        self.held(mix(rgb, self.haze(uv), hazy), self.place(p))
    }

    /// Keeps a colour as bright as it is, and holds only what labels could
    /// not be read on (`tone` in the shader).
    fn held(&self, rgb: Rgb, uv: [f32; 2]) -> Rgb {
        let band = self.style.band;
        if uv.iter().any(|v| !(0.0..=1.0).contains(v)) {
            let [r, g, b, a] = self.outside;
            let seen = mix(rgb, [r, g, b], a);
            return tone(seen, seen, band);
        }
        let around = if band.low > 0.0 || band.high < 1.0 { self.spline(PANE_LEVELS - 1, uv) } else { rgb };
        tone(rgb, around, band)
    }

    /// The glass's own colour, the shade in its slope and the light on it.
    fn finish(&self, below: Rgb, n: [f32; 2], depth: f32) -> Rgb {
        let (px, light, shade) = (self.scale, self.style.light, self.style.shade);
        let steep = slope(depth, self.edge);
        let y = dot(below);
        let [r, g, b, a] = self.tint;
        let coloured = [r, g, b].map(|c| (c * (0.88 + 0.24 * y) + 0.04 * y).clamp(0.0, 1.0));
        let mut out = mix(below, coloured, sat(a * (1.0 - 0.3 * steep)));
        if depth > RIM_REACH * px {
            return out;
        }
        let facing = n[0] * LIGHT[0] + n[1] * LIGHT[1];
        let (near, far) = (sat(facing), sat(-facing));
        let bell = |v: f32| (-v * v).exp();
        let (contour, under_edge) = (bell(depth / (0.85 * px)), bell((depth - 4.0 * px) / (3.6 * px)));
        out = mix(out, [0.0; 3], sat(shade * (0.26 * contour * (1.0 - facing * facing) + 0.07 * under_edge * near + 0.10 * steep * (1.0 - near))));
        let (line, halo) = (bell((depth - 0.8 * px) / (0.62 * px)), (-depth / (3.4 * px)).exp());
        let lit = near * near.sqrt() + 0.8 * far * far;
        let ray = out.map(|c| 0.7 + 0.3 * (c * 1.6 + 0.1).clamp(0.0, 1.0));
        mix(out, ray, sat(light * (line * (0.14 + 0.72 * lit) + halo * (0.03 + 0.20 * lit))))
    }
}

fn sat(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

fn dot(rgb: Rgb) -> f32 {
    rgb[0] * LUMA[0] + rgb[1] * LUMA[1] + rgb[2] * LUMA[2]
}

fn slope(depth: f32, width: f32) -> f32 {
    let v = (1.0 - depth / width.max(0.01)).clamp(0.0, 0.998);
    1.0 - (1.0 - v * v).sqrt()
}

fn knee(y: f32, limit: f32, sharp: f32) -> f32 {
    y / (1.0 + (y / limit).powf(sharp)).powf(1.0 / sharp)
}

fn tone(rgb: Rgb, around: Rgb, band: gpui::GlassBand) -> Rgb {
    let y = dot(rgb).min(1.0);
    let mut to = y;
    if band.high < 1.0 {
        to = knee(to, band.high, band.shoulder);
    }
    if band.low > 0.0 {
        to = 1.0 - knee(1.0 - to, 1.0 - band.low, band.shoulder);
    }
    let wide = dot(around);
    let (own, near) = ((to / y.max(1e-3)).min(1.0), (1.25 * to / wide.max(1e-3)).clamp(1.25, 2.5));
    let lost = sat(1.6 * (y - to).max(0.0) / y.max(1e-3) + 1.2 * (to - y).max(0.0) / (1.0 - y).max(1e-3));
    let shown: Rgb = std::array::from_fn(|c| {
        let (own, near) = ((rgb[c] - y) * own, (around[c] - wide) * near);
        sat(to + (own + (near - own) * lost) * band.colour)
    });
    let held = if band.high < 1.0 { shown.map(|c| c * (luminance([band.high; 3]) / luminance(shown).max(1e-4)).sqrt().min(1.0)) } else { shown };
    if band.low > 0.0 { mix(held, [1.0; 3], whiter(held, band.low)) } else { held }
}

/// WCAG's luminance, its curve as a polynomial.
fn luminance(rgb: Rgb) -> f32 {
    dot(rgb.map(|c| c * (c * (c * 0.305_306 + 0.682_171_1) + 0.012_522_9)))
}

/// How much white makes `rgb` weigh as much as the gray `low`, each channel
/// by its square (a little less than WCAG, so never short of it).
fn whiter(rgb: Rgb, low: f32) -> f32 {
    let white = rgb.map(|c| 1.0 - c);
    let (a, b) = (dot(white.map(|c| c * c)), dot([rgb[0] * white[0], rgb[1] * white[1], rgb[2] * white[2]]));
    let short = low * low - dot(rgb.map(|c| c * c));
    sat(((b * b + a * short).max(0.0).sqrt() - b) / a.max(1e-4))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Copy, Placement};

    fn plate(picture: &image::RgbImage, dark: bool, scale: f32) -> Plate {
        let place = Placement { x: 0.0, y: 0.0, w: 400.0 / scale, h: 200.0 / scale };
        let text = if dark { 0.9 } else { 0.01 };
        Plate::new(Backdrop { copy: Copy::new(picture), place, outside: [0.0, 0.0, 0.0, 1.0] }, Coat::new([0.5, 0.5, 0.5, 0.1], text, dark)).scaled(scale)
    }

    fn painted(plate: &Plate, origin: (f32, f32), size: (u32, u32)) -> Vec<u8> {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut pixels = vec![0; (size.0 * size.1 * 4) as usize];
        let outline = [vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]];
        plate.paint(&mut Canvas { pixels: &mut pixels, size, origin }, &vec![255; (size.0 * size.1) as usize], &outline, w.min(h), 1.0);
        pixels
    }

    #[test]
    fn its_middle_shows_what_lies_there_and_text_reads_on_it() {
        let picture = image::RgbImage::from_fn(200, 100, |x, _| image::Rgb(if x < 100 { [230, 40, 30] } else { [20, 60, 220] }));
        for dark in [true, false] {
            let plate = plate(&picture, dark, 1.0);
            let pixels = painted(&plate, (0.0, 0.0), (400, 200));
            let middle = |x: usize| <[u8; 4]>::try_from(&pixels[(100 * 400 + x) * 4..][..4]).unwrap();
            let (left, right) = (middle(60), middle(340));
            assert!(left[0] > left[2] && right[2] > right[0], "{left:?} {right:?}");
            assert_eq!((left[3], right[3]), (255, 255));
            let worst = plate.worst() * 255.0;
            for p in [left, right] {
                let gray = dot([p[0], p[1], p[2]].map(|c| (f32::from(c) / 255.0).powi(2))).sqrt() * 255.0;
                assert!(if dark { gray <= worst + 12.0 } else { gray >= worst - 12.0 }, "{p:?} against {worst}");
            }
        }
    }

    /// The strongest colours, where a gray says least about what is read on.
    #[test]
    fn text_reads_on_every_colour_the_glass_shows() {
        let contrast = |a: f32, b: f32| (a.max(b) + 0.05) / (a.min(b) + 0.05);
        let corners = (1..8).map(|i| [i & 1, i >> 1 & 1, i >> 2 & 1].map(|on| on as f32));
        let colours: Vec<Rgb> = corners.flat_map(|c| [0.25, 0.5, 0.75, 1.0].map(|v| c.map(|on| on * v))).collect();
        for (text, dark) in [(0.08, false), (0.01, false), (0.9, true), (0.75, true)] {
            let band = Coat::new([0.0; 4], text, dark).band;
            for &rgb in &colours {
                let shown = tone(rgb, rgb, band);
                let real = contrast(text, crate::picture::luminance(shown));
                assert!(real >= 4.48, "{rgb:?} under {text}: {shown:?} gives {real}");
            }
        }
    }

    #[test]
    fn its_key_changes_with_all_that_changes_its_colours() {
        let plate = plate(&image::RgbImage::from_pixel(8, 4, image::Rgb([90, 90, 90])), true, 1.0);
        let other = |change: &dyn Fn(&mut gpui::GlassBand)| {
            let mut other = plate.clone();
            change(&mut other.coat.band);
            other
        };
        assert!(plate == other(&|_| {}));
        assert!(plate != other(&|band| band.shoulder += 1.0));
        assert!(plate != other(&|band| band.colour += 0.1));
    }

    /// What no wallpaper covers and nothing fills has no colour to give.
    #[test]
    fn a_clear_outside_lends_no_colour() {
        let picture = image::RgbImage::from_pixel(8, 4, image::Rgb([240, 235, 230]));
        let beside = |outside| {
            let mut plate = plate(&picture, true, 1.0);
            plate.backdrop.outside = outside;
            painted(&plate, (500.0, 20.0), (40, 40))
        };
        assert_eq!(beside([0.0; 4]), beside([0.0, 0.0, 1.0, 0.0]));
    }

    #[test]
    fn light_falls_on_its_upper_rim() {
        let plate = plate(&image::RgbImage::from_pixel(8, 4, image::Rgb([90, 90, 90])), true, 1.0);
        let pixels = painted(&plate, (20.0, 20.0), (120, 80));
        let gray = |x: usize, y: usize| pixels[(y * 120 + x) * 4];
        assert!(gray(60, 0) > gray(60, 40) + 20, "{} {}", gray(60, 0), gray(60, 40));
    }

    #[test]
    fn only_what_is_covered_is_painted() {
        let plate = plate(&image::RgbImage::from_pixel(8, 4, image::Rgb([90, 120, 90])), true, 2.0);
        let mut pixels = vec![0; 40 * 20 * 4];
        let cover: Vec<u8> = (0..800).map(|i| if i % 40 < 20 { 255 } else { 0 }).collect();
        plate.paint(&mut Canvas { pixels: &mut pixels, size: (40, 20), origin: (-10.0, 190.0) }, &cover, &[vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]], 20.0, 0.5);
        assert!(pixels.as_chunks::<4>().0.iter().enumerate().all(|(i, p)| (p[3] == 128) == (i % 40 < 20) && (i % 40 < 20 || *p == [0; 4])));
        plate.paint(&mut Canvas { pixels: &mut pixels, size: (40, 20), origin: (0.0, 0.0) }, &[0; 800], &[], 20.0, 1.0);
    }

    #[test]
    fn another_material_is_another_plate() {
        let picture = image::RgbImage::new(8, 4);
        let first = plate(&picture, true, 1.0);
        assert_eq!(first, first.clone());
        assert_ne!(first, plate(&picture, true, 1.0), "another copy");
        let mut other = first.clone();
        other.material.blur = 0.9;
        assert_ne!(first, other);
    }
}
