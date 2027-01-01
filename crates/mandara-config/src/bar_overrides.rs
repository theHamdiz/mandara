//! Per-widget overrides (`[bar_overrides.<id>]`): how one bar item differs
//! from the rest. `<id>` is a plugin or custom widget id; every default
//! leaves the item as the bar draws it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::surfaces::BarCapsuleFill;

pub type BarOverrides = BTreeMap<String, BarOverride>;

/// Bounds of an item's own icon size, times the bar's.
pub const MIN_ICON_SCALE: f32 = 0.5;
pub const MAX_ICON_SCALE: f32 = 2.0;
/// One press of Studio's size buttons.
pub const ICON_SCALE_STEP: f32 = 0.1;

/// One `[bar_overrides.<id>]` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarOverride {
    /// Icon size, times the bar's own.
    pub icon_scale: f32,
    /// Draw no capsule behind this item.
    pub bare: bool,
    /// This item's capsule colour (absent: the bar's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<BarCapsuleFill>,
    /// Font family (empty: the bar's).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font: String,
    /// Custom widgets: draw the icon.
    pub show_icon: bool,
    /// Custom widgets: draw the label.
    pub show_label: bool,
}

impl Default for BarOverride {
    fn default() -> Self {
        Self {
            icon_scale: 1.0,
            bare: false,
            fill: None,
            font: String::new(),
            show_icon: true,
            show_label: true,
        }
    }
}

impl BarOverride {
    /// The icon factor, in range.
    pub fn icon_scale(&self) -> f32 {
        if self.icon_scale.is_finite() {
            self.icon_scale.clamp(MIN_ICON_SCALE, MAX_ICON_SCALE)
        } else {
            1.0
        }
    }
}

/// Changes `id`'s override, dropping the table once nothing differs.
pub fn edit(all: &mut BarOverrides, id: &str, change: impl FnOnce(&mut BarOverride)) {
    let mut entry = all.remove(id).unwrap_or_default();
    change(&mut entry);
    if entry != BarOverride::default() {
        all.insert(id.to_string(), entry);
    }
}

/// The icon scale of item `id` on a bar whose own is `bar`.
pub fn icon_scale(all: &BarOverrides, id: &str, bar: f32) -> f32 {
    bar * all.get(id).map_or(1.0, BarOverride::icon_scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_override_back_at_its_defaults_leaves_no_table() {
        let mut all = BarOverrides::new();
        edit(&mut all, "clock", |o| o.bare = true);
        assert!(all.contains_key("clock"));
        edit(&mut all, "clock", |o| o.bare = false);
        assert!(all.is_empty());
    }
}
