//! Loads the system's fonts into a `fontdb` database. FreeBSD keeps
//! fontconfig's files under `/usr/local/etc/fonts`, where fontdb doesn't
//! look, so there the font folders FreeBSD's packages install into are
//! read directly (the same folders fontdb falls back to, without its
//! warning).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Font folders on FreeBSD: packages, then the user's own.
#[cfg(target_os = "freebsd")]
const FREEBSD_DIRS: [&str; 1] = ["/usr/local/share/fonts"];

pub fn load(db: &mut fontdb::Database) {
    #[cfg(target_os = "freebsd")]
    {
        for dir in FREEBSD_DIRS {
            db.load_fonts_dir(dir);
        }
        if let Some(home) = dirs::home_dir() {
            db.load_fonts_dir(home.join(".fonts"));
            db.load_fonts_dir(home.join(".local/share/fonts"));
        }
    }
    #[cfg(not(target_os = "freebsd"))]
    db.load_system_fonts();
}

/// Threads of [`warm`]. They mostly wait for the disk.
const READERS: usize = 16;
/// The shared folders [`warm`] reads, besides the user's own.
const SHARED_DIRS: [&str; 2] = ["/usr/share/fonts", "/usr/local/share/fonts"];

/// Starts reading the tables of every font file on [`READERS`] threads,
/// and returns at once. The text system then reads them one by one, which
/// right after boot, with nothing in the page cache, kept the shell from
/// painting for about two seconds.
///
/// Nothing waits for the readers. With the fonts already cached (every
/// start but the first after boot), waiting only made the start slower,
/// since the fonts were parsed twice. Running beside the rest of the
/// startup, they still bring the files in ahead of the text system, which
/// then finds most of them cached. A font folder that is slow to list,
/// such as a linked `~/.fonts`, can't hold the start up either.
pub fn warm() {
    let home = dirs::home_dir().unwrap_or_default();
    let dirs = SHARED_DIRS.map(PathBuf::from).into_iter().chain([home.join(".fonts"), home.join(".local/share/fonts")]).collect();
    let started = start(dirs, || {
        let mut db = fontdb::Database::new();
        move |file: &Path| {
            let _ = db.load_font_file(file);
        }
    });
    if let Err(error) = started {
        tracing::debug!("font warm-up not started: {error}");
    }
}

/// Lists the font files under `dirs` on a thread of its own, then hands
/// them to [`READERS`] threads, each running a reader made by `reader`.
/// Returns once that thread is running; the handle is only for tests.
fn start<M, R>(dirs: Vec<PathBuf>, reader: M) -> std::io::Result<std::thread::JoinHandle<()>>
where
    M: Fn() -> R + Send + Sync + 'static,
    R: FnMut(&Path),
{
    std::thread::Builder::new().name("mandara-fonts".into()).spawn(move || {
        let files = files_in(dirs);
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..READERS {
                let spawned = std::thread::Builder::new().name("mandara-fonts".into()).spawn_scoped(scope, || {
                    let mut read = reader();
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        read(file);
                    }
                });
                // Only a head start: the text system reads whatever is left.
                if spawned.is_err() {
                    break;
                }
            }
        });
    })
}

/// Every file under `dirs`; links aren't followed, so a loop can't trap it.
fn files_in(mut dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => dirs.push(entry.path()),
                Ok(kind) if kind.is_file() && is_font(&entry.path()) => files.push(entry.path()),
                _ => {}
            }
        }
    }
    files
}

/// The extensions fontdb loads from a folder; other files there (such as
/// X11's `encodings/*.enc.gz`) would only log parse failures.
fn is_font(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["ttf", "ttc", "otf", "otc"].iter().any(|f| e.eq_ignore_ascii_case(f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_nested_files_and_survives_loops_and_missing_folders() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("x.ttf"), []).unwrap();
        std::fs::write(nested.join("y.enc.gz"), []).unwrap();
        std::os::unix::fs::symlink(root.path(), nested.join("loop")).unwrap();
        assert_eq!(files_in(vec![root.path().into(), root.path().join("missing")]), [nested.join("x.ttf")]);
    }

    /// The caller (the shell's start) never waits for the readers.
    #[test]
    fn returns_while_the_readers_still_work() {
        use std::sync::mpsc::channel;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("x.ttf"), []).unwrap();
        let (seen_tx, seen) = channel();
        let (release, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let (returned_tx, returned) = channel();
        let dirs = vec![root.path().to_path_buf()];
        let caller = std::thread::spawn(move || {
            let readers = start(dirs, move || {
                let seen = seen_tx.clone();
                let release = Arc::clone(&release_rx);
                move |file: &Path| {
                    seen.send(file.to_path_buf()).unwrap();
                    // Holds the reader until the test lets it go.
                    let _ = release.lock().unwrap().recv();
                }
            });
            returned_tx.send(()).unwrap();
            readers
        });
        assert_eq!(seen.recv_timeout(Duration::from_secs(30)).unwrap(), root.path().join("x.ttf"));
        let returned_first = returned.recv_timeout(Duration::from_secs(5)).is_ok();
        release.send(()).unwrap();
        let readers = caller.join().unwrap().unwrap();
        readers.join().unwrap();
        assert!(returned_first, "start() waited for a reader that was still reading");
    }
}
