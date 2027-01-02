//! The declarative settings registry: every user-facing option as data
//! (section, group, config path, control, ranges, search text). One generic
//! engine reads and writes `ShellConfig` through JSON pointers, so adding a
//! setting is one entry — no bespoke UI code.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use mandara_config::ShellConfig;
use mandara_config::surfaces::ranges;
use mandara_i18n::{t, tf, tk, tr};
use mandara_services::jannah::reminders as jannah_reminders;
use mandara_ui::games::jigsaw::model::NewPicture;
use serde_json::Value;

pub mod alert_settings;
mod bar_display_settings;
pub mod bars;
pub mod context_menu_settings;
pub mod desktop_settings;
pub(crate) mod desktop_widgets_settings;
pub(crate) mod glass_settings;
pub(crate) mod grain_settings;
mod integration_settings;
mod local_ai_settings;
#[cfg(test)]
mod look_tests;
mod motion_settings;
mod platform_settings;
pub mod recorder_settings;
pub mod section_tabs;
pub mod side_bar_settings;
mod storage_settings;
pub(crate) mod studio_settings;
pub mod surface_settings;
pub mod system_settings;
mod tuning_settings;
pub mod workflow_settings;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    AiShellAgent,
    /// The overview Studio opens on: live shell status, quick settings and
    /// a card per navigation group.
    Home,
    /// Looks, designed and wallpaper themes, light / dark, palette tuning,
    /// style, icons and app themes: every color-and-shape choice on one page.
    Themes,
    /// App templates: browse catalogs, review and apply them, and edit the
    /// user's own template document.
    Templates,
    Bars,
    Launcher,
    /// The app dock (W4).
    Dock,
    /// Alt-Tab window switcher and screen time (W4).
    WindowSwitcher,
    /// Popups, rules, do not disturb, history (W3).
    Notifications,
    /// On-screen display kinds and look (W3).
    Osd,
    Wallpaper,
    /// The desktop: its widgets (clocks, system monitor, decorations…),
    /// cards and visualizers, and the right-click menu, on three tabs.
    Desktop,
    Displays,
    Audio,
    /// Wi-Fi, VPN, hotspot, saved networks, Bluetooth devices (W6).
    Network,
    LoginScreen,
    /// Lock screen look (W5).
    LockScreen,
    /// Idle stages, lock behaviour, battery alerts, the session menu and
    /// event hooks (W1).
    Power,
    /// Clock formats, calendars, location and weather (W5).
    DateTime,
    Users,
    /// Keyboard, mouse, touchpad and cursor (W6).
    Input,
    Shortcuts,
    Motion,
    /// Default apps, autostart, preferred apps (W6).
    Applications,
    /// Microphone / camera / screen-share indicators (W3).
    Privacy,
    General,
    Typography,
    Plugins,
    /// Apps and libraries built with GPUI.
    GpuiUniverse,
    Compositor,
    Performance,
    /// Settings profiles, export / import, recent changes (W6).
    Profiles,
    Maintenance,
    About,
}

impl Section {
    pub const ALL: [Section; 34] = [
        Section::AiShellAgent,
        Section::Home,
        Section::Themes,
        Section::Templates,
        Section::Bars,
        Section::Launcher,
        Section::Dock,
        Section::WindowSwitcher,
        Section::Notifications,
        Section::Osd,
        Section::Wallpaper,
        Section::Desktop,
        Section::Displays,
        Section::Audio,
        Section::Network,
        Section::LoginScreen,
        Section::LockScreen,
        Section::Power,
        Section::DateTime,
        Section::Users,
        Section::Input,
        Section::Shortcuts,
        Section::Motion,
        Section::Applications,
        Section::Privacy,
        Section::General,
        Section::Typography,
        Section::Plugins,
        Section::GpuiUniverse,
        Section::Compositor,
        Section::Performance,
        Section::Profiles,
        Section::Maintenance,
        Section::About,
    ];

    /// English title: matches command-line section names and keys element
    /// ids. Display [`Section::label`] instead.
    pub fn title(self) -> &'static str {
        match self {
            Section::AiShellAgent => tk("AI Shell Agent"),
            Section::Home => tk("Home"),
            Section::Themes => tk("Themes"),
            Section::Templates => tk("Templates"),
            Section::Bars => tk("Bars"),
            Section::Launcher => tk("Launcher"),
            Section::Dock => tk("Dock"),
            Section::WindowSwitcher => tk("Window Switcher"),
            Section::Notifications => tk("Notifications"),
            Section::Osd => tk("On-Screen Displays"),
            Section::Privacy => tk("Privacy"),
            Section::Wallpaper => tk("Wallpaper"),
            Section::Desktop => tk("Desktop"),
            Section::Displays => tk("Displays"),
            Section::Audio => tk("Audio & Media"),
            Section::Network => tk("Network & Bluetooth"),
            Section::Input => tk("Input"),
            Section::Applications => tk("Applications"),
            Section::Profiles => tk("Profiles & Backups"),
            Section::Power => tk("Power & Idle"),
            Section::LoginScreen => tk("Login & Lock Screens"),
            Section::LockScreen => tk("Lock Appearance"),
            Section::DateTime => tk("Date, Time & Location"),
            Section::Users => tk("Users"),
            Section::Shortcuts => tk("Keyboard Shortcuts"),
            Section::Motion => tk("Motion"),
            Section::General => tk("General"),
            Section::Typography => tk("Typography"),
            Section::Plugins => tk("Plugins"),
            Section::GpuiUniverse => tk("GPUI Universe"),
            Section::Compositor => tk("Compositor"),
            Section::Performance => tk("Performance"),
            Section::Maintenance => tk("Maintenance"),
            Section::About => tk("About"),
        }
    }

    /// The title in the current language.
    pub fn label(self) -> String {
        tr(self.title())
    }

    /// The line under the page's title: what the page is for (`tk` text;
    /// display it with `tr`).
    pub fn subtitle(self) -> &'static str {
        match self {
            Section::AiShellAgent => {
                tk("Describe what you want; the agent turns it into Mandara commands")
            }
            Section::Home => tk("Your shell at a glance"),
            Section::Themes => tk("Colours, light and dark, shapes and app themes"),
            Section::Templates => tk("App templates and their sources"),
            Section::Bars => tk("Layout, plugins and the look of every bar"),
            Section::Launcher => tk("How apps, files and commands are found"),
            Section::Dock => tk("Pinned apps, placement and behaviour"),
            Section::WindowSwitcher => tk("Alt+Tab and screen time"),
            Section::Notifications => tk("Popups, rules, do not disturb and history"),
            Section::Osd => tk("Volume, brightness and the other pop-up indicators"),
            Section::Privacy => tk("Who is using your microphone, camera and screen"),
            Section::Wallpaper => tk("The picture behind everything, and how it changes"),
            Section::Desktop => tk("Widgets, cards, visualizers and the right-click menu"),
            Section::Displays => tk("Resolution, scale and the arrangement of your screens"),
            Section::Audio => tk("Output, input, per-app volume and media"),
            Section::Network => tk("Wi-Fi, VPN, hotspot and Bluetooth devices"),
            Section::Input => tk("Keyboard, mouse, touchpad and cursor"),
            Section::Applications => tk("Default apps, autostart and preferred apps"),
            Section::Profiles => tk("Recent changes, saved profiles, export and import"),
            Section::Power => tk("Idle stages, battery, the session menu and hooks"),
            Section::LoginScreen => tk("How the login and lock screens look"),
            Section::LockScreen => tk("How the lock screen looks and what it shows"),
            Section::DateTime => tk("Clock formats, calendars, location and weather"),
            Section::Users => tk("The accounts on this computer and their pictures"),
            Section::Shortcuts => tk("Key bindings for Mandara and your compositor"),
            Section::Motion => tk("Springs, speed and reduced motion"),
            Section::General => tk("Language, keyrings and the basics"),
            Section::Typography => tk("Fonts and text sizes everywhere"),
            Section::Plugins => tk("Discover, install and manage plugins"),
            Section::GpuiUniverse => tk("Apps and libraries built with GPUI"),
            Section::Compositor => tk("Window rules, layouts and your compositor's settings"),
            Section::Performance => tk("What the shell uses, live"),
            Section::Maintenance => tk("Health checks, downloads, caches and backups"),
            Section::About => tk("Version, updates and what's new"),
        }
    }

    /// Sidebar icon; the launcher's Studio entries use the same one
    /// (`mandara_ui::overlays::STUDIO_SECTIONS`, checked by a test).
    pub fn icon(self) -> &'static str {
        match self {
            Section::AiShellAgent => "zap",
            Section::Home => "grid",
            Section::Themes => "droplet",
            Section::Templates => "layers",
            Section::Wallpaper => "image",
            Section::Desktop => "clock",
            Section::Typography => "text-scan",
            Section::Motion => "waves",
            Section::Bars => "window",
            Section::Dock => "box",
            Section::Launcher => "search",
            Section::WindowSwitcher => "copy",
            Section::Notifications => "bell",
            Section::Osd => "sliders",
            Section::Displays => "monitor",
            Section::Audio => "volume-high",
            Section::Network => "wifi-4",
            Section::Power => "power",
            Section::Input => "pointer",
            Section::Shortcuts => "keyboard",
            Section::DateTime => "calendar",
            Section::Applications => "package",
            Section::Users => "user",
            Section::LoginScreen => "key",
            Section::LockScreen => "lock",
            Section::Privacy => "shield",
            Section::Plugins => "zap",
            Section::GpuiUniverse => "globe",
            Section::Compositor => "tiles",
            Section::General => "globe",
            Section::Profiles => "download",
            Section::Performance => "gauge",
            Section::Maintenance => "refresh",
            Section::About => "note",
        }
    }

    /// The sidebar group this section sits in (`None` for Home, pinned
    /// above the groups).
    pub fn group(self) -> Option<NavGroup> {
        NavGroup::ALL.into_iter().find(|g| {
            g.sections().contains(&if self == Section::LockScreen {
                Section::LoginScreen
            } else {
                self
            })
        })
    }
}

/// The sidebar's information architecture: sections grouped by what they
/// shape, in reading order. Home sits above the groups.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NavGroup {
    /// How everything looks and moves.
    LookAndFeel,
    /// The shell's own surfaces.
    Desktop,
    /// Hardware, connectivity and the session.
    System,
    /// Who can get in, and what apps can see.
    Security,
    /// Plugins and the compositor.
    Extend,
    /// Studio and the shell themselves.
    Mandara,
}

impl NavGroup {
    pub const ALL: [NavGroup; 6] = [
        NavGroup::LookAndFeel,
        NavGroup::Desktop,
        NavGroup::System,
        NavGroup::Security,
        NavGroup::Extend,
        NavGroup::Mandara,
    ];

    /// Stable id (persisted collapse state, element ids).
    pub fn id(self) -> &'static str {
        match self {
            NavGroup::LookAndFeel => "look-and-feel",
            NavGroup::Desktop => "desktop",
            NavGroup::System => "system",
            NavGroup::Security => "security",
            NavGroup::Extend => "extend",
            NavGroup::Mandara => "mandara",
        }
    }

    /// English title; display it with `tr`.
    pub fn title(self) -> &'static str {
        match self {
            NavGroup::LookAndFeel => tk("Look & Feel"),
            NavGroup::Desktop => tk("Desktop"),
            NavGroup::System => tk("System"),
            NavGroup::Security => tk("Security & Accounts"),
            NavGroup::Extend => tk("Extend"),
            NavGroup::Mandara => tk("Mandara"),
        }
    }

    pub fn sections(self) -> &'static [Section] {
        use Section::*;
        match self {
            NavGroup::LookAndFeel => &[Themes, Templates, Wallpaper, Desktop, Typography, Motion],
            NavGroup::Desktop => &[Bars, Dock, Launcher, WindowSwitcher, Notifications, Osd],
            NavGroup::System => &[
                Displays,
                Audio,
                Network,
                Power,
                Input,
                Shortcuts,
                DateTime,
                Applications,
            ],
            NavGroup::Security => &[Users, LoginScreen, Privacy],
            NavGroup::Extend => &[Plugins, GpuiUniverse, Compositor, AiShellAgent],
            NavGroup::Mandara => &[General, Profiles, Performance, Maintenance, About],
        }
    }

    /// Parses [`NavGroup::id`].
    pub fn parse(id: &str) -> Option<NavGroup> {
        NavGroup::ALL.into_iter().find(|g| g.id() == id)
    }
}

/// Sections in sidebar order: Home, then each group's.
pub fn nav_order() -> impl Iterator<Item = Section> {
    std::iter::once(Section::Home).chain(
        NavGroup::ALL
            .into_iter()
            .flat_map(|g| g.sections().iter().copied()),
    )
}

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Toggle,
    Slider {
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
    },
    /// `(json value, label)`; values are strings unless they parse as JSON.
    Choice(&'static [(&'static str, &'static str)]),
    Text {
        placeholder: &'static str,
    },
    /// Text that maps empty → `null`.
    OptionalText {
        placeholder: &'static str,
    },
    Number {
        min: f64,
        max: f64,
    },
    /// An icon: bundled name, `distro`, icon-theme name or image path,
    /// chosen from a visual picker.
    Icon,
    /// A daily time `HH:MM`, edited with hour / minute steppers.
    Time,
    /// A list of daily times `HH:MM`: a stepper for each, add and remove.
    Times,
    /// A number that may be unset (`null` = "keep my compositor's value").
    OptionalSlider {
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
        default: f64,
    },
    /// A button running a shell command over IPC (`button` is `tk()` text).
    Command {
        button: &'static str,
        args: &'static [&'static str],
    },
    /// The wallpaper depth model: installed or not, Download with live
    /// progress, errors with Retry (no value of its own).
    DepthModel,
    /// A list of strings, edited as comma-separated text.
    List {
        placeholder: &'static str,
    },
    /// A font family from the searchable picker of installed fonts (any
    /// typed name is allowed too). `follows`: the setting an empty value
    /// falls back to (offered as "Default"); `None` = always set.
    Font {
        follows: Option<&'static str>,
    },
    /// The screen recorders on this computer and what each supports (no
    /// value of its own).
    RecorderBackends,
    /// A sound device by server name from the live list (`""` = the
    /// default one): an input (microphone) or an output.
    Device {
        input: bool,
    },
    /// A display (output name) from the live list (`""` = the focused one).
    Display,
    /// Stash's edge catchers: a switch per screen edge that refuses an edge
    /// another feature uses, naming it and offering to free the edge (its
    /// values live under `/plugins/settings/stash/edge_*`).
    StashEdges,
}

impl Control {
    /// Whether the control edits a value (else it is a button or a status).
    pub fn has_value(&self) -> bool {
        !matches!(
            self,
            Control::Command { .. }
                | Control::DepthModel
                | Control::RecorderBackends
                | Control::StashEdges
        )
    }
}

#[derive(Clone, Debug)]
pub struct Setting {
    pub section: Section,
    pub group: &'static str,
    /// JSON pointer into the serialized config (`/bar/height`).
    pub path: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub control: Control,
    /// Value used when the key is absent (plugin settings tables). Boxed:
    /// few settings have one, and an inline JSON value would add 64 bytes
    /// to every one of the ~860 entries.
    pub default: Option<Box<Value>>,
}

impl Setting {
    /// Matches the English text and its translation.
    pub fn matches(&self, query: &str) -> bool {
        search_text(self, mandara_i18n::language()).contains(&query.to_lowercase())
    }
}

/// Separates the fields of a setting's search text, so a query never
/// matches across two of them.
const SEARCH_FIELD_SEP: char = '\u{1f}';

/// One setting's lowercase search text: its label, help, group, page and
/// sub-tab in English, its config path, and the translated fields when
/// the language isn't English.
fn search_text(s: &Setting, lang: mandara_i18n::Lang) -> String {
    let tab = section_tabs::title_for(s);
    let english = [
        s.label,
        s.help,
        s.group,
        s.section.title(),
        tab.unwrap_or_default(),
    ];
    let mut text = String::new();
    for field in english.iter().chain(std::iter::once(&s.path)) {
        text.push_str(&field.to_lowercase());
        text.push(SEARCH_FIELD_SEP);
    }
    if lang != mandara_i18n::Lang::En {
        for field in english.iter().filter(|f| !f.is_empty()) {
            text.push_str(&tr(field).to_lowercase());
            text.push(SEARCH_FIELD_SEP);
        }
    }
    text
}

/// Every setting's search text for one language, built on the first search
/// and rebuilt only when the language changes, so typing allocates nothing
/// per setting.
struct SearchIndex {
    lang: mandara_i18n::Lang,
    texts: Box<[Box<str>]>,
}

/// The last query's hits (indices into [`settings`]): Studio's sidebar and
/// page both ask for them on every frame while the query is unchanged.
struct LastSearch {
    lang: mandara_i18n::Lang,
    query: Box<str>,
    hits: Rc<[u16]>,
}

thread_local! {
    static SEARCH_INDEX: RefCell<Option<SearchIndex>> = const { RefCell::new(None) };
    static LAST_SEARCH: RefCell<Option<LastSearch>> = const { RefCell::new(None) };
}

/// The settings matching `query` (case-insensitive, English and the current
/// language), as indices into [`settings`] in registry order. Repeated
/// calls with the same query and language return the cached hits.
pub fn search(query: &str) -> Rc<[u16]> {
    let lang = mandara_i18n::language();
    let cached = LAST_SEARCH.with(|l| {
        l.borrow()
            .as_ref()
            .filter(|l| l.lang == lang && &*l.query == query)
            .map(|l| l.hits.clone())
    });
    if let Some(hits) = cached {
        return hits;
    }
    let q = query.to_lowercase();
    let hits: Rc<[u16]> = SEARCH_INDEX.with(|index| {
        let mut index = index.borrow_mut();
        if !index.as_ref().is_some_and(|i| i.lang == lang) {
            *index = Some(SearchIndex {
                lang,
                texts: settings()
                    .iter()
                    .map(|s| search_text(s, lang).into_boxed_str())
                    .collect(),
            });
        }
        let texts = &index.as_ref().expect("built above").texts;
        texts
            .iter()
            .enumerate()
            .filter(|(_, text)| text.contains(&q))
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .collect()
    });
    LAST_SEARCH.with(|l| {
        *l.borrow_mut() = Some(LastSearch {
            lang,
            query: query.into(),
            hits: hits.clone(),
        })
    });
    hits
}

fn s(
    section: Section,
    group: &'static str,
    path: &'static str,
    label: &'static str,
    help: &'static str,
    control: Control,
) -> Setting {
    Setting {
        section,
        group,
        path,
        label,
        help,
        control,
        default: None,
    }
}

/// The Sudoku levels.
const SUDOKU_LEVELS: &[(&str, &str)] = &[
    ("easy", tk("Easy")),
    ("medium", tk("Medium")),
    ("hard", tk("Hard")),
    ("expert", tk("Expert")),
];
/// How many pieces a picture puzzle is cut into, more or less.
const PUZZLE_PIECES: &[(&str, &str)] = &[("12", "12"), ("24", "24"), ("48", "48"), ("96", "96"), ("150", "150"), ("300", "300")];
/// The minesweeper levels.
const MINES_LEVELS: &[(&str, &str)] = &[
    ("beginner", tk("Beginner")),
    ("intermediate", tk("Intermediate")),
    ("expert", tk("Expert")),
    ("custom", tk("Custom")),
];
/// Where the picture of a new puzzle comes from.
const PUZZLE_PICTURES: &[(&str, &str)] = &[
    (NewPicture::Online.id(), tk("Online photo")),
    (NewPicture::Builtin.id(), tk("Built-in picture")),
    (NewPicture::Wallpaper.id(), tk("My wallpaper")),
    (NewPicture::Own.id(), tk("One I choose")),
];
/// What online photos show.
const PUZZLE_SUBJECTS: &[(&str, &str)] = {
    const ALL: [mandara_services::commons::Subject; 9] = mandara_services::commons::Subject::ALL;
    const CHOICES: [(&str, &str); ALL.len()] = {
        let mut all = [("", ""); ALL.len()];
        let mut i = 0;
        while i < ALL.len() {
            all[i] = (ALL[i].id(), ALL[i].name());
            i += 1;
        }
        all
    };
    &CHOICES
};
/// The looks of a game's sidebar card.
const GAME_STYLES: &[(&str, &str)] = &[
    ("solid", tk("Solid")),
    ("glass", tk("Glass")),
    ("minimal", tk("Minimal")),
];
/// Which theme colour a game leans on.
const GAME_ACCENTS: &[(&str, &str)] = &[
    ("primary", tk("Primary")),
    ("secondary", tk("Secondary")),
    ("tertiary", tk("Tertiary")),
];

fn sd(
    section: Section,
    group: &'static str,
    path: &'static str,
    label: &'static str,
    help: &'static str,
    control: Control,
    default: Value,
) -> Setting {
    Setting {
        section,
        group,
        path,
        label,
        help,
        control,
        default: Some(Box::new(default)),
    }
}

/// Choice labels are `tk()`-marked English; display them with `tr()`.
const LAYOUTS: &[(&str, &str)] = &[
    ("minimal-edge", tk("Edge frame")),
    ("floating-pills", tk("Glass pills")),
    ("contiguous-island", tk("Island")),
    ("hairline", tk("Hairline")),
    ("micro", tk("Micro pill")),
    ("notch", tk("Notch")),
];
/// Tri-state for optional booleans: unset keeps the compositor's value.
const TRI: &[(&str, &str)] = &[
    ("null", tk("Your config")),
    ("true", tk("On")),
    ("false", tk("Off")),
];

/// A slider over a named config [`Span`](mandara_config::surfaces::Span).
pub(crate) fn span(r: mandara_config::surfaces::Span, unit: &'static str) -> Control {
    Control::Slider {
        min: f64::from(r.min),
        max: f64::from(r.max),
        step: f64::from(r.step),
        unit,
    }
}

fn optional(min: f64, max: f64, step: f64, unit: &'static str, default: f64) -> Control {
    Control::OptionalSlider {
        min,
        max,
        step,
        unit,
        default,
    }
}

pub(crate) const ICON_STYLES: &[(&str, &str)] =
    &[("monochrome", tk("Monochrome")), ("color", tk("Color"))];
/// Surface grain (`mandara_config::grain`), in `GrainStyle::ALL` /
/// `GrainTint::ALL` order: shared by every surface that offers grain.
pub(crate) const GRAIN_STYLES: &[(&str, &str)] = &[
    ("none", tk("None")),
    ("fine", tk("Fine")),
    ("film", tk("Film")),
    ("paper", tk("Paper fibre")),
    ("speckle", tk("Speckle")),
];
pub(crate) const GRAIN_TINTS: &[(&str, &str)] = &[
    ("neutral", tk("Neutral")),
    ("surface", tk("Surface colour")),
];
/// `[plugins.settings.workspaces] labels` and `[plugins.settings.active-window] show`.
const WORKSPACE_LABELS: &[(&str, &str)] = &[
    ("auto", tk("Number, or a short name")),
    ("number", tk("Number")),
    ("dots", tk("Dots")),
];
const ACTIVE_WINDOW_SHOW: &[(&str, &str)] = &[
    ("app-and-title", tk("App and title")),
    ("app", tk("App")),
    ("title", tk("Title")),
];
/// Slider step of the active window's maximum width, px.
const ACTIVE_WINDOW_WIDTH_STEP: f64 = 20.0;
/// Language names stay in their own script (`tr` leaves them as they are).
const LOCALES: &[(&str, &str)] = &[
    ("auto", tk("System")),
    ("english", "English"),
    ("arabic", "العربية"),
    ("persian", "فارسی"),
    ("urdu", "اردو"),
    ("spanish", "Español"),
    ("french", "Français"),
    ("portuguese", "Português"),
    ("italian", "Italiano"),
    ("german", "Deutsch"),
    ("turkish", "Türkçe"),
    ("russian", "Русский"),
    ("hindi", "हिन्दी"),
    ("marathi", "मराठी"),
    ("bengali", "বাংলা"),
    ("telugu", "తెలుగు"),
    ("indonesian", "Bahasa Indonesia"),
    ("swahili", "Kiswahili"),
    ("vietnamese", "Tiếng Việt"),
    ("chinese", "简体中文"),
    ("japanese", "日本語"),
    ("korean", "한국어"),
];
const UNITS: &[(&str, &str)] = &[
    ("metric", tk("Metric (°C, km/h)")),
    ("imperial", tk("Imperial (°F, mph)")),
];
const WEEK: &[(&str, &str)] = &[
    ("monday", tk("Monday")),
    ("sunday", tk("Sunday")),
    ("saturday", tk("Saturday")),
];
const MODES: &[(&str, &str)] = &[("dark", tk("Dark")), ("light", tk("Light"))];
const METHODS: &[(&str, &str)] = &[
    ("egyptian", tk("Egyptian")),
    ("muslim-world-league", tk("MWL")),
    ("umm-al-qura", tk("Umm al-Qura")),
    ("isna", tk("ISNA")),
    ("karachi", tk("Karachi")),
];
const SLEEP_MODES: &[(&str, &str)] = &[
    ("suspend", tk("Suspend")),
    ("hibernate", tk("Hibernate")),
    ("suspend-then-hibernate", tk("Suspend, then hibernate")),
    ("hybrid-sleep", tk("Hybrid")),
];
const ALERT_STYLES: &[(&str, &str)] = &[
    ("both", tk("Notification + OSD")),
    ("notification", tk("Notification")),
    ("osd", tk("OSD")),
    ("off", tk("Off")),
];
const CRITICAL_ACTIONS: &[(&str, &str)] = &[
    ("nothing", tk("Nothing")),
    ("suspend", tk("Sleep")),
    ("hibernate", tk("Hibernate")),
    ("shutdown", tk("Shut down")),
];
const PROFILES: &[(&str, &str)] = &[
    ("null", tk("Leave it")),
    ("power-saver", tk("Power saver")),
    ("balanced", tk("Balanced")),
    ("performance", tk("Performance")),
];
const MENU_STYLES: &[(&str, &str)] = &[
    ("dock", tk("Edge dock")),
    ("grid", tk("Grid")),
    ("cards", tk("Cards")),
];
/// How the session menu's cards line up (`SessionCardsLayout` ids).
pub(crate) const MENU_CARD_LAYOUTS: &[(&str, &str)] =
    &[("row", tk("Row")), ("column", tk("Column"))];
/// Where the session menu's dock opens (`SessionMenuPosition` ids).
pub(crate) const MENU_POSITIONS: &[(&str, &str)] = &[
    ("side", tk("Opposite the sidebar")),
    ("left", tk("Left")),
    ("right", tk("Right")),
    ("top", tk("Top center")),
    ("bottom", tk("Bottom center")),
];
const POWER_PANEL_STYLES: &[(&str, &str)] = &[("classic", tk("Classic")), ("modern", tk("Modern"))];
const MENU_DEFAULTS: &[(&str, &str)] = &[
    ("lock", tk("Lock")),
    ("suspend", tk("Sleep")),
    ("logout", tk("Log out")),
    ("reboot", tk("Restart")),
    ("shutdown", tk("Shut down")),
];
const SCHOOLS: &[(&str, &str)] = &[("shafii", tk("Shafi'i")), ("hanafi", tk("Hanafi"))];
/// A faith plugin's own language: Mandara's, or one of its languages (each
/// named in itself).
/// The plate under app icons in the launcher and the dock.
const APP_ICON_SHAPES: &[(&str, &str)] = &[
    ("squircle", tk("Squircle")),
    ("circle", tk("Circle")),
    ("original", tk("Theme's own")),
];
const PLUGIN_LANGUAGES: &[(&str, &str)] = &[
    ("follow", tk("Follow Mandara")),
    ("en", "English"),
    ("ar", "العربية"),
    ("fa", "فارسی"),
    ("ur", "اردو"),
    ("es", "Español"),
    ("fr", "Français"),
    ("pt", "Português"),
    ("it", "Italiano"),
    ("de", "Deutsch"),
    ("tr", "Türkçe"),
    ("ru", "Русский"),
    ("hi", "हिन्दी"),
    ("mr", "मराठी"),
    ("bn", "বাংলা"),
    ("te", "తెలుగు"),
    ("id", "Bahasa Indonesia"),
    ("sw", "Kiswahili"),
    ("vi", "Tiếng Việt"),
    ("zh", "简体中文"),
    ("ja", "日本語"),
    ("ko", "한국어"),
];
const BOOL_SCHEMES: &[(&str, &str)] = &[
    ("tonal-spot", tk("Tonal spot")),
    ("vibrant", tk("Vibrant")),
    ("expressive", tk("Expressive")),
    ("fidelity", tk("Fidelity")),
    ("fruit-salad", tk("Fruit salad")),
    ("monochrome", tk("Monochrome")),
    ("neutral", tk("Neutral")),
    ("content", tk("Content")),
    ("rainbow", tk("Rainbow")),
];

/// The depth plugin's group on the Wallpaper page.
pub const DEPTH_GROUP: &str = tk("Depth clock");
/// The AUR helper choices (program names are proper nouns).
const AUR_HELPERS: &[(&str, &str)] = &[
    (
        mandara_ui::plugins::updates::AUR_HELPER_AUTO,
        tk("Automatic"),
    ),
    ("paru", "paru"),
    ("yay", "yay"),
    ("pikaur", "pikaur"),
    ("aura", "Aura"),
    ("trizen", "trizen"),
    ("shelly", "Shelly"),
];

/// The AUR helpers installed here (looked up once: Studio's own process).
fn installed_aur_helpers() -> &'static [mandara_services::sysupdate::aur::AurHelper] {
    static INSTALLED: OnceLock<Vec<mandara_services::sysupdate::aur::AurHelper>> = OnceLock::new();
    INSTALLED.get_or_init(mandara_services::updates::installed_aur_helpers)
}

/// Why the AUR helper choice (or one of its choices) can't be picked.
fn aur_helper_locked(raw: Option<&str>) -> Option<&'static str> {
    let installed = installed_aur_helpers();
    if installed.is_empty() {
        return Some(tk(
            "No AUR helper is installed (paru, yay, pikaur, Aura, trizen or Shelly)",
        ));
    }
    let helper = raw.and_then(mandara_services::sysupdate::aur::AurHelper::from_id)?;
    (!installed.contains(&helper)).then_some(tk("Not installed"))
}
/// Step of the model mode's clock-depth slider.
const DEPTH_SPLIT_STEP: f64 = 0.05;

/// Every registered setting, built once (the table is static data).
pub fn settings() -> &'static [Setting] {
    static ALL: OnceLock<Vec<Setting>> = OnceLock::new();
    ALL.get_or_init(build_all)
}

/// The numbers Studio lets the setting at `path` take (`/bar/height` for
/// every bar): its slider's or number field's range, or its choice's
/// values. A plugin's `settings:` change stays inside it. Built once from
/// the table without keeping the table itself (the shell asks this, and
/// only needs the rules).
pub fn number_range(path: &str) -> Option<&'static mandara_plugins::settings_scope::NumberRule> {
    use mandara_plugins::settings_scope::NumberRule;
    static RULES: OnceLock<std::collections::HashMap<&'static str, NumberRule>> = OnceLock::new();
    RULES
        .get_or_init(|| {
            let listed = build_all().into_iter().filter_map(|s| {
                let rule = match s.control {
                    Control::Slider { min, max, .. } | Control::OptionalSlider { min, max, .. } | Control::Number { min, max } => NumberRule::Range(min, max),
                    // A choice of numbers (text weights): exactly those.
                    Control::Choice(choices) => NumberRule::OneOf(choices.iter().map(|(v, _)| v.parse::<f64>().ok()).collect::<Option<Box<[f64]>>>()?),
                    _ => return None,
                };
                Some((s.path, rule))
            });
            listed.chain(UNLISTED_NUMBERS.iter().map(|(path, min, max)| (*path, NumberRule::Range(*min, *max)))).collect()
        })
        .get(path)
}

/// Numbers Studio sets without a slider (the desktop clock is dragged into
/// place on the desktop), with the bounds the shell draws them within.
const UNLISTED_NUMBERS: &[(&str, f64, f64)] = &[("/wallpaper/clock_x", 0.0, 1.0), ("/wallpaper/clock_y", 0.0, 1.0), ("/wallpaper/clock_scale", 0.3, 3.0)];

fn build_all() -> Vec<Setting> {
    let mut all = build();
    all.extend(surface_settings::entries());
    all.extend(desktop_settings::entries());
    all.extend(desktop_widgets_settings::entries());
    all.extend(context_menu_settings::entries());
    all.extend(motion_settings::entries());
    all.extend(alert_settings::entries());
    all.extend(system_settings::entries());
    all.extend(workflow_settings::entries());
    all.extend(recorder_settings::entries());
    all.extend(tuning_settings::entries());
    all.extend(bar_display_settings::entries());
    all.extend(grain_settings::entries());
    all.extend(integration_settings::entries());
    all.extend(storage_settings::entries());
    all.extend(local_ai_settings::entries());
    all.extend(side_bar_settings::entries());
    all.extend(studio_settings::entries(&all));
    all
}

/// The settings of one section, in registry order.
pub fn in_section(section: Section) -> impl Iterator<Item = &'static Setting> {
    settings().iter().filter(move |s| s.section == section)
}

/// The bar clock's "Date in the bar": what the clock widget shows, like its
/// "Show seconds", so it never waits behind Date, time & location (the
/// clock's own settings always offer turning the date off, #260).
const BAR_SHOW_DATE: &str = "/datetime/bar_show_date";

/// The digits and calendar of the desktop clocks and widgets, which work
/// without Date, time & location.
const DESKTOP_CLOCKS: [&str; 2] = ["/datetime/desktop_numerals", "/datetime/desktop_calendar"];

/// Motion's accessibility switches: they never wait behind the plugin.
pub const MOTION_ACCESSIBILITY: [&str; 3] = ["/motion/follow_system", "/motion/intensity", "/motion/reduce_motion"];

/// How the brightness keys and software dimming behave. Both work without
/// the Displays plugin, so their rows never wait behind it.
const BRIGHTNESS_KEYS: [&str; 2] = ["/displays/brightness/", "/displays/soft_brightness/"];

/// The plugin a setting belongs to: its rows show only while that plugin
/// is on (Wallhaven's search options, the cursor settings, the pills).
pub fn required_plugin(path: &str) -> Option<&'static str> {
    if path.starts_with("/wallpaper/wallhaven") {
        Some(mandara_config::upgrade::WALLHAVEN_ID)
    } else if path.starts_with("/wallpaper/depth") {
        // The depth plugin is core (always on): this only files its rows
        // under its own product page instead of the wallpaper plugin's.
        Some(mandara_ui::plugins::wallpaper_depth::ID)
    } else if path.starts_with("/compositor/input/cursor/") {
        Some(mandara_config::upgrade::CURSORS_ID)
    } else if path == "/sounds/desktop_sync" {
        Some(mandara_config::upgrade::SOUND_THEMES_ID)
    } else if path.starts_with("/launcher/providers/universe/") {
        Some(mandara_ui::plugins::gpui_universe::ID)
    } else if compositor_page_path(path) {
        Some(mandara_ui::plugins::compositor::ID)
    } else if path.starts_with("/privacy/") {
        // Offline mode (`/general/offline`) stays reachable while Privacy
        // center is off: it is a safety switch.
        Some(mandara_ui::plugins::privacy_center::ID)
    } else if path.starts_with("/switcher/") {
        Some(mandara_ui::plugins::window_switcher::ID)
    } else if path.starts_with("/typography/") {
        Some(mandara_ui::plugins::typography::ID)
    } else if path.starts_with("/integrations/") {
        // The app themes (Compositor borders matched above).
        Some(mandara_ui::plugins::app_templates::ID)
    } else if path.starts_with("/datetime/") && path != BAR_SHOW_DATE && !DESKTOP_CLOCKS.contains(&path) {
        // The clock's formats (the 24-hour clock and week start stay with
        // General, the bar clock's seconds and date with the bar clock;
        // location, weather and calendar events with theirs).
        Some(mandara_ui::plugins::date_time::ID)
    } else if path.starts_with("/motion/") && !MOTION_ACCESSIBILITY.contains(&path) {
        // The accessibility switches stay reachable while Motion is off.
        Some(mandara_ui::plugins::motion::ID)
    } else if path.starts_with("/osd/") || matches!(path, "/general/osd" | "/general/osd_position") {
        Some(mandara_ui::osd::ID)
    } else if path.starts_with("/displays/") && !path.starts_with("/displays/surfaces/") && !BRIGHTNESS_KEYS.iter().any(|p| path.starts_with(p)) {
        // Where the bar and the other parts show, the brightness keys'
        // settings and the night light stay reachable while Displays is off.
        Some(mandara_ui::plugins::displays::ID)
    } else if path.starts_with("/compositor/input/") {
        // The cursor's rows matched above.
        Some(mandara_ui::plugins::input_devices::ID)
    } else if path == "/apps/run_autostart" {
        // The terminal, file manager and browser Mandara opens stay.
        Some(mandara_ui::plugins::default_apps::ID)
    } else if path.starts_with("/hooks/") {
        Some(mandara_ui::powerctl::hooks::ID)
    } else {
        None
    }
}

/// MangoWM's overview style: the shell's overview reads it itself, so it
/// works without the Compositor plugin and without the drop-in. The rest of
/// `mango_overview` (gap, direction, dimming) only reaches MangoWM through
/// the drop-in.
const MANGO_OVERVIEW_STYLE: &str = "/compositor/mango_overview/style";

/// Cursor options that only reach the compositor through the drop-in. The
/// cursor theme and size are applied by the cursor themes plugin itself.
const COMPOSITOR_CURSOR_OPTIONS: [&str; 4] = [
    "/compositor/input/cursor/hide_when_typing",
    "/compositor/input/cursor/hide_after_secs",
    "/compositor/input/cursor/no_hardware_cursors",
    "/compositor/input/cursor/hide_on_touch",
];

/// The settings of Studio → Compositor: the Compositor plugin's, hidden
/// with its page while it is off. The overview style stays (the overview
/// works without the plugin); input settings and the window animations of
/// Motion stay on their pages, locked by [`compositor_locked`].
fn compositor_page_path(path: &str) -> bool {
    path == "/integrations/compositor_borders"
        || (path.starts_with("/compositor/")
            && !path.starts_with("/compositor/input/")
            && !path.starts_with("/compositor/look/windows/")
            && path != MANGO_OVERVIEW_STYLE)
}

/// Why a setting Mandara writes into the compositor's drop-in (or sends
/// River) does nothing now: the Compositor plugin is off, or "Manage
/// compositor drop-in" is. The cursor theme and size are the cursor themes
/// plugin's (its other options only reach the compositor through the
/// drop-in, so they lock too); KWin's startup entry is written either way.
fn compositor_locked(
    path: &str,
    cfg: &ShellConfig,
    running: Option<mandara_config::compositor::Target>,
) -> Option<&'static str> {
    let written = (path.starts_with("/compositor/")
        && !matches!(path, "/compositor/manage" | "/compositor/doctor_notify")
        && path != MANGO_OVERVIEW_STYLE
        && (!path.starts_with("/compositor/input/cursor/") || COMPOSITOR_CURSOR_OPTIONS.contains(&path)))
        || path == "/integrations/compositor_borders";
    if !written {
        return None;
    }
    if !mandara_ui::plugins::compositor::on(&cfg.plugins) {
        return Some(tk("The Compositor plugin is off, so Mandara doesn't write this to your compositor. Turn it on in Studio → Plugins."));
    }
    let kwin_startup =
        path == "/compositor/autostart" && running == Some(mandara_config::compositor::Target::KWin);
    (!cfg.compositor.manage && !kwin_startup)
        .then_some(tk("Turn on “Manage compositor drop-in” in Studio → Compositor first: until then Mandara writes nothing to your compositor."))
}

/// Why the Compositor page's own editors (window rules, quick looks, the
/// MangoWM tag and Niri column studios) would write nothing now: the same
/// reason the drop-in's setting rows show.
pub fn drop_in_locked(
    cfg: &ShellConfig,
    running: Option<mandara_config::compositor::Target>,
) -> Option<&'static str> {
    compositor_locked("/compositor/window_rules", cfg, running)
}

/// Why `setting` can't be changed under `cfg` right now (`tk` text shown in
/// place of its control), e.g. the launcher's hover edge while the dock
/// owns the bottom edge (`ShellConfig::launcher_hover_enabled`).
pub fn locked(setting: &Setting, cfg: &ShellConfig) -> Option<&'static str> {
    let glass = || glass_settings::locked(setting.path, cfg);
    // These can be off altogether, or a list: that comes first.
    if setting.path.starts_with("/side_bars/") || setting.path.starts_with("/desktop/menu/") {
        return locked_by_itself(setting, cfg).or_else(glass);
    }
    glass().or_else(|| locked_by_itself(setting, cfg))
}

fn locked_by_itself(setting: &Setting, cfg: &ShellConfig) -> Option<&'static str> {
    if setting.path.starts_with("/studio/") && cfg.studio.is_none() {
        return Some(tk("Choose a Studio Look in Themes → Studio first."));
    }
    if let Some(reason) = studio_settings::locked(setting.path) {
        return Some(reason);
    }
    if let Some(reason) = platform_settings::locked(setting.path) {
        return Some(reason);
    }
    if let Some(reason) = integration_settings::locked(setting.path, cfg) {
        return Some(reason);
    }
    if let Some(reason) = system_settings::native_locked(setting.path, running_compositor()) {
        return Some(reason);
    }
    if let Some(reason) = compositor_locked(setting.path, cfg, running_compositor()) {
        return Some(reason);
    }
    if let Some(reason) = motion_settings::locked(setting.path, cfg) {
        return Some(reason);
    }
    if let Some(reason) = bar_display_settings::locked(setting.path, cfg) {
        return Some(reason);
    }
    if let Some(reason) = grain_settings::locked(setting.path, cfg) {
        return Some(reason);
    }
    if let Some(reason) = workflow_settings::locked(setting.path, cfg) {
        return Some(reason);
    }
    match setting.path {
        "/plugins/settings/jannah/reminder_count" | "/plugins/settings/jannah/reminder_start" | "/plugins/settings/jannah/reminder_end"
            if jannah_mode(cfg) != Some(jannah_reminders::SPREAD) =>
        {
            Some(tk("Applies when reminders are spread through the day."))
        }
        "/plugins/settings/jannah/reminder_times" if jannah_mode(cfg) != Some(jannah_reminders::TIMES) => {
            Some(tk("Applies when reminders come at exact times."))
        }
        "/lock/clock_style"
            if setting.control.has_value()
                && cfg.lock_design() != mandara_config::desktop::LockDesign::Mandara =>
        {
            Some(tk("This design sets its own clock layout."))
        }
        "/lock/show_avatar" if cfg.lock_design() == mandara_config::desktop::LockDesign::Meridian => {
            Some(tk("Meridian has no profile picture."))
        }
        "/lock/password_shape_ms"
            if cfg.lock.password_symbols
                != mandara_config::desktop::PasswordSymbols::ShapesToDots =>
        {
            Some(tk(
                "Applies when password symbols morph from shapes into dots.",
            ))
        }
        "/lock/field_style" if cfg.lock_design() == mandara_config::desktop::LockDesign::Meridian => {
            Some(tk("Meridian draws a hairline underline instead of a box."))
        }
        "/lock/avatar_shape"
            if matches!(
                cfg.lock_design(),
                mandara_config::desktop::LockDesign::Meridian
                    | mandara_config::desktop::LockDesign::MaterialYou
            ) =>
        {
            Some(tk("This design uses its own avatar silhouette."))
        }
        path if path.starts_with("/style/glass/") && cfg.style.language != mandara_config::desktop::DesignLanguage::LiquidGlass => Some(tk("Choose Liquid glass as the design language first")),
        path if path.starts_with("/studio/style/glass/") && cfg.studio.as_deref().is_some_and(|studio| studio.style.language != mandara_config::desktop::DesignLanguage::LiquidGlass) => Some(tk("Choose Liquid glass as the design language first")),
        "/style/glass/bend" | "/style/glass/dispersion" | "/style/glass/light" | "/style/glass/tint" | "/style/glass/blur" if !cfg.style.glass.any() => Some(tk("Turn on glass controls, bars or panels first")),
        "/style/slider_visualizer_style" | "/style/slider_visualizer_rate" | "/style/slider_visualizer_sensitivity" | "/style/slider_visualizer_smoothing"
            if cfg.style.slider_visualizer == mandara_config::desktop::SliderVisualizer::Off =>
        {
            Some(tk("Turn on Sliders as visualizers first"))
        }
        "/osd/hide_plasma" if running_compositor() != Some(mandara_config::compositor::Target::KWin) => Some(tk("Plasma only")),
        "/wallpaper/still_on_niri" if running_compositor() != Some(mandara_config::compositor::Target::Niri) => Some(tk("Niri only")),
        "/wallpaper/still_on_niri" if !mandara_ui::backdrop::software_enabled() => Some(tk("Not available here")),
        "/wallpaper/depth_effect" if cfg.wallpaper.still_on_niri && mandara_ui::backdrop::software_enabled() && running_compositor() == Some(mandara_config::compositor::Target::Niri) => Some(tk("Turn off Keep the wallpaper still first")),
        "/launcher/look/type_in_overview" => overview_typing_locked(running_compositor(), cfg.launcher.enabled),
        "/edges/launcher_bottom" if cfg.dock_enabled() => {
            Some(tk("Click only while the dock is on"))
        }
        "/notifications/joined" => alert_settings::joined_locked(cfg),
        "/session_menu/position"
            if cfg.session_menu.style == mandara_config::power::SessionMenuStyle::Grid =>
        {
            Some(tk("The grid always opens in the middle"))
        }
        "/session_menu/position"
            if cfg.session_menu.style == mandara_config::power::SessionMenuStyle::Cards =>
        {
            Some(tk("The cards always open in the middle of the screen"))
        }
        "/session_menu/cards_layout"
            if cfg.session_menu.style != mandara_config::power::SessionMenuStyle::Cards =>
        {
            Some(tk("For the Cards style"))
        }
        "/compositor/autostart"
            if running_compositor() == Some(mandara_config::compositor::Target::River) =>
        {
            Some(tk(
                "River's init controls startup; add or remove Mandara there",
            ))
        }
        path if path.starts_with("/compositor/input/cursor/") => {
            system_settings::cursor_locked(path, running_compositor())
        }
        path if running_compositor() == Some(mandara_config::compositor::Target::Sway)
            && SWAY_LACKS.contains(&path) =>
        {
            Some(tk("Mandara can't set this on Sway"))
        }
        path if (path == "/compositor/look/blur" || SCROLL_LACKS.contains(&path))
            && running_compositor() == Some(mandara_config::compositor::Target::Scroll) =>
        {
            scroll_locked(path, mandara_config::compositor::scroll_blur_known())
        }
        path if running_compositor() == Some(mandara_config::compositor::Target::River)
            && RIVER_LACKS.contains(&path) =>
        {
            Some(tk("River has no such setting"))
        }
        path if path.starts_with("/wallpaper/slideshow/") => {
            desktop_settings::slideshow_locked(path, cfg)
        }
        path if path.starts_with("/desktop/menu/") => context_menu_settings::locked(path, cfg),
        "/wallpaper/transition" => desktop_settings::transition_locked(cfg),
        path if path.starts_with("/wallpaper/sketch/") => desktop_settings::sketch_locked(cfg),
        "/wallpaper/depth/auto_split" | "/wallpaper/depth/download"
            if cfg.wallpaper.depth.mode != mandara_config::DepthMode::Model =>
        {
            Some(tk("For the Model mode"))
        }
        "/wallpaper/depth/split"
            if cfg.wallpaper.depth.mode != mandara_config::DepthMode::Model =>
        {
            Some(tk("For the Model mode"))
        }
        "/wallpaper/depth/split" if cfg.wallpaper.depth.auto_split => {
            Some(tk("Set per wallpaper while the automatic split is on"))
        }
        "/wallpaper/depth/regenerate" | "/wallpaper/depth/place_clock"
            if !cfg.wallpaper.depth_effect =>
        {
            Some(tk("Turn on the depth effect first"))
        }
        path if path.starts_with("/typography/sync/")
            && path != "/typography/sync/enabled"
            && !cfg.typography.sync.enabled =>
        {
            Some(tk("Turn on Apply Mandara fonts to the desktop first"))
        }
        path if path.starts_with("/plugins/settings/screenshot/record_") => {
            recorder_settings::locked(path, cfg)
        }
        "/plugins/settings/updates/aur_helper" => aur_helper_locked(None),
        path => {
            side_bar_settings::locked(path, cfg).or_else(|| surface_settings::locked(path, cfg))
        }
    }
}

/// Negotiated window decorations can change; prime this before drawing controls.
pub(crate) fn set_client_controls(client: bool) {
    studio_settings::set_client_controls(client);
}

/// Whether the compositor can blur behind windows; prime this too.
pub(crate) fn set_blur_support(on: bool) {
    studio_settings::set_blur_support(on);
}

/// How Jannah's reminders are set to come (`None`: not set).
fn jannah_mode(cfg: &ShellConfig) -> Option<&'static str> {
    jannah_reminders::mode(cfg.plugins.setting_str("jannah", "reminders"))
}

/// A line shown in place of `setting`'s help while only part of it applies
/// under `cfg` (`tk` text): more reminders than fit between their two times;
/// the slider handle while the thick sliders' design
/// draws no handle (it still shapes the thin sliders, so it stays editable).
pub fn note(setting: &Setting, cfg: &ShellConfig) -> Option<&'static str> {
    if as_material(setting, cfg).is_some() {
        return Some(tk("Material 3 uses this one until you pick another design"));
    }
    match setting.path {
        "/style/slider_handle" if !cfg.style.slider_design.uses_handle() => Some(tk(
            "Only the thin sliders use it now: the Pill and Segmented designs mark the value without a handle",
        )),
        path if path.starts_with("/plugins/settings/media/visualizer_") && cfg.style.slider_visualizer.progress() => Some(tk(
            "The media panel's progress slider is the visualizer now, so this shows only for sound without a track",
        )),
        "/plugins/settings/radio/show_meter" if cfg.style.slider_visualizer.volume() => Some(tk(
            "The volume slider is the visualizer now, so the radio shows no meter beside it",
        )),
        "/style/card_style"
            if !cfg.style.shadows
                && cfg.style.card_style == mandara_config::desktop::CardStyle::Raised =>
        {
            Some(tk(
                "Raised cards cast no shadow while Shadows is off under Fine-tune",
            ))
        }
        "/plugins/settings/jannah/reminder_count" => {
            let plugins = &cfg.plugins;
            let text = |key, fallback| plugins.setting_str("jannah", key).unwrap_or(fallback);
            jannah_reminders::crowded(
                plugins.setting_str("jannah", "reminders"),
                plugins.setting("jannah", "reminder_count", jannah_reminders::DEFAULT_COUNT),
                text("reminder_start", jannah_reminders::DEFAULT_START),
                text("reminder_end", jannah_reminders::DEFAULT_END),
            )
            .then_some(jannah_reminders::CROWDED)
        }
        path => studio_settings::note(path, cfg),
    }
}

/// Window-look settings Mandara's sway drop-in leaves out: sway has no
/// rounded corners, blur, shadows or animations, and its opacity is a
/// per-window command, not a focused / unfocused setting.
pub(crate) const SWAY_LACKS: &[&str] = &[
    "/compositor/look/rounding",
    "/compositor/look/active_opacity",
    "/compositor/look/inactive_opacity",
    "/compositor/look/blur",
    "/compositor/look/shadows",
    "/compositor/look/animations",
];

/// Window-look settings Mandara's scroll drop-in leaves out: opacity, a
/// per-window command as in Sway.
pub(crate) const SCROLL_LACKS: &[&str] = &["/compositor/look/active_opacity", "/compositor/look/inactive_opacity"];

/// Why a window-look setting does nothing on scroll. `blur`: whether the
/// installed one can blur, once that is known.
fn scroll_locked(path: &str, blur: Option<bool>) -> Option<&'static str> {
    if SCROLL_LACKS.contains(&path) {
        return Some(tk("Mandara can't set this on scroll"));
    }
    (path == "/compositor/look/blur" && blur == Some(false)).then_some(tk("Your version of scroll can't blur behind windows. A newer one can."))
}

/// Window-look settings River has no equivalent of: Sway's list plus gaps
/// (a layout generator's padding, set when it starts).
pub(crate) const RIVER_LACKS: &[&str] = &[
    "/compositor/look/gaps_inner",
    "/compositor/look/gaps_outer",
    "/compositor/look/gaps_follow_bar",
    "/compositor/look/rounding",
    "/compositor/look/active_opacity",
    "/compositor/look/inactive_opacity",
    "/compositor/look/blur",
    "/compositor/look/shadows",
    "/compositor/look/animations",
];

/// Why choice `raw` of `setting` can't be picked under `cfg` right now
/// (shown disabled, with the reason under the choices).
pub fn choice_locked(setting: &Setting, raw: &str, cfg: &ShellConfig) -> Option<&'static str> {
    if let Some(reason) = platform_settings::choice_locked(setting.path, raw) {
        return Some(reason);
    }
    match setting.path {
        path if path.starts_with("/plugins/settings/screenshot/record_") => {
            recorder_settings::choice_locked(path, raw, cfg)
        }
        "/plugins/settings/updates/aur_helper" => aur_helper_locked(Some(raw)),
        _ => None,
    }
}

/// What a click on a locked toggle saves: a toggle that can't apply right
/// now still shows its saved value, and one that is on can be turned off
/// (it stays saved, and would apply again once the setup allows); turning
/// one on waits until it can apply.
pub fn locked_toggle_click(on: bool) -> Option<bool> {
    on.then_some(false)
}

/// A choice the running compositor can't carry out, left out of its control
/// (a value already saved still shows, so it can be changed; the shell
/// does nothing for it): the Overview corner and bar action where the
/// compositor exposes no supported overview action.
pub fn choice_hidden(path: &str, raw: &str) -> bool {
    let corner_action = path == "/bar/middle_click/action"
        || (path.starts_with("/hot_corners/") && path.ends_with("/action"));
    raw == "overview"
        && corner_action
        && matches!(
            running_compositor(),
            Some(
                mandara_config::compositor::Target::Sway
                    | mandara_config::compositor::Target::River
                    | mandara_config::compositor::Target::KWin
                    | mandara_config::compositor::Target::Labwc
                    | mandara_config::compositor::Target::Cosmic
                    | mandara_config::compositor::Target::Drift
                    | mandara_config::compositor::Target::Jay
                    | mandara_config::compositor::Target::Pinnacle
                    | mandara_config::compositor::Target::Zoolander
                    | mandara_config::compositor::Target::Dwl
            )
        )
}

/// Why Mandara can't turn displays off under the running compositor.
pub fn screen_off_locked() -> Option<&'static str> {
    system_settings::native_locked("/idle/locked_screen_off_s", running_compositor())
}

/// Why the running compositor can't be asked to reload its config.
pub fn reload_locked() -> Option<&'static str> {
    system_settings::reload_locked(running_compositor())
}

/// Type in the overview needs a compositor that reports its own overview
/// opening and closing (Niri, Umbriel).
fn overview_typing_locked(running: Option<mandara_config::compositor::Target>, launcher: bool) -> Option<&'static str> {
    use mandara_config::compositor::Target;
    match running {
        Some(Target::Niri | Target::Umbriel) if launcher => None,
        // Typing in the overview opens the launcher, so it needs it on.
        Some(Target::Niri | Target::Umbriel) => Some(tk("Turn on the launcher first")),
        _ => Some(tk("Niri and Umbriel only: other compositors don't report when their overview opens")),
    }
}

/// The compositor Studio runs under, detected once (it can't change while
/// Studio is open).
pub fn running_compositor() -> Option<mandara_config::compositor::Target> {
    use mandara_compositor::CompositorKind;
    use mandara_config::compositor::Target;
    static RUNNING: OnceLock<Option<Target>> = OnceLock::new();
    *RUNNING.get_or_init(|| mandara_compositor::detected().map(CompositorKind::target))
}

thread_local! {
    /// The default config's JSON tree (reset buttons, "changed" checks).
    static DEFAULTS: Rc<Value> = Rc::new(serde_json::to_value(ShellConfig::default()).unwrap_or(Value::Null));
}

/// `setting`'s value in the default config.
pub fn default_value(setting: &Setting) -> Value {
    DEFAULTS.with(|tree| resolve(tree, setting).clone())
}

/// The setting at a config path.
pub fn by_path(path: &str) -> Option<&'static Setting> {
    settings().iter().find(|s| s.path == path)
}

thread_local! {
    /// The JSON tree of the config being rendered, so reading every control
    /// of a page serializes the config once instead of once per control.
    static JSON: RefCell<Option<Primed>> = const { RefCell::new(None) };
    /// The same for the config with the selected bar in front
    /// ([`prime_bar`]), while the Bars page edits another than the primary.
    static BAR_JSON: RefCell<Option<Primed>> = const { RefCell::new(None) };
}

/// A config and its JSON tree. Holding the `Arc` keeps the cache key alive,
/// so a new config can never reuse the address of a cached one.
type Primed = (Arc<ShellConfig>, Rc<Value>);

/// Caches `cfg`'s JSON tree for [`get`] / [`set`]; call once per frame with
/// the snapshot being rendered.
pub fn prime(cfg: &Arc<ShellConfig>) {
    JSON.with_borrow_mut(|slot| prime_slot(slot, cfg));
}

/// Caches the tree of `cfg`, the config with the selected bar in front;
/// `None` lets it go.
pub fn prime_bar(cfg: Option<&Arc<ShellConfig>>) {
    BAR_JSON.with_borrow_mut(|slot| match cfg {
        Some(cfg) => prime_slot(slot, cfg),
        None => *slot = None,
    });
}

fn prime_slot(slot: &mut Option<Primed>, cfg: &Arc<ShellConfig>) {
    if !slot.as_ref().is_some_and(|(cached, _)| Arc::ptr_eq(cached, cfg)) {
        let tree = serde_json::to_value(&**cfg).unwrap_or(Value::Null);
        *slot = Some((cfg.clone(), Rc::new(tree)));
    }
}

/// `cfg` as JSON: the primed tree when `cfg` is a primed snapshot.
fn json_of(cfg: &ShellConfig) -> Rc<Value> {
    let hit = |slot: &Option<Primed>| slot.as_ref().filter(|(cached, _)| std::ptr::eq(&**cached, cfg)).map(|(_, tree)| tree.clone());
    JSON.with_borrow(hit).or_else(|| BAR_JSON.with_borrow(hit)).unwrap_or_else(|| Rc::new(serde_json::to_value(cfg).unwrap_or(Value::Null)))
}

fn build() -> Vec<Setting> {
    use Control::*;
    use Section::*;
    let slider = |min: f64, max: f64, step: f64, unit: &'static str| Slider {
        min,
        max,
        step,
        unit,
    };
    vec![
        // Themes
        s(
            Themes,
            tk("Light & dark"),
            "/theme/mode",
            tk("Appearance"),
            tk("Light or dark surfaces for every theme"),
            Choice(MODES),
        ),
        s(
            Themes,
            tk("Light & dark"),
            "/theme/auto",
            tk("Switch automatically"),
            tk("Follow the desktop's light/dark preference, or switch at set times every day"),
            Choice(
                const {
                    &[
                        ("manual", tk("Off")),
                        ("system", tk("Follow system")),
                        ("schedule", tk("Scheduled")),
                    ]
                },
            ),
        ),
        s(
            Themes,
            tk("Light & dark"),
            "/theme/light_at",
            tk("Light from"),
            tk("Scheduled: switch to light at this time"),
            Time,
        ),
        s(
            Themes,
            tk("Light & dark"),
            "/theme/dark_at",
            tk("Dark from"),
            tk("Scheduled: switch to dark at this time"),
            Time,
        ),
        s(
            Themes,
            tk("Light & dark"),
            "/theme/sync_system",
            tk("Match the desktop"),
            tk("Apps and the desktop switch light or dark with the shell, and the other way round"),
            Toggle,
        ),
        s(
            Themes,
            tk("Colors"),
            "/theme/adjustments/chroma_scale",
            tk("Accent vividness"),
            tk("Scales the chroma of every accent"),
            slider(0.2, 1.8, 0.05, "×"),
        ),
        s(
            Themes,
            tk("Colors"),
            "/theme/adjustments/hue_shift",
            tk("Hue shift"),
            tk("Rotates every hue of the palette"),
            slider(-180.0, 180.0, 1.0, "°"),
        ),
        s(
            Themes,
            tk("Colors"),
            "/theme/adjustments/lightness_shift",
            tk("Lightness"),
            tk("Shifts every token's lightness"),
            slider(-0.15, 0.15, 0.005, ""),
        ),
        s(
            Themes,
            tk("Colors"),
            "/theme/transition_ms",
            tk("Theme crossfade"),
            tk("Duration of the OKLCH palette transition"),
            slider(0.0, 1500.0, 25.0, " ms"),
        ),
        s(
            Themes,
            tk("Icons"),
            "/appearance/bar_icons",
            tk("Bar app icons"),
            tk("Monochrome symbolic icons tint with the theme"),
            Choice(ICON_STYLES),
        ),
        s(
            Themes,
            tk("Icons"),
            "/appearance/icon_theme",
            tk("Icon theme"),
            tk("Leave empty to follow the desktop's icon theme"),
            OptionalText {
                placeholder: "Tela-circle-red-dark",
            },
        ),
        // No default: with a designed theme no scheme chip is lit, and
        // picking one switches to the wallpaper's colors.
        s(
            Themes,
            tk("Wallpaper colors"),
            "/theme/source/variant",
            tk("Wallpaper scheme"),
            tk("Material You variant used for wallpaper themes"),
            Choice(BOOL_SCHEMES),
        ),
        // Bar
        s(
            Bars,
            tk("Layout"),
            "/bar/layout",
            tk("Style"),
            tk(
                "Edge frame, floating glass pills, one island, a thin hairline, a tiny micro pill or a notch hanging from the edge",
            ),
            Choice(LAYOUTS),
        ),
        s(
            Bars,
            tk("Layout"),
            "/bar/position",
            tk("Position"),
            tk("Any screen edge; panels open toward the middle (sideways from a bar on a side edge)"),
            Choice(
                const {
                    &[
                        ("top", tk("Top")),
                        ("bottom", tk("Bottom")),
                        ("left", tk("Left")),
                        ("right", tk("Right")),
                    ]
                },
            ),
        ),
        s(
            Bars,
            tk("Layout"),
            "/bar/height",
            tk("Height"),
            tk("Bar thickness"),
            span(ranges::BAR_HEIGHT, " px"),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/edge_gap",
            tk("Edge gap"),
            tk("Distance from the screen edge (floating styles and the floating frame)"),
            span(ranges::BAR_EDGE_GAP, " px"),
        ),
        s(
            Bars,
            tk("Spacing"),
            "/bar/side_gap",
            tk("Side inset"),
            tk("Horizontal inset of the outer groups"),
            span(ranges::BAR_SIDE_GAP, " px"),
        ),
        s(
            Bars,
            surface_settings::BAR_EDGE,
            "/bar/corner_radius",
            tk("Bar radius"),
            tk(
                "Glass pills and island: their corners. Edge frame: the hover chips, and the frame's ends when it floats",
            ),
            span(ranges::BAR_PILL_RADIUS, " px"),
        ),
        s(
            Bars,
            surface_settings::BAR_EDGE,
            "/bar/flare_radius",
            tk("Flare radius"),
            tk(
                "Concave curve where the edge frame or the notch meets the screen, panels and the sidebar",
            ),
            span(ranges::BAR_FLARE_RADIUS, " px"),
        ),
        s(
            Bars,
            surface_settings::APPEARANCE,
            "/bar/opacity",
            tk("Background opacity"),
            tk("Lower it to let your wallpaper and windows show through the bar"),
            span(ranges::OPACITY, ""),
        ),
        s(
            Bars,
            surface_settings::APPEARANCE,
            "/bar/blur",
            tk("Blur behind the bar and its panels"),
            tk("Softens what shows through. Your compositor draws the blur."),
            Toggle,
        ),
        s(
            Bars,
            surface_settings::PANELS,
            "/bar/panel_radius",
            tk("Panel radius"),
            tk("Corner radius of dropdown panels"),
            span(ranges::PANEL_RADIUS, " px"),
        ),
        s(
            Bars,
            tk("Clock"),
            "/bar/show_seconds",
            tk("Show seconds"),
            tk("Seconds in the bar clock"),
            Toggle,
        ),
        // Sidebar
        s(
            Bars,
            tk("Behaviour"),
            "/sidebar/enabled",
            tk("Enable sidebar"),
            tk("The edge drawer with quick settings and cards"),
            Toggle,
        ),
        s(
            Bars,
            tk("Behaviour"),
            "/sidebar/side",
            tk("Side"),
            tk(
                "Which edge it lives on; the power dock takes the other. Auto follows the locale (right for Arabic)",
            ),
            Choice(
                const {
                    &[
                        ("auto", tk("Auto")),
                        ("left", tk("Left")),
                        ("right", tk("Right")),
                    ]
                },
            ),
        ),
        s(
            Bars,
            tk("Behaviour"),
            "/sidebar/notifications_tab",
            tk("Notifications tab"),
            tk("Notifications in their own tab after yours, instead of a card"),
            Toggle,
        ),
        s(
            Bars,
            tk("Behaviour"),
            "/sidebar/always_first_tab",
            tk("Always open on the first tab"),
            tk("Every opening shows the first tab instead of the one you used last"),
            Toggle,
        ),
        s(
            Bars,
            tk("Behaviour"),
            "/sidebar/add_tab_button",
            tk("New-tab button"),
            tk("A + at the end of the tab strip makes a tab in place"),
            Toggle,
        ),
        s(
            Bars,
            tk("Open on hover"),
            "/sidebar/hover_reveal",
            tk("Widget sidebar"),
            tk("Open when the pointer touches the sidebar's edge"),
            Toggle,
        ),
        s(
            Bars,
            tk("Open on hover"),
            "/edges/session_right",
            tk("Power dock"),
            tk("The edge opposite the sidebar · MangoWM and Hyprland"),
            Toggle,
        ),
        s(
            Bars,
            tk("Open on hover"),
            "/edges/launcher_bottom",
            tk("Launcher"),
            tk("Rest the pointer on the bottom edge"),
            Toggle,
        ),
        s(
            Bars,
            tk("Open on hover"),
            "/edges/dwell_ms",
            tk("Dwell time"),
            tk("How long the pointer must rest on an edge first"),
            slider(0.0, 800.0, 10.0, " ms"),
        ),
        s(
            Bars,
            tk("Behaviour"),
            "/sidebar/mode",
            tk("Windows"),
            tk(
                "Float over windows (smoothest), push them aside while the sidebar is open, or keep it pinned open with its space reserved",
            ),
            Choice(
                const {
                    &[
                        ("float", tk("Float")),
                        ("push", tk("Push")),
                        ("pinned", tk("Pinned")),
                    ]
                },
            ),
        ),
        s(
            Bars,
            tk("Layout"),
            "/sidebar/width",
            tk("Width"),
            tk("Sidebar width"),
            span(ranges::SIDEBAR_WIDTH, " px"),
        ),
        // Launcher
        s(
            Launcher,
            workflow_settings::BUTTON,
            "/appearance/launcher_icon",
            tk("Button icon"),
            tk("Bundled, your distro's logo, any icon from your theme, or your own image"),
            Icon,
        ),
        s(
            Launcher,
            workflow_settings::GENERAL,
            "/launcher/enabled",
            tk("Enable launcher"),
            tk(
                "Apps, settings, commands, “/” slash commands and workflows, “=” calculator; off disables the keybind, edge and menu entry",
            ),
            Toggle,
        ),
        // Wallpaper
        s(
            Wallpaper,
            tk("Desktop"),
            "/wallpaper/enabled",
            tk("Draw the wallpaper"),
            tk("Mandara paints the desktop background (replaces swww / awww / swaybg)"),
            Toggle,
        ),
        s(
            Wallpaper,
            tk("Desktop"),
            "/wallpaper/crossfade_ms",
            tk("Transition length"),
            tk("How long a wallpaper change takes"),
            slider(0.0, 2000.0, 50.0, " ms"),
        ),
        s(
            Wallpaper,
            tk("Desktop"),
            "/wallpaper/still_on_niri",
            tk("Keep the wallpaper still"),
            tk("On Niri, one wallpaper stays in place behind the workspaces, in the Overview too, while windows and widgets move. The depth effect rests meanwhile."),
            Toggle,
        ),
        // The depth clock itself (style, place, date pill, audio ring) is a
        // desktop widget: Studio → Desktop → Widgets.
        s(
            Wallpaper,
            tk("Depth clock"),
            "/wallpaper/depth_effect",
            tk("Depth effect"),
            tk("Draw the wallpaper's foreground subject over the clock (with the Fill mode)"),
            Toggle,
        ),
        // The wallpaper-depth plugin's own rows (one group, so the page
        // can place them as a unit).
        s(
            Wallpaper,
            DEPTH_GROUP,
            "/wallpaper/depth/mode",
            tk("Find the subject with"),
            tk(
                "Hand-tuned needs no download and skips wallpapers it isn't sure about. Model downloads a 27 MB depth model once (Depth Anything V2 Small, Apache-2.0) and runs it once per wallpaper at the lowest priority. Your own masks in ~/.local/share/mandara/depth_masks/<wallpaper name>.png win over both",
            ),
            Choice(const { &[("hand-tuned", tk("Hand-tuned")), ("model", tk("Model"))] }),
        ),
        s(
            Wallpaper,
            DEPTH_GROUP,
            "/wallpaper/depth/auto_split",
            tk("Automatic depth split"),
            tk("Decide per wallpaper what stands in front of the clock"),
            Toggle,
        ),
        s(
            Wallpaper,
            DEPTH_GROUP,
            "/wallpaper/depth/split",
            tk("Clock depth"),
            tk(
                "How far back the clock sits in the picture: low lets everything but the far background pass in front, high only the nearest things",
            ),
            slider(
                f64::from(mandara_config::defaults::DEPTH_SPLIT_RANGE.0),
                f64::from(mandara_config::defaults::DEPTH_SPLIT_RANGE.1),
                DEPTH_SPLIT_STEP,
                "",
            ),
        ),
        s(
            Wallpaper,
            DEPTH_GROUP,
            "/wallpaper/depth/download",
            tk("Depth model"),
            tk(
                "Download it now (27 MB, checksum-verified); picking Model also downloads it. Studio → Maintenance lists and removes it",
            ),
            DepthModel,
        ),
        s(
            Wallpaper,
            DEPTH_GROUP,
            "/wallpaper/depth/regenerate",
            tk("Regenerate depth mask"),
            tk("Find the current wallpaper's subject again (skipped when it isn't confident)"),
            Command {
                button: tk("Regenerate"),
                args: &["depth", "regenerate"],
            },
        ),
        s(
            Wallpaper,
            DEPTH_GROUP,
            "/wallpaper/depth/place_clock",
            tk("Place the clock"),
            tk("Move the desktop clock to where the wallpaper's subject rises into it"),
            Command {
                button: tk("Place clock"),
                args: &["depth", "place-clock"],
            },
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/picker",
            tk("Enable wallpaper picker"),
            tk(
                "The carousel opened from the bar, the main menu or `mandara msg wallpaper picker toggle`",
            ),
            Toggle,
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/picker_style",
            tk("Layout"),
            tk(
                "Slices: slanted strips around a big preview. Carousel: floating cards. Rays: wedges fanning out from the top. Arc: tilted cards along a curve under a big preview",
            ),
            Choice(const { &[("slices", tk("Slices")), ("carousel", tk("Carousel")), ("rays", tk("Rays")), ("arc", tk("Arc"))] }),
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/picker_size",
            tk("Tile size"),
            tk("Scales every tile"),
            slider(0.6, 1.6, 0.05, "×"),
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/picker_focus",
            tk("Focused tile size"),
            tk("Carousel: how much bigger the middle wallpaper is"),
            slider(1.5, 4.0, 0.1, "×"),
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/picker_names",
            tk("Show names"),
            tk("The focused wallpaper's name under the picker"),
            Toggle,
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/directory",
            tk("Folder"),
            tk("Images here (and one level of sub-folders) appear in the picker"),
            Text {
                placeholder: "~/Pictures/Wallpapers",
            },
        ),
        s(
            Wallpaper,
            tk("Wallhaven"),
            "/wallpaper/wallhaven_query",
            tk("Default search"),
            tk("Leave empty for the toplist, e.g. \"nature 4k\""),
            Text {
                placeholder: "toplist",
            },
        ),
        s(
            Wallpaper,
            tk("Wallhaven"),
            "/wallpaper/wallhaven_sorting",
            tk("Sort by"),
            tk("Order of results without a search"),
            Choice(
                const {
                    &[
                        ("toplist", tk("Top")),
                        ("date_added", tk("Newest")),
                        ("views", tk("Most viewed")),
                        ("favorites", tk("Favorites")),
                        ("random", tk("Random")),
                    ]
                },
            ),
        ),
        s(
            Wallpaper,
            tk("Picker"),
            "/wallpaper/match_colors",
            tk("Match colors to wallpaper"),
            tk("Re-derive the theme (Material You) from each wallpaper you pick"),
            Toggle,
        ),
        // Displays & night light (the page adds the arrangement, profiles and brightness)
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/enabled",
            tk("Night light"),
            tk(
                "Warm the screens in the evening (wlr-gamma-control: MangoWM, Hyprland, Sway; Niri can't)",
            ),
            Toggle,
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/schedule",
            tk("Schedule"),
            tk(
                "Sunset to sunrise at your location (Date, time & location, else the weather location), fixed times, or always while on",
            ),
            Choice(
                const {
                    &[
                        ("sun", tk("Sunset to sunrise")),
                        ("fixed", tk("Fixed times")),
                        ("always", tk("Always")),
                    ]
                },
            ),
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/night_temperature",
            tk("Night temperature"),
            tk("Lower is warmer; 6500 K is untinted"),
            slider(1000.0, 6500.0, 100.0, " K"),
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/day_temperature",
            tk("Day temperature"),
            tk("Usually 6500 K (untinted)"),
            slider(4000.0, 6500.0, 100.0, " K"),
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/start",
            tk("Warm from"),
            tk("Fixed schedule: start of the night"),
            Time,
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/end",
            tk("Until"),
            tk("Fixed schedule: end of the night"),
            Time,
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/transition_minutes",
            tk("Transition"),
            tk("How long the fade after each change takes"),
            slider(0.0, 180.0, 5.0, " min"),
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/gamma",
            tk("Gamma"),
            tk("Adjusts mid-tones at night (1 = unchanged)"),
            slider(0.5, 1.5, 0.05, ""),
        ),
        s(
            Displays,
            tk("Schedule & colour"),
            "/night_light/brightness",
            tk("Night dimming"),
            tk("Darkens the picture at night beyond the backlight's lowest step (1 = unchanged)"),
            slider(0.4, 1.0, 0.05, "×"),
        ),
        s(
            Displays,
            tk("Exceptions"),
            "/night_light/pause_fullscreen",
            tk("Pause for fullscreen windows"),
            tk("Games and videos keep their true colours"),
            Toggle,
        ),
        s(
            Displays,
            tk("Arrangement"),
            "/displays/revert_seconds",
            tk("Revert after"),
            tk("Changed display settings come back unless you press Keep within this time"),
            slider(5.0, 60.0, 1.0, " s"),
        ),
        s(
            Displays,
            tk("Arrangement"),
            "/displays/auto_profiles",
            tk("Apply profiles automatically"),
            tk("When the monitors of a saved profile are connected, switch to it"),
            Toggle,
        ),
        s(
            Displays,
            tk("External brightness"),
            "/displays/brightness/ddc",
            tk("Control external monitors"),
            tk(
                "Brightness over DDC/CI through /dev/i2c-* (needs the i2c group and DDC/CI on in the monitor's menu)",
            ),
            Toggle,
        ),
        s(
            Displays,
            tk("External brightness"),
            "/displays/brightness/sync_all",
            tk("Brightness keys change every screen"),
            tk("The laptop panel and external monitors move together"),
            Toggle,
        ),
        s(
            Displays,
            tk("External brightness"),
            "/displays/brightness/min_percent",
            tk("Minimum brightness"),
            tk("Never dim a screen below this"),
            slider(1.0, 50.0, 1.0, "%"),
        ),
        s(
            Displays,
            tk("Software dimming"),
            "/displays/soft_brightness/enabled",
            tk("Software dimming"),
            tk("Below the hardware floor, dimming is software-based"),
            Toggle,
        ),
        // Motion
        s(
            Motion,
            tk("Springs"),
            "/motion/stiffness",
            tk("Stiffness"),
            tk("Higher is snappier"),
            slider(60.0, 900.0, 5.0, ""),
        ),
        s(
            Motion,
            tk("Springs"),
            "/motion/damping",
            tk("Damping"),
            tk("Higher settles with less bounce"),
            slider(4.0, 60.0, 0.5, ""),
        ),
        s(
            Motion,
            tk("Springs"),
            "/motion/mass",
            tk("Mass"),
            tk("Heavier springs move more slowly"),
            slider(0.3, 3.0, 0.05, ""),
        ),
        s(
            Motion,
            tk("Accessibility"),
            "/motion/reduce_motion",
            tk("Reduce motion"),
            tk("Apply changes instantly without springs"),
            Toggle,
        ),
        // General
        s(
            General,
            tk("Region"),
            "/general/locale",
            tk("Language"),
            tk("Shell text language"),
            Choice(LOCALES),
        ),
        s(
            General,
            tk("Region"),
            "/general/clock_24h",
            tk("24-hour clock"),
            tk("Off shows AM / PM"),
            Toggle,
        ),
        s(
            General,
            tk("Region"),
            "/general/week_start",
            tk("Week starts on"),
            tk("First day in calendars"),
            Choice(WEEK),
        ),
        s(
            General,
            tk("Region"),
            "/general/units",
            tk("Units"),
            tk("Temperatures and wind speed in weather and system panels"),
            Choice(UNITS),
        ),
        s(
            General,
            tk("Reliability"),
            "/general/auto_restart",
            tk("Restart automatically after a crash"),
            tk(
                "Keeps Mandara running if anything ever takes it down. Turn off to let it stay stopped after a crash or kill",
            ),
            Toggle,
        ),
        s(
            General,
            tk("Security"),
            "/general/polkit_agent",
            tk("Authentication dialogs"),
            tk(
                "Mandara asks for your password when an app needs administrator rights (polkit). Skipped if another agent is already running",
            ),
            Toggle,
        ),
        s(
            General,
            tk("Security"),
            "/general/auth_dialog_width",
            tk("Password dialog width"),
            tk("Width of the administrator-password and keyring-unlock dialogs"),
            slider(360.0, 640.0, 8.0, " px"),
        ),
        s(
            General,
            tk("Security"),
            "/general/lock_screen",
            tk("Mandara lock screen"),
            tk(
                "Lock requests from the session menu, idle daemons and loginctl lock-session open Mandara's lock screen",
            ),
            Toggle,
        ),
        s(
            General,
            tk("Keyrings & passwords"),
            "/general/keyring_prompt",
            tk("GNOME Keyring prompts"),
            tk(
                "Mandara asks for your keyring password when an app needs a saved secret (gnome-keyring / Secret Service). Skipped while another prompter, such as GNOME Shell, is running",
            ),
            Toggle,
        ),
        s(
            General,
            tk("Keyrings & passwords"),
            "/general/keepassxc_prompt",
            tk("KeePassXC unlock dialog"),
            tk(
                "Unlock KeePassXC databases from quick settings, the launcher or `mandara msg keepassxc unlock`. The password is sent to KeePassXC over the session bus in clear text, which only programs running as you can read (gnome-keyring's prompts are encrypted)",
            ),
            Toggle,
        ),
        s(
            General,
            tk("Keyrings & passwords"),
            "/general/keepassxc_ask_at_login",
            tk("Ask for KeePassXC at login"),
            tk(
                "Once per login, when KeePassXC is running with a locked database, Mandara's dialog asks for its password",
            ),
            Toggle,
        ),
        // Updates (bespoke card on the About page: updates_card.rs).
        s(
            About,
            tk("Updates"),
            "/updates/self_check",
            tk("Check for updates automatically"),
            tk(
                "Looks for new Mandara releases in the background and tells you once per version. Updates install as small binary patches, with the full download as the fallback",
            ),
            Toggle,
        ),
        s(
            About,
            tk("Updates"),
            "/updates/plugins",
            tk("Include marketplace plugins"),
            tk(
                "Also checks the plugins you installed from the marketplace (Mandara's own plugins update with the shell)",
            ),
            Toggle,
        ),
        s(
            About,
            tk("Updates"),
            "/apps/skwir",
            tk("Install and update skwir"),
            tk(
                "skwir, Mandara's Files app, comes from its latest release into your home folder and updates with Mandara's other checks. Off: Mandara stops checking and updating it, and keeps an installed copy until you remove it. A packaged Mandara, or a skwir your system installed, is left to your package manager",
            ),
            Toggle,
        ),
        s(
            About,
            tk("Updates"),
            "/apps/playhead",
            tk("Install and update Playhead"),
            tk(
                "Playhead, Mandara's Music app, comes from its latest release into your home folder and updates with Mandara's other checks. Off: Mandara stops checking and updating it, and keeps an installed copy until you remove it. A packaged Mandara, or a Playhead your system installed, is left to your package manager",
            ),
            Toggle,
        ),
        s(
            About,
            tk("Updates"),
            "/apps/con",
            tk("Update con"),
            tk(
                "con (nowledge-co/con-terminal) is a terminal you can add in Applications → Mandara apps. Mandara then updates its copy with its other checks. Off: Mandara stops checking and updating it, and keeps an installed copy until you remove it",
            ),
            Toggle,
        ),
        s(
            About,
            tk("Updates"),
            "/updates/check_interval_hours",
            tk("Check every"),
            tk("Hours between automatic checks"),
            slider(1.0, 72.0, 1.0, " h"),
        ),
        s(
            Privacy,
            tk("Network"),
            "/general/offline",
            tk("Offline mode"),
            tk(
                "Mandara makes no network requests of its own: weather, lyrics, album art, Wallhaven, the plugin marketplace, public IP, update news and downloads stay off",
            ),
            Toggle,
        ),
        // Power & idle (bespoke page: power_page.rs shows the timeouts and lists).
        s(
            Power,
            tk("When idle"),
            "/idle/fade_s",
            tk("Fade before"),
            tk("The screen fades out this long before it locks or turns off; any input cancels"),
            slider(0.0, 30.0, 1.0, " s"),
        ),
        s(
            Power,
            tk("When idle"),
            "/idle/suspend_mode",
            tk("Sleep means"),
            tk("What the idle stage, the critical battery action and the session menu's Sleep do"),
            Choice(SLEEP_MODES),
        ),
        s(
            Power,
            tk("When idle"),
            "/idle/locked_screen_off_s",
            tk("Screens off while locked"),
            tk(
                "Turn the screens off after this much idle time on the lock screen, even while a video keeps the session awake (0 = never)",
            ),
            slider(0.0, 600.0, 10.0, " s"),
        ),
        s(
            Power,
            tk("When idle"),
            "/idle/respect_media",
            tk("Stay awake while media plays"),
            tk("Music or video playing over MPRIS holds back screen-off and sleep, never the lock"),
            Toggle,
        ),
        s(
            Power,
            tk("Locking"),
            "/idle/lock_before_sleep",
            tk("Lock before sleeping"),
            tk(
                "Closing the lid, the session menu or systemctl suspend lock the screen first; the computer waits until the lock is up",
            ),
            Toggle,
        ),
        s(
            Power,
            tk("Locking"),
            "/idle/lock_on_lid_close",
            tk("Lock when the lid closes"),
            tk("Even when closing the lid doesn't suspend (docked, external monitor)"),
            Toggle,
        ),
        s(
            Power,
            tk("Locking"),
            "/idle/lock_at_startup",
            tk("Lock at login"),
            tk(
                "Lock once when the session starts (useful with autologin); shell restarts don't lock",
            ),
            Toggle,
        ),
        s(
            Power,
            tk("Locking"),
            "/idle/lock_grace_s",
            tk("Unlock grace period"),
            tk(
                "After an automatic lock, moving the mouse or pressing a key within this time unlocks without a password (0 = always ask)",
            ),
            slider(0.0, 60.0, 1.0, " s"),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/low_percent",
            tk("Low battery at"),
            tk("Warn once when the charge drops to this while discharging"),
            slider(5.0, 50.0, 1.0, "%"),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/low_alert",
            tk("Low battery alert"),
            tk("How the warning appears"),
            Choice(ALERT_STYLES),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/critical_percent",
            tk("Critical battery at"),
            tk("A second, stronger warning"),
            slider(2.0, 25.0, 1.0, "%"),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/critical_alert",
            tk("Critical battery alert"),
            tk("How the critical warning appears"),
            Choice(ALERT_STYLES),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/critical_action",
            tk("When nearly empty"),
            tk(
                "Runs after a warning when the charge reaches the action level; plugging in cancels",
            ),
            Choice(CRITICAL_ACTIONS),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/action_percent",
            tk("Action level"),
            tk("Charge at which the action above runs"),
            slider(1.0, 15.0, 1.0, "%"),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/action_delay_s",
            tk("Warning before the action"),
            tk("Time to plug in after the warning appears"),
            slider(10.0, 300.0, 10.0, " s"),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/peripheral_alerts",
            tk("Peripheral batteries"),
            tk("Warn when a mouse, keyboard or headset runs low"),
            Toggle,
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/peripheral_low_percent",
            tk("Peripheral low at"),
            tk(
                "Threshold for peripherals (per-device overrides in config.toml under [power.device_thresholds])",
            ),
            slider(5.0, 50.0, 1.0, "%"),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/notify_full",
            tk("Tell me when charged"),
            tk("A notice when the battery is full or reaches its charge limit"),
            Toggle,
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/critical_pulse",
            tk("Pulse the battery when critical"),
            tk("The bar's battery chip breathes coral while the charge is critical"),
            Toggle,
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/panel_style",
            tk("Power panel style"),
            tk(
                "Classic: profile cards above the battery card. Modern: the battery first with a large charge ring and a charge graph, one profile switch, and the technical details folded away",
            ),
            Choice(POWER_PANEL_STYLES),
        ),
        s(
            Power,
            tk("Battery alerts"),
            "/power/charging_pulse",
            tk("Pulse the battery while charging"),
            tk(
                "The bar's battery chip breathes gently while it charges (never with Reduce motion)",
            ),
            Toggle,
        ),
        s(
            Power,
            tk("Power profiles"),
            "/power/profile_ac",
            tk("On mains power"),
            tk("Switch to this profile when the charger is plugged in"),
            Choice(PROFILES),
        ),
        s(
            Power,
            tk("Power profiles"),
            "/power/profile_battery",
            tk("On battery"),
            tk("Switch to this profile when running on battery"),
            Choice(PROFILES),
        ),
        s(
            Power,
            tk("Power profiles"),
            "/power/saver_at_low",
            tk("Power saver at low battery"),
            tk("Switch to power-saver at the low threshold and back when charging"),
            Toggle,
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/style",
            tk("Style"),
            tk(
                "A dock on the screen edge, a centered grid, or separate cards floating in the middle of the screen",
            ),
            Choice(MENU_STYLES),
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/position",
            tk("Position"),
            tk(
                "Where the dock opens: on a screen side, or at the top or bottom center hanging from the bar there (one piece with it in the edge-frame styles), or from the screen edge where the bar isn't",
            ),
            Choice(MENU_POSITIONS),
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/cards_layout",
            tk("Card layout"),
            tk(
                "Cards side by side, wrapping onto more rows when they don't fit, or one above the other, wrapping into more columns",
            ),
            Choice(MENU_CARD_LAYOUTS),
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/grid_columns",
            tk("Grid columns"),
            tk("Tiles per row in the grid style"),
            slider(2.0, 6.0, 1.0, ""),
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/hold_to_confirm",
            tk("Hold to confirm"),
            tk(
                "Log out, restart and shut down need a press-and-hold (mouse, Enter or a number key)",
            ),
            Toggle,
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/hold_ms",
            tk("Hold time"),
            tk("How long to hold"),
            slider(300.0, 3000.0, 100.0, " ms"),
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/default_action",
            tk("Selected on open"),
            tk("The entry Enter runs right after opening the menu"),
            Choice(MENU_DEFAULTS),
        ),
        s(
            Power,
            tk("Session menu"),
            "/session_menu/show_shortcuts",
            tk("Number-key hints"),
            tk("Badges 1–9; pressing a number runs that entry"),
            Toggle,
        ),
        s(
            Power,
            tk("Hooks"),
            "/hooks/enabled",
            tk("Run event hooks"),
            tk("Commands attached to shell events (below) run; off pauses them all"),
            Toggle,
        ),
        s(
            Power,
            tk("Hooks"),
            "/hooks/timeout_s",
            tk("Hook time limit"),
            tk("A hook still running after this is stopped (rules can set their own)"),
            slider(1.0, 300.0, 1.0, " s"),
        ),
        // Typography: every family comes from the font picker.
        s(
            Typography,
            tk("Families"),
            "/typography/ui_font",
            tk("Interface font"),
            tk("Used for most text"),
            Font { follows: None },
        ),
        s(
            Typography,
            tk("Families"),
            "/typography/display_font",
            tk("Display font"),
            tk("Large clocks and headings"),
            Font { follows: None },
        ),
        s(
            Typography,
            tk("Families"),
            "/typography/arabic_font",
            tk("Arabic font"),
            tk("Arabic script"),
            Font { follows: None },
        ),
        s(
            Typography,
            tk("Families"),
            "/typography/mono_font",
            tk("Monospace font"),
            tk("Code and numbers"),
            Font { follows: None },
        ),
        s(
            Typography,
            tk("Families"),
            "/typography/fallback_fonts",
            tk("Fallback fonts"),
            tk("Tried in order for scripts the interface font lacks (e.g. CJK)"),
            List {
                placeholder: "Pretendard, IBM Plex Sans JP",
            },
        ),
        s(
            Typography,
            tk("Each surface"),
            "/typography/bar_font",
            tk("Bar"),
            tk("The bar's items"),
            Font {
                follows: Some("/typography/ui_font"),
            },
        ),
        s(
            Typography,
            tk("Each surface"),
            "/typography/panels_font",
            tk("Panels & plugins"),
            tk("Drop-down panels and plugin cards"),
            Font {
                follows: Some("/typography/ui_font"),
            },
        ),
        s(
            Typography,
            tk("Each surface"),
            "/typography/widgets_font",
            tk("Desktop widgets"),
            tk("Widgets on the desktop (a widget's own font wins)"),
            Font {
                follows: Some("/typography/display_font"),
            },
        ),
        s(
            Typography,
            tk("Each surface"),
            "/typography/lock_font",
            tk("Lock screen"),
            tk("The lock screen's text"),
            Font {
                follows: Some("/typography/ui_font"),
            },
        ),
        s(
            Typography,
            tk("Each surface"),
            "/typography/lock_clock_font",
            tk("Lock screen clock"),
            tk("The big clock on the lock screen"),
            Font {
                follows: Some("/typography/display_font"),
            },
        ),
        s(
            Typography,
            tk("Each surface"),
            "/typography/studio_font",
            tk("Studio"),
            tk("Mandara Studio itself"),
            Font {
                follows: Some("/typography/ui_font"),
            },
        ),
        s(
            Typography,
            tk("System fonts"),
            "/typography/sync/enabled",
            tk("Apply Mandara fonts to the desktop"),
            tk(
                "Opt-in: push the Families above to fontconfig, GTK, Qt, KDE and browsers. Off restores what Mandara changed",
            ),
            Toggle,
        ),
        s(
            Typography,
            tk("System fonts"),
            "/typography/sync/fontconfig",
            tk("Fontconfig"),
            tk("Sans / serif / monospace aliases in ~/.config/fontconfig/conf.d"),
            Toggle,
        ),
        s(
            Typography,
            tk("System fonts"),
            "/typography/sync/gtk",
            tk("GTK & gsettings"),
            tk("GTK 3 / 4 settings.ini and the GNOME interface font keys"),
            Toggle,
        ),
        s(
            Typography,
            tk("System fonts"),
            "/typography/sync/qt",
            tk("Qt (qt5ct / qt6ct)"),
            tk("General and fixed fonts when qt5ct or qt6ct is already set up"),
            Toggle,
        ),
        s(
            Typography,
            tk("System fonts"),
            "/typography/sync/kde",
            tk("KDE"),
            tk("kdeglobals General font keys"),
            Toggle,
        ),
        s(
            Typography,
            tk("System fonts"),
            "/typography/sync/browsers",
            tk("Web browsers"),
            tk("Same fontconfig aliases browsers use for page text on Linux"),
            Toggle,
        ),
        s(
            Typography,
            tk("Size"),
            "/typography/scale",
            tk("Text scale"),
            tk("Scales text in the bar, the launcher and the wallpaper picker"),
            slider(0.75, 1.5, 0.05, "×"),
        ),
        // Plugins (per-plugin settings tables)
        // Groups are the plugins' English names (matched against manifests).
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/location_name",
            tk("Place name"),
            tk("Shown with the prayer times; empty uses the coordinates"),
            Text {
                placeholder: "El-Mandara",
            },
            Value::from(""),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/latitude",
            tk("Latitude"),
            tk("Default: El-Mandara, Alexandria"),
            Number {
                min: -90.0,
                max: 90.0,
            },
            Value::from(31.284),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/longitude",
            tk("Longitude"),
            tk("Degrees east"),
            Number {
                min: -180.0,
                max: 180.0,
            },
            Value::from(30.017),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/method",
            tk("Method"),
            tk("Twilight angles"),
            Choice(METHODS),
            Value::from("egyptian"),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/asr",
            tk("Asr school"),
            tk("Shadow length rule"),
            Choice(SCHOOLS),
            Value::from("shafii"),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/hijri_offset",
            tk("Hijri date adjustment"),
            tk("Days to add when your local moon sighting differs from the calculation"),
            slider(-2.0, 2.0, 1.0, " d"),
            Value::from(0),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/language",
            tk("Language"),
            tk(
                "Follow Mandara, or a language of its own: its panel, bar item, sidebar card, widgets and the meanings it shows; the rest of Mandara keeps its language",
            ),
            Choice(PLUGIN_LANGUAGES),
            Value::from("follow"),
        ),
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/adhan",
            tk("Adhan at prayer times"),
            tk(
                "Plays the call to prayer at each of the five prayers, with a notification to stop it; silent during do not disturb and presentations. The recording (about 1.8 MB, public domain, from Wikimedia Commons) is downloaded once when you turn this on",
            ),
            Toggle,
            Value::from(false),
        ),
        // An action row (on a live path, as the other command rows are).
        sd(
            Plugins,
            tk("Prayer times"),
            "/plugins/settings/prayer-times/adhan",
            tk("Downloaded adhan"),
            tk("Delete the downloaded recording and turn the adhan off"),
            Command {
                button: tk("Remove"),
                args: &["prayer", "adhan", "remove"],
            },
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("System tray"),
            "/plugins/settings/tray/show_passive",
            tk("Show idle items"),
            tk(
                "Keep passive (idle) tray icons in the bar; they're always listed in the tray panel",
            ),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Screenshot"),
            "/plugins/settings/screenshot/copy",
            tk("Copy to clipboard"),
            tk("Enter / Capture copies the image"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Screenshot"),
            "/plugins/settings/screenshot/save",
            tk("Save to disk"),
            tk("~/Pictures/Screenshots · off = clipboard only"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Screenshot"),
            "/plugins/settings/screenshot/ocr_language",
            tk("Text recognition"),
            tk("Copy text (Ctrl+T) reads this script; Auto reads both"),
            Choice(
                const {
                    &[
                        ("auto", tk("Auto (Latin + Arabic)")),
                        ("latin", tk("Latin · English, Español, Français")),
                        ("arabic", "العربية"),
                    ]
                },
            ),
            Value::from("auto"),
        ),
        sd(
            Plugins,
            tk("Screenshot"),
            "/plugins/settings/screenshot/delay",
            tk("Timer"),
            tk("Seconds to wait before a capture"),
            slider(0.0, 10.0, 1.0, " s"),
            Value::from(0),
        ),
        sd(
            Plugins,
            tk("Screenshot"),
            "/plugins/settings/screenshot/countdown",
            tk("Countdown"),
            tk(
                "Seconds “Capture in” waits so you can open a panel first (toolbar button, T, --delay)",
            ),
            slider(1.0, 10.0, 1.0, " s"),
            Value::from(3),
        ),
        sd(
            Plugins,
            tk("Weather"),
            "/plugins/settings/weather/location_name",
            tk("Place name"),
            tk("Shown on the weather card"),
            Text {
                placeholder: "El-Mandara",
            },
            Value::from("El-Mandara"),
        ),
        sd(
            Plugins,
            tk("Weather"),
            "/plugins/settings/weather/latitude",
            tk("Latitude"),
            tk("Degrees north"),
            Number {
                min: -90.0,
                max: 90.0,
            },
            Value::from(31.284),
        ),
        sd(
            Plugins,
            tk("Weather"),
            "/plugins/settings/weather/longitude",
            tk("Longitude"),
            tk("Degrees east"),
            Number {
                min: -180.0,
                max: 180.0,
            },
            Value::from(30.017),
        ),
        sd(
            Plugins,
            tk("Weather"),
            "/plugins/settings/weather/animate",
            tk("Animated sky"),
            tk("Moving clouds, rain and stars (off with reduced motion)"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/install_dir",
            tk("Install location"),
            tk("Folder for AppImages and portable apps; empty uses ~/.local/share/mandara/apps"),
            Text {
                placeholder: "~/.local/share/mandara/apps",
            },
            Value::from(""),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/path_shims",
            tk("Add to PATH by default"),
            tk(
                "Start with “Add to PATH” switched on: a command in ~/.local/bin (never replacing an existing file)",
            ),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/confirm_rootless",
            tk("Confirm before installing"),
            tk(
                "Show the confirmation card for AppImages, Flatpaks and portable apps too (native packages always ask)",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/flatpak_scope",
            tk("Flatpak installs"),
            tk("For you only needs no password; for everyone, Flatpak asks for it"),
            Choice(
                const {
                    &[
                        ("user", tk("For me (--user)")),
                        ("system", tk("For everyone (--system)")),
                    ]
                },
            ),
            Value::from("user"),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/allow_native",
            tk("Allow native packages"),
            tk(
                ".deb, .rpm, .pkg.tar.zst, .apk and .xbps through your package manager, always after its own preview and your password",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/after_install",
            tk("After installing"),
            tk("What happens to the file you installed from"),
            Choice(
                const {
                    &[
                        ("ask", tk("Offer to move it to the Trash")),
                        ("keep", tk("Keep the file")),
                        ("trash", tk("Move it to the Trash")),
                    ]
                },
            ),
            Value::from("ask"),
        ),
        sd(
            Plugins,
            tk("App installer"),
            "/plugins/settings/app-installer/notify",
            tk("Notify when done"),
            tk(
                "A notification when an install finishes in the background or from the command line",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Media"),
            "/plugins/settings/media/lyrics",
            tk("Synced lyrics"),
            tk(
                "Time-synced lyrics from lrclib.net in the media panel (fetched only while it is open)",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Media"),
            "/plugins/settings/media/lyrics_rows",
            tk("Lyrics rows"),
            tk("Lines of lyrics shown around the one being sung"),
            slider(3.0, 9.0, 2.0, ""),
            Value::from(5),
        ),
        sd(
            Plugins,
            tk("Media"),
            "/plugins/settings/media/bar_title",
            tk("Track in the bar"),
            tk("The track's title beside the music icon; off shows the icon alone"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Media"),
            "/plugins/settings/media/hide_when_paused",
            tk("Hide when paused"),
            tk("The bar item goes away while nothing is playing"),
            Toggle,
            Value::from(false),
        ),
        // Bar items: what each shows.
        sd(
            Plugins,
            tk("Workspaces"),
            "/plugins/settings/workspaces/labels",
            tk("Pill labels"),
            tk("What each tag or workspace pill says"),
            Choice(WORKSPACE_LABELS),
            Value::from("auto"),
        ),
        sd(
            Plugins,
            tk("Workspaces"),
            "/plugins/settings/workspaces/app_icons",
            tk("App icons"),
            tk("The icons of the apps on each tag or workspace"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Workspaces"),
            "/plugins/settings/workspaces/hide_empty",
            tk("Hide empty ones"),
            tk("Only tags and workspaces with windows (plus the one you are on)"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Active window"),
            "/plugins/settings/active-window/show",
            tk("Show"),
            tk("The app's name, the window's title, or both"),
            Choice(ACTIVE_WINDOW_SHOW),
            Value::from("app-and-title"),
        ),
        sd(
            Plugins,
            tk("Active window"),
            "/plugins/settings/active-window/max_width",
            tk("Maximum width"),
            tk("Longer titles are cut short with an ellipsis"),
            slider(
                mandara_ui::plugins::window::MAX_W_RANGE.0,
                mandara_ui::plugins::window::MAX_W_RANGE.1,
                ACTIVE_WINDOW_WIDTH_STEP,
                " px",
            ),
            Value::from(mandara_ui::plugins::window::MAX_W_PX.round() as i64),
        ),
        sd(
            Plugins,
            tk("Audio"),
            "/plugins/settings/audio/bar_level",
            tk("Volume in the bar"),
            tk("The volume beside the speaker icon"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Power"),
            "/plugins/settings/power/bar_percent",
            tk("Charge in the bar"),
            tk("The battery's percentage beside its icon"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Pomodoro"),
            "/plugins/settings/pomodoro/focus_minutes",
            tk("Focus"),
            tk("Length of a focus session"),
            slider(5.0, 120.0, 5.0, " min"),
            Value::from(25),
        ),
        sd(
            Plugins,
            tk("Pomodoro"),
            "/plugins/settings/pomodoro/short_break_minutes",
            tk("Short break"),
            tk("Between focus sessions"),
            slider(1.0, 30.0, 1.0, " min"),
            Value::from(5),
        ),
        sd(
            Plugins,
            tk("Pomodoro"),
            "/plugins/settings/pomodoro/long_break_minutes",
            tk("Long break"),
            tk("After several sessions"),
            slider(5.0, 60.0, 5.0, " min"),
            Value::from(15),
        ),
        sd(
            Plugins,
            tk("Pomodoro"),
            "/plugins/settings/pomodoro/long_break_every",
            tk("Long break every"),
            tk("Sessions before a long break"),
            slider(2.0, 8.0, 1.0, ""),
            Value::from(4),
        ),
        sd(
            Plugins,
            tk("Pomodoro"),
            "/plugins/settings/pomodoro/auto_continue",
            tk("Auto-continue"),
            tk("Start the next phase automatically"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/difficulty",
            tk("Level"),
            tk("What a new game deals; the game's New button can pick another"),
            Choice(SUDOKU_LEVELS),
            Value::from("medium"),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/highlight_peers",
            tk("Highlight row, column and box"),
            tk("Shade the cells the selected cell sees"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/highlight_same",
            tk("Highlight the same digits"),
            tk("Shade every cell holding the selected cell's digit"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/conflicts",
            tk("Show conflicts"),
            tk("Digits that clash with their row, column or box turn red"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/mistakes",
            tk("Count mistakes"),
            tk("Count the digits that aren't the solution's"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/timer",
            tk("Timer"),
            tk(
                "Show the time played; it runs only while the game is open or its desktop widget has the keyboard",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/hints",
            tk("Hints"),
            tk("A Hint button that fills in one cell (hints are counted)"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/clear_notes",
            tk("Clear notes automatically"),
            tk("A digit removes its pencil marks from the cells it sees"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/accent",
            tk("Accent colour"),
            tk("The theme colour your digits and highlights use"),
            Choice(GAME_ACCENTS),
            Value::from("primary"),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/sidebar_style",
            tk("Style in the sidebar"),
            tk("How the game's card looks in the sidebar"),
            Choice(GAME_STYLES),
            Value::from("solid"),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/sidebar_buttons",
            tk("Buttons in the sidebar"),
            tk("Enlarge and Settings under the game"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Sudoku"),
            "/plugins/settings/sudoku/bar_time",
            tk("Time in the bar"),
            tk("The bar item shows the clock while you play"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/size",
            tk("Board size"),
            tk("Tiles per side for a new game (a game in play keeps its size)"),
            slider(3.0, 6.0, 1.0, ""),
            Value::from(4),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/animations",
            tk("Animations"),
            tk("Tiles slide and pop (they jump with reduced motion)"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/undo",
            tk("Undo"),
            tk("Take back your last move"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/accent",
            tk("Accent colour"),
            tk("The theme colour the tiles ripen toward"),
            Choice(GAME_ACCENTS),
            Value::from("primary"),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/sidebar_style",
            tk("Style in the sidebar"),
            tk("How the game's card looks in the sidebar"),
            Choice(GAME_STYLES),
            Value::from("solid"),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/sidebar_buttons",
            tk("Buttons in the sidebar"),
            tk("Enlarge and Settings under the game"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            "2048",
            "/plugins/settings/2048/bar_score",
            tk("Score in the bar"),
            tk("The bar item shows your score while you play"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/pieces",
            tk("Pieces"),
            tk("About how many pieces a new puzzle has; an untouched puzzle follows at once"),
            Choice(PUZZLE_PIECES),
            Value::from("24"),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/picture",
            tk("Picture of a new puzzle"),
            tk("A picture you choose in the game stays until you pick another"),
            Choice(PUZZLE_PICTURES),
            Value::from("online"),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/subject",
            tk("Subject of online photos"),
            tk("What the photos from Wikimedia Commons show; used for the next puzzle"),
            Choice(PUZZLE_SUBJECTS),
            Value::from("surprise"),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/turned",
            tk("Turned pieces"),
            tk("New puzzles deal their pieces turned; click a piece, or press R, to turn it"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/ghost",
            tk("Show the picture faintly"),
            tk("New puzzles start with the finished picture as a guide on the board"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/animations",
            tk("Animations"),
            tk("A piece glides the last bit into place (it jumps with reduced motion)"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/undo",
            tk("Undo"),
            tk("Take back your last move"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/timer",
            tk("Timer"),
            tk("Show the time played; it runs only while the game is open or its desktop widget has the keyboard"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/accent",
            tk("Accent colour"),
            tk("The theme colour the game uses"),
            Choice(GAME_ACCENTS),
            Value::from("primary"),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/sidebar_style",
            tk("Style in the sidebar"),
            tk("How the game's card looks in the sidebar"),
            Choice(GAME_STYLES),
            Value::from("solid"),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/sidebar_buttons",
            tk("Buttons in the sidebar"),
            tk("Enlarge and Settings under the game"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Picture puzzle"),
            "/plugins/settings/picture-puzzle/bar_progress",
            tk("Progress in the bar"),
            tk("The bar item shows how many pieces are in place"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/size",
            tk("Board size"),
            tk("Tiles per side for a new game (a game in play keeps its size)"),
            slider(3.0, 8.0, 1.0, ""),
            Value::from(4),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/mark_placed",
            tk("Mark tiles in place"),
            tk("Tiles that are where they belong take the accent colour"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/animations",
            tk("Animations"),
            tk("Tiles slide (they jump with reduced motion)"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/undo",
            tk("Undo"),
            tk("Take back your last move"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/timer",
            tk("Timer"),
            tk("Show the time played; it runs only while the game is open or its desktop widget has the keyboard"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/accent",
            tk("Accent colour"),
            tk("The theme colour the game uses"),
            Choice(GAME_ACCENTS),
            Value::from("primary"),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/sidebar_style",
            tk("Style in the sidebar"),
            tk("How the game's card looks in the sidebar"),
            Choice(GAME_STYLES),
            Value::from("solid"),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/sidebar_buttons",
            tk("Buttons in the sidebar"),
            tk("Enlarge and Settings under the game"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Number slide"),
            "/plugins/settings/number-slide/bar_time",
            tk("Time in the bar"),
            tk("The bar item shows the clock while you play"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/level",
            tk("Level"),
            tk("What a new game deals; the game's New button can pick another"),
            Choice(MINES_LEVELS),
            Value::from("beginner"),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/width",
            tk("Custom width"),
            tk("Columns of a custom field"),
            slider(6.0, 30.0, 1.0, ""),
            Value::from(20),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/height",
            tk("Custom height"),
            tk("Rows of a custom field"),
            slider(6.0, 24.0, 1.0, ""),
            Value::from(14),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/mines",
            tk("Custom mines"),
            tk("Mines in a custom field; at least a few cells always stay free"),
            slider(1.0, 711.0, 1.0, ""),
            Value::from(45),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/no_guess",
            tk("Never needs a guess"),
            tk("Look for fields that can be cleared by thinking alone; very dense fields may still need a guess"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/questions",
            tk("Question marks"),
            tk("Marking a flagged cell again puts a question mark on it"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/chords",
            tk("Open around a number"),
            tk("Clicking a number with all its flags set opens the cells around it"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/undo",
            tk("Undo after a mine"),
            tk("After a mine goes off you may take that click back; the time no longer counts as a record"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/timer",
            tk("Timer"),
            tk("Show the time played; it runs only while the game is open or its desktop widget has the keyboard"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/accent",
            tk("Accent colour"),
            tk("The theme colour the game uses"),
            Choice(GAME_ACCENTS),
            Value::from("primary"),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/sidebar_style",
            tk("Style in the sidebar"),
            tk("How the game's card looks in the sidebar"),
            Choice(GAME_STYLES),
            Value::from("solid"),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/sidebar_buttons",
            tk("Buttons in the sidebar"),
            tk("Enlarge and Settings under the game"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Minesweeper"),
            "/plugins/settings/minesweeper/bar_time",
            tk("Time in the bar"),
            tk("The bar item shows the clock while you play"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Drives"),
            "/plugins/settings/drives/notify_on_plug",
            tk("Announce new drives"),
            tk("A notification and a pulse on the chip when a drive is plugged in"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Drives"),
            "/plugins/settings/drives/show_system",
            tk("Show system partitions"),
            tk("Also list boot, EFI and other internal system partitions"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Containers"),
            "/plugins/settings/containers/engine",
            tk("Engine"),
            tk("Which container engine the panel talks to"),
            Choice(
                const {
                    &[
                        ("auto", tk("Automatic")),
                        ("docker", "Docker"),
                        ("podman", "Podman"),
                    ]
                },
            ),
            Value::from("auto"),
        ),
        sd(
            Plugins,
            tk("Containers"),
            "/plugins/settings/containers/show_stopped",
            tk("Show stopped containers"),
            tk("List exited and created containers below the running ones"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Containers"),
            "/plugins/settings/containers/refresh_s",
            tk("Refresh every"),
            tk(
                "How often the container list updates while the panel is closed (the open panel refreshes every 2 s)",
            ),
            slider(5.0, 600.0, 5.0, " s"),
            Value::from(30),
        ),
        sd(
            Plugins,
            tk("Containers"),
            "/plugins/settings/containers/log_lines",
            tk("Log lines"),
            tk("How many recent log lines the logs view loads"),
            slider(50.0, 1000.0, 50.0, ""),
            Value::from(200),
        ),
        sd(
            Plugins,
            tk("Services"),
            "/plugins/settings/services/default_scope",
            tk("Default view"),
            tk("Which units the panel shows when it opens"),
            Choice(const { &[("system", tk("System")), ("user", tk("User"))] }),
            Value::from("system"),
        ),
        sd(
            Plugins,
            tk("Services"),
            "/plugins/settings/services/alert_failed",
            tk("Failed-unit alert"),
            tk("Show a badge on the chip when units have failed"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Services"),
            "/plugins/settings/services/journal_lines",
            tk("Journal lines"),
            tk("Recent log lines shown for a selected unit"),
            slider(10.0, 200.0, 10.0, ""),
            Value::from(40),
        ),
        sd(
            Plugins,
            tk("Power"),
            "/plugins/settings/power/show_peripherals",
            tk("Peripheral batteries"),
            tk("List mice, keyboards and headsets that report a battery"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Power"),
            "/plugins/settings/power/history_hours",
            tk("Charge history"),
            tk("Time span of the battery charge sparkline"),
            slider(1.0, 48.0, 1.0, " h"),
            Value::from(12),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/interval_hours",
            tk("Check every"),
            tk("How often to look for updates while the chip is in the bar"),
            slider(1.0, 24.0, 1.0, " h"),
            Value::from(3),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/aur",
            tk("AUR packages"),
            tk("Also check and update AUR packages with the installed AUR helper"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/aur_helper",
            tk("AUR helper"),
            tk(
                "Which AUR helper updates AUR packages, as you; its sudo asks through Mandara's password dialog. Automatic prefers paru, then yay",
            ),
            Choice(AUR_HELPERS),
            Value::from(mandara_ui::plugins::updates::AUR_HELPER_AUTO),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/flatpak",
            "Flatpak",
            tk("Also check Flatpak apps and runtimes"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/cargo",
            "Cargo",
            tk("Also check packages installed with cargo install against crates.io"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/notify",
            tk("Notify about updates"),
            tk("A notification when new updates appear"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/arch_news",
            tk("Arch news"),
            tk("Latest archlinux.org news headline (fetched only while the panel is open)"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/news_count",
            tk("News headlines"),
            tk("How many of the latest Arch news posts the panel lists"),
            slider(1.0, 5.0, 1.0, ""),
            Value::from(1),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/first_check_delay_s",
            tk("First check after"),
            tk("Seconds after login before the first update check"),
            slider(0.0, 600.0, 5.0, " s"),
            Value::from(20),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/run_in",
            tk("Run updates"),
            tk(
                "In Mandara: progress in the panel and Mandara's password dialog. In a terminal: the update command opens there",
            ),
            Choice(
                const {
                    &[
                        ("mandara", tk("In Mandara")),
                        ("terminal", tk("In a terminal")),
                    ]
                },
            ),
            Value::from("mandara"),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/terminal",
            tk("Terminal"),
            tk(
                "Opens updates that need your decision, and every update when they run in a terminal; empty detects ghostty, kitty, foot, alacritty or wezterm",
            ),
            Text {
                placeholder: "ghostty",
            },
            Value::from(""),
        ),
        sd(
            Plugins,
            tk("Updates"),
            "/plugins/settings/updates/nixos_keep",
            tk("Generations to keep"),
            tk(
                "NixOS: how many of the newest generations a clean-up keeps (the running and booted ones always stay)",
            ),
            slider(1.0, 30.0, 1.0, ""),
            Value::from(5),
        ),
        sd(
            Plugins,
            tk("World clock"),
            "/plugins/settings/world-clock/cities",
            tk("Cities"),
            tk("Comma-separated city names (English or Arabic) or time zones like Europe/Lisbon"),
            Text {
                placeholder: "Alexandria, London, New York, Tokyo",
            },
            Value::from("Alexandria, London, New York, Tokyo"),
        ),
        sd(
            Plugins,
            tk("World clock"),
            "/plugins/settings/world-clock/clock",
            tk("Time format"),
            tk("12- or 24-hour times; Follow the shell uses General → 24-hour clock"),
            Choice(
                const {
                    &[
                        ("shell", tk("Follow the shell")),
                        ("24", tk("24-hour")),
                        ("12", tk("12-hour")),
                    ]
                },
            ),
            Value::from("shell"),
        ),
        sd(
            Plugins,
            tk("World clock"),
            "/plugins/settings/world-clock/work_start",
            tk("Working day starts"),
            tk("Highlighted in each city's local time on the meeting planner"),
            slider(0.0, 23.0, 1.0, ":00"),
            Value::from(9),
        ),
        sd(
            Plugins,
            tk("World clock"),
            "/plugins/settings/world-clock/work_end",
            tk("Working day ends"),
            tk("Highlighted in each city's local time on the meeting planner"),
            slider(0.0, 23.0, 1.0, ":00"),
            Value::from(17),
        ),
        sd(
            Plugins,
            tk("World clock"),
            "/plugins/settings/world-clock/bar_cities",
            tk("Cities in the bar"),
            tk("How many of the first cities the bar chip shows (0 = just an icon)"),
            slider(0.0, 4.0, 1.0, ""),
            Value::from(2),
        ),
        sd(
            Plugins,
            tk("Git repositories"),
            "/plugins/settings/git-repos/roots",
            tk("Folders to search"),
            tk("Comma-separated folders; ones that don't exist are skipped"),
            Text {
                placeholder: mandara_services::git_repos::DEFAULT_ROOTS,
            },
            Value::from(mandara_services::git_repos::DEFAULT_ROOTS),
        ),
        sd(
            Plugins,
            tk("Git repositories"),
            "/plugins/settings/git-repos/depth",
            tk("Search depth"),
            tk("How many folder levels below each one to look for repositories"),
            slider(
                mandara_services::git_repos::DEPTH_RANGE.0 as f64,
                mandara_services::git_repos::DEPTH_RANGE.1 as f64,
                1.0,
                "",
            ),
            Value::from(mandara_services::git_repos::DEFAULT_DEPTH),
        ),
        sd(
            Plugins,
            tk("CI status"),
            "/plugins/settings/ci/repos",
            tk("Repositories"),
            tk("Comma-separated GitHub repositories as owner/name"),
            Text {
                placeholder: "theHamdiz/mandara, rust-lang/rust",
            },
            Value::from(""),
        ),
        sd(
            Plugins,
            tk("CI status"),
            "/plugins/settings/ci/use_gh_token",
            tk("Use the gh sign-in"),
            tk(
                "When the gh CLI is signed in, use its token for private repositories and higher rate limits (else GITHUB_TOKEN)",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("CI status"),
            "/plugins/settings/ci/notify",
            tk("Notify when runs finish"),
            tk("A notification when a run you saw in progress passes or fails"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Crash reports"),
            "/plugins/settings/crashes/notify",
            tk("Notify about crashes"),
            tk("A notification when an app crashes"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Network speed"),
            "/plugins/settings/net-speed/unit",
            tk("Units"),
            tk("Rates in bytes (MB/s) or bits (Mb/s)"),
            Choice(const { &[("bytes", tk("Bytes · MB/s")), ("bits", tk("Bits · Mb/s"))] }),
            Value::from("bytes"),
        ),
        sd(
            Plugins,
            tk("Network speed"),
            "/plugins/settings/net-speed/bar_upload",
            tk("Upload in the bar"),
            tk("Show the upload rate next to download in the bar chip"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Network speed"),
            "/plugins/settings/net-speed/public_ip_url",
            tk("Public IP service"),
            tk("Queried once when the panel opens; must answer with the address as plain text"),
            Text {
                placeholder: "https://api.ipify.org",
            },
            Value::from("https://api.ipify.org"),
        ),
        sd(
            Plugins,
            tk("Network speed"),
            "/plugins/settings/net-speed/speed_test_mb",
            tk("Speed test size"),
            tk("Downloaded from speed.cloudflare.com only when you press Run test"),
            slider(5.0, 200.0, 5.0, " MB"),
            Value::from(25),
        ),
        sd(
            Plugins,
            tk("Authenticator"),
            "/plugins/settings/authenticator/clear_seconds",
            tk("Clear copied codes after"),
            tk("Wipes the clipboard if it still holds the code (0 = never)"),
            slider(0.0, 120.0, 5.0, " s"),
            Value::from(30),
        ),
        sd(
            Plugins,
            tk("Color picker"),
            "/plugins/settings/color-picker/copy_on_pick",
            tk("Copy picked colors"),
            tk("Put the picked color on the clipboard right away"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Color picker"),
            "/plugins/settings/color-picker/copy_format",
            tk("Copy as"),
            tk("Format copied when a color is picked"),
            Choice(
                const {
                    &[
                        ("hex", "HEX"),
                        ("rgb", "RGB"),
                        ("hsl", "HSL"),
                        ("oklch", "OKLCH"),
                    ]
                },
            ),
            Value::from("hex"),
        ),
        sd(
            Plugins,
            tk("Color picker"),
            "/plugins/settings/color-picker/open_after_pick",
            tk("Open the panel after picking"),
            tk("Show formats, ramp and contrast for the new color"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/rotate",
            tk("New reminder"),
            tk(
                "How often the desktop widgets show a new verse or hadith; the panel and sidebar show a fresh one each time they open",
            ),
            Choice(const { &[("daily", tk("Every day")), ("hourly", tk("Every hour"))] }),
            Value::from("daily"),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/sources",
            tk("Reminders from"),
            tk("Both: picked at random from the verses and hadith together"),
            Choice(
                const {
                    &[
                        ("both", tk("Qur'an and hadith")),
                        ("quran", tk("Qur'an")),
                        ("hadith", tk("Hadith")),
                    ]
                },
            ),
            Value::from("both"),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/show_translation",
            tk("Show the meaning"),
            tk(
                "The meaning in your language under the Arabic; the Qur'an's is downloaded once from Tanzil (api.alquran.cloud). Off: Arabic only",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/arabic_size",
            tk("Arabic size"),
            tk("How large the verses and hadith are set"),
            Choice(
                const {
                    &[
                        ("small", tk("Small")),
                        ("medium", tk("Medium")),
                        ("large", tk("Large")),
                    ]
                },
            ),
            Value::from("medium"),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/bar_label",
            tk("In the bar"),
            tk("Just the arch, or the arch with today's step"),
            Choice(
                const {
                    &[
                        ("glyph", tk("Arch only")),
                        ("step", tk("Arch and today's step")),
                    ]
                },
            ),
            Value::from("glyph"),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            JANNAH_REMINDERS_PATH,
            tk("Reminders"),
            tk("Quiet notifications with a fresh verse or hadith"),
            Choice(
                const {
                    &[
                        (jannah_reminders::OFF, tk("Off")),
                        (jannah_reminders::MORNING, tk("Each morning")),
                        (jannah_reminders::SPREAD, tk("Spread through the day")),
                        (jannah_reminders::TIMES, tk("At exact times")),
                    ]
                },
            ),
            Value::from(jannah_reminders::OFF),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/reminder_count",
            tk("Reminders a day"),
            tk("How many, evenly apart from the first to the last"),
            Number {
                min: 1.0,
                max: jannah_reminders::MAX_COUNT as f64,
            },
            Value::from(jannah_reminders::DEFAULT_COUNT),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/reminder_start",
            tk("First reminder"),
            tk("When the first one comes"),
            Time,
            Value::from(jannah_reminders::DEFAULT_START),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/reminder_end",
            tk("Last reminder"),
            tk("When the last one comes; earlier than the first means after midnight"),
            Time,
            Value::from(jannah_reminders::DEFAULT_END),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/reminder_times",
            tk("Reminder times"),
            tk("As many as you like, to the minute; hold an arrow to go faster"),
            Times,
            Value::Array(Vec::new()),
        ),
        sd(
            Plugins,
            tk("Jannah"),
            "/plugins/settings/jannah/language",
            tk("Language"),
            tk(
                "Follow Mandara, or a language of its own: its panel, bar item, sidebar card, widgets and the meanings it shows; the rest of Mandara keeps its language",
            ),
            Choice(PLUGIN_LANGUAGES),
            Value::from("follow"),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/collections",
            tk("Collections"),
            tk(
                "Downloaded on their own when the plugin is on: bukhari, muslim, abudawud, tirmidhi, nasai, ibnmajah, malik, nawawi, qudsi, dehlawi",
            ),
            List {
                placeholder: "bukhari, muslim",
            },
            Value::from(vec!["bukhari", "muslim"]),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/show_translation",
            tk("Show the meaning"),
            tk(
                "The meaning in your language under the Arabic (English where the collection has none in yours). Off: Arabic only",
            ),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/arabic_size",
            tk("Arabic size"),
            tk("How large the hadith are set"),
            Choice(
                const {
                    &[
                        ("small", tk("Small")),
                        ("medium", tk("Medium")),
                        ("large", tk("Large")),
                    ]
                },
            ),
            Value::from("medium"),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/hide_chain",
            tk("Fold the chain of narrators"),
            tk("The reader shows the Prophet's words first; the chain opens with a tap"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/rotate",
            tk("New hadith"),
            tk("How often the hadith of the day changes, the same everywhere"),
            Choice(const { &[("daily", tk("Every day")), ("hourly", tk("Every hour"))] }),
            Value::from("daily"),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/daily_collections",
            tk("Hadith of the day from"),
            tk("Collections the daily hadith is picked from (Bukhari and Muslim keep it sahih)"),
            List {
                placeholder: "bukhari, muslim",
            },
            Value::from(vec!["bukhari", "muslim"]),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/bar_label",
            tk("In the bar"),
            tk("Just the glyph, or the glyph with today's reference"),
            Choice(
                const {
                    &[
                        ("glyph", tk("Glyph only")),
                        ("reference", tk("Glyph and today's reference")),
                    ]
                },
            ),
            Value::from("glyph"),
        ),
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/language",
            tk("Language"),
            tk(
                "Follow Mandara, or a language of its own: its panel, bar item, sidebar card, widgets and the meanings it shows; the rest of Mandara keeps its language",
            ),
            Choice(PLUGIN_LANGUAGES),
            Value::from("follow"),
        ),
        // An action row (on a live path, as the other command rows are).
        sd(
            Plugins,
            tk("Hadith"),
            "/plugins/settings/hadith/collections",
            tk("Downloaded collections"),
            tk(
                "Delete every downloaded collection from this computer; nothing is downloaded again on its own",
            ),
            Command {
                button: tk("Remove all"),
                args: &["hadith", "remove", "all"],
            },
            Value::from(vec!["bukhari", "muslim"]),
        ),
        sd(
            Plugins,
            tk("Qur'an"),
            "/plugins/settings/quran/reciter",
            tk("Reciter"),
            tk(
                "Downloaded recitations stay available offline. Abdulrashid Sufi downloads a complete surah before playing its ayahs.",
            ),
            Choice(&mandara_services::quran::player::RECITER_CHOICES),
            Value::from(mandara_services::quran::player::DEFAULT_RECITER),
        ),
        sd(
            Plugins,
            tk("Qur'an"),
            "/plugins/settings/quran/translation",
            tk("Translation"),
            tk(
                "Another translation in your language, by its identifier (`mandara msg quran editions` lists them); empty uses the default. Arabic shows no translation",
            ),
            Text {
                placeholder: "en.sahih",
            },
            Value::from(""),
        ),
        sd(
            Plugins,
            tk("Qur'an"),
            "/plugins/settings/quran/arabic_size",
            tk("Arabic size"),
            tk("How large the reader sets the Arabic"),
            Choice(
                const {
                    &[
                        ("small", tk("Small")),
                        ("medium", tk("Medium")),
                        ("large", tk("Large")),
                    ]
                },
            ),
            Value::from("medium"),
        ),
        sd(
            Plugins,
            tk("Qur'an"),
            "/plugins/settings/quran/language",
            tk("Language"),
            tk(
                "Follow Mandara, or a language of its own: its panel, bar item, sidebar card, widgets and the meanings it shows; the rest of Mandara keeps its language",
            ),
            Choice(PLUGIN_LANGUAGES),
            Value::from("follow"),
        ),
        // An action row (no value of its own; the default keeps the settings
        // table valid TOML).
        sd(
            Plugins,
            tk("Qur'an"),
            "/plugins/settings/quran/remove",
            tk("Downloaded Qur'an"),
            tk(
                "Remove the text, the meanings and the cached recitations; the panel offers to download them again",
            ),
            Command {
                button: tk("Remove"),
                args: &["quran", "remove"],
            },
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Soundscapes"),
            "/plugins/settings/soundscapes/bar_timer",
            tk("Sleep timer in the bar"),
            tk("Show the minutes left next to the playing indicator"),
            Toggle,
            Value::from(true),
        ),
        // Radio: playback, looks, stations and the directory.
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/usual",
            tk("Usual station"),
            tk("What the play button starts when no station is chosen yet"),
            Choice(
                const {
                    &[
                        ("last", tk("The last one played")),
                        ("favourite", tk("Your first favourite")),
                    ]
                },
            ),
            Value::from("last"),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/resume_on_login",
            tk("Resume on login"),
            tk("Start the usual station when Mandara starts"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/per_station_volume",
            tk("Volume per station"),
            tk("Each station remembers its own volume"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/auto_reconnect",
            tk("Reconnect when a stream drops"),
            tk("Try again, waiting a little longer each time"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/reconnect_attempts",
            tk("Reconnection attempts"),
            tk("Tries before giving up on a station that dropped"),
            slider(1.0, 30.0, 1.0, ""),
            Value::from(8),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/buffer_seconds",
            tk("Buffer"),
            tk(
                "Audio held ahead of what you hear: longer rides out a shaky connection, shorter starts sooner",
            ),
            slider(2.0, 10.0, 1.0, " s"),
            Value::from(4),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/sleep_minutes",
            tk("Sleep timer"),
            tk("How long the panel's sleep timer runs before the radio fades out"),
            Choice(
                const {
                    &[
                        ("15", tk("15 minutes")),
                        ("30", tk("30 minutes")),
                        ("45", tk("45 minutes")),
                        ("60", tk("1 hour")),
                        ("90", tk("1½ hours")),
                    ]
                },
            ),
            Value::from(30),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/media_controls",
            tk("Media keys and controls"),
            tk("Show the radio to media keys, the media panel and other apps' controls"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Radio playback"),
            "/plugins/settings/radio/notify_now_playing",
            tk("Now-playing notifications"),
            tk("A quiet notification when the song changes"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Radio look"),
            "/plugins/settings/radio/bar_style",
            tk("In the bar"),
            tk("What the bar item shows while a station plays"),
            Choice(
                const {
                    &[
                        ("full", tk("Art, live dot and title")),
                        ("compact", tk("Art and live dot")),
                        ("icon", tk("Radio icon")),
                    ]
                },
            ),
            Value::from("full"),
        ),
        sd(
            Plugins,
            tk("Radio look"),
            "/plugins/settings/radio/marquee_speed",
            tk("Scrolling title"),
            tk("How fast a long title scrolls in the bar (it stays still with reduced motion)"),
            Choice(
                const {
                    &[
                        ("off", tk("Off")),
                        ("slow", tk("Slow")),
                        ("normal", tk("Normal")),
                        ("fast", tk("Fast")),
                    ]
                },
            ),
            Value::from("normal"),
        ),
        sd(
            Plugins,
            tk("Radio look"),
            "/plugins/settings/radio/bar_width",
            tk("Title width"),
            tk("Room for the title in the bar"),
            slider(80.0, 320.0, 10.0, " px"),
            Value::from(180),
        ),
        sd(
            Plugins,
            tk("Radio look"),
            "/plugins/settings/radio/art_style",
            tk("Station art"),
            tk("Colours of the art drawn for each station"),
            Choice(
                const {
                    &[
                        ("vivid", tk("Vivid")),
                        ("soft", tk("Soft")),
                        ("theme", tk("Theme accent")),
                    ]
                },
            ),
            Value::from("vivid"),
        ),
        sd(
            Plugins,
            tk("Radio look"),
            "/plugins/settings/radio/show_meter",
            tk("Level meter"),
            tk("Bars that move with the sound in the now-playing card"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Radio look"),
            "/plugins/settings/radio/show_details",
            tk("Stream details"),
            tk("Format, bitrate and buffer health in the now-playing card"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Radio stations"),
            "/plugins/settings/radio/categories",
            tk("Shelves"),
            tk(
                "Shelves shown: news, talk, pop, rock, jazz, classical, electronic, chill, ambient, world, arabic, quran, kids",
            ),
            List {
                placeholder: "jazz, classical, chill",
            },
            Value::from(vec![
                "news",
                "talk",
                "pop",
                "rock",
                "jazz",
                "classical",
                "electronic",
                "chill",
                "ambient",
                "world",
                "arabic",
                "quran",
                "kids",
            ]),
        ),
        sd(
            Plugins,
            tk("Radio stations"),
            "/plugins/settings/radio/directory",
            tk("Station directory"),
            tk("Search radio-browser.info from the panel; nothing is sent until you search"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Radio stations"),
            "/plugins/settings/radio/directory_limit",
            tk("Directory results"),
            tk("Stations shown per directory search"),
            slider(10.0, 50.0, 5.0, ""),
            Value::from(25),
        ),
        sd(
            Plugins,
            tk("Uptime monitor"),
            "/plugins/settings/uptime/checks",
            tk("Checks"),
            tk(
                "Comma-separated https:// or http:// addresses, or host:port for a TCP check; name one with Name=target",
            ),
            Text {
                placeholder: "Home NAS=nas.local:22, Blog=https://example.com",
            },
            Value::from(""),
        ),
        sd(
            Plugins,
            tk("Uptime monitor"),
            "/plugins/settings/uptime/interval_s",
            tk("Check every"),
            tk("How often every check runs in the background"),
            slider(10.0, 3600.0, 10.0, " s"),
            Value::from(60),
        ),
        sd(
            Plugins,
            tk("Uptime monitor"),
            "/plugins/settings/uptime/notify",
            tk("Notify on changes"),
            tk("Send a notification when a check goes down or comes back up"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Share to phone"),
            "/plugins/settings/share/minutes",
            tk("Stop sharing after"),
            tk("The link stops working after this long"),
            slider(1.0, 120.0, 1.0, " min"),
            Value::from(10),
        ),
        sd(
            Plugins,
            tk("Share to phone"),
            "/plugins/settings/share/once",
            tk("Stop after the first download"),
            tk("The link stops working once your phone has downloaded the item"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/notify",
            tk("Notify when tasks finish"),
            tk("Post a notification when a task is done or fails"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/show_when_idle",
            tk("Show idle light in the bar"),
            tk("When no task is running, draw a quiet dim light instead of leaving the pill empty"),
            Toggle,
            Value::from(false),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_width",
            tk("Light cell width"),
            tk("Width of each cell in the bar's task light"),
            slider(2.0, 6.0, 0.5, " px"),
            Value::from(3),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_height",
            tk("Light cell height"),
            tk("Height of each cell in the bar's task light"),
            slider(4.0, 16.0, 1.0, " px"),
            Value::from(8),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_gap",
            tk("Light cell spacing"),
            tk("Gap between the cells of the task light"),
            slider(0.0, 6.0, 0.5, " px"),
            Value::from(2),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_period",
            tk("Breath period"),
            tk("Seconds for one full breath of the task light"),
            slider(0.5, 5.0, 0.1, " s"),
            Value::from(1.6),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_phase",
            tk("Ripple offset"),
            tk("Phase offset between neighbouring cells; spread of the ripple"),
            slider(0.0, 0.8, 0.02, ""),
            Value::from(0.18),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_min_alpha",
            tk("Dim brightness"),
            tk("Dimmest brightness while the task light breathes, from 0 to 1"),
            slider(0.0, 1.0, 0.05, ""),
            Value::from(0.3),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_max_alpha",
            tk("Bright brightness"),
            tk("Brightest brightness while the task light breathes, from 0 to 1"),
            slider(0.1, 1.0, 0.05, ""),
            Value::from(1),
        ),
        sd(
            Plugins,
            tk("Task progress"),
            "/plugins/settings/progress/light_idle_alpha",
            tk("Idle brightness"),
            tk("Brightness of the light row when nothing is running, from 0 to 1"),
            slider(0.0, 1.0, 0.05, ""),
            Value::from(0.55),
        ),
        sd(
            Plugins,
            tk("Eye breaks"),
            "/plugins/settings/breaks/every_min",
            tk("Break every"),
            tk(
                "Minutes of active work between short breaks; time away from the keyboard doesn't count",
            ),
            slider(5.0, 120.0, 5.0, " min"),
            Value::from(20),
        ),
        sd(
            Plugins,
            tk("Eye breaks"),
            "/plugins/settings/breaks/short_s",
            tk("Short break length"),
            tk("How long to look at something 6 metres away"),
            slider(10.0, 120.0, 5.0, " s"),
            Value::from(20),
        ),
        sd(
            Plugins,
            tk("Eye breaks"),
            "/plugins/settings/breaks/long_every_min",
            tk("Long break every"),
            tk("Minutes of active work between longer breaks (0 = no long breaks)"),
            slider(0.0, 240.0, 15.0, " min"),
            Value::from(60),
        ),
        sd(
            Plugins,
            tk("Eye breaks"),
            "/plugins/settings/breaks/long_min",
            tk("Long break length"),
            tk("Time to stand up, stretch and rest your eyes"),
            slider(1.0, 30.0, 1.0, " min"),
            Value::from(5),
        ),
        sd(
            Plugins,
            tk("Eye breaks"),
            "/plugins/settings/breaks/style",
            tk("Reminder"),
            tk(
                "A notification, or a soft dimmed screen with a countdown (it never takes the keyboard)",
            ),
            Choice(
                const {
                    &[
                        ("notification", tk("Notification")),
                        ("overlay", tk("Dimmed screen")),
                    ]
                },
            ),
            Value::from("notification"),
        ),
        sd(
            Plugins,
            tk("Eye breaks"),
            "/plugins/settings/breaks/skip_fullscreen",
            tk("Wait during fullscreen"),
            tk("Hold reminders while a fullscreen window (a game, a video) has focus"),
            Toggle,
            Value::from(true),
        ),
        sd(
            Plugins,
            tk("Presentation mode"),
            "/plugins/settings/presentation/auto_screen_share",
            tk("Start when sharing the screen"),
            tk("Turn on while an app shares your screen, and off again when sharing stops. Applies to shares that start after it's on and the shell is running"),
            Toggle,
            Value::from(false),
        ),
        // Compositor
        s(
            Compositor,
            tk("Integration"),
            "/compositor/manage",
            tk("Manage compositor drop-in"),
            tk("Write rules, binds and colors to ~/.config/mandara/generated"),
            Toggle,
        ),
        s(
            Compositor,
            tk("Integration"),
            "/compositor/autostart",
            tk("Start at login"),
            "",
            Toggle,
        ),
        s(
            Compositor,
            tk("Integration"),
            "/integrations/compositor_borders",
            tk("Sync border colors"),
            tk("Window borders follow the theme"),
            Toggle,
        ),
        s(
            Compositor,
            tk("Integration"),
            "/compositor/doctor_notify",
            tk("Tell me about config problems"),
            tk(
                "When your compositor config or the compositor changed, the Config doctor checks it once at start-up and sends one notification about new problems",
            ),
            Toggle,
        ),
        s(
            Compositor,
            tk("Window look"),
            "/compositor/look/gaps_inner",
            tk("Gaps between windows"),
            tk("Unset keeps your compositor's value"),
            optional(0.0, 48.0, 1.0, " px", 10.0),
        ),
        s(
            Compositor,
            tk("Window look"),
            "/compositor/look/gaps_outer",
            tk("Gaps to screen edges"),
            tk("Unset keeps your compositor's value"),
            optional(0.0, 64.0, 1.0, " px", 10.0),
        ),
        s(
            Compositor,
            tk("Window look"),
            "/compositor/border_width",
            tk("Border width"),
            tk("Window border / focus ring thickness"),
            optional(0.0, 10.0, 1.0, " px", 2.0),
        ),
        s(
            Compositor,
            tk("Window look"),
            "/compositor/look/rounding",
            tk("Corner radius"),
            tk("Rounded window corners"),
            optional(0.0, 32.0, 1.0, " px", 12.0),
        ),
        s(
            Compositor,
            tk("Window look"),
            "/compositor/look/active_opacity",
            tk("Focused window opacity"),
            "",
            optional(0.3, 1.0, 0.01, "", 1.0),
        ),
        s(
            Compositor,
            tk("Window look"),
            "/compositor/look/inactive_opacity",
            tk("Unfocused window opacity"),
            "",
            optional(0.3, 1.0, 0.01, "", 0.92),
        ),
        s(
            Compositor,
            tk("Effects"),
            "/compositor/look/blur",
            tk("Blur"),
            tk("Background blur behind translucent windows (MangoWM, Hyprland, Niri 26.04+, scroll)"),
            Choice(TRI),
        ),
        s(
            Compositor,
            tk("Effects"),
            "/compositor/look/shadows",
            tk("Shadows"),
            tk("Drop shadows under windows"),
            Choice(TRI),
        ),
        s(
            Compositor,
            tk("Effects"),
            "/compositor/look/animations",
            tk("Animations"),
            tk("Compositor window animations"),
            Choice(TRI),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_blur",
            tk("SceneFX blur"),
            tk("Background blur"),
            Toggle,
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_blur_optimized",
            tk("Optimized blur"),
            tk("Faster blur on static backgrounds"),
            Toggle,
        ),
        // The help is the config key itself.
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_sync_obj",
            tk("Explicit sync"),
            "sync_obj_enable",
            Toggle,
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_fx/blur_radius",
            tk("Blur radius"),
            "blur_params_radius",
            optional(1.0, 20.0, 1.0, " px", 5.0),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_fx/blur_passes",
            tk("Blur passes"),
            "blur_params_num_passes",
            optional(1.0, 6.0, 1.0, "", 2.0),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_fx/shadows_size",
            tk("Shadow size"),
            "shadows_size",
            optional(0.0, 60.0, 1.0, " px", 10.0),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_fx/shadows_blur",
            tk("Shadow softness"),
            "shadows_blur",
            optional(0.0, 60.0, 1.0, " px", 15.0),
        ),
        sd(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/style",
            tk("Overview"),
            tk(
                "What the Overview hot corner and compositor overview toggle open. Workspace modes need MangoWM 0.19+",
            ),
            Choice(
                const {
                    &[
                        ("classic", tk("Classic (window cards)")),
                        ("workspace-all", tk("Workspace overview · all tags")),
                        ("workspace-occupied", tk("Workspace overview · occupied")),
                        (
                            "workspace-scroll-all",
                            tk("Workspace overview · scroll all"),
                        ),
                        (
                            "workspace-scroll-occupied",
                            tk("Workspace overview · scroll occupied"),
                        ),
                    ]
                },
            ),
            Value::from("classic"),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/gap_inner",
            tk("Overview card gap"),
            tk("Gap between window cards in the classic overview, which MangoWM's hot area also opens (unset keeps MangoWM's value)"),
            optional(0.0, mandara_config::compositor::MANGO_CLASSIC_OVERVIEW_GAP_STUDIO_MAX as f64, 1.0, " px", mandara_config::compositor::MANGO_CLASSIC_OVERVIEW_GAPS.0 as f64),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/gap_outer",
            tk("Overview edge gap"),
            tk("Space between the classic overview's cards and the screen edges (unset keeps MangoWM's value)"),
            optional(0.0, mandara_config::compositor::MANGO_CLASSIC_OVERVIEW_GAP_STUDIO_MAX as f64, 1.0, " px", mandara_config::compositor::MANGO_CLASSIC_OVERVIEW_GAPS.1 as f64),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/gap",
            tk("Workspace overview gap"),
            tk("Gap between workspace preview cards (MangoWM 0.19+; unset keeps MangoWM's value)"),
            optional(0.0, mandara_config::compositor::MANGO_OVERVIEW_GAP_MAX as f64, 1.0, " px", 5.0),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/scroll_direction",
            tk("Workspace overview scroll"),
            tk("Scrolling strip direction for scroll_all / scroll_occupied (MangoWM 0.19+)"),
            Choice(
                const {
                    &[
                        ("null", tk("Your config")),
                        ("horizontal", tk("Horizontal")),
                        ("vertical", tk("Vertical")),
                    ]
                },
            ),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/focused_dim_opacity",
            tk("Focused workspace dim"),
            tk("Black overlay on the selected workspace preview (MangoWM 0.19+)"),
            optional(0.0, 1.0, 0.05, "", 0.0),
        ),
        s(
            Compositor,
            tk("MangoWM"),
            "/compositor/mango_overview/unfocused_dim_opacity",
            tk("Other workspaces dim"),
            tk("Black overlay on unselected workspace previews (MangoWM 0.19+)"),
            optional(0.0, 1.0, 0.05, "", 0.2),
        ),
        s(
            Compositor,
            tk("Niri"),
            "/compositor/niri/default_column_width",
            tk("Default column width"),
            tk("New columns' share of the screen width"),
            optional(0.1, 1.0, 0.05, "", 0.5),
        ),
        s(
            Compositor,
            tk("Niri"),
            "/compositor/niri/center_focused_column",
            tk("Center focused column"),
            tk("Keep the focused column in the middle of the screen"),
            Choice(
                const {
                    &[
                        ("null", tk("Your config")),
                        ("never", tk("Never")),
                        ("on-overflow", tk("When it overflows")),
                        ("always", tk("Always")),
                    ]
                },
            ),
        ),
        s(
            Compositor,
            tk("Niri"),
            "/compositor/niri/always_center_single_column",
            tk("Center a lone column"),
            tk("A single column sits in the middle instead of at the left edge"),
            Choice(const { &[("null", tk("Your config")), ("true", tk("On"))] }),
        ),
        s(
            Compositor,
            tk("Hyprland"),
            "/compositor/hyprland/blur_size",
            tk("Blur size"),
            "decoration:blur:size",
            optional(1.0, 20.0, 1.0, " px", 8.0),
        ),
        s(
            Compositor,
            tk("Hyprland"),
            "/compositor/hyprland/blur_passes",
            tk("Blur passes"),
            "decoration:blur:passes",
            optional(1.0, 6.0, 1.0, "", 2.0),
        ),
        s(
            Compositor,
            tk("Hyprland"),
            "/compositor/hyprland/shadow_range",
            tk("Shadow range"),
            "decoration:shadow:range",
            optional(0.0, 60.0, 1.0, " px", 20.0),
        ),
        s(
            Compositor,
            tk("Hyprland"),
            "/compositor/hyprland/dim_inactive",
            tk("Dim unfocused windows"),
            "decoration:dim_inactive",
            Choice(TRI),
        ),
        s(
            Compositor,
            tk("Hyprland"),
            "/compositor/hyprland/dim_strength",
            tk("Dim strength"),
            "decoration:dim_strength",
            optional(0.0, 1.0, 0.05, "", 0.1),
        ),
        // Audio & media
        sd(
            Audio,
            tk("Visualizer"),
            "/plugins/settings/media/visualizer_style",
            tk("Visualizer style"),
            tk("How the media panel draws the live audio spectrum"),
            Choice(
                const {
                    &[
                        ("bars", tk("Mirrored bars")),
                        ("wave", tk("Liquid wave")),
                        ("ring", tk("Album ring")),
                    ]
                },
            ),
            Value::from("bars"),
        ),
        sd(
            Audio,
            tk("Visualizer"),
            "/plugins/settings/media/visualizer_bars",
            tk("Number of bars"),
            tk("How many bars or dots the spectrum uses"),
            slider(8.0, 64.0, 2.0, ""),
            Value::from(32),
        ),
        sd(
            Audio,
            tk("Visualizer"),
            "/plugins/settings/media/visualizer_smoothing",
            tk("Smoothing"),
            tk("Higher values fall back more slowly for a calmer motion"),
            slider(0.0, 0.95, 0.05, ""),
            Value::from(0.35),
        ),
        // App themes (cross-app sync)
        s(
            Templates,
            tk("App themes"),
            "/theme/desktop_colors",
            tk("Desktop colors"),
            tk("Apps that draw their own controls, such as skwir, wear your palette. Mandara writes it to desktop-colors.toml in your session's runtime folder and removes it when switched off."),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/ghostty",
            "Ghostty",
            tk("Terminal colors follow the theme"),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/gtk4",
            tk("GTK 3 / 4 & libadwaita"),
            tk(
                "Local GTK styles also reach Celluloid and Rufin Flatpaks. In Rufin, choose System for both theme and accent. Personal CSS is backed up and restored.",
            ),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/qt6",
            tk("Qt 5 / 6 (qt6ct, qt5ct)"),
            tk(
                "Writes a mandara scheme and points qt6ct / qt5ct at it so Qt apps use Mandara colours",
            ),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/kvantum",
            "Kvantum",
            tk("A “Mandara” Kvantum theme in ~/.cache/mandara/themes/kvantum"),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/kvantum_apply",
            tk("Use the Kvantum theme"),
            tk("Links it into ~/.config/Kvantum and runs kvantummanager --set Mandara"),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/zed",
            "Zed",
            tk("A “Mandara” editor theme"),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/fuzzel",
            "Fuzzel",
            tk("Launcher colors"),
            Toggle,
        ),
        s(
            Templates,
            tk("App themes"),
            "/integrations/btop",
            "btop",
            tk("Writes a mandara theme and selects it in btop.conf. Your earlier theme comes back when you switch this off."),
            Toggle,
        ),
    ]
}

/// A setting that is unset (`null`) in a config tree.
static NULL: Value = Value::Null;

/// `/bar/...` in the registry means the primary bar, which now lives at
/// `/bars/<id>/...`. The registry keeps its stable `/bar` paths (and the
/// `/bar` alias of commands and `config get`), so every read and write is
/// translated here. The primary is `order[0]`; a hand-written table without
/// an order falls back to its first id.
fn config_path<'a>(root: &Value, path: &'a str) -> std::borrow::Cow<'a, str> {
    let Some(rest) = path.strip_prefix("/bar/") else {
        return std::borrow::Cow::Borrowed(path);
    };
    let id = root
        .pointer("/bars/order/0")
        .and_then(Value::as_str)
        .or_else(|| {
            root.pointer("/bars")
                .and_then(Value::as_object)
                .and_then(|bars| {
                    bars.keys()
                        .find(|key| key.as_str() != "order")
                        .map(String::as_str)
                })
        })
        .unwrap_or("main");
    std::borrow::Cow::Owned(format!("/bars/{id}/{rest}"))
}

/// Jannah's reminders, and the older on/off switch that counts until they
/// are set (the shell reads both the same way).
const JANNAH_REMINDERS_PATH: &str = "/plugins/settings/jannah/reminders";
const JANNAH_MORNING_PATH: &str = "/plugins/settings/jannah/morning_reminder";

/// What the setting at `path`, not set itself, is by an older setting it
/// replaced: shown as it works, and left as written until it is changed.
fn older_value(root: &Value, path: &str) -> Option<&'static Value> {
    static MORNING: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| Value::from(jannah_reminders::MORNING));
    (path == JANNAH_REMINDERS_PATH && root.pointer(JANNAH_MORNING_PATH) == Some(&Value::Bool(true))).then(|| &*MORNING)
}

/// `setting`'s value in the JSON tree `root`, borrowed: what [`get`]
/// returns, without cloning it.
fn resolve<'a>(root: &'a Value, setting: &'a Setting) -> &'a Value {
    let path = config_path(root, setting.path);
    root.pointer(&path)
        .filter(|v| !v.is_null() || setting.default.is_none())
        .or_else(|| older_value(root, setting.path))
        .or(setting.default.as_deref())
        .unwrap_or(&NULL)
}

/// What the Material design language draws `setting` as, where that isn't
/// what is set: a choice of your own always wins.
fn as_material(setting: &Setting, cfg: &ShellConfig) -> Option<Value> {
    thread_local! {
        /// The last style asked about and what Material draws it as: a page
        /// of galleries asks about one style many times a frame.
        static DRAWN: RefCell<Option<(mandara_config::desktop::StyleConfig, Value)>> = const { RefCell::new(None) };
    }
    // (Studio can have a style of its own.)
    let (key, own) = match setting.path.strip_prefix("/studio/style/") {
        Some(key) => (key, &cfg.studio.as_deref()?.style),
        None => (setting.path.strip_prefix("/style/")?, &cfg.style),
    };
    if !own.language.is_material() || key.contains('/') {
        return None;
    }
    DRAWN.with_borrow_mut(|last| {
        if last.as_ref().is_none_or(|(style, _)| style != own) {
            *last = Some((own.clone(), serde_json::to_value(&*own.drawn()).ok()?));
        }
        let drawn = last.as_ref()?.1.get(key)?;
        (drawn != resolve(&json_of(cfg), setting)).then(|| drawn.clone())
    })
}

/// [`get`], as the design language in use draws it.
pub fn shown(cfg: &ShellConfig, setting: &Setting) -> Value {
    as_material(setting, cfg).unwrap_or_else(|| get(cfg, setting))
}

/// Reads a setting's current value.
pub fn get(cfg: &ShellConfig, setting: &Setting) -> Value {
    resolve(&json_of(cfg), setting).clone()
}

/// How many of `settings` hold another value than their default, compared
/// in place: a group's header asks on every frame.
pub fn changed(cfg: &ShellConfig, settings: &[&Setting]) -> usize {
    let root = json_of(cfg);
    DEFAULTS.with(|defaults| settings.iter().filter(|s| s.control.has_value() && resolve(&root, s) != resolve(defaults, s)).count())
}

/// The settings not at their default in `cfg`, in registry order. Compares
/// against the cached default tree and serializes `cfg` at most once (not
/// at all when it is the primed snapshot), so a page can call it per frame.
pub fn non_default(cfg: &ShellConfig) -> Vec<&'static Setting> {
    let root = json_of(cfg);
    DEFAULTS.with(|defaults| {
        settings()
            .iter()
            .filter(|s| resolve(&root, s) != resolve(defaults, s))
            .collect()
    })
}

/// A layout reset leaves removed plugins absent until explicitly restored.
pub(crate) fn layout_defaults(cfg: &ShellConfig) -> ShellConfig {
    let mut defaults = ShellConfig::default();
    for id in &cfg.plugins.removed {
        defaults.take_plugin_places(id);
    }
    defaults
}

fn layout_default_tree(cfg: &ShellConfig) -> Rc<Value> {
    if cfg.plugins.removed.is_empty() {
        return DEFAULTS.with(Rc::clone);
    }
    thread_local! {
        static FILTERED: std::cell::RefCell<Option<(Vec<String>, Rc<Value>)>> = const { std::cell::RefCell::new(None) };
    }
    FILTERED.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((removed, tree)) = &*cache
            && *removed == cfg.plugins.removed
        {
            return tree.clone();
        }
        let tree = Rc::new(serde_json::to_value(layout_defaults(cfg)).unwrap_or(Value::Null));
        *cache = Some((cfg.plugins.removed.clone(), tree.clone()));
        tree
    })
}

/// Custom page editors compare their lists with the same filtered defaults
/// used by resets. The serialized defaults are cached until removals change.
pub(crate) fn changed_paths(cfg: &ShellConfig, paths: &[&str]) -> usize {
    let root = json_of(cfg);
    let defaults = layout_default_tree(cfg);
    paths
        .iter()
        .filter(|path| {
            let path = config_path(&root, path);
            root.pointer(&path) != defaults.pointer(&path)
        })
        .count()
}

/// The settings whose values differ between two configs, in registry
/// order. Each config is serialized once, not once per setting.
pub fn differing(before: &ShellConfig, after: &ShellConfig) -> Vec<&'static Setting> {
    let (a, b) = (json_of(before), json_of(after));
    settings()
        .iter()
        .filter(|s| resolve(&a, s) != resolve(&b, s))
        .collect()
}

/// Writes `value` at the setting's path (creating intermediate objects) and
/// validates by deserializing the whole config.
pub fn set(cfg: &ShellConfig, setting: &Setting, value: Value) -> Result<ShellConfig, String> {
    let value = integral(value);
    let mut root = Value::clone(&json_of(cfg));
    if setting.path == WALLPAPER_SCHEME_PATH && !value.is_null() {
        use_wallpaper_colors(&mut root)?;
    }
    let or_empty = HEX_COLOR_OR_EMPTY_PATHS.contains(&setting.path);
    if (or_empty || HEX_COLOR_PATHS.contains(&setting.path) || setting.path == "/studio/theme/color")
        && let Some(text) = value.as_str()
        && !(or_empty && text.trim().is_empty())
        && mandara_theme::Color::from_hex(text.trim()).is_err()
    {
        return Err(tf(
            "{value} isn't a color: use hex like #1e1e2e",
            &[("value", &text)],
        ));
    }
    if setting.path == JANNAH_REMINDERS_PATH
        && let Some(older) = root.pointer_mut(JANNAH_MORNING_PATH)
    {
        // The switch this replaced follows the choice, so a version from
        // before does as chosen.
        *older = Value::from(value == jannah_reminders::MORNING);
    }
    if setting.path == "/lock/design"
        && let Some(picked) = root.pointer_mut("/lock/design_picked")
    {
        *picked = Value::from(true);
    }
    let path = config_path(&root, setting.path);
    let mut cursor = &mut root;
    let mut parts = path.trim_start_matches('/').split('/').peekable();
    while let Some(part) = parts.next() {
        if !cursor.is_object() {
            *cursor = Value::Object(Default::default());
        }
        let Value::Object(map) = cursor else { break };
        if parts.peek().is_none() {
            map.insert(part.to_string(), value);
            break;
        }
        cursor = map
            .entry(part.to_string())
            .or_insert_with(|| Value::Object(Default::default()));
    }
    if setting.path == "/general/units" {
        // An explicit choice retires the legacy weather-only Fahrenheit flag
        // (which otherwise still reads as Imperial).
        if let Some(weather) = root
            .pointer_mut("/plugins/settings/weather")
            .and_then(Value::as_object_mut)
        {
            weather.remove("fahrenheit");
        }
    }
    serde_json::from_value::<ShellConfig>(root).map_err(|e| {
        tf(
            "invalid value for {setting}: {error}",
            &[("setting", &tr(setting.label)), ("error", &e)],
        )
    })
}

/// Text settings that hold a `#rrggbb` color or nothing.
const HEX_COLOR_OR_EMPTY_PATHS: &[&str] = &["/calendar/my_events_color"];

/// Text settings holding a `#rrggbb` color (anything else would silently
/// fall back to black).
const HEX_COLOR_PATHS: &[&str] = &["/wallpaper/fill_color", "/dock/border_custom"];

/// The Material You scheme of wallpaper themes.
pub const WALLPAPER_SCHEME_PATH: &str = "/theme/source/variant";

/// Picking a wallpaper scheme while a designed theme is active switches to
/// colors from the wallpaper (remembering the theme, as the Themes page's
/// wallpaper card does); a preset has no scheme to change, so the choice
/// would otherwise be dropped silently.
fn use_wallpaper_colors(root: &mut Value) -> Result<(), String> {
    let kind = root
        .pointer("/theme/source/kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if kind != "preset" {
        return Ok(());
    }
    let Some(wallpaper) = root
        .pointer("/wallpaper/path")
        .filter(|p| p.is_string())
        .cloned()
    else {
        return Err(
            t("Pick a wallpaper first: wallpaper schemes take their colors from it").to_string(),
        );
    };
    let preset = root
        .pointer("/theme/source/preset")
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(theme) = root.pointer_mut("/theme").and_then(Value::as_object_mut) {
        theme.insert("last_preset".into(), preset);
        theme.insert("source".into(), serde_json::json!({ "kind": "wallpaper", "path": wallpaper, "variant": Value::Null, "seed": 0 }));
    }
    if let Some(w) = root
        .pointer_mut("/wallpaper")
        .and_then(Value::as_object_mut)
    {
        w.insert("match_colors".into(), Value::Bool(true));
    }
    Ok(())
}

/// Sliders produce `f64`s; a whole number becomes an integer so `u32`
/// fields accept it (float fields accept integers too).
pub fn integral(value: Value) -> Value {
    match value.as_f64() {
        Some(f) if value.is_f64() && f.fract() == 0.0 && f.abs() < 9.0e15 => Value::from(f as i64),
        _ => value,
    }
}

/// Converts a choice string to JSON (numbers / booleans stay typed).
pub fn choice_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::from(raw))
}

#[cfg(test)]
mod tests {
    /// A gallery marks what is drawn: Material's own design where none was
    /// picked, yours where one was.
    #[test]
    fn galleries_mark_the_design_in_use() {
        use mandara_config::desktop::{ButtonDesign, DesignLanguage};
        let button = by_path("/style/button_design").unwrap();
        let mut cfg = ShellConfig::default();
        assert_eq!(shown(&cfg, button), get(&cfg, button));
        assert_eq!(note(button, &cfg), None);
        cfg.style.language = DesignLanguage::Material;
        assert_eq!(shown(&cfg, button), serde_json::to_value(ButtonDesign::Expressive).unwrap());
        assert!(note(button, &cfg).is_some());
        cfg.style.button_design = ButtonDesign::Glass;
        assert_eq!(shown(&cfg, button), serde_json::to_value(ButtonDesign::Glass).unwrap());
        assert_eq!(note(button, &cfg), None);

        // Studio's own style goes by its own language.
        let studios = by_path("/studio/style/button_design").unwrap();
        assert_eq!(shown(&cfg, studios), get(&cfg, studios));
        cfg.studio = Some(Default::default());
        assert_eq!(shown(&cfg, studios), get(&cfg, studios));
        cfg.studio.as_mut().unwrap().style.language = DesignLanguage::Material;
        assert_eq!(shown(&cfg, studios), serde_json::to_value(ButtonDesign::Expressive).unwrap());
    }

    #[test]
    fn scroll_locks_only_what_it_cannot_do() {
        use super::{SCROLL_LACKS, SWAY_LACKS, scroll_locked};
        assert!(SCROLL_LACKS.iter().all(|path| scroll_locked(path, Some(true)).is_some() && SWAY_LACKS.contains(path)));
        assert!(scroll_locked("/compositor/look/blur", Some(false)).is_some());
        for known in [None, Some(true)] {
            assert_eq!(scroll_locked("/compositor/look/blur", known), None, "{known:?}");
        }
        for path in ["/compositor/look/rounding", "/compositor/look/shadows", "/compositor/look/animations", "/compositor/look/gaps_inner"] {
            assert_eq!(scroll_locked(path, Some(false)), None, "{path}");
        }
    }

    #[test]
    fn app_theme_rows_belong_to_app_templates_but_borders_stay_compositor() {
        use mandara_ui::plugins::app_templates::ID;
        for path in ["/integrations/ghostty", "/integrations/gtk4", "/integrations/kitty"] {
            assert_eq!(super::required_plugin(path), Some(ID), "{path}");
        }
        assert_eq!(super::required_plugin("/integrations/compositor_borders"), Some(mandara_ui::plugins::compositor::ID));
    }

    #[test]
    fn clock_formats_belong_to_date_time_but_shared_rows_stay() {
        use mandara_ui::plugins::date_time::ID;
        for path in ["/datetime/bar_time_format", "/datetime/leading_zero_12h"] {
            assert_eq!(super::required_plugin(path), Some(ID), "{path}");
        }
        // Every other date and calendar format waits for the plugin.
        for s in super::settings().iter().filter(|s| s.path.starts_with("/datetime/") && s.path != super::BAR_SHOW_DATE && !super::DESKTOP_CLOCKS.contains(&s.path)) {
            assert_eq!(super::required_plugin(s.path), Some(ID), "{}", s.path);
        }
        // The bar clock's seconds and date belong to the bar clock.
        for path in super::DESKTOP_CLOCKS.into_iter().chain(["/bar/show_seconds", super::BAR_SHOW_DATE, "/general/clock_24h", "/general/week_start", "/location/name", "/weather/enabled", "/calendar/enabled"]) {
            assert_eq!(super::required_plugin(path), None, "{path}");
        }
    }

    #[test]
    fn motion_rows_belong_to_the_motion_plugin_but_accessibility_stays() {
        use mandara_ui::plugins::motion::ID;
        for path in ["/motion/preset_desktop", "/motion/choreography/entrance", "/motion/surfaces/bar"] {
            assert_eq!(super::required_plugin(path), Some(ID), "{path}");
        }
        for path in super::MOTION_ACCESSIBILITY {
            assert_eq!(super::required_plugin(path), None, "{path}");
        }
        assert_eq!(super::required_plugin("/dock/motion/hover"), None, "the dock's own animations");
    }

    /// Areas that became plugins hide their own rows while off, and leave
    /// the rows of their neighbours on the same page alone.
    #[test]
    fn area_rows_belong_to_their_plugins_and_shared_rows_stay() {
        use mandara_ui::plugins::{default_apps, displays, input_devices};
        for (id, paths) in [
            (mandara_ui::osd::ID, &["/general/osd", "/general/osd_position", "/osd/hold_ms", "/osd/kinds/volume"][..]),
            (displays::ID, &["/displays/auto_profiles", "/displays/revert_seconds"]),
            (input_devices::ID, &["/compositor/input/keyboard/repeat_rate", "/compositor/input/touchpad/tap_to_click", "/compositor/input/focus_follows_mouse"]),
            (default_apps::ID, &["/apps/run_autostart"]),
            (mandara_ui::powerctl::hooks::ID, &["/hooks/enabled", "/hooks/timeout_s"]),
        ] {
            for path in paths {
                assert!(super::settings().iter().any(|s| s.path == *path), "{path} is a setting");
                assert_eq!(super::required_plugin(path), Some(id), "{path}");
            }
        }
        for path in ["/night_light/enabled", "/displays/surfaces/osd", "/apps/terminal", "/apps/file_manager", "/apps/browser", "/idle/enabled", "/general/offline"] {
            assert_eq!(super::required_plugin(path), None, "{path}");
        }
    }

    /// The brightness keys, DDC writes and software dimming work without the
    /// Displays plugin, so every setting they read stays shown and found by
    /// search while it is off.
    #[test]
    fn brightness_rows_stay_while_displays_is_off() {
        let rows: Vec<&str> = super::settings().iter().map(|s| s.path).filter(|p| super::BRIGHTNESS_KEYS.iter().any(|k| p.starts_with(k))).collect();
        for path in ["/displays/brightness/ddc", "/displays/brightness/sync_all", "/displays/brightness/min_percent", "/displays/soft_brightness/enabled"] {
            assert!(rows.contains(&path), "{path} is a setting");
        }
        for path in rows {
            assert_eq!(super::required_plugin(path), None, "{path}");
        }
    }

    #[test]
    fn compositor_rows_belong_to_the_compositor_plugin_but_input_stays() {
        use mandara_ui::plugins::compositor::ID;
        for path in [
            "/compositor/manage",
            "/compositor/look/rounding",
            "/compositor/hyprland/layout",
            "/compositor/niri/center_focused_column",
            "/integrations/compositor_borders",
        ] {
            assert_eq!(super::required_plugin(path), Some(ID), "{path}");
        }
        for path in ["/compositor/look/windows/style", "/compositor/mango_overview/style"] {
            assert_eq!(super::required_plugin(path), None, "{path}");
        }
        assert_eq!(super::required_plugin("/compositor/input/keyboard/repeat_rate"), Some(mandara_ui::plugins::input_devices::ID));
        assert_eq!(super::required_plugin("/compositor/mango_overview/gap"), Some(ID), "only the drop-in carries it");
        assert_eq!(super::required_plugin("/compositor/mango_overview/gap_inner"), Some(ID), "only the drop-in carries it");
        assert_eq!(
            super::required_plugin("/compositor/input/cursor/hide_on_touch"),
            Some(mandara_config::upgrade::CURSORS_ID)
        );
    }

    #[test]
    fn drop_in_settings_lock_while_mandara_writes_no_drop_in() {
        use super::compositor_locked;
        use mandara_config::compositor::Target;
        let on = mandara_config::ShellConfig::default();
        for path in ["/compositor/look/rounding", "/compositor/input/keyboard/repeat_rate", "/compositor/autostart"] {
            assert_eq!(compositor_locked(path, &on, Some(Target::Niri)), None, "{path}");
        }
        let mut manual = on.clone();
        manual.compositor.manage = false;
        assert!(compositor_locked("/compositor/look/rounding", &manual, Some(Target::Niri)).is_some());
        assert!(compositor_locked("/compositor/input/touchpad/tap_to_click", &manual, None).is_some());
        assert!(compositor_locked("/compositor/autostart", &manual, Some(Target::Mango)).is_some());
        assert_eq!(
            compositor_locked("/compositor/autostart", &manual, Some(Target::KWin)),
            None,
            "KWin's startup entry is written either way"
        );
        for path in ["/compositor/manage", "/compositor/doctor_notify", "/compositor/mango_overview/style", "/compositor/input/cursor/theme", "/compositor/input/cursor/size", "/bar/height"] {
            assert_eq!(compositor_locked(path, &manual, None), None, "{path}");
        }
        for path in ["/compositor/mango_overview/gap", "/compositor/mango_overview/gap_inner", "/compositor/mango_overview/gap_outer", "/compositor/mango_overview/unfocused_dim_opacity"]
            .into_iter()
            .chain(super::COMPOSITOR_CURSOR_OPTIONS)
        {
            assert!(compositor_locked(path, &manual, Some(Target::Mango)).is_some(), "{path} only reaches MangoWM through the drop-in");
        }
        let mut off = on.clone();
        off.plugins.disabled.push(mandara_ui::plugins::compositor::ID.into());
        assert!(compositor_locked("/compositor/input/keyboard/repeat_rate", &off, None).is_some());
        assert!(compositor_locked("/compositor/look/windows/style", &off, None).is_some(), "Motion's window animations lock, not hide");
    }

    use super::*;

    #[test]
    fn type_in_the_overview_is_only_offered_where_the_overview_is_reported() {
        use mandara_config::compositor::Target;
        assert_eq!(overview_typing_locked(Some(Target::Niri), true), None);
        assert_eq!(overview_typing_locked(Some(Target::Umbriel), true), None);
        assert!(overview_typing_locked(Some(Target::Hyprland), true).is_some());
        assert!(overview_typing_locked(None, true).is_some());
        // With the launcher off there is nothing for the typing to open.
        assert_eq!(overview_typing_locked(Some(Target::Niri), false), Some("Turn on the launcher first"));
        assert_ne!(overview_typing_locked(Some(Target::Hyprland), false), Some("Turn on the launcher first"));
    }

    #[test]
    fn preset_owned_lock_settings_explain_their_limits_and_leave_preview_available() {
        use mandara_config::desktop::{LockDesign, PasswordSymbols};
        let clock = by_path("/lock/clock_style").unwrap();
        let avatar = by_path("/lock/show_avatar").unwrap();
        let field_style = by_path("/lock/field_style").unwrap();
        let avatar_shape = by_path("/lock/avatar_shape").unwrap();
        let hold = by_path("/lock/password_shape_ms").unwrap();
        let preview = settings()
            .iter()
            .find(|setting| {
                setting.path == "/lock/clock_style"
                    && matches!(setting.control, Control::Command { .. })
            })
            .unwrap();
        for design in LockDesign::ALL {
            let mut cfg = ShellConfig::default();
            cfg.lock.design = design;
            assert_eq!(locked(clock, &cfg).is_some(), design != LockDesign::Mandara);
            assert_eq!(
                locked(avatar, &cfg).is_some(),
                design == LockDesign::Meridian
            );
            assert_eq!(
                locked(field_style, &cfg).is_some(),
                design == LockDesign::Meridian
            );
            assert_eq!(
                locked(avatar_shape, &cfg).is_some(),
                matches!(design, LockDesign::Meridian | LockDesign::MaterialYou)
            );
            assert!(locked(preview, &cfg).is_none());
        }
        let mut cfg = ShellConfig::default();
        cfg.lock.password_symbols = PasswordSymbols::ShapesToDots;
        assert!(locked(hold, &cfg).is_none());
        cfg.lock.password_symbols = PasswordSymbols::Dots;
        assert!(locked(hold, &cfg).is_some());
    }

    #[test]
    fn every_path_resolves_and_round_trips() {
        let cfg = ShellConfig::default();
        // A status or a button has no value to write back.
        for setting in settings().iter().filter(|s| s.control.has_value()) {
            let v = get(&cfg, setting);
            // Writing the current value back must always be valid.
            let back =
                set(&cfg, setting, v.clone()).unwrap_or_else(|e| panic!("{}: {e}", setting.path));
            assert_eq!(get(&back, setting), v, "{}", setting.path);
        }
    }

    #[test]
    fn writes_take_effect_and_invalid_values_are_rejected() {
        let cfg = ShellConfig::default();
        let all = settings();
        let height = all.iter().find(|s| s.path == "/bar/height").unwrap();
        let next = set(&cfg, height, Value::from(28.0)).unwrap();
        assert_eq!(next.bar().height, 28.0);
        let layout = all.iter().find(|s| s.path == "/bar/layout").unwrap();
        assert!(set(&cfg, layout, Value::from("sideways")).is_err());
        let lat = all
            .iter()
            .find(|s| s.path.ends_with("prayer-times/latitude"))
            .unwrap();
        let gaps = by_path("/compositor/look/gaps_inner").unwrap();
        let with_gaps = set(&cfg, gaps, Value::from(12.0)).unwrap();
        assert_eq!(with_gaps.compositor.look.gaps_inner, Some(12));
        let with_lat = set(&cfg, lat, Value::from(30.04)).unwrap();
        assert_eq!(
            with_lat.plugins.setting("prayer-times", "latitude", 0.0),
            30.04
        );
    }

    #[test]
    fn every_language_is_a_language_choice() {
        for lang in mandara_i18n::Lang::ALL {
            let value = serde_json::to_value(mandara_config::Locale::from_lang(lang)).unwrap();
            let entry = LOCALES
                .iter()
                .find(|(v, _)| Some(*v) == value.as_str())
                .unwrap_or_else(|| panic!("{lang:?} is missing from the language choices"));
            assert_eq!(
                entry.1,
                lang.native_name(),
                "{lang:?} is named in its own script"
            );
        }
        assert_eq!(
            LOCALES.len(),
            mandara_i18n::Lang::ALL.len() + 1,
            "every language plus System"
        );
    }

    #[test]
    fn every_language_is_a_plugin_language_choice() {
        for lang in mandara_i18n::Lang::ALL {
            let entry = PLUGIN_LANGUAGES
                .iter()
                .find(|(v, _)| *v == lang.code())
                .unwrap_or_else(|| panic!("{lang:?} is missing from the plugin language choices"));
            assert_eq!(
                entry.1,
                lang.native_name(),
                "{lang:?} is named in its own script"
            );
        }
        assert_eq!(
            PLUGIN_LANGUAGES.len(),
            mandara_i18n::Lang::ALL.len() + 1,
            "every language plus Follow Mandara"
        );
    }

    #[test]
    fn choices_are_valid_values() {
        let cfg = ShellConfig::default();
        for setting in settings() {
            if let Control::Choice(choices) = &setting.control {
                if setting.path.starts_with("/theme/source") {
                    continue; // only valid for wallpaper sources
                }
                for (raw, _) in choices.iter() {
                    assert!(
                        set(&cfg, setting, choice_value(raw)).is_ok(),
                        "{} = {raw}",
                        setting.path
                    );
                }
            }
        }
    }

    #[test]
    fn only_the_rows_of_the_chosen_reminders_can_be_changed() {
        let row = |key: &str| settings().iter().find(|s| s.path.strip_prefix("/plugins/settings/jannah/reminder") == Some(key)).unwrap();
        for (mode, open) in [("off", &[][..]), ("morning", &[]), ("spread", &["_count", "_start", "_end"]), ("times", &["_times"])] {
            let cfg = set(&ShellConfig::default(), row("s"), Value::from(mode)).unwrap();
            assert!(locked(row("s"), &cfg).is_none());
            for key in ["_count", "_start", "_end", "_times"] {
                assert_eq!(locked(row(key), &cfg).is_none(), open.contains(&key), "{mode} {key}");
            }
        }
    }

    #[test]
    fn the_older_morning_switch_shows_as_the_morning_reminder() {
        let reminders = settings().iter().find(|s| s.path == JANNAH_REMINDERS_PATH).unwrap();
        let mut cfg = ShellConfig::default();
        assert_eq!(get(&cfg, reminders), "off");
        cfg.plugins.settings.entry("jannah".into()).or_default().insert("morning_reminder".into(), true.into());
        assert_eq!(get(&cfg, reminders), "morning");
        // Choosing anything, Off included, wins over it.
        for mode in ["off", "spread", "times", "morning"] {
            let chosen = set(&cfg, reminders, Value::from(mode)).unwrap();
            assert_eq!(get(&chosen, reminders), mode);
            // A version from before `reminders` does as chosen too.
            assert_eq!(chosen.plugins.setting("jannah", "morning_reminder", false), mode == "morning");
        }
        // It is never written for whoever doesn't have it.
        let chosen = set(&ShellConfig::default(), reminders, Value::from("morning")).unwrap();
        assert!(!chosen.plugins.settings["jannah"].contains_key("morning_reminder"));
    }

    #[test]
    fn more_reminders_than_fit_are_said_so() {
        let count = by_path("/plugins/settings/jannah/reminder_count").unwrap();
        let mode = by_path("/plugins/settings/jannah/reminders").unwrap();
        let mut cfg = set(&ShellConfig::default(), mode, Value::from(jannah_reminders::SPREAD)).unwrap();
        cfg = set(&cfg, count, Value::from(100)).unwrap();
        assert_eq!(note(count, &cfg), None);
        cfg = set(&cfg, by_path("/plugins/settings/jannah/reminder_end").unwrap(), Value::from("09:00")).unwrap();
        assert_eq!(note(count, &cfg), Some(jannah_reminders::CROWDED));
        // Written by hand, with a capital and spaces.
        let mut by_hand = cfg.clone();
        by_hand.plugins.settings.get_mut("jannah").unwrap().insert("reminders".into(), " Spread ".into());
        assert_eq!(note(count, &by_hand), Some(jannah_reminders::CROWDED));
        assert_eq!(locked(count, &by_hand), None);
        // The count isn't in use: nothing to say about it.
        assert_eq!(note(count, &set(&cfg, mode, Value::from(jannah_reminders::TIMES)).unwrap()), None);
        cfg = set(&cfg, count, Value::from(61)).unwrap();
        assert_eq!(note(count, &cfg), None);
    }

    #[test]
    fn units_choice_retires_legacy_fahrenheit() {
        let mut cfg = ShellConfig::default();
        cfg.plugins
            .settings
            .entry("weather".into())
            .or_default()
            .insert("fahrenheit".into(), toml::Value::Boolean(true));
        assert_eq!(cfg.units(), mandara_config::Units::Imperial);
        let units = by_path("/general/units").unwrap();
        assert_eq!(get(&cfg, units), Value::from("metric"));
        let metric = set(&cfg, units, Value::from("metric")).unwrap();
        assert_eq!(metric.units(), mandara_config::Units::Metric);
        let imperial = set(&cfg, units, Value::from("imperial")).unwrap();
        assert_eq!(imperial.general.units, mandara_config::Units::Imperial);
        assert!(!settings().iter().any(|s| s.path.ends_with("fahrenheit")));
    }

    #[test]
    fn primed_json_matches_a_fresh_read() {
        let mut next = ShellConfig::default();
        next.bar_mut().height = 31.0;
        let primed = Arc::new(ShellConfig::default());
        prime(&primed);
        let height = by_path("/bar/height").unwrap();
        // A different config is never served the primed tree.
        assert_eq!(get(&next, height), Value::from(31.0));
        assert_eq!(get(&primed, height), get(&ShellConfig::default(), height));
    }

    #[test]
    fn every_section_but_home_sits_in_exactly_one_group() {
        for section in Section::ALL {
            let groups = NavGroup::ALL
                .iter()
                .filter(|g| g.sections().contains(&section))
                .count();
            assert_eq!(
                groups,
                usize::from(!matches!(section, Section::Home | Section::LockScreen)),
                "{:?} is in {groups} groups",
                section.title()
            );
        }
        assert_eq!(nav_order().count(), Section::ALL.len() - 1);
        for g in NavGroup::ALL {
            assert_eq!(NavGroup::parse(g.id()), Some(g));
        }
        assert_eq!(Section::Home.group(), None);
        assert_eq!(Section::Dock.group(), Some(NavGroup::Desktop));
    }

    #[test]
    fn search_matches_labels_and_sections() {
        let all = settings();
        assert!(all.iter().any(|s| s.matches("vivid")));
        assert!(all.iter().filter(|s| s.matches("prayer")).count() >= 4);
    }

    /// The cached index finds exactly what matching each setting finds, and
    /// a repeated query reuses its hits.
    #[test]
    fn search_index_agrees_with_matching_each_setting() {
        let all = settings();
        assert!(
            all.len() <= usize::from(u16::MAX),
            "search hits are u16 indices"
        );
        for q in ["vivid", "Prayer", "bar", "/theme/mode", "zzz-nothing"] {
            let naive: Vec<u16> = all
                .iter()
                .enumerate()
                .filter(|(_, s)| s.matches(q))
                .map(|(i, _)| u16::try_from(i).unwrap())
                .collect();
            assert_eq!(&*search(q), naive.as_slice(), "{q}");
        }
        assert!(Rc::ptr_eq(&search("vivid"), &search("vivid")));
    }
}

#[cfg(test)]
mod layout {
    /// Every one of the ~860 settings carries these bytes for the whole
    /// session: the rare JSON default stays boxed (an inline `Value` would
    /// add 64 bytes to each).
    #[test]
    fn a_setting_stays_compact() {
        assert!(
            std::mem::size_of::<super::Setting>() <= 136,
            "{}",
            std::mem::size_of::<super::Setting>()
        );
        assert_eq!(std::mem::size_of::<super::Section>(), 1);
    }
}

#[cfg(test)]
mod plugin_numbers {
    use mandara_plugins::settings_scope::{self, NumberRule};
    use serde_json::Value;

    /// Every number a plugin's `settings:` permission can reach has the
    /// range Studio offers for it (so a plugin can never set what Studio
    /// couldn't), and the default sits inside it.
    #[test]
    fn every_number_plugins_can_reach_has_studios_range() {
        let mut leaves = Vec::new();
        walk(&serde_json::to_value(mandara_config::ShellConfig::default()).unwrap(), String::new(), &mut leaves);
        let mut missing = Vec::new();
        let mut reachable = 0;
        for (pointer, n) in leaves {
            if settings_scope::unreachable(&pointer).is_some() {
                continue;
            }
            reachable += 1;
            let path = settings_scope::registry_path(&pointer);
            match super::number_range(&path) {
                Some(NumberRule::Range(min, max)) => assert!((min - 1e-6..=max + 1e-6).contains(&n), "{pointer} = {n} is outside {min}..={max}"),
                Some(NumberRule::OneOf(values)) => assert!(values.contains(&n), "{pointer} = {n} isn't one of {values:?}"),
                None => missing.push(pointer),
            }
        }
        assert!(reachable > 100, "the walk reaches the allowed numbers ({reachable})");
        assert!(missing.is_empty(), "numbers plugins can reach without a Studio range: {missing:#?}");
        let height = super::settings().iter().find(|s| s.path == "/bar/height").and_then(|s| match s.control { super::Control::Slider { min, max, .. } => Some(NumberRule::Range(min, max)), _ => None });
        assert_eq!(super::number_range("/bar/height"), height.as_ref());
        assert_eq!(super::number_range("/typography/weight"), Some(&NumberRule::OneOf([300.0, 400.0, 500.0, 600.0].into())));
        // Through the shell's own check: out of range is refused, inside lands.
        let mut cfg = mandara_config::ShellConfig::default();
        assert!(settings_scope::write_with(&mut cfg, "/bar/height", serde_json::json!(10_000.0), &super::number_range).is_err());
        assert!(settings_scope::write_with(&mut cfg, "/notifications/opacity", serde_json::json!(0.0), &super::number_range).is_err(), "notifications stay visible");
        settings_scope::write_with(&mut cfg, "/notifications/opacity", serde_json::json!(0.5), &super::number_range).unwrap();
    }

    fn walk(value: &Value, at: String, out: &mut Vec<(String, f64)>) {
        match value {
            Value::Object(map) => map.iter().for_each(|(k, v)| walk(v, format!("{at}/{k}"), out)),
            Value::Array(list) => list.iter().enumerate().for_each(|(i, v)| walk(v, format!("{at}/{i}"), out)),
            Value::Number(n) => out.push((at, n.as_f64().unwrap_or(f64::NAN))),
            _ => {}
        }
    }
}
