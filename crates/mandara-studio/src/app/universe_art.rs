//! GPUI Universe's picture cache: which project pictures are decoded,
//! downloading, waiting or failed, kept apart from GPUI so its rules are
//! tested on their own.
//!
//! - Only pictures on screen are asked for, and at most [`MAX_FETCHES`]
//!   download at a time; a request that scrolled away before its turn is
//!   dropped and asked for again when it comes back (a dropped retry keeps
//!   its failed tries, so scrolling never resets [`MAX_ATTEMPTS`]).
//! - Decoded pictures stay within [`ART_BUDGET_BYTES`] by dropping the ones
//!   drawn longest ago (never one on screen), so scrolling through the
//!   whole catalog keeps showing pictures instead of running out.
//! - A download that fails is tried again later, up to [`MAX_ATTEMPTS`]
//!   times; a picture that downloads but can't be decoded is given up on,
//!   so the card falls back to its next picture (the icon) for good.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Decoded pictures kept while the page is open.
pub(super) const ART_BUDGET_BYTES: usize = 16 * 1024 * 1024;
/// Pictures downloading and decoding at once: enough to fill a screen of
/// cards quickly without crowding Studio's background threads, which other
/// pages share.
pub(super) const MAX_FETCHES: usize = 4;
/// Downloads tried per picture before it is given up on.
pub(super) const MAX_ATTEMPTS: u8 = 3;
/// Wait after a failed download before the next try (doubled each time).
pub(super) const RETRY_AFTER: Duration = Duration::from_secs(20);
/// A queued request older than this many frames scrolled away unseen.
pub(super) const STALE_FRAMES: u64 = 2;

/// What a card can draw for a picture now.
#[derive(Debug, PartialEq)]
pub(super) enum Shown<T> {
    Ready(T),
    /// Not loaded yet (or waiting for its next try): draw the placeholder
    /// and ask for it.
    Pending,
    /// Given up on: try the card's next picture.
    Gone,
}

/// One picture download for the caller to run.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Job {
    pub key: String,
    pub url: String,
    pub w: u32,
    pub h: u32,
}

/// How a finished job went.
pub(super) enum Outcome<T> {
    /// Decoded, and its size in bytes.
    Decoded(T, usize),
    /// The download failed (network, server): worth another try.
    Unreachable,
    /// Downloaded but not a picture this build can decode.
    Undecodable,
}

enum State<T> {
    /// Waiting for its turn; `retry` is when the failed try it repeats
    /// became due, so dropping it can put that failure back.
    Queued { retry: Option<Instant> },
    Loading,
    Ready(T, usize),
    Failed { retry_at: Option<Instant>, attempts: u8 },
}

struct Slot<T> {
    state: State<T>,
    /// The frame it was last on screen in.
    seen: u64,
    attempts: u8,
}

pub(super) struct ArtCache<T> {
    slots: HashMap<String, Slot<T>>,
    queue: VecDeque<Job>,
    bytes: usize,
    budget: usize,
    frame: u64,
    running: usize,
    /// Bumped by [`ArtCache::clear`] so late results of an earlier visit
    /// are dropped.
    pub visit: u64,
}

impl<T: Clone> Default for ArtCache<T> {
    fn default() -> Self {
        Self::with_budget(ART_BUDGET_BYTES)
    }
}

impl<T: Clone> ArtCache<T> {
    pub fn with_budget(budget: usize) -> Self {
        Self { slots: HashMap::new(), queue: VecDeque::new(), bytes: 0, budget, frame: 0, running: 0, visit: 0 }
    }

    /// Starts a frame: pictures drawn in it are stamped with its number.
    pub fn next_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
    }

    /// What the card can draw for `key` now.
    pub fn shown(&self, key: &str, now: Instant) -> Shown<T> {
        match self.slots.get(key).map(|s| &s.state) {
            Some(State::Ready(image, _)) => Shown::Ready(image.clone()),
            Some(State::Failed { retry_at: None, .. }) => Shown::Gone,
            Some(State::Failed { retry_at: Some(at), .. }) if *at > now => Shown::Gone,
            _ => Shown::Pending,
        }
    }

    /// A picture is on screen: stamp it, and queue it when it isn't
    /// loaded, loading or waiting for its next try. Returns whether it was
    /// queued.
    pub fn want(&mut self, job: Job, now: Instant) -> bool {
        let frame = self.frame;
        let slot = self.slots.entry(job.key.clone()).or_insert(Slot { state: State::Queued { retry: None }, seen: frame, attempts: 0 });
        slot.seen = frame;
        let queue = match &slot.state {
            State::Queued { .. } => !self.queue.iter().any(|j| j.key == job.key),
            State::Loading | State::Ready(..) => false,
            State::Failed { retry_at: None, .. } => false,
            State::Failed { retry_at: Some(at), attempts } => {
                if *at > now {
                    false
                } else {
                    slot.attempts = *attempts;
                    slot.state = State::Queued { retry: Some(*at) };
                    true
                }
            }
        };
        if queue {
            if !matches!(slot.state, State::Queued { .. }) {
                slot.state = State::Queued { retry: None };
            }
            self.queue.push_back(job);
        }
        queue
    }

    /// The next download to start, if one may start now. Requests that
    /// scrolled away while they waited are dropped; a dropped retry goes
    /// back to its failed state, so its tries so far still count.
    pub fn next_job(&mut self) -> Option<Job> {
        if self.running >= MAX_FETCHES {
            return None;
        }
        while let Some(job) = self.queue.pop_front() {
            let Some(slot) = self.slots.get_mut(&job.key) else { continue };
            let State::Queued { retry } = slot.state else { continue };
            if slot.seen.saturating_add(STALE_FRAMES) < self.frame {
                match retry {
                    Some(at) => slot.state = State::Failed { retry_at: Some(at), attempts: slot.attempts },
                    None => {
                        self.slots.remove(&job.key);
                    }
                }
                continue;
            }
            slot.state = State::Loading;
            self.running += 1;
            return Some(job);
        }
        None
    }

    /// Records a finished download; returns the decoded pictures to free
    /// (the result itself when it no longer fits, or older ones it pushed
    /// out). `visit` is the [`ArtCache::visit`] the job started in.
    pub fn finish(&mut self, key: &str, visit: u64, outcome: Outcome<T>, now: Instant) -> Vec<T> {
        self.running = self.running.saturating_sub(1);
        if visit != self.visit {
            return match outcome {
                Outcome::Decoded(image, _) => vec![image],
                _ => Vec::new(),
            };
        }
        let Some(slot) = self.slots.get_mut(key) else {
            return match outcome {
                Outcome::Decoded(image, _) => vec![image],
                _ => Vec::new(),
            };
        };
        match outcome {
            Outcome::Decoded(image, bytes) => {
                slot.state = State::Ready(image, bytes);
                self.bytes = self.bytes.saturating_add(bytes);
                self.evict()
            }
            Outcome::Unreachable => {
                let attempts = slot.attempts.saturating_add(1);
                let retry_at = (attempts < MAX_ATTEMPTS).then(|| now + RETRY_AFTER * (1u32 << (attempts - 1)));
                slot.state = State::Failed { retry_at, attempts };
                Vec::new()
            }
            Outcome::Undecodable => {
                slot.state = State::Failed { retry_at: None, attempts: MAX_ATTEMPTS };
                Vec::new()
            }
        }
    }

    /// When `key`, which failed in `visit`, may be tried again (`None` when
    /// it isn't waiting for a retry, or belongs to an earlier visit).
    pub fn retry_at(&self, key: &str, visit: u64) -> Option<Instant> {
        if visit != self.visit {
            return None;
        }
        match self.slots.get(key).map(|s| &s.state) {
            Some(State::Failed { retry_at, .. }) => *retry_at,
            _ => None,
        }
    }

    /// Drops the pictures drawn longest ago until the decoded ones fit the
    /// budget again. Pictures on screen in the current frame stay, even
    /// past the budget: the screen never loses a picture it shows.
    fn evict(&mut self) -> Vec<T> {
        let mut freed = Vec::new();
        while self.bytes > self.budget {
            let oldest = self
                .slots
                .iter()
                .filter(|(_, s)| matches!(s.state, State::Ready(..)) && s.seen < self.frame)
                .min_by_key(|(_, s)| s.seen)
                .map(|(k, _)| k.clone());
            let Some(key) = oldest else { break };
            if let Some(Slot { state: State::Ready(image, bytes), .. }) = self.slots.remove(&key) {
                self.bytes = self.bytes.saturating_sub(bytes);
                freed.push(image);
            }
        }
        freed
    }

    /// Forgets everything (the page was left) and returns the decoded
    /// pictures to free. Downloads still running finish into nothing.
    pub fn clear(&mut self) -> Vec<T> {
        self.visit = self.visit.wrapping_add(1);
        // The storage goes too: a long scroll grew both well past what the
        // next visit's first screen needs.
        self.queue = VecDeque::new();
        self.bytes = 0;
        std::mem::take(&mut self.slots)
            .into_values()
            .filter_map(|slot| match slot.state {
                State::Ready(image, _) => Some(image),
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(key: &str) -> Job {
        Job { key: key.into(), url: format!("https://example.com/{key}.png"), w: 10, h: 10 }
    }

    fn start(cache: &mut ArtCache<u32>, key: &str, now: Instant) -> Job {
        assert!(cache.want(job(key), now));
        cache.next_job().expect("a job")
    }

    #[test]
    fn decoded_pictures_past_the_budget_push_out_the_oldest_off_screen() {
        let now = Instant::now();
        let mut cache = ArtCache::with_budget(100);
        for (i, key) in ["a", "b", "c"].iter().enumerate() {
            cache.next_frame();
            let j = start(&mut cache, key, now);
            let freed = cache.finish(&j.key, 0, Outcome::Decoded(i as u32, 40), now);
            assert_eq!(freed, if i == 2 { vec![0] } else { Vec::new() });
        }
        // "a" was drawn longest ago, so it made room for "c".
        assert_eq!(cache.shown("a", now), Shown::Pending);
        assert_eq!(cache.shown("b", now), Shown::Ready(1));
        assert_eq!(cache.shown("c", now), Shown::Ready(2));
        assert_eq!(cache.bytes(), 80);
    }

    #[test]
    fn pictures_on_screen_are_never_pushed_out() {
        let now = Instant::now();
        let mut cache = ArtCache::with_budget(50);
        cache.next_frame();
        let a = start(&mut cache, "a", now);
        let b = start(&mut cache, "b", now);
        assert!(cache.finish(&a.key, 0, Outcome::Decoded(1, 40), now).is_empty());
        assert!(cache.finish(&b.key, 0, Outcome::Decoded(2, 40), now).is_empty());
        assert_eq!(cache.shown("a", now), Shown::Ready(1));
        assert_eq!(cache.shown("b", now), Shown::Ready(2));
    }

    #[test]
    fn at_most_a_few_download_at_once() {
        let now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        for i in 0..MAX_FETCHES + 2 {
            cache.want(job(&i.to_string()), now);
        }
        let started: Vec<_> = std::iter::from_fn(|| cache.next_job()).collect();
        assert_eq!(started.len(), MAX_FETCHES);
        cache.finish(&started[0].key, 0, Outcome::Decoded(0, 1), now);
        assert!(cache.next_job().is_some());
    }

    #[test]
    fn requests_that_scrolled_away_are_dropped_then_asked_again() {
        let now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        assert!(cache.want(job("away"), now));
        for _ in 0..=STALE_FRAMES {
            cache.next_frame();
        }
        assert!(cache.next_job().is_none());
        assert!(cache.want(job("away"), now), "asked for again once back on screen");
        assert_eq!(cache.next_job().map(|j| j.key), Some("away".into()));
    }

    #[test]
    fn failed_downloads_are_retried_then_given_up_on() {
        let mut now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        for attempt in 1..=MAX_ATTEMPTS {
            let j = start(&mut cache, "flaky", now);
            cache.finish(&j.key, 0, Outcome::Unreachable, now);
            assert_eq!(cache.shown("flaky", now), Shown::Gone, "try {attempt}");
            assert!(!cache.want(job("flaky"), now), "not again right away");
            now += RETRY_AFTER * (1u32 << (attempt - 1));
        }
        assert_eq!(cache.shown("flaky", now), Shown::Gone);
        assert!(!cache.want(job("flaky"), now), "given up after {MAX_ATTEMPTS} tries");
    }

    #[test]
    fn a_retry_that_scrolled_away_keeps_its_failed_tries() {
        let mut now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        for attempt in 1..MAX_ATTEMPTS {
            let j = start(&mut cache, "flaky", now);
            cache.finish(&j.key, 0, Outcome::Unreachable, now);
            now += RETRY_AFTER * (1u32 << (attempt - 1));
        }
        // The retry is queued, then scrolls away before its turn.
        assert!(cache.want(job("flaky"), now));
        for _ in 0..=STALE_FRAMES {
            cache.next_frame();
        }
        assert!(cache.next_job().is_none(), "the stale retry is dropped");
        assert_eq!(cache.shown("flaky", now), Shown::Pending, "still due once back");
        // Back on screen: this is the last try, not the first.
        let j = start(&mut cache, "flaky", now);
        cache.finish(&j.key, 0, Outcome::Unreachable, now);
        assert_eq!(cache.shown("flaky", now + RETRY_AFTER * 8), Shown::Gone);
        assert!(!cache.want(job("flaky"), now + RETRY_AFTER * 8), "given up after {MAX_ATTEMPTS} tries");
    }

    #[test]
    fn a_failed_download_names_when_to_wake_for_its_retry() {
        let now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        let j = start(&mut cache, "flaky", now);
        let visit = cache.visit;
        cache.finish(&j.key, visit, Outcome::Unreachable, now);
        assert_eq!(cache.retry_at("flaky", visit), Some(now + RETRY_AFTER));
        assert_eq!(cache.shown("flaky", now + RETRY_AFTER), Shown::Pending, "asked for again at the wake");
        // A released visit has no retry to wake for.
        cache.clear();
        assert_eq!(cache.retry_at("flaky", visit), None);
        // Undecodable pictures never wake the page.
        let j = start(&mut cache, "avif", now);
        cache.finish(&j.key, cache.visit, Outcome::Undecodable, now);
        assert_eq!(cache.retry_at("avif", cache.visit), None);
    }

    #[test]
    fn undecodable_pictures_are_given_up_on_at_once() {
        let now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        let j = start(&mut cache, "avif", now);
        cache.finish(&j.key, 0, Outcome::Undecodable, now);
        assert_eq!(cache.shown("avif", now + RETRY_AFTER * 8), Shown::Gone);
        assert!(!cache.want(job("avif"), now + RETRY_AFTER * 8));
    }

    #[test]
    fn results_of_an_earlier_visit_are_freed() {
        let now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        let j = start(&mut cache, "late", now);
        let visit = cache.visit;
        assert!(cache.clear().is_empty());
        assert_eq!(cache.finish(&j.key, visit, Outcome::Decoded(7, 10), now), vec![7]);
        assert_eq!(cache.shown("late", now), Shown::Pending);
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn leaving_hands_back_the_pictures_and_the_storage() {
        let now = Instant::now();
        let mut cache: ArtCache<u32> = ArtCache::default();
        for n in 0..40 {
            let key = format!("p{n}");
            cache.want(job(&key), now);
        }
        let j = cache.next_job().expect("a download starts");
        assert_eq!(cache.finish(&j.key, cache.visit, Outcome::Decoded(1, 10), now), Vec::<u32>::new());
        assert!(cache.slots.capacity() >= 40 && cache.queue.capacity() >= 39);
        assert_eq!(cache.clear(), vec![1], "the decoded picture comes back to be dropped");
        assert_eq!(cache.slots.capacity(), 0, "no slot storage stays behind");
        assert_eq!(cache.queue.capacity(), 0, "no queue storage stays behind");
        assert_eq!(cache.bytes(), 0);
    }
}
