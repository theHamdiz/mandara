//! Mandara Lock — the screen locker.
//!
//! `mandara lock` locks the session with `ext-session-lock-v1` (one lock
//! surface per output, see [`mandara_core::session_lock`]) and checks the
//! password with PAM ([`pam`]) on a worker thread. It is its own process,
//! like every Wayland locker: if it ever crashed, the compositor keeps the
//! session locked, and the shell (which spawned it) starts a new one; after
//! repeated crashes with the full look it starts a bare one (default look,
//! no wallpaper, avatar or widgets) before it gives up.
//!
//! The lock request goes out first: the config, theme, fonts, avatar and
//! wallpaper load only once the compositor confirmed the lock (the outputs
//! are plain black until then), so a slow disk or a broken asset delays the
//! look, never the lock. A password check that hangs (a PAM module waiting
//! on the network or a token) is abandoned after [`AUTH_TIMEOUT`], or on Esc,
//! and the next attempt gets a fresh worker.
//!
//! The look follows the Mandara design system, painted in software
//! ([`paint`]) because GPUI cannot host lock surfaces: the blurred,
//! palette-scrimmed wallpaper with anti-banding grain, a big tabular clock
//! and localized date, the avatar with an accent-gradient rim, and a
//! chromatic-glass password pill whose shapes pop in on a spring. A wrong
//! password shakes the pill (damped spring impulse) and flashes its rim
//! coral; success fades everything up and away before unlocking.
//!
//! `mandara lock --demo` (or `mandara msg lock --demo`) previews the very
//! same screen on overlay layer surfaces without locking anything: any
//! non-empty password "unlocks", Esc closes it, and it closes itself after
//! `--timeout` seconds (60 by default).
//!
//! In the shell, `mandara msg lock` spawns the locker, and logind lock
//! requests (`loginctl lock-session`, idle daemons, the session menu's Lock)
//! do too while `general.lock_screen` is on.

mod cache;
mod grace;
pub mod look;
mod material;
mod design;
pub mod paint;
pub mod pam;
pub mod pam_inspect;
mod scan;
mod wake;
#[cfg(target_os = "linux")]
mod adopt;
/// Without `/proc` and pidfds no running locker is adopted.
#[cfg(not(target_os = "linux"))]
mod adopt {
    pub fn marker_locker() -> Option<u32> {
        None
    }

    pub fn marker_holder() -> Option<u32> {
        None
    }

    /// Without `/proc` a locker can't be told from another process, so one
    /// that claimed a grace is taken at its word.
    pub fn is_running_locker(_pid: u32) -> bool {
        true
    }

    pub fn adopt_running_locker() {}

    pub fn watch(_pid: u32) -> bool {
        false
    }
}

use std::collections::HashMap;
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
use mandara_config::desktop::LockBiometricTrigger;
use mandara_core::session_lock::{AppControl, DamageRect, DisplayPower, KeyInput, KeyboardState, LockApp, LockMode, LockOutcome, SurfaceInfo};
use mandara_core::password_symbols::{self as symbols, Fades, Row, Symbol};
use mandara_core::{FrameClock, SpringConfig, SpringValue};
use mandara_i18n::{t, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginRegistry};
use mandara_services::accounts::PasswdEntry;
use mandara_services::sleep::SleepEvent;
use mandara_theme::{Color, MandaraPalette, ThemeEngine};
use serde_json::json;
use tiny_skia::{Pixmap, PixmapMut};
use xkbcommon_keysyms as keys;
use zeroize::{Zeroize as _, Zeroizing};

pub use self::pam::DemoScanMode;
pub use self::scan::ScanModality;

use self::paint::{Font, TextPainter};
use self::pam::{AuthEvent, AuthPoll, AuthResult, AuthWorker, Authenticator, DemoAuthenticator, DemoCancel, PamAuthenticator, PamPrompt};

/// Fake PAM round-trip of the lock-screen preview.
const DEMO_AUTH_DELAY: Duration = Duration::from_millis(450);
/// Simulated biometric scan duration in `--demo` preview mode (`match` / `miss`
/// and interactive empty-Enter previews).
const DEMO_SCAN_DELAY: Duration = Duration::from_millis(1100);
/// Minimum time a silent passwordless PAM check must run before a fallback
/// password prompt counts as a biometric miss rather than an instant
/// password-only PAM handover.
const BIOMETRIC_MISS_MIN_ELAPSED: Duration = Duration::from_millis(150);
/// Horizontal spring velocity for a wrong-password rejection shake.
const WRONG_PASSWORD_SHAKE: f32 = -2600.0;
/// The lock-screen preview closes itself after this long unless the caller sets a timeout.
const DEMO_TIMEOUT: Duration = Duration::from_secs(60);
/// Wake-up period while animating (~120 Hz frame pacing).
const ANIMATION_TICK: Duration = Duration::from_millis(8);
/// Crash-loop guard: restarts counted within this window.
const RESTART_WINDOW: Duration = Duration::from_secs(60);
/// Crash-loop guard: restarts of one kind of locker allowed within
/// [`RESTART_WINDOW`] before the next fallback (or giving up).
const MAX_RESTARTS: usize = 5;
/// How long a password check may run before the lock screen stops waiting
/// for it and offers another try. A PAM stack that needs the network or a
/// token can be slow, but the screen must never stay on "checking" for good.
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a PAM prompt may sit unanswered without a key press before the
/// lock screen abandons the attempt and returns to the normal password field,
/// so walking away mid-flow cannot leave a follow-up step open indefinitely.
const PROMPT_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a screen that is otherwise idle looks for work that finishes
/// on another thread (the wallpaper) or for the compositor's confirmation.
const LOAD_POLL: Duration = Duration::from_millis(50);
/// How often an idle screen with lock widgets looks for their new data.
const WIDGET_POLL: Duration = Duration::from_secs(1);
/// How long a sysfs battery reading is reused before re-querying the kernel,
/// avoiding 120 Hz ACPI EC reads while animations run.
const BATTERY_REFRESH: Duration = Duration::from_secs(5);
/// Slack after a clock boundary, so the wake lands just after the change
/// and never just before it.
const TICK_SLACK_MS: u64 = 5;
/// Milliseconds in a second and in a minute (clock boundaries).
const MS_PER_SECOND: u64 = 1000;
const MS_PER_MINUTE: u64 = 60 * MS_PER_SECOND;
/// Edge of the decoded avatar, physical px.
const AVATAR_PX: u32 = 256;
/// Set (to `1`) for the bare locker the supervisor falls back to when the
/// full one keeps crashing: default look, no wallpaper, avatar or widgets.
const MINIMAL_ENV: &str = "MANDARA_LOCK_MINIMAL";
/// Set (to `1`) when the shell spawns the locker from its `lock_before_sleep`
/// path so `WakeGuard` arms deterministically before logind's sleep inhibitor
/// is released (covering fast suspends and FreeBSD ConsoleKit2 alike).
const BEFORE_SLEEP_ENV: &str = "MANDARA_LOCK_BEFORE_SLEEP";
/// Software-brightness overlay alpha (0–1) the shell passes to its locker.
const SOFT_ALPHA_ENV: &str = "MANDARA_SOFT_BRIGHTNESS_ALPHA";

/// Keysyms the lock screen reacts to (from `xkbcommon/xkbcommon-keysyms.h`).
mod xkbcommon_keysyms {
    pub const BACKSPACE: u32 = 0xff08;
    pub const RETURN: u32 = 0xff0d;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const ESCAPE: u32 = 0xff1b;
    #[cfg(test)]
    pub const SHIFT_L: u32 = 0xffe1;
}

/// Biometric modality override for `mandara lock --demo --demo-biometric`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum DemoBiometric {
    /// Inspect the host PAM stack; if no biometric module is configured,
    /// default to Face so `--demo` showcases the flagship optical animation.
    #[default]
    Auto,
    Face,
    Fingerprint,
    Key,
    Generic,
}

/// Options for `mandara lock`.
#[derive(Clone, Debug, Default)]
pub struct LockOptions {
    /// Preview on overlay surfaces; nothing is locked and any password works.
    pub demo: bool,
    /// Demo only: close after this long (default 60 s). Ignored for a real
    /// lock, which never unlocks by itself.
    pub timeout: Option<Duration>,
    /// Demo only: preview a specific lock-screen design without editing config.
    pub design: Option<mandara_config::desktop::LockDesign>,
    /// Demo only: preview the biometric scan animation in `scan`, `match` or
    /// `miss` mode.
    pub demo_scan: Option<DemoScanMode>,
    /// Demo only: preview a specific biometric modality (`auto`, `face`,
    /// `fingerprint`, `key`, or `generic`).
    pub demo_biometric: Option<DemoBiometric>,
}

/// How solid the empty field's hint is.
const HINT_ALPHA: f32 = 0.75;
/// Text size inside the password field (placeholder and symbols), logical px.
const PASSWORD_TEXT_PX: f32 = 15.0;
/// The longest password accepted (keeps a stuck key from growing forever).
const MAX_PASSWORD: usize = 512;
// Layout: Mandara Login's proportions (`mandara_config::login_layout`),
// so locking and logging in look like one screen.
use mandara_config::login_layout as L;
const SHAKE: SpringConfig = SpringConfig::new(620.0, 13.0, 1.0);
const REVEAL: SpringConfig = SpringConfig::new(170.0, 22.0, 1.0);
const EXIT: SpringConfig = SpringConfig::new(240.0, 31.0, 1.0);
/// Scrim alpha per unit of `lock.dim` at the top and bottom of the screen.
const SCRIM_TOP: f32 = 0.97;
const SCRIM_BOTTOM: f32 = 1.89;
/// The lock clock's pattern when a custom one is invalid.
const LOCK_TIME_FALLBACK: &str = "%H:%M";
/// Clock size relative to the default for the compact style.
const COMPACT_CLOCK: f32 = 0.45;
/// Stacked clock: line height relative to the digits and weight.
const STACK_LINE: f32 = 0.86;
const STACK_WEIGHT: u16 = 600;
/// Inset between the password pill edge and its trailing circle badge at 1x scale.
const BADGE_MARGIN_PX: f32 = 6.0;
/// Quiet biometric dot / spinner glyph radius as a share of the trailing circle badge radius.
const BADGE_GLYPH_RATIO: f32 = 0.48;
/// Action glyph (arrow / check) radius as a share of the trailing circle badge radius.
const BADGE_ACTION_RATIO: f32 = 0.45;
/// Idle padlock glyph radius as a share of the trailing circle badge radius.
const BADGE_PADLOCK_RATIO: f32 = 0.50;
/// Resting opacity of the idle padlock inside the trailing circle badge.
const BADGE_PADLOCK_ALPHA: f32 = 0.85;
/// Outward offset between the avatar edge and its accent gradient rim at 1x scale.
const AVATAR_RIM_OFFSET_PX: f32 = 3.0;
/// Minimum clearance above the bottom obstacle for Meridian's floating pill.
const PILL_MERIDIAN_BOTTOM_MARGIN_PX: f32 = 8.0;
/// Clearance buffer below the default floating pill band when checking narrow ChromeHalo ring collision.
const PILL_HALO_CLEARANCE_PX: f32 = 6.0;
/// Minimum vertical gap required below narrow ChromeHalo's ring to center the floating pill there.
const PILL_HALO_GAP_EXTRA_PX: f32 = 16.0;
/// Reveal/exit vertical lift parallax share applied to the floating biometric pill.
const PILL_LIFT_FACTOR: f32 = 0.5;

/// How long until the lock clock changes: the next second boundary when it
/// shows seconds, else the next minute boundary, plus [`TICK_SLACK_MS`] so
/// the wake lands after the change. `second` and `subsec_ms` are the
/// clock's current second of the minute and millisecond of the second.
fn until_next_tick(second: u32, subsec_ms: u32, seconds: bool) -> Duration {
    let (span, into) = if seconds {
        (MS_PER_SECOND, u64::from(subsec_ms))
    } else {
        (MS_PER_MINUTE, u64::from(second) * MS_PER_SECOND + u64::from(subsec_ms))
    };
    // A leap second reads as second 60 or millisecond 1000+: stay in range.
    Duration::from_millis(span - into % span + TICK_SLACK_MS)
}

/// Validates CLI lock options before touching Wayland or the system locker.
fn validate_options(options: &LockOptions) -> anyhow::Result<()> {
    if !options.demo && (options.design.is_some() || options.demo_scan.is_some() || options.demo_biometric.is_some()) {
        anyhow::bail!("--design, --demo-scan and --demo-biometric are only available with --demo");
    }
    Ok(())
}

/// Demo-only run parameters bundled so non-demo locks cannot carry preview
/// timeouts, deadlines, modality overrides or scripted biometric scans.
struct DemoRun {
    deadline: Instant,
    timeout: Duration,
    scan: Option<DemoScanMode>,
    biometric: Option<DemoBiometric>,
}

/// Resolves the Tier 1 static baseline biometric modality and whether it is
/// locked against Tier 2 runtime PAM message overrides.
fn resolve_initial_modality(demo: &Option<DemoRun>, minimal: bool) -> (ScanModality, bool) {
    resolve_modality_with(demo, minimal, || pam_inspect::inspect_system().primary_biometric())
}

/// Pure modality resolver parameterized over host PAM inspection so tests can
/// verify zero PAM I/O under `minimal = true` and `SmartCard` handling without
/// reading `/etc/pam.d/`.
fn resolve_modality_with(
    demo: &Option<DemoRun>,
    minimal: bool,
    inspect_primary: impl FnOnce() -> Option<pam_inspect::BiometricKind>,
) -> (ScanModality, bool) {
    if minimal {
        return (ScanModality::Generic, false);
    }
    if let Some(run) = demo {
        return match run.biometric {
            Some(DemoBiometric::Face) => (ScanModality::Face, true),
            Some(DemoBiometric::Fingerprint) => (ScanModality::Fingerprint, true),
            Some(DemoBiometric::Key) => (ScanModality::SecurityKey, true),
            Some(DemoBiometric::Generic) => (ScanModality::Generic, true),
            None | Some(DemoBiometric::Auto) => {
                // When the host has a configured biometric module (including
                // `SmartCard` → `Generic`), honor it; only fall back to the
                // flagship Face preview when no biometric module is configured.
                let resolved = match inspect_primary() {
                    Some(kind) => ScanModality::from_biometric_kind(Some(kind)),
                    None => ScanModality::Face,
                };
                (resolved, false)
            }
        };
    }
    (ScanModality::from_biometric_kind(inspect_primary()), false)
}

/// Runs the locker (the `mandara lock` subcommand).
pub fn run(options: LockOptions) -> anyhow::Result<()> {
    validate_options(&options)?;
    if !options.demo && mandara_compositor::detect() == Some(mandara_compositor::CompositorKind::KWin) {
        if !mandara_services::sleep::dry_run() { mandara_services::plasma_lock::lock().map_err(anyhow::Error::msg)?; }
        return Ok(());
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        anyhow::bail!("Mandara Lock requires a Wayland session (WAYLAND_DISPLAY is not set)");
    }
    if options.demo {
        let timeout = options.timeout.unwrap_or(DEMO_TIMEOUT);
        let demo = DemoRun {
            deadline: Instant::now() + timeout,
            timeout,
            scan: options.demo_scan,
            biometric: options.demo_biometric,
        };
        let mut screen = build_demo_screen(demo, options.design);
        log_outcome(mandara_core::session_lock::run(LockMode::Demo, &mut screen)?);
        return Ok(());
    }
    // Asked for by hand or by another program (an idle daemon's before-sleep
    // command): a locker that is already running needs the password now. One
    // that is unlocking can't be stopped, and the compositor would refuse
    // this lock while it runs: lock right after it instead.
    if !grace::given() && grace::revoke() {
        wait_for_unlock();
    }
    // The lock request goes out before anything is loaded (see
    // [`SessionLocker`]).
    let mut locker = SessionLocker::new(
        std::env::var_os(MINIMAL_ENV).is_some_and(|v| v == "1"),
        std::env::var_os(BEFORE_SLEEP_ENV).is_some_and(|v| v == "1"),
    );
    match mandara_core::session_lock::run(LockMode::Session, &mut locker) {
        Ok(outcome) => {
            let _ = std::fs::remove_file(locked_marker());
            log_outcome(outcome);
            Ok(())
        }
        // The lock request was sent and never resolved: the compositor holds
        // (or is about to hold) the session locked with nobody to unlock it.
        // Keep the marker (the session is locked) and ask the shell for a
        // new locker.
        Err(err) if err.locked => {
            tracing::error!("lock screen failed while locked: {err:#}");
            std::process::exit(RELOCK_EXIT);
        }
        Err(err) => {
            // Refused because another locker runs: the marker is that one's,
            // and it may have been given a grace since this one asked.
            if std::fs::read_to_string(locked_marker()).is_ok_and(|pid| pid == std::process::id().to_string()) {
                let _ = std::fs::remove_file(locked_marker());
            }
            if !grace::given() {
                grace::revoke();
            }
            Err(err.into())
        }
    }
}

fn log_outcome(outcome: LockOutcome) {
    match outcome {
        LockOutcome::Unlocked => tracing::info!("lock screen: unlocked"),
        LockOutcome::EndedByCompositor => tracing::warn!("lock screen: the compositor ended the lock"),
    }
}

/// Everything the lock screen needs for `--demo` previews, applying any
/// ephemeral `--design` or `--demo-scan` overrides in memory without writing
/// to disk.
fn build_demo_screen(demo: DemoRun, design: Option<mandara_config::desktop::LockDesign>) -> LockScreen {
    let mut cfg = mandara_config::ConfigStore::open_default()
        .map(|s| (*s.snapshot()).clone())
        .unwrap_or_default();
    if let Some(design) = design {
        cfg.lock.design = design;
    }
    build_screen_with_config(Some(demo), false, &cfg)
}

/// Everything the lock screen needs from the config, the theme, the user's
/// files and fonts. This is the slow, fallible part of starting: it never
/// runs before the lock request is sent. `minimal` skips what could be what
/// keeps the locker crashing (theme engine, wallpaper, avatar, widgets,
/// custom look) and draws the default look.
fn build_screen_with_config(
    demo: Option<DemoRun>,
    minimal: bool,
    cfg: &mandara_config::ShellConfig,
) -> LockScreen {
    mandara_i18n::set_language(cfg.general.locale.lang());
    // Date language (Studio → Date, time & location): this process never
    // runs `style::init`, so set it here too.
    crate::widgets::clock::set_locale_override(&cfg.datetime.time_locale);
    if !minimal {
        // Respect the user's global motion speed multiplier in this standalone
        // locker process (matching `style::init` in the shell).
        mandara_core::spring::set_time_scale(cfg.motion.speed);
    }
    let dark = cfg.theme.mode.is_dark();
    let palette = if minimal {
        mandara_theme::engine::default_palette(dark)
    } else {
        ThemeEngine::new(cfg.theme.source.clone(), dark, cfg.theme.adjustments).target().clone()
    };
    let user = current_user();
    let is_demo = demo.is_some();
    let deadline = demo.as_ref().map(|run| run.deadline);
    let (auth, demo_cancel) = match &demo {
        Some(run) => {
            let cancel = DemoCancel::new();
            let cancel_for_worker = cancel.clone();
            let scan_mode = run.scan;
            let scan_delay = match scan_mode {
                Some(DemoScanMode::Scan) => run.timeout,
                _ => DEMO_SCAN_DELAY,
            };
            let worker = AuthWorker::new(move || -> Box<dyn Authenticator> {
                Box::new(DemoAuthenticator::with_scan(DEMO_AUTH_DELAY, scan_delay, scan_mode, Some(&cancel_for_worker)))
            });
            (worker, Some(cancel))
        }
        None => (AuthWorker::new(|| Box::new(PamAuthenticator::system())), None),
    };
    let (default_modality, modality_locked) = resolve_initial_modality(&demo, minimal);
    let typography = if minimal { mandara_config::TypographyConfig::default() } else { cfg.typography.clone() };
    let mut screen = LockScreen::new(
        is_demo,
        palette,
        // Typography → Lock screen fonts (else the display / UI fonts).
        Fonts {
            display: mandara_config::TypographyConfig::or(&typography.lock_clock_font, &typography.display_font).to_string(),
            ui: mandara_config::TypographyConfig::or(&typography.lock_font, &typography.ui_font).to_string(),
            arabic: typography.arabic_font.clone(),
            fallbacks: typography.fallback_fonts.clone(),
        },
        cfg.general.clock_24h,
        user,
        auth,
        None,
        deadline,
    );
    screen.default_modality = default_modality;
    screen.modality_locked = modality_locked;
    screen.scan.set_modality(default_modality);
    if let Some(run) = demo {
        screen.demo_scan = run.scan;
        screen.pending_demo_scan = run.scan;
        screen.demo_biometric_explicit = run.biometric.is_some();
        screen.demo_cancel = demo_cancel;
    }
    if let Ok(alpha) = std::env::var(SOFT_ALPHA_ENV)
        && let Ok(alpha) = alpha.parse::<f32>()
    {
        screen.set_soft_alpha(alpha);
    }
    if !minimal {
        screen.avatar = load_avatar(&screen.user, AVATAR_PX);
        let look = look::LockLook::from_config(cfg);
        let wallpaper = mandara_config::desktop::effective_wallpaper(cfg.wallpaper.path.as_ref(), &cfg.wallpaper.variants, None, dark)
            .map(|p| mandara_config::paths::expand_tilde(&p.to_string_lossy()));
        let background = look.background_image(wallpaper);
        screen.set_look(look, background);
    }
    screen
}

/// The app of a real lock. The lock request goes out first; the screen
/// itself is built when the compositor confirms the lock. Until then every
/// output shows plain black, so loading the config, fonts, avatar and
/// wallpaper (disk, a network home, a broken image) delays the look, never
/// the lock.
struct SessionLocker {
    /// The bare locker the supervisor falls back to (see [`MINIMAL_ENV`]).
    minimal: bool,
    /// Spawned by the shell's before-sleep hook (see [`BEFORE_SLEEP_ENV`]).
    before_sleep: bool,
    screen: Option<LockScreen>,
    /// The latest keyboard state, handed to the screen once it exists.
    keyboard: Option<KeyboardState>,
    /// The shell was told that a password unlocks (see [`grace::unlocking`]).
    unlocking: bool,
}

impl SessionLocker {
    fn new(minimal: bool, before_sleep: bool) -> Self {
        Self { minimal, before_sleep, screen: None, keyboard: None, unlocking: false }
    }
}

/// How long [`start_sleep_observer`] waits to be listening. The bus answers
/// within a few milliseconds; the limit keeps a bus that doesn't from holding
/// a suspend back.
const SLEEP_OBSERVER_WAIT: Duration = Duration::from_millis(300);

/// Starts observing logind/ConsoleKit `PrepareForSleep` signals on the shared
/// service runtime and wakes the lock event loop through a [`wake::WakeFd`].
/// Returns once it listens (or [`SLEEP_OBSERVER_WAIT`] passed), so the marker
/// written next can't let a suspend slip by unseen.
fn start_sleep_observer() -> (std::sync::mpsc::Receiver<SleepEvent>, Option<Arc<wake::WakeFd>>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake_fd = wake::WakeFd::new();
    let wake_for_cb = wake_fd.clone();
    let listening = mandara_services::sleep::observe_sleep(move |event| {
        let _ = tx.send(event);
        if let Some(waker) = &wake_for_cb {
            waker.wake();
        }
    });
    if listening.recv_timeout(SLEEP_OBSERVER_WAIT).is_err() {
        tracing::warn!("lock: not listening for suspend yet; the automatic unlock may miss the first one");
    }
    (rx, wake_fd)
}

impl LockApp for SessionLocker {
    fn locked(&mut self) {
        if self.screen.is_none() {
            let cfg = mandara_config::ConfigStore::open_default().map(|s| s.snapshot()).unwrap_or_default();
            // Start observing logind/ConsoleKit `PrepareForSleep` before
            // `write_marker()` releases any sleep inhibitor, so locks started
            // outside `lock_before_sleep()` (lid close, `loginctl lock-session`,
            // external idle daemons) do not miss a fast suspend while the look
            // loads. Only spawned when wake mode is active so `Off` / `OnEnter`
            // / `minimal` keep zero background worker threads.
            let sleep_observer = (!self.minimal && cfg.lock.biometric_trigger.allows_wake()).then(start_sleep_observer);
            // Next, the marker: the shell holds a suspend back until it exists,
            // and theme/wallpaper/avatar loading below must not delay it.
            write_marker();
            let mut screen = build_screen_with_config(None, self.minimal, &cfg);
            screen.grace = grace::Grace::from_env();
            if let Some((sleep_rx, wake_fd)) = sleep_observer {
                screen.attach_sleep_observer(sleep_rx, wake_fd);
                if self.before_sleep {
                    screen.wake.on_event(wake::WakeEvent::Suspend, Instant::now());
                }
            }
            if let Some(state) = &self.keyboard {
                screen.keyboard(state);
            }
            self.screen = Some(screen);
        } else {
            write_marker();
        }
        if let Some(screen) = &mut self.screen {
            screen.locked();
        }
    }

    fn key(&mut self, key: KeyInput) {
        if let Some(screen) = &mut self.screen {
            screen.key(key);
        }
    }

    fn pointer_activity(&mut self) {
        if let Some(screen) = &mut self.screen {
            screen.pointer_activity();
        }
    }

    fn display_power(&mut self, power: DisplayPower) {
        if let Some(screen) = &mut self.screen {
            screen.display_power(power);
        }
    }

    fn keyboard(&mut self, state: &KeyboardState) {
        self.keyboard = Some(state.clone());
        if let Some(screen) = &mut self.screen {
            screen.keyboard(state);
        }
    }

    fn wake_fd(&self) -> Option<BorrowedFd<'_>> {
        self.screen.as_ref().and_then(LockApp::wake_fd)
    }

    fn update(&mut self, now: Instant) -> AppControl {
        let Some(screen) = &mut self.screen else { return AppControl::Continue };
        let control = screen.update(now);
        // The password was right: from here on the shell can't stop it.
        if !self.unlocking && screen.phase == Phase::Unlocking && screen.unlocking_with.is_none() {
            self.unlocking = true;
            grace::unlocking();
        }
        control
    }

    fn needs_redraw(&self) -> bool {
        self.screen.as_ref().is_some_and(LockApp::needs_redraw)
    }

    fn surface_needs_redraw(&self, surface: &SurfaceInfo) -> bool {
        self.screen.as_ref().is_some_and(|screen| screen.surface_needs_redraw(surface))
    }

    fn draw(&mut self, surface: &SurfaceInfo, pixmap: &mut PixmapMut<'_>, now: Instant) {
        match &mut self.screen {
            Some(screen) => screen.draw(surface, pixmap, now),
            None => pixmap.fill(tiny_skia::Color::BLACK),
        }
    }

    fn draw_region(
        &mut self,
        surface: &SurfaceInfo,
        pixmap: &mut PixmapMut<'_>,
        now: Instant,
        repair: Option<DamageRect>,
    ) -> DamageRect {
        match &mut self.screen {
            Some(screen) => screen.draw_region(surface, pixmap, now, repair),
            None => {
                pixmap.fill(tiny_skia::Color::BLACK);
                DamageRect::full(pixmap.width(), pixmap.height())
            }
        }
    }

    fn drawn(&mut self) {
        if let Some(screen) = &mut self.screen {
            screen.drawn();
        }
    }

    fn next_wakeup(&self, now: Instant) -> Duration {
        self.screen.as_ref().map_or(LOAD_POLL, |screen| screen.next_wakeup(now))
    }
}

/// Records that the session is locked (see [`locked_marker`]).
fn write_marker() {
    let marker = locked_marker();
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(marker, std::process::id().to_string());
}

/// How long a `mandara lock` asked for during an unlock waits for it to end,
/// so that it locks right after instead of being refused. The unlock's
/// animation takes a fraction of this.
const UNLOCK_WAIT: Duration = Duration::from_secs(5);

/// How often [`wait_for_unlock`] looks again: a frame or so of the animation.
const UNLOCK_POLL: Duration = Duration::from_millis(20);

/// Waits, up to [`UNLOCK_WAIT`], for the running locker to finish unlocking.
fn wait_for_unlock() {
    let deadline = Instant::now() + UNLOCK_WAIT;
    // Its marker is gone once the shell has asked for a lock after it: then
    // its claim names it.
    while adopt::marker_locker().or_else(grace::claimant).is_some() && Instant::now() < deadline {
        std::thread::sleep(UNLOCK_POLL);
    }
}

/// How long, after this shell's locker was refused, the locker that holds
/// the session instead gets to write its marker: it does so as the
/// compositor confirms its lock, about when the refusal arrives.
const WINNER_WAIT: Duration = Duration::from_secs(1);

/// Waits, up to [`WINNER_WAIT`], for the marker of the locker that took the
/// session when this shell's was refused, so that it is watched instead of
/// the session counting as unlocked.
fn wait_for_winner() {
    let deadline = Instant::now() + WINNER_WAIT;
    // A lock asked for meanwhile may have taken it over already (see
    // [`lock_with_grace`]), and removed its marker.
    while adopt::marker_holder().is_none() && !ADOPTED_LOCKER.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(UNLOCK_POLL);
    }
}

/// Exit code of a locker that failed while the session stayed locked.
pub const RELOCK_EXIT: i32 = 70;

// ─────────────────────────────── the user ───────────────────────────────

/// The locking user, through NSS (systemd-homed users are not in
/// `/etc/passwd`), else `$USER` and `$HOME`.
fn current_user() -> PasswdEntry {
    let uid = rustix::process::getuid().as_raw();
    mandara_services::accounts::passwd_entry(uid).unwrap_or_else(|| {
        let name = std::env::var("USER").unwrap_or_else(|_| uid.to_string());
        PasswdEntry { display: name.clone(), name, home: dirs::home_dir().unwrap_or_default() }
    })
}

/// Avatar candidates: AccountsService's `IconFile`, its icon directory,
/// then `~/.face` (same order as the greeter).
fn load_avatar(user: &PasswdEntry, size: u32) -> Option<Pixmap> {
    mandara_services::accounts::avatar_candidates(&user.name, Some(&user.home)).into_iter().find_map(|p| {
        let img = image::open(&p).ok()?;
        let side = img.width().min(img.height());
        let square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
        let rgba = square.resize_exact(size, size, image::imageops::FilterType::Lanczos3).to_rgba8();
        paint::pixmap_from_rgba(size, size, rgba.as_raw())
    })
}

/// A decoded backdrop and, when asked for, the picture's leading colour
/// and how light its top half is (0–1).
type LoadedWallpaper = (Pixmap, Option<(Color, f32)>);

/// Longest side of the picture behind the lock screen (blurred, then
/// stretched).
const BACKDROP_EDGE: u32 = 480;

/// Decodes, shrinks and blurs the wallpaper (off the UI thread); with
/// `seed`, also picks its leading colour from the small copy (Material's
/// ranking, before the blur).
fn load_wallpaper(path: PathBuf, sigma: f32, seed: bool) -> std::sync::mpsc::Receiver<LoadedWallpaper> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("mandara-lock-wallpaper".into()).spawn(move || {
        // A video wallpaper: its poster (first frame).
        let Ok(thumb) = crate::wallpaper::still(&path).and_then(|p| mandara_media::picture::thumbnail(&p, BACKDROP_EDGE).map_err(|e| e.to_string())) else { return };
        let lead = seed
            .then(|| {
                let lead = mandara_theme::material::extract_seeds_from_image(&thumb, 1).ok()?.first()?.color;
                Some((lead, mandara_theme::material::mean_luma(&thumb, material::LUMA_SHARE)))
            })
            .flatten();
        let small = thumb.into_rgba8();
        let blurred = if sigma > 0.0 { image::imageops::blur(&small, sigma) } else { small };
        if let Some(pm) = paint::pixmap_from_rgba(blurred.width(), blurred.height(), blurred.as_raw()) {
            let _ = tx.send((pm, lead));
        }
    });
    rx
}

fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(2).flat_map(char::to_uppercase).collect()
}

// ───────────────────────────── the screen ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Fonts {
    pub display: String,
    pub ui: String,
    pub arabic: String,
    pub fallbacks: Vec<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Checking,
    Unlocking,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum AttemptKind {
    Password,
    Passwordless,
}

#[derive(Clone, Debug, PartialEq)]
enum Note {
    Error(String),
    Info(String),
}

/// Multiply the RGB channels of a premultiplied frame by `1 - alpha`, leaving
/// its alpha alone: a black overlay on an opaque lock surface.
fn apply_soft_tint(pm: &mut PixmapMut<'_>, alpha: f32) {
    let full = DamageRect::full(pm.width(), pm.height());
    cache::apply_soft_tint_rect(pm, full, alpha);
}

pub struct LockScreen {
    demo: bool,
    palette: MandaraPalette,
    fonts: Fonts,
    clock_24h: bool,
    user: PasswdEntry,
    avatar: Option<Pixmap>,
    wallpaper: Option<Pixmap>,
    wallpaper_rx: Option<std::sync::mpsc::Receiver<LoadedWallpaper>>,
    backgrounds: HashMap<(u32, u32), Pixmap>,
    text: TextPainter,
    auth: AuthWorker,
    /// What is typed; [`Zeroizing`] wipes it when the screen goes away too.
    password: Zeroizing<String>,
    /// When each typed character arrived (symbol pop-in); also its count.
    typed: Vec<Instant>,
    /// Picks the symbols' shapes; renewed when a new entry starts.
    symbol_seed: u64,
    /// Deleted symbols fading out.
    fades: Fades,
    /// Right-to-left language: symbols start at the field's right.
    rtl: bool,
    /// Dots shown while checking (the password itself is gone already).
    checking_len: usize,
    /// When the running password check started (while `phase` is `Checking`).
    checking_since: Option<Instant>,
    spinner_elapsed: f32,
    /// Deadline after which an unanswered PAM prompt is abandoned unless a key
    /// press resets it (set while `active_prompt` is `Some` and `phase` is `Idle`).
    prompt_deadline: Option<Instant>,
    attempt_kind: Option<AttemptKind>,
    active_prompt: Option<PamPrompt>,
    phase: Phase,
    note: Option<Note>,
    keyboard: KeyboardState,
    clock: FrameClock,
    reveal: SpringValue<f32>,
    shake: SpringValue<f32>,
    exit: SpringValue<f32>,
    flash: SpringValue<f32>,
    started: Instant,
    /// The clock face as of the last frame ([`crate::widgets::clock::local_stamp`]).
    stamp: Option<i64>,
    dirty: bool,
    animating: bool,
    deadline: Option<Instant>,
    attempts: u32,
    /// Lock grace period (`idle.lock_grace_s`, automatic locks only): any
    /// input this soon after the lock is confirmed unlocks without a password.
    grace: Option<grace::Grace>,
    /// The grace the running unlock relies on, claimed when it completes.
    unlocking_with: Option<grace::Grace>,
    /// Configurable look (`[lock]`).
    look: look::LockLook,
    widgets: crate::backdrop::widgets::passive::Canvas,
    /// The Material You design's scalloped avatar: toward a circle (0 =
    /// scalloped) and its turn from keystrokes (radians).
    morph: SpringValue<f32>,
    spin: SpringValue<f32>,
    /// How light the wallpaper's top half is (Material You only): a light
    /// one gets a deeper scrim so the clock stays readable.
    wallpaper_luma: Option<f32>,
    /// Opacity of the software-brightness overlay captured when this locker
    /// started (`MANDARA_SOFT_BRIGHTNESS_ALPHA`).
    soft_alpha: f32,
    /// Wake-only safety guard: starts disarmed on lock, arms only after
    /// suspend or display-off, and fires at most once per wake.
    wake: wake::WakeGuard,
    /// Suspend/resume signals from [`mandara_services::sleep::observe_sleep`]
    /// (only attached in real locks when `biometric_trigger == OnWake`).
    sleep_rx: Option<std::sync::mpsc::Receiver<SleepEvent>>,
    /// Eventfd paired with `sleep_rx` so `PrepareForSleep` wakes the Wayland
    /// `poll` loop immediately without idle polling.
    wake_fd: Option<Arc<wake::WakeFd>>,
    /// Biometric scan indicator state machine, springs and vector painter.
    scan: scan::ScanIndicator,
    /// Tier 1 static baseline biometric modality (reset at the start of every
    /// passwordless attempt before Tier 2 PAM messages arrive).
    default_modality: ScanModality,
    /// When `true` (explicit `--demo-biometric`), Tier 2 PAM message inference
    /// will not override [`Self::default_modality`].
    modality_locked: bool,
    /// Whether the active attempt has received any live PAM info/error message,
    /// distinguishing a real biometric miss from an instant password-only handover.
    saw_pam_message: bool,
    /// Active `--demo-scan` preview mode, if any (`None` on real locks).
    demo_scan: Option<DemoScanMode>,
    /// Scripted demo scan queued to start once the demo surface reports `locked()`.
    pending_demo_scan: Option<DemoScanMode>,
    /// `true` when `--demo --demo-biometric <modality>` was explicitly supplied.
    demo_biometric_explicit: bool,
    /// Cancellation handle for [`DemoAuthenticator`] waits (`None` on real locks).
    demo_cancel: Option<DemoCancel>,
    /// Per-output settled static-scene caches and unfocused-output metadata.
    output_scenes: Vec<cache::OutputSceneEntry>,
    /// Monotonic counter for LRU eviction of [`Self::output_scenes`].
    scene_visits: u64,
    /// Last sysfs battery reading and when it was sampled.
    cached_battery: Option<(Instant, Option<(u8, bool)>)>,
    /// Cached formatted clock/date strings for the current wall-clock boundary.
    cached_clock: Option<cache::ClockTextCache>,
}

impl Drop for LockScreen {
    fn drop(&mut self) {
        if let Some(cancel) = &self.demo_cancel {
            cancel.cancel();
        }
    }
}

/// Size of the line under the clock, the room between its parts and what it
/// keeps free beside it (logical px).
const INFO_TEXT: f32 = 14.0;
const INFO_GAP: f32 = 28.0;
const INFO_MARGIN: f32 = 24.0;

/// The parts of the line under the clock from left to right, each with its
/// width (`pad` included), `gap` apart. A track's title that would leave
/// `room` ends in "…".
fn info_parts(text: &mut TextPainter, look: &look::LockLook, rtl: bool, font: &Font<'_>, room: f32, pad: f32, gap: f32) -> smallvec::SmallVec<[(String, f32); 3]> {
    let mut parts = look.info_parts();
    let gaps = (pad + gap) * parts.len() as f32 - gap;
    let others: f32 = parts.iter().filter(|(_, track)| !track).map(|(part, _)| text.measure(part, font).0).sum();
    if rtl {
        parts.reverse();
    }
    parts
        .into_iter()
        .map(|(part, track)| {
            let part = if track { text.shortened(part, font, room - gaps - others) } else { part };
            let width = text.measure(&part, font).0 + pad;
            (part, width)
        })
        .collect()
}

impl LockScreen {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        demo: bool,
        palette: MandaraPalette,
        fonts: Fonts,
        clock_24h: bool,
        user: PasswdEntry,
        auth: AuthWorker,
        wallpaper: Option<PathBuf>,
        deadline: Option<Instant>,
    ) -> Self {
        let mut reveal = SpringValue::new(0.0, REVEAL);
        reveal.set_target(1.0);
        let mut flash = SpringValue::new(0.0, SpringConfig::critical(90.0));
        let mut text = TextPainter::new();
        text.set_fallbacks(&fonts.arabic, &fonts.fallbacks);
        flash.set_target(0.0);
        Self {
            demo,
            palette,
            fonts,
            clock_24h,
            avatar: None,
            wallpaper: None,
            wallpaper_rx: wallpaper.filter(|p| p.is_file()).map(|p| load_wallpaper(p, look::LockLook::default().blur_sigma(), false)),
            look: look::LockLook::default(),
            widgets: Default::default(),
            backgrounds: HashMap::new(),
            text,
            auth,
            password: Zeroizing::new(String::with_capacity(MAX_PASSWORD)),
            typed: Vec::new(),
            symbol_seed: symbols::seed_from_clock(),
            fades: Fades::default(),
            rtl: mandara_i18n::language().is_rtl(),
            checking_len: 0,
            checking_since: None,
            spinner_elapsed: 0.0,
            prompt_deadline: None,
            attempt_kind: None,
            active_prompt: None,
            phase: Phase::Idle,
            note: None,
            keyboard: KeyboardState::default(),
            clock: FrameClock::new(),
            reveal,
            shake: SpringValue::new(0.0, SHAKE),
            exit: SpringValue::new(0.0, EXIT),
            flash,
            started: Instant::now(),
            stamp: None,
            dirty: true,
            animating: true,
            deadline,
            attempts: 0,
            grace: None,
            unlocking_with: None,
            user,
            morph: SpringValue::new(0.0, material::spring(crate::components::motion::Feel::DefaultSpatial)),
            spin: SpringValue::new(0.0, material::spring(crate::components::motion::Feel::FastSpatial)),
            wallpaper_luma: None,
            soft_alpha: 0.0,
            wake: wake::WakeGuard::new(),
            sleep_rx: None,
            wake_fd: None,
            scan: scan::ScanIndicator::new(),
            default_modality: ScanModality::Generic,
            modality_locked: false,
            saw_pam_message: false,
            demo_scan: None,
            pending_demo_scan: None,
            demo_biometric_explicit: false,
            demo_cancel: None,
            output_scenes: Vec::new(),
            scene_visits: 0,
            cached_battery: None,
            cached_clock: None,
        }
    }

    /// Whether the entrance reveal and unlock exit springs have both settled
    /// at full presence (`lift == 0`, `alpha == 1`, `presence == 1`).
    fn is_settled(&self) -> bool {
        !self.reveal.is_animating()
            && !self.exit.is_animating()
            && self.reveal.value() == 1.0
            && self.exit.value() == 0.0
    }

    /// Reads the system battery at most once per [`BATTERY_REFRESH`] when
    /// `show_battery` is enabled, avoiding per-frame sysfs reads.
    fn battery_status(&mut self, now: Instant) -> Option<(u8, bool)> {
        if !self.look.cfg.show_battery {
            return None;
        }
        if let Some((at, value)) = self.cached_battery
            && now.saturating_duration_since(at) < BATTERY_REFRESH
        {
            return value;
        }
        let value = look::battery();
        self.cached_battery = Some((now, value));
        value
    }

    /// Ensures [`Self::cached_clock`] matches `self.stamp` and the active
    /// formatting settings, short-circuiting without calling
    /// `chrono::Local::now()` or allocating on 120 Hz frames within the same
    /// clock tick.
    fn ensure_clock_text(&mut self) {
        let lang = mandara_i18n::language();
        if let Some(stamp) = self.stamp
            && let Some(cached) = &self.cached_clock
            && cached.stamp == stamp
            && cached.clock_24h == self.clock_24h
            && cached.custom_time == self.look.custom_time
            && cached.show_date == self.look.cfg.show_date
            && cached.lang == lang
            && cached.time_pattern == self.look.time_pattern
            && cached.date_pattern == self.look.date_pattern
        {
            return;
        }
        use chrono::Timelike as _;
        let local = chrono::Local::now();
        let stamp = crate::widgets::clock::local_stamp(&local, self.ticks_seconds());
        self.stamp = Some(stamp);
        let time_text = crate::widgets::clock::format_with(&local, &self.look.time_pattern, LOCK_TIME_FALLBACK);
        let ampm = if self.look.custom_time || self.clock_24h {
            None
        } else {
            let (pm, _) = local.hour12();
            Some(if pm { "PM".into() } else { "AM".into() })
        };
        let date_text = self.look.cfg.show_date.then(|| match &self.look.date_pattern {
            Some(pattern) => crate::widgets::clock::format_with(&local, pattern, t("%A, %-d %B")),
            None => crate::widgets::clock::localized(&local, t("%A, %-d %B")),
        });
        self.cached_clock = Some(cache::ClockTextCache {
            stamp,
            time_pattern: self.look.time_pattern.clone(),
            date_pattern: self.look.date_pattern.clone(),
            clock_24h: self.clock_24h,
            custom_time: self.look.custom_time,
            show_date: self.look.cfg.show_date,
            lang,
            time_text,
            ampm,
            date_text,
        });
    }

    /// Builds a borrowed [`cache::StaticSceneInput`] from the current screen
    /// state so blank, unfocused, and focused cache branches cannot drift.
    fn static_scene_input<'a>(
        &'a self,
        info: &SurfaceInfo,
        (width, height): (u32, u32),
        focused: bool,
        (time_text, ampm, date_text): (&'a str, Option<&'a str>, Option<&'a str>),
        battery: Option<(u8, bool)>,
    ) -> cache::StaticSceneInput<'a> {
        cache::StaticSceneInput {
            width,
            height,
            logical_width: info.width,
            logical_height: info.height,
            scale_bits: info.scale.to_bits(),
            focused,
            demo: self.demo,
            rtl: self.rtl,
            clock_24h: self.clock_24h,
            lang: mandara_i18n::language(),
            palette: &self.palette,
            fonts: &self.fonts,
            user_display: &self.user.display,
            look: &self.look,
            wallpaper_sig: cache::pixmap_signature(self.wallpaper.as_ref()),
            wallpaper_luma_bits: self.wallpaper_luma.map(f32::to_bits),
            avatar_sig: focused.then(|| cache::pixmap_signature(self.avatar.as_ref())).flatten(),
            widgets_rev: self.widgets.revision(),
            time_text,
            ampm,
            date_text,
            keyboard_layout: if focused { &self.keyboard.layout } else { "" },
            battery,
        }
    }

    /// Inserts or updates `scene` in [`Self::output_scenes`], evicting the
    /// least recently used entry when at [`cache::MAX_OUTPUT_SCENES`].
    fn store_output_scene(&mut self, info: &SurfaceInfo, scene: cache::OutputScene) {
        if let Some(entry) = self.output_scenes.iter_mut().find(|e| e.matches_surface(info)) {
            entry.scene = scene;
            return;
        }
        if self.output_scenes.len() >= cache::MAX_OUTPUT_SCENES
            && let Some((oldest_idx, _)) = self.output_scenes.iter().enumerate().min_by_key(|(_, e)| e.scene.last_used)
        {
            self.output_scenes.swap_remove(oldest_idx);
        }
        self.output_scenes.push(cache::OutputSceneEntry {
            output: info.output.clone(),
            logical_width: info.width,
            logical_height: info.height,
            scene,
        });
    }

    /// Whether the lock screen plays the hardware-aware biometric animation
    /// (off by default for instant unlock; enabled via `[lock] biometric_animation`
    /// or explicitly when previewing with `--demo --demo-scan` or `--demo --demo-biometric`).
    fn biometric_animation_enabled(&self) -> bool {
        self.look.cfg.biometric_animation
            || (self.demo && (self.demo_scan.is_some() || self.demo_biometric_explicit))
    }

    /// Whether a passwordless / biometric check is currently driving the
    /// biometric scan indicator (returns `false` when `biometric_animation` is
    /// disabled so the trailing badge keeps its clean checking spinner).
    pub(super) fn is_biometric_scanning(&self) -> bool {
        self.phase == Phase::Checking
            && self.attempt_kind == Some(AttemptKind::Passwordless)
            && self.scan.state() == scan::ScanState::Scanning
    }

    /// Status text shown while checking before the PAM module sends its own message.
    pub(super) fn checking_label(&self) -> &'static str {
        if self.attempt_kind == Some(AttemptKind::Passwordless) {
            t("Verifying…")
        } else {
            t("Checking…")
        }
    }

    /// `--demo --demo-scan scan` stays cleanly in the scanning state for the
    /// full preview timeout instead of racing [`AUTH_TIMEOUT`].
    fn skips_auth_timeout(&self) -> bool {
        self.demo && self.demo_scan == Some(DemoScanMode::Scan) && self.attempt_kind == Some(AttemptKind::Passwordless)
    }

    /// Connects a background `PrepareForSleep` receiver and optional wake fd
    /// (only used when `biometric_trigger == OnWake`).
    fn attach_sleep_observer(&mut self, rx: std::sync::mpsc::Receiver<SleepEvent>, wake_fd: Option<Arc<wake::WakeFd>>) {
        self.sleep_rx = Some(rx);
        self.wake_fd = wake_fd;
    }

    /// Feeds one wake-related transition through [`wake::WakeGuard`] and
    /// starts a passwordless check only when `OnWake` is active, the guard
    /// permits a wake scan, and the user is not already typing or answering
    /// an active PAM prompt.
    fn on_wake_event(&mut self, event: wake::WakeEvent, now: Instant) {
        if self.demo || !self.look.cfg.biometric_trigger.allows_wake() {
            return;
        }
        if !self.wake.on_event(event, now) {
            return;
        }
        // Typing always wins: never interrupt an in-progress typed password,
        // an active PAM prompt, an ongoing check, an unlocking screen, or an
        // active grace window.
        if self.phase != Phase::Idle
            || self.active_prompt.is_some()
            || !self.password.is_empty()
            || self.grace.as_ref().is_some_and(grace::Grace::holds)
        {
            return;
        }
        self.start_passwordless();
    }

    /// The shell passes the current software-brightness alpha when it spawns
    /// the locker; brightness can't normally change while the screen is locked.
    pub fn set_soft_alpha(&mut self, alpha: f32) {
        let clamped = if alpha.is_nan() { 0.0 } else { alpha.clamp(0.0, 1.0) };
        if clamped.to_bits() != self.soft_alpha.to_bits() {
            self.soft_alpha = clamped;
            self.dirty = true;
        }
    }

    /// Applies the configured look and starts loading its background.
    pub fn set_look(&mut self, look: look::LockLook, background: Option<PathBuf>) {
        if let Some(tokens) = look.cfg.design.tokens()
            && let Some(theme) = mandara_theme::catalog::find(tokens.preset) {
                self.palette = theme.palette(!tokens.light);
                if let Ok(accent) = Color::from_hex(tokens.accent) {
                    self.palette.primary = accent;
                    self.palette.rederive_accents();
                }
                // Its small text sits on the wallpaper, not on a card: the
                // quiet ink of a card would fade into it.
                if look.cfg.design == mandara_config::desktop::LockDesign::Meridian {
                    self.palette.on_surface_variant = self.palette.on_surface;
                }
        }
        let seed = look.cfg.design == mandara_config::desktop::LockDesign::MaterialYou;
        self.wallpaper_rx = background.filter(|p| p.is_file()).map(|p| load_wallpaper(p, look.blur_sigma(), seed));
        self.wallpaper = None;
        self.clock_24h = look.clock_24h;
        self.look = look;
        self.backgrounds.clear();
        self.dirty = true;
    }

    fn reject(&mut self, note: Note) {
        self.reject_with_shake(note, WRONG_PASSWORD_SHAKE);
    }

    fn reject_with_shake(&mut self, note: Note, shake_velocity: f32) {
        if !self.look.reduced_motion {
            self.shake.add_velocity([shake_velocity, 0.0, 0.0, 0.0]);
        }
        self.flash.snap_to(1.0);
        self.flash.set_target(0.0);
        self.note = Some(note);
        self.dirty = true;
    }

    /// Gently hands back from a missed biometric scan to a live PAM prompt
    /// without overwriting any error or status message the module just sent.
    fn biometric_miss(&mut self, now: Instant) {
        if self.biometric_animation_enabled() {
            self.scan.miss(now, self.look.reduced_motion);
        }
        if !self.look.reduced_motion {
            self.shake.add_velocity([scan::BIOMETRIC_MISS_SHAKE, 0.0, 0.0, 0.0]);
        }
        self.flash.snap_to(1.0);
        self.flash.set_target(0.0);
        self.dirty = true;
    }

    fn clear_password(&mut self) {
        // The whole buffer, spare capacity (backspaced characters) included.
        self.password.zeroize();
        self.typed.clear();
        self.fades.clear();
    }

    /// Pops and fades play unless motion is reduced.
    fn animate_symbols(&self) -> bool {
        !self.look.reduced_motion
    }

    fn submit(&mut self) {
        if let Some(prompt) = self.active_prompt.clone() {
            if prompt.secret && self.password.is_empty() {
                self.reject(Note::Info(t("Type your password").into()));
                return;
            }
            let shown = self.typed.len();
            // The typed buffer itself goes to the worker (wiped there), without
            // a copy; a fresh one with room takes its place, so typing never
            // reallocates (and strands) secret bytes.
            let answer = std::mem::take(&mut self.password);
            self.password.reserve(MAX_PASSWORD);
            self.clear_password();
            match self.auth.respond(answer) {
                Ok(()) => {
                    self.scan.cancel(self.look.reduced_motion);
                    self.attempt_kind = Some(AttemptKind::Password);
                    self.saw_pam_message = false;
                    self.checking_len = shown;
                    self.checking_since = Some(Instant::now());
                    self.spinner_elapsed = 0.0;
                    self.prompt_deadline = None;
                    self.phase = Phase::Checking;
                    self.note = None;
                    self.dirty = true;
                }
                Err(err) => {
                    tracing::error!("lock screen: sending the authentication response failed: {err}");
                    self.abandon_attempt(Some(Note::Error(t("The password check failed — try again").into())));
                }
            }
            return;
        }
        if self.password.is_empty() {
            if self.look.cfg.biometric_trigger.allows_enter()
                || (self.demo && self.demo_biometric_explicit)
            {
                self.start_passwordless();
            } else {
                self.reject(Note::Info(t("Type your password").into()));
            }
            return;
        }
        let shown = self.typed.len();
        // The typed buffer itself goes to the worker (wiped there), without
        // a copy; a fresh one with room takes its place, so typing never
        // reallocates (and strands) secret bytes.
        let password = std::mem::take(&mut self.password);
        self.password.reserve(MAX_PASSWORD);
        self.clear_password();
        match self.auth.submit(&self.user.name, password) {
            Ok(()) => {
                self.scan.cancel(self.look.reduced_motion);
                self.attempt_kind = Some(AttemptKind::Password);
                self.saw_pam_message = false;
                self.checking_len = shown;
                self.checking_since = Some(Instant::now());
                self.spinner_elapsed = 0.0;
                self.prompt_deadline = None;
                self.phase = Phase::Checking;
                self.note = None;
                self.attempts += 1;
            }
            Err(err) => {
                tracing::error!("lock screen: starting the password check failed: {err}");
                self.reject(Note::Error(t("The password check failed — try again").into()));
            }
        }
    }

    /// Starts a passwordless PAM check (fingerprint, face, security key, etc.)
    /// when idle with no active follow-up prompt.
    pub(super) fn start_passwordless(&mut self) {
        if self.phase != Phase::Idle || self.active_prompt.is_some() {
            return;
        }
        self.clear_password();
        match self.auth.start_passwordless(&self.user.name) {
            Ok(()) => {
                let now = Instant::now();
                self.attempt_kind = Some(AttemptKind::Passwordless);
                self.saw_pam_message = false;
                self.checking_len = 0;
                self.checking_since = Some(now);
                self.spinner_elapsed = 0.0;
                self.prompt_deadline = None;
                self.phase = Phase::Checking;
                self.note = None;
                self.attempts += 1;
                if self.biometric_animation_enabled() {
                    self.scan.begin_scan(self.default_modality, self.look.reduced_motion);
                }
                self.dirty = true;
            }
            Err(err) => {
                tracing::error!("lock screen: starting passwordless authentication failed: {err}");
                self.reject(Note::Error(t("The password check failed — try again").into()));
            }
        }
    }

    /// Gives up on the running authentication attempt (cancelled, timed out
    /// or its worker died) and returns to the password field. The next attempt
    /// gets a fresh worker; `note` says why, if the user should be told.
    fn abandon_attempt(&mut self, note: Option<Note>) {
        if let Some(cancel) = &self.demo_cancel {
            cancel.cancel();
        }
        self.auth.abandon();
        self.scan.cancel(self.look.reduced_motion);
        self.clear_password();
        self.phase = Phase::Idle;
        self.spinner_elapsed = 0.0;
        self.attempt_kind = None;
        self.saw_pam_message = false;
        self.active_prompt = None;
        self.checking_since = None;
        self.prompt_deadline = None;
        self.checking_len = 0;
        match note {
            Some(note) => self.reject(note),
            None => {
                self.note = None;
                self.dirty = true;
            }
        }
    }

    /// Where the running authentication attempt stands at `now`: drains live
    /// messages and prompts, takes its final answer, or gives up when its
    /// worker ended, a check ran past [`AUTH_TIMEOUT`], or an unanswered
    /// prompt sat idle past [`PROMPT_IDLE_TIMEOUT`].
    fn poll_attempt(&mut self, now: Instant) {
        loop {
            match self.auth.poll() {
                AuthPoll::Event(AuthEvent::Message { text, is_error }) => {
                    self.saw_pam_message = true;
                    if !is_error
                        && self.scan.state() == scan::ScanState::Scanning
                        && !self.modality_locked
                        && let Some(detected) = scan::infer_modality_from_message(&text)
                    {
                        self.scan.set_modality(detected);
                    }
                    self.note = Some(if is_error { Note::Error(text) } else { Note::Info(text) });
                    self.dirty = true;
                }
                AuthPoll::Event(AuthEvent::Prompt(prompt)) => {
                    let was_passwordless = self.attempt_kind == Some(AttemptKind::Passwordless);
                    let had_biometric_activity = self.saw_pam_message
                        || self.checking_since.is_some_and(|since| now.saturating_duration_since(since) >= BIOMETRIC_MISS_MIN_ELAPSED);
                    self.attempt_kind = None;
                    self.saw_pam_message = false;
                    self.phase = Phase::Idle;
                    self.checking_since = None;
                    self.spinner_elapsed = 0.0;
                    self.checking_len = 0;
                    self.clear_password();
                    self.active_prompt = Some(prompt);
                    self.prompt_deadline = Some(now + PROMPT_IDLE_TIMEOUT);
                    if was_passwordless && had_biometric_activity {
                        self.biometric_miss(now);
                    } else {
                        if was_passwordless {
                            self.scan.cancel(self.look.reduced_motion);
                        }
                        self.dirty = true;
                    }
                    break;
                }
                AuthPoll::Event(AuthEvent::Done(result)) => {
                    self.checking_since = None;
                    self.prompt_deadline = None;
                    self.finish_attempt(result, now);
                    self.dirty = true;
                    break;
                }
                AuthPoll::Lost => {
                    tracing::error!("lock screen: the password check worker ended without an answer");
                    self.abandon_attempt(Some(Note::Error(t("The password check failed — try again").into())));
                    break;
                }
                AuthPoll::Pending => {
                    if self.phase == Phase::Checking
                        && !self.skips_auth_timeout()
                        && self.checking_since.is_some_and(|since| now.saturating_duration_since(since) >= AUTH_TIMEOUT)
                    {
                        tracing::warn!("lock screen: the password check took longer than {AUTH_TIMEOUT:?}; giving up on it");
                        self.abandon_attempt(Some(Note::Error(t("The password check took too long — try again").into())));
                    } else if self.phase == Phase::Idle && self.prompt_deadline.is_some_and(|deadline| now >= deadline) {
                        tracing::info!("lock screen: PAM prompt timed out after {PROMPT_IDLE_TIMEOUT:?} without input");
                        self.abandon_attempt(None);
                    }
                    break;
                }
            }
        }
    }

    fn finish_attempt(&mut self, result: AuthResult, now: Instant) {
        let was_passwordless = self.attempt_kind == Some(AttemptKind::Passwordless);
        self.attempt_kind = None;
        self.saw_pam_message = false;
        self.active_prompt = None;
        self.prompt_deadline = None;
        self.clear_password();
        self.spinner_elapsed = 0.0;
        if result.ok {
            self.phase = Phase::Unlocking;
            self.note = None;
            if was_passwordless && self.biometric_animation_enabled() {
                self.scan.succeed(now, self.look.reduced_motion);
                // Under reduced motion `succeed` skips `MATCH_HOLD` so the exit
                // starts at once; otherwise `exit` waits until the hold elapses.
                if self.scan.hold_deadline().is_none() {
                    self.exit.set_target(1.0);
                }
            } else {
                self.scan.cancel(self.look.reduced_motion);
                self.exit.set_target(1.0);
            }
            return;
        }
        self.phase = Phase::Idle;
        self.checking_len = 0;
        // A module's own message (e.g. pam_faillock's lockout notice) says
        // more than the generic reason.
        let text = result
            .messages
            .iter()
            .rev()
            .find(|(_, error)| *error)
            .map(|(m, _)| m.clone())
            .or(result.error)
            .unwrap_or_else(|| {
                if was_passwordless {
                    t("Couldn't verify. Enter your password.").into()
                } else {
                    t("Wrong password").into()
                }
            });
        if was_passwordless {
            if self.biometric_animation_enabled() {
                self.scan.miss(now, self.look.reduced_motion);
            }
            self.reject_with_shake(Note::Error(text), scan::BIOMETRIC_MISS_SHAKE);
        } else {
            self.scan.cancel(self.look.reduced_motion);
            self.reject(Note::Error(text));
        }
    }

    #[cfg(test)]
    pub(super) fn field_prompt(&self) -> &str {
        resolve_field_prompt(self.active_prompt.as_ref(), &self.look)
    }

    pub(super) fn is_secret_input(&self) -> bool {
        self.active_prompt.as_ref().is_none_or(|prompt| prompt.secret)
    }

    /// The pattern the clock is drawn with (the fallback when the
    /// configured one is invalid).
    fn clock_pattern(&self) -> &str {
        if crate::widgets::clock::valid_pattern(&self.look.time_pattern) { &self.look.time_pattern } else { LOCK_TIME_FALLBACK }
    }

    /// Whether something on screen changes every second (the clock's
    /// pattern or a clock widget shows seconds); else the face changes once
    /// a minute, and the idle screen only wakes (and repaints) that often.
    fn ticks_seconds(&self) -> bool {
        crate::widgets::clock::shows_seconds(self.clock_pattern()) || crate::backdrop::widgets::passive::ticks_seconds(&self.look.cfg.widgets)
    }

    /// The scrimmed, blurred wallpaper (or palette glow field) for one
    /// surface size, with anti-banding grain. Cached per size.
    fn background(&mut self, w: u32, h: u32) -> &Pixmap {
        let palette = &self.palette;
        let wallpaper = &self.wallpaper;
        let solid = self.look.cfg.background == mandara_config::desktop::LockBackground::Color;
        let design = self.look.cfg.design;
        let dim = self.look.cfg.dim.clamp(0.0, 1.0);
        let extra = material::extra_scrim(self.wallpaper_luma.filter(|_| self.look.cfg.design == mandara_config::desktop::LockDesign::MaterialYou));
        self.backgrounds.entry((w, h)).or_insert_with(|| {
            let backdrop = design.tokens().and_then(|tokens| Color::from_hex(tokens.backdrop).ok()).unwrap_or(palette.surface_dim);
            // Sizes are clamped to ≥ 1 px, for which `Pixmap::new` cannot fail.
            let mut pm = Pixmap::new(w.max(1), h.max(1)).expect("non-empty surface");
            let (fw, fh) = (w as f32, h as f32);
            {
                let mut m = pm.as_mut();
                m.fill(paint::skia(backdrop, 1.0));
                match wallpaper {
                    Some(img) => paint::image_cover(&mut m, img),
                    None if solid => {}
                    None => {
                        paint::glow(&mut m, fw * 0.18, fh * 0.22, fw * 0.62, paint::skia(palette.primary, 0.34));
                        paint::glow(&mut m, fw * 0.88, fh * 0.82, fw * 0.55, paint::skia(palette.tertiary, 0.28));
                        paint::glow(&mut m, fw * 0.62, fh * 0.05, fw * 0.42, paint::skia(palette.accent_gradient_end, 0.22));
                    }
                }
                // Scrim: keeps text legible on any wallpaper, deeper toward
                // the pill.
                // `lock.dim` sets the scrim (default 0.35 → the original 0.34 → 0.66 ramp).
                let scrim = paint::linear((0.0, 0.0), (0.0, fh), paint::skia(palette.surface_dim, dim * SCRIM_TOP), paint::skia(palette.surface_dim, (dim * SCRIM_BOTTOM).min(1.0)));
                if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, fw, fh) {
                    m.fill_rect(rect, &scrim, tiny_skia::Transform::identity(), None);
                    if extra > 0.0 {
                        m.fill_rect(rect, &paint::solid(palette.surface_dim, extra), tiny_skia::Transform::identity(), None);
                    }
                    let vignette = self.look.cfg.vignette();
                    if vignette > 0.001
                        && let Some(shader) = tiny_skia::RadialGradient::new(
                            tiny_skia::Point::from_xy(0.0, 0.0),
                            tiny_skia::Point::from_xy(0.0, 0.0),
                            1.0,
                            vec![
                                tiny_skia::GradientStop::new(0.0, tiny_skia::Color::TRANSPARENT),
                                tiny_skia::GradientStop::new(0.45, tiny_skia::Color::TRANSPARENT),
                                tiny_skia::GradientStop::new(1.0, paint::skia(Color::hex("#000000"), vignette * 0.72)),
                            ],
                            tiny_skia::SpreadMode::Pad,
                            tiny_skia::Transform::from_row(fw * 0.56, 0.0, 0.0, fh * 0.56, fw / 2.0, fh / 2.0),
                        )
                    {
                        let vp = tiny_skia::Paint { shader, ..Default::default() };
                        m.fill_rect(rect, &vp, tiny_skia::Transform::identity(), None);
                    }
                }
                if design == mandara_config::desktop::LockDesign::Meridian {
                    let wash = material::paper_wash(&pm, palette.surface_dim);
                    if wash > 0.0 {
                        pm.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, fw, fh).expect("a sized surface"), &paint::solid(palette.surface_dim, wash), tiny_skia::Transform::identity(), None);
                    }
                }
                let mut m = pm.as_mut();
                // A faint primary bloom behind the clock.
                paint::glow(&mut m, fw * 0.5, fh * 0.26, fw.min(fh) * 0.55, paint::skia(palette.primary_glow, 0.10));
                paint::grain(&mut m, 0.015);
            }
            pm
        })
    }

    /// Inside the grace window: any input unlocks (no password). Returns
    /// whether it did.
    fn in_grace(&mut self) -> bool {
        let inside = self.phase == Phase::Idle && self.active_prompt.is_none() && self.grace.as_ref().is_some_and(grace::Grace::holds);
        if inside {
            self.unlocking_with = self.grace.take();
            self.finish_attempt(AuthResult { ok: true, error: None, messages: Vec::new() }, Instant::now());
            self.dirty = true;
        }
        inside
    }

    fn dots_visible(&self) -> usize {
        if self.phase == Phase::Checking || self.phase == Phase::Unlocking { self.checking_len } else { self.typed.len() }
    }
}

impl LockApp for LockScreen {
    fn key(&mut self, key: KeyInput) {
        // Esc leaves an attempt that will not finish; typing during a
        // passwordless check cancels it and starts a password instead. Other
        // keys wait for the check's answer.
        if self.phase == Phase::Checking {
            if key.keysym == keys::ESCAPE {
                if self.demo {
                    self.deadline = Some(Instant::now());
                } else {
                    self.abandon_attempt(None);
                }
                return;
            }
            let printable_interrupt = self.attempt_kind == Some(AttemptKind::Passwordless)
                && !key.ctrl
                && !key.alt
                && !matches!(key.keysym, keys::RETURN | keys::KP_ENTER | keys::BACKSPACE)
                && key.utf8.chars().any(|c| !c.is_control());
            if printable_interrupt {
                self.abandon_attempt(None);
            } else {
                return;
            }
        }
        if self.phase != Phase::Idle {
            return;
        }
        if self.in_grace() {
            return;
        }
        if self.active_prompt.is_some() {
            let now = Instant::now();
            // Keys can arrive before the update that notices the deadline: a
            // prompt that ran out is over, and a key doesn't bring it back.
            if self.prompt_deadline.is_some_and(|deadline| now >= deadline) {
                self.abandon_attempt(None);
                return;
            }
            self.prompt_deadline = Some(now + PROMPT_IDLE_TIMEOUT);
        }
        self.dirty = true;
        match key.keysym {
            keys::ESCAPE => {
                if self.demo {
                    self.deadline = Some(Instant::now());
                } else if self.active_prompt.is_some() {
                    self.abandon_attempt(None);
                } else {
                    self.clear_password();
                    self.note = None;
                    self.scan.cancel(self.look.reduced_motion);
                }
            }
            keys::RETURN | keys::KP_ENTER => self.submit(),
            keys::BACKSPACE => {
                if key.ctrl {
                    self.clear_password();
                } else if self.password.pop().is_some() {
                    self.typed.pop();
                    if self.is_secret_input() {
                        self.fades.push(self.typed.len(), Instant::now());
                    }
                }
            }
            _ if key.ctrl && key.utf8 == "\u{15}" || key.ctrl && key.utf8.eq_ignore_ascii_case("u") => self.clear_password(),
            _ if key.ctrl || key.alt => {}
            _ => {
                let printable: String = key.utf8.chars().filter(|c| !c.is_control()).collect();
                if !printable.is_empty() && self.scan.is_active() {
                    self.scan.cancel(self.look.reduced_motion);
                }
                for c in printable.chars() {
                    if self.password.len() + c.len_utf8() > MAX_PASSWORD {
                        break;
                    }
                    self.password.push(c);
                    if self.typed.is_empty() {
                        // A new entry: a new sequence of shapes.
                        self.symbol_seed = symbols::next_seed(self.symbol_seed);
                    }
                    self.fades.typed(self.typed.len());
                    self.typed.push(Instant::now());
                    if self.look.cfg.design == mandara_config::desktop::LockDesign::MaterialYou {
                        let turn = self.spin.target() + material::SPIN_PER_KEY;
                        self.spin.set_target(turn);
                    }
                    if matches!(self.note, Some(Note::Info(_))) {
                        self.note = None;
                    }
                }
            }
        }
    }

    fn locked(&mut self) {
        if let Some(grace) = &mut self.grace {
            grace.start();
        }
        if self.demo && self.pending_demo_scan.take().is_some() {
            self.start_passwordless();
        }
    }

    fn pointer_activity(&mut self) {
        self.in_grace();
    }

    fn display_power(&mut self, power: DisplayPower) {
        let event = match power {
            DisplayPower::Off => wake::WakeEvent::DisplayOff,
            DisplayPower::On => wake::WakeEvent::DisplayOn,
        };
        self.on_wake_event(event, Instant::now());
    }

    fn keyboard(&mut self, state: &KeyboardState) {
        self.keyboard = state.clone();
        self.dirty = true;
    }

    fn wake_fd(&self) -> Option<BorrowedFd<'_>> {
        self.wake_fd.as_ref().map(|w| w.as_fd())
    }

    /// Collect asynchronous work and advance authentication and motion without blocking.
    fn update(&mut self, now: Instant) -> AppControl {
        if let Some(wake_fd) = &self.wake_fd {
            wake_fd.drain();
        }
        if let Some(rx) = &self.sleep_rx {
            let mut pending = Vec::new();
            while let Ok(event) = rx.try_recv() {
                pending.push(event);
            }
            for event in pending {
                let wake_event = match event {
                    SleepEvent::Suspending => wake::WakeEvent::Suspend,
                    SleepEvent::Resumed => wake::WakeEvent::Resume,
                };
                self.on_wake_event(wake_event, now);
            }
        }
        self.dirty |= self.widgets.poll();
        if let Some(rx) = &self.wallpaper_rx
            && let Ok((img, seed)) = rx.try_recv()
        {
            // Material You: the colours come from the wallpaper.
            if let Some((seed, luma)) = seed {
                self.palette = mandara_theme::material::palette_from_seed(seed, mandara_theme::SchemeVariant::TonalSpot, self.palette.is_dark);
                self.wallpaper_luma = Some(luma);
            }
            self.wallpaper = Some(img);
            self.wallpaper_rx = None;
            self.backgrounds.clear();
            self.dirty = true;
        }
        if self.phase == Phase::Checking || self.active_prompt.is_some() {
            self.poll_attempt(now);
        }
        let stamp = Some(crate::widgets::clock::local_stamp(&chrono::Local::now(), self.ticks_seconds()));
        if stamp != self.stamp {
            self.stamp = stamp;
            self.dirty = true;
        }
        let dt = self.clock.tick(now);
        if self.phase == Phase::Checking && !self.look.reduced_motion {
            self.spinner_elapsed += dt * mandara_core::spring::time_scale();
        } else if self.phase != Phase::Checking {
            self.spinner_elapsed = 0.0;
        }
        let scan_step = self.scan.step(dt, now, self.look.reduced_motion);
        if scan_step.hold_just_finished || scan_step.dirty {
            self.dirty = true;
        }
        if self.phase == Phase::Unlocking && self.scan.hold_deadline().is_none() {
            self.exit.set_target(1.0);
        }
        let mut moving = false;
        self.morph.set_target(match self.phase {
            Phase::Idle => 0.0,
            Phase::Checking => material::MORPH_CHECKING,
            Phase::Unlocking => 1.0,
        });
        if self.look.reduced_motion {
            self.morph.snap_to_target();
            self.spin.snap_to_target();
        }
        for s in [&mut self.reveal, &mut self.shake, &mut self.exit, &mut self.flash, &mut self.morph, &mut self.spin] {
            moving |= s.step(dt);
        }
        let animate = self.animate_symbols();
        let symbol_window = match self.look.cfg.password_symbols {
            mandara_config::desktop::PasswordSymbols::ShapesToDots => symbols::morph_window(self.look.password_shape_hold()),
            _ => symbols::POP,
        };
        let popping = animate && self.is_secret_input() && (self.typed.last().is_some_and(|t| now.duration_since(*t) < symbol_window) || self.fades.active(now, animate));
        let was_animating = self.animating;
        self.animating = moving
            || popping
            || scan_step.animating
            || (self.phase == Phase::Checking && !self.look.reduced_motion);
        if was_animating && !self.animating {
            self.dirty = true;
        }
        if !self.animating {
            self.clock.idle();
        }
        if self.phase == Phase::Unlocking && self.exit.value() >= 0.97 {
            if self.unlocking_with.take().is_none_or(grace::Grace::claim) {
                return AppControl::Unlock;
            }
            // Something asked for the password since: show the field again.
            self.phase = Phase::Idle;
            self.exit.set_target(0.0);
            self.animating = true;
        }
        if self.deadline.is_some_and(|d| now >= d) {
            return AppControl::Exit;
        }
        AppControl::Continue
    }

    fn needs_redraw(&self) -> bool {
        self.dirty || self.animating
    }

    fn surface_needs_redraw(&self, info: &SurfaceInfo) -> bool {
        if !self.is_settled() || info.focused {
            return self.needs_redraw();
        }
        let blank = !info.focused && self.look.cfg.blank_other_outputs && !self.demo;
        let Some(entry) = self.output_scenes.iter().find(|e| e.matches_surface(info)) else {
            return true;
        };
        let scene = &entry.scene;
        if !scene.was_settled || scene.blank != blank || scene.soft_alpha_bits != self.soft_alpha.to_bits() {
            return true;
        }
        if blank {
            return false;
        }
        if scene.stamp != self.stamp {
            return true;
        }
        !scene.key.matches_unfocused_meta(
            info,
            self.demo,
            self.rtl,
            self.clock_24h,
            mandara_i18n::language(),
            &self.palette,
            &self.fonts,
            &self.look,
            cache::pixmap_signature(self.wallpaper.as_ref()),
            self.wallpaper_luma.map(f32::to_bits),
            self.widgets.revision(),
        )
    }

    fn drawn(&mut self) {
        self.dirty = false;
    }

    /// Poll pending widget paints promptly; an idle screen follows the clock:
    /// the next minute boundary, or the next second when something shows
    /// seconds. While lock widgets are shown it also looks in once a second
    /// for their data (a forecast arrives without waking the loop).
    fn next_wakeup(&self, now: Instant) -> Duration {
        use chrono::Timelike as _;
        if self.animating || self.widgets.pending() {
            return ANIMATION_TICK;
        }
        let local = chrono::Local::now();
        if Some(crate::widgets::clock::local_stamp(&local, self.ticks_seconds())) != self.stamp {
            return Duration::ZERO;
        }
        let mut wait = until_next_tick(local.second(), local.timestamp_subsec_millis(), self.ticks_seconds());
        // The wallpaper arrives from another thread without waking us.
        if self.wallpaper_rx.is_some() {
            wait = wait.min(LOAD_POLL);
        }
        if self.look.cfg.widgets.items.iter().any(|w| w.enabled) {
            wait = wait.min(WIDGET_POLL);
        }
        if self.phase == Phase::Checking {
            // Under reduced motion we stop spinning 120 Hz redraws while
            // checking, but still wake at `LOAD_POLL` and `AUTH_TIMEOUT` so
            // PAM messages, prompts, results and timeouts arrive promptly.
            wait = wait.min(LOAD_POLL);
            if !self.skips_auth_timeout()
                && let Some(since) = self.checking_since
            {
                let timeout_at = since + AUTH_TIMEOUT;
                wait = wait.min(timeout_at.saturating_duration_since(now));
            }
        }
        if let Some(d) = self.scan.next_deadline() {
            wait = wait.min(d.saturating_duration_since(now));
        }
        if let Some(d) = self.prompt_deadline {
            wait = wait.min(d.saturating_duration_since(now));
        }
        if let Some(d) = self.deadline {
            wait = wait.min(d.saturating_duration_since(now));
        }
        wait
    }

    /// Keep authentication above public widgets and preserve blank secondary outputs.
    fn draw(&mut self, info: &SurfaceInfo, pm: &mut PixmapMut<'_>, now: Instant) {
        let full = DamageRect::full(pm.width(), pm.height());
        let _ = self.draw_region(info, pm, now, Some(full));
    }

    fn draw_region(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        now: Instant,
        repair: Option<DamageRect>,
    ) -> DamageRect {
        let (w, h) = (pm.width(), pm.height());
        let full = DamageRect::full(w, h);
        self.scene_visits = self.scene_visits.wrapping_add(1);
        let visit = self.scene_visits;
        let scene_idx = self.output_scenes.iter().position(|e| e.matches_surface(info));

        if !info.focused && self.look.cfg.blank_other_outputs && !self.demo {
            // OLED care: other outputs stay black. Settled before the
            // background is built, so these never cost a cached copy of it.
            pm.fill(tiny_skia::Color::BLACK);
            cache::apply_soft_tint_rect(pm, full, self.soft_alpha);
            let settled = self.is_settled();
            if let Some(idx) = scene_idx {
                let scene = &mut self.output_scenes[idx].scene;
                scene.release_pixmaps();
                scene.key.focused = false;
                scene.prev_auth_rect = None;
                scene.prev_avatar_rect = None;
                scene.prev_avatar_pose = None;
                scene.prev_pill_rect = None;
                scene.blank = true;
                scene.was_settled = settled;
                scene.stamp = self.stamp;
                scene.soft_alpha_bits = self.soft_alpha.to_bits();
                scene.layout = cache::SceneLayout::Unfocused;
                scene.last_used = visit;
            } else {
                let key = self.static_scene_input(info, (w, h), false, ("", None, None), None).to_owned_key();
                self.store_output_scene(
                    info,
                    cache::OutputScene {
                        key,
                        soft_alpha_bits: self.soft_alpha.to_bits(),
                        blank: true,
                        stamp: self.stamp,
                        layout: cache::SceneLayout::Unfocused,
                        static_layer: None,
                        resting_pill: None,
                        settled_avatar: None,
                        #[cfg(test)]
                        avatar_cache_hits: 0,
                        prev_auth_rect: None,
                        prev_avatar_pose: None,
                        prev_avatar_rect: None,
                        prev_pill_rect: None,
                        was_settled: settled,
                        last_used: visit,
                    },
                );
            }
            return full;
        }

        if !self.is_settled() {
            for entry in &mut self.output_scenes {
                entry.scene.release_pixmaps();
                entry.scene.was_settled = false;
                entry.scene.prev_auth_rect = None;
                entry.scene.prev_avatar_pose = None;
                entry.scene.prev_avatar_rect = None;
                entry.scene.prev_pill_rect = None;
            }
            self.draw_uncached(info, pm, now);
            return full;
        }

        self.ensure_clock_text();
        self.widgets.update(&self.look.cfg.widgets, (w, h), &self.look.widget_fonts, &self.palette, self.clock_24h, true);

        // Settled unfocused output: no dynamic auth controls exist, so keep
        // only lightweight metadata (no 4K static cache allocation).
        if !info.focused {
            let clock = self.cached_clock.take().expect("ensure_clock_text populated");
            let clock_ref = (clock.time_text.as_str(), clock.ampm.as_deref(), clock.date_text.as_deref());
            self.draw_uncached_with(info, pm, now, clock_ref, None);
            let owned_key = self.static_scene_input(info, (w, h), false, clock_ref, None).to_owned_key();
            self.cached_clock = Some(clock);
            self.store_output_scene(
                info,
                cache::OutputScene {
                    key: owned_key,
                    soft_alpha_bits: self.soft_alpha.to_bits(),
                    blank: false,
                    stamp: self.stamp,
                    layout: cache::SceneLayout::Unfocused,
                    static_layer: None,
                    resting_pill: None,
                    settled_avatar: None,
                    #[cfg(test)]
                    avatar_cache_hits: 0,
                    prev_auth_rect: None,
                    prev_avatar_pose: None,
                    prev_avatar_rect: None,
                    prev_pill_rect: None,
                    was_settled: true,
                    last_used: visit,
                },
            );
            return full;
        }

        // Settled focused output: at most one output holds a static scene cache.
        for (i, entry) in self.output_scenes.iter_mut().enumerate() {
            if Some(i) != scene_idx {
                entry.scene.release_pixmaps();
            }
        }

        let battery = self.battery_status(now);
        let cache_hit = scene_idx.is_some_and(|idx| {
            let clock = self.cached_clock.as_ref().expect("ensure_clock_text populated");
            let clock_ref = (clock.time_text.as_str(), clock.ampm.as_deref(), clock.date_text.as_deref());
            let input = self.static_scene_input(info, (w, h), true, clock_ref, battery);
            let scene = &self.output_scenes[idx].scene;
            scene.was_settled
                && !scene.blank
                && scene.static_layer.as_ref().is_some_and(|pm| pm.width() == w && pm.height() == h)
                && scene.key.matches(&input)
        });

        if cache_hit {
            let idx = scene_idx.expect("verified cache hit");
            let (layout, soft_alpha_bits, prev_auth_rect, prev_avatar_rect, prev_avatar_pose, prev_pill_rect) = {
                let scene = &self.output_scenes[idx].scene;
                (
                    scene.layout,
                    scene.soft_alpha_bits,
                    scene.prev_auth_rect,
                    scene.prev_avatar_rect,
                    scene.prev_avatar_pose,
                    scene.prev_pill_rect,
                )
            };
            let soft_changed = soft_alpha_bits != self.soft_alpha.to_bits();
            let (regions, new_avatar_pose) = match layout {
                cache::SceneLayout::Material(ml) => self.material_dynamic_regions(info, (w, h), &ml, prev_avatar_pose),
                cache::SceneLayout::Lower(ll) => (self.lower_dynamic_regions(&ll, (w, h)), None),
                cache::SceneLayout::Unfocused => (cache::DynamicRegions::default(), None),
            };
            let plan = if soft_changed {
                cache::FramePlan {
                    current_damage: full,
                    paint_rect: full,
                    draw_avatar: !regions.avatar.is_empty(),
                    draw_pill: !regions.pill.is_empty(),
                }
            } else {
                regions.plan_frame(prev_auth_rect, prev_avatar_rect, prev_pill_rect, repair, (w, h))
            };
            if let Some(static_pm) = self.output_scenes[idx].scene.static_layer.as_ref() {
                cache::blit_rect(pm, static_pm, plan.paint_rect);
            }
            match layout {
                cache::SceneLayout::Material(ml) => {
                    let tonal = crate::components::tonal::Tonal::of(&self.palette);
                    if plan.draw_avatar {
                        let mut settled_avatar = self.output_scenes[idx].scene.settled_avatar.take();
                        if let Some(cached) = settled_avatar
                            .as_ref()
                            .filter(|c| new_avatar_pose == Some(c.pose) && c.rect == regions.avatar)
                        {
                            cache::blit_patch_clipped(pm, &cached.pixmap, (cached.rect.x, cached.rect.y), plan.paint_rect);
                            #[cfg(test)]
                            {
                                self.output_scenes[idx].scene.avatar_cache_hits += 1;
                            }
                        } else {
                            self.draw_material_avatar(pm, &ml, 1.0, &tonal);
                            if let Some(pose) = new_avatar_pose
                                && plan.paint_rect.contains(regions.avatar)
                            {
                                settled_avatar = cache::snapshot_rect(pm, regions.avatar).map(|pixmap| cache::SettledAvatarCache {
                                    pose,
                                    rect: regions.avatar,
                                    pixmap,
                                });
                            } else {
                                settled_avatar = None;
                            }
                        }
                        self.output_scenes[idx].scene.settled_avatar = settled_avatar;
                    }
                    self.draw_material_auth(info, pm, now, &ml, 1.0, &tonal);
                    if plan.draw_pill {
                        self.draw_floating_pill(pm, ml.pill, info.scale, 1.0);
                    }
                }
                cache::SceneLayout::Lower(ll) => {
                    let mut resting_pill = self.output_scenes[idx].scene.resting_pill.take();
                    self.draw_lower_dynamic(
                        pm,
                        now,
                        &ll,
                        1.0,
                        Some(RestingPillCtx {
                            slot: &mut resting_pill,
                            paint_rect: plan.paint_rect,
                        }),
                    );
                    self.output_scenes[idx].scene.resting_pill = resting_pill;
                    if plan.draw_pill {
                        self.draw_floating_pill(pm, ll.pill, info.scale, 1.0);
                    }
                }
                cache::SceneLayout::Unfocused => {}
            }
            cache::apply_soft_tint_rect(pm, plan.paint_rect, self.soft_alpha);
            let scene = &mut self.output_scenes[idx].scene;
            scene.soft_alpha_bits = self.soft_alpha.to_bits();
            scene.stamp = self.stamp;
            scene.prev_auth_rect = Some(regions.auth);
            scene.prev_avatar_rect = (!regions.avatar.is_empty()).then_some(regions.avatar);
            scene.prev_avatar_pose = new_avatar_pose;
            scene.prev_pill_rect = (!regions.pill.is_empty()).then_some(regions.pill);
            scene.last_used = visit;
            return plan.current_damage;
        }

        // Cache miss: build (or reuse the allocation of) the un-tinted static layer.
        let clock = self.cached_clock.take().expect("ensure_clock_text populated");
        let clock_ref = (clock.time_text.as_str(), clock.ampm.as_deref(), clock.date_text.as_deref());
        let owned_key = self.static_scene_input(info, (w, h), true, clock_ref, battery).to_owned_key();
        let mut static_pm = scene_idx
            .and_then(|idx| self.output_scenes[idx].scene.static_layer.take())
            .filter(|pm| pm.width() == w && pm.height() == h)
            .unwrap_or_else(|| Pixmap::new(w.max(1), h.max(1)).expect("non-empty surface"));
        {
            let bg = self.background(w, h);
            static_pm.data_mut().copy_from_slice(bg.data());
            let mut sm = static_pm.as_mut();
            self.widgets.draw(&mut sm, 1.0);
        }
        let layout = {
            let mut sm = static_pm.as_mut();
            if self.look.cfg.design == mandara_config::desktop::LockDesign::MaterialYou {
                match self.draw_material_static(info, &mut sm, (0.0, 1.0, 1.0), clock_ref, battery) {
                    Some(ml) => cache::SceneLayout::Material(ml),
                    None => cache::SceneLayout::Unfocused,
                }
            } else if self.look.cfg.design.tokens().is_some() {
                match self.draw_design_static(info, &mut sm, (0.0, 1.0), clock_ref, battery) {
                    Some(ll) => cache::SceneLayout::Lower(ll),
                    None => cache::SceneLayout::Unfocused,
                }
            } else {
                match self.draw_mandara_static(info, &mut sm, (0.0, 1.0), clock_ref, battery) {
                    Some(ll) => cache::SceneLayout::Lower(ll),
                    None => cache::SceneLayout::Unfocused,
                }
            }
        };
        self.cached_clock = Some(clock);

        pm.data_mut().copy_from_slice(static_pm.data());
        let mut resting_pill = None;
        let mut settled_avatar = None;
        let (regions, new_avatar_pose) = match layout {
            cache::SceneLayout::Material(ml) => {
                let (regions, pose) = self.material_dynamic_regions(info, (w, h), &ml, None);
                let tonal = crate::components::tonal::Tonal::of(&self.palette);
                self.draw_material_avatar(pm, &ml, 1.0, &tonal);
                if let Some(pose) = pose
                    && !regions.avatar.is_empty()
                {
                    settled_avatar = cache::snapshot_rect(pm, regions.avatar).map(|pixmap| cache::SettledAvatarCache {
                        pose,
                        rect: regions.avatar,
                        pixmap,
                    });
                }
                self.draw_material_auth(info, pm, now, &ml, 1.0, &tonal);
                self.draw_floating_pill(pm, ml.pill, info.scale, 1.0);
                (regions, pose)
            }
            cache::SceneLayout::Lower(ll) => {
                let regions = self.lower_dynamic_regions(&ll, (w, h));
                self.draw_lower_dynamic(
                    pm,
                    now,
                    &ll,
                    1.0,
                    Some(RestingPillCtx {
                        slot: &mut resting_pill,
                        paint_rect: full,
                    }),
                );
                self.draw_floating_pill(pm, ll.pill, info.scale, 1.0);
                (regions, None)
            }
            cache::SceneLayout::Unfocused => (cache::DynamicRegions::default(), None),
        };
        cache::apply_soft_tint_rect(pm, full, self.soft_alpha);

        self.store_output_scene(
            info,
            cache::OutputScene {
                key: owned_key,
                soft_alpha_bits: self.soft_alpha.to_bits(),
                blank: false,
                stamp: self.stamp,
                layout,
                static_layer: Some(static_pm),
                resting_pill,
                settled_avatar,
                #[cfg(test)]
                avatar_cache_hits: 0,
                prev_auth_rect: Some(regions.auth),
                prev_avatar_pose: new_avatar_pose,
                prev_avatar_rect: (!regions.avatar.is_empty()).then_some(regions.avatar),
                prev_pill_rect: (!regions.pill.is_empty()).then_some(regions.pill),
                was_settled: true,
                last_used: visit,
            },
        );
        full
    }
}

/// Settled/frame layout geometry of the focused lower auth area shared by
/// `Mandara` and the four preset designs (`MidnightCard`, `Ghostline`,
/// `ChromeHalo`, `Meridian`).
#[derive(Copy, Clone)]
struct LowerLayout {
    pub fw: f32,
    pub fh: f32,
    pub cx: f32,
    pub s: f32,
    pub unit: f32,
    #[cfg(test)]
    pub top_obstacle_y: f32,
    pub show_avatar: bool,
    pub custom: Option<design::Layout>,
    pub card_top: f32,
    pub avatar_radius: f32,
    pub pw: f32,
    pub ph: f32,
    pub py: f32,
    pub radius: f32,
    pub pill: scan::PillLayout,
}

/// Parameters for safely capturing or replaying [`cache::RestingPillCache`].
struct RestingPillCtx<'a> {
    slot: &'a mut Option<cache::RestingPillCache>,
    paint_rect: DamageRect,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LowerStatusKind {
    Error,
    Info,
    Checking,
}

pub(super) fn resolve_field_prompt<'a>(active_prompt: Option<&'a PamPrompt>, look: &'a look::LockLook) -> &'a str {
    if let Some(prompt) = active_prompt {
        let asked = prompt.message.trim_end_matches(':').trim();
        if !asked.is_empty() {
            return asked;
        }
        if !prompt.secret {
            return t("Enter response");
        }
    }
    look.custom_prompt().unwrap_or_else(|| t("Enter password"))
}

fn lower_note_room(lower: &LowerLayout, design: mandara_config::desktop::LockDesign) -> f32 {
    let edge_room = (2.0 * (lower.cx.min(lower.fw - lower.cx) - 24.0 * lower.s)).max(0.0);
    match lower.custom {
        Some(layout) if design != mandara_config::desktop::LockDesign::Meridian => {
            (layout.card_width - 24.0 * lower.unit).max(lower.pw).min(edge_room)
        }
        _ => edge_room,
    }
}

fn resolve_lower_status<'a>(
    note: &'a Option<Note>,
    phase: Phase,
    checking_label: &'static str,
) -> Option<(LowerStatusKind, &'a str)> {
    match note {
        Some(Note::Error(m)) => Some((LowerStatusKind::Error, m.as_str())),
        Some(Note::Info(m)) => Some((LowerStatusKind::Info, m.as_str())),
        None if phase == Phase::Checking => Some((LowerStatusKind::Checking, checking_label)),
        None => None,
    }
}

impl LockScreen {
    /// Computes the unified top-level floating biometric pill layout across
    /// all lock designs (and any future designs).
    #[expect(clippy::too_many_arguments, reason = "surface dimensions, lift, scale and obstacle bounds")]
    fn floating_pill_layout(
        &self,
        fw: f32,
        fh: f32,
        lift: f32,
        unit: f32,
        top_obstacle_y: f32,
        card_top: f32,
        py: f32,
        halo_top_y: Option<f32>,
    ) -> scan::PillLayout {
        let half_h = scan::PILL_HEIGHT_PX * unit * 0.5;
        let compact_cy = scan::PILL_COMPACT_TOP_PX * unit + half_h;
        let default_cy = scan::PILL_TOP_MARGIN_PX * unit + half_h;
        let base_cy = match self.look.cfg.design {
            mandara_config::desktop::LockDesign::MaterialYou => compact_cy,
            mandara_config::desktop::LockDesign::Meridian => {
                let wide = fw >= fh * design::SPLIT_ASPECT;
                let bottom_obstacle = if wide { py } else { card_top };
                let desired = top_obstacle_y + scan::PILL_BELOW_OBSTACLE_GAP_PX * unit + half_h;
                let max_cy = (bottom_obstacle - half_h - PILL_MERIDIAN_BOTTOM_MARGIN_PX * unit).max(compact_cy);
                desired.clamp(compact_cy, max_cy)
            }
            mandara_config::desktop::LockDesign::ChromeHalo => {
                let default_clearance = (scan::PILL_TOP_MARGIN_PX + scan::PILL_HEIGHT_PX + PILL_HALO_CLEARANCE_PX) * unit;
                if let Some(ht) = halo_top_y
                    && ht < default_clearance
                {
                    let gap_top = top_obstacle_y;
                    let gap_bottom = card_top - design::PANEL_PAD * unit;
                    let required = scan::PILL_HEIGHT_PX * unit + PILL_HALO_GAP_EXTRA_PX * unit;
                    if gap_bottom - gap_top >= required {
                        (gap_top + gap_bottom) * 0.5
                    } else {
                        compact_cy
                    }
                } else {
                    default_cy
                }
            }
            _ => default_cy,
        };
        scan::PillLayout { cx: fw / 2.0, cy: base_cy + lift * PILL_LIFT_FACTOR, unit }
    }

    /// Paints the standalone floating biometric pill when visible.
    fn draw_floating_pill(&self, pm: &mut PixmapMut<'_>, layout: scan::PillLayout, scale: f32, alpha: f32) {
        if !self.scan.is_pill_visible() {
            return;
        }
        let ctx = scan::PaintCtx {
            palette: &self.palette,
            alpha,
            scale,
            reduced_motion: self.look.reduced_motion,
        };
        self.scan.draw_floating_pill(pm, layout, &ctx);
    }

    /// Full uncached render used during reveal/exit animations, for unfocused
    /// outputs and as the pixel-exact reference in tests.
    fn draw_uncached(&mut self, info: &SurfaceInfo, pm: &mut PixmapMut<'_>, now: Instant) {
        let (w, h) = (pm.width(), pm.height());
        if !info.focused && self.look.cfg.blank_other_outputs && !self.demo {
            pm.fill(tiny_skia::Color::BLACK);
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        self.ensure_clock_text();
        let battery = if info.focused { self.battery_status(now) } else { None };
        self.widgets.update(&self.look.cfg.widgets, (w, h), &self.look.widget_fonts, &self.palette, self.clock_24h, true);
        let clock = self.cached_clock.take().expect("ensure_clock_text populated");
        let clock_ref = (clock.time_text.as_str(), clock.ampm.as_deref(), clock.date_text.as_deref());
        self.draw_uncached_with(info, pm, now, clock_ref, battery);
        self.cached_clock = Some(clock);
    }

    fn draw_uncached_with(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        now: Instant,
        clock_text: (&str, Option<&str>, Option<&str>),
        battery: Option<(u8, bool)>,
    ) {
        let s = info.scale;
        let (w, h) = (pm.width(), pm.height());
        let bg = self.background(w, h);
        pm.data_mut().copy_from_slice(bg.data());
        let reveal = self.reveal.value().clamp(0.0, 1.2);
        let exit = self.exit.value().clamp(0.0, 1.0);
        let presence = (reveal.min(1.0) * (1.0 - exit)).clamp(0.0, 1.0);
        // In the demo the whole surface fades (the desktop shows through);
        // a real lock keeps its opaque backdrop and fades only the content.
        let alpha = if self.demo { 1.0 } else { presence };
        let lift = (1.0 - reveal) * 28.0 * s - exit * 22.0 * s;

        self.widgets.draw(pm, alpha);
        if self.look.cfg.design == mandara_config::desktop::LockDesign::MaterialYou {
            self.draw_material(info, pm, now, clock_text, battery);
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        if self.look.cfg.design.tokens().is_some() {
            self.draw_design(info, pm, now, (lift, alpha, presence), clock_text, battery);
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        if let Some(lower) = self.draw_mandara_static(info, pm, (lift, alpha), clock_text, battery) {
            self.draw_lower_dynamic(pm, now, &lower, alpha, None);
            self.draw_floating_pill(pm, lower.pill, s, alpha);
        }
        if self.demo {
            paint::fade(pm, presence);
        }
        apply_soft_tint(pm, self.soft_alpha);
    }

    /// Paints the static portion of the default `Mandara` design (date, clock
    /// glow, info line, and on the focused output the avatar, greeting and
    /// footer). Returns [`LowerLayout`] when `info.focused`.
    fn draw_mandara_static(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        (lift, alpha): (f32, f32),
        (time, ampm, date): (&str, Option<&str>, Option<&str>),
        battery: Option<(u8, bool)>,
    ) -> Option<LowerLayout> {
        let s = info.scale;
        let p = self.palette.clone();
        let (fw, fh) = (pm.width() as f32, pm.height() as f32);
        let cx = fw / 2.0;
        let logical_h = info.height as f32;
        // One unit = a logical px on a 1080 px tall screen, in physical px.
        let unit = L::scale(logical_h) * s;
        let clock_size = L::CLOCK_SIZE * unit * self.look.cfg.clock_scale() * if self.look.compact() { COMPACT_CLOCK } else { 1.0 };
        let stacked = self.look.stacked() && !self.look.custom_time;
        // The date sits over the clock, as on the login screen.
        self.draw_date(pm, date, cx, L::DATE_TOP * unit + lift, alpha, unit);
        let display = self.fonts.display.clone();
        let clock_font = Font { family: &display, size: clock_size, weight: if stacked { STACK_WEIGHT } else { L::CLOCK_WEIGHT }, tabular: true, tracking: -0.01 };
        let clock_y = L::CLOCK_TOP * unit + lift;
        let has_info = !self.look.info_parts().is_empty();
        let top_obstacle_y = if stacked {
            // Hours over minutes, centred; the date follows the block.
            let (hours, minutes) = time.split_once(':').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((time.to_string(), String::new()));
            let (_, line_h) = self.text.measure(&hours, &clock_font);
            paint::glow(pm, cx, clock_y + line_h, line_h, paint::skia(p.primary_glow, 0.14 * alpha));
            self.draw_clock_text(pm, &hours, &clock_font, cx, clock_y, p.on_surface, alpha, false);
            self.draw_clock_text(pm, &minutes, &clock_font, cx, clock_y + line_h * STACK_LINE, p.primary, alpha, true);
            let th = line_h * (1.0 + STACK_LINE);
            let info_y = clock_y + th * 0.98;
            self.draw_info(pm, cx, info_y, alpha, s, f32::INFINITY);
            if has_info { info_y + INFO_TEXT * s * 1.6 } else { clock_y + th }
        } else {
            let (tw, th) = self.text.measure(time, &clock_font);
            let ui_font = self.fonts.ui.clone();
            let ampm_font = Font { family: &ui_font, size: clock_size * 0.2, weight: 500, tabular: false, tracking: 0.06 };
            let ampm_w = ampm.map(|a| self.text.measure(a, &ampm_font).0 + 10.0 * s).unwrap_or(0.0);
            let clock_x = cx - (tw + ampm_w) / 2.0;
            // Soft glow behind the digits.
            paint::glow(pm, cx, clock_y + th * 0.5, tw * 0.7, paint::skia(p.primary_glow, 0.14 * alpha));
            self.draw_clock_text_at(pm, time, &clock_font, clock_x, clock_y, p.on_surface, alpha, false);
            if let Some(a) = ampm {
                self.text.draw(pm, a, &ampm_font, clock_x + tw + 10.0 * s, clock_y + th * 0.62, p.on_surface_variant, alpha);
            }
            let info_y = clock_y + th * 0.98;
            self.draw_info(pm, cx, info_y, alpha, s, f32::INFINITY);
            if has_info { info_y + INFO_TEXT * s * 1.6 } else { clock_y + th }
        };
        if !info.focused {
            return None;
        }
        let lower = self.lower_layout(fw, fh, cx, lift, s, unit, top_obstacle_y, None);
        self.draw_lower_static(pm, &lower, alpha, battery);
        Some(lower)
    }

    #[expect(clippy::too_many_arguments, reason = "surface dimensions, lift, scale and obstacle bounds")]
    fn lower_layout(
        &self,
        fw: f32,
        fh: f32,
        cx: f32,
        lift: f32,
        s: f32,
        unit: f32,
        top_obstacle_y: f32,
        halo_top_y: Option<f32>,
    ) -> LowerLayout {
        let show_avatar = self.look.cfg.show_avatar && self.look.cfg.design != mandara_config::desktop::LockDesign::Meridian;
        let custom = design::layout_for(self.look.cfg.design, fw, fh, s, unit, self.rtl, show_avatar, self.look.cfg.field_width());
        let tokens = self.look.cfg.design.tokens();
        let default_card_top = fh / 2.0 + (L::CARD_CENTER - L::card_height(show_avatar) / 2.0) * unit + lift * 0.6;
        let card_top = custom.map_or(default_card_top, |layout| layout.top + lift * 0.6);
        let avatar_radius = tokens.map_or(L::AVATAR, |tokens| tokens.avatar) / 2.0 * unit;
        let pw = custom.map_or_else(
            || (self.look.cfg.field_width() * unit).min(fw - 48.0 * s).max(160.0 * s),
            |layout| layout.field_width,
        );
        let ph = tokens.map_or(L::FIELD_H, |tokens| tokens.field_height) * unit;
        let py = fh / 2.0 + (L::FIELD_CENTER - L::FIELD_H / 2.0) * unit + lift * 0.6;
        let py = custom.map_or(py, |layout| layout.field_y + lift * 0.6);
        let radius = tokens.map_or(ph / 2.0, |tokens| tokens.card_radius.min(tokens.field_height / 2.0) * unit);
        let pill = self.floating_pill_layout(fw, fh, lift, unit, top_obstacle_y, card_top, py, halo_top_y);
        LowerLayout {
            fw,
            fh,
            cx,
            s,
            unit,
            #[cfg(test)]
            top_obstacle_y,
            show_avatar,
            custom,
            card_top,
            avatar_radius,
            pw,
            ph,
            py,
            radius,
            pill,
        }
    }
    /// Renders clock text centered on `cx` according to `lock.clock_color`.
    #[expect(clippy::too_many_arguments, reason = "clock coordinates, palette default and gradient direction")]
    pub(super) fn draw_clock_text(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, cx: f32, y: f32, default_color: Color, alpha: f32, reverse_gradient: bool) -> (f32, f32) {
        let (w, h) = self.text.measure(text, font);
        self.draw_clock_text_at(pm, text, font, cx - w / 2.0, y, default_color, alpha, reverse_gradient);
        (w, h)
    }

    /// Renders clock text at `(x, y)` according to `lock.clock_color`.
    #[expect(clippy::too_many_arguments, reason = "clock coordinates, palette default and gradient direction")]
    pub(super) fn draw_clock_text_at(&mut self, pm: &mut PixmapMut<'_>, text: &str, font: &Font<'_>, x: f32, y: f32, default_color: Color, alpha: f32, reverse_gradient: bool) -> (f32, f32) {
        let p = &self.palette;
        match self.look.cfg.clock_color {
            mandara_config::desktop::LockClockColor::Surface => {
                self.text.draw(pm, text, font, x, y, default_color, alpha);
                self.text.measure(text, font)
            }
            mandara_config::desktop::LockClockColor::Accent => {
                let c = if reverse_gradient { p.secondary } else { p.primary };
                self.text.draw(pm, text, font, x, y, c, alpha);
                self.text.measure(text, font)
            }
            mandara_config::desktop::LockClockColor::Gradient => {
                let (from, to) = if reverse_gradient { (p.accent_gradient_end, p.accent_gradient_start) } else { (p.accent_gradient_start, p.accent_gradient_end) };
                self.text.draw_gradient(pm, text, font, x, y, from, to, alpha)
            }
            mandara_config::desktop::LockClockColor::Dim => {
                self.text.draw(pm, text, font, x, y, p.on_surface_variant, alpha);
                self.text.measure(text, font)
            }
        }
    }

    pub(super) fn draw_field_input(&mut self, pm: &mut PixmapMut<'_>, (left, right, cy): (f32, f32, f32), text_px: f32, alpha: f32, now: Instant) {
        if self.is_secret_input() || self.phase != Phase::Idle {
            self.draw_password_symbols(pm, (left, right, cy), text_px, alpha, now);
            return;
        }
        if self.password.is_empty() {
            return;
        }
        let Self { fonts, text, password, palette, rtl, .. } = self;
        let font = Font { family: &fonts.ui, size: text_px, weight: 400, tabular: false, tracking: 0.0 };
        let room = (right - left).max(0.0);
        let input = password.as_str();
        let shown = if text.measure_once(input, &font).0 <= room {
            input
        } else {
            let starts: Vec<usize> = input.char_indices().map(|(i, _)| i).collect();
            let pos = starts.partition_point(|&idx| text.measure_once(&input[idx..], &font).0 > room);
            starts.get(pos).map_or("", |&idx| &input[idx..])
        };
        if shown.is_empty() {
            return;
        }
        let (tw, th) = text.measure_once(shown, &font);
        let x = if *rtl { right - tw } else { left };
        text.draw_once(pm, shown, &font, x, cy - th / 2.0, palette.on_surface, alpha);
    }

    /// Renders masked password characters in the field, shared across all
    /// lock-screen designs: `dots`, `shapes`, or `shapes-to-dots` morph.
    pub(super) fn draw_password_symbols(&mut self, pm: &mut PixmapMut<'_>, (left, right, cy): (f32, f32, f32), text_px: f32, alpha: f32, now: Instant) {
        let on_surface = self.palette.on_surface;
        let n = self.dots_visible();
        let left = left.round();
        let width = right.round() - left;
        let row = Row::new(width, text_px, 1.0);
        let mode = self.look.cfg.password_symbols;
        let hold = self.look.password_shape_hold();
        let dot_d = (text_px * symbols::DOT_EM).round();
        let animate = self.animate_symbols();
        let elapsed = now.duration_since(self.started).as_secs_f32();
        let checking = self.phase == Phase::Checking;
        let seed = self.symbol_seed;
        let draw_path = |pm: &mut PixmapMut<'_>, x: f32, path: &tiny_skia::Path, d: f32, scale: f32, opacity: f32, slot: usize| {
            let wave = if checking && animate { 0.45 + 0.55 * ((elapsed * 6.0 - slot as f32 * 0.55).sin() * 0.5 + 0.5) } else { 1.0 };
            let k = d * scale.max(0.0);
            let (cx, sy) = (x + row.size / 2.0, cy.round());
            let tr = tiny_skia::Transform::from_row(k, 0.0, 0.0, k, cx - k / 2.0, sy - k / 2.0);
            pm.fill_path(path, &paint::solid(on_surface, alpha * opacity * wave), tiny_skia::FillRule::Winding, tr, None);
        };
        let first = row.first_shown(n);
        for ix in first..n {
            let Some(x) = row.left(ix, n, left, width, self.rtl) else { continue };
            let slot = ix - first;
            match (mode, self.phase, self.typed.get(ix)) {
                (mandara_config::desktop::PasswordSymbols::Dots, _, Some(at)) if self.phase == Phase::Idle => {
                    let (scale, opacity) = symbols::appear(now.saturating_duration_since(*at), animate);
                    if let Some(path) = Symbol::Circle.skia_path() {
                        draw_path(pm, x, path, dot_d, scale, opacity, slot);
                    }
                }
                (mandara_config::desktop::PasswordSymbols::Dots, _, _) => {
                    if let Some(path) = Symbol::Circle.skia_path() {
                        draw_path(pm, x, path, dot_d, 1.0, 1.0, slot);
                    }
                }
                (mandara_config::desktop::PasswordSymbols::Shapes, Phase::Idle, Some(at)) => {
                    let (scale, opacity) = symbols::appear(now.saturating_duration_since(*at), animate);
                    if let Some(path) = symbols::symbol_at(seed, ix).skia_path() {
                        draw_path(pm, x, path, row.size, scale, opacity, slot);
                    }
                }
                (mandara_config::desktop::PasswordSymbols::Shapes, _, _) => {
                    if let Some(path) = symbols::symbol_at(seed, ix).skia_path() {
                        draw_path(pm, x, path, row.size, 1.0, 1.0, slot);
                    }
                }
                (mandara_config::desktop::PasswordSymbols::ShapesToDots, Phase::Idle, Some(at)) => {
                    let age = now.saturating_duration_since(*at);
                    let (morph_t, scale, opacity) = symbols::morph_state(age, hold, animate);
                    if morph_t >= 1.0 - f32::EPSILON {
                        if let Some(path) = Symbol::Circle.skia_path() {
                            draw_path(pm, x, path, dot_d, scale, opacity, slot);
                        }
                    } else {
                        let d = row.size + (dot_d - row.size) * morph_t;
                        let shape = symbols::distinct_symbol_at(seed, ix);
                        if let Some(morphed) = symbols::morph_skia_path(shape, morph_t) {
                            draw_path(pm, x, &morphed, d, scale, opacity, slot);
                        } else if let Some(path) = shape.skia_path() {
                            draw_path(pm, x, path, d, scale, opacity, slot);
                        }
                    }
                }
                (mandara_config::desktop::PasswordSymbols::ShapesToDots, _, _) => {
                    if let Some(path) = Symbol::Circle.skia_path() {
                        draw_path(pm, x, path, dot_d, 1.0, 1.0, slot);
                    }
                }
            }
        }
        if self.phase == Phase::Idle {
            for (ix, scale, opacity) in self.fades.live(now, animate) {
                let Some(x) = row.left(ix, n, left, width, self.rtl) else { continue };
                match mode {
                    mandara_config::desktop::PasswordSymbols::Shapes => {
                        if let Some(path) = symbols::symbol_at(seed, ix).skia_path() {
                            draw_path(pm, x, path, row.size, scale, opacity, 0);
                        }
                    }
                    mandara_config::desktop::PasswordSymbols::Dots | mandara_config::desktop::PasswordSymbols::ShapesToDots => {
                        if let Some(path) = Symbol::Circle.skia_path() {
                            draw_path(pm, x, path, dot_d, scale, opacity, 0);
                        }
                    }
                }
            }
        }
    }

    /// The date line over the clock.
    fn draw_date(&mut self, pm: &mut PixmapMut<'_>, date: Option<&str>, cx: f32, y: f32, alpha: f32, unit: f32) {
        let Some(date) = date else {
            return;
        };
        let p = self.palette.clone();
        let date_font = Font { family: &self.fonts.ui, size: L::DATE_SIZE * unit, weight: L::DATE_WEIGHT, tabular: true, tracking: 0.0 };
        self.text.draw_centered(pm, date, &date_font, cx, y, p.on_surface, alpha * 0.9);
    }

    /// The info line (weather · now playing · notifications) under the
    /// clock, at most `room` physical px wide.
    fn draw_info(&mut self, pm: &mut PixmapMut<'_>, cx: f32, y: f32, alpha: f32, s: f32, room: f32) {
        const DOT: &str = "·";
        let ink = self.palette.on_surface_variant;
        let font = Font { family: &self.fonts.ui, size: INFO_TEXT * s, weight: 450, tabular: true, tracking: 0.01 };
        let gap = INFO_GAP * s;
        let room = room.min(2.0 * (cx.min(pm.width() as f32 - cx) - INFO_MARGIN * s));
        let parts = info_parts(&mut self.text, &self.look, self.rtl, &font, room, 0.0, gap);
        let mut x = cx - (parts.iter().map(|(_, w)| w + gap).sum::<f32>() - gap) / 2.0;
        for (i, (text, w)) in parts.iter().enumerate() {
            if i > 0 {
                self.text.draw_centered(pm, DOT, &font, x - gap / 2.0, y, ink, alpha * 0.8);
            }
            self.text.draw(pm, text, &font, x, y, ink, alpha * 0.8);
            x += w + gap;
        }
    }

    /// Static portion of the focused lower area: avatar, greeting and footer.
    fn draw_lower_static(
        &mut self,
        pm: &mut PixmapMut<'_>,
        lower: &LowerLayout,
        alpha: f32,
        battery: Option<(u8, bool)>,
    ) {
        let p = self.palette.clone();
        let (fw, fh, cx, s, unit) = (lower.fw, lower.fh, lower.cx, lower.s, lower.unit);
        let tokens = self.look.cfg.design.tokens();
        let card_top = lower.card_top;
        let r = lower.avatar_radius;
        let ay = card_top + r;
        let avatar_shape = self.look.cfg.avatar_shape;
        if lower.show_avatar {
            paint::glow(pm, cx, ay, r * 2.4, paint::skia(p.primary_glow, 0.28 * alpha));
            let shadow_radius = match avatar_shape {
                mandara_config::desktop::LockAvatarShape::Circle => r,
                mandara_config::desktop::LockAvatarShape::Squircle => r * 0.72,
                mandara_config::desktop::LockAvatarShape::RoundedSquare => r * 0.48,
                mandara_config::desktop::LockAvatarShape::Scalloped => r * 0.85,
            };
            paint::soft_shadow(pm, cx - r, ay - r, r * 2.0, r * 2.0, shadow_radius, 14.0 * s, 0.30 * alpha);
            let avatar_outline = avatar_path(avatar_shape, cx, ay, r);
            match &self.avatar {
                Some(img) => paint::image_in_path(pm, img, (cx - r, ay - r, r * 2.0), &avatar_outline, alpha),
                None => {
                    let fillp = paint::linear((cx - r, ay - r), (cx + r, ay + r), paint::skia(p.accent_gradient_start, alpha), paint::skia(p.accent_gradient_end, alpha));
                    paint::fill(pm, &avatar_outline, &fillp);
                    let mono = Font { family: &self.fonts.display, size: r * 0.82, weight: 500, tabular: false, tracking: 0.0 };
                    let letters = initials(&self.user.display);
                    let (_, lh) = self.text.measure(&letters, &mono);
                    self.text.draw_centered(pm, &letters, &mono, cx, ay - lh / 2.0, p.on_primary, alpha);
                }
            }
            let rim = paint::linear((cx - r, ay - r), (cx + r, ay + r), paint::skia(p.accent_gradient_start, 0.95 * alpha), paint::skia(p.accent_gradient_end, 0.95 * alpha));
            paint::stroke(pm, &avatar_path(avatar_shape, cx, ay, r + AVATAR_RIM_OFFSET_PX * s), &rim, 2.5 * s);
        }

        let name_font = Font { family: &self.fonts.ui, size: tokens.map_or(L::NAME_SIZE, |tokens| tokens.name) * unit, weight: 600, tabular: false, tracking: 0.0 };
        // Without the avatar the card is just the name.
        let name_y = if lower.show_avatar { ay + r + L::NAME_GAP * unit } else { card_top };
        let heading = self.look.resolved_greeting(&self.user.display);
        self.text.draw_centered(pm, &heading, &name_font, lower.custom.map_or(cx, |layout| layout.name_x), name_y, p.on_surface, alpha);

        // Footer: demo hint, keyboard layout, battery.
        let foot = Font { family: &self.fonts.ui, size: 12.5 * s, weight: 450, tabular: false, tracking: 0.02 };
        if self.demo {
            self.text.draw_centered(pm, t("Preview — any password unlocks · Esc closes"), &foot, cx, fh - 44.0 * s, p.on_surface_variant, 0.8 * alpha);
        }
        if !self.keyboard.layout.is_empty() {
            let (lw, _) = self.text.measure(&self.keyboard.layout, &foot);
            self.text.draw(pm, &self.keyboard.layout, &foot, fw - lw - 28.0 * s, fh - 44.0 * s, p.on_surface_variant, 0.65 * alpha);
        }
        if let Some((pct, charging)) = battery {
            let label = if charging { format!("{pct}% ⚡") } else { format!("{pct}%") };
            let ink = if pct <= self.look.cfg.low_battery() && !charging { p.urgent_coral } else { p.on_surface_variant };
            self.text.draw(pm, &label, &foot, 28.0 * s, fh - 44.0 * s, ink, 0.75 * alpha);
        }
    }

    /// Bounding rectangle covering the resting password pill (`shake == 0`)
    /// plus its `soft_shadow` spread and anti-aliasing margin.
    fn resting_pill_rect(&self, lower: &LowerLayout, (w, h): (u32, u32)) -> DamageRect {
        let s = lower.s;
        let unit = lower.unit;
        let px = lower.cx - lower.pw / 2.0;
        let py = lower.py;
        let spread = self.pill_shadow_spread(s);
        let pad = (4.0 * s.max(unit)).max(4.0);
        DamageRect::from_f32_bounds(
            px - spread - pad,
            py - spread - pad,
            px + lower.pw + spread + pad,
            py + lower.ph + spread * 1.25 + pad,
            w,
            h,
        )
    }

    fn pill_shadow_spread(&self, s: f32) -> f32 {
        if self.look.cfg.design == mandara_config::desktop::LockDesign::Meridian {
            return 0.0;
        }
        match self.look.cfg.field_style {
            mandara_config::desktop::LockFieldStyle::Glass if self.look.cfg.design.tokens().is_none() => 18.0 * s,
            mandara_config::desktop::LockFieldStyle::Solid => 14.0 * s,
            _ => 0.0,
        }
    }

    /// Computes exact dynamic bounding boxes for the settled lower auth region
    /// (password field + shadow + shake + trailing badge + status + Caps Lock
    /// chip, plus the standalone floating biometric pill in `pill`).
    fn lower_dynamic_regions(&mut self, lower: &LowerLayout, (w, h): (u32, u32)) -> cache::DynamicRegions {
        let (cx, s, unit) = (lower.cx, lower.s, lower.unit);
        let (pw, ph, py) = (lower.pw, lower.ph, lower.py);
        let px = cx - pw / 2.0 + self.shake.value() * s;
        let spread = self.pill_shadow_spread(s);
        let aa_pad = (4.0 * s.max(unit)).max(4.0);
        let mut x0 = px - spread - aa_pad;
        let mut x1 = px + pw + spread + aa_pad;
        let mut y0 = py - spread - aa_pad;
        let mut y1 = py + ph + spread * 1.25 + unit + aa_pad;

        let bx = px + pw - ph / 2.0;
        let by = py + ph / 2.0;
        let br = (ph / 2.0 - BADGE_MARGIN_PX * s).max(0.0);
        let badge_r = br + aa_pad;
        x0 = x0.min(bx - badge_r);
        x1 = x1.max(bx + badge_r);
        y0 = y0.min(by - badge_r);
        y1 = y1.max(by + badge_r);

        let text_px = PASSWORD_TEXT_PX * s;
        y0 = y0.min(by - text_px * 1.2);
        y1 = y1.max(by + text_px * 1.2);

        let mut y = py + ph + 14.0 * s;
        let design = self.look.cfg.design;
        let checking_label = self.checking_label();
        {
            let Self { fonts, text, note, phase, keyboard, .. } = self;
            let note_font = Font { family: &fonts.ui, size: 14.0 * s, weight: 500, tabular: false, tracking: 0.0 };
            let note_room = lower_note_room(lower, design);
            let text_pad = 14.0 * s;
            if let Some((_, raw)) = resolve_lower_status(note, *phase, checking_label) {
                let shown = text.shortened_cow(raw, &note_font, note_room);
                let (tw, th) = text.measure(&shown, &note_font);
                x0 = x0.min(cx - tw / 2.0 - text_pad);
                x1 = x1.max(cx + tw / 2.0 + text_pad);
                y0 = y0.min(y - 8.0 * s);
                y1 = y1.max(y + th + 10.0 * s);
                y += th + 6.0 * s;
            }
            if keyboard.caps_lock {
                let caps = t("Caps Lock is on");
                let (cw, ch) = text.measure(caps, &note_font);
                let chip_w = cw + 34.0 * s;
                let chip_h = ch + 8.0 * s;
                x0 = x0.min(cx - chip_w / 2.0 - 4.0 * s);
                x1 = x1.max(cx + chip_w / 2.0 + 4.0 * s);
                y0 = y0.min(y - 4.0 * s);
                y1 = y1.max(y + chip_h + 6.0 * s);
            }
        }

        let pill = self.scan.pill_bounds(lower.pill, s, (w, h));
        cache::DynamicRegions {
            auth: DamageRect::from_f32_bounds(x0, y0, x1, y1, w, h),
            avatar: DamageRect::EMPTY,
            avatar_dirty: false,
            pill,
        }
    }

    /// Dynamic portion of the focused lower area: password pill (using the
    /// snapshotted resting backdrop when settled at `shake == 0`), flash rim,
    /// trailing badge, symbols/placeholder, status line and Caps Lock chip.
    fn draw_lower_dynamic(
        &mut self,
        pm: &mut PixmapMut<'_>,
        now: Instant,
        lower: &LowerLayout,
        alpha: f32,
        resting_pill: Option<RestingPillCtx<'_>>,
    ) {
        let (cx, s, unit) = (lower.cx, lower.s, lower.unit);
        let (pw, ph, py, radius) = (lower.pw, lower.ph, lower.py, lower.radius);
        let design = self.look.cfg.design;
        let tokens = design.tokens();
        let field_style = self.look.cfg.field_style;
        let px = cx - pw / 2.0 + self.shake.value() * s;
        let pill = paint::rounded_rect(px, py, pw, ph, radius);
        let n = self.dots_visible();
        let active = n > 0 || self.phase != Phase::Idle;
        let flash = self.flash.value().clamp(0.0, 1.0);
        let error = matches!(self.note, Some(Note::Error(_)));

        let bx = px + pw - ph / 2.0;
        let by = py + ph / 2.0;
        let br = (ph / 2.0 - BADGE_MARGIN_PX * s).max(0.0);

        {
            let p = &self.palette;
            let underline_ink = if flash > 0.01 {
                p.primary.mix(p.urgent_coral, flash)
            } else if error {
                p.urgent_coral
            } else if active {
                p.primary
            } else {
                p.outline
            };

            let draw_backdrop = |pm: &mut PixmapMut<'_>| {
                if design == mandara_config::desktop::LockDesign::Meridian {
                    paint::fill(pm, &paint::rounded_rect(px, py + ph, pw, unit, 0.0), &paint::solid(p.primary, alpha));
                } else {
                    match field_style {
                        mandara_config::desktop::LockFieldStyle::Glass => {
                            if tokens.is_some() {
                                paint::fill(pm, &pill, &paint::solid(p.surface_dim, alpha));
                                paint::stroke(pm, &pill, &paint::solid(p.outline, alpha * 0.5), unit);
                            } else {
                                paint::soft_shadow(pm, px, py, pw, ph, radius, 18.0 * s, 0.32 * alpha);
                                paint::fill(pm, &pill, &paint::solid(p.surface_container_high, 0.58 * alpha));
                                let sheen = paint::linear((px, py), (px, py + ph), paint::skia(Color::hex("#ffffff"), 0.07 * alpha), paint::skia(Color::hex("#ffffff"), 0.0));
                                paint::fill(pm, &pill, &sheen);
                                paint::glass_rim(pm, &pill, px, py, pw, ph, p.specular_rim_light, p.specular_rim_shadow, alpha, 1.0 * s);
                            }
                        }
                        mandara_config::desktop::LockFieldStyle::Solid => {
                            paint::soft_shadow(pm, px, py, pw, ph, radius, 14.0 * s, 0.24 * alpha);
                            paint::fill(pm, &pill, &paint::solid(p.surface_container, 0.94 * alpha));
                            paint::stroke(pm, &pill, &paint::solid(p.outline, 0.55 * alpha), 1.0 * s);
                        }
                        mandara_config::desktop::LockFieldStyle::Outlined => {
                            paint::fill(pm, &pill, &paint::solid(p.surface_container_high, 0.22 * alpha));
                            paint::stroke(pm, &pill, &paint::solid(if active { p.primary } else { p.outline }, 0.85 * alpha), 1.5 * s);
                        }
                        mandara_config::desktop::LockFieldStyle::Underline => {
                            paint::fill(pm, &paint::rounded_rect(px, py + ph - 2.0 * s, pw, 2.0 * s, s), &paint::solid(underline_ink, alpha));
                        }
                    }
                }
            };

            let cacheable_resting_pill = self.shake.value() == 0.0
                && design != mandara_config::desktop::LockDesign::Meridian
                && matches!(
                    field_style,
                    mandara_config::desktop::LockFieldStyle::Glass | mandara_config::desktop::LockFieldStyle::Solid
                );
            if let Some(RestingPillCtx { slot, paint_rect }) = resting_pill
                && cacheable_resting_pill
            {
                let pill_rect = self.resting_pill_rect(lower, (pm.width(), pm.height()));
                if let Some(cached) = slot.as_ref().filter(|c| c.rect == pill_rect) {
                    cache::blit_patch_clipped(pm, &cached.pixmap, (cached.rect.x, cached.rect.y), paint_rect);
                } else {
                    draw_backdrop(pm);
                    if paint_rect.contains(pill_rect) {
                        *slot = cache::snapshot_rect(pm, pill_rect).map(|pixmap| cache::RestingPillCache { rect: pill_rect, pixmap });
                    }
                }
            } else {
                draw_backdrop(pm);
            }

            if flash > 0.01 && field_style != mandara_config::desktop::LockFieldStyle::Underline {
                paint::stroke(pm, &pill, &paint::solid(p.urgent_coral, flash * alpha), 1.6 * s);
            }

            // Trailing button: lock glyph -> arrow -> spinner / quiet biometric dot.
            let match_tint = self.scan.match_tint();
            let miss_pulse = self.scan.miss_pulse();
            let is_matched = self.scan.state() == scan::ScanState::Matched;
            let is_biometric_scanning = self.is_biometric_scanning();
            let badge_ground = if design == mandara_config::desktop::LockDesign::Meridian
                || field_style == mandara_config::desktop::LockFieldStyle::Underline
                || (tokens.is_some() && field_style == mandara_config::desktop::LockFieldStyle::Glass)
            {
                p.surface_dim
            } else if field_style == mandara_config::desktop::LockFieldStyle::Solid {
                p.surface_container
            } else {
                p.surface_container_high
            };

            let ignite = scan::badge_ignite(self.scan.open());
            let ink = if is_matched || match_tint > scan::ACTIVE_EPSILON {
                let start = scan::mix_match_color(p.accent_gradient_start, p, match_tint);
                let end = scan::mix_match_color(p.accent_gradient_end, p, match_tint);
                let grad = paint::linear((bx - br, by - br), (bx + br, by + br), paint::skia(start, alpha), paint::skia(end, alpha));
                paint::fill(pm, &paint::circle(bx, by, br), &grad);
                let mid = start.mix(end, 0.5);
                scan::match_ink(mid, p.on_primary, p, match_tint)
            } else if is_biometric_scanning {
                if ignite > scan::PILL_VISIBLE_EPSILON {
                    let grad = paint::linear(
                        (bx - br, by - br),
                        (bx + br, by + br),
                        paint::skia(p.accent_gradient_start, ignite * alpha),
                        paint::skia(p.accent_gradient_end, ignite * alpha),
                    );
                    paint::fill(pm, &paint::circle(bx, by, br), &grad);
                }
                let mid = p.accent_gradient_start.mix(p.accent_gradient_end, 0.5);
                let eff_bg = badge_ground.mix(mid, ignite);
                let preferred = p.on_surface_variant.mix(p.on_primary, ignite);
                scan::contrast_ink(eff_bg, preferred, p)
            } else if active {
                let grad = paint::linear((bx - br, by - br), (bx + br, by + br), paint::skia(p.accent_gradient_start, alpha), paint::skia(p.accent_gradient_end, alpha));
                paint::fill(pm, &paint::circle(bx, by, br), &grad);
                p.on_primary
            } else if miss_pulse > scan::ACTIVE_EPSILON {
                paint::fill(pm, &paint::circle(bx, by, br), &paint::solid(p.urgent_coral, miss_pulse * scan::MISS_BADGE_ALPHA * alpha));
                let tinted_ground = scan::tint_over(badge_ground, p.urgent_coral, miss_pulse * scan::MISS_BADGE_ALPHA);
                let preferred = p.on_surface_variant.mix(p.urgent_coral, miss_pulse * scan::MISS_INK_MIX);
                scan::contrast_ink(tinted_ground, preferred, p)
            } else {
                p.on_surface_variant
            };
            let scan_ctx = scan::PaintCtx { palette: p, alpha, scale: s, reduced_motion: self.look.reduced_motion };
            let glyph_r = br * BADGE_GLYPH_RATIO;
            if is_biometric_scanning {
                if ignite < 1.0 - scan::ACTIVE_EPSILON {
                    draw_padlock(
                        pm,
                        bx,
                        by,
                        br * BADGE_PADLOCK_RATIO,
                        ink,
                        alpha * BADGE_PADLOCK_ALPHA * (1.0 - ignite),
                        s,
                    );
                }
                self.scan.draw_quiet_badge_dot(pm, (bx, by), glyph_r, ink, &scan_ctx);
            } else if is_matched {
                let progress = self.scan.check_progress();
                self.scan.draw_quiet_badge_dot(pm, (bx, by), glyph_r, ink, &scan_ctx);
                if progress > scan::PILL_VISIBLE_EPSILON {
                    scan::draw_progressive_check(pm, (bx, by), br * BADGE_ACTION_RATIO, progress, ink, &scan_ctx);
                }
            } else {
                match self.phase {
                    Phase::Checking => {
                        let t = if self.look.reduced_motion { 0.0 } else { self.spinner_elapsed };
                        let a0 = t * 7.0;
                        let mut pb = tiny_skia::PathBuilder::new();
                        for i in 0..=24 {
                            let a = a0 + i as f32 / 24.0 * std::f32::consts::PI * 1.4;
                            let (x, y) = (bx + glyph_r * a.cos(), by + glyph_r * a.sin());
                            if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
                        }
                        let mut stroke = tiny_skia::Stroke { width: 2.2 * s, ..Default::default() };
                        stroke.line_cap = tiny_skia::LineCap::Round;
                        if let Some(path) = pb.finish() {
                            pm.stroke_path(&path, &paint::solid(ink, alpha), &stroke, tiny_skia::Transform::identity(), None);
                        }
                    }
                    Phase::Unlocking => scan::draw_progressive_check(pm, (bx, by), br * BADGE_ACTION_RATIO, 1.0, ink, &scan_ctx),
                    Phase::Idle if active => draw_arrow(pm, bx, by, br * BADGE_ACTION_RATIO, ink, alpha, s),
                    Phase::Idle => draw_padlock(pm, bx, by, br * BADGE_PADLOCK_RATIO, ink, alpha * BADGE_PADLOCK_ALPHA, s),
                }
            }
        }

        // Symbols (or placeholder).
        let field_l = px + 22.0 * s;
        let field_r = bx - br - 12.0 * s;
        let field_c = (field_l + field_r) / 2.0;
        let text_px = PASSWORD_TEXT_PX * s;
        if n == 0 && self.phase == Phase::Idle {
            let Self { fonts, text, palette, active_prompt, look, .. } = self;
            let ph_font = Font { family: &fonts.ui, size: text_px, weight: 400, tabular: false, tracking: 0.0 };
            let raw_prompt = resolve_field_prompt(active_prompt.as_ref(), look);
            let label = text.shortened_cow(raw_prompt, &ph_font, (field_r - field_l).max(0.0));
            let (_, lh) = text.measure(&label, &ph_font);
            text.draw_centered(pm, &label, &ph_font, field_c, by - lh / 2.0, palette.on_surface_variant, HINT_ALPHA * alpha);
        }
        // Laid out in device pixels from a fixed start edge (the right in
        // right-to-left languages), so typing never moves earlier symbols.
        self.draw_field_input(pm, (field_l, field_r, by), text_px, alpha, now);

        // Status line + Caps Lock.
        let mut y = py + ph + 14.0 * s;
        let checking_label = self.checking_label();
        let Self { fonts, palette, text, note, phase, keyboard, .. } = self;
        let note_font = Font { family: &fonts.ui, size: 14.0 * s, weight: 500, tabular: false, tracking: 0.0 };
        let note_room = lower_note_room(lower, design);
        if let Some((kind, raw)) = resolve_lower_status(note, *phase, checking_label) {
            let shown = text.shortened_cow(raw, &note_font, note_room);
            let (ink, text_alpha) = match kind {
                LowerStatusKind::Error => (palette.urgent_coral, alpha),
                LowerStatusKind::Info => (palette.on_surface_variant, alpha),
                LowerStatusKind::Checking => (palette.on_surface_variant, alpha * 0.8),
            };
            y += text.draw_centered(pm, &shown, &note_font, cx, y, ink, text_alpha).1 + 6.0 * s;
        }
        if keyboard.caps_lock {
            let caps = t("Caps Lock is on");
            let (cw, ch) = text.measure(caps, &note_font);
            let chip_w = cw + 34.0 * s;
            let chip_h = ch + 8.0 * s;
            let chip = paint::rounded_rect(cx - chip_w / 2.0, y, chip_w, chip_h, chip_h / 2.0);
            paint::fill(pm, &chip, &paint::solid(palette.warning_amber, 0.16 * alpha));
            paint::fill(pm, &paint::circle(cx - chip_w / 2.0 + 14.0 * s, y + chip_h / 2.0, 3.5 * s), &paint::solid(palette.warning_amber, alpha));
            text.draw(pm, caps, &note_font, cx - chip_w / 2.0 + 24.0 * s, y + 4.0 * s, palette.warning_amber, alpha);
        }
    }
}

fn avatar_path(shape: mandara_config::desktop::LockAvatarShape, cx: f32, cy: f32, r: f32) -> Option<tiny_skia::Path> {
    let side = r * 2.0;
    let (x, y) = (cx - r, cy - r);
    match shape {
        mandara_config::desktop::LockAvatarShape::Circle => paint::circle(cx, cy, r),
        mandara_config::desktop::LockAvatarShape::Squircle => mandara_core::shape::Shape::Squircle.skia_path(x, y, side, side),
        mandara_config::desktop::LockAvatarShape::RoundedSquare => paint::rounded_rect(x, y, side, side, r * 0.48),
        mandara_config::desktop::LockAvatarShape::Scalloped => mandara_core::avatar_shape::skia_path(0.0, x, y, side),
    }
}

fn line_paint(c: Color, alpha: f32) -> tiny_skia::Paint<'static> {
    paint::solid(c, alpha)
}

fn round_stroke(width: f32) -> tiny_skia::Stroke {
    tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() }
}

fn draw_arrow(pm: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, c: Color, alpha: f32, s: f32) {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(cx - r, cy);
    pb.line_to(cx + r, cy);
    pb.move_to(cx + r * 0.25, cy - r * 0.75);
    pb.line_to(cx + r, cy);
    pb.line_to(cx + r * 0.25, cy + r * 0.75);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &line_paint(c, alpha), &round_stroke(2.2 * s), tiny_skia::Transform::identity(), None);
    }
}

fn draw_padlock(pm: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, c: Color, alpha: f32, s: f32) {
    let body_w = r * 1.7;
    let body_h = r * 1.3;
    let top = cy - body_h * 0.15;
    paint::fill(pm, &paint::rounded_rect(cx - body_w / 2.0, top, body_w, body_h, r * 0.3), &line_paint(c, alpha));
    let mut pb = tiny_skia::PathBuilder::new();
    let sr = r * 0.55;
    pb.move_to(cx - sr, top);
    pb.line_to(cx - sr, top - sr * 0.6);
    pb.cubic_to(cx - sr, top - sr * 1.9, cx + sr, top - sr * 1.9, cx + sr, top - sr * 0.6);
    pb.line_to(cx + sr, top);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &line_paint(c, alpha), &round_stroke(1.8 * s), tiny_skia::Transform::identity(), None);
    }
}

// ─────────────────────────── shell integration ───────────────────────────

/// Locker processes started by this shell.
#[derive(Default)]
struct Children {
    /// The real locker is running (its supervisor thread is alive).
    real: bool,
    /// A lock was asked for while the running locker was already unlocking:
    /// the session is locked again once it is gone.
    relock: bool,
    /// Whether the queued relock was requested by `lock_before_sleep()`, so
    /// the replacement locker still receives [`BEFORE_SLEEP_ENV`].
    relock_before_sleep: bool,
    /// The pid of the real locker this shell started last, so that a claim
    /// tells whose it is.
    pid: Option<u32>,
    /// The real locker was refused, and the one that holds the session
    /// instead is being looked for (see [`wait_for_winner`]): a lock asked
    /// for meanwhile is a relock.
    refused: bool,
    demo: Option<u32>,
}

static CHILDREN: Mutex<Children> = Mutex::new(Children {
    real: false,
    relock: false,
    relock_before_sleep: false,
    pid: None,
    refused: false,
    demo: None,
});

/// `$XDG_RUNTIME_DIR/mandara/relock`: exists while [`Children::relock`] is
/// set, so a shell that restarts before the unlocking locker is gone still
/// locks the session.
fn relock_flag() -> PathBuf {
    locked_marker().with_file_name("relock")
}

/// Sets [`Children::relock`] and its flag on disk.
fn set_relock(children: &mut Children, relock: bool, before_sleep: bool) {
    children.relock = relock;
    if relock {
        children.relock_before_sleep |= before_sleep;
    } else {
        children.relock_before_sleep = false;
    }
    let flag = relock_flag();
    if !relock {
        let _ = std::fs::remove_file(flag);
        return;
    }
    let written = flag.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&flag, ""));
    if let Err(err) = written {
        tracing::warn!("lock screen: a restart of the shell would forget the lock asked for ({}: {err})", flag.display());
    }
}
/// `general.lock_screen`: answer logind lock requests.
static ANSWER_LOGIND: AtomicBool = AtomicBool::new(true);
/// Confirmed state of Plasma's secure locker when running on KWin.
static PLASMA_LOCKED: AtomicBool = AtomicBool::new(false);

/// `$XDG_RUNTIME_DIR/mandara/locked`: exists while a real locker has the
/// session locked (written once the compositor confirms the lock), so the
/// shell can hold a suspend back until the screen really is locked.
pub fn locked_marker() -> PathBuf {
    dirs::runtime_dir().unwrap_or_else(mandara_config::paths::cache_dir).join("mandara").join("locked")
}

/// A real locker that was already running when this shell started (the
/// shell restarted while the session was locked; the locker has its own
/// process group and outlives it). See [`adopt`].
static ADOPTED_LOCKER: AtomicBool = AtomicBool::new(false);

/// Whether a real locker is running: one this shell started, one it found
/// at startup, or Plasma's.
pub fn is_locked() -> bool {
    #[cfg(test)]
    if testing::pretends() {
        return true;
    }
    // All read under the lock: a locker that takes over another's session
    // (see [`locker_gone`]) is watched before that one is forgotten, and
    // never seems to be neither.
    let children = CHILDREN.lock();
    PLASMA_LOCKED.load(Ordering::Relaxed) || ADOPTED_LOCKER.load(Ordering::Relaxed) || children.is_ok_and(|c| c.real)
}

fn plasma_lock_changed(locked: bool) {
    if PLASMA_LOCKED.swap(locked, Ordering::Relaxed) == locked { return; }
    let marker = locked_marker();
    if locked {
        if let Some(parent) = marker.parent() { let _ = std::fs::create_dir_all(parent); }
        if let Err(e) = std::fs::write(&marker, []) { tracing::warn!("recording confirmed Plasma lock: {e}"); }
    } else {
        let _ = std::fs::remove_file(marker);
    }
    announce(locked);
}

/// Listeners told about lock (`true`) / unlock (`false`).
static LISTENERS: Mutex<Vec<async_channel::Sender<bool>>> = Mutex::new(Vec::new());

/// A stream of lock (`true`) / unlock (`false`) transitions.
pub fn subscribe() -> async_channel::Receiver<bool> {
    let (tx, rx) = async_channel::unbounded();
    if let Ok(mut l) = LISTENERS.lock() {
        // Some come and go between two locks (the games).
        l.retain(|tx| !tx.is_closed());
        l.push(tx);
    }
    rx
}

fn tell_listeners(locked: bool) {
    if let Ok(mut l) = LISTENERS.lock() {
        l.retain(|tx| tx.try_send(locked).is_ok());
    }
}

/// A lock for tests of what follows one: nothing is locked, and no hook of
/// the person running them starts.
#[cfg(test)]
pub(crate) mod testing {
    use std::cell::Cell;

    thread_local! {
        /// Only this thread's test sees it.
        static PRETENDS: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn pretends() -> bool {
        PRETENDS.get()
    }

    pub fn pretend(locked: bool) {
        PRETENDS.set(locked);
        super::tell_listeners(locked);
    }
}

fn announce(locked: bool) {
    tell_listeners(locked);
    let event = if locked { mandara_config::power::HookEvent::Locked } else { mandara_config::power::HookEvent::Unlocked };
    mandara_services::hooks::emit(event, &[]);
}

/// Which locker the supervisor starts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LockerKind {
    /// The configured look.
    Full,
    /// The bare look ([`MINIMAL_ENV`]): what is left when the full one
    /// keeps crashing (a wallpaper, widget or font that takes it down).
    Minimal,
}

fn locker_command(demo: bool, kind: LockerKind) -> std::process::Command {
    use std::os::unix::process::CommandExt as _;
    let mut cmd = std::process::Command::new(mandara_config::paths::self_exe());
    cmd.arg("lock");
    if demo {
        cmd.args(["--demo", "--timeout", "60"]);
    }
    if kind == LockerKind::Minimal {
        cmd.env(MINIMAL_ENV, "1");
    }
    // Never inherit a stale before-sleep hint from the environment; only
    // `lock_before_sleep()` explicitly sets it on the command it spawns.
    cmd.env_remove(BEFORE_SLEEP_ENV);
    // The lock screen is a separate process; give it the current software
    // dimming so the overlay covers it too.
    cmd.env(SOFT_ALPHA_ENV, crate::soft_brightness::current_alpha().to_string());
    // Its own process group: the locker must outlive a dying shell.
    cmd.stdin(std::process::Stdio::null()).process_group(0);
    // What only the shell knows (now playing, unread count, weather).
    look::export(&mut cmd);
    cmd
}

/// Whether a locker exit means "it crashed while the session may still be
/// locked" (signal or panic) rather than "unlocked" / "refused".
pub fn crashed(status: std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt as _;
    status.signal().is_some() || matches!(status.code(), Some(101) | Some(RELOCK_EXIT))
}

/// Starts the real locker, restarting it if it crashes (the compositor
/// keeps the session locked meanwhile). While one is running, this only
/// ends its grace period: from then on it needs the password.
pub fn lock_now() -> Result<bool, String> {
    lock_inner(None, false)
}

/// Like [`lock_now`], called from the shell's before-sleep hook so the locker
/// knows a suspend is already underway and can arm wake-triggered biometric
/// unlock before releasing logind's sleep delay inhibitor.
pub fn lock_before_sleep() -> Result<bool, String> {
    lock_inner(None, true)
}

/// Waits for `child` and, while it keeps crashing (the compositor keeps the
/// session locked meanwhile), starts another through `relaunch`. Each kind
/// of locker gets [`MAX_RESTARTS`] within [`RESTART_WINDOW`]: the full look
/// first, then, in case something in it is what crashes, the bare one.
/// Returns when a locker ends without crashing (it unlocked, or was
/// refused), when the bare one keeps crashing too, or when none can be
/// started: true when it was refused, as when another locker holds the
/// session.
fn supervise(mut child: std::process::Child, mut relaunch: impl FnMut(LockerKind) -> std::io::Result<std::process::Child>) -> bool {
    let mut kind = LockerKind::Full;
    let mut restarts: Vec<Instant> = Vec::new();
    loop {
        let status = child.wait();
        if !status.as_ref().is_ok_and(|s| crashed(*s)) {
            return status.is_ok_and(|s| !s.success());
        }
        restarts.retain(|t| t.elapsed() < RESTART_WINDOW);
        if restarts.len() >= MAX_RESTARTS {
            match kind {
                LockerKind::Full => {
                    tracing::error!("lock screen crashed {} times in a minute; falling back to the bare lock screen", restarts.len());
                    kind = LockerKind::Minimal;
                    restarts.clear();
                }
                LockerKind::Minimal => {
                    tracing::error!(
                        "the bare lock screen crashed {} times in a minute too; giving up. The session stays locked: \
                         run `mandara msg lock` from a TTY to start a new locker",
                        restarts.len()
                    );
                    return false;
                }
            }
        }
        restarts.push(Instant::now());
        tracing::warn!("lock screen exited abnormally ({status:?}); restarting it ({kind:?})");
        match relaunch(kind) {
            Ok(next) => child = next,
            Err(err) => {
                tracing::error!("restarting the lock screen: {err}");
                return false;
            }
        }
    }
}

/// The locker (`own`: this shell started it) is gone: forget it and tell
/// the listeners, and lock again if that was asked for too late to stop it
/// unlocking.
fn locker_gone(own: bool) {
    let (relock, relock_before_sleep, newer) = CHILDREN.lock().map_or((false, false, false), |mut c| {
        if own {
            c.real = false;
            c.refused = false;
            c.pid = None;
        }
        // A lock asked for between its exit and now has already started the
        // next locker: the session never stopped being locked.
        let newer = c.real || ADOPTED_LOCKER.load(Ordering::Relaxed);
        if newer {
            return (false, false, true);
        }
        // It was refused when another one runs (a `mandara lock` that was
        // waiting for the unlock, say), and the marker is that one's: the
        // session is still locked, by that one, watched from now on.
        if let Some(pid) = adopt::marker_holder() {
            // Unlocking already, its claim stays, so that a lock asked for
            // from now on comes after it, and so does a relock. Otherwise a
            // relock is answered by it.
            // The marker vouches for the pid; it may not be readable now.
            let unlocking = grace::claim_pid() == Some(pid);
            if unlocking {
                grace::revoke();
            } else {
                grace::clear();
            }
            if adopt::watch(pid) {
                if !unlocking {
                    set_relock(&mut c, false, false);
                }
                return (false, false, true);
            }
        } else {
            grace::clear();
            let _ = std::fs::remove_file(locked_marker());
        }
        // Its flag stays until the next locker runs (see [`relock_now`]), and
        // one left by a locker that couldn't be supervised stays for the next
        // shell: only a locker that runs removes it.
        (std::mem::take(&mut c.relock), std::mem::take(&mut c.relock_before_sleep), false)
    });
    if newer {
        return;
    }
    announce(false);
    if relock {
        relock_now(relock_before_sleep);
    }
}

/// Locks as was asked while a locker was unlocking. Its flag stays on disk
/// until a new locker runs, or another one holds the lock, so a shell that
/// restarts before then still locks. When the locker can't be started it
/// stays too, and the next shell tries again.
fn relock_now(before_sleep: bool) {
    match lock_inner(None, before_sleep) {
        // Held while the flag goes, or a relock asked for in between would
        // lose its own.
        Ok(_) => {
            if let Ok(c) = CHILDREN.lock()
                && !c.relock
            {
                let _ = std::fs::remove_file(relock_flag());
            }
        }
        Err(err) => tracing::error!("lock screen: {err}"),
    }
}

/// Like [`lock_now`]; input within `grace` of the lock unlocks without a
/// password (automatic idle locks, `idle.lock_grace_s`).
pub fn lock_with_grace(grace: Option<Duration>) -> Result<bool, String> {
    lock_inner(grace, false)
}

fn lock_inner(grace: Option<Duration>, before_sleep: bool) -> Result<bool, String> {
    if mandara_compositor::detect() == Some(mandara_compositor::CompositorKind::KWin) {
        if mandara_services::sleep::dry_run() { return Ok(false); }
        let started = mandara_services::plasma_lock::lock()?;
        plasma_lock_changed(true);
        return Ok(started);
    }
    let mut children = CHILDREN.lock().map_err(|e| e.to_string())?;
    if grace.is_none() && !mandara_services::sleep::dry_run() && grace::revoke() {
        // Too late to stop it: lock again once it is gone. Until then the
        // session doesn't count as locked, so a suspend waits. One this
        // shell didn't start (`mandara lock` run by hand or by an idle
        // daemon) is watched from now on, so that its end is seen too.
        // The claim says whose it is: this shell's locker's, unless that one
        // was refused, when it is the one holding the session instead. Before
        // its pid is in it, only the refusal tells.
        let own_claim = grace::claim_pid().map_or(!children.refused, |pid| Some(pid) == children.pid);
        let ours = (children.real && own_claim) || ADOPTED_LOCKER.load(Ordering::Relaxed);
        let outgoing = if ours { None } else { adopt::marker_locker().or_else(grace::claimant) };
        // Without a watch (no pidfds off Linux) it goes on as before.
        // On disk before the marker goes: a shell that restarts in between
        // finds one or the other.
        if ours || outgoing.is_some_and(adopt::watch) {
            set_relock(&mut children, true, before_sleep);
            let _ = std::fs::remove_file(locked_marker());
            return Ok(true);
        }
    }
    // A lock already follows the one that is unlocking; a second locker now
    // would only be refused, or take that lock for itself.
    if children.relock && (children.real || ADOPTED_LOCKER.load(Ordering::Relaxed)) {
        children.relock_before_sleep |= before_sleep;
        return Ok(true);
    }
    // This shell's locker was refused, and the one holding the session
    // instead is still being looked for: the lock comes once that is known,
    // from that one or from a new one (see [`locker_gone`]), instead of being
    // taken for already answered.
    if children.real && children.refused {
        set_relock(&mut children, true, before_sleep);
        return Ok(true);
    }
    if children.real {
        return Ok(false);
    }
    if mandara_services::sleep::dry_run() {
        tracing::info!("dry run: lock the screen (grace {grace:?})");
        return Ok(false);
    }
    // One this shell did not start (before a shell restart, or by hand): a
    // second would only be refused, and its exit would remove the marker.
    if adopt::marker_locker().is_some() {
        return Ok(false);
    }
    let mut command = locker_command(false, LockerKind::Full);
    // Whatever a locker that died left behind: nobody alive is in the marker,
    // and a suspend would take it for this lock.
    grace::clear();
    let _ = std::fs::remove_file(locked_marker());
    if let Some(length) = grace {
        grace::grant(&mut command, length);
    }
    if before_sleep {
        command.env(BEFORE_SLEEP_ENV, "1");
    }
    let child = command.spawn().map_err(|e| format!("{}: {e}", t("Could not start the lock screen")))?;
    children.real = true;
    children.pid = Some(child.id());
    // A relock this lock answers is forgotten on disk only once its
    // supervisor runs (below): until then a restart must still lock.
    children.relock_before_sleep = false;
    let relock_pending = std::mem::take(&mut children.relock) || relock_flag().exists();
    drop(children);
    announce(true);
    // The supervisor thread takes the child from this slot. If the thread
    // cannot be started, the child is still here to be stopped, so a failed
    // spawn never leaves a locker nobody waits for (and `real` stuck on).
    let slot = Arc::new(Mutex::new(Some(child)));
    let handoff = Arc::clone(&slot);
    let spawned = std::thread::Builder::new().name("mandara-lock-supervisor".into()).spawn(move || {
        let child = handoff.lock().unwrap_or_else(PoisonError::into_inner).take();
        let refused = child.is_some_and(|child| {
            supervise(child, |kind| {
                // It crashed instead of unlocking; the next one has no grace.
                let mut c = CHILDREN.lock().ok();
                if let Some(c) = c.as_mut() {
                    set_relock(c, false, false);
                    grace::clear();
                }
                let next = locker_command(false, kind).spawn();
                if let (Some(c), Ok(next)) = (c.as_mut(), &next) {
                    c.pid = Some(next.id());
                }
                next
            })
        });
        if refused {
            if let Ok(mut c) = CHILDREN.lock() {
                c.refused = true;
            }
            wait_for_winner();
        }
        locker_gone(true);
    });
    if let Err(err) = spawned {
        if let Some(mut child) = slot.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // A relock it answered stays on disk: the next shell tries again.
        locker_gone(true);
        return Err(format!("{}: {err}", t("Could not start the lock screen")));
    }
    // Unless a newer one was asked for meanwhile.
    if relock_pending
        && let Ok(c) = CHILDREN.lock()
        && !c.relock
    {
        let _ = std::fs::remove_file(relock_flag());
    }
    Ok(true)
}

fn start_demo() -> Result<u32, String> {
    stop_demo();
    let mut child = locker_command(true, LockerKind::Full).spawn().map_err(|e| format!("{}: {e}", t("Could not start the lock screen")))?;
    let pid = child.id();
    CHILDREN.lock().map_err(|e| e.to_string())?.demo = Some(pid);
    let _ = std::thread::Builder::new().name("mandara-lock-demo".into()).spawn(move || {
        let _ = child.wait();
        if let Ok(mut c) = CHILDREN.lock()
            && c.demo == Some(pid)
        {
            c.demo = None;
        }
    });
    Ok(pid)
}

/// Closes a running demo (never touches the real locker).
fn stop_demo() -> bool {
    let pid = CHILDREN.lock().ok().and_then(|mut c| c.demo.take());
    if let Some(pid) = pid {
        // SAFETY: plain kill(2) on a child we spawned (reaped by its thread).
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        return true;
    }
    false
}

/// Shell startup: takes over what a shell before it left running, a locker
/// and a lock asked for while that locker was unlocking.
pub fn recover() {
    adopt::adopt_running_locker();
    // Asked again: the locker is watched if it still runs, and the session
    // is locked if it doesn't.
    if relock_flag().exists() {
        relock_now(false);
    }
}

/// Shell startup: answer logind lock requests while `general.lock_screen`.
pub fn init(cx: &mut gpui::App) {
    look::init(cx);
    recover();
    if mandara_compositor::detect() == Some(mandara_compositor::CompositorKind::KWin) {
        mandara_services::plasma_lock::watch(plasma_lock_changed);
    }
    let store = crate::state::config(cx);
    ANSWER_LOGIND.store(store.read(cx).get().general.lock_screen, Ordering::Relaxed);
    cx.observe(&store, |store, cx| ANSWER_LOGIND.store(store.read(cx).get().general.lock_screen, Ordering::Relaxed)).detach();
    mandara_services::logind::watch_lock_requests(|| {
        if ANSWER_LOGIND.load(Ordering::Relaxed)
            && let Err(err) = lock_now()
        {
            tracing::error!("lock screen: {err}");
        }
    });
}

/// `lock [--demo | --stop-demo]`.
pub fn register(r: &mut PluginRegistry) {
    r.command(
        "lock",
        CommandSpec::new("lock", tk("Lock the screen (--demo previews it without locking; --stop-demo closes the preview)"), |a, _| match a.get(0) {
            Some("--demo") => Ok(json!({ "demo": true, "pid": start_demo()? })),
            Some("--stop-demo") => Ok(json!({ "demo": false, "stopped": stop_demo() })),
            _ => Ok(json!({ "locked": true, "started": lock_now()? })),
        })
        .arg(ArgSpec::optional("mode", ArgKind::Enum, tk("--demo shows the lock screen as a harmless preview")).choices(&["--demo", "--stop-demo"]))
        .example("lock")
        .example("lock --demo"),
    );
}

#[cfg(test)]
mod tests {
    use super::pam::{Conversation, Prompt};
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Accept;
    impl Authenticator for Accept {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            let password = match conv.answer(Prompt::Secret("Password: ")) {
                Ok(Some(pw)) => pw,
                _ => return AuthResult { ok: false, error: Some("cancelled".into()), messages: Vec::new() },
            };
            AuthResult { ok: password.as_str() == "open sesame", error: Some("nope".into()), messages: vec![("Account locked for 10 minutes".into(), true)] }
        }
    }

    /// A PAM module that never answers, until `release` is set.
    struct Hang(Arc<AtomicBool>);
    impl Authenticator for Hang {
        fn authenticate(&mut self, _: &str, _conv: &mut dyn Conversation) -> AuthResult {
            while !self.0.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            AuthResult { ok: false, error: None, messages: Vec::new() }
        }
    }

    /// A PAM module that takes its worker thread down.
    struct Crash;
    impl Authenticator for Crash {
        fn authenticate(&mut self, _: &str, _conv: &mut dyn Conversation) -> AuthResult {
            panic!("the PAM module crashed (expected by the test)");
        }
    }

    /// A screen whose first password check hangs until `release` is set and
    /// whose later ones (on a fresh worker) are [`Accept`]ed.
    fn screen_that_hangs_once(demo: bool, release: &Arc<AtomicBool>) -> LockScreen {
        let (release, made) = (Arc::clone(release), Arc::new(AtomicUsize::new(0)));
        screen_with(demo, move || -> Box<dyn Authenticator> {
            if made.fetch_add(1, Ordering::Relaxed) == 0 { Box::new(Hang(Arc::clone(&release))) } else { Box::new(Accept) }
        })
    }

    /// The symbol seed of every test screen, so the shapes never depend on
    /// the clock a test happens to start at.
    const TEST_SYMBOL_SEED: u64 = 0x5EED_5AFE_AB1E_0001;

    fn screen(demo: bool) -> LockScreen {
        screen_with(demo, || Box::new(Accept))
    }

    /// A test screen whose password checks run `make`'s authenticators.
    fn screen_with(demo: bool, make: impl Fn() -> Box<dyn Authenticator> + Send + Sync + 'static) -> LockScreen {
        let user = PasswdEntry { name: "amira".into(), display: "Amira Said".into(), home: PathBuf::from("/nonexistent") };
        let mut s = LockScreen::new(
            demo,
            mandara_theme::engine::default_palette(true),
            Fonts { display: "Inter".into(), ui: "Inter".into(), arabic: "Alexandria".into(), fallbacks: Vec::new() },
            true,
            user,
            AuthWorker::new(make),
            None,
            None,
        );
        s.symbol_seed = TEST_SYMBOL_SEED;
        s
    }

    /// Meridian's dark text has no card behind it: over any wallpaper, a
    /// black one or one that is dark on one side only, the ink of the hint
    /// (the faintest line) keeps its contrast.
    #[test]
    fn meridian_text_reads_over_dark_wallpapers() {
        let picture = |left: &str, right: &str| {
            let mut pm = Pixmap::new(320, 180).unwrap();
            pm.fill(paint::skia(Color::hex(left), 1.0));
            pm.fill_rect(tiny_skia::Rect::from_xywh(160.0, 0.0, 160.0, 180.0).unwrap(), &paint::solid(Color::hex(right), 1.0), tiny_skia::Transform::identity(), None);
            pm
        };
        for (left, right) in [("#000000", "#000000"), ("#ffe8d0", "#241433"), ("#7a3b52", "#101820"), ("#f6f2ea", "#f6f2ea")] {
            let mut s = screen(false);
            let mut look = look::LockLook::default();
            look.cfg.design = mandara_config::desktop::LockDesign::Meridian;
            s.set_look(look, None);
            s.wallpaper = Some(picture(left, right));
            let hint = s.palette.on_surface_variant;
            let ink = hint.to_srgba();
            let pm = s.background(640, 360).clone();
            for (x, y) in [(60, 215), (320, 215), (600, 215), (320, 20), (320, 345)] {
                let c = pm.pixel(x, y).unwrap();
                // The hint is drawn see-through; blend it in sRGB as painted.
                let mix = |ink: f32, under: u8| ink * HINT_ALPHA + f32::from(under) / 255.0 * (1.0 - HINT_ALPHA);
                let ground = Color::from_rgba8(c.red(), c.green(), c.blue(), 255);
                let to8 = |v: f32| (v * 255.0).round() as u8;
                let text = Color::from_rgba8(to8(mix(ink.red, c.red())), to8(mix(ink.green, c.green())), to8(mix(ink.blue, c.blue())), 255);
                let contrast = text.contrast_ratio(ground);
                assert!(contrast >= 4.5, "{left} to {right} at {x},{y}: {contrast:.2}");
            }
        }
    }

    /// Pins what the wall clock would change between two frames: a fixed
    /// clock face and no date, so frames compare pixel for pixel even
    /// across a minute or midnight.
    fn still_face(s: &mut LockScreen) {
        s.look.time_pattern = "12:00".into();
        s.look.custom_time = true;
        s.look.cfg.show_date = false;
    }

    /// A moment after every pop, morph and fade so far is over (they start at the
    /// real time of each key press, however slowly the test runs).
    fn settled() -> Instant {
        let hold = Duration::from_millis(u64::from(mandara_config::desktop::defaults::LOCK_SHAPE_HOLD_MS));
        Instant::now() + symbols::POP.max(symbols::FADE).max(hold + symbols::MORPH) + Duration::from_millis(100)
    }

    #[test]
    fn software_dimming_darkens_the_lock_frame() {
        let mut s = screen(false);
        s.reveal.snap_to(1.0);
        still_face(&mut s);
        let bright = frame(&mut s, 1.0, settled());
        s.set_soft_alpha(0.5);
        let dim = frame(&mut s, 1.0, settled());
        let light = |pm: &tiny_skia::Pixmap| -> u64 { pm.pixels().iter().map(|p| u64::from(p.red()) + u64::from(p.green()) + u64::from(p.blue())).sum() };
        assert!(light(&dim) < light(&bright), "the overlay must darken the lock screen");
        assert_eq!(dim.pixels()[0].alpha(), bright.pixels()[0].alpha(), "the lock surface stays opaque");
    }

    fn type_text(s: &mut LockScreen, text: &str) {
        for c in text.chars() {
            s.key(KeyInput { keysym: c as u32, utf8: c.to_string(), ctrl: false, alt: false });
        }
    }

    fn press(s: &mut LockScreen, keysym: u32) {
        s.key(KeyInput { keysym, utf8: String::new(), ctrl: false, alt: false });
    }

    fn settle(s: &mut LockScreen) -> AppControl {
        let mut now = Instant::now();
        for _ in 0..2000 {
            now += Duration::from_millis(8);
            let c = s.update(now);
            if c != AppControl::Continue || (s.phase != Phase::Checking && !s.animating) {
                return c;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        AppControl::Continue
    }

    #[test]
    fn pending_widget_work_keeps_the_lock_loop_responsive_after_animation() {
        let mut screen = screen(true);
        screen.animating = false;
        let now = Instant::now();
        screen.deadline = Some(now);
        let cfg = mandara_config::preauth::Widgets { items: vec![mandara_config::desktop_widgets::DesktopWidget::default()], ..Default::default() };
        screen.widgets.update(&cfg, (640, 360), &crate::backdrop::paint::FontNames::default(), &screen.palette, true, false);
        assert!(screen.widgets.pending());
        assert_eq!(screen.next_wakeup(now), ANIMATION_TICK);
        screen.widgets.clear();
        assert_eq!(screen.next_wakeup(now), Duration::ZERO);
        screen.animating = true;
        assert_eq!(screen.next_wakeup(now), ANIMATION_TICK);
    }

    #[test]
    fn initials_take_the_first_and_last_names() {
        assert_eq!(initials("Layla Nour"), "LN");
    }

    #[test]
    fn wrong_password_shakes_and_shows_the_module_message() {
        let mut s = screen(false);
        type_text(&mut s, "guess");
        assert_eq!(s.typed.len(), 5);
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        assert!(s.password.is_empty(), "the password leaves the UI on submit");
        assert_eq!(settle(&mut s), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.note, Some(Note::Error("Account locked for 10 minutes".into())));
        assert_eq!(s.attempts, 1);
    }

    #[test]
    fn right_password_unlocks_after_the_exit_animation() {
        let mut s = screen(false);
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn editing_keys() {
        let mut s = screen(false);
        type_text(&mut s, "abc");
        press(&mut s, keys::BACKSPACE);
        assert_eq!(s.password.as_str(), "ab");
        s.key(KeyInput { keysym: keys::BACKSPACE, utf8: String::new(), ctrl: true, alt: false });
        assert!(s.password.is_empty() && s.typed.is_empty());
        // Empty submit nudges instead of calling PAM.
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Idle);
        assert!(matches!(s.note, Some(Note::Info(_))));
        // Escape clears on a real lock but never exits.
        type_text(&mut s, "xy");
        press(&mut s, keys::ESCAPE);
        assert!(s.password.is_empty());
        assert_eq!(s.update(Instant::now()), AppControl::Continue);
    }

    #[test]
    fn a_hung_password_check_times_out_and_the_next_one_works() {
        let release = Arc::new(AtomicBool::new(false));
        let mut s = screen_that_hangs_once(false, &release);
        type_text(&mut s, "guess");
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        let since = s.checking_since.expect("the check started");
        // Just short of the limit it is still waited for.
        assert_eq!(s.update(since + AUTH_TIMEOUT - Duration::from_millis(1)), AppControl::Continue);
        assert_eq!(s.phase, Phase::Checking);
        // At the limit the lock screen gives up on it and says why.
        assert_eq!(s.update(since + AUTH_TIMEOUT), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.note, Some(Note::Error(t("The password check took too long — try again").into())));
        assert!(s.checking_since.is_none() && s.typed.is_empty());
        // The abandoned attempt never delivers a late answer; a fresh worker
        // takes the next one.
        release.store(true, Ordering::Relaxed);
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn escape_cancels_a_password_check_that_never_ends() {
        let release = Arc::new(AtomicBool::new(false));
        let mut s = screen_that_hangs_once(false, &release);
        type_text(&mut s, "guess");
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        // Other keys wait for the answer; Escape leaves, on a real lock too.
        type_text(&mut s, "x");
        assert_eq!(s.phase, Phase::Checking);
        press(&mut s, keys::ESCAPE);
        assert_eq!(s.phase, Phase::Idle);
        assert!(s.note.is_none() && s.checking_since.is_none());
        assert_eq!(s.update(Instant::now()), AppControl::Continue, "a real lock never exits");
        release.store(true, Ordering::Relaxed);
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn escape_during_a_demo_password_check_closes_the_demo() {
        let release = Arc::new(AtomicBool::new(false));
        let mut s = screen_that_hangs_once(true, &release);
        type_text(&mut s, "guess");
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        press(&mut s, keys::ESCAPE);
        assert_eq!(s.update(Instant::now() + Duration::from_millis(1)), AppControl::Exit);
        release.store(true, Ordering::Relaxed);
    }

    #[test]
    fn a_password_check_whose_worker_dies_is_reported_and_replaced() {
        let made = Arc::new(AtomicUsize::new(0));
        let mut s = screen_with(false, move || -> Box<dyn Authenticator> {
            if made.fetch_add(1, Ordering::Relaxed) == 0 { Box::new(Crash) } else { Box::new(Accept) }
        });
        type_text(&mut s, "guess");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle, "the lock screen does not wait for an answer that cannot come");
        assert_eq!(s.note, Some(Note::Error(t("The password check failed — try again").into())));
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn the_typed_password_buffer_is_wiped_whole() {
        let mut s = screen(false);
        type_text(&mut s, "secret");
        press(&mut s, keys::BACKSPACE);
        press(&mut s, keys::BACKSPACE);
        s.key(KeyInput { keysym: keys::BACKSPACE, utf8: String::new(), ctrl: true, alt: false });
        assert!(s.password.is_empty());
        // SAFETY: reading the buffer's own spare capacity, which a wipe of
        // only the live bytes would leave with the backspaced characters.
        let spare = unsafe { std::slice::from_raw_parts(s.password.as_ptr(), s.password.capacity()) };
        assert!(spare.iter().all(|b| *b == 0), "a deleted character survived in the buffer");
    }

    #[test]
    fn demo_escape_exits() {
        let mut s = screen(true);
        press(&mut s, keys::ESCAPE);
        assert_eq!(s.update(Instant::now() + Duration::from_millis(1)), AppControl::Exit);
    }

    fn pump_until(s: &mut LockScreen, mut cond: impl FnMut(&LockScreen) -> bool) {
        let mut now = Instant::now();
        for _ in 0..2000 {
            now += Duration::from_millis(8);
            let _ = s.update(now);
            if cond(s) {
                return;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        panic!("condition did not become true within timeout (phase={:?}, note={:?}, prompt={:?})", s.phase, s.note, s.active_prompt);
    }

    struct BiometricThenPassword {
        release_scan: Arc<AtomicBool>,
        scan_succeeds: bool,
        password_attempts: Arc<AtomicUsize>,
    }

    impl Authenticator for BiometricThenPassword {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            if conv.answer(Prompt::Info("Look at the camera")).is_err() {
                return AuthResult { ok: false, error: None, messages: Vec::new() };
            }
            while !self.release_scan.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if self.scan_succeeds {
                return AuthResult { ok: true, error: None, messages: Vec::new() };
            }
            if conv.answer(Prompt::Error("Face not recognized")).is_err() {
                return AuthResult { ok: false, error: None, messages: Vec::new() };
            }
            self.password_attempts.fetch_add(1, Ordering::AcqRel);
            match conv.answer(Prompt::Secret("Password: ")) {
                Ok(Some(pw)) if pw.as_str() == "open sesame" => AuthResult { ok: true, error: None, messages: Vec::new() },
                Ok(_) => AuthResult { ok: false, error: Some(t("Wrong password").into()), messages: Vec::new() },
                Err(()) => AuthResult { ok: false, error: None, messages: Vec::new() },
            }
        }
    }

    #[test]
    fn live_pam_messages_update_the_lock_screen_while_checking() {
        let release = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let attempts = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword { release_scan: Arc::clone(&r), scan_succeeds: true, password_attempts: Arc::clone(&a) })
        });
        s.start_passwordless();
        assert_eq!(s.phase, Phase::Checking);
        pump_until(&mut s, |s| s.note == Some(Note::Info("Look at the camera".into())));
        assert_eq!(s.phase, Phase::Checking);
        release.store(true, Ordering::Release);
        assert_eq!(settle(&mut s), AppControl::Unlock);
        assert_eq!(attempts.load(Ordering::Acquire), 0);
    }

    #[test]
    fn biometric_miss_hands_over_to_password_field_without_burning_dummy_attempt() {
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let attempts = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword { release_scan: Arc::clone(&r), scan_succeeds: false, password_attempts: Arc::clone(&a) })
        });
        s.start_passwordless();
        pump_until(&mut s, |s| s.active_prompt.is_some());
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.field_prompt(), "Password");
        assert!(s.is_secret_input());
        assert_eq!(s.note, Some(Note::Error("Face not recognized".into())));
        assert_eq!(attempts.load(Ordering::Acquire), 1);

        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Idle);
        assert!(s.active_prompt.is_some());
        assert_eq!(s.note, Some(Note::Info(t("Type your password").into())));

        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
        assert_eq!(attempts.load(Ordering::Acquire), 1);
    }

    #[test]
    fn biometric_miss_then_wrong_password_reports_wrong_password() {
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let attempts = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword { release_scan: Arc::clone(&r), scan_succeeds: false, password_attempts: Arc::clone(&a) })
        });
        s.start_passwordless();
        pump_until(&mut s, |s| s.active_prompt.is_some());
        assert_eq!(s.note, Some(Note::Error("Face not recognized".into())));

        type_text(&mut s, "wrong");
        press(&mut s, keys::RETURN);
        pump_until(&mut s, |s| s.phase == Phase::Idle);
        assert_eq!(s.note, Some(Note::Error(t("Wrong password").into())));
        assert!(s.active_prompt.is_none());
    }

    struct HungBiometricAcceptsLate {
        release: Arc<AtomicBool>,
        finished: Arc<AtomicBool>,
    }

    impl Authenticator for HungBiometricAcceptsLate {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            let _ = conv.answer(Prompt::Info("Look at the camera"));
            while !self.release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            self.finished.store(true, Ordering::Release);
            AuthResult { ok: true, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn typing_during_hung_passwordless_scan_cancels_and_keeps_every_keystroke() {
        let release = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let f = Arc::clone(&finished);
        let made = Arc::new(AtomicUsize::new(0));
        let mut s = screen_with(false, move || -> Box<dyn Authenticator> {
            if made.fetch_add(1, Ordering::AcqRel) == 0 {
                Box::new(HungBiometricAcceptsLate { release: Arc::clone(&r), finished: Arc::clone(&f) })
            } else {
                Box::new(Accept)
            }
        });
        s.start_passwordless();
        pump_until(&mut s, |s| s.note == Some(Note::Info("Look at the camera".into())));

        s.key(KeyInput { keysym: keys::SHIFT_L, utf8: String::new(), ctrl: false, alt: false });
        assert_eq!(s.phase, Phase::Checking);

        type_text(&mut s, "o");
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.password.as_str(), "o");
        assert!(s.note.is_none());

        release.store(true, Ordering::Release);
        let start = Instant::now();
        while !finished.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(2), "abandoned biometric worker did not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(s.update(Instant::now()), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);

        type_text(&mut s, "pen sesame");
        assert_eq!(s.password.as_str(), "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    struct PasswordThenVisibleOtp;
    impl Authenticator for PasswordThenVisibleOtp {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            let Ok(Some(pw)) = conv.answer(Prompt::Secret("Password: ")) else {
                return AuthResult { ok: false, error: None, messages: Vec::new() };
            };
            if pw.as_str() != "open sesame" {
                return AuthResult { ok: false, error: Some(t("Wrong password").into()), messages: Vec::new() };
            }
            let _ = conv.answer(Prompt::Info("Enter your 6-digit code"));
            let Ok(Some(otp)) = conv.answer(Prompt::Visible("Verification code: ")) else {
                return AuthResult { ok: false, error: None, messages: Vec::new() };
            };
            AuthResult { ok: otp.as_str() == "654321", error: Some(t("Wrong password").into()), messages: Vec::new() }
        }
    }

    #[test]
    fn multi_step_password_then_visible_otp_renders_and_unlocks() {
        let mut s = screen_with(false, || Box::new(PasswordThenVisibleOtp));
        s.reveal.snap_to(1.0);
        still_face(&mut s);
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        pump_until(&mut s, |s| s.active_prompt.is_some());
        assert_eq!(s.phase, Phase::Idle);
        assert!(!s.is_secret_input());
        assert_eq!(s.field_prompt(), "Verification code");
        assert_eq!(s.note, Some(Note::Info("Enter your 6-digit code".into())));

        type_text(&mut s, "654321");
        s.morph.snap_to_target();
        s.spin.snap_to_target();
        let after_type = Instant::now();
        s.update(after_type);
        assert!(!s.animating, "typing into a visible prompt should not spin symbol animations");
        assert!(s.next_wakeup(after_type) > ANIMATION_TICK);

        let long_note = "Please check your authenticator device and enter the full verification code shown on screen before continuing";
        s.note = Some(Note::Info(long_note.into()));
        let long_visible: String = "0123456789".repeat(20);
        s.password = Zeroizing::new(long_visible);
        let designs = [
            mandara_config::desktop::LockDesign::Mandara,
            mandara_config::desktop::LockDesign::MaterialYou,
            mandara_config::desktop::LockDesign::MidnightCard,
            mandara_config::desktop::LockDesign::Ghostline,
            mandara_config::desktop::LockDesign::ChromeHalo,
            mandara_config::desktop::LockDesign::Meridian,
        ];
        for rtl in [false, true] {
            s.rtl = rtl;
            for design in designs {
                let mut look = look::LockLook::default();
                look.cfg.design = design;
                s.set_look(look, None);
                let rendered = frame(&mut s, 1.0, settled());
                assert!(rendered.width() > 0);
            }
        }
        s.rtl = false;
        s.password = Zeroizing::new("654321".into());

        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    struct PromptCancelRecorder {
        cancelled: Arc<AtomicBool>,
    }

    impl Authenticator for PromptCancelRecorder {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            if conv.answer(Prompt::Secret("Verification code: ")).is_err() {
                self.cancelled.store(true, Ordering::Release);
            }
            AuthResult { ok: false, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn escape_cancels_active_pam_prompt_and_wipes_typed_buffer() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let mut s = screen_with(false, move || Box::new(PromptCancelRecorder { cancelled: Arc::clone(&flag) }));
        s.start_passwordless();
        pump_until(&mut s, |s| s.active_prompt.is_some());
        type_text(&mut s, "123456");
        press(&mut s, keys::ESCAPE);
        assert_eq!(s.phase, Phase::Idle);
        assert!(s.active_prompt.is_none());
        assert!(s.password.is_empty());
        let spare = unsafe { std::slice::from_raw_parts(s.password.as_ptr(), s.password.capacity()) };
        assert!(spare.iter().all(|b| *b == 0), "cancelled prompt input survived in buffer");
        let start = Instant::now();
        while !cancelled.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(2), "PAM prompt did not receive cancel");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    struct PromptThenHang {
        cancelled: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
    }

    impl Authenticator for PromptThenHang {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            let Ok(Some(_)) = conv.answer(Prompt::Secret("Password: ")) else {
                self.cancelled.store(true, Ordering::Release);
                return AuthResult { ok: false, error: None, messages: Vec::new() };
            };
            while !self.release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            AuthResult { ok: false, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn waiting_at_pam_prompt_does_not_time_out_until_submitted() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let c = Arc::clone(&cancelled);
        let r = Arc::clone(&release);
        let mut s = screen_with(false, move || Box::new(PromptThenHang { cancelled: Arc::clone(&c), release: Arc::clone(&r) }));
        s.reveal.snap_to(1.0);
        still_face(&mut s);

        s.start_passwordless();
        pump_until(&mut s, |s| s.active_prompt.is_some());
        assert_eq!(settle(&mut s), AppControl::Continue);
        let deadline = s.prompt_deadline.expect("prompt idle deadline is set");
        let mid = Instant::now() + AUTH_TIMEOUT + AUTH_TIMEOUT;
        assert!(mid < deadline, "prompt idle timeout must outlast the check timeout");
        assert_eq!(s.update(mid), AppControl::Continue);
        assert!(s.active_prompt.is_some(), "prompt must stay open before the 2-minute idle limit");
        assert!(!s.animating, "waiting at a PAM prompt must not spin");
        let before_deadline = deadline - Duration::from_millis(250);
        assert!(s.next_wakeup(before_deadline) <= Duration::from_millis(250), "wakeup must fire at the prompt idle deadline");
        assert_eq!(s.next_wakeup(deadline), Duration::ZERO);

        // A key press resets the 2-minute idle timer.
        s.prompt_deadline = Some(Instant::now() + Duration::from_secs(5));
        type_text(&mut s, "1");
        let refreshed = s.prompt_deadline.expect("typing keeps the prompt deadline set");
        assert!(refreshed > Instant::now() + PROMPT_IDLE_TIMEOUT - Duration::from_secs(5));

        // A key that arrives after the deadline, before the update that
        // notices it, ends the prompt instead of reviving it.
        s.prompt_deadline = Some(Instant::now());
        type_text(&mut s, "2");
        assert!(s.active_prompt.is_none() && s.prompt_deadline.is_none());
        assert!(s.password.is_empty(), "the late key answers nothing");
        s.start_passwordless();
        pump_until(&mut s, |s| s.active_prompt.is_some());
        type_text(&mut s, "1");
        let refreshed = s.prompt_deadline.expect("typing keeps the prompt deadline set");

        // Two minutes without a key press abandons the prompt, wipes input and
        // returns to the normal password field.
        assert_eq!(s.update(refreshed), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);
        assert!(s.active_prompt.is_none());
        assert!(s.prompt_deadline.is_none());
        assert!(s.note.is_none());
        assert!(s.password.is_empty());
        let spare = unsafe { std::slice::from_raw_parts(s.password.as_ptr(), s.password.capacity()) };
        assert!(spare.iter().all(|b| *b == 0), "timed-out prompt input survived in buffer");
        let wait_start = Instant::now();
        while !cancelled.load(Ordering::Acquire) {
            assert!(wait_start.elapsed() < Duration::from_secs(2), "timed-out PAM prompt did not unblock");
            std::thread::sleep(Duration::from_millis(2));
        }

        // Submitting an answer switches from the 2-minute idle timeout to the
        // 30-second check timeout.
        s.start_passwordless();
        pump_until(&mut s, |s| s.active_prompt.is_some());
        type_text(&mut s, "secret");
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        assert!(s.prompt_deadline.is_none(), "prompt idle deadline clears once submitted");
        let since = s.checking_since.expect("timeout clock starts on response submit");
        assert_eq!(s.update(since + AUTH_TIMEOUT), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.note, Some(Note::Error(t("The password check took too long — try again").into())));
        release.store(true, Ordering::Release);
    }

    struct CountingPam(Arc<AtomicUsize>);
    impl Authenticator for CountingPam {
        fn authenticate(&mut self, _: &str, _conv: &mut dyn Conversation) -> AuthResult {
            self.0.fetch_add(1, Ordering::AcqRel);
            AuthResult { ok: false, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn empty_enter_in_default_mode_never_calls_pam() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let mut s = screen_with(false, move || Box::new(CountingPam(Arc::clone(&c))));
        assert_eq!(s.look.cfg.biometric_trigger, LockBiometricTrigger::Off);
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.note, Some(Note::Info(t("Type your password").into())));
        // Wake signals also do nothing when trigger mode is Off.
        let now = Instant::now();
        s.on_wake_event(wake::WakeEvent::Suspend, now);
        s.on_wake_event(wake::WakeEvent::Resume, now + Duration::from_secs(5));
        s.on_wake_event(wake::WakeEvent::DisplayOff, now + Duration::from_secs(6));
        s.on_wake_event(wake::WakeEvent::DisplayOn, now + Duration::from_secs(10));
        assert_eq!(s.phase, Phase::Idle);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(calls.load(Ordering::Acquire), 0);
    }

    #[test]
    fn on_enter_mode_triggers_passwordless_on_empty_enter_and_ignores_wake() {
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let password_attempts = Arc::new(AtomicUsize::new(0));
        let p = Arc::clone(&password_attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword {
                release_scan: Arc::clone(&r),
                scan_succeeds: true,
                password_attempts: Arc::clone(&p),
            })
        });
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnEnter;

        // Wake events never trigger in OnEnter mode.
        let now = Instant::now();
        s.on_wake_event(wake::WakeEvent::Suspend, now);
        s.on_wake_event(wake::WakeEvent::Resume, now + Duration::from_secs(5));
        s.on_wake_event(wake::WakeEvent::DisplayOff, now + Duration::from_secs(6));
        s.on_wake_event(wake::WakeEvent::DisplayOn, now + Duration::from_secs(10));
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.attempts, 0);

        // Empty Enter starts a passwordless check and unlocks on success.
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.attempts, 1);
        assert_eq!(settle(&mut s), AppControl::Unlock);
        assert_eq!(password_attempts.load(Ordering::Acquire), 0);
    }

    #[test]
    fn on_enter_miss_hands_over_to_password_and_typing_interrupts_hung_scan() {
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let password_attempts = Arc::new(AtomicUsize::new(0));
        let p = Arc::clone(&password_attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword {
                release_scan: Arc::clone(&r),
                scan_succeeds: false,
                password_attempts: Arc::clone(&p),
            })
        });
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnEnter;
        press(&mut s, keys::RETURN);
        pump_until(&mut s, |s| s.active_prompt.is_some());
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.note, Some(Note::Error("Face not recognized".into())));
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
        assert_eq!(password_attempts.load(Ordering::Acquire), 1);

        // Typing interrupts a hung passwordless scan started by empty Enter.
        let hung_release = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let hr = Arc::clone(&hung_release);
        let fin = Arc::clone(&finished);
        let made = Arc::new(AtomicUsize::new(0));
        let mut s = screen_with(false, move || -> Box<dyn Authenticator> {
            if made.fetch_add(1, Ordering::AcqRel) == 0 {
                Box::new(HungBiometricAcceptsLate { release: Arc::clone(&hr), finished: Arc::clone(&fin) })
            } else {
                Box::new(Accept)
            }
        });
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnEnter;
        press(&mut s, keys::RETURN);
        pump_until(&mut s, |s| s.note == Some(Note::Info("Look at the camera".into())));
        type_text(&mut s, "open sesame");
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.password.as_str(), "open sesame");
        hung_release.store(true, Ordering::Release);
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn on_wake_starts_disarmed_arms_on_sleep_or_display_off_and_fires_once_per_wake() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let mut s = screen_with(false, move || Box::new(CountingPam(Arc::clone(&c))));
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnWake;
        let t0 = Instant::now();

        // Starts disarmed on initial lock: DisplayOn / Resume without prior
        // Suspend or DisplayOff must never call PAM.
        s.on_wake_event(wake::WakeEvent::DisplayOn, t0);
        s.on_wake_event(wake::WakeEvent::Resume, t0 + Duration::from_secs(1));
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.attempts, 0);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(calls.load(Ordering::Acquire), 0);

        // Suspend + DisplayOff + Resume + multiple DisplayOn fires ONCE.
        s.on_wake_event(wake::WakeEvent::Suspend, t0 + Duration::from_secs(10));
        s.on_wake_event(wake::WakeEvent::DisplayOff, t0 + Duration::from_secs(10));
        assert_eq!(s.attempts, 0);
        let wake_at = t0 + Duration::from_secs(30);
        s.on_wake_event(wake::WakeEvent::Resume, wake_at);
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.attempts, 1);
        pump_until(&mut s, |s| s.phase == Phase::Idle);
        assert_eq!(calls.load(Ordering::Acquire), 1);

        // Multiple outputs reporting DisplayOn right after Resume must not fire again.
        s.on_wake_event(wake::WakeEvent::DisplayOn, wake_at + Duration::from_millis(20));
        s.on_wake_event(wake::WakeEvent::DisplayOn, wake_at + Duration::from_millis(60));
        assert_eq!(s.attempts, 1);
        assert_eq!(calls.load(Ordering::Acquire), 1);

        // Display-off -> display-on after cooldown fires once more.
        let off_at = wake_at + wake::WAKE_COOLDOWN + Duration::from_secs(2);
        s.on_wake_event(wake::WakeEvent::DisplayOff, off_at);
        s.on_wake_event(wake::WakeEvent::DisplayOn, off_at + Duration::from_secs(5));
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.attempts, 2);
        pump_until(&mut s, |s| s.phase == Phase::Idle);
        assert_eq!(calls.load(Ordering::Acquire), 2);

        // Manual empty Enter retry still works in OnWake mode.
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.attempts, 3);
        pump_until(&mut s, |s| s.phase == Phase::Idle);
        assert_eq!(calls.load(Ordering::Acquire), 3);
    }

    #[test]
    fn on_wake_never_clobbers_typed_password_or_active_prompt_and_typing_cancels_wake_scan() {
        // 1. Typed text is never clobbered by a wake event.
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let mut s = screen_with(false, move || Box::new(CountingPam(Arc::clone(&c))));
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnWake;
        let t0 = Instant::now();
        s.on_wake_event(wake::WakeEvent::DisplayOff, t0);
        type_text(&mut s, "sec");
        s.on_wake_event(wake::WakeEvent::DisplayOn, t0 + Duration::from_secs(5));
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.password.as_str(), "sec");
        assert_eq!(s.attempts, 0);

        // 2. An active PAM prompt is never interrupted by a wake event.
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let password_attempts = Arc::new(AtomicUsize::new(0));
        let p = Arc::clone(&password_attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword {
                release_scan: Arc::clone(&r),
                scan_succeeds: false,
                password_attempts: Arc::clone(&p),
            })
        });
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnWake;
        press(&mut s, keys::RETURN);
        pump_until(&mut s, |s| s.active_prompt.is_some());
        assert_eq!(s.attempts, 1);
        s.on_wake_event(wake::WakeEvent::DisplayOff, t0 + Duration::from_secs(10));
        s.on_wake_event(wake::WakeEvent::DisplayOn, t0 + Duration::from_secs(20));
        assert!(s.active_prompt.is_some());
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.attempts, 1);

        // 3. Sleep observer channel + wake fd triggers a scan in `update()`
        // and typing immediately cancels it while keeping every keystroke.
        let hung_release = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let hr = Arc::clone(&hung_release);
        let fin = Arc::clone(&finished);
        let made = Arc::new(AtomicUsize::new(0));
        let mut s = screen_with(false, move || -> Box<dyn Authenticator> {
            if made.fetch_add(1, Ordering::AcqRel) == 0 {
                Box::new(HungBiometricAcceptsLate { release: Arc::clone(&hr), finished: Arc::clone(&fin) })
            } else {
                Box::new(Accept)
            }
        });
        s.look.cfg.biometric_trigger = LockBiometricTrigger::OnWake;
        let (tx, rx) = std::sync::mpsc::channel();
        let wake_fd = wake::WakeFd::new().expect("eventfd");
        s.attach_sleep_observer(rx, Some(Arc::clone(&wake_fd)));
        tx.send(SleepEvent::Suspending).unwrap();
        tx.send(SleepEvent::Resumed).unwrap();
        wake_fd.wake();
        assert_eq!(s.update(Instant::now()), AppControl::Continue);
        assert_eq!(s.phase, Phase::Checking);
        pump_until(&mut s, |s| s.note == Some(Note::Info("Look at the camera".into())));

        type_text(&mut s, "open sesame");
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.password.as_str(), "open sesame");
        hung_release.store(true, Ordering::Release);
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn the_clock_wakes_the_idle_screen_at_its_next_change_only() {
        let (minute, second, slack) = (Duration::from_millis(MS_PER_MINUTE), Duration::from_millis(MS_PER_SECOND), Duration::from_millis(TICK_SLACK_MS));
        assert_eq!(until_next_tick(0, 0, true), second + slack);
        assert_eq!(until_next_tick(10, 250, true), Duration::from_millis(750) + slack);
        assert_eq!(until_next_tick(0, 0, false), minute + slack);
        assert_eq!(until_next_tick(30, 500, false), Duration::from_millis(29_500) + slack);
        assert_eq!(until_next_tick(59, 999, false), Duration::from_millis(1) + slack);
        // A leap second (second 60, or 1000+ ms) stays within a tick.
        assert!(until_next_tick(60, 1999, false) <= minute + slack);
        assert!(until_next_tick(59, 1500, true) <= second + slack);

        let mut s = screen(false);
        s.animating = false;
        s.look.cfg.widgets.items.clear();
        s.look.custom_time = true;
        let now = Instant::now();
        s.look.time_pattern = "%H:%M".into();
        let before = crate::widgets::clock::local_stamp(&chrono::Local::now(), s.ticks_seconds());
        s.stamp = Some(before);
        let idle = s.next_wakeup(now);
        let after = crate::widgets::clock::local_stamp(&chrono::Local::now(), s.ticks_seconds());
        if before == after {
            assert!(idle > Duration::ZERO && idle <= minute + slack, "{idle:?}");
        } else {
            assert_eq!(idle, Duration::ZERO);
        }
        s.look.time_pattern = "%H:%M:%S".into();
        s.stamp = Some(crate::widgets::clock::local_stamp(&chrono::Local::now(), s.ticks_seconds()));
        assert!(s.next_wakeup(now) <= second + slack, "a clock with seconds wakes every second");
        // Lock widgets look in for their data once a second.
        s.look.time_pattern = "%H:%M".into();
        s.stamp = Some(crate::widgets::clock::local_stamp(&chrono::Local::now(), s.ticks_seconds()));
        s.look.cfg.widgets.items = vec![mandara_config::desktop_widgets::DesktopWidget { enabled: true, ..Default::default() }];
        assert!(s.next_wakeup(now) <= WIDGET_POLL);
    }

    #[test]
    fn next_wakeup_returns_zero_when_clock_rolled_over_since_last_update() {
        let mut s = screen(false);
        s.reveal.snap_to(1.0);
        s.look.cfg.widgets.items.clear();
        s.look.custom_time = true;
        s.look.time_pattern = "%H:%M".into();
        let now = Instant::now();
        let _ = s.update(now);
        s.animating = false;

        let current = s.stamp.expect("update populated clock stamp");
        s.stamp = Some(current - 1);
        assert_eq!(
            s.next_wakeup(now),
            Duration::ZERO,
            "minute rollover between update and sleep must wake immediately"
        );

        s.look.time_pattern = "%H:%M:%S".into();
        let _ = s.update(now);
        s.animating = false;
        let current_sec = s.stamp.expect("update populated second stamp");
        s.stamp = Some(current_sec - 1);
        assert_eq!(s.next_wakeup(now), Duration::ZERO);
    }

    /// In the grace period any input unlocks; once the shell has ended it
    /// (before sleep, an explicit lock), the password is needed.
    #[test]
    fn an_ended_grace_period_needs_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = screen(false);
        s.grace = Some(grace::tests::started(dir.path()));
        s.pointer_activity();
        assert_eq!(s.phase, Phase::Unlocking);

        let mut s = screen(false);
        s.grace = Some(grace::tests::started(dir.path()));
        std::fs::remove_file(dir.path().join("lock-grace")).unwrap();
        s.pointer_activity();
        assert_eq!(s.phase, Phase::Idle);
        type_text(&mut s, "a");
        assert_eq!((s.phase, s.typed.len()), (Phase::Idle, 1), "the key starts a password");
    }

    /// The input that uses the grace may be the key that suspends: the lock
    /// asked for before the unlock completes wins.
    #[test]
    fn a_request_during_the_unlock_keeps_the_session_locked() {
        let frame = Duration::from_millis(8);
        for asked in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut s = screen(false);
            s.grace = Some(grace::tests::started(dir.path()));
            let mut now = Instant::now();
            s.update(now);
            s.pointer_activity();
            assert_eq!((s.phase, s.update(now + frame)), (Phase::Unlocking, AppControl::Continue));
            if asked {
                std::fs::remove_file(dir.path().join("lock-grace")).unwrap();
            }
            let mut control = AppControl::Continue;
            while control == AppControl::Continue && s.phase == Phase::Unlocking {
                now += frame;
                control = s.update(now);
            }
            assert_eq!(control == AppControl::Unlock, !asked);
            if asked {
                assert!(s.needs_redraw());
                s.pointer_activity();
                assert_eq!(s.phase, Phase::Idle, "the grace is gone for good");
                type_text(&mut s, "a");
                assert_eq!(s.typed.len(), 1);
            }
        }
    }

    #[test]
    fn the_session_locker_shows_black_until_the_lock_is_confirmed() {
        let mut locker = SessionLocker::new(true, false);
        let now = Instant::now();
        assert_eq!(locker.next_wakeup(now), LOAD_POLL);
        assert!(!locker.needs_redraw());
        assert_eq!(locker.update(now), AppControl::Continue);
        locker.key(KeyInput { keysym: keys::RETURN, utf8: String::new(), ctrl: false, alt: false });
        let mut pm = Pixmap::new(16, 8).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        let info = SurfaceInfo { output: "TEST-1".into(), width: 16, height: 8, scale: 1.0, focused: true };
        locker.draw(&info, &mut pm.as_mut(), now);
        assert!(pm.data().as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
    }

    /// A child that ends with `code`.
    fn ends_with(code: i32) -> std::io::Result<std::process::Child> {
        std::process::Command::new("sh").args(["-c", &format!("exit {code}")]).spawn()
    }

    #[test]
    fn a_locker_that_keeps_crashing_is_replaced_by_the_bare_one_then_given_up_on() {
        let mut kinds = Vec::new();
        supervise(ends_with(RELOCK_EXIT).unwrap(), |kind| {
            kinds.push(kind);
            ends_with(RELOCK_EXIT)
        });
        let expected = [vec![LockerKind::Full; MAX_RESTARTS], vec![LockerKind::Minimal; MAX_RESTARTS]].concat();
        assert_eq!(kinds, expected);
    }

    #[test]
    fn a_locker_that_recovers_is_not_restarted_again() {
        let mut starts = 0;
        supervise(ends_with(RELOCK_EXIT).unwrap(), |_| {
            starts += 1;
            ends_with(0)
        });
        assert_eq!(starts, 1);
    }

    #[test]
    fn a_locker_that_unlocked_or_was_refused_is_not_restarted() {
        for code in [0, 1] {
            let refused = supervise(ends_with(code).unwrap(), |_| -> std::io::Result<std::process::Child> { unreachable!("restarted after exit code {code}") });
            assert_eq!(refused, code == 1, "exit code {code}");
        }
    }

    #[test]
    fn supervision_ends_when_no_locker_can_be_started() {
        let mut tries = 0;
        supervise(ends_with(RELOCK_EXIT).unwrap(), |_| {
            tries += 1;
            Err(std::io::Error::other("no such program"))
        });
        assert_eq!(tries, 1);
    }

    #[test]
    fn crash_detection() {
        use std::os::unix::process::ExitStatusExt as _;
        assert!(crashed(std::process::ExitStatus::from_raw(9))); // SIGKILL
        assert!(crashed(std::process::ExitStatus::from_raw(101 << 8))); // panic
        assert!(!crashed(std::process::ExitStatus::from_raw(0)));
        assert!(!crashed(std::process::ExitStatus::from_raw(1 << 8))); // refused
        assert!(crashed(std::process::ExitStatus::from_raw(RELOCK_EXIT << 8)));
    }

    #[test]
    fn draws_a_frame_without_panicking() {
        let mut s = screen(false);
        let mut pm = Pixmap::new(320, 240).unwrap();
        let info = SurfaceInfo { output: "TEST-1".into(), width: 320, height: 240, scale: 1.0, focused: true };
        s.keyboard(&KeyboardState { caps_lock: true, layout: "English (US)".into() });
        type_text(&mut s, "ab");
        s.draw(&info, &mut pm.as_mut(), Instant::now());
        // The backdrop is opaque on a real lock.
        assert!(pm.data().as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn public_widgets_preserve_blank_outputs_and_password_checks() {
        let mut s = screen(false);
        s.look.cfg.widgets.items.push(Default::default());
        s.look.cfg.blank_other_outputs = true;
        let mut pm = Pixmap::new(320, 240).unwrap();
        let info = SurfaceInfo { output: "TEST-2".into(), width: 320, height: 240, scale: 1.0, focused: false };
        s.draw(&info, &mut pm.as_mut(), Instant::now());
        assert!(pm.data().as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
        assert!(!s.widgets.pending());
        type_text(&mut s, "wrong fixture password");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);
    }

    /// A settled frame (pops finished) at `scale`.
    fn frame(s: &mut LockScreen, scale: f32, at: Instant) -> Pixmap {
        let (w, h) = (640u32, 400u32);
        let mut pm = Pixmap::new((w as f32 * scale) as u32, (h as f32 * scale) as u32).unwrap();
        let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale, focused: true };
        s.draw(&info, &mut pm.as_mut(), at);
        pm
    }

    /// Bounding box `(x0, y0, x1, y1)` of the pixels that differ.
    fn diff_box(a: &Pixmap, b: &Pixmap) -> Option<(u32, u32, u32, u32)> {
        let w = a.width();
        let mut found: Option<(u32, u32, u32, u32)> = None;
        for (i, (pa, pb)) in a.pixels().iter().zip(b.pixels()).enumerate() {
            if pa != pb {
                let (x, y) = (i as u32 % w, i as u32 / w);
                found = Some(found.map_or((x, y, x, y), |(x0, y0, x1, y1)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y))));
            }
        }
        found
    }

    #[test]
    fn typing_and_deleting_never_move_the_other_symbols() {
        for mode in [mandara_config::desktop::PasswordSymbols::Shapes, mandara_config::desktop::PasswordSymbols::ShapesToDots] {
            for rtl in [false, true] {
                for scale in [1.0, 1.5, 1.75] {
                    let mut s = screen(false);
                    s.look.cfg.password_symbols = mode;
                    s.reveal.snap_to(1.0);
                    s.rtl = rtl;
                    still_face(&mut s);
                    type_text(&mut s, "abc");
                    let three = frame(&mut s, scale, settled());
                    type_text(&mut s, "d");
                    let four = frame(&mut s, scale, settled());
                    // Only the new symbol's box changed: no re-centring.
                    let (x0, y0, x1, y1) = diff_box(&three, &four).expect("the fourth symbol is drawn");
                    let row = Row::new(1000.0, PASSWORD_TEXT_PX * scale, 1.0);
                    assert!(x1 - x0 < row.advance as u32, "{} px changed at scale {scale}, rtl {rtl}, mode {mode:?}", x1 - x0 + 1);
                    assert!(y1 - y0 <= row.size as u32 + 1);
                    // Deleting it (once its fade is over) restores the first frame exactly.
                    press(&mut s, keys::BACKSPACE);
                    let back = frame(&mut s, scale, settled());
                    assert_eq!(diff_box(&three, &back), None, "scale {scale}, rtl {rtl}, mode {mode:?}");
                }
            }
        }
    }

    #[test]
    fn shapes_to_dots_morphs_from_shape_into_dot_and_idles_when_done() {
        let mut s = screen(false);
        s.look.cfg.password_symbols = mandara_config::desktop::PasswordSymbols::ShapesToDots;
        s.reveal.snap_to(1.0);
        still_face(&mut s);
        type_text(&mut s, "ab");
        let born = *s.typed.last().unwrap();
        let hold = s.look.password_shape_hold();

        // During hold + morph, the animation loop remains active and mid-hold
        // renders a distinct random shape rather than the settled dot.
        let _ = s.update(born + hold / 2);
        assert!(s.animating, "still holding shape before morph");
        let mid_hold = frame(&mut s, 1.0, born + hold / 2);

        let _ = s.update(born + hold + symbols::MORPH / 2);
        assert!(s.animating, "still morphing into dot");
        let mid_morph = frame(&mut s, 1.0, born + hold + symbols::MORPH / 2);

        let done_at = born + hold + symbols::MORPH + Duration::from_millis(50);
        let _ = s.update(done_at);
        assert!(!s.animating, "animation stops once every shape settles into a dot");
        let settled_dots = frame(&mut s, 1.0, done_at);

        assert!(diff_box(&mid_hold, &settled_dots).is_some());
        assert!(diff_box(&mid_morph, &settled_dots).is_some());
    }

    #[test]
    fn lock_customizations_apply_across_clock_field_avatar_and_vignette() {
        use mandara_config::desktop::{LockAvatarShape, LockClockColor, LockFieldStyle};
        let mut base = screen(false);
        base.reveal.snap_to(1.0);
        still_face(&mut base);
        let default_pm = frame(&mut base, 1.0, settled());

        for mutate in [
            Box::new(|s: &mut LockScreen| s.look.cfg.clock_scale = 1.35) as Box<dyn FnOnce(&mut LockScreen)>,
            Box::new(|s| s.look.cfg.clock_color = LockClockColor::Gradient),
            Box::new(|s| s.look.cfg.clock_color = LockClockColor::Accent),
            Box::new(|s| s.look.cfg.clock_color = LockClockColor::Dim),
            Box::new(|s| s.look.cfg.vignette = 0.65),
            Box::new(|s| s.look.cfg.field_style = LockFieldStyle::Solid),
            Box::new(|s| s.look.cfg.field_style = LockFieldStyle::Outlined),
            Box::new(|s| s.look.cfg.field_style = LockFieldStyle::Underline),
            Box::new(|s| s.look.cfg.field_width = 460.0),
            Box::new(|s| s.look.cfg.avatar_shape = LockAvatarShape::Squircle),
            Box::new(|s| s.look.cfg.avatar_shape = LockAvatarShape::RoundedSquare),
            Box::new(|s| s.look.cfg.avatar_shape = LockAvatarShape::Scalloped),
            Box::new(|s| s.look.cfg.greeting = "Welcome back, {user}".into()),
            Box::new(|s| s.look.cfg.prompt_text = "Passphrase".into()),
        ] {
            let mut s = screen(false);
            s.reveal.snap_to(1.0);
            still_face(&mut s);
            mutate(&mut s);
            let customized = frame(&mut s, 1.0, settled());
            assert!(customized.data().as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            assert!(diff_box(&default_pm, &customized).is_some(), "customization must visibly change rendered frame");
        }
    }

    #[test]
    fn reduced_motion_shows_symbols_at_once() {
        let mut s = screen(false);
        s.reveal.snap_to(1.0);
        s.look.reduced_motion = true;
        still_face(&mut s);
        let now = Instant::now();
        type_text(&mut s, "ab");
        let at_once = frame(&mut s, 1.0, now);
        let settled = frame(&mut s, 1.0, now + Duration::from_secs(1));
        assert_eq!(diff_box(&at_once, &settled), None);
        // A deletion leaves nothing to fade.
        press(&mut s, keys::BACKSPACE);
        assert!(!s.fades.active(now, s.animate_symbols()));
        assert_eq!(s.update(now), AppControl::Continue);
        assert!(!s.animating);
    }

    #[test]
    fn a_new_entry_gets_new_shapes_and_one_entry_keeps_them() {
        let mut s = screen(false);
        type_text(&mut s, "abc");
        let seed = s.symbol_seed;
        press(&mut s, keys::BACKSPACE);
        type_text(&mut s, "x");
        assert_eq!(s.symbol_seed, seed, "same entry, same shapes");
        press(&mut s, keys::ESCAPE);
        type_text(&mut s, "y");
        assert_ne!(s.symbol_seed, seed);
    }

    /// The Material You design draws on every screen size and scale, in
    /// both reading directions, typed into and checking, and differs from
    /// the Mandara design; its avatar turns with keystrokes.
    #[test]
    fn the_material_design_draws_everywhere() {
        let sizes = [(1280u32, 800u32, 1.0f32), (1920, 1080, 1.0), (2560, 1440, 1.5), (1366, 768, 1.25), (1440, 900, 2.0)];
        for rtl in [false, true] {
            for (w, h, scale) in sizes {
                let draw = |s: &mut LockScreen| {
                    let mut pm = Pixmap::new((w as f32 * scale) as u32, (h as f32 * scale) as u32).unwrap();
                    let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale, focused: true };
                    s.draw(&info, &mut pm.as_mut(), Instant::now() + Duration::from_secs(1));
                    pm
                };
                let mut mandara = screen(false);
                mandara.reveal.snap_to(1.0);
                mandara.rtl = rtl;
                let mut you = screen(false);
                you.reveal.snap_to(1.0);
                you.rtl = rtl;
                you.look.cfg.design = mandara_config::desktop::LockDesign::MaterialYou;
                type_text(&mut you, "abc");
                assert!(you.spin.target() > 0.0, "keystrokes turn the avatar");
                let a = draw(&mut mandara);
                let b = draw(&mut you);
                assert!(b.data().as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{w}x{h}@{scale}: opaque");
                assert!(diff_box(&a, &b).is_some(), "{w}x{h}@{scale}: the design is drawn");
                press(&mut you, keys::RETURN);
                assert_eq!(you.phase, Phase::Checking);
                let _ = draw(&mut you);
            }
        }
        // The Mandara design never turns anything.
        let mut s = screen(false);
        type_text(&mut s, "abc");
        assert_eq!(s.spin.target(), 0.0);
    }

    /// Dynamic colour: the wallpaper's leading colour comes with the
    /// decoded backdrop when the Material design asks for it.
    #[test]
    fn the_wallpaper_brings_its_colour_for_the_material_design() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w.png");
        image::RgbaImage::from_pixel(640, 360, image::Rgba([200, 40, 60, 255])).save(&path).unwrap();
        let (_, seed) = load_wallpaper(path.clone(), 2.0, true).recv_timeout(Duration::from_secs(20)).unwrap();
        let (seed, luma) = seed.expect("a leading colour");
        assert!(seed.hue() < 40.0 || seed.hue() > 330.0, "red: hue {}", seed.hue());
        assert!((0.0..0.5).contains(&luma), "a deep red is dark: {luma}");
        let (_, none) = load_wallpaper(path, 2.0, false).recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(none, None);
    }

    #[test]
    fn all_login_designs_keep_the_lock_opaque_and_secondary_outputs_blank() {
        use mandara_config::desktop::LockDesign;
        let mut hashes = std::collections::HashSet::new();
        for design in LockDesign::ALL {
            for rtl in [false, true] {
                let mut s = screen(false);
                s.rtl = rtl;
                s.reveal.snap_to(1.0);
                let mut look = look::LockLook::default();
                look.cfg.design = design;
                look.cfg.show_battery = false;
                look.reduced_motion = true;
                s.set_look(look, None);
                type_text(&mut s, "secret");
                s.keyboard(&KeyboardState { caps_lock: true, layout: "English (US)".into() });
                let mut pm = Pixmap::new(960, 600).unwrap();
                let mut info = SurfaceInfo { output: "TEST-1".into(), width: 960, height: 600, scale: 1.0, focused: true };
                s.draw(&info, &mut pm.as_mut(), Instant::now());
                assert!(pm.pixels().iter().all(|pixel| pixel.alpha() == 255), "{design:?}");
                if !rtl {
                    use std::hash::{Hash, Hasher};
                    let mut hash = std::hash::DefaultHasher::new();
                    pm.data().hash(&mut hash);
                    assert!(hashes.insert(hash.finish()), "distinct composition for {design:?}");
                }
                info.focused = false;
                s.look.cfg.blank_other_outputs = true;
                s.draw(&info, &mut pm.as_mut(), Instant::now());
                assert!(pm.pixels().iter().all(|pixel| [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()] == [0, 0, 0, 255]));
                press(&mut s, keys::RETURN);
                assert_eq!(settle(&mut s), AppControl::Continue);
                assert!(matches!(s.note, Some(Note::Error(_))));
            }
        }
    }

    #[test]
    fn a_long_track_title_stays_on_the_screen() {
        let (w, h) = (640u32, 400u32);
        let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale: 1.0, focused: false };
        // What the lock screen shows beside `media`, and the columns it changes.
        let columns = |design, rtl, media: &str| {
            let shown = |media: Option<String>| {
                let mut s = screen(false);
                still_face(&mut s);
                s.reveal.snap_to(1.0);
                s.rtl = rtl;
                s.look.cfg.design = design;
                s.look.cfg.background = mandara_config::desktop::LockBackground::Color;
                s.look.snapshot = look::Snapshot { media, notifications: 3, weather: Some("24°C".into()) };
                let mut pm = Pixmap::new(w, h).unwrap();
                s.draw(&info, &mut pm.as_mut(), Instant::now() + Duration::from_secs(1));
                pm
            };
            let (with, without) = (shown(Some(media.into())), shown(None));
            let changed: Vec<u32> = (0..w).filter(|x| (0..h).any(|y| with.pixel(*x, y) != without.pixel(*x, y))).collect();
            (changed[0], changed[changed.len() - 1])
        };
        let long = "A symphony whose title nobody ever finished reading aloud ".repeat(4);
        for design in mandara_config::desktop::LockDesign::ALL {
            for rtl in [false, true] {
                for media in [long.as_str(), "أغنية طويلة لا ينتهي اسمها أبدًا ".repeat(6).as_str()] {
                    let (first, last) = columns(design, rtl, media);
                    assert!(first >= 8 && last < w - 8, "{design:?} {rtl}: {first}..{last}");
                }
            }
        }
    }

    /// The scalloped avatar's morph shown in the checking snapshot.
    const MORPH_PREVIEW: f32 = material::MORPH_CHECKING;

    #[test]
    fn biometric_scan_renders_distinct_pixels_across_all_designs_ltr_rtl_and_scales() {
        use mandara_config::desktop::LockDesign;
        for design in LockDesign::ALL {
            for rtl in [false, true] {
                for dark in [true, false] {
                    let release = Arc::new(AtomicBool::new(false));
                    let r = Arc::clone(&release);
                    let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
                    s.palette = mandara_theme::engine::default_palette(dark);
                    let mut look = look::LockLook::default();
                    look.cfg.design = design;
                    look.cfg.background = mandara_config::desktop::LockBackground::Color;
                    look.cfg.show_battery = false;
                    look.cfg.biometric_animation = true;
                    s.set_look(look, None);
                    s.reveal.snap_to(1.0);
                    s.rtl = rtl;
                    still_face(&mut s);

                    let t0 = Instant::now();
                    let idle = frame(&mut s, 1.0, t0);
                    s.start_passwordless();
                    let scan_at = t0 + Duration::from_millis(240);
                    let _ = s.update(scan_at);
                    let scanning = frame(&mut s, 1.0, scan_at);
                    assert!(
                        diff_box(&idle, &scanning).is_some(),
                        "scanning must visibly differ from idle ({design:?}, rtl={rtl}, dark={dark})"
                    );
                    assert!(scanning.pixels().iter().all(|p| p.alpha() == 255));
                    release.store(true, Ordering::Release);
                }
            }
        }
        // Check multiple resolutions and HiDPI scales without panicking.
        for (w, h, scale) in [(1280u32, 800u32, 1.0f32), (1920, 1080, 1.5), (1440, 900, 2.0)] {
            for design in [LockDesign::Mandara, LockDesign::MaterialYou, LockDesign::Meridian] {
                let release = Arc::new(AtomicBool::new(false));
                let r = Arc::clone(&release);
                let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
                let mut look = look::LockLook::default();
                look.cfg.design = design;
                look.cfg.biometric_animation = true;
                s.set_look(look, None);
                s.reveal.snap_to(1.0);
                still_face(&mut s);
                s.start_passwordless();
                let at = Instant::now() + Duration::from_millis(180);
                let _ = s.update(at);
                let mut pm = Pixmap::new((w as f32 * scale) as u32, (h as f32 * scale) as u32).unwrap();
                let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale, focused: true };
                s.draw(&info, &mut pm.as_mut(), at);
                assert!(pm.pixels().iter().all(|p| p.alpha() == 255));
                release.store(true, Ordering::Release);
            }
        }
    }

    #[test]
    fn biometric_scan_animates_normally_and_stays_static_without_spinning_under_reduced_motion() {
        for design in [mandara_config::desktop::LockDesign::Mandara, mandara_config::desktop::LockDesign::MaterialYou] {
            // Normal motion: frames 200 ms apart actively differ.
            let release = Arc::new(AtomicBool::new(false));
            let r = Arc::clone(&release);
            let mut normal = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
            normal.look.cfg.design = design;
            normal.look.cfg.biometric_animation = true;
            normal.reveal.snap_to(1.0);
            still_face(&mut normal);
            normal.start_passwordless();
            let t0 = Instant::now();
            let f1_at = t0 + Duration::from_millis(120);
            let f2_at = t0 + Duration::from_millis(320);
            let _ = normal.update(f1_at);
            assert!(normal.animating, "normal motion must animate while scanning ({design:?})");
            let a = frame(&mut normal, 1.0, f1_at);
            let _ = normal.update(f2_at);
            let b = frame(&mut normal, 1.0, f2_at);
            assert!(diff_box(&a, &b).is_some(), "normal motion scan must advance between frames ({design:?})");
            release.store(true, Ordering::Release);

            // Reduced motion: completely static, zero animation loop, yet prompt PAM polling.
            let release = Arc::new(AtomicBool::new(false));
            let r = Arc::clone(&release);
            let mut reduced = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
            reduced.look.cfg.design = design;
            reduced.look.cfg.biometric_animation = true;
            reduced.look.reduced_motion = true;
            reduced.reveal.snap_to(1.0);
            still_face(&mut reduced);
            let idle = frame(&mut reduced, 1.0, t0);
            reduced.start_passwordless();
            let r1_at = t0 + Duration::from_millis(50);
            let r2_at = t0 + Duration::from_secs(1);
            let _ = reduced.update(r1_at);
            assert!(!reduced.animating, "reduced motion must not spin 120 Hz while scanning ({design:?})");
            assert!(
                reduced.next_wakeup(r1_at) <= LOAD_POLL,
                "reduced motion must still wake promptly to poll PAM ({design:?})"
            );
            let c = frame(&mut reduced, 1.0, r1_at);
            assert!(diff_box(&idle, &c).is_some(), "reduced motion still shows static floating pill ({design:?})");
            let _ = reduced.update(r2_at);
            assert!(!reduced.animating);
            let d = frame(&mut reduced, 1.0, r2_at);
            assert_eq!(diff_box(&c, &d), None, "reduced motion scanning frames must be identical ({design:?})");
            release.store(true, Ordering::Release);
        }
    }

    #[test]
    fn biometric_match_holds_briefly_then_unlocks_and_skips_hold_under_reduced_motion() {
        // Normal motion: holds during MATCH_HOLD before starting exit fade.
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let attempts = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword { release_scan: Arc::clone(&r), scan_succeeds: true, password_attempts: Arc::clone(&a) })
        });
        s.look.cfg.biometric_animation = true;
        s.reveal.snap_to(1.0);
        s.start_passwordless();
        pump_until(&mut s, |s| s.phase == Phase::Unlocking);
        assert_eq!(s.scan.state(), scan::ScanState::Matched);
        let hold_until = s.scan.hold_deadline().expect("normal biometric match arms MATCH_HOLD");
        assert_eq!(s.exit.target(), 0.0, "exit waits until MATCH_HOLD completes");
        assert_eq!(s.exit.value(), 0.0);
        assert_eq!(s.update(hold_until - Duration::from_millis(10)), AppControl::Continue);
        assert_eq!(s.exit.target(), 0.0);

        // Once MATCH_HOLD elapses, exit targets 1.0 and completes to Unlock.
        assert_eq!(s.update(hold_until), AppControl::Continue);
        assert_eq!(s.exit.target(), 1.0);
        let mut now = hold_until;
        let mut outcome = AppControl::Continue;
        for _ in 0..400 {
            now += Duration::from_millis(8);
            outcome = s.update(now);
            if outcome != AppControl::Continue {
                break;
            }
        }
        assert_eq!(outcome, AppControl::Unlock);

        // Reduced motion: skips MATCH_HOLD and targets exit immediately.
        let release = Arc::new(AtomicBool::new(true));
        let r = Arc::clone(&release);
        let attempts = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&attempts);
        let mut reduced = screen_with(false, move || {
            Box::new(BiometricThenPassword { release_scan: Arc::clone(&r), scan_succeeds: true, password_attempts: Arc::clone(&a) })
        });
        reduced.look.cfg.biometric_animation = true;
        reduced.look.reduced_motion = true;
        reduced.reveal.snap_to(1.0);
        reduced.start_passwordless();
        pump_until(&mut reduced, |s| s.phase == Phase::Unlocking);
        assert_eq!(reduced.scan.state(), scan::ScanState::Matched);
        assert_eq!(reduced.scan.hold_deadline(), None, "reduced motion skips MATCH_HOLD");
        assert_eq!(reduced.exit.target(), 1.0);
        assert_eq!(settle(&mut reduced), AppControl::Unlock);
    }

    #[test]
    fn biometric_miss_handover_uses_gentle_shake_clears_attempt_kind_and_respects_reduced_motion() {
        for reduced in [false, true] {
            let release = Arc::new(AtomicBool::new(true));
            let r = Arc::clone(&release);
            let attempts = Arc::new(AtomicUsize::new(0));
            let a = Arc::clone(&attempts);
            let mut s = screen_with(false, move || {
                Box::new(BiometricThenPassword { release_scan: Arc::clone(&r), scan_succeeds: false, password_attempts: Arc::clone(&a) })
            });
            s.look.cfg.biometric_animation = true;
            s.look.reduced_motion = reduced;
            s.reveal.snap_to(1.0);
            s.start_passwordless();
            // Poll once worker sends the error message and password prompt.
            let mut now = Instant::now();
            for _ in 0..500 {
                s.poll_attempt(now);
                if s.active_prompt.is_some() {
                    break;
                }
                now += Duration::from_millis(2);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(s.active_prompt.is_some());
            assert_eq!(s.attempt_kind, None, "attempt_kind must clear on prompt handover");
            assert_eq!(s.scan.state(), scan::ScanState::Missed);
            assert_eq!(s.note, Some(Note::Error("Face not recognized".into())));
            let vel = s.shake.velocity()[0];
            if reduced {
                assert_eq!(vel, 0.0, "reduced motion must skip shake impulse");
            } else {
                assert!(vel.abs() > 0.0 && vel.abs() < WRONG_PASSWORD_SHAKE.abs(), "gentle shake velocity: {vel}");
            }
            type_text(&mut s, "open sesame");
            press(&mut s, keys::RETURN);
            assert_eq!(settle(&mut s), AppControl::Unlock);
        }
    }

    struct SilentMissBiometric;
    impl Authenticator for SilentMissBiometric {
        fn authenticate(&mut self, _: &str, _conv: &mut dyn Conversation) -> AuthResult {
            AuthResult { ok: false, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn biometric_terminal_miss_uses_biometric_fallback_text_and_respects_reduced_motion() {
        for reduced in [false, true] {
            let mut s = screen_with(false, || Box::new(SilentMissBiometric));
            s.look.cfg.biometric_animation = true;
            s.look.reduced_motion = reduced;
            s.start_passwordless();
            let mut now = Instant::now();
            for _ in 0..500 {
                s.poll_attempt(now);
                if s.phase == Phase::Idle {
                    break;
                }
                now += Duration::from_millis(2);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(s.phase, Phase::Idle);
            assert_eq!(s.scan.state(), scan::ScanState::Missed);
            assert_eq!(s.note, Some(Note::Error(t("Couldn't verify. Enter your password.").into())));
            if reduced {
                assert_eq!(s.shake.velocity()[0], 0.0);
            } else {
                assert_eq!(s.shake.velocity()[0], scan::BIOMETRIC_MISS_SHAKE);
            }
        }
    }

    #[test]
    fn typing_during_scan_cancels_scan_indicator_without_shaking_and_blocks_late_unlock() {
        let release = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let f = Arc::clone(&finished);
        let made = Arc::new(AtomicUsize::new(0));
        let mut s = screen_with(false, move || -> Box<dyn Authenticator> {
            if made.fetch_add(1, Ordering::AcqRel) == 0 {
                Box::new(HungBiometricAcceptsLate { release: Arc::clone(&r), finished: Arc::clone(&f) })
            } else {
                Box::new(Accept)
            }
        });
        s.look.cfg.biometric_animation = true;
        s.start_passwordless();
        assert_eq!(s.scan.state(), scan::ScanState::Scanning);
        type_text(&mut s, "o");
        assert_eq!(s.scan.state(), scan::ScanState::Idle);
        assert_eq!(s.shake.velocity()[0], 0.0, "typing-wins cancel must never shake");
        assert_eq!(s.password.as_str(), "o");

        release.store(true, Ordering::Release);
        let start = Instant::now();
        while !finished.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(s.update(Instant::now()), AppControl::Continue);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.scan.state(), scan::ScanState::Idle);
    }

    #[test]
    fn password_only_check_keeps_scan_idle_and_freezes_spinner_under_reduced_motion() {
        let release = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
        s.look.cfg.biometric_animation = true;
        s.look.reduced_motion = true;
        s.reveal.snap_to(1.0);
        still_face(&mut s);

        type_text(&mut s, "secret");
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.scan.state(), scan::ScanState::Idle);

        let t0 = Instant::now();
        let _ = s.update(t0 + Duration::from_millis(50));
        assert!(!s.animating, "reduced motion password check must not spin 120 Hz");
        let a = frame(&mut s, 1.0, t0 + Duration::from_millis(50));
        let b = frame(&mut s, 1.0, t0 + Duration::from_millis(250));
        assert_eq!(diff_box(&a, &b), None, "reduced motion password spinner must stay still");
        release.store(true, Ordering::Release);
    }

    #[test]
    fn demo_scan_modes_work_end_to_end_and_non_demo_overrides_are_rejected() {
        // Non-demo safety guard rejects --demo-scan, --demo-biometric and --design without touching Wayland.
        assert!(validate_options(&LockOptions {
            demo: false,
            timeout: None,
            design: None,
            demo_scan: Some(DemoScanMode::Scan),
            demo_biometric: None,
        })
        .is_err());
        assert!(validate_options(&LockOptions {
            demo: false,
            timeout: None,
            design: None,
            demo_scan: None,
            demo_biometric: Some(DemoBiometric::Face),
        })
        .is_err());
        assert!(validate_options(&LockOptions {
            demo: false,
            timeout: None,
            design: Some(mandara_config::desktop::LockDesign::MaterialYou),
            demo_scan: None,
            demo_biometric: None,
        })
        .is_err());
        assert!(validate_options(&LockOptions {
            demo: true,
            timeout: Some(Duration::from_secs(10)),
            design: Some(mandara_config::desktop::LockDesign::Meridian),
            demo_scan: Some(DemoScanMode::Match),
            demo_biometric: Some(DemoBiometric::Fingerprint),
        })
        .is_ok());

        // DemoScanMode::Match unlocks without a password.
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut match_screen = screen_with(true, move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::ZERO,
                Some(DemoScanMode::Match),
                Some(&cancel_worker),
            ))
        });
        match_screen.demo_cancel = Some(cancel);
        match_screen.demo_scan = Some(DemoScanMode::Match);
        match_screen.pending_demo_scan = Some(DemoScanMode::Match);
        match_screen.locked();
        assert_eq!(match_screen.checking_label(), t("Verifying…"));
        assert_eq!(settle(&mut match_screen), AppControl::Unlock);

        // DemoScanMode::Miss hands over to password prompt, then unlocks on any password.
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut miss_screen = screen_with(true, move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::ZERO,
                Some(DemoScanMode::Miss),
                Some(&cancel_worker),
            ))
        });
        miss_screen.demo_cancel = Some(cancel);
        miss_screen.demo_scan = Some(DemoScanMode::Miss);
        miss_screen.pending_demo_scan = Some(DemoScanMode::Miss);
        miss_screen.locked();
        pump_until(&mut miss_screen, |s| s.active_prompt.is_some());
        assert_eq!(miss_screen.note, Some(Note::Error(t("Couldn't verify. Enter your password.").into())));
        type_text(&mut miss_screen, "demo");
        press(&mut miss_screen, keys::RETURN);
        assert_eq!(miss_screen.checking_label(), t("Checking…"));
        assert_eq!(settle(&mut miss_screen), AppControl::Unlock);

        // Cancel immediately before the worker even schedules: no sleep needed,
        // subsequent typed password is treated as a normal password check.
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut scan_screen = screen_with(true, move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::from_secs(30),
                Some(DemoScanMode::Scan),
                Some(&cancel_worker),
            ))
        });
        scan_screen.demo_scan = Some(DemoScanMode::Scan);
        scan_screen.demo_cancel = Some(cancel);
        scan_screen.start_passwordless();
        assert_eq!(scan_screen.scan.state(), scan::ScanState::Scanning);
        type_text(&mut scan_screen, "pass");
        assert_eq!(scan_screen.phase, Phase::Idle);
        assert_eq!(scan_screen.scan.state(), scan::ScanState::Idle);
        press(&mut scan_screen, keys::RETURN);
        assert_eq!(settle(&mut scan_screen), AppControl::Unlock);
    }

    #[test]
    fn demo_scan_mode_stays_scanning_past_auth_timeout() {
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut s = screen_with(true, move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::from_secs(60),
                Some(DemoScanMode::Scan),
                Some(&cancel_worker),
            ))
        });
        s.demo_scan = Some(DemoScanMode::Scan);
        s.pending_demo_scan = Some(DemoScanMode::Scan);
        s.demo_cancel = Some(cancel);
        s.locked();
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.scan.state(), scan::ScanState::Scanning);

        let since = s.checking_since.expect("scan started");
        let past_timeout = since + AUTH_TIMEOUT + Duration::from_secs(10);
        assert_eq!(s.update(past_timeout), AppControl::Continue);
        assert_eq!(s.phase, Phase::Checking, "demo scan preview must not hit AUTH_TIMEOUT");
        assert_eq!(s.scan.state(), scan::ScanState::Scanning);
        assert!(s.note.is_none());
    }

    struct InstantPasswordOnlyPam;
    impl Authenticator for InstantPasswordOnlyPam {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            match conv.answer(Prompt::Secret("Password: ")) {
                Ok(Some(pw)) if pw.as_str() == "open sesame" => AuthResult { ok: true, error: None, messages: Vec::new() },
                Ok(_) => AuthResult { ok: false, error: Some(t("Wrong password").into()), messages: Vec::new() },
                Err(()) => AuthResult { ok: false, error: None, messages: Vec::new() },
            }
        }
    }

    struct InfoThenImmediatePromptPam;
    impl Authenticator for InfoThenImmediatePromptPam {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            let _ = conv.answer(Prompt::Info("Touch the sensor"));
            match conv.answer(Prompt::Secret("Password: ")) {
                Ok(Some(pw)) if pw.as_str() == "open sesame" => AuthResult { ok: true, error: None, messages: Vec::new() },
                Ok(_) => AuthResult { ok: false, error: Some(t("Wrong password").into()), messages: Vec::new() },
                Err(()) => AuthResult { ok: false, error: None, messages: Vec::new() },
            }
        }
    }

    #[test]
    fn instant_password_only_prompt_hands_over_quietly_while_real_biometric_miss_shakes() {
        // 1. Instant prompt (< 150 ms) with no PAM message: quiet handover, no shake, Idle scan.
        let mut quiet = screen_with(false, || Box::new(InstantPasswordOnlyPam));
        quiet.look.cfg.biometric_animation = true;
        quiet.start_passwordless();
        let started = quiet.checking_since.expect("started");
        let early = started + Duration::from_millis(10);
        for _ in 0..500 {
            quiet.poll_attempt(early);
            if quiet.active_prompt.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(quiet.active_prompt.is_some());
        assert_eq!(quiet.scan.state(), scan::ScanState::Idle);
        assert_eq!(quiet.shake.velocity()[0], 0.0, "password-only handover must not shake");
        assert_eq!(quiet.flash.value(), 0.0, "password-only handover must not flash coral");

        // 2. Prompt after >= BIOMETRIC_MISS_MIN_ELAPSED with no PAM message: real biometric miss.
        let mut delayed = screen_with(false, || Box::new(InstantPasswordOnlyPam));
        delayed.look.cfg.biometric_animation = true;
        delayed.start_passwordless();
        let started = delayed.checking_since.expect("started");
        let after_min = started + BIOMETRIC_MISS_MIN_ELAPSED;
        for _ in 0..500 {
            delayed.poll_attempt(after_min);
            if delayed.active_prompt.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(delayed.active_prompt.is_some());
        assert_eq!(delayed.scan.state(), scan::ScanState::Missed);
        assert_eq!(delayed.shake.velocity()[0], scan::BIOMETRIC_MISS_SHAKE);

        // 3. Prompt preceded by a PAM message even < 150 ms: real biometric miss.
        let mut messaged = screen_with(false, || Box::new(InfoThenImmediatePromptPam));
        messaged.look.cfg.biometric_animation = true;
        messaged.start_passwordless();
        let started = messaged.checking_since.expect("started");
        let early = started + Duration::from_millis(5);
        for _ in 0..500 {
            messaged.poll_attempt(early);
            if messaged.active_prompt.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(messaged.active_prompt.is_some());
        assert_eq!(messaged.scan.state(), scan::ScanState::Missed);
        assert_eq!(messaged.shake.velocity()[0], scan::BIOMETRIC_MISS_SHAKE);
    }

    #[test]
    fn unlocking_still_exits_after_late_update_or_scan_cancel_during_hold() {
        let make_match = || {
            let release = Arc::new(AtomicBool::new(true));
            let attempts = Arc::new(AtomicUsize::new(0));
            let mut s = screen_with(false, move || {
                Box::new(BiometricThenPassword {
                    release_scan: Arc::clone(&release),
                    scan_succeeds: true,
                    password_attempts: Arc::clone(&attempts),
                })
            });
            s.look.cfg.biometric_animation = true;
            s.reveal.snap_to(1.0);
            s.start_passwordless();
            pump_until(&mut s, |s| s.phase == Phase::Unlocking);
            s
        };

        // 1. Late update well past MATCH_HOLD still starts exit and reaches Unlock.
        let mut late = make_match();
        let hold_until = late.scan.hold_deadline().expect("hold armed");
        let mut now = hold_until + Duration::from_secs(5);
        let _ = late.update(now);
        assert_eq!(late.exit.target(), 1.0);
        let mut outcome = AppControl::Continue;
        for _ in 0..400 {
            now += Duration::from_millis(8);
            outcome = late.update(now);
            if outcome != AppControl::Continue {
                break;
            }
        }
        assert_eq!(outcome, AppControl::Unlock);

        // 2. Cancelling scan while in Phase::Unlocking during hold still transitions exit to 1.0.
        let mut cancelled = make_match();
        let hold_until = cancelled.scan.hold_deadline().expect("hold armed");
        assert_eq!(cancelled.exit.target(), 0.0);
        cancelled.scan.cancel(false);
        assert_eq!(cancelled.scan.hold_deadline(), None);
        let mut now = hold_until - Duration::from_millis(100);
        let _ = cancelled.update(now);
        assert_eq!(cancelled.exit.target(), 1.0);
        let mut outcome = AppControl::Continue;
        for _ in 0..400 {
            now += Duration::from_millis(8);
            outcome = cancelled.update(now);
            if outcome != AppControl::Continue {
                break;
            }
        }
        assert_eq!(outcome, AppControl::Unlock);
    }

    #[test]
    fn floating_pill_stays_inside_pill_and_badge_bounds_and_never_touches_avatar_or_clock() {
        use mandara_config::desktop::LockDesign;

        let check_bounds = |design: LockDesign, show_avatar: bool, dark: bool, w: u32, h: u32, scale: f32| {
            let release = Arc::new(AtomicBool::new(false));
            let r = Arc::clone(&release);
            let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
            s.palette = mandara_theme::engine::default_palette(dark);
            s.default_modality = ScanModality::Face;
            let mut look = look::LockLook::default();
            look.cfg.design = design;
            look.cfg.show_avatar = show_avatar;
            look.cfg.background = mandara_config::desktop::LockBackground::Color;
            look.cfg.show_battery = false;
            look.cfg.biometric_animation = true;
            s.set_look(look, None);
            s.reveal.snap_to(1.0);
            still_face(&mut s);

            s.start_passwordless();
            s.note = Some(Note::Info("Look at the camera".into()));
            s.morph.snap_to(material::MORPH_CHECKING);
            let t0 = s.checking_since.expect("scan started");
            let t1 = t0 + Duration::from_millis(200);
            let t2 = t0 + Duration::from_millis(450);
            let _ = s.update(t1);
            s.morph.snap_to(material::MORPH_CHECKING);
            let pw_px = (w as f32 * scale) as u32;
            let ph_px = (h as f32 * scale) as u32;
            let mut pm1 = Pixmap::new(pw_px, ph_px).unwrap();
            let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale, focused: true };
            s.draw(&info, &mut pm1.as_mut(), t1);
            let auth1 = s.output_scenes.iter().find_map(|e| e.scene.prev_auth_rect).unwrap_or(DamageRect::EMPTY);
            let pill1 = s.output_scenes.iter().find_map(|e| e.scene.prev_pill_rect).unwrap_or(DamageRect::EMPTY);
            assert!(!pill1.is_empty(), "{design:?} {w}x{h}@{scale}: floating pill rect must be non-empty while scanning");

            let _ = s.update(t2);
            s.morph.snap_to(material::MORPH_CHECKING);
            let mut pm2 = Pixmap::new(pw_px, ph_px).unwrap();
            s.draw(&info, &mut pm2.as_mut(), t2);
            let auth2 = s.output_scenes.iter().find_map(|e| e.scene.prev_auth_rect).unwrap_or(DamageRect::EMPTY);
            let pill2 = s.output_scenes.iter().find_map(|e| e.scene.prev_pill_rect).unwrap_or(DamageRect::EMPTY);
            let auth_union = auth1.union(auth2);
            let pill_union = pill1.union(pill2);

            // On Material You, once morph/spin settle, the scalloped avatar must
            // NOT be dirtied or modified by the biometric scan.
            if design == LockDesign::MaterialYou && show_avatar {
                let scene = &s.output_scenes.iter().find(|e| e.matches_surface(&info)).unwrap().scene;
                if let cache::SceneLayout::Material(ml) = scene.layout {
                    let (regions, _) = s.material_dynamic_regions(&info, (pw_px, ph_px), &ml, scene.prev_avatar_pose);
                    assert!(
                        !regions.avatar_dirty,
                        "Material You scalloped avatar must not be dirtied during settled biometric scan"
                    );
                    let av = regions.avatar;
                    for y in av.y..(av.y + av.height) {
                        for x in av.x..(av.x + av.width) {
                            let idx = (y * pw_px + x) as usize;
                            assert_eq!(
                                pm1.pixels()[idx],
                                pm2.pixels()[idx],
                                "Material You scalloped avatar pixel ({x},{y}) changed during settled biometric scan"
                            );
                        }
                    }
                }
            }

            let mut changed = 0usize;
            for y in 0..ph_px {
                for x in 0..pw_px {
                    let idx = (y * pw_px + x) as usize;
                    if pm1.pixels()[idx] != pm2.pixels()[idx] {
                        changed += 1;
                        let in_auth = !auth_union.is_empty()
                            && x >= auth_union.x
                            && x < auth_union.x + auth_union.width
                            && y >= auth_union.y
                            && y < auth_union.y + auth_union.height;
                        let in_pill = !pill_union.is_empty()
                            && x >= pill_union.x
                            && x < pill_union.x + pill_union.width
                            && y >= pill_union.y
                            && y < pill_union.y + pill_union.height;
                        assert!(
                            in_auth || in_pill,
                            "{design:?} avatar={show_avatar} dark={dark} {w}x{h}@{scale}: changed pixel ({x},{y}) outside auth {auth_union:?} & pill {pill_union:?}"
                        );
                    }
                }
            }
            assert!(changed > 0, "scan animation produced no changed pixels ({design:?} {w}x{h}@{scale})");
            release.store(true, Ordering::Release);
        };

        for design in LockDesign::ALL {
            let themes: &[bool] = if design.tokens().is_some() { &[true] } else { &[true, false] };
            for &dark in themes {
                check_bounds(design, true, dark, 1280, 800, 1.0);
                check_bounds(design, false, dark, 1280, 800, 1.0);
            }
            check_bounds(design, true, true, 800, 1280, 1.0);
            check_bounds(design, false, true, 640, 480, 1.0);
        }
        // Explicitly verify MaterialYou at 600p (minimum L::SCALE_RANGE = 0.6) at 1x and 1.25x fractional scale.
        check_bounds(LockDesign::MaterialYou, true, true, 1066, 600, 1.0);
        check_bounds(LockDesign::MaterialYou, false, false, 1066, 600, 1.0);
        check_bounds(LockDesign::MaterialYou, false, true, 1066, 600, 1.25);
    }

    #[test]
    fn unfocused_secondary_output_is_unaffected_by_active_scan_and_stays_blank_when_configured() {
        use mandara_config::desktop::LockDesign;
        for design in [LockDesign::Mandara, LockDesign::MaterialYou, LockDesign::MidnightCard] {
            let release = Arc::new(AtomicBool::new(false));
            let r = Arc::clone(&release);
            let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
            let mut look = look::LockLook::default();
            look.cfg.design = design;
            look.cfg.background = mandara_config::desktop::LockBackground::Color;
            look.cfg.show_battery = false;
            look.cfg.blank_other_outputs = false;
            look.cfg.biometric_animation = true;
            s.set_look(look, None);
            s.reveal.snap_to(1.0);
            still_face(&mut s);

            let info = SurfaceInfo { output: "HDMI-1".into(), width: 640, height: 400, scale: 1.0, focused: false };
            let t0 = Instant::now();
            let mut idle_pm = Pixmap::new(640, 400).unwrap();
            s.draw(&info, &mut idle_pm.as_mut(), t0);

            s.start_passwordless();
            let scan_at = t0 + Duration::from_millis(240);
            let _ = s.update(scan_at);
            let mut scan_pm = Pixmap::new(640, 400).unwrap();
            s.draw(&info, &mut scan_pm.as_mut(), scan_at);
            assert_eq!(
                diff_box(&idle_pm, &scan_pm),
                None,
                "unfocused secondary monitor must not change during active scan ({design:?})"
            );

            s.look.cfg.blank_other_outputs = true;
            let mut blank_pm = Pixmap::new(640, 400).unwrap();
            s.draw(&info, &mut blank_pm.as_mut(), scan_at);
            assert!(
                blank_pm.data().as_chunks::<4>().0.iter().all(|px| *px == [0, 0, 0, 255]),
                "blank_other_outputs must stay solid black during active scan ({design:?})"
            );
            release.store(true, Ordering::Release);
        }
    }

    #[test]
    fn cached_draw_region_is_byte_exact_across_all_designs_states_and_double_buffering() {
        use mandara_config::desktop::{LockDesign, LockFieldStyle};

        let swap_rb_rect = |data: &mut [u8], w: u32, h: u32, rect: DamageRect| {
            let r = rect.clamp(w, h);
            if r.is_empty() {
                return;
            }
            let stride = w as usize * 4;
            for y in r.y..(r.y + r.height) {
                let start = y as usize * stride + r.x as usize * 4;
                let end = start + r.width as usize * 4;
                data[start..end].as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.swap(0, 2));
            }
        };

        let (lw, lh, scale) = (640u32, 400u32, 1.5f32);
        let (pw, ph) = ((lw as f32 * scale).round() as u32, (lh as f32 * scale).round() as u32);
        let full = DamageRect::full(pw, ph);

        for design in LockDesign::ALL {
            for focused in [true, false] {
                let release = Arc::new(AtomicBool::new(false));
                let r = Arc::clone(&release);
                let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
                let mut look = look::LockLook::default();
                look.cfg.design = design;
                look.cfg.background = mandara_config::desktop::LockBackground::Color;
                look.cfg.show_battery = false;
                look.cfg.blank_other_outputs = false;
                look.cfg.biometric_animation = true;
                s.set_look(look, None);
                s.reveal.snap_to(1.0);
                s.exit.snap_to(0.0);
                still_face(&mut s);

                let info = SurfaceInfo { output: "DP-1".into(), width: lw, height: lh, scale, focused };
                // Simulate two double-buffered BGRA (`abgr = false`) wl_shm buffers.
                let mut bufs = [Pixmap::new(pw, ph).unwrap(), Pixmap::new(pw, ph).unwrap()];
                let mut repairs = [Some(full), Some(full)];
                let mut slot = 0usize;

                let mut assert_step = |label: &str, s: &mut LockScreen, now: Instant, expect_partial_when_warm: bool| {
                    let repair = repairs[slot];
                    let damage = s.draw_region(&info, &mut bufs[slot].as_mut(), now, repair);
                    let paint_rect = match repair {
                        Some(r) => damage.union(r),
                        None => damage,
                    }
                    .clamp(pw, ph);
                    swap_rb_rect(bufs[slot].data_mut(), pw, ph, paint_rect);
                    repairs[slot] = None;
                    let other = 1 - slot;
                    if !damage.is_empty() {
                        repairs[other] = Some(match repairs[other] {
                            Some(existing) => existing.union(damage).clamp(pw, ph),
                            None => damage,
                        });
                    }

                    let mut reference = Pixmap::new(pw, ph).unwrap();
                    s.draw_uncached(&info, &mut reference.as_mut(), now);
                    swap_rb_rect(reference.data_mut(), pw, ph, full);

                    assert_eq!(
                        bufs[slot].data(),
                        reference.data(),
                        "{design:?} focused={focused} step={label}: cached double-buffered frame diverged from uncached render"
                    );
                    if focused && expect_partial_when_warm {
                        assert!(
                            damage.width < pw || damage.height < ph,
                            "{design:?} step={label}: expected partial damage, got {damage:?}"
                        );
                    }
                    slot = other;
                };

                let mut now = Instant::now();
                // 1. Settled idle (cold builds StaticSceneCache on slot 0, then warms slot 1).
                assert_step("idle-0", &mut s, now, false);
                now += Duration::from_millis(16);
                assert_step("idle-1", &mut s, now, true);
                now += Duration::from_millis(16);
                assert_step("idle-2", &mut s, now, true);

                // 2. Active biometric scanning across several frames (alternating buffers).
                s.start_passwordless();
                for frame_idx in 0..4 {
                    now += Duration::from_millis(80);
                    let _ = s.update(now);
                    assert_step(&format!("scan-{frame_idx}"), &mut s, now, true);
                }

                // 3. Biometric miss (gentler shake + coral pulse + error note).
                s.biometric_miss(now);
                s.note = Some(Note::Error("Couldn't verify. Enter your password.".into()));
                for frame_idx in 0..3 {
                    now += Duration::from_millis(24);
                    let _ = s.update(now);
                    assert_step(&format!("miss-{frame_idx}"), &mut s, now, true);
                }
                s.shake.snap_to(0.0);
                s.flash.snap_to(0.0);
                s.note = None;
                now += Duration::from_millis(16);
                assert_step("miss-cleared", &mut s, now, true);

                // 4. Typing dots/shapes + Caps Lock toggle on/off.
                s.abandon_attempt(None);
                type_text(&mut s, "abcde");
                s.keyboard(&KeyboardState { caps_lock: true, layout: String::new() });
                now += Duration::from_millis(24);
                let _ = s.update(now);
                assert_step("typing-caps-on", &mut s, now, true);

                press(&mut s, keys::BACKSPACE);
                s.keyboard(&KeyboardState { caps_lock: false, layout: String::new() });
                now += Duration::from_millis(32);
                let _ = s.update(now);
                assert_step("typing-caps-off", &mut s, now, true);

                // 5. Wrong-password shake & flash, then settled back to 0.
                s.reject(Note::Error("Wrong password".into()));
                now += Duration::from_millis(24);
                let _ = s.update(now);
                assert_step("shake-active", &mut s, now, true);
                s.shake.snap_to(0.0);
                s.flash.snap_to(0.0);
                now += Duration::from_millis(16);
                assert_step("shake-settled", &mut s, now, true);

                // 6. Biometric match (emerald tint + checkmark during hold).
                s.note = None;
                s.phase = Phase::Unlocking;
                s.scan.begin_scan(ScanModality::Generic, false);
                s.scan.succeed(now, false);
                now += Duration::from_millis(80);
                s.scan.step(0.08, now, false);
                assert_step("match-hold", &mut s, now, true);

                // 7. Software-brightness dimming (`soft_alpha` change + subsequent partial frame).
                s.set_soft_alpha(0.42);
                now += Duration::from_millis(16);
                assert_step("soft-alpha-on", &mut s, now, false);
                now += Duration::from_millis(40);
                s.scan.step(0.04, now, false);
                assert_step("soft-alpha-partial", &mut s, now, true);
                s.set_soft_alpha(0.0);
                now += Duration::from_millis(16);
                assert_step("soft-alpha-off", &mut s, now, false);

                // 8. Minute rollover invalidates StaticSceneCache and re-renders exact pixels.
                s.look.time_pattern = "12:01".into();
                now += Duration::from_millis(16);
                assert_step("minute-rollover", &mut s, now, false);

                release.store(true, Ordering::Release);
            }
        }

        // Also verify all four field styles + RTL on Mandara and MaterialYou.
        for design in [LockDesign::Mandara, LockDesign::MaterialYou] {
            for style in [LockFieldStyle::Glass, LockFieldStyle::Solid, LockFieldStyle::Outlined, LockFieldStyle::Underline] {
                for rtl in [false, true] {
                    let mut s = screen(false);
                    let mut look = look::LockLook::default();
                    look.cfg.design = design;
                    look.cfg.field_style = style;
                    look.cfg.background = mandara_config::desktop::LockBackground::Color;
                    look.cfg.show_battery = false;
                    s.set_look(look, None);
                    s.rtl = rtl;
                    s.reveal.snap_to(1.0);
                    s.exit.snap_to(0.0);
                    still_face(&mut s);

                    let info = SurfaceInfo { output: "eDP-1".into(), width: lw, height: lh, scale, focused: true };
                    let mut pm = Pixmap::new(pw, ph).unwrap();
                    let now = Instant::now();
                    let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(full));
                    type_text(&mut s, "pass");
                    let t1 = now + Duration::from_millis(20);
                    let _ = s.update(t1);
                    let _ = s.draw_region(&info, &mut pm.as_mut(), t1, None);
                    let mut reference = Pixmap::new(pw, ph).unwrap();
                    s.draw_uncached(&info, &mut reference.as_mut(), t1);
                    assert_eq!(pm.data(), reference.data(), "{design:?} {style:?} rtl={rtl} diverged");
                }
            }
        }
    }

    #[test]
    fn surface_needs_redraw_skips_settled_unfocused_outputs_until_static_state_changes() {
        let release = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
        let mut look = look::LockLook::default();
        look.cfg.background = mandara_config::desktop::LockBackground::Color;
        look.cfg.show_battery = false;
        look.cfg.blank_other_outputs = false;
        look.cfg.biometric_animation = true;
        s.set_look(look, None);
        s.reveal.snap_to(1.0);
        s.exit.snap_to(0.0);
        still_face(&mut s);

        let focused = SurfaceInfo { output: "eDP-1".into(), width: 640, height: 400, scale: 1.0, focused: true };
        let unfocused = SurfaceInfo { output: "DP-1".into(), width: 800, height: 450, scale: 1.0, focused: false };

        let mut now = Instant::now();
        let _ = s.update(now);
        assert!(s.surface_needs_redraw(&focused));
        assert!(s.surface_needs_redraw(&unfocused));

        // Paint both outputs once while settled.
        let mut f_pm = Pixmap::new(640, 400).unwrap();
        let mut u_pm = Pixmap::new(800, 450).unwrap();
        s.draw(&focused, &mut f_pm.as_mut(), now);
        s.draw(&unfocused, &mut u_pm.as_mut(), now);
        s.drawn();

        // Start biometric scanning: focused output animates continuously,
        // unfocused output is completely skipped.
        s.start_passwordless();
        now += Duration::from_millis(16);
        let _ = s.update(now);
        assert!(s.surface_needs_redraw(&focused), "focused monitor must repaint during scan");
        assert!(!s.surface_needs_redraw(&unfocused), "settled unfocused monitor must be skipped during scan");
        assert!(
            s.output_scenes.iter().filter(|entry| entry.scene.static_layer.is_some()).count() <= 1,
            "only the focused output may hold a cached static pixmap"
        );

        // Typing and shaking also leave the unfocused monitor untouched.
        s.abandon_attempt(None);
        type_text(&mut s, "abc");
        s.reject(Note::Error("Wrong password".into()));
        now += Duration::from_millis(16);
        let _ = s.update(now);
        assert!(s.surface_needs_redraw(&focused));
        assert!(!s.surface_needs_redraw(&unfocused));

        // Static change (minute rollover / soft_alpha / exit animation) wakes the unfocused output.
        s.stamp = Some(s.stamp.unwrap_or(0).wrapping_add(1));
        assert!(s.surface_needs_redraw(&unfocused), "clock rollover must repaint unfocused output");
        s.draw(&unfocused, &mut u_pm.as_mut(), now);
        assert!(!s.surface_needs_redraw(&unfocused));

        s.set_soft_alpha(0.3);
        assert!(s.surface_needs_redraw(&unfocused), "soft_alpha change must repaint unfocused output");
        s.draw(&unfocused, &mut u_pm.as_mut(), now);
        assert!(!s.surface_needs_redraw(&unfocused));

        s.exit.set_target(1.0);
        now += Duration::from_millis(16);
        let _ = s.update(now);
        assert!(s.surface_needs_redraw(&unfocused), "exit animation must repaint unfocused output");

        release.store(true, Ordering::Release);
    }

    /// Renders typing / error / Caps Lock states to PNGs for a visual check:
    /// `MANDARA_LOCK_SNAPSHOTS=/tmp/x cargo test -p mandara-ui lock_snapshots -- --ignored`.
    #[test]
    #[ignore]
    fn lock_snapshots() {
        let Some(dir) = std::env::var_os("MANDARA_LOCK_SNAPSHOTS").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let save_at = |s: &mut LockScreen, name: &str, at: Instant| {
            let (w, h) = (1280u32, 800u32);
            let mut pm = Pixmap::new(w * 3 / 2, h * 3 / 2).unwrap();
            let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale: 1.5, focused: true };
            s.draw(&info, &mut pm.as_mut(), at);
            let rgba: Vec<u8> = pm.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
            image::RgbaImage::from_raw(pm.width(), pm.height(), rgba).unwrap().save(dir.join(format!("{name}.png"))).unwrap();
        };
        let save = |s: &mut LockScreen, name: &str| save_at(s, name, Instant::now() + Duration::from_secs(1));
        for design in mandara_config::desktop::LockDesign::ALL {
            for rtl in [false, true] {
                let mut s = screen(false);
                let mut look = look::LockLook::default();
                look.cfg.design = design;
                look.cfg.background = mandara_config::desktop::LockBackground::Color;
                look.cfg.show_battery = false;
                s.set_look(look, None);
                s.reveal.snap_to(1.0);
                s.rtl = rtl;
                type_text(&mut s, "secret");
                save(&mut s, &format!("{}{}", design.id(), if rtl { "-rtl" } else { "" }));
            }
        }
        for (rtl, dots, tag) in [(false, false, ""), (true, false, "-rtl"), (false, true, "-dots")] {
            let mut s = screen(false);
            s.reveal.snap_to(1.0);
            s.rtl = rtl;
            if dots {
                s.look.cfg.password_symbols = mandara_config::desktop::PasswordSymbols::Dots;
            }
            for (i, c) in "correcthorsebattery".chars().enumerate() {
                type_text(&mut s, &c.to_string());
                if matches!(i + 1, 1 | 4 | 8 | 16 | 19) {
                    save(&mut s, &format!("chars-{:02}{tag}", i + 1));
                }
                if i + 1 == 5 && tag.is_empty() {
                    // Mid-pop of the fifth symbol.
                    let born = *s.typed.last().unwrap();
                    save_at(&mut s, "chars-05-pop", born + Duration::from_millis(45));
                }
            }
            if tag.is_empty() {
                press(&mut s, keys::BACKSPACE);
                let gone = Instant::now();
                save_at(&mut s, "delete-fade", gone + Duration::from_millis(60));
            }
        }
        let mut s = screen(false);
        s.reveal.snap_to(1.0);
        type_text(&mut s, "secret");
        s.keyboard(&KeyboardState { caps_lock: true, layout: "English (US)".into() });
        save(&mut s, "typing");
        press(&mut s, keys::RETURN);
        settle(&mut s);
        s.flash.snap_to(1.0);
        s.shake.snap_to(-14.0);
        save(&mut s, "error");
        // The Material You design: empty, typing (both directions), a
        // wrong password and checking.
        for (rtl, tag) in [(false, ""), (true, "-rtl")] {
            let mut s = screen(false);
            s.reveal.snap_to(1.0);
            s.rtl = rtl;
            s.look.cfg.design = mandara_config::desktop::LockDesign::MaterialYou;
            s.look.snapshot = look::Snapshot { media: Some("Corniche Radio — Mandara".into()), notifications: 2, weather: Some("24°C".into()) };
            save(&mut s, &format!("you-empty{tag}"));
            type_text(&mut s, "secret");
            s.keyboard(&KeyboardState { caps_lock: false, layout: "English (US)".into() });
            save(&mut s, &format!("you-typing{tag}"));
            if tag.is_empty() {
                press(&mut s, keys::RETURN);
                let at = Instant::now() + Duration::from_millis(300);
                s.morph.snap_to(MORPH_PREVIEW);
                save_at(&mut s, "you-checking", at);
                settle(&mut s);
                s.flash.snap_to(1.0);
                s.morph.snap_to(0.0);
                save(&mut s, "you-error");
            }
        }
        // What is playing, in both directions, by day and by night.
        for lang in [mandara_i18n::Lang::En, mandara_i18n::Lang::Ar] {
            mandara_i18n::with_language(Some(lang), || {
                for dark in [true, false] {
                    for design in mandara_config::desktop::LockDesign::ALL {
                        for (media, tag) in [("Corniche Radio — Mandara", "short"), ("نسم علينا الهوى — فيروز", "arabic"), (LONG_TRACK, "long")] {
                            let mut s = screen(false);
                            s.palette = mandara_theme::engine::default_palette(dark);
                            let mut look = look::LockLook::default();
                            look.cfg.design = design;
                            look.cfg.background = mandara_config::desktop::LockBackground::Color;
                            s.set_look(look, None);
                            s.reveal.snap_to(1.0);
                            s.rtl = lang.is_rtl();
                            s.look.snapshot = look::Snapshot { media: Some(media.into()), notifications: 2, weather: Some("24°C".into()) };
                            save(&mut s, &format!("media-{}-{}-{}-{tag}", design.id(), lang.code(), if dark { "dark" } else { "light" }));
                        }
                    }
                }
            });
        }
    }

    #[test]
    #[ignore = "writes PNGs when MANDARA_LOCK_SNAPSHOTS=<dir> is set"]
    fn biometric_scan_snapshots() {
        let Some(dir) = std::env::var_os("MANDARA_LOCK_SNAPSHOTS").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let save_at = |s: &mut LockScreen, name: &str, at: Instant| {
            let (w, h) = (1280u32, 800u32);
            let mut pm = Pixmap::new(w * 3 / 2, h * 3 / 2).unwrap();
            let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale: 1.5, focused: true };
            s.draw(&info, &mut pm.as_mut(), at);
            let rgba: Vec<u8> = pm.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
            image::RgbaImage::from_raw(pm.width(), pm.height(), rgba).unwrap().save(dir.join(format!("{name}.png"))).unwrap();
        };
        let make_scan_screen = |design: mandara_config::desktop::LockDesign, dark: bool, rtl: bool, reduced_motion: bool| {
            let mut s = screen(false);
            s.palette = mandara_theme::engine::default_palette(dark);
            let mut look = look::LockLook::default();
            look.cfg.design = design;
            look.cfg.background = mandara_config::desktop::LockBackground::Color;
            look.cfg.show_battery = false;
            look.cfg.biometric_animation = true;
            look.reduced_motion = reduced_motion;
            s.set_look(look, None);
            s.reveal.snap_to(1.0);
            s.rtl = rtl;
            s
        };
        let advance_scan = |s: &mut LockScreen, from: Instant, frames: u64| -> Instant {
            let mut at = from;
            for _ in 0..frames {
                at += Duration::from_millis(16);
                s.scan.step(0.016, at, s.look.reduced_motion);
            }
            at
        };
        let now = Instant::now();
        // 1. All 6 lock designs with floating pill (Face searching).
        for design in mandara_config::desktop::LockDesign::ALL {
            let mut s = make_scan_screen(design, true, false, false);
            s.default_modality = ScanModality::Face;
            s.phase = Phase::Checking;
            s.attempt_kind = Some(AttemptKind::Passwordless);
            s.scan.begin_scan(ScanModality::Face, false);
            let at = advance_scan(&mut s, now, 22);
            s.morph.snap_to(material::MORPH_CHECKING);
            save_at(&mut s, &format!("scan-face-{}", design.id()), at);
        }
        // 1b. Light mode adaptive floating pill on Mandara and Material You.
        for design in [
            mandara_config::desktop::LockDesign::Mandara,
            mandara_config::desktop::LockDesign::MaterialYou,
        ] {
            let mut s = make_scan_screen(design, false, false, false);
            s.phase = Phase::Checking;
            s.attempt_kind = Some(AttemptKind::Passwordless);
            s.scan.begin_scan(ScanModality::Face, false);
            let at = advance_scan(&mut s, now, 22);
            s.morph.snap_to(material::MORPH_CHECKING);
            save_at(&mut s, &format!("scan-face-{}-light", design.id()), at);
        }
        // 2. Face Match Beat 1 (snappy smile flash) and Beat 2 (liquid emerald checkmark).
        for design in [
            mandara_config::desktop::LockDesign::Mandara,
            mandara_config::desktop::LockDesign::MaterialYou,
            mandara_config::desktop::LockDesign::Meridian,
        ] {
            let mut s = make_scan_screen(design, true, false, false);
            s.phase = Phase::Unlocking;
            s.scan.begin_scan(ScanModality::Face, false);
            let match_at = advance_scan(&mut s, now, 22);
            s.scan.succeed(match_at, false);
            // Beat 1: ~64 ms into 85 ms FACE_SMILE_BEAT.
            let beat1_at = advance_scan(&mut s, match_at, 4);
            s.morph.snap_to(0.8);
            save_at(&mut s, &format!("match-beat1-smile-{}", design.id()), beat1_at);

            // Beat 2: ~192 ms into 220 ms FACE_MATCH_HOLD (liquid checkmark convergence).
            let beat2_at = advance_scan(&mut s, beat1_at, 8);
            s.morph.snap_to(1.0);
            save_at(&mut s, &format!("match-beat2-check-{}", design.id()), beat2_at);
        }
        // 3. Face Miss (coral head-shake + fallback message).
        for design in [
            mandara_config::desktop::LockDesign::Mandara,
            mandara_config::desktop::LockDesign::MaterialYou,
            mandara_config::desktop::LockDesign::Meridian,
        ] {
            let mut s = make_scan_screen(design, true, false, false);
            s.scan.begin_scan(ScanModality::Face, false);
            let miss_at = advance_scan(&mut s, now, 22);
            s.scan.miss(miss_at, false);
            let at = advance_scan(&mut s, miss_at, 3);
            s.shake.snap_to(-8.0);
            s.note = Some(Note::Error(t("Couldn't verify. Enter your password.").into()));
            save_at(&mut s, &format!("miss-face-{}", design.id()), at);
        }
        // 4. Fingerprint, Security Key, and Generic modalities in the floating pill.
        for (modality, tag) in [
            (ScanModality::Fingerprint, "fingerprint"),
            (ScanModality::SecurityKey, "key"),
            (ScanModality::Generic, "generic"),
        ] {
            let mut s = make_scan_screen(mandara_config::desktop::LockDesign::Mandara, true, false, false);
            s.phase = Phase::Checking;
            s.attempt_kind = Some(AttemptKind::Passwordless);
            s.scan.begin_scan(modality, false);
            let at = advance_scan(&mut s, now, 22);
            save_at(&mut s, &format!("scan-{tag}-mandara"), at);
        }
        // 5. Reduce motion (calm still pill).
        for design in [
            mandara_config::desktop::LockDesign::Mandara,
            mandara_config::desktop::LockDesign::MaterialYou,
        ] {
            let mut s = make_scan_screen(design, true, false, true);
            s.phase = Phase::Checking;
            s.attempt_kind = Some(AttemptKind::Passwordless);
            s.scan.begin_scan(ScanModality::Face, true);
            s.morph.snap_to(material::MORPH_CHECKING);
            save_at(&mut s, &format!("reduced-face-{}", design.id()), now + Duration::from_millis(350));
        }
        // 6. Arabic RTL (Material You & Mandara mirrored + Arabic "Verifying…").
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            for design in [
                mandara_config::desktop::LockDesign::MaterialYou,
                mandara_config::desktop::LockDesign::Mandara,
            ] {
                let mut s = make_scan_screen(design, true, true, false);
                s.phase = Phase::Checking;
                s.attempt_kind = Some(AttemptKind::Passwordless);
                s.scan.begin_scan(ScanModality::Face, false);
                let at = advance_scan(&mut s, now, 22);
                s.morph.snap_to(material::MORPH_CHECKING);
                save_at(&mut s, &format!("rtl-ar-face-{}", design.id()), at);
            }
        });
    }

    #[test]
    #[ignore = "writes 60 FPS preview video frames when MANDARA_LOCK_VIDEO_DIR=<dir> is set"]
    fn biometric_pill_video_frames() {
        use mandara_config::desktop::LockDesign;

        let Some(dir) = std::env::var_os("MANDARA_LOCK_VIDEO_DIR").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();

        let (w, h) = (1280u32, 720u32);
        let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale: 1.0, focused: true };
        let full = DamageRect::full(w, h);
        let dt_step = Duration::from_nanos(16_666_667);
        let mut frame_no = 0usize;

        let make_clip_screen = |design: LockDesign, dark: bool| {
            let mut s = screen(false);
            s.palette = mandara_theme::engine::default_palette(dark);
            let mut look = look::LockLook::default();
            look.cfg.design = design;
            look.cfg.background = mandara_config::desktop::LockBackground::Color;
            look.cfg.show_battery = false;
            look.cfg.biometric_animation = true;
            s.set_look(look, None);
            s.reveal.snap_to(1.0);
            s.exit.snap_to(0.0);
            still_face(&mut s);
            s
        };

        let mut emit_frame = |s: &mut LockScreen, pm: &mut Pixmap, at: Instant, repair: Option<DamageRect>| {
            let _ = s.draw_region(&info, &mut pm.as_mut(), at, repair);
            frame_no += 1;
            let rgba: Vec<u8> = pm
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.red(), c.green(), c.blue(), c.alpha()]
                })
                .collect();
            image::RgbaImage::from_raw(w, h, rgba)
                .unwrap()
                .save(dir.join(format!("frame_{frame_no:04}.png")))
                .unwrap();
        };

        // Clip 1 (0.0..2.8s, 168 frames): Midnight Card (dark), Face search -> smile + liquid checkmark -> unlock glide.
        {
            let mut s = make_clip_screen(LockDesign::MidnightCard, true);
            let mut pm = Pixmap::new(w, h).unwrap();
            let mut now = Instant::now();
            let _ = s.update(now);
            emit_frame(&mut s, &mut pm, now, Some(full));
            for i in 1..168 {
                now += dt_step;
                if i == 12 {
                    s.phase = Phase::Checking;
                    s.attempt_kind = Some(AttemptKind::Passwordless);
                    s.scan.begin_scan(ScanModality::Face, false);
                } else if i == 96 {
                    s.phase = Phase::Unlocking;
                    s.attempt_kind = None;
                    s.scan.succeed(now, false);
                }
                let _ = s.update(now);
                emit_frame(&mut s, &mut pm, now, None);
            }
        }

        // Clip 2 (2.8..5.6s, 168 frames): Meridian (light mandara-corniche), adaptive frosted glass -> Face search -> coral miss -> collapse.
        {
            let mut s = make_clip_screen(LockDesign::Meridian, false);
            let mut pm = Pixmap::new(w, h).unwrap();
            let mut now = Instant::now();
            let _ = s.update(now);
            emit_frame(&mut s, &mut pm, now, Some(full));
            for i in 1..168 {
                now += dt_step;
                if i == 12 {
                    s.phase = Phase::Checking;
                    s.attempt_kind = Some(AttemptKind::Passwordless);
                    s.scan.begin_scan(ScanModality::Face, false);
                } else if i == 84 {
                    s.phase = Phase::Idle;
                    s.attempt_kind = None;
                    s.biometric_miss(now);
                    s.note = Some(Note::Error(t("Couldn't verify. Enter your password.").into()));
                } else if i == 144 {
                    s.note = None;
                }
                let _ = s.update(now);
                emit_frame(&mut s, &mut pm, now, None);
            }
        }

        // Clip 3 (5.6..8.2s, 156 frames): Mandara Dark, floating island above clock/date -> Face search -> checkmark -> unlock.
        {
            let mut s = make_clip_screen(LockDesign::Mandara, true);
            let mut pm = Pixmap::new(w, h).unwrap();
            let mut now = Instant::now();
            let _ = s.update(now);
            emit_frame(&mut s, &mut pm, now, Some(full));
            for i in 1..156 {
                now += dt_step;
                if i == 10 {
                    s.phase = Phase::Checking;
                    s.attempt_kind = Some(AttemptKind::Passwordless);
                    s.scan.begin_scan(ScanModality::Face, false);
                } else if i == 88 {
                    s.phase = Phase::Unlocking;
                    s.attempt_kind = None;
                    s.scan.succeed(now, false);
                }
                let _ = s.update(now);
                emit_frame(&mut s, &mut pm, now, None);
            }
        }

        // Clip 4 (8.2..10.6s, 144 frames): Material You Dark, floating island above date -> Fingerprint wave -> checkmark -> unlock.
        {
            let mut s = make_clip_screen(LockDesign::MaterialYou, true);
            let mut pm = Pixmap::new(w, h).unwrap();
            let mut now = Instant::now();
            let _ = s.update(now);
            emit_frame(&mut s, &mut pm, now, Some(full));
            for i in 1..144 {
                now += dt_step;
                if i == 10 {
                    s.phase = Phase::Checking;
                    s.attempt_kind = Some(AttemptKind::Passwordless);
                    s.scan.begin_scan(ScanModality::Fingerprint, false);
                } else if i == 86 {
                    s.phase = Phase::Unlocking;
                    s.attempt_kind = None;
                    s.scan.succeed(now, false);
                }
                let _ = s.update(now);
                emit_frame(&mut s, &mut pm, now, None);
            }
        }
    }

    struct MultiMessagePam {
        messages: Vec<&'static str>,
        release: Arc<AtomicBool>,
    }

    impl Authenticator for MultiMessagePam {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            for msg in &self.messages {
                let _ = conv.answer(Prompt::Info(msg));
            }
            while !self.release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(2));
            }
            AuthResult { ok: true, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn tier2_pam_message_refines_modality_and_never_downgrades() {
        let release = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let mut s = screen_with(false, move || {
            Box::new(MultiMessagePam {
                messages: vec!["Touch the sensor", "Warten auf Fingerabdruck…", "Please touch the device."],
                release: Arc::clone(&r),
            })
        });
        s.default_modality = ScanModality::Generic;
        s.look.cfg.biometric_animation = true;
        s.start_passwordless();
        assert_eq!(s.scan.modality(), ScanModality::Generic);

        // Drain the first message ("Touch the sensor") -> Fingerprint.
        let now = Instant::now();
        let start = Instant::now();
        while s.note.is_none() {
            assert!(start.elapsed() < Duration::from_secs(2));
            s.poll_attempt(now);
            std::thread::sleep(Duration::from_millis(1));
        }
        // Poll until all 3 info messages arrive; final modality must be SecurityKey.
        while s.note != Some(Note::Info("Please touch the device.".into())) {
            assert!(start.elapsed() < Duration::from_secs(2));
            s.poll_attempt(now);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(s.scan.modality(), ScanModality::SecurityKey);
        release.store(true, Ordering::Release);

        // Unrecognized message never downgrades an already-specific modality.
        let release2 = Arc::new(AtomicBool::new(false));
        let r2 = Arc::clone(&release2);
        let mut keep = screen_with(false, move || {
            Box::new(MultiMessagePam {
                messages: vec!["Interface status ok", "جاري التحقق…"],
                release: Arc::clone(&r2),
            })
        });
        keep.default_modality = ScanModality::Face;
        keep.look.cfg.biometric_animation = true;
        keep.start_passwordless();
        let start = Instant::now();
        while keep.note != Some(Note::Info("جاري التحقق…".into())) {
            assert!(start.elapsed() < Duration::from_secs(2));
            keep.poll_attempt(Instant::now());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(keep.scan.modality(), ScanModality::Face, "unrecognized PAM text must not downgrade modality");
        release2.store(true, Ordering::Release);

        // Locked modality (`--demo-biometric`) ignores runtime PAM message overrides.
        let release3 = Arc::new(AtomicBool::new(false));
        let r3 = Arc::clone(&release3);
        let mut locked = screen_with(true, move || {
            Box::new(MultiMessagePam {
                messages: vec!["Touch the sensor"],
                release: Arc::clone(&r3),
            })
        });
        locked.default_modality = ScanModality::Face;
        locked.modality_locked = true;
        locked.look.cfg.biometric_animation = true;
        locked.start_passwordless();
        let start = Instant::now();
        while locked.note != Some(Note::Info("Touch the sensor".into())) {
            assert!(start.elapsed() < Duration::from_secs(2));
            locked.poll_attempt(Instant::now());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(locked.scan.modality(), ScanModality::Face, "locked demo modality must not be overwritten");
        release3.store(true, Ordering::Release);
    }

    #[test]
    fn typing_during_missed_state_cancels_immediately_without_losing_keystroke() {
        let mut s = screen(false);
        s.look.cfg.biometric_animation = true;
        s.default_modality = ScanModality::Face;
        let t0 = Instant::now();
        s.scan.begin_scan(ScanModality::Face, false);
        s.scan.step(0.15, t0 + Duration::from_millis(150), false);
        s.biometric_miss(t0 + Duration::from_millis(150));
        assert_eq!(s.scan.state(), scan::ScanState::Missed);
        assert!(s.scan.is_pill_visible());

        type_text(&mut s, "a");
        assert_eq!(s.scan.state(), scan::ScanState::Idle, "typing must immediately cancel Missed state");
        assert_eq!(s.password.as_str(), "a", "typed keystroke must be preserved");
    }

    #[test]
    fn escape_during_missed_without_prompt_dismisses_note_and_coral_halo() {
        let mut s = screen(false);
        s.look.cfg.biometric_animation = true;
        s.default_modality = ScanModality::Face;
        let t0 = Instant::now();
        s.scan.begin_scan(ScanModality::Face, false);
        s.scan.step(0.15, t0 + Duration::from_millis(150), false);
        s.note = Some(Note::Error("Face not recognized".into()));
        s.biometric_miss(t0 + Duration::from_millis(150));
        assert!(s.active_prompt.is_none());
        assert!(s.note.is_some());
        assert_eq!(s.scan.state(), scan::ScanState::Missed);

        press(&mut s, keys::ESCAPE);
        assert!(s.note.is_none(), "Escape must clear the biometric miss note");
        assert_eq!(s.scan.state(), scan::ScanState::Idle, "Escape must cancel the Missed halo/shake");

        // Under reduced motion, Escape snaps open and miss_pulse straight to zero.
        let mut rm = screen(false);
        rm.look.reduced_motion = true;
        rm.scan.begin_scan(ScanModality::Face, false);
        rm.scan.miss(t0, false);
        rm.note = Some(Note::Info("try password".into()));
        assert_eq!(rm.scan.state(), scan::ScanState::Missed);
        press(&mut rm, keys::ESCAPE);
        assert!(rm.note.is_none());
        assert_eq!(rm.scan.state(), scan::ScanState::Idle);
        assert_eq!(rm.scan.open(), 0.0);
        assert_eq!(rm.scan.miss_pulse(), 0.0);
    }

    #[test]
    fn floating_pill_clearance_across_all_designs_viewports_and_clock_scales() {
        use mandara_config::desktop::LockDesign;

        for design in LockDesign::ALL {
            for show_avatar in [true, false] {
                if design == LockDesign::Meridian && show_avatar {
                    continue;
                }
                for (w, h) in [
                    (640u32, 480u32),
                    (1024, 600),
                    (800, 1280),
                    (1080, 1920),
                    (1280, 720),
                    (1920, 1080),
                    (3440, 1440),
                ] {
                    for clock_scale in [0.7f32, 1.0, 1.5] {
                        let mut s = screen(false);
                        let mut look = look::LockLook::default();
                        look.cfg.design = design;
                        look.cfg.show_avatar = show_avatar;
                        look.cfg.show_date = true;
                        look.cfg.clock_scale = clock_scale;
                        look.cfg.background = mandara_config::desktop::LockBackground::Color;
                        look.cfg.show_battery = false;
                        look.cfg.biometric_animation = true;
                        look.snapshot = look::Snapshot {
                            weather: Some("24°C".into()),
                            media: Some("Corniche Radio".into()),
                            notifications: 3,
                        };
                        s.set_look(look, None);
                        s.reveal.snap_to(1.0);
                        still_face(&mut s);

                        s.phase = Phase::Checking;
                        s.attempt_kind = Some(AttemptKind::Passwordless);
                        s.scan.begin_scan(ScanModality::Face, true);

                        let info = SurfaceInfo { output: "TEST-1".into(), width: w, height: h, scale: 1.0, focused: true };
                        let mut pm = Pixmap::new(w, h).unwrap();
                        let now = Instant::now();
                        let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(DamageRect::full(w, h)));
                        let entry = s.output_scenes.first().expect("cached scene");
                        let pill_rect = entry.scene.prev_pill_rect.expect("floating pill rect while scanning");
                        assert!(!pill_rect.is_empty());
                        assert!(pill_rect.x + pill_rect.width <= w);
                        assert!(pill_rect.y + pill_rect.height <= h);

                        match entry.scene.layout {
                            cache::SceneLayout::Material(ml) => {
                                let pill_bottom = ml.pill.cy + scan::PILL_HEIGHT_PX * ml.pill.unit * 0.5;
                                let date_top = 64.0 * ml.unit;
                                assert!(
                                    pill_bottom <= date_top,
                                    "MaterialYou {w}x{h}: pill bottom {pill_bottom} overlaps date top {date_top}"
                                );
                            }
                            cache::SceneLayout::Lower(lower) => {
                                let half_h = scan::PILL_HEIGHT_PX * lower.pill.unit * 0.5;
                                let pill_top = lower.pill.cy - half_h;
                                let pill_bottom = lower.pill.cy + half_h;
                                match design {
                                    LockDesign::Meridian => {
                                        let wide = lower.fw >= lower.fh * design::SPLIT_ASPECT;
                                        let bottom_obstacle = if wide { lower.py } else { lower.card_top };
                                        assert!(
                                            pill_top >= lower.top_obstacle_y - 0.5,
                                            "Meridian {w}x{h}: pill top {pill_top} overlaps date/info {}",
                                            lower.top_obstacle_y
                                        );
                                        assert!(
                                            pill_bottom <= bottom_obstacle + 0.5,
                                            "Meridian {w}x{h}: pill bottom {pill_bottom} overlaps lower field {bottom_obstacle}"
                                        );
                                    }
                                    LockDesign::Mandara => {
                                        let date_top = L::DATE_TOP * lower.unit;
                                        assert!(
                                            pill_bottom <= date_top,
                                            "Mandara {w}x{h}: pill bottom {pill_bottom} overlaps date top {date_top}"
                                        );
                                    }
                                    LockDesign::MidnightCard | LockDesign::Ghostline => {
                                        let clock_top = L::CLOCK_TOP * lower.unit;
                                        assert!(
                                            pill_bottom <= clock_top,
                                            "{design:?} {w}x{h}: pill bottom {pill_bottom} overlaps clock top {clock_top}"
                                        );
                                    }
                                    LockDesign::ChromeHalo => {
                                        assert!(
                                            pill_top >= 0.0 && pill_bottom <= lower.fh,
                                            "ChromeHalo {w}x{h}: pill ({pill_top}..{pill_bottom}) outside surface"
                                        );
                                    }
                                    LockDesign::MaterialYou => unreachable!(),
                                }
                            }
                            cache::SceneLayout::Unfocused => panic!("expected focused layout"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cached_floating_pill_is_byte_exact_across_all_designs_modalities_and_rtl() {
        use mandara_config::desktop::LockDesign;

        let (lw, lh, scale) = (640u32, 420u32, 1.5f32);
        let (pw, ph) = ((lw as f32 * scale).round() as u32, (lh as f32 * scale).round() as u32);
        let full = DamageRect::full(pw, ph);

        for design in LockDesign::ALL {
            for show_avatar in [true, false] {
                if design == LockDesign::Meridian && show_avatar {
                    continue;
                }
                for rtl in [false, true] {
                    // Keep test fast while covering all 6 designs × both avatar modes × both LTR/RTL.
                    if rtl && !matches!(design, LockDesign::Mandara | LockDesign::MaterialYou | LockDesign::Meridian) {
                        continue;
                    }
                    let mut s = screen(false);
                    let mut look = look::LockLook::default();
                    look.cfg.design = design;
                    look.cfg.show_avatar = show_avatar;
                    look.cfg.background = mandara_config::desktop::LockBackground::Color;
                    look.cfg.show_battery = false;
                    look.cfg.biometric_animation = true;
                    s.set_look(look, None);
                    s.rtl = rtl;
                    s.reveal.snap_to(1.0);
                    s.exit.snap_to(0.0);
                    still_face(&mut s);

                    let info = SurfaceInfo { output: "DP-1".into(), width: lw, height: lh, scale, focused: true };
                    let mut pm = Pixmap::new(pw, ph).unwrap();
                    let mut now = Instant::now();
                    // Warm StaticSceneCache on idle.
                    let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(full));

                    let mut check_parity = |label: &str, s: &mut LockScreen, at: Instant| {
                        let _ = s.draw_region(&info, &mut pm.as_mut(), at, None);
                        let mut reference = Pixmap::new(pw, ph).unwrap();
                        s.draw_uncached(&info, &mut reference.as_mut(), at);
                        assert_eq!(
                            pm.data(),
                            reference.data(),
                            "{design:?} avatar={show_avatar} rtl={rtl} step={label}: cached frame diverged from uncached"
                        );
                    };

                    // All 4 modalities: Early staggered entry -> Scanning -> Match Beat 1 (Face smile) -> Match Beat 2 (check) -> Miss hold -> Miss retract -> Idle cleanup.
                    let modalities: &[ScanModality] = if design == LockDesign::Mandara && show_avatar && !rtl {
                        &[ScanModality::Face, ScanModality::Fingerprint, ScanModality::SecurityKey, ScanModality::Generic]
                    } else {
                        &[ScanModality::Face]
                    };
                    for &modality in modalities {
                        s.phase = Phase::Checking;
                        s.attempt_kind = Some(AttemptKind::Passwordless);
                        s.scan.begin_scan(modality, false);
                        now += Duration::from_millis(48);
                        let _ = s.update(now);
                        check_parity(&format!("{modality:?}-scan-entry"), &mut s, now);

                        now += Duration::from_millis(200);
                        let _ = s.update(now);
                        check_parity(&format!("{modality:?}-scan"), &mut s, now);

                        s.phase = Phase::Unlocking;
                        s.scan.succeed(now, false);
                        now += Duration::from_millis(70);
                        s.scan.step(0.07, now, false);
                        check_parity(&format!("{modality:?}-match-beat1"), &mut s, now);

                        now += Duration::from_millis(140);
                        s.scan.step(0.14, now, false);
                        check_parity(&format!("{modality:?}-match-beat2"), &mut s, now);

                        s.phase = Phase::Idle;
                        s.attempt_kind = None;
                        s.scan.begin_scan(modality, false);
                        now += Duration::from_millis(140);
                        s.scan.step(0.14, now, false);
                        s.biometric_miss(now);
                        now += Duration::from_millis(80);
                        let _ = s.update(now);
                        check_parity(&format!("{modality:?}-miss-hold"), &mut s, now);

                        now += Duration::from_millis(320);
                        let _ = s.update(now);
                        check_parity(&format!("{modality:?}-miss-retract"), &mut s, now);

                        s.scan.cancel(true);
                        s.shake.snap_to(0.0);
                        s.flash.snap_to(0.0);
                        s.note = None;
                        now += Duration::from_millis(20);
                        let _ = s.update(now);
                        check_parity(&format!("{modality:?}-cleanup"), &mut s, now);
                    }
                }
            }
        }

        // Additional avatar silhouettes on Mandara.
        for shape in [
            mandara_config::desktop::LockAvatarShape::Squircle,
            mandara_config::desktop::LockAvatarShape::RoundedSquare,
            mandara_config::desktop::LockAvatarShape::Scalloped,
        ] {
            let mut s = screen(false);
            let mut look = look::LockLook::default();
            look.cfg.design = LockDesign::Mandara;
            look.cfg.avatar_shape = shape;
            look.cfg.background = mandara_config::desktop::LockBackground::Color;
            look.cfg.show_battery = false;
            look.cfg.biometric_animation = true;
            s.set_look(look, None);
            s.reveal.snap_to(1.0);
            s.exit.snap_to(0.0);
            still_face(&mut s);

            let info = SurfaceInfo { output: "DP-1".into(), width: lw, height: lh, scale, focused: true };
            let mut pm = Pixmap::new(pw, ph).unwrap();
            let mut now = Instant::now();
            let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(full));

            s.phase = Phase::Checking;
            s.attempt_kind = Some(AttemptKind::Passwordless);
            s.scan.begin_scan(ScanModality::Face, false);
            now += Duration::from_millis(200);
            let _ = s.update(now);
            let _ = s.draw_region(&info, &mut pm.as_mut(), now, None);
            let mut reference = Pixmap::new(pw, ph).unwrap();
            s.draw_uncached(&info, &mut reference.as_mut(), now);
            assert_eq!(pm.data(), reference.data(), "Mandara {shape:?} scan diverged from uncached");

            s.phase = Phase::Idle;
            s.attempt_kind = None;
            s.scan.cancel(true);
            now += Duration::from_millis(20);
            let _ = s.update(now);
            let _ = s.draw_region(&info, &mut pm.as_mut(), now, None);
            let mut reference = Pixmap::new(pw, ph).unwrap();
            s.draw_uncached(&info, &mut reference.as_mut(), now);
            assert_eq!(pm.data(), reference.data(), "Mandara {shape:?} cleanup diverged from uncached");
        }

        // MaterialYou with reduced_motion = true: scan -> instant idle cleanup must clear the floating pill.
        {
            let mut s = screen(false);
            let mut look = look::LockLook::default();
            look.cfg.design = LockDesign::MaterialYou;
            look.cfg.background = mandara_config::desktop::LockBackground::Color;
            look.cfg.show_battery = false;
            look.cfg.biometric_animation = true;
            look.reduced_motion = true;
            s.set_look(look, None);
            s.reveal.snap_to(1.0);
            s.exit.snap_to(0.0);
            still_face(&mut s);

            let info = SurfaceInfo { output: "DP-1".into(), width: lw, height: lh, scale, focused: true };
            let mut pm = Pixmap::new(pw, ph).unwrap();
            let mut now = Instant::now();
            let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(full));

            s.phase = Phase::Checking;
            s.attempt_kind = Some(AttemptKind::Passwordless);
            s.scan.begin_scan(ScanModality::Face, true);
            now += Duration::from_millis(20);
            let _ = s.update(now);
            let _ = s.draw_region(&info, &mut pm.as_mut(), now, None);
            let mut reference = Pixmap::new(pw, ph).unwrap();
            s.draw_uncached(&info, &mut reference.as_mut(), now);
            assert_eq!(pm.data(), reference.data(), "MaterialYou reduced_motion scan diverged");

            s.phase = Phase::Idle;
            s.attempt_kind = None;
            s.scan.cancel(true);
            now += Duration::from_millis(20);
            let _ = s.update(now);
            let _ = s.draw_region(&info, &mut pm.as_mut(), now, None);
            let mut reference = Pixmap::new(pw, ph).unwrap();
            s.draw_uncached(&info, &mut reference.as_mut(), now);
            assert_eq!(pm.data(), reference.data(), "MaterialYou reduced_motion scan -> idle cleanup diverged");
        }

        // Small viewport (640x480), portrait (800x1280), and large clock_scale = 1.5 across designs.
        for (vw, vh, clock_scale, designs) in [
            (640u32, 480u32, 1.0f32, &[LockDesign::Mandara, LockDesign::MidnightCard, LockDesign::Meridian, LockDesign::MaterialYou][..]),
            (800u32, 1280u32, 1.0f32, &[LockDesign::Mandara, LockDesign::Ghostline, LockDesign::ChromeHalo, LockDesign::Meridian][..]),
            (640u32, 480u32, 1.5f32, &[LockDesign::Mandara, LockDesign::Meridian, LockDesign::MaterialYou][..]),
        ] {
            let vfull = DamageRect::full(vw, vh);
            for &design in designs {
                for show_avatar in [true, false] {
                    if design == LockDesign::Meridian && show_avatar {
                        continue;
                    }
                    let mut s = screen(false);
                    let mut look = look::LockLook::default();
                    look.cfg.design = design;
                    look.cfg.show_avatar = show_avatar;
                    look.cfg.clock_scale = clock_scale;
                    look.cfg.background = mandara_config::desktop::LockBackground::Color;
                    look.cfg.show_battery = false;
                    s.set_look(look, None);
                    s.reveal.snap_to(1.0);
                    s.exit.snap_to(0.0);
                    still_face(&mut s);

                    let info = SurfaceInfo { output: "DP-1".into(), width: vw, height: vh, scale: 1.0, focused: true };
                    let mut pm = Pixmap::new(vw, vh).unwrap();
                    let mut now = Instant::now();
                    let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(vfull));

                    s.phase = Phase::Checking;
                    s.attempt_kind = Some(AttemptKind::Passwordless);
                    s.scan.begin_scan(ScanModality::Face, false);
                    now += Duration::from_millis(220);
                    let _ = s.update(now);
                    let _ = s.draw_region(&info, &mut pm.as_mut(), now, None);
                    let mut reference = Pixmap::new(vw, vh).unwrap();
                    s.draw_uncached(&info, &mut reference.as_mut(), now);
                    assert_eq!(
                        pm.data(),
                        reference.data(),
                        "{design:?} avatar={show_avatar} {vw}x{vh} clock_scale={clock_scale} scan diverged"
                    );

                    s.phase = Phase::Idle;
                    s.attempt_kind = None;
                    s.scan.cancel(true);
                    now += Duration::from_millis(20);
                    let _ = s.update(now);
                    let _ = s.draw_region(&info, &mut pm.as_mut(), now, None);
                    let mut reference = Pixmap::new(vw, vh).unwrap();
                    s.draw_uncached(&info, &mut reference.as_mut(), now);
                    assert_eq!(
                        pm.data(),
                        reference.data(),
                        "{design:?} avatar={show_avatar} {vw}x{vh} clock_scale={clock_scale} cleanup diverged"
                    );
                }
            }
        }
    }

    #[test]
    fn final_settling_frame_sets_dirty_for_reveal_scan_retraction_and_shapes_to_dots() {
        // 1. Reveal spring settling from animating -> idle sets dirty for the final frame.
        {
            let mut s = screen(false);
            let mut now = Instant::now();
            let _ = s.update(now);
            assert!(s.animating, "fresh screen starts animating reveal");
            let mut settled = false;
            for _ in 0..300 {
                s.drawn();
                now += Duration::from_millis(16);
                let _ = s.update(now);
                if !s.animating {
                    assert!(s.dirty, "reveal settling frame must set dirty=true");
                    assert!(s.needs_redraw(), "final reveal frame must not be dropped");
                    settled = true;
                    break;
                }
            }
            assert!(settled, "reveal spring did not settle in time");
        }

        // 2. Scan Missed -> Idle retraction sets dirty on the final settling frame.
        {
            let mut s = screen(false);
            s.look.cfg.biometric_animation = true;
            s.reveal.snap_to(1.0);
            let mut now = Instant::now();
            let _ = s.update(now);
            s.drawn();
            assert!(!s.animating);

            s.scan.begin_scan(ScanModality::Face, false);
            now += Duration::from_millis(120);
            let _ = s.update(now);
            s.biometric_miss(now);
            now += Duration::from_millis(16);
            let _ = s.update(now);
            assert!(s.animating);

            let mut settled = false;
            for _ in 0..300 {
                s.drawn();
                now += Duration::from_millis(16);
                let _ = s.update(now);
                if !s.animating {
                    assert_eq!(s.scan.state(), scan::ScanState::Idle);
                    assert!(s.dirty, "scan Missed -> Idle final settling frame must set dirty=true");
                    assert!(s.needs_redraw());
                    settled = true;
                    break;
                }
            }
            assert!(settled, "scan retraction did not settle in time");
        }

        // 3. ShapesToDots morph completion sets dirty on the final settling frame.
        {
            let mut s = screen(false);
            s.look.cfg.password_symbols = mandara_config::desktop::PasswordSymbols::ShapesToDots;
            s.reveal.snap_to(1.0);
            let mut now = Instant::now();
            let _ = s.update(now);
            s.drawn();

            type_text(&mut s, "x");
            now = *s.typed.last().unwrap() + Duration::from_millis(10);
            let _ = s.update(now);
            assert!(s.animating, "ShapesToDots should animate while morph window is active");

            s.drawn();
            let window = symbols::morph_window(s.look.password_shape_hold());
            now = *s.typed.last().unwrap() + window + Duration::from_millis(10);
            let _ = s.update(now);
            assert!(!s.animating, "ShapesToDots should settle after morph_window");
            assert!(s.dirty, "ShapesToDots final settled dot frame must set dirty=true");
            assert!(s.needs_redraw());
        }
    }

    #[test]
    fn blank_secondary_oled_output_skips_clock_ticks_and_clears_focus_state() {
        let mut s = screen(false);
        let mut look = look::LockLook::default();
        look.cfg.background = mandara_config::desktop::LockBackground::Color;
        look.cfg.show_battery = false;
        look.cfg.blank_other_outputs = true;
        s.set_look(look, None);
        s.reveal.snap_to(1.0);
        s.exit.snap_to(0.0);
        still_face(&mut s);

        let now = Instant::now();
        let _ = s.update(now);
        let mut pm = Pixmap::new(640, 400).unwrap();

        // First paint DP-1 while focused so it builds a static layer + prev_auth_rect.
        let as_focused = SurfaceInfo { output: "DP-1".into(), width: 640, height: 400, scale: 1.0, focused: true };
        s.draw(&as_focused, &mut pm.as_mut(), now);
        s.drawn();

        // Focus moves away; DP-1 is now a blank secondary OLED output.
        let as_blank = SurfaceInfo { output: "DP-1".into(), width: 640, height: 400, scale: 1.0, focused: false };
        assert!(s.surface_needs_redraw(&as_blank));
        s.draw(&as_blank, &mut pm.as_mut(), now);
        s.drawn();
        assert!(!s.surface_needs_redraw(&as_blank));

        let entry = s.output_scenes.iter().find(|e| e.matches_surface(&as_blank)).unwrap();
        assert!(entry.scene.blank);
        assert!(!entry.scene.key.focused);
        assert_eq!(entry.scene.prev_auth_rect, None);
        assert_eq!(entry.scene.prev_avatar_rect, None);
        assert_eq!(entry.scene.prev_avatar_pose, None);
        assert_eq!(entry.scene.prev_pill_rect, None);

        // Clock rollovers MUST NOT wake a blank secondary OLED output.
        s.stamp = Some(s.stamp.unwrap_or(0).wrapping_add(1));
        assert!(!s.surface_needs_redraw(&as_blank), "blank OLED output must stay asleep across clock ticks");

        // Software-brightness change still wakes it.
        s.set_soft_alpha(0.35);
        assert!(s.surface_needs_redraw(&as_blank), "soft_alpha change must repaint blank output");
    }

    #[test]
    fn set_soft_alpha_marks_settled_screen_dirty_only_when_value_changes() {
        let mut s = screen(false);
        s.reveal.snap_to(1.0);
        s.exit.snap_to(0.0);
        let now = Instant::now();
        let _ = s.update(now);
        s.drawn();
        assert!(!s.needs_redraw());

        // Setting the same alpha leaves the settled screen idle.
        s.set_soft_alpha(0.0);
        assert!(!s.needs_redraw());

        // Changing soft_alpha wakes the settled focused output.
        s.set_soft_alpha(0.45);
        assert!(s.needs_redraw(), "set_soft_alpha must mark screen dirty");

        s.drawn();
        assert!(!s.needs_redraw());
        s.set_soft_alpha(0.45);
        assert!(!s.needs_redraw(), "redundant set_soft_alpha must not re-dirty");
    }

    #[test]
    fn resolve_initial_modality_skips_pam_io_when_minimal_and_honors_smartcard_in_auto_demo() {
        let called = AtomicBool::new(false);
        let (minimal_mod, minimal_locked) = resolve_modality_with(&None, true, || {
            called.store(true, Ordering::Release);
            Some(pam_inspect::BiometricKind::Face)
        });
        assert_eq!((minimal_mod, minimal_locked), (ScanModality::Generic, false));
        assert!(!called.load(Ordering::Acquire), "minimal=true must perform zero PAM I/O");

        let auto_demo = Some(DemoRun {
            deadline: Instant::now() + Duration::from_secs(10),
            timeout: Duration::from_secs(10),
            scan: None,
            biometric: Some(DemoBiometric::Auto),
        });
        let (sc_mod, sc_locked) = resolve_modality_with(&auto_demo, false, || Some(pam_inspect::BiometricKind::SmartCard));
        assert_eq!((sc_mod, sc_locked), (ScanModality::Generic, false), "SmartCard must resolve to Generic in --demo-biometric auto");

        let (fallback_mod, fallback_locked) = resolve_modality_with(&auto_demo, false, || None);
        assert_eq!((fallback_mod, fallback_locked), (ScanModality::Face, false), "no host biometric falls back to Face preview");

        let explicit_demo = Some(DemoRun {
            deadline: Instant::now() + Duration::from_secs(10),
            timeout: Duration::from_secs(10),
            scan: None,
            biometric: Some(DemoBiometric::Fingerprint),
        });
        let called_explicit = AtomicBool::new(false);
        let (exp_mod, exp_locked) = resolve_modality_with(&explicit_demo, false, || {
            called_explicit.store(true, Ordering::Release);
            None
        });
        assert_eq!((exp_mod, exp_locked), (ScanModality::Fingerprint, true));
        assert!(!called_explicit.load(Ordering::Acquire), "explicit --demo-biometric skips PAM inspection");
    }

    #[test]
    fn demo_biometric_explicit_allows_empty_enter_replay_in_submit() {
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut s = screen_with(true, move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::from_secs(30),
                Some(DemoScanMode::Scan),
                Some(&cancel_worker),
            ))
        });
        s.look.cfg.biometric_trigger = LockBiometricTrigger::Off;
        s.demo_cancel = Some(cancel);

        // Without demo_biometric_explicit, empty Enter respects biometric_trigger = Off.
        s.demo_biometric_explicit = false;
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.note, Some(Note::Info(t("Type your password").into())));

        // With demo_biometric_explicit, empty Enter replays a passwordless scan in demo mode.
        s.note = None;
        s.demo_biometric_explicit = true;
        press(&mut s, keys::RETURN);
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.attempt_kind, Some(AttemptKind::Passwordless));
        assert_eq!(s.scan.state(), scan::ScanState::Scanning);
    }

    #[test]
    fn biometric_animation_disabled_by_default_uses_instant_unlock_fast_path() {
        // 1. Default config keeps biometric_animation = false: start_passwordless
        //    leaves scan idle, draws zero floating pill pixels, and Done(true) exits immediately with 0 ms hold.
        let release = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let attempts = Arc::new(AtomicUsize::new(0));
        let a = Arc::clone(&attempts);
        let mut s = screen_with(false, move || {
            Box::new(BiometricThenPassword {
                release_scan: Arc::clone(&r),
                scan_succeeds: true,
                password_attempts: Arc::clone(&a),
            })
        });
        assert!(!s.look.cfg.biometric_animation);
        assert!(!s.biometric_animation_enabled());
        s.reveal.snap_to(1.0);
        still_face(&mut s);

        let info = SurfaceInfo { output: "DP-1".into(), width: 640, height: 420, scale: 1.0, focused: true };
        let t0 = Instant::now();
        let mut idle_pm = Pixmap::new(640, 420).unwrap();
        s.draw(&info, &mut idle_pm.as_mut(), t0);

        s.start_passwordless();
        assert_eq!(s.phase, Phase::Checking);
        assert_eq!(s.checking_label(), t("Verifying…"));
        assert!(!s.scan.is_active(), "default fast path must leave scan idle");
        assert!(!s.scan.is_pill_visible(), "default fast path must not show floating pill");
        assert!(!s.is_biometric_scanning(), "default fast path keeps clean badge checking spinner");

        let mut check_pm = Pixmap::new(640, 420).unwrap();
        s.draw(&info, &mut check_pm.as_mut(), t0 + Duration::from_millis(120));
        // Top band where the floating pill would appear must have zero changed pixels.
        let top_band = (640 * 75) as usize;
        assert_eq!(
            &idle_pm.pixels()[..top_band],
            &check_pm.pixels()[..top_band],
            "biometric_animation = false must draw zero floating pill pixels"
        );

        release.store(true, Ordering::Release);
        pump_until(&mut s, |s| s.phase == Phase::Unlocking);
        assert!(!s.scan.is_active(), "instant unlock must not arm biometric match animation");
        assert_eq!(s.scan.hold_deadline(), None, "instant unlock must have 0 ms hold delay");
        assert_eq!(s.exit.target(), 1.0, "exit must target 1.0 on the very same frame");
        assert_eq!(settle(&mut s), AppControl::Unlock);

        // 2. Terminal biometric miss keeps scan idle while showing the dash-free fallback note.
        let mut miss = screen_with(false, || Box::new(SilentMissBiometric));
        assert!(!miss.biometric_animation_enabled());
        miss.start_passwordless();
        let mut now = Instant::now();
        for _ in 0..500 {
            miss.poll_attempt(now);
            if miss.phase == Phase::Idle {
                break;
            }
            now += Duration::from_millis(2);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(miss.phase, Phase::Idle);
        assert!(!miss.scan.is_active(), "default miss must keep scan idle");
        assert!(!miss.scan.is_pill_visible());
        assert_eq!(miss.note, Some(Note::Error(t("Couldn't verify. Enter your password.").into())));

        // 3. Handover miss (prompt after PAM error) also keeps scan idle while showing the error.
        let release2 = Arc::new(AtomicBool::new(true));
        let r2 = Arc::clone(&release2);
        let attempts2 = Arc::new(AtomicUsize::new(0));
        let a2 = Arc::clone(&attempts2);
        let mut handover = screen_with(false, move || {
            Box::new(BiometricThenPassword {
                release_scan: Arc::clone(&r2),
                scan_succeeds: false,
                password_attempts: Arc::clone(&a2),
            })
        });
        handover.start_passwordless();
        pump_until(&mut handover, |s| s.active_prompt.is_some());
        assert!(!handover.scan.is_active());
        assert_eq!(handover.note, Some(Note::Error("Face not recognized".into())));
    }

    #[test]
    fn demo_scan_preview_enables_biometric_animation_even_when_config_is_false() {
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut s = screen_with(true, move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::from_secs(30),
                Some(DemoScanMode::Scan),
                Some(&cancel_worker),
            ))
        });
        assert!(!s.look.cfg.biometric_animation);
        assert!(!s.biometric_animation_enabled(), "demo without demo_scan follows config");

        s.demo_scan = Some(DemoScanMode::Scan);
        s.demo_cancel = Some(cancel);
        assert!(s.biometric_animation_enabled(), "--demo --demo-scan must enable animation preview");
        s.start_passwordless();
        assert_eq!(s.scan.state(), scan::ScanState::Scanning);
        assert!(s.is_biometric_scanning());
    }

    #[test]
    fn demo_biometric_flag_enables_animation_without_demo_scan() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.lock.biometric_animation = false;

        let plain_demo = DemoRun {
            deadline: Instant::now() + DEMO_TIMEOUT,
            timeout: DEMO_TIMEOUT,
            scan: None,
            biometric: None,
        };
        let plain_screen = build_screen_with_config(Some(plain_demo), true, &cfg);
        assert!(!plain_screen.look.cfg.biometric_animation);
        assert!(
            !plain_screen.biometric_animation_enabled(),
            "plain --demo without --demo-scan or --demo-biometric must keep biometric_animation false"
        );

        let bio_demo = DemoRun {
            deadline: Instant::now() + DEMO_TIMEOUT,
            timeout: DEMO_TIMEOUT,
            scan: None,
            biometric: Some(DemoBiometric::Fingerprint),
        };
        let bio_screen = build_screen_with_config(Some(bio_demo), true, &cfg);
        assert!(!bio_screen.look.cfg.biometric_animation);
        assert!(
            bio_screen.biometric_animation_enabled(),
            "--demo --demo-biometric fingerprint must enable animation even without --demo-scan"
        );
    }

    #[test]
    fn cached_draw_region_parity_holds_for_both_biometric_animation_false_and_true() {
        use mandara_config::desktop::LockDesign;

        let (lw, lh, scale) = (640u32, 420u32, 1.5f32);
        let (pw, ph) = ((lw as f32 * scale).round() as u32, (lh as f32 * scale).round() as u32);
        let full = DamageRect::full(pw, ph);

        for biometric_animation in [false, true] {
            for design in LockDesign::ALL {
                let themes: &[bool] = if design.tokens().is_some() { &[true] } else { &[true, false] };
                for &dark in themes {
                    for rtl in [false, true] {
                        let release = Arc::new(AtomicBool::new(false));
                        let r = Arc::clone(&release);
                        let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
                        s.palette = mandara_theme::engine::default_palette(dark);
                        let mut look = look::LockLook::default();
                        look.cfg.design = design;
                        look.cfg.background = mandara_config::desktop::LockBackground::Color;
                        look.cfg.show_battery = false;
                        look.cfg.biometric_animation = biometric_animation;
                        s.set_look(look, None);
                        s.rtl = rtl;
                        s.reveal.snap_to(1.0);
                        s.exit.snap_to(0.0);
                        still_face(&mut s);

                        let info = SurfaceInfo { output: "DP-1".into(), width: lw, height: lh, scale, focused: true };
                        let mut pm = Pixmap::new(pw, ph).unwrap();
                        let mut now = Instant::now();
                        let _ = s.draw_region(&info, &mut pm.as_mut(), now, Some(full));
                        let idle_bytes = pm.data().to_vec();

                        let check_parity = |label: &str, s: &mut LockScreen, pm: &mut Pixmap, at: Instant| {
                            let _ = s.draw_region(&info, &mut pm.as_mut(), at, None);
                            let mut reference = Pixmap::new(pw, ph).unwrap();
                            s.draw_uncached(&info, &mut reference.as_mut(), at);
                            assert_eq!(
                                pm.data(),
                                reference.data(),
                                "anim={biometric_animation} {design:?} dark={dark} rtl={rtl} {label}: cached diverged from uncached"
                            );
                        };

                        s.start_passwordless();
                        now += Duration::from_millis(200);
                        let _ = s.update(now);
                        check_parity("checking", &mut s, &mut pm, now);
                        assert_ne!(
                            pm.data(),
                            idle_bytes.as_slice(),
                            "anim={biometric_animation} {design:?} dark={dark} rtl={rtl}: checking must visibly differ from idle"
                        );

                        s.phase = Phase::Idle;
                        s.attempt_kind = None;
                        s.biometric_miss(now);
                        s.note = Some(Note::Error("Couldn't verify. Enter your password.".into()));
                        now += Duration::from_millis(48);
                        let _ = s.update(now);
                        check_parity("miss", &mut s, &mut pm, now);

                        s.abandon_attempt(None);
                        s.shake.snap_to(0.0);
                        s.flash.snap_to(0.0);
                        now += Duration::from_millis(24);
                        let _ = s.update(now);
                        check_parity("cleanup", &mut s, &mut pm, now);

                        release.store(true, Ordering::Release);
                    }
                }
            }
        }
    }

    #[test]
    fn reduced_motion_biometric_miss_wakes_at_miss_hold_and_marks_dirty_on_retract() {
        let mut s = screen(false);
        s.look.cfg.biometric_animation = true;
        s.look.reduced_motion = true;
        s.reveal.snap_to(1.0);
        s.exit.snap_to(0.0);
        let t0 = Instant::now();
        let _ = s.update(t0);
        s.drawn();

        s.biometric_miss(t0);
        s.flash.snap_to(0.0);
        s.drawn();
        assert!(!s.animating, "reduced-motion miss must not spin 120 Hz");
        assert!(!s.needs_redraw(), "drawn miss frame waits quietly for miss hold deadline");
        assert_eq!(s.scan.state(), scan::ScanState::Missed);
        assert!(s.scan.is_pill_visible());
        assert!(s.scan.next_deadline().is_some(), "miss hold deadline must be armed");

        let scale = mandara_core::spring::time_scale().max(0.05);
        let scaled_hold = scan::MISS_SHAKE_HOLD.div_f32(scale);
        let wakeup = s.next_wakeup(t0);
        assert!(
            wakeup <= scaled_hold,
            "reduced-motion miss must wake within scaled MISS_SHAKE_HOLD ({scaled_hold:?}), got {wakeup:?}",
        );

        let after_hold = t0 + scaled_hold;
        let _ = s.update(after_hold);
        assert_eq!(s.scan.state(), scan::ScanState::Idle);
        assert!(!s.scan.is_pill_visible(), "pill must clear cleanly when miss hold expires");
        assert!(s.needs_redraw(), "reduced-motion miss retraction must mark needs_redraw() == true");

        // Once the cleared frame is drawn, subsequent idle ticks stay quiet (no busy loop).
        s.drawn();
        let _ = s.update(after_hold + Duration::from_millis(16));
        assert!(!s.needs_redraw(), "idle reduced-motion lock screen must stay quiet after retraction");
    }

    #[test]
    fn material_you_settled_avatar_cache_hits_during_120hz_scan_and_preserves_bgra_gap() {
        let swap_rb_rect = |data: &mut [u8], w: u32, h: u32, rect: DamageRect| {
            let r = rect.clamp(w, h);
            if r.is_empty() {
                return;
            }
            let stride = w as usize * 4;
            for y in r.y..(r.y + r.height) {
                let start = y as usize * stride + r.x as usize * 4;
                let end = start + r.width as usize * 4;
                data[start..end].as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.swap(0, 2));
            }
        };

        let (w, h) = (800u32, 600u32);
        let full = DamageRect::full(w, h);
        let info = SurfaceInfo { output: "DP-1".into(), width: w, height: h, scale: 1.0, focused: true };
        let release = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&release);
        let mut s = screen_with(false, move || Box::new(Hang(Arc::clone(&r))));
        let mut look = look::LockLook::default();
        look.cfg.design = mandara_config::desktop::LockDesign::MaterialYou;
        look.cfg.show_avatar = true;
        look.cfg.background = mandara_config::desktop::LockBackground::Color;
        look.cfg.show_battery = false;
        look.cfg.biometric_animation = true;
        s.set_look(look, None);
        s.reveal.snap_to(1.0);
        s.exit.snap_to(0.0);
        still_face(&mut s);

        let mut bgra_buf = Pixmap::new(w, h).unwrap();
        let mut now = Instant::now();
        // Cold frame in BGRA (!abgr) mode.
        let _ = s.draw_region(&info, &mut bgra_buf.as_mut(), now, Some(full));
        swap_rb_rect(bgra_buf.data_mut(), w, h, full);

        // Start biometric scan and snap morph/spin settled so avatar stays cached across 120 Hz frames.
        s.start_passwordless();
        s.morph.snap_to(material::MORPH_CHECKING);
        s.spin.snap_to(0.0);
        now += Duration::from_millis(40);
        let _ = s.update(now);
        s.morph.snap_to(material::MORPH_CHECKING);
        let d0 = s.draw_region(&info, &mut bgra_buf.as_mut(), now, None);
        swap_rb_rect(bgra_buf.data_mut(), w, h, d0);

        let hits_before = s.output_scenes[0].scene.avatar_cache_hits;
        for _ in 0..5 {
            now += Duration::from_millis(16);
            let _ = s.update(now);
            s.morph.snap_to(material::MORPH_CHECKING);
            let dmg = s.draw_region(&info, &mut bgra_buf.as_mut(), now, None);
            swap_rb_rect(bgra_buf.data_mut(), w, h, dmg);

            let mut reference = Pixmap::new(w, h).unwrap();
            s.draw_uncached(&info, &mut reference.as_mut(), now);
            swap_rb_rect(reference.data_mut(), w, h, full);
            assert_eq!(
                bgra_buf.data(),
                reference.data(),
                "single-buffered BGRA frame during MaterialYou scan must match full uncached render byte-for-byte"
            );
        }
        let hits_after = s.output_scenes[0].scene.avatar_cache_hits;
        assert_eq!(
            hits_after - hits_before,
            5,
            "settled MaterialYou avatar must hit SettledAvatarCache on every 120 Hz scan frame"
        );

        // Changing spin invalidates the avatar pose and refreshes cleanly.
        s.spin.snap_to(0.75);
        now += Duration::from_millis(16);
        let dmg = s.draw_region(&info, &mut bgra_buf.as_mut(), now, None);
        swap_rb_rect(bgra_buf.data_mut(), w, h, dmg);
        let mut reference = Pixmap::new(w, h).unwrap();
        s.draw_uncached(&info, &mut reference.as_mut(), now);
        swap_rb_rect(reference.data_mut(), w, h, full);
        assert_eq!(bgra_buf.data(), reference.data(), "pose change must refresh SettledAvatarCache byte-exact");
        assert_eq!(s.output_scenes[0].scene.avatar_cache_hits, hits_after);

        release.store(true, Ordering::Release);
    }

    /// A title with its performers, longer than any screen is wide.
    const LONG_TRACK: &str = "Symphony No. 9 in D minor, Op. 125 “Choral”: IV. Presto, Allegro ma non troppo, Allegro assai vivace, alla marcia — Alexandria Philharmonic Orchestra and Choir";
}
