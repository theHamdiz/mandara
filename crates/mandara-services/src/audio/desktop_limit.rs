//! The desktop's own ceiling for the volume.
//!
//! Plasma handles the volume keys itself and never goes above 100 % unless
//! its *Raise maximum volume* is on: a key pressed at 130 % brought the
//! volume *down* to 100 %. So Mandara keeps to Plasma's ceiling there.
//! Plasma's file is only read, by the audio worker with every reading of
//! the mixer, so a change counts from the next one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Plasma's ceiling is 100 %.
static HELD: AtomicBool = AtomicBool::new(false);

const FULL: f32 = 1.0;

/// `limit`, or less where the desktop goes no higher.
pub fn allowed(limit: f32) -> f32 {
    if HELD.load(Ordering::Relaxed) { limit.min(FULL) } else { limit }
}

/// Reads the desktop's setting again. Does nothing outside Plasma.
pub(super) fn refresh() {
    if crate::plasma_brightness::on_plasma() {
        HELD.store(!raised(&folders()), Ordering::Relaxed);
    }
}

/// The configuration folders, the most important first.
fn folders() -> Vec<PathBuf> {
    let system = std::env::var_os("XDG_CONFIG_DIRS").filter(|dirs| !dirs.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
    dirs::config_dir().into_iter().chain(std::env::split_paths(&system)).collect()
}

/// Whether Plasma's *Raise maximum volume* is on (off when nothing says).
fn raised(folders: &[PathBuf]) -> bool {
    let said = |dir: &PathBuf| said(&dir.join("plasmaparc"));
    folders.iter().find_map(said).unwrap_or(false)
}

fn said(file: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(file).ok()?;
    let value = crate::icons::apply::ini_get(&text, "General", "RaiseMaximumVolume")?;
    // As KConfig reads a switch.
    Some(["true", "on", "yes", "1"].iter().any(|on| value.trim().eq_ignore_ascii_case(on)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plasmas_own_ceiling_is_read_from_the_nearest_file() {
        let root = tempfile::tempdir().unwrap();
        let [mine, system] = ["mine", "system"].map(|dir| root.path().join(dir));
        let folders = [mine.clone(), system.clone()];
        let write = |dir: &Path, text: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("plasmaparc"), text).unwrap();
        };
        assert!(!raised(&folders), "no file: Plasma stops at 100 %");
        write(&system, "[General]\nRaiseMaximumVolume=true\n");
        assert!(raised(&folders));
        write(&mine, "[General]\nVolumeStep=2\n");
        assert!(raised(&folders), "a file that doesn't say leaves it to the next");
        write(&mine, "[General]\nRaiseMaximumVolume=false\n");
        assert!(!raised(&folders));
        write(&mine, "[Other]\nRaiseMaximumVolume=true\n");
        write(&system, "");
        assert!(!raised(&folders));
    }

    #[test]
    fn the_ceiling_only_lowers() {
        assert_eq!([allowed(1.5), allowed(1.0)], [1.5, 1.0], "nothing holds it outside Plasma");
        HELD.store(true, Ordering::Relaxed);
        assert_eq!([allowed(1.5), allowed(1.0), allowed(0.5)], [1.0, 1.0, 0.5]);
        HELD.store(false, Ordering::Relaxed);
    }
}
