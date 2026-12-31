//! Studio's remote catalogs: Mandara's GitHub contributors, and the GPUI
//! Universe project list from `zed-industries/awesome-gpui`.
//!
//! Every request runs on the caller's thread, never the UI thread. Results
//! are cached under the user cache directory so a later visit can paint
//! from disk while a refresh runs. Offline mode refuses the network and
//! still returns a cached copy when one exists.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

/// How long a cached catalog stays fresh.
const CACHE_TTL: Duration = Duration::from_secs(SECONDS_PER_DAY);
/// Contributor pages are 100 entries; stop after this many pages.
const MAX_CONTRIBUTOR_PAGES: u32 = 20;
/// How far back About looks for commit authors and co-authors GitHub's
/// contributor graph has not listed yet. A busy month is about a thousand
/// commits, and a co-author from last week can sit past the first 500.
const CONTRIBUTOR_LOOKBACK: Duration = Duration::from_secs(30 * SECONDS_PER_DAY);
/// Commits keep the date they were written: how far before the last answer
/// a later read looks for ones merged since.
const CONTRIBUTOR_OVERLAP: Duration = Duration::from_secs(7 * SECONDS_PER_DAY);
/// Commit pages fetched while looking back (100 commits each). Twenty
/// pages covers a busy month with room to spare.
const MAX_COMMIT_PAGES: u32 = 20;
/// GitHub answers 202 while it rebuilds the contributor list.
const CONTRIBUTOR_RETRY: Duration = Duration::from_millis(400);
/// Contributors returned to Studio, after bots are removed.
const MAX_CONTRIBUTORS: usize = 400;
/// Projects kept from the awesome-gpui archive.
const MAX_PROJECTS: usize = 2_000;
/// Zip download ceiling.
const MAX_ZIP_BYTES: u64 = 32 * 1024 * 1024;
/// One project file ceiling.
const MAX_PROJECT_BYTES: u64 = 64 * 1024;
/// One remote picture ceiling. Some projects' screenshots are full-size
/// PNGs a little over 4 MiB; decoding stays bounded by the picture's
/// pixel count (`plugin_art::bytes_thumb`), not by this.
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
/// The picture cache on disk (GPUI Universe banners and icons,
/// contributors' avatars) stays within this many bytes and files: the
/// pictures used longest ago go first. Room for the whole catalog about
/// twice over (it held 759 pictures in 193 MiB in December 2026): an LRU
/// cache smaller than one scroll through the page would drop the first
/// screens' pictures for the later ones and download them again on every
/// visit.
const ART_CACHE_MAX_BYTES: u64 = 384 * 1024 * 1024;
const ART_CACHE_MAX_FILES: usize = 1_500;
/// New pictures written between two prunes of the cache (each one reads
/// the whole folder); the first download of a run prunes.
const PRUNE_EVERY_WRITES: usize = 16;
/// Redirects an image download may follow, each checked as https.
const MAX_IMAGE_REDIRECTS: usize = 5;
/// The answer to `If-None-Match` for a picture that didn't change.
const NOT_MODIFIED: u16 = 304;
/// JSON response ceiling.
const MAX_JSON_BYTES: u64 = 2 * 1024 * 1024;
/// Request timeout for remote catalog and picture fetches.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Logins that are automation, not people.
const BOT_LOGINS: &[&str] = &[
    "dependabot[bot]",
    "renovate[bot]",
    "coderabbitai[bot]",
    "github-actions[bot]",
    "cursoragent",
    "claude",
    "codex",
    "codebuff-team",
];

/// One person on the About page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contributor {
    pub login: String,
    pub contributions: u64,
    #[serde(default)]
    pub avatar_url: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub kind: String,
}

/// One GPUI project from the awesome list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniverseProject {
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub repo_url: String,
    #[serde(default)]
    pub website_url: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub screenshot: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Serialize, Deserialize)]
struct Cached<T> {
    saved_at: u64,
    items: T,
}

#[derive(Deserialize)]
struct ApiContributor {
    login: String,
    #[serde(default)]
    contributions: u64,
    #[serde(default)]
    avatar_url: String,
    #[serde(default)]
    html_url: String,
    #[serde(default, rename = "type")]
    kind: String,
}

/// Last saved contributor list, even when it is older than the cache TTL.
pub fn contributors_cached() -> Option<Vec<Contributor>> {
    read_any::<Vec<Contributor>>(&cache_file("contributors.json"))
}

/// Contributors of `theHamdiz/mandara`, bots removed, most contributions first.
/// Asks GitHub at most once a day ([`CACHE_TTL`]), whatever screen is
/// opened: the names change slowly, and a full read takes many requests.
pub fn contributors() -> Result<Vec<Contributor>, String> {
    let path = cache_file("contributors.json");
    if let Some(items) = read_fresh::<Vec<Contributor>>(&path) {
        return Ok(items);
    }
    match fetch_contributors(read_any(&path).unwrap_or_default()) {
        Ok(items) => {
            write_cache(&path, &items);
            Ok(items)
        }
        Err(error) => read_any::<Vec<Contributor>>(&path).ok_or(error),
    }
}

/// GPUI projects from the awesome-gpui `projects` directory.
pub fn universe() -> Result<Vec<UniverseProject>, String> {
    let path = cache_file("gpui-universe.json");
    if let Some(items) = read_fresh::<Vec<UniverseProject>>(&path) {
        return Ok(items);
    }
    match fetch_universe() {
        Ok(items) => {
            write_cache(&path, &items);
            Ok(items)
        }
        Err(error) => read_any::<Vec<UniverseProject>>(&path).ok_or(error),
    }
}

/// Downloads one https picture. Returns the bytes, or an error.
pub fn image_bytes(url: &str) -> Result<Vec<u8>, String> {
    if !safe_https(url) {
        return Err(mandara_i18n::t("Unsupported image address").into());
    }
    let path = image_cache_path(url);
    if let Some(bytes) = saved_image(&path) {
        return Ok(bytes);
    }
    let bytes = get_image(url, MAX_IMAGE_BYTES, None)?.bytes.unwrap_or_default();
    save_image(&path, &bytes);
    Ok(bytes)
}

/// The picture saved at `path`, if there is one.
fn saved_image(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok().filter(|bytes| !bytes.is_empty() && bytes.len() as u64 <= MAX_IMAGE_BYTES)?;
    // Used now: the last to go when the cache is over its limits.
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(bytes)
}

/// Whether the picture was written.
fn save_image(path: &Path, bytes: &[u8]) -> bool {
    static WRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Some(parent) = path.parent() else { return false };
    let _ = std::fs::create_dir_all(parent);
    let write = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Beside it first: a full disk must not cost the picture that is there.
    let part = path.with_extension(format!("{}-{write}.part", std::process::id()));
    let written = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path)).is_ok();
    if !written {
        let _ = std::fs::remove_file(&part);
    }
    if written && prune_due(write) {
        prune_art_cache(parent, ART_CACHE_MAX_BYTES, ART_CACHE_MAX_FILES);
    }
    written
}

/// The contributor's picture as last saved, to show before
/// [`avatar_update`] asks whether it is still theirs.
pub fn avatar_saved(url: &str) -> Option<Vec<u8>> {
    saved_image(&image_cache_path(url))
}

/// The contributor's picture when it isn't saved yet or changed since.
/// `None` can also mean that another request saved it just now: read
/// [`avatar_saved`] again if nothing is shown. GitHub keeps the address when
/// someone changes theirs, so it is asked about again, at most once a day
/// ([`CACHE_TTL`]).
pub fn avatar_update(url: &str) -> Result<Option<Vec<u8>>, String> {
    if !safe_https(url) {
        return Err(mandara_i18n::t("Unsupported image address").into());
    }
    update_image(&image_cache_path(url), |etag| get_image(url, MAX_IMAGE_BYTES, etag))
}

/// Asks `fetch` for the picture saved at `path`, with the tag its server
/// gave it. A file beside it keeps that tag and, as its own time, when the
/// picture was last asked about.
fn update_image(path: &Path, fetch: impl FnOnce(Option<&str>) -> Result<Picture, String>) -> Result<Option<Vec<u8>>, String> {
    let checked = path.with_extension("checked");
    let saved = saved_image(path);
    if saved.is_some()
        && let Ok(age) = std::fs::metadata(&checked).and_then(|meta| meta.modified()).map(|at| at.elapsed())
        && age.is_ok_and(|age| age < CACHE_TTL)
    {
        return Ok(None);
    }
    let etag = saved.as_ref().and_then(|_| std::fs::read_to_string(&checked).ok()).filter(|etag| !etag.is_empty());
    let picture = fetch(etag.as_deref())?;
    // The old tag still holds for a picture that wasn't sent again. One that
    // was sent has its own, or none.
    let etag = picture.etag.or(etag.filter(|_| picture.bytes.is_none())).unwrap_or_default();
    let new = picture.bytes.filter(|bytes| saved.as_ref() != Some(bytes));
    if new.is_some() {
        // Never the old tag beside the new picture, wherever this stops.
        let _ = std::fs::remove_file(&checked);
    }
    // An unsaved picture keeps no tag, or the older one would stay for good.
    if new.as_ref().is_none_or(|bytes| save_image(path, bytes)) {
        let _ = std::fs::write(&checked, etag);
    }
    Ok(new)
}

/// Whether the picture written after `written` others prunes the cache:
/// the first, then every [`PRUNE_EVERY_WRITES`]th.
fn prune_due(written: usize) -> bool {
    written.is_multiple_of(PRUNE_EVERY_WRITES)
}

/// Deletes the pictures used longest ago from `dir` until it holds at
/// most `max_bytes` in at most `max_files` files. Runs after every
/// [`PRUNE_EVERY_WRITES`] new downloads (a folder of `stat`s, off the UI
/// thread); one prune at a time.
fn prune_art_cache(dir: &Path, max_bytes: u64, max_files: usize) {
    static PRUNING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = PRUNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let files = entries.filter_map(|entry| {
        let entry = entry.ok()?;
        let meta = entry.metadata().ok()?;
        meta.is_file().then(|| (entry.path(), meta.len(), meta.modified().unwrap_or(UNIX_EPOCH)))
    });
    for path in over_limits(files.collect(), max_bytes, max_files) {
        let _ = std::fs::remove_file(path);
    }
}

/// The files to delete so the rest fit `max_bytes` and `max_files`: the
/// most recently used are kept, the others go oldest first.
fn over_limits(mut files: Vec<(PathBuf, u64, SystemTime)>, max_bytes: u64, max_files: usize) -> Vec<PathBuf> {
    files.sort_unstable_by_key(|file| std::cmp::Reverse(file.2));
    let mut kept_bytes = 0u64;
    let mut kept = 0usize;
    files
        .into_iter()
        .filter_map(|(path, len, _)| {
            if kept < max_files && kept_bytes.saturating_add(len) <= max_bytes {
                kept += 1;
                kept_bytes += len;
                None
            } else {
                Some(path)
            }
        })
        .collect()
}

/// Keeps human contributors and drops automation accounts.
pub fn keep_people(raw: Vec<Contributor>) -> Vec<Contributor> {
    let mut out: Vec<Contributor> = raw
        .into_iter()
        .filter(|c| !c.login.is_empty() && !is_bot(&c.login, &c.kind) && !is_assistant(&c.login))
        .collect();
    out.sort_by(|a, b| {
        b.contributions
            .cmp(&a.contributions)
            .then_with(|| a.login.cmp(&b.login))
    });
    out.truncate(MAX_CONTRIBUTORS);
    out
}

/// Adds commit counts that arrived on separate GitHub pages. The same
/// login on two pages is one person, and both pages' commits count.
pub fn combine_commit_authors(people: Vec<Contributor>) -> Vec<Contributor> {
    let mut by_login: std::collections::BTreeMap<String, Contributor> =
        std::collections::BTreeMap::new();
    for person in people {
        if person.login.is_empty()
            || is_bot(&person.login, &person.kind)
            || is_assistant(&person.login)
        {
            continue;
        }
        let key = person.login.to_ascii_lowercase();
        by_login
            .entry(key)
            .and_modify(|have| {
                have.contributions = have.contributions.saturating_add(person.contributions);
                if have.avatar_url.is_empty() {
                    have.avatar_url = person.avatar_url.clone();
                }
                if have.html_url.is_empty() {
                    have.html_url = person.html_url.clone();
                }
            })
            .or_insert(person);
    }
    by_login.into_values().collect()
}

/// Adds people who committed but are missing from GitHub's contributor
/// list, counting the commits seen on the pages that were fetched.
pub fn merge_commit_authors(
    listed: Vec<Contributor>,
    commits: Vec<Contributor>,
) -> Vec<Contributor> {
    let mut by_login: std::collections::BTreeMap<String, Contributor> = listed
        .into_iter()
        .map(|c| (c.login.to_ascii_lowercase(), c))
        .collect();
    for person in commits {
        if person.login.is_empty()
            || is_bot(&person.login, &person.kind)
            || is_assistant(&person.login)
        {
            continue;
        }
        let key = person.login.to_ascii_lowercase();
        by_login
            .entry(key)
            .and_modify(|have| {
                if have.contributions == 0 {
                    have.contributions = person.contributions;
                }
                if have.avatar_url.is_empty() {
                    have.avatar_url = person.avatar_url.clone();
                }
                if have.html_url.is_empty() {
                    have.html_url = person.html_url.clone();
                }
            })
            .or_insert(person);
    }
    keep_people(by_login.into_values().collect())
}

/// Parses one contributors API page.
pub fn parse_contributor_page(bytes: &[u8]) -> Result<Vec<Contributor>, String> {
    let page: Vec<ApiContributor> = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    Ok(page
        .into_iter()
        .filter(|c| !c.login.is_empty())
        .map(|c| Contributor {
            login: c.login,
            contributions: c.contributions,
            avatar_url: c.avatar_url,
            html_url: c.html_url,
            kind: c.kind,
        })
        .collect())
}

/// Parses one awesome-gpui project file. Nameless records are dropped.
pub fn parse_project(bytes: &[u8]) -> Option<UniverseProject> {
    let mut project: UniverseProject = serde_json::from_slice(bytes).ok()?;
    project.name = project.name.trim().to_string();
    if project.name.is_empty() {
        return None;
    }
    if project.category.trim().is_empty() {
        project.category = "Apps".into();
    }
    Some(project)
}

/// Reads project JSON files from an awesome-gpui zip archive.
pub fn projects_from_zip(bytes: &[u8]) -> Result<Vec<UniverseProject>, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        if out.len() >= MAX_PROJECTS {
            break;
        }
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = file.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if !is_project_entry(&name) || file.size() > MAX_PROJECT_BYTES {
            continue;
        }
        let mut body = Vec::new();
        file.by_ref()
            .take(MAX_PROJECT_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|e| e.to_string())?;
        if body.len() as u64 > MAX_PROJECT_BYTES {
            continue;
        }
        if let Some(project) = parse_project(&body) {
            out.push(project);
        }
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

/// Link that opens a project: its repository, otherwise its website.
pub fn project_link(project: &UniverseProject) -> Option<&str> {
    let repo = project.repo_url.trim();
    if repo.starts_with("https://") {
        return Some(repo);
    }
    let site = project.website_url.trim();
    site.starts_with("https://").then_some(site)
}

/// Whether every search word appears in the name, description, category or repository.
pub fn universe_matches(project: &UniverseProject, query: &str) -> bool {
    let hay = format!(
        "{} {} {} {}",
        project.name, project.description, project.category, project.repo_url
    )
    .to_lowercase();
    query
        .split_whitespace()
        .all(|term| hay.contains(&term.to_lowercase()))
}

/// Projects matching `query`, in catalog order, at most `limit`.
pub fn search_universe<'a>(
    projects: &'a [UniverseProject],
    query: &str,
    limit: usize,
) -> Vec<&'a UniverseProject> {
    projects
        .iter()
        .filter(|project| universe_matches(project, query))
        .take(limit)
        .collect()
}

/// Like [`search_universe`], but skips projects with no HTTPS link to open.
pub fn search_universe_linked<'a>(
    projects: &'a [UniverseProject],
    query: &str,
    limit: usize,
) -> Vec<&'a UniverseProject> {
    projects
        .iter()
        .filter(|project| universe_matches(project, query) && project_link(project).is_some())
        .take(limit)
        .collect()
}

/// Whether `url` is a repository, website or new-issue link of a project in `projects`.
pub fn catalog_link(projects: &[UniverseProject], url: &str) -> bool {
    let url = url.trim();
    url.starts_with("https://")
        && projects.iter().any(|project| {
            project.repo_url.trim() == url
                || project.website_url.trim() == url
                || issues_url(&project.repo_url).as_deref() == Some(url)
        })
}

/// Issue page for a repository URL, when one can be formed.
pub fn issues_url(repo_url: &str) -> Option<String> {
    let trimmed = repo_url.trim().trim_end_matches('/');
    if !(trimmed.starts_with("https://github.com/")
        || trimmed.starts_with("https://www.github.com/"))
    {
        return None;
    }
    Some(format!("{trimmed}/issues/new"))
}

fn is_bot(login: &str, kind: &str) -> bool {
    kind.eq_ignore_ascii_case("bot")
        || login.to_ascii_lowercase().ends_with("[bot]")
        || BOT_LOGINS.iter().any(|bot| bot.eq_ignore_ascii_case(login))
}

fn is_project_entry(name: &str) -> bool {
    let Some((_, rest)) = name.split_once("/projects/") else {
        return false;
    };
    !rest.contains('/') && rest.ends_with(".json") && !rest.starts_with('.')
}

/// Where [`CommitCounts`] are kept, beside the contributor list.
const COMMIT_COUNTS_FILE: &str = "contributor-commits.json";

/// The people on the commits read so far, each commit counted once.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct CommitCounts {
    /// When every commit page was last read. A failed read leaves it, so
    /// the next one goes back as far.
    read_at: u64,
    /// The time that read went back to.
    since: u64,
    /// The commits of that read. A read that starts no earlier can only
    /// bring back these.
    seen: std::collections::BTreeSet<String>,
    people: Vec<Contributor>,
}

impl CommitCounts {
    /// The counts before the first read, with the people an earlier
    /// version found (they would be missed once their commits are older
    /// than [`CONTRIBUTOR_LOOKBACK`]).
    fn including(self, known: Vec<Contributor>) -> Self {
        let mut by_login: std::collections::BTreeMap<String, Contributor> = known.into_iter().map(|c| (c.login.to_ascii_lowercase(), c)).collect();
        for person in self.people {
            by_login.entry(person.login.to_ascii_lowercase()).and_modify(|have| have.contributions = have.contributions.max(person.contributions)).or_insert(person);
        }
        Self { people: by_login.into_values().collect(), ..self }
    }

    /// The counts after a later read. One that goes further back (the clock
    /// was set back) may bring commits that are counted but no longer in
    /// `seen`: it is counted afresh, and nobody's count goes down.
    fn followed_by(self, commits: Vec<ApiCommit>, since: u64, now: u64) -> Self {
        if since >= self.since { self.with_read(commits, since, now) } else { Self::default().with_read(commits, since, now).including(self.people) }
    }

    /// These counts with the commits of a complete read added.
    fn with_read(mut self, commits: Vec<ApiCommit>, since: u64, now: u64) -> Self {
        let seen = commits.iter().map(|c| c.sha.clone()).collect();
        let new = commits.into_iter().filter(|c| !self.seen.contains(&c.sha)).collect();
        self.people.extend(commit_authors(new));
        Self { read_at: now, since, seen, people: combine_commit_authors(self.people) }
    }
}

/// GitHub's contributor list and the people on recent commits. After the
/// first read of [`CONTRIBUTOR_LOOKBACK`], only the commits since the last
/// one (and [`CONTRIBUTOR_OVERLAP`]) are read. `known` is the last list.
fn fetch_contributors(known: Vec<Contributor>) -> Result<Vec<Contributor>, String> {
    let mut all = Vec::new();
    for page in 1..=MAX_CONTRIBUTOR_PAGES {
        let url = format!(
            "https://api.github.com/repos/theHamdiz/mandara/contributors?per_page=100&page={page}&anon=0"
        );
        let bytes = get_contributors_page(&url)?;
        let parsed = parse_contributor_page(&bytes)?;
        let n = parsed.len();
        all.extend(parsed);
        if n < 100 {
            break;
        }
    }
    let listed = keep_people(all);
    // The graph alone would drop co-authors a previous read already found:
    // those stay, also when the commits can't be read this time.
    let path = cache_file(COMMIT_COUNTS_FILE);
    let saved = read_any::<CommitCounts>(&path);
    let now = now_secs();
    let since = commits_since(saved.as_ref().map(|c| c.read_at), now);
    let people = match fetch_commits(since) {
        Ok(commits) => {
            let counts = match saved {
                Some(saved) => saved.followed_by(commits, since, now),
                None => CommitCounts::default().with_read(commits, since, now).including(known),
            };
            write_cache(&path, &counts);
            counts.people
        }
        Err(error) => {
            tracing::info!("reading recent commit authors: {error}");
            saved.map_or(known, |saved| saved.people)
        }
    };
    Ok(merge_commit_authors(listed, people))
}

fn get_contributors_page(url: &str) -> Result<Vec<u8>, String> {
    match get_status(url, MAX_JSON_BYTES, "application/vnd.github+json")? {
        (202, _) => {
            std::thread::sleep(CONTRIBUTOR_RETRY);
            let (status, bytes) = get_status(url, MAX_JSON_BYTES, "application/vnd.github+json")?;
            if (200..300).contains(&status) {
                Ok(bytes)
            } else {
                Err(mandara_i18n::tf(
                    "The request failed ({status})",
                    &[("status", &status.to_string())],
                ))
            }
        }
        (status, bytes) if (200..300).contains(&status) => Ok(bytes),
        (status, _) => Err(mandara_i18n::tf(
            "The request failed ({status})",
            &[("status", &status.to_string())],
        )),
    }
}

#[derive(Deserialize)]
struct ApiCommit {
    #[serde(default)]
    sha: String,
    #[serde(default)]
    author: Option<ApiContributor>,
    #[serde(default)]
    commit: ApiCommitBody,
}

#[derive(Default, Deserialize)]
struct ApiCommitBody {
    #[serde(default)]
    message: String,
}

/// People named on `commits`, with how many of them they made. GitHub's
/// contributor graph ignores co-authors, so `Co-authored-by` lines count
/// too. Automation and coding-assistant trailers are dropped.
fn commit_authors(commits: Vec<ApiCommit>) -> Vec<Contributor> {
    let mut counts: std::collections::BTreeMap<String, Contributor> =
        std::collections::BTreeMap::new();
    for commit in commits {
        // One commit counts once per person, even when the author is also
        // named on a Co-authored-by line or the trailer is repeated.
        let mut seen = std::collections::BTreeSet::new();
        if let Some(author) = commit.author
            && !author.login.is_empty()
            && seen.insert(author.login.to_ascii_lowercase())
        {
            bump_author(
                &mut counts,
                author.login,
                author.avatar_url,
                author.html_url,
                author.kind,
            );
        }
        for person in coauthors(&commit.commit.message) {
            if !seen.insert(person.login.to_ascii_lowercase()) {
                continue;
            }
            bump_author(
                &mut counts,
                person.login,
                person.avatar_url,
                person.html_url,
                person.kind,
            );
        }
    }
    counts.into_values().collect()
}

fn bump_author(
    counts: &mut std::collections::BTreeMap<String, Contributor>,
    login: String,
    avatar_url: String,
    html_url: String,
    kind: String,
) {
    if login.is_empty() || is_bot(&login, &kind) || is_assistant(&login) {
        return;
    }
    let key = login.to_ascii_lowercase();
    counts
        .entry(key)
        .and_modify(|c| c.contributions = c.contributions.saturating_add(1))
        .or_insert(Contributor {
            login,
            contributions: 1,
            avatar_url,
            html_url,
            kind,
        });
}

/// Coding assistants that show up on `Co-authored-by` trailers.
fn is_assistant(login: &str) -> bool {
    matches!(
        login.to_ascii_lowercase().as_str(),
        "claude" | "grok" | "codex" | "copilot" | "cursor" | "cursoragent" | "anthropic" | "openai"
    )
}

/// GitHub logins from `Co-authored-by` trailers. A noreply address
/// `id+login@users.noreply.github.com` carries the login; other addresses
/// are skipped because they are not a GitHub account.
fn coauthors(message: &str) -> Vec<Contributor> {
    let mut out = Vec::new();
    for line in message.lines() {
        let line = line.trim();
        let Some(rest) = line
            .strip_prefix("Co-authored-by:")
            .or_else(|| line.strip_prefix("Co-Authored-By:"))
            .or_else(|| line.strip_prefix("co-authored-by:"))
        else {
            continue;
        };
        let Some(login) = noreply_login(rest) else {
            continue;
        };
        if is_bot(&login, "User") || is_assistant(&login) {
            continue;
        }
        out.push(Contributor {
            html_url: format!("https://github.com/{login}"),
            avatar_url: format!("https://github.com/{login}.png"),
            login,
            contributions: 1,
            kind: "User".into(),
        });
    }
    out
}

fn noreply_login(rest: &str) -> Option<String> {
    let email = rest.rsplit_once('<')?.1.strip_suffix('>')?.trim();
    let local = email.strip_suffix("@users.noreply.github.com")?;
    let login = local
        .rsplit_once('+')
        .map(|(_, login)| login)
        .unwrap_or(local);
    let login = login.trim();
    (!login.is_empty()
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then(|| login.to_string())
}

/// Since when commits are read: the answer `saved_at` and its overlap, at
/// most the lookback.
fn commits_since(saved_at: Option<u64>, now: u64) -> u64 {
    let month = now.saturating_sub(CONTRIBUTOR_LOOKBACK.as_secs());
    saved_at.map_or(month, |at| at.min(now).saturating_sub(CONTRIBUTOR_OVERLAP.as_secs()).max(month))
}

/// `secs` as the UTC timestamp GitHub's `since` filter accepts.
fn since_stamp(secs: u64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn commit_page_url(page: u32, since: &str) -> String {
    format!(
        "https://api.github.com/repos/theHamdiz/mandara/commits?per_page=100&page={page}&since={since}"
    )
}

/// Every commit since `since`, up to [`MAX_COMMIT_PAGES`]. One page that
/// can't be read fails the whole read.
fn fetch_commits(since: u64) -> Result<Vec<ApiCommit>, String> {
    let since = since_stamp(since);
    let mut all = Vec::new();
    for page in 1..=MAX_COMMIT_PAGES {
        let bytes = get(&commit_page_url(page, &since), MAX_JSON_BYTES, "application/vnd.github+json")?;
        let commits: Vec<ApiCommit> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        // A short page is the last one.
        let last = commits.len() < 100;
        all.extend(commits);
        if last {
            break;
        }
    }
    Ok(all)
}

fn fetch_universe() -> Result<Vec<UniverseProject>, String> {
    let bytes = get(
        "https://codeload.github.com/zed-industries/awesome-gpui/zip/refs/heads/main",
        MAX_ZIP_BYTES,
        "*/*",
    )?;
    let projects = projects_from_zip(&bytes)?;
    if projects.is_empty() {
        return Err(mandara_i18n::t("The GPUI project list was empty").into());
    }
    Ok(projects)
}

/// A picture as its server answered.
struct Picture {
    /// `None`: still the one with the tag that was asked about.
    bytes: Option<Vec<u8>>,
    etag: Option<String>,
}

/// `etag`: the tag of the copy at hand, to be sent only a newer one.
fn get_image(url: &str, limit: u64, etag: Option<&str>) -> Result<Picture, String> {
    crate::offline::check()?;
    let agent: ureq::Agent = mandara_install::http::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut current = url.to_string();
    for _ in 0..=MAX_IMAGE_REDIRECTS {
        if !safe_https(&current) {
            return Err(mandara_i18n::t("Unsupported image address").into());
        }
        let mut request = agent
            .get(&current)
            .header(
                "User-Agent",
                concat!("mandara-shell/", env!("CARGO_PKG_VERSION")),
            )
            .header("Accept", "*/*");
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let mut response = request.call().map_err(|e| e.to_string())?;
        if etag.is_some() && response.status().as_u16() == NOT_MODIFIED {
            return Ok(Picture { bytes: None, etag: None });
        }
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    mandara_i18n::t("The picture redirected without an address").to_string()
                })?;
            current = next_image_url(&current, location)?;
            continue;
        }
        if !response.status().is_success() {
            return Err(mandara_i18n::tf(
                "The request failed ({status})",
                &[("status", &response.status().to_string())],
            ));
        }
        let etag = response.headers().get("etag").and_then(|value| value.to_str().ok()).map(str::to_string);
        let mut out = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .reader()
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        return Ok(Picture { bytes: Some(out), etag });
    }
    Err(mandara_i18n::t("The picture redirected too many times").into())
}

fn next_image_url(current: &str, location: &str) -> Result<String, String> {
    let next = url::Url::parse(current)
        .and_then(|base| base.join(location))
        .map_err(|_| mandara_i18n::t("Unsupported image address").to_string())?;
    let next = next.to_string();
    if safe_https(&next) {
        Ok(next)
    } else {
        Err(mandara_i18n::t("Unsupported image address").into())
    }
}

fn get(url: &str, limit: u64, accept: &str) -> Result<Vec<u8>, String> {
    let (status, bytes) = get_status(url, limit, accept)?;
    if (200..300).contains(&status) {
        Ok(bytes)
    } else {
        Err(mandara_i18n::tf(
            "The request failed ({status})",
            &[("status", &status.to_string())],
        ))
    }
}

fn get_status(url: &str, limit: u64, accept: &str) -> Result<(u16, Vec<u8>), String> {
    crate::offline::check()?;
    let agent: ureq::Agent = mandara_install::http::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header(
            "User-Agent",
            concat!("mandara-shell/", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", accept)
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let mut out = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .reader()
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    Ok((status, out))
}

fn safe_https(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.contains('@') || host.contains(':') {
        return false;
    }
    let host = host.to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host == "[::1]"
    {
        return false;
    }
    !private_v4(&host)
}

fn private_v4(host: &str) -> bool {
    let mut parts = [0u8; 4];
    let mut count = 0usize;
    for piece in host.split('.') {
        if count == 4 {
            return false;
        }
        let Ok(value) = piece.parse::<u8>() else {
            return false;
        };
        parts[count] = value;
        count += 1;
    }
    if count != 4 {
        return false;
    }
    let [a, b, _, _] = parts;
    a == 0
        || a == 10
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..128).contains(&b))
}

fn cache_file(name: &str) -> PathBuf {
    mandara_config::paths::cache_dir().join("studio").join(name)
}

fn image_cache_path(url: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(url.as_bytes());
    let mut name = String::with_capacity(64);
    for byte in digest {
        name.push_str(&format!("{byte:02x}"));
    }
    mandara_config::paths::cache_dir()
        .join("studio")
        .join("art")
        .join(name)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_fresh<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    read_fresh_for(path, CACHE_TTL)
}

fn read_fresh_for<T: for<'de> Deserialize<'de>>(path: &Path, ttl: Duration) -> Option<T> {
    let cached: Cached<T> = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (now_secs().saturating_sub(cached.saved_at) < ttl.as_secs()).then_some(cached.items)
}

fn read_any<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    read_saved(path).map(|cached: Cached<T>| cached.items)
}

fn read_saved<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<Cached<T>> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_cache<T: Serialize>(path: &Path, items: &T) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let cached = Cached {
        saved_at: now_secs(),
        items,
    };
    if let Ok(bytes) = serde_json::to_vec(&cached) {
        let _ = std::fs::write(path, bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authors_of(bytes: &[u8]) -> Result<Vec<Contributor>, String> {
        serde_json::from_slice(bytes).map(commit_authors).map_err(|e| e.to_string())
    }
    use std::io::Write;

    #[test]
    fn the_picture_cache_keeps_the_newest_within_its_limits() {
        let at = |secs: u64| UNIX_EPOCH + Duration::from_secs(secs);
        let files = vec![
            (PathBuf::from("old"), 30, at(1)),
            (PathBuf::from("new"), 30, at(9)),
            (PathBuf::from("mid"), 30, at(5)),
            (PathBuf::from("huge"), 100, at(7)),
        ];
        // By bytes: the newest that fit stay; one too big to fit goes even
        // though it is newer than some that stay.
        let mut gone = over_limits(files.clone(), 70, 10);
        gone.sort();
        assert_eq!(gone, vec![PathBuf::from("huge"), PathBuf::from("old")]);
        // By count: only the two used last stay.
        let mut gone = over_limits(files.clone(), 1_000, 2);
        gone.sort();
        assert_eq!(gone, vec![PathBuf::from("mid"), PathBuf::from("old")]);
        assert!(over_limits(files, 1_000, 10).is_empty(), "within both limits nothing goes");
    }

    /// The whole catalog's pictures fit, so scrolling the page never evicts
    /// the first screens' pictures to make room for the later ones.
    #[test]
    fn the_picture_cache_holds_the_whole_catalog() {
        let at = |secs: u64| UNIX_EPOCH + Duration::from_secs(secs);
        // The catalog in December 2026: 759 pictures, 193 MiB.
        let files: Vec<_> = (0..759u64).map(|i| (PathBuf::from(i.to_string()), 267 * 1024, at(i))).collect();
        assert!(over_limits(files, ART_CACHE_MAX_BYTES, ART_CACHE_MAX_FILES).is_empty());
        // Pruned once per batch of downloads, starting with the first.
        assert!(prune_due(0));
        assert!((1..PRUNE_EVERY_WRITES).all(|n| !prune_due(n)));
        assert!(prune_due(PRUNE_EVERY_WRITES));
    }

    #[test]
    fn pruning_the_picture_cache_deletes_the_least_recently_used_files() {
        let dir = std::env::temp_dir().join(format!("mandara-art-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, name) in ["a", "b", "c"].iter().enumerate() {
            let path = dir.join(name);
            std::fs::write(&path, [0u8; 10]).unwrap();
            std::fs::File::open(&path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(100 + n as u64)).unwrap();
        }
        // "a" was used again just now: it outlives "b".
        std::fs::File::open(dir.join("a")).unwrap().set_modified(SystemTime::now()).unwrap();
        prune_art_cache(&dir, 20, 10);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, vec!["a".to_string(), "c".to_string()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// GitHub keeps an avatar's address when the picture changes: it is
    /// asked about once a day, and a failed question keeps the saved one.
    #[test]
    fn a_changed_avatar_replaces_the_saved_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("face");
        let old = || std::fs::File::open(path.with_extension("checked")).unwrap().set_modified(SystemTime::now() - CACHE_TTL).unwrap();
        let answer = |bytes: Option<&[u8]>, etag: Option<&str>| Ok(Picture { bytes: bytes.map(Into::into), etag: etag.map(Into::into) });

        // An earlier version saved it without a tag.
        std::fs::write(&path, b"first").unwrap();
        let ask = |etag: Option<&str>| {
            assert_eq!(etag, None);
            answer(Some(b"second"), Some("\"2\""))
        };
        assert_eq!(update_image(&path, ask), Ok(Some(b"second".to_vec())));
        assert_eq!(saved_image(&path), Some(b"second".to_vec()));
        assert_eq!(update_image(&path, |_| unreachable!("asked today")), Ok(None));

        old();
        assert!(update_image(&path, |_| Err("offline".into())).is_err());
        assert_eq!(saved_image(&path), Some(b"second".to_vec()));
        let ask = |etag: Option<&str>| {
            assert_eq!(etag, Some("\"2\""));
            answer(None, None)
        };
        assert_eq!(update_image(&path, ask), Ok(None), "unchanged");
        assert_eq!(update_image(&path, |_| unreachable!("asked today")), Ok(None));

        // Sent again without a tag: the old one isn't its tag.
        old();
        assert_eq!(update_image(&path, |_| answer(Some(b"third"), None)), Ok(Some(b"third".to_vec())));
        assert_eq!(std::fs::read(path.with_extension("checked")).unwrap(), b"");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "nothing half-written stays");

        // It can't be replaced: nothing is left beside it.
        let folder = dir.path().join("folder");
        std::fs::create_dir_all(folder.join("full")).unwrap();
        assert!(!save_image(&folder, b"face"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);

        // Pruned: the tag left behind must not keep it away.
        std::fs::remove_file(&path).unwrap();
        let ask = |etag: Option<&str>| {
            assert_eq!(etag, None);
            answer(Some(b"second"), None)
        };
        assert_eq!(update_image(&path, ask), Ok(Some(b"second".to_vec())));
    }

    #[test]
    fn bots_are_removed_and_people_stay_sorted() {
        let people = keep_people(vec![
            Contributor {
                login: "dependabot[bot]".into(),
                contributions: 900,
                avatar_url: String::new(),
                html_url: String::new(),
                kind: "Bot".into(),
            },
            Contributor {
                login: "CursorAgent".into(),
                contributions: 40,
                avatar_url: String::new(),
                html_url: String::new(),
                kind: "User".into(),
            },
            Contributor {
                login: "ada".into(),
                contributions: 3,
                avatar_url: String::new(),
                html_url: String::new(),
                kind: "User".into(),
            },
            Contributor {
                login: "grace".into(),
                contributions: 12,
                avatar_url: String::new(),
                html_url: String::new(),
                kind: "User".into(),
            },
            Contributor {
                login: "helper[bot]".into(),
                contributions: 8,
                avatar_url: String::new(),
                html_url: String::new(),
                kind: "User".into(),
            },
            Contributor {
                login: "claude".into(),
                contributions: 7,
                avatar_url: String::new(),
                html_url: String::new(),
                kind: "User".into(),
            },
        ]);
        assert_eq!(
            people.iter().map(|c| c.login.as_str()).collect::<Vec<_>>(),
            ["grace", "ada"]
        );
    }

    #[test]
    fn a_later_read_only_asks_for_the_commits_since() {
        let now = 1_800_000_000;
        let day = SECONDS_PER_DAY;
        let at = |secs: u64| chrono::DateTime::from_timestamp(secs as i64, 0).unwrap().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        assert_eq!(since_stamp(commits_since(None, now)), at(now - 30 * day), "nothing saved: the whole month");
        assert_eq!(since_stamp(commits_since(Some(now - day), now)), at(now - 8 * day));
        assert_eq!(since_stamp(commits_since(Some(now - 90 * day), now)), at(now - 30 * day), "never further back");
        assert_eq!(since_stamp(commits_since(Some(now + day), now)), at(now - 7 * day), "a clock set back");
    }

    #[test]
    fn a_later_read_adds_new_commits_and_counts_repeated_ones_once() {
        let commits = |shas: std::ops::Range<u32>, login: &str| -> Vec<ApiCommit> { shas.map(|n| serde_json::from_value(serde_json::json!({ "sha": format!("{login}{n}"), "author": { "login": login, "type": "User" } })).unwrap()).collect() };
        let count = |c: &CommitCounts, login: &str| c.people.iter().find(|p| p.login.eq_ignore_ascii_case(login)).map(|p| p.contributions);
        let first = CommitCounts::default().with_read(commits(0..9, "sam"), 0, 1);
        assert_eq!((first.read_at, count(&first, "sam")), (1, Some(9)));
        // Weeks later only the new commit is in reach.
        let second = first.followed_by(commits(9..10, "sam"), 10, 2);
        assert_eq!(count(&second, "sam"), Some(10));
        // It comes back in the overlap, with one more and someone new.
        let mut read = commits(9..11, "sam");
        read.extend(commits(0..1, "noor"));
        let third = second.followed_by(read, 10, 3);
        assert_eq!((count(&third, "sam"), count(&third, "noor")), (Some(11), Some(1)));
        assert_eq!(third.seen.len(), 3, "only the last read's commits are kept");
        // The clock was set back: commits counted long ago come back.
        let back = third.clone().followed_by(commits(5..11, "sam"), 5, 4);
        assert_eq!((back.since, count(&back, "sam"), count(&back, "noor")), (5, Some(11), Some(1)));
        // People an earlier version found stay, with the higher count.
        let person = |login: &str, n| Contributor { login: login.into(), contributions: n, avatar_url: String::new(), html_url: String::new(), kind: "User".into() };
        let known = third.including(vec![person("Sam", 40), person("kai", 2), person("noor", 0)]);
        assert_eq!((count(&known, "sam"), count(&known, "kai"), count(&known, "noor")), (Some(40), Some(2), Some(1)));
        assert_eq!(known.people.len(), 3);
    }

    #[test]
    fn commit_authors_fill_people_the_contributor_list_missed() {
        let listed = vec![Contributor {
            login: "ada".into(),
            contributions: 4,
            avatar_url: String::new(),
            html_url: "https://github.com/ada".into(),
            kind: "User".into(),
        }];
        let extra = authors_of(
            br#"[{"author":{"login":"ada","avatar_url":"https://avatars.githubusercontent.com/u/1?v=4","html_url":"https://github.com/ada","type":"User"}},{"author":{"login":"grace","avatar_url":"","html_url":"https://github.com/grace","type":"User"}},{"author":{"login":"dependabot[bot]","type":"Bot"}},{"author":null}]"#,
        )
        .unwrap();
        let merged = merge_commit_authors(listed, extra);
        assert_eq!(
            merged.iter().map(|c| c.login.as_str()).collect::<Vec<_>>(),
            ["ada", "grace"]
        );
        assert_eq!(merged[0].contributions, 4);
        assert_eq!(merged[1].contributions, 1);
    }

    #[test]
    fn commit_counts_add_up_across_pages() {
        let first = authors_of(
            br#"[{"author":{"login":"grace","avatar_url":"","html_url":"https://github.com/grace","type":"User"}},{"author":{"login":"grace","type":"User"}}]"#,
        )
        .unwrap();
        let second = authors_of(
            br#"[{"author":{"login":"Grace","avatar_url":"https://example.com/g.png","html_url":"","type":"User"}}]"#,
        )
        .unwrap();
        let mut pages = first;
        pages.extend(second);
        let combined = combine_commit_authors(pages);
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].contributions, 3);
    }

    #[test]
    fn a_commit_counts_its_author_once() {
        let extra = authors_of(
            br#"[{"author":{"login":"grace","avatar_url":"","html_url":"https://github.com/grace","type":"User"},"commit":{"message":"Ship it\n\nCo-authored-by: Grace <grace@users.noreply.github.com>\nCo-authored-by: Grace <grace@users.noreply.github.com>"}}]"#,
        )
        .unwrap();
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].login, "grace");
        assert_eq!(extra[0].contributions, 1);
    }

    #[test]
    fn coauthors_count_and_assistants_do_not() {
        let extra = authors_of(
            br#"[{"author":{"login":"ada","type":"User"},"commit":{"message":"fix\n\nCo-authored-by: kayshan1 <219321494+kayshan1@users.noreply.github.com>\nCo-authored-by: Claude Opus 5.5 <noreply@anthropic.com>\nCo-authored-by: Grok Build <cursoragent@cursor.com>\n"}}]"#,
        )
        .unwrap();
        let logins: Vec<_> = extra.iter().map(|c| c.login.as_str()).collect();
        assert!(logins.contains(&"ada"));
        assert!(logins.contains(&"kayshan1"));
        assert!(!logins.contains(&"cursoragent"));
        assert!(
            !authors_of(
                br#"[{"author":{"login":"grokfan","type":"User"},"commit":{"message":"x"}}]"#,
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn about_looks_back_far_enough_for_last_week() {
        const {
            assert!(CONTRIBUTOR_LOOKBACK.as_secs() >= 14 * 24 * 60 * 60);
            assert!(MAX_COMMIT_PAGES >= 10);
        }
        let url = commit_page_url(2, "2026-11-23T12:00:00Z");
        assert!(url.contains("page=2"));
        assert!(url.contains("since=2026-11-23T12:00:00Z"));
        assert!(since_stamp(commits_since(None, now_secs())).ends_with('Z'));
    }

    #[test]
    fn contributor_pages_keep_login_and_counts() {
        let page = parse_contributor_page(br#"[{"login":"ada","contributions":4,"avatar_url":"https://example.com/a.png","html_url":"https://github.com/ada","type":"User"}]"#).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].login, "ada");
        assert_eq!(page[0].contributions, 4);
        assert_eq!(page[0].kind, "User");
    }

    #[test]
    fn project_files_need_a_name_and_default_the_category() {
        let project = parse_project(br#"{"name":" GitComet ","repo_url":"https://github.com/Auto-Explore/GitComet","description":"Git"}"#).unwrap();
        assert_eq!(project.name, "GitComet");
        assert_eq!(project.category, "Apps");
        assert!(parse_project(br#"{"name":"  "}"#).is_none());
        assert!(parse_project(b"not json").is_none());
    }

    #[test]
    fn zip_archives_yield_only_project_json() {
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut bytes);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("awesome-gpui-main/projects/gitcomet.json", options)
                .unwrap();
            zip.write_all(br#"{"name":"GitComet","category":"Apps","repo_url":"https://github.com/Auto-Explore/GitComet","description":"Git UI"}"#).unwrap();
            zip.start_file("awesome-gpui-main/projects/nested/skip.json", options)
                .unwrap();
            zip.write_all(br#"{"name":"Skip"}"#).unwrap();
            zip.start_file("awesome-gpui-main/README.md", options)
                .unwrap();
            zip.write_all(b"readme").unwrap();
            zip.start_file("awesome-gpui-main/projects/arc.json", options)
                .unwrap();
            zip.write_all(br#"{"name":"arc","category":"Apps","description":"API"}"#)
                .unwrap();
            zip.finish().unwrap();
        }
        let projects = projects_from_zip(&bytes.into_inner()).unwrap();
        assert_eq!(
            projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["arc", "GitComet"]
        );
    }

    #[test]
    fn universe_search_matches_words_and_prefers_the_repository_link() {
        let projects = [
            UniverseProject {
                name: "GitComet".into(),
                category: "Apps".into(),
                repo_url: "https://github.com/Auto-Explore/GitComet".into(),
                website_url: "https://gitcomet.example".into(),
                icon: String::new(),
                screenshot: String::new(),
                description: "Git interface".into(),
            },
            UniverseProject {
                name: "Docs".into(),
                category: "Libraries".into(),
                repo_url: String::new(),
                website_url: "https://example.com/docs".into(),
                icon: String::new(),
                screenshot: String::new(),
                description: "Reference".into(),
            },
        ];
        let found = search_universe(&projects, "git INTERFACE", 8);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "GitComet");
        assert_eq!(
            project_link(&projects[0]),
            Some("https://github.com/Auto-Explore/GitComet")
        );
        assert_eq!(project_link(&projects[1]), Some("https://example.com/docs"));
        assert!(catalog_link(
            &projects,
            "https://github.com/Auto-Explore/GitComet"
        ));
        assert!(catalog_link(
            &projects,
            "https://github.com/Auto-Explore/GitComet/issues/new"
        ));
        assert!(!catalog_link(&projects, "https://example.com/other"));
        assert!(search_universe(&projects, "missing", 8).is_empty());
        assert_eq!(search_universe(&projects, "", 1).len(), 1);
        let mut unlinked = projects.to_vec();
        unlinked.push(UniverseProject {
            name: "Placeholder".into(),
            category: "Apps".into(),
            repo_url: String::new(),
            website_url: String::new(),
            icon: String::new(),
            screenshot: String::new(),
            description: "Git sketch without a link".into(),
        });
        let linked = search_universe_linked(&unlinked, "git", 1);
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].name, "GitComet");
        assert_eq!(search_universe_linked(&unlinked, "git", 2).len(), 1);
    }

    #[test]
    fn issue_links_are_only_built_for_github_repositories() {
        assert_eq!(
            issues_url("https://github.com/Auto-Explore/GitComet/").as_deref(),
            Some("https://github.com/Auto-Explore/GitComet/issues/new")
        );
        assert_eq!(issues_url("https://example.com/app"), None);
        assert!(!safe_https("http://github.com/x"));
        assert!(!safe_https("https://localhost/x"));
        assert!(!safe_https("https://127.0.0.1/x"));
        assert!(!safe_https("https://192.168.1.4/x"));
        assert!(!safe_https("https://10.0.0.8/x"));
        assert!(!safe_https("https://172.16.0.2/x"));
        assert!(!safe_https("https://169.254.1.1/x"));
        assert!(safe_https("https://raw.githubusercontent.com/a/b/c.png"));
        assert!(safe_https("https://8.8.8.8/x"));
        assert_eq!(
            next_image_url(
                "https://raw.githubusercontent.com/a/b/c.png",
                "https://objects.githubusercontent.com/x"
            )
            .unwrap(),
            "https://objects.githubusercontent.com/x"
        );
        assert!(
            next_image_url(
                "https://raw.githubusercontent.com/a/b/c.png",
                "http://objects.githubusercontent.com/x"
            )
            .is_err()
        );
        assert!(
            next_image_url(
                "https://raw.githubusercontent.com/a/b/c.png",
                "https://127.0.0.1/x"
            )
            .is_err()
        );
        assert_eq!(
            next_image_url("https://raw.githubusercontent.com/a/b/c.png", "/d.png").unwrap(),
            "https://raw.githubusercontent.com/d.png"
        );
        assert!(is_project_entry("awesome-gpui-main/projects/arc.json"));
        assert!(!is_project_entry(
            "awesome-gpui-main/projects/nested/arc.json"
        ));
    }
}
