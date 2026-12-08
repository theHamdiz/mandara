//! Multiple bars (`[bars]`).
//!
//! A bar is a full [`BarConfig`]; `[bars]` holds any number of them keyed by
//! a stable id, with an explicit `order` (the first is the **primary** bar
//! that global features — the launcher, joined notifications, the session
//! menu — use). The old single `[bar]` table is read once and moved into
//! `bars.main` by [`ShellConfig::migrate_legacy`].
//!
//! Ids are generated (`main`, `bar-2`, …) and never change: commands and the
//! `/bars/<id>/...` config paths stay valid across renames and reorders.
//! Names are editable labels.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::outputs::{ScreenChoice, ScreenSet, SurfaceKind, assignment, screen_set_matches};
use crate::schema::{BarConfig, ShellConfig};

/// Most bars a config can hold. Enforced when bars are added; never by
/// deleting a hand-edited file's bars.
pub const MAX_BARS: usize = 8;

/// Id of the bar an older config's `[bar]` table becomes.
pub const PRIMARY_ID: &str = "main";

/// `[bars]`: the ordered bars, keyed by id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarsConfig {
    /// Bar ids in display order; the first is the primary bar.
    pub order: Vec<String>,
    /// Bars by id. Unknown keys in `[bars]` are bars (the id is the key).
    #[serde(flatten)]
    pub bars: BTreeMap<String, BarConfig>,
}

impl Default for BarsConfig {
    fn default() -> Self {
        let mut bars = BTreeMap::new();
        bars.insert(
            PRIMARY_ID.to_string(),
            BarConfig {
                name: default_name(PRIMARY_ID),
                ..BarConfig::default()
            },
        );
        Self {
            order: vec![PRIMARY_ID.to_string()],
            bars,
        }
    }
}

impl BarsConfig {
    /// The primary bar's id (the first id that names a bar). A hand-written
    /// (or changes-only imported) table without `order` falls back to its
    /// first bar, so a config never silently loses its bar.
    pub fn primary_id(&self) -> Option<&str> {
        self.order
            .iter()
            .map(String::as_str)
            .find(|id| self.bars.contains_key(*id))
            .or_else(|| self.bars.keys().next().map(String::as_str))
    }

    pub fn primary(&self) -> Option<&BarConfig> {
        self.primary_id().and_then(|id| self.bars.get(id))
    }

    pub fn primary_mut(&mut self) -> Option<&mut BarConfig> {
        let id = self.primary_id()?.to_string();
        self.bars.get_mut(&id)
    }

    /// Every bar in display order, with its id. Bars missing from `order`
    /// follow in id order (a partial, changes-only imported table).
    pub fn in_order(&self) -> impl Iterator<Item = (&str, &BarConfig)> + '_ {
        let ordered = self.order.iter().filter_map(|id| {
            self.bars
                .get_key_value(id)
                .map(|(key, bar)| (key.as_str(), bar))
        });
        let rest = self
            .bars
            .iter()
            .filter(|(id, _)| !self.order.contains(id))
            .map(|(id, bar)| (id.as_str(), bar));
        ordered.chain(rest)
    }

    /// Resolves `key` as an id first, then as a name (case-insensitive).
    pub fn resolve(&self, key: &str) -> Option<&str> {
        let key = key.trim();
        if self.bars.contains_key(key) {
            return self.bars.get_key_value(key).map(|(id, _)| id.as_str());
        }
        self.bars
            .iter()
            .find(|(_, bar)| bar.name.eq_ignore_ascii_case(key))
            .map(|(id, _)| id.as_str())
    }

    pub fn get(&self, key: &str) -> Option<&BarConfig> {
        self.resolve(key).and_then(|id| self.bars.get(id))
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut BarConfig> {
        let id = self.resolve(key)?.to_string();
        self.bars.get_mut(&id)
    }

    /// The id for a new bar: `main` while free, then `bar-2`, `bar-3`, ….
    pub fn next_id(&self) -> String {
        if !self.bars.contains_key(PRIMARY_ID) {
            return PRIMARY_ID.to_string();
        }
        for n in 2..=usize::MAX {
            let id = format!("bar-{n}");
            if !self.bars.contains_key(&id) {
                return id;
            }
        }
        unreachable!("an id is always free")
    }

    /// Adds `bar` after `after` (or at the end), returning its id. `None`
    /// when [`MAX_BARS`] bars already exist.
    pub fn add(&mut self, mut bar: BarConfig, after: Option<&str>) -> Option<String> {
        if self.bars.len() >= MAX_BARS {
            return None;
        }
        let id = self.next_id();
        if bar.name.trim().is_empty() {
            bar.name = default_name(&id);
        }
        bar.monitors.clear();
        self.order.push(id.clone());
        if let Some(after) = after.and_then(|key| self.resolve(key)).map(str::to_string)
            && let Some(at) = self.order.iter().position(|id| *id == after)
        {
            let id_pos = self.order.len() - 1;
            self.order.remove(id_pos);
            self.order.insert(at + 1, id.clone());
        }
        self.bars.insert(id.clone(), bar);
        Some(id)
    }

    /// Deep-copies the bar `key`, after it. `None` when it doesn't exist or
    /// [`MAX_BARS`] is reached.
    pub fn duplicate(&mut self, key: &str) -> Option<String> {
        let source = self.get(key)?;
        let mut copy = source.clone();
        copy.name = copy_name(&source.name);
        let at = self.resolve(key)?.to_string();
        let id = if self.bars.len() >= MAX_BARS {
            return None;
        } else {
            self.next_id()
        };
        self.order.push(id.clone());
        let from = self.order.iter().position(|id| *id == at)?;
        let to = self.order.len() - 1;
        self.order.remove(to);
        self.order.insert(from + 1, id.clone());
        self.bars.insert(id.clone(), copy);
        Some(id)
    }

    /// Removes a bar. The last bar can't be removed; removing the primary
    /// promotes the next bar.
    pub fn remove(&mut self, key: &str) -> bool {
        if self.bars.len() <= 1 {
            return false;
        }
        let Some(id) = self.resolve(key).map(str::to_string) else {
            return false;
        };
        self.bars.remove(&id);
        self.order.retain(|entry| *entry != id);
        self.sanitize();
        true
    }

    /// Moves a bar to `to` (clamped) in the order.
    pub fn reorder(&mut self, key: &str, to: usize) -> bool {
        let Some(id) = self.resolve(key).map(str::to_string) else {
            return false;
        };
        let Some(from) = self.order.iter().position(|entry| *entry == id) else {
            return false;
        };
        let to = to.min(self.order.len().saturating_sub(1));
        if from == to {
            return false;
        }
        self.order.remove(from);
        self.order.insert(to, id);
        true
    }

    /// Makes a bar the primary by moving it to the front.
    pub fn make_primary(&mut self, key: &str) -> bool {
        self.reorder(key, 0)
    }

    /// Makes the config consistent: safe unique ids, a complete order with
    /// no duplicates, at least one bar, names and legacy `monitors`.
    /// Returns whether anything changed.
    pub fn sanitize(&mut self) -> bool {
        let mut changed = false;
        // Safe ids only: they appear in `/bars/<id>/...` pointers and in
        // commands. Hand-edited keys are slugged; generated ids are already
        // safe. The remap keeps the order.
        if self.bars.keys().any(|id| !valid_id(id)) {
            let old = std::mem::take(&mut self.bars);
            let old_order = std::mem::take(&mut self.order);
            let mut remap = BTreeMap::new();
            for id in old.keys() {
                if valid_id(id) {
                    remap.insert(id.clone(), id.clone());
                    continue;
                }
                let mut safe = slug_id(id);
                while old.contains_key(&safe) || remap.values().any(|mapped| mapped == &safe) {
                    safe = format!("{safe}-2");
                }
                remap.insert(id.clone(), safe);
            }
            for (id, bar) in old {
                if let Some(new_id) = remap.get(&id) {
                    self.bars.insert(new_id.clone(), bar);
                }
            }
            self.order = old_order
                .iter()
                .filter_map(|id| remap.get(id).cloned())
                .collect();
            changed = true;
        }
        let mut order = Vec::with_capacity(self.order.len() + self.bars.len());
        for id in &self.order {
            if self.bars.contains_key(id) && !order.contains(id) {
                order.push(id.clone());
            }
        }
        for id in self.bars.keys() {
            if !order.contains(id) {
                order.push(id.clone());
                changed = true;
            }
        }
        if order != self.order {
            self.order = order;
            changed = true;
        }
        if self.bars.is_empty() {
            self.bars.insert(
                PRIMARY_ID.to_string(),
                BarConfig {
                    name: default_name(PRIMARY_ID),
                    ..BarConfig::default()
                },
            );
            self.order.push(PRIMARY_ID.to_string());
            changed = true;
        }
        for (id, bar) in &mut self.bars {
            // An older per-bar `monitors` list becomes its display set.
            if !bar.monitors.is_empty() {
                if bar.displays == ScreenSet::default() {
                    bar.displays = ScreenSet {
                        show_on: ScreenChoice::Selected,
                        outputs: bar
                            .monitors
                            .split(',')
                            .map(str::trim)
                            .filter(|m| !m.is_empty())
                            .map(str::to_string)
                            .collect(),
                    };
                }
                bar.monitors.clear();
                changed = true;
            }
            if bar.name.trim().is_empty() {
                bar.name = default_name(id);
                changed = true;
            }
        }
        changed
    }
}

/// Whether `id` is safe in a JSON pointer and a command (ASCII letters,
/// digits, `-`, `_`).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn slug_id(id: &str) -> String {
    let mut out: String = id
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while out.starts_with('-') || out.starts_with('_') {
        out.remove(0);
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "bar".to_string()
    } else {
        out
    }
}

fn default_name(id: &str) -> String {
    if id == PRIMARY_ID {
        "Main bar".to_string()
    } else if let Some(n) = id.strip_prefix("bar-") {
        format!("Bar {n}")
    } else {
        "Bar".to_string()
    }
}

/// "Status" → "Status copy", "Status copy" → "Status copy 2".
fn copy_name(name: &str) -> String {
    let name = name.trim();
    let base = name.strip_suffix(" copy").unwrap_or(name);
    let mut n = 2;
    loop {
        let candidate = if n == 2 {
            format!("{base} copy")
        } else {
            format!("{base} copy {n}")
        };
        if candidate != name {
            return candidate;
        }
        n += 1;
    }
}

impl ShellConfig {
    /// The primary bar (the first in `[bars].order`). Every parsed config has
    /// one; a pre-load fallback keeps the shell usable if it doesn't.
    pub fn primary_bar(&self) -> &BarConfig {
        static FALLBACK: std::sync::OnceLock<BarConfig> = std::sync::OnceLock::new();
        self.bars.primary().unwrap_or_else(|| {
            FALLBACK.get_or_init(|| BarConfig {
                name: default_name(PRIMARY_ID),
                ..BarConfig::default()
            })
        })
    }

    /// The primary bar, as a short accessor for the many places that mean
    /// "the bar" (global features and the `/bar/...` config alias).
    pub fn bar(&self) -> &BarConfig {
        self.primary_bar()
    }

    /// The primary bar, mutably; inserts one if the config is malformed.
    pub fn bar_mut(&mut self) -> &mut BarConfig {
        if self.bars.primary().is_none() {
            self.bars.sanitize();
            if self.bars.primary().is_none() {
                self.bars.bars.insert(
                    PRIMARY_ID.to_string(),
                    BarConfig {
                        name: default_name(PRIMARY_ID),
                        ..BarConfig::default()
                    },
                );
                self.bars.order.push(PRIMARY_ID.to_string());
            }
        }
        self.bars.primary_mut().expect("a primary bar exists")
    }

    /// Whether `bar` shows on `output`: its own display set, or the legacy
    /// global `[displays.surfaces.bar]` for the primary while its set is
    /// still the default.
    pub fn bar_on_output_of(&self, id: &str, bar: &BarConfig, output: &str) -> bool {
        if !bar.enabled {
            return false;
        }
        if bar.displays != ScreenSet::default() {
            return screen_set_matches(&self.displays, &bar.displays, output);
        }
        // An explicit legacy `[displays.surfaces.bar]` wins over the older
        // `bar.monitors` list (both are read until migration clears them).
        if self.bars.primary_id() == Some(id) && self.displays.surfaces.bar != ScreenSet::default()
        {
            return assignment(&self.displays, SurfaceKind::Bar, output);
        }
        if !bar.monitors.trim().is_empty() {
            return bar
                .monitors
                .split(',')
                .map(str::trim)
                .any(|m| m.eq_ignore_ascii_case(output.trim()));
        }
        true
    }

    /// Whether the primary bar shows on `output` (the `/bar` meaning).
    pub fn bar_on_output(&self, output: &str) -> bool {
        let Some(id) = self.bars.primary_id() else {
            return false;
        };
        let Some(bar) = self.bars.primary() else {
            return false;
        };
        self.bar_on_output_of(id, bar, output)
    }

    /// Every enabled bar visible on `output`, in display order.
    pub fn bars_on_output<'a>(
        &'a self,
        output: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a BarConfig)> + 'a {
        self.bars
            .in_order()
            .filter(move |(id, bar)| self.bar_on_output_of(id, bar, output))
    }

    /// The bar global features (launcher, joined notifications, session
    /// menu) use on `output`: the primary if it is visible, else the first
    /// visible bar, else none (the feature opens from the screen edge).
    pub fn bar_for_features<'a>(&'a self, output: &'a str) -> Option<(&'a str, &'a BarConfig)> {
        let primary = self.bars.primary_id()?;
        if let Some(bar) = self.bars.primary()
            && self.bar_on_output_of(primary, bar, output)
        {
            return Some((primary, bar));
        }
        self.bars_on_output(output).next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_config_has_one_primary_bar() {
        let cfg = ShellConfig::default();
        assert_eq!(cfg.bars.order, [PRIMARY_ID]);
        assert_eq!(cfg.bars.primary().unwrap().name, "Main bar");
        assert_eq!(cfg.bar().height, crate::schema::defaults::BAR_HEIGHT_PX);
    }

    #[test]
    fn adding_duplicating_and_removing_keep_one_primary() {
        let mut cfg = ShellConfig::default();
        let status = cfg.bars.add(BarConfig::default(), None).unwrap();
        assert_eq!(status, "bar-2");
        assert_eq!(cfg.bars.order, [PRIMARY_ID, "bar-2"]);
        assert!(cfg.bars.primary_id() == Some(PRIMARY_ID));
        let copy = cfg.bars.duplicate(PRIMARY_ID).unwrap();
        assert_eq!(cfg.bars.order, [PRIMARY_ID, copy.as_str(), "bar-2"]);
        assert!(cfg.bars.remove(PRIMARY_ID));
        assert_eq!(
            cfg.bars.primary_id(),
            Some(copy.as_str()),
            "the next bar is promoted"
        );
        assert!(
            cfg.bars.remove(&copy),
            "a primary can go while another bar remains"
        );
        assert_eq!(cfg.bars.primary_id(), Some("bar-2"));
        assert!(!cfg.bars.remove("bar-2"), "the last bar stays");
    }

    #[test]
    fn ids_are_stable_and_pointers_safe() {
        let mut cfg = ShellConfig::default();
        cfg.bars.order = vec!["main".into(), "Night bar".into()];
        cfg.bars
            .bars
            .insert("Night bar".into(), BarConfig::default());
        assert!(cfg.bars.sanitize());
        assert!(cfg.bars.bars.contains_key("night-bar"));
        assert_eq!(cfg.bars.resolve("night-bar"), Some("night-bar"));
        cfg.bars.get_mut("night-bar").unwrap().name = "Status".into();
        assert_eq!(
            cfg.bars.resolve("STATUS"),
            Some("night-bar"),
            "names resolve case-insensitively"
        );
    }

    #[test]
    fn the_cap_is_enforced_when_adding() {
        let mut cfg = ShellConfig::default();
        while cfg.bars.bars.len() < MAX_BARS {
            assert!(cfg.bars.add(BarConfig::default(), None).is_some());
        }
        assert!(cfg.bars.add(BarConfig::default(), None).is_none());
        assert!(cfg.bars.duplicate(PRIMARY_ID).is_none());
    }

    #[test]
    fn the_bars_table_round_trips_as_keyed_tables() {
        let mut cfg = ShellConfig::default();
        let id = cfg.bars.add(BarConfig::default(), None).unwrap();
        cfg.bars.get_mut(&id).unwrap().position = crate::schema::BarPosition::Bottom;
        cfg.bars.get_mut(&id).unwrap().name = "Status".into();
        let text = toml::to_string(&cfg).unwrap();
        assert!(text.contains("[bars.main]"), "{text}");
        assert!(text.contains("[bars.bar-2]"), "{text}");
        assert!(text.contains("order = [\"main\", \"bar-2\"]"), "{text}");
        assert!(!text.contains("\n[bar]\n"), "{text}");
        let back: ShellConfig = toml::from_str(&text).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn legacy_bar_moves_into_the_primary() {
        let mut cfg: ShellConfig = toml::from_str("[bar]\nheight = 37.0\n[displays.surfaces.bar]\nshow_on = \"selected\"\noutputs = [\"DP-1\"]\n").unwrap();
        assert!(cfg.migrate_legacy());
        assert_eq!(cfg.bar().height, 37.0);
        assert_eq!(cfg.bars.primary_id(), Some(PRIMARY_ID));
        assert_eq!(cfg.bar().displays.outputs, ["DP-1"]);
        assert!(cfg.legacy_bar.is_none());
        assert!(!cfg.migrate_legacy(), "migration is idempotent");
    }

    #[test]
    fn bar_output_checks_use_the_bars_own_displays() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().displays = ScreenSet {
            show_on: ScreenChoice::Selected,
            outputs: vec!["DP-1".into()],
        };
        assert!(cfg.bar_on_output("DP-1"));
        assert!(!cfg.bar_on_output("HDMI-A-1"));
        assert_eq!(cfg.bars_on_output("HDMI-A-1").count(), 0);
        let id = cfg.bars.add(BarConfig::default(), None).unwrap();
        assert!(
            cfg.bar_on_output_of(&id, cfg.bars.get(&id).unwrap(), "HDMI-A-1"),
            "new bars default to every output"
        );
        assert_eq!(
            cfg.bar_for_features("HDMI-A-1").unwrap().0,
            id,
            "the primary is not visible, so the extra bar is used"
        );
    }
}
