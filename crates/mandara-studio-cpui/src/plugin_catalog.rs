//! The built-in plugin catalogue used by Studio's store and grants pages.
//!
//! Copied from `mandara-studio/src/app/store_page.rs` as plain English keys so
//! the CPUI port does not need the GPUI-linked `mandara-plugins` crate. Titles
//! go through `i18n::tx` at the call site.

pub const CATEGORIES: &[(&str, &[&str])] = &[
    ("Bar essentials", &["workspaces", "active-window", "clock", "language", "keyboard-layout", "main-menu", "session", "quick-settings", "dock"]),
    ("System", &["network", "bluetooth", "tailscale", "phone-connect", "home-assistant", "audio", "tray", "resources", "mini-stats", "processes", "notifications", "clipboard", "drives", "power", "privacy"]),
    ("Maintenance", &["updates", "services", "containers", "app-installer", "app-permissions", "backups", "uptime", "crashes"]),
    ("Developer tools", &["progress", "ports", "git-repos", "ci", "local-ai"]),
    ("Media & capture", &["media", "radio", "screenshot", "color-picker", "soundscapes", "share"]),
    ("Look & feel", &["wallpaper", "wallpaper-depth", "wallpaper-generator", "wallhaven", "cursors", "icon-themes", "boot-look"]),
    ("Desktop widgets", &["desktop-clocks", "desktop-monitor", "desktop-decorations", "desktop-visualizers", "desktop-now-playing", "desktop-calendar", "desktop-weather", "desktop-world-clock", "desktop-countdown", "desktop-productivity", "desktop-sky", "desktop-identity", "desktop-fun", "desktop-info"]),
    ("Productivity", &["todo", "notes", "stash", "translator", "pomodoro", "authenticator", "screen-time", "keybinds", "breaks", "presentation"]),
    ("Everyday info", &["weather", "feeds", "reddit", "prayer-times", "jannah", "quran", "hadith", "world-clock", "net-speed"]),
    ("Games", &["sudoku", "2048"]),
];

/// Capabilities a third-party plugin may request in this first slice.
pub const COMMON_CAPABILITIES: &[&str] = &["media.read", "net", "files.folders", "notifications.post"];

pub fn is_builtin(id: &str) -> bool {
    CATEGORIES.iter().any(|(_, ids)| ids.contains(&id))
}

pub fn category_of(id: &str) -> Option<&'static str> {
    CATEGORIES.iter().find(|(_, ids)| ids.contains(&id)).map(|(title, _)| *title)
}

pub fn all_ids() -> Vec<&'static str> {
    CATEGORIES.iter().flat_map(|(_, ids)| ids.iter().copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_the_expected_groups() {
        assert_eq!(CATEGORIES.len(), 10);
        assert!(is_builtin("clock"));
        assert!(is_builtin("desktop-clocks"));
        assert!(!is_builtin("moon-phase"));
        assert_eq!(category_of("clock"), Some("Bar essentials"));
    }
}
