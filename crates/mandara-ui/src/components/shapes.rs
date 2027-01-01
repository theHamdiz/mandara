//! Material 3 Expressive shapes (cookie, clover, flower, burst) for round
//! buttons and badges: the bar's icon items (`bar.icon_shape`) and the
//! side bars' pill items.
//!
//! Each shape is the union of a body disc and a ring of lobe discs, all
//! painted as SDF circles: every edge is anti-aliased by the quad shader
//! itself (no tessellated path, no row bands), it costs one quad per disc,
//! and nothing is allocated. Neighbouring lobes overlap, so where they meet
//! the outline dips into a soft dent; the body fills the middle without
//! reaching past the dents. The discs overlap, so the shapes need an opaque
//! colour (the bar composites its item colour over its own fill first and
//! falls back to a plain circle over a see-through bar).
//!
//! Three more are a single rounded rectangle ([`Shape::frame`]): the
//! squircle, the arch and the pill, one quad each.
//!
//! A shape's unit discs are worked out once per shape and kept
//! ([`unit`]); a frame only scales them into place ([`discs`]).

use std::sync::OnceLock;

use gpui::{Bounds, Pixels, Window, point, px, size};
use mandara_core::ToGpui as _;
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
    /// Twelve small scallops.
    Burst,
    /// A disc with eight short round rays.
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

impl Shape {
    pub const ALL: [Shape; 9] = [Shape::Circle, Shape::Cookie, Shape::Clover, Shape::Flower, Shape::Burst, Shape::Sunny, Shape::Squircle, Shape::Arch, Shape::Pill];

    /// The one rounded rectangle it is, if it is not made of discs.
    pub const fn frame(self) -> Option<Frame> {
        match self {
            Shape::Squircle => Some(SQUIRCLE),
            Shape::Arch => Some(ARCH),
            Shape::Pill => Some(PILL),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Shape::Circle => 0,
            Shape::Cookie => 1,
            Shape::Clover => 2,
            Shape::Flower => 3,
            Shape::Burst => 4,
            Shape::Sunny => 5,
            Shape::Squircle => 6,
            Shape::Arch => 7,
            Shape::Pill => 8,
        }
    }

    /// How a shape is built: its lobes, their radius (of the shape's
    /// radius 1), the body's radius and where the first lobe points
    /// (radians from straight up, clockwise).
    fn spec(self) -> Spec {
        match self {
            Shape::Circle => Spec { lobes: 0, lobe: 0.0, body: 1.0, phase: 0.0 },
            Shape::Cookie => Spec { lobes: 9, lobe: 0.38, body: 0.86, phase: 0.0 },
            Shape::Clover => Spec { lobes: 4, lobe: 0.5, body: 0.66, phase: std::f32::consts::FRAC_PI_4 },
            Shape::Flower => Spec { lobes: 8, lobe: 0.32, body: 0.78, phase: 0.0 },
            Shape::Burst => Spec { lobes: 12, lobe: 0.24, body: 0.84, phase: 0.0 },
            Shape::Sunny => Spec { lobes: 10, lobe: 0.17, body: 0.8, phase: 0.0 },
            Shape::Squircle | Shape::Arch | Shape::Pill => Spec { lobes: 0, lobe: 0.0, body: 0.0, phase: 0.0 },
        }
    }
}

#[derive(Copy, Clone, Debug)]
struct Spec {
    lobes: u32,
    lobe: f32,
    body: f32,
    phase: f32,
}

/// The most discs a shape is made of (twelve lobes and the body).
pub const MAX_DISCS: usize = 13;

/// One disc: its centre and radius. In unit space a shape fills the
/// circle of radius 1 around the origin, y pointing down.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Disc {
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

/// A shape's discs in unit space and how many there are.
type UnitDiscs = ([Disc; MAX_DISCS], usize);

static UNITS: [OnceLock<UnitDiscs>; Shape::ALL.len()] = [const { OnceLock::new() }; Shape::ALL.len()];

fn build(shape: Shape) -> UnitDiscs {
    let s = shape.spec();
    let mut out = [Disc::default(); MAX_DISCS];
    if shape.frame().is_some() {
        return (out, 0);
    }
    out[0] = Disc { x: 0.0, y: 0.0, r: s.body };
    let ring = 1.0 - s.lobe;
    for i in 0..s.lobes as usize {
        let a = s.phase + std::f32::consts::TAU * i as f32 / s.lobes as f32;
        out[i + 1] = Disc { x: ring * a.sin(), y: -ring * a.cos(), r: s.lobe };
    }
    (out, 1 + s.lobes as usize)
}

/// `shape`'s discs in unit space, worked out on first use and kept (none
/// for a shape that is a [`Frame`]).
pub fn unit(shape: Shape) -> &'static [Disc] {
    let (discs, n) = UNITS[shape.index()].get_or_init(|| build(shape));
    &discs[..*n]
}

/// The discs of `shape` filling the `d`-wide square at `(x, y)`.
pub fn discs(shape: Shape, x: f32, y: f32, d: f32) -> impl Iterator<Item = Disc> {
    let half = d.max(0.0) / 2.0;
    let (cx, cy) = (x + half, y + half);
    unit(shape).iter().map(move |u| Disc { x: cx + u.x * half, y: cy + u.y * half, r: u.r * half })
}

/// Paints `shape` in `color` (opaque, see the module docs) centred in
/// `bounds`, as large as its shorter side.
pub fn paint(window: &mut Window, bounds: Bounds<Pixels>, shape: Shape, color: Color) {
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
    for disc in discs(shape, x, y, d) {
        let b = Bounds::new(point(px(disc.x - disc.r), px(disc.y - disc.r)), size(px(disc.r * 2.0), px(disc.r * 2.0)));
        window.paint_subpixel_quad(gpui::fill(b, fill).corner_radii(px(disc.r)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a unit-space point is inside the shape.
    fn inside(shape: Shape, x: f32, y: f32) -> bool {
        unit(shape).iter().any(|d| (x - d.x).hypot(y - d.y) <= d.r)
    }

    #[test]
    fn every_shape_fills_its_circle_and_no_more() {
        for shape in Shape::ALL.into_iter().filter(|s| s.frame().is_none()) {
            let discs = unit(shape);
            assert!(!discs.is_empty() && discs.len() <= MAX_DISCS);
            for d in discs {
                assert!(d.x.hypot(d.y) + d.r <= 1.0 + 1e-5, "{shape:?}: {d:?} stays inside the circle");
                assert!(d.r > 0.0);
            }
            // The middle and the tip pointing up are filled.
            assert!(inside(shape, 0.0, 0.0), "{shape:?}: the middle");
            let tip = if shape == Shape::Clover { (std::f32::consts::FRAC_1_SQRT_2 * 0.98, -std::f32::consts::FRAC_1_SQRT_2 * 0.98) } else { (0.0, -0.98) };
            assert!(inside(shape, tip.0, tip.1), "{shape:?}: its first lobe");
        }
        // A framed shape is one rectangle inside its square, as round as it
        // can be drawn.
        for f in Shape::ALL.into_iter().filter_map(Shape::frame) {
            assert!(f.w <= 1.0 && f.h <= 1.0 && f.top * 2.0 <= f.w && f.top + f.bottom <= f.h, "{f:?}");
        }
        assert!(unit(Shape::Arch).is_empty());
        // The sun's rays stand apart, each rooted in its disc.
        let s = Shape::Sunny.spec();
        let between = std::f32::consts::PI / s.lobes as f32;
        assert!((1.0 - s.lobe) * between.sin() > s.lobe && 1.0 - s.lobe * 2.0 < s.body);
        assert!(!inside(Shape::Sunny, 0.93 * between.sin(), -0.93 * between.cos()));
        // A circle is one disc.
        assert_eq!(unit(Shape::Circle), &[Disc { x: 0.0, y: 0.0, r: 1.0 }]);
    }

    #[test]
    fn lobed_shapes_dip_between_their_lobes_and_the_body_stays_inside() {
        for shape in [Shape::Cookie, Shape::Clover, Shape::Flower, Shape::Burst] {
            let s = shape.spec();
            let ring = 1.0 - s.lobe;
            let step = std::f32::consts::TAU / s.lobes as f32;
            for i in 0..s.lobes {
                // Halfway between two lobes, near the edge: outside (a dent).
                let a = s.phase + step * (i as f32 + 0.5);
                assert!(!inside(shape, 0.97 * a.sin(), -0.97 * a.cos()), "{shape:?}: a dent between lobes {i} and {}", i + 1);
                // Where neighbouring lobes meet is the dent's depth: the body
                // never reaches past it (else the dents would fill in).
                let half = ring * (step / 2.0).sin();
                let dent = ring * (step / 2.0).cos() + (s.lobe * s.lobe - half * half).max(0.0).sqrt();
                assert!(s.body <= dent + 1e-4, "{shape:?}: body {} inside the dent {dent}", s.body);
                assert!(s.lobe > half, "{shape:?}: neighbouring lobes overlap (no gaps)");
                // And every lobe overlaps the body (one connected shape).
                assert!(ring - s.lobe < s.body);
            }
        }
    }

    #[test]
    fn shapes_are_mirror_symmetric_so_they_read_the_same_both_ways() {
        for shape in Shape::ALL {
            for d in unit(shape) {
                assert!(unit(shape).iter().any(|e| (e.x + d.x).abs() < 1e-4 && (e.y - d.y).abs() < 1e-4 && (e.r - d.r).abs() < 1e-6), "{shape:?}: {d:?} has a mirror twin");
            }
        }
    }

    #[test]
    fn placed_discs_stay_in_their_square() {
        for shape in Shape::ALL {
            for (x, y, d) in [(10.0, 4.0, 40.0), (0.0, 0.0, 18.5), (-3.0, 7.0, 0.0)] {
                for disc in discs(shape, x, y, d) {
                    assert!(disc.x - disc.r >= x - 1e-3 && disc.x + disc.r <= x + d + 1e-3);
                    assert!(disc.y - disc.r >= y - 1e-3 && disc.y + disc.r <= y + d + 1e-3);
                }
            }
        }
    }
}
