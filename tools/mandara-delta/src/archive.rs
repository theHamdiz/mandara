//! Reading release archives (`.tar.zst`, or `.tar.gz`): the binary a patch
//! rebuilds.

use std::io::{self, Cursor, Read};
use std::path::{Component, Path};

/// Whether an archive entry is `wanted` (`bin/mandara`), either at the root
/// or inside one top folder (`mandara-0.2.0-x86_64-linux-gnu/bin/mandara`).
pub fn entry_matches(entry: &Path, wanted: &str) -> bool {
    let parts: Vec<&std::ffi::OsStr> = entry.components().filter_map(|c| if let Component::Normal(n) = c { Some(n) } else { None }).collect();
    if entry.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return false;
    }
    let want: Vec<&str> = wanted.split('/').filter(|s| !s.is_empty()).collect();
    let tail = |skip: usize| parts.len() == want.len() + skip && parts[skip..].iter().zip(&want).all(|(a, b)| a.to_str() == Some(*b));
    tail(0) || tail(1)
}

/// The first bytes of a zstd frame.
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

/// The regular file `wanted` inside a compressed tarball, read up to `max`
/// bytes (larger entries are an error). `None` when absent. What the bytes
/// start with says how it is compressed, never a file name: zstd, else gzip.
pub fn extract_file(mut archive: impl Read, wanted: &str, max: u64) -> io::Result<Option<Vec<u8>>> {
    let mut start = Vec::with_capacity(ZSTD_MAGIC.len());
    archive.by_ref().take(ZSTD_MAGIC.len() as u64).read_to_end(&mut start)?;
    let zstd = start == ZSTD_MAGIC;
    let archive = Cursor::new(start).chain(archive);
    if zstd {
        let decoder = ruzstd::decoding::StreamingDecoder::new(archive).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("zstd: {e}")))?;
        file_in(decoder, wanted, max)
    } else {
        file_in(flate2::read::GzDecoder::new(archive), wanted, max)
    }
}

/// [`extract_file`] of a tarball already being decompressed.
fn file_in(tar: impl Read, wanted: &str, max: u64) -> io::Result<Option<Vec<u8>>> {
    let mut archive = tar::Archive::new(tar);
    for entry in archive.entries()? {
        let entry = entry?;
        if !entry.header().entry_type().is_file() || !entry_matches(&entry.path()?, wanted) {
            continue;
        }
        if entry.size() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{wanted} in the archive is larger than {max} bytes")));
        }
        let mut out = Vec::new();
        entry.take(max).read_to_end(&mut out)?;
        return Ok(Some(out));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_root_or_one_top_folder_only() {
        assert!(entry_matches(Path::new("bin/mandara"), "bin/mandara"));
        assert!(entry_matches(Path::new("mandara-0.2.0-x86_64-linux-gnu/bin/mandara"), "bin/mandara"));
        assert!(!entry_matches(Path::new("a/b/bin/mandara"), "bin/mandara"));
        assert!(!entry_matches(Path::new("../bin/mandara"), "bin/mandara"));
        assert!(!entry_matches(Path::new("top/bin/mandara.old"), "bin/mandara"));
        assert!(entry_matches(Path::new("moon-phase/plugin.wasm"), "plugin.wasm"));
    }

    /// A tarball with one `bin/mandara` holding `data`.
    #[cfg(feature = "create")]
    fn tarball(data: &[u8]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        tar.append_data(&mut h, "mandara-1.0.0/bin/mandara", data).unwrap();
        tar.into_inner().unwrap()
    }

    #[cfg(feature = "create")]
    #[test]
    fn zstd_and_gzip_archives_are_told_apart_by_what_they_hold() {
        use std::io::Write as _;
        let data: Vec<u8> = (0..300_000u32).flat_map(u32::to_le_bytes).collect();
        let tar = tarball(&data);
        let zst = crate::create::compress(&tar).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        let gz = gz.finish().unwrap();
        for archive in [&zst, &gz] {
            assert_eq!(extract_file(archive.as_slice(), "bin/mandara", 1 << 30).unwrap().as_deref(), Some(data.as_slice()));
            assert_eq!(extract_file(archive.as_slice(), "bin/other", 1 << 30).unwrap(), None);
            assert!(extract_file(archive.as_slice(), "bin/mandara", 10).is_err(), "larger than allowed");
            assert!(extract_file(&archive[..archive.len() / 2], "bin/mandara", 1 << 30).is_err(), "cut short");
        }
        for garbage in [&b""[..], b"no", b"neither gzip nor zstd", &ZSTD_MAGIC] {
            assert!(extract_file(garbage, "bin/mandara", 1 << 30).is_err(), "{garbage:?}");
        }
    }
}
