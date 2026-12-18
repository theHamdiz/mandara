//! Privacy monitor: which apps are using the microphone, the camera or
//! sharing the screen right now. Each watcher runs only while its
//! indicator is enabled and costs nothing while nothing changes:
//!
//! - **Microphone**: PulseAudio-protocol source outputs (PipeWire's
//!   pipewire-pulse speaks it), re-read on `SOURCE_OUTPUT` events. Monitor
//!   sources (visualizers), peak meters, corked streams and Mandara itself
//!   don't count.
//! - **Camera**: inotify open / close events on `/dev/video*` (device nodes
//!   do report them) trigger a scan of `/proc/*/fd` for processes holding a
//!   video device. Without inotify the scan runs every
//!   `privacy.camera_poll_s` instead.
//! - **Screen sharing**: a D-Bus *monitor* connection watches the desktop
//!   portal's `ScreenCast` / `RemoteDesktop` `Start` calls, the portal's
//!   own `Response` and the sessions' `Close` / `Closed`, trusting only the
//!   portal and each session's creator (best effort: tools that use
//!   wlr-screencopy directly bypass the portal, and a share that started
//!   before the watcher isn't seen).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mandara_config::alerts::PrivacyConfig;
use parking_lot::Mutex;
use pulseaudio::protocol::{self, Command};
use regex::{Regex, RegexBuilder};
use serde::Serialize;

use crate::audio::Pulse;

/// Watcher threads check their stop flag at least this often.
const ALIVE_CHECK: Duration = Duration::from_secs(5);
/// Bursts of events (an app opening a device several times) settle first.
const SETTLE: Duration = Duration::from_millis(150);
/// Back-off before reconnecting to a vanished sound server / bus.
/// Granularity of interruptible waits on the watcher threads.
const ALIVE_SLICE: Duration = Duration::from_millis(250);
const RECONNECT: Duration = Duration::from_secs(3);
/// Reconnect delays grow up to this while the server stays away.
const RECONNECT_MAX: Duration = Duration::from_secs(60);
/// A portal request nobody answered is forgotten after this long.
const REQUEST_TTL: Duration = Duration::from_secs(3600);
/// Forgotten requests are swept at least this often, busy bus or not (a
/// full table also sweeps before it refuses a new one).
const EXPIRE_EVERY: Duration = Duration::from_secs(60);
/// Portal requests awaiting an answer, at most, per app (its own oldest
/// goes first) and overall (new ones are refused, never another app's
/// evicted).
const MAX_REQUESTS_PER_APP: usize = 8;
const MAX_REQUESTS: usize = 256;
/// States buffered for the UI.
const UPDATE_QUEUE: usize = 8;
const VIDEO_PREFIX: &str = "video";
const DEV: &str = "/dev";
#[cfg(not(target_os = "freebsd"))]
const PROC: &str = "/proc";
const PORTAL_PATH_REQUEST: &str = "/org/freedesktop/portal/desktop/request";
const PORTAL_PATH_SESSION: &str = "/org/freedesktop/portal/desktop/session";
/// The desktop portal's well-known bus name.
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
/// The bus itself (sender of `NameOwnerChanged`).
const BUS_NAME: &str = "org.freedesktop.DBus";
/// pavucontrol & co. open peak-detect streams to draw meters.
const PEAK_RESAMPLER: &str = "peaks";
/// Errors meaning the portal has no such object / method: a request it
/// answers so no longer exists there.
/// Portal response code for "the user allowed it".
const PORTAL_OK: u32 = 0;

/// One app using a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppUse {
    pub name: String,
    pub pid: Option<u32>,
    /// Icon name the app announced, if any.
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PrivacyState {
    pub microphone: Vec<AppUse>,
    pub camera: Vec<AppUse>,
    pub screen_share: Vec<AppUse>,
    /// Any app shares the screen, "Never report" lists aside: do not
    /// disturb follows this, while the lists above (what the indicators
    /// show) leave ignored apps out.
    #[serde(skip)]
    pub screen_in_use: bool,
}

impl PrivacyState {
    pub fn any(&self) -> bool {
        !(self.microphone.is_empty() && self.camera.is_empty() && self.screen_share.is_empty())
    }

    fn list_mut(&mut self, device: Device) -> &mut Vec<AppUse> {
        match device {
            Device::Microphone => &mut self.microphone,
            Device::Camera => &mut self.camera,
            Device::Screen => &mut self.screen_share,
        }
    }
}

/// What a watcher reports on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    Microphone,
    Camera,
    Screen,
}

impl Device {
    const COUNT: usize = 3;

    fn index(self) -> usize {
        self as usize
    }
}

/// Compiled ignore lists.
#[derive(Default)]
struct Ignore {
    microphone: Vec<Regex>,
    camera: Vec<Regex>,
    screen: Vec<Regex>,
}

fn compile(list: &[String]) -> Vec<Regex> {
    list.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).filter_map(|p| RegexBuilder::new(p).case_insensitive(true).build().or_else(|_| Regex::new(&regex::escape(p))).ok()).collect()
}

fn ignored(list: &[Regex], app: &AppUse) -> bool {
    list.iter().any(|re| re.is_match(&app.name))
}

/// What the watchers found, and whose findings still count.
#[derive(Default)]
struct Raw {
    state: PrivacyState,
    /// Per device, the generation of its current watcher. Starting a
    /// watcher advances it and stopping one retires it, so a watcher that
    /// was stopped or replaced (its thread can take a few seconds to
    /// notice) never writes over its replacement's findings.
    generation: [u64; Device::COUNT],
}

struct Shared {
    raw: Mutex<Raw>,
    ignore: Mutex<Ignore>,
    tx: async_channel::Sender<PrivacyState>,
    last: Mutex<Option<PrivacyState>>,
}

impl Shared {
    fn new(tx: async_channel::Sender<PrivacyState>) -> Self {
        Self { raw: Mutex::default(), ignore: Mutex::default(), tx, last: Mutex::new(None) }
    }

    /// Publishes the filtered state when it changed. `last` is held while
    /// the state is read, so two publishes can't send in the wrong order.
    fn publish(&self) {
        let mut last = self.last.lock();
        let state = {
            let raw = self.raw.lock();
            let ig = self.ignore.lock();
            PrivacyState {
                microphone: raw.state.microphone.iter().filter(|a| !ignored(&ig.microphone, a)).cloned().collect(),
                camera: raw.state.camera.iter().filter(|a| !ignored(&ig.camera, a)).cloned().collect(),
                screen_share: raw.state.screen_share.iter().filter(|a| !ignored(&ig.screen, a)).cloned().collect(),
                screen_in_use: !raw.state.screen_share.is_empty(),
            }
        };
        if last.as_ref() != Some(&state) {
            *last = Some(state.clone());
            let _ = self.tx.force_send(state);
        }
    }

    /// The monitor's own writes (`configure`).
    fn set(&self, f: impl FnOnce(&mut PrivacyState)) {
        f(&mut self.raw.lock().state);
        self.publish();
    }

    /// A new generation for `device`'s next watcher.
    fn advance(&self, device: Device) -> u64 {
        let mut raw = self.raw.lock();
        let generation = &mut raw.generation[device.index()];
        *generation = generation.wrapping_add(1);
        *generation
    }

    /// Ends `generation`'s right to write, if it is still `device`'s current one.
    fn retire(&self, device: Device, generation: u64) {
        let mut raw = self.raw.lock();
        let current = &mut raw.generation[device.index()];
        if *current == generation {
            *current = generation.wrapping_add(1);
        }
    }
}

/// A running watcher; dropping it stops its thread and retires its
/// generation, so nothing it finds afterwards is written.
struct Watcher {
    alive: Arc<AtomicBool>,
    shared: Arc<Shared>,
    device: Device,
    generation: u64,
}

impl Watcher {
    fn new(shared: &Arc<Shared>, device: Device) -> Self {
        let generation = shared.advance(device);
        Self { alive: Arc::new(AtomicBool::new(true)), shared: shared.clone(), device, generation }
    }

    /// The watcher thread's handle.
    fn writer(&self) -> Writer {
        Writer { shared: self.shared.clone(), alive: self.alive.clone(), device: self.device, generation: self.generation }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
        self.shared.retire(self.device, self.generation);
    }
}

/// A watcher thread's write access to its device's list. Writes count
/// only while its watcher is the device's current one.
struct Writer {
    shared: Arc<Shared>,
    alive: Arc<AtomicBool>,
    device: Device,
    generation: u64,
}

impl Writer {
    /// The watcher is still wanted.
    fn running(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    /// Replaces the device's list and publishes. Does nothing (`false`)
    /// once the watcher was stopped or replaced.
    fn set(&self, apps: Vec<AppUse>) -> bool {
        {
            let mut raw = self.shared.raw.lock();
            if raw.generation[self.device.index()] != self.generation {
                return false;
            }
            *raw.state.list_mut(self.device) = apps;
        }
        self.shared.publish();
        true
    }

    fn clear(&self) -> bool {
        self.set(Vec::new())
    }
}

/// Handle to the privacy monitor. Dropping it stops every watcher.
pub struct PrivacyMonitor {
    pub updates: async_channel::Receiver<PrivacyState>,
    shared: Arc<Shared>,
    mic: Option<Watcher>,
    camera: Option<Watcher>,
    screen: Option<Watcher>,
    camera_poll: Duration,
}

impl PrivacyMonitor {
    pub fn new(cfg: &PrivacyConfig) -> Self {
        let (tx, updates) = async_channel::bounded(UPDATE_QUEUE);
        let shared = Arc::new(Shared::new(tx));
        let mut m = Self { updates, shared, mic: None, camera: None, screen: None, camera_poll: Duration::ZERO };
        m.configure(cfg);
        m
    }

    /// Starts / stops watchers to match `cfg` and refreshes the ignore lists.
    pub fn configure(&mut self, cfg: &PrivacyConfig) {
        *self.shared.ignore.lock() = Ignore { microphone: compile(&cfg.ignore_microphone), camera: compile(&cfg.ignore_camera), screen: compile(&cfg.ignore_screen_share) };
        let on = cfg.indicators;
        let poll = Duration::from_secs(cfg.camera_poll_s.max(1));
        toggle(&mut self.mic, on && cfg.microphone, &self.shared, Device::Microphone, spawn_mic);
        if self.camera_poll != poll {
            // Replaced below: the old one's generation retires first.
            self.camera = None;
            self.camera_poll = poll;
        }
        toggle(&mut self.camera, on && cfg.camera, &self.shared, Device::Camera, |w| spawn_camera(w, poll));
        toggle(&mut self.screen, on && cfg.screen_share, &self.shared, Device::Screen, spawn_screen);
        // Clear what stopped being watched.
        let (mic, cam, scr) = (self.mic.is_some(), self.camera.is_some(), self.screen.is_some());
        self.shared.set(|s| {
            if !mic {
                s.microphone.clear();
            }
            if !cam {
                s.camera.clear();
            }
            if !scr {
                s.screen_share.clear();
            }
        });
    }
}

impl Drop for PrivacyMonitor {
    /// The watchers retire with it; closing the channel ends the UI's
    /// receiver once it has drained (it drops what is left as stale).
    fn drop(&mut self) {
        self.mic = None;
        self.camera = None;
        self.screen = None;
        self.shared.tx.close();
    }
}

/// Starts or stops one device's watcher. A started watcher gets a new
/// generation; a stopped one's generation retires. A watcher whose thread
/// could not start retires at once and leaves the slot empty: its list is
/// cleared and the next `configure` tries again.
fn toggle(slot: &mut Option<Watcher>, want: bool, shared: &Arc<Shared>, device: Device, start: impl FnOnce(Writer) -> std::io::Result<()>) {
    match (slot.is_some(), want) {
        (false, true) => {
            let watcher = Watcher::new(shared, device);
            match start(watcher.writer()) {
                Ok(()) => *slot = Some(watcher),
                Err(err) => tracing::warn!("privacy: the {device:?} watcher could not start: {err}"),
            }
        }
        (true, false) => *slot = None,
        _ => {}
    }
}

// ── Microphone ───────────────────────────────────────────────────────────

fn prop(props: &protocol::Props, p: protocol::Prop) -> Option<String> {
    props.get(p).map(|b| String::from_utf8_lossy(b.strip_suffix(&[0]).unwrap_or(b)).trim().to_string()).filter(|s| !s.is_empty())
}

fn read_mic(p: &mut Pulse) -> Result<Vec<AppUse>, String> {
    let sources: protocol::SourceInfoList = p.request(Command::GetSourceInfoList)?;
    let outputs: protocol::SourceOutputInfoList = p.request(Command::GetSourceOutputInfoList)?;
    let monitors: Vec<u32> = sources.iter().filter(|s| s.monitor_of_sink_index.is_some()).map(|s| s.index).collect();
    let me = std::process::id();
    let mut apps: Vec<AppUse> = Vec::new();
    for o in outputs {
        let pid = prop(&o.props, protocol::Prop::ApplicationProcessId).and_then(|p| p.parse::<u32>().ok());
        let peaks = o.resample_method.as_ref().is_some_and(|m| m.to_bytes() == PEAK_RESAMPLER.as_bytes());
        if monitors.contains(&o.source_index) || o.corked || peaks || pid == Some(me) {
            continue;
        }
        let name = prop(&o.props, protocol::Prop::ApplicationName).or_else(|| prop(&o.props, protocol::Prop::ApplicationProcessBinary)).unwrap_or_else(|| o.name.to_string_lossy().into_owned());
        if !apps.iter().any(|a| a.name == name) {
            apps.push(AppUse { name, pid, icon: prop(&o.props, protocol::Prop::ApplicationIconName) });
        }
    }
    Ok(apps)
}

fn spawn_mic(w: Writer) -> std::io::Result<()> {
    std::thread::Builder::new().name("mandara-privacy-mic".into()).spawn(move || {
        let mut backoff = crate::runtime::Backoff::new(RECONNECT, RECONNECT_MAX);
        let mut warned = false;
        while w.running() {
            let result = (|| -> Result<(), String> {
                let mut p = Pulse::connect("Mandara Shell (privacy)")?;
                let mut events = Pulse::connect("Mandara Shell (privacy events)")?;
                events.sock.get_ref().set_read_timeout(Some(ALIVE_CHECK)).map_err(|e| e.to_string())?;
                events.ack(Command::Subscribe(protocol::SubscriptionMask::SOURCE_OUTPUT | protocol::SubscriptionMask::SOURCE))?;
                let apps = read_mic(&mut p)?;
                w.set(apps);
                backoff.reset();
                warned = false;
                loop {
                    if !w.running() {
                        return Ok(());
                    }
                    match protocol::read_command_message(&mut events.sock, events.version) {
                        Ok((_, Command::SubscribeEvent(_))) => {
                            std::thread::sleep(SETTLE);
                            let apps = read_mic(&mut p)?;
                            w.set(apps);
                        }
                        Ok(_) => {}
                        Err(protocol::ProtocolError::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(e) => return Err(e.to_string()),
                    }
                }
            })();
            if let Err(err) = result {
                if std::mem::replace(&mut warned, true) {
                    tracing::debug!("privacy: microphone watcher: {err}");
                } else {
                    tracing::info!("privacy: microphone watcher: {err}; retrying with growing delays");
                }
                w.clear();
                // In slices, so stopping the watcher doesn't wait out the delay.
                let until = std::time::Instant::now() + backoff.next_delay();
                while w.running() && std::time::Instant::now() < until {
                    std::thread::sleep(ALIVE_SLICE);
                }
            }
        }
        // A no-op once stopped: the clear is `configure`'s, or the
        // replacement's list stands.
        w.clear();
    })?;
    Ok(())
}

// ── Camera ───────────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
fn video_devices() -> Vec<std::path::PathBuf> {
    let Ok(dir) = std::fs::read_dir(DEV) else { return Vec::new() };
    dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(VIDEO_PREFIX)).map(|e| e.path()).collect()
}

/// A process's short name (`kern.proc` on FreeBSD).
#[cfg(target_os = "freebsd")]
fn comm(pid: u32) -> Option<String> {
    crate::freebsd::procs::one(pid).map(|p| p.name).filter(|s| !s.is_empty())
}

/// A process's short name.
#[cfg(not(target_os = "freebsd"))]
fn comm(pid: u32) -> Option<String> {
    std::fs::read_to_string(Path::new(PROC).join(pid.to_string()).join("comm")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Processes (readable by us) holding a video device open.
#[cfg(not(target_os = "freebsd"))]
pub fn camera_users() -> Vec<AppUse> {
    let Ok(procs) = std::fs::read_dir(PROC) else { return Vec::new() };
    let mut apps: Vec<AppUse> = Vec::new();
    for entry in procs.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        // Other users' fd tables aren't readable: skipped cheaply.
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else { continue };
        let holds = fds.flatten().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|t| t.parent() == Some(Path::new(DEV)) && t.file_name().and_then(OsStr::to_str).is_some_and(|n| n.starts_with(VIDEO_PREFIX))));
        if holds && let Some(name) = comm(pid)
            && !apps.iter().any(|a| a.name == name) {
                apps.push(AppUse { name, pid: Some(pid), icon: None });
            }
    }
    apps
}

/// FreeBSD: processes (ours, or every one as root) holding a webcamd(8)
/// `/dev/video*` open, from `kern.proc.filedesc`.
#[cfg(target_os = "freebsd")]
pub fn camera_users() -> Vec<AppUse> {
    use crate::freebsd::procs;
    let mut apps: Vec<AppUse> = Vec::new();
    for p in procs::all().into_iter().filter(|p| !p.system) {
        let mut holds = false;
        procs::open_vnodes(p.pid, |path| holds |= path.parent() == Some(Path::new(DEV)) && path.file_name().and_then(OsStr::to_str).is_some_and(|n| n.starts_with(VIDEO_PREFIX)));
        if holds && !apps.iter().any(|a| a.name == p.name) {
            apps.push(AppUse { name: p.name, pid: Some(p.pid), icon: None });
        }
    }
    apps
}

fn spawn_camera(w: Writer, poll: Duration) -> std::io::Result<()> {
    std::thread::Builder::new().name("mandara-privacy-camera".into()).spawn(move || {
        let scan = |w: &Writer| {
            let users = camera_users();
            w.set(users);
        };
        scan(&w);
        match camera_inotify(&w, &scan) {
            Ok(()) => {}
            Err(err) => {
                tracing::info!("privacy: camera notifications unavailable ({err}); checking every {poll:?}");
                while w.running() {
                    std::thread::sleep(poll);
                    if w.running() {
                        scan(&w);
                    }
                }
            }
        }
        w.clear();
    })?;
    Ok(())
}

/// Device-node open notifications are inotify's; elsewhere the watcher
/// falls back to scanning on a timer.
#[cfg(not(target_os = "linux"))]
fn camera_inotify(_w: &Writer, _scan: &dyn Fn(&Writer)) -> Result<(), String> {
    Err("device open notifications need inotify".into())
}

/// Follows open / close of every `/dev/video*` (and devices appearing).
#[cfg(target_os = "linux")]
fn camera_inotify(w: &Writer, scan: &dyn Fn(&Writer)) -> Result<(), String> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).map_err(|e| e.to_string())?;
    let device_flags = WatchFlags::OPEN | WatchFlags::CLOSE_WRITE | WatchFlags::CLOSE_NOWRITE;
    let mut watched: HashMap<std::path::PathBuf, i32> = HashMap::new();
    let rewatch = |watched: &mut HashMap<std::path::PathBuf, i32>| {
        let now = video_devices();
        watched.retain(|p, _| now.contains(p));
        for dev in now {
            if !watched.contains_key(&dev)
                && let Ok(wd) = inotify::add_watch(&fd, &dev, device_flags)
            {
                watched.insert(dev, wd);
            }
        }
    };
    inotify::add_watch(&fd, DEV, WatchFlags::CREATE | WatchFlags::DELETE).map_err(|e| e.to_string())?;
    rewatch(&mut watched);
    let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 4096];
    let timeout = Timespec { tv_sec: ALIVE_CHECK.as_secs() as i64, tv_nsec: 0 };
    while w.running() {
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        if poll(&mut fds, Some(&timeout)).map_err(|e| e.to_string())? == 0 {
            continue;
        }
        // Drain, then let the burst settle before one scan.
        let mut devices_changed = false;
        let mut relevant = false;
        let mut reader = inotify::Reader::new(&fd, &mut buf);
        while let Ok(ev) = reader.next() {
            let name = ev.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if ev.events().intersects(ReadFlags::CREATE | ReadFlags::DELETE) {
                if name.starts_with(VIDEO_PREFIX) {
                    devices_changed = true;
                    relevant = true;
                }
            } else {
                relevant = true;
            }
        }
        if devices_changed {
            rewatch(&mut watched);
        }
        if relevant {
            std::thread::sleep(SETTLE);
            // Our own scan only reads links, it never opens the devices.
            scan(w);
        }
    }
    Ok(())
}

// ── Screen sharing ───────────────────────────────────────────────────────
//
// Any app on the session bus can send a message that looks like the
// portal's, so only authoritative ones change what counts as shared:
//
// - `Response`, `Session.Closed` and the replies to `Start` count only from
//   the portal itself: the bus-assigned unique name that owns
//   `org.freedesktop.portal.Desktop` right now (followed through the bus's
//   own `NameOwnerChanged`).
// - A `Start` (addressed to the portal, for a session on its caller's own
//   session path) only opens a pending request. The portal's reply to that
//   call names the request object it really answers on; until it arrives
//   (or if the bus doesn't deliver it) the path predicted from the
//   `handle_token` stands in, and two `Start`s predicting one path keep
//   neither prediction. A `Start` without a token waits for the reply.
// - The portal's `Response` on that request activates the session only
//   when it lists `streams`, which only a granted `Start` returns (another
//   call's answer doesn't, nor does a remote-desktop session that shares
//   no screen).
// - `Request.Close` and `Session.Close` calls count only from the request's
//   or session's own creator, addressed to the portal, and only without
//   arguments: the portal refuses any other (`Close` takes none), and a
//   refusal nobody waits for is never seen. A `Request.Close`
//   ends its request only once the portal's reply says it closed it: an
//   error (even "no such object", which a refusing backend can send too)
//   leaves the request, whose grant can still come, to its answer or
//   expiry, and so does a close that expects no reply. That is how
//   libportal and GDBus clients cancel a picker, so their cancelled
//   requests stay in the table until `REQUEST_TTL` (an hour): never shown
//   as sharing, and the first to go whenever a new request needs their
//   place (see below). A close the portal
//   completed before it answered the `Start` was about the predicted path:
//   it ends the request only if the reply names that path.
// - The portal restarting (or leaving) ends every session it held; an app
//   leaving ends its own.
// - Pending requests are bounded per app (one app's pile drops only its own:
//   a request it closed without waiting for the answer first, else its
//   oldest) and overall (a full table first forgets requests unanswered for
//   `REQUEST_TTL`, then any app's closed-without-an-answer request, then
//   the newcomer's own oldest, and only then refuses a new one instead of
//   evicting another app's live request).
//   The same expiry also runs on its own deadline, however busy the bus.
//
// A share that started before the watcher did is not seen: the bus offers
// no list of running screen casts (portal session objects don't say what
// they are for, global-shortcut sessions look the same).

#[derive(Clone, Debug)]
struct Session {
    sender: String,
    app: AppUse,
    active: bool,
}

/// A `Start` the portal hasn't answered yet.
#[derive(Clone, Debug)]
struct Pending {
    sender: String,
    session: String,
    /// The call's serial, until the portal's reply names its request.
    serial: Option<u32>,
    /// The request object the answer comes on: the portal's reply, else the
    /// path its token predicts.
    path: Option<String>,
    /// The serials of its creator's `Request.Close` calls whose replies are
    /// awaited (the newest [`MAX_CLOSES`]): only a successful close ends the
    /// request (a failed one leaves it exported, and a grant can still
    /// follow).
    closing: [Option<u32>; MAX_CLOSES],
    /// The portal closed the object on the predicted path before it
    /// answered the `Start`: the request ends if its reply names that path.
    closed: bool,
    /// Its creator closed it without asking for an answer, so nothing will
    /// say whether the close worked. It stays for the grant a refused
    /// close can still be followed by, but gives up its place before any
    /// live request does ([`Portal::make_room`]).
    abandoned: bool,
    at: Instant,
}

/// `Request.Close` calls followed per request; an app sending more has its
/// oldest unanswered one forgotten (the request then waits for its grant
/// or expiry).
const MAX_CLOSES: usize = 4;

impl Pending {
    /// Its creator's call `serial` (the `Start`, or a `Request.Close`)
    /// awaits the portal's reply.
    fn awaits(&self, serial: u32) -> bool {
        self.serial == Some(serial) || self.closing.contains(&Some(serial))
    }

    /// Follows its creator's `Request.Close` call `serial`. The slots stay
    /// newest first: it takes the first free one (shifting the newer ones
    /// along), and only a full set forgets its oldest.
    fn follow_close(&mut self, serial: u32) {
        if !self.closing.contains(&Some(serial)) {
            let end = self.closing.iter().position(Option::is_none).unwrap_or(MAX_CLOSES - 1);
            self.closing[..=end].rotate_right(1);
            self.closing[0] = Some(serial);
        }
    }
}

/// What a portal reply says.
#[derive(Debug)]
enum Answer {
    /// A method return; for `Start`, the request handle it names (when it
    /// reads as one).
    Done(Option<String>),
    /// An error. Its name can't tell a request the portal no longer has
    /// from a backend that refused, so it never ends a request.
    Failed,
}

/// One bus message the screen watcher saw, reduced to what it decides on.
/// `sender` is the bus-stamped unique name; nobody can forge it.
#[derive(Debug)]
enum PortalEvent {
    /// An app called `ScreenCast.Start` / `RemoteDesktop.Start`.
    Start { sender: String, destination: String, serial: u32, session: String, token: Option<String>, app: AppUse },
    /// A reply to the call `serial` of `destination` (a `Start` or a
    /// `Request.Close`).
    Reply { sender: String, destination: String, serial: u32, answer: Answer },
    /// A `Request.Response` signal; `streams`: its results list screen
    /// streams (only a granted `Start` has them).
    Response { sender: String, path: String, code: u32, streams: bool },
    /// A `Request.Close` method call, `serial` its own; `reply`: its caller
    /// expects an answer (without one, the portal sends none); `bare`: it
    /// carries no arguments, as `Close` takes none (see [`bare`]).
    RequestClose { sender: String, destination: String, serial: u32, path: String, reply: bool, bare: bool },
    /// A `Session.Close` method call; `bare` as for `RequestClose`.
    Close { sender: String, destination: String, path: String, bare: bool },
    /// A `Session.Closed` signal.
    Closed { sender: String, path: String },
    /// `NameOwnerChanged` (`new` is empty when the name was released).
    OwnerChanged { sender: String, name: String, new: String },
}

/// Bus-escaped unique name, as the portal puts it in object paths.
fn escaped(sender: &str) -> String {
    sender.trim_start_matches(':').replace('.', "_")
}

/// The request object path a `Start` with `token` is answered on.
fn request_path(sender: &str, token: &str) -> String {
    format!("{PORTAL_PATH_REQUEST}/{}/{token}", escaped(sender))
}

/// Session objects of `sender` live under this path.
fn session_prefix(sender: &str) -> String {
    format!("{PORTAL_PATH_SESSION}/{}/", escaped(sender))
}

/// What the portal has confirmed: its sessions and the `Start`s it still
/// has to answer.
#[derive(Default)]
struct Portal {
    /// The unique name that owns the portal's well-known name now.
    owner: Option<String>,
    /// Session path → session.
    sessions: HashMap<String, Session>,
    /// Oldest first.
    pending: Vec<Pending>,
}

impl Portal {
    fn new(owner: Option<String>) -> Self {
        Self { owner: owner.filter(|o| !o.is_empty()), ..Default::default() }
    }

    fn is_portal(&self, sender: &str) -> bool {
        self.owner.as_deref() == Some(sender)
    }

    fn addressed_to_portal(&self, destination: &str) -> bool {
        destination == PORTAL_NAME || self.is_portal(destination)
    }

    /// Whether a `Start` would be considered (its sender is looked up only then).
    fn considers_start(&self, sender: &str, destination: &str, session: &str) -> bool {
        self.addressed_to_portal(destination) && session.starts_with(&session_prefix(sender))
    }

    /// Whether a reply from `sender` to `destination`'s call `serial` is
    /// awaited (its body is read only then).
    fn awaits_reply(&self, sender: &str, destination: &str, serial: u32) -> bool {
        self.is_portal(sender) && self.pending.iter().any(|p| p.sender == destination && p.awaits(serial))
    }

    fn active(&self) -> Vec<AppUse> {
        let mut apps: Vec<AppUse> = Vec::new();
        for s in self.sessions.values().filter(|s| s.active) {
            if !apps.iter().any(|a| a.name == s.app.name) {
                apps.push(s.app.clone());
            }
        }
        apps.sort_by(|a, b| a.name.cmp(&b.name));
        apps
    }

    /// Drops what a gone session or request leaves behind: pending `Start`s
    /// of sessions that ended, and sessions nothing can confirm any more.
    fn tidy(&mut self) {
        let sessions = &self.sessions;
        self.pending.retain(|p| sessions.contains_key(&p.session));
        let pending = &self.pending;
        self.sessions.retain(|path, s| s.active || pending.iter().any(|p| &p.session == path));
    }

    /// A request nobody answered (nor a close of it) must not pin its entry.
    fn expire(&mut self, now: Instant) {
        let before = self.pending.len();
        self.pending.retain(|p| now.saturating_duration_since(p.at) < REQUEST_TTL);
        if self.pending.len() != before {
            self.tidy();
        }
    }

    /// Room for one more pending `Start` of `sender`. Forgotten requests
    /// go first. At its own limit, `sender` gives up a request it closed
    /// without an answer ([`Pending::abandoned`]), else its oldest. A full
    /// table then gives up any app's closed-without-an-answer request,
    /// else `sender`'s own oldest; another app's live ones never go.
    /// `false` when the table is full of other apps' live requests.
    fn make_room(&mut self, sender: &str, now: Instant) -> bool {
        if self.pending.len() >= MAX_REQUESTS {
            self.expire(now);
        }
        let own = |p: &Pending| p.sender == sender;
        if self.pending.iter().filter(|p| own(p)).count() >= MAX_REQUESTS_PER_APP {
            let i = self.pending.iter().position(|p| own(p) && p.abandoned).or_else(|| self.pending.iter().position(own));
            self.forget(i);
        }
        if self.pending.len() >= MAX_REQUESTS {
            let i = self.pending.iter().position(|p| p.abandoned).or_else(|| self.pending.iter().position(own));
            self.forget(i);
        }
        self.pending.len() < MAX_REQUESTS
    }

    /// Drops the pending request at `i`, if any, and what it leaves behind.
    fn forget(&mut self, i: Option<usize>) {
        if let Some(i) = i {
            self.pending.remove(i);
            self.tidy();
        }
    }

    /// Applies one message seen now; `true` when the active apps changed.
    #[cfg(test)]
    fn apply(&mut self, event: PortalEvent) -> bool {
        self.apply_at(event, Instant::now())
    }

    /// Applies one message seen at `now`; `true` when the active apps changed.
    fn apply_at(&mut self, event: PortalEvent, now: Instant) -> bool {
        let before = self.active();
        match event {
            PortalEvent::Start { sender, destination, serial, session, token, app } => {
                if !self.considers_start(&sender, &destination, &session) || !self.make_room(&sender, now) {
                    return false;
                }
                let mut path = token.map(|t| request_path(&sender, &t));
                // Two `Start`s predicting one path: only the portal's replies
                // can tell their answers apart.
                if let Some(p) = &path
                    && let Some(other) = self.pending.iter_mut().find(|o| o.path.as_ref() == Some(p))
                {
                    // A path the portal named stays; a prediction goes.
                    if other.serial.is_some() {
                        other.path = None;
                    }
                    path = None;
                }
                self.pending.push(Pending { sender: sender.clone(), session: session.clone(), serial: Some(serial), path, closing: [None; MAX_CLOSES], closed: false, abandoned: false, at: now });
                self.sessions.entry(session).or_insert(Session { sender, app, active: false });
            }
            PortalEvent::Reply { sender, destination, serial, answer } => {
                if !self.is_portal(&sender) {
                    return false;
                }
                let Some(i) = self.pending.iter().position(|p| p.sender == destination && p.awaits(serial)) else { return false };
                let p = &mut self.pending[i];
                if let Some(close) = p.closing.iter_mut().find(|c| **c == Some(serial)) {
                    // The answer to one of its creator's `Request.Close`s.
                    // Only a success ends the request: an error may come
                    // from a backend that refused, leaving it exported with
                    // its grant still to come (expiry ends it otherwise).
                    *close = None;
                    if matches!(answer, Answer::Done(_)) {
                        if p.serial.is_some() {
                            // The `Start` isn't answered yet: what closed is
                            // the predicted path, which its reply may not name.
                            p.closed = true;
                        } else {
                            self.pending.remove(i);
                            self.tidy();
                        }
                    }
                    return self.active() != before;
                }
                match answer {
                    Answer::Done(Some(handle)) => {
                        let predicted = self.pending[i].path.as_ref() == Some(&handle);
                        // The portal's word replaces any other prediction of
                        // that path.
                        for (j, other) in self.pending.iter_mut().enumerate() {
                            if j != i && other.path.as_ref() == Some(&handle) {
                                other.path = None;
                            }
                        }
                        let p = &mut self.pending[i];
                        if predicted && p.closed {
                            // The portal had already closed this very request.
                            self.pending.remove(i);
                            self.tidy();
                            return self.active() != before;
                        }
                        p.serial = None;
                        // Closes sent to the predicted path are not about
                        // the request the portal named instead.
                        if !predicted {
                            p.closing = [None; MAX_CLOSES];
                            p.closed = false;
                            p.abandoned = false;
                        }
                        p.path = Some(handle);
                    }
                    Answer::Done(None) | Answer::Failed => {
                        self.pending.remove(i);
                        self.tidy();
                    }
                }
            }
            PortalEvent::Response { sender, path, code, streams } => {
                if !self.is_portal(&sender) {
                    return false;
                }
                let Some(i) = self.pending.iter().position(|p| p.path.as_ref() == Some(&path)) else { return false };
                let p = self.pending.remove(i);
                if code == PORTAL_OK
                    && streams
                    && let Some(s) = self.sessions.get_mut(&p.session)
                {
                    s.active = true;
                }
                // A refused `Start`, or another call's answer: an
                // unconfirmed session goes; a running share stays.
                self.tidy();
            }
            PortalEvent::RequestClose { sender, destination, serial, path, reply, bare } => {
                // Only its creator closes it, and only the portal's reply
                // says whether it did: until then the request stands. A
                // close expecting no reply never says, so the request waits
                // for its answer or expiry, as the first to give up its
                // place.
                if !bare || !self.addressed_to_portal(&destination) {
                    return false;
                }
                let Some(p) = self.pending.iter_mut().find(|p| p.sender == sender && p.path.as_ref() == Some(&path)) else { return false };
                if reply {
                    p.follow_close(serial);
                } else {
                    p.abandoned = true;
                }
            }
            PortalEvent::Close { sender, destination, path, bare } => {
                let creator = self.sessions.get(&path).is_some_and(|s| s.sender == sender);
                if !bare || !creator || !self.addressed_to_portal(&destination) {
                    return false;
                }
                self.sessions.remove(&path);
                self.tidy();
            }
            PortalEvent::Closed { sender, path } => {
                if !self.is_portal(&sender) {
                    return false;
                }
                self.sessions.remove(&path);
                self.tidy();
            }
            PortalEvent::OwnerChanged { sender, name, new } => {
                // Only the bus itself announces owners.
                if sender != BUS_NAME {
                    return false;
                }
                if name == PORTAL_NAME {
                    let new = (!new.is_empty()).then_some(new);
                    if new != self.owner {
                        // A new portal knows none of the old one's sessions.
                        self.owner = new;
                        self.sessions.clear();
                        self.pending.clear();
                    }
                } else if new.is_empty() && name.starts_with(':') {
                    // The app left: its sessions and requests ended with it.
                    self.sessions.retain(|_, s| s.sender != name);
                    self.pending.retain(|p| p.sender != name);
                    self.tidy();
                }
            }
        }
        self.active() != before
    }
}

async fn sender_app(conn: &zbus::Connection, sender: &str) -> AppUse {
    let pid = async {
        let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
        let name = zbus::names::BusName::try_from(sender.to_string()).ok()?;
        dbus.get_connection_unix_process_id(name).await.ok()
    }
    .await;
    let name = pid.and_then(comm).unwrap_or_else(|| sender.to_string());
    AppUse { name, pid, icon: None }
}

/// The portal's current unique name (`None` while it isn't running). Any
/// other failure is an error: guessing "not running" would ignore every
/// answer of a portal that is.
async fn portal_owner(conn: &zbus::Connection) -> zbus::Result<Option<String>> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await?;
    match dbus.get_name_owner(zbus::names::BusName::try_from(PORTAL_NAME)?).await {
        Ok(owner) => Ok(Some(owner.to_string())),
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Runs on the shared executor (spawning there cannot fail).
fn spawn_screen(w: Writer) -> std::io::Result<()> {
    crate::runtime::spawn("privacy-screen", async move {
        let mut backoff = crate::runtime::Backoff::new(RECONNECT, RECONNECT_MAX);
        let mut warned = false;
        while w.running() {
            let started = std::time::Instant::now();
            if let Err(err) = watch_portal(&w, || {}).await {
                if std::mem::replace(&mut warned, true) {
                    tracing::debug!("privacy: screen-share watcher: {err}");
                } else {
                    tracing::info!("privacy: screen-share watcher: {err}; retrying with growing delays");
                }
            }
            w.clear();
            if started.elapsed() > RECONNECT_MAX {
                // It ran for a while: a fresh failure, not a retry storm.
                backoff.reset();
                warned = false;
            }
            if w.running() {
                crate::runtime::sleep(backoff.next_delay()).await;
            }
        }
    });
    Ok(())
}

/// A `Close` call with no arguments, the only kind the portal accepts.
/// Another is refused, and a caller that expects no reply never sees it.
fn bare(msg: &zbus::Message) -> bool {
    *msg.body().signature() == zbus::zvariant::Signature::Unit
}

/// Watches the portal until the watcher stops or the bus fails. `ready`
/// runs once the match rules are installed and the portal's owner is
/// known: every `Start` sent after it is seen.
async fn watch_portal(w: &Writer, ready: impl FnOnce()) -> zbus::Result<()> {
    use futures::{FutureExt as _, StreamExt as _};
    // A normal connection for lookups; a separate one becomes the monitor.
    let lookup = crate::runtime::session().await?;
    let monitor = crate::runtime::connect(zbus::connection::Builder::session()?).await?;
    let rule = |kind: zbus::message::Type, iface: &'static str, member: &'static str| -> zbus::Result<zbus::MatchRule<'static>> {
        Ok(zbus::MatchRule::builder().msg_type(kind).interface(iface)?.member(member)?.build())
    };
    // The portal's replies (a well-known sender matches its current owner).
    let replies = |kind: zbus::message::Type| -> zbus::Result<zbus::MatchRule<'static>> { Ok(zbus::MatchRule::builder().msg_type(kind).sender(PORTAL_NAME)?.build()) };
    use zbus::message::Type::{Error, MethodCall, MethodReturn, Signal};
    let rules = vec![
        rule(MethodCall, "org.freedesktop.portal.ScreenCast", "Start")?,
        rule(MethodCall, "org.freedesktop.portal.RemoteDesktop", "Start")?,
        replies(MethodReturn)?,
        replies(Error)?,
        rule(MethodCall, "org.freedesktop.portal.Request", "Close")?,
        rule(MethodCall, "org.freedesktop.portal.Session", "Close")?,
        rule(Signal, "org.freedesktop.portal.Session", "Closed")?,
        rule(Signal, "org.freedesktop.portal.Request", "Response")?,
        rule(Signal, "org.freedesktop.DBus", "NameOwnerChanged")?,
    ];
    zbus::fdo::MonitoringProxy::new(&monitor).await?.become_monitor(&rules, 0).await?;
    let mut stream = zbus::MessageStream::from(monitor).fuse();
    // Asked once the monitor runs: owner changes from here on arrive in
    // order on the stream.
    let mut portal = Portal::new(portal_owner(&lookup).await?);
    ready();
    // A deadline of its own: a busy bus (messages more often than the idle
    // check) must not put the sweep off.
    let mut expire_at = Instant::now() + EXPIRE_EVERY;
    loop {
        let msg = futures::select! {
            m = stream.next() => match m { Some(Ok(m)) => Some(m), Some(Err(e)) => return Err(e), None => return Ok(()) },
            _ = crate::runtime::sleep(ALIVE_CHECK).fuse() => None,
        };
        // A stopped watcher stops at once, also on a busy bus.
        if !w.running() {
            return Ok(());
        }
        let now = Instant::now();
        if now >= expire_at {
            portal.expire(now);
            expire_at = now + EXPIRE_EVERY;
        }
        let Some(msg) = msg else { continue };
        let header = msg.header();
        // Every portal reply on the bus arrives here: only the awaited ones
        // are looked at further (checked before anything is copied).
        if matches!(header.message_type(), MethodReturn | Error) {
            let awaited = match (header.sender(), header.destination(), header.reply_serial()) {
                (Some(from), Some(to), Some(serial)) => portal.awaits_reply(from.as_str(), to.as_str(), serial.get()),
                _ => false,
            };
            if !awaited {
                continue;
            }
        }
        let member = header.member().map(|m| m.as_str().to_string()).unwrap_or_default();
        let interface = header.interface().map(|i| i.as_str().to_string()).unwrap_or_default();
        let sender = header.sender().map(|s| s.as_str().to_string()).unwrap_or_default();
        let destination = header.destination().map(|d| d.as_str().to_string()).unwrap_or_default();
        let path = header.path().map(|p| p.as_str().to_string()).unwrap_or_default();
        let event = match (header.message_type(), member.as_str()) {
            (MethodCall, "Start") => {
                type StartArgs = (zbus::zvariant::OwnedObjectPath, String, HashMap<String, zbus::zvariant::OwnedValue>);
                let Ok((session, _parent, options)) = msg.body().deserialize::<StartArgs>() else { continue };
                let token = options.get("handle_token").and_then(|v| String::try_from(v.try_clone().ok()?).ok());
                let session = session.as_str().to_string();
                if !portal.considers_start(&sender, &destination, &session) {
                    continue;
                }
                let serial = header.primary().serial_num().get();
                let app = sender_app(&lookup, &sender).await;
                PortalEvent::Start { sender, destination, serial, session, token, app }
            }
            (kind @ (MethodReturn | Error), _) => {
                let Some(serial) = header.reply_serial().map(|s| s.get()) else { continue };
                if !portal.awaits_reply(&sender, &destination, serial) {
                    continue;
                }
                let answer = if kind == MethodReturn {
                    Answer::Done(msg.body().deserialize::<(zbus::zvariant::OwnedObjectPath,)>().ok().map(|(h,)| h.as_str().to_string()))
                } else {
                    Answer::Failed
                };
                PortalEvent::Reply { sender, destination, serial, answer }
            }
            (Signal, "Response") => {
                let (code, streams) = msg.body().deserialize::<(u32, HashMap<String, zbus::zvariant::OwnedValue>)>().map(|(c, results)| (c, results.contains_key("streams"))).unwrap_or((u32::MAX, false));
                PortalEvent::Response { sender, path, code, streams }
            }
            (MethodCall, "Close") if interface == "org.freedesktop.portal.Request" => {
                let reply = !header.primary().flags().contains(zbus::message::Flags::NoReplyExpected);
                PortalEvent::RequestClose { sender, destination, serial: header.primary().serial_num().get(), path, reply, bare: bare(&msg) }
            }
            (MethodCall, "Close") => PortalEvent::Close { sender, destination, path, bare: bare(&msg) },
            (Signal, "Closed") => PortalEvent::Closed { sender, path },
            (Signal, "NameOwnerChanged") => {
                let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else { continue };
                PortalEvent::OwnerChanged { sender, name, new }
            }
            _ => continue,
        };
        if portal.apply_at(event, Instant::now()) && !w.set(portal.active()) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_paths_follow_the_portal_convention() {
        assert_eq!(request_path(":1.234", "mandara7"), "/org/freedesktop/portal/desktop/request/1_234/mandara7");
    }

    const OWNER: &str = ":1.10";
    const APP: &str = ":1.42";
    const ROGUE: &str = ":1.66";

    fn session(of: &str, token: &str) -> String {
        format!("{}{token}", session_prefix(of))
    }

    /// `sender`'s call `serial`: `ScreenCast.Start` on `session`.
    fn start_call(sender: &str, session: &str, token: Option<&str>, serial: u32) -> PortalEvent {
        PortalEvent::Start { sender: sender.into(), destination: PORTAL_NAME.into(), serial, session: session.into(), token: token.map(Into::into), app: app(sender) }
    }

    /// The portal's reply to `to`'s call `serial`, naming `handle` (`None`:
    /// an error).
    fn reply(sender: &str, to: &str, serial: u32, handle: Option<&str>) -> PortalEvent {
        let answer = match handle {
            Some(h) => Answer::Done(Some(h.into())),
            None => Answer::Failed,
        };
        PortalEvent::Reply { sender: sender.into(), destination: to.into(), serial, answer }
    }

    /// The portal's answer on `path` (granted `Start`s list their streams).
    fn answer(sender: &str, path: &str, code: u32) -> PortalEvent {
        PortalEvent::Response { sender: sender.into(), path: path.into(), code, streams: code == PORTAL_OK }
    }

    fn response(sender: &str, of: &str, token: &str, code: u32) -> PortalEvent {
        answer(sender, &request_path(of, token), code)
    }

    /// A portal owned by `OWNER` with `APP` sharing its screen.
    fn sharing() -> (Portal, String) {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        assert!(!p.apply(start_call(APP, &s, Some("r1"), 1)), "asking alone shares nothing");
        assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
        assert_eq!(p.active(), vec![app(APP)]);
        (p, s)
    }

    #[test]
    fn only_the_portal_confirms_or_ends_a_share() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        // Anyone else "answering" the request is ignored…
        assert!(!p.apply(response(ROGUE, APP, "r1", PORTAL_OK)));
        assert!(!p.apply(response(APP, APP, "r1", PORTAL_OK)));
        assert!(p.active().is_empty());
        // …and the portal's own answer still finds its request.
        assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
        // A forged Closed doesn't end the share; the portal's does.
        assert!(!p.apply(PortalEvent::Closed { sender: ROGUE.into(), path: s.clone() }));
        assert_eq!(p.active(), vec![app(APP)]);
        assert!(p.apply(PortalEvent::Closed { sender: OWNER.into(), path: s }));
        assert!(p.active().is_empty());
    }

    #[test]
    fn a_start_without_a_token_follows_the_handle_the_portal_returns() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let handle = format!("{PORTAL_PATH_REQUEST}/1_42/portal7");
        p.apply(start_call(APP, &s, None, 5));
        // Only the portal's reply to that very call names the request.
        assert!(!p.apply(reply(ROGUE, APP, 5, Some(&handle))));
        assert!(!p.apply(reply(OWNER, APP, 6, Some(&handle))));
        assert!(!p.apply(reply(OWNER, ROGUE, 5, Some(&handle))));
        assert!(!p.apply(answer(OWNER, &handle, PORTAL_OK)), "not named yet");
        assert!(!p.apply(reply(OWNER, APP, 5, Some(&handle))));
        assert!(p.apply(answer(OWNER, &handle, PORTAL_OK)));
        assert_eq!(p.active(), vec![app(APP)]);
    }

    #[test]
    fn the_returned_handle_replaces_the_predicted_one() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let handle = format!("{PORTAL_PATH_REQUEST}/1_42/elsewhere");
        p.apply(start_call(APP, &s, Some("r1"), 9));
        p.apply(reply(OWNER, APP, 9, Some(&handle)));
        assert!(!p.apply(response(OWNER, APP, "r1", PORTAL_OK)), "the prediction no longer stands");
        assert!(p.apply(answer(OWNER, &handle, PORTAL_OK)));
        // An error reply ends the call and its session.
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply(start_call(APP, &s, Some("r2"), 3));
        assert!(!p.apply(reply(OWNER, APP, 3, None)));
        assert!(p.pending.is_empty() && p.sessions.is_empty());
    }

    #[test]
    fn only_a_sessions_creator_closes_it() {
        let (mut p, s) = sharing();
        let close = |sender: &str, destination: &str| PortalEvent::Close { sender: sender.into(), destination: destination.into(), path: s.clone(), bare: true };
        assert!(!p.apply(close(ROGUE, PORTAL_NAME)));
        assert!(!p.apply(close(OWNER, PORTAL_NAME)));
        // The creator's call to somebody else isn't a portal call.
        assert!(!p.apply(close(APP, ":1.77")));
        assert_eq!(p.active(), vec![app(APP)]);
        assert!(p.apply(close(APP, OWNER)));
        assert!(p.active().is_empty());
    }

    #[test]
    fn only_a_requests_creator_closes_it() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        let close = |sender: &str, destination: &str, serial: u32| PortalEvent::RequestClose { sender: sender.into(), destination: destination.into(), serial, path: path.clone(), reply: true, bare: true };
        p.apply(close(ROGUE, PORTAL_NAME, 2));
        p.apply(close(APP, ":1.77", 2));
        assert_eq!(p.pending.len(), 1);
        assert!(!p.awaits_reply(OWNER, ROGUE, 2) && !p.awaits_reply(OWNER, APP, 2), "nobody else's close is followed");
        // The picker was dismissed: once the portal confirms the close, the
        // request and its session are gone.
        p.apply(close(APP, PORTAL_NAME, 3));
        assert_eq!(p.pending.len(), 1, "a close stands only once the portal confirms it");
        assert!(p.awaits_reply(OWNER, APP, 3));
        p.apply(PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial: 3, answer: Answer::Done(None) });
        assert!(p.pending.is_empty() && p.sessions.is_empty());
        assert!(!p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
    }

    #[test]
    fn a_failed_request_close_keeps_the_request_for_its_grant() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        let close = |serial: u32| PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial, path: path.clone(), reply: true, bare: true };
        let failed = |sender: &str, serial: u32| PortalEvent::Reply { sender: sender.into(), destination: APP.into(), serial, answer: Answer::Failed };
        p.apply(close(2));
        // Somebody else's error reply to that serial changes nothing…
        assert!(!p.apply(failed(ROGUE, 2)));
        assert_eq!(p.pending.len(), 1);
        // …the backend refusing the close leaves the request exported, and
        // its grant still shares the screen.
        assert!(!p.apply(failed(OWNER, 2)));
        assert_eq!(p.pending.len(), 1);
        assert!(!p.awaits_reply(OWNER, APP, 2), "that close is answered");
        assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
        assert_eq!(p.active(), vec![app(APP)]);
        // Whatever error answers a close of a named request (a backend's
        // "no such method" reads like the portal having no such request),
        // the request waits for its grant, or expiry.
        let t0 = Instant::now();
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply_at(start_call(APP, &s, Some("r1"), 1), t0);
        p.apply_at(reply(OWNER, APP, 1, Some(&path)), t0);
        p.apply_at(close(4), t0);
        p.apply_at(failed(OWNER, 4), t0);
        assert_eq!(p.pending.len(), 1);
        p.expire(t0 + REQUEST_TTL);
        assert!(p.pending.is_empty() && p.sessions.is_empty());
        // A close that never gets its reply still expires with its request.
        let t0 = Instant::now();
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply_at(start_call(APP, &s, Some("r1"), 1), t0);
        p.apply_at(close(5), t0);
        p.expire(t0 + REQUEST_TTL - Duration::from_secs(1));
        assert_eq!(p.pending.len(), 1);
        p.expire(t0 + REQUEST_TTL);
        assert!(p.pending.is_empty() && p.sessions.is_empty());
        // A close of the predicted path, before the portal named another
        // one, is not a close of the named request: the error that answers
        // it leaves the request to its grant.
        let mut p = Portal::new(Some(OWNER.into()));
        let handle = format!("{PORTAL_PATH_REQUEST}/1_42/elsewhere");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(close(6));
        p.apply(reply(OWNER, APP, 1, Some(&handle)));
        assert!(!p.awaits_reply(OWNER, APP, 6), "that close is no longer followed");
        assert!(!p.apply(failed(OWNER, 6)));
        assert_eq!(p.pending.len(), 1);
        assert!(p.apply(answer(OWNER, &handle, PORTAL_OK)));
        // Nor does its success end the request the portal named.
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(close(7));
        p.apply(reply(OWNER, APP, 1, Some(&handle)));
        p.apply(PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial: 7, answer: Answer::Done(None) });
        assert_eq!(p.pending.len(), 1);
        assert!(p.apply(answer(OWNER, &handle, PORTAL_OK)));
    }

    #[test]
    fn a_close_racing_the_start_answer_cannot_hide_the_grant() {
        // The app closes its request before the portal answered the
        // `Start`: the portal may not have exported it yet, so its "no such
        // object" doesn't end the request, and the grant still shows.
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial: 2, path: path.clone(), reply: true, bare: true });
        assert!(!p.apply(PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial: 2, answer: Answer::Failed }));
        assert_eq!(p.pending.len(), 1, "an early close's error leaves the request");
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
        assert_eq!(p.active(), vec![app(APP)]);
    }

    #[test]
    fn an_early_close_of_the_predicted_request_ends_it_once_confirmed() {
        // Cancelled at once, before the portal's `Start` reply named the
        // very path the token predicted: the close's success ends it.
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial: 2, path: path.clone(), reply: true, bare: true });
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        assert!(p.awaits_reply(OWNER, APP, 2), "the close is still followed");
        p.apply(PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial: 2, answer: Answer::Done(None) });
        assert!(p.pending.is_empty() && p.sessions.is_empty());
    }

    /// A close succeeding before the `Start` reply closed the predicted
    /// path: the request ends if the reply names that path, and otherwise
    /// (the token was in use, so the portal chose another) stays for its
    /// grant.
    #[test]
    fn an_early_close_that_succeeds_waits_for_the_start_reply() {
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        let closed = |p: &mut Portal| {
            p.apply(start_call(APP, &s, Some("r1"), 1));
            p.apply(PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial: 2, path: path.clone(), reply: true, bare: true });
            p.apply(PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial: 2, answer: Answer::Done(None) });
            assert_eq!(p.pending.len(), 1, "the reply still has to match it");
        };
        let mut p = Portal::new(Some(OWNER.into()));
        closed(&mut p);
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        assert!(p.pending.is_empty() && p.sessions.is_empty(), "the very request was closed");
        let mut p = Portal::new(Some(OWNER.into()));
        closed(&mut p);
        let handle = format!("{PORTAL_PATH_REQUEST}/1_42/elsewhere");
        p.apply(reply(OWNER, APP, 1, Some(&handle)));
        assert!(p.apply(answer(OWNER, &handle, PORTAL_OK)), "the request the portal named is granted");
    }

    /// Several closes before the answer: whichever the portal completes
    /// ends the request, the others' errors notwithstanding.
    #[test]
    fn any_close_the_portal_completes_ends_the_request() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        let close = |serial: u32| PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial, path: path.clone(), reply: true, bare: true };
        let answered = |serial: u32, answer: Answer| PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial, answer };
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(close(2));
        p.apply(close(3));
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        p.apply(answered(3, Answer::Failed));
        assert_eq!(p.pending.len(), 1);
        p.apply(answered(2, Answer::Done(None)));
        assert!(p.pending.is_empty() && p.sessions.is_empty());
        // Followed closes are bounded: past MAX_CLOSES the oldest goes.
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply(start_call(APP, &s, Some("r1"), 1));
        for serial in 2..3 + MAX_CLOSES as u32 {
            p.apply(close(serial));
        }
        assert!(!p.awaits_reply(OWNER, APP, 2), "the oldest is forgotten");
        assert!((3..3 + MAX_CLOSES as u32).all(|serial| p.awaits_reply(OWNER, APP, serial)));
    }

    /// A close answered from the middle frees its slot: the next close
    /// takes it rather than forgetting one still awaited, and a full set
    /// still forgets its oldest.
    #[test]
    fn an_answered_close_frees_its_slot_for_the_next() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        let close = |serial: u32| PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial, path: path.clone(), reply: true, bare: true };
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        let first = 2;
        let last = first + MAX_CLOSES as u32 - 1;
        for serial in first..=last {
            p.apply(close(serial));
        }
        // One between the oldest and the newest is refused…
        p.apply(PortalEvent::Reply { sender: OWNER.into(), destination: APP.into(), serial: first + 1, answer: Answer::Failed });
        assert!(!p.awaits_reply(OWNER, APP, first + 1));
        // …so the next close keeps every other one followed.
        p.apply(close(last + 1));
        let awaited = |p: &Portal| (first..=last + 2).filter(|&n| p.awaits_reply(OWNER, APP, n)).collect::<Vec<_>>();
        let mut expected: Vec<u32> = (first..=last + 1).filter(|&n| n != first + 1).collect();
        assert_eq!(awaited(&p), expected);
        // Full again: the oldest goes.
        p.apply(close(last + 2));
        expected.remove(0);
        expected.push(last + 2);
        assert_eq!(awaited(&p), expected);
        assert_eq!(p.pending.len(), 1);
    }

    /// No reply means no word on whether the close worked: a backend can
    /// refuse it and grant the request after, so the request waits for its
    /// answer or expiry.
    #[test]
    fn a_close_expecting_no_reply_leaves_the_request_to_its_grant() {
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        let close = |serial: u32| PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial, path: path.clone(), reply: false, bare: true };
        for answered_first in [false, true] {
            let t0 = Instant::now();
            let mut p = Portal::new(Some(OWNER.into()));
            p.apply_at(start_call(APP, &s, Some("r1"), 1), t0);
            if answered_first {
                p.apply_at(reply(OWNER, APP, 1, Some(&path)), t0);
            }
            p.apply_at(close(2), t0);
            assert_eq!(p.pending.len(), 1);
            assert!(!p.awaits_reply(OWNER, APP, 2), "no reply is coming");
            if !answered_first {
                p.apply_at(reply(OWNER, APP, 1, Some(&path)), t0);
            }
            // The grant after it still shares the screen…
            assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
            assert_eq!(p.active(), vec![app(APP)]);
        }
        // …and without one the request expires.
        let t0 = Instant::now();
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply_at(start_call(APP, &s, Some("r1"), 1), t0);
        p.apply_at(reply(OWNER, APP, 1, Some(&path)), t0);
        p.apply_at(close(2), t0);
        p.expire(t0 + REQUEST_TTL);
        assert!(p.pending.is_empty() && p.sessions.is_empty());
    }

    /// A `Close` with arguments is refused by the portal, unseen when no
    /// reply is expected: it neither ends a request whose grant can still
    /// come nor a running share.
    #[test]
    fn a_close_with_arguments_hides_no_share() {
        let mut p = Portal::new(Some(OWNER.into()));
        let s = session(APP, "s1");
        let path = request_path(APP, "r1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        p.apply(reply(OWNER, APP, 1, Some(&path)));
        for reply in [false, true] {
            assert!(!p.apply(PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial: 2, path: path.clone(), reply, bare: false }));
            assert_eq!(p.pending.len(), 1, "reply={reply}");
            assert!(!p.awaits_reply(OWNER, APP, 2));
        }
        assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)));
        assert_eq!(p.active(), vec![app(APP)]);
        // Nor does a `Session.Close` with arguments end the share.
        assert!(!p.apply(PortalEvent::Close { sender: APP.into(), destination: PORTAL_NAME.into(), path: s.clone(), bare: false }));
        assert_eq!(p.active(), vec![app(APP)]);
    }

    #[test]
    fn only_a_close_without_arguments_is_bare() {
        let close = |message: zbus::Result<zbus::Message>| bare(&message.unwrap());
        let call = || zbus::Message::method_call("/org/freedesktop/portal/desktop/request/1_42/r1", "Close").unwrap();
        assert!(close(call().build(&())));
        assert!(!close(call().build(&("x",))));
        assert!(!close(call().build(&(0u32,))));
    }

    #[test]
    fn a_forged_start_neither_shares_nor_hides_a_share() {
        let (mut p, s) = sharing();
        // Another app naming the running session (it isn't on its path)…
        assert!(!p.apply(start_call(ROGUE, &s, Some("r9"), 1)));
        assert!(!p.apply(response(OWNER, ROGUE, "r9", 2)));
        assert_eq!(p.active(), vec![app(APP)]);
        // …or sending its Start past the portal is ignored.
        let own = session(ROGUE, "s2");
        let past = PortalEvent::Start { sender: ROGUE.into(), destination: ":1.77".into(), serial: 2, session: own, token: Some("r2".into()), app: app(ROGUE) };
        assert!(!p.apply(past));
        assert!(!p.apply(response(OWNER, ROGUE, "r2", PORTAL_OK)));
        assert_eq!(p.active(), vec![app(APP)]);
        // A refused second Start on a running session leaves it running.
        p.apply(start_call(APP, &s, Some("r3"), 2));
        assert!(!p.apply(response(OWNER, APP, "r3", 1)));
        assert_eq!(p.active(), vec![app(APP)]);
    }

    #[test]
    fn another_calls_answer_on_a_starts_token_shares_nothing() {
        let mut p = Portal::new(Some(OWNER.into()));
        // A Start the portal rejects (no such session), then a harmless
        // call reusing its token: the portal's real, successful answer
        // lists no streams, so nothing is shared, and the session goes.
        let fake = session(ROGUE, "zz");
        p.apply(start_call(ROGUE, &fake, Some("t"), 1));
        let other = PortalEvent::Response { sender: OWNER.into(), path: request_path(ROGUE, "t"), code: PORTAL_OK, streams: false };
        assert!(!p.apply(other));
        assert!(p.active().is_empty());
        assert!(p.sessions.is_empty() && p.pending.is_empty());
        // Two Starts predicting one path: neither prediction stands…
        let real = session(ROGUE, "yy");
        p.apply(start_call(ROGUE, &fake, Some("u"), 2));
        p.apply(start_call(ROGUE, &real, Some("u"), 3));
        assert!(!p.apply(response(OWNER, ROGUE, "u", PORTAL_OK)));
        // …until the portal's reply says which call it is.
        p.apply(reply(OWNER, ROGUE, 3, Some(&request_path(ROGUE, "u"))));
        assert!(p.apply(response(OWNER, ROGUE, "u", PORTAL_OK)));
        assert_eq!(p.sessions.iter().filter(|(_, s)| s.active).map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec![real.as_str()]);
    }

    #[test]
    fn one_apps_pile_never_pushes_out_anothers_picker() {
        let mut p = Portal::new(Some(OWNER.into()));
        // A live picker…
        let s = session(APP, "s1");
        p.apply(start_call(APP, &s, Some("r1"), 1));
        // …then another app floods Starts: it only drops its own oldest.
        for i in 0..100 {
            p.apply(start_call(ROGUE, &session(ROGUE, &format!("s{i}")), Some(&format!("r{i}")), i + 1));
        }
        assert_eq!(p.pending.iter().filter(|q| q.sender == ROGUE).count(), MAX_REQUESTS_PER_APP);
        assert_eq!(p.sessions.len(), MAX_REQUESTS_PER_APP + 1);
        assert!(p.apply(response(OWNER, APP, "r1", PORTAL_OK)), "the picker granted later still counts");
        // A full table refuses newcomers rather than evict anyone.
        let mut p = Portal::new(Some(OWNER.into()));
        for a in 0..MAX_REQUESTS / MAX_REQUESTS_PER_APP {
            let who = format!(":2.{a}");
            for i in 0..MAX_REQUESTS_PER_APP {
                p.apply(start_call(&who, &session(&who, &format!("s{i}")), Some(&format!("r{i}")), i as u32 + 1));
            }
        }
        assert_eq!(p.pending.len(), MAX_REQUESTS);
        let late = ":3.1";
        p.apply(start_call(late, &session(late, "s"), Some("r"), 1));
        assert_eq!(p.pending.len(), MAX_REQUESTS);
        assert!(p.pending.iter().all(|q| q.sender != late));
        // Somebody already in it makes room from its own.
        p.apply(start_call(":2.0", &session(":2.0", "new"), Some("new"), 99));
        assert_eq!(p.pending.len(), MAX_REQUESTS);
        assert_eq!(p.pending.iter().filter(|q| q.sender == ":2.0").count(), MAX_REQUESTS_PER_APP);
    }

    #[test]
    fn forgotten_requests_make_room_in_a_full_table() {
        // A table filled with requests nobody answered (the bus never went
        // quiet long enough for an idle sweep)…
        let t0 = Instant::now();
        let mut p = Portal::new(Some(OWNER.into()));
        for a in 0..MAX_REQUESTS / MAX_REQUESTS_PER_APP {
            let who = format!(":2.{a}");
            for i in 0..MAX_REQUESTS_PER_APP {
                p.apply_at(start_call(&who, &session(&who, &format!("s{i}")), Some(&format!("r{i}")), i as u32 + 1), t0);
            }
        }
        assert_eq!(p.pending.len(), MAX_REQUESTS);
        // …still refuses a newcomer while they are live…
        let late = ":3.1";
        let just_before = t0 + REQUEST_TTL - Duration::from_secs(1);
        p.apply_at(start_call(late, &session(late, "s"), Some("r"), 1), just_before);
        assert!(p.pending.iter().all(|q| q.sender != late));
        // …but once they have expired, the newcomer's Start reclaims them
        // and its grant shares the screen.
        let later = t0 + REQUEST_TTL;
        p.apply_at(start_call(late, &session(late, "s"), Some("r"), 2), later);
        assert_eq!(p.pending.len(), 1);
        assert!(p.apply_at(response(OWNER, late, "r", PORTAL_OK), later));
        assert_eq!(p.active(), vec![app(late)]);
        assert_eq!(p.sessions.len(), 1, "the forgotten requests' sessions went with them");
    }

    /// A no-reply close to the portal for `who`'s request `token`.
    fn close_unanswered(who: &str, token: &str, serial: u32) -> PortalEvent {
        PortalEvent::RequestClose { sender: who.into(), destination: PORTAL_NAME.into(), serial, path: request_path(who, token), reply: false, bare: true }
    }

    /// `who` starts a picker on `token` and the portal names its request.
    fn picker(p: &mut Portal, who: &str, token: &str, serial: u32) {
        p.apply(start_call(who, &session(who, token), Some(token), serial));
        p.apply(reply(OWNER, who, serial, Some(&request_path(who, token))));
    }

    /// Pickers closed without waiting for an answer stay for a grant, but
    /// never cost a live request its place: at the app's own limit they go
    /// first.
    #[test]
    fn pickers_closed_without_an_answer_give_way_to_live_ones() {
        let mut p = Portal::new(Some(OWNER.into()));
        // A live picker, the app's oldest, then seven it closed unanswered.
        picker(&mut p, APP, "live", 1);
        for i in 1..MAX_REQUESTS_PER_APP as u32 {
            picker(&mut p, APP, &format!("c{i}"), 10 * i);
            p.apply(close_unanswered(APP, &format!("c{i}"), 10 * i + 1));
        }
        assert_eq!(p.pending.iter().filter(|q| q.abandoned).count(), MAX_REQUESTS_PER_APP - 1);
        // A new Start is admitted, and a closed picker made way for it…
        picker(&mut p, APP, "new", 500);
        assert_eq!(p.pending.len(), MAX_REQUESTS_PER_APP);
        assert_eq!(p.pending.iter().filter(|q| q.abandoned).count(), MAX_REQUESTS_PER_APP - 2);
        // …so both live pickers' grants still share the screen.
        assert!(p.apply(response(OWNER, APP, "live", PORTAL_OK)));
        p.apply(response(OWNER, APP, "new", PORTAL_OK));
        assert_eq!(p.sessions.values().filter(|s| s.active).count(), 2);
        // Eight closed unanswered, then a new one: admitted all the same,
        // and a closed picker that is granted after all still shows.
        let mut p = Portal::new(Some(OWNER.into()));
        for i in 0..MAX_REQUESTS_PER_APP as u32 {
            picker(&mut p, APP, &format!("c{i}"), 10 * i + 1);
            p.apply(close_unanswered(APP, &format!("c{i}"), 10 * i + 2));
        }
        picker(&mut p, APP, "new", 500);
        assert!(p.pending.iter().any(|q| q.path == Some(request_path(APP, "new")) && !q.abandoned));
        assert_eq!(p.pending.len(), MAX_REQUESTS_PER_APP);
        assert!(p.apply(response(OWNER, APP, &format!("c{}", MAX_REQUESTS_PER_APP - 1), PORTAL_OK)));
    }

    /// The shared limit treats them the same: a newcomer takes a closed
    /// picker's place, from any app, rather than being refused.
    #[test]
    fn a_full_table_gives_up_closed_pickers_before_refusing() {
        let mut p = Portal::new(Some(OWNER.into()));
        for a in 0..MAX_REQUESTS / MAX_REQUESTS_PER_APP {
            let who = format!(":2.{a}");
            for i in 0..MAX_REQUESTS_PER_APP as u32 {
                picker(&mut p, &who, &format!("r{i}"), 10 * i + 1);
                // Every app keeps its oldest picker live; the last app
                // closes the rest without waiting for an answer.
                if a == MAX_REQUESTS / MAX_REQUESTS_PER_APP - 1 && i > 0 {
                    p.apply(close_unanswered(&who, &format!("r{i}"), 10 * i + 2));
                }
            }
        }
        assert_eq!(p.pending.len(), MAX_REQUESTS);
        let closed = MAX_REQUESTS_PER_APP - 1;
        assert_eq!(p.pending.iter().filter(|q| q.abandoned).count(), closed);
        // Each newcomer is admitted in a closed picker's place…
        for n in 0..closed {
            let late = format!(":3.{n}");
            picker(&mut p, &late, "r", 1);
            assert!(p.pending.iter().any(|q| q.sender == late), "newcomer {n} admitted");
            assert_eq!(p.pending.len(), MAX_REQUESTS);
        }
        // …while every live picker stayed. With no closed one left, the
        // table refuses again rather than evict…
        assert!(p.pending.iter().all(|q| !q.abandoned));
        p.apply(start_call(":4.0", &session(":4.0", "r"), Some("r"), 1));
        assert!(p.pending.iter().all(|q| q.sender != ":4.0"));
        // …and the oldest live picker's grant is still seen.
        assert!(p.apply(response(OWNER, ":2.0", "r0", PORTAL_OK)));
    }

    /// Only its creator's bare close to the portal marks a request, and a
    /// close sent to a path the portal then didn't use is about no request.
    #[test]
    fn only_its_creators_unanswered_close_marks_a_request() {
        let mut p = Portal::new(Some(OWNER.into()));
        picker(&mut p, APP, "r1", 1);
        p.apply(PortalEvent::RequestClose { sender: ROGUE.into(), destination: PORTAL_NAME.into(), serial: 2, path: request_path(APP, "r1"), reply: false, bare: true });
        p.apply(PortalEvent::RequestClose { sender: APP.into(), destination: ":1.77".into(), serial: 3, path: request_path(APP, "r1"), reply: false, bare: true });
        p.apply(PortalEvent::RequestClose { sender: APP.into(), destination: PORTAL_NAME.into(), serial: 4, path: request_path(APP, "r1"), reply: false, bare: false });
        assert!(!p.pending[0].abandoned);
        p.apply(close_unanswered(APP, "r1", 5));
        assert!(p.pending[0].abandoned);
        // Closed on its predicted path before the portal named another.
        let mut p = Portal::new(Some(OWNER.into()));
        p.apply(start_call(APP, &session(APP, "s"), Some("r2"), 1));
        p.apply(close_unanswered(APP, "r2", 2));
        assert!(p.pending[0].abandoned);
        p.apply(reply(OWNER, APP, 1, Some(&request_path(APP, "other"))));
        assert!(!p.pending[0].abandoned, "the close was about another path");
    }

    #[test]
    fn only_the_bus_moves_the_portal_and_a_restart_ends_its_sessions() {
        let owner_changed = |sender: &str, name: &str, new: &str| PortalEvent::OwnerChanged { sender: sender.into(), name: name.into(), new: new.into() };
        let (mut p, _) = sharing();
        // An app can't claim to be the bus, or end another app's share.
        assert!(!p.apply(owner_changed(ROGUE, PORTAL_NAME, ROGUE)));
        assert!(!p.apply(owner_changed(ROGUE, APP, "")));
        assert_eq!(p.owner.as_deref(), Some(OWNER));
        assert_eq!(p.active(), vec![app(APP)]);
        // The portal restarting resets every session honestly…
        assert!(p.apply(owner_changed(BUS_NAME, PORTAL_NAME, ":1.11")));
        assert!(p.active().is_empty());
        // …and the old portal's late answers no longer count.
        let s = session(APP, "s4");
        p.apply(start_call(APP, &s, Some("r4"), 4));
        assert!(!p.apply(response(OWNER, APP, "r4", PORTAL_OK)));
        assert!(p.apply(response(":1.11", APP, "r4", PORTAL_OK)));
        // The sharing app leaving ends its share.
        assert!(p.apply(owner_changed(BUS_NAME, APP, "")));
        assert!(p.active().is_empty());
        // Without a portal nothing is answered.
        p.apply(owner_changed(BUS_NAME, PORTAL_NAME, ""));
        p.apply(start_call(APP, &s, Some("r5"), 5));
        assert!(!p.apply(response(":1.11", APP, "r5", PORTAL_OK)));
    }

    /// The token whose request refuses to close (and is granted after).
    const REFUSE_CLOSE: &str = "refuseclose";

    /// The stand-in portal grants the request on `path` a moment from now.
    fn grant_soon(conn: &zbus::Connection, path: String) {
        let conn = conn.clone();
        crate::runtime::spawn("test-portal-grant", async move {
            crate::runtime::sleep(Duration::from_millis(100)).await;
            let results: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::from([("streams", zbus::zvariant::Value::from(1u32))]);
            let _ = conn.emit_signal(None::<()>, path.as_str(), "org.freedesktop.portal.Request", "Response", &(PORTAL_OK, results)).await;
        });
    }

    /// A stand-in portal: `Start` returns a handle of its own choosing (not
    /// the token's) and grants it a moment later. A `Start` with the
    /// `REFUSE_CLOSE` token is answered on its token's path and waits for a
    /// `Request.Close`, which fails, and is granted after that.
    struct FakeScreenCast;

    /// A request whose backend refuses `Close`: it stays exported and is
    /// granted anyway.
    struct FakeRequest {
        path: String,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Request")]
    impl FakeRequest {
        async fn close(&self, #[zbus(connection)] conn: &zbus::Connection) -> zbus::fdo::Result<()> {
            grant_soon(conn, self.path.clone());
            Err(zbus::fdo::Error::Failed("the backend refused to close".into()))
        }
    }

    #[zbus::interface(name = "org.freedesktop.portal.ScreenCast")]
    impl FakeScreenCast {
        async fn start(
            &self,
            #[zbus(connection)] conn: &zbus::Connection,
            #[zbus(header)] header: zbus::message::Header<'_>,
            _session: zbus::zvariant::OwnedObjectPath,
            _parent: String,
            options: HashMap<String, zbus::zvariant::OwnedValue>,
        ) -> zbus::zvariant::OwnedObjectPath {
            let caller = header.sender().map(|s| s.to_string()).unwrap_or_default();
            let token = options.get("handle_token").and_then(|v| String::try_from(v.try_clone().ok()?).ok());
            let handle = if token.as_deref() == Some(REFUSE_CLOSE) {
                request_path(&caller, REFUSE_CLOSE)
            } else {
                let handle = format!("{PORTAL_PATH_REQUEST}/{}/granted1", escaped(&caller));
                grant_soon(conn, handle.clone());
                handle
            };
            zbus::zvariant::OwnedObjectPath::try_from(handle).expect("a valid path")
        }
    }

    async fn next_screen(rx: &async_channel::Receiver<PrivacyState>) -> Option<Vec<AppUse>> {
        use futures::FutureExt as _;
        futures::select! {
            s = rx.recv().fuse() => s.ok().map(|s| s.screen_share),
            _ = crate::runtime::sleep(Duration::from_secs(3)).fuse() => None,
        }
    }

    /// Runs on a throwaway bus only:
    /// `MANDARA_PRIVATE_BUS=1 dbus-run-session -- cargo test -p mandara-services --lib private_bus -- --ignored`.
    #[test]
    #[ignore = "needs a private session bus (dbus-run-session) and MANDARA_PRIVATE_BUS=1"]
    fn on_a_private_bus_the_watcher_follows_the_portal_and_stops_while_busy() {
        if std::env::var_os("MANDARA_PRIVATE_BUS").is_none() {
            return;
        }
        crate::runtime::block_on(async {
            let builder = || zbus::connection::Builder::session().expect("a session bus");
            let _portal = crate::runtime::connect(builder().name(PORTAL_NAME).unwrap().serve_at("/org/freedesktop/portal/desktop", FakeScreenCast).unwrap()).await.expect("the stand-in portal");
            let (tx, rx) = async_channel::bounded(UPDATE_QUEUE);
            let shared = Arc::new(Shared::new(tx));
            let mut slot = None;
            let w = start(&mut slot, &shared, Device::Screen);
            let (done_tx, done) = async_channel::bounded::<zbus::Result<()>>(1);
            let (ready_tx, ready) = async_channel::bounded::<()>(1);
            crate::runtime::spawn("test-watch", async move {
                let result = watch_portal(&w, move || {
                    let _ = ready_tx.try_send(());
                })
                .await;
                let _ = done_tx.send(result).await;
            });
            // The only Start goes out once the monitor's rules are installed
            // and the portal's owner is known; a failed setup says which step.
            {
                use futures::FutureExt as _;
                futures::select! {
                    r = ready.recv().fuse() => if r.is_err() {
                        panic!("the watcher ended before it was ready (BecomeMonitor or the portal owner lookup failed): {:?}", done.recv().await);
                    },
                    r = done.recv().fuse() => panic!("the watcher ended before it was ready (BecomeMonitor or the portal owner lookup failed): {r:?}"),
                    _ = crate::runtime::sleep(Duration::from_secs(10)).fuse() => panic!("the watcher was not ready within 10 s (BecomeMonitor or the portal owner lookup hung)"),
                }
            }

            // A Start without a token: the portal's reply names the request.
            let client = crate::runtime::connect(builder()).await.unwrap();
            let me = client.unique_name().unwrap().to_string();
            let session = zbus::zvariant::ObjectPath::try_from(format!("{}s1", session_prefix(&me))).unwrap();
            let options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
            client.call_method(Some(PORTAL_NAME), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.ScreenCast"), "Start", &(&session, "", options)).await.unwrap();
            let shared_now = next_screen(&rx).await.expect("the granted share is seen");
            assert_eq!(shared_now.len(), 1);

            // Another app forging Closed changes nothing…
            let rogue = crate::runtime::connect(builder()).await.unwrap();
            rogue.emit_signal(None::<()>, &session, "org.freedesktop.portal.Session", "Closed", &()).await.unwrap();
            crate::runtime::sleep(Duration::from_millis(300)).await;
            assert!(rx.try_recv().is_err(), "a forged Closed counts for nothing");

            // …the portal's own does.
            _portal.emit_signal(None::<()>, &session, "org.freedesktop.portal.Session", "Closed", &()).await.unwrap();
            assert_eq!(next_screen(&rx).await, Some(Vec::new()));

            // A picker whose close the backend refuses stays a request: its
            // later grant still shares the screen.
            let path = request_path(&me, REFUSE_CLOSE);
            _portal.object_server().at(path.as_str(), FakeRequest { path: path.clone() }).await.unwrap();
            let session2 = zbus::zvariant::ObjectPath::try_from(format!("{}s2", session_prefix(&me))).unwrap();
            let options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::from([("handle_token", zbus::zvariant::Value::from(REFUSE_CLOSE))]);
            client.call_method(Some(PORTAL_NAME), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.ScreenCast"), "Start", &(&session2, "", options)).await.unwrap();
            let refused = client.call_method(Some(PORTAL_NAME), path.as_str(), Some("org.freedesktop.portal.Request"), "Close", &()).await;
            assert!(refused.is_err(), "the stand-in backend refuses the close");
            assert_eq!(next_screen(&rx).await.map(|s| s.len()), Some(1), "the grant after a failed close is seen");
            _portal.emit_signal(None::<()>, &session2, "org.freedesktop.portal.Session", "Closed", &()).await.unwrap();
            assert_eq!(next_screen(&rx).await, Some(Vec::new()));
            // So does one whose close expected no reply: nobody hears the
            // refusal, and the grant still counts.
            let session3 = zbus::zvariant::ObjectPath::try_from(format!("{}s3", session_prefix(&me))).unwrap();
            let options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::from([("handle_token", zbus::zvariant::Value::from(REFUSE_CLOSE))]);
            client.call_method(Some(PORTAL_NAME), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.ScreenCast"), "Start", &(&session3, "", options)).await.unwrap();
            let close = zbus::Message::method_call(path.as_str(), "Close").unwrap().destination(PORTAL_NAME).unwrap().interface("org.freedesktop.portal.Request").unwrap().with_flags(zbus::message::Flags::NoReplyExpected).unwrap().build(&()).unwrap();
            client.send(&close).await.unwrap();
            assert_eq!(next_screen(&rx).await.map(|s| s.len()), Some(1), "the grant after an unanswered close is seen");
            _portal.emit_signal(None::<()>, &session3, "org.freedesktop.portal.Session", "Closed", &()).await.unwrap();
            assert_eq!(next_screen(&rx).await, Some(Vec::new()));

            // Stopped while the bus stays busy (a message every 100 ms, under
            // the 5 s idle check): it still ends promptly.
            let spam = crate::runtime::connect(builder()).await.unwrap();
            let stop = async {
                for _ in 0..40 {
                    let _ = spam.emit_signal(None::<()>, "/x", "org.freedesktop.portal.Session", "Closed", &()).await;
                    crate::runtime::sleep(Duration::from_millis(100)).await;
                }
            };
            let stopped = std::time::Instant::now();
            slot = None;
            use futures::FutureExt as _;
            futures::select! {
                _ = done.recv().fuse() => {},
                _ = stop.fuse() => panic!("the stopped watcher kept running on a busy bus"),
            }
            assert!(stopped.elapsed() < ALIVE_CHECK, "stopped in {:?}", stopped.elapsed());
            drop(slot);
        });
    }

    #[test]
    fn ignore_lists_filter_published_state() {
        let (tx, rx) = async_channel::bounded(4);
        let shared = Shared::new(tx);
        *shared.ignore.lock() = Ignore { microphone: compile(&["^easy".into(), "[bad".into()]), ..Default::default() };
        shared.set(|s| s.microphone = vec![app("EasyEffects"), app("Firefox"), app("x[bad]")]);
        let st = rx.try_recv().unwrap();
        assert_eq!(st.microphone.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), vec!["Firefox"]);
        assert!(st.any());
        // Unchanged state isn't re-sent.
        shared.publish();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn an_ignored_share_still_counts_for_do_not_disturb() {
        let (tx, rx) = async_channel::bounded(4);
        let shared = Shared::new(tx);
        *shared.ignore.lock() = Ignore { screen: compile(&["^obs$".into()]), ..Default::default() };
        shared.set(|s| s.screen_share = vec![app("obs")]);
        let st = rx.try_recv().unwrap();
        // The indicators leave it out; do not disturb still sees a share.
        assert!(st.screen_share.is_empty() && !st.any());
        assert!(st.screen_in_use);
        shared.set(|s| s.screen_share.clear());
        assert!(!rx.try_recv().unwrap().screen_in_use);
    }

    fn app(n: &str) -> AppUse {
        AppUse { name: n.into(), pid: None, icon: None }
    }

    /// Starts a watcher without its thread, handing its writer out.
    fn start(slot: &mut Option<Watcher>, shared: &Arc<Shared>, device: Device) -> Writer {
        let mut writer = None;
        toggle(slot, true, shared, device, |w| {
            writer = Some(w);
            Ok(())
        });
        writer.expect("a stopped slot starts a watcher")
    }

    #[test]
    fn a_watcher_whose_thread_cannot_start_leaves_its_slot_empty() {
        let (tx, _rx) = async_channel::bounded(UPDATE_QUEUE);
        let shared = Arc::new(Shared::new(tx));
        let mut slot = None;
        let mut handed = None;
        toggle(&mut slot, true, &shared, Device::Camera, |w| {
            handed = Some(w);
            Err(std::io::Error::other("no more threads"))
        });
        // Nothing runs: the slot stays empty, so `configure` clears the list
        // and its next call tries again…
        assert!(slot.is_none());
        // …and the writer the failed start held can never write.
        let handed = handed.expect("the start was tried");
        assert!(!handed.running());
        assert!(!handed.set(vec![app("Late")]));
        // The retry starts a watcher whose findings count, which a retired
        // one still cannot overwrite.
        let retry = start(&mut slot, &shared, Device::Camera);
        assert!(retry.set(vec![app("Meet")]));
        assert!(!handed.clear());
        assert_eq!(shared.raw.lock().state.camera, vec![app("Meet")]);
    }

    #[test]
    fn a_monitor_whose_watcher_failed_to_start_clears_its_list() {
        let off = PrivacyConfig { indicators: false, ..PrivacyConfig::default() };
        let mut m = PrivacyMonitor::new(&off);
        m.shared.set(|s| s.camera = vec![app("Meet")]);
        // A camera watcher that never started leaves the slot empty; the
        // next `configure` clears what it would have reported.
        let shared = m.shared.clone();
        toggle(&mut m.camera, true, &shared, Device::Camera, |_| Err(std::io::Error::other("no more threads")));
        assert!(m.camera.is_none());
        m.configure(&off);
        assert!(shared.raw.lock().state.camera.is_empty());
    }

    #[test]
    fn stopped_and_replaced_watchers_never_write() {
        let (tx, rx) = async_channel::bounded(UPDATE_QUEUE);
        let shared = Arc::new(Shared::new(tx));
        let mut slot = None;
        let old = start(&mut slot, &shared, Device::Microphone);
        assert!(old.set(vec![app("Recorder")]));
        assert_eq!(rx.try_recv().unwrap().microphone, vec![app("Recorder")]);
        // Stopped (Privacy center off): its thread is still winding down.
        toggle(&mut slot, false, &shared, Device::Microphone, |_| unreachable!("stopping starts nothing"));
        assert!(!old.running());
        assert!(!old.set(vec![app("Late")]), "the stopped watcher's event update is dropped");
        // Started again before the old thread exited: the replacement
        // publishes the device in use…
        let new = start(&mut slot, &shared, Device::Microphone);
        assert!(new.running() && !old.running());
        assert!(new.set(vec![app("Recorder"), app("Call")]));
        let published = rx.try_recv().unwrap();
        assert_eq!(published.microphone.len(), 2);
        // …and the old thread's exit clears (error path and loop end) and
        // late updates change nothing and publish nothing.
        assert!(!old.clear());
        assert!(!old.clear());
        assert!(!old.set(Vec::new()));
        assert!(rx.try_recv().is_err());
        assert_eq!(shared.raw.lock().state.microphone.len(), 2);
        // Other devices keep their own generations.
        let mut cam = None;
        let camera = start(&mut cam, &shared, Device::Camera);
        assert!(camera.set(vec![app("Meet")]));
        assert!(new.set(Vec::new()), "the current microphone watcher still writes");
        assert_eq!(shared.raw.lock().state.camera, vec![app("Meet")]);
    }

    #[test]
    fn a_replaced_camera_watcher_cannot_clear_its_replacement() {
        // `configure` replaces the camera watcher when its poll interval
        // changes: the old one's exit clear must not erase the new scan.
        let (tx, _rx) = async_channel::bounded(UPDATE_QUEUE);
        let shared = Arc::new(Shared::new(tx));
        let mut slot = None;
        let old = start(&mut slot, &shared, Device::Camera);
        slot = None;
        let new = start(&mut slot, &shared, Device::Camera);
        assert!(new.set(vec![app("Meet")]));
        assert!(!old.clear());
        assert_eq!(shared.raw.lock().state.camera, vec![app("Meet")]);
        drop(slot);
        assert!(!new.set(vec![app("Late")]), "dropping the watcher retires it");
    }

    #[test]
    fn a_dropped_monitor_closes_its_channel_and_retires_its_watchers() {
        let off = PrivacyConfig { indicators: false, ..PrivacyConfig::default() };
        let mut m = PrivacyMonitor::new(&off);
        let rx = m.updates.clone();
        let shared = m.shared.clone();
        let writer = start(&mut m.mic, &shared, Device::Microphone);
        drop(m);
        assert!(!writer.running());
        assert!(!writer.set(vec![app("Late")]));
        while rx.try_recv().is_ok() {}
        assert!(rx.is_closed(), "the UI's receiver ends once drained");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn device_node_inotify_reports_opens() {
        // The mechanism the camera watcher relies on, shown on /dev/null.
        use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).unwrap();
        inotify::add_watch(&fd, "/dev/null", WatchFlags::OPEN).unwrap();
        drop(std::fs::File::open("/dev/null").unwrap());
        let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 1024];
        let mut reader = inotify::Reader::new(&fd, &mut buf);
        assert!(reader.next().is_ok(), "no IN_OPEN event from a device node");
    }

    #[test]
    fn camera_scan_runs_without_devices() {
        // Must not panic or report this test process.
        let users = camera_users();
        assert!(users.iter().all(|u| u.pid != Some(std::process::id())));
    }
}
