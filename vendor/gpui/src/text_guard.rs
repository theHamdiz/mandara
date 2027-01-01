//! Mandara patch 34: text and icons that stay readable on a see-through
//! surface.
//!
//! A palette's text colors are chosen against solid surfaces. Once a surface
//! lets the background through, anything can be behind the text. A
//! [`TextGuard`] knows the surface's fill and the worst that can show
//! through it, and is applied where glyphs and icons are painted, so it
//! covers everything in its subtree:
//!
//! * a color gets lighter on a dark surface (darker on a light one) until it
//!   has the contrast it has on the solid fill, at most the WCAG target;
//! * where the fill alone lets too much through, the text also carries its
//!   own: a soft edge in the fill's color, at least as strong as is missing.
//!
//! On a solid surface it changes nothing, and [`TextGuard::new`] is `None`.

use crate::{Hsla, Rgba};

/// WCAG AA for text, and for icons.
pub(crate) const TEXT_CONTRAST: f32 = 4.5;
pub(crate) const ICON_CONTRAST: f32 = 3.0;
/// How far (logical pixels, each way) the soft edge reaches.
pub(crate) const EDGE_REACH: f32 = 0.75;
/// The four copies the soft edge is made of.
pub(crate) const EDGE_OFFSETS: [(f32, f32); 4] = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];

/// At this opacity nothing shows through.
const OPAQUE: f32 = 0.999;
/// The ground a text color of its own hue can still stand out from: at most
/// this luminance under light text, at least this one under dark text.
const DARK_GROUND: f32 = 0.094;
const LIGHT_GROUND: f32 = 0.4;
/// A color with less contrast than this on the solid fill isn't text for it.
const OWN_CONTRAST: f32 = 2.0;
/// Text fainter than this has a fainter edge too, so it can fade out.
const FAINT: f32 = 0.25;
/// Halvings when a value is searched for (1/256: under one 8-bit step).
const STEPS: usize = 8;

/// See the module's documentation.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TextGuard {
    /// The solid fill, and the worst ground behind the text.
    fill: [f32; 3],
    ground: [f32; 3],
    /// Light text on a dark surface.
    light_ink: bool,
    /// The soft edge's color, with one copy's opacity.
    edge: Option<Hsla>,
}

impl TextGuard {
    /// The guard for text on `fill`, whose alpha is the surface's opacity.
    /// `behind` is the brightest (dark surfaces) or darkest (light ones)
    /// color that can show through; without one, white or black.
    pub fn new(fill: Hsla, behind: Option<Rgba>) -> Option<Self> {
        if fill.a >= OPAQUE {
            return None;
        }
        let solid = channels(fill.into());
        let light_ink = contrast(1.0, luminance(solid)) >= contrast(0.0, luminance(solid));
        let pole = if light_ink { [1.0; 3] } else { [0.0; 3] };
        let behind = behind.map_or(pole, channels);
        let ground = |opacity: f32| mix(behind, solid, opacity);
        let good = |opacity: f32| {
            let l = luminance(ground(opacity));
            if light_ink { l <= DARK_GROUND } else { l >= LIGHT_GROUND }
        };
        let opacity = fill.a.clamp(0.0, 1.0);
        let needed = if good(opacity) { opacity } else { search(opacity, good) };
        // `needed` is what the fill and one copy of the edge over it come to;
        // right at a stroke two of the four overlap.
        let edge = 1.0 - (1.0 - needed) / (1.0 - opacity);
        Some(Self {
            fill: solid,
            ground: ground(opacity),
            light_ink,
            edge: (needed > opacity).then(|| Hsla { a: edge, ..fill }),
        })
    }

    /// The guard for text on a surface that never gets brighter (dark ones)
    /// or darker (light ones) than `ground`, such as glass that holds what
    /// shows through it. It needs no soft edge: only colors are adjusted.
    pub fn held(fill: Hsla, ground: Rgba) -> Self {
        let solid = channels(fill.into());
        let light_ink = contrast(1.0, luminance(solid)) >= contrast(0.0, luminance(solid));
        Self { fill: solid, ground: channels(ground), light_ink, edge: None }
    }

    /// Whether `color` is meant for this surface. Dark text on a dark
    /// surface stands on something of its own, such as an accent button.
    fn covers(&self, color: [f32; 3]) -> bool {
        let (ink, fill) = (luminance(color), luminance(self.fill));
        (ink > fill) == self.light_ink && contrast(ink, fill) >= OWN_CONTRAST
    }

    /// The color to paint `color` in, for at most `target` contrast.
    pub(crate) fn ink(&self, color: Hsla, target: f32) -> Hsla {
        let ink = channels(color.into());
        if color.a <= 0.0 || !self.covers(ink) {
            return color;
        }
        let on = |ground: [f32; 3], ink: [f32; 3], a: f32| contrast(luminance(mix(ground, ink, a)), luminance(ground));
        // Text that is faint on purpose stays as faint as on the solid fill.
        let target = on(self.fill, ink, color.a).min(target);
        let pole = if self.light_ink { [1.0; 3] } else { [0.0; 3] };
        let good = |t: f32| on(self.ground, mix(ink, pole, t), color.a + (1.0 - color.a) * t) >= target;
        if good(0.0) {
            return color;
        }
        let t = search(0.0, good);
        let [r, g, b] = mix(ink, pole, t);
        Rgba { r, g, b, a: color.a + (1.0 - color.a) * t }.into()
    }

    /// The soft edge under text or an icon of `color`, if it needs one.
    pub(crate) fn edge(&self, color: Hsla) -> Option<Hsla> {
        let edge = self.edge?;
        self.covers(channels(color.into())).then(|| edge.opacity((color.a / FAINT).min(1.0)))
    }

    /// Whether text here carries a soft edge.
    pub(crate) fn has_edge(&self) -> bool {
        self.edge.is_some()
    }
}

/// The least value from `from` to 1 that is `good` (1 when none is).
fn search(from: f32, good: impl Fn(f32) -> bool) -> f32 {
    let (mut low, mut high) = (from, 1.0);
    for _ in 0..STEPS {
        let middle = (low + high) / 2.0;
        if good(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

fn channels(c: Rgba) -> [f32; 3] {
    [c.r, c.g, c.b]
}

/// `b` over `a` at opacity `t`, in sRGB like the renderer and compositors.
fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// WCAG relative luminance.
fn luminance([r, g, b]: [f32; 3]) -> f32 {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// WCAG contrast of two luminances.
fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hsla, rgb};

    /// Dark and light surfaces with their text, faint text and accents.
    const THEMES: [(u32, [u32; 4]); 3] = [
        (0x0e1416, [0xdee3e5, 0xbfc8cb, 0x82d3e4, 0x004e5a]),
        (0x121410, [0xe2e3dc, 0xc4c8bb, 0x00e639, 0x0c5218]),
        (0xfbf8ff, [0x1b1b21, 0x46464f, 0x32628d, 0xffffff]),
    ];

    fn fill(color: u32, opacity: f32) -> Hsla {
        Hsla { a: opacity, ..rgb(color).into() }
    }

    /// Contrast of what is painted against the ground with its edge, over
    /// `behind`.
    fn painted(guard: &TextGuard, surface: Hsla, behind: [f32; 3], color: Hsla, target: f32) -> f32 {
        let mut ground = mix(behind, channels(surface.into()), surface.a);
        if let Some(edge) = guard.edge(color) {
            for _ in 0..2 {
                ground = mix(ground, channels(edge.into()), edge.a);
            }
        }
        let ink = guard.ink(color, target);
        contrast(luminance(mix(ground, channels(ink.into()), ink.a)), luminance(ground))
    }

    #[test]
    fn text_on_a_held_surface_only_changes_its_colors() {
        for (surface, inks) in THEMES {
            let dark = luminance(channels(rgb(surface).into())) < 0.18;
            let ground = if dark { rgb(0x6b4a20) } else { rgb(0xd09a70) };
            let guard = TextGuard::held(fill(surface, 0.5), ground);
            assert!(!guard.has_edge());
            for ink in &inks[..3] {
                let ink = guard.ink(rgb(*ink).into(), 4.5);
                let (ink, ground) = (luminance(channels(ink.into())), luminance(channels(ground)));
                assert!(contrast(ink, ground) >= 4.45, "{surface:x}: {}", contrast(ink, ground));
            }
        }
    }

    #[test]
    fn text_is_readable_at_every_opacity_over_white_and_black() {
        for (surface, inks) in THEMES {
            for step in 0..100 {
                let surface = fill(surface, step as f32 / 100.0);
                let guard = TextGuard::new(surface, None).unwrap();
                for (ink, target) in inks[..3].iter().zip([TEXT_CONTRAST, TEXT_CONTRAST, ICON_CONTRAST]) {
                    for behind in [[1.0; 3], [0.5; 3], [0.0; 3]] {
                        let got = painted(&guard, surface, behind, rgb(*ink).into(), target);
                        assert!(got >= target - 0.1, "{ink:06x} at {step}% over {behind:?}: {got}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_solid_surface_and_text_on_its_own_fill_are_left_alone() {
        assert_eq!(TextGuard::new(fill(0x0e1416, 1.0), None), None);
        for (surface, inks) in THEMES {
            let guard = TextGuard::new(fill(surface, 0.4), None).unwrap();
            // Text on an accent button: dark on dark themes, white on light.
            for own in if surface == 0xfbf8ff { [inks[3], 0xf2f3ff] } else { [0x00363f, 0x003907] } {
                let own: Hsla = rgb(own).into();
                assert_eq!(guard.ink(own, TEXT_CONTRAST), own);
                assert_eq!(guard.edge(own), None);
            }
        }
    }

    #[test]
    fn colors_that_already_pass_do_not_change() {
        let guard = TextGuard::new(fill(0x0e1416, 0.95), None).unwrap();
        for ink in [0xdee3e5, 0xbfc8cb, 0x82d3e4] {
            let ink: Hsla = rgb(ink).into();
            assert_eq!(guard.ink(ink, TEXT_CONTRAST), ink);
        }
        assert!(!guard.has_edge(), "the fill is enough");
    }

    #[test]
    fn faint_text_stays_faint_but_as_visible_as_on_the_solid_surface() {
        let surface = fill(0x0e1416, 0.6);
        let guard = TextGuard::new(surface, None).unwrap();
        let faint = Hsla { a: 0.3, ..rgb(0xdee3e5).into() };
        let solid = channels(surface.into());
        let before = contrast(luminance(mix(solid, channels(faint.into()), faint.a)), luminance(solid));
        let after = painted(&guard, surface, [1.0; 3], faint, TEXT_CONTRAST);
        assert!(before < TEXT_CONTRAST && after >= before - 0.1, "{before} -> {after}");
        assert!(guard.ink(faint, TEXT_CONTRAST).a < 1.0);
        assert_eq!(guard.ink(hsla(0.0, 0.0, 1.0, 0.0), TEXT_CONTRAST).a, 0.0, "hidden stays hidden");
    }

    #[test]
    fn the_edge_comes_in_without_a_jump_and_a_known_background_needs_less() {
        for (surface, inks) in THEMES {
            let ink: Hsla = rgb(inks[0]).into();
            let mut last = 0.0;
            for step in (0..100).rev() {
                let guard = TextGuard::new(fill(surface, step as f32 / 100.0), None).unwrap();
                let edge = guard.edge(ink).map_or(0.0, |edge| edge.a);
                assert!(edge >= last - 0.02 && edge - last < 0.08, "{surface:06x} at {step}%: {last} -> {edge}");
                last = edge;
            }
        }
        let dim = Rgba { r: 0.2, g: 0.2, b: 0.25, a: 1.0 };
        assert!(!TextGuard::new(fill(0x0e1416, 0.3), Some(dim)).unwrap().has_edge());
    }
}
