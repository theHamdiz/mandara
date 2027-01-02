//! An art direction in a design language.
//!
//! What everything is made of ([`DesignLanguage`]) and what it is drawn like
//! ([`Art`]) are two choices. A [`Voice`] is one direction carried out in one
//! language: a botanical desktop in tonal blocks is another than one of clear
//! glass. The language decides the matter, the plates, the controls, the bar's
//! form and the springs; the direction keeps its colours, its scenes and its
//! character, and now and then borrows a scene, a clock or a typeface from
//! another that goes with it.

use std::ops::Deref;

use super::art::{Art, Direction, Matter, Scene, Skin};
use super::{Corners, Dice, Wishes, rounded};
use crate::components::ComponentPreset as P;
use crate::desktop::{DesignLanguage, GlassStyle};
use crate::desktop_widgets::{ClockFace as F, DecorShape as D, PlateShape};
use crate::grain::GrainStyle;
use mandara_theme::SchemeVariant as V;

/// A direction as its language carries it out.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Voice {
    direction: Direction,
    pub language: DesignLanguage,
    /// The cast of glass everything is made of, in Liquid glass.
    pub glass: GlassStyle,
    /// The language was asked for: it also goes over component designs of
    /// your own.
    pub asked: bool,
}

impl Deref for Voice {
    type Target = Direction;
    fn deref(&self) -> &Direction {
        &self.direction
    }
}

/// How often a direction is carried out in a language that suits its matter,
/// when you don't say.
const GLASS_SHARE: f32 = 0.5;
const FROST_GLASS_SHARE: f32 = 0.15;
const TONAL_SHARE: f32 = 0.28;
/// How often a direction borrows one thing from another.
const BORROWS: f32 = 0.3;

/// What Material draws best: clocks that are shapes and blocks, and scenes of
/// plain solid forms.
const TONAL_CLOCKS: &[F] = &[F::Shape, F::Stack, F::Stacked, F::DayBlock, F::Boxes, F::Analog, F::Ring];
const TONAL_SCENES: &[Scene] = &[
    Scene::Corner(D::Disc, (1, 1), (400.0, 400.0)),
    Scene::Halo(D::Seeds, (8, 14), 4.0),
    Scene::Ground(D::Hills, (3, 6), 240.0),
    Scene::Beside(D::Confetti, (8, 14), (380.0, 760.0)),
    Scene::Corner(D::Rings, (3, 5), (380.0, 380.0)),
    Scene::Ground(D::Waves, (4, 8), 220.0),
];
const ROUND_TONAL_SKINS: &[Skin] = &[Skin::SolidShape(PlateShape::Cookie), Skin::SolidShape(PlateShape::Flower), Skin::SolidShape(PlateShape::Circle), Skin::Solid, Skin::Bare];
const SOFT_TONAL_SKINS: &[Skin] = &[Skin::SolidShape(PlateShape::Squircle), Skin::Solid, Skin::Solid, Skin::Bare];
/// What glass shows best: large thin figures, and light that moves behind them.
const GLASS_CLOCKS: &[F] = &[F::Minimal, F::Stacked, F::Ring, F::Analog, F::Stack, F::Superscript, F::Orbit];
const GLASS_SCENES: &[Scene] = &[Scene::Halo(D::Rings, (4, 9), 1.5), Scene::Pulse, Scene::Corner(D::Orbits, (3, 6), (380.0, 380.0)), Scene::Ground(D::Waves, (8, 18), 260.0), Scene::Corner(D::Disc, (1, 1), (420.0, 420.0))];
const GLASS_SKINS: &[Skin] = &[Skin::Glass, Skin::Glass, Skin::GlassShape(PlateShape::Squircle), Skin::GlassShape(PlateShape::Circle), Skin::GlassShape(PlateShape::Cookie)];

/// A cast of glass: bend, colours at the rim, light, milk and frost, each a
/// range.
const CASTS: [[(f32, f32); 5]; 5] = [
    // Clear as a window.
    [(0.6, 0.95), (0.1, 0.3), (0.55, 0.85), (0.05, 0.2), (0.0, 0.05)],
    // Frosted.
    [(0.3, 0.6), (0.0, 0.2), (0.4, 0.7), (0.25, 0.5), (0.5, 0.85)],
    // A prism.
    [(0.8, 1.0), (0.6, 1.0), (0.7, 0.95), (0.08, 0.25), (0.0, 0.15)],
    // Milk glass.
    [(0.35, 0.7), (0.0, 0.25), (0.5, 0.8), (0.5, 0.75), (0.2, 0.5)],
    // A lens, as it ships.
    [(0.5, 0.75), (0.2, 0.4), (0.65, 0.85), (0.2, 0.35), (0.3, 0.5)],
];

impl Voice {
    /// What `seed` makes of `w`: the direction, and the language it is in.
    pub(super) fn draw(seed: u64, w: &Wishes) -> Self {
        let drawn = Art::draw(seed, w);
        let Some(language) = w.language else {
            return Self::of(seed, w, drawn, native(drawn, &mut Dice::new(seed, "language")));
        };
        // One that is at home in the language, more often than not; the rest
        // are where the unusual ones come from.
        let mut dice = Dice::new(seed, "art of a language");
        let art = if w.own.art.is_some() || suits(drawn, language) || dice.chance(0.35) {
            drawn
        } else {
            let at_home: Vec<Art> = Art::ALL.into_iter().filter(|a| suits(*a, language) && w.mood.is_none_or(|m| a.direction().moods.contains(&m))).collect();
            if at_home.is_empty() { drawn } else { dice.pick(&at_home) }
        };
        Self::of(seed, w, art, language)
    }

    fn of(seed: u64, w: &Wishes, art: Art, language: DesignLanguage) -> Self {
        let mut v = Self { direction: *art.direction(), language, glass: GlassStyle::default(), asked: w.language.is_some() };
        if w.own.art.is_none() {
            v.borrow(&mut Dice::new(seed, "guest"));
        }
        let mut dice = Dice::new(seed, "voice");
        match language {
            DesignLanguage::Mandara => {}
            DesignLanguage::Material => v.tonal(&mut dice),
            DesignLanguage::LiquidGlass => v.glassy(&mut dice),
        }
        v
    }

    /// Takes one thing from a direction of the same matter and corners.
    fn borrow(&mut self, dice: &mut Dice) {
        if !dice.chance(BORROWS) {
            return;
        }
        let d = &mut self.direction;
        let alike: Vec<Art> = Art::ALL.into_iter().filter(|a| *a != d.art && a.direction().matter == d.matter && a.direction().corners == d.corners).collect();
        if alike.is_empty() {
            return;
        }
        let guest = dice.pick(&alike).direction();
        match dice.pick(&[0, 1, 2]) {
            0 => d.scenes = guest.scenes,
            1 => d.clocks = guest.clocks,
            _ => d.fonts = guest.fonts,
        }
    }

    /// Opaque blocks in tones of one colour, and no edge that isn't a shape.
    fn tonal(&mut self, dice: &mut Dice) {
        let d = &mut self.direction;
        if d.art == Art::Tonal {
            return;
        }
        (d.matter, d.grain) = (Matter::Matt, GrainStyle::None);
        if d.corners == Corners::Sharp {
            d.corners = Corners::Soft;
        }
        // Nothing set is everything Material's own.
        d.components = dice.pick(&[&[P::Classic][..], &[P::Classic], &[P::Tonal], &[P::MaterialYou, P::Expressive]]);
        d.skins = if d.corners == Corners::Round { ROUND_TONAL_SKINS } else { SOFT_TONAL_SKINS };
        d.variants = dice.pick(&[&[V::TonalSpot][..], &[V::Vibrant], &[V::Expressive, V::FruitSalad], &[V::Fidelity, V::TonalSpot]]);
        if dice.chance(0.5) {
            d.clocks = TONAL_CLOCKS;
        }
        if dice.chance(0.5) {
            d.scenes = TONAL_SCENES;
        }
    }

    /// Clear, lit at the rim, and nothing heavy behind it.
    fn glassy(&mut self, dice: &mut Dice) {
        let cast = dice.pick(&CASTS);
        let [bend, dispersion, light, tint, blur] = cast.map(|range| rounded(dice.within(range)));
        self.glass = GlassStyle { controls: true, bars: dice.chance(0.85), panels: dice.chance(0.85), bend, dispersion, light, tint, blur };
        let d = &mut self.direction;
        if d.matter != Matter::Glass {
            (d.matter, d.grain) = (Matter::Glass, GrainStyle::None);
            d.components = &[P::Glass, P::Classic, P::SoftTouch];
            d.skins = GLASS_SKINS;
            if d.corners == Corners::Sharp {
                d.corners = Corners::Soft;
            }
        }
        if dice.chance(0.35) {
            d.clocks = GLASS_CLOCKS;
        }
        if dice.chance(0.35) {
            d.scenes = GLASS_SCENES;
        }
    }

    /// Whether the desktop takes the language on. (Component designs of your
    /// own say what controls are like.)
    pub(super) fn worn(&self, keep_components: bool) -> bool {
        self.asked || !keep_components || !self.material()
    }

    pub(super) fn material(&self) -> bool {
        self.language.is_material()
    }
}

/// The language a direction is carried out in when you leave it open.
fn native(art: Art, dice: &mut Dice) -> DesignLanguage {
    use DesignLanguage::{LiquidGlass, Mandara, Material};
    let (glass, tonal) = match art.direction().matter {
        _ if art == Art::Tonal => (0.0, 1.0),
        Matter::Glass => (GLASS_SHARE, 0.0),
        Matter::Frost => (FROST_GLASS_SHARE, TONAL_SHARE),
        Matter::Matt => (0.0, TONAL_SHARE),
        // Fine lines and ink are what they are.
        Matter::Line | Matter::Ink => (0.0, 0.0),
    };
    let roll = dice.unit();
    if roll < glass {
        LiquidGlass
    } else if roll < glass + tonal {
        Material
    } else {
        Mandara
    }
}

/// Whether a direction is at home in `language`.
fn suits(art: Art, language: DesignLanguage) -> bool {
    let d = art.direction();
    match language {
        DesignLanguage::Mandara => art != Art::Tonal,
        DesignLanguage::Material => matches!(d.matter, Matter::Matt | Matter::Frost) && d.corners != Corners::Sharp,
        DesignLanguage::LiquidGlass => matches!(d.matter, Matter::Glass | Matter::Frost),
    }
}
