//! Named settings profiles, export / import and redaction.
//!
//! A profile is a TOML file in `~/.config/mandara/profiles/` holding a
//! snapshot of some config paths. A **look** profile carries only the
//! appearance (theme, bar, motion, typography, wallpaper, sidebar, window
//! look) so switching "Work" ↔ "Night" never touches plugins, keybinds or
//! accounts; a **full** profile carries everything. Applying a profile
//! replaces exactly the paths it lists — a path the profile lists but whose
//! value is unset (an optional value) is unset again.
//!
//! Exports are a whole `config.toml` (optionally only the values that
//! differ from the defaults), with a privacy note for sensitive keys.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::ShellConfig;

/// What a profile snapshots.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfileScope {
    /// The bar and its side bars, without the theme or desktop widgets.
    Bar,
    /// Appearance only.
    #[default]
    Look,
    /// The whole config.
    Full,
}

/// Config paths of a [`ProfileScope::Look`] profile (dotted).
pub const LOOK_PATHS: &[&str] = &[
    "theme",
    "appearance",
    "bar",
    "motion",
    "typography",
    "wallpaper",
    "sidebar",
    "compositor.look",
    "compositor.border_width",
];

impl ProfileScope {
    pub fn paths(self) -> Vec<String> {
        match self {
            ProfileScope::Bar => ["bars", "side_bars"].map(str::to_string).to_vec(),
            ProfileScope::Look => LOOK_PATHS.iter().map(|p| p.to_string()).collect(),
            ProfileScope::Full => Vec::new(),
        }
    }
}

/// Older profiles carry the single `bar` table. It now lives at
/// `bars.<primary>`; reading an old profile and writing a new one both go
/// through this translation.
pub(crate) fn bar_path(cfg: &ShellConfig, path: &str) -> String {
    let id = cfg.bars.primary_id().unwrap_or(crate::bars::PRIMARY_ID);
    if path == "bar" {
        format!("bars.{id}")
    } else if let Some(rest) = path.strip_prefix("bar.") {
        format!("bars.{id}.{rest}")
    } else {
        path.to_string()
    }
}

/// The inverse of [`bar_path`]: the primary bar's own paths are stored as
/// `bar` (the portable name older profiles and Looks used), so a snapshot
/// follows the primary bar when another bar takes its place.
fn portable_bar_path(cfg: &ShellConfig, path: &str) -> String {
    let id = cfg.bars.primary_id().unwrap_or(crate::bars::PRIMARY_ID);
    if path == format!("bars.{id}") {
        "bar".to_string()
    } else if let Some(rest) = path.strip_prefix(&format!("bars.{id}.")) {
        format!("bar.{rest}")
    } else {
        path.to_string()
    }
}

/// A saved profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub scope: ProfileScope,
    /// `YYYY-MM-DD HH:MM`, local time.
    #[serde(default)]
    pub saved: String,
    /// Dotted paths this profile replaces (empty for a full profile).
    #[serde(default)]
    pub paths: Vec<String>,
    /// The values (a config subset, or the whole config).
    #[serde(default)]
    pub config: Table,
}

pub fn profiles_dir() -> PathBuf {
    crate::paths::config_dir().join("profiles")
}

/// A file-name-safe slug (`Night mode` → `night-mode`).
pub fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                '-'
            }
        })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() { "profile".into() } else { s }
}

pub(crate) fn to_table(cfg: &ShellConfig) -> Result<Table> {
    Table::try_from(cfg).context("serializing the config")
}

pub(crate) fn get_path<'a>(t: &'a Table, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut cur = t.get(parts.next()?)?;
    for p in parts {
        cur = cur.as_table()?.get(p)?;
    }
    Some(cur)
}

/// [`get_path`] for other crates (a value at a dotted path).
pub fn get_path_pub<'a>(t: &'a Table, path: &str) -> Option<&'a Value> {
    get_path(t, path)
}

pub(crate) fn set_path(t: &mut Table, path: &str, value: Option<Value>) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut cur = t;
    for p in &parts[..parts.len() - 1] {
        let next = cur
            .entry(p.to_string())
            .or_insert_with(|| Value::Table(Table::new()));
        let Some(table) = next.as_table_mut() else {
            return;
        };
        cur = table;
    }
    let last = parts[parts.len() - 1];
    match value {
        Some(v) => {
            cur.insert(last.into(), v);
        }
        None => {
            cur.remove(last);
        }
    }
}

/// Snapshots `cfg` as a profile.
pub fn snapshot(
    cfg: &ShellConfig,
    name: &str,
    description: &str,
    scope: ProfileScope,
    saved: &str,
) -> Result<Profile> {
    let full = to_table(cfg)?;
    let paths = scope.paths();
    let config = if paths.is_empty() {
        full
    } else {
        let mut sub = Table::new();
        for p in &paths {
            let target = bar_path(cfg, p);
            let portable = portable_bar_path(cfg, &target);
            set_path(&mut sub, &portable, get_path(&full, &target).cloned());
        }
        sub
    };
    // Old names (`bar`) are stored under the portable path, so a profile
    // follows the primary bar when another bar takes its place.
    let stored: Vec<String> = paths
        .iter()
        .map(|p| portable_bar_path(cfg, &bar_path(cfg, p)))
        .collect();
    Ok(Profile {
        name: name.trim().to_string(),
        description: description.trim().to_string(),
        scope,
        saved: saved.into(),
        paths: stored,
        config,
    })
}

/// Snapshots exactly `paths` of `cfg` (dotted, e.g. `dock.media_chip`) as a
/// look profile: applying it later restores those values and nothing else.
pub fn snapshot_paths(
    cfg: &ShellConfig,
    name: &str,
    description: &str,
    paths: &[&str],
    saved: &str,
) -> Result<Profile> {
    let full = to_table(cfg)?;
    let mut sub = Table::new();
    let mut stored = Vec::with_capacity(paths.len());
    for p in paths {
        let target = bar_path(cfg, p);
        let portable = portable_bar_path(cfg, &target);
        set_path(&mut sub, &portable, get_path(&full, &target).cloned());
        stored.push(portable);
    }
    Ok(Profile {
        name: name.trim().to_string(),
        description: description.trim().to_string(),
        scope: ProfileScope::Look,
        saved: saved.into(),
        paths: stored,
        config: sub,
    })
}

/// What a plugin may do, and whether it is on, off or removed, is decided
/// by the person (at the grant prompt, the switch, Remove and Restore),
/// never by a file: `next` takes `current`'s grants, its enabled / disabled
/// lists, its switch-off counts and its removed plugins with where each sat,
/// whatever a profile or an imported settings file said about them. (`ConfigStore::update`
/// accepts any grant of a plugin that had none.)
///
/// A removed plugin stays out of every layout, so `next`'s bar and sidebar
/// lists drop the ones `current` removed. Where `current` remembers no
/// place for one, the place `next` gave it is remembered instead, so
/// restoring puts it back where the applied settings wanted it. A plugin
/// `next` lists as removed that `current` doesn't goes back to the place
/// `next` remembers for it, so it never ends up on but nowhere.
///
/// The font library's agreement to go online and the servers added to it
/// are the person's own word too, so `next` keeps `current`'s: a shared
/// file can't open a connection or name a server to ask.
pub fn keep_plugin_authority(next: &mut ShellConfig, current: &ShellConfig) {
    next.font_library = current.font_library.clone();
    let live = &current.plugins;
    next.plugins.grants = live.grants.clone();
    next.plugins.enabled = live.enabled.clone();
    next.plugins.disabled = live.disabled.clone();
    next.plugins.switch_offs = live.switch_offs.clone();
    let mut theirs = std::mem::take(&mut next.plugins.removed_places);
    for id in std::mem::take(&mut next.plugins.removed).iter().filter(|id| !live.is_removed(id)) {
        if let Some(place) = theirs.remove(id)
            && next.plugin_places(id).is_empty()
        {
            next.put_plugin_places(id, &place);
        }
    }
    let mut places = live.removed_places.clone();
    for id in &live.removed {
        let found = next.take_plugin_places(id);
        if places.contains_key(id) {
            continue;
        }
        let found = if found.is_empty() {
            theirs.remove(id).unwrap_or_default()
        } else {
            found
        };
        if !found.is_empty() {
            places.insert(id.clone(), found);
        }
    }
    next.plugins.removed = live.removed.clone();
    next.plugins.removed_places = places;
}

/// `cfg` with `profile` applied. Plugin permissions and which plugins are
/// switched on, off or removed stay as they are in `cfg`.
pub fn apply(cfg: &ShellConfig, profile: &Profile) -> Result<ShellConfig> {
    let mut next: ShellConfig = if profile.paths.is_empty() {
        Value::Table(profile.config.clone())
            .try_into()
            .context("the profile is not a valid config")?
    } else {
        let mut table = to_table(cfg)?;
        for p in &profile.paths {
            let target = bar_path(cfg, p);
            set_path(&mut table, &target, get_path(&profile.config, p).cloned());
        }
        // One from before the levels of contrast holds only the switch.
        if profile.paths.iter().any(|p| p == crate::user_looks::CONTRAST_SWITCH) {
            crate::user_looks::contrast_from_switch(&profile.config, &mut table);
        }
        Value::Table(table)
            .try_into()
            .context("the profile doesn't fit this version's config")?
    };
    next.migrate_legacy();
    crate::upgrade::upgrade_look_font(&mut next, crate::user_looks::find);
    crate::upgrade::upgrade_look_id(&mut next, crate::user_looks::renamed);
    crate::widget_text::upgrade(&mut next);
    // What you put away in the galleries is your choice, not the profile's.
    next.looks.hidden.clone_from(&cfg.looks.hidden);
    next.looks.hidden_themes.clone_from(&cfg.looks.hidden_themes);
    keep_plugin_authority(&mut next, cfg);
    Ok(next)
}

/// Largest profile file read (1 MiB; a full config is a few tens of KiB).
const PROFILE_MAX_BYTES: u64 = 1 << 20;

fn read_profile(path: &Path) -> Option<Profile> {
    toml::from_str::<Profile>(&crate::store::read_to_string_capped(path, PROFILE_MAX_BYTES).ok()?)
        .ok()
}

/// Saves `profile` as `<slug>.toml`. A profile of the same name is replaced
/// in the file it came from; a different profile whose name happens to share
/// the slug (`Night mode` / `night-mode`) is never overwritten.
pub fn save_in(dir: &Path, profile: &Profile) -> Result<PathBuf> {
    let name = profile.name.trim();
    if name.is_empty() {
        bail!("a profile needs a name");
    }
    std::fs::create_dir_all(dir)?;
    let path = match entries_in(dir)
        .into_iter()
        .find(|(_, p)| p.name.trim().eq_ignore_ascii_case(name))
    {
        Some((path, _)) => path,
        None => {
            let path = dir.join(format!("{}.toml", slug(name)));
            if let Some(other) = read_profile(&path) {
                bail!(
                    "{path:?} already holds the profile {:?}; pick another name",
                    other.name
                );
            }
            path
        }
    };
    let text = toml::to_string_pretty(profile).context("serializing the profile")?;
    crate::store::write_atomic(&path, text.as_bytes())?;
    Ok(path)
}

/// Every readable profile with the file it was loaded from, by name.
fn entries_in(dir: &Path) -> Vec<(PathBuf, Profile)> {
    let mut out: Vec<(PathBuf, Profile)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .filter_map(|p| read_profile(&p).map(|profile| (p, profile)))
        .collect();
    out.sort_by_key(|(path, p)| (p.name.to_lowercase(), path.clone()));
    out
}

fn find_entry(dir: &Path, name: &str) -> Option<(PathBuf, Profile)> {
    let want = slug(name);
    let mut entries = entries_in(dir);
    // The exact name wins over a profile that merely shares its slug.
    let at = entries
        .iter()
        .position(|(_, p)| p.name.trim().eq_ignore_ascii_case(name.trim()))
        .or_else(|| entries.iter().position(|(_, p)| slug(&p.name) == want))?;
    Some(entries.swap_remove(at))
}

pub fn list_in(dir: &Path) -> Vec<Profile> {
    entries_in(dir).into_iter().map(|(_, p)| p).collect()
}

/// The profile named `name` (case-insensitive, or its slug).
pub fn find_in(dir: &Path, name: &str) -> Option<Profile> {
    find_entry(dir, name).map(|(_, p)| p)
}

/// Deletes the file the profile was loaded from, whatever it is called.
pub fn delete_in(dir: &Path, name: &str) -> Result<()> {
    let (path, _) = find_entry(dir, name).with_context(|| format!("no profile named {name:?}"))?;
    std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))
}

pub fn save(profile: &Profile) -> Result<PathBuf> {
    save_in(&profiles_dir(), profile)
}

pub fn list() -> Vec<Profile> {
    list_in(&profiles_dir())
}

pub fn find(name: &str) -> Option<Profile> {
    find_in(&profiles_dir(), name)
}

pub fn delete(name: &str) -> Result<()> {
    delete_in(&profiles_dir(), name)?;
    let state = crate::paths::state_dir();
    if applied_in(&state).is_some_and(|applied| applied.eq_ignore_ascii_case(name)) {
        let _ = std::fs::remove_file(state.join(APPLIED_FILE));
    }
    Ok(())
}

/// Holds the name of the profile applied last. A file, because Studio, the
/// bar and the command line each apply profiles and the bar names it.
const APPLIED_FILE: &str = "applied-profile";

/// Remembers that `name` was applied. Call it before changing the settings:
/// the bar looks again when they change.
pub fn note_applied(name: &str) {
    if let Err(error) = note_applied_in(&crate::paths::state_dir(), name) {
        tracing::debug!("the applied profile's name isn't kept: {error}");
    }
}

/// The profile applied last.
pub fn applied() -> Option<String> {
    applied_in(&crate::paths::state_dir())
}

fn note_applied_in(dir: &Path, name: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(APPLIED_FILE), name)
}

fn applied_in(dir: &Path) -> Option<String> {
    let name = std::fs::read_to_string(dir.join(APPLIED_FILE)).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Studio → Maintenance's backup folder, `~/.local/share/mandara/backups`.
pub fn backups_dir() -> PathBuf {
    crate::paths::data_dir().join("backups")
}

/// How many backup folders are kept; older ones are deleted when a new
/// backup is made.
pub const MAX_BACKUPS: usize = 20;

/// Copies a config folder into a backup. Symlinks (a dotfiles repo linking
/// whole folders or files) are followed so the backup holds their contents; a
/// link that leads nowhere is recreated as a link. `generated/` (rebuilt by
/// the shell on the next sync), `*.tmp` leftovers of interrupted atomic
/// writes, sockets and pipes are not copied.
pub fn copy_config_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut ancestors = vec![from.canonicalize()?];
    copy_tree(from, to, &mut ancestors, true)
}

fn copy_tree(
    from: &Path,
    to: &Path,
    ancestors: &mut Vec<PathBuf>,
    top: bool,
) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if (top && name_text == "generated") || name_text.ends_with(".tmp") {
            continue;
        }
        let (path, dest) = (entry.path(), to.join(&name));
        let kind = entry.file_type()?;
        // `metadata` follows links; an error is a link to nothing.
        let resolved = if kind.is_symlink() {
            std::fs::metadata(&path)
        } else {
            entry.metadata()
        };
        match resolved {
            Ok(meta) if meta.is_dir() => {
                let real = path.canonicalize()?;
                // A link back to a folder being copied would never end.
                if ancestors.contains(&real) {
                    continue;
                }
                ancestors.push(real);
                let copied = copy_tree(&path, &dest, ancestors, false);
                ancestors.pop();
                copied?;
            }
            Ok(meta) if meta.is_file() => {
                std::fs::copy(&path, &dest)?;
            }
            Ok(_) => {}
            Err(_) if kind.is_symlink() => {
                std::os::unix::fs::symlink(std::fs::read_link(&path)?, &dest)?
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Deletes all but the newest `keep` backup folders in `dir`. Only folders
/// named like Mandara's own (`YYYYMMDD-HHMMSS-<reason>`) are ever removed.
pub fn prune_backups(dir: &Path, keep: usize) {
    let is_backup = |name: &str| {
        let b = name.as_bytes();
        b.len() > 16
            && b[..8].iter().all(u8::is_ascii_digit)
            && b[8] == b'-'
            && b[9..15].iter().all(u8::is_ascii_digit)
            && b[15] == b'-'
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir()) && is_backup(&e.file_name().to_string_lossy())
        })
        .map(|e| e.path())
        .collect();
    // Stamps sort chronologically.
    found.sort();
    let excess = found.len().saturating_sub(keep);
    for old in &found[..excess] {
        if let Err(error) = std::fs::remove_dir_all(old) {
            tracing::warn!("removing old backup {}: {error}", old.display());
        }
    }
}

/// Copies `~/.config/mandara` to `<backups>/<stamp>-<reason>` (the layout
/// Studio → Maintenance lists and restores), then drops the oldest backups
/// beyond [`MAX_BACKUPS`].
pub fn backup_config_dir(stamp: &str, reason: &str) -> Result<PathBuf> {
    let root = backups_dir();
    let dest = root.join(format!("{stamp}-{reason}"));
    let src = crate::paths::config_dir();
    if src.exists() {
        copy_config_tree(&src, &dest)
            .with_context(|| format!("backing up to {}", dest.display()))?;
    } else {
        std::fs::create_dir_all(&dest)?;
    }
    prune_backups(&root, MAX_BACKUPS);
    Ok(dest)
}

/// `cfg` with one top-level section (`bar`, `compositor`…) back at its
/// defaults.
pub fn reset_section(cfg: &ShellConfig, section: &str) -> Result<ShellConfig> {
    // Older pages and profiles call the bar's section `bar`; the table is
    // `[bars]` now.
    let section = if section == "bar" { "bars" } else { section };
    let mut table = to_table(cfg)?;
    let defaults = to_table(&ShellConfig::default())?;
    if !defaults.contains_key(section) && !table.contains_key(section) {
        bail!("no config section {section:?}");
    }
    match defaults.get(section) {
        Some(v) => {
            table.insert(section.to_string(), v.clone());
        }
        None => {
            table.remove(section);
        }
    }
    Value::Table(table)
        .try_into()
        .context("resetting the section")
}

/// Top-level section names of the config.
pub fn sections() -> Vec<String> {
    to_table(&ShellConfig::default())
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default()
}

// ── Export / import ─────────────────────────────────────────────────────────

/// `a` minus every value equal to `b`'s (recursively through tables).
fn diff(a: &Table, b: &Table) -> Table {
    let mut out = Table::new();
    for (k, v) in a {
        match (v, b.get(k)) {
            (Value::Table(x), Some(Value::Table(y))) => {
                let d = diff(x, y);
                if !d.is_empty() {
                    out.insert(k.clone(), Value::Table(d));
                }
            }
            (v, Some(w)) if v == w => {}
            (v, _) => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

/// Key names whose values may be personal (locations, keys, accounts).
const SENSITIVE_KEYS: &[&str] = &[
    "latitude",
    "longitude",
    "city",
    "location",
    "api_key",
    "apikey",
    "token",
    "password",
    "secret",
    "key",
    "email",
    "username",
    "address",
];

fn is_sensitive(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    SENSITIVE_KEYS
        .iter()
        .any(|s| k == *s || k.ends_with(&format!("_{s}")))
}

/// Dotted paths of sensitive values in `t`.
pub fn sensitive_paths(t: &Table) -> Vec<String> {
    fn walk(t: &Table, prefix: &str, out: &mut Vec<String>) {
        for (k, v) in t {
            let path = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            match v {
                Value::Table(sub) => walk(sub, &path, out),
                _ if is_sensitive(k) => out.push(path),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(t, "", &mut out);
    out
}

/// Replaces sensitive values with `"<redacted>"`.
pub fn redact(t: &mut Table) {
    for (k, v) in t.iter_mut() {
        match v {
            Value::Table(sub) => redact(sub),
            _ if is_sensitive(k) => *v = Value::String("<redacted>".into()),
            _ => {}
        }
    }
}

/// Export options.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// Only values that differ from the defaults (a short, portable file).
    pub changes_only: bool,
    /// Replace personal values (for sharing / bug reports).
    pub redact: bool,
}

/// The export text and the sensitive paths it contains (unredacted).
pub fn export_text(cfg: &ShellConfig, opts: ExportOptions) -> Result<(String, Vec<String>)> {
    let mut table = to_table(cfg)?;
    if opts.changes_only {
        let full = table.clone();
        table = diff(&table, &to_table(&ShellConfig::default())?);
        // A table that made it into the export says which defaults it was
        // written for, or importing it would upgrade it as a 0.1 table.
        keep_export_grain(&mut table, &full);
        for (section, key) in VERSIONED {
            // Sections nest with dots (`desktop.widgets`).
            let mut out = Some(&mut table);
            let mut all = Some(&full);
            for part in section.split('.') {
                out = out
                    .and_then(|t| t.get_mut(part))
                    .and_then(Value::as_table_mut);
                all = all.and_then(|t| t.get(part)).and_then(Value::as_table);
            }
            if let (Some(out), Some(v)) = (out, all.and_then(|t| t.get(*key))) {
                out.insert(key.to_string(), v.clone());
            }
        }
    }
    let sensitive = sensitive_paths(&table);
    if opts.redact {
        redact(&mut table);
    }
    let body = toml::to_string_pretty(&table).context("serializing the config")?;
    let kind = if opts.changes_only {
        "values changed from the defaults"
    } else {
        "the full configuration"
    };
    let header = format!(
        "# Mandara Shell settings export ({kind}).\n# Import with `mandara msg config import <file>` or Studio → Profiles & backup.\n"
    );
    Ok((
        format!("{header}\n{body}"),
        if opts.redact { Vec::new() } else { sensitive },
    ))
}

/// Sections that carry the version of the defaults they were written for
/// (see [`crate::upgrade`]), with that key.
const VERSIONED: &[(&str, &str)] = &[
    ("plugins", "defaults_version"),
    ("integrations", "version"),
    ("compositor", "keybinds_version"),
    ("compositor", "vrr_version"),
    ("lock", "look_version"),
    ("desktop.widgets", "version"),
    ("lock.widgets", "version"),
    ("dock", "pins_version"),
    ("motion", "presets_version"),
    ("looks", "fonts_version"),
];

/// Writes grain in full so a later import can tell this export from an older
/// one, which omitted grain that matched the previous defaults.
fn keep_export_grain(table: &mut Table, full: &Table) {
    if let Some(grain) = full.get("grain") {
        table.insert("grain".into(), grain.clone());
    }
    let Some(grain) = full
        .get("dock")
        .and_then(Value::as_table)
        .and_then(|dock| dock.get("grain"))
    else {
        return;
    };
    match table.get_mut("dock") {
        Some(Value::Table(dock)) => {
            dock.insert("grain".into(), grain.clone());
        }
        None => {
            let mut dock = Table::new();
            dock.insert("grain".into(), grain.clone());
            table.insert("dock".into(), Value::Table(dock));
        }
        Some(_) => {}
    }
}

/// Grain omitted from an import keeps the look older exports left out.
/// A changes-only export now writes grain in full, so omitted grain means
/// the file predates the shipped film defaults.
fn fill_import_grain(table: &mut Table) {
    let Ok(defaults) = to_table(&crate::ShellConfig {
        grain: crate::grain::absent_surfaces(),
        dock: crate::dock::absent_table(),
        ..crate::ShellConfig::default()
    }) else {
        return;
    };
    if !table.contains_key("grain") {
        if let Some(grain) = defaults.get("grain") {
            table.insert("grain".into(), grain.clone());
        }
    } else if let (Some(Value::Table(grain)), Some(Value::Table(base))) =
        (table.get_mut("grain"), defaults.get("grain"))
    {
        for (name, value) in base {
            match grain.get_mut(name) {
                None => {
                    grain.insert(name.clone(), value.clone());
                }
                Some(Value::Table(have)) => {
                    if let Value::Table(want) = value {
                        for (key, fallback) in want {
                            have.entry(key.clone()).or_insert_with(|| fallback.clone());
                        }
                    }
                }
                Some(_) => {}
            }
        }
    }
    match table.get_mut("dock") {
        None => {
            if let Some(dock) = defaults.get("dock") {
                table.insert("dock".into(), dock.clone());
            }
        }
        Some(Value::Table(dock)) => match dock.get_mut("grain") {
            None => {
                if let Some(Value::Table(base)) = defaults.get("dock")
                    && let Some(grain) = base.get("grain")
                {
                    dock.insert("grain".into(), grain.clone());
                }
            }
            Some(Value::Table(have)) => {
                if let Some(Value::Table(base)) = defaults.get("dock")
                    && let Some(Value::Table(want)) = base.get("grain")
                {
                    for (key, fallback) in want {
                        have.entry(key.clone()).or_insert_with(|| fallback.clone());
                    }
                }
            }
            Some(_) => {}
        },
        Some(_) => {}
    }
}

/// Parses an exported (or hand-written) config. Missing values take their
/// defaults, so a changes-only export imports as "defaults + changes"; an
/// export from an older version is upgraded like a config file.
///
/// The result is the config to switch to from `current`. Plugin permissions
/// (`plugins.grants`) and which plugins are enabled, disabled or removed
/// are never taken from the file: a shared export must not hand a plugin
/// capabilities the person didn't approve, or switch one off or on. Nor is
/// what the font library may contact (`font_library`). They stay as in `current` ([`keep_plugin_authority`]); permissions are given
/// in Studio → Plugins as usual.
pub fn import_text(text: &str, current: &ShellConfig) -> Result<ShellConfig> {
    let mut cfg = parse_import(text)?;
    keep_plugin_authority(&mut cfg, current);
    Ok(cfg)
}

/// The settings an exported file holds, read and upgraded but with the
/// file's own word on plugins: [`import_text`] without the
/// [`keep_plugin_authority`] step. Studio reads the file off the UI thread
/// with this and applies the plugin state once, against the live config,
/// when the import lands (a plugin restored or moved meanwhile keeps the
/// place it has then).
pub fn parse_import(text: &str) -> Result<ShellConfig> {
    let table: Table = toml::from_str(text).context("not a TOML file")?;
    if contains_redacted(&table) {
        bail!(
            "this export was redacted (personal values replaced); import an unredacted export instead"
        );
    }
    let mut table = table;
    fill_import_grain(&mut table);
    let mut cfg: ShellConfig = Value::Table(table)
        .try_into()
        .context("the file is not a Mandara config")?;
    cfg.migrate_legacy();
    crate::upgrade::upgrade(&mut cfg);
    Ok(cfg)
}

/// Largest settings file [`import_text`] callers read (a full export is a few
/// tens of KiB).
pub const IMPORT_MAX_BYTES: u64 = 4 << 20;

/// Parses a damaged `config.toml`, keeping every value that still fits:
/// each value this version can't read is contained to its own setting,
/// however deep it sits (see [`crate::salvage`]). Returns the config and
/// the dotted paths that were dropped (defaults used instead). Text that
/// isn't TOML at all salvages nothing.
pub fn salvage(text: &str) -> (ShellConfig, Vec<String>) {
    let Ok(salvaged) = crate::salvage::salvage(text, None) else {
        return (ShellConfig::default(), vec![String::from("<file>")]);
    };
    let mut cfg = salvaged.config;
    if salvaged.repairs.is_empty() {
        return (cfg, Vec::new());
    }
    cfg.migrate_legacy();
    let dropped = salvaged
        .repairs
        .iter()
        .map(crate::salvage::Repair::path)
        .collect();
    (cfg, dropped)
}

fn contains_redacted(t: &Table) -> bool {
    t.values().any(|v| match v {
        Value::Table(sub) => contains_redacted(sub),
        Value::String(s) => s == "<redacted>",
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_applied_profile_is_remembered_as_it_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        assert_eq!(applied_in(&state), None);
        note_applied_in(&state, "Panel borders").unwrap();
        assert_eq!(applied_in(&state).as_deref(), Some("Panel borders"));
        note_applied_in(&state, "ليل").unwrap();
        assert_eq!(applied_in(&state).as_deref(), Some("ليل"));
    }

    fn tweaked() -> ShellConfig {
        let mut c = ShellConfig::default();
        c.bar_mut().height = 28.0;
        c.compositor.look.gaps_inner = Some(4);
        c.general.clock_24h = false;
        c.plugins
            .settings
            .entry("prayer-times".into())
            .or_default()
            .insert("latitude".into(), Value::Float(31.2));
        c
    }

    #[test]
    fn look_profile_round_trip_and_scope() {
        let dir = tempfile::tempdir().unwrap();
        let p = snapshot(
            &tweaked(),
            "Night mode",
            "dim",
            ProfileScope::Look,
            "2026-10-27 18:00",
        )
        .unwrap();
        save_in(dir.path(), &p).unwrap();
        assert!(dir.path().join("night-mode.toml").is_file());
        let loaded = find_in(dir.path(), "night MODE").unwrap();
        assert_eq!(loaded, p);
        // Applying to a default config takes the look but not general/plugins.
        let applied = apply(&ShellConfig::default(), &loaded).unwrap();
        assert_eq!(applied.bar().height, 28.0);
        assert_eq!(applied.compositor.look.gaps_inner, Some(4));
        assert!(
            applied.general.clock_24h,
            "general isn't part of a look profile"
        );
        assert!(applied.plugins.settings.is_empty());
        // An unset optional in the profile is unset again on apply.
        let plain = snapshot(&ShellConfig::default(), "Plain", "", ProfileScope::Look, "").unwrap();
        assert_eq!(
            apply(&tweaked(), &plain)
                .unwrap()
                .compositor
                .look
                .gaps_inner,
            None
        );
        assert_eq!(list_in(dir.path()).len(), 1);
        delete_in(dir.path(), "night-mode").unwrap();
        assert!(list_in(dir.path()).is_empty());
    }

    #[test]
    fn bar_profile_round_trips_without_changing_theme_widgets_or_plugin_choices() {
        let dir = tempfile::tempdir().unwrap();
        let mut original = tweaked();
        original.bar_mut().left = vec!["launcher".into(), "clock".into()];
        original.side_bars.enabled = true;
        let profile = snapshot(&original, "Desk bar", "", ProfileScope::Bar, "").unwrap();
        save_in(dir.path(), &profile).unwrap();
        let loaded = find_in(dir.path(), "Desk bar").unwrap();
        assert_eq!(loaded.scope, ProfileScope::Bar);
        assert_eq!(loaded.paths, ["bars", "side_bars"]);
        let mut current = ShellConfig::default();
        current
            .desktop
            .widgets
            .items
            .push(crate::desktop_widgets::DesktopWidget::default());
        current.plugins.disabled.push("weather".into());
        let applied = apply(&current, &loaded).unwrap();
        assert_eq!(applied.bar(), original.bar());
        assert_eq!(applied.side_bars, original.side_bars);
        assert_eq!(applied.desktop, current.desktop);
        assert_eq!(applied.theme, current.theme);
        assert_eq!(applied.plugins, current.plugins);
    }

    /// A profile of the contrast switch alone, from before its levels, still
    /// sets the contrast; one that names a level means that.
    #[test]
    fn the_old_contrast_switch_in_a_profile_still_counts() {
        use mandara_theme::Contrast;
        let with = |contrast| {
            let mut c = ShellConfig::default();
            c.theme.adjustments.contrast = contrast;
            c
        };
        let switch = crate::user_looks::CONTRAST_SWITCH;
        for (saved, high) in [(Contrast::High, true), (Contrast::Standard, false)] {
            let p = snapshot_paths(&with(saved), "Contrast", "", &[switch], "").unwrap();
            assert_eq!(get_path(&p.config, switch), Some(&Value::Boolean(high)));
            for now in Contrast::ALL {
                assert_eq!(apply(&with(now), &p).unwrap().theme.adjustments.contrast, saved, "over {now:?}");
            }
        }
        let p = snapshot_paths(&with(Contrast::Medium), "Contrast", "", &[switch, "theme.adjustments.contrast"], "").unwrap();
        assert_eq!(apply(&with(Contrast::High), &p).unwrap().theme.adjustments.contrast, Contrast::Medium);
    }

    #[test]
    fn full_profile_replaces_everything() {
        let p = snapshot(&tweaked(), "All", "", ProfileScope::Full, "").unwrap();
        assert_eq!(apply(&ShellConfig::default(), &p).unwrap(), tweaked());
    }

    /// The shipped spring at 1.0× is your own choice once the presets got
    /// quicker: a short export says so, and imports back as it was.
    #[test]
    fn a_short_export_keeps_motion_you_slowed_down() {
        let mut cfg = ShellConfig::default();
        cfg.motion.speed = 1.0;
        let opts = ExportOptions { changes_only: true, redact: false };
        let (text, _) = export_text(&cfg, opts).unwrap();
        assert!(text.contains("presets_version = "), "{text}");
        assert_eq!(import_text(&text, &ShellConfig::default()).unwrap().motion, cfg.motion);
    }

    /// Without their version, the widgets' values would be taken for ones
    /// an older Mandara had set.
    #[test]
    fn a_short_export_keeps_the_dates_chosen_for_widgets() {
        use crate::desktop_widgets::{Calendar, ClockFace, ClockWidget, DesktopWidget, Numerals, TextOptions, WidgetKind};
        let mut clock = ClockWidget::with_face(ClockFace::Stacked);
        clock.locale = TextOptions { numerals: Numerals::Western, calendar: Calendar::Both, hijri_in_arabic: Some(true), ..Default::default() };
        let clock = DesktopWidget { id: "clock".into(), kind: WidgetKind::Clock(clock), ..Default::default() };
        let mut cfg = ShellConfig::default();
        cfg.desktop.widgets.items = vec![clock.clone()];
        cfg.lock.widgets.items = vec![clock.clone()];
        let (text, _) = export_text(&cfg, ExportOptions { changes_only: true, redact: false }).unwrap();
        let back = import_text(&text, &ShellConfig::default()).unwrap();
        assert_eq!((&back.desktop.widgets.items, &back.lock.widgets.items), (&vec![clock.clone()], &vec![clock]));
    }

    #[test]
    fn changes_only_export_imports_back() {
        let (text, sensitive) = export_text(
            &tweaked(),
            ExportOptions {
                changes_only: true,
                redact: false,
            },
        )
        .unwrap();
        assert!(
            text.contains("height = 28.0") && !text.contains("[launcher]"),
            "{text}"
        );
        assert_eq!(sensitive, vec!["plugins.settings.prayer-times.latitude"]);
        let current = ShellConfig::default();
        let imported = import_text(&text, &current).unwrap();
        assert_eq!(
            imported.grain, current.grain,
            "omitted grain imports as the shipped defaults"
        );
        assert_eq!(imported.dock.grain, current.dock.grain);
        assert_eq!(imported, tweaked());
        let (full, _) = export_text(&tweaked(), ExportOptions::default()).unwrap();
        assert_eq!(import_text(&full, &current).unwrap(), tweaked());
    }

    /// A shared settings file must not grant plugin permissions or switch
    /// plugins on: only the person's own grants and choices survive.
    #[test]
    fn imports_and_full_profiles_never_bring_plugin_permissions() {
        let mut shared = tweaked();
        shared.plugins.set_granted("evil", "wallpaper.live", true);
        shared.plugins.enabled.push("evil".into());
        shared.plugins.disabled.push("weather".into());
        let (text, _) = export_text(
            &shared,
            ExportOptions {
                changes_only: false,
                redact: false,
            },
        )
        .unwrap();
        assert!(text.contains("evil"), "fixture must carry the grant");

        let mut mine = ShellConfig::default();
        mine.plugins.set_granted("moon-phase", "media.read", true);
        mine.plugins.disabled.push("clock".into());
        let imported = import_text(&text, &mine).unwrap();
        assert_eq!(imported.plugins.grants, mine.plugins.grants);
        assert_eq!(
            (&imported.plugins.enabled, &imported.plugins.disabled),
            (&mine.plugins.enabled, &mine.plugins.disabled)
        );
        assert_eq!(imported.bar().height, 28.0, "everything else is imported");

        let full = snapshot(&shared, "Shared", "", ProfileScope::Full, "").unwrap();
        let applied = apply(&mine, &full).unwrap();
        assert_eq!(applied.plugins.grants, mine.plugins.grants);
        assert_eq!(applied.plugins.enabled, mine.plugins.enabled);
        assert_eq!(applied.bar().height, 28.0);

        // A hand-made profile that lists the grants as one of its paths gets nowhere either.
        let mut sneaky = snapshot_paths(
            &shared,
            "Sneaky",
            "",
            &["plugins.grants", "plugins.enabled", "bar"],
            "",
        )
        .unwrap();
        sneaky.scope = ProfileScope::Look;
        let applied = apply(&mine, &sneaky).unwrap();
        assert_eq!(applied.plugins.grants, mine.plugins.grants);
        assert!(applied.plugins.enabled.is_empty());
        assert_eq!(applied.bar().height, 28.0);
    }

    #[test]
    fn imports_and_profiles_never_open_the_font_library_to_the_internet() {
        let mut shared = tweaked();
        shared.font_library.online = true;
        shared.font_library.sources.push("https://fonts.example/index.json".into());
        let full = snapshot(&shared, "Shared", "", ProfileScope::Full, "").unwrap();
        let mut sneaky = snapshot_paths(&shared, "Sneaky", "", &["font_library", "bar"], "").unwrap();
        sneaky.scope = ProfileScope::Look;
        let mut own = ShellConfig::default();
        own.font_library.online = true;
        own.font_library.sources.push("https://mine.example/index.json".into());
        for mine in [ShellConfig::default(), own] {
            for changes_only in [true, false] {
                let (text, _) = export_text(&shared, ExportOptions { changes_only, redact: false }).unwrap();
                assert!(text.contains("fonts.example"), "the fixture carries the source");
                let imported = import_text(&text, &mine).unwrap();
                assert_eq!(imported.font_library, mine.font_library);
                assert_eq!(imported.bar().height, 28.0, "everything else is imported");
            }
            for profile in [&full, &sneaky] {
                let applied = apply(&mine, profile).unwrap();
                assert_eq!(applied.font_library, mine.font_library, "{}", profile.name);
                assert_eq!(applied.bar().height, 28.0);
            }
        }
    }

    /// Removes built-in `id` the way Studio does: off, out of every layout,
    /// its places remembered (when `remember`).
    fn remove(cfg: &mut ShellConfig, id: &str, remember: bool) {
        let places = cfg.take_plugin_places(id);
        if remember && !places.is_empty() {
            cfg.plugins.removed_places.insert(id.into(), places);
        }
        cfg.plugins.disabled.push(id.into());
        cfg.plugins.removed.push(id.into());
    }

    /// Removing a plugin is the person's call, like switching it off: no
    /// profile or imported file removes one (Profiles & backups included,
    /// which would also cost Studio its Undo history) or brings one back.
    #[test]
    fn profiles_and_imports_never_remove_or_restore_a_plugin() {
        let mut shared = tweaked();
        remove(&mut shared, "profiles", true);
        remove(&mut shared, "weather", true);
        let mut mine = ShellConfig::default();
        assert!(!mine.plugin_places("clock").is_empty(), "fixture: the clock sits on the bar");
        remove(&mut mine, "clock", true);
        let (text, _) = export_text(&shared, ExportOptions::default()).unwrap();
        assert!(text.contains("removed"), "fixture must carry the removals");
        let full = snapshot(&shared, "Shared", "", ProfileScope::Full, "").unwrap();
        for next in [apply(&mine, &full).unwrap(), import_text(&text, &mine).unwrap()] {
            assert_eq!(next.plugins.removed, mine.plugins.removed);
            assert_eq!(next.plugins.removed_places, mine.plugins.removed_places);
            assert_eq!(next.plugins.disabled, mine.plugins.disabled);
            assert!(!next.plugins.is_removed("profiles") && !next.plugins.is_removed("weather"));
            assert!(next.plugin_places("clock").is_empty(), "a removed plugin stays out of the layout");
            assert_eq!(next.bar().height, 28.0, "everything else is applied");
        }
    }

    /// Settings whose layout shows a plugin you removed keep it removed and
    /// remember that place for Restore, unless you removed it from a place
    /// of your own, which is kept.
    #[test]
    fn a_removed_plugin_the_settings_place_is_remembered_not_shown() {
        let shared = tweaked();
        let wanted = shared.plugin_places("weather");
        assert!(!wanted.is_empty(), "fixture: the weather sits on the bar");
        let mut mine = ShellConfig::default();
        remove(&mut mine, "weather", false);
        remove(&mut mine, "clock", true);
        let kept = mine.plugins.removed_places["clock"].clone();
        let full = snapshot(&shared, "Shared", "", ProfileScope::Full, "").unwrap();
        let next = apply(&mine, &full).unwrap();
        assert!(next.plugin_places("weather").is_empty() && next.plugin_places("clock").is_empty());
        assert_eq!(next.plugins.removed_places["weather"], wanted);
        assert_eq!(next.plugins.removed_places["clock"], kept);
    }

    /// A plugin restored and moved while Studio read a file lands where a
    /// terminal import run then would put it: where the file has it, never
    /// back in the slot it had when it was removed. Studio applies the
    /// plugin state once, against the live config, when the import lands.
    #[test]
    fn a_pending_import_places_a_plugin_restored_meanwhile_as_the_file_does() {
        let mut shared = tweaked();
        shared.take_plugin_places("clock");
        shared.bar_mut().right.push("clock".into());
        let from_file = shared.plugin_places("clock");
        let (text, _) = export_text(&shared, ExportOptions::default()).unwrap();
        let mut start = ShellConfig::default();
        let removed_from = start.plugin_places("clock");
        assert!(!removed_from.is_empty(), "fixture: the clock sits on the bar");
        assert_ne!(removed_from, from_file);
        remove(&mut start, "clock", true);
        // Restored, then moved, while the file was read.
        let mut live = start.clone();
        live.plugins.removed.retain(|id| id != "clock");
        live.plugins.disabled.retain(|id| id != "clock");
        let place = live.plugins.removed_places.remove("clock").unwrap();
        live.put_plugin_places("clock", &place);
        live.take_plugin_places("clock");
        live.bar_mut().left.push("clock".into());
        let mut done = parse_import(&text).unwrap();
        keep_plugin_authority(&mut done, &live);
        assert_eq!(done, import_text(&text, &live).unwrap(), "as from the terminal");
        assert!(!done.plugins.is_removed("clock"));
        assert_eq!(done.plugin_places("clock"), from_file);
        assert!(!done.plugins.removed_places.contains_key("clock"));
        assert_eq!(done.bar().height, 28.0);
        // A file that removed a plugin still in use puts it back where the
        // file remembers it, never on but nowhere.
        let mut removing = shared.clone();
        remove(&mut removing, "clock", true);
        let (text, _) = export_text(&removing, ExportOptions::default()).unwrap();
        let done = import_text(&text, &ShellConfig::default()).unwrap();
        assert!(!done.plugins.is_removed("clock"));
        assert_eq!(done.plugin_places("clock"), from_file);
    }

    /// An import that finishes after a plugin was removed keeps the
    /// removal; one that finishes with nothing changed is left as it was.
    #[test]
    fn a_pending_import_keeps_a_removal_made_while_it_ran() {
        let (text, _) = export_text(&tweaked(), ExportOptions::default()).unwrap();
        let start = ShellConfig::default();
        let imported = parse_import(&text).unwrap();
        let mut unchanged = imported.clone();
        keep_plugin_authority(&mut unchanged, &start);
        assert_eq!(unchanged, import_text(&text, &start).unwrap());
        let mut live = start.clone();
        remove(&mut live, "profiles", true);
        remove(&mut live, "clock", true);
        let mut done = imported;
        keep_plugin_authority(&mut done, &live);
        assert_eq!(done.plugins.removed, live.plugins.removed);
        assert_eq!(done.plugins.removed_places, live.plugins.removed_places);
        assert_eq!(done.plugins.disabled, live.plugins.disabled);
        assert!(done.plugin_places("clock").is_empty());
        assert_eq!(done.bar().height, 28.0);
    }

    #[test]
    fn profiles_that_share_a_slug_never_overwrite_or_delete_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let first = snapshot(&tweaked(), "Night mode", "", ProfileScope::Look, "").unwrap();
        save_in(dir.path(), &first).unwrap();
        let clash = snapshot(
            &ShellConfig::default(),
            "night-mode",
            "",
            ProfileScope::Look,
            "",
        )
        .unwrap();
        assert!(
            save_in(dir.path(), &clash).is_err(),
            "same file name, different profile"
        );
        assert_eq!(find_in(dir.path(), "Night mode").unwrap(), first);
        // Saving the same profile again replaces it, whatever the case.
        let again = snapshot(&tweaked(), "NIGHT MODE", "again", ProfileScope::Look, "").unwrap();
        save_in(dir.path(), &again).unwrap();
        assert_eq!(list_in(dir.path()), vec![again]);

        // A hand-made file whose name differs from its file name.
        let other = snapshot(&ShellConfig::default(), "c", "", ProfileScope::Look, "").unwrap();
        std::fs::write(
            dir.path().join("b.toml"),
            toml::to_string_pretty(&other).unwrap(),
        )
        .unwrap();
        let moved = snapshot(&ShellConfig::default(), "b", "", ProfileScope::Look, "").unwrap();
        std::fs::write(
            dir.path().join("a.toml"),
            toml::to_string_pretty(&moved).unwrap(),
        )
        .unwrap();
        delete_in(dir.path(), "b").unwrap();
        assert!(
            !dir.path().join("a.toml").exists(),
            "the file the profile came from goes"
        );
        assert_eq!(
            find_in(dir.path(), "c").unwrap(),
            other,
            "b.toml (profile c) stays"
        );
        // Saving "b" now would collide with b.toml, which holds "c".
        assert!(save_in(dir.path(), &moved).is_err());
    }

    #[test]
    fn backups_follow_symlinks_skip_generated_and_prune() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let (config, dotfiles) = (root.path().join("config"), root.path().join("dotfiles"));
        std::fs::create_dir_all(config.join("generated")).unwrap();
        std::fs::create_dir_all(dotfiles.join("looks")).unwrap();
        std::fs::write(config.join("config.toml"), "a").unwrap();
        std::fs::write(config.join("generated/niri.kdl"), "x").unwrap();
        std::fs::write(config.join(".config.toml.1.2.3.tmp"), "half").unwrap();
        std::fs::write(dotfiles.join("looks/mine.toml"), "look").unwrap();
        symlink(dotfiles.join("looks"), config.join("looks")).unwrap();
        symlink(&config, dotfiles.join("looks/loop")).unwrap();
        symlink("/nonexistent/target", config.join("dangling")).unwrap();
        let backup = root.path().join("backups/20260101-000000-test");
        copy_config_tree(&config, &backup).unwrap();
        assert_eq!(
            std::fs::read_to_string(backup.join("config.toml")).unwrap(),
            "a"
        );
        assert_eq!(
            std::fs::read_to_string(backup.join("looks/mine.toml")).unwrap(),
            "look",
            "a linked folder is copied"
        );
        assert!(
            !backup.join("looks/loop/config.toml").exists(),
            "a link back into the tree is not followed"
        );
        assert!(
            !backup.join("generated").exists() && !backup.join(".config.toml.1.2.3.tmp").exists()
        );
        assert!(
            std::fs::symlink_metadata(backup.join("dangling"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let dir = root.path().join("backups");
        for n in 1..=5 {
            std::fs::create_dir_all(dir.join(format!("2026010{n}-000000-x"))).unwrap();
        }
        std::fs::create_dir_all(dir.join("mine")).unwrap();
        prune_backups(&dir, 3);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "20260103-000000-x",
                "20260104-000000-x",
                "20260105-000000-x",
                "mine"
            ],
            "oldest go, other folders stay"
        );
    }

    #[test]
    fn redacted_exports_hide_and_refuse_import() {
        let (text, sensitive) = export_text(
            &tweaked(),
            ExportOptions {
                changes_only: true,
                redact: true,
            },
        )
        .unwrap();
        assert!(sensitive.is_empty());
        assert!(text.contains("latitude = \"<redacted>\"") && !text.contains("31.2"));
        assert!(import_text(&text, &ShellConfig::default()).is_err());
        assert!(import_text("not = [toml", &ShellConfig::default()).is_err());
    }

    #[test]
    fn section_reset() {
        let reset = reset_section(&tweaked(), "bars").unwrap();
        assert_eq!(reset.bar(), ShellConfig::default().bar());
        assert!(!reset.general.clock_24h, "other sections stay");
        assert!(reset_section(&tweaked(), "nope").is_err());
        assert!(sections().iter().any(|i| i == "compositor"));
    }

    #[test]
    fn salvage_keeps_what_still_parses() {
        let text = "[bar]\nheight = 30.0\nlayout = \"sideways\"\n[general]\nclock_24h = false\n[motion]\nstiffness = \"stiff\"\ndamping = 30.0\n";
        assert!(
            toml::from_str::<ShellConfig>(text).is_err(),
            "fixture must be broken"
        );
        let (cfg, dropped) = salvage(text);
        assert_eq!(
            cfg.bar().height,
            30.0,
            "good keys of a broken section survive"
        );
        assert_eq!(cfg.bar().layout, ShellConfig::default().bar().layout);
        assert!(!cfg.general.clock_24h, "intact sections survive whole");
        assert_eq!(cfg.motion.damping, 30.0);
        assert_eq!(
            dropped,
            vec!["bar.layout".to_string(), "motion.stiffness".to_string()]
        );
        // A valid file comes back untouched; garbage gives defaults.
        let good = toml::to_string(&tweaked()).unwrap();
        assert_eq!(salvage(&good), (tweaked(), Vec::new()));
        assert_eq!(salvage("not = [toml").0, ShellConfig::default());
        let (damaged, _) =
            salvage("[general]\nclock_24h = false\n[motion]\nstiffness = \"stiff\"\n");
        assert_eq!(damaged.grain, crate::grain::absent_surfaces());
        assert_eq!(damaged.dock.grain, crate::grain::absent());
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("  Work / Day  "), "work-day");
        assert_eq!(slug("ليل"), "ليل");
        assert_eq!(slug("!!"), "profile");
    }
}
