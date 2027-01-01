//! The small copy of a wallpaper that glass shows ([`crate::glass`]).

use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

use mandara_media::picture;

use super::{cache, still};
use crate::glass::{COPY_EDGE, Key, Picture};

/// A copy on disk starts the shell with its glass: reading the wallpaper
/// itself takes many times as long. So many stay, the newest.
const KEPT: usize = 8;
const QUALITY: u8 = 92;

fn file_of(key: &Key) -> PathBuf {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    key.0.hash(&mut hash);
    std::fs::metadata(&key.0).and_then(|meta| meta.modified()).ok().hash(&mut hash);
    COPY_EDGE.hash(&mut hash);
    mandara_config::paths::cache_dir().join("glass").join(format!("{:016x}.jpg", hash.finish()))
}

/// Reads (or makes) the copy. Off the UI thread.
pub(crate) fn glass_copy(key: &Key) -> Result<Picture, String> {
    let source = still(&key.0)?;
    let size = picture::dimensions(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    let file = file_of(key);
    let copy = match picture::open_image(&file) {
        Ok(copy) => copy.into_rgb8(),
        Err(_) => {
            let copy = picture::small(&source, COPY_EDGE).map_err(|e| format!("{}: {e}", source.display()))?.into_rgb8();
            // (A cache that can't be written only makes the next start slower.)
            let saved = cache::write(&file, |writer| image::codecs::jpeg::JpegEncoder::new_with_quality(writer, QUALITY).encode_image(&copy).map_err(|e| e.to_string()));
            match saved {
                Ok(()) => drop_oldest(&file),
                Err(e) => tracing::debug!("glass: {e}"),
            }
            copy
        }
    };
    Ok(Picture { copy: mandara_glass::Copy::new(&copy), size })
}

fn drop_oldest(new: &Path) {
    let Some(files) = new.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    let mut copies: Vec<(std::time::SystemTime, PathBuf)> = files
        .flatten()
        .map(|file| file.path())
        .filter(|file| file != new && file.extension().is_some_and(|ext| ext == "jpg"))
        .filter_map(|file| Some((std::fs::metadata(&file).and_then(|meta| meta.modified()).ok()?, file)))
        .collect();
    copies.sort_by(|a, b| b.cmp(a));
    for (_, file) in copies.iter().skip(KEPT - 1) {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_copies_stay() {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> = (0..12).map(|i| dir.path().join(format!("{i:02}.jpg"))).collect();
        for (i, file) in files.iter().enumerate() {
            let made = std::fs::File::create(file).unwrap();
            made.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(i as u64)).unwrap();
        }
        let other = dir.path().join("notes.txt");
        std::fs::write(&other, "").unwrap();
        drop_oldest(&files[11]);
        let left: Vec<bool> = files.iter().map(|file| file.exists()).collect();
        assert_eq!(left.iter().filter(|there| **there).count(), KEPT);
        assert!(left[11] && left[4] && !left[3] && other.exists());
    }
}
