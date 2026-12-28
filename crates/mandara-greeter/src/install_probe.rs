//! Mandara Login's state for `mandara install`, asked in-process: whether
//! it is the login screen, whether its installed copy is out of date, and
//! what `greeter use mandara` / `greeter keyring-unlock` / `greeter
//! power-rule` would change.

use std::path::{Path, PathBuf};

use mandara_install::LoginProbe;

use crate::install::Kiosk;
use crate::keyring_pam::{Action, KeyringPlan};
use crate::manager::{self, MANDARA, SwitchPlan, SysRoot};
use crate::power_rule::PowerRulePlan;

/// greetd's unit name without `.service`, as `display-manager.service`
/// points to it.
const GREETD: &str = "greetd";

/// [`LoginProbe`] on the real system.
pub struct InstallerProbe;

impl InstallerProbe {
    fn plan(exe: &Path) -> Result<SwitchPlan, String> {
        Self::plan_in(&SysRoot::system(), exe, &crate::same_copy::same_contents)
    }

    fn plan_in(root: &SysRoot, exe: &Path, same_contents: &dyn Fn(&Path, &Path) -> bool) -> Result<SwitchPlan, String> {
        let detection = manager::detect(root);
        // Compare the installed command against the compositor greetd runs now,
        // not against a hard-coded cage: a Niri or Hyprland login is stale when
        // it still runs an older command of *that* kiosk.
        let kiosk = detection
            .greetd
            .command
            .as_deref()
            .and_then(Kiosk::in_command)
            .unwrap_or(Kiosk::Cage);
        SwitchPlan::build_with(root, MANDARA, kiosk, PathBuf::from(exe), same_contents)
    }
}

impl LoginProbe for InstallerProbe {
    fn active(&self) -> bool {
        let d = manager::detect(&SysRoot::system());
        d.display_manager.as_deref() == Some(GREETD) && d.active == Some(MANDARA)
    }

    fn outdated(&self, exe: &Path) -> bool {
        // The login revisions are compared once per version and file
        // identity, not on every shell start or Studio visit.
        outdated_in(&SysRoot::system(), exe, &crate::same_copy::same_login)
    }

    fn switch_plan(&self, exe: &Path, after_packages: bool) -> String {
        match Self::plan(exe) {
            Ok(mut plan) => {
                if after_packages {
                    // What the installer installs first no longer blocks it.
                    let root = SysRoot::system();
                    let resolved: Vec<String> = manager::missing_for(&root, plan.target, plan.kiosk, plan.detection.family).iter().map(manager::Missing::describe).collect();
                    plan.errors.retain(|e| !resolved.contains(e));
                }
                plan.describe()
            }
            Err(e) => format!("error: {e}"),
        }
    }

    fn keyring_plan(&self) -> Option<String> {
        let plan = KeyringPlan::build(&SysRoot::system(), Action::Add);
        plan.changes().then(|| plan.describe())
    }

    fn power_rule_plan(&self) -> Result<Option<String>, String> {
        let plan = PowerRulePlan::build(&SysRoot::system(), Action::Add);
        if !plan.errors.is_empty() {
            return Err(plan.errors.join(" "));
        }
        Ok(plan.changes().then(|| plan.describe()))
    }
}

/// Whether Mandara Login on `root` runs something older than `exe`: an
/// older greetd command (one that flashes the console) or no console
/// drop-in, both read fresh without touching a binary, or else an
/// installed copy with another login screen (`same_login`). A package's own
/// root-owned binary run directly has no copy to fall behind.
pub(crate) fn outdated_in(root: &SysRoot, exe: &Path, same_login: &dyn Fn(&Path, &Path) -> bool) -> bool {
    let Ok(plan) = InstallerProbe::plan_in(root, exe, &|_, _| true) else { return false };
    // The system's own configuration keeps it up to date.
    if plan.detection.fixed(plan.target.kind) {
        return false;
    }
    if plan.console.is_some() || plan.detection.greetd.command.as_deref().is_some_and(|c| plan.kiosk.outdated_command(&plan.greeter, c)) {
        return true;
    }
    let copy = crate::install::INSTALLED_EXE;
    plan.already_active && plan.greeter == Path::new(copy) && !same_login(exe, &root.path(copy))
}
