//! What an uninstall does outside Mandara's own folders: other apps and the
//! desktop get back what they looked and sounded like before, and the themes
//! Mandara downloaded go when you ask for that.

use crate::app_themes::{paths::Locations, worker};
use crate::{cursors, font_sync, icons, sound_themes};

/// Puts back what Mandara changed in other apps and in the desktop's own
/// settings, each wherever the value is still the one Mandara set. Every
/// part is tried; returns what couldn't be done.
pub fn give_everything_back() -> Vec<String> {
    let mut failed = Vec::new();
    // Setup commands switched off stay unrun.
    let hooks = std::fs::read_to_string(mandara_config::paths::config_file()).ok().and_then(|text| mandara_config::store::parse_text(&text).ok()).is_none_or(|config| config.integrations.app_themes.run_hooks);
    match Locations::current().and_then(|at| worker::take_back(&at, hooks)) {
        Ok(report) => failed.extend(report.errors.iter().map(|(app, error)| format!("{app}: {error}"))),
        Err(error) => failed.push(format!("{error:#}")),
    }
    failed.extend(icons::apply::restore(&icons::apply::ApplyEnv::current(), &icons::apply::GsettingsCommand).err());
    failed.extend(font_sync::restore(&font_sync::ApplyEnv::current(), &font_sync::FontGsettingsCommand).err());
    let env = sound_themes::install::Env::current();
    if env.manifest.exists() {
        failed.extend(sound_themes::apply_desktop(None, &env).err());
    }
    failed
}

/// Removes the icon, cursor and sound themes Mandara downloaded into the
/// folders every app reads. Returns what couldn't be removed.
pub fn remove_downloaded_themes() -> Vec<String> {
    let mut failed = Vec::new();
    let env = icons::install::Env::current();
    for theme in icons::install::installed(&env) {
        failed.extend(icons::install::remove(&theme.theme, &env).err());
    }
    let env = cursors::install::Env::current();
    for theme in cursors::install::installed(&env) {
        failed.extend(cursors::install::remove(&theme.theme, &env).err());
    }
    let env = sound_themes::install::Env::current();
    for theme in sound_themes::install::installed(&env) {
        failed.extend(sound_themes::install::remove(&theme.theme, &env).err());
    }
    failed
}
