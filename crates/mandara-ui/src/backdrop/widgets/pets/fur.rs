//! Draws a furry animal: soft shapes blended into a body, with thousands of
//! hairs combed over it, lit from the upper left. No pictures ship with the
//! shell; a pet is drawn once at the size it is shown, off the UI thread.
//!
//! Units: a sitting pet is a little over 1 high, x right, y up, z towards
//! you. Colours are linear light.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct V(pub f32, pub f32, pub f32);
impl Add for V { type Output = V; fn add(self, o: V) -> V { V(self.0 + o.0, self.1 + o.1, self.2 + o.2) } }
impl Sub for V { type Output = V; fn sub(self, o: V) -> V { V(self.0 - o.0, self.1 - o.1, self.2 - o.2) } }
impl Mul<f32> for V { type Output = V; fn mul(self, k: f32) -> V { V(self.0 * k, self.1 * k, self.2 * k) } }
impl Neg for V { type Output = V; fn neg(self) -> V { self * -1.0 } }
impl V {
    pub fn dot(self, o: V) -> f32 { self.0 * o.0 + self.1 * o.1 + self.2 * o.2 }
    pub fn cross(self, o: V) -> V { V(self.1 * o.2 - self.2 * o.1, self.2 * o.0 - self.0 * o.2, self.0 * o.1 - self.1 * o.0) }
    pub fn length(self) -> f32 { self.dot(self).sqrt() }
    pub fn unit(self) -> V { let l = self.length(); if l > 1e-9 { self * (1.0 / l) } else { V(0.0, 1.0, 0.0) } }
    pub fn per(self, o: V) -> V { V(self.0 / o.0, self.1 / o.1, self.2 / o.2) }
    pub fn mixed(self, o: V, f: f32) -> V { self * (1.0 - f) + o * f }
    pub fn mirror(self) -> V { V(-self.0, self.1, self.2) }
}
pub fn clamp01(x: f32) -> f32 { x.clamp(0.0, 1.0) }
pub fn smooth(a: f32, b: f32, x: f32) -> f32 { let t = clamp01((x - a) / (b - a)); t * t * (3.0 - 2.0 * t) }

/// Yaw then pitch then roll, as rows.
#[derive(Clone, Copy)]
pub struct Rot([V; 3]);
impl Rot {
    pub fn new(yaw: f32, pitch: f32, roll: f32) -> Self {
        let (sy, cy) = yaw.sin_cos(); let (sp, cp) = pitch.sin_cos(); let (sr, cr) = roll.sin_cos();
        let ry = [V(cy, 0.0, sy), V(0.0, 1.0, 0.0), V(-sy, 0.0, cy)];
        let rx = [V(1.0, 0.0, 0.0), V(0.0, cp, -sp), V(0.0, sp, cp)];
        let rz = [V(cr, -sr, 0.0), V(sr, cr, 0.0), V(0.0, 0.0, 1.0)];
        let mul = |a: [V; 3], b: [V; 3]| {
            let col = |i: usize| V([b[0].0, b[0].1, b[0].2][i], [b[1].0, b[1].1, b[1].2][i], [b[2].0, b[2].1, b[2].2][i]);
            let row = |r: V| V(r.dot(col(0)), r.dot(col(1)), r.dot(col(2)));
            [row(a[0]), row(a[1]), row(a[2])]
        };
        Rot(mul(rz, mul(rx, ry)))
    }
    pub fn go(&self, v: V) -> V { V(self.0[0].dot(v), self.0[1].dot(v), self.0[2].dot(v)) }
    pub fn back(&self, v: V) -> V { self.0[0] * v.0 + self.0[1] * v.1 + self.0[2] * v.2 }
}

#[derive(Clone, Copy)]
pub enum Form {
    Egg { c: V, r: V },
    /// A limb from `a` (radius `ra`) to `b` (`rb`).
    Limb { a: V, b: V, ra: f32, rb: f32 },
}

/// One soft part. `flow` is where its hair points, `fur` how long it is.
#[derive(Clone, Copy)]
pub struct Part { pub form: Form, pub k: f32, pub flow: V, pub fur: f32 }

/// A part with the sphere around it, so far ones cost one distance.
struct Bounded { part: Part, c: V, r: f32 }

impl Part {
    fn bounded(self) -> Bounded {
        let (c, r) = match self.form {
            Form::Egg { c, r } => (c, r.0.max(r.1).max(r.2)),
            Form::Limb { a, b, ra, rb } => ((a + b) * 0.5, (b - a).length() * 0.5 + ra.max(rb)),
        };
        Bounded { part: self, c, r }
    }
    fn dist(&self, p: V) -> f32 {
        match self.form {
            Form::Egg { c, r } => {
                let q = p - c;
                let k0 = q.per(r).length();
                let k1 = q.per(V(r.0 * r.0, r.1 * r.1, r.2 * r.2)).length();
                if k1 < 1e-6 { -r.0.min(r.1).min(r.2) } else { k0 * (k0 - 1.0) / k1 }
            }
            Form::Limb { a, b, ra, rb } => {
                let ab = b - a;
                let t = clamp01((p - a).dot(ab) / ab.dot(ab));
                (p - a - ab * t).length() - (ra + (rb - ra) * t)
            }
        }
    }
}

/// An ear: a flat, hollow cone from `base` to `tip`, open towards `face`.
#[derive(Clone, Copy)]
pub struct Ear { pub base: V, pub tip: V, pub width: f32, pub thick: f32, pub face: V, pub hollow: f32, pub round: f32 }

impl Ear {
    pub fn mirrored(self) -> Self {
        Self { base: self.base.mirror(), tip: self.tip.mirror(), face: self.face.mirror(), ..self }
    }
    /// The ear's own axes, worked out once per drawing.
    pub fn framed(self) -> FramedEar {
        let up = self.tip - self.base;
        let h = up.length();
        let u = up * (1.0 / h);
        let f = (self.face - u * self.face.dot(u)).unit();
        FramedEar { h, u, f, s: u.cross(f), ear: self }
    }
}

#[derive(Clone, Copy)]
pub struct FramedEar { ear: Ear, h: f32, u: V, f: V, s: V }

impl FramedEar {
    /// Across, along (0..1), out of the sheet, and its half width there.
    fn local(&self, p: V) -> (f32, f32, f32, f32) {
        let e = &self.ear;
        let q = p - e.base;
        let (x, y) = (q.dot(self.s), q.dot(self.u));
        let t = clamp01(y / self.h);
        let half = e.width * (1.0 - t).powf(e.round) * (1.0 + 0.35 * t * (1.0 - t));
        // Level beyond its edge, where a steeper curve would send a ray
        // straight past the rim.
        let curl = e.hollow * (x / e.width).clamp(-1.0, 1.0).powi(2) - e.hollow * 0.45 * (1.0 - t);
        (x, y, q.dot(self.f) - curl, half)
    }
    pub(super) fn dist(&self, p: V) -> f32 {
        let far = (p - self.ear.base).length() - self.h - self.ear.width;
        if far > 0.12 { return far; }
        let (x, y, z, half) = self.local(p);
        let dz = z.abs() - self.ear.thick * (1.0 - 0.6 * clamp01(y / self.h));
        let dx = x.abs() - half;
        let dy = (y - self.h).max(-y - self.ear.width * 0.3);
        let out = V(dx.max(0.0), dy.max(0.0), dz.max(0.0)).length();
        (out + dx.max(dy).max(dz).min(0.0)) * 0.6
    }
    /// How far inside its open side `p` is (0..1).
    pub fn inside(&self, p: V) -> f32 {
        let (x, y, z, half) = self.local(p);
        let t = y / self.h;
        if z > 0.0 && t > 0.0 && t < 1.05 { smooth(0.10, 0.30, t) * smooth(1.0, 0.72, x.abs() / half.max(1e-3)) * smooth(1.02, 0.86, t) } else { 0.0 }
    }
}

/// An eye `r` large at `c`: `open` lids, a `slit` pupil (0 = round).
#[derive(Clone, Copy)]
pub struct Eye { pub c: V, pub r: f32, pub look: V, pub open: f32, pub slit: f32, pub iris: V, pub iris2: V, pub tilt: f32, pub pupil: f32, pub iris_size: f32 }

impl Eye {
    pub fn mirrored(self) -> Self { Self { c: self.c.mirror(), look: self.look.mirror(), ..self } }
}

#[derive(Clone, Copy)]
pub struct Nose { pub c: V, pub r: V, pub color: V }

pub struct Model<'a> {
    pub parts: Vec<Part>,
    pub ears: Vec<FramedEar>,
    pub nose: Option<Nose>,
    /// Mouth and whiskers.
    pub strokes: Vec<Stroke>,
    /// Hair at a point: linear color and length factor.
    pub coat: &'a dyn Fn(V, V) -> (V, f32),
    /// Where hair grows away from on a head (its nose), if any.
    pub whorl: Option<V>,
    pub rot: Rot,
    pub at: V,
    /// It stands on the ground: a little darker down there.
    pub ground: bool,
}

/// A model ready to be drawn.
struct Shape<'a> { m: &'a Model<'a>, parts: Vec<Bounded>, c: V, r: f32 }

impl<'a> Shape<'a> {
    fn of(m: &'a Model<'a>) -> Self {
        let parts: Vec<Bounded> = m.parts.iter().map(|p| p.bounded()).collect();
        let mut balls: Vec<(V, f32)> = parts.iter().map(|b| (b.c, b.r)).collect();
        balls.extend(m.ears.iter().map(|e| (e.ear.base.mixed(e.ear.tip, 0.5), e.h * 0.5 + e.ear.width)));
        let c = balls.iter().fold(V::default(), |s, b| s + b.0) * (1.0 / balls.len().max(1) as f32);
        let r = balls.iter().map(|b| (b.0 - c).length() + b.1).fold(0.0, f32::max) + 0.03;
        Self { m, parts, c, r }
    }
    fn dist(&self, p: V) -> f32 {
        let mut d = 1e3f32;
        for b in &self.parts {
            let q = p - b.c;
            let reach = d + b.part.k + b.r;
            if reach > 0.0 && q.dot(q) > reach * reach { continue; }
            let e = b.part.dist(p);
            let h = (b.part.k - (d - e).abs()).max(0.0) / b.part.k;
            d = d.min(e) - h * h * b.part.k * 0.25;
        }
        for e in &self.m.ears {
            const K: f32 = 0.03;
            let x = e.dist(p);
            let h = (K - (d - x).abs()).max(0.0) / K;
            d = d.min(x) - h * h * K * 0.25;
        }
        d
    }
    fn normal(&self, p: V) -> V {
        const E: f32 = 0.004;
        let corners = [V(1.0, -1.0, -1.0), V(-1.0, -1.0, 1.0), V(-1.0, 1.0, -1.0), V(1.0, 1.0, 1.0)];
        corners.iter().fold(V::default(), |n, d| n + *d * self.dist(p + *d * E)).unit()
    }
    /// Which way the hair at `p` points, and its length.
    fn flow(&self, p: V, n: V) -> (V, f32) {
        let (mut f, mut l, mut w) = (V::default(), 0.0, 1e-6);
        for b in &self.parts {
            let x = (-b.part.dist(p).max(0.0) * 56.0).exp();
            f = f + b.part.flow * x;
            l += b.part.fur * x;
            w += x;
        }
        f = f * (1.0 / w);
        l /= w;
        if let Some(c) = self.m.whorl { f = (p - c).unit() * 0.9 + f * 0.6; }
        for e in &self.m.ears {
            if e.dist(p) < 0.012 { f = e.u; l = 0.03; }
        }
        ((f - n * f.dot(n)).unit(), l)
    }
}

fn hash(mut x: u32) -> f32 {
    x ^= x >> 16; x = x.wrapping_mul(0x7feb_352d); x ^= x >> 15; x = x.wrapping_mul(0x846c_a68b); x ^= x >> 16;
    (x >> 8) as f32 / 16_777_216.0
}
pub fn noise(p: V) -> f32 {
    let (ix, iy, iz) = (p.0.floor(), p.1.floor(), p.2.floor());
    let f = p - V(ix, iy, iz);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v, w) = (s(f.0), s(f.1), s(f.2));
    let g = |x: i32, y: i32, z: i32| hash((ix as i32 + x).wrapping_mul(73_856_093) as u32 ^ (iy as i32 + y).wrapping_mul(19_349_663) as u32 ^ (iz as i32 + z).wrapping_mul(83_492_791) as u32);
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    l(l(l(g(0, 0, 0), g(1, 0, 0), u), l(g(0, 1, 0), g(1, 1, 0), u), v), l(l(g(0, 0, 1), g(1, 0, 1), u), l(g(0, 1, 1), g(1, 1, 1), u), v), w)
}
pub fn fbm(p: V) -> f32 { noise(p) * 0.55 + noise(p * 2.1) * 0.29 + noise(p * 4.3) * 0.16 }

/// Premultiplied linear float canvas.
/// `scale` pixels show one unit; the origin sits at `org`.
pub struct Canvas { pub w: usize, pub h: usize, pub scale: f32, pub org: (f32, f32), pub px: Vec<[f32; 4]> }
impl Canvas {
    pub fn new(w: usize, h: usize, scale: f32, org: (f32, f32)) -> Self {
        Self { w, h, scale, org, px: vec![[0.0; 4]; w * h] }
    }
    fn blend(&mut self, x: i32, y: i32, c: V, a: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || a <= 0.0 { return; }
        let d = &mut self.px[y as usize * self.w + x as usize];
        let k = 1.0 - a;
        d[0] = d[0] * k + c.0 * a; d[1] = d[1] * k + c.1 * a; d[2] = d[2] * k + c.2 * a; d[3] = d[3] * k + a;
    }
    /// A soft-edged segment.
    fn seg(&mut self, (a, b): ((f32, f32), (f32, f32)), (wa, wb): (f32, f32), (ca, cb): (V, V), alpha: f32) {
        let r = wa.max(wb) * 0.5 + 0.7;
        let (x0, x1) = ((a.0.min(b.0) - r).floor() as i32, (a.0.max(b.0) + r).ceil() as i32);
        let (y0, y1) = ((a.1.min(b.1) - r).floor() as i32, (a.1.max(b.1) + r).ceil() as i32);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = (dx * dx + dy * dy).max(1e-6);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                let t = (px * dx + py * dy) / l2;
                if !(0.0..1.0).contains(&t) { continue; }
                let (ex, ey) = (px - dx * t, py - dy * t);
                let d = (ex * ex + ey * ey).sqrt();
                let w = wa + (wb - wa) * t;
                let cov = clamp01(w * 0.5 + 0.5 - d) * w.min(1.0);
                self.blend(x, y, ca.mixed(cb, t), cov * alpha);
            }
        }
    }
}

const KEY: V = V(-0.48, 0.70, 0.53);
const RIM: V = V(0.75, 0.35, -0.56);

/// Pixels between two looks at the bare body (hair covers the rest).
const STEP: usize = 2;
/// Hairs per look at the body.
const HAIRS: f32 = 3.0;
/// The scale hair is counted for: a larger drawing keeps as many, wider.
const HAIR_SCALE: f32 = 330.0;
/// Bends in a hair.
const BENDS: usize = 4;

/// A spot of the body seen by a pixel: where, its light, coat and hair.
struct Hit { p: V, n: V, z: f32, light: f32, ao: f32, coat: V, flow: V, fur: f32 }

/// How near the body is behind each look, for what is drawn on top later.
pub struct Depth { w: usize, z: Vec<f32> }
impl Depth {
    fn at(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x.max(0) as usize / STEP, y.max(0) as usize / STEP);
        if x >= self.w { return f32::MIN; }
        self.z.get(y * self.w + x).copied().unwrap_or(f32::MIN)
    }
}

/// The light on a pet, in its own axes.
struct Light { key: V, rim: V, up: V, view: V }
impl Light {
    fn of(rot: &Rot) -> Self {
        Self { key: rot.back(KEY.unit()), rim: rot.back(RIM.unit()), up: rot.back(V(0.0, 1.0, 0.0)), view: rot.back(V(0.0, 0.0, 1.0)) }
    }
    fn on(&self, c: V, n: V, light: f32, ao: f32) -> V {
        let sun = clamp01(n.dot(self.key) * 0.72 + 0.28) * (0.25 + 0.75 * light);
        let sky = 0.5 + 0.5 * n.dot(self.up);
        let back = clamp01(n.dot(self.rim)) * (1.0 - clamp01(n.dot(self.view))).powf(1.5);
        let l = V(1.0, 0.94, 0.86) * (sun * 1.28) + V(0.62, 0.74, 0.95) * (sky * 0.36 * ao) + V(0.40, 0.32, 0.27) * (0.24 * ao) + V(1.0, 0.92, 0.85) * (back * 0.55);
        V(c.0 * l.0, c.1 * l.1, c.2 * l.2) * (0.35 + 0.65 * ao)
    }
}

/// Draws `m` with its hair.
pub fn draw(m: &Model, cv: &mut Canvas, seed: u32) -> Depth {
    let s = Shape::of(m);
    let l = Light::of(&m.rot);
    let (scale, org) = (cv.scale, cv.org);
    let to_px = |p: V| to_px(m, scale, org, p);
    let dir = -l.view;
    let (gw, gh) = (cv.w.div_ceil(STEP), cv.h.div_ceil(STEP));
    let mut hits: Vec<Hit> = Vec::new();
    let mut depth = Depth { w: gw, z: vec![f32::MIN; gw * gh] };
    for gy in 0..gh {
        for gx in 0..gw {
            let (x, y) = ((gx * STEP) as f32 + 1.0, (gy * STEP) as f32 + 1.0);
            let o = m.rot.back(V((x - org.0) / scale, (org.1 - y) / scale, 2.0) - m.at);
            let Some(p) = march(&s, o, dir) else { continue };
            let n = towards(s.normal(p), l.view);
            let q = m.rot.go(p) + m.at;
            let (light, mut ao) = shadows(&s, p, n, l.key);
            if m.ground { ao *= 0.80 + 0.20 * smooth(0.0, 0.16, q.1); }
            let (coat, longer) = (m.coat)(p, n);
            let (flow, fur) = s.flow(p, n);
            let hit = Hit { p, n, z: q.2, light, ao, coat, flow, fur: fur * longer };
            let bare = l.on(coat * 0.5, n, light, ao);
            for dy in 0..STEP {
                for dx in 0..STEP { cv.blend((gx * STEP + dx) as i32, (gy * STEP + dy) as i32, bare, 1.0); }
            }
            depth.z[gy * gw + gx] = q.2;
            hits.push(hit);
        }
    }
    // Hair, farthest first.
    let on_nose = |p: V| m.nose.as_ref().is_some_and(|s| (p - s.c).per(s.r * 1.02).length() < 1.0);
    let per = (HAIRS * (HAIR_SCALE / scale).max(0.35)).max(0.2);
    let mut roots: Vec<(f32, u32)> = Vec::with_capacity((hits.len() as f32 * per * 1.3) as usize);
    for (i, hit) in hits.iter().enumerate() {
        let n = per * (1.0 + 1.2 * (1.0 - clamp01(hit.n.dot(l.view))));
        let whole = n.floor() as u32 + u32::from(hash(i as u32 ^ seed) < n.fract());
        roots.extend((0..whole.min(16)).map(|j| (hit.z, i as u32 * 16 + j)));
    }
    roots.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let half = (l.key + l.view).unit();
    let wide = scale / HAIR_SCALE;
    for (_, id) in roots {
        let hit = &hits[(id / 16) as usize];
        let r = |s: u32| hash(id.wrapping_mul(16).wrapping_add(s) ^ seed.wrapping_mul(2_654_435_761));
        let n = hit.n;
        let jit = V(r(1) - 0.5, r(2) - 0.5, r(3) - 0.5) * (STEP as f32 / scale * 1.4);
        let p = hit.p + (jit - n * jit.dot(n));
        if on_nose(p) { continue; }
        let len = hit.fur * (0.65 + 0.6 * r(4));
        // Neighbouring hairs lean together into tufts.
        let c = p * 15.0;
        let lean = V(noise(c) - 0.5, noise(c + V(7.3, 1.1, 3.7)) - 0.5, noise(c + V(2.9, 8.8, 5.1)) - 0.5) * 1.5;
        let stray = V(r(5) - 0.5, r(6) - 0.5, r(7) - 0.5) * 0.45;
        let from = (hit.flow + n * 0.42 + (lean + stray) * 0.55).unit();
        let to = (hit.flow + l.up * -0.22 + n * 0.02 + (lean + stray) * 0.7).unit();
        // A hair shines along its length.
        let across = from.mixed(to, 0.4).unit().dot(half);
        let shine = (1.0 - across * across).max(0.0).sqrt().powf(38.0) * hit.light;
        let bend = (n + from * -0.15 + stray * 0.35).unit();
        let base = l.on(hit.coat, bend, hit.light, hit.ao) * (0.86 + 0.28 * r(8));
        let root = base * 0.62;
        let tip = base * 1.10 + V(1.0, 0.95, 0.88) * (shine * 0.10 * (0.3 + hit.coat.dot(V(0.3, 0.5, 0.2))));
        let wid = (wide * (0.95 + 0.5 * r(9))).max(0.55);
        let mut q = p - n * 0.004;
        let mut a = to_px(q);
        for i in 0..BENDS {
            let (t0, t1) = (i as f32 / BENDS as f32, (i + 1) as f32 / BENDS as f32);
            q = q + from.mixed(to, t1).unit() * (len / BENDS as f32);
            let b = to_px(q);
            cv.seg((a, b), (wid * (1.0 - 0.75 * t0), wid * (1.0 - 0.75 * t1)), (root.mixed(tip, t0), root.mixed(tip, t1)), 0.92);
            a = b;
        }
    }
    if let Some(n) = &m.nose { nose(m, cv, n, &l); }
    for s in &m.strokes { stroke(m, cv, s); }
    depth
}

fn to_px(m: &Model, scale: f32, org: (f32, f32), p: V) -> (f32, f32) {
    let q = m.rot.go(p) + m.at;
    (org.0 + q.0 * scale, org.1 - q.1 * scale)
}

/// Where a look from `o` along `dir` meets the body.
fn march(s: &Shape, o: V, dir: V) -> Option<V> {
    let oc = s.c - o;
    let mid = oc.dot(dir);
    let miss = oc.dot(oc) - mid * mid;
    if miss > s.r * s.r { return None; }
    let half = (s.r * s.r - miss).sqrt();
    let mut t = mid - half;
    let mut close = None;
    for _ in 0..90 {
        let p = o + dir * t;
        let d = s.dist(p);
        if d < 0.0015 { return Some(p); }
        // Skimming along a thin ear takes many short steps.
        close = (d < 0.012).then_some(p);
        t += d * 0.9;
        if t > mid + half { return None; }
    }
    close
}

/// What you see never faces away: a ray that slipped through a thin ear's
/// rim met its back, whose front points the other way.
fn towards(n: V, view: V) -> V {
    if n.dot(view) < -0.15 { -n } else { n }
}

/// How much of the light and of the open sky reaches `p`.
fn shadows(s: &Shape, p: V, n: V, key: V) -> (f32, f32) {
    let (mut near, mut k) = (0.0, 1.0);
    for i in 1..=4 {
        let r = 0.042 * i as f32;
        near += (r - s.dist(p + n * r)).max(0.0) * k;
        k *= 0.75;
    }
    let (mut lit, mut far) = (1.0f32, 0.04);
    for _ in 0..12 {
        let d = s.dist(p + n * 0.02 + key * far);
        lit = lit.min(0.5 + 0.5 * d / (0.10 * far + 0.01));
        if lit < 0.0 { break; }
        far += d.clamp(0.03, 0.14);
        if far > 1.1 { break; }
    }
    (smooth(0.0, 1.0, lit), clamp01(1.0 - 2.6 * near))
}

/// The nine looks a pixel is averaged from where edges matter.
fn ninths(x: i32, y: i32) -> impl Iterator<Item = (f32, f32)> {
    (0..9).map(move |i| (x as f32 + (i % 3) as f32 / 3.0 + 0.17, y as f32 + (i / 3) as f32 / 3.0 + 0.17))
}

/// A wet, rounded triangle with two nostrils.
fn nose(m: &Model, cv: &mut Canvas, s: &Nose, l: &Light) {
    let c = to_px(m, cv.scale, cv.org, s.c);
    let r = s.r.0.max(s.r.1).max(s.r.2) * cv.scale + 2.0;
    let dir = -l.view;
    let (scale, org) = (cv.scale, cv.org);
    let half = (l.key + l.view).unit();
    for y in (c.1 - r) as i32..=(c.1 + r) as i32 {
        for x in (c.0 - r) as i32..=(c.0 + r) as i32 {
            let (mut cov, mut sum) = (0.0, V::default());
            for (sx, sy) in ninths(x, y) {
                let o = m.rot.back(V((sx - org.0) / scale, (org.1 - sy) / scale, 2.0) - m.at) - s.c;
                let (oo, dd) = (o.per(s.r), dir.per(s.r));
                let (a, b, cc) = (dd.dot(dd), oo.dot(dd), oo.dot(oo) - 1.0);
                let disc = b * b - a * cc;
                if disc < 0.0 { continue; }
                let q = o + dir * ((-b - disc.sqrt()) / a);
                let (u, v) = (q.0 / s.r.0, q.1 / s.r.1);
                if u.abs() > 0.98 - 0.62 * smooth(0.25, -1.0, v) { continue; }
                let n = q.per(V(s.r.0 * s.r.0, s.r.1 * s.r.1, s.r.2 * s.r.2)).unit();
                let hole = smooth(0.42, 0.16, V(u.abs() - 0.48, (v + 0.18) * 1.5, 0.0).length());
                let line = smooth(0.10, 0.03, u.abs()) * smooth(0.0, -0.5, v);
                let col = s.color * (0.30 + 0.85 * clamp01(n.dot(l.key) * 0.7 + 0.3)) * (1.0 - 0.82 * hole) * (1.0 - 0.6 * line) * (0.9 + 0.2 * noise(q * 160.0));
                sum = sum + col + V(1.0, 0.98, 0.95) * (clamp01(n.dot(half)).powf(26.0) * 0.34);
                cov += 1.0;
            }
            if cov > 0.0 { cv.blend(x, y, sum * (1.0 / cov), cov / 9.0); }
        }
    }
}

/// A curved line on `m` (a lip, a whisker, a closed eye), thinning out
/// towards its end when `taper` says so.
#[derive(Clone, Copy)]
pub struct Stroke { pub pts: [V; 3], pub width: f32, pub color: V, pub alpha: f32, pub taper: f32 }

pub fn stroke(m: &Model, cv: &mut Canvas, s: &Stroke) {
    const N: usize = 14;
    let (scale, org) = (cv.scale, cv.org);
    let at = |t: f32| to_px(m, scale, org, s.pts[0].mixed(s.pts[1], t).mixed(s.pts[1].mixed(s.pts[2], t), t));
    let wide = |t: f32| s.width * scale * (1.0 - s.taper * t);
    let mut a = at(0.0);
    for i in 0..N {
        let (t0, t1) = (i as f32 / N as f32, (i + 1) as f32 / N as f32);
        let b = at(t1);
        cv.seg((a, b), (wide(t0), wide(t1)), (s.color, s.color), s.alpha);
        a = b;
    }
}

/// How open the lids are at `q` from the eye's middle (0 = lid, 1 = eye).
fn eye_mask(e: &Eye, q: V) -> f32 {
    let (s, c) = (e.tilt * e.c.0.signum()).sin_cos();
    let (u, v) = ((q.0 * c + q.1 * s) / e.r, (-q.0 * s + q.1 * c) / e.r);
    let arch = (1.0 - (u / 1.02).powi(2)).max(0.0);
    let top = arch.powf(0.62) * 0.86 * e.open - (1.0 - e.open) * 0.18;
    let bottom = -arch.powf(0.75) * 0.74 * (0.35 + 0.65 * e.open).min(1.0) + (1.0 - e.open) * 0.1;
    if u.abs() > 1.02 || top <= bottom { return 0.0; }
    smooth(-0.04, 0.10, (top - v).min(v - bottom))
}

/// Draws `e` on the head `m`, where nothing of it stands in front.
pub fn eye(m: &Model, cv: &mut Canvas, e: &Eye, depth: &Depth) {
    let l = Light::of(&m.rot);
    let c = to_px(m, cv.scale, cv.org, e.c);
    let r = e.r * cv.scale * 1.35 + 2.0;
    let look = e.look.unit();
    let across = V(0.0, 1.0, 0.0).cross(look).unit();
    let above = look.cross(across);
    let rim = Eye { r: e.r * 1.10, ..*e };
    let ball = e.r * 1.12;
    let (sun, sky) = ((l.key + l.view * 1.15).unit(), (l.view * 1.4 - l.key * 0.45).unit());
    for y in (c.1 - r) as i32..=(c.1 + r) as i32 {
        for x in (c.0 - r) as i32..=(c.0 + r) as i32 {
            let (mut cov, mut lid, mut sum) = (0.0f32, 0.0f32, V::default());
            let front = depth.at(x, y);
            for (sx, sy) in ninths(x, y) {
                let off = m.rot.back(V((sx - c.0) / cv.scale, (c.1 - sy) / cv.scale, 0.0));
                let d2 = off.dot(off);
                if d2 > ball * ball { continue; }
                let q = off + l.view * (ball * ball - d2).sqrt();
                if (m.rot.go(e.c + q) + m.at).2 < front - 0.045 { continue; }
                lid += eye_mask(&rim, q);
                let mask = eye_mask(e, q);
                if mask <= 0.0 { continue; }
                sum = sum + iris(e, q, look, (across, above), (sun, sky)) * mask;
                cov += mask;
            }
            if lid > 0.0 { cv.blend(x, y, V(0.012, 0.009, 0.008), (lid / 9.0).min(1.0) * 0.94); }
            if cov > 0.0 { cv.blend(x, y, sum * (1.0 / cov), cov / 9.0); }
        }
    }
}

/// The eye's colour at `q` from its middle: pupil, streaked iris, white and
/// the light caught in it.
fn iris(e: &Eye, q: V, look: V, (across, above): (V, V), (sun, sky): (V, V)) -> V {
    let n = q.unit();
    let ang = n.dot(look).clamp(-1.0, 1.0).acos();
    let to = (n - look * n.dot(look)).unit();
    let (px, py) = (to.dot(across) * ang, to.dot(above) * ang);
    let rad = ang / e.iris_size;
    let pupil = V(px / (e.pupil * (1.0 - 0.86 * e.slit)), py / (e.pupil * (1.0 + 0.55 * e.slit)), 0.0).length();
    let (s, c) = py.atan2(px).sin_cos();
    let streak = noise(V(c * 9.0, s * 9.0, rad * 2.2)) * 0.6 + noise(V(c * 22.0, s * 22.0, rad * 3.0)) * 0.4;
    let mut col = e.iris2.mixed(e.iris, smooth(0.30, 0.95, rad + (streak - 0.5) * 0.35)) * (0.62 + 0.75 * streak);
    // Light gathers low in the iris; a dark ring closes it.
    col = col * (1.0 + 0.75 * smooth(0.25, -0.8, py / e.iris_size)) * (1.0 - 0.85 * smooth(0.80, 1.02, rad));
    col = col.mixed(V(0.40, 0.37, 0.35), smooth(1.0, 1.08, rad));
    col = col.mixed(V(0.006, 0.006, 0.008), smooth(1.08, 0.94, pupil));
    col = col * (1.0 - 0.62 * smooth(0.05, 0.75, q.1 / e.r * (2.0 - e.open)));
    col + V(1.0, 1.0, 1.0) * (smooth(0.24, 0.15, (n - sun).length()) * 0.95 + smooth(0.13, 0.06, (n - sky).length()) * 0.22)
}

/// Halves a canvas into 8-bit premultiplied sRGB, cut to what it shows:
/// the picture and its top left corner in halved pixels.
pub fn finish(cv: &Canvas) -> Option<(tiny_skia::Pixmap, (u32, u32))> {
    let (w, h) = (cv.w / 2, cv.h / 2);
    let seen = |x: usize, y: usize| (0..2).any(|dy| (0..2).any(|dx| cv.px[(y * 2 + dy) * cv.w + x * 2 + dx][3] > 0.004));
    let top = (0..h).find(|y| (0..w).any(|x| seen(x, *y)))?;
    let bottom = (top..h).rev().find(|y| (0..w).any(|x| seen(x, *y)))?;
    let left = (0..w).find(|x| (top..=bottom).any(|y| seen(*x, y)))?;
    let right = (left..w).rev().find(|x| (top..=bottom).any(|y| seen(*x, y)))?;
    let mut out = tiny_skia::Pixmap::new((right - left + 1) as u32, (bottom - top + 1) as u32)?;
    let mut to = out.data_mut().as_chunks_mut::<4>().0.iter_mut();
    for y in top..=bottom {
        for x in left..=right {
            let mut s = [0.0f32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = cv.px[(y * 2 + dy) * cv.w + x * 2 + dx];
                for i in 0..4 { s[i] += p[i] * 0.25; }
            }
            let a = clamp01(s[3]);
            let k = if a > 1e-4 { 1.0 / a } else { 0.0 };
            let px = to.next()?;
            for (o, c) in px.iter_mut().zip(&s[..3]) { *o = (srgb(c * k) * a * 255.0 + 0.5) as u8; }
            px[3] = (a * 255.0 + 0.5) as u8;
        }
    }
    Some((out, (left as u32, top as u32)))
}

/// Linear light, its brightest parts held back a little, as sRGB.
fn srgb(c: f32) -> f32 {
    let c = clamp01(c / (1.0 + 0.18 * c) * 1.06);
    if c < 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// `0xRRGGBB` as linear light.
pub fn rgb(h: u32) -> V {
    let f = |s: u32| {
        let c = ((h >> s) & 255) as f32 / 255.0;
        if c < 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    V(f(16), f(8), f(0))
}
