//! Where the games keep their state and how it gets there: one small file
//! per game under `~/.local/state/mandara/games/`, read once off the UI
//! thread, written whole and atomically on the blocking pool, coalesced
//! (one write per pause in play, never per frame or per key) and with one
//! write in flight at a time. Writes to one file happen one after another
//! in the order their snapshots were taken, so a write still running when
//! a flush starts can never put an older game back. An unreadable or
//! corrupted file is moved aside as `<name>.corrupt` and never read again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{Context, Task};

/// Changes are written this long after the last one (a burst of moves is
/// one write).
pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(900);
/// Suffix of a file that was set aside unread.
const CORRUPT_SUFFIX: &str = "corrupt";

/// `~/.local/state/mandara/games/<name>`.
pub fn path(name: &str) -> PathBuf {
    // A test never touches the games of whoever runs it.
    let state = if cfg!(test) { std::env::temp_dir().join(format!("mandara-test-{}", std::process::id())) } else { mandara_config::paths::state_dir() };
    state.join("games").join(name)
}

/// What reading a save file found.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Missing,
    Bytes(Vec<u8>),
    Unreadable(String),
}

/// The newest save of each file that was taken and isn't written yet (a game
/// or two). A game let go of and opened again at once reads it here: on disk
/// is the one before, and whoever went by that would delete the picture the
/// newer one names.
static ON_THE_WAY: Mutex<Vec<(PathBuf, u64, Arc<[u8]>)>> = Mutex::new(Vec::new());

/// Reads `path` (blocking: call from the pool).
pub fn read(path: &Path) -> Read {
    if let Some((.., bytes)) = ON_THE_WAY.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(p, ..)| p == path) {
        return Read::Bytes(bytes.to_vec());
    }
    match std::fs::read(path) {
        Ok(bytes) => Read::Bytes(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Read::Missing,
        Err(e) => Read::Unreadable(e.to_string()),
    }
}

fn aside(path: &Path) -> PathBuf {
    let mut aside = path.as_os_str().to_owned();
    aside.push(".");
    aside.push(CORRUPT_SUFFIX);
    aside.into()
}

/// What the file moved aside from `path` holds, if there is one (blocking).
pub fn set_aside(path: &Path) -> Vec<u8> {
    std::fs::read(aside(path)).unwrap_or_default()
}

/// Moves an untrusted file aside, replacing an older one (blocking).
pub fn quarantine(path: &Path) {
    if let Err(e) = std::fs::rename(path, aside(path)) {
        tracing::warn!("games: setting {} aside: {e}", path.display());
    }
}

/// Writes `bytes` to `path` atomically (blocking).
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    mandara_config::store::write_atomic(path, bytes).map_err(|e| format!("{}: {e:#}", path.display()))
}

/// Reads the file `name` off the UI thread and hands `done` what `parse`
/// made of it (`None`: no file, or one that was set aside).
pub fn load<T: 'static, P: Send + 'static>(name: &'static str, parse: fn(&[u8]) -> Option<P>, cx: &mut Context<T>, done: impl FnOnce(&mut T, Option<P>, &mut Context<T>) + 'static) {
    cx.spawn(async move |weak, cx| {
        let file = path(name);
        let parsed = mandara_services::runtime::unblock(move || match read(&file) {
            Read::Missing => None,
            Read::Bytes(bytes) => {
                let parsed = parse(&bytes);
                if parsed.is_none() {
                    tracing::warn!("games: {} isn't a save Mandara can read; starting fresh", file.display());
                    quarantine(&file);
                }
                parsed
            }
            Read::Unreadable(e) => {
                tracing::warn!("games: {}: {e}", file.display());
                None
            }
        })
        .await;
        let _ = weak.update(cx, |t, cx| done(t, parsed, cx));
    })
    .detach();
}

/// Cells as text: two hex digits a byte.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// [`hex`] read back (`None`: not pairs of hex digits).
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// A snapshot's place in line, taken on the UI thread together with the
/// snapshot: a later snapshot always has a larger one.
fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Writes snapshot `ticket` of `path` (blocking), unless a later snapshot
/// of the same file is already on disk. Writes are serialised, so the
/// check and the write can't interleave with another write.
fn write_in_order(path: &Path, ticket: u64, bytes: &[u8]) -> Result<(), String> {
    /// The newest snapshot written to each file (a game or two).
    static WRITTEN: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());
    let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let i = match written.iter().position(|(p, _)| p == path) {
        Some(i) => i,
        None => {
            written.push((path.to_path_buf(), 0));
            written.len() - 1
        }
    };
    if written[i].1 >= ticket {
        return Ok(());
    }
    write(path, bytes)?;
    written[i].1 = ticket;
    Ok(())
}

/// A model that saves itself.
pub trait Persist: Sized + 'static {
    fn saver(&mut self) -> &mut Saver;
    /// The bytes to write now (tiny: serialised on the UI thread).
    fn snapshot(&self) -> Vec<u8>;
    fn file(&self) -> PathBuf;
    /// Files the save on disk may still name and the game no longer does:
    /// they are deleted once a save without them is written.
    fn leftovers(&mut self) -> Option<&mut Vec<PathBuf>> {
        None
    }
}

/// A save on its way to the disk.
struct Snapshot {
    file: PathBuf,
    ticket: u64,
    bytes: Arc<[u8]>,
    leftovers: Vec<PathBuf>,
}

impl Snapshot {
    fn take<T: Persist>(this: &mut T) -> Self {
        let leftovers = this.leftovers().map(std::mem::take).unwrap_or_default();
        let snap = Self { file: this.file(), ticket: ticket(), bytes: this.snapshot().into(), leftovers };
        let mut coming = ON_THE_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        coming.retain(|(file, ..)| *file != snap.file);
        coming.push((snap.file.clone(), snap.ticket, snap.bytes.clone()));
        snap
    }

    /// Writes it (blocking), then deletes what it no longer needs. The
    /// leftovers come back with the error, for the next write.
    fn write(self) -> Result<(), (String, Vec<PathBuf>)> {
        let result = write_in_order(&self.file, self.ticket, &self.bytes);
        ON_THE_WAY.lock().unwrap_or_else(PoisonError::into_inner).retain(|(file, ticket, _)| *file != self.file || *ticket > self.ticket);
        if let Err(e) = result {
            return Err((e, self.leftovers));
        }
        for file in &self.leftovers {
            if let Err(e) = std::fs::remove_file(file) {
                tracing::debug!("games: {}: {e}", file.display());
            }
        }
        Ok(())
    }
}

/// Notes how a write ended.
fn written<T: Persist>(this: &mut T, result: Result<(), (String, Vec<PathBuf>)>) {
    let Err((e, left)) = result else {
        this.saver().error = None;
        return;
    };
    tracing::warn!("games: saving: {e}");
    if let Some(leftovers) = this.leftovers() {
        leftovers.extend(left);
    }
    this.saver().error = Some(e);
}

/// Coalesced saving for one model.
#[derive(Default)]
pub struct Saver {
    dirty: bool,
    task: Option<Task<()>>,
    /// The last write failed (shown nowhere but the log; the next change retries).
    pub error: Option<String>,
}

impl Saver {
    pub fn dirty(&self) -> bool {
        self.dirty
    }
}

/// Marks `this` changed and makes sure one write follows.
pub fn changed<T: Persist>(this: &mut T, cx: &mut Context<T>) {
    let saver = this.saver();
    saver.dirty = true;
    if saver.task.is_some() {
        return;
    }
    let task = cx.spawn(async move |weak, cx| {
        loop {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            let Ok(Some(snap)) = weak.update(cx, |t, _| {
                std::mem::take(&mut t.saver().dirty).then(|| Snapshot::take(t))
            }) else {
                break;
            };
            let result = mandara_services::runtime::unblock(move || snap.write()).await;
            let again = weak
                .update(cx, |t, _| {
                    written(t, result);
                    let s = t.saver();
                    if s.dirty {
                        true
                    } else {
                        s.task = None;
                        false
                    }
                })
                .unwrap_or(false);
            if !again {
                break;
            }
        }
    });
    this.saver().task = Some(task);
}

/// Writes the latest state now on the blocking pool, if anything changed
/// (the plugin was switched off and the model is going away).
pub fn flush_in_background<T: Persist>(this: &mut T, cx: &mut Context<T>) {
    if !this.saver().dirty {
        return;
    }
    let snap = Snapshot::take(this);
    let saver = this.saver();
    saver.dirty = false;
    saver.task = None;
    cx.spawn(async move |_, _| {
        if let Err((e, _)) = mandara_services::runtime::unblock(move || snap.write()).await {
            tracing::warn!("games: saving: {e}");
        }
    })
    .detach();
}

/// Writes now, if anything changed or a write is still under way (the shell
/// is restarting): blocking, a few hundred bytes, like the config's own flush
/// beside it. A write in flight may not finish before the process exits, so a
/// fresh snapshot is written too; its newer ticket keeps the order.
pub fn flush<T: Persist>(this: &mut T) {
    if !this.saver().dirty && this.saver().task.is_none() {
        return;
    }
    let result = Snapshot::take(this).write();
    let saver = this.saver();
    saver.task = None;
    saver.dirty = result.is_err();
    written(this, result);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Model { saver: Saver, file: PathBuf, state: Vec<u8>, leftovers: Vec<PathBuf> }

    impl Persist for Model {
        fn saver(&mut self) -> &mut Saver { &mut self.saver }
        fn snapshot(&self) -> Vec<u8> { self.state.clone() }
        fn file(&self) -> PathBuf { self.file.clone() }
        fn leftovers(&mut self) -> Option<&mut Vec<PathBuf>> { Some(&mut self.leftovers) }
    }

    /// A restart while the debounced write is still running (its snapshot
    /// taken, so nothing reads as dirty) still writes the latest state.
    #[test]
    fn a_flush_during_a_write_in_flight_still_writes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("games").join("2048.json");
        let mut model = Model { saver: Saver::default(), file: file.clone(), state: b"latest".to_vec(), leftovers: Vec::new() };
        flush(&mut model);
        assert_eq!(read(&file), Read::Missing, "nothing changed, nothing in flight: no write");
        model.saver.task = Some(Task::ready(()));
        flush(&mut model);
        assert_eq!(read(&file), Read::Bytes(b"latest".to_vec()));
        assert!(model.saver.task.is_none() && !model.saver.dirty());
    }

    /// A game let go of and opened again at once: its last save is still on
    /// its way.
    #[test]
    fn a_save_on_its_way_is_what_a_new_model_reads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("game.json");
        write(&file, b"older").unwrap();
        let mut model = Model { saver: Saver::default(), file: file.clone(), state: b"newer".to_vec(), leftovers: Vec::new() };
        let first = Snapshot::take(&mut model);
        assert_eq!(read(&file), Read::Bytes(b"newer".to_vec()));
        model.state = b"newest".to_vec();
        let second = Snapshot::take(&mut model);
        first.write().unwrap();
        assert_eq!(read(&file), Read::Bytes(b"newest".to_vec()));
        second.write().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"newest");
        write(&file, b"put back by hand").unwrap();
        assert_eq!(read(&file), Read::Bytes(b"put back by hand".to_vec()), "nothing is held once it is written");
        // Nor what couldn't be written.
        let blocked = Model { file: file.join("game.json"), ..model };
        let mut blocked = blocked;
        assert!(Snapshot::take(&mut blocked).write().is_err());
        assert!(!matches!(read(&blocked.file), Read::Bytes(_)));
    }

    /// The save on disk names a picture: it goes once a save without it is
    /// there, never before, and never because a write failed.
    #[test]
    fn a_replaced_file_goes_once_the_new_save_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.jpg");
        std::fs::write(&old, "picture").unwrap();
        // A file where the folder should be: the write fails.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        let mut model = Model { saver: Saver { dirty: true, ..Saver::default() }, file: blocked.join("game.json"), state: b"new".to_vec(), leftovers: vec![old.clone()] };
        flush(&mut model);
        assert!(old.exists() && model.saver.dirty() && model.saver.error.is_some());
        assert_eq!(model.leftovers, std::slice::from_ref(&old), "the next write tries again");
        model.file = dir.path().join("game.json");
        flush(&mut model);
        assert!(!old.exists() && model.leftovers.is_empty() && model.saver.error.is_none());
        assert_eq!(read(&model.file), Read::Bytes(b"new".to_vec()));
    }

    #[test]
    fn cells_read_back_from_hex_and_junk_does_not() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(unhex(&hex(&bytes)), Some(bytes));
        assert_eq!(unhex(""), Some(Vec::new()));
        for bad in ["0", "zz", "+1", "é"] {
            assert_eq!(unhex(bad), None, "{bad}");
        }
    }

    #[test]
    fn files_round_trip_and_corrupt_ones_are_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("games").join("sudoku.json");
        assert_eq!(read(&file), Read::Missing);
        write(&file, b"{}").unwrap();
        assert_eq!(read(&file), Read::Bytes(b"{}".to_vec()));
        quarantine(&file);
        assert_eq!(read(&file), Read::Missing);
        assert_eq!(std::fs::read(dir.path().join("games").join("sudoku.json.corrupt")).unwrap(), b"{}");
    }

    /// A debounced write that is still running when a flush writes a newer
    /// snapshot finishes last without putting the older game back.
    #[test]
    fn an_older_snapshot_never_overwrites_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("games").join("2048.json");
        let (older, newer) = (ticket(), ticket());
        write_in_order(&file, newer, b"newer").unwrap();
        write_in_order(&file, older, b"older").unwrap();
        assert_eq!(read(&file), Read::Bytes(b"newer".to_vec()));
        // Another file keeps its own order.
        let other = dir.path().join("games").join("sudoku.json");
        write_in_order(&other, older, b"older").unwrap();
        assert_eq!(read(&other), Read::Bytes(b"older".to_vec()));
        let latest = ticket();
        write_in_order(&file, latest, b"latest").unwrap();
        assert_eq!(read(&file), Read::Bytes(b"latest".to_vec()));
    }
}
