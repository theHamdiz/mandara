//! The sub-tabs of the Desktop and System groups' settings pages (Dock,
//! Launcher, Notifications, Displays, Audio, Network…), as data: which
//! settings groups each tab shows, its route and its icon. Bars has its own
//! table (`bars.rs`), since its tabs go by config path.

use mandara_i18n::tk;

use super::workflow_settings as wf;
use super::{Section, Setting, alert_settings as alerts, bars::BarsTab, desktop_settings::DESKTOP_CLOCKS, system_settings as system};

/// One sub-tab of a settings page.
#[derive(Debug)]
pub struct SectionTab {
    pub section: Section,
    /// Route name (`mandara studio dock/appearance`), never translated.
    pub slug: &'static str,
    /// Translation key of the label.
    pub title: &'static str,
    /// Name in the shell's shared icon set.
    pub icon: &'static str,
    /// The settings groups it shows, in this order.
    pub groups: &'static [&'static str],
    /// Other route names that lead here.
    pub aliases: &'static [&'static str],
}

impl PartialEq for SectionTab {
    fn eq(&self, other: &Self) -> bool {
        self.section == other.section && self.slug == other.slug
    }
}
impl Eq for SectionTab {}

const fn tab(section: Section, slug: &'static str, title: &'static str, icon: &'static str, groups: &'static [&'static str], aliases: &'static [&'static str]) -> SectionTab {
    SectionTab { section, slug, title, icon, groups, aliases }
}

/// Every tab, by page and in display order; a page opens on its first.
pub static SECTION_TABS: [SectionTab; 47] = [
    tab(Section::Dock, "apps", tk("Apps"), "tiles", &[wf::DOCK_APPS], &["pinned"]),
    tab(Section::Dock, "layout", tk("Layout"), "window", &[wf::DOCK_PLACEMENT, wf::DOCK_SIZE, wf::DOCK_MAGNIFICATION], &["placement", "size", "magnification"]),
    tab(Section::Dock, "behaviour", tk("Behaviour"), "pointer", &[wf::DOCK_HIDE, wf::DOCK_LAUNCHING, wf::DOCK_NAMES], &["behavior", "auto-hide"]),
    tab(Section::Dock, "folders", tk("Folders"), "folder", &[wf::DOCK_APPLICATIONS, wf::DOCK_STACKS], &["stacks", "trash", "applications"]),
    tab(Section::Dock, "appearance", tk("Appearance"), "palette", &[wf::DOCK_MATERIAL, wf::DOCK_BORDER, wf::DOCK_GRAIN, wf::DOCK_ICONS], &["look", "material"]),
    tab(Section::Launcher, "looks", tk("Looks"), "monitor", &[wf::BUTTON], &["look", "button"]),
    tab(Section::Launcher, "placement", tk("Placement"), "window", &[wf::LOOK], &["layout", "size"]),
    tab(Section::Launcher, "search", tk("Search"), "search", &[wf::PROVIDERS, wf::FILE_SEARCH, wf::RANKING], &["providers", "ranking"]),
    tab(Section::Launcher, "results", tk("Results"), "tiles", &[wf::RESULTS, wf::GRID, wf::BEACON], &["grid", "beacon"]),
    tab(Section::Launcher, "apps", tk("Apps"), "grid", &[wf::APPS], &["pinned", "hidden"]),
    tab(Section::Launcher, "behaviour", tk("Behaviour"), "pointer", &[wf::GENERAL, wf::LAUNCHING], &["behavior", "general"]),
    tab(Section::WindowSwitcher, "switcher", tk("Window switcher"), "copy", &[wf::SWITCHER, wf::SWITCHER_LIST], &["windows", "shortcut"]),
    tab(Section::WindowSwitcher, "appearance", tk("Appearance"), "palette", &[wf::SWITCHER_LOOK], &["look", "previews"]),
    tab(Section::WindowSwitcher, "screen-time", tk("Screen time"), "hourglass", &[wf::SCREEN_TIME], &["time", "limits"]),
    tab(Section::Notifications, "popups", tk("Popups"), "message", &[alerts::SERVER, alerts::POPUPS, alerts::POPUP_CONTENT, alerts::TIMEOUTS], &["popup"]),
    tab(Section::Notifications, "do-not-disturb", tk("Do not disturb"), "moon", &[alerts::DND], &["dnd", "quiet-hours"]),
    tab(Section::Notifications, "rules", tk("Rules"), "sliders", &[], &["apps"]),
    tab(Section::Notifications, "history", tk("History"), "clock", &[alerts::HISTORY], &[]),
    tab(Section::Osd, "appearance", tk("Appearance"), "palette", &[alerts::OSD_LOOK], &["look", "display"]),
    tab(Section::Osd, "indicators", tk("Indicators"), "sliders", &[alerts::OSD_KINDS], &["kinds", "show-for"]),
    tab(Section::Displays, "arrangement", tk("Arrangement"), "monitor", &[tk("Arrangement")], &["profiles", "layout", "resolution"]),
    tab(Section::Displays, "shell", tk("Shell"), "window", &[], &["screens", "surfaces"]),
    tab(Section::Displays, "brightness", tk("Brightness"), "sun", &[tk("External brightness"), tk("Software dimming")], &["dimming", "ddc"]),
    tab(Section::Displays, "night-light", tk("Night light"), "sunset", &[tk("Schedule & colour"), tk("Exceptions")], &["night", "nightlight"]),
    tab(Section::Audio, "volume", tk("Volume"), "volume-high", &[alerts::VOLUME], &["mixer", "apps"]),
    tab(Section::Audio, "devices", tk("Devices"), "headphones", &[], &["output", "input", "microphone", "equalizer"]),
    tab(Section::Audio, "media", tk("Media"), "music", &[tk("Visualizer"), alerts::PLAYERS], &["players", "visualizer"]),
    tab(Section::Audio, "sounds", tk("Sounds"), "bell", &[alerts::SOUNDS, alerts::SOUND_EVENTS], &["events"]),
    tab(Section::Network, "connections", tk("Connections"), "wifi-4", &[system::NETWORK_PASSWORDS], &["wifi", "wi-fi", "ethernet", "saved", "passwords"]),
    tab(Section::Network, "vpn", tk("VPN"), "shield", &[system::VPN], &["wireguard", "openvpn"]),
    tab(Section::Network, "hotspot", tk("Hotspot"), "radio", &[system::HOTSPOT], &["share"]),
    tab(Section::Network, "bluetooth", tk("Bluetooth"), "bluetooth", &[system::BLUETOOTH], &["bt"]),
    tab(Section::Power, "idle", tk("When idle"), "moon", &[tk("When idle"), tk("Locking")], &["status", "timeouts", "commands", "locking"]),
    tab(Section::Power, "battery", tk("Battery"), "battery", &[tk("Battery alerts"), tk("Power profiles")], &["profiles", "alerts"]),
    tab(Section::Power, "session-menu", tk("Session menu"), "power", &[tk("Session menu")], &["menu", "session"]),
    tab(Section::Power, "hooks", tk("Hooks"), "terminal", &[tk("Hooks")], &["automation"]),
    tab(Section::Input, "keyboard", tk("Keyboard"), "keyboard", &[system::KEYBOARD], &["layouts"]),
    tab(Section::Input, "mouse", tk("Mouse"), "pointer", &[system::MOUSE, system::FOCUS], &["pointer", "focus"]),
    tab(Section::Input, "touchpad", tk("Touchpad"), "crop", &[system::TOUCHPAD], &["trackpad", "gestures"]),
    tab(Section::DateTime, "clock", tk("Clock"), "clock", &[tk("Clock"), tk("Formats"), DESKTOP_CLOCKS], &["formats", "time", "zone"]),
    tab(Section::DateTime, "calendar", tk("Calendar"), "calendar", &[tk("Calendar"), tk("Reminders")], &["events", "reminders"]),
    tab(Section::DateTime, "weather", tk("Weather"), "cloud-sun", &[tk("Location"), tk("Weather")], &["location"]),
    tab(Section::Compositor, "overview", tk("Overview"), "tiles", &[tk("Integration")], &["integration", "doctor"]),
    tab(Section::Compositor, "look", tk("Look"), "palette", &[tk("Window look"), tk("Effects")], &["appearance", "effects", "borders", "gaps"]),
    tab(Section::Compositor, "rules", tk("Window rules"), "sliders", &[], &["window-rules"]),
    tab(Section::Compositor, "layouts", tk("Layouts"), "window", &["MangoWM", "Niri", "Hyprland", system::HYPR_LAYOUT], &["layout", "tags", "columns", "outputs"]),
    tab(Section::Compositor, "file", tk("Generated file"), "note", &[], &["drop-in", "preview"]),
];

/// The tabs of `section`, in display order; empty for a page without them.
pub fn of(section: Section) -> &'static [SectionTab] {
    let Some(from) = SECTION_TABS.iter().position(|t| t.section == section) else { return &[] };
    let n = SECTION_TABS[from..].iter().take_while(|t| t.section == section).count();
    &SECTION_TABS[from..from + n]
}

/// The tab of `section` a route names, by its slug or another name it is
/// known by; `None` for a name it doesn't have.
pub fn parse(section: Section, name: &str) -> Option<&'static SectionTab> {
    let name = name.trim().to_ascii_lowercase();
    let tabs = of(section);
    tabs.iter().find(|t| t.slug == name).or_else(|| tabs.iter().find(|t| t.aliases.contains(&name.as_str())))
}

/// Translation key of the tab that shows `setting`, on any page whose
/// settings are split into tabs.
pub fn title_for(setting: &Setting) -> Option<&'static str> {
    if setting.section == Section::Bars {
        return BarsTab::for_path(setting.path).map(BarsTab::title);
    }
    of(setting.section).iter().find(|t| t.groups.contains(&setting.group)).map(|t| t.title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry;

    /// The "Try it" buttons have a card of their own on their page.
    fn drawn_apart(s: &Setting) -> bool {
        s.group == alerts::TRY
    }

    #[test]
    fn every_setting_of_a_tabbed_page_is_on_exactly_one_tab() {
        for section in [
            Section::Dock,
            Section::Launcher,
            Section::WindowSwitcher,
            Section::Notifications,
            Section::Osd,
            Section::Displays,
            Section::Audio,
            Section::Network,
            Section::Power,
            Section::Input,
            Section::DateTime,
            Section::Compositor,
        ] {
            assert!(of(section).len() > 1, "{section:?}");
            for s in registry::in_section(section).filter(|s| !drawn_apart(s)) {
                let n = of(section).iter().filter(|t| t.groups.contains(&s.group)).count();
                assert_eq!(n, 1, "{} ({}) is on {n} tabs", s.path, s.group);
            }
        }
    }

    #[test]
    fn every_group_of_a_tab_holds_settings() {
        for tab in &SECTION_TABS {
            for group in tab.groups {
                assert!(registry::in_section(tab.section).any(|s| s.group == *group), "{:?}/{}: {group}", tab.section, tab.slug);
            }
            assert!(mandara_ui::icons::ICON_NAMES.contains(&tab.icon), "{}", tab.icon);
        }
    }

    /// Short groups: a page of open cards stays easy to look through.
    #[test]
    fn no_group_of_the_dock_is_a_long_list() {
        for tab in of(Section::Dock) {
            for group in tab.groups {
                let n = registry::in_section(Section::Dock).filter(|s| s.group == *group).count();
                assert!(n <= 10, "{group}: {n}");
            }
        }
    }

    #[test]
    fn routes_round_trip_and_never_name_two_tabs() {
        for tab in &SECTION_TABS {
            assert_eq!(parse(tab.section, tab.slug), Some(tab));
            for alias in tab.aliases {
                assert_eq!(parse(tab.section, alias), Some(tab), "{alias}");
            }
        }
        assert_eq!(parse(Section::Dock, " Look ").map(|t| t.slug), Some("appearance"));
        assert_eq!(parse(Section::Dock, "history"), None);
        assert!(of(Section::About).is_empty());
    }

    #[test]
    fn a_setting_knows_its_tab() {
        let title = |path: &str| title_for(registry::by_path(path).unwrap());
        assert_eq!(title("/dock/grain/style"), Some("Appearance"));
        assert_eq!(title("/launcher/providers/emoji/prefix"), Some("Search"));
        assert_eq!(title("/bar/chip_spacing"), Some("Layout"));
        assert_eq!(title("/notifications/quiet_from"), Some("Do not disturb"));
        assert_eq!(title("/night_light/enabled"), Some("Night light"));
        assert_eq!(title("/power/low_percent"), Some("Battery"));
        assert_eq!(title("/weather/enabled"), Some("Weather"));
        assert_eq!(title("/theme/mode"), None);
    }
}
