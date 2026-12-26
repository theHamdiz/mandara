//! Procedural demo images: mesh-gradient and layered-landscape wallpapers.
//! Deterministic (seeded grain), rendered row-parallel.

use image::{Rgb, RgbImage};

/// Linear RGB-ish working color, 0–255 per channel.
pub type Color = [f32; 3];

/// Standard deviation of the anti-banding grain, in 8-bit steps.
const GRAIN: f32 = 1.2;
/// Radius of a landscape's sun glow (fraction of the height).
const GLOW_RADIUS: f32 = 0.22;
/// How strongly the sun glow tints the sky.
const GLOW_STRENGTH: f32 = 0.8;
/// How much a ridge darkens with depth below its crest.
const RIDGE_SHADE: f32 = 0.12;
/// Relative amplitude and frequency of a ridge's second harmonic.
const HARMONIC_AMP: f32 = 0.45;
const HARMONIC_FREQ: f32 = 2.3;
const HARMONIC_PHASE: f32 = 1.7;
/// Uniform samples summed per grain value (Irwin–Hall ≈ normal).
const GRAIN_SAMPLES: u32 = 4;

/// `#rrggbb` → color.
pub const fn hex(s: &str) -> Color {
    let b = s.as_bytes();
    const fn nib(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => 0,
        }
    }
    const fn ch(b: &[u8], i: usize) -> f32 {
        (nib(b[i]) * 16 + nib(b[i + 1])) as f32
    }
    [ch(b, 1), ch(b, 3), ch(b, 5)]
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn scale(c: Color, k: f32) -> Color {
    [c[0] * k, c[1] * k, c[2] * k]
}

/// SplitMix64 step.
fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Approximately standard-normal noise for a pixel.
fn grain(x: u32, y: u32, seed: u64) -> f32 {
    let mut h = splitmix(seed ^ (u64::from(y) << 32 | u64::from(x)));
    let mut sum = 0.0;
    for _ in 0..GRAIN_SAMPLES {
        h = splitmix(h);
        sum += (h >> 40) as f32 / (1u64 << 24) as f32;
    }
    // Irwin–Hall: mean n/2, variance n/12.
    (sum - GRAIN_SAMPLES as f32 / 2.0) * (12.0 / GRAIN_SAMPLES as f32).sqrt()
}

/// Renders `f(u, v)` (normalized coordinates) plus grain into an image,
/// rows split across threads.
fn render(width: u32, height: u32, seed: u64, f: impl Fn(f32, f32) -> Color + Sync) -> RgbImage {
    let mut img = RgbImage::new(width, height);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let row_bytes = width as usize * 3;
    let rows_per = (height as usize).div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (chunk_i, chunk) in img.chunks_mut(rows_per * row_bytes).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (r, row) in chunk.chunks_mut(row_bytes).enumerate() {
                    let y = (chunk_i * rows_per + r) as u32;
                    let v = y as f32 / height as f32;
                    for (x, px) in row.chunks_mut(3).enumerate() {
                        let x = x as u32;
                        let c = f(x as f32 / width as f32, v);
                        let n = grain(x, y, seed) * GRAIN;
                        for i in 0..3 {
                            px[i] = (c[i] + n).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            });
        }
    });
    img
}

/// A soft color blob of a mesh gradient.
pub struct Blob {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub color: Color,
    pub alpha: f32,
}

/// A mesh gradient: a base color with gaussian blobs blended over it.
pub fn mesh(width: u32, height: u32, base: Color, blobs: &[Blob], seed: u64) -> RgbImage {
    let aspect = width as f32 / height as f32;
    render(width, height, seed, |u, v| {
        let mut c = base;
        for b in blobs {
            let d2 = ((u - b.x) * aspect).powi(2) + (v - b.y).powi(2);
            let w = b.alpha * (-d2 / (2.0 * b.radius * b.radius)).exp();
            c = mix(c, b.color, w);
        }
        c
    })
}

/// One ridge of a landscape: a crest line `base + amp·sin(…)` filled below.
pub struct Ridge {
    pub base: f32,
    pub amp: f32,
    pub freq: f32,
    pub phase: f32,
    pub color: Color,
}

/// A sky gradient with a sun glow and ridges in front.
pub fn landscape(width: u32, height: u32, sky: (Color, Color), sun: Color, sun_at: (f32, f32), ridges: &[Ridge], seed: u64) -> RgbImage {
    let aspect = width as f32 / height as f32;
    let tau = std::f32::consts::TAU;
    render(width, height, seed, |u, v| {
        let mut c = mix(sky.0, sky.1, v);
        let d = ((u - sun_at.0) * aspect).hypot(v - sun_at.1) / GLOW_RADIUS;
        c = mix(c, sun, (-d * d).exp() * GLOW_STRENGTH);
        for r in ridges {
            let crest = r.base + r.amp * (u * r.freq * tau + r.phase).sin() + r.amp * HARMONIC_AMP * (u * r.freq * HARMONIC_FREQ * tau + r.phase * HARMONIC_PHASE).sin();
            if v > crest {
                c = scale(r.color, 1.0 - RIDGE_SHADE * (v - crest).clamp(0.0, 1.0));
            }
        }
        c
    })
}

/// A solid image (matte backgrounds).
pub fn solid(width: u32, height: u32, value: u8) -> RgbImage {
    RgbImage::from_pixel(width, height, Rgb([value; 3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex() {
        assert_eq!(hex("#04111f"), [4.0, 17.0, 31.0]);
        assert_eq!(hex("#FFFFFF"), [255.0, 255.0, 255.0]);
    }

    #[test]
    fn grain_is_roughly_standard_normal() {
        let n = 20_000u32;
        let samples: Vec<f32> = (0..n).map(|i| grain(i, i / 7, 3)).collect();
        let mean = samples.iter().sum::<f32>() / n as f32;
        let var = samples.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / n as f32;
        assert!(mean.abs() < 0.05, "mean {mean}");
        assert!((var - 1.0).abs() < 0.1, "variance {var}");
    }

    #[test]
    fn images_are_deterministic_and_sized() {
        let blobs = [Blob { x: 0.3, y: 0.3, radius: 0.3, color: hex("#0d7a74"), alpha: 0.85 }];
        let a = mesh(64, 36, hex("#062a2c"), &blobs, 7);
        assert_eq!(a, mesh(64, 36, hex("#062a2c"), &blobs, 7));
        assert_eq!(a.dimensions(), (64, 36));
    }
}
