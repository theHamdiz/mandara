//! Preference edits shared by Studio, IPC and concurrent file reloads.

use crate::ShellConfig;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Fields are patched individually. Named list entries are addressed by their
/// stable identity, so an old slider edit cannot recreate a removed widget.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConfigPatch {
    edits: Vec<Edit>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Part {
    Key(String),
    Item { field: String, id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Order {
    field: String,
    ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Edit {
    path: Vec<Part>,
    value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    order: Option<Order>,
}

/// What [`ConfigPatch::apply_contained`] made of a patch.
#[derive(Clone, Debug)]
pub struct Applied {
    pub config: ShellConfig,
    /// The settings it left out, as dotted paths (`bars.main.layout`; list
    /// entries by identity, `desktop.widgets.items[clock-1]`).
    pub rejected: Vec<String>,
}

impl Edit {
    fn apply(&self, root: &mut Value) -> Result<()> {
        if let Some(order) = &self.order {
            if let Some(array) = at(root, &self.path)?.and_then(Value::as_array_mut) {
                array.sort_by_key(|item| {
                    item.get(&order.field)
                        .and_then(Value::as_str)
                        .and_then(|id| order.ids.iter().position(|expected| expected == id))
                        .unwrap_or(order.ids.len())
                });
            }
            return Ok(());
        }
        let Some((part, parents)) = self.path.split_last() else {
            anyhow::bail!("a preference edit must name a field");
        };
        let Some(parent) = at(root, parents)? else {
            return Ok(());
        };
        match part {
            Part::Key(key) => {
                let object = parent
                    .as_object_mut()
                    .ok_or_else(|| anyhow::anyhow!("preference parent is not an object"))?;
                if let Some(value) = &self.value {
                    object.insert(key.clone(), value.clone());
                } else {
                    object.remove(key);
                }
            }
            Part::Item { field, id } => {
                let array = parent
                    .as_array_mut()
                    .ok_or_else(|| anyhow::anyhow!("preference parent is not a list"))?;
                let index = array
                    .iter()
                    .position(|item| item.get(field).and_then(Value::as_str) == Some(id));
                match (&self.value, index) {
                    (Some(value), Some(index)) => {
                        ensure!(
                            value.get(field).and_then(Value::as_str) == Some(id),
                            "preference item identity changed"
                        );
                        array[index] = value.clone();
                    }
                    (Some(value), None) => {
                        ensure!(
                            value.get(field).and_then(Value::as_str) == Some(id),
                            "preference item identity changed"
                        );
                        array.push(value.clone());
                    }
                    (None, Some(index)) => {
                        array.remove(index);
                    }
                    (None, None) => {}
                }
            }
        }
        Ok(())
    }

    /// The setting this edit changes, as a dotted path.
    fn describe(&self) -> String {
        let mut out = String::new();
        for part in &self.path {
            match part {
                Part::Key(key) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(key);
                }
                Part::Item { id, .. } => {
                    out.push('[');
                    out.push_str(id);
                    out.push(']');
                }
            }
        }
        if self.order.is_some() {
            out.push_str(" (order)");
        }
        out
    }
}

fn identities<'a>(items: &'a [Value], field: &str) -> Option<Vec<&'a str>> {
    let ids = items
        .iter()
        .map(|item| item.get(field)?.as_str().filter(|id| !id.is_empty()))
        .collect::<Option<Vec<_>>>()?;
    let unique: std::collections::BTreeSet<_> = ids.iter().copied().collect();
    (unique.len() == ids.len()).then_some(ids)
}

impl ConfigPatch {
    pub fn between(before: &ShellConfig, after: &ShellConfig) -> Result<Self> {
        let mut patch = Self::default();
        patch.diff(
            &serde_json::to_value(before)?,
            &serde_json::to_value(after)?,
            &mut Vec::new(),
        );
        Ok(patch)
    }

    fn edit(&mut self, path: &[Part], value: Option<Value>) {
        self.edits.push(Edit {
            path: path.into(),
            value,
            order: None,
        });
    }

    fn diff(&mut self, before: &Value, after: &Value, path: &mut Vec<Part>) {
        if before == after {
            return;
        }
        if let (Value::Array(a), Value::Array(b)) = (before, after) {
            for field in ["id", "name"] {
                if a.is_empty() && b.is_empty() {
                    break;
                }
                if let (Some(old), Some(new)) = (identities(a, field), identities(b, field)) {
                    for (id, item) in new.iter().zip(b) {
                        path.push(Part::Item {
                            field: field.into(),
                            id: (*id).into(),
                        });
                        if let Some(index) = old.iter().position(|previous| previous == id) {
                            self.diff(&a[index], item, path);
                        } else {
                            self.edit(path, Some(item.clone()));
                        }
                        path.pop();
                    }
                    for id in old.iter().filter(|id| !new.contains(id)) {
                        path.push(Part::Item {
                            field: field.into(),
                            id: (*id).into(),
                        });
                        self.edit(path, None);
                        path.pop();
                    }
                    if old != new && new.len() > 1 {
                        self.edits.push(Edit {
                            path: path.clone(),
                            value: None,
                            order: Some(Order {
                                field: field.into(),
                                ids: new.into_iter().map(str::to_string).collect(),
                            }),
                        });
                    }
                    return;
                }
            }
        }
        if let (Value::Object(a), Value::Object(b)) = (before, after) {
            // Changing an enum variant replaces that variant's fields together.
            if a.get("type") != b.get("type") {
                self.edit(path, Some(after.clone()));
                return;
            }
            for (key, value) in b {
                path.push(Part::Key(key.clone()));
                match a.get(key) {
                    Some(old) => self.diff(old, value, path),
                    None => self.edit(path, Some(value.clone())),
                }
                path.pop();
            }
            for key in a.keys().filter(|key| !b.contains_key(*key)) {
                path.push(Part::Key(key.clone()));
                self.edit(path, None);
                path.pop();
            }
        } else {
            self.edit(path, Some(after.clone()));
        }
    }

    /// Apply atomically to the latest config, preserving unrelated edits.
    pub fn apply(&self, config: &ShellConfig) -> Result<ShellConfig> {
        let mut root = serde_json::to_value(config)?;
        for edit in &self.edits {
            edit.apply(&mut root)?;
        }
        let mut next: ShellConfig = serde_json::from_value(root)?;
        crate::plugin_grants::reconcile(&config.plugins, &mut next.plugins);
        next.integrations.app_themes.validate()?;
        Ok(next)
    }

    /// Applies every edit this version can read and leaves the others out:
    /// a value it doesn't know (a choice a newer Studio added), or one that
    /// doesn't fit its setting, keeps that setting's current value. A patch
    /// whose edits all read costs what [`ConfigPatch::apply`] does; only a
    /// failing one is retried edit by edit.
    pub fn apply_contained(&self, config: &ShellConfig) -> Result<Applied> {
        if let Ok(config) = self.apply(config) {
            return Ok(Applied {
                config,
                rejected: Vec::new(),
            });
        }
        let mut root = serde_json::to_value(config)?;
        let mut next = config.clone();
        // Takes `edits` together when the config reads after them all.
        let mut take = |edits: &[&Edit]| {
            let mut trial = root.clone();
            if edits.iter().any(|edit| edit.apply(&mut trial).is_err()) {
                return false;
            }
            let Ok(mut read) = ShellConfig::deserialize(&trial) else {
                return false;
            };
            crate::plugin_grants::reconcile(&config.plugins, &mut read.plugins);
            if read.integrations.app_themes.validate().is_err() {
                return false;
            }
            (root, next) = (trial, read);
            true
        };
        let edits: Vec<&Edit> = self.edits.iter().collect();
        let mut rejected = Vec::new();
        contain(&edits, &mut take, &mut rejected);
        // One more try for an edit that only fits after a later one.
        rejected.retain(|edit| !take(std::slice::from_ref(edit)));
        Ok(Applied {
            config: next,
            rejected: rejected.iter().map(|edit| edit.describe()).collect(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// The settings this patch changes, as dotted paths (the names
    /// [`Applied::rejected`] uses).
    pub fn settings(&self) -> impl Iterator<Item = String> + '_ {
        self.edits.iter().map(Edit::describe)
    }

    /// Retain only the latest edit of each field, item or ordering.
    pub fn extend(&mut self, newer: Self) {
        for edit in newer.edits {
            self.edits.retain(|old| {
                if edit.order.is_some() {
                    old.path != edit.path || old.order.is_none()
                } else {
                    !old.path.starts_with(&edit.path)
                }
            });
            self.edits.push(edit);
        }
    }
}

/// Splits `edits` (which don't read together) in halves, takes each half
/// that reads, and splits again any that doesn't, down to the single edits
/// that are `rejected`. In order, so edits apply as they were made. With k
/// such edits among n, that is about 2·k·log2(n) reads of the config, not
/// one per edit.
fn contain<'e>(
    edits: &[&'e Edit],
    take: &mut impl FnMut(&[&'e Edit]) -> bool,
    rejected: &mut Vec<&'e Edit>,
) {
    let (first, second) = edits.split_at(edits.len() / 2);
    for half in [first, second] {
        match half {
            [] => {}
            _ if take(half) => {}
            [edit] => rejected.push(edit),
            _ => contain(half, take, rejected),
        }
    }
}

fn at<'a>(mut value: &'a mut Value, path: &[Part]) -> Result<Option<&'a mut Value>> {
    for part in path {
        match part {
            Part::Key(key) => {
                if value.is_null() {
                    return Ok(None);
                }
                let object = value
                    .as_object_mut()
                    .ok_or_else(|| anyhow::anyhow!("preference parent is not an object"))?;
                let Some(next) = object.get_mut(key) else {
                    return Ok(None);
                };
                value = next;
            }
            Part::Item { field, id } => {
                let array = value
                    .as_array_mut()
                    .ok_or_else(|| anyhow::anyhow!("preference parent is not a list"))?;
                let Some(item) = array
                    .iter_mut()
                    .find(|item| item.get(field).and_then(Value::as_str) == Some(id))
                else {
                    return Ok(None);
                };
                value = item;
            }
        }
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_widgets::{DesktopWidget, MonitorWidget, WidgetKind};

    #[test]
    fn renaming_a_profile_preserves_concurrent_output_edits() {
        let mut base = ShellConfig::default();
        base.displays
            .profiles
            .push(crate::outputs::DisplayProfile::new(
                "Desk".into(),
                vec![crate::outputs::OutputConfig {
                    name: "DP-1".into(),
                    scale: Some(1.0),
                    ..Default::default()
                }],
            ));
        let mut studio = base.clone();
        studio.displays.profiles[0].name = "Work".into();
        let mut shell = base.clone();
        shell.displays.profiles[0].outputs[0].scale = Some(1.25);
        let merged = ConfigPatch::between(&base, &studio)
            .unwrap()
            .apply(&shell)
            .unwrap();
        assert_eq!(merged.displays.profiles.len(), 1);
        assert_eq!(merged.displays.profiles[0].name, "Work");
        assert_eq!(merged.displays.profiles[0].outputs[0].scale, Some(1.25));
    }

    #[test]
    fn stale_widget_edits_do_not_resurrect_removed_widgets_or_edit_a_different_index() {
        let mut base = ShellConfig::default();
        base.desktop.widgets.items = ["clock-one", "clock-two"]
            .map(|id| DesktopWidget {
                id: id.into(),
                ..Default::default()
            })
            .into();
        let mut studio = base.clone();
        studio.desktop.widgets.items[0].place.scale = 1.5;
        let edit = ConfigPatch::between(&base, &studio).unwrap();
        let mut shell = base.clone();
        shell.desktop.widgets.items.remove(1);
        let merged = edit.apply(&shell).unwrap();
        assert_eq!(merged.desktop.widgets.items.len(), 1);
        assert_eq!(merged.desktop.widgets.items[0].place.scale, 1.5);
        shell.desktop.widgets.items.remove(0);
        assert!(edit.apply(&shell).unwrap().desktop.widgets.items.is_empty());
        shell = base.clone();
        shell.desktop.widgets.items.reverse();
        let merged = edit.apply(&shell).unwrap();
        assert_eq!(merged.desktop.widgets.items[1].id, "clock-one");
        assert_eq!(merged.desktop.widgets.items[1].place.scale, 1.5);
    }

    #[test]
    fn reorders_keep_concurrent_new_widgets_and_never_recreate_removed_ones() {
        let mut base = ShellConfig::default();
        base.desktop.widgets.items = ["one", "two", "three"]
            .map(|id| DesktopWidget {
                id: id.into(),
                ..Default::default()
            })
            .into();
        let mut studio = base.clone();
        studio.desktop.widgets.items.reverse();
        let patch = ConfigPatch::between(&base, &studio).unwrap();
        let mut shell = base.clone();
        shell.desktop.widgets.items.remove(1);
        shell.desktop.widgets.items.push(DesktopWidget {
            id: "new".into(),
            ..Default::default()
        });
        let merged = patch.apply(&shell).unwrap();
        let ids: Vec<_> = merged
            .desktop
            .widgets
            .items
            .iter()
            .map(|widget| widget.id.as_str())
            .collect();
        assert_eq!(ids, ["three", "one", "new"]);
    }

    #[test]
    fn widget_edits_do_not_restore_stale_display_preferences() {
        let mut base = ShellConfig::default();
        base.desktop.widgets.items.push(DesktopWidget {
            id: "monitor-1".into(),
            kind: WidgetKind::Monitor(MonitorWidget::default()),
            ..Default::default()
        });
        let mut studio = base.clone();
        studio.desktop.widgets.items.clear();
        let mut shell = base.clone();
        shell.compositor.outputs.push(crate::outputs::OutputConfig {
            name: "DP-1".into(),
            scale: Some(1.25),
            ..Default::default()
        });
        let merged = ConfigPatch::between(&base, &studio)
            .unwrap()
            .apply(&shell)
            .unwrap();
        assert!(merged.desktop.widgets.items.is_empty());
        assert_eq!(merged.compositor.outputs, shell.compositor.outputs);
    }

    #[test]
    fn coalescing_keeps_edits_to_different_fields_and_the_latest_list() {
        let a = ShellConfig::default();
        let mut b = a.clone();
        b.bar_mut().height = 39.0;
        b.desktop.widgets.items.push(DesktopWidget::default());
        let mut c = b.clone();
        c.desktop.widgets.items.clear();
        c.theme.mode = crate::ThemeMode::Light;
        let mut patch = ConfigPatch::between(&a, &b).unwrap();
        patch.extend(ConfigPatch::between(&b, &c).unwrap());
        assert_eq!(patch.apply(&a).unwrap(), c);
    }
    #[test]
    fn nested_edits_do_not_recreate_removed_map_entries_or_cleared_options() {
        for current in [
            serde_json::json!({"settings": {}}),
            serde_json::json!({"settings": {"notes": null}}),
        ] {
            let mut current = current;
            assert!(
                at(
                    &mut current,
                    &[
                        Part::Key("settings".into()),
                        Part::Key("notes".into()),
                        Part::Key("content".into())
                    ]
                )
                .unwrap()
                .is_none()
            );
            assert!(current["settings"].get("notes").is_none_or(Value::is_null));
        }
        let mut base = ShellConfig::default();
        base.plugins.settings.insert(
            "notes".into(),
            toml::Table::from_iter([
                ("text".into(), toml::Value::String("old".into())),
                ("other".into(), toml::Value::Boolean(true)),
            ]),
        );
        let mut studio = base.clone();
        studio.plugins.settings.get_mut("notes").unwrap()["text"] =
            toml::Value::String("edited".into());
        let patch = ConfigPatch::between(&base, &studio).unwrap();
        base.plugins.settings.remove("notes");
        assert!(
            !patch
                .apply(&base)
                .unwrap()
                .plugins
                .settings
                .contains_key("notes")
        );
    }

    /// A newer Studio's batch: one choice this version doesn't have, next to
    /// edits it reads. Those apply; the unknown one keeps its current value
    /// and is named.
    #[test]
    fn a_batch_with_one_unknown_value_applies_the_rest() {
        let mut current = ShellConfig::default();
        current.bar_mut().layout = crate::BarLayout::Notch;
        current.desktop.widgets.items.push(DesktopWidget {
            id: "monitor-1".into(),
            kind: WidgetKind::Monitor(MonitorWidget::default()),
            ..Default::default()
        });
        let mut edited = current.clone();
        edited.bar_mut().height = 41.0;
        edited.theme.mode = crate::ThemeMode::Light;
        edited.desktop.widgets.items[0].place.scale = 1.5;
        let mut patch = serde_json::to_value(ConfigPatch::between(&current, &edited).unwrap()).unwrap();
        let edits = patch["edits"].as_array_mut().unwrap();
        edits.push(serde_json::json!({"path": ["bars", "main", "layout"], "value": "from-a-newer-mandara"}));
        edits.push(serde_json::json!({"path": ["desktop", "widgets", "items", {"field": "id", "id": "monitor-1"}, "look", "plate"], "value": "from-a-newer-mandara"}));
        let patch: ConfigPatch = serde_json::from_value(patch).unwrap();
        assert!(patch.apply(&current).is_err(), "the whole batch doesn't read");
        let applied = patch.apply_contained(&current).unwrap();
        assert_eq!(
            applied.rejected,
            ["bars.main.layout", "desktop.widgets.items[monitor-1].look.plate"]
        );
        let mut expected = edited.clone();
        expected.bar_mut().layout = crate::BarLayout::Notch;
        assert_eq!(applied.config, expected, "every other edit applied");
        // A batch that reads applies as a whole, with nothing left out.
        let whole = ConfigPatch::between(&current, &edited)
            .unwrap()
            .apply_contained(&current)
            .unwrap();
        assert!(whole.rejected.is_empty());
        assert_eq!(whole.config, edited);
    }

    /// A large batch with a few edits this version can't read reads the
    /// config a few times per such edit, not once per edit, and still
    /// leaves out exactly those.
    #[test]
    fn finding_the_edits_that_dont_read_takes_few_reads() {
        let edits: Vec<Edit> = (0..128)
            .map(|index| Edit {
                path: vec![Part::Key(index.to_string())],
                value: None,
                order: None,
            })
            .collect();
        for bad in [vec![77], vec![0, 64, 127], Vec::new()] {
            let all: Vec<&Edit> = edits.iter().collect();
            let mut reads = 0;
            let mut taken = Vec::new();
            let mut rejected = Vec::new();
            let mut take = |group: &[&Edit]| {
                reads += 1;
                let ok = !group.iter().any(|edit| bad.contains(&edit.describe().parse::<usize>().unwrap()));
                if ok {
                    taken.extend(group.iter().map(|edit| edit.describe()));
                }
                ok
            };
            contain(&all, &mut take, &mut rejected);
            let rejected: Vec<usize> = rejected.iter().map(|edit| edit.describe().parse().unwrap()).collect();
            assert_eq!(rejected, bad);
            let expected: Vec<String> = (0..128).filter(|index| !bad.contains(index)).map(|index| index.to_string()).collect();
            assert_eq!(taken, expected, "every other edit, in order");
            assert!(reads <= 2 + 2 * bad.len() * 7, "{reads} reads for {} bad edits", bad.len());
        }
    }

    #[test]
    fn adding_a_whole_map_entry_still_works() {
        let base = ShellConfig::default();
        let mut next = base.clone();
        next.plugins.settings.insert(
            "example".into(),
            toml::Table::from_iter([("enabled".into(), toml::Value::Boolean(true))]),
        );
        assert_eq!(
            ConfigPatch::between(&base, &next)
                .unwrap()
                .apply(&base)
                .unwrap()
                .plugins
                .settings["example"],
            next.plugins.settings["example"]
        );
    }
}
