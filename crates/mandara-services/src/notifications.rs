//! Notification server: implements `org.freedesktop.Notifications` (spec
//! 1.2) on the session bus with body markup, actions, inline replies
//! (`inline-reply` / `NotificationReplied`), icons and raw `image-data`,
//! replacement ids, the `transient` / `resident` / `suppress-sound` /
//! `sound-*` / `value` hints, a persistent history and do-not-disturb in
//! four forms: manual, until a time, automatic (screen sharing, fullscreen)
//! and quiet hours.
//!
//! Every decision (per-app rules, popups, history, sounds, timeouts) comes
//! from [`crate::notify_policy`], configured live with
//! [`NotificationCommand::Configure`]. The history is persisted off the
//! executor, debounced: a burst of notifications costs one write.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mandara_config::alerts::NotificationsConfig;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;
use zbus::{fdo, interface};

use crate::actor::{Envelope, ServiceHandle, reply};
pub use crate::notify_policy::Span;
use crate::notify_policy::{Incoming, Policy, parse_markup, quiet_hours_active};

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    pub id: u32,
    pub app_name: String,
    /// Icon name or path (`app_icon`, the `image-path` hint, or a decoded
    /// `image-data` hint saved to the cache).
    pub icon: String,
    pub summary: String,
    /// Plain text; styling is in [`Notification::markup`].
    pub body: String,
    /// Styled runs of `body` (`body-markup`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markup: Vec<Span>,
    /// `(action key, label)` pairs.
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    /// Unix seconds.
    pub timestamp: i64,
    /// Requested expiry in ms (`-1` = server default, `0` = never).
    pub expire_timeout: i32,
    pub read: bool,
    /// Shown as a transient popup (cleared once it times out).
    pub popup: bool,
    /// The `desktop-entry` hint.
    #[serde(default)]
    pub desktop_entry: String,
    /// The `category` hint.
    #[serde(default)]
    pub category: String,
    /// Popup lifetime the server decided, ms (0 = until dismissed).
    #[serde(default)]
    pub display_ms: u32,
    /// Removed once its popup closes (rules, `transient` hint, history off).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transient: bool,
    /// Survives invoking an action (`resident` hint).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resident: bool,
    /// Progress percentage (`value` hint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    /// Repeats folded into this one (`dedupe`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repeats: u32,
    /// Posted by the shell itself ([`NotificationCommand::PostActions`]),
    /// never by another app over D-Bus: its actions are the shell's to
    /// answer. A replacement or a repeat folded in carries the newer post's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// A line of the shell's own under the body that is never cut
    /// ([`NotificationCommand::PostActions`]); empty in every app's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The body is a text of the shell's own that a card never cuts to a few
    /// lines ([`NotificationCommand::PostActions`]); never set for an app.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Notification {
    /// The app offers an inline reply.
    pub fn can_reply(&self) -> bool {
        self.actions.iter().any(|(k, _)| k == INLINE_REPLY)
    }
}

/// A sound the UI should play for a new notification.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Chime {
    /// Increments per chime, so repeats of the same notification ring again.
    pub seq: u64,
    pub urgency: Urgency,
    /// `sound-name` / `sound-file` hint.
    pub sound: Option<String>,
}

/// Why do not disturb switched itself on.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoDnd {
    ScreenShare,
    Fullscreen,
    QuietHours,
}

/// The shell's current wish for one automatic do-not-disturb reason, shared
/// with the service. [`NotificationCommand::Auto`] applies what it says
/// when the service gets to the command, not what it said when the command
/// was queued: a command that waited behind others never applies a value
/// the shell no longer wants (a late "on" hiding popups after a share
/// ended, a late "off" letting them through during one). The service
/// records the value it applied, for the sender's answer.
#[derive(Clone, Debug, Default)]
pub struct AutoWish(Arc<AutoWishCell>);

#[derive(Debug, Default)]
struct AutoWishCell {
    wanted: AtomicBool,
    applied: AtomicBool,
}

impl AutoWish {
    /// The shell's wish changed (also while a command is on its way).
    pub fn set(&self, on: bool) {
        self.0.wanted.store(on, Ordering::Release);
    }

    pub fn wanted(&self) -> bool {
        self.0.wanted.load(Ordering::Acquire)
    }

    /// What the service applied for the last `Auto` carrying this wish;
    /// read once that command was answered.
    pub fn applied(&self) -> bool {
        self.0.applied.load(Ordering::Acquire)
    }

    fn record(&self, on: bool) {
        self.0.applied.store(on, Ordering::Release);
    }
}

/// The same shared wish.
impl PartialEq for AutoWish {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NotificationsState {
    /// `true` once the bus name is owned.
    pub active: bool,
    /// Do not disturb switched on by hand.
    pub dnd: bool,
    /// Manual do not disturb ends at this Unix time.
    pub dnd_until: Option<i64>,
    /// Automatic do not disturb in effect, and why.
    pub auto_dnd: Vec<AutoDnd>,
    /// The notification list (panel or sidebar tab) is on screen: popups
    /// hand over to it and new notifications go straight into it.
    pub list_open: bool,
    /// Newest first.
    pub items: Vec<Notification>,
    /// The latest notification that wants a sound.
    pub chime: Option<Chime>,
    /// The saved history is in: `false` only in the empty state a client
    /// holds before the service's first snapshot reaches it.
    pub loaded: bool,
}

impl NotificationsState {
    pub fn unread(&self) -> usize {
        self.items.iter().filter(|n| !n.read).count()
    }

    /// Do not disturb in any form.
    pub fn quiet(&self) -> bool {
        self.dnd || !self.auto_dnd.is_empty()
    }
}

#[derive(Debug)]
pub enum NotificationCommand {
    /// The compositor's leave for the sender of `id` to take the focus, sent
    /// right before the [`Self::Invoke`] it is for: commands run in order.
    Token { id: u32, token: futures::channel::oneshot::Receiver<String> },
    Dismiss(u32),
    DismissApp(String),
    DismissAll,
    Invoke { id: u32, action: String },
    /// Manual do not disturb on / off (clears any end time).
    SetDnd(bool),
    /// Do not disturb until this Unix time.
    DndUntil(i64),
    /// Automatic do not disturb for `reason`, on or off as the wish says
    /// when the command is applied.
    Auto(AutoDnd, AutoWish),
    MarkAllRead,
    /// The notification list opened or closed (see `list_open`).
    ListOpen(bool),
    /// Hides a popup without removing it from history.
    Expire(u32),
    /// Posts a notification from the shell itself (e.g. Pomodoro).
    Post { app: String, icon: String, summary: String, body: String },
    /// Posts a notification from the shell with action buttons (`(key,
    /// label)`); the shell runs its own keys when they are clicked. `note`
    /// is a line under the body (empty: none), and `whole` a body that is
    /// shown without a limit of lines (so its poster keeps it short).
    PostActions { app: String, icon: String, summary: String, body: String, note: String, whole: bool, actions: Vec<(String, String)> },
    /// Posts a notification with an urgency (`notifications send --urgency`,
    /// Studio's preview buttons).
    PostUrgent { app: String, icon: String, summary: String, body: String, urgency: Urgency },
    /// Inline reply to a notification offering `inline-reply`.
    Reply { id: u32, text: String },
    /// Applies `[notifications]` (rules, history limits, daemon on/off).
    Configure(Box<NotificationsConfig>),
}

pub type NotificationService = ServiceHandle<NotificationsState, NotificationCommand>;

/// Quiet time before the history is written to disk.
const PERSIST_DEBOUNCE: Duration = Duration::from_secs(2);
/// State snapshots buffered for the UI.
const UPDATE_QUEUE: usize = 32;
/// Commands buffered from the UI and CLI.
const COMMAND_QUEUE: usize = 64;
/// How long startup waits for the UI's first `Configure` before taking the
/// bus name (the UI sends it immediately; this only bounds a missing UI).
const CONFIGURE_WAIT: Duration = Duration::from_millis(800);
/// The housekeeping task wakes at least this often (history age, timed
/// do not disturb, quiet hours).
const HOUSEKEEPING: Duration = Duration::from_secs(60);
/// Housekeeping wake-up when nothing is scheduled (a poke wakes it sooner).
const HOUSEKEEPING_IDLE: Duration = Duration::from_secs(3600);
/// `urgency` hint values (spec: 0 low, 1 normal, 2 critical).
const URGENCY_LOW: u8 = 0;
const URGENCY_CRITICAL: u8 = 2;
/// `expire_timeout` meaning "server default".
const EXPIRE_DEFAULT: i32 = -1;
/// The action key of inline replies (KDE / GNOME extension).
pub const INLINE_REPLY: &str = "inline-reply";
/// Largest `image-data` accepted (pixels on a side).
const IMAGE_DATA_MAX_SIDE: i32 = 1024;
/// Cached `image-data` PNGs are kept this long, and at most this many.
const IMAGE_CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const IMAGE_CACHE_MAX_FILES: usize = 200;
const SECS_PER_HOUR: i64 = 3600;
const BUS_NAME: &str = "org.freedesktop.Notifications";
const OBJECT_PATH: &str = "/org/freedesktop/Notifications";

fn history_path() -> PathBuf {
    mandara_config::paths::cache_dir().join("notifications.json")
}

fn image_dir() -> PathBuf {
    mandara_config::paths::cache_dir().join("notification-images")
}

struct Shared {
    state: Mutex<NotificationsState>,
    policy: Mutex<Policy>,
    next_id: Mutex<u32>,
    chimes: Mutex<u64>,
    updates: async_channel::Sender<NotificationsState>,
    /// Wakes the persister (one pending wake-up is enough).
    persist: async_channel::Sender<()>,
    /// Cancels the watcher waiting for the bus name behind another daemon
    /// (dropped or closed when it is no longer wanted; at most one runs).
    takeover: Mutex<Option<async_channel::Sender<()>>>,
}

/// An incoming notification before the policy runs.
struct Draft {
    n: Notification,
    transient_hint: bool,
    suppress_sound: bool,
    sound: Option<String>,
}

impl Shared {
    fn publish(&self) {
        // Sent under the lock, so an older snapshot never follows a newer one;
        // a full queue drops its oldest.
        let state = self.state.lock();
        let _ = self.updates.force_send(state.clone());
        drop(state);
        let _ = self.persist.try_send(());
    }

    fn fresh_id(&self) -> u32 {
        let mut next = self.next_id.lock();
        *next = next.wrapping_add(1).max(1);
        *next
    }

    /// Runs the policy and stores the notification. Returns its id (also
    /// for blocked ones: the spec wants an id either way).
    fn insert(&self, draft: Draft, replaces: u32) -> u32 {
        let Draft { mut n, transient_hint, suppress_sound, sound } = draft;
        // Never hold the state and policy locks together.
        let quiet = self.state.lock().quiet();
        let decision = {
            let policy = self.policy.lock();
            let incoming = Incoming {
                app: &n.app_name,
                desktop_entry: &n.desktop_entry,
                summary: &n.summary,
                body: &n.body,
                category: &n.category,
                urgency: n.urgency,
                expire_timeout: n.expire_timeout,
                transient: transient_hint,
                suppress_sound,
            };
            (policy.decide(&incoming, quiet), policy.cfg.dedupe, policy.cfg.history_max)
        };
        let (d, dedupe, history_max) = decision;
        if d.block {
            return if replaces != 0 { replaces } else { self.fresh_id() };
        }
        n.urgency = d.urgency;
        n.display_ms = d.display_ms;
        n.popup = d.popup;
        n.transient = !d.history;
        let listed = self.state.lock().list_open;
        if listed {
            arrive_in_list(&mut n);
        }
        if n.transient && !n.popup && !listed {
            // Nothing to show and nothing to keep.
            return if replaces != 0 { replaces } else { self.fresh_id() };
        }
        let id = {
            let mut st = self.state.lock();
            let duplicate = (replaces == 0 && dedupe)
                .then(|| st.items.iter().find(|x| x.app_name == n.app_name && x.summary == n.summary && x.body == n.body).map(|x| (x.id, x.repeats)))
                .flatten();
            let id = match (replaces, duplicate) {
                (0, Some((id, repeats))) => {
                    n.repeats = repeats + 1;
                    id
                }
                (0, None) => self.fresh_id(),
                (r, _) => r,
            };
            n.id = id;
            st.items.retain(|x| x.id != id);
            st.items.insert(0, n);
            truncate_history(&mut st.items, history_max);
            if d.sound {
                let mut seq = self.chimes.lock();
                *seq += 1;
                st.chime = Some(Chime { seq: *seq, urgency: d.urgency, sound });
            }
            id
        };
        self.publish();
        id
    }

    /// Re-evaluates timed / scheduled quiet modes and history age. Returns
    /// whether anything changed.
    fn housekeeping(&self) -> bool {
        let now = chrono::Local::now();
        let (quiet_hours, max_age, allow_critical) = {
            let p = self.policy.lock();
            (quiet_hours_active(&p.cfg, now.time()), p.cfg.history_max_age_hours, p.cfg.dnd_allow_critical)
        };
        let mut st = self.state.lock();
        let before = (st.dnd, st.dnd_until, st.auto_dnd.clone(), st.items.len());
        if st.dnd_until.is_some_and(|until| now.timestamp() >= until) {
            st.dnd = false;
            st.dnd_until = None;
        }
        set_reason(&mut st.auto_dnd, AutoDnd::QuietHours, quiet_hours);
        if max_age > 0 {
            let cutoff = now.timestamp() - i64::from(max_age) * SECS_PER_HOUR;
            st.items.retain(|n| n.popup || n.timestamp >= cutoff);
        }
        let changed = before != (st.dnd, st.dnd_until, st.auto_dnd.clone(), st.items.len());
        if changed && st.quiet() {
            hide_popups(&mut st.items, allow_critical);
        }
        changed
    }
}

/// Keeps at most `max` history entries (popups showing right now count but
/// are never cut).
fn truncate_history(items: &mut Vec<Notification>, max: usize) {
    let mut kept = 0usize;
    items.retain(|n| {
        if n.popup {
            return true;
        }
        kept += 1;
        kept <= max
    });
}

/// Applies the shell's current wish for `reason` (read now, however long
/// the command waited) and records what was applied.
fn apply_auto(st: &mut NotificationsState, reason: AutoDnd, wish: &AutoWish, allow_critical: bool) {
    let on = wish.wanted();
    set_reason(&mut st.auto_dnd, reason, on);
    if on {
        hide_popups(&mut st.items, allow_critical);
    }
    wish.record(on);
}

fn set_reason(list: &mut Vec<AutoDnd>, reason: AutoDnd, on: bool) {
    let has = list.contains(&reason);
    if on && !has {
        list.push(reason);
    } else if !on && has {
        list.retain(|r| *r != reason);
    }
}

/// The notification list opened: every popup leaves the screen, and every
/// notification stays listed (ones history doesn't keep stay until the list
/// closes, so they're seen).
fn hand_over_to_list(items: &mut [Notification]) {
    for n in items {
        n.popup = false;
    }
}

/// A notification arriving while the list is open shows up in it instead of
/// as a popup, already read.
fn arrive_in_list(n: &mut Notification) {
    n.popup = false;
    n.read = true;
}

/// The list closed: notifications history doesn't keep were seen there and
/// go now. Returns their ids.
fn drop_seen_transient(items: &mut Vec<Notification>) -> Vec<u32> {
    let gone: Vec<u32> = items.iter().filter(|n| n.transient && !n.popup).map(|n| n.id).collect();
    items.retain(|n| n.popup || !n.transient);
    gone
}

/// Do not disturb took effect: popups that wouldn't be allowed now close
/// (critical ones stay when allowed); transient ones are dropped.
fn hide_popups(items: &mut Vec<Notification>, allow_critical: bool) {
    for n in items.iter_mut() {
        if !(n.urgency == Urgency::Critical && allow_critical) {
            n.popup = false;
        }
    }
    items.retain(|n| n.popup || !n.transient);
}

struct Server {
    shared: Arc<Shared>,
}

/// Reason codes for `NotificationClosed`.
const EXPIRED: u32 = 1;
const DISMISSED: u32 = 2;
const CLOSED_BY_CALL: u32 = 3;

fn hint_str(hints: &HashMap<String, OwnedValue>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| hints.get(*k).and_then(|v| String::try_from(v.try_clone().ok()?).ok())).filter(|s| !s.is_empty())
}

fn hint_bool(hints: &HashMap<String, OwnedValue>, key: &str) -> bool {
    hints.get(key).and_then(|v| bool::try_from(v.try_clone().ok()?).ok()).unwrap_or(false)
}

/// Saves an `image-data` hint (`(iiibiiay)`: width, height, rowstride,
/// has alpha, bits per sample, channels, pixels) as a cached PNG.
fn save_image_data(v: &OwnedValue) -> Option<String> {
    let (w, h, stride, alpha, bits, channels, data): (i32, i32, i32, bool, i32, i32, Vec<u8>) = v.try_clone().ok()?.try_into().ok()?;
    const BITS: i32 = 8;
    let want = if alpha { 4 } else { 3 };
    if bits != BITS || channels != want || !(1..=IMAGE_DATA_MAX_SIDE).contains(&w) || !(1..=IMAGE_DATA_MAX_SIDE).contains(&h) || stride < w * channels {
        return None;
    }
    let (w, h, stride, ch) = (w as usize, h as usize, stride as usize, channels as usize);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        let line = data.get(row * stride..row * stride + w * ch)?;
        for px in line.chunks_exact(ch) {
            rgba.extend_from_slice(&px[..3]);
            rgba.push(if alpha { px[3] } else { u8::MAX });
        }
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    rgba.hash(&mut hasher);
    let dir = image_dir();
    crate::private_fs::create_dir(&dir).ok()?;
    let path = dir.join(format!("{:016x}.png", hasher.finish()));
    if path.exists() {
        // Seen again: keep it out of the age sweep.
        if let Ok(file) = std::fs::File::options().write(true).open(&path) {
            let _ = file.set_modified(std::time::SystemTime::now());
        }
    } else {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(w as u32, h as u32, rgba)?.write_to(&mut png, image::ImageFormat::Png).ok()?;
        crate::private_fs::write(&path, png.get_ref()).ok()?;
        prune_images(&dir, IMAGE_CACHE_MAX_FILES, IMAGE_CACHE_MAX_AGE);
    }
    Some(path.to_string_lossy().into_owned())
}

/// Deletes cached notification images older than `max_age`, then the
/// oldest ones beyond `max_files`.
fn prune_images(dir: &std::path::Path, max_files: usize, max_age: Duration) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = read
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .filter(|(modified, path)| {
            let stale = now.duration_since(*modified).is_ok_and(|age| age > max_age);
            if stale {
                let _ = std::fs::remove_file(path);
            }
            !stale
        })
        .collect();
    if files.len() > max_files {
        files.sort();
        for (_, path) in &files[..files.len() - max_files] {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<&'static str> {
        let markup = self.shared.policy.lock().cfg.markup;
        let mut caps = vec!["body", "actions", "icon-static", "persistence", "body-hyperlinks", "inline-reply", "sound"];
        if markup {
            caps.push("body-markup");
        }
        caps
    }

    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let urgency = hints
            .get("urgency")
            .and_then(|v| u8::try_from(v.try_clone().ok()?).ok())
            .map(|u| match u {
                URGENCY_LOW => Urgency::Low,
                URGENCY_CRITICAL => Urgency::Critical,
                _ => Urgency::Normal,
            })
            .unwrap_or_default();
        // PNG encoding and the disk write must not run on an executor thread.
        let image_data = match ["image-data", "image_data", "icon_data"].iter().find_map(|k| hints.get(*k)).and_then(|v| v.try_clone().ok()) {
            Some(v) => crate::runtime::unblock(move || save_image_data(&v)).await,
            None => None,
        };
        let icon = image_data.or_else(|| hint_str(&hints, &["image-path", "image_path"])).unwrap_or(app_icon);
        let actions = actions.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].clone(), c[1].clone())).collect();
        let progress = hints.get("value").and_then(|v| i32::try_from(v.try_clone().ok()?).ok()).map(|v| v.clamp(0, 100) as u8);
        let markup = self.shared.policy.lock().cfg.markup;
        let (body, spans) = parse_markup(&body);
        let n = Notification {
            id: 0,
            app_name,
            icon,
            summary,
            body,
            markup: if markup { spans } else { Vec::new() },
            actions,
            urgency,
            timestamp: chrono::Local::now().timestamp(),
            expire_timeout,
            read: false,
            popup: true,
            desktop_entry: hint_str(&hints, &["desktop-entry"]).unwrap_or_default(),
            category: hint_str(&hints, &["category"]).unwrap_or_default(),
            display_ms: 0,
            transient: false,
            resident: hint_bool(&hints, "resident"),
            progress,
            note: String::new(),
            whole: false,
            repeats: 0,
            // Another app's, whatever it claims to be.
            own: false,
        };
        let draft = Draft {
            n,
            transient_hint: hint_bool(&hints, "transient"),
            suppress_sound: hint_bool(&hints, "suppress-sound"),
            sound: hint_str(&hints, &["sound-file", "sound-name"]),
        };
        self.shared.insert(draft, replaces_id)
    }

    async fn close_notification(&self, id: u32, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.shared.state.lock().items.retain(|n| n.id != id);
        self.shared.publish();
        let _ = Server::notification_closed(&emitter, id, CLOSED_BY_CALL).await;
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("Mandara Shell", "Mandara", env!("CARGO_PKG_VERSION"), "1.2")
    }

    #[zbus(signal)]
    async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;

    /// Sent before `ActionInvoked`, as the specification asks.
    #[zbus(signal)]
    async fn activation_token(emitter: &SignalEmitter<'_>, id: u32, activation_token: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn notification_replied(emitter: &SignalEmitter<'_>, id: u32, text: &str) -> zbus::Result<()>;
}

/// Very small markup stripper (`<b>`, `<i>`, `<a href>`…) and entity decoder.
pub fn strip_markup(s: &str) -> String {
    parse_markup(s).0
}

/// A notification the shell posts itself with action buttons
/// ([`NotificationCommand::PostActions`]): its own, so the shell answers
/// its actions.
fn shell_post(app: String, icon: String, summary: String, body: String, note: String, whole: bool, actions: Vec<(String, String)>) -> Notification {
    Notification {
        app_name: app,
        icon,
        summary,
        body,
        note,
        whole,
        actions,
        own: true,
        timestamp: chrono::Local::now().timestamp(),
        expire_timeout: EXPIRE_DEFAULT,
        popup: true,
        ..Default::default()
    }
}

/// Notification `id`'s popup timed out: a transient one goes; another
/// stays in the history without its popup. An app's buttons and inline
/// reply go with it (NotificationClosed ends the sender's interest, so they
/// could no longer answer); the shell's own keep theirs, which the shell
/// still answers.
fn expire(items: &mut Vec<Notification>, id: u32) {
    let transient = items.iter().any(|n| n.id == id && n.transient);
    if transient {
        items.retain(|n| n.id != id);
    } else if let Some(n) = items.iter_mut().find(|n| n.id == id) {
        n.popup = false;
        if !n.own {
            n.actions.clear();
        }
    }
}

/// Reads the saved history (popups are not restored).
fn load_history() -> Vec<Notification> {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Notification>>(&t).ok())
        .map(|mut items| {
            for n in &mut items {
                n.popup = false;
            }
            items.retain(|n| !n.transient);
            items
        })
        .unwrap_or_default()
}

/// Writes the history atomically (temp file + rename).
fn save_history(items: &[Notification]) -> std::io::Result<()> {
    let json = serde_json::to_vec(items).map_err(std::io::Error::other)?;
    crate::private_fs::write_atomic(&mandara_config::paths::cache_dir(), "notifications.json", &json)
}

/// Persists the history after each burst of changes settles.
async fn persister(shared: Arc<Shared>, wake: async_channel::Receiver<()>) {
    while wake.recv().await.is_ok() {
        crate::runtime::sleep(PERSIST_DEBOUNCE).await;
        while wake.try_recv().is_ok() {}
        let items: Vec<Notification> = shared.state.lock().items.iter().filter(|n| !n.transient).cloned().collect();
        if let Err(err) = crate::runtime::unblock(move || save_history(&items)).await {
            tracing::warn!("notifications: saving history: {err}");
        }
    }
}

/// Wakes for timed do not disturb, quiet-hour boundaries and history age.
async fn housekeeper(shared: Arc<Shared>, poke: async_channel::Receiver<()>) {
    use futures::FutureExt as _;
    loop {
        if shared.housekeeping() {
            shared.publish();
        }
        // Sleep until the next minute boundary (quiet hours are HH:MM), or
        // until a command changes the schedule.
        let now = chrono::Local::now().timestamp();
        let secs = now.rem_euclid(HOUSEKEEPING.as_secs() as i64) as u64;
        let boundary = HOUSEKEEPING.saturating_sub(Duration::from_secs(secs));
        // Without quiet hours or a history age limit only a timed do not
        // disturb needs a wake-up; otherwise sleep until a command pokes.
        let periodic = {
            let p = shared.policy.lock();
            p.cfg.quiet_hours || p.cfg.history_max_age_hours > 0
        };
        let mut wait = if periodic { boundary } else { HOUSEKEEPING_IDLE };
        if let Some(until) = shared.state.lock().dnd_until {
            wait = wait.min(Duration::from_secs(u64::try_from(until - now).unwrap_or(0).max(1)));
        }
        futures::select! {
            _ = crate::runtime::sleep(wait).fuse() => {}
            r = poke.recv().fuse() => if r.is_err() { return },
        }
    }
}

/// Owns or releases the bus name to follow `notifications.daemon`.
async fn follow_daemon_setting(conn: &zbus::Connection, shared: &Arc<Shared>, want: bool) {
    let owned = shared.state.lock().active;
    if want && !owned {
        let flags = fdo::RequestNameFlags::ReplaceExisting | fdo::RequestNameFlags::AllowReplacement;
        match conn.request_name_with_flags(BUS_NAME, flags).await {
            Ok(fdo::RequestNameReply::PrimaryOwner | fdo::RequestNameReply::AlreadyOwner) => shared.state.lock().active = true,
            Ok(_) => {
                // Queued behind a daemon that refuses replacement (e.g.
                // mako): take over as soon as it exits.
                tracing::warn!("another notification daemon owns {BUS_NAME}; queued until it exits");
                let mut slot = shared.takeover.lock();
                if slot.as_ref().is_some_and(|c| !c.is_closed()) {
                    return;
                }
                let (cancel, cancelled) = async_channel::bounded::<()>(1);
                *slot = Some(cancel);
                drop(slot);
                let watcher = shared.clone();
                let conn2 = conn.clone();
                crate::runtime::spawn("notifications-takeover", async move {
                    use futures::{FutureExt as _, StreamExt as _};
                    async {
                        let Ok(dbus) = fdo::DBusProxy::new(&conn2).await else { return };
                        let Ok(mut acquired) = dbus.receive_name_acquired().await else { return };
                        loop {
                            futures::select! {
                                _ = cancelled.recv().fuse() => return,
                                sig = acquired.next().fuse() => {
                                    let Some(sig) = sig else { return };
                                    if sig.args().is_ok_and(|a| a.name() == BUS_NAME) {
                                        watcher.state.lock().active = true;
                                        watcher.publish();
                                        tracing::info!("now serving {BUS_NAME}");
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    .await;
                    // Done: a later toggle may start a new watcher.
                    cancelled.close();
                });
            }
            Err(err) => tracing::warn!("notifications: {err}"),
        }
    } else if !want {
        // Also leaves the queue when waiting behind another daemon.
        if let Some(cancel) = shared.takeover.lock().take() {
            cancel.close();
        }
        if let Err(err) = conn.release_name(BUS_NAME).await {
            tracing::debug!("notifications: releasing {BUS_NAME}: {err}");
        }
        shared.state.lock().active = false;
        tracing::info!("built-in notification daemon off; {BUS_NAME} released");
    }
}

pub fn spawn_notification_service() -> NotificationService {
    let (tx, updates) = async_channel::bounded(UPDATE_QUEUE);
    let (commands, rx) = async_channel::bounded::<Envelope<NotificationCommand>>(COMMAND_QUEUE);
    crate::runtime::spawn("notifications", async move {
        use futures::FutureExt as _;
        let history = crate::runtime::unblock(load_history).await;
        let next = history.iter().map(|n| n.id).max().unwrap_or(0);
        let (persist, persist_rx) = async_channel::bounded(1);
        let shared = Arc::new(Shared {
            state: Mutex::new(NotificationsState { items: history, loaded: true, ..Default::default() }),
            policy: Mutex::new(Policy::default()),
            next_id: Mutex::new(next),
            chimes: Mutex::new(0),
            updates: tx,
            persist,
            takeover: Mutex::new(None),
        });
        crate::runtime::spawn("notifications-persist", persister(shared.clone(), persist_rx));
        let (house_tx, house_rx) = async_channel::bounded::<()>(1);
        crate::runtime::spawn("notifications-housekeeping", housekeeper(shared.clone(), house_rx));
        // The UI configures us right away; apply that before deciding
        // whether to own the bus name at all.
        let mut pending: Option<Envelope<NotificationCommand>> = None;
        futures::select! {
            first = rx.recv().fuse() => match first {
                Ok(Envelope { command: NotificationCommand::Configure(cfg), reply: r }) => {
                    *shared.policy.lock() = Policy::new(*cfg);
                    // The housekeeper chose its first wait under the default policy.
                    let _ = house_tx.try_send(());
                    reply(&r, Ok("configured".into()));
                }
                Ok(other) => pending = Some(other),
                Err(_) => return,
            },
            _ = crate::runtime::sleep(CONFIGURE_WAIT).fuse() => {}
        }
        let conn = match zbus::connection::Builder::session().and_then(|b| b.serve_at(OBJECT_PATH, Server { shared: shared.clone() })) {
            Ok(b) => match crate::runtime::connect(b).await {
                Ok(c) => c,
                Err(err) => {
                    tracing::error!("notifications: {err}");
                    return;
                }
            },
            Err(err) => {
                tracing::error!("notifications: {err}");
                return;
            }
        };
        let daemon = shared.policy.lock().cfg.daemon;
        follow_daemon_setting(&conn, &shared, daemon).await;
        shared.housekeeping();
        shared.publish();
        let emitter = SignalEmitter::new(&conn, OBJECT_PATH).ok();
        loop {
            let envelope = match pending.take() {
                Some(e) => e,
                None => match rx.recv().await {
                    Ok(e) => e,
                    Err(_) => return,
                },
            };
            let Envelope { command, reply: r } = envelope;
            let mut closed: Vec<(u32, u32)> = Vec::new();
            let mut invoked: Option<(u32, String)> = None;
            let mut replied: Option<(u32, String)> = None;
            let result: Result<String, String> = match command {
                NotificationCommand::Configure(cfg) => {
                    let want = cfg.daemon;
                    let changed_daemon = shared.policy.lock().cfg.daemon != want;
                    {
                        let mut st = shared.state.lock();
                        if !cfg.history {
                            st.items.retain(|n| n.popup);
                        }
                        truncate_history(&mut st.items, cfg.history_max);
                    }
                    *shared.policy.lock() = Policy::new(*cfg);
                    if changed_daemon {
                        follow_daemon_setting(&conn, &shared, want).await;
                    }
                    let _ = house_tx.try_send(());
                    Ok("configured".into())
                }
                NotificationCommand::Token { id, token } => {
                    if let (Some(em), Some(token)) = (&emitter, crate::actor::focus_token(token).await) {
                        let _ = Server::activation_token(em, id, &token).await;
                    }
                    reply(&r, Ok("ok".into()));
                    continue;
                }
                NotificationCommand::Post { app, icon, summary, body } => {
                    let n = Notification {
                        app_name: app,
                        icon,
                        summary,
                        body,
                        timestamp: chrono::Local::now().timestamp(),
                        expire_timeout: EXPIRE_DEFAULT,
                        popup: true,
                        ..Default::default()
                    };
                    let id = shared.insert(Draft { n, transient_hint: false, suppress_sound: false, sound: None }, 0);
                    reply(&r, Ok(format!("posted {id}")));
                    continue;
                }
                NotificationCommand::PostActions { app, icon, summary, body, note, whole, actions } => {
                    let id = shared.insert(Draft { n: shell_post(app, icon, summary, body, note, whole, actions), transient_hint: false, suppress_sound: false, sound: None }, 0);
                    reply(&r, Ok(format!("posted {id}")));
                    continue;
                }
                NotificationCommand::PostUrgent { app, icon, summary, body, urgency } => {
                    let n = Notification {
                        app_name: app,
                        icon,
                        summary,
                        body,
                        urgency,
                        timestamp: chrono::Local::now().timestamp(),
                        expire_timeout: EXPIRE_DEFAULT,
                        popup: true,
                        ..Default::default()
                    };
                    let id = shared.insert(Draft { n, transient_hint: false, suppress_sound: false, sound: None }, 0);
                    reply(&r, Ok(format!("posted {id}")));
                    continue;
                }
                command => {
                    let (keep_dismissed, allow_critical) = {
                        let p = shared.policy.lock();
                        (p.cfg.keep_dismissed, p.cfg.dnd_allow_critical)
                    };
                    let mut st = shared.state.lock();
                    match command {
                        NotificationCommand::Dismiss(id) => {
                            let popup_only = keep_dismissed && st.items.iter().any(|n| n.id == id && n.popup && !n.transient);
                            if popup_only {
                                if let Some(n) = st.items.iter_mut().find(|n| n.id == id) {
                                    n.popup = false;
                                    n.read = true;
                                }
                            } else {
                                st.items.retain(|n| n.id != id);
                            }
                            closed.push((id, DISMISSED));
                            Ok("dismissed".into())
                        }
                        NotificationCommand::DismissApp(app) => {
                            st.items.retain(|n| {
                                let keep = n.app_name != app;
                                if !keep {
                                    closed.push((n.id, DISMISSED));
                                }
                                keep
                            });
                            Ok(format!("cleared {app}"))
                        }
                        NotificationCommand::DismissAll => {
                            closed.extend(st.items.iter().map(|n| (n.id, DISMISSED)));
                            st.items.clear();
                            Ok("cleared".into())
                        }
                        NotificationCommand::Invoke { id, action } => {
                            invoked = Some((id, action));
                            let resident = st.items.iter().any(|n| n.id == id && n.resident);
                            if resident {
                                if let Some(n) = st.items.iter_mut().find(|n| n.id == id) {
                                    n.popup = false;
                                    n.read = true;
                                }
                            } else {
                                st.items.retain(|n| n.id != id);
                                closed.push((id, DISMISSED));
                            }
                            Ok("invoked".into())
                        }
                        NotificationCommand::Reply { id, text } => {
                            if !st.items.iter().any(|n| n.id == id && n.can_reply()) {
                                Err(format!("notification {id} takes no reply"))
                            } else {
                                replied = Some((id, text));
                                st.items.retain(|n| n.id != id);
                                closed.push((id, DISMISSED));
                                Ok("replied".into())
                            }
                        }
                        NotificationCommand::SetDnd(on) => {
                            st.dnd = on;
                            st.dnd_until = None;
                            if on {
                                hide_popups(&mut st.items, allow_critical);
                            }
                            Ok(format!("do not disturb {}", if on { "on" } else { "off" }))
                        }
                        NotificationCommand::DndUntil(until) => {
                            st.dnd = true;
                            st.dnd_until = Some(until);
                            hide_popups(&mut st.items, allow_critical);
                            let _ = house_tx.try_send(());
                            Ok(format!("do not disturb until {until}"))
                        }
                        NotificationCommand::Auto(reason, wish) => {
                            apply_auto(&mut st, reason, &wish, allow_critical);
                            Ok(format!("automatic do not disturb {}", if st.auto_dnd.is_empty() { "off" } else { "on" }))
                        }
                        NotificationCommand::MarkAllRead => {
                            for n in &mut st.items {
                                n.read = true;
                            }
                            Ok("read".into())
                        }
                        NotificationCommand::ListOpen(open) => {
                            st.list_open = open;
                            if open {
                                hand_over_to_list(&mut st.items);
                            } else {
                                closed.extend(drop_seen_transient(&mut st.items).into_iter().map(|id| (id, EXPIRED)));
                            }
                            Ok(format!("list {}", if open { "open" } else { "closed" }))
                        }
                        NotificationCommand::Expire(id) => {
                            expire(&mut st.items, id);
                            closed.push((id, EXPIRED));
                            Ok("expired".into())
                        }
                        NotificationCommand::Post { .. } | NotificationCommand::PostActions { .. } | NotificationCommand::PostUrgent { .. } | NotificationCommand::Configure(_) | NotificationCommand::Token { .. } => unreachable!("handled above"),
                    }
                }
            };
            shared.publish();
            if let Some(em) = &emitter {
                if let Some((id, action)) = &invoked {
                    let _ = Server::action_invoked(em, *id, action).await;
                }
                if let Some((id, text)) = &replied {
                    let _ = Server::notification_replied(em, *id, text).await;
                }
                for (id, reason) in closed {
                    let _ = Server::notification_closed(em, id, reason).await;
                }
            }
            reply(&r, result);
        }
    });
    ServiceHandle::new(updates, commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_markup() {
        assert_eq!(strip_markup("<b>Hi</b> &amp; <a href='x'>there</a>"), "Hi & there");
    }

    fn note(id: u32, read: bool, popup: bool) -> Notification {
        Notification { id, app_name: "a".into(), summary: "s".into(), read, popup, ..Default::default() }
    }

    #[test]
    fn a_full_queue_still_delivers_the_newest_state() {
        let (updates, seen) = async_channel::bounded(2);
        let (persist, _persist_rx) = async_channel::bounded(1);
        let shared = Shared {
            state: Mutex::default(),
            policy: Mutex::new(Policy::default()),
            next_id: Mutex::new(0),
            chimes: Mutex::new(0),
            updates,
            persist,
            takeover: Mutex::new(None),
        };
        for id in 1..=4 {
            shared.state.lock().items = vec![note(id, false, true)];
            shared.publish();
        }
        let ids: Vec<u32> = std::iter::from_fn(|| seen.try_recv().ok()).map(|s| s.items[0].id).collect();
        assert_eq!(ids, [3, 4]);
    }

    #[test]
    fn unread_counts() {
        let st = NotificationsState { active: true, items: vec![note(1, false, false), note(2, true, false), note(3, false, false)], ..Default::default() };
        assert_eq!(st.unread(), 2);
        assert!(!st.quiet());
        let auto = NotificationsState { auto_dnd: vec![AutoDnd::ScreenShare], ..Default::default() };
        assert!(auto.quiet());
    }

    #[test]
    fn a_queued_auto_command_applies_the_wish_current_when_it_runs() {
        let mut transient = note(1, false, true);
        transient.transient = true;
        let mut st = NotificationsState { items: vec![transient, note(2, false, true)], ..Default::default() };
        // The shell wanted quiet when it queued the command; the share ended
        // before the service got to it: nothing is hidden or dropped.
        let wish = AutoWish::default();
        wish.set(true);
        let queued = NotificationCommand::Auto(AutoDnd::ScreenShare, wish.clone());
        wish.set(false);
        let NotificationCommand::Auto(reason, carried) = queued else { unreachable!("built above") };
        apply_auto(&mut st, reason, &carried, false);
        assert!(st.auto_dnd.is_empty());
        assert_eq!(st.items.iter().filter(|n| n.popup).count(), 2, "the transient popup survives");
        assert!(!wish.applied(), "the answer reports what was applied");
        // The reverse: queued as "off" during a share that started again.
        st.auto_dnd = vec![AutoDnd::ScreenShare];
        wish.set(false);
        let queued = NotificationCommand::Auto(AutoDnd::ScreenShare, wish.clone());
        wish.set(true);
        let NotificationCommand::Auto(reason, carried) = queued else { unreachable!("built above") };
        apply_auto(&mut st, reason, &carried, false);
        assert_eq!(st.auto_dnd, vec![AutoDnd::ScreenShare], "quiet stays on during the share");
        assert!(st.items.iter().all(|n| !n.popup) && st.items.len() == 1);
        assert!(wish.applied());
        // Equal wishes are the same shared cell.
        assert_eq!(wish, wish.clone());
        assert_ne!(wish, AutoWish::default());
    }

    #[test]
    fn history_truncation_spares_live_popups() {
        let mut items = vec![note(5, false, true), note(4, false, false), note(3, false, false), note(2, false, true), note(1, false, false)];
        truncate_history(&mut items, 1);
        assert_eq!(items.iter().map(|n| n.id).collect::<Vec<_>>(), vec![5, 4, 2]);
    }

    #[test]
    fn the_open_list_takes_over_from_popups() {
        let mut crit = note(1, false, true);
        crit.urgency = Urgency::Critical;
        let mut transient = note(2, false, true);
        transient.transient = true;
        let mut items = vec![crit, transient, note(3, false, true), note(4, false, false)];
        // Opening the list: every popup leaves, critical ones included, and
        // nothing leaves the list (the transient one is still there to see).
        hand_over_to_list(&mut items);
        assert!(items.iter().all(|n| !n.popup));
        assert_eq!(items.iter().map(|n| n.id).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        // Arriving while it's open: listed, read, no popup.
        let mut fresh = note(5, false, true);
        arrive_in_list(&mut fresh);
        assert!(!fresh.popup && fresh.read);
        // Closing it: the seen transient one goes, the rest stay.
        assert_eq!(drop_seen_transient(&mut items), vec![2]);
        assert_eq!(items.iter().map(|n| n.id).collect::<Vec<_>>(), vec![1, 3, 4]);
    }

    #[test]
    fn dnd_hides_popups_but_keeps_critical() {
        let mut crit = note(1, false, true);
        crit.urgency = Urgency::Critical;
        let mut transient = note(2, false, true);
        transient.transient = true;
        let mut items = vec![crit, transient, note(3, false, true)];
        hide_popups(&mut items, true);
        assert_eq!(items.iter().map(|n| (n.id, n.popup)).collect::<Vec<_>>(), vec![(1, true), (3, false)]);
        let mut reasons = Vec::new();
        set_reason(&mut reasons, AutoDnd::Fullscreen, true);
        set_reason(&mut reasons, AutoDnd::Fullscreen, true);
        assert_eq!(reasons, vec![AutoDnd::Fullscreen]);
        set_reason(&mut reasons, AutoDnd::Fullscreen, false);
        assert!(reasons.is_empty());
    }

    #[test]
    fn legacy_history_entries_load() {
        let old = r#"[{"id":3,"app_name":"a","icon":"","summary":"s","body":"b","actions":[],"urgency":"normal","timestamp":1,"expire_timeout":-1,"read":true,"popup":false}]"#;
        let items: Vec<Notification> = serde_json::from_str(old).unwrap();
        assert_eq!(items[0].display_ms, 0);
        assert!(!items[0].transient && items[0].markup.is_empty());
        assert!(!items[0].own, "an entry saved before the mark is no one's own");
        assert!(items[0].note.is_empty() && !items[0].whole);
    }

    /// A service state for tests: nothing listens to its updates.
    fn shared(dedupe: bool) -> Server {
        let (updates, _) = async_channel::bounded(1);
        let (persist, _) = async_channel::bounded(1);
        let mut policy = Policy::default();
        policy.cfg.dedupe = dedupe;
        Server { shared: Arc::new(Shared { state: Mutex::new(NotificationsState::default()), policy: Mutex::new(policy), next_id: Mutex::new(0), chimes: Mutex::new(0), updates, persist, takeover: Mutex::new(None) }) }
    }

    /// Another app's notification over D-Bus, `replaces` one or not.
    fn from_app(server: &Server, replaces: u32, summary: &str) -> u32 {
        futures::executor::block_on(server.notify("Mandara updates".into(), replaces, String::new(), summary.into(), "b".into(), vec!["mandara.companion-install:agent".into(), "Open".into()], HashMap::new(), -1))
    }

    fn own(server: &Server, id: u32) -> bool {
        server.shared.state.lock().items.iter().find(|n| n.id == id).expect("kept").own
    }

    /// Only the shell's own posts are its own: never a D-Bus app's, also
    /// one replacing the shell's or folded into it as a repeat, and a
    /// repeat carries the newer post's mark.
    #[test]
    fn only_the_shells_posts_are_its_own() {
        let server = shared(false);
        let posted = |s: &Server, summary: &str| s.shared.insert(Draft { n: shell_post("Mandara updates".into(), String::new(), summary.into(), "b".into(), "n".into(), true, vec![("k".into(), "Install".into())]), transient_hint: false, suppress_sound: false, sound: None }, 0);
        let mine = posted(&server, "s");
        assert!(own(&server, mine), "the shell's post");
        let note = |id: u32| server.shared.state.lock().items.iter().find(|n| n.id == id).expect("kept").note.clone();
        let whole = |id: u32| server.shared.state.lock().items.iter().find(|n| n.id == id).expect("kept").whole;
        assert_eq!((note(mine).as_str(), whole(mine)), ("n", true));
        let theirs = from_app(&server, 0, "s");
        assert!(!own(&server, theirs), "an app's, whatever it calls itself");
        assert_eq!(from_app(&server, mine, "s"), mine);
        assert!(!own(&server, mine), "replaced by an app: no longer the shell's");
        assert!(note(mine).is_empty() && note(theirs).is_empty(), "an app has no note");
        assert!(!whole(mine) && !whole(theirs), "an app's body keeps its limit of lines");
        // A repeat folded in takes the newer post's mark, either way.
        let server = shared(true);
        let mine = posted(&server, "s");
        assert_eq!(from_app(&server, 0, "s"), mine, "folded in");
        assert!(!own(&server, mine));
        assert_eq!(posted(&server, "s"), mine);
        assert!(own(&server, mine));
    }

    /// A popup timing out keeps the shell's own buttons (it still answers
    /// them) and drops an app's.
    #[test]
    fn an_expired_popup_keeps_only_the_shells_buttons() {
        let button = || vec![("k".to_string(), "Install".to_string())];
        let mut items = vec![
            Notification { id: 1, own: true, popup: true, actions: button(), ..Default::default() },
            Notification { id: 2, popup: true, actions: button(), ..Default::default() },
        ];
        expire(&mut items, 1);
        expire(&mut items, 2);
        assert!(items.iter().all(|n| !n.popup));
        assert_eq!(items[0].actions, button(), "the shell's own");
        assert!(items[1].actions.is_empty(), "an app's");
    }
}
