//! Levels on a clock. A sound server hands over sound in blocks: every
//! 10 ms at best, every 43 ms behind effects or a Bluetooth headset. Read
//! as they come, the levels stand still between two blocks and then jump,
//! which looks like a dropped frame at any redraw rate. Here each analysed
//! step gets the time it is due, one [`STEP`] after the one before, and a
//! frame reads the level at its own moment, between two steps.

use std::time::{Duration, Instant};

use super::BANDS;

/// Sound between two steps.
pub(super) const STEP: Duration = Duration::from_millis(16);
/// Steps kept: [`MOST_AHEAD`] of them still to come, and the one before.
const KEPT: usize = 16;
/// The furthest a step may wait for its time, however sound comes in.
const MOST_AHEAD: Duration = Duration::from_millis(100);
/// Steps still waiting when new sound arrives. More than this means the
/// levels trail the sound, and they catch up a little with every step.
const SPARE: Duration = Duration::from_millis(32);
/// A step's length while catching up.
const CATCH_UP: Duration = Duration::from_millis(14);
/// Blocks closer together than this came in at once.
const TOGETHER: Duration = Duration::from_millis(4);

type Levels = [f32; BANDS];

/// The latest steps, oldest first, in a ring that never allocates.
pub(super) struct Timeline {
    steps: [(Option<Instant>, Levels); KEPT],
    /// Where the next step goes.
    head: usize,
    /// When sound last came in, and whether the levels trailed it then.
    came: Option<Instant>,
    trails: bool,
}

impl Timeline {
    pub(super) const fn new() -> Self {
        Self { steps: [(None, [0.0; BANDS]); KEPT], head: 0, came: None, trails: false }
    }

    /// Forgets everything: silence.
    pub(super) fn clear(&mut self) {
        *self = Self::new();
    }

    fn last(&self) -> (Option<Instant>, Levels) {
        self.steps[(self.head + KEPT - 1) % KEPT]
    }

    fn put(&mut self, due: Instant, levels: Levels) {
        self.steps[self.head] = (Some(due), levels);
        self.head = (self.head + 1) % KEPT;
    }

    /// Adds the next step of a sound that came in at `now`.
    pub(super) fn push(&mut self, levels: Levels, now: Instant) {
        let (last, held) = self.last();
        if self.came.is_none_or(|came| now.saturating_duration_since(came) > TOGETHER) {
            self.trails = last.is_some_and(|last| last.saturating_duration_since(now) > SPARE);
        }
        self.came = Some(now);
        let from = match last {
            Some(last) if last >= now => last,
            // The steps ran out: the level held until now moves on from here.
            _ => {
                self.put(now, held);
                now
            }
        };
        let step = if self.trails { CATCH_UP } else { STEP };
        if from + step > now + MOST_AHEAD {
            // No room ahead: the newest step takes the new levels, so a burst
            // never pushes out the step the levels move on from.
            let newest = (self.head + KEPT - 1) % KEPT;
            self.steps[newest].1 = levels;
        } else {
            self.put(from + step, levels);
        }
    }

    /// The levels at `now`.
    pub(super) fn at(&self, now: Instant) -> Levels {
        let mut before: Option<(Instant, &Levels)> = None;
        for i in 0..KEPT {
            let (due, levels) = &self.steps[(self.head + i) % KEPT];
            let Some(due) = *due else { continue };
            if due <= now {
                before = Some((due, levels));
                continue;
            }
            let Some((from, was)) = before else { return *levels };
            let t = (now - from).as_secs_f32() / (due - from).as_secs_f32();
            return std::array::from_fn(|b| was[b] + (levels[b] - was[b]) * t);
        }
        before.map_or([0.0; BANDS], |(_, levels)| *levels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(6_944);

    /// Plays a level rising evenly, one unit a second, that comes in as
    /// `block` of sound at a time, and returns what a 144 Hz screen shows
    /// once it has settled.
    fn shown(block: Duration, jitter: Duration, at_once: usize) -> Vec<f32> {
        let t0 = Instant::now();
        let (mut line, mut frames) = (Timeline::new(), Vec::new());
        let (mut sound, mut stepped, mut arrival) = (Duration::ZERO, Duration::ZERO, 1u32);
        for frame in 0..600u32 {
            let now = t0 + FRAME * frame;
            loop {
                let late = if arrival % 3 == 0 { jitter } else { Duration::ZERO };
                let due = t0 + block * arrival + late;
                if due > now {
                    break;
                }
                for part in 0..at_once as u32 {
                    sound += block / at_once as u32;
                    while stepped + STEP <= sound {
                        stepped += STEP;
                        line.push([stepped.as_secs_f32(); BANDS], due + Duration::from_micros(200) * part);
                    }
                }
                arrival += 1;
            }
            if frame > 150 {
                frames.push(line.at(now)[0]);
            }
        }
        frames
    }

    /// However large the blocks are and however they come in, every frame
    /// moves the level on by about its own share: none stands still, none
    /// jumps.
    #[test]
    fn every_frame_moves_the_level_evenly() {
        let ms = Duration::from_millis;
        for (block, jitter, at_once) in [(Duration::from_micros(10_667), ms(0), 1), (Duration::from_micros(21_333), ms(3), 1), (Duration::from_micros(42_667), ms(0), 1), (Duration::from_micros(42_667), ms(6), 4)] {
            let frames = shown(block, jitter, at_once);
            let steps: Vec<f32> = frames.windows(2).map(|w| w[1] - w[0]).collect();
            let even = FRAME.as_secs_f32();
            let (least, most) = steps.iter().fold((f32::MAX, 0.0f32), |(a, b), s| (a.min(*s), b.max(*s)));
            assert!(least > even * 0.5 && most < even * 1.6, "{block:?} blocks: a frame moves {least}..{most}, evenly is {even}");
        }
    }

    /// The levels stay close behind the sound, also after a burst.
    #[test]
    fn the_levels_never_trail_far_behind() {
        let frames = shown(Duration::from_micros(42_667), Duration::ZERO, 1);
        let end = FRAME.as_secs_f32() * 599.0;
        assert!(end - frames.last().unwrap() < 0.12, "{} s behind", end - frames.last().unwrap());
        // A second of sound at once, then blocks at their usual pace.
        let (t0, mut line) = (Instant::now(), Timeline::new());
        for _ in 0..60 {
            line.push([1.0; BANDS], t0);
        }
        assert!(line.last().0.unwrap() <= t0 + MOST_AHEAD);
        for i in 1..=60 {
            line.push([1.0; BANDS], t0 + STEP * i);
        }
        assert!(line.last().0.unwrap() - (t0 + STEP * 60) <= SPARE + STEP, "caught up");
    }

    /// However much sound comes in at once, the levels move on from where
    /// they are.
    #[test]
    fn a_burst_never_makes_the_levels_jump() {
        let t0 = Instant::now();
        let mut line = Timeline::new();
        for part in 0..10 {
            for _ in 0..6 {
                line.push([0.5; BANDS], t0 + Duration::from_micros(200) * part);
            }
        }
        assert_eq!(line.at(t0), [0.0; BANDS]);
        assert!((line.at(t0 + STEP / 2)[0] - 0.25).abs() < 0.01);
        assert_eq!(line.at(t0 + STEP), [0.5; BANDS]);
    }

    #[test]
    fn a_quiet_line_is_silent_and_a_starved_one_holds_then_moves_on() {
        let t0 = Instant::now();
        let mut line = Timeline::new();
        assert_eq!(line.at(t0), [0.0; BANDS]);
        line.push([1.0; BANDS], t0);
        assert_eq!(line.at(t0), [0.0; BANDS], "it rises from silence");
        assert!((line.at(t0 + STEP / 2)[0] - 0.5).abs() < 0.01);
        assert_eq!(line.at(t0 + STEP * 20), [1.0; BANDS], "held");
        let later = t0 + STEP * 20;
        line.push([0.0; BANDS], later);
        assert_eq!(line.at(later), [1.0; BANDS], "no jump");
        assert_eq!(line.at(later + STEP), [0.0; BANDS]);
        line.clear();
        assert_eq!(line.at(later), [0.0; BANDS]);
    }
}
