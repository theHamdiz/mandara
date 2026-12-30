//! A pet on the desktop: a cat, a dog, a rabbit or a fox that breathes,
//! blinks, looks around, swings its tail, sleeps at night, sways to music
//! and enjoys a click.
//!
//! It is drawn once ([`sprites`]) off the UI thread at the size it is
//! shown; a frame only places those pictures. Everything here follows from
//! the time, so nothing is kept between frames.

use std::f32::consts::{PI, TAU};
use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;

use chrono::{DateTime, Local, Timelike as _};
use mandara_config::desktop_widgets::{PetAnimal, PetWidget};
use mandara_config::widget_kinds::{ranges, within};
use tiny_skia::Pixmap;

use super::WidgetScene;
use super::actions::Action;
use super::fun::rand01;
use super::layout::{Composition, Hit, InkRole, Mark, MarkKind, Measure, Picture, face, style};

mod animals;
mod fur;
pub mod sprites;
#[cfg(test)]
mod tests;

use sprites::{AHEAD, Face, Layer, Pose, SWINGS, Sprites, TURNS};

/// Frames per second, awake and asleep.
pub const FPS: u32 = 12;
pub const SLEEP_FPS: u32 = 4;
/// It sleeps between these hours.
const SLEEP_FROM: u32 = 0;
const SLEEP_UNTIL: u32 = 6;
/// It enjoys a click this long, ms.
const POKE_MS: i64 = 3000;
/// Its box and where its feet stand in it, in sizes. Every movement stays
/// inside, so the box never changes.
const BOX: (f32, f32) = (1.60, 1.50);
const FEET: (f32, f32) = (0.76, 1.33);
/// A sleeper lies this much further up, in sizes.
const LIES: f32 = 0.10;
/// Breathing: seconds a breath, awake and asleep, and how much it grows.
const BREATH_S: (f32, f32) = (3.4, 4.8);
const BREATH: (f32, f32) = (0.010, 0.022);
/// Blinking: every so many seconds, and the parts of a blink.
const BLINK_EVERY_S: f32 = 4.3;
const BLINK: [f32; 3] = [0.09, 0.20, 0.29];
/// It may look elsewhere every so many seconds, turning this long.
const LOOK_EVERY_S: f32 = 5.0;
const LOOK_TURN_S: f32 = 0.55;
/// How often it looks straight ahead instead of around.
const LOOK_AHEAD: f32 = 0.45;
/// Tail swings a second: at rest, and when happy (a dog wags).
const SWING_HZ: f32 = 0.22;
const HAPPY_HZ: f32 = 0.7;
const WAG_HZ: f32 = 2.6;
/// Swaying to music: beats a second, the lean (radians) and the nod.
const BEAT_HZ: f32 = 1.0;
const LEAN: f32 = 0.055;
const NOD: f32 = 0.012;
/// Leaning into a pat, radians, and the little hop, in sizes.
const NUZZLE: f32 = 0.11;
const HOP: f32 = 0.035;
/// Hearts, notes and snores: seconds from rising to gone.
const RISE_S: f32 = 2.0;
/// The most a pet lives ahead of the clock, in tenths of a second.
const AHEAD_TENTHS: u64 = 3000;
/// Points along a heart's outline.
const HEART_POINTS: usize = 20;
const MS_PER_S: f32 = 1000.0;

/// A pet's drawings; two are the same when they are the same drawing.
#[derive(Clone)]
pub struct Drawn {
    sprites: Arc<Sprites>,
    key: u64,
}

impl Drawn {
    pub fn new(animal: PetAnimal, coat: u32, px: u32, pose: Pose) -> Option<Self> {
        let mut h = std::hash::DefaultHasher::new();
        (animal, coat, px, pose).hash(&mut h);
        Some(Self { sprites: Arc::new(sprites::make(animal, coat, px, pose)?), key: h.finish() })
    }

    /// `part` tells this pet's pictures apart.
    fn picture(&self, pixmap: &Arc<Pixmap>, part: u64) -> Picture {
        Picture { key: self.key.wrapping_add(part.wrapping_mul(0x9E37_79B9_7F4A_7C15)), pixmap: pixmap.clone() }
    }
}

impl PartialEq for Drawn {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl std::fmt::Debug for Drawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Drawn({:x})", self.key)
    }
}

/// Whether pets sleep at `now`.
pub fn asleep(now: &DateTime<Local>) -> bool {
    (SLEEP_FROM..SLEEP_UNTIL).contains(&now.hour())
}

/// How long ago (ms) pet `id` was clicked, while it still enjoys it.
pub fn poked(scene: &WidgetScene, id: &str, now: &DateTime<Local>) -> Option<i64> {
    scene.data.poked.get(id).map(|at| now.timestamp_millis() - at).filter(|d| (0..POKE_MS).contains(d))
}

#[derive(Clone, Copy, Default)]
pub struct Mood {
    pub poked: Option<i64>,
    pub music: bool,
    /// Seconds this pet is ahead of the clock, so two never move as one.
    pub ahead: f32,
}

/// How far ahead of the clock pet `id` lives, up to a few minutes.
pub fn ahead(id: &str) -> f32 {
    let mut h = std::hash::DefaultHasher::new();
    id.hash(&mut h);
    (h.finish() % AHEAD_TENTHS) as f32 / 10.0
}

/// Which way the head looks at `t`: a turn of the drawings, and whether it
/// is moving.
fn turn(t: f32) -> (usize, bool) {
    let looks = |slot: i64| {
        let slot = slot.rem_euclid(1 << 20) as u64;
        if rand01(11, slot) < LOOK_AHEAD { AHEAD as f32 } else { rand01(12, slot) * (TURNS - 1) as f32 }
    };
    let slot = (t / LOOK_EVERY_S).floor();
    let f = ((t - slot * LOOK_EVERY_S) / LOOK_TURN_S).clamp(0.0, 1.0);
    let (from, to) = (looks(slot as i64 - 1), looks(slot as i64));
    let at = from + (to - from) * f * f * (3.0 - 2.0 * f);
    ((at.round() as usize).min(TURNS - 1), f < 1.0 && (from - to).abs() > 1.0)
}

/// The eyes on `f` at `t`.
fn eyes(f: &Face, t: f32, (asleep, happy, turning): (bool, bool, bool)) -> Option<&Layer> {
    if happy {
        return f.glad.as_ref();
    }
    if asleep {
        return f.shut.as_ref();
    }
    let since = if turning { t % LOOK_EVERY_S } else { t % BLINK_EVERY_S };
    match BLINK.iter().position(|end| since < *end) {
        Some(1) => f.shut.as_ref(),
        Some(_) => f.half.as_ref(),
        None => None,
    }
    .or(f.open.as_ref())
}

/// A heart around `c`, `r` large.
fn heart(c: (f32, f32), r: f32) -> MarkKind {
    let point = |i: usize| {
        let a = i as f32 / HEART_POINTS as f32 * TAU;
        let y = 13.0 * a.cos() - 5.0 * (2.0 * a).cos() - 2.0 * (3.0 * a).cos() - (4.0 * a).cos();
        (c.0 + a.sin().powi(3) * r, c.1 - y / 16.0 * r)
    };
    MarkKind::Poly { pts: (0..HEART_POINTS).map(point).collect() }
}

/// The pet at `now`, from its drawings (an empty box until they are made).
/// Everything is live: its own plane, redrawn per frame.
pub fn pet(w: &PetWidget, drawn: Option<&Drawn>, now: &DateTime<Local>, mood: Mood, k: f32, m: &mut dyn Measure) -> Composition {
    let s = within(w.size, ranges::PET_SIZE_PX, ranges::PET_SIZE_DEFAULT_PX) * k;
    let area = (BOX.0 * s, BOX.1 * s);
    let mut marks = vec![Mark::new(MarkKind::Rect { x: 0.0, y: 0.0, w: area.0, h: area.1, radius: 0.0, width: 0.0 }, InkRole::Fg).dim(0.0)];
    if let Some(d) = drawn {
        let t = (now.timestamp_millis() % 10_000_000) as f32 / MS_PER_S + mood.ahead;
        place(w, d, t, mood, s, m, &mut marks);
    }
    for mark in &mut marks {
        mark.live = true;
        mark.casts = false;
    }
    let mut c = Composition::of(marks);
    c.hits.push(Hit { rect: (0.0, 0.0, area.0, area.1), action: Action::Next });
    c
}

fn place(w: &PetWidget, d: &Drawn, t: f32, mood: Mood, s: f32, m: &mut dyn Measure, marks: &mut Vec<Mark>) {
    let p = &*d.sprites;
    let sleeps = p.pose == Pose::Asleep;
    let still = p.pose == Pose::Still;
    let unit = s / sprites::UNITS;
    let r = unit / p.scale;
    let pat = mood.poked.map(|ms| ms as f32 / POKE_MS as f32);
    let sways = mood.music && !sleeps && pat.is_none();
    let wave = |hz: f32| (t * hz * TAU).sin();
    let hop = match pat {
        Some(f) if !sleeps => HOP * s * (f * 4.0 * PI).sin().abs() * (1.0 - f),
        _ => 0.0,
    };
    let feet = (FEET.0 * s, FEET.1 * s - if sleeps { LIES * s } else { 0.0 });
    let (every, deep) = if sleeps { (BREATH_S.1, BREATH.1) } else { (BREATH_S.0, BREATH.0) };
    let breath = if still { 0.0 } else { deep * (0.5 + 0.5 * wave(1.0 / every)) };

    let [x, y, rx, ry] = p.shadow_at.map(|v| v * unit);
    let (sx, sy) = (2.0 * rx / p.shadow.width() as f32, 2.0 * ry / p.shadow.height() as f32);
    marks.push(Mark::new(MarkKind::Sprite { pic: d.picture(&p.shadow, 1), to: [sx, 0.0, 0.0, sy, feet.0 + x - rx, feet.1 - y - ry] }, InkRole::Fg).dim(1.0 - hop / s * 6.0));

    let stand = (feet.0, feet.1 - hop);
    // A part standing on the ground, stretched up by a breath.
    let up = |l: &Layer, part: u64, grow: f32| {
        let to = [r, 0.0, 0.0, r * (1.0 + grow), stand.0 + l.at.0 * r, stand.1 + l.at.1 * r * (1.0 + grow)];
        Mark::new(MarkKind::Sprite { pic: d.picture(&l.pixmap, part), to }, InkRole::Fg)
    };
    if !p.tails.is_empty() {
        let hz = match (pat.is_some(), w.animal) {
            (false, _) => SWING_HZ,
            (true, PetAnimal::Dog) => WAG_HZ,
            (true, _) => HAPPY_HZ,
        };
        let i = if still { p.tails.len() / 2 } else { ((0.5 + 0.5 * wave(hz)) * (SWINGS - 1) as f32).round() as usize };
        let i = i.min(p.tails.len() - 1);
        marks.push(up(&p.tails[i], 100 + i as u64, 0.0));
    }
    marks.push(up(&p.body, 2, breath));

    let (i, turning) = if p.faces.len() == TURNS && pat.is_none() { turn(t) } else { (AHEAD.min(p.faces.len() - 1), false) };
    let f = &p.faces[i];
    let lean = match pat {
        Some(f) if !sleeps => NUZZLE * (f * 3.0 * PI).sin() * (1.0 - f * 0.5),
        _ if sways => LEAN * wave(BEAT_HZ),
        _ => 0.0,
    };
    let nod = if sways { NOD * s * wave(BEAT_HZ * 2.0).abs() } else { 0.0 };
    let neck = (stand.0 + p.neck.0 * unit, stand.1 + p.neck.1 * unit * (1.0 + breath) + nod);
    let (sin, cos) = lean.sin_cos();
    let mut on_neck = |l: &Layer, part: u64| {
        let (x, y) = (l.at.0 * r - p.neck.0 * unit, l.at.1 * r - p.neck.1 * unit);
        let to = [r * cos, r * sin, -r * sin, r * cos, neck.0 + x * cos - y * sin, neck.1 + x * sin + y * cos];
        marks.push(Mark::new(MarkKind::Sprite { pic: d.picture(&l.pixmap, part), to }, InkRole::Fg));
    };
    let part = 1000 + i as u64 * 10;
    on_neck(&f.head, part);
    if let Some(e) = eyes(f, if still { BLINK[2] } else { t }, (sleeps, pat.is_some(), turning)) {
        let which = [&f.open, &f.half, &f.shut, &f.glad].iter().position(|l| l.as_ref().is_some_and(|l| std::ptr::eq(l, e))).unwrap_or(0);
        on_neck(e, part + 1 + which as u64);
    }
    if still {
        return;
    }
    // Hearts, a snore or a note rising from its head.
    let top = (neck.0 + unit * 0.05, neck.1 - unit * if sleeps { 0.30 } else { 0.42 });
    let rise = |phase: f32| ((t + phase) % RISE_S) / RISE_S;
    let fade = |f: f32| (f * 6.0).min(1.0) * (1.0 - f);
    let mut say = |text: &str, size: f32, at: (f32, f32), ink: InkRole, alpha: f32| {
        let st = style(w.look.font, size, face::BOLD);
        let (tw, th) = m.measure(text, &st);
        marks.push(Mark::new(MarkKind::Text { text: text.to_string(), style: st, x: at.0, y: at.1 - th, w: tw, h: th }, ink).dim(alpha));
    };
    if let Some(pat) = pat {
        for i in 0..3u8 {
            let f = rise(f32::from(i) * 0.66);
            let c = (top.0 + unit * ((f32::from(i) - 1.0) * 0.26 + 0.03 * (f * TAU).sin()), top.1 + unit * (0.10 - 0.16 * f));
            marks.push(Mark::new(heart(c, unit * (0.040 + 0.012 * f32::from(i % 2))), InkRole::Accent).dim(fade(f) * (1.0 - pat).min(0.25) * 4.0));
        }
        let name = w.name.trim();
        if !name.is_empty() {
            let st = style(w.look.font, s * 0.12, face::SEMIBOLD);
            let (nw, nh) = m.measure(name, &st);
            marks.push(Mark::new(MarkKind::Text { text: name.to_string(), style: st, x: ((BOX.0 * s - nw) / 2.0).max(0.0), y: BOX.1 * s - nh, w: nw, h: nh }, InkRole::Fg));
        }
    } else if sleeps {
        for i in 0..3u8 {
            let f = rise(f32::from(i) * 0.66);
            say("z", s * (0.09 + 0.05 * f), (top.0 + unit * (0.10 + 0.16 * f), top.1 - unit * 0.30 * f), InkRole::Fg, fade(f));
        }
    } else if sways {
        let f = rise(0.0);
        say("♪", s * 0.14, (top.0 - unit * (0.42 + 0.06 * f), top.1 + unit * (0.20 - 0.20 * f)), InkRole::Accent, fade(f));
    }
}
