//! `[main_menu]`: the grid of tiles on the main menu's Apps & tools page.
//! An empty list is the built-in grid.

use serde::{Deserialize, Serialize};

pub const MIN_COLUMNS: usize = 3;
pub const MAX_COLUMNS: usize = 5;
/// Five rows of three: the most the menu's height holds.
pub const MAX_TILES: usize = 15;
/// The id of a tile that runs the user's own command.
pub const CUSTOM: &str = "custom";
/// The built-in tile that must stay reachable while it is on offer.
pub const DESKTOP_MENU: &str = "desktop-menu";
/// The Home page's cards, by the ids `home_hidden` takes.
pub const HOME_CARDS: [&str; 5] = ["profile", "media", "clock", "toggles", "volume"];

/// `[main_menu]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MainMenu {
    pub columns: usize,
    /// The side rail's panel shortcuts in order (absent: the built-in ones).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail: Option<Vec<String>>,
    /// Home page cards switched off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub home_hidden: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tiles: Vec<GridTile>,
}

/// One tile: a built-in action, a plugin's panel, or a custom command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridTile {
    pub id: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Program and arguments, run without a shell.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
}

impl Default for MainMenu {
    fn default() -> Self {
        Self {
            columns: MIN_COLUMNS,
            tiles: Vec::new(),
            rail: None,
            home_hidden: Vec::new(),
        }
    }
}

impl Default for GridTile {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            label: String::new(),
            icon: String::new(),
            command: Vec::new(),
        }
    }
}

impl GridTile {
    pub fn named(id: &str) -> Self {
        Self {
            id: id.to_string(),
            ..Self::default()
        }
    }
}

impl MainMenu {
    pub fn columns(&self) -> usize {
        self.columns.clamp(MIN_COLUMNS, MAX_COLUMNS)
    }

    pub fn shows_home(&self, card: &str) -> bool {
        !self.home_hidden.iter().any(|c| c.as_str() == card)
    }

    /// The rail's shortcuts in order, given the built-in ids.
    pub fn rail_ids(&self, builtin: &[&str]) -> Vec<String> {
        match &self.rail {
            Some(ids) => ids.clone(),
            None => builtin.iter().map(|id| id.to_string()).collect(),
        }
    }

    /// The tiles in order, given the ids of the built-ins on offer.
    pub fn resolved(&self, builtin: &[String]) -> Vec<GridTile> {
        if self.tiles.is_empty() {
            return builtin.iter().map(|id| GridTile::named(id)).collect();
        }
        let mut tiles = self.tiles.clone();
        let missing = !tiles.iter().any(|t| t.id == DESKTOP_MENU);
        if missing && builtin.iter().any(|id| id == DESKTOP_MENU) {
            tiles.push(GridTile::named(DESKTOP_MENU));
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_is_the_built_in_grid() {
        let builtin = vec!["launcher".to_string()];
        let tiles = MainMenu::default().resolved(&builtin);
        assert_eq!(tiles, [GridTile::named("launcher")]);
    }
}
