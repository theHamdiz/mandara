//! How a card comes and goes: as the wallpaper's own widgets do
//! ([`crate::backdrop`]), it rises into sight, and sinks out of it before its
//! surface closes. One that makes room for a bar by a few pixels slides there.
//! At rest it costs nothing: no frame is asked for.

use std::time::{Duration, Instant};

use mandara_core::{FrameClock, SpringConfig, SpringValue};

/// How far below its place it rises from, and sinks to, logical px (never
/// more than the surface has room for around the card).
const RISE_PX: f32 = 14.0;
const SINK_PX: f32 = 10.0;
const COMES: SpringConfig = SpringConfig::new(190.0, 27.0, 1.0);
const GOES: SpringConfig = SpringConfig::new(520.0, 45.0, 1.0);
/// It waits until what stays is on its way.
const WAIT_S: f32 = 0.14;
/// Its surface closes once it is out of sight, or after this long if the
/// compositor asks for no frames of it.
const GONE_AFTER: Duration = Duration::from_millis(1500);
/// A way shorter than this, px, is the same place seen from another bar: as
/// far as a card can be seen beside its place, its surface being no larger.
/// One that is further behind by now crosses over.
const NEARBY_PX: f32 = super::SHADOW_PAD_PX;
/// Progress closer to its end than this can't be seen.
const REST: f32 = 0.004;

/// Where a card is seen.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Pose {
    /// How far beside its place, logical px.
    pub by: (f32, f32),
    /// How visible, 0 – 1.
    pub shown: f32,
}

impl Pose {
    pub const REST: Self = Self { by: (0.0, 0.0), shown: 1.0 };

    /// Out of sight, this far below its place. `strip`: it spans the screen's
    /// edge and only fades.
    fn hidden(below: f32, strip: bool) -> Self {
        Self { by: (0.0, if strip { 0.0 } else { below }), shown: 0.0 }
    }

    fn mix(self, to: Self, k: f32) -> Self {
        let at = |a: f32, b: f32| a + (b - a) * k;
        Self { by: (at(self.by.0, to.by.0), at(self.by.1, to.by.1)), shown: at(self.shown, to.shown) }
    }
}

/// A card's pose, and how much of each part changes in a second.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Seen {
    pub pose: Pose,
    speed: Pose,
}

impl Seen {
    pub const REST: Self = Self { pose: Pose::REST, speed: Pose { by: (0.0, 0.0), shown: 0.0 } };
}

/// Where a card comes from.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum From {
    /// It wasn't there.
    Nowhere,
    /// It was this far beside its place, and seen like this there.
    Beside((f32, f32), Seen),
    /// It is there at once.
    Here,
}

impl From {
    /// For a card at `now` of which a surface at `before` closes.
    pub fn surface(before: Option<((i32, i32, i32, i32), Seen)>, now: (i32, i32, i32, i32), still: bool) -> Self {
        match before {
            _ if still => Self::Here,
            None => Self::Nowhere,
            Some((was, seen)) => {
                let (dx, dy) = ((was.0 - now.0) as f32, (was.1 - now.1) as f32);
                if (was.2, was.3) != (now.2, now.3) {
                    Self::Here
                } else if (dx + seen.pose.by.0).abs() <= NEARBY_PX && (dy + seen.pose.by.1).abs() <= NEARBY_PX {
                    Self::Beside((dx, dy), seen)
                } else {
                    Self::Nowhere
                }
            }
        }
    }
}

/// A card on its way.
pub(super) struct Passage {
    from: Pose,
    to: Pose,
    /// 0 – 1, of the way.
    done: SpringValue<f32>,
    wait: f32,
    clock: FrameClock,
}

impl Passage {
    pub fn new(from: From, strip: bool) -> Option<Self> {
        match from {
            From::Here => None,
            From::Nowhere => Some(Self { wait: WAIT_S, ..Self::on(Seen { pose: Pose::hidden(RISE_PX, strip), ..Seen::REST }, Pose::REST, COMES) }),
            From::Beside(by, was) => {
                let pose = Pose { by: (was.pose.by.0 + by.0, was.pose.by.1 + by.1), ..was.pose };
                Some(Self::on(Seen { pose, ..was }, Pose::REST, COMES))
            }
        }
    }

    /// From where it is `seen`, as fast as it goes there, to `to`.
    fn on(seen: Seen, to: Pose, feel: SpringConfig) -> Self {
        let from = seen.pose;
        let mut done = SpringValue::new(0.0, feel).with_rest_epsilon(REST);
        done.set_exit_target(1.0);
        // (What of its speed is along the new way. Fading counts as a rise.)
        let parts = |p: Pose| [p.by.0, p.by.1, p.shown * RISE_PX];
        let (a, b, v) = (parts(from), parts(to), parts(seen.speed));
        let way = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let far: f32 = way.iter().map(|d| d * d).sum();
        if far > REST {
            done.add_velocity([way.iter().zip(v).map(|(d, v)| d * v).sum::<f32>() / far, 0.0, 0.0, 0.0]);
        }
        Self { from, to, done, wait: 0.0, clock: FrameClock::new() }
    }

    /// Out of sight, from wherever `now` is: and how long that takes at most.
    pub fn away(now: Option<&Self>, strip: bool) -> (Self, Duration) {
        let seen = now.map_or(Seen::REST, Self::seen);
        let slowed = 1.0 / mandara_core::spring::time_scale().clamp(0.1, 10.0);
        (Self::on(seen, Pose::hidden(SINK_PX, strip), GOES), GONE_AFTER.mul_f32(slowed))
    }

    /// Moves it on to `now`. `true` while it is under way.
    pub fn step(&mut self, now: Instant) -> bool {
        let dt = self.clock.tick(now);
        if self.wait > 0.0 && !mandara_core::spring::motion_profile().reduce {
            self.wait -= dt * mandara_core::spring::time_scale();
            return true;
        }
        self.done.step(dt)
    }

    pub fn leaving(&self) -> bool {
        self.to.shown == 0.0
    }

    pub fn pose(&self) -> Pose {
        self.from.mix(self.to, self.done.value().clamp(0.0, 1.0))
    }

    pub fn seen(&self) -> Seen {
        let v = self.done.velocity()[0];
        let speed = |a: f32, b: f32| (b - a) * v;
        let (a, b) = (self.from, self.to);
        Seen { pose: self.pose(), speed: Pose { by: (speed(a.by.0, b.by.0), speed(a.by.1, b.by.1)), shown: speed(a.shown, b.shown) } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_slides_for_a_bar_and_crosses_over_to_another_corner() {
        let at = |x, y| Some(((x, y, 300, 300), Seen::REST));
        let now = (100, 40, 300, 300);
        assert_eq!(From::surface(None, now, false), From::Nowhere);
        assert_eq!(From::surface(at(100, 30), now, false), From::Beside((0.0, -10.0), Seen::REST));
        assert_eq!(From::surface(at(900, 40), now, false), From::Nowhere);
        // Still on its way from the last time: both ways together.
        let behind = |by| Some(((100, 30, 300, 300), Seen { pose: Pose { by: (0.0, by), shown: 1.0 }, ..Seen::REST }));
        assert_eq!(From::surface(behind(-8.0), now, false), From::Nowhere, "-18 px is off its surface");
        assert!(matches!(From::surface(behind(-3.0), now, false), From::Beside(..)));
        assert!(matches!(From::surface(behind(14.0), now, false), From::Beside(..)));
        // Its size is being set, or it is being dragged.
        assert_eq!(From::surface(Some(((100, 30, 320, 300), Seen::REST)), now, false), From::Here);
        assert_eq!(From::surface(at(900, 40), now, true), From::Here);
        assert!(Passage::new(From::Here, false).is_none());
    }

    #[test]
    fn what_comes_rises_into_sight_and_goes_from_where_it_got_to() {
        let mut it = Passage::new(From::Nowhere, false).unwrap();
        it.wait = 0.0;
        assert_eq!(it.pose(), Pose { by: (0.0, RISE_PX), shown: 0.0 });
        let mut now = Instant::now();
        let mut shown = 0.0;
        for _ in 0..8 {
            now += Duration::from_millis(7);
            it.step(now);
            assert!(it.pose().shown >= shown);
            shown = it.pose().shown;
        }
        assert!(shown > 0.05 && shown < 1.0, "{shown}");
        // Another bar moves its place: it is where it was, and goes on.
        let moved = Passage::new(From::Beside((0.0, -10.0), it.seen()), false).unwrap();
        assert!((moved.pose().by.1 - (it.pose().by.1 - 10.0)).abs() < 1e-3);
        assert!((moved.pose().shown - shown).abs() < 1e-3);
        assert!(moved.seen().speed.shown > 0.0);
        let (mut out, _) = Passage::away(Some(&it), false);
        assert_eq!(out.pose(), it.pose());
        now += Duration::from_millis(7);
        out.step(now);
        let frames = (0..200).take_while(|_| {
            now += Duration::from_millis(7);
            out.step(now)
        });
        assert!(frames.count() < 60);
        assert_eq!(out.pose().shown, 0.0);
        assert!(out.leaving() && !it.leaving());
        assert_eq!(Passage::new(From::Nowhere, true).unwrap().pose().by, (0.0, 0.0), "a strip only fades");
    }
}
