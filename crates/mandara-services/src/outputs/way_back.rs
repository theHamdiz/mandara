//! The way back from a display change nobody kept, on disk while it is
//! needed: the process that runs the countdown may end first (Studio is
//! closed, the shell restarts), and the next one takes over.
//!
//! The file is locked for as long as its process lives, so one that is
//! still counting is never taken over. It lies in the runtime folder and
//! counts for the compositor it was written under only, told by the socket
//! that one made: the clock may be set at any time.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read as _, Seek as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use mandara_config::outputs::OutputConfig;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Readable by its owner only.
const MODE: u32 = 0o600;

/// Someone throwing the file away while it is being locked: this often is
/// never bad luck.
const LOCK_ATTEMPTS: usize = 3;

/// What was there before the change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct WayBack {
    pub before: Vec<OutputConfig>,
    /// Restoring it kept failing: it waits for someone to ask again.
    pub failed: bool,
    /// How monitors were that went away meanwhile.
    #[serde(default)]
    pub away: Vec<Absent>,
}

/// How a monitor was that went away before a change to it was undone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Absent {
    #[serde(flatten)]
    pub config: OutputConfig,
    /// It came back on another connector and has its settings there. Its
    /// own may still bring the tested ones back.
    #[serde(default)]
    pub elsewhere: bool,
}

/// Another process is at a change of its own.
#[derive(Debug, PartialEq)]
pub(super) struct Taken;

/// A compositor, by the socket it made.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Session {
    device: u64,
    inode: u64,
    /// Only ever compared with itself, as an inode may be used again.
    made: (i64, i64),
}

impl Session {
    fn of(socket: &Path) -> Option<Self> {
        let of = std::fs::metadata(socket).ok()?;
        Some(Self { device: of.dev(), inode: of.ino(), made: (of.mtime(), of.mtime_nsec()) })
    }
}

#[derive(Serialize, Deserialize)]
struct Noted<W> {
    #[serde(default)]
    session: Option<Session>,
    #[serde(flatten)]
    way_back: W,
}

pub(super) struct Store {
    path: PathBuf,
    /// The compositor, if that can be told.
    session: Option<Session>,
    /// This process' own, locked.
    held: Mutex<Option<File>>,
}

impl Store {
    pub fn new(path: PathBuf, session: Option<Session>) -> Self {
        Self { path, session, held: Mutex::default() }
    }

    /// The one of this session's compositor.
    pub fn of_this_session() -> Self {
        let session = mandara_config::paths::wayland_socket().and_then(|socket| Session::of(&socket));
        Self::new(mandara_config::paths::display_undo_file(), session)
    }

    /// Keeps `way_back` for the next process, should this one end; `None`
    /// once it is no longer needed.
    pub fn note(&self, way_back: Option<&WayBack>) -> Result<(), Taken> {
        let mut held = self.held.lock();
        let result = match way_back {
            Some(way_back) => {
                if held.is_none() {
                    *held = self.locked(true)?;
                }
                held.as_mut().map_or(Ok(()), |file| write(file, &Noted { session: self.session, way_back }))
            }
            None => held.take().map_or(Ok(()), |file| self.discard(&file)),
        };
        if let Err(error) = result {
            tracing::warn!("displays: noting the arrangement from before the test: {error}");
        }
        Ok(())
    }

    /// The way back a process that ended has left. It is this one's now.
    pub fn left_behind(&self) -> Option<WayBack> {
        let mut held = self.held.lock();
        if held.is_some() {
            return None;
        }
        let mut file = self.locked(false).ok()??;
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        let noted: Option<Noted<WayBack>> = serde_json::from_str(&text).ok();
        let way_back = noted.filter(|noted| self.session.is_none() || noted.session == self.session).map(|noted| noted.way_back);
        if way_back.is_some() {
            *held = Some(file);
        } else {
            let _ = self.discard(&file);
        }
        way_back
    }

    /// The file, locked. `None` when there is none, or it can't be had.
    fn locked(&self, create: bool) -> Result<Option<File>, Taken> {
        for _ in 0..LOCK_ATTEMPTS {
            let file = match OpenOptions::new().read(true).write(true).create(create).truncate(false).mode(MODE).open(&self.path) {
                Ok(file) => file,
                Err(error) => {
                    if create {
                        tracing::warn!("displays: {}: {error}", self.path.display());
                    }
                    return Ok(None);
                }
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(Taken),
                Err(TryLockError::Error(error)) => {
                    tracing::warn!("displays: locking {}: {error}", self.path.display());
                    return Ok(None);
                }
            }
            // Someone may have thrown this very file away meanwhile.
            let inode = |of: std::io::Result<std::fs::Metadata>| of.map(|of| of.ino()).ok();
            if inode(file.metadata()) == inode(std::fs::metadata(&self.path)) {
                return Ok(Some(file));
            }
        }
        Ok(None)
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

fn write(file: &mut File, way_back: &Noted<&WayBack>) -> std::io::Result<()> {
    let text = serde_json::to_vec(way_back)?;
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn way_back(failed: bool) -> WayBack {
        WayBack { before: vec![OutputConfig { name: "DP-1".into(), scale: Some(1.5), ..Default::default() }], failed, away: Vec::new() }
    }

    #[test]
    fn a_way_back_is_taken_over_once_its_process_is_gone_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        let (studio, shell) = (Store::new(path.clone(), None), Store::new(path.clone(), None));
        assert_eq!(shell.left_behind(), None);
        assert!(!path.exists(), "asking leaves no file");
        studio.note(Some(&way_back(false))).unwrap();
        assert_eq!(shell.left_behind(), None, "still counting");
        assert_eq!(shell.note(Some(&way_back(true))), Err(Taken), "and says so");
        shell.note(None).unwrap();
        assert!(path.exists(), "and nobody else's to write or throw away");
        studio.note(Some(&way_back(true))).unwrap();
        drop(studio);
        assert_eq!(shell.left_behind(), Some(way_back(true)), "its last word");
        assert_eq!(shell.left_behind(), None, "its own by now");
        assert_eq!(Store::new(path.clone(), None).left_behind(), None);
        shell.note(None).unwrap();
        assert!(!path.exists(), "gone once used");
    }

    /// A child has its parent's open files until it becomes another program.
    #[test]
    fn a_child_just_started_does_not_hold_on_to_a_way_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        let studio = Store::new(path.clone(), None);
        studio.note(Some(&way_back(false))).unwrap();
        let _child = studio.held.lock().as_ref().unwrap().try_clone().unwrap();
        drop(studio);
        assert_eq!(Store::new(path, None).left_behind(), Some(way_back(false)));
    }

    #[test]
    fn a_way_back_from_another_session_or_cut_off_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let (path, socket) = (dir.path().join("undo.json"), dir.path().join("wayland-1"));
        std::fs::write(&socket, "").unwrap();
        let session = Session::of(&socket);
        assert!(session.is_some());
        Store::new(path.clone(), session).note(Some(&way_back(false))).unwrap();
        // The clock was set back a day after the session started.
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 60 * 60);
        File::options().write(true).open(&path).unwrap().set_modified(before).unwrap();
        assert_eq!(Store::new(path.clone(), Session::of(&socket)).left_behind(), Some(way_back(false)));
        // The next compositor makes a socket of its own.
        let next = dir.path().join("next");
        std::fs::write(&next, "").unwrap();
        std::fs::rename(&next, &socket).unwrap();
        assert_eq!(Store::new(path.clone(), Session::of(&socket)).left_behind(), None);
        assert!(!path.exists());
        std::fs::write(&path, "{\"before\":[").unwrap();
        assert_eq!(Store::new(path.clone(), None).left_behind(), None);
        assert!(!path.exists());
    }
}
