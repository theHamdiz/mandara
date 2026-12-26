//! Copied data on its way to the clipboard or into the history: a private
//! file with no name, so a large picture is never in memory and nobody can
//! change or remove it while it is offered. It goes with its last handle.

use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::os::fd::AsFd as _;
use std::os::unix::fs::{FileExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

/// Finished data. Reads never move a shared position, so the clipboard, the
/// history and a saved file can be written from one blob at the same time.
#[derive(Debug)]
pub struct Blob {
    file: File,
    len: u64,
}

/// A blob being written.
pub struct Writer {
    file: BufWriter<Sheet>,
    len: u64,
    limit: u64,
}

/// The file a blob is written to. When it takes no more (a full disk or
/// quota shows only while writing), the data moves to memory and goes on
/// there.
struct Sheet {
    file: File,
    len: u64,
    in_memory: bool,
}

impl Sheet {
    fn new(file: File) -> Self {
        Self { file, len: 0, in_memory: false }
    }

    fn move_to_memory(&mut self) -> io::Result<()> {
        let mut file = memory_file()?;
        let written = Blob { file: self.file.try_clone()?, len: self.len };
        io::copy(&mut written.reader().take(self.len), &mut file)?;
        self.file = file;
        self.in_memory = true;
        Ok(())
    }
}

impl Write for Sheet {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = match self.file.write(bytes) {
            Err(e) if !self.in_memory && e.kind() != io::ErrorKind::Interrupted => {
                self.move_to_memory()?;
                self.file.write(bytes)?
            }
            done => done?,
        };
        self.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Writer {
    /// Data of any size.
    pub fn new() -> io::Result<Self> {
        Self::limited(u64::MAX)
    }

    /// Data of at most `limit` bytes: more is an error.
    pub fn limited(limit: u64) -> io::Result<Self> {
        Ok(Self { file: BufWriter::with_capacity(READ_CHUNK, Sheet::new(nameless(&store_dir().join("images"))?)), len: 0, limit })
    }

    pub fn finish(self) -> io::Result<Blob> {
        Ok(Blob { len: self.len, file: self.file.into_inner().map_err(|e| e.into_error())?.file })
    }
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.len + bytes.len() as u64 > self.limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.file.write_all(bytes)?;
        self.len += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// A private file that no name leads to: in `dir`'s file system, or in
/// memory when none can be made there (a read-only home).
fn nameless(dir: &Path) -> io::Result<File> {
    #[cfg(target_os = "linux")]
    let at_once = || create(rustix::fs::OFlags::TMPFILE, dir);
    #[cfg(not(target_os = "linux"))]
    let at_once = || unnamed(dir);
    crate::private_fs::create_dir(dir)
        .and_then(|()| at_once().or_else(|_| unnamed(dir)))
        .or_else(|_| memory_file())
}

fn memory_file() -> io::Result<File> {
    use rustix::fs::{MemfdFlags, memfd_create};
    Ok(memfd_create("mandara-clipboard", MemfdFlags::CLOEXEC)?.into())
}

/// Without nameless files (FreeBSD, some file systems): one in `dir` whose
/// name goes at once.
fn unnamed(dir: &Path) -> io::Result<File> {
    use rustix::fs::OFlags;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!(".blob.{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let file = create(OFlags::CREATE | OFlags::EXCL, &path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

fn create(flags: rustix::fs::OFlags, path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new().read(true).write(true).mode(0o600).custom_flags(flags.bits() as i32).open(path)
}

impl Blob {
    pub fn of(bytes: &[u8]) -> io::Result<Self> {
        let mut w = Writer::new()?;
        w.write_all(bytes)?;
        w.finish()
    }

    /// A file only Mandara writes (its own history), offered as it is.
    pub fn stored(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        Ok(Self { len: file.metadata()?.len(), file })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// From the start, without moving anybody else's place.
    pub fn reader(&self) -> impl Read + '_ {
        Reader { blob: self, at: 0 }
    }

    /// The hash the history names its files by: the same as of the bytes in
    /// memory.
    pub(super) fn hash(&self) -> io::Result<u64> {
        let mut h = DefaultHasher::new();
        // A slice hashes its length, then its bytes.
        h.write_usize(self.len as usize);
        let (mut reader, mut chunk) = (self.reader(), vec![0; READ_CHUNK]);
        loop {
            match reader.read(&mut chunk)? {
                0 => return Ok(h.finish()),
                n => h.write(&chunk[..n]),
            }
        }
    }

    /// Writes the data to `dir/name` for good, private and at once: the file
    /// itself gets the name where that works (Linux), otherwise a copy.
    pub(super) fn keep(&self, dir: &Path, name: &str) -> io::Result<()> {
        use rustix::fs::{AtFlags, CWD, linkat};
        crate::private_fs::create_dir(dir)?;
        let magic = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&self.file.as_fd()));
        if linkat(CWD, magic, CWD, dir.join(name), AtFlags::SYMLINK_FOLLOW).is_ok() {
            return Ok(());
        }
        crate::private_fs::write_atomic_from(dir, name, &mut self.reader())
    }
}

struct Reader<'b> {
    blob: &'b Blob,
    at: u64,
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.blob.file.read_at(buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blob_is_named_like_its_bytes_and_kept_private() {
        let dir = tempfile::tempdir().unwrap();
        let bytes: Vec<u8> = (0..READ_CHUNK * 2 + 77).map(|i| (i % 251) as u8).collect();
        let mut file = nameless(dir.path()).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "no name");
        file.write_all(&bytes).unwrap();
        let blob = Blob { file, len: bytes.len() as u64 };
        assert_eq!(blob.hash().unwrap(), hash(&bytes));
        // Two readers at once, each with its own place.
        let (mut a, mut b, mut start) = (blob.reader(), blob.reader(), [0; 10]);
        a.read_exact(&mut start).unwrap();
        let mut whole = Vec::new();
        b.read_to_end(&mut whole).unwrap();
        assert!(whole == bytes && start == bytes[..10]);
        let images = dir.path().join("images");
        blob.keep(&images, "x.png").unwrap();
        assert_eq!(std::fs::read(images.join("x.png")).unwrap(), bytes);
        // A damaged file of that name is replaced.
        std::fs::remove_file(images.join("x.png")).unwrap();
        std::fs::write(images.join("x.png"), b"half").unwrap();
        blob.keep(&images, "x.png").unwrap();
        assert_eq!(std::fs::read(images.join("x.png")).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&images).unwrap().count(), 1, "nothing left behind");
    }

    /// What FreeBSD uses: the data is kept by copying it.
    #[test]
    fn a_blob_whose_name_is_gone_is_kept_too() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = unnamed(dir.path()).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "no name");
        file.write_all(b"picture").unwrap();
        let blob = Blob { file, len: 7 };
        blob.keep(dir.path(), "kept").unwrap();
        assert_eq!(std::fs::read(dir.path().join("kept")).unwrap(), b"picture");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing left behind");
    }

    #[test]
    fn a_blob_needs_no_writable_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file"), b"").unwrap();
        let mut file = nameless(&dir.path().join("file/images")).unwrap();
        file.write_all(b"png").unwrap();
        let blob = Blob { file, len: 3 };
        assert_eq!(blob.hash().unwrap(), hash(b"png"));
        blob.keep(dir.path(), "kept").unwrap();
        assert_eq!(std::fs::read(dir.path().join("kept")).unwrap(), b"png");
    }

    /// A disk that fills up while a picture is written loses nothing.
    #[test]
    fn a_full_disk_moves_the_blob_to_memory() {
        let write = |sheet: Sheet, bytes: &[u8]| {
            let mut w = Writer { len: sheet.len, file: BufWriter::with_capacity(4, sheet), limit: u64::MAX };
            bytes.chunks(3).for_each(|part| w.write_all(part).unwrap());
            let blob = w.finish().unwrap();
            let mut out = Vec::new();
            blob.reader().read_to_end(&mut out).unwrap();
            assert_eq!(blob.len(), out.len() as u64);
            out
        };
        #[cfg(target_os = "linux")]
        {
            let full = std::fs::OpenOptions::new().read(true).write(true).open("/dev/full").unwrap();
            assert_eq!(write(Sheet::new(full), b"a whole picture"), b"a whole picture");
        }
        // One that took the start: a handle that can't write any more.
        let path = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(path.path(), b"start, ").unwrap();
        let sheet = Sheet { file: File::open(path.path()).unwrap(), len: 7, in_memory: false };
        assert_eq!(write(sheet, b"then the rest"), b"start, then the rest");
    }

    #[test]
    fn a_blob_over_its_limit_is_refused() {
        let mut w = Writer { file: BufWriter::new(Sheet::new(nameless(tempfile::tempdir().unwrap().path()).unwrap())), len: 0, limit: 4 };
        w.write_all(b"1234").unwrap();
        assert!(w.write_all(b"5").is_err());
        assert_eq!(w.finish().unwrap().len(), 4);
    }
}
