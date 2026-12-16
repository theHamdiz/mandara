//! The app templates built into Mandara. `cargo xtask templates sync`
//! snapshots the community and official catalogs (and the browser CSS the
//! Firefox template installs) into `data/app-templates/bundle.bin`; the
//! release workflow refreshes it, so every release ships the newest one.
//! Opening a catalog or installing a template reads it from the binary and
//! makes no network request.
//!
//! The bundle is linked read-only: the kernel pages in what is read and can
//! drop it again, and nothing here copies it to the heap. Listing reads only
//! the index; installing unpacks only the chosen template's frame into a
//! buffer that is gone once its files are written. There is no cache.

pub mod format;

use std::io::Read as _;

use anyhow::{Context as _, Result, anyhow, ensure};
use mandara_config::app_themes::CatalogSource;
use sha2::{Digest as _, Sha256};

pub use format::{Bundle, Catalog, FileEntry, Package};

/// The snapshot catalog holding shared assets (not offered as templates).
pub const ASSETS_CATALOG: &str = "assets";
/// The browser CSS and its licence, under [`ASSETS_CATALOG`].
pub const FIREFOX_ASSETS: &str = "firefox";

static BUNDLE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/app-templates/bundle.bin"));

/// The built-in bundle's checked index.
pub fn open() -> Result<Bundle<'static>> {
    Bundle::parse(BUNDLE).map_err(|error| anyhow!("the built-in app templates are damaged: {error}"))
}

/// The snapshot catalog a built-in source reads.
pub fn catalog<'b, 'a>(bundle: &'b Bundle<'a>, source: &CatalogSource) -> Result<&'b Catalog<'a>> {
    let id = source.builtin_catalog().ok_or_else(|| anyhow!("{} is not a built-in catalog", source.id))?;
    bundle.catalog(id).ok_or_else(|| anyhow!("this version of Mandara has no built-in catalog {id}"))
}

/// A catalog's shared document (the official manifest), unpacked.
pub fn document(bundle: &Bundle<'_>, catalog: &Catalog<'_>) -> Result<Option<String>> {
    catalog
        .document
        .map(|frame| {
            String::from_utf8(inflate(bundle.frame(frame), frame.unpacked)?).context("the built-in catalog document is not UTF-8")
        })
        .transpose()
}

/// One template's files, unpacked and checked against their SHA-256. Drop
/// it once they are written: it is the only copy.
pub struct Unpacked<'a> {
    bytes: Vec<u8>,
    files: Vec<FileEntry<'a>>,
}

impl<'a> Unpacked<'a> {
    pub fn files(&self) -> impl Iterator<Item = (&'a str, u16, &[u8])> + '_ {
        self.files.iter().map(|file| {
            let start = file.offset as usize;
            (file.name, file.mode, &self.bytes[start..start + file.len as usize])
        })
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files().find(|(file, _, _)| *file == name).map(|(_, _, bytes)| bytes)
    }
}

pub fn unpack<'a>(bundle: &Bundle<'a>, package: &Package<'a>) -> Result<Unpacked<'a>> {
    let bytes = inflate(bundle.frame(package.frame), package.frame.unpacked)?;
    let files: Vec<_> = package.files().collect();
    ensure!(files.len() == package.file_count(), "the built-in template {} is damaged", package.folder);
    for file in &files {
        // `Bundle::parse` checked every range against the unpacked length.
        let start = file.offset as usize;
        let digest = Sha256::digest(&bytes[start..start + file.len as usize]);
        ensure!(digest[..] == file.sha256, "the built-in file {}/{} is damaged", package.folder, file.name);
    }
    Ok(Unpacked { bytes, files })
}

/// The shared Firefox CSS and its licence.
pub fn firefox_assets<'a>(bundle: &Bundle<'a>) -> Result<Unpacked<'a>> {
    let package = bundle
        .catalog(ASSETS_CATALOG)
        .and_then(|catalog| catalog.package(FIREFOX_ASSETS))
        .ok_or_else(|| anyhow!("this version of Mandara has no built-in Firefox theme"))?;
    unpack(bundle, package)
}

/// Unpacks one zstd frame of exactly `unpacked` bytes.
fn inflate(compressed: &[u8], unpacked: u32) -> Result<Vec<u8>> {
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(compressed).map_err(|error| anyhow!("built-in template frame: {error}"))?;
    let mut bytes = Vec::with_capacity(unpacked as usize);
    (&mut decoder).take(u64::from(unpacked) + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() == unpacked as usize, "a built-in template frame has the wrong length");
    Ok(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::format::*;
    use super::*;

    /// A bundle as `cargo xtask templates sync` lays it out, compressed with
    /// the reader's own encoder.
    pub(crate) fn build(catalogs: &[(&str, Option<&str>, &[(&str, &str, &str, &[(&str, u16, &[u8])])])]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut frame = |bytes: &[u8]| {
            let packed = ruzstd::encoding::compress_to_vec(bytes, ruzstd::encoding::CompressionLevel::Fastest);
            let frame = Frame { offset: data.len() as u32, len: packed.len() as u32, unpacked: bytes.len() as u32 };
            data.extend_from_slice(&packed);
            frame
        };
        let mut specs = Vec::new();
        for (id, document, packages) in catalogs {
            let document = document.map(|text| frame(text.as_bytes()));
            let mut list = Vec::new();
            for (folder, name, category, files) in packages.iter() {
                let mut raw = Vec::new();
                let mut entries = Vec::new();
                for (file, mode, bytes) in files.iter() {
                    entries.push(FileEntry { name: file, mode: *mode, offset: raw.len() as u32, len: bytes.len() as u32, sha256: Sha256::digest(bytes).into() });
                    raw.extend_from_slice(bytes);
                }
                list.push(PackageSpec { folder, name, category, frame: frame(&raw), files: entries });
            }
            specs.push(CatalogSpec { id, repository: "example/templates", commit: "0123456789abcdef0123456789abcdef01234567", document, packages: list });
        }
        encode(&specs, &data).unwrap()
    }

    #[test]
    fn a_bundle_round_trips_and_unpacks_only_the_chosen_package() {
        let bytes = build(&[
            ("official", Some("[catalog.term]\nname = 'Term'\n"), &[("term", "", "", &[("term.conf", 0o644, b"bg = {{ colors.surface.default.hex }}\n")])]),
            ("community", None, &[
                ("bat", "Bat", "terminal", &[("apply.sh", 0o755, b"#!/bin/sh\n"), ("template.toml", 0o644, b"[templates.bat]\n")]),
                ("zed", "Zed", "editor", &[("template.toml", 0o644, b"[templates.zed]\n")]),
            ]),
        ]);
        let bundle = Bundle::parse(&bytes).unwrap();
        let community = bundle.catalog("community").unwrap();
        assert_eq!(community.packages.iter().map(|p| (p.folder, p.name, p.category)).collect::<Vec<_>>(), [("bat", "Bat", "terminal"), ("zed", "Zed", "editor")]);
        assert_eq!(community.commit, "0123456789abcdef0123456789abcdef01234567");
        assert!(community.document.is_none() && community.package("missing").is_none());
        let bat = community.package("bat").unwrap();
        // Unpacking reads its own frame only.
        let raw = inflate(bundle.frame(bat.frame), bat.frame.unpacked).unwrap();
        assert_eq!(raw, b"#!/bin/sh\n[templates.bat]\n");
        let official = bundle.catalog("official").unwrap();
        let document = official.document.unwrap();
        assert_eq!(inflate(bundle.frame(document), document.unpacked).unwrap(), b"[catalog.term]\nname = 'Term'\n");
        assert_eq!(official.package("term").unwrap().files().map(|f| (f.name, f.mode)).collect::<Vec<_>>(), [("term.conf", 0o644)]);
    }

    #[test]
    fn the_shipped_bundle_has_both_catalogs_and_the_firefox_assets() {
        let bundle = open().unwrap();
        for id in ["community", "official", ASSETS_CATALOG] {
            let catalog = bundle.catalog(id).unwrap_or_else(|| panic!("no {id} catalog"));
            assert_eq!(catalog.commit.len(), 40, "{id} records its upstream commit");
        }
        // Counts, not names: each release refreshes the snapshot from upstream.
        let community = bundle.catalog("community").unwrap().packages.len();
        assert!((1..=super::super::manifest::MAX_APPS).contains(&community), "{community} community templates");
        assert!(bundle.catalog("official").unwrap().document.is_some());
        let firefox = firefox_assets(&bundle).unwrap();
        for name in ["userChrome.css", "userContent.css", "LICENSE"] {
            assert!(firefox.get(name).is_some_and(|bytes| !bytes.is_empty()), "{name}");
        }
        assert!(String::from_utf8_lossy(firefox.get("LICENSE").unwrap()).contains("MIT"));
    }

    #[test]
    fn every_shipped_package_unpacks_and_matches_its_checksums() {
        let bundle = open().unwrap();
        for catalog in &bundle.catalogs {
            for package in &catalog.packages {
                let unpacked = unpack(&bundle, package).unwrap_or_else(|error| panic!("{}/{}: {error:#}", catalog.id, package.folder));
                assert_eq!(unpacked.files().count(), package.file_count());
            }
        }
    }

    #[test]
    fn damaged_or_oversized_bundles_are_refused_before_anything_is_read() {
        let good = build(&[("community", None, &[("bat", "Bat", "terminal", &[("template.toml", 0o644, b"[templates.bat]\n")])])]);
        Bundle::parse(&good).unwrap();
        // Every truncation fails cleanly.
        for len in 0..good.len() {
            assert!(Bundle::parse(&good[..len]).is_err(), "truncated to {len} bytes");
        }
        let refused = |at: usize, value: &[u8]| {
            let mut bytes = good.clone();
            bytes[at..at + value.len()].copy_from_slice(value);
            Bundle::parse(&bytes).is_err()
        };
        assert!(refused(0, b"XX"), "wrong magic");
        assert!(refused(7, &[2]), "another format version");
        assert!(refused(8, &u32::MAX.to_le_bytes()), "an index larger than the limit");
        assert!(refused(12, &[MAX_CATALOGS as u8 + 1]), "too many catalogs");
        // Offsets of the first package's frame inside the index: magic,
        // index length, catalog count, three strings, the document frame,
        // the package count and three more strings.
        let strings = |names: &[&str]| names.iter().map(|name| 2 + name.len()).sum::<usize>();
        let frame = 12 + 1 + strings(&["community", "example/templates", "0123456789abcdef0123456789abcdef01234567"]) + 12 + 2 + strings(&["bat", "Bat", "terminal"]);
        assert!(refused(frame, &u32::MAX.to_le_bytes()), "a frame outside the data");
        assert!(refused(frame + 8, &(MAX_UNPACKED_BYTES + 1).to_le_bytes()), "a frame that unpacks too large");
        assert!(refused(frame + 8, &1u32.to_le_bytes()), "a file outside its package");
        assert!(refused(frame + 12, &(MAX_FILES as u16 + 1).to_le_bytes()), "too many files");
        // Damage anywhere in the data either fails to unpack or (in bytes
        // zstd ignores) still yields exactly the original file.
        let data = 12 + u32::from_le_bytes(good[8..12].try_into().unwrap()) as usize;
        for at in data..good.len() {
            let mut damaged = good.clone();
            damaged[at] ^= 0xff;
            let bundle = Bundle::parse(&damaged).unwrap();
            if let Ok(unpacked) = unpack(&bundle, &bundle.catalog("community").unwrap().packages[0]) {
                assert_eq!(unpacked.get("template.toml"), Some(&b"[templates.bat]\n"[..]), "damage at {at} was accepted");
            }
        }
        // A checksum mismatch is refused too.
        let mut tampered = good.clone();
        tampered[data - 1] ^= 1;
        let bundle = Bundle::parse(&tampered).unwrap();
        let error = unpack(&bundle, &bundle.catalog("community").unwrap().packages[0]).err().unwrap();
        assert!(error.to_string().contains("damaged"), "{error:#}");
    }
}
