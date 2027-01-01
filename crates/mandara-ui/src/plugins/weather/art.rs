//! The pictures a weather scene is put together from: a drifting field of
//! clouds and a few small ones (a raindrop's streak, a snowflake, a glow,
//! sunbeams, the moon). All are computed, small, and made once per sky, so a
//! frame only has to place them.

// AI agents: follow the rules for plugin code in docs/performance.md.

/// Straight-alpha BGRA pixels, as GPUI takes them.
pub(super) struct Bitmap {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) bgra: Vec<u8>,
}

type Rgb = [f32; 3];

/// What kind of cloud fills the field.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Field {
    /// Heaps with flat bases and sky between them.
    Heaps,
    /// A closed, lumpy cover over the upper sky.
    Cover,
    /// The same, ragged and torn at its lower edge.
    Storm,
    /// Thin high streaks.
    Wisps,
    /// Banks without an outline.
    Mist,
}

/// The field's size without its border, in texels. It repeats sideways.
pub(super) const FIELD_W: usize = 512;
pub(super) const FIELD_H: usize = 192;
/// Texels repeated around the field, so that smoothing at a seam finds the
/// other end instead of a neighbour in the atlas.
pub(super) const FIELD_EDGE: usize = 1;

pub(super) fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B9) ^ (y as u32).wrapping_mul(0x85EB_CA6B) ^ seed.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Smooth noise in `0..1`, repeating after `period` cells sideways.
fn noise(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (xi, yi) = (x0 as i32, y0 as i32);
    let at = |dx: i32, dy: i32| hash((xi + dx).rem_euclid(period), yi + dy, seed);
    mix(mix(at(0, 0), at(1, 0), ux), mix(at(0, 1), at(1, 1), ux), uy)
}

/// Layers of [`noise`], each twice as fine and half as strong.
fn layered(x: f32, y: f32, period: i32, layers: u32, seed: u32) -> f32 {
    let (mut sum, mut weight, mut total) = (0.0, 0.5, 0.0);
    let (mut x, mut y, mut period) = (x, y, period);
    for i in 0..layers {
        sum += noise(x, y, period, seed + i) * weight;
        total += weight;
        weight *= 0.5;
        (x, y, period) = (x * 2.0, y * 2.0, period * 2);
    }
    sum / total
}

/// A round part of a cloud: its middle from the middle of the base, up, and
/// its radius, in half widths of the cloud.
type Billow = (f32, f32, f32);

/// The billows of a wide heap, of a low one and of a puff.
const WIDE: [Billow; 11] = [(-0.84, 0.09, 0.15), (-0.58, 0.25, 0.23), (-0.28, 0.40, 0.25), (0.08, 0.46, 0.27), (0.40, 0.34, 0.23), (0.64, 0.23, 0.21), (0.86, 0.08, 0.13), (-0.30, 0.14, 0.27), (0.04, 0.20, 0.32), (0.36, 0.12, 0.25), (-0.60, 0.06, 0.20)];
const LOW: [Billow; 6] = [(-0.76, 0.05, 0.15), (-0.42, 0.12, 0.21), (-0.04, 0.21, 0.26), (0.36, 0.13, 0.22), (0.74, 0.05, 0.16), (0.04, 0.04, 0.24)];
const PUFF: [Billow; 4] = [(-0.56, 0.07, 0.20), (-0.10, 0.20, 0.29), (0.34, 0.13, 0.24), (0.66, 0.05, 0.16)];
/// Heaps of cumulus: middle and base in field units, half width in texels,
/// and what they are made of. None reaches into another.
const HEAPS: [(f32, f32, f32, &[Billow]); 6] = [(0.16, 0.74, 78.0, &WIDE), (0.345, 0.50, 30.0, &PUFF), (0.45, 0.28, 44.0, &LOW), (0.625, 0.82, 92.0, &WIDE), (0.86, 0.62, 48.0, &LOW), (0.95, 0.30, 28.0, &PUFF)];
/// How far billows melt into each other, and the haze at a cloud's base, in
/// half widths.
const MELT: f32 = 0.11;
const BASE_HAZE: f32 = 0.11;
/// A half width of a cloud in the units its light is reckoned in.
const DEEP: f32 = 78.0;

/// The larger of two, rounded where they are within `k` of each other.
fn smooth_max(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.max(b) + h * h * k * 0.25
}

/// The heap at `u`, `v`: how high it stands there (texels, less than zero
/// outside it), and how much of its base's haze lies over it (`0..1`).
fn heap(u: f32, v: f32) -> (f32, f32) {
    let (mut high, mut haze) = (f32::MIN, 0.0);
    for (cx, base, half, billows) in HEAPS {
        let dx = u - cx;
        let (x, up) = ((dx - dx.round()) * FIELD_W as f32 / half, (base - v) * FIELD_H as f32 / half);
        if x.abs() > 1.3 || !(-0.4..1.4).contains(&up) {
            continue;
        }
        let mut dome = f32::MIN;
        for (bx, by, r) in billows {
            let (dx, dy) = (x - bx, up - by);
            // Falls away ever steeper, by one at its edge.
            let ball = (r * r - dx * dx - dy * dy) / (2.0 * r);
            dome = if dome == f32::MIN { ball } else { smooth_max(dome, ball, MELT) };
        }
        if dome > high {
            (high, haze) = (dome, 1.0 - smooth(-BASE_HAZE, BASE_HAZE, up));
        }
    }
    (high, haze)
}

/// How high the cloud's surface stands toward the viewer at `u`, `v` (`0..1`
/// across and down the field); nothing below zero.
fn relief(field: Field, u: f32, v: f32) -> f32 {
    const SEED: u32 = 11;
    let tall = FIELD_H as f32 / FIELD_W as f32;
    match field {
        // Bent, then torn by finer and finer air, so that no edge is a line.
        Field::Heaps => {
            let (x, y) = (layered(u * 10.0, v * 10.0 * tall, 10, 3, SEED + 40) - 0.5, layered(u * 10.0, v * 10.0 * tall, 10, 3, SEED + 44) - 0.5);
            let (high, haze) = heap(u + x * 0.030, v + y * 0.030 / tall);
            if high < -0.25 {
                return -1.0;
            }
            let torn = layered(u * 16.0 + x, v * 16.0 * tall + y, 16, 5, SEED + 48) - 0.5;
            (high.min(0.20) + 0.035 + torn * 0.20) * DEEP - haze * 34.0
        }
        Field::Cover | Field::Storm => {
            // Seen from below: rows closing up toward the horizon.
            let depth = 5.0 * v / (1.22 - v);
            let bend = layered(u * 5.0, depth * 0.8, 5, 3, SEED + 20) - 0.5;
            let (x, y) = (u * 7.0 + bend * 1.3, depth + bend * 0.9);
            let big = layered(x, y, 7, 3, SEED + 21);
            let roll = noise(x * 2.0 + bend, y * 2.0, 14, SEED + 25);
            // The far rows run together instead of ending in thin lines.
            0.25 + ((big - 0.5) * 1.7 + (roll - 0.5) * 0.22) * (1.0 - smooth(0.35, 0.85, v) * 0.8)
        }
        Field::Wisps => {
            let bend = layered(u * 3.0, v * 2.0, 3, 2, SEED + 30) - 0.5;
            let fall = (u * std::f32::consts::TAU).sin() * 1.1;
            let streak = layered(u * 5.0 + bend * 0.5, v * 15.0 + bend * 3.6 + fall, 5, 4, SEED + 31);
            let place = layered(u * 4.0 + 0.3, v * 2.5, 4, 3, SEED + 38);
            smooth(0.42, 0.80, streak) * smooth(0.40, 0.66, place) * smooth(0.0, 0.12, v) * (1.0 - smooth(0.60, 1.0, v))
        }
        Field::Mist => {
            let bend = layered(u * 4.0, v * 2.0, 4, 3, SEED + 50) - 0.5;
            let bank = layered(u * 4.0 + bend * 0.6, v * 5.0 + bend * 1.1, 4, 5, SEED + 51);
            smooth(0.28, 0.80, bank) * smooth(0.02, 0.35, v) * (1.0 - smooth(0.80, 1.0, v))
        }
    }
}

/// How much of the light (`0..1`) and how opaque the field is at a texel.
fn shine(field: Field, at: &impl Fn(f32, f32) -> f32, x: f32, y: f32) -> (f32, f32) {
    let here = at(x, y);
    let v = y / FIELD_H as f32;
    // Toward the light: up, and to the reading end.
    let slope = |reach: f32| (at(x + reach * 0.62, y - reach * 0.78) - at(x - reach * 0.62, y + reach * 0.78)) / reach;
    match field {
        Field::Heaps => {
            if here <= 0.0 {
                return (1.0, 0.0);
            }
            // What lies between here and the light takes some of it away.
            let over: f32 = [3.0f32, 7.0, 12.0, 18.0].iter().map(|reach| at(x + reach * 0.5, y - reach * 0.86).max(0.0)).sum();
            let light = 0.34 + 0.66 * (-over * 0.017).exp();
            (light, 1.0 - (-here * here * 0.022 - here * 0.05).exp())
        }
        Field::Cover | Field::Storm => {
            let storm = field == Field::Storm;
            // Thin places glow, thick ones are dark bellies.
            let light = 0.52 - here * if storm { 0.62 } else { 0.50 } + slope(4.0) * 1.0 + slope(10.0) * 2.2 + (v - 0.35) * 0.35;
            let end = if storm { 0.70 } else { 0.78 } + (here - 0.25) * 0.20;
            let gaps = if storm { 1.0 } else { smooth(-0.75, -0.05, here) };
            (light, gaps * (1.0 - smooth(end - 0.38, end, v)))
        }
        Field::Wisps => (0.8, here * 0.75),
        Field::Mist => (0.55 + slope(6.0) * 5.0 + here * 0.3, 1.0 - (-here * 1.3).exp()),
    }
}

/// The cloud field in light of color `lit` from the upper end (the reading
/// end: `mirrored` turns it for right to left), `shade` where none arrives.
pub(super) fn clouds(field: Field, lit: Rgb, shade: Rgb, mirrored: bool) -> Bitmap {
    let mut surface = vec![0.0f32; FIELD_W * FIELD_H];
    for (y, row) in surface.as_chunks_mut::<FIELD_W>().0.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = relief(field, x as f32 / FIELD_W as f32, y as f32 / FIELD_H as f32);
        }
    }
    // Between texels too, or slopes come out in steps.
    let at = |x: f32, y: f32| {
        let (x, y) = (x.rem_euclid(FIELD_W as f32), y.clamp(0.0, (FIELD_H - 1) as f32));
        let (x0, y0) = (x as usize % FIELD_W, y as usize);
        let (x1, y1) = ((x0 + 1) % FIELD_W, (y0 + 1).min(FIELD_H - 1));
        let (fx, fy) = (x.fract(), y.fract());
        let cell = |x: usize, y: usize| surface[y * FIELD_W + x];
        mix(mix(cell(x0, y0), cell(x1, y0), fx), mix(cell(x0, y1), cell(x1, y1), fx), fy)
    };
    let (w, h) = (FIELD_W + FIELD_EDGE * 2, FIELD_H + FIELD_EDGE * 2);
    let mut bgra = vec![0u8; w * h * 4];
    for (y, row) in bgra.chunks_mut(w * 4).enumerate() {
        let fy = y.saturating_sub(FIELD_EDGE).min(FIELD_H - 1);
        for (x, texel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let fx = (x + FIELD_W - FIELD_EDGE) % FIELD_W;
            let fx = if mirrored { FIELD_W - 1 - fx } else { fx };
            let (light, alpha) = shine(field, &at, fx as f32, fy as f32);
            let grain = (hash(fx as i32, fy as i32, 5) - 0.5) / 255.0;
            for (channel, index) in [(2usize, 0usize), (1, 1), (0, 2)] {
                texel[index] = ((mix(shade[channel], lit[channel], light.clamp(0.0, 1.0)) + grain).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            texel[3] = ((alpha + if alpha > 0.0 { grain } else { 0.0 }).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Bitmap { width: w as u32, height: h as u32, bgra }
}

/// A `size` texels square picture; `at` gives color and alpha for a point in
/// `-1..1` each way.
fn sprite(width: usize, height: usize, at: impl Fn(f32, f32) -> (Rgb, f32)) -> Bitmap {
    let mut bgra = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (color, alpha) = at((x as f32 + 0.5) / width as f32 * 2.0 - 1.0, (y as f32 + 0.5) / height as f32 * 2.0 - 1.0);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            bgra.extend([byte(color[2]), byte(color[1]), byte(color[0]), byte(alpha)]);
        }
    }
    Bitmap { width: width as u32, height: height as u32, bgra }
}

/// Light around a bright thing: strong near the middle, reaching far.
pub(super) fn glow(color: Rgb) -> Bitmap {
    sprite(64, 64, |x, y| {
        let r = x.hypot(y).min(1.0);
        (color, (0.55 * (-r * r * 18.0).exp() + 0.45 * (-r * 4.2).exp()) * (1.0 - smooth(0.6, 1.0, r)))
    })
}

/// Uneven sunbeams, fading outward.
pub(super) fn beams(color: Rgb) -> Bitmap {
    sprite(128, 128, |x, y| {
        let r = x.hypot(y).min(1.0);
        let turn = (y.atan2(x) / std::f32::consts::TAU).rem_euclid(1.0);
        let ray = noise(turn * 26.0, 0.5, 26, 71) * 0.6 + noise(turn * 60.0, 3.5, 60, 73) * 0.4;
        (color, smooth(0.42, 0.85, ray) * smooth(0.10, 0.24, r) * (1.0 - smooth(0.24, 1.0, r)).powi(2) * 0.8)
    })
}

/// A falling drop as the eye keeps it: a thin streak leaning `slant` wide
/// per tall, brighter toward its lower end.
pub(super) fn streak(color: Rgb, slant: f32) -> Bitmap {
    const W: usize = 24;
    const H: usize = 72;
    /// Half the streak's width in texels at its head.
    const HALF: f32 = 1.5;
    sprite(W, H, |x, y| {
        let along = (y + 1.0) / 2.0;
        let lean = slant * H as f32 / 2.0;
        let off = (x * W as f32 / 2.0 + y * lean).abs() / slant.hypot(1.0);
        let half = HALF * mix(0.45, 1.0, along);
        (color, (1.0 - smooth(half - 0.5, half + 0.9, off)) * along.powf(0.9) * (1.0 - smooth(0.94, 1.0, along)))
    })
}

/// A snowflake out of focus: a bright middle in a soft, uneven disc.
pub(super) fn flake(color: Rgb) -> Bitmap {
    sprite(32, 32, |x, y| {
        let r = x.hypot(y);
        let uneven = (y.atan2(x) * 3.0).cos() * 0.05 + (y.atan2(x) * 5.0 + 1.0).cos() * 0.03;
        (color, (1.0 - smooth(0.30, 0.92 + uneven, r)) * mix(0.75, 1.0, (-r * r * 6.0).exp()))
    })
}

/// The moon, `lit` of its face toward the lower start, the rest in
/// earthlight.
pub(super) fn moon() -> Bitmap {
    const EARTHLIGHT: f32 = 0.075;
    sprite(112, 112, |x, y| {
        let r2 = x * x + y * y;
        let r = r2.sqrt();
        let z = (1.0 - r2.min(1.0)).sqrt();
        // Its dark plains, then craters: a lit far wall, a shaded near one.
        let plains = smooth(0.46, 0.66, layered(x * 1.7 + 4.0, y * 1.7 + 4.0, 64, 4, 90));
        let mut ground = mix(0.97, 0.66, plains) + (layered(x * 9.0 + 20.0, y * 9.0 + 20.0, 64, 3, 95) - 0.5) * 0.16;
        for i in 0..16 {
            let (cx, cy) = (hash(i, 1, 97) * 1.7 - 0.85, hash(i, 2, 97) * 1.7 - 0.85);
            let size = 0.04 + hash(i, 3, 97).powi(2) * 0.11;
            let (dx, dy) = ((x - cx) / size, (y - cy) / size);
            let d = dx.hypot(dy);
            if d < 1.25 {
                ground += (dx * 0.75 - dy * 0.6) * 0.13 * (1.0 - smooth(0.75, 1.25, d));
            }
        }
        let sun = (x * -0.78 + y * 0.36 + z * 0.30).max(0.0);
        let light = mix(EARTHLIGHT, 1.06, smooth(0.0, 0.42, sun)) * ground;
        // The sky's own light lies over the dark side.
        ([light, light * 0.965, light * 0.89], (1.0 - smooth(0.95, 0.985, r)) * mix(0.14, 1.0, smooth(0.0, 0.10, sun)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(b: &Bitmap, x: usize, y: usize) -> u8 {
        b.bgra[(y * b.width as usize + x) * 4 + 3]
    }

    #[test]
    fn a_field_goes_on_across_its_own_seam() {
        for field in [Field::Heaps, Field::Cover, Field::Storm, Field::Wisps, Field::Mist] {
            for mirrored in [false, true] {
                let b = clouds(field, [1.0; 3], [0.3; 3], mirrored);
                let (w, h) = (b.width as usize, b.height as usize);
                assert_eq!((w, h), (FIELD_W + 2, FIELD_H + 2));
                let mut step = 0;
                for y in 1..h - 1 {
                    assert_eq!(alpha(&b, 0, y), alpha(&b, w - 2, y), "{field:?}: the border holds the other end");
                    assert_eq!(alpha(&b, w - 1, y), alpha(&b, 1, y));
                    step = step.max(alpha(&b, 1, y).abs_diff(alpha(&b, w - 2, y)));
                }
                assert!(step < 110, "{field:?}: a cut of {step} at the seam");
                assert!(b.bgra.iter().skip(3).step_by(4).any(|a| *a > 60), "{field:?} is empty");
            }
        }
    }

    #[test]
    fn small_pictures_end_before_their_edges() {
        for (name, b) in [("glow", glow([1.0; 3])), ("beams", beams([1.0; 3])), ("streak", streak([1.0; 3], 0.25)), ("flake", flake([1.0; 3])), ("moon", moon())] {
            let (w, h) = (b.width as usize, b.height as usize);
            assert_eq!(b.bgra.len(), w * h * 4);
            let edge = (0..w).flat_map(|x| [(x, 0), (x, h - 1)]).chain((0..h).flat_map(|y| [(0, y), (w - 1, y)])).map(|(x, y)| alpha(&b, x, y)).max();
            assert!(edge.unwrap_or(255) < 26, "{name} is cut off: {edge:?}");
            assert!((0..w * h).any(|i| b.bgra[i * 4 + 3] > 90), "{name} can be seen");
        }
    }
}
