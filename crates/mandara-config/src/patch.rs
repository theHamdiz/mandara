//! Preference edits shared by Studio, IPC and concurrent file reloads.

use crate::ShellConfig;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Fields are patched individually. Named list entries are addressed by their
/// stable identity, so an old slider edit cannot recreate a removed widget.
/// The field of the shell's answer that lists the plugins it restarted.
const RESTARTED: &str = "restarted";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConfigPatch {
    edits: Vec<Edit>,
    /// Plugins the shell restarts once the edits are in ([`Self::restart`]).
    /// They change no setting, so a build without them reads the edits
    /// alone, and their reply says nothing of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    restart: Vec<String>,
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
            edit.apply(&mut root)?;
        }
        let mut next: ShellConfig = serde_json::from_value(root)?;
        crate::plugin_grants::reconcile(&config.plugins, &mut next.plugins);
        crate::bar_styles::reconcile_side_gaps(config, &mut next, &self.side_gaps);
        next.displays.name_apart(&config.displays.profiles);
        next.integrations.app_themes.validate()?;
        Ok(next)
    }

    /// Asks the shell to restart plugin `id`, as switching it off and
    /// straight back on would, without writing its switch: if it is on
    /// when the patch arrives, what it holds is released and it carries
    /// on; if it is off (switched off meanwhile), nothing happens. Doing it
    /// twice is doing it once.
    pub fn restart(&mut self, id: &str) {
        if !self.restart.iter().any(|r| r == id) {
            self.restart.push(id.into());
        }
    }

    /// The plugins it restarts, each once.
    pub fn restarts(&self) -> &[String] {
        &self.restart
    }

    /// The shell's answer once a patch is applied: `restarted` lists the
    /// plugins it restarted (a build that predates restarts answers without
    /// it), and `rejected` the settings it couldn't read
    /// ([`Self::apply_contained`]), which keep their current value.
    pub fn applied(restarted: &[String], rejected: &[String]) -> Value {
        if rejected.is_empty() {
            serde_json::json!({ "applied": true, RESTARTED: restarted })
        } else {
            serde_json::json!({ "applied": "partial", "rejected": rejected, RESTARTED: restarted })
        }
    }

    /// Whether `answer`, to a patch the shell applied, comes from a shell
    /// that reads restarts. Only such an answer tells (a refusal says
    /// nothing about what the shell can read).
    pub fn reads_restarts(answer: Option<&Value>) -> bool {
        answer.is_some_and(|answer| answer.get(RESTARTED).is_some())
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
        next.displays.name_apart(&config.displays.profiles);
        (next, left_out)
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty() && self.restart.is_empty()
    }

    /// The settings this patch changes, as dotted paths (the names
    /// [`Applied::rejected`] uses).
    pub fn settings(&self) -> impl Iterator<Item = String> + '_ {
        self.edits.iter().map(Edit::describe)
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
        for id in newer.restart {
            self.restart(&id);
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

    /// A restart changes no setting and goes over the wire once; a build
    /// that predates it reads the edits and nothing else.
    #[test]
    fn a_restart_changes_no_setting_and_older_builds_skip_it() {
        let mut shell = ShellConfig::default();
        shell.plugins.disabled = vec!["window-switcher".into()];
        let mut patch = ConfigPatch::default();
        patch.restart("window-switcher");
        patch.restart("window-switcher");
        assert!(!patch.is_empty());
        assert_eq!(patch.restarts(), ["window-switcher"]);
        // Switched off in the shell meanwhile: it stays off.
        assert_eq!(patch.apply(&shell).unwrap(), shell);
        let wire = serde_json::to_string(&patch).unwrap();
        let back: ConfigPatch = serde_json::from_str(&wire).unwrap();
        assert_eq!(back.restarts(), ["window-switcher"]);
        // An older build's patch is its edits alone and ignores the rest.
        #[derive(Deserialize)]
        struct Older {
            edits: Vec<Edit>,
        }
        let mut taller = shell.clone();
        taller.bar_mut().height = 41.0;
        let mut both = ConfigPatch::between(&shell, &taller).unwrap();
        both.restart("window-switcher");
        let older: Older = serde_json::from_str(&serde_json::to_string(&both).unwrap()).unwrap();
        assert_eq!(older.edits.len(), 1);
        // Merged into an earlier patch, each plugin still restarts once.
        let mut first = ConfigPatch::default();
        first.restart("stash");
        first.extend(both.clone());
        assert_eq!(first.restarts(), ["stash", "window-switcher"]);
        first.extend(both);
        assert_eq!(first.restarts(), ["stash", "window-switcher"]);
        assert_eq!(first.apply(&shell).unwrap(), taller);
        // The shell's answer says whether it read them; an older shell's
        // (or none) doesn't.
        assert!(ConfigPatch::reads_restarts(Some(&ConfigPatch::applied(&[], &[]))));
        assert!(ConfigPatch::reads_restarts(Some(&ConfigPatch::applied(&["stash".into()], &["bars.main.layout".into()]))));
        assert!(!ConfigPatch::reads_restarts(Some(&serde_json::json!({ "applied": true }))));
        assert!(!ConfigPatch::reads_restarts(None));
        // Nothing asked: nothing on the wire.
        assert!(!serde_json::to_string(&ConfigPatch::default()).unwrap().contains("restart"));
    }

    /// Studio renames a profile to one the shell saved a moment before,
    /// whether or not another edit of the patch is one the shell can't read.
    #[test]
    fn a_name_taken_meanwhile_gets_a_number() {
        use crate::outputs::DisplayProfile;
        let mut before = ShellConfig::default();
        before.displays.profiles.push(DisplayProfile::new("Home".into(), Vec::new()));
        let mut after = before.clone();
        after.displays.profiles[0].name = "Desk".into();
        let mut shell = before.clone();
        shell.displays.profiles.push(DisplayProfile::new("Desk".into(), Vec::new()));
        let names = |c: &ShellConfig| c.displays.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let mut patch = ConfigPatch::between(&before, &after).unwrap();
        assert_eq!(names(&patch.apply_contained(&shell).unwrap().config), ["Desk 2", "Desk"]);
        patch.edit(&[Part::Key("general".into()), Part::Key("clock_24h".into())], Some("later".into()));
        let applied = patch.apply_contained(&shell).unwrap();
        assert_eq!(applied.rejected.len(), 1);
        assert_eq!(names(&applied.config), ["Desk 2", "Desk"]);
    }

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
