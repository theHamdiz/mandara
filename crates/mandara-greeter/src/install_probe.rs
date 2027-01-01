//! Mandara Login's state for `mandara install`, asked in-process: whether
//! it is the login screen, whether its installed copy is out of date, and
//! what `greeter use mandara` / `greeter keyring-unlock` / `greeter
//! power-rule` would change.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mandara_install::{LoginProbe, LoginRemoval};

use crate::install::Kiosk;
use crate::keyring_pam::{Action, KeyringPlan};
use crate::manager::{self, MANDARA, SwitchPlan, SysRoot};
use crate::power_rule::PowerRulePlan;
use crate::uninstall::UninstallPlan;

/// greetd's unit name without `.service`, as `display-manager.service`
/// points to it.
const GREETD: &str = "greetd";

/// How long a shell asked to quit may take to be gone.
const SHELL_EXIT_WAIT: Duration = Duration::from_secs(5);
/// Between two looks whether it is.
const SHELL_EXIT_LOOK: Duration = Duration::from_millis(50);

/// Waits until no shell answers at `socket` any more (at most `limit`), so
/// nothing it had still under way comes after what follows.
fn wait_for_exit(socket: &Path, limit: Duration) {
    let end = Instant::now() + limit;
    while UnixStream::connect(socket).is_ok() && Instant::now() < end {
        std::thread::sleep(SHELL_EXIT_LOOK);
    }
}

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

    fn removal(&self) -> LoginRemoval {
        let plan = UninstallPlan::build(&SysRoot::system());
        match (plan.errors.is_empty(), plan.fixed) {
            (false, true) => LoginRemoval::System(plan.errors.join(" ")),
            (false, false) => LoginRemoval::Blocked(plan.errors.join(" ")),
            (true, _) if plan.changes() => LoginRemoval::Ready(plan.describe()),
            (true, _) => LoginRemoval::Nothing,
        }
    }

    fn restore_desktop(&self) -> Result<Vec<String>, String> {
        wait_for_exit(&mandara_config::paths::ipc_socket(), SHELL_EXIT_WAIT);
        let unsure = mandara_services::plasma_osd::restore().map_err(|err| mandara_i18n::tf("Plasma's own volume and brightness pills could not be turned back on ({error}). Mandara is still installed: run the uninstall again.", &[("error", &format!("{err:#}"))]))?;
        let mut look: Vec<String> = mandara_services::leaving::give_everything_back().into_iter().map(|error| mandara_i18n::tf("Something Mandara changed in another app couldn't be put back: {error}", &[("error", &error)])).collect();
        look.extend(unsure.map(|at| {
            mandara_i18n::tf(
                "Mandara's list of the settings it changed ({record}) can't be read. If Plasma's own volume and brightness pills stay away, delete the line Enabled=false under [OSD] in {file}.",
                &[("record", &at.record.display()), ("file", &at.file.display())],
            )
        }));
        Ok(look)
    }

    fn remove_downloads(&self) -> Vec<String> {
        mandara_services::leaving::remove_downloaded_themes()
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
