//! The way back from a display change nobody kept, on disk while it is
//! needed: the process that runs the countdown may end first (Studio is
//! closed, the shell restarts), and the next one takes over.
//!
//! The file is locked while its process has a change to undo, so one that is
//! still counting is never taken over. One that only waits for a monitor to
//! come back leaves it to whoever wants it. It lies in the runtime folder and
//! counts for the compositor it was written under only, told by the socket
//! that one made: the clock may be set at any time.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read as _, Write as _};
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

/// Why the way back isn't on disk.
#[derive(Debug, PartialEq)]
pub(super) enum Unnoted {
    /// Another process is at a change of its own.
    Taken,
    Failed(String),
}

impl<E: std::error::Error> From<E> for Unnoted {
    fn from(error: E) -> Self {
        Self::Failed(error.to_string())
    }
}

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
    /// This process' own, locked: it has a change to undo.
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
    pub fn note(&self, way_back: Option<&WayBack>) -> Result<(), Unnoted> {
        let mut held = self.held.lock();
        let Some(way_back) = way_back else {
            let file = match held.take() {
                Some(file) => Some(file),
                // One this process let go of, unless it is another's by now.
                None => self.locked(false)?.filter(|file| self.read(file).is_none_or(|left| left.before.is_empty())),
            };
            return file.map_or(Ok(()), |file| Ok(self.discard(&file)?));
        };
        let first = held.is_none();
        if first {
            *held = self.locked(true)?;
        }
        match self.replace(&Noted { session: self.session, way_back }) {
            Ok(file) => *held = hold(file, way_back)?,
            Err(error) => {
                // What was there before stays, but not an empty file made
                // just now.
                if let Some(file) = held.take_if(|_| first)
                    && file.metadata()?.len() == 0
                {
                    self.discard(&file)?;
                }
                return Err(error.into());
            }
        }
        Ok(())
    }

    /// The way back a process that ended has left. It is this one's now.
    pub fn left_behind(&self) -> Result<Option<WayBack>, Unnoted> {
        let mut held = self.held.lock();
        if held.is_some() {
            return Ok(None);
        }
        let Some(file) = self.locked(false)? else { return Ok(None) };
        let way_back = self.read(&file);
        match &way_back {
            Some(way_back) => *held = hold(file, way_back)?,
            None => self.discard(&file)?,
        }
        Ok(way_back)
    }

    /// Waits until no other process is at a change of its own, and returns
    /// what was there before the last one (nothing if that was missed).
    /// `None` when that can't be waited for. Blocks for as long as it takes:
    /// the end of that process lets go of its lock too.
    pub fn wait(&self) -> Option<Vec<OutputConfig>> {
        let mut before = Vec::new();
        loop {
            let file = match File::open(&self.path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => return Some(before),
                Err(_) => return None,
            };
            if let Some(noted) = self.read(&file).filter(|noted| !noted.before.is_empty()) {
                before = noted.before;
            }
            file.lock_shared().ok()?;
            let same = same_file(&file, &self.path);
            file.unlock().ok()?;
            if same {
                return Some(before);
            }
        }
    }

    /// What is in `file`, if it is for this session.
    fn read(&self, mut file: &File) -> Option<WayBack> {
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        let noted: Noted<WayBack> = serde_json::from_str(&text).ok()?;
        (self.session.is_none() || noted.session == self.session).then_some(noted.way_back)
    }

    /// Writes a new file in place of the old one, which stays when that
    /// fails. Whoever holds the old one's lock may.
    fn replace(&self, noted: &Noted<&WayBack>) -> std::io::Result<File> {
        let new = self.path.with_extension("new");
        let _ = std::fs::remove_file(&new);
        let mut file = OpenOptions::new().write(true).create_new(true).mode(MODE).open(&new)?;
        file.try_lock()?;
        let placed = serde_json::to_vec(noted).map_err(Into::into).and_then(|text| file.write_all(&text)).and_then(|()| std::fs::rename(&new, &self.path));
        if placed.is_err() {
            let _ = std::fs::remove_file(&new);
        }
        placed.map(|()| file)
    }

    /// The file, locked. `None` when there is none; with `create` there is.
    fn locked(&self, create: bool) -> Result<Option<File>, Unnoted> {
        for _ in 0..LOCK_ATTEMPTS {
            let file = match OpenOptions::new().read(true).write(true).create(create).truncate(false).mode(MODE).open(&self.path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound && !create => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(Unnoted::Taken),
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
            // Someone may have thrown this very file away meanwhile.
            if same_file(&file, &self.path) {
                return Ok(Some(file));
            }
        }
        Err(Unnoted::Taken)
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

/// Whether `file` is the one at `path`.
fn same_file(file: &File, path: &Path) -> bool {
    let inode = |of: std::io::Result<std::fs::Metadata>| of.map(|of| of.ino()).ok();
    inode(file.metadata()) == inode(std::fs::metadata(path))
}

/// `file`, still locked, if `way_back` has a change to undo. Else its lock is
/// let go of: waiting for a monitor keeps nobody from a test of their own.
fn hold(file: File, way_back: &WayBack) -> std::io::Result<Option<File>> {
    if way_back.before.is_empty() {
        file.unlock()?;
        return Ok(None);
    }
    Ok(Some(file))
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
        assert_eq!(shell.left_behind().unwrap(), None);
        assert!(!path.exists(), "asking leaves no file");
        studio.note(Some(&way_back(false))).unwrap();
        assert_eq!(shell.left_behind(), Err(Unnoted::Taken), "still counting");
        assert_eq!((shell.note(Some(&way_back(true))), shell.note(None)), (Err(Unnoted::Taken), Err(Unnoted::Taken)), "and says so");
        assert!(path.exists(), "and nobody else's to write or throw away");
        studio.note(Some(&way_back(true))).unwrap();
        drop(studio);
        assert_eq!(shell.left_behind().unwrap(), Some(way_back(true)), "its last word");
        assert_eq!(shell.left_behind().unwrap(), None, "its own by now");
        assert_eq!(Store::new(path.clone(), None).left_behind(), Err(Unnoted::Taken));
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
        assert_eq!(Store::new(path, None).left_behind().unwrap(), Some(way_back(false)));
    }

    /// Notes made meanwhile are no end of it.
    #[test]
    fn the_end_of_a_change_elsewhere_is_waited_for_without_looking_again_and_again() {
        for left in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("undo.json");
            let (studio, shell) = (Store::new(path.clone(), None), Store::new(path.clone(), None));
            assert_eq!(shell.wait(), Some(Vec::new()), "nobody is at one");
            studio.note(Some(&way_back(false))).unwrap();
            let (tx, done) = std::sync::mpsc::channel();
            let waiting = std::thread::spawn(move || tx.send(shell.wait()));
            let still = || done.recv_timeout(std::time::Duration::from_millis(50)).is_err();
            assert!(still());
            studio.note(Some(&way_back(true))).unwrap();
            assert!(still(), "it goes on");
            if !left {
                studio.note(None).unwrap();
            }
            drop(studio);
            assert_eq!(done.recv().unwrap(), Some(way_back(false).before));
            waiting.join().unwrap().unwrap();
            assert_eq!(path.exists(), left, "and what is left isn't touched");
        }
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
        assert_eq!(Store::new(path.clone(), Session::of(&socket)).left_behind().unwrap(), Some(way_back(false)));
        // The next compositor makes a socket of its own.
        let next = dir.path().join("next");
        std::fs::write(&next, "").unwrap();
        std::fs::rename(&next, &socket).unwrap();
        assert_eq!(Store::new(path.clone(), Session::of(&socket)).left_behind().unwrap(), None);
        assert!(!path.exists());
        std::fs::write(&path, "{\"before\":[").unwrap();
        assert_eq!(Store::new(path.clone(), None).left_behind().unwrap(), None);
        assert!(!path.exists());
    }

    /// A full or read-only runtime folder.
    #[test]
    fn a_way_back_that_cannot_be_written_is_an_error_and_the_earlier_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        let nowhere = Store::new(dir.path().join("gone/undo.json"), None);
        assert!(matches!(nowhere.note(Some(&way_back(false))), Err(Unnoted::Failed(_))));
        // In the way of the new file, and not to be removed.
        let blocked = path.with_extension("new");
        std::fs::create_dir(&blocked).unwrap();
        let studio = Store::new(path.clone(), None);
        assert!(matches!(studio.note(Some(&way_back(false))), Err(Unnoted::Failed(_))));
        assert!(!path.exists(), "not even an empty one");
        std::fs::remove_dir(&blocked).unwrap();
        studio.note(Some(&way_back(false))).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        assert!(matches!(studio.note(Some(&way_back(true))), Err(Unnoted::Failed(_))));
        assert_eq!(Store::new(path.clone(), None).left_behind(), Err(Unnoted::Taken), "still its own");
        drop(studio);
        assert_eq!(Store::new(path, None).left_behind(), Ok(Some(way_back(false))));
    }

    #[test]
    fn waiting_for_a_monitor_keeps_nobody_from_a_test() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undo.json");
        let (studio, shell) = (Store::new(path.clone(), None), Store::new(path.clone(), None));
        let absent = Absent { config: way_back(false).before.remove(0), elsewhere: false };
        let waiting = WayBack { away: vec![absent.clone()], ..Default::default() };
        shell.note(Some(&way_back(false))).unwrap();
        shell.note(Some(&waiting)).unwrap();
        assert_eq!(studio.left_behind(), Ok(Some(waiting.clone())));
        let testing = WayBack { away: vec![absent], ..way_back(false) };
        studio.note(Some(&testing)).unwrap();
        assert_eq!(shell.note(None), Err(Unnoted::Taken), "it is Studio's now");
        drop(studio);
        shell.note(None).unwrap();
        assert_eq!(shell.left_behind(), Ok(Some(testing)), "and what it left isn't thrown away");
        shell.note(Some(&waiting)).unwrap();
        shell.note(None).unwrap();
        assert!(!path.exists());
    }
}
