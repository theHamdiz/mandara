//! Mandara's own updates: **delta first, full download as the fallback**.
//!
//! Every release publishes `update.json` (see `tools/mandara-delta`): per
//! target the full tarball, the `bin/mandara` inside it, and bsdiff-style
//! patches from each of the last few releases (so an install that skipped
//! releases still patches). Updating:
//!
//! 1. **Check** — `releases/latest` of [`REPO`] (or `MANDARA_UPDATE_API`);
//!    semver against the running build. A newer release must be **signed**:
//!    its `SHA256SUMS` is checked against `SHA256SUMS.sig` and the release
//!    keys built into Mandara ([`mandara_delta::signing`]), and every hash
//!    used afterwards comes from that listing (`update.json` must match its
//!    line; releases without one fall back to the tarball's line).
//!    Automatic checks reuse the last answer for the configured interval.
//! 2. **Delta** — only when the installed binary's SHA-256 equals the
//!    published hash of the version it claims to be: download the patch,
//!    verify its hash, rebuild the new binary in memory and verify *its*
//!    hash.
//! 3. **Full** (any delta failure, no patch, or `--full`) — download the
//!    tarball, verify it against `update.json` / `SHA256SUMS`, extract
//!    `bin/mandara`.
//! 4. **Companions** installed beside the shell (`mandara-agent`, …), and
//!    the missing ones a feature in use needs ([`ApplyOptions::wanted`]),
//!    are downloaded, verified and written beside the shell under staging
//!    names first ([`companions`]), before the shell is touched: whether
//!    each one is ready is known before anything changes, and the new shell
//!    never runs beside an older companion while companions download.
//! 5. **Replace** atomically (`mandara.new` → fsync → rename, the previous
//!    binary kept as `mandara.old` for [`install::rollback`]), then, with
//!    the same lock still held, put each staged companion in place. One
//!    that failed to download is reported and keeps its old copy; the shell
//!    update stands. The caller restarts the shell.
//! 6. **Confirm** the shell is still the one this update installed. A
//!    rollback or another update that changed it meanwhile (or before it was
//!    replaced) makes the update an error, never a success report for a
//!    version that isn't installed (the rules in
//!    [`mandara_version::companions`]).
//!
//! Only installs Mandara made itself are replaced ([`install::Install`]).
//! Marketplace plugins use the same machinery ([`plugins`]). The apps
//! Mandara brings along, skwir ([`skwir`]), Playhead ([`playhead`])
//! and con ([`con`]), share a folder swap of their own ([`bundled`]).

pub mod companions;
pub mod fetch;
pub mod install;
pub mod langpacks;
pub mod plugins;
pub mod bundled;
pub mod con;
pub mod playhead;
pub mod skwir;
pub mod tarball;
pub mod processes;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mandara_delta::signing::{self, PublicKey, SIG_FILE};
use mandara_delta::{MANIFEST_FILE, Manifest, SHELL_BINARY};
use mandara_i18n::{t, tf};
use mandara_version::companions::{GZ_SUFFIX, ZST_SUFFIX};
use serde::{Deserialize, Serialize};

pub use install::Install;

/// The shell's GitHub repository.
pub const REPO: &str = "theHamdiz/mandara";
/// Environment variable overriding the API base (tests, mirrors).
pub const API_ENV: &str = "MANDARA_UPDATE_API";
/// GitHub's REST API.
pub const DEFAULT_API: &str = "https://api.github.com";
/// Shortest interval between automatic checks.
pub const MIN_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Largest JSON answer read (release metadata, update.json, SHA256SUMS).
const MAX_JSON_BYTES: u64 = 4 << 20;
/// Largest tarball downloaded.
const MAX_ARCHIVE_BYTES: u64 = 512 << 20;
/// Largest binary extracted or rebuilt.
const MAX_BINARY_BYTES: u64 = 1 << 30;
/// The checksum listing every release carries.
const SUMS_FILE: &str = "SHA256SUMS";
/// The last check's answer, in the cache folder.
const CHECK_CACHE_FILE: &str = "update-check.json";
/// Versions already announced (one notification per version).
const NOTIFIED_FILE: &str = "update-notified.json";
/// Key of the shell in [`NOTIFIED_FILE`].
const SHELL_KEY: &str = "mandara";

/// The API base: `MANDARA_UPDATE_API` or GitHub's.
pub fn api_base() -> String {
    std::env::var(API_ENV).ok().map(|v| v.trim().trim_end_matches('/').to_string()).filter(|v| v.starts_with("https://") || v.starts_with("http://")).unwrap_or_else(|| DEFAULT_API.to_string())
}

/// The running build's version.
pub fn running_version() -> &'static str {
    mandara_version::version()
}

/// The release target this binary was built for: `x86_64-linux-gnu`,
/// `x86_64-linux-gnu-x86-64-v3` (compiled with the v3 features, as the
/// tuned release is), `aarch64-linux-gnu`, or the musl builds
/// `x86_64-linux-musl` / `aarch64-linux-musl`. Updates stay on the libc
/// `mandara install` picked ([`update_targets`]).
pub fn running_target() -> String {
    // FreeBSD: one build per architecture (`x86_64-freebsd`).
    if cfg!(target_os = "freebsd") {
        return format!("{}-freebsd", std::env::consts::ARCH);
    }
    let libc = if cfg!(target_env = "musl") { "musl" } else { "gnu" };
    // The x86-64-v3 tuning is only released for glibc.
    let v3 = libc == "gnu" && cfg!(all(target_arch = "x86_64", target_feature = "avx2", target_feature = "bmi2", target_feature = "fma", target_feature = "movbe"));
    format!("{}-linux-{libc}{}", std::env::consts::ARCH, if v3 { "-x86-64-v3" } else { "" })
}

/// The builds an update of this one may install, best first: a processor
/// with AVX2 and the rest of x86-64-v3 gets the build made for it.
fn update_targets() -> Vec<String> {
    mandara_install::platform::update_targets(&running_target(), mandara_install::platform::runs_x86_64_v3())
}

/// `latest` is a newer semantic version than `current` (pre-releases sort
/// before their release; anything unparsable is never newer).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v')).ok();
    matches!((parse(latest), parse(current)), (Some(l), Some(c)) if l > c)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// A release asset to download.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub file: String,
    pub url: String,
    pub size: u64,
    /// Published SHA-256 (`None`: look it up in `SHA256SUMS`).
    pub sha256: Option<String>,
}

/// A patch from the installed version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchDownload {
    pub from: String,
    /// The installed binary must hash to this.
    pub from_sha256: String,
    pub download: Download,
}

/// What a check found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub target: String,
    pub available: bool,
    /// The release page.
    pub notes_url: String,
    /// The release's notes (its CHANGELOG.md entry, Markdown; read with
    /// `mandara_version::changelog::parse_notes`).
    #[serde(default)]
    pub notes: String,
    /// The full tarball for this target.
    pub full: Option<Download>,
    /// The patch from `current` (delta update), when published.
    pub patch: Option<PatchDownload>,
    /// The new binary's hash and size (from update.json).
    pub binary_sha256: Option<String>,
    pub binary_size: Option<u64>,
    /// The release's `SHA256SUMS`, its signature checked (`None` when no
    /// update is available, or for an answer cached by an older build).
    #[serde(default)]
    pub signed_sums: Option<String>,
    /// When the check ran (seconds since the epoch).
    pub checked_at: u64,
    /// The release's companions for this target, by id (from update.json;
    /// absent in answers cached by older builds).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub companions: std::collections::BTreeMap<String, companions::CompanionDownload>,
}

impl UpdateInfo {
    /// Bytes the update downloads: the patch when one applies, else the
    /// tarball.
    pub fn download_size(&self, full_only: bool) -> Option<u64> {
        match (&self.patch, &self.full) {
            (Some(p), _) if !full_only => Some(p.download.size),
            (_, Some(f)) => Some(f.size),
            _ => None,
        }
    }

    pub fn full_size(&self) -> Option<u64> {
        self.full.as_ref().map(|f| f.size)
    }

    /// How much bigger (positive) or smaller (negative) the new binary is
    /// than one of `current_size` bytes, when the release says.
    pub fn size_change(&self, current_size: u64) -> Option<i64> {
        size_change(current_size, self.binary_size?)
    }
}

/// `new - old` in bytes, signed (a release can shrink), `None` when either
/// doesn't fit an `i64`.
pub fn size_change(old: u64, new: u64) -> Option<i64> {
    i64::try_from(new).ok()?.checked_sub(i64::try_from(old).ok()?)
}

/// The size of the binary at `exe` (the one an update replaces), else of
/// the running one.
pub fn binary_size(exe: Option<&Path>) -> Option<u64> {
    let path = exe.map(Path::to_path_buf).or_else(|| std::env::current_exe().ok())?;
    std::fs::metadata(path).ok().map(|m| m.len())
}

/// "The new version is 9.4 MB smaller" / "… 0.3 MB larger" / "… the same
/// size", for a [`size_change`] in bytes.
pub fn size_change_text(change: i64) -> String {
    let size = human_size(change.unsigned_abs());
    match change.signum() {
        -1 => tf("The new version is {size} smaller", &[("size", &size)]),
        1 => tf("The new version is {size} larger", &[("size", &size)]),
        _ => t("The new version is the same size").to_string(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ReleaseJson {
    pub(crate) tag_name: String,
    #[serde(default)]
    pub(crate) html_url: String,
    /// GitHub sends `null` for a release without notes.
    #[serde(default)]
    pub(crate) body: Option<String>,
    #[serde(default)]
    pub(crate) assets: Vec<AssetJson>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AssetJson {
    pub(crate) name: String,
    pub(crate) browser_download_url: String,
    #[serde(default)]
    pub(crate) size: u64,
}

pub(crate) fn asset_url(assets: &[AssetJson], name: &str) -> Option<(String, u64)> {
    assets.iter().find(|a| a.name == name).map(|a| (a.browser_download_url.clone(), a.size))
}

pub(crate) fn unexpected(e: impl std::fmt::Display) -> String {
    tf("Unexpected answer from GitHub: {error}", &[("error", &e)])
}

/// Keys trusted instead of the shipped ones (the end-to-end test only).
static TEST_KEYS: OnceLock<Vec<PublicKey>> = OnceLock::new();

/// Trusts `keys` instead of Mandara's release keys, for this process: the
/// end-to-end test signs its mock releases with a key of its own.
#[doc(hidden)]
pub fn trust_keys_for_tests(keys: Vec<PublicKey>) {
    let _ = TEST_KEYS.set(keys);
}

fn release_keys() -> Vec<PublicKey> {
    #[cfg_attr(not(feature = "mock-release"), expect(unused_mut, reason = "only the mock-release feature adds keys"))]
    let mut keys = TEST_KEYS.get().cloned().unwrap_or_else(signing::trusted_keys);
    // Sandbox screenshots of updates and language downloads against a mock
    // release (`--features mock-release`, never in a shipped build): also
    // trust the hex keys in `MANDARA_MOCK_RELEASE_KEYS`.
    #[cfg(feature = "mock-release")]
    keys.extend(std::env::var(MOCK_KEYS_ENV).map(|v| signing::parse_keys(&v.replace(',', "\n"))).unwrap_or_default());
    keys
}

/// Extra trusted keys for a mock release (only with the `mock-release`
/// feature, for sandbox tests; release builds never read it).
#[cfg(feature = "mock-release")]
pub const MOCK_KEYS_ENV: &str = "MANDARA_MOCK_RELEASE_KEYS";

/// `SHA256SUMS` of `version`'s release, accepted only with a valid
/// signature. Always required here: any release newer than this build
/// comes after signing began.
pub(crate) fn signed_sums(assets: &[AssetJson], version: &str) -> Result<String, String> {
    let unsigned = |reason: String| tf("Mandara {version} isn't signed by Mandara's release key ({reason}), so it won't be installed", &[("version", &version), ("reason", &reason)]);
    let get = |name: &str| asset_url(assets, name).map(|(url, _)| fetch::get(&url, MAX_JSON_BYTES, &|_| {}).map_err(String::from)).transpose();
    let missing = |name: &str| unsigned(tf("{file} is missing", &[("file", &name)]));
    let sums = get(SUMS_FILE)?.ok_or_else(|| missing(SUMS_FILE))?;
    let sig = get(SIG_FILE)?.ok_or_else(|| missing(SIG_FILE))?;
    signing::verify_with(&release_keys(), &sums, &sig).map_err(unsigned)?;
    Ok(String::from_utf8_lossy(&sums).into_owned())
}

/// Checks `api` for a release newer than `current` for `target` (no cache).
pub fn check_with(api: &str, current: &str, target: &str) -> Result<UpdateInfo, String> {
    check_for(api, current, &[target.to_string()])
}

/// Checks `api` for a release newer than `current` with one of `targets`:
/// the first it has, where the last is the installed build (no cache).
/// Another build than the installed one is downloaded whole.
pub fn check_for(api: &str, current: &str, targets: &[String]) -> Result<UpdateInfo, String> {
    let installed = targets.last().ok_or("no build to look for")?;
    let body = fetch::get(&format!("{api}/repos/{REPO}/releases/latest"), MAX_JSON_BYTES, &|_| {}).map_err(|f| match f {
        fetch::Fetch::NotFound => t("No Mandara release is published yet").to_string(),
        other => other.into(),
    })?;
    let release: ReleaseJson = serde_json::from_slice(&body).map_err(unexpected)?;
    let latest = release.tag_name.trim_start_matches('v').to_string();
    let mut info = UpdateInfo {
        current: current.to_string(),
        available: is_newer(&latest, current),
        latest: latest.clone(),
        target: installed.clone(),
        notes_url: release.html_url.clone(),
        notes: release.body.clone().unwrap_or_default(),
        checked_at: now_secs(),
        ..Default::default()
    };
    if !info.available {
        return Ok(info);
    }
    let sums = signed_sums(&release.assets, &latest)?;
    let manifest = match asset_url(&release.assets, MANIFEST_FILE) {
        Some((url, _)) => match fetch::get(&url, MAX_JSON_BYTES, &|_| {}).map_err(String::from).and_then(|b| listed(&sums, MANIFEST_FILE, &b).and_then(|()| Manifest::parse(&b))) {
            Ok(m) if m.version.trim_start_matches('v') == latest => Some(m),
            Ok(m) => {
                tracing::warn!("update.json describes {} but the release is {latest}; ignoring it", m.version);
                None
            }
            Err(e) => {
                tracing::warn!("update.json: {e}; falling back to the tarball");
                None
            }
        },
        None => None,
    };
    // Another build than the installed one counts only with its archive there.
    let offered = manifest.as_ref().and_then(|m| {
        targets.iter().find_map(|target| {
            let entry = m.targets.get(target)?;
            let full = archive_of(entry, &release.assets);
            (full.is_some() || target == installed).then_some((target, entry, full))
        })
    });
    match offered {
        Some((target, entry, full)) => {
            info.target = target.clone();
            info.full = full;
            info.binary_sha256 = Some(entry.binary.sha256.clone());
            info.binary_size = Some(entry.binary.size);
            info.patch = manifest.as_ref().filter(|_| target == installed).and_then(|m| m.patch_for(target, current)).and_then(|p| patch_of(p, &release.assets));
            info.companions = manifest.as_ref().map(|m| companions::downloads(m, &release.assets, target)).unwrap_or_default();
        }
        None => {
            let found = targets.iter().flat_map(|target| [ZST_SUFFIX, GZ_SUFFIX].map(|suffix| (target, suffix))).find_map(|(target, suffix)| {
                let file = format!("mandara-{latest}-{target}{suffix}");
                let sha256 = mandara_delta::sha256sums_lookup(&sums, &file);
                asset_url(&release.assets, &file).map(|(url, size)| (target, Download { file, url, size, sha256 }))
            });
            if let Some((target, full)) = found {
                info.target = target.clone();
                info.full = Some(full);
            }
        }
    }
    info.signed_sums = Some(sums);
    Ok(info)
}

/// The smallest full archive of `entry` that the release really carries.
pub(crate) fn archive_of(entry: &mandara_delta::Target, assets: &[AssetJson]) -> Option<Download> {
    entry.downloads().find_map(|f| asset_url(assets, &f.file).map(|(url, _)| Download { file: f.file.clone(), url, size: f.size, sha256: Some(f.sha256.clone()) }))
}

/// `patch` as the release's assets carry it (`None`: it wasn't uploaded).
pub(crate) fn patch_of(patch: &mandara_delta::Patch, assets: &[AssetJson]) -> Option<PatchDownload> {
    asset_url(assets, &patch.file).map(|(url, _)| PatchDownload { from: patch.from.clone(), from_sha256: patch.from_sha256.clone(), download: Download { file: patch.file.clone(), url, size: patch.size, sha256: Some(patch.sha256.clone()) } })
}

/// Whether `bytes` (the asset `file`) match their line in the signed
/// listing.
pub(crate) fn listed(sums: &str, file: &str, bytes: &[u8]) -> Result<(), String> {
    match mandara_delta::sha256sums_lookup(sums, file) {
        Some(want) if want.eq_ignore_ascii_case(&mandara_delta::sha256_hex(bytes)) => Ok(()),
        _ => Err(tf("{file} doesn't match the signed checksums", &[("file", &file)])),
    }
}

fn cache_path() -> PathBuf {
    mandara_config::paths::cache_dir().join(CHECK_CACHE_FILE)
}

/// The last check's answer, if it was made by this build (no network).
pub fn cached() -> Option<UpdateInfo> {
    let info: UpdateInfo = serde_json::from_slice(&std::fs::read(cache_path()).ok()?).ok()?;
    (info.current == running_version() && update_targets().contains(&info.target) && (!info.available || info.signed_sums.is_some())).then_some(info)
}

/// Checks for an update. Without `force`, an answer younger than
/// `interval` is reused (automatic checks never hit GitHub more often).
pub fn check(force: bool, interval: Duration) -> Result<UpdateInfo, String> {
    if !force
        && let Some(info) = cached()
        && now_secs().saturating_sub(info.checked_at) < interval.max(MIN_INTERVAL).as_secs()
    {
        return Ok(info);
    }
    let info = check_for(&api_base(), running_version(), &update_targets())?;
    let path = cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, serde_json::to_vec_pretty(&info).unwrap_or_default());
    Ok(info)
}

/// Where the versions already announced are recorded.
fn notified_path() -> PathBuf {
    mandara_config::paths::cache_dir().join(NOTIFIED_FILE)
}

/// Whether `record` (a JSON map of keys to versions, like
/// [`NOTIFIED_FILE`]) says `key` was done for `version`.
pub(crate) fn recorded(record: &Path, key: &str, version: &str) -> bool {
    read_record(record).get(key).is_some_and(|v| v == version)
}

/// Records in `record` that `key` was done for `version` (best effort: a
/// record that can't be written only means it is done again).
pub(crate) fn record(record: &Path, key: &str, version: &str) {
    let mut seen = read_record(record);
    seen.insert(key.to_string(), version.to_string());
    if let Some(dir) = record.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(record, serde_json::to_vec_pretty(&seen).unwrap_or_default());
}

fn read_record(record: &Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read(record).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Records that `version` of `key` was announced; `true` the first time
/// (so each version is announced once).
pub fn first_announcement(key: &str, version: &str) -> bool {
    let path = notified_path();
    if recorded(&path, key, version) {
        return false;
    }
    record(&path, key, version);
    true
}

/// [`first_announcement`] for the shell.
pub fn first_shell_announcement(version: &str) -> bool {
    first_announcement(SHELL_KEY, version)
}

/// How an update was (or would be) installed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    /// Binary patch against the installed version.
    Delta,
    /// The full archive.
    Full,
}

/// Update options.
#[derive(Copy, Clone, Debug, Default)]
pub struct ApplyOptions {
    /// Skip the patch and download the full archive.
    pub full_only: bool,
    /// Only report what would be downloaded.
    pub dry_run: bool,
    /// The companions features in use need ([`companions::wanted_by`]):
    /// one of them that is missing beside the shell is installed with the
    /// update. Every companion already installed is updated either way.
    pub wanted: companions::Wanted,
}

/// What an update did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyReport {
    pub method: Method,
    pub version: String,
    /// Bytes actually downloaded (a failed patch attempt included).
    pub downloaded: u64,
    /// Size of the full archive, for comparison.
    pub full_size: u64,
    /// Why the patch wasn't used, when it fell back to the full archive.
    pub fallback: Option<String>,
    pub dry_run: bool,
    /// The companions updated (or added) with the shell (empty for plugins,
    /// the bundled apps and dry runs).
    pub companions: Vec<companions::CompanionUpdate>,
    /// The new version is in place but its folder couldn't be saved to disk
    /// for certain, so the update isn't complete (translated; the next
    /// update or rollback settles it). The companions followed it anyway.
    pub incomplete: Option<String>,
}

/// Progress of an update.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// A step (translated).
    Step(String),
    /// Bytes downloaded of the current file.
    Bytes { done: u64, total: u64 },
}

/// Where the new binary comes from in [`apply_with`].
pub(crate) struct Plan<'a> {
    pub(crate) patch: Option<&'a PatchDownload>,
    pub(crate) full: Option<&'a Download>,
    pub(crate) binary_sha256: Option<&'a str>,
    pub(crate) binary_size: Option<u64>,
    pub(crate) sums_url: Option<&'a str>,
}

/// Downloads and verifies `d`; errors carry the bytes received.
fn download(d: &Download, limit: u64, progress: &dyn Fn(Progress)) -> Result<Vec<u8>, (String, u64)> {
    let total = d.size;
    let bytes = fetch::get(&d.url, limit, &|done| progress(Progress::Bytes { done, total })).map_err(|e| (String::from(e), 0))?;
    if let Some(want) = &d.sha256 {
        let got = mandara_delta::sha256_hex(&bytes);
        if !got.eq_ignore_ascii_case(want) {
            return Err((tf("{file} failed verification (sha256 {got})", &[("file", &d.file), ("got", &got)]), bytes.len() as u64));
        }
    }
    Ok(bytes)
}

/// The patch path: rebuilds the new binary from `old`. Errors carry the
/// bytes already downloaded.
pub(crate) fn try_delta(plan: &Plan, old: &[u8], progress: &dyn Fn(Progress)) -> Result<(Vec<u8>, u64), (String, u64)> {
    let patch = plan.patch.ok_or_else(|| (t("no patch from your version is published").to_string(), 0))?;
    let (Some(sha), Some(size)) = (plan.binary_sha256, plan.binary_size) else { return Err((t("the release doesn't publish the new binary's checksum").to_string(), 0)) };
    if !mandara_delta::sha256_hex(old).eq_ignore_ascii_case(&patch.from_sha256) {
        return Err((tf("the installed copy isn't the published {version} build", &[("version", &patch.from)]), 0));
    }
    progress(Progress::Step(tf("Downloading the smart update ({size})…", &[("size", &human_size(patch.download.size))])));
    let bytes = download(&patch.download, patch.download.size.max(1), progress)?;
    let spent = bytes.len() as u64;
    progress(Progress::Step(t("Applying the patch…").to_string()));
    let new = mandara_delta::apply_verified(old, &bytes, size, sha).map_err(|e| (e, spent))?;
    Ok((new, spent))
}

/// The full path: downloads and verifies the archive, extracts `binary`.
pub(crate) fn full_archive(plan: &Plan, progress: &dyn Fn(Progress)) -> Result<(Vec<u8>, u64), String> {
    let full = plan.full.ok_or_else(|| t("The release has no download for this system").to_string())?;
    let mut full = full.clone();
    if full.sha256.is_none() {
        let sums = plan.sums_url.map(|u| fetch::get(u, MAX_JSON_BYTES, &|_| {}).map_err(String::from)).transpose()?;
        full.sha256 = sums.and_then(|s| mandara_delta::sha256sums_lookup(&String::from_utf8_lossy(&s), &full.file));
    }
    if full.sha256.is_none() {
        return Err(tf("{file} has no published checksum; not installing it", &[("file", &full.file)]));
    }
    progress(Progress::Step(tf("Downloading the full update ({size})…", &[("size", &human_size(full.size))])));
    let bytes = download(&full, MAX_ARCHIVE_BYTES, progress).map_err(|(e, _)| e)?;
    let spent = bytes.len() as u64;
    Ok((bytes, spent))
}

fn extract_shell(archive: &[u8], plan: &Plan) -> Result<Vec<u8>, String> {
    let bin = mandara_delta::archive::extract_file(archive, SHELL_BINARY, MAX_BINARY_BYTES).map_err(|e| e.to_string())?.ok_or_else(|| tf("The archive has no {path}", &[("path", &SHELL_BINARY)]))?;
    if let Some(sha) = plan.binary_sha256
        && !mandara_delta::sha256_hex(&bin).eq_ignore_ascii_case(sha)
    {
        return Err(tf("{path} in the archive doesn't match update.json", &[("path", &SHELL_BINARY)]));
    }
    if !bin.starts_with(install::ELF_MAGIC) {
        return Err(tf("{path} in the archive isn't an executable", &[("path", &SHELL_BINARY)]));
    }
    Ok(bin)
}

/// Installs `info`'s update over `exe` (an updatable install): patch first,
/// the full archive on any failure. The caller restarts the shell.
pub fn apply(info: &UpdateInfo, exe: &Path, opts: ApplyOptions, progress: &dyn Fn(Progress)) -> Result<ApplyReport, String> {
    if !info.available {
        return Err(tf("Mandara {version} is already the latest version", &[("version", &info.current)]));
    }
    if info.signed_sums.is_none() {
        return Err(t("This update wasn't checked against Mandara's signature; check for updates again").to_string());
    }
    let plan = Plan { patch: info.patch.as_ref(), full: info.full.as_ref(), binary_sha256: info.binary_sha256.as_deref(), binary_size: info.binary_size, sums_url: None };
    let full_size = info.full_size().unwrap_or_default();
    let use_patch = !opts.full_only && plan.patch.is_some();
    if opts.dry_run {
        let method = if use_patch { Method::Delta } else { Method::Full };
        let fallback = (!opts.full_only && plan.patch.is_none()).then(|| t("no patch from your version is published").to_string());
        return Ok(ApplyReport { method, version: info.latest.clone(), downloaded: info.download_size(opts.full_only).unwrap_or_default(), full_size, fallback, dry_run: true, companions: Vec::new(), incomplete: None });
    }
    let mut downloaded = 0;
    let mut fallback = None;
    // The installed shell this update was decided for: it must still be
    // there when the new one replaces it (checked under the lock), and it
    // must be the version the update was offered for, or an offer shown
    // before another update or install finished would replace a newer
    // shell (and its companions) with this older release.
    let installed = companions::identity(exe);
    offered_for(info, exe)?;
    // Staging files an earlier update or install left behind when it was
    // killed (or the power went) go first.
    companions::sweep_left_behind(exe);
    // The companions first, each written beside the shell under a staging
    // name of its own (removed again on any failure below): the shell is
    // only replaced once they are ready, and at most one of them is in
    // memory at a time.
    let staged = companions::stage_for_update(info, exe, opts.wanted, opts.full_only, progress);
    if !opts.full_only {
        // The installed binary is only needed to rebuild the new one.
        let delta = {
            let old = std::fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
            try_delta(&plan, &old, progress)
        };
        match delta {
            Ok((new, spent)) => {
                progress(Progress::Step(t("Installing…").to_string()));
                let (companions, incomplete) = install_and_follow(info, exe, installed.as_deref(), new, staged, &install::fsync_dir)?;
                return Ok(ApplyReport { method: Method::Delta, version: info.latest.clone(), downloaded: spent, full_size, fallback: None, dry_run: false, companions, incomplete });
            }
            Err((reason, spent)) => {
                tracing::info!("delta update unavailable ({reason}); downloading the full update");
                downloaded += spent;
                progress(Progress::Step(tf("Smart update unavailable ({reason}); using the full download", &[("reason", &reason)])));
                fallback = Some(reason);
            }
        }
    }
    let (archive, spent) = full_archive(&plan, progress)?;
    downloaded += spent;
    let bin = extract_shell(&archive, &plan)?;
    drop(archive);
    progress(Progress::Step(t("Installing…").to_string()));
    let (companions, incomplete) = install_and_follow(info, exe, installed.as_deref(), bin, staged, &install::fsync_dir)?;
    Ok(ApplyReport { method: Method::Full, version: info.latest.clone(), downloaded, full_size, fallback, dry_run: false, companions, incomplete })
}

/// Puts `new` in place of `exe` with the companions `staged` for it
/// ([`replace_locked`], folders synced with `sync`: [`install::fsync_dir`],
/// tests make it fail), then checks the shell is still the one installed.
/// A shell that is in place but not surely on disk
/// ([`install::Replaced::NotSynced`]) gets its companions all the same (an
/// update run again would find the new version current, so nothing else
/// would bring them): what to tell the user comes back with them.
fn install_and_follow(info: &UpdateInfo, exe: &Path, installed: Option<&str>, new: Vec<u8>, staged: Vec<companions::Staged>, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(Vec<companions::CompanionUpdate>, Option<String>), String> {
    let (shell, companions, incomplete) = replace_locked(info, exe, installed, &new, staged, sync)?;
    drop(new);
    confirm(info, exe, shell.as_deref())?;
    Ok((companions, incomplete))
}

/// Whether `exe` may be the Mandara `info` was offered for
/// (`info.current`): refused only when it says it is another version
/// (`--version`, bounded), never asked of the running image of that
/// version or of the published build of it (the patch's base, read as it
/// streams). A binary that doesn't say (a local build that can't be asked)
/// still gets the update; the lock then makes sure it is unchanged.
fn offered_for(info: &UpdateInfo, exe: &Path) -> Result<(), String> {
    if companions::running_image(exe, &info.current) {
        return Ok(());
    }
    if info.patch.as_ref().filter(|p| p.from == info.current).is_some_and(|p| sha256_file(exe).is_ok_and(|sha| sha.eq_ignore_ascii_case(&p.from_sha256))) {
        return Ok(());
    }
    match companions::shell_version(exe) {
        Some(found) if found.trim_start_matches('v') != info.current.trim_start_matches('v') => Err(tf(
            "{path} is now Mandara {found}, not {current}, the version this update was offered for (another update or install finished first), so nothing was changed; check for updates again",
            &[("path", &exe.display()), ("found", &found), ("current", &info.current)],
        )),
        _ => Ok(()),
    }
}

/// The regular file at `path`, opened without waiting on it: anything else
/// there (a FIFO would never answer) is an error, and is never read.
fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, tf("{path} isn't a regular file", &[("path", &path.display())])));
    }
    Ok(file)
}

/// The SHA-256 of the regular file at `path`, read in pieces (never whole
/// in memory; see [`open_regular`]).
fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest as _;
    use std::fmt::Write as _;
    use std::io::Read as _;
    let mut file = open_regular(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0; 64 << 10];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let mut hex = String::with_capacity(64);
    for b in hasher.finalize() {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// [`install::replace`] with the shell and companion folder locked, so a
/// companion install that started under the previous version can't finish
/// after it, and only while `exe` is still `installed` (its identity when
/// the update began): a rollback or another update that changed it
/// meanwhile supersedes this one, and the companions `staged` for it are
/// dropped unused. Then, with the lock still held, the staged companions
/// are put in place beside exactly the shell it installed
/// ([`companions::commit_staged`]), also when that shell is in place but
/// not surely on disk. Returns that shell's identity (`None` when it can't
/// be read back: the companions are then left as they are), how each
/// companion went, and why the update isn't complete when the shell isn't
/// surely on disk ([`install::Replaced::NotSynced`]).
fn replace_locked(info: &UpdateInfo, exe: &Path, installed: Option<&str>, new: &[u8], staged: Vec<companions::Staged>, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(Option<String>, Vec<companions::CompanionUpdate>, Option<String>), String> {
    let lock = companions::lock_for(exe)?;
    if companions::identity(exe).as_deref() != installed {
        return Err(superseded(info, exe));
    }
    let incomplete = match install::replace_synced(exe, new, &|_| true, true, sync).map_err(|e| format!("{}: {e}", exe.display()))? {
        install::Replaced::Done => None,
        install::Replaced::NotSynced(why) => Some(format!("{}: {why}", exe.display())),
    };
    let shell = companions::identity(exe);
    let updates = companions::commit_staged(staged, info, exe, shell.as_deref(), &lock);
    Ok((shell, updates, incomplete))
}

/// Checks, with the shell locked, that `exe` is still `shell`, the binary
/// this update installed, before the update is reported done.
fn confirm(info: &UpdateInfo, exe: &Path, shell: Option<&str>) -> Result<(), String> {
    let _lock = companions::lock_for(exe)?;
    match shell {
        Some(shell) if companions::identity(exe).as_deref() == Some(shell) => Ok(()),
        _ => Err(superseded(info, exe)),
    }
}

/// Why an update didn't leave its version installed: something else changed
/// `exe` while it ran.
fn superseded(info: &UpdateInfo, exe: &Path) -> String {
    tf("{path} was changed by a rollback or another update while this update ran, so Mandara {version} isn't installed there now; check for updates again", &[("path", &exe.display()), ("version", &info.latest)])
}

/// `4.2 MB`, `38 MB`, `512 KB` (decimal units, like download sizes).
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1000.0;
    const MB: f64 = KB * KB;
    const ONE_DECIMAL_BELOW: f64 = 10.0;
    let b = bytes as f64;
    if b >= MB {
        let mb = b / MB;
        if mb < ONE_DECIMAL_BELOW { format!("{mb:.1} MB") } else { format!("{mb:.0} MB") }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offer shown before another update or install put a newer
    /// Mandara in place is never installed over it: the shell says which
    /// version it is, and the update stops before downloading anything.
    /// The version offered for, or a binary that doesn't say, goes ahead.
    #[test]
    #[cfg(target_os = "linux")]
    fn an_offer_for_another_version_is_never_installed() {
        use crate::test_process::fixture::{self, Mode};
        let dir = tempfile::tempdir().unwrap();
        let shell = fixture::link(dir.path(), Mode::Version);
        let target = std::fs::read_link(&shell).unwrap();
        let says = |version: &str| std::fs::write(dir.path().join("version"), version).unwrap();
        // Versions this test binary isn't, so it is never the running image.
        let info = UpdateInfo { available: true, current: "7.0.1".into(), latest: "7.0.2".into(), signed_sums: Some(String::new()), ..Default::default() };
        says("7.1.0");
        let error = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || apply(&info, &shell, ApplyOptions::default(), &|p| panic!("nothing is downloaded: {p:?}")).unwrap_err());
        assert!(error.contains("7.1.0") && error.contains("7.0.1"), "{error}");
        assert_eq!(std::fs::read_link(&shell).unwrap(), target, "untouched");
        assert!(!install::backup_path(&shell).exists());
        says("7.0.1");
        assert_eq!(offered_for(&info, &shell), Ok(()));
        says("v7.0.1");
        assert_eq!(offered_for(&info, &shell), Ok(()));
        // One that doesn't say (a local build that can't be asked).
        let fake = dir.path().join("fake");
        std::fs::write(&fake, b"\x7fELF not really").unwrap();
        assert_eq!(offered_for(&info, &fake), Ok(()));
        // The published build of the version offered for isn't asked.
        let patch = PatchDownload { from: "7.0.1".into(), from_sha256: mandara_delta::sha256_hex(b"\x7fELF not really"), download: Download::default() };
        let published = UpdateInfo { patch: Some(patch), ..info.clone() };
        assert_eq!(offered_for(&published, &fake), Ok(()));
        assert_eq!(sha256_file(&fake).unwrap(), mandara_delta::sha256_hex(b"\x7fELF not really"));
    }

    /// The new shell in place but its folder not surely on disk: the
    /// update still brings the companions to its release (run again, it
    /// would find the new version current and never reach them), and says
    /// it isn't complete. Synced, it says nothing more.
    #[test]
    fn an_update_not_surely_on_disk_still_follows_with_its_companions() {
        let info = UpdateInfo { available: true, current: "7.0.1".into(), latest: "7.0.2".into(), signed_sums: Some(String::new()), ..Default::default() };
        for sync_fails in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("mandara");
            let agent = dir.path().join(companions::AGENT.binary);
            std::fs::write(&exe, b"\x7fELF one").unwrap();
            std::fs::write(&agent, b"\x7fELF agent one").unwrap();
            let after_switch = |_: &Path| if sync_fails && std::fs::read(&exe).unwrap() == b"\x7fELF two" { Err(std::io::Error::other("sync failed")) } else { Ok(()) };
            let installed = companions::identity(&exe);
            let (followed, incomplete) = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
                let staged = companions::stage_for_update(&info, &exe, companions::Wanted::NONE, false, &|_| {});
                install_and_follow(&info, &exe, installed.as_deref(), b"\x7fELF two".to_vec(), staged, &after_switch)
            })
            .unwrap();
            assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF two");
            // This release has no agent to download, so committing what was
            // staged for it reports that: it ran.
            assert!(matches!(followed.as_slice(), [c] if c.id == companions::AGENT.id && c.error.is_some()), "{followed:?}");
            assert_eq!(incomplete.as_deref().is_some_and(|m| m.contains("isn't complete")), sync_fails, "{incomplete:?}");
        }
    }

    #[test]
    fn semver_ordering() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(is_newer("0.1.2", "0.1.2-dev"), "a release is newer than its dev build");
        assert!(!is_newer("0.1.2-dev", "0.1.2"));
        assert!(!is_newer("0.1.2", "0.1.2"));
        assert!(!is_newer("0.1.1", "0.1.2"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert!(!is_newer("1.0.0", "garbage"));
    }

    #[test]
    fn target_names_match_the_release_tarballs() {
        let t = running_target();
        let libc = if cfg!(target_os = "freebsd") {
            "-freebsd"
        } else if cfg!(target_env = "musl") {
            "-linux-musl"
        } else {
            "-linux-gnu"
        };
        assert!(t.ends_with(libc) || t.ends_with("-linux-gnu-x86-64-v3"), "{t}");
        assert!(t.starts_with(std::env::consts::ARCH));
    }

    #[test]
    fn sizes_read_like_downloads() {
        assert_eq!(human_size(4_200_000), "4.2 MB");
        assert_eq!(human_size(38_400_000), "38 MB");
        assert_eq!(human_size(48_000), "48 KB");
        assert_eq!(human_size(12), "12 B");
    }

    #[test]
    fn size_changes_are_signed_and_read_both_ways() {
        // A release 9.4 MB smaller than the installed binary: no u64
        // underflow, a negative change, worded as smaller.
        assert_eq!(size_change(110_000_000, 100_600_000), Some(-9_400_000));
        assert_eq!(size_change(100_000_000, 100_300_000), Some(300_000));
        assert_eq!(size_change(5, 5), Some(0));
        assert_eq!(size_change(u64::MAX, 1), None);
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            assert_eq!(size_change_text(-9_400_000), "The new version is 9.4 MB smaller");
            assert_eq!(size_change_text(300_000), "The new version is 300 KB larger");
            assert_eq!(size_change_text(0), "The new version is the same size");
            assert_eq!(size_change_text(i64::MIN), format!("The new version is {} smaller", human_size(i64::MIN.unsigned_abs())));
        });
        let info = UpdateInfo { binary_size: Some(90), ..Default::default() };
        assert_eq!(info.size_change(100), Some(-10));
        assert_eq!(UpdateInfo::default().size_change(100), None);
    }

    fn plan_for<'a>(patch: &'a PatchDownload, sha: &'a str, size: u64) -> Plan<'a> {
        Plan { patch: Some(patch), full: None, binary_sha256: Some(sha), binary_size: Some(size), sums_url: None }
    }

    #[test]
    fn delta_is_skipped_when_the_installed_binary_is_not_the_published_one() {
        let patch = PatchDownload { from: "0.1.0".into(), from_sha256: mandara_delta::sha256_hex(b"published"), download: Download { file: "p".into(), url: "http://127.0.0.1:9/never".into(), size: 10, sha256: None } };
        let sha = mandara_delta::sha256_hex(b"new");
        let err = try_delta(&plan_for(&patch, &sha, 3), b"locally modified", &|_| {}).unwrap_err();
        assert_eq!(err.1, 0, "nothing is downloaded for a mismatching binary");
        assert!(err.0.contains("0.1.0"), "{}", err.0);
    }
}
