//! Tile pictures: decoded off the UI thread by one sequential worker, at
//! exactly the physical size a tile draws (a cover crop), kept in a small
//! LRU bounded by bytes. A shelf that is minimized or closed releases its
//! pictures (CPU and GPU) and the cache gives its room back.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::RenderImage;

use super::super::decode_queue::Queue;
use super::super::render_image::PreparedImage;

/// Decoded pictures kept, bytes (bounded small to keep shelf overhead minimal).
pub const BUDGET_BYTES: usize = 2 * 1024 * 1024;
/// Largest side a picture may have before it is decoded.
const MAX_DIM: u32 = 16_000;
/// The most one decode may allocate.
const MAX_ALLOC: u64 = 256 * 1024 * 1024;
const RGBA: usize = 4;
const THUMB_JPEG_QUALITY: u8 = 88;

/// What a thumbnail is: an item's picture at an edge (physical px), or a
/// fitted preview of `(w, h)` for quick look.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub item: u64,
    /// [`super::model::Item::moved`]: what was decoded from where the file
    /// was before lands nowhere.
    pub moved: u32,
    pub w: u32,
    pub h: u32,
    /// Cover crop (tiles) or fit (quick look).
    pub cover: bool,
}

pub enum Thumb {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

struct Slot {
    thumb: Thumb,
    shelf: u64,
    bytes: usize,
    used: u64,
}

/// A decode to run.
pub struct Job {
    pub key: Key,
    pub path: PathBuf,
}

#[derive(Default)]
pub struct Thumbs {
    slots: HashMap<Key, Slot>,
    tick: u64,
    pub(super) queue: Queue<Job>,
}

impl Thumbs {
    /// Starts a new frame of use (least-recently-used order).
    pub fn frame(&mut self) {
        self.tick += 1;
    }

    /// The picture for `key`, queuing its decode on a miss (call
    /// [`super::kick_thumbs`] after rendering when this returns `None`).
    pub fn get(&mut self, shelf: u64, key: Key, path: &Path) -> Option<&Thumb> {
        let tick = self.tick;
        if let std::collections::hash_map::Entry::Vacant(e) = self.slots.entry(key) {
            e.insert(Slot { thumb: Thumb::Loading, shelf, bytes: 0, used: tick });
            self.queue.extend([Job { key, path: path.to_path_buf() }]);
        }
        let slot = self.slots.get_mut(&key)?;
        slot.used = tick;
        Some(&slot.thumb)
    }

    /// A decode finished (`None`: it failed). Results for slots released
    /// meanwhile are dropped, never cached again.
    pub fn land(&mut self, key: Key, image: Option<Arc<RenderImage>>, mut drop_image: impl FnMut(Arc<RenderImage>)) {
        let Some(slot) = self.slots.get_mut(&key) else {
            if let Some(image) = image {
                drop_image(image);
            }
            return;
        };
        match image {
            Some(image) => {
                slot.bytes = key.w as usize * key.h as usize * RGBA;
                slot.thumb = Thumb::Ready(image);
            }
            None => slot.thumb = Thumb::Failed,
        }
        self.enforce_budget(drop_image);
    }

    pub fn bytes(&self) -> usize {
        self.slots.values().map(|s| s.bytes).sum()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Evicts least-recently-used pictures (never ones used this frame).
    fn enforce_budget(&mut self, mut drop_image: impl FnMut(Arc<RenderImage>)) {
        while self.bytes() > BUDGET_BYTES {
            let tick = self.tick;
            let Some(victim) = self.slots.iter().filter(|(_, s)| s.bytes > 0 && s.used != tick).min_by_key(|(_, s)| s.used).map(|(k, _)| *k) else { break };
            if let Some(Slot { thumb: Thumb::Ready(image), .. }) = self.slots.remove(&victim) {
                drop_image(image);
            }
        }
    }

    /// Releases a shelf's pictures (it was minimized or closed). Returns
    /// whether anything was freed.
    pub fn release_shelf(&mut self, shelf: u64, mut drop_image: impl FnMut(Arc<RenderImage>)) -> bool {
        let before = self.slots.len();
        self.slots.retain(|_, s| {
            if s.shelf != shelf {
                return true;
            }
            if let Thumb::Ready(image) = std::mem::replace(&mut s.thumb, Thumb::Failed) {
                drop_image(image);
            }
            false
        });
        let freed = self.slots.len() != before;
        if freed {
            self.slots.shrink_to_fit();
        }
        freed
    }

    /// Releases the pictures of `items` (they were removed, or their files
    /// moved).
    pub fn release_items(&mut self, items: &std::collections::HashSet<u64>, mut drop_image: impl FnMut(Arc<RenderImage>)) {
        self.slots.retain(|k, s| {
            if !items.contains(&k.item) {
                return true;
            }
            if let Thumb::Ready(image) = std::mem::replace(&mut s.thumb, Thumb::Failed) {
                drop_image(image);
            }
            false
        });
    }

    /// Releases everything and stops queued decodes (Stash switched off).
    pub fn release_all(&mut self, mut drop_image: impl FnMut(Arc<RenderImage>)) {
        self.queue.clear();
        for (_, slot) in self.slots.drain() {
            if let Thumb::Ready(image) = slot.thumb {
                drop_image(image);
            }
        }
        self.slots.shrink_to_fit();
    }
}

/// Decodes `path` at `key`'s size: a cover crop for tiles, a fit for quick
/// look. Reuses a pre-scaled thumbnail in `.thumbs/` so reopening a shelf
/// never re-decodes full-resolution images; on a miss, writes one off the UI
/// thread, drops the original immediately and asks glibc to trim.
pub fn decode(path: &Path, key: Key) -> Option<Arc<RenderImage>> {
    decode_in(path, key, Some(&super::store::thumbs_root()))
}

fn cache_name(path: &Path, key: Key) -> Option<String> {
    use std::hash::{Hash as _, Hasher as _};
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    meta.len().hash(&mut h);
    modified.hash(&mut h);
    key.w.hash(&mut h);
    key.h.hash(&mut h);
    key.cover.hash(&mut h);
    Some(format!("{}_{:016x}.thumb", key.item, h.finish()))
}

fn save_thumb_file(dir: &Path, name: &str, rgba: &image::RgbaImage) {
    use image::ImageEncoder as _;
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    if std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).is_err() {
        return;
    }
    let has_alpha = rgba.pixels().any(|p| p[3] < 255);
    let mut encoded = Vec::new();
    let ok = if has_alpha {
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
            .is_ok()
    } else {
        let mut rgb = Vec::with_capacity((rgba.width() * rgba.height() * 3) as usize);
        for p in rgba.pixels() {
            rgb.extend_from_slice(&[p[0], p[1], p[2]]);
        }
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, THUMB_JPEG_QUALITY)
            .encode(&rgb, rgba.width(), rgba.height(), image::ExtendedColorType::Rgb8)
            .is_ok()
    };
    if !ok {
        return;
    }
    let tmp = dir.join(format!(".{name}.tmp"));
    let dst = dir.join(name);
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)
        && f.write_all(&encoded).is_ok()
        && f.flush().is_ok()
    {
        let _ = std::fs::rename(&tmp, &dst);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn decode_bounded(path: &Path) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIM);
    limits.max_image_height = Some(MAX_DIM);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    reader.decode().ok()
}

pub(crate) fn decode_in(path: &Path, key: Key, thumb_dir: Option<&Path>) -> Option<Arc<RenderImage>> {
    let prepared = PreparedImage::new();
    let thumb_name = thumb_dir.and_then(|_| cache_name(path, key));
    if let (Some(dir), Some(name)) = (thumb_dir, thumb_name.as_deref()) {
        let cached = dir.join(name);
        if cached.is_file()
            && let Some(pic) = decode_bounded(&cached)
        {
            return Some(prepared.finish(pic.into_rgba8()));
        }
    }
    let picture = decode_bounded(path)?;
    let rgba = if key.cover {
        mandara_services::fit::fill(&picture, key.w.max(1), key.h.max(1), image::imageops::FilterType::Triangle).into_rgba8()
    } else {
        picture.resize(key.w.max(1), key.h.max(1), image::imageops::FilterType::Triangle).into_rgba8()
    };
    drop(picture);
    if let (Some(dir), Some(name)) = (thumb_dir, thumb_name.as_deref()) {
        save_thumb_file(dir, name, &rgba);
    }
    mandara_services::memory::request_trim();
    Some(prepared.finish(rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(image::RgbaImage::new(w, h))]))
    }

    #[test]
    fn the_cache_is_bounded_and_released_per_shelf() {
        let mut t = Thumbs::default();
        let mut dropped = 0;
        // 120×120 ×4 = 57.6 KB each: 200 of them exceed the budget.
        for i in 0..200u64 {
            t.frame();
            let key = Key { item: i, moved: 0, w: 120, h: 120, cover: true };
            assert!(matches!(t.get(i % 2, key, Path::new("/x")), Some(Thumb::Loading)));
            t.land(key, Some(image(1, 1)), |_| dropped += 1);
            assert!(t.bytes() <= BUDGET_BYTES);
        }
        assert!(dropped > 0, "old pictures were evicted");
        let before = t.len();
        assert!(t.release_shelf(0, |_| dropped += 1));
        assert!(t.len() < before);
        assert!(t.slots.values().all(|s| s.shelf == 1));
        t.release_all(|_| {});
        assert_eq!((t.len(), t.bytes()), (0, 0));
        // A late result for a released slot is dropped, not cached.
        let mut late = 0;
        t.land(Key { item: 1, moved: 0, w: 120, h: 120, cover: true }, Some(image(1, 1)), |_| late += 1);
        assert_eq!((late, t.len()), (1, 0));
        // Its file moved: the picture from the old place lands after the new
        // one was asked for, and is dropped too.
        let at = |moved| Key { item: 1, moved, w: 120, h: 120, cover: true };
        t.get(0, at(0), Path::new("/old"));
        t.release_items(&[1].into(), |_| {});
        t.get(0, at(1), Path::new("/new"));
        t.land(at(0), Some(image(1, 1)), |_| late += 1);
        assert_eq!(late, 2);
        assert!(matches!(t.get(0, at(1), Path::new("/new")), Some(Thumb::Loading)));
    }

    #[test]
    fn decodes_at_the_size_asked() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("thumbs");
        let path = dir.path().join("big.png");
        image::RgbaImage::from_pixel(640, 320, image::Rgba([10, 20, 30, 255])).save(&path).unwrap();
        let key = Key { item: 1, moved: 0, w: 96, h: 96, cover: true };
        let cover = decode_in(&path, key, Some(&cache)).unwrap();
        assert_eq!((cover.size(0).width.0, cover.size(0).height.0), (96, 96));
        let cached: Vec<_> = std::fs::read_dir(&cache).unwrap().flatten().collect();
        assert_eq!(cached.len(), 1, "pre-scaled thumbnail was written to disk");
        // Subsequent decode hits the tiny cached thumbnail without touching the full image bytes.
        let again = decode_in(&path, key, Some(&cache)).unwrap();
        assert_eq!((again.size(0).width.0, again.size(0).height.0), (96, 96));
        let fit = decode_in(&path, Key { item: 1, moved: 0, w: 200, h: 200, cover: false }, Some(&cache)).unwrap();
        assert_eq!((fit.size(0).width.0, fit.size(0).height.0), (200, 100));
        assert!(decode_in(&dir.path().join("missing.png"), key, Some(&cache)).is_none());
    }
}
