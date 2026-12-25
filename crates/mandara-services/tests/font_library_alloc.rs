//! The font library's list must not allocate: reading rows, searching,
//! filtering and sorting borrow from the catalogue and reuse the caller's
//! buffer, whatever the number of families.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{BufWriter, Write as _};

use mandara_services::font_library::catalog::{Builder, Catalog, Category, Detail, Entry, FontFile, SourceMeta};
use mandara_services::font_library::index::{self, Rules, any_repo};
use mandara_services::font_library::{FamilySet, Filter, Library, Sort};

struct Counting;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    /// Bytes held now, and the most at any time.
    static HELD: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
}

fn held(change: isize) {
    if TRACKING.try_with(Cell::get).unwrap_or(false) {
        let _ = HELD.try_with(|h| {
            let now = h.get().0 + change;
            h.set((now, h.get().1.max(now)));
        });
    }
}

fn record(bytes: usize) {
    if TRACKING.try_with(Cell::get).unwrap_or(false) {
        let _ = COUNT.try_with(|c| c.set((c.get().0 + 1, c.get().1 + bytes)));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        held(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        held(layout.size() as isize);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        held(-(layout.size() as isize));
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, bytes: usize) -> *mut u8 {
        record(bytes);
        held(bytes as isize - layout.size() as isize);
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

/// The most bytes `work` held at once on this thread.
fn peak(work: impl FnOnce()) -> usize {
    HELD.with(|h| h.set((0, 0)));
    TRACKING.with(|t| t.set(true));
    work();
    TRACKING.with(|t| t.set(false));
    HELD.with(Cell::get).1 as usize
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

const MIB: usize = 1 << 20;

/// An index as large as one may be: `start`, then `each(i)` over and over,
/// then `end`.
fn large_index(start: &str, each: impl Fn(usize) -> String, end: &str) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let mut out = BufWriter::new(&mut file);
    let mut size = start.len() + end.len();
    out.write_all(start.as_bytes()).unwrap();
    for i in 0.. {
        let next = each(i);
        size += next.len() + 1;
        if size as u64 >= index::MAX_INDEX {
            break;
        }
        write!(out, "{}{next}", if i > 0 { "," } else { "" }).unwrap();
    }
    out.write_all(end.as_bytes()).unwrap();
    out.flush().unwrap();
    drop(out);
    file
}

/// Reads `file` as the library does and returns the peak and how many
/// families there were (none when it was refused).
fn compile(file: &tempfile::NamedTempFile) -> (usize, usize) {
    let mut families = 0;
    let peak = peak(|| {
        let builder = Builder::spooled(tempfile::tempfile().unwrap());
        if let Ok(parsed) = index::read(std::fs::File::open(file.path()).unwrap(), Rules { repo: any_repo }, builder) {
            families = parsed.builder.len();
            parsed.builder.write(&parsed.meta, &mut tempfile::tempfile().unwrap()).unwrap();
        }
    });
    (peak, families)
}

/// Anyone's index can be added, so the largest one accepted must not cost
/// more than a few megabytes while it is compiled, however it is built.
#[test]
fn compiling_the_largest_index_takes_little_memory() {
    let hash = "a".repeat(64);
    let file = |i: usize| format!(r#"{{"path":"ofl/family/File-{i}.ttf","size":90000,"sha256":"{hash}","style":"normal","weight":400}}"#);
    let family = |i: usize| format!(r#"{{"family":"Family {i}","designer":"Designer {}","scripts":["Latn"],"files":[{}]}}"#, i % 9000, (0..4).map(file).collect::<Vec<_>>().join(","));
    let (peak, families) = compile(&large_index(r#"{"source":"x","families":["#, family, "]}"));
    println!("ordinary: {} KiB for {families} families", peak >> 10);
    assert!(families > 30_000 && peak < 12 * MIB, "{peak} bytes for {families} families");

    let one = format!(r#"{{"family":"One","files":[{}]}}"#, file(0));
    let odd = [
        ("files", large_index(&format!(r#"{{"families":[{one},{{"family":"Two","files":["#), file, "]}]}")),
        ("scripts", large_index(&format!(r#"{{"families":[{one}],"scripts":["#), |i| format!(r#"{{"id":"Latn","name":"{i}"}}"#), "]}")),
        ("samples", large_index(&format!(r#"{{"families":[{one}],"samples":{{"#), |i| format!(r#""{i}":{{"text":"abc"}}"#), "}}")),
        ("addresses", large_index(&format!(r#"{{"families":[{one}],"source_info":{{"file_urls":["#), |i| format!(r#""{i}""#), "]}}")),
        ("tiny families", large_index(r#"{"families":["#, |i| format!(r#"{{"family":"{i}","files":[{{"path":"a.ttf","size":1,"sha256":"{hash}"}}]}}"#), "]}")),
    ];
    for (what, index) in &odd {
        let (peak, families) = compile(index);
        println!("{what}: {} KiB for {families} families", peak >> 10);
        assert!(families > 0 && peak < 24 * MIB, "{what}: {peak} bytes for {families} families");
    }
}
