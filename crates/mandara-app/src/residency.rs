//! Lets go of the program code a start needed and an idle shell doesn't.
//!
//! Starting runs a lot of code once: the shell's own, and the static
//! initializers of the libraries the graphics driver brings (libLLVM). It
//! stayed resident for good. Once the shell has settled, and now and then
//! afterwards (a panel's code, used once), [`release`] unmaps it. The pages
//! stay in the page cache: code still in use maps back with a minor fault,
//! without a read from disk unless the kernel needed their room meanwhile.
//!
//! Two things keep that safe, where a scan of `/proc/self/maps` was not (a
//! font or driver file may be unmapped, and its address reused, between the
//! scan and the call):
//!
//! * Only program segments the dynamic loader lists are released, while it
//!   holds its own lock: it unmaps none of them meanwhile. (musl's holds no
//!   lock there, but never unmaps a library at all.)
//! * A segment holding even one private page (a patched function) is left
//!   alone: only what is identical to the file can go.

use std::os::unix::fs::FileExt as _;
use std::time::Duration;

/// When the start-up code goes, after the start: the shell has drawn its
/// first frames within about a second.
const EARLY: Duration = Duration::from_secs(8);
/// How long after that the code of the first loads goes (weather, plugins,
/// the wallpaper).
const SETTLED: Duration = Duration::from_secs(52);
/// How often it is repeated: the code of a panel or launcher opened since.
const EVERY: Duration = Duration::from_secs(10 * 60);
/// Libraries smaller than this stay: they hold little, and everything
/// uses them.
const LARGE_LIBRARY: usize = 16 * 1024 * 1024;

/// Bytes per page in `/proc/self/pagemap`.
const ENTRY: usize = size_of::<u64>();
/// Entries read at once.
const ENTRIES: usize = 4096;
/// In a pagemap entry: the page is resident.
const PRESENT: u64 = 1 << 63;
/// The page is in swap: a private one.
const SWAPPED: u64 = 1 << 62;
/// The page is the file's own (or shared memory's).
const FILE_PAGE: u64 = 1 << 61;

/// Releases the code of the start, then repeats it at a slow pace.
pub fn start() {
    mandara_services::runtime::spawn("resident-code", async {
        for wait in [EARLY, SETTLED].into_iter().chain(std::iter::repeat(EVERY)) {
            mandara_services::runtime::sleep(wait).await;
            match mandara_services::runtime::unblock(release).await {
                Ok(bytes) => tracing::debug!("released {} KiB of resident program code", bytes / 1024),
                Err(e) => {
                    tracing::debug!("resident program code stays: {e}");
                    return;
                }
            }
        }
    });
}

/// What the loader's walk works with.
struct Walk {
    pages: Pages,
    released: usize,
}

/// Unmaps the resident read-only pages of the program and of the large
/// libraries it runs on; how many bytes went.
fn release() -> std::io::Result<usize> {
    let mut walk = Walk { pages: Pages::open()?, released: 0 };
    // SAFETY: `object` only runs during the call, and gets the `Walk`
    // passed here, which outlives it.
    unsafe { libc::dl_iterate_phdr(Some(object), (&raw mut walk).cast()) };
    Ok(walk.released)
}

/// One loaded object, with the loader's lock held.
unsafe extern "C" fn object(info: *mut libc::dl_phdr_info, _size: libc::size_t, walk: *mut libc::c_void) -> libc::c_int {
    // SAFETY: the loader passes a valid description, and `release` its
    // `Walk`; both are only used during this call.
    let (info, walk) = unsafe { (&*info, &mut *walk.cast::<Walk>()) };
    if info.dlpi_phdr.is_null() {
        return 0;
    }
    // SAFETY: the loader's table of this object's segments.
    let segments = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into()) };
    let loaded: Vec<(std::ops::Range<usize>, bool)> = segments
        .iter()
        .filter(|segment| segment.p_type == libc::PT_LOAD)
        .map(|segment| {
            let start = (info.dlpi_addr as usize).wrapping_add(segment.p_vaddr as usize);
            (start..start.wrapping_add(segment.p_memsz as usize), segment.p_flags & libc::PF_W != 0)
        })
        .collect();
    let own = loaded.iter().any(|(range, _)| range.contains(&(release as *const () as usize)));
    if own || loaded.iter().map(|(range, _)| range.len()).sum::<usize>() >= LARGE_LIBRARY {
        for (range, _) in loaded.into_iter().filter(|(_, writable)| !writable) {
            // SAFETY: a read-only segment of an object that stays loaded
            // while the loader's lock is held.
            walk.released += unsafe { walk.pages.release(range) }.unwrap_or(0);
        }
    }
    0
}

/// The process's own page table, as `/proc/self/pagemap` shows it.
struct Pages {
    map: std::fs::File,
    size: usize,
    buffer: Vec<u8>,
}

impl Pages {
    fn open() -> std::io::Result<Self> {
        // SAFETY: a plain query.
        let size = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok().filter(|size| size.is_power_of_two()).ok_or_else(std::io::Error::last_os_error)?;
        Ok(Self { map: std::fs::File::open("/proc/self/pagemap")?, size, buffer: vec![0; ENTRIES * ENTRY] })
    }

    /// How many of `count` pages from page number `first` are resident;
    /// `None` when any of them is private to this process.
    fn resident(&mut self, first: usize, count: usize) -> std::io::Result<Option<usize>> {
        let mut resident = 0;
        let mut done = 0;
        while done < count {
            let entries = ENTRIES.min(count - done);
            let buffer = &mut self.buffer[..entries * ENTRY];
            self.map.read_exact_at(buffer, ((first + done) * ENTRY) as u64)?;
            for entry in buffer.as_chunks::<ENTRY>().0 {
                let entry = u64::from_ne_bytes(*entry);
                if entry & SWAPPED != 0 || entry & PRESENT != 0 && entry & FILE_PAGE == 0 {
                    return Ok(None);
                }
                resident += usize::from(entry & PRESENT != 0);
            }
            done += entries;
        }
        Ok(Some(resident))
    }

    /// Unmaps the whole pages inside `range`, unless any is private; how
    /// many bytes were resident.
    ///
    /// # Safety
    ///
    /// `range` is a mapping of a file that nothing unmaps or writes to
    /// during the call.
    unsafe fn release(&mut self, range: std::ops::Range<usize>) -> std::io::Result<usize> {
        let start = range.start.next_multiple_of(self.size);
        let end = range.end / self.size * self.size;
        if start >= end {
            return Ok(0);
        }
        let Some(resident) = self.resident(start / self.size, (end - start) / self.size)? else { return Ok(0) };
        // SAFETY: whole pages of a mapping the caller vouches for, all of
        // them identical to the file: the next access maps them again.
        if unsafe { libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_DONTNEED) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(resident * self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd as _;

    /// A private, writable mapping of a file of `pages` pages, each filled
    /// with its number.
    struct Mapped {
        at: *mut u8,
        len: usize,
        page: usize,
        _file: std::fs::File,
    }

    impl Mapped {
        fn new(pages: usize) -> Self {
            let page = Pages::open().unwrap().size;
            let file = tempfile::tempfile().unwrap();
            for n in 0..pages {
                file.write_all_at(&vec![n as u8; page], (n * page) as u64).unwrap();
            }
            let len = pages * page;
            // SAFETY: a fresh mapping of our own file, unmapped on drop.
            let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE, file.as_raw_fd(), 0) };
            assert_ne!(at, libc::MAP_FAILED);
            let mapped = Self { at: at.cast(), len, page, _file: file };
            assert!((0..pages).all(|n| mapped.read(n) == n as u8));
            mapped
        }

        fn read(&self, page: usize) -> u8 {
            assert!(page * self.page < self.len);
            // SAFETY: inside the mapping.
            unsafe { self.at.add(page * self.page).read_volatile() }
        }

        fn write(&self, page: usize, value: u8) {
            assert!(page * self.page < self.len);
            // SAFETY: inside the mapping, which is writable.
            unsafe { self.at.add(page * self.page).write_volatile(value) }
        }

        fn range(&self) -> std::ops::Range<usize> {
            self.at as usize..self.at as usize + self.len
        }
    }

    impl Drop for Mapped {
        fn drop(&mut self) {
            // SAFETY: the mapping made in `new`.
            unsafe { libc::munmap(self.at.cast(), self.len) };
        }
    }

    #[test]
    fn pages_like_the_file_go_and_come_back_the_same() {
        let mapped = Mapped::new(8);
        let mut pages = Pages::open().unwrap();
        // SAFETY: our own mapping, used by nobody else.
        assert_eq!(unsafe { pages.release(mapped.range()) }.unwrap(), mapped.len);
        assert_eq!(pages.resident(mapped.range().start / mapped.page, 8).unwrap(), Some(0));
        assert!((0..8).all(|n| mapped.read(n) == n as u8));
    }

    #[test]
    fn a_changed_page_keeps_its_whole_segment() {
        let mapped = Mapped::new(8);
        mapped.write(5, 0xAB);
        let mut pages = Pages::open().unwrap();
        // SAFETY: our own mapping, used by nobody else.
        assert_eq!(unsafe { pages.release(mapped.range()) }.unwrap(), 0);
        assert_eq!(mapped.read(5), 0xAB);
        assert_eq!(pages.resident(mapped.range().start / mapped.page, 5).unwrap(), Some(5));
    }

    #[test]
    fn pages_partly_outside_the_range_stay() {
        let mapped = Mapped::new(4);
        let mut pages = Pages::open().unwrap();
        let range = mapped.range();
        // SAFETY: inside our own mapping, used by nobody else.
        assert_eq!(unsafe { pages.release(range.start + 1..range.end - 1) }.unwrap(), 2 * mapped.page);
        // SAFETY: as above; less than a page.
        assert_eq!(unsafe { pages.release(range.start + 1..range.start + 2) }.unwrap(), 0);
        assert_eq!(pages.resident(range.start / mapped.page, 1).unwrap(), Some(1));
    }

    #[test]
    fn the_running_program_lets_go_of_its_code_and_keeps_running() {
        let released = release().unwrap();
        assert!(released > 0);
        // The code just released runs again, the same.
        assert!(release().unwrap() > 0);
    }
}
