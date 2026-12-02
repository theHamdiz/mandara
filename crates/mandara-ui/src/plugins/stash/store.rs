//! Stash on disk. Every function here blocks: call them on a background
//! thread, never on the UI thread.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use super::model::{self, Eviction, StashState};

/// `$XDG_STATE_HOME/mandara/stash.json`.
pub fn state_path() -> PathBuf {
    mandara_config::paths::state_dir().join("stash.json")
}

/// `$XDG_CACHE_HOME/mandara/stash/`.
pub fn root() -> PathBuf {
    mandara_config::paths::cache_dir().join("stash")
}

/// One shelf's folder.
pub fn shelf_dir(shelf: u64) -> PathBuf {
    root().join(shelf.to_string())
}

/// Pre-scaled tile thumbnail cache (`$XDG_CACHE_HOME/mandara/stash/.thumbs/`).
pub fn thumbs_root() -> PathBuf {
    root().join(".thumbs")
}

/// A stash file's path.
pub fn blob_path(shelf: u64, blob: &str) -> PathBuf {
    shelf_dir(shelf).join(blob)
}

/// Most pre-scaled shelf thumbnail bytes kept on disk (`8 MiB`).
pub const THUMBS_CACHE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Moves blob files for `items` from `from_dir` into `to_dir`, renaming on collision
/// so no existing file is ever overwritten, and updates each item's blob names.
pub fn move_item_blobs(from_dir: &Path, to_dir: &Path, items: &mut [model::Item]) {
    if from_dir == to_dir || items.is_empty() {
        return;
    }
    let has_blobs = items.iter().any(|i| i.kind.blobs().next().is_some());
    if !has_blobs {
        return;
    }
    {
        use std::os::unix::fs::DirBuilderExt as _;
        if let Err(e) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(to_dir) {
            tracing::warn!("stash: creating {}: {e}", to_dir.display());
            return;
        }
    }
    let relocate = |blob: &mut String| {
        if blob.contains('/') || blob.starts_with('.') || blob.is_empty() {
            return;
        }
        let src = from_dir.join(blob.as_str());
        if !src.exists() {
            return;
        }
        let target_name = if !to_dir.join(blob.as_str()).exists() {
            blob.clone()
        } else {
            let p = Path::new(blob.as_str());
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("item");
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("bin");
            let mut chosen = None;
            for n in 2..10_000u32 {
                let candidate = format!("{stem}-{n}.{ext}");
                if !to_dir.join(&candidate).exists() {
                    chosen = Some(candidate);
                    break;
                }
            }
            match chosen {
                Some(c) => c,
                None => return,
            }
        };
        let dst = to_dir.join(&target_name);
        let moved = std::fs::rename(&src, &dst).is_ok()
            || (std::fs::copy(&src, &dst).is_ok() && std::fs::remove_file(&src).is_ok());
        if moved {
            *blob = target_name;
        }
    };
    for item in items.iter_mut() {
        match &mut item.kind {
            model::ItemKind::Image { blob, .. } | model::ItemKind::Data { blob, .. } => relocate(blob),
            model::ItemKind::Text { blob, html, .. } => {
                relocate(blob);
                if let Some(h) = html {
                    relocate(h);
                }
            }
            model::ItemKind::Url { icon: Some(blob), .. } => relocate(blob),
            model::ItemKind::Url { icon: None, .. } | model::ItemKind::File { .. } => {}
        }
    }
}

/// Folds any legacy multi-shelf entries in `state` into a single active shelf,
/// moving all on-disk blobs into the primary shelf's folder so zero items are lost.
pub fn consolidate_single_shelf(state: &mut StashState, root_dir: &Path) {
    if state.shelves.len() <= 1 {
        return;
    }
    let keep_ix = state.shelves.iter().position(|s| !s.minimized).unwrap_or(0);
    let mut all = std::mem::take(&mut state.shelves);
    let mut primary = all.remove(keep_ix);
    let primary_dir = root_dir.join(primary.id.to_string());
    for mut sec in all {
        let sec_dir = root_dir.join(sec.id.to_string());
        move_item_blobs(&sec_dir, &primary_dir, &mut sec.items);
        primary.items.extend(sec.items);
        let _ = std::fs::remove_dir_all(&sec_dir);
    }
    state.shelves.push(primary);
}

/// Removes cached disk thumbnails generated for `item_id`.
pub fn remove_item_thumbs(item_id: u64) {
    remove_item_thumbs_in(&thumbs_root(), item_id);
}

pub fn remove_item_thumbs_in(thumbs_dir: &Path, item_id: u64) {
    let prefix = format!("{item_id}_");
    let Ok(entries) = std::fs::read_dir(thumbs_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Drops orphaned or over-budget pre-scaled disk thumbnails from `.thumbs/`.
pub fn purge_stale_thumbs(live_items: &std::collections::HashSet<u64>, max_bytes: u64) {
    purge_stale_thumbs_in(&thumbs_root(), live_items, max_bytes);
}

pub fn purge_stale_thumbs_in(thumbs_dir: &Path, live_items: &std::collections::HashSet<u64>, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(thumbs_dir) else { return };
    let mut kept: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let item_id = name.to_string_lossy().split('_').next().and_then(|s| s.parse::<u64>().ok());
        if !item_id.is_some_and(|id| live_items.contains(&id)) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        total = total.saturating_add(len);
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        kept.push((path, len, modified));
    }
    if total > max_bytes {
        kept.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in kept {
            if total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

/// Loads the saved stash (an unreadable file is kept aside as
/// `stash.json.bad` and an empty stash starts). Any legacy multi-shelf
/// history is folded into a single active shelf with all blobs moved cleanly.
pub fn load() -> StashState {
    let mut state = load_from(&state_path());
    consolidate_single_shelf(&mut state, &root());
    state
}

pub fn load_from(path: &Path) -> StashState {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return StashState::default(),
        Err(e) => {
            tracing::warn!("stash: reading {}: {e}", path.display());
            return StashState::default();
        }
    };
    match serde_json::from_str::<StashState>(&text) {
        Ok(mut state) => {
            state.sanitize();
            state
        }
        Err(e) => {
            tracing::warn!("stash: {} is not a stash ({e}); kept as stash.json.bad", path.display());
            let _ = std::fs::rename(path, path.with_extension("json.bad"));
            StashState::default()
        }
    }
}

/// Writes the stash atomically (a crash never leaves half a file).
pub fn save(json: &str) -> anyhow::Result<()> {
    save_to(&state_path(), json)
}

pub fn save_to(path: &Path, json: &str) -> anyhow::Result<()> {
    mandara_config::write_atomic(path, json.as_bytes())
}

/// A new file in a shelf's folder `dir` with `bytes`, named `<stem>.<ext>`
/// (or `<stem>-2.<ext>`…, never overwriting). Returns its file name.
pub fn write_blob(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> std::io::Result<String> {
    write_blob_in(dir, stem, ext, |f| f.write_all(bytes))
}

/// Like [`write_blob`], streaming from `reader` with at most `limit` bytes
/// (more fails and removes the file). Returns the name and size.
pub fn stream_blob(dir: &Path, stem: &str, ext: &str, reader: &mut dyn std::io::Read, limit: u64) -> std::io::Result<(String, u64)> {
    let mut written = 0;
    let name = write_blob_in(dir, stem, ext, |f| {
        written = std::io::copy(&mut reader.take(limit + 1), f)?;
        if written > limit {
            return Err(std::io::Error::other(format!("larger than {} MiB", limit / (1024 * 1024))));
        }
        Ok(())
    })?;
    Ok((name, written))
}

fn write_blob_in(dir: &Path, stem: &str, ext: &str, fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<String> {
    // Dropped files and clipboard images are private: no one else reads them,
    // whatever the umask.
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).take(48).collect();
    let stem = if stem.is_empty() { "item".to_string() } else { stem };
    for n in 1..10_000u32 {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
        let path = dir.join(&name);
        use std::os::unix::fs::OpenOptionsExt as _;
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(mut f) => {
                if let Err(e) = fill(&mut f).and_then(|()| f.flush()) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free file name"))
}

/// Reads up to `max` bytes of a stash file (previews, quick look).
pub fn read_head(path: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(max.min(64 * 1024));
    std::fs::File::open(path)?.take(max as u64).read_to_end(&mut out)?;
    Ok(out)
}

/// Bytes in a shelf's folder (flat: no sub-folders).
pub fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map(|it| it.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0)
}

/// Removes a shelf's folder.
pub fn remove_shelf_dir(shelf: u64) {
    let dir = shelf_dir(shelf);
    if let Err(e) = std::fs::remove_dir_all(&dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("stash: removing {}: {e}", dir.display());
    }
}

/// Removes one stash file.
pub fn remove_blob(dir: &Path, blob: &str) {
    // A blob name never leaves its shelf's folder.
    if blob.contains('/') || blob.starts_with('.') {
        return;
    }
    let _ = std::fs::remove_file(dir.join(blob));
}

/// What the cache holds and decides under `limit`: removes the folders of
/// evicted closed shelves and of shelves the state no longer knows.
/// Returns the plan and the bytes the open shelves hold.
pub fn enforce_limit(open: &[u64], closed: &[(u64, u64)], limit: u64) -> (Eviction, u64) {
    let root = root();
    let open_bytes: u64 = open.iter().map(|id| dir_bytes(&shelf_dir(*id))).sum();
    let closed_sizes: Vec<(u64, u64, u64)> = closed.iter().map(|(id, at)| (*id, dir_bytes(&shelf_dir(*id)), *at)).collect();
    let plan = model::plan_eviction(open_bytes, &closed_sizes, limit);
    for id in &plan.evict {
        remove_shelf_dir(*id);
    }
    // Folders of shelves that are gone for good (an emptied close whose
    // removal was interrupted, a hand-edited state).
    if let Ok(entries) = std::fs::read_dir(&root) {
        for e in entries.flatten() {
            let Some(id) = e.file_name().to_str().and_then(|n| n.parse::<u64>().ok()) else { continue };
            if !open.contains(&id) && !closed.iter().any(|c| c.0 == id) {
                remove_shelf_dir(id);
            }
        }
    }
    (plan, open_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blobs_and_their_folder_are_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("stash").join("7");
        let name = write_blob(&dir, "pic", "png", b"x").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        // The umask can only remove bits, so "no more than" holds under any.
        assert_eq!(mode(&dir) & 0o077, 0, "folder: owner only");
        assert_eq!(mode(&dir.join(name)) & 0o177, 0, "file: owner read / write only");
    }

    #[test]
    fn blobs_never_overwrite_and_streams_are_capped() {
        let dir = tempfile::tempdir().unwrap();
        let a = write_blob_in(dir.path(), "pic", "png", |f| f.write_all(b"one")).unwrap();
        let b = write_blob_in(dir.path(), "pic", "png", |f| f.write_all(b"two")).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("pic.png", "pic-2.png"));
        assert_eq!(std::fs::read(dir.path().join("pic.png")).unwrap(), b"one");
        // Unsafe characters never reach the file system.
        let c = write_blob_in(dir.path(), "../../etc/passwd", "txt", |f| f.write_all(b"x")).unwrap();
        assert!(!c.contains('/'));
        assert!(dir.path().join(&c).is_file());
        // An oversized stream fails and leaves nothing behind.
        let before = std::fs::read_dir(dir.path()).unwrap().count();
        let err = write_blob_in(dir.path(), "big", "bin", |f| {
            let n = std::io::copy(&mut std::io::repeat(7).take(11), f)?;
            if n > 10 { Err(std::io::Error::other("too big")) } else { Ok(()) }
        });
        assert!(err.is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before);
        assert_eq!(dir_bytes(dir.path()), 7);
    }

    #[test]
    fn state_files_round_trip_and_bad_ones_are_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stash.json");
        assert_eq!(load_from(&path), StashState::default(), "no file: empty stash");
        let mut s = StashState::default();
        let id = s.take_id();
        s.shelves.push(model::Shelf::new(id, 5, Some("HDMI-A-1".into()), (12.0, 34.0), (320.0, 380.0), mandara_config::stash::ShelfView::List));
        save_to(&path, &serde_json::to_string(&s).unwrap()).unwrap();
        let mut back = load_from(&path);
        s.sanitize();
        assert_eq!(back, s);
        back.shelves.clear();
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(load_from(&path), StashState::default());
        assert!(path.with_extension("json.bad").is_file(), "the unreadable file is kept");
    }

    #[test]
    fn consolidate_merges_multiple_shelves_into_one_and_preserves_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut s = StashState::default();
        let id1 = s.take_id();
        let id2 = s.take_id();
        let mut sh1 = model::Shelf::new(id1, 1, None, (0.0, 0.0), (320.0, 380.0), mandara_config::stash::ShelfView::Grid);
        sh1.minimized = true;
        let mut sh2 = model::Shelf::new(id2, 2, None, (20.0, 20.0), (320.0, 380.0), mandara_config::stash::ShelfView::Grid);
        let b1 = write_blob(&root.join(id1.to_string()), "note", "txt", b"first").unwrap();
        let b2 = write_blob(&root.join(id2.to_string()), "note", "txt", b"second").unwrap();
        let i1 = s.take_id();
        let i2 = s.take_id();
        sh1.items.push(model::Item { id: i1, added: 1, kind: model::ItemKind::Text { blob: b1, preview: "first".into(), chars: 5, html: None } });
        sh2.items.push(model::Item { id: i2, added: 2, kind: model::ItemKind::Text { blob: b2, preview: "second".into(), chars: 6, html: None } });
        s.shelves.push(sh1);
        s.shelves.push(sh2);
        consolidate_single_shelf(&mut s, root);
        assert_eq!(s.shelves.len(), 1);
        assert_eq!(s.shelves[0].id, id2, "visible shelf wins over minimized");
        assert_eq!(s.shelves[0].items.len(), 2);
        assert!(!root.join(id1.to_string()).exists());
        let mut texts: Vec<String> = s.shelves[0]
            .items
            .iter()
            .filter_map(|it| match &it.kind {
                model::ItemKind::Text { blob, .. } => std::fs::read_to_string(root.join(id2.to_string()).join(blob)).ok(),
                _ => None,
            })
            .collect();
        texts.sort();
        assert_eq!(texts, ["first", "second"]);
    }

    #[test]
    fn stale_thumbs_are_removed_and_size_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1_a.thumb"), vec![1u8; 64]).unwrap();
        std::fs::write(dir.path().join("2_b.thumb"), vec![2u8; 64]).unwrap();
        let live: std::collections::HashSet<u64> = [1].into_iter().collect();
        purge_stale_thumbs_in(dir.path(), &live, 128);
        assert!(dir.path().join("1_a.thumb").exists());
        assert!(!dir.path().join("2_b.thumb").exists());
        std::fs::write(dir.path().join("1_c.thumb"), vec![3u8; 64]).unwrap();
        purge_stale_thumbs_in(dir.path(), &live, 64);
        let remaining: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(remaining.len(), 1);
    }
}
