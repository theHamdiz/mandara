//! Each compositor supplies its own parser behind the shared editing contract.

pub(crate) mod aqueous;
pub(crate) mod cosmic;
pub(crate) mod jay;
mod dwl;
mod kwin;
pub(super) use kwin::shortcut_group as kwin_shortcut_group;
mod labwc;
pub use labwc::keyboard as labwc_keyboard;
mod lines;
pub(crate) mod lua;
pub(crate) mod niri;
mod pinnacle;
mod zoolander;
mod toml;

use std::path::Path;

use crate::{compositor::Target, keybinds::ShortcutFormat};

pub(super) fn format(target: Target, file: &Path, source: &str) -> &'static dyn ShortcutFormat {
    match target {
        Target::Mango if crate::compositor::mango_toml(file, source) => &toml::Toml(Target::Mango),
        Target::Mango => &lines::Lines(Target::Mango),
        Target::Niri => &niri::Niri,
        Target::Hyprland if hyprland_lua(file, source) => &lua::Lua,
        Target::Hyprland => &lines::Lines(Target::Hyprland),
        Target::Umbriel => &toml::Toml(Target::Umbriel),
        Target::Sway => &lines::Lines(Target::Sway),
        Target::Scroll => &lines::Lines(Target::Scroll),
        Target::River => &lines::Lines(Target::River),
        Target::KWin => &kwin::KWin,
        Target::Aqueous => &toml::Toml(Target::Aqueous),
        Target::Labwc => &labwc::Labwc,
        Target::Cosmic => &cosmic::Cosmic,
        Target::Drift => &toml::Toml(Target::Drift),
        Target::Jay => &jay::Jay,
        Target::Pinnacle => &pinnacle::Pinnacle,
        Target::Dwl => &dwl::Dwl,
        Target::Zoolander => &zoolander::Zoolander,
    }
}

pub(crate) fn hyprland_lua(file: &Path, source: &str) -> bool {
    file.extension().is_some_and(|ext| ext == "lua")
        || source.lines().map(str::trim_start).any(|line| {
            [
                "hl.",
                "local ",
                "require(",
                "dofile(",
                "pcall(",
                "function ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        })
}
