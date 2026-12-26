//! Walking a tar from somewhere else without its metadata taking the memory.
//!
//! The `tar` crate reads long names and PAX records whole before it returns
//! the entry they belong to, so a cap on the entries' sizes never sees them:
//! a few hundred kilobytes of archive can hold gigabytes of them. Here the
//! stream itself is metered: between two entries only the rest of the first
//! one and [`MAX_METADATA_BYTES`] can be read.

use std::cell::Cell;
use std::io::{Error, ErrorKind, Read, Result};
use std::rc::Rc;

/// Most one entry's metadata may take: a path is at most 4 KiB, and
/// extended attributes a few more.
pub const MAX_METADATA_BYTES: u64 = 1 << 20;
/// Tar pads every entry to a multiple of this.
const BLOCK_BYTES: u64 = 512;

#[derive(Default)]
struct Meter {
    /// Bytes read from the stream so far.
    read: Cell<u64>,
    /// Where reading stops.
    limit: Cell<u64>,
}

/// The stream under a [`BoundedTar`].
pub struct Metered<R> {
    inner: R,
    meter: Rc<Meter>,
}

impl<R: Read> Read for Metered<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let left = usize::try_from(self.meter.limit.get().saturating_sub(self.meter.read.get())).unwrap_or(usize::MAX);
        if left == 0 && !buf.is_empty() {
            return Err(Error::new(ErrorKind::InvalidData, "the archive's metadata is too large"));
        }
        let room = buf.len().min(left);
        let read = self.inner.read(&mut buf[..room])?;
        self.meter.read.set(self.meter.read.get() + read as u64);
        Ok(read)
    }
}

/// A [`tar::Archive`] whose metadata is bounded.
pub struct BoundedTar<R: Read> {
    archive: tar::Archive<Metered<R>>,
    meter: Rc<Meter>,
}

impl<R: Read> BoundedTar<R> {
    pub fn new(inner: R) -> Self {
        let meter = Rc::new(Meter::default());
        Self { archive: tar::Archive::new(Metered { inner, meter: Rc::clone(&meter) }), meter }
    }

    /// The archive, for its options.
    pub fn archive_mut(&mut self) -> &mut tar::Archive<Metered<R>> {
        &mut self.archive
    }

    pub fn entries(&mut self) -> Result<BoundedEntries<'_, R>> {
        self.meter.limit.set(MAX_METADATA_BYTES);
        Ok(BoundedEntries { entries: self.archive.entries()?, meter: Rc::clone(&self.meter) })
    }
}

pub struct BoundedEntries<'a, R: Read> {
    entries: tar::Entries<'a, Metered<R>>,
    meter: Rc<Meter>,
}

impl<'a, R: Read> Iterator for BoundedEntries<'a, R> {
    type Item = Result<tar::Entry<'a, Metered<R>>>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut entry = match self.entries.next()? {
            Ok(entry) => entry,
            Err(err) => return Some(Err(err)),
        };
        let size = match stored_size(&mut entry) {
            Ok(size) => size,
            Err(err) => return Some(Err(err)),
        };
        // Where its data starts. The `tar` crate reads the stream unbuffered,
        // so that is what was read so far. `raw_file_position` comes before a
        // sparse file's extension headers, which would count them as the next
        // entry's metadata.
        let start = self.meter.read.get().max(entry.raw_file_position());
        let end = start.saturating_add(size);
        self.meter.limit.set(end.saturating_add(BLOCK_BYTES + MAX_METADATA_BYTES));
        Some(Ok(entry))
    }
}

/// What the entry takes in the stream. A sparse file's size counts its
/// holes, which are not in it, so for one the header has to say it.
fn stored_size<R: Read>(entry: &mut tar::Entry<'_, R>) -> Result<u64> {
    if !entry.header().entry_type().is_gnu_sparse() {
        return Ok(entry.size());
    }
    if let Some(mut records) = entry.pax_extensions()?
        && records.any(|record| record.is_ok_and(|r| r.key_bytes() == b"size"))
    {
        return Err(Error::new(ErrorKind::InvalidData, "a sparse file with two sizes"));
    }
    entry.header().entry_size()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: usize = MAX_METADATA_BYTES as usize * 2;

    fn file(builder: &mut tar::Builder<Vec<u8>>, name: &str, data: &[u8]) {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, name, data).unwrap();
    }

    /// The names of the entries up to the first error.
    fn names(builder: tar::Builder<Vec<u8>>) -> (Vec<String>, Option<Error>) {
        let bytes = builder.into_inner().unwrap();
        let mut names = Vec::new();
        for entry in BoundedTar::new(bytes.as_slice()).entries().unwrap() {
            match entry {
                Ok(entry) => names.push(entry.path().unwrap().to_string_lossy().into_owned()),
                Err(err) => return (names, Some(err)),
            }
        }
        (names, None)
    }

    #[test]
    fn large_files_pass_and_large_metadata_does_not() {
        let long_name = "d/".repeat(200) + "name";
        let mut plain = tar::Builder::new(Vec::new());
        file(&mut plain, "big", &vec![0; LONG]);
        file(&mut plain, &long_name, b"x");
        plain.append_pax_extensions([("comment", [b'a'; 4096].as_slice())]).unwrap();
        file(&mut plain, "last", b"x");
        let (found, err) = names(plain);
        assert_eq!(found, ["big", &long_name, "last"]);
        assert!(err.is_none(), "{err:?}");

        let mut records = tar::Builder::new(Vec::new());
        file(&mut records, "big", &vec![0; LONG]);
        records.append_pax_extensions([("comment", vec![b'a'; LONG].as_slice())]).unwrap();
        file(&mut records, "last", b"x");
        let (found, err) = names(records);
        assert_eq!((found, err.map(|e| e.kind())), (vec!["big".to_string()], Some(ErrorKind::InvalidData)));

        let mut name = tar::Builder::new(Vec::new());
        file(&mut name, &"d/".repeat(LONG / 2), b"x");
        assert_eq!(names(name).1.map(|e| e.kind()), Some(ErrorKind::InvalidData));
    }

    /// A sparse file that says it is huge doesn't make room for metadata.
    #[test]
    fn holes_are_not_room_for_metadata() {
        let mut header = tar::Header::new_gnu();
        header.set_path("holes").unwrap();
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::GNUSparse);
        header.set_size(0);
        let gnu = header.as_gnu_mut().unwrap();
        gnu.sparse[0].offset.copy_from_slice(b"00100000000\0");
        gnu.sparse[0].numbytes.copy_from_slice(b"00000000000\0");
        gnu.realsize.copy_from_slice(b"00100000000\0");
        header.set_cksum();
        for (metadata, read) in [(4096, 2), (LONG, 1)] {
            let mut builder = tar::Builder::new(Vec::new());
            builder.get_mut().extend_from_slice(header.as_bytes());
            builder.append_pax_extensions([("comment", vec![b'a'; metadata].as_slice())]).unwrap();
            file(&mut builder, "last", b"x");
            let (found, err) = names(builder);
            assert_eq!((found.len(), err.is_some()), (read, read == 1), "{metadata}");
        }
    }
}
