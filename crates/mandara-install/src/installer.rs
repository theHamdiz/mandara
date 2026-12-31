//! The install and uninstall flows.
//!
//! The installer runs as the user and asks for root (sudo, doas, run0 or
//! pkexec) only for package installs and system changes. With `--dry-run`
//! every step prints what it would do and nothing changes: no packages, no
//! files, no services (read-only checks and downloads into a private temp
//! folder still run, so the plan is the real one).

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod path;
mod completion;
mod immutable;
use immutable::Layer;
use path::{add_to_path, path_hint};
#[cfg(test)]
use path::{PATH_MARK, fish_word, posix_path_line, sh_word};

use mandara_delta::signing::{self, PublicKey, SIG_FILE};
use mandara_delta::{MANIFEST_FILE, SHELL_BINARY};
use mandara_i18n::{Lang, packs};

use crate::args::InstallArgs;
use crate::compositors::{self, Compositor};
use crate::family::{Family, OsRelease};
use crate::image::{self, ImageSystem, OstreeStatus};
use crate::files::{self, Paths};
use crate::host::{Cmd, Fetch, Host, Io, Level, Row, TempDir};
use crate::pkg::{PackageManager, Privilege};
use crate::{index, packages};
use crate::platform::{self, MIN_RUST, RELEASED_ARCHES};
use crate::release::{self, ARCHIVE_SUFFIXES, MAX_ARCHIVE_BYTES, MAX_JSON_BYTES, SUMS_FILE, SelfCheck};
use crate::tui;
use mandara_i18n::{t, tf};
use mandara_version::companions::{self as registry, Companion, Handshake, LockError, Malformed};

/// How to build greetd on FreeBSD.
const FREEBSD_GREETD_DOC: &str = "https://github.com/theHamdiz/mandara/blob/main/docs/login-manager.md#freebsd";
/// greetd + its kiosk compositor: what Mandara Login needs installed.
const LOGIN_PROGRAMS: &[&str] = &["greetd", "cage"];
/// The lock screen's own PAM service (else `login` is used).
const LOCK_PAM: &str = "/etc/pam.d/mandara-lock";
/// Studio's admin helper: the root-owned copy of Mandara its administrator
/// actions run as root (`mandara_config::admin::ADMIN_EXE`).
pub const ADMIN_EXE: &str = "/usr/local/lib/mandara/mandara-admin";
/// Where the admin helper lives (FreeBSD's `install` can't create it
/// on the way, as GNU's `-D` does).
const ADMIN_DIR: &str = "/usr/local/lib/mandara";
/// FreeBSD's root group.
const FREEBSD_ROOT_GROUP: &str = "wheel";
/// How FreeBSD's rc.conf says yes.
const RC_YES: &str = "YES";
/// Loads i2c-dev at boot (DDC/CI monitor brightness).
const I2C_MODULES_LOAD: &str = "/etc/modules-load.d/i2c-dev.conf";
const I2C_MODULE: &str = "i2c-dev";
/// Where image-based systems (nss-altfiles) keep their system groups.
const IMAGE_GROUP: &str = "/usr/lib/group";
/// The group owning `/dev/i2c-*` when none exists yet.
const I2C_DEFAULT_GROUP: &str = "i2c";
/// Where rustup's installer binary is published (`<dist>/<triple>/rustup-init`).
const RUSTUP_DIST: &str = "https://static.rust-lang.org/rustup/dist";
const RUSTUP_INIT: &str = "rustup-init";
/// `.sha256` next to a rustup download.
const SHA256_SUFFIX: &str = ".sha256";
/// Largest rustup-init download.
const MAX_RUSTUP_BYTES: u64 = 64 << 20;
/// Exit text marking a deleted executable in `/proc/<pid>/exe`.
const DELETED_SUFFIX: &str = " (deleted)";
/// The administrator's own folder: a Mandara put there by hand can't update
/// itself, and starts before the one in your home.
const ADMIN_PREFIX: &str = "/usr/local";
/// Lines of `mandara setup --fix-conflicts` worth showing.
const FIX_CONFLICT_WORDS: &[&str] = &["retired", "rejected", "restored"];
/// Mode of a staged binary.
const MODE_EXECUTABLE: u32 = 0o755;
/// Longest an installed companion may take to answer its handshake.
const COMPANION_INFO_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest handshake answer kept.
const COMPANION_INFO_BYTES: usize = 4096;
/// What `mandara_version::source_fingerprint` reports for builds not made
/// by `cargo xtask build`.
const DEV_FINGERPRINT: &str = "dev";
/// `mandara setup --check` exit code for errors the compositor reports in
/// its config (10 means conflicts).
pub const SETUP_CONFIG_ERRORS: i32 = 11;
/// `mandara setup --check` found conflicts that may be retired.
pub const SETUP_CONFLICTS: i32 = 10;
/// `mandara setup --check` could not inspect shortcuts without a required library.
pub const SETUP_PREREQUISITE: i32 = 12;
/// A compositor availability probe failed; no configuration error is implied.
pub const SETUP_AVAILABILITY: i32 = 13;
/// An app Mandara brings along on a home-folder install.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Bundled {
    /// skwir, the Files app.
    Skwir,
    /// Playhead, the Music app.
    Playhead,
    /// con, a terminal: only when you ask for it.
    Con,
}

impl Bundled {
    const ALL: [Bundled; 3] = [Bundled::Skwir, Bundled::Playhead, Bundled::Con];

    fn name(self) -> &'static str {
        match self {
            Bundled::Skwir => "skwir",
            Bundled::Playhead => "Playhead",
            Bundled::Con => "con",
        }
    }

    /// Its program, when your system installed it, and its word in
    /// `mandara update`.
    fn program(self) -> &'static str {
        match self {
            Bundled::Skwir => "skwir",
            Bundled::Playhead => "playhead",
            Bundled::Con => "con",
        }
    }

    /// What it is, translated.
    fn role(self) -> &'static str {
        match self {
            Bundled::Skwir => t("Files app"),
            Bundled::Playhead => t("Music app"),
            Bundled::Con => t("Terminal app"),
        }
    }

    /// The systems its releases carry a build for (all need glibc).
    fn arches(self) -> &'static [&'static str] {
        match self {
            Bundled::Skwir => &["x86_64"],
            Bundled::Playhead | Bundled::Con => &["x86_64", "aarch64"],
        }
    }
}

/// The C library the apps are built against.
const BUNDLED_LIBC: &str = "gnu";
/// The quiet log level for the setup commands the installer runs.
const SETUP_LOG: (&str, &str) = ("RUST_LOG", "warn");

/// The exit status of `mandara greeter use mandara --refresh-only` when it
/// changed nothing because another login screen is chosen: neither done nor
/// failed.
pub const LOGIN_REFRESH_SKIPPED: i32 = 79;

/// Mandara Login's state, asked in-process (the greeter crate implements it).
pub trait LoginProbe {
    /// Mandara Login is the login screen (greetd runs it).
    fn active(&self) -> bool;
    /// It is active and runs something older than `exe`: another build of
    /// its installed copy, an older greetd command, or no greetd console
    /// drop-in (an upgrade refreshes all three, so sign-in and sign-out
    /// never flash the text console).
    fn outdated(&self, exe: &Path) -> bool;
    /// What `greeter use mandara` would change (the dry-run plan);
    /// `after_packages`: greetd and cage get installed first, so their
    /// absence isn't an error.
    fn switch_plan(&self, exe: &Path, after_packages: bool) -> String;
    /// What `greeter keyring-unlock --apply` would change, when anything.
    fn keyring_plan(&self) -> Option<String>;
    /// FreeBSD: what `greeter power-rule --apply` would change, when
    /// anything (`Err`: why it can't, such as polkit missing).
    fn power_rule_plan(&self) -> Result<Option<String>, String>;
    /// Puts back what Mandara changed in the desktop it ran on (Plasma's own
    /// pills), once the shell, asked to quit, is gone. Nothing when it
    /// changed nothing; `Some` is what the user should look at themselves.
    fn restore_desktop(&self) -> Result<Option<String>, String>;
}

/// What was detected about the system.
#[derive(Clone, Debug)]
pub struct Facts {
    pub os: OsRelease,
    pub family: Family,
    /// Image-based systems ([`ImageSystem`]): packages go into the next
    /// image, which arrives with the next boot.
    pub image: Option<ImageSystem>,
    pub arch: String,
    pub libc: &'static str,
    /// The CPU runs the x86-64-v3 tuned build.
    pub x86_64_v3: bool,
    /// The running binary.
    pub exe: PathBuf,
    /// The running binary's file identity ([`registry::identity`]): on
    /// Linux the running image itself, which isn't `exe`'s file any more
    /// when that path was replaced after it started.
    pub exe_identity: Option<String>,
    /// The running binary is a debug build: never installed for real.
    pub debug_build: bool,
    /// Built by `cargo xtask build` (as every release is); other builds
    /// can't match a published checksum.
    pub fingerprinted: bool,
    /// The source checkout the running binary was built in.
    pub exe_checkout: Option<PathBuf>,
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub user: String,
    /// `$PATH`, for the "not on your PATH" hint and source builds.
    pub path_var: String,
    pub is_root: bool,
    /// Where system files are read from (`/`; fixture trees in tests).
    pub root: PathBuf,
    pub repo: String,
    /// `$MANDARA_RELEASE_BASE`.
    pub mirror: Option<String>,
    /// `$XDG_DATA_HOME` / `$XDG_CONFIG_HOME`.
    pub xdg_data: Option<String>,
    pub xdg_config: Option<String>,
    /// `$XDG_DATA_DIRS`: where login screens find sessions.
    pub xdg_data_dirs: Option<String>,
    /// The release keys signatures are checked against (the shipped ones;
    /// a test key in tests).
    pub release_keys: Vec<PublicKey>,
}

impl Facts {
    /// Detects the real system.
    pub fn detect(host: &dyn Host, repo: Option<&str>) -> Facts {
        let root = PathBuf::from("/");
        let os_text = ["etc/os-release", "usr/lib/os-release"].iter().find_map(|p| std::fs::read_to_string(root.join(p)).ok()).unwrap_or_default();
        let os = OsRelease::parse(&os_text);
        let family = Family::detect(&os, |p| host.has_program(p));
        let ostree_booted = root.join(image::OSTREE_BOOTED.trim_start_matches('/')).exists();
        let image = ImageSystem::detect(&image::Probe { os: &os, ostree_booted, has_program: &|p| host.has_program(p) });
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let exe = std::env::current_exe().map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(DELETED_SUFFIX))).unwrap_or_else(|_| PathBuf::from(files::BINARY));
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        let exe_identity = if cfg!(target_os = "linux") { registry::identity(Path::new("/proc/self/exe")) } else { registry::identity(&exe) };
        let arch = std::env::consts::ARCH.to_string();
        let x86_64_v3 = arch == "x86_64" && platform::cpu_supports_x86_64_v3(&std::fs::read_to_string(root.join("proc/cpuinfo")).unwrap_or_default());
        Facts {
            os,
            family,
            image,
            arch,
            libc: platform::compiled_libc(),
            x86_64_v3,
            exe_checkout: files::checkout_of(&exe),
            exe,
            exe_identity,
            debug_build: cfg!(debug_assertions),
            fingerprinted: mandara_version::source_fingerprint() != DEV_FINGERPRINT,
            cwd: std::env::current_dir().unwrap_or_else(|_| root.clone()),
            home: env("HOME").map(PathBuf::from).unwrap_or_else(|| root.clone()),
            user: env("USER").or_else(|| env("LOGNAME")).unwrap_or_default(),
            path_var: env("PATH").unwrap_or_default(),
            is_root: crate::pkg::is_root(),
            root,
            repo: repo.map(str::to_string).or_else(|| env(release::REPO_ENV)).unwrap_or_else(|| release::DEFAULT_REPO.to_string()),
            mirror: env(release::RELEASE_BASE_ENV),
            xdg_data: env("XDG_DATA_HOME"),
            xdg_config: env("XDG_CONFIG_HOME"),
            xdg_data_dirs: env("XDG_DATA_DIRS"),
            release_keys: signing::trusted_keys(),
        }
    }

    /// A system path inside [`Facts::root`].
    fn sys(&self, abs: &str) -> PathBuf {
        self.root.join(abs.trim_start_matches('/'))
    }
}

/// Where the installed binary comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    /// The running binary (a release tarball, `cargo install`, a build).
    This,
    /// A downloaded release (`None`: the latest).
    Release(Option<String>),
    /// Built from source.
    Build,
}

/// What gets installed.
struct Stage {
    exe: PathBuf,
    desktop: String,
    icon: Vec<u8>,
    /// The binary's version and the language packs that came with it
    /// (`share/mandara/locales/<version>/` of a tarball), copied next to it
    /// so a fresh install never has to download them.
    packs: (String, Vec<(Lang, Vec<u8>)>),
    /// Companions to put beside the shell, each with its staged executable
    /// (the same version as the shell).
    companions: Vec<(&'static Companion, PathBuf)>,
    /// The identity ([`registry::identity`]) of the shell the companions
    /// were staged for. When `exe` is the installed binary itself (nothing
    /// to copy), it must still be that file when the companions are written.
    shell_id: Option<String>,
    /// The companions come from a build (beside a local binary, or a
    /// source build), not from a signed release: each must answer as itself
    /// for the shell's version before anything is replaced.
    check_companions: bool,
}

impl Stage {
    /// The running binary (`facts`), with the packs beside it when it's an
    /// unpacked tarball (`<dir>/bin/mandara` and
    /// `<dir>/share/mandara/locales/<v>/`).
    /// `kept` is the copy of the running binary made before an undo could
    /// change its path ([`Installer::keep_this`]): installed in its place.
    fn embedded(facts: &Facts, kept: Option<&Kept>) -> Stage {
        let version = mandara_version::version().to_string();
        let packs = facts.exe.parent().and_then(Path::parent).map(|top| top.join("share").join(packs::DIR).join(&version)).map(|dir| Lang::ALL.into_iter().filter_map(|l| std::fs::read(dir.join(packs::file_name(l))).ok().map(|b| (l, b))).collect()).unwrap_or_default();
        let (exe, shell_id) = match kept {
            Some(k) => (k.path.clone(), k.identity.clone()),
            None => (facts.exe.clone(), facts.exe_identity.clone()),
        };
        Stage { exe, desktop: files::DESKTOP_ENTRY.to_string(), icon: files::ICON_SVG.to_vec(), packs: (version, packs), companions: Vec::new(), shell_id, check_companions: false }
    }
}

/// A copy of the running binary, kept in the installer's temporary folder.
struct Kept {
    path: PathBuf,
    /// Its identity ([`registry::identity`]).
    identity: Option<String>,
    /// Copies of the local build's companions beside it, by id.
    companions: Vec<(&'static str, PathBuf)>,
}

/// The packs inside a release tarball for `version`.
fn archive_packs(archive: &[u8], version: &str) -> Result<Vec<(Lang, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        if let Some(bytes) = release::extract(archive, &format!("share/{}/{version}/{}", packs::DIR, packs::file_name(lang)))? {
            out.push((lang, bytes));
        }
    }
    Ok(out)
}

/// One run of `mandara install` / `uninstall`.
pub struct Installer<'a> {
    host: &'a mut dyn Host,
    probe: &'a dyn LoginProbe,
    facts: Facts,
    args: InstallArgs,
    paths: Paths,
    privilege: Privilege,
    tmp: Option<TempDir>,
    /// A source build's private copies (shell and companions), in a 0700
    /// folder under the build's own `target/`: it holds executables, so it
    /// can run them where a temporary folder may be mounted noexec. Removed
    /// with the installer; locked by it meanwhile, so the next install from
    /// that checkout removes only folders an interrupted one left behind
    /// ([`sweep_stale_copies`]).
    build_copies: Option<(TempDir, registry::FolderLock)>,
    /// The running binary, copied before an undo could change its path
    /// ([`Self::keep_this`]): what "this binary" installs.
    kept: Option<Kept>,
    /// The package databases were brought up to date in this run (or, in a
    /// dry run, would have been).
    synced: bool,
    /// What the interactive setup screen chose (`None` when it didn't run).
    setup: Option<SetupChoices>,
    /// Image-based systems: the packages collected for the next image.
    layer: Layer,
    /// The admin helper and Mandara Login were skipped (said once).
    root_files_skipped: bool,
    /// Companions this run's undo of an install stopped halfway removed
    /// (that install brought them; [`Self::undo_locked`]): still wanted,
    /// as it meant them to be. One you removed is never here: the undo
    /// leaves a file already gone as it is, and one it put back that you
    /// remove later isn't counted.
    undone: Vec<&'static str>,
}

/// The answers taken on the interactive setup screen, so the steps below
/// don't ask for them again.
#[derive(Copy, Clone, Debug)]
struct SetupChoices {
    autostart: bool,
    greeter: bool,
    skwir: bool,
    icons: bool,
    playhead: bool,
    con: bool,
}

impl SetupChoices {
    fn bundled(self, app: Bundled) -> bool {
        match app {
            Bundled::Skwir => self.skwir,
            Bundled::Playhead => self.playhead,
            Bundled::Con => self.con,
        }
    }
}

/// What a row of the setup screen does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Choice {
    Compositor,
    Autostart,
    Greeter,
    Bundled(Bundled),
    Icons,
    Install,
}

impl<'a> Installer<'a> {
    pub fn new(host: &'a mut dyn Host, probe: &'a dyn LoginProbe, facts: Facts, args: InstallArgs) -> Installer<'a> {
        let xdg = |k: &str| match k {
            "XDG_DATA_HOME" => facts.xdg_data.clone(),
            "XDG_CONFIG_HOME" => facts.xdg_config.clone(),
            _ => None,
        };
        // A relative `--prefix` is the caller's folder's: the shell's path
        // must be absolute to be locked and to find its companions.
        let prefix = args.prefix.as_deref().map(|p| facts.cwd.join(p));
        let paths = Paths::new(prefix.as_deref(), &facts.home, xdg);
        let privilege = Privilege::detect(facts.is_root, |p| host.has_program(p));
        Installer { host, probe, facts, args, paths, privilege, tmp: None, build_copies: None, kept: None, synced: false, setup: None, layer: Layer::default(), root_files_skipped: false, undone: Vec::new() }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    // ── Output and helpers ──────────────────────────────────────────────

    fn say(&mut self, level: Level, text: impl AsRef<str>) {
        self.host.say(level, text.as_ref());
    }

    fn dry(&self) -> bool {
        self.args.dry_run
    }

    /// Asks a question: `--yes` takes the default, a dry run shows it and
    /// assumes the default.
    fn ask(&mut self, question: &str, default: bool) -> bool {
        if self.dry() {
            let (hint, answer) = if default { ("[Y/n]", "yes") } else { ("[y/N]", "no") };
            self.say(Level::Detail, format!("would ask: {question} {hint} (assuming {answer})"));
            return default;
        }
        if self.args.yes {
            return default;
        }
        self.host.ask(question, default)
    }

    /// Runs `cmd` as root (shown instead in a dry run). False on failure.
    fn as_root(&mut self, cmd: Cmd) -> bool {
        let shown = self.privilege.display(&cmd.argv);
        if self.dry() {
            self.say(Level::Detail, format!("would run: {shown}"));
            return true;
        }
        self.root_output(cmd).is_some_and(|o| o.success)
    }

    /// Runs `cmd` as root and returns its output (`None`: it couldn't
    /// start, which is said). Not for dry runs.
    fn root_output(&mut self, cmd: Cmd) -> Option<crate::host::Output> {
        let Some(argv) = self.privilege.wrap(cmd.argv.clone()) else {
            self.say(Level::Warn, format!("no sudo/doas/run0/pkexec: run as root: {}", cmd.display()));
            return None;
        };
        let cmd = Cmd { argv, ..cmd };
        match self.host.run(&cmd) {
            Ok(o) => Some(o),
            Err(e) => {
                self.say(Level::Warn, format!("{}: {e}", cmd.display()));
                None
            }
        }
    }

    /// The root command line as shown in hints.
    fn root_hint<S: AsRef<str>>(&self, argv: &[S]) -> String {
        let argv: Vec<String> = argv.iter().map(|a| a.as_ref().to_string()).collect();
        match self.privilege {
            Privilege::Root | Privilege::Unavailable => format!("sudo {}", argv.join(" ")),
            p => p.display(&argv),
        }
    }

    /// Runs a user command; `None` when it couldn't start.
    fn run(&mut self, cmd: Cmd) -> Option<crate::host::Output> {
        self.host.run(&cmd).ok()
    }

    fn has(&self, program: &str) -> bool {
        self.host.has_program(program)
    }

    fn tmp(&mut self) -> Result<PathBuf, String> {
        if self.tmp.is_none() {
            self.tmp = Some(TempDir::new().map_err(|e| format!("creating a temporary folder: {e}"))?);
        }
        Ok(self.tmp.as_ref().map(|t| t.path().to_path_buf()).unwrap_or_default())
    }

    fn package_manager(&self) -> Option<PackageManager> {
        PackageManager::detect(self.facts.family, |p| self.host.has_program(p)).or_else(|| PackageManager::for_family(self.facts.family))
    }

    fn source(&mut self) -> Source {
        let source = if self.args.from_source {
            Source::Build
        } else if self.args.latest || self.args.wanted_version().is_some() {
            Source::Release(self.args.wanted_version())
        } else {
            Source::This
        };
        if matches!(source, Source::Release(_)) && !RELEASED_ARCHES.contains(&self.facts.arch.as_str()) {
            let arch = self.facts.arch.clone();
            self.say(Level::Warn, format!("no prebuilt binary for {arch} — building from source"));
            return Source::Build;
        }
        source
    }

    // ── Install ─────────────────────────────────────────────────────────

    /// `mandara install`.
    pub fn install(&mut self) -> Result<(), String> {
        if self.facts.is_root {
            return Err("run this as your user, not root (it asks for sudo when it needs to)".into());
        }
        if self.args.uninstall {
            return self.uninstall();
        }
        let source = self.source();
        let label = match &source {
            Source::This => "this binary",
            Source::Release(_) => "release",
            Source::Build => "from source",
        };
        let banner = format!("Mandara Shell installer · {} ({}) · {} · {label}", self.facts.os.display_name(), self.facts.family, self.facts.arch);
        if self.host.interactive() && !self.args.yes && !self.dry() {
            let columns = self.host.columns();
            self.say(Level::Title, tui::banner(columns, &banner));
        } else {
            self.say(Level::Title, banner);
        }
        if self.dry() {
            self.say(Level::Info, "dry run: nothing will be changed");
        }
        if source == Source::This && self.facts.debug_build {
            let msg = format!(
                "{} is a debug build; install a release build instead: `cargo xtask build` then `target/release/mandara install`, or `mandara install --from-source`",
                self.facts.exe.display()
            );
            if !self.dry() {
                return Err(msg);
            }
            self.say(Level::Warn, msg);
        }
        if !self.preflight()? {
            self.say(Level::Info, t("Cancelled — nothing was changed."));
            return Ok(());
        }
        // An install stopped halfway goes first, so the shell and its
        // companions match again before anything is decided. The running
        // binary is what "this binary" installs: that undo may remove or
        // replace the very file it runs from, so it is copied aside first,
        // under the same lock.
        self.undo_interrupted(source == Source::This)?;
        // The installed shell this install was decided for: an update or
        // another install that replaces it meanwhile stops this one.
        let installed = registry::identity(&self.paths.binary());
        let deps = !self.args.no_deps;
        if deps {
            self.deps(source == Source::Build)?;
        }
        self.offer_compositor();
        let stage = match source {
            Source::This => Some(self.verify_self()?),
            Source::Build => self.build_source()?,
            Source::Release(version) => match self.fetch_release(version)? {
                Some(stage) => Some(stage),
                None if self.dry() => {
                    self.say(Level::Warn, "no installable release — a real run would build from source");
                    None
                }
                None => {
                    self.say(Level::Warn, "falling back to a source build");
                    if deps {
                        self.deps(true)?;
                    }
                    self.build_source()?
                }
            },
        };
        if self.dry() {
            let exe = stage.map(|s| s.exe).unwrap_or_else(|| self.facts.exe.clone());
            return self.dry_run_summary(&exe);
        }
        let stage = stage.ok_or("nothing to install")?;
        // Checked before the binary is replaced: afterwards the path names
        // the new file, not the one the running shell was started from.
        let bin = self.paths.binary();
        let shells = self.running_shells();
        let own = canonical(&bin).into_owned();
        let running = shells.contains(&own);
        self.install_files(&stage, installed.as_deref())?;
        // A link at `bin` that led to an administrator's copy is a file of
        // its own now, and the desktop may well start that copy itself.
        let admin = self.facts.sys(ADMIN_PREFIX);
        let left = own.starts_with(&admin) && *canonical(&bin) != *own;
        let running = running && !left;
        // Said even when this installation runs too: Studio can be open
        // from it while the desktop is still the other copy.
        let other = shells.into_iter().find(|exe| (left || *exe != own) && exe.starts_with(&admin));
        self.compositor();
        self.admin_helper(&bin);
        self.greeter(&bin);
        self.lock_hint();
        self.i2c();
        for app in Bundled::ALL {
            self.bundled(app, &bin);
        }
        self.icons(&bin);
        self.image_packages();
        if running {
            self.restart(&bin);
        }
        if let Some(other) = other {
            self.other_copy(&other, &bin);
        }
        self.completion();
        Ok(())
    }

    // ── System packages ─────────────────────────────────────────────────

    /// Runtime libraries (required), build tools (source builds, required),
    /// then fonts, portals and services one by one (optional).
    fn deps(&mut self, from_source: bool) -> Result<(), String> {
        if let Some(image) = self.facts.image {
            return self.image_deps(image, from_source);
        }
        let family = self.facts.family;
        let Some(set) = packages::for_family(family) else {
            if family == Family::NixOS {
                self.say(Level::Warn, "NixOS: install Mandara with its flake and NixOS module instead (Nix then keeps it updated):");
                for line in packages::NIXOS_HINT {
                    self.say(Level::Info, format!("  {line}"));
                }
            } else {
                for line in packages::UNKNOWN_HINT {
                    self.say(Level::Warn, *line);
                }
            }
            return Ok(());
        };
        let Some(pm) = self.package_manager() else { return Ok(()) };
        self.say(Level::Step, "Installing system packages");
        self.prepare_index(pm)?;
        let mut required: Vec<&str> = set.run.to_vec();
        if from_source {
            required.extend(set.build);
        }
        if !self.as_root(Cmd::from_argv(pm.install_argv(&required))) {
            let failed = || format!("could not install required packages: {}", required.join(" "));
            // Databases that were never synced or are out of date make every
            // install fail: bring them up to date once and try again.
            if self.synced || self.privilege == Privilege::Unavailable || index::sync_argv(pm, true).is_none() {
                return Err(failed());
            }
            self.say(Level::Warn, "installing the required packages failed");
            let missing = index::missing(pm, &self.facts.root);
            self.sync_index(pm, &missing, true)?;
            if !self.as_root(Cmd::from_argv(pm.install_argv(&required))) {
                return Err(failed());
            }
        }
        if !self.dry() {
            self.say(Level::Ok, if from_source { "runtime and build dependencies" } else { "runtime libraries" });
        }
        let portals = packages::portal_packages(family, |p| self.host.has_program(p));
        for p in set.opt.iter().chain(set.svc).chain(portals.iter()) {
            let installed = self.as_root(Cmd::from_argv(pm.install_argv(&[p])).io(Io::Quiet));
            if self.dry() {
                continue;
            }
            if installed {
                self.say(Level::Ok, *p);
            } else {
                self.say(Level::Detail, format!("skipped {p} (not available)"));
            }
        }
        self.services_hint();
        Ok(())
    }

    /// Makes sure the package databases can be used before installing: apt's
    /// lists are refreshed every time (cheap, harmless); other managers'
    /// databases only when they are missing ([`index::missing`]).
    fn prepare_index(&mut self, pm: PackageManager) -> Result<(), String> {
        let missing = index::missing(pm, &self.facts.root);
        if index::sync_before_install(pm) {
            let Some(argv) = index::sync_argv(pm, true) else { return Ok(()) };
            let shown = self.root_hint(&argv);
            let io = if missing.is_empty() { Io::Quiet } else { Io::Inherit };
            if !missing.is_empty() {
                self.say(Level::Info, format!("no package lists yet: downloading them ({shown})"));
            }
            if self.as_root(Cmd::from_argv(argv).io(io)) {
                self.synced = true;
            } else if !missing.is_empty() {
                return Err(format!("`{shown}` failed, and without package lists nothing can be installed: check your network and your package sources, then run `mandara install` again (or pass --no-deps to skip system packages)"));
            }
            // Lists that exist but couldn't be refreshed still work.
            return Ok(());
        }
        if missing.is_empty() {
            return Ok(());
        }
        self.sync_index(pm, &missing, false)
    }

    /// Brings the package databases up to date: asked first when that
    /// upgrades the whole system (pacman's `-Syu`), announced otherwise.
    /// `missing`: the databases found missing (empty: they may only be
    /// stale); `after_failure`: an install already failed.
    fn sync_index(&mut self, pm: PackageManager, missing: &[String], after_failure: bool) -> Result<(), String> {
        let unattended = self.args.yes || !self.host.interactive();
        let Some(argv) = index::sync_argv(pm, unattended) else { return Ok(()) };
        let shown = self.root_hint(&argv);
        let what = if missing.is_empty() { "Your package databases may be out of date".to_string() } else { format!("Your package databases are missing or out of date ({})", missing.join(", ")) };
        if index::sync_upgrades_system(pm) {
            let again = if after_failure { " and try again" } else { "" };
            if unattended && !self.dry() {
                // Nobody is asked: say what the default answer does.
                let why = if self.args.yes { "--yes" } else { "no terminal to ask on" };
                self.say(Level::Info, format!("{what}: updating them with `{shown}`, a full system upgrade ({why}: the default answer)"));
            }
            if !self.ask(&format!("{what}. Update them now{again}? This runs `{shown}`, a full system upgrade."), true) {
                return Err(format!("the package databases need updating before anything can be installed: run `{shown}`, then `mandara install` again (or pass --no-deps to skip system packages)"));
            }
        } else {
            self.say(Level::Info, format!("{what}: updating them ({shown})"));
        }
        if !self.as_root(Cmd::from_argv(argv)) {
            return Err(format!("`{shown}` failed: fix what it reports, then run `mandara install` again"));
        }
        self.synced = true;
        if !self.dry() {
            self.say(Level::Ok, "package databases up to date");
        }
        Ok(())
    }

    // ── A compositor ────────────────────────────────────────────────────

    /// Installs a compositor from the distribution's own repositories: the
    /// one `--compositor` names when it is missing (after asking; `--yes`
    /// counts, since it was named), or, when no supported compositor is
    /// installed, the one picked from a numbered list (only when someone
    /// answers: never unattended without `--compositor`). `mandara setup`
    /// then hooks Mandara into it.
    fn offer_compositor(&mut self) {
        let distro = self.facts.os.display_name().to_string();
        if let Some(name) = self.args.compositor.clone() {
            let Some(c) = compositors::by_name(&name) else { return };
            if c.installed(|p| self.has(p)) {
                return;
            }
            self.say(Level::Step, "Installing a compositor");
            let setup = format!("mandara setup --compositor {}", c.id);
            if self.args.no_deps {
                self.say(Level::Warn, format!("{} isn't installed (--no-deps): install it with your package manager, then run `{setup}`", c.label));
                return;
            }
            let Some(package) = self.compositor_package(c) else {
                self.say(Level::Warn, format!("{} isn't installed, and {distro}'s repositories don't carry it: install it yourself, then run `{setup}`", c.label));
                return;
            };
            if self.ask(&format!("{} isn't installed. Install it now ({package}, from your distribution's repositories)?", c.label), true) {
                self.install_compositor(c, package);
            } else {
                self.say(Level::Info, format!("skipped; install {} yourself, then run `{setup}`", c.label));
            }
            return;
        }
        if compositors::any_installed(|p| self.has(p)) {
            return;
        }
        self.say(Level::Step, "Installing a compositor");
        self.say(Level::Info, mandara_i18n::tf("No supported compositor is installed ({compositors}).", &[("compositors", &compositors::names())]));
        if self.args.no_deps {
            self.say(Level::Info, "install one with your package manager (--no-deps), then run `mandara setup`");
            return;
        }
        let mut offered: Vec<(&'static Compositor, &'static str)> = Vec::new();
        let mut elsewhere: Vec<&'static str> = Vec::new();
        for c in compositors::SUPPORTED {
            // Detect existing Plasma sessions, but don't offer an entire
            // desktop installation as a standalone window manager.
            if c.id == "kwin" { continue; }
            match self.compositor_package(c) {
                Some(p) => offered.push((c, p)),
                None => elsewhere.push(c.label),
            }
        }
        if offered.is_empty() {
            self.say(Level::Warn, format!("{distro}'s repositories don't carry any of them: install one yourself, then run `mandara setup`"));
            return;
        }
        let names: Vec<&str> = offered.iter().map(|(c, _)| c.id).collect();
        if self.args.yes && !self.dry() {
            self.say(Level::Info, format!("not installing one unasked (--yes): rerun with --compositor {}, or install one yourself and run `mandara setup`", names.join("|")));
            return;
        }
        for (i, (c, package)) in offered.iter().enumerate() {
            let recommended = if i == 0 { " (recommended)" } else { "" };
            self.say(Level::Info, format!("  {}) {}{recommended} · {package}", i + 1, c.label));
        }
        self.say(Level::Info, "  0) None: I'll install one myself");
        if !elsewhere.is_empty() {
            self.say(Level::Detail, format!("not in {distro}'s repositories: {}", elsewhere.join(", ")));
        }
        if self.dry() && self.package_manager().is_some_and(|pm| !index::missing(pm, &self.facts.root).is_empty()) {
            self.say(Level::Detail, "from Mandara's package table: the package databases aren't downloaded yet, so a real run checks them first");
        }
        const QUESTION: &str = "Install which one?";
        const RECOMMENDED: usize = 1;
        let picked = if self.dry() {
            self.say(Level::Detail, format!("would ask: {QUESTION} [{RECOMMENDED}] (assuming {RECOMMENDED})"));
            Some(RECOMMENDED)
        } else {
            self.host.choose(QUESTION, offered.len(), RECOMMENDED)
        };
        match picked.and_then(|n| n.checked_sub(1)).and_then(|i| offered.get(i).copied()) {
            Some((c, package)) => self.install_compositor(c, package),
            None => self.say(Level::Info, format!("none installed; install one yourself and run `mandara setup`, or rerun with --compositor {}", names.join("|"))),
        }
    }

    /// `c`'s package on this system: in the family's table, and in the
    /// repositories when the package manager can say so quickly.
    fn compositor_package(&mut self, c: &Compositor) -> Option<&'static str> {
        let package = c.package(self.facts.family)?;
        // The image's own tool resolves it when the transaction runs.
        if self.facts.image.is_some() {
            return Some(package);
        }
        let pm = self.package_manager()?;
        // A dry run that would sync missing databases first can't ask them.
        let databases_ready = !self.dry() || index::missing(pm, &self.facts.root).is_empty();
        if databases_ready
            && let Some((argv, available)) = index::available_query(pm, package)
            && let Some(out) = self.run(Cmd::from_argv(argv).env("LC_ALL", "C").io(Io::Capture))
        {
            return available(&out).then_some(package);
        }
        Some(package)
    }

    /// Installs `c` (and its desktop portal, when it has one), then points
    /// `mandara setup` at it.
    fn install_compositor(&mut self, c: &Compositor, package: &str) {
        if let Some(image) = self.facts.image {
            self.image_compositor(image, c, package);
            return;
        }
        let Some(pm) = self.package_manager() else { return };
        if !self.as_root(Cmd::from_argv(pm.install_argv(&[package]))) {
            self.say(Level::Warn, format!("could not install {package}; install {} yourself, then run `mandara setup --compositor {}`", c.label, c.id));
            return;
        }
        if !self.dry() {
            self.say(Level::Ok, format!("{} ({package})", c.label));
        }
        for portal in packages::portal_packages(self.facts.family, |p| c.programs.contains(&p)) {
            if self.as_root(Cmd::from_argv(pm.install_argv(&[portal])).io(Io::Quiet)) && !self.dry() {
                self.say(Level::Ok, portal);
            }
        }
        self.args.compositor = Some(c.id.to_string());
        self.say(Level::Detail, format!("pick {} on your login screen to start it", c.label));
    }

    /// Installing a package doesn't start its service. Bluetooth is turned
    /// on (harmless); NetworkManager only gets a hint, since it would take
    /// over from another network manager (systemd-networkd, iwd, connman).
    fn services_hint(&mut self) {
        if self.facts.family == Family::FreeBSD {
            self.freebsd_services();
            return;
        }
        if !self.has("systemctl") {
            return;
        }
        let ok = |s: &mut Self, args: &[&str]| s.run(Cmd::new(&[&["systemctl"][..], args].concat()).io(Io::Quiet)).is_some_and(|o| o.success);
        if ok(self, &["list-unit-files", "bluetooth.service"]) && !ok(self, &["is-enabled", "--quiet", "bluetooth.service"]) && self.as_root(Cmd::new(&["systemctl", "enable", "--now", "bluetooth.service"]).io(Io::Quiet)) && !self.dry() {
            self.say(Level::Ok, "bluetooth.service enabled");
        }
        if ok(self, &["list-unit-files", "NetworkManager.service"]) && !ok(self, &["is-active", "--quiet", "NetworkManager.service"]) {
            self.say(Level::Warn, "The Network panel needs NetworkManager running. If nothing else manages your network:");
            let hint = self.root_hint(&["systemctl", "enable", "--now", "NetworkManager"]);
            self.say(Level::Info, format!("  {hint}"));
        }
    }

    /// FreeBSD: D-Bus and seatd enabled in rc.conf (`sysrc`) and started
    /// (`service`) when they aren't yet, and you in seatd's group, so a
    /// compositor can open the seat. Network and Bluetooth have no
    /// FreeBSD service here (Studio shows those panels locked).
    fn freebsd_services(&mut self) {
        for name in packages::FREEBSD_SERVICES {
            let var = format!("{name}_enable");
            let enabled = self.run(Cmd::new(&["sysrc", "-n", "-i", var.as_str()]).io(Io::Capture)).is_some_and(|o| rc_yes(&o.stdout));
            if enabled {
                // Enabled in rc.conf isn't the same as running: start one
                // that was enabled but never started (or has stopped).
                if self.run(Cmd::new(&["service", name, "status"]).io(Io::Quiet)).is_some_and(|o| o.success) {
                    continue;
                }
                if self.as_root(Cmd::new(&["service", name, "start"]).io(Io::Quiet)) {
                    if !self.dry() {
                        self.say(Level::Ok, format!("{name} was enabled but not running; started it"));
                    }
                } else {
                    let hint = self.root_hint(&["service", name, "start"]);
                    self.say(Level::Warn, format!("{name} is enabled but not running; run: {hint}"));
                }
                continue;
            }
            let set = format!("{var}={RC_YES}");
            if !self.as_root(Cmd::new(&["sysrc", set.as_str()]).io(Io::Quiet)) {
                let hint = format!("{} && {}", self.root_hint(&["sysrc", set.as_str()]), self.root_hint(&["service", name, "start"]));
                self.say(Level::Warn, format!("{name} isn't enabled; run: {hint}"));
                continue;
            }
            // Already running (started by hand) is fine too.
            let started = self.as_root(Cmd::new(&["service", name, "start"]).io(Io::Quiet)) || self.run(Cmd::new(&["service", name, "status"]).io(Io::Quiet)).is_some_and(|o| o.success);
            if !self.dry() {
                if started {
                    self.say(Level::Ok, format!("{name} enabled and started"));
                } else {
                    self.say(Level::Warn, format!("{name} is enabled but didn't start; it starts at the next boot"));
                }
            }
        }
        let group = packages::FREEBSD_SEAT_GROUP;
        let groups = std::fs::read_to_string(self.facts.sys("/etc/group")).unwrap_or_default();
        let passwd = std::fs::read_to_string(self.facts.sys("/etc/passwd")).unwrap_or_default();
        let user = self.facts.user.clone();
        if user.is_empty() || user_in_group(&user, group, &groups, &passwd) {
            return;
        }
        if self.as_root(Cmd::new(&["pw", "groupmod", group, "-m", user.as_str()]).io(Io::Quiet)) {
            if !self.dry() {
                self.say(Level::Ok, format!("added {user} to {group}, seatd's group (log in again for it to apply)"));
            }
        } else {
            let hint = self.root_hint(&["pw", "groupmod", group, "-m", user.as_str()]);
            self.say(Level::Warn, format!("compositors need {user} in the {group} group (seatd): run {hint}"));
        }
    }

    // ── Getting the binary ──────────────────────────────────────────────

    /// A published binary needs its release's checksum, unless the caller
    /// explicitly opts out. Local source builds have no release to check.
    fn verify_self(&mut self) -> Result<Stage, String> {
        self.say(Level::Step, "Checking this binary");
        let stage = Stage::embedded(&self.facts, self.kept.as_ref());
        let version = mandara_version::version();
        if let Some(checkout) = self.facts.exe_checkout.clone() {
            self.say(Level::Ok, format!("{version} · local build from {} (no published checksum to check)", checkout.display()));
            return self.with_companions(stage);
        }
        if !self.facts.fingerprinted {
            self.say(Level::Ok, format!("{version} · local build, e.g. `cargo install` (no published checksum to check)"));
            return self.with_companions(stage);
        }
        // What is checked is what gets installed (the kept copy, when there
        // is one).
        let bytes = std::fs::read(&stage.exe).map_err(|e| format!("{}: {e}", stage.exe.display()))?;
        match self.self_check(&bytes, version, &platform::compiled_target()) {
            SelfCheck::Verified(what) => self.say(Level::Ok, format!("{version} · SHA-256 verified against {what}")),
            SelfCheck::Mismatch(why) | SelfCheck::Unavailable(why) if self.args.no_verify => self.say(Level::Warn, format!("{why}; installing anyway (--no-verify)")),
            SelfCheck::Mismatch(why) => return Err(format!("this binary doesn't match its release: {why}. Download the release again, or pass --no-verify to install it anyway")),
            SelfCheck::Unavailable(why) => return Err(tf("Could not verify this binary: {reason}. Mandara was not installed. Check your connection and try again.", &[("reason", &why)])),
        }
        drop(bytes);
        self.with_companions(stage)
    }

    /// `stage` with the running binary's companions ([`Self::companions_for_this`]);
    /// those of a local build must answer for its version before anything
    /// is replaced.
    fn with_companions(&mut self, mut stage: Stage) -> Result<Stage, String> {
        stage.companions = self.companions_for_this()?;
        stage.check_companions = self.facts.exe_checkout.is_some() || !self.facts.fingerprinted;
        Ok(stage)
    }

    /// The companions to install: those asked for (`--companion`), every
    /// one already installed in the prefix, which is kept at the shell's
    /// version, and every one an undo in this run removed
    /// ([`Self::undone`]).
    fn wanted_companions(&self) -> Vec<&'static Companion> {
        registry::ALL.iter().copied().filter(|c| self.args.companion.iter().any(|id| id == c.id) || self.undone.contains(&c.id) || self.companion_path(c).is_file()).collect()
    }

    /// Where the installed shell finds `c`: beside it
    /// ([`registry::dir_for`]).
    fn companion_path(&self, c: &Companion) -> PathBuf {
        self.paths.bin_dir.join(c.binary)
    }

    /// The command that removes the installed `c`, so the shell installs
    /// alone: run by the destination shell itself, never whatever `mandara`
    /// comes first on `PATH` (another prefix's would remove its own). `None`
    /// when none is installed, when you asked for `c` (building the
    /// matching one is the repair then), or when the destination shell
    /// isn't a plain file (a link into another prefix finds its
    /// companions beside its target).
    fn removal_command(&self, c: &Companion) -> Option<String> {
        let shell = self.paths.binary();
        let plain = shell.symlink_metadata().is_ok_and(|m| m.is_file());
        let asked = self.args.companion.iter().any(|id| id == c.id);
        (plain && !asked && self.companion_path(c).is_file()).then(|| format!("{} {} remove {}", registry::shell_word(shell), registry::COMPANION_SUBCOMMAND, c.id))
    }

    /// Companions for the running binary: a local build's from beside it,
    /// a published binary's from its own release (signed and checked).
    fn companions_for_this(&mut self) -> Result<Vec<(&'static Companion, PathBuf)>, String> {
        let wanted = self.wanted_companions();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let local = self.facts.exe_checkout.is_some() || !self.facts.fingerprinted;
        if self.dry() {
            // Listed by the dry-run summary; only a missing local build is
            // worth a warning here.
            let missing: Vec<_> = wanted.into_iter().filter(|c| local && !self.facts.exe.with_file_name(c.binary).is_file()).collect();
            for c in missing {
                let line = tf("{binary} isn't beside {path}: a real run would stop; build it with `cargo build --release -p {package}`", &[("binary", &c.binary), ("path", &self.facts.exe.display()), ("package", &c.package)]);
                self.say(Level::Warn, line);
            }
            return Ok(Vec::new());
        }
        let version = mandara_version::version().to_string();
        let mut release: Option<(String, String)> = None;
        let mut out = Vec::new();
        for c in wanted {
            // Beside it, or as it was there before an undo could change it
            // ([`Self::keep_this`]).
            let kept = self.kept.as_ref().and_then(|k| k.companions.iter().find(|(id, _)| *id == c.id)).map(|(_, p)| p.clone());
            let beside = kept.unwrap_or_else(|| self.facts.exe.with_file_name(c.binary));
            if local {
                if !beside.is_file() {
                    let remove = self.removal_command(c);
                    let args: &[(&str, &dyn std::fmt::Display)] = &[("binary", &c.binary), ("path", &self.facts.exe.display()), ("package", &c.package), ("command", &remove.as_deref().unwrap_or_default())];
                    return Err(if remove.is_some() {
                        tf("{binary} isn't beside {path}: build it with `cargo build --release -p {package}` (or `cargo xtask build`), or install with --from-source, or first remove the installed one with `{command}`", args)
                    } else {
                        tf("{binary} isn't beside {path}: build it with `cargo build --release -p {package}` (or `cargo xtask build`), or install with --from-source", args)
                    });
                }
                let line = tf("{binary} · local build beside {path}", &[("binary", &c.binary), ("path", &self.facts.exe.display())]);
                self.say(Level::Ok, line);
                out.push((c, beside));
                continue;
            }
            let (base, sums) = match release.clone() {
                Some(r) => r,
                None => {
                    let base = release::release_base(&self.facts.repo, &version, self.facts.mirror.as_deref());
                    let sums = self.release_sums(&base, &version).map_err(|e| match e {
                        SelfCheck::Verified(why) | SelfCheck::Mismatch(why) | SelfCheck::Unavailable(why) => tf("couldn't check v{version}'s {binary}: {error}", &[("binary", &c.binary), ("version", &version), ("error", &why)]),
                    })?;
                    release.insert((base, sums)).clone()
                }
            };
            out.push((c, self.fetch_companion(c, &base, &version, &sums)?));
        }
        Ok(out)
    }

    /// `companion` as installed already, when it is the very file the
    /// release at `base` publishes for this machine (by its `update.json`,
    /// which the signature-checked `sums` must list): nothing to download.
    /// `None` whenever that isn't certain.
    fn companion_in_place(&mut self, c: &'static Companion, base: &str, version: &str, sums: &str) -> Option<Vec<u8>> {
        let path = self.companion_path(c);
        if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= release::MAX_BINARY_BYTES) {
            return None;
        }
        let json = self.host.fetch(&format!("{base}/{MANIFEST_FILE}"), MAX_JSON_BYTES).ok()?;
        release::verify_sums(&json, sums, MANIFEST_FILE).ok()?;
        let manifest = mandara_delta::Manifest::parse(&json).ok()?;
        let prefix = format!("{}-{version}-", files::BINARY);
        let entry = platform::release_candidates(version, &self.facts.arch, self.facts.libc, self.facts.x86_64_v3).iter().find_map(|stem| manifest.companion(c.id, stem.strip_prefix(&prefix)?))?;
        // Looked at again through the open file: it may not be the one from
        // before the download.
        let file = files::open_regular(&path).ok()?;
        let mut bin = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, release::MAX_BINARY_BYTES), &mut bin).ok()?;
        (manifest.version == version && mandara_delta::sha256_hex(&bin).eq_ignore_ascii_case(&entry.binary.sha256)).then_some(bin)
    }

    /// `companion` from the release at `base`: the installed one when it is
    /// that release's already, else its archive for this machine, checked against the release's (signature-checked) `sums`,
    /// and the executable inside it, staged in the temp folder.
    fn fetch_companion(&mut self, c: &'static Companion, base: &str, version: &str, sums: &str) -> Result<PathBuf, String> {
        if let Some(bin) = self.companion_in_place(c, base, version, sums) {
            let path = self.tmp()?.join(c.binary);
            write_executable(&path, &bin)?;
            self.say(Level::Ok, tf("{binary} · already up to date", &[("binary", &c.binary)]));
            return Ok(path);
        }
        let names: Vec<String> = platform::release_candidates(version, &self.facts.arch, self.facts.libc, self.facts.x86_64_v3)
            .iter()
            .filter_map(|stem| stem.strip_prefix(files::BINARY))
            .flat_map(|rest| ARCHIVE_SUFFIXES.iter().map(move |suffix| format!("{}{rest}{suffix}", c.binary)))
            .collect();
        let found = names.iter().find_map(|file| self.host.fetch(&format!("{base}/{file}"), MAX_ARCHIVE_BYTES).ok().map(|bytes| (file.clone(), bytes)));
        let Some((file, archive)) = found else {
            return Err(tf("release v{version} has no {binary} for {arch} ({libc})", &[("version", &version), ("binary", &c.binary), ("arch", &self.facts.arch), ("libc", &self.facts.libc)]));
        };
        release::verify_sums(&archive, sums, &file)?;
        let bin = release::extract(&archive, &c.archive_binary())?.ok_or_else(|| tf("{file} has no {binary}", &[("file", &file), ("binary", &c.archive_binary())]))?;
        drop(archive);
        let path = self.tmp()?.join(c.binary);
        write_executable(&path, &bin)?;
        let line = tf("{binary} · {file} · SHA-256 verified", &[("binary", &c.binary), ("file", &file)]);
        self.say(Level::Ok, line);
        Ok(path)
    }

    /// A release's `SHA256SUMS`, its signature checked (releases after
    /// 0.3.3 must be signed). `Unavailable` when it can't be downloaded,
    /// `Mismatch` when the signature is missing or wrong.
    fn release_sums(&mut self, base: &str, version: &str) -> Result<String, SelfCheck> {
        let sums = self.host.fetch(&format!("{base}/{SUMS_FILE}"), MAX_JSON_BYTES).map_err(|e| SelfCheck::Unavailable(format!("{SUMS_FILE}: {e}")))?;
        let sig = match self.host.fetch(&format!("{base}/{SIG_FILE}"), MAX_JSON_BYTES) {
            Ok(sig) => Some(sig),
            Err(Fetch::NotFound) => None,
            Err(e) => return Err(SelfCheck::Unavailable(format!("{SIG_FILE}: {e}"))),
        };
        signing::checked_sums(&self.facts.release_keys, version, &sums, sig.as_deref()).map_err(SelfCheck::Mismatch)
    }

    /// `update.json`'s binary hash first; else a release tarball next to
    /// the extracted binary, checked against `SHA256SUMS`. For a signed
    /// release, both only count once the signed `SHA256SUMS` vouches for
    /// them.
    fn self_check(&mut self, bytes: &[u8], version: &str, target: &str) -> SelfCheck {
        let base = release::release_base(&self.facts.repo, version, self.facts.mirror.as_deref());
        let actual = mandara_delta::sha256_hex(bytes);
        let signed = signing::must_be_signed(version);
        let mut why = Vec::new();
        let remote_sums = match self.release_sums(&base, version) {
            Ok(sums) => Some(sums),
            Err(SelfCheck::Unavailable(e)) => {
                why.push(e);
                None
            }
            Err(other) => return other,
        };
        match self.host.fetch(&format!("{base}/{MANIFEST_FILE}"), MAX_JSON_BYTES) {
            Ok(json) => {
                let vouched = match (&remote_sums, signed) {
                    (Some(sums), true) => match release::verify_sums(&json, sums, MANIFEST_FILE) {
                        Ok(_) => true,
                        Err(e) => return SelfCheck::Mismatch(e),
                    },
                    (None, true) => {
                        why.push(format!("{MANIFEST_FILE} can't be checked without the signed {SUMS_FILE}"));
                        false
                    }
                    (_, false) => true,
                };
                if vouched {
                    match release::manifest_binary_sha(&json, version, target) {
                        Ok(Some(expected)) if expected == actual => return SelfCheck::Verified(format!("v{version}'s {}", if signed { "signed release" } else { MANIFEST_FILE })),
                        Ok(Some(expected)) => return SelfCheck::Mismatch(format!("v{version}'s {MANIFEST_FILE} publishes {expected} for {target}, this binary is {actual}")),
                        Ok(None) => why.push(format!("{MANIFEST_FILE} lists no {target} build")),
                        Err(e) => why.push(e),
                    }
                }
            }
            Err(e) => why.push(format!("{MANIFEST_FILE}: {e}")),
        }
        for archive in release::local_archives(&self.facts.exe, &self.facts.cwd, version, target) {
            let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let local = std::fs::read(archive.with_file_name(SUMS_FILE)).ok().map(|sums| (sums, std::fs::read(archive.with_file_name(SIG_FILE)).ok()));
            let sums = match local {
                Some((sums, Some(sig))) => match signing::checked_sums(&self.facts.release_keys, version, &sums, Some(&sig)) {
                    Ok(sums) => Some(sums),
                    Err(e) => return SelfCheck::Mismatch(e),
                },
                Some((sums, None)) if !signed => Some(String::from_utf8_lossy(&sums).into_owned()),
                _ => remote_sums.clone(),
            };
            let Some(sums) = sums else {
                why.push(format!("no {} {SUMS_FILE} for {name}", if signed { "signed" } else { "published" }));
                continue;
            };
            match std::fs::read(&archive) {
                Ok(data) => return release::check_against_archive(bytes, &data, &name, &sums),
                Err(e) => why.push(format!("{}: {e}", archive.display())),
            }
        }
        SelfCheck::Unavailable(why.join("; "))
    }

    /// Downloads and verifies a release. `Ok(None)`: nothing installable
    /// (already reported; the caller falls back to a source build).
    fn fetch_release(&mut self, version: Option<String>) -> Result<Option<Stage>, String> {
        self.say(Level::Step, "Fetching Mandara");
        if self.facts.mirror.is_some() && version.is_none() {
            return Err(format!("{} needs --version", release::RELEASE_BASE_ENV));
        }
        let repo = self.facts.repo.clone();
        let version = match version {
            Some(v) => v,
            None => match self.host.fetch(&release::latest_url(&repo), MAX_JSON_BYTES) {
                Ok(json) => match release::parse_latest(&json) {
                    Some(v) => v,
                    None => {
                        self.say(Level::Warn, "no release published yet");
                        return Ok(None);
                    }
                },
                Err(_) => {
                    self.say(Level::Warn, format!("couldn't reach GitHub releases for {repo}"));
                    return Ok(None);
                }
            },
        };
        let base = release::release_base(&repo, &version, self.facts.mirror.as_deref());
        let candidates = platform::release_candidates(&version, &self.facts.arch, self.facts.libc, self.facts.x86_64_v3);
        let files = candidates.iter().flat_map(|stem| ARCHIVE_SUFFIXES.iter().map(move |suffix| format!("{stem}{suffix}")));
        let found = files.into_iter().find_map(|file| {
            self.host.fetch(&format!("{base}/{file}"), MAX_ARCHIVE_BYTES).ok().map(|bytes| (file, bytes))
        });
        let Some((file, archive)) = found else {
            let (arch, libc) = (self.facts.arch.clone(), self.facts.libc);
            self.say(Level::Warn, format!("release v{version} has no build for {arch} ({libc})"));
            return Ok(None);
        };
        self.say(Level::Ok, format!("v{version} · {file}"));
        let sums = self.host.fetch(&format!("{base}/{SUMS_FILE}"), MAX_JSON_BYTES).map_err(|_| format!("couldn't download {SUMS_FILE} for v{version}"))?;
        let sig = match self.host.fetch(&format!("{base}/{SIG_FILE}"), MAX_JSON_BYTES) {
            Ok(sig) => Some(sig),
            Err(Fetch::NotFound) => None,
            Err(e) => return Err(format!("couldn't download {SIG_FILE} for v{version}: {e}")),
        };
        let sums = signing::checked_sums(&self.facts.release_keys, &version, &sums, sig.as_deref()).map_err(|e| format!("{e}; not installing it"))?;
        release::verify_sums(&archive, &sums, &file)?;
        match sig {
            Some(_) => self.say(Level::Ok, "SHA-256 verified, signed by Mandara's release key"),
            None => self.say(Level::Ok, format!("SHA-256 verified (v{version} came out before releases were signed)")),
        }
        let bin = release::extract(&archive, SHELL_BINARY)?.ok_or_else(|| format!("{file} has no {SHELL_BINARY}"))?;
        let exe = self.tmp()?.join(files::BINARY);
        write_executable(&exe, &bin)?;
        // Written out: not held while the companions download.
        drop(bin);
        let desktop = release::extract(&archive, &format!("share/{}/{}", files::APPLICATIONS_DIR, files::DESKTOP_FILE))?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|| files::DESKTOP_ENTRY.to_string());
        let icon = release::extract(&archive, &format!("share/{}/{}", files::ICON_DIR, files::ICON_FILE))?.unwrap_or_else(|| files::ICON_SVG.to_vec());
        let packs = archive_packs(&archive, &version)?;
        drop(archive);
        let mut companions = Vec::new();
        let wanted = if self.dry() { Vec::new() } else { self.wanted_companions() };
        for c in wanted {
            companions.push((c, self.fetch_companion(c, &base, &version, &sums)?));
        }
        let shell_id = registry::identity(&exe);
        Ok(Some(Stage { exe, desktop, icon, packs: (version, packs), companions, shell_id, check_companions: false }))
    }

    /// A release build from source (`cargo xtask build`). `None` in a dry run.
    fn build_source(&mut self) -> Result<Option<Stage>, String> {
        self.say(Level::Step, "Rust toolchain");
        let cargo_bin = self.facts.home.join(".cargo/bin");
        let path_env = format!("{}:{}", cargo_bin.display(), self.facts.path_var);
        let found = self.tool_version("rustc", &path_env);
        if self.dry() {
            let found = found.unwrap_or_else(|| "none".into());
            self.say(Level::Detail, format!("would ensure Rust ≥ {MIN_RUST} (found: {found}) and build from source"));
            let from = match self.checkout() {
                Some(c) => c.display().to_string(),
                None => format!("{} (clone of {})", self.source_clone_dir().display(), release::clone_url(&self.facts.repo)),
            };
            let only = if self.wanted_companions().is_empty() { " --no-companions" } else { "" };
            self.say(Level::Detail, format!("would build: cargo run --locked -p xtask -- build --no-readme{only} in {from}"));
            return Ok(None);
        }
        match found {
            Some(v) if platform::version_ge(&v, MIN_RUST) => self.say(Level::Ok, format!("rustc {v}")),
            _ if self.has("rustup") || cargo_bin.join("rustup").is_file() => {
                for args in [["update", "stable"], ["default", "stable"]] {
                    let ok = self.run(Cmd::new(&[&["rustup"][..], &args[..]].concat()).env("PATH", path_env.clone()).io(Io::Quiet)).is_some_and(|o| o.success);
                    if !ok {
                        return Err(format!("`rustup {}` failed", args.join(" ")));
                    }
                }
                let v = self.tool_version("rustc", &path_env).unwrap_or_default();
                self.say(Level::Ok, format!("updated to {v}"));
            }
            _ => {
                self.say(Level::Info, "installing rustup (https://rustup.rs) for your user");
                self.install_rustup(&path_env)?;
                let v = self.tool_version("rustc", &path_env).unwrap_or_default();
                self.say(Level::Ok, format!("rustc {v}"));
            }
        }
        let src = match self.checkout() {
            Some(c) => {
                self.say(Level::Info, format!("building the checkout {}", c.display()));
                c
            }
            None => self.fetch_source()?,
        };
        self.say(Level::Step, "Building Mandara (release)");
        self.say(Level::Detail, "first build takes a few minutes; later upgrades are incremental");
        // `xtask build`: a release build with the source fingerprint
        // embedded (`mandara --version`); --no-readme leaves README alone.
        // Companions are built only when wanted (`--no-companions` otherwise).
        let wanted = self.wanted_companions();
        let mut build = vec!["cargo", "run", "--locked", "--quiet", "-p", "xtask", "--", "build", "--no-readme"];
        if wanted.is_empty() {
            build.push("--no-companions");
        }
        let built = self.run(Cmd::new(&build).cwd(&src).env("PATH", path_env)).is_some_and(|o| o.success);
        let built_exe = src.join("target/release").join(files::BINARY);
        if !built || !built_exe.is_file() {
            return Err(format!("build failed — run: (cd {} && cargo xtask build --no-readme)", registry::shell_word(&src)));
        }
        // Copied out of the build folder before anything is read from them:
        // the version, the identity checked and the files installed are
        // then the same build's, whatever another build writes there
        // meanwhile. The copies stay on the build's own filesystem, where
        // programs run (a temporary folder may be mounted noexec).
        // Folders an interrupted install left there (no other install's:
        // each holds its own locked) go first.
        let target = built_exe.parent().and_then(Path::parent).unwrap_or(&src);
        // SAFETY: geteuid has no preconditions.
        let (copies, held) = new_copies_folder(target, unsafe { libc::geteuid() })?;
        let tmp = copies.path().to_path_buf();
        self.build_copies = Some((copies, held));
        let exe = copy_out(&built_exe, &tmp)?;
        let mut companions = Vec::new();
        for c in wanted {
            let built = built_exe.with_file_name(c.binary);
            if !built.is_file() {
                return Err(tf("the build made no {binary} — run: (cd {path} && cargo xtask build --no-readme)", &[("binary", &c.binary), ("path", &registry::shell_word(&src))]));
            }
            companions.push((c, copy_out(&built, &tmp)?));
        }
        let version = self.run(Cmd::new(&[exe.to_string_lossy().as_ref(), "--version"]).io(Io::Capture)).filter(|o| o.success).map(|o| o.stdout).unwrap_or_default();
        // `mandara <version> …`: without it the packs and the companions'
        // handshake would be checked against no version at all.
        let Some(built_version) = built_version(&version) else {
            return Err(tf("{path} didn't say its version, so nothing was installed — run: (cd {checkout} && cargo xtask build --no-readme)", &[("path", &built_exe.display()), ("checkout", &registry::shell_word(&src))]));
        };
        let fingerprint = version.split_whitespace().skip_while(|w| *w != "fingerprint").nth(1).map(|f| format!("fingerprint {f}")).unwrap_or_else(|| "built".into());
        self.say(Level::Ok, format!("target/release/mandara ({fingerprint})"));
        let packaging = src.join("packaging");
        let desktop = std::fs::read_to_string(packaging.join(files::DESKTOP_FILE)).unwrap_or_else(|_| files::DESKTOP_ENTRY.to_string());
        let icon = std::fs::read(packaging.join(files::ICON_FILE)).unwrap_or_else(|_| files::ICON_SVG.to_vec());
        // The packs, compiled from the same sources for the built version.
        let catalogs = src.join("crates/mandara-i18n/locales");
        let greeter_catalogs = src.join("crates/mandara-greeter/locales");
        let packs = Lang::ALL.into_iter().filter(|l| *l != Lang::En).map(|l| mandara_i18n::bundle::compile_files(l, &built_version, &catalogs, &greeter_catalogs).map(|bytes| (l, bytes))).collect::<Result<Vec<_>, _>>()?;
        let shell_id = registry::identity(&exe);
        Ok(Some(Stage { exe, desktop, icon, packs: (built_version, packs), companions, shell_id, check_companions: true }))
    }

    /// The second word of `<tool> --version`.
    fn tool_version(&mut self, tool: &str, path_env: &str) -> Option<String> {
        let out = self.run(Cmd::new(&[tool, "--version"]).env("PATH", path_env).io(Io::Capture))?;
        out.success.then(|| out.stdout.split_whitespace().nth(1).map(str::to_string)).flatten()
    }

    /// rustup's own installer binary (no shell script), checksum-verified.
    fn install_rustup(&mut self, path_env: &str) -> Result<(), String> {
        let url = format!("{RUSTUP_DIST}/{}/{RUSTUP_INIT}", platform::rust_triple());
        let bin = self.host.fetch(&url, MAX_RUSTUP_BYTES).map_err(|e| format!("{url}: {e}"))?;
        let sum = self.host.fetch(&format!("{url}{SHA256_SUFFIX}"), MAX_JSON_BYTES).map_err(|e| format!("{url}{SHA256_SUFFIX}: {e}"))?;
        let expected = String::from_utf8_lossy(&sum).split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
        let actual = mandara_delta::sha256_hex(&bin);
        if expected != actual {
            return Err(format!("checksum mismatch for {RUSTUP_INIT} (expected {expected}, got {actual})"));
        }
        let path = self.tmp()?.join(RUSTUP_INIT);
        write_executable(&path, &bin)?;
        let ok = self.run(Cmd::new(&[path.to_string_lossy().as_ref(), "-y", "--profile", "minimal", "--default-toolchain", "stable"]).env("PATH", path_env).io(Io::Quiet)).is_some_and(|o| o.success);
        if ok { Ok(()) } else { Err(format!("{RUSTUP_INIT} failed")) }
    }

    /// The checkout to build: the one this binary came from, else the
    /// current folder when it is one.
    fn checkout(&self) -> Option<PathBuf> {
        self.facts.exe_checkout.clone().or_else(|| files::is_checkout(&self.facts.cwd).then(|| self.facts.cwd.clone()))
    }

    fn source_clone_dir(&self) -> PathBuf {
        self.paths.data_dir.join("mandara/src")
    }

    /// Clones (or updates) the source into `~/.local/share/mandara/src`.
    fn fetch_source(&mut self) -> Result<PathBuf, String> {
        let src = self.source_clone_dir();
        self.say(Level::Step, "Fetching the source");
        let version = self.args.wanted_version();
        let s = src.to_string_lossy().into_owned();
        let steps: Vec<Vec<String>> = if src.join(".git").is_dir() {
            let update = match &version {
                Some(v) => vec!["git".into(), "-C".into(), s.clone(), "checkout".into(), "--quiet".into(), format!("v{v}")],
                None => vec!["git".into(), "-C".into(), s.clone(), "pull".into(), "--ff-only".into(), "--quiet".into()],
            };
            vec![vec!["git".into(), "-C".into(), s.clone(), "fetch".into(), "--quiet".into(), "--tags".into(), "origin".into()], update]
        } else {
            if let Some(parent) = src.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            let mut clone: Vec<String> = ["git", "clone", "--quiet", "--depth", "1"].iter().map(|a| a.to_string()).collect();
            if let Some(v) = &version {
                clone.extend(["--branch".into(), format!("v{v}")]);
            }
            clone.extend([release::clone_url(&self.facts.repo), s.clone()]);
            vec![clone]
        };
        for argv in steps {
            let shown = argv.join(" ");
            if !self.run(Cmd::from_argv(argv)).is_some_and(|o| o.success) {
                return Err(format!("`{shown}` failed"));
            }
        }
        self.say(Level::Ok, &s);
        Ok(src)
    }

    // ── Putting it in place ─────────────────────────────────────────────

    fn dry_run_summary(&mut self, exe: &Path) -> Result<(), String> {
        self.say(Level::Step, "Dry run");
        let (bin, desktop, icon) = (self.paths.binary(), self.paths.desktop_entry(), self.paths.icon());
        self.say(Level::Info, format!("would install: {}, {}, {}", bin.display(), desktop.display(), icon.display()));
        for c in self.wanted_companions() {
            let dest = self.companion_path(c);
            let line = tf("would install the {id} companion: {path} (the same version as mandara)", &[("id", &c.id), ("path", &dest.display())]);
            self.say(Level::Info, line);
        }
        let mut setup = String::new();
        if let Some(c) = &self.args.compositor {
            setup.push_str(&format!(" --compositor {c}"));
        }
        if !self.args.no_autostart {
            setup.push_str(" --autostart");
        }
        self.say(Level::Info, format!("then run: mandara setup{setup}"));
        self.say(Level::Info, "then run: mandara setup --check (and offer --fix-conflicts)");
        self.admin_helper(exe);
        self.greeter(exe);
        self.i2c();
        let bin = self.paths.binary();
        for app in Bundled::ALL {
            self.bundled(app, &bin);
        }
        self.icons(&bin);
        self.image_packages();
        Ok(())
    }

    /// Puts `stage` in place over the installed shell, which must still be
    /// `installed` (its identity when the install began).
    fn install_files(&mut self, stage: &Stage, installed: Option<&str>) -> Result<(), String> {
        // Upgrade shipped files only; plugin grants, installed plugins and
        // Studio's saved window size belong to the user.
        self.say(Level::Step, "Installing");
        let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        for d in self.paths.dirs() {
            std::fs::create_dir_all(&d).map_err(|e| err(&d, e))?;
        }
        let bin = self.paths.binary();
        // The shell and its companions change together, never while an
        // update or a companion install writes the same folder.
        let lock = registry::lock_shell(&bin, registry::LOCK_TIMEOUT).map_err(|e| lock_error(&e))?;
        // Another install stopped halfway since this one looked: undone
        // here, under the lock this install writes with. What this install
        // decided was for the files as they were, so it starts again.
        if self.undo_locked(&bin)? {
            // Companions that undo removed (that install brought them) are
            // asked for again by name: the next run has no undo to tell it.
            let flags: Vec<String> = self.undone.iter().filter(|id| !self.args.companion.iter().any(|c| c == *id)).map(|id| format!("--companion {id}")).collect();
            if !flags.is_empty() {
                return Err(tf("An install that was stopped halfway was undone first, which changed {path}; run the install again, adding {flags}", &[("path", &bin.display()), ("flags", &flags.join(" "))]));
            }
            return Err(tf("An install that was stopped halfway was undone first, which changed {path}; run the install again", &[("path", &bin.display())]));
        }
        // What to write is decided again under the lock (the rules in
        // `mandara_version::companions`).
        let companions = self.companions_under_lock(stage, &bin, installed)?;
        // All or none: a companion that can't be written leaves the shell
        // it would have replaced in place.
        let dests: Vec<PathBuf> = companions.iter().map(|(c, _)| self.companion_path(c)).collect();
        let pairs: Vec<(&Path, &Path)> = std::iter::once((stage.exe.as_path(), bin.as_path())).chain(companions.iter().zip(&dests).map(|((_, staged), dest)| (*staged, dest.as_path()))).collect();
        // The shell copied is the very file staged and checked: one its
        // path names by now (an update where it came from) isn't.
        let checked = |src: &Path, file: &std::fs::File| match &stage.shell_id {
            Some(id) if src == stage.exe && registry::identity_of(&file.metadata()?).as_ref() != Some(id) => {
                Err(std::io::Error::other(tf("{path} changed after it was checked (an update finished there), so it wasn't installed; run the install again", &[("path", &src.display())])))
            }
            _ => Ok(()),
        };
        // A built companion (beside a local build, or from a source build;
        // not from the signed release) must answer as itself for this
        // shell's version before anything is replaced: asked of the very
        // copy that would be renamed into place (or the installed file, when
        // it is the companion itself and stays). One that doesn't (an older
        // build left beside a newer `mandara`) stops the install with the
        // installed pair untouched.
        let shell_version = stage.packs.0.clone();
        let mut verify = |src: &Path, dst: &Path, file: &Path| {
            let Some(c) = stage.check_companions.then(|| companions.iter().zip(&dests).find(|(_, d)| d.as_path() == dst).map(|((c, _), _)| *c)).flatten() else { return Ok(()) };
            match self.companion_problem(c, file, &shell_version) {
                None => Ok(()),
                // With one installed (kept at the shell's version, so asked
                // for), removing it is the other way on.
                Some(problem) => {
                    let remove = self.removal_command(c);
                    let args: &[(&str, &dyn std::fmt::Display)] = &[("path", &src.display()), ("title", &mandara_i18n::tr(c.title)), ("version", &shell_version), ("problem", &problem), ("package", &c.package), ("command", &remove.as_deref().unwrap_or_default())];
                    Err(std::io::Error::other(if remove.is_some() {
                        tf("{path} doesn't answer as the {title} of Mandara {version} ({problem}), so nothing was changed; build it again with `cargo build --release -p {package}` (or `cargo xtask build`), or first remove the installed one with `{command}`", args)
                    } else {
                        tf("{path} doesn't answer as the {title} of Mandara {version} ({problem}), so nothing was changed; build it again with `cargo build --release -p {package}` (or `cargo xtask build`)", args)
                    }))
                }
            }
        };
        files::install_verified(&pairs, &checked, &mut verify).map_err(|e| install_error(&e))?;
        // Checked, and reported, before the lock is released: bounded, so a
        // binary that hangs can't hold the folder's lock.
        let version = self.run(Cmd::new(&[bin.to_string_lossy().as_ref(), "--version"]).io(Io::Capture).bounded(COMPANION_INFO_TIMEOUT, COMPANION_INFO_BYTES)).filter(|o| o.success).and_then(|o| o.stdout.lines().next().map(|l| l.split_once(' ').map_or(l, |(_, v)| v).to_string())).unwrap_or_else(|| "installed".into());
        self.say(Level::Ok, format!("{} ({version})", bin.display()));
        // Each companion must answer as itself, for this version, once in
        // place too.
        for (c, dest) in companions.iter().map(|(c, _)| *c).zip(dests) {
            let title = mandara_i18n::tr(c.title);
            match self.companion_problem(c, &dest, &shell_version) {
                None => self.say(Level::Ok, tf("{path} (companion: {title})", &[("path", &dest.display()), ("title", &title)])),
                Some(why) => self.say(Level::Warn, tf("The {title} at {path} isn't ready ({problem}); reinstall it with `{command}`", &[("title", &title), ("path", &dest.display()), ("problem", &why), ("command", &registry::install_command(&bin, c.id))])),
            }
        }
        drop(lock);
        // Language packs: checked (version and language in the header)
        // and written atomically; anything missing downloads on first use.
        let (pack_version, stage_packs) = &stage.packs;
        if !stage_packs.is_empty() {
            let dir = self.paths.data_dir.join(packs::DIR).join(pack_version);
            let copied = stage_packs.iter().filter(|(lang, bytes)| packs::install(*lang, pack_version, bytes, &dir).map_err(|e| self.say(Level::Warn, format!("{} language pack: {e}", lang.code()))).is_ok()).count();
            self.say(Level::Ok, format!("{copied} language packs in {}", dir.display()));
        }
        let desktop = self.paths.desktop_entry();
        std::fs::write(&desktop, files::desktop_entry(&stage.desktop, &bin)).map_err(|e| err(&desktop, e))?;
        // The icon is cosmetic: a failure here never stops the install.
        let _ = std::fs::write(self.paths.icon(), &stage.icon);
        self.say(Level::Ok, "Mandara Studio desktop entry");
        let bin_dir = self.paths.bin_dir.clone();
        if std::env::split_paths(&self.facts.path_var).any(|p| p == bin_dir) {
            if !self.dry() {
                self.update_path_profiles(&bin_dir, true);
            }
        } else {
            self.say(Level::Warn, format!("{} is not on your PATH", bin_dir.display()));
            if self.ask(&format!("Add {} to your PATH in your shell profiles?", bin_dir.display()), true) && !self.dry() {
                self.update_path_profiles(&bin_dir, false);
            } else {
                self.say(Level::Detail, format!("add it yourself: {}", path_hint(&bin_dir)));
            }
        }
        Ok(())
    }

    /// Undoes an install that was stopped between switching the shell and
    /// its companions ([`files::undo_interrupted`]), and says which files it
    /// put back. Whether there is one is decided with the shell locked, and
    /// so is keeping the running binary for "this binary" installs (`this`,
    /// [`Self::keep_this`]) before that undo: no install stopped meanwhile
    /// slips between the two. A dry run only says it would, and locks
    /// nothing.
    fn undo_interrupted(&mut self, this: bool) -> Result<(), String> {
        let bin = self.paths.binary();
        if self.dry() {
            if files::interrupted(&bin) {
                self.say(Level::Detail, t("would undo an install that was stopped halfway"));
            }
            return Ok(());
        }
        // A folder that isn't there holds no journal (and can't be locked).
        if !self.paths.bin_dir.is_dir() {
            return Ok(());
        }
        let lock = registry::lock_shell(&bin, registry::LOCK_TIMEOUT).map_err(|e| lock_error(&e))?;
        if this && files::interrupted(&bin) {
            self.keep_this()?;
        }
        self.undo_locked(&bin)?;
        drop(lock);
        Ok(())
    }

    /// Copies the running binary into the temporary folder when an
    /// install stopped halfway is about to be undone in the folder it runs
    /// from: undoing it may remove that file (a fresh install it was part
    /// of) or put an older one at its path (an upgrade). The copy is of the
    /// running binary itself (its identity checked on the open file, which
    /// is what is copied), and it is what gets checked and installed. When
    /// the path no longer holds the running binary and there is no other
    /// way to name it, nothing is changed and you are told to run the
    /// install from the release or build you want. A local build's
    /// companions beside it are copied too, as they are now: the undo may
    /// put older ones back in their place, and the ones that came with
    /// this binary are what it installs. Call with the shell locked, with
    /// an install stopped halfway there.
    fn keep_this(&mut self) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt as _;
        if self.dry() || self.kept.is_some() {
            return Ok(());
        }
        let folder = |p: &Path| p.parent().and_then(|d| std::fs::canonicalize(d).ok());
        if folder(&self.facts.exe).is_none() || folder(&self.facts.exe) != std::fs::canonicalize(&self.paths.bin_dir).ok() {
            return Ok(());
        }
        let exe = self.facts.exe.clone();
        let refused = || tf("{path} isn't the binary this installer was started from any more, and an install stopped halfway there must be undone first; run the install from the release or build you want installed (`mandara install --latest`, or `target/release/mandara install`)", &[("path", &exe.display())]);
        let running = self.facts.exe_identity.clone().ok_or_else(refused)?;
        // The path, while it is still the running binary; on Linux the
        // running image itself otherwise; or the copy the stopped install
        // kept of it (the file it replaced).
        let mut images = vec![exe.clone()];
        if cfg!(target_os = "linux") {
            images.push(PathBuf::from("/proc/self/exe"));
        }
        images.extend(files::kept_copies(&self.paths.binary()));
        let mut source = images.iter().filter_map(|p| files::open_regular(p).ok()).find(|f| f.metadata().ok().as_ref().and_then(registry::identity_of).as_ref() == Some(&running)).ok_or_else(refused)?;
        let tmp = self.tmp()?;
        let copy = |source: &mut std::fs::File, path: &Path| {
            (|| {
                let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
                std::io::copy(source, &mut out)?;
                out.set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE))?;
                out.sync_all()
            })()
            .map_err(|e| format!("{}: {e}", path.display()))
        };
        let path = tmp.join(files::BINARY);
        copy(&mut source, &path)?;
        let mut companions = Vec::new();
        if self.facts.exe_checkout.is_some() || !self.facts.fingerprinted {
            for c in registry::ALL {
                let Ok(mut file) = files::open_regular(&exe.with_file_name(c.binary)) else { continue };
                let kept = tmp.join(c.binary);
                copy(&mut file, &kept)?;
                companions.push((c.id, kept));
            }
        }
        self.say(Level::Detail, tf("An install stopped halfway is undone first, which may change {path}: a copy of this binary is installed instead", &[("path", &exe.display())]));
        self.kept = Some(Kept { identity: registry::identity(&path), path, companions });
        Ok(())
    }

    /// [`Self::undo_interrupted`] for a caller holding the shell's lock
    /// (never in a dry run); `true` when it changed any file.
    fn undo_locked(&mut self, bin: &Path) -> Result<bool, String> {
        if !files::interrupted(bin) {
            return Ok(false);
        }
        let undo = files::undo_interrupted(bin).map_err(|e| tf("An install that was stopped halfway couldn't be undone ({error}); nothing else was changed", &[("error", &e)]))?;
        // The companions it removed stay wanted (that install brought
        // them): removed by the undo, not by you.
        let undone: Vec<&'static str> = registry::ALL
            .iter()
            .filter(|c| {
                let path = self.companion_path(c);
                undo.restored.contains(&path) && path.symlink_metadata().is_err()
            })
            .map(|c| c.id)
            .collect();
        for id in undone {
            if !self.undone.contains(&id) {
                self.undone.push(id);
            }
        }
        if !undo.restored.is_empty() {
            let paths: Vec<String> = undo.restored.iter().map(|p| p.display().to_string()).collect();
            self.say(Level::Warn, tf("An install that was stopped halfway was undone, so Mandara and its companions match again: {paths}", &[("paths", &paths.join(", "))]));
        }
        // Not undone: the files stay as that install left them, and why is
        // said (this install or uninstall goes on from there).
        for n in &undo.not_restored {
            let (path, kept) = (n.dst.display(), n.kept.display());
            self.say(
                Level::Warn,
                if n.replaced {
                    tf("An install that was stopped halfway couldn't be undone: something else is at {kept}, where the file {path} replaced was kept, so {path} stays as that install left it and {kept} is left alone", &[("path", &path), ("kept", &kept)])
                } else {
                    tf("An install that was stopped halfway couldn't be undone: the file {path} replaced is no longer kept at {kept}, so {path} stays as that install left it", &[("path", &path), ("kept", &kept)])
                },
            );
        }
        Ok(!undo.restored.is_empty())
    }

    /// The companions to write with the shell, decided with the shell's
    /// locks held (`lock`), each with its staged executable:
    ///
    /// - the installed shell must still be `installed`, the one in place
    ///   when the install began (a slower install never writes an older
    ///   release over what an update just installed);
    /// - when the installed shell is kept (the stage is that file itself),
    ///   it must still be the shell the companions were staged for;
    /// - a staged companion that was only kept in step (not asked for, nor
    ///   removed by this run's undo, [`Self::undone`]) and was removed since
    ///   stays removed;
    /// - a companion installed since, which wasn't staged, would stay on an
    ///   older version beside the new shell: nothing is changed.
    fn companions_under_lock<'s>(&mut self, stage: &'s Stage, bin: &Path, installed: Option<&str>) -> Result<Vec<(&'static Companion, &'s Path)>, String> {
        let shell_kept = files::same_file(&stage.exe, bin);
        let now = registry::identity(bin);
        if now.as_deref() != installed || (shell_kept && now != stage.shell_id) {
            return Err(tf("{path} was replaced while this install ran (an update or another install finished first); nothing was changed, so run the install again", &[("path", &bin.display())]));
        }
        let mut out = Vec::new();
        for c in registry::ALL.iter().copied() {
            let path = self.companion_path(c);
            let present = path.is_file();
            let asked = self.args.companion.iter().any(|id| id == c.id) || self.undone.contains(&c.id);
            let title = mandara_i18n::tr(c.title);
            match stage.companions.iter().find(|(s, _)| s.id == c.id) {
                Some((_, staged)) if asked || present => out.push((c, staged.as_path())),
                Some(_) => self.say(Level::Info, tf("The {title} was removed while this install ran, so it stays removed", &[("title", &title)])),
                None if present && !shell_kept => {
                    return Err(tf("The {title} at {path} was installed while this install ran; nothing was changed, so run the install again", &[("title", &title), ("path", &path.display())]));
                }
                None => {}
            }
        }
        // A shell that is a link into another folder runs from there, and
        // looks for its companions there: none are written beside a link
        // the install keeps (the shell staged is that file itself). One the
        // switch replaces with the new shell is no obstacle: that shell
        // then runs from this folder and finds them here.
        if !out.is_empty()
            && shell_kept
            && let Some(target) = link_elsewhere(bin)
        {
            return Err(tf("{path} is a link to {target}, which looks for its companions beside itself: install with that prefix, or replace the link with Mandara itself; nothing was changed", &[("path", &bin.display()), ("target", &target.display())]));
        }
        Ok(out)
    }

    /// What is wrong with the companion `c` installed at `path`, asked
    /// with its handshake (bounded), in the user's language; `None` when it
    /// answers as itself for `shell_version`.
    fn companion_problem(&mut self, c: &Companion, path: &Path, shell_version: &str) -> Option<String> {
        let flag = registry::INFO_FLAG;
        let o = match self.host.run(&Cmd::new(&[path.to_string_lossy().as_ref(), flag]).io(Io::Capture).bounded(COMPANION_INFO_TIMEOUT, COMPANION_INFO_BYTES)) {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Some(tf("it didn't answer {flag} within {seconds} s", &[("flag", &flag), ("seconds", &COMPANION_INFO_TIMEOUT.as_secs())])),
            Err(e) => return Some(tf("it couldn't be started ({error})", &[("error", &e)])),
        };
        if !o.success {
            return Some(match o.code {
                Some(code) => tf("{flag} failed with exit status {code}", &[("flag", &flag), ("code", &code)]),
                None => tf("{flag} was stopped before it answered", &[("flag", &flag)]),
            });
        }
        if o.truncated {
            return Some(t("its answer is too long").to_string());
        }
        match registry::handshake(c, o.stdout.as_bytes(), shell_version) {
            Handshake::Ready { current: true, .. } => None,
            Handshake::Ready { version, current: false } => Some(tf("it is version {version}, not {shell}", &[("version", &version), ("shell", &shell_version)])),
            Handshake::Incompatible { version, protocol } => Some(tf("it is version {version} with protocol {protocol}, which this Mandara doesn't speak", &[("version", &version), ("protocol", &protocol)])),
            Handshake::Foreign { id } => Some(tf("it is the {id} companion", &[("id", &id)])),
            Handshake::Invalid(Malformed::NotJson(error)) => Some(tf("its answer isn't JSON ({error})", &[("error", &error)])),
            Handshake::Invalid(Malformed::Fields(got)) => Some(tf("its answer has no id, version and protocol: {got}", &[("got", &got)])),
        }
    }

    fn update_path_profiles(&mut self, bin_dir: &Path, marked_only: bool) {
        let result = if marked_only { path::reconcile(&self.facts.home, bin_dir) } else { add_to_path(&self.facts.home, bin_dir) };
        match result {
            Ok(files) if files.is_empty() => {}
            Ok(files) => {
                let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                self.say(Level::Ok, format!("on your PATH in new terminals ({})", names.join(", ")));
            }
            Err(e) => self.say(Level::Warn, mandara_i18n::tf("Could not update PATH: {error}. Add {line} to your shell profile.", &[("error", &e), ("line", &path_hint(bin_dir))])),
        }
    }

    // ── Interactive setup ───────────────────────────────────────────────

    /// The arrow-key setup screen: which compositor to integrate with, and
    /// the autostart and login-screen questions the steps below would
    /// otherwise ask one by one. A choice already given on the command line
    /// is not offered. False when the user cancelled, before anything ran.
    fn preflight(&mut self) -> Result<bool, String> {
        if self.args.yes || self.dry() || !self.host.interactive() {
            return Ok(true);
        }
        // The installed compositor only puts the picker's cursor where the
        // user probably wants it; it is not a choice. Leaving `--compositor`
        // unset keeps `setup` detecting the compositor that is running (a
        // machine can have several installed).
        let suggested = self.args.compositor.clone().or_else(|| installed_compositor(&*self.host));
        let mut compositor: Option<String> = self.args.compositor.clone();
        let mut autostart = !self.args.no_autostart;
        let mut greeter = !self.args.no_greeter;
        let mut bundled = Bundled::ALL.map(|app| self.bundled_offered(app) && self.bundled_wanted(app));
        let mut icons = !self.args.no_icons;
        loop {
            let (mut rows, mut choices) = (Vec::new(), Vec::new());
            if self.args.compositor.is_none() {
                rows.push(Row::new(t("Compositor"), compositor_label(&*self.host, compositor.as_deref())));
                choices.push(Choice::Compositor);
            }
            if !self.args.no_autostart {
                rows.push(Row::new(t("Start with your compositor"), yes_no(autostart)));
                choices.push(Choice::Autostart);
            }
            if !self.args.no_greeter {
                rows.push(Row::new(t("Login screen"), if greeter { "Mandara Login" } else { t("keep yours") }));
                choices.push(Choice::Greeter);
            }
            for (app, wanted) in Bundled::ALL.into_iter().zip(bundled) {
                if self.bundled_offered(app) {
                    rows.push(Row::new(format!("{} ({})", app.role(), app.name()), yes_no(wanted)));
                    choices.push(Choice::Bundled(app));
                }
            }
            if !self.args.no_icons {
                rows.push(Row::new(t("Icons (Colloid)"), yes_no(icons)));
                choices.push(Choice::Icons);
            }
            let install = choices.len();
            rows.push(Row::new(t("Install"), ""));
            choices.push(Choice::Install);
            if install == 0 {
                break;
            }
            let Some(picked) = self.host.select(t("Setup"), &rows, install) else { return Ok(false) };
            match choices[picked] {
                Choice::Compositor => {
                    let (names, list, default) = compositor_rows(&*self.host, compositor.as_deref().or(suggested.as_deref()));
                    let Some(i) = self.host.select(t("Compositor"), &list, default) else { return Ok(false) };
                    compositor = Some(names[i].to_string());
                }
                Choice::Autostart => autostart = !autostart,
                Choice::Greeter => greeter = !greeter,
                Choice::Bundled(app) => bundled[app as usize] = !bundled[app as usize],
                Choice::Icons => icons = !icons,
                Choice::Install => break,
            }
        }
        // `offer_compositor` installs it when it is missing, and `compositor`
        // integrates with it.
        if self.args.compositor.is_none() {
            self.args.compositor = compositor;
        }
        self.setup = Some(SetupChoices { autostart, greeter, skwir: bundled[Bundled::Skwir as usize], playhead: bundled[Bundled::Playhead as usize], con: bundled[Bundled::Con as usize], icons });
        Ok(true)
    }

    /// `mandara setup` (one include line, generated drop-in, autostart),
    /// then the conflict check and an offer to retire what it found.
    fn compositor(&mut self) {
        self.say(Level::Step, "Compositor integration");
        let bin = self.paths.binary().to_string_lossy().into_owned();
        let with_compositor = |mut argv: Vec<String>, c: &Option<String>| {
            if let Some(c) = c {
                argv.extend(["--compositor".into(), c.clone()]);
            }
            argv
        };
        let compositor = self.args.compositor.clone();
        let mut setup = with_compositor(vec![bin.clone(), "setup".into()], &compositor);
        let autostart = self.setup.map_or_else(|| !self.args.no_autostart && self.ask("Start Mandara automatically with your compositor?", true), |s| s.autostart);
        if autostart {
            setup.push("--autostart".into());
        }
        let session_hint = self.plasma_session_hint();
        match self.run(Cmd::from_argv(setup).env(SETUP_LOG.0, SETUP_LOG.1).io(Io::Capture)) {
            Some(out) => {
                for line in out.stdout.lines().chain(out.stderr.lines()) {
                    // Setup for KWin explains the missing session itself.
                    if session_hint.as_deref() == Some(line.trim()) {
                        continue;
                    }
                    self.say(Level::Info, line);
                }
                if !out.success {
                    self.say(Level::Warn, "compositor setup failed; run `mandara setup` later");
                }
            }
            None => self.say(Level::Warn, "compositor setup failed; run `mandara setup` later"),
        }
        // KWin without Plasma's session never shows at login, whichever
        // compositor this install is for.
        if let Some(hint) = session_hint {
            self.say(Level::Warn, hint);
        }
        // Leftovers that fight Mandara: an old launcher or wallpaper picker
        // on its keys, another bar, notification or wallpaper daemon.
        // Retiring comments those lines out (marked, every file backed up),
        // validates with the compositor and rolls back if it objects.
        let check = with_compositor(vec![bin.clone(), "setup".into(), "--check".into()], &compositor);
        let checked = self.run(Cmd::from_argv(check).env(SETUP_LOG.0, SETUP_LOG.1).io(Io::Capture));
        if checked.as_ref().is_none_or(|o| o.success) {
            return;
        }
        if checked.as_ref().and_then(|o| o.code) == Some(SETUP_AVAILABILITY) {
            let details = checked.as_ref().map_or("", |o| o.stdout.trim());
            self.say(Level::Warn, if details.is_empty() { t("Check failed") } else { details });
            return;
        }
        if let Some(output) = &checked {
            for line in output.stdout.lines().chain(output.stderr.lines()).filter(|line| !line.trim().is_empty()) {
                self.say(Level::Info, line);
            }
        }
        if checked.as_ref().and_then(|o| o.code) == Some(SETUP_PREREQUISITE) {
            self.say(Level::Warn, t("Install libxkbcommon before checking or changing compositor shortcuts."));
            return;
        }
        // No conflicts, but the compositor itself reports errors in the
        // config: the Config doctor explains them and offers fixes.
        if checked.as_ref().and_then(|o| o.code) == Some(SETUP_CONFIG_ERRORS) {
            self.say(Level::Warn, "your compositor reports errors in its config: run `mandara setup --check` to see them, or open Studio → Compositor → Config doctor");
            return;
        }
        if checked.as_ref().and_then(|o| o.code) != Some(SETUP_CONFLICTS) {
            self.say(Level::Warn, "compositor setup failed; run `mandara setup` later");
            return;
        }
        if self.ask("Retire the conflicts listed above (backed up, reversible with `mandara setup --restore latest`)?", true) {
            let fix = with_compositor(vec![bin, "setup".into(), "--fix-conflicts".into()], &compositor);
            if let Some(out) = self.run(Cmd::from_argv(fix).env(SETUP_LOG.0, SETUP_LOG.1).io(Io::Capture)) {
                for line in out.stdout.lines().chain(out.stderr.lines()).filter(|l| FIX_CONFLICT_WORDS.iter().any(|w| l.contains(w))) {
                    self.say(Level::Info, line.trim());
                }
            }
        } else {
            self.say(Level::Info, "kept — Mandara skips its binds on those keys; run `mandara setup --fix-conflicts` any time");
        }
    }

    /// What to say when KWin is installed without Plasma's login session
    /// ([`crate::plasma`]), looking in the system's session folders.
    fn plasma_session_hint(&self) -> Option<String> {
        let roots = crate::plasma::data_roots(self.facts.xdg_data_dirs.as_deref());
        crate::plasma::missing_session_hint(self.facts.family, &self.facts.os, |p| self.has(p), || crate::plasma::has_session(&self.facts.root, &roots))
    }

    /// Mandara Login becomes the login screen unless --no-greeter: greetd +
    /// cage come from the distribution (not with --no-deps), then
    /// `mandara greeter use mandara --apply` rewrites only greetd's
    /// `[default_session]` command and moves display-manager.service, with a
    /// timestamped backup. Nothing is started or stopped; it shows at the
    /// next boot. `exe` is the binary the probe and the root commands use.
    fn greeter(&mut self, exe: &Path) {
        let wanted = self.setup.map_or(!self.args.no_greeter, |s| s.greeter);
        if !wanted {
            let line = if self.args.no_greeter { "login screen unchanged (--no-greeter); switch any time in Studio → Login & Lock Screens → Login → Login manager" } else { t("Login screen kept; switch any time in Studio → Login & Lock Screens → Login → Login manager.") };
            self.say(Level::Detail, line);
            return;
        }
        // greetd's config is generated by NixOS: the module sets it up.
        if self.facts.family == Family::NixOS {
            self.say(Level::Detail, "login screen: on NixOS, set programs.mandara.greeter.enable = true; and rebuild");
            return;
        }
        // Mandara Login's copy lives in /usr/local, which SteamOS replaces.
        if !self.image_keeps_root_files() {
            return;
        }
        self.say(Level::Step, "Login screen");
        let exe_s = exe.to_string_lossy().into_owned();
        let use_mandara = |exe: &str| Cmd::new(&[exe, "greeter", "use", "mandara", "--apply"]);
        let hint = self.root_hint(&["mandara", "greeter", "use", "mandara", "--apply"]);
        if self.probe.active() {
            if self.probe.outdated(exe) {
                // A refresh only: it never switches display managers or
                // rewrites the login compositor's existing config.
                let refresh = Cmd::new(&[exe_s.as_str(), "greeter", "use", "mandara", "--apply", "--refresh-only"]);
                // The command to run by hand refreshes the same way.
                let hint = self.root_hint(&["mandara", "greeter", "use", "mandara", "--apply", "--refresh-only"]);
                if self.dry() {
                    self.as_root(refresh.io(Io::Quiet));
                } else {
                    match self.root_output(refresh.io(Io::Quiet)) {
                        Some(out) if out.success => {
                            self.say(Level::Ok, "Mandara Login updated");
                            self.say(Level::Detail, "the console stays blank in the login screen's colour from boot to desktop");
                        }
                        Some(out) if out.code == Some(LOGIN_REFRESH_SKIPPED) => self.say(Level::Info, "another login screen was chosen meanwhile; Mandara Login left as it is"),
                        _ => self.say(Level::Warn, format!("could not update Mandara Login; run: {hint}")),
                    }
                }
            } else {
                self.say(Level::Ok, "Mandara Login is your login screen");
                self.say(Level::Detail, t("Choose matching login and lock designs in Studio."));
            }
            self.freebsd_greeter_power(exe);
            self.keyring_unlock(exe);
            return;
        }
        // The setup screen has already asked; only runs without it ask here.
        if self.setup.is_none() && !self.ask("Use Mandara Login as your login screen?", true) {
            self.say(Level::Info, "kept your login screen; switch any time in Studio → Login & Lock Screens → Login → Login manager");
            return;
        }
        let missing: Vec<&str> = LOGIN_PROGRAMS.iter().copied().filter(|p| !self.has(p)).collect();
        // greetd isn't packaged for FreeBSD yet: it is built by hand.
        if self.facts.family == Family::FreeBSD && missing.contains(&"greetd") {
            self.say(Level::Warn, format!("greetd isn't packaged for FreeBSD yet: build and install it as {FREEBSD_GREETD_DOC} shows, then run: {hint}"));
            return;
        }
        let installing = !missing.is_empty();
        // An image-based system gets greetd and cage with its next image;
        // the switch needs them, so it waits for the reboot.
        if installing && !self.args.no_deps && let Some(image) = self.facts.image {
            self.image_login(image, &missing);
            return;
        }
        if installing {
            let pkgs = packages::for_family(self.facts.family).map(|s| s.greeter).unwrap_or_default();
            if self.args.no_deps {
                self.say(Level::Warn, format!("missing: {} (--no-deps): install them, then run: {hint}", missing.join(" ")));
                return;
            }
            let Some(pm) = self.package_manager().filter(|_| !pkgs.is_empty()) else {
                self.say(Level::Warn, format!("install greetd and cage with your package manager, then run: {hint}"));
                return;
            };
            if !self.as_root(Cmd::from_argv(pm.install_argv(pkgs))) {
                self.say(Level::Warn, format!("could not install greetd + cage; login screen unchanged (run `{hint}` later)"));
                return;
            }
            if !self.dry() {
                self.say(Level::Ok, "greetd + cage");
            }
        }
        if self.dry() {
            let plan = self.probe.switch_plan(exe, installing);
            for line in plan.lines() {
                self.say(Level::Info, line);
            }
            let bin = self.paths.binary().to_string_lossy().into_owned();
            self.as_root(use_mandara(&bin));
            self.freebsd_greeter_power(exe);
            self.keyring_unlock(exe);
            return;
        }
        if self.as_root(use_mandara(&exe_s)) {
            self.say(Level::Ok, "Mandara Login is your login screen from the next boot (undo: sudo mandara greeter restore latest --apply)");
            self.freebsd_greeter_power(exe);
            self.keyring_unlock(exe);
        } else {
            self.say(Level::Warn, "the login screen was not changed; see above, or switch later in Studio → Login & Lock Screens → Login → Login manager");
        }
    }

    /// FreeBSD: the login screen's power buttons go through ConsoleKit2,
    /// which Mandara's polkit rule (`greeter power-rule`, a drop-in file,
    /// backed up) allows greetd's user alone. The same run takes that user
    /// out of `operator`, where v0.24 and v0.25 put it. Nothing runs when
    /// the rule is in place already.
    fn freebsd_greeter_power(&mut self, exe: &Path) {
        if self.facts.family != Family::FreeBSD {
            return;
        }
        let hint = self.root_hint(&["mandara", "greeter", "power-rule", "--apply"]);
        let plan = match self.probe.power_rule_plan() {
            Ok(Some(plan)) => plan,
            Ok(None) => return,
            Err(e) => {
                self.say(Level::Warn, format!("the login screen's power buttons aren't set up: {e} Then run: {hint}"));
                return;
            }
        };
        if self.dry() {
            for line in plan.lines() {
                self.say(Level::Info, line);
            }
            let bin = self.paths.binary().to_string_lossy().into_owned();
            self.as_root(Cmd::new(&[bin.as_str(), "greeter", "power-rule", "--apply"]));
            return;
        }
        let exe_s = exe.to_string_lossy().into_owned();
        match self.root_output(Cmd::new(&[exe_s.as_str(), "greeter", "power-rule", "--apply"]).io(Io::Capture)) {
            Some(out) if out.success => {
                for line in out.stdout.lines().map(str::trim) {
                    if let Some(done) = line.strip_prefix("✓ ") {
                        self.say(Level::Ok, done);
                    } else if let Some(warning) = line.strip_prefix("warning: ") {
                        self.say(Level::Warn, warning);
                    }
                }
            }
            _ => self.say(Level::Warn, format!("the login screen's power buttons weren't set up; run: {hint}")),
        }
    }

    /// GNOME Keyring / KWallet open with the login password: their PAM
    /// lines go into greetd's PAM file (marked, backed up). Offered only
    /// when a module is installed and the lines are missing.
    fn keyring_unlock(&mut self, exe: &Path) {
        let Some(plan) = self.probe.keyring_plan() else { return };
        let exe_s = exe.to_string_lossy().into_owned();
        let hint = self.root_hint(&["mandara", "greeter", "keyring-unlock", "--apply"]);
        if self.dry() {
            for line in plan.lines() {
                self.say(Level::Info, line);
            }
            let bin = self.paths.binary().to_string_lossy().into_owned();
            self.as_root(Cmd::new(&[bin.as_str(), "greeter", "keyring-unlock", "--apply"]));
            return;
        }
        if !self.ask("Unlock GNOME Keyring / KWallet with your login password?", true) {
            self.say(Level::Info, format!("skipped; set it up any time: {hint}"));
            return;
        }
        if self.as_root(Cmd::new(&[exe_s.as_str(), "greeter", "keyring-unlock", "--apply"]).io(Io::Quiet)) {
            self.say(Level::Ok, "keyrings unlock when you log in with your password (undo: sudo mandara greeter keyring-unlock --remove)");
        } else {
            self.say(Level::Warn, format!("keyrings were not set up; run: {hint}"));
        }
    }

    /// Studio's administrator actions (login screen, keyring unlock) run as
    /// root only through a root-owned copy of Mandara, never the copy in
    /// your home, which your account (or malware in it) can change. This
    /// installs that copy from the binary just checked against its release.
    fn admin_helper(&mut self, exe: &Path) {
        // NixOS installs nothing as root from here; a `mandara` from the Nix
        // store is root-owned already, and Studio uses that.
        if self.facts.family == Family::NixOS {
            self.say(Level::Detail, "admin helper: on NixOS, install mandara through your configuration; Studio runs that root-owned copy for administrator actions");
            return;
        }
        if !self.image_keeps_root_files() {
            return;
        }
        let exe_s = exe.to_string_lossy().into_owned();
        // FreeBSD's `install` has no GNU `-D` (create the folders on the
        // way) and its root group is `wheel`: the folder is made first.
        let freebsd = self.facts.family == Family::FreeBSD;
        let group = if freebsd { FREEBSD_ROOT_GROUP } else { "root" };
        let dir = ["install", "-d", "-o", "root", "-g", group, "-m", "0755", ADMIN_DIR];
        let argv: Vec<&str> = if freebsd { vec!["install", "-o", "root", "-g", group, "-m", "0755", exe_s.as_str(), ADMIN_EXE] } else { vec!["install", "-D", "-o", "root", "-g", group, "-m", "0755", exe_s.as_str(), ADMIN_EXE] };
        if self.dry() {
            if freebsd {
                self.as_root(Cmd::new(&dir));
            }
            self.as_root(Cmd::new(&argv));
            return;
        }
        self.say(Level::Step, "Admin helper");
        if !self.ask("Install Mandara's admin helper (a copy only root can change, used when Studio needs administrator rights)?", true) {
            self.say(Level::Info, "skipped; Studio installs it the first time it needs administrator rights");
            return;
        }
        let made_dir = !freebsd || self.as_root(Cmd::new(&dir).io(Io::Quiet));
        if made_dir && self.as_root(Cmd::new(&argv).io(Io::Quiet)) {
            self.say(Level::Ok, format!("admin helper: {ADMIN_EXE}"));
        } else {
            let hint = if freebsd { format!("{} && {}", self.root_hint(&dir), self.root_hint(&argv)) } else { self.root_hint(&argv) };
            self.say(Level::Warn, format!("admin helper not installed; run: {hint}"));
        }
    }

    /// `mandara lock` uses the `login` PAM service unless its own exists.
    fn lock_hint(&mut self) {
        // On NixOS `programs.mandara.enable` declares the PAM service.
        if self.facts.family != Family::NixOS && !self.facts.sys(LOCK_PAM).exists() {
            // `/etc/pam.d` always exists on FreeBSD, whose `install` has
            // no `-D`.
            let install: &[&str] = if self.facts.family == Family::FreeBSD { &["install", "-m", "644"] } else { &["install", "-Dm644"] };
            let hint = self.root_hint(&[install, &["share/pam.d/mandara-lock", LOCK_PAM]].concat());
            self.say(Level::Detail, format!("Lock screen: `mandara lock` (preview: `mandara lock --demo`). Optional dedicated PAM service, from the release tarball: {hint}"));
        }
    }

    /// Studio → Displays talks DDC/CI over `/dev/i2c-*`: it needs the
    /// i2c-dev module and, on most distributions, the i2c group.
    fn i2c(&mut self) {
        // FreeBSD's DDC/CI path (iic(4)) isn't wired up: Studio shows
        // external monitor brightness locked there.
        if self.facts.family == Family::FreeBSD {
            self.say(Level::Detail, "External monitor brightness (DDC/CI) isn't available on FreeBSD yet; built-in screens use backlight(8).");
            return;
        }
        let external = std::fs::read_dir(self.facts.sys("/sys/class/drm")).into_iter().flatten().flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("card") && (n.contains("-DP-") || n.contains("-HDMI-"))
        });
        if !external {
            return;
        }
        let devices = std::fs::read_dir(self.facts.sys("/dev")).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("i2c-"));
        let etc_groups = std::fs::read_to_string(self.facts.sys("/etc/group")).unwrap_or_default();
        // Image-based systems (Fedora Atomic) keep their packages' system
        // groups in /usr/lib/group, which `usermod` doesn't change.
        let image_groups = std::fs::read_to_string(self.facts.sys(IMAGE_GROUP)).unwrap_or_default();
        let groups = format!("{etc_groups}{}{image_groups}", if etc_groups.is_empty() || etc_groups.ends_with('\n') { "" } else { "\n" });
        let passwd = std::fs::read_to_string(self.facts.sys("/etc/passwd")).unwrap_or_default();
        let group = device_group(&self.facts.sys("/dev/i2c-0"), &groups).unwrap_or_else(|| I2C_DEFAULT_GROUP.to_string());
        let user = self.facts.user.clone();
        let member = user_in_group(&user, &group, &groups, &passwd);
        let module_path = self.facts.sys(I2C_MODULES_LOAD);
        let module_config = match std::fs::read_to_string(&module_path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                self.say(Level::Warn, format!("{}: {error}", module_path.display()));
                return;
            }
        };
        let persistent = module_config.lines().any(|line| line.trim() == I2C_MODULE);
        if devices && member && persistent {
            return;
        }
        if !self.ask(&format!("Allow Mandara to set external monitor brightness (load {I2C_MODULE} at boot, add {user} to the {group} group)?"), false) {
            let hint = format!("{} && {} (then log in again)", self.root_hint(&["modprobe", I2C_MODULE]), self.root_hint(&["usermod", "-aG", I2C_DEFAULT_GROUP, "$USER"]));
            self.say(Level::Detail, format!("External monitor brightness later: {hint}"));
            return;
        }
        if !persistent {
            let mut text = module_config;
            if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
            text.push_str(&format!("{I2C_MODULE}\n"));
            if !self.as_root(Cmd::new(&["tee", I2C_MODULES_LOAD]).stdin(text).io(Io::Quiet)) {
                self.say(Level::Warn, format!("could not write {I2C_MODULES_LOAD}"));
            }
        }
        if !devices && !self.as_root(Cmd::new(&["modprobe", I2C_MODULE]).io(Io::Quiet)) {
            self.say(Level::Warn, tf("Could not load {module}; check that the installed kernel includes it", &[("module", &I2C_MODULE)]));
            return;
        }
        if group_gid(&group, &etc_groups).is_none() {
            match image_groups.lines().find(|l| l.split(':').next() == Some(group.as_str())) {
                // Copied into /etc/group (same gid) so `usermod` can add you.
                Some(line) => {
                    self.as_root(Cmd::new(&["tee", "-a", "/etc/group"]).stdin(format!("{line}\n")).io(Io::Quiet));
                }
                None => {
                    self.as_root(Cmd::new(&["groupadd", "-r", group.as_str()]).io(Io::Quiet));
                }
            }
        }
        if !member && self.as_root(Cmd::new(&["usermod", "-aG", group.as_str(), user.as_str()])) && !self.dry() {
            self.say(Level::Ok, format!("added {user} to {group} (log in again for it to apply)"));
        }
    }

    // ── The Files, Music and Terminal apps ────────────────────────────────────

    /// Offered where the app has a build, unless `--no-skwir` or
    /// `--no-playhead` leaves it out.
    fn bundled_offered(&self, app: Bundled) -> bool {
        !self.bundled_declined(app) && self.bundled_builds(app)
    }

    fn bundled_declined(&self, app: Bundled) -> bool {
        match app {
            Bundled::Skwir => self.args.no_skwir,
            Bundled::Playhead => self.args.no_playhead,
            Bundled::Con => false,
        }
    }

    /// Whether `app` is installed unless you say otherwise. con is only
    /// added when you ask (`--con`, or its row), and updated once it is
    /// there.
    fn bundled_wanted(&self, app: Bundled) -> bool {
        app != Bundled::Con || self.args.con || self.bundled_place(app).1.is_file()
    }

    fn bundled_builds(&self, app: Bundled) -> bool {
        self.facts.family != Family::FreeBSD && app.arches().contains(&self.facts.arch.as_str()) && self.facts.libc == BUNDLED_LIBC
    }

    /// Mandara's own copy of `app`: its folder, and the file that says it is
    /// complete.
    fn bundled_place(&self, app: Bundled) -> (PathBuf, PathBuf) {
        let (dir, source) = match app {
            Bundled::Skwir => (self.paths.skwir(), files::SKWIR_SOURCE_FILE),
            Bundled::Playhead => (self.paths.playhead(), files::PLAYHEAD_SOURCE_FILE),
            Bundled::Con => (self.paths.con(), files::CON_SOURCE_FILE),
        };
        let source = dir.join(source);
        (dir, source)
    }

    /// skwir, Mandara's Files app, Playhead, its Music app, or con, a
    /// terminal you asked for: the installed binary downloads its latest release, checks it against its
    /// SHA256SUMS and installs it in the data folder (`mandara update skwir
    /// apply`, the same code Studio's Update now runs). A copy your system
    /// installed is used as it is. Never fails the install.
    fn bundled(&mut self, app: Bundled, bin: &Path) {
        let wanted = self.setup.map_or_else(|| self.bundled_wanted(app), |s| s.bundled(app));
        // Leaving con out is the usual thing, so it goes without a word.
        if !self.bundled_builds(app) || (app == Bundled::Con && !wanted) {
            return;
        }
        let name = app.name();
        if self.bundled_declined(app) || !wanted {
            self.say(Level::Detail, tf("{role}: skipped. Install {app} later from Studio → About.", &[("role", &app.role()), ("app", &name)]));
            return;
        }
        self.say(Level::Step, app.role());
        // Mandara's own copy can be on PATH too (`~/.local/bin/skwir`): that
        // one is updated, not taken for one installed some other way.
        let (dir, source) = self.bundled_place(app);
        if !source.is_file() && self.has(app.program()) {
            self.say(Level::Ok, tf("Using the {app} already installed", &[("app", &name)]));
            return;
        }
        let exe = bin.to_string_lossy().into_owned();
        let cmd = Cmd::new(&[exe.as_str(), "update", app.program(), "apply"]).io(Io::Inherit);
        if self.dry() {
            self.say(Level::Detail, format!("would run: {}", cmd.display()));
            return;
        }
        if self.run(cmd).is_some_and(|o| o.success) {
            // It succeeds without installing when Mandara leaves the app
            // alone (switched off, another copy, a read-only prefix), and
            // says why.
            if source.is_file() {
                self.say(Level::Ok, tf("{app} is in {path}", &[("app", &name), ("path", &dir.display())]));
            }
        } else {
            let command = format!("mandara update {} apply", app.program());
            let args: [(&str, &dyn std::fmt::Display); 2] = [("app", &name), ("command", &command)];
            // Studio offers con in Applications only.
            self.say(Level::Warn, if app == Bundled::Con { tf("{app} wasn't installed. Install it later from Studio → Applications, or with `{command}`.", &args) } else { tf("{app} wasn't installed. Install it later from Studio → About, or with `{command}`.", &args) });
        }
    }

    // ── Mandara's icon set ──────────────────────────────────────────────

    /// Mandara's icon set, by the installed binary (`mandara icons setup`):
    /// installed where it is missing and used, once, unless you chose an
    /// icon theme. Left out, the shell is told not to install it by itself.
    /// Never fails the install.
    fn icons(&mut self, bin: &Path) {
        let exe = bin.to_string_lossy().into_owned();
        let left_out = self.args.no_icons || self.setup.is_some_and(|s| !s.icons);
        if !left_out {
            self.say(Level::Step, t("Icons"));
        }
        let cmd = Cmd::new(&[exe.as_str(), "icons", if left_out { "skip" } else { "setup" }]).io(Io::Inherit);
        if self.dry() {
            self.say(Level::Detail, format!("would run: {}", cmd.display()));
            return;
        }
        let done = self.run(cmd).is_some_and(|o| o.success);
        if left_out && !done {
            self.say(Level::Warn, t("Your choice to leave out Mandara's icons wasn't saved. Run `mandara icons skip` before you start Mandara, or it installs them by itself."));
        } else if left_out {
            self.say(Level::Detail, t("Icons: skipped. Install them later from Studio → Maintenance."));
        } else if !done {
            self.say(Level::Warn, t("The icons weren't installed. Mandara tries again when it starts; Studio → Maintenance can install them too."));
        }
    }

    /// The desktop runs the copy at `other`, which this install left as it
    /// was: says so, and how to make that path lead to the new one.
    fn other_copy(&mut self, other: &Path, bin: &Path) {
        self.say(Level::Warn, format!("your desktop still runs another copy, {}, which this install doesn't update", other.display()));
        self.say(Level::Info, format!("  make it use the new one: sudo ln -sf {} {} (then log in again)", registry::shell_word(bin), registry::shell_word(other)));
        self.say(Level::Info, "  only on a computer nobody else uses: `sudo mandara` then runs the file in your home. On a shared one, remove the other copy and start yours from your own desktop's settings");
    }

    /// Restarts the running shell (one of [`Self::running_shells`] that runs
    /// this installation) on the new binary.
    fn restart(&mut self, bin: &Path) {
        if self.run(Cmd::new(&[bin.to_string_lossy().as_ref(), "msg", "restart"]).io(Io::Quiet)).is_some_and(|o| o.success) {
            self.say(Level::Ok, "restarted the running shell on the new version");
        }
    }

    /// The binaries the running `mandara` processes run, this installer
    /// aside (procfs). The kernel names them with every symlink resolved.
    #[cfg(not(target_os = "freebsd"))]
    fn running_shells(&mut self) -> Vec<PathBuf> {
        let Ok(procs) = std::fs::read_dir(self.facts.sys("/proc")) else { return Vec::new() };
        let own = std::process::id();
        procs
            .flatten()
            .filter(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()).is_some_and(|pid| pid != own))
            .map(|e| e.path())
            .filter(|dir| std::fs::read_to_string(dir.join("comm")).is_ok_and(|c| c.trim() == files::BINARY))
            .filter_map(|dir| std::fs::read_link(dir.join("exe")).ok())
            .map(|target| canonical(&undeleted(target)).into_owned())
            .collect()
    }

    /// The binaries the running `mandara` processes run, this installer
    /// aside. FreeBSD has no procfs: `pgrep` finds the processes and the
    /// kernel names each one's binary (`kern.proc.pathname`), with symlinks
    /// resolved.
    #[cfg(target_os = "freebsd")]
    fn running_shells(&mut self) -> Vec<PathBuf> {
        let pids = self.run(Cmd::new(&["pgrep", "-x", files::BINARY]).io(Io::Capture)).map(|o| o.stdout).unwrap_or_default();
        let own = std::process::id() as i32;
        pids.split_whitespace().filter_map(|p| p.parse::<i32>().ok()).filter(|pid| *pid != own).filter_map(freebsd_exe).map(|exe| canonical(&exe).into_owned()).collect()
    }

    // ── Uninstall ───────────────────────────────────────────────────────

    /// `mandara uninstall`: the binary, its companions, desktop entry and
    /// icon go (Mandara's copy of skwir too, when you say so); the
    /// compositor drop-ins are emptied; settings and data stay.
    pub fn uninstall(&mut self) -> Result<(), String> {
        if self.facts.is_root {
            return Err("run this as your user, not root".into());
        }
        self.say(Level::Step, "Removing Mandara");
        if self.dry() {
            self.say(Level::Info, "dry run: nothing will be changed");
        }
        if self.probe.active() {
            let hint = self.root_hint(&["mandara", "greeter", "restore", "latest", "--apply"]);
            self.say(Level::Warn, format!("Mandara Login stays your login screen (its own copy keeps working); to switch back first run: {hint}"));
        }
        let bin = self.paths.binary();
        let companions: Vec<PathBuf> = registry::ALL.iter().map(|c| self.companion_path(c)).collect();
        // Mandara's copies of the apps are removed only when you
        // say so, asked before the lock is taken: a question never holds up
        // an update.
        let mut remove = Vec::new();
        for app in Bundled::ALL {
            let (dir, source) = self.bundled_place(app);
            // A folder without the app's marker isn't Mandara's to remove
            // (the first skwir copies had to do without theirs).
            let there = match app {
                Bundled::Skwir => dir.is_dir(),
                Bundled::Playhead | Bundled::Con => source.is_file(),
            };
            if there && bin.is_file() && self.ask(&tf("Also remove {app}, the app Mandara installed in {path}?", &[("app", &app.name()), ("path", &dir.display())]), false) {
                remove.push((app, dir));
            }
        }
        // The shell and its companions go together, never while an update,
        // a companion install or the installer writes them (the same locks).
        // A missing folder holds nothing to remove (and can't be locked).
        let lock = if self.dry() || !self.paths.bin_dir.is_dir() { None } else { Some(registry::lock_shell(&bin, registry::LOCK_TIMEOUT).map_err(|e| lock_error(&e))?) };
        // An install stopped halfway leaves staged and kept copies beside
        // the shell: undone under this lock, so they go too.
        if lock.is_some() {
            self.undo_locked(&bin)?;
        } else if self.dry() && files::interrupted(&bin) {
            self.say(Level::Detail, t("would undo an install that was stopped halfway"));
        }
        // Asked to quit only now, with the lock held and a stopped install
        // undone: an uninstall that can't take the lock leaves the shell
        // running. A dry run only says it would.
        let quit = if bin.is_file() { Some(bin.to_string_lossy().into_owned()) } else { self.has(files::BINARY).then(|| files::BINARY.to_string()) };
        if let Some(exe) = quit {
            if self.dry() {
                self.say(Level::Detail, format!("would run: {exe} msg quit"));
            } else {
                self.run(Cmd::new(&[exe.as_str(), "msg", "quit"]).io(Io::Quiet));
            }
        }
        // While Mandara is still here to try again: one that can't be put
        // back stops the uninstall.
        if !self.dry()
            && let Some(look) = self.probe.restore_desktop()?
        {
            self.say(Level::Warn, look);
        }
        // Companions first, each with its rollback copy: one that can't be
        // removed stops here, with the shell still in place to run the
        // uninstall again.
        for f in companions {
            if self.dry() {
                if f.exists() {
                    self.say(Level::Detail, format!("would remove {}", f.display()));
                }
            } else if lock.is_some() {
                registry::remove_companion(&f).map_err(|e| e.to_string())?;
            }
        }
        // Those copies (you said so above), by the shell still in place:
        // each has its own lock, not the shell's.
        for (app, dir) in remove {
            let cmd = Cmd::new(&[bin.to_string_lossy().as_ref(), "update", app.program(), "remove"]);
            if self.dry() {
                self.say(Level::Detail, format!("would run: {}", cmd.display()));
            } else if self.run(cmd).is_some_and(|o| o.success) {
                self.say(Level::Ok, tf("{app} was removed", &[("app", &app.name())]));
            } else {
                // Its app menu entries too: nothing is left to do it later.
                let paths: Vec<String> = std::iter::once(dir.clone()).chain(entries_starting(&self.paths.data_dir.join(files::APPLICATIONS_DIR), &dir)).map(|p| p.display().to_string()).collect();
                self.say(Level::Warn, tf("Could not remove {app}. Remove {path} yourself.", &[("app", &app.name()), ("path", &paths.join(", "))]));
            }
        }
        // Then the rest, each tried; every failure is reported. The shell
        // goes only under the lock: with no folder to lock there was none
        // to remove, and one an install put there since is that install's.
        let mut failed = Vec::new();
        let shell = (self.dry() || lock.is_some()).then_some(bin);
        for f in shell.into_iter().chain([self.paths.desktop_entry(), self.paths.icon()]) {
            if self.dry() {
                if f.exists() {
                    self.say(Level::Detail, format!("would remove {}", f.display()));
                }
            } else if let Err(e) = std::fs::remove_file(&f)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                failed.push(format!("{}: {e}", f.display()));
            }
        }
        drop(lock);
        if !failed.is_empty() {
            return Err(failed.join("; "));
        }
        if !self.dry() {
            self.say(Level::Ok, t("binary, companions and desktop entry removed"));
        }
        let startup = self.paths.config_dir.join("autostart").join(files::KWIN_AUTOSTART_FILE);
        match std::fs::read_to_string(&startup) {
            Ok(text) if text.lines().any(|l| l == files::KWIN_AUTOSTART_MARKER) => {
                if self.dry() {
                    self.say(Level::Detail, mandara_i18n::tf("Would remove {path}", &[("path", &startup.display())]));
                } else {
                    std::fs::remove_file(&startup).map_err(|e| format!("{}: {e}", startup.display()))?;
                }
            }
            Ok(_) => self.say(Level::Detail, mandara_i18n::tf("Kept custom startup entry {path}", &[("path", &startup.display())])),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => self.say(Level::Warn, mandara_i18n::tf("Could not read {path}: {error}. Left it unchanged.", &[("path", &startup.display()), ("error", &e)])),
        }
        // The drop-ins would keep starting (and binding keys to) the
        // removed binary.
        let generated = self.paths.generated();
        for name in files::GENERATED_DROPINS {
            let path = generated.join(name);
            if !path.is_file() {
                continue;
            }
            if self.dry() {
                self.say(Level::Detail, format!("would empty {}", path.display()));
            } else {
                std::fs::write(&path, files::emptied_dropin(name)).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        if !self.dry() {
            self.say(Level::Ok, "compositor drop-ins emptied (no autostart, no Mandara keybinds)");
        }
        let (config, data) = (self.paths.config_dir.join("mandara"), self.paths.data_dir.join("mandara"));
        self.say(Level::Info, format!("Kept: your settings in {} and data in {}.", config.display(), data.display()));
        self.say(Level::Info, "Your compositor config still has one Mandara include line (it now loads an empty file); delete it by hand if you like.");
        Ok(())
    }
}

/// Where `bin` really is when it is a link to a file in another folder
/// (`None`: a file, a link within its own folder, or nothing).
fn link_elsewhere(bin: &Path) -> Option<PathBuf> {
    if !bin.symlink_metadata().ok()?.file_type().is_symlink() {
        return None;
    }
    let target = std::fs::canonicalize(bin).ok()?;
    let folder = std::fs::canonicalize(bin.parent()?).ok()?;
    (target.parent() != Some(folder.as_path())).then_some(target)
}

/// Why the shell and its companions couldn't be switched: the first error,
/// then each switched file that couldn't be put back and where the file it
/// replaced is kept, in the user's language.
fn install_error(e: &files::InstallError) -> String {
    let mut out = format!("{}: {}", e.path.display(), e.error);
    for lost in &e.unrestored {
        out.push_str("; ");
        out.push_str(&match &lost.kept {
            Some(kept) => tf("{path} couldn't be put back ({error}); the file it replaced is kept at {kept}", &[("path", &lost.path.display()), ("error", &lost.error), ("kept", &kept.display())]),
            None => tf("{path} couldn't be removed again ({error})", &[("path", &lost.path.display()), ("error", &lost.error)]),
        });
    }
    out
}

/// Why the shell's folders couldn't be locked, in the user's language.
fn lock_error(e: &LockError) -> String {
    match e {
        LockError::Busy(dir) => tf("{path} is busy: another Mandara update or install is running", &[("path", &dir.display())]),
        LockError::Failed(dir, error) => format!("{}: {error}", dir.display()),
    }
}

/// Whether an rc.conf value (`sysrc -n` output) means yes: `YES`, `TRUE`,
/// `ON` or `1`, any case, as rc.subr's `checkyesno` reads it.
fn rc_yes(value: &str) -> bool {
    matches!(value.trim().to_ascii_uppercase().as_str(), "YES" | "TRUE" | "ON" | "1")
}

/// The desktop entries in `folder` that start a program inside `dir`.
fn entries_starting(folder: &Path, dir: &Path) -> Vec<PathBuf> {
    let inside = format!("{}/", dir.display());
    let starts = |entry: &Path| std::fs::read_to_string(entry).is_ok_and(|text| text.lines().any(|l| l.starts_with("Exec=") && l.contains(&inside)));
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop") && starts(p)).collect();
    found.sort();
    found
}

/// `path` with its symlinks resolved, or as it is when it doesn't exist.
fn canonical(path: &Path) -> Cow<'_, Path> {
    std::fs::canonicalize(path).map_or(Cow::Borrowed(path), Cow::Owned)
}

/// The path the kernel names a running program by, without the mark it adds
/// once the file is gone or replaced.
#[cfg(not(target_os = "freebsd"))]
fn undeleted(target: PathBuf) -> PathBuf {
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    let mut path = target.as_os_str().as_bytes();
    while let Some(rest) = path.strip_suffix(DELETED_SUFFIX.as_bytes()) {
        path = rest;
    }
    PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()))
}

/// The binary process `pid` runs (`kern.proc.pathname`).
#[cfg(target_os = "freebsd")]
fn freebsd_exe(pid: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PATHNAME, pid];
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    let mut len = buf.len();
    // SAFETY: a four-entry MIB and a buffer of `len` bytes the kernel
    // fills with a NUL-terminated path; no new value is set.
    let rc = unsafe { libc::sysctl(mib.as_ptr(), mib.len() as libc::c_uint, buf.as_mut_ptr().cast(), &mut len, std::ptr::null(), 0) };
    if rc != 0 {
        return None;
    }
    buf.truncate(len.saturating_sub(1));
    Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
}

/// A new private copies folder under a build's `target` (0700), locked
/// for as long as it is held, after the ones interrupted installs left
/// there are swept ([`sweep_stale_copies`]). Made and locked under a lock
/// on `target` itself, which every sweep holds: another install's sweep
/// never sees it before its lock is held.
fn new_copies_folder(target: &Path, uid: u32) -> Result<(TempDir, registry::FolderLock), String> {
    let sweeping = registry::lock_folder(target, registry::LOCK_TIMEOUT).map_err(|e| lock_error(&e))?;
    sweep_stale_copies(target, uid, &sweeping);
    let copies = TempDir::new_in(target).map_err(|e| format!("{}: {e}", target.display()))?;
    let held = registry::lock_folder(copies.path(), Duration::ZERO).map_err(|e| lock_error(&e))?;
    Ok((copies, held))
}

/// Removes the private copies folders under a build's `target` that an
/// install stopped before it could clean up left behind (a few hundred MiB
/// each): only real folders (never a link, never followed) owned by `uid`
/// whose lock no running install holds. Best effort: one that can't be
/// removed stays for the next. Called with `target` locked
/// ([`new_copies_folder`]).
fn sweep_stale_copies(target: &Path, uid: u32, _target_locked: &registry::FolderLock) {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let Ok(entries) = std::fs::read_dir(target) else { return };
    for entry in entries.flatten() {
        if !entry.file_name().as_encoded_bytes().starts_with(crate::host::TEMP_PREFIX.as_bytes()) {
            continue;
        }
        let path = entry.path();
        let Ok(seen) = std::fs::symlink_metadata(&path) else { continue };
        if !seen.file_type().is_dir() || seen.uid() != uid {
            continue;
        }
        // Opened without following a link, then checked to be the folder
        // looked at; locked only if no install holds it.
        let Ok(dir) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&path) else { continue };
        let Ok(opened) = dir.metadata() else { continue };
        if (opened.dev(), opened.ino()) != (seen.dev(), seen.ino()) || dir.try_lock().is_err() {
            continue;
        }
        let still = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir() && (m.dev(), m.ino()) == (seen.dev(), seen.ino()));
        if still {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// The version in a shell's `--version` answer (`mandara <version> …`),
/// when it is one (starts with a digit).
fn built_version(answer: &str) -> Option<String> {
    let mut words = answer.split_whitespace();
    (words.next() == Some(files::BINARY)).then(|| words.next()).flatten().filter(|v| v.starts_with(|c: char| c.is_ascii_digit())).map(str::to_string)
}

/// A copy of the built executable `src` in `dir`, under its own name:
/// read from the very file opened ([`files::open_regular`]: never waited
/// on), written executable.
fn copy_out(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let dest = dir.join(src.file_name().unwrap_or_default());
    let mut from = files::open_regular(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut to = std::fs::OpenOptions::new().write(true).create_new(true).mode(MODE_EXECUTABLE).open(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    std::io::copy(&mut from, &mut to).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(dest)
}

/// Writes `bytes` as an executable file.
fn write_executable(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(path, bytes).and_then(|_| std::fs::set_permissions(path, std::fs::Permissions::from_mode(MODE_EXECUTABLE))).map_err(|e| format!("{}: {e}", path.display()))
}

/// `name`'s gid in `/etc/group` text.
fn group_gid(name: &str, groups: &str) -> Option<u32> {
    groups.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 3 && f[0] == name).then(|| f[2].parse().ok()).flatten()
    })
}

/// The group owning `device`, named from `/etc/group` text.
fn device_group(device: &Path, groups: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    let gid = std::fs::metadata(device).ok()?.gid();
    groups.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 3 && f[2].parse() == Ok(gid)).then(|| f[0].to_string())
    })
}

/// Whether `user` is in `group`: listed as a member, or it's their primary
/// group (from `/etc/passwd`).
/// greetd's `[default_session] user`, else `greeter` (greetd's default).
fn user_in_group(user: &str, group: &str, groups: &str, passwd: &str) -> bool {
    let member = groups.lines().any(|l| {
        let f: Vec<&str> = l.split(':').collect();
        f.len() >= 4 && f[0] == group && f[3].split(',').any(|m| m.trim() == user)
    });
    let primary = passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 4 && f[0] == user).then(|| f[3].parse::<u32>().ok()).flatten()
    });
    member || (primary.is_some() && primary == group_gid(group, groups))
}

/// The compositor the setup screen starts on: one already installed (the
/// first the installer recommends), else nothing — then the choice is left
/// to `offer_compositor`, which knows what the distribution carries.
fn installed_compositor(host: &dyn Host) -> Option<String> {
    compositors::SUPPORTED.iter().find(|c| c.installed(|p| host.has_program(p))).map(|c| c.id.to_string())
}

/// The current compositor as the setup screen shows it.
fn compositor_label(host: &dyn Host, chosen: Option<&str>) -> String {
    let Some(c) = chosen.and_then(compositors::by_name) else { return t("detect automatically").into() };
    if c.installed(|p| host.has_program(p)) {
        tf("{compositor} (installed)", &[("compositor", &c.label)])
    } else {
        c.label.to_string()
    }
}

/// The compositor picker's rows, the names behind them and where the cursor
/// starts.
fn compositor_rows(host: &dyn Host, chosen: Option<&str>) -> (Vec<&'static str>, Vec<Row>, usize) {
    let offered: Vec<_> = compositors::SUPPORTED.iter().filter(|c| c.id != "kwin" || c.installed(|p| host.has_program(p))).collect();
    let rows = offered.iter().map(|c| Row::new(c.label, if c.installed(|p| host.has_program(p)) { t("installed") } else { "" })).collect();
    let names: Vec<&'static str> = offered.iter().map(|c| c.id).collect();
    let default = chosen.and_then(|c| names.iter().position(|id| *id == c)).unwrap_or(0);
    (names, rows, default)
}

/// A yes/no setting as the setup screen shows it.
fn yes_no(value: bool) -> &'static str {
    if value { t("yes") } else { t("no") }
}

#[cfg(test)]
mod tests;
