//! Every way back from Mandara Login, in fixture trees: switched there with
//! the real switch plans, taken back with the uninstall, and looked at as
//! the next boot would find it. No test touches the running system.

use super::*;
use crate::install::Kiosk;
use crate::manager::{RestorePlan, SwitchPlan};
use std::path::PathBuf;

const AGREETY_CONFIG: &str = "# my greetd settings\n[terminal]\nvt = 2\n\n[default_session]\ncommand = \"agreety --cmd /bin/sh\"\nuser = \"_greetd\"\n";

/// What `greeter install` records.
const RECORD: &str = "/var/lib/mandara-greeter-backups/previous-dm";

/// The command greetd runs for Mandara Login.
fn mandara() -> String {
    Kiosk::Cage.command(Path::new(INSTALLED_EXE))
}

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

    /// `greeter install --apply`, which makes no backup folder: it records
    /// the login manager it finds, and greetd's settings beside them.
    fn install(&self) -> &System {
        let (before, root) = (self.greetd(), self.root());
        if let Some(text) = before.as_deref().filter(|text| !text.starts_with(MARKER)) {
            self.file(&install_backup(), text);
        }
        if let Some(dm) = self.shown().filter(|dm| dm != GREETD) {
            self.file(RECORD, &format!("{dm}\n"));
            self.systemctl().run(&service_command(&root, "disable", &unit_of(&dm))).unwrap();
            self.enable(GREETD_UNIT);
        }
        keep_files(root.base()).unwrap();
        self.file(INSTALLED_EXE, "").file(GREETD_CONFIG, &crate::install::render_greetd_config(before.as_deref(), &mandara(), "greeter"))
    }

    /// `greeter restore <which> --apply`.
    fn restore(&self, which: &str) -> &System {
        RestorePlan::build(&self.root(), which).unwrap().perform(&self.root(), true, &mut self.systemctl()).unwrap();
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
        for (all, path) in rules.lines().filter_map(|l| l.strip_prefix("R! ").map(|p| (true, p)).or_else(|| l.strip_prefix("r! ").map(|p| (false, p)))) {
            let p = self.root().path(path);
            match (p.is_dir(), all) {
                (true, true) => std::fs::remove_dir_all(p).unwrap(),
                (true, false) => drop(std::fs::remove_dir(p)),
                (false, _) => drop(std::fs::remove_file(p)),
            }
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
            assert!(plan.describe().contains(&format!("After the next restart: {}\n  That is the one you used before Mandara Login.", m.name)), "{}", plan.describe());
            let said = s.uninstall();
            assert!(said.contains(&format!("{} is your login screen again from the next restart.", m.name)), "{said}");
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
    assert!(plan.describe().contains("After the next restart: SDDM\n  GDM, which you used before, isn't installed any more."), "{}", plan.describe());
    assert!(s.uninstall().contains("SDDM is your login screen from the next restart."));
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
    assert!(plan.describe().contains("SDDM\n  There is no record"), "{}", plan.describe());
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
    assert!(plan.describe().contains("There was no login screen before"), "{}", plan.describe());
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
    assert!(said.contains("From the next restart you log in on the text console."), "{said}");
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
    assert!(said.contains("removed at the next restart"), "{said}");
    assert!(s.there(INSTALLED_EXE) && s.there(NIRI_GREETER_KDL));
    let rules = s.root().read(AT_BOOT).unwrap();
    assert!(rules.lines().filter(|l| !l.starts_with('#')).all(|l| l.starts_with("R! /") || l.starts_with("r! /")), "only while booting: {rules}");
    assert!(rules.contains(INSTALLED_EXE) && rules.ends_with(&format!("r! {AT_BOOT}\n")));
    assert!(rules.contains(&format!("r! {ROOT_COPIES}\n")), "and the folder it leaves empty: {rules}");
    // Installed again before that boot: it isn't removed after all.
    s.switch(MANDARA).boot();
    assert!(!s.there(AT_BOOT) && s.there(INSTALLED_EXE) && manager::mandara_selected(&s.root()));
    // Nothing would remove it: say how.
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA).gone(&format!("/usr/lib/systemd/system/{TMPFILES_UNIT}"));
    let said = s.uninstall();
    assert!(said.contains("After the next restart, remove them with: sudo rm -r /usr/local/lib/mandara/mandara-greeter"), "{said}");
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
    assert!(said.contains(&format!("Removed {INSTALLED_EXE}")) && said.contains("Your login screen stays as it is."), "{said}");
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
    assert!(err.contains("Nothing was changed") && s.shown().as_deref() == Some("gdm"), "{err}");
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
    assert!(said.contains(&format!("Warning: Couldn't remove {}", console_unit::DROPIN)), "{said}");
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
    assert!(plan.fixed && !plan.errors.is_empty() && plan.describe().contains("Change it there"), "{}", plan.describe());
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
    assert!(err.contains("Nothing was changed") && manager::mandara_selected(&s.root()), "{err}");
}

/// A new `greeter install` counts, not the switches before an uninstall.
#[test]
fn an_install_after_an_uninstall_goes_by_its_own_record() {
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("sddm.service").switch(MANDARA);
    s.uninstall();
    // Another one is chosen without Mandara, which then is installed again.
    s.systemctl().run(&["systemctl".into(), "disable".into(), "sddm.service".into()]).unwrap();
    s.enable("gdm.service").install();
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("gdm"));
    s.clean();
    // The same without an uninstall in between.
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("sddm.service").switch(MANDARA).switch("gdm").install();
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("gdm"));
    s.clean();
    // Nothing to record the second time (the text login): GDM from before
    // the uninstall isn't taken for the one used last.
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("gdm.service").switch(MANDARA);
    s.uninstall();
    s.systemctl().run(&["systemctl".into(), "disable".into(), "gdm.service".into()]).unwrap();
    assert_eq!(s.greetd(), None);
    s.enable(GREETD_UNIT).install();
    let goal = UninstallPlan::build(&s.root()).goal;
    assert!(!matches!(&goal, Goal::Back(place) if place.unit == "gdm.service"), "{goal:?}");
}

/// An uninstall that was restored never happened: what led to Mandara Login
/// still counts, `greeter install`'s record included.
#[test]
fn a_restored_uninstall_forgets_nothing() {
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("sddm.service").switch(MANDARA);
    for _ in 0..2 {
        s.uninstall();
        assert_eq!(s.shown().as_deref(), Some("sddm"));
        s.restore("latest");
        assert!(manager::mandara_selected(&s.root()));
    }
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("gdm.service").install();
    s.uninstall();
    assert!(!s.there(RECORD));
    s.restore("latest");
    assert_eq!(s.root().read(RECORD).as_deref(), Some("gdm\n"));
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("gdm"));
    s.clean();
}

/// A greeter that is gone isn't there because its wrapper is.
#[test]
fn a_greeter_gone_from_behind_its_wrapper_is_not_brought_back() {
    for command in ["cage -s -- /usr/bin/my-greeter", "env GTK_THEME=dark cage -m last -- my-greeter --big", "dbus-run-session -- cage my-greeter", "/usr/bin/my-greeter", "env -u DISPLAY -- A=b /usr/bin/cage -s regreet"] {
        let program = if command.ends_with("regreet") { "regreet" } else { "my-greeter" };
        let setup = || {
            let s = System::new();
            s.bins(&[program, "env", "dbus-run-session"]).manager("sddm", "sddm.service").file(GREETD_CONFIG, &format!("[default_session]\ncommand = \"{command}\"\n")).enable(GREETD_UNIT).switch(MANDARA);
            s
        };
        let s = setup();
        s.uninstall();
        assert_eq!((s.shown().as_deref(), s.greetd().as_deref().and_then(command_of).as_deref()), (Some("greetd"), Some(command)));
        let s = setup();
        s.gone(&format!("/usr/bin/{program}"));
        s.uninstall();
        assert_eq!(s.shown().as_deref(), Some("sddm"), "{command}");
        // The wrapper itself can be gone, too.
        if command.contains("cage") {
            let s = setup();
            s.gone("/usr/bin/cage");
            s.uninstall();
            assert_eq!(s.shown().as_deref(), Some("sddm"), "{command}");
        }
    }
}

/// However greetd's settings write the table, what is written parses; where
/// the command can't be replaced, the whole file comes back.
#[test]
fn any_spelling_of_the_settings_stays_valid() {
    let quoted = "[terminal]\nvt = 1\n\n['default_session'] # mine\n'command' = \"tuigreet\"\nuser = \"greeter\"\n";
    let s = System::new();
    s.bins(&["tuigreet"]).file(GREETD_CONFIG, quoted).enable(GREETD_UNIT).switch(MANDARA);
    s.file(GREETD_CONFIG, &format!("{}\n[initial_session]\ncommand = \"sway\"\nuser = \"me\"\n", s.greetd().unwrap()));
    s.uninstall();
    let now = s.greetd().unwrap();
    assert!(now.contains("['default_session'] # mine") && now.contains("[initial_session]"), "{now}");
    assert_eq!(command_of(&now).as_deref(), Some("tuigreet"));
    s.clean();
    for spelling in [format!("default_session = {{ command = '{}', user = \"greeter\" }}\n", mandara()), format!("default_session.command = '{}'\n", mandara())] {
        assert!(command_of(&spelling).is_some_and(|c| runs_mandara(&c)));
        // greetd with its own greeter, as it was; off, left alone; and with
        // nothing to put in its place.
        let s = System::new();
        s.bins(&["tuigreet"]).file(GREETD_CONFIG, quoted).enable(GREETD_UNIT).switch(MANDARA).file(GREETD_CONFIG, &spelling);
        s.uninstall();
        assert_eq!((s.shown().as_deref(), s.greetd().as_deref()), (Some("greetd"), Some(quoted)));
        let s = System::new();
        s.manager("sddm", "sddm.service").bins(&["agreety"]).enable("sddm.service").switch(MANDARA).file(GREETD_CONFIG, &spelling);
        let said = s.uninstall();
        assert!(said.contains("still names Mandara Login, and greetd is off"), "{said}");
        assert_eq!((s.shown().as_deref(), s.greetd().as_deref()), (Some("sddm"), Some(spelling.as_str())));
        let s = System::new();
        s.bins(&["tuigreet"]).file(GREETD_CONFIG, &spelling).enable(GREETD_UNIT);
        let plan = UninstallPlan::build(&s.root());
        assert!(plan.errors.iter().any(|e| e.contains("can't be changed safely")), "{:?}", plan.errors);
        assert!(plan.perform(&s.root(), &mut s.systemctl()).is_err() && s.greetd().as_deref() == Some(spelling.as_str()));
    }
    // What was there before had no command, and needs none: greetd is off.
    let bare = "[terminal]\nvt = 3\n";
    let s = System::new();
    s.manager("sddm", "sddm.service").file(GREETD_CONFIG, bare).enable("sddm.service").switch(MANDARA);
    s.uninstall();
    assert_eq!((s.shown().as_deref(), s.greetd().as_deref()), (Some("sddm"), Some(bare)));
}

/// Until the restart greetd runs Mandara Login, however often the uninstall
/// runs and whatever was chosen meanwhile.
#[test]
fn another_uninstall_before_the_restart_keeps_the_files() {
    let setup = || {
        let s = System::new();
        s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
        s
    };
    let uninstall = |s: &System| UninstallPlan::build(&s.root()).perform(&s.root(), &mut s.systemctl()).unwrap();
    let s = setup();
    uninstall(&s);
    let rules = s.root().read(AT_BOOT);
    let plan = UninstallPlan::build(&s.root());
    assert!(!plan.changes() && plan.describe().contains("uninstalled already"), "{}", plan.describe());
    assert!(uninstall(&s).contains("uninstalled already"));
    assert!(s.there(INSTALLED_EXE) && s.there(NIRI_GREETER_KDL) && s.root().read(AT_BOOT) == rules);
    // One more file than the first time: it waits as well.
    s.file(HYPRLAND_GREETER_CONF, "");
    uninstall(&s);
    assert!(s.there(HYPRLAND_GREETER_CONF) && s.there(INSTALLED_EXE));
    s.boot();
    s.clean();
    // Nothing removes them at a boot, which empties /run.
    let s = setup();
    s.gone(&format!("/usr/lib/systemd/system/{TMPFILES_UNIT}"));
    uninstall(&s);
    assert!(uninstall(&s).contains("sudo rm -r") && s.there(INSTALLED_EXE));
    s.gone(WAITING);
    uninstall(&s);
    s.clean();
    // Switched to another one just now: greetd still runs.
    let s = setup();
    s.switch("sddm").file(&format!("{GREETD_RUNS}/cgroup.procs"), "1\n");
    assert!(uninstall(&s).contains("removed at the next restart") && s.there(INSTALLED_EXE));
}

/// Away from Mandara Login and back while the plan was shown: everything
/// looks the same, but another login screen was the last one before it.
#[test]
fn a_switch_away_and_back_outdates_the_plan() {
    let s = System::new();
    s.manager("sddm", "sddm.service").manager("gdm", "gdm.service").enable("sddm.service").switch(MANDARA);
    let plan = UninstallPlan::build(&s.root());
    let before = (s.greetd(), s.shown());
    s.switch("gdm").switch(MANDARA);
    assert_eq!((s.greetd(), s.shown()), before);
    let err = plan.perform(&s.root(), &mut s.systemctl()).unwrap_err();
    assert!(err.contains("Nothing was changed") && manager::mandara_selected(&s.root()), "{err}");
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("gdm"));
}

/// The uninstall's backup holds greetd's console drop-in too.
#[test]
fn restoring_brings_the_console_drop_in_back() {
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    let text = s.root().read(console_unit::DROPIN);
    assert!(text.is_some());
    s.uninstall();
    assert!(!s.there(console_unit::DROPIN));
    s.restore("latest");
    assert_eq!(s.root().read(console_unit::DROPIN), text);
    // Also when it is all there is to change.
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").file(console_unit::DROPIN, text.as_deref().unwrap());
    s.uninstall();
    assert!(!s.there(console_unit::DROPIN));
    s.restore("latest");
    assert!(manager::backups(&s.root()).len() == 1 && !s.there(console_unit::DROPIN), "SDDM is the login screen: it goes again");
}

/// Lines or a rule that can't be taken out are named, and the rest is done.
#[test]
fn what_cannot_be_cleaned_up_is_said() {
    let broken = format!("#%PAM-1.0\n{}\nauth include system-local-login\n", keyring_pam::BEGIN);
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA).file("/etc/pam.d/greetd", &broken);
    let plan = UninstallPlan::build(&s.root());
    assert!(plan.describe().contains("Warning: Couldn't take Mandara's lines out of /etc/pam.d/greetd"), "{}", plan.describe());
    let said = s.uninstall();
    assert!(said.contains("Warning: Couldn't take Mandara's lines out of /etc/pam.d/greetd"), "{said}");
    assert_eq!((s.shown().as_deref(), s.root().read("/etc/pam.d/greetd")), (Some("sddm"), Some(broken)));
    // Nothing of Mandara's is in the way: nothing to say.
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    assert!(!UninstallPlan::build(&s.root()).keyring.errors.is_empty() && !s.uninstall().contains("Warning"));
    // FreeBSD's power-button rule: one that can't be read (a folder here)
    // is named, someone else's isn't Mandara's to remove.
    let s = System::new();
    s.file(&format!("{}/x", power_rule::RULE_PATH), "");
    let root = s.root().as_freebsd();
    assert!(UninstallPlan::build(&root).warnings.iter().any(|w| w.contains(power_rule::RULE_PATH)));
    let s = System::new();
    s.file(power_rule::RULE_PATH, "// mine\n");
    assert_eq!(UninstallPlan::build(&s.root().as_freebsd()).warnings, Vec::<String>::new());
}

/// The text login that was turned on is turned off again by a restore; no
/// other service command gets into one that way.
#[test]
fn the_text_login_can_be_undone() {
    let s = System::new();
    s.switch(MANDARA).gone(&format!("/etc/systemd/system/getty.target.wants/{GETTY}"));
    s.uninstall();
    assert_eq!(s.shown(), None);
    let id = manager::backups(&s.root()).pop().unwrap();
    let plan = RestorePlan::build(&s.root(), "latest").unwrap();
    assert_eq!(plan.commands.iter().map(|c| c.join(" ")).collect::<Vec<_>>(), ["systemctl disable getty@tty1.service", "systemctl enable greetd.service"]);
    assert!(plan.describe().contains("Undoes the uninstall of Mandara Login."));
    plan.perform(&s.root(), true, &mut s.systemctl()).unwrap();
    assert!(manager::mandara_selected(&s.root()));
    let manifest = format!("{}/{id}/{}", manager::BACKUP_DIR, manager::MANIFEST);
    let text = s.root().read(&manifest).unwrap();
    for (from, to) in [(GETTY, "sshd.service"), (GETTY, "getty@tty2.service"), ("\"disable\", \"getty", "\"mask\", \"getty"), ("target = \"uninstall\"", "target = \"sddm\"")] {
        let changed = text.replace(from, to);
        assert_ne!(changed, text, "{from}");
        s.file(&manifest, &changed);
        let err = RestorePlan::build(&s.root(), &id).unwrap_err();
        assert!(err.contains("unexpected undo command"), "{err}");
    }
}

/// The backup's manifest is written last, and is a part of the switch: when
/// that fails, everything goes back.
#[test]
fn an_unwritable_manifest_rolls_everything_back() {
    struct Full(Systemctl);
    impl Runner for Full {
        fn run(&mut self, argv: &[String]) -> Result<(), String> {
            // In the way of the manifest's new text.
            let id = manager::backups(&self.0.root).pop().unwrap();
            std::fs::create_dir_all(self.0.root.path(&format!("{}/{id}/manifest.mandara-new/x", manager::BACKUP_DIR))).unwrap();
            self.0.run(argv)
        }
    }
    let s = System::new();
    s.manager("sddm", "sddm.service").file(GREETD_CONFIG, AGREETY_CONFIG).enable("sddm.service").switch(MANDARA);
    let before = s.greetd();
    let mut runner = Full(s.systemctl());
    let err = UninstallPlan::build(&s.root()).perform(&s.root(), &mut runner).unwrap_err();
    assert!(err.contains("manifest") && err.contains("everything was put back"), "{err}");
    assert_eq!(runner.0.log, ["systemctl disable greetd.service", "systemctl enable sddm.service", "systemctl disable sddm.service", "systemctl enable greetd.service"]);
    assert!(manager::mandara_selected(&s.root()) && s.greetd() == before && s.there(console_unit::DROPIN) && !s.there(AT_BOOT));
    // Its backup stays readable, and doesn't count as an uninstall.
    assert!(RestorePlan::build(&s.root(), "latest").is_ok());
    s.uninstall();
    assert_eq!(s.shown().as_deref(), Some("sddm"));
    s.clean();
}

/// pacman removes other login screens in the same go: none of them is
/// brought back. While Mandara stays, nothing happens.
#[test]
fn a_login_screen_that_leaves_with_mandara_is_not_brought_back() {
    let regreet = "[default_session]\ncommand = \"cage -s -- regreet\"\nuser = \"greeter\"\n";
    let s = System::new();
    s.bins(&["regreet", "tuigreet"]).manager("sddm", "sddm.service").manager("lightdm", "lightdm.service").file("/usr/share/xgreeters/gtk.desktop", "").file(GREETD_CONFIG, regreet).enable(GREETD_UNIT).switch(MANDARA);
    // Arch's /lib is a link.
    std::os::unix::fs::symlink("usr/lib", s.root().path("/lib")).unwrap();
    let goal = |files: &[&str]| package_removal(s.root(), &files.join("\n")).map(|root| UninstallPlan::build(&root).goal);
    let shown = |files: &[&str]| match goal(files) {
        Some(Goal::Back(place) | Goal::Instead { place, .. }) => place.name,
        other => format!("{other:?}"),
    };
    let sddm = "usr/lib/systemd/system/sddm.service";
    assert_eq!(goal(&["usr/bin/regreet"]), None, "Mandara stays");
    assert_eq!(goal(&[]), None);
    assert_eq!(shown(&[PACKAGED_EXE]), "greetd · ReGreet");
    assert_eq!(shown(&[PACKAGED_EXE, "usr/bin/regreet"]), "SDDM");
    assert_eq!(shown(&["usr/bin/cage", PACKAGED_EXE]), "SDDM", "what it runs in leaves");
    assert_eq!(shown(&[PACKAGED_EXE, "usr/bin/regreet", sddm]), "LightDM");
    assert_eq!(shown(&[PACKAGED_EXE, "usr/bin/regreet", sddm, "usr/share/xgreeters/gtk.desktop"]), "greetd · tuigreet");
    assert!(matches!(goal(&[PACKAGED_EXE, "usr/bin/greetd", "usr/lib/systemd/system/greetd.service", sddm, "usr/lib/systemd/system/lightdm.service"]), Some(Goal::Text { .. })));
    // Carried out the same way.
    let root = package_removal(s.root(), &[PACKAGED_EXE, "usr/bin/regreet"].join("\n")).unwrap();
    UninstallPlan::build(&root).perform(&root, &mut s.systemctl()).unwrap();
    assert_eq!(s.shown().as_deref(), Some("sddm"));
}

/// pacman tells its hook only about the files it asks for: all a login
/// screen Mandara knows needs.
#[test]
fn pacmans_hook_asks_for_every_login_screen() {
    let hook = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/arch/mandara-login.hook")).unwrap();
    let targets: Vec<&str> = hook.lines().filter_map(|l| l.strip_prefix("Target = ")).collect();
    let asked = |path: &str| {
        targets.iter().any(|t| {
            let mut parts = t.split('*');
            let mut rest = path.strip_prefix(parts.next().unwrap_or_default());
            let parts: Vec<&str> = parts.collect();
            for (i, part) in parts.iter().enumerate() {
                rest = rest.and_then(|r| if i + 1 == parts.len() { r.ends_with(part).then_some("") } else { r.split_once(part).map(|(_, r)| r) });
            }
            rest == Some("")
        })
    };
    assert!(asked(PACKAGED_EXE) && asked("usr/bin/greetd") && asked("usr/bin/cage") && asked("usr/share/xgreeters/gtk.desktop") && asked("usr/lib/systemd/system/ly@.service"));
    assert!(!asked("usr/bin/mandara-agent") && !asked("usr/bin/bash"));
    for m in MANAGERS.iter().filter(|m| !m.is_mandara()) {
        for unit in m.units {
            assert!(asked(&format!("usr/lib/systemd/system/{unit}")), "{unit}");
        }
        for binary in m.binaries.iter().filter(|_| m.kind == Kind::GreetdGreeter) {
            assert!(asked(&format!("usr/bin/{binary}")), "{binary}");
        }
    }
}

/// greetd runs a package's own program, which goes at once.
#[test]
fn a_packages_program_asks_for_a_restart() {
    let s = System::new();
    s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
    assert_eq!(UninstallPlan::build(&s.root()).restart_first(), None, "its own copy stays");
    s.gone(INSTALLED_EXE);
    assert!(UninstallPlan::build(&s.root()).restart_first().is_some_and(|note| note.starts_with("Restart the computer")));
    s.uninstall();
    assert_eq!(UninstallPlan::build(&s.root()).restart_first(), None);
}

/// The plan and its outcome are in the user's language.
#[test]
fn the_uninstall_speaks_every_language() {
    for lang in mandara_i18n::Lang::ALL.into_iter().filter(|l| *l != mandara_i18n::Lang::En) {
        let s = System::new();
        s.manager("sddm", "sddm.service").enable("sddm.service").switch(MANDARA);
        mandara_i18n::with_language(Some(lang), || {
            let plan = UninstallPlan::build(&s.root());
            let text = format!("{}{}{}", plan.describe(), plan.perform(&s.root(), &mut s.systemctl()).unwrap(), choose_another());
            for english in ["Uninstall ", "login screen", "restart", "Would", "Changed", "backed up", "Service"] {
                assert!(!text.contains(english), "{}: {english}: {text}", lang.code());
            }
        });
    }
}
