//! Searching, filtering and sorting several catalogues at once.
//!
//! The result is a list of [`FamilyRef`]s written into a buffer the caller
//! keeps, so typing in the search box or changing a filter allocates
//! nothing once the buffer has grown to the catalogue's size.

use std::cmp::Ordering;

use super::catalog::{Catalog, Category, Detail, Family, Script, compare_names};

/// Bits of a [`FamilyRef`] that hold the row.
const ROW_BITS: u32 = 24;
const ROW_MASK: u32 = (1 << ROW_BITS) - 1;
/// Most catalogues shown together.
pub const MAX_CATALOGS: usize = 1 << (u32::BITS - ROW_BITS);

/// A family in a [`Library`]: which catalogue, which row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FamilyRef(u32);

impl FamilyRef {
    pub const fn new(catalog: usize, row: usize) -> Self {
        Self(((catalog as u32) << ROW_BITS) | (row as u32 & ROW_MASK))
    }

    /// The reference as a number, and back.
    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn catalog(self) -> usize {
        (self.0 >> ROW_BITS) as usize
    }

    pub const fn row(self) -> usize {
        (self.0 & ROW_MASK) as usize
    }
}

/// A set of families, one bit each.
#[derive(Clone, Debug, Default)]
pub struct FamilySet {
    /// First bit of each catalogue.
    starts: Vec<u32>,
    bits: Vec<u64>,
    count: usize,
}

impl FamilySet {
    /// An empty set with room for every family in `library`.
    pub fn for_library(library: &Library) -> Self {
        let mut starts = Vec::with_capacity(library.catalogs.len());
        let mut total = 0u32;
        for catalog in &library.catalogs {
            starts.push(total);
            total += catalog.len() as u32;
        }
        Self { starts, bits: vec![0; (total as usize).div_ceil(u64::BITS as usize)], count: 0 }
    }

    fn slot(&self, family: FamilyRef) -> Option<(usize, u64)> {
        let bit = *self.starts.get(family.catalog())? as usize + family.row();
        Some((bit / u64::BITS as usize, 1 << (bit % u64::BITS as usize)))
    }

    pub fn contains(&self, family: FamilyRef) -> bool {
        self.slot(family).is_some_and(|(word, bit)| self.bits.get(word).is_some_and(|w| w & bit != 0))
    }

    /// Adds or takes out a family. Whether that changed anything.
    pub fn set(&mut self, family: FamilyRef, on: bool) -> bool {
        let Some((word, bit)) = self.slot(family) else { return false };
        let Some(w) = self.bits.get_mut(word) else { return false };
        if (*w & bit != 0) == on {
            return false;
        }
        *w ^= bit;
        self.count = if on { self.count + 1 } else { self.count - 1 };
        true
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.bits.fill(0);
        self.count = 0;
    }

    /// The members, by catalogue and row.
    pub fn iter(&self) -> impl Iterator<Item = FamilyRef> + '_ {
        self.bits.iter().enumerate().flat_map(move |(i, word)| {
            let mut left = *word;
            std::iter::from_fn(move || {
                (left != 0).then(|| {
                    let bit = left.trailing_zeros();
                    left &= left - 1;
                    i as u32 * u64::BITS + bit
                })
            })
            .map(|bit| {
                let catalog = self.starts.partition_point(|start| *start <= bit) - 1;
                FamilyRef::new(catalog, (bit - self.starts[catalog]) as usize)
            })
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    /// Most font files first.
    Styles,
    /// Smallest download first.
    Size,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::Name, Sort::Styles, Sort::Size];

    pub const fn slug(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Styles => "styles",
            Sort::Size => "size",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.slug().eq_ignore_ascii_case(text))
    }
}

/// What the list is narrowed to. Everything borrowed or copied.
#[derive(Clone, Copy, Debug, Default)]
pub struct Filter<'a> {
    /// Words that must all be in the family's or designer's name.
    pub text: &'a str,
    pub category: Option<Category>,
    pub script: Option<Script>,
    /// Only variable fonts.
    pub variable: bool,
    /// Only families in this set (the installed ones).
    pub only: Option<&'a FamilySet>,
}

/// The catalogues shown together.
#[derive(Default)]
pub struct Library {
    catalogs: Vec<Catalog>,
}

/// Letters of `text` as the search compares them: lower case, without the
/// separators people leave out ("opensans", "ibm-plex").
fn letters(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).flat_map(char::to_lowercase)
}

/// Whether `part` appears in `text`, ignoring case and separators.
fn contains(text: &str, part: &str) -> bool {
    let starts_here = |rest: &str| {
        let mut have = letters(rest);
        letters(part).all(|c| have.next() == Some(c))
    };
    starts_here(text) || text.char_indices().any(|(i, _)| starts_here(&text[i..]))
}

/// Whether two names mean the same family.
pub fn same_family(a: &str, b: &str) -> bool {
    compare_names(a, b).is_eq()
}

/// Whether `text` begins with `part`, ignoring case and separators.
fn begins(text: &str, part: &str) -> bool {
    let mut have = letters(text);
    letters(part).all(|c| have.next() == Some(c))
}

impl Library {
    /// Catalogues past [`MAX_CATALOGS`] are left out.
    pub fn new(mut catalogs: Vec<Catalog>) -> Self {
        catalogs.truncate(MAX_CATALOGS);
        Self { catalogs }
    }

    /// Adds a catalogue after the others, unless there are too many.
    pub fn add(&mut self, catalog: Catalog) {
        if self.catalogs.len() < MAX_CATALOGS {
            self.catalogs.push(catalog);
        }
    }

    pub fn catalogs(&self) -> &[Catalog] {
        &self.catalogs
    }

    /// Families in all catalogues.
    pub fn len(&self) -> usize {
        self.catalogs.iter().map(Catalog::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.catalogs.iter().all(Catalog::is_empty)
    }

    pub fn resident_bytes(&self) -> usize {
        self.catalogs.iter().map(Catalog::resident_bytes).sum()
    }

    pub fn family(&self, family: FamilyRef) -> Option<Family<'_>> {
        self.catalogs.get(family.catalog())?.family(family.row())
    }

    pub fn detail(&self, family: FamilyRef) -> std::io::Result<Detail> {
        self.catalogs.get(family.catalog()).ok_or(std::io::ErrorKind::NotFound)?.detail(family.row())
    }

    /// The first family with this name, ignoring letter case.
    pub fn find(&self, name: &str) -> Option<FamilyRef> {
        self.catalogs.iter().enumerate().find_map(|(i, c)| c.find(name).map(|row| FamilyRef::new(i, row)))
    }

    /// Scripts any catalogue names: code, English name and how many
    /// families cover it, most common first.
    pub fn scripts(&self) -> Vec<(Script, String, usize)> {
        let mut out: Vec<(Script, String, usize)> = Vec::new();
        for catalog in &self.catalogs {
            let mut counts = vec![0usize; catalog.scripts()];
            for family in (0..catalog.len()).filter_map(|row| catalog.family(row)) {
                for (i, count) in counts.iter_mut().enumerate() {
                    *count += usize::from(family.scripts.contains(i));
                }
            }
            for (i, count) in counts.into_iter().enumerate().filter(|(_, n)| *n > 0) {
                let Some((code, name, _)) = catalog.script(i) else { continue };
                match out.iter_mut().find(|(c, ..)| *c == code) {
                    Some(known) => known.2 += count,
                    None => out.push((code, name.into(), count)),
                }
            }
        }
        out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        out
    }

    /// Writes the families `filter` keeps into `out`, in `sort` order.
    pub fn select(&self, filter: &Filter<'_>, sort: Sort, out: &mut Vec<FamilyRef>) {
        out.clear();
        for (i, catalog) in self.catalogs.iter().enumerate() {
            let script = match filter.script {
                Some(code) => match catalog.script_index(code) {
                    Some(at) => Some(at),
                    None => continue,
                },
                None => None,
            };
            for (row, family) in (0..catalog.len()).filter_map(|row| Some((row, catalog.family(row)?))) {
                let id = FamilyRef::new(i, row);
                let kept = script.is_none_or(|s| family.scripts.contains(s))
                    && filter.category.is_none_or(|c| family.is(c))
                    && (!filter.variable || family.variable())
                    && filter.only.is_none_or(|set| set.contains(id))
                    && filter.text.split_whitespace().all(|word| contains(family.name, word) || contains(family.designer, word));
                if kept {
                    out.push(id);
                }
            }
        }
        let query = filter.text.trim();
        out.sort_unstable_by(|a, b| {
            // Rows are in name order already.
            if query.is_empty() && sort == Sort::Name && a.catalog() == b.catalog() {
                return a.cmp(b);
            }
            let (Some(x), Some(y)) = (self.family(*a), self.family(*b)) else { return Ordering::Equal };
            // What was typed is most likely the start of the name.
            let typed = if query.is_empty() { Ordering::Equal } else { begins(y.name, query).cmp(&begins(x.name, query)) };
            typed
                .then_with(|| match sort {
                    Sort::Name => Ordering::Equal,
                    Sort::Styles => y.files.cmp(&x.files),
                    Sort::Size => x.size.cmp(&y.size),
                })
                .then_with(|| compare_names(x.name, y.name))
                .then_with(|| a.cmp(b))
        });
    }

    /// What a preview of `family` spells: a sample in `wanted`, in Arabic
    /// for a family that has it, its own name when it can, else a sample in
    /// the first script it covers.
    pub fn sample(&self, family: FamilyRef, wanted: Option<Script>) -> Option<&str> {
        let catalog = self.catalogs.get(family.catalog())?;
        let row = catalog.family(family.row())?;
        let sample = |code: Script| {
            let i = catalog.script_index(code)?;
            row.scripts.contains(i).then(|| catalog.script(i))?.map(|(_, _, text)| text).filter(|t| !t.is_empty())
        };
        const LATIN: Script = *b"Latn";
        const ARABIC: Script = *b"Arab";
        if let Some(code) = Some(wanted.unwrap_or(ARABIC)).filter(|code| *code != LATIN)
            && let Some(text) = sample(code)
        {
            return Some(text);
        }
        if catalog.script_index(LATIN).is_some_and(|i| row.scripts.contains(i)) || row.scripts.iter().next().is_none() {
            return Some(row.name);
        }
        row.scripts.iter().filter_map(|i| catalog.script(i)).map(|(_, _, text)| text).find(|t| !t.is_empty()).or(Some(row.name))
    }
}
