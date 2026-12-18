//! The root side: `mandara-boot-look admin …`, started by this companion
//! (for Studio or `mandara msg boot apply|restore`) through pkexec from its
//! root-owned copy (`mandara_config::admin::BOOT_LOOK_EXE`, or a package's
//! root-owned companion), never from a copy the user can change.
//!
//! This is a security boundary, and it changes what the machine boots
//! with. The helper:
//!
//! * accepts only the fixed actions of [`Action::parse`]: `apply <file>`
//!   (a [`super::plan::Approved`] request) and `restore <id|latest>`,
//!   each optionally `--op <id>`: the operation it notes, once it holds
//!   the lock, in [`OPERATIONS_DIR`] (running, then its outcome), so a
//!   caller that stopped waiting can still learn how it ended;
//! * detects the system itself, with root's view, never from what the
//!   caller says; copies the staged theme into a root-owned folder with
//!   the archive rules (theme file types only, no links), checks it there,
//!   and rebuilds the plan: a digest that differs from the approved one
//!   changes nothing and prints the new plan;
//! * runs only the programs the plan names, from root-owned system
//!   folders, with a cleared environment and no input;
//! * backs up every file before changing it into
//!   `/var/lib/mandara-boot/backups/<id>/` (the record readable by you,
//!   the copies by root only), rebuilds GRUB's menu into a scratch file
//!   and checks it with `grub-script-check` before it replaces the old
//!   one, and puts everything back when a step fails;
//! * [`restore`] undoes an apply: unchanged files come back whole, files
//!   you edited since get only Mandara's lines reverted, and the menu or
//!   initramfs is rebuilt the same checked way.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};


use super::detect::{self, Detection};
use super::edit;
use super::plan::{self, Approved, GRUB_NEW_SUFFIX, Request, Step};
use super::theme::{self, Kind};
use mandara_services::boot::{BACKUP_DIR, INCOMING_DIR, INSTALLED_FILE, OPERATIONS_DIR, STATE_DIR, Sys};

use crate::archive;

pub use mandara_services::boot::helper::*;

/// Largest request file read.
const REQUEST_MAX: u64 = 1 << 20;
/// Output lines of a failed command kept for the message.
const TAIL_LINES: usize = 12;
/// Largest staged wallpaper accepted.
const WALLPAPER_MAX: u64 = 32 << 20;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
/// `PATH` for the programs the helper runs.
const SAFE_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Apply(PathBuf),
    Restore(String),
}

impl Action {
    pub const USAGE: &str = "usage: mandara-boot-look admin apply <request.json> | restore <latest|ID> [--op <ID>]";

    /// The action and its operation id. The request file may be named in
    /// any encoding (a home folder that isn't UTF-8).
    pub fn parse(args: &[OsString]) -> Result<(Action, Option<String>), String> {
        let usage = || Self::USAGE.to_string();
        let (args, op) = match args {
            [rest @ .., flag, op] if flag == "--op" => {
                let op = op.to_str().filter(|op| valid_op(op)).ok_or_else(usage)?;
                (rest, Some(op.to_string()))
            }
            _ => (args, None),
        };
        let action = match args {
            [verb, file] if verb == "apply" && Path::new(file).is_absolute() => Action::Apply(PathBuf::from(file)),
            [verb, id] if verb == "restore" => match id.to_str() {
                Some(id) if id == "latest" || valid_id(id) => Action::Restore(id.to_string()),
                _ => return Err(usage()),
            },
            _ => return Err(usage()),
        };
        Ok((action, op))
    }
}


/// Runs the plan's programs.
pub trait Runner {
    /// Runs argv; Ok(stdout) on success, Err(the output's tail) otherwise.
    fn run(&self, argv: &[String]) -> Result<String, String>;
}

/// The real runner: root-owned programs from system folders only.
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, argv: &[String]) -> Result<String, String> {
        let prog = Path::new(argv.first().ok_or("empty command")?);
        let allowed = prog.parent().is_some_and(|d| detect::TOOL_DIRS.iter().any(|t| Path::new(t) == d)) && mandara_config::admin::trusted_root_file(prog);
        if !allowed {
            return Err(format!("{} isn't a root-owned system program", prog.display()));
        }
        let out = Command::new(prog).args(&argv[1..]).env_clear().env("PATH", SAFE_PATH).env("LANG", "C").env("LC_ALL", "C").env("HOME", "/root").stdin(Stdio::null()).output().map_err(|e| format!("{}: {e}", prog.display()))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let tail: Vec<&str> = text.lines().rev().take(TAIL_LINES).collect();
            Err(format!("{} failed ({}):\n{}", argv.join(" "), out.status, tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
        }
    }
}

/// The theme folders Mandara installed ([`INSTALLED_FILE`]).
pub fn load_installed(sys: &Sys) -> Installed {
    detect::read(sys, INSTALLED_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_installed(installed: &Installed, sys: &Sys) -> Result<(), String> {
    write_file(sys, Path::new(INSTALLED_FILE), serde_json::to_string_pretty(installed).unwrap_or_default().as_bytes(), 0o644)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS` (UTC) of Unix seconds `t`.
fn stamp(t: u64) -> String {
    let days = (t / 86_400) as i64;
    let secs = t % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// Links followed when resolving a config file that is itself a link.
const LINK_HOPS: usize = 8;

/// The file a path on `sys` really names: a symlinked config
/// (`/etc/default/grub` kept in a dotfile repository, a NixOS-style
/// `limine.conf`) is changed where it lives, so the link itself survives
/// every apply and every rollback. An absolute target is a path on `sys`
/// (re-rooted in tests); a dangling link resolves to where it points.
fn resolve_link(sys: &Sys, path: &Path) -> Result<PathBuf, String> {
    let mut real = path.to_path_buf();
    for _ in 0..LINK_HOPS {
        let Ok(target) = std::fs::read_link(&real) else { return Ok(real) };
        real = if target.is_absolute() { sys.path(&target) } else { real.parent().unwrap_or(Path::new("/")).join(target) };
    }
    Err(format!("{} is a chain of links that is too long", path.display()))
}

/// Writes `bytes` to system path `path` through a scratch file in the
/// same folder (a crash leaves the old file or the new one, never half).
/// A link is written through, never replaced.
pub fn write_file(sys: &Sys, path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let real = resolve_link(sys, &sys.path(path))?;
    let dir = real.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mode = std::fs::metadata(&real).map(|m| m.permissions().mode() & 0o7777).unwrap_or(mode);
    let tmp = dir.join(format!(".{}.{}", real.file_name().unwrap_or_default().to_string_lossy(), super::MARK));
    // The scratch name is predictable: clear whatever sits there (a link
    // included, removed rather than followed) and create it fresh, so the
    // bytes never land in a file someone else chose.
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", tmp.display())),
    }
    let result = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        // FAT has no modes: best effort.
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
        std::fs::rename(&tmp, &real).map_err(|e| format!("{}: {e}", real.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn read_text(sys: &Sys, path: &Path) -> Result<String, String> {
    std::fs::read_to_string(sys.path(path)).map_err(|e| format!("{}: {e}", path.display()))
}

/// Copies a tree (theme folders between file systems), theme files only.
fn install_dir(from: &Path, to: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    archive::copy_tree(from, to, archive::INSTALL_LIMITS)?;
    for f in archive::files(to) {
        let _ = std::fs::set_permissions(to.join(f), std::fs::Permissions::from_mode(0o644));
    }
    Ok(())
}

/// Puts a copy of the theme folder `from` at `real`, through a scratch
/// copy as files are: copied in full beside `real` first, then moved into
/// place, so a copy that fails (a full disk, a file over the limits)
/// leaves the folder that was there as it was, never half a theme. The
/// folder it replaces is moved aside and removed only once the new one is
/// in place.
fn replace_dir(from: &Path, real: &Path) -> Result<(), String> {
    let shown = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let name = real.file_name().ok_or("no folder name")?.to_string_lossy().into_owned();
    let parent = real.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(parent).map_err(|e| shown(parent, e))?;
    let new = parent.join(format!(".{name}.{}-new", super::MARK));
    let old = parent.join(format!(".{name}.{}-old", super::MARK));
    let _ = std::fs::remove_dir_all(&new);
    if let Err(e) = install_dir(from, &new) {
        let _ = std::fs::remove_dir_all(&new);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);
    let had = std::fs::symlink_metadata(real).is_ok();
    if had && let Err(e) = std::fs::rename(real, &old) {
        let _ = std::fs::remove_dir_all(&new);
        return Err(shown(real, e));
    }
    if let Err(e) = std::fs::rename(&new, real) {
        if had {
            let _ = std::fs::rename(&old, real);
        }
        let _ = std::fs::remove_dir_all(&new);
        return Err(shown(real, e));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// An apply in progress: what to undo if a step fails.
struct Journal<'a> {
    sys: &'a Sys,
    dir: PathBuf,
    record: Record,
    ran: Vec<Step>,
}

impl Journal<'_> {
    fn backup(&mut self, path: &Path) -> Result<(), String> {
        if self.record.files.iter().any(|f| f.path == path) {
            return Ok(());
        }
        let real = self.sys.path(path);
        // `metadata` follows a link: a symlinked config is backed up by its
        // content and written through (`write_file`), so the link stays.
        let existed = std::fs::metadata(&real).is_ok_and(|m| m.is_file());
        let copy = if existed {
            use std::os::unix::fs::PermissionsExt as _;
            let name = format!("file-{}", self.record.files.len());
            let dest = self.dir.join(&name);
            std::fs::copy(&real, &dest).map_err(|e| format!("backing up {}: {e}", path.display()))?;
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
            Some(name)
        } else {
            None
        };
        self.record.files.push(FileBackup { path: path.to_path_buf(), existed, copy, after: None, edit: Edit::Whole });
        Ok(())
    }

    fn set_edit(&mut self, path: &Path, edit: Edit) {
        if let Some(f) = self.record.files.iter_mut().find(|f| f.path == path) {
            f.edit = edit;
        }
    }

    /// Puts every backed-up file back and removes installed folders.
    fn rollback(&mut self, runner: &dyn Runner) -> Vec<String> {
        let mut problems = Vec::new();
        for f in self.record.files.iter().rev() {
            if let Err(e) = put_back(self.sys, &self.dir, f) {
                problems.push(e);
            }
        }
        for d in self.record.dirs.iter().rev() {
            let real = self.sys.path(&d.path);
            let back = match &d.previous {
                Some(prev) => replace_dir(&self.dir.join(prev), &real),
                None => match std::fs::remove_dir_all(&real) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", d.path.display())),
                    _ => Ok(()),
                },
            };
            if let Err(e) = back {
                problems.push(e);
            }
        }
        // Configs are back: bring what was built from them back too.
        let regen: Vec<Step> = self.ran.iter().filter(|s| matches!(s, Step::Initramfs { .. } | Step::LimineEnroll { .. })).cloned().collect();
        for step in regen {
            if let Err(e) = run_step(self.sys, runner, &step) {
                problems.push(e);
            }
        }
        self.record.state = State::RolledBack;
        problems
    }
}

/// Restores one file from its backup copy (or removes it if it was new).
fn put_back(sys: &Sys, dir: &Path, f: &FileBackup) -> Result<(), String> {
    match &f.copy {
        Some(copy) => {
            let bytes = std::fs::read(dir.join(copy)).map_err(|e| format!("{}: {e}", f.path.display()))?;
            write_file(sys, &f.path, &bytes, 0o644)
        }
        // The file was new: remove only what Mandara wrote. A symlink may
        // have been retargeted since Apply — never delete a different file
        // the link now names (hash must still match `after`).
        None => {
            let real = resolve_link(sys, &sys.path(&f.path))?;
            if let Some(expected) = &f.after
                && super::sha256_file(&real).as_ref() != Some(expected)
            {
                return Ok(());
            }
            match std::fs::remove_file(&real) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("{}: {e}", f.path.display())),
            }
        }
    }
}

/// Runs one regeneration step (also used by restore).
fn run_step(sys: &Sys, runner: &dyn Runner, step: &Step) -> Result<(), String> {
    let s = |p: &Path| p.display().to_string();
    match step {
        Step::GrubPreflight { mkconfig, check, cfg } | Step::GrubConfig { mkconfig, check, cfg } => {
            // Build and publish beside the resolved target so a grub.cfg that
            // is a cross-filesystem symlink (separate /boot → root) still
            // renames atomically (no EXDEV), and same-FS targets stay atomic.
            let real = resolve_link(sys, &sys.path(cfg))?;
            let tmp = real.with_file_name(format!(
                ".{}.{GRUB_NEW_SUFFIX}",
                real.file_name().unwrap_or_default().to_string_lossy()
            ));
            let result = (|| {
                runner.run(&[s(mkconfig), "-o".into(), tmp.display().to_string()])?;
                if let Some(check) = check {
                    runner.run(&[s(check), tmp.display().to_string()])?;
                }
                let text = std::fs::read_to_string(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
                if !text.contains("menuentry") && !text.contains("blscfg") {
                    return Err(format!("{} has no boot entries, so it wasn't used", tmp.display()));
                }
                if matches!(step, Step::GrubConfig { .. }) {
                    std::fs::rename(&tmp, &real).map_err(|e| format!("{}: {e}", cfg.display()))?;
                }
                Ok(())
            })();
            let _ = std::fs::remove_file(&tmp);
            result
        }
        Step::LimineEnroll { tool } => runner.run(&[s(tool)]).map(|_| ()),
        Step::Initramfs { argv } => runner.run(argv).map(|_| ()),
        Step::PlymouthDefault { tool, name } => {
            runner.run(&[s(tool), name.clone()])?;
            let now = runner.run(&[s(tool)])?;
            if now.trim() != name {
                return Err(format!("plymouth-set-default-theme reports {:?}, not {name}", now.trim()));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Copies the staged theme (or wallpaper) into root's own folder and checks
/// it there. Returns its path.
///
/// The request names the staged folder, and anyone who can edit the
/// request file could name any folder root can read: with `owner` (the
/// account that asked), only that account's own files are taken, read
/// without following links ([`archive::copy_tree_as`]).
fn take_in(req: &Request, scratch: &Path, owner: Option<u32>) -> Result<Option<PathBuf>, String> {
    if let Some((staged, kind)) = req.staged() {
        let to = scratch.join(&staged.name);
        archive::copy_tree_as(&staged.dir, &to, archive::INSTALL_LIMITS, owner)?;
        match kind {
            Kind::Grub => theme::check_grub(&to).map(|_| ())?,
            Kind::Refind => theme::check_refind(&to, &staged.name, staged.include.as_deref().unwrap_or_default())?,
            Kind::Plymouth => theme::check_plymouth(&to, &staged.name, None).map(|_| ())?,
        }
        return Ok(Some(to));
    }
    if let Request::LimineStyle { style } = req
        && let Some(w) = &style.wallpaper
    {
        let bytes = archive::read_file_as(w, WALLPAPER_MAX, owner)?;
        if !bytes.starts_with(PNG_MAGIC) {
            return Err("the wallpaper must be a PNG".into());
        }
        let to = scratch.join("wallpaper.png");
        std::fs::write(&to, bytes).map_err(|e| e.to_string())?;
        return Ok(Some(to));
    }
    Ok(None)
}

/// Applies `approved` on `sys` (root's view of the system). `owner` is the
/// account that asked (see [`take_in`]).
pub fn apply(sys: &Sys, det: &Detection, approved: &Approved, runner: &dyn Runner, owner: Option<u32>) -> Result<Outcome, (i32, Outcome)> {
    let fail = |code: i32, message: String| (code, Outcome { ok: false, backup: None, message, plan: None });
    let req = &approved.request;
    req.validate().map_err(|e| fail(EXIT_USAGE, e))?;
    let incoming = sys.path(INCOMING_DIR);
    let _ = std::fs::create_dir_all(&incoming);
    let scratch = incoming.join(format!("{}-{}", std::process::id(), now()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).map_err(|e| fail(EXIT_FAILED, format!("{}: {e}", scratch.display())))?;
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(scratch.clone());
    let taken = take_in(req, &scratch, owner).map_err(|e| fail(EXIT_FAILED, e))?;
    let plan = plan::build(det, req, taken.as_deref()).map_err(|e| fail(EXIT_UNSUPPORTED, e))?;
    if plan.digest() != approved.digest {
        return Err((EXIT_PLAN_CHANGED, Outcome { ok: false, backup: None, message: "With admin rights the system looks different from what you approved, so nothing was changed. Review the new plan.".into(), plan: Some(plan) }));
    }
    // Theme folders Mandara may replace: its own, or new ones.
    let mut installed = load_installed(sys);
    for step in &plan.steps {
        if let Step::InstallTheme { to, .. } = step
            && sys.path(to).exists()
            && !installed.dirs.contains(to)
        {
            return Err(fail(EXIT_FAILED, format!("{} exists and wasn't installed by Mandara, so it was left as it is", to.display())));
        }
    }
    let created = now();
    let mut id = format!("{}-{}", stamp(created), req.slug());
    let backups = sys.path(BACKUP_DIR);
    let mut n = 1;
    while backups.join(&id).exists() {
        n += 1;
        id = format!("{}-{}-{n}", stamp(created), req.slug());
    }
    let dir = backups.join(&id);
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(&dir).map_err(|e| fail(EXIT_FAILED, format!("{}: {e}", dir.display())))?;
        let _ = std::fs::set_permissions(sys.path(super::STATE_DIR), std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
    }
    let what = match req {
        Request::MenuTheme { theme, .. } => theme.name.clone(),
        Request::LimineStyle { .. } => "Limine look".into(),
        Request::Splash { theme: plan::SplashChoice::Installed { name } } => name.clone(),
        Request::Splash { theme: plan::SplashChoice::Staged(s) } => s.name.clone(),
    };
    let mut j = Journal { sys, dir: dir.clone(), record: Record { id: id.clone(), created, kind: req.slug().into(), what, state: State::Applied, files: Vec::new(), dirs: Vec::new(), regenerate: Vec::new() }, ran: Vec::new() };
    let total = plan.steps.len();
    for (i, step) in plan.steps.iter().enumerate() {
        say(&format!("step {}/{total}: {}", i + 1, step.detail()));
        if let Err(e) = exec(&mut j, step, taken.as_deref(), runner) {
            // A rebuild that failed half way is rebuilt again from the
            // restored configs.
            if matches!(step, Step::Initramfs { .. } | Step::LimineEnroll { .. }) {
                j.ran.push(step.clone());
            }
            let problems = j.rollback(runner);
            let _ = write_file(sys, &sys.system_path(&dir.join("record.json")), serde_json::to_string_pretty(&j.record).unwrap_or_default().as_bytes(), 0o644);
            let mut message = format!("{e}\nEverything was put back as it was.");
            if !problems.is_empty() {
                message = format!("{e}\nPutting things back also had problems:\n{}", problems.join("\n"));
            }
            return Err(fail(EXIT_FAILED, message));
        }
        j.ran.push(step.clone());
    }
    for f in &mut j.record.files {
        f.after = super::sha256_file(&sys.path(&f.path));
    }
    j.record.regenerate = plan.steps.iter().filter(|s| matches!(s, Step::GrubConfig { .. } | Step::Initramfs { .. } | Step::LimineEnroll { .. })).cloned().collect();
    for d in &j.record.dirs {
        if !installed.dirs.contains(&d.path) {
            installed.dirs.push(d.path.clone());
        }
    }
    let saved = save_installed(&installed, sys).and_then(|()| write_file(sys, &sys.system_path(&dir.join("record.json")), serde_json::to_string_pretty(&j.record).unwrap_or_default().as_bytes(), 0o644));
    if let Err(e) = saved {
        return Err(fail(EXIT_FAILED, format!("Applied, but the backup record couldn't be saved: {e}")));
    }
    Ok(Outcome { ok: true, backup: Some(id), message: "Applied. The previous setup is backed up; Restore puts it back.".into(), plan: Some(plan) })
}

/// Runs one step of an apply.
fn exec(j: &mut Journal<'_>, step: &Step, taken: Option<&Path>, runner: &dyn Runner) -> Result<(), String> {
    let sys = j.sys;
    match step {
        Step::GrubPreflight { .. } => run_step(sys, runner, step),
        Step::Backup { path } => j.backup(path),
        Step::InstallTheme { to, .. } => {
            let from = taken.ok_or("the staged theme went missing")?;
            let real = sys.path(to);
            let mut previous = None;
            if real.exists() {
                let name = format!("dir-{}", j.record.dirs.len());
                install_dir(&real, &j.dir.join(&name))?;
                previous = Some(name);
            }
            j.record.dirs.push(DirChange { path: to.clone(), previous });
            replace_dir(from, &real)
        }
        Step::MakeFont { tool, size, font, out } => runner.run(&[tool.display().to_string(), "-s".into(), size.to_string(), "-o".into(), out.display().to_string(), font.display().to_string()]).map(|_| ()),
        Step::GrubKeys { file, keys } => {
            let (text, previous) = edit::grub_set(&read_text(sys, file)?, keys)?;
            j.set_edit(file, Edit::GrubKeys { previous });
            write_file(sys, file, text.as_bytes(), 0o644)
        }
        Step::GrubDropIn { file, keys } => {
            j.set_edit(file, Edit::Owned);
            write_file(sys, file, edit::grub_dropin(keys)?.as_bytes(), 0o644)
        }
        Step::GrubConfig { .. } => {
            if let Step::GrubConfig { cfg, .. } = step {
                j.set_edit(cfg, Edit::Generated);
            }
            run_step(sys, runner, step)
        }
        Step::LimineOptions { file, options } => {
            let before = read_text(sys, file)?;
            let entries = |t: &str| t.lines().filter(|l| l.trim_start().starts_with('/')).count();
            let text = edit::limine_set(&before, options)?;
            // Self-check: the entries are exactly as they were.
            if entries(&text) != entries(&before) || edit::limine_restore(&text) != edit::limine_restore(&before) {
                return Err("the Limine edit would change more than the look options".into());
            }
            j.set_edit(file, Edit::LimineBlock);
            write_file(sys, file, text.as_bytes(), 0o644)
        }
        Step::CopyFile { to, .. } => {
            let from = taken.ok_or("the staged wallpaper went missing")?;
            j.set_edit(to, Edit::Owned);
            let bytes = std::fs::read(from).map_err(|e| e.to_string())?;
            write_file(sys, to, &bytes, 0o644)
        }
        Step::LimineEnroll { .. } | Step::Initramfs { .. } => run_step(sys, runner, step),
        Step::RefindInclude { file, include } => {
            let text = edit::refind_set(&read_text(sys, file)?, include)?;
            j.set_edit(file, Edit::RefindBlock);
            write_file(sys, file, text.as_bytes(), 0o644)
        }
        Step::PlymouthDefault { tool, .. } => {
            let previous = runner.run(&[tool.display().to_string()]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            j.set_edit(Path::new(plan::PLYMOUTHD_CONF), Edit::PlymouthConf { previous });
            run_step(sys, runner, step)
        }
    }
}

/// Undoes the apply `id` (`latest`: the newest one still applied).
pub fn restore(sys: &Sys, id: &str, runner: &dyn Runner) -> Result<Outcome, (i32, Outcome)> {
    let fail = |code: i32, message: String| (code, Outcome { ok: false, backup: None, message, plan: None });
    let mut record = if id == "latest" { latest(sys).ok_or_else(|| fail(EXIT_FAILED, "There is nothing to restore".into()))? } else { records(sys).into_iter().find(|r| r.id == id).ok_or_else(|| fail(EXIT_FAILED, format!("No backup {id}")))? };
    if record.state != State::Applied {
        return Err(fail(EXIT_FAILED, format!("{} was already {}", record.id, if record.state == State::Restored { "restored" } else { "rolled back" })));
    }
    let dir = sys.path(BACKUP_DIR).join(&record.id);
    let mut notes = Vec::new();
    let mut plymouth_previous = None;
    for f in record.files.iter().rev() {
        let current = super::sha256_file(&sys.path(&f.path));
        let unchanged = current == f.after;
        let result = match (&f.edit, unchanged) {
            (Edit::Generated, _) => Ok(()),
            (Edit::PlymouthConf { previous }, _) => {
                plymouth_previous = previous.clone();
                if unchanged { put_back(sys, &dir, f) } else { Ok(()) }
            }
            (_, true) | (Edit::Whole, false) => put_back(sys, &dir, f),
            (Edit::Owned, false) => put_back(sys, &dir, f),
            (Edit::GrubKeys { previous }, false) => read_text(sys, &f.path).and_then(|t| write_file(sys, &f.path, edit::grub_restore(&t, previous).as_bytes(), 0o644)),
            (Edit::LimineBlock, false) => read_text(sys, &f.path).and_then(|t| write_file(sys, &f.path, edit::limine_restore(&t).as_bytes(), 0o644)),
            (Edit::RefindBlock, false) => read_text(sys, &f.path).and_then(|t| write_file(sys, &f.path, edit::refind_restore(&t).as_bytes(), 0o644)),
        };
        if !unchanged && !matches!(f.edit, Edit::Generated | Edit::Whole | Edit::Owned) {
            notes.push(format!("{} changed since; only Mandara's lines were reverted", f.path.display()));
        }
        result.map_err(|e| fail(EXIT_FAILED, e))?;
    }
    // The splash theme from before (when plymouthd.conf was edited since).
    for step in &record.regenerate {
        if let (Step::Initramfs { .. }, Some(prev)) = (step, &plymouth_previous)
            && let Some(p) = detect::detect(sys).plymouth
        {
            let now = runner.run(&[p.set_default.display().to_string()]).unwrap_or_default();
            if now.trim() != prev {
                runner.run(&[p.set_default.display().to_string(), prev.clone()]).map_err(|e| fail(EXIT_FAILED, e))?;
            }
        }
    }
    let mut installed = load_installed(sys);
    for d in record.dirs.iter().rev() {
        let real = sys.path(&d.path);
        match &d.previous {
            // The previous version replaces the folder whole, or not at all.
            Some(prev) => {
                replace_dir(&dir.join(prev), &real).map_err(|e| fail(EXIT_FAILED, e))?;
                if !installed.dirs.contains(&d.path) {
                    installed.dirs.push(d.path.clone());
                }
            }
            None => {
                let _ = std::fs::remove_dir_all(&real);
                installed.dirs.retain(|p| *p != d.path);
            }
        }
    }
    let _ = save_installed(&installed, sys);
    for step in &record.regenerate {
        run_step(sys, runner, step).map_err(|e| fail(EXIT_FAILED, format!("The files are back, but rebuilding failed: {e}")))?;
    }
    record.state = State::Restored;
    let _ = write_file(sys, &sys.system_path(&dir.join("record.json")), serde_json::to_string_pretty(&record).unwrap_or_default().as_bytes(), 0o644);
    let mut message = format!("Restored the setup from before {}.", record.what);
    for n in notes {
        message.push('\n');
        message.push_str(&n);
    }
    Ok(Outcome { ok: true, backup: Some(record.id), message, plan: None })
}

/// What became of writing an operation's note.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Noted {
    Written,
    /// Another operation already noted itself under this id: its note
    /// stays as it was.
    Taken,
    /// It couldn't be written (said on the error output).
    Failed,
}

/// Notes what became of operation `op` for a caller that stopped waiting,
/// keeping the newest [`OPERATIONS_KEPT`] that ended. Best effort: a note
/// that can't be written never stops the change, and is said on the error
/// output.
///
/// An id names one operation: the first to note itself under it reserves
/// it. `own`: this run reserved `op` (its "running" note) and now replaces
/// that note with its outcome. Otherwise the note is written only if
/// nothing is noted under `op` yet, so a second invocation given the same
/// id (refused by the lock, or reading a bad request) never replaces the
/// note of the operation that holds it.
fn note(sys: &Sys, op: &str, note: &Note, own: bool) -> Noted {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = sys.path(OPERATIONS_DIR);
    let bytes = serde_json::to_vec_pretty(note).unwrap_or_default();
    let path = Path::new(OPERATIONS_DIR).join(format!("{op}.json"));
    let written = std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
        .and_then(|()| {
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
            if own { write_file(sys, &path, &bytes, 0o644).map(|()| Noted::Written) } else { write_new(sys, &path, &bytes, 0o644) }
        });
    let noted = written.unwrap_or_else(|e| {
        say(&format!("the operation's note: {e}"));
        Noted::Failed
    });
    prune_notes(sys, op);
    noted
}

/// Keeps the newest [`OPERATIONS_KEPT`] notes besides `op`'s own. A note
/// whose operation still runs is never removed, however many others ended
/// meanwhile (refusals while it holds the lock): its caller may still be
/// following it.
fn prune_notes(sys: &Sys, op: &str) {
    let dir = sys.path(OPERATIONS_DIR);
    let mut notes: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.path().symlink_metadata().ok().filter(|m| m.is_file())?;
            let name = e.file_name();
            let id = name.to_str()?.strip_suffix(".json")?;
            (id != op && !matches!(operation(sys, id), OpState::Running)).then_some(())?;
            Some((meta.modified().ok()?, e.path()))
        })
        .collect();
    notes.sort_by(|a, b| b.cmp(a));
    for (_, old) in notes.into_iter().skip(OPERATIONS_KEPT.saturating_sub(1)) {
        let _ = std::fs::remove_file(old);
    }
}

/// Writes `bytes` to system path `path` only if nothing is there yet:
/// whole (through a scratch file of this process), never replacing a file
/// someone else put there first.
fn write_new(sys: &Sys, path: &Path, bytes: &[u8], mode: u32) -> Result<Noted, String> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let real = sys.path(path);
    let dir = real.parent().ok_or("no parent folder")?;
    let tmp = dir.join(format!(".{}.{}.{}", real.file_name().unwrap_or_default().to_string_lossy(), std::process::id(), super::MARK));
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", tmp.display())),
    }
    let result = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
        // A link fails where a file already is, where a rename would
        // replace it.
        match std::fs::hard_link(&tmp, &real) {
            Ok(()) => Ok(Noted::Written),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(Noted::Taken),
            Err(e) => Err(format!("{}: {e}", real.display())),
        }
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// The account that asked for the change: pkexec and sudo name it in the
/// environment they set up; from root's own shell it is root.
fn requester() -> u32 {
    ["PKEXEC_UID", "SUDO_UID"].iter().find_map(|name| std::env::var(name).ok()?.parse().ok()).unwrap_or(0)
}

/// Writes the outcome for whoever started this. Never fails: once
/// approved, the root side finishes its work even when its caller is gone
/// (Studio closed, the request stopped), where a failing print would
/// otherwise panic half way.
fn print(outcome: &Outcome) {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", serde_json::to_string_pretty(outcome).unwrap_or_default());
    let _ = out.flush();
}

/// A progress line on the error output, for the same reason never failing.
fn say(line: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

/// Reads the approved request at `file` as [`archive::read_file_as`] reads
/// a staged wallpaper: opened without waiting (a FIFO with no writer, or a
/// device, is refused at once rather than read), only a regular file of at
/// most [`REQUEST_MAX`] bytes (read with that bound whatever its size
/// claims) and, with `owner`, only one that account owns, checked on the
/// open file: the request names a path, and root would otherwise read any
/// file it can.
fn read_request(file: &Path, owner: Option<u32>) -> Result<Approved, String> {
    let bytes = archive::read_file_as(file, REQUEST_MAX, owner)?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

/// The lock file inside [`STATE_DIR`].
const LOCK_NAME: &str = ".lock";

/// Held while an apply or a restore runs: a second one (Studio reopened
/// while the first still ran as root) is refused instead of changing the
/// same files at the same time. Released when the process ends.
///
/// The lock is a file only root can open (`0600`, root's own, never
/// reached through a link). The state folder itself is readable by
/// everyone, so Studio can list the backups, and a lock on it could be
/// held by any account, which would block every apply and restore.
pub fn exclusive(sys: &Sys) -> Result<std::fs::File, String> {
    use rustix::fs::{FileType, Mode, OFlags, fchmod, fstat, open};
    let dir = sys.path(STATE_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(LOCK_NAME);
    let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let fd = open(&path, OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::from_raw_mode(0o600)).map_err(|e| shown(&e))?;
    let stat = fstat(&fd).map_err(|e| shown(&e))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_uid != rustix::process::geteuid().as_raw() {
        return Err(shown(&"not Boot look's own lock file, so nothing was changed"));
    }
    if stat.st_mode & 0o077 != 0 {
        fchmod(&fd, Mode::from_raw_mode(0o600)).map_err(|e| shown(&e))?;
    }
    let lock = std::fs::File::from(fd);
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err("Another Boot look change is still running; nothing was changed. Try again when it has finished.".into()),
        Err(std::fs::TryLockError::Error(e)) => Err(shown(&e)),
    }
}

/// `mandara-boot-look admin …`.
pub fn main(args: &[OsString]) -> i32 {
    let (action, op) = match Action::parse(args) {
        Ok(a) => a,
        Err(usage) => {
            say(&usage);
            return EXIT_USAGE;
        }
    };
    if cfg!(target_os = "freebsd") {
        print(&Outcome { ok: false, backup: None, message: "Boot look isn't supported on FreeBSD".into(), plan: None });
        return EXIT_UNSUPPORTED;
    }
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        print(&Outcome { ok: false, backup: None, message: "not running as root (Studio and `mandara msg boot apply` ask for approval); nothing was changed".into(), plan: None });
        return EXIT_NOT_ROOT;
    }
    let (code, outcome) = run(&Sys::real(), action, op.as_deref(), requester(), &SystemRunner);
    print(&outcome);
    code
}

/// Runs `action` for the account `owner` and returns its exit code and
/// outcome. With `op`, every outcome is noted (a refusal included), and
/// while the change runs the note says so. An id another operation
/// already noted itself under is refused and changes nothing, its note
/// included.
fn run(sys: &Sys, action: Action, op: Option<&str>, owner: u32, runner: &dyn Runner) -> (i32, Outcome) {
    let failed = |code: i32, message: String| (code, Outcome { ok: false, backup: None, message, plan: None });
    let result = (|| {
        // The request is read before the lock is taken: reading it can't
        // wait, and a request that is refused never holds up anyone else.
        let approved = match &action {
            Action::Apply(file) => Some(read_request(file, Some(owner)).map_err(|e| failed(EXIT_USAGE, format!("{}: {e}", file.display())))?),
            Action::Restore(_) => None,
        };
        let _changing = exclusive(sys).map_err(|message| failed(EXIT_FAILED, message))?;
        let mut own = false;
        if let Some(op) = op {
            match note(sys, op, &Note::Running { pid: std::process::id(), started: now(), boot: boot_id() }, false) {
                Noted::Taken => return Err(failed(EXIT_USAGE, format!("The change id {op} is already in use by another change, so nothing was changed."))),
                noted => own = noted == Noted::Written,
            }
        }
        let done = match (action, approved) {
            (Action::Apply(_), Some(a)) => apply(sys, &detect::detect(sys), &a, runner, Some(owner)),
            (Action::Restore(id), _) => restore(sys, &id, runner),
            (Action::Apply(_), None) => Err(failed(EXIT_USAGE, Action::USAGE.into())),
        };
        // Noted before the lock is released: a caller that sees the change
        // ended sees how.
        if let Some(op) = op {
            let outcome = match &done {
                Ok(o) | Err((_, o)) => o.clone(),
            };
            note(sys, op, &Note::Finished { outcome }, own);
        }
        done
    })();
    match result {
        Ok(o) => (EXIT_OK, o),
        Err((code, o)) => {
            // Refused before it began: noted too, so a caller never waits,
            // unless the id is noted already (this run's own outcome, or
            // another operation's note, which stays).
            if let Some(op) = op {
                note(sys, op, &Note::Finished { outcome: o.clone() }, false);
            }
            (code, o)
        }
    }
}

#[cfg(test)]
mod tests;
