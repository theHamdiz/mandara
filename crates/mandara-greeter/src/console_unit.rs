//! greetd's drop-in that blanks its console before greetd (re)starts.
//!
//! At boot the login VT still holds the kernel's messages and a cursor when
//! greetd starts the login screen's compositor. While Mandara Login is the
//! login screen on a systemd system, [`DROPIN`] runs
//! `mandara-greeter greeter prepare-console` (as root, ahead of greetd) so
//! that VT is already empty, cursorless and in the login screen's colour
//! ([`crate::console`]). The leading `-` means a failure never stops
//! greetd.
//!
//! The file carries [`MARKER`] like every other file Mandara Login owns. It
//! is written by `greeter install` and `greeter use mandara` (and the
//! refresh after updates), backed up with the switch that writes it, and
//! removed by `greeter use <another>`, `greeter restore` back to another
//! login screen, and `greeter uninstall`. Only a file carrying the marker
//! is ever removed. Nothing else under `/etc/systemd` is touched.

use std::path::Path;

use crate::install::MARKER;
use crate::manager::{SysRoot, write_atomic};

/// systemd's drop-in folder for greetd.
pub const DROPIN_DIR: &str = "/etc/systemd/system/greetd.service.d";
/// The drop-in itself.
pub const DROPIN: &str = "/etc/systemd/system/greetd.service.d/50-mandara-console.conf";
/// The unit the drop-in extends.
const GREETD_UNIT: &str = "greetd.service";

/// The drop-in's text, run by `greeter`, the binary greetd runs
/// ([`crate::install::greeter_exe`]).
pub fn contents(greeter: &Path) -> String {
    format!(
        "{MARKER}: keeps greetd's console empty and in the login screen's colour.\n\
         # Removed when another login screen is chosen or Mandara Login is uninstalled.\n\
         [Service]\n\
         ExecStartPre=-{} greeter prepare-console\n",
        greeter.display()
    )
}

/// Whether a drop-in's text is Mandara's own.
pub fn ours(text: &str) -> bool {
    text.starts_with(MARKER)
}

/// A change to the drop-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The new text; `None` removes the file.
    pub contents: Option<String>,
    /// The current text (`None`: there is no file).
    pub previous: Option<String>,
}

impl Change {
    /// `create` / `update` / `remove`, as switch plans print it.
    pub fn verb(&self) -> &'static str {
        match (&self.contents, &self.previous) {
            (Some(_), None) => "create",
            (Some(_), Some(_)) => "update",
            (None, _) => "remove",
        }
    }
}

/// What `root` needs: the drop-in in place while Mandara Login is greetd's
/// greeter (`mandara`: the binary greetd runs), on systemd systems that
/// have greetd's unit; ours gone otherwise. `None` when it is already
/// right, or when the file there isn't Mandara's (it is never replaced or
/// removed).
pub fn plan(root: &SysRoot, mandara: Option<&Path>) -> Option<Change> {
    let previous = root.read(DROPIN);
    // Something there that can't be read as text (not UTF-8, no access, a
    // folder) isn't known to be ours: left alone, like someone else's file.
    if previous.is_none() && std::fs::symlink_metadata(root.path(DROPIN)).is_ok() {
        return None;
    }
    if previous.as_deref().is_some_and(|p| !ours(p)) {
        return None;
    }
    let Some(greeter) = mandara else {
        return previous.map(|p| Change { contents: None, previous: Some(p) });
    };
    if root.freebsd() || !root.has_unit(GREETD_UNIT) {
        return None;
    }
    let want = contents(greeter);
    (previous.as_deref() != Some(want.as_str())).then_some(Change { contents: Some(want), previous })
}

/// Whether Mandara's drop-in is in place under `root`.
pub fn installed(root: &SysRoot) -> bool {
    root.read(DROPIN).is_some_and(|text| ours(&text))
}

/// The command that makes systemd read the changed drop-in (`None` where
/// there is no systemd).
pub fn reload_command(root: &SysRoot) -> Option<Vec<String>> {
    (!root.freebsd()).then(|| vec!["systemctl".to_string(), "daemon-reload".to_string()])
}

/// Carries `change` out under `root`. One log line.
pub fn apply(root: &SysRoot, change: &Change) -> Result<String, String> {
    let path = root.path(DROPIN);
    match &change.contents {
        Some(text) => {
            let dir = root.path(DROPIN_DIR);
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            write_atomic(&path, text)?;
            Ok(format!("wrote {DROPIN} (greetd's console)"))
        }
        None => match std::fs::remove_file(&path) {
            Ok(()) => Ok(format!("removed {DROPIN}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(format!("{DROPIN} was already gone")),
            Err(e) => Err(format!("{DROPIN}: {e}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::INSTALLED_EXE;

    /// The root-owned copy greetd runs.
    fn copy() -> &'static Path {
        Path::new(INSTALLED_EXE)
    }

    /// A systemd fixture root with greetd's unit.
    fn systemd_root() -> (tempfile::TempDir, SysRoot) {
        let dir = tempfile::tempdir().unwrap();
        let unit = dir.path().join("usr/lib/systemd/system/greetd.service");
        std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
        // No default dependencies: older systemd's `verify` (Ubuntu 24.04)
        // fails on the missing sysinit.target, basic.target and
        // shutdown.target a bare root doesn't have.
        std::fs::write(&unit, "[Unit]\nDescription=Greeter daemon\nDefaultDependencies=no\n[Service]\nType=simple\nExecStart=/usr/bin/greetd\n[Install]\nAlias=display-manager.service\n").unwrap();
        let root = SysRoot::at(dir.path());
        (dir, root)
    }

    #[test]
    fn the_drop_in_runs_prepare_console_without_ever_blocking_greetd() {
        let text = contents(copy());
        assert!(ours(&text));
        assert!(text.contains("\n[Service]\n"));
        assert!(text.ends_with(&format!("\nExecStartPre=-{INSTALLED_EXE} greeter prepare-console\n")));
        assert!(DROPIN.starts_with(DROPIN_DIR) && DROPIN.ends_with(".conf"));
    }

    #[test]
    fn mandara_login_installs_it_and_others_remove_it() {
        let (_dir, root) = systemd_root();
        let create = plan(&root, Some(copy())).expect("missing drop-in");
        assert_eq!(create.verb(), "create");
        apply(&root, &create).unwrap();
        assert_eq!(std::fs::read_to_string(root.path(DROPIN)).unwrap(), contents(copy()));
        // In place: nothing to do.
        assert_eq!(plan(&root, Some(copy())), None);
        // An older text of ours is updated.
        std::fs::write(root.path(DROPIN), format!("{MARKER}\n[Service]\nExecStartPre=-/old\n")).unwrap();
        assert_eq!(plan(&root, Some(copy())).map(|c| c.verb()), Some("update"));
        // Another login screen: ours goes.
        let remove = plan(&root, None).expect("ours is removed");
        assert_eq!(remove.verb(), "remove");
        assert!(remove.previous.as_deref().is_some_and(ours));
        apply(&root, &remove).unwrap();
        assert!(!root.path(DROPIN).exists());
        assert_eq!(plan(&root, None), None);
    }

    #[test]
    fn someone_elses_file_is_never_touched() {
        let (_dir, root) = systemd_root();
        std::fs::create_dir_all(root.path(DROPIN_DIR)).unwrap();
        std::fs::write(root.path(DROPIN), "[Service]\nExecStartPre=/usr/local/bin/mine\n").unwrap();
        assert_eq!(plan(&root, Some(copy())), None);
        assert_eq!(plan(&root, None), None);
    }

    #[test]
    fn an_unreadable_file_is_never_touched() {
        let (_dir, root) = systemd_root();
        std::fs::create_dir_all(root.path(DROPIN_DIR)).unwrap();
        std::fs::write(root.path(DROPIN), b"[Service]\nExecStartPre=/opt/\xff\xfe\n").unwrap();
        assert_eq!(plan(&root, Some(copy())), None);
        assert_eq!(plan(&root, None), None);
    }

    #[test]
    fn only_systemd_systems_with_greetd_get_it() {
        let dir = tempfile::tempdir().unwrap();
        // No greetd unit (another init system, or greetd not installed).
        assert_eq!(plan(&SysRoot::at(dir.path()), Some(copy())), None);
        let (_dir, root) = systemd_root();
        assert_eq!(plan(&root.clone().as_freebsd(), Some(copy())), None);
    }

    /// systemd's own checker accepts the unit with the drop-in, when it is
    /// installed (skipped otherwise).
    #[test]
    fn systemd_analyze_accepts_the_drop_in() {
        let Ok(probe) = std::process::Command::new("systemd-analyze").arg("--version").output() else { return };
        if !probe.status.success() {
            return;
        }
        let (dir, root) = systemd_root();
        apply(&root, &plan(&root, Some(copy())).unwrap()).unwrap();
        // The command the drop-in runs must exist inside the root.
        let exe = root.path(INSTALLED_EXE);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let greetd = dir.path().join("usr/bin/greetd");
        std::fs::create_dir_all(greetd.parent().unwrap()).unwrap();
        std::fs::write(&greetd, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&greetd, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = std::process::Command::new("systemd-analyze").arg("verify").arg(format!("--root={}", dir.path().display())).arg("--man=no").arg("greetd.service").output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "systemd-analyze verify: {text}");
        assert!(!text.contains("50-mandara-console.conf"), "systemd-analyze complained about the drop-in: {text}");
    }
}
