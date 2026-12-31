//! What can be drawn over a screenshot. Each mark describes itself as a few
//! paths, so the capture tool paints exactly what ends up in the picture.

use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, Rect, Stroke, Transform};

use super::veil::Hide;

/// How opaque a highlighter is.
const HIGHLIGHT_ALPHA: u8 = 105;
/// Straight lines a hand-drawn circle is made of (quadratic arcs).
const ARCS: usize = 16;
/// How finely the curved edges of a line are cut, in parts of a pixel.
const FINE: f32 = 4.0;

/// A mark drawn over a screenshot, in image pixel coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: AnnotationKind,
    pub from: (f32, f32),
    pub to: (f32, f32),
    /// The way a pen or highlighter took (empty for everything else).
    pub trail: Vec<(f32, f32)>,
    /// Straight (non-premultiplied) RGBA.
    pub color: [u8; 4],
    /// Stroke width; a step's radius; the cell of a hidden area's veil.
    pub width: f32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AnnotationKind {
    Pen,
    Highlighter,
    Arrow,
    Rect,
    Ellipse,
    /// A numbered disc.
    Step(u16),
    /// An area under a [`super::Veil`].
    Hide(Hide),
}

/// One filled shape of a mark (non-zero winding). Lines are outlines too, so
/// a see-through one never shows darker where it crosses itself.
#[derive(Clone, Debug)]
pub struct Layer {
    pub path: Path,
    pub color: [u8; 4],
}

impl Annotation {
    pub fn new(kind: AnnotationKind, at: (f32, f32), color: [u8; 4], width: f32) -> Self {
        let trail = if matches!(kind, AnnotationKind::Pen | AnnotationKind::Highlighter) { vec![at] } else { Vec::new() };
        Self { kind, from: at, to: at, trail, color, width }
    }

    /// The whole pixels its area touches at `scale`: left, top, right and
    /// bottom. What hides something hides all of them, on screen and in the
    /// picture.
    pub fn pixels(&self, scale: f32) -> (f32, f32, f32, f32) {
        let (l, t, r, b) = self.area();
        ((l * scale).floor().max(0.0), (t * scale).floor().max(0.0), (r * scale).ceil(), (b * scale).ceil())
    }

    /// The same mark `scale` times as large, in a picture whose first pixel
    /// is `origin`.
    pub fn placed(&self, origin: (u32, u32), scale: f32) -> Self {
        let (x, y) = (origin.0 as f32, origin.1 as f32);
        if matches!(self.kind, AnnotationKind::Hide(_)) {
            let (l, t, r, b) = self.pixels(scale);
            return Self { from: (l - x, t - y), to: (r - x, b - y), trail: Vec::new(), width: self.width * scale, ..*self };
        }
        let at = |p: (f32, f32)| (p.0 * scale - x, p.1 * scale - y);
        Self { from: at(self.from), to: at(self.to), trail: self.trail.iter().copied().map(at).collect(), width: self.width * scale, ..*self }
    }

    /// The left, top, right and bottom of `from` and `to`.
    pub fn area(&self) -> (f32, f32, f32, f32) {
        (self.from.0.min(self.to.0), self.from.1.min(self.to.1), self.from.0.max(self.to.0), self.from.1.max(self.to.1))
    }

    /// The shapes to fill, first to last. A hidden area has none.
    pub fn layers(&self) -> Vec<Layer> {
        let (x0, y0, x1, y1) = self.area();
        let line = |path: Option<Path>, cap, color| {
            let outline = path.and_then(|p| p.stroke(&Stroke { width: self.width, line_cap: cap, line_join: LineJoin::Round, ..Stroke::default() }, FINE));
            outline.map(|path| Layer { path, color }).into_iter().collect()
        };
        let [r, g, b, _] = self.color;
        match self.kind {
            AnnotationKind::Pen => line(smooth(&self.trail), LineCap::Round, self.color),
            AnnotationKind::Highlighter => line(smooth(&self.trail), LineCap::Butt, [r, g, b, HIGHLIGHT_ALPHA]),
            AnnotationKind::Arrow => {
                let mut pb = PathBuilder::new();
                pb.move_to(self.from.0, self.from.1);
                pb.line_to(self.to.0, self.to.1);
                let [a, b] = arrow_barbs(self.from, self.to, self.width);
                pb.move_to(a.0, a.1);
                pb.line_to(self.to.0, self.to.1);
                pb.line_to(b.0, b.1);
                line(pb.finish(), LineCap::Round, self.color)
            }
            AnnotationKind::Rect => line(Rect::from_ltrb(x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0)).map(PathBuilder::from_rect), LineCap::Round, self.color),
            AnnotationKind::Ellipse => line(oval(((x0 + x1) / 2.0, (y0 + y1) / 2.0), (x1 - x0).max(1.0) / 2.0, (y1 - y0).max(1.0) / 2.0), LineCap::Round, self.color),
            AnnotationKind::Step(number) => step(number, self.to, self.width, self.color),
            AnnotationKind::Hide(_) => Vec::new(),
        }
    }
}

/// Black or white, whichever reads better on `color`.
fn contrast([r, g, b, _]: [u8; 4]) -> [u8; 4] {
    let light = 0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b);
    if light > 160.0 { [20, 20, 22, 255] } else { [255, 255, 255, 255] }
}

/// A hand-drawn line through the middle of each pair of `points`, bending at
/// the points themselves: no corners where the pointer was sampled.
fn smooth(points: &[(f32, f32)]) -> Option<Path> {
    let (first, rest) = points.split_first()?;
    let last = *rest.last()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.0, first.1);
    for pair in rest.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        pb.quad_to(a.0, a.1, (a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    }
    pb.line_to(last.0, last.1);
    pb.finish()
}

fn oval(center: (f32, f32), rx: f32, ry: f32) -> Option<Path> {
    let step = std::f32::consts::TAU / ARCS as f32;
    let at = |angle: f32, k: f32| (center.0 + rx * k * angle.cos(), center.1 + ry * k * angle.sin());
    let bulge = 1.0 / (step / 2.0).cos();
    let mut pb = PathBuilder::new();
    let start = at(0.0, 1.0);
    pb.move_to(start.0, start.1);
    for i in 0..ARCS {
        let (c, p) = (at((i as f32 + 0.5) * step, bulge), at((i + 1) as f32 * step, 1.0));
        pb.quad_to(c.0, c.1, p.0, p.1);
    }
    pb.close();
    pb.finish()
}

/// A disc with a thin rim and its number.
fn step(number: u16, at: (f32, f32), radius: f32, color: [u8; 4]) -> Vec<Layer> {
    let ink = contrast(color);
    let mut layers: Vec<Layer> = Vec::with_capacity(3);
    let disc = |r: f32, color| oval(at, r, r).map(|path| Layer { path, color });
    layers.extend(disc(radius, ink));
    layers.extend(disc(radius * 0.9, color));
    let digits: Vec<usize> = number.to_string().bytes().map(|b| usize::from(b - b'0')).collect();
    // One digit is large; more get narrower so they stay inside the disc.
    let height = radius * match digits.len() { 0 | 1 => 0.92, 2 => 0.78, _ => 0.58 };
    let gap = height * 0.24;
    let widths = |d: usize| if d == 1 { 0.34 } else { 0.56 } * height;
    let total: f32 = digits.iter().map(|d| widths(*d)).sum::<f32>() + gap * digits.len().saturating_sub(1) as f32;
    let (mut x, y) = (at.0 - total / 2.0, at.1 - height / 2.0);
    let mut pb = PathBuilder::new();
    for d in digits {
        let w = widths(d);
        digit(&mut pb, d, (x, y), w, height);
        x += w + gap;
    }
    let pen = Stroke { width: height * 0.17, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    layers.extend(pb.finish().and_then(|p| p.stroke(&pen, FINE)).map(|path| Layer { path, color: ink }));
    layers
}

/// Digits as single round-ended lines in a box one unit wide and high:
/// starts with a move, then curves (two control points and the end).
type Curve = [(f32, f32); 3];
const DIGITS: [((f32, f32), &[Curve]); 10] = [
    ((0.5, 0.0), &[[(0.83, 0.0), (1.0, 0.2), (1.0, 0.5)], [(1.0, 0.8), (0.83, 1.0), (0.5, 1.0)], [(0.17, 1.0), (0.0, 0.8), (0.0, 0.5)], [(0.0, 0.2), (0.17, 0.0), (0.5, 0.0)]]),
    ((0.0, 0.2), &[[(0.35, 0.14), (0.7, 0.08), (1.0, 0.0)], [(1.0, 0.33), (1.0, 0.67), (1.0, 1.0)]]),
    ((0.03, 0.25), &[[(0.06, 0.09), (0.23, 0.0), (0.49, 0.0)], [(0.79, 0.0), (0.95, 0.11), (0.95, 0.28)], [(0.95, 0.5), (0.55, 0.68), (0.0, 1.0)], [(0.33, 1.0), (0.67, 1.0), (1.0, 1.0)]]),
    ((0.05, 0.14), &[[(0.17, 0.05), (0.31, 0.0), (0.48, 0.0)], [(0.77, 0.0), (0.93, 0.1), (0.93, 0.24)], [(0.93, 0.4), (0.76, 0.48), (0.45, 0.48)], [(0.81, 0.48), (1.0, 0.57), (1.0, 0.74)], [(1.0, 0.9), (0.8, 1.0), (0.48, 1.0)], [(0.29, 1.0), (0.13, 0.95), (0.0, 0.86)]]),
    ((0.8, 1.0), &[[(0.8, 0.67), (0.8, 0.33), (0.8, 0.0)], [(0.53, 0.24), (0.27, 0.48), (0.0, 0.72)], [(0.35, 0.72), (0.7, 0.72), (1.05, 0.72)]]),
    ((0.93, 0.0), &[[(0.66, 0.0), (0.4, 0.0), (0.13, 0.0)], [(0.11, 0.14), (0.09, 0.29), (0.07, 0.43)], [(0.2, 0.38), (0.34, 0.36), (0.48, 0.36)], [(0.81, 0.36), (1.0, 0.48), (1.0, 0.68)], [(1.0, 0.88), (0.8, 1.0), (0.48, 1.0)], [(0.29, 1.0), (0.13, 0.95), (0.0, 0.86)]]),
    ((0.9, 0.08), &[[(0.78, 0.03), (0.68, 0.0), (0.56, 0.0)], [(0.2, 0.0), (0.0, 0.24), (0.0, 0.62)], [(0.0, 0.86), (0.19, 1.0), (0.5, 1.0)], [(0.81, 1.0), (1.0, 0.88), (1.0, 0.69)], [(1.0, 0.5), (0.81, 0.4), (0.53, 0.4)], [(0.25, 0.4), (0.05, 0.5), (0.0, 0.64)]]),
    ((0.0, 0.0), &[[(0.33, 0.0), (0.67, 0.0), (1.0, 0.0)], [(0.79, 0.33), (0.55, 0.67), (0.36, 1.0)]]),
    ((0.5, 0.47), &[[(0.22, 0.47), (0.07, 0.38), (0.07, 0.24)], [(0.07, 0.1), (0.23, 0.0), (0.5, 0.0)], [(0.77, 0.0), (0.93, 0.1), (0.93, 0.24)], [(0.93, 0.38), (0.78, 0.47), (0.5, 0.47)], [(0.19, 0.47), (0.0, 0.57), (0.0, 0.73)], [(0.0, 0.89), (0.19, 1.0), (0.5, 1.0)], [(0.81, 1.0), (1.0, 0.89), (1.0, 0.73)], [(1.0, 0.57), (0.81, 0.47), (0.5, 0.47)]]),
    ((0.1, 0.92), &[[(0.22, 0.97), (0.32, 1.0), (0.44, 1.0)], [(0.8, 1.0), (1.0, 0.76), (1.0, 0.38)], [(1.0, 0.14), (0.81, 0.0), (0.5, 0.0)], [(0.19, 0.0), (0.0, 0.12), (0.0, 0.31)], [(0.0, 0.5), (0.19, 0.6), (0.47, 0.6)], [(0.75, 0.6), (0.95, 0.5), (1.0, 0.36)]]),
];

fn digit(pb: &mut PathBuilder, d: usize, at: (f32, f32), w: f32, h: f32) {
    let Some((start, curves)) = DIGITS.get(d) else { return };
    let p = |q: (f32, f32)| (at.0 + q.0 * w, at.1 + q.1 * h);
    let start = p(*start);
    pb.move_to(start.0, start.1);
    for [a, b, to] in *curves {
        let (a, b, to) = (p(*a), p(*b), p(*to));
        pb.cubic_to(a.0, a.1, b.0, b.1, to.0, to.1);
    }
}

/// The arrowhead's two barb end points for an arrow `from → to`.
fn arrow_barbs(from: (f32, f32), to: (f32, f32), width: f32) -> [(f32, f32); 2] {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let head = (width * 4.5).max(12.0).min(len * 0.6);
    let spread = 0.5f32; // ~29°
    let (c, s) = (spread.cos(), spread.sin());
    let back = |sign: f32| (to.0 - head * (ux * c - sign * uy * s), to.1 - head * (uy * c + sign * ux * s));
    [back(1.0), back(-1.0)]
}

/// Paints `mark` onto `img`, anti-aliased (nothing for a hidden area).
pub fn annotate(img: &mut image::RgbaImage, mark: &Annotation) {
    let (w, h) = img.dimensions();
    // Opaque screenshots: straight RGBA equals premultiplied.
    let Some(mut pixmap) = PixmapMut::from_bytes(img.as_mut(), w, h) else { return };
    for layer in mark.layers() {
        let [r, g, b, a] = layer.color;
        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        paint.set_color_rgba8(r, g, b, a);
        pixmap.fill_path(&layer.path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn mark(kind: AnnotationKind, width: f32) -> Annotation {
        let mut a = Annotation::new(kind, (20.0, 20.0), RED, width);
        a.to = (80.0, 80.0);
        if !a.trail.is_empty() {
            a.trail = vec![(20.0, 20.0), (50.0, 30.0), (60.0, 70.0), (80.0, 80.0)];
        }
        a
    }

    fn black() -> image::RgbaImage {
        image::RgbaImage::from_pixel(100, 100, image::Rgba([0, 0, 0, 255]))
    }

    #[test]
    fn draws_each_mark_and_stays_opaque() {
        use AnnotationKind::*;
        for (kind, width) in [(Pen, 4.0), (Highlighter, 14.0), (Arrow, 4.0), (Rect, 4.0), (Ellipse, 4.0), (Step(1), 14.0), (Step(42), 14.0), (Step(108), 14.0)] {
            let mut img = black();
            annotate(&mut img, &mark(kind, width));
            let red = img.pixels().filter(|p| p.0[0] > 80 && p.0[1] < 60).count();
            assert!(red > 50, "{kind:?} painted {red} red pixels");
            assert!(img.pixels().all(|p| p.0[3] == 255), "{kind:?} stays opaque");
        }
    }

    #[test]
    fn a_highlighter_is_as_light_where_it_crosses_itself() {
        let mut img = black();
        let mut a = mark(AnnotationKind::Highlighter, 12.0);
        a.trail = vec![(10.0, 50.0), (90.0, 50.0), (90.0, 90.0), (50.0, 90.0), (50.0, 10.0)];
        annotate(&mut img, &a);
        let most = img.pixels().map(|p| p.0[0]).max().unwrap_or(0);
        assert!((100..=110).contains(&most), "{most}");
    }

    #[test]
    fn a_hidden_area_is_the_same_pixels_on_screen_and_in_the_picture() {
        for scale in [1.0, 1.1, 1.2, 1.25, 4.0 / 3.0, 1.5, 1.7, 2.0] {
            for crop in [(0, 0), (1, 1), (13, 7), (333, 211)] {
                for edge in 0..200 {
                    let edge = 300.0 + edge as f32 * 0.25;
                    let a = Annotation { to: (edge, edge), ..Annotation::new(AnnotationKind::Hide(Hide::Blur), (edge + 40.0, edge + 20.0), RED, 8.0) };
                    let (l, t, r, b) = a.pixels(scale);
                    let (x, y) = (crop.0 as f32, crop.1 as f32);
                    assert_eq!(a.placed(crop, scale).pixels(1.0), ((l - x).max(0.0), (t - y).max(0.0), r - x, b - y), "{scale} {crop:?} {edge}");
                }
            }
        }
        // 25 at 1.2 is a hair over 30: the column it touches is hidden too.
        let a = Annotation { to: (25.0, 25.0), ..Annotation::new(AnnotationKind::Hide(Hide::Blur), (5.0, 5.0), RED, 8.0) };
        assert_eq!(a.placed((1, 0), 1.2).to.0 + 1.0, a.pixels(1.2).2);
    }

    #[test]
    fn a_step_shows_its_number_inside_its_disc() {
        for number in [1, 7, 10, 88, 123] {
            let mut img = black();
            let a = Annotation::new(AnnotationKind::Step(number), (50.0, 50.0), RED, 30.0);
            annotate(&mut img, &a);
            let digits = a.layers().pop().expect("the number");
            let bounds = digits.path.bounds();
            let far = [(bounds.left(), bounds.top()), (bounds.right(), bounds.bottom())].map(|p| ((p.0 - 50.0).powi(2) + (p.1 - 50.0).powi(2)).sqrt());
            assert!(far.iter().all(|d| *d < 30.0 * 0.9), "{number}: {far:?}");
            assert!(img.pixels().filter(|p| p.0[1] > 200).count() > 60, "{number} is readable");
        }
    }

    #[test]
    fn a_mark_is_the_same_at_another_scale() {
        let a = mark(AnnotationKind::Pen, 4.0).placed((20, 20), 2.0);
        assert_eq!((a.from, a.to, a.width), ((20.0, 20.0), (140.0, 140.0), 8.0));
        assert_eq!(a.trail[1], (80.0, 40.0));
    }

    #[test]
    fn arrow_barbs_point_back() {
        let [a, b] = arrow_barbs((0.0, 0.0), (100.0, 0.0), 4.0);
        assert!(a.0 < 100.0 && b.0 < 100.0);
        assert!((a.1 + b.1).abs() < 1e-3, "symmetric");
    }
}
