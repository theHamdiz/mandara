//! Installing fonts from files the person picks: single fonts, collections
//! and zip archives holding them.
//!
//! Nothing about a picked file is trusted. Archives are read entry by
//! entry and only plain font files are taken out, under names made safe
//! here, so an entry's path never decides where anything is written. What
//! an entry really unpacks to is counted, not what it claims. Every font
//! goes through the same check as a downloaded one.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{BufReader, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use mandara_i18n::{t, tf};
use sha2::{Digest as _, Sha256};

use super::index::{MAX_FILE, MAX_LICENSE, font_extension};
use super::net::new_file;
use super::store::{FROM_FILES, Installed, InstalledFile, Store, open_file};
use super::verify;
use crate::models::{STOPPED, hex};

/// Most entries looked at in one archive.
const MAX_ENTRIES: usize = 20_000;
/// Most read to find out what is in an archive: an archive's list of files
/// is held in memory whole, and its own word on how long it is counts for
/// nothing. Real ones need about 130 bytes an entry.
const MAX_DIRECTORY: u64 = MAX_ENTRIES as u64 * 200;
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
    store: &'a Store,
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

/// A reader that stops after `left` bytes, a number changed from outside.
struct Bounded<R> {
    from: R,
    left: Rc<Cell<u64>>,
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.left.get();
        if left == 0 {
            return Err(std::io::ErrorKind::QuotaExceeded.into());
        }
        let most = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let n = self.from.read(&mut buf[..most])?;
        self.left.set(left - n as u64);
        Ok(n)
    }
}

impl<R: Seek> Seek for Bounded<R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.from.seek(to)
    }
}

/// Opens an archive that lists no more than [`MAX_ENTRIES`] files.
fn open_zip<R: Read + Seek>(from: R) -> Result<zip::ZipArchive<BufReader<Bounded<R>>>, String> {
    let left = Rc::new(Cell::new(MAX_DIRECTORY));
    let zip = zip::ZipArchive::new(BufReader::new(Bounded { from, left: left.clone() }));
    // What the entries unpack to is counted where they are read.
    let spent = left.replace(u64::MAX) == 0;
    match zip {
        Ok(zip) if zip.len() <= MAX_ENTRIES => Ok(zip),
        Err(_) if !spent => Err(t("This archive is damaged").into()),
        _ => Err(t("The archive has too many files").into()),
    }
}

impl Import<'_> {
    /// Copies `from`, which says it has `size` bytes, into the work folder,
    /// at most `limit` bytes.
    fn take(&mut self, mut from: impl Read, size: u64, limit: u64) -> Result<(PathBuf, u64, String), String> {
        self.store.room_for(size.min(limit))?;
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

    fn font(&mut self, from: impl Read, size: u64, name: &str) -> Result<(), String> {
        let (path, size, sha256) = self.take(from, size, MAX_FILE)?;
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

    fn zip(&mut self, file: impl Read + Seek, archive: &str) -> Result<(), String> {
        let mut zip = open_zip(file)?;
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
                let size = entry.size();
                if let Ok((path, size, sha256)) = self.take(entry, size, MAX_LICENSE)
                    && verify::is_text(&path)
                {
                    self.licenses.push((path, name, size, sha256));
                }
                continue;
            }
            if font_extension(&name).is_none() {
                continue;
            }
            fonts += 1;
            let size = entry.size();
            let result = if plain { self.font(entry, size, &name) } else { Err(t("It isn't a file").into()) };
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
        let mut file = open_file(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut head = [0u8; ZIP_MAGIC.len()];
        let n = file.read(&mut head).map_err(|e| e.to_string())?;
        file.rewind().map_err(|e| e.to_string())?;
        if &head[..n] == ZIP_MAGIC {
            return self.zip(file, &name);
        }
        if font_extension(&name).is_none() {
            return Err(t("Mandara installs .ttf, .otf and .ttc fonts, and .zip archives with them").into());
        }
        self.font(file, size, &name)
    }

    /// Installs what was found, a family per folder. One that fails is
    /// reported and doesn't stop the others.
    fn place(mut self) -> Report {
        for (family, fonts) in std::mem::take(&mut self.families) {
            match self.place_family(&family, fonts) {
                Ok(installed) => self.report.installed.push(installed),
                Err(reason) => self.report.skipped.push((family, reason)),
            }
        }
        self.report
    }

    fn place_family(&self, family: &str, fonts: Vec<Font>) -> Result<Installed, String> {
        let mut staged = self.store.stage(Installed { family: family.into(), source: FROM_FILES.into(), source_name: t("Your own files").into(), ..Installed::default() })?;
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
        self.store.commit(staged, true)
    }
}

/// Installs the fonts in `paths`, a family per folder. Files that can't be
/// used are reported and don't hold the others up; stopping installs
/// nothing.
pub fn import(store: &Store, paths: &[PathBuf], stop: &AtomicBool) -> Result<Report, String> {
    std::fs::create_dir_all(store.root()).map_err(|e| e.to_string())?;
    let dir = store.stage(Installed::default())?.into_dir();
    let mut work = Import { store, dir, stop, unpacked: 0, count: 0, families: BTreeMap::new(), licenses: Vec::new(), report: Report::default() };
    for path in paths {
        if let Err(reason) = work.file(path) {
            work.over()?;
            work.report.skipped.push((path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(), reason));
        }
    }
    work.over()?;
    let report = work.place();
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
        let import = Import { store: &store, dir: work, stop: &stop, unpacked: 0, count: 0, families, licenses: Vec::new(), report: Report::default() };
        let report = import.place();
        assert_eq!(report.installed.iter().map(|i| i.family.as_str()).collect::<Vec<_>>(), ["A", "Z"]);
        assert_eq!(report.skipped.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["Lost"]);
        assert_eq!(store.installed().len(), 2);
    }

    /// Counts what is read from an archive.
    struct Counted(std::io::Cursor<Vec<u8>>, Rc<Cell<u64>>);

    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.set(self.1.get() + n as u64);
            Ok(n)
        }
    }

    impl Seek for Counted {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }

    /// An archive's list of files is held in memory, so one that is far too
    /// long isn't read to its end only to be refused.
    #[test]
    fn an_endless_list_of_files_is_not_read_whole() {
        let archive = |entries: usize| {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for i in 0..entries {
                zip.start_file(format!("{i:0>200}.txt"), zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            }
            zip.finish().unwrap().into_inner()
        };
        let long = archive(3 * MAX_ENTRIES);
        let read = Rc::new(Cell::new(0));
        let why = open_zip(Counted(std::io::Cursor::new(long), read.clone())).err();
        assert_eq!(why.as_deref(), Some("The archive has too many files"));
        assert!(read.get() <= MAX_DIRECTORY, "{} bytes read", read.get());
        assert_eq!(open_zip(std::io::Cursor::new(archive(30))).unwrap().len(), 30);
        assert_eq!(open_zip(std::io::Cursor::new(b"PK\x03\x04 and nothing".to_vec())).err().as_deref(), Some("This archive is damaged"));
    }
}
