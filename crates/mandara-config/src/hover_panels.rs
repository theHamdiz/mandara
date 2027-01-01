//! Hover panels (`[hover_panels.<id>]`): surfaces that open when the pointer
//! rests on a screen edge or corner. A panel lists widgets (plugin sidebar
//! cards by plugin id, plus [`CLOCK_WIDGET`]); the presets are copied into
//! ordinary entries, so editing one never changes the preset.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The user's panels, by id.
pub type HoverPanels = BTreeMap<String, HoverPanel>;

/// Most panels shown: each keeps state on every display.
pub const MAX_PANELS: usize = 16;
/// Most widgets in one panel: every one is a live view.
pub const MAX_WIDGETS: usize = 16;
/// The built-in large clock, which is not a plugin card.
pub const CLOCK_WIDGET: &str = "clock";

/// Bounds applied to hand-edited values. Lengths are logical px.
pub mod ranges {
    pub const WIDTH: (f32, f32) = (220.0, 720.0);
    /// 0 fits the content.
    pub const HEIGHT: (f32, f32) = (0.0, 900.0);
    pub const MARGIN: (f32, f32) = (0.0, 96.0);
    pub const TRIGGER: (f32, f32) = (1.0, 32.0);
    /// Share of the edge that triggers.
    pub const TRIGGER_LENGTH: (f32, f32) = (0.05, 1.0);
    pub const OPEN_DELAY_MS: (u64, u64) = (0, 2_000);
    pub const CLOSE_DELAY_MS: (u64, u64) = (0, 3_000);
    pub const GAP: (f32, f32) = (0.0, 48.0);
    pub const PADDING: (f32, f32) = (0.0, 48.0);
    pub const RADIUS: (f32, f32) = (0.0, 48.0);
}

/// The screen edge or corner that opens a panel.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PanelEdge {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl PanelEdge {
    /// `(horizontal, vertical)`: -1 is left or top, 1 right or bottom, 0 centred.
    pub fn sides(self) -> (i8, i8) {
        match self {
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
            Self::Top => (0, -1),
            Self::Bottom => (0, 1),
            Self::TopLeft => (-1, -1),
            Self::TopRight => (1, -1),
            Self::BottomLeft => (-1, 1),
            Self::BottomRight => (1, 1),
        }
    }

    /// The edge as seen in a right-to-left layout.
    pub fn mirrored(self, rtl: bool) -> Self {
        if !rtl {
            return self;
        }
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::TopLeft => Self::TopRight,
            Self::TopRight => Self::TopLeft,
            Self::BottomLeft => Self::BottomRight,
            Self::BottomRight => Self::BottomLeft,
            other => other,
        }
    }
}

/// How a panel appears.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PanelLook {
    /// Slides out of its edge.
    #[default]
    Drawer,
    /// Fades in over the screen.
    Overlay,
}

/// One `[hover_panels.<id>]` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HoverPanel {
    pub enabled: bool,
    pub edge: PanelEdge,
    pub look: PanelLook,
    pub width: f32,
    pub height: f32,
    /// Distance from the screen edge; 0 attaches a drawer to it.
    pub margin: f32,
    /// Depth of the strip that triggers the panel.
    pub trigger: f32,
    pub trigger_length: f32,
    pub open_delay_ms: u64,
    pub close_delay_ms: u64,
    /// Stay open after the pointer leaves, until Esc or a click outside.
    pub keep_open: bool,
    /// A click inside keeps the panel open the same way.
    pub click_to_pin: bool,
    /// Space between widgets.
    pub gap: f32,
    pub padding: f32,
    pub radius: f32,
    pub widgets: Vec<String>,
    /// Cards side by side (1 to 3).
    pub columns: u8,
}

impl Default for HoverPanel {
    fn default() -> Self {
        Self {
            enabled: true,
            edge: PanelEdge::default(),
            look: PanelLook::default(),
            width: 360.0,
            height: 0.0,
            margin: 0.0,
            trigger: 3.0,
            trigger_length: 0.4,
            open_delay_ms: 150,
            close_delay_ms: 350,
            keep_open: false,
            click_to_pin: true,
            gap: 12.0,
            padding: 16.0,
            radius: 24.0,
            widgets: Vec::new(),
            columns: 1,
        }
    }
}

impl HoverPanel {
    /// A copy with every number inside its range, for drawing. The saved
    /// config is left as the user wrote it.
    pub fn sanitized(&self) -> Self {
        let d = Self::default();
        let fit = |v: f32, (lo, hi): (f32, f32), fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let mut widgets = self.widgets.clone();
        widgets.truncate(MAX_WIDGETS);
        Self {
            width: fit(self.width, ranges::WIDTH, d.width),
            height: fit(self.height, ranges::HEIGHT, d.height),
            margin: fit(self.margin, ranges::MARGIN, d.margin),
            trigger: fit(self.trigger, ranges::TRIGGER, d.trigger),
            trigger_length: fit(
                self.trigger_length,
                ranges::TRIGGER_LENGTH,
                d.trigger_length,
            ),
            open_delay_ms: self
                .open_delay_ms
                .clamp(ranges::OPEN_DELAY_MS.0, ranges::OPEN_DELAY_MS.1),
            close_delay_ms: self
                .close_delay_ms
                .clamp(ranges::CLOSE_DELAY_MS.0, ranges::CLOSE_DELAY_MS.1),
            gap: fit(self.gap, ranges::GAP, d.gap),
            padding: fit(self.padding, ranges::PADDING, d.padding),
            radius: fit(self.radius, ranges::RADIUS, d.radius),
            widgets,
            columns: self.columns.clamp(1, 3),
            ..self.clone()
        }
    }
}

/// Ready-made panels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PanelPreset {
    Volume,
    Controls,
    Clock,
    Dashboard,
    Session,
    Utilities,
}

impl PanelPreset {
    pub const ALL: [Self; 6] = [
        Self::Volume,
        Self::Controls,
        Self::Clock,
        Self::Dashboard,
        Self::Session,
        Self::Utilities,
    ];
    pub const IDS: [&'static str; 6] = [
        "volume",
        "controls",
        "clock",
        "dashboard",
        "session",
        "utilities",
    ];

    pub fn id(self) -> &'static str {
        Self::IDS[self as usize]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == s)
    }

    pub fn panel(self) -> HoverPanel {
        let widgets = |ids: &[&str]| ids.iter().map(|s| (*s).to_string()).collect();
        let base = HoverPanel::default();
        match self {
            Self::Volume => HoverPanel {
                widgets: widgets(&["audio"]),
                ..base
            },
            Self::Controls => HoverPanel {
                edge: PanelEdge::TopRight,
                width: 400.0,
                trigger: 8.0,
                widgets: widgets(&["quick-settings", "audio", "media"]),
                ..base
            },
            Self::Clock => HoverPanel {
                edge: PanelEdge::Top,
                look: PanelLook::Overlay,
                width: 420.0,
                margin: 48.0,
                trigger_length: 0.2,
                click_to_pin: false,
                widgets: widgets(&[CLOCK_WIDGET]),
                ..base
            },
            Self::Dashboard => HoverPanel {
                edge: PanelEdge::Top,
                width: 720.0,
                trigger_length: 0.3,
                columns: 2,
                widgets: widgets(&[CLOCK_WIDGET, "media", "weather", "resources"]),
                ..base
            },
            // Left, so it doesn't share an edge with the volume drawer.
            Self::Session => HoverPanel {
                edge: PanelEdge::Left,
                width: 260.0,
                trigger_length: 0.3,
                widgets: widgets(&["session"]),
                ..base
            },
            Self::Utilities => HoverPanel {
                edge: PanelEdge::BottomRight,
                width: 400.0,
                trigger: 8.0,
                widgets: widgets(&["notifications", "quick-settings"]),
                ..base
            },
        }
    }
}

/// Copies `preset` into `panels` under a free id (`volume`, `volume-2`, …),
/// which it returns. `None` when the table is full.
pub fn add_preset(panels: &mut HoverPanels, preset: PanelPreset) -> Option<String> {
    if panels.len() >= MAX_PANELS {
        return None;
    }
    let mut id = preset.id().to_string();
    let mut n = 2;
    while panels.contains_key(&id) {
        id = format!("{}-{n}", preset.id());
        n += 1;
    }
    panels.insert(id.clone(), preset.panel());
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_get_free_ids_and_are_within_range() {
        let mut panels = HoverPanels::new();
        assert_eq!(
            add_preset(&mut panels, PanelPreset::Volume).as_deref(),
            Some("volume")
        );
        assert_eq!(
            add_preset(&mut panels, PanelPreset::Volume).as_deref(),
            Some("volume-2")
        );
        for preset in PanelPreset::ALL {
            assert_eq!(preset.panel().sanitized(), preset.panel());
        }
    }

    #[test]
    fn hand_edits_are_clamped_and_edges_mirror() {
        let panel: HoverPanel = toml::from_str("edge = \"top-left\"\nwidth = 9000.0\n").unwrap();
        assert_eq!(panel.sanitized().width, ranges::WIDTH.1);
        assert_eq!(panel.edge.mirrored(true), PanelEdge::TopRight);
        assert_eq!(panel.edge.mirrored(false), PanelEdge::TopLeft);
    }
}
