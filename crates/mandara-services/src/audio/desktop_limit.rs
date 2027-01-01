//! The desktop's own ceiling for the volume.
//!
//! Plasma handles the volume keys itself and never goes above 100 % unless
//! its *Raise maximum volume* is on: a key pressed at 130 % brought the
//! volume *down* to 100 %. So Mandara keeps to Plasma's ceiling there.
//! Plasma's file is only read, by the audio worker: with every reading of
//! the mixer, and before it sets a volume.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Plasma's ceiling is 100 %.
static HELD: AtomicBool = AtomicBool::new(false);

const FULL: f32 = 1.0;

pub(super) fn held() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// `limit`, or less where the desktop goes no higher.
pub fn allowed(limit: f32) -> f32 {
    if held() { limit.min(FULL) } else { limit }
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
    let mut on = false;
    // From the least important: a value it fixes can't be changed later.
    for dir in folders.iter().rev() {
        let Ok(text) = std::fs::read_to_string(dir.join("plasmaparc")) else { continue };
        if let Some((said, fixed)) = said(&text) {
            on = said;
            if fixed {
                break;
            }
        }
    }
    on
}

/// What a `plasmaparc` says, as KConfig reads it, and whether it fixes that
/// for every file above it (`[$i]` after the key, its group or on top).
fn said(text: &str) -> Option<(bool, bool)> {
    const FIXED: &str = "[$i]";
    let option = |name: &str| name.strip_suffix(FIXED).map_or((name.to_owned(), false), |name| (name.trim_end().to_owned(), true));
    let (mut file_fixed, mut group_fixed, mut ours) = (false, false, false);
    let mut found = None;
    for line in text.lines().map(str::trim) {
        if line == FIXED {
            file_fixed = true;
        } else if line.starts_with('[') {
            let (group, fixed) = option(line);
            (ours, group_fixed) = (group == "[General]", fixed);
        } else if ours && let Some((key, value)) = line.split_once('=') {
            let (key, fixed) = option(key.trim());
            if key == "RaiseMaximumVolume" {
                let on = ["true", "on", "yes", "1"].iter().any(|on| value.trim().eq_ignore_ascii_case(on));
                found = Some((on, file_fixed || group_fixed || fixed));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::path::Path;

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
        // Fixed for everyone by whoever looks after the computer.
        for fixed in ["[General]\nRaiseMaximumVolume[$i]=true\n", "[General][$i]\nRaiseMaximumVolume=true\n", "[$i]\n[General]\nRaiseMaximumVolume=true\n"] {
            write(&system, fixed);
            write(&mine, "[General]\nRaiseMaximumVolume=false\n");
            assert!(raised(&folders), "{fixed}");
        }
    }

    #[test]
    fn the_ceiling_only_lowers() {
        assert_eq!([allowed(1.5), allowed(1.0)], [1.5, 1.0], "nothing holds it outside Plasma");
        HELD.store(true, Ordering::Relaxed);
        assert_eq!([allowed(1.5), allowed(1.0), allowed(0.5)], [1.0, 1.0, 0.5]);
        HELD.store(false, Ordering::Relaxed);
    }
}
