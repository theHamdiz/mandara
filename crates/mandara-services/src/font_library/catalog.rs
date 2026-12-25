//! One source's catalogue, compact.
//!
//! A source is compiled into a single file: a small header, fixed-size rows
//! sorted by name, the shared designer and script tables, one string arena,
//! and after those the details of each family (files, hashes, axes).
//!
//! [`Catalog::open`] reads only the part before the details, into one
//! buffer. A [`Family`] borrows from that buffer, so listing, searching and
//! sorting allocate nothing per family. The details stay on disk and are
//! read for one family at a time ([`Catalog::detail`]).

use std::collections::HashMap;
use std::io::{self, Seek as _, Write};
use std::os::unix::fs::FileExt as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// The file format; a file of another version is compiled again.
const MAGIC: &[u8; 8] = b"MFONTS\x00\x01";
/// Hash of everything after it, up to the details.
const HASH: std::ops::Range<usize> = 8..40;
/// Where the header's numbers start.
const COUNTS: usize = HASH.end;
/// Numbers in the header, four bytes each.
const COUNT_FIELDS: usize = 13;
const HEADER: usize = COUNTS + COUNT_FIELDS * U32;
const U32: usize = size_of::<u32>();

/// Bytes of one family's row.
pub const ROW: usize = 28;
/// Bytes of one designer entry (offset, length).
const DESIGNER: usize = 2 * U32;
/// Words of one script set.
const SET_WORDS: usize = 4;
const SET: usize = SET_WORDS * size_of::<u64>();
/// Most scripts one source can name.
pub const MAX_SCRIPTS: usize = SET_WORDS * u64::BITS as usize;
/// Bytes of one script entry (code, name span, sample span).
const SCRIPT: usize = 4 + 4 * U32;
/// Largest head: what a catalogue keeps in memory. Google's whole
/// collection needs an eighth of a megabyte.
const MAX_HEAD: usize = 8 << 20;
/// Largest details entry of one family.
const MAX_DETAIL: usize = 8 << 20;
/// Longest name kept.
const MAX_NAME: usize = 200;

/// An ISO 15924 script code (`Latn`, `Arab`).
pub type Script = [u8; 4];

/// What a family is drawn like, as its source files it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum Category {
    Sans = 1,
    Serif = 1 << 1,
    Display = 1 << 2,
    Handwriting = 1 << 3,
    Monospace = 1 << 4,
}

impl Category {
    pub const ALL: [Category; 5] = [Category::Sans, Category::Serif, Category::Display, Category::Handwriting, Category::Monospace];

    /// The word a command takes and prints, the one Studio's filter shows.
    pub const fn slug(self) -> &'static str {
        match self {
            Category::Sans => "sans",
            Category::Serif => "serif",
            Category::Display => "headlines",
            Category::Handwriting => "handwriting",
            Category::Monospace => "monospace",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.slug().eq_ignore_ascii_case(text))
    }

    /// The category as font indexes spell it (`SANS_SERIF`).
    pub(super) fn from_index(text: &str) -> Option<Self> {
        match text {
            "SANS_SERIF" => Some(Category::Sans),
            "SERIF" => Some(Category::Serif),
            "DISPLAY" => Some(Category::Display),
            "HANDWRITING" => Some(Category::Handwriting),
            "MONOSPACE" => Some(Category::Monospace),
            _ => None,
        }
    }
}

/// Row flags.
const VARIABLE: u8 = 1;
/// The preview style is an italic (the family has no upright one).
const ITALIC_PREVIEW: u8 = 1 << 1;

/// One file of a family.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FontFile {
    pub path: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    pub weight: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<Axis>,
}

/// A variable font's axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    pub tag: String,
    pub min: f32,
    pub max: f32,
}

/// The licence text shipped with a family.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LicenseFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Everything about one family that a list doesn't need.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Detail {
    pub family: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub designer: String,
    /// The licence's short name or SPDX id; empty when the source has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_file: Option<LicenseFile>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub copyright: String,
    /// The project's page.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub homepage: String,
    /// Repository and revision of the files, when not the source's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    /// Languages the family covers.
    #[serde(default)]
    pub languages: u32,
    pub files: Vec<FontFile>,
}

impl Detail {
    /// Total size of the font files.
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Facts about a whole source, stored once.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceMeta {
    pub id: String,
    pub name: String,
    pub homepage: String,
    /// Part of Mandara's own default, not added by the person.
    pub curated: bool,
    /// The revision of the source's fonts.
    pub revision: String,
    /// The revision of the index that listed them (empty for an added one).
    #[serde(default)]
    pub index_revision: String,
    pub repo: String,
    pub rev: String,
    /// File address templates (`{repo}`, `{ref}`, `{path}`), tried in order.
    pub file_urls: Vec<String>,
    /// When it was fetched, in seconds since 1970.
    pub fetched_at: u64,
}

/// Which scripts a family covers, by position in its source's table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScriptSet([u64; SET_WORDS]);

impl ScriptSet {
    pub fn insert(&mut self, i: usize) {
        if let Some(word) = self.0.get_mut(i / u64::BITS as usize) {
            *word |= 1 << (i % u64::BITS as usize);
        }
    }

    pub fn contains(&self, i: usize) -> bool {
        self.0.get(i / u64::BITS as usize).is_some_and(|word| word & (1 << (i % u64::BITS as usize)) != 0)
    }

    pub fn iter(self) -> impl Iterator<Item = usize> {
        (0..MAX_SCRIPTS).filter(move |i| self.contains(*i))
    }
}

/// A family's row, borrowed from the catalogue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Family<'a> {
    pub name: &'a str,
    pub designer: &'a str,
    pub scripts: ScriptSet,
    /// Font files.
    pub files: u16,
    /// Bytes of all font files.
    pub size: u32,
    /// The weight a preview uses.
    pub weight: u16,
    categories: u8,
    flags: u8,
}

impl Family<'_> {
    pub fn is(&self, category: Category) -> bool {
        self.categories & category as u8 != 0
    }

    pub fn categories(&self) -> impl Iterator<Item = Category> {
        let mask = self.categories;
        Category::ALL.into_iter().filter(move |c| mask & *c as u8 != 0)
    }

    pub fn variable(&self) -> bool {
        self.flags & VARIABLE != 0
    }

    /// The preview style is an italic.
    pub fn italic(&self) -> bool {
        self.flags & ITALIC_PREVIEW != 0
    }
}

enum Details {
    File(std::fs::File),
    Memory(Box<[u8]>),
}

/// Header numbers, in file order.
#[derive(Clone, Copy, Default)]
struct Counts {
    head: u32,
    rows: u32,
    designers: u32,
    sets: u32,
    scripts: u32,
    strings: u32,
    meta: (u32, u32),
    files: u32,
}

/// Where each table starts in the head.
#[derive(Clone, Copy, Default)]
struct Tables {
    designers: usize,
    sets: usize,
    scripts: usize,
    strings: usize,
}

/// One source's catalogue: one buffer, plus the open file for details.
pub struct Catalog {
    head: Box<[u8]>,
    counts: Counts,
    at: Tables,
    details: Details,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("font catalogue: {what}"))
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    bytes.get(at..at + U32).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}

fn read_u16(bytes: &[u8], at: usize) -> u16 {
    bytes.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, u16::from_le_bytes)
}

impl Counts {
    fn read(bytes: &[u8]) -> Self {
        let n = |i: usize| read_u32(bytes, COUNTS + i * U32);
        Self { head: n(0), rows: n(1), designers: n(2), sets: n(3), scripts: n(4), strings: n(5), meta: (n(6), n(7)), files: n(8) }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let known = [self.head, self.rows, self.designers, self.sets, self.scripts, self.strings, self.meta.0, self.meta.1, self.files];
        for n in known.into_iter().chain(std::iter::repeat(0)).take(COUNT_FIELDS) {
            out.extend_from_slice(&n.to_le_bytes());
        }
    }

    /// The tables' places, when they fill the head exactly.
    fn tables(&self) -> Option<Tables> {
        let designers = HEADER.checked_add((self.rows as usize).checked_mul(ROW)?)?;
        let sets = designers.checked_add((self.designers as usize).checked_mul(DESIGNER)?)?;
        let scripts = sets.checked_add((self.sets as usize).checked_mul(SET)?)?;
        let strings = scripts.checked_add((self.scripts as usize).checked_mul(SCRIPT)?)?;
        (strings.checked_add(self.strings as usize)? == self.head as usize).then_some(Tables { designers, sets, scripts, strings })
    }
}

impl Catalog {
    /// Opens a compiled catalogue, reading everything but the details.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = std::fs::File::open(path)?;
        let mut header = [0u8; HEADER];
        file.read_exact_at(&mut header, 0)?;
        let head_len = Counts::read(&header).head as usize;
        if &header[..MAGIC.len()] != MAGIC || !(HEADER..=MAX_HEAD).contains(&head_len) {
            return Err(bad("not a catalogue of this version"));
        }
        let mut head = vec![0u8; head_len].into_boxed_slice();
        file.read_exact_at(&mut head, 0)?;
        Self::check(head, Details::File(file))
    }

    /// A catalogue that lives only in memory (`compiled` from [`Builder`]).
    pub fn from_bytes(compiled: &[u8]) -> io::Result<Self> {
        let head_len = Counts::read(compiled).head as usize;
        let (Some(head), Some(details)) = (compiled.get(..head_len), compiled.get(head_len..)) else {
            return Err(bad("cut short"));
        };
        Self::check(head.into(), Details::Memory(details.into()))
    }

    fn check(head: Box<[u8]>, details: Details) -> io::Result<Self> {
        if head.get(..MAGIC.len()) != Some(MAGIC.as_slice()) || head.len() < HEADER {
            return Err(bad("not a catalogue of this version"));
        }
        if Sha256::digest(&head[HASH.end..])[..] != head[HASH] {
            return Err(bad("damaged"));
        }
        let counts = Counts::read(&head);
        let at = counts.tables().ok_or_else(|| bad("damaged"))?;
        std::str::from_utf8(&head[at.strings..]).map_err(|_| bad("damaged text"))?;
        Ok(Self { head, counts, at, details })
    }

    pub fn len(&self) -> usize {
        self.counts.rows as usize
    }

    pub fn is_empty(&self) -> bool {
        self.counts.rows == 0
    }

    /// Font files in all families.
    pub fn files(&self) -> usize {
        self.counts.files as usize
    }

    /// Bytes this catalogue keeps in memory.
    pub fn resident_bytes(&self) -> usize {
        size_of::<Self>()
            + self.head.len()
            + match &self.details {
                Details::File(_) => 0,
                Details::Memory(bytes) => bytes.len(),
            }
    }

    fn text(&self, at: u32, len: usize) -> &str {
        let start = self.at.strings + at as usize;
        self.head.get(start..start + len).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or_default()
    }

    /// Facts about the source.
    pub fn meta(&self) -> SourceMeta {
        serde_json::from_str(self.text(self.counts.meta.0, self.counts.meta.1 as usize)).unwrap_or_default()
    }

    fn row(&self, row: usize) -> Option<&[u8]> {
        (row < self.len()).then(|| HEADER + row * ROW).and_then(|at| self.head.get(at..at + ROW))
    }

    /// The family in `row`, borrowed.
    pub fn family(&self, row: usize) -> Option<Family<'_>> {
        let r = self.row(row)?;
        let designer = self.at.designers + usize::from(read_u16(r, 6)) * DESIGNER;
        Some(Family {
            name: self.text(read_u32(r, 0), usize::from(read_u16(r, 4))),
            designer: self.text(read_u32(&self.head, designer), read_u32(&self.head, designer + U32) as usize),
            scripts: self.set(usize::from(read_u16(r, 8))),
            files: read_u16(r, 10),
            size: read_u32(r, 12),
            weight: read_u16(r, 24),
            categories: r[26],
            flags: r[27],
        })
    }

    fn set(&self, i: usize) -> ScriptSet {
        let at = self.at.sets + i * SET;
        let mut set = ScriptSet::default();
        for (word, bytes) in set.0.iter_mut().zip(self.head.get(at..at + SET).unwrap_or_default().as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        set
    }

    /// The row of the family called `name`, ignoring letter case.
    pub fn find(&self, name: &str) -> Option<usize> {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let mid = low + (high - low) / 2;
            match compare_names(self.family(mid)?.name, name) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    /// Reads the details of the family in `row`.
    pub fn detail(&self, row: usize) -> io::Result<Detail> {
        let r = self.row(row).ok_or_else(|| bad("no such family"))?;
        let (at, len) = (read_u32(r, 16) as usize, read_u32(r, 20) as usize);
        if len > MAX_DETAIL {
            return Err(bad("damaged"));
        }
        match &self.details {
            Details::File(file) => {
                let mut bytes = vec![0u8; len];
                file.read_exact_at(&mut bytes, (self.head.len() + at) as u64)?;
                serde_json::from_slice(&bytes).map_err(io::Error::from)
            }
            Details::Memory(all) => serde_json::from_slice(all.get(at..at + len).ok_or_else(|| bad("cut short"))?).map_err(io::Error::from),
        }
    }

    /// Scripts this source names.
    pub fn scripts(&self) -> usize {
        self.counts.scripts as usize
    }

    /// The code, English name and sample text of script `i`.
    pub fn script(&self, i: usize) -> Option<(Script, &str, &str)> {
        let at = (i < self.scripts()).then(|| self.at.scripts + i * SCRIPT)?;
        let n = |field: usize| read_u32(&self.head, at + 4 + field * U32);
        Some((self.head.get(at..at + 4)?.try_into().ok()?, self.text(n(0), n(1) as usize), self.text(n(2), n(3) as usize)))
    }

    /// The position of `code` in this source's scripts.
    pub fn script_index(&self, code: Script) -> Option<usize> {
        (0..self.scripts()).find(|i| self.script(*i).is_some_and(|(c, ..)| c == code))
    }
}

/// Orders names the way the list shows them: by letters, ignoring case.
pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

/// A family on its way into a [`Builder`].
#[derive(Default)]
pub struct Entry {
    pub detail: Detail,
    pub categories: Vec<Category>,
    pub scripts: Vec<Script>,
}

struct Row {
    name: (u32, u16),
    designer: u16,
    set: u16,
    files: u16,
    size: u32,
    detail: (u32, u32),
    weight: u16,
    categories: u8,
    flags: u8,
}

/// Where a [`Builder`] puts the details, most of a catalogue.
enum Spool {
    Memory(Vec<u8>),
    File(io::BufWriter<std::fs::File>),
}

impl Default for Spool {
    fn default() -> Self {
        Self::Memory(Vec::new())
    }
}

impl Spool {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Memory(all) => all.write_all(bytes),
            Self::File(file) => file.write_all(bytes),
        }
    }

    fn copy_to(self, out: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Memory(all) => out.write_all(&all),
            Self::File(file) => {
                let mut file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
                file.rewind()?;
                io::copy(&mut file, out).map(|_| ())
            }
        }
    }
}

/// Compiles a source, one family at a time.
#[derive(Default)]
pub struct Builder {
    rows: Vec<Row>,
    strings: Vec<u8>,
    designers: Vec<(u32, u32)>,
    designer_ids: HashMap<String, u16>,
    sets: Vec<ScriptSet>,
    set_ids: HashMap<ScriptSet, u16>,
    scripts: Vec<(Script, String, String)>,
    details: Spool,
    details_len: u32,
    /// One family's details on their way there.
    detail: Vec<u8>,
    files: u32,
}

/// The weight CSS picks for "normal" text.
const NORMAL_WEIGHT: u16 = 400;
/// The weight axis.
const WEIGHT_AXIS: &str = "wght";

/// The style a preview shows: upright before italic, then the weight
/// closest to normal.
pub fn preview_style(files: &[FontFile]) -> Option<(u16, bool)> {
    files
        .iter()
        .map(|f| {
            let range = f.axes.iter().find(|a| a.tag == WEIGHT_AXIS).filter(|a| a.min <= a.max);
            (range.map_or(f.weight, |a| f32::from(NORMAL_WEIGHT).clamp(a.min, a.max) as u16), f.italic)
        })
        .min_by_key(|(weight, italic)| (*italic, weight.abs_diff(NORMAL_WEIGHT)))
}

impl Builder {
    /// A builder that keeps the details in `spool`, an empty file, instead
    /// of in memory.
    pub fn spooled(spool: std::fs::File) -> Self {
        Self { details: Spool::File(io::BufWriter::new(spool)), ..Self::default() }
    }

    fn add_text(&mut self, text: &str) -> (u32, u32) {
        let at = self.strings.len() as u32;
        self.strings.extend_from_slice(text.as_bytes());
        (at, text.len() as u32)
    }

    fn script_at(&mut self, code: Script) -> Option<usize> {
        if let Some(i) = self.scripts.iter().position(|(c, ..)| *c == code) {
            return Some(i);
        }
        (self.scripts.len() < MAX_SCRIPTS).then(|| {
            self.scripts.push((code, String::from_utf8_lossy(&code).into_owned(), String::new()));
            self.scripts.len() - 1
        })
    }

    /// Names a script and gives its sample text (either may be empty).
    pub fn describe_script(&mut self, code: Script, name: &str, sample: &str) {
        if let Some(i) = self.script_at(code) {
            if !name.is_empty() {
                self.scripts[i].1 = name.into();
            }
            if !sample.is_empty() {
                self.scripts[i].2 = sample.into();
            }
        }
    }

    /// Families so far.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Adds one family. `false` when it can't be stored (no files, a name
    /// that is empty or too long, or the source is over the format's size).
    pub fn push(&mut self, entry: &Entry) -> io::Result<bool> {
        let d = &entry.detail;
        let Some((weight, italic)) = preview_style(&d.files) else { return Ok(false) };
        if d.family.is_empty() || d.family.len() > MAX_NAME {
            return Ok(false);
        }
        let (Ok(size), Ok(files)) = (u32::try_from(d.size()), u16::try_from(d.files.len())) else { return Ok(false) };
        let designer = match self.designer_ids.get(&d.designer) {
            Some(id) => *id,
            None => {
                let Ok(id) = u16::try_from(self.designers.len()) else { return Ok(false) };
                let span = self.add_text(&d.designer);
                self.designers.push(span);
                self.designer_ids.insert(d.designer.clone(), id);
                id
            }
        };
        let mut set = ScriptSet::default();
        for code in &entry.scripts {
            if let Some(i) = self.script_at(*code) {
                set.insert(i);
            }
        }
        let set = match self.set_ids.get(&set) {
            Some(id) => *id,
            None => {
                let Ok(id) = u16::try_from(self.sets.len()) else { return Ok(false) };
                self.sets.push(set);
                self.set_ids.insert(set, id);
                id
            }
        };
        self.detail.clear();
        serde_json::to_writer(&mut self.detail, d)?;
        let (detail_at, detail_len) = (self.details_len, self.detail.len());
        let Some(end) = u32::try_from(detail_len).ok().filter(|_| detail_len <= MAX_DETAIL).and_then(|len| detail_at.checked_add(len)) else { return Ok(false) };
        self.details.write_all(&self.detail)?;
        self.details_len = end;
        let (name_at, _) = self.add_text(&d.family);
        // Said now rather than after reading the rest.
        if self.strings.len() + (self.rows.len() + 1) * ROW > MAX_HEAD {
            return Err(bad("too many families"));
        }
        let variable = d.files.iter().any(|f| !f.axes.is_empty());
        self.files += u32::from(files);
        self.rows.push(Row {
            name: (name_at, d.family.len() as u16),
            designer,
            set,
            files,
            size,
            detail: (detail_at, detail_len as u32),
            weight,
            categories: entry.categories.iter().fold(0, |mask, c| mask | *c as u8),
            flags: if variable { VARIABLE } else { 0 } | if italic { ITALIC_PREVIEW } else { 0 },
        });
        Ok(true)
    }

    /// The compiled catalogue.
    pub fn finish(self, meta: &SourceMeta) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(meta, &mut out)?;
        Ok(out)
    }

    /// Writes the compiled catalogue to `to`.
    pub fn write(mut self, meta: &SourceMeta, to: &mut impl Write) -> io::Result<()> {
        to.write_all(&self.head(meta)?)?;
        self.details.copy_to(to)
    }

    /// Everything before the details.
    fn head(&mut self, meta: &SourceMeta) -> io::Result<Vec<u8>> {
        let strings = std::mem::take(&mut self.strings);
        let name = |row: &Row| std::str::from_utf8(&strings[row.name.0 as usize..][..usize::from(row.name.1)]).unwrap_or_default();
        let mut rows = std::mem::take(&mut self.rows);
        rows.sort_by(|a, b| compare_names(name(a), name(b)));
        self.strings = strings;
        let meta = self.add_text(&serde_json::to_string(meta)?);
        let scripts: Vec<_> = std::mem::take(&mut self.scripts).into_iter().map(|(code, name, sample)| (code, self.add_text(&name), self.add_text(&sample))).collect();
        let mut counts = Counts {
            head: 0,
            rows: rows.len() as u32,
            designers: self.designers.len() as u32,
            sets: self.sets.len() as u32,
            scripts: scripts.len() as u32,
            strings: self.strings.len() as u32,
            meta,
            files: self.files,
        };
        let head = HEADER + rows.len() * ROW + self.designers.len() * DESIGNER + self.sets.len() * SET + scripts.len() * SCRIPT + self.strings.len();
        if head > MAX_HEAD {
            return Err(bad("too many families"));
        }
        counts.head = head as u32;
        let mut out = Vec::with_capacity(head);
        out.extend_from_slice(MAGIC);
        out.resize(HASH.end, 0);
        counts.write(&mut out);
        for r in &rows {
            out.extend_from_slice(&r.name.0.to_le_bytes());
            for n in [r.name.1, r.designer, r.set, r.files] {
                out.extend_from_slice(&n.to_le_bytes());
            }
            for n in [r.size, r.detail.0, r.detail.1] {
                out.extend_from_slice(&n.to_le_bytes());
            }
            out.extend_from_slice(&r.weight.to_le_bytes());
            out.extend_from_slice(&[r.categories, r.flags]);
        }
        for (at, len) in &self.designers {
            out.extend_from_slice(&at.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        for word in self.sets.iter().flat_map(|s| s.0) {
            out.extend_from_slice(&word.to_le_bytes());
        }
        for (code, name, sample) in &scripts {
            out.extend_from_slice(code);
            for n in [name.0, name.1, sample.0, sample.1] {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
        out.write_all(&self.strings)?;
        debug_assert_eq!(out.len(), head);
        let hash = Sha256::digest(&out[HASH.end..]);
        out[HASH].copy_from_slice(&hash);
        Ok(out)
    }
}
