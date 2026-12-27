//! Memory counted as the kernel shares it out (PSS): a page several
//! processes map counts for each of them by its part. Added up over a
//! process and everything it started, so nothing hides in a helper.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Time between two readings: a peak shorter than this can be missed.
const EVERY: Duration = Duration::from_millis(4);

/// The children of `pid`, from every one of its threads.
fn children(pid: i32) -> Vec<i32> {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten();
    tasks.filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok()).flat_map(|c| c.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<i32>>()).collect()
}

/// PSS and swapped-out PSS in a `smaps_rollup`, in KiB.
fn share(rollup: &str) -> Option<u64> {
    let field = |key: &str| rollup.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok());
    Some(field("Pss:")? + field("SwapPss:").unwrap_or(0))
}

/// KiB `pid` and everything below it hold now. A process that ends while
/// it is read counts nothing.
pub fn family_kib(pid: i32) -> u64 {
    let own = std::fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("smaps_rollup")).ok().and_then(|r| share(&r)).unwrap_or(0);
    own + children(pid).into_iter().map(family_kib).sum::<u64>()
}

/// Follows a family from its start.
pub struct Peak {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<u64>>,
}

impl Peak {
    pub fn of(pid: i32) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut peak = 0;
            while !stopped.load(Ordering::Relaxed) {
                peak = peak.max(family_kib(pid));
                std::thread::sleep(EVERY);
            }
            peak
        });
        Self { stop, thread: Some(thread) }
    }

    /// The most the family held so far, in KiB.
    pub fn finish(mut self) -> u64 {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().and_then(|t| t.join().ok()).unwrap_or(0)
    }
}

impl Drop for Peak {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapped_pages_count_too() {
        let rollup = "55d0-7ffd ---p 00000000 00:00 0 [rollup]\nRss:  41200 kB\nPss:  30000 kB\nPss_Dirty:  9000 kB\nPss_Anon:  8000 kB\nSwap:  900 kB\nSwapPss:  500 kB\n";
        assert_eq!(share(rollup), Some(30_500));
        assert_eq!(share("Rss: 3 kB\n"), None);
    }

    #[test]
    fn helpers_are_counted_with_their_parent() {
        let mut helper = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let me = std::process::id() as i32;
        assert!(children(me).contains(&(helper.id() as i32)));
        let peak = Peak::of(me);
        std::thread::sleep(EVERY * 10);
        assert!(peak.finish() > 0);
        helper.kill().unwrap();
        helper.wait().unwrap();
        assert_eq!(family_kib(i32::MAX), 0, "a process that isn't there");
    }
}
