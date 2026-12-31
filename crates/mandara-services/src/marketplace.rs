//! The plugin marketplace: free, on GitHub. A plugin is a public repository
//! tagged with the `mandara-plugin` topic whose releases carry a
//! `<id>.mandara.tar.gz` asset (plugin.toml, plugin.wasm, optional
//! locales/, icon.png, cover.png). Studio searches the topic, shows the
//! results and installs a release into `~/.local/share/mandara/plugins/<id>`.
//! See PLUGINS.md for the publishing guide.
//!
//! One anonymous search of the topic brings every plugin (up to 100 per
//! request); nothing is ever asked per plugin until you install one. The
//! list is kept on disk, and searching looks through it here.
//!
//! The topic discovers repositories; remote moderation rules filter the
//! results. Forks and archived repositories are included, and a repository without a usable
//! release is still listed (installing it reports why it can't be). The
//! API base can be pointed elsewhere with `MANDARA_MARKETPLACE_API` (tests,
//! mirrors, GitHub Enterprise).

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mandara_i18n::{t, tf};
use parking_lot::Mutex;
use serde::Deserialize;
use ureq::http::StatusCode;

pub mod moderation;

pub const TOPIC: &str = "mandara-plugin";
pub const ASSET_SUFFIX: &str = ".mandara.tar.gz";
/// Largest archive accepted (and largest unpacked total).
pub const MAX_BYTES: u64 = 64 << 20;
/// Entries (files and folders) a plugin archive may hold: far more than a
/// plugin has, small enough that a bomb of empty files can't fill the disk
/// with inodes.
const MAX_ENTRIES: usize = 10_000;
/// Environment variable overriding the API base (no trailing slash needed).
pub const API_ENV: &str = "MANDARA_MARKETPLACE_API";
/// GitHub's REST API.
pub const DEFAULT_API: &str = "https://api.github.com";
/// Results per search page (GitHub's maximum).
pub const SEARCH_PER_PAGE: u32 = 100;
/// Search pages fetched at most per query. Anonymous search allows ten
/// requests a minute, so a full query stays well under it; beyond this the
/// page asks for a narrower search.
pub const SEARCH_MAX_PAGES: u32 = 3;
/// How long a search answer is reused (typing the same query again, page
/// switches, reopening Studio) before GitHub is asked again.
pub const SEARCH_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// The whole list (no query) is kept on disk this long: opening the store
/// again doesn't ask GitHub, and its number of plugins is never much older. Blocked plugins are still hidden at once (the
/// policy has its own, shorter cache).
const LIST_CACHE_TTL: Duration = Duration::from_secs(60 * 60);
/// The saved list, in the cache folder.
const LIST_CACHE_FILE: &str = "marketplace-list.json";
/// Largest saved list read (300 repositories take about 200 KB).
const MAX_LIST_CACHE_BYTES: u64 = 4 << 20;
/// How long to wait after a refusal that doesn't say.
const RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
/// Distinct queries kept in the search cache.
const SEARCH_CACHE_ENTRIES: usize = 32;
/// Releases inspected when the latest one has no plugin archive (covers
/// pre-releases and a newer release without the asset).
const RELEASES_PER_PAGE: u32 = 20;
/// Largest JSON answer read from the API.
const MAX_JSON_BYTES: u64 = 4 << 20;
/// Whole-request timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Shortest wait reported after a rate limit.
const MIN_RETRY_SECS: u64 = 1;
/// Prefixes / suffixes authors put around the plugin id in repository names.
const REPO_AFFIXES: [&str; 2] = ["mandara-", "-mandara"];

/// A plugin listed in the marketplace.
#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
pub struct Listing {
    #[serde(default)]
    pub id: Option<u64>,
    /// `owner/repo`.
    pub full_name: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub stargazers_count: u32,
    #[serde(default)]
    pub topics: Vec<String>,
    pub owner: Owner,
    #[serde(default)]
    pub updated_at: String,
    /// Read-only on GitHub: still installable, no longer maintained.
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub fork: bool,
}

impl Listing {
    /// The plugin's name as people write it: `mandara-moon-phase` is
    /// "Moon phase".
    pub fn title(&self) -> String {
        let mut name = self.name.as_str();
        for affix in REPO_AFFIXES {
            name = name.strip_prefix(affix).or_else(|| name.strip_suffix(affix)).filter(|rest| !rest.is_empty()).unwrap_or(name);
        }
        let words = name.split(['-', '_']).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
        let mut letters = words.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_else(|| self.name.clone())
    }

    /// Whether every word of `query` is in its name, author, description or
    /// topics, read the way GitHub is asked for them ([`words`]).
    fn matches(&self, query: &str) -> bool {
        let text = [&self.full_name, self.description.as_deref().unwrap_or_default()].into_iter().chain(self.topics.iter().map(String::as_str)).flat_map(words).collect::<Vec<_>>().join("\n").to_lowercase();
        words(&query.to_lowercase()).all(|word| text.contains(&word))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
pub struct Owner {
    #[serde(default)]
    pub id: Option<u64>,
    pub login: String,
    #[serde(default)]
    pub avatar_url: String,
}

/// One marketplace search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Results {
    pub items: Vec<Listing>,
    /// Matching repositories on GitHub (may exceed `items`).
    pub total: u64,
}

impl Results {
    /// More repositories match than were fetched (narrow the search).
    pub fn truncated(&self) -> bool {
        (self.items.len() as u64) < self.total
    }
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    total_count: u64,
    items: Vec<Listing>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Release {
    pub(crate) tag_name: String,
    #[serde(default)]
    draft: bool,
    /// The release page (plugin update notes).
    #[serde(default)]
    pub(crate) html_url: String,
    #[serde(default)]
    pub(crate) assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Asset {
    pub(crate) name: String,
    pub(crate) browser_download_url: String,
    pub(crate) size: u64,
}

/// Why an install didn't happen.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallError {
    /// The repository has no published release.
    NoRelease,
    /// Releases exist but none carries a `*.mandara.tar.gz` asset.
    NoAsset,
    /// The release failed the compliance check (`mandara_plugins::vet`);
    /// it is flagged and installs only when forced.
    Rejected { tag: String, class: Class, reason: String },
    /// Anything else (network, rate limit, bad archive…), translated.
    Failed(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRelease => f.write_str(t("This plugin has no published release yet")),
            Self::NoAsset => f.write_str(&tf("The release has no {suffix} file", &[("suffix", &ASSET_SUFFIX)])),
            Self::Rejected { tag, reason, .. } => f.write_str(&tf("Version {version} isn't recommended: {reason}", &[("version", tag), ("reason", reason)])),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

impl InstallError {
    /// A short label for a badge (the full text is [`Display`]).
    pub fn short(&self) -> String {
        match self {
            Self::NoRelease => t("No release yet").into(),
            Self::NoAsset => t("No plugin file yet").into(),
            Self::Rejected { class, .. } => class.label().into(),
            Self::Failed(e) => e.clone(),
        }
    }
}

// ── Compliance flags ─────────────────────────────────────────────────────

/// Why a release failed the compliance check.
#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    /// Impersonates a built-in, reaches outside the sandbox or acts unasked.
    Malicious,
    /// Shows nothing, or is the unchanged example or template.
    Placeholder,
    /// Doesn't load, crashes or runs past its time budget.
    Broken,
}

impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Self::Malicious => t("Malicious"),
            Self::Placeholder => t("Placeholder"),
            Self::Broken => t("Broken"),
        }
    }
}

/// A failed check: its class and a translated reason.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Finding {
    pub class: Class,
    pub reason: String,
}

impl Finding {
    pub fn new(class: Class, reason: impl Into<String>) -> Self {
        Self { class, reason: reason.into() }
    }
}

/// A repository's flagged release. Only that tag carries the warning: the
/// next release is checked afresh and clears or replaces it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Flag {
    pub tag: String,
    pub class: Class,
    pub reason: String,
}

impl Flag {
    /// "This version (v1.2) isn't recommended: Broken: …".
    pub fn warning(&self) -> String {
        tf("This version ({version}) isn't recommended: {class}: {reason}", &[("version", &self.tag), ("class", &self.class.label()), ("reason", &self.reason)])
    }

    /// "Version v1.2 isn't recommended: …", for cards that already show the
    /// class as a badge.
    pub fn short_warning(&self) -> String {
        tf("Version {version} isn't recommended: {reason}", &[("version", &self.tag), ("reason", &self.reason)])
    }
}

/// The flag file, beside the installed plugins (a file, so discovery skips it).
const FLAGS_FILE: &str = ".flags.toml";

fn flags_path() -> PathBuf {
    install_dir().join(FLAGS_FILE)
}

fn flags_at(path: &Path) -> std::collections::BTreeMap<String, Flag> {
    std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
}

/// Every flagged release: repository → flag.
pub fn flags() -> std::collections::BTreeMap<String, Flag> {
    flags_at(&flags_path())
}

/// `repo`'s flag, if its flagged release is `tag`.
pub fn flag_for(repo: &str, tag: &str) -> Option<Flag> {
    flags().remove(repo).filter(|f| f.tag == tag)
}

/// Records the check of `repo` at `tag` in the flag file at `path`: a pass
/// clears the repository's flag, a failure replaces it with this release's.
fn record(path: &Path, repo: &str, tag: &str, verdict: &Result<(), Finding>) {
    let mut all = flags_at(path);
    let flag = verdict.as_ref().err().map(|f| Flag { tag: tag.to_string(), class: f.class, reason: f.reason.clone() });
    if all.get(repo) == flag.as_ref() {
        return;
    }
    match flag {
        Some(flag) => all.insert(repo.to_string(), flag),
        None => all.remove(repo),
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(path, toml::to_string(&all).unwrap_or_default()) {
        tracing::warn!("{}: {e}", path.display());
    }
}

/// How an install or update treats the compliance check.
pub struct Vetting<'a> {
    /// Checks an unpacked plugin folder of a repository
    /// (`mandara_plugins::vet::vet`, which needs the built-in ids).
    pub check: &'a dyn Fn(&Path, &str) -> Result<(), Finding>,
    /// Install a failing release anyway (its flag stays).
    pub force: bool,
}

impl Vetting<'_> {
    /// Checks `dir` (release `tag` of `repo`), records the verdict and
    /// refuses a failing release unless forced.
    pub fn admit(&self, repo: &str, tag: &str, dir: &Path) -> Result<(), InstallError> {
        self.admit_at(&flags_path(), repo, tag, dir)
    }

    fn admit_at(&self, flags: &Path, repo: &str, tag: &str, dir: &Path) -> Result<(), InstallError> {
        let verdict = (self.check)(dir, repo);
        record(flags, repo, tag, &verdict);
        match verdict {
            Err(f) if !self.force => Err(InstallError::Rejected { tag: tag.to_string(), class: f.class, reason: f.reason }),
            Err(f) => {
                tracing::warn!("{repo} {tag} installed anyway: {}", f.reason);
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }
}

impl From<String> for InstallError {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

/// A request that didn't produce a body.
enum Fetch {
    NotFound,
    Failed(String),
}

impl From<Fetch> for String {
    fn from(f: Fetch) -> Self {
        match f {
            Fetch::NotFound => tf("Couldn't reach GitHub: {error}", &[("error", &StatusCode::NOT_FOUND)]),
            Fetch::Failed(e) => e,
        }
    }
}

/// The API base: `MANDARA_MARKETPLACE_API` or GitHub's.
pub fn api_base() -> String {
    std::env::var(API_ENV).ok().map(|v| v.trim().trim_end_matches('/').to_string()).filter(|v| v.starts_with("https://") || v.starts_with("http://")).unwrap_or_else(|| DEFAULT_API.to_string())
}

fn agent() -> ureq::Agent {
    mandara_install::http::config_builder().timeout_global(Some(REQUEST_TIMEOUT)).http_status_as_error(false).build().into()
}

fn header_u64(r: &ureq::http::Response<ureq::Body>, name: &str) -> Option<u64> {
    r.headers().get(name)?.to_str().ok()?.trim().parse().ok()
}

/// Seconds until GitHub accepts requests again, if `r` is a rate limit
/// (primary: 403/429 with `x-ratelimit-remaining: 0`; secondary:
/// `retry-after`).
pub(crate) fn rate_limit_wait(r: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    let status = r.status();
    if status != StatusCode::FORBIDDEN && status != StatusCode::TOO_MANY_REQUESTS {
        return None;
    }
    if let Some(after) = header_u64(r, "retry-after") {
        return Some(after.max(MIN_RETRY_SECS));
    }
    let exhausted = header_u64(r, "x-ratelimit-remaining") == Some(0);
    if !exhausted && status == StatusCode::FORBIDDEN {
        return None;
    }
    let now = now_secs();
    Some(header_u64(r, "x-ratelimit-reset").map_or(RATE_LIMIT_WAIT.as_secs(), |reset| reset.saturating_sub(now)).max(MIN_RETRY_SECS))
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, Fetch> {
    let mut r = response(url)?;
    let mut out = Vec::new();
    r.body_mut().with_config().limit(limit).reader().read_to_end(&mut out).map_err(|e| Fetch::Failed(tf("Couldn't reach GitHub: {error}", &[("error", &e)])))?;
    Ok(out)
}

fn response(url: &str) -> Result<ureq::http::Response<ureq::Body>, Fetch> {
    crate::offline::check().map_err(Fetch::Failed)?;
    let reach = |e: &dyn std::fmt::Display| Fetch::Failed(tf("Couldn't reach GitHub: {error}", &[("error", &e)]));
    let r = agent()
        .get(url)
        .header("User-Agent", concat!("mandara-shell/", env!("CARGO_PKG_VERSION")))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| reach(&e))?;
    if let Some(seconds) = rate_limit_wait(&r) {
        return Err(Fetch::Failed(tf("GitHub's limit for anonymous requests was reached. Try again in {seconds} s.", &[("seconds", &seconds)])));
    }
    match r.status() {
        StatusCode::NOT_FOUND => return Err(Fetch::NotFound),
        s if !s.is_success() => return Err(reach(&s)),
        _ => {}
    }
    Ok(r)
}

/// The words of `text`, reduced to letters, digits, `-` and `_`.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect::<String>()).filter(|w| !w.is_empty())
}

/// The search terms, reduced to safe words joined by `+`.
fn search_terms(query: &str) -> String {
    words(query).collect::<Vec<_>>().join("+")
}

/// Search URL for one page: the topic (forks included), an optional query,
/// most-starred first.
pub fn search_url(query: &str, page: u32) -> String {
    let q = search_terms(query);
    let filters = format!("topic:{TOPIC}+fork:true");
    let q = if q.is_empty() { filters } else { format!("{q}+{filters}") };
    format!("{}/search/repositories?q={q}&sort=stars&order=desc&per_page={SEARCH_PER_PAGE}&page={page}", api_base())
}

static SEARCH_CACHE: Mutex<Vec<(String, Instant, Results)>> = Mutex::new(Vec::new());

/// Plugins on the marketplace matching `query` (empty = all), up to
/// [`SEARCH_MAX_PAGES`] pages. Answers are cached for [`SEARCH_CACHE_TTL`].
pub fn search(query: &str) -> Result<Results, String> {
    search_with_policy(query, &moderation::Remote)
}

/// Like [`search`], stopping before the next GitHub page when `keep_going`
/// returns false (a superseded Studio search). An HTTP request already in
/// flight is allowed to finish.
/// Also says how many plugins there are in all, when it read the whole list.
pub fn search_while(query: &str, keep_going: impl FnMut() -> bool) -> Result<(Results, Option<u64>), String> {
    counted(query, &moderation::Remote, keep_going)
}

/// Searches with a supplied policy provider, including for local fixtures.
pub fn search_with_policy(query: &str, source: &dyn moderation::PolicySource) -> Result<Results, String> {
    search_with_policy_while(query, source, || true)
}

/// [`search_with_policy`] that can stop between pages when `keep_going` is false.
pub fn search_with_policy_while(query: &str, source: &dyn moderation::PolicySource, keep_going: impl FnMut() -> bool) -> Result<Results, String> {
    counted(query, source, keep_going).map(|(results, _)| results)
}

fn counted(query: &str, source: &dyn moderation::PolicySource, mut keep_going: impl FnMut() -> bool) -> Result<(Results, Option<u64>), String> {
    crate::offline::check()?;
    if !keep_going() {
        return Err(t("Search cancelled.").into());
    }
    let policy = source.policy(false)?;
    let all = list(&mut keep_going);
    if !keep_going() {
        return Err(t("Search cancelled.").into());
    }
    if query.trim().is_empty() {
        let all = moderated(all?, &policy)?;
        let count = Some(all.total);
        return Ok((all, count));
    }
    let count = all.as_ref().ok().and_then(|all| moderated(all.clone(), &policy).ok()).map(|all| all.total);
    let results = if let Some(found) = found_in(all, query) {
        found
    } else {
        // Too long to have all of it, or GitHub didn't give it.
        asked(query, &mut keep_going)?
    };
    Ok((moderated(results, &policy)?, count))
}

/// What `query` finds in the whole list, asking nothing. `None` when the
/// list isn't here, or isn't whole.
fn found_in(all: Result<Results, String>, query: &str) -> Option<Results> {
    let all = all.ok().filter(|all| !all.truncated())?;
    let items: Vec<Listing> = all.items.into_iter().filter(|l| l.matches(query)).collect();
    Some(Results { total: items.len() as u64, items })
}

/// Every plugin there is, before moderation: the list read last while it is
/// young enough, or GitHub's. An older one serves while GitHub can't.
fn list(keep_going: &mut impl FnMut() -> bool) -> Result<Results, String> {
    let (path, url) = (list_cache_path(), search_url("", 1));
    if let Some((at, saved)) = saved_list(&path, &url, Some(now_secs())) {
        LIST_READ.store(at, Ordering::Relaxed);
        return Ok(saved);
    }
    match asked("", keep_going) {
        Ok(results) => {
            let at = now_secs();
            save_list(&path, &url, &results, at);
            LIST_READ.store(at, Ordering::Relaxed);
            Ok(results)
        }
        Err(error) if keep_going() => match saved_list(&path, &url, None) {
            Some((_, old)) => {
                tracing::info!("the plugin store shows its last list: {error}");
                Ok(old)
            }
            None => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// GitHub's answer to `query`, or the one it gave a moment ago.
fn asked(query: &str, keep_going: &mut impl FnMut() -> bool) -> Result<Results, String> {
    let key = search_url(query, 1);
    if let Some((_, _, cached)) = SEARCH_CACHE.lock().iter().find(|(k, at, _)| *k == key && at.elapsed() < SEARCH_CACHE_TTL) {
        return Ok(cached.clone());
    }
    let mut results = Results::default();
    for page in 1..=SEARCH_MAX_PAGES {
        if !keep_going() {
            return Err(t("Search cancelled.").into());
        }
        let body = get(&search_url(query, page), MAX_JSON_BYTES)?;
        let s: Search = serde_json::from_slice(&body).map_err(|e| tf("Unexpected answer from GitHub: {error}", &[("error", &e)]))?;
        results.total = s.total_count.max(results.total);
        let fetched = s.items.len();
        for item in s.items {
            if !results.items.iter().any(|l| l.full_name == item.full_name) {
                results.items.push(item);
            }
        }
        if fetched < SEARCH_PER_PAGE as usize || results.items.len() as u64 >= results.total {
            break;
        }
    }
    results.total = results.total.max(results.items.len() as u64);
    if !keep_going() {
        return Err(t("Search cancelled.").into());
    }
    let mut cache = SEARCH_CACHE.lock();
    cache.retain(|(k, at, _)| *k != key && at.elapsed() < SEARCH_CACHE_TTL);
    if cache.len() >= SEARCH_CACHE_ENTRIES {
        cache.remove(0);
    }
    cache.push((key, Instant::now(), results.clone()));
    Ok(results)
}

/// Filters an owned answer while leaving the raw search cache reusable after
/// an unblock. Missing IDs required by the policy reject the whole answer;
/// the reported total excludes only hidden repositories in these pages.
fn moderated(mut results: Results, policy: &moderation::policy::Policy) -> Result<Results, String> {
    let mut hidden = 0;
    let mut visible = Vec::with_capacity(results.items.len());
    for listing in results.items {
        let repository = moderation::policy::Repository { id: listing.id, full_name: listing.full_name.clone(), owner: moderation::policy::Publisher { id: listing.owner.id, login: listing.owner.login.clone() } };
        policy.validate_identity(&repository).map_err(|e| tf("Unexpected answer from GitHub: {error}", &[("error", &e)]))?;
        if policy.decision(&repository).hidden { hidden += 1; } else { visible.push(listing); }
    }
    results.items = visible;
    results.total = results.total.saturating_sub(hidden);
    Ok(results)
}

/// The whole list as it was last read, before moderation.
#[derive(Deserialize, serde::Serialize)]
struct SavedList {
    /// The search it answers (another API's list isn't this one's).
    url: String,
    saved_at: u64,
    total: u64,
    items: Vec<Listing>,
}

fn list_cache_path() -> PathBuf {
    mandara_config::paths::cache_dir().join(LIST_CACHE_FILE)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// When the list in use was read from GitHub, seconds since the epoch.
static LIST_READ: AtomicU64 = AtomicU64::new(0);

/// How long until the whole list is worth asking for again. While GitHub
/// can't be asked, that is a few minutes.
pub fn list_wait() -> Duration {
    const RETRY: Duration = Duration::from_secs(10 * 60);
    let age = now_secs().saturating_sub(LIST_READ.load(Ordering::Relaxed));
    LIST_CACHE_TTL.checked_sub(Duration::from_secs(age)).filter(|left| !left.is_zero()).unwrap_or(RETRY)
}

/// The saved list for `url` and when it was read: at `now` only while it is young enough,
/// without it at any age.
fn saved_list(path: &Path, url: &str, now: Option<u64>) -> Option<(u64, Results)> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_LIST_CACHE_BYTES).read_to_end(&mut bytes).ok()?;
    let saved: SavedList = serde_json::from_slice(&bytes).ok()?;
    let fresh = now.is_none_or(|now| now.checked_sub(saved.saved_at).is_some_and(|age| age < LIST_CACHE_TTL.as_secs()));
    (saved.url == url && fresh).then_some((saved.saved_at, Results { items: saved.items, total: saved.total }))
}

fn save_list(path: &Path, url: &str, results: &Results, now: u64) {
    let saved = SavedList { url: url.to_string(), saved_at: now, total: results.total, items: results.items.clone() };
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(anyhow::Error::from).and_then(|()| Ok(serde_json::to_vec(&saved)?)).and_then(|bytes| mandara_config::store::write_atomic(path, &bytes));
    if let Err(error) = written {
        tracing::warn!("saving the plugin store's list: {error:#}");
    }
}

/// Forgets cached searches (the next search asks GitHub again).
pub fn clear_cache() {
    SEARCH_CACHE.lock().clear();
    let _ = std::fs::remove_file(list_cache_path());
}

/// Where marketplace plugins are installed.
pub fn install_dir() -> PathBuf {
    mandara_config::paths::data_dir().join("plugins")
}

/// Every installed marketplace plugin: repository → (folder, release tag),
/// read in one pass (for listing many results without a scan per row).
pub fn installed_all() -> std::collections::HashMap<String, (PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(install_dir()) else { return Default::default() };
    entries
        .flatten()
        // Dot-named folders are installs in progress or parked versions.
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let dir = e.path();
            let src = std::fs::read_to_string(dir.join(".source")).ok()?;
            let mut lines = src.lines();
            let repo = lines.next()?.to_string();
            let tag = lines.next().unwrap_or_default().to_string();
            Some((repo, (dir, tag)))
        })
        .collect()
}

/// The installed copy of `full_name`, if any (matched by its `.source`).
pub fn installed(full_name: &str) -> Option<(PathBuf, String)> {
    let entries = std::fs::read_dir(install_dir()).ok()?;
    // Dot-named folders are installs in progress or parked versions, not plugins.
    entries.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).find_map(|dir| {
        let src = std::fs::read_to_string(dir.join(".source")).ok()?;
        let mut lines = src.lines();
        (lines.next()? == full_name).then(|| (dir.clone(), lines.next().unwrap_or_default().to_string()))
    })
}

#[derive(Deserialize)]
struct ManifestId {
    id: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Unpacks a plugin archive safely into a temporary folder (no absolute
/// paths, `..`, links or devices; size-capped) and returns it with the id.
pub(crate) fn unpack(bytes: &[u8], scratch: &Path) -> Result<(PathBuf, String), String> {
    let _ = std::fs::remove_dir_all(scratch);
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let mut archive = crate::bounded_tar::BoundedTar::new(flate2::read::GzDecoder::new(bytes));
    let mut total = 0u64;
    for (count, entry) in archive.entries().map_err(|e| e.to_string())?.enumerate() {
        if count >= MAX_ENTRIES {
            return Err(t("The plugin archive is too large").to_string());
        }
        let mut entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        // Archives may wrap everything in one top folder; strip it below.
        if path.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
            return Err(t("The plugin archive contains unsafe paths").to_string());
        }
        total = total.saturating_add(entry.size());
        if total > MAX_BYTES {
            return Err(t("The plugin archive is too large").to_string());
        }
        let dest = scratch.join(&path);
        if kind.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            entry.unpack(&dest).map_err(|e| e.to_string())?;
        }
    }
    // plugin.toml at the root or inside exactly one top-level folder (other
    // folders without one, such as `__MACOSX`, are ignored).
    let root = if scratch.join("plugin.toml").is_file() {
        scratch.to_path_buf()
    } else {
        let dirs: Vec<PathBuf> = std::fs::read_dir(scratch).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.join("plugin.toml").is_file()).collect();
        match dirs.as_slice() {
            [one] => one.clone(),
            _ => return Err(t("The plugin archive has no plugin.toml").to_string()),
        }
    };
    let text = std::fs::read_to_string(root.join("plugin.toml")).map_err(|e| e.to_string())?;
    let m: ManifestId = toml::from_str(&text).map_err(|e| tf("Invalid plugin.toml: {error}", &[("error", &e)]))?;
    if !valid_id(&m.id) {
        return Err(tf("Invalid plugin id {id}", &[("id", &m.id)]));
    }
    Ok((root, m.id))
}

/// The release's plugin archive: any asset ending in [`ASSET_SUFFIX`]
/// (case-insensitive); with several, the one named after the repository.
fn plugin_asset<'a>(assets: &'a [Asset], full_name: &str) -> Option<&'a Asset> {
    let stem = |a: &Asset| {
        let lower = a.name.to_ascii_lowercase();
        lower.strip_suffix(ASSET_SUFFIX).map(str::to_string)
    };
    let matching: Vec<&Asset> = assets.iter().filter(|a| stem(a).is_some()).collect();
    let repo = full_name.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
    let mut wanted = vec![repo.clone()];
    wanted.extend(REPO_AFFIXES.iter().filter_map(|a| repo.strip_prefix(a).or_else(|| repo.strip_suffix(a)).map(str::to_string)));
    matching.iter().find(|a| stem(a).is_some_and(|s| wanted.contains(&s))).or(matching.first()).copied()
}

/// The newest release carrying a plugin archive: `releases/latest` first,
/// then the release list (pre-releases count; drafts don't).
/// Whether `release` really belongs to `full_name`. GitHub silently
/// redirects a renamed or transferred repository, which would hand the
/// plugin to another publisher; Mandara only follows the exact repository
/// it was installed from. Only a github.com page link can show a move (an
/// answer without one, or a test server's, has nothing to compare).
fn same_repo(release: &Release, full_name: &str) -> bool {
    const GITHUB: &str = "https://github.com/";
    let page = release.html_url.to_ascii_lowercase();
    !page.starts_with(GITHUB) || page.starts_with(&format!("{GITHUB}{}/", full_name.to_ascii_lowercase()))
}

/// The `SHA256SUMS` line for `file`: its hex digest.
fn sum_for<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == file).then_some(hash.trim())
    })
}

/// Checks the archive against the release's `SHA256SUMS`. A release
/// without one is allowed (publishing it is optional, see PLUGINS.md), and
/// says so in the log; a list that doesn't name the archive is refused,
/// since such a release's checksums vouch for something else.
fn verify_archive(release: &Release, asset: &Asset, bytes: &[u8]) -> Result<(), InstallError> {
    let Some(sums) = release.assets.iter().find(|a| a.name == SUMS_FILE) else {
        tracing::info!("{}: release {} has no {SUMS_FILE}; {} is installed unchecked", release.html_url, release.tag_name, asset.name);
        return Ok(());
    };
    let text = get(&sums.browser_download_url, MAX_JSON_BYTES).map_err(String::from)?;
    check_sums(&String::from_utf8_lossy(&text), &asset.name, bytes)
}

/// `bytes` (the asset `file`) against a `SHA256SUMS` listing.
fn check_sums(sums: &str, file: &str, bytes: &[u8]) -> Result<(), InstallError> {
    let got = mandara_delta::sha256_hex(bytes);
    match sum_for(sums, file) {
        Some(want) if got.eq_ignore_ascii_case(want) => Ok(()),
        _ => Err(InstallError::Failed(tf("{file} failed verification (sha256 {got})", &[("file", &file), ("got", &got)]))),
    }
}

/// A release's checksum list (`SHA256SUMS`).
const SUMS_FILE: &str = "SHA256SUMS";

pub(crate) fn find_release(full_name: &str) -> Result<(Release, Asset), InstallError> {
    find_release_with(full_name, get)
}

fn find_release_with(full_name: &str, mut get: impl FnMut(&str, u64) -> Result<Vec<u8>, Fetch>) -> Result<(Release, Asset), InstallError> {
    let (release, asset) = find_any_release(full_name, &mut get)?;
    if !same_repo(&release, full_name) {
        return Err(InstallError::Failed(tf("{name} now points to another repository ({page}). Mandara doesn't follow moved plugins; install it again from its new home if you trust it.", &[("name", &full_name), ("page", &release.html_url)])));
    }
    Ok((release, asset))
}

fn find_any_release(full_name: &str, mut get: impl FnMut(&str, u64) -> Result<Vec<u8>, Fetch>) -> Result<(Release, Asset), InstallError> {
    let base = api_base();
    match get(&format!("{base}/repos/{full_name}/releases/latest"), MAX_JSON_BYTES) {
        Ok(body) => {
            let latest: Release = serde_json::from_slice(&body).map_err(|e| tf("Unexpected answer from GitHub: {error}", &[("error", &e)]))?;
            if let Some(asset) = plugin_asset(&latest.assets, full_name) {
                return Ok((latest.clone(), asset.clone()));
            }
        }
        Err(Fetch::NotFound) => {}
        Err(Fetch::Failed(e)) => return Err(InstallError::Failed(e)),
    }
    let body = get(&format!("{base}/repos/{full_name}/releases?per_page={RELEASES_PER_PAGE}"), MAX_JSON_BYTES).map_err(|f| match f {
        Fetch::NotFound => InstallError::NoRelease,
        Fetch::Failed(e) => InstallError::Failed(e),
    })?;
    let releases: Vec<Release> = serde_json::from_slice(&body).map_err(|e| tf("Unexpected answer from GitHub: {error}", &[("error", &e)]))?;
    let published: Vec<&Release> = releases.iter().filter(|r| !r.draft).collect();
    if published.is_empty() {
        return Err(InstallError::NoRelease);
    }
    published.iter().find_map(|r| plugin_asset(&r.assets, full_name).map(|a| ((*r).clone(), a.clone()))).ok_or(InstallError::NoAsset)
}

/// Whose plugin had an id before this install.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Before {
    /// Another publisher's, or somebody's nobody recorded. Ids come from
    /// plugin.toml, so any repository can use any id; what the person gave
    /// that plugin isn't this one's.
    Other,
    /// No trace of an earlier plugin here. The config may still have one:
    /// permissions under the id are always an earlier plugin's, while
    /// settings alone may have been written ahead of a first install.
    Unknown,
}

/// Takes back, before a plugin is put in place, what the config gives to an
/// earlier one with its id (permissions, settings). Returns once that is
/// saved: if it fails, or never returns, nothing is installed, so a plugin
/// never runs with what another one was given.
pub type TakeBack<'a> = &'a dyn Fn(&str, Before) -> Result<(), String>;

/// Which repository each plugin id was last installed from, beside the
/// installed plugins. It outlives an uninstall, like the plugin's
/// permissions, settings and stored data do.
const PUBLISHERS_FILE: &str = ".publishers.toml";

/// The record for an id whose last plugin came from no known repository.
const NOBODY: &str = "";

/// A record that can't be read is an error, and is left as it is: as an empty
/// one it would give every id to whoever installs next.
fn publishers() -> Result<toml::Table, String> {
    let path = install_dir().join(PUBLISHERS_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => text.parse().map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Who plugin `id` was last installed from, when the record says.
pub(crate) fn publisher(id: &str) -> Option<String> {
    Some(publishers().ok()?.get(id)?.as_str()?.to_string())
}

/// Held while a plugin folder in `dir`'s place is checked and replaced or
/// removed, by Studio, the shell or the command line: whose plugin is there
/// can't change in between. Never held during a download.
pub(crate) fn lock_folder(dir: &Path) -> Result<mandara_theme::templates::WriteLock, String> {
    mandara_theme::templates::WriteLock::new(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// Records that plugin `id` is `full_name`'s.
pub(crate) fn record_publisher(id: &str, full_name: &str) -> Result<(), String> {
    let path = install_dir().join(PUBLISHERS_FILE);
    let _lock = lock_folder(&path)?;
    let mut all = publishers()?;
    if all.get(id).and_then(|repo| repo.as_str()) == Some(full_name) {
        return Ok(());
    }
    all.insert(id.to_string(), full_name.into());
    mandara_config::store::write_atomic(&path, all.to_string().as_bytes()).map_err(|e| format!("{}: {e:#}", path.display()))
}

/// The repository the plugin in `dir` was installed from.
pub(crate) fn source_of(dir: &Path) -> Option<String> {
    let source = std::fs::read_to_string(dir.join(".source")).ok()?;
    source.lines().next().filter(|repo| !repo.is_empty()).map(str::to_string)
}

/// The id the plugin in `dir` declares.
fn declared_id(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).ok()?;
    toml::from_str::<ManifestId>(&text).ok().map(|m| m.id)
}

/// [`declared_id`], else the folder's name.
fn id_in(dir: &Path) -> String {
    declared_id(dir).unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// The folders in `dir` that hold a plugin called `id`, whatever their name.
fn copies_in(dir: &Path, id: &str) -> Vec<PathBuf> {
    let is_copy = |dir: &Path| declared_id(dir).is_some_and(|declared| declared == id);
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).filter(|dir| is_copy(dir)).collect()
}

/// Where plugins live besides [`install_dir`] (`mandara_plugins::wasm::plugin_dirs`).
fn development_dir() -> PathBuf {
    mandara_config::paths::data_dir().join("plugins-dev")
}

fn system_dirs() -> Vec<PathBuf> {
    let dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("mandara/plugins")).collect()
}

/// Whose plugin `id` was before `full_name` installs it, `None` when its own:
/// then permissions, settings and stored data carry on. Refuses to replace a
/// plugin that is still installed from elsewhere, or was put here by hand.
fn before(id: &str, full_name: &str) -> Result<Option<Before>, InstallError> {
    // GitHub's names don't tell upper case from lower.
    let same = |repo: &str| repo.eq_ignore_ascii_case(full_name);
    // Every copy of it, and whatever else is in the folder it goes to.
    let mut here = copies_in(&install_dir(), id);
    let dest = install_dir().join(id);
    if dest.exists() && !here.contains(&dest) {
        here.push(dest);
    }
    for dir in &here {
        let source = source_of(dir);
        if !source.as_deref().is_some_and(same) {
            let from = source.unwrap_or_else(|| dir.display().to_string());
            return Err(InstallError::Failed(tf("{plugin} is already installed from {repository}. Uninstall it first to install the one from {other}.", &[("plugin", &id), ("repository", &from), ("other", &full_name)])));
        }
    }
    // Installed from this repository: it shadows any other copy, so what its
    // id has is its own.
    if !here.is_empty() {
        return Ok(None);
    }
    // A handover to this repository that never finished: the record may
    // already name it, but nothing of it was in place, so whatever the id was
    // given meanwhile is taken back again, as the first try would have. One
    // to another repository says nothing about this one.
    if let Some((repo, before)) = handover(id)
        && same(&repo)
    {
        return Ok(Some(before));
    }
    // A distribution's copy says nothing about whose it is, and it ran while
    // none was installed.
    if system_dirs().iter().any(|dir| !copies_in(dir, id).is_empty()) {
        return Ok(Some(Before::Other));
    }
    let publishers = match publishers() {
        Ok(publishers) => publishers,
        Err(e) => {
            tracing::warn!("who plugin {id} belonged to is unknown: {e}");
            return Ok(Some(Before::Other));
        }
    };
    Ok(match publishers.get(id).and_then(|repo| repo.as_str()) {
        Some(repo) if same(repo) => None,
        Some(_) => Some(Before::Other),
        // Removed before Mandara kept the record, or a developer's own copy.
        None if storage_file(id).exists() || !copies_in(&development_dir(), id).is_empty() => Some(Before::Other),
        None => Some(Before::Unknown),
    })
}

/// Says that plugin `id` is changing hands, to which repository and from
/// what (see [`before`]): written before the record names that repository,
/// removed once a plugin of the id is in place. Dot-named, so it never reads
/// as a plugin.
fn handover_file(id: &str) -> PathBuf {
    install_dir().join(format!(".{id}.handover"))
}

/// What [`handover_file`] holds for `before`.
fn handover_text(full_name: &str, before: Before) -> String {
    let from = match before {
        Before::Other => "other",
        Before::Unknown => "unknown",
    };
    format!("{full_name}\n{from}\n")
}

/// The unfinished handover of plugin `id`: the repository it goes to, and
/// whose the id was before. Anything unreadable counts as another
/// publisher's, the safe side.
fn handover(id: &str) -> Option<(String, Before)> {
    let text = std::fs::read_to_string(handover_file(id)).ok()?;
    let mut lines = text.lines();
    let repo = lines.next()?.trim().to_string();
    let before = if lines.next() == Some("unknown") { Before::Unknown } else { Before::Other };
    Some((repo, before))
}

fn storage_file(id: &str) -> PathBuf {
    mandara_config::paths::data_dir().join("plugin-storage").join(format!("{id}.json"))
}

/// A new folder for what an earlier plugin called `id` left behind, so a new
/// publisher's can't reach it and the person still has it.
fn kept_dir(id: &str) -> Result<PathBuf, String> {
    let parent = mandara_config::paths::data_dir().join("plugin-kept").join(id);
    std::fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let mut n = 1u64;
    loop {
        let dir = parent.join(n.to_string());
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
}

/// Keeps a copy of the settings an earlier plugin called `id` had, before
/// they leave the config (see [`TakeBack`]).
pub fn keep_settings(id: &str, settings: &toml::Table) -> Result<(), String> {
    let path = kept_dir(id)?.join("settings.toml");
    mandara_config::store::write_atomic(&path, settings.to_string().as_bytes()).map_err(|e| format!("{}: {e:#}", path.display()))
}

/// Puts the files an earlier plugin called `id` left out of a new
/// publisher's reach: its private storage and the previous version kept for
/// rollback are kept elsewhere, so nothing is lost should the install stop
/// after this, and that version can't be rolled back to.
fn set_aside(id: &str) -> Result<(), String> {
    let file = storage_file(id);
    let backup = crate::self_update::plugins::rollback_path(id);
    if !file.exists() && !backup.exists() {
        return Ok(());
    }
    let kept = kept_dir(id)?;
    if file.exists() {
        std::fs::rename(&file, kept.join("storage.json")).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    if backup.exists()
        && let Err(e) = std::fs::rename(&backup, kept.join("previous-version"))
    {
        tracing::warn!("{}: {e}; dropping it instead", backup.display());
        crate::self_update::plugins::forget_rollback(id)?;
    }
    Ok(())
}

/// Installs (or updates) the newest release of `full_name` that carries a
/// plugin archive, after `vetting` admits it. Returns the plugin id and
/// version tag. What an earlier plugin had under the id goes first, unless
/// it came from the same repository: `take_back` is for the config's part.
/// Enabling it is the caller's job (Studio adds it to `plugins.enabled`).
pub fn install(full_name: &str, vetting: &Vetting, take_back: TakeBack<'_>, progress: &dyn Fn(&str)) -> Result<(String, String), InstallError> {
    install_with_policy(full_name, vetting, take_back, progress, &moderation::Remote)
}

/// Installs with an explicit policy provider. Vetting cannot override bans.
pub fn install_with_policy(full_name: &str, vetting: &Vetting, take_back: TakeBack<'_>, progress: &dyn Fn(&str), source: &dyn moderation::PolicySource) -> Result<(String, String), InstallError> {
    moderation::authorize(full_name, source)?;
    progress(t("Finding the latest release…"));
    let (release, asset) = find_release(full_name)?;
    if asset.size > MAX_BYTES {
        return Err(InstallError::Failed(t("The plugin archive is too large").to_string()));
    }
    progress(t("Downloading…"));
    let bytes = get(&asset.browser_download_url, MAX_BYTES).map_err(String::from)?;
    verify_archive(&release, &asset, &bytes)?;
    progress(t("Installing…"));
    let scratch = mandara_config::paths::cache_dir().join("marketplace").join(full_name.replace('/', "__"));
    let (root, id) = unpack(&bytes, &scratch)?;
    if asset.name.to_ascii_lowercase() != format!("{id}{ASSET_SUFFIX}") {
        tracing::info!("{full_name}: asset {} holds plugin `{id}` (the id comes from plugin.toml)", asset.name);
    }
    if let Err(e) = before(&id, full_name) {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    progress(t("Checking the plugin…"));
    if let Err(e) = vetting.admit(full_name, &release.tag_name, &root) {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    let dest = install_dir().join(&id);
    let _lock = lock_folder(&dest)?;
    // Again: something else may have been installed during the check.
    let before = before(&id, full_name)?;
    // It is written below, and a record that can't be read can't be: refused
    // now, before anything of the earlier plugin's is taken back for nothing.
    publishers()?;
    // The folder an earlier version lives in, when the plugin's id changed
    // between releases: it goes away once the new version is in place.
    let renamed = installed(full_name).map(|(dir, _)| dir).filter(|dir| *dir != dest);
    // Stage next to the destination (one filesystem, a unique name so two
    // installs never share one), then swap: the old version is parked and
    // put back if the new one can't be moved in, so a failure never
    // leaves the plugin missing or half written.
    let staging = staging_dir(&install_dir(), &id).map_err(|e| e.to_string())?;
    std::fs::rename(&root, staging.path()).or_else(|_| copy_tree(&root, staging.path())).map_err(|e| e.to_string())?;
    std::fs::write(staging.path().join(".source"), format!("{full_name}\n{}\n", release.tag_name)).map_err(|e| e.to_string())?;
    let parked = staging_dir(&install_dir(), &id).map_err(|e| e.to_string())?;
    // Before the new plugin is in place, and before anything says the id is
    // this repository's: stopped at any point, the next try does it again.
    // Marked as changing hands first, so a failed or interrupted try leaves
    // the next one to take back whatever the id was given meanwhile.
    let marker = handover_file(&id);
    // One an earlier try left already says this (see [`before`]), and a
    // rewrite could only lose it. Any other is replaced whole, never cut short.
    if let Some(before) = before
        && handover(&id).is_none_or(|(repo, _)| !repo.eq_ignore_ascii_case(full_name))
    {
        mandara_config::store::write_atomic(&marker, handover_text(full_name, before).as_bytes()).map_err(|e| format!("{}: {e:#}", marker.display()))?;
    }
    if let Some(before) = before {
        take_back(&id, before)?;
        set_aside(&id)?;
    }
    // Recorded before it is in place, and nothing is installed without the
    // record: once uninstalled, the record is all that says whose it was.
    record_publisher(&id, full_name)?;
    // What the earlier version was given stays under its old id, and so must
    // whose it is.
    let renamed = renamed.map(|old| (id_in(&old), old));
    if let Some((old_id, _)) = &renamed {
        record_publisher(old_id, full_name)?;
    }
    if let Err(e) = swap_dir(staging.path(), &dest, parked.path()) {
        // Restoration failed: persist the parked previous version so Drop
        // cannot delete the only remaining copy.
        if e.contains("kept at") {
            let _ = parked.keep();
        }
        return Err(e.into());
    }
    // In place: from now on what the id has is this repository's, also when
    // an earlier handover to another one was left unfinished. A marker that
    // stays only makes a later first install from it start clean again.
    match std::fs::remove_file(&marker) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => tracing::warn!("{}: {e}", marker.display()),
        _ => {}
    }
    if let Some((_, old)) = renamed {
        let _ = std::fs::remove_dir_all(old);
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok((id, release.tag_name))
}

/// A fresh, uniquely named folder in `parent` for a plugin being installed.
/// Dot-named, so it never reads as a plugin; removed when dropped.
pub(crate) fn staging_dir(parent: &Path, id: &str) -> std::io::Result<tempfile::TempDir> {
    std::fs::create_dir_all(parent)?;
    tempfile::Builder::new().prefix(&format!(".{id}.new.")).tempdir_in(parent)
}

/// Moves `staged` to `dest`, parking what was there in `parked` (an empty
/// folder on the same filesystem) and putting it back if the move fails.
/// When restoration also fails, the error names `parked` so the caller can
/// keep that directory instead of letting a `TempDir` delete it.
fn swap_dir(staged: &Path, dest: &Path, parked: &Path) -> Result<(), String> {
    let had_old = match std::fs::rename(dest, parked) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("{}: {e}", dest.display())),
    };
    if let Err(e) = std::fs::rename(staged, dest) {
        if had_old
            && let Err(re) = std::fs::rename(parked, dest)
        {
            return Err(format!(
                "{}: {e}; also could not restore the previous version ({re}); kept at {}",
                dest.display(),
                parked.display()
            ));
        }
        return Err(format!("{}: {e}", dest.display()));
    }
    Ok(())
}

pub(crate) fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dest = to.join(e.file_name());
        if e.file_type()?.is_dir() { copy_tree(&e.path(), &dest)? } else { std::fs::copy(e.path(), dest).map(|_| ())? }
    }
    Ok(())
}

/// Removes an installed marketplace plugin.
pub fn uninstall(full_name: &str) -> Result<String, String> {
    let _lock = lock_folder(&install_dir().join(PUBLISHERS_FILE))?;
    let (dir, _) = installed(full_name).ok_or_else(|| t("Not installed").to_string())?;
    remove(&dir, full_name)
}

/// Removes a plugin folder that came from no known repository (one copied by
/// hand, or a development copy).
pub fn uninstall_unknown(dir: &Path) -> Result<String, String> {
    let _lock = lock_folder(dir)?;
    remove(dir, NOBODY)
}

fn remove(dir: &Path, publisher: &str) -> Result<String, String> {
    let id = id_in(dir);
    // Its permissions and data stay for a reinstall, and so must whose they
    // are: without the record it stays installed, or the next plugin with
    // its id could inherit them.
    record_publisher(&id, publisher)?;
    std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    #[test]
    fn repository_names_read_as_plugin_names_and_words_find_them() {
        let listing = |name: &str| -> Listing { serde_json::from_value(serde_json::json!({ "full_name": format!("ana/{name}"), "name": name, "description": "Tonight's moon", "topics": ["mandara-plugin", "sky"], "html_url": "https://github.com/a/b", "owner": { "login": "ana" } })).unwrap() };
        for (name, title) in [("mandara-moon-phase", "Moon phase"), ("tides-mandara", "Tides"), ("mandara-", "Mandara"), ("Clock_face", "Clock face"), ("ساعة", "ساعة")] {
            assert_eq!(listing(name).title(), title);
        }
        let moon = listing("mandara-moon-phase");
        for found in ["moon", "PHASE ana", "sky", "tonight's moon", "tonights", "moon!", "ana/mandara", ""] {
            assert!(moon.matches(found), "{found}");
        }
        assert!(!moon.matches("moon tide"));
        // Searched here only when all of it is known; else GitHub is asked.
        let tides = listing("tides-mandara");
        let all = Results { items: vec![moon.clone(), tides], total: 2 };
        assert_eq!(found_in(Ok(all.clone()), "phase"), Some(Results { items: vec![moon], total: 1 }));
        assert_eq!(found_in(Ok(Results { total: 900, ..all }), "phase"), None);
        assert_eq!(found_in(Err("offline".into()), "phase"), None);
    }

    /// Issue #10: a renamed or transferred repository (GitHub redirects
    /// silently) isn't followed, and the archive matches SHA256SUMS.
    #[test]
    fn the_saved_list_answers_until_it_is_old() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache/list.json");
        let listing: Listing = serde_json::from_value(serde_json::json!({ "id": 7, "full_name": "a/b", "name": "b", "html_url": "https://github.com/a/b", "owner": { "id": 1, "login": "a" } })).unwrap();
        let list = Results { items: vec![listing], total: 1 };
        assert_eq!(saved_list(&path, "api/list", Some(100)), None);
        save_list(&path, "api/list", &list, 100);
        let hours = LIST_CACHE_TTL.as_secs();
        assert_eq!(saved_list(&path, "api/list", Some(100 + hours - 1)), Some((100, list)), "reopening the store asks nothing");
        for (url, now) in [("api/list", 100 + hours), ("api/list", 99), ("other/list", 101)] {
            assert_eq!(saved_list(&path, url, Some(now)), None, "{url} {now}");
        }
        std::fs::write(&path, "{").unwrap();
        assert_eq!(saved_list(&path, "api/list", Some(101)), None);
    }

    #[test]
    fn plugins_stay_with_their_repository_and_checksums() {
        let release = |page: &str| Release { tag_name: "v1".into(), draft: false, html_url: page.into(), assets: Vec::new() };
        assert!(same_repo(&release("https://github.com/Alice/Weather-Plus/releases/tag/v1"), "alice/weather-plus"));
        assert!(!same_repo(&release("https://github.com/mallory/weather-plus/releases/tag/v1"), "alice/weather-plus"));
        assert!(!same_repo(&release("https://github.com/alice/weather-plus-evil/releases/tag/v1"), "alice/weather-plus"));
        assert!(same_repo(&release(""), "alice/weather-plus"), "no page link, nothing to compare");
        assert!(same_repo(&release("https://example.invalid/demo/v1"), "alice/weather-plus"), "not GitHub: nothing to compare");
        let sums = "0a1b  weather.mandara.tar.gz\nffee *other.tar.gz\n";
        assert_eq!(sum_for(sums, "weather.mandara.tar.gz"), Some("0a1b"));
        assert_eq!(sum_for(sums, "other.tar.gz"), Some("ffee"));
        assert_eq!(sum_for(sums, "missing.tar.gz"), None);
    }

    /// A `SHA256SUMS` that doesn't name the archive vouches for nothing.
    #[test]
    fn checksums_must_name_the_archive_and_match() {
        let bytes = b"plugin";
        let good = mandara_delta::sha256_hex(bytes);
        assert!(check_sums(&format!("{good}  p.mandara.tar.gz\n"), "p.mandara.tar.gz", bytes).is_ok());
        assert!(check_sums(&format!("{good}  other.tar.gz\n"), "p.mandara.tar.gz", bytes).is_err(), "not listed");
        assert!(check_sums("", "p.mandara.tar.gz", bytes).is_err(), "empty list");
        assert!(check_sums(&format!("{}  p.mandara.tar.gz\n", "0".repeat(64)), "p.mandara.tar.gz", bytes).is_err(), "wrong sum");
    }

    /// An update swaps in whole, a failed swap leaves the old version where
    /// it was, and a first install has nothing to park.
    #[test]
    fn swapping_keeps_the_old_version_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (dest, parked) = (dir.path().join("moon"), dir.path().join("parked"));
        let stage = |text: &str| {
            let s = staging_dir(dir.path(), "moon").unwrap();
            std::fs::write(s.path().join("plugin.toml"), text).unwrap();
            s
        };
        std::fs::create_dir(&parked).unwrap();
        let first = stage("v1");
        swap_dir(first.path(), &dest, &parked).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("plugin.toml")).unwrap(), "v1");
        let second = stage("v2");
        swap_dir(second.path(), &dest, &parked).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("plugin.toml")).unwrap(), "v2");
        assert_eq!(std::fs::read_to_string(parked.join("plugin.toml")).unwrap(), "v1", "the old one is parked");
        std::fs::remove_dir_all(&parked).unwrap();
        std::fs::create_dir(&parked).unwrap();
        // The staged folder vanished: nothing moves in, the old one is back.
        let missing = dir.path().join("missing");
        assert!(swap_dir(&missing, &dest, &parked).is_err());
        assert_eq!(std::fs::read_to_string(dest.join("plugin.toml")).unwrap(), "v2");
        // Two stagings of one id never collide.
        assert_ne!(stage("a").path(), stage("b").path());
    }

    #[test]
    fn an_archive_with_too_many_entries_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("p/d{i}.txt")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        assert!(unpack(&archive(&files), &dir.path().join("x")).is_err());
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (path, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            builder.append_data(&mut h, path, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn unpacks_wrapped_archives_and_reads_the_id() {
        let dir = std::env::temp_dir().join(format!("mandara-mkt-{}", std::process::id()));
        let bytes = archive(&[("moon/plugin.toml", b"id = \"moon-phase\"\nname = \"Moon\"\n"), ("moon/plugin.wasm", b"\0asm"), ("moon/locales/ar.toml", b"\"Moon\" = \"\\u0642\\u0645\\u0631\"")]);
        let (root, id) = unpack(&bytes, &dir).unwrap();
        assert_eq!(id, "moon-phase");
        assert!(root.join("plugin.wasm").is_file() && root.join("locales/ar.toml").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_icon_and_cover_art() {
        let dir = std::env::temp_dir().join(format!("mandara-mkt-art-{}", std::process::id()));
        let png = b"\x89PNG\r\n\x1a\n";
        let bytes = archive(&[("moon/plugin.toml", b"id = \"moon-phase\"\nname = \"Moon\"\n"), ("moon/plugin.wasm", b"\0asm"), ("moon/icon.png", png), ("moon/cover.png", png)]);
        let (root, _) = unpack(&bytes, &dir).unwrap();
        assert_eq!(std::fs::read(root.join("icon.png")).unwrap(), png);
        assert_eq!(std::fs::read(root.join("cover.png")).unwrap(), png);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_traversal_and_bad_ids() {
        let dir = std::env::temp_dir().join(format!("mandara-mkt-bad-{}", std::process::id()));
        // tar::Builder refuses `..` itself, so craft the header by hand.
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..12].copy_from_slice(b"../evil.toml");
        h.set_size(1);
        h.set_mode(0o644);
        h.set_cksum();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        b.append(&h, &b"x"[..]).unwrap();
        let bytes = b.into_inner().unwrap().finish().unwrap();
        assert!(unpack(&bytes, &dir).is_err());
        let bad = archive(&[("plugin.toml", b"id = \"../../x\"\nname = \"x\"\n")]);
        assert!(unpack(&bad, &dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The cap counts an entry's real size, which a PAX record can set apart
    /// from the header's.
    #[test]
    fn a_pax_size_counts_toward_the_cap() {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        b.append_pax_extensions([("size", (MAX_BYTES + 1).to_string().as_bytes())]).unwrap();
        let mut h = tar::Header::new_ustar();
        h.set_path("plugin.wasm").unwrap();
        h.set_size(1);
        h.set_mode(0o644);
        h.set_cksum();
        b.get_mut().write_all(h.as_bytes()).unwrap();
        b.get_mut().write_all(b"x").unwrap();
        let bytes = b.into_inner().unwrap().finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        assert!(unpack(&bytes, &dir.path().join("scratch")).unwrap_err().contains("too large"));
    }

    #[test]
    fn search_url_uses_topic() {
        assert!(search_url("", 1).ends_with("/search/repositories?q=topic:mandara-plugin+fork:true&sort=stars&order=desc&per_page=100&page=1"));
        assert!(search_url("moon phase", 2).contains("q=moon+phase+topic:mandara-plugin+fork:true&"));
        assert!(search_url("moon", 2).ends_with("&page=2"));
        assert!(search_url("a&b=c", 1).contains("q=abc+topic"));
    }

    fn asset(name: &str) -> Asset {
        Asset { name: name.into(), browser_download_url: format!("https://example.invalid/{name}"), size: 1 }
    }

    #[test]
    fn picks_the_plugin_asset() {
        let assets = [asset("notes.txt"), asset("other.mandara.tar.gz"), asset("moon-phase.mandara.tar.gz")];
        assert_eq!(plugin_asset(&assets, "you/mandara-moon-phase").unwrap().name, "moon-phase.mandara.tar.gz");
        assert_eq!(plugin_asset(&assets, "you/moon-phase").unwrap().name, "moon-phase.mandara.tar.gz");
        // Any name works when there's one archive; the id comes from plugin.toml.
        assert_eq!(plugin_asset(&[asset("Weird.Mandara.tar.gz")], "you/x").unwrap().name, "Weird.Mandara.tar.gz");
        assert!(plugin_asset(&[asset("moon.tar.gz")], "you/moon").is_none());
    }

    #[test]
    fn flags_follow_the_checked_release() {
        let dir = std::env::temp_dir().join(format!("mandara-mkt-flags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FLAGS_FILE);
        let fail = |dir: &Path, _: &str| if dir.ends_with("bad") { Err(Finding::new(Class::Broken, "it traps")) } else { Ok(()) };
        let (strict, forced) = (Vetting { check: &fail, force: false }, Vetting { check: &fail, force: true });
        let repo = "you/mandara-x";
        // A failing release is refused and flagged for its tag.
        let err = strict.admit_at(&path, repo, "v1.2", Path::new("bad")).unwrap_err();
        assert_eq!(err, InstallError::Rejected { tag: "v1.2".into(), class: Class::Broken, reason: "it traps".into() });
        assert!(err.to_string().contains("v1.2") && err.to_string().contains("it traps"));
        assert_eq!(flags_at(&path)[repo].tag, "v1.2");
        // Forced, it installs and the warning stays on that version.
        assert_eq!(forced.admit_at(&path, repo, "v1.2", Path::new("bad")), Ok(()));
        assert!(flags_at(&path)[repo].warning().contains("v1.2"));
        // A newer release is checked afresh: failing moves the flag to it…
        assert!(strict.admit_at(&path, repo, "v1.3", Path::new("bad")).is_err());
        assert_eq!(flags_at(&path)[repo].tag, "v1.3");
        // …and passing clears it.
        assert_eq!(strict.admit_at(&path, repo, "v1.4", Path::new("good")), Ok(()));
        assert!(flags_at(&path).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ignores_stray_top_level_folders() {
        let dir = std::env::temp_dir().join(format!("mandara-mkt-stray-{}", std::process::id()));
        let bytes = archive(&[("__MACOSX/._x", b"x"), ("moon/plugin.toml", b"id = \"moon-phase\"\nname = \"Moon\"\n"), ("moon/plugin.wasm", b"\0asm")]);
        assert_eq!(unpack(&bytes, &dir).unwrap().1, "moon-phase");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
