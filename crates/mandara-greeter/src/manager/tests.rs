//! Detection, planning, switching and restore against fixture trees (never
//! the real system: every test uses its own temporary root and a recording
//! command runner).

use super::*;

/// A fixture filesystem root.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture { dir: tempfile::tempdir().unwrap() }
    }

    fn root(&self) -> SysRoot {
        SysRoot::at(self.dir.path())
    }

    fn file(&self, abs: &str, text: &str) -> &Fixture {
        let p = self.root().path(abs);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        self
    }

    fn read(&self, abs: &str) -> Option<String> {
        std::fs::read_to_string(self.root().path(abs)).ok()
    }

    fn bins(&self, names: &[&str]) -> &Fixture {
        for n in names {
            self.file(&format!("/usr/bin/{n}"), "#!/bin/sh\n");
        }
        self
    }

    fn units(&self, units: &[&str]) -> &Fixture {
        for u in units {
            self.file(&format!("/usr/lib/systemd/system/{u}"), "[Unit]\n");
        }
        self
    }

    fn dm(&self, unit: &str) -> &Fixture {
        let link = self.root().path(DISPLAY_MANAGER_LINK);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("/usr/lib/systemd/system/{unit}"), link).unwrap();
        self
    }

    fn distro(&self, id: &str) -> &Fixture {
        self.file("/etc/os-release", &format!("NAME=\"Test\"\nID={id}\n"))
    }

    fn greetd(&self, text: &str) -> &Fixture {
        self.file(GREETD_CONFIG, text)
    }
}

/// Records commands; fails the one equal to `fail_on`.
#[derive(Default)]
struct Recorder {
    log: Vec<String>,
    fail_on: Option<String>,
}

impl Runner for Recorder {
    fn run(&mut self, argv: &[String]) -> Result<(), String> {
        let line = argv.join(" ");
        self.log.push(line.clone());
        if self.fail_on.as_deref() == Some(line.as_str()) { Err(format!("`{line}` failed")) } else { Ok(()) }
    }
}

const SDDM_CONFIG: &str = "# my greetd config\n[terminal]\n# keep vt 2\nvt = 2\n\n[default_session]\ncommand = \"agreety --cmd /bin/sh\"\nuser = \"_greetd\"\n\n[initial_session]\ncommand = \"sway\"\nuser = \"me\"\n";

/// The root-owned copy greetd runs (fixture binaries are never root-owned).
fn copy() -> &'static Path {
    Path::new(INSTALLED_EXE)
}

fn mandara_command() -> String {
    Kiosk::Cage.command(copy())
}

fn exe(f: &Fixture) -> PathBuf {
    let p = f.dir.path().join("build/mandara");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, b"\x7fELF test binary").unwrap();
    p
}

// ── Detection ────────────────────────────────────────────────────────────

#[test]
fn detects_each_display_manager() {
    for (unit, id) in [("sddm.service", "sddm"), ("plasmalogin.service", "plasmalogin"), ("gdm.service", "gdm"), ("gdm3.service", "gdm"), ("lightdm.service", "lightdm"), ("ly.service", "ly"), ("lxdm.service", "lxdm")] {
        let f = Fixture::new();
        f.units(&[unit]).dm(unit);
        let d = detect(&f.root());
        assert_eq!(d.display_manager.as_deref(), Some(unit.trim_end_matches(".service")));
        assert_eq!(d.active, Some(id), "{unit}");
        assert!(d.option(id).unwrap().available(), "{unit} unit is installed");
    }
}

#[test]
fn detects_each_greetd_greeter() {
    let cases = [
        (mandara_command(), Some(MANDARA)),
        ("niri -c /etc/mandara/greeter-niri.kdl".to_string(), Some(MANDARA)),
        ("tuigreet --time --cmd sway".to_string(), Some("tuigreet")),
        ("cage -s -- /usr/bin/regreet".to_string(), Some("regreet")),
        ("cage -s -- gtkgreet -l".to_string(), Some("gtkgreet")),
        ("sway -c /etc/nwg-hello/sway-config; nwg-hello".to_string(), Some("nwg-hello")),
        ("wayfire --config /etc/qtgreet/wayfire.ini -- qtgreet".to_string(), Some("qtgreet")),
        ("agreety --cmd /bin/sh".to_string(), Some("agreety")),
        ("my-own-greeter --fancy".to_string(), None),
    ];
    for (command, want) in cases {
        let f = Fixture::new();
        f.units(&["greetd.service"]).dm("greetd.service").greetd(&format!("[default_session]\ncommand = {}\nuser = \"greeter\"\n", toml_string(&command)));
        let d = detect(&f.root());
        assert_eq!(d.display_manager.as_deref(), Some("greetd"));
        assert_eq!(d.active, want, "{command}");
        assert_eq!(d.greetd.user.as_deref(), Some("greeter"));
    }
    let f = Fixture::new();
    f.units(&["greetd.service"]).dm("greetd.service").greetd("[default_session]\ncommand = \"x\"\n");
    assert_eq!(detect(&f.root()).active_label(), "greetd · custom greeter");
}

/// The command nix/nixos-module.nix gives greetd.
const NIX_COMMAND: &str = "/nix/store/a-cage-0.3.1/bin/cage -s -m last -- /nix/store/b-coreutils-9.8/bin/env XDG_DATA_DIRS=/nix/store/c-desktops/share:/run/current-system/sw/share /nix/store/d-mandara-0.68.0/bin/mandara greeter";

/// NixOS: greetd starts with a file in the Nix store, and nothing is in a
/// standard folder.
fn nixos(command: &str) -> Fixture {
    let f = Fixture::new();
    f.distro("nixos").file("/etc/systemd/system/greetd.service", "[Unit]\n[Service]\nExecStart=/nix/store/e-greetd-0.10.3/bin/greetd --config /nix/store/f-greetd.toml\nType=idle\n");
    f.file("/nix/store/f-greetd.toml", &format!("[default_session]\ncommand = {}\nuser = \"greeter\"\n[terminal]\nvt = 1\n", toml_string(command)));
    for program in ["a-cage-0.3.1/bin/cage", "d-mandara-0.68.0/bin/mandara", "g-tuigreet/bin/tuigreet"] {
        f.file(&format!("/nix/store/{program}"), "");
    }
    f.dm("greetd.service");
    f
}

/// Issue #494: Studio called Mandara Login on NixOS a custom greeter without
/// Cage.
#[test]
fn mandara_login_on_nixos_is_active_and_available() {
    let f = nixos(NIX_COMMAND);
    let d = detect(&f.root());
    assert_eq!((d.active, d.greetd.path.as_str(), d.greetd.user.as_deref()), (Some(MANDARA), "/nix/store/f-greetd.toml", Some("greeter")));
    assert_eq!(d.active_label(), "greetd · Mandara Login");
    assert!(d.option(MANDARA).unwrap().available(), "{:?}", d.option(MANDARA));
    // Cage there is that command's own: other greeters still lack theirs.
    assert!(!d.option("regreet").unwrap().available());
    // Nothing to change, to refresh, or that a switch could change.
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.already_active && plan.errors.is_empty() && plan.writes.is_empty() && plan.commands.is_empty() && !plan.install_mandara && plan.console.is_none());
    assert!(!crate::install_probe::outdated_in(&f.root(), &exe(&f), &|_, _| false));
    for other in ["tuigreet", "sddm"] {
        let plan = SwitchPlan::build(&f.root(), other, Kiosk::Cage, exe(&f)).unwrap();
        assert!(plan.writes.is_empty() && plan.commands.is_empty() && plan.errors[0].contains("programs.mandara.greeter"), "{:?}", plan.errors);
    }
    assert!(describe_list(&d).contains("NixOS chooses the login screen"));
    let tui = detect(&nixos("/nix/store/g-tuigreet/bin/tuigreet --time").root());
    assert!(tui.active == Some("tuigreet") && tui.option("tuigreet").unwrap().available());
}

#[test]
fn greetd_settings_are_the_ones_its_service_names() {
    let unit = "/usr/lib/systemd/system/greetd.service";
    for (start, want) in [
        ("ExecStart=greetd", GREETD_CONFIG),
        ("ExecStart=/usr/bin/greetd -c /etc/greetd/own.toml", "/etc/greetd/own.toml"),
        ("ExecStart = /usr/bin/greetd --config=/etc/greetd/own.toml", "/etc/greetd/own.toml"),
        ("ExecStart=/usr/bin/greetd \\\n  --config '/etc/my greetd.toml'", "/etc/my greetd.toml"),
        ("ExecStart=/usr/bin/greetd --config %E/own.toml", GREETD_CONFIG),
        ("ExecStartPre=/bin/x --config /a\nExecStart=greetd", GREETD_CONFIG),
    ] {
        let f = Fixture::new();
        f.file(unit, &format!("[Service]\n{start}\n"));
        assert_eq!(greetd_config_path(&f.root()), want, "{start}");
    }
    // A drop-in's start line replaces the unit's.
    let f = Fixture::new();
    f.file(unit, "[Service]\nExecStart=greetd\n").file("/etc/systemd/system/greetd.service.d/own.conf", "[Service]\nExecStart=\nExecStart=greetd --config /etc/own.toml\n");
    assert_eq!(greetd_config_path(&f.root()), "/etc/own.toml");
    // Outside NixOS only greetd's greeters are chosen in that file.
    f.units(&["sddm.service"]).dm("greetd.service").file("/etc/own.toml", "[default_session]\ncommand = \"tuigreet\"\n").bins(&["cage", "tuigreet"]);
    let plan = |id| SwitchPlan::build(&f.root(), id, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan(MANDARA).errors[0].contains("/etc/own.toml") && plan(MANDARA).writes.is_empty());
    assert!(plan("sddm").errors.is_empty() && !plan("sddm").commands.is_empty());
    assert!(plan("tuigreet").already_active);
}

#[test]
fn detects_nothing_enabled_and_broken_config() {
    let f = Fixture::new();
    let d = detect(&f.root());
    assert_eq!(d.display_manager, None);
    assert_eq!(d.active, None);
    assert_eq!(d.active_label(), "none");
    f.greetd("[default_session\ncommand = ");
    assert!(detect(&f.root()).greetd.error.is_some());
}

#[test]
fn availability_names_missing_pieces_and_packages() {
    let f = Fixture::new();
    f.distro("cachyos").bins(&["tuigreet"]);
    let d = detect(&f.root());
    let mandara = d.option(MANDARA).unwrap();
    let whats: Vec<&str> = mandara.missing.iter().map(|m| m.what.as_str()).collect();
    assert_eq!(whats, ["greetd", "cage"]);
    assert_eq!(d.option("tuigreet").unwrap().missing.iter().map(|m| m.what.as_str()).collect::<Vec<_>>(), ["greetd"]);
    let regreet = d.option("regreet").unwrap();
    assert!(regreet.missing.iter().any(|m| m.what == "regreet" && m.package == "greetd-regreet"));
    assert!(regreet.missing.iter().any(|m| m.what == "cage"));
    assert_eq!(d.option("sddm").unwrap().missing[0].what, "sddm.service");
    assert!(mandara.missing[0].describe().contains("install it first (package greetd)"));

    // Debian names; greetd found through its unit, cage on PATH dirs.
    let f = Fixture::new();
    f.distro("ubuntu").units(&["greetd.service"]).file("/usr/sbin/cage", "");
    let d = detect(&f.root());
    assert!(d.option(MANDARA).unwrap().available());
    assert_eq!(d.option("gdm").unwrap().missing[0].package, "gdm3");
    assert_eq!(d.option("tuigreet").unwrap().missing[0].package, "tuigreet");
    assert_eq!(d.options.first().map(|o| o.id), Some(MANDARA), "Mandara Login is listed first");
    assert!(describe_list(&d).contains("recommended · default"));
}

#[test]
fn finds_managers_by_alias() {
    assert_eq!(find("Mandara-Login").map(|m| m.id), Some(MANDARA));
    assert_eq!(find("gdm3").map(|m| m.id), Some("gdm"));
    assert!(find("xdm-but-not").is_none());
    let f = Fixture::new();
    assert!(SwitchPlan::build(&f.root(), "nope", Kiosk::Cage, exe(&f)).unwrap_err().contains("unknown login manager"));
}

// ── greetd config rewrite ────────────────────────────────────────────────

#[test]
fn rewrites_only_the_command_line() {
    let out = set_default_session_command(Some(SDDM_CONFIG), "tuigreet --time", "greeter");
    assert_eq!(out, SDDM_CONFIG.replace("command = \"agreety --cmd /bin/sh\"", "command = \"tuigreet --time\""));
    validate_greetd_rewrite(Some(SDDM_CONFIG), &out, "tuigreet --time").unwrap();
    // `initial_session.command` is a different table: untouched.
    assert!(out.contains("command = \"sway\""));
}

#[test]
fn inserts_command_or_table_when_missing() {
    let no_cmd = "[terminal]\nvt = 1\n[default_session]\nuser = \"greeter\"\n";
    let out = set_default_session_command(Some(no_cmd), "regreet", "x");
    assert_eq!(out, "[terminal]\nvt = 1\n[default_session]\ncommand = \"regreet\"\nuser = \"greeter\"\n");
    validate_greetd_rewrite(Some(no_cmd), &out, "regreet").unwrap();

    let no_table = "[terminal]\nvt = 3\n";
    let out = set_default_session_command(Some(no_table), "regreet", "_greetd");
    let t: toml::Table = toml::from_str(&out).unwrap();
    assert_eq!(t["terminal"]["vt"].as_integer(), Some(3));
    assert_eq!(t["default_session"]["user"].as_str(), Some("_greetd"));
    validate_greetd_rewrite(Some(no_table), &out, "regreet").unwrap();

    let fresh = set_default_session_command(None, &mandara_command(), DEFAULT_GREETER_USER);
    let t: toml::Table = toml::from_str(&fresh).unwrap();
    assert_eq!(t["terminal"]["vt"].as_integer(), Some(FRESH_CONFIG_VT));
    assert_eq!(t["default_session"]["command"].as_str(), Some(mandara_command().as_str()));
    validate_greetd_rewrite(None, &fresh, &mandara_command()).unwrap();
}

#[test]
fn handles_multiline_command_and_rejects_bad_rewrites() {
    let multi = "[default_session]\ncommand = \"\"\"\nagreety\n--cmd sh\"\"\"\nuser = \"greeter\"\n";
    let out = set_default_session_command(Some(multi), "tuigreet", "greeter");
    assert_eq!(out, "[default_session]\ncommand = \"tuigreet\"\nuser = \"greeter\"\n");
    validate_greetd_rewrite(Some(multi), &out, "tuigreet").unwrap();
    // A rewrite that changed another value is refused.
    assert!(validate_greetd_rewrite(Some(SDDM_CONFIG), &SDDM_CONFIG.replace("vt = 2", "vt = 4").replace("agreety --cmd /bin/sh", "x"), "x").is_err());
}

// ── Plans ────────────────────────────────────────────────────────────────

fn arch_with_sddm() -> Fixture {
    let f = Fixture::new();
    f.distro("arch").units(&["sddm.service", "greetd.service"]).bins(&["greetd", "cage", "tuigreet"]).dm("sddm.service").greetd(SDDM_CONFIG);
    f
}

#[test]
fn plans_mandara_from_another_display_manager() {
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.errors.is_empty(), "{:?}", plan.errors);
    assert!(plan.install_mandara);
    assert_eq!(plan.greeter_user, "_greetd", "the configured greeter user is kept");
    assert_eq!(plan.writes.len(), 1);
    assert_eq!(plan.writes[0].contents, SDDM_CONFIG.replace("agreety --cmd /bin/sh", &mandara_command()));
    assert_eq!(plan.commands, vec![systemctl("disable", "sddm.service"), systemctl("enable", GREETD_UNIT)]);
    let text = plan.describe();
    for want in ["Now:    SDDM", "Target: Mandara Login", "- command = \"agreety --cmd /bin/sh\"", "systemctl disable sddm.service", "restore latest --apply", "next boot"] {
        assert!(text.contains(want), "plan lacks {want:?}:\n{text}");
    }
}

#[test]
fn plans_mandara_from_plasma_login_and_restores_its_unit() {
    let f = arch_with_sddm();
    f.units(&["plasmalogin.service"]).dm("plasmalogin.service");
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.errors.is_empty(), "{:?}", plan.errors);
    assert!(!plan.describe().contains("isn't a login manager Mandara knows"));
    assert_eq!(plan.detection.active_label(), "Plasma Login Manager");
    assert_eq!(plan.commands, vec![systemctl("disable", "plasmalogin.service"), systemctl("enable", GREETD_UNIT)]);
    plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    assert_eq!(restore.commands, vec![systemctl("disable", GREETD_UNIT), systemctl("enable", "plasmalogin.service")]);
    for family in [Family::Arch, Family::Debian, Family::Fedora] {
        let missing = missing_for(&Fixture::new().root(), find("plasmalogin").unwrap(), Kiosk::Cage, family);
        assert_eq!(packages_for(&missing), ["plasma-login-manager"]);
    }
}

#[test]
fn plans_greeter_change_within_greetd() {
    let f = arch_with_sddm();
    f.dm("greetd.service");
    let plan = SwitchPlan::build(&f.root(), "tuigreet", Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.commands.is_empty(), "greetd stays enabled");
    assert!(!plan.install_mandara);
    assert!(plan.writes[0].contents.contains("command = \"tuigreet --time --remember --remember-session\""));
    // Mandara with a niri kiosk also writes the niri config.
    f.bins(&["niri"]);
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Niri, exe(&f)).unwrap();
    assert_eq!(plan.writes.iter().map(|w| w.path.as_str()).collect::<Vec<_>>(), [GREETD_CONFIG, "/etc/mandara/greeter-niri.kdl"]);
}

/// An update's refresh (`--refresh-only`) checks at the last moment that
/// Mandara Login still is the login screen, never switches login managers,
/// keeps the login compositor's own config and reloads systemd for the
/// drop-in.
#[test]
fn a_refresh_only_switch_never_switches_and_keeps_the_kiosk_config() {
    // SDDM was chosen after the update looked: nothing changes.
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().refresh_only(&f.root());
    assert!(plan.commands.is_empty() && plan.undo.is_empty());
    let mut rec = Recorder::default();
    assert!(matches!(plan.perform_outcome(&f.root(), true, &mut rec), Ok(Applied::Skipped(_))));
    assert!(rec.log.is_empty(), "{:?}", rec.log);
    assert_eq!(f.root().read(GREETD_CONFIG).as_deref(), Some(SDDM_CONFIG));
    assert!(backups(&f.root()).is_empty());
    assert!(f.root().read(crate::console_unit::DROPIN).is_none());
    // Planned while Mandara Login was active, switched away before it ran.
    f.dm("greetd.service").greetd(&format!("[default_session]\ncommand = {}\n", toml_string(&mandara_command())));
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().refresh_only(&f.root());
    f.dm("sddm.service");
    assert!(plan.perform(&f.root(), true, &mut Recorder::default()).unwrap().contains("nothing changed"));
    assert!(f.root().read(crate::console_unit::DROPIN).is_none(), "no drop-in for another login screen");
    // Mandara Login moving to a Niri kiosk: greetd's command is refreshed,
    // a niri config the person edited stays.
    f.dm("greetd.service").bins(&["niri"]);
    let kdl = f.root().path("/etc/mandara/greeter-niri.kdl");
    std::fs::create_dir_all(kdl.parent().unwrap()).unwrap();
    std::fs::write(&kdl, "// mine\n").unwrap();
    let full = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Niri, exe(&f)).unwrap();
    assert!(full.writes.iter().any(|w| w.path == "/etc/mandara/greeter-niri.kdl"), "a full switch writes it");
    let plan = full.refresh_only(&f.root());
    assert_eq!(plan.writes.iter().map(|w| w.path.as_str()).collect::<Vec<_>>(), [GREETD_CONFIG]);
    let mut rec = Recorder::default();
    plan.perform(&f.root(), true, &mut rec).unwrap();
    assert_eq!(std::fs::read_to_string(&kdl).unwrap(), "// mine\n");
    assert!(f.root().read(GREETD_CONFIG).unwrap().contains(&Kiosk::Niri.command(copy())));
    assert_eq!(rec.log, ["systemctl daemon-reload"], "no service switched; systemd reads the new drop-in");
    // Without a niri config yet, the refresh writes the default.
    std::fs::remove_file(&kdl).unwrap();
    f.greetd(&format!("[default_session]\ncommand = {}\n", toml_string(&mandara_command())));
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Niri, exe(&f)).unwrap().refresh_only(&f.root());
    assert_eq!(plan.writes.iter().map(|w| w.path.as_str()).collect::<Vec<_>>(), [GREETD_CONFIG, "/etc/mandara/greeter-niri.kdl"]);
}

/// The drop-in reaches systemd: a refresh that only writes it reloads.
#[test]
fn an_already_active_refresh_reloads_systemd_for_the_drop_in() {
    let f = arch_with_sddm();
    f.dm("greetd.service").greetd(&format!("[default_session]\ncommand = {}\n", toml_string(&mandara_command())));
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.already_active && plan.console.is_some());
    let mut rec = Recorder::default();
    plan.perform(&f.root(), true, &mut rec).unwrap();
    assert_eq!(rec.log, ["systemctl daemon-reload"]);
    // Without `--apply` nothing runs; on FreeBSD there is no drop-in.
    std::fs::remove_file(f.root().path(crate::console_unit::DROPIN)).unwrap();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    let mut rec = Recorder::default();
    plan.perform(&f.root(), false, &mut rec).unwrap();
    assert!(rec.log.is_empty());
    // The drop-in is now written but systemd never reloaded: the next
    // applied run reloads although there is nothing to write.
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.console.is_none() && !plan.install_mandara);
    let mut rec = Recorder::default();
    assert!(plan.perform(&f.root(), true, &mut rec).unwrap().contains("nothing changed"));
    assert_eq!(rec.log, ["systemctl daemon-reload"]);
    assert_eq!(crate::console_unit::reload_command(&f.root().as_freebsd()), None);
}

/// The up-to-date check reads no binary when the greetd command or the
/// console drop-in already says "outdated", and compares the copy only
/// while those are current.
#[test]
fn outdated_reads_the_binaries_only_when_command_and_drop_in_are_current() {
    use crate::install_probe::outdated_in;
    use std::cell::Cell;
    let f = arch_with_sddm();
    f.dm("greetd.service").greetd(&format!("[default_session]\ncommand = {}\n", toml_string(&mandara_command())));
    let reads = Cell::new(0);
    let same = |answer: bool| {
        let reads = &reads;
        move |_: &Path, _: &Path| {
            reads.set(reads.get() + 1);
            answer
        }
    };
    // Current command, but no drop-in yet: outdated without a byte read.
    assert!(outdated_in(&f.root(), &exe(&f), &same(true)));
    assert_eq!(reads.get(), 0);
    // Drop-in in place: only the copy decides.
    let change = crate::console_unit::plan(&f.root(), Some(copy())).expect("a drop-in to write");
    crate::console_unit::apply(&f.root(), &change).unwrap();
    assert!(!outdated_in(&f.root(), &exe(&f), &same(true)));
    assert!(outdated_in(&f.root(), &exe(&f), &same(false)));
    assert_eq!(reads.get(), 2);
    // An older greetd command: outdated, again without reading a binary.
    f.greetd("[default_session]\ncommand = \"cage -s -- /usr/local/lib/mandara/mandara-greeter greeter\"\n");
    assert!(outdated_in(&f.root(), &exe(&f), &same(true)));
    assert_eq!(reads.get(), 2);
}

/// A package's root-owned binary that greetd already runs (an image's own
/// greetd config) is current: the refresh writes only the console drop-in,
/// copies nothing (read-only `/usr/local` on image systems), and then
/// nothing is outdated.
#[test]
fn a_package_binary_greetd_runs_needs_no_copy() {
    use crate::install_probe::outdated_in;
    // Any binary root owns stands in for the package's (skipped elsewhere);
    // Niri's login config tells the command apart as Mandara Login's.
    let packaged = Path::new("/usr/bin/env");
    if !mandara_config::admin::trusted_root_file(packaged) {
        return;
    }
    let f = arch_with_sddm();
    f.bins(&["niri"]).dm("greetd.service").greetd(&format!("[default_session]\ncommand = {}\n", toml_string(&Kiosk::Niri.command(packaged))));
    let no_copy = |_: &Path, _: &Path| -> bool { panic!("there is no copy to compare") };
    assert!(outdated_in(&f.root(), packaged, &no_copy), "no drop-in yet");
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Niri, packaged.to_path_buf()).unwrap().refresh_only(&f.root());
    assert!(plan.already_active && !plan.install_mandara && plan.writes.is_empty());
    plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    assert!(!f.root().path(INSTALLED_EXE).exists());
    assert!(f.read(crate::console_unit::DROPIN).unwrap().contains("ExecStartPre=-/usr/bin/env greeter prepare-console"));
    assert!(!outdated_in(&f.root(), packaged, &no_copy));
}

#[test]
fn plans_display_manager_switch_and_noops() {
    let f = arch_with_sddm();
    f.dm("greetd.service");
    let plan = SwitchPlan::build(&f.root(), "sddm", Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.writes.is_empty());
    assert_eq!(plan.commands, vec![systemctl("disable", GREETD_UNIT), systemctl("enable", "sddm.service")]);
    // Already active: nothing to do.
    f.dm("sddm.service");
    let plan = SwitchPlan::build(&f.root(), "sddm", Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.already_active && plan.commands.is_empty());
    f.dm("greetd.service").greetd(&format!("[default_session]\ncommand = {}\n", toml_string(&mandara_command())));
    // Active, but the installed copy is missing / outdated: refresh only.
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.already_active && plan.writes.is_empty() && plan.commands.is_empty() && plan.install_mandara);
    assert!(plan.describe().contains(OUTDATED));
    let mut rec = Recorder::default();
    assert!(plan.perform(&f.root(), true, &mut rec).unwrap().contains("refreshed"));
    assert_eq!(rec.log, ["systemctl daemon-reload"], "only systemd reads the drop-in");
    assert!(backups(&f.root()).is_empty());
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.already_active && !plan.install_mandara, "up to date now");
    assert!(plan.perform(&f.root(), true, &mut Recorder::default()).unwrap().contains("nothing changed"));
    // No display manager at all: just enable.
    let f = arch_with_sddm();
    std::fs::remove_file(f.root().path(DISPLAY_MANAGER_LINK)).unwrap();
    let plan = SwitchPlan::build(&f.root(), "sddm", Kiosk::Cage, exe(&f)).unwrap();
    assert_eq!(plan.commands, vec![systemctl("enable", "sddm.service")]);
}

#[test]
fn validation_refuses_missing_pieces_and_broken_config() {
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), "gdm", Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.errors.iter().any(|e| e.contains("gdm.service")));
    let err = plan.perform(&f.root(), true, &mut Recorder::default()).unwrap_err();
    assert!(err.contains("nothing was changed"));
    f.greetd("[default_session\nbroken");
    let plan = SwitchPlan::build(&f.root(), "tuigreet", Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.errors.iter().any(|e| e.contains("doesn't parse")));
    let mut rec = Recorder::default();
    assert!(plan.perform(&f.root(), true, &mut rec).is_err());
    assert!(rec.log.is_empty());
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some("[default_session\nbroken"), "a broken config is never touched");
}

#[test]
fn refuses_without_root() {
    if crate::install::is_root() {
        return;
    }
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), "tuigreet", Kiosk::Cage, exe(&f)).unwrap();
    let mut rec = Recorder::default();
    assert!(plan.execute(&f.root(), true, &mut rec).unwrap_err().contains("not running as root"));
    assert!(rec.log.is_empty());
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some(SDDM_CONFIG));
    assert!(backups(&f.root()).is_empty());
}

// ── Apply, rollback, restore (fixture root, recording runner) ────────────

#[test]
fn switch_then_restore_latest() {
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    let mut rec = Recorder::default();
    let out = plan.perform(&f.root(), true, &mut rec).unwrap();
    assert!(out.contains("restore 2"), "{out}");
    assert_eq!(rec.log, ["systemctl disable sddm.service", "systemctl enable greetd.service", "systemctl daemon-reload"]);
    assert!(f.read(GREETD_CONFIG).unwrap().contains(&mandara_command()));
    assert!(f.root().path(INSTALLED_EXE).is_file());
    assert!(f.root().path(crate::config::SYSTEM_CONFIG).is_file());
    let ids = backups(&f.root());
    assert_eq!(ids.len(), 1);

    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    assert!(restore.manifest.units_switched);
    assert_eq!(restore.commands, vec![systemctl("disable", GREETD_UNIT), systemctl("enable", "sddm.service")]);
    assert!(restore.describe().contains(&format!("restore  {GREETD_CONFIG}")));
    let mut rec = Recorder::default();
    restore.perform(&f.root(), true, &mut rec).unwrap();
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some(SDDM_CONFIG));
    // The backup removed the drop-in the switch added: systemd reloads.
    assert!(f.root().read(crate::console_unit::DROPIN).is_none());
    assert_eq!(rec.log, ["systemctl disable greetd.service", "systemctl enable sddm.service", "systemctl daemon-reload"]);
    assert!(RestorePlan::build(&f.root(), "1999").unwrap_err().contains(&ids[0]));
}

/// The previous login manager comes back even when the console drop-in's
/// reload fails; that is reported after.
#[test]
fn restore_switches_back_before_tidying_the_drop_in() {
    let f = arch_with_sddm();
    SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    let mut rec = Recorder { fail_on: Some("systemctl daemon-reload".into()), ..Recorder::default() };
    let err = restore.perform(&f.root(), true, &mut rec).unwrap_err();
    assert_eq!(rec.log, ["systemctl disable greetd.service", "systemctl enable sddm.service", "systemctl daemon-reload"]);
    assert!(err.contains("display manager switched back") && err.contains("Restored, but"), "{err}");
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some(SDDM_CONFIG));
}

/// Only the Mandara program running `greeter`, or a compositor given
/// Mandara's login config, is Mandara Login; a Mandara path elsewhere in
/// another greeter's command is not.
#[test]
fn mandara_login_is_told_by_its_program() {
    for command in [
        mandara_command(),
        Kiosk::Niri.command(copy()),
        Kiosk::Hyprland.command(copy()),
        "cage -s -- /usr/local/lib/mandara/mandara-greeter greeter".to_string(),
        "cage -s -m last -- /usr/local/lib/mandara/mandara-greeter greeter".to_string(),
        "niri -c /etc/mandara/greeter-niri.kdl".to_string(),
        "niri --session -c /etc/mandara/greeter-niri.kdl".to_string(),
        "niri --session --config=/etc/mandara/greeter-niri.kdl".to_string(),
        "/usr/bin/env greeter handoff -- niri -c /etc/mandara/greeter-niri.kdl".to_string(),
        "Hyprland --config /etc/mandara/greeter-hyprland.conf".to_string(),
        "Hyprland --config=/etc/mandara/greeter-hyprland.lua".to_string(),
        "env WLR_RENDERER=gles2 cage -s -- /home/me/.local/bin/mandara greeter".to_string(),
        "cage -s -- \"/usr/local/lib/mandara/mandara-greeter\" greeter".to_string(),
        "cage -s -m last -- /opt/mandara.real greeter".to_string(),
        "cage -s -m last /opt/mandara.real greeter".to_string(),
        "/opt/mandara.real greeter handoff -- cage -s -m last -- /opt/mandara.real greeter".to_string(),
    ] {
        assert_eq!(greeter_in_command(&command), Some(MANDARA), "{command}");
    }
    // The binary this process runs counts whatever its name. The command
    // escapes every character the shell would otherwise split or quote.
    let current = std::env::current_exe().unwrap();
    assert!(is_mandara_program(&current.display().to_string(), true));
    let escaped: String = current.display().to_string().chars().flat_map(|c| if c.is_ascii_alphanumeric() || "/._-".contains(c) { vec![c] } else { vec!['\\', c] }).collect();
    let command = format!("cage -s -- {escaped} greeter");
    assert_eq!(greeter_in_command(&command), Some(MANDARA), "{command}");
    for (command, greeter) in [
        ("env XDG_CONFIG_HOME=/etc/mandara cage -s -- regreet", Some("regreet")),
        ("cage -s -- regreet --config /etc/mandara/regreet.toml", Some("regreet")),
        ("tuigreet --greeting mandara --time", Some("tuigreet")),
        ("/usr/local/lib/mandara/mandara-greeter greeter handoff -- cage -s -- gtkgreet", Some("gtkgreet")),
        ("cage -s -- /opt/mandara/kiosk", None),
        // A Mandara path in an environment value never makes the next word
        // Mandara's subcommand.
        ("env FALLBACK=/usr/bin/mandara greeter", None),
        // A renamed Mandara name in another greeter's greeting text.
        ("tuigreet --greeting \"mandara.real greeter\" --cmd sway", Some("tuigreet")),
        ("tuigreet --greeting \"mandara-login greeter\" --cmd sway", Some("tuigreet")),
        ("tuigreet --greeting \"env mandara.real greeter\" --cmd sway", Some("tuigreet")),
        ("tuigreet --greeting 'cage -- mandara.real greeter' --cmd sway", Some("tuigreet")),
        // greetd runs the command with sh, so escaped spaces stay in the greeting.
        (r"tuigreet --greeting foo=bar\ mandara.real\ greeter --cmd sway", Some("tuigreet")),
        ("tuigreet --greeting foo=bar mandara.real greeter --cmd sway", Some("tuigreet")),
        // A Mandara login config named in another greeter's greeting.
        ("tuigreet --greeting /etc/mandara/greeter-niri.kdl --cmd sway", Some("tuigreet")),
        ("tuigreet --greeting=/etc/mandara/greeter-niri.kdl --cmd sway", Some("tuigreet")),
        ("tuigreet --greeting '--config=/etc/mandara/greeter-niri.kdl' --cmd sway", Some("tuigreet")),
        // tuigreet's -c is its session command, and niri here is greeting text.
        ("tuigreet --greeting niri -c /etc/mandara/greeter-niri.kdl", Some("tuigreet")),
    ] {
        assert_eq!(greeter_in_command(command), greeter, "{command}");
    }
}

/// A refresh never puts Mandara Login back over a switch that finished
/// while it waited, nor writes over a file that changed meanwhile.
#[test]
fn a_refresh_respects_a_switch_that_finished_meanwhile() {
    let f = arch_with_sddm();
    f.dm("greetd.service").greetd("[default_session]\ncommand = \"cage -s -- /usr/local/lib/mandara/mandara-greeter greeter\"\n");
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().refresh_only(&f.root());
    assert!(!plan.already_active, "an older command to migrate");
    // Someone switched to tuigreet after the refresh was planned.
    let tuigreet = "[default_session]\ncommand = \"tuigreet --time\"\n";
    f.greetd(tuigreet);
    let mut rec = Recorder::default();
    assert_eq!(plan.perform_outcome(&f.root(), true, &mut rec), Ok(Applied::Skipped("Mandara Login is no longer the login screen; nothing changed.".into())));
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some(tuigreet));
    assert!(rec.log.is_empty() && backups(&f.root()).is_empty());
    // Still Mandara Login, but greetd's config changed meanwhile: refused.
    f.greetd("[default_session]\ncommand = \"cage -s -- /usr/local/lib/mandara/mandara-greeter greeter\"\n");
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().refresh_only(&f.root());
    let edited = "# edited\n[default_session]\ncommand = \"cage -s -- /usr/local/lib/mandara/mandara-greeter greeter\"\n";
    f.greetd(edited);
    let err = plan.perform_outcome(&f.root(), true, &mut Recorder::default()).unwrap_err();
    assert!(err.contains("changed while") && err.contains("nothing was changed"), "{err}");
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some(edited));
}

/// A refresh's plan never points at `restore latest`, which passes over
/// refresh backups.
#[test]
fn a_refresh_plan_names_its_own_undo() {
    let f = arch_with_sddm();
    f.dm("greetd.service").greetd("[default_session]\ncommand = \"cage -s -- /usr/local/lib/mandara/mandara-greeter greeter\"\n");
    let full = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(full.describe().contains("restore latest"), "a switch is undone by restore latest");
    let text = full.refresh_only(&f.root()).describe();
    assert!(!text.contains("restore latest") && text.contains("restore <id>"), "{text}");
}

/// A restore never puts a backup back over a switch that finished while it
/// waited for the lock.
#[test]
fn a_restore_respects_a_switch_that_finished_meanwhile() {
    let f = arch_with_sddm();
    SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().perform(&f.root(), true, &mut Recorder::default()).unwrap();
    f.dm("greetd.service");
    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    // Meanwhile Mandara Login → tuigreet finished, with its own backup.
    SwitchPlan::build(&f.root(), "tuigreet", Kiosk::Cage, exe(&f)).unwrap().perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let tuigreet = f.read(GREETD_CONFIG);
    let mut rec = Recorder::default();
    let err = restore.perform(&f.root(), true, &mut rec).unwrap_err();
    assert!(err.contains("changed while") && err.contains("nothing was changed"), "{err}");
    assert!(rec.log.is_empty());
    assert_eq!(f.read(GREETD_CONFIG), tuigreet);
    // Only a file changed (no new backup): refused as well.
    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    f.greetd("# edited by hand\n");
    assert!(restore.perform(&f.root(), true, &mut Recorder::default()).unwrap_err().contains("changed while"));
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some("# edited by hand\n"));
    // Only a new backup (a switch to SDDM that wrote no file yet): refused.
    f.greetd(tuigreet.as_deref().unwrap());
    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    let before = backups(&f.root()).len();
    SwitchPlan::build(&f.root(), "sddm", Kiosk::Cage, exe(&f)).unwrap().perform(&f.root(), false, &mut Recorder::default()).unwrap();
    assert_eq!(backups(&f.root()).len(), before + 1, "the switch kept a backup");
    assert_eq!(f.read(GREETD_CONFIG), tuigreet, "and wrote no file");
    assert!(restore.perform(&f.root(), true, &mut Recorder::default()).unwrap_err().contains("changed while"));
}

/// An already-active greeter whose switch removes Mandara's leftover
/// drop-in reloads systemd for it.
#[test]
fn removing_a_leftover_drop_in_reloads_systemd() {
    let f = arch_with_sddm();
    f.dm("greetd.service").greetd("[default_session]\ncommand = \"tuigreet --time --remember --remember-session\"\n");
    let dropin = f.root().path(crate::console_unit::DROPIN);
    std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
    std::fs::write(&dropin, crate::console_unit::contents(copy())).unwrap();
    let plan = SwitchPlan::build(&f.root(), "tuigreet", Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.already_active && plan.console.is_some());
    let mut rec = Recorder::default();
    plan.perform(&f.root(), true, &mut rec).unwrap();
    assert!(!dropin.exists());
    assert_eq!(rec.log, ["systemctl daemon-reload"]);
}

/// A refresh's backup keeps the files, but `restore latest` still undoes
/// the switch that made Mandara Login the login screen.
#[test]
fn restore_latest_passes_over_refresh_backups() {
    let f = arch_with_sddm();
    SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let [switch] = backups(&f.root()).try_into().unwrap();
    // An older greetd command: the refresh migrates it, with a backup.
    f.dm("greetd.service").greetd("[default_session]\ncommand = \"cage -s -- /usr/local/lib/mandara/mandara-greeter greeter\"\n");
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().refresh_only(&f.root());
    let out = plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    assert!(out.contains("Undo: sudo mandara greeter restore"), "{out}");
    let ids = backups(&f.root());
    assert_eq!(ids.len(), 2);
    let refresh = ids.iter().find(|id| **id != switch).unwrap().clone();
    let latest = RestorePlan::build(&f.root(), "latest").unwrap();
    assert_eq!(latest.id, switch, "latest is the switch, not the refresh");
    assert!(latest.manifest.units_switched);
    let by_id = RestorePlan::build(&f.root(), &refresh).unwrap();
    assert!(by_id.manifest.refresh && by_id.describe().contains("refresh"), "{}", by_id.describe());
}

#[test]
fn files_only_switch_restores_without_unit_commands() {
    let f = Fixture::new();
    f.distro("arch").units(&["greetd.service"]).bins(&["greetd", "cage", "regreet"]).dm("sddm.service");
    let plan = SwitchPlan::build(&f.root(), "regreet", Kiosk::Cage, exe(&f)).unwrap();
    let out = plan.perform(&f.root(), false, &mut Recorder::default()).unwrap();
    assert!(out.contains("sudo systemctl enable greetd.service"), "{out}");
    assert!(f.read(GREETD_CONFIG).unwrap().starts_with(FRESH_CONFIG_HEADER));
    let restore = RestorePlan::build(&f.root(), "latest").unwrap();
    assert!(restore.commands.is_empty(), "units never switched");
    restore.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    assert!(f.read(GREETD_CONFIG).is_none(), "a config that didn't exist is removed again");
    assert!(RestorePlan::build(&SysRoot::at(f.dir.path().join("empty")), "latest").unwrap_err().contains("no switch backups"));
}

#[test]
fn failed_step_rolls_back() {
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), "tuigreet", Kiosk::Cage, exe(&f)).unwrap();
    let mut rec = Recorder { fail_on: Some("systemctl enable greetd.service".into()), ..Recorder::default() };
    let err = plan.perform(&f.root(), true, &mut rec).unwrap_err();
    assert!(err.contains("rolled back"), "{err}");
    assert_eq!(rec.log, ["systemctl disable sddm.service", "systemctl enable greetd.service", "systemctl enable sddm.service"]);
    assert_eq!(f.read(GREETD_CONFIG).as_deref(), Some(SDDM_CONFIG));
}

#[test]
fn backup_ids_are_unique() {
    let f = arch_with_sddm();
    f.dm("greetd.service");
    for _ in 0..2 {
        let plan = SwitchPlan::build(&f.root(), "regreet", Kiosk::Cage, exe(&f)).unwrap();
        // regreet isn't installed in this fixture: install it.
        f.bins(&["regreet"]);
        let plan = if plan.errors.is_empty() { plan } else { SwitchPlan::build(&f.root(), "regreet", Kiosk::Cage, exe(&f)).unwrap() };
        let _ = plan.perform(&f.root(), false, &mut Recorder::default());
        f.greetd(SDDM_CONFIG);
    }
    let ids = backups(&f.root());
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn install_lists_each_missing_package_once() {
    // ReGreet on a bare Arch system: greetd, the greeter and cage.
    let f = Fixture::new();
    let regreet = find("regreet").unwrap();
    let missing = missing_for(&f.root(), regreet, Kiosk::Cage, Family::Arch);
    assert_eq!(packages_for(&missing), ["greetd", "greetd-regreet", "cage"]);
    // LightDM brings a greeter of its own, which a bare LightDM lacks.
    let lightdm = find("lightdm").unwrap();
    let missing = missing_for(&f.root(), lightdm, Kiosk::Cage, Family::Debian);
    assert_eq!(packages_for(&missing), ["lightdm", "lightdm-gtk-greeter"]);
    // Mandara Login is this binary: greetd and its kiosk compositor only.
    let mandara = find(MANDARA).unwrap();
    let missing = missing_for(&f.root(), mandara, Kiosk::Cage, Family::Fedora);
    assert_eq!(packages_for(&missing), ["greetd", "cage"]);
}

#[test]
fn install_uses_the_distributions_package_manager() {
    let f = Fixture::new();
    let pkgs = vec!["greetd".to_string(), "cage".to_string()];
    // Nothing to install, or no package manager: no command.
    assert_eq!(install_command(&f.root(), Family::Arch, &[]), None);
    assert_eq!(install_command(&f.root(), Family::Arch, &pkgs), None);
    // The family's own manager wins over another one that is also present.
    f.bins(&["pacman", "dnf"]);
    assert_eq!(install_command(&f.root(), Family::Arch, &pkgs).unwrap(), ["pacman", "-S", "--needed", "--noconfirm", "greetd", "cage"]);
    assert_eq!(install_command(&f.root(), Family::Fedora, &pkgs).unwrap(), ["dnf", "install", "-y", "greetd", "cage"]);
    // Other families use whichever known manager is installed.
    let g = Fixture::new();
    g.bins(&["zypper"]);
    assert_eq!(install_command(&g.root(), Family::Unknown, &pkgs).unwrap(), ["zypper", "--non-interactive", "install", "--no-recommends", "greetd", "cage"]);
}

// ── FreeBSD: rc.conf instead of systemd ──────────────────────────────────

fn freebsd_with_sddm() -> Fixture {
    let f = Fixture::new();
    f.file("/etc/os-release", "NAME=FreeBSD\nID=freebsd\n")
        .file("/etc/defaults/rc.conf", "sddm_enable=\"NO\"\n")
        .file("/etc/rc.conf", "hostname=\"bsd\"\ndbus_enable=\"YES\"\nsddm_enable=\"YES\"  # the login screen\n")
        .file("/usr/local/etc/rc.d/sddm", "#!/bin/sh\n")
        .file("/usr/local/etc/rc.d/greetd", "#!/bin/sh\n")
        .file("/usr/local/bin/greetd", "")
        .file("/usr/local/bin/cage", "");
    f
}

#[test]
fn rc_conf_values() {
    let text = "# sddm_enable=\"YES\"\nsddm_enable=\"YES\"\nsddm_enable='NO' # later wins\ngreetd_enable=yes\n";
    assert_eq!(rc_value(text, "sddm_enable").as_deref(), Some("NO"));
    assert_eq!(rc_value(text, "greetd_enable").as_deref(), Some("yes"));
    assert_eq!(rc_value(text, "gdm_enable"), None);
    assert!(rc_yes("yes") && rc_yes("TRUE") && rc_yes(" On ") && rc_yes("1") && !rc_yes("NO") && !rc_yes(""));
    let f = freebsd_with_sddm();
    let root = f.root().as_freebsd();
    assert!(root.rc_enabled("sddm") && root.rc_enabled("dbus") && !root.rc_enabled("greetd"));
    // A service's own rc.conf.d file has the last word.
    f.file("/usr/local/etc/rc.conf.d/sddm", "sddm_enable=NO\n");
    assert!(!root.rc_enabled("sddm"));
}

#[test]
fn freebsd_detects_and_switches_with_sysrc() {
    let f = freebsd_with_sddm();
    let root = f.root().as_freebsd();
    let d = detect(&root);
    assert_eq!(d.display_manager.as_deref(), Some("sddm"));
    assert_eq!(d.active, Some("sddm"));
    assert_eq!(d.family, Family::FreeBSD);
    assert!(root.has_unit("greetd.service") && root.has_unit("sddm.service") && !root.has_unit("gdm.service"));
    let plan = SwitchPlan::build(&root, MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.errors.is_empty(), "{:?}", plan.errors);
    assert_eq!(plan.commands, [argv("sysrc -s sddm sddm_enable=NO"), argv("sysrc -s greetd greetd_enable=YES")]);
    // sddm's own value comes back; greetd_enable wasn't set, so it goes again.
    assert_eq!(plan.undo, [argv("sysrc -s sddm sddm_enable=YES"), argv("sysrc -s greetd -x greetd_enable")]);
    let fresh = &plan.writes[0].contents;
    assert!(fresh.contains("vt = 8"), "past FreeBSD's gettys: {fresh}");
    let mut rec = Recorder::default();
    plan.perform(&root, true, &mut rec).unwrap();
    assert_eq!(rec.log, ["sysrc -s sddm sddm_enable=NO", "sysrc -s greetd greetd_enable=YES"]);
    assert!(!rec.log.iter().any(|c| c.contains("systemctl")));
    let restore = RestorePlan::build(&root, "latest").unwrap();
    assert_eq!(restore.commands, [argv("sysrc -s greetd -x greetd_enable"), argv("sysrc -s sddm sddm_enable=YES")]);
}

fn argv(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_string).collect()
}

/// sysrc(8) on a fixture root, as `sysrc -s <name>` behaves: the rc files
/// plus the service's rc.conf.d entries; `var=value` replaces the last
/// assignment in the last file that has one (else appends to
/// /etc/rc.conf), `-x var` removes it from all of them.
struct FakeSysrc<'a> {
    root: &'a SysRoot,
    log: Vec<String>,
    fail_on: Option<&'static str>,
}

impl Runner for FakeSysrc<'_> {
    fn run(&mut self, argv: &[String]) -> Result<(), String> {
        let line = argv.join(" ");
        self.log.push(line.clone());
        if self.fail_on == Some(line.as_str()) {
            return Err(format!("`{line}` failed"));
        }
        let [sysrc, s, name, rest @ ..] = argv else { panic!("{line}") };
        assert_eq!((sysrc.as_str(), s.as_str()), ("sysrc", "-s"), "{line}");
        let files: Vec<String> = self.root.rc_files(name).into_iter().skip(1).collect();
        let has = |text: &str, var: &str| text.lines().any(|l| l.trim_start().starts_with(&format!("{var}=")));
        match rest {
            [x, var] if x == "-x" => {
                for file in &files {
                    if let Some(text) = self.root.read(file) {
                        let kept: String = text.lines().filter(|l| !l.trim_start().starts_with(&format!("{var}="))).map(|l| format!("{l}\n")).collect();
                        std::fs::write(self.root.path(file), kept).unwrap();
                    }
                }
            }
            [set] => {
                let (var, value) = set.split_once('=').unwrap();
                let new = format!("{var}=\"{value}\"");
                match files.iter().rev().find(|f| self.root.read(f).is_some_and(|t| has(&t, var))) {
                    Some(file) => {
                        let text = self.root.read(file).unwrap();
                        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
                        let last = lines.iter().rposition(|l| l.trim_start().starts_with(&format!("{var}="))).unwrap();
                        lines[last] = new;
                        std::fs::write(self.root.path(file), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
                    }
                    None => {
                        let text = self.root.read("/etc/rc.conf").unwrap_or_default();
                        std::fs::write(self.root.path("/etc/rc.conf"), format!("{text}{new}\n")).unwrap();
                    }
                }
            }
            _ => panic!("{line}"),
        }
        Ok(())
    }
}

/// A service's own rc.conf.d entry has the last word: switching changes
/// the effective setting there, and restore (or a rollback) puts every
/// file back as it was.
#[test]
fn freebsd_switch_follows_rc_conf_d_overrides_and_restores_them() {
    const RC_CONF: &str = "hostname=\"bsd\"\nsddm_enable=\"NO\"\ngreetd_enable=\"YES\"\n";
    const SDDM_OWN: &str = "sddm_flags=\"-v\"\nsddm_enable=\"YES\"\n";
    const GREETD_OWN: &str = "greetd_enable=\"NO\"\n";
    let f = freebsd_with_sddm();
    f.file("/etc/rc.conf", RC_CONF).file("/etc/rc.conf.d/sddm", SDDM_OWN).file("/usr/local/etc/rc.conf.d/greetd/10-off", GREETD_OWN);
    let root = f.root().as_freebsd();
    assert!(root.rc_enabled("sddm") && !root.rc_enabled("greetd"), "the overrides win over rc.conf");
    assert_eq!(root.rc_setting("greetd").as_deref(), Some("NO"));
    let plan = SwitchPlan::build(&root, MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    assert!(plan.errors.is_empty(), "{:?}", plan.errors);
    assert_eq!(plan.undo, [argv("sysrc -s sddm sddm_enable=YES"), argv("sysrc -s greetd greetd_enable=NO")]);
    let mut sysrc = FakeSysrc { root: &root, log: Vec::new(), fail_on: None };
    plan.perform(&root, true, &mut sysrc).unwrap();
    assert!(!root.rc_enabled("sddm") && root.rc_enabled("greetd"), "the effective settings changed");
    assert_eq!(f.read("/etc/rc.conf").as_deref(), Some(RC_CONF), "rc.conf's own lines were already right");
    assert_eq!(f.read("/etc/rc.conf.d/sddm").as_deref(), Some("sddm_flags=\"-v\"\nsddm_enable=\"NO\"\n"));
    let restore = RestorePlan::build(&root, "latest").unwrap();
    restore.perform(&root, true, &mut sysrc).unwrap();
    assert!(root.rc_enabled("sddm") && !root.rc_enabled("greetd"));
    assert_eq!(f.read("/etc/rc.conf").as_deref(), Some(RC_CONF));
    assert_eq!(f.read("/etc/rc.conf.d/sddm").as_deref(), Some(SDDM_OWN));
    assert_eq!(f.read("/usr/local/etc/rc.conf.d/greetd/10-off").as_deref(), Some(GREETD_OWN));

    // A failed step rolls back the steps before it the same way.
    let plan = SwitchPlan::build(&root, MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    let mut sysrc = FakeSysrc { root: &root, log: Vec::new(), fail_on: Some("sysrc -s greetd greetd_enable=YES") };
    assert!(plan.perform(&root, true, &mut sysrc).unwrap_err().contains("rolled back"));
    assert_eq!(sysrc.log, ["sysrc -s sddm sddm_enable=NO", "sysrc -s greetd greetd_enable=YES", "sysrc -s sddm sddm_enable=YES"]);
    assert_eq!(f.read("/etc/rc.conf.d/sddm").as_deref(), Some(SDDM_OWN));
    assert!(root.rc_enabled("sddm"));
}

/// Only the service tools a switch runs come back out of a backup.
#[test]
fn restore_refuses_a_foreign_undo_command() {
    let f = freebsd_with_sddm();
    let root = f.root().as_freebsd();
    SwitchPlan::build(&root, MANDARA, Kiosk::Cage, exe(&f)).unwrap().perform(&root, true, &mut Recorder::default()).unwrap();
    let id = backups(&root).pop().unwrap();
    let manifest = root.path(BACKUP_DIR).join(&id).join(MANIFEST);
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("undo"), "{text}");
    // A backup from before `undo` was recorded derives the commands.
    let legacy: String = text.lines().filter(|l| !l.starts_with("undo")).map(|l| format!("{l}\n")).collect();
    std::fs::write(&manifest, legacy).unwrap();
    assert_eq!(RestorePlan::build(&root, "latest").unwrap().commands, [argv("sysrc -s greetd greetd_enable=NO"), argv("sysrc -s sddm sddm_enable=YES")]);
    std::fs::write(&manifest, text.replacen("\"sysrc\"", "\"/bin/rm\"", 1)).unwrap();
    assert!(RestorePlan::build(&root, "latest").unwrap_err().contains("unexpected undo command"));
}

/// A manifest's undo commands must be the ones the switch wrote: its tool,
/// its units and their own rc variables, never another service or setting.
#[test]
fn restore_refuses_undo_commands_the_switch_never_wrote() {
    let f = freebsd_with_sddm();
    let root = f.root().as_freebsd();
    SwitchPlan::build(&root, MANDARA, Kiosk::Cage, exe(&f)).unwrap().perform(&root, true, &mut Recorder::default()).unwrap();
    let id = backups(&root).pop().unwrap();
    let manifest = root.path(BACKUP_DIR).join(&id).join(MANIFEST);
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("\"sddm_enable=YES\""), "{text}");
    for (from, to) in [
        // Another service, another variable, a value rc.conf would run.
        ("\"-s\", \"sddm\", \"sddm_enable=YES\"", "\"-s\", \"sshd\", \"sshd_enable=YES\""),
        ("\"sddm_enable=YES\"", "\"sddm_flags=YES\""),
        ("\"sddm_enable=YES\"", "\"sddm_enable=$(id)\""),
        // The other system's tool.
        ("\"sysrc\", \"-s\", \"sddm\", \"sddm_enable=YES\"", "\"systemctl\", \"enable\", \"sddm.service\""),
    ] {
        std::fs::write(&manifest, text.replacen(from, to, 1)).unwrap();
        assert!(RestorePlan::build(&root, "latest").unwrap_err().contains("unexpected undo command"), "{to}");
    }
    std::fs::write(&manifest, text.replacen("previous_unit = \"sddm.service\"", "previous_unit = \"/tmp/evil.service\"", 1)).unwrap();
    assert!(RestorePlan::build(&root, "latest").unwrap_err().contains("unexpected unit"));
    // The undo the switch wrote passes, its `-x` (greetd was unset) included.
    std::fs::write(&manifest, &text).unwrap();
    assert_eq!(RestorePlan::build(&root, "latest").unwrap().commands, [argv("sysrc -s greetd -x greetd_enable"), argv("sysrc -s sddm sddm_enable=YES")]);

    // systemd: `systemctl enable <path>` would link a unit file from anywhere.
    let f = arch_with_sddm();
    SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap().perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let id = backups(&f.root()).pop().unwrap();
    let manifest = f.root().path(BACKUP_DIR).join(&id).join(MANIFEST);
    let text = std::fs::read_to_string(&manifest).unwrap();
    for (from, to) in [("\"enable\", \"sddm.service\"", "\"enable\", \"/tmp/evil.service\""), ("\"enable\", \"sddm.service\"", "\"enable\", \"sshd.service\""), ("\"enable\", \"sddm.service\"", "\"mask\", \"sddm.service\"")] {
        std::fs::write(&manifest, text.replacen(from, to, 1)).unwrap();
        assert!(RestorePlan::build(&f.root(), "latest").unwrap_err().contains("unexpected undo command"), "{to}");
    }
    // A backup from before `undo` was recorded derives commands from its units, also checked.
    let legacy: String = text.lines().filter(|l| !l.starts_with("undo")).map(|l| format!("{l}\n")).collect();
    std::fs::write(&manifest, legacy.replacen("previous_unit = \"sddm.service\"", "previous_unit = \"/tmp/evil.service\"", 1)).unwrap();
    assert!(RestorePlan::build(&f.root(), "latest").unwrap_err().contains("unexpected unit"));
}

/// Backups live outside the greeter-owned state folder; ones left in the old
/// place there still restore, unless something other than us made them.
#[test]
fn backups_stay_out_of_the_greeters_reach() {
    use std::os::unix::fs::PermissionsExt as _;
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let [(id, dir)] = backup_dirs(&f.root()).try_into().unwrap();
    assert!(dir.starts_with(f.root().path(BACKUP_DIR)));
    assert!(!dir.starts_with(f.root().path(crate::install::STATE_DIR)), "the greeter user owns its state folder");
    assert_eq!(std::fs::metadata(f.root().path(BACKUP_DIR)).unwrap().permissions().mode() & 0o777, BACKUP_DIR_MODE);

    // An older release's backup, in the old place, still restores.
    let legacy = f.root().path(LEGACY_BACKUP_DIR);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::rename(&dir, legacy.join(&id)).unwrap();
    assert_eq!(backups(&f.root()), std::slice::from_ref(&id));
    assert_eq!(RestorePlan::build(&f.root(), "latest").unwrap().commands, [systemctl("disable", GREETD_UNIT), systemctl("enable", "sddm.service")]);
    // One that others may write, or reached through a link, could be the
    // greeter's own: it is left out.
    std::fs::set_permissions(legacy.join(&id), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(backups(&f.root()).is_empty());
    std::fs::set_permissions(legacy.join(&id), std::fs::Permissions::from_mode(0o755)).unwrap();
    let moved = f.dir.path().join("elsewhere");
    std::fs::rename(&legacy, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &legacy).unwrap();
    assert!(backups(&f.root()).is_empty());
    assert!(RestorePlan::build(&f.root(), "latest").unwrap_err().contains("no switch backups"));
}

/// A restore reads the whole backup when it is planned, through handles it
/// checked: swapping the old backup folder for another one between the
/// check and the restore (the greeter user owns the folder around it)
/// changes nothing that is put back.
#[test]
fn a_backup_swapped_after_the_check_is_never_read() {
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let [(id, dir)] = backup_dirs(&f.root()).try_into().unwrap();
    let legacy = f.root().path(LEGACY_BACKUP_DIR);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::rename(&dir, legacy.join(&id)).unwrap();

    let restore = RestorePlan::build(&f.root(), &id).unwrap();
    let (file, copy) = restore.manifest.files.iter().find_map(|b| b.copy.clone().map(|c| (b.path.clone(), c))).expect("a backed-up file");
    let original = std::fs::read_to_string(legacy.join(&id).join(&copy)).unwrap();

    // Swapped after the check: the same names, the attacker's contents.
    std::fs::rename(&legacy, f.dir.path().join("checked")).unwrap();
    std::fs::create_dir_all(legacy.join(&id)).unwrap();
    std::fs::write(legacy.join(&id).join(&copy), "attacker").unwrap();
    let mut forged = restore.manifest.clone();
    forged.files.iter_mut().for_each(|b| b.path = "/etc/shadow".into());
    std::fs::write(legacy.join(&id).join(MANIFEST), toml::to_string(&forged).unwrap()).unwrap();

    restore.perform(&f.root(), false, &mut Recorder::default()).unwrap();
    assert_eq!(std::fs::read_to_string(f.root().path(&file)).unwrap(), original, "what was checked is what comes back");
    assert!(!f.root().path("/etc/shadow").exists(), "the forged manifest was never read");
}

/// The race itself: the old folder is listed and trusted, then swapped for
/// one the greeter user could have made before the backup is read. The
/// read checks what it opens, not what was listed, and refuses it.
#[test]
fn a_backup_swapped_between_listing_and_reading_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let [(id, dir)] = backup_dirs(&f.root()).try_into().unwrap();
    let legacy = f.root().path(LEGACY_BACKUP_DIR);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::rename(&dir, legacy.join(&id)).unwrap();
    let swap = |make: &dyn Fn(&Path)| {
        let listed = backup_dirs(&f.root());
        assert_eq!(listed.len(), 1, "trusted when listed");
        // Swapped after the listing, before the read.
        let kept = f.dir.path().join("kept");
        std::fs::rename(&legacy, &kept).unwrap();
        make(&kept);
        let err = read_backup(&legacy, &id).unwrap_err();
        assert!(err.contains("not a backup Mandara made") || err.contains("Too many levels of symbolic links") || err.contains("Not a directory"), "{err}");
        // Put the real one back for the next case.
        if std::fs::symlink_metadata(&legacy).unwrap().file_type().is_symlink() {
            std::fs::remove_file(&legacy).unwrap();
        } else {
            std::fs::remove_dir_all(&legacy).unwrap();
        }
        std::fs::rename(&kept, &legacy).unwrap();
    };
    // A copy anyone may write (what the greeter user could make).
    swap(&|kept| {
        copy_tree(kept, &legacy);
        std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o777)).unwrap();
    });
    // The same, one level down: the backup folder itself.
    swap(&|kept| {
        copy_tree(kept, &legacy);
        std::fs::set_permissions(legacy.join(&id), std::fs::Permissions::from_mode(0o777)).unwrap();
    });
    // A link to a folder elsewhere.
    swap(&|kept| std::os::unix::fs::symlink(kept, &legacy).unwrap());
    // Untouched, it still reads.
    assert!(read_backup(&legacy, &id).is_ok());
}

/// Copies the folder `from` (two levels deep, as a backups folder is) to `to`.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Only plain names inside the backup folder are read, never a path out of
/// it, and never a file with other links (a hard link to someone else's).
#[test]
fn a_backup_reads_only_its_own_files() {
    let f = arch_with_sddm();
    let plan = SwitchPlan::build(&f.root(), MANDARA, Kiosk::Cage, exe(&f)).unwrap();
    plan.perform(&f.root(), true, &mut Recorder::default()).unwrap();
    let [(id, dir)] = backup_dirs(&f.root()).try_into().unwrap();
    let text = std::fs::read_to_string(dir.join(MANIFEST)).unwrap();
    let mut m: Manifest = toml::from_str(&text).unwrap();
    let copy = m.files.iter().find_map(|b| b.copy.clone()).unwrap();
    std::fs::hard_link(dir.join(&copy), f.dir.path().join("other-link")).unwrap();
    assert!(RestorePlan::build(&f.root(), &id).unwrap_err().contains("not a backup Mandara made"), "a file with two links");
    std::fs::remove_file(f.dir.path().join("other-link")).unwrap();
    m.files.iter_mut().filter(|b| b.copy.is_some()).for_each(|b| b.copy = Some("../../../etc/passwd".into()));
    std::fs::write(dir.join(MANIFEST), toml::to_string(&m).unwrap()).unwrap();
    assert!(RestorePlan::build(&f.root(), &id).unwrap_err().contains("unexpected file name"));
}

#[test]
fn freebsd_greetd_is_built_not_installed() {
    let f = Fixture::new();
    f.file("/etc/os-release", "ID=freebsd\n").file("/usr/local/bin/cage", "");
    let root = f.root().as_freebsd();
    let missing = missing_for(&root, find(MANDARA).unwrap(), Kiosk::Cage, Family::FreeBSD);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].what, "greetd");
    assert!(missing[0].describe().contains("docs/login-manager.md#freebsd"));
    assert!(packages_for(&missing).is_empty(), "nothing for pkg to install");
}
