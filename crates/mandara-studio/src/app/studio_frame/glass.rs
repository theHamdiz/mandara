//! The window's glass: its fill and its sidebar's, each with its own opacity
//! and its own blur.
//!
//! What is painted over a fill can only make it more opaque, so a sidebar
//! may only be clearer than the pages when the window's fill leaves its
//! place free. [`Glass`] draws that fill in the bands around the sidebar
//! (each a cut-out of the whole window's fill, so its gradient and the
//! window's corners stay whole) and in the corners the sidebar rounds off.
//! The compositor is told about the same two areas. A header in a color of
//! its own is one more band, so it follows the window's corners.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, Bounds, ContentMask, Corners, Div, IntoElement, ParentElement as _, Pixels, Styled, Window, canvas, div, fill as quad, point, px, size};
use mandara_config::studio::StudioFrame;
use mandara_core::{BlurRegistry, FlareCenter, Outline, ToGpui as _, oklab_gradient, snap};
use mandara_theme::Color;
use mandara_ui::components::{
    cut::{self, Corner},
    surfaces::Fill,
};
use mandara_ui::plugins::panel_fx::ANGLE_DOWN_DEG;

/// What the window is filled with: its header, if it has one of its own
/// color, and everything else.
#[derive(Clone)]
pub(super) struct Fills {
    pub(super) window: Fill,
    pub(super) header: Option<Color>,
}

/// What rounding to device pixels can move a sidebar off the window's border.
const CORNER_SLACK_PX: f32 = 1.0;
/// At this opacity nothing shows through.
const OPAQUE: f32 = 0.999;

#[derive(Clone)]
pub(in crate::app) struct Glass {
    fill: Fill,
    header: Option<Color>,
    corners: Corners<Pixels>,
    cut: Option<Corner>,
    border: f32,
    nav_corners: Corners<Pixels>,
    /// The sidebar lets the background through.
    clear_nav: bool,
    /// Blur behind the pages, and behind the sidebar.
    blur: (bool, bool),
    registry: Option<BlurRegistry>,
    /// Room the sidebar's wrapper keeps around it.
    nav_inset: f32,
    /// The sidebar's place this frame.
    nav: Rc<Cell<Bounds<Pixels>>>,
    /// The title bar's place this frame.
    title: Rc<Cell<Bounds<Pixels>>>,
}

impl Glass {
    pub(super) fn new(f: &StudioFrame, fills: Fills, titled: bool, corners: Corners<Pixels>, cut: Option<Corner>, registry: Option<&BlurRegistry>, nav_inset: f32) -> Self {
        let clear_nav = f.sidebar_opacity < OPAQUE;
        Self {
            fill: fills.window,
            header: fills.header,
            corners,
            cut,
            border: if cut.is_none() { f.border } else { 0.0 },
            nav_corners: super::nav_corners(f, titled),
            clear_nav,
            blur: (f.blur && f.opacity < OPAQUE, f.sidebar_blur && clear_nav),
            registry: registry.cloned(),
            nav_inset,
            nav: Rc::default(),
            title: Rc::default(),
        }
    }

    /// Whether the window's fill is drawn here instead of by its surface.
    pub(super) fn draws_fill(&self) -> bool {
        self.clear_nav || self.header.is_some()
    }

    fn blurs(&self) -> bool {
        self.registry.is_some() && (self.blur.0 || self.blur.1)
    }

    /// Follows the sidebar, child `at` of `body`.
    pub(super) fn watch(&self, body: Div, at: usize) -> Div {
        if !self.draws_fill() && !self.blurs() {
            return body;
        }
        let (nav, inset) = (self.nav.clone(), px(self.nav_inset));
        body.on_children_prepainted(move |children, _, _| {
            nav.set(children.get(at).map(|b| b.inset(inset)).unwrap_or_default());
        })
    }

    /// Follows the title bar.
    pub(super) fn watch_title(&self, title: AnyElement) -> AnyElement {
        if self.header.is_none() {
            return title;
        }
        let place = self.title.clone();
        div()
            .flex_none()
            .on_children_prepainted(move |children, _, _| place.set(children.first().copied().unwrap_or_default()))
            .child(title)
            .into_any_element()
    }

    /// The window's first child: under its texture, its grain and the pages.
    pub(super) fn layer(&self) -> Option<impl IntoElement + use<>> {
        if !self.draws_fill() && !self.blurs() {
            return None;
        }
        let glass = self.clone();
        let out = px(-self.border);
        Some(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    glass.register(bounds);
                    if glass.draws_fill() {
                        window.with_outer_content_mask(|window| glass.paint(bounds, window));
                    }
                },
            )
            // Over the border too, like a background.
            .absolute()
            .top(out)
            .left(out)
            .right(out)
            .bottom(out),
        )
    }

    fn register(&self, bounds: Bounds<Pixels>) {
        let Some(registry) = self.registry.as_ref().filter(|_| self.blurs()) else {
            return;
        };
        let window = Outline {
            bounds,
            corners: self.cut.map_or(self.corners, |cut| Corners::all(px(cut.extent()))),
            cut: self.cut.is_some(),
        };
        let nav = Outline { bounds: self.nav.get(), corners: self.nav_corners, cut: false };
        let layer = registry.layer(true);
        match self.blur {
            (true, true) => layer.outline(window),
            (pages, _) => layer.part(window, nav, !pages),
        }
    }

    /// The window's fill at `y`.
    fn tone(&self, bounds: Bounds<Pixels>, y: Pixels) -> gpui::Hsla {
        let Fill(top, bottom) = self.fill;
        let at = ((y - bounds.origin.y) / bounds.size.height).clamp(0.0, 1.0);
        bottom.map_or(top, |bottom| top.mix(bottom, at)).hsla()
    }

    /// The part of the whole window's shape, filled with `fill`, in `band`.
    fn band(&self, bounds: Bounds<Pixels>, band: Bounds<Pixels>, fill: &Fill, window: &mut Window) {
        if band.size.width <= px(0.0) || band.size.height <= px(0.0) {
            return;
        }
        let mask = ContentMask::rect(band);
        window.with_content_mask(Some(mask), |window| match self.cut {
            Some(corner) => {
                let ink = cut::Ink { fill: Some(fill.0), fill_end: fill.1, outline: None };
                cut::paint_shape(window, bounds, corner, ink);
            }
            None => {
                let quad = match *fill {
                    Fill(color, None) => quad(bounds, color.hsla()),
                    Fill(top, Some(bottom)) => quad(bounds, oklab_gradient(ANGLE_DOWN_DEG, top, bottom)),
                };
                window.paint_quad(quad.corner_radii(self.corners));
            }
        });
    }

    /// Whether the sidebar's corner at (`x`, `y`) stands in one of the
    /// window's: outside its curve is outside the window.
    fn in_window_corner(&self, window: Bounds<Pixels>, x: Pixels, y: Pixels) -> bool {
        let reach = px(self.border + CORNER_SLACK_PX);
        let near = |at: Pixels, a: Pixels, b: Pixels| (at - a).abs() <= reach || (at - b).abs() <= reach;
        near(x, window.left(), window.right()) && near(y, window.top(), window.bottom())
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let scale = window.scale_factor();
        // The header is a band of the window's own shape, border included, so
        // it has the window's corners and opacity.
        let mut below = bounds;
        if let Some(header) = self.header {
            let end = snapped(self.title.get(), scale).bottom().clamp(bounds.top(), bounds.bottom());
            self.band(bounds, Bounds::from_corners(bounds.origin, point(bounds.right(), end)), &Fill(header, None), window);
            below = Bounds::from_corners(point(bounds.left(), end), bounds.bottom_right());
        }
        if !self.clear_nav {
            self.band(bounds, below, &self.fill, window);
            return;
        }
        let nav = snapped(self.nav.get().intersect(&below), scale);
        for band in bands(below, nav) {
            self.band(bounds, band, &self.fill, window);
        }
        // The corners the sidebar rounds off belong to the window, inside
        // the window's own corners.
        let (left, top, right, bottom) = (nav.left(), nav.top(), nav.right(), nav.bottom());
        let half = (nav.size.width.min(nav.size.height) / 2.0).max(px(0.0));
        let window_mask = ContentMask {
            bounds,
            corner_radii: self.cut.map_or(self.corners, |cut| Corners::all(px(cut.inscribed_radius()))),
            edge_fade: gpui::EdgeFade::default(),
        };
        for (r, x, y, center) in [
            (self.nav_corners.top_left, left, top, FlareCenter::BottomRight),
            (self.nav_corners.top_right, right, top, FlareCenter::BottomLeft),
            (self.nav_corners.bottom_left, left, bottom, FlareCenter::TopRight),
            (self.nav_corners.bottom_right, right, bottom, FlareCenter::TopLeft),
        ] {
            let r = r.min(half);
            if r <= px(0.0) || self.in_window_corner(bounds, x, y) {
                continue;
            }
            let corner = Bounds { origin: point(if x == left { x } else { x - r }, if y == top { y } else { y - r }), size: size(r, r) };
            let color = self.tone(bounds, corner.center().y);
            window.with_content_mask(Some(window_mask), |window| mandara_core::frame::paint_concave_flare(window, corner, center, color));
        }
    }
}

/// Rounds a rectangle's edges to device pixels, so bands meet without a seam.
fn snapped(b: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let at = |v: Pixels| px(snap(f32::from(v), scale));
    Bounds::from_corners(point(at(b.left()), at(b.top())), point(at(b.right()), at(b.bottom())))
}

/// What is left of `window` around `nav`: above, below, before and after it.
fn bands(window: Bounds<Pixels>, nav: Bounds<Pixels>) -> [Bounds<Pixels>; 4] {
    let (w, n) = (window, nav);
    [
        Bounds::from_corners(w.origin, point(w.right(), n.top())),
        Bounds::from_corners(point(w.left(), n.bottom()), w.bottom_right()),
        Bounds::from_corners(point(w.left(), n.top()), point(n.left(), n.bottom())),
        Bounds::from_corners(point(n.right(), n.top()), point(w.right(), n.bottom())),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(b: &Bounds<Pixels>) -> f32 {
        f32::from(b.size.width).max(0.0) * f32::from(b.size.height).max(0.0)
    }

    #[test]
    fn the_bands_leave_exactly_the_sidebar_free() {
        let window = Bounds { origin: point(px(0.0), px(0.0)), size: size(px(1000.0), px(700.0)) };
        for nav in [(0.0, 44.0, 232.0, 656.0), (18.0, 62.0, 232.0, 620.0), (760.0, 60.0, 232.0, 630.0)] {
            let nav = Bounds { origin: point(px(nav.0), px(nav.1)), size: size(px(nav.2), px(nav.3)) };
            let bands = bands(window, nav);
            assert_eq!(bands.iter().map(area).sum::<f32>(), area(&window) - area(&nav));
            for (i, band) in bands.iter().enumerate() {
                assert_eq!(area(&band.intersect(&nav)), 0.0);
                for other in &bands[i + 1..] {
                    assert_eq!(area(&band.intersect(other)), 0.0, "never painted twice");
                }
            }
        }
    }

    #[test]
    fn nothing_is_filled_outside_the_windows_own_corners() {
        let f = StudioFrame { border: 1.0, ..Default::default() };
        let fill = Fill(mandara_theme::engine::default_palette(true).surface_base, None);
        let glass = Glass::new(&f, Fills { window: fill, header: None }, true, Corners::default(), None, None, 0.0);
        let window = Bounds { origin: point(px(0.0), px(0.0)), size: size(px(1000.0), px(700.0)) };
        assert!(glass.in_window_corner(window, px(1.0), px(699.0)));
        assert!(glass.in_window_corner(window, px(999.0), px(1.0)), "right to left too");
        assert!(!glass.in_window_corner(window, px(1.0), px(44.0)), "under the title bar");
        assert!(!glass.in_window_corner(window, px(11.0), px(689.0)), "a floating sidebar");
    }

    #[test]
    fn each_area_blurs_on_its_own_and_only_while_it_is_clear() {
        let glass = |opacity: f32, sidebar: f32, blur: bool, sidebar_blur: bool| {
            let f = StudioFrame { opacity, sidebar_opacity: sidebar, blur, sidebar_blur, ..Default::default() };
            let fill = Fill(mandara_theme::engine::default_palette(true).surface_base, None);
            Glass::new(&f, Fills { window: fill, header: None }, true, Corners::default(), None, Some(&BlurRegistry::new()), 0.0)
        };
        assert_eq!(glass(0.8, 0.6, true, false).blur, (true, false));
        assert_eq!(glass(0.8, 0.6, false, true).blur, (false, true));
        assert_eq!(glass(1.0, 1.0, true, true).blur, (false, false), "nothing shows through");
        assert!(glass(0.8, 1.0, false, false).layer().is_none(), "an opaque sidebar needs no cut-out");
        assert!(glass(1.0, 0.6, false, false).draws_fill());
    }
}
