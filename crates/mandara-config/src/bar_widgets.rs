//! Custom bar widgets (`[bar_widgets.<id>]`) and named menus
//! (`[menus.<id>]`). A widget shows on the bar once its id is in a bar zone,
//! like any plugin id (a plugin of the same id wins).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::bar_menu::{BarMenuItem, BarMenuItemId};

pub type BarWidgets = BTreeMap<String, BarWidget>;
pub type NamedMenus = BTreeMap<String, NamedMenu>;

/// What a widget is.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WidgetKind {
    /// An icon that runs a command.
    #[default]
    Action,
    /// An icon and label that opens a named menu, or runs a command.
    Button,
    /// Opens and closes a hover panel.
    Drawer,
}

/// One `[bar_widgets.<id>]` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarWidget {
    pub enabled: bool,
    pub kind: WidgetKind,
    /// A Mandara icon name or a theme icon.
    pub icon: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Program and arguments, run without a shell.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Id in `[menus]`, for a button.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub menu: String,
    /// Id in `[hover_panels]`, for a drawer.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub panel: String,
    /// Open the menu or panel when the pointer rests on the widget.
    pub open_on_hover: bool,
}

impl Default for BarWidget {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: WidgetKind::default(),
            icon: "sparkles".into(),
            label: String::new(),
            command: Vec::new(),
            menu: String::new(),
            panel: String::new(),
            open_on_hover: false,
        }
    }
}

/// One `[menus.<id>]` table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedMenu {
    pub items: Vec<BarMenuItem>,
}

impl NamedMenu {
    /// The rows to show. A row with a command and no `id` is a custom one.
    pub fn rows(&self) -> Vec<BarMenuItem> {
        self.items
            .iter()
            .filter(|item| item.enabled)
            .cloned()
            .map(|mut item| {
                if item.id == BarMenuItemId::Unknown && !item.command.is_empty() {
                    item.id = BarMenuItemId::Custom;
                }
                item
            })
            .filter(|item| item.id != BarMenuItemId::Unknown)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_without_an_id_are_custom_commands() {
        let menu: NamedMenu = toml::from_str(
            "[[items]]\nlabel = \"Files\"\ncommand = [\"nautilus\"]\n[[items]]\nlabel = \"Nothing\"\n",
        )
        .unwrap();
        let rows = menu.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, BarMenuItemId::Custom);
    }
}
