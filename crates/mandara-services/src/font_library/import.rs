//! Installing fonts from files the person picks: single fonts, collections
//! and zip archives holding them.
//!
//! Nothing about a picked file is trusted. Archives are read entry by
//! entry and only plain font files are taken out, under names made safe
//! here, so an entry's path never decides where anything is written. What
//! an entry really unpacks to is counted, not what it claims. Every font
//! goes through the same check as a downloaded one.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use mandara_i18n::{t, tf};
use sha2::{Digest as _, Sha256};

use super::index::{MAX_FILE, MAX_LICENSE, font_extension};
use super::net::new_file;
use super::store::{FROM_FILES, Installed, InstalledFile, Store};
use super::verify;
use crate::models::{STOPPED, hex};

/// Most entries looked at in one archive.
const MAX_ENTRIES: usize = 20_000;
/// Most one import may unpack to.
const MAX_TOTAL: u64 = 2 << 30;
const CHUNK: usize = 64 << 10;
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
/// File type bits of a Unix mode, and a plain file's.
const TYPE_MASK: u32 = 0o170_000;
const PLAIN_FILE: u32 = 0o100_000;
/// Names licence files go by.
const LICENSE_NAMES: [&str; 4] = ["ofl", "license", "licence", "copying"];
/// Licence texts taken from one archive.
const MAX_LICENSES: usize = 4;

/// What became of an import.
#[derive(Debug, Default)]
pub struct Report {
    pub installed: Vec<Installed>,
    /// Files left out, with the reason.
    pub skipped: Vec<(String, String)>,
}

/// A checked font waiting for its family.
struct Font {
    path: PathBuf,
    name: String,
    size: u64,
    sha256: String,
    families: Vec<String>,
}

struct Import<'a> {
    dir: tempfile::TempDir,
    stop: &'a AtomicBool,
    unpacked: u64,
    count: usize,
    families: BTreeMap<String, Vec<Font>>,
    licenses: Vec<(PathBuf, String, u64, String)>,
    report: Report,
}

fn is_license(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
    let (stem, ext) = base.rsplit_once('.').unwrap_or((&base, "txt"));
    matches!(ext, "txt" | "md") && LICENSE_NAMES.iter().any(|known| stem.starts_with(known))
}

impl Import<'_> {
    /// Copies `from` into the work folder, at most `limit` bytes.
    fn take(&mut self, mut from: impl Read, limit: u64) -> Result<(PathBuf, u64, String), String> {
        self.count += 1;
        let path = self.dir.path().join(self.count.to_string());
        let mut out = new_file(&path)?;
        let (mut buf, mut hash, mut size) = (vec![0u8; CHUNK], Sha256::new(), 0u64);
        let result = loop {
            if self.stop.load(Ordering::Acquire) {
                break Err(STOPPED.to_string());
            }
            match from.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    size += n as u64;
                    self.unpacked += n as u64;
                    if size > limit || self.unpacked > MAX_TOTAL {
                        break Err(t("It is too large").to_string());
                    }
                    hash.update(&buf[..n]);
                    if let Err(e) = out.write_all(&buf[..n]) {
                        break Err(e.to_string());
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        };
        let result = result.and_then(|()| out.sync_all().map_err(|e| e.to_string()));
        match result {
            Ok(()) => Ok((path, size, hex(&hash.finalize()))),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                Err(e)
            }
        }
    }

    fn font(&mut self, from: impl Read, name: &str) -> Result<(), String> {
        let (path, size, sha256) = self.take(from, MAX_FILE)?;
        if self.families.values().flatten().any(|f| f.sha256 == sha256) {
            let _ = std::fs::remove_file(&path);
            return Ok(());
        }
        let faces = verify::faces(&path).inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })?;
        let mut families: Vec<String> = faces.into_iter().map(|f| f.family).collect();
        families.dedup();
        self.families.entry(families[0].clone()).or_default().push(Font { path, name: name.into(), size, sha256, families });
        Ok(())
    }

    /// Whether the import must end, and the reason.
    fn over(&self) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err(STOPPED.into());
        }
        if self.unpacked > MAX_TOTAL {
            return Err(t("These files unpack to more than Mandara accepts at once").into());
        }
        Ok(())
    }

    fn zip(&mut self, file: File, archive: &str) -> Result<(), String> {
        let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|_| t("This archive is damaged").to_string())?;
        if zip.len() > MAX_ENTRIES {
            return Err(t("The archive has too many files").into());
        }
        let mut fonts = 0;
        for i in 0..zip.len() {
            self.over()?;
            let entry = match zip.by_index(i) {
                Ok(entry) => entry,
                Err(e) => {
                    self.report.skipped.push((archive.into(), e.to_string()));
                    continue;
                }
            };
            let name = match entry.name() {
                Ok(name) => name.into_owned(),
                Err(e) => {
                    self.report.skipped.push((archive.into(), e.to_string()));
                    continue;
                }
            };
            let plain = !entry.is_dir() && entry.unix_mode().is_none_or(|mode| matches!(mode & TYPE_MASK, 0 | PLAIN_FILE));
            // Resource forks a Mac adds, named like the font they belong to.
            let fork = name.split('/').any(|part| part == "__MACOSX" || part.starts_with("._"));
            if fork {
                continue;
            }
            if is_license(&name) && plain && self.licenses.len() < MAX_LICENSES {
                if let Ok((path, size, sha256)) = self.take(entry, MAX_LICENSE) {
                    self.licenses.push((path, name, size, sha256));
                }
                continue;
            }
            if font_extension(&name).is_none() {
                continue;
            }
            fonts += 1;
            let result = if plain { self.font(entry, &name) } else { Err(t("It isn't a file").into()) };
            if let Err(reason) = result {
                self.over()?;
                self.report.skipped.push((name, reason));
            }
        }
        if fonts == 0 {
            return Err(t("There are no fonts in this archive").into());
        }
        Ok(())
    }

    fn file(&mut self, path: &Path) -> Result<(), String> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        // Asked of the open file: a pipe or device would never end.
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err(t("It isn't a file").into());
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut head = [0u8; ZIP_MAGIC.len()];
        let n = file.read(&mut head).map_err(|e| e.to_string())?;
        std::io::Seek::rewind(&mut file).map_err(|e| e.to_string())?;
        if &head[..n] == ZIP_MAGIC {
            return self.zip(file, &name);
        }
        if font_extension(&name).is_none() {
            return Err(t("Mandara installs .ttf, .otf and .ttc fonts, and .zip archives with them").into());
        }
        self.font(file, &name)
    }

    /// Installs what was found, a family per folder. One that fails is
    /// reported and doesn't stop the others.
    fn place(mut self, store: &Store) -> Report {
        for (family, fonts) in std::mem::take(&mut self.families) {
            match self.place_family(store, &family, fonts) {
                Ok(installed) => self.report.installed.push(installed),
                Err(reason) => self.report.skipped.push((family, reason)),
            }
        }
        self.report
    }

    fn place_family(&self, store: &Store, family: &str, fonts: Vec<Font>) -> Result<Installed, String> {
        let mut staged = store.stage(Installed { family: family.into(), source: FROM_FILES.into(), source_name: t("Your own files").into(), ..Installed::default() })?;
        for font in fonts {
            let (to, name) = staged.slot(&font.name);
            std::fs::rename(&font.path, &to).map_err(|e| e.to_string())?;
            staged.add(InstalledFile { name, size: font.size, sha256: font.sha256, license: false });
            for name in &font.families {
                staged.name(name);
            }
        }
        for (path, name, size, sha256) in &self.licenses {
            let (to, name) = staged.slot(name);
            if std::fs::copy(path, &to).is_ok() {
                staged.add(InstalledFile { name, size: *size, sha256: sha256.clone(), license: true });
            }
        }
        store.commit(staged, true)
    }
}

/// Installs the fonts in `paths`, a family per folder. Files that can't be
/// used are reported and don't hold the others up; stopping installs
/// nothing.
pub fn import(store: &Store, paths: &[PathBuf], stop: &AtomicBool) -> Result<Report, String> {
    std::fs::create_dir_all(store.root()).map_err(|e| e.to_string())?;
    let dir = store.stage(Installed::default())?.into_dir();
    let mut work = Import { dir, stop, unpacked: 0, count: 0, families: BTreeMap::new(), licenses: Vec::new(), report: Report::default() };
    for path in paths {
        if let Err(reason) = work.file(path) {
            work.over()?;
            work.report.skipped.push((path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(), reason));
        }
    }
    work.over()?;
    let report = work.place(store);
    if report.installed.is_empty()
        && let Some((name, reason)) = report.skipped.first()
    {
        // The caller names the file it asked for itself.
        let asked = matches!(paths, [only] if only.file_name().is_some_and(|f| f.to_string_lossy() == *name));
        return Err(if asked { reason.clone() } else { tf("{name}: {reason}", &[("name", name), ("reason", reason)]) });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A family that is in place is told of, whatever becomes of the next:
    /// that is what makes programs look for it.
    #[test]
    fn a_family_that_fails_leaves_the_others_reported() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("library"));
        let stop = AtomicBool::new(false);
        let work = store.stage(Installed::default()).unwrap().into_dir();
        let font = |name: &str| Font { path: work.path().join(name), name: format!("{name}.ttf"), size: 4, sha256: "0".repeat(64), families: vec![name.into()] };
        let families = ["A", "Lost", "Z"].map(|name| (name.to_owned(), vec![font(name)])).into();
        for name in ["A", "Z"] {
            std::fs::write(work.path().join(name), "font").unwrap();
        }
        let import = Import { dir: work, stop: &stop, unpacked: 0, count: 0, families, licenses: Vec::new(), report: Report::default() };
        let report = import.place(&store);
        assert_eq!(report.installed.iter().map(|i| i.family.as_str()).collect::<Vec<_>>(), ["A", "Z"]);
        assert_eq!(report.skipped.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["Lost"]);
        assert_eq!(store.installed().len(), 2);
    }
}
