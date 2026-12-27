//! Whether two binaries are the same build, or have the same login screen,
//! without looking at them again.
//!
//! "Is Mandara Login's copy current?" runs `mandara` and the login screen's
//! copy ([`crate::revision`]), or compares them (about 200 MB each) byte
//! for byte. The shell asks at every
//! start and Studio on every visit to its Login page, so the answer is
//! remembered, keyed on this version and a cheap identity of both files
//! (path, size, modification and change times, device and inode). The
//! bytes are read again only when one of those changes: an update, a
//! refresh of the login screen's copy, anything rewriting either file.
//!
//! The memo lives in memory and in Mandara's state folder (so a shell
//! restart doesn't read both files again). Only the comparison is
//! remembered: the greetd command and the console drop-in are read fresh
//! every time.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// A file's identity: what changes when it is replaced or rewritten.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    path: PathBuf,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    dev: u64,
    ino: u64,
}

impl Identity {
    /// `path`'s identity (links followed), `None` when it can't be read.
    pub fn of(path: &Path) -> Option<Identity> {
        use std::os::unix::fs::MetadataExt as _;
        let m = std::fs::metadata(path).ok()?;
        Some(Identity { path: path.to_path_buf(), len: m.len(), mtime: (m.mtime(), m.mtime_nsec()), ctime: (m.ctime(), m.ctime_nsec()), dev: m.dev(), ino: m.ino() })
    }
}

/// One remembered comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Memo {
    version: String,
    a: Identity,
    b: Identity,
    same: bool,
}

/// The last comparison this process made, of the bytes and of the login
/// screens.
static LAST: Mutex<Option<Memo>> = Mutex::new(None);
static LAST_LOGIN: Mutex<Option<Memo>> = Mutex::new(None);

/// A memo file in Mandara's state folder.
fn memo_file(name: &str) -> PathBuf {
    mandara_config::paths::state_dir().join("greeter-refresh").join(name)
}

/// Whether the login screen's copy `b` does for `a`
/// ([`crate::revision::same_login`]), asked once per version and pair of
/// files. Call off the UI thread.
pub fn same_login(a: &Path, b: &Path) -> bool {
    same_with(&LAST_LOGIN, Some(&memo_file("same-login.json")), mandara_services::self_update::running_version(), a, b, crate::revision::same_login)
}

/// Whether `a` and `b` have the same bytes, reading them only when this
/// version hasn't compared these exact files yet. Call off the UI thread.
pub fn same_contents(a: &Path, b: &Path) -> bool {
    same_with(&LAST, Some(&memo_file("same-copy.json")), mandara_services::self_update::running_version(), a, b, mandara_config::admin::same_contents)
}

/// [`same_contents`] with the memo and the byte comparison injected.
fn same_with(last: &Mutex<Option<Memo>>, file: Option<&Path>, version: &str, a: &Path, b: &Path, compare: impl FnOnce(&Path, &Path) -> bool) -> bool {
    let (Some(ia), Some(ib)) = (Identity::of(a), Identity::of(b)) else { return false };
    let matches = |m: &Memo| m.version == version && m.a == ia && m.b == ib;
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(memo) = last.as_ref().filter(|m| matches(m)) {
        return memo.same;
    }
    if let Some(memo) = file.and_then(|f| std::fs::read(f).ok()).and_then(|bytes| serde_json::from_slice::<Memo>(&bytes).ok()).filter(|m| matches(m)) {
        let same = memo.same;
        *last = Some(memo);
        return same;
    }
    let same = compare(a, b);
    // Only remembered when neither file changed while it was read.
    if Identity::of(a).as_ref() == Some(&ia) && Identity::of(b).as_ref() == Some(&ib) {
        let memo = Memo { version: version.to_string(), a: ia, b: ib, same };
        if let Some(file) = file {
            write_memo(file, &memo);
        }
        *last = Some(memo);
    }
    same
}

/// Writes the memo atomically (a torn file just means comparing again).
fn write_memo(file: &Path, memo: &Memo) {
    let Some(dir) = file.parent() else { return };
    let Ok(text) = serde_json::to_vec(memo) else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = dir.join(format!(".same-copy.{}", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, file).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn counting<'a>(reads: &'a Cell<u32>) -> impl Fn(&Path, &Path) -> bool + 'a {
        move |a, b| {
            reads.set(reads.get() + 1);
            mandara_config::admin::same_contents(a, b)
        }
    }

    #[test]
    fn the_bytes_are_read_once_until_a_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, memo) = (dir.path().join("mandara"), dir.path().join("mandara-greeter"), dir.path().join("state/same-copy.json"));
        std::fs::write(&a, "build 1").unwrap();
        std::fs::write(&b, "build 1").unwrap();
        let reads = Cell::new(0);
        // In memory alone (no state folder): Studio's next visit.
        let alone = Mutex::new(None);
        assert!(same_with(&alone, None, "0.54.0", &a, &b, counting(&reads)));
        assert!(same_with(&alone, None, "0.54.0", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 1, "remembered in memory");
        reads.set(0);
        let last = Mutex::new(None);
        assert!(same_with(&last, Some(&memo), "0.54.0", &a, &b, counting(&reads)));
        assert!(same_with(&last, Some(&memo), "0.54.0", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 1);
        // A new process (a shell restart) remembers it from the state folder.
        assert!(same_with(&Mutex::new(None), Some(&memo), "0.54.0", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 1, "remembered on disk");
        // Another version compares again.
        assert!(same_with(&last, Some(&memo), "0.54.1", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 2);
        // An update replaces the binary (another size, a new file): read
        // again, and the answer changes. Its time is set explicitly, so a
        // kernel with coarse timestamps or a reused inode can't hide it.
        std::fs::remove_file(&a).unwrap();
        std::fs::write(&a, "build 2, rebuilt").unwrap();
        touch(&a, 10);
        assert!(!same_with(&last, Some(&memo), "0.54.1", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 3);
        assert!(!same_with(&Mutex::new(None), Some(&memo), "0.54.1", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 3);
        // The login screen's copy is rewritten in place with the same size:
        // its later modification time alone makes it read again.
        std::fs::write(&b, "build 2, rebuilt").unwrap();
        std::fs::write(&b, "build 2, REBUILT").unwrap();
        touch(&b, 10);
        assert!(!same_with(&last, Some(&memo), "0.54.1", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 4);
        std::fs::write(&b, "build 2, rebuilt").unwrap();
        touch(&b, 20);
        assert!(same_with(&last, Some(&memo), "0.54.1", &a, &b, counting(&reads)));
        assert_eq!(reads.get(), 5);
    }

    /// Sets `path`'s modification time `seconds` from now.
    fn touch(path: &Path, seconds: u64) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(seconds)).unwrap();
    }

    #[test]
    fn a_missing_file_is_never_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("mandara");
        std::fs::write(&a, "x").unwrap();
        let reads = Cell::new(0);
        assert!(!same_with(&Mutex::new(None), None, "0.54.0", &a, &dir.path().join("missing"), counting(&reads)));
        assert_eq!(reads.get(), 0);
    }

    /// Times the real comparison and the remembered one on two binaries
    /// (`MANDARA_SAME_COPY_A` / `_B`, read only):
    /// `cargo test -p mandara-greeter -- --ignored --nocapture same_copy::tests::measure`.
    #[test]
    #[ignore = "measures real binaries named by environment variables"]
    fn measure() {
        let (Some(a), Some(b)) = (std::env::var_os("MANDARA_SAME_COPY_A"), std::env::var_os("MANDARA_SAME_COPY_B")) else { return };
        let (a, b) = (PathBuf::from(a), PathBuf::from(b));
        let dir = tempfile::tempdir().unwrap();
        let memo = dir.path().join("same-copy.json");
        let last = Mutex::new(None);
        let started = std::time::Instant::now();
        let same = same_with(&last, Some(&memo), "measure", &a, &b, mandara_config::admin::same_contents);
        let first = started.elapsed();
        let started = std::time::Instant::now();
        assert_eq!(same_with(&last, Some(&memo), "measure", &a, &b, |_, _| unreachable!()), same);
        let memory = started.elapsed();
        let started = std::time::Instant::now();
        assert_eq!(same_with(&Mutex::new(None), Some(&memo), "measure", &a, &b, |_, _| unreachable!()), same);
        let disk = started.elapsed();
        println!("same={same} size={} first={first:?} remembered-in-memory={memory:?} remembered-on-disk={disk:?}", std::fs::metadata(&a).unwrap().len());
    }
}
