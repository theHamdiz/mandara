//! A pet drawn once into the pictures its movements are put together from:
//! the body, a tail in a few swings, and a head in a few turns with eyes
//! that open, blink and smile.

use std::sync::Arc;

use mandara_config::desktop_widgets::PetAnimal;
use tiny_skia::Pixmap;

use super::animals::{self, Coat, Paint};
use super::fur::{self, Canvas, Eye, Model, Part, Rot, Stroke, V};

/// Turns of the head, and which one looks at you.
pub const TURNS: usize = 8;
pub const AHEAD: usize = 2;
/// Swings of the tail; the middle one is at rest.
pub const SWINGS: usize = 9;
/// A turn's step and the resting turn, radians.
const TURN_STEP: f32 = 0.13;
const TURN_AHEAD: f32 = -0.20;
/// How a sitting and a sleeping pet are turned: yaw and pitch.
const SITS: (f32, f32) = (-0.62, 0.16);
const SLEEPS: (f32, f32) = (0.10, 0.30);
/// Widget sizes per unit of the model.
pub const UNITS: f32 = 1.28;
/// Drawn this many times larger, then halved.
const FINE: f32 = 2.0;
/// Largest size drawn, px; a bigger pet is stretched from it.
pub const MAX_PX: u32 = 640;
/// The shadow under a pet: soft, so it needs few pixels.
const SHADOW_PX: u32 = 64;
const SHADOW_ALPHA: f32 = 0.42;

/// What to draw a pet for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pose {
    /// Sitting, with every turn of its head and swing of its tail.
    Awake,
    Asleep,
    /// Sitting still, looking at you: a preview.
    Still,
}

/// A picture placed `at` px right of and below the pet's feet.
#[derive(Clone)]
pub struct Layer {
    pub pixmap: Arc<Pixmap>,
    pub at: (f32, f32),
}

/// One turn of the head and the eyes that go on it.
pub struct Face {
    pub head: Layer,
    pub open: Option<Layer>,
    pub half: Option<Layer>,
    pub shut: Option<Layer>,
    pub glad: Option<Layer>,
}

pub struct Sprites {
    pub pose: Pose,
    /// Picture px per unit of the model.
    pub scale: f32,
    pub shadow: Arc<Pixmap>,
    /// The shadow's middle and radii, units from the feet (y down).
    pub shadow_at: [f32; 4],
    pub tails: Vec<Layer>,
    pub body: Layer,
    pub faces: Vec<Face>,
    /// Where the head turns, units from the feet (y down).
    pub neck: (f32, f32),
}

impl std::fmt::Debug for Sprites {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sprites({:?}, {})", self.pose, self.scale)
    }
}

/// The part of the model a canvas shows, units: left, right, below, above.
type Room = (f32, f32, f32, f32);
const TAIL_ROOM: Room = (0.85, 1.20, 0.24, 1.10);
const BODY_ROOM: Room = (0.80, 1.00, 0.18, 1.25);
const SLEEP_ROOM: Room = (0.95, 1.05, 0.28, 0.75);
const HEAD_ROOM: Room = (0.58, 0.58, 0.42, 0.78);

fn canvas(room: Room, scale: f32) -> Canvas {
    let even = |x: f32| (x / 2.0).ceil() as usize * 2;
    let (l, up) = (even(room.0 * scale), even(room.3 * scale));
    Canvas::new(l + even(room.1 * scale), up + even(room.2 * scale), scale, (l as f32, up as f32))
}

/// What `cv` shows, placed from the feet; `home` is where its origin is,
/// px from the feet.
fn cut(cv: &Canvas, home: (f32, f32)) -> Option<Layer> {
    let (pixmap, (x, y)) = fur::finish(cv)?;
    let at = (home.0 + x as f32 - cv.org.0 / FINE, home.1 + y as f32 - cv.org.1 / FINE);
    Some(Layer { pixmap: Arc::new(pixmap), at })
}

/// How far a blinking eye is open half way.
const HALF_OPEN: f32 = 0.62;

fn furred(parts: Vec<Part>, coat: &Paint, rot: Rot, room: Room, scale: f32, seed: u32) -> Option<Layer> {
    let m = Model { parts, ears: Vec::new(), nose: None, strokes: Vec::new(), coat: &**coat, whorl: None, rot, at: V::default(), ground: true };
    let mut cv = canvas(room, scale);
    fur::draw(&m, &mut cv, seed);
    cut(&cv, (0.0, 0.0))
}

/// A closed eye's lashes, or a smiling one's.
fn lashes(e: &Eye, coat: &Coat, glad: bool) -> [Stroke; 2] {
    let z = e.r * 0.80;
    let (edge, middle) = if glad { (-e.r * 0.35, e.r * 0.95) } else { (0.004, -e.r * 0.95) };
    [-1.0f32, 1.0].map(|side| {
        let c = V(e.c.0 * side, e.c.1, e.c.2);
        let pts = [c + V(-e.r * 0.92, edge, z * 0.55), c + V(0.0, middle, z * 1.5), c + V(e.r * 0.92, edge, z * 0.55)];
        Stroke { pts, width: 0.015, color: coat.dark * 0.12 + V(0.006, 0.004, 0.003), alpha: 0.92, taper: 0.0 }
    })
}

/// Draws `animal` in `coat` for a widget `px` large. `None` only when it
/// can't be drawn at all.
pub fn make(animal: PetAnimal, coat: u32, px: u32, pose: Pose) -> Option<Sprites> {
    let coats = animals::coats(animal);
    let ct = coats[(coat.max(1) as usize - 1).min(coats.len() - 1)];
    let small = px.clamp(16, MAX_PX) as f32 / UNITS;
    let scale = small * FINE;
    let asleep = pose == Pose::Asleep;
    let (yaw, pitch) = if asleep { SLEEPS } else { SITS };
    let turned = Rot::new(yaw, pitch, 0.0);
    let (tails, body) = if asleep {
        let (parts, paint) = animals::curled(animal, ct);
        (Vec::new(), furred(parts, &paint, turned, SLEEP_ROOM, scale, 2)?)
    } else {
        let swings = if pose == Pose::Still { 1 } else { SWINGS };
        let tails = (0..swings).filter_map(|i| {
            let sway = if swings == 1 { 0.0 } else { i as f32 / (swings - 1) as f32 * 2.0 - 1.0 };
            let (parts, paint) = animals::tail(animal, ct, sway);
            furred(parts, &paint, turned, TAIL_ROOM, scale, 1)
        });
        let tails = tails.collect();
        let (parts, paint) = animals::body(animal, ct);
        (tails, furred(parts, &paint, turned, BODY_ROOM, scale, 2)?)
    };
    let head = animals::head(animal, ct, asleep);
    let at = turned.go(if asleep { animals::pillow(animal) } else { head.at });
    let home = (at.0 * small, -at.1 * small);
    let turns = match pose {
        Pose::Awake => 0..TURNS,
        Pose::Asleep | Pose::Still => AHEAD..AHEAD + 1,
    };
    let mut on_top = canvas(HEAD_ROOM, scale);
    let faces: Vec<Face> = turns
        .filter_map(|i| {
            let rot = if asleep { Rot::new(-0.42, 0.34, -0.30) } else { Rot::new(TURN_AHEAD + TURN_STEP * (i as f32 - AHEAD as f32), 0.10, 0.04) };
            let m = Model { parts: head.parts.clone(), ears: head.ears.clone(), nose: Some(head.nose), strokes: head.strokes.clone(), coat: &*head.coat, whorl: Some(head.whorl), rot, at: V(0.0, 0.0, at.2), ground: false };
            let mut cv = canvas(HEAD_ROOM, scale);
            let depth = fur::draw(&m, &mut cv, 3);
            let mut with = |paint: &dyn Fn(&mut Canvas)| {
                on_top.px.fill([0.0; 4]);
                paint(&mut on_top);
                cut(&on_top, home)
            };
            // Lids meeting level: a slanted half-shut eye looks angry.
            let eyes = |open: f32| {
                let e = Eye { open: head.eye.open * open, tilt: head.eye.tilt * open.powi(3), ..head.eye };
                [e, e.mirrored()]
            };
            let shut = |glad: bool| lashes(&head.eye, &ct, glad);
            Some(Face {
                head: cut(&cv, home)?,
                open: if asleep { None } else { with(&|c| eyes(1.0).iter().for_each(|e| fur::eye(&m, c, e, &depth))) },
                half: if pose == Pose::Awake { with(&|c| eyes(HALF_OPEN).iter().for_each(|e| fur::eye(&m, c, e, &depth))) } else { None },
                shut: if pose == Pose::Still { None } else { with(&|c| shut(false).iter().for_each(|s| fur::stroke(&m, c, s))) },
                glad: if pose == Pose::Still { None } else { with(&|c| shut(true).iter().for_each(|s| fur::stroke(&m, c, s))) },
            })
        })
        .collect();
    (!faces.is_empty()).then(|| Sprites {
        pose,
        scale: small,
        shadow: Arc::new(shadow()),
        shadow_at: if asleep { [0.05, 0.03, 0.66, 0.13] } else { [0.10, 0.035, 0.52, 0.115] },
        tails,
        body,
        faces,
        neck: (at.0, 0.12 - at.1),
    })
}

fn shadow() -> Pixmap {
    let mut pm = Pixmap::new(SHADOW_PX, SHADOW_PX).expect("a small picture");
    let half = SHADOW_PX as f32 / 2.0;
    for (i, px) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i as u32 % SHADOW_PX) as f32 + 0.5 - half, (i as u32 / SHADOW_PX) as f32 + 0.5 - half);
        px[3] = (fur::smooth(1.0, 0.25, x.hypot(y) / half) * SHADOW_ALPHA * 255.0) as u8;
    }
    pm
}
