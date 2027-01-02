//! What a plugin may ask the shell to do: every command of the shell, sorted
//! into areas and levels.
//!
//! `shell.read:<area>` lets a plugin run the commands of one [`Area`] that
//! only tell it something; `shell.control:<area>` lets it run all of them.
//! The person grants and revokes each area in Studio. Within an area a
//! command's [`Level`] says how careful the shell is with it: some run at
//! once, some only right after a click or key press in the plugin, some only
//! after the shell itself asked the person, and some never, whatever is
//! granted (passwords, permissions, plugins, the settings file, previews of
//! security prompts).
//!
//! [`TABLE`] is the one place that decides. It lists every command by its
//! exact path; a command that isn't listed can't be run by a plugin, and a
//! test in the shell fails until a new one is added here. Arguments may
//! have their own line (`session do lock`), and the longest match wins.

use mandara_i18n::tk;
use mandara_services::self_update::companions::INSTALL_ACTION_PREFIX;
use serde_json::{Map, Value};

/// Most words of one command, and most bytes in all of them.
pub const MAX_WORDS: usize = 24;
pub const MAX_BYTES: usize = 8 * 1024;
/// Most bytes of a command the person is asked about: all of it is shown.
pub const MAX_ASK_BYTES: usize = 400;

/// A part of the shell a plugin can be let into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Area {
    Audio,
    Media,
    Display,
    Appearance,
    Layout,
    Network,
    Bluetooth,
    Power,
    Session,
    Windows,
    Apps,
    Notifications,
    Clipboard,
    Capture,
    Planner,
    Files,
    System,
    Updates,
    Devices,
    Web,
    Ai,
    Location,
    Faith,
    Games,
}

impl Area {
    pub const ALL: [Self; 24] = [
        Self::Audio, Self::Media, Self::Display, Self::Appearance, Self::Layout, Self::Network, Self::Bluetooth, Self::Power, Self::Session, Self::Windows, Self::Apps, Self::Notifications,
        Self::Clipboard, Self::Capture, Self::Planner, Self::Files, Self::System, Self::Updates, Self::Devices, Self::Web, Self::Ai, Self::Location, Self::Faith, Self::Games,
    ];

    /// Its name in `plugin.toml`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Media => "media",
            Self::Display => "display",
            Self::Appearance => "appearance",
            Self::Layout => "layout",
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Power => "power",
            Self::Session => "session",
            Self::Windows => "windows",
            Self::Apps => "apps",
            Self::Notifications => "notifications",
            Self::Clipboard => "clipboard",
            Self::Capture => "capture",
            Self::Planner => "planner",
            Self::Files => "files",
            Self::System => "system",
            Self::Updates => "updates",
            Self::Devices => "devices",
            Self::Web => "web",
            Self::Ai => "ai",
            Self::Location => "location",
            Self::Faith => "faith",
            Self::Games => "games",
        }
    }

    /// The area called `id`; the error lists them all.
    pub fn parse(id: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|a| a.id() == id).ok_or_else(|| format!("`{id}` isn't an area of the shell (one of {})", Self::ALL.map(Self::id).join(", ")))
    }

    /// Its name for people (a `tk` key).
    pub fn label(self) -> &'static str {
        match self {
            Self::Audio => tk("Volume, sound devices and equalizer"),
            Self::Media => tk("Music, radio and soundscapes"),
            Self::Display => tk("Displays, brightness and night light"),
            Self::Appearance => tk("Themes, wallpapers, icons and fonts"),
            Self::Layout => tk("Bars, dock, panels and desktop"),
            Self::Network => tk("Wi-Fi, network and VPN"),
            Self::Bluetooth => tk("Bluetooth devices"),
            Self::Power => tk("Battery, power profile and keep awake"),
            Self::Session => tk("Lock, sleep, log out and shut down"),
            Self::Windows => tk("Windows, workspaces and compositor"),
            Self::Apps => tk("Apps, launcher and tray"),
            Self::Notifications => tk("Notifications and progress"),
            Self::Clipboard => tk("Clipboard history"),
            Self::Capture => tk("Screenshots, recording and color picker"),
            Self::Planner => tk("Notes, tasks, calendar and timers"),
            Self::Files => tk("Drives, shared files, shelves and backups"),
            Self::System => tk("Processes, services and system details"),
            Self::Updates => tk("Software updates"),
            Self::Devices => tk("Phone and smart home"),
            Self::Web => tk("Weather, feeds and online services"),
            Self::Ai => tk("AI chat, models and translation"),
            Self::Location => tk("Your location and time zone"),
            Self::Faith => tk("Prayer times, Quran and hadith"),
            Self::Games => tk("Games"),
        }
    }

    /// The icon Studio shows beside it.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Audio => "volume-high",
            Self::Media => "music",
            Self::Display => "monitor",
            Self::Appearance => "palette",
            Self::Layout => "layers",
            Self::Network => "wifi-4",
            Self::Bluetooth => "bluetooth",
            Self::Power => "battery",
            Self::Session => "power",
            Self::Windows => "window",
            Self::Apps => "grid",
            Self::Notifications => "bell",
            Self::Clipboard => "clipboard",
            Self::Capture => "camera",
            Self::Planner => "calendar",
            Self::Files => "folder",
            Self::System => "cpu",
            Self::Updates => "download",
            Self::Devices => "phone",
            Self::Web => "cloud",
            Self::Ai => "message",
            Self::Location => "globe",
            Self::Faith => "crescent",
            Self::Games => "gamepad",
        }
    }

    /// Whether some of its commands stop to ask the person.
    pub fn asks(self) -> bool {
        TABLE.iter().any(|(area, level, _)| *area == self && *level == Level::Ask)
    }
}

/// How careful the shell is with a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Only tells something.
    Read,
    /// Only tells something, but private enough (copied text, logs) that it
    /// needs a click or key press in the plugin.
    ReadAfterClick,
    /// Changes something small and easily undone; may repeat, as from a
    /// slider or a schedule.
    Change,
    /// Changes something that would surprise the person unasked: needs a
    /// click or key press in the plugin, one for each.
    ChangeAfterClick,
    /// Ends the session, installs, removes, runs a program or reaches files:
    /// needs a click, and then the shell asks the person itself.
    Ask,
    /// Never, whatever is granted.
    Never,
}

impl Level {
    /// Its name in `mandara commands --json` and the documentation.
    pub fn id(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ReadAfterClick => "read-after-click",
            Self::Change => "change",
            Self::ChangeAfterClick => "change-after-click",
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }

    /// Whether `shell.read:<area>` is enough.
    pub fn reads(self) -> bool {
        matches!(self, Self::Read | Self::ReadAfterClick)
    }

    /// Whether it needs a click or key press in the plugin.
    pub fn needs_click(self) -> bool {
        matches!(self, Self::ReadAfterClick | Self::ChangeAfterClick | Self::Ask)
    }
}

use Area as A;
use Level::{Ask, Change, ChangeAfterClick as Click, Never, Read, ReadAfterClick as Peek};

/// Every command of the shell with its area and level. A line longer than a
/// command's path is about its first arguments, [`ANY`] being any word.
///
/// What goes to an address or a path the plugin chose, runs something, adds
/// trust or switches another plugin on asks, however harmless it looks: a
/// click in the plugin says nothing about where it leads.
pub const TABLE: &[(Area, Level, &[&str])] = &[
    (A::Audio, Read, &["audio devices", "audio status", "audio streams", "audio mute-all status", "sound list", "sounds status", "sounds themes", "equalizer status", "equalizer presets"]),
    (A::Audio, Change, &[
        "audio input next", "audio input set", "audio mic volume set", "audio mute", "audio output next", "audio output set", "audio stream mute", "audio stream output", "audio stream volume", "audio volume down",
        "audio volume set", "audio volume up", "equalizer", "equalizer band", "equalizer device", "equalizer preamp", "equalizer preset", "equalizer rename", "equalizer save", "sound apply", "sound play", "sounds enable",
        "sounds play", "sounds preview",
    ]),
    // The microphone never comes on by itself.
    (A::Audio, Click, &["audio mic mute", "audio mute-all", "equalizer delete", "sound remove"]),
    (A::Audio, Ask, &["equalizer export", "equalizer import", "sound import", "sound install"]),
    (A::Media, Read, &["media status", "radio stations", "radio status", "soundscapes status"]),
    (A::Media, Change, &[
        "media next", "media play-pause", "media previous", "media seek", "media volume set", "radio favourite", "radio mute", "radio next", "radio pause", "radio play", "radio previous", "radio sleep", "radio stop",
        "radio toggle", "radio volume", "soundscapes pause", "soundscapes play", "soundscapes preset", "soundscapes sleep", "soundscapes toggle", "soundscapes volume",
    ]),
    (A::Media, Click, &["radio remove"]),
    (A::Media, Ask, &["radio add"]),
    (A::Display, Read, &["brightness status", "display brightness status", "display list", "display profile list", "nightlight status"]),
    (A::Display, Change, &["brightness down", "brightness set", "brightness up", "display brightness", "nightlight", "nightlight preview", "nightlight schedule", "nightlight temperature"]),
    (A::Display, Click, &["display confirm", "display dismiss", "display persist", "display profile apply", "display profile delete", "display profile save", "display revert", "display set", "display test", "display unpersist"]),
    (A::Appearance, Read, &[
        "boot list", "boot status", "cursor list", "depth status", "fonts list", "fonts search", "fonts sources", "icons list", "look list", "motion presets", "studio look list", "theme apps status", "theme current", "theme list",
        "wallgen list", "wallgen palettes", "wallgen recipe show", "wallgen schedule status", "wallgen status", "wallgen styles", "wallpaper current", "wallpaper depth-mask status", "wallpaper list", "wallpaper slideshow status",
    ]),
    (A::Appearance, Change, &[
        "cursor apply", "depth place-clock", "depth regenerate", "fonts reload", "icons apply", "icons reload", "look apply", "motion preset", "studio look apply", "studio look follow-shell", "theme apps catalog",
        "theme desktop-colors", "theme mode", "theme next", "theme set", "theme wallpaper", "wallgen cancel", "wallgen recipe random", "wallgen recipe set", "wallgen recipe variation",
        "wallpaper depth-mask", "wallpaper next", "wallpaper picker", "wallpaper random", "wallpaper slideshow", "wallpaper slideshow hours", "wallpaper slideshow interval", "wallpaper slideshow next",
        "wallpaper slideshow option", "wallpaper slideshow order", "wallpaper slideshow previous", "wallpaper slideshow transition",
    ]),
    // These take a path, delete something, or fetch a file.
    (A::Appearance, Click, &[
        "fonts sources refresh", "fonts sync", "look delete", "look duplicate", "look rename", "look restore", "look save", "theme apps disable", "theme seeds", "wallgen generate",
        "wallgen remix", "wallpaper output", "wallpaper set", "wallpaper slideshow folder", "wallpaper slideshow playlist", "wallpaper slideshow source",
    ]),
    (A::Appearance, Ask, &[
        "boot apply", "boot import", "boot install", "boot restore", "cursor import", "cursor install", "cursor remove", "depth download", "fonts install", "fonts remove", "fonts sources add", "fonts sources remove", "icons import",
        "icons install", "icons remove", "look export", "look import", "theme apps enable", "theme apps import", "theme export", "wallgen schedule",
    ]),
    // Writes a picture over any file it is given.
    (A::Appearance, Never, &["wallpaper render-preview"]),
    (A::Layout, Read, &["bars list", "dock status", "hotcorners status", "keybinds list", "launcher looks", "osd kinds", "panel floating", "profile list", "shell state", "side-bars status", "sidebar tab list"]),
    (A::Layout, Change, &[
        "bar display", "bar hide", "bar layout", "bar position", "bar show", "bar style", "bar toggle", "bars disable", "bars enable", "bars layout", "bars name", "bars position", "bars primary", "bars reorder", "bars style",
        "desktop edit", "desktop menu", "desktop widgets", "dock", "dock add", "dock applications", "dock move", "dock pin", "dock toggle-pin", "dock unpin", "keybinds hide", "keybinds show", "keybinds toggle", "launcher",
        "launcher look", "launcher placement", "menu", "osd", "osd show", "panel", "panel dock", "panel float", "panel pin", "panel unpin", "side-bar pin", "side-bar show", "side-bar style", "side-bars", "side-bars join",
        "sidebar", "sidebar pin", "sidebar tab add", "sidebar tab icon", "sidebar tab move", "sidebar tab open", "sidebar tab rename", "sidebar tab widget move", "sidebar tab widget remove", "studio",
    ]),
    (A::Layout, Click, &["bars add", "bars duplicate", "bars remove", "profile delete", "profile save", "sidebar tab remove"]),
    // A corner does whatever the person chose for it, a program included. A
    // profile may hold every setting, an older choice of permissions too. A
    // card switches its plugin on.
    (A::Layout, Ask, &["hotcorners trigger", "profile apply", "sidebar tab widget add"]),
    // Presses another plugin's button.
    (A::Layout, Never, &["desktop widgets press"]),
    (A::Network, Read, &[
        "net-speed addresses", "net-speed status", "network agent", "network devices", "network hotspot status", "network ipv4 show", "network saved list", "network status", "network vpn list", "network wifi list", "tailscale status",
        "uptime status",
    ]),
    (A::Network, Change, &["network wifi scan"]),
    (A::Network, Click, &[
        "net-speed public-ip", "net-speed test", "network hotspot stop", "network saved autoconnect", "network saved priority", "network vpn down", "network vpn up", "network wifi connect", "network wifi disconnect",
        "network wifi hidden", "network wifi power", "tailscale down", "tailscale up", "uptime check",
    ]),
    (A::Network, Ask, &["network hotspot start", "network ipv4 set", "network saved forget", "network vpn import", "network vpn remove", "tailscale exit-node"]),
    // The hotspot's password, and pretend password prompts.
    (A::Network, Never, &["network hotspot share", "network secrets-demo"]),
    (A::Bluetooth, Read, &["bluetooth adapters", "bluetooth agent", "bluetooth status"]),
    (A::Bluetooth, Change, &["bluetooth refresh", "bluetooth scan"]),
    // Any of these can take the keyboard or mouse away.
    (A::Bluetooth, Click, &["bluetooth adapter", "bluetooth auto-connect", "bluetooth connect", "bluetooth connect-trusted", "bluetooth disconnect", "bluetooth power", "bluetooth rename"]),
    (A::Bluetooth, Ask, &["bluetooth forget", "bluetooth pair", "bluetooth trust"]),
    (A::Bluetooth, Never, &["bluetooth pairing-demo"]),
    (A::Power, Read, &["idle status", "power alerts", "power battery", "power history", "power status", "presentation status"]),
    (A::Power, Change, &["power cycle", "power profile", "presentation off"]),
    // Switching idle off, or staying awake, stops the screen locking itself.
    (A::Power, Click, &["idle enable", "idle fade-preview", "idle keep-awake", "keep-awake", "power alert-test", "power charge-limit", "presentation on", "presentation toggle"]),
    (A::Session, Read, &["session boot-entries", "session entries"]),
    (A::Session, Change, &["session menu"]),
    (A::Session, Click, &["lock", "session do lock", "session do suspend", "session run lock", "session run suspend"]),
    (A::Session, Ask, &["quit", "restart", "session do", "session reboot-to", "session run"]),
    // A pretend lock screen.
    (A::Session, Never, &["lock --demo", "lock --stop-demo"]),
    (A::Windows, Read, &["compositor check", "compositor clients", "compositor monitors", "compositor shortcuts state", "compositor status", "input cursor-themes", "input layouts", "switcher status", "window active", "window list", "workspace list"]),
    (A::Windows, Change, &[
        "compositor overview toggle", "switcher", "window focus", "window fullscreen", "window maximize", "window minimize", "workspace cycle-layout", "workspace tag-window", "workspace toggle", "workspace view",
    ]),
    (A::Windows, Click, &["compositor reload", "compositor snooze", "window close"]),
    // `dispatch` can run any program; the others write compositor files.
    (A::Windows, Ask, &["compositor dispatch", "compositor fix", "compositor install-include", "compositor sync"]),
    (A::Windows, Never, &["switcher bind"]),
    (A::Apps, Read, &["apps autostart list", "apps defaults", "apps installed", "apps jobs", "apps owner", "apps preferred", "launcher emoji", "launcher workflow list", "tray status"]),
    // Everything the launcher finds, and which apps are used when.
    (A::Apps, Peek, &["launcher search", "launcher usage list"]),
    (A::Apps, Change, &["launcher pin", "launcher unhide", "launcher unpin", "tray open"]),
    (A::Apps, Click, &[
        "apps autostart disable", "apps autostart remove", "apps con", "apps jobs cancel", "apps playhead", "apps skwir", "launcher hide", "launcher icon", "launcher rename", "launcher synonyms", "launcher usage reset",
        "tray activate", "tray click", "tray menu", "tray scroll", "tray secondary",
    ]),
    (A::Apps, Ask, &["apps autostart add", "apps autostart enable", "apps default set", "apps install", "apps jobs trash-file", "apps uninstall", "launcher run", "launcher workflow run"]),
    (A::Notifications, Read, &["notifications rules list", "notifications status", "progress list"]),
    (A::Notifications, Change, &[
        "notifications clear", "notifications dismiss", "notifications dnd", "notifications send", "progress clear", "progress done", "progress fail", "progress remove", "progress set", "progress start", "progress touch", "progress wait",
    ]),
    (A::Notifications, Click, &["notifications invoke", "notifications reply", "notifications rules add", "notifications rules remove"]),
    // Messages and one-time codes.
    (A::Notifications, Peek, &["notifications list"]),
    (A::Clipboard, Read, &["clipboard kinds"]),
    (A::Clipboard, Peek, &["clipboard collection show", "clipboard collections", "clipboard kind", "clipboard list", "clipboard search", "clipboard view"]),
    (A::Clipboard, Change, &["clipboard collection add", "clipboard collection create", "clipboard collection remove", "clipboard collection rename", "clipboard pin", "clipboard unpin"]),
    (A::Clipboard, Click, &["clipboard clear", "clipboard collection delete", "clipboard copy", "clipboard delete", "clipboard record"]),
    (A::Clipboard, Ask, &["clipboard copy * paste", "clipboard edit"]),
    (A::Capture, Read, &["color-picker history", "color-picker show", "record backends", "record recent", "record status"]),
    (A::Capture, Change, &["color-picker clear", "color-picker select", "record pause", "record stop"]),
    (A::Capture, Click, &["color-picker demo", "color-picker pick", "record", "screenshot"]),
    // Reads the text of any file it is given.
    (A::Capture, Ask, &["ocr", "panel capture"]),
    (A::Planner, Read, &[
        "breaks status", "calendar", "calendar day", "calendar event list", "clock now", "notes list", "notes search", "notes show", "notes topics", "notes topics show", "pomodoro status", "todo list", "todo lists", "todo lists show",
        "world-clock at", "world-clock list", "world-clock search",
    ]),
    // A calendar's address is often its key.
    (A::Planner, Peek, &["calendar sources"]),
    (A::Planner, Change, &[
        "breaks now", "breaks pause", "breaks resume", "breaks skip", "breaks snooze", "calendar event add", "calendar goto", "calendar open", "calendar refresh", "notes add", "notes append", "notes move", "notes topics add",
        "notes topics color", "notes topics move", "notes topics rename", "pomodoro", "todo add", "todo done", "todo lists add", "todo lists color", "todo lists move", "todo lists rename", "todo move", "todo undo", "world-clock add",
        "world-clock remove",
    ]),
    (A::Planner, Click, &["calendar event edit", "calendar event remove", "calendar remove", "notes delete", "notes topics remove", "todo clear-done", "todo lists remove", "todo remove"]),
    (A::Planner, Ask, &["calendar add", "notes export"]),
    (A::Files, Read, &["backups list", "backups storage mounts", "dock stack list", "dock trash status", "drives list", "share status", "stash", "stash list"]),
    (A::Files, Change, &["stash hide", "stash new", "stash restore", "stash show"]),
    (A::Files, Click, &[
        "backups cancel", "backups check", "backups start", "dock stack", "drives eject", "drives lock", "drives mount", "drives unmount", "share stop", "stash add", "stash clear", "stash close",
    ]),
    (A::Files, Ask, &[
        "backups cleanup confirm", "backups cleanup locations", "backups cleanup preview", "backups cleanup review", "backups init", "backups restore", "backups storage confirm", "backups storage inspect", "backups storage preview",
        "dock trash", "drives open", "drives unlock", "share clipboard", "share file", "share screenshot", "share text",
    ]),
    (A::System, Read, &[
        "containers list", "containers stats", "crashes list", "diagnostics frames", "diagnostics memory", "diagnostics views", "hooks list", "hooks status", "info", "language list", "permissions apps", "permissions inspect", "ping",
        "ports list", "privacy status", "screentime app", "screentime today", "screentime week", "services failed", "services list", "services status", "system resources",
    ]),
    // Command lines can hold passwords.
    (A::System, Peek, &["containers logs", "crashes info", "processes list", "services logs"]),
    (A::System, Change, &["crashes seen", "diagnostics views reset"]),
    (A::System, Click, &["language set", "screentime track"]),
    (A::System, Ask, &[
        "containers pause", "containers restart", "containers start", "containers stop", "containers unpause", "hooks test", "ports kill", "processes kill", "screentime reset", "services disable", "services enable",
        "services restart", "services start", "services stop",
    ]),
    // Permissions, secrets, plugins and the settings file (a plugin has
    // `settings:` for its share of that), and previews that pass for real
    // security prompts.
    (A::System, Never, &[
        "authenticator add", "authenticator code", "authenticator copy", "authenticator demo", "authenticator list", "authenticator remove", "authenticator scan", "config apply", "config export", "config get", "config import",
        "config patch", "config reload", "config reset", "config set", "config show", "debug panic", "keepassxc", "keyring-prompt", "permissions set", "permissions undo", "plugins commands", "plugins disable", "plugins enable",
        "plugins launch", "plugins list", "plugins live", "plugins reload", "plugins remove", "plugins restore", "plugins run", "plugins settings", "plugins vet", "polkit",
    ]),
    (A::Updates, Read, &["updates job", "updates list", "updates news", "updates nixos diff", "updates nixos generations", "updates sources"]),
    (A::Updates, Change, &["updates check"]),
    (A::Updates, Click, &["updates cancel"]),
    (A::Updates, Ask, &["updates apply", "updates nixos run", "updates run"]),
    (A::Devices, Read, &["home states", "phone devices"]),
    (A::Devices, Click, &["home action * toggle", "phone action * ping", "phone action * reject", "phone action * ring", "phone send"]),
    // A scene or a script may open a door; pairing trusts a device.
    (A::Devices, Ask, &["home action", "phone action"]),
    (A::Web, Read, &["ci status", "feeds items", "feeds list", "git list", "reddit status", "reddit subscriptions", "weather"]),
    (A::Web, Change, &["ci refresh", "feeds read", "feeds read-all", "feeds refresh", "feeds save", "feeds unread", "feeds unsave", "git refresh", "reddit posts", "reddit thread", "universe search", "weather refresh"]),
    (A::Web, Click, &["feeds unsubscribe", "reddit open", "reddit subscribe", "reddit unsubscribe"]),
    // These go to any address, which can carry text away; `git fetch` runs
    // what the repository's own settings say.
    (A::Web, Ask, &["feeds discover", "feeds export", "feeds import", "feeds refresh *", "feeds subscribe", "git fetch", "universe open"]),
    (A::Ai, Read, &["agent status", "ai loaded", "ai models", "models list", "translate languages"]),
    (A::Ai, Change, &["ai chat stop"]),
    // Sends text out, downloads gigabytes or fills the graphics card.
    (A::Ai, Click, &["agent preview", "ai chat new", "ai chat send", "ai load", "ai unload", "translate text"]),
    (A::Ai, Ask, &["agent prepare", "agent purge", "models download", "models remove"]),
    (A::Location, Read, &["location", "time", "time zones"]),
    (A::Location, Click, &["location geocode", "location locate", "location search", "location set"]),
    (A::Location, Ask, &["time auto", "time zone"]),
    (A::Faith, Read, &[
        "hadith bookmarks", "hadith collections", "hadith peek", "hadith search", "hadith show", "hadith status", "hadith today", "jannah paths", "jannah peek", "jannah reminders", "jannah saved", "jannah search", "jannah show",
        "jannah step peek", "jannah today", "prayer adhan", "prayer next", "prayer peek", "prayer today", "quran bookmarks", "quran editions", "quran peek", "quran search", "quran status", "quran surahs", "quran today",
    ]),
    (A::Faith, Change, &[
        "hadith bookmark", "hadith language", "jannah language", "jannah next", "jannah open", "jannah path", "jannah prev", "jannah reminders add", "jannah reminders count", "jannah reminders morning", "jannah reminders off",
        "jannah reminders remove", "jannah save", "jannah step", "jannah step done", "jannah unsave", "prayer adhan play", "prayer adhan stop", "prayer language", "quran bookmark add", "quran bookmark remove", "quran language", "quran load",
        "quran open", "quran pause", "quran play", "quran read", "quran resume", "quran stop",
    ]),
    (A::Faith, Click, &["hadith copy-image", "hadith download", "hadith remove", "jannah copy-image", "prayer adhan download", "prayer adhan remove", "quran copy-image", "quran download", "quran remove"]),
    (A::Games, Read, &["2048 status", "minesweeper status", "number-slide status", "picture-puzzle status", "sudoku status"]),
    (A::Games, Change, &["2048", "minesweeper", "number-slide", "picture-puzzle", "sudoku"]),
];

/// States `subscribe` can follow: the shell already keeps them, so telling
/// a plugin about a change costs no process and no polling.
pub const WATCHED: &[&str] = &[
    "audio status", "bars list", "bluetooth status", "dock status", "media status", "network status", "nightlight status", "notifications status", "privacy status", "side-bars status", "theme current",
    "wallpaper current", "weather", "window active", "window list", "workspace list",
];

/// Commands whose last word is the whole new value: a newer one makes an
/// older one that still waits pointless (a slider being dragged).
const SETTERS: &[&str] = &[
    "audio mic volume set", "audio stream volume", "audio volume set", "brightness set", "display brightness", "equalizer band", "equalizer preamp", "media seek", "media volume set", "nightlight preview", "nightlight temperature",
    "radio volume", "soundscapes volume",
];

/// What `words` sets, without the value, when it is one of [`SETTERS`].
pub fn setter(words: &[String]) -> Option<&[String]> {
    // It takes the seconds to show it after the value.
    if let [a, b, _, _] = words
        && a == "nightlight"
        && b == "preview"
    {
        return Some(&words[..2]);
    }
    let (_, target) = words.split_last()?;
    let named = |line: &str| line.split(' ').count() <= target.len() && line.split(' ').zip(target).all(|(a, b)| a == b);
    SETTERS.iter().any(|line| named(line)).then_some(target)
}

/// The table's line for a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub area: Area,
    pub level: Level,
    /// How many words of the command the line names.
    pub words: usize,
}

/// Stands for any one word in a line of [`TABLE`]: `home action * toggle`.
pub const ANY: &str = "*";

/// The longest line of [`TABLE`] that `words` starts with.
pub fn rule(words: &[String]) -> Option<Rule> {
    let first = words.first()?;
    let mut best: Option<Rule> = None;
    for (area, level, lines) in TABLE {
        for line in *lines {
            // Most lines are about another command: one comparison.
            if !line.strip_prefix(first.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')) {
                continue;
            }
            let count = line.split(' ').count();
            if count <= words.len() && best.is_none_or(|b| count > b.words) && line.split(' ').zip(words).all(|(a, b)| a == ANY || a.eq_ignore_ascii_case(b)) {
                best = Some(Rule { area: *area, level: *level, words: count });
            }
        }
    }
    best
}

/// [`rule`] for a command the shell knows by `path` with these arguments:
/// the line must name the whole path, so a command nobody sorted yet is
/// refused rather than taken for the shorter one it starts like.
pub fn rule_for(path: &str, args: &[String]) -> Option<Rule> {
    let words: Vec<String> = path.split_whitespace().map(str::to_string).chain(args.iter().cloned()).collect();
    let mut rule = rule(&words).filter(|r| r.words >= path.split_whitespace().count())?;
    // The Install button of one of the shell's own notifications.
    if path == "notifications invoke" && args.get(1).is_some_and(|action| action.starts_with(INSTALL_ACTION_PREFIX)) {
        rule.level = Level::Ask;
    }
    Some(rule)
}

/// The command of a `run` or `watch` request: `{"command": ["audio",
/// "volume", "set", "40"]}`. Words, never a line to be split: a value with
/// spaces stays one word.
pub fn words(payload: &Map<String, Value>) -> Result<Vec<String>, String> {
    let Some(Value::Array(given)) = payload.get("command") else { return Err("`command` must be a list of words, such as [\"audio\", \"volume\", \"set\", \"40\"]".into()) };
    if given.is_empty() || given.len() > MAX_WORDS {
        return Err(format!("a command has from 1 to {MAX_WORDS} words"));
    }
    let mut out = Vec::with_capacity(given.len());
    let mut bytes = 0;
    for word in given {
        let word = match word {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return Err("every word of the command must be text or a number".into()),
        };
        bytes += word.len();
        if word.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return Err("a word of the command has control characters".into());
        }
        out.push(word);
    }
    if bytes > MAX_BYTES {
        return Err(format!("the command is {bytes} bytes (at most {MAX_BYTES})"));
    }
    Ok(out)
}

/// Whether a plugin with `area` granted (`control`: to change it too) may
/// run `rule`'s command, and why not. `activated`: a click or key press in
/// the plugin is being handled.
pub fn check(rule: Option<Rule>, words: &[String], area: Area, control: bool, activated: bool) -> Result<Rule, String> {
    let name = || words.iter().take(rule.map_or(2, |r| r.words)).map(String::as_str).collect::<Vec<_>>().join(" ");
    let Some(rule) = rule else { return Err(format!("`{}` isn't a command plugins can run (see `mandara commands`)", name())) };
    if rule.level == Level::Never {
        return Err(format!("`{}` is never open to plugins", name()));
    }
    let wanted = |rule: Rule| if rule.level.reads() { "read" } else { "control" };
    if rule.area != area {
        return Err(format!("`{}` needs `shell.{}:{}`, not this area", name(), wanted(rule), rule.area.id()));
    }
    if !control && !rule.level.reads() {
        return Err(format!("`{}` changes something: it needs `shell.control:{}`", name(), area.id()));
    }
    if rule.level.needs_click() && !activated {
        return Err(format!("`{}` only works right after a click or key press in the plugin", name()));
    }
    Ok(rule)
}

/// Every action [`rule_for`] is stricter with, as [`choices`] tells it:
/// [`INSTALL_ACTION_PREFIX`] and anything after it.
const INSTALL_CHOICE: &str = "* mandara.companion-install:*";

/// The longer lines about `path`'s arguments, with their levels: `home
/// action` has `* toggle`.
pub fn choices(path: &str) -> impl Iterator<Item = (&'static str, Level)> {
    let owned = path.to_string();
    let install = (path == "notifications invoke").then_some((INSTALL_CHOICE, Level::Ask));
    TABLE.iter().flat_map(|(_, level, lines)| lines.iter().map(move |line| (*line, *level))).filter_map(move |(line, level)| Some((line.strip_prefix(owned.as_str())?.strip_prefix(' ')?, level))).chain(install)
}

/// Text of a plugin's as the shell may show it in its own question: control
/// characters and the ones that reorder or hide text become a visible mark.
pub fn plain(text: &str) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}');
    text.chars().map(|c| if hidden(c) { '\u{fffd}' } else { c }).collect()
}

/// The command as the question shows it: words with spaces in quotes, so
/// where one ends is never in doubt.
pub fn shown(words: &[String]) -> String {
    let quoted = |w: &String| {
        let w = plain(w);
        let bare = !w.is_empty() && !w.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\\'));
        if bare { w } else { format!("\"{}\"", w.replace('\\', "\\\\").replace('"', "\\\"")) }
    };
    words.iter().map(quoted).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn split(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_string).collect()
    }

    fn level(line: &str) -> Option<Level> {
        rule(&split(line)).map(|r| r.level)
    }

    #[test]
    fn every_line_is_there_once_and_every_area_has_a_name() {
        let mut seen = std::collections::HashSet::new();
        for (_, _, lines) in TABLE {
            for line in *lines {
                assert!(seen.insert(*line), "`{line}` is listed twice");
                assert_eq!(line.split_whitespace().collect::<Vec<_>>().join(" "), **line, "`{line}` is spaced oddly");
            }
        }
        for area in Area::ALL {
            assert_eq!(Area::parse(area.id()), Ok(area));
            assert!(TABLE.iter().any(|(a, level, _)| *a == area && *level == Level::Read), "{area:?} has nothing to read");
        }
        assert!(Area::parse("everything").is_err() && Area::parse("*").is_err());
    }

    /// Mandara's own offer to install a program is never one click in a
    /// plugin away.
    #[test]
    fn installing_from_a_notification_asks() {
        let args = |line: &str| split(line);
        let level = |line: &str| rule_for("notifications invoke", &args(line)).unwrap().level;
        assert_eq!(level("7 default"), Level::ChangeAfterClick);
        assert_eq!(level(&format!("7 {INSTALL_ACTION_PREFIX}agent")), Level::Ask);
        // `mandara commands --json` says it too.
        assert_eq!(INSTALL_CHOICE, format!("* {INSTALL_ACTION_PREFIX}*"));
        assert!(choices("notifications invoke").any(|c| c == (INSTALL_CHOICE, Level::Ask)));
    }

    #[test]
    fn the_longest_line_decides() {
        assert_eq!(level("session do lock"), Some(Level::ChangeAfterClick));
        assert_eq!(level("session do shutdown confirm"), Some(Level::Ask));
        assert_eq!(level("session do"), Some(Level::Ask));
        assert_eq!(level("switcher next"), Some(Level::Change));
        assert_eq!(level("switcher bind"), Some(Level::Never));
        assert_eq!(level("dock trash status"), Some(Level::Read));
        assert_eq!(level("dock trash empty confirm"), Some(Level::Ask));
        // The same command, by what it is asked to do.
        assert_eq!(level("home action light.studio toggle"), Some(Level::ChangeAfterClick));
        assert_eq!(level("home action script.open_door activate"), Some(Level::Ask));
        assert_eq!(level("phone action 1 accept"), Some(Level::Ask));
        assert_eq!(level("phone action 1 ring"), Some(Level::ChangeAfterClick));
        assert_eq!(level("clipboard copy 4"), Some(Level::ChangeAfterClick));
        assert_eq!(level("clipboard copy 4 paste"), Some(Level::Ask));
        assert_eq!(level("feeds refresh"), Some(Level::Change));
        assert_eq!(level("feeds refresh https://example.org/?q=secret"), Some(Level::Ask));
        // Capitals don't get around a stricter line.
        assert_eq!(level("switcher BIND"), Some(Level::Never));
        // A word that only starts alike isn't the command.
        assert_eq!(level("audiophile status"), None);
        assert_eq!(level(""), None);
    }

    /// Found by reading what each command does: private answers, addresses
    /// and paths a plugin picks, new trust and other plugins.
    #[test]
    fn what_looks_harmless_but_is_not_needs_more_than_a_grant() {
        for line in ["notifications list", "processes list", "launcher search x", "clipboard list", "services logs x"] {
            assert_eq!(level(line), Some(Level::ReadAfterClick), "{line}");
        }
        for line in ["sidebar tab widget add Focus other-plugin", "feeds subscribe https://a.example", "feeds discover a.example", "calendar add https://a.example", "radio add https://a.example", "universe open https://a.example", "git fetch /tmp/x", "bluetooth pair x", "wallgen schedule on --keep 1", "hotcorners trigger top-left", "containers start x"] {
            assert_eq!(level(line), Some(Level::Ask), "{line}");
        }
        for line in ["keep-awake on", "idle keep-awake on", "presentation on"] {
            assert_eq!(level(line), Some(Level::ChangeAfterClick), "{line}");
        }
        assert!(!WATCHED.iter().any(|w| level(w) != Some(Level::Read)), "a followed state needs no click, so it holds nothing private");
    }

    #[test]
    fn a_new_subcommand_is_refused_until_it_is_sorted() {
        // Only `dock` matches, but the shell knows the command by a longer path.
        assert_eq!(rule_for("dock detonate", &[]), None);
        assert!(rule_for("dock", &["on".into()]).is_some());
        assert!(rule_for("dock trash", &["empty".into()]).is_some_and(|r| r.level == Level::Ask));
    }

    #[test]
    fn secrets_permissions_and_other_plugins_are_out_of_reach() {
        for line in ["config set /plugins/grants {}", "config show", "plugins enable x", "plugins run a b", "permissions set a b c d true", "authenticator code mail", "keepassxc unlock", "polkit demo", "network hotspot share", "lock --demo", "desktop widgets press a b", "wallpaper render-preview ~/.config/mandara/config.toml"] {
            let words = split(line);
            for area in Area::ALL {
                assert!(check(rule(&words), &words, area, true, true).is_err(), "{line}");
            }
        }
    }

    #[test]
    fn an_area_opens_only_its_own_commands() {
        let run = |line: &str, area, control, click| {
            let words = split(line);
            check(rule(&words), &words, area, control, click).map(|r| r.level)
        };
        assert_eq!(run("audio status", Area::Audio, false, false), Ok(Level::Read));
        assert_eq!(run("audio volume set 40", Area::Audio, true, false), Ok(Level::Change));
        assert!(run("audio volume set 40", Area::Audio, false, true).unwrap_err().contains("shell.control:audio"));
        assert!(run("audio volume set 40", Area::Media, true, true).unwrap_err().contains("shell.control:audio"));
        assert!(run("network status", Area::Audio, true, true).unwrap_err().contains("shell.read:network"));
        assert!(run("audio mic mute", Area::Audio, true, false).unwrap_err().contains("click"));
        assert_eq!(run("session do shutdown", Area::Session, true, true), Ok(Level::Ask));
        assert!(run("session do shutdown", Area::Session, true, false).is_err());
        assert!(run("clipboard list", Area::Clipboard, false, false).is_err());
        assert_eq!(run("clipboard list", Area::Clipboard, false, true), Ok(Level::ReadAfterClick));
    }

    #[test]
    fn a_command_is_words_within_bounds() {
        let parse = |v: Value| words(v.as_object().unwrap());
        assert_eq!(parse(json!({ "command": ["notes", "add", "two words", 4] })), Ok(vec!["notes".into(), "add".into(), "two words".into(), "4".into()]));
        for bad in [json!({}), json!({ "command": "audio mute" }), json!({ "command": [] }), json!({ "command": ["a", null] }), json!({ "command": ["a\u{0}b"] }), json!({ "command": ["a\u{1b}[2J"] })] {
            assert!(parse(bad).is_err());
        }
        assert!(parse(json!({ "command": vec!["a"; MAX_WORDS + 1] })).is_err());
        assert!(parse(json!({ "command": ["notes", "add", "x".repeat(MAX_BYTES)] })).is_err());
    }

    #[test]
    fn only_states_can_be_followed_and_only_values_replace_each_other() {
        for line in WATCHED {
            assert_eq!(level(line), Some(Level::Read), "{line}");
        }
        for line in SETTERS {
            assert_eq!(level(line), Some(Level::Change), "{line}");
        }
        assert_eq!(setter(&split("audio stream volume 7 40")), Some(split("audio stream volume 7").as_slice()));
        assert_ne!(setter(&split("audio stream volume 7 40")), setter(&split("audio stream volume 8 40")));
        // Adding twice is two things.
        assert_eq!(setter(&split("notes append 3 more")), None);
        assert_eq!(setter(&split("nightlight preview 3400 3")), setter(&split("nightlight preview 3500")));
        assert_eq!(setter(&split("audio volume set")), None);
    }

    #[test]
    fn the_question_shows_exactly_what_would_run() {
        let words: Vec<String> = ["compositor", "dispatch", "exec rm -rf \"$HOME\"", "", "safe\u{202e}evil\u{200b}\n"].map(str::to_string).into();
        assert_eq!(shown(&words), "compositor dispatch \"exec rm -rf \\\"$HOME\\\"\" \"\" safe\u{fffd}evil\u{fffd}\u{fffd}");
    }
}
