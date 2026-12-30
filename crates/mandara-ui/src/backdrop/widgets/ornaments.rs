//! The ornaments among the desktop decorations: compositions drawn from a
//! few numbers (a size, a count, a line width and a seed), so they are sharp
//! at every size and take the theme's own colours. Each is one widget, and so
//! one plane, whatever it is made of.
//!
//! Everything lies inside the `w × h` box, and the box is what the widget
//! measures: an ornament stays centred on what it frames.

use std::f32::consts::{PI, TAU};

use mandara_config::desktop_widgets::DecorShape;

use super::layout::{InkRole, Mark, MarkKind};

type Pt = (f32, f32);

/// SplitMix64: a seed's numbers are the same on every machine.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// `0.0..1.0`
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn within(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// How far out the open middle of a round ornament reaches (fraction of its
/// radius): room for a clock.
const OPEN: f32 = 0.56;
/// The golden angle, which spaces a sunflower's seeds.
const GOLDEN_ANGLE: f32 = 2.399_963_1;
/// Points a curve is cut into.
const CURVE: usize = 48;
/// The widest line, as a fraction of the box's shorter side: thicker ones
/// would leave no shape and reach out of the box.
const WIDEST_LINE: f32 = 1.0 / 8.0;

// How strong the parts are against each other. They are fixed: an ornament
// is one drawing with one opacity to set, and stays behind what it frames.

/// The circles that hold a figure together.
const CIRCLE: f32 = 0.6;
/// How much the outermost ring has faded.
const RING_FADE: f32 = 0.75;
/// The innermost orbit, how much the outermost has faded, and a planet's
/// own ring.
const ORBIT: f32 = 0.55;
const ORBIT_FADE: f32 = 0.25;
const PLANET_RING: f32 = 0.7;
/// Petals and leaves, which lie over each other.
const PETAL: f32 = 0.85;
/// The dry bristles at a brush stroke's end.
const BRISTLE: f32 = 0.55;
/// A grid's strong lines and the ones between.
const GRID_MAJOR: f32 = 0.7;
const GRID_MINOR: f32 = 0.28;
/// The lines between a constellation's stars.
const STAR_LINE: f32 = 0.5;

/// The marks of `shape` in a `w × h` box, `line` px wide where it has lines.
pub fn marks(shape: DecorShape, (w, h): (f32, f32), line: f32, count: usize, seed: u32) -> Vec<Mark> {
    let mut dice = Dice(u64::from(seed).wrapping_mul(0xd6e8_feb8_6659_fd93));
    let c = (w / 2.0, h / 2.0);
    let r = w.min(h) / 2.0;
    let line = line.min(w.min(h) * WIDEST_LINE);
    // What holds the box open where nothing is painted.
    let mut out = vec![Mark::new(MarkKind::Rect { x: 0.0, y: 0.0, w, h, radius: 0.0, width: 0.0 }, InkRole::Fg).dim(0.0).flat()];
    match shape {
        DecorShape::Rays => rays(&mut out, c, r, count),
        DecorShape::Rings => rings(&mut out, c, r - line / 2.0, line, count),
        DecorShape::Orbits => orbits(&mut out, c, r, line, count, &mut dice),
        DecorShape::Star => star(&mut out, c, r - line, line, count.max(5)),
        DecorShape::Rosette => rosette(&mut out, c, r - line / 2.0, line, count.max(3)),
        DecorShape::Arches => arches(&mut out, (w, h), line, count),
        DecorShape::Brush => brush(&mut out, c, r, line, &mut dice),
        DecorShape::Seeds => seeds(&mut out, c, r, count),
        DecorShape::Dots => dots(&mut out, (w, h), count.max(2)),
        DecorShape::Grid => grid(&mut out, (w, h), line, count),
        DecorShape::Tiles => tiles(&mut out, (w, h), count, &mut dice),
        DecorShape::Hills => hills(&mut out, (w, h), count, &mut dice),
        DecorShape::Skyline => skyline(&mut out, (w, h), count, &mut dice),
        DecorShape::Sprig => sprig(&mut out, (w, h), line, count, &mut dice),
        DecorShape::Constellation => constellation(&mut out, (w, h), line, count, &mut dice),
        DecorShape::Confetti => confetti(&mut out, (w, h), line, count, &mut dice),
        // Drawn by [`super::layout::decoration`].
        DecorShape::Text | DecorShape::Disc | DecorShape::Circle | DecorShape::Stripes | DecorShape::Waves | DecorShape::Rule | DecorShape::Frame | DecorShape::Tape => {}
    }
    out
}

fn polar(c: Pt, r: f32, angle: f32) -> Pt {
    (c.0 + r * angle.cos(), c.1 + r * angle.sin())
}

fn poly(pts: Vec<Pt>, ink: InkRole) -> Mark {
    Mark::new(MarkKind::Poly { pts }, ink)
}

fn disc(c: Pt, r: f32, ink: InkRole) -> Mark {
    Mark::new(MarkKind::Disc { c, r }, ink)
}

fn ring(c: Pt, r: f32, width: f32, ink: InkRole) -> Mark {
    Mark::new(MarkKind::Arc { c, r, width, start: 0.0, sweep: TAU }, ink)
}

fn segment(a: Pt, b: Pt, width: f32, ink: InkRole) -> Mark {
    Mark::new(MarkKind::Line { a, b, width }, ink)
}

fn rect(x: f32, y: f32, w: f32, h: f32, ink: InkRole) -> Mark {
    Mark::new(MarkKind::Rect { x, y, w, h, radius: 0.0, width: 0.0 }, ink)
}

/// Every `n`th part is in the accent.
fn every(i: usize, n: usize) -> InkRole {
    if i.is_multiple_of(n) { InkRole::Accent } else { InkRole::Fg }
}

/// Long and short wedges in turn.
fn rays(out: &mut Vec<Mark>, c: Pt, r: f32, count: usize) {
    let step = TAU / count as f32;
    for i in 0..count {
        let at = i as f32 * step - PI / 2.0;
        let long = i % 2 == 0;
        let (from, to, half) = (r * OPEN, if long { r } else { r * 0.8 }, step * 0.24);
        out.push(poly(vec![polar(c, from, at - half * 0.6), polar(c, to, at - half), polar(c, to, at + half), polar(c, from, at + half * 0.6)], if long { InkRole::Accent } else { InkRole::Fg }));
    }
}

fn rings(out: &mut Vec<Mark>, c: Pt, r: f32, line: f32, count: usize) {
    for i in 0..count {
        let far = if count > 1 { i as f32 / (count - 1) as f32 } else { 1.0 };
        out.push(ring(c, r * (OPEN + (1.0 - OPEN) * far), line, every(i, 3)).dim(1.0 - far * RING_FADE));
    }
}

fn orbits(out: &mut Vec<Mark>, c: Pt, r: f32, line: f32, count: usize, dice: &mut Dice) {
    /// A planet's ring, in planets.
    const RING_AT: f32 = 1.7;
    let largest = (r * 0.06).max(line * 2.0);
    // A planet with its ring is wider than one without.
    let edge = r - largest * RING_AT - line * 0.375;
    for i in 0..count {
        let far = if count > 1 { i as f32 / (count - 1) as f32 } else { 1.0 };
        let at = edge * (OPEN + (1.0 - OPEN) * far);
        out.push(ring(c, at, line, InkRole::Fg).dim(ORBIT - far * ORBIT_FADE));
        // The golden angle keeps the bodies apart, the seed turns them.
        let angle = i as f32 * GOLDEN_ANGLE + dice.within(0.0, 1.2);
        let size = largest * dice.within(0.35, 1.0);
        let body = polar(c, at, angle);
        out.push(disc(body, size, every(i, 2)));
        if i % 3 == 1 {
            out.push(ring(body, size * RING_AT, line * 0.75, every(i, 2)).dim(PLANET_RING));
        }
    }
}

/// `n` points on a circle, each joined to the one just short of the opposite
/// side, twice, with the small star turned by half a point.
fn star(out: &mut Vec<Mark>, c: Pt, r: f32, line: f32, n: usize) {
    let skip = ((n - 1) / 2).max(2);
    let chords = |out: &mut Vec<Mark>, r: f32, turn: f32, skip: usize, width: f32, ink: InkRole| {
        let at = |i: usize| polar(c, r, (i % n) as f32 / n as f32 * TAU - PI / 2.0 + turn);
        out.extend((0..n).map(|i| segment(at(i), at(i + skip), width, ink)));
    };
    out.push(ring(c, r, line, InkRole::Fg).dim(CIRCLE));
    // Close to the rim, so the middle stays open.
    let outer = (n / 4).clamp(2, skip);
    chords(out, r, 0.0, outer, line, InkRole::Accent);
    chords(out, r, PI / n as f32, outer, line * 0.6, InkRole::Fg);
    let inner = r * (outer as f32 * PI / n as f32).cos();
    out.push(ring(c, inner, line * 0.6, InkRole::Fg).dim(CIRCLE));
}

fn rosette(out: &mut Vec<Mark>, c: Pt, r: f32, line: f32, n: usize) {
    let petal = r / 2.0;
    for i in 0..n {
        out.push(ring(polar(c, petal, i as f32 / n as f32 * TAU - PI / 2.0), petal, line, every(i, 2)).dim(PETAL));
    }
    out.push(ring(c, r, line, InkRole::Fg).dim(CIRCLE));
}

/// Arches on straight legs, as tall as the box: an arcade of them in a wide
/// one.
fn arches(out: &mut Vec<Mark>, (w, h): Pt, line: f32, count: usize) {
    let bays = (w / (h * 2.0)).ceil().clamp(1.0, 24.0) as usize;
    let bay = w / bays as f32;
    for i in 0..bays {
        arch(out, i as f32 * bay, (bay, h), line, count);
    }
}

fn arch(out: &mut Vec<Mark>, left: f32, (w, h): Pt, line: f32, count: usize) {
    let outer = (w / 2.0).min(h - line / 2.0) - line / 2.0;
    let c = (left + w / 2.0, outer + line / 2.0);
    for i in 0..count {
        let r = outer * (1.0 - i as f32 / count as f32 * (1.0 - OPEN * 0.6));
        let mut pts: Vec<Pt> = (0..=CURVE).map(|i| polar(c, r, PI + PI * i as f32 / CURVE as f32)).collect();
        let foot = h - line / 2.0;
        if foot > c.1 {
            pts.insert(0, (c.0 - r, foot));
            pts.push((c.0 + r, foot));
        }
        out.push(Mark::new(MarkKind::Polyline { pts, width: line }, every(i, 2)));
    }
}

/// A stroke that starts full, thins out and leaves a gap; dry bristles run
/// along its end.
fn brush(out: &mut Vec<Mark>, c: Pt, r: f32, line: f32, dice: &mut Dice) {
    let start = dice.within(0.0, TAU);
    let sweep = TAU * dice.within(0.86, 0.95);
    let (p1, p2) = (dice.within(0.0, TAU), dice.within(0.0, TAU));
    let full = (line * 3.0).min(r * 0.4);
    let mid = r - full * 0.55 - r * 0.02;
    let steps = CURVE * 3;
    let (mut outer, mut inner) = (Vec::with_capacity(steps * 2 + 2), Vec::with_capacity(steps + 1));
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let at = start + sweep * t;
        // Round where the brush lands, thin where it leaves.
        let half = full / 2.0 * (t * 18.0).min(1.0).sqrt() * (1.0 - t * 0.82) * (1.0 + 0.10 * (t * 23.0 + p1).sin());
        let way = mid + r * 0.02 * (t * TAU + p2).sin();
        outer.push(polar(c, way + half, at));
        inner.push(polar(c, way - half, at));
    }
    outer.extend(inner.into_iter().rev());
    out.push(poly(outer, InkRole::Fg));
    for i in 0..5 {
        let from = start + sweep * dice.within(0.55, 0.8);
        let way = mid + full * (i as f32 / 4.0 - 0.5) * 0.8;
        out.push(Mark::new(MarkKind::Arc { c, r: way, width: full * 0.035, start: from, sweep: sweep * dice.within(0.08, 0.2) }, InkRole::Fg).dim(BRISTLE));
    }
}

fn seeds(out: &mut Vec<Mark>, c: Pt, r: f32, count: usize) {
    /// Turns of the spiral.
    const TURNS: usize = 12;
    let n = count * TURNS;
    let largest = r * 1.5 / (n as f32).sqrt();
    let edge = r - largest / 2.0;
    for i in 0..n {
        let far = OPEN + (1.0 - OPEN) * ((i as f32 + 0.5) / n as f32).sqrt();
        out.push(disc(polar(c, edge * far, i as f32 * GOLDEN_ANGLE), largest / 2.0 * (0.35 + 0.5 * far), every(i, 5)));
    }
}

/// Squares in `w × h`, about `count` across: how many, and their size.
fn squares((w, h): Pt, count: usize) -> (usize, f32) {
    /// A tall, narrow box would hold thousands of them.
    const MOST: f32 = 800.0;
    let count = count.min((MOST * w / h).sqrt() as usize).max((w / h).ceil() as usize);
    (count, w / count as f32)
}

fn dots(out: &mut Vec<Mark>, (w, h): Pt, count: usize) {
    let (count, slot) = squares((w, h), count);
    let rows = ((h / slot) as usize).clamp(1, 60);
    for y in 0..rows {
        let near = (y + 1) as f32 / rows as f32;
        for x in 0..count {
            // Every other row steps in by half a dot.
            let shift = if y % 2 == 1 { slot / 2.0 } else { 0.0 };
            let at = (x as f32 * slot + slot / 2.0 + shift, h - (rows - y) as f32 * slot + slot / 2.0);
            if at.0 + slot / 2.0 <= w + slot * 0.1 {
                out.push(disc(at, slot * 0.46 * near.powf(1.2), InkRole::Fg));
            }
        }
    }
}

fn grid(out: &mut Vec<Mark>, (w, h): Pt, line: f32, count: usize) {
    /// A stronger line at every so many squares.
    const MAJOR: usize = 4;
    /// The most rows, however tall and narrow the box is.
    const ROWS: f32 = 240.0;
    let slot = w / count as f32;
    let row = slot.max(h / ROWS);
    let line = line.min(slot / 2.0);
    let half = line / 2.0;
    let tone = |i: usize| if i.is_multiple_of(MAJOR) { GRID_MAJOR } else { GRID_MINOR };
    for i in 0..=count {
        let x = (i as f32 * slot).clamp(half, w - half);
        out.push(segment((x, half), (x, h - half), line, InkRole::Fg).dim(tone(i)));
    }
    let rows = (h / row) as usize;
    for i in 0..=rows {
        let y = (i as f32 * row).clamp(half, h - half);
        out.push(segment((half, y), (w - half, y), line, InkRole::Fg).dim(tone(i)));
    }
    // Registration marks where the strong lines meet.
    let arm = slot * 0.32;
    for x in (0..=count).step_by(MAJOR * 2).filter(|x| *x > 0 && *x < count) {
        for y in (0..=rows).step_by(MAJOR).filter(|y| *y > 0 && *y < rows) {
            let (x, y) = (x as f32 * slot, y as f32 * row);
            out.push(segment((x - arm, y), (x + arm, y), line * 1.8, InkRole::Accent));
            out.push(segment((x, y - arm), (x, y + arm), line * 1.8, InkRole::Accent));
        }
    }
}

/// A quarter, half or whole circle, a triangle or a pair of bars in each
/// tile; some stay empty.
fn tiles(out: &mut Vec<Mark>, (w, h): Pt, count: usize, dice: &mut Dice) {
    let (count, slot) = squares((w, h), count);
    let rows = ((h / slot) as usize).max(1);
    let top = (h - rows as f32 * slot).max(0.0) / 2.0;
    for y in 0..rows {
        for x in 0..count {
            let (kind, turn) = (dice.below(8), dice.below(4));
            let ink = if dice.below(3) == 0 { InkRole::Accent } else { InkRole::Fg };
            let shade = [1.0, 0.75, 0.5, 0.3][dice.below(4) as usize];
            let (x, y) = (x as f32 * slot, top + y as f32 * slot);
            let mid = (x + slot / 2.0, y + slot / 2.0);
            let corners = [(x, y), (x + slot, y), (x + slot, y + slot), (x, y + slot)];
            let corner = |i: u64| corners[((turn + i) % 4) as usize];
            match kind {
                0 | 1 => {
                    // From the corner, over the tile.
                    let from = turn as f32 * PI / 2.0;
                    let pts = std::iter::once(corner(0)).chain((0..=CURVE / 4).map(|i| polar(corner(0), slot, from + PI / 2.0 * i as f32 / (CURVE / 4) as f32)));
                    out.push(poly(pts.collect(), ink).dim(shade));
                }
                2 => {
                    let from = turn as f32 * PI / 2.0;
                    let edge = polar(mid, slot / 2.0, from + PI);
                    let pts = (0..=CURVE / 2).map(|i| polar(edge, slot / 2.0, from - PI / 2.0 + PI * i as f32 / (CURVE / 2) as f32));
                    out.push(poly(pts.collect(), ink).dim(shade));
                }
                3 => out.push(disc(mid, slot * 0.5, ink).dim(shade)),
                4 => out.push(poly(vec![corner(0), corner(1), corner(2)], ink).dim(shade)),
                5 => {
                    out.push(disc(mid, slot * 0.5, ink).dim(shade * 0.4));
                    out.push(disc(mid, slot * 0.24, ink));
                }
                6 => {
                    for i in 0..3 {
                        let step = slot / 5.0;
                        let at = step * (2 * i) as f32;
                        out.push(if turn % 2 == 0 { rect(x, y + at, slot, step, ink) } else { rect(x + at, y, step, slot, ink) }.dim(shade));
                    }
                }
                _ => {}
            }
        }
    }
}

fn hills(out: &mut Vec<Mark>, (w, h): Pt, count: usize, dice: &mut Dice) {
    let steps = CURVE * 2;
    let x = |s: usize| w * s as f32 / steps as f32;
    let ridges: Vec<Vec<f32>> = (0..count)
        .map(|i| {
            let near = (i + 1) as f32 / count as f32;
            let base = h * (0.38 + 0.46 * near * near.sqrt());
            let swing = h * (0.2 - 0.12 * near);
            let waves: [(f32, f32, f32); 3] = std::array::from_fn(|n| {
                let scale = (n + 1) as f32;
                (dice.within(0.6, 1.5) * scale, dice.within(0.0, TAU), dice.within(0.5, 1.0) / (scale * scale))
            });
            let lift = |t: f32| waves.iter().map(|(f, p, a)| (t * TAU * f + p).sin() * a).sum::<f32>();
            (0..=steps).map(|s| (base - swing * lift(s as f32 / steps as f32) / 1.5).clamp(0.0, h)).collect()
        })
        .collect();
    // From the nearest back: each range is seen down to the ones before it,
    // so their shades never add up.
    let mut seen = vec![h; steps + 1];
    let mut ranges = Vec::with_capacity(count);
    for (i, ridge) in ridges.iter().enumerate().rev() {
        let top: Vec<f32> = ridge.iter().zip(&seen).map(|(y, below)| y.min(*below)).collect();
        let mut pts: Vec<Pt> = top.iter().enumerate().map(|(s, y)| (x(s), *y)).collect();
        pts.extend(seen.iter().enumerate().rev().map(|(s, y)| (x(s), *y)));
        ranges.push(poly(pts, InkRole::Fg).dim(0.2 + 0.7 * (i + 1) as f32 / count as f32));
        seen = top;
    }
    // The sun, down to where the hills begin.
    let sun = (w * 0.06).min(h * 0.24);
    let at = (dice.within(0.2, 0.8) * steps as f32) as usize;
    let c = (x(at), (seen[at] - sun * dice.within(0.1, 0.7)).max(sun));
    let horizon = |px: f32| {
        let s = (px / w * steps as f32).clamp(0.0, steps as f32);
        let (a, t) = (s as usize, s.fract());
        seen[a] + (seen[(a + 1).min(steps)] - seen[a]) * t
    };
    let across = |i: usize| (i as f32 / CURVE as f32 * PI).cos();
    let rim = |i: usize, way: f32| (c.0 + sun * across(i), c.1 + way * sun * (1.0 - across(i).powi(2)).max(0.0).sqrt());
    let cut = |p: Pt| (p.0, p.1.min(horizon(p.0)));
    out.push(poly((0..=CURVE).map(|i| cut(rim(i, -1.0))).chain((0..=CURVE).rev().map(|i| cut(rim(i, 1.0)))).collect(), InkRole::Accent));
    out.extend(ranges.into_iter().rev());
}

fn skyline(out: &mut Vec<Mark>, (w, h): Pt, count: usize, dice: &mut Dice) {
    /// Widths before they are fitted to the box.
    const WIDTH: Pt = (0.6, 1.5);
    let widths: Vec<f32> = (0..count).map(|_| dice.within(WIDTH.0, WIDTH.1)).collect();
    let unit = w / widths.iter().sum::<f32>();
    let mut x = 0.0;
    for part in widths {
        let wide = part * unit;
        let tall = h * dice.within(0.3, 0.9);
        let y = h - tall;
        let shade = 0.55 + 0.4 * dice.unit();
        out.push(rect(x, y, wide, tall, InkRole::Fg).dim(shade));
        match dice.below(5) {
            // A dome, a gable, a mast.
            0 => out.push(Mark::new(MarkKind::Poly { pts: (0..=CURVE / 2).map(|i| polar((x + wide / 2.0, y), (wide / 2.0).min(y), PI + PI * i as f32 / (CURVE / 2) as f32)).collect() }, InkRole::Fg).dim(shade)),
            1 => out.push(poly(vec![(x, y), (x + wide / 2.0, (y - wide * 0.45).max(0.0)), (x + wide, y)], InkRole::Fg).dim(shade)),
            2 => out.push(rect(x + wide * 0.47, (y - h * 0.1).max(0.0), wide * 0.06, (h * 0.1).min(y), InkRole::Fg).dim(shade)),
            _ => {}
        }
        // Windows, a few of them lit.
        let pane = wide * 0.13;
        let step = pane * 2.1;
        let (cols, rows) = (((wide - pane) / step) as usize, (((tall - pane * 2.0) / step).max(0.0) as usize).min(14));
        let inset = (wide - (cols as f32 * step - (step - pane))) / 2.0;
        for row in 0..rows {
            for col in 0..cols {
                if dice.below(7) == 0 {
                    out.push(rect(x + inset + col as f32 * step, y + pane * 1.6 + row as f32 * step, pane, pane, InkRole::Accent));
                }
            }
        }
        x += wide;
    }
}

/// A curved stem from the bottom, leaves in pairs that get smaller upwards,
/// a bud at the tip.
fn sprig(out: &mut Vec<Mark>, (w, h): Pt, line: f32, count: usize, dice: &mut Dice) {
    let bend = w.min(h) * dice.within(0.10, 0.18) * if dice.below(2) == 0 { 1.0 } else { -1.0 };
    // (The bud and as much again below it, at most half the height.)
    let bud = (w * 0.045).max(line).min(w * 0.25).min(h * 0.25);
    let foot = h - line / 2.0;
    let stem = |t: f32| (w / 2.0 + bend * (t * PI * 1.1).sin(), foot - (foot - bud * 2.0) * t);
    out.push(Mark::new(MarkKind::Polyline { pts: (0..=CURVE).map(|i| stem(i as f32 / CURVE as f32)).collect(), width: line }, InkRole::Fg));
    let tip = stem(1.0);
    for i in 0..count {
        let t = 0.16 + 0.8 * i as f32 / count as f32;
        let (from, ahead) = (stem(t), stem((t + 0.05).min(1.0)));
        let along = (ahead.1 - from.1).atan2(ahead.0 - from.0);
        let len = ((w / 2.0 - bend.abs()) * 0.98).min(h * 0.4) * (1.0 - 0.55 * t);
        for side in [-1.0, 1.0] {
            let at = along + side * dice.within(0.75, 0.95);
            out.push(leaf((w, h), from, at, len, if (i + usize::from(side > 0.0)).is_multiple_of(4) { InkRole::Accent } else { InkRole::Fg }));
        }
    }
    out.push(disc((tip.0, tip.1), bud, InkRole::Accent));
}

/// A pointed leaf from `at`, `len` long or as much of it as the box has room
/// for.
fn leaf((w, h): Pt, at: Pt, angle: f32, len: f32, ink: InkRole) -> Mark {
    let (cos, sin) = (angle.cos(), angle.sin());
    let side = |way: f32| {
        (0..=CURVE / 4).map(move |i| {
            let t = i as f32 / (CURVE / 4) as f32;
            let out = way * len * 0.17 * (t * PI).sin() * (1.25 - 0.5 * t);
            (at.0 + t * len * cos - out * sin, at.1 + t * len * sin + out * cos)
        })
    };
    let mut pts: Vec<Pt> = side(1.0).collect();
    let mut back: Vec<Pt> = side(-1.0).collect();
    back.reverse();
    pts.extend(back);
    let room = |at: f32, to: f32, end: f32| if to > end { (end - at) / (to - at) } else if to < 0.0 { at / (at - to) } else { 1.0 };
    let fits = pts.iter().fold(1.0f32, |fits, p| fits.min(room(at.0, p.0, w)).min(room(at.1, p.1, h)));
    for p in &mut pts {
        *p = (at.0 + (p.0 - at.0) * fits, at.1 + (p.1 - at.1) * fits);
    }
    poly(pts, ink).dim(PETAL)
}

fn constellation(out: &mut Vec<Mark>, (w, h): Pt, line: f32, count: usize, dice: &mut Dice) {
    /// How far a star's points reach at most, in lines: 3.2 × 1.6.
    const REACH: f32 = 5.12;
    let line = line.min(w.min(h) * 0.25 / REACH);
    let edge = line * REACH;
    let mut stars: Vec<Pt> = Vec::with_capacity(count);
    let room = (w * h / count as f32).sqrt() * 0.55;
    for _ in 0..count {
        // The first place with room round it (or the last one tried).
        let mut at = (0.0, 0.0);
        for _ in 0..12 {
            at = (dice.within(edge, (w - edge).max(edge)), dice.within(edge, (h - edge).max(edge)));
            if stars.iter().all(|s| (s.0 - at.0).hypot(s.1 - at.1) > room) {
                break;
            }
        }
        stars.push(at);
    }
    // Each joined to the nearest one before it: a branching figure whose
    // lines never cross far over the others.
    for (i, at) in stars.iter().enumerate().skip(1) {
        let near = |s: &&Pt| (s.0 - at.0).hypot(s.1 - at.1);
        if let Some(to) = stars[..i].iter().min_by(|a, b| near(a).total_cmp(&near(b))) {
            out.push(segment(*at, *to, line * 0.4, InkRole::Fg).dim(STAR_LINE));
        }
    }
    for (i, at) in stars.into_iter().enumerate() {
        let size = line * dice.within(1.2, 3.2);
        if i % 4 == 1 {
            // A bright one, with four points.
            let far = size * 1.6;
            let near = far * 0.22;
            let pts = (0..8).map(|i| polar(at, if i % 2 == 0 { far } else { near }, i as f32 * PI / 4.0));
            out.push(poly(pts.collect(), InkRole::Accent));
        } else {
            out.push(disc(at, size * 0.7, InkRole::Fg));
        }
    }
}

fn confetti(out: &mut Vec<Mark>, (w, h): Pt, line: f32, count: usize, dice: &mut Dice) {
    let slot = (w * h / count as f32).sqrt();
    let cols = (w / slot).round().max(1.0) as usize;
    for i in 0..count {
        let rows = count.div_ceil(cols);
        let size = (slot * dice.within(0.22, 0.44)).min(w.min(h) * 0.45);
        let line = line.min(size * 0.35);
        let (cw, ch) = (w / cols as f32, h / rows as f32);
        let within = |cell: f32, at: usize, way: f32, all: f32| (cell * (at as f32 + 0.5) + way).clamp(size, (all - size).max(size));
        let at = (within(cw, i % cols, cw * dice.within(-0.28, 0.28), w), within(ch, i / cols, ch * dice.within(-0.28, 0.28), h));
        let ink = if dice.below(5) < 2 { InkRole::Accent } else { InkRole::Fg };
        let shade = dice.within(0.55, 1.0);
        let turn = dice.within(0.0, TAU);
        let mark = match dice.below(6) {
            0 => disc(at, size, ink),
            1 => ring(at, size - line, line * 2.0, ink),
            2 => poly((0..3).map(|i| polar(at, size, turn + i as f32 * TAU / 3.0)).collect(), ink),
            // A pebble.
            3 => poly((0..CURVE).map(|i| polar(at, size * (0.82 + 0.16 * (i as f32 / CURVE as f32 * TAU * 3.0 + turn).sin()), i as f32 / CURVE as f32 * TAU)).collect(), ink),
            // Half a circle.
            4 => poly((0..=CURVE / 2).map(|i| polar(at, size, turn + PI * i as f32 / (CURVE / 2) as f32)).collect(), ink),
            // A strip.
            _ => segment(polar(at, size - line * 1.25, turn), polar(at, size - line * 1.25, turn + PI), line * 2.5, ink),
        };
        out.push(mark.dim(shade));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rounding, px.
    const SLACK: f32 = 0.05;

    /// Whatever the numbers, an ornament is the size it was given, lies in
    /// its box and is the same every time.
    #[test]
    fn ornaments_keep_to_their_box() {
        for shape in DecorShape::ALL.into_iter().filter(|s| s.ornament()) {
            for count in [1, 2, 5, 12, 40] {
                for seed in 0..12 {
                    for (w, h) in [(400.0, 400.0), (1600.0, 260.0), (120.0, 520.0)] {
                        let h = if shape.round() { w } else { h };
                        let drawn = marks(shape, (w, h), 3.0, count, seed);
                        assert_eq!(drawn, marks(shape, (w, h), 3.0, count, seed));
                        assert!(drawn.len() < 3000, "{shape:?} {count}: {}", drawn.len());
                        for m in &drawn {
                            let (x0, y0, x1, y1) = m.bounds();
                            assert!(x0 >= -SLACK && y0 >= -SLACK && x1 <= w + SLACK && y1 <= h + SLACK, "{shape:?} {count} {seed} in {w}×{h}: {m:?}");
                        }
                    }
                }
            }
            // The smallest and flattest boxes, with the thickest line.
            for (w, h) in [(2.0, 2.0), (2.0, 300.0), (300.0, 2.0), (400.0, 20.0), (2.0, 2400.0), (4800.0, 2.0)] {
                let h = if shape.round() { w } else { h };
                for (count, line) in [(1, 40.0), (40, 40.0), (6, 3.0)] {
                    let drawn = marks(shape, (w, h), line, count, 5);
                    assert!(drawn.len() < 3000, "{shape:?} {count} in {w}×{h}: {}", drawn.len());
                    for m in &drawn {
                        let (x0, y0, x1, y1) = m.bounds();
                        assert!(x0 >= -SLACK && y0 >= -SLACK && x1 <= w + SLACK && y1 <= h + SLACK, "{shape:?} {count} in {w}×{h}: {m:?}");
                        if let MarkKind::Arc { r, .. } | MarkKind::Disc { r, .. } = m.kind {
                            assert!(r >= 0.0, "{shape:?} {count} in {w}×{h}: {m:?}");
                        }
                    }
                }
            }
            assert_eq!(marks(shape, (400.0, 400.0), 3.0, 8, 1) != marks(shape, (400.0, 400.0), 3.0, 8, 2), shape.varies(), "{shape:?}");
        }
    }
}
