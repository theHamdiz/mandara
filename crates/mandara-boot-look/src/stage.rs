//! The user side: themes are downloaded, imported or made from your image
//! into Mandara's cache (`~/.cache/mandara/boot/`), checked there, and
//! handed to the root side by path. Nothing here needs or asks for root
//! except [`run_admin`], which runs this companion's `admin` command
//! through `pkexec` from its root-owned copy.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mandara_i18n::{t, tf};

use mandara_services::boot::catalog::{BootTheme, Copy, Layout, Variant};

use crate::image::{self, Options};
use crate::plan::{Approved, Staged};
use crate::theme::{self, Kind};
use crate::{archive, helper};

pub use mandara_services::boot::stage::*;

/// The largest share of the screen height a logo takes on Limine's wallpaper.
const LIMINE_LOGO_SCALE: f32 = 0.2;
/// How deep an imported archive's theme may sit.
const FIND_DEPTH: usize = 4;

/// Removes a scratch folder when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies one [`Copy`] of a layout from `src` (the unpacked archive).
fn copy_part(src: &Path, c: &Copy, to: &Path) -> Result<(), String> {
    let dest = if c.to.is_empty() { to.to_path_buf() } else { to.join(c.to) };
    if let Some((dir, ext)) = c.from.rsplit_once("/*.") {
        let mut n = 0;
        for e in std::fs::read_dir(src.join(dir)).map_err(|e| format!("{dir}: {e}"))?.flatten() {
            let p = e.path();
            if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) && p.extension().is_some_and(|x| x == ext) {
                std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                std::fs::copy(&p, dest.join(e.file_name())).map_err(|e| e.to_string())?;
                n += 1;
            }
        }
        return if n > 0 { Ok(()) } else { Err(format!("the download has no {} files in {dir}", ext)) };
    }
    let from = src.join(c.from.trim_end_matches('/'));
    let meta = std::fs::symlink_metadata(&from).map_err(|_| format!("the download has no {}", c.from))?;
    if meta.is_dir() {
        archive::copy_tree(&from, &dest, archive::INSTALL_LIMITS)
    } else {
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&from, &dest).map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Checks a staged folder as the kind it is.
pub fn check(kind: Kind, dir: &Path, name: &str, include: Option<&str>) -> Result<(), String> {
    match kind {
        Kind::Grub => theme::check_grub(dir).map(|_| ()),
        Kind::Refind => theme::check_refind(dir, name, include.unwrap_or("theme.conf")),
        Kind::Plymouth => theme::check_plymouth(dir, name, None).map(|_| ()),
    }
}

/// The stage's lock file, inside [`Env::root`]: one replacement at a time,
/// and recovery only while no one is replacing.
const STAGE_LOCK: &str = "stage.lock";
/// The journal of the replacement in progress, inside [`Env::root`]. Its
/// name never matches the scratch folders swept after a stopped companion
/// (`unpack-<pid>-…`), so what it holds survives the stop.
const TRANSACTION: &str = "transaction";
/// The journal's list of what it replaces.
const MANIFEST: &str = "manifest.json";
/// A journal whose replacement is decided, as it is cleared
/// ([`retire`]): `transaction-retired-<pid>-<nanos>`. Never read, only
/// removed.
const RETIRED: &str = "transaction-retired-";

/// One place a replacement puts something.
#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    #[serde(with = "mandara_version::wire_path")]
    dest: PathBuf,
    /// Something was there before: it is parked in the journal as `<n>`
    /// until the replacement is committed.
    existed: bool,
}

/// Holds the stage's lock: other companions (another download, an import,
/// "Use my image") wait for it. Released when dropped or when this process
/// is stopped.
fn lock_stage(env: &Env) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(&env.root).map_err(|e| format!("{}: {e}", env.root.display()))?;
    let path = env.root.join(STAGE_LOCK);
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    lock.lock().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(lock)
}

/// Finishes a replacement a stopped companion left half done, with the
/// stage's lock held: a journal still at [`TRANSACTION`] was never
/// committed and is rolled back, so the stage again holds exactly what it
/// held before. A committed replacement's journal was renamed away in one
/// step ([`retire`]), so whatever of it is left is only cleared, never
/// read: an interruption while clearing it can't undo the replacement.
/// When putting something back fails, every problem is reported and the
/// journal (with the older versions in it) is kept and named.
fn recover(env: &Env) -> Result<(), String> {
    clear_retired(env);
    let txn = env.root.join(TRANSACTION);
    if std::fs::symlink_metadata(&txn).is_err() {
        return Ok(());
    }
    let entries: Option<Vec<Entry>> = std::fs::read(txn.join(MANIFEST)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    match entries {
        // Stopped before anything was parked.
        None => retire(env, &txn),
        Some(entries) => roll_back(env, &txn, &entries),
    }
}

/// Ends the journal `txn`: renamed out of the way in one step, so the
/// decision it records (keep what was placed, or what was put back) can no
/// longer change, then cleared (what an interruption leaves of it,
/// [`clear_retired`] removes later).
fn retire(env: &Env, txn: &Path) -> Result<(), String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let retired = env.root.join(format!("{RETIRED}{}-{nanos}", std::process::id()));
    std::fs::rename(txn, &retired).map_err(|e| format!("{}: {e}", txn.display()))?;
    let _ = std::fs::remove_dir_all(&retired);
    Ok(())
}

/// Removes what is left of retired journals.
fn clear_retired(env: &Env) {
    for entry in std::fs::read_dir(&env.root).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(|n| n.starts_with(RETIRED)) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether a replacement left a journal behind (live or retired).
fn has_journal(env: &Env) -> bool {
    std::fs::symlink_metadata(env.root.join(TRANSACTION)).is_ok() || std::fs::read_dir(&env.root).into_iter().flatten().flatten().any(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(RETIRED)))
}

/// Takes out what a replacement placed and puts back what it parked.
fn roll_back(env: &Env, txn: &Path, entries: &[Entry]) -> Result<(), String> {
    let mut problems = Vec::new();
    let remove = |dest: &Path| match std::fs::symlink_metadata(dest) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(dest),
        Ok(_) => std::fs::remove_file(dest),
        Err(_) => Ok(()),
    };
    for (n, e) in entries.iter().enumerate().rev() {
        let parked = txn.join(n.to_string());
        let is_parked = std::fs::symlink_metadata(&parked).is_ok();
        // Not parked yet: what is there is still the older version.
        if e.existed && !is_parked {
            continue;
        }
        // Whatever is at `dest` now is what this replacement placed.
        if let Err(err) = remove(&e.dest) {
            problems.push(format!("{}: {err}", e.dest.display()));
            continue;
        }
        if is_parked && let Err(err) = std::fs::rename(&parked, &e.dest) {
            problems.push(format!("{}: could not put the previous stage back from {} ({err})", e.dest.display(), parked.display()));
        }
    }
    if problems.is_empty() {
        return retire(env, txn);
    }
    problems.push(format!("the previous stage is kept in {}", txn.display()));
    Err(problems.join("\n"))
}

/// Moves finished folders (and files) into the stage together, each
/// replacing an older staging at its `dest`. Older versions are parked in
/// a journal first ([`TRANSACTION`]) and put back if anything fails, so
/// the stage never holds a mix of new and old, or loses what was staged
/// before: not even when this companion is stopped half way, because the
/// journal is outside every folder the caller sweeps then, and the next
/// replacement (or request) finishes it first ([`recover`]). It is
/// committed by retiring its journal in one rename ([`retire`]).
fn replace_all(env: &Env, items: &[(&Path, &Path)]) -> Result<(), String> {
    let _lock = lock_stage(env)?;
    recover(env)?;
    let txn = env.root.join(TRANSACTION);
    std::fs::create_dir_all(&txn).map_err(|e| format!("{}: {e}", txn.display()))?;
    let entries: Vec<Entry> = items.iter().map(|(dest, _)| Entry { dest: dest.to_path_buf(), existed: std::fs::symlink_metadata(dest).is_ok() }).collect();
    let manifest = serde_json::to_vec(&entries).map_err(|e| e.to_string())?;
    // Complete or absent: written aside, then renamed into place.
    let partial = txn.join(format!("{MANIFEST}.partial"));
    std::fs::write(&partial, manifest).and_then(|()| std::fs::rename(&partial, txn.join(MANIFEST))).map_err(|e| format!("{}: {e}", txn.display()))?;
    if let Err(e) = park_and_place(&txn, &entries, items) {
        return match roll_back(env, &txn, &entries) {
            Ok(()) => Err(e),
            Err(problems) => Err(format!("{e}\n{problems}")),
        };
    }
    // Committed by the rename; if it can't be, everything goes back, as
    // for a failure while placing.
    if let Err(e) = retire(env, &txn) {
        return match roll_back(env, &txn, &entries) {
            Ok(()) => Err(e),
            Err(problems) => Err(format!("{e}\n{problems}")),
        };
    }
    Ok(())
}

fn park_and_place(txn: &Path, entries: &[Entry], items: &[(&Path, &Path)]) -> Result<(), String> {
    let io = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    for (n, e) in entries.iter().enumerate() {
        if e.existed {
            std::fs::rename(&e.dest, txn.join(n.to_string())).map_err(|err| io(&e.dest, err))?;
        }
    }
    for (dest, built) in items {
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
        }
        std::fs::rename(built, dest).map_err(|e| io(dest, e))?;
    }
    Ok(())
}

/// Finishes what a stopped companion left half replaced, if anything (a
/// look before reading the stage; [`replace_all`] does it under the lock
/// anyway).
pub fn recover_interrupted(env: &Env) -> Result<(), String> {
    if !has_journal(env) {
        return Ok(());
    }
    let _lock = lock_stage(env)?;
    recover(env)
}

/// Moves a finished folder into the stage, replacing an older staging.
fn commit(env: &Env, kind: Kind, name: &str, built: &Path) -> Result<PathBuf, String> {
    let dest = env.stage(kind).join(name);
    replace_all(env, &[(&dest, built)])?;
    Ok(dest)
}

/// Downloads a catalog theme (pinned SHA-256), unpacks its theme files and
/// stages it. Blocking: call off the UI thread.
pub fn stage_catalog(theme: &BootTheme, variant: &Variant, env: &Env, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Staged, String> {
    let asset = mandara_services::cursors::catalog::Asset { url: variant.asset.url, sha256: variant.asset.sha256, size: variant.asset.size, folder: "" };
    let file = mandara_services::cursors::install::download(&asset, &env.downloads(), &|p| progress(p.fraction() * 0.8), cancel)?;
    let scratch = Scratch(env.scratch());
    let unpacked = scratch.0.join("archive");
    let result = archive::unpack(&file, &unpacked, archive::THEME_LIMITS);
    // Variants sharing one archive download it again; the cache stays small.
    let _ = std::fs::remove_file(&file);
    result?;
    progress(0.9);
    let built = scratch.0.join("theme");
    match &variant.layout {
        Layout::Folder(f) => {
            let from = if f.is_empty() { unpacked.clone() } else { unpacked.join(f) };
            archive::copy_tree(&from, &built, archive::INSTALL_LIMITS)?;
        }
        Layout::Map(parts) => {
            std::fs::create_dir_all(&built).map_err(|e| e.to_string())?;
            for c in *parts {
                copy_part(&unpacked, c, &built)?;
            }
        }
    }
    check(theme.kind, &built, variant.install, variant.include)?;
    let dir = commit(env, theme.kind, variant.install, &built)?;
    progress(1.0);
    Ok(Staged { name: variant.install.to_string(), dir, include: variant.include.map(str::to_string) })
}

/// The theme inside `dir`: the shallowest folder with a `theme.txt`
/// (GRUB), a `<name>.plymouth` (Plymouth) or a rEFInd `theme.conf`.
fn find_theme(dir: &Path) -> Option<(Kind, PathBuf, Option<String>)> {
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..FIND_DEPTH {
        let mut next = Vec::new();
        for d in &level {
            let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if d.join("theme.txt").is_file() {
                return Some((Kind::Grub, d.clone(), None));
            }
            let has_plymouth = d.join(format!("{name}.plymouth")).is_file() || std::fs::read_dir(d).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|e| e == "plymouth"));
            if has_plymouth {
                return Some((Kind::Plymouth, d.clone(), None));
            }
            if d.join("theme.conf").is_file() {
                return Some((Kind::Refind, d.clone(), Some("theme.conf".into())));
            }
            let mut subs: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())).collect();
            subs.sort();
            next.extend(subs);
        }
        level = next;
    }
    None
}

/// A folder-name slug.
fn slug(s: &str) -> String {
    let mut out: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    out.trim_matches('-').chars().take(48).collect()
}

/// Imports a theme from a local archive or folder, or an `https://` URL
/// (unverified: the caller must have your explicit confirmation).
/// Blocking.
pub fn import(source: &str, env: &Env, confirmed_unverified: bool, cancel: &AtomicBool) -> Result<Imported, String> {
    let scratch = Scratch(env.scratch());
    std::fs::create_dir_all(&scratch.0).map_err(|e| e.to_string())?;
    let unpacked = scratch.0.join("archive");
    if let Some(rest) = source.strip_prefix("https://") {
        if !confirmed_unverified {
            return Err(t("This download can't be verified against a pinned checksum: confirm to import it anyway").to_string());
        }
        if rest.is_empty() || rest.contains(char::is_whitespace) {
            return Err(t("That isn't a download link").to_string());
        }
        mandara_services::offline::check()?;
        let file = scratch.0.join("download");
        download_unpinned(source, &file, cancel)?;
        archive::unpack(&file, &unpacked, archive::THEME_LIMITS)?;
    } else if source.contains("://") {
        return Err(t("Only https:// links are accepted").to_string());
    } else {
        let path = Path::new(source);
        let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{source}: {e}"))?;
        if meta.is_dir() {
            archive::copy_tree(path, &unpacked, archive::THEME_LIMITS)?;
        } else {
            archive::unpack(path, &unpacked, archive::THEME_LIMITS)?;
        }
    }
    let (kind, dir, include) = find_theme(&unpacked).ok_or_else(|| t("No boot theme was found in it (a GRUB theme.txt, a Plymouth .plymouth file or a rEFInd theme.conf)").to_string())?;
    // A theme at the top of an archive is named after the archive.
    let origin = source.rsplit('/').find(|s| !s.is_empty()).unwrap_or("imported");
    let origin = [".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tgz", ".tar", ".zip"].iter().find_map(|x| origin.strip_suffix(x)).unwrap_or(origin);
    let folder = if dir == unpacked { origin.to_string() } else { dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "imported".into()) };
    let name = match kind {
        Kind::Grub => format!("{}{}", super::PREFIX, slug(&folder)),
        // Plymouth and rEFInd themes name their folder in their files.
        _ => folder.clone(),
    };
    if !super::valid_name(&name) {
        return Err(tf("“{name}” isn't a theme folder name Mandara installs", &[("name", &name)]));
    }
    // A folder named "x" with "y.plymouth": Plymouth themes must match.
    if kind == Kind::Plymouth && !dir.join(format!("{name}.plymouth")).is_file() {
        return Err(t("The Plymouth theme's folder and its .plymouth file have different names").to_string());
    }
    let built = scratch.0.join("theme");
    archive::copy_tree(&dir, &built, archive::INSTALL_LIMITS)?;
    check(kind, &built, &name, include.as_deref())?;
    let dir = commit(env, kind, &name, &built)?;
    Ok(Imported { kind, staged: Staged { name, dir, include } })
}

/// How long an unpinned download may take to connect.
const UNPINNED_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// How long an unpinned download's body may stall.
const UNPINNED_BODY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);
/// How long the whole unpinned download may take, however steadily it
/// trickles: [`MAX_DOWNLOAD`] in 15 minutes is about 70 KiB/s.
const UNPINNED_TOTAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

fn download_unpinned(url: &str, to: &Path, cancel: &AtomicBool) -> Result<(), String> {
    use std::io::{Read as _, Write as _};
    let agent: ureq::Agent = mandara_services::http::config_builder().timeout_connect(Some(UNPINNED_CONNECT_TIMEOUT)).timeout_recv_body(Some(UNPINNED_BODY_TIMEOUT)).timeout_global(Some(UNPINNED_TOTAL_TIMEOUT)).https_only(true).build().into();
    let mut response = agent.get(url).header("User-Agent", concat!("mandara-shell/", env!("CARGO_PKG_VERSION"))).call().map_err(|e| tf("Download failed: {error}", &[("error", &e)]))?;
    let mut reader = response.body_mut().with_config().limit(MAX_DOWNLOAD + 1).reader();
    let mut out = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 << 10];
    let mut got = 0u64;
    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(t("Cancelled").to_string());
        }
        let n = reader.read(&mut buf).map_err(|e| tf("Download failed: {error}", &[("error", &e)]))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > MAX_DOWNLOAD {
            return Err(t("The download is larger than expected").to_string());
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Makes the splash theme, the GRUB theme and the Limine wallpaper from
/// your image (`screen`: the splash's resolution; `menu`: GRUB's and
/// Limine's). Blocking.
pub fn from_image(path: &Path, opts: &Options, screen: (u32, u32), menu: (u32, u32), env: &Env) -> Result<FromImage, String> {
    let src = image::load(path)?;
    remember_image(env, path);
    let scratch = Scratch(env.scratch());
    let splash_dir = scratch.0.join(super::SPLASH_NAME);
    image::write_splash(&splash_dir, &src, opts, screen)?;
    check(Kind::Plymouth, &splash_dir, super::SPLASH_NAME, None)?;
    let grub_dir = scratch.0.join(super::GRUB_IMAGE_NAME);
    image::write_grub(&grub_dir, &src, opts, menu)?;
    check(Kind::Grub, &grub_dir, super::GRUB_IMAGE_NAME, None)?;
    // Limine draws its entries in the middle of the screen: a logo goes
    // below them, smaller (a photo still fills the screen).
    let wall = scratch.0.join("wallpaper.png");
    let wall_opts = Options { position: image::Position::Lower, scale: opts.scale.min(LIMINE_LOGO_SCALE), ..opts.clone() };
    image::write_wallpaper(&wall, &src, &wall_opts, menu)?;
    // The three belong together: all replace what was staged, or none does.
    let splash = env.stage(Kind::Plymouth).join(super::SPLASH_NAME);
    let grub = env.stage(Kind::Grub).join(super::GRUB_IMAGE_NAME);
    let wallpaper = env.wallpaper();
    replace_all(env, &[(&splash, &splash_dir), (&grub, &grub_dir), (&wallpaper, &wall)])?;
    Ok(FromImage { splash: Staged { name: super::SPLASH_NAME.into(), dir: splash, include: None }, grub: Staged { name: super::GRUB_IMAGE_NAME.into(), dir: grub, include: None }, wallpaper })
}

/// Hex digits of a plan digest (SHA-256).
const DIGEST_HEX: usize = 64;
/// How many of them name a request file.
const REQUEST_NAME_HEX: usize = 16;
/// Names tried for one request before giving up.
const REQUEST_NAME_TRIES: u32 = 64;

/// Writes an approved request for the root side and returns its path,
/// named after its plan's digest, which must be a SHA-256 in lowercase hex
/// (anything else never reaches a path), and this process and moment.
///
/// Every apply gets a file of its own, created here and never one that
/// was there: two applies of the same plan (Studio and `mandara msg boot
/// apply`, or one asked twice) each wait for approval with their own
/// request, and each removes only its own.
pub fn write_request(env: &Env, approved: &Approved) -> Result<PathBuf, String> {
    use std::io::Write as _;
    let digest = approved.digest.as_str();
    if digest.len() != DIGEST_HEX || !digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("the approved plan's digest isn't a SHA-256".into());
    }
    let dir = env.requests();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Requests a stopped companion never got to remove.
    mandara_services::theme_pkg::clean_stale(&dir, "");
    let body = serde_json::to_string_pretty(approved).map_err(|e| e.to_string())?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    for n in 0..REQUEST_NAME_TRIES {
        let path = dir.join(format!("{}-{}-{nanos:x}-{n}.json", &digest[..REQUEST_NAME_HEX], std::process::id()));
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if let Err(e) = file.write_all(body.as_bytes()) {
            let _ = std::fs::remove_file(&path);
            return Err(format!("{}: {e}", path.display()));
        }
        return Ok(path);
    }
    Err(format!("{}: no free name for the request", dir.display()))
}

/// Runs this companion's `admin <args>` as root and returns its outcome:
/// from the root-owned copy when it is this very build (or a package's
/// root-owned companion), else one approval installs the running
/// companion's own inode as that copy and runs it. Blocking.
pub fn run_admin(args: &[&std::ffi::OsStr]) -> Result<helper::Outcome, String> {
    use mandara_config::admin::{self, RootCopy};
    let args: Vec<OsString> = std::iter::once(OsString::from(mandara_services::boot::protocol::ADMIN)).chain(args.iter().map(OsString::from)).collect();
    let (prog, argv) = match admin::current_copy_exe(RootCopy::BootLook) {
        Some(exe) => admin::pkexec(&exe, args),
        None => admin::setup_and_run_as(RootCopy::BootLook, args).map_err(|e| e.to_string())?,
    };
    let out = std::process::Command::new(&prog).args(&argv).stdin(std::process::Stdio::null()).output().map_err(|e| format!("{}: {e}", prog.to_string_lossy()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let start = stdout.find('{');
    match start.and_then(|s| serde_json::from_str::<helper::Outcome>(&stdout[s..]).ok()) {
        Some(o) => Ok(o),
        // pkexec: 126 = dismissed, 127 = not authorised.
        None if matches!(out.status.code(), Some(126 | 127)) => Err(t("Not authorised: nothing was changed").to_string()),
        None => Err(format!("{}{}", stdout.trim(), String::from_utf8_lossy(&out.stderr).trim())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_find_the_theme_and_name_it_safely() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(&dir.path().join("cache"));
        let src = dir.path().join("My Cool Theme!");
        std::fs::create_dir_all(src.join("inner/icons")).unwrap();
        std::fs::write(src.join("inner/theme.txt"), "desktop-image: \"bg.png\"\n").unwrap();
        std::fs::write(src.join("inner/bg.png"), "p").unwrap();
        std::fs::write(src.join("inner/install.sh"), "rm -rf ~").unwrap();
        let cancel = AtomicBool::new(false);
        let got = import(src.to_str().unwrap(), &env, false, &cancel).unwrap();
        assert_eq!(got.kind, Kind::Grub);
        assert_eq!(got.staged.name, "mandara-inner");
        assert!(got.staged.dir.join("theme.txt").is_file() && !got.staged.dir.join("install.sh").exists());
        // A URL needs your confirmation, and only https.
        assert!(import("https://example.com/t.tar.gz", &env, false, &cancel).is_err());
        assert!(import("http://example.com/t.tar.gz", &env, true, &cancel).is_err());
        assert!(import("file:///etc", &env, true, &cancel).is_err());
        // Nothing theme-like inside.
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(import(empty.to_str().unwrap(), &env, false, &cancel).is_err());
    }

    #[test]
    fn plymouth_imports_keep_their_name_and_must_match() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(&dir.path().join("cache"));
        let src = dir.path().join("glow");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("glow.plymouth"), "[Plymouth Theme]\nModuleName=script\n[script]\nImageDir=/usr/share/plymouth/themes/glow\nScriptFile=/usr/share/plymouth/themes/glow/glow.script\n").unwrap();
        std::fs::write(src.join("glow.script"), "x").unwrap();
        let cancel = AtomicBool::new(false);
        let got = import(src.to_str().unwrap(), &env, false, &cancel).unwrap();
        assert_eq!((got.kind, got.staged.name.as_str()), (Kind::Plymouth, "glow"));
        let other = dir.path().join("renamed");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::copy(src.join("glow.plymouth"), other.join("glow.plymouth")).unwrap();
        assert!(import(other.to_str().unwrap(), &env, false, &cancel).is_err());
    }

    #[test]
    fn grub2_themes_layout_is_assembled_like_its_script_would() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        for (f, body) in [("r/common/terminus-16.pf2", "f"), ("r/common/makefont.sh", "x"), ("r/config/theme-1080p.txt", "desktop-image: \"background.jpg\"\n+ boot_menu {\n selected_item_pixmap_style = \"select_*.png\"\n}\n"), ("r/backgrounds/1080p/background-vimix.jpg", "j"), ("r/assets/assets-color/icons-1080p/arch.png", "i"), ("r/assets/assets-select/select-1080p/select_c.png", "s"), ("r/assets/info-1080p.png", "n")] {
            let p = src.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let parts = [
            Copy { from: "r/common/*.pf2", to: "" },
            Copy { from: "r/config/theme-1080p.txt", to: "theme.txt" },
            Copy { from: "r/backgrounds/1080p/background-vimix.jpg", to: "background.jpg" },
            Copy { from: "r/assets/assets-color/icons-1080p/", to: "icons" },
            Copy { from: "r/assets/assets-select/select-1080p/*.png", to: "" },
            Copy { from: "r/assets/info-1080p.png", to: "info.png" },
        ];
        let out = dir.path().join("out");
        for c in &parts {
            copy_part(&src, c, &out).unwrap();
        }
        assert_eq!(archive::files(&out), ["background.jpg", "icons/arch.png", "info.png", "select_c.png", "terminus-16.pf2", "theme.txt"].map(PathBuf::from));
        theme::check_grub(&out).unwrap();
        assert!(copy_part(&src, &Copy { from: "r/missing.txt", to: "x" }, &out).is_err());
    }

    fn theme(dir: &Path, body: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("theme.txt"), body).unwrap();
        dir.to_path_buf()
    }

    fn body(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("theme.txt")).unwrap()
    }

    /// A replacement stopped half way (the companion killed after it parked
    /// the older stage, before or after placing some of the new one) is
    /// rolled back by the next stage operation: the older stage is whole
    /// again, and nothing the caller sweeps after a stop held it.
    #[test]
    fn a_stopped_replacement_is_rolled_back_by_the_next_one() {
        for placed in [0, 1, 2, 3] {
            let dir = tempfile::tempdir().unwrap();
            let env = Env::under(dir.path());
            let (a, b, c) = (env.stage(Kind::Plymouth).join("one"), env.stage(Kind::Grub).join("two"), env.stage(Kind::Grub).join("new"));
            theme(&a, "old one");
            theme(&b, "old two");
            // What a stopped companion leaves: the journal, the older
            // versions parked in it, `placed` of the new ones in place.
            let scratch = env.scratch();
            let built = [theme(&scratch.join("one"), "new one"), theme(&scratch.join("two"), "new two"), theme(&scratch.join("new"), "brand new")];
            let items = [(a.as_path(), built[0].as_path()), (b.as_path(), built[1].as_path()), (c.as_path(), built[2].as_path())];
            let txn = env.root.join(TRANSACTION);
            std::fs::create_dir_all(&txn).unwrap();
            let entries: Vec<Entry> = items.iter().map(|(d, _)| Entry { dest: d.to_path_buf(), existed: d.exists() }).collect();
            std::fs::write(txn.join(MANIFEST), serde_json::to_vec(&entries).unwrap()).unwrap();
            for (n, e) in entries.iter().enumerate().filter(|(_, e)| e.existed) {
                std::fs::rename(&e.dest, txn.join(n.to_string())).unwrap();
            }
            for (dest, from) in &items[..placed] {
                std::fs::rename(from, dest).unwrap();
            }
            // The caller sweeps the stopped companion's scratch folder.
            std::fs::remove_dir_all(&scratch).unwrap();
            // The next operation finishes the old one first.
            let next = theme(&dir.path().join("built-other"), "other");
            commit(&env, Kind::Grub, "other", &next).unwrap();
            assert_eq!((body(&a), body(&b)), ("old one".into(), "old two".into()), "placed {placed}");
            assert!(!c.exists(), "what the stopped one placed is gone (placed {placed})");
            assert_eq!(body(&env.stage(Kind::Grub).join("other")), "other");
            assert!(!txn.exists(), "the journal is cleared");
        }
    }

    /// A replacement stopped after it committed keeps the new stage, even
    /// when it was stopped while clearing its journal (the manifest and
    /// some older versions still there); one stopped before parking
    /// anything leaves the old stage as it was.
    #[test]
    fn a_committed_or_unstarted_replacement_keeps_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(dir.path());
        let (a, b) = (env.stage(Kind::Grub).join("one"), env.stage(Kind::Grub).join("two"));
        theme(&a, "new one");
        theme(&b, "brand new");
        // Committed, then stopped half way through clearing: the manifest
        // and one parked older version are left; the new one placed at `b`
        // wasn't there before.
        let retired = env.root.join(format!("{RETIRED}1-2"));
        theme(&retired.join("0"), "old one");
        std::fs::write(retired.join(MANIFEST), serde_json::to_vec(&[Entry { dest: a.clone(), existed: true }, Entry { dest: b.clone(), existed: false }]).unwrap()).unwrap();
        recover_interrupted(&env).unwrap();
        assert_eq!((body(&a), body(&b)), ("new one".into(), "brand new".into()), "a committed replacement is never undone");
        assert!(!retired.exists(), "what was left of its journal is cleared");
        // No manifest yet: nothing was parked.
        let txn = env.root.join(TRANSACTION);
        std::fs::create_dir_all(&txn).unwrap();
        recover_interrupted(&env).unwrap();
        assert_eq!(body(&a), "new one");
        assert!(!txn.exists());
        // A replacement commits by retiring its journal: none is left.
        let built = theme(&dir.path().join("built"), "newer one");
        replace_all(&env, &[(&a, &built)]).unwrap();
        assert_eq!(body(&a), "newer one");
        let left: Vec<String> = std::fs::read_dir(&env.root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("transaction")).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// Two applies of the same plan each get their own request file: one
    /// that ends (and removes its request) never takes away the request
    /// of another still waiting for approval.
    #[test]
    fn every_apply_writes_its_own_request() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(dir.path());
        let approved = Approved { request: crate::plan::Request::Splash { theme: crate::plan::SplashChoice::Installed { name: "spinner".into() } }, digest: "ab".repeat(32) };
        let first = write_request(&env, &approved).unwrap();
        let second = write_request(&env, &approved).unwrap();
        assert_ne!(first, second);
        std::fs::remove_file(&second).unwrap();
        let waiting: Approved = serde_json::from_slice(&std::fs::read(&first).unwrap()).unwrap();
        assert_eq!(waiting, approved, "the first apply's request is still there");
        assert!(write_request(&env, &Approved { digest: "../x".into(), ..approved }).is_err());
    }

    /// A failure while placing puts every older version back at once, and
    /// a replacement that worked leaves no journal.
    #[test]
    fn a_failed_replacement_puts_the_older_stage_back() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(dir.path());
        let a = env.stage(Kind::Plymouth).join("one");
        theme(&a, "old one");
        let built = theme(&dir.path().join("built"), "new one");
        // The second item's source doesn't exist: placing it fails.
        let missing = dir.path().join("missing");
        let b = env.stage(Kind::Grub).join("two");
        assert!(replace_all(&env, &[(&a, &built), (&b, &missing)]).is_err());
        assert_eq!(body(&a), "old one");
        assert!(!b.exists() && !env.root.join(TRANSACTION).exists());
        let built = theme(&dir.path().join("built"), "new one");
        replace_all(&env, &[(&a, &built)]).unwrap();
        assert_eq!(body(&a), "new one");
        assert!(!env.root.join(TRANSACTION).exists());
    }

    /// Downloads every catalog entry from its pinned URL, checks the
    /// SHA-256 and stages it (network; run with `--ignored`).
    #[test]
    #[ignore = "downloads every catalog theme"]
    fn every_catalog_theme_downloads_verifies_and_stages() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(dir.path());
        let cancel = AtomicBool::new(false);
        let mut failed = Vec::new();
        for t in super::super::catalog::CATALOG {
            for v in t.variants {
                if let Err(e) = stage_catalog(t, v, &env, &|_| {}, &cancel) {
                    failed.push(format!("{}/{}: {e}", t.id, v.id));
                }
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }
}
