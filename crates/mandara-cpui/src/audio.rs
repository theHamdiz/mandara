//! Audio-state to CPUI OSD policy.
//!
//! The service owns PipeWire/PulseAudio I/O. This module is intentionally pure
//! so rendering only reacts to meaningful state changes and remains testable
//! without an audio daemon.

use mandara_services::AudioState;

/// Changes smaller than this fraction of 100% do not pop an OSD.
const VOLUME_EPSILON: f32 = 0.004;

/// The information the CPU OSD needs from an audio-state change.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VolumeUpdate {
    /// Output level as a percentage. PipeWire may permit a 150% boost.
    pub percent: f32,
    /// Either the output or the global mute is active.
    pub muted: bool,
}

fn output_key(channel: &mandara_services::audio::Channel) -> &str {
    if channel.device.is_empty() {
        &channel.name
    } else {
        &channel.device
    }
}

/// Returns the volume OSD update warranted by a new service state.
///
/// A first sample seeds the baseline and does not create an OSD. Switching a
/// default output is deliberately not treated as a volume change: the full
/// shell will give that its own output-device OSD later.
pub fn volume_change(previous: &AudioState, next: &AudioState) -> Option<VolumeUpdate> {
    if !previous.available || !next.available {
        return None;
    }
    if output_key(&previous.output) != output_key(&next.output) {
        return None;
    }
    let muted = next.all_muted || next.output.muted;
    if previous.all_muted != next.all_muted
        || (previous.output.volume - next.output.volume).abs() > VOLUME_EPSILON
        || previous.output.muted != next.output.muted
    {
        return Some(VolumeUpdate {
            percent: next.output.volume * 100.0,
            muted,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_services::audio::Channel;

    fn state(level: f32, muted: bool) -> AudioState {
        AudioState {
            available: true,
            output: Channel {
                volume: level,
                muted,
                name: "sink".into(),
                device: "sink-0".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn volume_and_mute_changes_request_an_osd() {
        let previous = state(0.42, false);
        assert_eq!(
            volume_change(&previous, &state(0.73, false)),
            Some(VolumeUpdate {
                percent: 73.0,
                muted: false
            })
        );
        assert_eq!(
            volume_change(&previous, &state(0.42, true)),
            Some(VolumeUpdate {
                percent: 42.0,
                muted: true
            })
        );
    }

    #[test]
    fn unavailable_tiny_and_device_changes_stay_quiet() {
        let previous = state(0.42, false);
        let mut unavailable = state(0.73, false);
        unavailable.available = false;
        assert_eq!(volume_change(&previous, &unavailable), None);
        assert_eq!(volume_change(&previous, &state(0.423, false)), None);
        let mut other_device = state(0.73, false);
        other_device.output.device = "sink-1".into();
        assert_eq!(volume_change(&previous, &other_device), None);
    }

    #[test]
    fn global_mute_uses_the_output_level_and_muted_label() {
        let previous = state(0.42, false);
        let mut next = state(0.42, false);
        next.all_muted = true;
        assert_eq!(
            volume_change(&previous, &next),
            Some(VolumeUpdate {
                percent: 42.0,
                muted: true
            })
        );
    }
}
