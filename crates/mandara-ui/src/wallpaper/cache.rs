//! Complete cache files are published only after their encoder finishes.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

/// How long a staging file may go unwritten before it counts as left
/// behind (its encoder crashed or was killed): an encode writes its file
/// within seconds.
pub(super) const STAGING_STALE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// How long a staging file may go unwritten before it is removed whoever
/// seems to own it: a crashed encoder's process id can be taken by a later,
/// unrelated process, and no running encode leaves its file a day untouched.
pub(super) const STAGING_ABANDONED: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Whether `path` is a staging file [`write`] encodes into before it
/// publishes the finished file (`.<name>.<pid>.<n>.tmp`, next to it).
pub(super) fn is_staging(path: &Path) -> bool {
    path.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| n.starts_with('.') && n.ends_with(".tmp"))
}

/// The names of the staging files this process's encoders still own
/// (unique per process: the pid and a counter are in each name).
static LIVE: std::sync::Mutex<Vec<std::ffi::OsString>> = std::sync::Mutex::new(Vec::new());

/// Whether the staging file at `path` may still be owned by a running
/// encoder: one of this process's that hasn't finished, or any of another
/// process that is still running (its pid is in the name). Only a staging
/// file no running encoder can own is ever removed, however old it is.
pub(super) fn is_owned(path: &Path) -> bool {
    let Some(name) = path.file_name() else { return false };
    let pid = name.to_str().and_then(|n| n.strip_suffix(".tmp")?.rsplit('.').nth(1)?.parse::<i32>().ok());
    match pid {
        Some(pid) if pid == std::process::id() as i32 => LIVE.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|n| n == name),
        Some(pid) => rustix::process::Pid::from_raw(pid).is_some_and(|pid| !matches!(rustix::process::test_kill_process(pid), Err(rustix::io::Errno::SRCH))),
        None => false,
    }
}

/// Starts every error [`write`] returns: the picture was made but could not
/// be saved (a full disk, a read-only cache), which may pass.
const WRITE_FAILED: &str = "cache write failed";

pub(super) fn failed(err: impl std::fmt::Display) -> String {
    format!("{WRITE_FAILED}: {err}")
}

/// Whether `err` is one [`write`] returned (as opposed to a picture that
/// can't be read or made).
pub(super) fn is_write_failure(err: &str) -> bool {
    err.starts_with(WRITE_FAILED)
}

/// A staging file an encoder owns ([`LIVE`] while it exists); removed when
/// dropped unless it was published.
pub(super) struct Pending(PathBuf);

impl Pending {
    /// Owns the staging file at `path`, just created.
    pub(super) fn own(path: PathBuf) -> Pending {
        if let Some(name) = path.file_name() {
            LIVE.lock().unwrap_or_else(|e| e.into_inner()).push(name.to_os_string());
        }
        Pending(path)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        if let Some(name) = self.0.file_name() {
            LIVE.lock().unwrap_or_else(|e| e.into_inner()).retain(|n| n != name);
        }
    }
}

/// Each encoder owns its temporary file, including when two outputs request
/// the same wallpaper at once. Readers see either complete version.
pub(super) fn write(out: &Path, encode: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>) -> Result<(), String> {
    let dir = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(failed)?;
    let name = out.file_name().ok_or_else(|| failed("cache path has no file name"))?.to_string_lossy();
    let (pending, file) = loop {
        let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{name}.{}.{id}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (Pending::own(path), file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(failed(err)),
        }
    };
    let mut writer = BufWriter::new(file);
    // The encoders write as they go: a full disk fails them too.
    encode(&mut writer).map_err(failed)?;
    writer.flush().map_err(failed)?;
    std::fs::rename(&pending.0, out).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_encoders_publish_complete_files() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("wallpaper.jpg");
        std::fs::write(&out, b"previous").unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let out = &out;
            let barrier = &barrier;
            let jobs: Vec<_> = b"ab".iter().copied().map(|byte| scope.spawn(move || {
                write(out, |writer| {
                    writer.write_all(&[byte; 32]).map_err(|e| e.to_string())?;
                    assert_eq!(std::fs::read(out).unwrap(), b"previous");
                    barrier.wait();
                    Ok(())
                }).unwrap();
            })).collect();
            for job in jobs { job.join().unwrap(); }
        });
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes == [b'a'; 32] || bytes == [b'b'; 32]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_encoder_preserves_previous_file_and_removes_its_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("wallpaper.png");
        std::fs::write(&out, b"previous").unwrap();
        assert!(write(&out, |writer| {
            writer.write_all(b"partial").map_err(|e| e.to_string())?;
            Err("encoder failed".into())
        }).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn outputs_can_encode_the_same_jpeg_concurrently() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("wallpapers/same-size.jpg");
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(512, 512, |x, y| image::Rgb([x as u8, y as u8, (x ^ y) as u8])));
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8).map(|_| scope.spawn(|| {
                barrier.wait();
                super::super::save_jpeg(&image, &out, super::super::DISPLAY_QUALITY).unwrap();
            })).collect();
            for job in jobs { job.join().unwrap(); }
        });
        let decoded = image::open(&out).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (512, 512));
        assert_eq!(std::fs::read_dir(out.parent().unwrap()).unwrap().count(), 1);
    }
}
