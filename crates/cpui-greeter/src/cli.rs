//! Argument parsing and plan execution for the CPUI greeter's CLI.
//!
//! The real backend is injected by `main`; tests use an in-memory mock, so no
//! command here touches a real file, service or privileged tool during tests.

use crate::install::{InstallBackend, InstallPlan, Kiosk, PowerRulePlan, SystemBackend};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Greeter,
    Install { kiosk: Kiosk, apply: bool },
    PowerRule { apply: bool, remove: bool },
}

pub fn parse(args: &[String]) -> Command {
    let Some(action) = args.get(2) else { return Command::Greeter };
    match action.as_str() {
        "install" => {
            let mut kiosk = Kiosk::Cage;
            let mut apply = false;
            let mut words = args.iter().skip(3);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--apply" => apply = true,
                    "--compositor" => {
                        if let Some(value) = words.next().and_then(|value| Kiosk::parse(value)) {
                            kiosk = value;
                        }
                    }
                    _ => {}
                }
            }
            Command::Install { kiosk, apply }
        }
        "power-rule" => Command::PowerRule {
            apply: args.iter().skip(3).any(|word| word == "--apply"),
            remove: args.iter().skip(3).any(|word| word == "--remove"),
        },
        _ => Command::Greeter,
    }
}

/// Executes a parsed command against `backend` and returns the status text.
pub fn execute(command: Command, backend: &mut dyn InstallBackend) -> Result<String, String> {
    match command {
        Command::Greeter => Ok(String::new()),
        Command::Install { kiosk, apply } => {
            let current_dm = backend.current_dm();
            let plan = InstallPlan::build(backend, kiosk, current_dm.as_deref());
            if !apply {
                return Ok(plan.describe());
            }
            plan.execute(backend, true)?;
            Ok(format!("{}{}", plan.describe(), "Installed; the switch takes effect at the next boot."))
        }
        Command::PowerRule { apply, remove } => {
            let plan = if remove {
                PowerRulePlan::build_remove(backend)
            } else {
                PowerRulePlan::build(backend, "greeter")
            };
            let status = plan.describe();
            plan.execute(backend, apply)?;
            Ok(status)
        }
    }
}

/// The backend used by `main`; no test calls it.
pub fn system_backend() -> SystemBackend {
    SystemBackend
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockBackend {
        files: Mutex<HashMap<PathBuf, String>>,
        commands: Mutex<Vec<Vec<String>>>,
        root: bool,
        dm: Option<String>,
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

        fn current_dm(&self) -> Option<String> {
            self.dm.clone()
        }
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn parses_install_and_power_rule_flags() {
        assert_eq!(parse(&words("cpui-greeter greeter")), Command::Greeter);
        assert_eq!(
            parse(&words("cpui-greeter greeter install")),
            Command::Install { kiosk: Kiosk::Cage, apply: false }
        );
        assert_eq!(
            parse(&words("cpui-greeter greeter install --compositor niri --apply")),
            Command::Install { kiosk: Kiosk::Niri, apply: true }
        );
        assert_eq!(
            parse(&words("cpui-greeter greeter power-rule --apply --remove")),
            Command::PowerRule { apply: true, remove: true }
        );
    }

    #[test]
    fn install_dry_run_prints_a_plan_without_changes() {
        let mut backend = MockBackend { root: true, dm: Some("sddm".into()), ..Default::default() };
        let text = execute(parse(&words("cpui-greeter greeter install --compositor niri")), &mut backend).expect("plan");
        assert!(text.contains("niri"));
        assert!(backend.files.lock().expect("lock").is_empty());
        assert!(backend.commands.lock().expect("lock").is_empty());
    }

    #[test]
    fn install_apply_needs_root_and_writes_only_when_applied() {
        let mut backend = MockBackend { root: false, dm: Some("sddm".into()), ..Default::default() };
        assert!(execute(parse(&words("cpui-greeter greeter install --apply")), &mut backend).is_err());
        assert!(backend.files.lock().expect("lock").is_empty());

        let mut backend = MockBackend { root: true, dm: Some("sddm".into()), ..Default::default() };
        assert!(execute(parse(&words("cpui-greeter greeter install --apply")), &mut backend).is_ok());
        assert_eq!(backend.commands.lock().expect("lock").len(), 2);
    }

    #[test]
    fn power_rule_add_and_remove_are_plan_driven() {
        let mut backend = MockBackend { root: true, ..Default::default() };
        assert!(execute(parse(&words("cpui-greeter greeter power-rule --apply")), &mut backend).is_ok());
        assert!(backend.read(Path::new(crate::install::RULE_PATH)).is_some());
        assert!(execute(parse(&words("cpui-greeter greeter power-rule --remove --apply")), &mut backend).is_ok());
        assert!(backend.read(Path::new(crate::install::RULE_PATH)).is_none());
    }

    #[test]
    fn power_rule_apply_needs_root() {
        let mut backend = MockBackend::default();
        assert!(execute(parse(&words("cpui-greeter greeter power-rule --apply")), &mut backend).is_err());
    }
}
