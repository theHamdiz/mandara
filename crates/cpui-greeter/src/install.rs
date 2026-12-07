//! GPUI-free install / power-rule adapter for CPUI Mandara Login.
//!
//! Mirrors `mandara-greeter`'s pure behavior: plan first, print the plan,
//! touch files and service state only on `--apply` and only as root. Every
//! read, write and command goes through [`InstallBackend`], so tests use an
//! in-memory mock and never write a real config, enable a service or call a
//! privileged tool. The CLI subcommands themselves are not wired up yet.

use std::fmt::Write as _;
use std::path::Path;

const GREETD_CONFIG: &str = if cfg!(target_os = "freebsd") {
    "/usr/local/etc/greetd/config.toml"
} else {
    "/etc/greetd/config.toml"
};
const BACKUP_SUFFIX: &str = "mandara-backup";
const MARKER: &str = "# Managed by `mandara greeter install`";
const FRESH_VT: i64 = if cfg!(target_os = "freebsd") { 8 } else { 1 };
const KNOWN_DMS: [&str; 10] = ["sddm", "plasmalogin", "gdm", "gdm3", "lightdm", "ly", "lxdm", "xdm", "greetd", "entrance"];

pub const RULE_PATH: &str = "/usr/local/etc/polkit-1/rules.d/50-mandara-greeter.rules";
pub const RULES_DIR: &str = "/usr/local/etc/polkit-1/rules.d";
pub const RULE_MARKER: &str = "// Mandara's file, written by `mandara greeter power-rule`.";
pub const ACTIONS: [&str; 3] = [
    "org.freedesktop.consolekit.system.stop",
    "org.freedesktop.consolekit.system.restart",
    "org.freedesktop.consolekit.system.suspend",
];
const USER_TEST: &str = "if (subject.user !== \"";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kiosk {
    Cage,
    Niri,
    Hyprland,
}

impl Kiosk {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "cage" => Some(Self::Cage),
            "niri" => Some(Self::Niri),
            "hyprland" | "hypr" => Some(Self::Hyprland),
            _ => None,
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::Cage => "cage",
            Self::Niri => "niri",
            Self::Hyprland => "Hyprland",
        }
    }

    /// The kiosk inside a greetd command, looking through the handoff wrapper
    /// and `env KEY=VALUE` prefixes.
    pub fn in_command(command: &str) -> Option<Self> {
        let mut words = command.split_whitespace().peekable();
        while let Some(word) = words.peek().copied() {
            if word == "env" {
                words.next();
                while words.peek().is_some_and(|word| word.contains('=')) {
                    words.next();
                }
                continue;
            }
            if word.contains('=') {
                words.next();
                continue;
            }
            break;
        }
        words.find_map(|word| Self::parse(word.rsplit('/').next().unwrap_or(word)))
    }

    pub fn command(self) -> String {
        let inner = self.program();
        format!("cpui-greeter greeter handoff -- {inner}")
    }
}

pub fn greeter_user(existing: Option<&str>) -> String {
    existing
        .and_then(|text| toml::from_str::<toml::Table>(text).ok())
        .and_then(|table| table.get("default_session")?.get("user")?.as_str().map(str::to_string))
        .unwrap_or_else(|| "greeter".into())
}

/// Rewrites `[default_session]` while keeping the rest of an existing greetd
/// config; adds a terminal VT only when the file has none.
pub fn render_greetd_config(existing: Option<&str>, command: &str, user: &str) -> String {
    let mut table: toml::Table = existing.and_then(|text| toml::from_str(text).ok()).unwrap_or_default();
    let mut session = toml::Table::new();
    session.insert("command".into(), toml::Value::String(command.into()));
    session.insert("user".into(), toml::Value::String(user.into()));
    table.insert("default_session".into(), toml::Value::Table(session));
    if !table.contains_key("terminal") {
        let mut terminal = toml::Table::new();
        terminal.insert("vt".into(), toml::Value::Integer(FRESH_VT));
        table.insert("terminal".into(), toml::Value::Table(terminal));
    }
    format!("{MARKER}; previous file: {GREETD_CONFIG}.{BACKUP_SUFFIX}\n\n{}", toml::to_string(&table).unwrap_or_default())
}

pub fn rule(user: &str) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "{RULE_MARKER}");
    let _ = writeln!(text, "// Undo: `mandara greeter power-rule --remove`");
    let _ = writeln!(text, "polkit.addRule(function(action, subject) {{");
    let _ = writeln!(text, "    {USER_TEST}{user}\") {{");
    let _ = writeln!(text, "        return polkit.Result.NOT_HANDLED;");
    let _ = writeln!(text, "    }}");
    let _ = writeln!(text, "    switch (action.id) {{");
    for action in ACTIONS {
        let _ = writeln!(text, "    case \"{action}\":");
    }
    let _ = writeln!(text, "        return polkit.Result.YES;");
    let _ = writeln!(text, "    default:");
    let _ = writeln!(text, "        return polkit.Result.NOT_HANDLED;");
    let _ = writeln!(text, "    }}");
    let _ = writeln!(text, "}});");
    text
}

/// The user a Mandara rule allows. A foreign rule is never edited.
pub fn rule_user(text: &str) -> Option<&str> {
    if !text.starts_with(RULE_MARKER) {
        return None;
    }
    let at = text.find(USER_TEST)? + USER_TEST.len();
    text[at..].split('"').next()
}

fn service_command(verb: &str, unit: &str) -> Vec<String> {
    if cfg!(target_os = "freebsd") {
        ["sysrc".to_string(), format!("{verb}={unit}")].to_vec()
    } else {
        ["systemctl".to_string(), verb.to_string(), format!("{unit}.service")].to_vec()
    }
}

/// All privileged side effects live behind this trait.
pub trait InstallBackend {
    fn is_root(&self) -> bool;
    fn read(&self, path: &Path) -> Option<String>;
    fn write(&self, path: &Path, contents: &str) -> Result<(), String>;
    fn remove(&self, path: &Path) -> Result<(), String>;
    fn run(&self, argv: &[String]) -> Result<(), String>;
    fn current_dm(&self) -> Option<String> {
        None
    }
}

/// The real backend. Only the CLI calls it, and only with `--apply`.
pub struct SystemBackend;

impl InstallBackend for SystemBackend {
    fn is_root(&self) -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }

    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn write(&self, path: &Path, contents: &str) -> Result<(), String> {
        mandara_config::write_atomic(path, contents.as_bytes()).map_err(|error| format!("{error:#}"))
    }

    fn remove(&self, path: &Path) -> Result<(), String> {
        if path.exists() {
            std::fs::remove_file(path).map_err(|error| format!("{}: {error}", path.display()))
        } else {
            Ok(())
        }
    }

    fn run(&self, argv: &[String]) -> Result<(), String> {
        let (program, args) = argv.split_first().ok_or_else(|| "empty command".to_string())?;
        let status = std::process::Command::new(program)
            .args(args)
            .status()
            .map_err(|error| format!("{program}: {error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{argv:?} failed ({status})"))
        }
    }

    fn current_dm(&self) -> Option<String> {
        current_display_manager(Path::new("/etc/systemd/system/display-manager.service"))
    }
}

/// The display manager behind `display-manager.service`.
pub fn current_display_manager(link: &Path) -> Option<String> {
    let target = std::fs::read_link(link).ok()?;
    let name = target.file_name()?.to_string_lossy().trim_end_matches(".service").to_string();
    (!name.is_empty()).then_some(name)
}

#[derive(Clone, Debug)]
pub struct InstallPlan {
    pub kiosk: Kiosk,
    pub user: String,
    pub existing: Option<String>,
    pub new_config: String,
    pub commands: Vec<Vec<String>>,
    pub undo: Vec<Vec<String>>,
    pub warnings: Vec<String>,
}

impl InstallPlan {
    pub fn build<B: InstallBackend + ?Sized>(backend: &B, kiosk: Kiosk, current_dm: Option<&str>) -> Self {
        let path = Path::new(GREETD_CONFIG);
        let existing = backend.read(path);
        let user = greeter_user(existing.as_deref());
        let new_config = render_greetd_config(existing.as_deref(), &kiosk.command(), &user);
        let mut commands = Vec::new();
        let mut undo = Vec::new();
        let mut service = |verb: &str, unit: &str| {
            commands.push(service_command(verb, unit));
            undo.push(service_command(if verb == "enable" { "disable" } else { "enable" }, unit));
        };
        if let Some(dm) = current_dm.filter(|dm| *dm != "greetd") {
            service("disable", dm);
        }
        if current_dm != Some("greetd") {
            service("enable", "greetd");
        }
        let mut warnings = Vec::new();
        if current_dm.is_some_and(|dm| !KNOWN_DMS.contains(&dm)) {
            warnings.push(format!("display manager `{current_dm:?}` is not known; review the plan"));
        }
        Self { kiosk, user, existing, new_config, commands, undo, warnings }
    }

    pub fn describe(&self) -> String {
        let mut text = format!("Register Mandara Login with the {} kiosk\n", self.kiosk.program());
        let _ = writeln!(text, "  write {GREETD_CONFIG} for user {}", self.user);
        for command in &self.commands {
            let _ = writeln!(text, "  run {}", command.join(" "));
        }
        for warning in &self.warnings {
            let _ = writeln!(text, "  warning: {warning}");
        }
        text
    }

    /// `apply = false` is a dry run: no writes and no commands.
    pub fn execute(&self, backend: &dyn InstallBackend, apply: bool) -> Result<(), String> {
        if !apply {
            return Ok(());
        }
        if !backend.is_root() {
            return Err("not running as root: nothing was changed".into());
        }
        backend.write(Path::new(GREETD_CONFIG), &self.new_config)?;
        for command in &self.commands {
            backend.run(command)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerRulePlan {
    pub user: String,
    pub contents: String,
    pub previous: Option<String>,
    pub foreign: bool,
    pub remove: bool,
}

impl PowerRulePlan {
    pub fn build<B: InstallBackend + ?Sized>(backend: &B, user: &str) -> Self {
        let previous = backend.read(Path::new(RULE_PATH));
        let foreign = previous.as_deref().is_some_and(|text| !text.starts_with(RULE_MARKER));
        let contents = if foreign { String::new() } else { rule(user) };
        Self { user: user.into(), contents, previous, foreign, remove: false }
    }

    pub fn build_remove<B: InstallBackend + ?Sized>(backend: &B) -> Self {
        let previous = backend.read(Path::new(RULE_PATH));
        let foreign = previous.as_deref().is_some_and(|text| !text.starts_with(RULE_MARKER));
        Self { user: String::new(), contents: String::new(), previous, foreign, remove: true }
    }

    pub fn changes(&self) -> bool {
        if self.foreign || self.remove {
            self.previous.is_some() && !self.foreign
        } else {
            self.previous.as_deref() != Some(self.contents.as_str())
        }
    }

    pub fn describe(&self) -> String {
        if self.foreign {
            format!("{RULE_PATH} is not Mandara's file; left alone")
        } else if self.remove {
            format!("delete {RULE_PATH} (Mandara's rule)")
        } else if self.changes() {
            format!("write the polkit rule for {} at {RULE_PATH}", self.user)
        } else {
            "polkit rule is up to date".into()
        }
    }

    pub fn execute(&self, backend: &dyn InstallBackend, apply: bool) -> Result<(), String> {
        if !apply || !self.changes() {
            return Ok(());
        }
        if !backend.is_root() {
            return Err("not running as root: nothing was changed".into());
        }
        if self.remove {
            backend.remove(Path::new(RULE_PATH))
        } else {
            backend.write(Path::new(RULE_PATH), &self.contents)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockBackend {
        files: Mutex<HashMap<PathBuf, String>>,
        commands: Mutex<Vec<Vec<String>>>,
        root: bool,
    }

    impl MockBackend {
        fn with_root(root: bool) -> Self {
            Self { root, ..Default::default() }
        }
    }

    impl InstallBackend for MockBackend {
        fn is_root(&self) -> bool {
            self.root
        }

        fn read(&self, path: &Path) -> Option<String> {
            self.files.lock().expect("lock").get(path).cloned()
        }

        fn write(&self, path: &Path, contents: &str) -> Result<(), String> {
            self.files.lock().expect("lock").insert(path.to_path_buf(), contents.to_string());
            Ok(())
        }

        fn remove(&self, path: &Path) -> Result<(), String> {
            self.files.lock().expect("lock").remove(path);
            Ok(())
        }

        fn run(&self, argv: &[String]) -> Result<(), String> {
            self.commands.lock().expect("lock").push(argv.to_vec());
            Ok(())
        }
    }

    #[test]
    fn kiosk_maps_commands_and_skips_handoff_and_env_prefixes() {
        assert_eq!(Kiosk::parse("hypr"), Some(Kiosk::Hyprland));
        assert_eq!(Kiosk::parse("unknown"), None);
        assert_eq!(Kiosk::Cage.command(), "cpui-greeter greeter handoff -- cage");
        assert_eq!(Kiosk::in_command(&Kiosk::Niri.command()), Some(Kiosk::Niri));
        assert_eq!(
            Kiosk::in_command("env XDG_CONFIG_HOME=/etc/niri cpui-greeter greeter handoff -- niri --config x"),
            Some(Kiosk::Niri)
        );
    }

    #[test]
    fn greetd_config_keeps_other_tables_and_the_greeter_user() {
        let existing = "[terminal]\nvt = 4\n[default_session]\ncommand = \"old\"\nuser = \"alice\"\n[initial_session]\nuser = \"bob\"\n";
        assert_eq!(greeter_user(Some(existing)), "alice");
        assert_eq!(greeter_user(None), "greeter");
        let rendered = render_greetd_config(Some(existing), "new", "alice");
        assert!(rendered.starts_with(MARKER));
        assert!(rendered.contains("vt = 4"));
        assert!(rendered.contains("user = \"bob\""));
        assert!(rendered.contains("command = \"new\""));
        assert!(!rendered.contains("command = \"old\""));
    }

    #[test]
    fn install_plan_dry_run_touches_nothing_and_apply_requires_root() {
        let backend = MockBackend::with_root(false);
        let plan = InstallPlan::build(&backend, Kiosk::Cage, Some("sddm"));
        assert!(plan.describe().contains("cage"));
        assert_eq!(plan.commands.len(), 2);
        assert!(plan.execute(&backend, false).is_ok(), "dry run needs no root");
        assert!(backend.files.lock().expect("lock").is_empty());
        assert!(backend.commands.lock().expect("lock").is_empty());
        assert!(plan.execute(&backend, true).is_err());
        assert!(backend.files.lock().expect("lock").is_empty());
    }

    #[test]
    fn install_plan_apply_writes_config_and_runs_service_commands() {
        let backend = MockBackend::with_root(true);
        let plan = InstallPlan::build(&backend, Kiosk::Niri, Some("sddm"));
        plan.execute(&backend, true).expect("root apply");
        let files = backend.files.lock().expect("lock");
        assert_eq!(files.get(Path::new(GREETD_CONFIG)), Some(&plan.new_config));
        drop(files);
        let commands = backend.commands.lock().expect("lock");
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[1], service_command("enable", "greetd"));
    }

    #[test]
    fn power_rule_round_trips_and_never_edits_a_foreign_file() {
        let text = rule("greeter");
        assert_eq!(rule_user(&text), Some("greeter"));
        assert_eq!(rule_user("// someone else's rule"), None);

        let backend = MockBackend::with_root(true);
        let plan = PowerRulePlan::build(&backend, "greeter");
        assert!(plan.changes());
        plan.execute(&backend, true).expect("write rule");
        let again = PowerRulePlan::build(&backend, "greeter");
        assert!(!again.changes());

        backend.write(Path::new(RULE_PATH), "// foreign\n").expect("seed foreign rule");
        let foreign = PowerRulePlan::build(&backend, "greeter");
        assert!(foreign.foreign);
        assert!(!foreign.changes());
        assert!(foreign.describe().contains("left alone"));
        foreign.execute(&backend, true).expect("foreign rule is skipped");
        assert_eq!(backend.read(Path::new(RULE_PATH)).as_deref(), Some("// foreign\n"));
    }

    #[test]
    fn power_rule_apply_requires_root() {
        let backend = MockBackend::with_root(false);
        let plan = PowerRulePlan::build(&backend, "greeter");
        assert!(plan.execute(&backend, true).is_err());
        assert!(backend.files.lock().expect("lock").is_empty());
    }
}
