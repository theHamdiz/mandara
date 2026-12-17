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
    /// Side gaps a bar style moved, worked out again where the patch lands
    /// (a build that doesn't know them applies the edits as before).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    side_gaps: Vec<crate::bar_styles::SideGapMove>,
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
        // A gap a style gave back or took over was worked out from `before`;
        // `apply` works it out again from the config it lands on.
        patch.side_gaps = crate::bar_styles::side_gap_moves(before, after).collect();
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
        crate::bar_styles::reconcile_side_gaps(config, &mut next, &self.side_gaps);
        next.integrations.app_themes.validate()?;
        Ok(next)
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Retain only the latest edit of each field, item or ordering.
    pub fn extend(&mut self, mut newer: Self) {
        // A newer gap given back, first thing for its bar in its patch,
        // where the older edits here dropped that bar's record (and set no
        // gap): the bar owns no gap then, so it keeps the one it has and
        // nothing moves.
        newer.side_gaps.retain(|m| {
            !(m.restore && m.over.is_none() && m.after.is_empty() && self.drops_record(&m.bar))
        });
        // A newer move starts from the gap the older edits here leave on
        // that bar (applied in turn, they landed first), not from the gap
        // of the bar the joined patch lands on: one an older edit set, or
        // the one an older move for that bar works out, which goes below.
        // A newer move that is itself a join keeps its own history
        // (`after`), worked out from there on; one that starts from a gap
        // its own patch set (`over`) needs nothing from here.
        for m in newer.side_gaps.iter_mut().filter(|m| m.over.is_none()) {
            let (over, mut after) = match self.side_gaps.iter().rfind(|old| old.bar == m.bar) {
                Some(old) => self.left_by(old),
                None => (self.own_gap_set(&m.bar), Vec::new()),
            };
            after.append(&mut m.after);
            (m.over, m.after) = (over, after);
        }
        // A newer move, or a newer edit of the gap itself (or of the whole
        // bar), retires an older move for that bar: applied one after the
        // other, the newer one decides the gap. A newer edit of the gap's
        // record alone (or of the style record holding it) decides the
        // record: an older takeover there must not record its own over it.
        // That takeover still landed the style's gap first, which stays as
        // an edit of the gap where the older edits name the style.
        let mut recorded: Vec<(String, Option<f32>)> = Vec::new();
        for old in self.side_gaps.iter().filter(|old| !old.restore) {
            if !recorded.iter().any(|(bar, _)| *bar == old.bar)
                && !newer.side_gaps.iter().any(|m| m.bar == old.bar)
                && !newer.sets(&old.bar, &["side_gap"])
                && newer.sets(&old.bar, &["style_items", "side_gap_was"])
            {
                recorded.push((old.bar.clone(), self.style_gap_set(&old.bar)));
            }
        }
        self.side_gaps.retain(|old| {
            !newer.side_gaps.iter().any(|m| m.bar == old.bar)
                && !newer.sets(&old.bar, &["side_gap"])
                && !recorded.iter().any(|(bar, _)| *bar == old.bar)
        });
        for (bar, gap) in recorded {
            if let Some(gap) = gap {
                let path = bar_path(&bar, &["side_gap"]);
                self.edits.retain(|e| e.path != path);
                self.edits.push(Edit {
                    path,
                    value: Some(gap.into()),
                    order: None,
                });
            }
        }
        self.side_gaps.extend(newer.side_gaps);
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

    /// The gap bar `old.bar` holds after `old`, one of these moves, as
    /// [`crate::bar_styles::SideGapMove::over`] and `after` of the move
    /// that follows it. A gap given back is the one `old` started from; a
    /// takeover leaves its record, which it works out from that gap and the
    /// record these edits set (unknown without one: the target's own gap).
    fn left_by(&self, old: &crate::bar_styles::SideGapMove) -> (Option<f32>, Vec<(f32, f32)>) {
        if old.restore {
            return (old.over, old.after.clone());
        }
        let Some(recorded) = self.bar_number_set(&old.bar, &["style_items", "side_gap_was"]) else {
            return (None, Vec::new());
        };
        let mut after = old.after.clone();
        after.push((old.found, recorded));
        match old.over {
            Some(gap) => (Some(crate::bar_styles::SideGapMove::step(gap, &after)), Vec::new()),
            None => (None, after),
        }
    }

    /// Whether these edits set `field` of bar `id`, by editing the field
    /// itself, the bar or the bar list.
    fn sets(&self, id: &str, field: &[&str]) -> bool {
        let path = bar_path(id, field);
        self.edits
            .iter()
            .any(|e| e.order.is_none() && path.starts_with(&e.path))
    }

    /// Whether these edits drop bar `id`'s gap record, and decide nothing
    /// else of its gap: no edit of the gap, no move.
    fn drops_record(&self, id: &str) -> bool {
        let record = ["style_items", "side_gap_was"];
        !self.side_gaps.iter().any(|m| m.bar == id)
            && !self.sets(id, &["side_gap"])
            && self.sets(id, &record)
            && self.bar_value_set(id, &record).is_none_or(Value::is_null)
    }

    /// The value the latest of these edits gives `field` of bar `id`, by
    /// editing the field itself, the bar or the bar list.
    fn bar_value_set(&self, id: &str, field: &[&str]) -> Option<&Value> {
        let path = bar_path(id, field);
        let edit = self
            .edits
            .iter()
            .rev()
            .find(|e| e.order.is_none() && path.starts_with(&e.path))?;
        let mut value = edit.value.as_ref()?;
        for part in &path[edit.path.len()..] {
            let Part::Key(key) = part else { return None };
            value = value.get(key)?;
        }
        Some(value)
    }

    /// The number the latest of these edits gives `field` of bar `id`.
    fn bar_number_set(&self, id: &str, field: &[&str]) -> Option<f32> {
        self.bar_value_set(id, field)?
            .as_f64()
            .map(|number| number as f32)
    }

    /// The side gap of the style these edits give bar `id`, if it has one.
    fn style_gap_set(&self, id: &str) -> Option<f32> {
        let style = self.bar_value_set(id, &["style"])?.as_str()?;
        crate::bar_styles::BarStyle::from_id(style)?.side_gap()
    }

    /// The bar's own gap these edits leave on bar `id` (the one its style
    /// gives back when it goes): the gap they set, or the record they set
    /// where they also set a style that holds exactly that gap.
    fn own_gap_set(&self, id: &str) -> Option<f32> {
        let gap = self.bar_number_set(id, &["side_gap"])?;
        let held = self.style_gap_set(id) == Some(gap);
        Some(
            held.then(|| self.bar_number_set(id, &["style_items", "side_gap_was"]))
                .flatten()
                .unwrap_or(gap),
        )
    }
}

/// The path of `field` of bar `id`.
fn bar_path(id: &str, field: &[&str]) -> Vec<Part> {
    ["bars", id]
        .iter()
        .chain(field)
        .map(|k| Part::Key(k.to_string()))
        .collect()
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

    /// A config as another writer leaves it after `edit`, through the same
    /// ownership rule as the store.
    fn edited(c: &ShellConfig, edit: impl FnOnce(&mut ShellConfig)) -> ShellConfig {
        let mut next = c.clone();
        edit(&mut next);
        crate::bar_styles::settle_side_gap(c, &mut next);
        next
    }

    /// Sent as `config patch` sends it.
    fn sent(before: &ShellConfig, after: &ShellConfig) -> ConfigPatch {
        let json = serde_json::to_string(&ConfigPatch::between(before, after).unwrap()).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    fn pier_on(gap: f32) -> ShellConfig {
        let mut c = ShellConfig::default();
        c.bar_mut().side_gap = gap;
        crate::bar_styles::BarStyle::MontazaPier.apply(&mut c);
        c
    }

    /// Clearing the pier gives back the gap the bar it lands on gives back:
    /// the one the pier found, a gap set there since (even the pier's own),
    /// or the gap a newer pier found there.
    #[test]
    fn a_side_gap_given_back_is_worked_out_where_it_lands() {
        use crate::bar_styles::{BarStyle, clear};
        let pier = BarStyle::MontazaPier.side_gap().unwrap();
        let base = pier_on(20.0);
        let patch = sent(&base, &edited(&base, clear));
        let same = patch.apply(&base).unwrap();
        assert_eq!((same.bar().style, same.bar().side_gap), (None, 20.0));
        assert_eq!(same.bar().style_items.side_gap_was, None);
        // Your gap set in between stays, the pier's own value included.
        for newer in [16.0, pier] {
            let shell = edited(&edited(&base, |c| c.bar_mut().side_gap = 16.0), |c| {
                c.bar_mut().side_gap = newer
            });
            let merged = patch.apply(&shell).unwrap();
            assert_eq!((merged.bar().style, merged.bar().side_gap), (None, newer));
            assert_eq!(merged.bar().style_items.side_gap_was, None);
        }
        // Cleared, a gap set and the pier picked again elsewhere first: the
        // late clear still clears, and gives back the gap that pier found.
        let again = edited(
            &edited(&edited(&base, clear), |c| c.bar_mut().side_gap = 16.0),
            |c| BarStyle::MontazaPier.apply(c),
        );
        assert_eq!(again.bar().style_items.side_gap_was, Some(16.0));
        let merged = patch.apply(&again).unwrap();
        assert_eq!((merged.bar().style, merged.bar().side_gap), (None, 16.0));
        // Another bar's gap never holds this one's back.
        let mut shell = base.clone();
        let other = shell.bars.next_id();
        shell.bars.add(crate::BarConfig::default(), None);
        if let Some(bar) = shell.bars.bars.get_mut(&other) {
            bar.side_gap = 30.0;
        }
        assert_eq!(patch.apply(&shell).unwrap().bar().side_gap, 20.0);
        // A patch from a build without moves applies its edits as before.
        let old: ConfigPatch =
            serde_json::from_str(r#"{"edits":[{"path":["bars","main","side_gap"],"value":20.0}]}"#)
                .unwrap();
        let shell = edited(&base, |c| c.bar_mut().side_gap = 16.0);
        assert_eq!(old.apply(&shell).unwrap().bar().side_gap, 20.0);
        // Plain gap edits are no moves.
        let wider = edited(&base, |c| c.bar_mut().side_gap = 24.0);
        assert!(ConfigPatch::between(&base, &wider).unwrap().side_gaps.is_empty());
    }

    /// A gap you set in the same batch as clearing the pier is yours, not a
    /// gap given back: it lands whatever the gap was where it lands.
    #[test]
    fn a_gap_set_with_a_clear_is_yours_wherever_it_lands() {
        use crate::bar_styles::clear;
        let base = pier_on(20.0);
        let studio = edited(&edited(&base, clear), |c| c.bar_mut().side_gap = 16.0);
        let patch = sent(&base, &studio);
        assert!(patch.side_gaps.is_empty(), "{:?}", patch.side_gaps);
        let shell = edited(&base, |c| c.bar_mut().side_gap = 14.0);
        let merged = patch.apply(&shell).unwrap();
        assert_eq!((merged.bar().style, merged.bar().side_gap), (None, 16.0));
    }

    /// Picking the pier records the gap of the bar it lands on: one another
    /// writer set after Studio's copy comes back when the pier goes. With
    /// nothing in between, the patch's record stands, a gap you set in the
    /// same batch included.
    #[test]
    fn taking_the_gap_over_records_the_gap_where_it_lands() {
        use crate::bar_styles::{BarStyle, clear};
        let mut base = ShellConfig::default();
        base.bar_mut().side_gap = 20.0;
        let studio = edited(&base, |c| BarStyle::MontazaPier.apply(c));
        let patch = sent(&base, &studio);
        let mut merged = patch.apply(&base).unwrap();
        assert_eq!(merged.bar().style_items.side_gap_was, Some(20.0));
        let shell = edited(&base, |c| c.bar_mut().side_gap = 16.0);
        merged = patch.apply(&shell).unwrap();
        assert_eq!(merged.bar().style, Some(BarStyle::MontazaPier));
        assert_eq!(merged.bar().style_items.side_gap_was, Some(16.0));
        clear(&mut merged);
        assert_eq!(merged.bar().side_gap, 16.0, "the newer gap comes back");
        // Your 16 and the pier in one batch: the pier found 16.
        let batch = edited(&edited(&base, |c| c.bar_mut().side_gap = 16.0), |c| {
            BarStyle::MontazaPier.apply(c)
        });
        let merged = sent(&base, &batch).apply(&base).unwrap();
        assert_eq!(merged.bar().style_items.side_gap_was, Some(16.0));
        // A pier picked there first keeps the gap it found.
        let there = pier_on(18.0);
        let merged = patch.apply(&there).unwrap();
        assert_eq!(merged.bar().style_items.side_gap_was, Some(18.0));
    }

    /// Picking the pier where Studio's bar already had its 12 px carries no
    /// gap edit; it still lands with 12 px and records the gap the bar it
    /// lands on had. A gap you set after picking it, in the same batch,
    /// stays yours.
    #[test]
    fn the_pier_lands_with_its_own_gap_even_without_a_gap_edit() {
        use crate::bar_styles::{BarStyle, clear};
        let pier = BarStyle::MontazaPier.side_gap().unwrap();
        let mut base = ShellConfig::default();
        base.bar_mut().side_gap = pier;
        let patch = sent(&base, &edited(&base, |c| BarStyle::MontazaPier.apply(c)));
        let shell = edited(&base, |c| c.bar_mut().side_gap = 16.0);
        let mut merged = patch.apply(&shell).unwrap();
        assert_eq!((merged.bar().style, merged.bar().side_gap), (Some(BarStyle::MontazaPier), pier));
        assert_eq!(merged.bar().style_items.side_gap_was, Some(16.0));
        clear(&mut merged);
        assert_eq!(merged.bar().side_gap, 16.0);
        // The pier, then your 16, in one batch: no move, your 16 lands.
        let mut wide = ShellConfig::default();
        wide.bar_mut().side_gap = 20.0;
        let studio = edited(&edited(&wide, |c| BarStyle::MontazaPier.apply(c)), |c| {
            c.bar_mut().side_gap = 16.0
        });
        let patch = sent(&wide, &studio);
        assert!(patch.side_gaps.is_empty());
        let merged = patch.apply(&edited(&wide, |c| c.bar_mut().side_gap = 14.0)).unwrap();
        assert_eq!((merged.bar().style, merged.bar().side_gap), (Some(BarStyle::MontazaPier), 16.0));
    }

    /// Patches joined with `extend` give what applying them one after the
    /// other gives: a newer gap edit retires an older move for that bar, a
    /// newer edit elsewhere keeps it.
    #[test]
    fn joined_patches_move_the_gap_as_applied_in_turn() {
        use crate::bar_styles::{BarStyle, clear};
        let base = pier_on(20.0);
        let cleared = edited(&base, clear);
        let check = |second: ShellConfig, target: &ShellConfig| {
            let (first, then) = (sent(&base, &cleared), sent(&cleared, &second));
            let in_turn = then.apply(&first.apply(target).unwrap()).unwrap();
            let mut joined = first;
            joined.extend(then);
            let joined = joined.apply(target).unwrap();
            assert_eq!(joined.bar().side_gap, in_turn.bar().side_gap);
            assert_eq!(joined.bar().style, in_turn.bar().style);
            assert_eq!(joined.bar().style_items.side_gap_was, in_turn.bar().style_items.side_gap_was);
            joined.bar().side_gap
        };
        let newer = edited(&base, |c| c.bar_mut().side_gap = 14.0);
        // The pier left, then your 16: 16.
        let sixteen = edited(&cleared, |c| c.bar_mut().side_gap = 16.0);
        assert_eq!(check(sixteen.clone(), &base), 16.0);
        assert_eq!(check(sixteen, &newer), 16.0);
        // The pier left, then something else: the gap given back.
        let renamed = edited(&cleared, |c| c.bar_mut().name = "Top".into());
        assert_eq!(check(renamed.clone(), &base), 20.0);
        assert_eq!(check(renamed, &newer), 14.0);
        // The pier left, then picked again: what it finds there.
        let again = edited(&cleared, |c| BarStyle::MontazaPier.apply(c));
        check(again.clone(), &base);
        check(again, &newer);
        // Your 16, then the pier: the pier finds your 16, wherever the
        // joined patch lands.
        let mut plain = ShellConfig::default();
        plain.bar_mut().side_gap = 20.0;
        let yours = edited(&plain, |c| c.bar_mut().side_gap = 16.0);
        let pier = edited(&yours, |c| BarStyle::MontazaPier.apply(c));
        for target in [plain.clone(), edited(&plain, |c| c.bar_mut().side_gap = 14.0)] {
            let (first, then) = (sent(&plain, &yours), sent(&yours, &pier));
            let mut in_turn = then.apply(&first.apply(&target).unwrap()).unwrap();
            let mut joined = first;
            joined.extend(then);
            let mut joined = joined.apply(&target).unwrap();
            assert_eq!(joined.bar(), in_turn.bar());
            assert_eq!(joined.bar().style_items.side_gap_was, Some(16.0));
            clear(&mut joined);
            clear(&mut in_turn);
            assert_eq!((joined.bar().side_gap, in_turn.bar().side_gap), (16.0, 16.0));
        }
        // Longer runs, joined one patch at a time: the same as in turn.
        let run = |steps: &[&ShellConfig], target: &ShellConfig| {
            let patches: Vec<ConfigPatch> = steps.windows(2).map(|w| sent(w[0], w[1])).collect();
            let in_turn = patches.iter().fold(target.clone(), |c, p| p.apply(&c).unwrap());
            let mut joined = ConfigPatch::default();
            for patch in patches {
                joined.extend(patch);
            }
            let joined = joined.apply(target).unwrap();
            assert_eq!(joined.bar(), in_turn.bar(), "{} steps", steps.len() - 1);
            joined.bar().side_gap
        };
        let wider = edited(&plain, |c| c.bar_mut().side_gap = 14.0);
        let gone = edited(&pier, clear);
        let back = edited(&gone, |c| BarStyle::MontazaPier.apply(c));
        // Your 16, the pier, the pier cleared: your 16 comes back.
        assert_eq!(run(&[&plain, &yours, &pier, &gone], &plain), 16.0);
        assert_eq!(run(&[&plain, &yours, &pier, &gone], &wider), 16.0);
        // ... and the pier picked again, then cleared again.
        let gone_again = edited(&back, clear);
        assert_eq!(run(&[&plain, &yours, &pier, &gone, &back, &gone_again], &wider), 16.0);
        // Your 16 and the pier in one batch, then cleared: 16 where the
        // pier finds the gap it was picked on, else the gap it finds.
        let batch = edited(&yours, |c| BarStyle::MontazaPier.apply(c));
        let cleared = edited(&batch, clear);
        assert_eq!(run(&[&plain, &batch, &cleared], &plain), 16.0);
        assert_eq!(run(&[&plain, &batch, &cleared], &wider), 14.0);
        run(&[&plain, &batch, &cleared, &edited(&cleared, |c| BarStyle::MontazaPier.apply(c))], &wider);
    }

    /// A pier picked for a bar that another writer replaced (removed, then
    /// added again under the same id) before the pick arrived lands as a
    /// pick on that bar does: with the pier's gap, keeping the replacement's
    /// own gap to give back when the pier goes.
    #[test]
    fn a_pier_picked_for_a_replaced_bar_gives_the_replacements_gap_back() {
        use crate::bar_styles::{BarStyle, clear};
        let pier = BarStyle::MontazaPier.side_gap().unwrap();
        let mut base = ShellConfig::default();
        base.bar_mut().side_gap = pier;
        base.bars.add(crate::BarConfig::default(), None);
        // Studio picks the pier for a bar that already has its gap.
        let patch = sent(&base, &edited(&base, |c| BarStyle::MontazaPier.apply(c)));
        // Meanwhile that bar goes and a new one comes under its id.
        let shell = edited(&base, |c| {
            assert!(c.bars.remove("main"));
            let bar = crate::BarConfig { side_gap: 20.0, ..Default::default() };
            assert_eq!(c.bars.add(bar, None).as_deref(), Some("main"));
            assert!(c.bars.make_primary("main"));
        });
        let mut merged = patch.apply(&shell).unwrap();
        let bar = merged.bar();
        assert_eq!((bar.style, bar.side_gap), (Some(BarStyle::MontazaPier), pier));
        assert_eq!(bar.style_items.side_gap_was, Some(20.0), "the replacement's own gap");
        clear(&mut merged);
        assert_eq!((merged.bar().style, merged.bar().side_gap), (None, 20.0));
    }

    /// Every way of joining `patches` with `extend`, kept in their order:
    /// `((a b) c)`, `(a (b c))` and so on.
    fn groupings(patches: &[ConfigPatch]) -> Vec<ConfigPatch> {
        if let [one] = patches {
            return vec![one.clone()];
        }
        let mut all = Vec::new();
        for split in 1..patches.len() {
            for older in groupings(&patches[..split]) {
                for newer in groupings(&patches[split..]) {
                    let mut joined = older.clone();
                    joined.extend(newer);
                    all.push(joined);
                }
            }
        }
        all
    }

    /// The patches between `steps`, joined in every grouping, land on
    /// `target` as they do applied one after the other.
    ///
    /// Joined out of the order they were made, two cases stay apart (the
    /// joined patch has no way to say which came first): a gap edit that
    /// follows a pick of the pier keeps the record the pick carried, not
    /// the one it worked out where it landed, and a pick that follows a
    /// dropped record starts from the gap the bar's style held.
    fn joins_apply_in_turn(steps: &[&ShellConfig], target: &ShellConfig) {
        let patches: Vec<ConfigPatch> = steps.windows(2).map(|w| sent(w[0], w[1])).collect();
        let in_turn = patches.iter().fold(target.clone(), |c, p| p.apply(&c).unwrap());
        for joined in groupings(&patches) {
            let joined = joined.apply(target).unwrap();
            assert_eq!(joined.bar(), in_turn.bar(), "{} steps", patches.len());
        }
    }

    /// The configs patches are worked out from, and the bars they land on.
    fn gap_targets() -> Vec<ShellConfig> {
        use crate::bar_styles::{BarStyle, clear};
        let mut plain = ShellConfig::default();
        plain.bar_mut().side_gap = 20.0;
        vec![
            plain.clone(),
            edited(&plain, |c| c.bar_mut().side_gap = 14.0),
            pier_on(18.0),
            edited(&edited(&pier_on(20.0), clear), |c| c.bar_mut().side_gap = 14.0),
            edited(&edited(&pier_on(20.0), |c| c.bar_mut().side_gap = 16.0), |c| {
                BarStyle::Rail.apply(c)
            }),
        ]
    }

    /// An older patch's gap edit and a newer patch that is itself a join
    /// (a pier picked, then cleared): the join starts the newer history
    /// from that gap, as applying them in turn does.
    #[test]
    fn a_joined_history_starts_from_an_older_gap_edit() {
        use crate::bar_styles::{BarStyle, clear};
        let mut plain = ShellConfig::default();
        plain.bar_mut().side_gap = 20.0;
        let yours = edited(&plain, |c| c.bar_mut().side_gap = 16.0);
        let pier = edited(&yours, |c| BarStyle::MontazaPier.apply(c));
        let gone = edited(&pier, clear);
        let mut newer = sent(&yours, &pier);
        newer.extend(sent(&pier, &gone));
        let mut joined = sent(&plain, &yours);
        joined.extend(newer);
        let target = edited(&plain, |c| c.bar_mut().side_gap = 14.0);
        let merged = joined.apply(&target).unwrap();
        assert_eq!((merged.bar().style, merged.bar().side_gap), (None, 16.0));
    }

    /// Joined in any grouping, patches that pick, clear and pick the pier
    /// again, set gaps and drop the gap's record land on any bar as they do
    /// one after the other.
    #[test]
    fn joined_patches_equal_applying_them_in_turn_however_grouped() {
        use crate::bar_styles::{BarStyle, clear};
        let pier_gap = BarStyle::MontazaPier.side_gap().unwrap();
        let mut plain = ShellConfig::default();
        plain.bar_mut().side_gap = 20.0;
        let yours = edited(&plain, |c| c.bar_mut().side_gap = 16.0);
        let pier = edited(&yours, |c| BarStyle::MontazaPier.apply(c));
        let gone = edited(&pier, clear);
        let back = edited(&gone, |c| BarStyle::MontazaPier.apply(c));
        let mine = edited(&pier, |c| c.bar_mut().side_gap = 15.0);
        let unrecorded = edited(&pier, |c| c.bar_mut().style_items.side_gap_was = None);
        let unrecorded_gone = edited(&unrecorded, clear);
        let reset = edited(&pier, |c| c.bar_mut().style_items = Default::default());
        let mut at_own = ShellConfig::default();
        at_own.bar_mut().side_gap = pier_gap;
        let own_pier = edited(&at_own, |c| BarStyle::MontazaPier.apply(c));
        let own_unrecorded = edited(&own_pier, |c| c.bar_mut().style_items.side_gap_was = None);
        let renamed = edited(&pier, |c| c.bar_mut().name = "Top".into());
        let runs: [&[&ShellConfig]; 9] = [
            &[&plain, &yours, &pier, &gone],
            &[&yours, &pier, &gone, &back],
            &[&plain, &yours, &pier, &mine, &edited(&mine, clear)],
            &[&plain, &yours, &pier, &unrecorded, &unrecorded_gone],
            &[&yours, &pier, &reset],
            &[&at_own, &own_pier, &own_unrecorded, &edited(&own_unrecorded, clear)],
            &[&yours, &pier, &renamed, &edited(&renamed, clear)],
            &[&pier, &mine, &edited(&mine, clear)],
            &[&plain, &pier, &gone],
        ];
        for target in gap_targets() {
            for run in runs {
                joins_apply_in_turn(run, &target);
            }
        }
    }

    /// A newer patch that drops the gap's record (on its own, or with the
    /// whole style record) retires an older takeover: the record it found
    /// stays dropped, and the pier's gap that takeover landed stays. An
    /// edit of anything else keeps the takeover.
    #[test]
    fn a_newer_edit_of_the_gap_record_retires_an_older_takeover() {
        use crate::bar_styles::BarStyle;
        let pier_gap = BarStyle::MontazaPier.side_gap().unwrap();
        for start in [20.0, pier_gap] {
            let mut base = ShellConfig::default();
            base.bar_mut().side_gap = start;
            let pier = edited(&base, |c| BarStyle::MontazaPier.apply(c));
            let target = edited(&base, |c| c.bar_mut().side_gap = 14.0);
            for drop in [
                edited(&pier, |c| c.bar_mut().style_items.side_gap_was = None),
                edited(&pier, |c| c.bar_mut().style_items = Default::default()),
            ] {
                let mut joined = sent(&base, &pier);
                joined.extend(sent(&pier, &drop));
                let bar = joined.apply(&target).unwrap().bar().clone();
                assert_eq!(bar.style, Some(BarStyle::MontazaPier));
                assert_eq!((bar.side_gap, bar.style_items.side_gap_was), (pier_gap, None), "{start}");
            }
            // Renaming the bar leaves the takeover: it records the 14.
            let mut joined = sent(&base, &pier);
            joined.extend(sent(&pier, &edited(&pier, |c| c.bar_mut().name = "Top".into())));
            let bar = joined.apply(&target).unwrap().bar().clone();
            assert_eq!((bar.side_gap, bar.style_items.side_gap_was), (pier_gap, Some(14.0)));
        }
    }

    /// Joined one patch at a time, a record an older edit set over a pick
    /// of the pier is what a newer clear gives back, as in turn.
    #[test]
    fn a_record_set_over_a_pick_is_what_a_newer_clear_gives_back() {
        use crate::bar_styles::{BarStyle, clear};
        let mut base = ShellConfig::default();
        base.bar_mut().side_gap = 20.0;
        let pick = sent(&base, &edited(&base, |c| BarStyle::MontazaPier.apply(c)));
        // From a copy where the gap was yours: the record alone is set.
        let yours = edited(&pier_on(20.0), |c| c.bar_mut().side_gap = 16.0);
        let record = sent(&yours, &edited(&yours, |c| c.bar_mut().style_items.side_gap_was = Some(30.0)));
        assert!(record.side_gaps.is_empty());
        let leave = sent(&pier_on(20.0), &edited(&pier_on(20.0), clear));
        let target = edited(&base, |c| c.bar_mut().side_gap = 14.0);
        let patches = [pick, record, leave];
        let in_turn = patches.iter().fold(target.clone(), |c, p| p.apply(&c).unwrap());
        assert_eq!(in_turn.bar().side_gap, 30.0);
        let mut joined = ConfigPatch::default();
        for patch in patches {
            joined.extend(patch);
        }
        assert_eq!(joined.apply(&target).unwrap().bar(), in_turn.bar());
    }

    /// Studio clears a pier whose gap you had set, so it has nothing to
    /// give back. Landing where the pier was picked again since, the clear
    /// gives back the gap that pier holds, as clearing it there does. Where
    /// nothing holds the gap, the bar's gap stays, and a gap set in the
    /// same change as the clear is yours.
    #[test]
    fn a_stale_clear_gives_back_the_gap_a_pier_picked_since_holds() {
        use crate::bar_styles::{BarStyle, clear};
        let yours = edited(&pier_on(20.0), |c| c.bar_mut().side_gap = 16.0);
        assert_eq!(yours.bar().style_items.side_gap_was, None);
        for leave in [clear as fn(&mut ShellConfig), |c: &mut ShellConfig| BarStyle::Rail.apply(c)] {
            let patch = sent(&yours, &edited(&yours, leave));
            // The pier cleared, 14 set and the pier picked again.
            let shell = edited(&edited(&edited(&yours, clear), |c| c.bar_mut().side_gap = 14.0), |c| {
                BarStyle::MontazaPier.apply(c)
            });
            assert_eq!(shell.bar().style_items.side_gap_was, Some(14.0));
            let merged = patch.apply(&shell).unwrap();
            let direct = edited(&shell, leave);
            assert_eq!(merged.bar().style, direct.bar().style);
            assert_eq!(merged.bar().side_gap, 14.0);
            assert_eq!(merged.bar().side_gap, direct.bar().side_gap);
            assert_eq!(merged.bar().style_items.side_gap_was, None);
            // Nothing holds the gap where it lands: the gap there stays.
            assert_eq!(patch.apply(&yours).unwrap().bar().side_gap, 16.0);
            let wider = edited(&yours, |c| c.bar_mut().side_gap = 18.0);
            assert_eq!(patch.apply(&wider).unwrap().bar().side_gap, 18.0);
            // A gap set with the clear is yours, not a gap given back.
            let set = sent(&yours, &edited(&edited(&yours, leave), |c| c.bar_mut().side_gap = 10.0));
            assert!(set.side_gaps.is_empty(), "{:?}", set.side_gaps);
            assert_eq!(set.apply(&shell).unwrap().bar().side_gap, 10.0);
        }
    }
}
