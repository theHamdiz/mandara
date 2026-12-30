//! Wake-only safety guard for automatic passwordless authentication.
//!
//! Locking at your desk must never immediately unlock again. [`WakeGuard`]
//! therefore starts **disarmed** when the screen locks, arms only after a
//! suspend or display-off event, and fires at most once per wake even when
//! multiple outputs wake together or suspend-resume and display-on signals
//! arrive back-to-back.

use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Minimum gap between two automatic wake scans unless a fresh suspend
/// occurred in between. Suppresses duplicate scans when DRM/KMS modesetting
/// briefly toggles display power off and on during resume.
pub(super) const WAKE_COOLDOWN: Duration = Duration::from_secs(3);

/// Power/display transition fed into [`WakeGuard`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum WakeEvent {
    /// System is entering suspend/hibernate (`PrepareForSleep(true)` or
    /// already `PreparingForSleep`).
    Suspend,
    /// System resumed from suspend/hibernate (`PrepareForSleep(false)`).
    Resume,
    /// Displays turned off (all reporting outputs powered off or unplugged).
    DisplayOff,
    /// At least one display turned back on after displays were off.
    DisplayOn,
}

/// Deduplicating, arm-on-sleep/display-off gate for `OnWake` auto-scans.
#[derive(Debug, Default)]
pub(super) struct WakeGuard {
    /// Starts `false` so locking while sitting at the machine never triggers
    /// an automatic scan.
    armed: bool,
    /// Set on [`WakeEvent::Suspend`] so a genuine back-to-back suspend cycle
    /// is never suppressed by the display-flicker [`WAKE_COOLDOWN`].
    suspended_since_trigger: bool,
    last_trigger: Option<Instant>,
}

impl WakeGuard {
    pub(super) const fn new() -> Self {
        Self { armed: false, suspended_since_trigger: false, last_trigger: None }
    }

    /// Processes one wake-related event at `now` and returns `true` only when
    /// an automatic passwordless scan should start now.
    pub(super) fn on_event(&mut self, event: WakeEvent, now: Instant) -> bool {
        match event {
            WakeEvent::Suspend => {
                self.armed = true;
                self.suspended_since_trigger = true;
                false
            }
            WakeEvent::DisplayOff => {
                self.armed = true;
                false
            }
            WakeEvent::Resume | WakeEvent::DisplayOn => {
                if !self.armed {
                    return false;
                }
                // Disarm immediately so additional outputs powering on or the
                // paired Resume/DisplayOn signal never trigger a second scan.
                self.armed = false;
                if !self.suspended_since_trigger
                    && self.last_trigger.is_some_and(|prev| now.saturating_duration_since(prev) < WAKE_COOLDOWN)
                {
                    return false;
                }
                self.last_trigger = Some(now);
                self.suspended_since_trigger = false;
                true
            }
        }
    }
}

/// Non-blocking `eventfd` used by the background sleep observer to wake the
/// lock screen's Wayland `poll` immediately when `PrepareForSleep` arrives.
pub(super) struct WakeFd(OwnedFd);

impl WakeFd {
    pub(super) fn new() -> Option<Arc<Self>> {
        use rustix::event::{EventfdFlags, eventfd};
        eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).ok().map(|fd| Arc::new(Self(fd)))
    }

    pub(super) fn wake(&self) {
        let _ = rustix::io::write(&self.0, &1u64.to_ne_bytes());
    }

    pub(super) fn drain(&self) {
        let mut buf = [0u8; 8];
        let _ = rustix::io::read(&self.0, &mut buf);
    }

    pub(super) fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_disarmed_and_ignores_wake_without_prior_sleep_or_display_off() {
        let t0 = Instant::now();
        let mut guard = WakeGuard::new();
        assert!(!guard.on_event(WakeEvent::DisplayOn, t0));
        assert!(!guard.on_event(WakeEvent::Resume, t0 + Duration::from_secs(1)));
    }

    #[test]
    fn suspend_resume_and_display_on_together_fire_exactly_once() {
        let t0 = Instant::now();
        let mut guard = WakeGuard::new();
        assert!(!guard.on_event(WakeEvent::Suspend, t0));
        assert!(!guard.on_event(WakeEvent::DisplayOff, t0 + Duration::from_millis(50)));
        assert!(guard.on_event(WakeEvent::Resume, t0 + Duration::from_secs(10)));
        // Paired display-on signals from multiple monitors must not re-fire.
        assert!(!guard.on_event(WakeEvent::DisplayOn, t0 + Duration::from_secs(10) + Duration::from_millis(40)));
        assert!(!guard.on_event(WakeEvent::DisplayOn, t0 + Duration::from_secs(10) + Duration::from_millis(90)));
    }

    #[test]
    fn display_on_before_resume_still_fires_once() {
        let t0 = Instant::now();
        let mut guard = WakeGuard::new();
        assert!(!guard.on_event(WakeEvent::Suspend, t0));
        assert!(guard.on_event(WakeEvent::DisplayOn, t0 + Duration::from_secs(10)));
        assert!(!guard.on_event(WakeEvent::Resume, t0 + Duration::from_secs(10) + Duration::from_millis(120)));
    }

    #[test]
    fn modeset_flicker_within_cooldown_is_suppressed_but_later_wake_fires() {
        let t0 = Instant::now();
        let mut guard = WakeGuard::new();
        assert!(!guard.on_event(WakeEvent::DisplayOff, t0));
        let wake1 = t0 + Duration::from_secs(60);
        assert!(guard.on_event(WakeEvent::DisplayOn, wake1));

        // Brief DisplayOff -> DisplayOn flicker inside WAKE_COOLDOWN does not double-scan.
        assert!(!guard.on_event(WakeEvent::DisplayOff, wake1 + Duration::from_millis(200)));
        assert!(!guard.on_event(WakeEvent::DisplayOn, wake1 + Duration::from_millis(500)));

        // A genuine later display-off -> display-on after cooldown fires again.
        let off2 = wake1 + WAKE_COOLDOWN + Duration::from_secs(1);
        assert!(!guard.on_event(WakeEvent::DisplayOff, off2));
        assert!(guard.on_event(WakeEvent::DisplayOn, off2 + Duration::from_secs(10)));
    }

    #[test]
    fn fresh_suspend_is_not_blocked_by_display_cooldown() {
        let t0 = Instant::now();
        let mut guard = WakeGuard::new();
        assert!(!guard.on_event(WakeEvent::DisplayOff, t0));
        let wake1 = t0 + Duration::from_secs(5);
        assert!(guard.on_event(WakeEvent::DisplayOn, wake1));
        assert!(!guard.on_event(WakeEvent::Suspend, wake1 + Duration::from_millis(500)));
        assert!(guard.on_event(WakeEvent::Resume, wake1 + Duration::from_secs(1)));
    }

    #[test]
    fn wake_fd_signals_and_drains_without_blocking() {
        let wake = WakeFd::new().expect("eventfd");
        wake.wake();
        let fd = wake.as_fd();
        let mut fds = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
        let zero = rustix::event::Timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(rustix::event::poll(&mut fds, Some(&zero)).unwrap(), 1);
        wake.drain();
        assert_eq!(rustix::event::poll(&mut fds, Some(&zero)).unwrap(), 0);
    }
}
