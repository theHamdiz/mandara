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
    ///
    /// An entry of a list whose entries run commands ([`policy_entry`]) is
    /// one unit: when any edit of it doesn't read, none of it applies, so a
    /// new command never runs under the conditions it replaces.
    pub fn apply_contained(&self, config: &ShellConfig) -> Result<Applied> {
        if let Ok(config) = self.apply(config) {
            return Ok(Applied {
                config,
                rejected: Vec::new(),
            });
        }
        let start = serde_json::to_value(config)?;
        let mut held: Vec<&[Part]> = Vec::new();
        loop {
            let (next, rejected) = self.contained(config, &start, &held);
            let before = held.len();
            for entry in rejected.iter().filter_map(|edit| policy_entry(edit)) {
                if !held.contains(&entry) {
                    held.push(entry);
                }
            }
            if held.len() == before {
                return Ok(Applied {
                    config: next,
                    rejected: rejected.iter().map(|edit| edit.describe()).collect(),
                });
            }
            // Some of a held entry may have applied: again without any of it.
        }
    }

    /// Applies the edits that read, but none of the entries `held`; returns
    /// the config and the edits left out, in the patch's order.
    fn contained<'e>(&'e self, config: &ShellConfig, start: &Value, held: &[&[Part]]) -> (ShellConfig, Vec<&'e Edit>) {
        let mut root = start.clone();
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
        let is_held = |edit: &Edit| policy_entry(edit).is_some_and(|entry| held.contains(&entry));
        let edits: Vec<&Edit> = self.edits.iter().filter(|edit| !is_held(edit)).collect();
        let mut rejected = Vec::new();
        unreadable(&edits, &mut take, &mut rejected);
        // One more try for an edit that only fits after a later one.
        let unread = rejected.len();
        rejected.retain(|edit| !take(std::slice::from_ref(edit)));
        if rejected.len() < unread {
            // A list entry taken now went to the end of its list: the
            // orderings taken put it where the patch has it again (entries
            // added elsewhere since stay after the ones it names).
            let orders: Vec<&Edit> = self
                .edits
                .iter()
                .filter(|edit| edit.order.is_some() && !rejected.iter().any(|no| std::ptr::eq(*no, *edit)))
                .collect();
            if !orders.is_empty() {
                take(&orders);
            }
        }
        let left_out = self
            .edits
            .iter()
            .filter(|edit| is_held(edit) || rejected.iter().any(|no| std::ptr::eq(*no, *edit)))
            .collect();
        (next, left_out)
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

/// The entry an edit changes, when it is one of a list whose entries run a
/// command on their own (`idle.behaviors`, `hooks.rules`): the path up to
/// and including the entry.
fn policy_entry(edit: &Edit) -> Option<&[Part]> {
    let entry = edit.path.get(..3)?;
    let listed = crate::salvage::RUNS_COMMANDS.iter().any(|list| {
        entry[..2].iter().zip(list).all(|(part, key)| matches!(part, Part::Key(have) if have == key))
    });
    (listed && matches!(entry[2], Part::Item { .. })).then_some(entry)
}

/// Batches this small are tried edit by edit: halving them would read the
/// config about as often, and more often when several edits don't read.
const SMALL_BATCH: usize = 16;
/// Inside a larger batch, groups this small go edit by edit.
const ONE_BY_ONE: usize = 4;
/// Reads of the config [`contain`] may spend beyond one per edit, on top
/// of two per halving ([`spare_reads`]).
const SPARE_READS: usize = 8;

/// The reads beyond one per edit that finding the unreadable edits of `n`
/// may spend: [`SPARE_READS`] and two per halving (⌈log2 n⌉), so a
/// descent to one early unreadable edit never uses them up.
fn spare_reads(n: usize) -> usize {
    SPARE_READS + 2 * n.next_power_of_two().trailing_zeros() as usize
}

/// Takes what reads of a patch's `edits` (which don't read together), in
/// order, and leaves the edits that don't read `rejected`: a small batch
/// edit by edit, a larger one by [`contain`]. Either way it reads the
/// config at most `n + spare_reads(n)` times, n = `edits.len()`
/// (n + 8 + 2·⌈log2 n⌉).
fn unreadable<'e>(
    edits: &[&'e Edit],
    take: &mut impl FnMut(&[&'e Edit]) -> bool,
    rejected: &mut Vec<&'e Edit>,
) {
    if edits.len() <= SMALL_BATCH {
        one_by_one(edits, take, rejected);
    } else {
        let mut spare = spare_reads(edits.len());
        contain(edits, take, rejected, &mut spare);
    }
}

/// Takes what reads of `edits` (which don't read together), in order, and
/// leaves the edits that don't read `rejected`. A large group is halved:
/// with k such edits among n, about 2·k·log2(n) reads of the config rather
/// than one per edit. `spare` is how many reads beyond one per edit still
/// left are allowed: a half that reads gives back all but one, one that
/// doesn't costs one. Once none is left, and in small groups, it goes edit
/// by edit, so no batch costs more than `spare` reads over one per edit.
/// Starting from [`spare_reads`], a descent to a few unreadable edits
/// never runs out.
fn contain<'e>(
    edits: &[&'e Edit],
    take: &mut impl FnMut(&[&'e Edit]) -> bool,
    rejected: &mut Vec<&'e Edit>,
    spare: &mut usize,
) {
    if edits.len() <= ONE_BY_ONE || *spare == 0 {
        return one_by_one(edits, take, rejected);
    }
    let (first, second) = edits.split_at(edits.len() / 2);
    if group(first, take, spare) {
        // The group didn't read, so its second half doesn't either.
        return contain(second, take, rejected, spare);
    }
    contain(first, take, rejected, spare);
    if *spare == 0 {
        one_by_one(second, take, rejected);
    } else if !group(second, take, spare) {
        contain(second, take, rejected, spare);
    }
}

/// Takes `edits` at once if they read, accounting the read in `spare`.
fn group<'e>(
    edits: &[&'e Edit],
    take: &mut impl FnMut(&[&'e Edit]) -> bool,
    spare: &mut usize,
) -> bool {
    *spare -= 1;
    let read = take(edits);
    if read {
        *spare += edits.len();
    }
    read
}

fn one_by_one<'e>(
    edits: &[&'e Edit],
    take: &mut impl FnMut(&[&'e Edit]) -> bool,
    rejected: &mut Vec<&'e Edit>,
) {
    for edit in edits {
        if !take(std::slice::from_ref(edit)) {
            rejected.push(edit);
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

    /// A newer Studio's idle behaviour gets a new command and a power
    /// source this version can't read: neither applies, so the new command
    /// never runs on the power source it was meant to avoid. The other
    /// behaviour's edit, and the rest of the batch, still apply.
    #[test]
    fn an_idle_behaviour_applies_whole_or_not_at_all() {
        use crate::power::IdleBehavior;
        let behavior = |name: &str| IdleBehavior {
            name: name.into(),
            command: "lock".into(),
            timeout_s: 60,
            ..Default::default()
        };
        let mut current = ShellConfig::default();
        current.idle.behaviors = vec![behavior("dim"), behavior("away")];
        let mut edited = current.clone();
        edited.idle.behaviors[0].command = "systemctl suspend".into();
        edited.idle.behaviors[0].timeout_s = 90;
        edited.idle.behaviors[1].timeout_s = 120;
        edited.bar_mut().height = 41.0;
        let mut patch = serde_json::to_value(ConfigPatch::between(&current, &edited).unwrap()).unwrap();
        patch["edits"].as_array_mut().unwrap().push(serde_json::json!({
            "path": ["idle", "behaviors", {"field": "name", "id": "dim"}, "power"],
            "value": "from-a-newer-mandara",
        }));
        let patch: ConfigPatch = serde_json::from_value(patch).unwrap();
        let applied = patch.apply_contained(&current).unwrap();
        let mut rejected = applied.rejected.clone();
        rejected.sort();
        assert_eq!(
            rejected,
            ["idle.behaviors[dim].command", "idle.behaviors[dim].power", "idle.behaviors[dim].timeout_s"]
        );
        assert_eq!(applied.config.idle.behaviors[0], current.idle.behaviors[0], "none of it");
        assert_eq!(applied.config.idle.behaviors[1].timeout_s, 120);
        assert_eq!(applied.config.bar().height, 41.0);
    }

    /// Finding the edits this version can't read reads the config at most
    /// n + 8 + 2·⌈log2 n⌉ times for n edits ([`spare_reads`]), however the
    /// edits that don't read are spread (a small batch is tried edit by
    /// edit), and about 2·k·log2(n) times for k of them in a large batch,
    /// early ones included; every other edit applies, in order.
    /// A full list of 16 app-template sources, the last replaced by a new
    /// one at the front, with an edit this version can't read: the new
    /// source only fits once the old one went, and still lands first.
    #[test]
    fn an_entry_that_fits_only_after_a_later_edit_keeps_its_place() {
        use crate::app_themes::{CatalogKind, CatalogSource};
        let source = |id: &str| CatalogSource {
            id: id.into(),
            name: id.into(),
            kind: CatalogKind::Index,
            index_url: format!("https://example.com/{id}"),
            files_url: format!("https://example.com/{id}/{{app}}/{{file}}"),
            directory_url: String::new(),
        };
        let mut before = ShellConfig::default();
        before.integrations.app_themes.sources = (1..=16).map(|n| source(&format!("s{n}"))).collect();
        let mut after = before.clone();
        after.integrations.app_themes.sources.pop();
        after.integrations.app_themes.sources.insert(0, source("c"));
        let mut patch = serde_json::to_value(ConfigPatch::between(&before, &after).unwrap()).unwrap();
        patch["edits"].as_array_mut().unwrap().push(serde_json::json!({
            "path": ["bars", "main", "layout"],
            "value": "from-a-newer-mandara",
        }));
        let patch: ConfigPatch = serde_json::from_value(patch).unwrap();
        let applied = patch.apply_contained(&before).unwrap();
        assert_eq!(applied.rejected, ["bars.main.layout"]);
        let ids: Vec<&str> = applied.config.integrations.app_themes.sources.iter().map(|s| s.id.as_str()).collect();
        let expected: Vec<String> = std::iter::once("c".to_string()).chain((1..=15).map(|n| format!("s{n}"))).collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn finding_the_edits_that_dont_read_takes_few_reads() {
        let cases: [(usize, Vec<usize>, usize); 14] = [
            (3, vec![1], 3),
            (3, vec![2], 3),
            (10, vec![0, 1, 3, 4, 5, 6, 8, 9], 10),
            (101, vec![50], 2 * 7),
            (128, vec![0, 64, 127], 3 * 2 * 7),
            (128, (0..128).collect(), 128 + spare_reads(128)),
            (20, (0..20).step_by(2).collect(), 20 + spare_reads(20)),
            (20, vec![0, 2, 5, 7, 10, 12, 15, 17], 20 + spare_reads(20)),
            (17, vec![0, 4, 8, 12, 14], 17 + spare_reads(17)),
            (128, (0..128).step_by(2).collect(), 128 + spare_reads(128)),
            // A few early in a large batch: about 2·k·log2(n), however
            // deep the way down to them.
            (1000, vec![0], 2 * 10),
            (1000, vec![0, 999], 2 * 2 * 10),
            (80, vec![0, 2, 5], 3 * 2 * 7),
            (128, vec![0, 7, 11], 3 * 2 * 7),
        ];
        for (n, bad, most) in cases {
            let edits: Vec<Edit> = (0..n)
                .map(|index| Edit {
                    path: vec![Part::Key(index.to_string())],
                    value: None,
                    order: None,
                })
                .collect();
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
            unreadable(&all, &mut take, &mut rejected);
            let rejected: Vec<usize> = rejected.iter().map(|edit| edit.describe().parse().unwrap()).collect();
            assert_eq!(rejected, bad, "n={n}");
            let expected: Vec<String> = (0..n).filter(|index| !bad.contains(index)).map(|index| index.to_string()).collect();
            assert_eq!(taken, expected, "n={n}: every other edit, in order");
            assert!(reads <= most, "n={n}, {} bad: {reads} reads, at most {most}", bad.len());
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
