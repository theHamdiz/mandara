//! Glue between the alert settings and the services: pushes
//! `[notifications]` / `[audio]` / `[media]` into their actors, runs the
//! privacy monitor (`[privacy]`) and automatic do not disturb (screen
//! sharing, fullscreen), and plays shell event sounds (`[sounds]`) for
//! notifications, volume changes, the charger, drives, locking and the
//! session's login (do not disturb silences the ones that come unasked).
//! Also raises the matching on-screen displays (do not disturb, power
//! profile, now playing, privacy).

use gpui::{App, AppContext as _, Entity, Global};
use mandara_config::ShellConfig;
use mandara_i18n::{t, tf};
use mandara_services::notifications::{AutoDnd, AutoWish};
use mandara_services::privacy::{PrivacyMonitor, PrivacyState};
use mandara_services::sounds::{self, SoundEvent};
use mandara_services::system_events::{self, SystemEvent};
use mandara_services::{NotificationCommand, PlaybackStatus, Urgency};

use crate::hub::hub;
use crate::osd::{self, OsdEvent};
use crate::state::config;

/// Marker in `$XDG_RUNTIME_DIR`: the login sound already played this session.
const LOGIN_MARKER: &str = "mandara-login-sound";
/// Names shown in privacy summaries before "+N".
const SUMMARY_NAMES: usize = 2;

/// Live privacy indicators (a global entity the bar chip observes).
pub struct Privacy {
    pub state: PrivacyState,
    monitor: Option<PrivacyMonitor>,
    /// Advances whenever the monitor starts or stops: a receiver applies
    /// states only while its monitor's generation is current, so a
    /// replaced monitor's late states (its watchers wind down in seconds)
    /// never overwrite the indicators or raise a false "released" notice.
    generation: u64,
    /// Screen sharing shows (`Watch::screen_shown`); otherwise the screen
    /// is watched only for do not disturb, which stays silent.
    screen_shown: bool,
    /// The microphone and the camera are watched for the indicators now
    /// (`[microphone, camera]`).
    devices_watched: [bool; 2],
}

/// One notice: `(icon, started, apps)`.
type Notice = (&'static str, bool, String);

impl Privacy {
    /// What the chip, the panel, `privacy status` and the notices show: a
    /// screen watched only for do not disturb is left out.
    fn shown(&self) -> PrivacyState {
        let mut state = self.state.clone();
        if !self.screen_shown {
            state.screen_share.clear();
        }
        state
    }

    /// Applies `state` from the monitor of `generation`, returning the
    /// previous state; `None` (nothing changes) for a replaced monitor's.
    fn accept(&mut self, generation: u64, state: PrivacyState) -> Option<PrivacyState> {
        (self.generation == generation).then(|| std::mem::replace(&mut self.state, state))
    }

    /// Do not disturb's view: any share, also one the indicators hide (an
    /// app on the "Never report" list, or a screen watched only for it).
    fn sharing_for_dnd(&self) -> bool {
        self.state.screen_in_use
    }

    /// Follows a configuration change: whether the screen shows, and
    /// whether the microphone and camera are watched. Returns whether
    /// what shows changed, and the notices to raise. Revealing a share
    /// that is already running announces it, so its "stopped" notice later
    /// has a start. Hiding one raises nothing: the share may well still
    /// run, and only its watcher can say it ended.
    fn reconfigure(&mut self, screen_shown: bool, devices_watched: [bool; 2]) -> (bool, Vec<Notice>) {
        let before = self.shown();
        self.screen_shown = screen_shown;
        self.devices_watched = devices_watched;
        let after = self.shown();
        (before != after, notices(&before, &after, [false; 3]))
    }

    /// Applies `state` from the monitor of `generation` (`None` for a
    /// replaced monitor's), returning the notices to raise and whether
    /// the screen's use for do not disturb changed.
    fn receive(&mut self, generation: u64, state: PrivacyState) -> Option<(Vec<Notice>, bool)> {
        let before = self.shown();
        let prev = self.accept(generation, state)?;
        Some((notices(&before, &self.shown(), self.released()), prev.screen_in_use != self.state.screen_in_use))
    }

    /// Per list (`[microphone, camera, screen]`), whether one emptied now
    /// means its watcher saw the use end. A device that is no longer
    /// watched (or a screen no longer shown) had its list withdrawn by a
    /// configuration change: it raises no "released" or "stopped" notice.
    fn released(&self) -> [bool; 3] {
        let [microphone, camera] = self.devices_watched;
        [microphone, camera, self.screen_shown]
    }
}

/// The notices between two shown states: one for each device that started
/// being used, and for each that stopped where `released` (per list, see
/// [`Privacy::released`]) says its end was seen.
fn notices(before: &PrivacyState, after: &PrivacyState, released: [bool; 3]) -> Vec<Notice> {
    let mut out = Vec::new();
    let lists = [("mic", &before.microphone, &after.microphone), ("camera", &before.camera, &after.camera), ("monitor", &before.screen_share, &after.screen_share)];
    for ((icon, before, after), released) in lists.into_iter().zip(released) {
        match (before.is_empty(), after.is_empty()) {
            (true, false) => out.push((icon, true, names(after))),
            (false, true) if released => out.push((icon, false, names(before))),
            _ => {}
        }
    }
    out
}

#[derive(Clone)]
struct GlobalPrivacy(Entity<Privacy>);
impl Global for GlobalPrivacy {}

pub fn privacy_entity(cx: &App) -> Option<Entity<Privacy>> {
    cx.try_global::<GlobalPrivacy>().map(|g| g.0.clone())
}

/// The current indicators (empty when the monitor is off).
pub fn privacy_state(cx: &App) -> PrivacyState {
    privacy_entity(cx).map(|p| p.read(cx).shown()).unwrap_or_default()
}

/// An app shares the screen, as far as the monitor knows (also when only
/// do not disturb watches it).
fn screen_shared(cx: &App) -> bool {
    privacy_entity(cx).is_some_and(|p| p.read(cx).sharing_for_dnd())
}

/// "Firefox, OBS +1" for a list of app names.
fn names(apps: &[mandara_services::privacy::AppUse]) -> String {
    let mut s: Vec<&str> = apps.iter().take(SUMMARY_NAMES).map(|a| a.name.as_str()).collect::<Vec<_>>();
    s.dedup();
    let more = apps.len().saturating_sub(SUMMARY_NAMES);
    if more > 0 { format!("{} +{more}", s.join(", ")) } else { s.join(", ") }
}

/// One line naming who uses what.
pub fn privacy_summary(st: &PrivacyState) -> String {
    let mut parts = Vec::new();
    if !st.microphone.is_empty() {
        parts.push(tf("Microphone: {apps}", &[("apps", &names(&st.microphone))]));
    }
    if !st.camera.is_empty() {
        parts.push(tf("Camera: {apps}", &[("apps", &names(&st.camera))]));
    }
    if !st.screen_share.is_empty() {
        parts.push(tf("Screen: {apps}", &[("apps", &names(&st.screen_share))]));
    }
    if parts.is_empty() { t("Nothing is using your microphone, camera or screen").to_string() } else { parts.join(" · ") }
}

/// Plays `event` when sounds and that event are on and do not disturb
/// allows it, staying quiet while media plays if asked to.
pub fn play_sound(event: SoundEvent, cx: &mut App) {
    let cfg = config(cx).read(cx).get().sounds.clone();
    if !event.allowed(&cfg, dnd_on(cx)) {
        return;
    }
    play_unchecked(event, cfg, cx);
}

/// Whether do not disturb is on (by hand, on a schedule or automatically).
fn dnd_on(cx: &App) -> bool {
    hub(cx).read(cx).notifications.quiet()
}

/// The sound for a notification: an app's own sound (`sound-name` hint)
/// follows the toggle of the notification's urgency, as its default sound
/// would (a critical alert with its own sound used to need the plain
/// "Notifications" toggle). `None` when that toggle is off.
fn notification_sound(urgency: Urgency, hint: Option<String>, cfg: &mandara_config::alerts::SoundsConfig) -> Option<SoundEvent> {
    let base = match urgency {
        Urgency::Low => SoundEvent::NotificationLow,
        Urgency::Normal => SoundEvent::Notification,
        Urgency::Critical => SoundEvent::NotificationCritical,
    };
    base.enabled_in(cfg).then(|| hint.map(SoundEvent::Named).unwrap_or(base))
}

/// Plays `event` once its own toggle was checked: the master switch,
/// "Quiet while media plays" and the volume still apply.
fn play_unchecked(event: SoundEvent, mut cfg: mandara_config::alerts::SoundsConfig, cx: &mut App) {
    if !cfg.enabled {
        return;
    }
    // `sounds::play` re-checks the event's toggle; it was checked already.
    cfg.notification = true;
    let playing = hub(cx).read(cx).media.as_ref().is_some_and(|m| m.status == PlaybackStatus::Playing);
    if cfg.mute_while_media && playing {
        return;
    }
    // Decoding and the first upload touch the disk: off the UI thread.
    cx.background_executor()
        .spawn(async move {
            sounds::play(&event, &cfg);
        })
        .detach();
}

/// Decides now (on the UI thread) whether `event` should sound, and
/// returns a closure that plays it later from any thread — for work that
/// finishes off the UI thread, like saving a screenshot.
pub fn deferred_sound(event: SoundEvent, cx: &App) -> impl FnOnce() + Send + 'static {
    let cfg = config(cx).read(cx).get().sounds.clone();
    let playing = hub(cx).read(cx).media.as_ref().is_some_and(|m| m.status == PlaybackStatus::Playing);
    let allowed = event.allowed(&cfg, dnd_on(cx)) && !(cfg.mute_while_media && playing);
    move || {
        if allowed {
            sounds::play(&event, &cfg);
        }
    }
}

fn notify_service(command: NotificationCommand, cx: &mut App) {
    crate::plugins::notifications::send(cx, command);
}

/// Applies the parts of the config the services own.
fn apply(cfg: &ShellConfig, prev: Option<&ShellConfig>, cx: &mut App) {
    if prev.is_none_or(|p| p.notifications != cfg.notifications) {
        notify_service(NotificationCommand::Configure(Box::new(cfg.notifications.clone())), cx);
    }
    if prev.is_none_or(|p| p.audio != cfg.audio) {
        mandara_services::audio::set_volume_limit(cfg.audio.volume_limit());
        let routes = mandara_services::audio::route_streams(cfg.audio.routes.clone());
        cx.set_global(Routes(routes.map(std::rc::Rc::new)));
    }
    if prev.is_none_or(|p| p.media != cfg.media) {
        mandara_services::mpris::configure(&cfg.media);
        if let Some(media) = hub(cx).read(cx).media_service.clone() {
            media.send(mandara_services::MediaCommand::Refresh);
        }
    }
    let presentation = |c: &ShellConfig| c.plugins.settings.get(crate::plugins::presentation::ID).cloned();
    if prev.is_none_or(|p| {
        p.privacy != cfg.privacy
            || p.plugins.disabled != cfg.plugins.disabled
            || p.plugins.enabled != cfg.plugins.enabled
            || p.plugins.removed != cfg.plugins.removed
            || presentation(p) != presentation(cfg)
            || p.notifications.dnd_screen_share != cfg.notifications.dnd_screen_share
            || p.notifications.dnd_watch_screen_share != cfg.notifications.dnd_watch_screen_share
    }) {
        configure_privacy(cfg, cx);
    }
    // Automatic do not disturb follows its switches too.
    if prev.is_none_or(|p| p.notifications.dnd_fullscreen != cfg.notifications.dnd_fullscreen || p.notifications.dnd_screen_share != cfg.notifications.dnd_screen_share) {
        sync_auto_dnd(cx);
    }
}

/// Keeps the audio route watcher alive while routes exist.
struct Routes(#[allow(dead_code)] Option<std::rc::Rc<mandara_services::audio::RouteWatcher>>);
impl Global for Routes {}

fn configure_privacy(cfg: &ShellConfig, cx: &mut App) {
    let Some(entity) = privacy_entity(cx) else { return };
    // Privacy center owns the watching; the indicators plugin shows it.
    // Presentation mode and do not disturb can follow screen sharing on
    // their own: then the screen is watched even with both off.
    let indicators_on = crate::plugins::privacy_center::monitor_allowed(cx.try_global::<mandara_plugins::PluginRegistry>(), &cfg.plugins);
    let presenting = crate::plugins::presentation::watches_screen_share(cfg, cx);
    let watch = crate::plugins::privacy_center::Watch::of(indicators_on, presenting, cfg);
    let monitor = watch.monitor(&cfg.privacy);
    let want = monitor.is_some();
    let devices = watch.devices_watched(&cfg.privacy);
    let mut shown = None;
    let start = entity.update(cx, |p, _| {
        let reconfigured = p.reconfigure(watch.screen_shown(&cfg.privacy), devices);
        match (&mut p.monitor, monitor) {
            (Some(m), Some(monitor)) => {
                // Still watching: only the screen can have appeared or
                // gone (the devices' own changes arrive as states).
                shown = Some(reconfigured);
                m.configure(&monitor);
                None
            }
            (None, Some(monitor)) => {
                let m = PrivacyMonitor::new(&monitor);
                let rx = m.updates.clone();
                p.monitor = Some(m);
                p.generation = p.generation.wrapping_add(1);
                Some((rx, p.generation))
            }
            (_, None) => {
                // Dropping it closes its channel; its receiver's
                // generation is now stale.
                p.monitor = None;
                p.generation = p.generation.wrapping_add(1);
                p.state = PrivacyState::default();
                None
            }
        }
    });
    if let Some((changed, notices)) = shown
        && changed
    {
        entity.update(cx, |_, cx| cx.notify());
        show_notices(notices, cx);
        hub(cx).update(cx, |hub, cx| {
            hub.mark_changed(crate::hub::Domains::PRIVACY);
            cx.notify();
        });
    }
    if !want {
        entity.update(cx, |_, cx| cx.notify());
        sync_auto_dnd(cx);
    }
    if let Some((rx, generation)) = start {
        let weak = entity.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(mut state) = rx.recv().await {
                while let Ok(newer) = rx.try_recv() {
                    state = newer;
                }
                let alive = cx.update(|cx| {
                    let Some(entity) = weak.upgrade() else { return false };
                    // A replaced monitor's receiver stops here.
                    let Some((notices, screen_moved)) = entity.update(cx, |p, cx| {
                        let received = p.receive(generation, std::mem::take(&mut state))?;
                        cx.notify();
                        Some(received)
                    }) else {
                        return false;
                    };
                    if screen_moved {
                        sync_auto_dnd(cx);
                    }
                    show_notices(notices, cx);
                    // Plugin views (the bar chip) re-render on hub changes.
                    hub(cx).update(cx, |hub, cx| {
                        hub.mark_changed(crate::hub::Domains::PRIVACY);
                        cx.notify();
                    });
                    true
                });
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }
}

/// OSDs for what started or stopped being shown (a screen watched only
/// for do not disturb is never shown, so it raises none).
fn show_notices(notices: Vec<Notice>, cx: &mut App) {
    for (icon, started, apps) in notices {
        let title = match (icon, started) {
            ("mic", true) => t("Microphone in use"),
            ("mic", false) => t("Microphone released"),
            ("camera", true) => t("Camera in use"),
            ("camera", false) => t("Camera released"),
            (_, true) => t("Screen sharing"),
            (_, false) => t("Screen sharing stopped"),
        };
        osd::show(OsdEvent::privacy(icon, title.to_string(), started, &apps), cx);
    }
}

/// Screen sharing (the privacy monitor or Mandara's own recorder) and a
/// focused fullscreen window switch automatic do not disturb.
fn sync_auto_dnd(cx: &mut App) {
    let cfg = config(cx).read(cx).get().notifications.clone();
    let sharing = screen_shared(cx) || crate::recorder::is_recording(cx);
    let fullscreen = hub(cx).read(cx).focused.as_ref().is_some_and(|c| c.fullscreen);
    for (i, on) in auto_dnd(&cfg, sharing, fullscreen).into_iter().enumerate() {
        update_auto(i, |r| r.want(on), cx);
    }
}

/// Whether sharing (one the shell knows of: Mandara's recorder, or a share
/// the privacy monitor watches) and a fullscreen window want do not
/// disturb. "Watch for screen sharing" only decides what is watched.
fn auto_dnd(cfg: &mandara_config::alerts::NotificationsConfig, sharing: bool, fullscreen: bool) -> [bool; 2] {
    [cfg.dnd_screen_share && sharing, cfg.dnd_fullscreen && fullscreen]
}

/// The automatic do-not-disturb reasons the shell decides (quiet hours are
/// the service's own), indexing `AutoDndSync`.
const SHELL_AUTO: [AutoDnd; 2] = [AutoDnd::ScreenShare, AutoDnd::Fullscreen];
/// A failed send is retried after this, doubling up to `AUTO_RETRY_MAX`.
const AUTO_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(1);
const AUTO_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// One automatic do-not-disturb reason, kept where the shell wants it. The
/// notification service owns the applied state, so the shell sends one
/// command at a time and learns where it stands from that command's answer
/// (or, with none out, the service's snapshot); whatever still differs from
/// the latest wish is sent again. The command carries the shared
/// [`AutoWish`], so the service applies the wish current when it runs it,
/// not a value that went stale in its queue. A share that starts and stops
/// before the first answer can't leave do not disturb stuck either way,
/// and a failed send is retried with a growing delay until one gets
/// through.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct AutoReason {
    want: bool,
    /// What the service applied, as far as known.
    applied: Option<bool>,
    /// The value of the command on its way.
    sending: Option<bool>,
    /// Sends that failed in a row.
    failures: u32,
    /// A failed send waits for its retry; the retry sends the latest wish.
    waiting: bool,
}

/// What follows an answer.
#[derive(Debug, PartialEq)]
enum AutoStep {
    Send(bool),
    /// Send again after this long (unless a newer wish or snapshot comes first).
    Retry(std::time::Duration),
    Idle,
}

impl AutoReason {
    /// The value to send now, if any.
    fn next(&mut self) -> Option<bool> {
        if self.applied == Some(self.want) {
            // Nothing pending: no retry either, and the next failure starts
            // its backoff afresh.
            self.waiting = false;
            self.failures = 0;
        }
        if self.sending.is_none() && !self.waiting && self.applied != Some(self.want) {
            self.sending = Some(self.want);
            return Some(self.want);
        }
        None
    }

    /// A new wish; sent at once unless a command is on its way or a retry
    /// waits (which then sends this one instead).
    fn want(&mut self, on: bool) -> Option<bool> {
        self.want = on;
        self.next()
    }

    /// The service answered the command on its way: `Some(on)` it applied
    /// `on` (the wish current when it ran the command, which can be newer
    /// than the one sent), `None` it failed.
    fn answered(&mut self, applied: Option<bool>) -> AutoStep {
        self.sending = None;
        if let Some(on) = applied {
            self.applied = Some(on);
            self.failures = 0;
            return self.next().map_or(AutoStep::Idle, AutoStep::Send);
        }
        self.applied = None;
        self.failures = self.failures.saturating_add(1);
        self.waiting = true;
        AutoStep::Retry(self.backoff())
    }

    /// 1 s, 2 s, 4 s … up to 30 s.
    fn backoff(&self) -> std::time::Duration {
        let doublings = self.failures.saturating_sub(1).min(16);
        AUTO_RETRY_FIRST.saturating_mul(1 << doublings).min(AUTO_RETRY_MAX)
    }

    /// The retry delay passed.
    fn retry(&mut self) -> Option<bool> {
        self.waiting = false;
        self.next()
    }

    /// The service's snapshot; ignored while a command is on its way (the
    /// snapshot may predate it).
    fn observed(&mut self, applied: bool) -> Option<bool> {
        if self.sending.is_some() {
            return None;
        }
        self.applied = Some(applied);
        self.next()
    }
}

#[derive(Default)]
struct AutoDndSync {
    reasons: [AutoReason; 2],
    /// Each reason's latest wish, shared with the commands on their way.
    wishes: [AutoWish; 2],
    /// A reason's retry timer; it exists only between a failed send and
    /// its retry (a newer wish or snapshot drops it).
    retry: [Option<gpui::Task<()>>; 2],
}
impl Global for AutoDndSync {}

impl AutoDndSync {
    /// Runs `f` on reason `i` and keeps its shared wish current (also while
    /// a command is on its way: that command then applies it). Returns
    /// whether to send.
    fn update(&mut self, i: usize, f: impl FnOnce(&mut AutoReason) -> Option<bool>) -> bool {
        let send = f(&mut self.reasons[i]);
        self.wishes[i].set(self.reasons[i].want);
        if !self.reasons[i].waiting {
            self.retry[i] = None;
        }
        send.is_some()
    }
}

/// Runs `f` on reason `i`, then sends what it asks for. A retry timer
/// outlives it only while the reason still waits for one.
fn update_auto(i: usize, f: impl FnOnce(&mut AutoReason) -> Option<bool>, cx: &mut App) {
    if cx.default_global::<AutoDndSync>().update(i, f) {
        send_auto(i, cx);
    }
}

/// Sends reason `i`'s command; it carries the shared wish, not a value.
fn send_auto(i: usize, cx: &mut App) {
    let Some(service) = hub(cx).read(cx).notification_service.clone() else {
        // Sent once the service shows up (its first snapshot).
        cx.default_global::<AutoDndSync>().reasons[i].sending = None;
        return;
    };
    let wish = cx.default_global::<AutoDndSync>().wishes[i].clone();
    let answer = service.request(NotificationCommand::Auto(SHELL_AUTO[i], wish.clone()));
    cx.spawn(async move |cx| {
        let applied = matches!(answer.recv().await, Ok(Ok(_))).then(|| wish.applied());
        cx.update(|cx| {
            let step = cx.default_global::<AutoDndSync>().reasons[i].answered(applied);
            match step {
                AutoStep::Send(_) => send_auto(i, cx),
                AutoStep::Retry(delay) => {
                    let timer = cx.spawn(async move |cx| {
                        cx.background_executor().timer(delay).await;
                        cx.update(|cx| {
                            if let Some(timer) = cx.default_global::<AutoDndSync>().retry[i].take() {
                                // Finishing now; dropping it here would cancel it.
                                timer.detach();
                            }
                            update_auto(i, AutoReason::retry, cx);
                        });
                    });
                    cx.default_global::<AutoDndSync>().retry[i] = Some(timer);
                }
                AutoStep::Idle => {}
            }
        });
    })
    .detach();
}

/// The service's snapshot changed: reasons it disagrees on are sent again.
fn observe_auto(applied: &[AutoDnd], cx: &mut App) {
    for (i, reason) in SHELL_AUTO.iter().enumerate() {
        let on = applied.contains(reason);
        update_auto(i, |r| r.observed(on), cx);
    }
}

/// Plays the login sound once per session (not on shell restarts).
fn login_sound(cx: &mut App) {
    let Some(dir) = dirs::runtime_dir() else { return };
    let marker = dir.join(LOGIN_MARKER);
    if marker.exists() {
        return;
    }
    let _ = std::fs::write(&marker, b"");
    play_sound(SoundEvent::Login, cx);
}

/// Installs the glue. Call after the hub and the OSD exist.
pub fn init(cx: &mut App) {
    let privacy = cx.new(|_| Privacy { state: PrivacyState::default(), monitor: None, generation: 0, screen_shown: false, devices_watched: [false; 2] });
    cx.set_global(GlobalPrivacy(privacy));
    cx.set_global(Routes(None));
    let cfg = config(cx).read(cx).snapshot();
    apply(&cfg, None, cx);
    let mut last: ShellConfig = (*cfg).clone();
    cx.observe(&config(cx), move |c, cx| {
        let next = c.read(cx).snapshot();
        if *next != last {
            apply(&next, Some(&last), cx);
            last = (*next).clone();
        }
    })
    .detach();

    // Hub-driven: chimes, volume clicks, do-not-disturb and track OSDs,
    // fullscreen auto-DND.
    let h = hub(cx);
    let mut seen_chime: Option<u64> = h.read(cx).notifications.chime.as_ref().map(|c| c.seq);
    let mut quiet = h.read(cx).notifications.quiet();
    let mut audio = h.read(cx).audio.clone();
    let mut track: Option<(String, String)> = h.read(cx).media.as_ref().map(|m| (m.title.clone(), m.artist.clone()));
    let mut fullscreen = h.read(cx).focused.as_ref().is_some_and(|c| c.fullscreen);
    let mut recording = crate::recorder::is_recording(cx);
    let mut auto: Option<Vec<AutoDnd>> = None;
    cx.observe(&h, move |h, cx| {
        let (chime, now_quiet, now_audio, now_track, playing, now_fullscreen, now_auto) = {
            let s = h.read(cx);
            (
                s.notifications.chime.clone(),
                s.notifications.quiet(),
                s.audio.clone(),
                s.media.as_ref().map(|m| (m.title.clone(), m.artist.clone())),
                s.media.as_ref().is_some_and(|m| m.status == PlaybackStatus::Playing),
                s.focused.as_ref().is_some_and(|c| c.fullscreen),
                s.notification_service.as_ref().map(|_| s.notifications.auto_dnd.clone()),
            )
        };
        if now_auto != auto {
            if let Some(applied) = &now_auto {
                observe_auto(applied, cx);
            }
            auto = now_auto;
        }
        if let Some(c) = chime
            && seen_chime != Some(c.seq)
        {
            seen_chime = Some(c.seq);
            let cfg = config(cx).read(cx).get().sounds.clone();
            if let Some(event) = notification_sound(c.urgency, c.sound, &cfg) {
                play_unchecked(event, cfg, cx);
            }
        }
        if now_quiet != quiet {
            quiet = now_quiet;
            osd::show(OsdEvent::dnd(now_quiet), cx);
        }
        if now_audio != audio {
            let same_device = now_audio.output.device == audio.output.device;
            let changed = (now_audio.output.volume - audio.output.volume).abs() > f32::EPSILON || now_audio.output.muted != audio.output.muted;
            if audio.available && now_audio.available && same_device && changed && !now_audio.output.muted {
                play_sound(SoundEvent::VolumeChange, cx);
            }
            audio = now_audio;
        }
        if now_track != track {
            if playing
                && let Some((title, artist)) = &now_track
                && !title.is_empty()
            {
                osd::show(OsdEvent::media(title, artist), cx);
            }
            track = now_track;
        }
        let now_recording = crate::recorder::is_recording(cx);
        if now_fullscreen != fullscreen || now_recording != recording {
            fullscreen = now_fullscreen;
            recording = now_recording;
            sync_auto_dnd(cx);
        }
    })
    .detach();

    // Mandara's own recorder starting or stopping (the hub doesn't change
    // with it).
    if let Some(rec) = crate::recorder::recorder(cx) {
        let mut was = crate::recorder::is_recording(cx);
        cx.observe(&rec, move |_, cx| {
            let now = crate::recorder::is_recording(cx);
            if now != was {
                was = now;
                sync_auto_dnd(cx);
            }
        })
        .detach();
    }

    // Charger and power-profile changes.
    let events = system_events::watch();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| match event {
                SystemEvent::OnBattery(on_battery) => play_sound(if on_battery { SoundEvent::PowerUnplug } else { SoundEvent::PowerPlug }, cx),
                SystemEvent::Drive(added) => play_sound(if added { SoundEvent::DeviceAdded } else { SoundEvent::DeviceRemoved }, cx),
                SystemEvent::PowerProfile(profile) => {
                    osd::show(OsdEvent::power_profile(&profile), cx);
                }
            });
        }
    })
    .detach();

    // Locking and unlocking the screen.
    let locks = crate::lock::subscribe();
    cx.spawn(async move |cx| {
        while let Ok(locked) = locks.recv().await {
            cx.update(|cx| play_sound(if locked { SoundEvent::Lock } else { SoundEvent::Unlock }, cx));
        }
    })
    .detach();

    login_sound(cx);
}

// ── Commands ─────────────────────────────────────────────────────────────

/// Event keys `sounds preview` offers.
const SOUND_EVENTS: &[&str] = &[
    "volume-change",
    "brightness-change",
    "notification-low",
    "notification",
    "notification-critical",
    "power-plug",
    "power-unplug",
    "screenshot",
    "login",
    "lock",
    "unlock",
    "device-added",
    "device-removed",
    "trash-empty",
    "complete",
    "battery-low",
    "battery-critical",
];

fn sound_arg(a: &mandara_plugins::Args) -> Result<SoundEvent, String> {
    Ok(SoundEvent::parse(a.str(0)?))
}

pub fn register(r: &mut mandara_plugins::PluginRegistry) {
    use mandara_plugins::{ArgKind, ArgSpec, CommandSpec};
    use mandara_i18n::tk;
    use serde_json::json;
    let owner = "sounds";
    r.command(
        owner,
        CommandSpec::new("sounds play", tk("Play a shell sound if sounds and that event are on (or any theme sound name)"), |a, cx| {
            let event = sound_arg(a)?;
            let cfg = config(cx).read(cx).get().sounds.clone();
            let file = event.allowed(&cfg, dnd_on(cx)).then(|| sounds::resolve(&event, &cfg)).flatten();
            play_sound(event, cx);
            Ok(json!({ "file": file, "enabled": cfg.enabled }))
        })
        .arg(ArgSpec::required("event", ArgKind::String, tk("volume-change, notification, notification-critical, power-plug, screenshot, login, battery-low… or a sound name")))
        .example("sounds play screenshot"),
    );
    r.command(
        owner,
        CommandSpec::new("sounds preview", tk("Play a shell sound even while sounds are off"), |a, cx| {
            let event = sound_arg(a)?;
            let cfg = config(cx).read(cx).get().sounds.clone();
            let file = sounds::resolve(&event, &cfg).ok_or_else(|| mandara_i18n::tf("No sound for \"{event}\" in this theme", &[("event", &event.key())]))?;
            cx.background_executor()
                .spawn(async move {
                    sounds::preview(&event, &cfg);
                })
                .detach();
            Ok(json!({ "file": file }))
        })
        .arg(ArgSpec::required("event", ArgKind::Enum, tk("which sound")).choices(SOUND_EVENTS)),
    );
    r.command(
        owner,
        CommandSpec::new("sounds status", tk("Shell sound settings and the file each event plays"), |_, cx| {
            let cfg = config(cx).read(cx).get().sounds.clone();
            let theme = if cfg.theme.trim().is_empty() { sounds::system_theme() } else { cfg.theme.clone() };
            let files: serde_json::Map<String, serde_json::Value> = SoundEvent::CONFIGURABLE
                .iter()
                .map(|e| (e.key().to_string(), json!({ "on": e.enabled_in(&cfg), "file": sounds::resolve(e, &cfg) })))
                .collect();
            Ok(json!({ "enabled": cfg.enabled, "theme": theme, "volume": cfg.volume, "events": files }))
        }),
    );
    r.command(owner, CommandSpec::new("sounds themes", tk("Installed sound themes"), |_, _| Ok(json!({ "themes": sounds::themes(), "system": sounds::system_theme() }))));
    r.command(
        owner,
        CommandSpec::new("sounds enable", tk("Turn shell sounds on or off"), |a, cx| {
            let on = a.str(0)? == "on";
            crate::state::update_config(cx, |c| c.sounds.enabled = on);
            Ok(json!({ "enabled": on }))
        })
        .arg(ArgSpec::required("state", ArgKind::Enum, tk("on / off")).choices(&["on", "off"])),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "While sharing the screen" still quiets for every share the shell
    /// knows of, with "Watch for screen sharing" left off (the default).
    #[test]
    fn sharing_quiets_without_the_watch_opt_in() {
        let cfg = mandara_config::alerts::NotificationsConfig::default();
        assert!(!cfg.dnd_watch_screen_share);
        assert_eq!(auto_dnd(&cfg, true, false), [true, false], "the recorder or a watched share");
        assert_eq!(auto_dnd(&cfg, false, false), [false, false]);
        let off = mandara_config::alerts::NotificationsConfig { dnd_screen_share: false, dnd_watch_screen_share: true, ..cfg };
        assert_eq!(auto_dnd(&off, true, false), [false, false], "switched off, never quiet");
    }
    use mandara_services::privacy::AppUse;

    #[test]
    fn notification_sounds_follow_the_urgency_toggle() {
        let mut cfg = mandara_config::alerts::SoundsConfig { notification: false, notification_critical: true, notification_low: false, ..Default::default() };
        assert_eq!(notification_sound(Urgency::Critical, Some("alarm-clock-elapsed".into()), &cfg), Some(SoundEvent::Named("alarm-clock-elapsed".into())), "critical with its own sound plays with Notifications off");
        assert_eq!(notification_sound(Urgency::Critical, None, &cfg), Some(SoundEvent::NotificationCritical));
        assert_eq!(notification_sound(Urgency::Normal, Some("bell".into()), &cfg), None);
        assert_eq!(notification_sound(Urgency::Low, None, &cfg), None);
        cfg.notification_critical = false;
        cfg.notification = true;
        assert_eq!(notification_sound(Urgency::Critical, Some("bell".into()), &cfg), None, "critical off silences its own sound too");
        assert_eq!(notification_sound(Urgency::Normal, None, &cfg), Some(SoundEvent::Notification));
    }

    fn app(n: &str) -> AppUse {
        AppUse { name: n.into(), pid: None, icon: None }
    }

    #[test]
    fn a_replaced_monitors_states_are_dropped() {
        let mut p = Privacy { state: PrivacyState::default(), monitor: None, generation: 1, screen_shown: true, devices_watched: [true; 2] };
        let using = PrivacyState { microphone: vec![app("Call")], ..Default::default() };
        assert_eq!(p.accept(1, using.clone()), Some(PrivacyState::default()));
        // Switched off and on again: the new monitor (generation 3) has
        // published the microphone in use…
        p.generation = 3;
        assert_eq!(p.accept(3, using.clone()), Some(using.clone()));
        // …then the old monitor's receiver delivers its watcher's exit
        // clear: dropped, so the indicator stays and no "Microphone
        // released" notice can follow (`show_notices` needs the
        // previous state `accept` withholds).
        assert_eq!(p.accept(1, PrivacyState::default()), None);
        assert_eq!(p.state, using);
    }

    #[test]
    fn a_screen_watched_only_for_do_not_disturb_is_not_shown() {
        let sharing = PrivacyState { microphone: vec![app("Call")], screen_share: vec![app("Meet")], screen_in_use: true, ..Default::default() };
        let mut p = Privacy { state: sharing.clone(), monitor: None, generation: 0, screen_shown: false, devices_watched: [true; 2] };
        // The chip, the panel and `privacy status` leave the screen out…
        assert_eq!(p.shown(), PrivacyState { microphone: vec![app("Call")], screen_in_use: true, ..Default::default() });
        // …while do not disturb still sees it.
        assert!(p.sharing_for_dnd());
        p.screen_shown = true;
        assert_eq!(p.shown(), sharing);
    }

    #[test]
    fn a_share_from_a_never_reported_app_still_starts_do_not_disturb() {
        // The monitor left the ignored app out of the list, not out of use.
        let ignored = PrivacyState { screen_in_use: true, ..Default::default() };
        let mut p = Privacy { state: PrivacyState::default(), monitor: None, generation: 0, screen_shown: true, devices_watched: [true; 2] };
        let (notices, screen_moved) = p.receive(0, ignored).unwrap();
        // Nothing shows and no notice is raised…
        assert!(notices.is_empty());
        assert!(p.shown().screen_share.is_empty());
        // …but do not disturb sees the share start.
        assert!(p.sharing_for_dnd());
        assert!(screen_moved);
    }

    #[test]
    fn a_running_share_revealed_is_announced_and_hidden_silently() {
        let sharing = PrivacyState { screen_share: vec![app("Meet")], screen_in_use: true, ..Default::default() };
        // Do not disturb alone watches a running share: nothing shows, and
        // its states raise no notices.
        let mut p = Privacy { state: PrivacyState::default(), monitor: None, generation: 0, screen_shown: false, devices_watched: [false; 2] };
        assert_eq!(p.receive(0, sharing.clone()), Some((vec![], true)));
        // Presentation mode starts following the screen: the running share
        // is announced, though the monitor's state didn't change…
        assert_eq!(p.reconfigure(true, [false; 2]), (true, vec![("monitor", true, "Meet".to_string())]));
        // …so the "stopped" notice the portal's confirmed end brings has
        // its start.
        assert_eq!(p.receive(0, PrivacyState::default()), Some((vec![("monitor", false, "Meet".to_string())], true)));
        // Privacy center switched off mid-share, with Notifications still
        // watching the screen: the share leaves the indicators, but it is
        // still running, so nothing says it stopped…
        p.receive(0, sharing.clone());
        assert_eq!(p.reconfigure(false, [false; 2]), (true, vec![]));
        assert!(p.shown().screen_share.is_empty());
        assert!(p.sharing_for_dnd(), "do not disturb still sees it");
        // …and its later real end, unseen, raises nothing either.
        assert_eq!(p.receive(0, PrivacyState::default()), Some((vec![], true)));
        // Unchanged, or nothing shared: no notice.
        assert_eq!(p.reconfigure(false, [false; 2]), (false, vec![]));
        assert_eq!(p.reconfigure(true, [false; 2]), (false, vec![]));
    }

    #[test]
    fn a_device_switched_off_mid_use_is_withdrawn_not_released() {
        let using = PrivacyState { microphone: vec![app("Call")], camera: vec![app("Cam")], ..Default::default() };
        let mut p = Privacy { state: PrivacyState::default(), monitor: None, generation: 0, screen_shown: false, devices_watched: [true; 2] };
        let (notices, _) = p.receive(0, using.clone()).unwrap();
        assert_eq!(notices, vec![("mic", true, "Call".to_string()), ("camera", true, "Cam".to_string())]);
        // The microphone stops being watched (Privacy center off, or its
        // switch): the monitor's clear withdraws it without a "released".
        assert_eq!(p.reconfigure(false, [false, true]), (false, vec![]));
        let (notices, _) = p.receive(0, PrivacyState { camera: vec![app("Cam")], ..Default::default() }).unwrap();
        assert!(notices.is_empty());
        // A camera still watched that its watcher sees released says so.
        let (notices, _) = p.receive(0, PrivacyState::default()).unwrap();
        assert_eq!(notices, vec![("camera", false, "Cam".to_string())]);
    }

    #[test]
    fn a_quick_start_and_stop_never_leaves_do_not_disturb_stuck() {
        let mut r = AutoReason::default();
        // Sharing starts: one command goes out…
        assert_eq!(r.want(true), Some(true));
        // …and stops before the service answered: nothing more is sent yet,
        // and a snapshot from before the command doesn't count.
        assert_eq!(r.want(false), None);
        assert_eq!(r.observed(false), None);
        // The service ran it before the share ended, so it answers "on",
        // which is no longer wanted: "off" follows.
        assert_eq!(r.answered(Some(true)), AutoStep::Send(false));
        assert_eq!(r.answered(Some(false)), AutoStep::Idle);
        assert_eq!(r.applied, Some(false));
        // The reverse: stop, start again before the answer.
        let mut r = AutoReason { want: true, applied: Some(true), ..Default::default() };
        assert_eq!(r.want(false), Some(false));
        assert_eq!(r.want(true), None);
        assert_eq!(r.answered(Some(false)), AutoStep::Send(true));
        assert_eq!(r.answered(Some(true)), AutoStep::Idle);
        // A wish already applied sends nothing.
        assert_eq!(r.want(true), None);
    }

    #[test]
    fn a_command_on_its_way_applies_the_latest_wish() {
        let mut sync = AutoDndSync::default();
        // Sharing starts: the command goes out carrying the shared wish…
        assert!(sync.update(0, |r| r.want(true)));
        let carried = sync.wishes[0].clone();
        assert!(carried.wanted());
        // …and the share ends before the service ran it: nothing more is
        // sent, but the command on its way now asks for "off".
        assert!(!sync.update(0, |r| r.want(false)));
        assert!(!carried.wanted());
        // The service applied "off" (never a stale "on" that would hide or
        // drop popups after the share): its answer settles the reason.
        assert_eq!(sync.reasons[0].answered(Some(false)), AutoStep::Idle);
        assert_eq!(sync.reasons[0].applied, Some(false));
        // The other reason keeps its own wish.
        assert!(sync.update(1, |r| r.want(true)));
        assert!(sync.wishes[1].wanted() && !sync.wishes[0].wanted());
    }

    #[test]
    fn the_services_own_state_is_reconciled() {
        let mut r = AutoReason { want: true, applied: Some(true), ..Default::default() };
        // The service lost it (restarted, or a snapshot disagrees): sent again.
        assert_eq!(r.observed(false), Some(true));
        assert_eq!(r.answered(Some(true)), AutoStep::Idle);
        assert_eq!(r.observed(true), None);
    }

    #[test]
    fn failed_sends_keep_retrying_with_a_capped_backoff() {
        let secs = std::time::Duration::from_secs;
        let mut r = AutoReason { want: true, applied: Some(true), ..Default::default() };
        // The share ended; every send fails for a while.
        assert_eq!(r.want(false), Some(false));
        let mut delays = Vec::new();
        for _ in 0..8 {
            let AutoStep::Retry(d) = r.answered(None) else { panic!("a failure retries") };
            delays.push(d.as_secs());
            assert!(r.waiting && r.sending.is_none());
            // Waiting: the same wish again doesn't jump the queue.
            assert_eq!(r.want(false), None);
            assert_eq!(r.retry(), Some(false), "it never gives up");
        }
        assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30, 30]);
        // A newer wish during the wait replaces the pending one: the retry
        // sends it.
        assert_eq!(r.answered(None), AutoStep::Retry(secs(30)));
        assert_eq!(r.want(true), None);
        assert_eq!(r.retry(), Some(true));
        // Success resets the backoff and sends a wish that changed meanwhile.
        assert_eq!(r.want(false), None);
        assert_eq!(r.answered(Some(true)), AutoStep::Send(false));
        assert_eq!(r.failures, 0);
        assert_eq!(r.answered(None), AutoStep::Retry(secs(1)));
        // A snapshot showing the wish applied ends the wait: nothing is
        // pending, so no retry (the timer is dropped).
        assert_eq!(r.observed(false), None);
        assert!(!r.waiting);
        assert_eq!(r.retry(), None);
        // Confirmed applied, the next failure starts from 1 s again.
        assert_eq!(r.want(true), Some(true));
        assert!(matches!(r.answered(None), AutoStep::Retry(_)));
        assert_eq!(r.retry(), Some(true));
        assert_eq!(r.answered(None), AutoStep::Retry(secs(2)));
        assert_eq!(r.observed(true), None);
        assert_eq!(r.failures, 0);
        assert_eq!(r.want(false), Some(false));
        assert_eq!(r.answered(None), AutoStep::Retry(secs(1)));
        // So does a wish that matches what is known to be applied.
        let mut r = AutoReason { want: true, applied: Some(false), ..Default::default() };
        assert_eq!(r.next(), Some(true));
        assert!(matches!(r.answered(None), AutoStep::Retry(_)));
        assert_eq!(r.observed(false), None);
        assert!(r.waiting, "still differs: the retry stays");
        assert_eq!(r.want(false), None);
        assert!(!r.waiting);
    }

    #[test]
    fn summaries_name_apps_and_count_the_rest() {
        assert_eq!(names(&[app("Firefox")]), "Firefox");
        assert_eq!(names(&[app("A"), app("B"), app("C"), app("D")]), "A, B +2");
        let st = PrivacyState { microphone: vec![app("Zoom")], screen_share: vec![app("OBS")], ..Default::default() };
        let s = privacy_summary(&st);
        assert!(s.contains("Zoom") && s.contains("OBS"));
        assert_eq!(privacy_summary(&PrivacyState::default()), t("Nothing is using your microphone, camera or screen"));
    }
}
