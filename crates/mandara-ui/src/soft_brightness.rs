//! Software brightness: dim with a screen overlay the part of the brightness
//! range hardware can't represent.
//!
//! One slider still owns brightness. Hardware never goes below the configured
//! floor, but the overlay takes over at three times that floor, so the
//! software part of the slider is wider than the hardware floor itself. Above
//! that software ceiling the backlight (or DDC/CI monitors) follows the slider;
//! below it hardware stays at the floor and the overlay supplies the rest. On
//! a machine with no backlight at all the overlay covers the whole range.
//!
//! The requested level lives here rather than in config: changing it is a
//! transient UI action, not a settings write.

use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU32, Ordering},
};

use gpui::App;
use serde_json::json;

/// Percent per whole.
const PERCENT: f32 = 100.0;
/// The overlay owns three times the hardware floor: with a 1% floor the
/// slider's software range is 0–3%, while the backlight still stops at 1%.
/// This is fixed so the single Studio toggle remains the only control.
const SOFTWARE_RANGE_MULTIPLIER: f32 = 3.0;
/// "No write of ours to expect."
const UNSET: u32 = u32::MAX;
static REQUEST: Mutex<Request> = Mutex::new(Request { id: 0, level: None, adopted: false, restored: false, before: None });

/// The brightness asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Request {
    /// Counts the requests, so a write that ends knows whether the one it
    /// was for still stands.
    id: u64,
    /// `None`: follow the hardware level until the slider is moved.
    level: Option<f32>,
    /// It is a screen's own level, taken over as it was
    /// ([`follow_screen`]): no overlay until the next request.
    adopted: bool,
    /// That level is back because the last request was turned away. An
    /// older one may still be on its way to the screen.
    restored: bool,
    /// The screen's level that this request goes on from, until the screen
    /// took it.
    before: Option<f32>,
}

fn request() -> MutexGuard<'static, Request> {
    REQUEST.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Request {
    fn ask(&mut self, level: f32) {
        let before = if self.adopted { self.level } else { self.before };
        *self = Self { id: self.id + 1, level: Some(level.clamp(0.0, 1.0)), adopted: false, restored: false, before };
    }

    /// No write under way changes this request any more.
    fn forget_writes(&mut self) {
        (self.restored, self.before) = (false, None);
    }

    /// The level the overlay dims to, if any: a screen nobody asked to change
    /// stays as it is, however dark it is itself.
    fn dims_to(&self) -> Option<f32> {
        self.level.filter(|_| !self.adopted)
    }

    /// The monitors took a write of `hardware` for the request `asked`, or
    /// turned it away. A screen taken over is at the last level it took when
    /// the `latest` one fails, unless another request needed no write.
    fn write_ended(&mut self, asked: u64, hardware: f32, ok: bool, latest: bool) {
        match (ok, self.before) {
            (true, Some(_)) => self.before = (!latest).then_some(hardware),
            (true, None) if self.restored => self.level = Some(hardware),
            (false, Some(level)) if latest && asked == self.id => {
                *self = Self { id: self.id, level: Some(level), adopted: true, restored: true, before: None };
            }
            _ => {}
        }
    }
}

/// Hardware level our own last write asked for, so its read-back is not
/// mistaken for the user moving brightness with a key.
static OWN_WRITE: AtomicU32 = AtomicU32::new(UNSET);
/// One backlight step is ~0.004; 0.02 tolerates rounding without hiding a
/// real change from the brightness keys.
const OWN_WRITE_TOLERANCE: f32 = 0.02;
/// Last computed overlay alpha, so the separate lock-screen process can read
/// it when it is spawned without needing an App.
static ALPHA: AtomicU32 = AtomicU32::new(0);

pub fn current_alpha() -> f32 {
    f32::from_bits(ALPHA.load(Ordering::Relaxed))
}

/// The hardware level for a request. It ramps continuously from the floor at
/// 0% to the ceiling at the software ceiling, then follows the request, so
/// hardware never jumps when the overlay ends. A machine with no hardware
/// passes floor == ceiling == 1 and only the overlay changes.
pub fn hardware_for(requested: f32, floor: f32, ceiling: f32) -> f32 {
    if requested >= ceiling {
        requested.max(floor)
    } else {
        floor + (ceiling - floor) * (requested / ceiling).clamp(0.0, 1.0)
    }
}

/// Invert [`hardware_for`]: the request that would have written `hardware`.
/// An external tool reports the backlight level, not the slider request; at
/// the floor that maps to 0% so the overlay matches the actual panel.
fn request_for_hardware(hardware: f32, floor: f32, ceiling: f32) -> f32 {
    let hardware = hardware.clamp(0.0, 1.0);
    if ceiling <= floor {
        return hardware;
    }
    if hardware <= floor {
        return 0.0;
    }
    if hardware >= ceiling {
        return hardware;
    }
    ceiling * (hardware - floor) / (ceiling - floor)
}

/// The alpha for a request, its hardware floor and the software ceiling.
/// Kept pure and shared with the slider's percentage chip.
pub fn alpha_for(requested: f32, floor: f32, ceiling: f32) -> f32 {
    if ceiling <= 0.0 || requested >= ceiling {
        return 0.0;
    }
    let base = hardware_for(requested, floor, ceiling);
    if base <= 0.0 {
        0.0
    } else {
        (1.0 - requested / base).clamp(0.0, 1.0)
    }
}

/// Where the overlay stops being needed: three times the hardware floor, or
/// the whole track when there is no hardware to drive.
fn ceiling_for(floor: f32, has_hardware: bool) -> f32 {
    if has_hardware { (floor * SOFTWARE_RANGE_MULTIPLIER).clamp(0.0, 1.0) } else { 1.0 }
}

pub fn set_requested(level: f32) {
    request().ask(level);
}

/// The request a write starting now is for ([`write_ended`]).
pub fn asked() -> u64 {
    request().id
}

/// A write of `hardware` to the external monitors for the request `asked`
/// ended. `latest`: no newer write was asked for since.
pub fn write_ended(asked: u64, hardware: f32, ok: bool, latest: bool) {
    request().write_ended(asked, hardware, ok, latest);
}

/// Remembers the hardware level a slider write just asked for. The watcher
/// reports that value back; it must not replace the stored request.
pub fn note_own_write(level: f32) {
    OWN_WRITE.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// Whether `level` is the read-back of our own write. The pending expectation
/// is consumed by the first report whatever its value: a mismatch is a genuine
/// external change and must not leave behind an echo that could suppress a
/// later real change to the same level. A step-sized match absorbs
/// `actual_brightness` rounding; the watcher itself drops duplicate reports of
/// an unchanged level.
fn is_own_write(level: f32) -> bool {
    let bits = OWN_WRITE.load(Ordering::Relaxed);
    if bits == UNSET {
        return false;
    }
    OWN_WRITE.store(UNSET, Ordering::Relaxed);
    (f32::from_bits(bits) - level).abs() <= OWN_WRITE_TOLERANCE
}

fn stored() -> Option<f32> {
    request().level
}

pub fn enabled(cx: &App) -> bool {
    crate::state::config(cx).read(cx).get().displays.soft_brightness.enabled
}

fn floor(cx: &App) -> f32 {
    crate::plugins::displays::min_level(cx)
}

/// The floor the overlay maths uses: the configured hardware floor when there
/// is hardware to drive, or 1 when the overlay owns the whole range.
fn floor_for(floor: f32, has_hardware: bool) -> f32 {
    if has_hardware { floor } else { 1.0 }
}

pub fn effective_floor(cx: &App) -> f32 {
    floor_for(floor(cx), has_hardware(cx))
}

fn hardware_level(cx: &App) -> Option<f32> {
    mandara_services::backlight::primary()
        .map(|b| b.level())
        .or_else(|| crate::plugins::displays::ddc_level(cx))
}

fn has_hardware(cx: &App) -> bool {
    mandara_services::backlight::primary().is_some() || crate::plugins::displays::ddc_capable(cx)
}

/// The slider level where the overlay is no longer needed. Hardware still
/// bottoms out at [`floor`] below it.
pub fn software_ceiling(cx: &App) -> f32 {
    ceiling_for(floor(cx), has_hardware(cx))
}

/// The continuous hardware level the OSD should write for a request.
pub fn hardware_for_request(requested: f32, cx: &App) -> f32 {
    let floor = effective_floor(cx);
    hardware_for(requested, floor, ceiling_for(floor, has_hardware(cx)))
}

/// The level the single slider should show. When software dimming is on this
/// is the *requested* level, even where hardware can't reach it; otherwise
/// `None` and the caller falls back to the real hardware level.
pub fn level(cx: &App) -> Option<f32> {
    if enabled(cx) {
        Some(stored().or_else(|| hardware_level(cx)).unwrap_or(1.0))
    } else {
        None
    }
}

/// Overlay opacity needed for the current request.
pub fn alpha(cx: &App) -> f32 {
    let dims_to = request().dims_to();
    let value = match dims_to.filter(|_| enabled(cx)) {
        Some(requested) => {
            let floor = effective_floor(cx);
            alpha_for(requested, floor, ceiling_for(floor, has_hardware(cx)))
        }
        None => 0.0,
    };
    ALPHA.store(value.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    value
}

/// Whether the current dimming is (at least partly) software-based.
pub fn software(cx: &App) -> bool {
    alpha(cx) > 0.0
}

/// The share of the single brightness slider that the overlay owns when
/// software dimming is on: three times the hardware floor, or the whole track
/// on a machine with no backlight. `None` when there is no software range.
fn zone_for(enabled: bool, floor: f32, has_hardware: bool) -> Option<f32> {
    if !enabled {
        return None;
    }
    let zone = ceiling_for(floor, has_hardware);
    (zone > 0.0).then_some(zone)
}

/// The software part of the slider, for the quick-settings range marker.
pub fn software_zone(cx: &App) -> Option<f32> {
    zone_for(enabled(cx), floor(cx), has_hardware(cx))
}

/// An external brightness tool moved the hardware: follow it anywhere in the
/// slider's range, including inside the software zone. The report is the
/// backlight level, so it is inverted through [`request_for_hardware`] before
/// storage — storing it raw would make [`alpha_for`] dim further than the
/// panel actually is. Our own writes are still recognised by [`is_own_write`],
/// so their read-backs do not overwrite the request.
pub fn external_change(level: f32, cx: &App) {
    if is_own_write(level) {
        return;
    }
    if enabled(cx) {
        let floor = effective_floor(cx);
        set_requested(request_for_hardware(level, floor, ceiling_for(floor, has_hardware(cx))));
    }
}

/// Brightness is now about another screen, which is at `level`: a request
/// made for the one before gives way to it. The screen stays as it is, with
/// no overlay, and the next step up or down goes on from `level`. A request
/// that already comes out at `level` stays, and with none at all the slider
/// follows the screen anyway. Returns whether it changed.
pub fn follow_screen(level: f32, cx: &App) -> bool {
    let Request { level: Some(asked), adopted, .. } = *request() else { return false };
    let hardware = if adopted { asked } else { hardware_for_request(asked, cx) };
    let follows = is_another_level(hardware, level);
    if follows {
        let mut request = request();
        *request = Request { id: request.id, level: Some(level), adopted: true, restored: false, before: None };
    }
    follows
}

/// The laptop's own screen, at `level`, is the one to change from now on
/// ([`follow_screen`]). Writes still on their way to the monitors say
/// nothing about it, however they end.
pub fn take_over(level: f32, cx: &App) {
    if !follow_screen(level, cx) {
        request().forget_writes();
    }
}

/// Whether a screen at `level` is not at `hardware`, which was asked for.
fn is_another_level(hardware: f32, level: f32) -> bool {
    (hardware - level).abs() > OWN_WRITE_TOLERANCE
}

/// Reply for `brightness status`.
pub fn status(cx: &App) -> serde_json::Value {
    let requested = stored().or_else(|| hardware_level(cx)).unwrap_or(1.0);
    json!({
        "enabled": enabled(cx),
        "requested": requested,
        "floor_percent": (floor(cx) * PERCENT).round() as u32,
        "software_ceiling_percent": (software_ceiling(cx) * PERCENT).round() as u32,
        "hardware_level": hardware_level(cx),
        "software_dimming": software(cx),
        "overlay_alpha": alpha(cx),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_only_below_the_software_ceiling() {
        assert_eq!(alpha_for(0.7, 0.2, 0.6), 0.0);
        assert_eq!(alpha_for(0.6, 0.2, 0.6), 0.0);
        assert!((alpha_for(0.3, 0.2, 0.6) - 0.25).abs() < 0.001);
        assert!((alpha_for(0.0, 0.2, 0.6) - 1.0).abs() < 0.001);
    }

    #[test]
    fn the_effective_floor_is_one_without_hardware() {
        assert!((floor_for(0.01, true) - 0.01).abs() < 1e-6);
        assert!((floor_for(0.01, false) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn hardware_ramps_to_the_ceiling_without_a_jump() {
        assert!((hardware_for(0.0, 0.01, 0.03) - 0.01).abs() < 1e-6);
        assert!((hardware_for(0.029, 0.01, 0.03) - 0.029333).abs() < 1e-4);
        assert!((hardware_for(0.03, 0.01, 0.03) - 0.03).abs() < 1e-6);
        assert!((hardware_for(0.5, 0.01, 0.03) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn external_hardware_reports_invert_to_matching_requests() {
        // Floor report → 0% request so alpha is full over the actual panel.
        assert!((request_for_hardware(0.01, 0.01, 0.03) - 0.0).abs() < 1e-6);
        assert!((alpha_for(0.0, 0.01, 0.03) - 1.0).abs() < 1e-6);
        // Mid-ramp inverts and alpha matches the real hardware.
        let mid = request_for_hardware(0.02, 0.01, 0.03);
        assert!((mid - 0.015).abs() < 1e-6);
        assert!((hardware_for(mid, 0.01, 0.03) - 0.02).abs() < 1e-6);
        assert!((alpha_for(mid, 0.01, 0.03) - 0.25).abs() < 1e-6);
        // At and above the ceiling the report is the request.
        assert!((request_for_hardware(0.03, 0.01, 0.03) - 0.03).abs() < 1e-6);
        assert!((request_for_hardware(0.5, 0.01, 0.03) - 0.5).abs() < 1e-6);
        assert_eq!(alpha_for(0.5, 0.01, 0.03), 0.0);
    }

    #[test]
    fn the_ceiling_is_three_times_the_hardware_floor() {
        assert!((ceiling_for(0.01, true) - 0.03).abs() < 1e-6);
        assert!((ceiling_for(0.2, true) - 0.6).abs() < 1e-6);
        assert_eq!(ceiling_for(0.5, true), 1.0);
        assert_eq!(ceiling_for(0.01, false), 1.0);
    }

    #[test]
    fn the_software_zone_is_three_floors_or_the_whole_track() {
        assert_eq!(zone_for(false, 0.2, true), None);
        assert_eq!(zone_for(true, 0.2, true), Some(0.6));
        assert_eq!(zone_for(true, 0.01, true), Some(0.03));
        assert_eq!(zone_for(true, 0.2, false), Some(1.0));
        assert_eq!(zone_for(true, 0.0, true), None);
    }

    #[test]
    fn own_write_feedback_is_ignored_once_then_a_real_change_arrives() {
        note_own_write(0.2);
        // A mismatch is consumed as an external change, not held as an echo.
        assert!(!is_own_write(0.5));
        assert!(!is_own_write(0.2));
        note_own_write(0.2);
        assert!(is_own_write(0.2));
        assert!(!is_own_write(0.2));
    }

    #[test]
    fn a_request_gives_way_to_the_level_of_another_screen() {
        // Asked for 80% on the laptop; the monitor is at 20%.
        let another = |request, level, floor, ceiling| is_another_level(hardware_for(request, floor, ceiling), level);
        assert!(another(0.8, 0.2, 0.01, 0.03));
        // Already what the screen shows, rounded to its steps.
        assert!(!another(0.8, 0.8, 0.01, 0.03) && !another(0.805, 0.8, 0.01, 0.03));
        // Dimmed below what the screen itself can do: it stays that dark.
        assert!(!another(0.0, 0.01, 0.01, 0.03));
    }

    /// What a screen looks like: its own level, less what the overlay takes.
    #[test]
    fn a_step_from_a_screen_taken_over_goes_the_right_way() {
        let looks = |request| hardware_for(request, 0.1, 0.3) * (1.0 - alpha_for(request, 0.1, 0.3));
        for level in [0.1, 0.2, 0.28] {
            assert!(looks(level - 0.05) < level && looks(level + 0.05) > level, "{level}");
        }
    }

    /// Steps the monitors turned away leave a screen taken over as it was;
    /// one they took, or a newer one on its way, stands.
    #[test]
    fn a_screen_taken_over_stays_when_its_first_steps_fail() {
        let taken = Request { level: Some(0.2), adopted: true, ..Default::default() };
        let mut r = taken;
        r.ask(0.25);
        assert!(!r.adopted);
        r.ask(0.3);
        r.write_ended(1, 0.27, false, false);
        assert_eq!(r.level, Some(0.3), "the newer step is on its way");
        r.write_ended(2, 0.3, false, true);
        assert_eq!((r.level, r.adopted), (Some(0.2), true));
        r.ask(0.25);
        r.write_ended(3, 0.27, true, true);
        r.ask(0.3);
        r.write_ended(4, 0.3, false, true);
        assert_eq!((r.level, r.adopted), (Some(0.3), false));
    }

    /// Two steps under way, the newer one turned away: the screen is where
    /// the older one put it, whichever ends first.
    #[test]
    fn the_older_step_counts_when_the_newer_one_fails() {
        for older_first in [true, false] {
            let mut r = Request { level: Some(0.2), adopted: true, ..Default::default() };
            r.ask(0.25);
            r.ask(0.3);
            let mut ends = [(1, 0.27, true, false), (2, 0.3, false, true)];
            if !older_first {
                ends.reverse();
            }
            for (asked, hardware, ok, latest) in ends {
                r.write_ended(asked, hardware, ok, latest);
            }
            assert_eq!((r.level, r.adopted), (Some(0.27), true), "older first: {older_first}");
        }
    }

    /// A request that needed no write of its own (monitors switched off in
    /// Studio, or a laptop's screen back) stands when an older write fails.
    #[test]
    fn a_failed_write_leaves_a_newer_request_alone() {
        let mut r = Request { level: Some(0.2), adopted: true, ..Default::default() };
        r.ask(0.25);
        let asked = r.id;
        r.ask(0.1);
        r.write_ended(asked, 0.27, false, true);
        assert_eq!((r.level, r.adopted), (Some(0.1), false));
    }

    /// The laptop's screen came back at the very level asked for: how the
    /// writes to the monitors end no longer counts.
    #[test]
    fn a_screen_that_takes_over_keeps_its_level() {
        let taken = Request { level: Some(0.2), adopted: true, ..Default::default() };
        // The older of two steps lands after the newer one was turned away.
        let mut r = taken;
        r.ask(0.25);
        r.ask(0.3);
        r.write_ended(2, 0.3, false, true);
        r.forget_writes();
        r.write_ended(1, 0.27, true, false);
        assert_eq!((r.level, r.adopted), (Some(0.2), true));
        // A step the laptop is at already, turned away by the monitors.
        let mut r = taken;
        r.ask(0.25);
        r.forget_writes();
        r.write_ended(1, 0.27, false, true);
        assert_eq!((r.level, r.adopted), (Some(0.25), false));
    }

    #[test]
    fn a_dark_screen_nobody_asked_to_dim_gets_no_overlay() {
        let mut r = Request::default();
        assert_eq!(r.dims_to(), None);
        r.ask(0.1);
        assert_eq!(r.dims_to(), Some(0.1));
        r.adopted = true;
        assert_eq!(r.dims_to(), None);
    }

    #[test]
    fn levels_are_clamped() {
        assert_eq!(alpha_for(-1.0, 0.2, 0.6), 1.0);
        assert_eq!(alpha_for(2.0, 0.2, 0.6), 0.0);
        assert_eq!(alpha_for(0.1, 0.0, 0.0), 0.0);
        assert!((alpha_for(0.5, 1.0, 1.0) - 0.5).abs() < 0.001);
    }
}
