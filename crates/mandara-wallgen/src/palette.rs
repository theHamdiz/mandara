//! Every palette ([`PaletteSpec`]) resolves to a [`Scheme`]: its stops
//! ordered from deepest to brightest, with a smooth OKLab ramp through them.

use mandara_wallgen_model::palette::{MAX_STOPS, MIN_STOPS, PaletteSpec};

use crate::color::Lab;

/// Samples in a scheme's precomputed ramp.
const RAMP_SAMPLES: usize = 512;
/// Light mode: the deepest stop becomes a pale ground at this lightness…
const LIGHT_GROUND_L: f32 = 0.955;
/// …the brightest stop an accent at this lightness…
const LIGHT_ACCENT_L: f32 = 0.64;
/// …and chroma is scaled from this factor (ground) to the next (accent).
const LIGHT_GROUND_CHROMA: f32 = 0.38;
const LIGHT_ACCENT_CHROMA: f32 = 1.05;

/// A palette's colors in OKLab.
pub trait Stops {
    /// The OKLab stops: valid ones only, at most [`MAX_STOPS`], falling back
    /// to the default palette when fewer than [`MIN_STOPS`] remain.
    fn stops(&self) -> Vec<Lab>;
}

impl Stops for PaletteSpec {
    fn stops(&self) -> Vec<Lab> {
        let stops: Vec<Lab> = self.hex_stops().iter().filter_map(|s| Lab::from_hex(s)).take(MAX_STOPS).collect();
        if stops.len() >= MIN_STOPS {
            return stops;
        }
        PaletteSpec::default().stops()
    }
}

/// A resolved palette: stops ordered deepest → brightest (for light mode,
/// remapped to a pale ground → saturated accents), and a ramp through them.
#[derive(Clone, Debug)]
pub struct Scheme {
    stops: Vec<Lab>,
    accents: Vec<Lab>,
    ramp: Vec<Lab>,
    pub light: bool,
}

impl Scheme {
    pub fn new(spec: &PaletteSpec, light: bool) -> Scheme {
        let mut stops = spec.stops();
        stops.sort_by(|a, b| a.l.total_cmp(&b.l).then(a.chroma().total_cmp(&b.chroma())));
        if light {
            let n = stops.len().max(2) - 1;
            stops = stops
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let r = i as f32 / n as f32;
                    let l = LIGHT_GROUND_L + (LIGHT_ACCENT_L - LIGHT_GROUND_L) * r;
                    let k = LIGHT_GROUND_CHROMA + (LIGHT_ACCENT_CHROMA - LIGHT_GROUND_CHROMA) * r;
                    Lab { l, a: s.a * k, b: s.b * k }
                })
                .collect();
        }
        let ramp = (0..RAMP_SAMPLES).map(|i| interpolate(&stops, i as f32 / (RAMP_SAMPLES - 1) as f32)).collect();
        let mut accents: Vec<Lab> = stops[stops.len() / 2..].to_vec();
        accents.sort_by(|a, b| b.chroma().total_cmp(&a.chroma()));
        Scheme { stops, accents, ramp, light }
    }

    /// Color at `t ∈ [0, 1]` along the deepest → brightest ramp.
    #[inline]
    pub fn ramp(&self, t: f32) -> Lab {
        let f = t.clamp(0.0, 1.0) * (RAMP_SAMPLES - 1) as f32;
        let i = (f as usize).min(RAMP_SAMPLES - 2);
        self.ramp[i].mix(self.ramp[i + 1], f - i as f32)
    }

    pub fn len(&self) -> usize {
        self.stops.len()
    }

    /// Stop `i` (deepest first), wrapping.
    pub fn stop(&self, i: usize) -> Lab {
        self.stops[i % self.stops.len()]
    }

    /// The deepest stop (the ground of a dark wallpaper).
    pub fn deep(&self) -> Lab {
        self.stops[0]
    }

    /// The brightest stop.
    pub fn bright(&self) -> Lab {
        self.stops[self.stops.len() - 1]
    }

    /// Accent `i`: cycles through the upper half of the stops, most
    /// colorful first, so blobs and lights get the palette's characters.
    pub fn accent(&self, i: usize) -> Lab {
        self.accents[i % self.accents.len()]
    }

    /// The warmest bright stop, for suns, lamps and glints: the upper-half
    /// stop whose hue is nearest gold, lifted toward white.
    pub fn sun(&self) -> Lab {
        let n = self.stops.len();
        let gold = Lab::from_lch(0.85, 0.12, SUN_HUE);
        let best = self.stops[n / 2..].iter().copied().max_by(|a, b| warmth(*a, gold).total_cmp(&warmth(*b, gold))).unwrap_or(self.bright());
        let lift = if self.light { SUN_LIFT_LIGHT } else { SUN_LIFT };
        best.mix(Lab::new(1.0, best.a * 0.4, best.b * 0.4), lift)
    }
}

/// OKLCh hue (radians) of warm sunlight.
const SUN_HUE: f32 = 1.2;
/// How far a sun color is lifted toward white (dark and light mode).
const SUN_LIFT: f32 = 0.35;
const SUN_LIFT_LIGHT: f32 = 0.5;

/// Similarity to gold weighted by lightness: picks a palette's "sun".
fn warmth(c: Lab, gold: Lab) -> f32 {
    let dh = (c.a - gold.a).hypot(c.b - gold.b);
    c.l * 0.6 + c.chroma() * 1.5 - dh * 2.0
}

/// Catmull–Rom-smoothed position along evenly spaced stops, blended in
/// OKLab (smooth through each stop, no kinks where segments meet).
fn interpolate(stops: &[Lab], t: f32) -> Lab {
    let n = stops.len();
    if n == 1 {
        return stops[0];
    }
    let f = t.clamp(0.0, 1.0) * (n - 1) as f32;
    let i = (f as usize).min(n - 2);
    let u = f - i as f32;
    let p0 = stops[i.saturating_sub(1)];
    let (p1, p2) = (stops[i], stops[i + 1]);
    let p3 = stops[(i + 2).min(n - 1)];
    let cr = |a: f32, b: f32, c: f32, d: f32| {
        let (u2, u3) = (u * u, u * u * u);
        0.5 * (2.0 * b + (c - a) * u + (2.0 * a - 5.0 * b + 4.0 * c - d) * u2 + (3.0 * b - a - 3.0 * c + d) * u3)
    };
    // Catmull–Rom can overshoot lightness between stops; keep it within
    // the segment so a ramp never pokes darker than its darkest stop.
    let l = cr(p0.l, p1.l, p2.l, p3.l).clamp(p1.l.min(p2.l), p1.l.max(p2.l));
    // Chroma follows its own spline so hue turns never pass through grey.
    let chroma = cr(p0.chroma(), p1.chroma(), p2.chroma(), p3.chroma()).clamp(p1.chroma().min(p2.chroma()), p1.chroma().max(p2.chroma()));
    Lab { l, a: cr(p0.a, p1.a, p2.a, p3.a), b: cr(p0.b, p1.b, p2.b, p3.b) }.with_chroma(chroma)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_wallgen_model::palette::PALETTES;

    #[test]
    fn every_named_palette_resolves_to_its_stops() {
        for p in PALETTES {
            assert_eq!(PaletteSpec::Named(p.id.into()).stops().len(), p.colors.len(), "{}", p.id);
        }
    }

    #[test]
    fn invalid_specs_fall_back() {
        let one = PaletteSpec::Custom(vec!["#ff0000".into(), "nope".into()]);
        assert_eq!(one.stops(), PaletteSpec::default().stops());
        let too_many = PaletteSpec::Custom(vec!["#101010".into(); 12]);
        assert_eq!(too_many.stops().len(), MAX_STOPS);
    }

    #[test]
    fn scheme_orders_and_ramps_smoothly() {
        let s = Scheme::new(&PaletteSpec::Custom(vec!["#ffd56e".into(), "#050817".into(), "#7eabff".into()]), false);
        assert!(s.deep().l < s.stop(1).l && s.stop(1).l < s.bright().l);
        let mut prev = s.ramp(0.0);
        for i in 1..=200 {
            let c = s.ramp(i as f32 / 200.0);
            let step = (c.l - prev.l).abs() + (c.a - prev.a).abs() + (c.b - prev.b).abs();
            assert!(step < 0.03, "ramp jumps at {i}");
            prev = c;
        }
        let light = Scheme::new(&PaletteSpec::default(), true);
        assert!(light.deep().l > 0.9 && light.bright().l < 0.7);
        assert!(s.sun().l > 0.7);
    }
}
