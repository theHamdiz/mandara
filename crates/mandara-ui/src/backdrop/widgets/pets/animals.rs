//! The animals: their bodies, coats and faces, built from soft shapes.

use mandara_config::desktop_widgets::PetAnimal as Kind;

use super::fur::{Ear, Eye, Form, FramedEar, Nose, Part, Stroke, V, fbm, rgb, smooth};

/// Colour and hair length factor at a point with this normal.
pub type Paint = Box<dyn Fn(V, V) -> (V, f32)>;
fn egg(c: V, r: V, k: f32, flow: V, fur: f32) -> Part { Part { form: Form::Egg { c, r }, k, flow, fur } }
fn limb(a: V, b: V, ra: f32, rb: f32, k: f32, flow: V, fur: f32) -> Part { Part { form: Form::Limb { a, b, ra, rb }, k, flow, fur } }
fn both(p: Part) -> [Part; 2] { let q = match p.form { Form::Egg { c, r } => Form::Egg { c: c.mirror(), r }, Form::Limb { a, b, ra, rb } => Form::Limb { a: a.mirror(), b: b.mirror(), ra, rb } }; [p, Part { form: q, flow: p.flow.mirror(), ..p }] }
fn chain(pts: &[V], r: impl Fn(f32) -> f32, fur: impl Fn(f32) -> f32) -> Vec<Part> {
    let n = (pts.len() - 1) as f32;
    pts.windows(2).enumerate().map(|(i, w)| limb(w[0], w[1], r(i as f32 / n), r((i + 1) as f32 / n), 0.05, (w[1] - w[0]).unit(), fur((i as f32 + 0.5) / n))).collect()
}
fn ell(p: V, c: (f32, f32), r: (f32, f32)) -> f32 { V((p.0.abs() - c.0) / r.0, (p.1 - c.1) / r.1, 0.0).length() }

/// A coat: the colours its patterns are painted with.
#[derive(Clone, Copy)]
pub struct Coat { pub main: V, pub dark: V, pub light: V, pub white: V, pub mark: f32, pub socks: f32, pub bib: f32, pub iris: V, pub iris2: V, pub nose: V, pub skin: V }

pub fn coats(k: Kind) -> Vec<Coat> {
    let c = |main, dark, light, white, mark, socks, bib, iris, iris2, nose, skin| Coat { main: rgb(main), dark: rgb(dark), light: rgb(light), white: rgb(white), mark, socks, bib, iris: rgb(iris), iris2: rgb(iris2), nose: rgb(nose), skin: rgb(skin) };
    match k {
        Kind::Cat => vec![
            c(0xDF9448, 0xA4501A, 0xF1CB9A, 0xFAF1E4, 1.0, 1.0, 1.0, 0x6E8F2A, 0xD9C24A, 0xCB7A6E, 0xD98F7C),
            c(0x9C9288, 0x3F3A37, 0xCFC6B8, 0xF4EFE7, 1.0, 0.0, 0.35, 0x5F8F3A, 0xCFCB52, 0xB4665C, 0xB98577),
            c(0x2B2829, 0x121113, 0x3B3737, 0xF6F3EE, 0.25, 1.0, 1.0, 0x7F9A2C, 0xE6CF45, 0x3A2A2A, 0x6E5049),
            c(0xE9DCC6, 0x4B362C, 0xF4EBDC, 0xF7F0E4, 0.0, -1.0, 0.0, 0x2C62B8, 0x7FB4EC, 0x4A332C, 0x8A6558),
        ],
        Kind::Dog => vec![
            c(0xCB7B36, 0x8A4718, 0xEBC08A, 0xFBF3E6, 0.0, 1.0, 1.0, 0x3A1D0E, 0x7A431E, 0x1B1716, 0xC79483),
            c(0x2A2523, 0x121011, 0xB9692F, 0xF6EBDB, 0.0, 1.0, 1.0, 0x2E180D, 0x6B3A1B, 0x141212, 0x9A7468),
            c(0xEBD6B2, 0xC79F69, 0xF7EBD3, 0xFDF8EE, 0.0, 1.0, 0.7, 0x3A1D0E, 0x7A431E, 0x2A211F, 0xDDB0A0),
            c(0x6E737A, 0x2C2F35, 0xB9BDC2, 0xF8F8F6, 0.0, 1.0, 1.0, 0x2F6FB5, 0x9CD0F2, 0x1B1919, 0xA98B84),
        ],
        Kind::Rabbit => vec![
            c(0xA9835A, 0x5E4530, 0xDCC29C, 0xF6EEE0, 0.6, 0.4, 0.5, 0x2A160C, 0x5A3218, 0xB98274, 0xD9A290),
            c(0xF4F0EA, 0xD8D0C6, 0xFBF9F5, 0xFFFDF9, 0.0, 0.0, 0.0, 0x5B2A33, 0xB4606A, 0xE0A39B, 0xEBB4AA),
            c(0x8D9099, 0x4E5159, 0xBFC2C8, 0xEDEDED, 0.4, 0.2, 0.3, 0x1E1A1E, 0x4A4048, 0x9B7F7C, 0xC29A94),
            c(0x37302D, 0x1A1716, 0x4A413C, 0xFAF6EF, 0.0, 1.0, 2.0, 0x20130C, 0x4C2C17, 0xB98274, 0xB78E82),
        ],
        Kind::Fox => vec![
            c(0xD0661F, 0x201715, 0xE79A55, 0xFBF4E9, 0.0, 1.0, 1.0, 0x8A4A0E, 0xE3A63A, 0x141112, 0x5A4038),
            c(0xF1F3F5, 0xC5CCD4, 0xFAFBFC, 0xFFFFFF, 0.0, 0.0, 0.0, 0x7A5218, 0xD9AE55, 0x1B181A, 0xC7B3AC),
            c(0x45484F, 0x17181B, 0x8E939B, 0xE9ECEF, 0.0, 1.0, 0.3, 0x9A6614, 0xEBC24E, 0x111011, 0x54484A),
        ],
    }
}

/// Everything that differs between the animals' heads.
pub struct Head { pub parts: Vec<Part>, pub ears: Vec<FramedEar>, pub eye: Eye, pub nose: Nose, pub strokes: Vec<Stroke>, pub coat: Paint, pub whorl: V, pub at: V }

fn pair(e: Ear) -> Vec<FramedEar> { vec![e.framed(), e.mirrored().framed()] }

fn whiskers(out: &mut Vec<Stroke>, at: V, n: usize, len: f32, col: V) {
    for s in [-1.0f32, 1.0] { for i in 0..n { let f = i as f32 / (n - 1) as f32; let y = at.1 - 0.028 * f;
        out.push(Stroke { pts: [V((at.0 + 0.012 * f) * s, y, at.2), V((at.0 + len * 0.52) * s, y + 0.045 - 0.05 * f, at.2 + 0.02), V((at.0 + len * (1.0 - 0.08 * f)) * s, y + 0.03 - 0.13 * f, at.2 - 0.08)], width: 0.0055, color: col, alpha: 0.75, taper: 0.85 }); } }
}

/// `asleep`: a rabbit's ears lie back.
pub fn head(k: Kind, ct: Coat, asleep: bool) -> Head {
    let lip = ct.nose * 0.35 + rgb(0x2A1410) * 0.5;
    let mut st = Vec::new();
    match k {
        Kind::Cat => {
            let mut parts = vec![
                egg(V(0.0, 0.035, 0.0), V(0.245, 0.215, 0.22), 0.05, V(0.0, 0.3, -0.8), 0.045),
                limb(V(0.0, 0.05, 0.17), V(0.0, -0.04, 0.262), 0.075, 0.034, 0.08, V(0.0, 0.6, -0.3), 0.022),
                egg(V(0.0, -0.135, 0.195), V(0.06, 0.045, 0.055), 0.05, V(0.0, -0.8, 0.1), 0.03),
            ];
            parts.extend(both(egg(V(0.118, -0.045, 0.075), V(0.128, 0.12, 0.13), 0.09, V(0.8, -0.45, -0.5), 0.065)));
            parts.extend(both(egg(V(0.041, -0.088, 0.238), V(0.058, 0.044, 0.050), 0.03, V(0.75, -0.35, -0.2), 0.026)));
            let ears = pair(Ear { base: V(0.140, 0.155, 0.0), tip: V(0.205, 0.365, -0.015), width: 0.098, thick: 0.012, face: V(0.42, 0.0, 1.0), hollow: -0.075, round: 0.66 });
            let e2 = ears.clone();
            let coat = move |p: V, _n: V| {
                let inn = e2.iter().map(|e| e.inside(p)).fold(0.0, f32::max);
                let ear = smooth(0.19, 0.25, p.1);
                let point = if ct.socks < 0.0 { smooth(0.19, 0.10, ell(V(p.0, p.1, 0.0), (0.0, -0.03), (1.0, 1.0)) + 0.05 * (fbm(p * 9.0) - 0.5)) * smooth(0.02, 0.12, p.2) } else { 0.0 };
                let up = smooth(0.05, 0.13, p.1);
                let fan = (p.0.abs() * 62.0 + fbm(p * 8.0) * 1.8).cos();
                let mut c = ct.main.mixed(ct.dark, ct.mark * smooth(0.1, 0.8, fan) * up * 0.9 * smooth(0.2, 0.1, p.0.abs()));
                let ch = ((p.1 * 46.0 - p.0.abs() * 14.0) + fbm(p * 7.0) * 2.0).sin();
                c = c.mixed(ct.dark, ct.mark * smooth(0.35, 0.85, ch) * smooth(0.12, 0.2, p.0.abs()) * smooth(0.18, 0.05, p.2) * 0.8);
                c = c.mixed(ct.light, smooth(0.05, 0.02, V((p.0.abs() - 0.105) * 0.8, p.1 - 0.080, 0.0).length()) * 0.7);
                let mz = smooth(0.125, 0.085, V(p.0 * 0.95, (p.1 + 0.105) * 1.15, 0.0).length() + 0.03 * (fbm(p * 12.0) - 0.5)) * smooth(0.08, 0.16, p.2);
                let blaze = smooth(0.026, 0.010, p.0.abs()) * smooth(0.15, 0.05, p.1) * smooth(0.1, 0.2, p.2);
                c = c.mixed(ct.white, mz.max(blaze * 0.8) * if ct.socks < 0.0 { 0.0 } else { ct.bib.max(0.6 * ct.mark) });
                c = c.mixed(ct.dark, point.max(if ct.socks < 0.0 { ear } else { 0.0 }));
                let tuft = smooth(0.55, 0.10, (p.1 - 0.19) / 0.16) ;
                (c.mixed(ct.skin.mixed(ct.light, 0.25 + 0.5 * tuft), inn * 0.92), 1.0 + inn * (0.5 + 1.6 * tuft))
            };
            st.push(Stroke { pts: [V(0.0, -0.062, 0.298), V(0.0, -0.08, 0.303), V(0.0, -0.095, 0.290)], width: 0.009, color: lip, alpha: 0.8, taper: 0.85 });
            for s in [-1.0f32, 1.0] { st.push(Stroke { pts: [V(0.0, -0.095, 0.290), V(0.02 * s, -0.122, 0.293), V(0.058 * s, -0.110, 0.268)], width: 0.009, color: lip, alpha: 0.75, taper: 0.85 }); }
            whiskers(&mut st, V(0.055, -0.075, 0.275), 5, 0.33, V(0.95, 0.93, 0.9));
            Head { parts, ears, whorl: V(0.0, -0.035, 0.30), at: V(0.0, 1.15, 0.24), strokes: st, coat: Box::new(coat),
                eye: Eye { c: V(0.104, 0.030, 0.158), r: 0.061, look: V(-0.08, 0.02, 1.0), open: 0.93, slit: 0.30, iris: ct.iris, iris2: ct.iris2, tilt: 0.20, pupil: 0.72, iris_size: 1.0 },
                nose: Nose { c: V(0.0, -0.035, 0.276), r: V(0.030, 0.023, 0.022), color: ct.nose } }
        }
        Kind::Dog | Kind::Fox => {
            let fox = k == Kind::Fox;
            let l = if fox { 1.08 } else { 1.0 }; let sl = if fox { 0.72 } else { 1.0 };
            let tipz = 0.40 * l;
            let mut parts = vec![
                egg(V(0.0, 0.035, 0.0), V(0.235, 0.205, 0.22), 0.05, V(0.0, 0.3, -0.8), 0.05),
                limb(V(0.0, 0.0, 0.14), V(0.0, -0.055, tipz - 0.035), 0.108 * sl, 0.050 * sl, 0.09, V(0.0, 0.35, -0.8), 0.024),
                limb(V(0.0, -0.085, 0.12), V(0.0, -0.105, tipz - 0.075), 0.075 * sl, 0.036 * sl, 0.04, V(0.0, -0.5, -0.6), 0.028),
            ];
            parts.extend(both(egg(V(0.125, -0.045, 0.045), V(0.135, 0.135, 0.13), 0.09, V(0.85, -0.45, -0.45), if fox { 0.10 } else { 0.085 })));
            parts.extend(both(egg(V(0.030 * sl, -0.075, tipz - 0.075), V(0.045 * sl, 0.040, 0.060), 0.03, V(0.5, -0.4, -0.7), 0.022)));
            let ears = pair(if fox { Ear { base: V(0.135, 0.145, -0.01), tip: V(0.215, 0.400, -0.02), width: 0.105, thick: 0.013, face: V(0.38, 0.0, 1.0), hollow: -0.075, round: 0.70 } } else { Ear { base: V(0.138, 0.150, 0.0), tip: V(0.190, 0.335, 0.02), width: 0.085, thick: 0.020, face: V(0.36, -0.1, 1.0), hollow: -0.055, round: 0.62 } });
            let e2 = ears.clone();
            let coat = move |p: V, _n: V| {
                let inn = e2.iter().map(|e| e.inside(p)).fold(0.0, f32::max);
                let j = 0.05 * (fbm(p * 9.0) - 0.5);
                let mut c = ct.main.mixed(ct.dark, 0.55 * smooth(0.45, 0.7, fbm(p * 14.0)) * smooth(0.02, 0.2, p.1));
                // Pale brows, cheeks and muzzle.
                let brow = smooth(0.036, 0.018, V((p.0.abs() - 0.085) * 0.8, p.1 - 0.108, 0.0).length() + j * 0.3) * if fox { 0.0 } else { 1.0 };
                let under = smooth(0.035, -0.035, p.1 + 0.055 + j - 0.10 * smooth(0.06, 0.2, p.0.abs()) + if fox { 0.0 } else { 0.03 } * smooth(0.2, 0.38, p.2));
                let warm = smooth(0.055, 0.0, p.1 + 0.02 + j - 0.06 * smooth(0.05, 0.2, p.0.abs()));
                c = c.mixed(ct.light, (warm * 0.8).max(brow)).mixed(ct.white, under * ct.bib.max(0.6));
                if fox { let tear = smooth(0.030, 0.012, V(p.0.abs() - 0.075 + (p.2 - 0.2) * 0.12, (p.1 + 0.035) * 0.8, 0.0).length()) * smooth(0.12, 0.2, p.2); c = c.mixed(ct.dark, tear * 0.6); }
                let back = smooth(0.24, 0.33, p.1) * if fox { 1.0 } else { 0.35 };
                c = c.mixed(ct.dark, back);
                let tuft = smooth(0.60, 0.10, (p.1 - 0.18) / 0.16);
                (c.mixed(ct.skin.mixed(ct.white, 0.35 + 0.6 * tuft), inn * 0.92), 1.0 + inn * (0.4 + 1.5 * tuft))
            };
            let y = -0.098;
            st.push(Stroke { pts: [V(0.0, -0.066, tipz + 0.012), V(0.0, -0.085, tipz + 0.012), V(0.0, y - 0.004, tipz - 0.010)], width: 0.010, color: lip, alpha: 0.85, taper: 0.85 });
            for s in [-1.0f32, 1.0] { st.push(Stroke { pts: [V(0.0, y - 0.004, tipz - 0.008), V(0.045 * sl * s, y - 0.030, tipz - 0.04), V(0.098 * sl * s, y + 0.012, tipz - 0.165)], width: 0.011, color: lip, alpha: 0.8, taper: 0.85 }); }
            whiskers(&mut st, V(0.045 * sl, -0.075, tipz - 0.06), 4, 0.17, ct.dark * 0.6 + V(0.05, 0.05, 0.05));
            Head { parts, ears, whorl: V(0.0, -0.03, tipz), at: V(0.0, if fox { 1.16 } else { 1.18 }, 0.25), strokes: st, coat: Box::new(coat),
                eye: Eye { c: V(0.090, 0.045, 0.172), r: if fox { 0.041 } else { 0.042 }, look: V(-0.05, -0.02, 1.0), open: if fox { 0.92 } else { 1.0 }, slit: if fox { 0.45 } else { 0.0 }, iris: ct.iris, iris2: ct.iris2, tilt: if fox { 0.42 } else { 0.24 }, pupil: 0.58, iris_size: 1.16 },
                nose: Nose { c: V(0.0, -0.032, tipz - 0.006), r: V(0.040 * sl.max(0.8), 0.030, 0.030), color: ct.nose } }
        }
        Kind::Rabbit => {
            let mut parts = vec![
                egg(V(0.0, 0.02, -0.01), V(0.185, 0.185, 0.235), 0.06, V(0.0, 0.25, -0.9), 0.045),
                egg(V(0.0, -0.035, 0.135), V(0.112, 0.112, 0.135), 0.09, V(0.0, 0.3, -0.9), 0.030),
            ];
            parts.extend(both(egg(V(0.085, -0.070, 0.05), V(0.115, 0.105, 0.13), 0.09, V(0.8, -0.5, -0.5), 0.055)));
            parts.extend(both(egg(V(0.033, -0.078, 0.225), V(0.048, 0.042, 0.045), 0.03, V(0.7, -0.4, -0.3), 0.022)));
            let tip = if asleep { V(0.165, 0.330, -0.520) } else { V(0.150, 0.600, -0.150) };
            let face = if asleep { V(0.75, 0.9, 0.3) } else { V(0.45, 0.0, 1.0) };
            let ears = pair(Ear { base: V(0.070, 0.150, -0.075), tip, width: 0.066, thick: 0.017, face, hollow: -0.040, round: 0.42 });
            let e2 = ears.clone();
            let coat = move |p: V, _n: V| {
                let inn = e2.iter().map(|e| e.inside(p)).fold(0.0, f32::max);
                let j = 0.05 * (fbm(p * 9.0) - 0.5);
                let mut c = ct.main.mixed(ct.dark, ct.mark * smooth(0.42, 0.68, fbm(p * 26.0)) * 0.75);
                c = c.mixed(ct.dark, ct.mark * smooth(0.45, 0.62, p.1) * 0.8);
                let ring = smooth(1.75, 1.15, ell(p, (0.128, 0.040), (0.058, 0.055))) * smooth(-0.02, 0.05, p.2);
                c = c.mixed(ct.light, ring * 0.8 * ct.bib.min(1.0));
                let mz = smooth(0.105, 0.065, V(p.0, (p.1 + 0.10) * 1.1, 0.0).length() + j) * smooth(0.1, 0.17, p.2);
                c = c.mixed(ct.white, mz * ct.bib.min(1.0));
                if ct.bib > 1.5 { let blaze = smooth(0.06, 0.03, p.0.abs() - 0.10 * smooth(0.05, -0.12, p.1) + j) * smooth(0.0, 0.1, p.2); let neck = smooth(-0.10, -0.15, p.1 + j); c = c.mixed(ct.white, blaze.max(neck)); }
                (c.mixed(ct.skin, inn * 0.88), 1.0 - 0.45 * inn)
            };
            st.push(Stroke { pts: [V(0.0, -0.066, 0.282), V(0.0, -0.08, 0.282), V(0.0, -0.098, 0.262)], width: 0.009, color: lip, alpha: 0.75, taper: 0.85 });
            for s in [-1.0f32, 1.0] { st.push(Stroke { pts: [V(0.0, -0.098, 0.264), V(0.018 * s, -0.118, 0.262), V(0.042 * s, -0.112, 0.245)], width: 0.008, color: lip, alpha: 0.6, taper: 0.85 }); }
            whiskers(&mut st, V(0.045, -0.072, 0.255), 5, 0.28, V(0.92, 0.90, 0.87));
            Head { parts, ears, whorl: V(0.0, -0.035, 0.27), at: V(0.0, 0.80, 0.30), strokes: st, coat: Box::new(coat),
                eye: Eye { c: V(0.128, 0.040, 0.105), r: 0.053, look: V(0.62, 0.02, 1.0), open: 1.0, slit: 0.0, iris: ct.iris, iris2: ct.iris2, tilt: 0.10, pupil: 0.80, iris_size: 1.35 },
                nose: Nose { c: V(0.0, -0.045, 0.262), r: V(0.024, 0.018, 0.018), color: ct.nose } }
        }
    }
}

pub fn body(k: Kind, ct: Coat) -> (Vec<Part>, Paint) {
    let back = V(0.0, -0.75, -0.55); let down = V(0.0, -1.0, 0.08);
    if k == Kind::Rabbit {
        let mut b = vec![
            egg(V(0.0, 0.33, -0.22), V(0.32, 0.32, 0.38), 0.1, back, 0.07),
            egg(V(0.0, 0.42, 0.02), V(0.23, 0.29, 0.26), 0.14, back, 0.07),
            limb(V(0.0, 0.46, 0.08), V(0.0, 0.72, 0.22), 0.20, 0.14, 0.12, V(0.0, -1.0, 0.15), 0.075),
        ];
        b.extend(both(egg(V(0.23, 0.22, -0.10), V(0.13, 0.20, 0.27), 0.08, V(0.15, -0.55, -0.6), 0.06)));
        b.extend(both(limb(V(0.225, 0.055, -0.02), V(0.225, 0.05, 0.30), 0.062, 0.052, 0.05, V(0.0, -0.1, 1.0), 0.03)));
        b.extend(both(limb(V(0.090, 0.36, 0.20), V(0.080, 0.08, 0.31), 0.085, 0.048, 0.08, down, 0.04)));
        b.extend(both(egg(V(0.080, 0.045, 0.355), V(0.052, 0.045, 0.085), 0.04, V(0.0, -0.3, 1.0), 0.025)));
        let coat = move |p: V, n: V| {
            let j = 0.10 * (fbm(p * 7.0) - 0.5);
            let mut c = ct.main.mixed(ct.dark, ct.mark * smooth(0.42, 0.68, fbm(p * 22.0)) * 0.75);
            c = c.mixed(ct.light, 0.6 * ct.bib.min(1.0) * smooth(0.2, -0.6, n.1));
            let chest = smooth(0.17, 0.08, p.0.abs() + j) * smooth(0.12, 0.24, p.2) * smooth(0.18, 0.36, p.1);
            let sock = smooth(0.13, 0.07, p.1 + j * 0.5) * smooth(0.12, 0.22, p.2);
            c = c.mixed(ct.white, (chest * ct.bib.min(1.0)).max(sock * ct.socks));
            if ct.bib > 1.5 { c = c.mixed(ct.white, smooth(-0.02, 0.06, p.2 + j)); }
            (c, 1.0)
        };
        return (b, Box::new(coat));
    }
    let dog = k == Kind::Dog; let fox = k == Kind::Fox;
    let g = if dog { 1.08 } else if fox { 0.92 } else { 1.0 };
    let fl = if dog { 1.05 } else if fox { 1.15 } else { 1.0 };
    let leg = if dog { 1.18 } else if fox { 0.88 } else { 1.0 };
    let mut b = vec![
        egg(V(0.0, 0.34, -0.26), V(0.30 * g, 0.33, 0.33), 0.1, back, 0.075 * fl),
        limb(V(0.0, 0.42, -0.14), V(0.0, 0.86, 0.10), 0.28 * g, 0.19 * g, 0.16, back, 0.08 * fl),
        egg(V(0.0, 0.72, 0.16), V(0.17 * g, 0.26, 0.15), 0.12, V(0.0, -1.0, 0.25), 0.10 * fl),
        limb(V(0.0, 0.86, 0.10), V(0.0, 1.06, 0.17), 0.18 * g, 0.155 * g, 0.10, V(0.0, -1.0, 0.05), 0.09 * fl),
    ];
    b.extend(both(egg(V(0.205 * g, 0.27, -0.07), V(0.14, 0.24, 0.28), 0.07, V(0.15, -0.55, -0.6), 0.07 * fl)));
    b.extend(both(limb(V(0.23, 0.07, 0.05), V(0.235, 0.052, 0.27), 0.062, 0.052, 0.06, V(0.0, -0.1, 1.0), 0.035)));
    b.extend(both(limb(V(0.105 * g, 0.64, 0.16), V(0.095 * g, 0.13, 0.27), 0.095 * leg, 0.058 * leg, 0.09, down, 0.05)));
    b.extend(both(egg(V(0.095 * g, 0.056, 0.3185), V(0.068 * leg, 0.056, 0.088), 0.05, V(0.0, -0.3, 1.0), 0.026)));
    for x in [-1.0f32, 0.0, 1.0] { b.extend(both(egg(V(0.095 * g + 0.040 * x * leg, 0.040, 0.385 - 0.012 * x * x), V(0.025 * leg, 0.034, 0.034), 0.014, V(0.0, -0.3, 1.0), 0.018))); }
    for x in [-1.0f32, 0.0, 1.0] { b.extend(both(egg(V(0.235 + 0.036 * x, 0.038, 0.325 - 0.012 * x * x), V(0.024, 0.032, 0.034), 0.014, V(0.0, -0.3, 1.0), 0.018))); }
    let coat = move |p: V, n: V| {
        let j = 0.10 * (fbm(p * 7.0) - 0.5);
        let mut c = ct.main;
        if k == Kind::Cat {
            let w = fbm(p * 3.0) * 1.7 + fbm(p * 9.0) * 0.35;
            let s = ((p.1 * 0.55 + p.2 * 0.95 + p.0.abs() * 0.25) * 21.0 + w * 2.4).sin();
            c = c.mixed(ct.dark, ct.mark * smooth(0.15, 0.75, s) * smooth(0.25, 0.55, fbm(p * 2.2 + V(3.0, 1.0, 2.0)) + 0.12));
        } else {
            c = c.mixed(ct.dark, 0.5 * smooth(0.45, 0.68, fbm(p * 11.0)) * smooth(-0.1, 0.4, n.1 - n.2 * 0.5));
        }
        c = c.mixed(ct.light, smooth(0.35, 0.95, n.2) * 0.35 * smooth(0.0, 0.2, p.2));
        let bw = if k == Kind::Cat { 0.0 } else { 0.035 };
        let bw = bw + 0.10 * (p.1 - 0.72); let bib = smooth(0.18 + bw, 0.07 + bw, p.0.abs() + j * 1.6) * smooth(0.06, 0.20, p.2) * smooth(0.36, 0.56, p.1 + j);
        let sock_h = if fox { 0.42 } else { 0.0 };
        let sock = smooth(0.19 + sock_h, 0.08 + sock_h * 0.6, p.1 + j * 0.6) * smooth(0.10, 0.2, p.2);
        c = c.mixed(ct.white, bib * ct.bib);
        let foot = if fox || ct.socks < 0.0 { ct.dark } else if dog { ct.white.mixed(ct.light, 0.3) } else { ct.white };
        c = c.mixed(foot, sock * if ct.socks < 0.0 { 1.0 } else { ct.socks });
        (c, 1.0 + 0.35 * bib)
    };
    (b, Box::new(coat))
}

pub fn tail(k: Kind, ct: Coat, sway: f32) -> (Vec<Part>, Paint) {
    match k {
        Kind::Cat => {
            let lift = |f: f32| 0.085 + 0.16 * sway.max(0.0) * f * f;
            let pts: Vec<V> = (0..=9).map(|i| { let f = i as f32 / 9.0; let a = -1.75 + f * (2.55 + 0.25 * sway); V(0.12 + 0.46 * a.cos() * 0.98 + 0.05, lift(f), -0.12 + 0.50 * a.sin()) }).collect();
            let parts = chain(&pts, |f| 0.082 - 0.024 * f, |_| 0.075);
            let coat = move |p: V, _n: V| { let a = (p.2 + 0.12).atan2(p.0 - 0.17); let s = smooth(0.1, 0.7, (a * 13.0 + fbm(p * 6.0) * 2.0).sin()); let c = ct.main.mixed(ct.dark, s * 0.85 * ct.mark); (if ct.socks < 0.0 { ct.dark } else { c.mixed(ct.dark, 0.7 * ct.mark * smooth(0.45, 0.75, a)) }, 1.0) };
            (parts, Box::new(coat))
        }
        Kind::Fox => {
            let pts: Vec<V> = (0..=8).map(|i| { let f = i as f32 / 8.0; let a = -1.6 + f * (2.45 + 0.22 * sway); V(0.10 + 0.52 * a.cos(), 0.16 + 0.05 * sway.max(0.0) * f, -0.10 + 0.52 * a.sin()) }).collect();
            let parts = chain(&pts, |f| 0.075 + 0.075 * (f * 3.0).sin().max(0.0) - 0.05 * f * f, |f| 0.12 + 0.05 * f);
            let coat = move |p: V, _n: V| { let a = (p.2 + 0.10).atan2(p.0 - 0.10); let j = 0.3 * (fbm(p * 7.0) - 0.5); let c = ct.main.mixed(ct.dark, 0.55 * smooth(0.45, 0.7, fbm(p * 9.0))); (c.mixed(ct.dark, 0.6 * smooth(0.2, 0.45, a + j) * (1.0 - ct.white.0.min(ct.main.0))).mixed(ct.white, smooth(0.45, 0.62, a + j)), 1.0) };
            (parts, Box::new(coat))
        }
        Kind::Dog => {
            // Curled up over the back.
            let pts: Vec<V> = (0..=9).map(|i| { let f = i as f32 / 9.0; let a = -0.9 + f * 4.4; V(0.10 + 0.10 * f + 0.10 * sway * f, 0.62 + 0.155 * a.sin(), -0.58 - 0.155 * a.cos() + 0.02 * f) }).collect();
            let parts = chain(&pts, |f| 0.078 - 0.030 * f, |_| 0.115);
            let coat = move |p: V, n: V| { let inside = smooth(0.17, 0.08, V(0.0, p.1 - 0.62, p.2 + 0.58).length()); (ct.main.mixed(ct.white, (inside + 0.4 * smooth(0.2, 0.9, -n.1)).min(1.0) * 0.85), 1.0) };
            (parts, Box::new(coat))
        }
        Kind::Rabbit => {
            let parts = vec![egg(V(0.02 * sway, 0.22, -0.60), V(0.10, 0.10, 0.09), 0.05, V(0.0, 0.5, -0.8), 0.09)];
            (parts, Box::new(move |_p: V, _n: V| (ct.white.mixed(ct.main, if ct.bib > 1.5 { 0.9 } else { 0.15 }), 1.0)))
        }
    }
}


/// Where a curled-up pet rests its head.
pub fn pillow(k: Kind) -> V {
    V(-0.34, if k == Kind::Rabbit { 0.24 } else { 0.25 }, 0.30)
}

/// Curled up asleep: back, haunch and the tail round the front.
pub fn curled(k: Kind, ct: Coat) -> (Vec<Part>, Paint) {
    let fl = match k { Kind::Fox => 1.2, Kind::Dog => 1.1, _ => 1.0 };
    let along = V(0.75, -0.25, 0.2); let over = V(0.35, -0.8, 0.45);
    let mut b = vec![
        egg(V(0.10, 0.24, -0.08), V(0.50, 0.255, 0.36), 0.12, over, 0.075 * fl),
        egg(V(0.36, 0.22, 0.02), V(0.27, 0.225, 0.29), 0.10, over, 0.075 * fl),
        egg(V(-0.28, 0.20, 0.02), V(0.25, 0.20, 0.27), 0.12, along, 0.08 * fl),
        limb(V(0.10, 0.08, 0.30), V(-0.14, 0.055, 0.36), 0.066, 0.050, 0.05, V(-1.0, -0.1, 0.1), 0.035),
    ];
    if k == Kind::Rabbit { b.push(egg(V(0.62, 0.20, -0.06), V(0.09, 0.09, 0.09), 0.05, V(0.8, 0.2, 0.0), 0.09)); }
    else {
        let thick = match k { Kind::Fox => 1.65, Kind::Dog => 1.25, _ => 0.95 };
        let pts: Vec<V> = (0..=9).map(|i| { let f = i as f32 / 9.0; let a = 0.35 + f * 1.75; V(0.10 + 0.56 * a.cos(), 0.085 + 0.02 * thick, 0.02 + 0.44 * a.sin()) }).collect();
        b.extend(chain(&pts, move |f| 0.070 * thick * (0.75 + 0.5 * (f * 3.0).sin()) * (1.0 - 0.35 * f * f), move |_| 0.075 * fl * thick.max(1.0)));
    }
    let coat = move |p: V, n: V| {
        let j = 0.10 * (fbm(p * 7.0) - 0.5);
        let on_tail = k != Kind::Rabbit && { let q = V((p.0 - 0.10) / 0.56, 0.0, (p.2 - 0.02) / 0.44); q.length() > 0.80 && p.1 < 0.22 && p.2 > 0.10 };
        let a = ((p.2 - 0.02) / 0.44).atan2((p.0 - 0.10) / 0.56);
        let mut c = ct.main;
        match k {
            Kind::Cat => {
                let s = if on_tail { (a * 15.0 + fbm(p * 6.0) * 2.0).sin() } else { ((p.0 * 1.0 + p.1 * 0.25) * 21.0 + fbm(p * 3.0) * 5.0).sin() };
                c = c.mixed(ct.dark, ct.mark * smooth(0.15, 0.75, s) * 0.95);
                if ct.socks < 0.0 { c = c.mixed(ct.dark, if on_tail { 1.0 } else { 0.0 }); }
            }
            Kind::Rabbit => {
                c = c.mixed(ct.dark, ct.mark * smooth(0.42, 0.68, fbm(p * 22.0)) * 0.75);
                if ct.bib > 1.5 { c = c.mixed(ct.white, smooth(0.02, -0.06, p.0 + j)); }
                if p.0 > 0.62 { c = ct.white.mixed(ct.main, if ct.bib > 1.5 { 0.9 } else { 0.15 }); }
            }
            _ => {
                c = c.mixed(ct.dark, 0.5 * smooth(0.45, 0.68, fbm(p * 11.0)) * smooth(-0.1, 0.5, n.1));
                if on_tail { let tip = smooth(1.35, 1.65, a + j * 2.0); c = if k == Kind::Fox { c.mixed(ct.white, tip) } else { c.mixed(ct.white, 0.5 * smooth(0.3, -0.5, n.1)) }; }
            }
        }
        (c, 1.0)
    };
    (b, Box::new(coat))
}

