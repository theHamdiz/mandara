//! `[bar_buttons.<id>]`: buttons of your own for the bars and sidebars. A
//! button runs a program or opens a menu of its own, and shows where its id
//! stands in a zone, like a plugin's.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ShellConfig;
use crate::bar_menu::{BarMenuItem, BarMenuItemId, ranges::MAX_CUSTOM};
use crate::desktop_menu::CustomError;

/// Most buttons the bars offer.
pub const MAX_BUTTONS: usize = 24;
/// What the ids Studio gives start with.
const ID_PREFIX: &str = "button-";

/// Every button, by its id in the bars' zones.
pub type BarButtons = BTreeMap<String, BarButton>;

/// One `[bar_buttons.<id>]` table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarButton {
    /// Its name in Studio and, with `show_name`, on a horizontal bar.
    pub name: String,
    pub show_name: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Program and arguments, run without a shell.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// The rows of its menu. With any, a click opens the menu instead.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<BarMenuItem>,
}

impl BarButton {
    /// A button that runs `line`.
    pub fn program(name: &str, icon: &str, line: &str) -> Result<Self, CustomError> {
        let item = BarMenuItem::custom(name, icon, line)?;
        Ok(Self { name: item.label, icon: item.icon, command: item.command, ..Self::default() })
    }

    /// The rows its menu shows: programs of its own (a hand-written row may
    /// leave `id` out) and Mandara's shortcuts, those that can't run left out.
    pub fn rows(&self) -> impl Iterator<Item = BarMenuItem> + '_ {
        self.items
            .iter()
            .filter(|item| item.enabled)
            .map(|item| {
                let mut item = item.clone();
                if item.id == BarMenuItemId::Unknown && !item.command.is_empty() {
                    item.id = BarMenuItemId::Custom;
                }
                item
            })
            .filter(|item| item.id != BarMenuItemId::Unknown && item.check().is_ok())
            .take(MAX_CUSTOM)
    }

    /// Takes menu row `i` one place up or down.
    pub fn move_item(&mut self, i: usize, up: bool) {
        let to = if up { i.checked_sub(1) } else { i.checked_add(1) };
        if let Some(to) = to.filter(|to| i.max(*to) < self.items.len()) {
            self.items.swap(i, to);
        }
    }

    /// Adds a menu row (up to [`MAX_CUSTOM`]).
    pub fn add_item(&mut self, item: BarMenuItem) {
        if self.items.len() < MAX_CUSTOM {
            self.items.push(item);
        }
    }

    /// The command as one line, for Studio.
    pub fn command_line(&self) -> String {
        crate::desktop_menu::join_argv(&self.command)
    }
}

/// Adds `button` under a new id and returns it (`None` once there are
/// [`MAX_BUTTONS`]).
pub fn add(buttons: &mut BarButtons, button: BarButton) -> Option<String> {
    if buttons.len() >= MAX_BUTTONS {
        return None;
    }
    let id = (1..).map(|n| format!("{ID_PREFIX}{n}")).find(|id| !buttons.contains_key(id))?;
    buttons.insert(id.clone(), button);
    Some(id)
}

/// Removes button `id` and its places on every bar and sidebar. (One that
/// shares its id with a plugin has none: what is placed is the plugin.)
pub fn remove(config: &mut ShellConfig, id: &str) {
    if config.bar_buttons.remove(id).is_none() {
        return;
    }
    config.take_plugin_places(id);
    for bar in config.bars.bars.values_mut() {
        bar.item_capsule.retain(|placed| placed != id);
        bar.item_looks.remove(id);
        bar.yours.retain(|placed| placed != id);
    }
    for right in [false, true] {
        let side = config.side_bars.side_mut(right);
        for group in [&mut side.top, &mut side.middle, &mut side.bottom] {
            group.retain(|placed| placed != id);
        }
    }
    config.plugins.enabled.retain(|on| on != id);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> BarButton {
        BarButton::program("Files", "folder", "nautilus --new-window").unwrap()
    }

    #[test]
    fn a_button_keeps_its_program_as_separate_arguments() {
        let button = files();
        assert_eq!(button.command, ["nautilus", "--new-window"]);
        assert_eq!(button.command_line(), "nautilus --new-window");
        assert!(BarButton::program("", "folder", "nautilus").is_err());
        assert!(BarButton::program("Files", "folder", "").is_err());
    }

    #[test]
    fn a_hand_written_row_needs_no_id_and_one_that_cannot_run_is_left_out() {
        let button: BarButton = toml::from_str(
            "name = \"Work\"\n[[items]]\nlabel = \"Files\"\ncommand = [\"nautilus\"]\n[[items]]\nlabel = \"Nothing\"\n[[items]]\nid = \"launcher\"\n[[items]]\nid = \"studio\"\nenabled = false\n",
        )
        .unwrap();
        let ids: Vec<BarMenuItemId> = button.rows().map(|row| row.id).collect();
        assert_eq!(ids, [BarMenuItemId::Custom, BarMenuItemId::Launcher]);
    }

    #[test]
    fn menu_rows_move_within_the_list() {
        let mut button = files();
        for id in [BarMenuItemId::Launcher, BarMenuItemId::Studio] {
            button.add_item(BarMenuItem::builtin(id));
        }
        button.move_item(1, true);
        button.move_item(0, true);
        button.move_item(1, false);
        button.move_item(9, true);
        assert_eq!(button.items.iter().map(|row| row.id).collect::<Vec<_>>(), [BarMenuItemId::Studio, BarMenuItemId::Launcher]);
    }

    #[test]
    fn ids_are_new_and_a_removed_button_leaves_every_bar() {
        let mut config = ShellConfig::default();
        let first = add(&mut config.bar_buttons, files()).unwrap();
        let second = add(&mut config.bar_buttons, files()).unwrap();
        assert_eq!((first.as_str(), second.as_str()), ("button-1", "button-2"));
        let bar = config.bar_mut();
        bar.right.push(first.clone());
        bar.item_capsule.push(first.clone());
        bar.yours.push(first.clone());
        config.side_bars.left.top.push(first.clone());
        config.plugins.enabled.push(first.clone());
        remove(&mut config, &first);
        let text = toml::to_string(&config).unwrap();
        assert!(!text.contains(&first), "nothing names it any more");
        assert!(config.bar_buttons.contains_key(&second));
        // The id is free again only once nothing uses it.
        assert_eq!(add(&mut config.bar_buttons, files()).as_deref(), Some("button-1"));
    }

    #[test]
    fn there_is_a_limit_and_the_first_one_has_a_place_to_go() {
        let mut config = ShellConfig::default();
        assert!(toml::Table::try_from(&config).unwrap()["bar_buttons"].as_table().unwrap().is_empty());
        while add(&mut config.bar_buttons, files()).is_some() {}
        assert_eq!(config.bar_buttons.len(), MAX_BUTTONS);
    }
}
