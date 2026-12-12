//! DriftWM driver: line-delimited JSON over its IPC socket.
//!
//! DriftWM is an infinite canvas. Bookmarks are saved canvas positions, not
//! workspaces, and the bar shows them by name. The socket is
//! `$DRIFTWM_SOCKET`, or `$XDG_RUNTIME_DIR/driftwm/ipc-$WAYLAND_DISPLAY.sock`.
//!
//! Requests are one JSON value per line. A reply is `{"Ok": …}` or
//! `{"Err": "…"}`. `"Subscribe"` turns the connection into a stream of
//! `{"State": …}` snapshots. `"State"` and `{"Bookmark":{}}` are the
//! queries the shell uses. Actions are `{"Action": "…"}`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read as _, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::backend::CompositorBackend;
use crate::model::{
    ClientInfo, CompositorEvent, CompositorKind, MonitorInfo, NavigationModel, UNNUMBERED_ID_BASE,
    WorkspaceStatus,
};
use crate::stream::{Backoff, Dedup, Inbox, Next, SkipLog};

/// How often a live subscription re-reads the bookmark list. Snapshots
/// arrive once per frame while the canvas moves; bookmarks change rarely.
const BOOKMARK_REFRESH: std::time::Duration = std::time::Duration::from_secs(1);

/// One bookmark: a named canvas point.
#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub name: String,
    pub x: f64,
    pub y: f64,
}

/// Stable id for a bookmark name. Named ids sit above
/// [`UNNUMBERED_ID_BASE`], so the bar shows the name.
pub fn bookmark_id(name: &str) -> u32 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in name.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    UNNUMBERED_ID_BASE | (hash as u32 & 0x7fff_ffff)
}

/// Bookmarks from a `{"Ok":{"Bookmarks":{…}}}` payload, sorted by name.
pub fn parse_bookmarks(value: &Value) -> Vec<Bookmark> {
    let Some(map) = value
        .get("Bookmarks")
        .and_then(Value::as_object)
        .or_else(|| value.as_object())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, point) in map {
        let (x, y) = match point {
            Value::Array(items) if items.len() >= 2 => (
                items[0].as_f64().unwrap_or(0.0),
                items[1].as_f64().unwrap_or(0.0),
            ),
            Value::Object(obj) => (
                obj.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                obj.get("y").and_then(Value::as_f64).unwrap_or(0.0),
            ),
            _ => continue,
        };
        out.push(Bookmark {
            name: name.clone(),
            x,
            y,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn state_of(value: &Value) -> &Value {
    value
        .get("State")
        .or_else(|| value.get("Ok").and_then(|ok| ok.get("State")))
        .unwrap_or(value)
}

fn point(value: &Value) -> Option<(f64, f64)> {
    match value {
        Value::Array(items) if items.len() >= 2 => Some((items[0].as_f64()?, items[1].as_f64()?)),
        Value::Object(obj) => Some((obj.get("x")?.as_f64()?, obj.get("y")?.as_f64()?)),
        _ => None,
    }
}

fn size_of(value: &Value) -> Option<(i32, i32)> {
    match value {
        Value::Array(items) if items.len() >= 2 => {
            Some((items[0].as_i64()? as i32, items[1].as_i64()? as i32))
        }
        Value::Object(obj) => Some((
            obj.get("width").or_else(|| obj.get("w"))?.as_i64()? as i32,
            obj.get("height").or_else(|| obj.get("h"))?.as_i64()? as i32,
        )),
        _ => None,
    }
}

/// One output's viewport, used to place windows in layout space.
struct OutputView {
    name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    camera_x: f64,
    camera_y: f64,
    zoom: f64,
    active: bool,
}

fn outputs_of(state: &Value) -> Vec<OutputView> {
    let Some(outputs) = state.get("outputs").and_then(Value::as_array) else {
        return Vec::new();
    };
    outputs
        .iter()
        .filter_map(|output| {
            let name = output.get("name")?.as_str()?.to_string();
            let (width, height) = output.get("size").and_then(size_of).unwrap_or((0, 0));
            let (x, y) = output
                .get("position")
                .and_then(point)
                .map(|(x, y)| (x.round() as i32, y.round() as i32))
                .unwrap_or((0, 0));
            let (camera_x, camera_y) = output.get("camera").and_then(point).unwrap_or((0.0, 0.0));
            let zoom = output
                .get("zoom")
                .and_then(Value::as_f64)
                .filter(|zoom| *zoom > 0.0)
                .unwrap_or(1.0);
            Some(OutputView {
                name,
                x,
                y,
                width,
                height,
                camera_x,
                camera_y,
                zoom,
                active: output
                    .get("active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

fn window_client(
    window: &Value,
    monitor: &str,
    floating: bool,
    fullscreen: bool,
    geometry: Option<(i32, i32, i32, i32)>,
) -> Option<ClientInfo> {
    let id = window.get("id")?.as_u64()?;
    Some(ClientInfo {
        id,
        title: window
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        app_id: window
            .get("app_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        monitor: monitor.to_string(),
        tags: Vec::new(),
        focused: window
            .get("is_focused")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        floating: floating
            || window
                .get("pinned")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        fullscreen,
        minimized: window
            .get("suspended")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        geometry,
        ..Default::default()
    })
}

/// Canvas center, Y-up, as the rounded point bookmark assignment uses.
fn canvas_geometry(window: &Value) -> Option<(i32, i32, i32, i32)> {
    let (x, y) = window.get("position").and_then(point).unwrap_or((0.0, 0.0));
    let (w, h) = window.get("size").and_then(size_of).unwrap_or((0, 0));
    Some((x.round() as i32, y.round() as i32, w, h))
}

/// Output-relative center, Y-up, to a layout-space top-left rectangle, Y-down.
fn pinned_geometry(window: &Value, output: &OutputView) -> Option<(i32, i32, i32, i32)> {
    let (x, y) = window.get("position").and_then(point)?;
    let (w, h) = window.get("size").and_then(size_of)?;
    if w <= 0 || h <= 0 {
        return None;
    }
    let center_x = f64::from(output.width) / 2.0 + x;
    let center_up = f64::from(output.height) / 2.0 + y;
    let left = center_x - f64::from(w) / 2.0;
    let top = f64::from(output.height) - (center_up + f64::from(h) / 2.0);
    Some((
        output.x + left.round() as i32,
        output.y + top.round() as i32,
        w,
        h,
    ))
}

fn named_output<'a>(window: &Value, outputs: &'a [OutputView]) -> Option<&'a OutputView> {
    let name = window
        .get("output")
        .or_else(|| window.get("output_name"))
        .and_then(Value::as_str)?;
    outputs.iter().find(|output| output.name == name)
}

fn active_view(outputs: &[OutputView]) -> Option<&OutputView> {
    outputs
        .iter()
        .find(|output| output.active)
        .or_else(|| outputs.first())
}

/// The output whose viewport shows this canvas center, else the nearest camera.
fn output_for_canvas(outputs: &[OutputView], x: f64, y: f64) -> Option<&OutputView> {
    let mut best: Option<(&OutputView, f64, bool)> = None;
    for output in outputs {
        let sx = (x - output.camera_x) * output.zoom + f64::from(output.width) / 2.0;
        let sy = (y - output.camera_y) * output.zoom + f64::from(output.height) / 2.0;
        let visible = sx >= 0.0
            && sy >= 0.0
            && sx <= f64::from(output.width)
            && sy <= f64::from(output.height);
        let distance = (x - output.camera_x).hypot(y - output.camera_y);
        let better = match best {
            None => true,
            Some((current, best_distance, best_visible)) => {
                (visible && !best_visible)
                    || (visible == best_visible
                        && (distance < best_distance
                            || (distance == best_distance && output.active && !current.active)))
            }
        };
        if better {
            best = Some((output, distance, visible));
        }
    }
    best.map(|(output, _, _)| output)
        .or_else(|| active_view(outputs))
}

fn push_unique(out: &mut Vec<ClientInfo>, client: Option<ClientInfo>) {
    if let Some(client) = client
        && !out.iter().any(|seen| seen.id == client.id)
    {
        out.push(client);
    }
}

fn push_pinned(
    out: &mut Vec<ClientInfo>,
    windows: &Value,
    output: Option<&OutputView>,
    outputs: &[OutputView],
) {
    let Some(windows) = windows.as_array() else {
        return;
    };
    for window in windows {
        let Some(output) = output
            .or_else(|| named_output(window, outputs))
            .or_else(|| active_view(outputs))
        else {
            continue;
        };
        push_unique(
            out,
            window_client(
                window,
                &output.name,
                true,
                false,
                pinned_geometry(window, output),
            ),
        );
    }
}

fn push_fullscreen(
    out: &mut Vec<ClientInfo>,
    windows: &Value,
    output: Option<&OutputView>,
    outputs: &[OutputView],
) {
    let place = |window: &Value| {
        let output = output
            .or_else(|| named_output(window, outputs))
            .or_else(|| active_view(outputs))?;
        let geometry = (output.width > 0 && output.height > 0).then_some((
            output.x,
            output.y,
            output.width,
            output.height,
        ));
        window_client(window, &output.name, false, true, geometry)
    };
    match windows {
        Value::Array(items) => {
            for window in items {
                push_unique(out, place(window));
            }
        }
        window if window.is_object() => push_unique(out, place(window)),
        _ => {}
    }
}

/// Windows from a state snapshot. Canvas windows keep their center until
/// [`layout_space`] runs; pinned and fullscreen windows are already placed.
pub fn clients_of(state: &Value) -> Vec<ClientInfo> {
    let state = state_of(state);
    let outputs = outputs_of(state);
    let mut out = Vec::new();
    if let Some(windows) = state.get("windows").and_then(Value::as_array) {
        for window in windows {
            let geometry = canvas_geometry(window);
            let monitor = geometry
                .and_then(|(x, y, _, _)| output_for_canvas(&outputs, f64::from(x), f64::from(y)))
                .or_else(|| active_view(&outputs))
                .map(|output| output.name.as_str())
                .unwrap_or("");
            push_unique(
                &mut out,
                window_client(window, monitor, false, false, geometry),
            );
        }
    }
    if let Some(pinned) = state.get("pinned") {
        push_pinned(&mut out, pinned, None, &outputs);
    }
    if let Some(fullscreen) = state.get("fullscreen") {
        push_fullscreen(&mut out, fullscreen, None, &outputs);
    }
    if let Some(outputs_json) = state.get("outputs").and_then(Value::as_array) {
        for output in outputs_json {
            let Some(name) = output.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(view) = outputs.iter().find(|view| view.name == name) else {
                continue;
            };
            if let Some(pinned) = output.get("pinned") {
                push_pinned(&mut out, pinned, Some(view), &outputs);
            }
            if let Some(fullscreen) = output.get("fullscreen") {
                push_fullscreen(&mut out, fullscreen, Some(view), &outputs);
            }
        }
    }
    out
}

/// Turns canvas centers into layout-space top-left rectangles, Y downward.
pub fn layout_space(state: &Value, clients: &mut [ClientInfo]) {
    let outputs = outputs_of(state_of(state));
    for client in clients {
        if client.floating || client.fullscreen {
            continue;
        }
        let Some((cx, cy, w, h)) = client.geometry else {
            continue;
        };
        let Some(output) = outputs
            .iter()
            .find(|output| output.name == client.monitor)
            .or_else(|| active_view(&outputs))
        else {
            client.geometry = None;
            continue;
        };
        if w <= 0 || h <= 0 {
            client.geometry = None;
            continue;
        }
        let screen_w = f64::from(w) * output.zoom;
        let screen_h = f64::from(h) * output.zoom;
        let center_x =
            (f64::from(cx) - output.camera_x) * output.zoom + f64::from(output.width) / 2.0;
        let center_up =
            (f64::from(cy) - output.camera_y) * output.zoom + f64::from(output.height) / 2.0;
        let left = center_x - screen_w / 2.0;
        let top = f64::from(output.height) - (center_up + screen_h / 2.0);
        client.geometry = Some((
            output.x + left.round() as i32,
            output.y + top.round() as i32,
            screen_w.round() as i32,
            screen_h.round() as i32,
        ));
    }
}

/// Outputs as monitors. DriftWM reports a logical size; position is the
/// output layout origin when present.
pub fn monitors_of(state: &Value) -> Vec<MonitorInfo> {
    let state = state_of(state);
    let Some(outputs) = state.get("outputs").and_then(Value::as_array) else {
        return Vec::new();
    };
    outputs
        .iter()
        .filter_map(|output| {
            let name = output.get("name")?.as_str()?.to_string();
            let (width, height) = output.get("size").and_then(size_of).unwrap_or((0, 0));
            let (x, y) = output
                .get("position")
                .and_then(point)
                .map(|(x, y)| (x.round() as i32, y.round() as i32))
                .unwrap_or((0, 0));
            Some(MonitorInfo {
                name,
                x,
                y,
                width,
                height,
                scale: output.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                active: output
                    .get("active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

fn active_name(state: &Value, output: &Value) -> Option<String> {
    match output.get("active_bookmark") {
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => None,
        None => state
            .get("active_bookmark")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

fn apply_focus(clients: &mut [ClientInfo], focused: Option<u64>) {
    let Some(id) = focused else {
        return;
    };
    if clients.iter().any(|client| client.focused) {
        return;
    }
    for client in clients {
        client.focused = client.id == id;
    }
}

/// Applies a successful focus query, including a switch the snapshot missed.
fn apply_queried_focus(clients: &mut [ClientInfo], focused: Option<u64>) {
    for client in clients {
        client.focused = focused == Some(client.id);
    }
}

fn focused_from(reply: &Value) -> Option<u64> {
    reply
        .get("Focused")
        .and_then(|focused| focused.get("id"))
        .and_then(Value::as_u64)
}

/// Bookmark pills for each output. The active bookmark is the one nearest
/// that output's viewport, matching DriftWM's own workspace protocol.
pub fn navigation_of(state: &Value, bookmarks: &[Bookmark]) -> Vec<(String, NavigationModel)> {
    let state = state_of(state);
    let mut clients = clients_of(state);
    assign_bookmarks(&mut clients, bookmarks);
    tag_fullscreen(state, &mut clients);
    let outputs = state.get("outputs").and_then(Value::as_array);
    let mut names: Vec<(String, Option<String>)> = match outputs {
        Some(outputs) if !outputs.is_empty() => outputs
            .iter()
            .filter_map(|output| {
                Some((
                    output.get("name")?.as_str()?.to_string(),
                    active_name(state, output),
                ))
            })
            .collect(),
        _ => vec![(
            String::new(),
            state
                .get("active_bookmark")
                .and_then(Value::as_str)
                .map(str::to_string),
        )],
    };
    if names.is_empty() {
        names.push((String::new(), None));
    }
    names
        .into_iter()
        .map(|(monitor, active)| {
            let workspaces = bookmarks
                .iter()
                .map(|bookmark| {
                    let id = bookmark_id(&bookmark.name);
                    let id_of = bookmark_id(&bookmark.name);
                    let occupied = clients.iter().any(|client| client.tags.contains(&id_of));
                    WorkspaceStatus {
                        id,
                        name: bookmark.name.clone(),
                        active: active.as_deref() == Some(bookmark.name.as_str()),
                        occupied,
                        urgent: false,
                        layout: String::new(),
                    }
                })
                .collect();
            (monitor, NavigationModel::Workspaces { workspaces })
        })
        .collect()
}

/// Fullscreen windows stay on their output's active bookmark, so the bar
/// can tell they cover that output.
fn tag_fullscreen(state: &Value, clients: &mut [ClientInfo]) {
    let state = state_of(state);
    let outputs = state.get("outputs").and_then(Value::as_array);
    for client in clients.iter_mut().filter(|client| client.fullscreen) {
        let active = outputs
            .and_then(|outputs| {
                outputs.iter().find(|output| {
                    output.get("name").and_then(Value::as_str) == Some(client.monitor.as_str())
                })
            })
            .and_then(|output| active_name(state, output));
        if let Some(name) = active {
            client.tags.clear();
            client.tags.push(bookmark_id(&name));
        }
    }
}

/// Puts each window on the nearest bookmark, so the bar can count its apps.
pub fn assign_bookmarks(clients: &mut [ClientInfo], bookmarks: &[Bookmark]) {
    if bookmarks.is_empty() {
        return;
    }
    for client in clients {
        if client.floating || client.fullscreen {
            continue;
        }
        let Some((x, y, _, _)) = client.geometry else {
            continue;
        };
        let nearest = bookmarks.iter().min_by(|a, b| {
            let da = (f64::from(x) - a.x).hypot(f64::from(y) - a.y);
            let db = (f64::from(x) - b.x).hypot(f64::from(y) - b.y);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
        if let Some(bookmark) = nearest {
            client.tags.clear();
            client.tags.push(bookmark_id(&bookmark.name));
        }
    }
}

/// Events produced by one state snapshot.
pub fn events_of(state: &Value, bookmarks: &[Bookmark]) -> Vec<CompositorEvent> {
    events_focused(state, bookmarks, None)
}

fn events_focused(
    state: &Value,
    bookmarks: &[Bookmark],
    focused: Option<u64>,
) -> Vec<CompositorEvent> {
    events_with_focus(state, bookmarks, focused.map(Some))
}

fn events_with_focus(
    state: &Value,
    bookmarks: &[Bookmark],
    focused: Option<Option<u64>>,
) -> Vec<CompositorEvent> {
    let state = state_of(state);
    let mut clients = clients_of(state);
    if let Some(id) = focused {
        apply_queried_focus(&mut clients, id);
    }
    assign_bookmarks(&mut clients, bookmarks);
    tag_fullscreen(state, &mut clients);
    layout_space(state, &mut clients);
    let mut out: Vec<CompositorEvent> = navigation_of(state, bookmarks)
        .into_iter()
        .map(|(monitor, model)| CompositorEvent::Navigation { monitor, model })
        .collect();
    let focused = clients.iter().find(|client| client.focused).cloned();
    out.push(CompositorEvent::Clients(clients));
    out.push(CompositorEvent::FocusedClient(focused));
    out.push(CompositorEvent::Monitors(monitors_of(state)));
    if let Some(layout) = state.get("layout").and_then(Value::as_str) {
        out.push(CompositorEvent::KeyboardLayout(layout.to_string()));
    }
    out
}

fn unwrap_reply(reply: &Value) -> Result<Value> {
    if let Some(err) = reply.get("Err") {
        bail!(
            "{}",
            mandara_i18n::tf(
                "DriftWM reported an error: {error}",
                &[(
                    "error",
                    &err.as_str().map_or_else(|| err.to_string(), str::to_string)
                )],
            )
        );
    }
    reply.get("Ok").cloned().ok_or_else(|| {
        anyhow!(
            "{}",
            mandara_i18n::t("DriftWM sent a reply Mandara couldn't read")
        )
    })
}

/// Socket path for this session, when one can be named.
pub fn socket_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DRIFTWM_SOCKET").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let display = std::env::var_os("WAYLAND_DISPLAY")?;
    let name = Path::new(&display)
        .file_name()
        .unwrap_or(display.as_os_str());
    Some(
        runtime
            .join("driftwm")
            .join(format!("ipc-{}.sock", name.to_string_lossy())),
    )
}

/// Whether this session looks like DriftWM: its socket accepts a connection.
/// A leftover socket file from a crashed session does not count.
pub fn present() -> bool {
    socket_path().is_some_and(|path| UnixStream::connect(path).is_ok())
}

pub struct DriftDriver {
    socket: PathBuf,
    bookmarks: Mutex<BTreeMap<u32, Bookmark>>,
    latest: Mutex<Option<Arc<Value>>>,
}

impl DriftDriver {
    pub fn from_env() -> Option<Self> {
        let socket = socket_path()?;
        Some(Self {
            socket,
            bookmarks: Mutex::new(BTreeMap::new()),
            latest: Mutex::new(None),
        })
    }

    fn request(&self, body: &str) -> Result<Value> {
        let mut stream = UnixStream::connect(&self.socket)
            .with_context(|| {
            mandara_i18n::tf(
                "Couldn't connect to DriftWM at {path}",
                &[("path", &self.socket.display().to_string())],
            )
        })?;
        stream.set_read_timeout(Some(crate::REQUEST_TIMEOUT))?;
        stream.set_write_timeout(Some(crate::REQUEST_TIMEOUT))?;
        writeln!(stream, "{body}")?;
        let mut line = String::new();
        BufReader::new(stream.take(crate::stream::MAX_LINE as u64)).read_line(&mut line)?;
        Ok(serde_json::from_str(line.trim())?)
    }

    fn state(&self) -> Result<Value> {
        let reply = unwrap_reply(&self.request("\"State\"")?)?;
        let state = state_of(&reply).clone();
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(state.clone()));
        Ok(state)
    }

    fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let reply = unwrap_reply(&self.request("{\"Bookmark\":{}}")?)?;
        let list = parse_bookmarks(&reply);
        let mut map = self
            .bookmarks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.clear();
        for bookmark in &list {
            map.insert(bookmark_id(&bookmark.name), bookmark.clone());
        }
        Ok(list)
    }

    fn bookmark_named(&self, id: u32) -> Result<Bookmark> {
        self.bookmarks()?
            .into_iter()
            .find(|bookmark| bookmark_id(&bookmark.name) == id)
            .ok_or_else(|| anyhow!("{}", mandara_i18n::t("DriftWM has no bookmark for this place")))
    }

    fn send(&self, body: &Value) -> Result<()> {
        unwrap_reply(&self.request(&body.to_string())?).map(|_| ())
    }

    fn action(&self, spec: &str) -> Result<()> {
        self.send(&json!({ "Action": spec }))
    }

    fn remember(&self, state: &Value) {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(state.clone()));
    }

    fn focus_id(&self) -> Option<u64> {
        let reply = unwrap_reply(&self.request("{\"Focus\":null}").ok()?).ok()?;
        focused_from(&reply)
    }

    fn clients_now(&self) -> Result<Vec<ClientInfo>> {
        let bookmarks = self.bookmarks()?;
        let state = self.state()?;
        let mut clients = clients_of(&state);
        if clients.iter().all(|client| !client.focused) {
            apply_focus(&mut clients, self.focus_id());
        }
        assign_bookmarks(&mut clients, &bookmarks);
        tag_fullscreen(&state, &mut clients);
        layout_space(&state, &mut clients);
        Ok(clients)
    }
}

fn stream_events(
    driver_socket: &Path,
    tx: &async_channel::Sender<CompositorEvent>,
    dedup: &mut Dedup,
) -> Result<bool> {
    let mut stream = UnixStream::connect(driver_socket)
        .with_context(|| {
            mandara_i18n::tf(
                "Couldn't connect to DriftWM at {path}",
                &[("path", &driver_socket.display().to_string())],
            )
        })?;
    writeln!(stream, "\"Subscribe\"")?;
    let mut inbox = Inbox::new(stream);
    let mut skipped = SkipLog::default();
    let mut bookmarks = Vec::new();
    let mut refreshed: Option<Instant> = None;
    let mut latest: Option<Value> = None;
    let mut seen_focus: Option<Option<u64>> = None;
    loop {
        let line = match inbox.line(Some(BOOKMARK_REFRESH))? {
            Next::Item(line) => line,
            Next::Idle => {
                refreshed = Some(Instant::now());
                let mut bookmarks_changed = false;
                if let Ok(fresh) = query_bookmarks(driver_socket)
                    && fresh != bookmarks
                {
                    bookmarks = fresh;
                    bookmarks_changed = true;
                }
                let focused = query_focus(driver_socket);
                let focus_changed = focused.is_some() && seen_focus != focused;
                if focus_changed {
                    seen_focus = focused;
                }
                let published = focused.or(seen_focus);
                if (bookmarks_changed || focus_changed)
                    && let Some(state) = latest.as_ref()
                    && !dedup.send(tx, events_with_focus(state, &bookmarks, published))
                {
                    return Ok(true);
                }
                continue;
            }
            Next::Closed => return Ok(false),
        };
        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(err) => {
                skipped.skip("driftwm event", &err);
                continue;
            }
        };
        if value.get("State").is_none() {
            continue;
        }
        let stale = refreshed.is_none_or(|at| at.elapsed() >= BOOKMARK_REFRESH);
        if stale {
            refreshed = Some(Instant::now());
            if let Ok(fresh) = query_bookmarks(driver_socket) {
                bookmarks = fresh;
            }
        }
        latest = Some(value.clone());
        let snapshot = clients_of(&value)
            .iter()
            .find(|client| client.focused)
            .map(|client| client.id);
        let queried = if snapshot.is_some() {
            None
        } else {
            query_focus(driver_socket)
        };
        let focused = published_focus(snapshot, queried, &mut seen_focus);
        let events = events_with_focus(&value, &bookmarks, focused);
        if !dedup.send(tx, events) {
            return Ok(true);
        }
    }
}

/// Focus to publish for one snapshot, and the cache that later queries compare against.
/// A failed query keeps the last published focus. A successful empty query clears it.
fn published_focus(
    snapshot: Option<u64>,
    queried: Option<Option<u64>>,
    seen: &mut Option<Option<u64>>,
) -> Option<Option<u64>> {
    if let Some(id) = snapshot {
        *seen = Some(Some(id));
        return None;
    }
    if let Some(value) = queried {
        *seen = Some(value);
        return Some(value);
    }
    *seen
}

fn query_focus(socket: &Path) -> Option<Option<u64>> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(crate::REQUEST_TIMEOUT)).ok()?;
    writeln!(stream, "{{\"Focus\":null}}").ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(crate::stream::MAX_LINE as u64))
        .read_line(&mut line)
        .ok()?;
    let reply: Value = serde_json::from_str(line.trim()).ok()?;
    Some(focused_from(&unwrap_reply(&reply).ok()?))
}

fn query_bookmarks(socket: &Path) -> Result<Vec<Bookmark>> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(crate::REQUEST_TIMEOUT))?;
    writeln!(stream, "{{\"Bookmark\":{{}}}}")?;
    let mut line = String::new();
    BufReader::new(stream.take(crate::stream::MAX_LINE as u64)).read_line(&mut line)?;
    let reply: Value = serde_json::from_str(line.trim())?;
    Ok(parse_bookmarks(&unwrap_reply(&reply)?))
}

impl CompositorBackend for DriftDriver {
    fn kind(&self) -> CompositorKind {
        CompositorKind::DriftWM
    }

    fn version(&self) -> Option<(u32, u32)> {
        mandara_config::compositor::installed_version(mandara_config::compositor::Target::Drift)
    }

    fn subscribe_events(&self) -> async_channel::Receiver<CompositorEvent> {
        let (tx, rx) = async_channel::bounded(crate::EVENT_QUEUE);
        let socket = self.socket.clone();
        let _ = std::thread::Builder::new()
            .name("driftwm-events".into())
            .spawn(move || {
                let mut backoff = Backoff::new(crate::RECONNECT_DELAY);
                let mut dedup = Dedup::default();
                loop {
                    let began = Instant::now();
                    match stream_events(&socket, &tx, &mut dedup) {
                        Ok(true) => return,
                        Ok(false) => {}
                        Err(err) => tracing::debug!("driftwm event stream ended: {err:#}"),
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
        let bookmarks = self.bookmarks()?;
        let state = self.state()?;
        self.remember(&state);
        Ok(navigation_of(&state, &bookmarks))
    }

    fn get_active_client(&self) -> Result<Option<ClientInfo>> {
        Ok(self.clients_now()?.into_iter().find(|client| client.focused))
    }

    fn get_all_clients(&self) -> Result<Vec<ClientInfo>> {
        self.clients_now()
    }

    fn get_monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(monitors_of(&self.state()?))
    }

    fn select_primary(&self, _monitor: &str, id: u32) -> Result<()> {
        let bookmark = self.bookmark_named(id)?;
        self.action(&format!("go-to-bookmark {}", bookmark.name))
    }

    fn toggle_secondary(&self, monitor: &str, id: u32) -> Result<()> {
        self.select_primary(monitor, id)
    }

    fn move_client_to(&self, client_id: Option<u64>, id: u32) -> Result<()> {
        let bookmark = self.bookmark_named(id)?;
        let window = client_id.map(|id| json!(id));
        let mut body =
            json!({ "Move": { "to": [bookmark.x.round() as i64, bookmark.y.round() as i64] } });
        if let Some(window) = window {
            body["Move"]["window"] = window;
        }
        self.send(&body)
    }

    fn toggle_client_tag(&self, client_id: Option<u64>, tag: u32) -> Result<()> {
        self.move_client_to(client_id, tag)
    }

    fn cycle_layout(&self, _monitor: &str) -> Result<()> {
        // DriftWM has no window layout to cycle. `switch-layout` changes the
        // keyboard layout, which is [`Self::switch_keyboard_layout`].
        Ok(())
    }

    fn dispatch_raw(&self, cmd: &str, args: &[&str]) -> Result<()> {
        let mut spec = cmd.to_string();
        for arg in args {
            spec.push(' ');
            spec.push_str(arg);
        }
        self.action(&spec)
    }

    fn reload_config(&self) -> Result<()> {
        self.action("reload-config")
    }

    fn switch_keyboard_layout(&self) -> Result<()> {
        self.action("switch-layout next")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_focus_query_keeps_the_published_focus() {
        let mut seen = None;
        assert_eq!(published_focus(None, Some(Some(7)), &mut seen), Some(Some(7)));
        assert_eq!(seen, Some(Some(7)));
        assert_eq!(published_focus(None, None, &mut seen), Some(Some(7)));
        assert_eq!(seen, Some(Some(7)));
        assert_eq!(published_focus(None, Some(None), &mut seen), Some(None));
        assert_eq!(seen, Some(None));
        assert_eq!(published_focus(Some(3), None, &mut seen), None);
        assert_eq!(seen, Some(Some(3)));
    }

    #[test]
    fn bookmarks_become_named_navigation_and_keep_stable_ids() {
        let bookmarks =
            parse_bookmarks(&json!({"Bookmarks": {"home": [0.0, 0.0], "inbox": [40.0, 10.0]}}));
        assert_eq!(
            bookmarks
                .iter()
                .map(|b| b.name.as_str())
                .collect::<Vec<_>>(),
            ["home", "inbox"]
        );
        assert_eq!(bookmark_id("home"), bookmark_id("home"));
        assert_ne!(bookmark_id("home"), bookmark_id("inbox"));
        assert!(crate::model::is_unnumbered(bookmark_id("home")));
        let state = json!({
            "active_bookmark": "home",
            "layout": "English (US)",
            "windows": [{"id": 3, "app_id": "foot", "title": "~", "position": [0, 0], "size": [800, 480], "is_focused": true, "suspended": false, "mode": "Normal"}],
            "outputs": [{"name": "DP-1", "size": [1920, 1080], "active": true, "active_bookmark": "home"}]
        });
        let nav = navigation_of(&state, &bookmarks);
        assert_eq!(nav.len(), 1);
        assert_eq!(nav[0].0, "DP-1");
        let NavigationModel::Workspaces { workspaces } = &nav[0].1 else {
            panic!("bookmarks are named places")
        };
        assert_eq!(workspaces.len(), 2);
        assert!(
            workspaces
                .iter()
                .any(|w| w.name == "home" && w.active && w.occupied)
        );
        assert!(
            workspaces
                .iter()
                .any(|w| w.name == "inbox" && !w.active && !w.occupied)
        );
        let mut assigned = clients_of(&state);
        assign_bookmarks(&mut assigned, &bookmarks);
        assert_eq!(assigned[0].tags, [bookmark_id("home")]);
        let clients = clients_of(&state);
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].app_id, "foot");
        assert!(clients[0].focused);
        assert_eq!(clients[0].monitor, "DP-1");
        assert_eq!(monitors_of(&state)[0].width, 1920);
    }

    #[test]
    fn a_state_event_is_read_the_same_as_a_state_reply() {
        let event = json!({"State": {"windows": [], "outputs": []}});
        assert!(clients_of(&event).is_empty());
        assert!(navigation_of(&event, &[]).iter().all(|(_, model)| matches!(model, NavigationModel::Workspaces { workspaces } if workspaces.is_empty())));
    }

    #[test]
    fn canvas_centers_become_layout_rectangles_and_screen_windows_keep_their_output() {
        let state = json!({
            "windows": [{"id": 3, "app_id": "foot", "title": "~", "position": [0, 0], "size": [800, 480], "is_focused": true, "suspended": false, "mode": "Normal"}],
            "pinned": [{"id": 8, "app_id": "notes", "title": "Notes", "position": [100.0, 80.0], "size": [40, 20]}],
            "outputs": [
                {"name": "DP-1", "size": [1920, 1080], "active": true, "camera": [0.0, 0.0], "zoom": 1.0, "pinned": [{"id": 9, "app_id": "bar", "title": "pin", "position": [100.0, 80.0], "size": [40, 20]}]},
                {"name": "DP-2", "size": [1280, 720], "position": [1920, 0], "active": false, "camera": [4000.0, 0.0], "zoom": 1.0, "fullscreen": {"id": 11, "app_id": "mpv", "title": "film"}}
            ]
        });
        let mut clients = clients_of(&state);
        assert_eq!(
            clients.iter().map(|client| client.id).collect::<Vec<_>>(),
            [3, 8, 9, 11]
        );
        assert_eq!(clients[0].monitor, "DP-1");
        assert_eq!(clients[1].monitor, "DP-1");
        assert!(clients[1].floating);
        assert_eq!(clients[1].geometry, Some((1040, 450, 40, 20)));
        assert_eq!(clients[2].monitor, "DP-1");
        assert_eq!(clients[2].geometry, Some((1040, 450, 40, 20)));
        assert_eq!(clients[3].monitor, "DP-2");
        assert!(clients[3].fullscreen);
        assert_eq!(clients[3].geometry, Some((1920, 0, 1280, 720)));
        let covered = json!({
            "outputs": [{"name": "DP-1", "size": [1920, 1080], "active": true, "active_bookmark": "home", "fullscreen": {"id": 12, "app_id": "mpv", "title": "film"}}]
        });
        let mut shown = clients_of(&covered);
        tag_fullscreen(&covered, &mut shown);
        assert_eq!(shown[0].tags, [bookmark_id("home")]);
        layout_space(&state, &mut clients);
        assert_eq!(clients[0].geometry, Some((560, 300, 800, 480)));
        assert_eq!(clients[1].geometry, Some((1040, 450, 40, 20)));
        let fill = json!({
            "windows": [{"id": 5, "app_id": "foot", "title": "fill", "position": [0, 0], "size": [800, 480], "mode": "Fill"}],
            "outputs": [{"name": "DP-1", "size": [1920, 1080], "active": true, "camera": [0.0, 0.0], "zoom": 1.0}]
        });
        let mut filled = clients_of(&fill);
        assert!(!filled[0].fullscreen);
        layout_space(&fill, &mut filled);
        assert_eq!(filled[0].geometry, Some((560, 300, 800, 480)));
        let outputs = json!({
            "active_bookmark": "home",
            "outputs": [
                {"name": "DP-1", "active": true, "active_bookmark": "home"},
                {"name": "DP-2", "active": false, "active_bookmark": null}
            ]
        });
        let nav = navigation_of(&outputs, &[Bookmark { name: "home".into(), x: 0.0, y: 0.0 }]);
        let NavigationModel::Workspaces { workspaces } = &nav[1].1 else { panic!("bookmarks are named places") };
        assert!(workspaces.iter().all(|workspace| !workspace.active));
        let mut pinned = clients_of(&json!({
            "pinned": [
                {"id": 8, "app_id": "notes", "title": "Notes", "position": [0.0, 0.0], "size": [40, 20], "is_focused": true},
                {"id": 9, "app_id": "bar", "title": "pin", "position": [10.0, 0.0], "size": [40, 20]}
            ],
            "outputs": [{"name": "DP-1", "size": [1920, 1080], "active": true}]
        }));
        apply_queried_focus(&mut pinned, Some(9));
        assert!(!pinned[0].focused && pinned[1].focused);
        apply_queried_focus(&mut pinned, None);
        assert!(pinned.iter().all(|client| !client.focused));
    }

    #[test]
    fn a_window_on_the_second_viewport_belongs_to_that_output() {
        let state = json!({
            "windows": [{"id": 4, "app_id": "foot", "title": "side", "position": [4000, 0], "size": [200, 100], "is_focused": false}],
            "outputs": [
                {"name": "DP-1", "size": [1920, 1080], "active": true, "camera": [0.0, 0.0], "zoom": 1.0},
                {"name": "DP-2", "size": [1280, 720], "position": [1920, 0], "active": false, "camera": [4000.0, 0.0], "zoom": 1.0}
            ]
        });
        let clients = clients_of(&state);
        assert_eq!(clients[0].monitor, "DP-2");
    }
}
