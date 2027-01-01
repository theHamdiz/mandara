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
    (&key.path, key.ground).hash(&mut hash);
    std::fs::metadata(&key.path).and_then(|meta| meta.modified()).ok().hash(&mut hash);
    COPY_EDGE.hash(&mut hash);
    mandara_config::paths::cache_dir().join("glass").join(format!("{:016x}.jpg", hash.finish()))
}

/// Reads (or makes) the copy. Off the UI thread.
pub(crate) fn glass_copy(key: &Key) -> Result<Picture, String> {
    let source = still(&key.path)?;
    let size = picture::dimensions(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    let file = file_of(key);
    let copy = match picture::open_image(&file) {
        Ok(copy) => copy.into_rgb8(),
        Err(_) => {
            let copy = over(picture::small(&source, COPY_EDGE).map_err(|e| format!("{}: {e}", source.display()))?, key.ground);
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

/// `picture` as it looks on `ground`, which shows where it is see-through.
fn over(picture: image::DynamicImage, ground: [u8; 3]) -> image::RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let picture = picture.into_rgba8();
    image::RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0;
        let a = u16::from(a);
        let mix = |c: u8, under: u8| ((u16::from(c) * a + u16::from(under) * (255 - a) + 127) / 255) as u8;
        image::Rgb([mix(r, ground[0]), mix(g, ground[1]), mix(b, ground[2])])
    })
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
    fn see_through_parts_show_the_wallpaper_s_ground() {
        let clear = image::RgbaImage::from_fn(3, 1, |x, _| image::Rgba([0, 100, 200, [0, 128, 255][x as usize]]));
        let over = over(clear.into(), [255, 255, 255]);
        assert_eq!([0, 1, 2].map(|x| over.get_pixel(x, 0).0), [[255; 3], [127, 177, 227], [0, 100, 200]]);
    }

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
