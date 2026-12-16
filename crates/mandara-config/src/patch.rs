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
    /// What the edit was decided against: it applies only while the config
    /// it lands on still holds every one of these values (read before any
    /// edit of the patch), else that config keeps its own. A build that
    /// doesn't know it applies the edit as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    expect: Vec<Expect>,
}

/// A value the config held where an [`Edit`] was decided (`None`: unset).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Expect {
    path: Vec<Part>,
    value: Option<Value>,
}

impl Edit {
    /// Whether `root` (the config before the patch) still holds what this
    /// edit expects.
    fn holds(&self, root: &Value) -> bool {
        self.expect
            .iter()
            .all(|e| get(root, &e.path) == e.value.as_ref())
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
        let old = serde_json::to_value(before)?;
        patch.diff(&old, &serde_json::to_value(after)?, &mut Vec::new());
        // A side gap a bar style gave back was worked out from `before`:
        // it lands only while the bar still holds that style, its gap and
        // its record, so a gap set by another writer in between stays.
        for id in crate::bar_styles::side_gap_releases(before, after) {
            let key = |keys: &[&str]| -> Vec<Part> {
                ["bars", id]
                    .iter()
                    .chain(keys)
                    .map(|k| Part::Key((*k).to_string()))
                    .collect()
            };
            let gap = key(&["side_gap"]);
            let Some(edit) = patch
                .edits
                .iter_mut()
                .find(|e| e.order.is_none() && e.path == gap)
            else {
                continue;
            };
            edit.expect = [key(&["style"]), gap, key(&["style_items", "side_gap_was"])]
                .into_iter()
                .map(|path| Expect {
                    value: get(&old, &path).cloned(),
                    path,
                })
                .collect();
        }
        Ok(patch)
    }

    fn edit(&mut self, path: &[Part], value: Option<Value>) {
        self.edits.push(Edit {
            path: path.into(),
            value,
            order: None,
            expect: Vec::new(),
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
                            expect: Vec::new(),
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
        // Read before any edit lands (empty, so free, without expectations).
        let stale: Vec<usize> = (0..self.edits.len())
            .filter(|i| !self.edits[*i].holds(&root))
            .collect();
        for (i, edit) in self.edits.iter().enumerate() {
            if stale.contains(&i) {
                continue;
            }
            if let Some(order) = &edit.order {
                if let Some(array) = at(&mut root, &edit.path)?.and_then(Value::as_array_mut) {
                    array.sort_by_key(|item| {
                        item.get(&order.field)
                            .and_then(Value::as_str)
                            .and_then(|id| order.ids.iter().position(|expected| expected == id))
                            .unwrap_or(order.ids.len())
                    });
                }
                continue;
            }
            let Some((part, parents)) = edit.path.split_last() else {
                anyhow::bail!("a preference edit must name a field");
            };
            let Some(parent) = at(&mut root, parents)? else {
                continue;
            };
            match part {
                Part::Key(key) => {
                    let object = parent
                        .as_object_mut()
                        .ok_or_else(|| anyhow::anyhow!("preference parent is not an object"))?;
                    if let Some(value) = &edit.value {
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
                    match (&edit.value, index) {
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
        }
        let mut next: ShellConfig = serde_json::from_value(root)?;
        crate::plugin_grants::reconcile(&config.plugins, &mut next.plugins);
        next.integrations.app_themes.validate()?;
        Ok(next)
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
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

/// The value at `path`, if every part names one (a list entry by identity).
fn get<'a>(mut value: &'a Value, path: &[Part]) -> Option<&'a Value> {
    for part in path {
        value = match part {
            Part::Key(key) => value.get(key)?,
            Part::Item { field, id } => value
                .as_array()?
                .iter()
                .find(|item| item.get(field).and_then(Value::as_str) == Some(id))?,
        };
    }
    Some(value)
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

    /// Clearing a style that moved the sides in gives your gap back, worked
    /// out from the config it was cleared on. Landing on a config where the
    /// bar's gap was set since (by the shell, another Studio, the file),
    /// that newer gap stays; with nothing set in between, yours comes back.
    #[test]
    fn a_side_gap_given_back_never_overwrites_a_newer_one() {
        use crate::bar_styles::{BarStyle, clear, settle_side_gap};
        let mut base = ShellConfig::default();
        base.bar_mut().side_gap = 20.0;
        BarStyle::MontazaPier.apply(&mut base);
        let mut cleared = base.clone();
        clear(&mut cleared);
        assert_eq!(cleared.bar().side_gap, 20.0);
        // Sent as `config patch` sends it.
        let json = serde_json::to_string(&ConfigPatch::between(&base, &cleared).unwrap()).unwrap();
        let patch: ConfigPatch = serde_json::from_str(&json).unwrap();
        let same = patch.apply(&base).unwrap();
        assert_eq!((same.bar().style, same.bar().side_gap), (None, 20.0));
        assert_eq!(same.bar().style_items.side_gap_was, None);
        // Your newer gaps, the second equal to the pier's own.
        let pier = BarStyle::MontazaPier.side_gap().unwrap();
        for newer in [16.0, pier] {
            let mut shell = base.clone();
            let edited = |c: &ShellConfig, gap: f32| {
                let mut next = c.clone();
                next.bar_mut().side_gap = gap;
                settle_side_gap(c, &mut next);
                next
            };
            shell = edited(&shell, 16.0);
            shell = edited(&shell, newer);
            let merged = patch.apply(&shell).unwrap();
            assert_eq!(merged.bar().side_gap, newer, "your gap set in between stays");
            assert_eq!(merged.bar().style, None, "the style still goes");
            assert_eq!(merged.bar().style_items.side_gap_was, None);
        }
        // Another bar's gap never holds this one's back.
        let mut shell = base.clone();
        let other = shell.bars.next_id();
        shell.bars.add(crate::BarConfig::default(), None);
        if let Some(bar) = shell.bars.bars.get_mut(&other) {
            bar.side_gap = 30.0;
        }
        assert_eq!(patch.apply(&shell).unwrap().bar().side_gap, 20.0);
        // A patch from a build without expectations applies as before.
        let old: ConfigPatch =
            serde_json::from_str(r#"{"edits":[{"path":["bars","main","side_gap"],"value":20.0}]}"#)
                .unwrap();
        let mut shell = base.clone();
        shell.bar_mut().side_gap = 16.0;
        assert_eq!(old.apply(&shell).unwrap().bar().side_gap, 20.0);
        // A plain gap edit carries no expectations.
        let mut wider = base.clone();
        wider.bar_mut().side_gap = 24.0;
        assert!(!serde_json::to_string(&ConfigPatch::between(&base, &wider).unwrap())
            .unwrap()
            .contains("expect"));
    }
}
