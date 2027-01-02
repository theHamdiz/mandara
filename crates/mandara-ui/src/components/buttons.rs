//! Button designs (`style.button_design`): the shape, edge and elevation
//! of the shell's text buttons ([`crate::plugins::panel_fx::pill_button`]),
//! Studio's buttons and the round icon buttons ([`crate::kit::icon_button`]).
//! A button keeps its role (filled, tonal, outlined or text) and colours in
//! every design; the design only changes how it is shaped and how it moves.
//!
//! - **Classic**: drawn by the button's own code (pills and circles).
//! - **Square**: Material's square shape, corners of 12 px (scaled).
//! - **Expressive**: round at rest; while held the corners spring to 8 px
//!   and back on release (Material 3 Expressive's fast spatial spring).
//! - **Cut**: the corners cut at 45 degrees ([`super::cut`]).
//! - **Elevated**: a soft shadow that lifts on hover and settles while held
//!   (no shadow while `style.shadows` is off).
//! - **Glass**: a pill whose fill has a soft vertical sheen, under a rim of
//!   light along its inner top edge and a faint shade along its bottom
//!   (inset SDF shadows, so the edge follows the round ends).
//! - **Leaf**: the leading top and trailing bottom corners fully round, the
//!   other two small (mirrored right to left); while held the small ones
//!   spring round and settle back on release.
//!
//! [`dress`] must run before the button's own children are added: the
//! designs that animate or cut their shape draw it as a first child behind
//! the label.

use gpui::{Bounds, BoxShadow, Corners, Div, ElementId, InteractiveElement as _, ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _, Styled, canvas, div, point, prelude::FluentBuilder as _, px};
use mandara_core::{ToGpui as _, oklab_gradient};
use mandara_theme::{Color, MandaraPalette};

use super::ButtonDesign;
use super::glass::Lit as _;
use super::motion::{self, Feel};
use super::surfaces::Surface as _;

/// Material's corner sizes, px before the corner scale: the square
/// button's (`CornerMedium`) and a held expressive button's
/// (`CornerSmall`).
pub const SQUARE_RADIUS_PX: f32 = 12.0;
pub const PRESSED_RADIUS_PX: f32 = 8.0;
/// Icon buttons are smaller: their square and pressed corners as a share
/// of their side.
pub const ICON_SQUARE_SHARE: f32 = 0.3;
/// A cut corner as a share of the button's height, and its largest size.
pub const CUT_SHARE: f32 = 0.28;
pub const CUT_MAX_PX: f32 = 10.0;
/// The elevated design's shadow strength at rest, hovered and held
/// (fractions of the panel elevation).
const ELEVATION: (f32, f32, f32) = (0.45, 0.8, 0.2);
/// How much darker (or lighter) a held cut button gets than its hover.
const CUT_PRESS_MIX: f32 = 0.08;
/// The leaf's small corners, px before the corner scale, and an icon
/// button's as a share of its side.
pub const LEAF_SMALL_PX: f32 = 6.0;
pub const LEAF_ICON_SHARE: f32 = 0.22;
/// The glass sheen: how much lighter the fill's top is and darker its
/// bottom (OKLCH lightness), and how much more the hover lifts it.
const GLASS_SHEEN: (f32, f32) = (0.07, -0.05);
const GLASS_HOVER_LIFT: f32 = 0.03;
/// The glass rim: the highlight's and the shade's alpha (dark, light
/// theme), the rim's offset and the shade's blur, px.
const GLASS_RIM_LIGHT: (f32, f32) = (0.5, 0.7);
const GLASS_RIM_SHADE: (f32, f32) = (0.22, 0.12);
const GLASS_RIM_PX: f32 = 1.0;
const GLASS_RIM_BLUR_PX: (f32, f32) = (0.5, 2.0);
/// The glass gloss: a soft light falling from the top edge over the upper
/// part of the button (alpha on a dark and a light theme, its reach and
/// blur, px).
const GLASS_GLOSS_ALPHA: (f32, f32) = (0.2, 0.3);
const GLASS_GLOSS_PX: (f32, f32) = (7.0, 8.0);
/// The group the designs' shape layer follows for hover.
const GROUP: &str = "mandara-button";
/// Without a palette, a glass button's container darker than this reads
/// as on a dark theme.
const GLASS_DARK_BELOW: f32 = 0.6;
/// Key of the expressive morph's spring under the button.
const MORPH_KEY: &str = "button-morph";

/// A button's colours, from its role.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Ink {
    /// Its container (`None`: a text button, only its hover shows).
    pub bg: Option<Color>,
    /// The container under the pointer.
    pub hover: Color,
    /// An outlined button's edge.
    pub outline: Option<Color>,
}

/// Corner radius of a button `h` tall in `design`, `press` of the way to
/// held (`0` resting, `1` held, a little past while springing).
pub fn radius(design: ButtonDesign, h: f32, press: f32) -> f32 {
    radius_at_scale(design, h, press, crate::style::radius_scale())
}

/// The same geometry for an explicit Look, independent of the active window.
pub fn radius_at_scale(design: ButtonDesign, h: f32, press: f32, scale: f32) -> f32 {
    let full = h / 2.0;
    match design {
        // The leaf's largest corner (see [`corners_at_scale`]).
        ButtonDesign::Classic | ButtonDesign::Elevated | ButtonDesign::Glass | ButtonDesign::Leaf => full,
        ButtonDesign::Square => (SQUARE_RADIUS_PX * scale.max(0.0)).min(full),
        ButtonDesign::Expressive => {
            let held = (PRESSED_RADIUS_PX * scale.max(0.0)).min(full);
            (full + (held - full) * press).clamp(0.0, full)
        }
        ButtonDesign::Cut => 0.0,
    }
}

/// Each corner of a button `h` tall (a round icon button `h` wide when
/// `icon`) in `design`, `press` of the way to held: the leaf's leading top
/// and trailing bottom corners are full and its other two small, rounding
/// out as it is held (mirrored when `rtl`); every other design rounds its
/// corners alike.
pub fn corners_at_scale(design: ButtonDesign, h: f32, press: f32, scale: f32, icon: bool, rtl: bool) -> Corners<Pixels> {
    let full = h / 2.0;
    if design != ButtonDesign::Leaf {
        let r = if icon { icon_radius(design, h, press) } else { radius_at_scale(design, h, press, scale) };
        return Corners::all(px(r));
    }
    let rest = if icon { h * LEAF_ICON_SHARE } else { LEAF_SMALL_PX * scale.max(0.0) }.min(full);
    let small = px((rest + (full - rest) * press).clamp(0.0, full));
    let full = px(full);
    // Leading top and trailing bottom: top-left and bottom-right left to right.
    if rtl {
        Corners { top_left: small, top_right: full, bottom_left: full, bottom_right: small }
    } else {
        Corners { top_left: full, top_right: small, bottom_left: small, bottom_right: full }
    }
}

/// The glass design's fill for a button whose container is `bg`, lifted by
/// `lift` (the hover): a sheen from a lighter top to a deeper bottom.
pub fn glass_fill(bg: Color, lift: f32) -> gpui::Background {
    oklab_gradient(crate::plugins::panel_fx::ANGLE_DOWN_DEG, bg.lighten(GLASS_SHEEN.0 + lift), bg.lighten(GLASS_SHEEN.1 + lift))
}

/// The glass design's rim: a crisp light along the inner top edge with a
/// soft gloss falling from it, and a soft shade along the inner bottom, on
/// a `dark` theme or a light one.
pub fn glass_rim(dark: bool) -> Vec<BoxShadow> {
    let pick = |(d, l): (f32, f32)| if dark { d } else { l };
    let white = Color::oklch(1.0, 0.0, 0.0);
    let black = Color::oklch(0.0, 0.0, 0.0);
    vec![
        BoxShadow { color: white.with_alpha(pick(GLASS_RIM_LIGHT)).hsla(), offset: point(px(0.0), px(GLASS_RIM_PX)), blur_radius: px(GLASS_RIM_BLUR_PX.0), spread_radius: px(0.0), inset: true },
        BoxShadow { color: white.with_alpha(pick(GLASS_GLOSS_ALPHA)).hsla(), offset: point(px(0.0), px(GLASS_GLOSS_PX.0)), blur_radius: px(GLASS_GLOSS_PX.1), spread_radius: px(0.0), inset: true },
        BoxShadow { color: black.with_alpha(pick(GLASS_RIM_SHADE)).hsla(), offset: point(px(0.0), px(-GLASS_RIM_PX)), blur_radius: px(GLASS_RIM_BLUR_PX.1), spread_radius: px(0.0), inset: true },
    ]
}

/// Corner radius of a round icon button `side` wide in `design`.
pub fn icon_radius(design: ButtonDesign, side: f32, press: f32) -> f32 {
    let full = side / 2.0;
    let square = (side * ICON_SQUARE_SHARE).min(full);
    match design {
        ButtonDesign::Classic | ButtonDesign::Elevated | ButtonDesign::Glass | ButtonDesign::Leaf => full,
        ButtonDesign::Square => square,
        ButtonDesign::Expressive => (full + (square - full) * press).clamp(0.0, full),
        ButtonDesign::Cut => 0.0,
    }
}

/// The cut of a button `h` tall.
pub fn cut(h: f32) -> f32 {
    (h * CUT_SHARE).min(CUT_MAX_PX)
}

/// Corner radius that keeps what runs inside a resting button `h` tall (a
/// press's wave) within its shape: a cut button's is the rounded rectangle
/// inside its corners, since nothing clips to the cut itself.
pub fn clip_radius(design: ButtonDesign, h: f32, icon: bool) -> f32 {
    match design {
        ButtonDesign::Cut => super::cut::Corner::Cut(cut(h)).inscribed_radius().min(h / 2.0),
        _ if icon => icon_radius(design, h, 0.0),
        _ => radius(design, h, 0.0),
    }
}

/// Shapes a button in the current button design: `classic` styles it as
/// it always looked (its rounding, fill and hover); any other design draws
/// its shape from `ink` instead ([`dress`]). `el` carries `id` already and
/// gets its children after this call (a drawn shape sits behind them).
/// This is how one-off buttons across the shell join the designs.
pub fn designed(el: Stateful<Div>, id: impl Into<ElementId>, h: f32, icon: bool, ink: Ink, palette: Option<&MandaraPalette>, classic: impl FnOnce(Stateful<Div>) -> Stateful<Div>) -> Stateful<Div> {
    match crate::style::button_design() {
        ButtonDesign::Classic => super::glass::lit_as_styled(classic(el), h),
        design => dress(el, id.into(), h, icon, ink, design, palette),
    }
}

/// Shapes `el` (id `id`, `h` tall) in `design` with `ink`. `icon` draws a
/// round icon button's shapes. Classic leaves `el` to the caller. Without
/// a `palette` (icon buttons are drawn from their ink alone) the elevated
/// design casts no shadow and the glass rim follows the ink's lightness.
pub fn dress(el: Stateful<Div>, id: ElementId, h: f32, icon: bool, ink: Ink, design: ButtonDesign, palette: Option<&MandaraPalette>) -> Stateful<Div> {
    let r = move |press: f32| if icon { icon_radius(design, h, press) } else { radius(design, h, press) };
    let outline = |el: Stateful<Div>| match ink.outline {
        Some(c) => el.border_1().border_color(c.hsla()),
        None => el,
    };
    // Its fill with a lit rim; without a fill, the rim comes with the hover.
    let edged = |el: Stateful<Div>, corner: Pixels| match ink.bg {
        Some(bg) => el.bg(bg.hsla()).lit(corner),
        None => el.lit_on_hover(corner),
    };
    match design {
        ButtonDesign::Classic => el,
        ButtonDesign::Square => {
            let hover = ink.hover;
            outline(edged(el.rounded(px(r(0.0))), px(r(0.0))).hover(move |s| s.bg(hover.hsla())))
        }
        ButtonDesign::Elevated => {
            let hover = ink.hover;
            let el = outline(edged(el.rounded(px(r(0.0))), px(r(0.0))));
            if let Some(palette) = palette.filter(|_| crate::style::shadows() && ink.bg.is_some()) {
                let elevation = |k: f32| crate::plugins::panel_fx::elevation_scaled(palette, 1.0, k);
                let (rest, lifted, held) = (elevation(ELEVATION.0), elevation(ELEVATION.1), elevation(ELEVATION.2));
                el.shadow(rest).hover(move |s| s.bg(hover.hsla()).shadow(lifted)).active(move |s| s.shadow(held))
            } else {
                el.hover(move |s| s.bg(hover.hsla()))
            }
        }
        ButtonDesign::Expressive => {
            let held = motion::held(&id);
            let (bg, hover, edge) = (ink.bg.map(|c| c.hsla()).unwrap_or_else(gpui::transparent_black), ink.hover.hsla(), ink.outline.map(|c| c.hsla()));
            let filled = ink.bg.is_some();
            let layer = div().absolute().top_0().left_0().size_full().group_hover(SharedString::new_static(GROUP), move |s| s.bg(hover));
            let layer = motion::spring(layer, MORPH_KEY, if held { 1.0 } else { 0.0 }, Feel::FastSpatial, move |el, t| {
                el.rounded(px(r(t))).bg(bg).when_some(edge, |el, c| el.border_1().border_color(c)).map(|el| if filled { el.lit(px(r(t))) } else { el.lit_on_hover(px(r(t))) })
            });
            motion::track_press(el.relative().group(SharedString::new_static(GROUP)), id).child(layer)
        }
        ButtonDesign::Glass => {
            let hover = ink.hover;
            let el = outline(el.rounded(px(r(0.0))));
            match ink.bg {
                // A text button has no container: only its hover shows.
                None => el.lit_on_hover(px(r(0.0))).hover(move |s| s.bg(hover.hsla())),
                Some(bg) => {
                    let dark = palette.map_or(bg.lightness() < GLASS_DARK_BELOW, |p| p.is_dark);
                    let el = el.bg(glass_fill(bg, 0.0));
                    let el = if crate::style::glass_controls() { el.lit(px(r(0.0))) } else { el.shadow(glass_rim(dark)) };
                    el.hover(move |s| s.bg(glass_fill(hover, GLASS_HOVER_LIFT)))
                }
            }
        }
        ButtonDesign::Leaf => {
            let held = motion::held(&id);
            let (bg, hover, edge) = (ink.bg.map(|c| c.hsla()).unwrap_or_else(gpui::transparent_black), ink.hover.hsla(), ink.outline.map(|c| c.hsla()));
            let filled = ink.bg.is_some();
            let (scale, rtl) = (crate::style::radius_scale(), crate::bidi::rtl());
            let layer = div().absolute().top_0().left_0().size_full().group_hover(SharedString::new_static(GROUP), move |s| s.bg(hover));
            let layer = motion::spring(layer, MORPH_KEY, if held { 1.0 } else { 0.0 }, Feel::FastSpatial, move |el, t| {
                let corners = corners_at_scale(design, h, t, scale, icon, rtl);
                el.with_corners(corners).bg(bg).when_some(edge, |el, c| el.border_1().border_color(c)).map(|el| if filled { el.lit(corners) } else { el.lit_on_hover(corners) })
            });
            // The button's own corners follow the resting leaf (its focus
            // and clip outline).
            motion::track_press(el.relative().with_corners(corners_at_scale(design, h, 0.0, scale, icon, rtl)).group(SharedString::new_static(GROUP)), id).child(layer)
        }
        ButtonDesign::Cut => {
            let held = motion::held(&id);
            // Held: the hover a step deeper (toward the text, or its own
            // ink when drawn without a palette).
            let pressed = match palette {
                Some(p) => ink.hover.mix(p.on_surface, CUT_PRESS_MIX),
                None => ink.hover.with_alpha((ink.hover.alpha() + CUT_PRESS_MIX).min(1.0)),
            };
            let (bg, hover, edge) = (ink.bg, ink.hover, ink.outline);
            let layer = canvas(|_, _, _| {}, move |bounds: Bounds<Pixels>, _, window, _| {
                let fill = if held { Some(pressed) } else if bounds.contains(&window.mouse_position()) { Some(hover) } else { bg };
                let ink = super::cut::Ink::solid(fill, edge.map(|c| (c, 1.0)));
                super::cut::paint(window, bounds, cut(f32::from(bounds.size.height)), ink);
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full();
            // A hover style, so the layer repaints as the pointer enters and leaves.
            motion::track_press(el.relative().hover(|s| s), id).child(layer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEIGHTS: [f32; 4] = [20.0, 28.0, 34.0, 44.0];

    #[test]
    fn every_shape_stays_inside_its_button() {
        for design in ButtonDesign::ALL {
            for h in HEIGHTS {
                for press in [0.0, 0.5, 1.0, 1.3, -0.2] {
                    let (r, ir) = (radius(design, h, press), icon_radius(design, h, press));
                    assert!((0.0..=h / 2.0).contains(&r), "{design:?} {h} {press}: {r}");
                    assert!((0.0..=h / 2.0).contains(&ir), "{design:?} icon {h} {press}: {ir}");
                    for scale in [0.0, 0.5, 1.0, 2.0] {
                        assert!((0.0..=h / 2.0).contains(&radius_at_scale(design, h, press, scale)), "{design:?} {scale}");
                    }
                }
                assert!(cut(h) > 0.0 && cut(h) <= super::super::cut::clamp_cut(cut(h), h, h) + 1e-4, "{h}: the cut fits");
            }
        }
    }

    /// A wave inside a cut button stays clear of the corners it lacks; the
    /// other designs clip to the corners they are drawn with.
    #[test]
    fn what_runs_inside_a_button_keeps_to_its_shape() {
        for h in HEIGHTS {
            for icon in [true, false] {
                let (reach, r) = (cut(h), clip_radius(ButtonDesign::Cut, h, icon));
                // From the corner to the arc, and to the cut, on the diagonal.
                assert!(r * (std::f32::consts::SQRT_2 - 1.0) >= reach * std::f32::consts::FRAC_1_SQRT_2 - 1e-3, "{h}: {r} in a cut of {reach}");
                assert!(r <= h / 2.0);
            }
            for design in ButtonDesign::ALL.into_iter().filter(|d| *d != ButtonDesign::Cut) {
                assert_eq!((clip_radius(design, h, true), clip_radius(design, h, false)), (icon_radius(design, h, 0.0), radius(design, h, 0.0)), "{design:?}");
            }
        }
    }

    #[test]
    fn only_the_expressive_design_morphs_and_it_squares_off_when_held() {
        for design in ButtonDesign::ALL {
            let (rest, held) = (radius(design, 34.0, 0.0), radius(design, 34.0, 1.0));
            if design == ButtonDesign::Expressive {
                assert_eq!(rest, 17.0, "round at rest");
                assert!(held < rest && held > 0.0, "square-ish while held");
                assert!(icon_radius(design, 32.0, 1.0) < icon_radius(design, 32.0, 0.0));
            } else {
                assert_eq!(rest, held, "{design:?} keeps its shape");
            }
        }
        assert_eq!(radius(ButtonDesign::Classic, 34.0, 0.0), 17.0, "classic buttons are pills");
    }

    /// The leaf's corners stay inside the button, mirror right to left and
    /// round out as it is held; every other design rounds its corners
    /// alike.
    #[test]
    fn the_leaf_mirrors_and_rounds_out_while_held() {
        let all = |c: Corners<Pixels>| [c.top_left, c.top_right, c.bottom_left, c.bottom_right].map(f32::from);
        for h in HEIGHTS {
            for icon in [false, true] {
                for press in [-0.2, 0.0, 0.5, 1.0, 1.3] {
                    for scale in [0.0, 1.0, 2.0] {
                        let (ltr, rtl) = (corners_at_scale(ButtonDesign::Leaf, h, press, scale, icon, false), corners_at_scale(ButtonDesign::Leaf, h, press, scale, icon, true));
                        assert!(all(ltr).iter().all(|r| (0.0..=h / 2.0).contains(r)), "{h} {press}: {ltr:?}");
                        assert_eq!((ltr.top_left, ltr.top_right, ltr.bottom_left, ltr.bottom_right), (rtl.top_right, rtl.top_left, rtl.bottom_right, rtl.bottom_left), "mirrored");
                    }
                }
                let (rest, held) = (corners_at_scale(ButtonDesign::Leaf, h, 0.0, 1.0, icon, false), corners_at_scale(ButtonDesign::Leaf, h, 1.0, 1.0, icon, false));
                assert_eq!((rest.top_left, rest.bottom_right), (px(h / 2.0), px(h / 2.0)), "leading top and trailing bottom full");
                assert!(rest.top_right < rest.top_left && rest.bottom_left < rest.bottom_right, "the other two small");
                assert_eq!(held.top_right, px(h / 2.0), "round while held");
            }
            for design in ButtonDesign::ALL.into_iter().filter(|d| *d != ButtonDesign::Leaf) {
                let c = all(corners_at_scale(design, h, 0.0, 1.0, false, false));
                assert!(c.iter().all(|r| *r == c[0]), "{design:?}: every corner alike");
                assert_eq!(c[0], radius_at_scale(design, h, 0.0, 1.0));
            }
        }
    }

    /// The glass sheen runs lighter at the top, and its rim is a light on
    /// top and a shade at the bottom, both inside the button.
    #[test]
    fn glass_has_a_top_light_and_a_bottom_shade() {
        for dark in [false, true] {
            let rim = glass_rim(dark);
            assert_eq!(rim.len(), 3);
            assert!(rim.iter().all(|s| s.inset && s.spread_radius == px(0.0)));
            assert!(rim[0].offset.y > px(0.0) && rim[1].offset.y > rim[0].offset.y && rim[2].offset.y < px(0.0), "a rim and a gloss from the top, a shade from the bottom");
            assert!(rim[0].color.l > rim[2].color.l && rim[1].color.a < rim[0].color.a, "the gloss is softer than the rim");
        }
        assert!(GLASS_SHEEN.0 > 0.0 && GLASS_SHEEN.1 < 0.0);
    }
}
