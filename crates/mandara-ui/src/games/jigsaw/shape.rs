//! The interlocking outlines: every inner edge gets its own knob, bulging
//! to one side or the other, a little off centre and a little larger or
//! smaller, from the puzzle's seed. Two neighbours share the edge, so they
//! fit exactly.

use tiny_skia::{Path, PathBuilder};

use super::super::rng::Rng;

/// How far a knob reaches out of its cell, in cells (with its largest size).
pub const REACH: f32 = 0.35;

/// A knob in cells: where its neck is on the edge, half the neck's width,
/// and the head's centre and radius above it. The head is wider than the
/// neck, so pieces lock.
const NECK: f32 = 0.062;
const NECK_H: f32 = 0.05;
const HEAD_H: f32 = 0.205;
const HEAD_R: f32 = 0.115;
/// The edge dips a little before the neck.
const DIP: f32 = 0.022;
/// How the edges differ: the knob's place along the edge, and its size.
const SHIFT: f32 = 0.055;
const SIZE: f32 = 0.08;
/// Control-point distance that makes a cubic a quarter circle.
const ROUND: f32 = 0.5523;

type Point = (f32, f32);
const POINTS: usize = 19;

/// One inner edge along its cell side, from 0 to 1, bulging to +y: a start
/// point and six cubics.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Edge([Point; POINTS]);

impl Edge {
    fn new(rng: &mut Rng) -> Self {
        /// Steps of a random share.
        const STEPS: u32 = 1 << 16;
        let mut spread = |by: f32| (rng.below(STEPS) as f32 / STEPS as f32 * 2.0 - 1.0) * by;
        let (c, k, dip) = (0.5 + spread(SHIFT), 1.0 + spread(SIZE), DIP + spread(DIP));
        let side = if spread(1.0) < 0.0 { -1.0 } else { 1.0 };
        let (n, nh, h, r) = (NECK * k, NECK_H * k, HEAD_H * k, HEAD_R * k);
        let left = [
            (0.0, 0.0),
            (c * 0.5, -dip),
            (c - n, -dip),
            (c - n, nh),
            (c - n, nh + (h - nh) * 0.45),
            (c - r, h - r * ROUND),
            (c - r, h),
            (c - r, h + r * ROUND),
            (c - r * ROUND, h + r),
            (c, h + r),
        ];
        let mut points = [(0.0, 0.0); POINTS];
        points[..left.len()].copy_from_slice(&left);
        for i in left.len()..POINTS {
            // The right half mirrors the left one around the knob.
            let (x, y) = left[POINTS - 1 - i];
            points[i] = (2.0 * c - x, y);
        }
        // It ends at the corner, wherever the knob is.
        points[POINTS - 2].0 = 1.0 - (1.0 - c) * 0.5;
        points[POINTS - 1].0 = 1.0;
        for p in &mut points {
            p.1 *= side;
        }
        Self(points)
    }

    fn reversed(mut self) -> Self {
        self.0.reverse();
        self
    }
}

/// The outlines of a grid's pieces.
pub struct Cut {
    cols: usize,
    rows: usize,
    /// Between a piece and the one below it, and the one to its right.
    below: Vec<Edge>,
    right: Vec<Edge>,
}

impl Cut {
    pub fn new(cols: u8, rows: u8, seed: u64) -> Self {
        /// Keeps the outlines' stream apart from the shuffle's.
        const STREAM: u64 = 0x4A49_4753_4157;
        let mut rng = Rng::new(seed ^ STREAM);
        let (cols, rows) = (usize::from(cols), usize::from(rows));
        let mut edges = |n: usize| (0..n).map(|_| Edge::new(&mut rng)).collect();
        Self { cols, rows, below: edges(cols * (rows - 1)), right: edges((cols - 1) * rows) }
    }

    /// Every inner edge once, for cells `cell` long: the seams of the whole
    /// picture, without a frame around it.
    pub fn seams(&self, cell: f32) -> Option<Path> {
        let mut path = PathBuilder::new();
        let mut draw = |edge: &Edge, place: &dyn Fn(Point) -> Point| {
            let at = |p: Point| {
                let (x, y) = place(p);
                (x * cell, y * cell)
            };
            let start = at(edge.0[0]);
            path.move_to(start.0, start.1);
            for s in edge.0[1..].as_chunks::<3>().0 {
                let [a, b, e] = s.map(at);
                path.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
            }
        };
        for (i, edge) in self.below.iter().enumerate() {
            let (c, r) = ((i % self.cols) as f32, (i / self.cols + 1) as f32);
            draw(edge, &|(a, d)| (c + a, r + d));
        }
        for (i, edge) in self.right.iter().enumerate() {
            let (c, r) = ((i % (self.cols - 1) + 1) as f32, (i / (self.cols - 1)) as f32);
            draw(edge, &|(a, d)| (c + d, r + a));
        }
        path.finish()
    }

    /// A piece's outline, its cell's side `cell` long and its cell's corner
    /// at `origin`.
    pub fn outline(&self, piece: usize, cell: f32, origin: f32) -> Option<Path> {
        let (c, r) = (piece % self.cols, piece / self.cols);
        let mut path = PathBuilder::new();
        let at = |(x, y): Point| (origin + x * cell, origin + y * cell);
        let start = at((0.0, 0.0));
        path.move_to(start.0, start.1);
        let mut side = |edge: Option<Edge>, place: &dyn Fn(Point) -> Point, end: Point| match edge {
            None => {
                let e = at(end);
                path.line_to(e.0, e.1);
            }
            Some(edge) => {
                for s in edge.0[1..].as_chunks::<3>().0 {
                    let [a, b, e] = s.map(|p| at(place(p)));
                    path.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
                }
            }
        };
        let below = |r: usize| self.below[r * self.cols + c];
        let right = |c: usize| self.right[r * (self.cols - 1) + c];
        // Clockwise from the top-left corner.
        side((r > 0).then(|| below(r - 1)), &|(a, d)| (a, d), (1.0, 0.0));
        side((c + 1 < self.cols).then(|| right(c)), &|(a, d)| (1.0 + d, a), (1.0, 1.0));
        side((r + 1 < self.rows).then(|| below(r).reversed()), &|(a, d)| (a, 1.0 + d), (0.0, 1.0));
        side((c > 0).then(|| right(c - 1).reversed()), &|(a, d)| (d, a), (0.0, 0.0));
        path.close();
        path.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{FillRule, Mask, Transform};

    /// Every pixel of the picture belongs to exactly one piece: the masks
    /// of all pieces, laid where they belong, add up to one everywhere.
    #[test]
    fn the_pieces_cover_the_picture_without_gaps_or_overlaps() {
        const CELL: usize = 48;
        const M: usize = 20;
        let (cols, rows) = (5usize, 4usize);
        for seed in 0..6 {
            let cut = Cut::new(cols as u8, rows as u8, seed);
            let (w, h) = (cols * CELL + 2 * M, rows * CELL + 2 * M);
            let mut sum = vec![0u32; w * h];
            for p in 0..cols * rows {
                let side = CELL + 2 * M;
                let mut mask = Mask::new(side as u32, side as u32).unwrap();
                mask.fill_path(&cut.outline(p, CELL as f32, M as f32).unwrap(), FillRule::Winding, true, Transform::identity());
                let (x0, y0) = (p % cols * CELL, p / cols * CELL);
                // Nothing reaches the edge of its box.
                assert!((0..side).all(|i| mask.data()[i] == 0 && mask.data()[i * side] == 0));
                for (i, v) in mask.data().iter().enumerate() {
                    sum[(y0 + i / side) * w + x0 + i % side] += u32::from(*v);
                }
            }
            for y in 0..h {
                for x in 0..w {
                    let inside = (M..w - M).contains(&x) && (M..h - M).contains(&y);
                    let v = sum[y * w + x];
                    assert!(if inside { (245..=265).contains(&v) } else { v == 0 }, "seed {seed}: {v} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn heads_are_wider_than_necks_and_stay_within_reach() {
        let mut rng = Rng::new(5);
        let mut sides = [false; 2];
        for _ in 0..500 {
            let e = Edge::new(&mut rng);
            let (neck, head) = (e.0[POINTS - 4].0 - e.0[3].0, e.0[12].0 - e.0[6].0);
            assert!(head > neck * 1.5, "{neck} {head}");
            let top = e.0.iter().map(|p| p.1.abs()).fold(0.0, f32::max);
            assert!(top <= REACH, "{top}");
            assert!(e.0.iter().all(|p| (0.0..=1.0).contains(&p.0)));
            sides[usize::from(e.0[9].1 > 0.0)] = true;
        }
        assert_eq!(sides, [true; 2], "knobs go both ways");
    }

    #[test]
    fn a_seed_cuts_one_way() {
        assert_eq!(Cut::new(6, 4, 9).below, Cut::new(6, 4, 9).below);
        assert_ne!(Cut::new(6, 4, 9).below, Cut::new(6, 4, 10).below);
    }
}
