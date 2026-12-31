//! Stash on disk. Every function here blocks: call them on a background
//! thread, never on the UI thread.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::model::{self, Eviction, StashState};

static STATE_IO_LOCK: Mutex<()> = Mutex::new(());
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static LAST_SAVED_SEQ: AtomicU64 = AtomicU64::new(0);

/// Returns a monotonically increasing snapshot sequence number so older
/// background saves can never overwrite newer state on disk.
pub fn next_save_seq() -> u64 {
    SAVE_SEQ.fetch_add(1, Ordering::AcqRel) + 1
}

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

/// Extracts the numeric shelf id from a shelf folder path.
pub fn shelf_id_from_dir(dir: &Path) -> Option<u64> {
    dir.file_name().and_then(|n| n.to_str()).and_then(|s| s.parse::<u64>().ok())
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

/// Outcome of non-destructively staging item blobs from `from_dir` into `to_dir`.
#[derive(Debug, Default)]
pub struct StagedRelocation {
    /// Items ready to move into the destination shelf, with destination blob names.
    pub moved_items: Vec<model::Item>,
    /// Items whose blobs could not be staged (kept intact with original blob names).
    pub unmoved_items: Vec<model::Item>,
    /// Source blob files in `from_dir` safe to remove only after saving the manifest.
    pub staged_sources: Vec<PathBuf>,
    /// Newly staged destination files in `to_dir` to delete on rollback.
    pub staged_destinations: Vec<PathBuf>,
}

fn copy_blob_atomic(src: &Path, dst: &Path, to_dir: &Path, seq: u64) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let pid = std::process::id();
    let mut tmp = None;
    for attempt in 0..1000u32 {
        let candidate = to_dir.join(format!(".stage-{pid}-{seq}-{attempt}.tmp"));
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&candidate) {
            Ok(mut out) => {
                let res = std::fs::File::open(src).and_then(|mut inp| {
                    std::io::copy(&mut inp, &mut out)?;
                    out.flush()
                });
                drop(out);
                if let Err(err) = res {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(err);
                }
                tmp = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let tmp = tmp.ok_or_else(|| std::io::Error::other("no temporary staging name"))?;
    match std::fs::hard_link(&tmp, dst) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
        Err(_) => copy_blob_no_hardlink(src, dst, &tmp),
    }
}

fn copy_blob_no_hardlink(src: &Path, dst: &Path, tmp: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    #[cfg(target_os = "linux")]
    match rustix::fs::renameat_with(rustix::fs::CWD, tmp, rustix::fs::CWD, dst, rustix::fs::RenameFlags::NOREPLACE) {
        Ok(()) => return Ok(()),
        Err(rustix::io::Errno::EXIST) => {
            let _ = std::fs::remove_file(tmp);
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        Err(rustix::io::Errno::NOSYS | rustix::io::Errno::NOTSUP | rustix::io::Errno::INVAL) => {}
        Err(err) => {
            let _ = std::fs::remove_file(tmp);
            return Err(std::io::Error::from(err));
        }
    }
    // Neither `hard_link` nor `renameat2(RENAME_NOREPLACE)` succeeded: remove the
    // temp staging file and claim `dst` atomically via `O_CREAT | O_EXCL`.
    let _ = std::fs::remove_file(tmp);
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dst)?;
    let res = std::fs::File::open(src).and_then(|mut inp| {
        std::io::copy(&mut inp, &mut out)?;
        out.flush()
    });
    drop(out);
    if let Err(err) = res {
        let _ = std::fs::remove_file(dst);
        return Err(err);
    }
    Ok(())
}

fn stage_single_blob(from_dir: &Path, to_dir: &Path, blob: &str, seq: &mut u64) -> std::io::Result<(String, PathBuf, PathBuf)> {
    if blob.is_empty() || blob.contains('/') || blob.contains('\\') || blob.starts_with('.') {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let src = from_dir.join(blob);
    if !src.is_file() {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    }
    let p = Path::new(blob);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("item");
    let ext = p.extension().and_then(|s| s.to_str());
    for n in 1..10_000u32 {
        let candidate = if n == 1 {
            blob.to_string()
        } else if let Some(ext) = ext {
            format!("{stem}-{n}.{ext}")
        } else {
            format!("{stem}-{n}")
        };
        let dst = to_dir.join(&candidate);
        match std::fs::hard_link(&src, &dst) {
            Ok(()) => return Ok((candidate, src, dst)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                *seq += 1;
                match copy_blob_atomic(&src, &dst, to_dir, *seq) {
                    Ok(()) => return Ok((candidate, src, dst)),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                }
            }
        }
    }
    Err(std::io::Error::other("no free target blob name"))
}

/// Non-destructively stages blob files for `items` from `from_dir` into `to_dir`,
/// renaming on collision so existing targets are never overwritten and keeping all
/// source files intact until the caller commits cleanup.
pub fn stage_item_blobs(from_dir: &Path, to_dir: &Path, items: &[model::Item]) -> StagedRelocation {
    if items.is_empty() || from_dir == to_dir {
        return StagedRelocation { moved_items: items.to_vec(), ..Default::default() };
    }
    let has_blobs = items.iter().any(|i| i.kind.blobs().next().is_some());
    if has_blobs {
        use std::os::unix::fs::DirBuilderExt as _;
        if let Err(e) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(to_dir) {
            tracing::warn!("stash: creating {}: {e}", to_dir.display());
            let mut out = StagedRelocation::default();
            for item in items {
                if item.kind.blobs().next().is_none() {
                    out.moved_items.push(item.clone());
                } else {
                    out.unmoved_items.push(item.clone());
                }
            }
            return out;
        }
    }
    let mut out = StagedRelocation::default();
    let mut seq = 0u64;
    for item in items {
        let mut staged = item.clone();
        let mut item_srcs = Vec::new();
        let mut item_dsts = Vec::new();
        let ok = match &mut staged.kind {
            model::ItemKind::Image { blob, .. } | model::ItemKind::Data { blob, .. } => match stage_single_blob(from_dir, to_dir, blob, &mut seq) {
                Ok((name, src, dst)) => {
                    *blob = name;
                    item_srcs.push(src);
                    item_dsts.push(dst);
                    true
                }
                Err(_) => false,
            },
            model::ItemKind::Text { blob, html, .. } => {
                let main_ok = match stage_single_blob(from_dir, to_dir, blob, &mut seq) {
                    Ok((name, src, dst)) => {
                        *blob = name;
                        item_srcs.push(src);
                        item_dsts.push(dst);
                        true
                    }
                    Err(_) => false,
                };
                let html_ok = if !main_ok {
                    false
                } else if let Some(h) = html {
                    match stage_single_blob(from_dir, to_dir, h, &mut seq) {
                        Ok((name, src, dst)) => {
                            *h = name;
                            item_srcs.push(src);
                            item_dsts.push(dst);
                            true
                        }
                        Err(_) => false,
                    }
                } else {
                    true
                };
                main_ok && html_ok
            }
            model::ItemKind::Url { icon: Some(blob), .. } => match stage_single_blob(from_dir, to_dir, blob, &mut seq) {
                Ok((name, src, dst)) => {
                    *blob = name;
                    item_srcs.push(src);
                    item_dsts.push(dst);
                    true
                }
                Err(_) => false,
            },
            model::ItemKind::Url { icon: None, .. } | model::ItemKind::File { .. } => true,
        };
        if ok {
            out.staged_sources.extend(item_srcs);
            out.staged_destinations.extend(item_dsts);
            out.moved_items.push(staged);
        } else {
            rollback_staged_destinations(&item_dsts);
            out.unmoved_items.push(item.clone());
        }
    }
    out
}

/// Removes staged destination copies when a relocation is aborted or save fails.
pub fn rollback_staged_destinations(destinations: &[PathBuf]) {
    for path in destinations {
        let _ = std::fs::remove_file(path);
    }
}

/// Deletes original source blobs (and `from_dir` when all items moved) after
/// the updated manifest is durably on disk.
pub fn commit_relocation_cleanup(from_dir: &Path, sources: &[PathBuf], remove_dir: bool) {
    for src in sources {
        if let Err(e) = std::fs::remove_file(src)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("stash: removing {}: {e}", src.display());
        }
    }
    if remove_dir
        && let Err(e) = std::fs::remove_dir_all(from_dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("stash: removing {}: {e}", from_dir.display());
    }
}

/// Folds any legacy multi-shelf entries in `state` into a single active shelf,
/// staging blobs non-destructively and persisting `save_path` (when given) before
/// deleting any source blob or directory.
#[cfg(test)]
pub fn consolidate_single_shelf_to(state: &mut StashState, save_path: Option<&Path>, root_dir: &Path) {
    consolidate_single_shelf_with_seq(state, save_path, root_dir, None, None);
}

fn consolidate_single_shelf_with_seq(state: &mut StashState, save_path: Option<&Path>, root_dir: &Path, seq: Option<u64>, last_saved: Option<&AtomicU64>) {
    if state.shelves.len() <= 1 {
        return;
    }
    let keep_ix = state.shelves.iter().position(|s| !s.minimized).unwrap_or(0);
    let original_shelves = state.shelves.clone();
    let all = std::mem::take(&mut state.shelves);
    let mut primary = None;
    let mut secondaries = Vec::new();
    for (ix, sh) in all.into_iter().enumerate() {
        if ix == keep_ix {
            primary = Some(sh);
        } else {
            secondaries.push(sh);
        }
    }
    let Some(mut primary) = primary else {
        state.shelves = original_shelves;
        return;
    };
    let primary_dir = root_dir.join(primary.id.to_string());
    let mut cleanups = Vec::new();
    let mut staged_destinations = Vec::new();
    let mut remaining_secondaries = Vec::new();
    for mut sec in secondaries {
        let sec_dir = root_dir.join(sec.id.to_string());
        let reloc = stage_item_blobs(&sec_dir, &primary_dir, &sec.items);
        primary.items.extend(reloc.moved_items);
        staged_destinations.extend(reloc.staged_destinations);
        let all_moved = reloc.unmoved_items.is_empty();
        cleanups.push((sec_dir, reloc.staged_sources, all_moved));
        if !all_moved {
            sec.items = reloc.unmoved_items;
            sec.minimized = true;
            remaining_secondaries.push(sec);
        }
    }
    state.shelves.push(primary);
    state.shelves.extend(remaining_secondaries);
    if let Some(path) = save_path {
        let saved = serde_json::to_string(state)
            .map_err(anyhow::Error::from)
            .and_then(|json| save_to(path, &json));
        if let Err(err) = saved {
            tracing::warn!("stash: saving consolidated state failed ({err:#}); keeping original shelves");
            rollback_staged_destinations(&staged_destinations);
            state.shelves = original_shelves;
            return;
        }
        if let (Some(seq), Some(last_saved)) = (seq, last_saved) {
            last_saved.store(seq, Ordering::Release);
        }
    }
    for (sec_dir, sources, remove_dir) in cleanups {
        commit_relocation_cleanup(&sec_dir, &sources, remove_dir);
    }
}

/// Removes cached disk thumbnails generated for `items`.
pub fn remove_items_thumbs(items: &std::collections::HashSet<u64>) {
    remove_items_thumbs_in(&thumbs_root(), items);
}

pub fn remove_items_thumbs_in(thumbs_dir: &Path, items: &std::collections::HashSet<u64>) {
    if items.is_empty() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(thumbs_dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if thumb_item(&name.to_string_lossy()).is_some_and(|id| items.contains(&id)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The item a pre-scaled thumbnail is of, by its file's name.
fn thumb_item(name: &str) -> Option<u64> {
    name.split('_').next()?.parse().ok()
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
        if !thumb_item(&name.to_string_lossy()).is_some_and(|id| live_items.contains(&id)) {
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
    let _guard = STATE_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load_from(&state_path());
    if state.shelves.len() > 1 {
        let seq = next_save_seq();
        consolidate_single_shelf_with_seq(&mut state, Some(&state_path()), &root(), Some(seq), Some(&LAST_SAVED_SEQ));
    }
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
            // Earlier versions kept paths as they were given.
            for item in state.shelves.iter_mut().chain(state.closed.iter_mut().map(|c| &mut c.shelf)).flat_map(|s| &mut s.items) {
                if let model::ItemKind::File { path, .. } = &mut item.kind {
                    *path = super::ingest::plain(path);
                }
            }
            state
        }
        Err(e) => {
            tracing::warn!("stash: {} is not a stash ({e}); kept as stash.json.bad", path.display());
            let _ = std::fs::rename(path, path.with_extension("json.bad"));
            StashState::default()
        }
    }
}

pub fn save_to(path: &Path, json: &str) -> anyhow::Result<()> {
    mandara_config::write_atomic(path, json.as_bytes())
}

/// Serializes manifest writes and commits relocation cleanups in snapshot
/// sequence order so an older save never overwrites a newer snapshot or deletes
/// sources prematurely.
pub fn save_sequenced_with_cleanups(seq: u64, json: &str, cleanups: &[(PathBuf, Vec<PathBuf>, bool)]) -> anyhow::Result<()> {
    save_sequenced_into(&state_path(), &STATE_IO_LOCK, &LAST_SAVED_SEQ, seq, json, cleanups)
}

fn save_sequenced_into(path: &Path, io_lock: &Mutex<()>, last_saved: &AtomicU64, seq: u64, json: &str, cleanups: &[(PathBuf, Vec<PathBuf>, bool)]) -> anyhow::Result<()> {
    let _guard = io_lock.lock().unwrap_or_else(|e| e.into_inner());
    if seq > last_saved.load(Ordering::Acquire) {
        save_to(path, json)?;
        last_saved.store(seq, Ordering::Release);
    }
    for (from_dir, sources, remove_dir) in cleanups {
        commit_relocation_cleanup(from_dir, sources, *remove_dir);
    }
    Ok(())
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

/// Computes which closed shelves and orphaned on-disk folders are eligible for
/// eviction under `limit` without deleting any folders yet.
pub fn plan_eviction_scan(open: &[u64], closed: &[(u64, u64)], protected: &[u64], limit: u64) -> (Eviction, u64, Vec<u64>) {
    plan_eviction_scan_in(&root(), open, closed, protected, limit)
}

fn plan_eviction_scan_in(root: &Path, open: &[u64], closed: &[(u64, u64)], protected: &[u64], limit: u64) -> (Eviction, u64, Vec<u64>) {
    let open_bytes: u64 = open.iter().map(|id| dir_bytes(&root.join(id.to_string()))).sum();
    let closed_sizes: Vec<(u64, u64, u64)> = closed
        .iter()
        .filter(|(id, _)| !protected.contains(id))
        .map(|(id, at)| (*id, dir_bytes(&root.join(id.to_string())), *at))
        .collect();
    let plan = model::plan_eviction(open_bytes, &closed_sizes, limit);
    // Folders of shelves that are gone for good (an emptied close whose
    // removal was interrupted, a hand-edited state).
    let mut orphans = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten() {
            let Some(id) = e.file_name().to_str().and_then(|n| n.parse::<u64>().ok()) else { continue };
            if !open.contains(&id) && !closed.iter().any(|c| c.0 == id) && !protected.contains(&id) {
                orphans.push(id);
            }
        }
    }
    (plan, open_bytes, orphans)
}

/// Removes `evict` and orphan folders under `limit`, returning the eviction plan
/// and open bytes (used by storage unit tests).
#[cfg(test)]
fn enforce_limit_in(root: &Path, open: &[u64], closed: &[(u64, u64)], protected: &[u64], limit: u64) -> (Eviction, u64) {
    let (plan, open_bytes, orphans) = plan_eviction_scan_in(root, open, closed, protected, limit);
    for id in plan.evict.iter().chain(&orphans) {
        let _ = std::fs::remove_dir_all(root.join(id.to_string()));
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
        // Saved as it was given once: read as the plain path.
        let file = |path: &str| model::Item { id: 9, added: 1, moved: 0, kind: model::ItemKind::File { path: path.into(), dir: false, mime: "text/plain".into() } };
        s.shelves[0].items = vec![file("/nowhere/../all/./report.txt")];
        save_to(&path, &serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(load_from(&path).shelves[0].items, [file("/all/report.txt")]);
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
        sh1.items.push(model::Item { id: i1, added: 1, moved: 0, kind: model::ItemKind::Text { blob: b1, preview: "first".into(), chars: 5, html: None } });
        sh2.items.push(model::Item { id: i2, added: 2, moved: 0, kind: model::ItemKind::Text { blob: b2, preview: "second".into(), chars: 6, html: None } });
        s.shelves.push(sh1);
        s.shelves.push(sh2);
        consolidate_single_shelf_to(&mut s, None, root);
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
    fn stage_item_blobs_handles_collisions_and_partial_failures_safely() {
        let dir = tempfile::tempdir().unwrap();
        let from_dir = dir.path().join("from");
        let to_dir = dir.path().join("to");
        let existing_dst = write_blob(&to_dir, "note", "txt", b"existing").unwrap();
        assert_eq!(existing_dst, "note.txt");

        let b_ok = write_blob(&from_dir, "note", "txt", b"from-closed").unwrap();
        let b_partial = write_blob(&from_dir, "rich", "txt", b"body").unwrap();

        let items = vec![
            model::Item {
                id: 1,
                added: 1,
                moved: 0,
                kind: model::ItemKind::Text { blob: b_ok.clone(), preview: "from-closed".into(), chars: 11, html: None },
            },
            model::Item {
                id: 2,
                added: 2,
                moved: 0,
                kind: model::ItemKind::Text { blob: b_partial.clone(), preview: "body".into(), chars: 4, html: Some("missing.html".into()) },
            },
        ];

        let reloc = stage_item_blobs(&from_dir, &to_dir, &items);
        assert_eq!(reloc.moved_items.len(), 1);
        assert_eq!(reloc.unmoved_items.len(), 1);
        assert_eq!(reloc.unmoved_items[0].id, 2);
        // Existing target file in `to_dir` was never overwritten.
        assert_eq!(std::fs::read(to_dir.join("note.txt")).unwrap(), b"existing");
        // Colliding staged file received a suffix, and partial item's first blob was rolled back.
        let model::ItemKind::Text { blob: ref moved_blob, .. } = reloc.moved_items[0].kind else { panic!("expected text") };
        assert_eq!(moved_blob, "note-2.txt");
        assert_eq!(std::fs::read(to_dir.join("note-2.txt")).unwrap(), b"from-closed");
        assert!(!to_dir.join("rich.txt").exists(), "rolled back failed multi-blob item from target");
        // Sources remain untouched until explicit commit cleanup.
        assert!(from_dir.join("note.txt").is_file());
        assert!(from_dir.join("rich.txt").is_file());
    }

    #[test]
    fn consolidate_rolls_back_on_save_error_and_preserves_unmoved_secondary_shelf() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let mut s = StashState::default();
        let id1 = s.take_id();
        let id2 = s.take_id();
        let mut sh1 = model::Shelf::new(id1, 1, None, (0.0, 0.0), (320.0, 380.0), mandara_config::stash::ShelfView::Grid);
        sh1.minimized = true;
        let sh2 = model::Shelf::new(id2, 2, None, (20.0, 20.0), (320.0, 380.0), mandara_config::stash::ShelfView::Grid);

        let b_good = write_blob(&root.join(id1.to_string()), "good", "txt", b"good").unwrap();
        let i_good = s.take_id();
        let i_bad = s.take_id();
        sh1.items.push(model::Item { id: i_good, added: 1, moved: 0, kind: model::ItemKind::Text { blob: b_good, preview: "good".into(), chars: 4, html: None } });
        sh1.items.push(model::Item { id: i_bad, added: 2, moved: 0, kind: model::ItemKind::Text { blob: "missing.txt".into(), preview: "bad".into(), chars: 3, html: None } });
        s.shelves.push(sh1);
        s.shelves.push(sh2);

        // Saving through a blocker file fails: pre-consolidation state and directories must survive.
        let blocker = root.join("blocker");
        std::fs::write(&blocker, b"not a dir").unwrap();
        let failing_save = blocker.join("stash.json");
        consolidate_single_shelf_to(&mut s, Some(&failing_save), root);
        assert_eq!(s.shelves.len(), 2);
        assert!(root.join(id1.to_string()).join("good.txt").is_file());
        assert!(!root.join(id2.to_string()).join("good.txt").exists(), "destination rolled back on save error");

        // Saving to a valid path commits the good item and preserves the secondary shelf for the unmoved item.
        let ok_save = root.join("stash.json");
        consolidate_single_shelf_to(&mut s, Some(&ok_save), root);
        assert_eq!(s.shelves.len(), 2);
        assert_eq!(s.shelves[0].id, id2);
        assert_eq!(s.shelves[0].items.len(), 1);
        assert_eq!(s.shelves[1].id, id1);
        assert!(s.shelves[1].minimized);
        assert_eq!(s.shelves[1].items.len(), 1);
        assert_eq!(s.shelves[1].items[0].id, i_bad);
        assert!(!root.join(id1.to_string()).join("good.txt").exists());
        assert!(root.join(id2.to_string()).join("good.txt").is_file());
        s.sanitize();
        assert_eq!(load_from(&ok_save), s);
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
        // Those of items that go, by their whole id.
        for name in ["1_a.thumb", "10_a.thumb", "3_a.thumb", "other"] {
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        remove_items_thumbs_in(dir.path(), &[1, 3].into_iter().collect());
        let mut left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left, ["10_a.thumb", "other"]);
    }

    #[test]
    fn copy_blob_no_hardlink_never_overwrites_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        let tmp = dir.path().join("tmp.txt");
        let dst = dir.path().join("dst.txt");
        std::fs::write(&src, b"new-content").unwrap();
        std::fs::write(&tmp, b"new-content").unwrap();
        std::fs::write(&dst, b"existing-content").unwrap();

        let err = copy_blob_no_hardlink(&src, &dst, &tmp).expect_err("existing target must fail with AlreadyExists");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&dst).unwrap(), b"existing-content");
        assert!(!tmp.exists(), "temp file cleaned on collision");

        let dst_fresh = dir.path().join("fresh.txt");
        std::fs::write(&tmp, b"new-content").unwrap();
        copy_blob_no_hardlink(&src, &dst_fresh, &tmp).unwrap();
        assert_eq!(std::fs::read(&dst_fresh).unwrap(), b"new-content");
        assert!(!tmp.exists());
    }

    #[test]
    fn stage_item_blobs_keeps_blobless_items_when_target_dir_cannot_be_created() {
        let dir = tempfile::tempdir().unwrap();
        let from_dir = dir.path().join("from");
        let blob = write_blob(&from_dir, "doc", "txt", b"hello").unwrap();
        let blocked_to = dir.path().join("blocked");
        std::fs::write(&blocked_to, b"not a directory").unwrap();

        let items = vec![
            model::Item {
                id: 1,
                added: 1,
                moved: 0,
                kind: model::ItemKind::Url { url: "https://mandara.dev".into(), title: None, icon: None },
            },
            model::Item {
                id: 2,
                added: 2,
                moved: 0,
                kind: model::ItemKind::File { path: PathBuf::from("/tmp/x"), dir: false, mime: "text/plain".into() },
            },
            model::Item {
                id: 3,
                added: 3,
                moved: 0,
                kind: model::ItemKind::Text { blob, preview: "hello".into(), chars: 5, html: None },
            },
        ];

        let reloc = stage_item_blobs(&from_dir, &blocked_to, &items);
        let moved_ids: Vec<u64> = reloc.moved_items.iter().map(|i| i.id).collect();
        let unmoved_ids: Vec<u64> = reloc.unmoved_items.iter().map(|i| i.id).collect();
        assert_eq!(moved_ids, [1, 2]);
        assert_eq!(unmoved_ids, [3]);
    }

    #[test]
    fn save_sequenced_prevents_stale_writes_and_enforce_limit_protects_restoring_closed() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("stash.json");
        let io_lock = Mutex::new(());
        let last_saved = AtomicU64::new(0);
        let from_dir = dir.path().join("9");
        let src = from_dir.join("note.txt");
        std::fs::create_dir_all(&from_dir).unwrap();
        std::fs::write(&src, b"note").unwrap();

        // Newer snapshot (seq = 2) writes first; older snapshot (seq = 1) arriving later must not overwrite it.
        save_sequenced_into(&state_file, &io_lock, &last_saved, 2, "{\"seq\":2}", &[(from_dir.clone(), vec![src.clone()], true)]).unwrap();
        assert!(!from_dir.exists());
        save_sequenced_into(&state_file, &io_lock, &last_saved, 1, "{\"seq\":1}", &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&state_file).unwrap(), "{\"seq\":2}");

        // enforce_limit_in must not evict or orphan-delete closed shelves in `protected`.
        let root = dir.path().join("cache");
        let restoring_dir = root.join("10");
        let evictable_dir = root.join("11");
        std::fs::create_dir_all(&restoring_dir).unwrap();
        std::fs::create_dir_all(&evictable_dir).unwrap();
        std::fs::write(restoring_dir.join("a.bin"), vec![1u8; 64]).unwrap();
        std::fs::write(evictable_dir.join("b.bin"), vec![2u8; 64]).unwrap();

        let (plan, _open_bytes) = enforce_limit_in(&root, &[], &[(10, 100), (11, 200)], &[10], 10);
        assert_eq!(plan.evict, [11]);
        assert!(restoring_dir.join("a.bin").is_file(), "protected restoring shelf folder preserved");
        assert!(!evictable_dir.exists(), "non-protected oldest closed shelf evicted");
    }

    #[test]
    fn consolidation_advances_save_seq_and_plan_scan_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("stash.json");
        let root = dir.path().join("shelves");
        let io_lock = Mutex::new(());
        let last_saved = AtomicU64::new(0);

        let mut state = StashState::default();
        let a = state.take_id();
        let b = state.take_id();
        let item = state.take_id();
        let mut sh_a = model::Shelf::new(a, 1, None, (0.0, 0.0), (320.0, 380.0), mandara_config::stash::ShelfView::List);
        sh_a.minimized = false;
        let mut sh_b = model::Shelf::new(b, 2, None, (0.0, 0.0), (320.0, 380.0), mandara_config::stash::ShelfView::List);
        let b_dir = root.join(b.to_string());
        let blob = write_blob(&b_dir, "keep", "txt", b"payload").unwrap();
        sh_b.items.push(model::Item { id: item, added: 1, moved: 0, kind: model::ItemKind::Text { blob, preview: "payload".into(), chars: 7, html: None } });
        state.shelves.push(sh_a);
        state.shelves.push(sh_b);

        // An older queued save (seq = 5) vs consolidation (seq = 6) must not overwrite consolidation.
        consolidate_single_shelf_with_seq(&mut state, Some(&state_file), &root, Some(6), Some(&last_saved));
        assert_eq!(last_saved.load(Ordering::Acquire), 6);
        assert_eq!(state.shelves.len(), 1);
        let consolidated_json = std::fs::read_to_string(&state_file).unwrap();
        save_sequenced_into(&state_file, &io_lock, &last_saved, 5, "{\"stale\":true}", &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&state_file).unwrap(), consolidated_json);

        // `plan_eviction_scan_in` never deletes directories prematurely.
        let closed_dir = root.join("99");
        std::fs::create_dir_all(&closed_dir).unwrap();
        std::fs::write(closed_dir.join("x.bin"), vec![7u8; 64]).unwrap();
        let (plan, _, orphans) = plan_eviction_scan_in(&root, &[a], &[(99, 1)], &[], 1);
        assert_eq!(plan.evict, [99]);
        assert!(orphans.is_empty());
        assert!(closed_dir.join("x.bin").is_file(), "scan phase must not delete directories yet");
    }
}
