//! `mandara greeter uninstall`: takes Mandara Login off a system and brings
//! back the login screen used before it. `mandara uninstall` runs it before
//! it removes the shell, and the distribution packages run it when they are
//! removed, so nobody is left with a login screen whose program is gone.
//!
//! Where it goes back to ([`Goal`]), from what the switches recorded
//! ([`earlier`]):
//!
//! 1. the login screen used right before Mandara Login, when it is still
//!    installed;
//! 2. else another one that is installed and would start;
//! 3. else (or when there was none before) the text login.
//!
//! greetd's settings get back the command they had, and keep everything
//! else in them; Mandara's keyring lines, power-button rule and console
//! drop-in go. A service that can't be switched rolls everything back, so
//! Mandara Login keeps working then. Your login screen's settings
//! (`/etc/mandara/greeter.toml`), its media folders and the switch backups
//! stay.
//!
//! Nothing is started or stopped. greetd may well be running Mandara Login
//! right now and starts it again after a logout, so its program stays until
//! the next boot, when systemd removes it ([`AT_BOOT`]), however often the
//! uninstall runs before that; installing Mandara Login again before it
//! keeps it ([`keep_files`]).
//!
//! A distribution package takes `/usr/bin/mandara` along, which greetd runs
//! directly then, and may take other login screens with it
//! ([`package_removal`]).

use std::fmt::Write as _;
use std::path::Path;

use mandara_config::admin::{ADMIN_EXE, BOOT_LOOK_EXE};
use mandara_i18n::{t, tf};

use crate::console_unit;
use crate::install::{BACKUP_SUFFIX, GREETD_CONFIG, HYPRLAND_GREETER_CONF, HYPRLAND_GREETER_LUA, INSTALLED_EXE, MARKER, NIRI_GREETER_KDL, PREVIOUS_DM_FILE, STATE_DIR, SYSTEM_LOCALES, previous_dm_path, read_previous_dm, under};
use crate::keyring_pam::{self, Action, KeyringPlan};
use crate::manager::{
    self, Backup, DEFAULT_GREETER_USER, Detection, FRESH_CONFIG_HEADER, FREEBSD_FRESH_CONFIG_VT, FRESH_CONFIG_VT, FileWrite, GREETD, GREETD_UNIT, Kind, MANAGERS, MANDARA, Manifest, Runner, SysRoot, command_words, greeter_in_command, manager_for_unit, runs_mandara, service_command, undo_command, unit_of, write_atomic,
};
use crate::power_rule::{self, PowerRulePlan};

/// The uninstall's name in its backup's manifest (no login manager has it,
/// so a later switch never takes it for one).
pub const BACKUP_TARGET: &str = "uninstall";
/// What systemd removes at the next boot.
pub const AT_BOOT: &str = "/etc/tmpfiles.d/mandara-login-uninstalled.conf";
/// Where the root-owned copies of Mandara are.
const ROOT_COPIES: &str = "/usr/local/lib/mandara";
/// The unit that reads [`AT_BOOT`].
const TMPFILES_UNIT: &str = "systemd-tmpfiles-setup.service";
/// Says that files wait for the next restart where nothing removes them
/// then: a boot empties this folder.
const WAITING: &str = "/var/run/mandara-login-uninstalled";
/// There while systemd runs greetd.
const GREETD_RUNS: &str = "/sys/fs/cgroup/system.slice/greetd.service";
/// The program a distribution package installs, as pacman names it.
const PACKAGED_EXE: &str = "usr/bin/mandara";
/// How to choose another login screen.
const HELP: &str = "https://github.com/theHamdiz/mandara/blob/main/docs/login-manager.md";
/// The file naming the one login manager Debian lets start.
const DEBIAN_DEFAULT: &str = "/etc/X11/default-display-manager";
/// The text login's unit on the first console.
const GETTY: &str = "getty@tty1.service";
/// Where LightDM finds the greeter it can't do without.
const LIGHTDM_GREETERS: [&str; 2] = ["/usr/share/xgreeters", "/usr/local/share/xgreeters"];
const LIGHTDM: &str = "lightdm";
/// greetd's own text greeter: what its sample settings run.
const AGREETY: &str = "agreety";

/// A login screen to go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Its unit (`sddm.service`, or greetd's).
    pub unit: String,
    /// What greetd runs, when it is a greetd greeter.
    pub command: Option<String>,
    pub name: String,
}

/// What the next boot shows instead of Mandara Login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Goal {
    /// Another login screen is chosen already.
    Kept,
    /// The one used before Mandara Login.
    Back(Place),
    /// Another installed one; `gone` names the one used before, when known.
    Instead { place: Place, gone: Option<String> },
    /// The text login: there was no login manager before, or (`gone`) none
    /// is left.
    Text { gone: Option<String>, before: bool },
}

/// How the system was before Mandara Login, as its switches recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Earlier {
    /// `display-manager.service` then (`None`: no login manager).
    unit: Option<String>,
    /// greetd's settings then (`None`: there were none, or nobody knows).
    config: Option<String>,
}

/// A change to greetd's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ConfigChange {
    previous: String,
    /// `None` removes the file.
    contents: Option<String>,
}

/// `greeter uninstall`, built from what is on disk.
#[derive(Debug)]
pub struct UninstallPlan {
    pub detection: Detection,
    pub goal: Goal,
    /// greetd's settings now.
    text: Option<String>,
    config: Option<ConfigChange>,
    commands: Vec<Vec<String>>,
    /// `undo[i]` reverses `commands[i]`.
    undo: Vec<Vec<String>>,
    console: Option<console_unit::Change>,
    keyring: KeyringPlan,
    power: PowerRulePlan,
    /// Mandara Login's own files that are there.
    files: Vec<String>,
    /// greetd may still be running them, whatever is chosen for the next
    /// boot: an uninstall before it left them, or greetd hasn't stopped.
    running: bool,
    /// The next boot removes all of them already.
    scheduled: bool,
    /// The system's own configuration chooses the login screen.
    pub fixed: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// `[default_session] command` of greetd settings.
fn command_of(text: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(text).ok()?;
    table.get("default_session")?.get("command")?.as_str().map(str::to_string)
}

/// Goes back through the switches, newest first, to the state the last one
/// to Mandara Login found; then to what `greeter install` recorded.
fn earlier(root: &SysRoot) -> Option<Earlier> {
    let recorded = recorded(root);
    for (id, dir) in manager::backup_dirs(root).iter().rev() {
        let Some(base) = dir.parent() else { continue };
        let Ok((manifest, copies)) = manager::read_backup(base, id) else { continue };
        // An update's refresh, a keyring or power-rule change: not a
        // switch. And one that was undone changed nothing.
        if manifest.undone || !manager::changes_login_screen(&manifest) {
            continue;
        }
        // Mandara Login was uninstalled since, so it came back with
        // `greeter install`: older switches tell nothing about that.
        if manifest.target == BACKUP_TARGET {
            break;
        }
        let unit = manifest.previous_unit.clone();
        if unit.as_deref().is_some_and(|u| !manager::plain_unit(u)) {
            continue;
        }
        let config = manifest.files.iter().zip(copies).find(|(f, _)| f.path == GREETD_CONFIG).map(|(_, copy)| copy);
        let greetd = unit.as_deref() == Some(GREETD_UNIT);
        let command = config.as_ref().and_then(Option::as_deref).and_then(command_of);
        let was_mandara = greetd && command.as_deref().is_some_and(runs_mandara);
        if manifest.target != MANDARA {
            // Away from Mandara Login, and back since: with `greeter
            // install`, which records what it finds, or a `greeter restore`
            // by an older version, which didn't note it. A switch between
            // two others means that Mandara Login came later, another way.
            if recorded.is_none() && greetd && (was_mandara || config.is_none()) {
                continue;
            }
            break;
        }
        if !was_mandara {
            return Some(Earlier { unit, config: config.flatten().filter(|text| !command_of(text).is_some_and(|c| runs_mandara(&c))) });
        }
    }
    recorded
}

/// How the system was before `greeter install`, as that recorded it.
fn recorded(root: &SysRoot) -> Option<Earlier> {
    let config = root.read(&install_backup()).filter(|text| !command_of(text).is_some_and(|c| runs_mandara(&c)));
    match read_previous_dm(root.base()) {
        Some(dm) => Some(Earlier { unit: Some(unit_of(&dm)), config }),
        None => config.map(|text| Earlier { unit: Some(GREETD_UNIT.into()), config: Some(text) }),
    }
}

/// greetd's settings as `greeter install` kept them.
fn install_backup() -> String {
    format!("{GREETD_CONFIG}.{BACKUP_SUFFIX}")
}

/// What `unit` (with greetd's `command`) is called.
fn name_of(unit: &str, command: Option<&str>) -> String {
    let stem = unit.trim_end_matches(".service");
    if unit != GREETD_UNIT {
        return manager_for_unit(stem).map_or(stem, |m| m.name).to_string();
    }
    match command.and_then(greeter_in_command).and_then(manager::find) {
        Some(m) => format!("greetd · {}", m.name),
        None => GREETD.into(),
    }
}

/// Whether `unit` is there (`ly@tty2.service` through its template).
fn unit_there(root: &SysRoot, unit: &str) -> bool {
    root.has_unit(unit) || unit.split_once('@').is_some_and(|(name, _)| root.has_unit(&format!("{name}@.service")))
}

/// Whether greetd can run `command` on `root`: its program, the greeter
/// behind a wrapper such as `cage`, and a greeter Mandara knows anywhere in
/// it are all there.
fn greeter_there(root: &SysRoot, command: &str) -> bool {
    if runs_mandara(command) || !(root.has_unit(GREETD_UNIT) || root.has_binary(GREETD)) {
        return false;
    }
    let words = command_words(command);
    let programs = manager::programs(&words);
    let known = greeter_in_command(command).and_then(manager::find);
    !programs.is_empty()
        && programs.iter().all(|p| root.has_program(p))
        && known.is_none_or(|m| command.split_whitespace().any(|w| m.binaries.contains(&w.rsplit('/').next().unwrap_or(w)) && root.has_program(w)))
}

/// The login screen `earlier` describes, when it still can be used
/// (`Err`: its name, when it can't).
fn place_of(root: &SysRoot, unit: &str, config: Option<&str>) -> Result<Place, String> {
    let command = if unit == GREETD_UNIT { config.and_then(command_of) } else { None };
    let name = name_of(unit, command.as_deref());
    let usable = if unit == GREETD_UNIT { command.as_deref().is_some_and(|c| greeter_there(root, c)) } else { unit_there(root, unit) && starts(root, unit) };
    if usable { Ok(Place { unit: unit.into(), command, name }) } else { Err(name) }
}

/// Whether the login manager `unit` can show anything: LightDM needs a
/// greeter of its own.
fn starts(root: &SysRoot, unit: &str) -> bool {
    !unit.starts_with(LIGHTDM) || LIGHTDM_GREETERS.iter().any(|dir| std::fs::read_dir(root.path(dir)).is_ok_and(|entries| entries.flatten().any(|e| !root.leaves(&e.path()))))
}

/// Another installed login screen that would start: display managers first,
/// then greetd's greeters (not its plain `agreety`: the text login gives
/// people their own shell).
fn another(root: &SysRoot) -> Option<Place> {
    // Debian's units check this file, and refuse to start when it names
    // another login manager.
    let allowed = root.read(DEBIAN_DEFAULT).and_then(|text| text.trim().rsplit('/').next().map(str::to_string)).filter(|name| !name.is_empty());
    let managers = MANAGERS.iter().filter(|m| m.kind == Kind::DisplayManager && allowed.as_deref().is_none_or(|name| m.binaries.contains(&name)));
    let installed = managers.filter_map(|m| m.units.iter().find(|u| root.has_unit(u) && starts(root, u)).map(|u| Place { unit: u.to_string(), command: None, name: m.name.into() }));
    let greeters = MANAGERS.iter().filter(|m| m.kind == Kind::GreetdGreeter && !m.is_mandara() && m.id != AGREETY && greeter_there(root, m.command));
    installed.chain(greeters.map(|m| Place { unit: GREETD_UNIT.into(), command: Some(m.command.into()), name: name_of(GREETD_UNIT, Some(m.command)) })).next()
}

/// greetd's settings with `command` in them, without the line that says
/// Mandara wrote them. `None` when that can't be done without changing or
/// breaking anything else in them.
fn with_command(root: &SysRoot, text: &str, command: &str) -> Option<String> {
    let vt = if root.freebsd() { FREEBSD_FRESH_CONFIG_VT } else { FRESH_CONFIG_VT };
    let body = match text.split_once('\n') {
        Some((first, rest)) if first.starts_with(MARKER) || first == FRESH_CONFIG_HEADER => rest.trim_start_matches('\n'),
        _ => text,
    };
    let new = manager::set_default_session_command_on(Some(body), command, DEFAULT_GREETER_USER, vt);
    manager::validate_greetd_rewrite(Some(body), &new, command).ok().map(|()| new)
}

/// greetd's settings as they were `then`; what someone changed in them
/// since stays, where it can.
fn put_back(root: &SysRoot, now: &str, then: &str) -> String {
    let (Some(ran), Some(runs)) = (command_of(now), command_of(then)) else { return then.into() };
    // `greeter install` wrote a file of its own; `greeter use` replaced
    // only the command.
    let vt = FRESH_CONFIG_VT;
    if now.starts_with(MARKER) || manager::set_default_session_command_on(Some(then), &ran, DEFAULT_GREETER_USER, vt) == now {
        return then.into();
    }
    with_command(root, now, &runs).unwrap_or_else(|| then.into())
}

/// Whether the text login is set to start on the first console.
fn getty_enabled(root: &SysRoot) -> bool {
    manager::UNIT_DIRS.iter().any(|dir| std::fs::symlink_metadata(root.path(&format!("{dir}/getty.target.wants/{GETTY}"))).is_ok())
}

/// Mandara Login's own files on `root`.
fn own_files(root: &SysRoot) -> Vec<String> {
    let packs = format!("{SYSTEM_LOCALES}/{}", mandara_i18n::packs::DIR);
    [INSTALLED_EXE, NIRI_GREETER_KDL, HYPRLAND_GREETER_CONF, HYPRLAND_GREETER_LUA, &packs].into_iter().filter(|f| std::fs::symlink_metadata(root.path(f)).is_ok()).map(str::to_string).collect()
}

/// Installed (again): nothing of it is removed at the next boot.
pub fn keep_files(root: &Path) -> Result<(), String> {
    for file in [AT_BOOT, WAITING] {
        match std::fs::remove_file(under(root, file)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{file}: {e}")),
            _ => {}
        }
    }
    Ok(())
}

/// Whether `undo` only turns the first console's text login off again,
/// which the uninstall backed up in `manifest` turned on: the one service
/// command of a backup that isn't about a login manager.
pub(crate) fn turned_on_text_login(root: &SysRoot, manifest: &Manifest, undo: &[String]) -> bool {
    !root.freebsd() && manifest.target == BACKUP_TARGET && manifest.new_unit.is_none() && undo == undo_command(root, "enable", GETTY)
}

/// `root` as pacman leaves it after removing `files` (one path per line,
/// without the leading `/`): what goes with them is no login screen to go
/// back to. `None` when Mandara itself stays.
pub fn package_removal(root: SysRoot, files: &str) -> Option<SysRoot> {
    files.lines().any(|f| f == PACKAGED_EXE).then(|| root.without(files.lines()))
}

/// What to do when a package goes and the login screen can't be changed
/// back: the removal goes on.
pub fn choose_another() -> String {
    tf("The login screen couldn't be changed back. Choose another one before you restart: {link}", &[("link", &HELP)])
}

/// [`AT_BOOT`]'s text for `files` and the folder they leave empty: `!`
/// rules run only while booting, and
/// the last one removes the file itself.
fn at_boot(files: &[String], emptied: Option<&str>) -> String {
    let mut text = String::from("# Written by `mandara greeter uninstall`: Mandara Login's files, kept until now\n# because the login screen that was still running needed them.\n");
    for file in files {
        let _ = writeln!(text, "R! {file}");
    }
    if let Some(folder) = emptied {
        let _ = writeln!(text, "r! {folder}");
    }
    let _ = writeln!(text, "r! {AT_BOOT}");
    text
}

impl UninstallPlan {
    pub fn build(root: &SysRoot) -> UninstallPlan {
        let detection = manager::detect(root);
        let text = root.read(GREETD_CONFIG);
        let selected = detection.display_manager.as_deref() == Some(GREETD) && detection.active == Some(MANDARA);
        let mut plan = UninstallPlan {
            goal: Goal::Kept,
            text,
            config: None,
            commands: Vec::new(),
            undo: Vec::new(),
            console: None,
            keyring: KeyringPlan::build(root, Action::Remove),
            power: PowerRulePlan::build(root, Action::Remove),
            files: own_files(root),
            running: false,
            scheduled: false,
            fixed: detection.fixed(Kind::GreetdGreeter),
            errors: Vec::new(),
            warnings: Vec::new(),
            detection,
        };
        let rules = root.read(AT_BOOT);
        plan.running = rules.is_some() || [WAITING, GREETD_RUNS].iter().any(|p| root.path(p).exists());
        plan.scheduled = rules.is_some_and(|rules| plan.files.iter().all(|f| rules.lines().any(|l| l.strip_prefix("R! ") == Some(f))));
        // Mandara's lines that can't be told apart are left alone, and its
        // rule that can't be read: said, as nothing else is in the way.
        if !plan.keyring.errors.is_empty() && [Some(&plan.keyring.path), plan.keyring.vendor.as_ref()].into_iter().flatten().any(|p| root.read(p).is_some_and(|text| text.contains(keyring_pam::BEGIN) || text.contains(keyring_pam::END))) {
            plan.warnings.push(lines_stay(&plan.keyring.path, &plan.keyring.errors.join("; ")));
        }
        if plan.power.previous.is_none() && !plan.power.errors.is_empty() {
            plan.warnings.push(not_removed(power_rule::RULE_PATH, &plan.power.errors.join("; ")));
        }
        if plan.fixed {
            if selected {
                let own = if plan.detection.greetd.path == GREETD_CONFIG { String::new() } else { format!(" ({})", plan.detection.greetd.path) };
                plan.errors.push(format!("{}{own}", t("Your system's own configuration chooses the login screen. Change it there.")));
            }
            return plan;
        }
        if plan.detection.display_manager.as_deref() == Some(GREETD)
            && let Some(e) = &plan.detection.greetd.error
        {
            plan.errors.push(tf("{path} can't be read as settings ({error}). Correct it first.", &[("path", &GREETD_CONFIG), ("error", e)]));
            return plan;
        }
        plan.console = console_unit::plan(root, None);
        let earlier = earlier(root);
        if selected {
            plan.goal = Self::goal(root, earlier.as_ref());
            plan.services(root);
        }
        plan.settings(root, earlier.as_ref());
        plan
    }

    fn goal(root: &SysRoot, earlier: Option<&Earlier>) -> Goal {
        let gone = match earlier {
            // People logged in on the text console before.
            Some(Earlier { unit: None, .. }) => return Goal::Text { gone: None, before: true },
            Some(Earlier { unit: Some(unit), config }) => match place_of(root, unit, config.as_deref()) {
                Ok(place) => return Goal::Back(place),
                Err(name) => Some(name),
            },
            None => None,
        };
        match another(root) {
            Some(place) => Goal::Instead { place, gone },
            None => Goal::Text { gone, before: false },
        }
    }

    /// The service commands for [`Self::goal`].
    fn services(&mut self, root: &SysRoot) {
        let mut service = |verb: &str, unit: &str| {
            self.commands.push(service_command(root, verb, unit));
            self.undo.push(undo_command(root, verb, unit));
        };
        match &self.goal {
            Goal::Kept => {}
            Goal::Back(place) | Goal::Instead { place, .. } => {
                if place.unit != GREETD_UNIT {
                    service("disable", GREETD_UNIT);
                    service("enable", &place.unit);
                }
            }
            Goal::Text { .. } => {
                service("disable", GREETD_UNIT);
                if !root.freebsd() && !getty_enabled(root) {
                    service("enable", GETTY);
                }
            }
        }
    }

    /// greetd's settings stop naming Mandara Login, also where greetd is
    /// off: it would run a program that isn't there, now (it is still
    /// running, and systemd starts it again when it ends) or some day.
    fn settings(&mut self, root: &SysRoot, earlier: Option<&Earlier>) {
        let Some(now) = self.text.clone().filter(|text| command_of(text).is_some_and(|c| runs_mandara(&c))) else { return };
        let then = earlier.and_then(|e| e.config.as_deref());
        let agreety = manager::find(AGREETY).filter(|_| root.has_binary(AGREETY));
        let contents = match (&self.goal, then) {
            (Goal::Instead { place: Place { command: Some(command), .. }, .. }, _) => with_command(root, &now, command).or_else(|| with_command(root, then?, command)),
            (_, Some(then)) => Some(put_back(root, &now, then)),
            (_, None) => agreety.and_then(|m| with_command(root, &now, m.command)),
        };
        let whole = contents.is_some() && contents.as_deref() == then;
        self.config = match contents {
            // The file as it was before, whatever was in it; or settings
            // that parse and run something else.
            Some(text) if !command_of(&text).map_or(!whole, |c| runs_mandara(&c)) => Some(ConfigChange { previous: now, contents: Some(text) }),
            // greetd needs a command from it at the next boot.
            _ if self.unit().as_deref() == Some(GREETD_UNIT) => {
                self.errors.push(tf("{path} can't be changed safely. Set another greeter in it yourself, then try again.", &[("path", &GREETD_CONFIG)]));
                None
            }
            None if now.starts_with(MARKER) || now.starts_with(FRESH_CONFIG_HEADER) => Some(ConfigChange { previous: now, contents: None }),
            _ => {
                self.warnings.push(tf("{path} still names Mandara Login, and greetd is off. Give it another greeter before you turn greetd on.", &[("path", &GREETD_CONFIG)]));
                None
            }
        };
    }

    /// Something of Mandara Login is here.
    pub fn changes(&self) -> bool {
        // polkit's rules can't be seen without root: not a reason by itself.
        self.goal != Goal::Kept || self.config.is_some() || self.console.is_some() || (!self.files.is_empty() && !self.scheduled) || self.keyring.changes() || (self.power.changes() && !self.power.unseen)
    }

    /// Whether the files have to outlive this boot: greetd runs them.
    fn in_use(&self) -> bool {
        self.goal != Goal::Kept || self.running
    }

    /// There is nothing (left) to do.
    fn nothing(&self) -> &'static str {
        if self.files.is_empty() { t("Mandara Login isn't installed; nothing to change.") } else { t("Mandara Login is uninstalled already. Its last files go at the next restart.") }
    }

    /// What the next boot shows, in one line.
    fn outcome(&self) -> String {
        match &self.goal {
            Goal::Kept => t("Your login screen stays as it is.").into(),
            Goal::Back(place) => tf("{name} is your login screen again from the next restart.", &[("name", &place.name)]),
            Goal::Instead { place, .. } => tf("{name} is your login screen from the next restart.", &[("name", &place.name)]),
            Goal::Text { .. } => t("From the next restart you log in on the text console.").into(),
        }
    }

    /// The running login screen's program goes with its package: greetd
    /// can't start it again after a logout.
    pub fn restart_first(&self) -> Option<&'static str> {
        (self.goal != Goal::Kept && !self.files.iter().any(|f| f == INSTALLED_EXE)).then(|| t("Restart the computer instead of logging out: the login screen that is still running is removed with the package."))
    }

    pub fn describe(&self) -> String {
        let mut s = format!("{}\n\n", t("Uninstall Mandara Login"));
        let mut line = |indent: usize, text: &str| {
            let _ = writeln!(s, "{:indent$}{text}", "");
        };
        if !self.errors.is_empty() {
            for e in &self.errors {
                line(2, e);
            }
            return s;
        }
        if self.changes() {
            self.describe_changes(&mut line);
        } else {
            line(2, self.nothing());
        }
        for w in &self.warnings {
            line(0, "");
            line(2, &warning(w));
        }
        s
    }

    fn describe_changes(&self, line: &mut dyn FnMut(usize, &str)) {
        line(2, &tf("Login screen now: {name}", &[("name", &self.detection.active_label())]));
        let then = |name: &str| tf("After the next restart: {name}", &[("name", &name)]);
        match &self.goal {
            Goal::Kept => line(2, t("Your login screen stays as it is.")),
            Goal::Back(place) => {
                line(2, &then(&place.name));
                line(2, t("That is the one you used before Mandara Login."));
            }
            Goal::Instead { place, gone } => {
                line(2, &then(&place.name));
                line(2, &why(gone.as_deref()));
            }
            Goal::Text { gone, before } => {
                line(2, &then(t("the text login")));
                if *before {
                    line(2, t("There was no login screen before Mandara Login."));
                } else {
                    line(2, &why(gone.as_deref()));
                    line(2, t("No other login screen is installed. Install one if you don't want the text login."));
                }
            }
        }
        line(0, "");
        let would_remove = |path: &str| tf("Would remove {path}", &[("path", &path)]);
        if let Some(c) = &self.config {
            line(2, &if c.contents.is_some() { tf("Would change {path}", &[("path", &GREETD_CONFIG)]) } else { would_remove(GREETD_CONFIG) });
            for (sign, text) in [('-', Some(c.previous.as_str())), ('+', c.contents.as_deref())] {
                if let Some(command) = text.and_then(command_of) {
                    line(6, &format!("{sign} command = {}", toml::Value::String(command)));
                }
            }
        }
        if self.console.is_some() {
            line(2, &would_remove(console_unit::DROPIN));
        }
        if self.keyring.changes() {
            line(2, &tf("Would take Mandara's lines out of {path}", &[("path", &self.keyring.path)]));
        }
        if self.power.changes() {
            line(2, &would_remove(power_rule::RULE_PATH));
        }
        if self.config.is_some() || self.console.is_some() {
            line(2, &tf("Each changed file is backed up first in {folder}.", &[("folder", &manager::BACKUP_DIR)]));
        }
        if !self.files.is_empty() && self.in_use() {
            line(0, "");
            line(2, t("These are needed until the next restart and go then:"));
        }
        for f in &self.files {
            if self.in_use() { line(4, f) } else { line(2, &would_remove(f)) }
        }
        if !self.commands.is_empty() {
            line(0, "");
            line(2, t("Service commands (nothing is started or stopped):"));
            for c in &self.commands {
                line(4, &c.join(" "));
            }
        }
        line(0, "");
        line(2, &tf("Your login screen's settings ({path}) and the backups ({folder}) stay.", &[("path", &crate::config::SYSTEM_CONFIG), ("folder", &manager::BACKUP_DIR)]));
    }

    /// The plan's errors, when it can't be carried out.
    fn refused(&self) -> Result<(), String> {
        if self.errors.is_empty() { Ok(()) } else { Err(format!("{}\n{}", self.errors.join("\n"), t("Nothing was changed; your files are as they were"))) }
    }

    pub fn execute(&self, root: &SysRoot, runner: &mut dyn Runner) -> Result<String, String> {
        self.refused()?;
        if !crate::install::is_root() {
            return Err(t("Run this with sudo to uninstall Mandara Login. Nothing was changed.").into());
        }
        self.perform(root, runner)
    }

    /// [`Self::execute`] without the root check (tests use fixture roots).
    pub(crate) fn perform(&self, root: &SysRoot, runner: &mut dyn Runner) -> Result<String, String> {
        self.refused()?;
        let mut problems = self.warnings.clone();
        let warnings = |problems: &[String]| problems.iter().map(|p| format!("\n{}\n", warning(p))).collect::<String>();
        if !self.changes() {
            return Ok(format!("{}\n{}", self.nothing(), warnings(&problems)));
        }
        let _lock = manager::switch_lock(root)?;
        // Planned again now that nobody else can switch: the same files can
        // hide a switch away and back, after which another login screen is
        // the one used before.
        if !self.still_right(&Self::build(root)) {
            return Err(t("The login screen changed in the meantime. Nothing was changed; try again.").into());
        }
        let mut log = Vec::new();
        self.switch(root, runner, &mut log)?;
        // The new login screen is in charge. What follows never stands in
        // its way: a problem is reported, and the rest still done.
        if let Some(change) = &self.console {
            let gone = console_unit::apply(root, change).and_then(|_| match console_unit::reload_command(root) {
                Some(reload) => runner.run(&reload),
                None => Ok(()),
            });
            match gone {
                Ok(()) => log.push(removed(console_unit::DROPIN)),
                Err(e) => problems.push(not_removed(console_unit::DROPIN, &e)),
            }
        }
        if self.keyring.changes() {
            match self.keyring.perform(root) {
                Ok(_) => log.push(tf("Took Mandara's lines out of {path}", &[("path", &self.keyring.path)])),
                Err(e) => problems.push(lines_stay(&self.keyring.path, &e)),
            }
        }
        if self.power.changes() {
            match self.power.perform(root, runner) {
                Ok(_) => log.push(removed(power_rule::RULE_PATH)),
                Err(e) => problems.push(not_removed(power_rule::RULE_PATH, &e)),
            }
        }
        let left = self.remove_files(root, &mut log, &mut problems);
        let mut s: String = log.iter().map(|l| format!("✓ {l}\n")).collect();
        if !left.is_empty() {
            let _ = writeln!(s, "\n{}", tf("The login screen that is still running needs some files. After the next restart, remove them with: {command}", &[("command", &format!("sudo rm -r {}", left.join(" ")))]));
        }
        s.push_str(&warnings(&problems));
        let _ = write!(s, "\n{}", self.outcome());
        Ok(s)
    }

    /// Whether `now`, planned a moment ago, does the same to the login
    /// screen as this plan.
    fn still_right(&self, now: &UninstallPlan) -> bool {
        now.errors.is_empty() && now.detection.display_manager == self.detection.display_manager && now.text == self.text && now.goal == self.goal && now.config == self.config && now.commands == self.commands && now.undo == self.undo
    }

    /// What `greeter install` recorded, to go into the backup: it is used
    /// up, as a later install must record the login screen it finds then.
    fn records(root: &SysRoot) -> Vec<FileWrite> {
        let dm = read_previous_dm(root.base()).map(|dm| (format!("{}/{PREVIOUS_DM_FILE}", manager::BACKUP_DIR), format!("{dm}\n")));
        let config = root.read(&install_backup()).map(|text| (install_backup(), text));
        dm.into_iter().chain(config).map(|(path, text)| FileWrite { path, contents: String::new(), previous: Some(text) }).collect()
    }

    /// greetd's settings and the services; all of it, or nothing. Backs up
    /// the console drop-in too, which goes after them.
    fn switch(&self, root: &SysRoot, runner: &mut dyn Runner, log: &mut Vec<String>) -> Result<(), String> {
        let config = self.config.iter().map(|c| FileWrite { path: GREETD_CONFIG.into(), contents: c.contents.clone().unwrap_or_default(), previous: Some(c.previous.clone()) });
        let console = self.console.iter().map(|c| FileWrite { path: console_unit::DROPIN.into(), contents: String::new(), previous: c.previous.clone() });
        let writes: Vec<FileWrite> = config.chain(console).chain(Self::records(root)).collect();
        if writes.is_empty() && self.commands.is_empty() {
            return Ok(());
        }
        let manifest = Manifest {
            created: chrono::Local::now().to_rfc3339(),
            target: BACKUP_TARGET.into(),
            previous_unit: self.detection.display_manager.as_deref().map(unit_of),
            new_unit: self.unit(),
            units_switched: false,
            undo: self.undo.iter().rev().cloned().collect(),
            files: Vec::new(),
            left_groups: Vec::new(),
            refresh: false,
            // Until all of it is done.
            undone: true,
        };
        let mut backup = Backup::create(root, manifest, &writes)?;
        let mut done = 0;
        let result = (|| -> Result<(), String> {
            if let Some(c) = &self.config {
                let path = root.path(GREETD_CONFIG);
                match &c.contents {
                    Some(text) => write_atomic(&path, text)?,
                    None => std::fs::remove_file(&path).map_err(|e| format!("{GREETD_CONFIG}: {e}"))?,
                }
            }
            for c in &self.commands {
                runner.run(c)?;
                done += 1;
            }
            self.check(root)?;
            // A part of it like the rest: a restore that doesn't know of
            // the services wouldn't switch them back.
            backup.manifest.units_switched = !self.commands.is_empty();
            backup.manifest.undone = false;
            backup.save()
        })();
        if let Err(e) = result {
            let mut notes: Vec<String> = self.undo[..done].iter().rev().filter_map(|u| runner.run(u).err()).collect();
            notes.extend(backup.restore_files(root).err());
            let tail = match (notes.is_empty(), &self.goal) {
                (true, Goal::Kept) => t("Nothing was changed; your files are as they were").to_string(),
                (true, _) => t("Mandara Login is still your login screen; everything was put back.").to_string(),
                (false, _) => tf("Not everything could be put back: {error}", &[("error", &notes.join("; "))]),
            };
            return Err(format!("{e}\n{tail}"));
        }
        log.push(tf("Backed up to {folder}", &[("folder", &backup.logical_dir())]));
        if let Some(c) = &self.config {
            log.push(if c.contents.is_some() { tf("Changed {path}", &[("path", &GREETD_CONFIG)]) } else { removed(GREETD_CONFIG) });
        }
        for used in [root.path(&install_backup()), previous_dm_path(root.base()), under(root.base(), STATE_DIR).join(PREVIOUS_DM_FILE)] {
            let _ = std::fs::remove_file(used);
        }
        Ok(())
    }

    /// The unit [`Self::goal`] turns on.
    fn unit(&self) -> Option<String> {
        match &self.goal {
            Goal::Back(place) | Goal::Instead { place, .. } => Some(place.unit.clone()),
            Goal::Kept => self.detection.display_manager.as_deref().map(unit_of),
            Goal::Text { .. } => None,
        }
    }

    /// systemd really starts the new login screen: a unit can be enabled
    /// without becoming `display-manager.service`.
    fn check(&self, root: &SysRoot) -> Result<(), String> {
        let (Some(unit), false) = (self.unit(), self.commands.is_empty() || root.freebsd()) else { return Ok(()) };
        match manager::display_manager(root) {
            Some(now) if now != GREETD => Ok(()),
            _ => Err(tf("{unit} was turned on, but it isn't the system's login screen.", &[("unit", &unit)])),
        }
    }

    /// Mandara's folder of root-owned copies, when the login screen's is
    /// the last one: those Studio runs go with the shell's uninstall.
    fn emptied(&self, root: &SysRoot) -> Option<&'static str> {
        let going = |name: &std::ffi::OsStr| [INSTALLED_EXE, ADMIN_EXE, BOOT_LOOK_EXE].iter().any(|f| Path::new(f).file_name() == Some(name));
        std::fs::read_dir(root.path(ROOT_COPIES)).is_ok_and(|all| all.flatten().all(|f| going(&f.file_name()))).then_some(ROOT_COPIES)
    }

    /// Removes Mandara Login's files, now or at the next boot. Returns the
    /// ones that have to be removed by hand later.
    fn remove_files(&self, root: &SysRoot, log: &mut Vec<String>, problems: &mut Vec<String>) -> Vec<String> {
        if self.files.is_empty() {
            return Vec::new();
        }
        if self.in_use() {
            let write = |file: &str, text: &str| -> Result<(), String> {
                let path = root.path(file);
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                }
                write_atomic(&path, text)
            };
            if !root.freebsd() && root.has_unit(TMPFILES_UNIT) && write(AT_BOOT, &at_boot(&self.files, self.emptied(root))).is_ok() {
                log.push(t("Mandara Login's files are removed at the next restart").into());
                return Vec::new();
            }
            if let Err(e) = write(WAITING, "") {
                problems.push(e);
            }
            return self.files.clone();
        }
        for f in &self.files {
            let path = root.path(f);
            let folder = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            match if folder { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) } {
                Ok(()) => log.push(removed(f)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => problems.push(not_removed(f, &e.to_string())),
            }
        }
        // Only when nothing else is in it.
        let _ = std::fs::remove_dir(root.path(ROOT_COPIES));
        // Nothing is left for the boot to do.
        let _ = keep_files(root.base());
        Vec::new()
    }
}

/// Why it isn't the login screen used before.
fn why(gone: Option<&str>) -> String {
    match gone {
        Some(name) => tf("{name}, which you used before, isn't installed any more.", &[("name", &name)]),
        None => t("There is no record of the login screen you used before.").into(),
    }
}

fn warning(note: &str) -> String {
    tf("Warning: {note}", &[("note", &note)])
}

fn removed(path: &str) -> String {
    tf("Removed {path}", &[("path", &path)])
}

fn not_removed(path: &str, error: &str) -> String {
    tf("Couldn't remove {path}: {error}", &[("path", &path), ("error", &error)])
}

/// Mandara's keyring lines couldn't leave `path`.
fn lines_stay(path: &str, error: &str) -> String {
    tf("Couldn't take Mandara's lines out of {path}: {error}", &[("path", &path), ("error", &error)])
}

#[cfg(test)]
mod tests;
