//! Video loop options. The engine (`mandara-wallgen`) renders frames at loop
//! phases `t = i / n` and encodes them to AV1 WebM, so the clip loops
//! without a seam.

use serde::{Deserialize, Serialize};

use crate::resolution::Resolution;

/// Loop length limits (seconds) and frame-rate limits.
pub const MIN_SECONDS: f32 = 1.0;
pub const MAX_SECONDS: f32 = 60.0;
pub const MIN_FPS: u32 = 1;
pub const MAX_FPS: u32 = 60;
/// Default loop: 10 s at 24 fps, 1080p, 10-bit.
const DEFAULT_SECONDS: f32 = 10.0;
const DEFAULT_FPS: u32 = 24;
const DEFAULT_QUALITY: u8 = 70;
/// rav1e's fastest preset: pure-Rust rav1e is slow, and slow, calm motion
/// gains little from the slower presets.
const DEFAULT_SPEED: u8 = 10;

/// How a video loop is encoded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoOptions {
    /// Loop length in seconds (1–60).
    pub seconds: f32,
    /// Frames per second (1–60).
    pub fps: u32,
    pub resolution: Resolution,
    /// 0 (smallest file) – 100 (best picture).
    pub quality: u8,
    /// rav1e speed preset: 0 (slowest, smallest) – 10 (fastest).
    pub speed: u8,
    /// 10-bit AV1: smoother dark gradients for a little more decode work.
    pub ten_bit: bool,
    /// File stem; default `<style>-<short seed>-<W>x<H>-loop`.
    pub name: Option<String>,
}

impl Default for VideoOptions {
    fn default() -> Self {
        VideoOptions { seconds: DEFAULT_SECONDS, fps: DEFAULT_FPS, resolution: Resolution::Fhd1080, quality: DEFAULT_QUALITY, speed: DEFAULT_SPEED, ten_bit: true, name: None }
    }
}

impl VideoOptions {
    /// Frames in the loop.
    pub fn frames(&self) -> u32 {
        let s = if self.seconds.is_finite() { self.seconds.clamp(MIN_SECONDS, MAX_SECONDS) } else { DEFAULT_SECONDS };
        ((s * self.fps.clamp(MIN_FPS, MAX_FPS) as f32).round() as u32).max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_follow_length_and_rate_within_bounds() {
        assert_eq!(VideoOptions::default().frames(), 240);
        assert_eq!(VideoOptions { seconds: 0.1, fps: 0, ..Default::default() }.frames(), 1);
        assert_eq!(VideoOptions { seconds: 600.0, fps: 600, ..Default::default() }.frames(), 3600);
        assert_eq!(VideoOptions { seconds: f32::NAN, fps: 24, ..Default::default() }.frames(), 240);
    }
}
