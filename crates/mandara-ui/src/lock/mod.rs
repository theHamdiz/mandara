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
//! Where the fingerprint service is installed the screen starts on the
//! fingerprint instead, with a button to the password and back
//! ([`fingerprint`]).
//!
//! `mandara lock --demo` (or `mandara msg lock --demo`) previews the very
//! same screen on overlay layer surfaces without locking anything: any
//! non-empty password "unlocks", Esc closes it, and it closes itself after
//! `--timeout` seconds (60 by default).
//!
//! In the shell, `mandara msg lock` spawns the locker, and logind lock
//! requests (`loginctl lock-session`, idle daemons, the session menu's Lock)
//! do too while `general.lock_screen` is on.

mod fingerprint;
mod grace;
pub mod look;
mod material;
mod design;
pub mod paint;
pub mod pam;
pub mod pam_inspect;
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

use mandara_config::desktop::LockBiometricTrigger;
use mandara_core::session_lock::{AppControl, Cursor, DisplayPower, KeyInput, KeyboardState, LockApp, LockMode, LockOutcome, PointerInput, SurfaceInfo};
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

use self::paint::{Font, TextPainter};
use self::pam::{AuthEvent, AuthPoll, AuthResult, AuthWorker, Authenticator, DemoAuthenticator, PamAuthenticator, PamPrompt};

/// Fake PAM round-trip of the lock-screen preview.
const DEMO_AUTH_DELAY: Duration = Duration::from_millis(450);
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
    pub const TAB: u32 = 0xff09;
    pub const RETURN: u32 = 0xff0d;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const ESCAPE: u32 = 0xff1b;
    #[cfg(test)]
    pub const SHIFT_L: u32 = 0xffe1;
}

/// Options for `mandara lock`.
#[derive(Clone, Debug, Default)]
pub struct LockOptions {
    /// Preview on overlay surfaces; nothing is locked and any password works.
    pub demo: bool,
    /// Demo only: close after this long (default 60 s). Ignored for a real
    /// lock, which never unlocks by itself.
    pub timeout: Option<Duration>,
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

/// Runs the locker (the `mandara lock` subcommand).
pub fn run(options: LockOptions) -> anyhow::Result<()> {
    if !options.demo && mandara_compositor::detect() == Some(mandara_compositor::CompositorKind::KWin) {
        if !mandara_services::sleep::dry_run() { mandara_services::plasma_lock::lock().map_err(anyhow::Error::msg)?; }
        return Ok(());
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        anyhow::bail!("Mandara Lock requires a Wayland session (WAYLAND_DISPLAY is not set)");
    }
    if options.demo {
        let deadline = Instant::now() + options.timeout.unwrap_or(DEMO_TIMEOUT);
        let mut screen = build_screen(true, Some(deadline), false);
        if pam::fingerprint_service(|p| p.exists()) {
            screen.enable_finger(AuthWorker::new(|| Box::new(DemoAuthenticator { delay: DEMO_AUTH_DELAY })), false, Instant::now());
        }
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

/// Everything the lock screen needs from the config, the theme, the user's
/// files and fonts. This is the slow, fallible part of starting: it never
/// runs before the lock request is sent. `minimal` skips what could be what
/// keeps the locker crashing (theme engine, wallpaper, avatar, widgets,
/// custom look) and draws the default look.
fn build_screen(demo: bool, deadline: Option<Instant>, minimal: bool) -> LockScreen {
    let cfg = mandara_config::ConfigStore::open_default().map(|s| s.snapshot()).unwrap_or_default();
    build_screen_with_config(demo, deadline, minimal, &cfg)
}

fn build_screen_with_config(demo: bool, deadline: Option<Instant>, minimal: bool, cfg: &mandara_config::ShellConfig) -> LockScreen {
    mandara_i18n::set_language(cfg.general.locale.lang());
    // Date language (Studio → Date, time & location): this process never
    // runs `style::init`, so set it here too.
    crate::widgets::clock::set_locale_override(&cfg.datetime.time_locale);
    let dark = cfg.theme.mode.is_dark();
    let palette = if minimal {
        mandara_theme::engine::default_palette(dark)
    } else {
        ThemeEngine::new(cfg.theme.source.clone(), dark, cfg.palette_adjustments()).target().clone()
    };
    let user = current_user();
    let make: fn() -> Box<dyn Authenticator> = if demo {
        || Box::new(DemoAuthenticator { delay: DEMO_AUTH_DELAY })
    } else {
        || Box::new(PamAuthenticator::system())
    };
    let typography = if minimal { mandara_config::TypographyConfig::default() } else { cfg.drawn_typography().into_owned() };
    let mut screen = LockScreen::new(
        demo,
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
        AuthWorker::new(make),
        None,
        deadline,
    );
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
            let finger = !self.minimal && pam::fingerprint_service(|p| p.exists());
            // Start observing logind/ConsoleKit `PrepareForSleep` before
            // `write_marker()` releases any sleep inhibitor, so locks started
            // outside `lock_before_sleep()` (lid close, `loginctl lock-session`,
            // external idle daemons) do not miss a fast suspend while the look
            // loads. Only spawned when wake mode is active so `Off` / `OnEnter`
            // / `minimal` keep zero background worker threads.
            let sleep_observer = (!self.minimal && (cfg.lock.biometric_trigger.allows_wake() || finger && cfg.lock.biometric_trigger == LockBiometricTrigger::Auto)).then(start_sleep_observer);
            // Next, the marker: the shell holds a suspend back until it exists,
            // and theme/wallpaper/avatar loading below must not delay it.
            write_marker();
            let mut screen = build_screen_with_config(false, None, self.minimal, &cfg);
            screen.grace = grace::Grace::from_env();
            if let Some((sleep_rx, wake_fd)) = sleep_observer {
                screen.attach_sleep_observer(sleep_rx, wake_fd);
                if self.before_sleep {
                    screen.wake.on_event(wake::WakeEvent::Suspend, Instant::now());
                }
            }
            if finger {
                let worker = AuthWorker::new(|| Box::new(PamAuthenticator::fingerprint()));
                screen.enable_finger(worker, self.before_sleep, Instant::now());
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

    fn pointer(&mut self, input: &PointerInput) {
        if let Some(screen) = &mut self.screen {
            screen.pointer(input);
        }
    }

    fn cursor(&self) -> Cursor {
        self.screen.as_ref().map_or(Cursor::Hidden, LockApp::cursor)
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

    fn draw(&mut self, surface: &SurfaceInfo, pixmap: &mut PixmapMut<'_>, now: Instant) {
        match &mut self.screen {
            Some(screen) => screen.draw(surface, pixmap, now),
            None => pixmap.fill(tiny_skia::Color::BLACK),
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
        // By its contents: `~/.face` and AccountsService's have no extension.
        let img = mandara_media::picture::open_image(&p).ok()?;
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
enum AttemptKind {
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
    if alpha <= 0.0 {
        return;
    }
    let k = ((1.0 - alpha.clamp(0.0, 1.0)) * 256.0) as u32;
    for rgba in pm.data_mut().as_chunks_mut::<4>().0 {
        for channel in &mut rgba[..3] {
            *channel = ((*channel as u32 * k) >> 8) as u8;
        }
    }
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
    stamp: i64,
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
    /// The fingerprint reader, where its PAM service is installed.
    finger: Option<fingerprint::Finger>,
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
            stamp: -1,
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
            finger: None,
        }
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
        if self.demo {
            return;
        }
        if self.finger.is_some() {
            if !self.finger_wake(event, now) {
                return;
            }
        } else if !self.look.cfg.biometric_trigger.allows_wake() || !self.wake.on_event(event, now) {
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
        self.soft_alpha = alpha.clamp(0.0, 1.0);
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
        self.shake.add_velocity([-2600.0, 0.0, 0.0, 0.0]);
        self.flash.snap_to(1.0);
        self.flash.set_target(0.0);
        self.note = Some(note);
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
                    self.attempt_kind = Some(AttemptKind::Password);
                    self.checking_len = shown;
                    self.checking_since = Some(Instant::now());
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
            if self.show_finger(Instant::now()) {
                return;
            }
            if !self.finger_ready() && self.look.cfg.biometric_trigger.allows_enter() {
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
                self.attempt_kind = Some(AttemptKind::Password);
                self.checking_len = shown;
                self.checking_since = Some(Instant::now());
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
                self.attempt_kind = Some(AttemptKind::Passwordless);
                self.checking_len = 0;
                self.checking_since = Some(Instant::now());
                self.prompt_deadline = None;
                self.phase = Phase::Checking;
                self.note = None;
                self.attempts += 1;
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
        self.auth.abandon();
        self.clear_password();
        self.phase = Phase::Idle;
        self.attempt_kind = None;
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
                    self.note = Some(if is_error { Note::Error(text) } else { Note::Info(text) });
                    self.dirty = true;
                }
                AuthPoll::Event(AuthEvent::Prompt(prompt)) => {
                    self.phase = Phase::Idle;
                    self.checking_since = None;
                    self.checking_len = 0;
                    self.clear_password();
                    self.active_prompt = Some(prompt);
                    self.prompt_deadline = Some(now + PROMPT_IDLE_TIMEOUT);
                    self.dirty = true;
                    break;
                }
                AuthPoll::Event(AuthEvent::Done(result)) => {
                    self.checking_since = None;
                    self.prompt_deadline = None;
                    self.finish_attempt(result);
                    self.dirty = true;
                    break;
                }
                AuthPoll::Lost => {
                    tracing::error!("lock screen: the password check worker ended without an answer");
                    self.abandon_attempt(Some(Note::Error(t("The password check failed — try again").into())));
                    break;
                }
                AuthPoll::Pending => {
                    if self.phase == Phase::Checking && self.checking_since.is_some_and(|since| now.saturating_duration_since(since) >= AUTH_TIMEOUT) {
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

    fn finish_attempt(&mut self, result: AuthResult) {
        self.attempt_kind = None;
        self.active_prompt = None;
        self.prompt_deadline = None;
        self.clear_password();
        if result.ok {
            self.phase = Phase::Unlocking;
            self.exit.set_target(1.0);
            self.note = None;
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
            .unwrap_or_else(|| t("Wrong password").into());
        self.reject(Note::Error(text));
    }

    pub(super) fn field_prompt(&self) -> String {
        if let Some(prompt) = &self.active_prompt {
            let asked = prompt.message.trim_end_matches(':').trim();
            if !asked.is_empty() {
                return asked.to_string();
            }
            if !prompt.secret {
                return t("Enter response").to_string();
            }
        }
        self.look.custom_prompt().unwrap_or_else(|| t("Enter password")).to_string()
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

    fn time_strings(&self) -> (String, Option<String>) {
        use chrono::Timelike as _;
        let now = chrono::Local::now();
        // The pattern already carries the 24-hour and leading-zero choices
        // (`%H:%M`, `%I:%M`, `%-I:%M`) or the custom format.
        let time = crate::widgets::clock::format_with(&now, &self.look.time_pattern, LOCK_TIME_FALLBACK);
        if self.look.custom_time || self.clock_24h {
            return (time, None);
        }
        let (pm, _) = now.hour12();
        (time, Some(if pm { "PM".into() } else { "AM".into() }))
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
            self.finish_attempt(AuthResult { ok: true, error: None, messages: Vec::new() });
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
        self.finger_typing();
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
        if self.finger_key(&key, Instant::now()) {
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
    }

    fn pointer_activity(&mut self) {
        if !self.in_grace() {
            self.finger_poke(Instant::now());
        }
    }

    fn pointer(&mut self, input: &PointerInput) {
        self.finger_pointer(input, Instant::now());
    }

    fn cursor(&self) -> Cursor {
        self.finger_cursor()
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
        self.update_finger(now);
        let stamp = crate::widgets::clock::local_stamp(&chrono::Local::now(), self.ticks_seconds());
        if stamp != self.stamp {
            self.stamp = stamp;
            self.dirty = true;
        }
        let dt = self.clock.tick(now);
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
        if let Some(finger) = &mut self.finger {
            moving |= finger.step(dt, self.look.reduced_motion);
            if self.phase == Phase::Unlocking && finger.filled() && self.exit.set_target(1.0) {
                moving = true;
            }
        }
        let animate = self.animate_symbols();
        let symbol_window = match self.look.cfg.password_symbols {
            mandara_config::desktop::PasswordSymbols::ShapesToDots => symbols::morph_window(self.look.password_shape_hold()),
            _ => symbols::POP,
        };
        let popping = animate && self.is_secret_input() && (self.typed.last().is_some_and(|t| now.duration_since(*t) < symbol_window) || self.fades.active(now, animate));
        self.animating = moving || popping || self.phase == Phase::Checking;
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
        let mut wait = until_next_tick(local.second(), local.timestamp_subsec_millis(), self.ticks_seconds());
        // The wallpaper arrives from another thread without waking us.
        if self.wallpaper_rx.is_some() {
            wait = wait.min(LOAD_POLL);
        }
        if self.look.cfg.widgets.items.iter().any(|w| w.enabled) {
            wait = wait.min(WIDGET_POLL);
        }
        if let Some(finger) = &self.finger {
            if let Some(d) = finger.deadline() {
                wait = wait.min(d.saturating_duration_since(now));
            }
            // Without the eventfd the scan's end has to be looked for.
            if finger.scanning() && self.wake_fd.is_none() {
                wait = wait.min(LOAD_POLL);
            }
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
        let s = info.scale;
        let (w, h) = (pm.width(), pm.height());
        if !info.focused && self.look.cfg.blank_other_outputs && !self.demo {
            // OLED care: other outputs stay black. Settled before the
            // background is built, so these never cost a cached copy of it.
            pm.fill(tiny_skia::Color::BLACK);
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        let bg = self.background(w, h);
        pm.data_mut().copy_from_slice(bg.data());
        let p = self.palette.clone();
        let (fw, fh) = (w as f32, h as f32);
        let cx = fw / 2.0;
        let reveal = self.reveal.value().clamp(0.0, 1.2);
        let exit = self.exit.value().clamp(0.0, 1.0);
        let presence = (reveal.min(1.0) * (1.0 - exit)).clamp(0.0, 1.0);
        // In the demo the whole surface fades (the desktop shows through);
        // a real lock keeps its opaque backdrop and fades only the content.
        let alpha = if self.demo { 1.0 } else { presence };
        let lift = (1.0 - reveal) * 28.0 * s - exit * 22.0 * s;
        let logical_h = info.height as f32;

        // Clock + date.
        self.widgets.update(&self.look.cfg.widgets, (w, h), &self.look.widget_fonts, &p, self.clock_24h, true);
        self.widgets.draw(pm, alpha);
        if self.look.cfg.design == mandara_config::desktop::LockDesign::MaterialYou {
            self.draw_material(info, pm, now);
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        if self.look.cfg.design.tokens().is_some() {
            self.draw_design(info, pm, now, (lift, alpha, presence));
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        // One unit = a logical px on a 1080 px tall screen, in physical px.
        let unit = L::scale(logical_h) * s;
        let clock_size = L::CLOCK_SIZE * unit * self.look.cfg.clock_scale() * if self.look.compact() { COMPACT_CLOCK } else { 1.0 };
        let (time, ampm) = self.time_strings();
        let stacked = self.look.stacked() && !self.look.custom_time;
        // The date sits over the clock, as on the login screen.
        self.draw_date(pm, cx, L::DATE_TOP * unit + lift, alpha, unit);
        let display = self.fonts.display.clone();
        let clock_font = Font { family: &display, size: clock_size, weight: if stacked { STACK_WEIGHT } else { L::CLOCK_WEIGHT }, tabular: true, tracking: -0.01 };
        let clock_y = L::CLOCK_TOP * unit + lift;
        if stacked {
            // Hours over minutes, centred; the date follows the block.
            let (hours, minutes) = time.split_once(':').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((time.clone(), String::new()));
            let (_, line_h) = self.text.measure(&hours, &clock_font);
            paint::glow(pm, cx, clock_y + line_h, line_h, paint::skia(p.primary_glow, 0.14 * alpha));
            self.draw_clock_text(pm, &hours, &clock_font, cx, clock_y, p.on_surface, alpha, false);
            self.draw_clock_text(pm, &minutes, &clock_font, cx, clock_y + line_h * STACK_LINE, p.primary, alpha, true);
            let th = line_h * (1.0 + STACK_LINE);
            self.draw_info(pm, cx, clock_y + th * 0.98, alpha, s, f32::INFINITY);
            if !info.focused {
                if self.demo {
                    paint::fade(pm, presence);
                }
                apply_soft_tint(pm, self.soft_alpha);
                return;
            }
            self.draw_lower(info, pm, now, (fw, fh, cx, lift, alpha, presence, s, unit));
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        let (tw, th) = self.text.measure(&time, &clock_font);
        let ui_font = self.fonts.ui.clone();
        let ampm_font = Font { family: &ui_font, size: clock_size * 0.2, weight: 500, tabular: false, tracking: 0.06 };
        let ampm_w = ampm.as_ref().map(|a| self.text.measure(a, &ampm_font).0 + 10.0 * s).unwrap_or(0.0);
        let clock_x = cx - (tw + ampm_w) / 2.0;
        // Soft glow behind the digits.
        paint::glow(pm, cx, clock_y + th * 0.5, tw * 0.7, paint::skia(p.primary_glow, 0.14 * alpha));
        self.draw_clock_text_at(pm, &time, &clock_font, clock_x, clock_y, p.on_surface, alpha, false);
        if let Some(a) = &ampm {
            self.text.draw(pm, a, &ampm_font, clock_x + tw + 10.0 * s, clock_y + th * 0.62, p.on_surface_variant, alpha);
        }
        self.draw_info(pm, cx, clock_y + th * 0.98, alpha, s, f32::INFINITY);

        if !info.focused {
            if self.demo {
                paint::fade(pm, presence);
            }
            apply_soft_tint(pm, self.soft_alpha);
            return;
        }
        self.draw_lower(info, pm, now, (fw, fh, cx, lift, alpha, presence, s, unit));
        apply_soft_tint(pm, self.soft_alpha);
    }

}

impl LockScreen {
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

    pub(super) fn draw_field_input(&mut self, pm: &mut PixmapMut<'_>, (left, right, cy): (f32, f32, f32), text_px: f32, p: &MandaraPalette, alpha: f32, now: Instant) {
        if self.is_secret_input() || self.phase != Phase::Idle {
            self.draw_password_symbols(pm, (left, right, cy), text_px, p, alpha, now);
            return;
        }
        if self.password.is_empty() {
            return;
        }
        let ui = self.fonts.ui.clone();
        let font = Font { family: &ui, size: text_px, weight: 400, tabular: false, tracking: 0.0 };
        let room = (right - left).max(0.0);
        let text = self.password.as_str();
        let shown = if self.text.measure_once(text, &font).0 <= room {
            text
        } else {
            let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            let pos = starts.partition_point(|&idx| self.text.measure_once(&text[idx..], &font).0 > room);
            starts.get(pos).map_or("", |&idx| &text[idx..])
        };
        if shown.is_empty() {
            return;
        }
        let (tw, th) = self.text.measure_once(shown, &font);
        let x = if self.rtl { right - tw } else { left };
        self.text.draw_once(pm, shown, &font, x, cy - th / 2.0, p.on_surface, alpha);
    }

    /// Renders masked password characters in the field, shared across all
    /// lock-screen designs: `dots`, `shapes`, or `shapes-to-dots` morph.
    pub(super) fn draw_password_symbols(&mut self, pm: &mut PixmapMut<'_>, (left, right, cy): (f32, f32, f32), text_px: f32, p: &MandaraPalette, alpha: f32, now: Instant) {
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
            pm.fill_path(path, &paint::solid(p.on_surface, alpha * opacity * wave), tiny_skia::FillRule::Winding, tr, None);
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
    fn draw_date(&mut self, pm: &mut PixmapMut<'_>, cx: f32, y: f32, alpha: f32, unit: f32) {
        if !self.look.cfg.show_date {
            return;
        }
        let p = self.palette.clone();
        let now = chrono::Local::now();
        let date = match &self.look.date_pattern {
            Some(pattern) => crate::widgets::clock::format_with(&now, pattern, t("%A, %-d %B")),
            None => crate::widgets::clock::localized(&now, t("%A, %-d %B")),
        };
        let date_font = Font { family: &self.fonts.ui, size: L::DATE_SIZE * unit, weight: L::DATE_WEIGHT, tabular: true, tracking: 0.0 };
        self.text.draw_centered(pm, &date, &date_font, cx, y, p.on_surface, alpha * 0.9);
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

    /// Avatar, name, password pill, status and footer (focused output).
    #[allow(clippy::type_complexity)]
    fn draw_lower(&mut self, info: &SurfaceInfo, pm: &mut PixmapMut<'_>, now: Instant, (fw, fh, cx, lift, alpha, presence, s, unit): (f32, f32, f32, f32, f32, f32, f32, f32)) {
        let p = self.palette.clone();

        // Avatar with accent rim and glow.
        let show_avatar = self.look.cfg.show_avatar && self.look.cfg.design != mandara_config::desktop::LockDesign::Meridian;
        let card_top = fh / 2.0 + (L::CARD_CENTER - L::card_height(show_avatar) / 2.0) * unit + lift * 0.6;
        let custom = design::layout_for(self.look.cfg.design, fw, fh, s, unit, self.rtl, show_avatar, self.look.cfg.field_width());
        let tokens = self.look.cfg.design.tokens();
        let card_top = custom.map_or(card_top, |layout| layout.top + lift * 0.6);
        let r = tokens.map_or(L::AVATAR, |tokens| tokens.avatar) / 2.0 * unit;
        let ay = card_top + r;
        let avatar_shape = self.look.cfg.avatar_shape;
        if show_avatar {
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
            paint::stroke(pm, &avatar_path(avatar_shape, cx, ay, r + 3.0 * s), &rim, 2.5 * s);
        }

        let name_font = Font { family: &self.fonts.ui, size: tokens.map_or(L::NAME_SIZE, |tokens| tokens.name) * unit, weight: 600, tabular: false, tracking: 0.0 };
        // Without the avatar the card is just the name.
        let name_y = if show_avatar { ay + r + L::NAME_GAP * unit } else { card_top };
        let heading = self.look.resolved_greeting(&self.user.display);
        self.text.draw_centered(pm, &heading, &name_font, custom.map_or(cx, |layout| layout.name_x), name_y, p.on_surface, alpha);

        // The password field, or the fingerprint in its place.
        let whole = alpha;
        let finger = self.finger_view();
        let alpha = whole * (1.0 - finger);
        let pw = custom.map_or_else(
            || (self.look.cfg.field_width() * unit).min(fw - 48.0 * s).max(160.0 * s),
            |layout| layout.field_width,
        );
        let ph = tokens.map_or(L::FIELD_H, |tokens| tokens.field_height) * unit;
        let px = cx - pw / 2.0 + self.shake.value() * s;
        let py = fh / 2.0 + (L::FIELD_CENTER - L::FIELD_H / 2.0) * unit + lift * 0.6;
        let py = custom.map_or(py, |layout| layout.field_y + lift * 0.6);
        let radius = tokens.map_or(ph / 2.0, |tokens| tokens.card_radius.min(tokens.field_height / 2.0) * unit);
        let pill = paint::rounded_rect(px, py, pw, ph, radius);
        let n = self.dots_visible();
        let active = n > 0 || self.phase != Phase::Idle;
        let flash = self.flash.value().clamp(0.0, 1.0);
        let error = matches!(self.note, Some(Note::Error(_)));
        let underline_ink = if flash > 0.01 {
            p.primary.mix(p.urgent_coral, flash)
        } else if error {
            p.urgent_coral
        } else if active {
            p.primary
        } else {
            p.outline
        };
        if self.look.cfg.design == mandara_config::desktop::LockDesign::Meridian {
            paint::fill(pm, &paint::rounded_rect(px, py + ph, pw, unit, 0.0), &paint::solid(p.primary, alpha));
        } else {
            match self.look.cfg.field_style {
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
        if flash > 0.01 && self.look.cfg.field_style != mandara_config::desktop::LockFieldStyle::Underline {
            paint::stroke(pm, &pill, &paint::solid(p.urgent_coral, flash * alpha), 1.6 * s);
        }

        // Trailing button: lock glyph → arrow → spinner.
        let bx = px + pw - ph / 2.0;
        let by = py + ph / 2.0;
        let br = ph / 2.0 - 6.0 * s;
        if active {
            let grad = paint::linear((bx - br, by - br), (bx + br, by + br), paint::skia(p.accent_gradient_start, alpha), paint::skia(p.accent_gradient_end, alpha));
            paint::fill(pm, &paint::circle(bx, by, br), &grad);
        }
        let ink = if active { p.on_primary } else { p.on_surface_variant };
        match self.phase {
            Phase::Checking => {
                let t = now.duration_since(self.started).as_secs_f32();
                let a0 = t * 7.0;
                let mut pb = tiny_skia::PathBuilder::new();
                let rr = br * 0.48;
                for i in 0..=24 {
                    let a = a0 + i as f32 / 24.0 * std::f32::consts::PI * 1.4;
                    let (x, y) = (bx + rr * a.cos(), by + rr * a.sin());
                    if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
                }
                let mut stroke = tiny_skia::Stroke { width: 2.2 * s, ..Default::default() };
                stroke.line_cap = tiny_skia::LineCap::Round;
                if let Some(path) = pb.finish() {
                    pm.stroke_path(&path, &paint::solid(ink, alpha), &stroke, tiny_skia::Transform::identity(), None);
                }
            }
            Phase::Unlocking => draw_check(pm, bx, by, br * 0.45, ink, alpha, s),
            Phase::Idle if active => draw_arrow(pm, bx, by, br * 0.45, ink, alpha, s),
            Phase::Idle => draw_padlock(pm, bx, by, br * 0.5, ink, alpha * 0.85, s),
        }

        // Symbols (or placeholder).
        let field_l = px + 22.0 * s;
        let field_r = bx - br - 12.0 * s;
        let field_c = (field_l + field_r) / 2.0;
        let text_px = PASSWORD_TEXT_PX * s;
        if n == 0 && self.phase == Phase::Idle {
            let ui = self.fonts.ui.clone();
            let ph_font = Font { family: &ui, size: text_px, weight: 400, tabular: false, tracking: 0.0 };
            let label = self.text.shortened(self.field_prompt(), &ph_font, (field_r - field_l).max(0.0));
            let (_, lh) = self.text.measure(&label, &ph_font);
            self.text.draw_centered(pm, &label, &ph_font, field_c, by - lh / 2.0, p.on_surface_variant, HINT_ALPHA * alpha);
        }
        // Laid out in device pixels from a fixed start edge (the right in
        // right-to-left languages), so typing never moves earlier symbols.
        self.draw_field_input(pm, (field_l, field_r, by), text_px, &p, alpha, now);

        let alpha = whole;
        let size = Self::finger_size(unit);
        // Meridian's field stands on the horizon, and so does the fingerprint.
        let meridian = self.look.cfg.design == mandara_config::desktop::LockDesign::Meridian;
        let ui = self.fonts.ui.clone();
        let note_font = Font { family: &ui, size: 14.0 * s, weight: 500, tabular: false, tracking: 0.0 };
        let card_bottom = custom.and_then(|layout| design::card_bottom(self.look.cfg.design, &layout, unit, show_avatar)).map(|y| y + lift * 0.6);
        let finger_y = if meridian {
            py + ph - size / 2.0 - fingerprint::LINE_GAP * unit
        } else if let Some(bottom) = card_bottom {
            // On a card, the fingerprint and its line share the room under
            // the name.
            let top = name_y + L::NAME_LINE * unit;
            let line = self.text.measure(self.finger_hint(), &note_font).1;
            top + (bottom - top - fingerprint::LINE_GAP * s - line) / 2.0
        } else {
            by
        };
        self.draw_finger(pm, (px + pw / 2.0, finger_y), unit, &p, alpha);

        // Status line + Caps Lock.
        let field_end = py + ph + 14.0 * s;
        let finger_end = if meridian { field_end } else { finger_y + size / 2.0 + fingerprint::LINE_GAP * s };
        let mut y = field_end + (finger_end - field_end) * finger;
        let edge_room = (2.0 * (cx.min(fw - cx) - 24.0 * s)).max(0.0);
        let note_room = match custom {
            Some(layout) if self.look.cfg.design != mandara_config::desktop::LockDesign::Meridian => (layout.card_width - 24.0 * unit).max(pw).min(edge_room),
            _ => edge_room,
        };
        match &self.note {
            Some(Note::Error(m)) => {
                let text = self.text.shortened(m.clone(), &note_font, note_room);
                y += self.text.draw_centered(pm, &text, &note_font, cx, y, self.error_ink(&p), alpha).1 + 6.0 * s;
            }
            Some(Note::Info(m)) => {
                let text = self.text.shortened(m.clone(), &note_font, note_room);
                y += self.text.draw_centered(pm, &text, &note_font, cx, y, p.on_surface_variant, alpha).1 + 6.0 * s;
            }
            None if self.phase == Phase::Checking => {
                y += self.text.draw_centered(pm, t("Checking…"), &note_font, cx, y, p.on_surface_variant, alpha * 0.8).1 + 6.0 * s;
            }
            None if self.finger_shown() => {
                let hint = self.text.shortened(self.finger_hint().into(), &note_font, note_room);
                y += self.text.draw_centered(pm, &hint, &note_font, cx, y, p.on_surface_variant, alpha * finger * self.finger_waiting()).1 + 6.0 * s;
            }
            // The switch button keeps its place when a note comes and goes.
            None if self.finger.is_some() => y += self.text.measure(self.finger_hint(), &note_font).1 + 6.0 * s,
            None => {}
        }
        if self.keyboard.caps_lock {
            let caps = t("Caps Lock is on");
            let (cw, ch) = self.text.measure(caps, &note_font);
            let chip_w = cw + 34.0 * s;
            let chip_h = ch + 8.0 * s;
            let chip = paint::rounded_rect(cx - chip_w / 2.0, y, chip_w, chip_h, chip_h / 2.0);
            paint::fill(pm, &chip, &paint::solid(p.warning_amber, 0.16 * alpha));
            paint::fill(pm, &paint::circle(cx - chip_w / 2.0 + 14.0 * s, y + chip_h / 2.0, 3.5 * s), &paint::solid(p.warning_amber, alpha));
            self.text.draw(pm, caps, &note_font, cx - chip_w / 2.0 + 24.0 * s, y + 4.0 * s, p.warning_amber, alpha);
            y += chip_h + 6.0 * s;
        }
        // Under a card the button keeps clear of its edge.
        let button_y = y.max(card_bottom.unwrap_or(0.0)) + fingerprint::LINE_GAP * s;
        self.draw_finger_button(info, pm, (cx, button_y), &p, alpha);

        // Footer: demo hint, keyboard layout.
        let foot = Font { family: &self.fonts.ui, size: 12.5 * s, weight: 450, tabular: false, tracking: 0.02 };
        if self.demo {
            self.text.draw_centered(pm, t("Preview — any password unlocks · Esc closes"), &foot, cx, fh - 44.0 * s, p.on_surface_variant, 0.8 * alpha);
        }
        if !self.keyboard.layout.is_empty() {
            let (lw, _) = self.text.measure(&self.keyboard.layout, &foot);
            self.text.draw(pm, &self.keyboard.layout, &foot, fw - lw - 28.0 * s, fh - 44.0 * s, p.on_surface_variant, 0.65 * alpha);
        }
        if self.look.cfg.show_battery
            && let Some((pct, charging)) = look::battery()
        {
            let label = if charging { format!("{pct}% ⚡") } else { format!("{pct}%") };
            let ink = if pct <= self.look.cfg.low_battery() && !charging { p.urgent_coral } else { p.on_surface_variant };
            self.text.draw(pm, &label, &foot, 28.0 * s, fh - 44.0 * s, ink, 0.75 * alpha);
        }
        if self.demo {
            paint::fade(pm, presence);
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

fn draw_check(pm: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, c: Color, alpha: f32, s: f32) {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(cx - r, cy);
    pb.line_to(cx - r * 0.25, cy + r * 0.7);
    pb.line_to(cx + r, cy - r * 0.65);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &line_paint(c, alpha), &round_stroke(2.4 * s), tiny_skia::Transform::identity(), None);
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
    use mandara_core::session_lock::PointerKind;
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

    /// `~/.face` is a picture without an extension to go by.
    #[test]
    fn a_face_without_an_extension_is_shown() {
        let home = tempfile::tempdir().unwrap();
        let picture = image::RgbaImage::from_pixel(6, 4, image::Rgba([200, 30, 60, 255]));
        picture.save_with_format(home.path().join(".face"), image::ImageFormat::Png).unwrap();
        // (No account of this name has a picture of its own.)
        let user = PasswdEntry { display: String::new(), name: "no-such-user-of-the-tests".into(), home: home.path().into() };
        let avatar = load_avatar(&user, 8).expect("the picture");
        assert_eq!((avatar.width(), avatar.height()), (8, 8));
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
        assert_eq!(s.look.cfg.biometric_trigger, LockBiometricTrigger::Auto);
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

    /// What the scripted fingerprint reader does next.
    #[derive(Clone, Copy, PartialEq)]
    enum Touch {
        Match,
        Miss,
        /// The scan ends without a touch.
        End,
        /// The service asks for a password.
        Ask,
    }

    /// A fingerprint service run by a script; it reports that it waits for a
    /// finger unless `absent`.
    struct Reader {
        touches: Arc<Mutex<std::sync::mpsc::Receiver<Touch>>>,
        scans: Arc<AtomicUsize>,
        absent: bool,
    }

    impl Authenticator for Reader {
        fn authenticate(&mut self, _: &str, conv: &mut dyn Conversation) -> AuthResult {
            self.scans.fetch_add(1, Ordering::AcqRel);
            let failed = || AuthResult { ok: false, error: Some("no finger".into()), messages: Vec::new() };
            if self.absent {
                return failed();
            }
            let _ = conv.answer(Prompt::Info("Place your finger on the reader"));
            loop {
                match self.touches.lock().unwrap().recv() {
                    Ok(Touch::Match) => return AuthResult { ok: true, error: None, messages: Vec::new() },
                    Ok(Touch::Miss) => {
                        let _ = conv.answer(Prompt::Error("Failed to match fingerprint"));
                    }
                    Ok(Touch::Ask) => return AuthResult { ok: conv.answer(Prompt::Secret("Password: ")).is_ok(), error: None, messages: Vec::new() },
                    Ok(Touch::End) | Err(_) => return failed(),
                }
            }
        }
    }

    /// A screen with a scripted reader, its touches and its scan count.
    fn screen_with_reader(trigger: LockBiometricTrigger, absent: bool) -> (LockScreen, std::sync::mpsc::Sender<Touch>, Arc<AtomicUsize>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (touches, scans) = (Arc::new(Mutex::new(rx)), Arc::new(AtomicUsize::new(0)));
        let mut s = screen(false);
        s.look.cfg.biometric_trigger = trigger;
        let count = Arc::clone(&scans);
        let worker = AuthWorker::new(move || Box::new(Reader { touches: Arc::clone(&touches), scans: Arc::clone(&count), absent }));
        s.enable_finger(worker, false, Instant::now());
        (s, tx, scans)
    }

    #[test]
    fn the_fingerprint_comes_first_and_a_match_fills_it_before_the_screen_opens() {
        let (mut s, touch, _) = screen_with_reader(LockBiometricTrigger::Auto, false);
        assert!(s.finger_shown());
        touch.send(Touch::Match).unwrap();
        pump_until(&mut s, |s| s.phase == Phase::Unlocking);
        assert!(s.exit.target() < 0.5, "the match is shown first");
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    #[test]
    fn a_miss_shows_and_running_out_of_tries_brings_the_password_field() {
        let (mut s, touch, _) = screen_with_reader(LockBiometricTrigger::Auto, false);
        touch.send(Touch::Miss).unwrap();
        pump_until(&mut s, |s| s.note == Some(Note::Error("Failed to match fingerprint".into())));
        assert!(s.finger_shown());
        touch.send(Touch::Miss).unwrap();
        touch.send(Touch::End).unwrap();
        pump_until(&mut s, |s| !s.finger_shown());
        assert_eq!(s.phase, Phase::Idle);
        type_text(&mut s, "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
    }

    /// The scan now running, as the reader's worker sees it.
    fn scans_reach(s: &mut LockScreen, scans: &AtomicUsize, wanted: usize, now: Instant) {
        let start = Instant::now();
        while scans.load(Ordering::Acquire) < wanted || s.finger.as_ref().is_some_and(|f| f.silent_for_now()) {
            assert!(start.elapsed() < Duration::from_secs(5), "{} of {wanted} scans", scans.load(Ordering::Acquire));
            s.update(now);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_miss_and_then_no_touch_leaves_the_tries_that_remain() {
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        let mut now = Instant::now();
        touch.send(Touch::Miss).unwrap();
        pump_until(&mut s, |s| s.note.is_some());
        now += Duration::from_secs(30);
        s.update(now);
        touch.send(Touch::End).unwrap();
        scans_reach(&mut s, &scans, 2, now);
        assert!(s.finger_shown(), "still scanning");
    }

    #[test]
    fn the_reader_goes_on_behind_the_password_until_its_tries_are_used_up() {
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        let mut now = Instant::now();
        scans_reach(&mut s, &scans, 1, now);
        press(&mut s, keys::TAB);
        now += Duration::from_secs(30);
        touch.send(Touch::End).unwrap();
        scans_reach(&mut s, &scans, 2, now);
        assert!(!s.finger_shown());
        touch.send(Touch::Miss).unwrap();
        touch.send(Touch::End).unwrap();
        pump_until(&mut s, |s| s.finger.as_ref().is_some_and(|f| !f.scanning()));
        s.finger_poke(now);
        pass_time(&mut s, &mut now, 100);
        assert_eq!(scans.load(Ordering::Acquire), 2, "out of tries, it isn't started unseen");
        press(&mut s, keys::TAB);
        scans_reach(&mut s, &scans, 3, now);
    }

    #[test]
    fn typing_wakes_a_reader_that_rests_in_either_view() {
        for behind in [false, true] {
            let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
            let mut now = Instant::now();
            scans_reach(&mut s, &scans, 1, now);
            if behind {
                press(&mut s, keys::TAB);
            }
            // Quiet scans until the reader rests.
            let mut ended = 0;
            loop {
                now += Duration::from_secs(30);
                ended += 1;
                assert!(ended < 100, "it never rests");
                touch.send(Touch::End).unwrap();
                let start = Instant::now();
                let rests = |s: &LockScreen| s.finger.as_ref().is_some_and(|f| !f.scanning());
                while !rests(&s) && scans.load(Ordering::Acquire) == ended {
                    assert!(start.elapsed() < Duration::from_secs(5), "scan {ended} doesn't end");
                    s.update(now);
                    std::thread::sleep(Duration::from_millis(1));
                }
                if rests(&s) {
                    break;
                }
                scans_reach(&mut s, &scans, ended + 1, now);
            }
            assert!(ended > 5, "it rested after {ended} scans");
            type_text(&mut s, "a");
            assert!(s.finger.as_ref().is_some_and(|f| f.scanning()), "behind the password: {behind}");
            assert!(!s.finger_shown());
            assert_eq!(s.password.chars().count(), 1);
        }
    }

    #[test]
    fn a_reader_that_says_nothing_is_given_up_on() {
        struct Mute(Arc<Mutex<std::sync::mpsc::Receiver<()>>>);
        impl Authenticator for Mute {
            fn authenticate(&mut self, _: &str, _: &mut dyn Conversation) -> AuthResult {
                let _ = self.0.lock().unwrap().recv();
                AuthResult { ok: true, error: None, messages: Vec::new() }
            }
        }
        let (free, hung) = std::sync::mpsc::channel();
        let hung = Arc::new(Mutex::new(hung));
        let mut s = screen(false);
        s.look.cfg.biometric_trigger = LockBiometricTrigger::Auto;
        let now = Instant::now();
        s.enable_finger(AuthWorker::new(move || Box::new(Mute(Arc::clone(&hung)))), false, now);
        s.update(now + Duration::from_secs(29));
        assert!(s.finger_shown());
        let deadline = s.finger.as_ref().and_then(|f| f.deadline()).expect("the screen wakes for it");
        s.update(deadline);
        assert!(!s.finger_shown() && !s.finger_ready());
        assert!(s.finger.as_ref().is_some_and(|f| f.deadline().is_none() && !f.scanning()));
        free.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        s.update(deadline + Duration::from_secs(1));
        assert_eq!(s.phase, Phase::Idle, "its late answer counts for nothing");
    }

    #[test]
    fn a_late_answer_with_the_displays_off_waits_for_them() {
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        let now = Instant::now();
        while scans.load(Ordering::Acquire) == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        // Its last scan failed, and this one hasn't been heard yet.
        s.finger.as_mut().unwrap().seem_away();
        s.on_wake_event(wake::WakeEvent::DisplayOff, now);
        scans_reach(&mut s, &scans, 1, now);
        assert!(!s.finger_shown());
        touch.send(Touch::End).unwrap();
        let mut later = now;
        pass_time(&mut s, &mut later, 100);
        assert_eq!(scans.load(Ordering::Acquire), 1, "no scan while the displays are off");
        s.on_wake_event(wake::WakeEvent::DisplayOn, later);
        assert!(s.finger_shown());
    }

    #[test]
    fn typing_goes_to_the_password_which_never_waits_for_the_reader() {
        let (mut s, _touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        type_text(&mut s, "open sesame");
        assert!(!s.finger_shown());
        assert_eq!(s.password.as_str(), "open sesame");
        press(&mut s, keys::RETURN);
        assert_eq!(settle(&mut s), AppControl::Unlock);
        assert!(scans.load(Ordering::Acquire) <= 1);
    }

    #[test]
    fn tab_and_the_button_switch_both_ways_and_keep_one_scan() {
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        s.reveal.snap_to(1.0);
        press(&mut s, keys::TAB);
        assert!(!s.finger_shown());
        press(&mut s, keys::TAB);
        assert!(s.finger_shown());
        for design in mandara_config::desktop::LockDesign::ALL {
            s.look.cfg.design = design;
            for shown in [false, true] {
                let info = SurfaceInfo { output: "TEST-1".into(), width: 1280, height: 800, scale: 1.5, focused: true };
                let mut pm = Pixmap::new(1920, 1200).unwrap();
                s.draw(&info, &mut pm.as_mut(), Instant::now());
                // Finds the button from what the pointer sees.
                let at = |x: u32, y: u32, kind| PointerInput { kind, output: "TEST-1".into(), x: x as f32, y: y as f32 };
                let spot = (0..800).step_by(8).flat_map(|y| (0..1280).step_by(8).map(move |x| (x, y))).find(|(x, y)| {
                    s.pointer(&at(*x, *y, PointerKind::Moved));
                    s.cursor() == Cursor::Hand
                });
                let (x, y) = spot.unwrap_or_else(|| panic!("{design:?} has no button"));
                s.pointer(&at(x, y, PointerKind::Pressed));
                assert_eq!(s.finger_shown(), shown, "{design:?}");
            }
        }
        press(&mut s, keys::TAB);
        assert_eq!(s.cursor(), Cursor::Hidden, "a key hides the cursor");
        // The scan goes on behind the password field, and unlocks there too.
        assert!(!s.finger_shown());
        touch.send(Touch::Match).unwrap();
        assert_eq!(wait_for_unlock_of(&mut s), AppControl::Unlock);
        assert_eq!(scans.load(Ordering::Acquire), 1);
    }

    fn wait_for_unlock_of(s: &mut LockScreen) -> AppControl {
        pump_until(s, |s| s.phase == Phase::Unlocking);
        settle(s)
    }

    #[test]
    fn a_reader_that_never_answers_leaves_the_password_alone() {
        let (mut s, _touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, true);
        pump_until(&mut s, |s| !s.finger_shown());
        assert!(!s.show_finger(Instant::now()), "no button to a reader that isn't there");
        // A few more tries, then it stops.
        let mut now = Instant::now();
        for _ in 0..400 {
            now += Duration::from_millis(50);
            s.update(now);
            std::thread::sleep(Duration::from_micros(200));
        }
        assert_eq!(scans.load(Ordering::Acquire), 4);
        assert!(!s.finger_shown() && s.note.is_none());
    }

    /// Lets the reader answer while `steps` of 50 ms pass on the screen.
    fn pass_time(s: &mut LockScreen, now: &mut Instant, steps: usize) {
        for _ in 0..steps {
            *now += Duration::from_millis(50);
            s.update(*now);
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    #[test]
    fn a_reader_that_asks_and_then_fails_at_once_is_not_asked_forever() {
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        (0..50).for_each(|_| touch.send(Touch::End).unwrap());
        let mut now = Instant::now();
        pass_time(&mut s, &mut now, 600);
        assert_eq!(scans.load(Ordering::Acquire), 4);
        assert!(!s.finger_shown(), "the password field takes over");
        assert!(s.show_finger(now), "the button asks it again");
    }

    #[test]
    fn no_retry_starts_while_the_displays_are_off() {
        let (mut s, _touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, true);
        let mut now = Instant::now();
        pump_until(&mut s, |s| !s.finger_shown());
        let before = scans.load(Ordering::Acquire);
        s.on_wake_event(wake::WakeEvent::DisplayOff, now);
        assert!(s.finger.as_ref().is_some_and(|f| f.deadline().is_none()), "nothing wakes the screen for it");
        pass_time(&mut s, &mut now, 100);
        assert_eq!(scans.load(Ordering::Acquire), before);
        s.on_wake_event(wake::WakeEvent::DisplayOn, now);
        pass_time(&mut s, &mut now, 5);
        assert!(scans.load(Ordering::Acquire) > before, "waking tries again");
    }

    #[test]
    fn without_the_reader_enter_and_waking_use_the_passwords_service() {
        for trigger in [LockBiometricTrigger::OnEnter, LockBiometricTrigger::OnWake] {
            let (mut s, _touch, scans) = screen_with_reader(trigger, true);
            press(&mut s, keys::RETURN);
            pump_until(&mut s, |s| !s.finger_shown());
            assert_eq!((scans.load(Ordering::Acquire) > 0, s.attempts), (true, 0));
            if trigger == LockBiometricTrigger::OnEnter {
                press(&mut s, keys::RETURN);
            } else {
                s.on_wake_event(wake::WakeEvent::DisplayOff, Instant::now());
                s.on_wake_event(wake::WakeEvent::DisplayOn, Instant::now());
            }
            assert_eq!(s.attempt_kind, Some(AttemptKind::Passwordless), "{trigger:?}");
        }
    }

    #[test]
    fn quiet_scans_repeat_only_while_someone_can_see_the_screen() {
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::Auto, false);
        let mut now = Instant::now();
        let mut quiet_end = |s: &mut LockScreen| {
            touch.send(Touch::End).unwrap();
            now += Duration::from_secs(30);
            std::thread::sleep(Duration::from_millis(20));
            s.update(now);
            std::thread::sleep(Duration::from_millis(20));
            now
        };
        quiet_end(&mut s);
        assert_eq!(scans.load(Ordering::Acquire), 2);
        assert!(s.finger_shown());
        s.on_wake_event(wake::WakeEvent::DisplayOff, Instant::now());
        let now = quiet_end(&mut s);
        assert_eq!(scans.load(Ordering::Acquire), 2, "no scan while the displays are off");
        s.on_wake_event(wake::WakeEvent::DisplayOn, now);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(scans.load(Ordering::Acquire), 3);
        assert!(s.finger_shown());
    }

    #[test]
    fn a_fingerprint_service_that_asks_for_a_password_gets_none() {
        let (mut s, touch, _) = screen_with_reader(LockBiometricTrigger::Auto, false);
        touch.send(Touch::Ask).unwrap();
        pump_until(&mut s, |s| !s.finger_shown());
        assert!(s.active_prompt.is_none());
        assert_eq!(s.phase, Phase::Idle);
    }

    #[test]
    fn a_waiting_fingerprint_is_still_and_its_answer_wakes_the_screen() {
        let (mut s, touch, _) = screen_with_reader(LockBiometricTrigger::Auto, false);
        still_face(&mut s);
        let mut now = Instant::now();
        std::thread::sleep(Duration::from_millis(20));
        for _ in 0..500 {
            now += Duration::from_millis(16);
            s.update(now);
        }
        assert!(!s.animating);
        assert!(s.next_wakeup(now) > ANIMATION_TICK);
        let fd = s.wake_fd().expect("eventfd").try_clone_to_owned().unwrap();
        touch.send(Touch::Match).unwrap();
        let mut fds = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
        let limit = rustix::event::Timespec { tv_sec: 2, tv_nsec: 0 };
        assert_eq!(rustix::event::poll(&mut fds, Some(&limit)).unwrap(), 1);
    }

    #[test]
    fn off_and_on_enter_start_with_the_password() {
        let (s, _touch, _) = screen_with_reader(LockBiometricTrigger::Off, false);
        assert!(s.finger.is_none());
        let (mut s, touch, scans) = screen_with_reader(LockBiometricTrigger::OnEnter, false);
        assert!(!s.finger_shown());
        assert_eq!(scans.load(Ordering::Acquire), 0);
        press(&mut s, keys::RETURN);
        assert!(s.finger_shown());
        touch.send(Touch::Match).unwrap();
        assert_eq!(wait_for_unlock_of(&mut s), AppControl::Unlock);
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
        let idle = s.next_wakeup(now);
        assert!(idle > Duration::ZERO && idle <= minute + slack, "{idle:?}");
        s.look.time_pattern = "%H:%M:%S".into();
        assert!(s.next_wakeup(now) <= second + slack, "a clock with seconds wakes every second");
        // Lock widgets look in for their data once a second.
        s.look.time_pattern = "%H:%M".into();
        s.look.cfg.widgets.items = vec![mandara_config::desktop_widgets::DesktopWidget { enabled: true, ..Default::default() }];
        assert!(s.next_wakeup(now) <= WIDGET_POLL);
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
        // The fingerprint: waiting, a miss, a match on its way, and the
        // password field with the way back.
        for dark in [true, false] {
            for design in mandara_config::desktop::LockDesign::ALL {
                let (mut s, _touch, _) = screen_with_reader(LockBiometricTrigger::Auto, false);
                s.palette = mandara_theme::engine::default_palette(dark);
                let mut look = look::LockLook::default();
                look.cfg.design = design;
                look.cfg.background = mandara_config::desktop::LockBackground::Color;
                look.cfg.show_battery = false;
                s.set_look(look, None);
                s.reveal.snap_to(1.0);
                let name = format!("finger-{}-{}", design.id(), if dark { "dark" } else { "light" });
                save(&mut s, &format!("{name}-wait"));
                for (state, values) in [("flow", (0.3, 0.0, 0.0)), ("match", (0.6, 0.0, 0.0)), ("matched", (1.0, 0.0, 0.0)), ("miss", (0.0, 1.0, 1.0))] {
                    if state == "miss" {
                        s.note = Some(Note::Error("Failed to match fingerprint".into()));
                    }
                    s.finger.as_mut().unwrap().pose(values);
                    save(&mut s, &format!("{name}-{state}"));
                }
                press(&mut s, keys::TAB);
                s.finger.as_mut().unwrap().step(1.0, true);
                save(&mut s, &format!("{name}-password"));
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

    /// A title with its performers, longer than any screen is wide.
    const LONG_TRACK: &str = "Symphony No. 9 in D minor, Op. 125 “Choral”: IV. Presto, Allegro ma non troppo, Allegro assai vivace, alla marcia — Alexandria Philharmonic Orchestra and Choir";
}
