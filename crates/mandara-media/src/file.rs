//! Reading files whose path comes from another program (a notification's
//! `image-path`, a tray item, a desktop entry, a player's cover art). The
//! path can name anything, so only a regular file is read: a device never
//! ends and a pipe waits for whoever writes to it.

use std::fs::File;
use std::io::{Error, ErrorKind, Read as _, Result};
use std::path::Path;

/// Opens the regular file at `path`; a device, pipe or folder is an error.
/// What was opened is what is checked, so it can't be swapped in between.
pub fn open_regular(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    // NONBLOCK: opening a pipe nobody writes to would wait.
    let file = File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

/// The contents of the regular file at `path`; more than `max` bytes is an
/// error.
pub fn read_regular(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = open_regular(path)?;
    let mut bytes = Vec::with_capacity(usize::try_from(file.metadata()?.len().min(max)).unwrap_or_default());
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Error::new(ErrorKind::FileTooLarge, "the file is too large"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_regular_files_up_to_the_limit_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, "12345").unwrap();
        assert_eq!(read_regular(&file, 5).unwrap(), b"12345");
        assert_eq!(read_regular(&file, 4).unwrap_err().kind(), ErrorKind::FileTooLarge);
        assert!(read_regular(Path::new("/dev/zero"), 4).is_err());
        assert!(read_regular(dir.path(), 4).is_err());
        // Nobody writes to it: waiting for that would hang this test.
        let pipe = dir.path().join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a plain mkfifo(3) on a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(read_regular(&pipe, 4).is_err());
        // Nor does any way of reading a picture.
        use crate::picture;
        assert!(picture::open_image(&pipe).is_err());
        assert!(picture::open_shared(&pipe).is_err());
        assert!(picture::dimensions(&pipe).is_err());
        assert!(picture::thumbnail(&pipe, 8).is_err());
        assert!(picture::small(&pipe, 8).is_err());
        assert!(picture::Rows::open(&pipe, false).is_err());
        assert!(picture::Rows::streamed(&pipe, false).is_err());
        assert!(picture::reduced(&pipe, |_| true).is_err());
    }
}
