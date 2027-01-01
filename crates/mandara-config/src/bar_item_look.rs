//! How one bar item differs from the others on its bar
//! (`[bars.<bar>.item_looks.<id>]`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::BarConfig;
use crate::surfaces::{BarCapsuleFill, ranges};

/// By item id. An item without an entry looks as its bar has it.
pub type ItemLooks = BTreeMap<String, ItemLook>;

/// What is under one item.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ItemCapsule {
    /// Whatever the bar puts under its items.
    #[default]
    Bar,
    /// Nothing, also where every item has a capsule.
    None,
    /// A capsule in this colour, also where the others have none.
    Soft,
    Container,
    Accent,
}

impl ItemCapsule {
    pub const ALL: [Self; 5] = [Self::Bar, Self::None, Self::Soft, Self::Container, Self::Accent];

    /// The colour of a capsule of its own.
    pub fn fill(self) -> Option<BarCapsuleFill> {
        match self {
            Self::Bar | Self::None => None,
            Self::Soft => Some(BarCapsuleFill::Soft),
            Self::Container => Some(BarCapsuleFill::Container),
            Self::Accent => Some(BarCapsuleFill::Accent),
        }
    }
}

impl From<BarCapsuleFill> for ItemCapsule {
    fn from(fill: BarCapsuleFill) -> Self {
        match fill {
            BarCapsuleFill::Soft => Self::Soft,
            BarCapsuleFill::Container => Self::Container,
            BarCapsuleFill::Accent => Self::Accent,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemLook {
    pub capsule: ItemCapsule,
    /// Times the bar's own icon size.
    pub icon_scale: f32,
}

impl Default for ItemLook {
    fn default() -> Self {
        Self { capsule: ItemCapsule::Bar, icon_scale: 1.0 }
    }
}

impl BarConfig {
    /// How item `id` is drawn here.
    pub fn item_look(&self, id: &str) -> ItemLook {
        let mut look = self.item_looks.get(id).copied().unwrap_or_default();
        look.icon_scale = ranges::BAR_ICON_SCALE.clamp(look.icon_scale, 1.0);
        look
    }

    /// The size of item `id`'s icon, times its designed size.
    pub fn item_icon_scale(&self, id: &str) -> f32 {
        ranges::BAR_ICON_SCALE.clamp(self.icon_scale() * self.item_look(id).icon_scale, 1.0)
    }

    /// Whether `id` wears a capsule of its own: every item, or just this id.
    pub fn item_has_capsule(&self, id: &str) -> bool {
        match self.item_looks.get(id).map_or(ItemCapsule::Bar, |look| look.capsule) {
            ItemCapsule::Bar => self.item_capsules || self.item_capsule.iter().any(|c| c == id),
            ItemCapsule::None => false,
            _ => true,
        }
    }

    /// Whether single items are given a capsule.
    pub fn single_capsules(&self) -> bool {
        !self.item_capsule.is_empty() || self.item_looks.values().any(|look| look.capsule.fill().is_some())
    }

    /// Takes those capsules off again.
    pub fn clear_single_capsules(&mut self) {
        self.item_capsule.clear();
        self.item_looks.values_mut().filter(|look| look.capsule.fill().is_some()).for_each(|look| look.capsule = ItemCapsule::Bar);
        self.item_looks.retain(|_, look| *look != ItemLook::default());
    }

    /// What a person sees chosen for item `id`: one that was only switched on
    /// (`item_capsule`) has the bar's own colour.
    pub fn item_capsule_choice(&self, id: &str) -> ItemCapsule {
        match self.item_look(id).capsule {
            ItemCapsule::Bar if self.item_capsule.iter().any(|c| c == id) => self.capsule_fill.into(),
            capsule => capsule,
        }
    }

    /// Gives item `id` the capsule `capsule`.
    pub fn set_item_capsule(&mut self, id: &str, capsule: ItemCapsule) {
        self.item_capsule.retain(|c| c != id);
        self.keep_item_look(id, ItemLook { capsule, ..self.item_look(id) });
    }

    /// Draws item `id`'s icon at `icon_scale` times the bar's size; its
    /// capsule stays as it is.
    pub fn set_item_icon_scale(&mut self, id: &str, icon_scale: f32) {
        self.keep_item_look(id, ItemLook { icon_scale, ..self.item_look(id) });
    }

    /// Draws item `id` as the bar has it.
    pub fn reset_item_look(&mut self, id: &str) {
        self.item_capsule.retain(|c| c != id);
        self.item_looks.remove(id);
    }

    /// What is as the bar has it is not written down.
    fn keep_item_look(&mut self, id: &str, look: ItemLook) {
        if look == ItemLook::default() {
            self.item_looks.remove(id);
        } else {
            self.item_looks.insert(id.to_owned(), look);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_item_differs_and_leaves_nothing_behind() {
        let mut bar = BarConfig::default();
        bar.set_item_capsule("clock", ItemCapsule::Accent);
        assert!(bar.item_has_capsule("clock") && !bar.item_has_capsule("media") && bar.single_capsules());
        bar.item_capsules = true;
        bar.set_item_capsule("clock", ItemCapsule::None);
        assert!(!bar.item_has_capsule("clock") && bar.item_has_capsule("media") && !bar.single_capsules());
        bar.set_item_icon_scale("clock", 1.2);
        assert_eq!(bar.item_look("clock"), ItemLook { capsule: ItemCapsule::None, icon_scale: 1.2 });
        bar.reset_item_look("clock");
        assert_eq!(bar, BarConfig { item_capsules: true, ..BarConfig::default() });
    }

    #[test]
    fn a_capsule_switched_on_before_keeps_its_colour() {
        let mut bar = BarConfig { item_capsule: vec!["clock".into()], capsule_fill: BarCapsuleFill::Container, ..BarConfig::default() };
        assert_eq!(bar.item_capsule_choice("clock"), ItemCapsule::Container);
        bar.set_item_icon_scale("clock", 1.1);
        assert_eq!((bar.item_capsule.len(), bar.item_look("clock").capsule), (1, ItemCapsule::Bar), "a size says nothing about the capsule");
        bar.set_item_capsule("clock", ItemCapsule::Soft);
        assert_eq!((bar.item_capsule.len(), bar.item_look("clock").capsule), (0, ItemCapsule::Soft));
        assert_eq!(bar.item_look("clock").icon_scale, 1.1);
        bar.clear_single_capsules();
        assert!(!bar.item_has_capsule("clock"));
        assert_eq!(bar.item_look("clock").icon_scale, 1.1, "its size stays");
    }

    #[test]
    fn an_icon_stays_in_the_range_bars_allow() {
        let mut bar = BarConfig { icon_scale: 1.5, ..BarConfig::default() };
        bar.item_looks.insert("clock".into(), ItemLook { icon_scale: 9.0, ..ItemLook::default() });
        bar.item_looks.insert("media".into(), ItemLook { icon_scale: f32::NAN, ..ItemLook::default() });
        assert_eq!(bar.item_icon_scale("clock"), ranges::BAR_ICON_SCALE.max);
        assert_eq!((bar.item_icon_scale("media"), bar.item_icon_scale("tray")), (1.5, 1.5));
    }
}
