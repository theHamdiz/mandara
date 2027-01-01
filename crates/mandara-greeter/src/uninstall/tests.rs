//! Every way back from Mandara Login, in fixture trees: switched there with
//! the real switch plans, taken back with the uninstall, and looked at as
//! the next boot would find it. No test touches the running system.

use super::*;
use crate::manager::{RestorePlan, SwitchPlan};
use std::path::PathBuf;

const AGREETY_CONFIG: &str = "# my greetd settings\n[terminal]\nvt = 2\n\n[default_session]\ncommand = \"agreety --cmd /bin/sh\"\nuser = \"_greetd\"\n";

/// A system with greetd and cage, as the installer leaves it.
struct System {
    dir: tempfile::TempDir,
}

impl System {
    fn new() -> System {
        let s = System { dir: tempfile::tempdir().unwrap() };
        s.bins(&["greetd", "cage", "niri", "mandara"]).units(&["greetd.service", TMPFILES_UNIT]);
        // Ours, so that its folders can be handed to it.
        use std::os::unix::fs::MetadataExt as _;
        let me = std::fs::metadata(s.dir.path()).unwrap();
        s.file("/etc/passwd", &format!("greeter:x:{}:{}::/var/lib/greetd:/sbin/nologin\n", me.uid(), me.gid()));
        s.file(&format!("/etc/systemd/system/getty.target.wants/{GETTY}"), "");
        s
    }

    fn root(&self) -> SysRoot {
        SysRoot::at(self.dir.path())
    }

    fn file(&self, abs: &str, text: &str) -> &System {
        let p = self.root().path(abs);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        self
    }

    fn gone(&self, abs: &str) -> &System {
        std::fs::remove_file(self.root().path(abs)).unwrap();
        self
    }

    fn there(&self, abs: &str) -> bool {
        self.root().path(abs).exists()
    }

    fn bins(&self, names: &[&str]) -> &System {
        for n in names {
            self.file(&format!("/usr/bin/{n}"), "#!/bin/sh\n");
        }
        self
    }

    fn units(&self, units: &[&str]) -> &System {
        for u in units {
            self.file(&format!("/usr/lib/systemd/system/{u}"), "[Unit]\n");
        }
        self
    }

    fn manager(&self, id: &str, unit: &str) -> &System {
        self.bins(&[id]).units(&[unit])
    }

    fn enable(&self, unit: &str) -> &System {
        Systemctl { root: self.root(), log: Vec::new(), fail_on: None }.run(&["systemctl".into(), "enable".into(), unit.into()]).unwrap();
        self
    }

    /// `greeter use <id> --apply`.
    fn switch(&self, id: &str) -> &System {
        let exe: PathBuf = self.root().path("/home/u/mandara");
        self.file("/home/u/mandara", "\x7fELF mandara");
        let plan = SwitchPlan::build(&self.root(), id, Kiosk::Niri, exe).unwrap();
        plan.perform(&self.root(), true, &mut self.systemctl()).unwrap();
        self
    }

    fn systemctl(&self) -> Systemctl {
        Systemctl { root: self.root(), log: Vec::new(), fail_on: None }
    }

    /// `greeter uninstall --apply`, then a boot.
    fn uninstall(&self) -> String {
        let plan = UninstallPlan::build(&self.root());
        let said = plan.perform(&self.root(), &mut self.systemctl()).unwrap();
        self.boot();
        said
    }

    /// systemd-tmpfiles at boot.
    fn boot(&self) {
        let Some(rules) = self.root().read(AT_BOOT) else { return };
        for path in rules.lines().filter_map(|l| l.strip_prefix("R! ").or_else(|| l.strip_prefix("r! "))) {
            let p = self.root().path(path);
            if p.is_dir() { std::fs::remove_dir_all(p).unwrap() } else { drop(std::fs::remove_file(p)) }
        }
    }

    fn shown(&self) -> Option<String> {
        manager::display_manager(&self.root())
    }

    fn greetd(&self) -> Option<String> {
        self.root().read(GREETD_CONFIG)
    }

    /// Nothing starts Mandara Login, and none of its files is left.
    fn clean(&self) {
        assert!(!self.greetd().as_deref().and_then(command_of).is_some_and(|c| runs_mandara(&c)), "{:?}", self.greetd());
        assert_eq!(own_files(&self.root()), Vec::<String>::new());
        assert!(!self.there(AT_BOOT) && !self.there(console_unit::DROPIN));
        assert!(!UninstallPlan::build(&self.root()).changes(), "nothing is left to do");
    }
}

/// `systemctl enable` / `disable`, as far as the login screen goes.
struct Systemctl {
    root: SysRoot,
    log: Vec<String>,
    fail_on: Option<&'static str>,
}

impl Runner for Systemctl {
    fn run(&mut self, argv: &[String]) -> Result<(), String> {
        let line = argv.join(" ");
        self.log.push(line.clone());
        if self.fail_on == Some(line.as_str()) {
            return Err(format!("`{line}` failed"));
        }
        let link = self.root.path(manager::DISPLAY_MANAGER_LINK);
        match argv {
            [_, verb, unit] if verb == "enable" && unit != GETTY => {
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                assert!(std::fs::symlink_metadata(&link).is_err(), "systemd refuses a second display manager: {line}");
                std::os::unix::fs::symlink(format!("/usr/lib/systemd/system/{unit}"), link).unwrap();
            }
            [_, verb, unit] if verb == "disable" && manager::display_manager(&self.root).is_some_and(|dm| unit_of(&dm) == *unit) => std::fs::remove_file(link).unwrap(),
            _ => {}
        }
        Ok(())
    }
}

#[test]
fn every_login_manager_comes_back() {
    for m in MANAGERS.iter().filter(|m| m.kind == Kind::DisplayManager) {
        for unit in m.units {
            let s = System::new();
            s.manager(m.binaries[0], unit).file("/usr/share/xgreeters/gtk.desktop", "").file(GREETD_CONFIG, AGREETY_CONFIG).enable(unit).switch(MANDARA);
            assert!(manager::mandara_selected(&s.root()) && s.there(INSTALLED_EXE) && s.there(NIRI_GREETER_KDL));
            let plan = UninstallPlan::build(&s.root());
            assert!(matches!(&plan.goal, Goal::Back(p) if p.unit == *unit && p.name == m.name), "{:?}", plan.goal);
            assert!(plan.describe().contains(&format!("Then:   {} (used before Mandara Login)", m.name)), "{}", plan.describe());
            let said = s.uninstall();
            assert!(said.contains(&format!("{} is your login screen again.", m.name)), "{said}");
            assert_eq!(s.shown().map(|dm| unit_of(&dm)).as_deref(), Some(*unit));
            assert_eq!(s.greetd().as_deref(), Some(AGREETY_CONFIG), "greetd's settings are exactly what they were");
            s.clean();
        }
    }
}

#[test]
fn greetd_gets_its_own_greeter_back() {
    for (program, command) in [("tuigreet", "tuigreet --time --cmd sway"), ("regreet", "cage -s -- regreet"), ("agreety", "agreety --cmd /bin/sh"), ("my-greeter", "/usr/bin/my-greeter --fancy")] {
        let config = format!("[terminal]\nvt = 1\n\n[default_session]\ncommand=\"{command}\" # mine\nuser = \"greeter\"\n");
        let s = System::new();
        s.bins(&[program]).file(GREETD_CONFIG, &config).enable(GREETD_UNIT).switch(MANDARA);
        let said = s.uninstall();
        assert!(said.contains("is your login screen again"), "{said}");
        assert_eq!((s.shown().as_deref(), s.greetd()), (Some("greetd"), Some(config)), "{program}");
        s.clean();
    }
}

/// What someone changed in greetd's settings since stays.
#[test]
fn greetd_keeps_later_edits() {
    let s = System::new();
    s.bins(&["tuigreet"]).file(GREETD_CONFIG, "[terminal]\nvt = 1\n\n[default_session]\ncommand = \"tuigreet\"\nuser = \"greeter\"\n").enable(GREETD_UNIT).switch(MANDARA);
    let edited = format!("{}\n[initial_session]\ncommand = \"sway\"\nuser = \"me\"\n", s.greetd().unwrap());
    s.file(GREETD_CONFIG, &edited);
    s.uninstall();
    let now = s.greetd().unwrap();
    assert_eq!(command_of(&now).as_deref(), Some("tuigreet"));
    assert!(now.contains("[initial_session]\ncommand = \"sway\""), "{now}");
    s.clean();
}

/// The one right before Mandara Login, not the first one ever.
#[test]
fn the_last_one_before_mandara_counts() {
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").bins(&["tuigreet"]).enable("sddm.service");
    s.switch(MANDARA).switch("gdm").switch(MANDARA);
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("gdm"));
    // And back again: what an earlier uninstall backed up is no switch.
    s.switch("sddm").switch(MANDARA);
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("sddm"));
    s.switch("tuigreet").switch(MANDARA);
    s.uninstall();
    assert_eq!((s.shown().as_deref(), s.greetd().as_deref().and_then(command_of).as_deref().and_then(greeter_in_command)), (Some("greetd"), Some("tuigreet")));
    s.clean();
}

/// Away from Mandara Login and back with `greeter restore`: still the one
/// before it.
#[test]
fn a_restored_mandara_login_remembers_the_one_before() {
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("sddm.service").switch(MANDARA).switch("gdm");
    RestorePlan::build(&s.root(), "latest").unwrap().perform(&s.root(), true, &mut s.systemctl()).unwrap();
    assert!(manager::mandara_selected(&s.root()));
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("sddm"));
}

/// What `greeter install` recorded (it makes no backup folder).
#[test]
fn greeter_installs_own_record_counts() {
    let mandara = Kiosk::Cage.command(Path::new(INSTALLED_EXE));
    let own = |existing: Option<&str>| crate::install::render_greetd_config(existing, &mandara, "greeter");
    let s = System::new();
    s.manager("sddm", "sddm.service").file(INSTALLED_EXE, "").file(GREETD_CONFIG, &own(Some(AGREETY_CONFIG))).file(&install_backup(), AGREETY_CONFIG).file(&format!("{}/previous-dm", manager::BACKUP_DIR), "sddm\n").enable(GREETD_UNIT);
    s.uninstall();
    assert_eq!((s.shown().as_deref(), s.greetd().as_deref()), (Some("sddm"), Some(AGREETY_CONFIG)));
    assert!(!s.there(&install_backup()) && !s.there(&format!("{}/previous-dm", manager::BACKUP_DIR)), "used up");
    s.clean();
    // greetd already was the login manager: only its settings were kept.
    let s = System::new();
    s.bins(&["agreety"]).file(INSTALLED_EXE, "").file(GREETD_CONFIG, &own(Some(AGREETY_CONFIG))).file(&install_backup(), AGREETY_CONFIG).enable(GREETD_UNIT);
    s.uninstall();
    assert_eq!((s.shown().as_deref(), s.greetd().as_deref()), (Some("greetd"), Some(AGREETY_CONFIG)));
    s.clean();
}

#[test]
fn another_installed_one_takes_over_when_it_is_gone() {
    // GDM was uninstalled meanwhile; LightDM has no greeter to show.
    let s = System::new();
    s.manager("gdm", "gdm.service").manager("lightdm", "lightdm.service").manager("sddm", "sddm.service").enable("gdm.service").switch(MANDARA).gone("/usr/lib/systemd/system/gdm.service");
    let plan = UninstallPlan::build(&s.root());
    assert!(plan.describe().contains("Then:   SDDM (GDM, used before Mandara Login, isn't installed any more)"), "{}", plan.describe());
    assert!(s.uninstall().contains("SDDM is your login screen now."));
    assert_eq!(s.shown().as_deref(), Some("sddm"));
    s.clean();
    // A greetd greeter, with the settings it needs.
    let s = System::new();
    s.manager("gdm", "gdm.service").manager("lightdm", "lightdm.service").bins(&["tuigreet"]).enable("gdm.service").switch(MANDARA).gone("/usr/lib/systemd/system/gdm.service");
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("greetd"));
    assert_eq!(s.greetd().as_deref().and_then(command_of).as_deref(), Some("tuigreet --time --remember --remember-session"));
    s.clean();
    // Nobody recorded anything.
    let s = System::new();
    s.manager("sddm", "sddm.service").file(GREETD_CONFIG, &format!("[default_session]\ncommand = \"{}\"\n", Kiosk::Cage.command(Path::new(INSTALLED_EXE)))).enable(GREETD_UNIT);
    let plan = UninstallPlan::build(&s.root());
    assert!(plan.describe().contains("SDDM (there is no record"), "{}", plan.describe());
}

/// Debian's login managers refuse to start unless this file names them.
#[test]
fn debian_gets_the_one_it_lets_start() {
    let s = System::new();
    s.manager("gdm3", "gdm3.service").manager("sddm", "sddm.service").manager("lxdm", "lxdm.service").file(DEBIAN_DEFAULT, "/usr/sbin/lxdm\n").enable("gdm3.service").switch(MANDARA).gone("/usr/lib/systemd/system/gdm3.service");
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("lxdm"));
}

#[test]
fn the_text_login_is_the_last_resort() {
    // There was no login manager: that is what comes back.
    let s = System::new();
    s.manager("sddm", "sddm.service").switch(MANDARA);
    let plan = UninstallPlan::build(&s.root());
    assert!(plan.describe().contains("there was no login manager before"), "{}", plan.describe());
    s.uninstall();
    assert_eq!((s.shown(), s.greetd()), (None, None), "greetd's settings, which Mandara created, go");
    s.clean();
    // The one before is gone, and nothing else is there. The first console
    // has no text login yet.
    let s = System::new();
    s.manager("gdm", "gdm.service").bins(&["agreety"]).enable("gdm.service").switch(MANDARA).gone("/usr/lib/systemd/system/gdm.service").gone(&format!("/etc/systemd/system/getty.target.wants/{GETTY}"));
    let plan = UninstallPlan::build(&s.root());
    let mut runner = s.systemctl();
    let said = plan.perform(&s.root(), &mut runner).unwrap();
    assert!(said.contains("You log in on the text console from now on."), "{said}");
    assert_eq!(runner.log, ["systemctl disable greetd.service", "systemctl enable getty@tty1.service", "systemctl daemon-reload"]);
    assert_eq!(s.greetd().as_deref().and_then(command_of).as_deref(), Some("agreety --cmd /bin/sh"), "greetd, still running, falls back to its own text login");
    assert!(!s.greetd().unwrap().contains("mandara"));
}

/// greetd still runs Mandara Login: a logout before the next boot starts it
/// again, so its program stays until then.
#[test]
fn the_program_stays_until_the_next_boot() {
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    let said = UninstallPlan::build(&s.root()).perform(&s.root(), &mut s.systemctl()).unwrap();
    assert!(said.contains("removed at the next boot"), "{said}");
    assert!(s.there(INSTALLED_EXE) && s.there(NIRI_GREETER_KDL));
    let rules = s.root().read(AT_BOOT).unwrap();
    assert!(rules.lines().filter(|l| !l.starts_with('#')).all(|l| l.starts_with("R! /") || l.starts_with("r! /")), "only while booting: {rules}");
    assert!(rules.contains(INSTALLED_EXE) && rules.ends_with(&format!("r! {AT_BOOT}\n")));
    // Installed again before that boot: it isn't removed after all.
    s.switch(MANDARA).boot();
    assert!(!s.there(AT_BOOT) && s.there(INSTALLED_EXE) && manager::mandara_selected(&s.root()));
    // Nothing would remove it: say how.
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA).gone(&format!("/usr/lib/systemd/system/{TMPFILES_UNIT}"));
    let said = s.uninstall();
    assert!(said.contains("after the next restart remove them:\n    sudo rm -r /usr/local/lib/mandara/mandara-greeter"), "{said}");
    assert!(s.there(INSTALLED_EXE) && !s.there(AT_BOOT));
}

/// Brought back with a backup instead: its files stay too.
#[test]
fn restoring_mandara_login_keeps_its_files() {
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    UninstallPlan::build(&s.root()).perform(&s.root(), &mut s.systemctl()).unwrap();
    RestorePlan::build(&s.root(), "latest").unwrap().perform(&s.root(), true, &mut s.systemctl()).unwrap();
    s.boot();
    assert!(manager::mandara_selected(&s.root()) && s.there(INSTALLED_EXE));
}

/// Another login screen is chosen: Mandara Login's files go at once, and
/// greetd stops naming it.
#[test]
fn leftovers_go_when_another_login_screen_is_chosen() {
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA).switch("sddm");
    assert!(s.there(INSTALLED_EXE) && command_of(&s.greetd().unwrap()).is_some_and(|c| runs_mandara(&c)));
    let plan = UninstallPlan::build(&s.root());
    assert_eq!(plan.goal, Goal::Kept);
    let mut runner = s.systemctl();
    let said = plan.perform(&s.root(), &mut runner).unwrap();
    assert!(said.contains(&format!("removed {INSTALLED_EXE}")) && said.contains("Your login screen stays SDDM."), "{said}");
    assert!(!runner.log.iter().any(|c| c.contains("able ")), "{:?}", runner.log);
    assert_eq!(s.shown().as_deref(), Some("sddm"));
    s.clean();
    // Never installed: nothing to do, and root isn't needed.
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").file(GREETD_CONFIG, AGREETY_CONFIG);
    let plan = UninstallPlan::build(&s.root());
    assert!(!plan.changes() && plan.describe().contains("isn't installed"));
}

/// The old one can't be switched on: Mandara Login keeps working.
#[test]
fn a_failed_switch_leaves_mandara_login_working() {
    for fail_on in ["systemctl disable greetd.service", "systemctl enable sddm.service"] {
        let s = System::new();
        s.manager("sddm", "sddm.service").file(GREETD_CONFIG, AGREETY_CONFIG).enable("sddm.service").switch(MANDARA);
        let before = s.greetd();
        let err = UninstallPlan::build(&s.root()).perform(&s.root(), &mut Systemctl { fail_on: Some(fail_on), ..s.systemctl() }).unwrap_err();
        assert!(err.contains("Mandara Login is still your login screen"), "{err}");
        assert!(manager::mandara_selected(&s.root()) && s.greetd() == before, "{fail_on}");
        assert!(s.there(INSTALLED_EXE) && s.there(console_unit::DROPIN) && !s.there(AT_BOOT));
    }
    // Enabled, but it didn't become the login screen.
    struct Ignores(Systemctl);
    impl Runner for Ignores {
        fn run(&mut self, argv: &[String]) -> Result<(), String> {
            if argv.join(" ") == "systemctl enable sddm.service" { Ok(()) } else { self.0.run(argv) }
        }
    }
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    let err = UninstallPlan::build(&s.root()).perform(&s.root(), &mut Ignores(s.systemctl())).unwrap_err();
    assert!(err.contains("isn't the system's login screen") && manager::mandara_selected(&s.root()), "{err}");
}

/// Someone switched while the plan was shown.
#[test]
fn an_outdated_plan_changes_nothing() {
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("sddm.service").switch(MANDARA);
    let plan = UninstallPlan::build(&s.root());
    s.switch("gdm");
    let err = plan.perform(&s.root(), &mut s.systemctl()).unwrap_err();
    assert!(err.contains("nothing was changed") && s.shown().as_deref() == Some("gdm"), "{err}");
}

/// A drop-in that can't be removed never keeps the old login screen from
/// coming back.
#[test]
fn a_stuck_drop_in_is_only_reported() {
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    let plan = UninstallPlan::build(&s.root());
    s.gone(console_unit::DROPIN).file(&format!("{}/stuck", console_unit::DROPIN), "");
    let said = plan.perform(&s.root(), &mut s.systemctl()).unwrap();
    assert!(said.contains("warning: couldn't remove greetd's console drop-in"), "{said}");
    assert_eq!(s.shown().as_deref(), Some("sddm"));
}

/// Mandara's keyring lines leave greetd's PAM file; the rest stays.
#[test]
fn keyring_lines_go() {
    const PAM: &str = "#%PAM-1.0\nauth       required     pam_securetty.so\nauth       include      system-local-login\naccount    include      system-local-login\nsession    include      system-local-login\n";
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").file("/etc/pam.d/greetd", PAM).file("/usr/lib/security/pam_gnome_keyring.so", "").bins(&["gnome-keyring-daemon"]).switch(MANDARA);
    KeyringPlan::build(&s.root(), Action::Add).perform(&s.root()).unwrap();
    assert_ne!(s.root().read("/etc/pam.d/greetd").as_deref(), Some(PAM));
    s.uninstall();
    assert_eq!(s.root().read("/etc/pam.d/greetd").as_deref(), Some(PAM));
    assert_eq!(s.shown().as_deref(), Some("sddm"), "the keyring's own backup is no switch");
    s.clean();
}

/// NixOS, and a greetd service with settings of its own: the system's
/// configuration decides, and nothing is touched.
#[test]
fn a_login_screen_the_system_chooses_is_left_alone() {
    let s = System::new();
    let own = "/nix/store/a-greetd.toml";
    s.file(own, &format!("[default_session]\ncommand = \"{}\"\n", Kiosk::Cage.command(Path::new(INSTALLED_EXE)))).file("/usr/lib/systemd/system/greetd.service", &format!("[Service]\nExecStart=greetd --config {own}\n")).enable(GREETD_UNIT);
    let plan = UninstallPlan::build(&s.root());
    assert!(plan.fixed && !plan.errors.is_empty() && plan.describe().contains("change the login screen there"), "{}", plan.describe());
    assert!(plan.perform(&s.root(), &mut s.systemctl()).is_err());
}

#[test]
fn refuses_without_root() {
    if crate::install::is_root() {
        return;
    }
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    let err = UninstallPlan::build(&s.root()).execute(&s.root(), &mut s.systemctl()).unwrap_err();
    assert!(err.contains("nothing was changed") && manager::mandara_selected(&s.root()), "{err}");
}
