//! Reactive TOML-backed configuration store.
//!
//! The store is the single in-memory source of truth: Studio sliders call
//! [`ConfigStore::update`] (cheap, no I/O) every frame while dragging, and a
//! debounced [`ConfigStore::flush`] persists atomically afterwards. External
//! edits are picked up through [`ConfigStore::watch`]; our own writes are
//! recognised by content hash and ignored.

mod publication;
pub use publication::{PublishedWriteError, published_stamp};

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::schema::ShellConfig;

/// Outcome of re-reading the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReloadOutcome {
    /// File content equals what we last wrote or loaded.
    Unchanged,
    /// External edit applied.
    Changed,
}

#[derive(Clone)]
pub struct ConfigStore {
    path: PathBuf,
    current: Arc<ShellConfig>,
    /// The last disk snapshot is the merge base for unsaved local edits.
    /// Shared with `current` until an edit, and again after saving.
    saved: Arc<ShellConfig>,
    dirty: bool,
    /// Hash of the file bytes we last read or wrote.
    disk_hash: Option<u64>,
    /// Defaults loaded after a parse error must never replace the user's file.
    load_error: Option<String>,
    /// What [`ConfigStore::open`] had to drop to make a damaged file usable.
    repaired: Option<Repaired>,
    /// What a save carries over from the file at `disk_hash`, worked out
    /// when it was read, when that file needed repairs: so a file kept
    /// damaged (a newer value preserved in it) isn't read value by value
    /// again on every save.
    carried: Option<Arc<Carried>>,
}

/// A config file with values this version can't read (a bad edit, or a
/// setting from a newer version after a downgrade) that [`ConfigStore::open`]
/// loaded anyway: the readable values are kept, the others are at their
/// defaults, and the file as it was is kept beside the config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repaired {
    /// Dotted paths of the values that fell back to their defaults.
    pub dropped: Vec<String>,
    /// The untouched copy of the file as it was when these values were
    /// first met.
    pub backup: PathBuf,
    /// Whether these values are new: false when an earlier start met the
    /// same ones (they stay in the file) and already kept its copy.
    pub new: bool,
}

impl Repaired {
    /// Whether the shell already told you about this copy
    /// ([`Repaired::mark_announced`]). Whoever opened the file first (a
    /// setup check, Studio) made the copy; this says whether you heard.
    pub fn announced(&self) -> bool {
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(&self.backup).is_ok_and(|meta| meta.permissions().mode() & 0o200 == 0)
    }

    /// Records that you were told: the copy becomes read-only (it is never
    /// written again anyway), so no other file is needed to remember it.
    pub fn mark_announced(&self) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&self.backup, fs::Permissions::from_mode(0o400))
    }
}

/// A shared snapshot for a serialized background save.
pub struct SaveRequest {
    store: ConfigStore,
    queued: Arc<ShellConfig>,
    base_hash: Option<u64>,
}

pub struct Saved {
    store: ConfigStore,
    queued: Arc<ShellConfig>,
    base_hash: Option<u64>,
}

/// A disk read paired with its merge base, completed away from the UI.
pub struct ReloadRequest {
    store: ConfigStore,
    queued: Arc<ShellConfig>,
    base_hash: Option<u64>,
}
pub struct Reloaded {
    store: ConfigStore,
    queued: Arc<ShellConfig>,
    base_hash: Option<u64>,
}
impl ReloadRequest {
    pub fn read(mut self) -> Result<Reloaded> {
        self.store.reload_from_disk()?;
        Ok(Reloaded {
            store: self.store,
            queued: self.queued,
            base_hash: self.base_hash,
        })
    }
}

impl SaveRequest {
    pub fn write(mut self) -> Result<Saved> {
        self.store.flush()?;
        Ok(Saved {
            store: self.store,
            queued: self.queued,
            base_hash: self.base_hash,
        })
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

const HEADER: &str = "\
# Mandara Shell configuration.
# Edited live by Mandara Studio; hand edits are picked up automatically.
# Compositor rules are emitted to ~/.config/mandara/generated/ — your own
# compositor config files are never modified beyond a single include line.

";

impl ConfigStore {
    /// Opens `~/.config/mandara/config.toml`, creating it with defaults.
    pub fn open_default() -> Result<Self> {
        Self::open(crate::paths::config_file())
    }

    /// Opens a config file, writing defaults if it does not exist yet.
    ///
    /// A file with some values this version can't read (a typo, a setting
    /// from a newer version) is loaded value by value: what parses is kept,
    /// each other value takes its default, and the original is copied aside
    /// ([`ConfigStore::repaired`] says what happened). Saving keeps such a
    /// value's text in the file until you change that setting, so a newer
    /// version finds it again. A file that isn't TOML at all can't be
    /// salvaged: the defaults are used in memory and saving stays disabled
    /// until a valid file is reloaded.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let current = Arc::new(ShellConfig::default());
        let mut store = Self {
            path,
            saved: current.clone(),
            current,
            dirty: false,
            disk_hash: None,
            load_error: None,
            repaired: None,
            carried: None,
        };
        // No `exists()` first: one read tells a missing file from a failing one.
        let bytes = match fs::read(&store.path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", store.path.display()));
            }
        };
        if let Some(bytes) = bytes {
            store.disk_hash = Some(hash_bytes(&bytes));
            match parse_contained(&bytes, None) {
                Ok(read) if read.repairs.is_empty() => {
                    store.current = Arc::new(read.config);
                    store.saved = store.current.clone();
                }
                Ok(read) => match store.keep_damaged_copy(&bytes, &read.repairs) {
                    Ok((backup, new)) => {
                        let repairs = read.repairs;
                        report_repairs(&store.path, &repairs);
                        store.current = Arc::new(read.config);
                        store.saved = store.current.clone();
                        store.carried = read.carried;
                        store.repaired = Some(Repaired {
                            dropped: repairs.iter().map(crate::salvage::Repair::path).collect(),
                            backup,
                            new,
                        });
                    }
                    Err(error) => {
                        store.load_error = Some(format!("{error:#}"));
                        tracing::error!(
                            "keeping a copy of {}: {error:#}; using defaults in memory without saving",
                            store.path.display()
                        );
                    }
                },
                Err(err) => {
                    store.load_error = Some(format!("{err:#}"));
                    tracing::error!(
                        "{}: {err:#}; using defaults in memory without saving",
                        store.path.display()
                    );
                }
            }
        } else {
            let mut fresh = ShellConfig::default();
            crate::desktop_widgets::migrate(&mut fresh);
            store.current = Arc::new(fresh);
            store.dirty = true;
            store.flush()?;
        }
        Ok(store)
    }

    /// Copies a damaged file next to the config (`config.toml.invalid-<hash>`,
    /// private like the config): one copy per distinct set of unreadable
    /// values, so a value kept in the file isn't copied (and announced) again
    /// on every start after an edit. Also says whether the copy is new.
    fn keep_damaged_copy(
        &self,
        bytes: &[u8],
        repairs: &[crate::salvage::Repair],
    ) -> Result<(PathBuf, bool)> {
        let name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.toml");
        let key = copy_key(repairs);
        let copy = self.path.with_file_name(format!("{name}.invalid-{key:016x}"));
        // A copy already there is relied on only when it holds this set: an
        // earlier build may have left part of one.
        let holds_this_set = |kept: &[u8]| parse_contained(kept, None).is_ok_and(|read| copy_key(&read.repairs) == key);
        let new = publish_copy(&copy, bytes, holds_this_set, |file, bytes| file.write_all(bytes), |part, copy| fs::hard_link(part, copy))
            .with_context(|| format!("creating {}", copy.display()))?;
        if new {
            remove_old_damaged_copies(&self.path, name, &copy);
        }
        Ok((copy, new))
    }

    /// What loading dropped from a damaged file, when it had to
    /// (the shell tells the person; see [`Repaired`]).
    pub fn repaired(&self) -> Option<&Repaired> {
        self.repaired.as_ref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Why the file couldn't be read: until it can, the config here is the
    /// defaults, and nothing is saved.
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn get(&self) -> &ShellConfig {
        &self.current
    }

    /// Cheap shared snapshot for handing to other threads.
    pub fn snapshot(&self) -> Arc<ShellConfig> {
        self.current.clone()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn reload_request(&self) -> ReloadRequest {
        ReloadRequest {
            store: self.clone(),
            queued: self.current.clone(),
            base_hash: self.disk_hash,
        }
    }

    /// Retain edits made while a background read was in flight. An older
    /// read cannot replace a newer disk snapshot already incorporated here.
    pub fn finish_reload(&mut self, loaded: Reloaded) -> Result<ReloadOutcome> {
        if self.disk_hash != loaded.base_hash && self.disk_hash != loaded.store.disk_hash {
            return Ok(ReloadOutcome::Unchanged);
        }
        let merged = self.merge_local_edits(&loaded.queued, &loaded.store.current)?;
        let changed = merged != self.current;
        self.saved = loaded.store.saved;
        self.current = if *merged == *self.saved {
            self.saved.clone()
        } else {
            merged
        };
        self.disk_hash = loaded.store.disk_hash;
        self.carried = loaded.store.carried;
        self.load_error = loaded.store.load_error;
        // A reload can predate a save whose rename succeeded but whose sync failed.
        // Only a completed save acknowledges local writes.
        self.dirty = self.dirty || self.current != self.saved;
        Ok(if changed {
            ReloadOutcome::Changed
        } else {
            ReloadOutcome::Unchanged
        })
    }

    pub fn save_request(&self) -> Option<SaveRequest> {
        self.dirty.then(|| SaveRequest {
            store: self.clone(),
            queued: self.current.clone(),
            base_hash: self.disk_hash,
        })
    }

    /// Incorporate a completed save without losing edits made while it ran.
    /// A newer file-watcher snapshot takes precedence over an older completion.
    pub fn finish_save(&mut self, saved: Saved) -> Result<bool> {
        if self.disk_hash != saved.base_hash && self.disk_hash != saved.store.disk_hash {
            return Ok(false);
        }
        let merged = self.merge_local_edits(&saved.queued, &saved.store.current)?;
        let changed = merged != self.current;
        self.saved = saved.store.current;
        self.current = if *merged == *self.saved {
            self.saved.clone()
        } else {
            merged
        };
        self.dirty = self.current != self.saved;
        self.disk_hash = saved.store.disk_hash;
        self.carried = saved.store.carried;
        Ok(changed)
    }

    /// `disk` (what a background read or save ended with) plus the edits made
    /// since `queued` was handed to it. With no edits in between (the common
    /// case: a save finishing after the sliders stopped) there is nothing to
    /// replay, so the two whole-config JSON conversions of a patch, which run
    /// on the UI thread, are skipped.
    fn merge_local_edits(
        &self,
        queued: &Arc<ShellConfig>,
        disk: &Arc<ShellConfig>,
    ) -> Result<Arc<ShellConfig>> {
        let mut merged = if Arc::ptr_eq(queued, &self.current) {
            disk.clone()
        } else {
            Arc::new(crate::looks::merge_edits(queued, &self.current, disk)?)
        };
        if crate::plugin_grants::changed(&self.current.plugins, &merged.plugins) {
            crate::plugin_grants::reconcile(
                &self.current.plugins,
                &mut Arc::make_mut(&mut merged).plugins,
            );
        }
        crate::plugin_switches::keep_greater(&disk.plugins, &mut merged);
        crate::bar_menu::close_empty_shared(&mut merged);
        Ok(merged)
    }

    /// Mutates the in-memory config. Returns `true` if anything changed.
    /// Does no I/O; call [`ConfigStore::flush`] to persist.
    pub fn update(&mut self, f: impl FnOnce(&mut ShellConfig)) -> bool {
        let mut next = (*self.current).clone();
        f(&mut next);
        crate::plugin_grants::reconcile(&self.current.plugins, &mut next.plugins);
        crate::plugin_switches::reconcile(&self.current.plugins, &mut next.plugins);
        crate::bar_styles::settle_side_gap(&self.current, &mut next);
        next.language_changed(&self.current);
        crate::bar_menu::settle(&self.current, &mut next);
        if next.desktop.widgets != self.current.desktop.widgets {
            crate::desktop_widgets::sync_depth_clock(&mut next);
        }
        if next.general.locale != self.current.general.locale || next.looks != self.current.looks {
            crate::looks::follow_direction(&mut next);
        }
        if next == *self.current {
            return false;
        }
        self.current = Arc::new(next);
        self.dirty = true;
        true
    }

    /// Replaces the whole config.
    pub fn replace(&mut self, config: ShellConfig) -> bool {
        self.update(|c| *c = config)
    }

    /// Atomically persists the config if it is dirty (write to a temp file in
    /// the same directory, fsync, rename).
    pub fn flush(&mut self) -> Result<()> {
        self.flush_with(|| Ok(()))
    }

    fn flush_with(&mut self, before_publish: impl FnOnce() -> Result<()>) -> Result<()> {
        self.flush_using(before_publish, publication::sync_directory)
    }

    fn flush_using(
        &mut self,
        before_publish: impl FnOnce() -> Result<()>,
        mut sync_directory: impl FnMut(&Path) -> std::io::Result<()>,
    ) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        if let Some(error) = &self.load_error {
            anyhow::bail!(
                "refusing to replace invalid config {}: {error}",
                self.path.display()
            );
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Lock a stable sibling: atomic replacement changes the config's inode.
        // Every process holds this through the read, merge and rename.
        let target = symlink_target(&self.path);
        let target = target.canonicalize().unwrap_or(target);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let directory = mandara_theme::templates::WriteLock::new(&target)?;
        let before = mandara_theme::templates::FileStamp::at(directory.target())?;
        // Another process may have saved since the watcher's last event.
        // Merge before writing so Studio cannot undo a shell-side change.
        let on_disk = match fs::read(&target) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", target.display()));
            }
        };
        if let Some(bytes) = &on_disk {
            self.reload_bytes(bytes, |_| {
                publication::confirm(&directory, bytes, &mut sync_directory)
            })?;
        }
        if !self.dirty {
            return Ok(());
        }
        let (body, kept) = self.serialize(on_disk.as_deref())?;
        let contents = format!("{HEADER}{body}");
        before_publish()?;
        write_atomic_checked_using(&directory, before, contents.as_bytes(), sync_directory)?;
        let hash = hash_bytes(contents.as_bytes());
        self.disk_hash = Some(hash);
        // The file just written holds the values carried back into it.
        self.carried = kept.map(|kept| Arc::new(Carried { hash, ..kept }));
        self.saved = self.current.clone();
        self.dirty = false;
        Ok(())
    }

    /// The config as TOML. Settings the file on disk has that this version
    /// doesn't know (written by a newer one before a downgrade) are carried
    /// over instead of being dropped by the save, and so is the file's text
    /// of each value this version couldn't read, while that setting is
    /// still as it was read.
    ///
    /// Also returns what the written file still carries over for a later
    /// save, when it holds repaired values.
    fn serialize(&self, on_disk: Option<&[u8]>) -> Result<(String, Option<Carried>)> {
        // `flush` read `on_disk` first, so `disk_hash` is its hash. A file
        // deleted since carries nothing over into the one written now.
        let carried = match &self.carried {
            Some(carried) if on_disk.is_some() && Some(carried.hash) == self.disk_hash => {
                Some(carried.clone())
            }
            _ => on_disk
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .and_then(|text| carried_over(text, &self.saved))
                .map(Arc::new),
        };
        let Some(carried) = carried else {
            let body = toml::to_string_pretty(&*self.current).context("serializing config")?;
            return Ok((body, None));
        };
        write_carried(&self.current, &self.saved, &carried)
    }

    /// Re-reads the file. Our own writes (same hash) are reported as
    /// unchanged. A value this version can't read keeps its current value
    /// and the rest of the file applies; text that isn't TOML leaves the
    /// current config in place.
    pub fn reload_from_disk(&mut self) -> Result<ReloadOutcome> {
        self.reload_using(publication::sync_directory)
    }

    fn reload_using(
        &mut self,
        sync_directory: impl FnOnce(&Path) -> std::io::Result<()>,
    ) -> Result<ReloadOutcome> {
        let bytes =
            fs::read(&self.path).with_context(|| format!("reading {}", self.path.display()))?;
        self.reload_bytes(&bytes, |path| {
            let lock = mandara_theme::templates::WriteLock::new(path)?;
            publication::confirm(&lock, &bytes, sync_directory)
        })
    }

    fn reload_bytes(
        &mut self,
        bytes: &[u8],
        confirm_saved: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<ReloadOutcome> {
        let hash = hash_bytes(bytes);
        if Some(hash) == self.disk_hash {
            if self.dirty && self.current == self.saved {
                confirm_saved(&self.path)?;
                self.dirty = false;
            }
            return Ok(ReloadOutcome::Unchanged);
        }
        // A value this version can't read keeps the value in use.
        let read = parse_contained(bytes, Some(&self.saved))?;
        if !read.repairs.is_empty() {
            // As on open: the file as it was is kept before anything is
            // saved over it (a value at a place this version moves, like
            // the single `[bar]`, can't be written back). Once per set of
            // values; without the copy, the file isn't taken.
            self.keep_damaged_copy(bytes, &read.repairs)?;
        }
        report_repairs(&self.path, &read.repairs);
        let cfg = Arc::new(read.config);
        let mut next = if self.dirty && self.load_error.is_none() {
            Arc::new(crate::looks::merge_edits(&self.saved, &self.current, &cfg)?)
        } else {
            cfg.clone()
        };
        if crate::plugin_grants::changed(&self.current.plugins, &next.plugins) {
            crate::plugin_grants::reconcile(
                &self.current.plugins,
                &mut Arc::make_mut(&mut next).plugins,
            );
        }
        crate::plugin_switches::keep_greater(&cfg.plugins, &mut next);
        crate::bar_menu::close_empty_shared(&mut next);
        // A gap the file changed under a style that kept its record was set by
        // hand: it is yours now, as it would be set in Studio.
        if crate::bar_styles::side_gap_unsettled(&self.current, &next) {
            crate::bar_styles::settle_side_gap(&self.current, Arc::make_mut(&mut next));
        }
        // So was a design language written into the file: the bars follow it
        // (those another program already brought along stay as they are).
        if next.style.language != self.current.style.language {
            Arc::make_mut(&mut next).language_changed(&self.current);
        }
        // A previous rename may have published these edits before its sync failed.
        if self.dirty && next == cfg {
            confirm_saved(&self.path)?;
        }
        self.load_error = None;
        self.disk_hash = Some(hash);
        self.carried = read.carried;
        self.dirty = next != cfg;
        self.saved = cfg;
        if next == self.current {
            return Ok(ReloadOutcome::Unchanged);
        }
        self.current = next;
        Ok(ReloadOutcome::Changed)
    }

    /// Starts watching the config file. Each relevant filesystem event sends
    /// `()` on the returned channel (debounced by `debounce`); the receiver
    /// should call [`ConfigStore::reload_from_disk`].
    pub fn watch(&self, debounce: Duration) -> Result<ConfigWatcher> {
        ConfigWatcher::new(&self.path, debounce)
    }
}

/// Reads config TOML exactly as [`ConfigStore`] does when it opens a file
/// (migrations, upgrades and the app-theme checks included): what a check of
/// a config file must use, or it can call OK a file the store refuses.
pub fn parse_text(text: &str) -> Result<ShellConfig> {
    parse(text.as_bytes())
}

/// Reads config TOML as [`ConfigStore`] loads a file: like [`parse_text`],
/// but a value this version can't read is contained to its own setting
/// (its default here). Returns the config and the dotted paths of those
/// settings; only text that isn't TOML fails.
pub fn parse_text_contained(text: &str) -> Result<(ShellConfig, Vec<String>)> {
    let read = parse_contained(text.as_bytes(), None)?;
    let dropped = read.repairs.iter().map(crate::salvage::Repair::path).collect();
    Ok((read.config, dropped))
}

/// Replaces the config file at `path` with `config` as a whole (factory
/// reset, restoring a backup, repair) even when what is there can't be
/// loaded. Under the same directory lock and stale-write check as a save,
/// so it can't interleave with one, the new text is read back through
/// [`parse_text`] and written.
pub fn replace_file(path: &Path, config: &ShellConfig) -> Result<()> {
    replace_with(path, |_| (Cow::Borrowed(config), ()))
}

/// [`replace_file`] keeping the plugin switch-off counts of the file it
/// replaces, read under the same lock: they only grow, one per switch-off
/// on this machine, and a reader takes a change in them for one, so a
/// factory reset or a restored backup must neither lower them nor drop a
/// switch-off another process saves meanwhile (a save between the read and
/// the write fails the stale-write check).
pub fn replace_file_keeping_switch_offs(path: &Path, config: &ShellConfig) -> Result<()> {
    replace_with(path, |target| {
        let live = fs::read_to_string(target)
            .ok()
            .and_then(|text| parse_text(&text).ok())
            .map(|live| live.plugins.switch_offs)
            .unwrap_or_default();
        if live == config.plugins.switch_offs {
            (Cow::Borrowed(config), ())
        } else {
            let mut with = config.clone();
            with.plugins.switch_offs = live;
            (Cow::Owned(with), ())
        }
    })
}

/// [`replace_file`] with a config `rewrite` builds from the text the file
/// holds, read under the same lock (empty when it can't be read), and
/// what else `rewrite` returns. A repair reads the file it replaces this
/// way, so a save that lands after an earlier look at the file (another
/// process's switch-off among them) is repaired with the rest instead of
/// overwritten, and one landing after this read fails the stale-write
/// check.
pub fn rewrite_file<T>(path: &Path, rewrite: impl FnOnce(&str) -> (ShellConfig, T)) -> Result<T> {
    replace_with(path, |target| {
        let (config, out) = rewrite(&fs::read_to_string(target).unwrap_or_default());
        (Cow::Owned(config), out)
    })
}

/// Replaces the file at `path` under its lock with the config `make` gives
/// for the file's real path (read there, under the lock, if it needs to).
fn replace_with<'a, T>(path: &Path, make: impl FnOnce(&Path) -> (Cow<'a, ShellConfig>, T)) -> Result<T> {
    let target = symlink_target(path);
    let target = target.canonicalize().unwrap_or(target);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let lock = mandara_theme::templates::WriteLock::new(&target)?;
    let before = mandara_theme::templates::FileStamp::at(lock.target())?;
    let (config, out) = make(lock.target());
    let contents = format!(
        "{HEADER}{}",
        toml::to_string_pretty(config.as_ref()).context("serializing config")?
    );
    parse_text(&contents).context("the new config would not load")?;
    write_atomic_checked(&lock, before, contents.as_bytes())?;
    Ok(out)
}

/// `config` written over a file that carries `carried` over: its text of
/// each value this version couldn't read while `config` still holds it as
/// read in `base`, and the settings and list-entry fields this version
/// doesn't know. Also returns what the written file still carries over for
/// a later save, when it holds repaired values.
fn write_carried(
    config: &ShellConfig,
    base: &ShellConfig,
    carried: &Carried,
) -> Result<(String, Option<Carried>)> {
    let mut table = crate::profiles::to_table(config)?;
    let mut units = Vec::new();
    if !carried.units.is_empty() {
        let saved = crate::profiles::to_table(base)?;
        units = crate::salvage::restore(&mut table, &saved, &carried.units);
    }
    // Only what goes into this file is carried over again: a setting
    // you set since has a value of its own, and stays yours later.
    let unknown = carried
        .unknown
        .as_ref()
        .map(|unknown| merge_unknown(&mut table, unknown.clone()))
        .filter(|inserted| !inserted.is_empty());
    let entries = merge_entries(&mut table, &carried.entries);
    let kept = (!units.is_empty()).then_some(Carried {
        hash: 0,
        unknown,
        entries,
        units,
    });
    let body = toml::to_string_pretty(&table).context("serializing config")?;
    Ok((body, kept))
}

/// Changes the saved config file at `path` itself: what is on disk now is
/// read under the same directory lock and stale-write check as a save and
/// handed to `edit`, which decides from the file as it is, not from a
/// process's copy of it. When `edit` refuses (`Err`) or changes nothing,
/// nothing is written; otherwise the result is read back through
/// [`parse_text`] and written in place (settings this version doesn't
/// know are kept). The inner result is `edit`'s, with whether the file was
/// written ([`Edited`]); the outer one says whether the file could be read
/// and written.
pub fn edit_file<T, E>(
    path: &Path,
    edit: impl FnOnce(&mut ShellConfig) -> std::result::Result<T, E>,
) -> Result<std::result::Result<Edited<T>, E>> {
    let target = symlink_target(path);
    let target = target.canonicalize().unwrap_or(target);
    let lock = mandara_theme::templates::WriteLock::new(&target)?;
    let before = mandara_theme::templates::FileStamp::at(lock.target())?;
    let bytes = fs::read(lock.target()).with_context(|| format!("reading {}", lock.target().display()))?;
    // Read as the store reads it: a value this version can't read (a newer
    // Mandara's, kept by every save while its setting is unchanged) is
    // contained to its own setting instead of refusing the whole file.
    let read = parse_contained(&bytes, None)?;
    let mut config = read.config;
    let saved = config.clone();
    let out = match edit(&mut config) {
        Ok(out) => out,
        Err(refused) => return Ok(Err(refused)),
    };
    if config == saved {
        return Ok(Ok(Edited { out, written: false }));
    }
    // What a live save over this file carries: the text of each value this
    // version couldn't read while its setting is unchanged, and the
    // settings and list-entry fields it doesn't know.
    let carried = read.carried.or_else(|| {
        std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| carried_over(text, &saved))
            .map(Arc::new)
    });
    let body = match carried {
        Some(carried) => write_carried(&config, &saved, &carried)?.0,
        None => toml::to_string_pretty(&config).context("serializing config")?,
    };
    let contents = format!("{HEADER}{body}");
    parse_contained(contents.as_bytes(), None).context("the edited config would not load")?;
    write_atomic_checked(&lock, before, contents.as_bytes())?;
    Ok(Ok(Edited { out, written: true }))
}

/// What [`edit_file`]'s edit returned, and whether the file was written
/// (an edit that changed nothing writes nothing, so nobody need read the
/// file again).
#[derive(Debug, PartialEq)]
pub struct Edited<T> {
    pub out: T,
    pub written: bool,
}

/// What a save carries over from the file on disk.
struct Carried {
    /// Hash of the file's bytes.
    hash: u64,
    /// The values in it that no [`ShellConfig`] field holds.
    unknown: Option<toml::Table>,
    /// The same inside list entries, by the entry's identity.
    entries: Vec<EntryFields>,
    /// The values in it this version couldn't read
    /// ([`crate::salvage::preserved`]).
    units: Vec<crate::salvage::Repair>,
}

/// Values no [`ShellConfig`] field holds inside a list entry (a field a
/// newer version added to a widget), found again by the entry's identity:
/// entries without one can't be told apart, and theirs aren't carried.
#[derive(Clone)]
struct EntryFields {
    /// The way from the top of the file to the entry, through each list by
    /// the identity of its entry (lists inside entries too).
    at: Vec<Step>,
    fields: toml::Table,
}

/// One step of [`EntryFields::at`].
#[derive(Clone)]
enum Step {
    Key(String),
    /// The one entry of a list whose `field` is `id`.
    Entry(&'static str, String),
}

/// What `text` has that the config read from it doesn't: the values no
/// [`ShellConfig`] field holds (the file read into a config and written
/// back loses them; empty arrays and tables don't count, the schema leaves
/// its own empty ones out), and the values this version couldn't read.
/// `base` is the config as read from `text`. A file that reads as a whole
/// costs what it always did; only a damaged one is read value by value.
fn carried_over(text: &str, base: &ShellConfig) -> Option<Carried> {
    let file: toml::Table = toml::from_str(text).ok()?;
    let (config, repairs) = match toml::from_str::<ShellConfig>(text) {
        Ok(config) => (config, Vec::new()),
        Err(_) => {
            let salvaged = crate::salvage::contain(file.clone(), Some(base)).ok()?;
            (salvaged.config, salvaged.repairs)
        }
    };
    carried_from(&file, &config, &repairs, hash_bytes(text.as_bytes()))
}

/// [`carried_over`] of `file`, read (before migrations) as `config` with
/// `repairs`.
fn carried_from(
    file: &toml::Table,
    config: &ShellConfig,
    repairs: &[crate::salvage::Repair],
    hash: u64,
) -> Option<Carried> {
    use toml::Value;
    let mut known = crate::profiles::to_table(config).ok()?;
    // Read but never written: the single `[bar]` of older versions moves
    // into `[bars]` on load, and carrying it over would bring it back.
    if config.legacy_bar.is_some() {
        known.insert("bar".into(), Value::Boolean(true));
    }
    let units = crate::salvage::preserved(file, repairs);
    if !units.is_empty() {
        // A value this version couldn't read is a setting it knows: it is
        // carried as such ([`crate::salvage::restore`]), never also as an
        // unknown key that would come back after you changed it.
        let read = known.clone();
        crate::salvage::restore(&mut known, &read, &units);
    }
    let mut unknown = toml::Table::new();
    collect(file, &known, &mut unknown);
    let mut entries = Vec::new();
    collect_entries(file, &known, &mut Vec::new(), &mut entries);
    (!unknown.is_empty() || !entries.is_empty() || !units.is_empty()).then(|| Carried {
        hash,
        unknown: (!unknown.is_empty()).then_some(unknown),
        entries,
        units,
    })
}

/// The values of `file` no key of `known` (the same file read into a
/// config) holds, outside lists.
fn collect(file: &toml::Table, known: &toml::Table, out: &mut toml::Table) {
    use toml::Value;
    for (key, value) in file {
        match (known.get(key), value) {
            (Some(Value::Table(known)), Value::Table(file)) => {
                let mut inner = toml::Table::new();
                collect(file, known, &mut inner);
                if !inner.is_empty() {
                    out.insert(key.clone(), Value::Table(inner));
                }
            }
            (Some(_), _) => {}
            (None, Value::Array(items)) if items.is_empty() => {}
            (None, Value::Table(table)) if table.is_empty() => {}
            (None, value) => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
}

/// [`EntryFields`] of the entries of `file`'s lists, and of the lists in
/// those entries, each matched in `known` (the same file read into a
/// config) by its identity ([`crate::salvage::identities`]), unique there.
fn collect_entries(file: &toml::Table, known: &toml::Table, at: &mut Vec<Step>, out: &mut Vec<EntryFields>) {
    use toml::Value;
    for (key, value) in file {
        match (known.get(key), value) {
            (Some(Value::Table(known)), Value::Table(file)) => {
                at.push(Step::Key(key.clone()));
                collect_entries(file, known, at, out);
                at.pop();
            }
            (Some(Value::Array(known)), Value::Array(items)) => {
                for (item, id) in items.iter().zip(crate::salvage::identities(items)) {
                    let (Some((field, id)), Some(entry)) = (id, item.as_table()) else {
                        continue;
                    };
                    let Some(Value::Table(read)) = crate::salvage::entry(known, field, &id) else {
                        continue;
                    };
                    at.push(Step::Key(key.clone()));
                    at.push(Step::Entry(field, id));
                    let mut fields = toml::Table::new();
                    collect(entry, read, &mut fields);
                    if !fields.is_empty() {
                        out.push(EntryFields { at: at.clone(), fields });
                    }
                    collect_entries(entry, read, at, out);
                    at.pop();
                    at.pop();
                }
            }
            _ => {}
        }
    }
}

/// The table at `at` in `table`, each list entry found by its identity.
fn entry_at<'t>(table: &'t mut toml::Table, at: &[Step]) -> Option<&'t mut toml::Table> {
    let (Step::Key(first), rest) = at.split_first()? else {
        return None;
    };
    let mut value = table.get_mut(first)?;
    for step in rest {
        value = match step {
            Step::Key(key) => value.as_table_mut()?.get_mut(key)?,
            Step::Entry(field, id) => crate::salvage::entry_mut(value.as_array_mut()?, field, id)?,
        };
    }
    value.as_table_mut()
}

/// Adds `unknown` to `table` where `table` has no value of its own, and
/// returns what it added.
fn merge_unknown(table: &mut toml::Table, unknown: toml::Table) -> toml::Table {
    use toml::Value;
    let mut added = toml::Table::new();
    for (key, value) in unknown {
        match (table.get_mut(&key), value) {
            (Some(Value::Table(table)), Value::Table(unknown)) => {
                let inner = merge_unknown(table, unknown);
                if !inner.is_empty() {
                    added.insert(key, Value::Table(inner));
                }
            }
            (Some(_), _) => {}
            (None, value) => {
                added.insert(key.clone(), value.clone());
                table.insert(key, value);
            }
        }
    }
    added
}

/// Adds each of `entries` to the entry of `table` with its identity (when
/// that list still tells its entries apart), where the entry has no value
/// of its own; returns what it added.
fn merge_entries(table: &mut toml::Table, entries: &[EntryFields]) -> Vec<EntryFields> {
    let mut added = Vec::new();
    for entry in entries {
        let Some(target) = entry_at(table, &entry.at) else {
            continue;
        };
        let fields = merge_unknown(target, entry.fields.clone());
        if !fields.is_empty() {
            added.push(EntryFields { fields, ..entry.clone() });
        }
    }
    added
}

fn parse(bytes: &[u8]) -> Result<ShellConfig> {
    let text = std::str::from_utf8(bytes).context("config is not valid UTF-8")?;
    let mut cfg: ShellConfig = toml::from_str(text).context("parsing config TOML")?;
    cfg.migrate_legacy();
    crate::desktop_widgets::migrate(&mut cfg);
    crate::upgrade::upgrade(&mut cfg);
    cfg.integrations.app_themes.validate()?;
    Ok(cfg)
}

/// A config file as the store reads it ([`parse_contained`]).
struct Read {
    config: ShellConfig,
    /// The values this version couldn't read.
    repairs: Vec<crate::salvage::Repair>,
    /// What saving over the file carries over, when it needed repairs.
    carried: Option<Arc<Carried>>,
}

/// Reads config bytes as the store does: like [`parse`], but each value
/// this version can't read is contained to its own setting, which takes its
/// value in `base` (the config in use) or its default. Only text that isn't
/// TOML, or app-theme settings that don't validate, fail as a whole.
fn parse_contained(bytes: &[u8], base: Option<&ShellConfig>) -> Result<Read> {
    let text = std::str::from_utf8(bytes).context("config is not valid UTF-8")?;
    let salvaged = crate::salvage::salvage(text, base).context("parsing config TOML")?;
    // Worked out here, from the table already read, rather than on each save.
    let carried = salvaged.file.as_ref().and_then(|file| {
        carried_from(file, &salvaged.config, &salvaged.repairs, hash_bytes(bytes)).map(Arc::new)
    });
    let mut cfg = salvaged.config;
    cfg.migrate_legacy();
    crate::desktop_widgets::migrate(&mut cfg);
    crate::upgrade::upgrade(&mut cfg);
    cfg.integrations.app_themes.validate()?;
    Ok(Read {
        config: cfg,
        repairs: salvaged.repairs,
        carried,
    })
}

/// Logs each value of `path` this version couldn't read, once per process
/// (one kept in the file is met again on every read).
fn report_repairs(path: &Path, repairs: &[crate::salvage::Repair]) {
    for repair in repairs {
        if crate::salvage::first_report(&format!("{}\0{}\0{}", path.display(), repair.path(), repair.raw())) {
            tracing::warn!("{}", repair_report(path, repair));
        }
    }
}

/// What [`report_repairs`] logs: the setting and the kind of value, never
/// the value itself (a token or password can be what didn't read).
fn repair_report(path: &Path, repair: &crate::salvage::Repair) -> String {
    format!(
        "{}: this version can't read {} (a {}); it keeps its previous value or default, and the file keeps it",
        path.display(),
        repair.path(),
        repair.raw().type_str()
    )
}

/// Reads a UTF-8 text file of at most `limit` bytes. Anything larger is an
/// error rather than an allocation: user-writable folders (profiles, looks,
/// imports) may hold files of any size.
pub fn read_to_string_capped(path: &Path, limit: u64) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut text = String::new();
    // One byte past the limit tells "exactly the limit" from "too large".
    fs::File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} is larger than {limit} bytes", path.display()),
        ));
    }
    Ok(text)
}

/// Writes `contents` to `path` atomically, creating parent directories.
///
/// A symlinked file (stow, home-manager, a dotfiles repo) is written
/// through: its target gets the new contents and the link stays. The
/// file's permissions are kept (`mimeapps.list` at 0600 stays 0600).
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let target = symlink_target(path);
    let lock = mandara_theme::templates::WriteLock::new(&target)?;
    write_atomic_locked(&lock, contents).map(|_| ())
}

/// Publish under an existing read-modify-write lock and return the written inode.
/// The receipt comes from the temporary file, before another writer can replace it.
pub fn write_atomic_locked(
    lock: &mandara_theme::templates::WriteLock,
    contents: &[u8],
) -> Result<mandara_theme::templates::FileStamp> {
    let before = mandara_theme::templates::FileStamp::at(lock.target())?;
    write_atomic_checked(lock, before, contents)
}

/// Refuse a stale merge, including replacement with identical bytes.
pub fn write_atomic_checked(
    lock: &mandara_theme::templates::WriteLock,
    before: Option<mandara_theme::templates::FileStamp>,
    contents: &[u8],
) -> Result<mandara_theme::templates::FileStamp> {
    write_atomic_checked_using(lock, before, contents, publication::sync_directory)
}

fn write_atomic_checked_using(
    lock: &mandara_theme::templates::WriteLock,
    before: Option<mandara_theme::templates::FileStamp>,
    contents: &[u8],
    sync_directory: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<mandara_theme::templates::FileStamp> {
    lock.check_stamp(before)?;
    let path = lock.target();
    let permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    let dir = path
        .parent()
        .context("config path has no parent directory")?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    static NEXT_WRITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let revision = NEXT_WRITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let tmp = dir.join(format!(
        ".{file_name}.{}.{stamp}.{revision}.tmp",
        std::process::id()
    ));
    let mut temporary_created = false;
    let result = (|| {
        let mut file =
            private_temporary(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        temporary_created = true;
        file.write_all(contents)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        let written = mandara_theme::templates::FileStamp::of(&file)?;
        lock.check_stamp(before)?;
        fs::rename(&tmp, path).with_context(|| format!("renaming into {}", path.display()))?;
        temporary_created = false;
        sync_directory(dir)
            .map_err(|error| PublishedWriteError::new(path, written, error))
            .with_context(|| format!("syncing {}", dir.display()))?;
        Ok(written)
    })();
    if result.is_err()
        && temporary_created
        && let Err(error) = fs::remove_file(&tmp)
    {
        // The write's own error is the one to report.
        tracing::warn!("removing incomplete write {}: {error}", tmp.display());
    }
    if result.is_ok() {
        remove_stale_temporaries(dir, file_name, &tmp);
    }
    result
}

/// How old a temporary must be before it counts as left by a crash.
const STALE_TEMPORARY: Duration = Duration::from_secs(10 * 60);

/// Deletes `.{file_name}.*.tmp` files of earlier writes that never finished
/// (a crash between creating the temporary and renaming it). Writers hold
/// the directory lock from creating a temporary to renaming it, so an old
/// one is nobody's.
fn remove_stale_temporaries(dir: &Path, file_name: &str, current: &Path) {
    let prefix = format!(".{file_name}.");
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path == current || !name.starts_with(&prefix) || !name.ends_with(".tmp") {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= STALE_TEMPORARY);
        if stale && let Err(error) = fs::remove_file(&path) {
            tracing::debug!("removing stale temporary {}: {error}", path.display());
        }
    }
}

/// How many copies of damaged files are kept beside the config: the first
/// (the file as it was before anything of it was repaired) and the newest.
const DAMAGED_COPIES: usize = 3;

/// Deletes the copies of damaged files (`{file_name}.invalid-<hash>`) but
/// the oldest and the newest, [`DAMAGED_COPIES`] in all with `keep`, the
/// one just written.
fn remove_old_damaged_copies(config: &Path, file_name: &str, keep: &Path) {
    let Some(dir) = config.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{file_name}.invalid-");
    // Only the names `keep_damaged_copy` writes: 16 hex digits after it.
    let generated = |name: &str| {
        name.strip_prefix(&prefix)
            .is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let mut copies: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| generated(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(_, path)| path != keep)
        .collect();
    // Oldest first: the first stays, then the newest that still fit.
    copies.sort_by_key(|copy| copy.0);
    let others = DAMAGED_COPIES.saturating_sub(1);
    if copies.len() <= others {
        return;
    }
    let end = copies.len() - others.saturating_sub(1);
    for (_, path) in &copies[1..end] {
        if let Err(error) = fs::remove_file(path) {
            tracing::debug!("removing old copy {}: {error}", path.display());
        }
    }
}

/// The set of unreadable values a damaged copy is kept for.
fn copy_key(repairs: &[crate::salvage::Repair]) -> u64 {
    let mut key = String::new();
    for repair in repairs {
        key.push_str(&repair.path());
        key.push('\0');
        key.push_str(&repair.raw().to_string());
        key.push('\0');
    }
    hash_bytes(key.as_bytes())
}

/// Staging files of one process never share a name, even when an attempt
/// of an earlier process with the same pid left one behind.
static COPY_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Puts `bytes` at `copy` (private) only once all of them are written and
/// synced, so a copy under that name is always whole: a write that fails
/// (a full disk, a file size limit) leaves no copy, and the next save tries
/// again instead of taking a part of one as kept. `Ok(false)` when a copy
/// is already there that holds `bytes` or that `kept` accepts; one that
/// doesn't (empty, or part of one an earlier build left) is replaced.
///
/// Every copy is published under the directory's write lock, so while it is
/// held a copy found missing stays missing: where the filesystem has no
/// hard links (`link`), the staging file is renamed into place instead.
fn publish_copy(
    copy: &Path,
    bytes: &[u8],
    kept: impl FnOnce(&[u8]) -> bool,
    write: impl FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
    link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<bool> {
    use std::io::ErrorKind;
    let directory = copy.parent().ok_or_else(|| std::io::Error::other("copy has no parent directory"))?;
    let _lock = mandara_theme::templates::WriteLock::new(copy)?;
    let replace = match fs::symlink_metadata(copy) {
        Ok(meta) if meta.is_file() && meta.len() > 0 => {
            let existing = fs::read(copy)?;
            if existing == bytes || kept(&existing) {
                // Its publisher may have stopped before syncing the name.
                publication::sync_directory(directory)?;
                return Ok(false);
            }
            true
        }
        Ok(_) => true,
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if bytes.is_empty() {
        return Ok(false);
    }
    let name = copy.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    remove_stale_parts(directory, &name);
    let attempt = COPY_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = copy.with_file_name(format!(".{name}.{}.{attempt}.part", std::process::id()));
    let mut file = private_temporary(&part)?;
    let published = write(&mut file, bytes).and_then(|()| file.sync_all()).and_then(|()| {
        if replace {
            return fs::rename(&part, copy);
        }
        match link(&part, copy) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => match fs::symlink_metadata(copy) {
                // No hard links here: still missing under the lock.
                Err(missing) if missing.kind() == ErrorKind::NotFound => fs::rename(&part, copy),
                _ => Err(error),
            },
            linked => linked,
        }
    });
    let _ = fs::remove_file(&part);
    match published {
        Ok(()) => publication::sync_directory(directory).map(|()| true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => publication::sync_directory(directory).map(|()| false),
        Err(error) => Err(error),
    }
}

/// Staging files for `copy_name` left by a process that stopped half way:
/// while the write lock is held, no other is being written.
fn remove_stale_parts(directory: &Path, copy_name: &str) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let prefix = format!(".{copy_name}.");
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if file_name.starts_with(&prefix) && file_name.ends_with(".part") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Unpublished config bytes stay private before final permissions are restored.
fn private_temporary(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// The file a chain of symlinks at `path` ends at (even when it doesn't
/// exist yet); `path` itself when it isn't a link.
pub(crate) fn symlink_target(path: &Path) -> std::path::PathBuf {
    let mut current = path.to_path_buf();
    // A cycle never ends: give up after as many hops as Linux allows.
    for _ in 0..MAX_SYMLINK_HOPS {
        let Ok(meta) = fs::symlink_metadata(&current) else {
            break;
        };
        if !meta.file_type().is_symlink() {
            break;
        }
        let Ok(next) = fs::read_link(&current) else {
            break;
        };
        current = if next.is_absolute() {
            next
        } else {
            current.parent().map(|d| d.join(&next)).unwrap_or(next)
        };
    }
    current
}

/// Linux's `MAXSYMLINKS`.
const MAX_SYMLINK_HOPS: usize = 40;

/// Keeps a `notify` watcher alive and exposes debounced change pings.
///
/// No thread waits between changes: the first event of a burst starts a
/// short-lived timer thread that fires once the burst has been quiet for
/// the debounce interval, then exits.
pub struct ConfigWatcher {
    watcher: RecommendedWatcher,
    target: PathBuf,
    watched: Vec<PathBuf>,
    names: Arc<std::sync::Mutex<Vec<PathBuf>>>,
    rx: async_channel::Receiver<()>,
}

/// Debounce state shared by the notify callback and a burst's timer.
struct Burst {
    /// A timer thread is running for the current burst.
    pending: std::sync::atomic::AtomicBool,
    /// When the latest event of the burst arrived.
    last: std::sync::Mutex<std::time::Instant>,
}

impl ConfigWatcher {
    fn new(path: &Path, debounce: Duration) -> Result<Self> {
        use std::sync::atomic::Ordering;
        let (tx, rx) = async_channel::bounded::<()>(1);
        let target = path.to_path_buf();
        let names = Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
        let matching = names.clone();
        let burst = std::sync::Arc::new(Burst {
            pending: false.into(),
            last: std::sync::Mutex::new(std::time::Instant::now()),
        });

        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if !matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            ) {
                return;
            }
            // Editors and our own atomic writes replace the file via rename,
            // so watch the directory and match on file name.
            if !event.paths.iter().any(|path| {
                matching
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .contains(path)
            }) {
                return;
            }
            *burst.last.lock().unwrap_or_else(|e| e.into_inner()) = std::time::Instant::now();
            if burst.pending.swap(true, Ordering::AcqRel) {
                return;
            }
            let (timer_burst, timer_tx) = (burst.clone(), tx.clone());
            let spawned = std::thread::Builder::new()
                .name("mandara-config-debounce".into())
                .spawn(move || {
                    let (burst, tx) = (timer_burst, timer_tx);
                    // Coalesce bursts (editors write several events per save).
                    loop {
                        std::thread::sleep(debounce);
                        let quiet = burst
                            .last
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .elapsed()
                            >= debounce;
                        if quiet {
                            break;
                        }
                    }
                    burst.pending.store(false, Ordering::Release);
                    let _ = tx.try_send(());
                });
            if spawned.is_err() {
                burst.pending.store(false, Ordering::Release);
                let _ = tx.try_send(());
            }
        })?;
        let mut result = Self {
            watcher,
            target,
            watched: Vec::new(),
            names,
            rx,
        };
        result.refresh()?;
        Ok(result)
    }

    /// Follow retargeted dotfile links as well as atomic writes to their targets.
    pub fn refresh(&mut self) -> Result<()> {
        self.refresh_with(|watcher, path| watcher.unwatch(path).map_err(Into::into))
    }

    fn refresh_with(
        &mut self,
        mut unwatch: impl FnMut(&mut notify::RecommendedWatcher, &Path) -> Result<()>,
    ) -> Result<()> {
        let mut paths = Vec::new();
        let mut path = self.target.clone();
        for _ in 0..MAX_SYMLINK_HOPS {
            paths.push(path.clone());
            let Ok(next) = fs::read_link(&path) else {
                break;
            };
            path = if next.is_absolute() {
                next
            } else {
                path.parent()
                    .context("config link has no parent")?
                    .join(next)
            };
        }
        let mut parents = Vec::new();
        for path in &paths {
            let parent = path
                .parent()
                .context("config path has no parent")?
                .to_path_buf();
            if !parents.contains(&parent) {
                parents.push(parent);
            }
        }
        for path in &parents {
            if !self.watched.contains(path) {
                self.watcher.watch(path, RecursiveMode::NonRecursive)?;
            }
        }
        for path in &self.watched {
            if !parents.contains(path)
                && let Err(error) = unwatch(&mut self.watcher, path)
            {
                tracing::debug!("unwatching {}: {error:#}", path.display());
            }
        }
        *self.names.lock().unwrap_or_else(|error| error.into_inner()) = paths;
        self.watched = parents;
        Ok(())
    }

    pub fn receiver(&self) -> async_channel::Receiver<()> {
        self.rx.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unpublished_configuration_is_never_group_or_world_readable() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private.tmp");
        let temporary = super::private_temporary(&path).unwrap();
        assert_eq!(
            temporary.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
        assert!(
            super::private_temporary(&path).is_err(),
            "an existing temporary is never followed or truncated"
        );
    }

    #[test]
    fn a_new_widget_list_moves_the_depth_clock_at_once() {
        use crate::desktop_widgets::{Anchor, ClockFace, ClockWidget, DesktopWidget, Placement, WidgetKind};
        let root = tempfile::tempdir().unwrap();
        let mut store = ConfigStore::open(root.path().join("config.toml")).unwrap();
        store.update(|c| {
            c.desktop.widgets.migrated = true;
            c.desktop.widgets.items = vec![DesktopWidget {
                id: "depth-clock".into(),
                enabled: true,
                kind: WidgetKind::Clock(ClockWidget { face: ClockFace::Stacked, ..Default::default() }),
                place: Placement { anchor: Anchor::TopLeft, x: 0.25, y: 0.125, ..Default::default() },
                plain: None,
            }];
        });
        let wallpaper = &store.get().wallpaper;
        assert_eq!((wallpaper.desktop_clock, wallpaper.clock_x, wallpaper.clock_y), (true, 0.25, 0.125));
    }

    #[test]
    fn a_file_with_unreadable_values_is_loaded_value_by_value_and_saved_with_a_copy() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        // A bad enum value, as after a downgrade, next to settings that still fit.
        let damaged =
            "[bar]\nheight = 31.0\nlayout = \"from-the-future\"\n[general]\nclock_24h = false\n";
        fs::write(&path, damaged).unwrap();
        let mut store = ConfigStore::open(&path).unwrap();
        let repaired = store
            .repaired()
            .expect("the store says it repaired the file")
            .clone();
        assert_eq!(repaired.dropped, ["bar.layout"]);
        assert_eq!(
            fs::read_to_string(&repaired.backup).unwrap(),
            damaged,
            "the original is kept as it was"
        );
        assert_eq!(store.get().bar().height, 31.0);
        assert!(!store.get().general.clock_24h);
        // Saving is not disabled any more.
        store.update(|c| c.bar_mut().height = 33.0);
        store.flush().unwrap();
        let saved = ConfigStore::open(&path).unwrap();
        assert!(saved.repaired().is_none());
        assert_eq!(saved.get().bar().height, 33.0);
        assert_eq!(fs::read_to_string(&repaired.backup).unwrap(), damaged);
        // Text that isn't TOML still can't be loaded: defaults, never saved over the file.
        fs::write(&path, "not = [toml").unwrap();
        let mut broken = ConfigStore::open(&path).unwrap();
        assert!(broken.repaired().is_none());
        broken.update(|c| c.bar_mut().height = 40.0);
        assert!(broken.flush().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "not = [toml");
    }

    /// What a newer Mandara might write for a choice this one doesn't have.
    const FUTURE_LAYOUT: &str = "from-a-newer-mandara";

    fn file_table(path: &Path) -> toml::Table {
        toml::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    /// The file a newer version wrote: our own save with a newer layout.
    fn write_newer(path: &Path, edit: impl FnOnce(&mut toml::Table)) {
        let mut table = file_table(path);
        table["bars"]["main"]
            .as_table_mut()
            .unwrap()
            .insert("layout".into(), toml::Value::String(FUTURE_LAYOUT.into()));
        edit(&mut table);
        fs::write(path, toml::to_string(&table).unwrap()).unwrap();
    }

    /// After a rollback: a newer value in one setting, keys this version
    /// doesn't know, edits in others. Everything else loads and saves, and
    /// upgrading again finds the newer value and keys still in the file.
    #[test]
    fn a_newer_value_and_unknown_keys_survive_loading_editing_and_saving() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        drop(ConfigStore::open(&path).unwrap());
        write_newer(&path, |table| {
            table["bars"]["main"]
                .as_table_mut()
                .unwrap()
                .insert("future_option".into(), "kept".into());
            table.insert(
                "holograms".into(),
                toml::Value::Table(toml::Table::from_iter([("brightness".into(), 7.into())])),
            );
            table["motion"]
                .as_table_mut()
                .unwrap()
                .insert("mass".into(), 2.0.into());
        });
        let mut store = ConfigStore::open(&path).unwrap();
        let repaired = store.repaired().expect("the store says what it repaired").clone();
        assert_eq!(repaired.dropped, ["bars.main.layout"]);
        assert_eq!(store.get().bar().layout, BarLayout::default());
        assert_eq!(store.get().motion.mass, 2.0, "the rest of the file applies");
        store.update(|c| {
            c.bar_mut().height = 33.0;
            c.general.clock_24h = false;
        });
        store.flush().unwrap();
        let after = file_table(&path);
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        assert_eq!(after["bars"]["main"]["height"].as_float(), Some(33.0));
        assert_eq!(after["bars"]["main"]["future_option"].as_str(), Some("kept"));
        assert_eq!(after["holograms"]["brightness"].as_integer(), Some(7));
        assert_eq!(after["general"]["clock_24h"].as_bool(), Some(false));
        // The next save over the file it just wrote reuses what it worked
        // out, and still carries the value over.
        assert!(store.carried.as_ref().is_some_and(|carried| Some(carried.hash) == store.disk_hash));
        store.update(|c| c.motion.stiffness = 300.0);
        store.flush().unwrap();
        let after = file_table(&path);
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        assert_eq!(after["holograms"]["brightness"].as_integer(), Some(7));
        assert_eq!(after["motion"]["stiffness"].as_float(), Some(300.0));
        // A second save, after the file was read back, keeps them too.
        let mut again = ConfigStore::open(&path).unwrap();
        assert_eq!(again.repaired().unwrap().dropped, ["bars.main.layout"]);
        assert!(repaired.new);
        assert!(
            !again.repaired().unwrap().new,
            "the same value met again is neither copied nor announced again"
        );
        assert_eq!(again.get().bar().height, 33.0);
        again.update(|c| c.motion.mass = 3.0);
        again.flush().unwrap();
        let after = file_table(&path);
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        assert_eq!(after["holograms"]["brightness"].as_integer(), Some(7));
        assert_eq!(after["motion"]["mass"].as_float(), Some(3.0));
        // Picking a layout here replaces the newer one.
        again.update(|c| c.bar_mut().layout = BarLayout::Notch);
        again.flush().unwrap();
        assert_eq!(file_table(&path)["bars"]["main"]["layout"].as_str(), Some("notch"));
        assert!(ConfigStore::open(&path).unwrap().repaired().is_none());
    }

    /// A copy per set of unreadable values: the first and the newest are kept.
    #[test]
    fn only_the_first_and_newest_copies_of_damaged_files_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let unrelated = root.path().join("notes.toml.invalid-1");
        fs::write(&unrelated, "mine").unwrap();
        // Yours, with a name like ours: never removed.
        let notes = root.path().join("config.toml.invalid-notes");
        fs::write(&notes, "mine").unwrap();
        fs::File::options()
            .write(true)
            .open(&notes)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_032))
            .unwrap();
        let mut backups = Vec::new();
        for height in 30..36 {
            fs::write(
                &path,
                format!("[bars.main]\nlayout = \"{FUTURE_LAYOUT}-{height}\"\n"),
            )
            .unwrap();
            let store = ConfigStore::open(&path).unwrap();
            assert!(store.repaired().unwrap().new);
            backups.push(store.repaired().unwrap().backup.clone());
            // Distinct modification times, oldest first.
            let at = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 + height);
            fs::File::options()
                .write(true)
                .open(backups.last().unwrap())
                .unwrap()
                .set_modified(at)
                .unwrap();
        }
        let left: Vec<bool> = backups.iter().map(|backup| backup.exists()).collect();
        assert_eq!(left, [true, false, false, false, true, true]);
        assert!(unrelated.exists(), "other files are not ours");
        assert!(notes.exists(), "a file named like a copy is not ours either");
    }

    /// A file you deleted carries nothing over: the next save writes your
    /// settings, without the old file's newer values or unknown keys.
    #[test]
    fn a_deleted_file_carries_nothing_into_the_next_save() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        drop(ConfigStore::open(&path).unwrap());
        write_newer(&path, |table| {
            table.insert("holograms".into(), toml::Value::Table(toml::Table::from_iter([("brightness".into(), 7.into())])));
        });
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.motion.mass = 2.0);
        store.flush().unwrap();
        assert_eq!(file_table(&path)["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        fs::remove_file(&path).unwrap();
        store.update(|c| c.motion.mass = 3.0);
        store.flush().unwrap();
        let after = file_table(&path);
        assert_ne!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        assert!(!after.contains_key("holograms"));
        assert_eq!(after["motion"]["mass"].as_float(), Some(3.0));
    }

    /// A setting whose value didn't read, which you set since and then
    /// cleared, stays cleared: its old value isn't carried as an unknown key.
    #[test]
    fn a_setting_you_changed_never_gets_its_unreadable_value_back() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        drop(ConfigStore::open(&path).unwrap());
        write_newer(&path, |table| {
            table.insert("studio".into(), FUTURE_LAYOUT.into());
        });
        let mut store = ConfigStore::open(&path).unwrap();
        assert!(store.get().studio.is_none());
        store.update(|c| c.studio = Some(Box::default()));
        store.flush().unwrap();
        assert!(file_table(&path)["studio"].is_table(), "your Look");
        // Follow the shell: no Look at all.
        store.update(|c| c.studio = None);
        store.flush().unwrap();
        let after = file_table(&path);
        assert!(!after.contains_key("studio"), "{:?}", after.get("studio"));
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT), "the other value stays");
    }

    /// A value a reload meets that a save can't write back (the single
    /// `[bar]` moves into `[bars]`) is in a copy before anything is saved.
    #[test]
    fn a_save_over_a_damaged_file_keeps_a_copy_first() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        let damaged = format!("[bar]\nheight = 33.0\nlayout = \"{FUTURE_LAYOUT}\"\n");
        fs::write(&path, &damaged).unwrap();
        store.update(|c| c.motion.mass = 2.0);
        store.flush().unwrap();
        let copies: Vec<String> = fs::read_dir(root.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("config.toml.invalid-"))
            .map(|entry| fs::read_to_string(entry.path()).unwrap())
            .collect();
        assert_eq!(copies, [damaged], "the file as it was");
        assert_eq!(store.get().bar().height, 33.0, "the rest of it applies");
    }

    /// A field a newer version added to a list entry stays in that entry,
    /// found again by its id, while that entry is still there.
    #[test]
    fn a_newer_field_in_a_list_entry_survives_a_save() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| {
            c.desktop.widgets.items.push(crate::desktop_widgets::DesktopWidget {
                id: "monitor-1".into(),
                kind: crate::desktop_widgets::WidgetKind::Monitor(Default::default()),
                ..Default::default()
            });
        });
        store.flush().unwrap();
        for damaged in [true, false] {
            let mut table = file_table(&path);
            let items = table["desktop"]["widgets"]["items"].as_array_mut().unwrap();
            let monitor = items.iter_mut().find(|item| item["id"].as_str() == Some("monitor-1")).unwrap();
            monitor.as_table_mut().unwrap().insert("future_option".into(), "kept".into());
            fs::write(&path, toml::to_string(&table).unwrap()).unwrap();
            if damaged {
                write_newer(&path, |_| {});
            }
            let mut store = ConfigStore::open(&path).unwrap();
            store.update(|c| c.motion.mass += 1.0);
            store.flush().unwrap();
            let after = file_table(&path);
            let items = after["desktop"]["widgets"]["items"].as_array().unwrap();
            let monitor = items.iter().find(|item| item["id"].as_str() == Some("monitor-1")).unwrap();
            assert_eq!(monitor["future_option"].as_str(), Some("kept"), "damaged: {damaged}");
        }
        // Gone with its entry.
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.desktop.widgets.items.retain(|widget| widget.id != "monitor-1"));
        store.flush().unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("future_option"));
    }

    /// The shell tells you about a copy once, even when a setup check or
    /// Studio opened the file (and made the copy) first.
    #[test]
    fn a_copy_is_announced_once_whoever_made_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        fs::write(&path, format!("[bars.main]\nlayout = \"{FUTURE_LAYOUT}\"\n")).unwrap();
        let first = ConfigStore::open(&path).unwrap().repaired().unwrap().clone();
        assert!(first.new && !first.announced());
        let shell = ConfigStore::open(&path).unwrap().repaired().unwrap().clone();
        assert!(!shell.new, "the copy is already there");
        assert!(!shell.announced(), "but nobody told you yet");
        shell.mark_announced().unwrap();
        assert!(ConfigStore::open(&path).unwrap().repaired().unwrap().announced());
    }

    /// A copy whose write fails leaves nothing under the copy's name, so
    /// the next save makes it again instead of taking it as kept.
    #[test]
    fn a_copy_is_published_only_once_it_is_whole() {
        let root = tempfile::tempdir().unwrap();
        let copy = root.path().join("config.toml.invalid-0123456789abcdef");
        let full = |_: &mut fs::File, _: &[u8]| Err(std::io::Error::from_raw_os_error(27));
        let link = |part: &Path, copy: &Path| fs::hard_link(part, copy);
        let never = |_: &[u8]| false;
        assert!(publish_copy(&copy, b"[bar]\n", never, full, link).is_err());
        assert!(!copy.exists(), "no part of a copy under its name");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0, "nor anywhere else");
        let write = |file: &mut fs::File, bytes: &[u8]| file.write_all(bytes);
        assert!(publish_copy(&copy, b"[bar]\n", never, write, link).unwrap());
        assert_eq!(fs::read(&copy).unwrap(), b"[bar]\n");
        assert!(!publish_copy(&copy, b"[bar]\n", never, write, link).unwrap(), "kept once");
        // What a failed write of an earlier version left is made again.
        fs::write(&copy, "").unwrap();
        assert!(publish_copy(&copy, b"[bar]\n", never, write, link).unwrap());
        assert_eq!(fs::read(&copy).unwrap(), b"[bar]\n");
    }

    /// A copy an earlier build left that doesn't hold the set is replaced;
    /// one that does (other bytes, the same unreadable values) is kept.
    #[test]
    fn an_old_copy_is_relied_on_only_when_it_holds_the_set() {
        let root = tempfile::tempdir().unwrap();
        let copy = root.path().join("config.toml.invalid-0123456789abcdef");
        let write = |file: &mut fs::File, bytes: &[u8]| file.write_all(bytes);
        let link = |part: &Path, copy: &Path| fs::hard_link(part, copy);
        fs::write(&copy, "[ba").unwrap();
        assert!(publish_copy(&copy, b"[bar]\n", |_| false, write, link).unwrap());
        assert_eq!(fs::read(&copy).unwrap(), b"[bar]\n", "the partial one replaced");
        fs::write(&copy, "[bar]\n# edited\n").unwrap();
        assert!(!publish_copy(&copy, b"[bar]\n", |_| true, write, link).unwrap());
        assert_eq!(fs::read(&copy).unwrap(), b"[bar]\n# edited\n", "kept");
        // Through the store: a part of the copy for this set is replaced.
        let path = root.path().join("config.toml");
        let text = format!("[general]\nlanguage = \"en\"\nlock_screen = \"{FUTURE_LAYOUT}\"\n");
        fs::write(&path, &text).unwrap();
        let first = ConfigStore::open(&path).unwrap().repaired().unwrap().backup.clone();
        fs::write(&first, &text[..10]).unwrap();
        let store = ConfigStore::open(&path).unwrap();
        let again = store.repaired().unwrap();
        assert!(again.new, "made again");
        assert_eq!(fs::read_to_string(&again.backup).unwrap(), text);
        fs::write(&path, format!("{text}# a comment\n")).unwrap();
        assert!(!ConfigStore::open(&path).unwrap().repaired().unwrap().new, "the same set");
    }

    /// Where the filesystem has no hard links, the copy is renamed into
    /// place, never over one that is there; staging files are never shared.
    #[test]
    fn a_copy_is_published_without_hard_links() {
        let root = tempfile::tempdir().unwrap();
        let copy = root.path().join("config.toml.invalid-0123456789abcdef");
        let write = |file: &mut fs::File, bytes: &[u8]| file.write_all(bytes);
        let unsupported = |_: &Path, _: &Path| Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
        let stale = root.path().join(format!(".config.toml.invalid-0123456789abcdef.{}.part", std::process::id()));
        fs::write(&stale, "half").unwrap();
        assert!(publish_copy(&copy, b"[bar]\n", |_| false, write, unsupported).unwrap());
        assert_eq!(fs::read(&copy).unwrap(), b"[bar]\n");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1, "no staging file left, stale or new");
        assert!(!publish_copy(&copy, b"[bar]\n", |_| false, write, unsupported).unwrap());
    }

    /// Fields a newer version added inside a list inside a list entry
    /// (a display profile's outputs) survive a save, by each one's identity.
    #[test]
    fn a_newer_field_in_a_nested_list_entry_survives_a_save() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| {
            let output = |name: &str| crate::outputs::OutputConfig { name: name.into(), ..Default::default() };
            c.displays.profiles = vec![crate::outputs::DisplayProfile {
                id: "work".into(),
                name: "Work".into(),
                outputs: vec![output("DP-1"), output("HDMI-A-1")],
            }];
        });
        store.flush().unwrap();
        let mut table = file_table(&path);
        let outputs = table["displays"]["profiles"][0]["outputs"].as_array_mut().unwrap();
        outputs[0].as_table_mut().unwrap().insert("future_option".into(), "kept".into());
        fs::write(&path, toml::to_string(&table).unwrap()).unwrap();
        write_newer(&path, |_| {});
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.motion.mass += 1.0);
        store.flush().unwrap();
        let after = file_table(&path);
        let outputs = after["displays"]["profiles"][0]["outputs"].as_array().unwrap();
        let dp = outputs.iter().find(|output| output["name"].as_str() == Some("DP-1")).unwrap();
        assert_eq!(dp["future_option"].as_str(), Some("kept"));
        let hdmi = outputs.iter().find(|output| output["name"].as_str() == Some("HDMI-A-1")).unwrap();
        assert!(hdmi.get("future_option").is_none(), "not moved to a neighbour");
    }

    /// The same through a save: every behaviour stays in the file, the
    /// anonymous ones after a named one too, also on the save after that.
    #[test]
    fn a_partly_named_list_survives_unrelated_saves() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let text = "[[idle.behaviors]]\nname = \"sleep\"\ncommand = \"suspend\"\npower = \"later\"\n\
                    [[idle.behaviors]]\nname = \"dim\"\ncommand = \"dim\"\npower = \"later\"\n\
                    [[idle.behaviors]]\nname = \"dim\"\ncommand = \"dim more\"\n";
        fs::write(&path, text).unwrap();
        let original = file_table(&path)["idle"]["behaviors"].clone();
        let mut store = ConfigStore::open(&path).unwrap();
        for mass in [2.0, 3.0] {
            store.update(|c| c.motion.mass = mass);
            store.flush().unwrap();
            assert_eq!(file_table(&path)["idle"]["behaviors"], original, "save at mass {mass}");
        }
    }

    /// The log names the setting and the kind of value, never the value.
    #[test]
    fn an_unreadable_value_is_never_logged() {
        let text = "[bars.main]\nlayout = \"hunter2-secret\"\n";
        let read = parse_contained(text.as_bytes(), None).unwrap();
        let report = repair_report(Path::new("/c/config.toml"), &read.repairs[0]);
        assert!(report.contains("bars.main.layout") && report.contains("a string"), "{report}");
        assert!(!report.contains("hunter2"), "{report}");
    }

    /// Unsaved edits merge into a file a newer version just wrote, instead
    /// of the save failing to read it.
    #[test]
    fn a_dirty_save_merges_into_a_file_with_a_newer_value() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.bar_mut().layout = BarLayout::Hairline);
        store.flush().unwrap();
        store.update(|c| c.bar_mut().height = 40.0);
        write_newer(&path, |table| {
            table["motion"]
                .as_table_mut()
                .unwrap()
                .insert("mass".into(), 2.0.into());
        });
        store.flush().unwrap();
        assert!(!store.is_dirty());
        assert_eq!(
            store.get().bar().layout,
            BarLayout::Hairline,
            "the layout in use stays"
        );
        assert_eq!(store.get().motion.mass, 2.0);
        let after = file_table(&path);
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        assert_eq!(after["bars"]["main"]["height"].as_float(), Some(40.0));
        assert_eq!(after["motion"]["mass"].as_float(), Some(2.0));
    }

    /// One process chose the shortcuts menu while another switched its rows
    /// off: together they would open a menu with nothing in it.
    #[test]
    fn two_edits_never_add_up_to_an_empty_menu() {
        use crate::surfaces::BarRightClick;
        for reload in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("config.toml");
            let mut mine = ConfigStore::open(&path).unwrap();
            mine.update(|c| c.bar_mut().height = 41.0);
            mine.flush().unwrap();
            let mut other = ConfigStore::open(&path).unwrap();
            other.update(|c| c.bar_mut().right_click = BarRightClick::Menu);
            other.flush().unwrap();
            mine.update(|c| (0..c.bar_menu.items().len()).for_each(|row| c.bar_menu.set_enabled(row, false)));
            assert_eq!(mine.get().bar().right_click, BarRightClick::MainMenu);
            if reload {
                mine.reload_from_disk().unwrap();
            } else {
                mine.flush().unwrap();
            }
            assert_eq!(mine.get().bar().right_click, BarRightClick::None, "reloaded: {reload}");
        }
    }

    /// The graceful restart saves before it replies and again before it
    /// hands over, both through a background save; a newer value on disk
    /// must not stop either.
    #[test]
    fn the_restart_save_works_over_a_file_with_a_newer_value() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut shell = ConfigStore::open(&path).unwrap();
        shell.update(|c| c.motion.stiffness = 310.0);
        write_newer(&path, |table| {
            table["general"]
                .as_table_mut()
                .unwrap()
                .insert("clock_24h".into(), false.into());
        });
        let saved = shell.save_request().unwrap().write().unwrap();
        shell.finish_save(saved).unwrap();
        assert!(!shell.is_dirty(), "nothing is left for the second check");
        assert!(shell.save_request().is_none());
        assert!(!shell.get().general.clock_24h, "the newer file's edits apply");
        // Edits made while the reply is sent are saved by the second check.
        shell.update(|c| c.motion.damping = 30.0);
        let saved = shell.save_request().unwrap().write().unwrap();
        shell.finish_save(saved).unwrap();
        assert!(!shell.is_dirty());
        let after = file_table(&path);
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        assert_eq!(after["motion"]["stiffness"].as_float(), Some(310.0));
        assert_eq!(after["motion"]["damping"].as_float(), Some(30.0));
    }

    /// The file watcher applies a newer Studio's save, all but the value
    /// this version can't read, which keeps the value in use.
    #[test]
    fn a_reload_applies_everything_but_the_newer_value() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.bar_mut().layout = BarLayout::Micro);
        store.flush().unwrap();
        write_newer(&path, |table| {
            table["motion"]
                .as_table_mut()
                .unwrap()
                .insert("mass".into(), 2.5.into());
        });
        let read = store.reload_request().read().unwrap();
        assert_eq!(store.finish_reload(read).unwrap(), ReloadOutcome::Changed);
        assert_eq!(store.get().motion.mass, 2.5);
        assert_eq!(store.get().bar().layout, BarLayout::Micro);
        assert!(!store.is_dirty(), "nothing of ours to save");
        // Text that isn't TOML is still refused as a whole.
        fs::write(&path, "not = [toml").unwrap();
        assert!(store.reload_from_disk().is_err());
        assert_eq!(store.get().motion.mass, 2.5);
    }

    #[test]
    fn saving_keeps_settings_this_version_does_not_know() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.bar_mut().height = 30.0);
        store.flush().unwrap();
        // A newer version added a section, and a key inside a known one.
        let text = fs::read_to_string(&path).unwrap();
        let text = text.replacen(
            "[bars.main]\n",
            "[bars.main]\nfuture_option = \"kept\"\n",
            1,
        ) + "\n[holograms]\nbrightness = 7\n[holograms.deep]\nflag = true\n";
        fs::write(&path, text).unwrap();
        store.reload_from_disk().unwrap();
        store.update(|c| c.bar_mut().height = 32.0);
        store.flush().unwrap();
        let after: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after["bars"]["main"]["height"].as_float(), Some(32.0));
        assert_eq!(
            after["bars"]["main"]["future_option"].as_str(),
            Some("kept")
        );
        assert_eq!(after["holograms"]["brightness"].as_integer(), Some(7));
        assert_eq!(after["holograms"]["deep"]["flag"].as_bool(), Some(true));
        assert_eq!(ConfigStore::open(&path).unwrap().get().bar().height, 32.0);
    }

    /// An edit of the saved file decides from what is on disk (a change
    /// another process saved is what it sees), writes only what it
    /// accepted, and keeps settings this version doesn't know.
    #[test]
    fn editing_the_saved_file_decides_from_the_file_itself() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        // Another process (the shell) saved a height this copy hasn't seen.
        let mut other = ConfigStore::open(&path).unwrap();
        other.update(|c| c.bar_mut().height = 41.0);
        other.flush().unwrap();
        fs::write(&path, fs::read_to_string(&path).unwrap() + "\n[holograms]\nbrightness = 7\n").unwrap();
        let bytes = fs::read(&path).unwrap();
        // A refusal writes nothing, nor does an edit that changes nothing.
        let refused = edit_file(&path, |c| if c.bar().height == 41.0 { Err("seen") } else { Ok(()) }).unwrap();
        assert_eq!(refused, Err("seen"), "the edit sees the saved file, not this copy");
        assert_eq!(edit_file(&path, |_| Ok::<_, ()>(5)).unwrap(), Ok(Edited { out: 5, written: false }));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let edited = edit_file(&path, |c| {
            c.bar_mut().opacity = 0.7;
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
        assert!(edited.written);
        let after: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after["holograms"]["brightness"].as_integer(), Some(7));
        let saved = ConfigStore::open(&path).unwrap();
        assert_eq!((saved.get().bar().height, saved.get().bar().opacity), (41.0, 0.7));
        // The copy that didn't write it takes it from the file like any edit.
        assert_eq!(store.reload_from_disk().unwrap(), ReloadOutcome::Changed);
        assert_eq!(store.get().bar().opacity, 0.7);
    }

    /// An offline edit keeps what a live save keeps: a newer Mandara's
    /// value this version can't read, and a newer field in a list entry.
    #[test]
    fn editing_the_saved_file_keeps_a_newer_value_and_entry_field() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| {
            c.desktop.widgets.items.push(crate::desktop_widgets::DesktopWidget {
                id: "monitor-1".into(),
                kind: crate::desktop_widgets::WidgetKind::Monitor(Default::default()),
                ..Default::default()
            });
        });
        store.flush().unwrap();
        let mut table = file_table(&path);
        let items = table["desktop"]["widgets"]["items"].as_array_mut().unwrap();
        let monitor = items.iter_mut().find(|item| item["id"].as_str() == Some("monitor-1")).unwrap();
        monitor.as_table_mut().unwrap().insert("future_option".into(), "kept".into());
        fs::write(&path, toml::to_string(&table).unwrap()).unwrap();
        write_newer(&path, |_| {});
        let edited = edit_file(&path, |c| {
            c.motion.mass += 1.0;
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
        assert!(edited.written);
        let after = file_table(&path);
        assert_eq!(after["bars"]["main"]["layout"].as_str(), Some(FUTURE_LAYOUT));
        let items = after["desktop"]["widgets"]["items"].as_array().unwrap();
        let monitor = items.iter().find(|item| item["id"].as_str() == Some("monitor-1")).unwrap();
        assert_eq!(monitor["future_option"].as_str(), Some("kept"));
        let saved = ConfigStore::open(&path).unwrap();
        assert_eq!(saved.get().motion.mass, store.get().motion.mass + 1.0);
    }

    #[test]
    fn saving_needs_no_second_lock_file_and_clears_old_temporaries() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        let stale = root.path().join(".config.toml.1.2.3.tmp");
        let fresh = root.path().join(".config.toml.4.5.6.tmp");
        let unrelated = root.path().join(".other.toml.1.2.3.tmp");
        for file in [&stale, &fresh, &unrelated] {
            fs::write(file, "half").unwrap();
        }
        let old = std::time::SystemTime::now() - STALE_TEMPORARY - Duration::from_secs(60);
        for file in [&stale, &unrelated] {
            fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        // A real change: setting the default value again would leave the store clean and skip the write.
        store.update(|c| c.bar_mut().height = 34.0);
        store.flush().unwrap();
        assert!(!root.path().join("config.toml.lock").exists());
        assert!(!stale.exists(), "a temporary left by a crash goes");
        assert!(
            fresh.exists(),
            "a recent one may belong to a writer in flight"
        );
        assert!(unrelated.exists(), "other files' temporaries are not ours");
    }

    #[test]
    fn capped_reads_refuse_large_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("big.toml");
        fs::write(&path, "x".repeat(100)).unwrap();
        assert_eq!(read_to_string_capped(&path, 100).unwrap().len(), 100);
        assert_eq!(
            read_to_string_capped(&path, 99).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn a_file_changed_after_merging_is_kept_then_merged_on_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|config| config.bar_mut().height = 30.0);
        store.flush().unwrap();
        store.update(|config| config.bar_mut().height = 32.0);
        let mut edited = store.get().clone();
        edited.bar_mut().height = 34.0;
        edited.compositor.manage = !edited.compositor.manage;
        let bytes = toml::to_string_pretty(&edited).unwrap();
        assert!(
            store
                .flush_with(|| fs::write(&path, &bytes).map_err(Into::into))
                .is_err()
        );
        assert_eq!(ConfigStore::open(&path).unwrap().get().bar().height, 34.0);
        assert!(store.is_dirty());
        store.flush().unwrap();
        let saved = ConfigStore::open(&path).unwrap();
        assert_eq!(saved.get().bar().height, 32.0);
        assert_eq!(saved.get().compositor.manage, edited.compositor.manage);
    }

    use super::*;
    use crate::schema::BarLayout;
    use mandara_theme::ThemeSource;

    /// Dotfile managers symlink files like `mimeapps.list`: a write goes to
    /// the link's target, the link stays, and the mode is kept.
    #[test]
    fn atomic_writes_follow_symlinks_and_keep_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("dotfiles");
        fs::create_dir_all(&repo).unwrap();
        let real = repo.join("mimeapps.list");
        fs::write(&real, "[Default Applications]\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let config = dir.path().join("config");
        fs::create_dir_all(&config).unwrap();
        let link = config.join("mimeapps.list");
        std::os::unix::fs::symlink("../dotfiles/mimeapps.list", &link).unwrap();
        write_atomic(&link, b"[Default Applications]\ntext/plain=gedit.desktop\n").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link survives"
        );
        assert!(
            fs::read_to_string(&real).unwrap().contains("gedit"),
            "the target has the new contents"
        );
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A dangling link creates its target; a plain new file still works.
        let dangling = config.join("new.list");
        std::os::unix::fs::symlink(repo.join("new.list"), &dangling).unwrap();
        write_atomic(&dangling, b"x").unwrap();
        assert_eq!(fs::read_to_string(repo.join("new.list")).unwrap(), "x");
        let plain = config.join("sub/plain.toml");
        write_atomic(&plain, b"y").unwrap();
        assert_eq!(fs::read_to_string(&plain).unwrap(), "y");
        // A link cycle doesn't hang.
        let (a, b) = (config.join("a"), config.join("b"));
        std::os::unix::fs::symlink(&b, &a).unwrap();
        std::os::unix::fs::symlink(&a, &b).unwrap();
        let _ = write_atomic(&a, b"z");
    }

    #[test]
    fn a_queued_save_merges_into_a_retargeted_dotfile_without_touching_its_old_target() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.toml");
        let new = dir.path().join("new.toml");
        ConfigStore::open(&old).unwrap();
        let mut other = ConfigStore::open(&new).unwrap();
        other.update(|config| config.bar_mut().height = 37.0);
        other.flush().unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&old, &link).unwrap();
        let mut store = ConfigStore::open(&link).unwrap();
        store.update(|config| config.bar_mut().opacity = 0.7);
        let request = store.save_request().unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&new, &link).unwrap();
        request.write().unwrap();
        assert_eq!(ConfigStore::open(&new).unwrap().get().bar().height, 37.0);
        assert_eq!(ConfigStore::open(&new).unwrap().get().bar().opacity, 0.7);
        assert_ne!(ConfigStore::open(&old).unwrap().get().bar().opacity, 0.7);
        assert_eq!(std::fs::read_link(link).unwrap(), new);
    }

    #[test]
    fn creates_defaults_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");
        let store = ConfigStore::open(&path).unwrap();
        assert!(path.exists());
        // A new config starts with the depth clock as a desktop widget.
        let mut fresh = ShellConfig::default();
        crate::desktop_widgets::migrate(&mut fresh);
        assert_eq!(*store.get(), fresh);
        let reopened = ConfigStore::open(&path).unwrap();
        assert_eq!(*reopened.get(), fresh);
    }

    #[test]
    fn update_is_in_memory_until_flush() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        assert!(store.update(|c| c.bar_mut().layout = BarLayout::ContiguousIsland));
        assert!(store.is_dirty());
        assert!(
            !store.update(|c| c.bar_mut().layout = BarLayout::ContiguousIsland),
            "no-op update reports unchanged"
        );
        assert_eq!(
            ConfigStore::open(&path).unwrap().get().bar().layout,
            BarLayout::MinimalEdge
        );
        store.flush().unwrap();
        assert!(!store.is_dirty());
        assert_eq!(
            ConfigStore::open(&path).unwrap().get().bar().layout,
            BarLayout::ContiguousIsland
        );
    }

    #[test]
    fn flushing_before_restart_preserves_the_whole_preference_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|cfg| {
            cfg.theme.mode = crate::ThemeMode::Light;
            cfg.theme.source = ThemeSource::Preset {
                preset: "pharos-night".into(),
            };
            cfg.theme.adjustments.hue_shift = 11.0;
            cfg.bar_mut().height = 37.0;
            cfg.bar_mut().left = vec!["workspaces".into(), "launcher".into()];
            cfg.sidebar.width = 431.0;
            cfg.sidebar.look.card_padding = 19.0;
            cfg.side_bars.enabled = true;
            cfg.typography.studio_font = "JetBrains Mono".into();
            cfg.typography.scale = 1.15;
            cfg.plugins.enabled = vec!["notes".into(), "todo".into()];
            cfg.plugins.disabled = vec!["weather".into()];
            cfg.plugins.settings.insert(
                "notes".into(),
                [(
                    "text".into(),
                    toml::Value::String("Keep this preference".into()),
                )]
                .into_iter()
                .collect(),
            );
            cfg.audio.overamplify = false;
            cfg.notifications.compact = true;
            let place = &mut cfg.desktop.widgets.items[0].place;
            place.x = -0.13;
            place.y = -0.23;
            place.scale = 0.73;
            place.rotation = 13.0;
            // The legacy clock mirrors its widget geometry when loaded.
            crate::desktop_widgets::migrate(cfg);
        });
        let expected = store.snapshot();
        assert_ne!(ConfigStore::open(&path).unwrap().get(), expected.as_ref());
        store.flush().unwrap();
        assert_eq!(ConfigStore::open(&path).unwrap().get(), expected.as_ref());
        assert!(!store.is_dirty());
    }

    #[test]
    fn self_writes_are_ignored_and_external_edits_apply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        assert_eq!(store.reload_from_disk().unwrap(), ReloadOutcome::Unchanged);

        fs::write(
            &path,
            "[theme.source]\nkind = \"preset\"\npreset = \"montaza-twilight\"\n\n[motion]\nstiffness = 400.0\n",
        )
        .unwrap();
        assert_eq!(store.reload_from_disk().unwrap(), ReloadOutcome::Changed);
        assert_eq!(
            store.get().theme.source,
            ThemeSource::Preset {
                preset: "montaza-twilight".into()
            }
        );
        assert_eq!(store.get().motion.stiffness, 400.0);
        // Untouched sections keep defaults.
        assert_eq!(store.get().motion.damping, 24.0);
        assert_eq!(
            store.get().bar().center,
            vec!["clock".to_string(), "media".to_string()]
        );
    }

    /// Off and back on, marked once.
    fn cycle(store: &mut ConfigStore, id: &str) {
        store.update(|c| c.plugins.disabled.push(id.into()));
        store.update(|c| c.plugins.disabled.retain(|d| d != id));
    }

    /// Lets the clock move on, so a switch-off made next is marked later.
    fn tick() {
        std::thread::sleep(std::time::Duration::from_micros(2));
    }

    fn mark(store: &ConfigStore) -> u64 {
        store.get().plugins.switch_offs("maintenance")
    }

    /// A switch-off marked by another writer survives an unsaved local
    /// off-and-on, even one made from the same mark: replaying local edits
    /// onto the newer file never lowers a mark, so the reload sees it grow
    /// (and Studio lets go of the page).
    #[test]
    fn a_stale_local_mark_cannot_hide_a_newer_one_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut other = ConfigStore::open(&path).unwrap();
        let mut studio = ConfigStore::open(&path).unwrap();
        assert_eq!(mark(&studio), 0);
        cycle(&mut studio, "maintenance");
        let seen = mark(&studio);
        assert!(seen > 0);
        assert!(studio.is_dirty());
        // The other writer, still at mark 0, switches it off and on once.
        tick();
        cycle(&mut other, "maintenance");
        other.flush().unwrap();
        assert_eq!(studio.reload_from_disk().unwrap(), ReloadOutcome::Changed, "the mark moved");
        let latest = mark(&studio);
        assert!(latest > seen, "Studio sees the second switch-off");
        studio.flush().unwrap();
        assert_eq!(mark(&ConfigStore::open(&path).unwrap()), latest);

        // A background read finishing after a local off-and-on.
        let request = studio.reload_request();
        tick();
        cycle(&mut studio, "maintenance");
        let mine = mark(&studio);
        assert!(mine > latest);
        tick();
        cycle(&mut other, "maintenance");
        other.flush().unwrap();
        let loaded = request.read().unwrap();
        assert_eq!(studio.finish_reload(loaded).unwrap(), ReloadOutcome::Changed);
        assert!(mark(&studio) > mine);
        assert_eq!(mark(&studio), mark(&other));
    }

    /// A whole-file replacement keeping the counts takes them from the file
    /// it replaces, not from the config it was given.
    #[test]
    fn a_replacement_keeps_the_switch_off_counts_of_the_file_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut other = ConfigStore::open(&path).unwrap();
        for _ in 0..3 {
            cycle(&mut other, "maintenance");
        }
        other.flush().unwrap();
        let mut stale = ShellConfig::default();
        stale.plugins.switch_offs.insert("maintenance".into(), 2);
        stale.plugins.switch_offs.insert("performance".into(), 1);
        stale.bar_mut().height = 29.0;
        replace_file_keeping_switch_offs(&path, &stale).unwrap();
        let replaced = ConfigStore::open(&path).unwrap();
        assert_eq!(replaced.get().plugins.switch_offs, other.get().plugins.switch_offs);
        assert_eq!(replaced.get().bar().height, 29.0, "the rest is replaced");
        replace_file(&path, &stale).unwrap();
        assert_eq!(ConfigStore::open(&path).unwrap().get().plugins.switch_offs, stale.plugins.switch_offs, "a plain replacement writes what it is given");
    }

    /// A rewrite (repair) builds on the file as it is under the lock, not
    /// on an earlier read: a switch-off saved after that read stays.
    #[test]
    fn a_rewrite_builds_on_the_file_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut other = ConfigStore::open(&path).unwrap();
        other.flush().unwrap();
        let earlier = fs::read_to_string(&path).unwrap();
        cycle(&mut other, "maintenance");
        other.flush().unwrap();
        let read = rewrite_file(&path, |text| {
            let mut config = parse_text(text).unwrap();
            config.bar_mut().height = 29.0;
            (config, text.to_owned())
        })
        .unwrap();
        assert_ne!(read, earlier, "the file as the other writer left it");
        let rewritten = ConfigStore::open(&path).unwrap();
        assert_eq!(mark(&rewritten), mark(&other));
        assert!(mark(&rewritten) > 0);
        assert_eq!(rewritten.get().bar().height, 29.0);
        // A file that can't be read gives the rewrite nothing to build on.
        let missing = dir.path().join("missing/config.toml");
        assert_eq!(rewrite_file(&missing, |text| (ShellConfig::default(), text.to_owned())).unwrap(), "");
        assert!(missing.exists());
    }

    #[test]
    fn an_older_shell_save_cannot_undo_pending_studio_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut shell = ConfigStore::open(&path).unwrap();
        let mut studio = ConfigStore::open(&path).unwrap();
        shell.update(|c| c.bar_mut().height = 35.0);
        studio.update(|c| c.bar_mut().height = 41.0);
        shell.flush().unwrap();
        studio.reload_from_disk().unwrap();
        assert_eq!(studio.get().bar().height, 41.0);
        assert!(studio.is_dirty(), "the latest edit still needs saving");
        studio.flush().unwrap();
        assert_eq!(ConfigStore::open(&path).unwrap().get().bar().height, 41.0);
    }

    #[test]
    fn a_flush_merges_display_changes_even_before_the_file_watcher_fires() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut shell = ConfigStore::open(&path).unwrap();
        let mut studio = ConfigStore::open(&path).unwrap();
        studio.update(|c| c.desktop.widgets.items.clear());
        shell.update(|c| {
            c.compositor.outputs.push(crate::outputs::OutputConfig {
                name: "DP-1".into(),
                scale: Some(1.25),
                ..Default::default()
            })
        });
        shell.flush().unwrap();
        studio.flush().unwrap();
        let reopened = ConfigStore::open(&path).unwrap();
        assert!(reopened.get().desktop.widgets.items.is_empty());
        assert_eq!(reopened.get().compositor.outputs[0].scale, Some(1.25));
    }

    /// Studio renames a profile while a command saves one by that name.
    #[test]
    fn profiles_named_alike_at_once_get_a_name_each() {
        use crate::outputs::DisplayProfile;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut shell = ConfigStore::open(&path).unwrap();
        shell.update(|c| c.displays.profiles.push(DisplayProfile::new("Home".into(), Vec::new())));
        shell.flush().unwrap();
        let mut studio = ConfigStore::open(&path).unwrap();
        studio.update(|c| c.displays.profiles[0].name = "Desk".into());
        shell.update(|c| c.displays.profiles.push(DisplayProfile::new("Desk".into(), Vec::new())));
        shell.flush().unwrap();
        studio.flush().unwrap();
        let names = |s: &ConfigStore| s.get().displays.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&ConfigStore::open(&path).unwrap()), ["Desk 2", "Desk"]);
        assert_eq!(names(&studio), ["Desk 2", "Desk"]);
    }

    #[test]
    fn simultaneous_writers_merge_under_one_file_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut first = ConfigStore::open(&path).unwrap();
        let mut second = ConfigStore::open(&path).unwrap();
        first.update(|config| config.bar_mut().height = 41.0);
        second.update(|config| config.motion.mass = 2.0);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            let other = barrier.clone();
            scope.spawn(move || {
                other.wait();
                first.flush().unwrap();
            });
            scope.spawn(move || {
                barrier.wait();
                second.flush().unwrap();
            });
        });
        let reopened = ConfigStore::open(path).unwrap();
        assert_eq!(reopened.get().bar().height, 41.0);
        assert_eq!(reopened.get().motion.mass, 2.0);
    }

    #[test]
    fn a_background_save_completion_preserves_later_edits_and_disk_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut studio = ConfigStore::open(&path).unwrap();
        let mut shell = ConfigStore::open(&path).unwrap();
        studio.update(|config| config.bar_mut().height = 40.0);
        let queued = studio.save_request().unwrap();
        studio.update(|config| config.bar_mut().height = 43.0);
        shell.update(|config| config.motion.mass = 2.0);
        shell.flush().unwrap();
        assert!(studio.finish_save(queued.write().unwrap()).unwrap());
        assert_eq!(studio.get().bar().height, 43.0);
        assert_eq!(studio.get().motion.mass, 2.0);
        assert!(studio.is_dirty());
        studio.flush().unwrap();
        assert_eq!(ConfigStore::open(path).unwrap().get(), studio.get());
    }

    #[test]
    fn broken_file_keeps_previous_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|c| c.motion.mass = 2.0);
        store.flush().unwrap();
        fs::write(&path, "this is = = not toml").unwrap();
        assert!(store.reload_from_disk().is_err());
        assert_eq!(store.get().motion.mass, 2.0);
        // Opening a broken file falls back to defaults without clobbering it.
        let mut reopened = ConfigStore::open(&path).unwrap();
        assert_eq!(*reopened.get(), ShellConfig::default());
        reopened.update(|c| c.theme.mode = crate::ThemeMode::Light);
        assert!(
            reopened.flush().is_err(),
            "an edit must not save defaults over the original preferences"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "this is = = not toml");
        fs::write(&path, "[theme]\nmode = \"light\"\n\n[motion]\nmass = 3.0\n").unwrap();
        reopened.reload_from_disk().unwrap();
        reopened.update(|c| c.bar_mut().height = 37.0);
        reopened.flush().unwrap();
        let repaired = ConfigStore::open(&path).unwrap();
        assert_eq!(repaired.get().theme.mode, crate::ThemeMode::Light);
        assert_eq!(repaired.get().motion.mass, 3.0);
        assert_eq!(repaired.get().bar().height, 37.0);
    }

    #[test]
    fn background_reload_keeps_new_local_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        let request = store.reload_request();
        let mut external = ConfigStore::open(&path).unwrap();
        external.update(|config| config.motion.mass = 3.0);
        external.flush().unwrap();
        let read = request.read().unwrap();
        store.update(|config| config.motion.stiffness = 220.0);
        assert_eq!(store.finish_reload(read).unwrap(), ReloadOutcome::Changed);
        assert_eq!(
            (store.get().motion.mass, store.get().motion.stiffness),
            (3.0, 220.0)
        );
        assert!(store.is_dirty());
    }

    #[test]
    fn stale_permission_files_cannot_restore_an_old_request_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut store = ConfigStore::open(&path).unwrap();
        store.update(|config| {
            config.plugins.set_granted("gallery", "files.folders", true);
        });
        store.flush().unwrap();
        let old = fs::read(&path).unwrap();
        store.update(|config| {
            config
                .plugins
                .set_granted("gallery", "files.folders", false);
        });
        store.update(|config| {
            config.plugins.set_granted("gallery", "files.folders", true);
        });
        store.flush().unwrap();
        fs::write(&path, old).unwrap();
        store.reload_from_disk().unwrap();
        assert_eq!(store.get().plugins.grants["gallery"].generation, 3);
        store.flush().unwrap();
        assert_eq!(
            ConfigStore::open(&path).unwrap().get().plugins.grants["gallery"].generation,
            3
        );
    }

    #[test]
    fn watcher_follows_symlink_targets_and_retargeting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let target = first.join("prefs.toml");
        fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let store = ConfigStore::open(&path).unwrap();
        let mut watcher = store.watch(Duration::from_millis(10)).unwrap();
        let rx = watcher.receiver();
        let changed = || {
            (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                rx.try_recv().is_ok()
            })
        };
        write_atomic(&target, b"[motion]\nmass = 3.0\n").unwrap();
        assert!(changed());
        fs::remove_file(&path).unwrap();
        let next = second.join("settings.toml");
        fs::write(&next, "").unwrap();
        std::os::unix::fs::symlink(&next, &path).unwrap();
        assert!(changed());
        watcher.refresh().unwrap();
        while rx.try_recv().is_ok() {}
        write_atomic(&next, b"[motion]\nmass = 4.0\n").unwrap();
        assert!(changed());
    }

    #[test]
    fn watcher_reports_external_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = ConfigStore::open(&path).unwrap();
        let watcher = store.watch(Duration::from_millis(30)).unwrap();
        let rx = watcher.receiver();
        std::thread::sleep(Duration::from_millis(50));
        fs::write(&path, "[motion]\nmass = 3.0\n").unwrap();
        let got = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            rx.try_recv().is_ok()
        });
        assert!(got, "watcher did not fire");
    }
    #[test]
    fn failed_unwatch_does_not_leave_retargeted_configuration_names_stale() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let next = root.path().join("next");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&next).unwrap();
        let link = root.path().join("config");
        let original = old.join("config");
        let replacement = next.join("config");
        fs::write(&original, "personal").unwrap();
        fs::write(&replacement, "next").unwrap();
        std::os::unix::fs::symlink(&original, &link).unwrap();
        let mut watcher = ConfigWatcher::new(&link, Duration::ZERO).unwrap();
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&replacement, &link).unwrap();
        fs::remove_file(&original).unwrap();
        fs::remove_dir(&old).unwrap();
        let mut attempted = false;
        watcher
            .refresh_with(|_, path| {
                assert_eq!(path, old);
                attempted = true;
                anyhow::bail!("injected stale-watch failure")
            })
            .unwrap();
        assert!(attempted);
        assert!(watcher.watched.contains(&next));
        assert!(!watcher.watched.contains(&old));
        assert!(watcher.names.lock().unwrap().contains(&replacement));
        watcher.refresh().unwrap();
    }
}
