//! The liquid edge frame: the bar strip, its concave screen-corner flares and
//! a dashboard panel pouring out of it.
//!
//! ```text
//!  ┌──────────────────────────────────────────────────────┐  ← screen top
//!  │                       bar strip                      │
//!  ╰╮            ╭─╮                    ╭─╮            ╭╯   ← flares
//!               │   panel (springs)   │
//!               ╰─────────────────────╯
//! ```
//!
//! Everything is drawn with GPUI's SDF quads (analytically anti-aliased, no
//! tessellation jaggies). Concave flares are an SDF border ring clipped to a
//! square. Fills are opaque, so adjoining pieces overlap without seams.

use gpui::{AnyElement, Bounds, ContentMask, Corners, Hsla, IntoElement, ParentElement as _, Pixels, Styled, Window, div, outline, point, px, size};

/// Shapes thinner than this (logical px) are not drawn at all.
const MIN_VISIBLE_PX: f32 = 0.5;
/// Anti-aliasing slack added to a flare's SDF ring, in px.
const FLARE_AA_SLACK_PX: f32 = 1.5;
/// Opaque pieces overlap their neighbour by this much to hide seams, in px.
const SEAM_OVERLAP_PX: f32 = 1.0;
/// Screen-corner flares never exceed this fraction of the bar width.
const MAX_SCREEN_FLARE_FRACTION: f32 = 0.25;
/// Panels narrower than this (px) are treated as closed.
const MIN_PANEL_W_PX: f32 = 1.0;

/// Snaps a logical coordinate to the physical pixel grid. Adjoining opaque
/// shapes whose shared edge falls mid-pixel each half-cover that pixel and
/// leave a faint seam (very visible at fractional scales like 1.5×); snapping
/// both sides to the same device pixel makes joins invisible.
pub fn snap(v: f32, scale: f32) -> f32 {
    if scale <= 0.0 { v } else { (v * scale).round() / scale }
}

/// Snaps a rect by its edges (so neighbours sharing an edge agree).
pub fn snap_rect(x: f32, y: f32, w: f32, h: f32, scale: f32) -> (f32, f32, f32, f32) {
    let (x0, y0) = (snap(x, scale), snap(y, scale));
    let (x1, y1) = (snap(x + w, scale), snap(y + h, scale));
    (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// A dashboard panel hanging from the bar.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PanelShape {
    pub x: f32,
    pub width: f32,
    /// Height below the bar strip.
    pub height: f32,
    /// Bottom corner radius.
    pub radius: f32,
    /// Concave flare radius where the panel meets the bar.
    pub flare: f32,
}

/// Geometry of the whole frame, in surface-local logical pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameShape {
    pub width: f32,
    pub bar_height: f32,
    /// Concave flare radius at the screen corners (0 disables).
    pub screen_flare: f32,
    pub panel: Option<PanelShape>,
}

/// Which corner of its bounding square a concave flare's arc is centered on.
/// The filled region hugs the *opposite* corner.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FlareCenter {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Screen edge a drawer is attached to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// A drawer attached to a screen edge (or to the bar), with rounded free
/// corners and concave flares where it meets the edge. `x, y, w, h` is the
/// drawer rect in surface coordinates; flares extend outside it along the
/// attached edge.
#[allow(clippy::too_many_arguments)]
pub fn edge_drawer(edge: Edge, x: f32, y: f32, w: f32, h: f32, radius: f32, flare: f32, color: Hsla) -> AnyElement {
    edge_drawer_snapped(edge, x, y, w, h, radius, flare, color, 0.0)
}

/// [`edge_drawer`] with geometry snapped to the device pixel grid at `scale`.
#[allow(clippy::too_many_arguments)]
pub fn edge_drawer_snapped(edge: Edge, x: f32, y: f32, w: f32, h: f32, radius: f32, flare: f32, color: Hsla, scale: f32) -> AnyElement {
    edge_drawer_ends(edge, x, y, w, h, DrawerEnd::flared(radius, flare), DrawerEnd::flared(radius, flare), color, scale)
}

/// One end of an [`edge_drawer_ends`] drawer along its edge (left / top
/// first): the radius of its free corner and the flare where it meets the
/// edge. An end that butts against another piece (a sidebar joined to the
/// notch) is square with no flare.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DrawerEnd {
    pub radius: f32,
    pub flare: f32,
}

impl DrawerEnd {
    /// An end with a free corner of `radius` and a `flare` into the edge.
    pub const fn flared(radius: f32, flare: f32) -> Self {
        Self { radius, flare }
    }

    /// Butts against a neighbour: square, no flare.
    pub const BUTT: DrawerEnd = DrawerEnd { radius: 0.0, flare: 0.0 };
}

/// Where an [`edge_drawer_ends`] drawer's pieces go.
pub(crate) struct DrawerParts {
    pub(crate) body: Bounds<Pixels>,
    pub(crate) corners: Corners<Pixels>,
    /// `(x, y, radius, arc centre)` of the start and end flares.
    pub(crate) flares: [(f32, f32, f32, FlareCenter); 2],
}

/// The pieces of an [`edge_drawer_ends`] drawer; `None` while it is too
/// small to show.
#[allow(clippy::too_many_arguments)]
pub(crate) fn drawer_parts(edge: Edge, x: f32, y: f32, w: f32, h: f32, start: DrawerEnd, end: DrawerEnd, scale: f32) -> Option<DrawerParts> {
    let (x, y, w, h) = snap_rect(x, y, w, h, scale);
    if w < MIN_VISIBLE_PX || h < MIN_VISIBLE_PX {
        return None;
    }
    let along = match edge {
        Edge::Top | Edge::Bottom => h,
        Edge::Left | Edge::Right => w,
    };
    let across = match edge {
        Edge::Top | Edge::Bottom => w,
        Edge::Left | Edge::Right => h,
    };
    let radius = |e: DrawerEnd| px(e.radius.min(along / 2.0).min(across / 2.0).max(0.0));
    // Flares shrink as the drawer emerges so they never outgrow it.
    let flare = |e: DrawerEnd| snap(e.flare, scale).min(along).max(0.0);
    let (rs, re, fs, fe) = (radius(start), radius(end), flare(start), flare(end));
    let square = Corners::<Pixels>::default();
    let (corners, flares) = match edge {
        Edge::Top => (
            Corners { bottom_left: rs, bottom_right: re, ..square },
            [(x - fs, y, fs, FlareCenter::BottomLeft), (x + w, y, fe, FlareCenter::BottomRight)],
        ),
        Edge::Bottom => (
            Corners { top_left: rs, top_right: re, ..square },
            [(x - fs, y + h - fs, fs, FlareCenter::TopLeft), (x + w, y + h - fe, fe, FlareCenter::TopRight)],
        ),
        Edge::Left => (
            Corners { top_right: rs, bottom_right: re, ..square },
            [(x, y - fs, fs, FlareCenter::TopRight), (x, y + h, fe, FlareCenter::BottomRight)],
        ),
        Edge::Right => (
            Corners { top_left: rs, bottom_left: re, ..square },
            [(x + w - fs, y - fs, fs, FlareCenter::TopLeft), (x + w - fe, y + h, fe, FlareCenter::BottomLeft)],
        ),
    };
    let body = Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
    Some(DrawerParts { body, corners, flares })
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DrawerFill {
    pub body: Hsla,
    pub flare: Hsla,
}

impl DrawerFill {
    pub const fn uniform(color: Hsla) -> Self {
        Self { body: color, flare: color }
    }

    pub const fn split(body: Hsla, flare: Hsla) -> Self {
        Self { body, flare }
    }
}

impl From<Hsla> for DrawerFill {
    fn from(color: Hsla) -> Self {
        Self::uniform(color)
    }
}

/// [`edge_drawer_snapped`] with each end shaped on its own.
#[allow(clippy::too_many_arguments)]
pub fn edge_drawer_ends(edge: Edge, x: f32, y: f32, w: f32, h: f32, start: DrawerEnd, end: DrawerEnd, fill: impl Into<DrawerFill>, scale: f32) -> AnyElement {
    let Some(DrawerParts { body, corners, flares: [a, b] }) = drawer_parts(edge, x, y, w, h, start, end, scale) else {
        return div().into_any_element();
    };
    let fill = fill.into();
    let flare = |(x, y, r, center)| concave_flare(x, y, r, center, fill.flare);
    let body = div()
        .absolute()
        .left(body.origin.x)
        .top(body.origin.y)
        .w(body.size.width)
        .h(body.size.height)
        .bg(fill.body)
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right);
    div().absolute().top_0().left_0().size_full().child(body).child(flare(a)).child(flare(b)).into_any_element()
}

/// A concave fillet: the `r×r` square at `(x, y)` filled with `color`
/// everywhere *outside* the quarter circle of radius `r` centered on the
/// chosen bottom corner. Built as an SDF border ring clipped by the square,
/// so the arc is as smooth as any rounded rect.
pub fn concave_flare(x: f32, y: f32, r: f32, center: FlareCenter, color: Hsla) -> AnyElement {
    concave_flare_overlapping(x, y, r, center, color, 0.0)
}

/// A flare with a smaller circular hole, but the same bounds and arc centre.
/// Internal joins can overlap their neighbour's antialiasing without painting
/// the whole corner square over its content. `overlap` is in logical pixels.
pub fn concave_flare_overlapping(x: f32, y: f32, r: f32, center: FlareCenter, color: Hsla, overlap: f32) -> AnyElement {
    if r <= 0.0 {
        return div().into_any_element();
    }
    // The ring must cover from radius r out to the square's far corner
    // (r·√2), plus a pixel of slack for anti-aliasing.
    let (outer, ring) = flare_ring(r, overlap);
    let (cx, cy) = match center {
        FlareCenter::TopLeft => (0.0, 0.0),
        FlareCenter::TopRight => (r, 0.0),
        FlareCenter::BottomLeft => (0.0, r),
        FlareCenter::BottomRight => (r, r),
    };
    let mut circle = div()
        .absolute()
        .left(px(cx - outer))
        .top(px(cy - outer))
        .size(px(outer * 2.0))
        .rounded_full()
        .border_color(color);
    let width: gpui::AbsoluteLength = px(ring).into();
    let widths = &mut circle.style().border_widths;
    widths.top = Some(width);
    widths.right = Some(width);
    widths.bottom = Some(width);
    widths.left = Some(width);
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .size(px(r))
        .overflow_hidden()
        .child(circle)
        .into_any_element()
}

/// Paints a [`concave_flare`] over `square`, from another element's paint.
pub fn paint_concave_flare(window: &mut Window, square: Bounds<Pixels>, center: FlareCenter, color: Hsla) {
    let r = square.size.width;
    let (outer, ring) = flare_ring(f32::from(r), 0.0);
    let (outer, ring) = (px(outer), px(ring));
    let at = |far: bool| if far { r } else { px(0.0) };
    let arc = match center {
        FlareCenter::TopLeft => (at(false), at(false)),
        FlareCenter::TopRight => (at(true), at(false)),
        FlareCenter::BottomLeft => (at(false), at(true)),
        FlareCenter::BottomRight => (at(true), at(true)),
    };
    let arc = point(square.origin.x + arc.0, square.origin.y + arc.1);
    let circle = Bounds { origin: point(arc.x - outer, arc.y - outer), size: size(outer * 2.0, outer * 2.0) };
    let mask = ContentMask { bounds: square, corner_radii: Corners::default() };
    window.with_content_mask(Some(mask), |window| {
        window.paint_quad(outline(circle, color, gpui::BorderStyle::Solid).corner_radii(outer).border_widths(ring));
    });
}

/// Widen inward only: changing the outer circle would change the flare's box.
fn flare_ring(radius: f32, overlap: f32) -> (f32, f32) {
    let ring = radius * (std::f32::consts::SQRT_2 - 1.0) + FLARE_AA_SLACK_PX;
    (radius + ring, ring + overlap.clamp(0.0, radius))
}

impl FrameShape {
    /// Clamps radii so pieces never overlap awkwardly, whatever the animation
    /// state.
    fn sanitized(&self) -> (f32, Option<PanelShape>) {
        let r = self.screen_flare.clamp(0.0, self.width * MAX_SCREEN_FLARE_FRACTION);
        let panel = self.panel.and_then(|panel| {
            if panel.height < MIN_VISIBLE_PX || panel.width < MIN_PANEL_W_PX {
                return None;
            }
            let radius = panel.radius.min(panel.height / 2.0).min(panel.width / 2.0).max(0.0);
            let flare = panel.flare.min(panel.height - radius).max(0.0);
            // Keep the panel and its flares clear of the screen flares.
            let min_x = r + flare;
            let max_x = (self.width - r - flare - panel.width).max(min_x);
            Some(PanelShape { x: panel.x.clamp(min_x, max_x), radius, flare, ..panel })
        });
        (r, panel)
    }

    /// The panel rect after clamping, if visible (for content placement and
    /// input masking).
    pub fn resolved_panel(&self) -> Option<PanelShape> {
        self.sanitized().1
    }

    /// Builds the frame as positioned SDF elements filled with `color`.
    pub fn element(&self, color: Hsla) -> AnyElement {
        let (r, panel) = self.sanitized();
        let h = self.bar_height;
        let mut root = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(div().absolute().top_0().left_0().w(px(self.width)).h(px(h)).bg(color))
            .child(concave_flare(0.0, h, r, FlareCenter::BottomRight, color))
            .child(concave_flare(self.width - r, h, r, FlareCenter::BottomLeft, color));
        if let Some(PanelShape { x, width, height, radius, flare }) = panel {
            root = root
                .child(
                    div()
                        .absolute()
                        // Overlap the bar by a pixel: opaque, so no seam.
                        .top(px(h - SEAM_OVERLAP_PX))
                        .left(px(x))
                        .w(px(width))
                        .h(px(height + SEAM_OVERLAP_PX))
                        .rounded_b(px(radius))
                        .bg(color),
                )
                .child(concave_flare(x - flare, h, flare, FlareCenter::BottomLeft, color))
                .child(concave_flare(x + width, h, flare, FlareCenter::BottomRight, color));
        }
        root.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Complementary half-covered pixels otherwise composite to only 75%.
    /// One device pixel of internal overlap makes the join opaque while the
    /// circle centre (and content there) remains outside the painted ring.
    #[test]
    fn internal_flare_overlap_closes_antialiasing_without_filling_the_hole() {
        let alpha = |distance: f32| (0.5 - distance).clamp(0.0, 1.0);
        assert_eq!(alpha(0.0) + alpha(0.0) * (1.0 - alpha(0.0)), 0.75);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let radius = snap(18.0, scale);
            let (outer, ring) = flare_ring(radius, 1.0 / scale);
            assert_eq!(outer, flare_ring(radius, 0.0).0);
            let inner = outer - ring;
            assert!((inner - (radius - 1.0 / scale)).abs() < 1e-4);
            assert_eq!(alpha(inner * scale), 0.0, "content at the arc centre must stay uncovered");
            for distance in [-0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75] {
                let bar = alpha(distance);
                let complement = alpha(-distance - (radius - inner) * scale);
                let joined = complement + bar * (1.0 - complement);
                assert!((joined - 1.0).abs() < 1e-5, "{scale}x: a translucent seam remains at {distance}");
            }
        }
    }

    #[test]
    fn snapping_aligns_shared_edges() {
        // At 1.5×, 13.4 and 13.2 both land on device pixel 20 → 13.333.
        assert!((snap(13.4, 1.5) - snap(13.2, 1.5)).abs() < 1e-6);
        let (x, _, w, _) = snap_rect(10.1, 0.0, 20.3, 5.0, 1.5);
        assert!((x * 1.5 - (x * 1.5).round()).abs() < 1e-4);
        assert!(((x + w) * 1.5 - ((x + w) * 1.5).round()).abs() < 1e-4);
        assert_eq!(snap(7.25, 0.0), 7.25);
    }

    #[test]
    fn panel_is_clamped_clear_of_screen_flares() {
        let shape = FrameShape {
            width: 1000.0,
            bar_height: 30.0,
            screen_flare: 14.0,
            panel: Some(PanelShape { x: 0.0, width: 420.0, height: 500.0, radius: 22.0, flare: 16.0 }),
        };
        let panel = shape.resolved_panel().unwrap();
        assert_eq!(panel.x, 30.0);
        let right = FrameShape { panel: Some(PanelShape { x: 900.0, ..panel }), ..shape };
        assert_eq!(right.resolved_panel().unwrap().x, 1000.0 - 14.0 - 16.0 - 420.0);
    }

    #[test]
    fn tiny_panels_shrink_their_radii() {
        let shape = FrameShape {
            width: 1000.0,
            bar_height: 30.0,
            screen_flare: 14.0,
            panel: Some(PanelShape { x: 300.0, width: 120.0, height: 10.0, radius: 22.0, flare: 16.0 }),
        };
        let panel = shape.resolved_panel().unwrap();
        assert!(panel.radius <= 5.0 && panel.flare <= 5.0 + 1e-4);
        let closed = FrameShape { panel: Some(PanelShape { height: 0.1, ..panel }), ..shape };
        assert!(closed.resolved_panel().is_none());
    }

    #[test]
    fn drawer_fill_supports_uniform_and_split_colors() {
        let body = gpui::hsla(0.5, 0.4, 0.3, 0.62);
        let flare = gpui::hsla(0.5, 0.4, 0.3, 1.0);
        let uniform: DrawerFill = body.into();
        assert_eq!(uniform, DrawerFill::uniform(body));
        assert_eq!(uniform.body, body);
        assert_eq!(uniform.flare, body);
        let split = DrawerFill::split(body, flare);
        assert_eq!(split.body, body);
        assert_eq!(split.flare, flare);
    }
}
