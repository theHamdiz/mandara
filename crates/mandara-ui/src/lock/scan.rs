//! Standalone floating biometric pill ("Living Glass Island") and 3-stroke
//! liquid cubic-Bezier convergence system for the software lock screen.
//!
//! Owns the biometric modality type ([`ScanModality`]), zero-allocation PAM
//! message inference ([`infer_modality_from_message`]), the multi-spring state
//! machine (`Idle` -> `Scanning` -> `Matched` | `Missed`), adaptive local
//! backdrop sampling, and pure `tiny-skia` vector rendering shared across all
//! six lock designs (`Mandara`, `MidnightCard`, `Ghostline`, `ChromeHalo`,
//! `Meridian`, and `MaterialYou`).

use std::time::{Duration, Instant};

use mandara_core::session_lock::DamageRect;
use mandara_core::{SpringConfig, SpringValue};
use mandara_theme::{Color, MandaraPalette};
use tiny_skia::{
    GradientStop, LineCap, LineJoin, LinearGradient, Paint, PathBuilder, PixmapMut, Point,
    SpreadMode, Stroke, Transform,
};

use super::paint;
use super::pam_inspect::BiometricKind;

/// Hardware modality driving the lock screen's biometric pill choreography.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ScanModality {
    Face,
    Fingerprint,
    SecurityKey,
    #[default]
    Generic,
}

impl ScanModality {
    /// Maps a static PAM stack [`BiometricKind`] into a [`ScanModality`].
    pub const fn from_biometric_kind(kind: Option<BiometricKind>) -> Self {
        match kind {
            Some(BiometricKind::Face) => Self::Face,
            Some(BiometricKind::Fingerprint) => Self::Fingerprint,
            Some(BiometricKind::SecurityKey) => Self::SecurityKey,
            Some(BiometricKind::SmartCard) | None => Self::Generic,
        }
    }
}

impl From<Option<BiometricKind>> for ScanModality {
    fn from(kind: Option<BiometricKind>) -> Self {
        Self::from_biometric_kind(kind)
    }
}

/// Pure ASCII case-insensitive PAM message classifier (Tier 2 runtime
/// refinement). Returns `None` for unrecognized or non-English messages so
/// callers never downgrade an already-specific Tier 1 modality back to
/// [`ScanModality::Generic`].
pub fn infer_modality_from_message(msg: &str) -> Option<ScanModality> {
    if contains_ascii_substr(msg, "yubikey")
        || contains_ascii_substr(msg, "fido2")
        || contains_ascii_substr(msg, "passkey")
        || contains_ascii_phrase(msg, "security key")
        || contains_ascii_phrase(msg, "fido")
        || contains_ascii_phrase(msg, "u2f")
        || contains_ascii_phrase(msg, "hardware key")
        || contains_ascii_phrase(msg, "hardware token")
        || contains_ascii_phrase(msg, "touch the device")
        || contains_ascii_phrase(msg, "touch the key")
        || contains_ascii_phrase(msg, "touch your key")
    {
        return Some(ScanModality::SecurityKey);
    }

    if contains_ascii_substr(msg, "fingerprint")
        || contains_ascii_substr(msg, "fprint")
        || contains_ascii_phrase(msg, "finger")
        || contains_ascii_phrase(msg, "thumb")
        || contains_ascii_phrase(msg, "touch the sensor")
        || contains_ascii_phrase(msg, "touch sensor")
        || (contains_ascii_phrase(msg, "swipe") && contains_ascii_phrase(msg, "reader"))
    {
        return Some(ScanModality::Fingerprint);
    }

    if contains_ascii_phrase(msg, "face")
        || contains_ascii_phrase(msg, "facial")
        || contains_ascii_phrase(msg, "howdy")
        || contains_ascii_phrase(msg, "gaze")
        || contains_ascii_phrase(msg, "camera")
        || contains_ascii_phrase(msg, "webcam")
        || contains_ascii_phrase(msg, "infrared")
    {
        return Some(ScanModality::Face);
    }

    None
}

fn is_ascii_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn contains_ascii_substr(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|window| window.eq_ignore_ascii_case(nb))
}

/// Matches `needle` case-insensitively on ASCII word boundaries (`!`
/// [`is_ascii_word_byte`] immediately before and after the match), letting a
/// single space in `needle` match one or more ASCII whitespace bytes.
fn contains_ascii_phrase(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || hb.is_empty() {
        return false;
    }
    let first = nb[0];
    for start in 0..hb.len() {
        if !hb[start].eq_ignore_ascii_case(&first) {
            continue;
        }
        if start > 0 && is_ascii_word_byte(hb[start - 1]) {
            continue;
        }
        let mut hi = start;
        let mut ni = 0;
        let mut matched = true;
        while ni < nb.len() {
            if nb[ni] == b' ' {
                let ws_start = hi;
                while hi < hb.len() && hb[hi].is_ascii_whitespace() {
                    hi += 1;
                }
                if hi == ws_start {
                    matched = false;
                    break;
                }
                ni += 1;
            } else if hi < hb.len() && hb[hi].eq_ignore_ascii_case(&nb[ni]) {
                hi += 1;
                ni += 1;
            } else {
                matched = false;
                break;
            }
        }
        if matched && (hi == hb.len() || !is_ascii_word_byte(hb[hi])) {
            return true;
        }
    }
    false
}

/// Lifecycle state of the biometric scan indicator.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum ScanState {
    #[default]
    Idle,
    Scanning,
    Matched,
    Missed,
}

/// Result of advancing [`ScanIndicator`] by one frame.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ScanStep {
    /// Whether the indicator requires another animation frame.
    pub animating: bool,
    /// `true` on the single step where the post-match hold finished so the lock
    /// screen can begin its unlock exit transition.
    pub hold_just_finished: bool,
    /// `true` when a timed hold or state transition changed visual state even
    /// if the indicator is not animating (for example, reduced-motion miss
    /// auto-retraction).
    pub dirty: bool,
}

/// Per-frame paint context shared across scan indicator drawing routines.
#[derive(Copy, Clone)]
pub(super) struct PaintCtx<'a> {
    pub palette: &'a MandaraPalette,
    pub alpha: f32,
    pub scale: f32,
    pub reduced_motion: bool,
}

impl PaintCtx<'_> {
    fn is_valid(&self) -> bool {
        self.scale.is_finite() && self.scale > 0.0 && self.alpha.is_finite() && self.alpha > 0.0
    }
}

/// Resting center and logical-to-physical unit scale of the floating pill.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct PillLayout {
    pub cx: f32,
    pub cy: f32,
    pub unit: f32,
}

impl PillLayout {
    fn is_valid(&self) -> bool {
        self.cx.is_finite() && self.cy.is_finite() && self.unit.is_finite() && self.unit > 0.0
    }
}

// ───────────────────── Exported Layout & Timing Constants ─────────────────────

/// Resting height of the floating biometric capsule in logical pixels.
pub(super) const PILL_HEIGHT_PX: f32 = 40.0;
/// Resting width of the floating pill while actively scanning in logical pixels.
const PILL_SEARCH_WIDTH_PX: f32 = 86.0;
/// Compact jewel width the pill squeezes into upon biometric match in logical pixels.
const PILL_MATCH_WIDTH_PX: f32 = 46.0;
/// Slightly widened capsule width during a biometric miss head-shake in logical pixels.
const PILL_MISS_WIDTH_PX: f32 = 92.0;
/// Default top clearance above the floating pill on standard viewports in logical pixels.
pub(super) const PILL_TOP_MARGIN_PX: f32 = 18.0;
/// Compact top clearance when vertical space is tight in logical pixels.
pub(super) const PILL_COMPACT_TOP_PX: f32 = 12.0;
/// Vertical breathing room below a top obstacle (clock or widget) in logical pixels.
pub(super) const PILL_BELOW_OBSTACLE_GAP_PX: f32 = 16.0;
/// Elevation shadow spread around the floating capsule in logical pixels.
const PILL_SHADOW_SPREAD_PX: f32 = 14.0;
/// Maximum horizontal head-shake displacement on miss in logical pixels.
const PILL_MAX_SHAKE_PX: f32 = 9.0;
/// Vertical drop-in travel distance as the pill unfolds from closed to open in logical pixels.
const PILL_DROP_TRAVEL_PX: f32 = 10.0;

/// Joyful smile and crescent-eyes beat before Face strokes liquefy into the
/// checkmark (scaled inversely with `motion.speed`).
const FACE_SMILE_BEAT: Duration = Duration::from_millis(85);
/// Total post-match hold for Face (85 ms smile beat + 135 ms liquid checkmark
/// convergence) before the lock screen begins its unlock exit fade.
const FACE_MATCH_HOLD: Duration = Duration::from_millis(220);
/// Base post-match hold for Fingerprint, Security Key, and Generic modalities.
const MATCH_HOLD: Duration = Duration::from_millis(185);
/// Hold during which the coral pill and damped head-shake stay visible on a
/// biometric miss before retracting smoothly to idle.
pub(super) const MISS_SHAKE_HOLD: Duration = Duration::from_millis(260);
/// Gentler horizontal password-field shake velocity on a biometric miss.
pub(super) const BIOMETRIC_MISS_SHAKE: f32 = -1350.0;

/// Threshold below which spring-driven visual accents count as inactive.
pub(super) const ACTIVE_EPSILON: f32 = 0.01;
/// Visibility threshold for floating pill drawing and dynamic dirty rectangles.
pub(super) const PILL_VISIBLE_EPSILON: f32 = 0.001;
/// Minimum WCAG AA contrast ratio enforced for pill foreground strokes.
const WCAG_AA_CONTRAST: f32 = 4.5;
/// Maximum coral fill opacity over the trailing password badge after a miss.
pub(super) const MISS_BADGE_ALPHA: f32 = 0.24;
/// Maximum OKLCH blend toward `urgent_coral` for the trailing badge glyph on miss.
pub(super) const MISS_INK_MIX: f32 = 0.65;

// ───────────────────── Internal Physics & Craft Constants ─────────────────────

/// Fast, silky island unfold spring (k = 440, c = 36, zeta approx 0.86),
/// reaching full presence in ~130 ms with crisp tactile poise.
const OPEN_SPRING: SpringConfig = SpringConfig::new(440.0, 36.0, 1.0);
/// Lively joyful expression spring for Face match Beat 1 (k = 1100, c = 46,
/// zeta approx 0.69), peaking cleanly inside the 85 ms [`FACE_SMILE_BEAT`].
const SMILE_SPRING: SpringConfig = SpringConfig::new(1100.0, 46.0, 1.0);
/// Critically damped liquid convergence spring (k = 950, c = 2 * sqrt(950)),
/// driving the 3-stroke Bezier morph and emerald jewel squeeze without overshoot.
const CHECK_SPRING: SpringConfig = SpringConfig::new(950.0, 61.644_14, 1.0);
/// Critically damped emerald outcome spring (k = 900, c = 60, omega_0 = 30),
/// reaching < 3% remaining inside `MATCH_HOLD` (185 ms) and < 1.1% inside
/// `FACE_MATCH_HOLD` (220 ms).
const OUTCOME_SPRING: SpringConfig = SpringConfig::new(900.0, 60.0, 1.0);
/// Critically damped coral retraction spring (k = 500, c = 2 * sqrt(500)),
/// retracting in lockstep with [`OPEN_SPRING`] after [`MISS_SHAKE_HOLD`].
const MISS_RETRACT_SPRING: SpringConfig = SpringConfig::new(500.0, 44.721_36, 1.0);

/// Trailing badge ignition end threshold on `open`.
const BADGE_IGNITE_OPEN_END: f32 = 0.72;
/// Compact closed pill diameter before unfolding to full height in logical pixels.
const PILL_CLOSED_SIZE_PX: f32 = 34.0;
/// Maximum celebratory micro-pop scale ceiling used by [`ScanIndicator::pill_bounds`].
const PILL_MAX_POP_SCALE: f32 = 1.08;
/// Peak celebratory micro-pop amplitude (`1.06x`) as convergence locks home.
const PILL_MATCH_POP_AMPLITUDE: f32 = 0.06;
/// Exponent placing the `sin(pi * u^p)` micro-pop peak at `u approx 0.72`.
const PILL_MATCH_POP_EXPONENT: f32 = 2.11;
/// Conservative horizontal gaze-drift allowance in [`ScanIndicator::pill_bounds`] in logical pixels.
const PILL_MAX_GAZE_DRIFT_PX: f32 = 3.0;
/// Live Face gaze-inertia horizontal pill drift amplitude in logical pixels.
const PILL_GAZE_DRIFT_PX: f32 = 2.2;
/// Vertical bottom shadow extension factor matching [`paint::soft_shadow`]'s `+0.25 * spread` offset.
const PILL_SHADOW_BOTTOM_FACTOR: f32 = 1.25;
/// Stroke and specular rim outward padding in [`ScanIndicator::pill_bounds`] in logical pixels.
const PILL_RIM_PAD_PX: f32 = 3.0;
/// Anti-aliasing safety margin in [`ScanIndicator::pill_bounds`] in physical pixels.
const PILL_AA_MARGIN_PX: f32 = 4.0;

/// Sparse 5-column horizontal sample offsets across the pill's resting half-width.
const BACKDROP_SAMPLE_X: [f32; 5] = [-0.75, -0.375, 0.0, 0.375, 0.75];
/// Sparse 3-row vertical sample offsets across the pill's resting half-height.
const BACKDROP_SAMPLE_Y: [f32; 3] = [-0.5, 0.0, 0.5];
/// Rec.709 relative luminance red weight.
const LUMA_R: f32 = 0.2126;
/// Rec.709 relative luminance green weight.
const LUMA_G: f32 = 0.7152;
/// Rec.709 relative luminance blue weight.
const LUMA_B: f32 = 0.0722;
/// Lower luminance edge of the smooth dark-to-light glass backdrop transition.
const BACKDROP_LIGHT_START: f32 = 0.42;
/// Upper luminance edge of the smooth dark-to-light glass backdrop transition.
const BACKDROP_LIGHT_END: f32 = 0.58;
/// Luminance threshold above which a theme's `surface_container_high` is used directly for light glass.
const LIGHT_PALETTE_LUMA_THRESHOLD: f32 = 0.65;
/// Luminance threshold below which a theme's `surface_container` is used directly for dark glass.
const DARK_PALETTE_LUMA_THRESHOLD: f32 = 0.40;
/// Theme tint weight blended into neutral frosted light glass when a dark theme sits over a bright backdrop.
const LIGHT_FALLBACK_THEME_MIX: f32 = 0.12;
/// Theme tint weight blended into neutral deep obsidian glass when a light theme sits over a dark backdrop.
const DARK_FALLBACK_THEME_MIX: f32 = 0.14;
/// Dark surface dim blend ratio for deep chromatic glass.
const DARK_GLASS_DIM_MIX: f32 = 0.35;
/// Local backdrop tint harmony blended into light frosted glass (`18%`).
const LIGHT_GLASS_BG_HARMONY: f32 = 0.18;
/// Local backdrop tint harmony blended into dark chromatic glass (`16%`).
const DARK_GLASS_BG_HARMONY: f32 = 0.16;
/// Frosted light glass fill opacity.
const LIGHT_GLASS_FILL_ALPHA: f32 = 0.90;
/// Deep dark chromatic glass fill opacity.
const DARK_GLASS_FILL_ALPHA: f32 = 0.88;
/// Ambient shadow opacity behind the pill on dark backdrops.
const DARK_SHADOW_ALPHA: f32 = 0.28;
/// Crisp subtle elevation shadow opacity behind the pill on light backdrops.
const LIGHT_SHADOW_ALPHA: f32 = 0.16;
/// Dark glass directional specular rim intensity.
const DARK_RIM_INTENSITY: f32 = 0.64;
/// Dark glass rim stroke width in logical pixels.
const DARK_RIM_WIDTH_PX: f32 = 1.15;
/// Light glass crisp hairline border opacity (`on_surface`).
const LIGHT_HAIRLINE_ALPHA: f32 = 0.14;
/// Light glass hairline stroke width in logical pixels.
const LIGHT_HAIRLINE_WIDTH_PX: f32 = 1.0;
/// Top specular sheen height as a fraction of pill height.
const GLASS_SHEEN_HEIGHT_RATIO: f32 = 0.48;
/// Top specular sheen peak opacity on dark backdrops.
const DARK_SHEEN_ALPHA: f32 = 0.11;
/// Top specular sheen peak opacity on light backdrops.
const LIGHT_SHEEN_ALPHA: f32 = 0.36;
/// Top specular sheen peak opacity on the matched emerald jewel.
const MATCH_SHEEN_ALPHA: f32 = 0.28;
/// Emerald jewel directional rim opacity at full match.
const MATCH_RIM_ALPHA: f32 = 0.82;
/// Lightness mix for the bright top-left emerald specular rim highlight.
const MATCH_RIM_LIGHT_MIX: f32 = 0.38;
/// Warm coral sRGB alpha-over tint amount applied to the pill fill on miss.
const MISS_PILL_TINT: f32 = 0.28;
/// Coral specular rim opacity on miss.
const MISS_RIM_ALPHA: f32 = 0.72;
/// Maximum translucent coral wash over Material You tonal controls via [`mix_miss_color`].
const MISS_TONAL_MIX: f32 = 0.42;

/// Period of the subtle top-rim specular glint sweep while scanning (seconds).
const GLINT_SWEEP_PERIOD_SECS: f32 = 2.2;
/// Half-width of the traveling top-rim specular glint band in normalized `[0, 1]` stops.
const GLINT_BAND_HALF_WIDTH: f32 = 0.18;
/// Top-rim specular glint peak opacity on dark glass.
const GLINT_DARK_ALPHA: f32 = 0.52;
/// Top-rim specular glint peak opacity on light glass.
const GLINT_LIGHT_ALPHA: f32 = 0.78;
/// Stroke width of the traveling top-rim specular glint in logical pixels.
const GLINT_STROKE_PX: f32 = 1.35;
/// Cubic Bezier circle quarter-arc handle constant.
const BEZIER_CIRCLE_K: f32 = 0.552_284_8;

/// Normalized glyph coordinate scale relative to live pill height (`40 * 0.44 = 17.6 px`).
const GLYPH_RADIUS_RATIO: f32 = 0.44;
/// Convergence progress above which the 3 Bezier strokes switch to the single
/// joined checkmark path `A -> B -> C` with zero elbow double-alpha overlap.
const CONVERGE_JOIN_THRESHOLD: f32 = 0.96;
/// Per-stroke liquid convergence stagger offsets for strokes 0, 1, and 2.
const CONVERGE_STAGGER: [f32; 3] = [0.00, 0.04, 0.02];

/// Unified checkmark vertices in pill-local normalized coordinates.
const CHECK_A: (f32, f32) = (-0.42, 0.02);
const CHECK_B: (f32, f32) = (-0.10, 0.34);
const CHECK_M: (f32, f32) = (0.16, 0.02);
const CHECK_C: (f32, f32) = (0.44, -0.32);

/// Checkmark stroke width inside the floating pill in logical pixels.
const PILL_CHECK_STROKE_PX: f32 = 2.85;
/// Minimum physical stroke width for crisp subpixel rendering.
const MIN_STROKE_PX: f32 = 1.1;

/// Damped sinusoidal miss head-shake angular frequency (2 full oscillations in 240 ms).
const MISS_SHAKE_RAD_PER_SEC: f32 = 52.359_88;
/// Damped sinusoidal miss head-shake exponential decay rate (1/s).
const MISS_SHAKE_DECAY: f32 = 9.0;
/// Raw miss shake amplitude scaled so peak damped swing lands at `~7.5 * unit`
/// and stays strictly below [`PILL_MAX_SHAKE_PX`].
const MISS_SHAKE_RAW_AMP_PX: f32 = 9.6;
/// Inner glyph parallax multiplier during the miss head-shake (`1.45x` total).
const MISS_GLYPH_PARALLAX: f32 = 1.45;

/// Duration of one natural Face eye-gaze search loop (seconds).
const FACE_GAZE_PERIOD_SECS: f32 = 2.4;
/// Normalized gaze loop segment boundaries.
const FACE_GAZE_TO_LEFT_END: f32 = 0.16;
const FACE_GAZE_LEFT_HOLD_END: f32 = 0.28;
const FACE_GAZE_TO_RIGHT_END: f32 = 0.56;
const FACE_GAZE_RIGHT_HOLD_END: f32 = 0.68;
const FACE_GAZE_TO_CENTER_END: f32 = 0.84;
/// Attentive center-up webcam gaze Y offset in normalized gaze space.
const FACE_GAZE_CENTER_Y: f32 = -0.14;
/// Gentle center-up return Y offset before looping.
const FACE_GAZE_RETURN_Y: f32 = -0.12;
/// Peak horizontal gaze excursion in normalized gaze space.
const FACE_GAZE_SIDE_X: f32 = 0.68;
/// Subtle vertical gaze tilt while looking left or right.
const FACE_GAZE_LEFT_Y: f32 = 0.04;
const FACE_GAZE_RIGHT_Y: f32 = -0.04;
/// Smile progress over which active Face gaze recenters on recognition.
const FACE_MATCH_RECENTER_SMILE: f32 = 0.25;

/// Natural periodic micro-blink onset inside the 2.4 s Face cycle (seconds).
const FACE_BLINK_START_SECS: f32 = 2.04;
/// Duration of one crisp Face micro-blink (seconds).
const FACE_BLINK_DURATION_SECS: f32 = 0.115;
/// Minimum vertical eye height factor at the trough of a micro-blink.
const FACE_BLINK_MIN_HEIGHT: f32 = 0.08;

/// Face feature layout and 2.5D parallax constants in normalized glyph space.
const FACE_EYE_BASE_X: f32 = 0.46;
const FACE_EYE_BASE_Y: f32 = -0.22;
const FACE_EYE_HALF_HEIGHT: f32 = 0.14;
const FACE_EYE_GAZE_X: f32 = 0.30;
const FACE_EYE_GAZE_Y: f32 = 0.14;
const FACE_EYE_FORESHORTEN_X: f32 = 0.12;
const FACE_EYE_FAR_HEIGHT_DROP: f32 = 0.08;
const FACE_EYE_NEAR_HEIGHT_BOOST: f32 = 0.06;
const FACE_EYE_MISS_SQUINT_HEIGHT: f32 = 0.34;
const FACE_EYE_MISS_SQUINT_WIDTH: f32 = 0.13;
const FACE_CRESCENT_HALF_W: f32 = 0.16;
const FACE_CRESCENT_ARCH: f32 = 0.16;
const FACE_CRESCENT_END_DROP: f32 = 0.32;
const FACE_MOUTH_BASE_Y: f32 = 0.32;
const FACE_MOUTH_GAZE_X: f32 = 0.36;
const FACE_MOUTH_GAZE_Y: f32 = 0.15;
const FACE_EYE_STROKE_PX: f32 = 3.2;
const FACE_MOUTH_STROKE_PX: f32 = 2.45;
const FACE_MOUTH_ALPHA: f32 = 0.96;
/// Normalized Face mouth quadratic control curves `(half_w, end_dy, ctrl_dy)`
/// for calm scanning, empathetic miss, and joyful Beat 1 smile.
const FACE_CALM_MOUTH: (f32, f32, f32) = (0.25, -0.02, 0.15);
const FACE_MISS_MOUTH: (f32, f32, f32) = (0.21, 0.03, 0.02);
const FACE_JOY_MOUTH: (f32, f32, f32) = (0.34, -0.07, 0.24);

/// Fingerprint 3-ridge luminous wave period (seconds), ridge cubic control
/// points, and pulse styling.
const FINGERPRINT_WAVE_PERIOD_SECS: f32 = 1.25;
const FINGERPRINT_WAVE_PHASE_STEP: f32 = 0.24;
const FINGERPRINT_WAVE_BASE_ALPHA: f32 = 0.52;
const FINGERPRINT_WAVE_BOOST_ALPHA: f32 = 0.48;
const FINGERPRINT_PULSE_WIDTH_MIN: f32 = 0.94;
const FINGERPRINT_PULSE_WIDTH_BOOST: f32 = 0.12;
const FINGERPRINT_STROKE_PX: f32 = 2.35;
const FINGERPRINT_REDUCED_ALPHA: f32 = 0.90;
const FINGERPRINT_RIDGES: [[(f32, f32); 4]; 3] = [
    [(-0.46, 0.28), (-0.50, -0.58), (0.48, -0.58), (0.44, 0.14)],
    [(-0.29, 0.34), (-0.32, -0.32), (0.32, -0.32), (0.29, 0.30)],
    [(-0.12, 0.36), (-0.14, -0.06), (0.14, -0.06), (0.12, 0.24)],
];

/// Security Key capacitive NFC pulse period (seconds), stroke geometry, and
/// wave styling.
const SECURITY_KEY_PULSE_PERIOD_SECS: f32 = 1.3;
const SECURITY_KEY_WAVE_PHASE_STEP: f32 = 0.30;
const SECURITY_KEY_WAVE_SHIFT_X: f32 = 0.07;
const SECURITY_KEY_WAVE_BASE_ALPHA: f32 = 0.46;
const SECURITY_KEY_WAVE_BOOST_ALPHA: f32 = 0.54;
const SECURITY_KEY_STATIC_INNER_ALPHA: f32 = 0.88;
const SECURITY_KEY_STATIC_OUTER_ALPHA: f32 = 0.72;
const SECURITY_KEY_STROKE_PX: f32 = 2.4;
const SECURITY_KEY_INNER_WIDTH_RATIO: f32 = 0.94;
const SECURITY_KEY_OUTER_WIDTH_RATIO: f32 = 0.90;
const SECURITY_KEY_CAP: [(f32, f32); 4] = [(-0.30, -0.26), (-0.52, -0.26), (-0.52, 0.26), (-0.30, 0.26)];
const SECURITY_KEY_INNER_ARC: [(f32, f32); 4] = [(-0.06, -0.21), (0.10, -0.09), (0.10, 0.09), (-0.06, 0.21)];
const SECURITY_KEY_OUTER_ARC: [(f32, f32); 4] = [(0.18, -0.33), (0.44, -0.15), (0.44, 0.15), (0.18, 0.33)];

/// Generic kinetic 3-arc orbital speed (rad/s), radius, span, and breathing constants.
const GENERIC_ORBIT_RAD_PER_SEC: f32 = 1.85;
const GENERIC_BREATHE_RAD_PER_SEC: f32 = 2.6;
const GENERIC_BREATHE_AMP: f32 = 0.06;
const GENERIC_ORBIT_RADIUS: f32 = 0.42;
const GENERIC_ARC_SPAN_RAD: f32 = 1.396_263_4;
const GENERIC_STATIC_ALPHA: f32 = 0.90;
const GENERIC_ARC_BASE_ALPHA: f32 = 0.68;
const GENERIC_ARC_BOOST_ALPHA: f32 = 0.32;
const GENERIC_STROKE_PX: f32 = 2.45;

/// Quiet trailing badge dot proportions and breathing cadence.
const QUIET_DOT_RATIO: f32 = 0.30;
const QUIET_DOT_MIN_PX: f32 = 1.6;
const QUIET_RING_RATIO: f32 = 0.78;
const QUIET_RING_STROKE_PX: f32 = 1.5;
const QUIET_BREATHE_RAD_PER_SEC: f32 = 2.8;
const QUIET_BREATHE_AMP: f32 = 0.14;
const QUIET_DOT_ALPHA: f32 = 0.92;
const QUIET_RING_ALPHA: f32 = 0.44;
const QUIET_DOT_DISSOLVE_RATE: f32 = 1.8;

/// Standalone progressive checkmark stroke width and geometry ratios.
const CHECK_STROKE_FACTOR: f32 = 2.4;
const CHECK_MIN_STROKE_PX: f32 = 1.4;
const CHECK_LEG1_SHARE: f32 = 0.36;
const CHECK_MID_X_RATIO: f32 = -0.25;
const CHECK_MID_Y_RATIO: f32 = 0.70;
const CHECK_END_Y_RATIO: f32 = -0.65;

/// Neutral frosted light glass base used when a dark theme sits over a bright backdrop.
fn frosted_light_base() -> Color {
    Color::oklch(0.96, 0.004, 240.0)
}

/// Neutral obsidian dark glass base used when a light theme sits over a dark backdrop.
fn frosted_dark_base() -> Color {
    Color::oklch(0.16, 0.012, 250.0)
}

fn neutral_light() -> Color {
    Color::oklch(1.0, 0.0, 0.0)
}

fn neutral_dark() -> Color {
    Color::oklch(0.0, 0.0, 0.0)
}

fn srgb_luma(c: Color) -> f32 {
    let s = c.to_srgba();
    (LUMA_R * s.red + LUMA_G * s.green + LUMA_B * s.blue).clamp(0.0, 1.0)
}

// ───────────────────── Exported Timing & Color Helpers ─────────────────────

/// Scales `base` inversely with `motion.speed` (`scale`), clamped to
/// `[MIN_TIME_SCALE, MAX_TIME_SCALE]`.
fn scale_duration(base: Duration, scale: f32) -> Duration {
    let clamped = if scale.is_finite() {
        scale.clamp(mandara_core::spring::MIN_TIME_SCALE, mandara_core::spring::MAX_TIME_SCALE)
    } else {
        1.0
    };
    base.div_f32(clamped)
}

/// Scales the post-match hold for `modality` inversely with `motion.speed`.
fn match_hold_for_modality(modality: ScanModality, scale: f32) -> Duration {
    match modality {
        ScanModality::Face => scale_duration(FACE_MATCH_HOLD, scale),
        ScanModality::Fingerprint | ScanModality::SecurityKey | ScanModality::Generic => {
            match_hold_for_scale(scale)
        }
    }
}

/// Scales [`MATCH_HOLD`] inversely with `motion.speed`.
fn match_hold_for_scale(scale: f32) -> Duration {
    scale_duration(MATCH_HOLD, scale)
}

/// Smoothly blends a fill toward `palette.success_emerald` in OKLCH.
pub(super) fn mix_match_color(base: Color, palette: &MandaraPalette, tint: f32) -> Color {
    let t = if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 };
    base.mix(palette.success_emerald, t)
}

/// Smoothly transitions `idle_ink` in OKLCH toward WCAG-verified ink over
/// `palette.success_emerald`, verifying WCAG AA (`4.5:1`) contrast against the
/// actual mid-transition fill `bg` at every `tint`.
pub(super) fn match_ink(bg: Color, idle_ink: Color, palette: &MandaraPalette, tint: f32) -> Color {
    let t = if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 };
    let target = contrast_ink(palette.success_emerald, idle_ink, palette);
    contrast_ink(bg, idle_ink.mix(target, t), palette)
}

/// Composites `overlay` over `base` in sRGB alpha-over space so tinting a cool
/// pale surface with warm `urgent_coral` produces soft peach/coral instead of
/// sweeping through sage green along the OKLCH hue circle.
pub(super) fn tint_over(base: Color, overlay: Color, amount: f32) -> Color {
    let a = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { 0.0 };
    if a <= 0.0 {
        return base;
    }
    if a >= 1.0 {
        return overlay.with_alpha(base.alpha());
    }
    let b = base.to_srgba();
    let o = overlay.to_srgba();
    let ch = |bv: f32, ov: f32| ((bv + (ov - bv) * a).clamp(0.0, 1.0) * 255.0).round() as u8;
    let alpha = (b.alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::from_rgba8(ch(b.red, o.red), ch(b.green, o.green), ch(b.blue, o.blue), alpha)
}

/// Smoothly composites a translucent `palette.urgent_coral` wash over `base`.
pub(super) fn mix_miss_color(base: Color, palette: &MandaraPalette, pulse: f32) -> Color {
    let p = if pulse.is_finite() { pulse.clamp(0.0, 1.0) } else { 0.0 };
    tint_over(base, palette.urgent_coral, p * MISS_TONAL_MIX)
}

/// Returns an ink color guaranteed to meet WCAG AA (`4.5:1`) contrast over
/// `bg` across every light and dark palette.
pub(super) fn contrast_ink(bg: Color, preferred: Color, palette: &MandaraPalette) -> Color {
    if preferred.contrast_ratio(bg) >= WCAG_AA_CONTRAST {
        return preferred;
    }
    let light = neutral_light();
    let dark = neutral_dark();
    for candidate in [palette.on_primary, palette.on_surface, palette.surface_dim, light, dark] {
        if candidate.contrast_ratio(bg) >= WCAG_AA_CONTRAST {
            return candidate;
        }
    }
    [preferred, palette.on_primary, palette.on_surface, palette.surface_dim, light, dark]
        .into_iter()
        .max_by(|a, b| a.contrast_ratio(bg).total_cmp(&b.contrast_ratio(bg)))
        .unwrap_or(preferred)
}

/// Clamped linear interpolation from `a` to `b` by `t` in `[0, 1]`.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    if !a.is_finite() || !b.is_finite() || !t.is_finite() {
        return if a.is_finite() { a } else { 0.0 };
    }
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Trailing badge ignition progress driven by `open`.
pub(super) fn badge_ignite(open: f32) -> f32 {
    smoothstep(0.0, BADGE_IGNITE_OPEN_END, open)
}

/// Strokes a crisp two-segment checkmark progressively along `progress` in `0..=1`.
pub(super) fn draw_progressive_check(
    pm: &mut PixmapMut<'_>,
    center: (f32, f32),
    radius: f32,
    progress: f32,
    color: Color,
    ctx: &PaintCtx<'_>,
) {
    if !radius.is_finite()
        || radius <= 0.0
        || !center.0.is_finite()
        || !center.1.is_finite()
        || !progress.is_finite()
        || progress <= 0.0
        || !ctx.is_valid()
    {
        return;
    }
    let (cx, cy) = center;
    let p0 = (cx - radius, cy);
    let p1 = (cx + radius * CHECK_MID_X_RATIO, cy + radius * CHECK_MID_Y_RATIO);
    let p2 = (cx + radius, cy + radius * CHECK_END_Y_RATIO);

    let mut pb = PathBuilder::new();
    pb.move_to(p0.0, p0.1);
    if progress <= CHECK_LEG1_SHARE {
        let t1 = (progress / CHECK_LEG1_SHARE).clamp(0.0, 1.0);
        let end = lerp_pt(p0, p1, t1);
        pb.line_to(end.0, end.1);
    } else {
        pb.line_to(p1.0, p1.1);
        let t2 = ((progress - CHECK_LEG1_SHARE) / (1.0 - CHECK_LEG1_SHARE)).clamp(0.0, 1.0);
        let end = lerp_pt(p1, p2, t2);
        pb.line_to(end.0, end.1);
    }
    if let Some(path) = pb.finish() {
        pm.stroke_path(
            &path,
            &paint::solid(color, ctx.alpha.clamp(0.0, 1.0)),
            &round_stroke((CHECK_STROKE_FACTOR * ctx.scale).max(CHECK_MIN_STROKE_PX)),
            Transform::identity(),
            None,
        );
    }
}

// ───────────────────── ScanIndicator State Machine ─────────────────────

/// Multi-spring biometric scan indicator owned by [`super::LockScreen`].
pub(super) struct ScanIndicator {
    state: ScanState,
    modality: ScanModality,
    scan_elapsed: f32,
    miss_elapsed: f32,
    miss_hold_until: Option<Instant>,
    check_after: Option<Instant>,
    match_hold_until: Option<Instant>,
    open: SpringValue<f32>,
    smile: SpringValue<f32>,
    check: SpringValue<f32>,
    match_tint: SpringValue<f32>,
    miss_pulse: SpringValue<f32>,
}

impl Default for ScanIndicator {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanIndicator {
    pub(super) fn new() -> Self {
        Self {
            state: ScanState::Idle,
            modality: ScanModality::Generic,
            scan_elapsed: 0.0,
            miss_elapsed: 0.0,
            miss_hold_until: None,
            check_after: None,
            match_hold_until: None,
            open: SpringValue::new(0.0, OPEN_SPRING),
            smile: SpringValue::new(0.0, SMILE_SPRING),
            check: SpringValue::new(0.0, CHECK_SPRING),
            match_tint: SpringValue::new(0.0, OUTCOME_SPRING),
            miss_pulse: SpringValue::new(0.0, MISS_RETRACT_SPRING),
        }
    }

    pub(super) fn state(&self) -> ScanState {
        self.state
    }

    #[cfg(test)]
    pub(super) fn modality(&self) -> ScanModality {
        self.modality
    }

    pub(super) fn set_modality(&mut self, modality: ScanModality) {
        self.modality = modality;
    }

    pub(super) fn open(&self) -> f32 {
        self.open.value().clamp(0.0, 1.0)
    }

    pub(super) fn match_tint(&self) -> f32 {
        self.match_tint.value().clamp(0.0, 1.0)
    }

    pub(super) fn miss_pulse(&self) -> f32 {
        self.miss_pulse.value().clamp(0.0, 1.0)
    }

    pub(super) fn check_progress(&self) -> f32 {
        self.check.value().clamp(0.0, 1.0)
    }

    pub(super) fn hold_deadline(&self) -> Option<Instant> {
        self.match_hold_until
    }

    /// Earliest pending timed hold (`match_hold_until` or `miss_hold_until`)
    /// so the event loop wakes promptly even under reduced motion.
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        match (self.match_hold_until, self.miss_hold_until) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether the indicator still has active state or decaying springs.
    pub(super) fn is_active(&self) -> bool {
        self.state != ScanState::Idle
            || self.open() > ACTIVE_EPSILON
            || self.match_tint() > ACTIVE_EPSILON
            || self.miss_pulse() > ACTIVE_EPSILON
    }

    /// Whether the floating pill is visible and should be painted / damaged.
    pub(super) fn is_pill_visible(&self) -> bool {
        self.state != ScanState::Idle
            || self.open() > PILL_VISIBLE_EPSILON
            || self.match_tint() > PILL_VISIBLE_EPSILON
            || self.miss_pulse() > PILL_VISIBLE_EPSILON
    }

    /// Enters `Scanning` with `modality` and unfolds the floating glass pill.
    pub(super) fn begin_scan(&mut self, modality: ScanModality, reduced_motion: bool) {
        self.state = ScanState::Scanning;
        self.modality = modality;
        self.scan_elapsed = 0.0;
        self.miss_elapsed = 0.0;
        self.miss_hold_until = None;
        self.check_after = None;
        self.match_hold_until = None;
        self.smile.snap_to(0.0);
        self.check.snap_to(0.0);
        self.match_tint.snap_to(0.0);
        self.miss_pulse.snap_to(0.0);
        self.open.set_target(1.0);
        if reduced_motion {
            self.open.snap_to(1.0);
        }
    }

    /// Enters `Matched`, running the 2-beat smile -> liquid checkmark
    /// convergence on [`ScanModality::Face`] or direct liquid convergence on
    /// other modalities. Snaps immediately with zero hold under `reduced_motion`.
    pub(super) fn succeed(&mut self, now: Instant, reduced_motion: bool) {
        self.state = ScanState::Matched;
        self.miss_elapsed = 0.0;
        self.miss_hold_until = None;
        self.miss_pulse.snap_to(0.0);
        self.open.set_target(1.0);
        self.match_tint.set_target(1.0);
        if reduced_motion {
            self.open.snap_to(1.0);
            self.smile.snap_to(if self.modality == ScanModality::Face { 1.0 } else { 0.0 });
            self.check.snap_to(1.0);
            self.match_tint.snap_to(1.0);
            self.check_after = None;
            self.match_hold_until = None;
            return;
        }
        let scale = mandara_core::spring::time_scale();
        let modality = self.modality;
        if modality == ScanModality::Face {
            self.smile.set_target(1.0);
            self.check.snap_to(0.0);
            self.check_after = Some(now + scale_duration(FACE_SMILE_BEAT, scale));
        } else {
            self.smile.snap_to(0.0);
            self.check.set_target(1.0);
            self.check_after = None;
        }
        self.match_hold_until = Some(now + match_hold_for_modality(modality, scale));
    }

    /// Enters `Missed`, showing the coral pill and damped head-shake for
    /// [`MISS_SHAKE_HOLD`] before retracting. Under `reduced_motion`, displays
    /// a static calm coral tint with zero head shake until the hold elapses or
    /// the user cancels.
    pub(super) fn miss(&mut self, now: Instant, reduced_motion: bool) {
        self.state = ScanState::Missed;
        self.scan_elapsed = 0.0;
        self.miss_elapsed = 0.0;
        self.check_after = None;
        self.match_hold_until = None;
        self.smile.snap_to(0.0);
        self.check.snap_to(0.0);
        self.match_tint.snap_to(0.0);
        let scale = mandara_core::spring::time_scale();
        self.miss_hold_until = Some(now + scale_duration(MISS_SHAKE_HOLD, scale));
        if reduced_motion {
            self.open.snap_to(1.0);
            self.miss_pulse.snap_to(1.0);
        } else {
            self.open.set_target(1.0);
            self.miss_pulse.snap_to(1.0);
        }
    }

    /// Aborts any active scan or outcome immediately (typing-wins, Esc, or
    /// starting a password-only attempt).
    pub(super) fn cancel(&mut self, reduced_motion: bool) {
        self.state = ScanState::Idle;
        self.scan_elapsed = 0.0;
        self.miss_elapsed = 0.0;
        self.miss_hold_until = None;
        self.check_after = None;
        self.match_hold_until = None;
        self.open.set_exit_target(0.0);
        self.smile.set_target(0.0);
        self.check.set_target(0.0);
        self.match_tint.set_target(0.0);
        self.miss_pulse.set_target(0.0);
        if reduced_motion {
            self.open.snap_to(0.0);
            self.smile.snap_to(0.0);
            self.check.snap_to(0.0);
            self.match_tint.snap_to(0.0);
            self.miss_pulse.snap_to(0.0);
        }
    }

    /// Immediately resets the indicator to idle with zero spring velocity.
    #[cfg(test)]
    pub(super) fn reset(&mut self) {
        self.state = ScanState::Idle;
        self.scan_elapsed = 0.0;
        self.miss_elapsed = 0.0;
        self.miss_hold_until = None;
        self.check_after = None;
        self.match_hold_until = None;
        self.open.snap_to(0.0);
        self.smile.snap_to(0.0);
        self.check.snap_to(0.0);
        self.match_tint.snap_to(0.0);
        self.miss_pulse.snap_to(0.0);
    }

    /// Advances all springs, elapsed clocks, and timed beats by one frame.
    pub(super) fn step(&mut self, dt: f32, now: Instant, reduced_motion: bool) -> ScanStep {
        let mut moving = false;
        let mut dirty = false;

        if !reduced_motion && dt.is_finite() && dt > 0.0 {
            let scaled_dt = dt * mandara_core::spring::time_scale();
            match self.state {
                ScanState::Scanning => self.scan_elapsed += scaled_dt,
                ScanState::Missed => self.miss_elapsed += scaled_dt,
                ScanState::Idle | ScanState::Matched => {}
            }
        }

        if let Some(at) = self.check_after
            && (reduced_motion || now >= at)
        {
            self.check_after = None;
            self.check.set_target(1.0);
            moving = true;
            dirty = true;
        }
        if let Some(until) = self.miss_hold_until
            && now >= until
        {
            self.miss_hold_until = None;
            dirty = true;
            if reduced_motion {
                self.open.snap_to(0.0);
                self.miss_pulse.snap_to(0.0);
            } else {
                self.open.set_exit_target(0.0);
                self.miss_pulse.set_target(0.0);
                moving = true;
            }
        }

        if reduced_motion {
            let had_pending = self.open.is_animating()
                || self.smile.is_animating()
                || self.check.is_animating()
                || self.match_tint.is_animating()
                || self.miss_pulse.is_animating();
            self.open.snap_to_target();
            self.smile.snap_to_target();
            self.check.snap_to_target();
            self.match_tint.snap_to_target();
            self.miss_pulse.snap_to_target();
            dirty |= had_pending;
            moving = false;
        } else {
            for spring in [
                &mut self.open,
                &mut self.smile,
                &mut self.check,
                &mut self.match_tint,
                &mut self.miss_pulse,
            ] {
                moving |= spring.step(dt);
            }
        }

        let mut hold_just_finished = false;
        if let Some(until) = self.match_hold_until
            && (reduced_motion || now >= until)
        {
            self.match_hold_until = None;
            hold_just_finished = true;
            dirty = true;
        }

        if self.state == ScanState::Missed
            && self.miss_hold_until.is_none()
            && !self.open.is_animating()
            && !self.miss_pulse.is_animating()
        {
            self.state = ScanState::Idle;
            self.miss_elapsed = 0.0;
            dirty = true;
        }

        let animating = if reduced_motion {
            false
        } else {
            moving
                || self.state == ScanState::Scanning
                || self.match_hold_until.is_some()
                || self.miss_hold_until.is_some()
                || self.check_after.is_some()
                || self.open.is_animating()
                || self.smile.is_animating()
                || self.check.is_animating()
                || self.match_tint.is_animating()
                || self.miss_pulse.is_animating()
        };

        ScanStep { animating, hold_just_finished, dirty }
    }

    fn smile(&self) -> f32 {
        self.smile.value().clamp(0.0, 1.0)
    }

    fn elapsed_secs(&self) -> f32 {
        if self.scan_elapsed.is_finite() && self.scan_elapsed >= 0.0 {
            self.scan_elapsed
        } else {
            0.0
        }
    }

    fn miss_elapsed_secs(&self) -> f32 {
        if self.miss_elapsed.is_finite() && self.miss_elapsed >= 0.0 {
            self.miss_elapsed
        } else {
            0.0
        }
    }

    /// Conservative physical-pixel damage rectangle enclosing every pixel the
    /// floating pill can paint across all modalities, states, pop scale, head
    /// shake, gaze drift, drop travel, shadow spread, and anti-aliasing.
    pub(super) fn pill_bounds(&self, layout: PillLayout, scale: f32, surface: (u32, u32)) -> DamageRect {
        if !self.is_pill_visible()
            || !layout.is_valid()
            || !scale.is_finite()
            || scale <= 0.0
            || surface.0 == 0
            || surface.1 == 0
        {
            return DamageRect::EMPTY;
        }
        let unit = layout.unit;
        let max_half_w = PILL_MISS_WIDTH_PX * 0.5 * PILL_MAX_POP_SCALE * unit;
        let max_half_h = PILL_HEIGHT_PX * 0.5 * PILL_MAX_POP_SCALE * unit;
        let max_dx = (PILL_MAX_SHAKE_PX + PILL_MAX_GAZE_DRIFT_PX) * unit;
        let max_up = PILL_DROP_TRAVEL_PX * unit;
        let shadow = PILL_SHADOW_SPREAD_PX * unit;
        let shadow_bottom = shadow * PILL_SHADOW_BOTTOM_FACTOR;
        let rim_and_aa = PILL_RIM_PAD_PX * scale + PILL_AA_MARGIN_PX;

        DamageRect::from_f32_bounds(
            layout.cx - max_half_w - max_dx - shadow - rim_and_aa,
            layout.cy - max_half_h - max_up - shadow - rim_and_aa,
            layout.cx + max_half_w + max_dx + shadow + rim_and_aa,
            layout.cy + max_half_h + shadow_bottom + rim_and_aa,
            surface.0,
            surface.1,
        )
    }

    /// Paints the adaptive floating glass pill and its 3-stroke liquid
    /// modality choreography directly onto `pm`.
    pub(super) fn draw_floating_pill(&self, pm: &mut PixmapMut<'_>, layout: PillLayout, ctx: &PaintCtx<'_>) {
        let Some(geom) = self.pill_frame_geometry(layout, ctx) else {
            return;
        };
        let (bg_sample, bg_luma) = sample_backdrop_behind_pill(pm, layout, ctx.palette);
        let light_bg = smoothstep(BACKDROP_LIGHT_START, BACKDROP_LIGHT_END, bg_luma);
        let material = compute_pill_material(
            bg_sample,
            light_bg,
            ctx.palette,
            geom.match_tint,
            geom.miss_pulse,
            self.state == ScanState::Matched,
        );

        self.draw_pill_capsule_and_rims(pm, &geom, &material, light_bg, layout.unit, ctx);
        self.draw_pill_glyph(pm, &geom, &material, layout.unit, ctx);
    }

    fn pill_frame_geometry(&self, layout: PillLayout, ctx: &PaintCtx<'_>) -> Option<PillFrameGeometry> {
        if !self.is_pill_visible() || !layout.is_valid() || !ctx.is_valid() {
            return None;
        }
        let open = self.open();
        if open <= PILL_VISIBLE_EPSILON {
            return None;
        }
        let pill_alpha = ctx.alpha.clamp(0.0, 1.0) * open;
        if pill_alpha <= PILL_VISIBLE_EPSILON {
            return None;
        }

        let unit = layout.unit;
        let match_tint = self.match_tint();
        let miss_pulse = self.miss_pulse();
        let check_raw = self.check_progress();
        let converge = ease_out_cubic(check_raw);
        let elapsed = self.elapsed_secs();

        let face_gaze_vec = if self.modality == ScanModality::Face && !ctx.reduced_motion {
            match self.state {
                ScanState::Scanning => face_search_gaze(elapsed),
                ScanState::Matched => {
                    let keep = 1.0 - smoothstep(0.0, FACE_MATCH_RECENTER_SMILE, self.smile());
                    let (gx, gy) = face_search_gaze(elapsed);
                    (gx * keep, gy * keep)
                }
                ScanState::Missed | ScanState::Idle => (0.0, 0.0),
            }
        } else {
            (0.0, 0.0)
        };

        let gaze_drift_x = if self.modality == ScanModality::Face
            && matches!(self.state, ScanState::Scanning | ScanState::Matched)
            && !ctx.reduced_motion
        {
            (face_gaze_vec.0 * PILL_GAZE_DRIFT_PX * unit)
                .clamp(-PILL_MAX_GAZE_DRIFT_PX * unit, PILL_MAX_GAZE_DRIFT_PX * unit)
        } else {
            0.0
        };
        let shake_x = self.miss_shake_px(unit, ctx.reduced_motion);
        let drop_dy = if ctx.reduced_motion {
            0.0
        } else {
            -PILL_DROP_TRAVEL_PX * unit * (1.0 - open)
        };

        let pop = match_pop_scale(check_raw, ctx.reduced_motion);
        let width_match = lerp(PILL_SEARCH_WIDTH_PX, PILL_MATCH_WIDTH_PX, converge);
        let active_w_px = if ctx.reduced_motion {
            width_match
        } else {
            lerp(width_match, PILL_MISS_WIDTH_PX, miss_pulse)
        };
        let pill_w = if ctx.reduced_motion {
            active_w_px * unit
        } else {
            lerp(PILL_CLOSED_SIZE_PX, active_w_px, open) * unit * pop
        };
        let pill_h = if ctx.reduced_motion {
            PILL_HEIGHT_PX * unit
        } else {
            lerp(PILL_CLOSED_SIZE_PX, PILL_HEIGHT_PX, open) * unit * pop
        };
        let pill_r = pill_h * 0.5;
        let draw_cx = layout.cx + gaze_drift_x + shake_x;
        let draw_cy = layout.cy + drop_dy;

        Some(PillFrameGeometry {
            draw_cx,
            draw_cy,
            pill_x: draw_cx - pill_w * 0.5,
            pill_y: draw_cy - pill_h * 0.5,
            pill_w,
            pill_h,
            pill_r,
            face_gaze_vec,
            shake_x,
            match_tint,
            miss_pulse,
            check_raw,
            elapsed,
            pill_alpha,
        })
    }

    fn draw_pill_capsule_and_rims(
        &self,
        pm: &mut PixmapMut<'_>,
        geom: &PillFrameGeometry,
        material: &PillMaterial,
        light_bg: f32,
        unit: f32,
        ctx: &PaintCtx<'_>,
    ) {
        let scale = ctx.scale;
        let shadow_alpha = lerp(DARK_SHADOW_ALPHA, LIGHT_SHADOW_ALPHA, light_bg) * geom.pill_alpha;
        paint::soft_shadow(
            pm,
            geom.pill_x,
            geom.pill_y,
            geom.pill_w,
            geom.pill_h,
            geom.pill_r,
            PILL_SHADOW_SPREAD_PX * unit,
            shadow_alpha,
        );

        let capsule = paint::rounded_rect(geom.pill_x, geom.pill_y, geom.pill_w, geom.pill_h, geom.pill_r);
        paint::fill(pm, &capsule, &paint::solid(material.fill, material.fill_alpha * geom.pill_alpha));

        let sheen_alpha = lerp(
            lerp(DARK_SHEEN_ALPHA, LIGHT_SHEEN_ALPHA, light_bg),
            MATCH_SHEEN_ALPHA,
            geom.match_tint,
        ) * geom.pill_alpha;
        if sheen_alpha > PILL_VISIBLE_EPSILON {
            let sheen = paint::linear(
                (geom.pill_x, geom.pill_y),
                (geom.pill_x, geom.pill_y + geom.pill_h * GLASS_SHEEN_HEIGHT_RATIO),
                paint::skia(neutral_light(), sheen_alpha),
                paint::skia(neutral_light(), 0.0),
            );
            paint::fill(pm, &capsule, &sheen);
        }

        let dark_rim_w = (DARK_RIM_WIDTH_PX * scale).max(MIN_STROKE_PX);
        let light_rim_w = (LIGHT_HAIRLINE_WIDTH_PX * scale).max(MIN_STROKE_PX);
        let base_rim_scale = (1.0 - geom.match_tint).clamp(0.0, 1.0) * (1.0 - geom.miss_pulse).clamp(0.0, 1.0);
        if base_rim_scale > ACTIVE_EPSILON {
            let dark_weight = (1.0 - light_bg) * base_rim_scale * geom.pill_alpha;
            if dark_weight > ACTIVE_EPSILON {
                paint::glass_rim(
                    pm,
                    &capsule,
                    geom.pill_x,
                    geom.pill_y,
                    geom.pill_w,
                    geom.pill_h,
                    ctx.palette.specular_rim_light,
                    ctx.palette.specular_rim_shadow,
                    DARK_RIM_INTENSITY * dark_weight,
                    dark_rim_w,
                );
            }
            let light_weight = light_bg * base_rim_scale * geom.pill_alpha;
            if light_weight > ACTIVE_EPSILON {
                let hairline_ink = contrast_ink(material.effective_bg, ctx.palette.on_surface, ctx.palette);
                paint::stroke(
                    pm,
                    &capsule,
                    &paint::solid(hairline_ink, LIGHT_HAIRLINE_ALPHA * light_weight),
                    light_rim_w,
                );
            }
        }

        if geom.match_tint > ACTIVE_EPSILON {
            let emerald_light = ctx.palette.success_emerald.mix(neutral_light(), MATCH_RIM_LIGHT_MIX);
            paint::glass_rim(
                pm,
                &capsule,
                geom.pill_x,
                geom.pill_y,
                geom.pill_w,
                geom.pill_h,
                emerald_light,
                ctx.palette.success_emerald,
                MATCH_RIM_ALPHA * geom.match_tint * geom.pill_alpha,
                dark_rim_w,
            );
        }
        if geom.miss_pulse > ACTIVE_EPSILON {
            paint::stroke(
                pm,
                &capsule,
                &paint::solid(ctx.palette.urgent_coral, MISS_RIM_ALPHA * geom.miss_pulse * geom.pill_alpha),
                dark_rim_w,
            );
        }

        if self.state == ScanState::Scanning && !ctx.reduced_motion {
            draw_top_rim_glint(
                pm,
                (geom.pill_x, geom.pill_y, geom.pill_w, geom.pill_h, geom.pill_r),
                geom.elapsed,
                light_bg,
                geom.pill_alpha,
                scale,
            );
        }
    }

    fn draw_pill_glyph(
        &self,
        pm: &mut PixmapMut<'_>,
        geom: &PillFrameGeometry,
        material: &PillMaterial,
        unit: f32,
        ctx: &PaintCtx<'_>,
    ) {
        let unit_r = geom.pill_h * GLYPH_RADIUS_RATIO;
        let glyph_miss_dx = if unit_r > 0.0 {
            geom.shake_x * (MISS_GLYPH_PARALLAX - 1.0) / unit_r
        } else {
            0.0
        };
        let check_w = (PILL_CHECK_STROKE_PX * unit).max(MIN_STROKE_PX);

        if geom.check_raw >= CONVERGE_JOIN_THRESHOLD {
            draw_joined_checkmark(
                pm,
                (geom.draw_cx, geom.draw_cy),
                unit_r,
                check_w,
                material.ink,
                geom.pill_alpha,
            );
            return;
        }

        let source = self.modality_strokes(
            geom.face_gaze_vec,
            glyph_miss_dx,
            geom.elapsed,
            unit,
            ctx.reduced_motion,
        );
        let targets = checkmark_target_strokes();

        for i in 0..3 {
            let t = if geom.check_raw > 0.0 {
                let s = CONVERGE_STAGGER[i];
                let u = ((geom.check_raw - s) / (1.0 - s)).clamp(0.0, 1.0);
                ease_out_cubic(u)
            } else {
                0.0
            };
            let live_stroke = CubicStroke::lerp(source.strokes[i], targets[i], t);
            let live_width = lerp(source.widths[i], check_w, t).max(MIN_STROKE_PX);
            let live_alpha = lerp(source.alphas[i], 1.0, t) * geom.pill_alpha;
            stroke_cubic(
                pm,
                live_stroke,
                (geom.draw_cx, geom.draw_cy),
                unit_r,
                live_width,
                material.ink,
                live_alpha,
            );
        }
    }

    /// Paints a quiet breathing optical dot and subtle ring inside a trailing
    /// password badge while the floating pill owns the focal biometric
    /// choreography. During `Matched`, dissolves smoothly via
    /// [`QUIET_DOT_DISSOLVE_RATE`] so callers can paint a single progressive
    /// checkmark cleanly over it.
    pub(super) fn draw_quiet_badge_dot(
        &self,
        pm: &mut PixmapMut<'_>,
        center: (f32, f32),
        radius: f32,
        ink: Color,
        ctx: &PaintCtx<'_>,
    ) {
        if !radius.is_finite()
            || radius <= 0.0
            || !center.0.is_finite()
            || !center.1.is_finite()
            || !ctx.is_valid()
        {
            return;
        }
        let open = self.open();
        if open <= ACTIVE_EPSILON {
            return;
        }
        let (cx, cy) = center;
        let base_alpha = ctx.alpha.clamp(0.0, 1.0) * open;
        let dot_alpha = if self.state == ScanState::Matched {
            base_alpha * (1.0 - self.check_progress() * QUIET_DOT_DISSOLVE_RATE).clamp(0.0, 1.0)
        } else {
            base_alpha
        };
        if dot_alpha <= ACTIVE_EPSILON {
            return;
        }
        let breathe = if matches!(self.state, ScanState::Scanning | ScanState::Matched)
            && !ctx.reduced_motion
        {
            1.0 + QUIET_BREATHE_AMP * (self.elapsed_secs() * QUIET_BREATHE_RAD_PER_SEC).sin()
        } else {
            1.0
        };
        let dot_r = (radius * QUIET_DOT_RATIO * breathe).max(QUIET_DOT_MIN_PX * ctx.scale);
        paint::fill(pm, &paint::circle(cx, cy, dot_r), &paint::solid(ink, dot_alpha * QUIET_DOT_ALPHA));
        paint::stroke(
            pm,
            &paint::circle(cx, cy, radius * QUIET_RING_RATIO),
            &paint::solid(ink, dot_alpha * QUIET_RING_ALPHA),
            (QUIET_RING_STROKE_PX * ctx.scale).max(MIN_STROKE_PX),
        );
    }

    fn miss_shake_px(&self, unit: f32, reduced_motion: bool) -> f32 {
        if self.state != ScanState::Missed || reduced_motion {
            return 0.0;
        }
        let mt = self.miss_elapsed_secs();
        let wave = (mt * MISS_SHAKE_RAD_PER_SEC).sin() * (-mt * MISS_SHAKE_DECAY).exp();
        (wave * MISS_SHAKE_RAW_AMP_PX * unit).clamp(-PILL_MAX_SHAKE_PX * unit, PILL_MAX_SHAKE_PX * unit)
    }

    fn modality_strokes(
        &self,
        face_gaze: (f32, f32),
        miss_dx: f32,
        elapsed: f32,
        unit: f32,
        reduced_motion: bool,
    ) -> ModalityStrokes {
        match self.modality {
            ScanModality::Face => self.face_strokes(face_gaze, miss_dx, elapsed, unit, reduced_motion),
            ScanModality::Fingerprint => self.fingerprint_strokes(miss_dx, elapsed, unit, reduced_motion),
            ScanModality::SecurityKey => self.security_key_strokes(miss_dx, elapsed, unit, reduced_motion),
            ScanModality::Generic => self.generic_strokes(miss_dx, elapsed, unit, reduced_motion),
        }
    }

    fn face_strokes(
        &self,
        (gx, gy): (f32, f32),
        miss_dx: f32,
        elapsed: f32,
        unit: f32,
        reduced_motion: bool,
    ) -> ModalityStrokes {
        let smile = self.smile();
        let blink = if !reduced_motion {
            match self.state {
                ScanState::Scanning => face_blink(elapsed),
                ScanState::Matched => lerp(
                    face_blink(elapsed),
                    1.0,
                    smoothstep(0.0, FACE_MATCH_RECENTER_SMILE, smile),
                ),
                ScanState::Missed | ScanState::Idle => 1.0,
            }
        } else {
            1.0
        };
        let miss_narrow = if self.state == ScanState::Missed { self.miss_pulse() } else { 0.0 };

        let eye_dx = gx * FACE_EYE_GAZE_X + miss_dx;
        let eye_dy = gy * FACE_EYE_GAZE_Y;
        let mut eyes = [CubicStroke::line((0.0, 0.0), (0.0, 0.0)); 2];

        for (idx, sx) in [-1.0f32, 1.0].into_iter().enumerate() {
            let far = (sx * gx).max(0.0);
            let near = (-sx * gx).max(0.0);
            let ex = sx * FACE_EYE_BASE_X * (1.0 - FACE_EYE_FORESHORTEN_X * far) + eye_dx;
            let ey = FACE_EYE_BASE_Y + eye_dy;
            let depth_h = 1.0 - FACE_EYE_FAR_HEIGHT_DROP * far + FACE_EYE_NEAR_HEIGHT_BOOST * near;
            let hh = FACE_EYE_HALF_HEIGHT * depth_h * blink;

            let scan_eye = if idx == 0 {
                CubicStroke::line((ex, ey - hh), (ex, ey + hh))
            } else {
                CubicStroke::line((ex, ey + hh), (ex, ey - hh))
            };
            let miss_eye = CubicStroke::quad(
                (ex - FACE_EYE_MISS_SQUINT_WIDTH, ey),
                (ex, ey - FACE_EYE_HALF_HEIGHT * FACE_EYE_MISS_SQUINT_HEIGHT),
                (ex + FACE_EYE_MISS_SQUINT_WIDTH, ey),
            );
            let joy_eye = CubicStroke::quad(
                (ex - FACE_CRESCENT_HALF_W, ey + FACE_CRESCENT_ARCH * FACE_CRESCENT_END_DROP),
                (ex, ey - FACE_CRESCENT_ARCH),
                (ex + FACE_CRESCENT_HALF_W, ey + FACE_CRESCENT_ARCH * FACE_CRESCENT_END_DROP),
            );
            let base_eye = CubicStroke::lerp(scan_eye, miss_eye, miss_narrow);
            eyes[idx] = CubicStroke::lerp(base_eye, joy_eye, smile);
        }

        let mx = gx * FACE_MOUTH_GAZE_X + miss_dx;
        let my = FACE_MOUTH_BASE_Y + gy * FACE_MOUTH_GAZE_Y;
        let mouth_quad = |(hw, end_dy, ctrl_dy): (f32, f32, f32)| {
            CubicStroke::quad((mx - hw, my + end_dy), (mx, my + ctrl_dy), (mx + hw, my + end_dy))
        };
        let calm_mouth = mouth_quad(FACE_CALM_MOUTH);
        let miss_mouth = mouth_quad(FACE_MISS_MOUTH);
        let joy_mouth = mouth_quad(FACE_JOY_MOUTH);
        let base_mouth = CubicStroke::lerp(calm_mouth, miss_mouth, miss_narrow);
        let mouth = CubicStroke::lerp(base_mouth, joy_mouth, smile);

        let eye_w = (FACE_EYE_STROKE_PX * unit).max(MIN_STROKE_PX);
        let mouth_w = (FACE_MOUTH_STROKE_PX * unit).max(MIN_STROKE_PX);
        ModalityStrokes {
            strokes: [eyes[0], eyes[1], mouth],
            widths: [eye_w, eye_w, mouth_w],
            alphas: [1.0, 1.0, FACE_MOUTH_ALPHA],
        }
    }

    fn fingerprint_strokes(
        &self,
        miss_dx: f32,
        elapsed: f32,
        unit: f32,
        reduced_motion: bool,
    ) -> ModalityStrokes {
        let base_w = (FINGERPRINT_STROKE_PX * unit).max(MIN_STROKE_PX);
        let ridges = std::array::from_fn(|i| CubicStroke::from_shifted_points(FINGERPRINT_RIDGES[i], miss_dx));

        let mut alphas = [FINGERPRINT_REDUCED_ALPHA; 3];
        let mut widths = [base_w; 3];
        if matches!(self.state, ScanState::Scanning | ScanState::Matched) && !reduced_motion {
            for i in 0..3 {
                let ridge_order = (2 - i) as f32;
                let phase = (elapsed / FINGERPRINT_WAVE_PERIOD_SECS - ridge_order * FINGERPRINT_WAVE_PHASE_STEP).rem_euclid(1.0);
                let pulse = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
                alphas[i] = FINGERPRINT_WAVE_BASE_ALPHA + FINGERPRINT_WAVE_BOOST_ALPHA * pulse;
                widths[i] = base_w * (FINGERPRINT_PULSE_WIDTH_MIN + FINGERPRINT_PULSE_WIDTH_BOOST * pulse);
            }
        }
        ModalityStrokes { strokes: ridges, widths, alphas }
    }

    fn security_key_strokes(
        &self,
        miss_dx: f32,
        elapsed: f32,
        unit: f32,
        reduced_motion: bool,
    ) -> ModalityStrokes {
        let base_w = (SECURITY_KEY_STROKE_PX * unit).max(MIN_STROKE_PX);
        let (inner_shift, outer_shift, inner_alpha, outer_alpha) = if matches!(self.state, ScanState::Scanning | ScanState::Matched) && !reduced_motion {
            let p1 = (elapsed / SECURITY_KEY_PULSE_PERIOD_SECS).rem_euclid(1.0);
            let p2 = (elapsed / SECURITY_KEY_PULSE_PERIOD_SECS - SECURITY_KEY_WAVE_PHASE_STEP).rem_euclid(1.0);
            let w1 = (std::f32::consts::PI * p1).sin();
            let w2 = (std::f32::consts::PI * p2).sin();
            (
                w1 * SECURITY_KEY_WAVE_SHIFT_X,
                w2 * SECURITY_KEY_WAVE_SHIFT_X,
                SECURITY_KEY_WAVE_BASE_ALPHA + SECURITY_KEY_WAVE_BOOST_ALPHA * w1,
                SECURITY_KEY_WAVE_BASE_ALPHA + SECURITY_KEY_WAVE_BOOST_ALPHA * w2,
            )
        } else {
            (0.0, 0.0, SECURITY_KEY_STATIC_INNER_ALPHA, SECURITY_KEY_STATIC_OUTER_ALPHA)
        };

        let key_cap = CubicStroke::from_shifted_points(SECURITY_KEY_CAP, miss_dx);
        let inner_arc = CubicStroke::from_shifted_points(SECURITY_KEY_INNER_ARC, miss_dx + inner_shift);
        let outer_arc = CubicStroke::from_shifted_points(SECURITY_KEY_OUTER_ARC, miss_dx + outer_shift);

        ModalityStrokes {
            strokes: [key_cap, inner_arc, outer_arc],
            widths: [base_w, base_w * SECURITY_KEY_INNER_WIDTH_RATIO, base_w * SECURITY_KEY_OUTER_WIDTH_RATIO],
            alphas: [1.0, inner_alpha, outer_alpha],
        }
    }

    fn generic_strokes(
        &self,
        miss_dx: f32,
        elapsed: f32,
        unit: f32,
        reduced_motion: bool,
    ) -> ModalityStrokes {
        let base_w = (GENERIC_STROKE_PX * unit).max(MIN_STROKE_PX);
        let active_motion = matches!(self.state, ScanState::Scanning | ScanState::Matched) && !reduced_motion;
        let theta = if active_motion {
            elapsed * GENERIC_ORBIT_RAD_PER_SEC
        } else {
            0.0
        };
        let breathe = if active_motion {
            1.0 + GENERIC_BREATHE_AMP * (elapsed * GENERIC_BREATHE_RAD_PER_SEC).sin()
        } else {
            1.0
        };
        let r = GENERIC_ORBIT_RADIUS * breathe;
        let step = std::f32::consts::TAU / 3.0;
        let mut strokes = [CubicStroke::line((0.0, 0.0), (0.0, 0.0)); 3];
        let mut alphas = [GENERIC_STATIC_ALPHA; 3];
        for i in 0..3 {
            let a0 = theta + i as f32 * step;
            let a1 = a0 + GENERIC_ARC_SPAN_RAD;
            strokes[i] = CubicStroke::circular_arc((miss_dx, 0.0), r, a0, a1);
            if active_motion {
                let pulse = 0.5 + 0.5 * (elapsed * GENERIC_BREATHE_RAD_PER_SEC + i as f32 * step).sin();
                alphas[i] = GENERIC_ARC_BASE_ALPHA + GENERIC_ARC_BOOST_ALPHA * pulse;
            }
        }
        ModalityStrokes { strokes, widths: [base_w; 3], alphas }
    }
}

// ───────────────────── Adaptive Backdrop & Glass Material ─────────────────────

struct PillFrameGeometry {
    draw_cx: f32,
    draw_cy: f32,
    pill_x: f32,
    pill_y: f32,
    pill_w: f32,
    pill_h: f32,
    pill_r: f32,
    face_gaze_vec: (f32, f32),
    shake_x: f32,
    match_tint: f32,
    miss_pulse: f32,
    check_raw: f32,
    elapsed: f32,
    pill_alpha: f32,
}

struct PillMaterial {
    fill: Color,
    fill_alpha: f32,
    effective_bg: Color,
    ink: Color,
}

/// Samples a deterministic 5x3 sparse grid inside the pill's resting rectangle
/// directly from `pm`, demultiplying premultiplied pixels with zero allocations.
fn sample_backdrop_behind_pill(pm: &PixmapMut<'_>, layout: PillLayout, palette: &MandaraPalette) -> (Color, f32) {
    let width = pm.width();
    let height = pm.height();
    if width == 0 || height == 0 || !layout.is_valid() {
        let fallback = palette.surface_dim;
        return (fallback, srgb_luma(fallback));
    }

    let view = pm.as_ref();
    let half_w = PILL_SEARCH_WIDTH_PX * layout.unit * 0.5;
    let half_h = PILL_HEIGHT_PX * layout.unit * 0.5;
    let mut sum_r = 0.0f32;
    let mut sum_g = 0.0f32;
    let mut sum_b = 0.0f32;
    let mut count = 0u32;

    for &ny in &BACKDROP_SAMPLE_Y {
        let sy = layout.cy + ny * half_h;
        if !sy.is_finite() || sy < 0.0 {
            continue;
        }
        let py = sy.round() as u32;
        if py >= height {
            continue;
        }
        for &nx in &BACKDROP_SAMPLE_X {
            let sx = layout.cx + nx * half_w;
            if !sx.is_finite() || sx < 0.0 {
                continue;
            }
            let px = sx.round() as u32;
            if px >= width {
                continue;
            }
            let Some(pixel) = view.pixel(px, py) else { continue };
            let a = pixel.alpha();
            if a == 0 {
                continue;
            }
            let af = a as f32 / 255.0;
            sum_r += (pixel.red() as f32 / 255.0 / af).clamp(0.0, 1.0);
            sum_g += (pixel.green() as f32 / 255.0 / af).clamp(0.0, 1.0);
            sum_b += (pixel.blue() as f32 / 255.0 / af).clamp(0.0, 1.0);
            count += 1;
        }
    }

    if count == 0 {
        let fallback = palette.surface_dim;
        return (fallback, srgb_luma(fallback));
    }

    let inv = 1.0 / count as f32;
    let r = (sum_r * inv).clamp(0.0, 1.0);
    let g = (sum_g * inv).clamp(0.0, 1.0);
    let b = (sum_b * inv).clamp(0.0, 1.0);
    let color = Color::from_rgba8(
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        u8::MAX,
    );
    let luma = (LUMA_R * r + LUMA_G * g + LUMA_B * b).clamp(0.0, 1.0);
    (color, luma)
}

fn compute_pill_material(
    bg_sample: Color,
    light_bg: f32,
    palette: &MandaraPalette,
    match_tint: f32,
    miss_pulse: f32,
    is_matched: bool,
) -> PillMaterial {
    let light_surface = if srgb_luma(palette.surface_container_high) >= LIGHT_PALETTE_LUMA_THRESHOLD {
        palette.surface_container_high
    } else {
        frosted_light_base().mix(palette.surface_container_high, LIGHT_FALLBACK_THEME_MIX)
    };
    let light_glass = tint_over(light_surface, bg_sample, LIGHT_GLASS_BG_HARMONY);

    let dark_surface = if srgb_luma(palette.surface_container) <= DARK_PALETTE_LUMA_THRESHOLD {
        palette.surface_container.mix(palette.surface_dim, DARK_GLASS_DIM_MIX)
    } else {
        frosted_dark_base().mix(palette.surface_container, DARK_FALLBACK_THEME_MIX)
    };
    let dark_glass = tint_over(dark_surface, bg_sample, DARK_GLASS_BG_HARMONY);

    let adaptive_fill = tint_over(dark_glass, light_glass, light_bg);
    let adaptive_alpha = lerp(DARK_GLASS_FILL_ALPHA, LIGHT_GLASS_FILL_ALPHA, light_bg);

    let (fill, fill_alpha) = if is_matched || match_tint > ACTIVE_EPSILON {
        (
            mix_match_color(adaptive_fill, palette, match_tint),
            lerp(adaptive_alpha, 1.0, match_tint),
        )
    } else if miss_pulse > ACTIVE_EPSILON {
        (
            tint_over(adaptive_fill, palette.urgent_coral, miss_pulse * MISS_PILL_TINT),
            adaptive_alpha,
        )
    } else {
        (adaptive_fill, adaptive_alpha)
    };

    let effective_bg = tint_over(bg_sample, fill, fill_alpha);
    let idle_ink = contrast_ink(effective_bg, palette.on_surface, palette);
    let ink = if is_matched || match_tint > ACTIVE_EPSILON {
        match_ink(effective_bg, idle_ink, palette, match_tint)
    } else {
        idle_ink
    };

    PillMaterial { fill, fill_alpha, effective_bg, ink }
}

/// Paints a subtle traveling specular glint along the top contour of the pill.
fn draw_top_rim_glint(
    pm: &mut PixmapMut<'_>,
    (x, y, w, h, r): (f32, f32, f32, f32, f32),
    elapsed: f32,
    light_bg: f32,
    pill_alpha: f32,
    scale: f32,
) {
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || w <= 2.0 || h <= 2.0 {
        return;
    }
    let phase = (elapsed / GLINT_SWEEP_PERIOD_SECS).rem_euclid(1.0);
    let center = phase;
    let envelope = (std::f32::consts::PI * phase).sin();
    let peak_alpha = lerp(GLINT_DARK_ALPHA, GLINT_LIGHT_ALPHA, light_bg) * envelope * pill_alpha;
    if peak_alpha <= PILL_VISIBLE_EPSILON {
        return;
    }

    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = r * BEZIER_CIRCLE_K;
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    let Some(path) = pb.finish() else { return };

    let s0 = (center - GLINT_BAND_HALF_WIDTH).clamp(0.0, 1.0);
    let s1 = center.clamp(s0, 1.0);
    let s2 = (center + GLINT_BAND_HALF_WIDTH).clamp(s1, 1.0);
    let white = neutral_light();
    let transparent = paint::skia(white, 0.0);
    let peak = paint::skia(white, peak_alpha);
    let Some(shader) = LinearGradient::new(
        Point::from_xy(x, y),
        Point::from_xy(x + w, y),
        vec![
            GradientStop::new(s0, transparent),
            GradientStop::new(s1, peak),
            GradientStop::new(s2, transparent),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
    pm.stroke_path(
        &path,
        &paint,
        &round_stroke((GLINT_STROKE_PX * scale).max(MIN_STROKE_PX)),
        Transform::identity(),
        None,
    );
}

// ───────────────────── 3-Stroke Liquid Cubic Bezier Engine ─────────────────────

#[derive(Copy, Clone, Debug)]
struct CubicStroke {
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
}

impl CubicStroke {
    fn from_shifted_points(pts: [(f32, f32); 4], dx: f32) -> Self {
        Self {
            p0: (pts[0].0 + dx, pts[0].1),
            p1: (pts[1].0 + dx, pts[1].1),
            p2: (pts[2].0 + dx, pts[2].1),
            p3: (pts[3].0 + dx, pts[3].1),
        }
    }

    fn line(a: (f32, f32), b: (f32, f32)) -> Self {
        Self { p0: a, p1: lerp_pt(a, b, 1.0 / 3.0), p2: lerp_pt(a, b, 2.0 / 3.0), p3: b }
    }

    fn quad(p0: (f32, f32), q: (f32, f32), p2: (f32, f32)) -> Self {
        let c1 = ((p0.0 + 2.0 * q.0) / 3.0, (p0.1 + 2.0 * q.1) / 3.0);
        let c2 = ((p2.0 + 2.0 * q.0) / 3.0, (p2.1 + 2.0 * q.1) / 3.0);
        Self { p0, p1: c1, p2: c2, p3: p2 }
    }

    fn circular_arc((cx, cy): (f32, f32), r: f32, a0: f32, a1: f32) -> Self {
        let delta = a1 - a0;
        let k = (4.0 / 3.0) * (delta * 0.25).tan();
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let p0 = (cx + r * c0, cy + r * s0);
        let p3 = (cx + r * c1, cy + r * s1);
        let p1 = (p0.0 - k * r * s0, p0.1 + k * r * c0);
        let p2 = (p3.0 + k * r * s1, p3.1 - k * r * c1);
        Self { p0, p1, p2, p3 }
    }

    fn lerp(a: Self, b: Self, t: f32) -> Self {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        Self {
            p0: lerp_pt(a.p0, b.p0, t),
            p1: lerp_pt(a.p1, b.p1, t),
            p2: lerp_pt(a.p2, b.p2, t),
            p3: lerp_pt(a.p3, b.p3, t),
        }
    }
}

struct ModalityStrokes {
    strokes: [CubicStroke; 3],
    widths: [f32; 3],
    alphas: [f32; 3],
}

fn checkmark_target_strokes() -> [CubicStroke; 3] {
    [
        CubicStroke::line(CHECK_A, CHECK_B),
        CubicStroke::line(CHECK_M, CHECK_C),
        CubicStroke::line(CHECK_B, CHECK_M),
    ]
}

fn stroke_cubic(
    pm: &mut PixmapMut<'_>,
    stroke: CubicStroke,
    (cx, cy): (f32, f32),
    unit_r: f32,
    width: f32,
    color: Color,
    alpha: f32,
) {
    if !cx.is_finite()
        || !cy.is_finite()
        || !unit_r.is_finite()
        || unit_r <= 0.0
        || !width.is_finite()
        || width <= 0.0
        || !alpha.is_finite()
        || alpha <= PILL_VISIBLE_EPSILON
    {
        return;
    }
    let map = |(nx, ny): (f32, f32)| (cx + nx * unit_r, cy + ny * unit_r);
    let (p0, p1, p2, p3) = (map(stroke.p0), map(stroke.p1), map(stroke.p2), map(stroke.p3));
    if !p0.0.is_finite()
        || !p0.1.is_finite()
        || !p1.0.is_finite()
        || !p1.1.is_finite()
        || !p2.0.is_finite()
        || !p2.1.is_finite()
        || !p3.0.is_finite()
        || !p3.1.is_finite()
    {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(p0.0, p0.1);
    pb.cubic_to(p1.0, p1.1, p2.0, p2.1, p3.0, p3.1);
    if let Some(path) = pb.finish() {
        pm.stroke_path(
            &path,
            &paint::solid(color, alpha.clamp(0.0, 1.0)),
            &round_stroke(width),
            Transform::identity(),
            None,
        );
    }
}

fn draw_joined_checkmark(
    pm: &mut PixmapMut<'_>,
    (cx, cy): (f32, f32),
    unit_r: f32,
    width: f32,
    color: Color,
    alpha: f32,
) {
    if !cx.is_finite()
        || !cy.is_finite()
        || !unit_r.is_finite()
        || unit_r <= 0.0
        || !width.is_finite()
        || width <= 0.0
        || !alpha.is_finite()
        || alpha <= PILL_VISIBLE_EPSILON
    {
        return;
    }
    let map = |(nx, ny): (f32, f32)| (cx + nx * unit_r, cy + ny * unit_r);
    let (a, b, c) = (map(CHECK_A), map(CHECK_B), map(CHECK_C));
    let mut pb = PathBuilder::new();
    pb.move_to(a.0, a.1);
    pb.line_to(b.0, b.1);
    pb.line_to(c.0, c.1);
    if let Some(path) = pb.finish() {
        pm.stroke_path(
            &path,
            &paint::solid(color, alpha.clamp(0.0, 1.0)),
            &round_stroke(width),
            Transform::identity(),
            None,
        );
    }
}

// ───────────────────── Math & Choreography Helpers ─────────────────────

fn round_stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

fn lerp_pt(a: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    (lerp(a.0, b.0, t), lerp(a.1, b.1, t))
}

fn ease_out_cubic(t: f32) -> f32 {
    if !t.is_finite() {
        return 0.0;
    }
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Cubic Hermite smoothstep mapping `x` from `[edge0, edge1]` to `[0, 1]`.
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if !edge0.is_finite() || !edge1.is_finite() || x.is_nan() {
        return 0.0;
    }
    let span = edge1 - edge0;
    if !span.is_finite() || span <= f32::EPSILON {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / span).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Quintic C2 smoothstep with zero first and second derivatives at endpoints.
fn smootherstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if !edge0.is_finite() || !edge1.is_finite() || x.is_nan() {
        return 0.0;
    }
    let span = edge1 - edge0;
    if !span.is_finite() || span <= f32::EPSILON {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / span).clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Celebratory micro-pop scale peaking at `1.06x` near `check approx 0.72` and
/// settling cleanly to `1.0x` at both endpoints and under reduced motion.
fn match_pop_scale(check: f32, reduced_motion: bool) -> f32 {
    if reduced_motion || !check.is_finite() || check <= 0.0 || check >= 1.0 {
        return 1.0;
    }
    let skewed = check.powf(PILL_MATCH_POP_EXPONENT);
    1.0 + PILL_MATCH_POP_AMPLITUDE * (std::f32::consts::PI * skewed).sin()
}

/// Natural attentive Face gaze loop over [`FACE_GAZE_PERIOD_SECS`] (2.4 s):
/// center-up -> left dwell -> right dwell -> center-up dwell.
fn face_search_gaze(elapsed: f32) -> (f32, f32) {
    if !elapsed.is_finite() || elapsed <= 0.0 {
        return (0.0, FACE_GAZE_CENTER_Y);
    }
    let u = (elapsed % FACE_GAZE_PERIOD_SECS) / FACE_GAZE_PERIOD_SECS;
    let (gx, gy) = if u < FACE_GAZE_TO_LEFT_END {
        let t = smootherstep(0.0, FACE_GAZE_TO_LEFT_END, u);
        (lerp(0.0, -FACE_GAZE_SIDE_X, t), lerp(FACE_GAZE_CENTER_Y, FACE_GAZE_LEFT_Y, t))
    } else if u < FACE_GAZE_LEFT_HOLD_END {
        (-FACE_GAZE_SIDE_X, FACE_GAZE_LEFT_Y)
    } else if u < FACE_GAZE_TO_RIGHT_END {
        let t = smootherstep(FACE_GAZE_LEFT_HOLD_END, FACE_GAZE_TO_RIGHT_END, u);
        (lerp(-FACE_GAZE_SIDE_X, FACE_GAZE_SIDE_X, t), lerp(FACE_GAZE_LEFT_Y, FACE_GAZE_RIGHT_Y, t))
    } else if u < FACE_GAZE_RIGHT_HOLD_END {
        (FACE_GAZE_SIDE_X, FACE_GAZE_RIGHT_Y)
    } else if u < FACE_GAZE_TO_CENTER_END {
        let t = smootherstep(FACE_GAZE_RIGHT_HOLD_END, FACE_GAZE_TO_CENTER_END, u);
        (lerp(FACE_GAZE_SIDE_X, 0.0, t), lerp(FACE_GAZE_RIGHT_Y, FACE_GAZE_RETURN_Y, t))
    } else {
        let t = smootherstep(FACE_GAZE_TO_CENTER_END, 1.0, u);
        (0.0, lerp(FACE_GAZE_RETURN_Y, FACE_GAZE_CENTER_Y, t))
    };
    (gx.clamp(-1.0, 1.0), gy.clamp(-1.0, 1.0))
}

/// Natural periodic micro-blink vertical eye height factor in
/// `[FACE_BLINK_MIN_HEIGHT, 1.0]` (`115 ms` sinusoidal dip once per 2.4 s cycle).
fn face_blink(elapsed: f32) -> f32 {
    if !elapsed.is_finite() || elapsed < 0.0 {
        return 1.0;
    }
    let phase = elapsed % FACE_GAZE_PERIOD_SECS;
    let blink_end = FACE_BLINK_START_SECS + FACE_BLINK_DURATION_SECS;
    if phase >= FACE_BLINK_START_SECS && phase < blink_end {
        let u = ((phase - FACE_BLINK_START_SECS) / FACE_BLINK_DURATION_SECS).clamp(0.0, 1.0);
        let dip = (std::f32::consts::PI * u).sin();
        (1.0 - (1.0 - FACE_BLINK_MIN_HEIGHT) * dip).clamp(FACE_BLINK_MIN_HEIGHT, 1.0)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::desktop::LockDesign;
    use tiny_skia::Pixmap;

    fn non_empty_pixels(pm: &Pixmap) -> usize {
        pm.pixels().iter().filter(|p| p.alpha() > 0).count()
    }

    fn filled_pixmap(width: u32, height: u32, rgba: [u8; 4]) -> Pixmap {
        let mut pm = Pixmap::new(width, height).unwrap();
        let c = tiny_skia::Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
        pm.fill(c);
        pm
    }

    fn design_palette(design: LockDesign, dark: bool) -> MandaraPalette {
        if let Some(tokens) = design.tokens()
            && let Some(theme) = mandara_theme::catalog::find(tokens.preset)
        {
            let mut p = theme.palette(!tokens.light);
            if let Ok(accent) = Color::from_hex(tokens.accent) {
                p.primary = accent;
                p.rederive_accents();
            }
            if design == LockDesign::Meridian {
                p.on_surface_variant = p.on_surface;
            }
            return p;
        }
        mandara_theme::engine::default_palette(dark)
    }

    fn pixel_diff_outside_rect(before: &Pixmap, after: &Pixmap, rect: DamageRect) -> Option<(u32, u32)> {
        let w = before.width();
        let h = before.height();
        let x1 = rect.x.saturating_add(rect.width);
        let y1 = rect.y.saturating_add(rect.height);
        for y in 0..h {
            for x in 0..w {
                let inside = !rect.is_empty() && x >= rect.x && x < x1 && y >= rect.y && y < y1;
                if !inside && before.pixel(x, y) != after.pixel(x, y) {
                    return Some((x, y));
                }
            }
        }
        None
    }

    #[test]
    fn critical_springs_are_critically_damped_and_converge_within_match_holds() {
        assert!((OUTCOME_SPRING.damping_ratio() - 1.0).abs() < 1e-4);
        assert!((CHECK_SPRING.damping_ratio() - 1.0).abs() < 1e-4);
        assert!((MISS_RETRACT_SPRING.damping_ratio() - 1.0).abs() < 1e-4);

        let t0 = Instant::now();
        let scale = mandara_core::spring::time_scale();
        for (modality, expected_base_hold) in [
            (ScanModality::Face, FACE_MATCH_HOLD),
            (ScanModality::Fingerprint, MATCH_HOLD),
            (ScanModality::SecurityKey, MATCH_HOLD),
            (ScanModality::Generic, MATCH_HOLD),
        ] {
            let mut scan = ScanIndicator::new();
            scan.begin_scan(modality, false);
            scan.open.snap_to(1.0);
            scan.succeed(t0, false);
            let hold_end = t0 + scale_duration(expected_base_hold, scale);
            let mut now = t0;
            while now < hold_end {
                let next = (now + Duration::from_millis(8)).min(hold_end);
                let dt = next.saturating_duration_since(now).as_secs_f32();
                now = next;
                scan.step(dt, now, false);
            }
            let remaining = 1.0 - scan.match_tint();
            assert!(
                remaining < 0.03,
                "{modality:?}: 1 - match_tint = {remaining:.4} >= 0.03 at {expected_base_hold:?}"
            );
            assert!(
                scan.check_progress() >= 0.90,
                "{modality:?}: check_progress = {:.4} < 0.90 at {expected_base_hold:?}",
                scan.check_progress()
            );
        }
    }

    #[test]
    fn infer_modality_from_message_classifies_all_modalities_and_avoids_false_positives() {
        for msg in [
            "Look at the camera",
            "Identifying face...",
            "Facial recognition active",
            "Howdy: looking for a face",
            "Gaze infrared capture",
            "Checking webcam",
        ] {
            assert_eq!(infer_modality_from_message(msg), Some(ScanModality::Face), "msg={msg}");
        }

        for msg in [
            "Place your right index finger on the fingerprint reader",
            "Touch the sensor",
            "Please touch   sensor to continue",
            "Place your thumb now",
            "pam_fprintd waiting",
            "Swipe across the reader",
        ] {
            assert_eq!(infer_modality_from_message(msg), Some(ScanModality::Fingerprint), "msg={msg}");
        }

        for msg in [
            "Please touch the device.",
            "Touch your YubiKey",
            "Insert security key",
            "Waiting for FIDO2 token",
            "Verify FIDO passkey",
            "Touch the U2F hardware token",
            "Touch your key now",
            "Touch the key to confirm",
            "Insert hardware key",
        ] {
            assert_eq!(infer_modality_from_message(msg), Some(ScanModality::SecurityKey), "msg={msg}");
        }

        for msg in [
            "Interface unavailable",
            "Clean the surface",
            "Authenticator required",
            "Touch screen to wake",
            "Verifying...",
            "Warten auf Fingerabdruck...",
            "جاري التحقق من الهوية...",
            "認証中...",
        ] {
            assert_eq!(infer_modality_from_message(msg), None, "unexpected match for msg={msg}");
        }
    }

    #[test]
    fn match_hold_scales_inversely_with_motion_speed() {
        assert_eq!(match_hold_for_scale(1.0), MATCH_HOLD);
        assert_eq!(match_hold_for_scale(0.5), MATCH_HOLD * 2);
        assert_eq!(match_hold_for_scale(2.0), MATCH_HOLD / 2);
        assert_eq!(match_hold_for_scale(0.05), MATCH_HOLD * 4);
        assert_eq!(match_hold_for_scale(10.0), MATCH_HOLD / 4);
        assert_eq!(match_hold_for_scale(f32::NAN), MATCH_HOLD);
        assert_eq!(match_hold_for_modality(ScanModality::Face, 1.0), FACE_MATCH_HOLD);
        assert_eq!(match_hold_for_modality(ScanModality::Face, 2.0), FACE_MATCH_HOLD / 2);
        assert_eq!(match_hold_for_modality(ScanModality::Fingerprint, 1.0), MATCH_HOLD);
    }

    #[test]
    fn state_machine_transitions_holds_cancel_and_reset() {
        let t0 = Instant::now();
        let mut scan = ScanIndicator::new();
        assert_eq!(scan.state(), ScanState::Idle);
        assert!(!scan.is_active());
        assert!(!scan.is_pill_visible());

        // Idle -> Scanning -> Face 2-beat Matched -> hold finishes.
        scan.begin_scan(ScanModality::Face, false);
        assert_eq!(scan.state(), ScanState::Scanning);
        assert_eq!(scan.modality(), ScanModality::Face);
        assert!(scan.is_active());
        assert!(scan.is_pill_visible());
        let s1 = scan.step(0.016, t0 + Duration::from_millis(16), false);
        assert!(s1.animating);
        assert!(!s1.hold_just_finished);
        assert!(scan.open() > 0.0);

        let match_at = t0 + Duration::from_millis(160);
        scan.succeed(match_at, false);
        assert_eq!(scan.state(), ScanState::Matched);
        let scale = mandara_core::spring::time_scale();
        let beat = scale_duration(FACE_SMILE_BEAT, scale);
        let hold = scale_duration(FACE_MATCH_HOLD, scale);
        assert_eq!(scan.hold_deadline(), Some(match_at + hold));

        // Mid Beat 1: smile rises, check still 0.
        scan.step(0.04, match_at + beat / 2, false);
        assert!(scan.smile() > 0.45, "smile should bloom in Beat 1, got {}", scan.smile());
        assert_eq!(scan.check_progress(), 0.0, "check must wait for FACE_SMILE_BEAT");

        // Advance to end of FACE_MATCH_HOLD.
        let mut now = match_at + beat / 2;
        let hold_end = match_at + hold;
        let mut finished = false;
        while now < hold_end {
            let next = (now + Duration::from_millis(8)).min(hold_end);
            let dt = next.saturating_duration_since(now).as_secs_f32();
            now = next;
            finished |= scan.step(dt, now, false).hold_just_finished;
        }
        assert!(finished);
        assert_eq!(scan.hold_deadline(), None);
        assert!(scan.check_progress() >= 0.90);

        // Scanning -> Missed -> holds during MISS_SHAKE_HOLD -> settles to Idle.
        scan.begin_scan(ScanModality::Fingerprint, false);
        scan.open.snap_to(1.0);
        let miss_at = now;
        scan.miss(miss_at, false);
        assert_eq!(scan.state(), ScanState::Missed);
        assert_eq!(scan.miss_pulse(), 1.0);
        let miss_hold = scale_duration(MISS_SHAKE_HOLD, scale);
        let step_mid = scan.step(0.016, miss_at + miss_hold / 2, false);
        assert!(step_mid.animating);
        assert_eq!(scan.state(), ScanState::Missed);
        assert_eq!(scan.miss_pulse(), 1.0);

        let mut t = miss_at + miss_hold;
        for _ in 0..200 {
            t += Duration::from_millis(12);
            scan.step(0.012, t, false);
            if scan.state() == ScanState::Idle {
                break;
            }
        }
        assert_eq!(scan.state(), ScanState::Idle);
        assert_eq!(scan.open(), 0.0);
        assert_eq!(scan.miss_pulse(), 0.0);
        assert!(!scan.is_pill_visible());

        // Cancel & reset.
        scan.begin_scan(ScanModality::SecurityKey, false);
        scan.set_modality(ScanModality::Generic);
        assert_eq!(scan.modality(), ScanModality::Generic);
        scan.cancel(true);
        assert_eq!(scan.state(), ScanState::Idle);
        assert!(!scan.is_pill_visible());

        scan.begin_scan(ScanModality::Face, false);
        scan.open.snap_to(1.0);
        scan.reset();
        assert_eq!(scan.state(), ScanState::Idle);
        assert_eq!(scan.open(), 0.0);
        assert!(!scan.is_pill_visible());
    }

    #[test]
    fn reduced_motion_skips_holds_stays_static_and_never_animates() {
        let t0 = Instant::now();
        let mut scan = ScanIndicator::new();

        scan.begin_scan(ScanModality::Face, true);
        assert_eq!(scan.open(), 1.0);
        let s = scan.step(0.016, t0 + Duration::from_millis(16), true);
        assert!(!s.animating);
        assert!(!s.hold_just_finished);

        scan.succeed(t0 + Duration::from_millis(32), true);
        assert_eq!(scan.state(), ScanState::Matched);
        assert_eq!(scan.check_progress(), 1.0);
        assert_eq!(scan.match_tint(), 1.0);
        assert_eq!(scan.hold_deadline(), None);
        assert!(!scan.step(0.016, t0 + Duration::from_millis(48), true).animating);

        let miss_at = t0 + Duration::from_millis(64);
        scan.miss(miss_at, true);
        assert_eq!(scan.state(), ScanState::Missed);
        assert_eq!(scan.open(), 1.0);
        assert_eq!(scan.miss_pulse(), 1.0);
        assert!(scan.is_pill_visible());
        assert!(!scan.step(0.016, miss_at + Duration::from_millis(32), true).animating);
        assert_eq!(scan.state(), ScanState::Missed);

        let after_hold = miss_at + scale_duration(MISS_SHAKE_HOLD, mandara_core::spring::time_scale());
        assert!(!scan.step(0.016, after_hold, true).animating);
        assert_eq!(scan.state(), ScanState::Idle);
        assert!(!scan.is_pill_visible());
    }

    #[test]
    fn idle_paints_zero_pixels_and_returns_empty_bounds() {
        let palette = mandara_theme::engine::default_palette(true);
        let ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: 1.0, reduced_motion: false };
        let layout = PillLayout { cx: 120.0, cy: 60.0, unit: 1.0 };
        let scan = ScanIndicator::new();

        assert_eq!(scan.pill_bounds(layout, 1.0, (240, 120)), DamageRect::EMPTY);
        let mut pm = Pixmap::new(240, 120).unwrap();
        scan.draw_floating_pill(&mut pm.as_mut(), layout, &ctx);
        assert_eq!(non_empty_pixels(&pm), 0, "idle pill must paint zero pixels");
    }

    #[test]
    fn adaptive_glass_meets_wcag_aa_on_black_mid_and_white_backdrops_and_coral_miss_stays_warm() {
        let backdrops = [
            ("pure_black", [0, 0, 0, 255]),
            ("worst_mid_grey", [118, 118, 118, 255]),
            ("mid_grey", [128, 128, 128, 255]),
            ("pure_white", [255, 255, 255, 255]),
            ("cool_light", [234, 240, 245, 255]),
            ("pure_red", [255, 0, 0, 255]),
            ("pure_green", [0, 255, 0, 255]),
            ("pure_blue", [0, 0, 255, 255]),
            ("pure_yellow", [255, 255, 0, 255]),
        ];
        let mut palettes = vec![
            mandara_theme::engine::default_palette(true),
            mandara_theme::engine::default_palette(false),
        ];
        for design in LockDesign::ALL {
            palettes.push(design_palette(design, true));
            palettes.push(design_palette(design, false));
        }

        let layout = PillLayout { cx: 100.0, cy: 60.0, unit: 1.0 };
        for p in &palettes {
            for &(bg_label, rgba) in &backdrops {
                let mut pm = filled_pixmap(200, 120, rgba);
                let (bg_sample, luma) = sample_backdrop_behind_pill(&pm.as_mut(), layout, p);
                let light_bg = smoothstep(BACKDROP_LIGHT_START, BACKDROP_LIGHT_END, luma);

                for (state_label, match_tint, miss_pulse, is_matched) in [
                    ("scanning", 0.0f32, 0.0f32, false),
                    ("match_mid", 0.5, 0.0, true),
                    ("match_full", 1.0, 0.0, true),
                    ("miss_full", 0.0, 1.0, false),
                ] {
                    let mat = compute_pill_material(bg_sample, light_bg, p, match_tint, miss_pulse, is_matched);
                    let ratio = mat.ink.contrast_ratio(mat.effective_bg);
                    assert!(
                        ratio >= WCAG_AA_CONTRAST,
                        "bg={bg_label} state={state_label}: contrast {ratio:.2} < {WCAG_AA_CONTRAST}"
                    );
                }

                // Bright light backdrop coral miss tint MUST stay warm (R > G), never sage green.
                if luma > 0.8 {
                    let miss_mat = compute_pill_material(bg_sample, light_bg, p, 0.0, 1.0, false);
                    let s = miss_mat.fill.to_srgba();
                    assert!(
                        s.red > s.green,
                        "bg={bg_label}: coral miss fill must have R > G, got r={:.4} g={:.4} b={:.4}",
                        s.red,
                        s.green,
                        s.blue
                    );
                }
            }
        }
    }

    #[test]
    fn pill_bounds_contains_every_drawn_pixel_across_modalities_states_themes_and_scales() {
        let blink_mid = FACE_BLINK_START_SECS + FACE_BLINK_DURATION_SECS * 0.5;
        let palettes = [
            design_palette(LockDesign::Mandara, true),
            design_palette(LockDesign::Meridian, false),
        ];

        for (scale, unit) in [
            (0.75f32, 0.75f32),
            (1.0, 1.0),
            (1.25, 1.25),
            (1.5, 1.5),
            (2.0, 2.0),
            (1.0, 2.0),
            (2.0, 1.333),
        ] {
            let max_s = scale.max(unit);
            let surf_w = (320.0 * max_s).ceil() as u32;
            let surf_h = (180.0 * max_s).ceil() as u32;
            let layout = PillLayout { cx: surf_w as f32 * 0.5, cy: surf_h as f32 * 0.5, unit };

            for (dark_idx, palette) in palettes.iter().enumerate() {
                let bg = if dark_idx == 0 { [18, 22, 30, 255] } else { [244, 246, 248, 255] };
                let base_pm = filled_pixmap(surf_w, surf_h, bg);

                for modality in [
                    ScanModality::Face,
                    ScanModality::Fingerprint,
                    ScanModality::SecurityKey,
                    ScanModality::Generic,
                ] {
                    for reduced in [false, true] {
                        let ctx = PaintCtx { palette, alpha: 1.0, scale, reduced_motion: reduced };
                        for (state, open_v, scan_t, smile_v, check_v, match_v, miss_t, miss_v) in [
                            (ScanState::Scanning, 0.25f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32),
                            (ScanState::Scanning, 1.0, FACE_GAZE_PERIOD_SECS * 0.22, 0.0, 0.0, 0.0, 0.0, 0.0),
                            (ScanState::Scanning, 1.0, FACE_GAZE_PERIOD_SECS * 0.62, 0.0, 0.0, 0.0, 0.0, 0.0),
                            (ScanState::Scanning, 1.0, blink_mid, 0.0, 0.0, 0.0, 0.0, 0.0),
                            (ScanState::Matched, 1.0, 0.0, 1.0, 0.0, 0.35, 0.0, 0.0),
                            (ScanState::Matched, 1.0, 0.0, 1.0, 0.72, 0.85, 0.0, 0.0),
                            (ScanState::Matched, 1.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0),
                            (ScanState::Missed, 1.0, 0.0, 0.0, 0.0, 0.0, 0.03, 1.0),
                            (ScanState::Missed, 1.0, 0.0, 0.0, 0.0, 0.0, 0.09, 1.0),
                        ] {
                            let mut scan = ScanIndicator::new();
                            scan.begin_scan(modality, reduced);
                            scan.state = state;
                            scan.open.snap_to(open_v);
                            scan.scan_elapsed = scan_t;
                            scan.smile.snap_to(smile_v);
                            scan.check.snap_to(check_v);
                            scan.match_tint.snap_to(match_v);
                            scan.miss_elapsed = miss_t;
                            scan.miss_pulse.snap_to(miss_v);

                            let rect = scan.pill_bounds(layout, scale, (surf_w, surf_h));
                            assert!(!rect.is_empty(), "visible pill must report non-empty bounds");

                            let mut pm = base_pm.clone();
                            scan.draw_floating_pill(&mut pm.as_mut(), layout, &ctx);

                            assert_ne!(pm.data(), base_pm.data(), "visible pill painted nothing for {modality:?} {state:?}");
                            if let Some((ox, oy)) = pixel_diff_outside_rect(&base_pm, &pm, rect) {
                                panic!(
                                    "pixel ({ox}, {oy}) overflowed pill_bounds {rect:?} for {modality:?} state={state:?} scale={scale} reduced={reduced}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bezier_convergence_is_continuous_and_joins_cleanly_at_threshold() {
        let targets = checkmark_target_strokes();
        // Verify continuity of the 3 target checkmark segments: A -> B, B -> M, M -> C.
        assert_eq!(targets[0].p0, CHECK_A);
        assert_eq!(targets[0].p3, CHECK_B);
        assert_eq!(targets[2].p0, CHECK_B);
        assert_eq!(targets[2].p3, CHECK_M);
        assert_eq!(targets[1].p0, CHECK_M);
        assert_eq!(targets[1].p3, CHECK_C);

        let palette = mandara_theme::engine::default_palette(true);
        let ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: 1.0, reduced_motion: false };
        let layout = PillLayout { cx: 100.0, cy: 60.0, unit: 1.0 };

        for modality in [
            ScanModality::Face,
            ScanModality::Fingerprint,
            ScanModality::SecurityKey,
            ScanModality::Generic,
        ] {
            let mut scan = ScanIndicator::new();
            scan.begin_scan(modality, false);
            scan.state = ScanState::Matched;
            scan.open.snap_to(1.0);
            scan.smile.snap_to(1.0);
            scan.match_tint.snap_to(1.0);

            for check_v in [0.0f32, 0.35, 0.72, 0.95, 0.96, 1.0] {
                scan.check.snap_to(check_v);
                let mut pm = filled_pixmap(200, 120, [16, 18, 24, 255]);
                let before = pm.data().to_vec();
                scan.draw_floating_pill(&mut pm.as_mut(), layout, &ctx);
                assert_ne!(pm.data(), before.as_slice(), "empty render at check={check_v} for {modality:?}");
            }
        }
    }

    #[test]
    fn non_finite_and_zero_size_inputs_are_clean_noops() {
        let palette = mandara_theme::engine::default_palette(true);
        let mut scan = ScanIndicator::new();
        scan.begin_scan(ScanModality::Face, false);
        scan.open.snap_to(1.0);

        for bad in [0.0f32, -5.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let bad_layout = PillLayout { cx: 64.0, cy: 64.0, unit: bad };
            assert_eq!(scan.pill_bounds(bad_layout, 1.0, (128, 128)), DamageRect::EMPTY);
            assert_eq!(scan.pill_bounds(PillLayout { cx: 64.0, cy: 64.0, unit: 1.0 }, bad, (128, 128)), DamageRect::EMPTY);

            let ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: 1.0, reduced_motion: false };
            let mut pm = Pixmap::new(128, 128).unwrap();
            scan.draw_floating_pill(&mut pm.as_mut(), bad_layout, &ctx);
            scan.draw_quiet_badge_dot(&mut pm.as_mut(), (64.0, 64.0), bad, palette.on_surface, &ctx);
            draw_progressive_check(&mut pm.as_mut(), (64.0, 64.0), bad, 1.0, palette.on_surface, &ctx);
            assert_eq!(non_empty_pixels(&pm), 0, "bad={bad} must draw zero pixels");

            let bad_ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: bad, reduced_motion: false };
            scan.draw_floating_pill(&mut pm.as_mut(), PillLayout { cx: 64.0, cy: 64.0, unit: 1.0 }, &bad_ctx);
            assert_eq!(non_empty_pixels(&pm), 0, "bad_scale={bad} must draw zero pixels");
        }

        // Non-finite pixel sample / color helpers never panic or produce NaN.
        let pm = Pixmap::new(16, 16).unwrap();
        let mut pm_mut = pm;
        let (fallback, luma) = sample_backdrop_behind_pill(&pm_mut.as_mut(), PillLayout { cx: 8.0, cy: 8.0, unit: 1.0 }, &palette);
        assert_eq!(fallback, palette.surface_dim);
        assert!(luma.is_finite());
        assert_eq!(match_pop_scale(f32::NAN, false), 1.0);
        assert_eq!(face_blink(f32::NAN), 1.0);
        assert!(face_search_gaze(f32::NAN).0.is_finite());
        assert_eq!(tint_over(palette.surface_dim, palette.urgent_coral, f32::NAN), palette.surface_dim);
    }

    #[test]
    fn quiet_badge_dot_and_progressive_check_paint_pixels() {
        let palette = mandara_theme::engine::default_palette(true);
        let t0 = Instant::now();
        let ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: 1.0, reduced_motion: false };

        let mut scan = ScanIndicator::new();
        scan.begin_scan(ScanModality::Face, false);
        scan.open.snap_to(1.0);

        let mut pm_scan = Pixmap::new(64, 64).unwrap();
        scan.draw_quiet_badge_dot(&mut pm_scan.as_mut(), (32.0, 32.0), 12.0, palette.on_primary, &ctx);
        assert!(non_empty_pixels(&pm_scan) > 0);

        // Once matched and check reaches 1.0, the quiet dot has dissolved completely.
        scan.succeed(t0, true);
        let mut pm_match = Pixmap::new(64, 64).unwrap();
        scan.draw_quiet_badge_dot(&mut pm_match.as_mut(), (32.0, 32.0), 12.0, palette.on_primary, &ctx);
        assert_eq!(non_empty_pixels(&pm_match), 0, "fully matched quiet dot must dissolve completely");

        for prog in [0.2f32, 0.6, 1.0] {
            let mut pm_chk = Pixmap::new(64, 64).unwrap();
            draw_progressive_check(&mut pm_chk.as_mut(), (32.0, 32.0), 10.0, prog, palette.on_primary, &ctx);
            assert!(non_empty_pixels(&pm_chk) > 0, "empty progressive check at progress={prog}");
        }
    }

    #[test]
    fn quiet_badge_dot_never_draws_checkmark_during_matched() {
        let palette = mandara_theme::engine::default_palette(true);
        let ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: 1.0, reduced_motion: false };

        // At Matched with check = 0.5, draw_quiet_badge_dot must paint ONLY the
        // dissolved quiet dot + ring (bit-exact with a static Scanning dot at
        // alpha = 1.0 - 0.5 * QUIET_DOT_DISSOLVE_RATE) and zero checkmark strokes.
        let mut matched = ScanIndicator::new();
        matched.begin_scan(ScanModality::Face, false);
        matched.state = ScanState::Matched;
        matched.open.snap_to(1.0);
        matched.check.snap_to(0.5);

        let mut pm_matched = Pixmap::new(64, 64).unwrap();
        matched.draw_quiet_badge_dot(&mut pm_matched.as_mut(), (32.0, 32.0), 12.0, palette.on_primary, &ctx);
        assert!(non_empty_pixels(&pm_matched) > 0, "dot should still be softly dissolving at check=0.5");

        let mut reference_dot = ScanIndicator::new();
        reference_dot.begin_scan(ScanModality::Face, true);
        reference_dot.open.snap_to(1.0);
        let dissolved_alpha = (1.0 - 0.5 * QUIET_DOT_DISSOLVE_RATE).clamp(0.0, 1.0);
        let ref_ctx = PaintCtx { alpha: dissolved_alpha, reduced_motion: true, ..ctx };
        let mut pm_ref = Pixmap::new(64, 64).unwrap();
        reference_dot.draw_quiet_badge_dot(&mut pm_ref.as_mut(), (32.0, 32.0), 12.0, palette.on_primary, &ref_ctx);

        assert_eq!(
            pm_matched.data(),
            pm_ref.data(),
            "draw_quiet_badge_dot at Matched(check=0.5) must paint only the dissolved dot + ring, never a second checkmark"
        );
    }

    #[test]
    fn scanning_to_matched_is_c0_continuous_across_all_four_modalities() {
        let palette = mandara_theme::engine::default_palette(true);
        let ctx = PaintCtx { palette: &palette, alpha: 1.0, scale: 1.0, reduced_motion: false };
        let layout = PillLayout { cx: 160.0, cy: 60.0, unit: 1.0 };

        let cases = [
            (ScanModality::Face, FACE_GAZE_PERIOD_SECS * 0.22),
            (ScanModality::Face, FACE_BLINK_START_SECS + FACE_BLINK_DURATION_SECS * 0.5),
            (ScanModality::Fingerprint, 1.0),
            (ScanModality::SecurityKey, 1.0),
            (ScanModality::Generic, 1.0),
        ];

        for (modality, elapsed) in cases {
            let mut scanning = ScanIndicator::new();
            scanning.begin_scan(modality, false);
            scanning.open.snap_to(1.0);
            scanning.scan_elapsed = elapsed;

            let mut matched = ScanIndicator::new();
            matched.begin_scan(modality, false);
            matched.state = ScanState::Matched;
            matched.open.snap_to(1.0);
            matched.scan_elapsed = elapsed;
            matched.smile.snap_to(0.0);
            matched.check.snap_to(0.0);
            matched.match_tint.snap_to(0.0);

            let g_scan = scanning.pill_frame_geometry(layout, &ctx).expect("scanning geometry");
            let g_match = matched.pill_frame_geometry(layout, &ctx).expect("matched geometry");
            assert!(
                (g_scan.draw_cx - g_match.draw_cx).abs() < 1e-5 && (g_scan.draw_cy - g_match.draw_cy).abs() < 1e-5,
                "{modality:?} elapsed={elapsed}: center jumped ({}, {}) -> ({}, {})",
                g_scan.draw_cx,
                g_scan.draw_cy,
                g_match.draw_cx,
                g_match.draw_cy
            );
            assert!(
                (g_scan.pill_w - g_match.pill_w).abs() < 1e-5 && (g_scan.pill_h - g_match.pill_h).abs() < 1e-5,
                "{modality:?} elapsed={elapsed}: size jumped ({}, {}) -> ({}, {})",
                g_scan.pill_w,
                g_scan.pill_h,
                g_match.pill_w,
                g_match.pill_h
            );

            let s_scan = scanning.modality_strokes(g_scan.face_gaze_vec, 0.0, elapsed, layout.unit, false);
            let s_match = matched.modality_strokes(g_match.face_gaze_vec, 0.0, elapsed, layout.unit, false);
            for i in 0..3 {
                let (a, b) = (s_scan.strokes[i], s_match.strokes[i]);
                for (pa, pb) in [(a.p0, b.p0), (a.p1, b.p1), (a.p2, b.p2), (a.p3, b.p3)] {
                    assert!(
                        (pa.0 - pb.0).abs() < 1e-5 && (pa.1 - pb.1).abs() < 1e-5,
                        "{modality:?} stroke {i} jumped from {pa:?} to {pb:?}"
                    );
                }
                assert!(
                    (s_scan.widths[i] - s_match.widths[i]).abs() < 1e-5,
                    "{modality:?} stroke {i} width jumped {} -> {}",
                    s_scan.widths[i],
                    s_match.widths[i]
                );
                assert!(
                    (s_scan.alphas[i] - s_match.alphas[i]).abs() < 1e-5,
                    "{modality:?} stroke {i} alpha jumped {} -> {}",
                    s_scan.alphas[i],
                    s_match.alphas[i]
                );
            }
        }

        // Verify match_pop_scale is smooth all the way to 1.0 with no step at 0.99.
        let p98 = match_pop_scale(0.98, false);
        let p99 = match_pop_scale(0.99, false);
        let p995 = match_pop_scale(0.995, false);
        let p100 = match_pop_scale(1.0, false);
        assert!(p98 > p99 && p99 > p995 && p995 > p100);
        assert_eq!(p100, 1.0);
        assert_eq!(match_pop_scale(0.0, false), 1.0);
    }
}
