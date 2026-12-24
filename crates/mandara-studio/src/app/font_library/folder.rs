//! Notices fonts installed or removed by something else (the terminal, a
//! file manager) while the library is shown. The page owns the watch, so
//! nothing listens once it is left.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use notify::Watcher as _;

pub(super) struct Folder {
    watcher: notify::RecommendedWatcher,
    root: PathBuf,
    /// What is watched: the library's folder, or while there is none the
    /// nearest folder above it. Its device and inode tell a new one apart.
    watched: Option<(PathBuf, u64, u64)>,
}

/// Whether something at `path` can change which families `root` holds. The
/// hidden entries are where families are put together, and the lock.
fn matters(root: &Path, path: &Path) -> bool {
    match path.strip_prefix(root) {
        Ok(inside) => !inside.as_os_str().as_encoded_bytes().starts_with(b"."),
        Err(_) => root.starts_with(path),
    }
}

impl Folder {
    /// Runs on a background thread. The channel holds one wake-up, however
    /// many families change, and closes with the watch.
    pub fn watch(root: PathBuf) -> notify::Result<(Self, async_channel::Receiver<()>)> {
        let (tx, rx) = async_channel::bounded(1);
        let about = root.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !e.kind.is_access() && e.paths.iter().any(|p| matters(&about, p))) {
                let _ = tx.try_send(());
            }
        })?;
        let mut folder = Self { watcher, root, watched: None };
        folder.follow()?;
        Ok((folder, rx))
    }

    /// Moves the watch when the library's folder came, went or was replaced.
    pub fn follow(&mut self) -> notify::Result<()> {
        let nearest = self.root.ancestors().find_map(|path| {
            let meta = path.metadata().ok().filter(std::fs::Metadata::is_dir)?;
            Some((path.to_path_buf(), meta.dev(), meta.ino()))
        });
        if nearest == self.watched {
            return Ok(());
        }
        if let Some((old, ..)) = self.watched.take() {
            // Gone with its folder already, more often than not.
            let _ = self.watcher.unwatch(&old);
        }
        if let Some(nearest) = nearest {
            // The families' own folders too: a font can be replaced there.
            let mode = if nearest.0 == self.root { notify::RecursiveMode::Recursive } else { notify::RecursiveMode::NonRecursive };
            self.watcher.watch(&nearest.0, mode)?;
            self.watched = Some(nearest);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_families_matter() {
        let root = Path::new("/data/fonts/mandara");
        assert!(matters(root, Path::new("/data/fonts/mandara/Cairo")));
        assert!(matters(root, root) && matters(root, Path::new("/data/fonts")));
        assert!(!matters(root, Path::new("/data/fonts/mandara/.staging")));
        assert!(!matters(root, Path::new("/data/fonts/mandara/.lock")));
        assert!(!matters(root, Path::new("/data/fonts/other")));
    }

    #[test]
    fn the_watch_follows_a_folder_that_comes_and_goes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("fonts/library");
        let (mut folder, rx) = Folder::watch(root.clone()).unwrap();
        let at = |folder: &Folder| folder.watched.as_ref().unwrap().0.clone();
        assert_eq!(at(&folder), dir.path());
        std::fs::create_dir_all(&root).unwrap();
        folder.follow().unwrap();
        assert_eq!(at(&folder), root);
        let quiet = || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            while rx.try_recv().is_ok() {}
        };
        quiet();
        std::fs::create_dir(root.join("Cairo")).unwrap();
        std::fs::create_dir(root.join("Amiri")).unwrap();
        rx.recv_blocking().unwrap();
        // A font put in place of another, inside a family's folder.
        quiet();
        std::fs::write(root.join("Cairo/a.ttf"), b"other").unwrap();
        rx.recv_blocking().unwrap();
        quiet();
        // Reading them is no news.
        std::fs::read(root.join("Cairo/a.ttf")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(rx.try_recv().is_err());
        std::fs::remove_dir_all(dir.path().join("fonts")).unwrap();
        folder.follow().unwrap();
        assert_eq!(at(&folder), dir.path());
        // Nothing waits on a watch that is gone.
        drop(folder);
        while rx.recv_blocking().is_ok() {}
    }
}
