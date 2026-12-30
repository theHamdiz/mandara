//! What Zoolander's snapshot and events say, and how the shell shows it.

use std::collections::BTreeSet;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::Value;

use crate::model::{ClientInfo, CompositorEvent, MonitorInfo, NavigationModel, WorkspaceStatus};

/// One window (`clients-json`, the snapshot and the window events).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(super) struct Window {
    /// Names the window for as long as it exists.
    pub address: u64,
    pub app_id: String,
    pub title: String,
    pub workspace: String,
    /// On a scratchpad.
    special: bool,
    output: Option<String>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    floating: bool,
    fullscreen: bool,
    minimized: bool,
    urgent: bool,
}

impl Window {
    pub fn output(&self) -> &str {
        self.output.as_deref().unwrap_or_default()
    }

    fn on(&self, workspace: &Workspace) -> bool {
        self.workspace == workspace.name && self.output == workspace.output
    }
}

/// One workspace; a name is unique on its monitor only.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Workspace {
    name: String,
    special: bool,
    output: Option<String>,
    active: bool,
    layout: String,
}

/// One monitor (`monitors-json`), with what the shell needs of it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
struct Output {
    name: String,
    enabled: bool,
    focused: bool,
    x: i32,
    y: i32,
    logical_width: i32,
    logical_height: i32,
    scale: f64,
}

impl Default for Output {
    fn default() -> Self {
        Self { name: String::new(), enabled: true, focused: false, x: 0, y: 0, logical_width: 0, logical_height: 0, scale: 1.0 }
    }
}

/// What an event asks for, from least to most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Change {
    None,
    /// Applied to the state as it is.
    Applied,
    /// Windows or workspaces moved: read everything again.
    Everything,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    windows: Vec<Window>,
    workspaces: Vec<Workspace>,
    outputs: Vec<Output>,
    focused: Option<u64>,
    keyboard_layout: Option<String>,
}

/// The layout's name in `{"group":…,"name":…}`.
fn layout_name(value: &Value) -> Option<String> {
    value.get("name").and_then(Value::as_str).filter(|name| !name.is_empty()).map(str::to_string)
}

fn list<T: serde::de::DeserializeOwned>(value: Option<&Value>, what: &str) -> Result<Vec<T>> {
    Vec::deserialize(value.unwrap_or(&Value::Null)).with_context(|| format!("zoolander: {what} in the snapshot"))
}

impl State {
    /// Reads the first line of a `watch`.
    pub fn from_snapshot(snapshot: &Value) -> Result<Self> {
        if snapshot.get("event").and_then(Value::as_str) != Some("snapshot") {
            anyhow::bail!("zoolander: the subscription didn't begin with a snapshot");
        }
        Ok(Self {
            windows: list(snapshot.get("windows"), "windows")?,
            workspaces: list(snapshot.get("workspaces"), "workspaces")?,
            outputs: list(snapshot.pointer("/monitors/outputs"), "monitors")?,
            focused: snapshot.get("focused_window").and_then(Value::as_u64),
            keyboard_layout: snapshot.get("keyboard_layout").and_then(layout_name),
        })
    }

    /// Notes one event.
    pub fn apply(&mut self, event: &Value) -> Result<Change> {
        Ok(match event.get("event").and_then(Value::as_str).unwrap_or_default() {
            "window_title_changed" | "window_app_id_changed" | "window_urgent_changed" => {
                let window = Window::deserialize(event.get("window").unwrap_or(&Value::Null))?;
                match self.windows.iter_mut().find(|known| known.address == window.address) {
                    Some(known) => {
                        *known = window;
                        Change::Applied
                    }
                    None => Change::Everything,
                }
            }
            "keyboard_layout_changed" => {
                self.keyboard_layout = layout_name(event);
                Change::Applied
            }
            // Settings the shell shows nothing of, or an event of a newer
            // Zoolander.
            "" | "config_reloaded" => Change::None,
            _ => Change::Everything,
        })
    }

    /// Everything the shell should know; what it already does is dropped
    /// by [`crate::stream::Dedup`].
    pub fn events(&self) -> Vec<CompositorEvent> {
        let mut events = vec![CompositorEvent::Monitors(self.monitors())];
        events.extend(self.navigation().into_iter().map(|(monitor, model)| CompositorEvent::Navigation { monitor, model }));
        events.push(CompositorEvent::Clients(self.clients()));
        events.push(CompositorEvent::FocusedClient(self.focused()));
        events.extend(self.keyboard_layout.clone().map(CompositorEvent::KeyboardLayout));
        events
    }

    pub fn monitors(&self) -> Vec<MonitorInfo> {
        let shown = self.outputs.iter().filter(|output| output.enabled);
        shown.map(|o| MonitorInfo { name: o.name.clone(), x: o.x, y: o.y, width: o.logical_width, height: o.logical_height, scale: o.scale as f32, active: o.focused }).collect()
    }

    /// The bar's id of each workspace, in Zoolander's order: a number is its
    /// own id. Two names on one monitor whose ids meet take the next free
    /// one; a scratchpad has none.
    fn ids(&self) -> Vec<Option<u32>> {
        let mut ids: Vec<Option<u32>> = Vec::with_capacity(self.workspaces.len());
        for workspace in &self.workspaces {
            let id = (!workspace.special).then(|| {
                let mut id = crate::model::workspace_id(&workspace.name);
                while ids.iter().zip(&self.workspaces).any(|(taken, other)| *taken == Some(id) && other.output == workspace.output) {
                    id = id.checked_add(1).unwrap_or(crate::model::UNNUMBERED_ID_BASE);
                }
                id
            });
            ids.push(id);
        }
        ids
    }

    /// The regular workspaces of `output` with their ids: numbers in their
    /// order, then the names in Zoolander's.
    fn numbered(&self, output: &str) -> Vec<(u32, &Workspace)> {
        let here = self.ids().into_iter().zip(&self.workspaces).filter(|(_, w)| w.output.as_deref() == Some(output));
        let mut list: Vec<(u32, &Workspace)> = here.filter_map(|(id, w)| Some((id?, w))).collect();
        list.sort_by_key(|(id, _)| (*id).min(crate::model::UNNUMBERED_ID_BASE));
        list
    }

    pub fn navigation(&self) -> Vec<(String, NavigationModel)> {
        let mut monitors: BTreeSet<&str> = self.outputs.iter().filter(|o| o.enabled).map(|o| o.name.as_str()).collect();
        monitors.extend(self.workspaces.iter().filter_map(|w| w.output.as_deref()));
        monitors
            .into_iter()
            .map(|monitor| {
                let workspaces = self
                    .numbered(monitor)
                    .into_iter()
                    .map(|(id, w)| {
                        let mut windows = self.windows.iter().filter(|window| window.on(w)).peekable();
                        WorkspaceStatus { id, name: w.name.clone(), active: w.active, occupied: windows.peek().is_some(), urgent: windows.any(|window| window.urgent), layout: w.layout.clone() }
                    })
                    .collect();
                (monitor.to_string(), NavigationModel::Workspaces { workspaces })
            })
            .collect()
    }

    /// The name of workspace `id` on `monitor` (the focused one when
    /// empty): a number nobody has used yet is its own name, and Zoolander
    /// creates it.
    pub fn workspace_name(&self, monitor: &str, id: u32) -> Option<String> {
        let monitor = if monitor.is_empty() { self.outputs.iter().find(|o| o.focused).map(|o| o.name.as_str())? } else { monitor };
        let known = self.numbered(monitor).into_iter().find(|(known, _)| *known == id).map(|(_, w)| w.name.clone());
        known.or_else(|| (!crate::model::is_unnumbered(id)).then(|| id.to_string()))
    }

    /// The workspace `monitor` shows, when another monitor has the focus.
    pub fn shown_elsewhere(&self, monitor: &str) -> Option<&str> {
        self.outputs.iter().find(|o| o.name == monitor && !o.focused)?;
        self.workspaces.iter().find(|w| w.active && !w.special && w.output.as_deref() == Some(monitor)).map(|w| w.name.as_str())
    }

    pub fn window(&self, address: u64) -> Option<&Window> {
        self.windows.iter().find(|w| w.address == address)
    }

    /// Where the window stands in Zoolander's own order.
    pub fn place(&self, address: u64) -> Option<usize> {
        self.windows.iter().position(|w| w.address == address)
    }

    pub fn focused_window(&self) -> Option<&Window> {
        self.window(self.focused?)
    }

    pub fn focused(&self) -> Option<ClientInfo> {
        self.focused_window().map(|w| self.client(w, &self.ids()))
    }

    pub fn clients(&self) -> Vec<ClientInfo> {
        let ids = self.ids();
        self.windows.iter().map(|w| self.client(w, &ids)).collect()
    }

    fn client(&self, w: &Window, ids: &[Option<u32>]) -> ClientInfo {
        let home = self.workspaces.iter().position(|workspace| w.on(workspace));
        ClientInfo {
            id: w.address,
            title: w.title.clone(),
            app_id: w.app_id.clone(),
            monitor: w.output().to_string(),
            tags: home.and_then(|at| ids[at]).into_iter().collect(),
            focused: self.focused == Some(w.address),
            floating: w.floating,
            fullscreen: w.fullscreen,
            minimized: w.minimized,
            geometry: (w.width > 0 && w.height > 0).then_some((w.x, w.y, w.width, w.height)),
            on_special: w.special,
            special_shown: w.special && home.is_some_and(|at| self.workspaces[at].active),
        }
    }
}
