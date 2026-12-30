//! Where the running binary came from, and replacing it safely.
//!
//! Mandara only replaces a binary it installed itself (`mandara install`'s
//! `~/.local/bin/mandara`, or any `--prefix` you can write to). Package
//! manager installs are reported and never touched; cargo build output is
//! refused unless forced.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};

/// Folders owned by the system or a package manager (`/usr/local` is the
/// admin's own and is judged by writability instead).
const SYSTEM_PREFIXES: &[&str] = &["/usr/", "/bin/", "/sbin/", "/lib/", "/lib64/", "/opt/", "/snap/", "/var/lib/flatpak/", "/gnu/store/"];
const LOCAL_PREFIX: &str = "/usr/local/";
/// Where Nix installs everything (Mandara's flake, NixOS, Home Manager,
/// `nix profile`); a profile's `bin/mandara` link resolves into it.
const NIX_STORE: &str = "/nix/store/";
/// The manager name of a Nix store install.
pub const NIX: &str = "nix";
/// Cargo profile folders (`target/<profile>/mandara`,
/// `target/<triple>/<profile>/mandara`).
const CARGO_PROFILES: &[&str] = &["debug", "release", "release-native", "profiling"];
/// Longest an ownership query (`pacman -Qo`, …) may take.
const OWNER_QUERY_TIMEOUT: Duration = Duration::from_secs(3);
const OWNER_QUERY_POLL: Duration = Duration::from_millis(20);
/// Suffix of the staged new binary next to the installed one.
const STAGED_SUFFIX: &str = ".new";
/// Suffix of the copy of the binary being replaced, until it becomes
/// `mandara.old` (`mandara.old.new`).
const BACKUP_STAGED_SUFFIX: &str = ".old.new";
/// Suffix of the earlier rollback copy, held until the switch so a failed
/// update can put it back (`mandara.old.prev`).
const BACKUP_HELD_SUFFIX: &str = ".old.prev";
/// Suffix of the empty mark an update leaves while it makes the first
/// rollback copy (there was no `mandara.old` before it): until its switch,
/// a `mandara.old` is then its own, never an earlier one
/// (`mandara.old.none`).
const BACKUP_NONE_SUFFIX: &str = ".old.none";
/// Mode of the installed binary.
const MODE_EXECUTABLE: u32 = 0o755;
/// First bytes of an ELF executable.
pub const ELF_MAGIC: &[u8] = b"\x7fELF";

/// How the running binary is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// Installed by Mandara (`mandara install` or a writable prefix): updatable.
    SelfManaged(PathBuf),
    /// Owned by a package manager (`pacman`, `apt`, `dnf`, …).
    Managed { path: PathBuf, manager: String },
    /// A cargo build (`target/release/mandara`).
    Dev(PathBuf),
    /// Neither managed nor writable by you.
    ReadOnly(PathBuf),
}

impl Install {
    pub fn path(&self) -> &Path {
        match self {
            Install::SelfManaged(p) | Install::Dev(p) | Install::ReadOnly(p) | Install::Managed { path: p, .. } => p,
        }
    }

    /// The binary to replace, or why it can't be (translated).
    pub fn updatable(&self, force_dev: bool) -> Result<&Path, String> {
        match self {
            Install::SelfManaged(p) => Ok(p),
            Install::Dev(p) if force_dev => Ok(p),
            Install::Dev(p) => Err(tf("{path} is a development build; rebuild it from source (or pass --force-dev)", &[("path", &p.display())])),
            Install::Managed { manager, .. } => Err(managed_note(manager)),
            Install::ReadOnly(p) => Err(read_only_note(p, "mandara install")),
        }
    }
}

/// Why the copy at `exe` can't update itself, and the way out
/// (translated): an installer run as you writes your own copy in
/// `~/.local/bin`, and the desktop goes on starting this one until its
/// path leads there. `install` is the command that installs what was asked
/// for.
pub fn read_only_note(exe: &Path, install: &str) -> String {
    // Its own place is unknown (its file is gone): there is no path to link.
    if !exe.is_absolute() {
        return tf("{path} isn't writable; re-run `mandara install` to update it", &[("path", &exe.display())]);
    }
    let command = format!("sudo ln -sf ~/.local/bin/mandara {}", mandara_config::compositor::shell_quote(&exe.to_string_lossy()));
    let steps = tf("{path} isn't writable, so Mandara can't update itself there. Run `{install}`, then `{command}`, and log in again.", &[("path", &exe.display()), ("install", &install), ("command", &command)]);
    format!("{steps} {}", t("Only on a computer nobody else uses: `sudo mandara` then runs the file in your home."))
}

/// "Installed with pacman — update through your package manager".
pub fn managed_note(manager: &str) -> String {
    match manager {
        "" => t("Installed by your system — update through your package manager").to_string(),
        NIX => t("Installed by Nix — update it with your flake (nixos-rebuild switch, home-manager switch or nix profile upgrade)").to_string(),
        _ => tf("Installed with {manager} — update through your package manager", &[("manager", &manager)]),
    }
}

/// The running binary's install.
pub fn detect() -> Install {
    classify(&mandara_config::paths::self_exe(), &system_owner)
}

/// Classifies `path`. `owner` names the package manager owning a file under
/// a system prefix (`None`: unknown).
pub fn classify(path: &Path, owner: &dyn Fn(&Path) -> Option<String>) -> Install {
    let path = path.to_path_buf();
    if is_cargo_output(&path) {
        return Install::Dev(path);
    }
    let text = path.to_string_lossy();
    // The Nix store is read-only and Nix's alone (a flake, NixOS, Home
    // Manager or `nix profile`); no other package manager is asked.
    if text.starts_with(NIX_STORE) {
        return Install::Managed { path, manager: NIX.into() };
    }
    if !text.starts_with(LOCAL_PREFIX) && SYSTEM_PREFIXES.iter().any(|p| text.starts_with(p)) {
        let manager = owner(&path).unwrap_or_default();
        return Install::Managed { path, manager };
    }
    if dir_writable(&path) { Install::SelfManaged(path) } else { Install::ReadOnly(path) }
}

/// `…/target/<profile>/mandara` or `…/target/<triple>/<profile>/mandara`.
pub fn is_cargo_output(path: &Path) -> bool {
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let n = parts.len();
    let profile_at = |i: usize| parts.get(i).is_some_and(|p| CARGO_PROFILES.contains(&p.as_str()));
    let target_at = |i: usize| parts.get(i).is_some_and(|p| p == "target");
    (n >= 3 && profile_at(n - 2) && target_at(n - 3)) || (n >= 4 && profile_at(n - 2) && target_at(n - 4))
}

fn dir_writable(path: &Path) -> bool {
    let dir = path.parent().unwrap_or(Path::new("/"));
    rustix::fs::access(dir, rustix::fs::Access::WRITE_OK).is_ok() && file_writable(path)
}

/// Whether you may write `path`. FreeBSD answers "text file busy" for a
/// program that is running (the shell's own binary, always), before it
/// looks at permissions; the update replaces the file by renaming a new
/// one over it, never by writing into it, so there the file's owner and
/// mode decide. Linux never refuses that way.
fn file_writable(path: &Path) -> bool {
    match rustix::fs::access(path, rustix::fs::Access::WRITE_OK) {
        Ok(()) => true,
        Err(rustix::io::Errno::TXTBSY) => owner_writable(path),
        Err(_) => false,
    }
}

/// `path` is yours and has its owner's write bit (or you are root).
fn owner_writable(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    const OWNER_WRITE: u32 = 0o200;
    let Ok(meta) = std::fs::metadata(path) else { return false };
    let me = rustix::process::geteuid();
    me.is_root() || (meta.uid() == me.as_raw() && meta.mode() & OWNER_WRITE != 0)
}

/// Runs a read-only ownership query; `true` when it exits 0 in time.
fn query(program: &str, args: &[&str], path: &Path) -> bool {
    let Ok(mut child) = Command::new(program).args(args).arg(path).env("LANG", "C").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < OWNER_QUERY_TIMEOUT => std::thread::sleep(OWNER_QUERY_POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// The package manager owning `path`: `pacman -Qo`, `dpkg -S`, `rpm -qf`
/// (whichever is installed; all read-only).
pub fn system_owner(path: &Path) -> Option<String> {
    if query("pacman", &["-Qo"], path) {
        return Some("pacman".into());
    }
    if query("dpkg", &["-S"], path) {
        return Some("apt".into());
    }
    if query("rpm", &["-qf"], path) {
        return Some(if Path::new("/usr/bin/zypper").exists() { "zypper" } else { "dnf" }.into());
    }
    None
}

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    exe.with_file_name(name)
}

/// The previous binary kept for rollback (`mandara.old`).
pub fn backup_path(exe: &Path) -> PathBuf {
    mandara_version::companions::backup_path(exe)
}

/// Syncs the folder `dir` (the names created, renamed or removed in it).
/// A filesystem that can't sync folders at all (`EINVAL`) has nothing
/// more to do.
pub(super) fn fsync_dir(dir: &Path) -> std::io::Result<()> {
    match std::fs::File::open(dir)?.sync_all() {
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        other => other,
    }
}

/// Atomically replaces `exe` with `new`: writes `mandara.new` in the same
/// folder and fsyncs it; moves the earlier `mandara.old` aside
/// (`mandara.old.prev`, the same file); makes the current binary `mandara.old` (a hard
/// link, so a running copy is untouched; a copy where links aren't
/// possible); and only then renames the new one into place. So whenever
/// the update stops after the switch, `mandara.old` already is the binary
/// it replaced, and a rollback restores exactly that. A failure before the
/// switch puts the earlier `mandara.old` back and leaves `exe` as it was; a
/// `mandara.old` that can't be written (a folder in its place) stops it
/// before anything changes. An update stopped halfway (killed, or the
/// machine went down) is settled by the next update or rollback
/// ([`recover`]). A running process keeps its old inode until it restarts.
/// Call with the shell locked.
pub fn replace(exe: &Path, new: &[u8]) -> std::io::Result<Replaced> {
    replace_with(exe, new, &|_| true, true)
}

/// How [`replace`] ended when it put the new binary in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replaced {
    /// In place, and on disk: the marks of the update are gone.
    Done,
    /// In place, but its folder couldn't be synced: every mark of the
    /// update stays, so the next update or rollback settles it however a
    /// power loss left it. What to tell the user (translated): the update
    /// isn't complete. The rest of the update (its companions) still runs.
    NotSynced(String),
}

/// Where [`replace`] stands, for tests that stop it there.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Point {
    /// `mandara.new` is written.
    Staged,
    /// The earlier `mandara.old` is held as `mandara.old.prev`.
    Held,
    /// The current binary is `mandara.old`; the switch is next.
    Kept,
    /// The new binary is in place.
    Switched,
}

/// [`replace`], asking `go_on` at each [`Point`] whether to carry on:
/// `false` stops it right there as a kill would (nothing more of it runs,
/// nothing is cleaned up), for tests. `hard_links: false` copies where a
/// hard link would be made, as on a filesystem without them (tests).
fn replace_with(exe: &Path, new: &[u8], go_on: &dyn Fn(Point) -> bool, hard_links: bool) -> std::io::Result<Replaced> {
    replace_synced(exe, new, go_on, hard_links, &fsync_dir)
}

/// [`replace_with`], syncing folders with `sync` ([`fsync_dir`]; tests make
/// it fail). A sync before the switch that fails stops the update as any
/// other failure there does. One after it leaves the new binary in place
/// and every mark of the update with it (so [`recover`] settles it either
/// way a power loss leaves it): [`Replaced::NotSynced`].
pub(super) fn replace_synced(exe: &Path, new: &[u8], go_on: &dyn Fn(Point) -> bool, hard_links: bool, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> std::io::Result<Replaced> {
    use std::os::unix::fs::PermissionsExt as _;
    if !new.starts_with(ELF_MAGIC) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not an executable"));
    }
    let dir = exe.parent().unwrap_or(Path::new("."));
    let backup = backup_path(exe);
    if backup.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, tf("{path} is a folder, so the version being replaced couldn't be kept for a rollback; nothing was changed", &[("path", &backup.display())])));
    }
    // One stopped halfway first, so what is held below is the right copy.
    recover(exe)?;
    let staged = sibling(exe, STAGED_SUFFIX);
    let killed = std::cell::Cell::new(false);
    let switched = std::cell::Cell::new(false);
    let at = |point| {
        let stop = !go_on(point);
        killed.set(stop);
        if stop { Err(std::io::Error::new(std::io::ErrorKind::Interrupted, format!("stopped at {point:?}"))) } else { Ok(()) }
    };
    let result = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&staged)?;
        mandara_install::files::write_program(&mut f, new)?;
        f.set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE))?;
        f.sync_all()?;
        drop(f);
        at(Point::Staged)?;
        if exe.exists() {
            // Moved, not copied: the very file (inode and times) a
            // companion's rollback copy is paired with goes back if the
            // update doesn't switch.
            if backup.is_file() {
                std::fs::rename(&backup, sibling(exe, BACKUP_HELD_SUFFIX))?;
            } else {
                std::fs::File::create(sibling(exe, BACKUP_NONE_SUFFIX))?;
            }
            sync(dir)?;
            at(Point::Held)?;
            let copy = sibling(exe, BACKUP_STAGED_SUFFIX);
            link_or_copy(exe, &copy, hard_links)?;
            std::fs::rename(&copy, &backup)?;
            sync(dir)?;
        }
        at(Point::Kept)?;
        std::fs::rename(&staged, exe)?;
        switched.set(true);
        sync(dir)?;
        at(Point::Switched)?;
        // Switched, and on disk: the earlier copy (or the mark that there
        // was none) isn't needed any more (a later update or rollback
        // removes it when this can't, or when a power loss brings it back).
        let _ = std::fs::remove_file(sibling(exe, BACKUP_HELD_SUFFIX));
        let _ = std::fs::remove_file(sibling(exe, BACKUP_NONE_SUFFIX));
        Ok(())
    })();
    match result {
        Ok(()) => Ok(Replaced::Done),
        // Switched but not surely on disk: everything stays for [`recover`].
        Err(e) if switched.get() && !killed.get() => Ok(Replaced::NotSynced(tf("the new version is in place, but the folder couldn't be saved to disk for certain ({error}), so the update isn't complete: if the machine goes down before it is, the previous version comes back", &[("error", &e)]))),
        Err(e) if !killed.get() => Err(match recover(exe) {
            Ok(()) => e,
            Err(undo) => std::io::Error::new(e.kind(), format!("{e}; {undo}")),
        }),
        Err(e) => Err(e),
    }
}

/// [`replace`] stopped (as a kill would) right before its switch:
/// `mandara.old` then is the installed binary, the earlier copy is moved
/// aside, and `mandara.new` waits (tests elsewhere).
#[cfg(test)]
pub(super) fn replace_stopped_before_the_switch(exe: &Path, new: &[u8]) {
    let stopped = replace_with(exe, new, &|p| p != Point::Kept, true).unwrap_err();
    assert_eq!(stopped.kind(), std::io::ErrorKind::Interrupted);
}

/// `file` at `path` too, in place of anything there: a hard link (when
/// `hard_link`), or a copy where links aren't possible. The copy is
/// written under a name of its own ([`PART_PREFIX`]…[`PART_SUFFIX`]) and
/// renamed to `path` once complete, so `path` is never a part of `file`
/// ([`recover`] may put it back as the rollback copy, and sweeps a part a
/// kill left behind).
fn link_or_copy(file: &Path, path: &Path, hard_link: bool) -> std::io::Result<()> {
    gone(path)?;
    if !hard_link || std::fs::hard_link(file, path).is_err() {
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut part = tempfile::Builder::new().prefix(PART_PREFIX).suffix(PART_SUFFIX).rand_bytes(PART_RAND).tempfile_in(dir)?;
        std::io::copy(&mut std::fs::File::open(file)?, part.as_file_mut())?;
        part.as_file().set_permissions(std::fs::metadata(file)?.permissions())?;
        part.as_file().sync_all()?;
        part.persist(path).map_err(|e| e.error)?;
    }
    Ok(())
}

/// Start of a copy's name while [`link_or_copy`] writes it.
const PART_PREFIX: &str = ".mandara.";
/// End of that name.
const PART_SUFFIX: &str = ".part";
/// Random characters between the two.
const PART_RAND: usize = 6;

/// Whether `name` is one of [`link_or_copy`]'s copies being written:
/// exactly its pattern, nothing else that merely looks alike.
fn is_part(name: &str) -> bool {
    name.strip_prefix(PART_PREFIX).and_then(|n| n.strip_suffix(PART_SUFFIX)).is_some_and(|r| r.len() == PART_RAND && r.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Removes `path`; one already gone counts as removed.
fn gone(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(std::io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        _ => Ok(()),
    }
}

/// Whether two paths are the same file.
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Whether an update of `exe` left anything of its own behind
/// ([`recover`] settles it).
fn stopped_halfway(exe: &Path) -> bool {
    [STAGED_SUFFIX, BACKUP_STAGED_SUFFIX, BACKUP_HELD_SUFFIX, BACKUP_NONE_SUFFIX].iter().any(|suffix| sibling(exe, suffix).symlink_metadata().is_ok())
}

/// Settles an update of `exe` that stopped halfway ([`replace`]), so
/// `mandara.old` is the binary the last update that switched replaced:
///
/// - stopped before its switch (`mandara.new` is still there): it didn't
///   happen, so the earlier rollback copy it held (`mandara.old.prev`) is
///   put back, the very file (its identity, and the companions' pairing
///   with it, unchanged), in place of any copy that update made; when it
///   marked that there was none (`mandara.old.none`), a `mandara.old` is
///   its own and goes; otherwise it stopped before touching `mandara.old`,
///   which stays. Which file is whose is told by these names alone, never
///   by what a file holds;
/// - stopped after its switch: `mandara.old` already is the binary it
///   replaced, and the held copy goes.
///
/// Leftover staging files go either way, and so do copies a kill left half
/// written ([`is_part`]); with nothing left over, nothing changes. Call
/// with the shell locked.
pub(super) fn recover(exe: &Path) -> std::io::Result<()> {
    if !stopped_halfway(exe) {
        return Ok(());
    }
    let (staged, copy, held, none, backup) = (sibling(exe, STAGED_SUFFIX), sibling(exe, BACKUP_STAGED_SUFFIX), sibling(exe, BACKUP_HELD_SUFFIX), sibling(exe, BACKUP_NONE_SUFFIX), backup_path(exe));
    let there = |p: &Path| p.symlink_metadata().is_ok();
    if there(&staged) {
        if there(&held) {
            // Renamed back, unless `mandara.old` already is that very file
            // (a link to it, which a rename would leave as two names).
            if same_inode(&held, &backup) {
                gone(&held)?;
            } else {
                std::fs::rename(&held, &backup).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", backup.display())))?;
            }
        } else if there(&none) {
            gone(&backup)?;
        }
        gone(&staged)?;
    } else {
        gone(&held)?;
    }
    // The mark goes once what it decides is done, and on disk: one stopped
    // (or a sync that failed) before that decides again.
    let dir = exe.parent().unwrap_or(Path::new("."));
    fsync_dir(dir)?;
    gone(&none)?;
    gone(&copy)?;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_name().to_str().is_some_and(is_part) && entry.file_type().is_ok_and(|t| t.is_file()) {
                gone(&entry.path())?;
            }
        }
    }
    fsync_dir(dir)
}

/// Puts `mandara.old` back in place of `exe`, and each companion beside it
/// back to the previous copy kept with that shell copy (see
/// [`super::companions`]), with the shell locked. Companions
/// go first: if one can't be restored, the shell's copy is still there and
/// running the rollback again completes it. A companion whose previous copy
/// doesn't go with this shell copy is left as it is; what to do about it is
/// returned (translated). Everything is decided with the shell locked (the
/// rules in [`mandara_version::companions`]), and a shell that can't be put
/// back after its companions were keeps its previous copy and says where.
pub fn rollback(exe: &Path) -> Result<Vec<String>, String> {
    let backup = backup_path(exe);
    let missing = || tf("No previous version to roll back to ({path} is missing)", &[("path", &backup.display())]);
    if !backup.is_file() && !stopped_halfway(exe) {
        return Err(missing());
    }
    let lock = super::companions::lock_for(exe)?;
    // An update stopped halfway is settled first, so `mandara.old` is the
    // binary the last update replaced.
    recover(exe).map_err(|e| tf("An update that was stopped halfway couldn't be settled ({error}), so nothing was rolled back", &[("error", &e)]))?;
    // Another rollback may have finished while this one waited.
    if !backup.is_file() {
        return Err(missing());
    }
    let notes = super::companions::rollback(exe, &lock)?;
    restore(exe).map_err(|error| tf("Mandara couldn't be rolled back ({error}); its previous version is still at {path}, so run the rollback again", &[("error", &error), ("path", &backup.display())]))?;
    Ok(notes)
}

/// Puts `<file>.old` back in place of `file`.
pub fn restore(file: &Path) -> Result<(), String> {
    let backup = backup_path(file);
    if !backup.is_file() {
        return Err(tf("No previous version to roll back to ({path} is missing)", &[("path", &backup.display())]));
    }
    std::fs::rename(&backup, file).map_err(|e| e.to_string())?;
    // Synced where it can be, but not a failure when it can't: the rollback
    // is in place, and one a power loss takes back leaves `<file>.old`
    // where it was, so the rollback can simply be run again.
    let _ = fsync_dir(file.parent().unwrap_or(Path::new(".")));
    Ok(())
}

/// Whether another process (the shell or its supervisor) runs `exe`.
pub fn running_from(exe: &Path) -> bool {
    super::processes::other_runs(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_managed_paths_are_never_self_updated() {
        let pacman = |_: &Path| Some("pacman".to_string());
        let nobody = |_: &Path| None;
        assert_eq!(classify(Path::new("/usr/bin/mandara"), &pacman), Install::Managed { path: "/usr/bin/mandara".into(), manager: "pacman".into() });
        assert_eq!(classify(Path::new("/usr/bin/mandara"), &nobody), Install::Managed { path: "/usr/bin/mandara".into(), manager: String::new() });
        assert!(matches!(classify(Path::new("/opt/mandara/bin/mandara"), &nobody), Install::Managed { .. }));
        // Managed installs explain themselves and refuse.
        let err = classify(Path::new("/usr/bin/mandara"), &pacman).updatable(true).unwrap_err();
        assert!(err.contains("pacman"), "{err}");
    }

    /// Issue #39: a Nix build (flake, NixOS module, Home Manager, `nix
    /// profile`) is never replaced in place, whatever else claims it, and
    /// says how Nix updates it.
    #[test]
    fn nix_store_installs_update_through_nix() {
        let pacman = |_: &Path| Some("pacman".to_string());
        for p in ["/nix/store/0c5mr2ljm3b4kx4ij2yr6dqyqv5p6fla-mandara-0.10.1/bin/mandara", "/nix/store/abc-mandara/bin/.mandara-wrapped"] {
            let install = classify(Path::new(p), &pacman);
            assert_eq!(install, Install::Managed { path: p.into(), manager: NIX.into() }, "{p}");
            for force_dev in [false, true] {
                let err = install.updatable(force_dev).unwrap_err();
                assert!(err.contains("Nix") && err.contains("nixos-rebuild"), "{err}");
            }
        }
        // Only the store itself: a home folder named nix stays yours.
        assert!(!matches!(classify(Path::new("/home/u/nix/store/bin/mandara"), &pacman), Install::Managed { .. }));
    }

    #[test]
    fn cargo_builds_are_dev_installs() {
        let nobody = |_: &Path| None;
        for p in ["/home/u/src/mandara/target/release/mandara", "/home/u/src/mandara/target/x86_64-unknown-linux-gnu/release/mandara", "/srv/m/target/debug/mandara"] {
            let install = classify(Path::new(p), &nobody);
            assert_eq!(install, Install::Dev(p.into()), "{p}");
            assert!(install.updatable(false).is_err());
            assert!(install.updatable(true).is_ok());
        }
        assert!(!is_cargo_output(Path::new("/home/u/.local/bin/mandara")));
        assert!(!is_cargo_output(Path::new("/home/u/target/bin/mandara")));
    }

    #[test]
    fn writable_prefixes_are_self_managed() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bin/mandara");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"\x7fELF old").unwrap();
        assert_eq!(classify(&exe, &|_| None), Install::SelfManaged(exe.clone()));
        let note = Install::ReadOnly("/usr/local/bin/mandara".into()).updatable(false).unwrap_err();
        assert!(note.contains("sudo ln -sf ~/.local/bin/mandara /usr/local/bin/mandara"), "installing again alone leaves this copy running: {note}");
        assert!(note.contains("a computer nobody else uses"), "root would run a file from a home folder: {note}");
        assert!(matches!(classify(Path::new("/usr/local/bin/definitely-not-here"), &|_| None), Install::ReadOnly(_) | Install::SelfManaged(_)));
    }

    /// The running binary stays updatable: FreeBSD refuses `access(W_OK)`
    /// on a program while it runs (ETXTBSY), which made Studio call every
    /// FreeBSD install read-only.
    #[test]
    fn a_running_binary_is_still_self_managed() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bin/mandara");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        // `sleep` from PATH: NixOS and its build sandbox have no /bin/sleep.
        let sleep = crate::updates::find_program("sleep").expect("sleep on PATH");
        std::fs::copy(sleep, &exe).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(MODE_EXECUTABLE)).unwrap();
        // A fork on another test thread may still hold the fresh copy open for
        // writing for a moment, and the kernel refuses to run it ("Text file busy").
        let mut tries = 0;
        let mut running = loop {
            match Command::new(&exe).arg("30").spawn() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 100 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
                other => break other.unwrap(),
            }
        };
        let install = classify(&exe, &|_| None);
        let _ = running.kill();
        let _ = running.wait();
        assert_eq!(install, Install::SelfManaged(exe.clone()));
        assert!(owner_writable(&exe));
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(!owner_writable(&exe) || rustix::process::geteuid().is_root(), "no write bit, not root");
    }

    #[test]
    fn replace_keeps_a_rollback_copy() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("mandara");
        std::fs::write(&exe, b"\x7fELF version one").unwrap();
        assert!(replace(&exe, b"not an elf").is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF version one");
        replace(&exe, b"\x7fELF version two").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF version two");
        assert_eq!(std::fs::read(backup_path(&exe)).unwrap(), b"\x7fELF version one");
        assert!(!sibling(&exe, STAGED_SUFFIX).exists());
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, MODE_EXECUTABLE);
        rollback(&exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF version one");
        assert!(rollback(&exe).is_err(), "only one rollback step is kept");
        // A switch that fails keeps the earlier rollback copy, and leaves
        // nothing of its own behind (the binary's place is taken by a folder).
        let other = tempfile::tempdir().unwrap();
        let blocked = other.path().join("mandara");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("x"), b"").unwrap();
        std::fs::write(backup_path(&blocked), b"\x7fELF previous").unwrap();
        assert!(replace(&blocked, b"\x7fELF version three").is_err());
        assert_eq!(std::fs::read(backup_path(&blocked)).unwrap(), b"\x7fELF previous");
        let mut names: Vec<_> = std::fs::read_dir(other.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["mandara", "mandara.old"]);
    }

    /// A rollback copy that can't be kept never leaves the update in place
    /// without it: a folder where `mandara.old` goes stops it before the
    /// switch, and a failure after the switch undoes it. Either way the
    /// installed binary is the one it was, and nothing is left behind.
    #[test]
    fn an_update_never_stands_without_its_rollback_copy() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("mandara");
        std::fs::write(&exe, b"\x7fELF version one").unwrap();
        let blocked = || {
            std::fs::create_dir(backup_path(&exe)).unwrap();
            std::fs::write(backup_path(&exe).join("x"), b"").unwrap();
        };
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        blocked();
        let error = replace(&exe, b"\x7fELF version two").unwrap_err();
        assert!(error.to_string().contains("is a folder"), "{error}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF version one");
        assert_eq!(names(), ["mandara", "mandara.old"]);
        std::fs::remove_dir_all(backup_path(&exe)).unwrap();
        // Taken right before the copy becomes `mandara.old`: the switch
        // never happens, and the earlier copy is put back.
        std::fs::write(backup_path(&exe), b"\x7fELF version zero").unwrap();
        let taken = |point| {
            if point == Point::Held {
                // The earlier copy was moved aside; the slot is taken.
                assert!(!backup_path(&exe).exists());
                blocked();
            }
            true
        };
        let error = replace_with(&exe, b"\x7fELF version two", &taken, true).unwrap_err();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF version one", "{error}");
        // The folder is still in the way of putting the earlier copy back;
        // once it is gone, that copy is `mandara.old` again.
        std::fs::remove_dir_all(backup_path(&exe)).unwrap();
        recover(&exe).unwrap();
        assert_eq!(std::fs::read(backup_path(&exe)).unwrap(), b"\x7fELF version zero");
        assert_eq!(names(), ["mandara", "mandara.old"], "nothing of the update is left");
    }

    /// An update stopped at any point (killed: nothing more of it runs)
    /// leaves a rollback to exactly the release it replaced once it
    /// switched, and to the earlier copy when it didn't; never an older
    /// one, and nothing is left behind once the next rollback or update
    /// settles it. The same holds where hard links fall back to copies: a
    /// copy of the installed binary made before a switch that never
    /// happened is no rollback copy, and an earlier copy is left as it was
    /// (the very file), even one holding the same bytes as the installed
    /// binary (a reinstall of that release).
    #[test]
    fn an_update_stopped_anywhere_rolls_back_to_the_release_it_replaced() {
        for hard_links in [true, false] {
            stopped_anywhere(hard_links);
        }
    }

    /// A folder that can't be synced before the switch stops the update
    /// as any failure there does: nothing changed, the earlier copy is
    /// back. After the switch, the new binary stays, and so does every mark
    /// of the update, so the next update or rollback settles it however a
    /// power loss left it; the update says it isn't complete.
    #[test]
    fn a_folder_that_cant_be_synced_never_retires_the_update_early() {
        let names = |dir: &Path| {
            let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        for earlier in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("mandara");
            std::fs::write(&exe, b"\x7fELF one").unwrap();
            if earlier {
                std::fs::write(backup_path(&exe), b"\x7fELF zero").unwrap();
            }
            let before = names(dir.path());
            let fails = |_: &Path| Err(std::io::Error::other("sync failed"));
            let error = replace_synced(&exe, b"\x7fELF two", &|_| true, true, &fails).unwrap_err();
            assert!(!error.to_string().contains("isn't complete"), "{error}");
            assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF one");
            assert_eq!(names(dir.path()), before, "earlier: {earlier}");
            // Only the first sync (the earlier copy moved aside) fails.
            let calls = std::cell::Cell::new(0);
            let first_fails = |_: &Path| {
                calls.set(calls.get() + 1);
                if calls.get() == 1 { Err(std::io::Error::other("sync failed")) } else { Ok(()) }
            };
            assert!(replace_synced(&exe, b"\x7fELF two", &|_| true, true, &first_fails).is_err());
            assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF one");
            assert_eq!(names(dir.path()), before, "earlier: {earlier}");
            // Only the sync after the switch fails.
            let after_switch = |_: &Path| if std::fs::read(&exe).unwrap() == b"\x7fELF two" { Err(std::io::Error::other("sync failed")) } else { Ok(()) };
            let replaced = replace_synced(&exe, b"\x7fELF two", &|_| true, true, &after_switch).unwrap();
            assert!(matches!(&replaced, Replaced::NotSynced(m) if m.contains("isn't complete")), "{replaced:?}");
            assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF two");
            let mark = if earlier { "mandara.old.prev" } else { "mandara.old.none" };
            assert!(names(dir.path()).iter().any(|n| n == mark), "earlier: {earlier}: {:?}", names(dir.path()));
            // Settled as switched: a rollback goes to the release it replaced.
            rollback(&exe).unwrap();
            assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF one");
            assert_eq!(names(dir.path()), ["mandara"]);
        }
    }

    /// A copy a kill left half written (only where hard links fall back to
    /// copies) goes with the rest of the update it belonged to; files that
    /// merely look alike stay.
    #[test]
    fn half_written_copies_are_swept_but_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("mandara");
        std::fs::write(&exe, b"\x7fELF one").unwrap();
        std::fs::write(sibling(&exe, STAGED_SUFFIX), b"\x7fELF two").unwrap();
        let own = ".mandara.a1B2c3.part";
        let alike = [".mandara-agent.a1B2c3.part", ".mandara.a1B2c3.part.keep", ".mandara.notes.txt.part", "mandara.a1B2c3.part"];
        for name in std::iter::once(&own).chain(&alike) {
            std::fs::write(dir.path().join(name), b"half").unwrap();
        }
        recover(&exe).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        let mut kept: Vec<String> = alike.iter().map(|n| n.to_string()).chain(["mandara".to_string()]).collect();
        kept.sort();
        assert_eq!(names, kept);
        assert!(is_part(own) && alike.iter().all(|n| !is_part(n)));
    }

    fn stopped_anywhere(hard_links: bool) {
        use std::os::unix::fs::MetadataExt as _;
        let stop_at = |earlier: Option<&[u8]>, point: Point| {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("mandara");
            std::fs::write(&exe, b"\x7fELF one").unwrap();
            // The earlier copy's identity: what a companion's rollback copy
            // is paired with.
            let identity = earlier.map(|bytes| {
                std::fs::write(backup_path(&exe), bytes).unwrap();
                let m = std::fs::metadata(backup_path(&exe)).unwrap();
                (m.ino(), m.mtime(), m.mtime_nsec())
            });
            let error = replace_with(&exe, b"\x7fELF two", &|p| p != point, hard_links).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
            (dir, exe, identity)
        };
        let names = |dir: &Path| {
            let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        // No earlier copy, an older release's, or one of the very release
        // installed (a reinstall made it): told apart by name, never by
        // what it holds.
        for earlier in [None, Some(b"\x7fELF zero".as_slice()), Some(b"\x7fELF one")] {
            for point in [Point::Staged, Point::Held, Point::Kept, Point::Switched] {
                let case = format!("hard links: {hard_links}, earlier: {:?}, stopped at {point:?}", earlier.map(String::from_utf8_lossy));
                let (dir, exe, identity) = stop_at(earlier, point);
                // An update that didn't switch puts back the very earlier
                // copy (inode and times), so what is paired with it still is.
                if let Some(identity) = identity.filter(|_| point != Point::Switched) {
                    recover(&exe).unwrap();
                    let m = std::fs::metadata(backup_path(&exe)).unwrap();
                    assert_eq!((m.ino(), m.mtime(), m.mtime_nsec()), identity, "{case}");
                }
                let switched = point == Point::Switched;
                assert_eq!(std::fs::read(&exe).unwrap(), if switched { b"\x7fELF two".as_slice() } else { b"\x7fELF one" }, "{case}");
                match rollback(&exe) {
                    Ok(_) if switched => assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF one", "{case}: the release it replaced"),
                    Ok(_) => {
                        assert_eq!(Some(std::fs::read(&exe).unwrap().as_slice()), earlier, "{case}: the update didn't happen, so the earlier copy");
                    }
                    Err(e) => {
                        assert!(earlier.is_none() && !switched && e.contains("No previous version"), "{case}: {e}");
                        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF one", "{case}");
                    }
                }
                assert_eq!(names(dir.path()), ["mandara"], "{case}");
                // The next update settles it just the same.
                let (dir, exe, _) = stop_at(earlier, point);
                replace(&exe, b"\x7fELF three").unwrap();
                assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF three", "{case}");
                let replaced: &[u8] = if switched { b"\x7fELF two" } else { b"\x7fELF one" };
                assert_eq!(std::fs::read(backup_path(&exe)).unwrap(), replaced, "{case}");
                assert_eq!(names(dir.path()), ["mandara", "mandara.old"], "{case}");
            }
        }
    }
}
