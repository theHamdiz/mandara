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
/// Its surface closes when this is over, whether or not frames were drawn.
const GONE_AFTER: Duration = Duration::from_millis(280);
/// A way shorter than this, px, is the same place seen from another bar.
const NEARBY_PX: f32 = super::SHADOW_PAD_PX;
/// Progress closer to its end than this can't be seen.
const REST: f32 = 0.004;

#[derive(Copy, Clone, Debug, PartialEq)]
enum Way {
    Comes,
    Goes,
    /// From this far beside its place.
    Shifts(f32, f32),
}

/// Where a card comes from.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum From {
    /// It wasn't there.
    Nowhere,
    /// It was this far beside its place.
    Beside(f32, f32),
    /// It is there at once.
    Here,
}

impl From {
    /// For a card at `now` of which a surface at `before` closes.
    pub fn surface(before: Option<(i32, i32, i32, i32)>, now: (i32, i32, i32, i32), still: bool) -> Self {
        match before {
            _ if still => Self::Here,
            None => Self::Nowhere,
            Some(was) => {
                let (dx, dy) = ((was.0 - now.0) as f32, (was.1 - now.1) as f32);
                if (was.2, was.3) != (now.2, now.3) {
                    Self::Here
                } else if dx.abs() <= NEARBY_PX && dy.abs() <= NEARBY_PX {
                    Self::Beside(dx, dy)
                } else {
                    Self::Nowhere
                }
            }
        }
    }
}

/// A card on its way.
pub(super) struct Passage {
    way: Way,
    /// 0 – 1, of the way.
    done: SpringValue<f32>,
    wait: f32,
    clock: FrameClock,
}

impl Passage {
    pub fn new(from: From) -> Option<Self> {
        let (way, wait) = match from {
            From::Here => return None,
            From::Nowhere => (Way::Comes, WAIT_S),
            From::Beside(x, y) => (Way::Shifts(x, y), 0.0),
        };
        Some(Self::on(way, wait))
    }

    fn on(way: Way, wait: f32) -> Self {
        let mut done = SpringValue::new(0.0, if way == Way::Goes { GOES } else { COMES }).with_rest_epsilon(REST);
        done.set_exit_target(1.0);
        Self { way, done, wait, clock: FrameClock::new() }
    }

    /// Out of sight, from wherever `now` is: and how long that takes.
    pub fn away(now: Option<&Self>) -> (Self, Duration) {
        let mut it = Self::on(Way::Goes, 0.0);
        if let Some(Self { way: Way::Comes, done, .. }) = now {
            it.done = SpringValue::new(1.0 - done.value().clamp(0.0, 1.0), GOES).with_rest_epsilon(REST);
            it.done.set_exit_target(1.0);
        }
        let slowed = 1.0 / mandara_core::spring::time_scale().clamp(0.1, 10.0);
        (it, GONE_AFTER.mul_f32(slowed))
    }

    /// Moves it on to `now`. `true` while it is under way.
    pub fn step(&mut self, now: Instant) -> bool {
        let dt = self.clock.tick(now);
        if self.wait > 0.0 && !mandara_core::spring::motion_profile().reduce {
            self.wait -= dt * mandara_core::spring::time_scale();
            return true;
        }
        // (One that is gone stays out of sight until its surface closes.)
        self.done.step(dt) || self.way == Way::Goes
    }

    pub fn leaving(&self) -> bool {
        self.way == Way::Goes
    }

    /// How far it is beside its place, and how visible. `strip`: it spans the
    /// screen's edge and only fades.
    pub fn pose(&self, strip: bool) -> ((f32, f32), f32) {
        let k = self.done.value().clamp(0.0, 1.0);
        let rise = if strip { 0.0 } else { 1.0 };
        match self.way {
            Way::Comes => ((0.0, RISE_PX * (1.0 - k) * rise), k),
            Way::Goes => ((0.0, SINK_PX * k * rise), 1.0 - k),
            Way::Shifts(x, y) => ((x * (1.0 - k), y * (1.0 - k)), 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_slides_for_a_bar_and_crosses_over_to_another_corner() {
        let at = |x, y| Some((x, y, 300, 300));
        let now = (100, 40, 300, 300);
        assert_eq!(From::surface(None, now, false), From::Nowhere);
        assert_eq!(From::surface(at(100, 30), now, false), From::Beside(0.0, -10.0));
        assert_eq!(From::surface(at(900, 40), now, false), From::Nowhere);
        // Its size is being set, or it is being dragged.
        assert_eq!(From::surface(Some((100, 30, 320, 300)), now, false), From::Here);
        assert_eq!(From::surface(at(900, 40), now, true), From::Here);
        assert!(Passage::new(From::Here).is_none());
    }

    #[test]
    fn what_comes_rises_into_sight_and_goes_from_where_it_got_to() {
        let mut it = Passage::new(From::Nowhere).unwrap();
        it.wait = 0.0;
        assert_eq!(it.pose(false), ((0.0, RISE_PX), 0.0));
        let mut now = Instant::now();
        let mut seen = 0.0;
        for _ in 0..8 {
            now += Duration::from_millis(7);
            it.step(now);
            let shown = it.pose(false).1;
            assert!(shown >= seen);
            seen = shown;
        }
        assert!(seen > 0.05 && seen < 1.0, "{seen}");
        let (mut out, _) = Passage::away(Some(&it));
        assert!((out.pose(false).1 - seen).abs() < 1e-3);
        let frames = (0..200).take_while(|_| {
            now += Duration::from_millis(7);
            out.step(now);
            out.pose(false).1 > 0.01
        });
        assert!(frames.count() < 40);
        assert_eq!(out.pose(true).0, (0.0, 0.0), "a strip only fades");
    }
}
