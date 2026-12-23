//! Converted copies of video wallpapers.
//!
//! The pure-Rust decoder reads AV1. The shell can also play H.264 and VP9
//! through ffmpeg, and converts a clip once when its codec is not the one
//! playback asked for. The copy lives in the cache, at a name derived from
//! the source's path, size, modification time and target codec.
//! [`crate::Demuxer::open`] reads that copy in place of the source, so
//! every still, thumbnail, colour extraction and the player itself work on
//! the original path. Nothing here runs a process: it only names files.

use std::io;
use std::path::{Path, PathBuf};

/// Containers that always need converting: MP4 and QuickTime.
pub const CONVERTIBLE_EXTENSIONS: [&str; 3] = ["mp4", "mov", "m4v"];

/// Cache folder of converted clips, under Mandara's cache folder.
pub const CONVERTED_DIR: &str = "videos";

/// Bumped when the conversion recipe changes, so older copies are made again.
const RECIPE: u32 = 2;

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
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        CONVERTIBLE_EXTENSIONS
            .iter()
            .any(|v| v.eq_ignore_ascii_case(e))
    })
}

/// Mandara's cache folder (`$XDG_CACHE_HOME/mandara`, else
/// `~/.cache/mandara`), the same one the shell uses.
pub fn cache_root() -> Option<PathBuf> {
    dirs::cache_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
        .map(|c| c.join("mandara"))
}

/// Where the converted copy of `source` goes under `root` (Mandara's cache
/// folder): named after the source's path, size and modification time, so
/// an edited file is converted again. `None` when the source can't be read.
///
/// A copy the pure-Rust decoder can open wins over a newer copy of another
/// codec, so an H.264 file written after an AV1 one does not hide the AV1
/// copy. With no native copy, the newest existing copy is returned. With
/// none at all, this is the AV1 destination the converter writes.
pub fn converted_in(source: &Path, root: &Path) -> Option<PathBuf> {
    let copies = copies_in(source, root);
    newest(copies.iter().filter(|path| opens_native(path)))
        .or_else(|| newest(copies.iter()))
        .or_else(|| converted_as(source, root, crate::hw::Codec::Av1))
}

fn newest<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> Option<PathBuf> {
    paths
        .max_by_key(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH)
        })
        .cloned()
}

fn opens_native(path: &Path) -> bool {
    crate::Demuxer::open_native(path).is_ok()
}

/// Converted copy of `source` in `codec` under `root`.
pub fn converted_as(source: &Path, root: &Path, codec: crate::hw::Codec) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let meta = std::fs::metadata(source).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    let mut h = fnv(FNV_OFFSET, &RECIPE.to_le_bytes());
    h = fnv(h, source.as_os_str().as_bytes());
    h = fnv(h, &meta.len().to_le_bytes());
    h = fnv(h, &modified.as_secs().to_le_bytes());
    h = fnv(h, &modified.subsec_nanos().to_le_bytes());
    h = fnv(h, codec.id().as_bytes());
    let ext = crate::ffmpeg::converted_extension(codec);
    Some(root.join(CONVERTED_DIR).join(format!("{h:016x}.{ext}")))
}

/// [`converted_as`] that only returns an existing file.
pub fn converted_as_file(source: &Path, codec: crate::hw::Codec) -> Option<PathBuf> {
    converted_as(source, &cache_root()?, codec).filter(|p| p.is_file())
}

/// The AV1 copy written before the codec was part of the name, when that
/// file is still on disk. Playback uses it when the target is AV1 and the
/// current name is missing, so an update does not reconvert every clip.
pub fn converted_legacy_file(source: &Path) -> Option<PathBuf> {
    converted_in_legacy(source, &cache_root()?).filter(|p| p.is_file())
}

fn converted_in_legacy(source: &Path, root: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let meta = std::fs::metadata(source).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    let mut h = fnv(FNV_OFFSET, &1u32.to_le_bytes());
    h = fnv(h, source.as_os_str().as_bytes());
    h = fnv(h, &meta.len().to_le_bytes());
    h = fnv(h, &modified.as_secs().to_le_bytes());
    h = fnv(h, &modified.subsec_nanos().to_le_bytes());
    Some(root.join(CONVERTED_DIR).join(format!("{h:016x}.webm")))
}

/// Every converted copy of `source` that exists under `root`, any codec.
pub fn copies_in(source: &Path, root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = crate::hw::Codec::ALL
        .into_iter()
        .filter_map(|c| converted_as(source, root, c).filter(|p| p.is_file()))
        .collect();
    if let Some(legacy) = converted_in_legacy(source, root).filter(|p| p.is_file())
        && !found.iter().any(|p| p == &legacy)
    {
        found.push(legacy);
    }
    found
}

/// [`copies_in`] Mandara's cache folder.
pub fn copies(source: &Path) -> Vec<PathBuf> {
    cache_root()
        .map(|root| copies_in(source, &root))
        .unwrap_or_default()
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
/// the cache prunes the least recently played first. Playback that already
/// opened the copy passes that copy's path, and this marks the file itself.
pub fn touch(source: &Path) {
    if let Some(root) = cache_root() {
        touch_in(source, &root);
    }
}

/// [`touch`] with the copies under `root` (a clip without a copy, and
/// the source file itself, are left alone).
pub fn touch_in(source: &Path, root: &Path) {
    let copy = if under_converted(source, root) {
        source.is_file().then(|| source.to_path_buf())
    } else {
        converted_in(source, root).filter(|p| p.is_file())
    };
    let Some(copy) = copy else {
        return;
    };
    if let Ok(f) = std::fs::File::options().append(true).open(&copy) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

fn under_converted(path: &Path, root: &Path) -> bool {
    path.starts_with(root.join(CONVERTED_DIR))
}

/// The error for a video that needs converting before it can play.
pub(crate) fn needs_conversion(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what}; the pure-Rust decoder reads AV1"),
    )
}

/// What the player can do with a video file.
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    /// It plays (an AV1 clip, or a converted copy of one that isn't).
    Playable(crate::ClipInfo),
    /// Another codec or container: the native decoder cannot play it.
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
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {
            if let Some(copy) = cache
                .and_then(|root| converted_in(path, root))
                .filter(|p| p.is_file())
                && let Ok(p) = crate::ffmpeg::probe(&copy)
            {
                return Probe::Playable(p.info());
            }
            if crate::ffmpeg::can_decode(path)
                && let Ok(p) = crate::ffmpeg::probe(path)
            {
                return Probe::Playable(p.info());
            }
            Probe::NeedsConversion(e.to_string())
        }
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
        let first = converted_as(&a, &root, crate::hw::Codec::Av1).unwrap();
        assert!(first.starts_with(root.join(CONVERTED_DIR)), "{first:?}");
        assert_eq!(first.extension().unwrap(), "webm");
        assert_eq!(
            converted_as(&a, &root, crate::hw::Codec::Av1),
            Some(first.clone()),
            "stable for an unchanged file"
        );
        let h264 = converted_as(&a, &root, crate::hw::Codec::H264).unwrap();
        assert_eq!(h264.extension().unwrap(), "mp4");
        assert_ne!(h264, first);
        let legacy = converted_in_legacy(&a, &root).unwrap();
        assert_ne!(legacy, first, "the earlier AV1 name stays distinct");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, b"old").unwrap();
        assert!(
            copies_in(&a, &root).iter().any(|p| p == &legacy),
            "a copy from the earlier recipe is still found"
        );
        // Another file, or the same file changed, gets another name.
        let b = dir.path().join("b.mp4");
        std::fs::write(&b, b"one").unwrap();
        assert_ne!(
            converted_as(&b, &root, crate::hw::Codec::Av1),
            Some(first.clone())
        );
        std::fs::write(&a, b"longer").unwrap();
        assert_ne!(converted_as(&a, &root, crate::hw::Codec::Av1), Some(first));
        assert_eq!(
            converted_as(
                &dir.path().join("missing.mp4"),
                &root,
                crate::hw::Codec::Av1
            ),
            None
        );
    }

    #[test]
    fn copies_lists_every_codec_and_touch_marks_the_playing_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let src = dir.path().join("a.mp4");
        std::fs::write(&src, b"one").unwrap();
        let h264 = converted_as(&src, &root, crate::hw::Codec::H264).unwrap();
        let av1 = converted_as(&src, &root, crate::hw::Codec::Av1).unwrap();
        std::fs::create_dir_all(h264.parent().unwrap()).unwrap();
        std::fs::write(&h264, b"h264").unwrap();
        std::fs::write(&av1, b"av1").unwrap();
        let copies = copies_in(&src, &root);
        assert!(
            copies.contains(&h264) && copies.contains(&av1),
            "{copies:?}"
        );
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .append(true)
            .open(&h264)
            .unwrap()
            .set_modified(old)
            .unwrap();
        // Playback opened the copy, so touch is given the copy, not the source.
        touch_in(&h264, &root);
        assert!(
            std::fs::metadata(&h264).unwrap().modified().unwrap()
                > old + std::time::Duration::from_secs(1800)
        );
    }
}
