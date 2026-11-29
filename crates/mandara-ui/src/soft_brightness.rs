//! Software brightness: dim with a screen overlay the part of the brightness
//! range hardware can't represent.
//!
//! One slider still owns brightness. Above the configured floor the backlight
//! (or DDC/CI monitors) follows it; below the floor hardware stays at the
//! floor and the overlay supplies the rest. On a machine with no backlight at
//! all the overlay covers the whole range, so the slider works there too.
//!
//! The requested level lives here rather than in config: changing it is a
//! transient UI action, not a settings write.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui::App;
use serde_json::json;

/// Percent per whole.
const PERCENT: f32 = 100.0;
/// "No request yet": follow the hardware level until the slider is moved.
const UNSET: u32 = u32::MAX;
static REQUESTED: AtomicU32 = AtomicU32::new(UNSET);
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

/// The alpha for a request, a hardware floor and whether hardware exists.
/// Kept pure so the maths is testable without an App.
fn alpha_for(requested: f32, floor: f32, has_hardware: bool) -> f32 {
    let base = if has_hardware { floor.clamp(0.0, 1.0) } else { 1.0 };
    if base <= 0.0 || requested >= base {
        0.0
    } else {
        (1.0 - requested / base).clamp(0.0, 1.0)
    }
}

pub fn set_requested(level: f32) {
    REQUESTED.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// Remembers the hardware level a slider write just asked for. The watcher
/// reports that value back; it must not replace the stored request.
pub fn note_own_write(level: f32) {
    OWN_WRITE.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// Whether `level` is a read-back of our own write. Drivers can report the
/// same write more than once (and `actual_brightness` can differ by a step
/// from `brightness`), so keep the expectation until a level outside the
/// tolerance arrives; a single-consumption check lets the second report
/// overwrite the slider's request and cancel software dimming.
fn is_own_write(level: f32) -> bool {
    let bits = OWN_WRITE.load(Ordering::Relaxed);
    if bits == UNSET {
        return false;
    }
    if (f32::from_bits(bits) - level).abs() <= OWN_WRITE_TOLERANCE {
        return true;
    }
    OWN_WRITE.store(UNSET, Ordering::Relaxed);
    false
}

fn stored() -> Option<f32> {
    let bits = REQUESTED.load(Ordering::Relaxed);
    (bits != UNSET).then(|| f32::from_bits(bits))
}

pub fn enabled(cx: &App) -> bool {
    crate::state::config(cx).read(cx).get().displays.soft_brightness.enabled
}

fn floor(cx: &App) -> f32 {
    crate::plugins::displays::min_level(cx)
}

fn hardware_level(cx: &App) -> Option<f32> {
    mandara_services::backlight::primary()
        .map(|b| b.level())
        .or_else(|| crate::plugins::displays::ddc_level(cx))
}

fn has_hardware(cx: &App) -> bool {
    mandara_services::backlight::primary().is_some() || crate::plugins::displays::ddc_capable(cx)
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
    let value = if !enabled(cx) {
        0.0
    } else {
        let requested = stored().or_else(|| hardware_level(cx)).unwrap_or(1.0);
        alpha_for(requested, floor(cx), has_hardware(cx))
    };
    ALPHA.store(value.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    value
}

/// Whether the current dimming is (at least partly) software-based.
pub fn software(cx: &App) -> bool {
    alpha(cx) > 0.0
}

/// The share of the single brightness slider that the overlay owns when
/// software dimming is on: the hardware floor, or the whole track on a
/// machine with no backlight. `None` when there is no software range to show.
/// Kept pure so the slider's range marker is testable without an `App`.
fn zone_for(enabled: bool, floor: f32, has_hardware: bool) -> Option<f32> {
    if !enabled {
        return None;
    }
    let zone = if has_hardware { floor.clamp(0.0, 1.0) } else { 1.0 };
    (zone > 0.0).then_some(zone)
}

/// The software part of the slider, for the quick-settings range marker.
pub fn software_zone(cx: &App) -> Option<f32> {
    zone_for(enabled(cx), floor(cx), has_hardware(cx))
}

/// An external brightness tool moved the hardware: follow it when it is above
/// the floor (below it we would fight our own overlay).
pub fn external_change(level: f32, cx: &App) {
    if is_own_write(level) {
        return;
    }
    if enabled(cx) && level >= floor(cx) {
        set_requested(level);
    }
}

/// Reply for `brightness status`.
pub fn status(cx: &App) -> serde_json::Value {
    let requested = stored().or_else(|| hardware_level(cx)).unwrap_or(1.0);
    json!({
        "enabled": enabled(cx),
        "requested": requested,
        "floor_percent": (floor(cx) * PERCENT).round() as u32,
        "hardware_level": hardware_level(cx),
        "software_dimming": software(cx),
        "overlay_alpha": alpha(cx),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_only_below_the_hardware_floor() {
        assert_eq!(alpha_for(0.5, 0.2, true), 0.0);
        assert_eq!(alpha_for(0.2, 0.2, true), 0.0);
        assert!((alpha_for(0.1, 0.2, true) - 0.5).abs() < 0.001);
        assert!((alpha_for(0.0, 0.2, true) - 1.0).abs() < 0.001);
    }

    #[test]
    fn without_hardware_the_whole_range_is_software() {
        assert!((alpha_for(0.5, 0.2, false) - 0.5).abs() < 0.001);
        assert_eq!(alpha_for(1.0, 0.2, false), 0.0);
    }

    #[test]
    fn the_software_zone_is_the_floor_or_the_whole_track() {
        assert_eq!(zone_for(false, 0.2, true), None);
        assert_eq!(zone_for(true, 0.2, true), Some(0.2));
        assert_eq!(zone_for(true, 0.2, false), Some(1.0));
        assert_eq!(zone_for(true, 0.0, true), None);
    }

    #[test]
    fn own_write_feedback_is_ignored_until_a_real_change_arrives() {
        note_own_write(0.2);
        assert!(is_own_write(0.2));
        assert!(is_own_write(0.19));
        assert!(is_own_write(0.2));
        assert!(!is_own_write(0.5));
        assert!(!is_own_write(0.2));
    }

    #[test]
    fn levels_are_clamped() {
        assert_eq!(alpha_for(-1.0, 0.2, true), 1.0);
        assert_eq!(alpha_for(2.0, 0.2, true), 0.0);
        assert_eq!(alpha_for(0.1, 0.0, true), 0.0);
    }
}
