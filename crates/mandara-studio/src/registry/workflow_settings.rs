//! Registry entries for the launcher's providers, ranking, look and
//! launching; the Dock; the Window switcher and Screen time; clipboard
//! history and the screenshot / recording tools (W4). The bespoke parts
//! (app names and icons, per-app time limits, the dock preview) live in
//! `app/{launcher,dock,switcher}_page.rs`.

use mandara_i18n::tk;
use serde_json::Value;

use mandara_config::dock::ranges as dock_ranges;
use mandara_config::workflow::defaults as launcher;

/// Debounce slider resolution, in milliseconds.
const AGENT_DEBOUNCE_STEP_MS: f64 = 10.0;
/// Step of the launcher size sliders, px.
const LAUNCHER_SIZE_STEP_PX: f64 = 10.0;
/// Step of the grid icon size slider, px.
const GRID_ICON_STEP_PX: f64 = 4.0;
/// Step of the Beacon bar's height-on-screen slider (share of the screen).
const BEACON_TOP_STEP: f64 = 0.01;

use super::{Control, Section, Setting, s, sd, span};

/// Group names (the bespoke pages pick rows by them).
pub const FILE_SEARCH: &str = tk("Files");
pub const PROVIDERS: &str = tk("Search providers");
pub const RANKING: &str = tk("Ranking");
pub const LOOK: &str = tk("Size & placement");
/// The launcher button (its icon).
pub const BUTTON: &str = tk("Button");
pub const LAUNCHING: &str = tk("Starting apps");
pub const APPS: &str = tk("Pinned & hidden apps");
pub const RESULTS: &str = tk("Results");
/// The Grid layout's own rows.
pub const GRID: &str = tk("Grid");
/// Turning the launcher on, dimming and the keyboard.
pub const GENERAL: &str = tk("General");
pub const DOCK_PLACEMENT: &str = tk("Placement");
pub const DOCK_SIZE: &str = tk("Size & spacing");
pub const DOCK_MAGNIFICATION: &str = tk("Magnification");
pub const DOCK_HIDE: &str = tk("Auto-hide");
pub const DOCK_LAUNCHING: &str = tk("Launching");
pub const DOCK_NAMES: &str = tk("Names on hover");
pub const DOCK_APPS: &str = tk("Apps");
pub const DOCK_STACKS: &str = tk("Stacks & Trash");
pub const DOCK_APPLICATIONS: &str = tk("Applications folder");
pub const DOCK_MATERIAL: &str = tk("Dock material");
pub const DOCK_BORDER: &str = tk("Border & shadow");
pub const DOCK_GRAIN: &str = tk("Grain");
pub const DOCK_ICONS: &str = tk("Icons");
pub const SWITCHER: &str = tk("Window switcher");
pub const SWITCHER_LOOK: &str = tk("Appearance");
pub const SWITCHER_LIST: &str = tk("Which windows");
pub const SCREEN_TIME: &str = tk("Screen time");
pub const CLIPBOARD: &str = tk("Clipboard");
pub const SCREENSHOT: &str = tk("Screenshot");

/// Launcher placements (Studio → Launcher draws them as a screen diagram).
pub const POSITIONS: &[(&str, &str)] = &[
    ("top-left", tk("Top left")),
    ("top-center", tk("Top middle")),
    ("top-right", tk("Top right")),
    ("center", tk("Center of the screen")),
    ("bottom-left", tk("Bottom left")),
    ("bottom-center", tk("Bottom middle")),
    ("bottom-right", tk("Bottom right")),
];
const SEARCH_POSITIONS: &[(&str, &str)] = &[("auto", tk("Next to the edge")), ("top", tk("Top")), ("bottom", tk("Bottom"))];
pub const LAYOUTS: &[(&str, &str)] = &[("list", tk("List")), ("grid", tk("Grid"))];
const GRID_PAGES: &[(&str, &str)] = &[("all", tk("All")), ("pinned", tk("Pinned"))];
const STYLES_LAUNCHER: &[(&str, &str)] = &[("classic", tk("Classic")), ("beacon", tk("Beacon (centred search bar)"))];
const RUNNING_APPS: &[(&str, &str)] = &[("focus", tk("Focus running window")), ("launch", tk("Always launch"))];
/// The Beacon style's own rows.
pub const BEACON: &str = tk("Beacon search bar");
const DOCK_POSITIONS: &[(&str, &str)] = &[("bottom", tk("Bottom")), ("left", tk("Left")), ("right", tk("Right"))];
const ALIGNMENTS: &[(&str, &str)] = &[("start", tk("Start")), ("center", tk("Center")), ("end", tk("End"))];
const INDICATORS: &[(&str, &str)] = &[("dot", tk("One dot")), ("dots", tk("A dot per window")), ("bar", tk("Bar")), ("glow", tk("Glow")), ("none", tk("None"))];
/// The dock's material, separators and name labels, in their enums' order.
const DOCK_MATERIALS: &[(&str, &str)] = &[("classic", tk("Classic glass")), ("liquid", tk("Liquid glass"))];
const SEPARATOR_STYLES: &[(&str, &str)] = &[("line", tk("Hairline")), ("space", tk("Space only"))];
const BORDER_COLORS: &[(&str, &str)] = &[("accent", tk("Accent")), ("neutral", tk("Neutral")), ("custom", tk("Custom"))];
const TOOLTIP_STYLES: &[(&str, &str)] = &[("pill", tk("Pill")), ("material", tk("Dock material"))];
const SPRING_FEELS: &[(&str, &str)] = &[("crisp", tk("Crisp")), ("fluid", tk("Fluid")), ("taut", tk("Taut")), ("off", tk("Off"))];
const CLICK_BEHAVIORS: &[(&str, &str)] = &[("focus-cycle", tk("Focus / cycle windows")), ("minimize-restore", tk("Minimize / restore"))];
const MIDDLE_CLICKS: &[(&str, &str)] = &[("new-window", tk("New window")), ("close-window", tk("Close window"))];
/// The taskbar's choices (`[plugins.settings.taskbar]`), in their enums' order.
pub const TASKBAR: &str = tk("Taskbar");
const TASKBAR_MATERIALS: &[(&str, &str)] = &[("none", tk("None")), ("classic", tk("Classic glass")), ("liquid", tk("Liquid glass"))];
const TASKBAR_INDICATORS: &[(&str, &str)] = &[("line", tk("Line")), ("dot", tk("One dot")), ("dots", tk("A dot per window")), ("glow", tk("Glow")), ("none", tk("None"))];
const TASKBAR_FOCUS: &[(&str, &str)] = &[("tint", tk("Tint")), ("raised", tk("Raised")), ("accent", tk("Accent")), ("none", tk("None"))];
const TASKBAR_LABELS: &[(&str, &str)] = &[("none", tk("Icons only")), ("focused", tk("Focused app")), ("running", tk("Running apps"))];

const TASKBAR_PREVIEWS: &[(&str, &str)] = &[("off", tk("Off")), ("click", tk("On right click")), ("hover", tk("On hover and right click"))];
const PREVIEW_SCROLLS: &[(&str, &str)] = &[("vertical", tk("A list, up and down")), ("horizontal", tk("A row, sideways"))];

/// Why a launcher, dock or taskbar setting doesn't apply under `cfg` right now.
pub(super) fn locked(path: &str, cfg: &mandara_config::ShellConfig) -> Option<&'static str> {
    let d = &cfg.dock;
    let files = &cfg.launcher;
    match path {
        "/launcher/file_engine/enabled" | "/launcher/file_engine/start" if !files.providers.files.enabled => Some(tk("Turn on Files first")),
        "/launcher/file_engine/start" if !files.file_engine.enabled => Some(tk("Turn on Files from skwird first")),
        "/launcher/look/grid_page" if !files.look.grid_categories => Some(tk("Turn on Category chips first")),
        "/dock/gloss" | "/dock/refraction" if d.material != mandara_config::dock::DockMaterial::Liquid => Some(tk("For Liquid glass")),
        "/dock/grain/amount" | "/dock/grain/scale" | "/dock/grain/contrast" | "/dock/grain/tint" if d.grain.style == mandara_config::grain::GrainStyle::None => Some(tk("Pick a grain style first")),
        "/dock/border_color" | "/dock/border_custom" | "/dock/border_opacity" if d.border_width <= 0.0 => Some(tk("Set a border width first")),
        "/dock/border_custom" if d.border_color != mandara_config::dock::DockBorderColor::Custom => Some(tk("Pick Custom as the border color first")),
        "/dock/separator_style" if !d.separator => Some(tk("Turn on Separators first")),
        "/dock/hover_lift" if d.motion.hover != mandara_config::dock::HoverMotion::Lift => Some(tk("For the Lift hover (Motion → Dock)")),
        "/dock/tooltip_style" | "/dock/tooltip_delay_ms" if !d.tooltips => Some(tk("Turn on Show names on hover first")),
        "/dock/preview_width" | "/dock/preview_count" if !d.window_previews => Some(tk("Turn on window previews first")),
        "/dock/magnify" | "/dock/magnify_spread" if !d.magnification => Some(tk("Turn on Magnification first")),
        "/dock/share_bar_edge" => match cfg.dock_inline_blocker(None) {
            Some(mandara_config::DockInlineBlocker::DockNotBottom) => Some(tk("Place the dock on the bottom edge first")),
            Some(mandara_config::DockInlineBlocker::NoBottomFloatingPillsBar) => Some(tk("Needs a bar with glass pills at the bottom")),
            Some(mandara_config::DockInlineBlocker::BarJoined) => Some(tk("Joined regular sidebars hang from the bar as one frame")),
            Some(mandara_config::DockInlineBlocker::AnotherBottomBar) => Some(tk("Keep only one bar at the bottom first")),
            Some(mandara_config::DockInlineBlocker::BarAutoHides) => Some(tk("Turn off auto-hide on the bottom bar first")),
            Some(mandara_config::DockInlineBlocker::CenterNotEmpty) => Some(tk("Clear the bottom bar's center zone first")),
            None => None,
        },
        path if path.starts_with("/plugins/settings/taskbar/") => {
            use mandara_config::taskbar::{TaskbarLabels, TaskbarMaterial, TaskbarPreviews, TaskbarSettings};
            let t = TaskbarSettings::from_plugins(&cfg.plugins);
            match path.rsplit('/').next().unwrap_or_default() {
                "grain" | "grain_amount" if t.material == TaskbarMaterial::None => Some(tk("Needs a tray material")),
                "grain_amount" if t.grain == mandara_config::grain::GrainStyle::None => Some(tk("Pick a grain style first")),
                "label_width" if t.labels == TaskbarLabels::None => Some(tk("Turn on names first")),
                "preview_count" | "preview_scroll" | "preview_width" if t.previews == TaskbarPreviews::Off => Some(tk("Turn on window previews first")),
                _ => None,
            }
        }
        _ => None,
    }
}
const HIDING: &[(&str, &str)] = &[("never", tk("Off")), ("always", tk("On")), ("smart", tk("When a window overlaps"))];
/// Stack layouts and orders (Studio → Dock → Folders).
pub const STACK_VIEWS: &[(&str, &str)] = &[("auto", tk("Automatic")), ("fan", tk("Fan")), ("grid", tk("Grid")), ("list", tk("List"))];
pub const STACK_SORTS: &[(&str, &str)] = &[("date-added", tk("Date added")), ("date-modified", tk("Date modified")), ("name", tk("Name")), ("kind", tk("Kind"))];
pub const STACK_DISPLAYS: &[(&str, &str)] = &[("stack", tk("Stack")), ("folder", tk("Folder"))];
/// The Applications folder's layouts and orders (Studio → Dock).
const APPS_VIEWS: &[(&str, &str)] = &[("grid", tk("Grid")), ("list", tk("List"))];
const APPS_ORDERS: &[(&str, &str)] = &[("name", tk("A–Z")), ("most-used", tk("Most used")), ("categories", tk("Categories"))];
const STYLES: &[(&str, &str)] = &[("carousel", tk("Live previews")), ("compact", tk("Icons only"))];
const CLICKS: &[(&str, &str)] = &[("copy", tk("Copy (right-click pastes)")), ("paste", tk("Paste (right-click copies)"))];
const FORMATS: &[(&str, &str)] = &[("png", "PNG"), ("jpeg", "JPEG"), ("webp", tk("WebP (lossless)"))];
const SCREENSHOT_ESCAPE: &[(&str, &str)] = &[("close", tk("Close")), ("toolbar", tk("Keep toolbar"))];

/// Declare workflow controls and their bounded configuration paths for Studio.
pub fn entries() -> Vec<Setting> {
    use Control::*;
    use Section::*;
    let slider = |min: f64, max: f64, step: f64, unit: &'static str| Slider { min, max, step, unit };
    // Launcher sizes: their config bounds, in 10 px steps.
    let px_range = |(min, max): (f32, f32)| slider(f64::from(min), f64::from(max), LAUNCHER_SIZE_STEP_PX, " px");
    let shot = |path: &'static str, label: &'static str, help: &'static str, control: Control, default: Value| sd(Plugins, SCREENSHOT, path, label, help, control, default);
    let bar = |path: &'static str, label: &'static str, help: &'static str, control: Control, default: Value| sd(Plugins, TASKBAR, path, label, help, control, default);
    use mandara_config::taskbar::ranges as taskbar_ranges;
    vec![
        s(AiShellAgent, GENERAL, "/launcher/agent/enabled", tk("Enable natural language shell control"), tk("Type ! in the launcher to preview local shell commands"), Toggle),
        s(AiShellAgent, GENERAL, "/launcher/agent/engine", tk("Command compiler"), tk("FunctionGemma for a single action; Qwen for multilingual and compound requests"), Choice(&[("function-gemma", "FunctionGemma 270M"), ("qwen", "Qwen3 0.6B")])),
        s(AiShellAgent, GENERAL, "/launcher/agent/debounce_ms", tk("Typing delay"), tk("Wait briefly after typing before starting local inference"), slider(mandara_config::agent::DEBOUNCE_RANGE_MS.0 as f64, mandara_config::agent::DEBOUNCE_RANGE_MS.1 as f64, AGENT_DEBOUNCE_STEP_MS, " ms")),
        // Launcher: providers.
        s(Launcher, PROVIDERS, "/launcher/providers/emoji/enabled", tk("Emoji"), tk("Find emoji by English or Arabic name; Enter copies"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/emoji/prefix", tk("Emoji prefix"), tk("Typed first to search only emoji"), Text { placeholder: ":" }),
        s(Launcher, PROVIDERS, "/launcher/providers/emoji/global", tk("Emoji in plain searches"), tk("Mix matching emoji into every search"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/windows/enabled", tk("Open windows"), tk("Find a window by title or app; Enter focuses it"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/windows/prefix", tk("Windows prefix"), tk("Typed first to search only open windows"), Text { placeholder: "@" }),
        s(Launcher, PROVIDERS, "/launcher/providers/windows/global", tk("Windows in plain searches"), tk("Mix matching windows into every search"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/clipboard/enabled", tk("Clipboard history"), tk("Search what you copied; Enter copies it again"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/clipboard/prefix", tk("Clipboard prefix"), tk("Typed first to search only the clipboard history"), Text { placeholder: "#" }),
        s(Launcher, PROVIDERS, "/launcher/providers/clipboard/global", tk("Clipboard in plain searches"), tk("Mix matching copies into every search"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/wallpapers/enabled", tk("Wallpapers"), tk("Images in your wallpaper folder; Enter sets one"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/wallpapers/prefix", tk("Wallpapers prefix"), tk("Typed first to search only wallpapers"), Text { placeholder: "*" }),
        s(Launcher, PROVIDERS, "/launcher/providers/wallpapers/global", tk("Wallpapers in plain searches"), tk("Mix matching wallpapers into every search"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/files/enabled", tk("Files"), tk("Recent files, then names in Documents, Downloads, Pictures… (indexed in memory)"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/files/prefix", tk("Files prefix"), tk("Typed first to search only files; ~/ paths match whole paths"), Text { placeholder: "~" }),
        s(Launcher, PROVIDERS, "/launcher/providers/files/global", tk("Files in plain searches"), tk("Mix matching files into every search"), Toggle),
        s(Launcher, FILE_SEARCH, "/launcher/file_engine/enabled", tk("Files from skwird"), tk("When the skwird file index runs, the best matching names in your whole home join the file results. Hidden folders and node_modules stay out"), Toggle),
        s(Launcher, FILE_SEARCH, "/launcher/file_engine/start", tk("Start skwird when the launcher opens"), tk("Starts skwird if it is installed and not running. Where its socket is enabled, it starts on its own anyway"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/actions/enabled", tk("Actions & settings"), tk("Themes, session actions, plugins, Studio pages, commands and workflows"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/actions/prefix", tk("Actions prefix"), tk("Typed first to list only actions and commands"), Text { placeholder: ">" }),
        s(Launcher, PROVIDERS, "/launcher/providers/actions/global", tk("Actions in plain searches"), tk("Off: plain searches list apps (and the providers above) only"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/universe/enabled", tk("GPUI Universe"), tk("Find GPUI projects by name; Enter opens the project link"), Toggle),
        s(Launcher, PROVIDERS, "/launcher/providers/universe/prefix", tk("GPUI Universe prefix"), tk("Typed first to search only GPUI projects"), Text { placeholder: "&" }),
        s(Launcher, PROVIDERS, "/launcher/providers/universe/global", tk("GPUI Universe in plain searches"), tk("Mix matching GPUI projects into every search"), Toggle),
        // Launcher: ranking.
        s(Launcher, RANKING, "/launcher/app_synonyms", tk("Find apps by everyday words"), tk("Files, File manager and Folders find skwir, and Music, Music player and Songs find Playhead, in English and in Mandara's language. Off: apps match only their own names and keywords"), Toggle),
        s(Launcher, RANKING, "/launcher/usage/track", tk("Remember what you open"), tk("Counted on this computer only (~/.local/state/mandara)"), Toggle),
        s(Launcher, RANKING, "/launcher/usage/sort", tk("Rank by use"), tk("Frequently and recently used results come first"), Toggle),
        s(Launcher, RANKING, "/launcher/usage/half_life_days", tk("Usage fades after"), tk("A launch counts half as much after this many days"), slider(1.0, 90.0, 1.0, " d")),
        s(Launcher, RANKING, "/launcher/usage/recent_count", tk("Recent apps"), tk("Recently used apps listed under the pinned ones before you type"), slider(0.0, 12.0, 1.0, "")),
        s(Launcher, RANKING, "/launcher/usage/reset", tk("Forget usage"), tk("Start ranking from scratch"), Command { button: tk("Reset"), args: &["launcher", "usage", "reset"] }),
        // Launcher: look.
        s(Launcher, LOOK, "/launcher/look/position", tk("Placement"), tk("Float in the middle of the screen, or attach to the top or bottom edge (the bar's, when it's there) at the left, middle or right"), Choice(POSITIONS)),
        s(Launcher, LOOK, "/launcher/look/align_to_button", tk("Align to the launcher button"), tk("Attached at the bar's edge, in the zone holding the bar's launcher button: grow out of the button"), Toggle),
        s(Launcher, LOOK, "/launcher/look/search_position", tk("Search field"), tk("Above or below the results"), Choice(SEARCH_POSITIONS)),
        s(Launcher, LOOK, "/launcher/look/width", tk("Width when attached"), tk("Launcher width at a screen edge"), px_range(launcher::LAUNCHER_WIDTH_RANGE_PX)),
        s(Launcher, LOOK, "/launcher/look/height", tk("Height when attached"), tk("Tallest it grows; fewer rows show when this is low"), px_range(launcher::LAUNCHER_HEIGHT_RANGE_PX)),
        s(Launcher, LOOK, "/launcher/look/center_width", tk("Width in the center"), tk("Size of the floating card in the middle of the screen"), px_range(launcher::LAUNCHER_CENTER_WIDTH_RANGE_PX)),
        s(Launcher, LOOK, "/launcher/look/center_height", tk("Height in the center"), tk("Tallest the floating card grows"), px_range(launcher::LAUNCHER_HEIGHT_RANGE_PX)),
        s(Launcher, RESULTS, "/launcher/look/style", tk("Style"), tk("Classic: one surface with the search field and results. Beacon: a centred search bar with results under it once you type"), Choice(STYLES_LAUNCHER)),
        s(Launcher, RESULTS, "/launcher/look/layout", tk("Layout"), tk("Grid shows app icons while browsing and while you type plain words; prefixed searches stay a list"), Choice(LAYOUTS)),
        s(Launcher, RESULTS, "/launcher/max_results", tk("Visible results"), tk("Rows shown before the list scrolls"), slider(3.0, 12.0, 1.0, "")),
        s(Launcher, RESULTS, "/appearance/launcher_icons", tk("App icons"), tk("How app icons are drawn"), Choice(super::ICON_STYLES)),
        s(Launcher, RESULTS, "/appearance/app_icon_shape", tk("App icon shape"), tk("Every app icon in the launcher sits on one shape, so they read as a set; Theme's own keeps each icon as drawn. The dock draws freestanding icons."), Choice(super::APP_ICON_SHAPES)),
        s(Launcher, GRID, "/launcher/look/grid_columns", tk("Most grid columns"), tk("App tiles per row; fewer fit a narrower launcher"), slider(3.0, 10.0, 1.0, "")),
        s(Launcher, GRID, "/launcher/look/grid_icon_size", tk("Grid icon size"), tk("Size of the app icons in the grid"), slider(f64::from(launcher::LAUNCHER_GRID_ICON_RANGE_PX.0), f64::from(launcher::LAUNCHER_GRID_ICON_RANGE_PX.1), GRID_ICON_STEP_PX, " px")),
        s(Launcher, GRID, "/launcher/look/grid_categories", tk("Category chips"), tk("All, Pinned and app categories above the grid (Tab switches)"), Toggle),
        s(Launcher, GRID, "/launcher/look/grid_page", tk("First page"), tk("What the grid shows when it opens. Typing searches every app."), Choice(GRID_PAGES)),
        s(Launcher, RESULTS, "/launcher/look/group_results", tk("Group results"), tk("A top hit, then results under headings by kind: Applications, Actions & settings, Files…"), Toggle),
        s(Launcher, RESULTS, "/launcher/look/hints", tk("Keyboard hints"), tk("A strip of key hints under the results"), Toggle),
        s(Launcher, RESULTS, "/launcher/look/compact", tk("Compact rows"), tk("One line per result"), Toggle),
        s(Launcher, BEACON, "/launcher/look/beacon_width", tk("Search bar width"), tk("Width of the Beacon search bar (its mode buttons sit beside it)"), px_range(launcher::LAUNCHER_BEACON_WIDTH_RANGE_PX)),
        s(Launcher, BEACON, "/launcher/look/beacon_top", tk("Height on the screen"), tk("Where the Beacon bar sits, as a share of the screen height from the top"), slider(f64::from(launcher::LAUNCHER_BEACON_TOP_RANGE.0), f64::from(launcher::LAUNCHER_BEACON_TOP_RANGE.1), BEACON_TOP_STEP, "")),
        s(Launcher, GENERAL, "/launcher/look/dim", tk("Dim the screen"), tk("Darken everything behind the launcher (a bar it hangs from stays bright)"), slider(0.0, 0.7, 0.05, "")),
        s(Launcher, GENERAL, "/launcher/look/ignore_mouse", tk("Keyboard only"), tk("Hovering never moves the selection"), Toggle),
        s(Launcher, GENERAL, "/launcher/look/remember_query", tk("Remember the last search"), tk("Reopen with what you typed last (selected, so typing replaces it)"), Toggle),
        s(Launcher, GENERAL, "/launcher/look/type_in_overview", tk("Type in the overview"), tk("Typing while the compositor's overview is open (Niri, Umbriel) opens the launcher with what you typed; the arrow keys still move through the overview"), Toggle),
        s(Launcher, RESULTS, "/launcher/look/app_actions", tk("App actions"), tk("List desktop actions such as New Private Window"), Toggle),
        s(Launcher, RESULTS, "/launcher/look/origin_badges", tk("Packaging badges"), tk("Mark Flatpak, Snap, AppImage and your own apps"), Toggle),
        // Launcher: starting apps.
        s(Launcher, LAUNCHING, "/launcher/launch/wrapper", tk("Launch prefix"), tk("Put before every app's command, e.g. uwsm app -- or app2unit --"), Text { placeholder: "uwsm app --" }),
        s(Launcher, LAUNCHING, "/launcher/launch/systemd_scope", tk("Own systemd scope per app"), tk("Each app runs in app-mandara-<app>.scope: tracked resources, survives shell restarts"), Toggle),
        s(Launcher, LAUNCHING, "/launcher/launch/terminal", tk("Terminal"), tk("For terminal apps; empty uses your preferred terminal (Applications), then $TERMINAL, then the first installed one"), Text { placeholder: "ghostty -e" }),
        s(Launcher, LAUNCHING, "/launcher/launch/auto_paste", tk("Paste after copying"), tk("Emoji, calculator results and clipboard entries are pasted at once"), Toggle),
        s(Launcher, LAUNCHING, "/launcher/launch/running_apps", tk("Already-open apps"), tk("Focus the running window, or always start another instance. Shift+Enter or Ctrl+Enter always launches; desktop actions always launch"), Choice(RUNNING_APPS)),
        s(Launcher, APPS, "/launcher/pinned", tk("Pinned apps"), tk("Desktop ids listed first, in this order (Ctrl+P in the launcher pins too)"), List { placeholder: "org.gnome.Nautilus, firefox" }),
        s(Launcher, APPS, "/launcher/hidden", tk("Hidden apps"), tk("Desktop ids never listed"), List { placeholder: "org.gnome.Tour" }),
        // Dock (Studio → Dock lays these out by group, with the pinned
        // apps and stacks editors in between).
        s(Dock, DOCK_PLACEMENT, "/dock/position", tk("Position on screen"), tk("Screen edge the dock sits on (a regular sidebar's edge is taken: the dock moves to the bottom there)"), Choice(DOCK_POSITIONS)),
        s(Dock, DOCK_PLACEMENT, "/dock/alignment", tk("Alignment"), tk("Where along the edge"), Choice(ALIGNMENTS)),
        s(Dock, DOCK_PLACEMENT, "/dock/share_bar_edge", tk("Share the edge with the bar"), tk("Sits between the glass pills of the bar at the bottom. The icons shrink to fit; where there is too little room, the dock goes above the bar"), Toggle),
        s(Dock, DOCK_SIZE, "/dock/icon_size", tk("Size"), tk("Resting icon size (56 px by default)"), span(dock_ranges::ICON_SIZE, " px")),
        s(Dock, DOCK_SIZE, "/dock/padding", tk("Padding"), tk("Room around the icons"), span(dock_ranges::PADDING, " px")),
        s(Dock, DOCK_SIZE, "/dock/spacing", tk("Icon spacing"), tk("Gap between icons"), span(dock_ranges::SPACING, " px")),
        s(Dock, DOCK_SIZE, "/dock/margin", tk("Distance from the edge"), tk("Gap between the dock and the screen edge"), span(dock_ranges::MARGIN, " px")),
        s(Dock, DOCK_MAGNIFICATION, "/dock/magnification", tk("Magnification"), tk("Icons swell as the pointer passes (spring-animated)"), Toggle),
        s(Dock, DOCK_MAGNIFICATION, "/dock/magnify", tk("Magnified size"), tk("Peak size of the icon under the pointer"), span(dock_ranges::MAGNIFY, "×")),
        s(Dock, DOCK_MAGNIFICATION, "/dock/magnify_spread", tk("Magnification spread"), tk("How many neighbours grow along"), span(dock_ranges::MAGNIFY_SPREAD, "")),
        s(Dock, DOCK_MAGNIFICATION, "/dock/spring_feel", tk("Spring feel"), tk("How snappy magnification, press and bounce feel (Crisp is the default)"), Choice(SPRING_FEELS)),
        s(Dock, DOCK_MAGNIFICATION, "/dock/hover_lift", tk("Hover lift"), tk("How far the icon under the pointer rises with the Lift hover"), span(dock_ranges::HOVER_LIFT, " px")),
        s(Dock, DOCK_HIDE, "/dock/auto_hide", tk("Automatically hide and show the Dock"), tk("Hidden docks come back when the pointer touches their screen edge"), Choice(HIDING)),
        s(Dock, DOCK_HIDE, "/dock/show_delay_ms", tk("Reveal delay"), tk("Pointer rest on the edge before a hidden dock shows"), span(dock_ranges::SHOW_DELAY_MS, " ms")),
        s(Dock, DOCK_HIDE, "/dock/hide_delay_ms", tk("Hide delay"), tk("Grace period after the pointer leaves"), span(dock_ranges::HIDE_DELAY_MS, " ms")),
        s(Dock, DOCK_HIDE, "/dock/hide_speed", tk("Hide and show speed"), tk("How fast the dock slides in and out"), span(dock_ranges::HIDE_SPEED, "×")),
        s(Dock, DOCK_HIDE, "/dock/reserve_space", tk("Keep windows clear of the dock"), tk("Windows tile around a dock that never hides"), Toggle),
        s(Dock, DOCK_HIDE, "/dock/overlay", tk("Above fullscreen windows"), tk("Put the dock on the overlay layer"), Toggle),
        s(Dock, DOCK_LAUNCHING, "/dock/click_behavior", tk("Click a running app"), tk("Focus and cycle its windows, or minimize and restore"), Choice(CLICK_BEHAVIORS)),
        s(Dock, DOCK_LAUNCHING, "/dock/middle_click", tk("Middle click"), tk("On a running app: open another window, or close the one in front"), Choice(MIDDLE_CLICKS)),
        s(Dock, DOCK_LAUNCHING, "/dock/minimize_to_app", tk("Minimize windows into application icon"), tk("Off: each minimized window gets its own icon on the right side"), Toggle),
        s(Dock, DOCK_LAUNCHING, "/dock/bounce_on_launch", tk("Animate opening applications"), tk("Icons animate until the app's first window appears; pick the style on the Motion page"), Toggle),
        s(Dock, DOCK_LAUNCHING, "/dock/bounce_on_attention", tk("Bounce for attention"), tk("Apps with an urgent window or a critical notification animate; pick the style on the Motion page"), Toggle),
        s(Dock, DOCK_LAUNCHING, "/dock/bounce_only_music", tk("Bounce only while music plays"), "", Toggle),
        s(Dock, DOCK_NAMES, "/dock/tooltips", tk("Show names on hover"), tk("A label above the icon under the pointer"), Toggle),
        s(Dock, DOCK_NAMES, "/dock/tooltip_style", tk("Name label"), tk("A small pill, or the dock's own glass and grain"), Choice(TOOLTIP_STYLES)),
        s(Dock, DOCK_NAMES, "/dock/tooltip_delay_ms", tk("Name delay"), tk("How long the pointer rests on an icon before its name shows; then it follows the pointer at once"), span(dock_ranges::TOOLTIP_DELAY_MS, " ms")),
        s(Dock, DOCK_NAMES, "/dock/window_previews", tk("Window previews"), tk("Show window thumbnails above running apps on hover (anchored above the maximum zoom height)"), Toggle),
        s(Dock, DOCK_NAMES, "/dock/preview_width", tk("Preview width"), tk("Width of each window preview card"), span(mandara_config::taskbar::ranges::PREVIEW_WIDTH, " px")),
        s(Dock, DOCK_NAMES, "/dock/preview_count", tk("Previews side by side"), tk("Most window preview cards shown before scrolling sideways"), span(mandara_config::taskbar::ranges::PREVIEW_COUNT, "")),
        s(Dock, DOCK_APPS, "/dock/show_running", tk("Show running apps"), tk("Also show apps that aren't kept in the dock while they run"), Toggle),
        s(Dock, DOCK_APPS, "/dock/indicator", tk("Show indicators for open applications"), tk("Under each running app"), Choice(INDICATORS)),
        s(Dock, DOCK_APPS, "/dock/show_recent", tk("Show suggested and recent apps in Dock"), tk("Apps you used lately, after the running ones"), Toggle),
        s(Dock, DOCK_APPS, "/dock/recent_count", tk("Recent apps"), tk("How many recent apps"), span(dock_ranges::RECENT_COUNT, "")),
        s(Dock, DOCK_APPS, "/dock/max_apps", tk("Most apps"), tk("0 shows every app"), span(dock_ranges::MAX_APPS, "")),
        s(Dock, DOCK_APPS, "/dock/isolate_displays", tk("Only this display's windows"), tk("Running apps count only windows on the dock's own display"), Toggle),
        s(Dock, DOCK_APPS, "/dock/notification_badges", tk("Notification badges"), tk("Unread notification count on the app's icon"), Toggle),
        s(Dock, DOCK_APPS, "/dock/progress_badges", tk("Progress bars"), tk("Progress reported by an app's notifications, on its icon"), Toggle),
        s(Dock, DOCK_APPS, "/dock/badges", tk("Window count"), tk("A badge on apps with two or more windows (when no notifications are unread)"), Toggle),
        s(Dock, DOCK_APPS, "/dock/media_chip", tk("Now-playing chip"), tk("Album art, title and play / pause at the dock's end while music plays"), Toggle),
        s(Dock, DOCK_MATERIAL, "/dock/material", tk("Dock material"), tk("Classic glass, or liquid glass: a translucent body with a bright top edge, light gathered inside its edges and a soft lens across the top"), Choice(DOCK_MATERIALS)),
        s(Dock, DOCK_MATERIAL, "/dock/opacity", tk("Glass opacity"), tk("0 hides the glass, leaving the icons"), span(dock_ranges::OPACITY, "")),
        s(Dock, DOCK_MATERIAL, "/dock/blur", tk("Blur behind the dock"), tk("Softens what shows through. Your compositor draws the blur."), Toggle),
        s(Dock, DOCK_MATERIAL, "/dock/tint", tk("Accent tint"), tk("Mixes the theme accent into the glass"), span(dock_ranges::TINT, "")),
        s(Dock, DOCK_MATERIAL, "/dock/gloss", tk("Gloss"), tk("Strength of the liquid glass's edge highlights"), span(dock_ranges::GLOSS, "")),
        s(Dock, DOCK_MATERIAL, "/dock/refraction", tk("Refraction"), tk("Light gathered inside the liquid glass and its lens highlight"), span(dock_ranges::REFRACTION, "")),
        s(Dock, DOCK_BORDER, "/dock/radius", tk("Corner radius"), tk("Capped at a full pill; follows Themes → Corner roundness"), span(dock_ranges::RADIUS, " px")),
        s(Dock, DOCK_BORDER, "/dock/border_width", tk("Border width"), tk("A line around the dock; 0 draws none"), span(dock_ranges::BORDER_WIDTH, " px")),
        s(Dock, DOCK_BORDER, "/dock/border_color", tk("Border color"), tk("Follows your theme, or a color you pick"), Choice(BORDER_COLORS)),
        s(Dock, DOCK_BORDER, "/dock/border_custom", tk("Custom color"), tk("Hex, like #1e1e2e"), Text { placeholder: "#ffffff" }),
        s(Dock, DOCK_BORDER, "/dock/border_opacity", tk("Border opacity"), tk("Lower lets what is behind it show through"), span(dock_ranges::BORDER_OPACITY, "")),
        s(Dock, DOCK_BORDER, "/dock/rim", tk("Specular rim"), tk("1 px glass edge highlight"), Toggle),
        s(Dock, DOCK_BORDER, "/dock/shadow", tk("Shadow"), tk("Soft elevation under the dock"), Toggle),
        s(Dock, DOCK_GRAIN, "/dock/grain/style", tk("Grain"), tk("A fine texture over the glass, drawn once and reused"), Choice(super::GRAIN_STYLES)),
        s(Dock, DOCK_GRAIN, "/dock/grain/amount", tk("Grain strength"), tk("How visible the grain is; it always stays subtle"), span(mandara_config::grain::ranges::AMOUNT, "")),
        s(Dock, DOCK_GRAIN, "/dock/grain/scale", tk("Grain size"), tk("Size of each speck"), span(mandara_config::grain::ranges::SCALE, " px")),
        s(Dock, DOCK_GRAIN, "/dock/grain/contrast", tk("Grain contrast"), tk("Higher makes strong specks stand out from faint ones"), span(mandara_config::grain::ranges::CONTRAST, "")),
        s(Dock, DOCK_GRAIN, "/dock/grain/tint", tk("Grain colour"), tk("Neutral specks, or specks in the hue of the theme's surfaces"), Choice(super::GRAIN_TINTS)),
        s(Dock, DOCK_ICONS, "/dock/separator", tk("Separators"), tk("Hairlines between apps, recent apps and the right side"), Toggle),
        s(Dock, DOCK_ICONS, "/dock/separator_style", tk("Separator style"), tk("A hairline, or only the gap"), Choice(SEPARATOR_STYLES)),
        s(Dock, DOCK_ICONS, "/dock/inactive_opacity", tk("Not-running opacity"), tk("Apps that aren't running fade to this"), span(dock_ranges::INACTIVE_OPACITY, "")),
        s(Dock, DOCK_ICONS, "/dock/auto_squircle", tk("Auto-squircle uniformity"), tk("Bake irregular theme icons into freestanding squircles (disk-cached)"), Toggle),
        s(Dock, DOCK_APPLICATIONS, "/dock/applications/enabled", tk("Applications folder"), tk("Your apps in a Launchpad-style grid, on the right of the dock; drop an app on it to install it"), Toggle),
        s(Dock, DOCK_APPLICATIONS, "/dock/applications/view", tk("View as"), tk("Large icons, or rows with each app's description"), Choice(APPS_VIEWS)),
        s(Dock, DOCK_APPLICATIONS, "/dock/applications/order", tk("Order"), tk("A–Z, most used first, or grouped by category"), Choice(APPS_ORDERS)),
        s(Dock, DOCK_APPLICATIONS, "/dock/applications/icon_size", tk("Icon size"), tk("Size of the app icons in the grid"), span(dock_ranges::APPS_ICON_SIZE, " px")),
        s(Dock, DOCK_STACKS, "/dock/trash", tk("Trash"), tk("Drop files on it to trash them; right-click to empty it"), Toggle),
        s(Dock, DOCK_STACKS, "/dock/stack_items", tk("Files in a stack"), tk("How many of the newest files a stack shows"), span(dock_ranges::STACK_ITEMS, "")),
        s(Dock, DOCK_STACKS, "/dock/fan_items", tk("Files in a fan"), tk("A fan shows this many of the newest files; its top row opens the folder in your file manager"), span(dock_ranges::FAN_ITEMS, "")),
        s(Dock, DOCK_STACKS, "/dock/stack_names", tk("Show file names"), tk("Names beside fan items and under grid icons"), Toggle),
        // `/appearance/app_icon_shape` still shapes the launcher; the dock draws freestanding icons.
        // Window switcher.
        s(WindowSwitcher, SWITCHER, "/switcher/enabled", tk("Enable the window switcher"), tk("Alt+Tab runs `mandara msg switcher next`, Alt+Shift+Tab `switcher prev`"), Toggle),
        s(WindowSwitcher, SWITCHER, "/switcher/bind", tk("Keyboard shortcut"), tk("Add Alt+Tab and Alt+Shift+Tab to Mandara's compositor drop-in (skipped when your config already uses them)"), Command { button: tk("Bind Alt+Tab"), args: &["switcher", "bind"] }),
        s(WindowSwitcher, SWITCHER_LOOK, "/switcher/style", tk("Style"), tk("Live window previews or app icons"), Choice(STYLES)),
        s(WindowSwitcher, SWITCHER_LOOK, "/switcher/previews", tk("Live previews"), tk("Copies each window's contents (ext-image-copy-capture); app icons otherwise"), Toggle),
        s(WindowSwitcher, SWITCHER_LOOK, "/switcher/captions", tk("Titles"), tk("Window titles under the previews"), Toggle),
        s(WindowSwitcher, SWITCHER_LOOK, "/switcher/show_count", tk("Window count"), tk("How many windows are listed"), Toggle),
        s(WindowSwitcher, SWITCHER, "/switcher/release_commits", tk("Switch on release"), tk("Letting go of Alt switches; off, Enter or a click does"), Toggle),
        s(WindowSwitcher, SWITCHER_LOOK, "/switcher/thumbnail_width", tk("Preview size"), tk("Width of each preview"), slider(140.0, 420.0, 4.0, " px")),
        s(WindowSwitcher, SWITCHER_LOOK, "/switcher/max_columns", tk("Previews per row"), tk("More windows wrap onto further rows"), slider(2.0, 10.0, 1.0, "")),
        s(WindowSwitcher, SWITCHER, "/switcher/demo", tk("Try it"), tk("Shows the switcher for three seconds without taking the keyboard"), Command { button: tk("Preview"), args: &["switcher", "demo"] }),
        s(WindowSwitcher, SWITCHER_LIST, "/switcher/current_workspace", tk("This workspace only"), tk("Only windows on the focused workspace or tags"), Toggle),
        s(WindowSwitcher, SWITCHER_LIST, "/switcher/group_by_workspace", tk("Group by workspace"), tk("A labelled section per workspace, in order; `mandara msg switcher open --grouped` opens this view on its own"), Toggle),
        s(WindowSwitcher, SWITCHER_LIST, "/switcher/all_outputs", tk("All displays"), tk("Off: only windows on the focused display"), Toggle),
        s(WindowSwitcher, SWITCHER_LIST, "/switcher/include_minimized", tk("Minimized windows"), tk("List minimized windows too (switching restores them)"), Toggle),
        s(WindowSwitcher, SWITCHER_LIST, "/switcher/group_by_app", tk("One entry per app"), tk("Only each app's most recent window"), Toggle),
        // Screen time.
        s(WindowSwitcher, SCREEN_TIME, "/screen_time/track", tk("Record screen time"), tk("Which app has focus, per day; needs the Screen time plugin. Stays on this computer"), Toggle),
        s(WindowSwitcher, SCREEN_TIME, "/screen_time/idle_minutes", tk("Stop counting when idle"), tk("Minutes without input after which time no longer counts"), slider(1.0, 30.0, 1.0, " min")),
        s(WindowSwitcher, SCREEN_TIME, "/screen_time/retention_days", tk("Keep history"), tk("Days of screen time kept"), slider(7.0, 365.0, 1.0, " d")),
        s(WindowSwitcher, SCREEN_TIME, "/screen_time/daily_limit_min", tk("Daily reminder"), tk("A notification after this much screen time in a day (0 = off)"), slider(0.0, 720.0, 15.0, " min")),
        s(WindowSwitcher, SCREEN_TIME, "/screen_time/exclude", tk("Never record"), tk("App ids left out of screen time"), List { placeholder: "org.keepassxc.KeePassXC" }),
        s(WindowSwitcher, SCREEN_TIME, "/screen_time/reset", tk("Forget today"), tk("Clears today's screen time"), Command { button: tk("Reset today"), args: &["screentime", "reset", "today"] }),
        // Clipboard history.
        s(Plugins, CLIPBOARD, "/clipboard/enabled", tk("Record history"), tk("Off pauses recording; the history stays"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/max_entries", tk("History size"), tk("Entries kept (pinned ones don't count)"), slider(10.0, 1000.0, 10.0, "")),
        s(Plugins, CLIPBOARD, "/clipboard/max_pinned", tk("Pinned entries"), tk("Most pinned entries kept"), slider(0.0, 100.0, 1.0, "")),
        s(Plugins, CLIPBOARD, "/clipboard/max_collected", tk("Entries in collections"), tk("Most entries kept in collections; they survive clears like pinned ones"), slider(0.0, 2000.0, 10.0, "")),
        s(Plugins, CLIPBOARD, "/clipboard/pinned_shown", tk("Pinned rows shown"), tk("Pinned entries listed above the history in the panel"), slider(0.0, 12.0, 1.0, "")),
        s(Plugins, CLIPBOARD, "/clipboard/kind_chips", tk("Filter by kind"), tk("Chips for text, links, Markdown, code, CSS, colors, images and files above the list"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/preview_lines", tk("Preview lines"), tk("Lines of code, CSS and Markdown shown in a row (0 = one line)"), slider(0.0, 8.0, 1.0, "")),
        s(Plugins, CLIPBOARD, "/clipboard/max_text_kb", tk("Largest text"), tk("Longer copies aren't recorded"), slider(4.0, 4096.0, 4.0, " KiB")),
        s(Plugins, CLIPBOARD, "/clipboard/images", tk("Record images"), tk("Copied images and screenshots"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/max_image_mb", tk("Largest image"), tk("Bigger images aren't recorded"), slider(1.0, 128.0, 1.0, " MiB")),
        s(Plugins, CLIPBOARD, "/clipboard/persist", tk("Keep after restart"), tk("Saved in ~/.cache/mandara/clipboard; off keeps it in memory only"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/keep_from_closed_apps", tk("Keep copies from closed apps"), tk("When the app you copied from quits, its last copy can still be pasted"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/clear_on_start", tk("Clear at startup"), tk("Unpinned entries are forgotten when Mandara starts"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/clear_on_lock", tk("Clear when locking"), tk("Unpinned entries are forgotten when the session locks"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/auto_clear_hours", tk("Forget after"), tk("Unpinned entries older than this are dropped (0 = never)"), slider(0.0, 168.0, 1.0, " h")),
        s(Plugins, CLIPBOARD, "/clipboard/exclude_password_managers", tk("Skip passwords"), tk("Copies marked secret by password managers are never recorded"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/exclude_apps", tk("Never record from"), tk("App ids whose copies are skipped while they have focus"), List { placeholder: "org.keepassxc.KeePassXC, 1password" }),
        s(Plugins, CLIPBOARD, "/clipboard/confirm_clear", tk("Confirm before clearing"), tk("“Clear all” asks once more"), Toggle),
        s(Plugins, CLIPBOARD, "/clipboard/click_action", tk("Click"), tk("What clicking an entry does"), Choice(CLICKS)),
        s(Plugins, CLIPBOARD, "/clipboard/image_command", tk("Image editor"), tk("Edit button on images; {path} is the image, e.g. swappy -f {path}"), Text { placeholder: "swappy -f {path}" }),
        // Screenshot (plugin settings table).
        shot("/plugins/settings/screenshot/directory", tk("Folder"), tk("Where screenshots are saved (empty: Pictures/Screenshots)"), Text { placeholder: "~/Pictures/Screenshots" }, Value::from("")),
        shot("/plugins/settings/screenshot/filename", tk("File name"), tk("strftime pattern, e.g. Screenshot_%Y-%m-%d_%H-%M-%S"), Text { placeholder: "Screenshot_%Y-%m-%d_%H-%M-%S" }, Value::from("Screenshot_%Y-%m-%d_%H-%M-%S")),
        shot("/plugins/settings/screenshot/format", tk("Format"), tk("Saved files; the clipboard always gets PNG"), Choice(FORMATS), Value::from("png")),
        shot("/plugins/settings/screenshot/quality", tk("JPEG quality"), tk("Higher is sharper and larger"), slider(40.0, 100.0, 1.0, ""), Value::from(90)),
        shot("/plugins/settings/screenshot/cursor", tk("Include the pointer"), tk("Paint the mouse pointer into captures"), Toggle, Value::from(false)),
        shot("/plugins/settings/screenshot/edit_after", tk("Edit window and screen captures"), tk("Open the annotation editor instead of saving at once"), Toggle, Value::from(false)),
        shot("/plugins/settings/screenshot/capture_on_release", tk("Capture on release"), tk("Letting go of a new selection captures it (resizing or moving one never does)"), Toggle, Value::from(false)),
        shot("/plugins/settings/screenshot/remember_region", tk("Remember the region"), tk("Start where the last region was"), Toggle, Value::from(false)),
        shot("/plugins/settings/screenshot/dim", tk("Dim while selecting"), tk("Darkness around the selection"), slider(0.0, 0.8, 0.05, ""), Value::from(0.45)),
        shot("/plugins/settings/screenshot/border", tk("Selection outline"), tk("Outline width"), slider(1.0, 6.0, 0.5, " px"), Value::from(2)),
        shot("/plugins/settings/screenshot/show_size", tk("Size badge"), tk("Pixel size next to the selection"), Toggle, Value::from(true)),
        shot("/plugins/settings/screenshot/show_hints", tk("Keyboard hints"), tk("The hint strip under the toolbar"), Toggle, Value::from(true)),
        shot("/plugins/settings/screenshot/toolbar_position", tk("Toolbar position"), tk("Screen edge the capture toolbar sits on"), Choice(const { &[("top", tk("Top")), ("bottom", tk("Bottom"))] }), Value::from("top")),
        shot("/plugins/settings/screenshot/toolbar_scale", tk("Toolbar size"), tk("Size of the capture toolbar and its hints"), slider(0.75, 1.5, 0.05, "×"), Value::from(1)),
        shot("/plugins/settings/screenshot/escape", tk("Escape key"), tk("What pressing Esc during snipping does"), Choice(SCREENSHOT_ESCAPE), Value::from("close")),
        shot("/plugins/settings/screenshot/pipe_command", tk("Send to"), tk("Pipe each capture (PNG on stdin) to a command, e.g. satty -f -"), Text { placeholder: "satty -f -" }, Value::from("")),
        shot("/plugins/settings/screenshot/sound", tk("Shutter sound"), tk("Uses your sound theme (Studio → Audio & media → Sounds)"), Toggle, Value::from(true)),
        shot("/plugins/settings/screenshot/notify", tk("Notify"), tk("A notification after window and screen captures"), Toggle, Value::from(true)),
        // The screen recorder's `record_*` keys: `recorder_settings`.
        // Taskbar (plugin settings table, read as `TaskbarSettings`).
        bar("/plugins/settings/taskbar/material", tk("Tray"), tk("Buttons straight on the bar, or on a tray of the dock's classic or liquid glass"), Choice(TASKBAR_MATERIALS), Value::from("none")),
        bar("/plugins/settings/taskbar/grain", tk("Grain"), tk("A fine texture over the tray"), Choice(super::GRAIN_STYLES), Value::from("none")),
        bar("/plugins/settings/taskbar/grain_amount", tk("Grain strength"), tk("How visible the grain is; it always stays subtle"), span(mandara_config::grain::ranges::AMOUNT, ""), Value::from(mandara_config::grain::defaults::AMOUNT)),
        bar("/plugins/settings/taskbar/indicator", tk("Running indicator"), tk("The mark under apps with windows; apps asking for attention turn it coral"), Choice(TASKBAR_INDICATORS), Value::from("line")),
        bar("/plugins/settings/taskbar/focus_style", tk("Focused app"), tk("How the focused app's button stands out"), Choice(TASKBAR_FOCUS), Value::from("tint")),
        bar("/plugins/settings/taskbar/labels", tk("App names"), tk("Names beside the icons"), Choice(TASKBAR_LABELS), Value::from("none")),
        bar("/plugins/settings/taskbar/label_width", tk("Widest name"), tk("Longer names end in an ellipsis"), span(taskbar_ranges::LABEL_WIDTH, " px"), super::integral(Value::from(mandara_config::taskbar::defaults::LABEL_WIDTH_PX))),
        bar("/plugins/settings/taskbar/group_windows", tk("One button per app"), tk("Off: every window gets a button of its own, with its title as the name"), Toggle, Value::from(true)),
        bar("/plugins/settings/taskbar/window_count", tk("Window count"), tk("A count on apps with two or more windows"), Toggle, Value::from(false)),
        bar("/plugins/settings/taskbar/urgent", tk("Show apps asking for attention"), tk("Their button and mark turn coral"), Toggle, Value::from(true)),
        bar("/plugins/settings/taskbar/icon_size", tk("Icon size"), tk("App icons, before the bar's own icon scale"), span(taskbar_ranges::ICON_SIZE, " px"), super::integral(Value::from(mandara_config::taskbar::defaults::ICON_PX))),
        bar("/plugins/settings/taskbar/spacing", tk("Spacing"), tk("Gap between the buttons"), span(taskbar_ranges::SPACING, " px"), super::integral(Value::from(mandara_config::taskbar::defaults::SPACING_PX))),
        bar("/plugins/settings/taskbar/previews", tk("Window previews"), tk("Pictures of an app's windows, to switch to one or close it. They are made on this computer and dropped when the panel closes"), Choice(TASKBAR_PREVIEWS), Value::from("off")),
        bar("/plugins/settings/taskbar/preview_count", tk("Previews side by side"), tk("An app with more windows than this scrolls"), span(taskbar_ranges::PREVIEW_COUNT, ""), super::integral(Value::from(mandara_config::taskbar::defaults::PREVIEW_COUNT))),
        bar("/plugins/settings/taskbar/preview_scroll", tk("More windows"), tk("How an app's windows lay out when there are more"), Choice(PREVIEW_SCROLLS), Value::from("vertical")),
        bar("/plugins/settings/taskbar/preview_width", tk("Preview size"), tk("How wide each picture is"), span(taskbar_ranges::PREVIEW_WIDTH, " px"), super::integral(Value::from(mandara_config::taskbar::defaults::PREVIEW_WIDTH_PX))),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    fn ids<T: serde::Serialize>(all: &[T]) -> BTreeSet<String> {
        all.iter().map(|v| serde_json::to_value(v).unwrap().as_str().unwrap().to_string()).collect()
    }

    fn shown(choices: &[(&str, &str)]) -> BTreeSet<String> {
        choices.iter().map(|(id, _)| id.to_string()).collect()
    }

    /// Every dock, taskbar and grain choice Studio offers is a value the
    /// config reads, and none is missing.
    #[test]
    fn dock_and_taskbar_choices_match_the_config() {
        use mandara_config::dock::{DockIndicator, DockMaterial, SeparatorStyle, TooltipStyle};
        use mandara_config::grain::{GrainStyle, GrainTint};
        assert_eq!(ids(&DockIndicator::ALL), shown(super::INDICATORS));
        assert_eq!(ids(&DockMaterial::ALL), shown(super::DOCK_MATERIALS));
        assert_eq!(ids(&SeparatorStyle::ALL), shown(super::SEPARATOR_STYLES));
        assert_eq!(ids(&TooltipStyle::ALL), shown(super::TOOLTIP_STYLES));
        assert_eq!(ids(&GrainStyle::ALL), shown(super::super::GRAIN_STYLES));
        assert_eq!(ids(&GrainTint::ALL), shown(super::super::GRAIN_TINTS));
        assert_eq!(ids(&mandara_config::workflow::ScreenshotEscape::ALL), shown(super::SCREENSHOT_ESCAPE));
        // The taskbar's choices parse into its settings.
        for (key, choices) in [("material", super::TASKBAR_MATERIALS), ("indicator", super::TASKBAR_INDICATORS), ("focus_style", super::TASKBAR_FOCUS), ("labels", super::TASKBAR_LABELS), ("previews", super::TASKBAR_PREVIEWS), ("preview_scroll", super::PREVIEW_SCROLLS), ("grain", super::super::GRAIN_STYLES)] {
            for (id, _) in choices {
                let mut plugins = mandara_config::PluginsConfig::default();
                plugins.settings.insert("taskbar".into(), toml::from_str(&format!("{key} = \"{id}\"")).unwrap());
                let parsed = toml::Table::try_from(mandara_config::taskbar::TaskbarSettings::from_plugins(&plugins)).unwrap();
                assert_eq!(parsed.get(key).and_then(|v| v.as_str()), Some(*id), "{key} = {id}");
            }
        }
    }
}
