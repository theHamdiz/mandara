//! Videos the pure-Rust decoder can't read directly.
//!
//! Only AV1 is decoded. A wallpaper in another format (H.264, HEVC or VP9
//! in MP4 / MOV, VP8 or VP9 in WebM / MKV) is converted once into an AV1
//! WebM by the shell (with the system's `ffmpeg`); the copy lives in the
//! cache, at a name derived from the source's path, size and modification
//! time. [`crate::Demuxer::open`] reads that copy in place of the source,
//! so every still, thumbnail, colour extraction and the player itself work
//! on the original path. Nothing here runs a process: it only names files.

use std::io;
use std::path::{Path, PathBuf};

/// Containers that always need converting: MP4 and QuickTime.
pub const CONVERTIBLE_EXTENSIONS: [&str; 3] = ["mp4", "mov", "m4v"];

/// Cache folder of converted clips, under Mandara's cache folder.
pub const CONVERTED_DIR: &str = "videos";

/// Bumped when the conversion recipe changes, so older copies are made again.
const RECIPE: u32 = 1;

/// FNV-1a: a stable hash (the name must not change between builds, or
/// every clip would be converted again after an update).
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// Whether `path` is a container that always needs converting (by
/// extension, case-insensitive).
pub fn is_convertible(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| CONVERTIBLE_EXTENSIONS.iter().any(|v| v.eq_ignore_ascii_case(e)))
}

/// Mandara's cache folder (`$XDG_CACHE_HOME/mandara`, else
/// `~/.cache/mandara`), the same one the shell uses.
pub fn cache_root() -> Option<PathBuf> {
    dirs::cache_dir().or_else(|| dirs::home_dir().map(|h| h.join(".cache"))).map(|c| c.join("mandara"))
}

/// Where the converted copy of `source` goes under `root` (Mandara's cache
/// folder): named after the source's path, size and modification time, so
/// an edited file is converted again. `None` when the source can't be read.
pub fn converted_in(source: &Path, root: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let meta = std::fs::metadata(source).ok()?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
    let mut h = fnv(FNV_OFFSET, &RECIPE.to_le_bytes());
    h = fnv(h, source.as_os_str().as_bytes());
    h = fnv(h, &meta.len().to_le_bytes());
    h = fnv(h, &modified.as_secs().to_le_bytes());
    h = fnv(h, &modified.subsec_nanos().to_le_bytes());
    Some(root.join(CONVERTED_DIR).join(format!("{h:016x}.webm")))
}

/// [`converted_in`] Mandara's cache folder.
pub fn converted_path(source: &Path) -> Option<PathBuf> {
    converted_in(source, &cache_root()?)
}

/// The converted copy of `source` when it exists.
pub fn converted(source: &Path) -> Option<PathBuf> {
    converted_path(source).filter(|p| p.is_file())
}

/// Marks the converted copy of `source` (if it has one) as played now:
/// the cache prunes the least recently played first.
pub fn touch(source: &Path) {
    if let Some(root) = cache_root() {
        touch_in(source, &root);
    }
}

/// [`touch`] with the copies under `root` (a clip without a copy, and
/// the source file itself, are left alone).
pub fn touch_in(source: &Path, root: &Path) {
    let Some(copy) = converted_in(source, root).filter(|p| p.is_file()) else { return };
    if let Ok(f) = std::fs::File::options().append(true).open(&copy) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// The error for a video that needs converting before it can play.
pub(crate) fn needs_conversion(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, format!("{what}; only AV1 video plays directly"))
}

/// What the player can do with a video file.
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    /// It plays (an AV1 clip, or a converted copy of one that isn't).
    Playable(crate::ClipInfo),
    /// Another codec or container: it plays once converted to AV1.
    NeedsConversion(String),
    /// It can't be read at all (missing, damaged, not a video).
    Unreadable(String),
}

/// Reads the header of `path` (blocking: off the UI thread).
pub fn probe(path: &Path) -> Probe {
    probe_in(path, cache_root().as_deref())
}

/// [`probe`] with converted copies under `cache` ([`crate::Demuxer::open_in`]).
pub fn probe_in(path: &Path, cache: Option<&Path>) -> Probe {
    match crate::Demuxer::open_in(path, cache) {
        Ok(d) => Probe::Playable(d.info()),
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Probe::NeedsConversion(e.to_string()),
        Err(e) => Probe::Unreadable(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convertible_containers() {
        for p in ["a.mp4", "B.MOV", "/x/c.m4v"] {
            assert!(is_convertible(Path::new(p)), "{p}");
        }
        for p in ["a.webm", "a.mkv", "a.ivf", "a.png", "mp4"] {
            assert!(!is_convertible(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn converted_names_follow_the_source_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let a = dir.path().join("a.mp4");
        std::fs::write(&a, b"one").unwrap();
        let first = converted_in(&a, &root).unwrap();
        assert!(first.starts_with(root.join(CONVERTED_DIR)), "{first:?}");
        assert_eq!(first.extension().unwrap(), "webm");
        assert_eq!(converted_in(&a, &root), Some(first.clone()), "stable for an unchanged file");
        // Another file, or the same file changed, gets another name.
        let b = dir.path().join("b.mp4");
        std::fs::write(&b, b"one").unwrap();
        assert_ne!(converted_in(&b, &root), Some(first.clone()));
        std::fs::write(&a, b"longer").unwrap();
        assert_ne!(converted_in(&a, &root), Some(first));
        assert_eq!(converted_in(&dir.path().join("missing.mp4"), &root), None);
    }
}
