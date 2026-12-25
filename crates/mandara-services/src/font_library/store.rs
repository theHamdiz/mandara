//! The fonts Mandara installed: one folder per family below
//! `$XDG_DATA_HOME/fonts/mandara/library`, each with a receipt.
//!
//! A family is put together in a staging folder, receipt included, and
//! appears in the font folder with one rename: other programs see all of it
//! or nothing, and a crash leaves no half-installed family. The receipt
//! lists every file with its size and hash. Removing deletes exactly the
//! files it lists, when they are still the ones installed; a file someone
//! changed or added stays.
//!
//! The shell and Studio are two processes, so changes to the folder are
//! made under a file lock.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use mandara_i18n::{t, tf};
use serde::{Deserialize, Serialize};

use super::verify;

/// The receipt in a family's folder; the leading dot keeps fontconfig away.
const RECEIPT: &str = ".mandara-font.json";
const STAGING: &str = ".staging";
/// Ends the names of files in a family being put together: a program that
/// looks for fonts in hidden folders too doesn't take them for some.
const PART: &str = ".part";
const LOCK: &str = ".lock";
/// Version of the receipt.
const VERSION: u32 = 1;
/// Largest receipt read.
const MAX_RECEIPT: u64 = 4 << 20;
/// A staging folder this old belongs to a process that is gone.
const STAGING_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Longest file and folder names given.
const MAX_FOLDER: usize = 60;
const MAX_FILE_NAME: usize = 120;
const MAX_EXTENSION: usize = 12;
/// Bytes of a folder name's fingerprint.
const FINGERPRINT_BYTES: usize = 4;
/// Folders inside folders looked into for fonts.
const MAX_DEPTH: usize = 8;
/// Space left free on the disk besides what is installed.
const SPARE_SPACE: u64 = 64 << 20;
/// The name a downloaded licence gets, whatever its source calls it.
pub const LICENSE: &str = "LICENSE.txt";
/// The source of fonts installed from the person's own files.
pub const FROM_FILES: &str = "file";

/// A file a receipt lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// Not a font: the licence that came with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub license: bool,
}

/// An installed family: the receipt.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub version: u32,
    /// The name its source lists it under.
    pub family: String,
    /// The source's id ([`FROM_FILES`] for the person's own).
    pub source: String,
    pub source_name: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub designer: String,
    #[serde(default)]
    pub license: String,
    /// The family names the font files call themselves: what pickers show.
    pub names: Vec<String>,
    #[serde(default)]
    pub installed_at: u64,
    pub files: Vec<InstalledFile>,
    /// The family's folder name; not stored.
    #[serde(skip)]
    pub folder: String,
}

impl Installed {
    /// Bytes of the font files.
    pub fn size(&self) -> u64 {
        self.files.iter().filter(|f| !f.license).map(|f| f.size).sum()
    }

    /// The font files' names.
    pub fn fonts(&self) -> impl Iterator<Item = &InstalledFile> {
        self.files.iter().filter(|f| !f.license)
    }
}

/// The library's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    root: PathBuf,
    /// Bytes always left free on the disk.
    pub(super) spare: u64,
}

impl Default for Store {
    fn default() -> Self {
        Self::at(mandara_config::paths::data_home().join("fonts").join("mandara").join("library"))
    }
}

/// One plain file or folder name.
fn plain(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) && !name.contains('/')
}

/// The start of `text`, at most `max` bytes of it.
fn cut(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// `name` as a file name: letters, digits and a few marks, a bounded
/// length, the extension kept, never hidden.
pub fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let safe: String = base.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ',' | '+' | ' ') { c } else { '_' }).collect();
    let safe = safe.trim_start_matches(['.', ' ']).trim_end();
    let (stem, ext) = safe.rsplit_once('.').unwrap_or((safe, ""));
    let ext = cut(ext, MAX_EXTENSION);
    let stem = if stem.is_empty() { "font" } else { cut(stem, MAX_FILE_NAME - ext.len()) };
    if ext.is_empty() { stem.into() } else { format!("{stem}.{ext}") }
}

/// A folder name for `family`.
fn folder_name(family: &str) -> String {
    let mut out = String::new();
    for c in family.chars() {
        if c.is_alphanumeric() && out.len() + c.len_utf8() <= MAX_FOLDER {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') && out.len() < MAX_FOLDER {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() { "font".into() } else { out.into() }
}

/// A few digits that stand for exactly these files.
fn fingerprint(files: &[InstalledFile]) -> String {
    use sha2::Digest as _;
    let mut hash = sha2::Sha256::new();
    for file in files {
        for part in [&file.name, &file.sha256] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    crate::models::hex(&hash.finalize()[..FINGERPRINT_BYTES])
}

/// The folder name for the files of `receipt`.
fn name_for(receipt: &Installed) -> String {
    format!("{}-{}", folder_name(&receipt.family), fingerprint(&receipt.files))
}

/// Whether [`Store::commit`] gave `folder` its name, for these very files.
/// A copy the person made has the receipt too, and is theirs.
fn placed(folder: &str, receipt: &Installed) -> bool {
    folder.strip_prefix(&name_for(receipt)).is_some_and(|rest| {
        rest.is_empty() || rest.strip_prefix('-').is_some_and(|n| !n.starts_with('0') && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Deletes what is in `dir` under a name that begins with `prefix`, when
/// it hasn't changed for a day: its process ended halfway.
pub(super) fn sweep(dir: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten().filter(|e| e.file_name().as_encoded_bytes().starts_with(prefix.as_bytes())) {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age > STAGING_AGE) {
            let _ = if meta.is_dir() { std::fs::remove_dir_all(entry.path()) } else { std::fs::remove_file(entry.path()) };
        }
    }
}

/// `name`, or `name-2`, `name-3`… until `free` says so.
fn unused(name: &str, mut free: impl FnMut(&str) -> bool) -> String {
    if free(name) {
        return name.into();
    }
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    (2u32..).map(|n| format!("{stem}-{n}{ext}")).find(|candidate| free(candidate)).unwrap_or_else(|| name.into())
}

/// A family being put together; dropping it throws it away.
pub struct Staged {
    dir: tempfile::TempDir,
    names: HashSet<String>,
    pub receipt: Installed,
}

impl Staged {
    /// A path to write a new file called like `name` to, and the name it
    /// will have once the family is in place.
    pub fn slot(&mut self, name: &str) -> (PathBuf, String) {
        let name = unused(&file_name(name), |n| !self.names.contains(&n.to_lowercase()));
        self.names.insert(name.to_lowercase());
        (self.part(&name), name)
    }

    fn part(&self, name: &str) -> PathBuf {
        self.dir.path().join(format!("{name}{PART}"))
    }

    /// Only the folder, for files that aren't sorted into families yet.
    pub fn into_dir(self) -> tempfile::TempDir {
        self.dir
    }

    /// Lists a finished file in the receipt.
    pub fn add(&mut self, file: InstalledFile) {
        self.receipt.files.push(file);
    }

    /// Notes the family names a font file has.
    pub fn name(&mut self, family: &str) {
        if !self.receipt.names.iter().any(|n| n == family) {
            self.receipt.names.push(family.into());
        }
    }
}

/// What removing a family left behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// The names pickers no longer have from this family.
    pub names: Vec<String>,
    /// Files that stay because someone changed or added them.
    pub kept: Vec<PathBuf>,
}

impl Store {
    pub fn at(root: PathBuf) -> Self {
        Self { root, spare: SPARE_SPACE }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn lock(&self) -> Result<File, String> {
        std::fs::create_dir_all(&self.root).map_err(|e| self.failed(&e))?;
        let file = File::options().create(true).truncate(false).write(true).open(self.root.join(LOCK)).map_err(|e| self.failed(&e))?;
        file.lock().map_err(|e| self.failed(&e))?;
        Ok(file)
    }

    /// Whether `bytes` more fit on the disk; asked before they are written.
    pub fn room_for(&self, bytes: u64) -> Result<(), String> {
        match rustix::fs::statvfs(&self.root) {
            Ok(disk) if disk.f_bavail.saturating_mul(disk.f_frsize) < bytes.saturating_add(self.spare) => Err(t("There isn't enough free space for this font").into()),
            _ => Ok(()),
        }
    }

    fn failed(&self, e: &std::io::Error) -> String {
        tf("Couldn't write {path}: {error}", &[("path", &self.root.display()), ("error", e)])
    }

    /// Changes whenever a family comes or goes, from any process.
    pub fn stamp(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.root).and_then(|m| m.modified()).ok()
    }

    fn read(&self, folder: &str) -> Option<Installed> {
        use std::io::Read as _;
        let dir = self.root.join(folder);
        if !std::fs::symlink_metadata(&dir).ok()?.is_dir() {
            return None;
        }
        let mut text = Vec::new();
        open_file(&dir.join(RECEIPT)).ok()?.take(MAX_RECEIPT).read_to_end(&mut text).ok()?;
        let mut receipt: Installed = serde_json::from_slice(&text).ok()?;
        receipt.files.retain(|f| plain(&f.name) && f.name != RECEIPT);
        receipt.folder = folder.into();
        (receipt.version == VERSION && placed(folder, &receipt)).then_some(receipt)
    }

    /// Every installed family, by name.
    pub fn installed(&self) -> Vec<Installed> {
        let Ok(entries) = std::fs::read_dir(&self.root) else { return Vec::new() };
        let mut out: Vec<Installed> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).filter_map(|name| self.read(&name)).collect();
        out.sort_by(|a, b| super::catalog::compare_names(&a.family, &b.family).then_with(|| a.source.cmp(&b.source)));
        out
    }

    /// Every font file in the folder, the ones someone put there by hand
    /// included. Links aren't followed: fonts behind one are known by their
    /// real path.
    pub fn font_files(&self) -> Vec<PathBuf> {
        let (mut out, mut folders) = (Vec::new(), vec![(self.root.clone(), 0)]);
        while let Some((folder, depth)) = folders.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let (name, Ok(kind)) = (entry.file_name(), entry.file_type()) else { continue };
                if name.as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                if kind.is_dir() && depth < MAX_DEPTH {
                    folders.push((entry.path(), depth + 1));
                } else if kind.is_file() && super::index::font_extension(&name.to_string_lossy()).is_some() {
                    out.push(entry.path());
                }
            }
        }
        out
    }

    /// Starts putting a family together.
    pub fn stage(&self, receipt: Installed) -> Result<Staged, String> {
        let staging = self.root.join(STAGING);
        std::fs::create_dir_all(&staging).map_err(|e| self.failed(&e))?;
        let dir = tempfile::Builder::new().prefix("family-").tempdir_in(&staging).map_err(|e| self.failed(&e))?;
        Ok(Staged { dir, names: HashSet::new(), receipt: Installed { version: VERSION, ..receipt } })
    }

    /// Removes staging folders of processes that ended halfway.
    pub fn sweep(&self) {
        sweep(&self.root.join(STAGING), "");
    }

    /// Moves a finished family into the font folder, in place of an earlier
    /// copy from the same source. With `merge`, files of the earlier copy
    /// stay part of it, except those the new one has a face in place of.
    pub fn commit(&self, staged: Staged, merge: bool) -> Result<Installed, String> {
        self.commit_synced(staged, merge, &sync)
    }

    /// [`Store::commit`], with `sync` to see a file or folder safely on the
    /// disk. The new copy is, before the earlier one goes: whenever the
    /// power fails, one of them is whole.
    pub(super) fn commit_synced(&self, mut staged: Staged, merge: bool, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<Installed, String> {
        use std::os::unix::fs::PermissionsExt as _;
        if staged.receipt.fonts().next().is_none() {
            return Err(t("This file isn't a font, or it is damaged").into());
        }
        let _lock = self.lock()?;
        let (family, source) = (staged.receipt.family.clone(), staged.receipt.source.clone());
        let before = self.copies(&source, &family);
        let mut faces = Vec::new();
        if merge && !before.is_empty() {
            for file in staged.receipt.fonts() {
                faces.extend(verify::faces(&staged.part(&file.name))?);
            }
        }
        let replaced = |file: &Path| verify::faces(file).is_ok_and(|old| old.iter().all(|old| faces.iter().any(|new| new.replaces(old))));
        for before in before.iter().filter(|_| merge) {
            for file in &before.files {
                if staged.receipt.files.iter().any(|f| f.sha256 == file.sha256) {
                    continue;
                }
                let from = self.root.join(&before.folder).join(&file.name);
                if !intact(&from, file) || !file.license && replaced(&from) {
                    continue;
                }
                let (to, name) = staged.slot(&file.name);
                std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(|_| ())).map_err(|e| self.failed(&e))?;
                staged.add(InstalledFile { name, ..file.clone() });
            }
            for name in &before.names {
                staged.name(name);
            }
        }
        staged.receipt.installed_at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let text = serde_json::to_vec_pretty(&staged.receipt).map_err(|e| e.to_string())?;
        let receipt = staged.dir.path().join(RECEIPT);
        std::fs::write(&receipt, text).and_then(|()| sync(&receipt)).map_err(|e| self.failed(&e))?;
        // Temporary folders are private; fonts are for every program.
        std::fs::set_permissions(staged.dir.path(), std::fs::Permissions::from_mode(0o755)).map_err(|e| self.failed(&e))?;
        // A name says which files are in it, and a copy still there keeps
        // its own: programs know fonts by path, so a path must never come
        // to hold another font.
        let free = |name: &str| std::fs::symlink_metadata(self.root.join(name)).is_err();
        let folder = unused(&name_for(&staged.receipt), free);
        for file in &staged.receipt.files {
            let placed = staged.dir.path().join(&file.name);
            std::fs::rename(staged.part(&file.name), &placed).and_then(|()| sync(&placed)).map_err(|e| self.failed(&e))?;
        }
        sync(staged.dir.path()).map_err(|e| self.failed(&e))?;
        std::fs::rename(staged.dir.path(), self.root.join(&folder)).map_err(|e| self.failed(&e))?;
        let safe = sync(&self.root).map_err(|e| self.failed(&e));
        for before in &before {
            // Both stay when the new one may not be on the disk yet; the
            // next change takes every earlier copy away.
            if let Err(e) = safe.clone().and_then(|()| self.delete(before)) {
                tracing::warn!("the earlier copy of {family}: {e}");
            }
        }
        Ok(Installed { folder, ..staged.receipt.clone() })
    }

    /// The installed copy of `family` from `source`.
    pub fn find(&self, source: &str, family: &str) -> Option<Installed> {
        self.copies(source, family).into_iter().next()
    }

    /// Every installed copy: more than one when Mandara was stopped between
    /// placing a new copy and deleting the old. Only folders named after
    /// the family are read, so this doesn't grow with the library.
    fn copies(&self, source: &str, family: &str) -> Vec<Installed> {
        let name = folder_name(family);
        let Ok(entries) = std::fs::read_dir(&self.root) else { return Vec::new() };
        entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|folder| folder.starts_with(name.as_str()))
            .filter_map(|folder| self.read(&folder))
            .filter(|i| i.source == source && super::catalog::compare_names(&i.family, family).is_eq())
            .collect()
    }

    /// Deletes the files of `installed` that are still as they were
    /// installed, then its folder when nothing else is in it. Returns what
    /// stays.
    fn delete(&self, installed: &Installed) -> Result<Vec<PathBuf>, String> {
        let dir = self.root.join(&installed.folder);
        for file in &installed.files {
            let path = dir.join(&file.name);
            if intact(&path, file) {
                std::fs::remove_file(&path).map_err(|e| tf("Couldn't remove {path}: {error}", &[("path", &path.display()), ("error", &e)]))?;
            }
        }
        let kept: Vec<PathBuf> = std::fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().is_none_or(|n| n != RECEIPT)).collect()).unwrap_or_default();
        // Without the receipt what's left is the person's own.
        let _ = std::fs::remove_file(dir.join(RECEIPT));
        if kept.is_empty() {
            let _ = std::fs::remove_dir(&dir);
        }
        Ok(kept)
    }

    /// Removes an installed family, every copy of it. One that is gone
    /// already (removed from the terminal while a page listed it) is what
    /// was asked for.
    pub fn remove(&self, source: &str, family: &str) -> Result<Removed, String> {
        let _lock = self.lock()?;
        let (mut removed, mut problem) = (Removed::default(), None);
        for copy in self.copies(source, family) {
            match self.delete(&copy) {
                Ok(kept) => removed.kept.extend(kept),
                Err(e) => problem = problem.or(Some(e)),
            }
            for name in copy.names {
                if !removed.names.contains(&name) {
                    removed.names.push(name);
                }
            }
        }
        problem.map_or(Ok(removed), Err)
    }

    /// Tells fontconfig about the changes, so other programs see them. It
    /// only ever looks in the person's own font folder.
    pub fn refresh_fontconfig(&self) {
        if *self != Self::default() {
            return;
        }
        let ran = std::process::Command::new("fc-cache").arg(&self.root).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        match ran {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!("fc-cache: {status}"),
            // fontconfig also looks for itself when a program starts.
            Err(e) => tracing::info!("fc-cache didn't run: {e}"),
        }
    }
}

/// Opens the plain file at `path`. Anything else is refused at once: a
/// named pipe would keep whoever opens it waiting for a writer.
pub(super) fn open_file(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = File::options().read(true).custom_flags((rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY).bits().cast_signed()).open(path)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(std::io::Error::other(t("It isn't a file"))) }
}

/// Waits until the file or folder at `path` is on the disk. A file system
/// that can't be asked about a folder has nothing to wait for.
fn sync(path: &Path) -> std::io::Result<()> {
    match File::open(path)?.sync_all() {
        Err(e) if matches!(e.kind(), std::io::ErrorKind::InvalidInput | std::io::ErrorKind::Unsupported) => Ok(()),
        done => done,
    }
}

/// Whether the file at `path` is still the one the receipt describes.
fn intact(path: &Path, file: &InstalledFile) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == file.size) && crate::theme_pkg::sha256_file(path).is_ok_and(|hash| hash.eq_ignore_ascii_case(&file.sha256))
}
