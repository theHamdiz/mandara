//! Every motion preset, and every animation a Look brings with it, settles
//! within its budget, measured with the shell's own spring solver: a preset
//! (or a Look) that drifts back to a slow feel fails here.

use mandara_config::ShellConfig;
use mandara_config::looks::LOOKS;
use mandara_config::motion::{MotionConfig, Preset};
use mandara_core::choreo::Choreography;
use mandara_core::spring::{MAX_TIME_SCALE, MIN_TIME_SCALE, MotionProfile, SpringConfig};

/// Closer than this share of its travel to its target, a move reads as done.
const SETTLED: f32 = 0.02;
/// Sampling step and horizon of [`settle`], seconds.
const STEP_S: f32 = 1.0 / 4000.0;
const HORIZON_S: f32 = 3.0;
/// A preset's spring settles within this (Felucca, the heaviest, within
/// [`FELUCCA_S`]).
const SPRING_S: f32 = 0.30;
const FELUCCA_S: f32 = 0.35;
/// The last item of a cascade of [`CASCADE_ITEMS`] has landed within this.
const CASCADE_S: f32 = 0.40;
const CASCADE_ITEMS: usize = 8;
/// Drop-down panels run on their own, slightly looser spring.
const PANEL_S: f32 = 0.36;
/// Brief feedback (component springs, the dock's minimize answer, window
/// movement in Niri) is over within this.
const FEEDBACK_S: f32 = 0.30;

/// Seconds until a 0 → 1 move on `spring`, played at `speed`, stays
/// within [`SETTLED`] of its target, for item `index` of a cascade under
/// `choreo`.
fn settle(spring: SpringConfig, speed: f32, choreo: &Choreography, index: usize) -> f32 {
    let (mut last, mut t) = (0.0, 0.0);
    while t < HORIZON_S {
        let (x, _) = spring.solve(-1.0, 0.0, t);
        let item = choreo.cascade(1.0 + x, index);
        if (1.0 - item).abs() > SETTLED {
            last = t;
        }
        t += STEP_S;
    }
    assert!(last < HORIZON_S - 1.0, "{spring:?} never settles");
    last / speed
}

/// `m`'s profile and playback speed, as `style::apply` sets them.
fn feel(m: &MotionConfig) -> (MotionProfile, f32) {
    (MotionProfile::new(m.stiffness, m.damping, m.mass, false), m.speed.clamp(MIN_TIME_SCALE, MAX_TIME_SCALE))
}

/// How long `m` takes: its own spring alone, and the last item of a
/// cascade of [`CASCADE_ITEMS`] under its choreography.
fn timings(m: &MotionConfig) -> (f32, f32) {
    let (profile, speed) = feel(m);
    let spring = profile.tune(SpringConfig::default());
    let choreo = crate::style::choreography(m);
    (settle(spring, speed, &Choreography::NEUTRAL, 0), settle(spring, speed, &choreo, CASCADE_ITEMS - 1))
}

fn with(p: Preset) -> MotionConfig {
    let mut m = MotionConfig::default();
    p.apply(&mut m);
    m
}

fn budget(p: Option<Preset>) -> f32 {
    if p == Some(Preset::Felucca) { FELUCCA_S } else { SPRING_S }
}

#[test]
fn every_preset_settles_within_its_budget() {
    let felucca = timings(&with(Preset::Felucca)).0;
    for p in Preset::ALL {
        let m = with(p);
        let (alone, cascade) = timings(&m);
        assert!(alone <= budget(Some(p)), "{p:?} settles in {alone:.3} s");
        assert!(cascade <= CASCADE_S, "{p:?}'s cascade lands in {cascade:.3} s");
        if p != Preset::Felucca {
            assert!(alone < felucca, "{p:?} ({alone:.3} s) is slower than Felucca ({felucca:.3} s), the heaviest");
        }
        // Drop-down panels, on their own looser spring, follow suit.
        let (panel, _) = crate::shell::panel_spring(&ShellConfig::default());
        let (profile, speed) = feel(&m);
        let panel = settle(profile.tune(panel), speed, &Choreography::NEUTRAL, 0);
        assert!(panel <= PANEL_S, "{p:?}: panels settle in {panel:.3} s");
    }
}

/// The budget tells slow from brisk: every preset's earlier values were
/// over it (that's why they changed).
#[test]
fn the_earlier_preset_values_were_over_budget() {
    for p in Preset::ALL {
        let Some(v) = p.legacy_values() else { continue };
        let m = MotionConfig { stiffness: v.stiffness, damping: v.damping, mass: v.mass, speed: v.speed, choreography: v.choreography, ..MotionConfig::default() };
        let (alone, _) = timings(&m);
        assert!(alone > budget(Some(p)), "{p:?}'s earlier values settled in {alone:.3} s");
    }
}

#[test]
fn every_look_moves_within_its_budget() {
    for look in &LOOKS {
        let cfg = look.apply(&ShellConfig::default(), Default::default());
        let (alone, cascade) = timings(&cfg.motion);
        assert!(alone <= budget(cfg.motion.preset()), "{}: settles in {alone:.3} s", look.id);
        assert!(cascade <= CASCADE_S, "{}: its cascade lands in {cascade:.3} s", look.id);
        assert_eq!(cfg.motion.preset(), Some(look.motion.unwrap_or(Preset::Default)), "{}", look.id);
    }
}

#[test]
fn component_springs_are_brief_at_every_preset() {
    use crate::components::motion::Feel;
    for p in Preset::ALL {
        let (_, speed) = feel(&with(p));
        for f in [Feel::FastSpatial, Feel::DefaultSpatial, Feel::FastEffects] {
            let g = f.config(speed);
            let t = settle(SpringConfig::new(g.stiffness, g.damping, g.mass), 1.0, &Choreography::NEUTRAL, 0);
            assert!(t <= FEEDBACK_S, "{p:?}: {f:?} takes {t:.3} s");
        }
    }
}

#[test]
fn the_docks_minimize_answer_is_brief_at_every_preset() {
    use crate::plugins::dock::model::minimize_nudge;
    use mandara_config::dock::MinimizeFeedback;
    for p in Preset::ALL {
        let (_, pace) = feel(&with(p));
        for style in MinimizeFeedback::ALL {
            // The dock plays its curves on elapsed time × pace.
            let (mut last, mut t) = (0.0_f32, 0.0_f32);
            while t < 2.0 {
                if !minimize_nudge(style, t * pace).at_rest() {
                    last = t;
                }
                t += STEP_S;
            }
            assert!(last <= FEEDBACK_S, "{p:?}: {style:?} plays for {last:.3} s");
        }
    }
}

/// Niri moves windows and switches workspaces on Mandara's springs; at 1×
/// they settle like any other brief feedback (the gentlest, Drift, like
/// Felucca's spring).
#[test]
fn niri_window_springs_settle_within_budget() {
    use mandara_config::window_motion::{WindowMotion, WindowStyle, niri};
    for style in &WindowStyle::ALL[1..] {
        let text = niri(&WindowMotion { style: *style, speed: 1.0 });
        let field = |name: &str| -> f32 {
            let at = text.find(name).unwrap_or_else(|| panic!("{style:?}: no {name}")) + name.len();
            text[at..].split_whitespace().next().unwrap().parse().unwrap()
        };
        let (ratio, k) = (field("damping-ratio="), field("stiffness="));
        let t = settle(SpringConfig::new(k, 2.0 * ratio * k.sqrt(), 1.0), 1.0, &Choreography::NEUTRAL, 0);
        let budget = if *style == WindowStyle::Drift { FELUCCA_S } else { FEEDBACK_S };
        assert!(t <= budget, "{style:?}: Niri's spring settles in {t:.3} s");
    }
}
