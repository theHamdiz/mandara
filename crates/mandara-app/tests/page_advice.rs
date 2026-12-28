//! Guards against reclaiming mappings whose lifetime the shell does not own.
//!
//! A procfs snapshot cannot keep a temporary font or driver mapping alive.
//! Reusing one of those addresses before MADV_DONTNEED could erase unrelated
//! anonymous data. Program code is released in one place, `residency.rs`,
//! which goes through the dynamic loader (under its lock) and never through
//! such a snapshot; freed heap pages use the registered allocator trim hook.
//! This source guard detects the listed literal call spellings in
//! mandara-app/src; it is not an alias or dependency analysis. The guard
//! itself lives outside the scanned sources.

/// The one file that may release pages.
const RESIDENCY: &str = "residency.rs";

fn sources(directory: &std::path::Path, found: &mut Vec<(std::path::PathBuf, String)>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).unwrap();
            found.push((path, source));
        }
    }
}

#[test]
fn app_sources_do_not_use_the_listed_raw_page_advice_calls() {
    let mut found = Vec::new();
    sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
    for (path, source) in found {
        let residency = path.file_name().is_some_and(|name| name == RESIDENCY);
        for forbidden in ["libc::madvise", "libc::posix_fadvise", "libc::msync"] {
            assert!(residency && forbidden == "libc::madvise" || !source.contains(forbidden), "{}: unowned page advice", path.display());
        }
        if residency {
            let code = source.split("#[cfg(test)]").next().unwrap();
            assert!(code.contains("libc::dl_iterate_phdr"), "program code is released through the loader");
            for snapshot in ["\"/proc/self/maps\"", "\"/proc/self/smaps\""] {
                assert!(!code.contains(snapshot), "{snapshot} can't keep a mapping alive");
            }
        }
    }
}
