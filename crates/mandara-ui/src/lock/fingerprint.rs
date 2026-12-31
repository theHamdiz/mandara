//! Unlocking with a fingerprint: the reader's own PAM service, its view in
//! place of the password field and the button that switches between the two.
//!
//! PAM runs the modules of a service one after the other, so a fingerprint
//! module beside the password keeps a typed password waiting for the reader.
//! `mandara-lock-fingerprint` is a service of its own, checked by a worker of
//! its own ([`Finger`]), and the password's worker never knows about it. A
//! scan goes on behind the password field too: whichever succeeds unlocks.
//!
//! With `lock.biometric_trigger = "auto"` the screen starts on this view and
//! scans while the displays are on. A scan that ends without a touch is
//! started again, up to [`QUIET_SCANS_MAX`] times; after that the reader
//! rests until there is input. Nothing polls meanwhile: the worker wakes the
//! screen, and the waiting fingerprint is a still picture.
//!
//! The drawing ([`ridges`]) is a loop pattern of glass tubes around a core. On
//! a match, liquid in the accent colours runs through every tube from one end
//! to the other ([`pour`]) before the screen opens; a miss does the same in
//! red and fades.
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use mandara_config::desktop::LockBiometricTrigger;
use mandara_core::session_lock::{Cursor, KeyInput, PointerInput, PointerKind, SurfaceInfo};
use mandara_core::{SpringConfig, SpringValue};
use mandara_i18n::t;
use mandara_theme::{Color, MandaraPalette};
use tiny_skia::{BlendMode, GradientStop, LinearGradient, Path, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Point, SpreadMode, Transform};

use super::paint::{self, Font};
use super::pam::{AuthEvent, AuthPoll, AuthResult, AuthWorker};
use super::{LockScreen, Note, Phase, keys, wake};

/// A scan that ends sooner than this without a touch never reached the
/// reader (none there, no finger enrolled, still waking up). `pam_fprintd`
/// waits 30 seconds for a finger.
const STUMBLE: Duration = Duration::from_secs(5);
/// How long a scan may say nothing at all. The reader's service answers or
/// fails long before (a call on the bus gives up after 25 seconds).
const SILENCE_MAX: Duration = Duration::from_secs(30);
/// How often such a scan is tried again, and after how long: a reader needs
/// a moment after a suspend.
const STUMBLES_MAX: u32 = 3;
const STUMBLE_RETRY: Duration = Duration::from_millis(1500);
/// Scans in a row without a touch or other input before the reader rests
/// (about ten minutes).
const QUIET_SCANS_MAX: u32 = 20;
/// How long a miss stays red.
const MISS_HOLD: Duration = Duration::from_millis(900);
/// A miss is plainly red (OKLCH hue, least chroma, most lightness): themes
/// bend their error colour toward the wallpaper, some as far as orange.
const MISS_HUE: f32 = 25.0;
const MISS_CHROMA: f32 = 0.21;
const MISS_LIGHTNESS: f32 = 0.66;
/// How far the accent fills the fingerprint before the screen opens.
const FILLED: f32 = 0.96;

/// The change between fingerprint and password field.
const VIEW: SpringConfig = SpringConfig::new(300.0, 34.0, 1.0);
/// The liquid running through the ridges: half a second, so unlocking
/// doesn't wait for a show.
const FLOW: SpringConfig = SpringConfig::new(110.0, 21.0, 1.0);

/// The fingerprint's height, logical px on a 1080 px tall screen.
const SIZE: f32 = 84.0;
/// How small it starts when it takes the field's place.
const VIEW_SCALE: f32 = 0.86;
/// From the fingerprint to the line under it, and over a line it stands on
/// (Meridian's horizon).
pub(super) const LINE_GAP: f32 = 10.0;
/// The glow behind a match: its size (of the fingerprint's) and strength.
const GLOW_SIZE: f32 = 1.15;
const GLOW_ALPHA: f32 = 0.34;

/// The switch button, logical px.
const BUTTON_H: f32 = 32.0;
const BUTTON_TEXT: f32 = 13.0;
const BUTTON_PAD: f32 = 14.0;
const BUTTON_ICON: f32 = 16.0;
const BUTTON_ICON_GAP: f32 = 8.0;
/// Its fill at rest and under the pointer.
const BUTTON_ALPHA: (f32, f32) = (0.55, 0.92);
/// How solid it is while a password is checked and it can't be used.
const BUTTON_BUSY: f32 = 0.4;

// The drawing, in a box from -1 to 1.
/// The ridges' core: they loop around it.
const CORE: (f32, f32) = (0.0, -0.08);
const RIDGES: usize = 5;
/// Half the width of the innermost ridge, and from one ridge to the next.
const RIDGE_FIRST: f32 = 0.105;
const RIDGE_STEP: f32 = 0.165;
/// A ridge is a glass tube this wide; what is left between two stays clear.
const RIDGE_WIDTH: f32 = 0.112;
/// The switch button's ridges are plain lines, wide enough for its size.
const ICON_WIDTH: f32 = 0.158;
/// The fingertip the ridges end at: half its width and height.
const TIP: (f32, f32) = (0.82, 1.0);
/// How far the ridges' legs lean toward the left at the bottom.
const LEAN: f32 = 0.24;
/// Points along a whole ridge; enough for round curves at any scale.
const RIDGE_POINTS: f32 = 64.0;
/// Each ridge's pieces (from the inside), as shares of its length, and how
/// late the liquid enters each, as a share of the whole fill: they don't
/// all run in step.
const PIECES: [&[(f32, f32, f32)]; RIDGES] = [
    &[(0.0, 1.0, 0.10)],
    &[(0.0, 0.66, 0.0), (0.75, 1.0, 0.26)],
    &[(0.0, 0.20, 0.20), (0.28, 1.0, 0.05)],
    &[(0.0, 0.57, 0.14), (0.64, 1.0, 0.0)],
    &[(0.0, 0.40, 0.08), (0.48, 1.0, 0.22)],
];
/// The longest of those delays.
const LATEST: f32 = 0.26;

// The glass, as shares of a tube's width.
/// The tube's wall, and how solid it is at the top left and bottom right.
const WALL: f32 = 0.14;
const WALL_ALPHA: (f32, f32) = (0.58, 0.30);
/// The glass between the walls.
const BODY_ALPHA: f32 = 0.20;
/// The light along each tube: its width, its way toward the top left and
/// how bright it is at the top left and bottom right.
const SHINE: f32 = 0.24;
const SHINE_SHIFT: f32 = 0.14;
const SHINE_ALPHA: (f32, f32) = (0.72, 0.16);
/// The liquid's bright front: its length (of a whole ridge) and how much
/// lighter it is.
const FRONT: f32 = 0.10;
const FRONT_LIGHT: f32 = 0.55;
/// It brightens toward its tip in this many steps, each this solid.
const FRONT_STEPS: usize = 5;
const FRONT_ALPHA: f32 = 0.22;
/// Steps of the gradient between its two colours, mixed in OKLCH.
const BLEND_STEPS: usize = 6;

/// What the pointer can click, in logical px of `output`.
#[derive(Clone, Debug, PartialEq)]
struct Hit {
    output: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Hit {
    fn holds(&self, input: &PointerInput) -> bool {
        self.output == input.output && (self.x..self.x + self.w).contains(&input.x) && (self.y..self.y + self.h).contains(&input.y)
    }
}

/// The fingerprint reader and its view. Exists only where the fingerprint
/// service is installed and `lock.biometric_trigger` isn't `off`.
pub(super) struct Finger {
    worker: AuthWorker,
    /// The fingerprint is shown in place of the password field.
    shown: bool,
    /// When the running scan started.
    scan: Option<Instant>,
    /// The running scan reached the reader (PAM asked for a finger).
    ready: bool,
    /// When the running scan last saw a finger it doesn't know.
    missed: Option<Instant>,
    /// The reader hasn't answered on this lock (see [`STUMBLE`]).
    unavailable: bool,
    stumbles: u32,
    quiet: u32,
    /// Out of tries, or failing at once each time: it rests until it is
    /// asked for or the displays wake.
    spent: bool,
    /// The displays are off or the system sleeps: no new scan.
    paused: bool,
    retry_at: Option<Instant>,
    /// A miss is red until then.
    miss_until: Option<Instant>,
    /// The scan is out of tries: the password field comes after the miss.
    give_up: bool,
    /// A match is filling the fingerprint; the screen opens after it.
    matched: bool,
    /// 1 shows the fingerprint, 0 the password field.
    view: SpringValue<f32>,
    fill: SpringValue<f32>,
    miss: SpringValue<f32>,
    heat: SpringValue<f32>,
    button: Option<Hit>,
    hovered: bool,
    /// The pointer moved since the last key.
    pointing: bool,
    /// The preview already showed a miss; its next touch matches.
    demo_missed: bool,
}

impl Finger {
    fn new(worker: AuthWorker) -> Self {
        Self {
            worker,
            shown: false,
            scan: None,
            ready: false,
            missed: None,
            unavailable: false,
            stumbles: 0,
            quiet: 0,
            spent: false,
            paused: false,
            retry_at: None,
            miss_until: None,
            give_up: false,
            matched: false,
            view: SpringValue::new(0.0, VIEW),
            fill: SpringValue::new(0.0, FLOW),
            miss: SpringValue::new(0.0, FLOW),
            heat: SpringValue::new(0.0, FLOW),
            button: None,
            hovered: false,
            pointing: false,
            demo_missed: false,
        }
    }

    fn show(&mut self, shown: bool) {
        self.shown = shown;
        self.view.set_target(if shown { 1.0 } else { 0.0 });
        self.quiet = 0;
        self.give_up = false;
        if shown {
            self.spent = false;
        } else {
            self.miss_until = None;
            self.heat.set_target(0.0);
        }
    }

    /// Starts a scan unless one runs.
    fn start(&mut self, user: &str, demo: bool, now: Instant) {
        self.retry_at = None;
        if demo || self.scan.is_some() {
            return;
        }
        self.ready = false;
        self.missed = None;
        match self.worker.start_passwordless(user) {
            Ok(()) => self.scan = Some(now),
            Err(err) => {
                tracing::error!("lock screen: starting the fingerprint check failed: {err}");
                self.unavailable = true;
                self.show(false);
            }
        }
    }

    fn turn_red(&mut self, now: Instant) {
        self.miss.snap_to(0.0);
        self.miss.set_target(1.0);
        self.heat.snap_to(1.0);
        self.miss_until = Some(now + MISS_HOLD);
    }

    /// The red fades; whether the password field takes over now.
    fn end_miss(&mut self) -> bool {
        self.miss_until = None;
        self.heat.set_target(0.0);
        let gave_up = std::mem::take(&mut self.give_up);
        if gave_up {
            self.show(false);
        }
        gave_up
    }

    /// The scan ended without a match: what comes next.
    fn ended(&mut self, trigger: LockBiometricTrigger, user: &str, now: Instant) {
        let Some(started) = self.scan.take() else { return };
        if self.missed.is_some_and(|at| now.saturating_duration_since(at) < STUMBLE) {
            // It ends right after a miss once the tries are used up; one
            // that waited for another touch ends much later. The button
            // gives new ones.
            self.spent = true;
            if self.miss_until.is_some() { self.give_up = true } else { self.show(false) }
            return;
        }
        if now.saturating_duration_since(started) < STUMBLE {
            self.stumbles += 1;
            if !self.ready {
                self.unavailable = true;
                self.show(false);
            }
            if self.stumbles <= STUMBLES_MAX && !self.paused {
                self.retry_at = Some(now + STUMBLE_RETRY);
            } else if !self.paused {
                self.spent = true;
                self.show(false);
            }
            return;
        }
        self.stumbles = 0;
        self.quiet += 1;
        if trigger != LockBiometricTrigger::Auto {
            // One scan was asked for, not a standing one.
            self.show(false);
        } else if !self.paused && self.quiet < QUIET_SCANS_MAX {
            // Behind the password field too.
            self.start(user, false, now);
        }
    }

    /// The running scan never said anything: gives up on it, until the
    /// displays wake. A late answer is dropped with it.
    fn silent(&mut self) {
        tracing::warn!("lock screen: the fingerprint service doesn't answer; giving up on it");
        self.worker.abandon();
        self.scan = None;
        self.unavailable = true;
        self.show(false);
    }

    /// When the running scan has been silent for too long.
    fn silent_at(&self) -> Option<Instant> {
        self.scan.filter(|_| !self.ready && self.missed.is_none()).map(|started| started + SILENCE_MAX)
    }

    /// Someone is here: a resting reader scans again.
    fn poke(&mut self, trigger: LockBiometricTrigger, user: &str, demo: bool, now: Instant) {
        self.quiet = 0;
        self.paused = false;
        let behind = trigger == LockBiometricTrigger::Auto && !self.spent && !self.unavailable;
        if (self.shown || behind) && self.miss_until.is_none() && self.retry_at.is_none() {
            self.start(user, demo, now);
        }
    }

    /// Whether anything still moves; `still` ends every motion at once.
    pub(super) fn step(&mut self, dt: f32, still: bool) -> bool {
        let mut moving = false;
        for spring in [&mut self.view, &mut self.fill, &mut self.miss, &mut self.heat] {
            if still {
                spring.snap_to_target();
            }
            moving |= spring.step(dt);
        }
        moving
    }

    /// Whether a match has been shown, so that the screen may open.
    pub(super) fn filled(&self) -> bool {
        self.matched && self.fill.value() >= FILLED
    }

    /// The next moment something changes by itself.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.retry_at.into_iter().chain(self.miss_until).chain(self.silent_at()).min()
    }

    /// Holds the fill, a miss's flow and its red at `values` (snapshots).
    #[cfg(test)]
    pub(super) fn pose(&mut self, (fill, miss, heat): (f32, f32, f32)) {
        self.fill.snap_to(fill);
        self.miss.snap_to(miss);
        self.heat.snap_to(heat);
    }

    /// The running scan hasn't said anything yet.
    #[cfg(test)]
    pub(super) fn silent_for_now(&self) -> bool {
        self.silent_at().is_some()
    }

    /// As after a scan that never reached the reader.
    #[cfg(test)]
    pub(super) fn seem_away(&mut self) {
        self.unavailable = true;
        self.show(false);
    }

    pub(super) fn scanning(&self) -> bool {
        self.scan.is_some()
    }
}

impl LockScreen {
    /// Takes the fingerprint reader into use, checked by `worker`. With `auto`
    /// its view is there from the start. `asleep`: the system is about to
    /// suspend, and the first scan waits until it is back.
    pub(super) fn enable_finger(&mut self, worker: AuthWorker, asleep: bool, now: Instant) {
        let trigger = self.look.cfg.biometric_trigger;
        if trigger == LockBiometricTrigger::Off {
            return;
        }
        if !self.demo && self.wake_fd.is_none() {
            self.wake_fd = wake::WakeFd::new();
        }
        let mut finger = Finger::new(worker.waking(self.wake_fd.clone()));
        finger.paused = asleep;
        if trigger == LockBiometricTrigger::Auto {
            finger.show(true);
            finger.view.snap_to_target();
            if !asleep {
                finger.start(&self.user.name, self.demo, now);
            }
        }
        self.finger = Some(finger);
        self.dirty = true;
    }

    /// The fingerprint is shown in place of the password field.
    pub(super) fn finger_shown(&self) -> bool {
        self.finger.as_ref().is_some_and(|f| f.shown)
    }

    /// How far the fingerprint has taken the password field's place, 0–1.
    pub(super) fn finger_view(&self) -> f32 {
        self.finger.as_ref().map_or(0.0, |f| f.view.value().clamp(0.0, 1.0))
    }

    /// The switch button is on the screen (not while PAM asks something).
    fn finger_offered(&self) -> bool {
        self.active_prompt.is_none() && self.finger.as_ref().is_some_and(|f| !f.unavailable)
    }

    /// The line under the waiting fingerprint.
    pub(super) fn finger_hint(&self) -> &'static str {
        match &self.finger {
            Some(f) if !self.demo && f.scan.is_none() && f.retry_at.is_none() && f.miss_until.is_none() && !f.matched => t("Press Enter to scan again"),
            _ => t("Touch the fingerprint reader"),
        }
    }

    /// How visible that line is: it fades as a match fills the fingerprint.
    pub(super) fn finger_waiting(&self) -> f32 {
        self.finger.as_ref().map_or(0.0, |f| 1.0 - f.fill.value().clamp(0.0, 1.0))
    }

    /// Shows the fingerprint and scans, if the reader can be used and the
    /// password isn't being checked.
    pub(super) fn show_finger(&mut self, now: Instant) -> bool {
        if self.phase != Phase::Idle || !self.finger_offered() {
            return false;
        }
        self.clear_password();
        self.note = None;
        self.dirty = true;
        if let Some(finger) = &mut self.finger {
            finger.stumbles = 0;
            finger.paused = false;
            finger.show(true);
            finger.start(&self.user.name, self.demo, now);
        }
        true
    }

    /// Back to the password field. A running scan goes on unseen.
    fn show_password(&mut self) {
        if let Some(finger) = &mut self.finger {
            finger.show(false);
        }
        self.note = None;
        self.dirty = true;
    }

    /// Handles a key for the fingerprint's view; `false` leaves it to the
    /// password field. Typing goes there, first character included.
    pub(super) fn finger_key(&mut self, key: &KeyInput, now: Instant) -> bool {
        let tab = key.keysym == keys::TAB && !key.ctrl && !key.alt;
        if !self.finger_shown() {
            if tab && self.show_finger(now) {
                return true;
            }
            self.finger_poke(now);
            return false;
        }
        if tab {
            self.show_password();
            return true;
        }
        let typed = !key.ctrl && !key.alt && key.utf8.chars().any(|c| !c.is_control());
        match key.keysym {
            keys::ESCAPE if self.demo => self.deadline = Some(now),
            keys::RETURN | keys::KP_ENTER if self.demo => self.demo_touch(now),
            _ if typed => {
                self.show_password();
                self.finger_poke(now);
                return false;
            }
            _ => self.finger_poke(now),
        }
        true
    }

    /// Input arrived: a resting reader scans again.
    pub(super) fn finger_poke(&mut self, now: Instant) {
        let trigger = self.look.cfg.biometric_trigger;
        if self.phase == Phase::Idle
            && let Some(finger) = &mut self.finger
        {
            let was = finger.scanning();
            finger.poke(trigger, &self.user.name, self.demo, now);
            self.dirty |= was != finger.scanning();
        }
    }

    pub(super) fn finger_pointer(&mut self, input: &PointerInput, now: Instant) {
        let Some(finger) = &mut self.finger else { return };
        finger.pointing = input.kind != PointerKind::Left;
        let over = finger.pointing && finger.button.as_ref().is_some_and(|hit| hit.holds(input));
        if finger.hovered != over {
            finger.hovered = over;
            self.dirty = true;
        }
        if input.kind != PointerKind::Pressed || self.phase != Phase::Idle {
            return;
        }
        if over {
            if self.finger_shown() { self.show_password() } else { self.show_finger(now); }
        } else if self.demo && self.finger_shown() {
            self.demo_touch(now);
        }
    }

    /// A key was pressed: the cursor hides until the pointer moves.
    pub(super) fn finger_typing(&mut self) {
        if let Some(finger) = &mut self.finger {
            finger.pointing = false;
            self.dirty |= std::mem::take(&mut finger.hovered);
        }
    }

    pub(super) fn finger_cursor(&self) -> Cursor {
        match &self.finger {
            Some(f) if f.pointing && f.button.is_some() && self.phase == Phase::Idle => if f.hovered { Cursor::Hand } else { Cursor::Arrow },
            _ => Cursor::Hidden,
        }
    }

    /// The preview has no reader: the first touch misses, the next matches.
    fn demo_touch(&mut self, now: Instant) {
        let Some(finger) = &mut self.finger else { return };
        if std::mem::replace(&mut finger.demo_missed, true) {
            self.finger_matched();
        } else {
            finger.turn_red(now);
            self.reject(Note::Error(t("Fingerprint not recognized").into()));
        }
    }

    fn finger_matched(&mut self) {
        self.auth.abandon();
        self.checking_len = 0;
        self.checking_since = None;
        self.finish_attempt(AuthResult { ok: true, error: None, messages: Vec::new() });
        if let Some(finger) = &mut self.finger
            && finger.shown
        {
            // The screen opens once the fingerprint is full (see `update`).
            self.exit.set_target(0.0);
            finger.matched = true;
            finger.miss_until = None;
            finger.heat.set_target(0.0);
            finger.fill.set_target(1.0);
        }
        self.dirty = true;
    }

    /// Displays and suspend: no scan starts while nobody can see the screen,
    /// and the fingerprint is back, scanning, when it can be seen again.
    ///
    /// Whether the password's own service should run its scan on this wake
    /// instead: the reader isn't there, and `on-wake` asks for one.
    pub(super) fn finger_wake(&mut self, event: wake::WakeEvent, now: Instant) -> bool {
        let trigger = self.look.cfg.biometric_trigger;
        let fire = self.wake.on_event(event, now);
        let Some(finger) = &mut self.finger else { return false };
        if matches!(event, wake::WakeEvent::Suspend | wake::WakeEvent::DisplayOff) {
            finger.paused = true;
            // Nor a retry: waking starts anew.
            finger.retry_at = None;
            return false;
        }
        let instead = finger.unavailable && trigger.allows_wake() && fire;
        finger.paused = false;
        finger.quiet = 0;
        finger.stumbles = 0;
        if !(trigger == LockBiometricTrigger::Auto || trigger == LockBiometricTrigger::OnWake && fire) {
            return false;
        }
        // Typing always wins.
        if self.phase != Phase::Idle || self.active_prompt.is_some() || !self.password.is_empty() {
            return false;
        }
        if !self.show_finger(now)
            && let Some(finger) = &mut self.finger
        {
            // It didn't answer before; maybe now. It shows itself if so.
            finger.start(&self.user.name, self.demo, now);
        }
        instead
    }

    /// The reader's own service can be used, so the password's needn't scan.
    pub(super) fn finger_ready(&self) -> bool {
        self.finger.as_ref().is_some_and(|f| !f.unavailable)
    }

    /// Follows the scan: takes its messages and its end, starts the next one.
    pub(super) fn update_finger(&mut self, now: Instant) {
        if self.phase == Phase::Unlocking {
            return;
        }
        let trigger = self.look.cfg.biometric_trigger;
        while let Some(finger) = self.finger.as_mut().filter(|f| f.scanning()) {
            match finger.worker.poll() {
                AuthPoll::Pending => break,
                AuthPoll::Event(AuthEvent::Message { is_error: false, .. }) => {
                    // The reader asks for a finger. Some then fail at once
                    // all the same, so this alone forgives no stumble.
                    finger.ready = true;
                    // With the displays off, waking shows it.
                    if std::mem::take(&mut finger.unavailable) && !finger.paused && trigger == LockBiometricTrigger::Auto && self.password.is_empty() {
                        self.show_finger(now);
                    }
                }
                AuthPoll::Event(AuthEvent::Message { text, .. }) => {
                    finger.missed = Some(now);
                    finger.stumbles = 0;
                    finger.quiet = 0;
                    if finger.shown {
                        finger.turn_red(now);
                        self.reject(Note::Error(text));
                    }
                }
                AuthPoll::Event(AuthEvent::Done(result)) if result.ok => {
                    finger.scan = None;
                    self.finger_matched();
                    return;
                }
                AuthPoll::Event(AuthEvent::Prompt(_)) => {
                    // This service has nothing to ask: a password typed here
                    // would go to the wrong place.
                    tracing::warn!("lock screen: the fingerprint service asked a question; giving up on it");
                    finger.worker.abandon();
                    finger.scan = None;
                    finger.unavailable = true;
                    finger.show(false);
                }
                AuthPoll::Event(AuthEvent::Done(_)) | AuthPoll::Lost => {
                    finger.ended(trigger, &self.user.name, now);
                }
            }
            self.dirty = true;
        }
        let Some(finger) = &mut self.finger else { return };
        if finger.silent_at().is_some_and(|at| now >= at) {
            finger.silent();
            self.dirty = true;
        }
        if finger.miss_until.is_some_and(|at| now >= at) {
            if !finger.end_miss() {
                self.note = None;
            }
            self.dirty = true;
        }
        if finger.retry_at.is_some_and(|at| now >= at) {
            finger.start(&self.user.name, self.demo, now);
            self.dirty = true;
        }
    }

    /// The colour of an error under the field: a miss's red with the
    /// fingerprint, the theme's own with the password.
    pub(super) fn error_ink(&self, p: &MandaraPalette) -> Color {
        if self.finger_shown() { miss_red(p) } else { p.urgent_coral }
    }

    /// The fingerprint's height at `unit` physical px per reference px.
    pub(super) fn finger_size(unit: f32) -> f32 {
        SIZE * unit
    }

    /// Paints the fingerprint centred on `(cx, cy)`: tubes of glass, and the
    /// liquid that runs through them.
    pub(super) fn draw_finger(&self, pm: &mut PixmapMut<'_>, (cx, cy): (f32, f32), unit: f32, p: &MandaraPalette, alpha: f32) {
        let Some(f) = &self.finger else { return };
        let view = f.view.value().clamp(0.0, 1.0);
        let alpha = alpha * view;
        if alpha <= 0.0 {
            return;
        }
        let half = SIZE * unit / 2.0 * (VIEW_SCALE + (1.0 - VIEW_SCALE) * view);
        let fill = f.fill.value().clamp(0.0, 1.0);
        if fill > 0.0 {
            paint::glow(pm, cx, cy, half * 2.0 * GLOW_SIZE, paint::skia(p.primary_glow, GLOW_ALPHA * fill * alpha));
        }
        // On a layer of its own: the walls are cut out of solid ridges, and
        // the whole fades as one.
        let reach = half * (1.0 + RIDGE_WIDTH);
        let (left, top) = ((cx - reach).floor(), (cy - reach).floor());
        let side = (2.0 * reach).ceil() as u32 + 1;
        let (Some(path), Some(mut layer)) = (ridges(), Pixmap::new(side, side)) else { return };
        let place = Transform::from_row(half, 0.0, 0.0, half, cx - left, cy - top);
        let mut layer_mut = layer.as_mut();
        let pm_layer = &mut layer_mut;
        let inner = super::round_stroke(RIDGE_WIDTH * (1.0 - 2.0 * WALL));
        pm_layer.stroke_path(path, &across(p.on_surface, WALL_ALPHA), &super::round_stroke(RIDGE_WIDTH), place, None);
        let cut = tiny_skia::Paint { blend_mode: BlendMode::Clear, ..paint::solid(p.on_surface, 1.0) };
        pm_layer.stroke_path(path, &cut, &inner, place, None);
        pm_layer.stroke_path(path, &paint::solid(p.on_surface, BODY_ALPHA), &inner, place, None);

        let heat = f.heat.value().clamp(0.0, 1.0);
        if heat > 0.0 {
            let red = miss_red(p);
            pour(pm_layer, f.miss.value(), (red, red), heat, place);
        }
        if fill > 0.0 {
            pour(pm_layer, fill, (p.tertiary, p.primary), 1.0, place);
        }
        let shift = -SHINE_SHIFT * RIDGE_WIDTH;
        pm_layer.stroke_path(path, &across(Color::oklch(1.0, 0.0, 0.0), SHINE_ALPHA), &super::round_stroke(RIDGE_WIDTH * SHINE), place.pre_translate(shift, shift), None);
        pm.draw_pixmap(left as i32, top as i32, layer.as_ref(), &PixmapPaint { opacity: alpha.clamp(0.0, 1.0), ..Default::default() }, Transform::identity(), None);
    }

    /// The button under the field: the other way to unlock.
    pub(super) fn draw_finger_button(&mut self, info: &SurfaceInfo, pm: &mut PixmapMut<'_>, (cx, y): (f32, f32), p: &MandaraPalette, alpha: f32) {
        let offered = self.finger_offered() && self.phase != Phase::Unlocking;
        let (shown, busy) = (self.finger_shown(), self.phase != Phase::Idle);
        let Some(finger) = &mut self.finger else { return };
        finger.button = None;
        if !offered {
            return;
        }
        let s = info.scale;
        let hovered = finger.hovered && !busy;
        let label = if shown { t("Use password") } else { t("Use fingerprint") };
        let font = Font { family: &self.fonts.ui, size: BUTTON_TEXT * s, weight: 500, tabular: false, tracking: 0.0 };
        let (tw, th) = self.text.measure(label, &font);
        let (icon, gap, pad, h) = (BUTTON_ICON * s, BUTTON_ICON_GAP * s, BUTTON_PAD * s, BUTTON_H * s);
        let w = tw + icon + gap + 2.0 * pad;
        let x = cx - w / 2.0;
        let alpha = if busy { alpha * BUTTON_BUSY } else { alpha };
        let pill = paint::rounded_rect(x, y, w, h, h / 2.0);
        paint::fill(pm, &pill, &paint::solid(p.surface_container_high, if hovered { BUTTON_ALPHA.1 } else { BUTTON_ALPHA.0 } * alpha));
        paint::glass_rim(pm, &pill, x, y, w, h, p.specular_rim_light, p.specular_rim_shadow, alpha, s);
        let (icon_x, text_x) = if self.rtl { (x + w - pad - icon / 2.0, x + pad) } else { (x + pad + icon / 2.0, x + pad + icon + gap) };
        let cy = y + h / 2.0;
        if shown {
            super::draw_padlock(pm, icon_x, cy, icon * 0.42, p.on_surface, alpha, s * 0.8);
        } else if let Some(path) = small_ridges() {
            let half = icon / 2.0;
            pm.stroke_path(path, &paint::solid(p.on_surface, alpha), &super::round_stroke(ICON_WIDTH), Transform::from_row(half, 0.0, 0.0, half, icon_x, cy), None);
        }
        self.text.draw(pm, label, &font, text_x, cy - th / 2.0, p.on_surface, alpha);
        if !busy && let Some(finger) = &mut self.finger {
            finger.button = Some(Hit { output: info.output.clone(), x: x / s, y: y / s, w: w / s, h: h / s });
        }
    }
}

/// The theme's error colour as a clear red.
fn miss_red(p: &MandaraPalette) -> Color {
    let error = p.urgent_coral;
    Color::oklch(error.lightness().min(MISS_LIGHTNESS), error.chroma().max(MISS_CHROMA), MISS_HUE)
}

/// The point `t` (0–1) of the way along ridge `ix`: up the left leg, around
/// the core and down the right one.
fn ridge_point(ix: usize, t: f32) -> (f32, f32) {
    let r = RIDGE_FIRST + ix as f32 * RIDGE_STEP;
    // The legs reach down to the fingertip's outline.
    let inside = (1.0 - (r / TIP.0).powi(2)).max(0.0).sqrt();
    let leg = (TIP.1 * inside - CORE.1).max(0.0);
    let (rx, ry) = (r, r * (TIP.1 + CORE.1) / TIP.0);
    let arc = std::f32::consts::PI * (rx + ry) / 2.0;
    let along = t * (2.0 * leg + arc);
    let (x, y) = if along < leg {
        (-rx, leg - along)
    } else if along < leg + arc {
        let a = std::f32::consts::PI * (1.0 - (along - leg) / arc);
        (rx * a.cos(), -ry * a.sin())
    } else {
        (rx, along - leg - arc)
    };
    let down = y.max(0.0);
    (CORE.0 + x - LEAN * down * down, CORE.1 + y)
}

/// Adds the part of ridge `ix` between `from` and `to` (shares of its
/// length) to `pb`.
fn trace(pb: &mut PathBuilder, ix: usize, from: f32, to: f32) {
    let steps = ((to - from) * RIDGE_POINTS).ceil().max(1.0) as usize;
    for i in 0..=steps {
        let (x, y) = ridge_point(ix, from + (to - from) * i as f32 / steps as f32);
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
}

/// Every ridge of the fingerprint.
fn ridges() -> Option<&'static Path> {
    static PATH: OnceLock<Option<Path>> = OnceLock::new();
    PATH.get_or_init(|| {
        let mut pb = PathBuilder::new();
        for (ix, pieces) in PIECES.iter().enumerate() {
            for &(from, to, _) in *pieces {
                trace(&mut pb, ix, from, to);
            }
        }
        pb.finish()
    })
    .as_ref()
}

/// Every other ridge, unbroken: what stays readable at an icon's size.
fn small_ridges() -> Option<&'static Path> {
    static PATH: OnceLock<Option<Path>> = OnceLock::new();
    PATH.get_or_init(|| {
        let mut pb = PathBuilder::new();
        for ix in (0..RIDGES).step_by(2) {
            trace(&mut pb, ix, 0.0, 1.0);
        }
        pb.finish()
    })
    .as_ref()
}

/// How far the liquid stands in a piece it enters `late`, 0–1, when the
/// whole fingerprint is filled to `fill`. Every piece is full at [`FILLED`].
fn level(fill: f32, late: f32) -> f32 {
    ((fill / FILLED - late) / (1.0 - LATEST)).clamp(0.0, 1.0)
}

/// Runs liquid through every piece from its first end, `colors` from the top
/// of the fingerprint to its bottom, with a brighter front while it moves.
fn pour(pm: &mut PixmapMut<'_>, fill: f32, colors: (Color, Color), alpha: f32, place: Transform) {
    let mut body = PathBuilder::new();
    let mut front: [PathBuilder; FRONT_STEPS] = std::array::from_fn(|_| PathBuilder::new());
    for (ix, pieces) in PIECES.iter().enumerate() {
        for &(from, to, late) in *pieces {
            let level = level(fill, late);
            if level <= 0.0 {
                continue;
            }
            let head = from + (to - from) * level;
            trace(&mut body, ix, from, head);
            if level < 1.0 {
                for (step, pb) in front.iter_mut().enumerate() {
                    let length = FRONT * (step + 1) as f32 / FRONT_STEPS as f32;
                    trace(pb, ix, (head - length).max(from), head);
                }
            }
        }
    }
    let width = RIDGE_WIDTH * (1.0 - WALL);
    if let Some(path) = body.finish() {
        pm.stroke_path(&path, &down(colors, alpha), &super::round_stroke(width), place, None);
    }
    let white = Color::oklch(1.0, 0.0, 0.0);
    let light = down((colors.0.mix(white, FRONT_LIGHT), colors.1.mix(white, FRONT_LIGHT)), alpha * FRONT_ALPHA);
    for path in front.into_iter().filter_map(PathBuilder::finish) {
        pm.stroke_path(&path, &light, &super::round_stroke(width), place, None);
    }
}

/// `color` from the top left to the bottom right of the drawing.
fn across(color: Color, (from, to): (f32, f32)) -> tiny_skia::Paint<'static> {
    paint::linear((-TIP.0, -TIP.1), (TIP.0, TIP.1), paint::skia(color, from), paint::skia(color, to))
}

/// Two colours from the drawing's top to its bottom, mixed in OKLCH.
fn down((from, to): (Color, Color), alpha: f32) -> tiny_skia::Paint<'static> {
    let stops = (0..=BLEND_STEPS)
        .map(|i| {
            let at = i as f32 / BLEND_STEPS as f32;
            GradientStop::new(at, paint::skia(from.mix(to, at), alpha))
        })
        .collect();
    let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
    match LinearGradient::new(Point::from_xy(0.0, -TIP.1), Point::from_xy(0.0, TIP.1), stops, SpreadMode::Pad, Transform::identity()) {
        Some(shader) => paint.shader = shader,
        None => paint.set_color(paint::skia(from, alpha)),
    }
    paint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tube_is_empty_before_a_match_and_full_when_the_screen_opens() {
        for &(from, to, late) in PIECES.iter().copied().flatten() {
            assert!(from < to && (0.0..=LATEST).contains(&late));
            assert_eq!(level(0.0, late), 0.0);
            assert_eq!(level(FILLED, late), 1.0);
        }
    }
}
