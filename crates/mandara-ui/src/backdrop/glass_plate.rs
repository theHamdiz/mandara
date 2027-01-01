//! Liquid glass on the desktop itself: widget plates and the date pill, in
//! the planes the wallpaper thread paints ([`mandara_glass::Plate`]).

use mandara_glass::{Canvas, Plate};
use tiny_skia::{FillRule, Mask, Path, PathSegment, PixmapMut, Transform};

/// Straight pieces a curve is taken apart into.
const PIECES: usize = 8;

/// Paints `path` (in `pm`'s px) as glass. `origin`: where `pm`'s corner is on
/// the display, px.
pub fn paint(pm: &mut PixmapMut<'_>, glass: &Plate, origin: (f32, f32), path: &Option<Path>, opacity: f32) {
    let Some(path) = path else { return };
    let size = (pm.width(), pm.height());
    let Some(mut cover) = Mask::new(size.0, size.1) else { return };
    cover.fill_path(path, FillRule::Winding, true, Transform::identity());
    let bounds = path.bounds();
    glass.paint(&mut Canvas { pixels: pm.data_mut(), size, origin }, cover.data(), &outline(path), bounds.width().min(bounds.height()), opacity);
}

/// The path's contours as closed lines.
fn outline(path: &Path) -> Vec<Vec<[f32; 2]>> {
    let mut lines: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut last = [0.0; 2];
    for segment in path.segments() {
        let to = match segment {
            PathSegment::MoveTo(p) => {
                lines.push(Vec::with_capacity(PIECES * 4 + 4));
                [p.x, p.y]
            }
            PathSegment::LineTo(p) => [p.x, p.y],
            PathSegment::QuadTo(a, p) => {
                let Some(line) = lines.last_mut() else { continue };
                curve(line, |t| std::array::from_fn(|i| {
                    let s = 1.0 - t;
                    s * s * last[i] + 2.0 * s * t * [a.x, a.y][i] + t * t * [p.x, p.y][i]
                }));
                [p.x, p.y]
            }
            PathSegment::CubicTo(a, b, p) => {
                let Some(line) = lines.last_mut() else { continue };
                curve(line, |t| std::array::from_fn(|i| {
                    let s = 1.0 - t;
                    s * s * s * last[i] + 3.0 * s * s * t * [a.x, a.y][i] + 3.0 * s * t * t * [b.x, b.y][i] + t * t * t * [p.x, p.y][i]
                }));
                [p.x, p.y]
            }
            PathSegment::Close => continue,
        };
        if let Some(line) = lines.last_mut() {
            line.push(to);
        }
        last = to;
    }
    lines
}

/// The points between a curve's ends.
fn curve(line: &mut Vec<[f32; 2]>, at: impl Fn(f32) -> [f32; 2]) {
    line.extend((1..PIECES).map(|i| at(i as f32 / PIECES as f32)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outline_follows_its_path() {
        let circle = crate::lock::paint::rounded_rect(10.0, 10.0, 40.0, 40.0, 20.0);
        let lines = outline(&circle.unwrap());
        assert_eq!(lines.len(), 1);
        for p in &lines[0] {
            let r = (p[0] - 30.0).hypot(p[1] - 30.0);
            assert!((r - 20.0).abs() < 0.1, "{p:?} is {r} from the middle");
        }
    }
}
