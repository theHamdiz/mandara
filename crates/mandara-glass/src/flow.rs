//! How the mark of a choice flows from one option to the next: its front
//! hurries ahead as a drop, the rest follows and is drawn in. In between it
//! is off the surface and clear.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use mandara_core::{FrameClock, SpringConfig, SpringValue};

/// The front, what follows, and the size.
const LEAD: SpringConfig = SpringConfig::new(420.0, 33.0, 1.0);
const TRAIL: SpringConfig = SpringConfig::new(210.0, 27.0, 1.0);
const SIZE: SpringConfig = SpringConfig::new(360.0, 34.0, 1.0);
/// Lifting off and settling down.
const LIFT: SpringConfig = SpringConfig::new(520.0, 40.0, 1.0);
/// Still on the way while further than this from its option.
const NEAR_PX: f32 = 2.0;
/// How much lifted glass swells, as a share of its shorter side.
const SWELL: f32 = 0.12;
/// How much the following drop gives up while the front is a length ahead.
const DRAWN_IN: f32 = 0.45;
/// Drops closer than this are one.
const ONE_PX: f32 = 0.5;

/// Glass as drawn in one frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Shape {
    pub body: Bounds<Pixels>,
    /// What follows it, while it is on its way.
    pub drop: Option<Bounds<Pixels>>,
    /// 0 on the surface, 1 off it.
    pub lift: f32,
}

/// A mark on its way.
pub struct Flow {
    lead: SpringValue<Point<Pixels>>,
    trail: SpringValue<Point<Pixels>>,
    size: SpringValue<Size<Pixels>>,
    lift: SpringValue<f32>,
    clock: FrameClock,
    chosen: usize,
}

impl Flow {
    /// At rest on option `chosen`.
    pub fn new(chosen: usize, at: Bounds<Pixels>) -> Self {
        Self {
            lead: SpringValue::new(at.center(), LEAD),
            trail: SpringValue::new(at.center(), TRAIL),
            size: SpringValue::new(at.size, SIZE),
            lift: SpringValue::new(0.0, LIFT),
            clock: FrameClock::new(),
            chosen,
        }
    }

    /// Heads for option `chosen`, which is `at`. The same option somewhere
    /// else (the page was resized) takes the mark along.
    pub fn go(&mut self, chosen: usize, at: Bounds<Pixels>) {
        let centre = at.center();
        if chosen == self.chosen {
            let by = centre - self.lead.target();
            if by != Point::default() {
                for spring in [&mut self.lead, &mut self.trail] {
                    let (value, velocity) = (spring.value() + by, spring.velocity());
                    spring.snap_to(value);
                    spring.add_velocity(velocity);
                    spring.set_target(centre);
                }
            }
            if at.size != self.size.target() && !self.size.is_animating() {
                self.size.snap_to(at.size);
            }
        } else if !self.lead.is_animating() {
            // Resting until now: the time since the last frame isn't motion.
            self.clock = FrameClock::new();
        }
        self.chosen = chosen;
        self.lead.set_target(centre);
        self.trail.set_target(centre);
        self.size.set_target(at.size);
    }

    /// Moves on to this frame; `true` while there is another.
    pub fn step(&mut self, now: std::time::Instant) -> bool {
        let dt = self.clock.tick(now);
        let (lead, trail, sized) = (self.lead.step(dt), self.trail.step(dt), self.size.step(dt));
        let far = |spring: &SpringValue<Point<Pixels>>| away(spring.value(), spring.target()) > NEAR_PX;
        self.lift.set_target(if far(&self.lead) || far(&self.trail) { 1.0 } else { 0.0 });
        self.lift.step(dt) | lead | trail | sized
    }

    /// What to draw now.
    pub fn shape(&self) -> Shape {
        let lift = self.lift.value().clamp(0.0, 1.0);
        let (lead, trail, full) = (self.lead.value(), self.trail.value(), self.size.value());
        let side = f32::from(full.width.min(full.height));
        let swell = px(side * SWELL * lift);
        let body = around(lead, size(full.width + swell, full.height + swell));
        let apart = away(lead, trail);
        let drop = (apart > ONE_PX).then(|| {
            // The longer side matters little to how far it looks.
            let share = 1.0 - DRAWN_IN * (apart / f32::from(full.width.max(full.height)).max(1.0)).min(1.0);
            around(trail, size(body.size.width * share, body.size.height * share))
        });
        Shape { body, drop, lift }
    }
}

fn away(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    f32::from(a.x - b.x).hypot(f32::from(a.y - b.y))
}

fn around(centre: Point<Pixels>, size: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::new(point(centre.x - size.width / 2.0, centre.y - size.height / 2.0), size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn at(x: f32, w: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(4.0)), size(px(w), px(24.0)))
    }

    #[test]
    fn it_rests_flows_as_two_drops_and_rests_again() {
        let mut flow = Flow::new(0, at(0.0, 60.0));
        assert_eq!(flow.shape(), Shape { body: at(0.0, 60.0), drop: None, lift: 0.0 });
        let mut now = Instant::now();
        assert!(!flow.step(now), "nothing to do at rest");
        flow.go(2, at(200.0, 80.0));
        let (mut lifted, mut parted, mut frames) = (0.0f32, false, 0);
        loop {
            now += Duration::from_micros(6944);
            let more = flow.step(now);
            let shape = flow.shape();
            lifted = lifted.max(shape.lift);
            parted |= shape.drop.is_some_and(|d| d.size.width < shape.body.size.width && d.center().x < shape.body.center().x);
            frames += 1;
            assert!(frames < 200, "settles within a second or so");
            if !more {
                break;
            }
        }
        assert!(lifted > 0.9 && parted, "{lifted}");
        let rest = flow.shape();
        assert!(rest.lift == 0.0 || rest.lift < 0.01);
        assert!(away(rest.body.center(), at(200.0, 80.0).center()) < 0.5);
    }

    #[test]
    fn the_same_option_elsewhere_takes_it_along_at_once() {
        let mut flow = Flow::new(1, at(50.0, 60.0));
        flow.go(1, at(90.0, 64.0));
        assert_eq!(flow.shape(), Shape { body: at(90.0, 64.0), drop: None, lift: 0.0 });
        // On its way it keeps going.
        flow.go(0, at(0.0, 64.0));
        flow.step(Instant::now());
        let before = flow.shape().body.center().x;
        flow.go(0, at(30.0, 64.0));
        assert!((f32::from(flow.shape().body.center().x - before) - 30.0).abs() < 0.01);
        assert!(flow.lead.is_animating());
    }
}
