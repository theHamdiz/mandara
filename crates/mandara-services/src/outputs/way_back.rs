//! The way back from a display change nobody kept, on disk while it is
//! needed: the process that runs the countdown may end first (Studio is
//! closed, the shell restarts), and the next one takes over.
//!
//! The file is locked for as long as its process lives, so one that is
//! still counting is never taken over. It lies in the runtime folder and
//! counts for the compositor it was written under only.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Seek as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::time::SystemTime;

use mandara_config::outputs::OutputConfig;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Readable by its owner only.
const MODE: u32 = 0o600;

/// What was there before the change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct WayBack {
    pub before: Vec<OutputConfig>,
    /// Restoring it kept failing: it waits for someone to ask again.
    pub failed: bool,
}

pub(super) struct Store {
    path: PathBuf,
    /// When the compositor started, if that can be told.
    session: Option<SystemTime>,
    /// This process' own, locked.
    held: Mutex<Option<File>>,
}

impl Store {
    pub fn new(path: PathBuf, session: Option<SystemTime>) -> Self {
        Self { path, session, held: Mutex::default() }
    }

    /// The one of this session's compositor.
    pub fn of_this_session() -> Self {
        let socket = mandara_config::paths::wayland_socket();
        let session = socket.and_then(|socket| std::fs::metadata(socket).ok()?.modified().ok());
        Self::new(mandara_config::paths::display_undo_file(), session)
    }

    /// Keeps `way_back` for the next process, should this one end; `None`
    /// once it is no longer needed.
    pub fn note(&self, way_back: Option<&WayBack>) {
        let mut held = self.held.lock();
        let result = match way_back {
            Some(way_back) => {
                if held.is_none() {
                    *held = self.locked(true);
                }
                held.as_mut().map_or(Ok(()), |file| write(file, way_back))
            }
            None => held.take().map_or(Ok(()), |file| self.discard(&file)),
        };
        if let Err(error) = result {
            tracing::warn!("displays: noting the arrangement from before the test: {error}");
        }
    }

    /// The way back a process that ended has left. It is this one's now.
    pub fn left_behind(&self) -> Option<WayBack> {
        let mut held = self.held.lock();
        if held.is_some() {
            return None;
        }
        let mut file = self.locked(false)?;
        let mut text = String::new();
        let current = file.metadata().and_then(|m| m.modified()).is_ok_and(|written| self.session.is_none_or(|started| written >= started));
        let way_back = (current && file.read_to_string(&mut text).is_ok()).then(|| serde_json::from_str(&text).ok()).flatten();
        if way_back.is_some() {
            *held = Some(file);
        } else {
            let _ = self.discard(&file);
        }
        way_back
    }

    /// The file, unless another process has it.
    fn locked(&self, create: bool) -> Option<File> {
        let file = OpenOptions::new().read(true).write(true).create(create).truncate(false).mode(MODE).open(&self.path).ok()?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Error(error)) => {
                tracing::warn!("displays: locking {}: {error}", self.path.display());
                return None;
            }
        }
        // Someone may have thrown this very file away meanwhile.
        let same = std::fs::metadata(&self.path).ok()?.ino() == file.metadata().ok()?.ino();
        same.then_some(file)
    }

    /// Emptied first: whoever has it open already finds nothing in it.
    fn discard(&self, file: &File) -> std::io::Result<()> {
        file.set_len(0)?;
        std::fs::remove_file(&self.path)
    }
}

impl Drop for Store {
    /// Closing the file isn't enough: a child this process is just starting
    /// has it open, and so locked, until it becomes another program.
    fn drop(&mut self) {
        if let Some(file) = self.held.get_mut() {
            let _ = file.unlock();
        }
    }
}

fn write(file: &mut File, way_back: &WayBack) -> std::io::Result<()> {
    let text = serde_json::to_vec(way_back)?;
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn way_back(failed: bool) -> WayBack {
        WayBack { before: vec![OutputConfig { name: "DP-1".into(), scale: Some(1.5), ..Default::default() }], failed }
    }

    #[test]
    fn a_way_back_is_taken_over_once_its_process_is_gone_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        let (studio, shell) = (Store::new(path.clone(), None), Store::new(path.clone(), None));
        assert_eq!(shell.left_behind(), None);
        assert!(!path.exists(), "asking leaves no file");
        studio.note(Some(&way_back(false)));
        assert_eq!(shell.left_behind(), None, "still counting");
        shell.note(Some(&way_back(true)));
        shell.note(None);
        assert!(path.exists(), "and nobody else's to write or throw away");
        studio.note(Some(&way_back(true)));
        drop(studio);
        assert_eq!(shell.left_behind(), Some(way_back(true)), "its last word");
        assert_eq!(shell.left_behind(), None, "its own by now");
        assert_eq!(Store::new(path.clone(), None).left_behind(), None);
        shell.note(None);
        assert!(!path.exists(), "gone once used");
    }

    /// A child has its parent's open files until it becomes another program.
    #[test]
    fn a_child_just_started_does_not_hold_on_to_a_way_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        let studio = Store::new(path.clone(), None);
        studio.note(Some(&way_back(false)));
        let _child = studio.held.lock().as_ref().unwrap().try_clone().unwrap();
        drop(studio);
        assert_eq!(Store::new(path, None).left_behind(), Some(way_back(false)));
    }

    #[test]
    fn a_way_back_from_another_session_or_cut_off_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        Store::new(path.clone(), None).note(Some(&way_back(false)));
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        assert_eq!(Store::new(path.clone(), Some(later)).left_behind(), None, "from before the compositor started");
        assert!(!path.exists());
        std::fs::write(&path, "{\"before\":[").unwrap();
        assert_eq!(Store::new(path.clone(), None).left_behind(), None);
        assert!(!path.exists());
    }
}
