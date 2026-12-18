//! The binary Mandara runs as root for administrator actions (the login
//! screen, keyring unlock at login): never your own copy in
//! `~/.local/bin`, which your user account can change, so malware there
//! would get root the next time an administrator approves a prompt. Only a
//! copy that root owns and nobody else can change runs as root: a package's
//! `mandara`, the admin helper (`mandara install` puts it in place, or
//! Studio once, with your approval: root then copies the very process you
//! are running, by its `/proc` handle, not a path), or the login screen's
//! own copy.
//!
//! The Boot look companion (`mandara-boot-look`) runs its root side the
//! same way, from its own root-owned copy ([`BOOT_LOOK_EXE`]): the running
//! companion when a package put it in a root-owned folder, else that copy
//! when it is byte-for-byte the companion you are running, else one
//! approval installs the running companion's inode there and runs it
//! ([`RootCopy`], [`current_copy_exe`], [`setup_and_run_as`]).

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// The admin helper: a root-owned copy of Mandara.
pub const ADMIN_EXE: &str = "/usr/local/lib/mandara/mandara-admin";
/// The login screen's root-owned copy (`mandara greeter use mandara`).
pub const GREETER_EXE: &str = "/usr/local/lib/mandara/mandara-greeter";
/// Boot look's root side: a root-owned copy of the `mandara-boot-look`
/// companion.
pub const BOOT_LOOK_EXE: &str = "/usr/local/lib/mandara/mandara-boot-look";

/// A program Mandara runs as root, by the fixed place its root-owned copy
/// lives. The destination is never chosen by a caller: only these.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RootCopy {
    /// Mandara itself ([`ADMIN_EXE`]).
    Shell,
    /// The Boot look companion ([`BOOT_LOOK_EXE`]).
    BootLook,
}

impl RootCopy {
    /// Where the root-owned copy lives.
    pub fn path(self) -> &'static Path {
        Path::new(match self {
            RootCopy::Shell => ADMIN_EXE,
            RootCopy::BootLook => BOOT_LOOK_EXE,
        })
    }
}
/// Group / other write bits.
const SHARED_WRITE: u32 = 0o022;
/// The sticky bit: in such a folder only an entry's owner (or root) can
/// rename or delete it.
const STICKY: u32 = 0o1000;
/// Read size when comparing two copies of Mandara.
const COMPARE_CHUNK: usize = 64 * 1024;

/// Whether `path` and every folder above it are owned by root and writable
/// by root alone, so no other account can replace what runs as root. A
/// root-owned sticky folder that others may add to also counts (the Nix
/// store, `drwxrwxr-t root nixbld`): nobody else can replace the
/// root-owned entries in it.
pub fn trusted_root_file(path: &Path) -> bool {
    trusted_with(path, |p| std::fs::metadata(p).ok().map(|m| (m.uid(), m.mode())))
}

fn trusted_with(path: &Path, meta: impl Fn(&Path) -> Option<(u32, u32)>) -> bool {
    if !path.is_absolute() {
        return false;
    }
    path.ancestors().enumerate().all(|(depth, p)| meta(p).is_some_and(|(uid, mode)| uid == 0 && (mode & SHARED_WRITE == 0 || (depth > 0 && mode & STICKY != 0))))
}

/// The binary to run as root: the running one when it's already root-owned
/// (a package install), else the admin helper, else the login screen's
/// copy. `None` until one exists ([`setup_and_run`] installs the helper).
pub fn admin_exe() -> Option<PathBuf> {
    let running = std::env::current_exe().ok();
    pick(running.as_deref(), trusted_root_file)
}

fn pick(running: Option<&Path>, trusted: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    running.map(Path::to_path_buf).into_iter().chain([PathBuf::from(ADMIN_EXE), PathBuf::from(GREETER_EXE)]).find(|p| trusted(p))
}

/// [`admin_exe`] only when it is this very build. An older copy (the
/// helper from an earlier version, or the login screen's copy) may not
/// read what this one writes, such as a login screen config with a newer
/// element, so it gives `None` and [`setup_and_run`] replaces the helper.
/// Reads both binaries: call off the UI thread.
pub fn current_admin_exe() -> Option<PathBuf> {
    let running = std::env::current_exe().ok()?;
    admin_exe().filter(|exe| *exe == running || same_contents(exe, &running))
}

/// The root-owned copy of the running program to run as root for `copy`:
/// the running binary when root already owns it (a package, the Nix
/// store), else `copy`'s place when root owns it there and it is this very
/// build. `None`: [`setup_and_run_as`] installs or refreshes it in the same
/// approval. Reads both binaries: call off the UI thread.
pub fn current_copy_exe(copy: RootCopy) -> Option<PathBuf> {
    let running = std::env::current_exe().ok()?;
    pick_copy(&running, copy.path(), trusted_root_file, same_contents)
}

fn pick_copy(running: &Path, place: &Path, trusted: impl Fn(&Path) -> bool, same: impl Fn(&Path, &Path) -> bool) -> Option<PathBuf> {
    if trusted(running) {
        return Some(running.to_path_buf());
    }
    (trusted(place) && same(place, running)).then(|| place.to_path_buf())
}

/// Byte-for-byte equal files (false when either can't be read).
pub fn same_contents(a: &Path, b: &Path) -> bool {
    use std::io::Read as _;
    let (Ok(fa), Ok(fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    if fa.metadata().map(|m| m.len()).ok() != fb.metadata().map(|m| m.len()).ok() {
        return false;
    }
    let (mut ra, mut rb) = (std::io::BufReader::new(fa), std::io::BufReader::new(fb));
    let (mut ba, mut bb) = ([0u8; COMPARE_CHUNK], [0u8; COMPARE_CHUNK]);
    loop {
        let (Ok(na), Ok(nb)) = (ra.read(&mut ba), rb.read(&mut bb)) else { return false };
        if na != nb || ba[..na] != bb[..nb] {
            return false;
        }
        if na == 0 {
            return true;
        }
    }
}

/// Copies `$1` (the running binary) into `$0` ([`ADMIN_EXE`]), root-owned.
#[cfg(not(target_os = "freebsd"))]
macro_rules! install_script {
    () => {
        "install -D -o root -g root -m 0755 \"$1\" \"$0\""
    };
}
/// FreeBSD's `install` can't create the folder on the way (no GNU `-D`)
/// and root's group is `wheel`.
#[cfg(target_os = "freebsd")]
macro_rules! install_script {
    () => {
        "install -d -o root -g wheel -m 0755 \"${0%/*}\" && install -o root -g wheel -m 0755 \"$1\" \"$0\""
    };
}

/// The script behind [`setup_and_run`]: a constant, with every path and
/// argument passed as `$0`, `$1`, `$@` (never pasted into it). It installs
/// the helper, then becomes it.
const SETUP_AND_RUN_SCRIPT: &str = concat!(install_script!(), " && shift && exec \"$0\" \"$@\"");

/// How root names the binary that is running: its own inode, through
/// `/proc`. A path such as `~/.local/bin/mandara` can be replaced between
/// the moment you approve and the moment root copies it, but a running
/// executable's inode cannot be written to or swapped, so root installs
/// exactly the code you were running when you clicked.
#[cfg(target_os = "linux")]
fn running_binary() -> std::io::Result<PathBuf> {
    Ok(PathBuf::from(format!("/proc/{}/exe", std::process::id())))
}

/// Other systems have no stable handle (FreeBSD's procfs is optional): the
/// path of the running binary.
#[cfg(not(target_os = "linux"))]
fn running_binary() -> std::io::Result<PathBuf> {
    std::env::current_exe()
}

/// One approval that puts the running binary in place as the admin helper
/// and runs `args` with it: `pkexec /bin/sh -c <script> ADMIN_EXE <binary>
/// <args…>`. Used when no helper exists yet or the one there is an older
/// version, so refreshing it never costs a second password prompt. Root
/// copies the running process's own inode (`running_binary`), never a path
/// that could be swapped after the prompt.
pub fn setup_and_run(args: impl IntoIterator<Item = OsString>) -> std::io::Result<(OsString, Vec<OsString>)> {
    setup_and_run_as(RootCopy::Shell, args)
}

/// [`setup_and_run`] for `copy`: the running program (Mandara, or the Boot
/// look companion) is installed at `copy`'s fixed place and run there with
/// `args`, in one approval.
pub fn setup_and_run_as(copy: RootCopy, args: impl IntoIterator<Item = OsString>) -> std::io::Result<(OsString, Vec<OsString>)> {
    Ok(setup_and_run_from(copy, &running_binary()?, args))
}

fn setup_and_run_from(copy: RootCopy, from: &Path, args: impl IntoIterator<Item = OsString>) -> (OsString, Vec<OsString>) {
    let argv = ["/bin/sh", "-c", SETUP_AND_RUN_SCRIPT].into_iter().map(OsString::from).chain([copy.path().as_os_str().to_owned(), from.as_os_str().to_owned()]).chain(args).collect();
    ("pkexec".into(), argv)
}

/// argv running `args` with the admin binary through pkexec.
pub fn pkexec(admin: &Path, args: impl IntoIterator<Item = OsString>) -> (OsString, Vec<OsString>) {
    ("pkexec".into(), std::iter::once(admin.as_os_str().to_owned()).chain(args).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// An older copy of Mandara is told apart from this build.
    #[test]
    fn same_contents_compares_every_byte() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, body: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            p
        };
        let long = vec![7u8; COMPARE_CHUNK * 2 + 3];
        let mut late = long.clone();
        if let Some(b) = late.last_mut() {
            *b = 8;
        }
        let (a, b, c, d) = (file("a", &long), file("b", &long), file("c", &late), file("d", b"short"));
        assert!(same_contents(&a, &b));
        assert!(!same_contents(&a, &c), "a difference past the first chunk counts");
        assert!(!same_contents(&a, &d), "another size");
        assert!(!same_contents(&a, &dir.path().join("missing")));
    }

    /// Issue #10: only a root-owned binary, in root-owned folders, runs as
    /// root.
    #[test]
    fn only_root_owned_binaries_in_root_owned_folders_are_trusted() {
        let fs: HashMap<&str, (u32, u32)> = HashMap::from([
            ("/", (0, 0o755)),
            ("/usr", (0, 0o755)),
            ("/usr/local", (0, 0o755)),
            ("/usr/local/lib", (0, 0o755)),
            ("/usr/local/lib/mandara", (0, 0o755)),
            ("/usr/local/lib/mandara/mandara-admin", (0, 0o755)),
            ("/home", (0, 0o755)),
            ("/home/u", (1000, 0o700)),
            ("/home/u/.local/bin/mandara", (1000, 0o755)),
            ("/opt/shared", (0, 0o777)),
            ("/opt", (0, 0o755)),
            ("/opt/shared/mandara", (0, 0o755)),
            ("/usr/local/lib/mandara/group-writable", (0, 0o775)),
        ]);
        let meta = |p: &Path| fs.get(p.to_str().unwrap()).copied();
        assert!(trusted_with(Path::new("/usr/local/lib/mandara/mandara-admin"), meta));
        assert!(!trusted_with(Path::new("/home/u/.local/bin/mandara"), meta), "your own copy");
        assert!(!trusted_with(Path::new("/opt/shared/mandara"), meta), "a root file in a folder anyone can write");
        assert!(!trusted_with(Path::new("/usr/local/lib/mandara/group-writable"), meta), "group-writable");
        assert!(!trusted_with(Path::new("/usr/local/lib/mandara/missing"), meta));
        assert!(!trusted_with(Path::new("relative/mandara"), meta));
    }

    /// Issue #39: NixOS's `mandara` lives in the Nix store, a root-owned
    /// sticky folder the build users may add to; a single-user Nix store
    /// (owned by you) is not trusted.
    #[test]
    fn the_nix_store_is_trusted_when_root_owns_it() {
        let store = "/nix/store/0c5mr2ljm3b4kx4ij2yr6dqyqv5p6fla-mandara-0.10.1";
        let exe = format!("{store}/bin/mandara");
        let bin = format!("{store}/bin");
        let mut fs: HashMap<&str, (u32, u32)> = HashMap::from([("/", (0, 0o755)), ("/nix", (0, 0o755)), ("/nix/store", (0, 0o1775)), (store, (0, 0o555)), (bin.as_str(), (0, 0o555)), (exe.as_str(), (0, 0o555))]);
        assert!(trusted_with(Path::new(&exe), |p: &Path| fs.get(p.to_str().unwrap()).copied()));
        fs.insert("/nix/store", (0, 0o775));
        assert!(!trusted_with(Path::new(&exe), |p: &Path| fs.get(p.to_str().unwrap()).copied()), "group-writable without the sticky bit");
        fs.insert("/nix/store", (1000, 0o1775));
        assert!(!trusted_with(Path::new(&exe), |p: &Path| fs.get(p.to_str().unwrap()).copied()), "a store you own");
        fs.insert("/nix/store", (0, 0o1775));
        fs.insert(exe.as_str(), (0, 0o1777));
        assert!(!trusted_with(Path::new(&exe), |p: &Path| fs.get(p.to_str().unwrap()).copied()), "the sticky bit never excuses the file itself");
    }

    /// On the real filesystem: a system folder is trusted, and the test
    /// binary itself (built by your user) isn't.
    #[test]
    fn real_files() {
        assert!(trusted_root_file(Path::new("/usr")));
        let me = std::env::current_exe().unwrap();
        if process_uid() != 0 {
            assert!(!trusted_root_file(&me), "{} is yours, not root's", me.display());
        }
    }

    /// The test process's user id (from /proc, no extra crate).
    fn process_uid() -> u32 {
        std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0)
    }

    /// One approval installs the helper and runs the command with it, with
    /// every path and argument passed to a constant script.
    #[test]
    fn setup_and_run_is_one_fixed_script() {
        let from = Path::new("/home/u/my $(evil)/mandara");
        let (prog, args) = setup_and_run_from(RootCopy::Shell, from, ["greeter".into(), "apply-config".into(), "--from".into(), "/home/u/a b.toml".into()]);
        assert_eq!(prog, "pkexec");
        assert_eq!(args[..3], ["/bin/sh", "-c", SETUP_AND_RUN_SCRIPT].map(OsString::from));
        assert_eq!(args[3], ADMIN_EXE, "$0: where the helper goes");
        assert_eq!(args[4], from.as_os_str(), "$1: the binary, passed as is");
        assert_eq!(args[5..], ["greeter", "apply-config", "--from", "/home/u/a b.toml"].map(OsString::from));
        // The script itself never names a caller-chosen path.
        assert!(!SETUP_AND_RUN_SCRIPT.contains("home"));
        // Its folder is the helper's own.
        if let Ok(o) = std::process::Command::new("/bin/sh").args(["-c", "printf %s \"${0%/*}\"", ADMIN_EXE]).output() {
            assert_eq!(String::from_utf8_lossy(&o.stdout), "/usr/local/lib/mandara");
        }
    }

    /// Root installs the running process's own inode (`/proc/<pid>/exe`),
    /// which no one can swap after the prompt, not the path in `~/.local`.
    #[cfg(target_os = "linux")]
    #[test]
    fn root_installs_the_running_inode_not_a_path() {
        let (_, args) = setup_and_run(["greeter".into()]).unwrap();
        assert_eq!(args[3], ADMIN_EXE);
        assert_eq!(args[4], format!("/proc/{}/exe", std::process::id()).as_str());
        assert!(same_contents(Path::new(&args[4]), &std::env::current_exe().unwrap()));
    }

    /// The script, run unprivileged with `install` swapped for a stub:
    /// it copies `$1` to `$0`, then runs `$0` with exactly the remaining
    /// arguments (spaces and `$(…)` untouched), and stops if the copy fails.
    #[test]
    fn setup_and_run_installs_then_becomes_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("bin");
        std::fs::create_dir(&stub).unwrap();
        let fake_install = stub.join("install");
        // Resolve coreutils from the real PATH before clearing it. NixOS has
        // no guarantee of `/bin/mkdir` etc.; only `install` must come from
        // the stub so a system `install -o root` cannot leave a partial helper.
        let resolve = |name: &str| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| p.is_file()).unwrap_or_else(|| panic!("{name} not found on PATH"))
        };
        let (mkdir, cp, chmod) = (resolve("mkdir"), resolve("cp"), resolve("chmod"));
        // The last two arguments are the source and the destination.
        let script = format!(
            "#!/bin/sh\n[ -n \"$FAIL\" ] && exit 1\nfor a; do src=$dst; dst=$a; done\nif [ \"$1\" = -d ]; then {mkdir} -p \"$dst\"; exit; fi\n{mkdir} -p \"${{dst%/*}}\" && {cp} \"$src\" \"$dst\" && {chmod} 755 \"$dst\"\n",
            mkdir = mkdir.display(),
            cp = cp.display(),
            chmod = chmod.display(),
        );
        std::fs::write(&fake_install, script).unwrap();
        let from = dir.path().join("mandara");
        std::fs::write(&from, "#!/bin/sh\nprintf '%s|' \"$@\"\n").unwrap();
        for p in [&fake_install, &from] {
            std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let helper = dir.path().join("lib/mandara-admin");
        let path = stub.display().to_string();
        let run = |fail: bool| {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", SETUP_AND_RUN_SCRIPT]).arg(&helper).arg(&from).args(["greeter", "a b", "$(id)"]).env_clear().env("PATH", &path);
            if fail {
                cmd.env("FAIL", "1");
            }
            cmd.output().unwrap()
        };
        let failed = run(true);
        assert!(!failed.status.success(), "install failure must fail the script: {}", String::from_utf8_lossy(&failed.stderr));
        assert!(!helper.exists(), "a failed install must not leave a helper");
        assert!(failed.stdout.is_empty(), "the helper must not run when install fails");
        let out = run(false);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "greeter|a b|$(id)|");
        assert!(same_contents(&from, &helper));
    }

    #[test]
    fn the_running_binary_is_used_only_when_root_owns_it() {
        let trusted = |p: &Path| p == Path::new(ADMIN_EXE) || p == Path::new("/usr/bin/mandara");
        assert_eq!(pick(Some(Path::new("/usr/bin/mandara")), trusted), Some(PathBuf::from("/usr/bin/mandara")));
        assert_eq!(pick(Some(Path::new("/home/u/.local/bin/mandara")), trusted), Some(PathBuf::from(ADMIN_EXE)));
        assert_eq!(pick(Some(Path::new("/home/u/.local/bin/mandara")), |_| false), None);
        let (_, run) = pkexec(Path::new(ADMIN_EXE), ["greeter".into(), "list".into()]);
        assert_eq!(run, [ADMIN_EXE, "greeter", "list"].map(OsString::from));
    }

    /// Boot look's root side runs only from a root-owned copy: the running
    /// companion when root owns it, else its fixed place when root owns it
    /// and it is this very build; never a copy the user could change, and
    /// never an older one (that is replaced in the same approval).
    #[test]
    fn the_boot_look_copy_is_root_owned_and_this_build() {
        let place = RootCopy::BootLook.path();
        assert_eq!(place, Path::new(BOOT_LOOK_EXE));
        assert_eq!(place.parent(), Path::new(ADMIN_EXE).parent(), "beside the admin helper, in a root-owned folder");
        let user = Path::new("/home/u/.local/bin/mandara-boot-look");
        let package = Path::new("/usr/bin/mandara-boot-look");
        let root_owned = |p: &Path| p == place || p == package;
        let same = |_: &Path, _: &Path| true;
        let differs = |_: &Path, _: &Path| false;
        assert_eq!(pick_copy(package, place, root_owned, differs), Some(package.to_path_buf()), "a package's companion runs as is");
        assert_eq!(pick_copy(user, place, root_owned, same), Some(place.to_path_buf()), "the root copy of this very build");
        assert_eq!(pick_copy(user, place, root_owned, differs), None, "an older copy is refreshed first");
        assert_eq!(pick_copy(user, place, |p: &Path| p == package, same), None, "a copy root doesn't own is never run");
        // The real check on files the user owns.
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("mandara-boot-look");
        std::fs::write(&mine, b"x").unwrap();
        if process_uid() != 0 {
            assert!(!trusted_root_file(&mine));
            assert_eq!(pick_copy(&mine, &mine, trusted_root_file, same_contents), None);
        }
    }

    /// The same fixed script installs the companion at its own place.
    #[test]
    fn setup_and_run_installs_the_boot_look_copy_at_its_place() {
        let from = Path::new("/proc/42/exe");
        let (prog, args) = setup_and_run_from(RootCopy::BootLook, from, ["admin".into(), "apply".into(), "/home/u/r q.json".into()]);
        assert_eq!(prog, "pkexec");
        assert_eq!(args[..3], ["/bin/sh", "-c", SETUP_AND_RUN_SCRIPT].map(OsString::from));
        assert_eq!(args[3], BOOT_LOOK_EXE);
        assert_eq!(args[4], from.as_os_str());
        assert_eq!(args[5..], ["admin", "apply", "/home/u/r q.json"].map(OsString::from));
        let (_, run) = pkexec(Path::new(BOOT_LOOK_EXE), ["admin".into(), "restore".into(), "latest".into()]);
        assert_eq!(run, [BOOT_LOOK_EXE, "admin", "restore", "latest"].map(OsString::from));
    }
}
