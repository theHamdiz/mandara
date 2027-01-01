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
    /// A colour of your own for the capsule: a role name or `#rrggbb`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// Capsule opacity, 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capsule_opacity: Option<f32>,
    /// Outline on or off (absent: as the bar).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<bool>,
    /// Outline colour: a role name or `#rrggbb`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub outline_color: String,
    /// Outline width in px.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline_width: Option<f32>,
    /// Capsule corner radius in px.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Text colour: a role name or `#rrggbb`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text_color: String,
    /// Text size, times the bar's.
    pub text_scale: f32,
    /// Font weight, 400 to 700.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    /// The whole widget's opacity.
    pub opacity: f32,
    /// Moves the content down (negative: up), in px.
    pub nudge: f32,
}

impl Default for BarOverride {
    fn default() -> Self {
        Self {
            icon_scale: 1.0,
            bare: false,
            fill: None,
            font: String::new(),
            color: String::new(),
            capsule_opacity: None,
            outline: None,
            outline_color: String::new(),
            outline_width: None,
            radius: None,
            text_color: String::new(),
            text_scale: 1.0,
            weight: None,
            opacity: 1.0,
            nudge: 0.0,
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

    #[test]
    fn icon_scale_is_clamped_and_non_finite_falls_back() {
        let mut o = BarOverride::default();
        o.icon_scale = 9.0;
        assert_eq!(o.icon_scale(), MAX_ICON_SCALE);
        o.icon_scale = 0.1;
        assert_eq!(o.icon_scale(), MIN_ICON_SCALE);
        o.icon_scale = f32::NAN;
        assert_eq!(o.icon_scale(), 1.0);
    }

    #[test]
    fn a_table_parses_and_defaults_the_rest() {
        let all: BarOverrides = toml::from_str("[clock]\nbare = true\nicon_scale = 1.5\n").unwrap();
        let clock = &all["clock"];
        assert!(clock.bare);
        assert_eq!(clock.icon_scale(), 1.5);
        assert_eq!(clock.opacity, 1.0);
        assert_eq!(icon_scale(&all, "clock", 2.0), 3.0);
        assert_eq!(icon_scale(&all, "other", 2.0), 2.0);
    }
}
