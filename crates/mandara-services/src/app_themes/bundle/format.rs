//! The container of the app-template snapshot built into Mandara. The shell
//! reads it ([`super`]) and `cargo xtask templates sync` writes it (the same
//! source file, included by path), so both always agree on the layout. No
//! dependencies: compression and hashing are left to each side.
//!
//! Layout, little-endian:
//!
//! ```text
//! MAGIC (8 bytes) · index length (u32) · index · data
//! index   = catalog count (u8), then per catalog:
//!           id · repository · commit (strings) · document frame
//!           package count (u16), then per package:
//!             folder · name · category (strings) · frame
//!             file count (u16), then per file:
//!               name (string) · mode (u16) · offset (u32) · length (u32) · SHA-256 (32 bytes)
//! string  = length (u16) · UTF-8 bytes
//! frame   = offset (u32) · length (u32) · unpacked length (u32), offsets into data;
//!           a document frame of length 0 means "no document"
//! ```
//!
//! Each package is one compressed frame holding its files back to back, so
//! listing reads only the index and installing a template unpacks only its
//! own frame. Every count, offset and length is checked against the bytes
//! it points into before anything is returned.

/// The first bytes of a bundle; the last byte is the format version.
pub const MAGIC: [u8; 8] = *b"MDRTPL\0\x01";
/// Bounds of a well-formed bundle, far above the real catalogs.
pub const MAX_INDEX_BYTES: usize = 1 << 20;
pub const MAX_CATALOGS: usize = 8;
pub const MAX_PACKAGES: usize = 512;
pub const MAX_FILES: usize = 256;
/// The most one package may unpack to.
pub const MAX_UNPACKED_BYTES: u32 = 32 << 20;
/// Bytes before the index: the magic and the index length.
const HEADER_BYTES: usize = MAGIC.len() + 4;
/// One file record after its name: mode, offset, length, SHA-256.
const FILE_RECORD_BYTES: usize = 2 + 4 + 4 + 32;

/// A compressed byte range of the data section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub offset: u32,
    pub len: u32,
    pub unpacked: u32,
}

/// One bundled file, located inside its package's unpacked frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileEntry<'a> {
    pub name: &'a str,
    pub mode: u16,
    pub offset: u32,
    pub len: u32,
    pub sha256: [u8; 32],
}

/// A template folder: its files share one frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package<'a> {
    pub folder: &'a str,
    pub name: &'a str,
    pub category: &'a str,
    pub frame: Frame,
    files: &'a [u8],
    file_count: u16,
}

impl<'a> Package<'a> {
    /// The package's files, decoded on demand from the already checked index.
    pub fn files(&self) -> impl Iterator<Item = FileEntry<'a>> + 'a {
        let mut reader = Reader { bytes: self.files, at: 0 };
        (0..self.file_count).map_while(move |_| reader.file().ok())
    }

    pub fn file_count(&self) -> usize {
        usize::from(self.file_count)
    }
}

/// One upstream catalog: where it came from, its shared document (if any)
/// and its packages, sorted by folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog<'a> {
    pub id: &'a str,
    pub repository: &'a str,
    pub commit: &'a str,
    pub document: Option<Frame>,
    pub packages: Vec<Package<'a>>,
}

impl<'a> Catalog<'a> {
    pub fn package(&self, folder: &str) -> Option<&Package<'a>> {
        self.packages
            .binary_search_by(|package| package.folder.cmp(folder))
            .ok()
            .map(|at| &self.packages[at])
    }
}

/// A checked view of a bundle; it borrows the bytes and copies nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle<'a> {
    pub catalogs: Vec<Catalog<'a>>,
    data: &'a [u8],
}

impl<'a> Bundle<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        let header = bytes.get(..HEADER_BYTES).ok_or("the template bundle is truncated")?;
        if header[..MAGIC.len()] != MAGIC {
            return Err("not a template bundle of this version".into());
        }
        let index_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
        if index_len > MAX_INDEX_BYTES {
            return Err("the template bundle's index is too large".into());
        }
        let index = bytes
            .get(HEADER_BYTES..HEADER_BYTES + index_len)
            .ok_or("the template bundle's index is truncated")?;
        let data = &bytes[HEADER_BYTES + index_len..];
        let mut reader = Reader { bytes: index, at: 0 };
        let count = usize::from(reader.u8()?);
        if count > MAX_CATALOGS {
            return Err("the template bundle has too many catalogs".into());
        }
        let mut catalogs = Vec::with_capacity(count);
        for _ in 0..count {
            let id = reader.str()?;
            let repository = reader.str()?;
            let commit = reader.str()?;
            let document = reader.frame(data)?;
            let document = (document.len != 0).then_some(document);
            let packages = usize::from(reader.u16()?);
            if packages > MAX_PACKAGES {
                return Err(format!("catalog {id} has too many packages"));
            }
            let mut list: Vec<Package<'a>> = Vec::with_capacity(packages);
            for _ in 0..packages {
                let folder = reader.str()?;
                let name = reader.str()?;
                let category = reader.str()?;
                let frame = reader.frame(data)?;
                let file_count = reader.u16()?;
                if usize::from(file_count) > MAX_FILES {
                    return Err(format!("{id}/{folder} has too many files"));
                }
                let start = reader.at;
                for _ in 0..file_count {
                    let file = reader.file()?;
                    if u64::from(file.offset) + u64::from(file.len) > u64::from(frame.unpacked) {
                        return Err(format!("{id}/{folder}/{} lies outside its package", file.name));
                    }
                }
                if list.last().is_some_and(|last| last.folder >= folder) {
                    return Err(format!("catalog {id} is not sorted by folder"));
                }
                list.push(Package { folder, name, category, frame, files: &index[start..reader.at], file_count });
            }
            if catalogs.iter().any(|catalog: &Catalog<'_>| catalog.id == id) {
                return Err(format!("catalog {id} appears twice"));
            }
            catalogs.push(Catalog { id, repository, commit, document, packages: list });
        }
        if reader.at != index.len() {
            return Err("the template bundle's index has trailing bytes".into());
        }
        Ok(Self { catalogs, data })
    }

    pub fn catalog(&self, id: &str) -> Option<&Catalog<'a>> {
        self.catalogs.iter().find(|catalog| catalog.id == id)
    }

    /// The compressed bytes of a frame [`Bundle::parse`] already checked.
    pub fn frame(&self, frame: Frame) -> &'a [u8] {
        &self.data[frame.offset as usize..frame.offset as usize + frame.len as usize]
    }
}

/// What `cargo xtask templates sync` writes (and the reader's tests build).
pub struct CatalogSpec<'a> {
    pub id: &'a str,
    pub repository: &'a str,
    pub commit: &'a str,
    pub document: Option<Frame>,
    pub packages: Vec<PackageSpec<'a>>,
}

pub struct PackageSpec<'a> {
    pub folder: &'a str,
    pub name: &'a str,
    pub category: &'a str,
    pub frame: Frame,
    pub files: Vec<FileEntry<'a>>,
}

/// Lay out a bundle from its catalogs and the data their frames point into.
pub fn encode(catalogs: &[CatalogSpec<'_>], data: &[u8]) -> Result<Vec<u8>, String> {
    let mut index = Vec::new();
    index.push(u8::try_from(catalogs.len()).map_err(|_| "too many catalogs")?);
    for catalog in catalogs {
        for text in [catalog.id, catalog.repository, catalog.commit] {
            put_str(&mut index, text)?;
        }
        put_frame(&mut index, catalog.document.unwrap_or_default());
        put_u16(&mut index, catalog.packages.len())?;
        for package in &catalog.packages {
            for text in [package.folder, package.name, package.category] {
                put_str(&mut index, text)?;
            }
            put_frame(&mut index, package.frame);
            put_u16(&mut index, package.files.len())?;
            for file in &package.files {
                put_str(&mut index, file.name)?;
                index.extend_from_slice(&file.mode.to_le_bytes());
                index.extend_from_slice(&file.offset.to_le_bytes());
                index.extend_from_slice(&file.len.to_le_bytes());
                index.extend_from_slice(&file.sha256);
            }
        }
    }
    let mut out = Vec::with_capacity(HEADER_BYTES + index.len() + data.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&u32::try_from(index.len()).map_err(|_| "index too large")?.to_le_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(data);
    // What is written must read back: the same checks as the shell's.
    Bundle::parse(&out)?;
    Ok(out)
}

fn put_u16(out: &mut Vec<u8>, value: usize) -> Result<(), String> {
    out.extend_from_slice(&u16::try_from(value).map_err(|_| "count too large")?.to_le_bytes());
    Ok(())
}

fn put_str(out: &mut Vec<u8>, text: &str) -> Result<(), String> {
    put_u16(out, text.len())?;
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

fn put_frame(out: &mut Vec<u8>, frame: Frame) {
    for value in [frame.offset, frame.len, frame.unpacked] {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(len).ok_or("index offset overflow")?;
        let bytes = self.bytes.get(self.at..end).ok_or("the template bundle's index is truncated")?;
        self.at = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn str(&mut self) -> Result<&'a str, String> {
        let len = usize::from(self.u16()?);
        std::str::from_utf8(self.take(len)?).map_err(|_| "the template bundle has a name that is not UTF-8".into())
    }

    fn frame(&mut self, data: &[u8]) -> Result<Frame, String> {
        let frame = Frame { offset: self.u32()?, len: self.u32()?, unpacked: self.u32()? };
        if u64::from(frame.offset) + u64::from(frame.len) > data.len() as u64 {
            return Err("a template bundle frame lies outside its data".into());
        }
        if frame.unpacked > MAX_UNPACKED_BYTES {
            return Err("a template bundle frame unpacks too large".into());
        }
        Ok(frame)
    }

    fn file(&mut self) -> Result<FileEntry<'a>, String> {
        let name = self.str()?;
        let record = self.take(FILE_RECORD_BYTES)?;
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(&record[10..]);
        Ok(FileEntry {
            name,
            mode: u16::from_le_bytes([record[0], record[1]]),
            offset: u32::from_le_bytes([record[2], record[3], record[4], record[5]]),
            len: u32::from_le_bytes([record[6], record[7], record[8], record[9]]),
            sha256,
        })
    }
}
