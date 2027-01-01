//! Display configuration over `wlr-output-management-unstable-v1`
//! (MangoWM, Hyprland, Niri and Sway all implement it): list heads with
//! their modes, test or apply a configuration, and follow hotplug.
//!
//! Every call uses its own short-lived Wayland connection, so nothing runs
//! while no one asks; [`watch`] keeps one thread for profile auto-apply.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use mandara_compositor::{CompositorKind, detected};
use mandara_config::outputs::{DisplayProfile, OutputConfig, Transform, VrrMode, identity};
use serde::{Deserialize, Serialize};
use wayland_client::protocol::{wl_callback, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1 as cfg_head, zwlr_output_configuration_v1 as configuration, zwlr_output_head_v1 as head, zwlr_output_manager_v1 as manager,
    zwlr_output_mode_v1 as mode,
};

/// Highest protocol version used (v4: adaptive sync).
const MANAGER_VERSION: u32 = 4;
/// First version with `set_adaptive_sync`.
const ADAPTIVE_SYNC_SINCE: u32 = 4;
/// Two refresh rates closer than this are the same mode, millihertz.
const REFRESH_TOLERANCE_MHZ: i64 = 500;
mod farewell;
mod io;
pub mod jobs;
mod trial;
mod way_back;
pub use trial::TestState;
use trial::Unapplied;

/// One display mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    /// Millihertz (0 = unknown).
    pub refresh_mhz: i32,
    pub preferred: bool,
}

/// One connected (or disconnected-but-listed) monitor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    /// Physical size in millimetres (0 for projectors / unknown).
    pub physical_mm: (i32, i32),
    pub enabled: bool,
    pub modes: Vec<Mode>,
    pub current_mode: Option<usize>,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
    pub scale: f64,
    /// `None` when the compositor doesn't report adaptive sync.
    pub adaptive_sync: Option<bool>,
}

impl Head {
    /// The stable identity used by display profiles.
    pub fn identity(&self) -> String {
        identity(&self.name, &self.make, &self.model, &self.serial)
    }

    pub fn current(&self) -> Option<&Mode> {
        self.current_mode.and_then(|i| self.modes.get(i))
    }

    /// Size in the global logical space (mode ÷ scale, rotated).
    pub fn logical_size(&self) -> (f64, f64) {
        let (w, h) = self.current().map(|m| (m.width as f64, m.height as f64)).unwrap_or_default();
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (w, h) = (w / s, h / s);
        if self.transform.swaps_axes() { (h, w) } else { (w, h) }
    }

    /// The head's present state, adaptive sync as it is at this moment: the
    /// way back from a change.
    pub(crate) fn as_shown(&self) -> OutputConfig {
        let vrr = self.adaptive_sync.filter(|_| self.enabled).map(|on| if on { VrrMode::On } else { VrrMode::Off });
        OutputConfig { vrr, ..self.to_config() }
    }

    /// The head's present state as an [`OutputConfig`] to change or save.
    /// Adaptive sync stays open: a compositor that syncs for fullscreen
    /// windows only reports it off for the rest of the time.
    pub fn to_config(&self) -> OutputConfig {
        let m = self.enabled.then(|| self.current()).flatten();
        OutputConfig {
            name: self.name.clone(),
            make: self.make.clone(),
            model: self.model.clone(),
            serial: self.serial.clone(),
            enabled: self.enabled,
            width: m.map(|m| m.width.max(0) as u32),
            height: m.map(|m| m.height.max(0) as u32),
            refresh_mhz: m.map(|m| m.refresh_mhz.max(0) as u32).filter(|r| *r > 0),
            scale: (self.enabled && self.scale.is_finite() && self.scale > 0.0)
                .then_some(self.scale as f32),
            transform: self.enabled.then_some(self.transform),
            x: self.enabled.then_some(self.x),
            y: self.enabled.then_some(self.y),
            vrr: None,
        }
    }

    /// Distinct resolutions, largest first.
    pub fn resolutions(&self) -> Vec<(i32, i32)> {
        let mut out: Vec<(i32, i32)> = Vec::new();
        for m in &self.modes {
            if !out.contains(&(m.width, m.height)) {
                out.push((m.width, m.height));
            }
        }
        out.sort_by_key(|(w, h)| std::cmp::Reverse((*w as i64) * (*h as i64)));
        out
    }

    /// Refresh rates offered at one resolution, fastest first (mHz).
    /// A display in a window or without a screen reports 0, no rate at all.
    pub fn refresh_rates(&self, width: i32, height: i32) -> Vec<i32> {
        let mut out: Vec<i32> = self.modes.iter().filter(|m| m.width == width && m.height == height && m.refresh_mhz > 0).map(|m| m.refresh_mhz).collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.dedup();
        out
    }
}

/// The identities of the connected heads (for profile matching).
pub fn identities(heads: &[Head]) -> BTreeSet<String> {
    heads.iter().map(Head::identity).collect()
}

/// A connected monitor and where it is connected: monitors of the same make
/// and model without a serial number of their own share an identity.
type Link = (String, String);

fn link(head: &Head) -> Link {
    (head.identity(), head.name.clone())
}

fn links(heads: &[Head]) -> BTreeSet<Link> {
    heads.iter().map(link).collect()
}

/// Tells a monitor that came or went from a change to one that stayed (its
/// mode, say).
#[derive(Default)]
struct Connected {
    links: Option<BTreeSet<Link>>,
    /// The monitors announced so far, and how each looked last.
    announced: u64,
    heads: Vec<Head>,
}

impl Connected {
    fn changed(&mut self, heads: &[Head]) -> bool {
        let now = Some(links(heads));
        let changed = self.links != now;
        self.links = now;
        changed
    }

    /// Whether one left and came back in a single step, and not as it was:
    /// `announced` counts the monitors the compositor ever announced. One
    /// back just as it was needs nothing, so a compositor that announces
    /// them anew after each change isn't followed round in circles.
    fn returned(&mut self, announced: u64, heads: &[Head]) -> bool {
        let anew = std::mem::replace(&mut self.announced, announced) != announced;
        let returned = anew && heads.iter().any(|head| !self.heads.contains(head));
        self.heads.clear();
        self.heads.extend_from_slice(heads);
        returned
    }
}

/// What to send for one head.
#[derive(Clone, Debug, PartialEq)]
pub enum Planned {
    Disable,
    Enable {
        /// An advertised mode (index), or a custom mode.
        mode: PlannedMode,
        x: i32,
        y: i32,
        transform: Transform,
        scale: f64,
        adaptive_sync: Option<bool>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlannedMode {
    Listed(usize),
    Custom { width: i32, height: i32, refresh_mhz: i32 },
    /// Disabled head with no known mode: let the compositor pick.
    Preferred(Option<usize>),
}

/// Prefer EDID identity; only anonymous monitors fall back to a connector.
fn config_for<'a>(head: &Head, configs: &'a [OutputConfig]) -> Option<&'a OutputConfig> {
    let stable = !head.make.trim().is_empty() && !head.serial.trim().is_empty();
    let matches = |config: &&OutputConfig| stable && !config.make.trim().is_empty() && !config.serial.trim().is_empty()
        && config.make.trim() == head.make.trim() && config.model.trim() == head.model.trim() && config.serial.trim() == head.serial.trim();
    let mut candidates = configs.iter().rev().filter(matches);
    let first = candidates.next();
    first.and_then(|first| {
        if let Some(exact) = configs.iter().rev().filter(matches).find(|config| config.name == head.name) { Some(exact) }
        else if candidates.next().is_none() { Some(first) } else { None }
    }).or_else(|| configs.iter().rev().find(|config| config.name == head.name
            && (config.make.trim().is_empty() || config.serial.trim().is_empty())))
}

/// The entry of `configs` for `head`, one of `heads`: a monitor on another
/// connector is recognised only when no other has the same identity.
fn wanted<'a>(head: &Head, heads: &[Head], configs: &'a [OutputConfig]) -> Option<&'a OutputConfig> {
    config_for(head, configs).filter(|config| {
        config.name == head.name
            || heads.iter().filter(|other| other.make.trim() == head.make.trim() && other.model.trim() == head.model.trim() && other.serial.trim() == head.serial.trim()).count() == 1
    })
}

/// The best mode index for a requested size / refresh.
fn pick_mode(head: &Head, width: i32, height: i32, refresh: Option<i32>) -> Option<usize> {
    let same: Vec<(usize, &Mode)> = head.modes.iter().enumerate().filter(|(_, m)| m.width == width && m.height == height).collect();
    match refresh {
        Some(r) => same.iter().min_by_key(|(_, m)| (m.refresh_mhz as i64 - r as i64).abs()).filter(|(_, m)| (m.refresh_mhz as i64 - r as i64).abs() <= REFRESH_TOLERANCE_MHZ).map(|(i, _)| *i),
        None => head.current_mode.filter(|i| same.iter().any(|(j, _)| j == i)).or_else(|| {
                same.iter().max_by_key(|(_, m)| m.refresh_mhz).map(|(i, _)| *i)
            }),
    }
}

/// What the output protocol is told for `vrr`. It only knows on and off, so
/// a compositor that can sync for fullscreen windows only gets that from its
/// config: on would hold for everything.
fn synced(vrr: VrrMode, kind: Option<CompositorKind>) -> Option<bool> {
    match vrr {
        VrrMode::Off => Some(false),
        VrrMode::On => Some(true),
        VrrMode::Fullscreen => (!syncs_for_fullscreen(kind)).then_some(true),
    }
}

/// Compositors that sync for fullscreen windows only when asked to. What
/// they report is the moment's, not what was chosen.
fn syncs_for_fullscreen(kind: Option<CompositorKind>) -> bool {
    matches!(kind, Some(CompositorKind::Hyprland | CompositorKind::Niri | CompositorKind::Umbriel))
}

/// Plans a configuration: heads without an entry keep their state; unset
/// fields keep the head's value. Refuses to disable every output.
pub fn plan(heads: &[Head], configs: &[OutputConfig]) -> Result<Vec<Planned>, String> {
    for config in configs {
        let bad = |property: &str, value: String| {
            mandara_i18n::tf(
                "Invalid value {value} for {property}",
                &[
                    ("value", &value),
                    ("property", &format!("{}.{property}", config.name)),
                ],
            )
        };
        if let Some(scale) = config.scale
            && (!scale.is_finite()
                || !(mandara_config::outputs::MIN_SCALE..=mandara_config::outputs::MAX_SCALE)
                    .contains(&scale))
        {
            return Err(bad("scale", scale.to_string()));
        }
        if let Some((width, height)) = config.width.zip(config.height)
            && (width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32)
        {
            return Err(bad("mode", format!("{width}x{height}")));
        }
        if let Some(refresh) = config.refresh_mhz
            && (refresh == 0 || refresh > i32::MAX as u32)
        {
            return Err(bad("refresh", refresh.to_string()));
        }
    }
    let mut out = Vec::with_capacity(heads.len());
    for h in heads {
        let c = wanted(h, heads, configs);
        let enabled = c.map(|c| c.enabled).unwrap_or(h.enabled);
        if !enabled {
            out.push(Planned::Disable);
            continue;
        }
        let mode = match c.and_then(|c| Some((c.width?, c.height?, c.refresh_mhz))) {
            Some((w, hgt, r)) => match pick_mode(h, w as i32, hgt as i32, r.map(|r| r as i32)) {
                Some(i) => PlannedMode::Listed(i),
                None => PlannedMode::Custom { width: w as i32, height: hgt as i32, refresh_mhz: r.unwrap_or(0) as i32 },
            },
            None => match h.current_mode {
                Some(i) => PlannedMode::Listed(i),
                None => PlannedMode::Preferred(h.modes.iter().position(|m| m.preferred)),
            },
        };
        out.push(Planned::Enable {
            mode,
            x: c.and_then(|c| c.x).unwrap_or(h.x),
            y: c.and_then(|c| c.y).unwrap_or(h.y),
            transform: c.and_then(|c| c.transform).unwrap_or(h.transform),
            scale: c.and_then(|c| c.scale).filter(|s| *s > 0.0).map(f64::from).unwrap_or(if h.scale > 0.0 { h.scale } else { 1.0 }),
            adaptive_sync: c.and_then(|c| c.vrr).and_then(|vrr| synced(vrr, detected())).filter(|on| h.adaptive_sync.is_some_and(|now| now != *on)),
        });
    }
    if !out.iter().any(|p| matches!(p, Planned::Enable { .. })) {
        return Err(mandara_i18n::t("At least one display must stay on").into());
    }
    Ok(out)
}

// ── Wayland plumbing ────────────────────────────────────────────────────────

struct HeadState {
    proxy: head::ZwlrOutputHeadV1,
    info: Head,
    modes: Vec<mode::ZwlrOutputModeV1>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Verdict {
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Default)]
struct State {
    manager: Option<manager::ZwlrOutputManagerV1>,
    callback_done: bool,
    heads: Vec<HeadState>,
    /// `head` events received.
    announced: u64,
    serial: Option<u32>,
    /// `done` events received.
    dones: u64,
    verdict: Option<Verdict>,
    finished: bool,
}

impl State {
    fn head_mut(&mut self, proxy: &head::ZwlrOutputHeadV1) -> Option<&mut HeadState> {
        self.heads.iter_mut().find(|h| &h.proxy == proxy)
    }

    fn snapshot(&self) -> Vec<Head> {
        self.heads.iter().map(|h| h.info.clone()).collect()
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event, _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == manager::ZwlrOutputManagerV1::interface().name
            && state.manager.is_none()
        {
            state.manager = Some(registry.bind(name, version.min(MANAGER_VERSION), qh, ()));
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(), _: &Connection, _: &QueueHandle<Self>) {
        state.callback_done = true;
    }
}

impl Dispatch<manager::ZwlrOutputManagerV1, ()> for State {
    fn event(state: &mut Self, _: &manager::ZwlrOutputManagerV1, event: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            manager::Event::Head { head } => {
                state.announced += 1;
                state.heads.push(HeadState {
                proxy: head,
                info: Head {
                    name: String::new(),
                    description: String::new(),
                    make: String::new(),
                    model: String::new(),
                    serial: String::new(),
                    physical_mm: (0, 0),
                    enabled: false,
                    modes: Vec::new(),
                    current_mode: None,
                    x: 0,
                    y: 0,
                    transform: Transform::Normal,
                    scale: 1.0,
                    adaptive_sync: None,
                },
                modes: Vec::new(),
                });
            }
            manager::Event::Done { serial } => {
                state.serial = Some(serial);
                state.dones += 1;
            }
            manager::Event::Finished => state.finished = true,
            _ => {}
        }
    }

    event_created_child!(State, manager::ZwlrOutputManagerV1, [
        manager::EVT_HEAD_OPCODE => (head::ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<head::ZwlrOutputHeadV1, ()> for State {
    fn event(state: &mut Self, proxy: &head::ZwlrOutputHeadV1, event: head::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let head::Event::Finished = event {
            state.heads.retain(|h| &h.proxy != proxy);
            if proxy.version() >= 3 {
                proxy.release();
            }
            return;
        }
        let Some(h) = state.head_mut(proxy) else { return;
        };
        let i = &mut h.info;
        match event {
            head::Event::Name { name } => i.name = name,
            head::Event::Description { description } => i.description = description,
            head::Event::PhysicalSize { width, height } => i.physical_mm = (width, height),
            head::Event::Mode { mode } => {
                h.modes.push(mode);
                i.modes.push(Mode { width: 0, height: 0, refresh_mhz: 0, preferred: false });
            }
            head::Event::Enabled { enabled } => i.enabled = enabled != 0,
            head::Event::CurrentMode { mode } => {
                i.current_mode = h.modes.iter().position(|m| m == &mode)
            }
            head::Event::Position { x, y } => (i.x, i.y) = (x, y),
            head::Event::Transform { transform: WEnum::Value(t) } => i.transform = Transform::from_wl(t as u32),
            head::Event::Scale { scale } => i.scale = scale,
            head::Event::Make { make } => i.make = make,
            head::Event::Model { model } => i.model = model,
            head::Event::SerialNumber { serial_number } => i.serial = serial_number,
            head::Event::AdaptiveSync { state: s } => {
                i.adaptive_sync = Some(matches!(s, WEnum::Value(head::AdaptiveSyncState::Enabled)))
            }
            _ => {}
        }
    }

    event_created_child!(State, head::ZwlrOutputHeadV1, [
        head::EVT_MODE_OPCODE => (mode::ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<mode::ZwlrOutputModeV1, ()> for State {
    fn event(state: &mut Self, proxy: &mode::ZwlrOutputModeV1, event: mode::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        for h in &mut state.heads {
            let Some(idx) = h.modes.iter().position(|m| m == proxy) else { continue;
            };
            let m = &mut h.info.modes[idx];
            match event {
                mode::Event::Size { width, height } => (m.width, m.height) = (width, height),
                mode::Event::Refresh { refresh } => m.refresh_mhz = refresh,
                mode::Event::Preferred => m.preferred = true,
                mode::Event::Finished => {
                    // Keep indices stable: a finished mode just stops being offered.
                    m.width = 0;
                    m.height = 0;
                    if proxy.version() >= 3 {
                        proxy.release();
                    }
                }
                _ => {}
            }
            return;
        }
    }
}

impl Dispatch<configuration::ZwlrOutputConfigurationV1, ()> for State {
    fn event(state: &mut Self, _: &configuration::ZwlrOutputConfigurationV1, event: configuration::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        state.verdict = Some(match event {
            configuration::Event::Succeeded => Verdict::Succeeded,
            configuration::Event::Failed => Verdict::Failed,
            _ => Verdict::Cancelled,
        });
    }
}

impl Dispatch<cfg_head::ZwlrOutputConfigurationHeadV1, ()> for State {
    fn event(_: &mut Self, _: &cfg_head::ZwlrOutputConfigurationHeadV1, _: cfg_head::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

struct Session {
    queue: wayland_client::EventQueue<State>,
    state: State,
    manager: manager::ZwlrOutputManagerV1,
}

fn unsupported() -> String {
    mandara_i18n::t("This compositor doesn't support display configuration (wlr-output-management)").into()
}

fn connect() -> Result<Session, String> {
    connect_until_stopped(None, None)
}

fn connect_until_stopped(socket: Option<std::os::unix::net::UnixStream>, stop: Option<&std::io::PipeReader>) -> Result<Session, String> {
    let conn = match socket {
        Some(socket) => Connection::from_socket(socket).map_err(|e| e.to_string())?,
        None => Connection::connect_to_env().map_err(|e| e.to_string())?,
    };
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::default();
    let _registry = conn.display().get_registry(&qh, ());
    io::roundtrip(&conn, &mut queue, &mut state, stop)?;
    let manager = state.manager.clone().ok_or_else(unsupported)?;
    let deadline = std::time::Instant::now() + io::QUERY_TIMEOUT;
    while state.serial.is_none() && !state.finished {
        io::dispatch(&mut queue, &mut state, Some(deadline), stop)?;
    }
    // Child objects' first events may land one roundtrip later.
    io::roundtrip(&conn, &mut queue, &mut state, stop)?;
    Ok(Session { queue, state, manager })
}

/// Whether the compositor offers display configuration.
pub fn supported() -> bool {
    connect().is_ok()
}

/// Every head the compositor reports, with modes.
pub fn heads() -> Result<Vec<Head>, String> {
    let s = connect()?;
    let heads = s.state.snapshot();
    s.manager.stop();
    let _ = s.queue.flush();
    Ok(heads)
}

/// The session's displays.
struct SessionScreens {
    store: Arc<way_back::Store>,
}

impl trial::Screens for SessionScreens {
    type Watch = Watch;

    fn heads(&self) -> Result<Vec<Head>, String> {
        heads()
    }

    fn apply(&self, configs: &[OutputConfig], first: &mut dyn FnMut(&[Head]) -> Result<(), String>) -> Result<Vec<Head>, Unapplied> {
        apply(configs, first)
    }

    fn watch(&self, on_change: Box<dyn FnMut(Vec<Head>) + Send>) -> Result<Watch, String> {
        watch(on_change)
    }

    fn lid_closed(&self) -> bool {
        crate::sleep::lid_closed()
    }

    fn note(&self, way_back: Option<&way_back::WayBack>) -> Result<(), way_back::Unnoted> {
        if way_back.is_some() {
            farewell::undo_when_told_to_end();
        }
        self.store.note(way_back)
    }

    fn left_behind(&self) -> Result<Option<way_back::WayBack>, way_back::Unnoted> {
        self.store.left_behind()
    }

    async fn end_elsewhere(&self) -> Option<Vec<OutputConfig>> {
        let store = self.store.clone();
        crate::runtime::unblock(move || store.wait()).await
    }

    async fn answer(&self) {
        let answered = crate::runtime::unblock(|| io::answer(&Connection::connect_to_env().map_err(|error| error.to_string())?)).await;
        if let Err(error) = answered {
            tracing::debug!("displays: waiting for the compositor: {error}");
        }
    }
}

static TRIALS: LazyLock<trial::Trials<SessionScreens>> = LazyLock::new(|| trial::Trials::new(SessionScreens { store: Arc::new(way_back::Store::of_this_session()) }));

/// Studio sends field edits to the shell, which owns the revert countdown.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TestRequest {
    pub before: Option<Vec<OutputConfig>>,
    pub outputs: Vec<OutputConfig>,
    /// The `id` of the saved profile `outputs` is.
    #[serde(default)]
    pub profile: Option<String>,
}

pub struct Applied {
    pub revision: Revision,
    pub heads: Vec<Head>,
}

/// Applies `configs` and reads what was accepted while no other display
/// operation can begin. It replaces a change being tested: what `configs`
/// don't mention goes back to how it was before the test.
pub fn apply_and_snapshot(configs: &[OutputConfig]) -> Result<Applied, String> {
    TRIALS.apply_and_snapshot(configs)
}

/// Applies saved profiles by themselves for the monitors that arrive on
/// `heads`, until it closes: `matching` picks one, `applied` hears of it. A
/// change someone asked for always wins, `stop` cancels one being applied,
/// and monitors that come or go during a test are looked at once it ends.
pub fn follow_profiles(
    heads: async_channel::Receiver<Vec<Head>>,
    stop: Arc<AtomicBool>,
    matching: impl FnMut(&BTreeSet<String>) -> Option<DisplayProfile>,
    applied: impl FnMut(DisplayProfile, Applied),
) -> impl Future<Output = ()> {
    TRIALS.follow(heads, stop, matching, applied)
}

/// An apply without a readable accepted snapshot cannot be persisted safely.
/// Roll it back while the operation lock still excludes newer arrangements.
fn accepted_snapshot<T>(
    before: &[Head],
    snapshot: impl FnOnce() -> Result<T, String>,
    restore: impl FnOnce(&[OutputConfig]) -> Result<(), String>,
) -> Result<T, String> {
    match snapshot() {
        Ok(snapshot) => Ok(snapshot),
        Err(error) => {
            let previous = before.iter().map(Head::as_shown).collect::<Vec<_>>();
            match restore(&previous) {
                Ok(()) => Err(format!("reading the accepted displays failed; the previous arrangement was restored: {error}")),
                Err(restore) => Err(format!("reading the accepted displays failed: {error}; restoring the previous arrangement also failed: {restore}")),
            }
        }
    }
}

/// Applies `configs` on top of the current state. Returns the state before,
/// which `first` hears of before anything is sent.
fn apply(configs: &[OutputConfig], first: &mut dyn FnMut(&[Head]) -> Result<(), String>) -> Result<Vec<Head>, Unapplied> {
    let mut s = connect()?;
    let before = s.state.snapshot();
    let planned = plan(&before, configs)?;
    first(&before)?;
    let qh = s.queue.handle();
    let serial = s.state.serial.unwrap_or_default();
    let config = s.manager.create_configuration(serial, &qh, ());
    let version = s.manager.version();
    for (h, p) in s.state.heads.iter().zip(&planned) {
        match p {
            Planned::Disable => config.disable_head(&h.proxy),
            Planned::Enable { mode, x, y, transform, scale, adaptive_sync } => {
                let ch = config.enable_head(&h.proxy, &qh, ());
                match mode {
                    PlannedMode::Listed(i) | PlannedMode::Preferred(Some(i)) => {
                        if let Some(m) = h.modes.get(*i) {
                            ch.set_mode(m);
                        }
                    }
                    PlannedMode::Custom { width, height, refresh_mhz } => ch.set_custom_mode(*width, *height, *refresh_mhz),
                    PlannedMode::Preferred(None) => {}
                }
                ch.set_position(*x, *y);
                if let Ok(t) = wayland_client::protocol::wl_output::Transform::try_from(transform.wl()) {
                    ch.set_transform(t);
                }
                ch.set_scale(*scale);
                if let Some(on) = adaptive_sync
                    && version >= ADAPTIVE_SYNC_SINCE
                {
                    ch.set_adaptive_sync(if *on { head::AdaptiveSyncState::Enabled } else { head::AdaptiveSyncState::Disabled });
                }
            }
        }
    }
    config.apply();
    let deadline = std::time::Instant::now() + io::QUERY_TIMEOUT;
    while s.state.verdict.is_none() {
        // No answer isn't a no: it may be on its way still.
        io::dispatch(&mut s.queue, &mut s.state, Some(deadline), None).map_err(|error| Unapplied { error, in_doubt: true, outdated: false })?;
    }
    config.destroy();
    s.manager.stop();
    let _ = s.queue.flush();
    match s.state.verdict {
        Some(Verdict::Succeeded) => Ok(before),
        Some(Verdict::Failed) => Err(mandara_i18n::t("The compositor rejected this display configuration").to_string().into()),
        Some(Verdict::Cancelled) => Err(Unapplied { error: mandara_i18n::t("The displays changed meanwhile; try again").into(), in_doubt: false, outdated: true }),
        None => Err(Unapplied { error: mandara_i18n::t("The compositor did not answer").into(), in_doubt: true, outdated: false }),
    }
}

// ── Test with automatic revert ──────────────────────────────────────────────

/// Identifies the arrangement before a background startup or reload job begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revision(u64);

pub fn current_revision() -> Revision {
    TRIALS.revision()
}

/// Restore once at startup, unless a newer explicit change has begun.
/// A matching automatic profile takes precedence over the saved arrangement.
/// While another process tests a change this waits for its end, and leaves
/// the displays alone if that was kept.
pub async fn restore(
    saved: Vec<OutputConfig>,
    profiles: Option<mandara_config::outputs::DisplaysConfig>,
    expected: Revision,
) -> Result<(), String> {
    TRIALS.restore(saved, profiles, expected).await
}

fn revert_after(secs: u32) -> u32 {
    secs.clamp(
        mandara_config::outputs::defaults::MIN_REVERT_SECONDS,
        mandara_config::outputs::defaults::MAX_REVERT_SECONDS,
    )
}

/// Merge only the fields edited in a Studio draft onto the current arrangement.
/// A change on another output, or an unrelated external change, stays intact.
pub fn apply_edits_with_revert(
    before: &[OutputConfig],
    draft: &[OutputConfig],
    secs: u32,
) -> Result<u32, String> {
    let secs = revert_after(secs);
    TRIALS.try_edits(before, draft, std::time::Duration::from_secs(secs.into()))?;
    Ok(secs)
}

fn merge_edits(
    before: &[OutputConfig],
    draft: &[OutputConfig],
    current: &[OutputConfig],
) -> Result<Vec<OutputConfig>, String> {
    let mut old = mandara_config::ShellConfig::default();
    old.compositor.outputs = before.to_vec();
    let mut edited = old.clone();
    edited.compositor.outputs = draft.to_vec();
    let mut live = mandara_config::ShellConfig::default();
    live.compositor.outputs = current.to_vec();
    mandara_config::patch::ConfigPatch::between(&old, &edited)
        .and_then(|patch| patch.apply(&live))
        .map(|config| config.compositor.outputs)
        .map_err(|error| error.to_string())
}

/// Applies `configs` and restores the previous arrangement after `secs`
/// seconds unless it is kept — so a mode the monitor can't show never
/// leaves the user stranded. A pending test's original state is kept when
/// tests are chained. Blocks for the apply; the countdown runs on its own.
pub fn apply_with_revert(configs: &[OutputConfig], secs: u32) -> Result<u32, String> {
    let secs = revert_after(secs);
    TRIALS.try_change(configs, std::time::Duration::from_secs(secs.into()))?;
    Ok(secs)
}

/// [`apply_with_revert`] for the saved profile `id`: whoever keeps it, it is
/// the profile used last.
pub fn apply_profile_with_revert(configs: &[OutputConfig], id: String, secs: u32) -> Result<u32, String> {
    let secs = revert_after(secs);
    TRIALS.try_profile(configs, id, std::time::Duration::from_secs(secs.into()))?;
    Ok(secs)
}

/// Keeps a tested change. Captures exactly the tested arrangement before
/// another test can start; a failed read leaves the countdown active rather
/// than saving a draft. `None` when nothing was being tested.
pub fn confirm_and_snapshot() -> Result<Option<trial::Kept>, String> {
    TRIALS.confirm_and_snapshot()
}

/// A palette or border reload must keep a live display test intact. At
/// startup (or after an intentional output-config edit), restore the saved
/// outputs instead. Compositors without this protocol own their settings.
pub fn reload_preserving<T>(
    saved: &[OutputConfig],
    preserve_current: bool,
    expected: Revision,
    reload: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    TRIALS.reload_preserving(saved, preserve_current, expected, reload)
}

/// Restores the arrangement from before the last test right away, also when
/// it couldn't be restored by itself.
pub fn revert_now() -> Result<bool, String> {
    TRIALS.revert_now()
}

/// How the last tested change stands, also one whose process ended before
/// it was undone.
pub fn test_state() -> TestState {
    TRIALS.look_up();
    TRIALS.state()
}

/// Whether a change tested in this process is neither kept nor undone.
pub fn can_revert() -> bool {
    TRIALS.can_revert()
}

/// Forgets an arrangement that couldn't be restored: what is on the screens
/// now stays. Whether there was one.
pub fn dismiss() -> Result<bool, String> {
    TRIALS.dismiss()
}

/// [`heads`] to save, which are refused while a change is being tested:
/// nobody chose that yet.
pub fn heads_to_save() -> Result<Vec<Head>, String> {
    TRIALS.heads_to_save()
}

/// What is said to someone who wants to save the arrangement during a test.
pub fn still_testing() -> String {
    trial::still_testing()
}

/// Whether [`finish`] has something to do: a change is on trial or being
/// undone, or one may be on its way to the screens.
pub fn unfinished() -> bool {
    matches!(TRIALS.state(), TestState::Counting | TestState::Reverting) || jobs::pending()
}

/// The shell starts: undoes a change whose countdown ended with the process
/// that ran it, such as the shell before a restart.
pub fn resume() {
    TRIALS.resume();
}

/// This process is about to end: undoes a change being tested right away,
/// also one on its way to the screens, and waits until that is done or
/// given up, a few seconds at most. The way back is then left to the next
/// one.
pub fn finish() -> futures::future::BoxFuture<'static, ()> {
    TRIALS.finish()
}

/// Seconds left before a pending test reverts.
pub fn revert_remaining() -> Option<std::time::Duration> {
    TRIALS.remaining()
}

/// Dropping the subscription wakes its worker, including while discovery is waiting.
pub struct Watch {
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    _wake: std::io::PipeWriter,
}

impl Watch {
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    pub fn stopped(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct WatchAlive(Arc<AtomicBool>);
impl Drop for WatchAlive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Follows connection changes on an owned, interruptible Wayland connection.
pub fn watch(on_change: impl FnMut(Vec<Head>) + Send + 'static) -> Result<Watch, String> {
    watch_on(None, on_change)
}

/// [`watch`] over `socket` instead of the session's display server.
pub fn watch_on(socket: Option<std::os::unix::net::UnixStream>, mut on_change: impl FnMut(Vec<Head>) + Send + 'static) -> Result<Watch, String> {
    let (reader, writer) = std::io::pipe().map_err(|error| error.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicBool::new(true));
    let (cancel, running) = (stop.clone(), alive.clone());
    std::thread::Builder::new().name("mandara-outputs".into()).spawn(move || {
        let _alive = WatchAlive(running);
            let Ok(mut s) = connect_until_stopped(socket, Some(&reader)) else { return;
            };
        let mut seen = s.state.dones;
        let initial = s.state.snapshot();
            let mut connected = Connected::default();
            connected.changed(&initial);
            connected.returned(s.state.announced, &initial);
            on_change(initial);
        while !cancel.load(Ordering::Acquire) && !s.state.finished {
            if io::dispatch(&mut s.queue, &mut s.state, None, Some(&reader)).is_err() {
                return;
            }
            if s.state.dones != seen {
                seen = s.state.dones;
                let heads = s.state.snapshot();
                // Only connection changes matter (mode tweaks also send `done`).
                // Both keep what they saw, so both are asked.
                if connected.changed(&heads) | connected.returned(s.state.announced, &heads) {
                    on_change(heads);
                }
            }
        }
    })
        .map_err(|error| error.to_string())?;
    Ok(Watch {
        stop,
        alive,
        _wake: writer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn head(name: &str) -> Head {
        Head {
            name: name.into(),
            description: String::new(),
            make: "Dell Inc.".into(),
            model: "U2720Q".into(),
            serial: format!("SN-{name}"),
            physical_mm: (600, 340),
            enabled: true,
            modes: vec![
                Mode { width: 3840, height: 2160, refresh_mhz: 60_000, preferred: true },
                Mode { width: 3840, height: 2160, refresh_mhz: 30_000, preferred: false },
                Mode { width: 1920, height: 1080, refresh_mhz: 60_000, preferred: false },
            ],
            current_mode: Some(0),
            x: 0,
            y: 0,
            transform: Transform::Normal,
            scale: 1.5,
            adaptive_sync: Some(false),
        }
    }

    #[test]
    fn an_anonymous_head_does_not_restore_an_unrelated_saved_edid() {
        let mut actual = head("DP-1");
        let saved = actual.to_config();
        actual.make.clear(); actual.serial.clear();
        assert!(config_for(&actual, &[saved]).is_none());
    }

    #[test]
    fn unreadable_accepted_snapshots_restore_before_reporting_failure() {
        let before = [head("DP-1")];
        let restored = std::cell::Cell::new(false);
        let result: Result<(), String> = accepted_snapshot(&before, || Err("timeout".into()), |outputs| {
            assert_eq!(outputs, &[before[0].as_shown()]); restored.set(true); Ok(())
        });
        assert!(restored.get());
        assert!(result.unwrap_err().contains("previous arrangement was restored"));
        let result: Result<(), String> = accepted_snapshot(&before, || Err("timeout".into()), |_| Err("offline".into()));
        let error = result.unwrap_err();
        assert!(error.contains("timeout") && error.contains("offline"));
        assert_eq!(accepted_snapshot(&before, || Ok(42), |_| panic!("successful snapshot needs no rollback")).unwrap(), 42);
    }

    #[test]
    fn a_saved_edid_does_not_configure_an_unrelated_monitor_on_its_old_connector() {
        let mut actual = head("DP-2");
        actual.serial = "A".into();
        let mut a = actual.to_config(); a.name = "DP-1".into(); a.scale = Some(1.25);
        let mut b = actual.to_config(); b.serial = "B".into(); b.scale = Some(2.0);
        assert_eq!(config_for(&actual, &[b.clone(), a]).unwrap().scale, Some(1.25));
        assert!(config_for(&actual, &[b]).is_none());
    }

    #[test]
    fn stale_draft_changes_only_edited_fields_and_never_recreates_disconnected_heads() {
        let before = vec![head("DP-1").to_config(), head("DP-2").to_config()];
        let mut draft = before.clone();
        draft[0].scale = Some(2.0);
        let mut live = before.clone();
        live[0].x = Some(400);
        live[1].scale = Some(1.0);
        let merged = merge_edits(&before, &draft, &live).unwrap();
        assert_eq!(
            (merged[0].scale, merged[0].x, merged[1].scale),
            (Some(2.0), Some(400), Some(1.0))
        );
        live.remove(0);
        assert_eq!(merge_edits(&before, &draft, &live).unwrap(), live);
    }

    #[test]
    fn studio_wire_snapshots_round_trip_and_invalid_modes_are_rejected_before_sending() {
        let output = head("DP-1");
        let decoded: Head = serde_json::from_value(serde_json::to_value(&output).unwrap()).unwrap();
        assert_eq!(output, decoded);
        for scale in [
            f32::INFINITY,
            f32::NAN,
            0.0,
            mandara_config::outputs::MAX_SCALE + 1.0,
        ] {
            assert!(
                plan(
                    std::slice::from_ref(&output),
                    &[OutputConfig {
                        name: "DP-1".into(),
                        scale: Some(scale),
                        ..Default::default()
                    }]
                )
                .is_err()
            );
        }
        assert!(
            plan(
                &[output],
                &[OutputConfig {
                    name: "DP-1".into(),
                    width: Some(0),
                    height: Some(1440),
                    ..Default::default()
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn logical_size_and_mode_lists() {
        let mut h = head("DP-1");
        assert_eq!(h.logical_size(), (2560.0, 1440.0));
        h.transform = Transform::Rotate90;
        assert_eq!(h.logical_size(), (1440.0, 2560.0));
        assert_eq!(h.resolutions(), vec![(3840, 2160), (1920, 1080)]);
        assert_eq!(h.refresh_rates(3840, 2160), vec![60_000, 30_000]);
        // A nested session reports a mode without a rate.
        let mut nested = h.clone();
        nested.modes.iter_mut().for_each(|m| m.refresh_mhz = 0);
        assert!(nested.refresh_rates(3840, 2160).is_empty());
        let c = h.to_config();
        assert_eq!((c.width, c.refresh_mhz, c.vrr), (Some(3840), Some(60_000), None));
        assert_eq!(h.as_shown(), OutputConfig { vrr: Some(VrrMode::Off), ..c });
    }

    #[test]
    fn adaptive_sync_is_asked_for_only_where_it_changes_something() {
        let asks = |now: Option<bool>, vrr: VrrMode| {
            let heads = [Head { adaptive_sync: now, ..head("DP-1") }];
            match plan(&heads, &[OutputConfig { vrr: Some(vrr), ..heads[0].to_config() }]).unwrap()[0] {
                Planned::Enable { adaptive_sync, .. } => adaptive_sync,
                Planned::Disable => unreachable!(),
            }
        };
        assert_eq!(asks(Some(false), VrrMode::Off), None);
        assert_eq!(asks(Some(true), VrrMode::On), None);
        assert_eq!((asks(Some(true), VrrMode::Off), asks(Some(false), VrrMode::On)), (Some(false), Some(true)));
        assert_eq!(asks(None, VrrMode::On), None, "it has none to give");
        // These do it themselves, from their config.
        for kind in [CompositorKind::Hyprland, CompositorKind::Niri, CompositorKind::Umbriel] {
            assert_eq!(synced(VrrMode::Fullscreen, Some(kind)), None);
        }
        assert_eq!(synced(VrrMode::Fullscreen, Some(CompositorKind::Sway)), Some(true));
    }

    #[test]
    fn plan_keeps_unlisted_heads_and_picks_modes() {
        let heads = vec![head("DP-1"), head("eDP-1")];
        let change = OutputConfig { name: "DP-1".into(), width: Some(3840), height: Some(2160), refresh_mhz: Some(29_970), x: Some(1920), y: Some(0), vrr: Some(VrrMode::On), ..Default::default() };
        let p = plan(&heads, &[change]).unwrap();
        assert_eq!(p[0], Planned::Enable { mode: PlannedMode::Listed(1), x: 1920, y: 0, transform: Transform::Normal, scale: 1.5, adaptive_sync: Some(true) });
        assert_eq!(p[1], Planned::Enable { mode: PlannedMode::Listed(0), x: 0, y: 0, transform: Transform::Normal, scale: 1.5, adaptive_sync: None });
        // An unlisted mode becomes a custom one.
        let odd = OutputConfig { name: "DP-1".into(), width: Some(2560), height: Some(1080), refresh_mhz: Some(75_000), ..Default::default() };
        assert!(matches!(plan(&heads, &[odd]).unwrap()[0], Planned::Enable { mode: PlannedMode::Custom { width: 2560, .. }, .. }));
        // A monitor moved to another port is found by its serial.
        let moved = OutputConfig { name: "HDMI-A-1".into(), make: "Dell Inc.".into(), model: "U2720Q".into(), serial: "SN-DP-1".into(), enabled: false, ..Default::default() };
        assert_eq!(plan(&heads, &[moved]).unwrap()[0], Planned::Disable);
    }

    #[test]
    fn refuses_to_disable_every_output() {
        let heads = vec![head("DP-1")];
        let off = OutputConfig { name: "DP-1".into(), enabled: false, ..Default::default() };
        assert!(plan(&heads, &[off]).is_err());
    }
    #[test]
    fn identical_edids_keep_connector_specific_settings_and_ambiguous_moves_keep_live_state() {
        let a = head("DP-1"); let mut b = a.clone(); b.name = "DP-2".into();
        let mut ca = a.to_config(); ca.scale = Some(1.25); ca.x = Some(0);
        let mut cb = b.to_config(); cb.scale = Some(2.0); cb.x = Some(2000);
        let saved = [ca, cb];
        let configured = plan(&[a.clone(), b.clone()], &saved).unwrap();
        assert!(matches!(configured[0], Planned::Enable { scale: 1.25, x: 0, .. }));
        assert!(matches!(configured[1], Planned::Enable { scale: 2.0, x: 2000, .. }));
        let mut moved_a = a.clone(); moved_a.name = "DP-3".into();
        let mut moved_b = b.clone(); moved_b.name = "DP-4".into();
        assert!(config_for(&moved_a, &saved).is_none());
        let actual = plan(&[moved_a, moved_b], &saved[..1]).unwrap();
        assert!(actual.iter().all(|output| matches!(output, Planned::Enable { scale: 1.5, .. })));
    }

}
