//! The wallpaper picker's Rays and Arc layouts: their geometry, kept pure
//! so it is tested here, and [`Sprites`], the element that turns and cuts
//! their pictures on the GPU (GPUI's sprite geometry, a Mandara patch), so
//! no shaped copy of a wallpaper is ever made or cached.
//!
//! Positions are logical pixels in the picker's surface (its top-left is
//! the output's). Angles of rays are radians from straight down, growing
//! towards the right; a slot is a wallpaper's place relative to the focused
//! one (fractional while the picker's spring moves).

use gpui::{AnyElement, App, Bounds, Element, ElementId, GlobalElementId, HalfPlane, InspectorElementId, IntoElement, LayoutId, Pixels, Radians, SpriteGeometry, Window, point};

use super::{slot_center, slot_width};

// ── Rays ─────────────────────────────────────────────────────────────────

/// Where the rays meet: this far below the top edge (the hub badge sits on it).
pub(super) const RAYS_HUB_Y: f32 = 46.0;
/// Angle the focused ray spans at picker size 1.0 (degrees).
const RAYS_FOCUS_DEG: f32 = 30.0;
/// Angle of the rays next to it; each further one is [`RAYS_DECAY`] as wide.
const RAYS_SIDE_DEG: f32 = 19.0;
const RAYS_DECAY: f32 = 0.88;
/// Rays starting beyond this angle from straight down are not drawn: past
/// the horizontal they would only show as slivers along the top edge.
const RAYS_LIMIT_DEG: f32 = 98.0;
/// Most rays drawn on either side of the focused one.
const RAYS_MAX_REACH: isize = 10;
/// Width of the dark seam between two rays.
pub(super) const RAYS_SEAM: f32 = 4.0;

/// One ray: the angles of its two edges, `lo < hi`.
pub(super) type Span = (f32, f32);

/// The Rays layout: wedges fanning out from a hub at the top centre over the
/// whole output, the focused one widest and pointing straight down, the
/// others narrower towards the edges. Right-to-left languages fan the
/// following wallpapers out to the left.
#[derive(Copy, Clone, Debug)]
pub(super) struct Rays {
    pub hub: (f32, f32),
    screen: (f32, f32),
    focus: f32,
    side: f32,
    rtl: bool,
}

impl Rays {
    /// The fan on an output `w × h` at picker size `size`; `open` (0–1)
    /// narrows every ray while the picker opens or closes.
    pub fn new(w: f32, h: f32, size: f32, open: f32, rtl: bool) -> Self {
        let scale = size * open.clamp(0.05, 1.0);
        Self { hub: (w / 2.0, RAYS_HUB_Y), screen: (w, h), focus: RAYS_FOCUS_DEG.to_radians() * scale, side: RAYS_SIDE_DEG.to_radians() * scale, rtl }
    }

    /// The span of the ray `k` (a whole number of) slots from the focused one,
    /// left to right.
    fn span_ltr(&self, k: i32) -> Span {
        if k == 0 {
            return (-self.focus / 2.0, self.focus / 2.0);
        }
        let n = k.unsigned_abs() as i32 - 1;
        let lo = self.focus / 2.0 + self.side * (1.0 - RAYS_DECAY.powi(n)) / (1.0 - RAYS_DECAY);
        let hi = lo + self.side * RAYS_DECAY.powi(n);
        if k > 0 { (lo, hi) } else { (-hi, -lo) }
    }

    /// The span of the ray `rel` slots from the focused one, gliding between
    /// whole slots (the fan turns with the spring).
    pub fn span(&self, rel: f32) -> Span {
        let a = rel.floor();
        let t = rel - a;
        let (l, r) = (self.span_ltr(a as i32), self.span_ltr(a as i32 + 1));
        let span = (l.0 + (r.0 - l.0) * t, l.1 + (r.1 - l.1) * t);
        if self.rtl { (-span.1, -span.0) } else { span }
    }

    /// How many rays fit on either side of the focused one.
    pub fn reach(&self) -> isize {
        let limit = RAYS_LIMIT_DEG.to_radians();
        (1..=RAYS_MAX_REACH).take_while(|&k| self.span_ltr(k as i32).0 < limit).count() as isize
    }

    /// Whether any of the ray is on the output.
    pub fn visible(&self, span: Span) -> bool {
        let limit = RAYS_LIMIT_DEG.to_radians();
        span.1 > -limit && span.0 < limit && span.1 > span.0
    }

    /// The angle of `p` seen from the hub.
    pub fn angle_of(&self, p: (f32, f32)) -> f32 {
        (p.0 - self.hub.0).atan2(p.1 - self.hub.1)
    }

    /// Where the ray from the hub at angle `theta` leaves the output.
    fn edge_point(&self, theta: f32) -> (f32, f32) {
        let (dx, dy) = (theta.sin(), theta.cos());
        let (w, h) = self.screen;
        let mut t = f32::INFINITY;
        if dx > f32::EPSILON {
            t = t.min((w - self.hub.0) / dx);
        } else if dx < -f32::EPSILON {
            t = t.min(-self.hub.0 / dx);
        }
        if dy > f32::EPSILON {
            t = t.min((h - self.hub.1) / dy);
        } else if dy < -f32::EPSILON {
            t = t.min(-self.hub.1 / dy);
        }
        let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
        (self.hub.0 + dx * t, self.hub.1 + dy * t)
    }

    /// The box `(x, y, w, h)` around the part of the ray on the output: its
    /// picture fills it, and the ray's edges cut it.
    pub fn frame(&self, span: Span) -> (f32, f32, f32, f32) {
        let (w, h) = self.screen;
        let mut lo = self.hub;
        let mut hi = self.hub;
        let mut add = |p: (f32, f32)| {
            lo = (lo.0.min(p.0), lo.1.min(p.1));
            hi = (hi.0.max(p.0), hi.1.max(p.1));
        };
        add(self.edge_point(span.0));
        add(self.edge_point(span.1));
        for corner in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
            let a = self.angle_of(corner);
            if a > span.0 && a < span.1 {
                add(corner);
            }
        }
        let (x0, y0) = (lo.0.clamp(0.0, w), lo.1.clamp(0.0, h));
        let (x1, y1) = (hi.0.clamp(0.0, w), hi.1.clamp(0.0, h));
        (x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
    }

    /// The two cuts that leave only the ray, each moved in by half a seam.
    pub fn cuts(&self, span: Span) -> [((f32, f32), (f32, f32)); 2] {
        let half = RAYS_SEAM / 2.0;
        // The direction in which the angle grows, at the low edge; the
        // opposite at the high edge.
        let n_lo = (span.0.cos(), -span.0.sin());
        let n_hi = (-span.1.cos(), span.1.sin());
        let at = |n: (f32, f32)| (self.hub.0 + n.0 * half, self.hub.1 + n.1 * half);
        [(at(n_lo), n_lo), (at(n_hi), n_hi)]
    }

    /// A point on the ray's middle, `fraction` of the way from the hub to
    /// the output's edge (badges sit there).
    pub fn anchor(&self, span: Span, fraction: f32) -> (f32, f32) {
        let mid = (span.0 + span.1) / 2.0;
        let end = self.edge_point(mid);
        (self.hub.0 + (end.0 - self.hub.0) * fraction, self.hub.1 + (end.1 - self.hub.1) * fraction)
    }

    /// The slot (out of `lo..=hi`) whose ray holds angle `theta` when the
    /// focus is at `offset`, if any.
    pub fn slot_at(&self, theta: f32, offset: f32, lo: usize, hi: usize) -> Option<usize> {
        (lo..=hi).find(|&slot| {
            let span = self.span(slot as f32 - offset);
            self.visible(span) && theta >= span.0 && theta <= span.1
        })
    }
}

// ── Arc ──────────────────────────────────────────────────────────────────

/// A card's width at picker size 1.0; it is [`ARC_ASPECT`] times as tall.
const ARC_CARD_W: f32 = 128.0;
pub(super) const ARC_ASPECT: f32 = 4.0 / 3.0;
/// The focused card is this much larger, and raised by [`ARC_LIFT`].
const ARC_FOCUS: f32 = 1.4;
const ARC_GAP: f32 = 18.0;
const ARC_LIFT: f32 = 26.0;
/// The arc's radius in output widths: shallow.
const ARC_RADIUS: f32 = 1.5;
/// Room under the focused card, its caption included.
pub(super) const ARC_BOTTOM: f32 = 64.0;
/// Most cards drawn on either side of the focused one.
const ARC_MAX_REACH: isize = 14;
/// The smallest picker size [`ArcLayout::fit_size`] shrinks the cards to.
const ARC_MIN_SIZE: f32 = 0.5;

/// One card on the arc: its centre, size, turn (radians, clockwise) and
/// how focused it is (1 at the focus, 0 a slot or more away).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Card {
    pub centre: (f32, f32),
    pub size: (f32, f32),
    pub angle: f32,
    pub focus: f32,
}

impl Card {
    /// Whether `p` is on the card as it is painted: turned by its angle
    /// around its centre.
    pub fn contains(&self, p: (f32, f32)) -> bool {
        let (dx, dy) = (p.0 - self.centre.0, p.1 - self.centre.1);
        let (s, c) = self.angle.sin_cos();
        // Back into the card's own frame: the clockwise turn undone.
        let (x, y) = (c * dx + s * dy, c * dy - s * dx);
        x.abs() <= self.size.0 / 2.0 && y.abs() <= self.size.1 / 2.0
    }
}

/// The Arc layout: portrait cards along a shallow arc at the bottom, each
/// turned to follow it, the focused one raised and larger. Right-to-left
/// languages put the following wallpapers on the left.
#[derive(Copy, Clone, Debug)]
pub(super) struct ArcLayout {
    mid_x: f32,
    base_y: f32,
    radius: f32,
    small: f32,
    big: f32,
    gap: f32,
    lift: f32,
    width: f32,
    rtl: bool,
}

impl ArcLayout {
    /// The picker size the cards use on an output `h` tall when `size` is
    /// asked for: smaller when the raised focused card would leave less
    /// than `room` above it (a short output at a large size), never below
    /// [`ARC_MIN_SIZE`] (or `size`, when that is smaller).
    pub fn fit_size(h: f32, size: f32, room: f32) -> f32 {
        // The focused card's top is `h − ARC_BOTTOM − size × per_size`.
        let per_size = ARC_CARD_W * ARC_FOCUS * ARC_ASPECT + ARC_LIFT;
        size.min(((h - ARC_BOTTOM - room) / per_size).max(ARC_MIN_SIZE))
    }

    pub fn new(w: f32, h: f32, size: f32, rtl: bool) -> Self {
        let small = ARC_CARD_W * size;
        let big = small * ARC_FOCUS;
        Self { mid_x: w / 2.0, base_y: h - ARC_BOTTOM - big * ARC_ASPECT / 2.0, radius: (w * ARC_RADIUS).max(1.0), small, big, gap: ARC_GAP * size, lift: ARC_LIFT * size, width: w, rtl }
    }

    /// The card `rel` slots from the focused one.
    pub fn card(&self, rel: f32) -> Card {
        let rel = if self.rtl { -rel } else { rel };
        let w = slot_width(rel, self.big, self.small);
        let angle = slot_center(rel, self.big, self.small, self.gap) / self.radius;
        let focus = (1.0 - rel.abs()).clamp(0.0, 1.0);
        let (s, c) = angle.sin_cos();
        let out = self.radius + self.lift * focus;
        Card { centre: (self.mid_x + out * s, self.base_y + self.radius - out * c), size: (w, w * ARC_ASPECT), angle, focus }
    }

    /// How many cards fit on either side of the focused one.
    pub fn reach(&self) -> isize {
        (1..=ARC_MAX_REACH).take_while(|&k| {
            let card = self.card(if self.rtl { -(k as f32) } else { k as f32 });
            card.centre.0 - card.size.0 < self.width
        }).count() as isize
            + 1
    }

    /// The top of the focused card, raised.
    pub fn top(&self) -> f32 {
        self.base_y - self.lift - self.big * ARC_ASPECT / 2.0
    }

    /// The focused card's size (its pictures are made for it).
    pub fn focused_size(&self) -> (f32, f32) {
        (self.big, self.big * ARC_ASPECT)
    }

    /// The slot (out of `lo..=hi`) whose card, painted turned and `rise`
    /// lower with the focus at `offset`, holds `p`. Cards nearer the focus
    /// are painted over farther ones, so they are tried first.
    pub fn card_at(&self, p: (f32, f32), offset: f32, rise: f32, lo: usize, hi: usize) -> Option<usize> {
        let p = (p.0, p.1 - rise);
        let mut front: Option<(f32, usize)> = None;
        for slot in lo..=hi {
            let rel = slot as f32 - offset;
            // Of two cards as near, the later one is painted over the other.
            if front.is_some_and(|(d, _)| rel.abs() > d) {
                continue;
            }
            if self.card(rel).contains(p) {
                front = Some((rel.abs(), slot));
            }
        }
        front.map(|(_, slot)| slot)
    }
}

/// The large preview's box `(x, y, w, h)`: 16:10, centred in the band
/// between `top` and `bottom`, at most `max_w` wide.
pub(super) fn preview_box(w: f32, top: f32, bottom: f32, max_w: f32) -> (f32, f32, f32, f32) {
    const RATIO: f32 = 1.6;
    let band = (bottom - top).max(1.0);
    let pw = max_w.min(band * RATIO).max(1.0);
    let ph = pw / RATIO;
    ((w - pw) / 2.0, top + (band - ph) / 2.0, pw, ph)
}

// ── Turned and cut pictures ──────────────────────────────────────────────

/// Paints its child with the pictures, text and icons in it turned around
/// the child's centre and the pictures cut along two lines. Quads (fills,
/// borders, shadows) stay as they are. Layout and hit testing are the
/// child's own.
pub(super) struct Sprites {
    child: AnyElement,
    angle: f32,
    cuts: Option<[((f32, f32), (f32, f32)); 2]>,
}

/// `child`'s pictures, text and icons turned by `angle` (radians, clockwise).
pub(super) fn turned(child: impl IntoElement, angle: f32) -> Sprites {
    Sprites { child: child.into_any_element(), angle, cuts: None }
}

/// `child`'s pictures cut along two lines (point, normal towards the kept side).
pub(super) fn cut(child: impl IntoElement, cuts: [((f32, f32), (f32, f32)); 2]) -> Sprites {
    Sprites { child: child.into_any_element(), angle: 0.0, cuts: Some(cuts) }
}

impl Sprites {
    fn geometry(&self, bounds: Bounds<Pixels>) -> SpriteGeometry {
        let plane = |((x, y), (nx, ny)): ((f32, f32), (f32, f32))| HalfPlane { point: point(gpui::px(x), gpui::px(y)), normal: point(nx, ny) };
        SpriteGeometry { rotation: Radians(self.angle), origin: bounds.center(), clip: self.cuts.map(|c| c.map(|c| Some(plane(c)))).unwrap_or([None; 2]) }
    }
}

impl IntoElement for Sprites {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Sprites {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.prepaint(window, cx);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let geometry = self.geometry(bounds);
        window.with_sprite_geometry(geometry, |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 2560.0;
    const H: f32 = 1440.0;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn the_focused_ray_points_down_and_is_widest() {
        let rays = Rays::new(W, H, 1.0, 1.0, false);
        let focus = rays.span(0.0);
        assert!(close(focus.0, -focus.1), "symmetric around straight down");
        let width = |s: Span| s.1 - s.0;
        let mut last = width(focus);
        for k in 1..=4 {
            let (right, left) = (rays.span(k as f32), rays.span(-(k as f32)));
            assert!(close(width(right), width(left)), "both sides alike");
            assert!(width(right) < last, "narrower towards the edges");
            assert!(right.0 >= rays.span(k as f32 - 1.0).1 - 1e-5, "rays do not overlap");
            last = width(right);
        }
    }

    #[test]
    fn rays_glide_between_slots_and_mirror_in_rtl() {
        let rays = Rays::new(W, H, 1.0, 1.0, false);
        let half = rays.span(0.5);
        let (a, b) = (rays.span(0.0), rays.span(1.0));
        assert!(close(half.0, (a.0 + b.0) / 2.0) && close(half.1, (a.1 + b.1) / 2.0));
        let rtl = Rays::new(W, H, 1.0, 1.0, true);
        let (l, r) = (rays.span(2.0), rtl.span(2.0));
        assert!(close(l.0, -r.1) && close(l.1, -r.0), "the next wallpapers fan out to the left");
    }

    #[test]
    fn rays_reach_the_sides_and_scale_with_the_size() {
        let rays = Rays::new(W, H, 1.0, 1.0, false);
        let reach = rays.reach();
        assert!((3..=RAYS_MAX_REACH).contains(&reach), "{reach}");
        let last = rays.span(reach as f32);
        assert!(last.0 < RAYS_LIMIT_DEG.to_radians() && last.1 > 80f32.to_radians(), "the fan spans the width: {last:?}");
        assert!(Rays::new(W, H, 1.6, 1.0, false).reach() < reach, "bigger rays, fewer of them");
        assert!(Rays::new(W, H, 0.6, 1.0, false).reach() > reach);
        assert!(!rays.visible(rays.span((RAYS_MAX_REACH + 4) as f32)));
    }

    #[test]
    fn a_click_finds_its_ray() {
        let rays = Rays::new(W, H, 1.0, 1.0, false);
        let below = rays.angle_of((W / 2.0, H - 10.0));
        assert_eq!(rays.slot_at(below, 5.0, 0, 10), Some(5), "straight down is the focused one");
        let right = rays.span(1.0);
        let p = rays.anchor(right, 0.5);
        assert_eq!(rays.slot_at(rays.angle_of(p), 5.0, 0, 10), Some(6));
        let rtl = Rays::new(W, H, 1.0, 1.0, true);
        assert_eq!(rtl.slot_at(rays.angle_of(p), 5.0, 0, 10), Some(4), "in RTL the right holds the previous one");
        assert_eq!(rays.slot_at(rays.angle_of(p), 5.0, 0, 5), None, "past the last wallpaper");
    }

    #[test]
    fn a_ray_frame_holds_the_ray_and_its_cuts_keep_only_it() {
        let rays = Rays::new(W, H, 1.0, 1.0, false);
        let span = rays.span(0.0);
        let (x, y, w, h) = rays.frame(span);
        assert!(close(y, RAYS_HUB_Y) && close(y + h, H), "from the hub to the bottom: {y} {h}");
        let half = (H - RAYS_HUB_Y) * (span.1).tan();
        assert!(close(x, W / 2.0 - half) && close(w, 2.0 * half), "as wide as the ray at the bottom");
        let cuts = rays.cuts(span);
        let keeps = |p: (f32, f32)| cuts.iter().all(|((px, py), (nx, ny))| (p.0 - px) * nx + (p.1 - py) * ny >= 0.0);
        assert!(keeps((W / 2.0, H / 2.0)));
        assert!(!keeps((W / 2.0 + half + 20.0, H - 5.0)) && !keeps((W / 2.0 - half - 20.0, H - 5.0)));
        // A seam: the edge itself is cut away.
        assert!(!keeps((W / 2.0 + (H / 2.0 - RAYS_HUB_Y) * span.1.tan(), H / 2.0)));
        // A ray near the horizontal reaches the side edge.
        let side = rays.span(rays.reach() as f32 - 1.0);
        let (sx, _, sw, _) = rays.frame(side);
        assert!(close(sx + sw, W), "{side:?}");
    }

    #[test]
    fn the_fan_opens_with_the_picker() {
        let shut = Rays::new(W, H, 1.0, 0.0, false).span(0.0);
        let open = Rays::new(W, H, 1.0, 1.0, false).span(0.0);
        assert!(shut.1 - shut.0 < (open.1 - open.0) / 4.0);
    }

    #[test]
    fn arc_cards_follow_the_curve() {
        let arc = ArcLayout::new(W, H, 1.0, false);
        let focus = arc.card(0.0);
        assert!(close(focus.centre.0, W / 2.0) && close(focus.angle, 0.0) && close(focus.focus, 1.0));
        assert!(close(focus.centre.1 - focus.size.1 / 2.0, arc.top()), "the focused card is raised to the top");
        assert!(focus.centre.1 + focus.size.1 / 2.0 <= H - ARC_BOTTOM + ARC_LIFT + 1e-3);
        let mut last = focus;
        for k in 1..=4 {
            let card = arc.card(k as f32);
            assert!(card.angle > last.angle, "turned further along the arc");
            assert!(card.centre.0 > last.centre.0 && card.centre.1 > last.centre.1, "to the right and lower");
            assert!(card.size.0 <= last.size.0);
            let mirror = arc.card(-(k as f32));
            assert!(close(mirror.centre.0, W - card.centre.0) && close(mirror.angle, -card.angle) && close(mirror.centre.1, card.centre.1));
            last = card;
        }
        let half = arc.card(0.5);
        assert!(half.focus > 0.0 && half.focus < 1.0 && half.angle > 0.0 && half.angle < arc.card(1.0).angle, "cards glide");
    }

    #[test]
    fn arc_reach_covers_the_output_and_mirrors_in_rtl() {
        let arc = ArcLayout::new(W, H, 1.0, false);
        let reach = arc.reach();
        assert!(reach > 3 && reach <= ARC_MAX_REACH + 1, "{reach}");
        let last = arc.card(reach as f32);
        assert!(last.centre.0 - last.size.0 >= W || reach == ARC_MAX_REACH + 1, "the last one is off the side");
        assert!(ArcLayout::new(W, H, 1.6, false).reach() < reach);
        let rtl = ArcLayout::new(W, H, 1.0, true);
        assert!(close(rtl.card(2.0).centre.0, W - arc.card(2.0).centre.0), "the next ones are on the left");
        assert_eq!(rtl.reach(), reach);
    }

    /// A turned card is hit where it is painted: a point on a corner the
    /// turn moved outside the upright box picks it, a point the turn left
    /// does not, and where two cards overlap the one painted over (nearer
    /// the focus) wins.
    #[test]
    fn turned_cards_are_hit_where_they_are_painted() {
        let arc = ArcLayout::new(W, H, 1.0, false);
        let card = arc.card(4.0);
        assert!(card.angle > 0.05, "turned: {}", card.angle);
        let (s, c) = card.angle.sin_cos();
        // A point just inside the card's top-right corner, in its own frame.
        let (lx, ly) = (card.size.0 / 2.0 - 2.0, -card.size.1 / 2.0 + 2.0);
        let corner = (card.centre.0 + c * lx - s * ly, card.centre.1 + s * lx + c * ly);
        let upright = |p: (f32, f32)| (p.0 - card.centre.0).abs() <= card.size.0 / 2.0 && (p.1 - card.centre.1).abs() <= card.size.1 / 2.0;
        assert!(card.contains(corner) && !upright(corner), "the turned corner is outside the upright box");
        assert_eq!(arc.card_at(corner, 0.0, 0.0, 0, 8), Some(4));
        // The upright box's top-left corner: the turn left it.
        let left = (card.centre.0 - card.size.0 / 2.0 + 1.0, card.centre.1 - card.size.1 / 2.0 + 1.0);
        assert!(upright(left) && !card.contains(left));
        assert_ne!(arc.card_at(left, 0.0, 0.0, 4, 4), Some(4));
        // Rising with the picker moves the hit area with the cards.
        assert_eq!(arc.card_at((corner.0, corner.1 + 30.0), 0.0, 30.0, 0, 8), Some(4));
        assert_eq!(arc.card_at((W / 2.0, 10.0), 0.0, 0.0, 0, 8), None, "above the cards");
        // Cards packed so they overlap: where they do, the one nearer the
        // focus is painted over the other and takes the click; halfway
        // between two, the later one is painted last.
        let packed = ArcLayout { gap: -80.0, ..arc };
        let (focus, next) = (packed.card(0.0), packed.card(1.0));
        let both = ((focus.centre.0 + focus.size.0 / 2.0 + next.centre.0 - next.size.0 / 2.0) / 2.0, next.centre.1);
        assert!(focus.contains(both) && next.contains(both), "they overlap there");
        assert_eq!(packed.card_at(both, 0.0, 0.0, 0, 8), Some(0), "the focused card is on top");
        assert_eq!(packed.card_at(both, 1.0, 0.0, 0, 8), Some(1), "now the other one is focused");
        let (a, b) = (packed.card(-0.5), packed.card(0.5));
        let mid = ((a.centre.0 + a.size.0 / 2.0 + b.centre.0 - b.size.0 / 2.0) / 2.0, a.centre.1);
        assert!(a.contains(mid) && b.contains(mid));
        assert_eq!(packed.card_at(mid, 0.5, 0.0, 0, 8), Some(1), "as near: the later one is on top");
    }

    /// On a short output at a large size the cards shrink so the room above
    /// them stays; where there is room the asked size is kept.
    #[test]
    fn arc_cards_shrink_to_leave_room_above_them() {
        let room = 268.0;
        assert!(close(ArcLayout::fit_size(1440.0, 1.6, room), 1.6), "a tall output keeps the size");
        let short = ArcLayout::fit_size(600.0, 1.6, room);
        assert!(short < 1.6, "{short}");
        assert!(ArcLayout::new(1024.0, 600.0, short, false).top() >= room - 1e-3, "the room is left");
        assert!(close(ArcLayout::fit_size(600.0, 0.6, room), 0.6), "a small size already fits");
        assert!(close(ArcLayout::fit_size(200.0, 1.6, room), ARC_MIN_SIZE), "never below the least size");
    }

    #[test]
    fn the_preview_fits_its_band() {
        let (x, y, w, h) = preview_box(W, 100.0, 900.0, 1400.0);
        assert!(close(w / h, 1.6) && close(x, (W - w) / 2.0) && y >= 100.0 && y + h <= 900.0 + 1e-3);
        let (_, _, narrow, _) = preview_box(W, 100.0, 1000.0, 600.0);
        assert!(close(narrow, 600.0), "never wider than allowed");
        let (_, _, _, short) = preview_box(W, 100.0, 300.0, 1400.0);
        assert!(close(short, 200.0), "never taller than the band");
    }
}
