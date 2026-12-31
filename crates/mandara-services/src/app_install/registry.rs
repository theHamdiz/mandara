//! Every app Mandara installed, with every file it wrote:
//! `~/.local/share/mandara/apps/registry.toml`. The uninstaller reads it
//! to remove exactly those files (to the Trash) and nothing else.
//!
//! Skwir, the Files app, shares this record: on a Mandara desktop it lists
//! the apps it installs here. Where it found no Mandara it kept a record of
//! its own, of the same shape, which is read as well. So a write takes the
//! lock both programs take, keeps what it doesn't know, and never replaces
//! a record it can't read.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use mandara_i18n::tf;

use super::detect::{Family, Format};

const REGISTRY_FILE: &str = "registry.toml";
/// Held (`flock`) while a record is read and written again, by Mandara and
/// Skwir alike.
pub(super) const LOCK_FILE: &str = ".registry.lock";

/// The records last read for badges.
static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

struct Cached {
    data_home: PathBuf,
    /// When each record was written, in [`Installer::ALL`]'s order.
    written: [Option<SystemTime>; Installer::ALL.len()],
    apps: Vec<Entry>,
}

/// Whose record an app is in.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Installer {
    #[default]
    Mandara,
    /// Skwir's own record, from before there was a Mandara.
    Skwir,
}

impl Installer {
    const ALL: [Self; 2] = [Self::Mandara, Self::Skwir];

    fn root(self, data_home: &Path) -> PathBuf {
        match self {
            Self::Mandara => apps_root(data_home),
            Self::Skwir => data_home.join("skwir").join("applications"),
        }
    }

    fn file(self, data_home: &Path) -> PathBuf {
        self.root(data_home).join(REGISTRY_FILE)
    }
}

/// One installed app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub family: Option<Family>,
    pub format: Option<Format>,
    /// The file it was installed from (name only) and its SHA-256.
    #[serde(default)]
    pub source_file: String,
    #[serde(default)]
    pub sha256: String,
    /// Seconds since the epoch.
    #[serde(default)]
    pub installed_at: u64,
    /// `mandara-obsidian` (no `.desktop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_file: Option<PathBuf>,
    /// The app's own folder (rootless installs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Every path Mandara wrote: the folder, the entry, icons, the shim.
    #[serde(default)]
    pub paths: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shim: Option<PathBuf>,
    /// Flatpak app id / native package name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak_user: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// What another program wrote about it, written back as it was.
    #[serde(flatten)]
    pub rest: toml::Table,
    /// Whose record it was read from.
    #[serde(skip)]
    pub installer: Installer,
}

impl Entry {
    /// Whether it is Flatpak app `id`, installed for this user only or for
    /// everyone.
    fn is_flatpak(&self, id: &str, user: bool) -> bool {
        self.flatpak.as_deref() == Some(id) && self.flatpak_user.is_none_or(|u| u == user)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default, rename = "app")]
    pub apps: Vec<Entry>,
    #[serde(flatten)]
    pub rest: toml::Table,
}

/// `$XDG_DATA_HOME/mandara/apps`.
pub fn apps_root(data_home: &Path) -> PathBuf {
    data_home.join("mandara").join("apps")
}

pub fn path(data_home: &Path) -> PathBuf {
    apps_root(data_home).join(REGISTRY_FILE)
}

/// Mandara's own registry, empty when there is none.
pub fn read(data_home: &Path) -> Result<Registry, String> {
    read_of(Installer::Mandara, data_home)
}

fn read_of(installer: Installer, data_home: &Path) -> Result<Registry, String> {
    let file = installer.file(data_home);
    let unread = |e: String| tf("The list of installed apps can't be read, so it was left alone: {error}", &[("error", &format!("{}: {e}", file.display()))]);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Registry::default()),
        Err(e) => return Err(unread(e.to_string())),
    };
    let mut reg: Registry = toml::from_str(&text).map_err(|e| unread(e.message().to_string()))?;
    for app in &mut reg.apps {
        app.installer = installer;
    }
    Ok(reg)
}

/// Mandara's own registry (empty when missing or unreadable).
pub fn load(data_home: &Path) -> Registry {
    load_of(Installer::Mandara, data_home)
}

fn load_of(installer: Installer, data_home: &Path) -> Registry {
    read_of(installer, data_home).unwrap_or_else(|e| {
        tracing::warn!("{e}");
        Registry::default()
    })
}

/// Writes atomically (temp file + rename).
fn save(dir: &Path, reg: &Registry) -> Result<(), String> {
    let text = toml::to_string_pretty(reg).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".{REGISTRY_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(REGISTRY_FILE)).map_err(|e| e.to_string())
}

/// Applies `f` to a record under its lock and saves it. One that can't be
/// read stays as it is.
fn update(installer: Installer, data_home: &Path, f: impl FnOnce(&mut Registry)) -> Result<(), String> {
    let dir = installer.root(data_home);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(LOCK_FILE)).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let mut reg = read_of(installer, data_home)?;
    f(&mut reg);
    save(&dir, &reg)
}

/// Adds `entry` to Mandara's registry, replacing one with the same id.
pub fn record(data_home: &Path, entry: Entry) -> Result<(), String> {
    update(Installer::Mandara, data_home, |reg| {
        reg.apps.retain(|e| e.id != entry.id);
        reg.apps.push(entry);
        reg.apps.sort_by_key(|a| a.name.to_lowercase());
    })
}

/// The first recorded app that `wanted` accepts, through a cache keyed on
/// when the records were written (cheap enough to ask for every app in a
/// list).
pub fn find(data_home: &Path, wanted: impl Fn(&Entry) -> bool) -> Option<Entry> {
    let written = Installer::ALL.map(|i| std::fs::metadata(i.file(data_home)).and_then(|m| m.modified()).ok());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !cache.as_ref().is_some_and(|c| c.data_home == data_home && c.written == written) {
        *cache = Some(Cached { data_home: data_home.to_path_buf(), written, apps: installed(data_home) });
    }
    cache.as_ref().and_then(|c| c.apps.iter().find(|e| wanted(e)).cloned())
}

/// The entry that installed desktop file `desktop` (by path or desktop id).
pub fn by_desktop(data_home: &Path, desktop: &Path) -> Option<Entry> {
    let stem = desktop.file_stem().map(|s| s.to_string_lossy());
    find(data_home, |e| e.desktop_file.as_deref() == Some(desktop) || (e.desktop_id.is_some() && e.desktop_id.as_deref() == stem.as_deref() && e.desktop_file.as_ref().is_some_and(|f| f.file_name() == desktop.file_name())))
}

/// The commands written for Flatpak app `id`, installed for this user only
/// or for everyone: each record may have one of its own.
pub fn flatpak_shims(data_home: &Path, id: &str, user: bool) -> Vec<PathBuf> {
    let mut shims: Vec<PathBuf> = installed(data_home).into_iter().filter(|e| e.is_flatpak(id, user)).filter_map(|e| e.shim).collect();
    shims.sort();
    shims.dedup();
    shims
}

/// Drops the entry that owns `desktop` (after an uninstall) from the record
/// it is in, or else those of Flatpak / package `name` from both: each may
/// have written down the same one.
pub fn forget(data_home: &Path, desktop: &Path, name: &str, user: bool) -> Result<bool, String> {
    if let Some(entry) = by_desktop(data_home, desktop) {
        update(entry.installer, data_home, |reg| reg.apps.retain(|e| e.id != entry.id))?;
        return Ok(true);
    }
    if name.is_empty() {
        return Ok(false);
    }
    let gone = |e: &Entry| e.is_flatpak(name, user) || e.package.as_deref() == Some(name);
    let mut found = false;
    for installer in Installer::ALL {
        if load_of(installer, data_home).apps.iter().any(gone) {
            update(installer, data_home, |reg| reg.apps.retain(|e| !gone(e)))?;
            found = true;
        }
    }
    Ok(found)
}

/// Every recorded app: Mandara's, then those in Skwir's own record.
pub fn installed(data_home: &Path) -> Vec<Entry> {
    Installer::ALL.into_iter().flat_map(|i| load_of(i, data_home).apps).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_finds_and_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let desktop = data.join("applications/mandara-hello.desktop");
        let entry = Entry { id: "hello".into(), name: "Hello".into(), family: Some(Family::AppImage), desktop_id: Some("mandara-hello".into()), desktop_file: Some(desktop.clone()), ..Default::default() };
        record(data, entry.clone()).unwrap();
        record(data, Entry { version: "2".into(), ..entry.clone() }).unwrap();
        assert_eq!(installed(data).len(), 1, "same id replaces");
        assert_eq!(by_desktop(data, &desktop).unwrap().version, "2");
        assert!(forget(data, &desktop, "", true).unwrap());
        assert!(installed(data).is_empty());
        assert!(!forget(data, &desktop, "", true).unwrap());
    }

    fn write(file: &Path, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn what_skwir_wrote_stays_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        write(&path(data), "made_by = \"skwir\"\n\n[[app]]\nid = \"kite\"\nname = \"Kite\"\nfamily = \"portable\"\nformat = \"zip\"\nprogram = \"/home/me/kite\"\n");
        record(data, Entry { id: "hello".into(), name: "Hello".into(), ..Default::default() }).unwrap();
        let text = std::fs::read_to_string(path(data)).unwrap();
        assert!(text.contains("made_by = \"skwir\"") && text.contains("program = \"/home/me/kite\""), "{text}");
        let ids: Vec<String> = installed(data).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["hello", "kite"]);
    }

    #[test]
    fn a_damaged_record_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        write(&path(data), "[[app]\nbroken");
        let said = record(data, Entry { id: "hello".into(), name: "Hello".into(), ..Default::default() }).unwrap_err();
        assert!(said.contains(REGISTRY_FILE), "{said}");
        assert_eq!(std::fs::read_to_string(path(data)).unwrap(), "[[app]\nbroken");
        assert!(read(data).is_err() && installed(data).is_empty());
    }

    #[test]
    fn a_write_waits_for_the_other_program() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        std::fs::create_dir_all(apps_root(&data)).unwrap();
        let held = std::fs::File::create(apps_root(&data).join(LOCK_FILE)).unwrap();
        held.lock().unwrap();
        let theirs = data.clone();
        let writing = std::thread::spawn(move || record(&theirs, Entry { id: "hello".into(), name: "Hello".into(), ..Default::default() }));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!path(&data).exists(), "waits for the lock");
        write(&path(&data), "[[app]]\nid = \"kite\"\nname = \"Kite\"\n");
        drop(held);
        writing.join().unwrap().unwrap();
        assert_eq!(installed(&data).len(), 2, "nothing the other wrote is lost");
    }

    #[test]
    fn apps_in_skwirs_own_record_are_found_and_forgotten_there() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let desktop = data.join("applications/skwir-kite.desktop");
        let own = Installer::Skwir.file(data);
        write(&own, &format!("[[app]]\nid = \"kite\"\nname = \"Kite\"\nfamily = \"app-image\"\nformat = \"app-image\"\ndesktop_id = \"skwir-kite\"\ndesktop_file = {desktop:?}\n"));
        record(data, Entry { id: "kite".into(), name: "Kite of Mandara's".into(), ..Default::default() }).unwrap();
        assert_eq!(by_desktop(data, &desktop).unwrap().installer, Installer::Skwir);
        assert!(forget(data, &desktop, "", true).unwrap());
        assert!(!std::fs::read_to_string(&own).unwrap().contains("kite"));
        assert_eq!(installed(data).len(), 1, "Mandara's of the same id stays");
    }

    #[test]
    fn a_flatpak_in_both_records_leaves_both() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let (maps, desktop) = ("org.gnome.Maps", data.join("applications/org.gnome.Maps.desktop"));
        let entry = |shim: &str, user| Entry { id: maps.into(), name: "Maps".into(), flatpak: Some(maps.into()), flatpak_user: Some(user), shim: Some(shim.into()), ..Default::default() };
        let own = |user| update(Installer::Skwir, data, |reg| reg.apps = vec![entry("/bin/maps-files", user)]).unwrap();
        own(true);
        record(data, entry("/bin/maps", true)).unwrap();
        assert_eq!(flatpak_shims(data, maps, true), [PathBuf::from("/bin/maps"), PathBuf::from("/bin/maps-files")]);
        assert!(forget(data, &desktop, maps, true).unwrap());
        assert!(installed(data).is_empty() && flatpak_shims(data, maps, true).is_empty());

        // The one installed for everyone is another.
        own(false);
        record(data, entry("/bin/maps", true)).unwrap();
        assert_eq!(flatpak_shims(data, maps, true), [PathBuf::from("/bin/maps")]);
        assert!(forget(data, &desktop, maps, true).unwrap());
        assert_eq!(installed(data).len(), 1);
        assert!(!forget(data, &desktop, "", true).unwrap());
    }
}
