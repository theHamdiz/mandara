//! Loads the system's fonts into a `fontdb` database. FreeBSD keeps
//! fontconfig's files under `/usr/local/etc/fonts`, where fontdb doesn't
//! look, so there the font folders FreeBSD's packages install into are
//! read directly (the same folders fontdb falls back to, without its
//! warning).

use std::path::PathBuf;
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

/// Reads the tables of every font file on [`READERS`] threads. The text
/// system then reads them one by one, which right after boot, with nothing
/// in the page cache, kept the shell from painting for about two seconds.
pub fn warm() {
    let home = dirs::home_dir().unwrap_or_default();
    let files = files_in(SHARED_DIRS.map(Into::into).into_iter().chain([home.join(".fonts"), home.join(".local/share/fonts")]).collect());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..READERS {
            let reader = std::thread::Builder::new().name("mandara-fonts".into()).spawn_scoped(scope, || {
                let mut db = fontdb::Database::new();
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let _ = db.load_font_file(file);
                }
            });
            // Only a head start: the text system reads whatever is left.
            if reader.is_err() {
                break;
            }
        }
    });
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
fn is_font(path: &std::path::Path) -> bool {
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
}
