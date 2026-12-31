//! The two image operations the engine takes from geometry: border following
//! for the detector's text regions, and the bicubic perspective warp that
//! turns a tilted region upright.
//!
//! Mandara patch 3. Taken from `imageproc` 0.27 (MIT, Copyright (c) 2015
//! PistonDevelopers; its license is in LICENSE-MIT-imageproc), reduced to the pixel types and options the engine uses,
//! so `imageproc` with its linear algebra, random numbers and drawing is not
//! linked. The projection's 8 × 8 system is solved by elimination instead of
//! a singular value decomposition.

use image::{GrayImage, Rgb, RgbImage};

/// The eight neighbours of a pixel, clockwise from the west.
const AROUND: [Point; 8] = [
    Point { x: -1, y: 0 },
    Point { x: -1, y: -1 },
    Point { x: 0, y: -1 },
    Point { x: 1, y: -1 },
    Point { x: 1, y: 0 },
    Point { x: 1, y: 1 },
    Point { x: 0, y: 1 },
    Point { x: -1, y: 1 },
];

/// Where the east neighbour is in [`AROUND`].
const EAST: usize = 4;

/// A pixel's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    fn step(self, direction: usize) -> Self {
        Self::new(self.x + AROUND[direction].x, self.y + AROUND[direction].y)
    }

    /// The direction of the neighbour `to`.
    fn towards(self, to: Self) -> usize {
        let (x, y) = (to.x - self.x, to.y - self.y);
        AROUND.iter().position(|d| d.x == x && d.y == y).unwrap_or(0)
    }
}

/// Whether a border surrounds a region or a hole in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderType {
    Outer,
    Hole,
}

/// A border of an 8-connected region; all its points lie in the region.
#[derive(Debug, Clone)]
pub struct Contour {
    pub points: Vec<Point>,
    pub border_type: BorderType,
}

impl Contour {
    pub fn new(points: Vec<Point>, border_type: BorderType) -> Self {
        Self { points, border_type }
    }
}

/// Every border of the regions of non-zero pixels, by Suzuki and Abe's border
/// following (Topological Structural Analysis of Digitized Binary Images).
pub fn find_contours(image: &GrayImage) -> Vec<Contour> {
    let (width, height) = (image.width() as i32, image.height() as i32);
    let at = |p: Point| p.x as usize + width as usize * p.y as usize;
    let mut marks: Vec<i32> = image.as_raw().iter().map(|&v| i32::from(v > 0)).collect();
    let set = |marks: &[i32], p: Point| (0..width).contains(&p.x) && (0..height).contains(&p.y) && marks[at(p)] != 0;
    let mut contours = Vec::new();
    let mut border = 1;
    for y in 0..height {
        for x in 0..width {
            let start = Point::new(x, y);
            let mark = marks[at(start)];
            if mark == 0 {
                continue;
            }
            let (outside, border_type) = if mark == 1 && x > 0 && marks[at(start) - 1] == 0 {
                (Point::new(x - 1, y), BorderType::Outer)
            } else if mark > 0 && x + 1 < width && marks[at(start) + 1] == 0 {
                (Point::new(x + 1, y), BorderType::Hole)
            } else {
                continue;
            };
            border += 1;
            let mut points = Vec::new();
            let from = start.towards(outside);
            let first = (0..8).map(|i| start.step((from + i) % 8)).find(|&p| set(&marks, p));
            let Some(first) = first else {
                points.push(start);
                marks[at(start)] = -border;
                contours.push(Contour::new(points, border_type));
                continue;
            };
            let (mut previous, mut here) = (first, start);
            loop {
                points.push(here);
                // Counter-clockwise from the pixel before `previous`; a step
                // over the empty east neighbour marks a right edge.
                let back = here.towards(previous);
                let mut right_edge = false;
                let mut next = previous;
                for i in 1..=8 {
                    let direction = (back + 8 - i) % 8;
                    let candidate = here.step(direction);
                    if set(&marks, candidate) {
                        next = candidate;
                        break;
                    }
                    right_edge |= direction == EAST;
                }
                if here.x + 1 == width || right_edge {
                    marks[at(here)] = -border;
                } else if marks[at(here)] == 1 {
                    marks[at(here)] = border;
                }
                if next == start && here == first {
                    break;
                }
                previous = here;
                here = next;
            }
            contours.push(Contour::new(points, border_type));
        }
    }
    contours
}

/// A perspective transform, row by row; the last entry is 1.
#[derive(Debug, Clone, Copy)]
pub struct Projection([f32; 9]);

/// Below this a determinant, or the perspective part of a transform, is zero.
const NOTHING: f32 = 1e-10;

impl Projection {
    /// The transform that takes each point of `from` to its partner in `to`,
    /// or `None` when three of them lie on a line.
    pub fn from_control_points(from: [(f32, f32); 4], to: [(f32, f32); 4]) -> Option<Self> {
        let mut rows = [[0.0f64; 9]; 8];
        for (i, (&(xf, yf), &(x, y))) in from.iter().zip(&to).enumerate() {
            let [xf, yf, x, y] = [xf, yf, x, y].map(f64::from);
            rows[2 * i] = [0.0, 0.0, 0.0, -xf, -yf, -1.0, y * xf, y * yf, -y];
            rows[2 * i + 1] = [xf, yf, 1.0, 0.0, 0.0, 0.0, -x * xf, -x * yf, x];
        }
        let h = solve(rows)?;
        let transform = Self(std::array::from_fn(|i| h.get(i).map_or(1.0, |v| *v as f32)));
        transform.inverse().map(|_| transform)
    }

    pub fn inverse(&self) -> Option<Self> {
        let [a, b, c, d, e, f, g, h, i] = self.0;
        let (m0, m1, m2) = (e * i - f * h, d * i - f * g, d * h - e * g);
        let det = a * m0 - b * m1 + c * m2;
        if det.abs() < NOTHING {
            return None;
        }
        let inverse = [
            m0 / det,
            -(b * i - c * h) / det,
            (b * f - c * e) / det,
            -m1 / det,
            (a * i - c * g) / det,
            -(a * f - c * d) / det,
            m2 / det,
            -(a * h - b * g) / det,
            (a * e - b * d) / det,
        ];
        let last = inverse[8];
        Some(Self(std::array::from_fn(|n| if n == 8 { 1.0 } else { inverse[n] / last })))
    }

    fn has_perspective(&self) -> bool {
        self.0[6].abs() >= NOTHING || self.0[7].abs() >= NOTHING
    }

    fn map(&self, x: f32, y: f32, perspective: bool) -> (f32, f32) {
        let t = &self.0;
        let (px, py) = (t[0] * x + t[1] * y + t[2], t[3] * x + t[4] * y + t[5]);
        if perspective {
            let d = t[6] * x + t[7] * y + t[8];
            (px / d, py / d)
        } else {
            (px, py)
        }
    }
}

/// Solves 8 equations in 8 unknowns (the last column is the right side) by
/// Gaussian elimination, the largest pivot first.
fn solve(mut rows: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    let largest = rows.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
    for column in 0..8 {
        let pivot = (column..8).max_by(|&a, &b| rows[a][column].abs().total_cmp(&rows[b][column].abs()))?;
        rows.swap(column, pivot);
        let lead = rows[column];
        if lead[column].abs() <= largest * f64::EPSILON {
            return None;
        }
        for row in rows.iter_mut().skip(column + 1) {
            let factor = row[column] / lead[column];
            for (value, above) in row.iter_mut().zip(&lead).skip(column) {
                *value -= factor * above;
            }
        }
    }
    let mut out = [0.0; 8];
    for row in (0..8).rev() {
        let known: f64 = (row + 1..8).map(|c| rows[row][c] * out[c]).sum();
        out[row] = (rows[row][8] - known) / rows[row][row];
    }
    Some(out)
}

/// Fills `out` with `image` moved by `projection`, bicubically, black outside
/// the image.
pub fn warp_into(image: &RgbImage, projection: &Projection, out: &mut RgbImage) {
    let Some(back) = projection.inverse() else { return };
    let width = out.width() as usize;
    if width == 0 {
        return;
    }
    let perspective = back.has_perspective();
    let row = |(y, row): (usize, &mut [u8])| {
        for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
            let (px, py) = back.map(x as f32, y as f32, perspective);
            pixel.copy_from_slice(&bicubic(image, px, py).0);
        }
    };
    let pixels: &mut [u8] = out;
    #[cfg(feature = "multithread")]
    {
        use rayon::prelude::*;
        pixels.par_chunks_mut(width * 3).enumerate().for_each(row);
    }
    #[cfg(not(feature = "multithread"))]
    pixels.chunks_mut(width * 3).enumerate().for_each(row);
}

fn pixel(image: &RgbImage, x: i64, y: i64) -> Rgb<u8> {
    if x >= 0 && y >= 0 && x < i64::from(image.width()) && y < i64::from(image.height()) {
        *image.get_pixel(x as u32, y as u32)
    } else {
        Rgb([0, 0, 0])
    }
}

fn blend(p: [Rgb<u8>; 4], x: f32) -> Rgb<u8> {
    Rgb(std::array::from_fn(|i| {
        let [p0, p1, p2, p3] = p.map(|p| f32::from(p.0[i]));
        let value = p1 + 0.5 * x * (p2 - p0 + x * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + x * (3.0 * (p1 - p2) + p3 - p0)));
        value.clamp(0.0, 255.0) as u8
    }))
}

fn bicubic(image: &RgbImage, x: f32, y: f32) -> Rgb<u8> {
    let (left, top) = (x.floor() as i64 - 1, y.floor() as i64 - 1);
    let (dx, dy) = (x - (left as f32 + 1.0), y - (top as f32 + 1.0));
    let rows = std::array::from_fn(|j| blend(std::array::from_fn(|i| pixel(image, left.saturating_add(i as i64), top.saturating_add(j as i64))), dx));
    blend(rows, dy)
}
