//! `[bar_menu]`: the customizable right-click menu on the bar, and the
//! hover menus on screen edges.
//!
//! Built-in shortcuts keep their order; custom items run a program with
//! its arguments directly, never through a shell.

use serde::{Deserialize, Serialize};

use crate::desktop_menu::{CustomError, MenuItem, split_argv};

/// Bounds of the bar menu.
pub mod ranges {
    pub const MAX_CUSTOM: usize = 12;
    pub const MAX_EDGE_MENUS: usize = 4;
    pub const MAX_LABEL_CHARS: usize = 40;
}

/// A built-in shortcut.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BarMenuItemId {
    MainMenu,
    Studio,
    Launcher,
    Screenshot,
    Clipboard,
    Wallpaper,
    NextWallpaper,
    Profiles,
    Custom,
    #[serde(other)]
    Unknown,
}

impl BarMenuItemId {
    pub const BUILTIN: [Self; 8] = [
        Self::MainMenu,
        Self::Studio,
        Self::Launcher,
        Self::Screenshot,
        Self::Clipboard,
        Self::Wallpaper,
        Self::NextWallpaper,
        Self::Profiles,
    ];
}

/// One row of the bar menu.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarMenuItem {
    pub id: BarMenuItemId,
    pub enabled: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Preset name when `id` is Profiles and this row applies one profile.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile: String,
}

impl Default for BarMenuItem {
    fn default() -> Self {
        Self {
            id: BarMenuItemId::Unknown,
            enabled: true,
            label: String::new(),
            icon: String::new(),
            command: Vec::new(),
            profile: String::new(),
        }
    }
}

impl BarMenuItem {
    pub fn builtin(id: BarMenuItemId) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    pub fn custom(label: &str, icon: &str, line: &str) -> Result<Self, CustomError> {
        let item = Self {
            id: BarMenuItemId::Custom,
            enabled: true,
            label: label.trim().to_string(),
            icon: icon.trim().to_string(),
            command: split_argv(line)?,
            profile: String::new(),
        };
        item.check()?;
        Ok(item)
    }

    pub fn check(&self) -> Result<(), CustomError> {
        if self.id != BarMenuItemId::Custom {
            return Ok(());
        }
        let as_desktop = MenuItem {
            id: crate::desktop_menu::MenuItemId::Custom,
            enabled: true,
            label: self.label.clone(),
            icon: self.icon.clone(),
            command: self.command.clone(),
        };
        as_desktop.check()
    }

    pub fn argv(&self) -> Option<(&str, &[String])> {
        self.check().ok()?;
        let (program, rest) = self.command.split_first()?;
        Some((program.as_str(), rest))
    }

    /// The custom command as one line, for Studio.
    pub fn command_line(&self) -> String {
        crate::desktop_menu::join_argv(&self.command)
    }
}

/// `[bar_menu]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarMenuConfig {
    pub items: Vec<BarMenuItem>,
}

impl Default for BarMenuConfig {
    fn default() -> Self {
        Self {
            items: BarMenuItemId::BUILTIN
                .into_iter()
                .map(BarMenuItem::builtin)
                .collect(),
        }
    }
}

impl BarMenuConfig {
    pub fn items(&self) -> Vec<BarMenuItem> {
        let mut out = Vec::new();
        let mut custom = 0;
        for item in &self.items {
            match item.id {
                BarMenuItemId::Unknown => {}
                BarMenuItemId::Custom => {
                    if custom < ranges::MAX_CUSTOM && item.check().is_ok() {
                        custom += 1;
                        out.push(item.clone());
                    }
                }
                id if out
                    .iter()
                    .any(|o: &BarMenuItem| o.id == id && o.profile == item.profile) => {}
                _ => out.push(item.clone()),
            }
        }
        for id in BarMenuItemId::BUILTIN {
            // A named profile row is not the built-in Profiles shortcut.
            if !out.iter().any(|o| o.id == id && o.profile.is_empty()) {
                out.push(BarMenuItem::builtin(id));
            }
        }
        out
    }

    pub fn set_enabled(&mut self, at: usize, on: bool) {
        let mut items = self.items();
        if let Some(item) = items.get_mut(at) {
            item.enabled = on;
        }
        self.items = items;
    }

    pub fn move_item(&mut self, at: usize, up: bool) -> bool {
        let mut items = self.items();
        let to = if up {
            at.checked_sub(1)
        } else {
            Some(at + 1).filter(|t| *t < items.len())
        };
        match to {
            Some(to) if at < items.len() => {
                items.swap(at, to);
                self.items = items;
                true
            }
            _ => false,
        }
    }

    pub fn add_custom(&mut self, item: BarMenuItem) {
        let mut items = self.items();
        if items
            .iter()
            .filter(|i| i.id == BarMenuItemId::Custom)
            .count()
            < ranges::MAX_CUSTOM
        {
            items.push(item);
        }
        self.items = items;
    }

    pub fn remove_custom(&mut self, at: usize) {
        let mut items = self.items();
        if items.get(at).is_some_and(|i| {
            i.id == BarMenuItemId::Custom
                || (i.id == BarMenuItemId::Profiles && !i.profile.is_empty())
        }) {
            items.remove(at);
        }
        self.items = items;
    }

    /// Adds a row that applies the saved profile `name`.
    pub fn add_profile(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let mut items = self.items();
        if items
            .iter()
            .any(|i| i.id == BarMenuItemId::Profiles && i.profile.eq_ignore_ascii_case(name))
        {
            return;
        }
        items.push(BarMenuItem {
            id: BarMenuItemId::Profiles,
            profile: name.to_string(),
            label: name.to_string(),
            ..BarMenuItem::default()
        });
        self.items = items;
    }
}

/// Which screen edge a hover menu uses.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeSide {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

/// What resting on an edge opens.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeOpen {
    /// A shortcuts menu of [`EdgeMenu::items`].
    #[default]
    Menu,
    /// The sidebar, even when hover-reveal is off for that edge.
    Sidebar,
}

/// A hover menu or sidebar on one screen edge (`[[edges.menus]]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeMenu {
    pub enabled: bool,
    pub edge: EdgeSide,
    pub open: EdgeOpen,
    pub items: Vec<BarMenuItem>,
}

impl Default for EdgeMenu {
    fn default() -> Self {
        Self {
            enabled: true,
            edge: EdgeSide::Left,
            open: EdgeOpen::Menu,
            items: BarMenuConfig::default().items,
        }
    }
}

impl EdgeMenu {
    /// Same item helpers as the bar menu, on this edge's own list.
    pub fn as_bar_menu(&self) -> BarMenuConfig {
        BarMenuConfig {
            items: self.items.clone(),
        }
    }

    pub fn set_items(&mut self, menu: BarMenuConfig) {
        self.items = menu.items;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_builtins_come_back() {
        let cfg = BarMenuConfig {
            items: vec![BarMenuItem::builtin(BarMenuItemId::Studio)],
        };
        let items = cfg.items();
        assert_eq!(items[0].id, BarMenuItemId::Studio);
        assert!(items.iter().any(|i| i.id == BarMenuItemId::Launcher));
        assert_eq!(items.len(), BarMenuItemId::BUILTIN.len());
    }

    #[test]
    fn a_named_profile_row_does_not_hide_the_profiles_shortcut() {
        let cfg = BarMenuConfig {
            items: vec![BarMenuItem {
                id: BarMenuItemId::Profiles,
                profile: "Night".into(),
                label: "Night".into(),
                ..BarMenuItem::default()
            }],
        };
        let items = cfg.items();
        assert!(items.iter().any(|i| i.profile == "Night"));
        assert!(
            items
                .iter()
                .any(|i| i.id == BarMenuItemId::Profiles && i.profile.is_empty()),
            "the built-in Profiles shortcut comes back beside a named row"
        );
    }

    #[test]
    fn custom_items_need_a_program() {
        assert!(BarMenuItem::custom("Files", "folder", "nautilus").is_ok());
        assert!(BarMenuItem::custom("", "folder", "nautilus").is_err());
    }

    #[test]
    fn a_named_profile_row_is_kept() {
        let mut cfg = BarMenuConfig::default();
        cfg.add_profile("Night");
        assert!(cfg.items().iter().any(|i| i.profile == "Night"));
        cfg.add_profile("Night");
        assert_eq!(
            cfg.items().iter().filter(|i| i.profile == "Night").count(),
            1
        );
        let at = cfg
            .items()
            .iter()
            .position(|i| i.profile == "Night")
            .expect("profile row");
        cfg.remove_custom(at);
        assert!(cfg.items().iter().all(|i| i.profile != "Night"));
        let builtin = cfg
            .items()
            .iter()
            .position(|i| i.id == BarMenuItemId::Profiles && i.profile.is_empty())
            .expect("built-in profiles row");
        cfg.remove_custom(builtin);
        assert!(
            cfg.items()
                .iter()
                .any(|i| i.id == BarMenuItemId::Profiles && i.profile.is_empty()),
            "the built-in Profiles row stays"
        );
    }

    #[test]
    fn an_edge_can_open_the_sidebar() {
        let menu = EdgeMenu {
            open: EdgeOpen::Sidebar,
            ..EdgeMenu::default()
        };
        assert_eq!(menu.open, EdgeOpen::Sidebar);
        assert!(!menu.items.is_empty());
    }
}
