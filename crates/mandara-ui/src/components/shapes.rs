//! Material 3 Expressive shapes (cookie, clover, flower, burst) for round
//! buttons and badges: the bar's icon items (`bar.icon_shape`) and the
//! side bars' pill items.
//!
//! A wavy shape is one closed curve ([`mandara_core::shape`]), round on its
//! lobes and round between them: no notch, no corner. GPUI rasterizes it
//! once per size and keeps it with the icons, so a frame places one sprite,
//! in any colour, see-through ones too. The outlines are written out once
//! per process ([`svg`]).
//!
//! Four more are a single rounded rectangle ([`Shape::frame`]): the circle,
//! the squircle, the arch and the pill, one quad each.

use std::sync::OnceLock;

use gpui::{App, Bounds, Pixels, SharedString, TransformationMatrix, Window, point, px, size};
use mandara_core::ToGpui as _;
use mandara_core::shape::Shape as Outline;
use mandara_theme::Color;

/// A Material 3 Expressive shape.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Circle,
    /// Nine soft lobes.
    Cookie,
    /// Four round leaves on the diagonals.
    Clover,
    /// Eight round petals.
    Flower,
    /// Twelve small waves.
    Burst,
    /// Eight soft rays.
    Sunny,
    /// A square with wide soft corners.
    Squircle,
    /// Round on top, standing on a flat foot.
    Arch,
    /// A lying capsule.
    Pill,
}

/// A shape drawn as one rounded rectangle, in shares of the side of its
/// square: its size and the radii of its top and bottom corners.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Frame {
    pub w: f32,
    pub h: f32,
    pub top: f32,
    pub bottom: f32,
}

/// A plate's outline is its identity: an icon keeps its shape at every size
/// and in every look, so neither the corner scale nor a setting moves these
/// shares. Each leaves room for a glyph of half its side.
///
/// A little short of the square, so it looks as large as the circle beside
/// it, and round enough to never pass for a card.
const SQUIRCLE: Frame = Frame { w: 0.94, h: 0.94, top: 0.32, bottom: 0.32 };
/// Half its width on top, a full arc; the foot is only softened, so it reads
/// as standing.
const ARCH: Frame = Frame { w: 0.9, h: 0.96, top: 0.45, bottom: 0.18 };
/// As wide as the square, its ends half its height: a full capsule.
const PILL: Frame = Frame { w: 1.0, h: 0.74, top: 0.37, bottom: 0.37 };

const CIRCLE: Frame = Frame { w: 1.0, h: 1.0, top: 0.5, bottom: 0.5 };

/// A wavy shape: its lobes, how deep the waves between them are (of the
/// radius) and how far it is turned (radians, clockwise; the first lobe
/// points up).
#[derive(Copy, Clone, Debug)]
struct Wave {
    lobes: u32,
    depth: f32,
    turn: f32,
}

impl Shape {
    pub const ALL: [Shape; 9] = [Shape::Circle, Shape::Cookie, Shape::Clover, Shape::Flower, Shape::Burst, Shape::Sunny, Shape::Squircle, Shape::Arch, Shape::Pill];

    /// The one rounded rectangle it is, if it is not wavy.
    pub const fn frame(self) -> Option<Frame> {
        match self {
            Shape::Circle => Some(CIRCLE),
            Shape::Squircle => Some(SQUIRCLE),
            Shape::Arch => Some(ARCH),
            Shape::Pill => Some(PILL),
            _ => None,
        }
    }

    /// How its outline waves. Deep enough to tell the shapes apart, flat
    /// enough that the valleys stay as round as the lobes.
    const fn wave(self) -> Option<Wave> {
        Some(match self {
            Shape::Cookie => Wave { lobes: 9, depth: 0.066, turn: 0.0 },
            Shape::Clover => Wave { lobes: 4, depth: 0.24, turn: std::f32::consts::FRAC_PI_4 },
            Shape::Flower => Wave { lobes: 6, depth: 0.14, turn: 0.0 },
            Shape::Burst => Wave { lobes: 12, depth: 0.05, turn: 0.0 },
            Shape::Sunny => Wave { lobes: 8, depth: 0.10, turn: 0.0 },
            Shape::Circle | Shape::Squircle | Shape::Arch | Shape::Pill => return None,
        })
    }

    /// Whether a wavy shape covers a point, in halves of its side from its
    /// middle.
    #[cfg(test)]
    pub(crate) fn holds(self, x: f32, y: f32) -> bool {
        let Some(wave) = self.wave() else {
            return false;
        };
        let (x, y, points) = (BOX / 2.0 * (1.0 + x), BOX / 2.0 * (1.0 + y), outline(wave));
        let crossed = points.iter().zip(points.iter().cycle().skip(1)).filter(|(a, b)| (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0);
        crossed.count() % 2 == 1
    }

    /// Where the asset source serves a wavy shape.
    const fn asset_path(self) -> Option<&'static str> {
        match self {
            Shape::Cookie => Some("shapes/cookie.svg"),
            Shape::Clover => Some("shapes/clover.svg"),
            Shape::Flower => Some("shapes/flower.svg"),
            Shape::Burst => Some("shapes/burst.svg"),
            Shape::Sunny => Some("shapes/sunny.svg"),
            Shape::Circle | Shape::Squircle | Shape::Arch | Shape::Pill => None,
        }
    }
}

/// The side of an outline's view box.
const BOX: f32 = 100.0;

/// The outline of `wave`, filling the view box.
fn outline(wave: Wave) -> Vec<(f32, f32)> {
    let half = BOX / 2.0;
    let (sin, cos) = wave.turn.sin_cos();
    let mut points = Outline::Cookie { lobes: wave.lobes, depth: wave.depth }.outline(BOX, BOX);
    for (x, y) in &mut points {
        let (dx, dy) = (*x - half, *y - half);
        (*x, *y) = (dx * cos - dy * sin, dx * sin + dy * cos);
    }
    let reach = points.iter().fold(1.0f32, |m, (x, y)| m.max(x.abs()).max(y.abs()));
    points.iter().map(|(x, y)| (half + x / reach * half, half + y / reach * half)).collect()
}

/// The single-colour picture at `path`, written on first use and kept.
pub fn svg(path: &str) -> Option<&'static str> {
    use std::fmt::Write as _;
    static SVGS: OnceLock<[String; Shape::ALL.len()]> = OnceLock::new();
    let at = Shape::ALL.iter().position(|s| s.asset_path() == Some(path))?;
    let all = SVGS.get_or_init(|| {
        Shape::ALL.map(|shape| {
            let Some(wave) = shape.wave() else {
                return String::new();
            };
            let points = outline(wave);
            let mut d = String::with_capacity(points.len() * 14 + 120);
            let _ = write!(d, r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {BOX} {BOX}"><path fill="black" d=""#);
            for (i, (x, y)) in points.iter().enumerate() {
                let _ = write!(d, "{}{x:.2} {y:.2}", if i == 0 { "M" } else { "L" });
            }
            d.push_str(r#"Z"/></svg>"#);
            d
        })
    });
    Some(&all[at])
}

/// Paints `shape` in `color` centred in `bounds`, as large as its shorter
/// side.
pub fn paint(window: &mut Window, bounds: Bounds<Pixels>, shape: Shape, color: Color, cx: &App) {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let d = w.min(h);
    if d <= 0.0 {
        return;
    }
    let (x, y) = (f32::from(bounds.origin.x) + (w - d) / 2.0, f32::from(bounds.origin.y) + (h - d) / 2.0);
    let fill = color.hsla();
    if let Some(f) = shape.frame() {
        let b = Bounds::new(point(px(x + d * (1.0 - f.w) / 2.0), px(y + d * (1.0 - f.h) / 2.0)), size(px(d * f.w), px(d * f.h)));
        let (top, bottom) = (px(d * f.top), px(d * f.bottom));
        window.paint_subpixel_quad(gpui::fill(b, fill).corner_radii(gpui::Corners { top_left: top, top_right: top, bottom_left: bottom, bottom_right: bottom }));
        return;
    }
    let Some(path) = shape.asset_path() else { return };
    // A size between two pixels (a button growing under the pointer) scales
    // the next whole one instead of rasterizing every step.
    let side = d.ceil();
    let at = Bounds::new(point(px(x - (side - d) / 2.0), px(y - (side - d) / 2.0)), size(px(side), px(side)));
    let fit = if side == d {
        TransformationMatrix::unit()
    } else {
        let scale = window.scale_factor();
        let middle = at.center();
        TransformationMatrix::unit().translate(middle.scale(scale)).scale(size(d / side, d / side)).translate(middle.scale(-scale))
    };
    // A plate is ground, not ink: nothing may lift its colour for contrast.
    window.with_text_guard(None, |window| {
        let _ = window.paint_svg(at, SharedString::new_static(path), None, fit, fill, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waves() -> impl Iterator<Item = (Shape, Wave)> {
        Shape::ALL.into_iter().filter_map(|s| Some((s, s.wave()?)))
    }

    #[test]
    fn every_shape_is_a_frame_or_a_served_outline() {
        for shape in Shape::ALL {
            assert_eq!(shape.frame().is_none(), shape.wave().is_some(), "{shape:?}");
            assert_eq!(shape.asset_path().is_some(), shape.wave().is_some(), "{shape:?}");
            if let Some(path) = shape.asset_path() {
                let text = svg(path).expect(path);
                assert!(text.starts_with("<svg") && text.ends_with("</svg>"));
                assert!(std::ptr::eq(text, svg(path).expect(path)), "written once");
                use gpui::AssetSource as _;
                assert!(crate::icons::MandaraAssets.load(path).expect(path).is_some(), "{path} is served");
            }
        }
        assert!(svg("shapes/none.svg").is_none());
        // A framed shape is one rectangle inside its square, as round as it
        // can be drawn.
        for f in Shape::ALL.into_iter().filter_map(Shape::frame) {
            assert!(f.w <= 1.0 && f.h <= 1.0 && f.top * 2.0 <= f.w && f.top + f.bottom <= f.h, "{f:?}");
        }
    }

    #[test]
    fn outlines_fill_their_box_and_are_mirror_symmetric() {
        for (shape, wave) in waves() {
            let points = outline(wave);
            let (mut low, mut high) = (f32::MAX, f32::MIN);
            for (x, y) in &points {
                low = low.min(*x).min(*y);
                high = high.max(*x).max(*y);
                let twin = points.iter().map(|(a, b)| (a + x - BOX).hypot(b - y)).fold(f32::MAX, f32::min);
                assert!(twin < 1.0, "{shape:?} reads the same both ways");
            }
            // (A shape with an odd number of lobes has one at the top and
            // none across from it.)
            assert!(low >= -0.01 && high <= BOX + 0.01 && high > BOX - 1.0, "{shape:?}: {low}..{high}");
        }
    }

    #[test]
    fn no_outline_has_a_notch_or_a_corner() {
        for (shape, wave) in waves() {
            let points = outline(wave);
            let n = points.len();
            for i in 0..n {
                let (a, b, c) = (points[i], points[(i + 1) % n], points[(i + 2) % n]);
                let turn = ((c.1 - b.1).atan2(c.0 - b.0) - (b.1 - a.1).atan2(b.0 - a.0) + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                assert!(turn.abs() < 0.45, "{shape:?}: turns by {turn} at {b:?}");
            }
        }
    }
}
