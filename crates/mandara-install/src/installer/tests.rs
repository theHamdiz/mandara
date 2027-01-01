//! The install flow against a recording fake host and fixture trees: no
//! command runs, nothing is downloaded and nothing outside a temp folder
//! is touched.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::*;
use crate::host::{Fetch, Output, Row};
use crate::release::tests::tarball;
use mandara_delta::signing::sign;

/// The tests' release key (private, hex).
fn test_key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| sign::generate().unwrap().0)
}

/// Publishes `SHA256SUMS` for `files` at `base`, signed with the test key.
fn signed_sums(host: &mut FakeHost, base: &str, files: &[(&str, &[u8])]) -> String {
    let sums: String = files.iter().map(|(name, data)| format!("{}  {name}\n", mandara_delta::sha256_hex(data))).collect();
    host.fetches.insert(format!("{base}/SHA256SUMS"), sums.clone().into_bytes());
    host.fetches.insert(format!("{base}/SHA256SUMS.sig"), sign::sign(test_key(), sums.as_bytes()).unwrap().into_bytes());
    sums
}

#[derive(Default)]
struct FakeHost {
    programs: HashSet<String>,
    fetches: HashMap<String, Vec<u8>>,
    fetch_errors: HashMap<String, Fetch>,
    /// Commands (argv joined by spaces) that fail.
    failing: HashSet<String>,
    /// Commands that fail the first time only.
    failing_once: HashSet<String>,
    /// Commands that fail with this exit code.
    codes: HashMap<String, i32>,
    answers: Option<bool>,
    /// What a numbered choice gets (`None`: no terminal).
    choice: Option<usize>,
    /// A terminal is attached.
    tty: bool,
    /// Commands (argv joined by spaces) whose captured stdout is this.
    stdout: HashMap<String, String>,
    /// What any other companion handshake (`<path> --companion-info`) says
    /// (staged copies have names of their own).
    companion_info: Option<String>,
    /// Companion handshakes are answered from the file asked: the version
    /// after its last `@`, or this one's without any ([`local_host`]).
    companion_by_bytes: bool,
    /// `<path> --version` is answered `mandara <version>`, the version
    /// after the last `@` in the file's bytes.
    version_by_bytes: bool,
    /// What any `<path> --version` answers.
    version_answer: Option<String>,
    /// Commands whose captured stdout was longer than their bound.
    truncated: HashSet<String>,
    /// Commands that can't be run (or time out): this error.
    run_errors: HashMap<String, std::io::ErrorKind>,
    /// What `select` returns, in order (the default once empty).
    menus: Vec<usize>,
    /// `select` is cancelled instead.
    cancel: bool,
    /// Cancel this menu index after earlier selections have succeeded.
    cancel_at: Option<usize>,
    /// The prompt and row labels of every menu shown.
    shown: Vec<(String, Vec<String>)>,
    ran: Vec<Cmd>,
    out: Vec<(Level, String)>,
    /// Run once when exactly this line is said, or asked (`asked: …`):
    /// another party acting at that moment.
    on_say: Vec<(String, Box<dyn FnMut()>)>,
    /// Run once when exactly this command (argv joined by spaces) runs.
    on_run: Vec<(String, Box<dyn FnMut()>)>,
    /// Programs this says yes to can't be started (a folder mounted
    /// noexec): permission denied.
    noexec: Option<Box<dyn Fn(&Path) -> bool>>,
}

impl FakeHost {
    fn with(programs: &[&str]) -> FakeHost {
        FakeHost { programs: programs.iter().map(|p| p.to_string()).collect(), ..Default::default() }
    }

    fn text(&self) -> String {
        self.out.iter().map(|(_, t)| format!("{t}\n")).collect()
    }

    fn ran(&self) -> Vec<String> {
        self.ran.iter().map(Cmd::display).collect()
    }
}

/// A host whose companions answer as the version their bytes say (after
/// their last `@`; this version's without one), for installs of a local
/// build (each companion is asked before anything is replaced).
fn local_host() -> FakeHost {
    FakeHost { companion_by_bytes: true, ..FakeHost::with(&["pacman", "sudo"]) }
}

/// What a companion at `path` answers in [`local_host`]: the companion its
/// name holds, at the version its bytes say.
fn answer_from_bytes(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let version = bytes.iter().rposition(|b| *b == b'@').map_or_else(|| mandara_version::version().to_string(), |at| String::from_utf8_lossy(&bytes[at + 1..]).trim().to_string());
    let name = Path::new(path).file_name()?.to_string_lossy().into_owned();
    let companion = registry::ALL.iter().find(|c| name.contains(c.binary)).copied().unwrap_or(&registry::AGENT);
    Some(companion.info_json(&version))
}

impl Host for FakeHost {
    fn run(&mut self, cmd: &Cmd) -> std::io::Result<Output> {
        self.ran.push(cmd.clone());
        if let Some(at) = self.on_run.iter().position(|(line, _)| *line == cmd.display()) {
            (self.on_run.remove(at).1)();
        }
        if let Some(kind) = self.run_errors.get(&cmd.display()) {
            return Err((*kind).into());
        }
        if self.noexec.as_ref().is_some_and(|noexec| cmd.argv.first().is_some_and(|p| noexec(Path::new(p)))) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let code = self.codes.get(&cmd.display()).copied();
        let handshake = || {
            let asked = cmd.argv.get(1).is_some_and(|a| a == registry::INFO_FLAG);
            if asked && self.companion_by_bytes { cmd.argv.first().and_then(|p| answer_from_bytes(p)) } else { asked.then(|| self.companion_info.clone()).flatten() }
        };
        let version = || {
            let asked = self.version_by_bytes && cmd.argv.get(1).is_some_and(|a| a == "--version");
            let bytes = asked.then(|| cmd.argv.first().and_then(|p| std::fs::read(p).ok())).flatten()?;
            let at = bytes.iter().rposition(|b| *b == b'@')?;
            Some(format!("mandara {}\n", String::from_utf8_lossy(&bytes[at + 1..]).trim()))
        };
        let version = || version().or_else(|| cmd.argv.get(1).is_some_and(|a| a == "--version").then(|| self.version_answer.clone()).flatten());
        let stdout = if cmd.io == crate::host::Io::Capture { self.stdout.get(&cmd.display()).cloned().or_else(handshake).or_else(version).unwrap_or_default() } else { String::new() };
        let failed_once = self.failing_once.remove(&cmd.display());
        Ok(Output { success: !failed_once && !self.failing.contains(&cmd.display()) && code.is_none(), code, stdout, truncated: self.truncated.contains(&cmd.display()), ..Default::default() })
    }

    fn has_program(&self, name: &str) -> bool {
        self.programs.contains(name)
    }

    fn ask(&mut self, question: &str, default: bool) -> bool {
        let line = format!("asked: {question}");
        if let Some(at) = self.on_say.iter().position(|(said, _)| *said == line) {
            (self.on_say.remove(at).1)();
        }
        self.out.push((Level::Info, line));
        self.answers.unwrap_or(default)
    }

    fn choose(&mut self, question: &str, max: usize, _default: usize) -> Option<usize> {
        self.out.push((Level::Info, format!("asked: {question} (0-{max})")));
        self.choice
    }

    fn interactive(&self) -> bool {
        self.tty
    }

    fn select(&mut self, prompt: &str, rows: &[Row], default: usize) -> Option<usize> {
        self.shown.push((prompt.to_string(), rows.iter().map(|r| r.label.clone()).collect()));
        if self.cancel || self.cancel_at == Some(self.shown.len() - 1) {
            return None;
        }
        if self.menus.is_empty() {
            Some(default.min(rows.len().saturating_sub(1)))
        } else {
            Some(self.menus.remove(0))
        }
    }

    fn fetch(&mut self, url: &str, _limit: u64) -> Result<Vec<u8>, Fetch> {
        if let Some(error) = self.fetch_errors.get(url) { return Err(error.clone()); }
        self.fetches.get(url).cloned().ok_or(Fetch::NotFound)
    }

    fn say(&mut self, level: Level, text: &str) {
        self.out.push((level, text.to_string()));
        if let Some(at) = self.on_say.iter().position(|(line, _)| line == text) {
            (self.on_say.remove(at).1)();
        }
    }
}

#[derive(Default)]
struct FakeProbe {
    active: bool,
    outdated: bool,
    keyring: Option<String>,
    power_rule: Option<Result<Option<String>, String>>,
    removal: LoginRemoval,
    /// The desktop's settings can't be put back.
    stuck: Option<String>,
    /// What the user has to look at themselves.
    look: Option<String>,
    restored: std::cell::Cell<u32>,
    /// How often the downloaded themes were removed.
    cleared: std::cell::Cell<u32>,
}

impl LoginProbe for FakeProbe {
    fn active(&self) -> bool {
        self.active
    }

    fn outdated(&self, _exe: &Path) -> bool {
        self.outdated
    }

    fn switch_plan(&self, _exe: &Path, after_packages: bool) -> String {
        format!("Login screen — switch plan{}", if after_packages { " (after packages)" } else { "" })
    }

    fn keyring_plan(&self) -> Option<String> {
        self.keyring.clone()
    }

    fn power_rule_plan(&self) -> Result<Option<String>, String> {
        self.power_rule.clone().unwrap_or(Ok(None))
    }

    fn removal(&self) -> LoginRemoval {
        self.removal.clone()
    }

    fn restore_desktop(&self) -> Result<Vec<String>, String> {
        self.restored.set(self.restored.get() + 1);
        self.stuck.clone().map_or(Ok(self.look.clone().into_iter().collect()), Err)
    }

    fn remove_downloads(&self) -> Vec<String> {
        self.cleared.set(self.cleared.get() + 1);
        Vec::new()
    }
}

/// A home folder, a system root and a fake release binary, all temporary.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let f = Fixture { dir: tempfile::tempdir().unwrap() };
        std::fs::create_dir_all(f.root().join("etc")).unwrap();
        std::fs::create_dir_all(f.home()).unwrap();
        std::fs::create_dir_all(f.exe().parent().unwrap()).unwrap();
        std::fs::write(f.exe(), b"\x7fELF mandara").unwrap();
        f
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home/u")
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    fn exe(&self) -> PathBuf {
        self.dir.path().join("dl/mandara-0.1.0-x86_64-linux-gnu/bin/mandara")
    }

    fn facts(&self, family: Family) -> Facts {
        Facts {
            os: OsRelease { id: family.name().into(), pretty_name: format!("Test {family}"), ..Default::default() },
            family,
            image: None,
            arch: "x86_64".into(),
            libc: "gnu",
            x86_64_v3: false,
            exe: self.exe(),
            exe_identity: registry::identity(&self.exe()),
            debug_build: false,
            fingerprinted: false,
            exe_checkout: None,
            cwd: self.dir.path().to_path_buf(),
            home: self.home(),
            user: "u".into(),
            path_var: "/usr/bin".into(),
            is_root: false,
            root: self.root(),
            repo: release::DEFAULT_REPO.into(),
            mirror: None,
            xdg_data: None,
            xdg_config: None,
            xdg_cache: None,
            xdg_state: None,
            xdg_data_dirs: None,
            release_keys: vec![sign::public_key(test_key()).unwrap()],
            // What happens without a compositor has its own tests.
            running: Some("niri"),
            desktop: "niri".into(),
            x11: false,
        }
    }

    /// A machine whose session, `desktop`, Mandara doesn't support.
    fn elsewhere(&self, family: Family, desktop: &str) -> Facts {
        Facts { running: None, desktop: desktop.into(), ..self.facts(family) }
    }

    /// Verification tests represent a fingerprinted, published binary.
    fn release_facts(&self, family: Family) -> Facts {
        Facts { fingerprinted: true, ..self.facts(family) }
    }

    /// Every file below the home folder.
    fn home_files(&self) -> Vec<PathBuf> {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), out);
                } else {
                    out.push(e.path());
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.home(), &mut out);
        out
    }
}

fn dry(args: InstallArgs) -> InstallArgs {
    InstallArgs { dry_run: true, ..args }
}

fn run(host: &mut FakeHost, probe: &FakeProbe, facts: Facts, args: InstallArgs) -> Result<(), String> {
    Installer::new(host, probe, facts, args).install()
}

#[test]
fn dry_run_prints_every_package_per_family_and_changes_nothing() {
    for family in Family::ALL {
        let Some(set) = packages::for_family(family) else { continue };
        let pm = PackageManager::for_family(family).unwrap();
        let f = Fixture::new();
        let mut host = FakeHost::with(&[pm.binary(), "sudo", "systemctl", "mango"]);
        let probe = FakeProbe { keyring: Some("Status: changes needed".into()), ..Default::default() };
        run(&mut host, &probe, f.facts(family), dry(InstallArgs::default())).unwrap();
        let text = host.text();
        // Required packages in one command, then each optional one alone.
        let required = format!("would run: sudo {}", pm.install_argv(set.run).join(" "));
        assert!(text.contains(&required), "{family}: missing {required}\n{text}");
        for p in set.opt.iter().chain(set.svc) {
            let line = format!("would run: sudo {}\n", pm.install_argv(&[p]).join(" "));
            assert!(text.contains(&line), "{family}: missing {line}");
        }
        assert!(!text.contains(&pm.install_argv(set.build).join(" ")), "{family}: build tools without --from-source");
        // The compositor's portal (MangoWM → wlr).
        assert!(text.contains("xdg-desktop-portal-wlr"), "{family}: no portal");
        // apt's lists are refreshed every time; the fixture's empty root
        // has no Gentoo tree, so that one is synced first.
        if index::sync_before_install(pm) || pm == PackageManager::Emerge {
            assert!(text.contains(&format!("would run: sudo {}\n", index::sync_argv(pm, false).unwrap().join(" "))), "{family}\n{text}");
        }
        assert!(!text.contains("pacman -Sy"), "{family}: pacman's databases are fine here\n{text}");
        // Login screen: greetd + cage, then the switch and the keyring offer.
        if set.greeter.is_empty() {
            assert!(text.contains("install greetd and cage with your package manager"), "{family}\n{text}");
        } else if family == Family::FreeBSD {
            // greetd isn't packaged for FreeBSD: built by hand, then switched.
            assert!(text.contains("greetd isn't packaged for FreeBSD yet"), "{family}\n{text}");
            assert!(text.contains("docs/login-manager.md#freebsd"), "{family}\n{text}");
        } else {
            assert!(text.contains(&format!("would run: sudo {}", pm.install_argv(set.greeter).join(" "))), "{family}\n{text}");
            assert!(text.contains("Login screen — switch plan (after packages)"));
            assert!(text.contains(&format!("would run: sudo {} greeter use mandara --apply", f.home().join(".local/bin/mandara").display())), "{family}\n{text}");
            assert!(text.contains("greeter keyring-unlock --apply"));
        }
        assert!(text.contains("would ask: Use Mandara Login as your login screen? [Y/n] (assuming yes)"));
        assert!(text.contains("then run: mandara setup --autostart"));
        assert!(text.contains("dry run: nothing will be changed"));
        // Nothing ran as root, nothing was written.
        assert!(host.ran().iter().all(|c| c.starts_with("systemctl list-unit-files") || c.starts_with("systemctl is-") || c.starts_with("sysrc -n -i ") || c.starts_with("service ") && c.ends_with(" status")), "{family}: {:?}", host.ran());
        assert!(f.home_files().is_empty(), "{family}: {:?}", f.home_files());
    }
}

#[test]
fn from_source_adds_build_tools_and_gentoo_uses_atoms() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["emerge", "sudo", "Hyprland"]);
    let args = dry(InstallArgs { from_source: true, no_greeter: true, ..Default::default() });
    run(&mut host, &FakeProbe::default(), f.facts(Family::Gentoo), args).unwrap();
    let text = host.text();
    assert!(text.contains("would run: sudo emerge --noreplace x11-libs/libxkbcommon dev-libs/wayland media-libs/vulkan-loader media-libs/mesa media-libs/fontconfig media-libs/freetype dev-vcs/git net-misc/curl virtual/pkgconfig dev-build/cmake dev-lang/nasm\n"), "{text}");
    assert!(text.contains("would run: sudo emerge --noreplace gui-libs/xdg-desktop-portal-hyprland\n"));
    assert!(text.contains(&format!("would ensure Rust ≥ {MIN_RUST}")));
    assert!(text.contains("clone of https://github.com/theHamdiz/mandara.git"));
    assert!(text.contains("login screen unchanged (--no-greeter)"));
}

/// Issue #10: the installer puts a root-owned copy in place for Studio's
/// administrator actions, from the binary it just checked.
#[test]
fn installs_the_admin_helper_from_the_checked_binary() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { no_greeter: true, ..Default::default() })).unwrap();
    let text = host.text();
    assert!(text.lines().any(|l| l.starts_with("would run: sudo install -D -o root -g root -m 0755 ") && l.ends_with(&format!(" {}", super::ADMIN_EXE))), "{text}");
}

#[test]
fn nixos_and_unknown_systems_get_hints() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::NixOS), dry(InstallArgs { no_greeter: true, ..Default::default() })).unwrap();
    let text = host.text();
    assert!(text.contains("NixOS: install Mandara with its flake") && text.contains("programs.mandara.enable = true;"), "{text}");
    assert!(text.contains("inputs.mandara.inputs.nixpkgs.follows = \"nixpkgs\";"), "{text}");
    assert!(!text.contains("nixpkgs.url ="), "the installer must preserve the system's channel: {text}");
    assert!(text.contains("docs/install.md#nixos"), "{text}");
    assert!(!text.contains("would run: sudo"));
    // Mandara Login comes from the NixOS module, not greetd + cage packages.
    let mut host = FakeHost::with(&["sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::NixOS), dry(InstallArgs::default())).unwrap();
    let text = host.text();
    assert!(text.contains("programs.mandara.greeter.enable = true; and rebuild") && !text.contains("install greetd and cage"), "{text}");
    let mut host = FakeHost::with(&["sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Unknown), dry(InstallArgs::default())).unwrap();
    assert!(host.text().contains("Unknown distribution"));
    assert!(host.text().contains("install greetd and cage with your package manager"));
}

#[test]
fn no_deps_skips_packages_and_greeter_packages() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { no_deps: true, ..Default::default() })).unwrap();
    let text = host.text();
    assert!(!text.contains("pacman"), "{text}");
    assert!(text.contains("missing: greetd cage (--no-deps)"));
}

#[test]
fn interactive_setup_chooses_the_compositor_then_the_rest_is_not_asked() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["dnf", "sudo", "systemctl", "niri"]);
    host.tty = true;
    // Setup → Compositor row, compositor list → Niri, Setup → Install (last row).
    host.menus = vec![0, compositor_rows(&host, None).0.iter().position(|id| *id == "niri").unwrap(), 7];
    run(&mut host, &FakeProbe::default(), f.facts(Family::Fedora), InstallArgs::default()).unwrap();
    let (prompt, rows) = &host.shown[0];
    assert_eq!(prompt, "Setup");
    assert_eq!(rows, &["Compositor", "Start with your compositor", "Login screen", "Files app (skwir)", "Music app (Playhead)", "Terminal app (con)", "Icons (Colloid)", "Install"]);
    assert_eq!(host.shown[1].0, "Compositor");
    let labels: Vec<&str> = compositors::SUPPORTED.iter().filter(|c| c.id != "kwin").map(|c| c.label).collect();
    assert_eq!(host.shown[1].1, labels);
    let bin = f.home().join(".local/bin/mandara");
    let setup = format!("{} setup --compositor niri --autostart", bin.display());
    assert!(host.ran().contains(&setup), "{:?}", host.ran());
    // The login-screen question was answered on the screen, not asked again.
    assert!(!host.text().contains("asked: Use Mandara Login"), "{}", host.text());
    assert!(host.text().contains("Mandara Login is your login screen"), "{}", host.text());
    // A terminal gets the wordmark.
    assert!(host.text().contains("███╗   ███╗"), "{}", host.text());
}

#[test]
fn an_untouched_compositor_row_leaves_detection_to_setup() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["dnf", "sudo", "systemctl", "niri"]);
    host.tty = true;
    // Straight to Install: Compositor, autostart, login screen, Files app,
    // Music app, Terminal app, icons, Install.
    host.menus = vec![7];
    run(&mut host, &FakeProbe::default(), f.facts(Family::Fedora), InstallArgs::default()).unwrap();
    let bin = f.home().join(".local/bin/mandara");
    let ran = host.ran();
    // Niri is installed, so the row suggested it, but only `setup` itself
    // decides: a machine with several compositors must not be pinned to the
    // wrong one by walking past the row.
    assert!(ran.contains(&format!("{} setup --autostart", bin.display())), "{ran:?}");
    assert!(!ran.iter().any(|c| c.contains("setup --compositor")), "{ran:?}");
}

#[test]
fn an_interactive_dry_run_keeps_the_heading_compact() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["dnf", "sudo", "systemctl", "niri"]);
    host.tty = true;
    run(&mut host, &FakeProbe::default(), f.facts(Family::Fedora), dry(InstallArgs::default())).unwrap();
    assert!(!host.text().contains("███╗   ███╗"));
    assert!(host.text().contains("Mandara Shell installer"));
    assert!(host.shown.is_empty());
}

#[test]
fn choices_given_on_the_command_line_are_not_offered() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "systemctl"]);
    host.tty = true;
    // Rows left: autostart, login screen, Files app, Music app, Terminal app,
    // icons, Install.
    host.menus = vec![6];
    let args = InstallArgs { compositor: Some("niri".into()), ..Default::default() };
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    assert_eq!(host.shown[0].1, ["Start with your compositor", "Login screen", "Files app (skwir)", "Music app (Playhead)", "Terminal app (con)", "Icons (Colloid)", "Install"]);
    assert!(host.ran().iter().any(|c| c.ends_with("setup --compositor niri --autostart")), "{:?}", host.ran());
}

#[test]
fn yes_skips_the_setup_screen() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "systemctl"]);
    host.tty = true;
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, ..Default::default() }).unwrap();
    assert!(host.shown.is_empty(), "{:?}", host.shown);
    // No terminal interaction, so the plain one-line title.
    assert!(!host.text().contains("███╗"), "{}", host.text());
}

#[test]
fn cancelling_the_setup_screen_changes_nothing() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    host.cancel = true;
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs::default()).unwrap();
    assert!(host.text().contains("Cancelled — nothing was changed."), "{}", host.text());
    assert!(host.ran().is_empty(), "{:?}", host.ran());
    assert!(f.home_files().is_empty(), "{:?}", f.home_files());
}

#[test]
fn cancelling_the_compositor_picker_changes_nothing() {
    let fixture = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    host.menus = vec![0];
    host.cancel_at = Some(1);
    run(&mut host, &FakeProbe::default(), fixture.facts(Family::Arch), InstallArgs::default()).unwrap();
    assert_eq!(host.shown.len(), 2);
    assert!(host.text().contains("Cancelled — nothing was changed."));
    assert!(host.ran().is_empty());
    assert!(fixture.home_files().is_empty());
}

/// FreeBSD: a service rc.conf enables but that isn't running is started,
/// and one that runs already is left alone.
#[test]
fn freebsd_starts_an_enabled_service_that_isnt_running() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.root().join("etc")).unwrap();
    std::fs::write(f.root().join("etc/group"), "wheel:*:0:root\nvideo:*:44:layla\n").unwrap();
    std::fs::write(f.root().join("etc/passwd"), "layla:*:1001:1001:Layla:/home/layla:/bin/sh\n").unwrap();
    let mut host = FakeHost::with(&["pkg", "sudo", "sway", "cage"]);
    host.stdout.insert("sysrc -n -i dbus_enable".into(), "YES\n".into());
    host.stdout.insert("sysrc -n -i seatd_enable".into(), "YES\n".into());
    host.failing.insert("service dbus status".into());
    let mut facts = f.facts(Family::FreeBSD);
    facts.user = "layla".into();
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(ran.iter().any(|c| c == "sudo service dbus start"), "{ran:#?}");
    assert!(!ran.iter().any(|c| c == "sudo service seatd start"), "seatd runs already: {ran:#?}");
    assert!(!ran.iter().any(|c| c.contains("dbus_enable=YES")), "already enabled: {ran:#?}");
    assert!(host.text().contains("dbus was enabled but not running; started it"), "{}", host.text());
}

/// FreeBSD: the login screen's power buttons get Mandara's polkit rule
/// through `greeter power-rule --apply` (which also takes the user out of
/// `operator`, as its output says); nobody is ever added to `operator`, a
/// rule in place already runs nothing, and a missing prerequisite is said.
#[test]
fn freebsd_login_screen_power_goes_through_the_polkit_rule() {
    let run_with = |family: Family, power_rule: Result<Option<String>, String>, applied: &str| {
        let f = Fixture::new();
        let mut host = FakeHost::with(&["pkg", "sudo", "sway", "cage", "greetd", "systemctl"]);
        host.stdout.insert("sysrc -n -i dbus_enable".into(), "YES\n".into());
        host.stdout.insert("sysrc -n -i seatd_enable".into(), "YES\n".into());
        let apply = format!("sudo {} greeter power-rule --apply", f.home().join(".local/bin/mandara").display());
        host.stdout.insert(apply.clone(), applied.into());
        let mut facts = f.facts(family);
        facts.user = "layla".into();
        let probe = FakeProbe { active: true, power_rule: Some(power_rule), ..Default::default() };
        run(&mut host, &probe, facts, InstallArgs { yes: true, ..Default::default() }).unwrap();
        let ran = host.ran();
        assert!(!ran.iter().any(|c| c.contains("groupmod operator -m")), "never joins operator: {ran:#?}");
        (ran.contains(&apply), host.text())
    };
    let applied = "Login screen — power buttons plan (FreeBSD)\n\n  warning: x\n\n✓ backed up to /var/lib/mandara-greeter-backups/1\n✓ wrote /usr/local/etc/polkit-1/rules.d/50-mandara-greeter.rules (lets greeter suspend, restart and power off through ConsoleKit2)\n✓ took greeter out of operator (Mandara v0.24 and v0.25 added it; that group can read raw disks)\n";
    let (ran, text) = run_with(Family::FreeBSD, Ok(Some("Status: changes needed".into())), applied);
    assert!(ran, "{text}");
    assert!(text.contains("wrote /usr/local/etc/polkit-1/rules.d/50-mandara-greeter.rules"), "{text}");
    assert!(text.contains("took greeter out of operator"), "says what changed: {text}");
    assert!(text.contains("\nx\n"), "the plan's warnings are passed on: {text}");
    // Up to date: no root command at all, so re-runs are quiet.
    let (ran, _) = run_with(Family::FreeBSD, Ok(None), "");
    assert!(!ran, "nothing to change");
    // polkit hides its rules from users, so root checks; a rule in place
    // already prints nothing.
    let (ran, text) = run_with(Family::FreeBSD, Ok(Some("Status: changes needed".into())), "Login screen — power buttons plan (FreeBSD)\n\nStatus: up to date\n\nNothing to change.\n");
    assert!(ran);
    assert!(!text.contains("50-mandara-greeter") && !text.contains("out of operator") && !text.contains("power buttons"), "{text}");
    let (ran, text) = run_with(Family::FreeBSD, Err("ConsoleKit2 isn't installed: pkg install consolekit2".into()), "");
    assert!(!ran);
    assert!(text.contains("ConsoleKit2 isn't installed: pkg install consolekit2 Then run: sudo mandara greeter power-rule --apply"), "{text}");
    // Elsewhere logind allows the buttons.
    let (ran, _) = run_with(Family::Arch, Ok(Some("changes".into())), "");
    assert!(!ran);
}

/// A dry run shows the rule's plan and the command, and runs nothing.
#[test]
fn freebsd_dry_run_shows_the_power_rule_plan() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pkg", "sudo", "sway", "cage", "greetd"]);
    let probe = FakeProbe { active: true, power_rule: Some(Ok(Some("Login screen — power buttons plan (FreeBSD)\n    write /usr/local/etc/polkit-1/rules.d/50-mandara-greeter.rules:".into()))), ..Default::default() };
    run(&mut host, &probe, f.facts(Family::FreeBSD), InstallArgs { yes: true, dry_run: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(text.contains("write /usr/local/etc/polkit-1/rules.d/50-mandara-greeter.rules:"), "{text}");
    assert!(text.contains("greeter power-rule --apply"), "{text}");
    assert!(!host.ran().iter().any(|c| c.contains("power-rule")), "{:#?}", host.ran());
}

/// FreeBSD: pkg installs everything, D-Bus and seatd are enabled with
/// sysrc and started, you join seatd's group, the admin helper's folder is
/// made first (no GNU `install -D`, root's group is `wheel`), and greetd
/// (not packaged) is left to its build guide.
#[test]
fn freebsd_install_uses_pkg_rc_conf_and_wheel() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.root().join("etc")).unwrap();
    std::fs::write(f.root().join("etc/group"), "wheel:*:0:root\nvideo:*:44:\n").unwrap();
    std::fs::write(f.root().join("etc/passwd"), "layla:*:1001:1001:Layla:/home/layla:/bin/sh\n").unwrap();
    let mut host = FakeHost::with(&["pkg", "sudo", "sway", "cage"]);
    // dbus is already on; seatd isn't.
    host.stdout.insert("sysrc -n -i dbus_enable".into(), "YES\n".into());
    host.stdout.insert("sysrc -n -i seatd_enable".into(), "NO\n".into());
    let mut facts = f.facts(Family::FreeBSD);
    facts.user = "layla".into();
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    let pos = |needle: &str| ran.iter().position(|c| c == needle).unwrap_or_else(|| panic!("{needle} not run: {ran:#?}"));
    let required = pos("sudo env ASSUME_ALWAYS_YES=yes pkg install -y libxkbcommon wayland vulkan-loader mesa-libs mesa-dri fontconfig freetype2 ca_root_nss");
    pos("sudo env ASSUME_ALWAYS_YES=yes pkg install -y seatd");
    let enable = pos("sudo sysrc seatd_enable=YES");
    let start = pos("sudo service seatd start");
    assert!(required < enable && enable < start);
    assert!(!ran.iter().any(|c| c.contains("dbus_enable=YES") || c == "sudo service dbus start"), "dbus was on already: {ran:#?}");
    pos("sudo pw groupmod video -m layla");
    assert!(!ran.iter().any(|c| c.contains("systemctl")), "no systemd on FreeBSD: {ran:#?}");
    let dir = pos("sudo install -d -o root -g wheel -m 0755 /usr/local/lib/mandara");
    let helper = ran.iter().position(|c| c.starts_with("sudo install -o root -g wheel -m 0755 ") && c.ends_with(super::ADMIN_EXE)).unwrap_or_else(|| panic!("{ran:#?}"));
    assert!(dir < helper);
    assert!(!ran.iter().any(|c| c.contains("modprobe") || c.contains("modules-load.d")), "no Linux modules: {ran:#?}");
    let text = host.text();
    assert!(text.contains("seatd enabled and started"), "{text}");
    assert!(text.contains("greetd isn't packaged for FreeBSD yet"), "{text}");
    assert!(text.contains("External monitor brightness (DDC/CI) isn't available on FreeBSD yet"), "{text}");
    assert!(!ran.iter().any(|c| c.contains("greeter use mandara")), "no switch without greetd: {ran:#?}");
}

#[test]
fn real_install_puts_files_in_place_and_runs_setup_and_greeter() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["dnf", "sudo", "systemctl"]);
    let probe = FakeProbe { keyring: Some("changes".into()), ..Default::default() };
    let args = InstallArgs { yes: true, compositor: Some("niri".into()), ..Default::default() };
    run(&mut host, &probe, f.facts(Family::Fedora), args).unwrap();
    let bin = f.home().join(".local/bin/mandara");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF mandara");
    let desktop = std::fs::read_to_string(f.home().join(".local/share/applications/org.mandara.studio.desktop")).unwrap();
    assert!(desktop.contains(&format!("Exec={} studio", bin.display())));
    assert!(f.home().join(".local/share/icons/hicolor/scalable/apps/org.mandara.studio.svg").is_file());
    assert!(f.home().join(".local/share/mandara/plugins-dev").is_dir());
    let b = bin.display().to_string();
    let ran = host.ran();
    let pos = |needle: &str| ran.iter().position(|c| c == needle).unwrap_or_else(|| panic!("{needle} not run: {ran:#?}"));
    let required = pos("sudo dnf install -y libxkbcommon libwayland-client vulkan-loader mesa-vulkan-drivers fontconfig freetype");
    let setup = pos(&format!("{b} setup --compositor niri --autostart"));
    let check = pos(&format!("{b} setup --check --compositor niri"));
    let greetd = pos("sudo dnf install -y greetd cage");
    let switch = pos(&format!("sudo {b} greeter use mandara --apply"));
    let keyring = pos(&format!("sudo {b} greeter keyring-unlock --apply"));
    assert!(required < setup && setup < check && check < greetd && greetd < switch && switch < keyring);
    assert!(ran.iter().any(|c| c == "sudo systemctl enable --now bluetooth.service") || ran.iter().any(|c| c == "systemctl is-enabled --quiet bluetooth.service"));
    // The setup commands run quietly.
    assert!(host.ran[setup].env.contains(&("RUST_LOG".into(), "warn".into())));
    let text = host.text();
    assert!(text.contains("Mandara is installed.") && text.contains("Studio → About → Update now"));
    assert!(text.contains("Studio design: Themes → Studio"));
    assert!(text.contains("Compositor shortcuts: Keyboard shortcuts → Compositor"));
    assert!(text.contains("is not on your PATH"));
    // `--yes` takes the default: the folder goes on PATH, once.
    let profile = std::fs::read_to_string(f.home().join(".profile")).unwrap();
    assert!(profile.contains(&format!("export PATH='{}':\"$PATH\"", f.home().join(".local/bin").display())));
    assert!(std::fs::read_to_string(f.home().join(".bashrc")).unwrap().contains("Mandara installer"));
    assert!(super::add_to_path(&f.home(), &f.home().join(".local/bin")).unwrap().is_empty());
    assert!(text.contains("local build, e.g. `cargo install`"));
}

#[test]
fn conflicts_are_retired_when_accepted() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let b = f.home().join(".local/bin/mandara").display().to_string();
    let check = format!("{b} setup --check");
    host.codes.insert(check.clone(), crate::installer::SETUP_CONFLICTS);
    host.stdout.insert(check, "Autostart is disconnected.\nconflict: existing shortcut".into());
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(ran.contains(&format!("{b} setup")), "{ran:#?}");
    assert!(ran.contains(&format!("{b} setup --fix-conflicts")));
    let text = host.text();
    assert!(text.contains("Autostart is disconnected."));
    assert!(text.contains("conflict: existing shortcut"));
}

/// A fake running shell: `/proc/<pid>` under the fixture root, its `exe`
/// naming `target` as the kernel would (symlinks resolved).
#[cfg(not(target_os = "freebsd"))]
fn running_shell(f: &Fixture, target: &Path) {
    running_as(f, 4242, target);
}

/// The same, as process `pid`.
#[cfg(not(target_os = "freebsd"))]
fn running_as(f: &Fixture, pid: u32, target: &Path) {
    let dir = f.root().join(format!("proc/{pid}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("comm"), "mandara\n").unwrap();
    std::os::unix::fs::symlink(target, dir.join("exe")).unwrap();
}

#[cfg(not(target_os = "freebsd"))]
fn restarted(host: &FakeHost, bin: &Path) -> bool {
    host.ran().contains(&format!("{} msg restart", bin.display()))
}

/// A prefix behind a symlink: the kernel names the resolved path, and the
/// shell running there is still this installation's.
#[cfg(not(target_os = "freebsd"))]
#[test]
fn the_running_shell_is_found_through_a_symlinked_prefix() {
    let f = Fixture::new();
    let (real, link) = (f.dir.path().join("real"), f.dir.path().join("link"));
    std::fs::create_dir_all(real.join("bin")).unwrap();
    std::fs::write(real.join("bin/mandara"), b"old").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    running_shell(&f, &real.join("bin/mandara"));
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, prefix: Some(link.clone()), ..Default::default() };
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    assert!(restarted(&host, &link.join("bin/mandara")), "{:#?}", host.ran());
}

/// Whether the shell runs this installation is decided before the binary
/// is replaced: here the old `mandara` was a symlink the new file replaces,
/// so afterwards the path no longer leads to what the shell runs.
#[cfg(not(target_os = "freebsd"))]
#[test]
fn the_running_shell_is_matched_before_the_binary_is_replaced() {
    let f = Fixture::new();
    let old = f.dir.path().join("checkout/target/release/mandara");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, b"old").unwrap();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&old, &bin).unwrap();
    running_shell(&f, &old);
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, ..Default::default() }).unwrap();
    assert!(!bin.is_symlink() && std::fs::read(&old).unwrap() == b"old", "the install replaced the link, not its target");
    assert!(restarted(&host, &bin), "{:#?}", host.ran());
}

#[cfg(not(target_os = "freebsd"))]
#[test]
fn no_restart_without_a_running_shell_of_this_installation() {
    let f = Fixture::new();
    let elsewhere = f.dir.path().join("other/mandara");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    std::fs::write(&elsewhere, b"other").unwrap();
    running_shell(&f, &elsewhere);
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, ..Default::default() }).unwrap();
    assert!(!restarted(&host, &f.home().join(".local/bin/mandara")), "{:#?}", host.ran());
}

/// The fixture's own copy in `/usr/local`, whatever this machine has there.
#[cfg(not(target_os = "freebsd"))]
fn old_copy(f: &Fixture) -> PathBuf {
    let old = f.root().canonicalize().unwrap().join("usr/local/bin/mandara");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, b"old").unwrap();
    old
}

#[cfg(not(target_os = "freebsd"))]
#[test]
fn a_replaced_program_keeps_its_path_byte_for_byte() {
    use std::os::unix::ffi::OsStringExt as _;
    let path = |bytes: &[u8]| PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec()));
    assert_eq!(undeleted(path(b"/usr/local/b\xffn/mandara (deleted)")), path(b"/usr/local/b\xffn/mandara"));
    assert_eq!(undeleted(path(b"/usr/local/bin/mandara")), path(b"/usr/local/bin/mandara"));
}

/// The desktop runs a copy in `/usr/local`, which this install can't
/// change: the installer says so and how to make it use the new one.
#[cfg(not(target_os = "freebsd"))]
#[test]
fn a_shell_running_from_usr_local_is_pointed_out() {
    let f = Fixture::new();
    let old = old_copy(&f);
    running_shell(&f, &old);
    let said = |old: &Path| format!("your desktop still runs another copy, {}", old.display());
    let args = || InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, ..Default::default() };
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args()).unwrap();
    let bin = f.home().join(".local/bin/mandara");
    let text = host.text();
    assert!(text.contains(&said(&old)), "{text}");
    assert!(text.contains(&format!("sudo ln -sf {} {}", registry::shell_word(&bin), registry::shell_word(&old))), "{text}");
    assert!(!restarted(&host, &bin), "restarting that shell would only start the old copy again");

    // Studio open from this installation doesn't hide the old desktop.
    let f = Fixture::new();
    let old = old_copy(&f);
    running_as(&f, 4242, &old);
    running_as(&f, 4243, &f.home().join(".local/bin/mandara"));
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args()).unwrap();
    assert!(host.text().contains(&said(&old)), "{}", host.text());

    // The home copy was a link to the old one: the install puts a file in its
    // place, and the desktop is left with the old copy.
    let f = Fixture::new();
    let old = old_copy(&f);
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&old, &bin).unwrap();
    running_shell(&f, &old);
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args()).unwrap();
    assert!(!bin.is_symlink());
    assert!(host.text().contains(&said(&old)), "{}", host.text());
    assert!(!restarted(&host, &bin), "{:#?}", host.ran());

    // This installation's own shell running: nothing to point out.
    let f = Fixture::new();
    running_shell(&f, &f.home().join(".local/bin/mandara"));
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args()).unwrap();
    assert!(!host.text().contains("another copy"), "{}", host.text());
}

#[test]
fn active_login_screen_is_refreshed_when_outdated() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "greetd", "cage"]);
    let probe = FakeProbe { active: true, outdated: true, ..Default::default() };
    run(&mut host, &probe, f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    let b = f.home().join(".local/bin/mandara").display().to_string();
    assert!(host.ran().contains(&format!("sudo {b} greeter use mandara --apply --refresh-only")), "an update only refreshes: {:#?}", host.ran());
    assert!(host.text().contains("Mandara Login updated"));
    assert!(!host.text().contains("Use Mandara Login as your login screen?"));
}

/// When the refresh fails, the command to run by hand also only refreshes:
/// the plain switch would replace the login compositor's config.
#[test]
fn a_failed_refresh_suggests_a_refresh_only_command() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "greetd", "cage"]);
    let b = f.home().join(".local/bin/mandara").display().to_string();
    host.failing.insert(format!("sudo {b} greeter use mandara --apply --refresh-only"));
    let probe = FakeProbe { active: true, outdated: true, ..Default::default() };
    run(&mut host, &probe, f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(text.contains("could not update Mandara Login; run: sudo mandara greeter use mandara --apply --refresh-only\n"), "{text}");
}

/// A refresh root skipped (another login screen chosen meanwhile) is
/// neither reported as done nor as a failure.
#[test]
fn a_skipped_refresh_is_not_reported_as_an_update() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "greetd", "cage"]);
    let b = f.home().join(".local/bin/mandara").display().to_string();
    host.codes.insert(format!("sudo {b} greeter use mandara --apply --refresh-only"), super::LOGIN_REFRESH_SKIPPED);
    let probe = FakeProbe { active: true, outdated: true, ..Default::default() };
    run(&mut host, &probe, f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(!text.contains("Mandara Login updated") && !text.contains("could not update Mandara Login"), "{text}");
    assert!(text.contains("another login screen was chosen meanwhile"), "{text}");
}

/// Where Mandara Login isn't the login screen yet, the hint is the switch.
#[test]
fn an_inactive_login_screen_suggests_the_switch() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(text.contains("(--no-deps): install them, then run: sudo mandara greeter use mandara --apply\n"), "{text}");
}

#[test]
fn declining_the_login_screen_keeps_it() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.answers = Some(false);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_deps: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("kept your login screen"));
    assert!(!host.ran().iter().any(|c| c.contains("greeter use")));
    // Autostart declined too.
    let b = f.home().join(".local/bin/mandara").display().to_string();
    assert!(host.ran().contains(&format!("{b} setup")));
}

#[test]
fn missing_privilege_helper_fails_required_packages() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman"]);
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("could not install required packages"), "{err}");
    assert!(host.text().contains("no sudo/doas/run0/pkexec"));
    assert!(f.home_files().is_empty());
}

#[test]
fn refuses_root_and_debug_builds() {
    let f = Fixture::new();
    let mut facts = f.facts(Family::Arch);
    facts.is_root = true;
    let err = run(&mut FakeHost::default(), &FakeProbe::default(), facts, InstallArgs::default()).unwrap_err();
    assert!(err.contains("not root"));
    let mut facts = f.facts(Family::Arch);
    facts.debug_build = true;
    let err = run(&mut FakeHost::default(), &FakeProbe::default(), facts.clone(), InstallArgs { no_deps: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("debug build"), "{err}");
    // A dry run only warns.
    let mut host = FakeHost::default();
    run(&mut host, &FakeProbe::default(), facts, dry(InstallArgs { no_deps: true, no_greeter: true, ..Default::default() })).unwrap();
    assert!(host.text().contains("debug build"));
}

#[test]
fn self_check_uses_update_json() {
    let f = Fixture::new();
    let version = mandara_version::version();
    let target = platform::compiled_target();
    let manifest = |sha: &str| format!(r#"{{"schema":1,"name":"mandara","version":"{version}","targets":{{"{target}":{{"archive":{{"file":"a.tar.gz","sha256":"{sha}","size":1}},"binary":{{"path":"bin/mandara","sha256":"{sha}","size":1}}}}}}}}"#);
    let base = format!("https://github.com/theHamdiz/mandara/releases/download/v{version}");
    let url = format!("{base}/update.json");
    let args = InstallArgs { no_deps: true, no_greeter: true, ..Default::default() };
    let release = |host: &mut FakeHost, sha: &str| {
        let json = manifest(sha).into_bytes();
        signed_sums(host, &base, &[("update.json", &json)]);
        host.fetches.insert(url.clone(), json);
    };
    // Matches.
    let mut host = FakeHost::default();
    release(&mut host, &mandara_delta::sha256_hex(b"\x7fELF mandara"));
    run(&mut host, &FakeProbe::default(), f.release_facts(Family::Arch), dry(args.clone())).unwrap();
    assert!(host.text().contains("SHA-256 verified against"), "{}", host.text());
    // Differs: refused, unless --no-verify.
    let mut host = FakeHost::default();
    release(&mut host, &"0".repeat(64));
    let err = run(&mut host, &FakeProbe::default(), f.release_facts(Family::Arch), dry(args.clone())).unwrap_err();
    assert!(err.contains("doesn't match its release"), "{err}");
    let mut host = FakeHost::default();
    release(&mut host, &"0".repeat(64));
    run(&mut host, &FakeProbe::default(), f.release_facts(Family::Arch), dry(InstallArgs { no_verify: true, ..args.clone() })).unwrap();
    assert!(host.text().contains("installing anyway (--no-verify)"));
    // A signed release's update.json counts only when the signed
    // SHA256SUMS lists it: a swapped one is a mismatch.
    if mandara_delta::signing::must_be_signed(version) {
        let mut host = FakeHost::default();
        release(&mut host, &"0".repeat(64));
        host.fetches.insert(url.clone(), manifest(&mandara_delta::sha256_hex(b"\x7fELF mandara")).into_bytes());
        let err = run(&mut host, &FakeProbe::default(), f.release_facts(Family::Arch), dry(args)).unwrap_err();
        assert!(err.contains("checksum mismatch for update.json"), "{err}");
    }
}

#[test]
fn self_check_falls_back_to_a_local_tarball_and_sha256sums() {
    let f = Fixture::new();
    let version = mandara_version::version();
    let target = platform::compiled_target();
    // The fixture binary sits in `dl/mandara-…/bin/`; the tarball in `dl/`.
    let exe = f.dir.path().join(format!("dl/mandara-{version}-{target}/bin/mandara"));
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"\x7fELF release").unwrap();
    let name = format!("mandara-{version}-{target}.tar.gz");
    let archive = tarball(&[(&format!("mandara-{version}-{target}/bin/mandara"), b"\x7fELF release")]);
    std::fs::write(f.dir.path().join("dl").join(&name), &archive).unwrap();
    let sums = format!("{}  {name}\n", mandara_delta::sha256_hex(&archive));
    std::fs::write(f.dir.path().join("dl/SHA256SUMS"), &sums).unwrap();
    std::fs::write(f.dir.path().join("dl/SHA256SUMS.sig"), sign::sign(test_key(), sums.as_bytes()).unwrap()).unwrap();
    let mut facts = f.release_facts(Family::Arch);
    facts.exe = exe;
    let mut host = FakeHost::default();
    let base = release::release_base(&facts.repo, version, facts.mirror.as_deref());
    host.fetch_errors.insert(format!("{base}/SHA256SUMS"), Fetch::Failed("HTTP 504".into()));
    run(&mut host, &FakeProbe::default(), facts, dry(InstallArgs { no_deps: true, no_greeter: true, ..Default::default() })).unwrap();
    assert!(host.text().contains(&format!("SHA-256 verified against {name} and SHA256SUMS")), "{}", host.text());
}

#[test]
fn unavailable_release_metadata_never_installs_a_published_binary() {
    for failed in [None, Some("SHA256SUMS"), Some("SHA256SUMS.sig")] {
        let fixture = Fixture::new();
        let facts = fixture.release_facts(Family::Arch);
        let mut host = FakeHost::default();
        if let Some(file) = failed {
            let base = release::release_base(&facts.repo, mandara_version::version(), None);
            signed_sums(&mut host, &base, &[("update.json", b"{}")]);
            host.fetch_errors.insert(format!("{base}/{file}"), Fetch::Failed("HTTP 504".into()));
        }
        let error = run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_err();
        assert!(error.contains("Could not verify this binary"), "{error}");
        assert!(error.contains("Mandara was not installed"), "{error}");
        if failed.is_some() { assert!(error.contains("HTTP 504"), "{error}"); }
        assert!(fixture.home_files().is_empty());
        assert!(host.ran.is_empty());
    }
}

#[test]
fn unavailable_metadata_requires_an_explicit_verification_override() {
    let fixture = Fixture::new();
    let mut host = FakeHost::default();
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, no_verify: true, ..Default::default() };
    run(&mut host, &FakeProbe::default(), fixture.release_facts(Family::Arch), args).unwrap();
    assert!(host.text().contains("installing anyway (--no-verify)"));
    assert_eq!(std::fs::read(fixture.home().join(".local/bin/mandara")).unwrap(), b"\x7fELF mandara");
}

#[test]
fn local_builds_are_not_checked() {
    let f = Fixture::new();
    let mut facts = f.release_facts(Family::Arch);
    facts.exe_checkout = Some(f.dir.path().to_path_buf());
    let mut host = FakeHost::default();
    run(&mut host, &FakeProbe::default(), facts, dry(InstallArgs { no_deps: true, no_greeter: true, ..Default::default() })).unwrap();
    assert!(host.text().contains("local build from"));
    assert!(host.ran.is_empty());
    // `cargo install` builds carry no fingerprint: nothing to check either.
    let mut facts = f.facts(Family::Arch);
    facts.fingerprinted = false;
    let mut host = FakeHost::default();
    run(&mut host, &FakeProbe::default(), facts, dry(InstallArgs { no_deps: true, no_greeter: true, ..Default::default() })).unwrap();
    assert!(host.text().contains("local build, e.g. `cargo install`"));
}

/// A release on a fake GitHub: latest tag, the tuned tarball, SHA256SUMS
/// and its signature (by the test key).
fn fake_release(host: &mut FakeHost, archive_bin: &[u8], good_sum: bool) -> String {
    fake_release_of(host, "9.9.9", archive_bin, good_sum)
}

fn fake_release_of(host: &mut FakeHost, version: &str, archive_bin: &[u8], good_sum: bool) -> String {
    let base = format!("https://github.com/theHamdiz/mandara/releases/download/v{version}");
    let top = format!("mandara-{version}-x86_64-linux-gnu-x86-64-v3");
    let name = format!("{top}.tar.gz");
    let archive = tarball(&[(&format!("{top}/bin/mandara"), archive_bin), (&format!("{top}/share/applications/org.mandara.studio.desktop"), b"[Desktop Entry]\nExec=mandara studio --from-release\n")]);
    host.fetches.insert(release::latest_url(release::DEFAULT_REPO), format!(r#"{{"tag_name":"v{version}"}}"#).into_bytes());
    signed_sums(host, &base, &[(&name, if good_sum { &archive } else { b"something else" })]);
    host.fetches.insert(format!("{base}/{name}"), archive);
    name
}

#[test]
fn releases_after_0_3_3_must_be_signed_by_a_trusted_key() {
    let base = "https://github.com/theHamdiz/mandara/releases/download/v9.9.9";
    let install = |host: &mut FakeHost| {
        let f = Fixture::new();
        let mut facts = f.facts(Family::Arch);
        facts.x86_64_v3 = true;
        let result = run(host, &FakeProbe::default(), facts, InstallArgs { version: Some("9.9.9".into()), yes: true, no_deps: true, no_greeter: true, ..Default::default() });
        (result, f.home_files())
    };
    // No signature.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    fake_release(&mut host, b"\x7fELF 9.9.9", true);
    host.fetches.remove(&format!("{base}/SHA256SUMS.sig"));
    let (result, files) = install(&mut host);
    assert!(result.unwrap_err().contains("isn't signed"));
    assert!(files.is_empty());
    // Signed by a key Mandara doesn't trust.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    fake_release(&mut host, b"\x7fELF 9.9.9", true);
    let sums = host.fetches[&format!("{base}/SHA256SUMS")].clone();
    let (stranger, _) = sign::generate().unwrap();
    host.fetches.insert(format!("{base}/SHA256SUMS.sig"), sign::sign(&stranger, &sums).unwrap().into_bytes());
    let (result, files) = install(&mut host);
    assert!(result.unwrap_err().contains("doesn't match Mandara's release key"));
    assert!(files.is_empty());
    // A listing changed after signing.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    fake_release(&mut host, b"\x7fELF 9.9.9", true);
    host.fetches.get_mut(&format!("{base}/SHA256SUMS")).unwrap().extend_from_slice(b"0000  extra\n");
    assert!(install(&mut host).0.is_err());
}

#[test]
fn releases_from_before_signing_install_with_a_note() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    fake_release_of(&mut host, "0.3.3", b"\x7fELF 0.3.3", true);
    host.fetches.remove("https://github.com/theHamdiz/mandara/releases/download/v0.3.3/SHA256SUMS.sig");
    let mut facts = f.facts(Family::Arch);
    facts.x86_64_v3 = true;
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { version: Some("0.3.3".into()), yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("came out before releases were signed"), "{}", host.text());
}

#[test]
fn latest_release_is_downloaded_verified_and_installed() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let name = fake_release(&mut host, b"\x7fELF 9.9.9", true);
    let mut facts = f.facts(Family::Arch);
    facts.x86_64_v3 = true;
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { latest: true, yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(text.contains(&format!("v9.9.9 · {name}")) && text.contains("SHA-256 verified, signed by Mandara's release key"), "{text}");
    let bin = f.home().join(".local/bin/mandara");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF 9.9.9");
    // The release's own desktop entry, pointed at the installed binary.
    let desktop = std::fs::read_to_string(f.home().join(".local/share/applications/org.mandara.studio.desktop")).unwrap();
    assert!(desktop.contains(&format!("Exec={} studio --from-release", bin.display())));
}

/// Publishes `version`'s release (as [`fake_release_of`]) with a companion
/// archive for the same machine, listed in the signed `SHA256SUMS`.
fn fake_release_with_agent(host: &mut FakeHost, version: &str, agent_bin: &[u8]) -> String {
    let base = format!("https://github.com/theHamdiz/mandara/releases/download/v{version}");
    let name = fake_release_of(host, version, &format!("\x7fELF {version}").into_bytes(), true);
    let agent = &registry::AGENT;
    let top = format!("{}-{version}-x86_64-linux-gnu-x86-64-v3", agent.binary);
    let agent_name = format!("{top}.tar.gz");
    let archive = tarball(&[(&format!("{top}/{}", agent.archive_binary()), agent_bin), (&format!("{top}/licenses/gemma.LICENSE"), b"terms")]);
    let shell = host.fetches[&format!("{base}/{name}")].clone();
    signed_sums(host, &base, &[(&name, &shell), (&agent_name, &archive)]);
    host.fetches.insert(format!("{base}/{agent_name}"), archive);
    agent_name
}

#[test]
fn a_release_installs_from_its_zstd_archives_and_keeps_an_unchanged_companion() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let base = "https://github.com/theHamdiz/mandara/releases/download/v9.9.9";
    let agent_name = fake_release_with_agent(&mut host, "9.9.9", b"\x7fELF agent 9.9.9");
    let shell_name = agent_name.replace("mandara-agent", "mandara");
    // The same archives as zstd (what gzip holds is never asked for then).
    let zst = |host: &mut FakeHost, name: &str| {
        let gz = host.fetches.remove(&format!("{base}/{name}")).unwrap();
        let mut tar = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(gz.as_slice()), &mut tar).unwrap();
        let (name, bytes) = (name.replace(".tar.gz", ".tar.zst"), zstd::encode_all(tar.as_slice(), 1).unwrap());
        host.fetches.insert(format!("{base}/{name}"), bytes.clone());
        (name, bytes)
    };
    let (shell, agent) = (zst(&mut host, &shell_name), zst(&mut host, &agent_name));
    let mut manifest = mandara_delta::Manifest { schema: mandara_delta::SCHEMA, name: "mandara".into(), version: "9.9.9".into(), ..Default::default() };
    let sha = mandara_delta::sha256_hex(b"\x7fELF agent 9.9.9");
    let entry = mandara_delta::Target {
        archive: mandara_delta::FileRef { file: agent_name.clone(), sha256: sha.clone(), size: 1 },
        binary: mandara_delta::Binary { path: registry::AGENT.archive_binary(), sha256: sha, size: 16 },
        ..Default::default()
    };
    manifest.companions.entry("agent".into()).or_default().insert("x86_64-linux-gnu-x86-64-v3".into(), entry);
    let json = manifest.to_json().into_bytes();
    signed_sums(&mut host, base, &[(&shell.0, &shell.1), (&agent.0, &agent.1), ("update.json", &json)]);
    host.fetches.insert(format!("{base}/update.json"), json);
    let mut facts = f.facts(Family::Arch);
    facts.x86_64_v3 = true;
    let args = InstallArgs { version: Some("9.9.9".into()), companion: vec!["agent".into()], yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let installed = f.home().join(".local/bin/mandara-agent");
    host.stdout.insert(format!("{} --companion-info", installed.display()), registry::AGENT.info_json("9.9.9"));
    run(&mut host, &FakeProbe::default(), facts.clone(), args.clone()).unwrap();
    assert_eq!(std::fs::read(&installed).unwrap(), b"\x7fELF agent 9.9.9");
    assert!(host.text().contains(&format!("mandara-agent · {} · SHA-256 verified", agent.0)), "{}", host.text());
    // Installed again: the agent is that release's already, so its archive
    // isn't needed (and is gone here).
    host.fetches.remove(&format!("{base}/{}", agent.0));
    run(&mut host, &FakeProbe::default(), facts.clone(), args.clone()).unwrap();
    assert!(host.text().contains("mandara-agent · already up to date"), "{}", host.text());
    // One that differs is downloaded again, so its absence is an error.
    std::fs::write(&installed, b"\x7fELF agent changed").unwrap();
    assert!(run(&mut host, &FakeProbe::default(), facts, args).is_err());
    assert_eq!(std::fs::read(&installed).unwrap(), b"\x7fELF agent changed");
}

#[test]
fn companions_come_from_the_same_release_checked_and_beside_the_shell() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let agent_name = fake_release_with_agent(&mut host, "9.9.9", b"\x7fELF agent 9.9.9");
    let mut facts = f.facts(Family::Arch);
    facts.x86_64_v3 = true;
    let args = InstallArgs { version: Some("9.9.9".into()), companion: vec!["agent".into()], yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let agent = f.home().join(".local/bin/mandara-agent");
    let info = format!("{} --companion-info", agent.display());
    host.stdout.insert(info.clone(), registry::AGENT.info_json("9.9.9"));
    run(&mut host, &FakeProbe::default(), facts.clone(), args.clone()).unwrap();
    assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent 9.9.9");
    assert!(host.text().contains(&format!("mandara-agent · {agent_name} · SHA-256 verified")), "{}", host.text());
    assert!(host.ran().contains(&info));
    // The handshake is bounded, and only a valid one for this version is a success.
    let asked = host.ran.iter().find(|c| c.display() == info).unwrap();
    assert!(asked.bound.is_some_and(|(timeout, limit)| timeout <= Duration::from_secs(10) && limit <= 64 << 10), "{asked:?}");
    // So is the shell's own `--version`, run while the folder's lock is held.
    let shell = f.home().join(".local/bin/mandara");
    let version = host.ran.iter().find(|c| c.display() == format!("{} --version", shell.display())).unwrap_or_else(|| panic!("{:?}", host.ran()));
    assert!(version.bound.is_some_and(|(timeout, limit)| timeout <= Duration::from_secs(10) && limit <= 64 << 10), "{version:?}");
    assert!(host.text().contains(&format!("{} (companion: AI Shell Agent)", agent.display())), "{}", host.text());
    let other = Companion { id: "other", ..registry::AGENT };
    let newer = Companion { protocol: registry::AGENT.protocol + 1, ..registry::AGENT };
    /// How the fake companion answers.
    #[derive(Debug)]
    enum Reply {
        Says(String),
        /// Says this, but printed more than the bound.
        Overlong(String),
        Fails(std::io::ErrorKind),
        Exits(i32),
    }
    for (reply, why) in [
        (Reply::Says(String::new()), "its answer isn't JSON"),
        (Reply::Says("hello".to_string()), "its answer isn't JSON"),
        (Reply::Says("{}".to_string()), "its answer has no id, version and protocol: {}"),
        (Reply::Says(other.info_json("9.9.9")), "is the other companion"),
        (Reply::Says(registry::AGENT.info_json("9.9.8")), "is version 9.9.8, not 9.9.9"),
        (Reply::Says(newer.info_json("9.9.9")), "which this Mandara doesn't speak"),
        // A valid reply that went on past the bound isn't taken for one.
        (Reply::Overlong(registry::AGENT.info_json("9.9.9")), "its answer is too long"),
        // Start errors and timeouts are told apart.
        (Reply::Fails(std::io::ErrorKind::TimedOut), "it didn't answer --companion-info within 5 s"),
        (Reply::Fails(std::io::ErrorKind::PermissionDenied), "it couldn't be started ("),
        (Reply::Exits(3), "--companion-info failed with exit status 3"),
    ] {
        let g = Fixture::new();
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        fake_release_with_agent(&mut host, "9.9.9", b"\x7fELF agent 9.9.9");
        let agent = g.home().join(".local/bin/mandara-agent");
        let info = format!("{} --companion-info", agent.display());
        match &reply {
            Reply::Says(answer) => drop(host.stdout.insert(info, answer.clone())),
            Reply::Overlong(answer) => {
                host.stdout.insert(info.clone(), answer.clone());
                host.truncated.insert(info);
            }
            Reply::Fails(kind) => drop(host.run_errors.insert(info, *kind)),
            Reply::Exits(code) => drop(host.codes.insert(info, *code)),
        }
        let answer = &reply;
        run(&mut host, &FakeProbe::default(), Facts { x86_64_v3: true, ..g.facts(Family::Arch) }, args.clone()).unwrap();
        // The repair command names the shell just installed.
        let repair = format!("`{} companion install agent`", g.home().join(".local/bin/mandara").display());
        let warned = host.out.iter().any(|(level, line)| *level == Level::Warn && line.contains(why) && line.contains(&repair));
        assert!(warned, "{answer:?}: {}", host.text());
        assert!(!host.text().contains("(companion: AI Shell Agent)"), "{answer:?}");
    }
    // A tampered companion archive stops the install before anything is written.
    let g = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let agent_name = fake_release_with_agent(&mut host, "9.9.9", b"\x7fELF agent 9.9.9");
    host.fetches.get_mut(&format!("https://github.com/theHamdiz/mandara/releases/download/v9.9.9/{agent_name}")).unwrap().push(0);
    let err = run(&mut host, &FakeProbe::default(), Facts { x86_64_v3: true, ..g.facts(Family::Arch) }, args).unwrap_err();
    assert!(err.contains("checksum mismatch"), "{err}");
    assert!(g.home_files().is_empty());
}

#[test]
fn installed_companions_are_kept_in_step_and_local_builds_need_theirs() {
    let f = Fixture::new();
    // A local build: its companion comes from beside it, and one already
    // installed is updated without being asked for.
    let installed = f.home().join(".local/bin/mandara-agent");
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::write(&installed, b"\x7fELF agent old").unwrap();
    let mut host = local_host();
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap_err();
    assert!(err.contains("cargo build --release -p mandara-agent"), "{err}");
    assert_eq!(std::fs::read(&installed).unwrap(), b"\x7fELF agent old", "nothing changes when a companion is missing");
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent new").unwrap();
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    assert_eq!(std::fs::read(&installed).unwrap(), b"\x7fELF agent new");
    // A dry run lists it.
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { no_deps: true, ..Default::default() })).unwrap();
    assert!(host.text().contains(&format!("would install the agent companion: {}", installed.display())), "{}", host.text());
    // Uninstalling removes it with the shell.
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs::default()).uninstall().unwrap();
    assert!(!installed.exists() && !f.home().join(".local/bin/mandara").exists());
}

/// The shell and its companions are switched together: a companion that
/// can't be written leaves the installed shell as it was, and no staging
/// or kept file behind.
#[test]
fn a_companion_that_cant_be_written_leaves_the_shell_as_it_was() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    // The agent's place is taken by a folder.
    let blocked = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(&blocked).unwrap();
    std::fs::write(blocked.join("keep"), b"").unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent new").unwrap();
    let args = InstallArgs { companion: vec!["agent".into()], yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap_err();
    assert!(err.contains("mandara-agent"), "{err}");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF installed", "the shell was put back");
    let mut left: Vec<_> = std::fs::read_dir(bin.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["mandara", "mandara-agent"], "no staging or kept file is left");
    assert!(!host.ran().iter().any(|c| c.contains("--companion-info")), "nothing installed is asked anything");
}

/// An install stopped between switching the shell and its agent (killed,
/// so nothing of its own ran) is undone by the next install before it
/// decides anything; that install then puts the new pair in place and
/// leaves nothing hidden behind. A dry run only says so.
#[test]
fn an_install_stopped_halfway_is_undone_first() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(&agent, b"\x7fELF agent old").unwrap();
    let built_agent = f.exe().with_file_name("mandara-agent");
    std::fs::write(&built_agent, b"\x7fELF agent new").unwrap();
    let exe = f.exe();
    let switch = crate::files::prepare(&[(exe.as_path(), bin.as_path()), (built_agent.as_path(), agent.as_path())]).unwrap();
    let (staged, dst, _) = &switch.entries[0];
    std::fs::rename(staged, dst).unwrap();
    std::mem::forget(switch);
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF mandara");
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { no_deps: true, ..Default::default() })).unwrap();
    assert!(host.text().contains("would undo an install that was stopped halfway"), "{}", host.text());
    assert!(crate::files::interrupted(&bin), "a dry run changes nothing");
    let mut host = local_host();
    let (seen_bin, seen_agent) = (bin.clone(), agent.clone());
    host.on_say.push((
        "Installing".into(),
        Box::new(move || {
            // By the time this install writes, the pair matches again.
            assert_eq!(std::fs::read(&seen_bin).unwrap(), b"\x7fELF installed");
            assert_eq!(std::fs::read(&seen_agent).unwrap(), b"\x7fELF agent old");
        }),
    ));
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.out.iter().any(|(level, line)| *level == Level::Warn && line.contains("stopped halfway was undone") && line.contains(&bin.display().to_string())), "{}", host.text());
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF mandara".to_vec(), b"\x7fELF agent new".to_vec()));
    let mut left: Vec<_> = std::fs::read_dir(bin.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["mandara", "mandara-agent"]);
}

/// An install stopped halfway whose saved copy of the shell is gone can't
/// be undone: the installer says so, naming the copy, and goes on from the
/// files as that install left them.
#[test]
fn a_stopped_install_that_cant_be_undone_says_why() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(&agent, b"\x7fELF agent old").unwrap();
    let built_agent = f.exe().with_file_name("mandara-agent");
    std::fs::write(&built_agent, b"\x7fELF agent new").unwrap();
    let exe = f.exe();
    let switch = crate::files::prepare(&[(exe.as_path(), bin.as_path()), (built_agent.as_path(), agent.as_path())]).unwrap();
    let (staged, dst, kept) = &switch.entries[0];
    std::fs::rename(staged, dst).unwrap();
    let kept = kept.as_deref().unwrap().to_path_buf();
    std::fs::remove_file(&kept).unwrap();
    std::mem::forget(switch);
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.out.iter().any(|(level, line)| *level == Level::Warn && line.contains("couldn't be undone") && line.contains(&kept.display().to_string())), "{}", host.text());
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF mandara".to_vec(), b"\x7fELF agent new".to_vec()));
    assert_eq!(names_in(bin.parent().unwrap()), ["mandara", "mandara-agent"]);
}

/// Stops a switch of `bin` and its agent right after the shell's rename,
/// as a kill would: new copies come from `src`.
fn stop_a_switch(bin: &Path, src: &Path) {
    std::fs::create_dir_all(src).unwrap();
    let (new_shell, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
    std::fs::write(&new_shell, b"\x7fELF stopped shell").unwrap();
    std::fs::write(&new_agent, b"\x7fELF stopped agent").unwrap();
    let agent = bin.with_file_name("mandara-agent");
    let switch = crate::files::prepare(&[(new_shell.as_path(), bin), (new_agent.as_path(), agent.as_path())]).unwrap();
    let (staged, dst, _) = &switch.entries[0];
    std::fs::rename(staged, dst).unwrap();
    std::mem::forget(switch);
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// An install stopped halfway by another installer after this one looked
/// (between its first check and the lock it writes under) is undone under
/// that lock, never written over; this install then stops, since it
/// decided for files that changed, and asks to be run again.
#[test]
fn a_switch_stopped_meanwhile_is_undone_under_the_writers_lock() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(&agent, b"\x7fELF agent old").unwrap();
    // A local build keeps the installed agent in step from beside itself.
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent new").unwrap();
    let mut host = local_host();
    let (seen, src) = (bin.clone(), f.dir.path().join("other-install"));
    host.on_say.push(("Installing".into(), Box::new(move || stop_a_switch(&seen, &src))));
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(error.contains("was undone first") && error.contains("run the install again"), "{error}");
    assert!(host.text().contains("stopped halfway was undone"), "{}", host.text());
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF installed".to_vec(), b"\x7fELF agent old".to_vec()));
    assert_eq!(names_in(bin.parent().unwrap()), ["mandara", "mandara-agent"]);
    // Run again: installed.
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF mandara".to_vec(), b"\x7fELF agent new".to_vec()));
}

/// A source build is installed from a copy taken out of the build folder
/// before its version is read: another build replacing the file there
/// meanwhile changes neither what is installed nor the version it is
/// checked and reported as.
#[test]
fn a_source_build_installs_the_build_whose_version_it_read() {
    let f = Fixture::new();
    let checkout = f.dir.path().join("checkout");
    let built = checkout.join("target/release/mandara");
    std::fs::create_dir_all(built.parent().unwrap()).unwrap();
    std::fs::write(&built, b"\x7fELF build A @1.2.3").unwrap();
    // An earlier install from this checkout was stopped before it cleaned
    // up its private copies.
    let stale = checkout.join("target/mandara-install.stopped");
    std::fs::create_dir(&stale).unwrap();
    std::fs::write(stale.join("mandara"), b"\x7fELF build 0").unwrap();
    // The language packs compile from the checkout's catalogs.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for catalogs in ["crates/mandara-i18n/locales", "crates/mandara-greeter/locales"] {
        std::fs::create_dir_all(checkout.join(catalogs).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(workspace.join(catalogs), checkout.join(catalogs)).unwrap();
    }
    let facts = Facts { exe_checkout: Some(checkout.clone()), ..f.facts(Family::Arch) };
    // The system's temporary folder is mounted noexec; the fixture's own
    // folders stand for ordinary ones.
    let fixture = f.dir.path().to_path_buf();
    let noexec: Box<dyn Fn(&Path) -> bool> = Box::new(move |p| p.starts_with(std::env::temp_dir()) && !p.starts_with(&fixture));
    let mut host = FakeHost { version_by_bytes: true, noexec: Some(noexec), ..FakeHost::with(&["pacman", "sudo"]) };
    host.stdout.insert("rustc --version".into(), format!("rustc {MIN_RUST} (test)"));
    // Another build finishes right after this one was looked at.
    let rebuilt = built.clone();
    // … and the private copies are owner-only meanwhile.
    let modes = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = modes.clone();
    let target_dir = checkout.join("target");
    host.on_say.push((
        "target/release/mandara (built)".into(),
        Box::new(move || {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(&rebuilt, b"\x7fELF build B @9.9.9").unwrap();
            for e in std::fs::read_dir(&target_dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("mandara-install.")) {
                seen.borrow_mut().push(e.metadata().unwrap().permissions().mode() & 0o777);
            }
            // Another install from this checkout sweeping now leaves this
            // one's copies alone (it holds their lock).
            let locked = registry::lock_folder(&target_dir, std::time::Duration::ZERO).unwrap();
            // SAFETY: geteuid has no preconditions.
            super::sweep_stale_copies(&target_dir, unsafe { libc::geteuid() }, &locked);
        }),
    ));
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { from_source: true, yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_or_else(|e| panic!("{e}\n{}", host.text()));
    let bin = f.home().join(".local/bin/mandara");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF build A @1.2.3", "{}", host.text());
    assert!(host.text().contains(&format!("{} (1.2.3)", bin.display())), "{}", host.text());
    assert_eq!(std::fs::read(&built).unwrap(), b"\x7fELF build B @9.9.9", "the build folder is left as it is");
    // Its version was asked of the private copy beside the build, which
    // is gone once the install is done, as is the stopped install's.
    let target = checkout.join("target");
    assert!(host.ran.iter().any(|c| c.argv.get(1).is_some_and(|a| a == "--version") && Path::new(&c.argv[0]).parent().is_some_and(|d| d.parent() == Some(target.as_path()))), "{:?}", host.ran.iter().map(Cmd::display).collect::<Vec<_>>());
    let left: Vec<_> = std::fs::read_dir(&target).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("mandara-install.")).collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(*modes.borrow(), [0o700]);
}

/// A build that doesn't say its version (or says something else) installs
/// nothing: the language packs and the companions' handshake need it.
#[test]
fn a_source_build_that_doesnt_say_its_version_installs_nothing() {
    for answer in [None, Some("mandara"), Some("mandara (fingerprint x)"), Some("other 1.2.3")] {
        let f = Fixture::new();
        let checkout = f.dir.path().join("check out");
        let built = checkout.join("target/release/mandara");
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::write(&built, b"\x7fELF build").unwrap();
        let facts = Facts { exe_checkout: Some(checkout.clone()), ..f.facts(Family::Arch) };
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        host.stdout.insert("rustc --version".into(), format!("rustc {MIN_RUST} (test)"));
        if let Some(answer) = answer {
            // Whatever the private copy is called, it says this.
            host.version_answer = Some(answer.into());
        }
        let error = run(&mut host, &FakeProbe::default(), facts, InstallArgs { from_source: true, yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_err();
        assert!(error.contains(&format!("{} didn't say its version, so nothing was installed", built.display())), "{answer:?}: {error}");
        // The command pastes as is: the checkout is one shell word.
        assert!(error.contains(&format!("(cd '{}' && cargo xtask build --no-readme)", checkout.display())), "{answer:?}: {error}");
        assert!(!f.home().join(".local/bin/mandara").exists(), "{answer:?}");
    }
    // A build that made no shell says so the same way.
    let f = Fixture::new();
    let checkout = f.dir.path().join("check out");
    std::fs::create_dir_all(&checkout).unwrap();
    let facts = Facts { exe_checkout: Some(checkout.clone()), ..f.facts(Family::Arch) };
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.stdout.insert("rustc --version".into(), format!("rustc {MIN_RUST} (test)"));
    let error = run(&mut host, &FakeProbe::default(), facts, InstallArgs { from_source: true, yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert_eq!(error, format!("build failed — run: (cd '{}' && cargo xtask build --no-readme)", checkout.display()));
}

/// Private copies folders a stopped install left under a build's `target`
/// go; a running install's (locked), a link (never followed), anything
/// that isn't a folder and another user's stay.
#[test]
fn only_stale_copies_folders_of_this_user_are_swept() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    let folder = |name: &str| {
        let d = target.join(name);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("mandara"), b"copy").unwrap();
        d
    };
    let stale = folder("mandara-install.stopped");
    let running = folder("mandara-install.running");
    let _held = registry::lock_folder(&running, std::time::Duration::ZERO).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("keep"), b"keep").unwrap();
    let link = target.join("mandara-install.link");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let file = target.join("mandara-install.file");
    std::fs::write(&file, b"file").unwrap();
    let release = folder("release");
    let uid = std::fs::metadata(&stale).unwrap().uid();
    let locked = registry::lock_folder(&target, std::time::Duration::ZERO).unwrap();
    // Another user's folders: nothing goes.
    super::sweep_stale_copies(&target, uid.wrapping_add(1), &locked);
    assert!(stale.is_dir());
    // This user's: only the stopped install's.
    super::sweep_stale_copies(&target, uid, &locked);
    assert!(!stale.exists());
    assert!(running.join("mandara").is_file(), "a running install keeps its copies");
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink() && elsewhere.join("keep").is_file(), "a link and what it points at stay");
    assert!(file.is_file() && release.join("mandara").is_file());
}

/// A new copies folder is made and locked while no other install sweeps:
/// it waits for one sweeping (holding `target`), so a sweep never finds
/// it before its own lock is held. It is the creator's, locked, 0700.
#[test]
fn a_new_copies_folder_is_never_seen_unlocked_by_a_sweep() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    let copies = |target: &Path| target.read_dir().unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(crate::host::TEMP_PREFIX)).count();
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let sweeping = registry::lock_folder(&target, std::time::Duration::ZERO).unwrap();
    let made = std::thread::scope(|scope| {
        let job = scope.spawn(|| super::new_copies_folder(&target, uid));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(copies(&target), 0, "nothing is made while another install sweeps");
        drop(sweeping);
        job.join().unwrap()
    });
    let (folder, held) = made.unwrap();
    assert_eq!(copies(&target), 1);
    assert_eq!(std::fs::metadata(folder.path()).unwrap().permissions().mode() & 0o777, 0o700);
    // Another install's sweep now leaves it alone (its lock is held), and
    // takes it once it is let go.
    let locked = registry::lock_folder(&target, std::time::Duration::ZERO).unwrap();
    super::sweep_stale_copies(&target, uid, &locked);
    assert!(folder.path().is_dir());
    drop(held);
    super::sweep_stale_copies(&target, uid, &locked);
    assert!(!folder.path().exists());
}

#[test]
fn a_built_version_is_the_second_word_of_mandaras_answer() {
    assert_eq!(super::built_version("mandara 1.2.3 (fingerprint abc)\n").as_deref(), Some("1.2.3"));
    for answer in ["", "mandara", "mandara (fingerprint abc)", "other 1.2.3", "mandara-agent 1.2.3"] {
        assert_eq!(super::built_version(answer), None, "{answer:?}");
    }
}

/// Uninstall undoes an install stopped halfway under its own lock, then
/// removes everything: no staged or kept copy, and no journal, is left.
/// A dry run only says it would.
#[test]
fn uninstall_undoes_a_stopped_install_under_its_lock() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(&agent, b"\x7fELF agent old").unwrap();
    stop_a_switch(&bin, &f.dir.path().join("other-install"));
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs::default())).uninstall().unwrap();
    assert!(host.text().contains("would undo an install that was stopped halfway"), "{}", host.text());
    assert!(crate::files::interrupted(&bin));
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs::default()).uninstall().unwrap();
    assert!(names_in(bin.parent().unwrap()).is_empty(), "{:?}", names_in(bin.parent().unwrap()));
}

/// A shell in the prefix that is a link to a Mandara in another folder
/// runs from there and looks for companions there: none is written beside
/// the link, and nothing changes. A link within its own folder is fine.
#[test]
fn companions_are_never_written_beside_a_link_to_another_folder() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    // `--prefix` names the folder with the link; the link leads to the
    // running binary, so there is nothing to copy over it.
    std::os::unix::fs::symlink(f.exe(), &bin).unwrap();
    let release = |host: &mut FakeHost| drop(fake_release_with_agent(host, mandara_version::version(), b"\x7fELF agent"));
    let facts = || Facts { x86_64_v3: true, ..f.release_facts(Family::Arch) };
    let args = InstallArgs { companion: vec!["agent".into()], yes: true, no_deps: true, no_greeter: true, no_verify: true, ..Default::default() };
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    release(&mut host);
    let error = run(&mut host, &FakeProbe::default(), facts(), args.clone()).unwrap_err();
    assert!(error.contains("is a link to") && error.contains(&f.exe().display().to_string()), "{error}");
    assert_eq!(names_in(bin.parent().unwrap()), ["mandara"]);
    assert!(bin.symlink_metadata().unwrap().file_type().is_symlink());
    // A link to a Mandara in its own folder: the companion goes beside it.
    std::fs::remove_file(&bin).unwrap();
    let real = bin.with_file_name("mandara-real");
    std::fs::copy(f.exe(), &real).unwrap();
    std::os::unix::fs::symlink("mandara-real", &bin).unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    release(&mut host);
    run(&mut host, &FakeProbe::default(), facts(), args).unwrap();
    assert_eq!(std::fs::read(bin.with_file_name("mandara-agent")).unwrap(), b"\x7fELF agent");
}

/// A link into another folder that the switch replaces (the shell staged
/// is a file of its own) is no obstacle: the new shell takes the link's
/// place, so it runs from the prefix and finds the agent written beside it.
#[test]
fn a_link_the_switch_replaces_gets_its_companions() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    let elsewhere = f.dir.path().join("opt/mandara");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    std::fs::write(&elsewhere, b"\x7fELF another install").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &bin).unwrap();
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent").unwrap();
    let args = InstallArgs { companion: vec!["agent".into()], yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    run(&mut local_host(), &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    assert!(!bin.symlink_metadata().unwrap().file_type().is_symlink(), "the link was replaced by the shell");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF mandara");
    assert_eq!(std::fs::read(bin.with_file_name("mandara-agent")).unwrap(), b"\x7fELF agent");
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"\x7fELF another install", "the other install is left alone");
}

/// Another install that was bringing the agent for the first time stops
/// after both renames while this one runs: the undo under the writers'
/// lock removes that agent, and this install asks to be run again with
/// `--companion agent`, which brings it back.
#[test]
fn a_competing_first_install_undone_at_the_lock_names_its_agent() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent new").unwrap();
    let mut host = local_host();
    let (seen, src) = (bin.clone(), f.dir.path().join("other-install"));
    host.on_say.push((
        "Installing".into(),
        Box::new(move || {
            std::fs::create_dir_all(&src).unwrap();
            let (new_shell, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
            std::fs::write(&new_shell, b"\x7fELF stopped shell").unwrap();
            std::fs::write(&new_agent, b"\x7fELF stopped agent").unwrap();
            let agent = seen.with_file_name("mandara-agent");
            let switch = crate::files::prepare(&[(new_shell.as_path(), seen.as_path()), (new_agent.as_path(), agent.as_path())]).unwrap();
            for (staged, dst, _) in &switch.entries {
                std::fs::rename(staged, dst).unwrap();
            }
            std::mem::forget(switch);
        }),
    ));
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap_err();
    assert!(error.contains("was undone first") && error.contains("adding --companion agent"), "{error}");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF installed");
    assert!(!agent.exists());
    // Run again as it says: the agent comes back with the shell.
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { companion: vec!["agent".into()], ..args }).unwrap_or_else(|e| panic!("{e}\n{}", host.text()));
    assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent new");
}

/// A local build can leave an older `mandara-agent` beside a newer
/// `mandara` (`cargo build -p mandara` alone). The copy staged beside the
/// installed agent is asked first, before anything is replaced: one of
/// another version stops the install and the installed pair stays as it
/// was, with nothing left behind. One that answers is installed, and asked
/// again once in place.
#[test]
fn a_built_companion_of_another_version_is_refused_before_anything_changes() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(&agent, b"\x7fELF agent installed").unwrap();
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent stale").unwrap();
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let mut host = FakeHost { companion_info: Some(registry::AGENT.info_json("0.0.1")), ..FakeHost::with(&["pacman", "sudo"]) };
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap_err();
    assert!(error.contains("doesn't answer as the AI Shell Agent") && error.contains("it is version 0.0.1") && error.contains("nothing was changed"), "{error}");
    // With the destination shell's own path: `mandara` on PATH may be
    // another prefix's, which would remove its own agent.
    assert!(error.contains(&format!("`{} companion remove agent`", bin.display())), "says how to install the shell alone: {error}");
    // Asked for the agent explicitly: building the matching one is the
    // repair, never removing it.
    let mut asked = FakeHost { companion_info: Some(registry::AGENT.info_json("0.0.1")), ..FakeHost::with(&["pacman", "sudo"]) };
    let error = run(&mut asked, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { companion: vec!["agent".into()], ..args.clone() }).unwrap_err();
    assert!(error.contains("cargo build --release -p") && !error.contains("companion remove"), "{error}");
    // A destination shell that is a link (into another prefix) finds its
    // companions beside its target: no removal is offered there either.
    let elsewhere = f.dir.path().join("other-prefix/mandara");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    std::fs::rename(&bin, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &bin).unwrap();
    let mut linked = FakeHost { companion_info: Some(registry::AGENT.info_json("0.0.1")), ..FakeHost::with(&["pacman", "sudo"]) };
    let error = run(&mut linked, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap_err();
    assert!(!error.contains("companion remove"), "{error}");
    std::fs::remove_file(&bin).unwrap();
    std::fs::rename(&elsewhere, &bin).unwrap();
    assert!(error.contains(&f.exe().with_file_name("mandara-agent").display().to_string()), "names the build that is stale: {error}");
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF installed".to_vec(), b"\x7fELF agent installed".to_vec()));
    assert_eq!(names_in(bin.parent().unwrap()), ["mandara", "mandara-agent"]);
    // What was asked is the staged copy beside the installed agent: the
    // very file that would have been renamed into place.
    let asked: Vec<PathBuf> = host.ran.iter().filter(|c| c.argv.get(1).is_some_and(|a| a == registry::INFO_FLAG)).map(|c| PathBuf::from(&c.argv[0])).collect();
    let [staged] = asked.as_slice() else { panic!("{asked:?}") };
    assert_eq!(staged.parent(), bin.parent());
    assert!(staged.file_name().unwrap().to_string_lossy().starts_with(".mandara-agent."), "{staged:?}");
    // A build that answers: installed, and asked again in place.
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF mandara".to_vec(), b"\x7fELF agent stale".to_vec()));
    assert!(host.ran().contains(&format!("{} --companion-info", agent.display())), "{:?}", host.ran());
    assert!(host.text().contains("(companion: AI Shell Agent)"), "{}", host.text());
}

/// A prefix with a space: the removal hint names the destination shell as
/// one shell word, so pasting it runs that very Mandara.
#[test]
fn the_removal_hint_quotes_a_prefix_with_spaces() {
    let f = Fixture::new();
    let prefix = f.dir.path().join("my prefix");
    let bin = prefix.join("bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(bin.with_file_name("mandara-agent"), b"\x7fELF agent installed").unwrap();
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent stale").unwrap();
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, prefix: Some(prefix.clone()), ..Default::default() };
    let mut host = FakeHost { companion_info: Some(registry::AGENT.info_json("0.0.1")), ..FakeHost::with(&["pacman", "sudo"]) };
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap_err();
    assert!(error.contains(&format!("`'{}' companion remove agent`", bin.display())), "{error}");
    assert_eq!(registry::shell_word("/opt/m/bin/mandara"), "/opt/m/bin/mandara");
    assert_eq!(registry::shell_word("/tmp/it's here/mandara"), "'/tmp/it'\\''s here/mandara'");
}

/// An install stopped halfway left this very binary as the installed
/// shell; running it to install again undoes that switch first, which
/// removes the file (a fresh install) or puts the older shell at its path
/// (an upgrade), and may put an older agent back beside it. The binary,
/// and the local build's companions beside it, are copied aside before
/// (under the lock the undo takes), so the install still installs this
/// binary, checked, with the agent that came with it, and not whatever
/// the undo left at those paths. An older agent the undo put back where
/// this binary's own never got to is refused, not installed with it.
#[test]
fn undoing_a_stopped_install_keeps_this_binary_to_install() {
    let older = b"\x7fELF agent@0.0.1".as_slice();
    // (fresh install, both renamed, the agent before it)
    for (fresh, both, before) in [(true, false, b"\x7fELF agent".as_slice()), (false, false, b"\x7fELF agent"), (false, true, older), (true, true, older), (false, false, older)] {
        let case = format!("fresh: {fresh}, both renamed: {both}, older agent: {}", before == older);
        let f = Fixture::new();
        let bin = f.home().join(".local/bin/mandara");
        let agent = bin.with_file_name("mandara-agent");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        if !fresh {
            std::fs::write(&bin, b"\x7fELF older").unwrap();
        }
        std::fs::write(&agent, before).unwrap();
        // The stopped install put this binary (the release's) in place,
        // and its agent too when both were renamed.
        let src = f.dir.path().join("dl2");
        std::fs::create_dir_all(&src).unwrap();
        let (this, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
        std::fs::write(&this, b"\x7fELF this one").unwrap();
        std::fs::write(&new_agent, b"\x7fELF agent new").unwrap();
        let switch = crate::files::prepare(&[(this.as_path(), bin.as_path()), (new_agent.as_path(), agent.as_path())]).unwrap();
        for (staged, dst, _) in switch.entries.iter().take(if both { 2 } else { 1 }) {
            std::fs::rename(staged, dst).unwrap();
        }
        std::mem::forget(switch);
        assert!(crate::files::interrupted(&bin));
        // `mandara install`, run as that installed shell.
        let facts = Facts { exe: bin.clone(), exe_identity: registry::identity(&bin), ..f.facts(Family::Arch) };
        let mut host = local_host();
        let result = run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() });
        assert!(host.text().contains("a copy of this binary is installed instead"), "{case}: {}", host.text());
        assert!(host.text().contains("stopped halfway was undone"), "{case}: {}", host.text());
        assert!(!crate::files::interrupted(&bin), "{case}");
        if !both && before == older {
            // Only the shell got there: the agent beside it is the older
            // one, which doesn't answer for this binary's version.
            let error = result.unwrap_err();
            assert!(error.contains("doesn't answer as the"), "{case}: {error}");
            assert_eq!(std::fs::read(&agent).unwrap(), older, "{case}");
            continue;
        }
        result.unwrap();
        assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF this one", "{case}");
        let agent_now = if both { b"\x7fELF agent new".as_slice() } else { before };
        assert_eq!(std::fs::read(&agent).unwrap(), agent_now, "{case}: the agent that came with this binary");
        assert_eq!(names_in(bin.parent().unwrap()), ["mandara", "mandara-agent"], "{case}");
    }
}

/// A first install that brought the agent and stopped after both renames
/// is undone by a plain `mandara install` run as that shell: the agent the
/// undo removed is still wanted, so it is installed again with the shell.
/// One you removed yourself before that stays removed.
#[test]
fn a_stopped_first_install_still_brings_its_agent() {
    for removed_by_you in [false, true] {
        let f = Fixture::new();
        let bin = f.home().join(".local/bin/mandara");
        let agent = bin.with_file_name("mandara-agent");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let src = f.dir.path().join("dl2");
        std::fs::create_dir_all(&src).unwrap();
        let (this, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
        std::fs::write(&this, b"\x7fELF this one").unwrap();
        std::fs::write(&new_agent, b"\x7fELF agent new").unwrap();
        let switch = crate::files::prepare(&[(this.as_path(), bin.as_path()), (new_agent.as_path(), agent.as_path())]).unwrap();
        for (staged, dst, _) in &switch.entries {
            std::fs::rename(staged, dst).unwrap();
        }
        std::mem::forget(switch);
        if removed_by_you {
            std::fs::remove_file(&agent).unwrap();
        }
        let facts = Facts { exe: bin.clone(), exe_identity: registry::identity(&bin), ..f.facts(Family::Arch) };
        let mut host = local_host();
        run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_or_else(|e| panic!("removed by you: {removed_by_you}: {e}\n{}", host.text()));
        assert!(host.text().contains("stopped halfway was undone"), "{}", host.text());
        assert!(!crate::files::interrupted(&bin));
        assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF this one");
        if removed_by_you {
            assert!(!agent.exists(), "the agent you removed stays removed");
            assert_eq!(names_in(bin.parent().unwrap()), ["mandara"]);
        } else {
            assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent new");
            assert_eq!(names_in(bin.parent().unwrap()), ["mandara", "mandara-agent"]);
        }
    }
}

/// Keeping a local build's companions before an undo never waits on
/// whatever is beside it: a FIFO where the agent would be (no writer) is
/// skipped, not opened until something writes to it.
#[test]
fn a_fifo_beside_this_binary_is_never_waited_on() {
    use std::os::unix::fs::FileTypeExt as _;
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF older").unwrap();
    let src = f.dir.path().join("dl2");
    std::fs::create_dir_all(&src).unwrap();
    let (this, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
    std::fs::write(&this, b"\x7fELF this one").unwrap();
    std::fs::write(&new_agent, b"\x7fELF agent new").unwrap();
    let switch = crate::files::prepare(&[(this.as_path(), bin.as_path()), (new_agent.as_path(), agent.as_path())]).unwrap();
    let (staged, dst, _) = &switch.entries[0];
    std::fs::rename(staged, dst).unwrap();
    std::mem::forget(switch);
    let fifo = std::ffi::CString::new(agent.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let facts = Facts { exe: bin.clone(), exe_identity: registry::identity(&bin), ..f.facts(Family::Arch) };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut host = local_host();
        let result = run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() });
        let _ = tx.send((result, host.text()));
    });
    let (result, text) = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| {
        // Lets a waiting open go (it then reads nothing) before failing;
        // never waits itself: with no reader there, the open just fails.
        use std::os::unix::fs::OpenOptionsExt as _;
        drop(std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&agent));
        panic!("the install waited on the FIFO beside it");
    });
    result.unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(text.contains("a copy of this binary is installed instead"), "{text}");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF this one");
    assert!(agent.symlink_metadata().unwrap().file_type().is_fifo(), "left as it is");
}

/// Whether there is an install stopped halfway to undo, and keeping this
/// binary before that undo, are decided under the writers' lock: an
/// install stopped while this one waited for that lock is seen, and this
/// binary is still the one installed.
#[test]
fn a_stop_while_waiting_for_the_lock_still_keeps_this_binary() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF this one").unwrap();
    std::fs::write(&agent, b"\x7fELF agent").unwrap();
    let facts = Facts { exe: bin.clone(), exe_identity: registry::identity(&bin), ..f.facts(Family::Arch) };
    let src = f.dir.path().join("dl2");
    std::fs::create_dir_all(&src).unwrap();
    let (other, other_agent) = (src.join("mandara"), src.join("mandara-agent"));
    std::fs::write(&other, b"\x7fELF another").unwrap();
    std::fs::write(&other_agent, b"\x7fELF agent other").unwrap();
    let lock = registry::lock_shell(&bin, registry::LOCK_TIMEOUT).unwrap();
    std::thread::scope(|s| {
        let install = s.spawn(|| {
            let mut host = local_host();
            let result = run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() });
            (result, host.text())
        });
        // Another install, holding the lock, stops after replacing the
        // shell with its copy of this file... then lets go.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let switch = crate::files::prepare(&[(other.as_path(), bin.as_path()), (other_agent.as_path(), agent.as_path())]).unwrap();
        let (staged, dst, _) = &switch.entries[0];
        std::fs::rename(staged, dst).unwrap();
        std::mem::forget(switch);
        drop(lock);
        let (result, text) = install.join().unwrap();
        result.unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert!(text.contains("a copy of this binary is installed instead"), "{text}");
    });
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF this one");
    assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent");
    assert!(!crate::files::interrupted(&bin));
    assert_eq!(names_in(bin.parent().unwrap()), ["mandara", "mandara-agent"]);
}

/// Installing into another prefix copies the very shell that was checked:
/// one its path names by the time it is copied (an update where it came
/// from) is refused, and nothing changes.
#[test]
fn the_shell_copied_is_the_one_checked() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let exe = f.exe();
    host.on_say.push((
        "Installing".into(),
        Box::new(move || {
            let tmp = exe.with_file_name("mandara.update");
            std::fs::write(&tmp, b"\x7fELF updated meanwhile").unwrap();
            std::fs::rename(&tmp, &exe).unwrap();
        }),
    ));
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(error.contains("changed after it was checked"), "{error}");
    assert!(!bin.exists());
    assert!(names_in(bin.parent().unwrap()).is_empty(), "{:?}", names_in(bin.parent().unwrap()));
}

/// `mandara uninstall` takes the writers' locks before removing anything,
/// so it waits for an update or install of the same shell to finish; a dry
/// run takes none.
#[test]
fn uninstall_waits_for_the_writers_lock() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    let held = registry::lock_shell(&bin, registry::LOCK_TIMEOUT).unwrap();
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs::default())).uninstall().unwrap();
    assert!(bin.exists());
    assert!(!host.ran().iter().any(|c| c.ends_with("msg quit")), "a dry run asks nothing to quit: {:?}", host.ran());
    let (tx, rx) = std::sync::mpsc::channel();
    let (quit_tx, quit_rx) = std::sync::mpsc::channel();
    let quit = format!("{} msg quit", bin.display());
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut host = FakeHost::default();
            host.on_run.push((quit, Box::new(move || quit_tx.send(std::time::Instant::now()).unwrap())));
            Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs::default()).uninstall().unwrap();
            tx.send(std::time::Instant::now()).unwrap();
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(bin.exists(), "nothing is removed while another party writes");
        let released = std::time::Instant::now();
        drop(held);
        assert!(quit_rx.recv().unwrap() >= released, "the shell is asked to quit only once the lock is taken");
        assert!(rx.recv().unwrap() >= released);
    });
    assert!(!bin.exists());
}

/// With no folder for the shell, uninstall locks nothing, so it removes no
/// shell: one an install puts there meanwhile (here while the running
/// shell is asked to quit) stays, with its agent.
#[test]
fn uninstall_never_removes_a_shell_it_couldnt_lock() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let agent = bin.with_file_name("mandara-agent");
    assert!(!bin.parent().unwrap().exists());
    let mut host = FakeHost::with(&["mandara"]);
    let (appears, appears_agent) = (bin.clone(), agent.clone());
    host.on_run.push((
        "mandara msg quit".into(),
        Box::new(move || {
            std::fs::create_dir_all(appears.parent().unwrap()).unwrap();
            std::fs::write(&appears, b"\x7fELF installed meanwhile").unwrap();
            std::fs::write(&appears_agent, b"\x7fELF agent").unwrap();
        }),
    ));
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs::default()).uninstall().unwrap();
    assert!(host.ran().contains(&"mandara msg quit".to_string()), "{:?}", host.ran());
    assert_eq!((std::fs::read(&bin).unwrap(), std::fs::read(&agent).unwrap()), (b"\x7fELF installed meanwhile".to_vec(), b"\x7fELF agent".to_vec()));
}

/// A relative `--prefix` is resolved against the working folder, so the
/// shell can be locked and installed there.
#[test]
fn a_relative_prefix_is_the_working_folders() {
    let f = Fixture::new();
    let args = InstallArgs { prefix: Some("demo".into()), yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let probe = FakeProbe::default();
    assert_eq!(Installer::new(&mut host, &probe, f.facts(Family::Arch), args.clone()).paths().bin_dir, f.dir.path().join("demo/bin"));
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap();
    let bin = f.dir.path().join("demo/bin/mandara");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF mandara");
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).uninstall().unwrap();
    assert!(!bin.exists());
    // An absolute one stays as it is.
    let absolute = f.dir.path().join("abs");
    let mut host = FakeHost::default();
    assert_eq!(Installer::new(&mut host, &probe, f.facts(Family::Arch), InstallArgs { prefix: Some(absolute.clone()), ..Default::default() }).paths().bin_dir, absolute.join("bin"));
}

/// Which companions follow the shell is decided again under the lock: one
/// removed after it was chosen stays removed, and one installed since
/// (which would stay on its old version beside the new shell) stops the
/// install before anything changes.
#[test]
fn companions_are_chosen_again_under_the_lock() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let installed = bin.with_file_name("mandara-agent");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    std::fs::write(&installed, b"\x7fELF agent old").unwrap();
    std::fs::write(f.exe().with_file_name("mandara-agent"), b"\x7fELF agent new").unwrap();
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    // `mandara companion remove agent` finishes after the agent was chosen.
    let mut host = local_host();
    let gone = installed.clone();
    host.on_say.push(("Installing".into(), Box::new(move || std::fs::remove_file(&gone).unwrap())));
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap();
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF mandara");
    assert!(!installed.exists(), "the removed agent stays removed");
    assert!(host.text().contains("was removed while this install ran"), "{}", host.text());
    // An agent installed after the choice was made: nothing changes.
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    let mut host = local_host();
    let appears = installed.clone();
    host.on_say.push(("Installing".into(), Box::new(move || std::fs::write(&appears, b"\x7fELF agent other").unwrap())));
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap_err();
    assert!(error.contains("was installed while this install ran"), "{error}");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF installed");
    assert_eq!(std::fs::read(&installed).unwrap(), b"\x7fELF agent other");
    // Run again, it is kept in step.
    let mut host = local_host();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap();
    assert_eq!(std::fs::read(&installed).unwrap(), b"\x7fELF agent new");
    // Removed while the install waits for another party's lock, after it
    // chose its companions: the choice made under the lock wins.
    let held = registry::lock_shell(&bin, registry::LOCK_TIMEOUT).unwrap();
    std::thread::scope(|s| {
        let install = s.spawn(|| run(&mut local_host(), &FakeProbe::default(), f.facts(Family::Arch), args.clone()));
        std::thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(&installed).unwrap();
        drop(held);
        install.join().unwrap().unwrap();
    });
    assert!(!installed.exists(), "the removed agent stays removed");
}

/// `mandara install --companion agent` run by the installed shell keeps the
/// shell and writes only the agent: an update that replaced the shell
/// meanwhile makes it stop, so the agent never lands beside another shell.
#[test]
fn a_companion_for_the_installed_shell_needs_that_shell_still_there() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    // A published shell: its agent comes from its own release.
    let release = |host: &mut FakeHost| drop(fake_release_with_agent(host, mandara_version::version(), b"\x7fELF agent for installed"));
    let facts = || Facts { exe: bin.clone(), exe_identity: registry::identity(&bin), x86_64_v3: true, ..f.release_facts(Family::Arch) };
    let args = InstallArgs { companion: vec!["agent".into()], yes: true, no_deps: true, no_greeter: true, no_verify: true, ..Default::default() };
    let agent = bin.with_file_name("mandara-agent");
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    release(&mut host);
    let updated = bin.clone();
    host.on_say.push((
        "Installing".into(),
        Box::new(move || {
            let tmp = updated.with_file_name("mandara.update");
            std::fs::write(&tmp, b"\x7fELF updated").unwrap();
            std::fs::rename(&tmp, &updated).unwrap();
        }),
    ));
    let error = run(&mut host, &FakeProbe::default(), facts(), args.clone()).unwrap_err();
    assert!(error.contains("was replaced while this install ran"), "{error}");
    assert!(!agent.exists(), "no agent beside a shell it wasn't staged for");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF updated");
    // A shell that stayed put: the agent is installed beside it.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    release(&mut host);
    run(&mut host, &FakeProbe::default(), facts(), args).unwrap();
    assert_eq!(std::fs::read(&agent).unwrap(), b"\x7fELF agent for installed");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF updated");
}

/// An update (or another install) that replaced the installed shell while
/// this install downloaded or built wins: an older release is never written
/// over it.
#[test]
fn a_shell_replaced_meanwhile_is_never_overwritten() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF installed").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let updated = bin.clone();
    host.on_say.push((
        "Installing".into(),
        Box::new(move || {
            let tmp = updated.with_file_name("mandara.update");
            std::fs::write(&tmp, b"\x7fELF newer").unwrap();
            std::fs::rename(&tmp, &updated).unwrap();
        }),
    ));
    let args = InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() };
    let error = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args.clone()).unwrap_err();
    assert!(error.contains("was replaced while this install ran"), "{error}");
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF newer");
    // Run again, it installs.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    assert_eq!(std::fs::read(&bin).unwrap(), b"\x7fELF mandara");
}

/// Uninstalling takes this shell's companion rollback copy and its pairing
/// record along (a later reinstall can't roll an uninstalled agent back).
#[test]
fn uninstall_removes_this_shells_companion_rollback_copy() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"\x7fELF B").unwrap();
    std::fs::write(registry::backup_path(&bin), b"\x7fELF A").unwrap();
    let agent = bin.with_file_name("mandara-agent");
    std::fs::write(&agent, b"\x7fELF agent B").unwrap();
    std::fs::write(registry::backup_path(&agent), b"\x7fELF agent A").unwrap();
    registry::pair(&agent, &registry::backup_path(&bin)).unwrap();
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs::default()).uninstall().unwrap();
    assert!(!agent.exists() && !registry::backup_path(&agent).exists() && !registry::pair_path(&agent).exists());
    // A prefix whose folder is gone has nothing to remove, and isn't created.
    let gone = f.dir.path().join("gone");
    let mut host = FakeHost::default();
    Installer::new(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { prefix: Some(gone.clone()), ..Default::default() }).uninstall().unwrap();
    assert!(!gone.exists());
}

#[test]
fn checksum_mismatch_stops_a_release_install() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    fake_release(&mut host, b"\x7fELF 9.9.9", false);
    let mut facts = f.facts(Family::Arch);
    facts.x86_64_v3 = true;
    let err = run(&mut host, &FakeProbe::default(), facts, InstallArgs { version: Some("9.9.9".into()), yes: true, no_deps: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("checksum mismatch"), "{err}");
    assert!(f.home_files().is_empty());
}

#[test]
fn unreachable_release_falls_back_to_source_in_a_dry_run_note() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { latest: true, no_deps: true, no_greeter: true, ..Default::default() })).unwrap();
    let text = host.text();
    assert!(text.contains("couldn't reach GitHub releases") && text.contains("a real run would build from source"), "{text}");
    // A mirror needs a version.
    let mut facts = f.facts(Family::Arch);
    facts.mirror = Some("https://mirror.example".into());
    let err = run(&mut FakeHost::default(), &FakeProbe::default(), facts, dry(InstallArgs { latest: true, no_deps: true, ..Default::default() })).unwrap_err();
    assert!(err.contains("MANDARA_RELEASE_BASE needs --version"));
    // Other CPUs build from source.
    let mut facts = f.facts(Family::Arch);
    facts.arch = "riscv64".into();
    let mut host = FakeHost::default();
    run(&mut host, &FakeProbe::default(), facts, dry(InstallArgs { latest: true, no_deps: true, no_greeter: true, ..Default::default() })).unwrap();
    assert!(host.text().contains("no prebuilt binary for riscv64"));
}

#[test]
fn external_monitor_brightness_setup() {
    let f = Fixture::new();
    let root = f.root();
    std::fs::create_dir_all(root.join("sys/class/drm/card1-DP-1")).unwrap();
    std::fs::create_dir_all(root.join("dev")).unwrap();
    std::fs::write(root.join("etc/group"), "wheel:x:998:u\n").unwrap();
    std::fs::write(root.join("etc/passwd"), "u:x:1000:1000::/home/u:/bin/sh\n").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.answers = Some(true);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(ran.contains(&"sudo tee /etc/modules-load.d/i2c-dev.conf".to_string()), "{ran:#?}");
    let tee = host.ran.iter().find(|c| c.argv.contains(&"tee".to_string())).unwrap();
    assert_eq!(tee.stdin.as_deref(), Some(&b"i2c-dev\n"[..]));
    assert!(ran.contains(&"sudo modprobe i2c-dev".to_string()));
    assert!(ran.contains(&"sudo groupadd -r i2c".to_string()));
    assert!(ran.contains(&"sudo usermod -aG i2c u".to_string()));
    // Access in this boot does not imply that the module loads next boot.
    std::fs::write(root.join("dev/i2c-0"), "").unwrap();
    std::fs::write(root.join("etc/group"), "i2c:x:20:u\n").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.answers = Some(true);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(!host.ran().iter().any(|c| c.contains("usermod")));
    assert!(host.ran().contains(&"sudo tee /etc/modules-load.d/i2c-dev.conf".to_string()));
    assert!(!host.ran().iter().any(|c| c.contains("modprobe")));
    let module_config = root.join("etc/modules-load.d/i2c-dev.conf");
    std::fs::create_dir_all(module_config.parent().unwrap()).unwrap();
    std::fs::write(&module_config, "# Kept by the fixture\nother-module").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.answers = Some(true);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    let tee = host.ran.iter().find(|c| c.argv.contains(&"tee".to_string())).unwrap();
    assert_eq!(tee.stdin.as_deref(), Some(&b"# Kept by the fixture\nother-module\ni2c-dev\n"[..]));
    std::fs::write(&module_config, "# Installed\ni2c-dev\n").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(!host.ran().iter().any(|c| c.contains("modules-load.d") || c.contains("modprobe") || c.contains("usermod")));
}

#[test]
fn group_membership() {
    let groups = "i2c:x:20:alice,bob\nusers:x:100:\n";
    let passwd = "carol:x:1001:100::/home/carol:/bin/sh\n";
    assert!(user_in_group("bob", "i2c", groups, passwd));
    assert!(!user_in_group("carol", "i2c", groups, passwd));
    assert!(user_in_group("carol", "users", groups, passwd));
    assert_eq!(group_gid("i2c", groups), Some(20));
    assert_eq!(group_gid("nope", groups), None);
}

#[test]
fn uninstall_removes_files_and_empties_dropins() {
    let f = Fixture::new();
    let home = f.home();
    let bin = home.join(".local/bin/mandara");
    let desktop = home.join(".local/share/applications/org.mandara.studio.desktop");
    let generated = home.join(".config/mandara/generated");
    for p in [&bin, &desktop] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }
    std::fs::create_dir_all(&generated).unwrap();
    std::fs::write(generated.join("niri.kdl"), "spawn-at-startup \"mandara\"").unwrap();
    std::fs::write(home.join(".config/mandara/config.toml"), "kept").unwrap();
    // A dry run lists, changes nothing.
    let mut host = FakeHost::default();
    let probe = FakeProbe::default();
    run(&mut host, &probe, f.facts(Family::Arch), InstallArgs { uninstall: true, dry_run: true, ..Default::default() }).unwrap();
    assert_eq!(probe.restored.get(), 0);
    assert!(host.text().contains(&format!("would remove {}", bin.display())) && host.text().contains("would empty"));
    assert!(bin.is_file() && host.ran.is_empty());
    // The desktop's settings can't be put back: Mandara stays to try again,
    // whichever of the two commands asked.
    let stuck = FakeProbe { stuck: Some("plasmarc: read-only".into()), ..Default::default() };
    let err = run(&mut FakeHost::default(), &stuck, f.facts(Family::Arch), InstallArgs { uninstall: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("plasmarc") && bin.is_file() && desktop.is_file(), "{err}");
    // For real.
    let mut host = FakeHost::default();
    let probe = FakeProbe { active: true, look: Some("look at plasmarc".into()), ..Default::default() };
    Installer::new(&mut host, &probe, f.facts(Family::Arch), InstallArgs::default()).uninstall().unwrap();
    assert_eq!(probe.restored.get(), 1);
    assert!(host.out.contains(&(Level::Warn, "look at plasmarc".into())));
    assert!(!bin.exists() && !desktop.exists());
    assert!(std::fs::read_to_string(generated.join("niri.kdl")).unwrap().starts_with("// Mandara Shell was uninstalled"));
    assert_eq!(std::fs::read_to_string(home.join(".config/mandara/config.toml")).unwrap(), "kept");
    assert_eq!(host.ran(), [format!("{} msg quit", bin.display())]);
}

/// Nothing of Mandara's stays behind unnoticed: the root-owned copies, the
/// cache and the PATH lines go, settings and data when you say so.
#[test]
fn uninstall_takes_its_leftovers_along() {
    let setup = || {
        let f = Fixture::new();
        let home = f.home();
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        };
        put(home.join(".local/bin/mandara"));
        put(home.join(".local/bin/mandara.old"));
        for file in [".config/mandara/config.toml", ".config/mandara/generated/niri.kdl", ".local/share/mandara/notes/a.md", ".local/share/mandara/retired/1/config.kdl", ".local/share/fonts/mandara/a.ttf", ".local/share/fonts/mine.ttf", ".local/state/mandara/stash.json", ".cache/mandara/themes/a.css"] {
            put(home.join(file));
        }
        for file in ["usr/local/lib/mandara/mandara-admin", "usr/local/lib/mandara/mandara-boot-look", "etc/mandara/greeter.toml"] {
            put(f.root().join(file));
        }
        super::path::add_to_path(&home, &home.join(".local/bin")).unwrap();
        f
    };
    let uninstall = |f: &Fixture, host: &mut FakeHost, probe: &FakeProbe, args: InstallArgs| Installer::new(host, probe, f.facts(Family::Arch), InstallArgs { uninstall: true, ..args }).uninstall().unwrap();
    let root = "sudo rm -r -f /usr/local/lib/mandara".to_string();
    // A dry run changes nothing.
    let f = setup();
    let mut host = FakeHost::with(&["sudo"]);
    uninstall(&f, &mut host, &FakeProbe::default(), dry(InstallArgs::default()));
    assert!(host.ran.is_empty() && host.text().contains(&root) && f.home().join(".cache/mandara").is_dir(), "{}", host.text());
    // `--yes` keeps what you made, and says where it is.
    let mut host = FakeHost::with(&["sudo"]);
    let probe = FakeProbe::default();
    uninstall(&f, &mut host, &probe, InstallArgs { yes: true, ..Default::default() });
    assert!(host.ran().contains(&root), "{:?}", host.ran());
    let home = f.home();
    assert!(!home.join(".cache/mandara").exists() && !home.join(".profile").exists() && probe.cleared.get() == 0);
    assert!(home.join(".config/mandara/config.toml").is_file() && home.join(".local/share/mandara/notes/a.md").is_file());
    let kept = host.out.iter().find(|(_, line)| line.starts_with("Kept: ")).unwrap();
    for dir in [home.join(".config/mandara"), home.join(".local/share/mandara"), home.join(".local/state/mandara"), f.root().join("etc/mandara")] {
        assert!(kept.1.contains(&dir.display().to_string()), "{}", kept.1);
    }
    // Said yes: only what other programs still read stays.
    let f = setup();
    let mut host = FakeHost::with(&["sudo"]);
    host.answers = Some(true);
    let probe = FakeProbe::default();
    uninstall(&f, &mut host, &probe, InstallArgs::default());
    let home = f.home();
    assert_eq!(probe.cleared.get(), 1);
    assert!(!home.join(".config/mandara/config.toml").exists() && home.join(".config/mandara/generated/niri.kdl").is_file());
    assert!(!home.join(".local/share/mandara/notes").exists() && home.join(".local/share/mandara/retired/1/config.kdl").is_file());
    assert!(!home.join(".local/state/mandara").exists() && !home.join(".local/share/fonts/mandara").exists() && home.join(".local/share/fonts/mine.ttf").is_file());
    // Data and state in one folder: what the data keeps stays.
    let f = setup();
    let mut host = FakeHost::with(&["sudo"]);
    host.answers = Some(true);
    let probe = FakeProbe::default();
    let mut installer = Installer::new(&mut host, &probe, f.facts(Family::Arch), InstallArgs { uninstall: true, ..Default::default() });
    installer.paths.state_dir = installer.paths.data_dir.clone();
    installer.uninstall().unwrap();
    assert!(f.home().join(".local/share/mandara/retired/1/config.kdl").is_file() && !f.home().join(".local/share/mandara/notes").exists());
    // Something of another app's couldn't be put back: what it was before
    // is noted in those folders, so they aren't offered.
    let f = setup();
    let mut host = FakeHost::with(&["sudo"]);
    host.answers = Some(true);
    uninstall(&f, &mut host, &FakeProbe { look: Some("gtk.css: read-only".into()), ..Default::default() }, InstallArgs::default());
    assert!(f.home().join(".config/mandara/config.toml").is_file() && f.home().join(".cache/mandara").is_dir());
    // Another file there, other programs in the folder on PATH, and no root.
    let f = setup();
    std::fs::write(f.root().join("usr/local/lib/mandara/mandara-greeter"), "x").unwrap();
    std::fs::write(f.home().join(".local/bin/mine"), "x").unwrap();
    let mut host = FakeHost::with(&["sudo"]);
    let only = "sudo rm -f /usr/local/lib/mandara/mandara-admin /usr/local/lib/mandara/mandara-boot-look".to_string();
    host.failing.insert(only.clone());
    uninstall(&f, &mut host, &FakeProbe::default(), InstallArgs::default());
    assert!(host.ran().contains(&only) && host.text().contains(&format!("To remove it yourself: {only}")), "{}", host.text());
    assert!(f.home().join(".profile").is_file());
}

/// greetd and cage are named, with how to remove them, never removed.
#[test]
fn uninstall_names_the_login_screens_packages() {
    let uninstall = |programs: &[&'static str], unit: Option<&str>, removal: LoginRemoval| {
        let f = Fixture::new();
        if let Some(unit) = unit {
            let link = f.root().join("etc/systemd/system/display-manager.service");
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(unit, link).unwrap();
        }
        let mut host = FakeHost::with(programs);
        let probe = FakeProbe { active: true, removal, ..Default::default() };
        Installer::new(&mut host, &probe, f.facts(Family::Arch), InstallArgs { uninstall: true, ..Default::default() }).uninstall().unwrap();
        assert!(!host.ran().iter().any(|c| c.contains("pacman")), "{:?}", host.ran());
        host.text()
    };
    let ready = || LoginRemoval::Ready("Then:   SDDM".into());
    let all = ["sudo", "pacman", "greetd", "cage"];
    assert!(uninstall(&all, Some("/usr/lib/systemd/system/sddm.service"), ready()).contains("sudo pacman -Rs greetd cage"));
    // greetd still runs another greeter.
    let text = uninstall(&all, Some("/usr/lib/systemd/system/greetd.service"), ready());
    assert!(text.contains("sudo pacman -Rs cage"), "{text}");
    for text in [uninstall(&all[..2], None, ready()), uninstall(&all, None, LoginRemoval::Nothing)] {
        assert!(!text.contains("pacman"), "{text}");
    }
}

/// The login screen used before Mandara Login comes back while Mandara is
/// still there to do it; when it can't, nothing is uninstalled.
#[test]
fn uninstall_gives_the_old_login_screen_back_first() {
    let setup = || {
        let f = Fixture::new();
        let bin = f.home().join(".local/bin/mandara");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "x").unwrap();
        (f, bin)
    };
    let uninstall = |f: &Fixture, host: &mut FakeHost, removal: LoginRemoval, args: InstallArgs| {
        let probe = FakeProbe { active: true, removal, ..Default::default() };
        Installer::new(host, &probe, f.facts(Family::Arch), InstallArgs { uninstall: true, ..args }).uninstall()
    };
    let ready = || LoginRemoval::Ready("Then:   SDDM (used before Mandara Login)".into());
    let root = |f: &Fixture| format!("sudo {} greeter uninstall --apply", f.exe().display());
    // First the login screen, then the shell.
    let (f, bin) = setup();
    let mut host = FakeHost::with(&["sudo"]);
    uninstall(&f, &mut host, ready(), InstallArgs::default()).unwrap();
    assert_eq!(host.ran(), [root(&f), format!("{} msg quit", bin.display())]);
    assert!(!bin.exists() && host.text().contains("Your login screen is back."), "{}", host.text());
    // A dry run shows the plan.
    let (f, bin) = setup();
    let mut host = FakeHost::with(&["sudo"]);
    uninstall(&f, &mut host, ready(), dry(InstallArgs::default())).unwrap();
    assert!(host.ran.is_empty() && bin.exists());
    assert!(host.text().contains("SDDM (used before Mandara Login)") && host.text().contains(&format!("would run: {}", root(&f))), "{}", host.text());
    // It failed, root isn't there, or it can't be done: Mandara stays whole.
    for case in 0..3 {
        let (f, bin) = setup();
        let mut host = FakeHost::with(if case == 1 { &[] } else { &["sudo"] });
        host.failing.insert(root(&f));
        let removal = if case == 2 { LoginRemoval::Blocked("config.toml doesn't parse".into()) } else { ready() };
        let err = uninstall(&f, &mut host, removal, InstallArgs::default()).unwrap_err();
        assert!(err.contains("Mandara wasn't uninstalled") && err.contains("--keep-login-screen"), "{err}");
        assert!(bin.exists() && !host.ran().iter().any(|c| c.ends_with("msg quit")), "{:?}", host.ran());
    }
    // Asked to keep it, the system's own configuration, or none of it there.
    for (removal, keep, said) in [(ready(), true, "Mandara Login stays, as you asked."), (LoginRemoval::System("NixOS chooses the login screen".into()), false, "NixOS chooses"), (LoginRemoval::Nothing, false, "")] {
        let (f, bin) = setup();
        let mut host = FakeHost::with(&["sudo"]);
        uninstall(&f, &mut host, removal, InstallArgs { no_greeter: keep, ..Default::default() }).unwrap();
        assert!(!bin.exists() && host.text().contains(said), "{}", host.text());
        assert_eq!(host.ran(), [format!("{} msg quit", bin.display())]);
    }
}

/// `<bin> update skwir apply`, as the installer runs it.
fn skwir_apply(f: &Fixture) -> String {
    format!("{} update skwir apply", f.home().join(".local/bin/mandara").display())
}

#[test]
fn skwir_is_installed_by_the_installed_binary_unless_left_out() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(host.ran().contains(&skwir_apply(&f)), "{:?}", host.ran());
    // `--no-skwir`.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_skwir: true, ..Default::default() }).unwrap();
    assert!(!host.ran().iter().any(|c| c.contains("update skwir")), "{:?}", host.ran());
    assert!(host.text().contains("Files app: skipped"));
    // A failed download never fails the install.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.failing.insert(skwir_apply(&f));
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("skwir wasn't installed"), "{}", host.text());
    // A dry run only says it.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { no_deps: true, ..Default::default() })).unwrap();
    assert!(host.text().contains(&format!("would run: {}", skwir_apply(&f))), "{}", host.text());
    assert!(!host.ran().iter().any(|c| c.contains("update skwir")));
}

#[test]
fn a_blocked_skwir_apply_claims_no_install() {
    // `update skwir apply` exits 0 when Mandara leaves skwir alone (switched
    // off, another copy, a read-only prefix) and prints why itself.
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(host.ran().contains(&skwir_apply(&f)));
    assert!(!host.text().contains("skwir is in"), "{}", host.text());
    // Installed for real: said.
    let dir = f.home().join(".local/share/mandara/apps/skwir");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(files::SKWIR_SOURCE_FILE), "skwir-org/skwir\nv1.0.0\n").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(host.text().contains(&format!("skwir is in {}", dir.display())), "{}", host.text());
}

#[test]
fn a_skwir_on_path_is_used_and_other_platforms_get_none() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "skwir"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(!host.ran().iter().any(|c| c.contains("update skwir")), "{:?}", host.ran());
    assert!(host.text().contains("Using the skwir already installed"));
    // On 64-bit Arm the Music app's and Terminal app's rows are still there.
    for (facts, install) in [(Facts { arch: "aarch64".into(), ..f.facts(Family::Arch) }, 6), (Facts { libc: "musl", ..f.facts(Family::Arch) }, 4)] {
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        host.tty = true;
        host.menus = vec![install];
        run(&mut host, &FakeProbe::default(), facts, InstallArgs { no_deps: true, ..Default::default() }).unwrap();
        assert!(!host.shown[0].1.iter().any(|r| r.contains("skwir")), "{:?}", host.shown);
        assert!(!host.ran().iter().any(|c| c.contains("update skwir")));
    }
}

#[test]
fn mandaras_own_skwir_on_path_is_still_updated() {
    // Mandara links its copy as `~/.local/bin/skwir`: found on PATH, it is
    // updated, not taken for a skwir installed some other way.
    let f = Fixture::new();
    let dir = f.home().join(".local/share/mandara/apps/skwir");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(files::SKWIR_SOURCE_FILE), "skwir-org/skwir\nv1.0.0\n").unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo", "skwir"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(host.ran().contains(&skwir_apply(&f)), "{:?}", host.ran());
    assert!(!host.text().contains("Using the skwir already installed"), "{}", host.text());
}

#[test]
fn the_setup_screen_can_leave_skwir_out() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    // Files app row (toggled off), then Install.
    host.menus = vec![3, 6];
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_deps: true, ..Default::default() }).unwrap();
    assert!(!host.ran().iter().any(|c| c.contains("update skwir")), "{:?}", host.ran());
    assert!(host.text().contains("Files app: skipped"));
}

/// `<bin> icons <action>`, as the installer runs it.
fn icons(f: &Fixture, action: &str) -> String {
    format!("{} icons {action}", f.home().join(".local/bin/mandara").display())
}

#[test]
fn the_icon_set_is_set_up_by_the_installed_binary_unless_left_out() {
    let f = Fixture::new();
    let args = || InstallArgs { yes: true, no_deps: true, ..Default::default() };
    let install = |host: &mut FakeHost, args| run(host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    install(&mut host, args());
    assert!(host.ran().contains(&icons(&f, "setup")), "{:?}", host.ran());
    // Left out with `--no-icons` or on the setup screen, the shell is told,
    // or it would fetch them at its first start.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    install(&mut host, InstallArgs { no_icons: true, ..args() });
    assert!(host.ran().contains(&icons(&f, "skip")) && !host.ran().contains(&icons(&f, "setup")), "{:?}", host.ran());
    assert!(host.text().contains("Icons: skipped"));
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    host.menus = vec![5, 6];
    install(&mut host, InstallArgs { yes: false, ..args() });
    assert!(host.ran().contains(&icons(&f, "skip")) && !host.ran().contains(&icons(&f, "setup")), "{:?}", host.ran());
    // A failed download never fails the install.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.failing.insert(icons(&f, "setup"));
    install(&mut host, args());
    assert!(host.text().contains("The icons weren't installed"), "{}", host.text());
    // A dry run only says it.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    install(&mut host, dry(args()));
    assert!(host.text().contains(&format!("would run: {}", icons(&f, "setup"))), "{}", host.text());
    assert!(!host.ran().iter().any(|c| c.contains(" icons ")));
}

#[test]
fn playhead_is_installed_and_removed_like_skwir() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let apply = format!("{} update playhead apply", bin.display());
    let args = || InstallArgs { yes: true, no_deps: true, ..Default::default() };
    let ran = |host: &mut FakeHost, facts: Facts, args: InstallArgs| {
        run(host, &FakeProbe::default(), facts, args).unwrap();
        host.ran().iter().any(|c| c.contains("update playhead"))
    };
    for arch in ["x86_64", "aarch64"] {
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        assert!(ran(&mut host, Facts { arch: arch.into(), ..f.facts(Family::Arch) }, args()), "{arch}");
        assert!(host.ran().contains(&apply) && !host.text().contains("Playhead is in"), "{}", host.text());
    }
    // `--no-playhead` leaves it out, and skwir in.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    assert!(!ran(&mut host, f.facts(Family::Arch), InstallArgs { no_playhead: true, ..args() }));
    assert!(host.text().contains("Music app: skipped. Install Playhead later") && host.ran().contains(&skwir_apply(&f)), "{}", host.text());
    // Your own is used; without glibc or another processor there is none.
    let mut host = FakeHost::with(&["pacman", "sudo", "playhead"]);
    assert!(!ran(&mut host, f.facts(Family::Arch), args()));
    assert!(host.text().contains("Using the Playhead already installed"));
    for facts in [Facts { arch: "riscv64".into(), ..f.facts(Family::Arch) }, Facts { libc: "musl", ..f.facts(Family::Arch) }] {
        assert!(!ran(&mut FakeHost::with(&["pacman", "sudo"]), facts, args()));
    }
    // A failed download never fails the install, and says how to retry.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.failing.insert(apply);
    assert!(ran(&mut host, f.facts(Family::Arch), args()));
    assert!(host.text().contains("Playhead wasn't installed. Install it later from Studio → About, or with `mandara update playhead apply`."), "{}", host.text());
    // The setup screen's Music app row, then Install.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    host.menus = vec![4, 7];
    assert!(!ran(&mut host, f.facts(Family::Arch), InstallArgs { no_deps: true, ..Default::default() }));
    // Uninstall asks about it, by name.
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, "x").unwrap();
    let data = f.home().join(".local/share");
    let copy = data.join("mandara/apps/playhead");
    std::fs::create_dir_all(&copy).unwrap();
    let uninstall = || InstallArgs { uninstall: true, ..Default::default() };
    // Not a folder that isn't Mandara's copy.
    let mut host = FakeHost { answers: Some(true), ..Default::default() };
    assert!(!ran(&mut host, f.facts(Family::Arch), uninstall()) && !host.text().contains("Also remove Playhead"), "{}", host.text());
    std::fs::write(copy.join(files::PLAYHEAD_SOURCE_FILE), "edinabazi/playhead\nv1.0.7\n").unwrap();
    // Busy: what's left to remove by hand is named, the app menu entry too.
    std::fs::write(&bin, "x").unwrap();
    std::fs::create_dir_all(data.join("applications")).unwrap();
    let entry = data.join("applications/playhead.desktop");
    std::fs::write(&entry, format!("[Desktop Entry]\nExec=\"{}/Playhead\" %U\n", copy.display())).unwrap();
    std::fs::write(data.join("applications/other.desktop"), "[Desktop Entry]\nExec=/usr/bin/other\n").unwrap();
    let mut host = FakeHost { answers: Some(true), ..Default::default() };
    host.failing.insert(format!("{} update playhead remove", bin.display()));
    assert!(ran(&mut host, f.facts(Family::Arch), uninstall()));
    assert!(host.text().contains(&format!("Could not remove Playhead. Remove {}, {} yourself.", copy.display(), entry.display())), "{}", host.text());
    std::fs::write(&bin, "x").unwrap();
    let mut host = FakeHost { answers: Some(true), ..Default::default() };
    assert!(ran(&mut host, f.facts(Family::Arch), InstallArgs { uninstall: true, ..Default::default() }));
    assert!(host.text().contains("Also remove Playhead") && host.ran().contains(&format!("{} update playhead remove", bin.display())), "{:?}", host.ran());
}

#[test]
fn con_is_installed_only_when_asked_for() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara");
    let apply = format!("{} update con apply", bin.display());
    let ran = |host: &mut FakeHost, args: InstallArgs| {
        run(host, &FakeProbe::default(), f.facts(Family::Arch), args).unwrap();
        host.ran().contains(&apply)
    };
    let args = || InstallArgs { yes: true, no_deps: true, ..Default::default() };
    // Not by itself, and nothing is said about it.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    assert!(!ran(&mut host, args()) && !host.text().contains("Terminal app"), "{}", host.text());
    assert!(ran(&mut FakeHost::with(&["pacman", "sudo"]), InstallArgs { con: true, ..args() }), "--con");
    // On 64-bit Arm too; not where con has no build.
    for (facts, wanted) in [
        (Facts { arch: "aarch64".into(), ..f.facts(Family::Arch) }, true),
        (Facts { arch: "riscv64".into(), ..f.facts(Family::Arch) }, false),
        (Facts { libc: "musl", ..f.facts(Family::Arch) }, false),
    ] {
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        run(&mut host, &FakeProbe::default(), facts, InstallArgs { con: true, ..args() }).unwrap();
        assert_eq!(host.ran().contains(&apply), wanted);
    }
    // Its row starts at no: Install leaves it out, one press adds it.
    for (menus, wanted) in [(vec![7], false), (vec![5, 7], true)] {
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        host.tty = true;
        host.menus = menus;
        assert_eq!(ran(&mut host, InstallArgs { no_deps: true, ..Default::default() }), wanted, "{:?}", host.shown);
    }
    // A failed download says where Studio offers it.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.failing.insert(apply.clone());
    assert!(ran(&mut host, InstallArgs { con: true, ..args() }));
    assert!(host.text().contains("con wasn't installed. Install it later from Studio → Applications, or with `mandara update con apply`."), "{}", host.text());
    // Yours is used; the copy Mandara set up is kept up to date.
    let mut host = FakeHost::with(&["pacman", "sudo", "con"]);
    assert!(!ran(&mut host, InstallArgs { con: true, ..args() }) && host.text().contains("Using the con already installed"));
    let copy = f.home().join(".local/share/mandara/apps/con");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join(files::CON_SOURCE_FILE), "nowledge-co/con-terminal\nv0.1.0-beta.248\n").unwrap();
    assert!(ran(&mut FakeHost::with(&["pacman", "sudo"]), args()));
}

#[test]
fn uninstall_removes_skwir_only_when_asked() {
    let f = Fixture::new();
    let home = f.home();
    let bin = home.join(".local/bin/mandara");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, "x").unwrap();
    std::fs::create_dir_all(home.join(".local/share/mandara/apps/skwir/usr/bin")).unwrap();
    let remove = format!("{} update skwir remove", bin.display());
    // `--yes` takes the default: kept.
    let mut host = FakeHost::default();
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { uninstall: true, yes: true, dry_run: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("Also remove skwir") && !host.text().contains(&format!("would run: {remove}")), "{}", host.text());
    let mut host = FakeHost { answers: Some(true), ..Default::default() };
    // The question waits for you with the shell unlocked: an update
    // meanwhile isn't held up by it.
    let free = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = free.clone();
    let (asked, shell) = (format!("asked: Also remove skwir, the app Mandara installed in {}?", home.join(".local/share/mandara/apps/skwir").display()), bin.clone());
    host.on_say.push((asked, Box::new(move || seen.set(Some(registry::lock_shell(&shell, std::time::Duration::ZERO).is_ok())))));
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { uninstall: true, ..Default::default() }).unwrap();
    assert_eq!(free.get(), Some(true), "asked with the shell unlocked");
    let ran = host.ran();
    let removed = ran.iter().position(|c| *c == remove).unwrap_or_else(|| panic!("{ran:?}"));
    assert_eq!(removed, 1, "after quitting the shell, before the binary goes: {ran:?}");
    assert!(!bin.exists());
}

#[test]
fn config_errors_are_reported_without_retiring() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    let b = f.home().join(".local/bin/mandara").display().to_string();
    let check = format!("{b} setup --check");
    host.codes.insert(check.clone(), crate::installer::SETUP_CONFIG_ERRORS);
    host.stdout.insert(check, "No compositor configuration was found at /home/example/.config/mango/config.conf.".into());
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(!ran.contains(&format!("{b} setup --fix-conflicts")), "{ran:#?}");
    assert!(host.text().contains("Config doctor"));
    assert!(host.text().contains("No compositor configuration was found at /home/example/.config/mango/config.conf."));
}

#[test]
fn prerequisite_and_unclassified_setup_failures_never_offer_conflict_retirement() {
    for code in [crate::installer::SETUP_PREREQUISITE, 1] {
        let f = Fixture::new();
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        let b = f.home().join(".local/bin/mandara").display().to_string();
        host.codes.insert(format!("{b} setup --check"), code);
        run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, ..Default::default() }).unwrap();
        assert!(host.ran().iter().all(|command| !command.contains("--fix-conflicts")));
        let text = host.text();
        assert!(!text.contains("Retire the conflicts"), "{text}");
        assert!(text.contains(if code == crate::installer::SETUP_PREREQUISITE { "Install libxkbcommon" } else { "compositor setup failed" }), "{text}");
    }
}

// ── Package databases (issue #45) ───────────────────────────────────────

/// CachyOS's `pacman.conf`, its databases never synced.
fn unsynced_pacman(f: &Fixture) {
    std::fs::write(f.root().join("etc/pacman.conf"), "[options]\nArchitecture = auto\n\n[cachyos]\nInclude = /etc/pacman.d/cachyos-mirrorlist\n[core]\nInclude = /etc/pacman.d/mirrorlist\n[extra]\nInclude = /etc/pacman.d/mirrorlist\n[multilib]\nInclude = /etc/pacman.d/mirrorlist\n").unwrap();
}

const ARCH_RUN: &str = "pacman -S --needed --noconfirm libxkbcommon wayland vulkan-icd-loader mesa fontconfig freetype2";
const SYNC_QUESTION: &str = "Your package databases are missing or out of date (cachyos, core, extra, multilib). Update them now? This runs `sudo pacman -Syu`, a full system upgrade.";

#[test]
fn missing_pacman_databases_are_synced_with_a_full_upgrade_first() {
    // Dry run: the question and the plan, nothing run as root.
    let f = Fixture::new();
    unsynced_pacman(&f);
    let mut host = FakeHost::with(&["pacman", "sudo", "mango"]);
    host.tty = true;
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), dry(InstallArgs { no_greeter: true, ..Default::default() })).unwrap();
    let text = host.text();
    assert!(text.contains(&format!("would ask: {SYNC_QUESTION} [Y/n] (assuming yes)")), "{text}");
    let sync = text.find("would run: sudo pacman -Syu\n").expect("sync planned");
    let install = text.find(&format!("would run: sudo {ARCH_RUN}\n")).expect("install planned");
    assert!(sync < install);
    assert!(!text.contains("pacman -Sy ") && !text.contains("pacman -Sy\n"), "never a bare -Sy");
    assert!(host.ran().iter().all(|c| !c.starts_with("sudo")), "{:?}", host.ran());

    // Asked at a terminal and accepted: pacman shows the upgrade itself.
    let mut host = FakeHost::with(&["pacman", "sudo", "mango"]);
    host.tty = true;
    host.answers = Some(true);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    let sync = ran.iter().position(|c| c == "sudo pacman -Syu").unwrap_or_else(|| panic!("{ran:#?}"));
    let install = ran.iter().position(|c| c == &format!("sudo {ARCH_RUN}")).unwrap();
    assert!(sync < install);
    assert!(host.text().contains(&format!("asked: {SYNC_QUESTION}")));
    assert!(host.text().contains("package databases up to date"));

    // --yes: the default answer, unattended.
    let mut host = FakeHost::with(&["pacman", "sudo", "mango"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.ran().contains(&"sudo pacman -Syu --noconfirm".to_string()), "{:?}", host.ran());
    assert!(host.text().contains("updating them with `sudo pacman -Syu --noconfirm`, a full system upgrade (--yes: the default answer)"), "{}", host.text());
}

#[test]
fn declining_the_upgrade_stops_with_what_to_do() {
    let f = Fixture::new();
    unsynced_pacman(&f);
    let mut host = FakeHost::with(&["pacman", "sudo", "mango"]);
    host.tty = true;
    host.answers = Some(false);
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("run `sudo pacman -Syu`, then `mandara install` again") && err.contains("--no-deps"), "{err}");
    assert!(host.ran().iter().all(|c| !c.starts_with("sudo")), "{:?}", host.ran());
    assert!(f.home_files().is_empty());
    // A failed upgrade stops too, with its command.
    let mut host = FakeHost::with(&["pacman", "sudo", "mango"]);
    host.failing.insert("sudo pacman -Syu --noconfirm".into());
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("`sudo pacman -Syu --noconfirm` failed"), "{err}");
    assert!(!host.ran().contains(&format!("sudo {ARCH_RUN}")));
}

#[test]
fn a_failed_install_syncs_once_and_retries() {
    // pacman: databases present but stale (a 404 from the mirror, say).
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "mango"]);
    host.tty = true;
    host.failing_once.insert(format!("sudo {ARCH_RUN}"));
    run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    let installs: Vec<usize> = ran.iter().enumerate().filter(|(_, c)| **c == format!("sudo {ARCH_RUN}")).map(|(i, _)| i).collect();
    let sync = ran.iter().position(|c| c == "sudo pacman -Syu").unwrap_or_else(|| panic!("{ran:#?}"));
    assert!(installs.len() == 2 && installs[0] < sync && sync < installs[1], "{ran:#?}");
    assert!(host.text().contains("asked: Your package databases may be out of date. Update them now and try again? This runs `sudo pacman -Syu`, a full system upgrade."), "{}", host.text());
    // dnf refreshes its metadata without asking (no upgrade).
    let mut host = FakeHost::with(&["dnf", "sudo", "niri"]);
    let required = "sudo dnf install -y libxkbcommon libwayland-client vulkan-loader mesa-vulkan-drivers fontconfig freetype";
    host.failing_once.insert(required.into());
    run(&mut host, &FakeProbe::default(), f.facts(Family::Fedora), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    let refresh = ran.iter().position(|c| c == "sudo dnf makecache --refresh").unwrap_or_else(|| panic!("{ran:#?}"));
    assert_eq!(ran.iter().filter(|c| *c == required).count(), 2);
    assert!(ran.iter().rposition(|c| c == required).unwrap() > refresh);
    // Failing again after the sync: the usual error, no loop.
    let mut host = FakeHost::with(&["dnf", "sudo", "niri"]);
    host.failing.insert(required.into());
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Fedora), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("could not install required packages"));
    assert_eq!(host.ran().iter().filter(|c| *c == "sudo dnf makecache --refresh").count(), 1);
}

#[test]
fn apt_downloads_missing_package_lists_first() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.root().join("var/lib/apt/lists/partial")).unwrap();
    let required = "sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends libxkbcommon0 libwayland-client0 libvulkan1 mesa-vulkan-drivers libfontconfig1 libfreetype6 ca-certificates";
    let mut host = FakeHost::with(&["apt-get", "sudo", "niri"]);
    run(&mut host, &FakeProbe::default(), f.facts(Family::Debian), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(ran.iter().position(|c| c == "sudo apt-get update").unwrap() < ran.iter().position(|c| c == required).unwrap(), "{ran:#?}");
    assert!(host.text().contains("no package lists yet: downloading them (sudo apt-get update)"));
    // It can't download them: a clear stop, not apt's "Unable to locate package".
    let mut host = FakeHost::with(&["apt-get", "sudo", "niri"]);
    host.failing.insert("sudo apt-get update".into());
    let err = run(&mut host, &FakeProbe::default(), f.facts(Family::Debian), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("without package lists nothing can be installed"), "{err}");
    assert!(!host.ran().contains(&required.to_string()));
    // Lists present: a failed refresh is only a stale index; installing goes on.
    std::fs::write(f.root().join("var/lib/apt/lists/deb.debian.org_debian_dists_sid_main_binary-amd64_Packages"), "x").unwrap();
    let mut host = FakeHost::with(&["apt-get", "sudo", "niri"]);
    host.failing.insert("sudo apt-get update".into());
    run(&mut host, &FakeProbe::default(), f.facts(Family::Debian), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.ran().contains(&required.to_string()));
}

// ── Installing a compositor ─────────────────────────────────────────────

#[test]
fn no_compositor_offers_a_numbered_choice() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    host.choice = Some(2);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { no_greeter: true, no_autostart: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(text.contains("  1) MangoWM (recommended) · mangowm\n  2) Niri · niri\n  3) Hyprland · hyprland\n  4) Sway · sway\n  5) River Classic · river-classic\n  6) labwc · labwc\n  0) None: stop here, I'll install one myself\n"), "{text}");
    assert!(text.contains("not in Test arch's repositories: Umbriel"));
    assert!(text.contains("asked: Install which one? (0-6)"));
    let ran = host.ran();
    // Availability asked read-only, in the C locale.
    assert!(ran.contains(&"pacman -Si mangowm".to_string()));
    let query = host.ran.iter().find(|c| c.display() == "pacman -Si niri").unwrap();
    assert!(query.env.contains(&("LC_ALL".into(), "C".into())) && query.io == Io::Capture);
    let b = f.home().join(".local/bin/mandara").display().to_string();
    let niri = ran.iter().position(|c| c == "sudo pacman -S --needed --noconfirm niri").unwrap_or_else(|| panic!("{ran:#?}"));
    assert!(ran.contains(&"sudo pacman -S --needed --noconfirm xdg-desktop-portal-gnome".to_string()));
    let setup = ran.iter().position(|c| *c == format!("{b} setup --compositor niri")).unwrap_or_else(|| panic!("{ran:#?}"));
    assert!(niri < setup);
    assert!(!ran.iter().any(|c| c.ends_with(" mangowm") && c.starts_with("sudo")));

    // 0, or no terminal: it stops, and says what to do.
    for choice in [Some(0), None] {
        let f = Fixture::new();
        let mut host = FakeHost::with(&["pacman", "sudo"]);
        host.choice = choice;
        let error = run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, "ubuntu:GNOME"), InstallArgs { no_greeter: true, no_autostart: true, ..Default::default() }).unwrap_err();
        assert_eq!(error, "Mandara wasn't installed, and nothing was changed.");
        nothing_changed(&f, &host);
        let text = host.text();
        for line in [
            "You're using GNOME, which Mandara can't run on.",
            "run the same command again with this at the end: --compositor mango",
            "The others you can name there: niri, hyprland, sway, river, labwc",
            "then run the same command again: sudo pacman -S mangowm",
            "https://mandara.sh/docs/install.html#no-compositor-yet",
            "use --without-compositor.",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
    }
}

/// Only questions were asked of the system, and no file was written.
fn nothing_changed(f: &Fixture, host: &FakeHost) {
    let changing: Vec<String> = host.ran().into_iter().filter(|c| !["pacman -Si ", "apt-cache show ", "apk search ", "river -version", "rpm-ostree status "].iter().any(|query| c.starts_with(query))).collect();
    assert!(changing.is_empty(), "{changing:?}");
    let left: Vec<PathBuf> = std::fs::read_dir(f.home()).unwrap().flatten().map(|e| e.path()).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn unattended_installs_only_the_named_compositor() {
    let f = Fixture::new();
    // --yes alone never picks one, so it stops.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.choice = Some(1);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(host.text().contains("with this at the end: --compositor mango") && !host.text().contains("You're using"), "{}", host.text());
    nothing_changed(&f, &host);
    // --compositor hypr --yes: installed, then set up.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { yes: true, no_greeter: true, compositor: Some("hypr".into()), ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(ran.contains(&"sudo pacman -S --needed --noconfirm hyprland".to_string()), "{ran:#?}");
    assert!(ran.contains(&"sudo pacman -S --needed --noconfirm xdg-desktop-portal-hyprland".to_string()));
    let b = f.home().join(".local/bin/mandara").display().to_string();
    assert!(ran.contains(&format!("{b} setup --compositor hyprland --autostart")), "{ran:#?}");
    // Named with --yes: installed without a question.
    assert!(host.text().contains("Hyprland (hyprland)") && !host.text().contains("asked:"), "{}", host.text());
    // Already installed: nothing to do.
    let mut host = FakeHost::with(&["pacman", "sudo", "Hyprland"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { yes: true, no_greeter: true, compositor: Some("hyprland".into()), ..Default::default() }).unwrap();
    assert!(!host.text().contains("Installing a compositor"));
    // Declined: it stops.
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.answers = Some(false);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { no_greeter: true, compositor: Some("niri".into()), ..Default::default() }).unwrap_err();
    nothing_changed(&f, &host);
    assert!(host.text().contains("asked: Niri isn't installed. Install it now (niri, from your distribution's repositories)?"));
    assert!(host.text().contains("with this at the end: --compositor niri") && host.text().contains("command again: sudo pacman -S niri"), "{}", host.text());
}

#[test]
fn compositors_follow_each_familys_repositories() {
    let f = Fixture::new();
    // A Debian without Hyprland, Sway or labwc: apt says so, nothing is
    // offered.
    let mut host = FakeHost::with(&["apt-get", "sudo"]);
    host.failing.insert("apt-cache show hyprland".into());
    host.failing.insert("apt-cache show sway".into());
    host.failing.insert("apt-cache show labwc".into());
    host.choice = Some(1);
    std::fs::create_dir_all(f.root().join("var/lib/apt/lists")).unwrap();
    std::fs::write(f.root().join("var/lib/apt/lists/deb.debian.org_debian_dists_trixie_main_binary-amd64_Packages"), "x").unwrap();
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Debian, ""), InstallArgs { no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(host.text().contains("Install a supported compositor, then run the same command again."), "{}", host.text());
    nothing_changed(&f, &host);
    // Without package lists yet, Hyprland (only some releases carry it) is
    // suggested to nobody, but still tried for who names it.
    let bare = Fixture::new();
    let mut host = FakeHost::with(&["apt-get", "sudo"]);
    run(&mut host, &FakeProbe::default(), bare.elsewhere(Family::Debian, ""), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(host.text().contains("with this at the end: --compositor sway") && !host.text().contains("hyprland"), "{}", host.text());
    nothing_changed(&bare, &host);
    let mut host = FakeHost::with(&["apt-get", "sudo"]);
    run(&mut host, &FakeProbe::default(), bare.elsewhere(Family::Debian, ""), dry(InstallArgs { yes: true, no_greeter: true, compositor: Some("hyprland".into()), ..Default::default() })).unwrap();
    assert!(!host.text().contains("repositories don't have Hyprland"), "{}", host.text());
    // Fedora: Niri only.
    let mut host = FakeHost::with(&["dnf", "sudo"]);
    host.choice = Some(1);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Fedora, ""), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("  1) Niri (recommended) · niri\n  2) Sway · sway\n  3) labwc · labwc\n  0) None"), "{}", host.text());
    assert!(host.ran().contains(&"sudo dnf install -y niri".to_string()));
    // apk lists nothing for a package it lacks.
    let mut host = FakeHost::with(&["apk", "sudo"]);
    host.stdout.insert("apk search -x niri".into(), "niri-25.11-r2\n".into());
    host.choice = Some(1);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Alpine, ""), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("  1) Niri (recommended) · niri\n  0) None"), "{}", host.text());
    // Named but not carried: a hint, no install.
    let mut host = FakeHost::with(&["emerge", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Gentoo, ""), dry(InstallArgs { no_greeter: true, compositor: Some("niri".into()), ..Default::default() })).unwrap();
    assert!(host.text().contains("Test gentoo's own repositories don't have Niri."), "{}", host.text());
    // --no-deps: hints only, and it stops.
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { yes: true, no_deps: true, no_greeter: true, compositor: Some("niri".into()), ..Default::default() }).unwrap_err();
    assert!(host.text().contains("Niri isn't installed.") && !host.text().contains("--compositor niri"), "{}", host.text());
    nothing_changed(&f, &host);
}

#[test]
fn a_compositor_that_cannot_be_used_stops_the_install() {
    // KWin without Plasma's session never shows at login; River 0.4 dropped
    // what Mandara needs.
    for (programs, river, said) in [
        (&["pacman", "sudo", "kwin_wayland"][..], "", "KWin is installed, but Plasma’s login session isn’t"),
        (&["pacman", "sudo", "river"], "0.4.1-dev\n", "River 0.4 is installed, but Mandara needs River Classic (0.3)."),
    ] {
        for named in [None, Some(if river.is_empty() { "plasma" } else { "river" }.to_string())] {
            let f = Fixture::new();
            let mut host = FakeHost::with(programs);
            host.stdout.insert("river -version".into(), river.into());
            run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, "GNOME"), InstallArgs { no_greeter: true, compositor: named, ..Default::default() }).unwrap_err();
            assert!(host.text().contains(said), "{}", host.text());
            nothing_changed(&f, &host);
        }
    }
    // River Classic, and one whose version can't be read, are fine.
    for version in ["0.3.12\n", "", "river"] {
        let f = Fixture::new();
        let mut host = FakeHost::with(&["pacman", "sudo", "river"]);
        host.stdout.insert("river -version".into(), version.into());
        run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
        assert!(host.text().contains("Mandara is installed."));
    }
    // The compositor this session runs on needs no program on $PATH.
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), Facts { running: Some("dwl"), ..f.elsewhere(Family::Arch, "") }, InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("Mandara is installed."));
}

#[test]
fn a_compositor_that_fails_to_install_stops_the_install() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.failing.insert("sudo pacman -S --needed --noconfirm niri".into());
    let args = InstallArgs { yes: true, no_greeter: true, compositor: Some("niri".into()), ..Default::default() };
    let error = run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), args).unwrap_err();
    assert_eq!(error, "Niri couldn't be installed, so Mandara wasn't installed either.");
    assert!(!f.home().join(".local/bin/mandara").exists());
}

#[test]
fn the_install_goes_on_without_a_compositor_when_asked_or_already_there() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, "GNOME"), InstallArgs { yes: true, no_greeter: true, without_compositor: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("Install a supported compositor, then choose it on your login screen to use Mandara."), "{}", host.text());
    // Installed now: another run is never refused.
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, "GNOME"), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("Mandara is installed already, so this goes on."), "{}", host.text());
    // A dry run says where a real one stops.
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), dry(InstallArgs { yes: true, no_greeter: true, ..Default::default() })).unwrap();
    assert!(host.text().contains("A real run stops here."), "{}", host.text());
}

#[test]
fn a_session_mandara_cannot_run_on_is_sent_to_the_login_screen() {
    for (desktop, x11, said) in [
        ("ubuntu:GNOME", false, Some("You're using GNOME now, where Mandara can't run. Log out and choose Niri on your login screen.")),
        ("X-Cinnamon", true, Some("You're using Cinnamon now")),
        ("KDE", true, Some("You're using Plasma (X11) now")),
        // Plasma on Wayland, or a supported compositor, seen from a shell
        // that lost its display; and nothing to go by.
        ("KDE", false, None),
        ("sway", false, None),
        ("", false, None),
        // Never printed as it is.
        ("\u{1b}[31mdesk", false, None),
    ] {
        let f = Fixture::new();
        let mut host = FakeHost::with(&["pacman", "sudo", "niri"]);
        run(&mut host, &FakeProbe::default(), Facts { x11, ..f.elsewhere(Family::Arch, desktop) }, InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
        let text = host.text();
        assert_eq!(text.contains("Start it:"), said.is_none(), "{desktop}: {text}");
        assert!(said.is_none_or(|said| text.contains(said)), "{desktop}: {text}");
        assert_eq!(text.contains("You're using"), said.is_some(), "{desktop}: {text}");
    }
}

/// The advice names a compositor Mandara can run on, in every session it
/// can't.
#[test]
fn the_login_advice_names_a_usable_compositor() {
    let advice = |programs: &[&str], river: &str, facts: fn(Facts) -> Facts| {
        let f = Fixture::new();
        let mut host = FakeHost::with(&[&["pacman", "sudo"], programs].concat());
        host.stdout.insert("river -version".into(), river.into());
        let done = run(&mut host, &FakeProbe::default(), facts(f.elsewhere(Family::Arch, "")), InstallArgs { no_greeter: true, no_autostart: true, ..Default::default() });
        if done.is_err() {
            nothing_changed(&f, &host);
        }
        (done, host.text())
    };
    const NIRI: &str = "Mandara can't run in this session. Log out and choose Niri on your login screen.";
    // X11 without a desktop name.
    let x11 = |facts| Facts { x11: true, ..facts };
    let (done, text) = advice(&["niri"], "", x11);
    assert!(done.is_ok() && text.contains(NIRI) && !text.contains("Start it:"), "{text}");
    // KWin without Plasma's session comes first in the list, but can't be
    // chosen on a login screen.
    let gnome = |facts| Facts { desktop: "GNOME".into(), ..facts };
    let (done, text) = advice(&["kwin_wayland", "niri"], "", gnome);
    assert!(done.is_ok() && text.contains("Log out and choose Niri on your login screen."), "{text}");
    // Started from River itself: 0.3 is fine, 0.4 is not.
    let river = |facts| Facts { running: Some("river"), ..facts };
    let (done, text) = advice(&["river"], "0.3.12", river);
    assert!(done.is_ok() && text.contains("Start it:"), "{text}");
    let (done, text) = advice(&["river"], "0.4.1", river);
    assert!(done.is_err() && text.contains("River 0.4 is installed, but Mandara needs River Classic (0.3)."), "{text}");
    let (done, text) = advice(&["river", "niri"], "0.4.1", river);
    assert!(done.is_ok() && text.contains(NIRI) && !text.contains("Start it:"), "{text}");
}

#[test]
fn dry_run_shows_the_compositor_plan() {
    let f = Fixture::new();
    unsynced_pacman(&f);
    let mut host = FakeHost::with(&["pacman", "sudo"]);
    host.tty = true;
    run(&mut host, &FakeProbe::default(), f.elsewhere(Family::Arch, ""), dry(InstallArgs { no_greeter: true, ..Default::default() })).unwrap();
    let text = host.text();
    assert!(text.contains("would ask: Install which one? [1] (assuming 1)"), "{text}");
    let sync = text.find("would run: sudo pacman -Syu\n").unwrap();
    let mango = text.find("would run: sudo pacman -S --needed --noconfirm mangowm\n").unwrap();
    assert!(sync < mango);
    assert!(text.contains("would run: sudo pacman -S --needed --noconfirm xdg-desktop-portal-wlr\n"));
    assert!(text.contains("then run: mandara setup --compositor mango --autostart"));
    // The databases aren't synced yet in a dry run: the table is trusted
    // (and says so) and nothing is queried.
    assert!(host.ran().iter().all(|c| !c.contains("pacman")), "{:?}", host.ran());
    assert!(text.contains("from Mandara's package table: the package databases aren't downloaded yet"));
}

/// What `sh` (or `fish`) ends up with on `PATH` after reading `profile`,
/// or `None` when that shell isn't installed.
fn path_after(shell: &str, profile: &Path) -> Option<String> {
    crate::host::find_program(shell, std::env::var_os("PATH").as_deref())?;
    let script = match shell {
        "fish" => format!("set -gx PATH /usr/bin; source {}; string join : $PATH", super::fish_word(&profile.to_string_lossy())),
        _ => format!("PATH=/usr/bin; . {}; printf %s \"$PATH\"", super::sh_word(&profile.to_string_lossy())),
    };
    let flags: &[&str] = if shell == "fish" { &["--no-config", "-c"] } else { &["-c"] };
    let out = std::process::Command::new(shell).args(flags).arg(&script).env("HOME", profile.parent()?).output().ok()?;
    assert!(out.status.success(), "{shell}: {}", String::from_utf8_lossy(&out.stderr));
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[test]
fn the_path_line_keeps_an_awkward_folder_as_one_word() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.home().join(".config/fish")).unwrap();
    let bin = f.home().join("my bin/it's $HOME `x` \"q\" \\b");
    std::fs::create_dir_all(&bin).unwrap();
    let changed = super::add_to_path(&f.home(), &bin).unwrap();
    assert_eq!(changed.len(), 3, "{changed:?}");
    let want = bin.to_string_lossy();
    if let Some(path) = path_after("sh", &f.home().join(".profile")) {
        assert_eq!(path, format!("{want}:/usr/bin"));
    }
    if let Some(path) = path_after("fish", &f.home().join(".config/fish/conf.d/mandara-path.fish")) {
        assert!(path.split(':').any(|p| p == want), "{path}");
    }
    // Already on PATH there: reading the profile twice adds it once.
    let twice = f.home().join("twice");
    let profile = std::fs::read_to_string(f.home().join(".profile")).unwrap();
    std::fs::write(&twice, format!("{profile}{profile}")).unwrap();
    if let Some(path) = path_after("sh", &twice) {
        assert_eq!(path, format!("{want}:/usr/bin"));
    }
    // A second run with the same folder changes nothing.
    assert!(super::add_to_path(&f.home(), &bin).unwrap().is_empty());
}

#[test]
fn a_new_prefix_replaces_the_old_path_line() {
    let f = Fixture::new();
    std::fs::write(f.home().join(".profile"), "export EDITOR=vi\n").unwrap();
    let old = f.home().join(".local/bin");
    let new = f.home().join("opt/bin");
    assert_eq!(super::add_to_path(&f.home(), &old).unwrap().len(), 2);
    // The mark alone isn't enough: the folder on that line is what counts.
    assert_eq!(super::add_to_path(&f.home(), &new).unwrap().len(), 2);
    let profile = std::fs::read_to_string(f.home().join(".profile")).unwrap();
    assert!(profile.starts_with("export EDITOR=vi\n"), "{profile}");
    assert_eq!(profile.matches(super::PATH_MARK).count(), 1, "{profile}");
    assert!(profile.contains(&super::posix_path_line(&new.to_string_lossy())) && !profile.contains(&*old.to_string_lossy()), "{profile}");
}

#[test]
fn installing_into_an_existing_path_refreshes_only_old_marked_entries() {
    let f = Fixture::new();
    super::add_to_path(&f.home(), &f.home().join("old/bin")).unwrap();
    std::fs::write(f.home().join(".bashrc"), "export EDITOR=vi\n").unwrap();
    let mut facts = f.facts(Family::Fedora);
    facts.path_var = format!("{}:/usr/bin", f.home().join(".local/bin").display());
    let mut host = FakeHost::with(&["dnf", "sudo"]);
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    let profile = std::fs::read_to_string(f.home().join(".profile")).unwrap();
    assert!(profile.contains(&*f.home().join(".local/bin").to_string_lossy()));
    assert!(!profile.contains("old/bin"));
    assert_eq!(std::fs::read_to_string(f.home().join(".bashrc")).unwrap(), "export EDITOR=vi\n");
}

#[test]
fn upgrades_and_uninstall_preserve_plugins_bluetooth_and_studio_window_state() {
    for uninstall in [false, true] {
        let f = Fixture::new();
        let files = [
            (".local/state/mandara/studio-ui.toml", "window_size = [1300.0, 900.0]\n"),
            (".local/share/mandara/plugins/picker/plugin.toml", "id='picker'\nname='Picker'\n"),
            (".local/share/mandara/plugins/picker/.source", "author/picker\nv0.1.0\n"),
            (".config/mandara/config.toml", "[plugins.grants.picker]\ngeneration=7\ncapabilities=['files.folders','files.read','net:example.com']\nfolders=['/media/Steam/steamapps/workshop/content/431960']\n[bluetooth]\nadapter='hci1'\nauto_connect=false\n"),
        ];
        for (name, bytes) in files {
            let path = f.home().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let mut host = FakeHost::with(&["dnf", "sudo"]);
        run(&mut host, &FakeProbe::default(), f.facts(Family::Fedora), InstallArgs { uninstall, yes: true, no_deps: true, ..Default::default() }).unwrap();
        for (name, bytes) in files {
            assert_eq!(std::fs::read_to_string(f.home().join(name)).unwrap(), bytes, "{name}; uninstall={uninstall}");
        }
    }
}

#[test]
fn an_unreadable_profile_does_not_abort_an_existing_path_install() {
    let f = Fixture::new();
    let original = [0xff, 0xfe];
    std::fs::write(f.home().join(".profile"), original).unwrap();
    let mut facts = f.facts(Family::Fedora);
    facts.path_var = format!("{}:/usr/bin", f.home().join(".local/bin").display());
    let mut host = FakeHost::with(&["dnf", "sudo"]);
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert_eq!(std::fs::read(f.home().join(".profile")).unwrap(), original);
    assert!(host.text().contains("Could not update PATH"));
    assert!(f.home().join(".local/bin/mandara").is_file());
}

#[test]
fn uninstall_removes_only_mandaras_own_plasma_startup_entry() {
    for (owned, dry_run) in [(true, false), (false, false), (true, true)] {
        let f = Fixture::new();
        let startup = f.home().join(".config/autostart").join(files::KWIN_AUTOSTART_FILE);
        std::fs::create_dir_all(startup.parent().unwrap()).unwrap();
        let text = if owned { format!("[Desktop Entry]\nExec=mandara\n{}\n", files::KWIN_AUTOSTART_MARKER) } else { "[Desktop Entry]\nExec=my-command\n".into() };
        std::fs::write(&startup, &text).unwrap();
        let mut host = FakeHost::default();
        run(&mut host, &FakeProbe::default(), f.facts(Family::Arch), InstallArgs { uninstall: true, dry_run, ..Default::default() }).unwrap();
        if owned && !dry_run { assert!(!startup.exists()); }
        else { assert_eq!(std::fs::read_to_string(startup).unwrap(), text); }
    }
}

#[test]
fn an_existing_plasma_session_needs_no_extra_compositor_installation() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["kwin_wayland", "dnf", "sudo"]);
    run(&mut host, &FakeProbe::default(), Facts { running: Some("kwin"), ..f.facts(Family::Fedora) }, InstallArgs { compositor: Some("kwin".into()), yes: true, no_deps: true, ..Default::default() }).unwrap();
    assert!(!host.text().contains("Installing a compositor"));
    assert!(host.ran().iter().any(|cmd| cmd.contains("setup --compositor kwin")));
}

#[test]
fn completion_explains_when_the_calling_terminal_needs_a_new_path() {
    let fixture = Fixture::new();
    for on_path in [false, true] {
        let mut host = FakeHost::default();
        let probe = FakeProbe::default();
        let mut facts = fixture.facts(Family::Arch);
        let bin = fixture.home().join(".local/bin");
        facts.path_var = if on_path { format!("{}:/usr/bin", bin.display()) } else { "/usr/bin".into() };
        Installer::new(&mut host, &probe, facts, InstallArgs::default()).completion();
        let output: Vec<_> = host.out.iter().map(|(_, text)| text.as_str()).collect();
        let path_note = output.iter().position(|text| text.contains("open a new terminal"));
        assert_eq!(path_note.is_some(), !on_path);
        let start = output.iter().position(|text| text.starts_with("Start it:")).unwrap();
        if let Some(note) = path_note { assert!(note < start); }
        assert!(output.iter().any(|text| text.contains("application menu")));
        assert!(output.iter().any(|text| text.contains("Studio → About → Update now")));
        assert!(host.ran.is_empty(), "completion only prints instructions");
    }
}

#[test]
fn completion_translates_every_instruction_in_the_callers_language() {
    let fixture = Fixture::new();
    for lang in mandara_i18n::Lang::ALL {
        let _language = mandara_i18n::scoped(Some(lang));
        let mut host = FakeHost::default();
        let probe = FakeProbe::default();
        Installer::new(&mut host, &probe, fixture.facts(Family::Arch), InstallArgs::default()).completion();
        for key in ["Mandara is installed.", "Start it:        mandara            (or log in again if autostart is on)", "Settings:        mandara studio", "Health & repair: mandara studio maintenance"] {
            let expected = mandara_i18n::t(key);
            assert!(host.out.iter().any(|(_, text)| text == expected), "{}: {key}", lang.code());
            if lang != mandara_i18n::Lang::En { assert_ne!(expected, key, "{}: {key}", lang.code()); }
        }
        assert!(host.ran.is_empty());
    }
}

#[test]
fn kwin_is_offered_only_when_installed_and_defaults_use_the_visible_rows() {
    for installed in [false, true] {
        let host = FakeHost::with(if installed { &["kwin_wayland", "niri"] } else { &["niri"] });
        let (names, rows, default) = compositor_rows(&host, Some("niri"));
        assert_eq!(names.contains(&"kwin"), installed);
        assert_eq!(names[default], "niri");
        assert_eq!(rows[default].label, "Niri");
        let (names, _, default) = compositor_rows(&host, Some("kwin"));
        assert_eq!(default, 0);
        assert_eq!(names[default], if installed { "kwin" } else { "mango" });
    }
}

#[test]
fn failed_kwin_availability_is_not_reported_as_a_config_or_keyboard_error() {
    let f = Fixture::new();
    let mut host = FakeHost::with(&["pacman", "sudo", "kwin_wayland"]);
    let bin = f.home().join(".local/bin/mandara").display().to_string();
    let check = format!("{bin} setup --check --compositor kwin");
    host.codes.insert(check.clone(), crate::installer::SETUP_AVAILABILITY);
    host.stdout.insert(check, "KWin availability: unable to start probe".into());
    run(&mut host, &FakeProbe::default(), Facts { running: Some("kwin"), ..f.facts(Family::Arch) }, InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, compositor: Some("kwin".into()), ..Default::default() }).unwrap();
    let text = host.text();
    assert_eq!(text.matches("KWin availability: unable to start probe").count(), 1, "{text}");
    assert!(!text.contains("your compositor reports errors in its config"));
    assert!(!text.contains("Install libxkbcommon"));
    assert!(host.ran().iter().all(|command| !command.contains("--fix-conflicts")));
}

#[test]
fn kwin_without_plasmas_session_names_the_package_once() {
    let f = Fixture::new();
    let bin = f.home().join(".local/bin/mandara").display().to_string();
    let args = || InstallArgs { yes: true, no_deps: true, no_greeter: true, no_autostart: true, compositor: Some("kwin".into()), ..Default::default() };
    let hint = crate::plasma::missing_session_hint(Family::Arch, &f.facts(Family::Arch).os, |p| p == crate::plasma::KWIN_PROGRAM, || false).unwrap();
    // Setup prints the same sentence; the installer shows it once, as a warning.
    let mut host = FakeHost::with(&["pacman", "sudo", "kwin_wayland"]);
    host.stdout.insert(format!("{bin} setup --compositor kwin"), format!("{hint}\n"));
    run(&mut host, &FakeProbe::default(), Facts { running: Some("kwin"), ..f.facts(Family::Arch) }, args()).unwrap();
    assert_eq!(host.text().matches(hint.as_str()).count(), 1, "{}", host.text());
    assert!(host.out.iter().any(|(level, text)| *level == Level::Warn && text.contains("plasma-workspace")));
    // Installing for another compositor still warns: KWin can't be picked at login.
    let mut host = FakeHost::with(&["pacman", "sudo", "kwin_wayland", "niri"]);
    run(&mut host, &FakeProbe::default(), Facts { running: Some("kwin"), ..f.facts(Family::Arch) }, InstallArgs { compositor: Some("niri".into()), ..args() }).unwrap();
    assert_eq!(host.text().matches(hint.as_str()).count(), 1, "{}", host.text());
    // With the session in place (or no KWin at all) nothing is said.
    let sessions = f.root().join("usr/share/wayland-sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("plasma.desktop"), "[Desktop Entry]\nName=Plasma (Wayland)\nExec=startplasma-wayland\n").unwrap();
    for programs in [&["pacman", "sudo", "kwin_wayland"][..], &["pacman", "sudo", "niri"][..]] {
        let mut host = FakeHost::with(programs);
        run(&mut host, &FakeProbe::default(), Facts { running: Some("kwin"), ..f.facts(Family::Arch) }, args()).unwrap();
        assert!(!host.text().contains("Plasma’s login session"), "{}", host.text());
    }
}

// ── Image-based systems ─────────────────────────────────────────────────

const BAZZITE: &str = include_str!("../../fixtures/image/bazzite.os-release");
const AEON: &str = include_str!("../../fixtures/image/aeon.os-release");
const VANILLA: &str = include_str!("../../fixtures/image/vanillaos.os-release");
const STEAMOS: &str = include_str!("../../fixtures/image/steamos.os-release");
const STATUS_PENDING: &str = include_str!("../../fixtures/image/rpm-ostree-status-pending.json");
const STATUS_BOOTED: &str = include_str!("../../fixtures/image/rpm-ostree-status-booted.json");

impl Fixture {
    /// An image-based system: its os-release, family and tool.
    fn image_facts(&self, os_release: &str, image: ImageSystem) -> Facts {
        let os = OsRelease::parse(os_release);
        let family = Family::detect(&os, |_| false);
        Facts { os, family, image: Some(image), ..self.facts(family) }
    }
}

/// A host whose image has every package of `family`'s tables except
/// `lacking`, answering `image`'s query the way its tool does.
fn image_host(image: ImageSystem, family: Family, programs: &[&str], lacking: &[&str]) -> FakeHost {
    let mut host = FakeHost::with(programs);
    let set = packages::for_family(family).unwrap();
    let portals = packages::portal_packages(family, |p| programs.contains(&p));
    let optional: Vec<&str> = set.opt.iter().chain(set.svc).chain(portals.iter()).copied().collect();
    for group in [set.run.to_vec(), optional, set.build.to_vec(), set.greeter.to_vec()] {
        let reply: String = group
            .iter()
            .map(|p| match (lacking.contains(p), image) {
                (true, ImageSystem::RpmOstree | ImageSystem::Transactional) => format!("no package provides {p}\n"),
                (true, ImageSystem::SteamOs) => format!("{p}\n"),
                (true, ImageSystem::Abroot) | (false, ImageSystem::SteamOs) => String::new(),
                (false, ImageSystem::Abroot) => format!("{p} ii \n"),
                (false, _) => format!("{p}-1.0-1.x86_64\n"),
            })
            .collect();
        // Nothing else provides power-profiles-daemon's role here.
        let reply = if image.query_argv(&group).iter().any(|a| a == "ppd-service") { format!("{reply}no package provides ppd-service\n") } else { reply };
        host.stdout.insert(image.query_argv(&group).join(" "), reply);
    }
    host
}

/// Bazzite (KDE, so KWin is there) lacking two optional packages and
/// greetd + cage: one rpm-ostree transaction adds exactly those, after one
/// question, at the end; nothing goes through dnf, and the login screen
/// switch waits for the reboot.
#[test]
fn bazzite_layers_only_what_its_image_lacks_in_one_transaction() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "dnf", "sudo", "systemctl", "kwin_wayland"];
    let lacking = ["jetbrains-mono-fonts", "i2c-tools", "google-noto-sans-telugu-fonts", "greetd", "cage"];
    let repositories = |host: &mut FakeHost| {
        // The repositories have no google-noto-sans-telugu-fonts here: it is skipped, not layered.
        let argv = ImageSystem::RpmOstree.available_argv(&["google-noto-sans-telugu-fonts", "jetbrains-mono-fonts", "i2c-tools"], |p| p == "dnf").unwrap();
        host.stdout.insert(argv.join(" "), "jetbrains-mono-fonts\ni2c-tools\n".into());
        host.stdout.insert(OstreeStatus::argv().join(" "), STATUS_BOOTED.into());
    };
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &lacking);
    repositories(&mut host);
    let facts = f.image_facts(BAZZITE, ImageSystem::RpmOstree);
    assert_eq!(facts.family, Family::Fedora);
    run(&mut host, &FakeProbe::default(), facts.clone(), dry(InstallArgs::default())).unwrap();
    let text = host.text();
    assert!(text.contains("Bazzite is image-based"), "{text}");
    assert!(text.contains("skipped google-noto-sans-telugu-fonts (not available)"), "{text}");
    assert!(text.contains("would run: sudo rpm-ostree install --idempotent greetd cage jetbrains-mono-fonts i2c-tools\n"), "{text}");
    assert_eq!(text.matches("rpm-ostree install").count(), 1, "one transaction\n{text}");
    assert!(text.contains("would ask: Add 4 packages with rpm-ostree?"), "{text}");
    assert!(!text.contains("dnf install"), "{text}");
    assert!(!text.contains("switch plan"), "the plan is made after the reboot\n{text}");
    assert!(!text.contains("would run: sudo ") || !text.lines().any(|l| l.starts_with("would run: sudo ") && l.ends_with("greeter use mandara --apply")), "no switch before the reboot\n{text}");
    assert!(text.contains("Studio → Login & Lock Screens → Login → Login manager, or run: sudo"), "{text}");
    // The admin helper goes to /usr/local, which survives updates here.
    assert!(text.contains(&format!("would run: sudo install -D -o root -g root -m 0755 {} {ADMIN_EXE}", f.exe().display())), "{text}");
    assert!(f.home_files().is_empty(), "a dry run changes nothing");

    // The real run: everything else first, then the one transaction.
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &lacking);
    repositories(&mut host);
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    let layered = ran.iter().position(|c| c == "sudo rpm-ostree install --idempotent greetd cage jetbrains-mono-fonts i2c-tools").unwrap_or_else(|| panic!("{ran:#?}"));
    let setup = ran.iter().position(|c| c.ends_with(" setup --autostart")).unwrap();
    let helper = ran.iter().position(|c| c.contains(ADMIN_EXE)).unwrap();
    assert!(setup < layered && helper < layered, "the reboot-free steps run first\n{ran:#?}");
    assert!(!ran.iter().any(|c| c.contains("dnf install") || c.contains("greeter use mandara")), "{ran:#?}");
    let text = host.text();
    assert!(text.contains("Restart your computer to start using the new packages"), "{text}");
    assert!(text.contains("Mandara Login's packages arrive with the next boot: greetd cage. After restarting, switch to it in Studio → Login & Lock Screens → Login → Login manager"), "{text}");
    assert!(f.paths_binary_exists());
}

impl Fixture {
    fn paths_binary_exists(&self) -> bool {
        self.home().join(".local/bin/mandara").is_file()
    }
}

/// Nothing missing: nothing is layered, nothing is asked.
#[test]
fn a_complete_image_layers_nothing() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "sudo", "kwin_wayland", "greetd", "cage"];
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &[]);
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), dry(InstallArgs::default())).unwrap();
    let text = host.text();
    assert!(text.contains("Every system package Mandara needs is already part of this system."), "{text}");
    assert!(!text.contains("rpm-ostree install") && !text.contains("Add "), "{text}");
    assert!(text.contains("would run: sudo ") && text.contains("greeter use mandara --apply"), "greetd is there: the usual switch\n{text}");
}

/// A second run before the reboot: what the next boot already brings is
/// neither layered nor asked again.
#[test]
fn packages_waiting_for_the_reboot_are_not_requested_again() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "sudo", "kwin_wayland"];
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &["greetd", "cage"]);
    host.stdout.insert(OstreeStatus::argv().join(" "), STATUS_PENDING.into());
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { yes: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(text.contains("Already waiting for the next boot: greetd cage"), "{text}");
    assert!(!host.ran().iter().any(|c| c.contains("rpm-ostree install")), "{:#?}", host.ran());
    assert!(text.contains("Restart your computer"), "{text}");
    assert!(text.contains("Mandara Login's packages arrive with the next boot"), "{text}");
}

/// Silverblue's GNOME can't run Mandara: a compositor joins the next image,
/// and one that waits there already counts.
#[test]
fn an_image_without_a_compositor_gets_one_for_the_next_boot() {
    let programs = ["rpm-ostree", "rpm", "sudo"];
    let facts = |f: &Fixture| Facts { running: None, desktop: "GNOME".into(), ..f.image_facts(BAZZITE, ImageSystem::RpmOstree) };
    // Nobody to ask: it stops, with the tool this system uses.
    let f = Fixture::new();
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &[]);
    host.stdout.insert(OstreeStatus::argv().join(" "), STATUS_BOOTED.into());
    run(&mut host, &FakeProbe::default(), facts(&f), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap_err();
    assert!(host.text().contains("run the same command again: sudo rpm-ostree install --idempotent niri"), "{}", host.text());
    nothing_changed(&f, &host);
    // Picked: part of the one transaction.
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &[]);
    host.stdout.insert(OstreeStatus::argv().join(" "), STATUS_BOOTED.into());
    host.choice = Some(1);
    run(&mut host, &FakeProbe::default(), facts(&f), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.ran().iter().any(|c| c.starts_with("sudo rpm-ostree install") && c.contains(" niri")), "{:#?}", host.ran());
    assert!(host.text().contains("Log out and choose Niri on your login screen."), "{}", host.text());
    // Added by hand, before the restart.
    let f = Fixture::new();
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &[]);
    host.stdout.insert(OstreeStatus::argv().join(" "), STATUS_PENDING.replace("greetd", "niri"));
    run(&mut host, &FakeProbe::default(), facts(&f), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    assert!(host.ran().iter().any(|c| c.contains("setup --compositor niri")), "{:#?}", host.ran());
    // SteamOS takes no packages.
    let f = Fixture::new();
    let mut host = image_host(ImageSystem::SteamOs, Family::Arch, &["pacman", "sudo"], &[]);
    let steam = Facts { running: None, desktop: String::new(), ..f.image_facts(STEAMOS, ImageSystem::SteamOs) };
    run(&mut host, &FakeProbe::default(), steam, InstallArgs { compositor: Some("niri".into()), ..Default::default() }).unwrap_err();
    assert!(host.text().contains("Niri isn't installed.") && !host.text().contains("pacman -S"), "{}", host.text());
    nothing_changed(&f, &host);
}

/// An optional package a repository lacks fails the whole transaction:
/// it is retried with the essential packages.
#[test]
fn a_failed_transaction_is_retried_without_the_optional_packages() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "sudo", "kwin_wayland"];
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &["greetd", "cage", "jetbrains-mono-fonts"]);
    host.failing.insert("sudo rpm-ostree install --idempotent greetd cage jetbrains-mono-fonts".into());
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { yes: true, ..Default::default() }).unwrap();
    assert!(host.ran().contains(&"sudo rpm-ostree install --idempotent greetd cage".to_string()), "{:#?}", host.ran());
    assert!(host.text().contains("Trying again without the optional packages: jetbrains-mono-fonts"));
    assert!(host.text().contains("Restart your computer"));
    // Both fail: the command to run later, and the install still succeeds.
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &["greetd", "cage", "jetbrains-mono-fonts"]);
    host.failing.insert("sudo rpm-ostree install --idempotent greetd cage jetbrains-mono-fonts".into());
    host.failing.insert("sudo rpm-ostree install --idempotent greetd cage".into());
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { yes: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("rpm-ostree couldn't add the packages. Add them later with: sudo rpm-ostree install --idempotent greetd cage jetbrains-mono-fonts"), "{}", host.text());
    assert!(!host.text().contains("Restart your computer"));
}

/// Declined: nothing is layered, and the command is shown.
#[test]
fn declining_layering_adds_nothing() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "sudo", "kwin_wayland"];
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &["i2c-tools"]);
    host.answers = Some(false);
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { no_greeter: true, ..Default::default() }).unwrap();
    assert!(!host.ran().iter().any(|c| c.contains("rpm-ostree install")));
    assert!(host.text().contains("No packages were added. Add them later with: sudo rpm-ostree install --idempotent i2c-tools"), "{}", host.text());
}

/// openSUSE Aeon: transactional-update, with openSUSE's package names.
#[test]
fn aeon_uses_transactional_update() {
    let f = Fixture::new();
    let programs = ["transactional-update", "rpm", "sudo", "niri"];
    let mut host = image_host(ImageSystem::Transactional, Family::Suse, &programs, &["greetd", "cage", "xdg-desktop-portal-gnome"]);
    let facts = f.image_facts(AEON, ImageSystem::Transactional);
    assert_eq!(facts.family, Family::Suse);
    run(&mut host, &FakeProbe::default(), facts, dry(InstallArgs::default())).unwrap();
    let text = host.text();
    assert!(text.contains("would run: sudo transactional-update --non-interactive pkg install --no-recommends greetd cage xdg-desktop-portal-gnome\n"), "{text}");
    assert!(!text.contains("zypper"), "{text}");
    assert!(!text.contains("rpm-ostree status"), "{text}");
}

/// Vanilla OS: abroot records the packages, then builds the other root
/// once. Its /usr/local is /var/usrlocal, shared by both roots, so the admin
/// helper is installed, and greetd + cage come with the build.
#[test]
fn vanilla_adds_with_abroot_then_applies_once() {
    let f = Fixture::new();
    let programs = ["abroot", "dpkg-query", "sudo", "kwin_wayland"];
    let mut host = image_host(ImageSystem::Abroot, Family::Debian, &programs, &["fonts-inter", "i2c-tools", "libvulkan1", "greetd", "cage"]);
    // abroot checks each package against the repositories as it records it.
    host.failing.insert("sudo abroot pkg add fonts-inter".into());
    let facts = f.image_facts(VANILLA, ImageSystem::Abroot);
    assert_eq!(facts.family, Family::Debian);
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    let essential = ran.iter().position(|c| c == "sudo abroot pkg add libvulkan1 greetd cage").unwrap_or_else(|| panic!("{ran:#?}"));
    let optional = ran.iter().position(|c| c == "sudo abroot pkg add i2c-tools").unwrap();
    let apply = ran.iter().position(|c| c == "sudo abroot pkg apply").unwrap();
    assert!(essential < optional && optional < apply && ran.iter().filter(|c| c.contains("abroot pkg apply")).count() == 1, "{ran:#?}");
    assert!(ran.iter().any(|c| c.contains(ADMIN_EXE)), "{ran:#?}");
    assert!(!ran.iter().any(|c| c.contains("apt-get") || c.contains("greeter use")), "{ran:#?}");
    let text = host.text();
    assert!(text.contains("skipped fonts-inter (not available)"), "{text}");
    assert!(text.contains("Restart your computer") && text.contains("Mandara Login's packages arrive with the next boot"), "{text}");
}

/// SteamOS: nothing goes into the read-only image; the home-folder parts
/// install, and what's missing is explained.
#[test]
fn steamos_installs_into_the_home_folder_only() {
    let f = Fixture::new();
    let programs = ["pacman", "sudo", "steamos-readonly", "kwin_wayland"];
    let mut host = image_host(ImageSystem::SteamOs, Family::Arch, &programs, &["inter-font", "power-profiles-daemon"]);
    let facts = f.image_facts(STEAMOS, ImageSystem::SteamOs);
    assert_eq!(facts.family, Family::Arch);
    run(&mut host, &FakeProbe::default(), facts, InstallArgs { yes: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(!ran.iter().any(|c| c.contains("pacman -S") || c.contains("steamos-readonly") || c.contains(ADMIN_EXE) || c.contains("greeter use")), "{ran:#?}");
    let text = host.text();
    assert!(text.contains("SteamOS keeps its system image read-only") && text.contains("Not available here: inter-font power-profiles-daemon"), "{text}");
    assert!(text.contains("SteamOS replaces its system files with every update"), "{text}");
    assert!(f.paths_binary_exists(), "the home-folder parts are installed");
}

/// A source build runs before any reboot: it needs its tools in the image.
#[test]
fn source_builds_on_an_image_need_tools_in_the_image() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "sudo", "kwin_wayland"];
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &["gcc", "cmake"]);
    let err = run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { from_source: true, yes: true, ..Default::default() }).unwrap_err();
    assert!(err.contains("(gcc cmake)") && err.contains("toolbox"), "{err}");
}

/// Fedora Atomic keeps the i2c group in /usr/lib/group: its line is copied
/// into /etc/group (same gid) before `usermod`, never a second group.
#[test]
fn atomic_groups_are_copied_into_etc_group() {
    let f = Fixture::new();
    let root = f.root();
    std::fs::create_dir_all(root.join("sys/class/drm/card1-DP-1")).unwrap();
    std::fs::create_dir_all(root.join("dev")).unwrap();
    std::fs::create_dir_all(root.join("usr/lib")).unwrap();
    std::fs::write(root.join("etc/group"), "wheel:x:10:u\nu:x:1000:\n").unwrap();
    std::fs::write(root.join("usr/lib/group"), "root:x:0:\ni2c:x:976:\n").unwrap();
    std::fs::write(root.join("etc/passwd"), "u:x:1000:1000::/var/home/u:/bin/bash\n").unwrap();
    let mut host = FakeHost::with(&["rpm-ostree", "sudo"]);
    host.answers = Some(true);
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { no_deps: true, no_greeter: true, ..Default::default() }).unwrap();
    let ran = host.ran();
    assert!(!ran.iter().any(|c| c.contains("groupadd")), "{ran:#?}");
    let copy = host.ran.iter().find(|c| c.argv.ends_with(&["tee".into(), "-a".into(), "/etc/group".into()])).unwrap_or_else(|| panic!("{ran:#?}"));
    assert_eq!(copy.stdin.as_deref(), Some(&b"i2c:x:976:\n"[..]));
    assert!(ran.contains(&"sudo usermod -aG i2c u".to_string()));
}

/// abroot asks you to accept its terms on first use: its first call keeps
/// the terminal even when every package is optional.
#[test]
fn abroots_first_call_keeps_the_terminal() {
    let f = Fixture::new();
    let programs = ["abroot", "dpkg-query", "sudo", "kwin_wayland", "greetd", "cage"];
    let mut host = image_host(ImageSystem::Abroot, Family::Debian, &programs, &["fonts-inter", "i2c-tools"]);
    run(&mut host, &FakeProbe::default(), f.image_facts(VANILLA, ImageSystem::Abroot), InstallArgs { yes: true, no_greeter: true, ..Default::default() }).unwrap();
    let adds: Vec<&Cmd> = host.ran.iter().filter(|c| c.argv.iter().any(|a| a == "abroot")).collect();
    assert_eq!(adds.iter().map(|c| c.display()).collect::<Vec<_>>(), ["sudo abroot pkg add fonts-inter", "sudo abroot pkg add i2c-tools", "sudo abroot pkg apply"]);
    assert_eq!(adds[0].io, Io::Inherit);
    assert_eq!(adds[1].io, Io::Quiet);
}

/// SteamOS is told what it lacks, never that a tool will add it.
#[test]
fn steamos_is_never_promised_packages() {
    let f = Fixture::new();
    let mut host = image_host(ImageSystem::SteamOs, Family::Arch, &["pacman", "sudo", "kwin_wayland"], &["inter-font"]);
    run(&mut host, &FakeProbe::default(), f.image_facts(STEAMOS, ImageSystem::SteamOs), dry(InstallArgs::default())).unwrap();
    let text = host.text();
    assert!(!text.contains("is image-based: Mandara goes into your home folder") && !text.contains("steamos-update"), "{text}");
    assert!(text.contains("Not available here: inter-font"), "{text}");
}

/// The closing line names only the login packages the image lacked:
/// Bazzite ships cage, so greetd alone arrives with the next boot.
#[test]
fn the_closing_line_names_only_the_missing_login_packages() {
    let f = Fixture::new();
    let programs = ["rpm-ostree", "rpm", "sudo", "kwin_wayland", "cage"];
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &programs, &["greetd"]);
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { yes: true, ..Default::default() }).unwrap();
    let text = host.text();
    assert!(host.ran().contains(&"sudo rpm-ostree install --idempotent greetd".to_string()), "{:#?}", host.ran());
    assert!(text.contains("Mandara Login's packages arrive with the next boot: greetd. After restarting"), "{text}");
    assert!(!text.contains("cage"), "cage is part of the image\n{text}");
    // Both missing: both named.
    let mut host = image_host(ImageSystem::RpmOstree, Family::Fedora, &["rpm-ostree", "rpm", "sudo", "kwin_wayland"], &["greetd", "cage"]);
    run(&mut host, &FakeProbe::default(), f.image_facts(BAZZITE, ImageSystem::RpmOstree), InstallArgs { yes: true, ..Default::default() }).unwrap();
    assert!(host.text().contains("Mandara Login's packages arrive with the next boot: greetd cage."), "{}", host.text());
}
