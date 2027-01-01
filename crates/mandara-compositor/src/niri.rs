//! Niri driver: JSON requests and the event stream over `$NIRI_SOCKET`.
//!
//! Requests are single JSON values (`"Workspaces"`, `{"Action": …}`) answered
//! with `{"Ok": …}` / `{"Err": …}`; `"EventStream"` turns the connection into
//! a stream of JSON events (`WorkspacesChanged`, `WorkspaceActivated`,
//! `WindowFocusChanged`, `WindowsChanged`, …).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read as _, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::backend::CompositorBackend;
use crate::model::{ClientInfo, CompositorEvent, CompositorKind, MonitorInfo, NavigationModel, OverviewStep, WorkspaceStatus};
use crate::stream::{Backoff, Dedup, Inbox, Next, SkipLog};

mod keyboard;

#[derive(Clone, Debug, Deserialize)]
pub struct NiriWorkspace {
    pub id: u64,
    pub idx: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub is_urgent: bool,
    #[serde(default)]
    pub active_window_id: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NiriWindow {
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<u64>,
    #[serde(default)]
    pub is_focused: bool,
    #[serde(default)]
    pub is_floating: bool,
}

/// A window's `layout` in a `Windows` reply. Read only when a window is
/// located: it changes with every resize, and nothing else needs it.
#[derive(Clone, Debug, Deserialize)]
struct NiriLayout {
    window_size: (i32, i32),
    /// Niri fills this in for floating windows only.
    #[serde(default)]
    tile_pos_in_workspace_view: Option<(f64, f64)>,
    #[serde(default)]
    window_offset_in_tile: (f64, f64),
}

#[derive(Deserialize)]
struct PlacedWindow {
    #[serde(flatten)]
    window: NiriWindow,
    layout: NiriLayout,
}

/// Where a window of `layout` is on the shown workspace of `output`, as the
/// part of it that is on screen: a floating one at its reported position, one
/// as large as the whole display (fullscreen) on all of it. Niri keeps the
/// position of other tiled windows to itself.
fn place(layout: &NiriLayout, output: &MonitorInfo) -> Option<(i32, i32, i32, i32)> {
    let (w, h) = layout.window_size;
    let (x, y) = match layout.tile_pos_in_workspace_view {
        Some((x, y)) => ((x + layout.window_offset_in_tile.0).round() as i32, (y + layout.window_offset_in_tile.1).round() as i32),
        None if (w, h) == (output.width, output.height) => (0, 0),
        None => return None,
    };
    let (left, top) = (x.clamp(0, output.width), y.clamp(0, output.height));
    let (right, bottom) = (x.saturating_add(w).clamp(0, output.width), y.saturating_add(h).clamp(0, output.height));
    (right > left && bottom > top).then_some((output.x + left, output.y + top, right - left, bottom - top))
}

impl NiriWindow {
    fn client(&self, workspaces: &[NiriWorkspace]) -> ClientInfo {
        let ws = workspaces.iter().find(|w| Some(w.id) == self.workspace_id);
        ClientInfo {
            id: self.id,
            title: self.title.clone().unwrap_or_default(),
            app_id: self.app_id.clone().unwrap_or_default(),
            monitor: ws.and_then(|w| w.output.clone()).unwrap_or_default(),
            tags: ws.map(|w| vec![w.idx]).unwrap_or_default(),
            focused: self.is_focused,
            floating: self.is_floating,
            fullscreen: false,
            minimized: false,
            geometry: None,
            ..Default::default()
        }
    }
}

/// Monitors from an `Outputs` reply; only `focused` (the `FocusedOutput`
/// reply's name) is active, so overlays open on the monitor you're on.
pub fn monitors(outputs: &Value, focused: Option<&str>) -> Vec<MonitorInfo> {
    let map = outputs.as_object().cloned().unwrap_or_default();
    map.into_iter()
        .map(|(name, o)| {
            let logical = o.get("logical").cloned().unwrap_or(Value::Null);
            let n = |k: &str| logical.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
            MonitorInfo {
                active: focused == Some(name.as_str()),
                x: n("x"),
                y: n("y"),
                width: n("width"),
                height: n("height"),
                scale: logical.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                name,
            }
        })
        .collect()
}

/// Groups workspaces into per-output navigation models.
pub fn navigation(workspaces: &[NiriWorkspace], windows: &[NiriWindow]) -> Vec<(String, NavigationModel)> {
    let mut by_output: HashMap<String, Vec<WorkspaceStatus>> = HashMap::new();
    for w in workspaces {
        let occupied = w.active_window_id.is_some() || windows.iter().any(|win| win.workspace_id == Some(w.id));
        by_output.entry(w.output.clone().unwrap_or_default()).or_default().push(WorkspaceStatus {
            id: w.idx,
            name: w.name.clone().unwrap_or_else(|| w.idx.to_string()),
            active: w.is_active,
            occupied,
            urgent: w.is_urgent,
            layout: String::new(),
        });
    }
    let mut out: Vec<(String, NavigationModel)> = by_output
        .into_iter()
        .map(|(output, mut list)| {
            list.sort_by_key(|w| w.id);
            (output, NavigationModel::Workspaces { workspaces: list })
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The window the user works in: the one with the keyboard, or the focused
/// workspace's active one while the keyboard is on a bar or panel. niri
/// reports no focused window then, though the user went nowhere.
fn current_window<'a>(workspaces: &[NiriWorkspace], windows: &'a [NiriWindow]) -> Option<&'a NiriWindow> {
    windows.iter().find(|w| w.is_focused).or_else(|| {
        let active = workspaces.iter().find(|w| w.is_focused)?.active_window_id?;
        windows.iter().find(|w| w.id == active)
    })
}

/// [`current_window`] for the shell.
fn current_client(workspaces: &[NiriWorkspace], windows: &[NiriWindow]) -> Option<ClientInfo> {
    current_window(workspaces, windows).map(|w| ClientInfo { focused: true, ..w.client(workspaces) })
}

/// Unwraps `{"Ok": {"<Kind>": payload}}`.
pub fn unwrap_reply(reply: &Value, kind: &str) -> Result<Value> {
    if let Some(err) = reply.get("Err") {
        bail!("niri: {err}");
    }
    let ok = reply.get("Ok").ok_or_else(|| anyhow!("niri: malformed reply {reply}"))?;
    Ok(ok.get(kind).cloned().unwrap_or_else(|| ok.clone()))
}

/// Workspaces and windows as niri's event stream reports them.
#[derive(Default)]
pub struct NiriState {
    pub workspaces: Vec<NiriWorkspace>,
    pub windows: Vec<NiriWindow>,
    focused_output: Option<String>,
    keyboard: keyboard::Layouts,
}

impl NiriState {
    /// Applies one event-stream line (niri 26.04 `Event`) and returns what
    /// the shell needs to hear: the window list and per-output workspaces
    /// whenever windows or workspaces change, the focused window when focus
    /// or its title changes.
    pub fn apply(&mut self, mut event: Value) -> Result<Vec<CompositorEvent>> {
        if let Some(layout) = self.keyboard.apply(&mut event)? {
            return Ok(vec![CompositorEvent::KeyboardLayout(layout)]);
        }
        if let Some(open) = event.pointer("/OverviewOpenedOrClosed/is_open").and_then(Value::as_bool) {
            return Ok(vec![CompositorEvent::Overview(open)]);
        }
        // What changed: the focused window, the window list (also carries
        // each window's output and workspace index), the workspaces.
        let mut nav = false;
        let mut clients = false;
        let mut focus = false;
        let before = current_window(&self.workspaces, &self.windows).map(|w| w.id);
        if let Some(ws) = event.pointer_mut("/WorkspacesChanged/workspaces") {
            self.workspaces = items(ws.take())?;
            nav = true;
            clients = true;
            // The window's workspace may have another number or display now.
            focus = true;
        } else if let Some(act) = event.get("WorkspaceActivated") {
            let id = act.get("id").and_then(Value::as_u64);
            let focused = act.get("focused").and_then(Value::as_bool).unwrap_or(false);
            let output = self.workspaces.iter().find(|w| Some(w.id) == id).and_then(|w| w.output.clone());
            for w in self.workspaces.iter_mut() {
                if w.output == output {
                    w.is_active = Some(w.id) == id;
                }
                if focused {
                    w.is_focused = Some(w.id) == id;
                }
            }
            nav = true;
        } else if let Some(e) = event.get("WorkspaceActiveWindowChanged") {
            let id = e.get("workspace_id").and_then(Value::as_u64);
            if let Some(w) = self.workspaces.iter_mut().find(|w| Some(w.id) == id) {
                w.active_window_id = e.get("active_window_id").and_then(Value::as_u64);
            }
            nav = true;
        } else if let Some(e) = event.get("WorkspaceUrgencyChanged") {
            let id = e.get("id").and_then(Value::as_u64);
            if let Some(w) = self.workspaces.iter_mut().find(|w| Some(w.id) == id) {
                w.is_urgent = e.get("urgent").and_then(Value::as_bool).unwrap_or(false);
            }
            nav = true;
        } else if let Some(wins) = event.pointer_mut("/WindowsChanged/windows") {
            self.windows = items(wins.take())?;
            nav = true;
            clients = true;
            focus = true;
        } else if let Some(win) = event.pointer_mut("/WindowOpenedOrChanged/window") {
            let win: NiriWindow = serde_json::from_value(win.take())?;
            // A focused window takes focus from every other one.
            if win.is_focused {
                for other in self.windows.iter_mut().filter(|w| w.is_focused && w.id != win.id) {
                    other.is_focused = false;
                    focus = true;
                    clients = true;
                }
            }
            match self.windows.iter_mut().find(|w| w.id == win.id) {
                Some(old) if *old == win => {}
                Some(old) => {
                    focus |= old.is_focused || win.is_focused || before == Some(win.id);
                    clients = true;
                    // Only the workspace a window is on shows in the workspace list.
                    nav = old.workspace_id != win.workspace_id;
                    *old = win;
                }
                None => {
                    focus |= win.is_focused;
                    clients = true;
                    nav = true;
                    self.windows.push(win);
                }
            }
        } else if let Some(id) = event.pointer("/WindowClosed/id").and_then(Value::as_u64) {
            focus = self.windows.iter().any(|w| w.id == id && w.is_focused);
            self.windows.retain(|w| w.id != id);
            nav = true;
            clients = true;
        } else if let Some(f) = event.get("WindowFocusChanged") {
            let id = f.get("id").and_then(Value::as_u64);
            for w in self.windows.iter_mut() {
                w.is_focused = Some(w.id) == id;
            }
            focus = true;
        }
        // A workspace change moves it too while the keyboard is on the shell.
        focus |= before != current_window(&self.workspaces, &self.windows).map(|w| w.id);
        let mut out = Vec::new();
        if focus {
            out.push(CompositorEvent::FocusedClient(current_client(&self.workspaces, &self.windows)));
        }
        if clients {
            out.push(CompositorEvent::Clients(self.windows.iter().map(|w| w.client(&self.workspaces)).collect()));
        }
        if nav {
            // Two empty workspaces look the same whichever has the focus.
            let output = self.workspaces.iter().find(|w| w.is_focused).and_then(|w| w.output.clone());
            if output.is_some() && output != self.focused_output {
                self.focused_output.clone_from(&output);
                out.extend(output.map(CompositorEvent::FocusedMonitor));
            }
            out.extend(navigation(&self.workspaces, &self.windows).into_iter().map(|(monitor, model)| CompositorEvent::Navigation { monitor, model }));
        }
        Ok(out)
    }
}

/// The entries of a list that parse as `T`: one of an unknown shape must
/// not blank the rest.
fn items<T: serde::de::DeserializeOwned>(list: Value) -> Result<Vec<T>> {
    let Value::Array(list) = list else { bail!("niri: expected a list, got {list}") };
    Ok(list.into_iter().filter_map(|item| serde_json::from_value(item).map_err(|err| tracing::debug!("niri: skipping an entry: {err}")).ok()).collect())
}

/// One event-stream connection; `true` when the receiver is gone. A line
/// that doesn't parse or apply is skipped, not a reason to drop the stream.
fn stream_events(socket: &Path, tx: &async_channel::Sender<CompositorEvent>, dedup: &mut Dedup) -> Result<bool> {
    let mut stream = UnixStream::connect(socket).with_context(|| format!("connecting {}", socket.display()))?;
    writeln!(stream, "\"EventStream\"")?;
    let mut inbox = Inbox::new(stream);
    let mut state = NiriState::default();
    let mut skipped = SkipLog::default();
    loop {
        let line = match inbox.line(None)? {
            Next::Item(line) => line,
            Next::Idle => continue,
            Next::Closed => return Ok(false),
        };
        match serde_json::from_str::<Value>(&line).map_err(anyhow::Error::from).and_then(|event| state.apply(event)) {
            Ok(events) => {
                if !dedup.send(tx, events) {
                    return Ok(true);
                }
            }
            Err(err) => skipped.skip("niri event", &err),
        }
    }
}

pub struct NiriDriver {
    socket: PathBuf,
}

/// How long a pointer pick may wait for the user's click: well past a
/// deliberate choice, short enough that a forgotten pick doesn't hold a
/// worker forever.
const PICK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// A request whose reply never came.
#[derive(Debug)]
struct RequestTimeout;

impl std::fmt::Display for RequestTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(mandara_i18n::t("The compositor did not respond in time"))
    }
}

impl std::error::Error for RequestTimeout {}

/// The id of the window in a `PickWindow` reply (`None` when the pick was
/// cancelled or hit no window).
fn picked_window_id(reply: &Value) -> Result<Option<u64>> {
    Ok(unwrap_reply(reply, "PickedWindow")?.get("id").and_then(Value::as_u64))
}

impl NiriDriver {
    pub fn from_env() -> Option<Self> {
        let socket = PathBuf::from(std::env::var_os("NIRI_SOCKET")?);
        socket.exists().then_some(Self { socket })
    }

    fn request(&self, body: Value) -> Result<Value> {
        self.request_with_timeout(body, crate::REQUEST_TIMEOUT)
    }

    fn request_with_timeout(&self, body: Value, timeout: std::time::Duration) -> Result<Value> {
        let mut stream = UnixStream::connect(&self.socket).with_context(|| format!("connecting {}", self.socket.display()))?;
        stream.set_read_timeout(Some(timeout))?;
        writeln!(stream, "{body}")?;
        let mut line = String::new();
        if let Err(err) = BufReader::new(stream.take(crate::stream::MAX_LINE as u64)).read_line(&mut line) {
            if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
                return Err(RequestTimeout.into());
            }
            return Err(err.into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    fn workspaces(&self) -> Result<Vec<NiriWorkspace>> {
        Ok(serde_json::from_value(unwrap_reply(&self.request(json!("Workspaces"))?, "Workspaces")?)?)
    }

    fn windows(&self) -> Result<Vec<NiriWindow>> {
        Ok(serde_json::from_value(unwrap_reply(&self.request(json!("Windows"))?, "Windows")?)?)
    }

    /// Window `id` where it is now, when it is shown and niri says where.
    fn placed(&self, id: u64) -> Result<Option<ClientInfo>> {
        let list = unwrap_reply(&self.request(json!("Windows"))?, "Windows")?;
        let Some(window) = list.as_array().and_then(|l| l.iter().find(|w| w.get("id").and_then(Value::as_u64) == Some(id))) else { return Ok(None) };
        // Older niri sends no layout.
        let Ok(PlacedWindow { window, layout }) = PlacedWindow::deserialize(window) else { return Ok(None) };
        let workspaces = self.workspaces()?;
        if !workspaces.iter().any(|w| Some(w.id) == window.workspace_id && w.is_active) {
            return Ok(None);
        }
        let client = window.client(&workspaces);
        let outputs = unwrap_reply(&self.request(json!("Outputs"))?, "Outputs")?;
        let output = monitors(&outputs, None).into_iter().find(|m| m.name == client.monitor);
        Ok(output.and_then(|o| place(&layout, &o)).map(|area| ClientInfo { geometry: Some(area), ..client }))
    }

    /// Winit's synthetic output identifies the nested backend used for Mod.
    pub fn is_nested(&self) -> Result<bool> {
        let outputs = unwrap_reply(&self.request(json!("Outputs"))?, "Outputs")?;
        Ok(nested_output(&outputs))
    }

    fn action(&self, action: Value) -> Result<()> {
        unwrap_reply(&self.request(json!({ "Action": action }))?, "Handled").map(|_| ())
    }
}

fn nested_output(outputs: &Value) -> bool {
    outputs.as_object().is_some_and(|outputs| outputs.values().any(|output| {
        output.get("name").and_then(Value::as_str) == Some("winit")
            && output.get("make").and_then(Value::as_str) == Some("Smithay")
            && output.get("model").and_then(Value::as_str) == Some("Winit")
    }))
}

/// A `WorkspaceReferenceArg` for the bar's per-output index `idx` on
/// `monitor`: the workspace's unique `Id` when it is known (an `Index`
/// alone always means the *focused* output), else the index.
pub fn workspace_reference(workspaces: &[NiriWorkspace], monitor: &str, idx: u32) -> Value {
    match workspaces.iter().find(|w| w.idx == idx && w.output.as_deref() == Some(monitor)) {
        Some(w) => json!({ "Id": w.id }),
        None => json!({ "Index": idx }),
    }
}

/// The `SwitchLayout` action to the next keyboard layout.
pub fn switch_layout_action() -> Value {
    json!({ "SwitchLayout": { "layout": "Next" } })
}

/// The same action for one layout, counted from 0.
fn select_layout_action(index: usize) -> Value {
    json!({ "SwitchLayout": { "layout": { "Index": index } } })
}

/// `(major, minor)` from a niri version string such as `26.04 (abc123)`.
/// Niri's `ScreenshotWindow` action with a `path`, and its
/// `ScreenshotCaptured` event, came in 25.11 (`show_pointer` in 26.04;
/// older niri ignores it).
const CAPTURES_WINDOWS_SINCE: (u32, u32) = (25, 11);
/// How long a window capture may take before Mandara gives up on it.
const CAPTURE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The action that screenshots window `id` (the focused one when `None`)
/// to `path`.
pub fn screenshot_window_action(id: Option<u64>, show_pointer: bool, path: &str) -> Value {
    json!({ "ScreenshotWindow": { "id": id, "write_to_disk": true, "show_pointer": show_pointer, "path": path } })
}

/// The path of a `ScreenshotCaptured` event line (`Some(None)`: captured,
/// not written to disk), `None` for any other event.
pub fn captured_path(event: &Value) -> Option<Option<PathBuf>> {
    let captured = event.get("ScreenshotCaptured")?;
    Some(captured.get("path").and_then(Value::as_str).map(PathBuf::from))
}

pub fn parse_version(v: &str) -> Option<(u32, u32)> {
    let mut parts = v.trim().split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty());
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

impl CompositorBackend for NiriDriver {
    fn version(&self) -> Option<(u32, u32)> {
        let reply = self.request(json!("Version")).ok()?;
        let v = unwrap_reply(&reply, "Version").ok()?;
        parse_version(v.as_str()?)
    }

    fn kind(&self) -> CompositorKind {
        CompositorKind::Niri
    }

    fn captures_windows(&self) -> bool {
        true
    }

    fn capture_window(&self, id: Option<u64>, show_pointer: bool, path: &Path) -> Result<PathBuf> {
        // Older niri would save it to its own folder and say nothing, so
        // nothing is asked of a niri not known to be newer.
        match self.version() {
            Some(v) if v >= CAPTURES_WINDOWS_SINCE => {}
            Some(v) => bail!("niri {}.{} can't save a window screenshot where Mandara asks: niri {}.{} or newer can", v.0, v.1, CAPTURES_WINDOWS_SINCE.0, CAPTURES_WINDOWS_SINCE.1),
            None => bail!("niri didn't say its version; window screenshots need niri {}.{} or newer", CAPTURES_WINDOWS_SINCE.0, CAPTURES_WINDOWS_SINCE.1),
        }
        let target = path.to_str().ok_or_else(|| anyhow!("{} isn't UTF-8", path.display()))?;
        // Listening first, so the capture's event can't be missed.
        let stream = UnixStream::connect(&self.socket).with_context(|| format!("connecting {}", self.socket.display()))?;
        stream.set_read_timeout(Some(CAPTURE_TIMEOUT))?;
        writeln!(&stream, "\"EventStream\"")?;
        let mut events = BufReader::new(stream);
        let mut line = String::new();
        (&mut events).take(crate::stream::MAX_LINE as u64).read_line(&mut line)?;
        unwrap_reply(&serde_json::from_str(&line)?, "Handled")?;
        self.action(screenshot_window_action(id, show_pointer, target))?;
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        while Instant::now() < deadline {
            line.clear();
            match (&mut events).take(crate::stream::MAX_LINE as u64).read_line(&mut line) {
                Ok(0) => bail!("niri closed its event stream before the screenshot was taken"),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
                Err(e) => return Err(e).context("waiting for niri's screenshot"),
            }
            let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
            // Anything else is another screenshot taken in niri meanwhile,
            // a copy-only one (no path) among them: only this path answers.
            if let Some(Some(written)) = captured_path(&event)
                && written == path
            {
                return Ok(written);
            }
        }
        bail!("niri didn't save the screenshot to {} within {} s", path.display(), CAPTURE_TIMEOUT.as_secs())
    }

    fn subscribe_events(&self) -> async_channel::Receiver<CompositorEvent> {
        let (tx, rx) = async_channel::bounded(crate::EVENT_QUEUE);
        let socket = self.socket.clone();
        let _ = std::thread::Builder::new().name("niri-events".into()).spawn(move || {
            let mut backoff = Backoff::new(crate::RECONNECT_DELAY);
            let mut dedup = Dedup::default();
            loop {
                let began = Instant::now();
                match stream_events(&socket, &tx, &mut dedup) {
                    Ok(true) => return,
                    Ok(false) => {}
                    Err(err) => tracing::debug!("niri event stream ended: {err:#}"),
                }
                if tx.is_closed() {
                    return;
                }
                std::thread::sleep(backoff.after(began.elapsed()));
            }
        });
        rx
    }

    fn get_navigation_state(&self) -> Result<Vec<(String, NavigationModel)>> {
        Ok(navigation(&self.workspaces()?, &self.windows().unwrap_or_default()))
    }

    fn get_active_client(&self) -> Result<Option<ClientInfo>> {
        let ws = self.workspaces().unwrap_or_default();
        let reply = unwrap_reply(&self.request(json!("FocusedWindow"))?, "FocusedWindow")?;
        if reply.is_null() {
            return Ok(current_client(&ws, &self.windows()?));
        }
        let win: NiriWindow = serde_json::from_value(reply)?;
        Ok(Some(win.client(&ws)))
    }

    fn get_all_clients(&self) -> Result<Vec<ClientInfo>> {
        let ws = self.workspaces().unwrap_or_default();
        Ok(self.windows()?.iter().map(|w| w.client(&ws)).collect())
    }

    fn locate_window(&self, id: u64) -> Result<Option<ClientInfo>> {
        self.placed(id)
    }

    fn get_monitors(&self) -> Result<Vec<MonitorInfo>> {
        let outputs = unwrap_reply(&self.request(json!("Outputs"))?, "Outputs")?;
        let focused = unwrap_reply(&self.request(json!("FocusedOutput"))?, "FocusedOutput").unwrap_or(Value::Null);
        Ok(monitors(&outputs, focused.get("name").and_then(Value::as_str)))
    }

    fn select_primary(&self, monitor: &str, id: u32) -> Result<()> {
        self.action(json!({ "FocusWorkspace": { "reference": workspace_reference(&self.workspaces().unwrap_or_default(), monitor, id) } }))
    }

    fn toggle_secondary(&self, monitor: &str, id: u32) -> Result<()> {
        self.select_primary(monitor, id)
    }

    fn move_client_to(&self, client_id: Option<u64>, id: u32) -> Result<()> {
        // Index `id` on the window's own output (the bar shows per-output
        // indices); the focused output when the window is unknown.
        let workspaces = self.workspaces().unwrap_or_default();
        let windows = self.windows().unwrap_or_default();
        let window = windows.iter().find(|w| Some(w.id) == client_id).or_else(|| windows.iter().find(|w| w.is_focused));
        let output = window.and_then(|w| workspaces.iter().find(|ws| Some(ws.id) == w.workspace_id)).and_then(|ws| ws.output.clone()).unwrap_or_default();
        self.action(json!({ "MoveWindowToWorkspace": { "window_id": client_id, "reference": workspace_reference(&workspaces, &output, id), "focus": false } }))
    }

    fn toggle_client_tag(&self, client_id: Option<u64>, tag: u32) -> Result<()> {
        self.move_client_to(client_id, tag)
    }

    fn focus_window_step(&self, monitor: &str, forward: bool) -> Result<bool> {
        // The column actions are for the focused output only.
        let focused = unwrap_reply(&self.request(json!("FocusedOutput"))?, "FocusedOutput")?;
        if focused.get("name").and_then(Value::as_str) != Some(monitor) {
            self.action(json!({ "FocusMonitor": { "output": monitor } }))?;
        }
        self.action(if forward { json!({ "FocusColumnRightOrFirst": {} }) } else { json!({ "FocusColumnLeftOrLast": {} }) })?;
        Ok(true)
    }

    fn cycle_layout(&self, _monitor: &str) -> Result<()> {
        self.action(json!({ "SwitchPresetColumnWidth": {} }))
    }

    fn dispatch_raw(&self, cmd: &str, args: &[&str]) -> Result<()> {
        // `cmd` is an action name; args may be a single JSON object.
        let payload: Value = match args.first() {
            Some(a) => serde_json::from_str(a).with_context(|| format!("niri: the arguments of {cmd} must be JSON, got {a:?}"))?,
            None => Value::Object(Default::default()),
        };
        self.action(json!({ cmd: payload }))
    }

    fn reload_config(&self) -> Result<()> {
        // Niri watches its config file and reloads automatically.
        Ok(())
    }

    fn pick_window(&self) -> Result<Option<u64>> {
        match self.request_with_timeout(json!("PickWindow"), PICK_TIMEOUT) {
            Ok(reply) => picked_window_id(&reply),
            Err(err) if err.downcast_ref::<RequestTimeout>().is_some() => {
                // The click that ends a timed-out pick is swallowed by its grab.
                Err(anyhow::anyhow!(
                    "{} {}",
                    mandara_i18n::t("The compositor did not respond in time"),
                    mandara_i18n::t("The window pick is still active; the next click ends it")
                ))
            }
            Err(err) => Err(err),
        }
    }

    fn switch_keyboard_layout(&self) -> Result<()> {
        self.action(switch_layout_action())
    }

    fn select_keyboard_layout(&self, index: usize, _ahead: Option<usize>) -> Result<()> {
        self.action(select_layout_action(index))
    }

    fn overview(&self, step: OverviewStep) -> Result<()> {
        self.action(overview_action(step))
    }
}

/// The niri action a key pressed in its overview stands for: the same
/// moves its own overview bindings make.
fn overview_action(step: OverviewStep) -> Value {
    let name = match step {
        OverviewStep::Close => "CloseOverview",
        OverviewStep::Left => "FocusColumnLeft",
        OverviewStep::Right => "FocusColumnRight",
        OverviewStep::Up => "FocusWindowOrWorkspaceUp",
        OverviewStep::Down => "FocusWindowOrWorkspaceDown",
    };
    json!({ name: {} })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Column steps go to the focused output, so another one is focused first.
    #[test]
    fn a_focus_step_is_for_the_display_it_was_asked_on() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("niri.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let niri = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for stream in listener.incoming().take(5) {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let reply = if request == "FocusedOutput" { json!({ "Ok": { "FocusedOutput": { "name": "DP-1" } } }) } else { json!({ "Ok": "Handled" }) };
                writeln!(stream, "{reply}").unwrap();
                asked.extend(request.get("Action").cloned());
            }
            asked
        });
        let driver = NiriDriver { socket };
        assert!(driver.focus_window_step("DP-1", true).unwrap());
        assert!(driver.focus_window_step("DP-2", false).unwrap());
        assert_eq!(niri.join().unwrap(), [json!({ "FocusColumnRightOrFirst": {} }), json!({ "FocusMonitor": { "output": "DP-2" } }), json!({ "FocusColumnLeftOrLast": {} })]);
    }

    #[test]
    fn only_the_synthetic_winit_output_selects_the_nested_modifier() {
        assert!(nested_output(&json!({"winit":{"name":"winit","make":"Smithay","model":"Winit"}})));
        assert!(!nested_output(&json!({"DP-1":{"name":"DP-1","make":"Smithay","model":"Winit"}})));
        assert!(!nested_output(&json!({})));
    }

    #[test]
    fn only_the_focused_output_is_active() {
        // Issue #18: every output read as active, so overlays opened on
        // whichever output niri listed first. Shapes as niri 26.04 replies.
        let output = |x: i64| json!({"name":"","make":"Samsung Electric Company","model":"LC27G7xT","serial":null,"physical_size":[600,340],"modes":[],"current_mode":0,"is_custom_mode":false,"vrr_supported":true,"vrr_enabled":true,"logical":{"x":x,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":"Normal"}});
        let outputs = json!({"DP-1": output(2560), "DP-2": output(0)});
        let focused = unwrap_reply(&json!({"Ok":{"FocusedOutput":{"name":"DP-2","logical":null}}}), "FocusedOutput").unwrap();
        let list = monitors(&outputs, focused.get("name").and_then(Value::as_str));
        assert_eq!(list.iter().filter(|m| m.active).map(|m| m.name.as_str()).collect::<Vec<_>>(), ["DP-2"]);
        assert_eq!(list.iter().find(|m| m.name == "DP-1").map(|m| (m.x, m.width, m.height)), Some((2560, 2560, 1440)));
        let none = unwrap_reply(&json!({"Ok":{"FocusedOutput":null}}), "FocusedOutput").unwrap();
        assert!(monitors(&outputs, none.get("name").and_then(Value::as_str)).iter().all(|m| !m.active), "no outputs focused: none active");
    }

    #[test]
    fn switch_layout_is_the_next_layout_action() {
        // Niri's IPC: {"Action":{"SwitchLayout":{"layout":"Next"}}}.
        assert_eq!(json!({ "Action": switch_layout_action() }).to_string(), r#"{"Action":{"SwitchLayout":{"layout":"Next"}}}"#);
    }

    #[test]
    fn parses_niri_versions() {
        assert_eq!(parse_version("26.04 (8c11b2b)"), Some((26, 4)));
        assert_eq!(parse_version("25.11"), Some((25, 11)));
        assert_eq!(parse_version("unknown"), None);
    }

    const WORKSPACES: &str = r#"{"Ok":{"Workspaces":[
        {"id":5,"idx":2,"name":null,"output":"DP-1","is_active":false,"is_focused":false,"active_window_id":null},
        {"id":4,"idx":1,"name":"web","output":"DP-1","is_active":true,"is_focused":true,"active_window_id":11},
        {"id":9,"idx":1,"name":null,"output":"HDMI-A-1","is_active":true,"is_focused":false,"active_window_id":null}
    ]}}"#;

    #[test]
    fn groups_workspaces_per_output() {
        let reply: Value = serde_json::from_str(WORKSPACES).unwrap();
        let ws: Vec<NiriWorkspace> = serde_json::from_value(unwrap_reply(&reply, "Workspaces").unwrap()).unwrap();
        let nav = navigation(&ws, &[]);
        assert_eq!(nav.len(), 2);
        let (out, NavigationModel::Workspaces { workspaces }) = &nav[0] else { panic!() };
        assert_eq!(out, "DP-1");
        assert_eq!(workspaces[0].name, "web");
        assert!(workspaces[0].active && workspaces[0].occupied);
        assert!(!workspaces[1].occupied);
        assert_eq!(nav[0].1.active_mask(), 0b1);
    }

    #[test]
    fn surfaces_errors() {
        let err: Value = serde_json::from_str(r#"{"Err":"no such workspace"}"#).unwrap();
        assert!(unwrap_reply(&err, "Handled").unwrap_err().to_string().contains("no such workspace"));
    }

    /// Event-stream lines in niri 26.04's serde shape (niri-ipc `Event`).
    #[test]
    fn event_stream_keeps_windows_and_focus_current() {
        let win = |id: u64, ws: u64, title: &str, focused: bool| {
            format!(r#"{{"id":{id},"title":"{title}","app_id":"foot","pid":42,"workspace_id":{ws},"is_focused":{focused},"is_floating":false,"is_urgent":false,"layout":{{"pos_in_scrolling_layout":[1,1],"tile_size":[960.0,1040.0],"window_size":[956,1036],"tile_pos_in_workspace_view":null,"window_offset_in_tile":[2.0,2.0]}},"focus_timestamp":{{"secs":1,"nanos":0}}}}"#)
        };
        let mut st = NiriState::default();
        let ev = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let ws = r#"{"WorkspacesChanged":{"workspaces":[{"id":4,"idx":1,"name":null,"output":"HEADLESS-1","is_urgent":false,"is_active":true,"is_focused":true,"active_window_id":null},{"id":5,"idx":2,"name":null,"output":"HEADLESS-1","is_urgent":false,"is_active":false,"is_focused":false,"active_window_id":null}]}}"#;
        assert!(st.apply(ev(ws)).unwrap().iter().any(|e| matches!(e, CompositorEvent::Navigation { .. })));
        st.apply(ev(&format!(r#"{{"WindowsChanged":{{"windows":[{}]}}}}"#, win(11, 4, "one", true)))).unwrap();
        // A new focused window: the list grows, focus moves, title known.
        let out = st.apply(ev(&format!(r#"{{"WindowOpenedOrChanged":{{"window":{}}}}}"#, win(12, 5, "two", true)))).unwrap();
        assert!(out.iter().any(|e| matches!(e, CompositorEvent::Clients(c) if c.len() == 2)), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, CompositorEvent::FocusedClient(Some(c)) if c.title == "two" && c.tags == vec![2])));
        assert_eq!(st.windows.iter().filter(|w| w.is_focused).count(), 1);
        // A title change of the focused window reaches the bar.
        let out = st.apply(ev(&format!(r#"{{"WindowOpenedOrChanged":{{"window":{}}}}}"#, win(12, 5, "two — edited", true)))).unwrap();
        assert!(out.iter().any(|e| matches!(e, CompositorEvent::FocusedClient(Some(c)) if c.title == "two — edited")));
        // Closing it drops it from the dock / switcher list and clears focus.
        let out = st.apply(ev(r#"{"WindowClosed":{"id":12}}"#)).unwrap();
        assert!(out.iter().any(|e| matches!(e, CompositorEvent::Clients(c) if c.len() == 1)));
        assert!(out.iter().any(|e| matches!(e, CompositorEvent::FocusedClient(None))));
        st.apply(ev(r#"{"WindowFocusChanged":{"id":11}}"#)).unwrap();
        st.apply(ev(r#"{"WorkspaceActivated":{"id":5,"focused":true}}"#)).unwrap();
        st.apply(ev(r#"{"WorkspaceUrgencyChanged":{"id":4,"urgent":true}}"#)).unwrap();
        let out = st.apply(ev(r#"{"WorkspaceActiveWindowChanged":{"workspace_id":5,"active_window_id":null}}"#)).unwrap();
        let Some(CompositorEvent::Navigation { model: NavigationModel::Workspaces { workspaces }, .. }) = out.iter().find(|e| matches!(e, CompositorEvent::Navigation { .. })) else { panic!("{out:?}") };
        assert!(workspaces[1].active && !workspaces[0].active && workspaces[0].urgent && workspaces[0].occupied);
        // A switch without an initial layout list cannot resolve a name.
        assert!(st.apply(ev(r#"{"KeyboardLayoutSwitched":{"idx":1}}"#)).unwrap().is_empty());
    }

    #[test]
    fn the_overview_opening_and_closing_reaches_the_shell() {
        let mut state = NiriState::default();
        assert_eq!(state.apply(json!({"OverviewOpenedOrClosed":{"is_open":true}})).unwrap(), [CompositorEvent::Overview(true)]);
        assert_eq!(state.apply(json!({"OverviewOpenedOrClosed":{"is_open":false}})).unwrap(), [CompositorEvent::Overview(false)]);
        assert_eq!(overview_action(OverviewStep::Close), json!({"CloseOverview":{}}));
        assert_eq!(overview_action(OverviewStep::Down), json!({"FocusWindowOrWorkspaceDown":{}}));
    }

    #[test]
    fn keyboard_layout_snapshot_switch_reload_and_empty_state_reach_the_shell() {
        let mut state = NiriState::default();
        let mut apply = |event| state.apply(event).unwrap();
        let snapshot = |names: Value, current_idx| json!({"KeyboardLayoutsChanged":{"keyboard_layouts":{"names":names,"current_idx":current_idx}}});
        assert_eq!(apply(snapshot(json!(["English (US)", "Arabic"]), 1)), [CompositorEvent::KeyboardLayout("Arabic".into())]);
        assert_eq!(apply(json!({"KeyboardLayoutSwitched":{"idx":0}})), [CompositorEvent::KeyboardLayout("English (US)".into())]);
        assert!(apply(json!({"KeyboardLayoutSwitched":{"idx":9}})).is_empty());
        assert_eq!(apply(snapshot(json!(["French"]), 0)), [CompositorEvent::KeyboardLayout("French".into())]);
        assert_eq!(apply(snapshot(json!([]), 0)), [CompositorEvent::KeyboardLayout(String::new())]);
        assert!(apply(json!({"KeyboardLayoutSwitched":{"idx":0}})).is_empty());
    }

    #[test]
    fn workspace_clicks_target_the_bars_output() {
        let ws: Vec<NiriWorkspace> = serde_json::from_value(unwrap_reply(&serde_json::from_str(WORKSPACES).unwrap(), "Workspaces").unwrap()).unwrap();
        // Index 1 exists on both outputs: the HDMI bar must reach HDMI's.
        assert_eq!(workspace_reference(&ws, "HDMI-A-1", 1), json!({ "Id": 9 }));
        assert_eq!(workspace_reference(&ws, "DP-1", 1), json!({ "Id": 4 }));
        assert_eq!(workspace_reference(&ws, "DP-1", 7), json!({ "Index": 7 }));
    }

    #[test]
    fn window_to_client() {
        let ws: Vec<NiriWorkspace> = serde_json::from_value(unwrap_reply(&serde_json::from_str(WORKSPACES).unwrap(), "Workspaces").unwrap()).unwrap();
        let win: NiriWindow = serde_json::from_str(r#"{"id":11,"title":"Docs","app_id":"firefox","workspace_id":4,"is_focused":true}"#).unwrap();
        let c = win.client(&ws);
        assert_eq!(c.monitor, "DP-1");
        assert_eq!(c.tags, vec![1]);
    }

    #[test]
    fn a_changed_window_recomputes_only_what_it_touches() {
        let win = |id: u64, ws: u64, title: &str, focused: bool| json!({"WindowOpenedOrChanged":{"window":{"id":id,"title":title,"app_id":"foot","workspace_id":ws,"is_focused":focused}}});
        let mut st = NiriState::default();
        st.apply(json!({"WorkspacesChanged":{"workspaces":[{"id":4,"idx":1,"output":"DP-1","is_active":true},{"id":5,"idx":2,"output":"DP-1"}]}})).unwrap();
        st.apply(win(11, 4, "one", true)).unwrap();
        st.apply(win(12, 4, "two", false)).unwrap();
        let kinds = |out: &[CompositorEvent]| out.iter().map(|e| match e {
            CompositorEvent::FocusedClient(_) => 'f',
            CompositorEvent::Clients(_) => 'c',
            CompositorEvent::Navigation { .. } => 'n',
            CompositorEvent::FocusedMonitor(_) => 'm',
            _ => '?',
        }).collect::<String>();
        // The same window again: nothing.
        assert!(st.apply(win(12, 4, "two", false)).unwrap().is_empty());
        // A background window's title: the window list only.
        assert_eq!(kinds(&st.apply(win(12, 4, "two!", false)).unwrap()), "c");
        // The focused one's title: the list and the focused window, no workspaces.
        assert_eq!(kinds(&st.apply(win(11, 4, "one!", true)).unwrap()), "fc");
        // A window moved to another workspace: the workspace list changes too.
        assert_eq!(kinds(&st.apply(win(12, 5, "two!", false)).unwrap()), "cn");
        // A new window takes focus from the old one.
        assert_eq!(kinds(&st.apply(win(13, 5, "three", true)).unwrap()), "fcn");
        assert_eq!(st.windows.iter().filter(|w| w.is_focused).count(), 1);
        // Workspace-only events leave the window list alone. The first one
        // with the focus also says which monitor has it.
        assert_eq!(kinds(&st.apply(json!({"WorkspaceActivated":{"id":5,"focused":true}})).unwrap()), "mn");
        assert_eq!(kinds(&st.apply(json!({"WorkspaceActivated":{"id":4,"focused":true}})).unwrap()), "n");
    }

    /// A click on the bar gives it the keyboard, and niri then has no focused
    /// window: the shell still works with the workspace's active one.
    #[test]
    fn the_keyboard_on_the_shell_leaves_the_active_window() {
        let mut st = NiriState::default();
        let window = |id: u64, ws: u64, title: &str, focused: bool| json!({"id":id,"title":title,"app_id":"kitty","workspace_id":ws,"is_focused":focused});
        st.apply(json!({"WorkspacesChanged":{"workspaces":[
            {"id":1,"idx":1,"output":"eDP-1","is_active":true,"is_focused":true,"active_window_id":395},
            {"id":2,"idx":2,"output":"eDP-1","active_window_id":7},
            {"id":3,"idx":3,"output":"eDP-1"}]}})).unwrap();
        let focused = |out: Vec<CompositorEvent>| out.into_iter().find_map(|e| match e {
            CompositorEvent::FocusedClient(client) => Some(client.map(|c| (c.id, c.title, c.focused))),
            _ => None,
        });
        let kitty = Some(Some((395, "~".to_string(), true)));
        assert_eq!(focused(st.apply(json!({"WindowsChanged":{"windows":[window(395, 1, "~", true), window(7, 2, "mail", false)]}})).unwrap()), kitty);
        // The very same window, so nothing on the bar moves.
        let on_bar = st.apply(json!({"WindowFocusChanged":{"id":null}})).unwrap();
        assert_eq!(focused(on_bar), kitty);
        // Its title still counts, another window's doesn't.
        assert_eq!(focused(st.apply(json!({"WindowOpenedOrChanged":{"window":window(395, 1, "~/src", false)}})).unwrap()), Some(Some((395, "~/src".into(), true))));
        assert_eq!(focused(st.apply(json!({"WindowOpenedOrChanged":{"window":window(7, 2, "mail (1)", false)}})).unwrap()), None);
        // So does its workspace getting another number.
        let moved = st.apply(json!({"WorkspacesChanged":{"workspaces":[
            {"id":9,"idx":1,"output":"eDP-1"},
            {"id":1,"idx":2,"output":"eDP-1","is_active":true,"is_focused":true,"active_window_id":395},
            {"id":2,"idx":3,"output":"eDP-1","active_window_id":7},
            {"id":3,"idx":4,"output":"eDP-1"}]}})).unwrap();
        assert!(moved.iter().any(|e| matches!(e, CompositorEvent::FocusedClient(Some(c)) if c.id == 395 && c.tags == [2])), "{moved:?}");
        // Going elsewhere meanwhile is heard, to an empty workspace too.
        assert_eq!(focused(st.apply(json!({"WorkspaceActivated":{"id":2,"focused":true}})).unwrap()), Some(Some((7, "mail (1)".into(), true))));
        assert_eq!(focused(st.apply(json!({"WorkspaceActivated":{"id":3,"focused":true}})).unwrap()), Some(None));
        assert_eq!(focused(st.apply(json!({"WindowFocusChanged":{"id":395}})).unwrap()), Some(Some((395, "~/src".into(), true))));
    }

    #[test]
    fn moving_between_empty_displays_is_heard() {
        let mut st = NiriState::default();
        let ws = |id: u64, output: &str, focused: bool| json!({"id":id,"idx":1,"name":null,"output":output,"is_urgent":false,"is_active":true,"is_focused":focused,"active_window_id":null});
        let first = st.apply(json!({"WorkspacesChanged":{"workspaces":[ws(1, "DP-1", false), ws(2, "DP-2", true)]}})).unwrap();
        assert!(first.contains(&CompositorEvent::FocusedMonitor("DP-2".into())), "{first:?}");
        let moved = st.apply(json!({"WorkspaceActivated":{"id":1,"focused":true}})).unwrap();
        assert!(moved.contains(&CompositorEvent::FocusedMonitor("DP-1".into())), "{moved:?}");
        let again = st.apply(json!({"WorkspaceActivated":{"id":1,"focused":true}})).unwrap();
        assert!(!again.iter().any(|e| matches!(e, CompositorEvent::FocusedMonitor(_))), "{again:?}");
    }

    #[test]
    fn an_entry_of_an_unknown_shape_is_skipped_not_the_whole_list() {
        let mut st = NiriState::default();
        let out = st.apply(json!({"WindowsChanged":{"windows":[{"id":1,"title":"ok"},{"id":"not a number"},{"title":"no id"},{"id":2}]}})).unwrap();
        assert!(out.iter().any(|e| matches!(e, CompositorEvent::Clients(c) if c.len() == 2)), "{out:?}");
        assert!(st.apply(json!({"WorkspacesChanged":{"workspaces":"nonsense"}})).is_err(), "a list that isn't one is the caller's to skip");
    }

    #[test]
    fn action_arguments_that_are_not_json_are_refused() {
        let driver = NiriDriver { socket: PathBuf::from("/nonexistent/niri.sock") };
        let err = driver.dispatch_raw("FocusWorkspace", &["not json"]).unwrap_err();
        assert!(err.to_string().contains("must be JSON"), "{err:#}");
    }

    /// The display is 1600×900 at (1920, 40), 1.5 times the size.
    #[test]
    fn a_window_is_placed_only_where_niri_says_it_is() {
        let output = MonitorInfo { name: "DP-1".into(), x: 1920, y: 40, width: 1600, height: 900, scale: 1.5, active: true };
        let at = |size: (i32, i32), pos: Option<(f64, f64)>| place(&NiriLayout { window_size: size, tile_pos_in_workspace_view: pos, window_offset_in_tile: (4.0, 4.0) }, &output);
        assert_eq!(at((800, 600), Some((100.4, 50.0))), Some((2024, 94, 800, 600)), "its tile's border is left out");
        assert_eq!(at((800, 600), Some((-204.0, 500.0))), Some((1920, 544, 600, 396)), "the part on screen");
        assert_eq!(at((800, 600), Some((1700.0, 50.0))), None, "off screen");
        assert_eq!(at((1600, 900), None), Some((1920, 40, 1600, 900)), "fullscreen");
        assert_eq!(at((792, 850), None), None, "a tiled window could be anywhere");
    }

    /// Replies as niri 26.04 sends them.
    #[test]
    fn a_window_is_located_when_it_is_asked_for() {
        let window = |id: u64, workspace: u64, floating: bool, pos: Value| json!({"id":id,"title":"t","app_id":"a","pid":1,"workspace_id":workspace,"is_focused":false,"is_floating":floating,"is_urgent":false,
            "layout":{"pos_in_scrolling_layout":if floating { Value::Null } else { json!([1,1]) },"tile_size":[640.0,480.0],"window_size":[640,480],"tile_pos_in_workspace_view":pos,"window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null});
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("niri.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let windows = json!([window(11, 4, true, json!([30.0, 20.0])), window(12, 4, false, Value::Null), window(13, 5, true, json!([30.0, 20.0])), {"id":14,"workspace_id":4}]);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let reply = match line.trim() {
                    "\"Windows\"" => json!({"Ok":{"Windows":windows}}),
                    "\"Workspaces\"" => serde_json::from_str(WORKSPACES).unwrap(),
                    _ => json!({"Ok":{"Outputs":{"DP-1":{"logical":{"x":100,"y":0,"width":1600,"height":900,"scale":1.0}}}}}),
                };
                writeln!(stream, "{reply}").unwrap();
            }
        });
        let niri = NiriDriver { socket };
        let found = niri.locate_window(11).unwrap().unwrap();
        assert_eq!((found.id, found.monitor.as_str(), found.geometry), (11, "DP-1", Some((130, 20, 640, 480))));
        assert!(niri.locate_window(12).unwrap().is_none(), "tiled");
        assert!(niri.locate_window(13).unwrap().is_none(), "on a workspace that isn't shown");
        assert!(niri.locate_window(14).unwrap().is_none(), "an older niri without layouts");
        assert!(niri.locate_window(99).unwrap().is_none(), "closed");
    }

    /// A niri of `version` on a socket in `dir`: answers `Version`,
    /// `EventStream` and actions, and for `ScreenshotWindow` (recorded
    /// here) sends an unrelated event and another screenshot's
    /// `ScreenshotCaptured`, then its own.
    fn fake_niri(dir: &Path, version: &'static str) -> (NiriDriver, std::sync::mpsc::Receiver<Value>) {
        let socket = dir.join("niri.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (seen, actions) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut events: Option<UnixStream> = None;
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                match request {
                    Value::String(r) if r == "Version" => writeln!(stream, "{}", json!({"Ok": {"Version": version}})).unwrap(),
                    Value::String(r) if r == "EventStream" => {
                        writeln!(stream, "{}", json!({"Ok": "Handled"})).unwrap();
                        events = Some(stream);
                    }
                    action => {
                        let path = action["Action"]["ScreenshotWindow"]["path"].clone();
                        writeln!(stream, "{}", json!({"Ok": "Handled"})).unwrap();
                        if let Some(events) = events.as_mut() {
                            writeln!(events, "{}", json!({"WorkspaceActivated": {"id": 1, "focused": true}})).unwrap();
                            writeln!(events, "{}", json!({"ScreenshotCaptured": {"path": "/elsewhere/other.png"}})).unwrap();
                            writeln!(events, "{}", json!({"ScreenshotCaptured": {"path": null}})).unwrap();
                            writeln!(events, "{}", json!({"ScreenshotCaptured": {"path": path}})).unwrap();
                        }
                        let _ = seen.send(action);
                    }
                }
            }
        });
        (NiriDriver { socket }, actions)
    }

    #[test]
    fn niri_screenshots_a_window_to_mandaras_path_and_says_where() {
        let dir = tempfile::tempdir().unwrap();
        let (niri, actions) = fake_niri(dir.path(), "26.04.0");
        assert!(niri.captures_windows());
        let path = dir.path().join("window.png");
        assert_eq!(niri.capture_window(Some(7), true, &path).unwrap(), path);
        assert_eq!(
            actions.recv().unwrap(),
            json!({"Action": {"ScreenshotWindow": {"id": 7, "write_to_disk": true, "show_pointer": true, "path": path.to_str().unwrap()}}})
        );
    }

    #[test]
    fn niri_older_than_25_11_is_told_apart_before_anything_is_captured() {
        let dir = tempfile::tempdir().unwrap();
        let (niri, actions) = fake_niri(dir.path(), "25.08");
        let err = niri.capture_window(None, false, &dir.path().join("w.png")).unwrap_err();
        assert!(err.to_string().contains("25.11 or newer"), "{err:#}");
        assert!(actions.try_recv().is_err(), "no screenshot was asked for");
    }

    #[test]
    fn screenshot_replies_are_read() {
        assert_eq!(captured_path(&json!({"ScreenshotCaptured": {"path": "/a/b.png"}})), Some(Some(PathBuf::from("/a/b.png"))));
        assert_eq!(captured_path(&json!({"ScreenshotCaptured": {"path": null}})), Some(None));
        assert_eq!(captured_path(&json!({"WindowFocusChanged": {"id": 1}})), None);
        assert_eq!(screenshot_window_action(None, false, "/p.png"), json!({"ScreenshotWindow": {"id": null, "write_to_disk": true, "show_pointer": false, "path": "/p.png"}}));
    }

    #[test]
    fn a_picked_window_reply_yields_its_id_and_a_cancel_yields_none() {
        assert_eq!(picked_window_id(&json!({"Ok":{"PickedWindow":{"id":7,"title":"t"}}})).unwrap(), Some(7));
        assert_eq!(picked_window_id(&json!({"Ok":{"PickedWindow":null}})).unwrap(), None);
        assert!(picked_window_id(&json!({"Err":"pick failed"})).is_err());
    }
}
