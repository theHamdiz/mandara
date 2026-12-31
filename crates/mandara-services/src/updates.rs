//! System updates checker. Detects the package managers on `$PATH` and asks
//! each one, read-only, which packages have newer versions:
//!
//! | source  | check                                             | update command            |
//! |---------|---------------------------------------------------|---------------------------|
//! | pacman  | `checkupdates` (pacman-contrib, private sync db)  | `paru` / `yay` / `sudo pacman -Syu` |
//! | AUR     | `paru -Qua` / `yay -Qua` / `pikaur -Qua` / `trizen -Qua`; the AUR's web API for Aura and Shelly | `paru -Sua`, `yay -Sua`, `aura -Au`, `shelly upgrade aur`… |
//! | apt     | `apt list --upgradable` (never `apt update`)      | `sudo apt update && sudo apt upgrade` |
//! | dnf     | `dnf check-update` (exit 100 = updates)           | `sudo dnf upgrade`        |
//! | zypper  | `zypper -q list-updates`                          | `sudo zypper update`      |
//! | xbps    | `xbps-install -Mun` (in-memory repository sync)   | `sudo xbps-install -Su`   |
//! | apk     | `apk list -u` (the cached index)                  | `sudo apk upgrade -U`     |
//! | pkg     | `pkg version -vRUl '<'` (the cached catalogue)    | `sudo pkg upgrade`        |
//! | flatpak | `flatpak remote-ls --updates` + `flatpak list`    | `flatpak update`          |
//! | cargo   | `$CARGO_HOME/.crates2.json` + the crates.io sparse index | `cargo install-update -a` / `cargo install <name>` |
//!
//! Without `checkupdates` the pacman source reports a hint instead of
//! touching the system sync database. Installing the updates is
//! [`crate::sysupdate`]'s job (in the panel, with progress); the commands
//! here are for the terminal fallback ([`open_terminal`]): image-based
//! systems, AUR updates that need a person, or when the user prefers a
//! terminal. The parsers
//! are pure functions (fixture-tested); checks run with `LANG=C` and a
//! timeout.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};
use serde::{Deserialize, Serialize};

use crate::sysupdate::aur::{self, AurHelper};

/// Longest a single source's check may take (checkupdates downloads the
/// sync databases; AUR helpers query aur.archlinux.org).
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a running check polls its child for exit.
const POLL: Duration = Duration::from_millis(50);
/// Timeout for the Arch news feed request.
const NEWS_TIMEOUT: Duration = Duration::from_secs(15);
/// The Arch Linux news RSS feed.
pub const ARCH_NEWS_URL: &str = "https://archlinux.org/feeds/news/";
/// News items kept from the feed.
pub const NEWS_ITEMS: usize = 5;
/// `checkupdates` exit status meaning "no updates".
const CHECKUPDATES_NONE: i32 = 2;
/// `pacman -Q` with a filter (`-Qm`) that matches nothing exits 1, printing
/// nothing on either stream (pacman's `query.c`: no match sets `ret = 1`).
const PACMAN_QUERY_NONE: i32 = 1;
/// Present on Alpine (apk's list of wanted packages); an `apk` binary
/// alone may be another tool.
const APK_WORLD: &str = "/etc/apk/world";
/// Where pkg keeps its local package database: a `pkg` binary elsewhere
/// (Termux has one) is another tool.
const PKG_DB: &str = "/var/db/pkg/local.sqlite";
/// `pkg version`'s arguments: verbose, against the remote catalogue as
/// last fetched (`-U`: no catalogue update, which needs root), only
/// packages older than it.
const PKG_VERSION_ARGS: [&str; 4] = ["version", "-vRU", "-l", "<"];
/// `dnf check-update` exit status meaning "updates available".
const DNF_UPDATES: i32 = 100;
/// The AUR's web API (`info` for many packages at once).
const AUR_RPC_INFO: &str = "https://aur.archlinux.org/rpc/v5/info";
/// Packages asked about per request (keeps the URL short).
const AUR_RPC_BATCH: usize = 100;
/// Longest AUR error text shown (bytes).
const AUR_MAX_ERROR: usize = 200;
/// Foreign packages compared at most.
const AUR_MAX_FOREIGN: usize = 2000;
/// The crates.io sparse index — the registry’s own index protocol, which
/// serves every version of a crate in one small file (no REST rate limits).
const CRATES_IO_INDEX: &str = "https://index.crates.io";
/// Cargo installs compared at most (bounds the check’s index requests).
const CARGO_MAX_INSTALLS: usize = 500;
/// Index requests in flight at once: keeps crates.io polite and the check
/// inside its timeout on a long install list.
const CARGO_CONCURRENCY: usize = 8;
/// The index URLs cargo writes for crates.io in `.crates2.json`; sparse
/// records keep their `sparse+` prefix, git records use the canonical index.
/// Other registries have no crates.io version to compare with.
const CRATES_IO_REGISTRIES: [&str; 3] = [
    "sparse+https://index.crates.io/",
    "registry+sparse+https://index.crates.io/",
    "registry+https://github.com/rust-lang/crates.io-index",
];
/// Terminals tried, in order, when none is configured.
pub const TERMINALS: [&str; 5] = ["ghostty", "kitty", "foot", "alacritty", "wezterm"];

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    Pacman,
    Aur,
    Apt,
    Dnf,
    Zypper,
    Xbps,
    Apk,
    /// FreeBSD's packages.
    Pkg,
    Flatpak,
    /// Binaries installed with `cargo install`.
    Cargo,
}

impl SourceKind {
    pub const ALL: [SourceKind; 10] = [
        SourceKind::Pacman,
        SourceKind::Aur,
        SourceKind::Apt,
        SourceKind::Dnf,
        SourceKind::Zypper,
        SourceKind::Xbps,
        SourceKind::Apk,
        SourceKind::Pkg,
        SourceKind::Flatpak,
        SourceKind::Cargo,
    ];

    /// Command-line name (`updates run pacman`).
    pub fn id(self) -> &'static str {
        match self {
            SourceKind::Pacman => "pacman",
            SourceKind::Aur => "aur",
            SourceKind::Apt => "apt",
            SourceKind::Dnf => "dnf",
            SourceKind::Zypper => "zypper",
            SourceKind::Xbps => "xbps",
            SourceKind::Apk => "apk",
            SourceKind::Flatpak => "flatpak",
            SourceKind::Pkg => "pkg",
            SourceKind::Cargo => "cargo",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.id().eq_ignore_ascii_case(id))
    }

    /// Display name (proper nouns, not translated).
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Pacman => "Pacman",
            SourceKind::Aur => "AUR",
            SourceKind::Apt => "APT",
            SourceKind::Dnf => "DNF",
            SourceKind::Zypper => "Zypper",
            SourceKind::Xbps => "XBPS",
            SourceKind::Apk => "apk",
            SourceKind::Flatpak => "Flatpak",
            SourceKind::Pkg => "pkg",
            SourceKind::Cargo => "Cargo",
        }
    }
}

/// Options `cargo install` recorded for a crate: dropping them on update
/// would silently change which features and binaries the user has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoOptions {
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub all_features: bool,
    #[serde(default)]
    pub no_default_features: bool,
    #[serde(default)]
    pub bins: Vec<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
}

/// A crate installed from crates.io with the options it was installed with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledCrate {
    pub name: String,
    pub version: String,
    pub options: CargoOptions,
}

/// One upgradable package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    /// Installed version (empty when the tool doesn't report it).
    pub old: String,
    /// Available version (empty when the tool doesn't report it).
    pub new: String,
    /// Repository, suite or Flatpak branch, when known.
    pub repo: Option<String>,
    /// Install options recorded for a Cargo-source crate.
    #[serde(default)]
    pub cargo: Option<CargoOptions>,
}

impl Package {
    fn new(name: &str, old: &str, new: &str, repo: Option<&str>) -> Self {
        Self {
            name: name.into(),
            old: old.into(),
            new: new.into(),
            repo: repo.filter(|r| !r.is_empty()).map(str::to_string),
            cargo: None,
        }
    }

    /// A Cargo-source upgrade carrying the original install options.
    pub fn cargo(name: &str, old: &str, new: &str, options: CargoOptions) -> Self {
        Self {
            name: name.into(),
            old: old.into(),
            new: new.into(),
            repo: None,
            cargo: Some(options),
        }
    }
}

/// A detected package source and the tool that checks it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    /// The checking tool (`checkupdates`, `paru`, `apt`, …); `None` when
    /// the manager exists but its read-only checker is missing.
    pub tool: Option<String>,
    /// Shell command that installs this source's updates.
    pub command: String,
}

/// The result of checking one source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReport {
    pub kind: SourceKind,
    pub packages: Vec<Package>,
    /// The check failed (message for the user).
    pub error: Option<String>,
    /// The check can't run, with a fix (e.g. install pacman-contrib).
    pub hint: Option<String>,
    pub command: String,
}

/// Which optional sources to check.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CheckOptions {
    pub aur: bool,
    pub flatpak: bool,
    pub cargo: bool,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            aur: true,
            flatpak: true,
            cargo: true,
        }
    }
}

/// A whole check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub sources: Vec<SourceReport>,
    /// Unix seconds when the check finished.
    pub checked_at: i64,
}

impl CheckResult {
    pub fn total(&self) -> usize {
        self.sources.iter().map(|s| s.packages.len()).sum()
    }
}

// ── Detection ────────────────────────────────────────────────────────────

/// Finds `name` on `$PATH` (an executable regular file).
pub fn find_program(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn has(name: &str) -> bool {
    find_program(name).is_some()
}

/// The AUR helper on `$PATH`: paru, then yay, then pikaur, Aura, trizen
/// and Shelly.
pub fn aur_helper() -> Option<&'static str> {
    aur_helper_preferring(None).map(AurHelper::id)
}

/// The AUR helper to update with: `preferred` when installed, else the
/// first installed one (the sandbox's fake helper there).
pub fn aur_helper_preferring(preferred: Option<AurHelper>) -> Option<AurHelper> {
    if let Some(fake) = crate::sysupdate::fake_aur() {
        return Some(fake);
    }
    aur::pick(preferred, |h| has(h.id()))
}

/// The AUR helpers installed here, in preference order.
pub fn installed_aur_helpers() -> Vec<AurHelper> {
    AurHelper::ALL.into_iter().filter(|h| has(h.id())).collect()
}

/// Shell command that installs `kind`'s updates.
pub fn update_command(kind: SourceKind, helper: Option<&str>) -> String {
    let helper_of = |h: &str| AurHelper::from_id(h);
    match kind {
        SourceKind::Pacman => match helper.and_then(helper_of) {
            Some(h) => h.full_upgrade_command().to_string(),
            None => helper
                .map(str::to_string)
                .unwrap_or_else(|| "sudo pacman -Syu".into()),
        },
        SourceKind::Aur => match helper.and_then(helper_of) {
            Some(h) => h.terminal_command().to_string(),
            None => format!("{} -Sua", helper.unwrap_or("paru")),
        },
        SourceKind::Apt => "sudo apt update && sudo apt upgrade".into(),
        SourceKind::Dnf => "sudo dnf upgrade".into(),
        SourceKind::Zypper => "sudo zypper update".into(),
        SourceKind::Xbps => "sudo xbps-install -Su".into(),
        SourceKind::Apk => "sudo apk upgrade -U".into(),
        SourceKind::Flatpak => "flatpak update".into(),
        SourceKind::Pkg => "sudo pkg upgrade".into(),
        // The bulk tool, like the AUR’s assumed helper; Mandara’s own job
        // falls back to `cargo install` per package when it is missing.
        SourceKind::Cargo => "cargo install-update -a".into(),
    }
}

/// One command for several sources: an AUR helper's plain invocation
/// already covers the official repositories and the AUR.
pub fn combined_command(kinds: &[SourceKind], helper: Option<&str>) -> String {
    let mut kinds: Vec<SourceKind> = kinds.to_vec();
    kinds.sort();
    kinds.dedup();
    if helper.is_some() && kinds.contains(&SourceKind::Pacman) {
        kinds.retain(|k| *k != SourceKind::Aur);
    }
    if helper.is_some() && kinds.contains(&SourceKind::Aur) {
        // AUR alone: the helper's full upgrade is the safer path (partial
        // upgrades are unsupported on Arch).
        kinds = kinds
            .into_iter()
            .map(|k| {
                if k == SourceKind::Aur {
                    SourceKind::Pacman
                } else {
                    k
                }
            })
            .collect();
        kinds.dedup();
    }
    kinds
        .iter()
        .map(|k| update_command(*k, helper))
        .collect::<Vec<_>>()
        .join(" && ")
}

/// The package sources available on this system.
pub fn detect(opts: CheckOptions) -> Vec<Source> {
    let helper = aur_helper();
    let mut out = Vec::new();
    if has("pacman") {
        out.push(Source {
            kind: SourceKind::Pacman,
            tool: has("checkupdates").then(|| "checkupdates".into()),
            command: update_command(SourceKind::Pacman, helper),
        });
        // The check: a helper that lists AUR updates itself, else (Aura,
        // Shelly) the AUR's web API.
        let checker = aur::checker(|h| has(h.id())).map(AurHelper::id).or(helper);
        if opts.aur
            && let Some(tool) = checker
        {
            out.push(Source {
                kind: SourceKind::Aur,
                tool: Some(tool.into()),
                command: update_command(SourceKind::Aur, helper),
            });
        }
    }
    if has("apt") && has("dpkg") {
        out.push(Source {
            kind: SourceKind::Apt,
            tool: Some("apt".into()),
            command: update_command(SourceKind::Apt, None),
        });
    }
    if let Some(dnf) = ["dnf5", "dnf"].into_iter().find(|d| has(d)) {
        out.push(Source {
            kind: SourceKind::Dnf,
            tool: Some(dnf.into()),
            command: update_command(SourceKind::Dnf, None),
        });
    }
    if has("zypper") {
        out.push(Source {
            kind: SourceKind::Zypper,
            tool: Some("zypper".into()),
            command: update_command(SourceKind::Zypper, None),
        });
    }
    if has("xbps-install") {
        out.push(Source {
            kind: SourceKind::Xbps,
            tool: Some("xbps-install".into()),
            command: update_command(SourceKind::Xbps, None),
        });
    }
    if has("apk") && Path::new(APK_WORLD).exists() {
        out.push(Source {
            kind: SourceKind::Apk,
            tool: Some("apk".into()),
            command: update_command(SourceKind::Apk, None),
        });
    }
    if has("pkg") && Path::new(PKG_DB).exists() {
        out.push(Source {
            kind: SourceKind::Pkg,
            tool: Some("pkg".into()),
            command: update_command(SourceKind::Pkg, None),
        });
    }
    if opts.flatpak && has("flatpak") {
        out.push(Source {
            kind: SourceKind::Flatpak,
            tool: Some("flatpak".into()),
            command: update_command(SourceKind::Flatpak, None),
        });
    }
    // The install record is the source of truth: a file means `cargo install`
    // was used here, whatever the `$PATH` says today.
    if opts.cargo && crates2_path().is_some_and(|p| p.is_file()) {
        out.push(Source {
            kind: SourceKind::Cargo,
            tool: Some("cargo".into()),
            command: update_command(SourceKind::Cargo, None),
        });
    }
    let image_based = matches!(
        crate::sysupdate::current_system(),
        crate::sysupdate::System::ImageBased(_)
    );
    out.retain(|s| checked_on(s.kind, image_based));
    out
}

/// Whether a source is checked: an image-based system (Fedora Atomic,
/// openSUSE Aeon, Vanilla OS, SteamOS) updates its image with its own tool,
/// so the package manager it carries (dnf, zypper, apt, pacman) can't update
/// it and isn't offered; Flatpak apps and cargo installs live outside the
/// image.
fn checked_on(kind: SourceKind, image_based: bool) -> bool {
    !image_based || kind == SourceKind::Flatpak || kind == SourceKind::Cargo
}

// ── Running checks ───────────────────────────────────────────────────────

/// Exit status (None = killed by a signal), stdout, stderr.
type Ran = (Option<i32>, String, String);

/// Runs `program args` with `LANG=C`, no stdin and a timeout.
fn run(program: &str, args: &[&str], timeout: Duration) -> Result<Ran, String> {
    let mut child = Command::new(program)
        .args(args)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            tf(
                "Could not run {program}: {error}",
                &[("program", &program), ("error", &e)],
            )
        })?;
    // Drain both pipes on threads so a chatty tool can't block on a full pipe.
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tf("{program} timed out", &[("program", &program)]));
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok((
        status.code(),
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    ))
}

/// The last meaningful stderr line, for error messages.
fn last_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

fn failed(program: &str, code: Option<i32>, stderr: &str) -> String {
    let line = last_line(stderr);
    match (code, line.is_empty()) {
        (_, false) => line,
        (Some(c), true) => tf(
            "{program} exited with status {code}",
            &[("program", &program), ("code", &c)],
        ),
        (None, true) => tf("{program} was interrupted", &[("program", &program)]),
    }
}

fn check_source(source: &Source) -> SourceReport {
    let mut report = SourceReport {
        kind: source.kind,
        packages: Vec::new(),
        error: None,
        hint: None,
        command: source.command.clone(),
    };
    let Some(tool) = source.tool.as_deref() else {
        report.hint = Some(
            t("Install pacman-contrib to check for updates without touching the system database")
                .into(),
        );
        return report;
    };
    let result: Result<Vec<Package>, String> = match source.kind {
        SourceKind::Pacman => {
            run(tool, &[], CHECK_TIMEOUT).and_then(|(code, out, err)| match code {
                Some(0) => Ok(parse_arrow_list(&out)),
                Some(CHECKUPDATES_NONE) => Ok(Vec::new()),
                _ => Err(failed(tool, code, &err)),
            })
        }
        SourceKind::Aur if AurHelper::from_id(tool).is_some_and(|h| h.check_args().is_none()) => {
            aur_web_updates()
        }
        SourceKind::Aur => run(tool, &["-Qua"], CHECK_TIMEOUT).and_then(|(code, out, err)| {
            // Helpers exit 1 with empty output when nothing is outdated.
            let pkgs = parse_arrow_list(&out);
            if code == Some(0)
                || (code == Some(1) && last_line(&err).is_empty())
                || !pkgs.is_empty()
            {
                Ok(pkgs)
            } else {
                Err(failed(tool, code, &err))
            }
        }),
        SourceKind::Apt => {
            run(tool, &["list", "--upgradable"], CHECK_TIMEOUT).and_then(|(code, out, err)| {
                match code {
                    Some(0) => Ok(parse_apt(&out)),
                    _ => Err(failed(tool, code, &err)),
                }
            })
        }
        SourceKind::Dnf => run(tool, &["-q", "check-update"], CHECK_TIMEOUT).and_then(
            |(code, out, err)| match code {
                Some(DNF_UPDATES) => Ok(parse_dnf(&out)),
                Some(0) => Ok(Vec::new()),
                _ => Err(failed(tool, code, &err)),
            },
        ),
        SourceKind::Zypper => run(
            tool,
            &["-q", "--non-interactive", "list-updates"],
            CHECK_TIMEOUT,
        )
        .and_then(|(code, out, err)| match code {
            Some(0) => Ok(parse_zypper(&out)),
            _ => Err(failed(tool, code, &err)),
        }),
        SourceKind::Xbps => {
            run(tool, &["-Mun"], CHECK_TIMEOUT).and_then(|(code, out, err)| match code {
                Some(0) => Ok(parse_xbps(&out)),
                _ => Err(failed(tool, code, &err)),
            })
        }
        SourceKind::Apk => {
            run(tool, &["list", "-u"], CHECK_TIMEOUT).and_then(|(code, out, err)| match code {
                Some(0) => Ok(parse_apk(&out)),
                _ => Err(failed(tool, code, &err)),
            })
        }
        SourceKind::Pkg => {
            run(tool, &PKG_VERSION_ARGS, CHECK_TIMEOUT).and_then(|(code, out, err)| match code {
                Some(0) => Ok(parse_pkg_version(&out)),
                _ => Err(failed(tool, code, &err)),
            })
        }
        SourceKind::Flatpak => {
            let cols = "--columns=application,version,branch";
            run(tool, &["remote-ls", "--updates", cols], CHECK_TIMEOUT).and_then(
                |(code, updates, err)| {
                    if code != Some(0) {
                        return Err(failed(tool, code, &err));
                    }
                    let installed = run(tool, &["list", cols], CHECK_TIMEOUT)
                        .map(|(_, out, _)| out)
                        .unwrap_or_default();
                    Ok(parse_flatpak(&updates, &installed))
                },
            )
        }
        SourceKind::Cargo => cargo_check().map(|check| {
            report.error = check
                .partial
                .then(|| t("crates.io could not be reached").to_string());
            check.packages
        }),
    };
    match result {
        Ok(mut pkgs) => {
            pkgs.sort_by_key(|p| p.name.to_lowercase());
            report.packages = pkgs;
        }
        Err(e) => report.error = Some(e),
    }
    report
}

/// AUR updates without a helper's own check: the installed foreign
/// packages (`pacman -Qm`), their AUR versions from the web API, and
/// pacman's `vercmp` for which are older. Development packages (`-git`)
/// show only when their PKGBUILD's version changed.
fn aur_web_updates() -> Result<Vec<Package>, String> {
    crate::offline::check()?;
    let (code, out, err) = run("pacman", &["-Qm"], CHECK_TIMEOUT)?;
    let installed = foreign_packages(code, &out, &err)?;
    let agent: ureq::Agent = mandara_install::http::config_builder()
        .timeout_global(Some(CHECK_TIMEOUT))
        .build()
        .into();
    let mut outdated = Vec::new();
    for batch in installed.chunks(AUR_RPC_BATCH) {
        let mut req = agent.get(AUR_RPC_INFO).header(
            "User-Agent",
            concat!("mandara-shell/", env!("CARGO_PKG_VERSION")),
        );
        for (name, _) in batch {
            req = req.query("arg[]", name);
        }
        let mut response = req
            .call()
            .map_err(|e| tf("The AUR couldn't be reached: {error}", &[("error", &e)]))?;
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        for (name, new) in parse_aur_info(&body)? {
            let Some((_, old)) = batch.iter().find(|(n, _)| *n == name) else {
                continue;
            };
            if *old != new && vercmp(old, &new) == Some(std::cmp::Ordering::Less) {
                outdated.push(Package::new(&name, old, &new, None));
            }
        }
    }
    Ok(outdated)
}

/// What `pacman -Qm` exiting with `code` said: its packages, none (only
/// pacman's silent "nothing matched" exit), or why it failed (any other
/// code, a signal, or a complaint on standard error).
fn foreign_packages(
    code: Option<i32>,
    out: &str,
    err: &str,
) -> Result<Vec<(String, String)>, String> {
    match code {
        Some(0) => Ok(parse_foreign(out)),
        Some(PACMAN_QUERY_NONE) if out.trim().is_empty() && err.trim().is_empty() => Ok(Vec::new()),
        _ => Err(failed("pacman", code, err)),
    }
}

/// `pacman -Qm`: `name version` lines (bounded).
pub fn parse_foreign(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?.to_string(), w.next()?.to_string()))
        })
        .take(AUR_MAX_FOREIGN)
        .collect()
}

/// The AUR web API's `info` answer: `(name, version)` of each result (none
/// is a valid answer), or why it isn't one: the API's own error, or JSON
/// without a result list.
pub fn parse_aur_info(json: &str) -> Result<Vec<(String, String)>, String> {
    #[derive(Deserialize)]
    struct Info {
        #[serde(rename = "type", default)]
        kind: String,
        #[serde(default)]
        error: Option<String>,
        results: Vec<Pkg>,
    }
    #[derive(Deserialize)]
    struct Failure {
        error: String,
    }
    #[derive(Deserialize)]
    struct Pkg {
        #[serde(rename = "Name")]
        name: String,
        #[serde(rename = "Version")]
        version: String,
    }
    let api_error = |error: &str| {
        // One bounded line of the server's text.
        let line = error
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default();
        if line.is_empty() {
            return tf(
                "Unexpected answer from the AUR: {error}",
                &[("error", &r#""type": "error""#)],
            );
        }
        tf(
            "The AUR answered with an error: {error}",
            &[("error", &&line[..line.floor_char_boundary(AUR_MAX_ERROR)])],
        )
    };
    match serde_json::from_str::<Info>(json) {
        Ok(Info { kind, error, .. }) if kind == "error" || error.is_some() => {
            Err(api_error(error.as_deref().unwrap_or_default()))
        }
        Ok(info) => Ok(info
            .results
            .into_iter()
            .map(|p| (p.name, p.version))
            .collect()),
        // An error answer without a result list.
        Err(e) => match serde_json::from_str::<Failure>(json) {
            Ok(f) => Err(api_error(&f.error)),
            Err(_) => Err(tf(
                "Unexpected answer from the AUR: {error}",
                &[("error", &e)],
            )),
        },
    }
}

/// pacman's own version order (`vercmp a b`: -1, 0 or 1).
fn vercmp(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let (code, out, _) = run("vercmp", &[a, b], CHECK_TIMEOUT).ok()?;
    if code != Some(0) {
        return None;
    }
    out.trim().parse::<i32>().ok().map(|n| n.cmp(&0))
}

// ── Cargo installs ────────────────────────────────────────────────────────

/// The cargo home: `$CARGO_HOME` (a relative path joins the current
/// directory), else `~/.cargo`.
pub fn cargo_home() -> Option<PathBuf> {
    match std::env::var_os("CARGO_HOME") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            Some(if dir.is_absolute() {
                dir
            } else {
                std::env::current_dir().ok()?.join(dir)
            })
        }
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")),
    }
}

/// The file `cargo install` keeps its records in (`$CARGO_HOME/.crates2.json`).
pub fn crates2_path() -> Option<PathBuf> {
    cargo_home().map(|home| home.join(".crates2.json"))
}

/// `cargo install`'s record file: `{"installs":{"{name} {version}
/// (registry+{url})":{…}}}`. Only crates.io registry installs have a version
/// here to compare; a git, path or private-registry install has none, and a
/// same-named crate from another registry is never merged. When a name appears
/// twice, overlapping binary sets keep the newer record; distinct binary sets
/// are retained. Bounded by [`CARGO_MAX_INSTALLS`] accepted crates.io records.
pub fn parse_crates2(text: &str) -> Result<Vec<InstalledCrate>, String> {
    parse_crates2_inner(text, Some(CARGO_MAX_INSTALLS))
}

fn parse_crates2_inner(text: &str, max: Option<usize>) -> Result<Vec<InstalledCrate>, String> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        installs: std::collections::BTreeMap<String, serde_json::Value>,
    }
    let file: File = serde_json::from_str(text).map_err(|e| {
        tf(
            "Could not read the cargo install list: {error}",
            &[("error", &e)],
        )
    })?;
    let mut out: Vec<InstalledCrate> = Vec::new();
    let mut accepted = 0usize;
    for (key, value) in file.installs {
        let Some((head, source)) = key.rsplit_once(" (") else {
            continue;
        };
        let registry = source.trim_end_matches(')');
        if !CRATES_IO_REGISTRIES.contains(&registry) {
            continue;
        }
        let Some((name, version)) = head.rsplit_once(' ') else {
            continue;
        };
        let Ok(version) = semver::Version::parse(version) else {
            continue;
        };
        if let Some(max) = max
            && accepted == max
        {
            break;
        }
        accepted += 1;
        let item = InstalledCrate {
            name: name.to_string(),
            version: version.to_string(),
            options: recorded_options(&value),
        };
        let overlaps = |entry: &InstalledCrate| {
            entry.name == name
                && (entry.options.bins.is_empty()
                    || item.options.bins.is_empty()
                    || entry
                        .options
                        .bins
                        .iter()
                        .any(|b| item.options.bins.contains(b)))
        };
        if let Some(old) = out.iter_mut().find(|entry| overlaps(entry)) {
            if semver::Version::parse(&old.version).is_ok_and(|o| version > o) {
                let old_bins = old.options.bins.clone();
                let new_bins = &item.options.bins;
                let keep_old_bins: Vec<String> = if old_bins.is_empty() || new_bins.is_empty() {
                    Vec::new()
                } else {
                    old_bins
                        .into_iter()
                        .filter(|b| !new_bins.contains(b))
                        .collect()
                };
                if keep_old_bins.is_empty() {
                    *old = item;
                } else {
                    let mut leftover = old.clone();
                    leftover.options.bins = keep_old_bins;
                    *old = item;
                    out.push(leftover);
                }
            }
        } else {
            out.push(item);
        }
    }
    out.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(out)
}

/// The install options cargo records in a `.crates2.json` value.
fn recorded_options(value: &serde_json::Value) -> CargoOptions {
    let strings = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let flag = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    CargoOptions {
        features: strings("features"),
        all_features: flag("all_features"),
        no_default_features: flag("no_default_features"),
        bins: strings("bins"),
        target: text("target"),
        profile: text("profile"),
    }
}

/// The crates.io sparse index path of `name`: 1 char `1/n`, 2 `2/n`,
/// 3 `3/x/n`, 4 and more `xx/yy/n` (the registry's own layout; its names are
/// ASCII).
pub fn index_path(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    if name.is_empty() || !name.is_ascii() {
        return None;
    }
    Some(match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    })
}

/// One version line of a crate's sparse index entry.
#[derive(Deserialize)]
struct IndexVersion {
    vers: String,
    #[serde(default)]
    yanked: bool,
}

/// The newest version a crate's sparse index offers: the highest non-yanked
/// stable (non-pre-release) version, or `None` when the body lists none.
pub fn parse_index_latest(text: &str) -> Option<semver::Version> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<IndexVersion>(line).ok())
        .filter(|entry| !entry.yanked)
        .filter_map(|entry| semver::Version::parse(&entry.vers).ok())
        .filter(|version| version.pre.is_empty())
        .max()
}

/// One crate's sparse index body: `Ok(Some(body))` when the registry answers,
/// `Ok(None)` when the crate isn't on it (404), `Err` on a transport failure.
fn fetch_index(agent: &ureq::Agent, name: &str) -> Result<Option<String>, ()> {
    let Some(path) = index_path(name) else {
        return Ok(None);
    };
    let url = format!("{CRATES_IO_INDEX}/{path}");
    match agent
        .get(&url)
        .header(
            "User-Agent",
            concat!("mandara-shell/", env!("CARGO_PKG_VERSION")),
        )
        .call()
    {
        Ok(mut response) if response.status().is_success() => response
            .body_mut()
            .read_to_string()
            .ok()
            .map(Some)
            .ok_or(()),
        Ok(_) => Ok(None),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(_) => Err(()),
    }
}

/// A Cargo check and whether every crate on crates.io was actually read.
struct CargoCheck {
    packages: Vec<Package>,
    partial: bool,
}

/// The cargo installs with a newer stable version on crates.io (blocking).
/// A partial check is an error: an update started from it would report
/// "up to date" for crates that were never checked.
pub fn cargo_outdated() -> Result<Vec<Package>, String> {
    cargo_outdated_from(crates2_path().as_deref(), true)
}

/// Cargo work for Update all. No install list means there is nothing to
/// update, so a machine that never ran `cargo install` can still update
/// the system and Flatpak. A list that exists and cannot be checked is
/// still an error.
pub fn cargo_outdated_for_all() -> Result<Vec<Package>, String> {
    cargo_outdated_from(crates2_path().as_deref(), false)
}

fn cargo_outdated_from(path: Option<&Path>, required: bool) -> Result<Vec<Package>, String> {
    if !required && cargo_list_absent(path)? {
        return Ok(Vec::new());
    }
    let check = cargo_check()?;
    if check.partial {
        return Err(t("crates.io could not be reached").to_string());
    }
    Ok(check.packages)
}

/// No Cargo home, or no install list. A list that exists but cannot be
/// inspected is an error: permission failures are not "nothing to update".
fn cargo_list_absent(path: Option<&Path>) -> Result<bool, String> {
    let Some(path) = path else {
        return Ok(true);
    };
    match std::fs::metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(tf(
            "Could not read the cargo install list: {error}",
            &[("error", &error)],
        )),
    }
}

fn cargo_check() -> Result<CargoCheck, String> {
    crate::offline::check()?;
    let Some(path) = crates2_path() else {
        return Err(t("No cargo home found (set CARGO_HOME)").to_string());
    };
    cargo_check_path(&path)
}

fn cargo_check_path(path: &Path) -> Result<CargoCheck, String> {
    crate::offline::check()?;
    let text = std::fs::read_to_string(path).map_err(|e| {
        tf(
            "Could not read the cargo install list: {error}",
            &[("error", &e)],
        )
    })?;
    let installed = parse_crates2(&text)?;
    if installed.is_empty() {
        return Ok(CargoCheck {
            packages: Vec::new(),
            partial: false,
        });
    }
    let deadline = std::time::Instant::now() + CHECK_TIMEOUT;
    let mut outdated = Vec::new();
    let mut checked = 0usize;
    let mut failed = 0usize;
    for chunk in installed.chunks(CARGO_CONCURRENCY) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            failed += chunk.len();
            continue;
        }
        let agent: ureq::Agent = mandara_install::http::config_builder()
            .timeout_global(Some(remaining))
            .build()
            .into();
        let handles: Vec<_> = chunk
            .iter()
            .map(|item| {
                let agent = agent.clone();
                let name = item.name.clone();
                std::thread::spawn(move || fetch_index(&agent, &name))
            })
            .collect();
        for (handle, installed_crate) in handles.into_iter().zip(chunk.iter()) {
            let old = &installed_crate.version;
            match handle.join() {
                Ok(Ok(Some(body))) => {
                    checked += 1;
                    let Some(latest) = parse_index_latest(&body) else {
                        continue;
                    };
                    let Ok(installed) = semver::Version::parse(old) else {
                        continue;
                    };
                    if latest > installed {
                        outdated.push(Package::cargo(
                            &installed_crate.name,
                            old,
                            &latest.to_string(),
                            installed_crate.options.clone(),
                        ));
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(())) | Err(_) => failed += 1,
            }
        }
    }
    if checked == 0 && failed > 0 {
        return Err(t("crates.io could not be reached").to_string());
    }
    Ok(CargoCheck {
        packages: outdated,
        partial: failed > 0,
    })
}

/// The binaries a crate still has recorded as installed, `None` when it
/// is no longer installed: a cached report or a long-running check must not
/// recreate a tool, or a binary, its owner removed.
pub fn cargo_installed_bins(name: &str) -> Result<Option<Vec<String>>, String> {
    let Some(path) = crates2_path() else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path).map_err(|e| {
        tf(
            "Could not read the cargo install list: {error}",
            &[("error", &e)],
        )
    })?;
    let installed = parse_crates2_inner(&text, None)?;
    Ok(installed_bins(&installed, name))
}

fn installed_bins(installed: &[InstalledCrate], name: &str) -> Option<Vec<String>> {
    let mut records = installed.iter().filter(|item| item.name == name).peekable();
    records.peek()?;
    Some(records.flat_map(|item| item.options.bins.iter().cloned()).collect())
}

/// A target of a cargo update: the crate name and its recorded options.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoTarget {
    pub name: String,
    #[serde(flatten)]
    pub options: CargoOptions,
}

impl CargoTarget {
    /// The target for one outdated crate as reported by a check.
    pub fn from_package(package: &Package) -> Self {
        Self {
            name: package.name.clone(),
            options: package.cargo.clone().unwrap_or_default(),
        }
    }
}

/// Checks every detected source (in parallel; blocking — call off the UI
/// thread).
pub fn check(opts: CheckOptions) -> CheckResult {
    if let Some(r) = fake_check() {
        return r;
    }
    let sources = detect(opts);
    let handles: Vec<_> = sources
        .into_iter()
        .map(|s| std::thread::spawn(move || check_source(&s)))
        .collect();
    let sources = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    CheckResult {
        sources,
        checked_at: chrono::Local::now().timestamp(),
    }
}

/// The sandbox's recorded system (`MANDARA_FAKE_SYSTEM_UPDATE` on Arch
/// with `MANDARA_FAKE_AUR`): the packages the recordings update, so the
/// panel lists what "Update all" then installs. Never in a release.
fn fake_check() -> Option<CheckResult> {
    #[cfg(all(feature = "fake-system-update", debug_assertions))]
    if let Some(helper) = crate::sysupdate::fake_aur() {
        let pkg =
            |name: &str, old: &str, new: &str, repo: &str| Package::new(name, old, new, Some(repo));
        let pacman = [
            "ca-certificates-mozilla 3.132-1 3.133-1",
            "expat 2.9.0-1 2.10.0-1",
            "libnghttp2 1.70.0-1 1.71.0-1",
            "libnghttp3 1.18.0-1 1.19.0-1",
            "libngtcp2 1.25.0-1 1.26.0-1",
            "lz4 1:1.10.0-2 1:1.11.0-1",
            "sqlite 3.54.0-1 3.54.1-1",
            "tzdata 2026e-1 2026f-1",
        ];
        let report = |kind: SourceKind, packages: Vec<Package>, command: String| SourceReport {
            kind,
            packages,
            error: None,
            hint: None,
            command,
        };
        let sources = vec![
            report(
                SourceKind::Pacman,
                pacman
                    .iter()
                    .filter_map(|l| {
                        let mut w = l.split(' ');
                        Some(pkg(w.next()?, w.next()?, w.next()?, "core"))
                    })
                    .collect(),
                update_command(SourceKind::Pacman, Some(helper.id())),
            ),
            report(
                SourceKind::Aur,
                vec![
                    pkg("cbonsai", "1.4.1-1", "1.4.2-1", "aur"),
                    pkg("nerdfetch", "8.5.4-1", "8.5.5-1", "aur"),
                    pkg("pfetch", "1.10.0-1", "1.11.0-1", "aur"),
                ],
                update_command(SourceKind::Aur, Some(helper.id())),
            ),
            report(
                SourceKind::Flatpak,
                vec![
                    pkg("org.gnome.Calculator", "48.1", "48.2", "stable"),
                    pkg("org.gnome.Platform", "", "", "48"),
                    pkg("com.spotify.Client", "1.2.50", "1.2.52", "stable"),
                ],
                update_command(SourceKind::Flatpak, None),
            ),
            report(
                SourceKind::Cargo,
                vec![
                    pkg("bacon", "3.26.0", "3.27.0", ""),
                    pkg("cargo-edit", "0.13.10", "0.13.11", ""),
                ],
                update_command(SourceKind::Cargo, None),
            ),
        ];
        return Some(CheckResult {
            sources,
            checked_at: chrono::Local::now().timestamp(),
        });
    }
    None
}

// ── Parsers ──────────────────────────────────────────────────────────────

/// `checkupdates`, `paru -Qua` and `yay -Qua`: `name old -> new` (a
/// trailing `[ignored]` marker is dropped).
pub fn parse_arrow_list(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (name, old, arrow, new) =
                (words.next()?, words.next()?, words.next()?, words.next()?);
            (arrow == "->").then(|| Package::new(name, old, new, None))
        })
        .collect()
}

/// `apt list --upgradable`:
/// `firefox/jammy-updates 120.0 amd64 [upgradable from: 119.0]`.
pub fn parse_apt(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| {
            let (head, from) = line.split_once("[upgradable from:")?;
            let old = from.trim().trim_end_matches(']').trim();
            let mut words = head.split_whitespace();
            let (name_suite, new) = (words.next()?, words.next()?);
            let (name, suite) = name_suite.split_once('/').unwrap_or((name_suite, ""));
            let suite = suite.split(',').next().unwrap_or_default();
            Some(Package::new(name, old, new, Some(suite)))
        })
        .collect()
}

/// `dnf check-update`: `name.arch  version  repo` rows (a long name may
/// wrap its version onto the next line); stops at "Obsoleting Packages".
pub fn parse_dnf(text: &str) -> Vec<Package> {
    let mut out = Vec::new();
    let mut carry: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Obsoleting") || line.starts_with("Security:") {
            break;
        }
        if line.is_empty() || line.starts_with("Last metadata") {
            continue;
        }
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let joined;
        if let Some(prev) = carry.take() {
            joined = format!("{prev} {line}");
            words = joined.split_whitespace().collect();
        }
        match words.as_slice() {
            [name] => carry = Some((*name).to_string()),
            [name_arch, version, repo, ..] if name_arch.contains('.') => {
                let name = name_arch
                    .rsplit_once('.')
                    .map(|(n, _)| n)
                    .unwrap_or(name_arch);
                out.push(Package::new(name, "", version, Some(repo)));
            }
            _ => {}
        }
    }
    out
}

/// `zypper list-updates` table: `S | Repository | Name | Current Version |
/// Available Version | Arch` (columns located by header when present).
pub fn parse_zypper(text: &str) -> Vec<Package> {
    let mut cols = (1usize, 2usize, 3usize, 4usize); // repo, name, current, available
    let mut out = Vec::new();
    for line in text.lines() {
        if !line.contains('|') || line.trim_start().starts_with("--") {
            continue;
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if let (Some(r), Some(n), Some(c), Some(a)) = (
            cells.iter().position(|c| *c == "Repository"),
            cells.iter().position(|c| *c == "Name"),
            cells.iter().position(|c| *c == "Current Version"),
            cells.iter().position(|c| *c == "Available Version"),
        ) {
            cols = (r, n, c, a);
            continue;
        }
        let get = |i: usize| cells.get(i).copied().unwrap_or_default();
        let name = get(cols.1);
        if name.is_empty() {
            continue;
        }
        out.push(Package::new(
            name,
            get(cols.2),
            get(cols.3),
            Some(get(cols.0)),
        ));
    }
    out
}

/// `xbps-install -Mun` (a dry run): `pkgver action arch repo size size`
/// rows; installs and updates are listed (the old version isn't shown).
pub fn parse_xbps(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| {
            let mut w = line.split_whitespace();
            let (pkgver, action) = (w.next()?, w.next()?);
            if !matches!(action, "update" | "install" | "downgrade") {
                return None;
            }
            let (name, version) = pkgver.rsplit_once('-')?;
            let repo = w.nth(1).and_then(|r| r.rsplit('/').next());
            Some(Package::new(name, "", version, repo))
        })
        .collect()
}

/// `name-1.2.3-r4` → (`name`, `1.2.3-r4`): apk versions end in `-r<n>`.
fn apk_split(pkgver: &str) -> Option<(&str, &str)> {
    let (rest, _) = pkgver.rsplit_once('-')?;
    let (name, _) = rest.rsplit_once('-')?;
    Some((name, &pkgver[name.len() + 1..]))
}

/// `apk list -u`: `busybox-1.36.1-r21 x86_64 {busybox} (GPL-2.0-only)
/// [upgradable from: busybox-1.36.1-r15]`.
pub fn parse_apk(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| {
            let (head, from) = line.split_once("[upgradable from: ")?;
            let (name, new) = apk_split(head.split_whitespace().next()?)?;
            let old = apk_split(from.trim().trim_end_matches(']')).map_or("", |(_, v)| v);
            Some(Package::new(name, old, new, None))
        })
        .collect()
}

/// `pkg version -vRUl '<'`: `name-1.2.3_1   <   needs updating (remote
/// has 1.2.4)`, one line per outdated package (pkg versions never contain
/// `-`, so the last one ends the name).
pub fn parse_pkg_version(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| {
            let (head, rest) = line.split_once(" needs updating (")?;
            let pkgver = head.split_whitespace().next()?;
            let (name, old) = pkgver.rsplit_once('-')?;
            let (repo, new) = rest.trim_end().trim_end_matches(')').split_once(" has ")?;
            Some(Package::new(name, old, new.trim(), Some(repo.trim())))
        })
        .collect()
}

/// `flatpak remote-ls --updates` and `flatpak list`, both with
/// `--columns=application,version,branch` (tab-separated). The installed
/// list supplies the old version; refs are matched by app and branch.
pub fn parse_flatpak(updates: &str, installed: &str) -> Vec<Package> {
    let rows = |text: &str| -> Vec<(String, String, String)> {
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let mut c = l.split('\t').map(str::trim);
                (
                    c.next().unwrap_or_default().to_string(),
                    c.next().unwrap_or_default().to_string(),
                    c.next().unwrap_or_default().to_string(),
                )
            })
            // A header row only appears on a terminal, but be safe.
            .filter(|(app, _, _)| !app.is_empty() && app != "Application ID")
            .collect()
    };
    let have = rows(installed);
    rows(updates)
        .into_iter()
        .map(|(app, new, branch)| {
            let old = have
                .iter()
                .find(|(a, _, b)| *a == app && *b == branch)
                .map(|(_, v, _)| v.as_str())
                .unwrap_or_default();
            Package::new(&app, old, &new, Some(&branch))
        })
        .collect()
}

/// Splits `new` into the part shared with `old` and the changed rest, cut
/// at the last version separator before the first difference
/// (`1.2.3-1` → `1.2.4-1` gives `("1.2.", "4-1")`).
pub fn version_split<'a>(old: &str, new: &'a str) -> (&'a str, &'a str) {
    let common = old
        .char_indices()
        .zip(new.chars())
        .take_while(|((_, a), b)| a == b)
        .map(|((i, a), _)| i + a.len_utf8())
        .last()
        .unwrap_or(0);
    if common >= new.len() && old.len() == new.len() {
        return (new, "");
    }
    let cut = new[..common]
        .rfind(|c: char| ".-:+_~".contains(c))
        .map(|i| i + 1)
        .unwrap_or(0);
    new.split_at(cut)
}

// ── Terminal ─────────────────────────────────────────────────────────────

/// Quotes `s` for `sh` (single quotes).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The script run inside the terminal: the command, then a prompt so the
/// window stays open to read the result.
pub fn terminal_script(command: &str, prompt: &str) -> String {
    format!("{command}; printf '\\n%s ' {}; read -r _", sh_quote(prompt))
}

/// argv that runs `script` with `sh -c` in `terminal` (`ghostty`, a path,
/// or a command with its own flags such as `kitty --single-instance`).
pub fn terminal_argv(terminal: &str, script: &str) -> Vec<String> {
    let mut argv = mandara_config::apps::command_words(terminal);
    let base = argv
        .first()
        .map(|p| {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(p)
                .to_string()
        })
        .unwrap_or_default();
    let tail: &[&str] = match base.as_str() {
        "kitty" | "foot" => &[],
        "wezterm" => &["start", "--"],
        "konsole" | "xterm" | "alacritty" | "ghostty" | "gnome-terminal" => &["-e"],
        _ => &["-e"],
    };
    // gnome-terminal wants `--` rather than `-e` for argv-style commands.
    let tail: &[&str] = if base == "gnome-terminal" {
        &["--"]
    } else {
        tail
    };
    argv.extend(tail.iter().map(|s| s.to_string()));
    argv.extend(["sh".to_string(), "-c".to_string(), script.to_string()]);
    argv
}

/// The configured terminal, or the first known one on `$PATH`.
pub fn resolve_terminal(configured: &str) -> Option<String> {
    let configured = configured.trim();
    if !configured.is_empty() {
        return Some(configured.to_string());
    }
    TERMINALS.into_iter().find(|t| has(t)).map(str::to_string)
}

/// Opens `command` in a terminal, detached from the shell's process group.
/// Returns the terminal used.
pub fn open_terminal(configured: &str, command: &str) -> Result<String, String> {
    use std::os::unix::process::CommandExt as _;
    let terminal = resolve_terminal(configured).ok_or_else(|| {
        t("No terminal found — set one in Studio → Plugins → Updates").to_string()
    })?;
    let argv = terminal_argv(
        &terminal,
        &terminal_script(command, t("Press Enter to close")),
    );
    let child = Command::new(&argv[0])
        .args(&argv[1..])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            tf(
                "Could not start {terminal}: {error}",
                &[("terminal", &terminal), ("error", &e)],
            )
        })?;
    // Reap it when it exits so it doesn't linger as a zombie.
    crate::reaper::adopt(child);
    Ok(terminal)
}

// ── Arch news ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewsItem {
    pub title: String,
    pub link: String,
    /// Unix seconds, when the feed's date parses.
    pub published: Option<i64>,
}

fn decode_entities(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("<![CDATA[")
        .and_then(|x| x.strip_suffix("]]>"))
        .unwrap_or(s);
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn tag<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(&block[start..end])
}

/// Items of an RSS 2.0 feed (title, link, pubDate), newest first as served.
pub fn parse_rss(xml: &str) -> Vec<NewsItem> {
    xml.split("<item>")
        .skip(1)
        .filter_map(|chunk| {
            let block = chunk.split("</item>").next()?;
            let title = decode_entities(tag(block, "title")?);
            let link = tag(block, "link").map(decode_entities).unwrap_or_default();
            let published = tag(block, "pubDate")
                .and_then(|d| chrono::DateTime::parse_from_rfc2822(d.trim()).ok())
                .map(|d| d.timestamp());
            (!title.is_empty()).then_some(NewsItem {
                title,
                link,
                published,
            })
        })
        .take(NEWS_ITEMS)
        .collect()
}

/// Fetches the Arch Linux news feed (blocking).
pub fn fetch_news() -> Result<Vec<NewsItem>, String> {
    crate::offline::check()?;
    let agent: ureq::Agent = mandara_install::http::config_builder()
        .timeout_global(Some(NEWS_TIMEOUT))
        .build()
        .into();
    let err = |e: &dyn std::fmt::Display| tf("Arch news request failed: {error}", &[("error", e)]);
    let mut response = agent
        .get(ARCH_NEWS_URL)
        .header(
            "User-Agent",
            concat!("mandara-shell/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|e| err(&e))?;
    let body = response.body_mut().read_to_string().map_err(|e| err(&e))?;
    Ok(parse_rss(&body))
}

#[cfg(test)]
mod tests {
    #[test]
    fn image_based_systems_check_only_flatpak_and_cargo() {
        for kind in super::SourceKind::ALL {
            assert!(super::checked_on(kind, false), "{kind:?}");
            assert_eq!(
                super::checked_on(kind, true),
                kind == super::SourceKind::Flatpak || kind == super::SourceKind::Cargo,
                "{kind:?}"
            );
        }
    }

    use super::*;

    const CHECKUPDATES: &str = "brave-bin 1:1.97.59-1 -> 1:1.98.60-1\ngcc 16.2.1+r23+gd564253eb6c8-1 -> 16.2.1+r23+gd564253eb6c8-3\nlinux 6.17.1.arch1-1 -> 6.17.2.arch1-1\n";
    const PARU: &str = "cmus-git v2.12.0.r64.ge82cc1f-1 -> latest-commit\npiper-tts-bin 2023.11.14-1 -> 2023.11.14-2\nheld-pkg 1.0-1 -> 1.1-1 [ignored]\n:: warning noise\n";
    const APT: &str = "Listing... Done\nfirefox/jammy-updates,jammy-security 120.0+build2-0ubuntu0.22.04.1 amd64 [upgradable from: 119.0+build2-0ubuntu0.22.04.1]\nlibc6/jammy-updates 2.35-0ubuntu3.5 amd64 [upgradable from: 2.35-0ubuntu3.4]\n";
    const DNF: &str = "\nfirefox.x86_64                     120.0-1.fc39                 updates\nkernel.x86_64   6.6.2-201.fc39   updates\nsome-really-long-package-name-that-wraps.noarch\n                     2.0-1.fc39    fedora\n\nObsoleting Packages\ngrub2-tools.x86_64  1:2.06-100.fc39  updates\n";
    const ZYPPER: &str = "S | Repository        | Name     | Current Version | Available Version | Arch\n--+-------------------+----------+-----------------+-------------------+-------\nv | repo-oss          | bash     | 5.2.15-1.1      | 5.2.21-1.1        | x86_64\nv | repo-update       | vim      | 9.0.1-1         | 9.0.2-1           | x86_64\n";
    const FLATPAK_UPDATES: &str = "org.freedesktop.Platform.GL.default\t26.2.5\t26.08\norg.gnome.Platform\t\t50\ncom.spotify.Client\t1.2.50\tstable\n";
    const FLATPAK_LIST: &str = "com.spotify.Client\t1.2.42\tstable\norg.freedesktop.Platform.GL.default\t26.2.4\t26.08\norg.freedesktop.Platform.GL.default\t25.1\t25.08\n";
    const RSS: &str = r#"<?xml version="1.0" encoding="utf-8"?><rss version="2.0"><channel><title>Arch Linux: Recent news updates</title><link>https://archlinux.org/news/</link>
<item><title>Manual intervention for pacman &amp; keyring &#8212; 7.0</title><link>https://archlinux.org/news/manual-intervention/</link><description>&lt;p&gt;text&lt;/p&gt;</description><pubDate>Tue, 20 Oct 2026 12:00:00 +0000</pubDate></item>
<item><title><![CDATA[Valkey replaces Redis]]></title><link>https://archlinux.org/news/valkey/</link><pubDate>bad date</pubDate></item>
</channel></rss>"#;

    #[test]
    fn parses_checkupdates_and_aur_helpers() {
        let p = parse_arrow_list(CHECKUPDATES);
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[0],
            Package::new("brave-bin", "1:1.97.59-1", "1:1.98.60-1", None)
        );
        let a = parse_arrow_list(PARU);
        assert_eq!(
            a.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["cmus-git", "piper-tts-bin", "held-pkg"]
        );
        assert_eq!(a[0].new, "latest-commit");
        assert_eq!(a[2].new, "1.1-1");
    }

    #[test]
    fn parses_apt() {
        let p = parse_apt(APT);
        assert_eq!(p.len(), 2);
        assert_eq!(
            p[0],
            Package::new(
                "firefox",
                "119.0+build2-0ubuntu0.22.04.1",
                "120.0+build2-0ubuntu0.22.04.1",
                Some("jammy-updates")
            )
        );
        assert_eq!(p[1].old, "2.35-0ubuntu3.4");
    }

    #[test]
    fn parses_dnf_with_wrapping_and_obsoletes() {
        let p = parse_dnf(DNF);
        assert_eq!(
            p.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            [
                "firefox",
                "kernel",
                "some-really-long-package-name-that-wraps"
            ]
        );
        assert_eq!(p[2].new, "2.0-1.fc39");
        assert_eq!(p[2].repo.as_deref(), Some("fedora"));
        assert!(p[0].old.is_empty());
    }

    #[test]
    fn parses_zypper_table() {
        let p = parse_zypper(ZYPPER);
        assert_eq!(
            p,
            vec![
                Package::new("bash", "5.2.15-1.1", "5.2.21-1.1", Some("repo-oss")),
                Package::new("vim", "9.0.1-1", "9.0.2-1", Some("repo-update"))
            ]
        );
    }

    /// Recorded in clean Void (xbps 0.59) and Alpine 3.19 containers.
    #[test]
    fn parses_xbps_and_apk() {
        let x = parse_xbps(
            "libxcrypt-compat-4.4.38_1 install x86_64 https://repo-default.voidlinux.org/current 206920 89590\nglibc-2.41_1 update x86_64 https://repo-default.voidlinux.org/current 33363382 9170635\n",
        );
        assert_eq!(
            x,
            vec![
                Package::new("libxcrypt-compat", "", "4.4.38_1", Some("current")),
                Package::new("glibc", "", "2.41_1", Some("current"))
            ]
        );
        let a = parse_apk(
            "busybox-binsh-1.36.1-r21 x86_64 {busybox} (GPL-2.0-only) [upgradable from: busybox-binsh-1.36.1-r15]\nmusl-1.2.4_git20230717-r6 x86_64 {musl} (MIT) [upgradable from: musl-1.2.4_git20230717-r4]\nnoise\n",
        );
        assert_eq!(
            a,
            vec![
                Package::new("busybox-binsh", "1.36.1-r15", "1.36.1-r21", None),
                Package::new("musl", "1.2.4_git20230717-r4", "1.2.4_git20230717-r6", None)
            ]
        );
        assert_eq!(SourceKind::from_id("xbps"), Some(SourceKind::Xbps));
    }

    /// `pkg version -vRUl '<'` as pkg 2.x prints it (name and version
    /// padded to 35 columns, the status character, the verbose note).
    const PKG_VERSION: &str = "curl-8.22.0                        <   needs updating (remote has 8.23.0)\ndrm-61-kmod-6.1.128.1404000_10     <   needs updating (remote has 6.1.128.1404000_11)\npy311-setuptools-63.1.0_3          <   needs updating (remote has 80.9.0)\nsqlite3-3.54.0,1                   <   needs updating (remote has 3.54.1,1)\n";

    #[test]
    fn parses_pkg_version() {
        let p = parse_pkg_version(PKG_VERSION);
        assert_eq!(p.len(), 4);
        assert_eq!(
            p[0],
            Package::new("curl", "8.22.0", "8.23.0", Some("remote"))
        );
        assert_eq!(
            p[1],
            Package::new(
                "drm-61-kmod",
                "6.1.128.1404000_10",
                "6.1.128.1404000_11",
                Some("remote")
            ),
            "dashes in the name"
        );
        assert_eq!(p[2].name, "py311-setuptools");
        assert_eq!(
            (p[3].old.as_str(), p[3].new.as_str()),
            ("3.54.0,1", "3.54.1,1"),
            "epochs stay in the version"
        );
        assert!(
            parse_pkg_version("pkg-2.9.0                          =   up-to-date with remote\n")
                .is_empty()
        );
        assert_eq!(SourceKind::from_id("pkg"), Some(SourceKind::Pkg));
        assert_eq!(update_command(SourceKind::Pkg, None), "sudo pkg upgrade");
        assert_eq!(
            combined_command(&[SourceKind::Flatpak, SourceKind::Pkg], None),
            "sudo pkg upgrade && flatpak update"
        );
    }

    #[test]
    fn parses_flatpak_matching_branches() {
        let p = parse_flatpak(FLATPAK_UPDATES, FLATPAK_LIST);
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[0],
            Package::new(
                "org.freedesktop.Platform.GL.default",
                "26.2.4",
                "26.2.5",
                Some("26.08")
            )
        );
        assert_eq!(p[1], Package::new("org.gnome.Platform", "", "", Some("50")));
        assert_eq!(p[2].old, "1.2.42");
    }

    #[test]
    fn splits_versions_at_separators() {
        assert_eq!(version_split("1.2.3-1", "1.2.4-1"), ("1.2.", "4-1"));
        assert_eq!(
            version_split("1:1.97.59-1", "1:1.98.60-1"),
            ("1:1.", "98.60-1")
        );
        assert_eq!(
            version_split("16.2.1+r23-1", "16.2.1+r23-3"),
            ("16.2.1+r23-", "3")
        );
        assert_eq!(version_split("", "2.0"), ("", "2.0"));
        assert_eq!(
            version_split("v2.12", "latest-commit"),
            ("", "latest-commit")
        );
        assert_eq!(version_split("1.0", "1.0"), ("1.0", ""));
        assert_eq!(version_split("1.9", "1.10"), ("1.", "10"));
    }

    /// A recorded `.crates2.json`: registry installs (kept), a git install
    /// and a path install (skipped — no registry version), and the same crate
    /// twice at two versions (the newest wins).
    const CRATES2: &str = r#"{"installs":{"bacon 3.27.0 (registry+https://github.com/rust-lang/crates.io-index)":{"version_req":"=3.27.0","bins":["bacon"]},"cargo-edit 0.13.10 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["cargo-edit"]},"cargo-edit 0.13.11 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["cargo-edit"]},"old-tool 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["tool-a"]},"old-tool 2.0.0 (registry+https://github.com/rust-lang/crates.io-index)":{"bins":["tool-b"]},"some-git-tool 9.9.9 (git+https://github.com/example/tool)":{"bins":["x"]},"local-thing 0.1.0 (path+file:///home/user/local)":{"bins":["y"]}}}"#;

    #[test]
    fn parses_crates2_registry_installs_only() {
        let installed = parse_crates2(CRATES2).unwrap();
        assert_eq!(
            installed,
            vec![
                InstalledCrate {
                    name: "bacon".into(),
                    version: "3.27.0".into(),
                    options: CargoOptions {
                        bins: vec!["bacon".into()],
                        ..CargoOptions::default()
                    }
                },
                InstalledCrate {
                    name: "cargo-edit".into(),
                    version: "0.13.11".into(),
                    options: CargoOptions {
                        bins: vec!["cargo-edit".into()],
                        ..CargoOptions::default()
                    }
                },
                InstalledCrate {
                    name: "old-tool".into(),
                    version: "1.0.0".into(),
                    options: CargoOptions {
                        bins: vec!["tool-a".into()],
                        ..CargoOptions::default()
                    }
                },
                InstalledCrate {
                    name: "old-tool".into(),
                    version: "2.0.0".into(),
                    options: CargoOptions {
                        bins: vec!["tool-b".into()],
                        ..CargoOptions::default()
                    }
                },
            ],
            "git and path installs are skipped, the newest overlapping duplicate wins, distinct binaries stay"
        );
    }

    #[test]
    fn installed_bins_follow_the_current_record() {
        let record = |bins: &[&str]| InstalledCrate {
            name: "foo".into(),
            version: "1.0.0".into(),
            options: CargoOptions {
                bins: bins.iter().map(|b| b.to_string()).collect(),
                ..Default::default()
            },
        };
        assert_eq!(installed_bins(&[record(&["tool-b"])], "foo"), Some(vec!["tool-b".to_string()]));
        assert_eq!(installed_bins(&[record(&["tool-b"])], "bar"), None);
        assert_eq!(
            installed_bins(&[record(&["tool-a"]), record(&["tool-b"])], "foo"),
            Some(vec!["tool-a".to_string(), "tool-b".to_string()])
        );
    }

    #[test]
    fn parse_crates2_rejects_broken_records() {
        assert!(parse_crates2("not json").is_err());
        assert!(parse_crates2("").is_err());
        assert!(parse_crates2(r#"{"installs": "nope"}"#).is_err());
        assert_eq!(parse_crates2(r#"{"installs":{}}"#).unwrap(), Vec::new());
        assert_eq!(parse_crates2(r#"{"installs":{"x 1.0.0 (git+https://e/x)":{"bins":[]},"y (registry+e)":{"bins":[]},"z 1.0.0 (registry+https://packages.example.com/index/)":{"bins":[]}}}"#).unwrap(), Vec::new());
    }

    #[test]
    fn parses_crates2_options_and_sparse_crates_io() {
        let text = r#"{"installs":{"tool 1.0.0 (sparse+https://index.crates.io/)":{"features":["a","b"],"all_features":true,"no_default_features":true,"bins":["tool","tool-helper"],"target":"x86_64-unknown-linux-musl","profile":"dev"}}}"#;
        assert_eq!(
            parse_crates2(text).unwrap(),
            vec![InstalledCrate {
                name: "tool".into(),
                version: "1.0.0".into(),
                options: CargoOptions {
                    features: vec!["a".into(), "b".into()],
                    all_features: true,
                    no_default_features: true,
                    bins: vec!["tool".into(), "tool-helper".into()],
                    target: Some("x86_64-unknown-linux-musl".into()),
                    profile: Some("dev".into()),
                },
            }]
        );
    }

    #[test]
    fn index_paths_follow_the_registry_layout() {
        assert_eq!(index_path("a").as_deref(), Some("1/a"));
        assert_eq!(index_path("ab").as_deref(), Some("2/ab"));
        assert_eq!(index_path("abc").as_deref(), Some("3/a/abc"));
        assert_eq!(index_path("abcd").as_deref(), Some("ab/cd/abcd"));
        assert_eq!(
            index_path("cargo-edit").as_deref(),
            Some("ca/rg/cargo-edit")
        );
        assert_eq!(index_path("serde").as_deref(), Some("se/rd/serde"));
        assert_eq!(index_path("MyCrate").as_deref(), Some("my/cr/mycrate"));
        assert_eq!(index_path(""), None);
        assert_eq!(index_path("cráte"), None);
    }

    #[test]
    fn index_latest_is_the_newest_stable_unyanked_version() {
        let body = concat!(
            r#"{"name":"x","vers":"0.1.0","yanked":false}"#,
            "\n",
            r#"{"name":"x","vers":"0.2.0","yanked":false}"#,
            "\n",
            r#"{"name":"x","vers":"0.3.0","yanked":true}"#,
            "\n",
            r#"{"name":"x","vers":"0.4.0-alpha.1","yanked":false}"#,
            "\n",
            r#"{"name":"x","vers":"1.0.0","yanked":false}"#,
            "\n",
            "not json\n",
        );
        assert_eq!(parse_index_latest(body).unwrap().to_string(), "1.0.0");
        let yanked_newest = concat!(
            r#"{"name":"x","vers":"1.0.0","yanked":false}"#,
            "\n",
            r#"{"name":"x","vers":"2.0.0","yanked":true}"#,
            "\n",
        );
        assert_eq!(
            parse_index_latest(yanked_newest).unwrap().to_string(),
            "1.0.0"
        );
        assert_eq!(
            parse_index_latest(r#"{"name":"x","vers":"2.0.0-rc.1","yanked":false}"#),
            None
        );
        assert_eq!(
            parse_index_latest(r#"{"name":"x","vers":"2.0.0","yanked":true}"#),
            None
        );
        assert_eq!(parse_index_latest(""), None);
        assert_eq!(parse_index_latest("garbage\ngarbage\n"), None);
        assert_eq!(
            parse_index_latest(r#"{"name":"x","vers":"1.2.3"}"#)
                .unwrap()
                .to_string(),
            "1.2.3"
        );
    }

    #[test]
    fn cargo_source_id_label_and_command() {
        assert_eq!(SourceKind::from_id("cargo"), Some(SourceKind::Cargo));
        assert_eq!(SourceKind::from_id("CARGO"), Some(SourceKind::Cargo));
        assert_eq!(SourceKind::Cargo.label(), "Cargo");
        assert_eq!(
            update_command(SourceKind::Cargo, None),
            "cargo install-update -a"
        );
        // `combined_command` sorts the kinds; Flatpak precedes Cargo.
        assert_eq!(
            combined_command(&[SourceKind::Cargo, SourceKind::Flatpak], None),
            "flatpak update && cargo install-update -a"
        );
    }

    #[test]
    fn commands_and_combination() {
        assert_eq!(update_command(SourceKind::Pacman, Some("paru")), "paru");
        assert_eq!(update_command(SourceKind::Pacman, None), "sudo pacman -Syu");
        assert_eq!(update_command(SourceKind::Aur, Some("yay")), "yay -Sua");
        assert_eq!(
            combined_command(
                &[SourceKind::Aur, SourceKind::Pacman, SourceKind::Flatpak],
                Some("paru")
            ),
            "paru && flatpak update"
        );
        assert_eq!(combined_command(&[SourceKind::Aur], Some("paru")), "paru");
        assert_eq!(
            combined_command(&[SourceKind::Pacman, SourceKind::Flatpak], None),
            "sudo pacman -Syu && flatpak update"
        );
        assert_eq!(SourceKind::from_id("FLATPAK"), Some(SourceKind::Flatpak));
        // Every helper's own terminal commands.
        assert_eq!(
            update_command(SourceKind::Aur, Some("shelly")),
            "shelly upgrade aur"
        );
        assert_eq!(update_command(SourceKind::Aur, Some("aura")), "aura -Au");
        assert_eq!(
            update_command(SourceKind::Pacman, Some("aura")),
            "sudo pacman -Syu && aura -Au"
        );
        assert_eq!(
            combined_command(&[SourceKind::Aur], Some("shelly")),
            "shelly upgrade standard && shelly upgrade aur"
        );
        assert_eq!(
            combined_command(&[SourceKind::Aur, SourceKind::Flatpak], Some("pikaur")),
            "pikaur -Syu && flatpak update"
        );
    }

    #[test]
    fn aur_web_api_answers() {
        let foreign = parse_foreign("cbonsai 1.4.1-1\nyay-bin 13.0.0-1\n\nbroken\n");
        assert_eq!(
            foreign,
            [
                ("cbonsai".to_string(), "1.4.1-1".to_string()),
                ("yay-bin".to_string(), "13.0.0-1".to_string())
            ]
        );
        let json = r#"{"resultcount":2,"results":[{"Name":"cbonsai","Version":"1.4.2-1","Depends":["ncurses"]},{"Name":"yay-bin","Version":"13.1.0-1"}],"type":"multiinfo","version":5}"#;
        assert_eq!(
            parse_aur_info(json).unwrap(),
            [
                ("cbonsai".to_string(), "1.4.2-1".to_string()),
                ("yay-bin".to_string(), "13.1.0-1".to_string())
            ]
        );
    }

    #[test]
    fn aur_web_api_errors_are_check_failures() {
        let ok = |json: &str| parse_aur_info(json).unwrap();
        let err = |json: &str| parse_aur_info(json).unwrap_err();
        // A valid answer with no results (none of the packages is in the AUR).
        assert!(ok(r#"{"resultcount":0,"results":[],"type":"multiinfo","version":5}"#).is_empty());
        let json = r#"{"resultcount":1,"results":[{"Name":"cbonsai","Version":"1.4.2-1"}],"type":"multiinfo","version":5}"#;
        assert_eq!(ok(json), [("cbonsai".to_string(), "1.4.2-1".to_string())]);
        // The API's own errors, with or without an (empty) result list.
        let e = err(
            r#"{"error":"Too many package results.","resultcount":0,"results":[],"type":"error","version":5}"#,
        );
        assert!(e.contains("Too many package results."), "{e}");
        assert!(
            err(r#"{"error":"Too many package results.","resultcount":0,"type":"error"}"#)
                .contains("Too many package results.")
        );
        let e = err(r#"{"resultcount":0,"results":[],"type":"error","version":5}"#);
        assert!(
            e.ends_with(r#""type": "error""#),
            "an error without its text still fails: {e}"
        );
        // Not an answer at all.
        for bad in [
            "not json",
            "",
            "{}",
            r#"{"resultcount":0,"type":"multiinfo"}"#,
            r#"{"results":[{"Name":"cbonsai"}]}"#,
            "<html>502 Bad Gateway</html>",
        ] {
            assert!(parse_aur_info(bad).is_err(), "{bad:?}");
        }
        // The server's text is one bounded line.
        let long = format!(
            r#"{{"error":"{}\nsecond line","type":"error"}}"#,
            "é".repeat(400)
        );
        let e = err(&long);
        assert!(
            !e.contains('\n') && !e.contains("second line") && e.len() < AUR_MAX_ERROR + 100,
            "{e}"
        );
    }

    #[test]
    fn only_pacmans_silent_no_match_is_no_foreign_packages() {
        // Measured with pacman 7.1: `-Qm` on a database with no foreign
        // packages exits 1 and prints nothing on either stream.
        assert_eq!(foreign_packages(Some(1), "", ""), Ok(Vec::new()));
        assert_eq!(foreign_packages(Some(1), "\n", " \n"), Ok(Vec::new()));
        assert_eq!(
            foreign_packages(Some(0), "cbonsai 1.4.1-1\n", ""),
            Ok(vec![("cbonsai".to_string(), "1.4.1-1".to_string())])
        );
        // Warnings on success don't make it fail.
        assert_eq!(
            foreign_packages(Some(0), "cbonsai 1.4.1-1\n", "warning: something\n").map(|p| p.len()),
            Ok(1)
        );
        // A failure with an explanation (a missing config, missing sync
        // databases), even with no output.
        let e = foreign_packages(
            Some(1),
            "",
            "error: config file /etc/pacman.conf could not be read: No such file or directory\n",
        )
        .unwrap_err();
        assert!(e.contains("could not be read"), "{e}");
        assert!(
            foreign_packages(
                Some(1),
                "",
                "warning: database file for 'core' does not exist (use '-Sy' to download)\n"
            )
            .is_err()
        );
        // Output with a failing exit is not a complete list.
        assert!(foreign_packages(Some(1), "cbonsai 1.4.1-1\n", "").is_err());
        // Any other exit code, or a signal.
        assert!(foreign_packages(Some(2), "", "").is_err());
        assert!(foreign_packages(Some(127), "", "").is_err());
        assert!(foreign_packages(None, "", "").is_err());
        assert!(foreign_packages(None, "cbonsai 1.4.1-1\n", "").is_err());
    }

    #[test]
    fn terminal_argv_per_terminal() {
        let s = "paru";
        assert_eq!(
            terminal_argv("ghostty", s),
            ["ghostty", "-e", "sh", "-c", "paru"]
        );
        assert_eq!(terminal_argv("kitty", s), ["kitty", "sh", "-c", "paru"]);
        assert_eq!(terminal_argv("foot", s), ["foot", "sh", "-c", "paru"]);
        assert_eq!(
            terminal_argv("alacritty", s),
            ["alacritty", "-e", "sh", "-c", "paru"]
        );
        assert_eq!(
            terminal_argv("wezterm", s),
            ["wezterm", "start", "--", "sh", "-c", "paru"]
        );
        assert_eq!(
            terminal_argv("/usr/bin/kitty --single-instance", s),
            ["/usr/bin/kitty", "--single-instance", "sh", "-c", "paru"]
        );
        assert_eq!(
            terminal_argv("gnome-terminal", s),
            ["gnome-terminal", "--", "sh", "-c", "paru"]
        );
        assert_eq!(resolve_terminal("  foot "), Some("foot".into()));
    }

    #[test]
    fn terminal_script_quotes_prompt() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        let script = terminal_script("sudo pacman -Syu", "Press Enter to close");
        assert_eq!(
            script,
            "sudo pacman -Syu; printf '\\n%s ' 'Press Enter to close'; read -r _"
        );
    }

    #[test]
    fn parses_rss_items() {
        let items = parse_rss(RSS);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].title,
            "Manual intervention for pacman & keyring — 7.0"
        );
        assert_eq!(
            items[0].link,
            "https://archlinux.org/news/manual-intervention/"
        );
        assert_eq!(items[0].published, Some(1_792_497_600));
        assert_eq!(items[1].title, "Valkey replaces Redis");
        assert_eq!(items[1].published, None);
        assert_eq!(
            decode_entities("a & b &unknown; &#x41;"),
            "a & b &unknown; A"
        );
    }

    #[test]
    fn finds_programs_on_path() {
        assert!(find_program("sh").is_some());
        assert!(find_program("definitely-not-a-real-program-mandara").is_none());
    }

    /// Live, read-only: runs the real checks on this machine.
    #[test]
    #[ignore]
    fn live_check() {
        let sources = detect(CheckOptions::default());
        println!("sources: {sources:#?}");
        let r = check(CheckOptions::default());
        for s in &r.sources {
            println!(
                "{:?}: {} packages, error {:?}, hint {:?}",
                s.kind,
                s.packages.len(),
                s.error,
                s.hint
            );
            for p in s.packages.iter().take(3) {
                println!("  {} {} -> {}", p.name, p.old, p.new);
            }
        }
    }

    #[test]
    fn update_all_treats_a_missing_cargo_list_as_no_work() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join(".crates2.json");
        assert!(
            cargo_outdated_from(Some(&missing), false)
                .unwrap()
                .is_empty()
        );
        assert!(cargo_outdated_from(None, false).unwrap().is_empty());
        std::fs::write(&missing, "not json").unwrap();
        assert!(cargo_check_path(&missing).is_err());
        let blocker = dir.path().join("not-a-folder");
        std::fs::write(&blocker, b"x").unwrap();
        let blocked = blocker.join(".crates2.json");
        assert!(
            cargo_list_absent(Some(&blocked)).is_err(),
            "a list that cannot be inspected is not treated as missing"
        );
    }

    #[test]
    #[ignore]
    fn live_news() {
        let items = fetch_news().expect("news");
        println!("{items:#?}");
        assert!(!items.is_empty());
    }
}
