//! Where the fonts are listed: Mandara's own default (Google Fonts and
//! Noto) and the index addresses a person adds.
//!
//! The default comes from an open index of both catalogues
//! (`storytold/craft-font-index`, Apache-2.0: names, addresses and hashes,
//! no fonts). The first download uses the revision named here, checked
//! against the hashes compiled in; a refresh asks for the newest one and
//! checks each index against that revision's own list. Whatever an index
//! says, files of the default are only ever taken from `google/fonts` and
//! `notofonts` on GitHub, at a fixed commit, and checked before use.
//!
//! An added address is anyone's: it is read over HTTPS, held to the same
//! shape, marked as not curated, and can't point at this computer or its
//! network unless it is there itself ([`Net::for_source`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mandara_i18n::t;
use serde::Deserialize;

use super::catalog::{Builder, Catalog, Detail, SourceMeta};
use super::index::{self, Rules};
use super::net::{Expect, Net, address};
use super::view::Library;

/// The repository of the default index.
pub const INDEX_REPO: &str = "storytold/craft-font-index";
/// The revision fetched first.
const PINNED: &str = "995ef2000a0159d70da245e22cfa0797a0756ae8";
/// After this long the library offers to refresh a catalogue.
pub const STALE_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Largest list of indexes.
const MAX_LIST: u64 = 1 << 20;
/// Largest index file downloaded.
const MAX_DOWNLOAD: u64 = index::MAX_INDEX;
/// Begins the names of the folders indexes are compiled in.
const WORK: &str = ".index-";
/// An index's name while it is compiled.
const INDEX: &str = "index";
/// Digits of a commit id.
const COMMIT_DIGITS: usize = 40;
/// Addresses a person can add.
pub const MAX_ADDED: usize = 24;

/// One catalogue of the default.
struct BuiltIn {
    /// Its id in the index, and Mandara's file name for it.
    id: &'static str,
    file: &'static str,
    name: &'static str,
    /// The gzip index at [`PINNED`].
    path: &'static str,
    size: u64,
    sha256: &'static str,
    repo: fn(&str) -> bool,
    /// Google's preview service knows its families.
    previews: bool,
}

const BUILT_IN: [BuiltIn; 2] = [
    BuiltIn {
        id: "google/fonts",
        file: "google-fonts",
        name: "Google Fonts",
        path: "indexes/google-fonts.json.gz",
        size: 721_528,
        sha256: "85e0678cd48f381e858e6728fd93d865e0f502caa12cec4354e954a27bec82f2",
        repo: |repo| repo == "google/fonts",
        previews: true,
    },
    BuiltIn {
        id: "notofonts",
        file: "noto",
        name: "Noto",
        path: "indexes/noto.json.gz",
        size: 19_722,
        sha256: "0ffe5e43faa4a3d8218faf3bb97145493760ec74c5779f973f0812fd98b05fcb",
        repo: |repo| repo.strip_prefix("notofonts/").is_some_and(|name| !name.is_empty()),
        previews: false,
    },
];

/// Whether Google's preview service knows this source's families.
pub fn has_previews(source: &str) -> bool {
    BUILT_IN.iter().any(|b| b.id == source && b.previews)
}

#[derive(Deserialize)]
struct List {
    indexes: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    source: String,
    #[serde(default)]
    gz_path: String,
    #[serde(default)]
    gz_size: u64,
    #[serde(default)]
    gz_sha256: String,
}

/// Checks an address a person adds, and returns it as it is kept.
pub fn check_address(text: &str) -> Result<String, String> {
    let url = url::Url::parse(text.trim()).map_err(|_| t("That isn't a web address").to_string())?;
    if url.scheme() != "https" {
        return Err(t("Only https:// addresses can be added").into());
    }
    if url.host_str().is_none_or(str::is_empty) || !url.username().is_empty() || url.password().is_some() {
        return Err(t("That isn't a web address").into());
    }
    Ok(url.into())
}

/// The id of an added address: its host and path.
pub fn added_id(address: &str) -> String {
    format!("user:{}", address.trim_start_matches("https://"))
}

/// The address in `added` that `typed` means: as it is kept, or the way it
/// was typed when it was added.
pub fn find_added<'a>(added: &'a [String], typed: &str) -> Option<&'a String> {
    let kept = check_address(typed).ok();
    added.iter().find(|address| **address == typed.trim() || Some(*address) == kept.as_ref())
}

/// The library's own folder in the cache.
pub fn cache_dir() -> PathBuf {
    mandara_config::paths::cache_dir().join("font-library")
}

/// The catalogue files of the person's sources.
pub struct Sources<'a> {
    pub dir: &'a Path,
    /// Added addresses, in order.
    pub added: &'a [String],
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// How long ago `fetched_at` was.
pub fn age(fetched_at: u64) -> Duration {
    Duration::from_secs(now().saturating_sub(fetched_at))
}

impl Sources<'_> {
    fn built_in_file(&self, b: &BuiltIn) -> PathBuf {
        self.dir.join(b.file).with_extension("cat")
    }

    /// The catalogue file of an added address: named by hash, so no
    /// address can name a file.
    pub fn added_file(&self, address: &str) -> PathBuf {
        use sha2::Digest as _;
        let name = crate::models::hex(&sha2::Sha256::digest(address.as_bytes())[..8]);
        self.dir.join(format!("added-{name}.cat"))
    }

    /// Opens every catalogue that has been fetched.
    pub fn open(&self) -> Library {
        let files = BUILT_IN.iter().map(|b| self.built_in_file(b)).chain(self.added.iter().map(|a| self.added_file(a)));
        Library::new(
            files
                .filter_map(|file| match Catalog::open(&file) {
                    Ok(catalog) => Some(catalog),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => {
                        tracing::warn!("{}: {e}", file.display());
                        None
                    }
                })
                .collect(),
        )
    }

    /// Whether the default catalogue has been fetched, and is recent.
    pub fn state(&self, library: &Library) -> State {
        let metas: Vec<SourceMeta> = library.catalogs().iter().map(Catalog::meta).collect();
        if !BUILT_IN.iter().all(|b| metas.iter().any(|m| m.id == b.id)) {
            return State::Missing;
        }
        if metas.iter().any(|m| age(m.fetched_at) > STALE_AFTER) { State::Stale } else { State::Fresh }
    }

    /// Compiles the index in `work`, a folder of this call's own. Most of a
    /// catalogue is the details, which go through a file there: a list of
    /// any size costs only what it keeps in memory later.
    fn read(work: &Path, rules: Rules) -> Result<index::Parsed, String> {
        let details = tempfile::tempfile_in(work).map_err(|e| e.to_string())?;
        let index = std::fs::File::open(work.join(INDEX)).map_err(|e| e.to_string())?;
        index::read(index, rules, Builder::spooled(details))
    }

    /// Puts what was read in place as `to`, all at once, unless it was
    /// stopped meanwhile.
    pub(super) fn store(work: &Path, to: &Path, parsed: index::Parsed, stop: &AtomicBool) -> Result<usize, String> {
        if parsed.skipped > 0 {
            tracing::info!("font index {}: {} families left out", parsed.meta.id, parsed.skipped);
        }
        let families = parsed.builder.len();
        let compiled = work.join("compiled");
        let result = (|| {
            let mut file = std::fs::File::create_new(&compiled)?;
            parsed.builder.write(&parsed.meta, &mut file)?;
            file.sync_all()
        })();
        crate::memory::request_trim();
        result.map_err(|e| e.to_string())?;
        if stop.load(Ordering::Acquire) {
            return Err(crate::models::STOPPED.into());
        }
        std::fs::rename(&compiled, to).map(|()| families).map_err(|e| e.to_string())
    }

    /// A folder to download and compile an index in.
    fn work(&self) -> Result<tempfile::TempDir, String> {
        self.sweep();
        std::fs::create_dir_all(self.dir).and_then(|()| tempfile::Builder::new().prefix(WORK).tempdir_in(self.dir)).map_err(|e| e.to_string())
    }

    /// Removes the work folders of processes that ended halfway.
    pub fn sweep(&self) {
        super::store::sweep(self.dir, WORK);
    }

    /// Downloads one gzip index of the default at `commit`.
    fn fetch_built_in(&self, net: &Net, b: &BuiltIn, commit: &str, (path, expect): (&str, Expect<'_>), stop: &AtomicBool) -> Result<usize, String> {
        let urls: Vec<String> = net.hosts.files.iter().map(|host| address(host, INDEX_REPO, commit, path)).collect();
        let work = self.work()?;
        net.verified(&urls, &work.path().join(INDEX), expect, stop, &mut |_| {})?;
        let mut parsed = Self::read(work.path(), Rules { repo: b.repo })?;
        if parsed.meta.id != b.id || !(b.repo)(&parsed.meta.repo) || !index::valid_rev(&parsed.meta.rev) {
            return Err(t("The font index isn't the one Mandara expects").into());
        }
        parsed.meta = SourceMeta {
            name: b.name.into(),
            curated: true,
            index_revision: commit.into(),
            // Never the index's own addresses.
            file_urls: Vec::new(),
            fetched_at: now(),
            ..parsed.meta
        };
        Self::store(work.path(), &self.built_in_file(b), parsed, stop)
    }

    /// The newest revision of the default index.
    fn latest(&self, net: &Net, stop: &AtomicBool) -> Result<String, String> {
        let url = net.hosts.latest.replace("{repo}", INDEX_REPO);
        let answer = net.bytes(&url, Some("application/vnd.github.sha"), MAX_LIST, stop)?;
        let commit = String::from_utf8(answer).unwrap_or_default().trim().to_owned();
        (commit.len() == COMMIT_DIGITS && commit.bytes().all(|b| b.is_ascii_hexdigit())).then_some(commit).ok_or_else(|| t("The font index isn't the one Mandara expects").into())
    }

    /// Fetches the default catalogue: the revision Mandara ships with, or
    /// the newest one. Returns how many families it lists.
    pub fn fetch_default(&self, net: &Net, newest: bool, stop: &AtomicBool) -> Result<usize, String> {
        if !newest {
            return BUILT_IN.iter().try_fold(0, |sum, b| Ok(sum + self.fetch_built_in(net, b, PINNED, (b.path, Expect { size: b.size, sha256: b.sha256 }), stop)?));
        }
        let commit = self.latest(net, stop)?;
        let mut list = Err(String::new());
        for host in &net.hosts.files {
            list = net.bytes(&address(host, INDEX_REPO, &commit, "sources.json"), None, MAX_LIST, stop);
            if list.is_ok() {
                break;
            }
        }
        let list: List = serde_json::from_slice(&list?).map_err(|e| e.to_string())?;
        BUILT_IN.iter().try_fold(0, |sum, b| {
            let listed = list.indexes.iter().find(|i| i.source == b.id).ok_or_else(|| t("The font index isn't the one Mandara expects").to_string())?;
            if !index::valid_path(&listed.gz_path) || !index::valid_hash(&listed.gz_sha256) || !(1..=MAX_DOWNLOAD).contains(&listed.gz_size) {
                return Err(t("The font index isn't the one Mandara expects").into());
            }
            Ok(sum + self.fetch_built_in(net, b, &commit, (&listed.gz_path, Expect { size: listed.gz_size, sha256: &listed.gz_sha256 }), stop)?)
        })
    }

    /// Fetches an added address. Returns its name and how many families it
    /// lists.
    pub fn fetch_added(&self, net: &Net, address: &str, stop: &AtomicBool) -> Result<(String, usize), String> {
        let (net, work) = (net.for_source(address), self.work()?);
        net.file(address, &work.path().join(INDEX), MAX_DOWNLOAD, stop, &mut |_| {})?;
        let mut parsed = Self::read(work.path(), Rules { repo: index::any_repo })?;
        let m = &parsed.meta;
        let scheme = if net.hosts.https_only { "https://" } else { "http" };
        if m.file_urls.is_empty() || !m.file_urls.iter().all(|u| u.starts_with(scheme) && u.contains("{path}")) || (!m.repo.is_empty() && !index::any_repo(&m.repo)) || (!m.rev.is_empty() && !index::valid_rev(&m.rev)) {
            return Err(t("This index doesn't say where its files are").into());
        }
        let host = url::Url::parse(address).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
        let name = if m.name.is_empty() { host } else { m.name.clone() };
        parsed.meta = SourceMeta { id: added_id(address), name: name.clone(), curated: false, index_revision: String::new(), fetched_at: now(), ..parsed.meta };
        Ok((name, Self::store(work.path(), &self.added_file(address), parsed, stop)?))
    }

    /// Deletes the catalogue of an address no longer listed.
    pub fn forget(&self, address: &str) {
        let _ = std::fs::remove_file(self.added_file(address));
    }
}

/// How the default catalogue stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Missing,
    Stale,
    Fresh,
}

/// The addresses of `path` of a family, in the order to try them.
pub fn file_urls(net: &Net, meta: &SourceMeta, detail: &Detail, path: &str) -> Vec<String> {
    let templates = if meta.curated { &net.hosts.files } else { &meta.file_urls };
    let (repo, rev) = (detail.repo.as_deref().unwrap_or(&meta.repo), detail.rev.as_deref().unwrap_or(&meta.rev));
    templates.iter().map(|t| address(t, repo, rev, path)).collect()
}
