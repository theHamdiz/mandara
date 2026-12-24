//! Reading a font index: a JSON file that lists families with the address,
//! size and SHA-256 of every font file.
//!
//! The index is read as a stream, one element at a time, straight into a
//! catalogue [`Builder`]; the document is never held whole. Nothing in it is
//! trusted: paths, names, hashes and addresses that don't have the expected
//! shape drop the family that has them.

use std::io::Read;
use std::marker::PhantomData;

use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::catalog::{Axis, Builder, Category, Detail, Entry, FontFile, LicenseFile, MAX_SCRIPTS, Script, SourceMeta};

/// Largest index read, unpacked: four times Google's.
pub const MAX_INDEX: u64 = 24 << 20;
/// Largest single font file.
pub const MAX_FILE: u64 = 256 << 20;
/// Largest licence text.
pub const MAX_LICENSE: u64 = 1 << 20;
/// Most files one family may have.
const MAX_FILES: usize = 2000;
/// Longest text kept from any field.
const MAX_TEXT: usize = 2000;
/// Longest sample text, in characters: a row has room for no more.
const SAMPLE_CHARS: usize = 28;
/// Hex digits of a SHA-256.
const HASH_DIGITS: usize = 64;
/// Most axes, categories and addresses taken from a list of them.
const MAX_SHORT_LIST: usize = 64;
/// Font files Mandara can use.
pub const EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// Hands over the elements of a list, or the entries of a map, one by one.
struct Each<F, T> {
    each: F,
    of: PhantomData<T>,
}

fn each<F: FnMut(T) -> std::io::Result<()>, T>(each: F) -> Each<F, T> {
    Each { each, of: PhantomData }
}

impl<'de, F: FnMut(T) -> std::io::Result<()>, T: Deserialize<'de>> DeserializeSeed<'de> for Each<F, T> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de, F: FnMut(T) -> std::io::Result<()>, T: Deserialize<'de>> Visitor<'de> for Each<F, T> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a list")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
        while let Some(element) = seq.next_element()? {
            (self.each)(element).map_err(serde::de::Error::custom)?;
        }
        Ok(())
    }
}

/// The first `N` elements of a list; the rest is read and let go of.
fn at_most<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(d: D) -> Result<Vec<T>, D::Error> {
    let mut out = Vec::new();
    let keep = each(|element| {
        if out.len() < N {
            out.push(element);
        }
        Ok(())
    });
    keep.deserialize(d)?;
    Ok(out)
}

#[derive(Default, Deserialize)]
struct RawInfo {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default, deserialize_with = "at_most::<_, _, MAX_SHORT_LIST>")]
    file_urls: Vec<String>,
}

#[derive(Deserialize)]
struct RawScript {
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct RawSample {
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct RawAxis {
    tag: String,
    min: f32,
    max: f32,
}

#[derive(Deserialize)]
struct RawFile {
    path: String,
    size: u64,
    sha256: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    weight: Option<f32>,
    #[serde(default, deserialize_with = "at_most::<_, _, MAX_SHORT_LIST>")]
    axes: Vec<RawAxis>,
    /// Files inside an archive, or kept in another repository than their
    /// family, aren't read.
    #[serde(default)]
    archive: Option<IgnoredAny>,
    #[serde(default)]
    repo: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct RawLicense {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct RawFamily {
    family: String,
    #[serde(default)]
    designer: Option<String>,
    #[serde(default, deserialize_with = "at_most::<_, _, MAX_SHORT_LIST>")]
    categories: Vec<String>,
    #[serde(default)]
    languages: Vec<IgnoredAny>,
    #[serde(default, deserialize_with = "at_most::<_, _, MAX_SCRIPTS>")]
    scripts: Vec<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    license_spdx: Option<String>,
    #[serde(default)]
    license_file: Option<RawLicense>,
    #[serde(default)]
    copyright: Option<String>,
    #[serde(default)]
    upstream: Option<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default, rename = "ref")]
    rev: Option<String>,
    /// One more than allowed, so that too many are noticed.
    #[serde(deserialize_with = "at_most::<_, _, { MAX_FILES + 1 }>")]
    files: Vec<RawFile>,
}

/// What an index may point at.
#[derive(Clone, Copy)]
pub struct Rules {
    /// Repositories the files may come from.
    pub repo: fn(&str) -> bool,
}

/// Any well-formed `owner/name`.
pub fn any_repo(repo: &str) -> bool {
    repo.split_once('/').is_some_and(|(owner, name)| [owner, name].iter().all(|part| !part.is_empty() && !part.starts_with('.') && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))))
}

/// A branch, tag or commit: no `..`, nothing an address gives a meaning to.
pub fn valid_rev(rev: &str) -> bool {
    !rev.is_empty() && rev.len() <= HASH_DIGITS * 2 && !rev.contains("..") && rev.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')) && !rev.starts_with('/')
}

/// A plain relative path without a way out of its folder.
pub fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= MAX_TEXT && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..") && !path.chars().any(|c| c.is_control() || c == '\\')
}

pub fn valid_hash(hash: &str) -> bool {
    hash.len() == HASH_DIGITS && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn font_extension(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1;
    EXTENSIONS.into_iter().find(|known| known.eq_ignore_ascii_case(ext))
}

/// `text` trimmed, on one line and of a sane length.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_TEXT));
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if out.len() + word.len() >= MAX_TEXT {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn script(code: &str) -> Option<Script> {
    code.as_bytes().try_into().ok().filter(|c: &Script| c.iter().all(u8::is_ascii_alphabetic))
}

/// A sample cut at a word that fits a row.
fn sample(text: &str) -> String {
    let text = clean(text);
    if text.chars().count() <= SAMPLE_CHARS {
        return text;
    }
    let cut: String = text.chars().take(SAMPLE_CHARS).collect();
    match cut.rsplit_once(' ') {
        Some((words, _)) if !words.is_empty() => words.into(),
        _ => cut,
    }
}

impl RawFamily {
    /// The family, when every part of it is well formed.
    fn into_entry(self, rules: Rules) -> Option<Entry> {
        if self.files.is_empty() || self.files.len() > MAX_FILES {
            return None;
        }
        if self.repo.as_deref().is_some_and(|r| !any_repo(r) || !(rules.repo)(r)) || self.rev.as_deref().is_some_and(|r| !valid_rev(r)) {
            return None;
        }
        let mut files = Vec::with_capacity(self.files.len());
        for f in self.files {
            if f.archive.is_some() || f.repo.is_some() || !valid_path(&f.path) || font_extension(&f.path).is_none() || !valid_hash(&f.sha256) || !(1..=MAX_FILE).contains(&f.size) {
                return None;
            }
            files.push(FontFile {
                path: f.path,
                size: f.size,
                sha256: f.sha256.to_ascii_lowercase(),
                italic: matches!(f.style.as_str(), "italic" | "oblique"),
                weight: f.weight.unwrap_or(400.0).clamp(1.0, 1000.0) as u16,
                axes: f.axes.into_iter().filter(|a| a.tag.len() == 4 && a.tag.is_ascii()).map(|a| Axis { tag: a.tag, min: a.min, max: a.max }).collect(),
            });
        }
        let license_file = self.license_file.filter(|l| valid_path(&l.path) && valid_hash(&l.sha256) && (1..=MAX_LICENSE).contains(&l.size));
        let homepage = self.upstream.unwrap_or_default();
        let name = clean(&self.family);
        Some(Entry {
            detail: Detail {
                family: name,
                designer: clean(&self.designer.unwrap_or_default()),
                license: clean(&self.license_spdx.or(self.license).unwrap_or_default()),
                license_file: license_file.map(|l| LicenseFile { path: l.path, size: l.size, sha256: l.sha256.to_ascii_lowercase() }),
                copyright: clean(&self.copyright.unwrap_or_default()),
                homepage: if homepage.starts_with("https://") { clean(&homepage) } else { String::new() },
                repo: self.repo,
                rev: self.rev,
                languages: self.languages.len() as u32,
                files,
            },
            categories: self.categories.iter().filter_map(|c| Category::from_index(c)).collect(),
            scripts: self.scripts.iter().filter_map(|s| script(s)).collect(),
        })
    }
}

/// What came of reading an index.
pub struct Parsed {
    pub builder: Builder,
    pub meta: SourceMeta,
    /// Families left out because something in them was malformed.
    pub skipped: usize,
}

/// The sample text of each script, by its code.
struct Samples<'a>(&'a mut Builder);

impl<'de> DeserializeSeed<'de> for Samples<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Samples<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sample texts by script")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((code, s)) = map.next_entry::<String, RawSample>()? {
            if let Some(code) = script(&code) {
                self.0.describe_script(code, "", &sample(&s.text));
            }
        }
        Ok(())
    }
}

struct Index(Rules, Builder);

impl<'de> Visitor<'de> for Index {
    type Value = Parsed;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a font index")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Parsed, A::Error> {
        let Self(rules, builder) = self;
        let mut out = Parsed { builder, meta: SourceMeta::default(), skipped: 0 };
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "source" => out.meta.id = clean(&map.next_value::<String>()?),
                "commit" => out.meta.revision = clean(&map.next_value::<Option<String>>()?.unwrap_or_default()),
                "repo" => out.meta.repo = map.next_value::<Option<String>>()?.unwrap_or_default(),
                "ref" => out.meta.rev = map.next_value::<Option<String>>()?.unwrap_or_default(),
                "source_info" => {
                    let info: RawInfo = map.next_value()?;
                    out.meta.name = clean(&info.name.unwrap_or_default());
                    out.meta.homepage = info.homepage.filter(|h| h.starts_with("https://")).map(|h| clean(&h)).unwrap_or_default();
                    out.meta.file_urls = info.file_urls;
                }
                "scripts" => map.next_value_seed(each(|s: RawScript| {
                    if let Some(code) = script(&s.id) {
                        out.builder.describe_script(code, &clean(&s.name), "");
                    }
                    Ok(())
                }))?,
                "samples" => map.next_value_seed(Samples(&mut out.builder))?,
                "families" => map.next_value_seed(each(|raw: RawFamily| {
                    let stored = match raw.into_entry(rules) {
                        Some(entry) => out.builder.push(&entry)?,
                        None => false,
                    };
                    out.skipped += usize::from(!stored);
                    Ok(())
                }))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(out)
    }
}

/// Reads an index from `source` (plain or gzip) into `builder`.
pub fn read(source: impl Read, rules: Rules, builder: Builder) -> Result<Parsed, String> {
    let mut source = std::io::BufReader::new(source);
    let gzip = std::io::BufRead::fill_buf(&mut source).map_err(|e| e.to_string())?.starts_with(b"\x1f\x8b");
    let plain: Box<dyn Read> = if gzip { Box::new(flate2::bufread::GzDecoder::new(source)) } else { Box::new(source) };
    let limited = std::io::BufReader::new(plain.take(MAX_INDEX));
    let mut json = serde_json::Deserializer::from_reader(limited);
    let out = serde::Deserializer::deserialize_map(&mut json, Index(rules, builder)).map_err(|e| e.to_string())?;
    json.end().map_err(|e| e.to_string())?;
    if out.builder.is_empty() {
        return Err(mandara_i18n::t("This index lists no fonts Mandara can use").into());
    }
    Ok(out)
}
