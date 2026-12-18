//! Marks every switch-off, so a process that reads the config later still
//! sees one it missed.
//!
//! Studio runs apart from the shell and learns of a switch made from the
//! terminal (`mandara msg plugins disable …`) only when it next reads the
//! config. A plugin switched off and straight back on before that read
//! looks on both times; its mark in `plugins.switch_offs` has still moved,
//! so Studio lets go of the page state the switch-off was meant to end.
//!
//! The mark is kept by [`crate::ConfigStore::update`], the one place every
//! edit goes through (the plugin lifecycle, Studio's own edits and the
//! edits it forwards to the shell), so whoever switches a plugin off never
//! has to remember it. Marks only grow, one small integer per plugin ever
//! switched off.
//!
//! A mark is the time of the switch-off, in microseconds since the Unix
//! epoch (or one more than the mark before, if that is later), not a
//! running count: two programs that switch the same plugin off and on
//! without seeing each other's edit still leave different marks, the later
//! one higher, so whoever saw the first sees the second. An edit that
//! carries a mark (Studio's, forwarded to the shell) keeps it, so the same
//! switch-off is never marked twice.

use crate::PluginsConfig;

/// The highest mark: TOML integers are signed, so a mark never passes
/// `i64::MAX`, and one that reaches it stays there.
const FULL: u64 = i64::MAX as u64;

fn off(plugins: &PluginsConfig, id: &str) -> bool {
    plugins.disabled.iter().any(|d| d == id) || plugins.is_removed(id)
}

/// Microseconds since the Unix epoch (0 before it).
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(FULL))
}

/// Brings `after`'s marks forward from `before`: an edit never lowers one
/// (a stale or replayed edit can't hide a switch-off), and each plugin that
/// `after` lists as off and `before` didn't gets a new, higher mark. An
/// edit that already marked it (Studio's, forwarded to the shell) keeps
/// its mark instead of getting another.
pub(crate) fn reconcile(before: &PluginsConfig, after: &mut PluginsConfig) {
    reconcile_at(before, after, now);
}

/// [`reconcile`], reading the time from `clock` (only for a switch-off).
fn reconcile_at(before: &PluginsConfig, after: &mut PluginsConfig, clock: impl Fn() -> u64) {
    // Most edits (a slider, a colour) touch none of this: no work, no
    // allocation.
    if before.disabled == after.disabled && before.removed == after.removed && before.switch_offs == after.switch_offs {
        return;
    }
    for (id, &mark) in &before.switch_offs {
        raise(after, id, mark);
    }
    for i in 0..after.disabled.len() + after.removed.len() {
        let id = if i < after.disabled.len() { &after.disabled[i] } else { &after.removed[i - after.disabled.len()] };
        let then = before.switch_offs(id);
        if off(before, id) || after.switch_offs(id) > then {
            continue;
        }
        let (id, mark) = (id.clone(), then.saturating_add(1).max(clock()).min(FULL));
        raise(after, &id, mark);
    }
}

/// Raises `merged`'s marks to at least `disk`'s: local edits replayed onto
/// a newer file (a reload, or a save or read finishing) can't lower a mark
/// another writer raised meanwhile, so a reader still sees its switch-off.
/// Nothing is copied unless a mark is raised.
pub(crate) fn keep_greater(disk: &PluginsConfig, merged: &mut std::sync::Arc<crate::ShellConfig>) {
    if disk.switch_offs.iter().any(|(id, &mark)| merged.plugins.switch_offs(id) < mark) {
        let plugins = &mut std::sync::Arc::make_mut(merged).plugins;
        for (id, &mark) in &disk.switch_offs {
            raise(plugins, id, mark);
        }
    }
}

/// Plugin `id` as a config file holds it right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnDisk {
    /// Switched off or removed.
    pub off: bool,
    /// Its latest switch-off mark (`plugins.switch_offs`).
    pub switch_offs: u64,
}

/// A config file larger than this can't be Mandara's.
const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;

/// Reads plugin `id`'s switch from the config file at `path`, for a writer
/// that can't ask a shell (one older than the plugin reports nothing, yet
/// may still have switched it off). Only `[plugins]`'s `disabled`,
/// `removed` and `switch_offs` are looked at, so a value elsewhere this
/// version can't read doesn't matter. No file means the defaults: on,
/// never switched off.
pub fn on_disk(path: &std::path::Path, id: &str) -> anyhow::Result<OnDisk> {
    let text = match crate::store::read_to_string_capped(path, MAX_CONFIG_BYTES) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(OnDisk { off: false, switch_offs: 0 }),
        Err(error) => return Err(error.into()),
    };
    let doc: toml::Table = toml::from_str(&text)?;
    let plugins = doc.get("plugins").and_then(toml::Value::as_table);
    let listed = |key: &str| plugins.and_then(|p| p.get(key)).and_then(toml::Value::as_array).is_some_and(|list| list.iter().any(|v| v.as_str() == Some(id)));
    let switch_offs = plugins
        .and_then(|p| p.get("switch_offs"))
        .and_then(toml::Value::as_table)
        .and_then(|marks| marks.get(id))
        .and_then(toml::Value::as_integer)
        .map_or(0, |n| u64::try_from(n).unwrap_or(0));
    Ok(OnDisk { off: listed("disabled") || listed("removed"), switch_offs })
}

/// Raises `id`'s mark in `after` to at least `mark`.
fn raise(after: &mut PluginsConfig, id: &str, mark: u64) {
    match after.switch_offs.get_mut(id) {
        Some(next) => *next = (*next).max(mark),
        None => {
            after.switch_offs.insert(id.to_owned(), mark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An edit at time 0: each switch-off marks one more than the last,
    /// like a count.
    fn edit(before: &PluginsConfig, f: impl FnOnce(&mut PluginsConfig)) -> PluginsConfig {
        edit_at(before, 0, f)
    }

    fn edit_at(before: &PluginsConfig, time: u64, f: impl FnOnce(&mut PluginsConfig)) -> PluginsConfig {
        let mut after = before.clone();
        f(&mut after);
        reconcile_at(before, &mut after, || time);
        after
    }

    /// Off and straight back on at `time`.
    fn cycle_at(before: &PluginsConfig, id: &str, time: u64) -> PluginsConfig {
        let off = edit_at(before, time, |p| p.disabled.push(id.into()));
        edit_at(&off, time, |p| p.disabled.retain(|d| d != id))
    }

    /// Two programs switch the same plugin off and on from the same mark,
    /// neither seeing the other's edit: their marks differ, and the merge
    /// keeps the later, so whoever saw the earlier sees the later.
    #[test]
    fn switch_offs_two_programs_make_unseen_by_each_other_stay_apart() {
        let base = edit(&PluginsConfig::default(), |p| p.enabled.push("weather".into()));
        let studio = cycle_at(&cycle_at(&base, "performance", 150), "maintenance", 100);
        let shell = cycle_at(&cycle_at(&base, "performance", 50), "maintenance", 200);
        assert_ne!(studio.switch_offs("maintenance"), shell.switch_offs("maintenance"), "no count shared by two switch-offs");
        // Studio reads the shell's file: the mark moves past the one it
        // saw, and Studio's own later mark stays.
        let mut merged = std::sync::Arc::new(crate::ShellConfig::default());
        std::sync::Arc::make_mut(&mut merged).plugins = studio.clone();
        keep_greater(&shell, &mut merged);
        assert!(merged.plugins.switch_offs("maintenance") > studio.switch_offs("maintenance"));
        assert_eq!(merged.plugins.switch_offs("performance"), 150);
        // A shell that hadn't switched it takes Studio's forwarded edits
        // later: the same switch-off keeps Studio's mark.
        let off = edit_at(&base, 100, |p| p.disabled.push("maintenance".into()));
        let taken = edit_at(&base, 300, |p| *p = off.clone());
        assert_eq!(taken.switch_offs("maintenance"), 100, "marked once");
        assert_eq!(edit_at(&taken, 400, |p| *p = studio.clone()).switch_offs("maintenance"), 100);
        // A clock behind the last mark still moves it on.
        assert_eq!(cycle_at(&shell, "maintenance", 5).switch_offs("maintenance"), 201);
    }

    /// What a writer reads when no shell answers for the plugin: the file's
    /// own switch and mark, whatever else the file holds.
    #[test]
    fn the_switch_on_disk_is_read_from_the_plugins_table_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(on_disk(&path, "shortcuts").unwrap(), OnDisk { off: false, switch_offs: 0 }, "no file: the defaults");
        std::fs::write(&path, "[bar]\nheight = \"not a number\"\n[plugins]\ndisabled = [\"weather\"]\n").unwrap();
        assert_eq!(on_disk(&path, "shortcuts").unwrap(), OnDisk { off: false, switch_offs: 0 });
        std::fs::write(&path, "[plugins]\ndisabled = [\"shortcuts\"]\n[plugins.switch_offs]\nshortcuts = 3\n").unwrap();
        assert_eq!(on_disk(&path, "shortcuts").unwrap(), OnDisk { off: true, switch_offs: 3 });
        std::fs::write(&path, "[plugins]\nremoved = [\"shortcuts\"]\n").unwrap();
        assert!(on_disk(&path, "shortcuts").unwrap().off, "removed counts as off");
        // The file the store itself writes reads back the same.
        std::fs::remove_file(&path).unwrap();
        let mut store = crate::ConfigStore::open(path.clone()).unwrap();
        store.update(|c| c.plugins.disabled.push("shortcuts".into()));
        store.update(|c| c.plugins.disabled.clear());
        store.flush().unwrap();
        let mark = store.get().plugins.switch_offs("shortcuts");
        assert!(mark > 0);
        assert_eq!(on_disk(&path, "shortcuts").unwrap(), OnDisk { off: false, switch_offs: mark });
        std::fs::write(&path, "not = [toml").unwrap();
        assert!(on_disk(&path, "shortcuts").is_err(), "unreadable: no guess");
    }

    #[test]
    fn every_switch_off_counts_once_even_when_switched_straight_back_on() {
        let on = PluginsConfig::default();
        assert_eq!(on.switch_offs("maintenance"), 0);
        let off = edit(&on, |p| p.disabled.push("maintenance".into()));
        assert_eq!(off.switch_offs("maintenance"), 1);
        let back = edit(&off, |p| p.disabled.clear());
        // On at both ends, yet a reader comparing counts sees the off.
        assert_eq!(back.switch_offs("maintenance"), 1);
        assert_ne!(on.switch_offs("maintenance"), back.switch_offs("maintenance"));
        // Staying off, or an unrelated edit, counts nothing more.
        let still = edit(&off, |p| p.enabled.push("weather".into()));
        assert_eq!(still.switch_offs("maintenance"), 1);
        // Removing counts like switching off; removing what is already off doesn't.
        let removed = edit(&back, |p| {
            p.disabled.push("maintenance".into());
            p.removed.push("maintenance".into());
        });
        assert_eq!(removed.switch_offs("maintenance"), 2);
        assert_eq!(edit(&off, |p| p.removed.push("maintenance".into())).switch_offs("maintenance"), 1);
        assert_eq!(removed.switch_offs("weather"), 0, "other plugins keep no count");
    }

    #[test]
    fn a_forwarded_or_stale_edit_neither_counts_twice_nor_rewinds() {
        let on = PluginsConfig::default();
        // Studio counted its own switch-off; the shell applying the same
        // edit keeps that count instead of adding another.
        let studio = edit_at(&on, 100, |p| p.disabled.push("performance".into()));
        assert_eq!(edit_at(&on, 200, |p| *p = studio.clone()).switch_offs("performance"), 100);
        // An edit built from an older snapshot can't lower a count.
        let mut shell = studio.clone();
        shell.switch_offs.insert("performance".into(), 7);
        assert_eq!(edit(&shell, |p| *p = on.clone()).switch_offs("performance"), 7);
    }

    #[test]
    fn the_store_counts_a_terminal_off_and_on_and_profiles_keep_the_count() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        let seen = store.get().plugins.switch_offs("maintenance");
        store.update(|c| c.plugins.disabled.push("maintenance".into()));
        store.update(|c| c.plugins.disabled.retain(|d| d != "maintenance"));
        assert_ne!(store.get().plugins.switch_offs("maintenance"), seen, "the off survives the on after it");
        // Applying a profile or importing settings keeps this machine's count.
        let mut imported = crate::ShellConfig::default();
        crate::profiles::keep_plugin_authority(&mut imported, store.get());
        assert_eq!(imported.plugins.switch_offs, store.get().plugins.switch_offs);
    }

    #[test]
    fn older_files_load_without_counts_and_counts_round_trip() {
        let old: PluginsConfig = toml::from_str("enabled = []\ndisabled = ['clock']\n").unwrap();
        assert!(old.switch_offs.is_empty());
        assert!(!toml::to_string(&PluginsConfig::default()).unwrap().contains("switch_offs"), "nothing written until a switch-off");
        let off = edit(&PluginsConfig::default(), |p| p.disabled.push("clock".into()));
        let text = toml::to_string(&off).unwrap();
        assert_eq!(toml::from_str::<PluginsConfig>(&text).unwrap().switch_offs("clock"), 1);
        let mut full = off.clone();
        full.switch_offs.insert("clock".into(), FULL);
        let back = edit(&full, |p| p.disabled.clear());
        assert_eq!(edit(&back, |p| p.disabled.push("clock".into())).switch_offs("clock"), FULL, "a full mark stays full, never wraps");
        assert_eq!(cycle_at(&back, "clock", u64::MAX).switch_offs("clock"), FULL, "a mark TOML can always write");
    }
}
