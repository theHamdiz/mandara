//! `[main_menu]`: what the main menu's pages hold.

use serde::{Deserialize, Serialize};

use crate::bar_menu::{BarMenuItem, BarMenuItemId};

/// Programs of your own on the Apps & tools page.
pub const MAX_PROGRAMS: usize = 7;

/// The tiles Mandara puts there, in its own order.
pub const TILES: [BarMenuItemId; 8] = [
    BarMenuItemId::Launcher,
    BarMenuItemId::Wallpaper,
    BarMenuItemId::Sidebar,
    BarMenuItemId::Studio,
    BarMenuItemId::Screenshot,
    BarMenuItemId::Clipboard,
    BarMenuItemId::EditDesktop,
    BarMenuItemId::ReloadConfig,
];

/// A card of the Home page.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HomeCard {
    Profile,
    Media,
    Clock,
    Toggles,
    Volume,
    #[serde(other)]
    Unknown,
}

impl HomeCard {
    pub const ALL: [Self; 5] = [Self::Profile, Self::Media, Self::Clock, Self::Toggles, Self::Volume];
}

/// `[main_menu]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MainMenuConfig {
    /// Home cards that are left out.
    pub hidden: Vec<HomeCard>,
    /// The Apps & tools page in order; empty: as Mandara has it.
    pub tiles: Vec<BarMenuItem>,
}

impl MainMenuConfig {
    /// Whether the Home page has `card`. The clock also fills the page when
    /// neither the toggles nor anything playing (`media`) would.
    pub fn shows(&self, card: HomeCard, media: bool) -> bool {
        let on = |card| !self.hidden.contains(&card);
        on(card) || card == HomeCard::Clock && !on(HomeCard::Toggles) && !(media && on(HomeCard::Media))
    }

    pub fn show(&mut self, card: HomeCard, on: bool) {
        self.hidden.retain(|hidden| *hidden != card);
        if !on {
            self.hidden.push(card);
        }
    }

    /// Every tile in order, switched off ones too: the saved ones that can be
    /// used, then the built-in ones that were not saved.
    pub fn rows(&self) -> Vec<BarMenuItem> {
        let mut rows: Vec<BarMenuItem> = Vec::with_capacity(TILES.len() + MAX_PROGRAMS);
        let mut programs = 0;
        for item in &self.tiles {
            let usable = match item.id {
                BarMenuItemId::Custom => {
                    let fits = programs < MAX_PROGRAMS && item.check().is_ok();
                    programs += usize::from(fits);
                    fits
                }
                id => TILES.contains(&id) && !rows.iter().any(|row| row.id == id),
            };
            if usable {
                rows.push(item.clone());
            }
        }
        for id in TILES {
            if !rows.iter().any(|row| row.id == id) {
                rows.push(BarMenuItem::builtin(id));
            }
        }
        // A page with nothing on it would look broken; this one leads back
        // to where the tiles are switched on.
        if !rows.iter().any(|row| row.enabled) {
            rows.iter_mut().filter(|row| row.id == BarMenuItemId::Studio).for_each(|row| row.enabled = true);
        }
        rows
    }

    pub fn has_room(&self) -> bool {
        self.rows().iter().filter(|row| row.id == BarMenuItemId::Custom).count() < MAX_PROGRAMS
    }

    pub fn set_enabled(&mut self, at: usize, on: bool) {
        self.edit(|rows| {
            if let Some(row) = rows.get_mut(at) {
                row.enabled = on;
            }
        });
    }

    pub fn move_tile(&mut self, at: usize, up: bool) {
        self.edit(|rows| {
            let to = if up { at.checked_sub(1) } else { at.checked_add(1) };
            if let Some(to) = to.filter(|to| at < rows.len() && *to < rows.len()) {
                rows.swap(at, to);
            }
        });
    }

    pub fn add(&mut self, program: BarMenuItem) {
        if program.id == BarMenuItemId::Custom && self.has_room() {
            self.edit(|rows| rows.push(program));
        }
    }

    /// Removes a program of your own; the built-in tiles are switched off.
    pub fn remove(&mut self, at: usize) {
        self.edit(|rows| {
            if rows.get(at).is_some_and(|row| row.id == BarMenuItemId::Custom) {
                rows.remove(at);
            }
        });
    }

    /// Changes the rows. Mandara's own order is not written down, so tiles of
    /// a later version land where it puts them.
    fn edit(&mut self, change: impl FnOnce(&mut Vec<BarMenuItem>)) {
        let mut rows = self.rows();
        change(&mut rows);
        let plain = rows.iter().map(|row| row.id).eq(TILES) && rows.iter().all(|row| row.enabled);
        self.tiles = if plain { Vec::new() } else { rows };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(menu: &MainMenuConfig) -> Vec<BarMenuItemId> {
        menu.rows().iter().filter(|row| row.enabled).map(|row| row.id).collect()
    }

    fn program(name: &str) -> BarMenuItem {
        BarMenuItem::custom(name, "package", "true").unwrap()
    }

    #[test]
    fn tiles_move_go_and_come_back_and_leave_nothing_behind() {
        let mut menu = MainMenuConfig::default();
        assert_eq!(ids(&menu), TILES);
        menu.move_tile(0, false);
        assert_eq!(ids(&menu)[..2], [TILES[1], TILES[0]]);
        menu.move_tile(1, true);
        menu.set_enabled(3, false);
        assert!(!ids(&menu).contains(&TILES[3]));
        menu.remove(3);
        menu.set_enabled(3, true);
        menu.move_tile(0, true);
        menu.move_tile(7, false);
        menu.set_enabled(99, false);
        assert_eq!(menu, MainMenuConfig::default());
    }

    #[test]
    fn programs_join_up_to_a_limit_and_can_be_removed() {
        let mut menu = MainMenuConfig::default();
        for n in 0..MAX_PROGRAMS + 2 {
            menu.add(program(&format!("P{n}")));
        }
        assert_eq!(menu.rows().len(), TILES.len() + MAX_PROGRAMS);
        assert!(!menu.has_room());
        menu.remove(TILES.len());
        assert!(menu.has_room());
        assert_eq!(menu.rows()[TILES.len()].label, "P1");
        // One that can't run takes no place of theirs.
        menu.add(program("Last"));
        menu.tiles.insert(0, BarMenuItem { label: String::new(), ..program("Broken") });
        assert_eq!(menu.rows().iter().filter(|row| row.id == BarMenuItemId::Custom).count(), MAX_PROGRAMS);
    }

    #[test]
    fn what_a_hand_edited_file_holds_still_makes_a_page() {
        let menu: MainMenuConfig = toml::from_str(
            "hidden = [\"clock\", \"later\"]\n\
             [[tiles]]\nid = \"studio\"\n[[tiles]]\nid = \"studio\"\n[[tiles]]\nid = \"later\"\n[[tiles]]\nid = \"main-menu\"\n[[tiles]]\nid = \"custom\"\nlabel = \"\"\n",
        )
        .unwrap();
        assert_eq!(menu.rows().len(), TILES.len());
        assert_eq!(ids(&menu)[0], BarMenuItemId::Studio);
        let mut off = MainMenuConfig::default();
        (0..TILES.len()).for_each(|at| off.set_enabled(at, false));
        assert_eq!(ids(&off), [BarMenuItemId::Studio], "never an empty page");
    }

    #[test]
    fn home_is_never_blank_in_the_middle() {
        let mut menu = MainMenuConfig::default();
        HomeCard::ALL.into_iter().for_each(|card| menu.show(card, false));
        assert!(menu.shows(HomeCard::Clock, true) && !menu.shows(HomeCard::Profile, true));
        menu.show(HomeCard::Media, true);
        assert!(!menu.shows(HomeCard::Clock, true), "a song fills it");
        assert!(menu.shows(HomeCard::Clock, false), "until it ends");
        menu.show(HomeCard::Toggles, true);
        assert!(!menu.shows(HomeCard::Clock, false));
        HomeCard::ALL.into_iter().for_each(|card| menu.show(card, true));
        assert_eq!(menu, MainMenuConfig::default());
    }
}
