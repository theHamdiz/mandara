//! The font library's list must not allocate: reading rows, searching,
//! filtering and sorting borrow from the catalogue and reuse the caller's
//! buffer, whatever the number of families.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use mandara_services::font_library::catalog::{Builder, Catalog, Category, Detail, Entry, FontFile, SourceMeta};
use mandara_services::font_library::{FamilySet, Filter, Library, Sort};

struct Counting;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

fn record(bytes: usize) {
    if TRACKING.try_with(Cell::get).unwrap_or(false) {
        let _ = COUNT.try_with(|c| c.set((c.get().0 + 1, c.get().1 + bytes)));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, bytes: usize) -> *mut u8 {
        record(bytes);
        unsafe { System.realloc(pointer, layout, bytes) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Allocations made by `work` on this thread, and their bytes.
fn allocations(work: impl FnOnce()) -> (usize, usize) {
    COUNT.with(|c| c.set((0, 0)));
    TRACKING.with(|t| t.set(true));
    work();
    TRACKING.with(|t| t.set(false));
    COUNT.with(Cell::get)
}

const FAMILIES: usize = 2000;

/// A catalogue shaped like the real one: 2000 families, 600 designers, a
/// few hundred script sets, two files each.
fn compiled() -> Vec<u8> {
    let mut builder = Builder::default();
    for i in 0..FAMILIES {
        let file = |weight| FontFile { path: format!("ofl/family{i}/Family{i}-{weight}.ttf"), size: 90_000 + i as u64, sha256: "0".repeat(64), weight, ..FontFile::default() };
        let mut scripts = vec![*b"Latn"];
        scripts.extend((0..6).filter(|bit| i >> bit & 1 == 1).map(|bit| [b'A' + bit as u8, b'a', b'b', b'c']));
        let entry = Entry { detail: Detail { family: format!("Family Name {i}"), designer: format!("Designer Number {}", i % 600), files: vec![file(400), file(700)], ..Detail::default() }, categories: vec![Category::ALL[i % 5]], scripts };
        assert!(builder.push(&entry).unwrap());
    }
    builder.finish(&SourceMeta { id: "test".into(), ..SourceMeta::default() }).unwrap()
}

#[test]
fn opening_takes_one_buffer_and_little_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cat");
    std::fs::write(&path, compiled()).unwrap();
    let mut catalog = None;
    let (calls, bytes) = allocations(|| catalog = Some(Catalog::open(&path).unwrap()));
    let catalog = catalog.unwrap();
    assert!(calls <= 2, "{calls} allocations to open a catalogue");
    assert!(bytes <= catalog.resident_bytes(), "{bytes} bytes");
    let each = catalog.resident_bytes() / FAMILIES;
    assert!(each <= 80, "{each} bytes per family");
    assert!((catalog.resident_bytes() as u64) < std::fs::metadata(&path).unwrap().len() / 2, "the details stay on disk");
}

#[test]
fn listing_searching_and_sorting_allocate_nothing() {
    let library = Library::new(vec![Catalog::from_bytes(&compiled()).unwrap(), Catalog::from_bytes(&compiled()).unwrap()]);
    let mut installed = FamilySet::for_library(&library);
    let mut out = Vec::with_capacity(library.len());
    let filters = |set| [Filter::default(), Filter { text: "name 19 designer", ..Filter::default() }, Filter { script: Some(*b"Babc"), category: Some(Category::Serif), ..Filter::default() }, Filter { only: Some(set), ..Filter::default() }];
    let set = installed.clone();
    let (calls, _) = allocations(|| {
        for _ in 0..3 {
            for sort in Sort::ALL {
                for filter in filters(&set) {
                    library.select(&filter, sort, &mut out);
                    for family in &out {
                        let f = library.family(*family).unwrap();
                        assert!(!f.name.is_empty() && library.sample(*family, None).is_some());
                    }
                }
            }
        }
    });
    assert_eq!(calls, 0, "{calls} allocations while listing");
    library.select(&Filter::default(), Sort::Name, &mut out);
    let (calls, _) = allocations(|| {
        for family in &out {
            installed.set(*family, true);
        }
        assert_eq!(installed.iter().count(), library.len());
    });
    assert_eq!(calls, 0, "{calls} allocations while marking");
}
