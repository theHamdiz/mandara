//! `[bar_menu]`: the customizable right-click menu on the bar, and the
//! hover menus on screen edges.
//!
//! Built-in shortcuts keep their order; custom items run a program with
//! its arguments directly, never through a shell.

use serde::{Deserialize, Serialize};

use crate::ShellConfig;
use crate::desktop_menu::{CustomError, MenuItem, split_argv};
use crate::surfaces::BarRightClick;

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
    /// These three are tiles of the main menu; a menu has them only when
    /// they are written into it.
    Sidebar,
    EditDesktop,
    ReloadConfig,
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

    /// Whether the menu shows any row. One that doesn't opens nothing.
    pub fn has_rows(&self) -> bool {
        self.items().iter().any(|item| item.enabled)
    }

    /// Turns the built-in rows back on.
    fn restore_rows(&mut self) {
        let mut items = self.items();
        for item in items.iter_mut().filter(|i| i.id != BarMenuItemId::Custom && i.profile.is_empty()) {
            item.enabled = true;
        }
        self.items = items;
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

/// Keeps what opens a shortcuts menu in step with its rows after an edit of
/// `before`: with every row off, the bar's right-click is set to *Nothing*
/// (and a hover menu is switched off), so the switch says what happens.
/// Choosing such a menu again brings its built-in rows back.
pub(crate) fn settle(before: &ShellConfig, next: &mut ShellConfig) {
    let was_menu = |id: &str| before.bars.bars.get(id).is_some_and(|bar| bar.right_click == BarRightClick::Menu);
    if !next.bar_menu.has_rows() && next.bars.bars.iter().any(|(id, bar)| bar.right_click == BarRightClick::Menu && !was_menu(id)) {
        next.bar_menu.restore_rows();
    }
    for (at, menu) in next.edges.menus.iter_mut().enumerate() {
        let opened = |menu: &EdgeMenu| menu.enabled && menu.open == EdgeOpen::Menu;
        if opened(menu) && !menu.as_bar_menu().has_rows() && !before.edges.menus.get(at).is_some_and(opened) {
            let mut rows = menu.as_bar_menu();
            rows.restore_rows();
            menu.set_items(rows);
        }
    }
    close_empty(next);
}

/// Switches off what would open a menu without rows. Returns whether
/// anything did.
pub(crate) fn close_empty(cfg: &mut ShellConfig) -> bool {
    let mut changed = false;
    if cfg.bars.bars.values().any(|bar| bar.right_click == BarRightClick::Menu) && !cfg.bar_menu.has_rows() {
        for bar in cfg.bars.bars.values_mut().filter(|bar| bar.right_click == BarRightClick::Menu) {
            bar.right_click = BarRightClick::None;
        }
        changed = true;
    }
    for menu in cfg.edges.menus.iter_mut().filter(|menu| menu.enabled && menu.open == EdgeOpen::Menu) {
        if !menu.as_bar_menu().has_rows() {
            menu.enabled = false;
            changed = true;
        }
    }
    changed
}

/// [`close_empty`] for settings put together from two edits, each of which
/// left a row: copied only when something opens nothing.
pub(crate) fn close_empty_shared(cfg: &mut std::sync::Arc<ShellConfig>) {
    let nothing = |cfg: &ShellConfig| {
        cfg.bars.bars.values().any(|bar| bar.right_click == BarRightClick::Menu) && !cfg.bar_menu.has_rows()
            || cfg.edges.menus.iter().any(|menu| menu.enabled && menu.open == EdgeOpen::Menu && !menu.as_bar_menu().has_rows())
    };
    if nothing(cfg) {
        close_empty(std::sync::Arc::make_mut(cfg));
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

    /// Every row off is the same as *Nothing*, and says so.
    #[test]
    fn a_menu_without_rows_switches_its_right_click_off() {
        let edit = |before: &ShellConfig, edit: &dyn Fn(&mut ShellConfig)| {
            let mut next = before.clone();
            edit(&mut next);
            settle(before, &mut next);
            next
        };
        let all_off = |menu: &mut BarMenuConfig| (0..menu.items().len()).for_each(|at| menu.set_enabled(at, false));
        let cfg = edit(&ShellConfig::default(), &|c| c.bar_mut().right_click = BarRightClick::Menu);
        let one_left = edit(&cfg, &|c| (1..c.bar_menu.items().len()).for_each(|at| c.bar_menu.set_enabled(at, false)));
        assert_eq!(one_left.bar().right_click, BarRightClick::Menu);
        let off = edit(&one_left, &|c| c.bar_menu.set_enabled(0, false));
        assert_eq!(off.bar().right_click, BarRightClick::None);
        // A row turned on again opens nothing by itself.
        let row = edit(&off, &|c| c.bar_menu.set_enabled(2, true));
        assert_eq!(row.bar().right_click, BarRightClick::None);
        // Choosing the empty menu brings its rows back.
        let again = edit(&off, &|c| c.bar_mut().right_click = BarRightClick::Menu);
        assert!(again.bar().right_click == BarRightClick::Menu && again.bar_menu.items().iter().all(|i| i.enabled));
        // Another choice isn't touched by the rows.
        let main = edit(&ShellConfig::default(), &|c| all_off(&mut c.bar_menu));
        assert_eq!(main.bar().right_click, BarRightClick::MainMenu);

        // A hover menu the same way, with its own switch.
        let hover = edit(&ShellConfig::default(), &|c| c.edges.menus.push(EdgeMenu::default()));
        assert!(hover.edges.menus[0].enabled);
        let empty = edit(&hover, &|c| {
            let mut rows = c.edges.menus[0].as_bar_menu();
            all_off(&mut rows);
            c.edges.menus[0].set_items(rows);
        });
        assert!(!empty.edges.menus[0].enabled);
        let on = edit(&empty, &|c| c.edges.menus[0].enabled = true);
        assert!(on.edges.menus[0].enabled && on.edges.menus[0].as_bar_menu().has_rows());

        // Saved that way by an earlier version.
        let mut old = cfg.clone();
        all_off(&mut old.bar_menu);
        assert!(crate::upgrade::upgrade(&mut old) && old.bar().right_click == BarRightClick::None);
        assert!(!crate::upgrade::upgrade(&mut old));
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
