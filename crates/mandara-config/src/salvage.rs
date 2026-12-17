//! Reading a config file value by value.
//!
//! A value this version can't read (a typo, or a setting a newer version
//! wrote before a rollback) is contained to its own setting: it takes the
//! setting's previous value or its default, and everything else in the
//! file still applies. Saving writes the file's own text of such a value
//! back while you haven't changed that setting, so upgrading again finds
//! it there.
//!
//! None of this runs for a file that reads as a whole: that takes one parse,
//! as before.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use toml::{Table, Value};

use crate::ShellConfig;

/// One step of a path into the file.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Key(String),
    /// A list entry: its position, and its identity (an `id` or `name`
    /// field, as preference patches address entries) when it has one.
    Item {
        index: usize,
        id: Option<(&'static str, String)>,
    },
}

/// A value in the file that this version couldn't read.
#[derive(Clone, Debug, PartialEq)]
pub struct Repair {
    steps: Vec<Step>,
    /// The value as the file has it.
    raw: Value,
    /// Nothing took its place: the setting reads as its default, or the
    /// list entry was left out. Otherwise the previous value was kept.
    removed: bool,
}

impl Repair {
    /// The setting as a dotted path (`bars.main.layout`); list entries by
    /// identity (`desktop.widgets.items[clock-1]`) or position (`[2]`).
    pub fn path(&self) -> String {
        let mut out = String::new();
        for step in &self.steps {
            match step {
                Step::Key(key) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(key);
                }
                Step::Item { id: Some((_, id)), .. } => {
                    out.push('[');
                    out.push_str(id);
                    out.push(']');
                }
                Step::Item { index, id: None } => {
                    out.push('[');
                    out.push_str(&index.to_string());
                    out.push(']');
                }
            }
        }
        out
    }

    /// The file's own text of the value.
    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

/// A file read value by value: the config (before migrations) and what
/// had to be repaired to read it.
pub struct Salvaged {
    pub config: ShellConfig,
    pub repairs: Vec<Repair>,
    /// The file as a table, when anything was repaired.
    pub(crate) file: Option<Table>,
}

/// Reads `text` as a config, containing every value this version can't
/// read to its own setting. A repaired value takes its value in `base` (the
/// config in use) when that has the setting, else its default. Only text
/// that isn't TOML at all is an error.
pub fn salvage(text: &str, base: Option<&ShellConfig>) -> Result<Salvaged, toml::de::Error> {
    if let Ok(config) = toml::from_str::<ShellConfig>(text) {
        return Ok(Salvaged {
            config,
            repairs: Vec::new(),
            file: None,
        });
    }
    let found: Table = toml::from_str(text)?;
    let mut salvaged = contain(found.clone(), base)?;
    if !salvaged.repairs.is_empty() {
        salvaged.file = Some(found);
    }
    Ok(salvaged)
}

/// [`salvage`] of a file already read as a TOML table. An error when the
/// sections that read alone don't read together: then nothing is claimed
/// to be contained, and the file is refused as a whole.
pub(crate) fn contain(
    found: Table,
    base: Option<&ShellConfig>,
) -> Result<Salvaged, toml::de::Error> {
    let base = base.and_then(|base| crate::profiles::to_table(base).ok());
    let mut work = Work {
        section: String::new(),
        base: base.as_ref(),
        repairs: Vec::new(),
    };
    let mut out = Table::new();
    for (section, value) in found {
        if fits(&section, &value) {
            out.insert(section, value);
            continue;
        }
        work.section.clone_from(&section);
        let mut root = value.clone();
        let mut raw = vec![Step::Key(section.clone())];
        if work.refine(&mut root, &mut Vec::new(), &mut raw) {
            out.insert(section, root);
            continue;
        }
        // Nothing smaller holds the problem: the whole section goes back.
        let fallback = work.fallback(&raw).filter(|value| fits(&section, value));
        work.record(&raw, value, fallback.is_none());
        if let Some(value) = fallback {
            out.insert(section, value);
        }
    }
    // Sections are independent fields, so sections that fit alone fit
    // together; if that ever stops being true the file must not read as
    // the defaults.
    let config = Value::Table(out).try_into()?;
    Ok(Salvaged {
        config,
        repairs: work.repairs,
        file: None,
    })
}

/// Whether `value` reads as the config's `section`. A trial holds just that
/// section (every section has its own defaults), so it costs that section,
/// not the whole config.
fn fits(section: &str, value: &Value) -> bool {
    Value::Table(Table::from_iter([(section.to_string(), value.clone())]))
        .try_into::<ShellConfig>()
        .is_ok()
}

struct Work<'a> {
    /// The top-level section being repaired.
    section: String,
    /// The config in use, as a table: where repaired values come from.
    base: Option<&'a Table>,
    repairs: Vec<Repair>,
}

impl Work<'_> {
    fn fits(&self, root: &Value) -> bool {
        fits(&self.section, root)
    }

    /// The config in use's value at `raw`, a path into the file.
    fn fallback(&self, raw: &[Step]) -> Option<Value> {
        let (first, rest) = raw.split_first()?;
        let Step::Key(section) = first else {
            return None;
        };
        let mut value = self.base?.get(section)?;
        for step in rest {
            value = match step {
                Step::Key(key) => value.as_table()?.get(key)?,
                Step::Item { id: Some(id), .. } => find(value.as_array()?, id)?,
                // An entry without identity may be any of the base's.
                Step::Item { id: None, .. } => return None,
            };
        }
        Some(value.clone())
    }

    fn record(&mut self, raw: &[Step], value: Value, removed: bool) {
        self.repairs.push(Repair {
            steps: raw.to_vec(),
            raw: value,
            removed,
        });
    }

    /// Repairs as little under `nav` as makes the section fit. `nav` walks
    /// the section being built; `raw` is the same place in the file.
    ///
    /// Called with the file's value at `nav` and a section that doesn't
    /// fit. `false` when nothing below `nav` holds the problem (the value
    /// itself has to go), with the file's value still in place.
    fn refine(&mut self, root: &mut Value, nav: &mut Vec<Step>, raw: &mut Vec<Step>) -> bool {
        match at(root, nav).cloned() {
            Some(Value::Table(table)) if !table.is_empty() => {
                self.refine_table(root, nav, raw, table)
            }
            Some(Value::Array(items)) if !items.is_empty() => {
                self.refine_array(root, nav, raw, items)
            }
            _ => false,
        }
    }

    fn refine_table(
        &mut self,
        root: &mut Value,
        nav: &mut Vec<Step>,
        raw: &mut Vec<Step>,
        table: Table,
    ) -> bool {
        // Every key at its fallback first.
        let fallbacks: Vec<Option<Value>> = table
            .keys()
            .map(|key| {
                raw.push(Step::Key(key.clone()));
                let fallback = self.fallback(raw);
                raw.pop();
                fallback
            })
            .collect();
        let stripped: Table = table
            .keys()
            .zip(&fallbacks)
            .filter_map(|(key, value)| Some((key.clone(), value.clone()?)))
            .collect();
        // The file's keys the entry needs before it reads at all (a kind
        // tag, required fields), each kept as the file has it ([`skeletons`]).
        // Everything else is then contained key by key.
        let mut skeleton = None;
        for picked in skeletons(table.len()) {
            let mut trial = stripped.clone();
            for (index, (key, value)) in table.iter().enumerate() {
                if picked.contains(&index) {
                    trial.insert(key.clone(), value.clone());
                }
            }
            set(root, nav, Value::Table(trial));
            if self.fits(root) {
                skeleton = Some(picked);
                break;
            }
        }
        let Some(skeleton) = skeleton else {
            set(root, nav, Value::Table(table));
            return false;
        };
        // Then the file's other values back one by one.
        for (index, ((key, value), fallback)) in table.into_iter().zip(fallbacks).enumerate() {
            if skeleton.contains(&index) {
                continue;
            }
            put(root, nav, &key, Some(value.clone()));
            if self.fits(root) {
                continue;
            }
            nav.push(Step::Key(key.clone()));
            raw.push(Step::Key(key.clone()));
            let contained = self.refine(root, nav, raw);
            if !contained {
                self.record(raw, value, fallback.is_none());
            }
            nav.pop();
            raw.pop();
            if !contained {
                put(root, nav, &key, fallback);
            }
        }
        true
    }

    fn refine_array(
        &mut self,
        root: &mut Value,
        nav: &mut Vec<Step>,
        raw: &mut Vec<Step>,
        items: Vec<Value>,
    ) -> bool {
        set(root, nav, Value::Array(Vec::new()));
        if !self.fits(root) {
            // A fixed-length list: it goes back as a whole.
            set(root, nav, Value::Array(items));
            return false;
        }
        let field = identity_field(&items);
        for (index, item) in items.into_iter().enumerate() {
            raw.push(Step::Item {
                index,
                id: identity(&item, field),
            });
            let position = push(root, nav, item.clone());
            if !self.fits(root) {
                nav.push(Step::Item {
                    index: position,
                    id: None,
                });
                let contained = self.refine(root, nav, raw);
                nav.pop();
                if !contained {
                    pop(root, nav);
                    // The entry the config in use has under the same identity.
                    let mut replaced = false;
                    if let Some(previous) = self.fallback(raw) {
                        push(root, nav, previous);
                        replaced = self.fits(root);
                        if !replaced {
                            pop(root, nav);
                        }
                    }
                    self.record(raw, item, !replaced);
                }
            }
            raw.pop();
        }
        true
    }
}

/// Most keys a table can have for [`skeletons`] to try pairs of them, and
/// all of them but one: tables that need either (a tagged entry with a
/// required field, a wallpaper theme whose seed is the problem) are small.
const PAIRED_KEYS: usize = 24;

/// The sets of a table's `count` keys tried, in turn, as the keys it needs
/// before it reads at all: none, each one alone, and, in a table of at most
/// [`PAIRED_KEYS`] keys, each pair and every key but one. At most about
/// `count` sets past that size, so an entry that never reads (a kind this
/// version doesn't know) costs a bounded number of trials.
fn skeletons(count: usize) -> impl Iterator<Item = Vec<usize>> {
    let small = count <= PAIRED_KEYS;
    let pairs = (0..count)
        .filter(move |_| small)
        .flat_map(move |one| (one + 1..count).map(move |two| vec![one, two]));
    // With three keys or fewer, these are the pairs (or all of them, alone).
    let all_but_one = (0..count)
        .filter(move |_| small && count > 3)
        .map(move |left_out| (0..count).filter(|key| *key != left_out).collect());
    std::iter::once(Vec::new())
        .chain((0..count).map(|one| vec![one]))
        .chain(pairs)
        .chain(all_but_one)
}

/// The field that tells a list's entries apart, as preference patches
/// address them: `id`, else `name`, when every entry has its own (set,
/// unique in the list, and as loading keeps it: a padded one is trimmed, so
/// a save would no longer find it). Otherwise no entry has an identity, and
/// the list is carried over as a whole: a repaired value is never put into
/// a different entry that has the same name.
pub(crate) fn identity_field(items: &[Value]) -> Option<&'static str> {
    ["id", "name"].into_iter().find(|field| {
        let mut seen = HashSet::with_capacity(items.len());
        items.iter().all(|item| {
            item.get(*field)
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty() && id.trim() == id && seen.insert(id))
        })
    })
}

/// A list entry's identity under its list's [`identity_field`].
fn identity(item: &Value, field: Option<&'static str>) -> Option<(&'static str, String)> {
    let field = field?;
    Some((field, item.get(field)?.as_str()?.to_string()))
}

/// The one entry of `items` with this identity: none when two have it (the
/// list it is looked up in may not tell its entries apart).
fn find<'v>(items: &'v [Value], id: &(&'static str, String)) -> Option<&'v Value> {
    find_index(items, id).map(|at| &items[at])
}

fn find_index(items: &[Value], (field, id): &(&'static str, String)) -> Option<usize> {
    unique_at(items, field, id)
}

/// The position of the one entry of `items` whose `field` is `id`.
fn unique_at(items: &[Value], field: &str, id: &str) -> Option<usize> {
    let has = |item: &Value| item.get(field).and_then(Value::as_str) == Some(id);
    let at = items.iter().position(has)?;
    (!items[at + 1..].iter().any(has)).then_some(at)
}

/// The one entry of `items` whose `field` is `id`.
pub(crate) fn entry<'v>(items: &'v [Value], field: &str, id: &str) -> Option<&'v Value> {
    unique_at(items, field, id).map(|at| &items[at])
}

/// [`entry`], to change it.
pub(crate) fn entry_mut<'v>(items: &'v mut [Value], field: &str, id: &str) -> Option<&'v mut Value> {
    let at = unique_at(items, field, id)?;
    Some(&mut items[at])
}

/// The value at `nav` (positions are into the section being built).
fn at<'v>(mut value: &'v Value, nav: &[Step]) -> Option<&'v Value> {
    for step in nav {
        value = match step {
            Step::Key(key) => value.as_table()?.get(key)?,
            Step::Item { index, .. } => value.as_array()?.get(*index)?,
        };
    }
    Some(value)
}

fn at_mut<'v>(mut value: &'v mut Value, nav: &[Step]) -> Option<&'v mut Value> {
    for step in nav {
        value = match step {
            Step::Key(key) => value.as_table_mut()?.get_mut(key)?,
            Step::Item { index, .. } => value.as_array_mut()?.get_mut(*index)?,
        };
    }
    Some(value)
}

fn set(root: &mut Value, nav: &[Step], value: Value) {
    if let Some(slot) = at_mut(root, nav) {
        *slot = value;
    }
}

/// Sets (or, with `None`, removes) `key` of the table at `nav`.
fn put(root: &mut Value, nav: &[Step], key: &str, value: Option<Value>) {
    if let Some(table) = at_mut(root, nav).and_then(Value::as_table_mut) {
        match value {
            Some(value) => table.insert(key.to_string(), value),
            None => table.remove(key),
        };
    }
}

/// Appends to the list at `nav`; returns the new entry's position.
fn push(root: &mut Value, nav: &[Step], value: Value) -> usize {
    at_mut(root, nav)
        .and_then(Value::as_array_mut)
        .map_or(0, |items| {
            items.push(value);
            items.len() - 1
        })
}

fn pop(root: &mut Value, nav: &[Step]) {
    if let Some(items) = at_mut(root, nav).and_then(Value::as_array_mut) {
        items.pop();
    }
}

/// The repaired values a save carries over, from `repairs` of `file`: an
/// entry of a list without identities can't be told apart from its
/// neighbours, so such a list is carried over whole (while it is
/// unchanged), as the file has it.
pub(crate) fn preserved(file: &Table, repairs: &[Repair]) -> Vec<Repair> {
    let mut units: Vec<Repair> = Vec::with_capacity(repairs.len());
    for repair in repairs {
        let anonymous = repair
            .steps
            .iter()
            .position(|step| matches!(step, Step::Item { id: None, .. }));
        let unit = match anonymous {
            Some(list) => {
                let steps = &repair.steps[..list];
                let Some(raw) = lookup(file, steps) else {
                    continue;
                };
                Repair {
                    steps: steps.to_vec(),
                    raw: raw.clone(),
                    removed: false,
                }
            }
            None => repair.clone(),
        };
        if !units.iter().any(|known| known.steps == unit.steps) {
            units.push(unit);
        }
    }
    units
}

/// Writes the file's text of each repaired value ([`preserved`]) back into
/// `out` (the config being saved) where you haven't changed that setting:
/// where `out` still equals `saved`, the config as read from the file.
/// Returns the values it wrote back, which the saved file holds again.
pub(crate) fn restore(out: &mut Table, saved: &Table, units: &[Repair]) -> Vec<Repair> {
    let mut written = Vec::new();
    for unit in units {
        let Some((last, parent)) = unit.steps.split_last() else {
            continue;
        };
        let (raw, removed) = (&unit.raw, unit.removed);
        let before = lookup_table(saved, parent);
        let wrote = match last {
            Step::Key(key) => match table_mut(out, parent) {
                Some(target) if target.get(key) == before.and_then(|table| table.get(key)) => {
                    target.insert(key.clone(), raw.clone());
                    true
                }
                _ => false,
            },
            Step::Item { index, id: Some(id) } => {
                let Some(items) = list_mut(out, parent) else {
                    continue;
                };
                let (field, name) = id;
                let taken = items.iter().any(|item| item.get(*field).and_then(Value::as_str) == Some(name.as_str()));
                match find_index(items, id) {
                    // Left out when read: it goes back where it was, unless
                    // an entry has its identity now.
                    None if removed && !taken => {
                        items.insert((*index).min(items.len()), raw.clone());
                        true
                    }
                    Some(at) if !removed => {
                        let previous = lookup_list(saved, parent).and_then(|list| find(list, id));
                        let unchanged = previous == Some(&items[at]);
                        if unchanged {
                            items[at] = raw.clone();
                        }
                        unchanged
                    }
                    _ => false,
                }
            }
            Step::Item { id: None, .. } => false,
        };
        if wrote {
            written.push(unit.clone());
        }
    }
    written
}

/// The value at `steps` in a table shaped like the file (entries by identity).
fn lookup<'v>(table: &'v Table, steps: &[Step]) -> Option<&'v Value> {
    let (first, rest) = steps.split_first()?;
    let Step::Key(key) = first else {
        return None;
    };
    let mut value = table.get(key)?;
    for step in rest {
        value = match step {
            Step::Key(key) => value.as_table()?.get(key)?,
            Step::Item { id: Some(id), .. } => find(value.as_array()?, id)?,
            Step::Item { id: None, .. } => return None,
        };
    }
    Some(value)
}

fn lookup_table<'v>(table: &'v Table, steps: &[Step]) -> Option<&'v Table> {
    if steps.is_empty() {
        return Some(table);
    }
    lookup(table, steps)?.as_table()
}

fn lookup_list<'v>(table: &'v Table, steps: &[Step]) -> Option<&'v Vec<Value>> {
    lookup(table, steps)?.as_array()
}

/// The table at `steps` in `out`. A table the config being saved doesn't
/// have is never made up: a section only an older version wrote (the
/// single `[bar]`, moved into `[bars]` on load) would come back to life.
fn table_mut<'v>(out: &'v mut Table, steps: &[Step]) -> Option<&'v mut Table> {
    if steps.is_empty() {
        return Some(out);
    }
    let (last, parent) = steps.split_last()?;
    let value = match last {
        Step::Key(key) => table_mut(out, parent)?.get_mut(key)?,
        Step::Item { id: Some(id), .. } => {
            let items = list_mut(out, parent)?;
            let at = find_index(items, id)?;
            &mut items[at]
        }
        Step::Item { id: None, .. } => return None,
    };
    value.as_table_mut()
}

fn list_mut<'v>(out: &'v mut Table, steps: &[Step]) -> Option<&'v mut Vec<Value>> {
    let (Step::Key(key), parent) = steps.split_last()? else {
        return None;
    };
    table_mut(out, parent)?.get_mut(key)?.as_array_mut()
}

/// Most distinct values [`first_report`] remembers; later ones are always
/// reported (a file is never that broken in practice).
const REPORTED_LIMIT: usize = 512;

/// Whether `what` (a setting and its value) is reported for the first time
/// in this process. A value kept in the file is repaired on every read, and
/// the log should say so once.
pub fn first_report(what: &str) -> bool {
    static REPORTED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    what.hash(&mut hasher);
    let key = hasher.finish();
    let mut reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    let reported = reported.get_or_insert_with(HashSet::new);
    if reported.contains(&key) {
        return false;
    }
    if reported.len() < REPORTED_LIMIT {
        reported.insert(key);
    }
    true
}


#[cfg(test)]
mod tests {
    use super::*;

    /// What a newer Mandara might write for a choice this one doesn't have.
    const FUTURE: &str = "from-a-newer-mandara";

    fn path(steps: &[Step]) -> String {
        Repair {
            steps: steps.to_vec(),
            raw: Value::Boolean(true),
            removed: true,
        }
        .path()
    }

    /// Every string in `value`, by path; only the first entry of each list
    /// (its entries share one type).
    fn strings(value: &Value, steps: &mut Vec<Step>, out: &mut Vec<Vec<Step>>) {
        match value {
            Value::Table(table) => {
                for (key, value) in table {
                    steps.push(Step::Key(key.clone()));
                    strings(value, steps, out);
                    steps.pop();
                }
            }
            Value::Array(items) => {
                if let Some(item) = items.first() {
                    steps.push(Step::Item {
                        index: 0,
                        id: identity(item, identity_field(items)),
                    });
                    strings(item, steps, out);
                    steps.pop();
                }
            }
            Value::String(_) => out.push(steps.clone()),
            _ => {}
        }
    }

    /// Every scalar in `value`, by path (lists by position).
    fn scalars(value: &Value, steps: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, Value)>) {
        match value {
            Value::Table(table) => {
                for (key, value) in table {
                    steps.push(Step::Key(key.clone()));
                    scalars(value, steps, out);
                    steps.pop();
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    steps.push(Step::Item { index, id: None });
                    scalars(item, steps, out);
                    steps.pop();
                }
            }
            value => out.push((steps.clone(), value.clone())),
        }
    }

    fn put_at(table: &mut Table, steps: &[Step], value: Value) {
        let (Step::Key(first), rest) = steps.split_first().unwrap() else {
            unreachable!()
        };
        let mut slot = table.get_mut(first).unwrap();
        for step in rest {
            slot = match step {
                Step::Key(key) => slot.as_table_mut().unwrap().get_mut(key).unwrap(),
                Step::Item { index, .. } => &mut slot.as_array_mut().unwrap()[*index],
            };
        }
        *slot = value;
    }

    /// `steps` with list entries by position, the way [`scalars`] names them.
    fn positional(steps: &[Step]) -> Vec<Step> {
        steps
            .iter()
            .map(|step| match step {
                Step::Item { index, .. } => Step::Item {
                    index: *index,
                    id: None,
                },
                key => key.clone(),
            })
            .collect()
    }

    /// A config with entries in its lists, so their enums are covered too.
    fn rich() -> ShellConfig {
        use crate::desktop_widgets::{DesktopWidget, MonitorWidget, WidgetKind};
        let mut config = ShellConfig::default();
        config.desktop.widgets.items.push(DesktopWidget {
            id: "monitor-1".into(),
            kind: WidgetKind::Monitor(MonitorWidget::default()),
            ..Default::default()
        });
        config.compositor.outputs.push(crate::outputs::OutputConfig {
            name: "DP-1".into(),
            scale: Some(1.25),
            ..Default::default()
        });
        config
    }

    /// Property: every enum in the config, set to a value this version
    /// doesn't know, is contained. The file still loads; nothing outside
    /// the setting (or the list entry that holds it) changes; and saving
    /// with the setting untouched writes the newer value back.
    #[test]
    fn every_enum_set_to_an_unknown_value_is_contained_and_kept() {
        let original = crate::profiles::to_table(&rich()).unwrap();
        let mut paths = Vec::new();
        strings(&Value::Table(original.clone()), &mut Vec::new(), &mut paths);
        let mut before = Vec::new();
        scalars(&Value::Table(original.clone()), &mut Vec::new(), &mut before);
        let mut enums = 0;
        for steps in &paths {
            let mut file = original.clone();
            put_at(&mut file, steps, Value::String(FUTURE.into()));
            let text = toml::to_string(&file).unwrap();
            if toml::from_str::<ShellConfig>(&text).is_ok() {
                continue; // Free text: any string reads.
            }
            enums += 1;
            let where_ = path(steps);
            let salvaged = salvage(&text, None).unwrap_or_else(|e| panic!("{where_}: {e}"));
            assert!(!salvaged.repairs.is_empty(), "{where_}: nothing repaired");
            for repair in &salvaged.repairs {
                assert!(
                    steps.starts_with(&repair.steps),
                    "{where_}: repaired {} instead",
                    repair.path()
                );
            }
            // Outside the repaired setting (and a list whose entries moved up),
            // every value reads as the file has it.
            let after = crate::profiles::to_table(&salvaged.config).unwrap();
            let mut read = Vec::new();
            scalars(&Value::Table(after.clone()), &mut Vec::new(), &mut read);
            for repair in &salvaged.repairs {
                let unit = positional(&repair.steps);
                let unit = match unit.iter().rposition(|step| matches!(step, Step::Item { .. })) {
                    Some(list) if repair.removed => unit[..list].to_vec(),
                    _ => unit,
                };
                for (at, value) in &before {
                    if at.starts_with(&unit) || at == &positional(steps) {
                        continue;
                    }
                    let now = read.iter().find(|(other, _)| other == at).map(|(_, v)| v);
                    assert_eq!(now, Some(value), "{where_}: {} changed", path(at));
                }
            }
            // Saved untouched, the newer value is written back.
            let mut out = after.clone();
            restore(&mut out, &after, &preserved(&file, &salvaged.repairs));
            assert_eq!(out, file, "{where_}: not written back as it was");
        }
        assert!(enums >= 150, "only {enums} enum settings were found");
    }

    #[test]
    fn a_bad_value_deep_in_a_list_entry_is_contained_to_that_value() {
        let text = format!(
            "[bars]\norder = [\"main\"]\n[bars.main]\nheight = 37.0\nlayout = \"{FUTURE}\"\n\
             [[desktop.widgets.items]]\nid = \"clock-1\"\nkind = \"clock\"\n\
             [desktop.widgets.items.place]\nanchor = \"{FUTURE}\"\nx = 0.25\n\
             [[desktop.widgets.items]]\nid = \"future-1\"\nkind = \"{FUTURE}\"\n\
             [[desktop.widgets.items]]\nid = \"monitor-1\"\nkind = \"monitor\"\n"
        );
        let salvaged = salvage(&text, None).unwrap();
        let paths: Vec<String> = salvaged.repairs.iter().map(Repair::path).collect();
        assert_eq!(
            paths,
            [
                "bars.main.layout",
                "desktop.widgets.items[clock-1].place.anchor",
                "desktop.widgets.items[future-1]",
            ]
        );
        let config = salvaged.config;
        assert_eq!(config.bars.bars["main"].height, 37.0);
        let ids: Vec<&str> = config
            .desktop
            .widgets
            .items
            .iter()
            .map(|widget| widget.id.as_str())
            .collect();
        assert_eq!(ids, ["clock-1", "monitor-1"], "only the unknown kind is left out");
        assert_eq!(config.desktop.widgets.items[0].place.x, 0.25);
    }

    /// At start nothing is in use to fall back on, and a widget can't be
    /// built up from nothing (its kind tag is needed first): two unknown
    /// values in one widget still each go back alone, and the widget stays.
    #[test]
    fn two_unknown_values_in_one_tagged_entry_are_each_contained() {
        let text = format!(
            "[[desktop.widgets.items]]\nid = \"monitor-1\"\nkind = \"monitor\"\n\
             [desktop.widgets.items.place]\nanchor = \"{FUTURE}\"\nx = 0.25\n\
             [desktop.widgets.items.look]\nplate = \"{FUTURE}\"\n"
        );
        let salvaged = salvage(&text, None).unwrap();
        let paths: Vec<String> = salvaged.repairs.iter().map(Repair::path).collect();
        assert_eq!(
            paths,
            [
                "desktop.widgets.items[monitor-1].look.plate",
                "desktop.widgets.items[monitor-1].place.anchor",
            ]
        );
        let items = &salvaged.config.desktop.widgets.items;
        assert_eq!(items.len(), 1, "the widget stays");
        assert_eq!(items[0].id, "monitor-1");
        assert_eq!(items[0].place.x, 0.25);
        assert!(matches!(
            items[0].kind,
            crate::desktop_widgets::WidgetKind::Monitor(_)
        ));
    }

    #[test]
    fn a_repaired_value_keeps_the_value_in_use() {
        let mut base = ShellConfig::default();
        base.bars.bars.get_mut("main").unwrap().layout = crate::BarLayout::default();
        let in_use = crate::profiles::to_table(&base).unwrap()["bars"]["main"]["layout"].clone();
        let text = format!("[bars.main]\nheight = 41.0\nlayout = \"{FUTURE}\"\n");
        let salvaged = salvage(&text, Some(&base)).unwrap();
        assert_eq!(salvaged.repairs.len(), 1);
        assert!(!salvaged.repairs[0].removed, "the value in use took its place");
        let read = crate::profiles::to_table(&salvaged.config).unwrap();
        assert_eq!(read["bars"]["main"]["layout"], in_use);
        assert_eq!(salvaged.config.bars.bars["main"].height, 41.0);
    }

    #[test]
    fn a_changed_setting_wins_over_the_newer_value() {
        let text = format!("[bars.main]\nlayout = \"{FUTURE}\"\n[[desktop.widgets.items]]\nid = \"future-1\"\nkind = \"{FUTURE}\"\n");
        let file: Table = toml::from_str(&text).unwrap();
        let salvaged = salvage(&text, None).unwrap();
        let saved = crate::profiles::to_table(&salvaged.config).unwrap();
        let mut edited = salvaged.config.clone();
        edited.bars.bars.get_mut("main").unwrap().height = 45.0;
        edited.desktop.widgets.items.clear();
        let mut changed = crate::profiles::to_table(&edited).unwrap();
        let picked = changed["bars"]["main"]["layout"].clone();
        put_at(&mut changed, &[Step::Key("bars".into()), Step::Key("main".into()), Step::Key("layout".into())], Value::String("x".into()));
        let mut out = changed.clone();
        restore(&mut out, &saved, &preserved(&file, &salvaged.repairs));
        assert_eq!(out["bars"]["main"]["layout"].as_str(), Some("x"), "your own pick stays");
        assert_ne!(picked.as_str(), Some("x"));
        // An entry this version left out goes back where it was.
        let items = out["desktop"]["widgets"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"].as_str(), Some("future-1"));
    }

    /// Entries that share a name, or a list where only some entries have
    /// one, can't be told apart by name: the list is carried over whole, so
    /// saving untouched writes each newer value back into its own entry and
    /// keeps every one of them.
    #[test]
    fn a_list_whose_names_dont_tell_entries_apart_is_kept_whole() {
        for (what, second) in [("a shared name", "dim"), ("an entry without a name", "")] {
            let text = format!(
                "[[idle.behaviors]]\nname = \"dim\"\npower = \"ac\"\ntimeout_s = 60\n\
                 [[idle.behaviors]]\nname = \"{second}\"\npower = \"{FUTURE}\"\ntimeout_s = 300\n\
                 [[idle.behaviors]]\nname = \"lock\"\npower = \"{FUTURE}\"\ntimeout_s = 600\n"
            );
            let file: Table = toml::from_str(&text).unwrap();
            let salvaged = salvage(&text, None).unwrap();
            let paths: Vec<String> = salvaged.repairs.iter().map(Repair::path).collect();
            assert_eq!(paths, ["idle.behaviors[1].power", "idle.behaviors[2].power"], "{what}");
            let behaviors = &salvaged.config.idle.behaviors;
            assert_eq!(behaviors.len(), 3, "{what}");
            assert_eq!(behaviors[0].power, crate::power::PowerSource::Ac, "{what}");
            let after = crate::profiles::to_table(&salvaged.config).unwrap();
            let mut out = after.clone();
            restore(&mut out, &after, &preserved(&file, &salvaged.repairs));
            assert_eq!(
                out["idle"]["behaviors"], file["idle"]["behaviors"],
                "{what}: not written back as it was"
            );
        }
    }

    /// The config in use has two behaviours named `dim`; the file has one,
    /// with a power source this version can't read. Neither of the two in
    /// use is its own, so it takes the default, and the file keeps its value.
    #[test]
    fn a_value_is_never_taken_from_an_entry_whose_name_is_shared() {
        use crate::power::PowerSource;
        let text = format!("[[idle.behaviors]]\nname = \"dim\"\npower = \"{FUTURE}\"\ntimeout_s = 300\n");
        let mut base = ShellConfig::default();
        let dim = |power, timeout_s| crate::power::IdleBehavior {
            name: "dim".into(),
            power,
            timeout_s,
            ..Default::default()
        };
        base.idle.behaviors = vec![dim(PowerSource::Ac, 60), dim(PowerSource::Battery, 300)];
        let salvaged = salvage(&text, Some(&base)).unwrap();
        assert_eq!(salvaged.repairs.len(), 1);
        assert!(salvaged.repairs[0].removed, "nothing in use took its place");
        let behaviors = &salvaged.config.idle.behaviors;
        assert_eq!(behaviors.len(), 1);
        assert_eq!((behaviors[0].power, behaviors[0].timeout_s), (PowerSource::default(), 300));
        // Unique in use, the value in use is taken as before.
        base.idle.behaviors.truncate(1);
        let salvaged = salvage(&text, Some(&base)).unwrap();
        assert_eq!(salvaged.config.idle.behaviors[0].power, PowerSource::Ac);
    }

    /// A wallpaper theme needs its kind, picture and variant together; only
    /// its seed is unreadable, so only the seed goes back to its default.
    #[test]
    fn a_wallpaper_theme_with_an_unreadable_seed_keeps_its_picture() {
        let text = "[theme.source]\nkind = \"wallpaper\"\npath = \"/w/dunes.jpg\"\nvariant = \"vibrant\"\nseed = \"later\"\n";
        let salvaged = salvage(text, None).unwrap();
        let paths: Vec<String> = salvaged.repairs.iter().map(Repair::path).collect();
        assert_eq!(paths, ["theme.source.seed"]);
        match &salvaged.config.theme.source {
            mandara_theme::ThemeSource::Wallpaper { path, seed, .. } => {
                assert_eq!((path.to_str(), *seed), (Some("/w/dunes.jpg"), 0));
            }
            other => panic!("the wallpaper theme was dropped: {other:?}"),
        }
    }

    /// An entry that never reads costs about one trial per key once it has
    /// many: no pairs, no every-key-but-one.
    #[test]
    fn the_trials_for_an_entry_that_never_reads_are_bounded() {
        assert_eq!(skeletons(4).count(), 1 + 4 + 6 + 4);
        assert_eq!(skeletons(3).count(), 1 + 3 + 3, "all but one are the pairs");
        assert_eq!(skeletons(PAIRED_KEYS).count(), 1 + PAIRED_KEYS + PAIRED_KEYS * (PAIRED_KEYS - 1) / 2 + PAIRED_KEYS);
        assert_eq!(skeletons(1000).count(), 1 + 1000);
        let keys: usize = skeletons(1000).map(|picked| picked.len()).sum();
        assert_eq!(keys, 1000, "each key alone, once");
    }

    /// A widget whose id loading changes (` clock-1 ` is trimmed) has no
    /// identity a save could find again: its list is carried over whole, so
    /// its unreadable anchor is written back while the list is unchanged.
    #[test]
    fn a_padded_id_carries_its_list_over_whole() {
        let text = format!(
            "[[desktop.widgets.items]]\nid = \" clock-1 \"\nkind = \"clock\"\n\
             [desktop.widgets.items.place]\nanchor = \"{FUTURE}\"\nx = 0.25\n"
        );
        let file: Table = toml::from_str(&text).unwrap();
        let salvaged = salvage(&text, None).unwrap();
        assert_eq!(salvaged.repairs.iter().map(Repair::path).collect::<Vec<_>>(), ["desktop.widgets.items[0].place.anchor"]);
        let mut config = salvaged.config.clone();
        crate::desktop_widgets::migrate(&mut config);
        let saved = crate::profiles::to_table(&config).unwrap();
        let mut out = saved.clone();
        restore(&mut out, &saved, &preserved(&file, &salvaged.repairs));
        assert_eq!(out["desktop"]["widgets"]["items"], file["desktop"]["widgets"]["items"], "written back as it was");
    }

    #[test]
    fn repairs_are_reported_once() {
        let what = format!("{FUTURE}-report-test");
        assert!(first_report(&what));
        assert!(!first_report(&what));
    }
}
