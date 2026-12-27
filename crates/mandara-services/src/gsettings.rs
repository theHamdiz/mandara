//! Which `gsettings` to run: GTK apps and the desktop portal read the colour
//! scheme, fonts, icons and sound theme it writes.
//!
//! Most distributions have one that finds its schemas by itself. Nix has
//! neither on a minimal system, and only a wrapped one finds the schemas, so
//! Mandara's Nix package brings its own, for Mandara alone: setting
//! `GSETTINGS_SCHEMA_DIR` for the session would reach every app Mandara
//! starts (`nix/package.nix`, theHamdiz/mandara#474).

use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};

/// Where a package puts its own, next to the folder of its `mandara`.
const BUNDLED: &str = "libexec/mandara/gsettings";
const NIX_STORE: &str = "/nix/store";

/// The distribution's `gsettings`, which knows its own defaults; under Nix
/// the package's, else the one on `PATH`.
pub(crate) fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let on_path = crate::updates::find_program("gsettings");
        let bundled = std::env::current_exe().ok().and_then(|exe| bundled(&exe));
        choose(on_path, bundled).unwrap_or_else(|| {
            unusable("the gsettings command is not installed");
            "gsettings".into()
        })
    })
}

fn choose(on_path: Option<PathBuf>, bundled: Option<PathBuf>) -> Option<PathBuf> {
    // One from the Nix store finds no schemas unless something wrapped it.
    let from_nix = |path: &PathBuf| std::fs::canonicalize(path).is_ok_and(|real| real.starts_with(NIX_STORE));
    match (on_path, bundled) {
        (Some(on_path), Some(bundled)) if from_nix(&on_path) => Some(bundled),
        (on_path, bundled) => on_path.or(bundled),
    }
}

fn bundled(exe: &Path) -> Option<PathBuf> {
    let program = exe.parent()?.parent()?.join(BUNDLED);
    program.is_file().then_some(program)
}

/// Says once why the desktop's own settings stay as they are: without this
/// nothing told why apps kept their look.
pub(crate) fn unusable(reason: &str) {
    static SAID: Once = Once::new();
    SAID.call_once(|| tracing::warn!("apps that follow the desktop's colour scheme, fonts, icons and sounds won't follow Mandara: {reason}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_that_brings_its_own_gsettings_gets_it_used() {
        let prefix = tempfile::tempdir().unwrap();
        let exe = prefix.path().join("bin/mandara");
        assert_eq!(bundled(&exe), None, "none in the package: the one on PATH");
        let own = prefix.path().join(BUNDLED);
        std::fs::create_dir_all(&own).unwrap();
        assert_eq!(bundled(&exe), None, "a folder is not a program");
        std::fs::remove_dir(&own).unwrap();
        std::fs::write(&own, "").unwrap();
        assert_eq!(bundled(&exe), Some(own));
        assert_eq!(bundled(Path::new("mandara")), None);
    }

    #[test]
    fn the_distributions_gsettings_comes_first() {
        let (system, own) = (PathBuf::from("/usr/bin/gsettings"), PathBuf::from("/nix/store/x-mandara/libexec/mandara/gsettings"));
        assert_eq!(choose(Some(system.clone()), Some(own.clone())), Some(system.clone()), "Mandara from Nix on another distribution");
        assert_eq!(choose(None, Some(own.clone())), Some(own));
        assert_eq!(choose(Some(system.clone()), None), Some(system));
        assert_eq!(choose(None, None), None);
    }
}
