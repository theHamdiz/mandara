//! Which boot theme is which: its kind, and whether it is installed on
//! this system as far as detection tells. Checking a theme and finding its
//! preview happen in the `mandara-boot-look` companion.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Grub,
    Refind,
    Plymouth,
}

/// Whether `name` is installed on this system as far as `det` tells,
/// without touching the disk: a Plymouth theme in its folder, the GRUB
/// theme in use.
pub fn on_system(det: &super::detect::Detection, kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Plymouth => det.plymouth.as_ref().is_some_and(|p| p.installed.iter().any(|n| n == name)),
        Kind::Grub => grub_theme_in_use(det).is_some_and(|(n, _)| n == name),
        Kind::Refind => false,
    }
}

/// The GRUB theme in use: its folder's name and the folder (`GRUB_THEME`
/// names its `theme.txt`).
pub fn grub_theme_in_use(det: &super::detect::Detection) -> Option<(&str, &Path)> {
    let dir = Path::new(det.grub.as_ref()?.current.theme.as_deref()?).parent()?;
    Some((dir.file_name()?.to_str()?, dir))
}

/// The folder `name` is installed in on this system (not Mandara's staged
/// copy), when it can be read: Plymouth's themes folder, or the folder of
/// the GRUB theme in use. Touches the disk: call it off the UI thread.
pub fn installed_dir(det: &super::detect::Detection, kind: Kind, name: &str) -> Option<PathBuf> {
    if !on_system(det, kind, name) || name.contains('/') || name.starts_with('.') {
        return None;
    }
    let dir = match kind {
        Kind::Plymouth => det.plymouth.as_ref()?.themes_dir.join(name),
        Kind::Grub => grub_theme_in_use(det)?.1.to_path_buf(),
        Kind::Refind => return None,
    };
    std::fs::read_dir(&dir).is_ok().then_some(dir)
}
