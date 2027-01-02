//! What the glass is like, and the optics that gives a piece of it.

use std::cell::Cell;

use gpui::{Bounds, Corners, GlassBand, Hsla, Lens, LensOptics, PANE_LEVELS, PaneStyle, Pixels, Window, px};

use crate::flow::Shape;

/// What every piece of glass is made of, each 0 to 1.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Material {
    /// How far the rim bends what is under it.
    pub bend: f32,
    /// How far its colours part there.
    pub dispersion: f32,
    /// Light on the rim.
    pub light: f32,
    /// How milky it is.
    pub tint: f32,
    /// How frosted it is.
    pub blur: f32,
}

impl Material {
    pub const DEFAULT: Self = Self { bend: 0.6, dispersion: 0.3, light: 0.75, tint: 0.3, blur: 0.4 };
}

thread_local! {
    static MATERIAL: Cell<Material> = const { Cell::new(Material::DEFAULT) };
}

/// The material of the glass this thread draws.
pub fn material() -> Material {
    MATERIAL.get()
}

/// Changes what glass is made of from the next frame on.
pub fn set_material(material: Material) {
    MATERIAL.set(material);
}

/// The sloping rim as a share of a piece's shorter side, and its bounds.
const EDGE: (f32, f32, f32) = (0.38, 4.0, 14.0);
/// The furthest the rim reaches in, as a multiple of its own width.
const BEND: f32 = 3.3;
const DISPERSION: f32 = 0.3;
/// The softest frost of a control.
const BLUR_PX: f32 = 5.0;
const SHADE: f32 = 0.75;
/// The share of its light and shade that glass at rest shows: an edge you
/// feel more than see. Lifted glass catches all of it.
const REST: f32 = 0.45;
/// The frost of glass lying over writing: what is under it can't be read.
const FLOAT_BLUR_PX: f32 = 9.0;
/// A little more colour than what is under it has, as real glass shows.
const VIBRANCY: f32 = 0.12;
/// The whitest milk.
const MILK: f32 = 0.34;
/// How much lifted glass magnifies.
const MAGNIFY: f32 = 0.16;
/// A pane's rim: its share of a thin surface, so that the middle stays flat,
/// its width, and how far it bends, in rim widths.
const PANE_EDGE: (f32, f32) = (0.4, 14.0);
const PANE_BEND: f32 = 3.5;
const PANE_SHADE: f32 = 0.5;
/// The share of the material's light on a pane's rim.
const PANE_LIGHT: f32 = 0.6;
/// A pane's frost: how soon it covers the clear picture, and how soft the two
/// are, logical px, clear and as frosted as it gets.
const HAZE: f32 = 1.5;
const HAZE_PX: (f32, f32) = (3.0, 22.0);
const CLEAR_PX: (f32, f32) = (0.0, 2.0);
/// How soft a picture's own size looks, in its pixels.
const SOFT: f32 = 0.65;
/// How near two drops join, as a share of their height.
const JOIN: f32 = 0.55;

/// How a piece of glass treats what is under it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum Optics {
    /// Colour and light only: nothing under it is looked at.
    Light(f32),
    /// Bends and, if the material is, frosted.
    Bends,
    /// The same, frosted enough to lie over writing.
    Floats,
    /// Clear, `lift` of the way off the surface: bends and magnifies.
    Lifted(f32),
}

impl Optics {
    fn of(self, side: f32) -> LensOptics<Pixels> {
        let m = material();
        let edge = (side * EDGE.0).clamp(EDGE.1, EDGE.2).min(side * 0.5);
        let plain = LensOptics { edge: px(edge), bend: px(0.0), merge: px(side * JOIN), blur: px(0.0), dispersion: 0.0, light: m.light, shade: SHADE, band: GlassBand::CLEAR, magnify: 1.0 };
        let bend = m.bend * edge * BEND;
        match self {
            Optics::Light(share) => LensOptics { light: m.light * REST * share, shade: SHADE * REST * share, ..plain },
            Optics::Bends => LensOptics { bend: px(bend), blur: px(m.blur * BLUR_PX), dispersion: m.dispersion * DISPERSION, band: GlassBand { colour: 1.0 + VIBRANCY, ..GlassBand::CLEAR }, ..plain },
            Optics::Floats => LensOptics { blur: px(FLOAT_BLUR_PX), light: m.light * REST, shade: SHADE * REST, ..Optics::Bends.of(side) },
            Optics::Lifted(lift) => LensOptics {
                bend: px(bend * lift),
                dispersion: m.dispersion * DISPERSION * lift,
                light: m.light * lift,
                shade: SHADE * lift,
                band: GlassBand { colour: 1.0 + VIBRANCY * lift, ..GlassBand::CLEAR },
                magnify: 1.0 + MAGNIFY * lift,
                ..plain
            },
        }
    }
}

/// A surface `thickness` px thick, its shapes reaching `merge` px to join,
/// over a picture of `density` pixels on each logical one.
pub(crate) fn pane_style(thickness: f32, merge: f32, band: GlassBand, density: f32) -> PaneStyle {
    pane_style_of(&material(), thickness, merge, band, density)
}

/// The same of another material.
pub(crate) fn pane_style_of(m: &Material, thickness: f32, merge: f32, band: GlassBand, density: f32) -> PaneStyle {
    let edge = (thickness * PANE_EDGE.0).clamp(0.0, PANE_EDGE.1);
    // The size whose own softness is as soft as `px`.
    let level = |range: (f32, f32)| {
        let soft = (range.0 + (range.1 - range.0) * m.blur) * density / SOFT;
        soft.max(1.0).log2().min((PANE_LEVELS - 1) as f32)
    };
    PaneStyle {
        edge: px(edge),
        bend: px(edge * PANE_BEND * m.bend),
        merge: px(merge),
        dispersion: m.dispersion * DISPERSION,
        light: m.light * PANE_LIGHT,
        shade: PANE_SHADE,
        haze: (m.blur * HAZE).min(1.0),
        // (A whole size for the haze: between two it takes twice the samples.)
        levels: [level(CLEAR_PX), level(HAZE_PX).round()],
        band,
    }
}

/// The milk of glass that is `share` as milky as the material.
pub(crate) fn milk(share: f32) -> Hsla {
    gpui::white().opacity(material().tint * MILK * share)
}

/// Paints one piece of glass.
pub(crate) fn paint(window: &mut Window, bounds: Bounds<Pixels>, corners: Corners<Pixels>, tint: Hsla, optics: Optics) {
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    window.paint_lens(&Lens { bounds, corner_radii: corners, drop: None, tint, optics: optics.of(side), snap: true });
}

/// Paints glass that may be on its way: two drops joining.
pub(crate) fn paint_shape(window: &mut Window, shape: &Shape, radius: Option<Pixels>, tint: Hsla, optics: Optics) {
    let round = |b: &Bounds<Pixels>| {
        let half = b.size.width.min(b.size.height) / 2.0;
        radius.map_or(half, |r| r.min(half))
    };
    let body = shape.body;
    let side = f32::from(body.size.width.min(body.size.height));
    window.paint_lens(&Lens {
        bounds: body,
        corner_radii: Corners::all(round(&body)),
        drop: shape.drop.map(|d| (d, round(&d))),
        tint,
        optics: optics.of(side),
        snap: shape.lift == 0.0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_at_rest_looks_at_nothing_and_lifted_glass_starts_from_it() {
        for side in [1.0, 18.0, 32.0, 400.0] {
            let light = Optics::Light(1.0).of(side);
            assert_eq!((light.bend, light.blur, light.magnify, light.band), (px(0.0), px(0.0), 1.0, GlassBand::CLEAR));
            assert!(light.edge <= px(side * 0.5), "{side}");
            let (rest, up) = (Optics::Lifted(0.0).of(side), Optics::Lifted(1.0).of(side));
            assert_eq!((rest.bend, rest.light, rest.magnify), (px(0.0), 0.0, 1.0), "nothing jumps when it lifts");
            assert!(up.bend > px(0.0) && up.magnify > 1.0);
        }
    }

    #[test]
    fn the_material_is_followed() {
        set_material(Material { bend: 0.0, blur: 1.0, light: 0.0, ..Material::DEFAULT });
        let o = Optics::Bends.of(30.0);
        assert_eq!((o.bend, o.blur, o.light), (px(0.0), px(BLUR_PX), 0.0));
        let clear = pane_style(34.0, 0.0, GlassBand::CLEAR, 0.5);
        assert_eq!((clear.bend, clear.light, clear.haze), (px(0.0), 0.0, 1.0));
        set_material(Material { blur: 0.0, ..Material::DEFAULT });
        assert_eq!((Optics::Bends.of(30.0).blur, Optics::Floats.of(30.0).blur), (px(0.0), px(FLOAT_BLUR_PX)), "what lies over writing always hides it");
        let clear = pane_style(34.0, 0.0, GlassBand::CLEAR, 0.5);
        assert_eq!((clear.haze, clear.levels[0]), (0.0, 0.0), "the picture as it is");
        set_material(Material::DEFAULT);
        // A thin surface keeps a flat middle; a finer copy is as soft.
        let (bar, panel) = (pane_style(28.0, 0.0, GlassBand::CLEAR, 0.5), pane_style(400.0, 0.0, GlassBand::CLEAR, 1.0));
        assert!(bar.edge * 2.0 < px(28.0) && bar.bend < panel.bend && panel.edge == px(PANE_EDGE.1));
        assert!((panel.levels[1] - bar.levels[1] - 1.0).abs() < 0.01);
    }
}
