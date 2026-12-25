//! A play clock that only runs while someone can see the game: time banked
//! from earlier runs plus the current run.

use std::time::Instant;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayClock {
    banked_ms: u64,
    since: Option<Instant>,
    /// The run ends by itself then, whenever someone looks again.
    until: Option<Instant>,
}

impl PlayClock {
    pub fn starting_at(ms: u64) -> Self {
        Self { banked_ms: ms, ..Self::default() }
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn elapsed_ms(&self, now: Instant) -> u64 {
        let now = self.until.map_or(now, |until| until.min(now));
        self.banked_ms + self.since.map_or(0, |s| now.saturating_duration_since(s).as_millis() as u64)
    }

    /// When the current run ends by itself, if it does.
    pub fn ends(&self) -> Option<Instant> {
        self.until.filter(|_| self.running())
    }

    /// Runs from now on, or keeps running, `until` then (`None`: until it is
    /// paused).
    pub fn run(&mut self, until: Option<Instant>, now: Instant) {
        // The time since a run that ended unnoticed is no playing time.
        if self.until.is_some_and(|t| t <= now) {
            self.pause(now);
        }
        self.since.get_or_insert(now);
        self.until = until;
    }

    pub fn pause(&mut self, now: Instant) {
        *self = Self::starting_at(self.elapsed_ms(now));
    }
}

/// `m:ss`, or `h:mm:ss` past an hour (tabular digits keep it steady).
pub fn format_ms(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_clock_banks_time_only_while_running() {
        let t0 = Instant::now();
        let mut c = PlayClock::starting_at(1_000);
        assert_eq!(c.elapsed_ms(t0 + Duration::from_secs(9)), 1_000);
        c.run(None, t0);
        c.run(None, t0 + Duration::from_secs(1));
        assert_eq!(c.elapsed_ms(t0 + Duration::from_secs(2)), 3_000);
        c.pause(t0 + Duration::from_secs(2));
        assert_eq!(c.elapsed_ms(t0 + Duration::from_secs(60)), 3_000);
        c.run(None, t0 + Duration::from_secs(60));
        assert!(c.running());
        assert_eq!(c.elapsed_ms(t0 + Duration::from_secs(61)), 4_000);
    }

    #[test]
    fn a_run_ends_by_itself_whenever_someone_looks_again() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let mut c = PlayClock::default();
        c.run(Some(at(90)), t0);
        c.run(Some(at(100)), at(10));
        assert_eq!((c.elapsed_ms(at(50)), c.elapsed_ms(at(3_600)), c.ends()), (50_000, 100_000, Some(at(100))));
        c.run(Some(at(3_690)), at(3_600));
        assert_eq!(c.elapsed_ms(at(3_601)), 101_000, "the hour between doesn't count");
        c.pause(at(9_000));
        assert_eq!((c.elapsed_ms(at(9_999)), c.ends()), (190_000, None));
    }

    #[test]
    fn times_read_like_a_stopwatch() {
        assert_eq!(format_ms(0), "0:00");
        assert_eq!(format_ms(65_400), "1:05");
        assert_eq!(format_ms(3_725_000), "1:02:05");
    }
}
