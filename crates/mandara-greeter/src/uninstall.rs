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
//! the next boot, when systemd removes it ([`AT_BOOT`]); installing Mandara
//! Login again before that keeps it ([`keep_files`]).

use std::fmt::Write as _;
use std::path::Path;

use crate::console_unit;
use crate::install::{BACKUP_SUFFIX, GREETD_CONFIG, HYPRLAND_GREETER_CONF, HYPRLAND_GREETER_LUA, INSTALLED_EXE, Kiosk, MARKER, NIRI_GREETER_KDL, SYSTEM_LOCALES, previous_dm_path, read_previous_dm, under};
use crate::keyring_pam::{Action, KeyringPlan};
use crate::manager::{
    self, Backup, DEFAULT_GREETER_USER, Detection, FRESH_CONFIG_HEADER, FREEBSD_FRESH_CONFIG_VT, FRESH_CONFIG_VT, FileWrite, GREETD, GREETD_UNIT, Kind, MANAGERS, MANDARA, Manifest, Runner, SysRoot, TAKES_EFFECT, command_words, greeter_in_command, manager_for_unit, runs_mandara, service_command, undo_command, unit_of, write_atomic,
};
use crate::power_rule::PowerRulePlan;

/// The uninstall's name in its backup's manifest (no login manager has it,
/// so a later switch never takes it for one).
pub const BACKUP_TARGET: &str = "uninstall";
/// What systemd removes at the next boot.
pub const AT_BOOT: &str = "/etc/tmpfiles.d/mandara-login-uninstalled.conf";
/// The unit that reads [`AT_BOOT`].
const TMPFILES_UNIT: &str = "systemd-tmpfiles-setup.service";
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
    for (id, dir) in manager::backup_dirs(root).iter().rev() {
        let Some(base) = dir.parent() else { continue };
        let Ok((manifest, copies)) = manager::read_backup(base, id) else { continue };
        // An update's refresh, a keyring or power-rule change, an earlier
        // uninstall: not a switch.
        if manifest.refresh || manager::find(&manifest.target).is_none() {
            continue;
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
            // Away from Mandara Login, and back since (`greeter restore`).
            // A switch between two others means that Mandara Login came
            // later, another way.
            if greetd && (was_mandara || config.is_none()) {
                continue;
            }
            break;
        }
        if !was_mandara {
            return Some(Earlier { unit, config: config.flatten().filter(|text| !command_of(text).is_some_and(|c| runs_mandara(&c))) });
        }
    }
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

/// Whether greetd can run `command` on `root`.
fn greeter_there(root: &SysRoot, detection: &Detection, command: &str) -> bool {
    if runs_mandara(command) || !(root.has_unit(GREETD_UNIT) || root.has_binary(GREETD)) {
        return false;
    }
    match greeter_in_command(command).and_then(manager::find) {
        Some(m) => manager::missing_with(root, m, Kiosk::Cage, detection.family, Some(command)).is_empty(),
        None => command_words(command).first().is_some_and(|program| if program.starts_with('/') { root.path(program).is_file() } else { root.has_binary(program) }),
    }
}

/// The login screen `earlier` describes, when it still can be used
/// (`Err`: its name, when it can't).
fn place_of(root: &SysRoot, detection: &Detection, unit: &str, config: Option<&str>) -> Result<Place, String> {
    let command = if unit == GREETD_UNIT { config.and_then(command_of) } else { None };
    let name = name_of(unit, command.as_deref());
    let usable = if unit == GREETD_UNIT { command.as_deref().is_some_and(|c| greeter_there(root, detection, c)) } else { unit_there(root, unit) && starts(root, unit) };
    if usable { Ok(Place { unit: unit.into(), command, name }) } else { Err(name) }
}

/// Whether the login manager `unit` can show anything: LightDM needs a
/// greeter of its own.
fn starts(root: &SysRoot, unit: &str) -> bool {
    !unit.starts_with(LIGHTDM) || LIGHTDM_GREETERS.iter().any(|dir| std::fs::read_dir(root.path(dir)).is_ok_and(|mut entries| entries.next().is_some()))
}

/// Another installed login screen that would start: display managers first,
/// then greetd's greeters (not its plain `agreety`: the text login gives
/// people their own shell).
fn another(root: &SysRoot, detection: &Detection) -> Option<Place> {
    // Debian's units check this file, and refuse to start when it names
    // another login manager.
    let allowed = root.read(DEBIAN_DEFAULT).and_then(|text| text.trim().rsplit('/').next().map(str::to_string)).filter(|name| !name.is_empty());
    let managers = MANAGERS.iter().filter(|m| m.kind == Kind::DisplayManager && allowed.as_deref().is_none_or(|name| m.binaries.contains(&name)));
    let installed = managers.filter_map(|m| m.units.iter().find(|u| root.has_unit(u) && starts(root, u)).map(|u| Place { unit: u.to_string(), command: None, name: m.name.into() }));
    let greeters = MANAGERS.iter().filter(|m| m.kind == Kind::GreetdGreeter && !m.is_mandara() && m.id != AGREETY && greeter_there(root, detection, m.command));
    installed.chain(greeters.map(|m| Place { unit: GREETD_UNIT.into(), command: Some(m.command.into()), name: name_of(GREETD_UNIT, Some(m.command)) })).next()
}

/// greetd's settings with `command` in them, without the line that says
/// Mandara wrote them.
fn with_command(root: &SysRoot, text: &str, command: &str) -> String {
    let vt = if root.freebsd() { FREEBSD_FRESH_CONFIG_VT } else { FRESH_CONFIG_VT };
    let body = match text.split_once('\n') {
        Some((first, rest)) if first.starts_with(MARKER) || first == FRESH_CONFIG_HEADER => rest.trim_start_matches('\n'),
        _ => text,
    };
    manager::set_default_session_command_on(Some(body), command, DEFAULT_GREETER_USER, vt)
}

/// greetd's settings as they were `then`; what someone changed in them
/// since stays.
fn put_back(root: &SysRoot, now: &str, then: &str) -> String {
    let (Some(ran), Some(runs)) = (command_of(now), command_of(then)) else { return then.into() };
    // `greeter install` wrote a file of its own; `greeter use` replaced
    // only the command.
    let vt = FRESH_CONFIG_VT;
    if now.starts_with(MARKER) || manager::set_default_session_command_on(Some(then), &ran, DEFAULT_GREETER_USER, vt) == now {
        return then.into();
    }
    with_command(root, now, &runs)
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
    match std::fs::remove_file(under(root, AT_BOOT)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{AT_BOOT}: {e}")),
        _ => Ok(()),
    }
}

/// [`AT_BOOT`]'s text for `files`: `!` rules run only while booting, and
/// the last one removes the file itself.
fn at_boot(files: &[String]) -> String {
    let mut text = String::from("# Written by `mandara greeter uninstall`: Mandara Login's files, kept until now\n# because the login screen that was still running needed them.\n");
    for file in files {
        let _ = writeln!(text, "R! {file}");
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
            fixed: detection.fixed(Kind::GreetdGreeter),
            errors: Vec::new(),
            warnings: Vec::new(),
            detection,
        };
        if plan.fixed {
            if selected {
                plan.errors.push(manager::fixed_note(&plan.detection));
            }
            return plan;
        }
        if plan.detection.display_manager.as_deref() == Some(GREETD)
            && let Some(e) = &plan.detection.greetd.error
        {
            plan.errors.push(format!("{GREETD_CONFIG} doesn't parse ({e}); fix it first"));
            return plan;
        }
        plan.console = console_unit::plan(root, None);
        let earlier = earlier(root);
        if selected {
            plan.goal = Self::goal(root, &plan.detection, earlier.as_ref());
            plan.services(root);
        }
        plan.settings(root, earlier.as_ref());
        plan
    }

    fn goal(root: &SysRoot, detection: &Detection, earlier: Option<&Earlier>) -> Goal {
        let gone = match earlier {
            // People logged in on the text console before.
            Some(Earlier { unit: None, .. }) => return Goal::Text { gone: None, before: true },
            Some(Earlier { unit: Some(unit), config }) => match place_of(root, detection, unit, config.as_deref()) {
                Ok(place) => return Goal::Back(place),
                Err(name) => Some(name),
            },
            None => None,
        };
        match another(root, detection) {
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
            (Goal::Instead { place: Place { command: Some(command), .. }, .. }, _) => Some(with_command(root, &now, command)),
            (_, Some(then)) => Some(put_back(root, &now, then)),
            (_, None) => match agreety {
                Some(m) => Some(with_command(root, &now, m.command)),
                None if now.starts_with(MARKER) || now.starts_with(FRESH_CONFIG_HEADER) => None,
                None => {
                    self.warnings.push(format!("{GREETD_CONFIG} still names Mandara Login, and greetd is off: give it another greeter before you turn it on."));
                    return;
                }
            },
        };
        match contents.as_deref().map(command_of) {
            Some(None) if then.is_none() => self.errors.push(format!("internal error: the new {GREETD_CONFIG} has no command (nothing was changed)")),
            Some(Some(command)) if runs_mandara(&command) => self.errors.push(format!("internal error: the new {GREETD_CONFIG} still runs Mandara Login (nothing was changed)")),
            _ => self.config = Some(ConfigChange { previous: now, contents }),
        }
    }

    /// Something of Mandara Login is here.
    pub fn changes(&self) -> bool {
        // polkit's rules can't be seen without root: not a reason by itself.
        self.goal != Goal::Kept || self.config.is_some() || self.console.is_some() || !self.files.is_empty() || self.keyring.changes() || (self.power.changes() && !self.power.unseen)
    }

    /// Whether the files have to outlive this boot: greetd runs them.
    fn in_use(&self) -> bool {
        self.goal != Goal::Kept
    }

    /// What the next boot shows, in one line.
    fn outcome(&self) -> String {
        match &self.goal {
            Goal::Kept => format!("Your login screen stays {}.", self.detection.active_label()),
            Goal::Back(place) => format!("{} is your login screen again. {TAKES_EFFECT}", place.name),
            Goal::Instead { place, .. } => format!("{} is your login screen now. {TAKES_EFFECT}", place.name),
            Goal::Text { .. } => format!("You log in on the text console from now on. {TAKES_EFFECT}"),
        }
    }

    pub fn describe(&self) -> String {
        let mut s = String::from("Mandara Login — uninstall plan\n\n");
        for e in &self.errors {
            let _ = writeln!(s, "  error: {e}");
        }
        if !self.errors.is_empty() {
            return s;
        }
        if !self.changes() {
            s.push_str("  Mandara Login isn't installed; nothing to change.\n");
            return s;
        }
        let _ = writeln!(s, "  Now:    {}", self.detection.active_label());
        match &self.goal {
            Goal::Kept => {
                let _ = writeln!(s, "  Then:   the same; only Mandara Login's files go");
            }
            Goal::Back(place) => {
                let _ = writeln!(s, "  Then:   {} (used before Mandara Login)", place.name);
            }
            Goal::Instead { place, gone } => {
                let _ = writeln!(s, "  Then:   {} ({})", place.name, why(gone.as_deref()));
            }
            Goal::Text { before: true, .. } => {
                let _ = writeln!(s, "  Then:   the text login (there was no login manager before Mandara Login)");
            }
            Goal::Text { gone, before: false } => {
                let _ = writeln!(s, "  Then:   the text login ({}, and no other is installed: install one to get a login screen)", why(gone.as_deref()));
            }
        }
        if self.config.is_some() || self.console.is_some() {
            let _ = writeln!(s, "\n  Files (each one backed up first to {}/<timestamp>/):", manager::BACKUP_DIR);
        }
        if let Some(c) = &self.config {
            let _ = writeln!(s, "    {:<8} {GREETD_CONFIG}", if c.contents.is_some() { "update" } else { "remove" });
            if let Some(command) = command_of(&c.previous) {
                let _ = writeln!(s, "        - command = {}", toml::Value::String(command));
            }
            if let Some(command) = c.contents.as_deref().and_then(command_of) {
                let _ = writeln!(s, "        + command = {}", toml::Value::String(command));
            }
        }
        if self.console.is_some() {
            let _ = writeln!(s, "    remove   {} (greetd's console)", console_unit::DROPIN);
        }
        if self.keyring.changes() {
            let _ = writeln!(s, "\n  Mandara's keyring lines leave {}", self.keyring.path);
        }
        if self.power.changes() {
            let _ = writeln!(s, "\n  Mandara's power-button rule is removed");
        }
        if !self.files.is_empty() {
            let _ = writeln!(s, "\n  Mandara Login's own files{}:", if self.in_use() { ", needed until the next boot and removed then" } else { "" });
            for f in &self.files {
                let _ = writeln!(s, "    remove   {f}");
            }
        }
        if !self.commands.is_empty() {
            let _ = writeln!(s, "\n  Services (nothing is started or stopped):");
            for c in &self.commands {
                let _ = writeln!(s, "    {}", c.join(" "));
            }
        }
        for w in &self.warnings {
            let _ = writeln!(s, "\n  warning: {w}");
        }
        let _ = writeln!(s, "\n  Kept: {}, your login screen's media folders and the backups in {}", crate::config::SYSTEM_CONFIG, manager::BACKUP_DIR);
        s
    }

    pub fn execute(&self, root: &SysRoot, runner: &mut dyn Runner) -> Result<String, String> {
        if !self.errors.is_empty() {
            return Err(format!("{}\n(nothing was changed)", self.errors.join("\n")));
        }
        if !crate::install::is_root() {
            return Err("not running as root: re-run with sudo to uninstall Mandara Login (nothing was changed)".into());
        }
        self.perform(root, runner)
    }

    /// [`Self::execute`] without the root check (tests use fixture roots).
    pub(crate) fn perform(&self, root: &SysRoot, runner: &mut dyn Runner) -> Result<String, String> {
        if !self.errors.is_empty() {
            return Err(format!("{}\n(nothing was changed)", self.errors.join("\n")));
        }
        if !self.changes() {
            return Ok("Mandara Login isn't installed; nothing changed.".into());
        }
        let _lock = manager::switch_lock(root)?;
        if manager::display_manager(root) != self.detection.display_manager || root.read(GREETD_CONFIG) != self.text {
            return Err("the login screen changed while this was being prepared (another switch?): nothing was changed, try again".into());
        }
        let mut log = Vec::new();
        self.switch(root, runner, &mut log)?;
        // The new login screen is in charge. What follows never stands in
        // its way: a problem is reported, and the rest still done.
        let mut problems = Vec::new();
        if let Some(change) = &self.console {
            let removed = console_unit::apply(root, change).and_then(|line| match console_unit::reload_command(root) {
                Some(reload) => runner.run(&reload).map(|()| line),
                None => Ok(line),
            });
            match removed {
                Ok(line) => log.push(line),
                Err(e) => problems.push(format!("greetd's console drop-in {} ({e})", console_unit::DROPIN)),
            }
        }
        if self.keyring.changes() {
            match self.keyring.perform(root) {
                Ok(_) => log.push(format!("took Mandara's keyring lines out of {}", self.keyring.path)),
                Err(e) => problems.push(format!("the keyring lines in {} ({e})", self.keyring.path)),
            }
        }
        if self.power.changes() {
            match self.power.perform(root, runner) {
                Ok(_) => log.push("removed Mandara's power-button rule".into()),
                Err(e) => problems.push(format!("the power-button rule ({e})")),
            }
        }
        let left = self.remove_files(root, &mut log, &mut problems);
        let mut s: String = log.iter().map(|l| format!("✓ {l}\n")).collect();
        if !left.is_empty() {
            let _ = writeln!(s, "\nThe running login screen still needs these; after the next restart remove them:\n    sudo rm -r {}", left.join(" "));
        }
        for p in &problems {
            let _ = writeln!(s, "\nwarning: couldn't remove {p}; remove it yourself.");
        }
        let _ = write!(s, "\n{}", self.outcome());
        Ok(s)
    }

    /// greetd's settings and the services; all of it, or nothing.
    fn switch(&self, root: &SysRoot, runner: &mut dyn Runner, log: &mut Vec<String>) -> Result<(), String> {
        if self.config.is_none() && self.commands.is_empty() {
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
        };
        let writes: Vec<FileWrite> = self.config.iter().map(|c| FileWrite { path: GREETD_CONFIG.into(), contents: c.contents.clone().unwrap_or_default(), previous: Some(c.previous.clone()) }).collect();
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
            self.check(root)
        })();
        if let Err(e) = result {
            let mut notes: Vec<String> = self.undo[..done].iter().rev().filter_map(|u| runner.run(u).err()).collect();
            notes.extend(backup.restore_files(root).err());
            let tail = if notes.is_empty() { "everything was rolled back: Mandara Login is still your login screen".to_string() } else { format!("rollback problems: {}", notes.join("; ")) };
            return Err(format!("{e}\n({tail})"));
        }
        if !self.commands.is_empty() {
            backup.manifest.units_switched = true;
            backup.save()?;
        }
        log.push(format!("backed up to {}", backup.logical_dir()));
        if let Some(c) = &self.config {
            log.push(format!("{} {GREETD_CONFIG}", if c.contents.is_some() { "updated" } else { "removed" }));
        }
        // What `greeter install` kept is used up: a later install must
        // record the login screen it finds then.
        for used in [root.path(&install_backup()), previous_dm_path(root.base())] {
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
            _ => Err(format!("{unit} was enabled, but it isn't the system's login screen")),
        }
    }

    /// Removes Mandara Login's files, now or at the next boot. Returns the
    /// ones that have to be removed by hand later.
    fn remove_files(&self, root: &SysRoot, log: &mut Vec<String>, problems: &mut Vec<String>) -> Vec<String> {
        if self.files.is_empty() {
            return Vec::new();
        }
        if self.in_use() {
            if root.freebsd() || !root.has_unit(TMPFILES_UNIT) {
                return self.files.clone();
            }
            let path = root.path(AT_BOOT);
            let written = path.parent().map_or(Ok(()), |dir| std::fs::create_dir_all(dir).map_err(|e| e.to_string())).and_then(|()| write_atomic(&path, &at_boot(&self.files)));
            return match written {
                Ok(()) => {
                    log.push("Mandara Login's files are removed at the next boot".into());
                    Vec::new()
                }
                Err(_) => self.files.clone(),
            };
        }
        for f in &self.files {
            let path = root.path(f);
            let folder = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            match if folder { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) } {
                Ok(()) => log.push(format!("removed {f}")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => problems.push(format!("{f} ({e})")),
            }
        }
        // Nothing is left for the boot to do.
        let _ = keep_files(root.base());
        Vec::new()
    }
}

/// Why it isn't the login screen used before.
fn why(gone: Option<&str>) -> String {
    match gone {
        Some(name) => format!("{name}, used before Mandara Login, isn't installed any more"),
        None => "there is no record of the login screen used before Mandara Login".into(),
    }
}

#[cfg(test)]
mod tests;
