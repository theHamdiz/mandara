//! A skwir update by patches (skwir's `docs/update-patches.md`, version 1):
//! the new copy made whole in a new folder from the installed copy and a
//! *set*, a plain tar whose first member is `set.json` and whose other
//! members are zstd-compressed patches (bidiff) or files.
//!
//! Everything streams: the set is indexed once (member name → offset and
//! size) and each member is read in place by seeking, the installed files
//! are read in fixed chunks, and every file written is hashed on the way.
//! skwir's program alone is ~185 MB, so nothing is ever held whole.
//!
//! What is refused, as the format says: paths that aren't relative plain
//! names, entries not directly below a folder the set made before them,
//! links that are absolute, climb above the copy's top or have a `..`
//! after a name, modes above `777`, malformed SHA-256s, kinds and sources
//! this reader doesn't know, duplicate members, non-regular members, and
//! old files that are missing, reached through a link or not the release's.
//! Any refusal is an `Err`; the caller removes `out` and takes the tarball.

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufReader, Read, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::Path;

use rustix::fs::{FileType, Mode, OFlags, openat};
use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use sha2::{Digest as _, Sha256};

use super::Limits;

/// The set's first member.
pub const SET_JSON: &str = "set.json";
/// The set format this reader knows.
const SCHEMA: u32 = 1;
/// Largest `set.json` read (skwir 0.9.3's ~2,000 entries are ~400 KB).
const MAX_SET_JSON: u64 = 4 << 20;
/// Every read and write goes through one buffer of this size.
const CHUNK: usize = 64 << 10;
/// Largest zstd window a member may ask for. Members are level 19 (an
/// 8 MiB window at most); ruzstd's own default would allow 128 MiB.
const MAX_WINDOW: u64 = 32 << 20;
/// Progress is reported at most once per this many bytes (and per file).
const PROGRESS_STEP: u64 = 1 << 20;
/// Folders while they're filled; each gets its own mode at the end.
const BUILDING_DIR_MODE: u32 = 0o700;
/// Highest permission bits accepted (no setuid, setgid or sticky bit).
const MAX_MODE: u32 = 0o777;
/// A SHA-256 in bytes.
type Sha = [u8; 32];

/// What the caller expects the set to be (from the signed `update.json`).
pub struct Expect<'a> {
    /// `skwir`.
    pub name: &'a str,
    /// `linux-x86_64`.
    pub target: &'a str,
    /// The installed version.
    pub from: &'a str,
    /// The version being installed.
    pub to: &'a str,
    /// Files the caller removes from every copy (skwir's update channel):
    /// not made, so the installed copy needn't hold them.
    pub skip: &'a [&'a str],
}

/// Builds the new copy at `out` (which must not exist yet; it is created)
/// from the installed copy `installed` and the set file `set`. On any
/// failure returns a short English message and leaves `out` for the caller
/// to remove (its folders stay writable by their owner until the very end,
/// so it can be). Never writes to `installed`.
///
/// Bounds: at most `limits.entries` entries (and one member more, for
/// `set.json`), at most `limits.bytes` written in all. `progress(done,
/// total)` reports bytes written of the sum of the files' sizes. The new
/// copy is put on disk with one `syncfs` of `out`'s filesystem before this
/// returns `Ok`.
pub fn apply(installed: &Path, set: &Path, out: &Path, expect: &Expect<'_>, limits: &Limits, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let set_file = File::open(set).map_err(|e| format!("{}: {e}", set.display()))?;
    let mut members = index(&set_file, limits)?;
    let set_json = members.remove(SET_JSON).ok_or("the patch set has no set.json")?;
    let entries = read_set_json(&set_file, set_json, expect, limits)?;
    let entries = entries.into_iter().filter(|e| !(matches!(e.kind, Kind::File) && expect.skip.contains(&e.path.as_str()))).collect();
    let steps = plan(entries, &members, limits)?;
    drop(members);
    check_tree(&steps)?;
    let total = steps.iter().map(|s| if let Step::File { size, .. } = s { *size } else { 0 }).fold(0u64, u64::saturating_add);
    if total > limits.bytes {
        return Err("the patch set makes more than Mandara accepts".into());
    }
    build(installed, &set_file, out, &steps, Tally::new(total, progress))
}

/// One member of the set: where its data starts in the file, and its size.
#[derive(Clone, Copy, Debug)]
struct Member {
    offset: u64,
    size: u64,
}

/// Indexes the set's members by name, reading no data. The first must be
/// `set.json`; a name twice, a member that isn't a regular file, or more
/// members than `limits` allows refuses the set.
fn index(set: &File, limits: &Limits) -> Result<HashMap<String, Member>, String> {
    let mut archive = tar::Archive::new(set);
    let mut members: HashMap<String, Member> = HashMap::new();
    let max = limits.entries.saturating_add(1);
    for entry in archive.entries_with_seek().map_err(|e| format!("the patch set: {e}"))? {
        let entry = entry.map_err(|e| format!("the patch set: {e}"))?;
        let kind = entry.header().entry_type();
        if kind == tar::EntryType::XGlobalHeader {
            continue;
        }
        if members.len() >= max {
            return Err("the patch set has more members than Mandara accepts".into());
        }
        let name = std::str::from_utf8(&entry.path_bytes()).map_err(|_| "the patch set has a member whose name isn't UTF-8".to_string())?.to_owned();
        if !matches!(kind, tar::EntryType::Regular | tar::EntryType::Continuous) {
            return Err(format!("the patch set's member {name} isn't a file"));
        }
        if members.is_empty() && name != SET_JSON {
            return Err("the patch set doesn't start with set.json".into());
        }
        let member = Member { offset: entry.raw_file_position(), size: entry.size() };
        if members.insert(name, member).is_some() {
            return Err("the patch set names a member twice".into());
        }
    }
    Ok(members)
}

/// The member's data, read in place.
fn member_reader(set: &File, m: Member) -> io::Result<BufReader<io::Take<&File>>> {
    let mut file = set;
    file.seek(SeekFrom::Start(m.offset))?;
    Ok(BufReader::with_capacity(CHUNK, file.take(m.size)))
}

/// `set.json`'s header and its entry count, read first: the schema is
/// checked before any entry is, and the entries are counted without
/// keeping them.
#[derive(Deserialize)]
struct Head {
    schema: u32,
    entries: Option<Count>,
}

/// `set.json`'s schema alone (when [`Head`] doesn't parse).
#[derive(Deserialize)]
struct Schema {
    schema: u32,
}

/// The number of elements of a list, none kept.
struct Count(usize);

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Counter;
        impl<'de> Visitor<'de> for Counter {
            type Value = Count;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Count, A::Error> {
                let mut n = 0usize;
                while seq.next_element::<IgnoredAny>()?.is_some() {
                    n = n.saturating_add(1);
                }
                Ok(Count(n))
            }
        }
        d.deserialize_seq(Counter)
    }
}

/// `set.json`. Fields it doesn't know are passed over.
#[derive(Deserialize)]
struct SetJson {
    name: String,
    target: String,
    from: String,
    to: String,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    kind: Kind,
    path: String,
    mode: Option<String>,
    target: Option<String>,
    size: Option<u64>,
    sha256: Option<String>,
    source: Option<Source>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Dir,
    Link,
    File,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
struct Source {
    how: How,
    from: Option<String>,
    from_sha256: Option<String>,
    data: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum How {
    Same,
    Patch,
    Whole,
    #[serde(other)]
    Unknown,
}

/// Reads and checks `set.json`: schema 1, the expected name, target and
/// versions, at most `limits.entries` entries.
fn read_set_json(set: &File, m: Member, expect: &Expect<'_>, limits: &Limits) -> Result<Vec<Entry>, String> {
    if m.size > MAX_SET_JSON {
        return Err("the patch set's set.json is larger than Mandara accepts".into());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(m.size).unwrap_or(0));
    member_reader(set, m).and_then(|mut r| r.read_to_end(&mut bytes)).map_err(|e| format!("the patch set's set.json: {e}"))?;
    let unknown_schema = |schema: u32| format!("the patch set's schema {schema} isn't one Mandara reads");
    let head: Head = serde_json::from_slice(&bytes).map_err(|e| {
        // Another schema may shape its entries differently: say so first.
        match serde_json::from_slice::<Schema>(&bytes) {
            Ok(Schema { schema }) if schema != SCHEMA => unknown_schema(schema),
            _ => format!("the patch set's set.json: {e}"),
        }
    })?;
    if head.schema != SCHEMA {
        return Err(unknown_schema(head.schema));
    }
    if head.entries.is_some_and(|n| n.0 > limits.entries) {
        return Err("the patch set has more entries than Mandara accepts".into());
    }
    let parsed: SetJson = serde_json::from_slice(&bytes).map_err(|e| format!("the patch set's set.json: {e}"))?;
    drop(bytes);
    for (field, got, want) in [("name", &parsed.name, expect.name), ("target", &parsed.target, expect.target), ("from", &parsed.from, expect.from), ("to", &parsed.to, expect.to)] {
        if got != want {
            return Err(format!("the patch set's {field} is {got:?}, not {want:?}"));
        }
    }
    Ok(parsed.entries)
}

/// One checked entry.
enum Step {
    Dir { path: String, mode: u32 },
    Link { path: String, target: String },
    File { path: String, mode: u32, size: u64, sha256: Sha, from: Origin },
}

impl Step {
    fn path(&self) -> &str {
        match self {
            Step::Dir { path, .. } | Step::Link { path, .. } | Step::File { path, .. } => path,
        }
    }
}

/// Where a file's bytes come from.
enum Origin {
    Same { old: String, old_sha256: Sha },
    Patch { old: String, old_sha256: Sha, data: Member },
    Whole { data: Member },
}

/// Checks every entry on its own (paths, modes, hashes, kinds, sources and
/// their members) and turns it into a [`Step`].
fn plan(entries: Vec<Entry>, members: &HashMap<String, Member>, limits: &Limits) -> Result<Vec<Step>, String> {
    if entries.len() > limits.entries {
        return Err("the patch set has more entries than Mandara accepts".into());
    }
    let member = |name: Option<String>, path: &str| -> Result<Member, String> {
        let name = name.ok_or_else(|| format!("the patch set doesn't say where {path} comes from"))?;
        members.get(&name).copied().ok_or_else(|| format!("the patch set has no member {name}"))
    };
    let mut steps = Vec::with_capacity(entries.len());
    for e in entries {
        let path = e.path;
        if !plain_path(&path) {
            return Err(format!("the patch set names a path Mandara doesn't write ({path:?})"));
        }
        let step = match e.kind {
            Kind::Unknown => return Err(format!("the patch set has an entry of a kind Mandara doesn't know ({path})")),
            Kind::Dir => Step::Dir { mode: parse_mode(e.mode.as_deref(), &path)?, path },
            Kind::Link => {
                let target = e.target.ok_or_else(|| format!("the patch set's link {path} has no target"))?;
                if !link_stays_inside(&path, &target) {
                    return Err(format!("the patch set's link {path} leads out of the copy ({target:?})"));
                }
                Step::Link { path, target }
            }
            Kind::File => {
                let mode = parse_mode(e.mode.as_deref(), &path)?;
                let size = e.size.ok_or_else(|| format!("the patch set doesn't give {path}'s size"))?;
                let sha256 = want_sha256(e.sha256.as_deref(), &path)?;
                let Source { how, from, from_sha256, data } = e.source.ok_or_else(|| format!("the patch set doesn't say where {path} comes from"))?;
                let old = || -> Result<(String, Sha), String> {
                    let from = from.ok_or_else(|| format!("the patch set doesn't say which old file {path} comes from"))?;
                    if !plain_path(&from) {
                        return Err(format!("the patch set names a path Mandara doesn't read ({from:?})"));
                    }
                    let sha = from_sha256.as_deref().and_then(parse_sha256).ok_or_else(|| format!("the patch set gives the old file of {path} a malformed SHA-256"))?;
                    Ok((from, sha))
                };
                let from = match how {
                    How::Unknown => return Err(format!("the patch set makes {path} in a way Mandara doesn't know")),
                    How::Same => {
                        let (old, old_sha256) = old()?;
                        Origin::Same { old, old_sha256 }
                    }
                    How::Patch => {
                        let (old, old_sha256) = old()?;
                        Origin::Patch { old, old_sha256, data: member(data, &path)? }
                    }
                    How::Whole => Origin::Whole { data: member(data, &path)? },
                };
                Step::File { path, mode, size, sha256, from }
            }
        };
        steps.push(step);
    }
    Ok(steps)
}

/// Checks the entries together: each directly below a folder made before
/// it (or at the top), none named twice.
fn check_tree(steps: &[Step]) -> Result<(), String> {
    let mut made: HashMap<&str, bool> = HashMap::with_capacity(steps.len());
    for step in steps {
        let path = step.path();
        if let Some((parent, _)) = path.rsplit_once('/')
            && made.get(parent) != Some(&true)
        {
            return Err(format!("the patch set puts {path} below something that isn't a folder it made"));
        }
        if made.insert(path, matches!(step, Step::Dir { .. })).is_some() {
            return Err(format!("the patch set names {path} twice"));
        }
    }
    Ok(())
}

/// A relative path of plain names: no leading `/`, no `.`, `..` or empty
/// name, no `\` or NUL.
fn plain_path(path: &str) -> bool {
    !path.is_empty() && !path.contains(['\\', '\0']) && path.split('/').all(|name| !matches!(name, "" | "." | ".."))
}

/// A link at `path` to `target` stays inside the copy: relative, never
/// climbing above the copy's top, and no `..` after a name (that name may
/// itself be a link, followed before the climb).
fn link_stays_inside(path: &str, target: &str) -> bool {
    if target.is_empty() || target.starts_with('/') || target.contains('\0') {
        return false;
    }
    // The link's folder, counted in names below the copy's top.
    let mut depth = path.matches('/').count();
    let mut named = false;
    for name in target.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                if named || depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => named = true,
        }
    }
    true
}

/// An octal mode of at most `777`.
fn parse_mode(text: Option<&str>, path: &str) -> Result<u32, String> {
    let text = text.ok_or_else(|| format!("the patch set doesn't give {path}'s mode"))?;
    let mode = (!text.is_empty() && text.len() <= 4 && text.bytes().all(|b| matches!(b, b'0'..=b'7'))).then(|| u32::from_str_radix(text, 8).ok()).flatten();
    match mode {
        Some(m) if m <= MAX_MODE => Ok(m),
        _ => Err(format!("the patch set gives {path} a mode Mandara doesn't write ({text:?})")),
    }
}

/// A SHA-256 of 64 lowercase hex digits, as bytes.
fn parse_sha256(text: &str) -> Option<Sha> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    let (pairs, _) = digits.as_chunks::<2>();
    for (byte, [hi, lo]) in out.iter_mut().zip(pairs) {
        *byte = (nibble(*hi)? << 4) | nibble(*lo)?;
    }
    Some(out)
}

fn want_sha256(text: Option<&str>, path: &str) -> Result<Sha, String> {
    text.and_then(parse_sha256).ok_or_else(|| format!("the patch set gives {path} a malformed SHA-256"))
}

/// Progress, in bytes written, coalesced.
struct Tally<'a> {
    done: u64,
    total: u64,
    reported: u64,
    report: &'a dyn Fn(u64, u64),
}

impl<'a> Tally<'a> {
    fn new(total: u64, report: &'a dyn Fn(u64, u64)) -> Self {
        Tally { done: 0, total, reported: 0, report }
    }

    fn add(&mut self, n: u64) {
        self.done = self.done.saturating_add(n);
        if self.done.saturating_sub(self.reported) >= PROGRESS_STEP {
            self.flush();
        }
    }

    fn flush(&mut self) {
        self.reported = self.done;
        (self.report)(self.done, self.total);
    }
}

/// Makes the new copy: folders, links and files in the set's order, then
/// each folder's mode (deepest first), then one `syncfs`.
fn build(installed: &Path, set: &File, out: &Path, steps: &[Step], mut tally: Tally<'_>) -> Result<(), String> {
    fs::create_dir(out).map_err(|e| format!("{}: {e}", out.display()))?;
    tally.flush();
    let mut buf = vec![0u8; CHUNK];
    for step in steps {
        let dest = out.join(step.path());
        match step {
            Step::Dir { .. } => DirBuilder::new().mode(BUILDING_DIR_MODE).create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?,
            Step::Link { target, .. } => std::os::unix::fs::symlink(target, &dest).map_err(|e| format!("{}: {e}", dest.display()))?,
            Step::File { path, mode, size, sha256, from } => {
                write_file(installed, set, &dest, path, *size, sha256, from, &mut buf, &mut tally)?;
                fs::set_permissions(&dest, fs::Permissions::from_mode(*mode)).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
        }
    }
    drop(buf);
    // Children come after their folder in the set, so in reverse every
    // folder's contents are done before it is closed.
    for step in steps.iter().rev() {
        if let Step::Dir { path, mode } = step {
            let dest = out.join(path);
            fs::set_permissions(&dest, fs::Permissions::from_mode(*mode)).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
    }
    super::sync_filesystem(out).map_err(|e| format!("{}: {e}", out.display()))?;
    tally.flush();
    Ok(())
}

/// Writes one file of the new copy at `dest` (which must not exist) from
/// its source, checking its size and SHA-256 (and the old file's).
fn write_file(installed: &Path, set: &File, dest: &Path, path: &str, size: u64, sha256: &Sha, from: &Origin, buf: &mut [u8], tally: &mut Tally<'_>) -> Result<(), String> {
    let mut file = File::create_new(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let written = match from {
        Origin::Same { old, old_sha256 } => {
            let mut old_file = open_old(installed, old)?;
            let got = copy(&mut old_file, &mut file, size, buf, tally).map_err(|e| format!("{path}: {e}"))?;
            if got != *old_sha256 {
                return Err(format!("the installed {old} isn't the one the patch set needs"));
            }
            got
        }
        Origin::Patch { old, old_sha256, data } => {
            let mut old_file = open_old(installed, old)?;
            if hash(&mut old_file, buf).map_err(|e| format!("{old}: {e}"))? != *old_sha256 {
                return Err(format!("the installed {old} isn't the one the patch set needs"));
            }
            old_file.seek(SeekFrom::Start(0)).map_err(|e| format!("{old}: {e}"))?;
            let member = member_reader(set, *data).map_err(|e| format!("{path}: {e}"))?;
            let decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(member, MAX_WINDOW).map_err(|e| format!("{path}'s patch: {e}"))?;
            let mut patched = bipatch::Reader::new(decoder, old_file).map_err(|e| format!("{path}'s patch: {e}"))?;
            copy(&mut patched, &mut file, size, buf, tally).map_err(|e| format!("{path}: {e}"))?
        }
        Origin::Whole { data } => {
            let member = member_reader(set, *data).map_err(|e| format!("{path}: {e}"))?;
            let mut decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(member, MAX_WINDOW).map_err(|e| format!("{path}'s data: {e}"))?;
            copy(&mut decoder, &mut file, size, buf, tally).map_err(|e| format!("{path}: {e}"))?
        }
    };
    if written != *sha256 {
        return Err(format!("{path} doesn't match the patch set's SHA-256"));
    }
    Ok(())
}

/// Copies `src` to `dest` through `buf`, hashing it: exactly `size` bytes
/// or an error (a hostile source can't write more). Returns the SHA-256.
fn copy(src: &mut impl Read, dest: &mut File, size: u64, buf: &mut [u8], tally: &mut Tally<'_>) -> io::Result<Sha> {
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    loop {
        let n = match src.read(buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let chunk = buf.get(..n).ok_or_else(|| io::Error::other("read past its buffer"))?;
        written = written.saturating_add(n as u64);
        if written > size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "larger than the patch set says"));
        }
        hasher.update(chunk);
        dest.write_all(chunk)?;
        tally.add(n as u64);
    }
    if written != size {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "smaller than the patch set says"));
    }
    Ok(hasher.finalize().into())
}

/// SHA-256 of what `src` reads, through `buf`.
fn hash(src: &mut impl Read, buf: &mut [u8]) -> io::Result<Sha> {
    let mut hasher = Sha256::new();
    loop {
        let n = match src.read(buf) {
            Ok(0) => return Ok(hasher.finalize().into()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(buf.get(..n).ok_or_else(|| io::Error::other("read past its buffer"))?);
    }
}

/// Opens the installed copy's file `rel` (a [`plain_path`]) for reading:
/// every folder on the way and the file itself opened without following a
/// link, and the file a regular one.
fn open_old(installed: &Path, rel: &str) -> Result<File, String> {
    let missing = |e: rustix::io::Errno| format!("the installed {rel} is missing or reached through a link ({e})");
    let mut dir = rustix::fs::open(installed, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(|e| format!("{}: {e}", installed.display()))?;
    let (folders, name) = rel.rsplit_once('/').map_or((None, rel), |(f, n)| (Some(f), n));
    for folder in folders.into_iter().flat_map(|f| f.split('/')) {
        dir = openat(&dir, folder, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map_err(missing)?;
    }
    let fd = openat(&dir, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).map_err(missing)?;
    let stat = rustix::fs::fstat(&fd).map_err(missing)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(format!("the installed {rel} isn't a file"));
    }
    Ok(File::from(fd))
}

#[cfg(test)]
mod tests {
    //! Sets made here as skwir's release makes them (bidiff + zstd level 19
    //! through mandara-delta's `create` feature), applied to copies in
    //! temporary folders.

    use std::collections::BTreeMap;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use mandara_delta::create::{compress, diff};
    use mandara_delta::sha256_hex;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use super::*;

    const LIMITS: Limits = super::super::LIMITS;

    fn expect() -> Expect<'static> {
        Expect { name: "skwir", target: "linux-x86_64", from: "0.9.3", to: "0.10.0", skip: &[] }
    }

    /// Deterministic bytes that compress and diff like a program.
    fn program(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..len)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                if i % 7 == 0 { (x >> 32) as u8 } else { (i / 64) as u8 }
            })
            .collect()
    }

    /// The new program: the old one with a few edits and growth.
    fn edited(old: &[u8]) -> Vec<u8> {
        let mut new = old.to_vec();
        for i in (0..new.len()).step_by(4099) {
            new[i] = new[i].wrapping_add(3);
        }
        new.extend_from_slice(b"skwir 0.10.0");
        new
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// The set file: `set.json` first, then `members`, as a plain tar.
    fn set_tar(path: &Path, set: &Value, members: &[(String, Vec<u8>)]) {
        let mut b = tar::Builder::new(File::create(path).unwrap());
        let mut add = |name: &str, data: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            b.append_data(&mut h, name, data).unwrap();
        };
        add(SET_JSON, &serde_json::to_vec(set).unwrap());
        for (name, data) in members {
            add(name, data);
        }
        b.into_inner().unwrap().sync_all().unwrap();
    }

    /// Every entry below `root`: kind, mode and content (or target).
    fn snapshot(root: &Path) -> BTreeMap<String, String> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path.strip_prefix(root).unwrap().to_str().unwrap().to_owned();
                let meta = fs::symlink_metadata(&path).unwrap();
                let mode = meta.permissions().mode() & 0o7777;
                if meta.is_symlink() {
                    out.insert(rel, format!("link {}", fs::read_link(&path).unwrap().display()));
                } else if meta.is_dir() {
                    out.insert(rel, format!("dir {mode:o}"));
                    walk(root, &path, out);
                } else {
                    out.insert(rel, format!("file {mode:o} {}", sha256_hex(&fs::read(&path).unwrap())));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    /// Makes every folder below `root` writable again, so the temporary
    /// folder can be removed (a `555` folder holds its files otherwise).
    fn unlock(root: &Path) {
        if !root.exists() {
            return;
        }
        let _ = fs::set_permissions(root, fs::Permissions::from_mode(0o755));
        for entry in fs::read_dir(root).unwrap().flatten() {
            let path = entry.path();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                unlock(&path);
            }
        }
    }

    fn file(path: &str, mode: &str, bytes: &[u8], source: Value) -> Value {
        json!({ "kind": "file", "path": path, "mode": mode, "size": bytes.len(), "sha256": sha256_hex(bytes), "source": source })
    }

    fn set_json(entries: Vec<Value>) -> Value {
        json!({ "schema": 1, "name": "skwir", "target": "linux-x86_64", "from": "0.9.3", "to": "0.10.0", "created": "ignored", "entries": entries })
    }

    #[test]
    fn a_set_makes_the_new_copy_byte_for_byte() {
        let tmp = TempDir::new().unwrap();
        let installed = tmp.path().join("installed");
        let old_program = program(300 << 10, 7);
        let new_program = edited(&old_program);
        let lib = program(150 << 10, 11);
        let renamed = b"a library the release renamed".to_vec();
        let channel = b"mandara\n".to_vec();
        let readme = program(90 << 10, 3);
        write(&installed.join("usr/bin/skwir"), &old_program);
        write(&installed.join("usr/lib/libx.so"), &lib);
        write(&installed.join("usr/lib/old-name.so"), &renamed);
        write(&installed.join("usr/lib/gone.so"), b"not in the new release");
        let before = snapshot(&installed);

        let entries = vec![
            json!({ "kind": "dir", "path": "usr", "mode": "755" }),
            json!({ "kind": "link", "path": "skwir", "target": "usr/bin/skwir" }),
            json!({ "kind": "dir", "path": "usr/bin", "mode": "755" }),
            file("usr/bin/skwir", "755", &new_program, json!({ "how": "patch", "from": "usr/bin/skwir", "from_sha256": sha256_hex(&old_program), "data": "data/0.patch.zst" })),
            json!({ "kind": "dir", "path": "usr/lib", "mode": "755" }),
            file("usr/lib/libx.so", "644", &lib, json!({ "how": "same", "from": "usr/lib/libx.so", "from_sha256": sha256_hex(&lib) })),
            file("usr/lib/new-name.so", "600", &renamed, json!({ "how": "same", "from": "usr/lib/old-name.so", "from_sha256": sha256_hex(&renamed) })),
            json!({ "kind": "link", "path": "usr/lib/libx.so.1", "target": "libx.so" }),
            json!({ "kind": "dir", "path": "usr/share", "mode": "755" }),
            json!({ "kind": "dir", "path": "usr/share/skwir", "mode": "555" }),
            file("usr/share/skwir/channel", "444", &channel, json!({ "how": "whole", "data": "data/1.zst", "future": true })),
            json!({ "kind": "dir", "path": "usr/share/doc", "mode": "750" }),
            json!({ "kind": "dir", "path": "usr/share/doc/a", "mode": "755" }),
            json!({ "kind": "dir", "path": "usr/share/doc/a/b", "mode": "700" }),
            file("usr/share/doc/a/b/readme", "644", &readme, json!({ "how": "whole", "data": "data/2.zst" })),
            json!({ "kind": "link", "path": "usr/share/doc/lib", "target": "../../lib/./libx.so" }),
        ];
        let members = vec![
            ("data/0.patch.zst".to_owned(), diff(&old_program, &new_program).unwrap()),
            ("data/1.zst".to_owned(), compress(&channel).unwrap()),
            ("data/2.zst".to_owned(), compress(&readme).unwrap()),
        ];
        let set = tmp.path().join("set.tar");
        set_tar(&set, &set_json(entries), &members);

        let out = tmp.path().join("new");
        let seen = std::cell::RefCell::new(Vec::new());
        let result = apply(&installed, &set, &out, &expect(), &LIMITS, &|done, total| seen.borrow_mut().push((done, total)));
        let got = out.exists().then(|| snapshot(&out));
        unlock(&out);
        result.unwrap();

        let total = (new_program.len() + lib.len() + renamed.len() + channel.len() + readme.len()) as u64;
        let f = |mode: &str, bytes: &[u8]| format!("file {mode} {}", sha256_hex(bytes));
        let want: BTreeMap<String, String> = [
            ("usr", "dir 755".to_owned()),
            ("skwir", "link usr/bin/skwir".to_owned()),
            ("usr/bin", "dir 755".to_owned()),
            ("usr/bin/skwir", f("755", &new_program)),
            ("usr/lib", "dir 755".to_owned()),
            ("usr/lib/libx.so", f("644", &lib)),
            ("usr/lib/new-name.so", f("600", &renamed)),
            ("usr/lib/libx.so.1", "link libx.so".to_owned()),
            ("usr/share", "dir 755".to_owned()),
            ("usr/share/skwir", "dir 555".to_owned()),
            ("usr/share/skwir/channel", f("444", &channel)),
            ("usr/share/doc", "dir 750".to_owned()),
            ("usr/share/doc/a", "dir 755".to_owned()),
            ("usr/share/doc/a/b", "dir 700".to_owned()),
            ("usr/share/doc/a/b/readme", f("644", &readme)),
            ("usr/share/doc/lib", "link ../../lib/./libx.so".to_owned()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        assert_eq!(got.unwrap(), want);
        assert_eq!(snapshot(&installed), before, "the installed copy is never written");

        let seen = seen.into_inner();
        assert_eq!(seen.first(), Some(&(0, total)));
        assert_eq!(seen.last(), Some(&(total, total)));
        assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "progress only grows");
    }

    /// The installed copy every refusal starts from, and a valid set for it
    /// (a folder, a link and one file of each source).
    struct Case {
        tmp: TempDir,
        installed: PathBuf,
        entries: Vec<Value>,
        members: Vec<(String, Vec<u8>)>,
    }

    impl Case {
        fn new() -> Case {
            let tmp = TempDir::new().unwrap();
            let installed = tmp.path().join("installed");
            let old = program(8 << 10, 5);
            let new = edited(&old);
            let same = b"unchanged".to_vec();
            let whole = b"new file".to_vec();
            write(&installed.join("usr/old"), &old);
            write(&installed.join("usr/same"), &same);
            let entries = vec![
                json!({ "kind": "dir", "path": "usr", "mode": "755" }),
                json!({ "kind": "link", "path": "usr/link", "target": "same" }),
                file("usr/same", "644", &same, json!({ "how": "same", "from": "usr/same", "from_sha256": sha256_hex(&same) })),
                file("usr/old", "755", &new, json!({ "how": "patch", "from": "usr/old", "from_sha256": sha256_hex(&old), "data": "data/0.patch.zst" })),
                file("usr/whole", "644", &whole, json!({ "how": "whole", "data": "data/1.zst" })),
            ];
            let members = vec![("data/0.patch.zst".to_owned(), diff(&old, &new).unwrap()), ("data/1.zst".to_owned(), compress(&whole).unwrap())];
            Case { tmp, installed, entries, members }
        }

        fn set_with(&self, set: &Value) -> PathBuf {
            let path = self.tmp.path().join("set.tar");
            set_tar(&path, set, &self.members);
            path
        }

        /// Applies the set as it now is, checking the installed copy is
        /// left exactly as it was either way.
        fn apply_set(&self, set: &Value) -> Result<(), String> {
            let path = self.set_with(set);
            self.apply_file(&path)
        }

        fn apply_file(&self, set: &Path) -> Result<(), String> {
            let before = snapshot(&self.installed);
            let out = self.tmp.path().join("new");
            unlock(&out);
            let _ = fs::remove_dir_all(&out);
            let result = apply(&self.installed, set, &out, &expect(), &LIMITS, &|_, _| {});
            unlock(&out);
            assert_eq!(snapshot(&self.installed), before, "the installed copy is never written");
            result
        }

        fn apply(&self) -> Result<(), String> {
            self.apply_set(&set_json(self.entries.clone()))
        }

        /// Applies with `edit` made to the set first; it must be refused
        /// with a message holding `says`.
        fn refused(mut self, says: &str, edit: impl FnOnce(&mut Case)) {
            edit(&mut self);
            let err = self.apply().expect_err("the set is refused");
            assert!(err.contains(says), "{err:?} doesn't say {says:?}");
        }
    }

    #[test]
    fn the_base_case_applies() {
        let case = Case::new();
        case.apply().unwrap();
        assert!(case.tmp.path().join("new/usr/whole").is_file());
    }

    #[test]
    fn files_the_caller_skips_are_neither_made_nor_read() {
        let tmp = TempDir::new().unwrap();
        let installed = tmp.path().join("installed");
        write(&installed.join("usr/bin/skwir"), b"old");
        let entries = vec![
            json!({ "kind": "dir", "path": "usr", "mode": "755" }),
            json!({ "kind": "dir", "path": "usr/bin", "mode": "755" }),
            file("usr/bin/skwir", "755", b"old", json!({ "how": "same", "from": "usr/bin/skwir", "from_sha256": sha256_hex(b"old") })),
            json!({ "kind": "dir", "path": "usr/share", "mode": "755" }),
            json!({ "kind": "dir", "path": "usr/share/skwir", "mode": "755" }),
            file("usr/share/skwir/channel", "644", b"tarball\n", json!({ "how": "same", "from": "usr/share/skwir/channel", "from_sha256": sha256_hex(b"tarball\n") })),
        ];
        let set = tmp.path().join("set.tar");
        set_tar(&set, &set_json(entries), &[]);
        let failed = apply(&installed, &set, &tmp.path().join("a"), &expect(), &LIMITS, &|_, _| {});
        assert!(failed.is_err(), "the channel file isn't in the installed copy");
        let skip = ["usr/share/skwir/channel"];
        let out = tmp.path().join("b");
        apply(&installed, &set, &out, &Expect { skip: &skip, ..expect() }, &LIMITS, &|_, _| {}).unwrap();
        assert_eq!(fs::read(out.join("usr/bin/skwir")).unwrap(), b"old");
        assert!(out.join("usr/share/skwir").is_dir() && !out.join("usr/share/skwir/channel").exists());
    }

    #[test]
    fn paths_must_be_relative_plain_names() {
        for bad in ["usr/../x", "/usr/x", "usr/./x", "usr//x", "usr/x/", "", "usr\\x", "usr/x\0"] {
            Case::new().refused("path Mandara doesn't write", |c| c.entries.push(json!({ "kind": "dir", "path": bad, "mode": "755" })));
        }
        Case::new().refused("path Mandara doesn't read", |c| c.entries[2]["source"]["from"] = json!("../usr/same"));
        Case::new().refused("path Mandara doesn't read", |c| c.entries[3]["source"]["from"] = json!("/etc/passwd"));
    }

    #[test]
    fn entries_sit_directly_below_folders_the_set_made() {
        Case::new().refused("isn't a folder it made", |c| c.entries.push(json!({ "kind": "dir", "path": "usr/link/x", "mode": "755" })));
        Case::new().refused("isn't a folder it made", |c| c.entries.push(json!({ "kind": "dir", "path": "usr/same/x", "mode": "755" })));
        Case::new().refused("isn't a folder it made", |c| c.entries.push(json!({ "kind": "dir", "path": "elsewhere/x", "mode": "755" })));
        Case::new().refused("isn't a folder it made", |c| {
            // The folder comes after what it holds.
            let usr = c.entries.remove(0);
            c.entries.push(usr);
        });
        Case::new().refused("twice", |c| c.entries.push(json!({ "kind": "dir", "path": "usr", "mode": "755" })));
        Case::new().refused("twice", |c| c.entries.push(json!({ "kind": "link", "path": "usr/same", "target": "old" })));
    }

    #[test]
    fn links_stay_inside_the_copy() {
        for bad in ["../../x", "../../etc", "../a/../../x", "/etc/passwd", "a/../b", "a/../../x", "", "x\0"] {
            Case::new().refused("leads out of the copy", |c| c.entries[1]["target"] = json!(bad));
        }
        // Climbing back to the top from a folder is fine.
        let mut case = Case::new();
        case.entries[1]["target"] = json!("../usr/same");
        case.apply().unwrap();
        assert!(!link_stays_inside("top", ".."));
        assert!(link_stays_inside("a/b/c", "../../x"));
        assert!(!link_stays_inside("a/b/c", "../../../x"));
    }

    #[test]
    fn modes_are_octal_and_at_most_777() {
        for bad in ["4755", "2755", "1777", "7777", "1000", "", "rwx", "0x1ed", "+755", "8"] {
            Case::new().refused("mode Mandara doesn't write", |c| c.entries[0]["mode"] = json!(bad));
        }
        Case::new().refused("mode Mandara doesn't write", |c| c.entries[4]["mode"] = json!("4755"));
        Case::new().refused("doesn't give usr's mode", |c| {
            c.entries[0].as_object_mut().unwrap().remove("mode");
        });
        assert_eq!(parse_mode(Some("0755"), "x"), Ok(0o755));
        assert_eq!(parse_mode(Some("0"), "x"), Ok(0));
    }

    #[test]
    fn hashes_are_64_lowercase_hex_digits() {
        Case::new().refused("malformed SHA-256", |c| {
            let upper = c.entries[4]["sha256"].as_str().unwrap().to_ascii_uppercase();
            c.entries[4]["sha256"] = json!(upper);
        });
        Case::new().refused("malformed SHA-256", |c| {
            let upper = c.entries[2]["source"]["from_sha256"].as_str().unwrap().to_ascii_uppercase();
            c.entries[2]["source"]["from_sha256"] = json!(upper);
        });
        Case::new().refused("malformed SHA-256", |c| c.entries[4]["sha256"] = json!("ab"));
        assert_eq!(parse_sha256(&"0f".repeat(32)), Some([0x0f; 32]));
        assert_eq!(parse_sha256(&format!("{}g", "0".repeat(63))), None);
    }

    #[test]
    fn unknown_kinds_and_sources_make_the_set_unreadable() {
        Case::new().refused("kind Mandara doesn't know", |c| c.entries.push(json!({ "kind": "fifo", "path": "usr/pipe" })));
        Case::new().refused("in a way Mandara doesn't know", |c| c.entries[4]["source"]["how"] = json!("xdelta"));
    }

    #[test]
    fn the_set_must_be_the_expected_one() {
        for (field, value) in [("name", "other"), ("target", "linux-aarch64"), ("from", "0.9.2"), ("to", "0.10.1")] {
            let case = Case::new();
            let mut set = set_json(case.entries.clone());
            set[field] = json!(value);
            let err = case.apply_set(&set).unwrap_err();
            assert!(err.contains(&format!("set's {field}")), "{err}");
        }
        let case = Case::new();
        let mut set = set_json(case.entries.clone());
        set["schema"] = json!(2);
        // A future schema may shape its entries differently.
        set["entries"] = json!({ "a": "b" });
        assert!(case.apply_set(&set).unwrap_err().contains("schema 2"));
    }

    #[test]
    fn old_files_must_be_the_releases_and_results_must_match() {
        // The installed file isn't the one the set was made from.
        let case = Case::new();
        fs::write(case.installed.join("usr/old"), b"another program").unwrap();
        assert!(case.apply().unwrap_err().contains("isn't the one the patch set needs"));
        let case = Case::new();
        fs::write(case.installed.join("usr/same"), b"changed!!").unwrap();
        assert!(case.apply().unwrap_err().contains("isn't the one the patch set needs"));
        // The set's own hashes don't match what it makes.
        Case::new().refused("doesn't match the patch set's SHA-256", |c| c.entries[4]["sha256"] = json!(sha256_hex(b"something else")));
        Case::new().refused("doesn't match the patch set's SHA-256", |c| c.entries[3]["sha256"] = json!(sha256_hex(b"something else")));
        Case::new().refused("larger than the patch set says", |c| c.entries[4]["size"] = json!(3));
        Case::new().refused("smaller than the patch set says", |c| c.entries[3]["size"] = json!(1 << 20));
        // A missing old file.
        Case::new().refused("missing or reached through a link", |c| c.entries[2]["source"]["from"] = json!("usr/nothing"));
    }

    #[test]
    fn old_files_are_never_reached_through_a_link() {
        let case = Case::new();
        symlink("usr", case.installed.join("alias")).unwrap();
        symlink("same", case.installed.join("usr/same-link")).unwrap();
        for from in ["alias/same", "usr/same-link"] {
            let mut set = set_json(case.entries.clone());
            set["entries"][2]["source"]["from"] = json!(from);
            assert!(case.apply_set(&set).unwrap_err().contains("reached through a link"), "{from}");
        }
        // A folder where a file should be.
        let mut set = set_json(case.entries.clone());
        set["entries"][2]["source"]["from"] = json!("usr");
        assert!(case.apply_set(&set).unwrap_err().contains("isn't a file"));
    }

    #[test]
    fn members_must_be_there_once_and_regular() {
        Case::new().refused("has no member data/9.zst", |c| c.entries[4]["source"]["data"] = json!("data/9.zst"));
        Case::new().refused("doesn't say where usr/whole comes from", |c| {
            c.entries[4]["source"].as_object_mut().unwrap().remove("data");
        });
        Case::new().refused("names a member twice", |c| c.members.push(("data/1.zst".to_owned(), b"again".to_vec())));

        let case = Case::new();
        let path = case.tmp.path().join("set.tar");
        // set.json not first.
        let mut b = tar::Builder::new(File::create(&path).unwrap());
        let mut h = tar::Header::new_gnu();
        h.set_size(1);
        h.set_cksum();
        b.append_data(&mut h, "data/x", &b"x"[..]).unwrap();
        b.into_inner().unwrap();
        assert!(case.apply_file(&path).unwrap_err().contains("doesn't start with set.json"));
        // A folder member.
        let mut b = tar::Builder::new(Vec::new());
        let json = serde_json::to_vec(&set_json(case.entries.clone())).unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_size(json.len() as u64);
        b.append_data(&mut h, SET_JSON, json.as_slice()).unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Directory);
        h.set_size(0);
        b.append_data(&mut h, "data/", &b""[..]).unwrap();
        fs::write(&path, b.into_inner().unwrap()).unwrap();
        assert!(case.apply_file(&path).unwrap_err().contains("isn't a file"));
        // No set at all.
        fs::write(&path, [0u8; 1024]).unwrap();
        assert!(case.apply_file(&path).unwrap_err().contains("no set.json"));
    }

    #[test]
    fn limits_bound_entries_and_bytes() {
        let case = Case::new();
        let path = case.set_with(&set_json(case.entries.clone()));
        let out = case.tmp.path().join("small");
        let few = Limits { entries: 4, bytes: LIMITS.bytes };
        assert!(apply(&case.installed, &path, &out, &expect(), &few, &|_, _| {}).unwrap_err().contains("more"));
        assert!(!out.exists(), "nothing is made before the set is checked");
        let small = Limits { entries: LIMITS.entries, bytes: 100 };
        assert!(apply(&case.installed, &path, &out, &expect(), &small, &|_, _| {}).unwrap_err().contains("more than Mandara accepts"));
        assert!(!out.exists());
    }

    #[test]
    fn out_must_not_exist() {
        let case = Case::new();
        let path = case.set_with(&set_json(case.entries.clone()));
        fs::create_dir(case.tmp.path().join("new")).unwrap();
        let out = case.tmp.path().join("new");
        assert!(apply(&case.installed, &path, &out, &expect(), &LIMITS, &|_, _| {}).is_err());
    }
}
