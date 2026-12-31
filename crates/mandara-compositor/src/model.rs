//! Compositor-neutral navigation model.
//!
//! MangoWM's, River's and Pinnacle's tags and Niri/Hyprland/Umbriel/Sway/KWin/Aqueous/labwc/COSMIC/Jay/Zoolander's workspaces are
//! modelled natively rather than squeezed into a lowest-common-denominator
//! struct.

use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompositorKind {
    MangoWM,
    Niri,
    Hyprland,
    Umbriel,
    Sway,
    River,
    KWin,
    Aqueous,
    Labwc,
    Cosmic,
    DriftWM,
    Jay,
    Pinnacle,
    Scroll,
    Dwl,
    Zoolander,
}

impl CompositorKind {
    /// The integration target for this compositor.
    pub const fn target(self) -> mandara_config::compositor::Target {
        use mandara_config::compositor::Target;
        match self {
            CompositorKind::MangoWM => Target::Mango,
            CompositorKind::Niri => Target::Niri,
            CompositorKind::Hyprland => Target::Hyprland,
            CompositorKind::Umbriel => Target::Umbriel,
            CompositorKind::Sway => Target::Sway,
            CompositorKind::River => Target::River,
            CompositorKind::KWin => Target::KWin,
            CompositorKind::Aqueous => Target::Aqueous,
            CompositorKind::Labwc => Target::Labwc,
            CompositorKind::Cosmic => Target::Cosmic,
            CompositorKind::DriftWM => Target::Drift,
            CompositorKind::Jay => Target::Jay,
            CompositorKind::Pinnacle => Target::Pinnacle,
            CompositorKind::Scroll => Target::Scroll,
            CompositorKind::Dwl => Target::Dwl,
            CompositorKind::Zoolander => Target::Zoolander,
        }
    }
}

/// One MangoWM, River, Pinnacle or dwl tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagStatus {
    /// `1..=9` on MangoWM and River. On Pinnacle, whose outputs each have
    /// their own list of any length, the tag's place in it from 1. On dwl
    /// as many as its `config.h` sets.
    pub id: u32,
    /// The tag's own name where the compositor gives tags one (Pinnacle);
    /// empty elsewhere, and when the name is just its number.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub active: bool,
    pub occupied: bool,
    pub urgent: bool,
    pub client_count: u32,
    /// Layout symbol for this tag (e.g. `T`, `S`, `M`).
    pub layout: String,
}

/// The first id of a workspace that has no number (Sway's named
/// workspaces): ids from here on are made up and stable per name, and can
/// never equal a real workspace number (Sway's numbers stop below it).
pub const UNNUMBERED_ID_BASE: u32 = 1 << 31;

/// Whether `id` belongs to a workspace without a number
/// ([`UNNUMBERED_ID_BASE`]): show its name, never the id.
pub fn is_unnumbered(id: u32) -> bool {
    id >= UNNUMBERED_ID_BASE
}

/// The id of a workspace known by its name alone: a hash of it in the range
/// from [`UNNUMBERED_ID_BASE`] (FNV-1a, so it's the same in every snapshot
/// and every run).
pub(crate) fn unnumbered_id(name: &str) -> u32 {
    const FNV_OFFSET: u32 = 0x811c_9dc5;
    const FNV_PRIME: u32 = 0x0100_0193;
    let hash = name.bytes().fold(FNV_OFFSET, |h, b| (h ^ u32::from(b)).wrapping_mul(FNV_PRIME));
    UNNUMBERED_ID_BASE | (hash & !UNNUMBERED_ID_BASE)
}

/// The id of a workspace whose name may be a number (Zoolander): the number
/// when it is written the way a number is, otherwise [`unnumbered_id`].
pub(crate) fn workspace_id(name: &str) -> u32 {
    name.parse().ok().filter(|n: &u32| *n > 0 && !is_unnumbered(*n) && n.to_string() == name).unwrap_or_else(|| unnumbered_id(name))
}

/// One linear / scrollable workspace (Niri, Hyprland, Umbriel, Sway, scroll, Zoolander).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceStatus {
    /// Its number (what "go to workspace N" takes), or a made-up id from
    /// [`UNNUMBERED_ID_BASE`] up for a workspace without one.
    pub id: u32,
    pub name: String,
    pub active: bool,
    pub occupied: bool,
    pub urgent: bool,
    /// The workspace's own layout where the compositor has one per
    /// workspace (Umbriel: `scrolling`, `dwindle`, `master`, `stacking`;
    /// Sway: its container layout, `splith`, `splitv`, `tabbed`,
    /// `stacked`); empty elsewhere.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub layout: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavigationModel {
    BitmaskTags {
        tags: Vec<TagStatus>,
        active_layout: String,
        keymode: String,
    },
    Workspaces {
        workspaces: Vec<WorkspaceStatus>,
    },
}

impl NavigationModel {
    /// IDs of the active tags or workspaces, including named workspaces.
    pub fn active_ids(&self) -> impl Iterator<Item = u32> + '_ {
        let (tags, workspaces): (&[TagStatus], &[WorkspaceStatus]) = match self {
            Self::BitmaskTags { tags, .. } => (tags, &[]),
            Self::Workspaces { workspaces } => (&[], workspaces),
        };
        tags.iter()
            .filter(|t| t.active)
            .map(|t| t.id)
            .chain(workspaces.iter().filter(|w| w.active).map(|w| w.id))
    }

    /// At least one of these client tags is currently active.
    pub fn contains_active(&self, ids: &[u32]) -> bool {
        self.active_ids().any(|id| ids.contains(&id))
    }

    /// Bit `n-1` for active numeric tags in the range 1..=32.
    /// Named-workspace membership uses [`Self::contains_active`].
    pub fn active_mask(&self) -> u32 {
        self.active_ids()
            .filter_map(|id| id.checked_sub(1).and_then(|bit| 1u32.checked_shl(bit)))
            .fold(0, |mask, bit| mask | bit)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub monitor: String,
    pub tags: Vec<u32>,
    pub focused: bool,
    pub floating: bool,
    pub fullscreen: bool,
    /// The compositor reports this window as minimized, not covering its output.
    #[serde(default)]
    pub minimized: bool,
    /// Layout-space geometry `(x, y, width, height)` when the compositor
    /// reports it (used for window screenshots).
    pub geometry: Option<(i32, i32, i32, i32)>,
    /// The window belongs to a special workspace.
    #[serde(default)]
    pub on_special: bool,
    /// That special workspace is currently shown on the window's output.
    #[serde(default)]
    pub special_shown: bool,
}

impl ClientInfo {
    /// Whether `other` is the same window in the same state, whatever its
    /// title says now.
    pub fn same_but_title(&self, other: &Self) -> bool {
        let Self { id, title: _, app_id, monitor, tags, focused, floating, fullscreen, minimized, geometry, on_special, special_shown } = self;
        *id == other.id
            && *app_id == other.app_id
            && *monitor == other.monitor
            && *tags == other.tags
            && *focused == other.focused
            && *floating == other.floating
            && *fullscreen == other.fullscreen
            && *minimized == other.minimized
            && *geometry == other.geometry
            && *on_special == other.on_special
            && *special_shown == other.special_shown
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub active: bool,
}

/// A shortcut as the running compositor holds it, for a compositor whose
/// config is a program and can't be read as a file (Pinnacle, Zoolander).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveBind {
    /// Normalized like every other chord Mandara compares.
    pub chord: String,
    /// What the person's config says it does; empty when it says nothing.
    pub description: String,
    /// The group the config filed it under; may be empty.
    pub group: String,
}

/// Events pushed by a driver's watch streams.
#[derive(Clone, Debug, PartialEq)]
pub enum CompositorEvent {
    /// Navigation state for a monitor changed.
    Navigation {
        monitor: String,
        model: NavigationModel,
    },
    /// The focused client changed (or its title did).
    FocusedClient(Option<ClientInfo>),
    /// The full window list changed.
    Clients(Vec<ClientInfo>),
    Monitors(Vec<MonitorInfo>),
    /// Another monitor has the focus, also one without windows (compositors
    /// that don't send it with [`Self::Monitors`]).
    FocusedMonitor(String),
    Keymode(String),
    KeyboardLayout(String),
    /// The compositor's own overview opened (`true`) or began to close
    /// (Niri's `OverviewOpenedOrClosed`, Umbriel's `overview`).
    Overview(bool),
}

/// What a key pressed while the compositor's overview is open asks of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewStep {
    Close,
    Left,
    Right,
    Up,
    Down,
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn active_membership_preserves_named_and_large_numbered_workspaces() {
        let model = NavigationModel::Workspaces {
            workspaces: [7, 64, UNNUMBERED_ID_BASE]
                .into_iter()
                .map(|id| WorkspaceStatus {
                    id,
                    name: id.to_string(),
                    active: id != 7,
                    occupied: true,
                    urgent: false,
                    layout: String::new(),
                })
                .collect(),
        };
        assert!(model.contains_active(&[64]));
        assert!(model.contains_active(&[UNNUMBERED_ID_BASE]));
        assert!(!model.contains_active(&[7]));
        assert_eq!(
            model.active_ids().collect::<Vec<_>>(),
            [64, UNNUMBERED_ID_BASE]
        );
        assert_eq!(model.active_mask(), 0);
    }
}
